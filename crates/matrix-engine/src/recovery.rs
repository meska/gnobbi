//! Non-destructive SDK recovery operations. Backend runtime only.
//! Secrets are deliberately not Debug/Display/Clone/Serialize; never log them.
use crate::auth::AccountSession;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryError {
    LoggedOut,
    Failed,
    Deadline,
    AlreadyConfigured,
    InvalidScope,
    IdentityRequired,
    BackupUnavailable,
    InvalidSecret,
    /// A well-formed key that does not open the account's secret storage.
    WrongKey,
    /// Not a recovery key at all: bad characters, length or checksum.
    MalformedKey,
    Transport,
    /// The account has no secret storage, so there is nothing to recover from.
    NoSecretStorage,
    /// The local unlock phrase of a legacy profile is wrong.
    WrongPhrase,
    /// The server asks for interactive authentication, which is not answered here.
    AuthRequired,
}

fn classify(error: &matrix_sdk::encryption::recovery::RecoveryError) -> RecoveryError {
    use matrix_sdk::encryption::{
        recovery::RecoveryError as Sdk, secret_storage::SecretStorageError as Store,
    };
    match error {
        Sdk::SecretStorage(Store::SecretStorageKey(matrix_sdk_crypto::secret_storage::DecodeError::Mac(_))) => RecoveryError::WrongKey,
        Sdk::SecretStorage(Store::SecretStorageKey(_)) => RecoveryError::MalformedKey,
        Sdk::SecretStorage(Store::MissingKeyInfo { key_id: None }) => {
            RecoveryError::NoSecretStorage
        }
        Sdk::Sdk(_) | Sdk::SecretStorage(Store::Sdk(_)) => RecoveryError::Transport,
        _ => RecoveryError::Failed,
    }
}

/// Why a first-time recovery setup did not happen. Everything but `Transport`, `Deadline` and
/// `Failed` is a refusal made before anything was written to the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupError {
    LoggedOut,
    /// Secret storage and key backup both exist already.
    AlreadyExists,
    /// Exactly one of secret storage and key backup exists; never completed or replaced silently.
    Partial,
    /// The account has an identity this device holds no private keys for: not replaced here.
    IdentityRequired,
    /// The server demands interactive authentication; it is never answered automatically.
    AuthRequired,
    /// The homeserver does not offer key backup.
    Unsupported,
    Transport,
    Deadline,
    Failed,
}

fn classify_setup(error: &matrix_sdk::encryption::recovery::RecoveryError) -> SetupError {
    use matrix_sdk::encryption::{
        recovery::RecoveryError as Sdk, secret_storage::SecretStorageError as Store,
    };
    let sdk = match error {
        Sdk::Sdk(e) | Sdk::SecretStorage(Store::Sdk(e)) => e,
        Sdk::BackupExistsOnServer => return SetupError::Partial,
        _ => return SetupError::Failed,
    };
    if sdk.as_uiaa_response().is_some() {
        SetupError::AuthRequired
    } else if matches!(
        sdk.client_api_error_kind(),
        Some(matrix_sdk::ruma::api::error::ErrorKind::Unrecognized)
    ) {
        SetupError::Unsupported
    } else {
        SetupError::Transport
    }
}

/// `Some(true)` only when the account has no secret storage at all (SDK `Disabled`); `None` while the SDK
/// has not looked yet. Incomplete (keys exist, this device lacks them) is never an offer to create.
pub fn recovery_disabled(client: &matrix_sdk::Client) -> Option<bool> {
    use matrix_sdk::encryption::recovery::RecoveryState as State;
    match client.encryption().recovery().state() {
        State::Unknown => None,
        state => Some(state == State::Disabled),
    }
}

