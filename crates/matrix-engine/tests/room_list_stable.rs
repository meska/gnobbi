//! Frame-by-frame probe and regression test: a populated room list never drops to zero rows while the
//! sync stream restarts (new `sliding::run` on the same account, as on resume or reconnect).
//! Rows are counted exactly as the sidebar applies the stream (Upsert adds, Remove drops); one «frame»
//! is every event that arrived during one 16 ms tick, and every row-count change prints a line:
//!   `FRAME <n> +<ms>ms rows=<count> (<delta>)  [N->0 DROP]`
//! Scenarios: first open, new stream on the same account, a network outage in the middle of a run (a TCP
//! proxy in front of the homeserver cuts every connection, then lets them through), rooms really left
//! (the empty list must still show), another account.
//! Runs on a real homeserver: `tools/ct.sh 'PROBE_TEST=room_list_stable python3 tools/room_mgmt_probe.py'`
//! (set `PROBE_SERVER=tuwunel` for Tuwunel). Reads the fixture config from FIXTURE_AUTH_CONFIG.
#![cfg(feature = "sdk")]
#![recursion_limit = "512"]
use matrix_domain::AccountId;
use matrix_engine::{
    RoomListDiff, RoomListEvent, RoomSummary, RoomSyncStatus, bounded,
    room_sync::RoomSync,
    sdk::{
        Client,
        reqwest::Certificate,
        ruma::{
            api::client::room::create_room::v3::{Request as CreateRoom, RoomPreset},
            assign,
            events::room::message::RoomMessageEventContent,
        },
        sliding_sync::VersionBuilder,
    },
    sliding,
};
use std::{
    collections::BTreeMap,
    num::NonZeroUsize,
    time::{Duration, Instant},
};

use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};
use tokio::{net::{TcpListener, TcpStream}, task::AbortHandle};

const TICK: Duration = Duration::from_millis(16);
const WAIT: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Probe {
    start: Option<Instant>,
    frame: u64,
    rows: BTreeMap<String, RoomSummary>,
    order: Vec<String>,
    ready: bool,
    /// Frames where the count went from N>0 to 0 (`frame`, N).
    drops: Vec<(u64, usize)>,
}

impl Probe {
    fn apply(&mut self, event: RoomListEvent) {
        match event {
            RoomListEvent::Diff(RoomListDiff::Upsert(r)) => {
                self.rows.insert(r.scope.room_id.as_str().to_owned(), *r);
            }
            RoomListEvent::Diff(RoomListDiff::Remove(s)) => {
                self.rows.remove(s.room_id.as_str());
            }
            RoomListEvent::Order(o) => {
                self.order = o.iter().map(|s| s.room_id.as_str().to_owned()).collect();
            }
            RoomListEvent::Status(RoomSyncStatus::Ready) => self.ready = true,
            RoomListEvent::Status(RoomSyncStatus::Connecting) => {}
            RoomListEvent::Status(_) => panic!("adapter reported a failure"),
            RoomListEvent::TimelineActivity(_) | RoomListEvent::Alert(..) | RoomListEvent::Typing(..) | RoomListEvent::IgnoreListChanged => {}
        }
    }

    /// Drains one frame; prints a line when the row count changed.
    fn frame(&mut self, rx: &mut matrix_engine::Receiver<RoomListEvent>, label: &str) {
        let before = self.rows.len();
        while let Ok(event) = rx.try_recv() {
            self.apply(event);
        }
        self.frame += 1;
        let after = self.rows.len();
        if after != before {
            let ms = self.start.get_or_insert_with(Instant::now).elapsed().as_millis();
            let drop = before > 0 && after == 0;
            if drop {
                self.drops.push((self.frame, before));
            }
            eprintln!(
                "FRAME {:>5} +{ms:>6}ms rows={after:<3} ({:+}) {label}{}",
                self.frame,
                after as i64 - before as i64,
                if drop { format!("  [{before}->0 DROP]") } else { String::new() }
            );
        }
    }

    /// Name, unread and preview per room: what the user reads in a row.
    fn snapshot(&self) -> BTreeMap<String, (String, u64, Option<String>)> {
        self.rows
            .iter()
            .map(|(id, r)| (id.clone(), (r.name.clone(), r.unread, r.info.preview.clone())))
            .collect()
    }
}

/// Runs a fresh `sliding::run` on `sync`, drawing frames until `done` holds or `window` passes.
/// The run is dropped (service stopped) on return: the next call is a new stream on the same account.
async fn stream(
    sync: &mut RoomSync,
    probe: &mut Probe,
    label: &str,
    window: Duration,
    done: impl Fn(&Probe) -> bool,
) -> bool {
    let (mut tx, mut rx) = bounded(NonZeroUsize::new(1024).unwrap());
    let started = Instant::now();
    tokio::select! {
        () = sliding::run(sync, &mut tx, || {}) => panic!("{label}: the run ended by itself"),
        hit = async {
            loop {
                tokio::time::sleep(TICK).await;
                probe.frame(&mut rx, label);
                if done(probe) { return true; }
                if started.elapsed() > window { return false; }
            }
        } => hit,
    }
}

/// TCP pass-through (TLS untouched) to the homeserver; `set_down(true)` cuts every connection and refuses new ones.
#[derive(Clone)]
struct Proxy {
    port: u16,
    down: Arc<AtomicBool>,
    conns: Arc<Mutex<Vec<AbortHandle>>>,
}

