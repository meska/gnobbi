//! The open viewer near the oldest loaded picture asks the chat for older history and keeps going until the SDK says the start is reached.
//! Pages are fed by hand, as the engine answers them; the viewer is drawn by nobody (only the session's rules are covered).
use super::*;
use matrix_desktop::HistoryStatus;
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::history::{HistoryEvent, HistoryPage, HistoryRequest, HistoryResult, Media, MediaKind};
use matrix_engine::{RoomInfo, RoomListDiff, RoomSummary};
use std::num::NonZeroUsize;

struct Rig { s: Session, rx: matrix_engine::Receiver<HistoryRequest>, tx: matrix_engine::Sender<HistoryResult>, asked: Vec<HistoryRequest> }

fn scope() -> RoomScope { RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!bots:t.invalid") } }
fn id(n: &str) -> EventId { EventId::new(format!("${n}:t.invalid")) }

fn event(n: &str, image: bool) -> HistoryEvent {
    HistoryEvent {
        forwarded: false, poll: None, location: None, redacted: false, event_id: id(n), body: "text".into(), outgoing: false,
        timestamp_ms: 1, sender: matrix_engine::history::HistorySender::new("@peer:t.invalid", None), video: None, audio: None,
        styles: Vec::new(), mentions: Vec::new(), highlighted: false, thread: None, thread_root: None, reply_to: None,
        status: false, status_row: None, reactions: Vec::new(), utd: false, attachment_name: None, attachment_size: None,
        media: image.then(|| Media { kind: MediaKind::Image, label: "Image".into(), animated: false, encrypted: false, dims: None, album: None, thumb: None, sticker: None }),
    }
}

impl Rig {
    /// The room open with `first` (images, oldest first) loaded and more history behind it.
    fn new(first: &[&str]) -> Self {
        let dir = std::env::temp_dir().join(format!("gnobbi-viewer-paging-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
        let _ = std::fs::remove_dir_all(&dir);
        let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
        s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
        s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope(), name: "Bots".into(), unread: 0, info: RoomInfo { joined_members: 2, preview: Some("x".into()), ..Default::default() } })));
        s.draft_scope = Some(scope());
        let (tx_req, rx) = matrix_engine::bounded::<HistoryRequest>(NonZeroUsize::new(64).unwrap());
        let (tx, rx_res) = matrix_engine::bounded::<HistoryResult>(NonZeroUsize::new(64).unwrap());
        s.route = Some((tx_req, rx_res));
        s.sidebar.select_outside_view(&scope());
        let mut rig = Self { s, rx, tx, asked: Vec::new() };
        let open = rig.drive().pop().expect("open request");
        rig.answer(&open, first.iter().map(|n| event(n, true)).collect(), Some("t0"));
        rig
    }
    /// One session tick: the history requests it sent.
    fn drive(&mut self) -> Vec<HistoryRequest> {
        self.s.drive_history();
        self.asked.extend(std::iter::from_fn(|| self.rx.try_recv().ok()));
        std::mem::take(&mut self.asked)
    }
    fn answer(&mut self, request: &HistoryRequest, events: Vec<HistoryEvent>, next: Option<&str>) {
        let tag = request.tag.clone();
        self.tx.try_send(HistoryResult { tag: tag.clone(), page: Ok(HistoryPage { tag, events, next: next.map(str::to_owned), local: Vec::new() }) }).ok().unwrap();
        self.s.drive_history();
        // The tail read the app does after a page (no cursor, not an older page) is answered empty, as a quiet room does; an older page asked is left in the queue.
        let mut kept = Vec::new();
        while let Ok(r) = self.rx.try_recv() {
            if r.before.is_none() && !r.open {
                let tag = r.tag.clone();
                self.tx.try_send(HistoryResult { tag: tag.clone(), page: Ok(HistoryPage { tag, events: Vec::new(), next: None, local: Vec::new() }) }).ok().unwrap();
            } else { kept.push(r); }
        }
        self.s.drive_history();
        self.asked.extend(kept);
        self.asked.extend(std::iter::from_fn(|| self.rx.try_recv().ok()));
    }
    fn fail(&mut self, request: &HistoryRequest) {
        let tag = request.tag.clone();
        self.tx.try_send(HistoryResult { tag, page: Err(matrix_engine::history::HistoryError::Transport) }).ok().unwrap();
        self.s.drive_history();
    }
    fn items(&self) -> Vec<String> { self.s.viewer_items().iter().map(|i| i.id.as_str().to_owned()).collect() }
}

