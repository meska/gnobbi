use super::*;
use serde_json::json;
use std::{
    cell::Cell,
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
};

fn msg(id: &str, content: Value) -> Value {
    json!({"type":"m.room.message","event_id":id,"sender":"@al:s","origin_server_ts":10,"content":content})
}

fn names(items: &[SharedItem]) -> Vec<&str> {
    items.iter().map(|i| i.event_id.as_str()).collect()
}

#[test]
fn each_tab_takes_only_its_own_messages() {
    let events = [
        msg("$img", json!({"msgtype":"m.image","body":"a.png","url":"mxc://s/a","info":{"w":4,"h":3}})),
        msg("$vid", json!({"msgtype":"m.video","body":"v.mp4","url":"mxc://s/v","info":{"duration":65000}})),
        msg("$pdf", json!({"msgtype":"m.file","body":"caption","filename":"doc.pdf","url":"mxc://s/d","info":{"size":2048}})),
        msg("$voice", json!({"msgtype":"m.audio","body":"voice","url":"mxc://s/o","org.matrix.msc3245.voice":{}})),
        msg("$song", json!({"msgtype":"m.audio","body":"song.mp3","url":"mxc://s/s"})),
        msg("$link", json!({"msgtype":"m.text","body":"guarda (https://example.org/x?a=1)."})),
        msg("$text", json!({"msgtype":"m.text","body":"niente da vedere"})),
        json!({"type":"m.room.member","event_id":"$m","sender":"@al:s","origin_server_ts":1,"content":{}}),
    ];
    let of = |tab| events.iter().filter_map(|e| classify(tab, e)).collect::<Vec<_>>();
    let media = of(SharedTab::Media);
    assert_eq!(names(&media), ["$img", "$vid"]);
    assert_eq!((media[0].kind, media[1].kind, media[1].duration_ms), (SharedKind::Image, SharedKind::Video, Some(65000)));
    let files = of(SharedTab::Files);
    assert_eq!(names(&files), ["$pdf", "$song"]);
    assert_eq!((files[0].name.as_str(), files[0].size), ("doc.pdf", Some(2048)));
    let links = of(SharedTab::Links);
    assert_eq!(names(&links), ["$link"]);
    assert_eq!(links[0].url.as_deref(), Some("https://example.org/x?a=1"));
}

#[test]
fn stickers_and_gifs_are_listed_with_the_pictures() {
    let sticker = json!({"type":"m.sticker","event_id":"$st","sender":"@al:s","origin_server_ts":11,"content":{"body":"ciao","url":"mxc://s/st","info":{"mimetype":"image/webp","size":9}}});
    let gif = msg("$gif", json!({"msgtype":"m.image","body":"a.gif","url":"mxc://s/g","info":{"mimetype":"image/gif"}}));
    for e in [&sticker, &gif] {
        assert_eq!(classify(SharedTab::Media, e).map(|i| i.kind), Some(SharedKind::Image));
        assert!(classify(SharedTab::Files, e).is_none() && classify(SharedTab::Links, e).is_none());
    }
    let live = live_of(false, std::slice::from_ref(&sticker));
    assert_eq!(live.added.iter().map(|(t, i)| (*t, i.event_id.as_str())).collect::<Vec<_>>(), [(SharedTab::Media, "$st")]);
    // A plain room's server must not drop them.
    assert_eq!(filter(SharedTab::Media, false).types, Some(vec!["m.room.message".to_owned(), "m.sticker".to_owned()]));
}

#[test]
fn redacted_messages_and_edits_are_never_listed() {
    let mut gone = msg("$gone", json!({"msgtype":"m.image","body":"a.png"}));
    gone["unsigned"] = json!({"redacted_because": {"type": "m.room.redaction"}});
    let edit = msg("$edit", json!({"msgtype":"m.text","body":"* https://a.example","m.relates_to":{"rel_type":"m.replace","event_id":"$x"}}));
    assert!(classify(SharedTab::Media, &gone).is_none());
    assert!(classify(SharedTab::Links, &edit).is_none());
}

#[test]
fn urls_need_a_scheme_and_a_host() {
    assert_eq!(first_url("vedi HTTPS://Example.org/p, ok"), Some("HTTPS://Example.org/p"));
    assert_eq!(first_url("<http://a.example>"), Some("http://a.example"));
    assert_eq!(first_url("http:// vuoto e www.example.org e ftp://x.example"), None);
    assert_eq!(first_url("è così: àèìòù"), None);
}

