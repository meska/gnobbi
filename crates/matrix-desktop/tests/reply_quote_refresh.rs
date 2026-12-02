use matrix_desktop::DemoHistory;
use matrix_domain::{AccountId, EventId, RoomId, RoomScope};
use matrix_engine::history::{HistoryEvent, HistorySender, ReplyRef, ReplyState};

fn reply(state: ReplyState, preview: Option<&str>) -> HistoryEvent {
    HistoryEvent {
        forwarded: false, redacted: false,
        event_id: EventId::new("$reply"),
        body: "risposta".into(),
        outgoing: false, timestamp_ms: 1,
        sender: HistorySender::new("@a:test", Some("a")),
        video: None, audio: None,
        styles: Vec::new(), mentions: Vec::new(), highlighted: false, poll: None, location: None, media: None,
        thread: None, thread_root: None,
        reply_to: Some(ReplyRef { event_id: EventId::new("$orig"), author: preview.map(|_| "Omar".into()), preview: preview.map(Into::into), placeholder: false, state }),
        status: false, status_row: None,
        utd: false, reactions: Vec::new(),
        attachment_name: None, attachment_size: None,
    }
}

/// The quote of a drawn reply follows the fetch: «Caricamento…» becomes the text, or «non disponibile», without reopening the room.
#[test]
fn a_drawn_quote_follows_its_fetch_without_reopening_the_room() {
    let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!r:test") };
    for (state, text) in [(ReplyState::Resolved, Some("testo originale")), (ReplyState::Unavailable, None)] {
        let done = || reply(state, text);
        let mut h = DemoHistory::new(scope.clone(), 0);
        h.append_server(vec![reply(ReplyState::Loading, None)]);
        assert_eq!(h.events()[0].reply_to.as_ref().unwrap().state, ReplyState::Loading);
        assert!(!h.refresh_server(vec![reply(ReplyState::Loading, None)]), "unchanged: no repaint");
        assert!(h.refresh_server(vec![done()]), "the quote changed: repaint");
        assert_eq!(h.events()[0].reply_to, done().reply_to);
    }
}