/// Whether the post-login «Cronologia cifrata» screen is worth showing. Skips only for a brand-new account:
/// no backup and no secret storage. `None` (error, timeout, not looked yet) always shows it, never losing a recovery.
/// `storage` is the server's default secret-storage key; skipping needs it to be `Some(false)` with a `Disabled`/`Unknown` SDK state.
pub fn should_offer_recovery(
    state: matrix_sdk::encryption::recovery::RecoveryState,
    storage: Option<bool>,
    backup: Option<bool>,
) -> bool {
    use matrix_sdk::encryption::recovery::RecoveryState as State;
    // The state may be stale (old SDK state): a storage answer other than Some(false) always shows the screen.
    !(backup == Some(false) && storage == Some(false) && matches!(state, State::Disabled | State::Unknown))
}

impl AccountSession {
    /// Asks the server (SDK) what there is to recover; see `should_offer_recovery`.
    pub async fn should_offer_recovery(&self) -> bool {
        let Some(client) = self.client.as_ref() else { return true };
        let encryption = client.encryption();
        let check = async {
            let backup = encryption.backups().fetch_exists_on_server().await.ok();
            let storage = encryption.secret_storage().fetch_default_key_id().await.ok().map(|k| k.is_some());
            (storage, backup)
        };
        let (storage, backup) = tokio::time::timeout(Duration::from_secs(15), check).await.unwrap_or((None, None));
        should_offer_recovery(encryption.recovery().state(), storage, backup)
    }
}