#[test]
fn only_a_plain_room_lets_the_server_filter() {
    let plain = filter(SharedTab::Media, false);
    assert_eq!(plain.types, Some(vec!["m.room.message".to_owned(), "m.sticker".to_owned()]));
    assert_eq!(plain.url_filter, Some(UrlFilter::EventsWithUrl));
    assert_eq!(filter(SharedTab::Files, false).url_filter, Some(UrlFilter::EventsWithUrl));
    // A link has no `url` key: the body is read here.
    let links = filter(SharedTab::Links, false);
    assert_eq!((links.types.is_some(), links.url_filter), (true, None));
    let sealed = filter(SharedTab::Media, true);
    assert_eq!((sealed.types, sealed.url_filter), (None, None));
}

fn text_page(i: usize) -> Vec<Value> {
    vec![msg(&format!("$t{i}"), json!({"msgtype":"m.text","body":"solo testo"}))]
}

#[tokio::test]
async fn a_pass_reads_at_most_ten_pages_when_nothing_matches() {
    let calls = Cell::new(0);
    let (items, next, done) = pass(SharedTab::Media, None, |from| {
        calls.set(calls.get() + 1);
        let n = calls.get();
        async move {
            assert_eq!(from, (n > 1).then(|| format!("t{}", n - 1)));
            Ok((text_page(n), Some(format!("t{n}"))))
        }
    })
    .await
    .unwrap();
    assert_eq!(calls.get(), PASS_PAGES);
    // The next pass starts where this one stopped.
    assert_eq!((items.len(), next.as_deref(), done), (0, Some("t10"), false));
}

#[tokio::test]
async fn a_pass_ends_with_the_room_and_stops_early_when_it_has_enough() {
    let calls = Cell::new(0);
    let (items, next, done) = pass(SharedTab::Media, None, |_| {
        calls.set(calls.get() + 1);
        let last = calls.get() == 3;
        async move { Ok((vec![msg("$i", json!({"msgtype":"m.image","body":"a.png"}))], (!last).then(|| "n".to_owned()))) }
    })
    .await
    .unwrap();
    assert_eq!((calls.get(), items.len(), next, done), (3, 3, None, true));

    let calls = Cell::new(0);
    let (items, _, done) = pass(SharedTab::Media, None, |_| {
        calls.set(calls.get() + 1);
        async move { Ok(((0..20).map(|i| msg(&format!("$i{i}"), json!({"msgtype":"m.image","body":"a.png"}))).collect(), Some("n".to_owned()))) }
    })
    .await
    .unwrap();
    assert_eq!((calls.get(), items.len(), done), (2, 40, false));
}

#[tokio::test]
async fn a_failed_page_fails_the_pass() {
    assert!(pass(SharedTab::Media, None, |_| async { Err(()) }).await.is_err());
}

#[test]
fn link_text_is_cut_on_a_char_boundary() {
    let body = format!("https://example.org/x {}", "è".repeat(5000));
    let item = classify(SharedTab::Links, &msg("$l", json!({"msgtype":"m.text","body":body}))).unwrap();
    assert_eq!(item.name.chars().count(), 200);
    assert!(body.starts_with(&item.name));
    assert_eq!(item.url.as_deref(), Some("https://example.org/x"));
}

#[test]
fn the_sync_news_of_a_room_are_items_redactions_and_gaps() {
    let events = [
        msg("$img", json!({"msgtype":"m.image","body":"a.png"})),
        msg("$link", json!({"msgtype":"m.text","body":"https://example.org/x"})),
        msg("$text", json!({"msgtype":"m.text","body":"niente"})),
        json!({"type":"m.room.redaction","event_id":"$r1","redacts":"$old","content":{}}),
        json!({"type":"m.room.redaction","event_id":"$r2","content":{"redacts":"$older"}}),
    ];
    let live = live_of(false, &events);
    assert_eq!(live.added.iter().map(|(t, i)| (*t, i.event_id.as_str())).collect::<Vec<_>>(), [(SharedTab::Media, "$img"), (SharedTab::Links, "$link")]);
    assert_eq!(live.redacted, ["$old", "$older"]);
    assert!(!live.stale);
    assert!(live_of(true, &[]).stale, "a limited timeline");
    assert!(live_of(false, &[json!({"type":"m.room.encrypted","event_id":"$u","content":{}})]).stale, "an event not decrypted may be a media");
}

