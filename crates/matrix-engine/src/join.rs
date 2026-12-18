//! Join of a room that may take longer than one HTTP request (large federated rooms).
//!
//! A request timeout is NOT a failure: the server keeps joining and the sync delivers the room.
//! Directory joins try distinct candidates in order. If the outcome is uncertain, watch
//! membership until `JOIN_CONFIRM_WINDOW`. Spec: the JOIN_STATE_MACHINE notes.
use crate::operations::OperationError;
use matrix_domain::RoomScope;
use std::time::Duration;

/// How long after the click the join is watched before it is «non confermato».
pub const JOIN_CONFIRM_WINDOW: Duration = Duration::from_secs(150);
/// Time allowed for one join request; the server may still finish it after a timeout.
pub const JOIN_CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// Pause before the join request is sent again while watching.
pub const JOIN_RETRY: Duration = Duration::from_secs(15);
/// Period of the local membership recheck while watching (sync updates end the wait sooner).
pub const JOIN_RECHECK: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JoinPhase {
    /// Request timed out or got no answer: still in progress, not an error.
    Slow,
    /// Joined, also «was already joined».
    Joined(RoomScope),
    /// The operation cannot proceed: a definitive error or a homeserver rate limit.
    Refused(OperationError),
    /// Window over without proof of membership.
    Unconfirmed,
}

/// Definitive answers identifiable by status alone. A Matrix 5xx for a directory candidate is checked separately.
pub fn refusal_for_status(status: u16) -> Option<OperationError> {
    match status {
        400 => Some(OperationError::InvalidInput),
        403 => Some(OperationError::Forbidden),
        404 => Some(OperationError::Unavailable),
        _ => None,
    }
}

#[cfg(feature = "sdk")]
mod driver {
    use super::*;
    use crate::operations::{join_via, membership, Membership};
    use matrix_sdk::{
        ruma::{OwnedRoomId, OwnedRoomOrAliasId, OwnedServerName, RoomAliasId, RoomId},
        Client, RoomState,
    };
    use std::ops::ControlFlow::{Break, Continue};
    use tokio::{sync::broadcast, time::Instant};

    /// A Matrix-formed 5xx (Synapse 502 «Several servers failed») is the homeserver's own final word that the
    /// room's server did not answer: waiting for the 150 s window only delays the same error.
    fn refusal(error: &matrix_sdk::Error) -> Option<OperationError> {
        let status = error.as_client_api_error()?.status_code;
        if status.is_server_error() && error.client_api_error_kind().is_some() {
            return Some(OperationError::Transport);
        }
        refusal_for_status(status.as_u16())
    }

