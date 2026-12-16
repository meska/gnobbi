#![cfg(feature = "sdk")]
#![recursion_limit = "512"]
//! Message search of ALL rooms (`MessageSearch::everywhere`, the room list's «Messaggi» section) on a
//! disposable Synapse, two synthetic accounts, each with its own encrypted index directory next to its
//! store. Scenarios print `QA <name> PASS|FAIL detail`; `MEASURE` lines carry the time of the backfill.
//! Driver: PROBE_TARGET=global_search_qa PROBE_TEST=global_search_scenarios|global_search_backfill
//! PROBE_SERVER=synapse PROBE_FEATURES=sdk python3 tools/timeline_probe.py
use matrix_engine::{
    message_search::{DEBOUNCE, MessageSearch},
    operations::{MessageHit, MessageSearchState, MessageSource},
    sdk::{
        Client, Room,
        reqwest::Certificate,
        ruma::{
            OwnedEventId, OwnedRoomId,
            api::client::room::create_room::v3::{CreationContent, Request as CreateRoomRequest, RoomPreset},
            assign,
            events::{
                InitialStateEvent,
                room::{
                    encryption::RoomEncryptionEventContent,
                    message::{ReplacementMetadata, RoomMessageEventContent},
                },
            },
            serde::Raw,
        },
        sliding_sync::VersionBuilder,
    },
    sdk_ui::{sync_service::SyncService, timeline::RoomExt},
};
use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

const PASS: &str = "synthetic-passphrase-alice-1";

fn report(failed: &mut Vec<String>, name: &str, ok: bool, detail: String) {
    eprintln!("QA {name} {} {detail}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        failed.push(name.to_owned());
    }
}

async fn until<T>(what: &str, secs: u64, mut f: impl AsyncFnMut() -> Option<T>) -> Option<T> {
    let start = Instant::now();
    loop {
        if let Some(v) = f().await {
            return Some(v);
        }
        if start.elapsed() > Duration::from_secs(secs) {
            eprintln!("timeout: {what}");
            return None;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

fn index_dir(store: &Path) -> PathBuf {
    store.with_file_name(format!("{}-search", store.file_name().unwrap().to_str().unwrap()))
}

/// A client as the engine builds it: sqlite store, and the index next to it, encrypted with the same passphrase.
async fn build(config: &serde_json::Value, store: &Path, url: Option<&str>) -> Client {
    let ca = Certificate::from_pem(&std::fs::read(config["ca"].as_str().unwrap()).unwrap()).unwrap();
    std::fs::create_dir_all(store).unwrap();
    std::fs::create_dir_all(index_dir(store)).unwrap();
    let mut b = Client::builder()
        .homeserver_url(url.unwrap_or(config["url"].as_str().unwrap()))
        .add_root_certificates(vec![ca])
        .sliding_sync_version_builder(VersionBuilder::DiscoverUnstable)
        // The disposable server shares a busy machine: a join can take longer than the default 30 s.
        .request_config(matrix_engine::sdk::config::RequestConfig::new().timeout(Duration::from_secs(180)))
        .sqlite_store(store, Some(PASS))
        .search_index_store(matrix_engine::search_index::store_kind(&index_dir(store), PASS));
    if url.is_some() {
        b = b.server_versions([matrix_engine::sdk::ruma::api::MatrixVersion::V1_11]).sliding_sync_version_builder(VersionBuilder::None);
    }
    let c = b.build().await.unwrap();
    c
}

async fn login(c: &Client, config: &serde_json::Value, who: &str) {
    c.matrix_auth().login_username(config[format!("{who}_mxid")].as_str().unwrap(), config[format!("{who}_password")].as_str().unwrap()).send().await.unwrap();
}

fn plain(body: &str) -> RoomMessageEventContent {
    RoomMessageEventContent::text_plain(body)
}

async fn send(room: &Room, body: &str) -> OwnedEventId {
    room.send(plain(body)).await.unwrap().response.event_id
}

fn room_request(encrypted: bool, invite: Option<&Client>) -> CreateRoomRequest {
    let mut creation = CreationContent::new();
    creation.federate = false;
    let mut req = assign!(CreateRoomRequest::new(), {
        preset: Some(RoomPreset::PrivateChat),
        invite: invite.map(|c| vec![c.user_id().unwrap().to_owned()]).unwrap_or_default(),
        creation_content: Some(Raw::new(&creation).unwrap()),
    });
    if encrypted {
        req.initial_state = vec![InitialStateEvent::with_empty_state_key(RoomEncryptionEventContent::with_recommended_defaults()).to_raw_any()];
    }
    req
}

/// A fresh service per try, until `ok` (sync and indexing are asynchronous).
async fn global_until(client: &Client, term: &str, ok: impl Fn(&MessageSearchState) -> bool) -> MessageSearchState {
    let mut last = MessageSearchState::Idle;
    for _ in 0..60 {
        let mut s = MessageSearch::everywhere(client.clone());
        let mut rx = s.subscribe();
        s.set_query(term);
        tokio::time::sleep(DEBOUNCE).await;
        last = tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                let state = rx.borrow_and_update().clone();
                if !matches!(state, MessageSearchState::Searching { .. }) {
                    return state;
                }
                rx.changed().await.unwrap();
            }
        })
        .await
        .expect("search never settled");
        if ok(&last) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    last
}

fn hits(s: &MessageSearchState) -> &[MessageHit] {
    match s {
        MessageSearchState::Results { hits, .. } => hits,
        _ => &[],
    }
}

fn ids(s: &MessageSearchState) -> Vec<String> {
    hits(s).iter().map(|h| h.event_id.clone()).collect()
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(files_under(&path));
        } else {
            out.push(path);
        }
    }
    out
}

