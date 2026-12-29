// «Go to date» against a real server: day -> message, empty days, threads and state changes skipped, encryption, pages, cached
// thumbnails. Run: `python3 tools/auth_smoke.py --filter disposable_date_jump_ [--server tuwunel]`

struct DateFixture {
    config: serde_json::Value,
    client: matrix_sdk::Client,
    timelines: crate::room_sync::Timelines,
    slot: crate::date_jump::Slot,
    scope: matrix_domain::RoomScope,
    room: String,
    txn: std::cell::Cell<u32>,
}

impl DateFixture {
    async fn new(account: u64, initial_state: serde_json::Value) -> Self {
        let config = fixture();
        let client = login(&config, "alice", account).await.client.unwrap();
        let create = serde_json::json!({"invite":["@bob:matrix-desktop.test"], "preset":"private_chat", "initial_state": initial_state});
        let room = room_request(&config, "alice", reqwest::Method::POST, "createRoom", create).await["room_id"].as_str().unwrap().to_owned();
        client.sync_once(matrix_sdk::config::SyncSettings::default()).await.unwrap();
        let scope = matrix_domain::RoomScope { account_id: AccountId::new(account), room_id: matrix_domain::RoomId::new(room.clone()) };
        DateFixture { config, client, timelines: crate::room_sync::Timelines::new(None), slot: Default::default(), scope, room, txn: 0.into() }
    }

    /// A raw event of alice; returns its ID and the server's time of it, at least 30 ms after the previous one.
    async fn put(&self, kind: &str, content: serde_json::Value) -> (String, u64) {
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        self.txn.set(self.txn.get() + 1);
        let path = format!("rooms/{}/send/{kind}/date-{}-{}", self.room, self.scope.account_id.as_u64(), self.txn.get());
        let id = room_request(&self.config, "alice", reqwest::Method::PUT, &path, content).await["event_id"].as_str().unwrap().to_owned();
        let event = room_request(&self.config, "alice", reqwest::Method::GET, &format!("rooms/{}/event/{id}", self.room), serde_json::json!({})).await;
        (id, event["origin_server_ts"].as_u64().unwrap())
    }

    async fn text(&self, body: &str) -> (String, u64) {
        self.put("m.room.message", serde_json::json!({"msgtype":"m.text","body":body})).await
    }

    async fn run(&self, command: crate::operations::OperationCommand) -> crate::operations::OperationResult {
        crate::date_jump::run(self.client.clone(), self.timelines.clone(), self.slot.clone(), self.scope.account_id, command).await
    }

    async fn open(&self, since_ms: u64) -> Result<crate::date_jump::DateView, crate::date_jump::DateError> {
        match self.run(crate::operations::OperationCommand::OpenDate { scope: self.scope.clone(), since_ms, request: 0 }).await {
            crate::operations::OperationResult::DateView { result, .. } => result,
            _ => panic!("wrong answer"),
        }
    }

    async fn page(&self, newer: bool) -> crate::date_jump::DateView {
        match self.run(crate::operations::OperationCommand::DatePage { scope: self.scope.clone(), newer, request: 0 }).await {
            crate::operations::OperationResult::DateView { result, .. } => result.expect("page"),
            _ => panic!("wrong answer"),
        }
    }

    async fn first_ms(&self) -> u64 {
        match self.run(crate::operations::OperationCommand::DateRange { scope: self.scope.clone() }).await {
            crate::operations::OperationResult::DateRange { result, .. } => result.expect("the server has timestamp_to_event"),
            _ => panic!("wrong answer"),
        }
    }
}

fn date_bodies(view: &crate::date_jump::DateView) -> Vec<String> {
    view.events.iter().filter(|e| !e.status).map(|e| e.body.clone()).collect()
}

