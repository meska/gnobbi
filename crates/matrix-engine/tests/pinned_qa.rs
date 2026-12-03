//! Pinned messages across two accounts on a disposable Synapse or Tuwunel: alice (creator, may pin) pins, adds and unpins, bob (may not)
//! follows the room with `pinned::follow` as the app does. Prints `QA <name> PASS|FAIL detail`.
//! Driver: PROBE_TARGET=pinned_qa PROBE_TEST=pinned_scenarios PROBE_SERVER=synapse|tuwunel PROBE_FEATURES=sdk python3 tools/timeline_probe.py
#![cfg(feature = "sdk")]
#![recursion_limit = "512"]
use matrix_domain::{AccountId, RoomId, RoomScope, pinned::PinnedList};
use matrix_engine::{
    operations::{OperationError, OperationResult},
    pinned,
    sdk::{
        Client,
        reqwest::Certificate,
        ruma::{
            OwnedEventId, OwnedRoomId, assign,
            api::client::room::create_room::v3::{CreationContent, Request as CreateRoomRequest, RoomPreset},
            events::{reaction::ReactionEventContent, relation::Annotation, room::message::{ReplacementMetadata, RoomMessageEventContent}},
            serde::Raw,
        },
        sliding_sync::VersionBuilder,
    },
    sdk_ui::sync_service::SyncService,
};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedReceiver;

fn report(failed: &mut Vec<String>, name: &str, ok: bool, detail: String) {
    eprintln!("QA {name} {} {detail}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        failed.push(name.to_owned());
    }
}