fn bytes_under(dir: &Path) -> u64 {
    files_under(dir).iter().filter_map(|f| std::fs::metadata(f).ok()).map(|m| m.len()).sum()
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle))
}

#[test]
#[ignore = "requires the timeline_probe script"]
fn global_search_scenarios() {
    let config: serde_json::Value = serde_json::from_slice(&std::fs::read(std::env::var("FIXTURE_AUTH_CONFIG").unwrap()).unwrap()).unwrap();
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let (store_a, store_b) = (home.join("stores/alice-global"), home.join("stores/bob-global"));
    let mut failed = Vec::new();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let a = build(&config, &store_a, None).await;
        let b = build(&config, &store_b, None).await;
        login(&a, &config, "alice").await;
        login(&b, &config, "bob").await;
        let plain_id = a.create_room(room_request(false, Some(&b))).await.unwrap().room_id().to_owned();
        let enc_id = a.create_room(room_request(true, Some(&b))).await.unwrap().room_id().to_owned();
        // A room of bob alone: alice is not in it.
        let secret_id = b.create_room(room_request(false, None)).await.unwrap().room_id().to_owned();
        b.join_room_by_id(&plain_id).await.unwrap();
        b.join_room_by_id(&enc_id).await.unwrap();
        let (sa, sb) = (SyncService::builder(a.clone()).build().await.unwrap(), SyncService::builder(b.clone()).build().await.unwrap());
        sa.start().await;
        sb.start().await;
        let get = async |c: &Client, id: &OwnedRoomId| until("room", 60, async || c.get_room(id)).await.expect("room");
        let (pa, pb) = (get(&a, &plain_id).await, get(&b, &plain_id).await);
        let (ea, eb) = (get(&a, &enc_id).await, get(&b, &enc_id).await);
        let sb_room = get(&b, &secret_id).await;
        // Timelines keep the rooms' events decrypted in the cache, as the open app does.
        let (tl_pa, tl_ea) = (pa.timeline().await.unwrap(), ea.timeline().await.unwrap());
        let tl_eb = eb.timeline().await.unwrap();

        // ---- send, receive, find: unencrypted and encrypted room, from both rooms at once ----
        let p1 = send(&pa, "ciao pianeta uno").await;
        let e1 = send(&ea, "ciao cifrato due").await;
        let p2 = send(&pb, "ciao mondo tre").await;
        let e2 = send(&eb, "ciao cifrato quattro").await;
        until("encrypted bodies decrypted", 60, async || {
            let n = tl_ea.items().await.iter().filter_map(|i| i.as_event()).filter(|e| e.content().as_message().is_some_and(|m| m.body().contains("cifrato"))).count();
            (n == 2).then_some(())
        })
        .await;
        let want = [p1.to_string(), e1.to_string(), p2.to_string(), e2.to_string()];
        let all = global_until(&a, "ciao", |s| ids(s).len() == 4).await;
        let got: std::collections::HashSet<_> = ids(&all).into_iter().collect();
        report(&mut failed, "global.finds-both-kinds-of-room", got == want.iter().cloned().collect() && matches!(all, MessageSearchState::Results { source: MessageSource::LocalCache, .. }), format!("n={}", got.len()));
        let rooms: std::collections::HashSet<_> = hits(&all).iter().map(|h| h.room_id.clone()).collect();
        report(&mut failed, "global.hits-name-their-room", rooms == [plain_id.to_string(), enc_id.to_string()].into_iter().collect(), format!("{} rooms", rooms.len()));
        report(&mut failed, "global.newest-first", hits(&all).windows(2).all(|w| w[0].ts >= w[1].ts), String::new());
        report(&mut failed, "global.sender-and-excerpt", hits(&all).iter().all(|h| !h.sender_name.is_empty() && h.excerpt.contains("ciao") && !h.matches.is_empty()), String::new());
        report(&mut failed, "global.sender-name-not-raw-id", hits(&all).iter().any(|h| !h.sender_name.starts_with('@')), format!("{:?}", hits(&all).iter().map(|h| h.sender_name.clone()).collect::<Vec<_>>()));

        // ---- the word being typed, accents and case ----
        let city = send(&pa, "Una città bellissima").await;
        let by_prefix = global_until(&a, "bellis", |s| ids(s) == [city.to_string()]).await;
        report(&mut failed, "global.prefix-of-the-last-word", ids(&by_prefix) == [city.to_string()], String::new());
        let by_accent = global_until(&a, "CITTA bell", |s| ids(s) == [city.to_string()]).await;
        report(&mut failed, "global.accent-case-and-two-words", ids(&by_accent) == [city.to_string()], String::new());
        let odd = global_until(&a, "\"(a:b* -x", |s| !matches!(s, MessageSearchState::Searching { .. })).await;
        report(&mut failed, "global.query-syntax-is-just-text", matches!(odd, MessageSearchState::NoResults { .. }), String::new());
        let none = global_until(&a, "inesistente", |s| matches!(s, MessageSearchState::NoResults { .. })).await;
        report(&mut failed, "global.no-results", matches!(none, MessageSearchState::NoResults { .. }), String::new());
        let short = global_until(&a, "c", |_| true).await;
        report(&mut failed, "global.one-char-is-idle", short == MessageSearchState::Idle, String::new());

        // ---- edit: the latest version is what is found ----
        let edit = plain("salve rinnovato quattro").make_replacement(ReplacementMetadata::new(e2.clone(), None));
        eb.send(edit).await.unwrap();
        let renewed = global_until(&a, "rinnovato", |s| ids(s) == [e2.to_string()]).await;
        report(&mut failed, "global.edited-message-found-by-new-text", ids(&renewed) == [e2.to_string()] && hits(&renewed)[0].excerpt.contains("rinnovato") && !hits(&renewed)[0].excerpt.starts_with("* "), format!("{:?}", hits(&renewed).iter().map(|h| h.excerpt.clone()).collect::<Vec<_>>()));
        let old = global_until(&a, "cifrato", |s| ids(s) == [e1.to_string()]).await;
        report(&mut failed, "global.edited-message-not-found-by-old-text", ids(&old) == [e1.to_string()], format!("n={}", hits(&old).len()));

        // ---- redaction: the message leaves the results ----
        pb.redact(&p2, None, None).await.unwrap();
        let after = global_until(&a, "mondo", |s| matches!(s, MessageSearchState::NoResults { .. })).await;
        report(&mut failed, "global.redacted-message-disappears", matches!(after, MessageSearchState::NoResults { .. }), String::new());
        let still = global_until(&a, "pianeta", |s| ids(s) == [p1.to_string()]).await;
        report(&mut failed, "global.others-stay-after-a-redaction", ids(&still) == [p1.to_string()], String::new());

        // ---- the search of one room is the same index ----
        let mut one = MessageSearch::for_room(a.clone(), enc_id.clone());
        let mut rx = one.subscribe();
        one.set_query("rinnovato");
        tokio::time::sleep(DEBOUNCE).await;
        let state = tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                let s = rx.borrow_and_update().clone();
                if !matches!(s, MessageSearchState::Searching { .. }) {
                    return s;
                }
                rx.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        report(&mut failed, "room.encrypted-room-uses-the-index", ids(&state) == [e2.to_string()] && matches!(state, MessageSearchState::Results { source: MessageSource::LocalCache, .. }) && hits(&state)[0].room_id == enc_id.as_str(), String::new());

        // ---- encrypted at rest: no word of any message in any index file, a key file beside them ----
        let dir = index_dir(&store_a);
        let files = files_under(&dir);
        let leaked: Vec<_> = ["pianeta", "cifrato", "rinnovato", "bellissima", "città"].iter().filter(|w| files.iter().any(|f| contains(&std::fs::read(f).unwrap_or_default(), w.as_bytes()))).collect();
        let keyed = files.iter().filter(|f| f.file_name().is_some_and(|n| n == "seshat-index.key")).count();
        report(&mut failed, "index.no-message-word-in-clear", leaked.is_empty() && !files.is_empty(), format!("files={} leaked={leaked:?}", files.len()));
        report(&mut failed, "index.one-key-file-per-room", keyed >= 2, format!("keys={keyed}"));
        // Positive control: tantivy's meta.json is plain JSON when written in the clear; here it does not even parse.
        let metas: Vec<_> = files.iter().filter(|f| f.file_name().is_some_and(|n| n == "meta.json")).collect();
        report(&mut failed, "index.meta-json-is-not-readable-json", !metas.is_empty() && metas.iter().all(|f| serde_json::from_slice::<serde_json::Value>(&std::fs::read(f).unwrap()).is_err()), format!("meta files={}", metas.len()));

        // ---- two accounts: separate directories, separate results ----
        let bob_secret = send(&sb_room, "segretobob solo mio").await;
        let mine = global_until(&b, "segretobob", |s| ids(s) == [bob_secret.to_string()]).await;
        report(&mut failed, "accounts.bob-finds-his-private-room", ids(&mine) == [bob_secret.to_string()] && hits(&mine)[0].room_id == secret_id.as_str(), String::new());
        let theirs = global_until(&a, "segretobob", |_| true).await;
        report(&mut failed, "accounts.alice-does-not-see-it", matches!(theirs, MessageSearchState::NoResults { .. }), state_name(&theirs).into());
        let (da, db) = (index_dir(&store_a), index_dir(&store_b));
        let room_dirs = |d: &Path| -> std::collections::BTreeSet<String> { std::fs::read_dir(d).unwrap().flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect() };
        report(&mut failed, "accounts.own-index-directories", da != db && room_dirs(&da).contains(plain_id.as_str()) && room_dirs(&db).contains(secret_id.as_str()) && !room_dirs(&da).contains(secret_id.as_str()), format!("alice={} bob={}", room_dirs(&da).len(), room_dirs(&db).len()));

        // ---- after a restart and with no server at all the same results come from the saved index ----
        let session = a.matrix_auth().session().unwrap();
        let _ = sa.stop().await;
        drop((tl_pa, tl_ea, tl_eb, pa, ea, one));
        drop(a);
        tokio::time::sleep(Duration::from_millis(500)).await;
        let offline = build(&config, &store_a, Some("https://localhost:1/")).await;
        offline.restore_session(session).await.unwrap();
        let again = global_until(&offline, "pianeta", |s| ids(s) == [p1.to_string()]).await;
        report(&mut failed, "restart.found-with-no-server", ids(&again) == [p1.to_string()], state_name(&again).into());
        let again_enc = global_until(&offline, "rinnovato", |s| ids(s) == [e2.to_string()]).await;
        report(&mut failed, "restart.encrypted-found-with-no-server", ids(&again_enc) == [e2.to_string()], state_name(&again_enc).into());
        let _ = sb.stop().await;
    });
    assert!(failed.is_empty(), "failed scenarios: {failed:?}");
}