#[test]
#[ignore = "requires disposable homeserver; needs the external test harness (not in this repo)"]
fn disposable_date_jump_of_the_shared_media_pages_both_ways() {
    use crate::operations::{MoreHits, SharedState, SharedTab};
    let encrypted = serde_json::json!([{"type":"m.room.encryption","state_key":"","content":{"algorithm":"m.megolm.v1.aes-sha2"}}]);
    for (account, initial_state) in [(81, serde_json::json!([])), (82, encrypted)] {
        runtime().block_on(async {
            let room = DateFixture::new(account, initial_state).await;
            // Sent as they are in both rooms: in the encrypted one the server still cannot filter them.
            let mut sent = Vec::new();
            for n in 0..80 {
                sent.push(room.put("m.room.message", serde_json::json!({"msgtype":"m.image","body":format!("{n}.png"),"url":"mxc://matrix-desktop.test/a"})).await);
            }
            let id = matrix_sdk::ruma::RoomId::parse(&room.room).unwrap();
            let mut media = crate::shared_media::SharedMedia::jump(room.client.clone(), id, SharedTab::Media, sent[40].1);
            let mut rx = media.subscribe();
            let settled = async |rx: &mut tokio::sync::watch::Receiver<SharedState>| {
                let busy = |s: &SharedState| s.more == MoreHits::Loading || s.jump.as_ref().is_some_and(|j| j.newer_more == MoreHits::Loading);
                tokio::time::timeout(std::time::Duration::from_secs(30), rx.wait_for(|s| !busy(s))).await.expect("settled").unwrap().clone()
            };
            let expected = |numbers: std::ops::Range<usize>| numbers.rev().map(|n| sent[n].0.clone()).collect::<Vec<_>>();
            let ids = |s: &SharedState| s.items.iter().map(|i| i.event_id.clone()).collect::<Vec<_>>();
            let mut state = settled(&mut rx).await;
            assert!(!state.items.is_empty() && state.items.len() < 40 + 1, "one pass, not the history");
            for _ in 0..5 {
                if state.more != MoreHits::Available { break }
                media.more();
                state = settled(&mut rx).await;
            }
            assert_eq!(ids(&state), expected(0..40), "older than the date, newest first");
            assert_eq!((state.more, state.jump.as_ref().unwrap().newer_more), (MoreHits::None, MoreHits::Available));
            for _ in 0..5 {
                if state.jump.as_ref().unwrap().newer_more != MoreHits::Available { break }
                media.newer();
                state = settled(&mut rx).await;
            }
            assert_eq!(ids(&state), expected(0..80), "up to the live end, the date's own event included");
            assert_eq!(state.jump.unwrap().newer_more, MoreHits::None);
        });
    }
}

#[test]
#[ignore = "requires disposable homeserver; needs the external test harness (not in this repo)"]
fn disposable_date_jump_opens_the_first_message_of_the_day_or_the_next() {
    use crate::date_jump::DateError;
    runtime().block_on(async {
        let f = DateFixture::new(610, serde_json::json!([])).await;
        let before = f.text("before").await;
        let first = f.text("first of the day").await;
        // An empty stretch whose next events are not messages: a state change, a reaction, an edit, a thread reply.
        let noise = f.put("m.reaction", serde_json::json!({"m.relates_to":{"rel_type":"m.annotation","event_id":first.0,"key":"+"}})).await;
        room_request(&f.config, "alice", reqwest::Method::PUT, &format!("rooms/{}/state/m.room.topic", f.room), serde_json::json!({"topic":"t"})).await;
        f.put("m.room.message", serde_json::json!({"msgtype":"m.text","body":"* edit","m.new_content":{"msgtype":"m.text","body":"edit"},"m.relates_to":{"rel_type":"m.replace","event_id":before.0}})).await;
        f.put("m.room.message", serde_json::json!({"msgtype":"m.text","body":"in a thread","m.relates_to":{"rel_type":"m.thread","event_id":before.0}})).await;
        let next = f.text("next one").await;

        let start = f.first_ms().await;
        assert!(start > 0 && start <= before.1, "the room starts before its first message: {start}");

        let view = f.open(first.1).await.expect("open");
        assert_eq!(view.target.as_str(), first.0);
        assert!(date_bodies(&view).contains(&"first of the day".to_owned()));
        assert!(view.at_end, "a few messages: the live end is in view");

        let view = f.open(noise.1).await.expect("open over the empty stretch");
        assert_eq!(view.target.as_str(), next.0, "{:?}", date_bodies(&view));

        let view = f.open(0).await.expect("open at the start");
        assert_eq!(view.target.as_str(), before.0);

        assert_eq!(f.open(next.1 + 60_000).await.err(), Some(DateError::NoMessage));

        // A long run of replies: the message after them is past the first context.
        for i in 0..70 {
            f.put("m.room.message", serde_json::json!({"msgtype":"m.text","body":format!("reply {i}"),"m.relates_to":{"rel_type":"m.thread","event_id":before.0}})).await;
        }
        let past = f.text("after the replies").await;
        let view = f.open(next.1 + 1).await.expect("open before the replies");
        assert_eq!(view.target.as_str(), past.0);
    });
}

