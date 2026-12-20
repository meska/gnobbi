//! «Sync status» of the debug mode: what the engine already reported (room-list status, send queue), kept per session.
//! No request of its own; the numbers count what this run saw plus the messages an earlier run left in the queue.
use matrix_desktop::i18n;
use matrix_engine::{RoomSyncStatus, sending::{SendEvent, SendNotice}};
use std::collections::HashMap;
use std::time::SystemTime;

#[derive(Default)]
pub struct SyncState {
    last_ok: Option<SystemTime>,
    last_error: Option<RoomSyncStatus>,
    ready: bool,
    /// Messages in the send queue: transaction → failed.
    queue: HashMap<matrix_domain::TransactionId, bool>,
}

impl SyncState {
    pub fn status(&mut self, s: RoomSyncStatus) {
        self.ready = s == RoomSyncStatus::Ready;
        match s {
            RoomSyncStatus::Ready => self.synced(),
            RoomSyncStatus::AuthenticationFailed | RoomSyncStatus::SyncFailed => self.last_error = Some(s),
            RoomSyncStatus::Connecting => {}
        }
    }

    /// Only updates received while the sync is ready count as activity.
    // shortcut: a sync round with nothing new reports nothing and leaves no trace here; upgrade if the engine reports every round.
    pub fn synced(&mut self) { if self.ready { self.last_ok = Some(SystemTime::now()); } }

    pub fn send(&mut self, e: &SendEvent) {
        match e {
            SendEvent::Result(r) => match &r.result {
                // Only a transaction that entered the queue can fail in it; an upload or a refusal before the queue is not counted.
                Err(err) if *err != matrix_engine::sending::SendError::Cancelled => {
                    if let Some(f) = self.queue.get_mut(&r.transaction_id) { *f = true; }
                }
                _ => { self.queue.remove(&r.transaction_id); }
            },
            SendEvent::Notice { transaction_id, notice, .. } => match notice {
                SendNotice::Queued | SendNotice::Retrying => { self.queue.insert(transaction_id.clone(), false); }
                SendNotice::Restored { failed, .. } => { self.queue.insert(transaction_id.clone(), *failed); }
                SendNotice::Cancelled => { self.queue.remove(transaction_id); }
                SendNotice::Edited { .. } => {}
            },
        }
    }

    /// The rows, already in the app language.
    pub fn rows(&self, sync: Option<RoomSyncStatus>, account: &str, rooms: usize) -> Vec<(String, String)> {
        let state = match sync {
            None => "Stopped",
            Some(RoomSyncStatus::Connecting) => "Connecting…",
            Some(RoomSyncStatus::Ready) => "Running",
            Some(_) => "Error",
        };
        let at = self.last_ok.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or_else(
            || "—".to_owned(),
            |d| matrix_desktop::time_fmt::date_time_in(d.as_millis() as u64, &chrono::Local, matrix_desktop::time_fmt::active()),
        );
        let error = match self.last_error {
            Some(RoomSyncStatus::AuthenticationFailed) => i18n::t("Sign-in failed"),
            Some(_) => i18n::t("Sync interrupted"),
            None => "—",
        };
        let failed = self.queue.values().filter(|f| **f).count();
        let queue = i18n::t("{pending} pending · {failed} failed").replace("{pending}", &(self.queue.len() - failed).to_string()).replace("{failed}", &failed.to_string());
        vec![
            (i18n::t("Sync").into(), i18n::t(state).into()),
            (i18n::t("Last successful sync").into(), at),
            (i18n::t("Last error").into(), error.into()),
            (i18n::t("Queued messages").into(), queue),
            (i18n::t("Account").into(), account.into()),
            (i18n::t("Rooms").into(), rooms.to_string()),
        ]
    }
}