fn state_name(s: &MessageSearchState) -> &'static str {
    match s {
        MessageSearchState::Idle => "Idle",
        MessageSearchState::Searching { .. } => "Searching",
        MessageSearchState::Results { .. } => "Results",
        MessageSearchState::NoResults { .. } => "NoResults",
        MessageSearchState::Error { .. } => "Error",
    }
}

/// History the app has not seen: old messages of a room the account joins later are found after the backfill pass.
#[test]
#[ignore = "requires the timeline_probe script"]
fn global_search_backfill() {
    let config: serde_json::Value = serde_json::from_slice(&std::fs::read(std::env::var("FIXTURE_AUTH_CONFIG").unwrap()).unwrap()).unwrap();
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let (store_a, store_b) = (home.join("stores/alice-backfill"), home.join("stores/bob-backfill"));
    let mut failed = Vec::new();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let a = build(&config, &store_a, None).await;
        let b = build(&config, &store_b, None).await;
        login(&a, &config, "alice").await;
        login(&b, &config, "bob").await;
        let room_id = b.create_room(room_request(false, None)).await.unwrap().room_id().to_owned();
        let sb = SyncService::builder(b.clone()).build().await.unwrap();
        sb.start().await;
        let room_b = until("room", 60, async || b.get_room(&room_id)).await.expect("room");
        let old = send(&room_b, "arcaico messaggio antico").await;
        for i in 0..60 {
            send(&room_b, &format!("riempitivo numero{i}")).await;
        }
        room_b.invite_user_by_id(a.user_id().unwrap()).await.unwrap();
        let sa = SyncService::builder(a.clone()).build().await.unwrap();
        sa.start().await;
        until("invited", 60, async || a.get_room(&room_id)).await.expect("invite reached alice");
        a.join_room_by_id(&room_id).await.unwrap();
        until("joined", 60, async || a.get_room(&room_id).filter(|r| r.state() == matrix_engine::sdk::RoomState::Joined)).await.expect("joined");
        tokio::time::sleep(Duration::from_secs(3)).await;
        let before = global_until(&a, "arcaico", |_| true).await;
        report(&mut failed, "backfill.old-message-not-known-before", ids(&before).is_empty(), state_name(&before).into());
        let stop = AtomicBool::new(false);
        let dir = index_dir(&store_a);
        let started = Instant::now();
        let worked = matrix_engine::search_index::backfill(&a, Some(&dir), &stop).await;
        eprintln!("MEASURE backfill-65-messages-ms {}", started.elapsed().as_millis());
        let after = global_until(&a, "arcaico", |s| ids(s) == [old.to_string()]).await;
        report(&mut failed, "backfill.old-message-found-after", ids(&after) == [old.to_string()], format!("worked={worked}"));
        let again = matrix_engine::search_index::backfill(&a, Some(&dir), &stop).await;
        report(&mut failed, "backfill.a-finished-room-is-not-fetched-again", again == 0 && std::fs::read_to_string(dir.join("rooms.txt")).unwrap_or_default().contains(&format!("d {room_id}")), format!("again={again}"));
        // A stop request ends the pass at once.
        let halted = AtomicBool::new(true);
        report(&mut failed, "backfill.stop-ends-the-pass", matrix_engine::search_index::backfill(&a, None, &halted).await == 0, String::new());
        let _ = (sa.stop().await, sb.stop().await);
    });
    assert!(failed.is_empty(), "failed scenarios: {failed:?}");
}