/// What a pasted recovery key may carry besides its characters: zero-width and bidi marks (the SDK strips only whitespace).
fn invisible(c: char) -> bool {
    matches!(c, '\u{AD}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
}

/// The typed or pasted text as the SDK should read it: invisible marks always go; all whitespace goes too when what is
/// left is a key-sized base58 string (grouped by spaces, NBSP, a trailing newline), while a passphrase keeps its inner spaces.
pub fn normalize_key(raw: &str) -> zeroize::Zeroizing<String> {
    let visible: String = raw.chars().filter(|c| !invisible(*c)).collect();
    let packed: String = visible.chars().filter(|c| !c.is_whitespace()).collect();
    let base58 = (40..=60).contains(&packed.len()) && packed.chars().all(|c| c.is_ascii_alphanumeric() && !"0OIl".contains(c));
    zeroize::Zeroizing::new(if base58 { packed } else { visible.trim().to_owned() })
}

/// Reads the secret storage back from the server (SDK) and decrypts the master key with `key`.
pub async fn verify_key_opens_storage(client: &matrix_sdk::Client, key: &str) -> Result<(), RecoveryError> {
    use matrix_sdk::ruma::events::secret::request::SecretName;
    let check = async {
        let store = client.encryption().secret_storage().open_secret_store(key).await.map_err(|_| RecoveryError::Failed)?;
        match store.get_secret(SecretName::CrossSigningMasterKey).await {
            Ok(Some(master)) if !master.is_empty() => Ok(()),
            _ => Err(RecoveryError::Failed),
        }
    };
    tokio::time::timeout(Duration::from_secs(30), check).await.map_err(|_| RecoveryError::Deadline)?
}

/// Caller must arrange secure, explicit delivery; this is not a UI DTO.
/// No automatic clipboard, file, diagnostic or screenshot integration.
pub struct RecoverySecret(pub(crate) zeroize::Zeroizing<String>);
impl zeroize::ZeroizeOnDrop for RecoverySecret {}
impl RecoverySecret {
    /// Builds a secret from a fixed value, for tests that never reach a homeserver.
    #[doc(hidden)]
    pub fn fixture(key: &str) -> Self {
        Self(zeroize::Zeroizing::new(key.to_owned()))
    }
    /// The recovery key must never be formatted into diagnostics.
    /// ```compile_fail
    /// fn leak(secret: matrix_engine::recovery::RecoverySecret) {
    ///     println!("{secret:?}");
    /// }
    /// ```
    /// ```compile_fail
    /// fn leak(secret: matrix_engine::recovery::RecoverySecret) {
    ///     println!("{secret}");
    /// }
    /// ```
    pub fn expose(&self) -> &str {
        &self.0
    }
}

/// `recover_all_room_keys` on a client that may already be syncing: `first_sync` is for the
/// sign-in path, where no sync has run yet; a running session already knows its rooms.
pub async fn recover_all_with(
    client: matrix_sdk::Client,
    key: zeroize::Zeroizing<String>,
    first_sync: bool,
) -> Result<usize, RecoveryError> {
    use futures_util::StreamExt;
    let key = normalize_key(&key);
    if key.is_empty() || key.len() > 1024 {
        return Err(RecoveryError::InvalidSecret);
    }
    tokio::time::timeout(Duration::from_secs(40), async {
        client
            .encryption()
            .recovery()
            .recover(&key)
            .await
            .map_err(|e| classify(&e))?;
        // A valid key on an account whose backup is missing is still a recovery: the identity secrets are imported.
        // The backup is not created here (that would be a new key, not a recovery).
        // The room list is only known after a sync; a fresh vault sign-in has not run one.
        // The secrets are imported already: a failed sync only skips the prefetch below, the
        // keys are then fetched one by one on first decryption failure.
        if first_sync {
            let _ = crate::sliding::first_sync(&client).await;
        }
        Ok(())
    })
    .await
    .map_err(|_| RecoveryError::Deadline)??;
    if !client.encryption().backups().are_enabled().await {
        return Ok(0);
    }
    let rooms: Vec<matrix_sdk::ruma::OwnedRoomId> = client.rooms().iter().map(|r| r.room_id().to_owned()).collect();
    let backups = client.encryption().backups();
    // Keys the backup hands over arrive on the SDK's per-room broadcast, which buffers from the
    // subscribe: streams made before the downloads are drained synchronously after them.
    let mut streams: Vec<_> = rooms.iter().map(|id| Box::pin(backups.room_keys_for_room_stream(id))).collect();
    let failed = futures_util::stream::iter(rooms.iter().cloned())
        .map(|id| download_one(&backups, id))
        .buffer_unordered(8)
        .filter(|ok| std::future::ready(!ok))
        .count()
        .await;
    let mut count = 0;
    for stream in &mut streams {
        while let Some(Some(Ok(keys))) = futures_util::FutureExt::now_or_never(stream.next()) {
            count += keys.values().map(|s| s.len()).sum::<usize>();
        }
    }
    // Every room failing is a network problem the user can retry; some failing is not.
    if failed > 0 && failed == rooms.len() {
        return Err(RecoveryError::Transport);
    }
    Ok(count)
}

// shortcut: 10 s per room, 8 rooms at once; a failed room is retried by AfterDecryptionFailure.
// A named fn (not a closure) keeps the future `Send` for the service task.
async fn download_one(backups: &matrix_sdk::encryption::backups::Backups, id: matrix_sdk::ruma::OwnedRoomId) -> bool {
    tokio::time::timeout(Duration::from_secs(10), backups.download_room_keys_for_room(&id))
        .await
        .is_ok_and(|r| r.is_ok())
}

/// «Recupero completo»: backup active and the account's cross-signing private keys held here
/// (which also means this device is signed by its owner). Only then «Recupera chiavi» goes away.
pub async fn keys_recovered(client: &matrix_sdk::Client) -> bool {
    let encryption = client.encryption();
    // No backup on the server at all (checked only when none is active here) leaves nothing more to recover.
    let backup_ok = encryption.backups().are_enabled().await || encryption.backups().fetch_exists_on_server().await.is_ok_and(|exists| !exists);
    backup_ok && encryption.cross_signing_status().await.is_some_and(|s| s.is_complete())
}

impl AccountSession {
    /// Backup enabled and cross-signing complete (see `keys_recovered`); false when logged out.
    pub async fn keys_recovered(&self) -> bool {
        match self.client.as_ref() {
            Some(client) => keys_recovered(client).await,
            None => false,
        }
    }

    /// Import SDK secrets and download the requested room's encrypted key backup.
    /// This never resets identity, rotates recovery or deletes a backup on error.
    pub async fn recover_room_keys(
        &mut self,
        key: &str,
        scope: &matrix_domain::RoomScope,
    ) -> Result<(), RecoveryError> {
        let client = self.client.as_ref().ok_or(RecoveryError::LoggedOut)?;
        if scope.account_id != self.account_id {
            return Err(RecoveryError::InvalidScope);
        }
        let key = normalize_key(key);
        let key = key.as_str();
        if key.is_empty() || key.len() > 1024 {
            return Err(RecoveryError::InvalidSecret);
        }
        let room_id = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str())
            .map_err(|_| RecoveryError::InvalidScope)?;
        tokio::time::timeout(Duration::from_secs(30), async {
            client
                .encryption()
                .recovery()
                .recover(key)
                .await
                .map_err(|_| RecoveryError::Failed)?;
            if !client.encryption().backups().are_enabled().await {
                return Err(RecoveryError::BackupUnavailable);
            }
            client
                .encryption()
                .backups()
                .download_room_keys_for_room(&room_id)
                .await
                .map_err(|_| RecoveryError::Failed)
        })
        .await
        .map_err(|_| RecoveryError::Deadline)?
    }
    /// Import secrets with an existing recovery key, then download the backed-up keys of every
    /// known room. Never resets, deletes or replaces anything; success is not proof that every
    /// old message exists. The deadline covers only the secret import and the first sync; the
    /// per-room downloads have no overall cap, a slow or failed room never fails the others and
    /// is left to BackupDownloadStrategy::AfterDecryptionFailure (fetched on first use).
    pub async fn recover_all_room_keys(&mut self, key: &str) -> Result<(), RecoveryError> {
        let client = self.client.clone().ok_or(RecoveryError::LoggedOut)?;
        recover_all_with(client, zeroize::Zeroizing::new(key.to_owned()), true).await.map(drop)
    }
    /// Import the secrets with a recovery key and nothing else: no sync, no per-room downloads.
    /// For the CLI, where a repeated run on an already verified device must not wait for a sync.
    pub async fn recover_secrets(&mut self, key: &str) -> Result<(), RecoveryError> {
        let client = self.client.clone().ok_or(RecoveryError::LoggedOut)?;
        recover_all_with(client, zeroize::Zeroizing::new(key.to_owned()), false).await.map(drop)
    }
    /// Return success only when the SDK confirms all currently known keys uploaded.
    pub async fn upload_key_backup(&mut self) -> Result<(), RecoveryError> {
        let client = self.client.as_ref().ok_or(RecoveryError::LoggedOut)?;
        tokio::time::timeout(Duration::from_secs(30), async {
            client
                .encryption()
                .backups()
                .wait_for_steady_state()
                .await
                .map_err(|_| RecoveryError::Failed)
        })
        .await
        .map_err(|_| RecoveryError::Deadline)?
    }
    /// Create SDK secret storage/backup only on explicit caller request.
    /// Timeout can leave partial remote setup: never delete keys to roll back.
    pub async fn enable_new_recovery(&mut self) -> Result<RecoverySecret, RecoveryError> {
        let client = self.client.as_ref().ok_or(RecoveryError::LoggedOut)?;
        tokio::time::timeout(Duration::from_secs(30), async {
            if client
                .encryption()
                .secret_storage()
                .fetch_default_key_id()
                .await
                .map_err(|_| RecoveryError::Failed)?
                .is_some()
                || client
                    .encryption()
                    .backups()
                    .fetch_exists_on_server()
                    .await
                    .map_err(|_| RecoveryError::Failed)?
            {
                return Err(RecoveryError::AlreadyConfigured);
            }
            if !client
                .encryption()
                .cross_signing_status()
                .await
                .is_some_and(|status| status.is_complete())
            {
                return Err(RecoveryError::IdentityRequired);
            }
            client
                .encryption()
                .recovery()
                .enable()
                .await
                .map(|key| RecoverySecret(zeroize::Zeroizing::new(key)))
                .map_err(|_| RecoveryError::Failed)
        })
        .await
        .map_err(|_| RecoveryError::Deadline)?
    }
    /// «Rigenera chiave di recupero»: a new key replaces the old one, which stops working.
    /// Enabled: the SDK re-encrypts the local secrets under the new key (account data only, no
    /// UIAA). Disabled: a first-time `enable_new_recovery`. Incomplete: refused, this device lacks
    /// secrets and the new store would stay empty. No rollback on failure.
    pub async fn reset_recovery_key(&mut self) -> Result<RecoverySecret, RecoveryError> {
        let client = self.client.clone().ok_or(RecoveryError::LoggedOut)?;
        let secret = self.reset_recovery_key_unchecked().await?;
        // The key is shown only if the server's secret storage opens with it and holds the master key.
        verify_key_opens_storage(&client, secret.expose()).await?;
        Ok(secret)
    }
    async fn reset_recovery_key_unchecked(&mut self) -> Result<RecoverySecret, RecoveryError> {
        use matrix_sdk::encryption::recovery::RecoveryState as State;
        let client = self.client.clone().ok_or(RecoveryError::LoggedOut)?;
        let complete = client.encryption().cross_signing_status().await.is_some_and(|s| s.is_complete());
        // A process that never synced leaves the SDK state at Unknown: derive it from the server
        // (secret storage present) plus what this device holds (complete identity, backup on).
        let state = match client.encryption().recovery().state() {
            State::Unknown => match client.encryption().secret_storage().is_enabled().await {
                Err(_) => return Err(RecoveryError::Transport),
                Ok(false) => State::Disabled,
                Ok(true) if client.encryption().backups().are_enabled().await => State::Enabled,
                Ok(true) => State::Incomplete,
            },
            known => known,
        };
        match state {
            // Brand-new account without identity: the SDK bootstrap creates it (refused if one is published elsewhere).
            State::Disabled if !complete => self.setup_recovery().await.map_err(|e| match e {
                SetupError::LoggedOut => RecoveryError::LoggedOut,
                SetupError::AlreadyExists | SetupError::Partial => RecoveryError::AlreadyConfigured,
                SetupError::IdentityRequired => RecoveryError::IdentityRequired,
                SetupError::AuthRequired => RecoveryError::AuthRequired,
                SetupError::Transport => RecoveryError::Transport,
                SetupError::Deadline => RecoveryError::Deadline,
                SetupError::Unsupported | SetupError::Failed => RecoveryError::Failed,
            }),
            _ if !complete => Err(RecoveryError::IdentityRequired),
            State::Enabled => tokio::time::timeout(Duration::from_secs(30), client.encryption().recovery().reset_key())
                .await
                .map_err(|_| RecoveryError::Deadline)?
                .map(|key| RecoverySecret(zeroize::Zeroizing::new(key)))
                .map_err(|e| classify(&e)),
            State::Disabled => self.enable_new_recovery().await,
            State::Incomplete => Err(RecoveryError::IdentityRequired),
            _ => Err(RecoveryError::Failed),
        }
    }
    /// First-time setup of secret storage and key backup, only when both are absent on the server.
    /// Uses the SDK bootstrap (which also creates a missing identity); a required interactive
    /// authentication is reported, never answered. A timeout can leave partial remote setup:
    /// nothing is deleted to roll back.
    pub async fn setup_recovery(&mut self) -> Result<RecoverySecret, SetupError> {
        let client = self.client.as_ref().ok_or(SetupError::LoggedOut)?;
        let me = client.user_id().ok_or(SetupError::LoggedOut)?.to_owned();
        let transport = |_| SetupError::Transport;
        tokio::time::timeout(Duration::from_secs(60), async {
            let encryption = client.encryption();
            let storage = encryption
                .secret_storage()
                .fetch_default_key_id()
                .await
                .map_err(transport)?
                .is_some();
            let backup = encryption
                .backups()
                .fetch_exists_on_server()
                .await
                .map_err(transport)?;
            match (storage, backup) {
                (true, true) => return Err(SetupError::AlreadyExists),
                (true, false) | (false, true) => return Err(SetupError::Partial),
                (false, false) => (),
            }
            // A published identity without local private keys would be replaced by the bootstrap.
            let complete = encryption
                .cross_signing_status()
                .await
                .is_some_and(|status| status.is_complete());
            if !complete
                && encryption
                    .request_user_identity(&me)
                    .await
                    .map_err(transport)?
                    .is_some()
            {
                return Err(SetupError::IdentityRequired);
            }
            // Secret storage only keeps the cross-signing keys that exist: create them first (no identity is
            // published, checked above), otherwise the new key would protect a backup and no identity.
            if !complete {
                encryption.bootstrap_cross_signing_if_needed(None).await.map_err(|e| {
                    if e.as_uiaa_response().is_some() { SetupError::AuthRequired } else { SetupError::Transport }
                })?;
            }
            encryption
                .recovery()
                .enable()
                .wait_for_backups_to_upload()
                .await
                .map(|key| RecoverySecret(zeroize::Zeroizing::new(key)))
                .map_err(|e| classify_setup(&e))
        })
        .await
        .map_err(|_| SetupError::Deadline)?
    }
}

