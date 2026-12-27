//! Explicit passphrase-unlocked storage; never falls back to plaintext.
//! All filesystem/KDF work belongs on a backend worker, not the UI thread.
use matrix_domain::AccountId;
use matrix_sdk_store_encryption::StoreCipher;
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

#[cfg(all(test, unix))]
#[path = "persistence_tests.rs"]
mod tests;

#[cfg(all(test, unix))]
#[path = "cached_history_tests.rs"]
mod cached_history_tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreError {
    UnsafePath,
    Io,
    LockedOrCorrupt,
    AccountMismatch,
    AlreadyExists,
    WeakPassphrase,
    Busy,
}

#[cfg(any(test, target_os = "ios", target_os = "macos"))]
pub(crate) struct PosterGate {
    pub(crate) enabled: std::sync::atomic::AtomicBool,
    pub(crate) decoding: std::sync::Arc<tokio::sync::Mutex<()>>,
}

#[cfg(any(test, target_os = "ios", target_os = "macos"))]
impl PosterGate {
    fn new() -> Self {
        Self { enabled: std::sync::atomic::AtomicBool::new(true), decoding: std::sync::Arc::new(tokio::sync::Mutex::new(())) }
    }
}

#[cfg(any(test, target_os = "ios", target_os = "macos"))]
pub(crate) struct PosterPause {
    gate: std::sync::Arc<PosterGate>,
    committed: bool,
    _drained: Option<tokio::sync::OwnedMutexGuard<()>>,
}

#[cfg(any(test, target_os = "ios", target_os = "macos"))]
impl PosterPause {
    pub(crate) fn commit(&mut self) { self.committed = true; }
}

#[cfg(any(test, target_os = "ios", target_os = "macos"))]
impl Drop for PosterPause {
    fn drop(&mut self) {
        if !self.committed {
            self.gate.enabled.store(true, std::sync::atomic::Ordering::Release);
        }
    }
}

/// One caller-allocated local account directory beneath an explicit private root.
/// No implicit OS paths, secret retention, Debug, Clone or logging.
pub struct AccountStore {
    pub(crate) account_id: AccountId,
    pub(crate) path: PathBuf,
    _lock: fs::File,
    #[cfg(any(test, target_os = "ios", target_os = "macos"))]
    poster_guard: std::sync::Arc<PosterGate>,
    pub(crate) avatars: std::sync::Arc<crate::avatar_cache::AvatarCache>,
}

/// `version` field of `session.sealed`; the iOS NSE reader pins its own copy (contract test in persistence_tests.rs).
pub(crate) const SEALED_VERSION: u64 = 1;

impl AccountStore {
    /// The caller-allocated identity this store was created or opened for.
    pub fn account_id(&self) -> AccountId {
        self.account_id
    }

    /// Explicit opt-in durable password login; passphrase is never persisted.
    pub async fn password_login(
        self,
        homeserver: crate::discovery::HomeserverUrl,
        user_id: &str,
        password: &str,
        passphrase: &str,
    ) -> Result<crate::auth::AccountSession, crate::auth::AuthError> {
        let http = crate::auth::http_builder_for(&homeserver)
            .build()
            .map_err(|_| crate::auth::AuthError::Transport)?;
        self.password_login_with_http(homeserver, user_id, password, passphrase, http)
            .await
    }