/// A cold client (no index, no backfill) still finds the messages of an unencrypted room: the global search also asks the server.
#[test]
#[ignore = "requires the timeline_probe script"]
fn global_search_cold_plain_room() {
    use matrix_engine::sdk::ruma::events::room::message::FileMessageEventContent;
    let config: serde_json::Value = serde_json::from_slice(&std::fs::read(std::env::var("FIXTURE_AUTH_CONFIG").unwrap()).unwrap()).unwrap();
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let (store_a, store_b) = (home.join("stores/alice-cold"), home.join("stores/bob-cold"));
    let mut failed = Vec::new();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let a = build(&config, &store_a, None).await;
        let b = build(&config, &store_b, None).await;
        login(&a, &config, "alice").await;
        login(&b, &config, "bob").await;
        let room_id = b.create_room(room_request(false, None)).await.unwrap().room_id().to_owned();
        let sb = SyncService::builder(b.clone()).build().await.unwrap();
        sb.start().await;
        let room_b = until("room", 60, async || b.get_room(&room_id)).await.expect("room");
        let mut want_mxc = Vec::new();
        want_mxc.push(send(&room_b, "foto mxc://example.org/uno").await);
        want_mxc.push(room_b.send(RoomMessageEventContent::notice_plain("allegato mxc://example.org/due")).await.unwrap().response.event_id);
        want_mxc.push(room_b.send(RoomMessageEventContent::new(matrix_engine::sdk::ruma::events::room::message::MessageType::File(FileMessageEventContent::plain("mxc://example.org/tre".to_owned(), "mxc://example.org/tre".into())))).await.unwrap().response.event_id);
        want_mxc.push(send(&room_b, "la parola mxc").await);
        let normal = send(&room_b, "ciao pianeta").await;
        for i in 0..60 {
            send(&room_b, &format!("riempitivo numero{i}")).await;
        }
        room_b.invite_user_by_id(a.user_id().unwrap()).await.unwrap();
        let sa = SyncService::builder(a.clone()).build().await.unwrap();
        sa.start().await;
        until("invited", 60, async || a.get_room(&room_id)).await.expect("invite reached alice");
        a.join_room_by_id(&room_id).await.unwrap();
        until("joined", 60, async || a.get_room(&room_id).filter(|r| r.state() == matrix_engine::sdk::RoomState::Joined)).await.expect("joined");
        tokio::time::sleep(Duration::from_secs(3)).await;
        let want: std::collections::HashSet<_> = want_mxc.iter().map(|e| e.to_string()).collect();
        let word = global_until(&a, "mxc", |s| ids(s).len() >= 4).await;
        let got: std::collections::HashSet<_> = ids(&word).into_iter().collect();
        report(&mut failed, "cold.mxc-finds-4-of-4", got == want, format!("n={} state={}", got.len(), state_name(&word)));
        let uri = global_until(&a, "mxc://", |s| ids(s).len() >= 3).await;
        report(&mut failed, "cold.mxc-scheme-finds-3", ids(&uri).len() >= 3, format!("n={}", ids(&uri).len()));
        let normal_hit = global_until(&a, "pianeta", |s| ids(s).len() == 1).await;
        report(&mut failed, "cold.plain-word-finds-1", ids(&normal_hit) == [normal.to_string()], format!("n={}", ids(&normal_hit).len()));
        report(&mut failed, "cold.no-partial-flag", matches!(word, MessageSearchState::Results { partial: false, .. }), String::new());
        // Same events from the server and from the index: counted once. The index now holds them.
        let stop = AtomicBool::new(false);
        matrix_engine::search_index::backfill(&a, Some(&index_dir(&store_a)), &stop).await;
        let both = global_until(&a, "mxc", |s| ids(s).len() >= 4).await;
        let list = ids(&both);
        let unique: std::collections::HashSet<_> = list.iter().collect();
        report(&mut failed, "cold.indexed-and-server-hit-count-once", list.len() == 4 && unique.len() == 4, format!("n={} unique={}", list.len(), unique.len()));
        // The server answers with an error: the local results stay.
        let session = a.matrix_auth().session().unwrap();
        let _ = sa.stop().await;
        drop(a);
        tokio::time::sleep(Duration::from_millis(500)).await;
        let offline = build(&config, &store_a, Some("https://localhost:1/")).await;
        offline.restore_session(session).await.unwrap();
        let local = global_until(&offline, "mxc", |s| ids(s).len() >= 4).await;
        report(&mut failed, "cold.server-error-keeps-local-results", ids(&local).len() == 4, state_name(&local).into());
        let _ = sb.stop().await;
    });
    assert!(failed.is_empty(), "failed scenarios: {failed:?}");
}