    /// Waits for proof of membership until `deadline`: a matching update, a positive `local` recheck every
    /// `recheck`, and at the end one `last` (server-side) check. `false` = unconfirmed.
    pub(crate) async fn confirm<U: Clone>(
        updates: broadcast::Receiver<U>,
        is_join: impl Fn(&U) -> bool,
        local: impl Fn() -> bool,
        last: impl AsyncFnOnce() -> bool,
        deadline: Instant,
        recheck: Duration,
    ) -> bool {
        let mut updates = Some(updates);
        loop {
            if local() {
                return true;
            }
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => return last().await,
                _ = tokio::time::sleep(recheck) => {}
                update = async {
                    match &mut updates {
                        Some(rx) => rx.recv().await,
                        None => std::future::pending().await,
                    }
                } => match update {
                    Ok(u) if is_join(&u) => return true,
                    Err(broadcast::error::RecvError::Closed) => updates = None,
                    _ => {}
                },
            }
        }
    }

    /// Joins through the SDK and reports `Slow` (at most once) through `emit`; returns the final phase.
    /// A room already joined, here or per the server, gives `Joined` without a new join request.
    /// A directory join submits each candidate once; it also watches for delayed confirmation.
    pub async fn join_tracked(
        client: &Client,
        account: matrix_domain::AccountId,
        target: &str,
        via: &[String],
        from_directory: bool,
        mut emit: impl FnMut(JoinPhase),
    ) -> JoinPhase {
        let deadline = Instant::now() + JOIN_CONFIRM_WINDOW;
        let Ok(target) = OwnedRoomOrAliasId::try_from(target.trim()) else {
            return JoinPhase::Refused(OperationError::InvalidInput);
        };
        let mut via = match join_via(&target, via) {
            Ok(via) => via,
            Err(e) => return JoinPhase::Refused(e),
        };
        let id: OwnedRoomId = if target.is_room_id() {
            match RoomId::parse(target.as_str()) {
                Ok(id) => id,
                Err(_) => return JoinPhase::Refused(OperationError::InvalidInput),
            }
        } else {
            let Ok(alias) = RoomAliasId::parse(target.as_str()) else {
                return JoinPhase::Refused(OperationError::InvalidInput);
            };
            match client.resolve_room_alias(&alias).await {
                Ok(r) => {
                    for s in r.servers {
                        if !via.contains(&s) {
                            via.push(s);
                        }
                    }
                    r.room_id
                }
                // No join was sent yet: «Riprova» is safe.
                Err(e) => {
                    return match e.as_client_api_error().and_then(|a| refusal_for_status(a.status_code.as_u16())) {
                        Some(r) => JoinPhase::Refused(r),
                        None => JoinPhase::Unconfirmed,
                    };
                }
            }
        };
        let scope = || RoomScope { account_id: account, room_id: matrix_domain::RoomId::new(id.as_str()) };
        let local = || client.get_room(&id).is_some_and(|r| r.state() == RoomState::Joined);
        // «Riprova» and double entry points land here: an existing membership is never joined again.
        // shortcut: an unreadable answer (Unknown, e.g. M_FORBIDDEN of a never-joined room) still joins, a join is idempotent server-side.
        if local() || matches!(membership(client, &id).await, Membership::Joined) {
            return JoinPhase::Joined(scope());
        }
        // Subscribed BEFORE the request: the sync can deliver the room while the request is still open.
        let updates = client.subscribe_to_room_updates(&id);
        let config = client.request_config();
        // The SDK would retry a 5xx inside the call until the timeout; this loop owns the retries.
        let config = config.disable_retry();
        let attempt = async |servers: &[OwnedServerName]| {
            let wait = if from_directory {
                JOIN_CALL_TIMEOUT.min(deadline.saturating_duration_since(Instant::now()))
            } else {
                JOIN_CALL_TIMEOUT
            };
            let join = client.join_room_by_id_or_alias_with_config(&target, servers, config);
            match tokio::time::timeout(wait, join).await {
                Ok(Ok(_)) => Break(JoinPhase::Joined(scope())),
                Ok(Err(e)) => {
                    // A 429 limits every candidate on this homeserver, not just this route.
                    if from_directory && e.as_client_api_error().is_some_and(|a| a.status_code.as_u16() == 429) {
                        return Break(JoinPhase::Refused(OperationError::Transport));
                    }
                    match refusal(&e) {
                        Some(reason) if !from_directory => Break(JoinPhase::Refused(reason)),
                        reason => Continue(reason),
                    }
                }
                Err(_elapsed) => Continue(None),
            }
        };
        if from_directory {
            // Some homeservers shuffle `via`. Send one candidate at a time; never replay it.
            let mut last_refusal = None;
            let mut uncertain = false;
            let groups = via.chunks(1).chain(via.is_empty().then_some(&via[..]));
            for servers in groups {
                if local() {
                    return JoinPhase::Joined(scope());
                }
                if Instant::now() >= deadline {
                    uncertain = true;
                    break;
                }
                match attempt(servers).await {
                    Break(done) => return done,
                    Continue(reason @ Some(_)) => last_refusal = reason,
                    Continue(None) => uncertain = true,
                }
            }
            if !uncertain && let Some(reason) = last_refusal {
                return JoinPhase::Refused(reason);
            }
        } else if let Break(done) = attempt(&via).await {
            return done;
        }
        emit(JoinPhase::Slow);
        // For manually entered addresses, keep retrying while no definitive response is available.
        let retry = async {
            loop {
                tokio::time::sleep(JOIN_RETRY).await;
                if let Break(done) = attempt(&via).await {
                    return done;
                }
            }
        };
        let confirmed = confirm(
            updates,
            |u| matches!(u, matrix_sdk::sync::RoomUpdate::Joined { .. }),
            local,
            async || matches!(membership(client, &id).await, Membership::Joined),
            deadline,
            JOIN_RECHECK,
        );
        tokio::select! {
            joined = confirmed => if joined { JoinPhase::Joined(scope()) } else { JoinPhase::Unconfirmed },
            done = retry, if !from_directory => done,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

        const W: Duration = JOIN_CONFIRM_WINDOW;

        #[test]
        fn matrix_gateway_error_is_final_but_a_proxy_error_is_not() {
            use matrix_sdk::ruma::api::{
                client::uiaa::UiaaResponse,
                error::{Error, ErrorBody, ErrorKind, FromHttpResponseError, StandardErrorBody},
            };
            let response = |body| {
                let error = Error::new(matrix_sdk::reqwest::StatusCode::BAD_GATEWAY, body);
                matrix_sdk::Error::Http(Box::new(matrix_sdk::HttpError::Api(Box::new(
                    FromHttpResponseError::Server(UiaaResponse::MatrixError(error)),
                ))))
            };
            let matrix = response(ErrorBody::Standard(StandardErrorBody::new(ErrorKind::Unknown, "Several servers failed".into())));
            let proxy = response(ErrorBody::Json(serde_json::json!({"message": "Bad gateway"})));
            assert_eq!(refusal(&matrix), Some(OperationError::Transport));
            assert_eq!(refusal(&proxy), None);
        }

        #[tokio::test(start_paused = true)]
        async fn sync_update_confirms_at_once() {
            let (tx, rx) = broadcast::channel(8);
            let start = Instant::now();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(40)).await;
                tx.send(true).unwrap();
            });
            assert!(confirm(rx, |u| *u, || false, async || false, start + W, JOIN_RECHECK).await);
            assert_eq!(start.elapsed(), Duration::from_secs(40));
        }

        #[tokio::test(start_paused = true)]
        async fn local_recheck_confirms_on_the_next_tick() {
            let (_tx, rx) = broadcast::channel::<bool>(8);
            let joined = std::sync::Arc::new(AtomicBool::new(false));
            let flag = joined.clone();
            let start = Instant::now();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(25)).await;
                flag.store(true, SeqCst);
            });
            assert!(confirm(rx, |u| *u, || joined.load(SeqCst), async || false, start + W, JOIN_RECHECK).await);
            assert_eq!(start.elapsed(), Duration::from_secs(30));
        }

        #[tokio::test(start_paused = true)]
        async fn nothing_in_the_window_is_unconfirmed_after_one_last_check() {
            let (_tx, rx) = broadcast::channel::<bool>(8);
            let asked = AtomicUsize::new(0);
            let start = Instant::now();
            let ok = confirm(rx, |u| *u, || false, async || { asked.fetch_add(1, SeqCst); false }, start + W, JOIN_RECHECK).await;
            assert!(!ok);
            assert_eq!((asked.load(SeqCst), start.elapsed()), (1, W));
        }

        #[tokio::test(start_paused = true)]
        async fn last_server_check_can_still_confirm() {
            let (_tx, rx) = broadcast::channel::<bool>(8);
            let ok = confirm(rx, |u| *u, || false, async || true, Instant::now() + W, JOIN_RECHECK).await;
            assert!(ok);
        }

        #[tokio::test(start_paused = true)]
        async fn closed_or_foreign_updates_do_not_spin_or_confirm() {
            let (tx, rx) = broadcast::channel(8);
            tx.send(false).unwrap(); // not a join
            drop(tx); // closed: polling only
            let start = Instant::now();
            assert!(!confirm(rx, |u| *u, || false, async || false, start + W, JOIN_RECHECK).await);
            assert_eq!(start.elapsed(), W);
        }
    }
}
#[cfg(feature = "sdk")]
pub use driver::join_tracked;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_definitive_4xx_refuse() {
        assert_eq!(refusal_for_status(403), Some(OperationError::Forbidden));
        assert_eq!(refusal_for_status(404), Some(OperationError::Unavailable));
        assert_eq!(refusal_for_status(400), Some(OperationError::InvalidInput));
        for slow in [408, 429, 500, 502, 504] {
            assert_eq!(refusal_for_status(slow), None, "{slow} is still in progress");
        }
    }
}