fn names(v: &[&str]) -> Vec<String> { v.iter().map(|n| format!("${n}:t.invalid")).collect() }

/// (a) On the oldest loaded picture the chat is asked for older history.
#[test]
fn near_the_oldest_loaded_picture_older_history_is_asked_for() {
    let mut r = Rig::new(&["a", "b", "c", "d", "e"]);
    r.s.open_viewer(id("a"), false, "a.png".into());
    let sent = r.drive();
    assert_eq!(sent.len(), 1, "one request");
    assert!(sent[0].before.is_some() && !sent[0].open, "an older page, from the cursor");
}

/// (b) The new pictures join the list before the open one: the viewer stays on its picture and no longer asks.
#[test]
fn older_pictures_arrive_without_moving_the_viewer() {
    let mut r = Rig::new(&["a", "b", "c", "d", "e"]);
    r.s.open_viewer(id("a"), false, "a.png".into());
    let req = r.drive().pop().unwrap();
    r.answer(&req, ["o1", "o2", "o3", "o4", "o5"].iter().map(|n| event(n, true)).collect(), Some("t1"));
    assert_eq!(r.s.viewer.as_ref().unwrap().id, id("a"), "still on A");
    assert_eq!(r.items().iter().position(|i| *i == id("a").as_str()), Some(5), "five older ones before it");
    assert!(r.drive().is_empty(), "A is no longer near the start: no request");
}

/// (c) The SDK says the start is reached: the viewer stops at the edge, no request now or later.
#[test]
fn at_the_start_of_the_timeline_nothing_more_is_asked() {
    let mut r = Rig::new(&["a", "b", "c"]);
    r.s.open_viewer(id("a"), false, "a.png".into());
    let req = r.drive().pop().unwrap();
    r.answer(&req, vec![event("o1", true)], None);
    assert!(matches!(r.s.history.status(), HistoryStatus::Start));
    for _ in 0..10 { assert!(r.drive().is_empty(), "nothing asked after the start"); }
    assert_eq!(r.items(), names(&["o1", "a", "b", "c"]));
}

/// (d) A page in flight: no second request however many ticks pass.
#[test]
fn a_page_in_flight_is_not_asked_twice() {
    let mut r = Rig::new(&["a", "b", "c"]);
    r.s.open_viewer(id("a"), false, "a.png".into());
    assert_eq!(r.drive().len(), 1);
    for _ in 0..10 { assert!(r.drive().is_empty(), "still waiting for the first"); }
}

/// (e) Pages with no picture do not stop the viewer at the edge, and a room with endless such pages does not loop.
#[test]
fn empty_passes_neither_block_nor_loop() {
    let mut r = Rig::new(&["a", "b", "c"]);
    r.s.open_viewer(id("a"), false, "a.png".into());
    let mut req = r.drive().pop().unwrap();
    for n in 0..10 {
        r.answer(&req, vec![event(&format!("t{n}"), false)], Some("more"));
        req = r.drive().pop().unwrap_or_else(|| panic!("page {n} brought no picture and the viewer still sits at the edge: asked again"));
    }
    r.answer(&req, vec![event("o1", true)], Some("more"));
    assert_eq!(r.items(), names(&["o1", "a", "b", "c"]), "the picture behind the text arrived");
    // Only text from here on: the asking stops by itself.
    let mut asked = 0;
    while let Some(req) = r.drive().pop() {
        asked += 1;
        assert!(asked < 200, "endless pagination");
        r.answer(&req, vec![event(&format!("x{asked}"), false)], Some("more"));
    }
    assert!(asked > 0 && asked < 100, "bounded: {asked}");
}

/// A page that failed is asked again after a pause, a few times.
#[test]
fn a_failed_page_is_asked_again_after_a_pause_not_in_a_loop() {
    let mut r = Rig::new(&["a", "b", "c"]);
    r.s.open_viewer(id("a"), false, "a.png".into());
    let req = r.drive().pop().unwrap();
    r.fail(&req);
    assert!(r.drive().is_empty(), "not at once");
    let mut again = 0;
    for _ in 0..10 {
        r.s.viewer_failed_at = r.s.viewer_failed_at.map(|t| t - std::time::Duration::from_secs(5));
        if let Some(req) = r.drive().pop() { again += 1; r.fail(&req); }
    }
    assert!((1..=5).contains(&again), "retried {again} times");
}