/// Cold client, TWO plain rooms: global search per term (mxc, mxc://, plain word, a term with no match) against the room search.
#[test]
#[ignore = "requires the timeline_probe script"]
fn global_search_cold_two_rooms() {
    let config: serde_json::Value = serde_json::from_slice(&std::fs::read(std::env::var("FIXTURE_AUTH_CONFIG").unwrap()).unwrap()).unwrap();
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let (store_a, store_b) = (home.join("stores/alice-two"), home.join("stores/bob-two"));
    let mut failed = Vec::new();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let a = build(&config, &store_a, None).await;
        let b = build(&config, &store_b, None).await;
        login(&a, &config, "alice").await;
        login(&b, &config, "bob").await;
        let sb = SyncService::builder(b.clone()).build().await.unwrap();
        sb.start().await;
        let mut rooms = Vec::new();
        let mut want_mxc = std::collections::HashSet::new();
        let mut want_word = std::collections::HashSet::new();
        for (i, name) in ["uno", "due"].iter().enumerate() {
            let id = b.create_room(room_request(false, None)).await.unwrap().room_id().to_owned();
            let room = until("room", 60, async || b.get_room(&id)).await.expect("room");
            want_mxc.insert(send(&room, &format!("foto mxc://example.org/{name}")).await.to_string());
            want_mxc.insert(send(&room, "la parola mxc").await.to_string());
            want_word.insert(send(&room, &format!("ciao pianeta {name}")).await.to_string());
            send(&room, &format!("altro {i}")).await;
            room.invite_user_by_id(a.user_id().unwrap()).await.unwrap();
            rooms.push(id);
        }
        let sa = SyncService::builder(a.clone()).build().await.unwrap();
        sa.start().await;
        for id in &rooms {
            until("invited", 60, async || a.get_room(id)).await.expect("invite");
            a.join_room_by_id(id).await.unwrap();
            until("joined", 60, async || a.get_room(id).filter(|r| r.state() == matrix_engine::sdk::RoomState::Joined)).await.expect("joined");
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
        let set = |s: &MessageSearchState| ids(s).into_iter().collect::<std::collections::HashSet<_>>();
        let room_set = |s: &MessageSearchState| hits(s).iter().map(|h| h.room_id.clone()).collect::<std::collections::HashSet<_>>();
        for (term, want) in [("mxc", &want_mxc), ("mxc://", &want_mxc), ("pianeta", &want_word)] {
            let need = if term == "mxc://" { 2 } else { want.len() };
            let g = global_until(&a, term, |s| ids(s).len() >= need).await;
            let n = ids(&g).len();
            let ok = if term == "mxc://" { n >= 2 && set(&g).is_subset(&want_mxc) } else { set(&g) == *want };
            println!("QA global {term:?}: {} hits in {} rooms state={}", n, room_set(&g).len(), state_name(&g));
            report(&mut failed, &format!("two.global-{term}"), ok && room_set(&g).len() == 2, format!("n={n} want={}", want.len()));
            let mut per_room = std::collections::HashSet::new();
            for id in &rooms {
                let mut s = MessageSearch::for_room(a.clone(), id.clone());
                let mut rx = s.subscribe();
                s.set_query(term);
                tokio::time::sleep(DEBOUNCE).await;
                let r = tokio::time::timeout(Duration::from_secs(60), async { loop { let st = rx.borrow_and_update().clone(); if !matches!(st, MessageSearchState::Searching { .. }) { return st; } rx.changed().await.unwrap(); } }).await.expect("room search settled");
                println!("QA room {id} {term:?}: {} hits state={}", ids(&r).len(), state_name(&r));
                per_room.extend(ids(&r));
            }
            if term != "mxc://" {
                report(&mut failed, &format!("two.room-sum-equals-global-{term}"), per_room == set(&g), format!("rooms={} global={}", per_room.len(), n));
            }
        }
        let none = global_until(&a, "zzqxnessuno", |s| matches!(s, MessageSearchState::NoResults { .. })).await;
        println!("QA global no-match: state={}", state_name(&none));
        report(&mut failed, "two.no-match-is-NoResults", matches!(none, MessageSearchState::NoResults { .. }), state_name(&none).into());
        let _ = (sa.stop().await, sb.stop().await);
    });
    assert!(failed.is_empty(), "failed scenarios: {failed:?}");
}

