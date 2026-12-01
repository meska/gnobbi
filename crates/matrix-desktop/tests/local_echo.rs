//! An own message shows as a row the moment the engine lists it as a local echo, and the server's copy takes its place once.
use matrix_desktop::{DemoHistory, DemoSendState};
use matrix_domain::{AccountId, EventId, RoomId, RoomScope, TimelineId, TransactionId};
use matrix_engine::history::{HistoryEvent, HistorySender, LocalEcho};

fn event(id: &str, body: &str) -> HistoryEvent {
    HistoryEvent {
        forwarded: false,
        poll: None, location: None,
        redacted: false,
        event_id: EventId::new(id),
        body: body.into(),
        outgoing: true,
        timestamp_ms: 1_700_000_000_000,
        sender: HistorySender::new("@me:test", None),
        video: None,
        audio: None,
        styles: Vec::new(), mentions: Vec::new(), highlighted: false,
        thread: None, thread_root: None, reply_to: None,
        status: false, status_row: None,
        reactions: Vec::new(), utd: false,
        attachment_name: None,
        attachment_size: None, media: None,
    }
}

fn echo(txn: &str, failed: bool) -> LocalEcho {
    LocalEcho { transaction_id: TransactionId::new(txn), failed, event: event(&format!("${txn}"), "ciao") }
}

fn rows() -> DemoHistory {
    DemoHistory::new(RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!r:test") }, 0)
}

#[test]
fn local_echo_is_a_pending_row_then_the_servers_copy_replaces_it_once() {
    let mut rows = rows();
    assert!(rows.project_local(vec![echo("t1", false)]));
    assert_eq!(rows.events().len(), 1);
    let row = &rows.events()[0];
    assert_eq!((row.send_state, &row.id.id, row.outgoing), (Some(DemoSendState::Pending), &TimelineId::Pending(TransactionId::new("t1")), true));
    // The same read again changes nothing.
    assert!(!rows.project_local(vec![echo("t1", false)]));
    assert_eq!(rows.events().len(), 1);
    // The queue gave up: the same row says so.
    assert!(rows.project_local(vec![echo("t1", true)]));
    assert_eq!(rows.events()[0].send_state, Some(DemoSendState::Failed));
    // The server's copy arrives with the read that no longer lists the echo: one row, delivered.
    rows.append_server(vec![event("$real", "ciao")]);
    assert!(rows.project_local(Vec::new()));
    assert_eq!(rows.events().len(), 1);
    assert_eq!((rows.events()[0].send_state, &rows.events()[0].id.id), (None, &TimelineId::Server(EventId::new("$real"))));
}