#[test]
fn live_items_go_in_by_time_without_duplicates_and_redacted_ones_leave() {
    let item = |id: &str, ts| SharedItem { ts, ..classify(SharedTab::Media, &msg(id, json!({"msgtype":"m.image","body":"a"}))).unwrap() };
    let mut items = vec![item("$c", 30), item("$b", 20), item("$a", 10)];
    let live = SharedLive { added: vec![(SharedTab::Media, item("$new", 40)), (SharedTab::Media, item("$b", 20)), (SharedTab::Files, item("$doc", 50))], redacted: vec!["$a".into()], stale: false };
    assert!(apply_live(&mut items, SharedTab::Media, &live));
    assert_eq!(names(&items), ["$new", "$c", "$b"]);
    assert!(!apply_live(&mut items, SharedTab::Media, &live), "the same news twice changes nothing");
}

#[test]
fn an_item_in_a_thread_carries_its_root() {
    let thread = msg("$t", json!({"msgtype":"m.image","body":"a","m.relates_to":{"rel_type":"m.thread","event_id":"$root"}}));
    let reply = msg("$r", json!({"msgtype":"m.image","body":"a","m.relates_to":{"m.in_reply_to":{"event_id":"$x"}}}));
    assert_eq!(classify(SharedTab::Media, &thread).unwrap().thread_root.as_deref(), Some("$root"));
    assert_eq!(classify(SharedTab::Media, &reply).unwrap().thread_root, None);
}

/// The knobs of `dated_server`, turned while it runs.
struct Server {
    requests: std::sync::Mutex<Vec<String>>,
    /// The room holds `$p1` to `$p{newest}`.
    newest: AtomicUsize,
    /// What `timestamp_to_event` answers: 200 (found), 404 (past the live end) or 400.
    lookup: AtomicUsize,
}

fn server(newest: usize, lookup: usize) -> Arc<Server> {
    Arc::new(Server { requests: Default::default(), newest: newest.into(), lookup: lookup.into() })
}

/// A room of pictures, `$p1` the oldest, served two per page (a pass reads twenty). A date jump lands before `$p5`.
/// Tokens are positions: `t4` is between `$p4` and `$p5`. Every request line is kept.
fn dated_server(server: Arc<Server>) -> String {
    use std::io::{BufRead, Read, Write};
    let picture = |n: usize| json!({"type":"m.room.message","event_id":format!("$p{n}"),"sender":"@bob:test","origin_server_ts":n * 1000,
        "content":{"msgtype":"m.image","body":"a.png","url":"mxc://s/a"}});
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    std::thread::spawn(move || {
        for mut stream in listener.incoming().map_while(Result::ok) {
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let (mut first, mut line, mut length) = (String::new(), String::new(), 0);
            reader.read_line(&mut first).unwrap();
            while reader.read_line(&mut line).unwrap() > 2 {
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                line.clear();
            }
            reader.read_exact(&mut vec![0; length]).unwrap();
            let param = |name: &str| first.split(['?', '&', ' ']).find_map(|p| p.strip_prefix(name)).map(str::to_owned);
            let (status, body) = if first.contains("/sync") {
                ("200 OK", json!({"next_batch":"s","rooms":{"join":{"!r:test":{}}}}))
            } else if first.contains("/timestamp_to_event") && server.lookup.load(SeqCst) == 200 {
                ("200 OK", json!({"event_id":"$p5","origin_server_ts":5000}))
            } else if first.contains("/timestamp_to_event") && server.lookup.load(SeqCst) == 400 {
                ("400 Bad Request", json!({"errcode":"M_UNKNOWN","error":""}))
            } else if first.contains("/timestamp_to_event") {
                ("404 Not Found", json!({"errcode":"M_NOT_FOUND","error":""}))
            } else if first.contains("/context/") {
                ("200 OK", json!({"start":"t4","end":"t5","event":picture(5),"events_before":[],"events_after":[],"state":[]}))
            } else if first.contains("/messages") {
                server.requests.lock().unwrap().push(first.clone());
                let newest = server.newest.load(SeqCst);
                let from: usize = param("from=t").map_or(newest, |t| t.parse().unwrap());
                let (numbers, end): (Vec<usize>, usize) = if param("dir=").as_deref() == Some("f") {
                    ((from + 1..=newest).take(2).collect(), (from + 2).min(newest))
                } else {
                    ((1..=from).rev().take(2).collect(), from.saturating_sub(2))
                };
                let mut body = json!({"start": format!("t{from}"), "chunk": numbers.iter().map(|n| picture(*n)).collect::<Vec<_>>()});
                if !numbers.is_empty() && (param("dir=").as_deref() == Some("f") || end > 0) {
                    body["end"] = json!(format!("t{end}"));
                }
                ("200 OK", body)
            } else {
                server.requests.lock().unwrap().push(first.clone());
                ("404 Not Found", json!({"errcode":"M_NOT_FOUND","error":""}))
            };
            let body = body.to_string();
            let _ = write!(stream, "HTTP/1.1 {status}\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}", body.len());
        }
    });
    url
}