#[test]
#[ignore = "requires disposable homeserver; needs the external test harness (not in this repo)"]
fn disposable_date_jump_pages_in_both_directions_up_to_the_live_end() {
    runtime().block_on(async {
        let f = DateFixture::new(620, serde_json::json!([])).await;
        let mut sent = Vec::new();
        for i in 0..130 {
            sent.push(f.text(&format!("m{i:03}")).await);
        }
        let view = f.open(sent[60].1).await.expect("open");
        assert_eq!(view.target.as_str(), sent[60].0);
        assert!(!view.at_end && date_bodies(&view).len() < 130, "not the whole history: {}", date_bodies(&view).len());
        let (mut view, mut pages) = (view, 0);
        while !view.at_end {
            view = f.page(true).await;
            pages += 1;
            assert!(pages < 10);
        }
        assert_eq!(date_bodies(&view).last().unwrap(), "m129");
        while !view.at_start {
            view = f.page(false).await;
            pages += 1;
            assert!(pages < 20);
        }
        let all: Vec<String> = (0..130).map(|i| format!("m{i:03}")).collect();
        assert_eq!(date_bodies(&view), all, "no message missing, doubled or out of order");
    });
}

#[test]
#[ignore = "requires disposable homeserver; needs the external test harness (not in this repo)"]
fn disposable_date_jump_reads_an_encrypted_room() {
    runtime().block_on(async {
        let f = DateFixture::new(630, serde_json::json!([{"type":"m.room.encryption","state_key":"","content":{"algorithm":"m.megolm.v1.aes-sha2"}}])).await;
        f.client.encryption().wait_for_e2ee_initialization_tasks().await;
        room_request(&f.config, "bob", reqwest::Method::POST, &format!("join/{}", f.room), serde_json::json!({})).await;
        let bob = login(&f.config, "bob", 631).await.client.unwrap();
        bob.encryption().wait_for_e2ee_initialization_tasks().await;
        bob.sync_once(matrix_sdk::config::SyncSettings::default()).await.unwrap();
        f.client.sync_once(matrix_sdk::config::SyncSettings::default()).await.unwrap();
        let room = bob.get_room(&matrix_sdk::ruma::RoomId::parse(&f.room).unwrap()).unwrap();
        use matrix_sdk::ruma::events::room::message::RoomMessageEventContent as Msg;
        let one = room.send(Msg::text_plain("secret one")).await.unwrap().response.event_id;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        room.send(Msg::text_plain("secret two")).await.unwrap();
        f.client.sync_once(matrix_sdk::config::SyncSettings::default()).await.unwrap();
        let view = f.open(f.first_ms().await).await.expect("open");
        assert_eq!(view.target.as_str(), one.as_str());
        assert_eq!(date_bodies(&view), ["secret one", "secret two"]);
    });
}

