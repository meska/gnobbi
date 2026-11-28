//! «Report» of a message and of a room through the real room worker, checked on a disposable Synapse with the
//! Admin API (`GET /_synapse/admin/v1/event_reports`). Accounts: alice (author), bob (reporter), admin.
//! The last step stops the disposable server: keep it last.
#![cfg(all(feature = "sdk", unix))]
#![recursion_limit = "256"]
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::{
    Receiver, Sender,
    operations::{OperationCommand, OperationError, OperationResult, report_error_line},
    room_sync::RoomListWorker,
    sdk::{
        Client,
        reqwest::{Certificate, Client as Http},
        ruma::{
            api::client::room::create_room::v3::{Request as CreateRoomRequest, RoomPreset},
            assign, events::room::message::RoomMessageEventContent, OwnedUserId, RoomId as SdkRoomId,
        },
        sliding_sync::VersionBuilder,
    },
    signin::{Secret, SignInProfile},
};
use std::{os::unix::fs::DirBuilderExt, path::PathBuf, time::{Duration, Instant}};

const SERVER: &str = "matrix-desktop.test";

fn config() -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(std::env::var("FIXTURE_AUTH_CONFIG").expect("FIXTURE_AUTH_CONFIG required")).unwrap()).unwrap()
}

async fn plain(config: &serde_json::Value, who: &str) -> Client {
    let ca = std::fs::read(config["ca"].as_str().unwrap()).unwrap();
    let client = Client::builder()
        .homeserver_url(config["url"].as_str().unwrap())
        .add_root_certificates(vec![Certificate::from_pem(&ca).unwrap()])
        .sliding_sync_version_builder(VersionBuilder::DiscoverUnstable)
        .build()
        .await
        .unwrap();
    client.matrix_auth().login_username(format!("@{who}:{SERVER}"), config[format!("{who}_password")].as_str().unwrap()).send().await.unwrap();
    client
}

struct Peer {
    _worker: RoomListWorker,
    ops: Sender<OperationCommand>,
    results: Receiver<OperationResult>,
}

/// The engine worker of `who`, logged in like the app does.
fn peer(config: &serde_json::Value, who: &str) -> Peer {
    let root = PathBuf::from(std::env::var("FIXTURE_RUN_ROOT").unwrap()).join(format!("profile-{who}"));
    std::fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    let (url, user, password) = (config["url"].as_str().unwrap().to_owned(), format!("@{who}:{SERVER}"), config[format!("{who}_password")].as_str().unwrap().to_owned());
    let ca = std::fs::read(config["ca"].as_str().unwrap()).unwrap();
    let (mut worker, mut events) = RoomListWorker::spawn(move || async move {
        let mut profile = SignInProfile::open(root).unwrap();
        profile
            .password_login(url, user, Secret::new(password).unwrap(), Secret::new("gnobbi-test-phrase-0123456789".into()).unwrap(), Some(ca))
            .await
            .map_err(|_| matrix_engine::auth::AuthError::Storage)
    })
    .unwrap();
    let (ops, results) = worker.take_operation_route().unwrap();
    tokio::spawn(async move { while events.recv().await.is_some() {} }); // the room-list route is bounded: keep draining it
    Peer { _worker: worker, ops, results }
}

impl Peer {
    async fn ask(&mut self, command: OperationCommand) -> Result<bool, OperationError> {
        self.ops.send(command).await.ok().expect("operation route closed");
        let start = Instant::now();
        loop {
            let left = Duration::from_secs(40).saturating_sub(start.elapsed());
            match tokio::time::timeout(left, self.results.recv()).await.expect("no answer in 40 s").expect("results closed") {
                OperationResult::Reported { result } => return result,
                _ => {}
            }
        }
    }

    /// The worker's room list may not hold the room yet (nothing is sent then): retry only on `Unavailable`.
    async fn report(&mut self, scope: &RoomScope, event: &str, reason: &str, ignore: Option<&str>) -> Result<bool, OperationError> {
        self.report_from(scope, event, reason, ignore, false).await
    }