async fn dated_client(url: String) -> Client {
    use matrix_sdk::{authentication::matrix::MatrixSession, store::RoomLoadSettings};
    let client = Client::builder().homeserver_url(url).server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11]).build().await.unwrap();
    let session: MatrixSession = serde_json::from_value(json!({"user_id":"@alice:test","device_id":"D","access_token":"t"})).unwrap();
    client.matrix_auth().restore_session(session, RoomLoadSettings::default()).await.unwrap();
    client.sync_once(Default::default()).await.unwrap();
    client
}

async fn settled(rx: &mut watch::Receiver<SharedState>) -> SharedState {
    let busy = |s: &SharedState| s.more == MoreHits::Loading || s.jump.as_ref().is_some_and(|j| j.newer_more == MoreHits::Loading);
    tokio::time::timeout(std::time::Duration::from_secs(20), rx.wait_for(|s| !busy(s))).await.expect("settled").unwrap().clone()
}

#[tokio::test]
async fn a_date_jump_reads_what_is_older_and_then_pages_newer_up_to_the_live_end() {
    let server = server(9, 200);
    let client = dated_client(dated_server(server.clone())).await;
    let mut media = SharedMedia::jump(client, "!r:test".try_into().unwrap(), SharedTab::Media, 4_500);
    let mut rx = media.subscribe();
    let landed = settled(&mut rx).await;
    // Only what is older than the date, newest first, and the live end is still ahead.
    assert_eq!(names(&landed.items), ["$p4", "$p3", "$p2", "$p1"]);
    assert_eq!(landed.more, MoreHits::None, "the room's start");
    let jump = landed.jump.expect("the list knows it was opened on a date");
    assert_eq!((jump.before_ms, jump.newer_more), (4_500, MoreHits::Available));
    assert!(server.requests.lock().unwrap().iter().all(|r| !r.contains("/messages") || r.contains("from=t")), "nothing is read from the newest page");

    media.newer();
    let all = settled(&mut rx).await;
    assert_eq!(names(&all.items), ["$p9", "$p8", "$p7", "$p6", "$p5", "$p4", "$p3", "$p2", "$p1"]);
    assert_eq!(all.jump.unwrap().newer_more, MoreHits::None, "at the live end");
}

#[tokio::test]
async fn a_date_after_the_last_event_is_the_newest_page() {
    let client = dated_client(dated_server(server(9, 404))).await;
    let media = SharedMedia::jump(client, "!r:test".try_into().unwrap(), SharedTab::Media, 99_000);
    let found = settled(&mut media.subscribe()).await;
    assert_eq!(found.items.first().map(|i| i.event_id.as_str()), Some("$p9"));
    let jump = found.jump.expect("still a jump");
    assert_eq!((jump.newer, jump.newer_more), (None, MoreHits::None));
}

fn room() -> OwnedRoomId {
    "!r:test".try_into().unwrap()
}

/// `$p{newest}` down to `$p1`.
fn down_from(newest: usize) -> Vec<String> {
    (1..=newest).rev().map(|n| format!("$p{n}")).collect()
}

/// A list opened on a date and settled, against a server of nine pictures.
async fn dated(server: &Arc<Server>, before_ms: u64) -> (Client, SharedMedia, watch::Receiver<SharedState>) {
    let client = dated_client(dated_server(server.clone())).await;
    let media = SharedMedia::jump(client.clone(), room(), SharedTab::Media, before_ms);
    let mut rx = media.subscribe();
    settled(&mut rx).await;
    (client, media, rx)
}