#[test]
#[ignore = "requires disposable homeserver; needs the external test harness (not in this repo)"]
fn disposable_date_jump_thumbnails_come_from_the_device_only() {
    use matrix_sdk::{media::{MediaFormat, MediaRequestParameters, MediaThumbnailSettings}, ruma::events::room::MediaSource};
    runtime().block_on(async {
        let f = DateFixture::new(640, serde_json::json!([])).await;
        let image = f.put("m.room.message", serde_json::json!({"msgtype":"m.image","body":"a.png","url":"mxc://matrix-desktop.test/nowhere"})).await;
        f.client.sync_once(matrix_sdk::config::SyncSettings::default()).await.unwrap();
        let bounds = vec![0, image.1, image.1 + 1000];
        let ask = || f.run(crate::operations::OperationCommand::DayThumbs { scope: f.scope.clone(), bounds: bounds.clone() });
        let thumbs = |r| match r {
            crate::operations::OperationResult::DayThumbs { thumbs, .. } => thumbs,
            _ => panic!("wrong answer"),
        };
        assert!(thumbs(ask().await).is_empty(), "nothing cached, nothing fetched");
        let request = MediaRequestParameters {
            source: MediaSource::Plain("mxc://matrix-desktop.test/nowhere".into()),
            format: MediaFormat::Thumbnail(MediaThumbnailSettings::new(320u32.into(), 240u32.into())),
        };
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        f.client.media_store().lock().await.unwrap().add_media_content(&request, png.clone(), matrix_sdk::media::store::IgnoreMediaRetentionPolicy::No).await.unwrap();
        let got = thumbs(ask().await);
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].day, got[0].event_id.as_str(), &got[0].bytes), (1, image.0.as_str(), &png));
    });
}

/// A day many pages back, asked once, in the app's conditions: the event cache on and the live end of the room already read.
#[test]
#[ignore = "requires disposable homeserver; needs the external test harness (not in this repo)"]
fn disposable_date_jump_far_back_lands_at_the_first_ask() {
    runtime().block_on(async {
        for (account, encrypted) in [(660, false), (670, true)] {
            let state = if encrypted { serde_json::json!([{"type":"m.room.encryption","state_key":"","content":{"algorithm":"m.megolm.v1.aes-sha2"}}]) } else { serde_json::json!([]) };
            let f = DateFixture::new(account, state).await;
            let events = f.client.event_cache().expect("event cache");
            f.client.encryption().wait_for_e2ee_initialization_tasks().await;
            f.client.sync_once(matrix_sdk::config::SyncSettings::default()).await.unwrap();
            let room = f.client.get_room(&matrix_sdk::ruma::RoomId::parse(&f.room).unwrap()).unwrap();
            use matrix_sdk::ruma::events::{relation::Thread, room::message::{Relation, RoomMessageEventContent as Msg}};
            let mut sent: Vec<matrix_sdk::ruma::OwnedEventId> = Vec::new();
            for i in 0..400 {
                sent.push(room.send(Msg::text_plain(format!("m{i:03}"))).await.unwrap().response.event_id);
                // Right after the day's first message: a busy thread, none of it a row of the chat.
                if i == 10 {
                    for n in 0..30 {
                        let mut reply = Msg::text_plain(format!("reply {n}"));
                        reply.relates_to = Some(Relation::Thread(Thread::plain(sent[0].clone(), sent[0].clone())));
                        room.send(reply).await.unwrap();
                    }
                }
                if i % 50 == 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            }
            f.client.sync_once(matrix_sdk::config::SyncSettings::default()).await.unwrap();
            let (cache, _keep) = events.room(room.room_id()).await.unwrap();
            cache.pagination().run_backwards_once(20).await.unwrap();
            let event = room.event(&sent[10], None).await.unwrap();
            let since: serde_json::Value = serde_json::from_str(event.raw().json().get()).unwrap();
            let view = f.open(since["origin_server_ts"].as_u64().unwrap()).await.expect("open");
            assert_eq!(view.target.as_str(), sent[10].as_str());
            let after = |view: &crate::date_jump::DateView| view.events.len() - 1 - view.events.iter().position(|e| e.event_id == view.target).expect("the target is a row");
            println!("FAR encrypted={encrypted} rows={} after_target={} last={:?}", view.events.len(), after(&view), date_bodies(&view).last());
            // One answer holds what follows the day's first message: a screen is not left filled by the days before.
            assert!(after(&view) >= 20, "rows after the day's first message: {}", after(&view));
            let more = f.page(true).await;
            println!("FAR encrypted={encrypted} paged: after_target={} last={:?}", after(&more), date_bodies(&more).last());
            assert!(after(&more) >= after(&view) + 40, "a page shows in its own answer: {} -> {}", after(&view), after(&more));
        }
    });
}