    async fn report_from(&mut self, scope: &RoomScope, event: &str, reason: &str, ignore: Option<&str>, warm_up: bool) -> Result<bool, OperationError> {
        let start = Instant::now();
        loop {
            let r = self.ask(OperationCommand::Report { scope: scope.clone(), event: event.into(), reason: reason.into(), ignore_sender: ignore.map(Into::into) }).await;
            if !warm_up || r != Err(OperationError::Unavailable) || start.elapsed() > Duration::from_secs(90) {
                return r;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
}

struct Server {
    http: Http,
    url: String,
}

impl Server {
    /// The raw `report` answer of the server (status and body), to see what the client had to classify.
    async fn raw_report(&self, token: &str, room: &str, event: &str, reason: &str) -> String {
        let path = format!("{}/_matrix/client/v3/rooms/{}/report/{}", self.url, room.replace('!', "%21"), event.replace('$', "%24"));
        let r = self.http.post(path).bearer_auth(token).body(serde_json::json!({ "reason": reason }).to_string()).header("content-type", "application/json").send().await.expect("server unreachable");
        let status = r.status().as_u16();
        format!("{status} {}", r.text().await.unwrap().chars().take(200).collect::<String>())
    }

    async fn get(&self, path: &str, token: &str) -> (u16, String) {
        let r = self.http.get(format!("{}{path}", self.url)).bearer_auth(token).send().await.expect("server unreachable");
        (r.status().as_u16(), r.text().await.unwrap())
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
}

#[test]
#[ignore = "requires the timeline_probe script with FIXTURE_ADMIN=1"]
fn reports_reach_the_server_admin() {
    let config = config();
    runtime().block_on(async {
        let (alice, bob, admin) = (plain(&config, "alice").await, plain(&config, "bob").await, plain(&config, "admin").await);
        let ca = Certificate::from_pem(&std::fs::read(config["ca"].as_str().unwrap()).unwrap()).unwrap();
        let server = Server { http: Http::builder().add_root_certificate(ca).build().unwrap(), url: config["url"].as_str().unwrap().trim_end_matches('/').to_owned() };
        let (admin_token, bob_token) = (admin.access_token().unwrap(), bob.access_token().unwrap());

        // A private room: alice writes, bob reads.
        let bob_id: OwnedUserId = format!("@bob:{SERVER}").try_into().unwrap();
        let room = alice.create_room(assign!(CreateRoomRequest::new(), { invite: vec![bob_id], preset: Some(RoomPreset::PrivateChat) })).await.unwrap();
        let id = room.room_id().to_owned();
        while bob.get_room(&id).is_none() {
            bob.sync_once(Default::default()).await.ok();
        }
        bob.join_room_by_id(<&SdkRoomId>::from(id.as_ref())).await.unwrap();
        let mut events = vec![];
        for n in 1..=4 {
            events.push(room.send(RoomMessageEventContent::text_plain(format!("messaggio {n}"))).await.unwrap().response.event_id.to_string());
        }
        let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(id.as_str()) };
        let mut b = peer(&config, "bob");
        let alice_mxid = format!("@alice:{SERVER}");

        // S1: with a reason (also warms the worker up).
        assert_eq!(b.report_from(&scope, &events[0], "spam di prova", None, true).await, Ok(true));
        // S2: no reason (blank counts as none).
        assert_eq!(b.report(&scope, &events[1], "   ", None).await, Ok(true));
        // S4: the room, reason required (an empty one never leaves the client).
        assert_eq!(b.ask(OperationCommand::ReportRoom { scope: scope.clone(), reason: "stanza di prova".into() }).await, Ok(true));
        assert_eq!(b.ask(OperationCommand::ReportRoom { scope: scope.clone(), reason: "  ".into() }).await, Err(OperationError::InvalidInput));
        // S5: very long reasons: 10 000 characters, then 100 000 (over the server request limit): an answer either way, no crash.
        let long = b.report(&scope, &events[3], &"x".repeat(10_000), None).await;
        println!("[motivo 10000 caratteri] {long:?}");
        let huge = b.report(&scope, &events[3], &"y".repeat(100_000), None).await;
        println!("[motivo 100000 caratteri] {huge:?} -> «{}»", huge.map_err(report_error_line).err().unwrap_or_default());
        for (n, reason) in [(10_000, "x".repeat(10_000)), (1_000, "x".repeat(1_000)), (100_000, "y".repeat(100_000)), (0, "corto".into())] {
            println!("[server grezzo, evento 4, motivo {} caratteri] {}", if n == 0 { 5 } else { n }, server.raw_report(&bob_token, id.as_str(), &events[3], &reason).await);
        }
        // S3: reason and «ignore this user too».
        assert_eq!(b.report(&scope, &events[2], "molesto", Some(&alice_mxid)).await, Ok(true));
        let (status, ignored) = server.get(&format!("/_matrix/client/v3/user/%40bob%3A{SERVER}/account_data/m.ignored_user_list"), &bob_token).await;
        println!("[ignorati di bob] {status} {ignored}");
        assert!(status == 200 && ignored.contains(&alice_mxid), "alice not ignored: {status} {ignored}");
        // After «ignore» the server hides alice's events from bob: a new report of one is a 404, not a missing endpoint.
        let hidden = b.report(&scope, &events[3], "dopo ignora", None).await;
        assert_eq!(hidden, Err(OperationError::NotFound));
        println!("[report dopo aver ignorato l'autore] {hidden:?} -> «{}»", hidden.map_err(report_error_line).err().unwrap_or_default());
        // S6: an event the server does not know, and a room the client does not know.
        let unknown = b.report(&scope, "$inesistente:matrix-desktop.test", "x", None).await;
        assert_eq!(unknown, Err(OperationError::NotFound));
        println!("[evento inesistente] {unknown:?} -> «{}»", unknown.map_err(report_error_line).err().unwrap_or_default());
        let other = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!nonc:matrix-desktop.test") };
        let nowhere = b.ask(OperationCommand::Report { scope: other, event: events[0].clone(), reason: String::new(), ignore_sender: None }).await;
        println!("[stanza sconosciuta] {nowhere:?} -> «{}»", nowhere.map_err(report_error_line).err().unwrap_or_default());
        assert_eq!(nowhere, Err(OperationError::Unavailable));

        // The Admin API sees what went out.
        let (status, body) = server.get("/_synapse/admin/v1/event_reports?dir=f&limit=100", &admin_token).await;
        println!("[admin API event_reports] {status}\n{body}");
        assert_eq!(status, 200);
        let list: serde_json::Value = serde_json::from_str(&body).unwrap();
        let find = |event: &str| list["event_reports"].as_array().unwrap().iter().filter(|r| r["event_id"] == event).cloned().collect::<Vec<_>>();
        for (n, reason) in [(0, Some("spam di prova")), (1, None), (2, Some("molesto"))] {
            let found = find(&events[n]);
            assert_eq!(found.len(), 1, "report of message {}: {found:?}", n + 1);
            assert_eq!(found[0]["room_id"], id.as_str());
            assert_eq!(found[0]["user_id"], format!("@bob:{SERVER}"));
            assert_eq!(found[0]["sender"], alice_mxid);
            match reason {
                Some(r) => assert_eq!(found[0]["reason"], r),
                None => assert!(found[0]["reason"].as_str().is_none_or(str::is_empty), "{:?}", found[0]["reason"]),
            }
        }
        if long.is_ok() {
            assert_eq!(find(&events[3])[0]["reason"].as_str().map(str::len), Some(10_000));
        }
        // Room report: stored by the server as a report of the room (look at the printed JSON for where).
        let (status, rooms) = server.get("/_synapse/admin/v1/room_reports?limit=100", &admin_token).await;
        println!("[admin API room_reports] {status}\n{rooms}");
        // Where the room report went: the server database, read with python3's sqlite3 (Synapse 1.163 has no Admin API that lists room reports).
        let db = std::fs::read_dir(std::env::var("FIXTURE_RUN_ROOT").unwrap()).unwrap().map(|e| e.unwrap().path().join("homeserver.db")).find(|p| p.exists()).unwrap();
        let q = std::process::Command::new("python3").arg("-c").arg("import sqlite3,sys;c=sqlite3.connect(sys.argv[1]);print([r[0] for r in c.execute(\"select name from sqlite_master where name like '%report%'\")]);print(c.execute('select * from room_reports').fetchall())").arg(&db).output();
        println!("[db room_reports] {:?}", q.map(|o| String::from_utf8_lossy(&o.stdout).into_owned() + &*String::from_utf8_lossy(&o.stderr)));

        // S7: no network (server killed): a clear error line, no panic, within the 5 s wait plus a margin.
        let pid = std::fs::read_dir("/proc").unwrap().filter_map(|e| e.ok()).find(|e| std::fs::read(e.path().join("cmdline")).is_ok_and(|c| String::from_utf8_lossy(&c).contains("synapse.app.homeserver"))).expect("no synapse process").file_name().into_string().unwrap();
        assert!(std::process::Command::new("kill").arg("-KILL").arg(pid.trim()).status().unwrap().success());
        tokio::time::sleep(Duration::from_secs(1)).await;
        let at = Instant::now();
        let down = b.ask(OperationCommand::Report { scope: scope.clone(), event: events[0].clone(), reason: "x".into(), ignore_sender: None }).await;
        println!("[rete assente] {down:?} in {:.1} s -> «{}»", at.elapsed().as_secs_f32(), down.map_err(report_error_line).err().unwrap_or_default());
        assert_eq!(down, Err(OperationError::Transport));
        assert!(at.elapsed() < Duration::from_secs(10));
        let down_room = b.ask(OperationCommand::ReportRoom { scope, reason: "x".into() }).await;
        assert_eq!(down_room, Err(OperationError::Transport));
    });
}
