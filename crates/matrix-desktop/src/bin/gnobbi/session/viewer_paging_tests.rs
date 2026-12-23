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

/// Lets the pauses (failed retry, page without pictures) run out.
fn age(r: &mut Rig) {
    let back = std::time::Duration::from_secs(40);
    r.s.viewer_failed_at = r.s.viewer_failed_at.map(|t| t - back);
    r.s.viewer_asked_at = r.s.viewer_asked_at.map(|t| t - back);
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

/// (e) Pages with no picture do not stop the viewer at the edge, whatever their number; the pause between them keeps it from looping, and only the real start ends it.
#[test]
fn empty_pages_neither_block_nor_loop() {
    let mut r = Rig::new(&["a", "b", "c"]);
    r.s.open_viewer(id("a"), false, "a.png".into());
    let mut req = r.drive().pop().unwrap();
    // 80 pages of text (the old ceiling was 40), one request per pause, never a burst.
    for n in 0..80 {
        r.answer(&req, vec![event(&format!("t{n}"), false)], Some("more"));
        assert!(r.drive().is_empty(), "page {n}: the pause is not over, nothing asked");
        age(&mut r);
        req = r.drive().pop().unwrap_or_else(|| panic!("page {n} brought no picture and the viewer still sits at the edge: asked again"));
    }
    r.answer(&req, vec![event("o1", true)], Some("more"));
    assert_eq!(r.items(), names(&["o1", "a", "b", "c"]), "the picture behind the text arrived");
    // Text up to the real start: asked until then, nothing after.
    let mut asked = 0;
    loop {
        age(&mut r);
        let Some(req) = r.drive().pop() else { break };
        asked += 1;
        assert!(asked < 500, "endless pagination");
        r.answer(&req, vec![event(&format!("x{asked}"), false)], if asked < 300 { Some("more") } else { None });
    }
    assert_eq!(asked, 300, "walked to the start");
    for _ in 0..20 { age(&mut r); assert!(r.drive().is_empty(), "nothing asked after the start"); }
}

/// A room of 250 pictures is walked back to the first one, one page at a time, the viewer staying on the picture it showed.
#[test]
fn a_room_of_250_pictures_is_walked_to_the_first() {
    let first: Vec<String> = (226..=250).map(|n| format!("p{n}")).collect();
    let mut r = Rig::new(&first.iter().map(String::as_str).collect::<Vec<_>>());
    r.s.open_viewer(id("p226"), false, "p226.png".into());
    let mut next: u32 = 225;
    let mut asked = 0;
    loop {
        age(&mut r);
        let sent = r.drive();
        assert!(sent.len() <= 1, "a request per tick at most: {}", sent.len());
        let Some(req) = sent.into_iter().next() else { break };
        asked += 1;
        let page: Vec<_> = (next.saturating_sub(24).max(1)..=next).map(|n| event(&format!("p{n}"), true)).collect();
        next = next.saturating_sub(25);
        r.answer(&req, page, if next > 0 { Some("more") } else { None });
        let (before, shown) = (r.items().iter().position(|i| *i == r.s.viewer.as_ref().unwrap().id.as_str()).unwrap(), r.s.viewer.as_ref().unwrap().id.clone());
        assert!(before >= 24 || next == 0, "the new pictures joined before the one shown, which kept its id");
        for _ in 0..before { r.s.step_viewer(-1); } // the user swipes back to the oldest one
        assert_ne!(r.s.viewer.as_ref().unwrap().id, shown);
    }
    assert_eq!(asked, 9);
    let items = r.items();
    assert_eq!((items.len(), items.first().map(String::as_str)), (250, Some("$p1:t.invalid")));
    assert_eq!(r.s.viewer.as_ref().unwrap().id, id("p1"), "the swipes reached the first picture of the room");
}

/// A page that failed is asked again after a pause, with no ceiling on the tries (the pause grows), and never in a burst.
#[test]
fn a_failed_page_is_asked_again_after_a_pause_not_in_a_loop() {
    let mut r = Rig::new(&["a", "b", "c"]);
    r.s.open_viewer(id("a"), false, "a.png".into());
    let req = r.drive().pop().unwrap();
    r.fail(&req);
    for _ in 0..50 { assert!(r.drive().is_empty(), "not at once, whatever the number of ticks"); }
    let mut again = 0;
    for _ in 0..24 {
        age(&mut r);
        if let Some(req) = r.drive().pop() { again += 1; r.fail(&req); }
    }
    assert!(again >= 12, "{again} tries: still asked after twelve failures, the viewer at the edge does not give up while the SDK has more");
    assert!(r.s.viewer_retry_wait().is_some_and(|w| w <= VIEWER_RETRY_MAX), "the pause is bounded");
}

/// Answers the older pages the viewer asks for, `per_page` pictures and one text each, until it stops or `max` pages; the number asked.
fn walk(r: &mut Rig, per_page: usize, max: usize) -> usize {
    let mut asked = 0;
    loop {
        age(r);
        let Some(req) = r.drive().pop() else { break };
        asked += 1;
        if asked >= max { break; }
        let ev: Vec<_> = (0..per_page).map(|k| event(&format!("p{asked}_{k}"), true)).chain(std::iter::once(event(&format!("txt{asked}"), false))).collect();
        r.answer(&req, ev, if asked < max - 1 { Some("more") } else { None });
    }
    asked
}


/// A picture that is not in the chat's list (opened from a thread panel) asks for nothing.
#[test]
fn a_picture_outside_the_list_asks_for_no_history() {
    let mut r = Rig::new(&["a", "b", "c", "d", "e"]);
    r.s.open_viewer(id("zz"), false, "zz.png".into());
    assert_eq!(walk(&mut r, 1, 300), 0);
}

/// The tail read failed and the viewer sits at the start: no read per tick, the failed tail is not an older page to retry.
#[test]
fn a_failed_tail_read_is_not_hammered_by_the_viewer() {
    let mut r = Rig::new(&["a", "b", "c"]);
    r.s.open_viewer(id("a"), false, "a.png".into());
    let req = r.drive().pop().unwrap();
    r.answer(&req, vec![event("o1", true)], None);
    r.s.history.activity(&scope());
    let mut reads = 0;
    for _ in 0..200 {
        age(&mut r);
        for req in r.drive() { reads += 1; r.fail(&req); }
    }
    assert!(reads <= 3, "{reads} reads in 200 ticks");
}

/// The pause is a wake-up for the interface, not a comparison made only when something else repaints.
#[test]
fn the_retry_pause_wakes_the_interface() {
    let mut r = Rig::new(&["a", "b", "c"]);
    r.s.open_viewer(id("a"), false, "a.png".into());
    assert!(r.s.viewer_retry_wait().is_none(), "nothing failed");
    let req = r.drive().pop().unwrap();
    r.fail(&req);
    r.drive();
    assert!(r.s.viewer_retry_wait().is_some_and(|w| w <= VIEWER_RETRY_PAUSE), "a wake-up within the pause");
}

/// After the retries are spent the user's own step asks again.
#[test]
fn a_step_of_the_user_rearms_the_retries() {
    let mut r = Rig::new(&["a", "b", "c"]);
    r.s.open_viewer(id("b"), false, "b.png".into());
    let req = r.drive().pop().unwrap();
    r.fail(&req);
    for _ in 0..20 { age(&mut r); if let Some(req) = r.drive().pop() { r.fail(&req); } }
    assert!(r.s.viewer_retries >= 3);
    r.s.step_viewer(-1);
    age(&mut r);
    let mut asked = 0;
    for _ in 0..20 { age(&mut r); if let Some(req) = r.drive().pop() { asked += 1; r.fail(&req); } }
    assert!(asked > 0, "the step rearmed the retries");
}

/// Pictures sparse among long runs of text: 3 gaps of 60 pages (1500 events each, past the old ceiling of 40) are all crossed.
#[test]
fn sparse_pictures_behind_long_text_runs_are_reached() {
    let mut r = Rig::new(&["a", "b", "c"]);
    r.s.open_viewer(id("a"), false, "a.png".into());
    for round in 0..3 {
        for n in 0..60 {
            age(&mut r);
            let req = r.drive().pop().unwrap_or_else(|| panic!("round {round} page {n}: stopped"));
            r.answer(&req, vec![event(&format!("t{round}_{n}"), false)], Some("more"));
        }
        age(&mut r);
        let req = r.drive().pop().unwrap_or_else(|| panic!("round {round}: stopped before the picture"));
        r.answer(&req, vec![event(&format!("o{round}"), true)], Some("more"));
    }
    assert_eq!(r.items().len(), 6);
}

/// A picture that arrives at the END of the chat (or a removal) is no reason to ask for older pages again.
#[test]
fn a_new_picture_at_the_end_does_not_restart_the_counter() {
    let mut r = Rig::new(&["a", "b", "c"]);
    r.s.open_viewer(id("a"), false, "a.png".into());
    assert_eq!(walk(&mut r, 0, 30), 29, "text only, walked to the start");
    for round in 0..3 {
        r.s.history.activity(&scope());
        for q in r.drive().into_iter().filter(|q| q.before.is_none()) {
            let tag = q.tag.clone();
            r.tx.try_send(HistoryResult { tag: tag.clone(), page: Ok(HistoryPage { tag, events: vec![event(&format!("new{round}"), true)], next: None, local: Vec::new() }) }).ok().unwrap();
            r.s.drive_history();
        }
        assert!(r.drive().iter().all(|q| q.before.is_none()), "round {round}: an older page was asked");
    }
    assert!(r.items().len() > 3, "the new pictures are in the list");
}

#[test]
fn closing_the_viewer_during_the_pause_stops_the_wake() {
    let mut r = Rig::new(&["a", "b", "c"]);
    r.s.open_viewer(id("a"), false, "a.png".into());
    let req = r.drive().pop().unwrap();
    r.fail(&req);
    r.drive();
    assert!(r.s.viewer_retry_wait().is_some_and(|w| w <= std::time::Duration::from_secs(1)), "viewer open: the pause is running");
    r.s.close_viewer();
    r.drive();
    assert_eq!(r.s.viewer_retry_wait(), None, "no viewer: no wake-up at every frame");
}

#[test]
fn reopening_the_same_picture_rearms_the_retries() {
    let mut r = Rig::new(&["a", "b", "c", "d", "e", "f"]);
    r.s.open_viewer(id("a"), false, "a.png".into());
    let req = r.drive().pop().unwrap();
    r.fail(&req);
    for _ in 0..20 { age(&mut r); if let Some(q) = r.drive().pop() { r.fail(&q); } }
    r.s.close_viewer();
    r.s.open_viewer(id("a"), false, "a.png".into());
    let mut after = 0;
    for _ in 0..20 { age(&mut r); for q in r.drive() { after += 1; r.fail(&q); } }
    assert!(after >= 1, "reopening retries again");
}

/// Walking past hundreds of pictures does not keep a texture for each: the thumbnails over the budget and out of sight go; the viewer's window, the rows on screen and what is not a still stay.
#[test]
fn a_walk_past_hundreds_of_pictures_keeps_the_thumbnails_bounded() {
    let ctx = egui::Context::default();
    let mut r = Rig::new(&["a", "b", "c", "d", "e"]);
    r.s.open_viewer(id("c"), false, "c.png".into());
    let tex = |n: &str| ctx.load_texture(n, egui::ColorImage::filled([600, 600], egui::Color32::GRAY), Default::default());
    for n in ["a", "b", "c", "d", "e"].into_iter().map(String::from).chain((0..400).map(|n| format!("m{n}"))) {
        r.s.pictures.insert(id(&n), tex(&n));
        r.s.still.insert(id(&n));
    }
    r.s.pictures.insert(id("gif"), tex("gif")); // moving: it has its own cap
    r.s.heights.on_screen = vec![id("m7")];
    let bytes = |s: &Session| s.pictures.values().map(|t| t.size()[0] * t.size()[1] * 4).sum::<usize>();
    let cap = matrix_desktop::thumb_cache::cap_bytes(crate::mobile::touch());
    assert!(bytes(&r.s) > 2 * cap, "the walk went over the budget");
    r.s.trim_pictures();
    assert!(bytes(&r.s) <= 2 * cap, "{} bytes after the trim", bytes(&r.s));
    for kept in ["a", "b", "c", "d", "e", "m7", "gif"] { assert!(r.s.pictures.contains_key(&id(kept)), "{kept} stays"); }
    assert_eq!(r.s.pictures.len(), 7, "the rest went");
    // Without a viewer the chat's pictures are not touched.
    r.s.close_viewer();
    for n in 0..400 { r.s.pictures.insert(id(&format!("z{n}")), tex("z")); r.s.still.insert(id(&format!("z{n}"))); }
    r.s.trim_pictures();
    assert_eq!(r.s.pictures.len(), 407);
}