#[cfg(test)]
mod normalize_tests {
    use super::normalize_key as n;
    #[test]
    fn pasted_keys_lose_whitespace_and_invisible_marks() {
        let key = "EsTu Ab12 Cd34 Ef56 Gh78 Jk9m Np2q Rs3t Uv4w Xy5z Ab6c De7f";
        let packed: String = key.split(' ').collect();
        assert_eq!(&*n(key), &packed, "groups of four");
        assert_eq!(&*n(&format!("\u{200B}{}\u{A0}{}\u{202F}{}\u{FEFF}\n", &key[..9], &key[10..29], &key[30..])), &packed, "NBSP, narrow NBSP, ZWSP, BOM, newline");
        assert_eq!(&*n(&format!("  {packed}\r\n")), &packed);
        assert_eq!(&*n("my pass\u{200B}phrase "), "my passphrase", "a short passphrase keeps its spaces");
        assert_eq!(&*n("my  pass phrase"), "my  pass phrase");
        assert_eq!(&*n("my pass phrase"), "my pass phrase");
    }
}

#[cfg(test)]
mod offer_tests {
    use super::should_offer_recovery as offer;
    use matrix_sdk::encryption::recovery::RecoveryState::{Disabled, Enabled, Incomplete, Unknown};
    #[test]
    fn skips_only_for_a_new_account() {
        assert!(!offer(Disabled, Some(false), Some(false)));
        assert!(!offer(Unknown, Some(false), Some(false)));
        assert!(offer(Disabled, None, Some(false)));
        assert!(offer(Disabled, Some(true), Some(false)));
        assert!(offer(Disabled, None, Some(true)));
        assert!(offer(Unknown, Some(true), Some(false)));
        assert!(offer(Incomplete, Some(false), Some(false)));
        assert!(offer(Enabled, Some(true), Some(false)));
    }
    #[test]
    fn errors_and_missing_answers_show_it() {
        assert!(offer(Disabled, None, None));
        assert!(offer(Unknown, None, Some(false)));
        assert!(offer(Unknown, Some(false), None));
    }
    #[test]
    fn backup_on_server_shows_it_in_every_state() {
        for state in [Disabled, Enabled, Incomplete, Unknown] {
            for storage in [None, Some(false), Some(true)] {
                assert!(offer(state.clone(), storage, Some(true)), "{state:?} {storage:?}");
            }
        }
    }
    #[test]
    fn incomplete_and_enabled_show_it_even_without_a_backup() {
        for state in [Incomplete, Enabled] {
            for storage in [None, Some(false), Some(true)] {
                assert!(offer(state.clone(), storage, Some(false)), "{state:?} {storage:?}");
            }
        }
    }
    #[test]
    fn disabled_with_storage_error_or_on_server_shows_it() {
        for storage in [None, Some(true)] {
            assert!(offer(Disabled, storage, Some(false)), "{storage:?}");
        }
    }
    #[test]
    fn whole_matrix_skips_only_one_shape() {
        for state in [Disabled, Enabled, Incomplete, Unknown] {
            for storage in [None, Some(false), Some(true)] {
                for backup in [None, Some(false), Some(true)] {
                    let skip = backup == Some(false) && storage == Some(false) && matches!(state, Disabled | Unknown);
                    assert_eq!(offer(state.clone(), storage, backup), !skip, "{state:?} {storage:?} {backup:?}");
                }
            }
        }
    }
}