impl Proxy {
    async fn start(upstream: u16) -> Proxy {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = Proxy { port: listener.local_addr().unwrap().port(), down: Arc::default(), conns: Arc::default() };
        let state = proxy.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                if state.down.load(Ordering::SeqCst) {
                    continue;
                }
                let task = tokio::spawn(async move {
                    if let Ok(mut up) = TcpStream::connect(("127.0.0.1", upstream)).await {
                        let _ = tokio::io::copy_bidirectional(&mut socket, &mut up).await;
                    }
                });
                state.conns.lock().unwrap().push(task.abort_handle());
            }
        });
        proxy
    }

    fn set_down(&self, down: bool) {
        self.down.store(down, Ordering::SeqCst);
        if down {
            for c in self.conns.lock().unwrap().drain(..) {
                c.abort();
            }
        }
    }
}

async fn login(config: &serde_json::Value, who: &str, url: &str) -> Client {
    let mut builder = Client::builder()
        .homeserver_url(url)
        .sliding_sync_version_builder(VersionBuilder::None)
        // Synapse's login well-known would send the client around the proxy.
        .respect_login_well_known(false)
        .with_enable_automatic_back_pagination(true);
    if let Some(ca) = config["ca"].as_str() {
        builder = builder.add_root_certificates(vec![Certificate::from_pem(&std::fs::read(ca).unwrap()).unwrap()]);
    }
    let client = builder.build().await.unwrap();
    client
        .matrix_auth()
        .login_username(
            config[format!("{who}_mxid")].as_str().unwrap(),
            config[format!("{who}_password")].as_str().unwrap(),
        )
        .send()
        .await
        .unwrap();
    client
}

#[test]
#[ignore = "requires the room_mgmt_probe.py script (PROBE_TEST=room_list_stable)"]
fn a_populated_room_list_never_drops_to_zero_across_stream_restarts() {
    let config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(std::env::var("FIXTURE_AUTH_CONFIG").unwrap()).unwrap()).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        const ROOMS: usize = 3;
        let url = config["url"].as_str().unwrap();
        let upstream: u16 = url.trim_end_matches('/').rsplit(':').next().unwrap().parse().unwrap();
        let proxy = Proxy::start(upstream).await;
        let proxied = format!("https://localhost:{}/", proxy.port);
        let alice = login(&config, "alice", &proxied).await;
        let mut created = Vec::new();
        for i in 0..ROOMS {
            let room = alice
                .create_room(assign!(CreateRoom::new(), {
                    preset: Some(RoomPreset::PrivateChat),
                    name: Some(format!("stable-{i}")),
                }))
                .await
                .unwrap();
            room.send(RoomMessageEventContent::text_plain(format!("hello {i}"))).await.unwrap();
            created.push(room);
        }
        let mut sync = RoomSync::from_client(AccountId::new(1), alice.clone());
        let mut probe = Probe::default();

        // 1. First open, nothing cached: loading as today (rows 0 until the server answers, then all of them).
        let full = |p: &Probe| p.ready && p.rows.len() >= ROOMS && p.order.len() >= ROOMS && p.rows.values().all(|r| r.info.preview.is_some());
        assert!(stream(&mut sync, &mut probe, "first-open", WAIT, full).await, "first open never listed {ROOMS} rooms");
        assert!(probe.drops.is_empty(), "first open: {:?}", probe.drops);
        let (rows, order) = (probe.snapshot(), probe.order.clone());

        // 2. New stream on the same account (resume / reconnect / sync restart), three times in a row.
        for n in 1..=3 {
            let label = format!("restart-{n}");
            let settled = stream(&mut sync, &mut probe, &label, Duration::from_secs(8), |p| {
                !p.drops.is_empty()
            })
            .await;
            assert!(
                !settled && probe.drops.is_empty(),
                "{label}: the list dropped from N rows to 0 while the stream restarted: {:?}",
                probe.drops
            );
            assert_eq!(probe.snapshot(), rows, "{label}: names, badges or previews changed");
            assert_eq!(probe.order, order, "{label}: the order changed");
        }

        // 2b. The network goes away in the middle of a run and comes back: the SDK goes offline and restarts its sync.
        let cut = proxy.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(6)).await;
            cut.set_down(true);
            tokio::time::sleep(Duration::from_secs(12)).await;
            cut.set_down(false);
        });
        let dropped = stream(&mut sync, &mut probe, "outage", Duration::from_secs(60), |p| !p.drops.is_empty()).await;
        assert!(!dropped && probe.drops.is_empty(), "outage: the list dropped from N rows to 0 around the reconnection: {:?}", probe.drops);
        assert_eq!(probe.snapshot(), rows, "outage: names, badges or previews changed");
        assert_eq!(probe.order, order, "outage: the order changed");

        // 3. A legitimate empty list is still shown: the account leaves every room, the list ends at 0
        // (no stale rows), and that is not counted against the no-drop rule above.
        for room in &created {
            room.leave().await.unwrap();
        }
        let empty = |p: &Probe| p.rows.is_empty();
        assert!(stream(&mut sync, &mut probe, "left-all", WAIT, empty).await, "rooms left on the server stayed in the list: {:?}", probe.rows.keys());

        // 4. Another account on its own stream starts empty: nothing of the first account is shown.
        let bob = login(&config, "bob", url).await;
        let mut other = RoomSync::from_client(AccountId::new(2), bob);
        let mut other_probe = Probe::default();
        stream(&mut other, &mut other_probe, "other-account", Duration::from_secs(8), |_| false).await;
        assert!(other_probe.ready, "second account never became ready");
        assert!(
            other_probe.rows.keys().all(|id| !created.iter().any(|r| r.room_id().as_str() == id)),
            "the second account shows rooms of the first"
        );
        eprintln!("OK: {} frames, drops={:?}", probe.frame, probe.drops);
    });
}