async fn until<T>(what: &str, secs: u64, mut f: impl AsyncFnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = f().await {
            return v;
        }
        assert!(start.elapsed() < Duration::from_secs(secs), "timeout: {what}");
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

async fn client(config: &serde_json::Value, who: &str) -> Client {
    let store = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join(format!("stores/{who}-pinned"));
    std::fs::create_dir_all(&store).unwrap();
    let ca = Certificate::from_pem(&std::fs::read(config["ca"].as_str().unwrap()).unwrap()).unwrap();
    let c = Client::builder()
        .homeserver_url(config["url"].as_str().unwrap())
        .add_root_certificates(vec![ca])
        .request_config(matrix_engine::sdk::config::RequestConfig::new().timeout(Duration::from_secs(180)))
        .sliding_sync_version_builder(VersionBuilder::DiscoverUnstable)
        .sqlite_store(&store, Some("synthetic-passphrase-pinned-1"))
        .build()
        .await
        .unwrap();
    c.matrix_auth().login_username(config[format!("{who}_mxid")].as_str().unwrap(), config[format!("{who}_password")].as_str().unwrap()).send().await.unwrap();
    c
}

/// The next `Pinned` answer of the follower that satisfies `ok`, within `secs`: (list with the order the app shows, may_pin).
async fn next_pinned(rx: &mut UnboundedReceiver<OperationResult>, secs: u64, ok: impl Fn(&PinnedList) -> bool) -> Option<(PinnedList, bool)> {
    let end = Instant::now() + Duration::from_secs(secs);
    let mut last = None;
    while let Ok(Some(r)) = tokio::time::timeout(end.saturating_duration_since(Instant::now()), rx.recv()).await {
        if let OperationResult::Pinned { entries, may_pin, .. } = r {
            let mut list = PinnedList::default();
            list.set(entries);
            let hit = ok(&list);
            eprintln!("QA trace pinned update: {} entries {:?}", list.count(), list.entries().iter().map(|e| e.text.clone()).collect::<Vec<_>>());
            last = Some((list, may_pin));
            if hit {
                return last;
            }
        }
    }
    last.filter(|(l, _)| ok(l))
}

#[test]
#[ignore = "requires the timeline_probe script"]
fn pinned_scenarios() {
    let config: serde_json::Value = serde_json::from_slice(&std::fs::read(std::env::var("FIXTURE_AUTH_CONFIG").unwrap()).unwrap()).unwrap();
    let mut failed = Vec::new();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let (a, b) = (client(&config, "alice").await, client(&config, "bob").await);
        let mut creation = CreationContent::new();
        creation.federate = false;
        let req = assign!(CreateRoomRequest::new(), {
            preset: Some(RoomPreset::PrivateChat),
            invite: vec![b.user_id().unwrap().to_owned()],
            creation_content: Some(Raw::new(&creation).unwrap()),
        });
        let id: OwnedRoomId = a.create_room(req).await.unwrap().room_id().to_owned();
        b.join_room_by_id(&id).await.unwrap();
        let (sa, sb) = (SyncService::builder(a.clone()).build().await.unwrap(), SyncService::builder(b.clone()).build().await.unwrap());
        sa.start().await;
        sb.start().await;
        let ra = until("alice room", 40, async || a.get_room(&id)).await;
        let rb = until("bob room", 40, async || b.get_room(&id)).await;
        let mut ev: Vec<OwnedEventId> = Vec::new();
        for i in 1..=6 {
            // A loaded disposable server may time a send out: tried a few times (the text carries the number, a repeat is harmless).
            let mut sent = None;
            for _ in 0..5 {
                if let Ok(r) = ra.send(RoomMessageEventContent::text_plain(format!("messaggio {i}"))).await {
                    sent = Some(r.response.event_id);
                    break;
                }
            }
            ev.push(sent.expect("send failed"));
            tokio::time::sleep(Duration::from_millis(20)).await; // distinct origin_server_ts: the list orders by it
        }
        let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(id.as_str()) };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let _watch = pinned::follow(b.clone(), AccountId::new(1), scope.clone(), tx, tokio::sync::watch::channel(Some(sb.room_list_service())).1);
        let (txa, mut rxa) = tokio::sync::mpsc::unbounded_channel();
        let _watch_a = pinned::follow(a.clone(), AccountId::new(1), scope.clone(), txa, tokio::sync::watch::channel(Some(sa.room_list_service())).1);
        let set = |c: &Client, e: &OwnedEventId, on| { let (c, e, scope) = (c.clone(), e.clone(), scope.clone()); async move {
            let mut r = Err(OperationError::Transport);
            for _ in 0..4 {
                r = pinned::set(&c, AccountId::new(1), &scope, e.as_str(), on).await;
                if !matches!(r, Err(OperationError::Transport)) { break; }
            }
            r
        } };

        // 1. nothing pinned: bob gets an empty list and no right to pin, alice gets the right.
        let first = next_pinned(&mut rx, 30, |_| true).await;
        report(&mut failed, "s0.bob-empty-and-may-not-pin", first.as_ref().is_some_and(|(l, may)| l.count() == 0 && !may), format!("{:?}", first.map(|(l, m)| (l.count(), m))));
        let first_a = next_pinned(&mut rxa, 30, |_| true).await;
        report(&mut failed, "s0.alice-may-pin", first_a.as_ref().is_some_and(|(_, may)| *may), format!("{:?}", first_a.map(|(l, m)| (l.count(), m))));

        // 2. scenario 1: alice pins one message; bob sees it with sender and text, «1/1».
        report(&mut failed, "s1.alice-pins", set(&a, &ev[1], true).await.is_ok(), String::new());
        let one = next_pinned(&mut rx, 30, |l| l.count() == 1).await;
        let e = one.as_ref().map(|(l, _)| l.entries()[0].clone());
        report(&mut failed, "s1.bob-sees-1-of-1", one.as_ref().is_some_and(|(l, _)| l.position() == Some((1, 1))) && e.as_ref().is_some_and(|e| e.event_id == ev[1].as_str() && e.text == "messaggio 2" && e.sender.starts_with("@alice:")), format!("{e:?}"));

        // 3. scenario 2: more pins; bob sees 1/N newest first and the tap cycles through all of them back to the first.
        for i in [3, 5] {
            set(&a, &ev[i], true).await.unwrap();
        }
        let many = next_pinned(&mut rx, 30, |l| l.count() == 3).await;
        let order: Vec<_> = many.as_ref().map(|(l, _)| l.entries().iter().map(|e| e.text.clone()).collect()).unwrap_or_default();
        report(&mut failed, "s2.bob-sees-1-of-3-newest-first", many.is_some() && order == ["messaggio 6", "messaggio 4", "messaggio 2"], format!("{order:?}"));
        if let Some((mut l, _)) = many {
            let cycle: Vec<_> = (0..4).map(|_| l.advance().map(str::to_owned)).collect();
            let want = [ev[3].as_str(), ev[1].as_str(), ev[5].as_str(), ev[3].as_str()].map(|s| Some(s.to_owned()));
            report(&mut failed, "s2.tap-cycles-and-wraps", cycle == want, format!("{cycle:?}"));
        }

        // 4. scenario 4: bob may not pin, neither through the menu rule nor on the server.
        let denied = set(&b, &ev[0], true).await;
        report(&mut failed, "s4.bob-forbidden-on-the-server", matches!(denied, Err(OperationError::Forbidden)), format!("{denied:?}"));

        // 5. edge: a pinned message that is redacted afterwards.
        for _ in 0..4 { if ra.redact(&ev[5], Some("qa"), None).await.is_ok() { break; } }
        let after = next_pinned(&mut rx, 20, |l| !l.is_pinned(ev[5].as_str()) || l.entries().iter().any(|e| e.event_id == ev[5].as_str() && e.text.is_empty())).await;
        report(&mut failed, "edge.redacted-pin-leaves-or-shows-no-text", after.is_some(), format!("{:?}", after.map(|(l, _)| l.entries().iter().map(|e| (e.event_id == ev[5].as_str(), e.text.clone())).collect::<Vec<_>>())));

        // 6. scenario 3: alice unpins what is left; the list empties for bob (the bar goes away).
        for i in [1, 3, 5] {
            set(&a, &ev[i], false).await.unwrap();
        }
        let none = next_pinned(&mut rx, 30, |l| l.count() == 0).await;
        report(&mut failed, "s3.bob-list-empties-after-unpin", none.is_some(), format!("{:?}", none.map(|(l, _)| l.count())));
        let again = set(&a, &ev[1], false).await;
        report(&mut failed, "s3.unpin-twice-is-success", again.is_ok(), format!("{again:?}"));

        // 7. B1: what is linked to a pin (bob's reaction, alice's edit) is not a pin: bob keeps seeing one entry, always with its sender.
        set(&a, &ev[0], true).await.unwrap();
        next_pinned(&mut rx, 30, |l| l.count() == 1).await;
        for _ in 0..4 { if rb.send(ReactionEventContent::new(Annotation::new(ev[0].clone(), "👍".into()))).await.is_ok() { break; } }
        for _ in 0..4 { if ra.send(RoomMessageEventContent::text_plain("* messaggio 1 modificato").make_replacement(ReplacementMetadata::new(ev[0].clone(), None))).await.is_ok() { break; } }
        let end = Instant::now() + Duration::from_secs(25);
        let mut seen = Vec::new();
        while let Ok(Some(r)) = tokio::time::timeout(end.saturating_duration_since(Instant::now()), rx.recv()).await {
            if let OperationResult::Pinned { entries, .. } = r {
                seen.push(entries.iter().map(|e| (e.event_id == ev[0].as_str(), e.sender.clone(), e.text.clone())).collect::<Vec<_>>());
            }
        }
        report(&mut failed, "b1.reaction-and-edit-are-not-pins", !seen.is_empty() && seen.iter().all(|l| l.len() == 1 && l[0].0 && l[0].1.starts_with("@alice:")), format!("{seen:?}"));
    });
    assert!(failed.is_empty(), "failed: {failed:?}");
}