/// A member who joined later than the day asked, in a room whose history they cannot read: the first message they can.
#[test]
#[ignore = "requires disposable homeserver; needs the external test harness (not in this repo)"]
fn disposable_date_jump_of_a_late_member_opens_what_they_can_read() {
    runtime().block_on(async {
        let mut f = DateFixture::new(650, serde_json::json!([{"type":"m.room.history_visibility","state_key":"","content":{"history_visibility":"joined"}}])).await;
        let hidden = f.text("before bob").await;
        room_request(&f.config, "bob", reqwest::Method::POST, &format!("join/{}", f.room), serde_json::json!({})).await;
        let seen = f.text("after bob").await;
        f.client = login(&f.config, "bob", 650).await.client.unwrap();
        f.client.sync_once(matrix_sdk::config::SyncSettings::default()).await.unwrap();
        // A new display name is a «join» event too: it must not be taken for the moment bob arrived.
        let me = "@bob:matrix-desktop.test";
        room_request(&f.config, "bob", reqwest::Method::PUT, &format!("rooms/{}/state/m.room.member/{me}", f.room), serde_json::json!({"membership":"join","displayname":"Bob B"})).await;
        f.client.sync_once(matrix_sdk::config::SyncSettings::default()).await.unwrap();
        let start = f.first_ms().await;
        let view = f.open(hidden.1).await.map(|v| (v.target.as_str().to_owned(), date_bodies(&v)));
        println!("LATE_MEMBER start_before_join={} view={view:?}", start <= hidden.1);
        assert_eq!(view.expect("open").0, seen.0);
    });
}

impl DateFixture {
    async fn open_event(&self, event: &str) -> Result<crate::date_jump::DateView, crate::date_jump::DateError> {
        let command = crate::operations::OperationCommand::OpenEvent { scope: self.scope.clone(), event: matrix_domain::EventId::new(event), request: 0 };
        match self.run(command).await {
            crate::operations::OperationResult::DateView { result, .. } => result,
            _ => panic!("wrong answer"),
        }
    }
}

/// «Go to message» far back (pin, quote, search hit, link, gallery): the chat around the event, nothing in between.
#[test]
#[ignore = "requires disposable homeserver; needs the external test harness (not in this repo)"]
fn disposable_date_jump_to_a_message_far_back_skips_the_history_between() {
    use crate::date_jump::DateError;
    runtime().block_on(async {
        let f = DateFixture::new(680, serde_json::json!([])).await;
        let far: usize = std::env::var("QA_FAR").ok().and_then(|n| n.parse().ok()).unwrap_or(400);
        let mut sent = Vec::new();
        for i in 0..60 {
            sent.push(f.text(&format!("old{i:02}")).await);
        }
        let target = sent[30].clone();
        for i in 0..far {
            f.put("m.room.message", serde_json::json!({"msgtype":"m.text","body":format!("new{i}")})).await;
        }
        f.client.sync_once(matrix_sdk::config::SyncSettings::default()).await.unwrap();
        let asked = std::time::Instant::now();
        let view = f.open_event(&target.0).await.expect("open");
        println!("JUMP far={far} took={:?} rows={}", asked.elapsed(), view.events.len());
        assert_eq!(view.target.as_str(), target.0);
        let bodies = date_bodies(&view);
        assert!(bodies.contains(&"old30".to_owned()) && bodies.contains(&"old29".to_owned()) && bodies.contains(&"old31".to_owned()), "{bodies:?}");
        assert!(!view.at_end && bodies.len() < 150, "not the history in between: {}", bodies.len());
        let newer = f.page(true).await;
        assert!(date_bodies(&newer).len() > bodies.len(), "scrolls down");
        let older = f.page(false).await;
        assert!(date_bodies(&older).contains(&"old00".to_owned()), "scrolls up");

        assert_eq!(f.open_event("$nothing:matrix-desktop.test").await.err(), Some(DateError::NoMessage));
        room_request(&f.config, "alice", reqwest::Method::PUT, &format!("rooms/{}/redact/{}/redact-1", f.room, sent[10].0), serde_json::json!({})).await;
        assert_eq!(f.open_event(&sent[10].0).await.err(), Some(DateError::NoMessage), "a deleted message");
    });
}