async fn holding(rx: &mut watch::Receiver<SharedState>, count: usize) -> SharedState {
    tokio::time::timeout(std::time::Duration::from_secs(20), rx.wait_for(|s| s.items.len() == count)).await.unwrap_or_else(|_| panic!("never {count} items")).unwrap().clone()
}

fn gap() -> SharedLive {
    SharedLive { stale: true, ..Default::default() }
}

fn arrived(id: &str) -> (SharedTab, SharedItem) {
    (SharedTab::Media, SharedItem { ts: 99_000, ..classify(SharedTab::Media, &msg(id, json!({"msgtype":"m.image","body":"a"}))).unwrap() })
}

#[tokio::test]
async fn a_gap_in_a_dated_list_at_the_live_end_is_read_over() {
    let server = server(9, 404);
    let (_client, mut media, mut rx) = dated(&server, 99_000).await;
    // More than one pass arrived; the sync brings only the last one, and a second gap before the read is done.
    server.newest.store(60, SeqCst);
    media.apply_live(&SharedLive { added: vec![arrived("$p60")], ..gap() });
    media.apply_live(&gap());
    let all = holding(&mut rx, 60).await;
    assert_eq!(names(&all.items), down_from(60));
    assert_eq!(all.jump.expect("still a jump").newer_more, MoreHits::None);
}

#[tokio::test]
async fn a_gap_in_an_empty_dated_list_takes_the_newest_page_and_pages_on_from_it() {
    let server = server(0, 404);
    let (_client, mut media, mut rx) = dated(&server, 99_000).await;
    server.newest.store(30, SeqCst);
    media.apply_live(&gap());
    assert_eq!(holding(&mut rx, 20).await.more, MoreHits::Available, "one pass, not the whole room");
    media.more();
    assert_eq!(names(&holding(&mut rx, 30).await.items), down_from(30));
}

#[tokio::test]
async fn a_new_engine_reads_what_a_dated_list_at_the_live_end_missed() {
    let server = server(9, 404);
    let (client, media, rx) = dated(&server, 99_000).await;
    let held = rx.borrow().clone();
    drop(media);
    server.newest.store(12, SeqCst);
    let media = SharedMedia::resume(client, room(), SharedTab::Media, held);
    assert_eq!(names(&holding(&mut media.subscribe(), 12).await.items), down_from(12));
}

#[tokio::test]
async fn a_list_short_of_the_live_end_takes_only_redactions_from_the_sync() {
    let server = server(9, 200);
    let (_client, mut media, mut rx) = dated(&server, 4_500).await;
    let asked = server.requests.lock().unwrap().len();
    // `$p5` is the event at the date, not in the list yet.
    media.apply_live(&SharedLive { added: vec![arrived("$late")], redacted: vec!["$p2".into(), "$p5".into()], stale: true });
    assert_eq!(server.requests.lock().unwrap().len(), asked, "a gap ahead is paged, not read now");
    media.newer();
    let all = settled(&mut rx).await;
    assert_eq!(names(&all.items), ["$p9", "$p8", "$p7", "$p6", "$p4", "$p3", "$p1"]);
}

#[tokio::test]
async fn a_new_engine_goes_on_with_both_sides_of_a_date_jump() {
    let server = server(9, 200);
    let (client, media, rx) = dated(&server, 4_500).await;
    let mut held = rx.borrow().clone();
    drop(media);
    held.jump.as_mut().unwrap().newer_more = MoreHits::Loading;
    let mut media = SharedMedia::resume(client, room(), SharedTab::Media, held);
    let mut rx = media.subscribe();
    assert_eq!(rx.borrow().jump.as_ref().unwrap().newer_more, MoreHits::Available, "the read died with the old engine");
    media.newer();
    assert_eq!(names(&settled(&mut rx).await.items), down_from(9), "the event at the date is there too");
}

#[tokio::test]
async fn a_failed_date_lookup_is_asked_again_on_retry() {
    let server = server(9, 400);
    let (_client, mut media, mut rx) = dated(&server, 4_500).await;
    assert_eq!((rx.borrow().more, rx.borrow().items.len()), (MoreHits::Failed, 0));
    server.lookup.store(200, SeqCst);
    media.more();
    let landed = settled(&mut rx).await;
    assert_eq!(names(&landed.items), down_from(4));
    assert_eq!(landed.jump.unwrap().newer_more, MoreHits::Available);
}