    pub(crate) async fn password_login_with_http(
        self,
        homeserver: crate::discovery::HomeserverUrl,
        user_id: &str,
        password: &str,
        passphrase: &str,
        http: reqwest::Client,
    ) -> Result<crate::auth::AccountSession, crate::auth::AuthError> {
        use crate::auth::{AccountSession, AuthError};
        crate::auth::check_login_name(user_id)?;
        if passphrase.chars().count() < 16
            || fs::read_dir(&self.path)
                .map_err(|_| AuthError::Storage)?
                .any(|entry| entry.map_or(true, |e| e.file_name() != ".lock"))
        {
            return Err(AuthError::Storage);
        }
        let client = self.client(&homeserver, passphrase, http).await?;
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            client
                .matrix_auth()
                .login_username(user_id, password)
                .initial_device_display_name(crate::auth::DEVICE_NAME)
                .send(),
        )
        .await
        .map_err(|_| AuthError::Transport)?
        .map_err(|error| {
            use matrix_sdk::ruma::api::error::ErrorKind;
            match error.client_api_error_kind() {
                Some(ErrorKind::Forbidden) => AuthError::CredentialsRejected,
                Some(ErrorKind::LimitExceeded { .. }) => AuthError::RateLimited,
                _ => AuthError::LoginFailed,
            }
        })?;
        let mut session = AccountSession {
            account_id: self.account_id,
            client: Some(client),
            store: None,
        };
        let identity = session.whoami().await?;
        if !crate::auth::is_same_user(user_id, identity.user_id()) {
            return Err(AuthError::IdentityMismatch);
        }
        let sdk_session = session
            .client
            .as_ref()
            .and_then(|c| c.matrix_auth().session())
            .ok_or(AuthError::LoggedOut)?;
        self.seal(
            passphrase,
            &json!({"homeserver": homeserver.as_str(), "session": sdk_session}),
        )
        .map_err(|_| AuthError::Storage)?;
        session.store = Some(self);
        Ok(session)
    }

    /// Decrypt before opening SDK stores, then confirm the exact user/device remotely.
    pub async fn restore(
        self,
        passphrase: &str,
    ) -> Result<crate::auth::AccountSession, crate::auth::AuthError> {
        self.restore_with(passphrase, |homeserver| {
            crate::auth::http_builder_for(homeserver).build().map_err(|_| crate::auth::AuthError::Transport)
        })
        .await
    }

    /// Explicit per-connection CA opt-in, e.g. a private homeserver's root.
    /// Adds trust without bypassing hostname, expiry or certificate verification.
    /// Does not mutate the OS trust store; never load a server-supplied certificate.
    pub async fn restore_with_trusted_root(
        self,
        passphrase: &str,
        pem: &[u8],
    ) -> Result<crate::auth::AccountSession, crate::auth::AuthError> {
        let cert =
            reqwest::Certificate::from_pem(pem).map_err(|_| crate::auth::AuthError::Transport)?;
        self.restore_with(passphrase, |homeserver| {
            crate::auth::with_trust_roots(crate::auth::http_builder_for(homeserver), vec![cert])
                .build()
                .map_err(|_| crate::auth::AuthError::Transport)
        })
        .await
    }

    pub(crate) async fn restore_with_http(
        self,
        passphrase: &str,
        http: reqwest::Client,
    ) -> Result<crate::auth::AccountSession, crate::auth::AuthError> {
        self.restore_with(passphrase, |_| Ok(http)).await
    }

    /// The HTTP client is built once the sealed homeserver is known: only a loopback `http://` one may speak plain HTTP.
    async fn restore_with(
        self,
        passphrase: &str,
        http: impl FnOnce(&crate::discovery::HomeserverUrl) -> Result<reqwest::Client, crate::auth::AuthError>,
    ) -> Result<crate::auth::AccountSession, crate::auth::AuthError> {
        use crate::auth::{AccountSession, AuthError};
        let value = self.unseal(passphrase).map_err(|_| AuthError::Storage)?;
        let homeserver = crate::discovery::HomeserverUrl::parse(
            value["homeserver"].as_str().ok_or(AuthError::Storage)?,
        )
        .map_err(|_| AuthError::Storage)?;
        let http = http(&homeserver)?;
        let sdk_session: matrix_sdk::authentication::matrix::MatrixSession =
            serde_json::from_value(value["session"].clone()).map_err(|_| AuthError::Storage)?;
        let expected = sdk_session.meta.clone();
        let client = self.client(&homeserver, passphrase, http).await?;
        client
            .restore_session(sdk_session)
            .await
            .map_err(|_| AuthError::Storage)?;
        let session = AccountSession {
            account_id: self.account_id,
            client: Some(client),
            store: Some(self),
        };
        // shortcut: a hanging network is cut at 3 s so saved rooms show; a slower valid server re-checks at sync.
        let checked = tokio::time::timeout(std::time::Duration::from_secs(3), session.whoami())
            .await
            .unwrap_or(Err(AuthError::Transport));
        match checked {
            Ok(identity)
                if identity.user_id() != expected.user_id.as_str()
                    || identity.device_id() != expected.device_id.as_str() =>
            {
                return Err(AuthError::IdentityMismatch);
            }
            // Unreachable homeserver: keep the saved login; a rejected token still fails.
            Err(AuthError::Transport) | Ok(_) => {}
            Err(error) => return Err(error),
        }
        Ok(session)
    }

    async fn client(
        &self,
        homeserver: &crate::discovery::HomeserverUrl,
        passphrase: &str,
        http: reqwest::Client,
    ) -> Result<matrix_sdk::Client, crate::auth::AuthError> {
        Self::private_directory(&self.path).map_err(|_| crate::auth::AuthError::Storage)?;
        Self::regular_files(&self.path).map_err(|_| crate::auth::AuthError::Storage)?;
        let client = matrix_sdk::Client::builder()
            .homeserver_url(homeserver.as_str())
            .disable_well_known_lookup(true)
            .respect_login_well_known(false)
            // Without it a room whose last event is not displayable has no latest event until opened, then jumps up.
            .with_enable_automatic_back_pagination(true)
            // Thread replies fetched by back-pagination must not count in the room badge.
            .with_threading_support(matrix_sdk::ThreadingSupport::Enabled { with_subscriptions: true })
            .http_client(http)
            // Like Element X: fetch a missing session key from the existing backup on first
            // decryption failure; never create backups or cross-signing on the account.
            .with_encryption_settings(matrix_sdk::encryption::EncryptionSettings {
                auto_enable_cross_signing: false,
                backup_download_strategy:
                    matrix_sdk::encryption::BackupDownloadStrategy::AfterDecryptionFailure,
                auto_enable_backups: false,
            })
            .request_config(
                matrix_sdk::config::RequestConfig::new()
                    .retry_limit(0)
                    .timeout(std::time::Duration::from_secs(10)),
            )
            .sqlite_store(&self.path, Some(passphrase))
            .search_index_store(self.search_store(passphrase).await?)
            .build()
            .await
            .map_err(|_| crate::auth::AuthError::Storage)?;
        // Cached thumbnails, pictures and videos: 30 days since last access; 500 MB is enforced only at cleanup, which the SDK runs by
        // itself on the first cache call after start and then daily (so the cache can exceed it in between).
        // `max_file_size` stays at the 20 MiB default: a larger picture or video is never cached.
        // A failure here only leaves the SDK default policy: the account must still open.
        let policy = matrix_sdk::media::MediaRetentionPolicy::new()
            .with_max_cache_size(Some(500 * 1024 * 1024))
            .with_last_access_expiry(Some(std::time::Duration::from_secs(30 * 24 * 3600)));
        if client.media().set_media_retention_policy(policy).await.is_err() {
            tracing::warn!("media retention policy not applied");
        }
        Ok(client)
    }

    /// The message index, in its own private directory, encrypted with a random key kept in the account's SDK state store
    /// (itself sealed by the store passphrase): the passphrase never reaches the index.
    async fn search_store(&self, passphrase: &str) -> Result<matrix_sdk::search_index::SearchIndexStoreKind, crate::auth::AuthError> {
        use crate::auth::AuthError;
        let dir = self.search_dir();
        let key = self.search_key(passphrase, &dir).await?;
        match crate::fsx::create_private_dir(&dir) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Self::private_directory(&dir).map_err(|_| AuthError::Storage)?,
            Err(_) => return Err(AuthError::Storage),
        }
        #[cfg(target_os = "ios")]
        crate::search_index::protect(&dir).map_err(|_| AuthError::Storage)?;
        Ok(crate::search_index::store_kind(&dir, &key))
    }

    /// The index key: 32 random bytes (hex) made at the first opening and saved in the SDK state store, sealed by a
    /// `StoreCipher` bound to the passphrase (`set_custom_value` encrypts only the name, never the value). A wrong
    /// passphrase fails the read and leaves the index alone. An index found without a stored key was made with the old
    /// passphrase-derived key: it is deleted first (the key is saved after, so a crash in between repeats the deletion)
    /// and the backfill rebuilds it.
    async fn search_key(&self, passphrase: &str, dir: &Path) -> Result<zeroize::Zeroizing<String>, crate::auth::AuthError> {
        use matrix_sdk::{SqliteStateStore, StateStore};
        use crate::auth::AuthError;
        const NAME: &[u8] = b"gnobbi.search_index_key";
        let state = SqliteStateStore::open(&self.path, Some(passphrase)).await.map_err(|_| AuthError::Storage)?;
        if let Some(saved) = state.get_custom_value(NAME).await.map_err(|_| AuthError::Storage)? {
            let record: Value = serde_json::from_slice(&saved).map_err(|_| AuthError::Storage)?;
            let exported: Vec<u8> = serde_json::from_value(record["cipher"].clone()).map_err(|_| AuthError::Storage)?;
            let payload: Vec<u8> = serde_json::from_value(record["payload"].clone()).map_err(|_| AuthError::Storage)?;
            let cipher = StoreCipher::import(passphrase, &exported).map_err(|_| AuthError::Storage)?;
            return cipher.decrypt_value::<String>(&payload).map(zeroize::Zeroizing::new).map_err(|_| AuthError::Storage);
        }
        let mut random = zeroize::Zeroizing::new([0u8; 32]);
        getrandom::fill(&mut *random).map_err(|_| AuthError::Storage)?;
        let key: zeroize::Zeroizing<String> = zeroize::Zeroizing::new(random.iter().map(|b| format!("{b:02x}")).collect());
        match fs::remove_dir_all(dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(AuthError::Storage),
            _ => (),
        }
        let cipher = StoreCipher::new().map_err(|_| AuthError::Storage)?;
        let record = json!({
            "cipher": cipher.export(passphrase).map_err(|_| AuthError::Storage)?,
            "payload": cipher.encrypt_value(&*key).map_err(|_| AuthError::Storage)?,
        });
        let bytes = serde_json::to_vec(&record).map_err(|_| AuthError::Storage)?;
        state.set_custom_value(NAME, bytes).await.map_err(|_| AuthError::Storage)?;
        Ok(key)
    }

    pub fn create(root: &Path, account_id: AccountId) -> Result<Self, StoreError> {
        Self::private_directory(root)?;
        let path = root.join(format!("account-{}", account_id.as_u64()));
        crate::fsx::create_private_dir(&path)
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    StoreError::AlreadyExists
                } else {
                    StoreError::Io
                }
            })?;
        let lock = Self::lock(&path)?;
        #[cfg(any(test, target_os = "ios", target_os = "macos"))]
        Self::purge_posters(&path)?;
        Ok(Self {
            account_id,
            avatars: std::sync::Arc::new(crate::avatar_cache::AvatarCache::new(avatar_dir(&path))),
            path,
            _lock: lock,
            #[cfg(any(test, target_os = "ios", target_os = "macos"))]
            poster_guard: std::sync::Arc::new(PosterGate::new()),
        })
    }

    pub fn open(root: &Path, account_id: AccountId) -> Result<Self, StoreError> {
        Self::private_directory(root)?;
        let path = root.join(format!("account-{}", account_id.as_u64()));
        Self::private_directory(&path)?;
        Self::regular_files(&path)?;
        let lock = Self::lock(&path)?;
        #[cfg(any(test, target_os = "ios", target_os = "macos"))]
        Self::purge_posters(&path)?;
        Ok(Self {
            account_id,
            avatars: std::sync::Arc::new(crate::avatar_cache::AvatarCache::new(avatar_dir(&path))),
            path,
            _lock: lock,
            #[cfg(any(test, target_os = "ios", target_os = "macos"))]
            poster_guard: std::sync::Arc::new(PosterGate::new()),
        })
    }

    #[cfg(any(test, target_os = "ios", target_os = "macos"))]
    fn purge_posters(path: &Path) -> Result<(), StoreError> {
        let mut name = path.file_name().unwrap_or_default().to_owned();
        name.push("-video");
        let parent = path.with_file_name(name);
        match fs::symlink_metadata(&parent) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(StoreError::Io),
            Ok(_) => Self::private_directory(&parent)?,
        }
        match fs::remove_dir_all(parent.join("poster-tmp")) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(StoreError::Io),
        }
    }

    fn lock(path: &Path) -> Result<fs::File, StoreError> {
        let file = crate::fsx::private_file(
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false),
        )
        .open(path.join(".lock"))
            .map_err(|_| StoreError::Io)?;
        file.try_lock().map_err(|_| StoreError::Busy)?;
        Ok(file)
    }

    fn regular_files(path: &Path) -> Result<(), StoreError> {
        for entry in fs::read_dir(path).map_err(|_| StoreError::UnsafePath)? {
            let meta = fs::symlink_metadata(entry.map_err(|_| StoreError::UnsafePath)?.path())
                .map_err(|_| StoreError::UnsafePath)?;
            if !meta.is_file() || !crate::fsx::single_link(&meta) {
                return Err(StoreError::UnsafePath);
            }
        }
        Ok(())
    }

    pub(crate) fn private_directory(path: &Path) -> Result<(), StoreError> {
        let meta = fs::symlink_metadata(path).map_err(|_| StoreError::UnsafePath)?;
        if !path.is_absolute()
            || !meta.is_dir()
            || !crate::fsx::mode_is(&meta, 0o700)
            || !crate::fsx::is_canonical(path)
        {
            return Err(StoreError::UnsafePath);
        }
        Ok(())
    }

    #[cfg(any(test, target_os = "ios", target_os = "macos"))]
    pub(crate) async fn pause_posters(&self) -> PosterPause {
        let mut pause = PosterPause { gate: self.poster_guard.clone(), committed: false, _drained: None };
        // Reject queued decoders before waiting; cancellation restores the gate via Drop.
        pause.gate.enabled.store(false, std::sync::atomic::Ordering::Release);
        pause._drained = Some(pause.gate.decoding.clone().lock_owned().await);
        pause
    }

    #[cfg(any(test, target_os = "ios", target_os = "macos"))]
    pub(crate) fn poster_context(&self) -> Option<(PathBuf, fs::File, std::sync::Arc<PosterGate>)> {
        let parent = self.video_dir();
        match crate::fsx::create_private_dir(&parent) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(_) => return None,
        }
        Self::private_directory(&parent).ok()?;
        let dir = parent.join("poster-tmp");
        match crate::fsx::create_private_dir(&dir) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(_) => return None,
        }
        Self::private_directory(&dir).ok()?;
        Some((dir, self._lock.try_clone().ok()?, self.poster_guard.clone()))
    }

    /// Parent of the private `video-tmp` dir; created 0700 on first use, removed at logout.
    pub(crate) fn video_dir(&self) -> PathBuf {
        let mut name = self.path.file_name().unwrap_or_default().to_owned();
        name.push("-video");
        self.path.with_file_name(name)
    }

    /// The message index (encrypted, see `search_index`): next to the account, removed at logout.
    pub(crate) fn search_dir(&self) -> PathBuf {
        let mut name = self.path.file_name().unwrap_or_default().to_owned();
        name.push("-search");
        self.path.with_file_name(name)
    }

    pub(crate) fn forget(&self) -> Result<(), StoreError> {
        Self::private_directory(&self.path)?;
        for dir in [self.avatars.dir().to_owned(), self.video_dir(), self.search_dir()] {
            match fs::remove_dir_all(dir) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(StoreError::Io),
                _ => (),
            }
        }
        // The credential goes first, then the whole saved cache (state, crypto, events, media).
        let mut names = vec![std::ffi::OsString::from("session.sealed")];
        for entry in fs::read_dir(&self.path).map_err(|_| StoreError::Io)? {
            let name = entry.map_err(|_| StoreError::Io)?.file_name();
            if name != ".lock" && name != "session.sealed" {
                names.push(name);
            }
        }
        for name in names {
            match fs::remove_file(self.path.join(name)) {
                Ok(()) => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(_) => return Err(StoreError::Io),
            }
        }
        crate::fsx::sync_dir(&self.path).map_err(|_| StoreError::Io)
    }

    pub(crate) fn seal(&self, passphrase: &str, value: &Value) -> Result<(), StoreError> {
        if passphrase.chars().count() < 16 {
            return Err(StoreError::WeakPassphrase);
        }
        Self::private_directory(&self.path)?;
        let cipher = StoreCipher::new().map_err(|_| StoreError::LockedOrCorrupt)?;
        let export = cipher
            .export(passphrase)
            .map_err(|_| StoreError::LockedOrCorrupt)?;
        let encrypted = cipher
            .encrypt_value(&json!({"account": self.account_id.as_u64(), "value": value}))
            .map_err(|_| StoreError::LockedOrCorrupt)?;
        let bytes =
            serde_json::to_vec(&json!({"version": SEALED_VERSION, "cipher": export, "payload": encrypted}))
                .map_err(|_| StoreError::LockedOrCorrupt)?;
        // Publish only a fully written encrypted record; never overwrite another session.
        let pending = self.path.join("session.pending");
        let mut file = crate::fsx::private_file(fs::OpenOptions::new().write(true).create_new(true))
            .open(&pending)
            .map_err(|_| StoreError::AlreadyExists)?;
        let result = (|| {
            file.write_all(&bytes).map_err(|_| StoreError::Io)?;
            file.sync_all().map_err(|_| StoreError::Io)?;
            crate::fsx::publish_new(&pending, &self.path.join("session.sealed"))
                .map_err(|_| StoreError::AlreadyExists)?;
            crate::fsx::sync_dir(&self.path)
                .map_err(|_| StoreError::Io)
        })();
        let cleanup = crate::fsx::remove_pending(&pending).map_err(|_| StoreError::Io);
        result.and(cleanup)
    }

    pub(crate) fn unseal(&self, passphrase: &str) -> Result<Value, StoreError> {
        Self::unseal_at(&self.path, self.account_id, passphrase)
    }

    /// Read-only check of the local phrase against an account directory (no store lock needed).
    pub(crate) fn unseal_at(dir: &Path, account_id: AccountId, passphrase: &str) -> Result<Value, StoreError> {
        Self::private_directory(dir)?;
        let path = dir.join("session.sealed");
        let meta = fs::symlink_metadata(&path).map_err(|_| StoreError::Io)?;
        if !meta.is_file() || !crate::fsx::mode_is(&meta, 0o600) || meta.len() > 1_048_576 {
            return Err(StoreError::UnsafePath);
        }
        let mut bytes = Vec::new();
        fs::File::open(path)
            .map_err(|_| StoreError::Io)?
            .take(1_048_577)
            .read_to_end(&mut bytes)
            .map_err(|_| StoreError::Io)?;
        if bytes.len() > 1_048_576 {
            return Err(StoreError::UnsafePath);
        }
        let record: Value =
            serde_json::from_slice(&bytes).map_err(|_| StoreError::LockedOrCorrupt)?;
        if record["version"] != SEALED_VERSION {
            return Err(StoreError::LockedOrCorrupt);
        }
        let exported: Vec<u8> = serde_json::from_value(record["cipher"].clone())
            .map_err(|_| StoreError::LockedOrCorrupt)?;
        let payload: Vec<u8> = serde_json::from_value(record["payload"].clone())
            .map_err(|_| StoreError::LockedOrCorrupt)?;
        let cipher =
            StoreCipher::import(passphrase, &exported).map_err(|_| StoreError::LockedOrCorrupt)?;
        let plain: Value = cipher
            .decrypt_value(&payload)
            .map_err(|_| StoreError::LockedOrCorrupt)?;
        if plain["account"].as_u64() != Some(account_id.as_u64()) {
            return Err(StoreError::AccountMismatch);
        }
        Ok(plain["value"].clone())
    }
}

/// Beside the account dir, not inside it: that dir may hold regular files only.
fn avatar_dir(account: &Path) -> PathBuf {
    let mut name = account.file_name().unwrap_or_default().to_owned();
    name.push("-avatars");
    account.with_file_name(name)
}