/// A pinned reply of a thread: the thread around it, and not taken for the live end of the room.
#[test]
#[ignore = "requires disposable homeserver; needs the external test harness (not in this repo)"]
fn disposable_date_jump_to_a_reply_in_a_thread() {
    runtime().block_on(async {
        let f = DateFixture::new(690, serde_json::json!([])).await;
        let root = f.text("root").await;
        let mut replies = Vec::new();
        for i in 0..5 {
            replies.push(f.put("m.room.message", serde_json::json!({"msgtype":"m.text","body":format!("reply {i}"),"m.relates_to":{"rel_type":"m.thread","event_id":root.0}})).await);
        }
        for i in 0..80 {
            f.text(&format!("after{i}")).await;
        }
        f.client.sync_once(matrix_sdk::config::SyncSettings::default()).await.unwrap();
        let view = f.open_event(&replies[2].0).await.expect("open");
        let bodies = date_bodies(&view);
        assert_eq!(view.target.as_str(), replies[2].0);
        assert!(view.events.iter().any(|e| e.event_id.as_str() == replies[2].0), "the reply is a row: {bodies:?}");
        // All five replies fit: nothing newer is left to ask for.
        assert!(view.at_end, "the end of the thread is reached: {bodies:?}");
    });
}

/// An old encrypted message on a new device: its key comes from the backup.
#[test]
#[ignore = "requires disposable homeserver; needs the external test harness (not in this repo)"]
fn disposable_date_jump_to_an_encrypted_message_with_the_key_from_the_backup() {
    runtime().block_on(async {
        let mut f = DateFixture::new(700, serde_json::json!([{"type":"m.room.encryption","state_key":"","content":{"algorithm":"m.megolm.v1.aes-sha2"}}])).await;
        f.client.encryption().wait_for_e2ee_initialization_tasks().await;
        f.client.sync_once(matrix_sdk::config::SyncSettings::default()).await.unwrap();
        let key = f.client.encryption().recovery().enable().wait_for_backups_to_upload().await.unwrap();
        let room = f.client.get_room(&matrix_sdk::ruma::RoomId::parse(&f.room).unwrap()).unwrap();
        use matrix_sdk::ruma::events::room::message::RoomMessageEventContent as Msg;
        let target = room.send(Msg::text_plain("old secret")).await.unwrap().response.event_id;
        for i in 0..60 {
            room.send(Msg::text_plain(format!("later {i}"))).await.unwrap();
        }
        f.client.encryption().backups().wait_for_steady_state().await.unwrap();
        // Another device of the same account: it has the recovery secrets and none of the room keys.
        f.client = login(&f.config, "alice", 701).await.client.unwrap();
        f.client.encryption().wait_for_e2ee_initialization_tasks().await;
        f.client.sync_once(matrix_sdk::config::SyncSettings::default()).await.unwrap();
        f.client.encryption().recovery().recover(&key).await.unwrap();
        f.scope.account_id = AccountId::new(700);
        let view = f.open_event(target.as_str()).await.expect("open");
        assert!(date_bodies(&view).contains(&"old secret".to_owned()), "{:?}", date_bodies(&view));
    });
}

