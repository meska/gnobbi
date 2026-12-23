// Real protocol tests; the launcher creates a fresh isolated Synapse per contract.
#[test]
#[ignore = "fixture peer only; needs the external test harness (not in this repo)"]
fn fixture_gui_verification_peer() {
    runtime().block_on(async {
        use crate::verification::{VerificationAction as Action, VerificationState as State};
        use matrix_sdk::ruma::events::key::verification::request::ToDeviceKeyVerificationRequestEvent;
        let config = fixture();
        let root = std::path::Path::new(config["ca"].as_str().unwrap()).parent().unwrap();
        let client = matrix_sdk::Client::builder()
            .homeserver_url(config["url"].as_str().unwrap())
            .disable_well_known_lookup(true).respect_login_well_known(false)
            .http_client(http(&config)).build().await.unwrap();
        client.matrix_auth().login_username("@alice:matrix-desktop.test", config["alice_password"].as_str().unwrap())
            .device_id("PEER").send().await.unwrap();
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let incoming = requests.clone();
        client.add_event_handler(move |event: ToDeviceKeyVerificationRequestEvent| {
            let incoming = incoming.clone();
            async move { incoming.lock().unwrap().push((event.sender.to_string(), event.content.transaction_id.to_string())); }
        });
        client.encryption().wait_for_e2ee_initialization_tasks().await;
        peer_sync(&client).await;
        peer_sync(&client).await;
        let peer = AccountSession { account_id: AccountId::new(24), client: Some(client.clone()), store: None };
        std::fs::write(root.join("peer-ready"), "ready").unwrap();
        let mut flow: Option<crate::verification::VerificationFlow> = None;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(85);
        while !root.join("peer-stop").exists() {
            assert!(std::time::Instant::now() < deadline, "fixture peer deadline");
            peer_sync(&client).await;
            let request = requests.lock().unwrap().pop();
            if let Some((user, id)) = request {
                let mut next = peer.receive_device_verification(&user, &id).await.unwrap();
                next.perform(Action::Accept).await.unwrap();
                flow = Some(next);
            }
            if let Some(flow) = &mut flow {
                if let Some(sas) = client.encryption().get_verification(client.user_id().unwrap(), &flow.snapshot().await.unwrap().flow_id).await.and_then(|v| v.sas())
                    && matches!(sas.state(), matrix_sdk::encryption::verification::SasState::Started { .. }) {
                        flow.perform(Action::AcceptSas).await.unwrap();
                    }
                let snapshot = flow.snapshot().await.unwrap();
                if let State::Compare { decimals } = snapshot.state {
                    std::fs::write(root.join("peer-sas"), serde_json::to_vec(&decimals).unwrap()).unwrap();
                    if root.join("peer-confirm").exists() {
                        std::fs::remove_file(root.join("peer-confirm")).unwrap();
                        flow.perform(Action::Confirm).await.unwrap();
                    }
                }
                if matches!(snapshot.state, State::Verified | State::Mismatched | State::Cancelled) {
                    let label = match snapshot.state { State::Verified => "verified", State::Mismatched => "mismatched", _ => "cancelled" };
                    if snapshot.state == State::Verified { assert!(snapshot.device_verified); }
                    std::fs::write(root.join("peer-state"), label).unwrap();
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_verification_request_is_scoped_and_untrusted() {
    runtime().block_on(async {
        let config = fixture();
        let (session, peer) = verification_pair(&config).await;
        let flow = session
            .request_device_verification(
                peer.user_id().unwrap().as_str(),
                peer.device_id().unwrap().as_str(),
            )
            .await
            .unwrap();
        let snapshot = flow.snapshot().await.unwrap();
        assert_eq!(snapshot.account_id, AccountId::new(23));
        assert_eq!(snapshot.user_id, peer.user_id().unwrap().as_str());
        assert_eq!(snapshot.device_id, peer.device_id().unwrap().as_str());
        assert_eq!(
            snapshot.state,
            crate::verification::VerificationState::Waiting
        );
        assert!(!snapshot.device_verified);
        assert!(!snapshot.flow_id.is_empty());
    });
}

async fn verification_pair(config: &serde_json::Value) -> (AccountSession, matrix_sdk::Client) {
    verification_pair_via(config, config).await
}

/// `via` is the homeserver config the client under test (alice, account 23) logs in with: the
/// fixture fault proxy for fault tests, otherwise the server itself. Every other client is direct.
async fn verification_pair_via(config: &serde_json::Value, via: &serde_json::Value) -> (AccountSession, matrix_sdk::Client) {
    let (_room, _alice, peer) = encrypted_pair(config).await;
    let session = login(via, "alice", 23).await;
    let client = session.client.as_ref().unwrap();
    client
        .encryption()
        .wait_for_e2ee_initialization_tasks()
        .await;
    verification_sync(client).await;
    verification_sync(client).await;
    // The extra requester device was logged in after encrypted_pair. Deliver the
    // device-list change and flush the SDK key query before requesting verification.
    peer_sync(&peer).await;
    peer_sync(&peer).await;
    (session, peer)
}

/// The requester is the client under test (sliding); the peer device stays a plain SDK client.
async fn verification_sync(client: &matrix_sdk::Client) {
    crate::room_sync::RoomSync::sliding_catch_up(client).await.unwrap();
}

async fn peer_sync(peer: &matrix_sdk::Client) {
    peer.sync_once(matrix_sdk::config::SyncSettings::default().timeout(std::time::Duration::ZERO))
        .await
        .unwrap();
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_verification_sas_confirmation_verifies_exact_devices() {
    runtime().block_on(async {
        use crate::verification::{VerificationAction as Action, VerificationState as State};
        let config = fixture();
        let (alice, peer) = verification_pair(&config).await;
        let bob = AccountSession {
            account_id: AccountId::new(24),
            client: Some(peer.clone()),
            store: None,
        };
        let client = alice.client.as_ref().unwrap();
        let (mut flow, mut incoming) = verification_comparison(&alice, &bob).await;
        let left = flow.snapshot().await.unwrap();
        let right = incoming.snapshot().await.unwrap();
        assert!(matches!(left.state, State::Compare { .. }));
        assert_eq!(
            left.state, right.state,
            "real ECDH SAS must match on both devices"
        );
        assert!(!left.device_verified);
        assert!(!right.device_verified);
        assert_eq!(left.sas_emoji, right.sas_emoji, "same emoji on both sides");
        assert_eq!(left.sas_emoji.as_ref().map(Vec::len), Some(7));
        flow.perform(Action::Confirm).await.unwrap();
        assert_ne!(flow.snapshot().await.unwrap().state, State::Verified);
        peer_sync(&peer).await;
        incoming.perform(Action::Confirm).await.unwrap();
        verification_sync(client).await;
        peer_sync(&peer).await;
        verification_sync(client).await;
        let left = flow.snapshot().await.unwrap();
        let right = incoming.snapshot().await.unwrap();
        assert_eq!(left.state, State::Verified);
        assert_eq!(right.state, State::Verified);
        assert!(left.device_verified);
        assert!(right.device_verified);
        assert_eq!(left.device_id, peer.device_id().unwrap().as_str());
        assert_eq!(right.device_id, client.device_id().unwrap().as_str());
    });
}

async fn verification_comparison(
    alice: &AccountSession,
    bob: &AccountSession,
) -> (
    crate::verification::VerificationFlow,
    crate::verification::VerificationFlow,
) {
    use crate::verification::{VerificationAction as Action, VerificationState as State};
    let client = alice.client.as_ref().unwrap();
    let peer = bob.client.as_ref().unwrap();
    assert!(
        peer.encryption()
            .get_device(client.user_id().unwrap(), client.device_id().unwrap())
            .await
            .unwrap()
            .is_some(),
        "peer must track requester before delivery"
    );
    let mut flow = alice
        .request_device_verification(
            peer.user_id().unwrap().as_str(),
            peer.device_id().unwrap().as_str(),
        )
        .await
        .unwrap();
    let id = flow.snapshot().await.unwrap().flow_id;
    peer_sync(peer).await;
    let mut incoming = bob
        .receive_device_verification(client.user_id().unwrap().as_str(), &id)
        .await
        .unwrap();
    assert_eq!(incoming.snapshot().await.unwrap().state, State::Requested);
    incoming.perform(Action::Accept).await.unwrap();
    verification_sync(client).await;
    assert_eq!(flow.snapshot().await.unwrap().state, State::Ready);
    flow.perform(Action::StartSas).await.unwrap();
    peer_sync(peer).await;
    incoming.perform(Action::AcceptSas).await.unwrap();
    verification_sync(client).await;
    peer_sync(peer).await;
    verification_sync(client).await;
    (flow, incoming)
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_verification_cancel_keeps_both_devices_untrusted() {
    runtime().block_on(async {
        use crate::verification::{VerificationAction as Action, VerificationState as State};
        let config = fixture();
        let (alice, peer) = verification_pair(&config).await;
        let client = alice.client.as_ref().unwrap();
        let bob = AccountSession {
            account_id: AccountId::new(24),
            client: Some(peer.clone()),
            store: None,
        };
        let mut flow = alice
            .request_device_verification(
                peer.user_id().unwrap().as_str(),
                peer.device_id().unwrap().as_str(),
            )
            .await
            .unwrap();
        let id = flow.snapshot().await.unwrap().flow_id;
        peer_sync(&peer).await;
        let incoming = bob
            .receive_device_verification(client.user_id().unwrap().as_str(), &id)
            .await
            .unwrap();
        flow.perform(Action::Cancel).await.unwrap();
        peer_sync(&peer).await;
        for snapshot in [
            flow.snapshot().await.unwrap(),
            incoming.snapshot().await.unwrap(),
        ] {
            assert_eq!(snapshot.state, State::Cancelled);
            assert!(!snapshot.device_verified);
        }
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_verification_mismatch_never_trusts_devices() {
    runtime().block_on(async {
        use crate::verification::{VerificationAction as Action, VerificationState as State};
        let config = fixture();
        let (alice, peer) = verification_pair(&config).await;
        let bob = AccountSession {
            account_id: AccountId::new(24),
            client: Some(peer.clone()),
            store: None,
        };
        let (mut flow, incoming) = verification_comparison(&alice, &bob).await;
        flow.perform(Action::Mismatch).await.unwrap();
        peer_sync(&peer).await;
        for snapshot in [
            flow.snapshot().await.unwrap(),
            incoming.snapshot().await.unwrap(),
        ] {
            assert_eq!(snapshot.state, State::Mismatched);
            assert!(!snapshot.device_verified);
        }
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_verification_start_failure_is_terminal_untrusted() {
    runtime().block_on(async {
        use crate::verification::{
            VerificationAction as Action, VerificationError as Error, VerificationState as State,
        };
        let config = fixture();
        let (mut alice, peer) = verification_pair(&config).await;
        let bob = AccountSession {
            account_id: AccountId::new(24),
            client: Some(peer.clone()),
            store: None,
        };
        let mut flow = alice
            .request_device_verification(
                peer.user_id().unwrap().as_str(),
                peer.device_id().unwrap().as_str(),
            )
            .await
            .unwrap();
        let id = flow.snapshot().await.unwrap().flow_id;
        peer_sync(&peer).await;
        let mut incoming = bob
            .receive_device_verification(
                alice.client.as_ref().unwrap().user_id().unwrap().as_str(),
                &id,
            )
            .await
            .unwrap();
        incoming.perform(Action::Accept).await.unwrap();
        verification_sync(alice.client.as_ref().unwrap()).await;
        assert_eq!(flow.snapshot().await.unwrap().state, State::Ready);
        alice.logout().await.unwrap();
        assert_eq!(flow.perform(Action::StartSas).await, Err(Error::Transport));
        let snapshot = flow.snapshot().await.unwrap();
        assert_eq!(snapshot.state, State::Failed);
        assert!(!snapshot.device_verified);
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_verification_send_failure_is_not_success_or_trust() {
    runtime().block_on(async {
        use crate::verification::{
            VerificationAction as Action, VerificationError as Error, VerificationState as State,
        };
        let config = fixture();
        let (mut alice, peer) = verification_pair(&config).await;
        let mut flow = alice
            .request_device_verification(
                peer.user_id().unwrap().as_str(),
                peer.device_id().unwrap().as_str(),
            )
            .await
            .unwrap();
        alice.logout().await.unwrap();
        assert_eq!(flow.perform(Action::Cancel).await, Err(Error::Transport));
        let snapshot = flow.snapshot().await.unwrap();
        assert_eq!(snapshot.state, State::Failed);
        assert!(!snapshot.device_verified);
        assert_eq!(
            flow.perform(Action::Confirm).await,
            Err(Error::InvalidState)
        );
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_verification_worker_routes_devices_request_and_cancel() {
    use crate::verification::{
        VerificationAction as Action, VerificationCommand as Command, VerificationEvent as Event,
        VerificationState as State,
    };
    let config = fixture();
    let (session, _peer) = runtime().block_on(verification_pair(&config));
    let (mut worker, mut rooms) =
        crate::room_sync::RoomListWorker::spawn(move || async move { Ok(session) }).unwrap();
    let (mut commands, mut events) = worker.take_verification_route().unwrap();
    runtime().block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while !matches!(
                rooms.recv().await,
                Some(crate::RoomListEvent::Status(crate::RoomSyncStatus::Ready))
            ) {}
            commands
                .send(Command::List {
                    account_id: AccountId::new(23),
                })
                .await
                .unwrap_or_else(|_| panic!("command rejected"));
            let devices = match events.recv().await.unwrap() {
                Event::Devices {
                    account_id,
                    devices,
                } => {
                    assert_eq!(account_id, AccountId::new(23));
                    devices
                }
                _ => panic!("expected device list"),
            };
            let device = devices.first().expect("other alice device");
            assert_eq!(device.user_id, "@alice:matrix-desktop.test");
            commands
                .send(Command::Begin {
                    account_id: AccountId::new(23),
                    user_id: device.user_id.clone(),
                    device_id: device.device_id.clone(),
                })
                .await
                .unwrap_or_else(|_| panic!("command rejected"));
            // Profile and key-recovery events from the service's own ticks may come first.
            let snapshot = loop {
                if let Event::Snapshot(s) = events.recv().await.unwrap() {
                    break s;
                }
            };
            assert_eq!(snapshot.state, State::Waiting);
            assert!(!snapshot.device_verified);
            commands
                .send(Command::Act {
                    target: snapshot.target(),
                    action: Action::Cancel,
                })
                .await
                .unwrap_or_else(|_| panic!("command rejected"));
            loop {
                if let Event::Snapshot(snapshot) = events.recv().await.unwrap()
                    && snapshot.state == State::Cancelled
                {
                    assert!(!snapshot.device_verified);
                    break;
                }
            }
        })
        .await
        .unwrap();
    });
    worker.shutdown().unwrap();
}

type Route = (
    crate::Sender<crate::verification::VerificationCommand>,
    crate::Receiver<crate::verification::VerificationEvent>,
);

async fn service_snapshot(
    label: &str,
    route: &mut Route,
    wanted: impl Fn(&crate::verification::VerificationState) -> bool,
) -> crate::verification::VerificationSnapshot {
    tokio::time::timeout(std::time::Duration::from_secs(40), async {
        loop {
            if let crate::verification::VerificationEvent::Snapshot(s) = route.1.recv().await.expect("service alive")
                && wanted(&s.state)
            {
                return s;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("expected verification state in time: {label}"))
}

/// The service as `RoomListWorker` runs it, plus a plain /sync loop feeding the client.
fn serve(client: &matrix_sdk::Client, account: u64, tasks: &mut Vec<tokio::task::JoinHandle<()>>) -> Route {
    let (command_tx, command_rx) = crate::bounded(std::num::NonZeroUsize::new(8).unwrap());
    let (event_tx, event_rx) = crate::bounded(std::num::NonZeroUsize::new(64).unwrap());
    tasks.push(tokio::spawn(crate::verification::run_service(client.clone(), AccountId::new(account), command_rx, event_tx, None)));
    let syncing = client.clone();
    tasks.push(tokio::spawn(async move {
        loop {
            let _ = syncing.sync_once(matrix_sdk::config::SyncSettings::default().timeout(std::time::Duration::ZERO)).await;
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        }
    }));
    (command_tx, event_rx)
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_verification_busy_rejects_the_second_request() {
    use crate::verification::VerificationState as State;
    runtime().block_on(async {
        let config = fixture();
        let (alice, peer) = verification_pair(&config).await;
        let client = alice.client.as_ref().unwrap();
        md_bootstrap(client, "alice", config["alice_password"].as_str().unwrap()).await;
        md_bootstrap(&peer, "bob", config["bob_password"].as_str().unwrap()).await;
        client.create_dm(peer.user_id().unwrap()).await.unwrap();
        peer_sync(&peer).await;
        for room in peer.invited_rooms() {
            room.join().await.unwrap();
        }
        peer_sync(&peer).await;
        verification_sync(client).await;
        let other = login(&config, "alice", 25).await;
        let other_client = other.client.as_ref().unwrap();
        other_client.encryption().wait_for_e2ee_initialization_tasks().await;
        peer_sync(other_client).await;
        verification_sync(client).await;
        peer_sync(other_client).await;
        let mut tasks = Vec::new();
        let mut route = serve(client, 23, &mut tasks);
        let first_peer = other.request_device_verification(client.user_id().unwrap().as_str(), client.device_id().unwrap().as_str()).await.unwrap();
        let first = service_snapshot("first active", &mut route, |s| *s == State::Requested).await;
        assert_eq!(first.flow_id, first_peer.snapshot().await.unwrap().flow_id);
        let bob = AccountSession { account_id: AccountId::new(24), client: Some(peer.clone()), store: None };
        let second = bob.request_user_verification(client.user_id().unwrap().as_str()).await.unwrap();
        let second_id = second.snapshot().await.unwrap().flow_id;
        assert_ne!(first.flow_id, second_id);
        tokio::time::timeout(std::time::Duration::from_secs(12), async {
            loop {
                peer_sync(&peer).await;
                if second.snapshot().await.unwrap().state == State::Cancelled { break; }
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
        }).await.expect("second request must be explicitly cancelled by the service");
        assert_eq!(first_peer.snapshot().await.unwrap().state, State::Waiting);
        tasks.iter().for_each(|t| t.abort());
    });
}

/// One command to the fixture fault proxy (see the fault_proxy script); blocking commands
/// run off the runtime thread so the service and sync tasks keep going.
async fn proxy_control(config: &serde_json::Value, command: &str) -> String {
    let (port, command) = (config["proxy_control"].as_u64().unwrap() as u16, command.to_owned());
    tokio::task::spawn_blocking(move || {
        use std::io::{BufRead, Write};
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        writeln!(stream, "{command}").unwrap();
        let mut reply = String::new();
        std::io::BufReader::new(stream).read_line(&mut reply).unwrap();
        reply.trim().to_owned()
    })
    .await
    .unwrap()
}

/// The busy-rejection scenario with alice's client behind the fault proxy. With `fault`, after the
/// first request is `Requested` and before bob's second one, the proxy fails the verification
/// route (room send or sendToDevice, whichever alice's service uses first) with 503 until the
/// client gives up, then restores it. Only sanitized routes and counters are printed.
async fn busy_through_proxy(fault: bool, peer_cancels_meanwhile: bool) {
    use crate::verification::VerificationState as State;
    let config = fixture();
    let mut via = config.clone();
    via["url"] = config["proxy_url"].clone();
    let (alice, peer) = verification_pair_via(&config, &via).await;
    let client = alice.client.as_ref().unwrap();
    md_bootstrap(client, "alice", config["alice_password"].as_str().unwrap()).await;
    md_bootstrap(&peer, "bob", config["bob_password"].as_str().unwrap()).await;
    client.create_dm(peer.user_id().unwrap()).await.unwrap();
    peer_sync(&peer).await;
    for room in peer.invited_rooms() {
        room.join().await.unwrap();
    }
    peer_sync(&peer).await;
    verification_sync(client).await;
    let other = login(&config, "alice", 25).await;
    let other_client = other.client.as_ref().unwrap();
    other_client.encryption().wait_for_e2ee_initialization_tasks().await;
    peer_sync(other_client).await;
    verification_sync(client).await;
    peer_sync(other_client).await;
    let mut tasks = Vec::new();
    let mut route = serve(client, 23, &mut tasks);
    let first_peer = other.request_device_verification(client.user_id().unwrap().as_str(), client.device_id().unwrap().as_str()).await.unwrap();
    let first = service_snapshot("first active", &mut route, |s| *s == State::Requested).await;
    assert_eq!(first.flow_id, first_peer.snapshot().await.unwrap().flow_id);
    if fault {
        assert_eq!(proxy_control(&config, "arm").await, "ok armed", "harness: proxy not armed");
    }
    let bob = AccountSession { account_id: AccountId::new(24), client: Some(peer.clone()), store: None };
    let mut second = bob.request_user_verification(client.user_id().unwrap().as_str()).await.unwrap();
    assert_ne!(first.flow_id, second.snapshot().await.unwrap().flow_id);
    if fault {
        let hit = proxy_control(&config, "wait_hit 1").await;
        assert!(hit.starts_with("hit "), "harness: the service never reached the faulted route: {hit}");
        println!("TRACE first fault: {hit}");
        // The service re-sends the refusal: keep failing until it has retried, then restore the route.
        let retried = proxy_control(&config, "wait_hit 3").await;
        assert!(retried.starts_with("hit "), "harness: the service did not retry the refusal: {retried}");
        println!("TRACE retried: {retried}");
        if peer_cancels_meanwhile {
            // The peer closes its own pending request while the refusal is still unsent: nothing may reopen or break.
            second.perform(crate::verification::VerificationAction::Cancel).await.unwrap();
        }
        println!("TRACE {}", proxy_control(&config, "disarm").await);
    }
    let cancelled = tokio::time::timeout(std::time::Duration::from_secs(if fault { 25 } else { 12 }), async {
        loop {
            peer_sync(&peer).await;
            if second.snapshot().await.unwrap().state == State::Cancelled { break; }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
    }).await.is_ok();
    println!("TRACE proxy {}", proxy_control(&config, "stats").await);
    assert!(proxy_control(&config, "stats").await.contains("\"errors\": []"), "harness: proxy error");
    assert!(cancelled, "RED: after the route was restored the peer's second request never got an outcome");
    assert_eq!(first_peer.snapshot().await.unwrap().state, State::Waiting);
    // A new request after the closure is a new transaction and is refused on its own.
    let third = bob.request_user_verification(client.user_id().unwrap().as_str()).await.unwrap();
    assert_ne!(third.snapshot().await.unwrap().flow_id, second.snapshot().await.unwrap().flow_id);
    let third_closed = tokio::time::timeout(std::time::Duration::from_secs(12), async {
        loop {
            peer_sync(&peer).await;
            if third.snapshot().await.unwrap().state == State::Cancelled { break; }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
    }).await.is_ok();
    tasks.iter().for_each(|t| t.abort());
    assert!(third_closed, "a new request after the closure got no outcome");
    assert_eq!(first_peer.snapshot().await.unwrap().state, State::Waiting);
}

#[test]
#[ignore = "requires disposable Synapse and the fault proxy; needs the external test harness (not in this repo)"]
fn disposable_verification_busy_via_proxy_healthy_network() {
    runtime().block_on(busy_through_proxy(false, false));
}

#[test]
#[ignore = "requires disposable Synapse and the fault proxy; needs the external test harness (not in this repo)"]
fn disposable_verification_busy_via_proxy_targeted_fault() {
    runtime().block_on(busy_through_proxy(true, false));
}

#[test]
#[ignore = "requires disposable Synapse and the fault proxy; needs the external test harness (not in this repo)"]
fn disposable_verification_busy_via_proxy_targeted_fault_peer_cancels() {
    runtime().block_on(busy_through_proxy(true, true));
}

/// «Verifica utente» from alice to bob; bob's request arrives only through the service's event handler.
/// Returns both services at the comparison step (nothing confirmed yet).
async fn services_at_comparison(
    config: &serde_json::Value,
    receiver_first: bool,
) -> (
    Route,
    Route,
    crate::verification::VerificationSnapshot,
    crate::verification::VerificationSnapshot,
    Vec<tokio::task::JoinHandle<()>>,
) {
    use crate::verification::{VerificationAction as Action, VerificationCommand as Command, VerificationState as State};
    let (alice, peer) = verification_pair(config).await;
    md_bootstrap(alice.client.as_ref().unwrap(), "alice", config["alice_password"].as_str().unwrap()).await;
    md_bootstrap(&peer, "bob", config["bob_password"].as_str().unwrap()).await;
    let bob_id = peer.user_id().unwrap().to_string();
    // The SDK asks another user inside a DM: make sure it exists and bob has joined, as after a real chat.
    alice.client.as_ref().unwrap().create_dm(peer.user_id().unwrap()).await.unwrap();
    peer_sync(&peer).await;
    for room in peer.invited_rooms() {
        room.join().await.unwrap();
    }
    peer_sync(&peer).await;
    verification_sync(alice.client.as_ref().unwrap()).await;
    let mut tasks = Vec::new();
    let mut a = serve(alice.client.as_ref().unwrap(), 23, &mut tasks);
    let mut b = serve(&peer, 24, &mut tasks);
    // The services sync on their own; until alice has bob's fresh cross-signing keys the request errors: retry.
    let mut asked = None;
    for _ in 0..10 {
        a.0.send(Command::BeginUser { account_id: AccountId::new(23), user_id: bob_id.clone() }).await.unwrap_or_else(|_| panic!("command rejected"));
        asked = tokio::time::timeout(std::time::Duration::from_secs(6), service_snapshot("step 1 a", &mut a, |s| *s == State::Waiting)).await.ok();
        if asked.is_some() {
            break;
        }
    }
    let asked = asked.expect("alice's request to bob");
    assert!(!asked.device_verified);
    // Nobody accepts for bob: the handler only shows the request.
    let received = service_snapshot("step 2 b", &mut b, |s| *s == State::Requested).await;
    assert_eq!(received.flow_id, asked.flow_id);
    b.0.send(Command::Act { target: received.target(), action: Action::Accept }).await.unwrap_or_else(|_| panic!("command rejected"));
    // Both sides are QR-capable, so the emoji flow is the user's explicit choice.
    let ready = service_snapshot("step 2b a", &mut a, |s| *s == State::Ready).await;
    if receiver_first {
        // The receiver picks the emoji first: the requester must accept it with no action of its own.
        let ready_b = service_snapshot("step 2c b", &mut b, |s| *s == State::Ready).await;
        b.0.send(Command::Act { target: ready_b.target(), action: Action::StartSas }).await.unwrap_or_else(|_| panic!("command rejected"));
    } else {
        a.0.send(Command::Act { target: ready.target(), action: Action::StartSas }).await.unwrap_or_else(|_| panic!("command rejected"));
    }
    let left = service_snapshot("step 3 a", &mut a, |s| matches!(s, State::Compare { .. })).await;
    let right = service_snapshot("step 4 b", &mut b, |s| matches!(s, State::Compare { .. })).await;
    assert_eq!(left.state, right.state, "same decimals");
    assert_eq!(left.sas_emoji, right.sas_emoji, "same emoji");
    assert_eq!(left.sas_emoji.as_ref().map(Vec::len), Some(7));
    (a, b, left, right, tasks)
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_verification_user_request_received_by_handler_reaches_verified() {
    use crate::verification::{VerificationAction as Action, VerificationCommand as Command, VerificationState as State};
    let config = fixture();
    let tasks = runtime().block_on(async {
        let (mut a, mut b, left, right, tasks) = services_at_comparison(&config, false).await;
        a.0.send(Command::Act { target: left.target(), action: Action::Confirm }).await.unwrap_or_else(|_| panic!("command rejected"));
        b.0.send(Command::Act { target: right.target(), action: Action::Confirm }).await.unwrap_or_else(|_| panic!("command rejected"));
        let left = service_snapshot("step 5 a", &mut a, |s| *s == State::Verified).await;
        let right = service_snapshot("step 6 b", &mut b, |s| *s == State::Verified).await;
        assert!(left.device_verified && right.device_verified);
        assert!(!left.device_id.is_empty() && !right.device_id.is_empty() && left.device_id != right.device_id, "each side learned the other device from the SDK");
        tasks
    });
    tasks.iter().for_each(|t| t.abort());
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_verification_receiver_picks_emoji_first_reaches_verified() {
    use crate::verification::{VerificationAction as Action, VerificationCommand as Command, VerificationState as State};
    let config = fixture();
    let tasks = runtime().block_on(async {
        let (mut a, mut b, left, right, tasks) = services_at_comparison(&config, true).await;
        a.0.send(Command::Act { target: left.target(), action: Action::Confirm }).await.unwrap_or_else(|_| panic!("command rejected"));
        b.0.send(Command::Act { target: right.target(), action: Action::Confirm }).await.unwrap_or_else(|_| panic!("command rejected"));
        let left = service_snapshot("receiver-first a", &mut a, |s| *s == State::Verified).await;
        let right = service_snapshot("receiver-first b", &mut b, |s| *s == State::Verified).await;
        assert!(left.device_verified && right.device_verified);
        tasks
    });
    tasks.iter().for_each(|t| t.abort());
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_verification_user_request_mismatch_and_cancel_through_the_service() {
    use crate::verification::{VerificationAction as Action, VerificationCommand as Command, VerificationState as State};
    let config = fixture();
    let tasks = runtime().block_on(async {
        let (mut a, mut b, left, _right, tasks) = services_at_comparison(&config, false).await;
        a.0.send(Command::Act { target: left.target(), action: Action::Mismatch }).await.unwrap_or_else(|_| panic!("command rejected"));
        for route in [&mut a, &mut b] {
            let s = service_snapshot("mismatch", route, |s| *s == State::Mismatched).await;
            assert!(!s.device_verified);
            route.0.send(Command::Release { target: s.target() }).await.unwrap_or_else(|_| panic!("command rejected"));
        }
        // Closing a terminal flow frees the service for a new request.
        a.0.send(Command::BeginUser { account_id: AccountId::new(23), user_id: "@bob:matrix-desktop.test".into() }).await.unwrap_or_else(|_| panic!("command rejected"));
        let again = service_snapshot("step 7 a", &mut a, |s| *s == State::Waiting).await;
        a.0.send(Command::Act { target: again.target(), action: Action::Cancel }).await.unwrap_or_else(|_| panic!("command rejected"));
        let cancelled = service_snapshot("step 8 a", &mut a, |s| *s == State::Cancelled).await;
        assert!(!cancelled.device_verified);
        tasks
    });
    tasks.iter().for_each(|t| t.abort());
}

// QR flow between two real sessions: alice shows the code, bob scans it (the picture is rendered
// from the shown modules and read back by `read_qr`, as a phone camera shot would be).
/// A code needs the master keys of both people: bootstrap cross-signing on both, then let each learn the other's.
async fn signed_pair(config: &serde_json::Value) -> (AccountSession, matrix_sdk::Client) {
    let (alice, peer) = verification_pair(config).await;
    let client = alice.client.as_ref().unwrap();
    for c in [client, &peer] {
        c.encryption().bootstrap_cross_signing_if_needed(None).await.expect("bootstrap cross-signing");
    }
    for _ in 0..3 {
        verification_sync(client).await;
        peer_sync(&peer).await;
    }
    (alice, peer)
}

async fn qr_ready(config: &serde_json::Value) -> (AccountSession, matrix_sdk::Client, crate::verification::VerificationFlow, crate::verification::VerificationFlow) {
    use crate::verification::{VerificationAction as Action, VerificationState as State};
    let (alice, peer) = signed_pair(config).await;
    let bob = AccountSession { account_id: AccountId::new(24), client: Some(peer.clone()), store: None };
    let client = alice.client.as_ref().unwrap();
    let flow = alice.request_device_verification(peer.user_id().unwrap().as_str(), peer.device_id().unwrap().as_str()).await.unwrap();
    let id = flow.snapshot().await.unwrap().flow_id;
    peer_sync(&peer).await;
    let mut incoming = bob.receive_device_verification(client.user_id().unwrap().as_str(), &id).await.unwrap();
    incoming.perform(Action::Accept).await.unwrap();
    verification_sync(client).await;
    assert_eq!(flow.snapshot().await.unwrap().state, State::Ready);
    (alice, peer, flow, incoming)
}

fn qr_photo(m: &crate::verification::QrMatrix) -> Vec<u8> {
    let (scale, quiet) = (6, 4);
    let side = ((m.width + 2 * quiet) * scale) as u32;
    let picture = image::GrayImage::from_fn(side, side, |x, y| {
        let (c, r) = (x as usize / scale, y as usize / scale);
        let inside = (quiet..quiet + m.width).contains(&c) && (quiet..quiet + m.width).contains(&r);
        image::Luma([if inside && m.dark[(r - quiet) * m.width + c - quiet] { 0 } else { 255 }])
    });
    let mut png = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut png, image::ImageFormat::Png).unwrap();
    png.into_inner()
}

async fn qr_shown(alice: &AccountSession, flow: &mut crate::verification::VerificationFlow) -> Vec<u8> {
    use crate::verification::VerificationAction as Action;
    flow.perform(Action::ShowQr).await.unwrap();
    let matrix = flow.snapshot().await.unwrap().qr.expect("the code is shown after ShowQr");
    let _ = alice;
    crate::verification::read_qr(&qr_photo(&matrix)).expect("the shown code reads back from a picture")
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_verification_qr_scan_and_confirm_verifies_both_devices() {
    runtime().block_on(async {
        use crate::verification::{VerificationAction as Action, VerificationState as State};
        let config = fixture();
        let (alice, peer, mut flow, mut incoming) = qr_ready(&config).await;
        let client = alice.client.as_ref().unwrap();
        let code = qr_shown(&alice, &mut flow).await;
        incoming.scan_qr(&code).await.unwrap();
        verification_sync(client).await;
        peer_sync(&peer).await;
        assert_eq!(flow.snapshot().await.unwrap().state, State::QrScanned, "the shower is asked to confirm");
        assert!(!flow.snapshot().await.unwrap().device_verified, "no trust before the confirmation");
        flow.perform(Action::ConfirmQrScan).await.unwrap();
        for _ in 0..2 {
            peer_sync(&peer).await;
            verification_sync(client).await;
        }
        let (l, r) = (flow.snapshot().await.unwrap(), incoming.snapshot().await.unwrap());
        assert_eq!((l.state, r.state), (State::Verified, State::Verified));
        assert!(l.device_verified && r.device_verified);
        assert_eq!(l.device_id, peer.device_id().unwrap().as_str());
        assert!(l.qr.is_none() && r.qr.is_none(), "the code is gone once the flow ended");
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_verification_qr_cancel_after_scan_trusts_nobody() {
    runtime().block_on(async {
        use crate::verification::{VerificationAction as Action, VerificationState as State};
        let config = fixture();
        let (alice, peer, mut flow, mut incoming) = qr_ready(&config).await;
        let client = alice.client.as_ref().unwrap();
        let code = qr_shown(&alice, &mut flow).await;
        incoming.scan_qr(&code).await.unwrap();
        verification_sync(client).await;
        flow.perform(Action::Cancel).await.unwrap();
        peer_sync(&peer).await;
        for s in [flow.snapshot().await.unwrap(), incoming.snapshot().await.unwrap()] {
            assert_eq!(s.state, State::Cancelled);
            assert!(!s.device_verified);
        }
        // «Expired»: the flow is over, a late scan of the same code is refused and trusts nothing.
        assert_eq!(incoming.scan_qr(&code).await, Err(crate::verification::VerificationError::InvalidState));
        assert!(!incoming.snapshot().await.unwrap().device_verified);
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_verification_qr_invalid_code_keeps_the_emoji_fallback() {
    runtime().block_on(async {
        use crate::verification::{VerificationAction as Action, VerificationError as Error, VerificationState as State};
        let config = fixture();
        let (alice, peer, mut flow, mut incoming) = qr_ready(&config).await;
        let client = alice.client.as_ref().unwrap();
        // Not a verification code, and a well-formed code that belongs to nobody's flow.
        assert_eq!(incoming.scan_qr(b"https://example.org/not-a-code").await, Err(Error::InvalidQr));
        let other = matrix_sdk::encryption::verification::QrVerificationData::from(
            matrix_sdk_crypto::matrix_sdk_qrcode::VerificationData::new(
                "other-flow".to_owned(),
                matrix_sdk_crypto::vodozemac::Ed25519SecretKey::new().public_key(),
                matrix_sdk_crypto::vodozemac::Ed25519SecretKey::new().public_key(),
                matrix_sdk::ruma::serde::Base64::new(vec![9; 16]),
            ),
        );
        let wrong = incoming.scan_qr(&other.to_bytes().unwrap()).await;
        assert_eq!(wrong, Err(Error::InvalidQr), "a code for another flow is not accepted");
        assert!(!incoming.snapshot().await.unwrap().device_verified);
        // The flow is still usable: the emoji comparison completes.
        if incoming.snapshot().await.unwrap().state == State::Ready {
            flow.perform(Action::StartSas).await.unwrap();
            peer_sync(&peer).await;
            incoming.perform(Action::AcceptSas).await.unwrap();
            for _ in 0..2 { verification_sync(client).await; peer_sync(&peer).await; }
            let (l, r) = (flow.snapshot().await.unwrap(), incoming.snapshot().await.unwrap());
            assert!(matches!(l.state, State::Compare { .. }) && l.sas_emoji == r.sas_emoji, "same emoji after a bad scan");
            flow.perform(Action::Confirm).await.unwrap();
            peer_sync(&peer).await;
            incoming.perform(Action::Confirm).await.unwrap();
            for _ in 0..2 { verification_sync(client).await; peer_sync(&peer).await; }
            assert_eq!(flow.snapshot().await.unwrap().state, State::Verified);
            assert_eq!(incoming.snapshot().await.unwrap().state, State::Verified);
        } else {
            panic!("a rejected scan must not end the flow: {:?}", incoming.snapshot().await.unwrap().state);
        }
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_verification_peer_without_qr_gets_no_code_and_uses_emoji() {
    runtime().block_on(async {
        use crate::verification::{VerificationAction as Action, VerificationError as Error, VerificationState as State};
        use matrix_sdk::ruma::events::key::verification::VerificationMethod;
        let config = fixture();
        let (alice, peer) = signed_pair(&config).await;
        let client = alice.client.as_ref().unwrap();
        let mut flow = alice.request_device_verification(peer.user_id().unwrap().as_str(), peer.device_id().unwrap().as_str()).await.unwrap();
        let id = flow.snapshot().await.unwrap().flow_id;
        peer_sync(&peer).await;
        // The other device only knows SAS (an older client).
        let request = peer.encryption().get_verification_request(client.user_id().unwrap(), &id).await.unwrap();
        request.accept_with_methods(vec![VerificationMethod::SasV1]).await.unwrap();
        verification_sync(client).await;
        assert_eq!(flow.snapshot().await.unwrap().state, State::Ready);
        assert_eq!(flow.perform(Action::ShowQr).await, Err(Error::InvalidState), "no code is offered to a peer without QR");
        assert!(flow.snapshot().await.unwrap().qr.is_none());
        flow.perform(Action::StartSas).await.unwrap();
        peer_sync(&peer).await;
        let sas = peer.encryption().get_verification(client.user_id().unwrap(), &id).await.unwrap().sas().unwrap();
        sas.accept().await.unwrap();
        for _ in 0..2 { verification_sync(client).await; peer_sync(&peer).await; }
        assert!(matches!(flow.snapshot().await.unwrap().state, State::Compare { .. }));
        flow.perform(Action::Confirm).await.unwrap();
        peer_sync(&peer).await;
        sas.confirm().await.unwrap();
        for _ in 0..2 { verification_sync(client).await; peer_sync(&peer).await; }
        assert_eq!(flow.snapshot().await.unwrap().state, State::Verified);
        assert!(sas.is_done());
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_verification_qr_needs_cross_signing_and_emoji_still_works() {
    runtime().block_on(async {
        use crate::verification::{VerificationAction as Action, VerificationError as Error, VerificationState as State};
        let config = fixture();
        // Fresh accounts, no cross-signing: no code can be made, the flow itself stays alive.
        let (alice, peer) = verification_pair(&config).await;
        let client = alice.client.as_ref().unwrap();
        let mut flow = alice.request_device_verification(peer.user_id().unwrap().as_str(), peer.device_id().unwrap().as_str()).await.unwrap();
        let id = flow.snapshot().await.unwrap().flow_id;
        peer_sync(&peer).await;
        let bob = AccountSession { account_id: AccountId::new(24), client: Some(peer.clone()), store: None };
        let mut incoming = bob.receive_device_verification(client.user_id().unwrap().as_str(), &id).await.unwrap();
        incoming.perform(Action::Accept).await.unwrap();
        verification_sync(client).await;
        assert_eq!(flow.snapshot().await.unwrap().state, State::Ready);
        assert_eq!(flow.perform(Action::ShowQr).await, Err(Error::InvalidState));
        assert_eq!(flow.snapshot().await.unwrap().state, State::Ready, "the engine flow is not failed by the refusal");
        flow.perform(Action::StartSas).await.unwrap();
        peer_sync(&peer).await;
        incoming.perform(Action::AcceptSas).await.unwrap();
        for _ in 0..2 { verification_sync(client).await; peer_sync(&peer).await; }
        assert!(matches!(flow.snapshot().await.unwrap().state, State::Compare { .. }));
    });
}


/// Alice's session under test (account 23) plus a second alice device `PEER` with a known display name.
async fn named_peer_pair(config: &serde_json::Value, name: &str) -> (AccountSession, matrix_sdk::Client) {
    let session = login(config, "alice", 23).await;
    let client = session.client.as_ref().unwrap();
    client.encryption().wait_for_e2ee_initialization_tasks().await;
    let peer = matrix_sdk::Client::builder()
        .homeserver_url(config["url"].as_str().unwrap())
        .disable_well_known_lookup(true).respect_login_well_known(false)
        .http_client(http(config)).build().await.unwrap();
    peer.matrix_auth().login_username("@alice:matrix-desktop.test", config["alice_password"].as_str().unwrap())
        .device_id("PEER").initial_device_display_name(name).send().await.unwrap();
    peer.encryption().wait_for_e2ee_initialization_tasks().await;
    for _ in 0..2 {
        peer_sync(&peer).await;
        verification_sync(client).await;
    }
    (session, peer)
}

/// Re-reads the snapshot until `done` holds: the device list reaches the client through sync, not instantly.
async fn snapshot_until(
    flow: &crate::verification::VerificationFlow,
    client: &matrix_sdk::Client,
    done: impl Fn(&crate::verification::VerificationSnapshot) -> bool,
) -> crate::verification::VerificationSnapshot {
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            let s = flow.snapshot().await.unwrap();
            if done(&s) {
                return s;
            }
            verification_sync(client).await;
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("snapshot never reached the expected target"))
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_verification_target_shows_the_known_device_name() {
    use crate::verification::{DevicePlatform, TargetDevice, VerificationState as State, VerificationTargetInfo as Target};
    runtime().block_on(async {
        let (session, _peer) = named_peer_pair(&fixture(), "Pixel 8 (Android)").await;
        let flow = session.request_device_verification("@alice:matrix-desktop.test", "PEER").await.unwrap();
        let s = flow.snapshot().await.unwrap();
        assert_eq!(s.state, State::Waiting);
        assert_eq!(s.device_id, "PEER");
        assert_eq!(s.target, Target::Device(TargetDevice { label: "Pixel 8 (Android)".into(), platform: DevicePlatform::Android }));
        assert!(!s.device_verified, "asking must not trust the device");
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_verification_target_falls_back_to_the_id_when_the_name_is_removed() {
    use crate::verification::{DevicePlatform, TargetDevice, VerificationTargetInfo as Target};
    runtime().block_on(async {
        let (session, peer) = named_peer_pair(&fixture(), "Gnobbi (iPhone)").await;
        let client = session.client.as_ref().unwrap();
        let flow = session.request_device_verification("@alice:matrix-desktop.test", "PEER").await.unwrap();
        assert!(matches!(flow.snapshot().await.unwrap().target, Target::Device(d) if d.label == "Gnobbi (iPhone)"));
        peer.rename_device("PEER".into(), "").await.unwrap();
        let s = snapshot_until(&flow, client, |s| !matches!(&s.target, Target::Device(d) if d.label == "Gnobbi (iPhone)")).await;
        assert_eq!(s.target, Target::Device(TargetDevice { label: "PEER".into(), platform: DevicePlatform::Unknown }));
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_verification_target_gone_when_the_device_is_deleted() {
    use crate::verification::{DevicePassword, VerificationState as State, VerificationTargetInfo as Target};
    runtime().block_on(async {
        let config = fixture();
        let (session, _peer) = named_peer_pair(&config, "Old laptop").await;
        let client = session.client.as_ref().unwrap();
        let flow = session.request_device_verification("@alice:matrix-desktop.test", "PEER").await.unwrap();
        assert!(matches!(flow.snapshot().await.unwrap().target, Target::Device(_)));
        session.delete_device("PEER", DevicePassword::new(config["alice_password"].as_str().unwrap().into())).await.unwrap();
        let s = snapshot_until(&flow, client, |s| s.state == State::TargetGone).await;
        assert_eq!(s.target, Target::Gone);
        assert!(!s.device_verified);
    });
}

/// A key command made for the account the page showed must not run on another account's client:
/// no key is made, shown or exported, whatever the routing did.
#[test]
fn key_commands_of_another_mxid_are_refused_before_any_work() {
    use crate::{recovery::RecoveryError, verification::{VerificationCommand as C, VerificationEvent as E}};
    runtime().block_on(async {
        // No login: the client belongs to no account, so any shown mxid is "another one" and no request is made.
        let client = matrix_sdk::Client::builder().homeserver_url("http://127.0.0.1:9").build().await.unwrap();
        let mut tasks = Vec::new();
        let (mut tx, mut rx) = serve(&client, 1, &mut tasks);
        let secret = |s: &str| crate::signin::Secret::new(s.to_owned()).unwrap();
        let (a, user_id) = (AccountId::new(1), "@alice:x".to_owned());
        tx.send(C::ResetRecoveryKey { account_id: a, user_id: user_id.clone(), phrase: None }).await.ok().unwrap();
        tx.send(C::ExportRoomKeys { account_id: a, user_id: user_id.clone(), dest: "/nonexistent/k".into(), passphrase: secret("long enough pass"), phrase: None }).await.ok().unwrap();
        tx.send(C::RecoverKeys { account_id: a, user_id, key: secret("EsTu key") }).await.ok().unwrap();
        let mut seen = 0;
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while seen < 3 {
                match rx.recv().await.expect("service alive") {
                    E::RecoveryKeyReset { result, .. } => { assert!(matches!(result, Err(RecoveryError::Failed))); seen += 1 }
                    E::KeysExported { result, .. } => { assert!(result.is_err()); seen += 1 }
                    E::KeysRecovery { state, .. } => { assert!(matches!(state, crate::signin::RecoveryState::Failed(_))); seen += 1 }
                    _ => {}
                }
            }
        }).await.expect("three refusals");
        for t in tasks { t.abort(); }
    });
}