/// A plain-HTTP front for the test server that writes down every request line: what a client asks the server, counted outside the product code.
async fn recording_proxy(upstream: String, ca: &str) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let http = Certificate::from_pem(&std::fs::read(ca).unwrap()).map(|c| matrix_engine::sdk::reqwest::Client::builder().add_root_certificate(c).build().unwrap()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let log = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { continue };
            let (http, upstream, log) = (http.clone(), upstream.clone(), log.clone());
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let (head_end, length) = loop {
                    let mut chunk = [0u8; 8192];
                    match sock.read(&mut chunk).await {
                        Ok(n) if n > 0 => buf.extend_from_slice(&chunk[..n]),
                        _ => return,
                    }
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..i]).to_lowercase();
                        let length = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                        break (i + 4, length);
                    }
                };
                while buf.len() < head_end + length {
                    let mut chunk = [0u8; 8192];
                    match sock.read(&mut chunk).await {
                        Ok(n) if n > 0 => buf.extend_from_slice(&chunk[..n]),
                        _ => return,
                    }
                }
                let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
                let mut lines = head.lines();
                let mut first = lines.next().unwrap_or_default().split(' ');
                let (method, path) = (first.next().unwrap_or_default().to_owned(), first.next().unwrap_or_default().to_owned());
                log.lock().unwrap().push(format!("{method} {path}"));
                let mut req = http.request(method.parse().unwrap(), format!("{upstream}{path}")).body(buf[head_end..head_end + length].to_vec());
                for l in lines {
                    if let Some((k, v)) = l.split_once(':') {
                        if ["authorization", "content-type"].contains(&k.to_lowercase().as_str()) {
                            req = req.header(k, v.trim());
                        }
                    }
                }
                let Ok(resp) = req.send().await else { return };
                let status = resp.status();
                let kind = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("application/json").to_owned();
                let Ok(body) = resp.bytes().await else { return };
                let out = format!("HTTP/1.1 {} {}\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", status.as_u16(), status.canonical_reason().unwrap_or(""), body.len());
                let _ = sock.write_all(out.as_bytes()).await;
                let _ = sock.write_all(&body).await;
            });
        }
    });
    (url, seen)
}