/// The rows as plain text for the clipboard.
pub fn text(rows: &[(String, String)]) -> String {
    rows.iter().map(|(k, v)| format!("{k}: {v}\n")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_domain::{RoomScope, TransactionId};
    use matrix_engine::sending::SendError;

    fn scope() -> RoomScope { RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!r:x.invalid") } }

    fn notice(id: &str, notice: SendNotice) -> SendEvent {
        SendEvent::Notice { scope: scope(), transaction_id: TransactionId::new(id), notice }
    }

    #[test]
    fn queue_counts_follow_the_send_events() {
        let mut s = SyncState::default();
        s.send(&notice("a", SendNotice::Queued));
        s.send(&notice("b", SendNotice::Queued));
        s.send(&notice("c", SendNotice::Restored { body: String::new(), failed: true }));
        s.send(&notice("b", SendNotice::Cancelled));
        s.send(&SendEvent::Result(matrix_engine::sending::SendResult { scope: scope(), transaction_id: TransactionId::new("a"), result: Err(SendError::TooLarge) }));
        assert_eq!((s.queue.len(), s.queue.values().filter(|f| **f).count()), (2, 2));
        s.send(&notice("a", SendNotice::Retrying));
        assert_eq!(s.queue.values().filter(|f| **f).count(), 1);
    }

    #[test]
    fn an_error_for_a_transaction_never_queued_is_not_counted() {
        let mut s = SyncState::default();
        for id in ["x", "y", "z"] {
            s.send(&SendEvent::Result(matrix_engine::sending::SendResult { scope: scope(), transaction_id: TransactionId::new(id), result: Err(SendError::TooLarge) }));
        }
        assert_eq!(s.rows(None, "", 0)[3].1, queue_text(0, 0));
    }

    #[test]
    fn sync_status_cached_diff_does_not_count_until_ready_or_after_failure() {
        let mut s = SyncState::default();
        s.synced();
        assert_eq!(s.rows(None, "", 0)[1].1, "—");
        s.status(RoomSyncStatus::Ready);
        s.last_ok = Some(SystemTime::UNIX_EPOCH);
        s.synced();
        assert_ne!(s.last_ok, Some(SystemTime::UNIX_EPOCH));
        s.status(RoomSyncStatus::SyncFailed);
        let last = s.last_ok;
        s.synced();
        assert_eq!(s.last_ok, last);
    }

    #[test]
    fn a_room_list_update_sets_the_last_sync_time() {
        let mut s = SyncState::default();
        assert_eq!(s.rows(None, "", 0)[1].1, "—");
        s.status(RoomSyncStatus::Ready);
        s.last_ok = None;
        s.synced();
        assert_ne!(s.rows(None, "", 0)[1].1, "—");
    }

    #[test]
    fn rows_show_state_error_and_text_copies_them() {
        let mut s = SyncState::default();
        assert_eq!(s.rows(None, "@a:x.invalid", 3)[0].1, "Stopped");
        s.status(RoomSyncStatus::SyncFailed);
        let rows = s.rows(Some(RoomSyncStatus::SyncFailed), "@a:x.invalid", 3);
        assert_eq!((rows[0].1.as_str(), rows[2].1.as_str(), rows[1].1.as_str()), ("Error", "Sync interrupted", "—"));
        s.status(RoomSyncStatus::Ready);
        assert_ne!(s.rows(Some(RoomSyncStatus::Ready), "@a:x.invalid", 3)[1].1, "—");
        assert!(text(&rows).contains("Rooms: 3\n"));
    }

    /// Expected text in the current app language (the language is process-wide; the values come from the same table the rows use).
    fn queue_text(pending: usize, failed: usize) -> String {
        i18n::t("{pending} pending · {failed} failed").replace("{pending}", &pending.to_string()).replace("{failed}", &failed.to_string())
    }

    #[test]
    fn a_fresh_session_has_no_sync_no_error_an_empty_queue_and_may_have_no_account() {
        let s = SyncState::default();
        let rows = s.rows(None, "", 0);
        let values: Vec<&str> = rows.iter().map(|(_, v)| v.as_str()).collect();
        assert_eq!(values, [i18n::t("Stopped"), "—", "—", queue_text(0, 0).as_str(), "", "0"]);
        assert!(text(&rows).contains(&format!("{}: \n", i18n::t("Account"))), "{rows:?}");
    }

    #[test]
    fn connecting_is_neither_a_success_nor_an_error_and_an_auth_failure_is_named() {
        let mut s = SyncState::default();
        s.status(RoomSyncStatus::Connecting);
        assert_eq!((s.rows(Some(RoomSyncStatus::Connecting), "@a:x.invalid", 0)[1].1.as_str(), s.rows(None, "", 0)[2].1.as_str()), ("—", "—"));
        s.status(RoomSyncStatus::AuthenticationFailed);
        let rows = s.rows(Some(RoomSyncStatus::AuthenticationFailed), "@a:x.invalid", 0);
        assert_eq!((rows[0].1.as_str(), rows[2].1.as_str()), (i18n::t("Error"), i18n::t("Sign-in failed")));
        // Back to ready: the state is running again, the last error stays until the next one replaces it.
        s.status(RoomSyncStatus::Ready);
        let rows = s.rows(Some(RoomSyncStatus::Ready), "@a:x.invalid", 5);
        assert_eq!((rows[0].1.as_str(), rows[2].1.as_str(), rows[4].1.as_str(), rows[5].1.as_str()), (i18n::t("Running"), i18n::t("Sign-in failed"), "@a:x.invalid", "5"));
        assert_ne!(rows[1].1, "—");
    }

    #[test]
    fn the_queue_row_counts_pending_and_failed_from_the_send_events() {
        let mut s = SyncState::default();
        s.send(&notice("a", SendNotice::Queued));
        s.send(&notice("b", SendNotice::Restored { body: String::new(), failed: true }));
        s.send(&notice("c", SendNotice::Retrying));
        assert_eq!(s.rows(None, "", 0)[3].1, queue_text(2, 1));
        // A message the engine sent, one the user cancelled and a failed one that was cancelled all leave the queue.
        s.send(&SendEvent::Result(matrix_engine::sending::SendResult { scope: scope(), transaction_id: TransactionId::new("a"), result: Ok(matrix_domain::EventId::new("$e:x.invalid")) }));
        s.send(&notice("c", SendNotice::Cancelled));
        s.send(&notice("b", SendNotice::Cancelled));
        assert_eq!(s.rows(None, "", 0)[3].1, queue_text(0, 0));
    }
}