/// The key is nowhere (not even in the backup): the open waits for it once, a further page does not wait again.
#[test]
#[ignore = "requires disposable homeserver; needs the external test harness (not in this repo)"]
fn disposable_date_jump_waits_for_a_missing_key_only_on_opening() {
    runtime().block_on(async {
        let mut f = DateFixture::new(710, serde_json::json!([{"type":"m.room.encryption","state_key":"","content":{"algorithm":"m.megolm.v1.aes-sha2"}}])).await;
        f.client.encryption().wait_for_e2ee_initialization_tasks().await;
        f.client.sync_once(matrix_sdk::config::SyncSettings::default()).await.unwrap();
        let key = f.client.encryption().recovery().enable().wait_for_backups_to_upload().await.unwrap();
        let room = f.client.get_room(&matrix_sdk::ruma::RoomId::parse(&f.room).unwrap()).unwrap();
        use matrix_sdk::ruma::events::room::message::RoomMessageEventContent as Msg;
        let target = room.send(Msg::text_plain("lost secret")).await.unwrap().response.event_id;
        f.client.encryption().backups().wait_for_steady_state().await.unwrap();
        let version = room_request(&f.config, "alice", reqwest::Method::GET, "room_keys/version", serde_json::json!({})).await["version"].as_str().unwrap().to_owned();
        room_request(&f.config, "alice", reqwest::Method::DELETE, &format!("room_keys/keys/{}?version={version}", f.room), serde_json::json!({})).await;
        f.client = login(&f.config, "alice", 711).await.client.unwrap();
        f.client.encryption().wait_for_e2ee_initialization_tasks().await;
        f.client.sync_once(matrix_sdk::config::SyncSettings::default()).await.unwrap();
        f.client.encryption().recovery().recover(&key).await.unwrap();
        assert!(f.client.encryption().backups().are_enabled().await);
        f.scope.account_id = AccountId::new(710);
        let asked = std::time::Instant::now();
        let view = f.open_event(target.as_str()).await.expect("open");
        let opened = asked.elapsed();
        assert!(view.events.iter().any(|e| e.utd && e.event_id == view.target), "the key must be missing: {:?}", date_bodies(&view));
        let asked = std::time::Instant::now();
        f.page(false).await;
        let older = asked.elapsed();
        let asked = std::time::Instant::now();
        f.page(true).await;
        let newer = asked.elapsed();
        println!("LOST_KEY open={opened:?} older={older:?} newer={newer:?}");
        let wait = std::time::Duration::from_secs(5);
        assert!(opened >= wait, "the open gives the backup its time: {opened:?}");
        assert!(older < wait && newer < wait, "a page does not wait again: {older:?} {newer:?}");
    });
}

/// Thread roots next to the target whose replies are not on this device: the view does not wait the SDK's 3 s for a
/// pagination token that never comes, root after root, and still counts their replies.
#[test]
#[ignore = "requires disposable homeserver; needs the external test harness (not in this repo)"]
fn disposable_date_jump_next_to_thread_roots_does_not_wait() {
    runtime().block_on(async {
        let f = DateFixture::new(720, serde_json::json!([])).await;
        let target = f.text("target").await;
        let mut roots = Vec::new();
        for r in 0..3 {
            let root = f.text(&format!("root{r}")).await;
            for i in 0..2 {
                f.put("m.room.message", serde_json::json!({"msgtype":"m.text","body":format!("reply {r}.{i}"),"m.relates_to":{"rel_type":"m.thread","event_id":root.0}})).await;
            }
            roots.push(root.0);
        }
        for i in 0..80 {
            f.text(&format!("after{i}")).await;
        }
        f.client.sync_once(matrix_sdk::config::SyncSettings::default()).await.unwrap();
        let asked = std::time::Instant::now();
        let view = f.open_event(&target.0).await.expect("open");
        let opened = asked.elapsed();
        println!("THREAD_ROOTS open={opened:?}");
        for root in &roots {
            let row = view.events.iter().find(|e| e.event_id.as_str() == root).expect("the root is a row");
            assert_eq!(row.thread.as_ref().expect("a thread").num_replies, Some(2), "{opened:?}");
        }
        assert!(opened < std::time::Duration::from_millis(2500), "the view waited: {opened:?}");
    });
}
