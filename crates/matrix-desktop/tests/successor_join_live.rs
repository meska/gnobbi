//! «Vai alla nuova stanza» (Session::open_chain_room) against disposable homeservers federated over loopback
//! (tools/fed_successor_join_probe.py, FED_SUCC_CONFIG). Real sliding sync -> real Sidebar -> real `room_chain::join_via`
//! -> real `join_tracked`, as the user (a synthetic account of server A) who is not inside the new room.
//! Each case runs twice on twin rooms: `before` = empty via (the app before the fix), `after` = via of the Sidebar's chain.
//! `after-nosender` / `after-dirty` change the tombstone sender's servers the Sidebar knows (none / duplicates and junk).
//! Prints `CHECK <case> <mode>: <final phase> via=<via> after <s>`; asserts the expected phase of every case with one.
#![recursion_limit = "512"]
use matrix_desktop::{Sidebar, room_chain};
use matrix_domain::AccountId;
use matrix_engine::{
    RoomListDiff, RoomListEvent, bounded,
    join::{JoinPhase, join_tracked},
    operations::OperationError,
    room_sync::RoomSync,
    sdk::{Client, reqwest::Certificate, sliding_sync::VersionBuilder},
    sliding,
};
use std::{num::NonZeroUsize, time::{Duration, Instant}};

fn phase_name(p: &JoinPhase) -> String {
    match p {
        JoinPhase::Joined(_) => "joined".into(),
        JoinPhase::Refused(OperationError::Unavailable) => "unavailable".into(),
        JoinPhase::Refused(OperationError::Forbidden) => "forbidden".into(),
        JoinPhase::Refused(OperationError::Transport) => "transport".into(),
        JoinPhase::Refused(e) => format!("refused:{e:?}"),
        JoinPhase::Unconfirmed => "unconfirmed".into(),
        other => format!("{other:?}"),
    }
}

#[test]
#[ignore = "requires tools/fed_successor_join_probe.py"]
fn the_new_room_of_a_replaced_room_opens_on_real_servers() {
    let c: serde_json::Value = serde_json::from_slice(&std::fs::read(std::env::var("FED_SUCC_CONFIG").unwrap()).unwrap()).unwrap();
    let s = |k: &str| c[k].as_str().unwrap().to_owned();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let mut failures: Vec<String> = Vec::new();
    rt.block_on(async {
        let client = Client::builder()
            .homeserver_url(s("url"))
            .add_root_certificates(vec![Certificate::from_pem(&std::fs::read(s("ca")).unwrap()).unwrap()])
            .sliding_sync_version_builder(VersionBuilder::None)
            .build().await.unwrap();
        client.matrix_auth().login_username(s("user"), c["password"].as_str().unwrap()).send().await.unwrap();
        let account = AccountId::new(1);
        let cases = c["cases"].as_array().unwrap().clone();
        let olds: Vec<String> = cases.iter().map(|k| k["old"].as_str().unwrap().to_owned()).collect();

        let (mut tx, mut rx) = bounded(NonZeroUsize::new(256).unwrap());
        let mut sync = RoomSync::from_client(account, client.clone());
        let run = sliding::run(&mut sync, &mut tx, || {});
        tokio::pin!(run);
        let mut sidebar = Sidebar::connected(account);
        let ready = |sb: &Sidebar| olds.iter().all(|o| sb.rooms().iter().any(|r| r.scope.room_id.as_str() == o && r.info.tombstoned && r.info.successor.is_some()));
        let waiting = async {
            while let Some(ev) = rx.recv().await {
                if let RoomListEvent::Diff(d) = ev {
                    let _: &RoomListDiff = &d;
                    sidebar.apply_diff(d);
                    if ready(&sidebar) {
                        return;
                    }
                }
            }
        };
        tokio::select! {
            _ = &mut run => panic!("engine stopped"),
            r = tokio::time::timeout(Duration::from_secs(90), waiting) => r.expect("old rooms never arrived tombstoned in the Sidebar"),
        }
        for o in &olds {
            let r = sidebar.rooms().iter().find(|r| r.scope.room_id.as_str() == o).unwrap();
            println!("INFO old={o} successor={:?} successor_via={:?}", r.info.successor, r.info.successor_via);
        }

        for case in &cases {
            let (label, mode, new) = (case["label"].as_str().unwrap(), case["mode"].as_str().unwrap(), case["new"].as_str().unwrap());
            let old = case["old"].as_str().unwrap();
            let mut infos: Vec<(String, matrix_engine::RoomInfo)> = sidebar.rooms().iter().map(|r| (r.scope.room_id.as_str().to_owned(), r.info.clone())).collect();
            for (id, info) in infos.iter_mut().filter(|(id, _)| id == old) {
                let _ = id;
                match mode {
                    "after-nosender" => info.successor_via.clear(),
                    "after-dirty" => {
                        let b = info.successor_via.first().cloned().unwrap_or_default();
                        info.successor_via = vec![String::new(), b.clone(), b, "bad server".into(), String::new()];
                    }
                    _ => {}
                }
            }
            let known: room_chain::Known = infos.iter().map(|(id, i)| (id.as_str(), i)).collect();
            let via = if mode == "before" { Vec::new() } else { room_chain::join_via(&known, new) };
            let t0 = Instant::now();
            let phase = tokio::select! {
                _ = &mut run => panic!("engine stopped"),
                p = tokio::time::timeout(Duration::from_secs(200), join_tracked(&client, account, new, &via, false, |_| {})) => p.unwrap_or(JoinPhase::Unconfirmed),
            };
            let got = phase_name(&phase);
            println!("CHECK {label} {mode}: {got} via={via:?} after {:.1}s new={new}", t0.elapsed().as_secs_f32());
            let want = case[format!("expect")].as_str().unwrap_or("report");
            if want != "report" && !want.split('|').any(|w| w == got) {
                failures.push(format!("{label} {mode}: expected {want}, got {got}"));
            }
            if case["again"].as_bool() == Some(true) && got == "joined" {
                let t = Instant::now();
                let again = phase_name(&join_tracked(&client, account, new, &via, false, |_| {}).await);
                println!("CHECK {label} {mode} (already joined, second click): {again} after {:.1}s", t.elapsed().as_secs_f32());
                if again != "joined" {
                    failures.push(format!("{label}: second join of a joined room gave {again}"));
                }
            }
        }
    });
    assert!(failures.is_empty(), "{} failed checks:\n{}", failures.len(), failures.join("\n"));
}