async fn settled(rx: &mut tokio::sync::watch::Receiver<MessageSearchState>) -> MessageSearchState {
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let s = rx.borrow_and_update().clone();
            if !matches!(s, MessageSearchState::Searching { .. }) {
                return s;
            }
            rx.changed().await.unwrap();
        }
    })
    .await
    .expect("search never settled")
}

/// The refresh of the global search (the index grew) asks the index only, never the server again; and the local hits
/// of a full index come out at once even when the server accepts the connection and never answers.
#[test]
#[ignore = "requires the timeline_probe script"]
fn global_search_refresh_and_stalled_server() {
    let config: serde_json::Value = serde_json::from_slice(&std::fs::read(std::env::var("FIXTURE_AUTH_CONFIG").unwrap()).unwrap()).unwrap();
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let (store_a, store_b) = (home.join("stores/alice-refresh"), home.join("stores/bob-refresh"));
    let mut failed = Vec::new();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let a = build(&config, &store_a, None).await;
        let b = build(&config, &store_b, None).await;
        login(&a, &config, "alice").await;
        login(&b, &config, "bob").await;
        let sb = SyncService::builder(b.clone()).build().await.unwrap();
        sb.start().await;
        let mut rooms = Vec::new();
        for name in ["uno", "due", "tre"] {
            let id = b.create_room(room_request(false, None)).await.unwrap().room_id().to_owned();
            let room = until("room", 60, async || b.get_room(&id)).await.expect("room");
            send(&room, &format!("la parola mxc {name}")).await;
            room.invite_user_by_id(a.user_id().unwrap()).await.unwrap();
            rooms.push(id);
        }
        let sa = SyncService::builder(a.clone()).build().await.unwrap();
        sa.start().await;
        for id in &rooms {
            until("invited", 60, async || a.get_room(id)).await.expect("invite");
            a.join_room_by_id(id).await.unwrap();
            until("joined", 60, async || a.get_room(id).filter(|r| r.state() == matrix_engine::sdk::RoomState::Joined)).await.expect("joined");
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
        let session = a.matrix_auth().session().unwrap();
        let _ = sa.stop().await;
        drop(a);
        tokio::time::sleep(Duration::from_millis(500)).await;

        // The same account again, through a front that counts the requests.
        let (proxy, seen) = recording_proxy(config["url"].as_str().unwrap().trim_end_matches('/').to_owned(), config["ca"].as_str().unwrap()).await;
        let a = build(&config, &store_a, Some(&proxy)).await;
        a.restore_session(session.clone()).await.unwrap();
        let searches = || seen.lock().unwrap().iter().filter(|l| l.starts_with("POST ") && l.contains("/search")).count();
        let mut s = MessageSearch::everywhere(a.clone());
        let mut rx = s.subscribe();
        s.set_query("mxc");
        settled(&mut rx).await;
        // The index may answer first; the server's hits join a moment later.
        let first = until("three hits", 20, async || Some(rx.borrow().clone()).filter(|s| ids(s).len() == 3)).await.unwrap_or_else(|| rx.borrow().clone());
        let asked = searches();
        report(&mut failed, "refresh.server-asked-for-the-term", asked >= 3 && ids(&first).len() == 3, format!("posts={asked} hits={} state={}", ids(&first).len(), state_name(&first)));
        for i in 0..3 {
            while s.refresh() {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let now = rx.borrow_and_update().clone();
            report(&mut failed, &format!("refresh.{i}.no-new-server-request"), searches() == asked && ids(&now) == ids(&first), format!("posts={} hits={}", searches(), ids(&now).len()));
        }
        // Index everything, then talk to a server that never answers.
        let stop = AtomicBool::new(false);
        matrix_engine::search_index::backfill(&a, Some(&index_dir(&store_a)), &stop).await;
        drop((s, a));
        tokio::time::sleep(Duration::from_millis(500)).await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stalled = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let _hold = tokio::spawn(async move {
            let mut keep = Vec::new();
            loop {
                if let Ok((sock, _)) = listener.accept().await {
                    keep.push(sock);
                }
            }
        });
        let off = build(&config, &store_a, Some(&stalled)).await;
        off.restore_session(session).await.unwrap();
        let mut s = MessageSearch::everywhere(off.clone());
        let mut rx = s.subscribe();
        let started = Instant::now();
        s.set_query("mxc");
        let local = settled(&mut rx).await;
        let took = started.elapsed();
        report(&mut failed, "stalled.local-results-do-not-wait-for-the-server", took < Duration::from_secs(2) && ids(&local).len() == 3, format!("ms={} hits={} state={}", took.as_millis(), ids(&local).len(), state_name(&local)));
        let _ = sb.stop().await;
    });
    assert!(failed.is_empty(), "failed scenarios: {failed:?}");
}
