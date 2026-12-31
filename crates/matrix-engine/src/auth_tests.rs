//! Real-server tests run only inside the disposable network namespace.
include!("receipt_tests.rs");
include!("old_room_order_tests.rs");
include!("live_activity_tests.rs");
include!("utd_late_key_tests.rs");
include!("thread_tests.rs");
include!("thread_room_badge_tests.rs");
include!("thread_room_missed_tests.rs");
include!("thread_list_edge_tests.rs");
include!("thread_reply_count_tests.rs");
include!("thread_load_tests.rs");
include!("thread_panel_tests.rs");
include!("date_jump_live_tests.rs");
include!("room_switch_tests.rs");

use crate::auth::{AccountSession, AuthError};
use crate::discovery::HomeserverUrl;
use crate::persistence::AccountStore;
use matrix_domain::AccountId;

include!("lifecycle_tests.rs");
include!("encryption_tests.rs");
include!("verification_tests.rs");
include!("device_delete_tests.rs");
include!("email_capabilities_tests.rs");
include!("email_account_tests.rs");
include!("password_reset_tests.rs");
include!("member_detail_tests.rs");
include!("member_writes_tests.rs");
include!("member_roles_tests.rs");
include!("profile_edit_tests.rs");
include!("member_names_tests.rs");
include!("join_live_tests.rs");
include!("recovery_tests.rs");
include!("identity_reset_tests.rs");
include!("media_tests.rs");
include!("media_cache_tests.rs");
include!("svg_live_tests.rs");
include!("avatar_account_tests.rs");
include!("room_tags_tests.rs");
include!("sticker_tests.rs");
include!("space_order_tests.rs");
include!("account_tests.rs");
include!("signin_tests.rs");
include!("history_edits_tests.rs");
include!("reaction_retry_tests.rs");
include!("redaction_retry_tests.rs");
include!("send_queue_tests.rs");
include!("sliding_cache_tests.rs");
include!("forward_live_tests.rs");
include!("location_interop_tests.rs");
include!("live_location_interop_tests.rs");
include!("redacted_location_preview_tests.rs");

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn fixture() -> serde_json::Value {
    let path = std::env::var("FIXTURE_AUTH_CONFIG").expect("isolated fixture required");
    serde_json::from_slice(&std::fs::read(path).expect("fixture readable")).expect("fixture valid")
}

fn http(config: &serde_json::Value) -> reqwest::Client {
    let pem = std::fs::read(config["ca"].as_str().unwrap()).unwrap();
    super::secure_http_builder()
        .no_proxy()
        .add_root_certificate(reqwest::Certificate::from_pem(&pem).unwrap())
        .build()
        .unwrap()
}

async fn login(config: &serde_json::Value, name: &str, account: u64) -> AccountSession {
    // A fresh Synapse on a loaded host can miss the client's timeout once (password hashing): the fixture's login is retried
    // twice, a real rejection still fails after the third try.
    let mut attempt = 0;
    loop {
        let session = AccountSession::password_login_with_http(
            AccountId::new(account),
            HomeserverUrl::parse(config["url"].as_str().unwrap()).unwrap(),
            &format!("@{name}:matrix-desktop.test"),
            config[format!("{name}_password")].as_str().unwrap(),
            http(config),
        )
        .await;
        match session {
            Err(_) if attempt < 2 => {
                attempt += 1;
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
            session => return session.expect("fixture login accepted"),
        }
    }
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_lifecycle_shutdown_drains_accepted_send_before_join() {
    use crate::{RoomListEvent, RoomSyncStatus, room_sync::RoomListWorker, sending::SendRequest};
    use matrix_domain::{RoomId, RoomScope, TransactionId};
    let config = fixture();
    let room = runtime().block_on(async {
        room_request(
            &config,
            "alice",
            reqwest::Method::POST,
            "createRoom",
            serde_json::json!({"name":"drain","visibility":"private"}),
        )
        .await["room_id"]
            .as_str()
            .unwrap()
            .to_owned()
    });
    let login_config = config.clone();
    let (mut worker, mut rooms) =
        RoomListWorker::spawn(move || async move { Ok(login(&login_config, "alice", 22).await) })
            .unwrap();
    let (mut sends, _results) = worker.take_send_route().unwrap();
    runtime().block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while !matches!(
                rooms.recv().await,
                Some(RoomListEvent::Status(RoomSyncStatus::Ready))
            ) {}
        })
        .await
        .unwrap();
        assert!(
            sends
                .send(SendRequest {
                    sticker: None,
                    scope: RoomScope {
                        account_id: AccountId::new(22),
                        room_id: RoomId::new(&room)
                    },
                    transaction_id: TransactionId::new("p022-drain"),
                    body: "Shutdown città".into(),
                    attachment: None, poll: None, 
                    mentions: Vec::new()
                })
                .await
                .is_ok()
        );
    });
    // Producer/result receiver deliberately remain alive: shutdown must close intake
    // and drain accepted writes rather than wait for the UI to release its routes.
    worker.shutdown().unwrap();
    runtime().block_on(async {
        let messages = room_request(
            &config,
            "alice",
            reqwest::Method::GET,
            &format!("rooms/{room}/messages?dir=b&limit=100"),
            serde_json::json!({}),
        )
        .await;
        assert_eq!(
            messages["chunk"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["content"]["body"] == "Shutdown città")
                .count(),
            1,
            "accepted send must reach server before join returns"
        );
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_operation_reply_preserves_relation_and_transaction() {
    use crate::{
        operations::{Operation, OperationRequest},
        room_sync::RoomSync,
    };
    use matrix_domain::{EventId, RoomId, RoomScope, TransactionId};
    let config = fixture();
    runtime().block_on(async {
        let created = room_request(
            &config,
            "alice",
            reqwest::Method::POST,
            "createRoom",
            serde_json::json!({"name":"relations","visibility":"private"}),
        )
        .await;
        let room = created["room_id"].as_str().unwrap();
        let target = room_request(
            &config,
            "alice",
            reqwest::Method::PUT,
            &format!("rooms/{room}/send/m.room.message/target"),
            serde_json::json!({"msgtype":"m.text","body":"Original città"}),
        )
        .await;
        let mut sync = RoomSync::new(login(&config, "alice", 21).await);
        sync.sliding_round().await.unwrap();
        let request = OperationRequest {
            scope: RoomScope {
                account_id: AccountId::new(21),
                room_id: RoomId::new(room),
            },
            transaction_id: TransactionId::new("p021-reply"),
            target: EventId::new(target["event_id"].as_str().unwrap()),
            operation: Operation::Reply {
                body: "Risposta città\nseconda riga".into(),
            },
        };
        let first = sync.operate(&request).await.expect("reply accepted");
        let retry = sync.operate(&request).await.expect("reply retry accepted");
        assert!(
            first == retry,
            "same transaction yields same reply identity"
        );
        let event = room_request(
            &config,
            "alice",
            reqwest::Method::GET,
            &format!("rooms/{room}/event/{}", first.as_str()),
            serde_json::json!({}),
        )
        .await;
        assert!(event["content"]["body"] == "Risposta città\nseconda riga");
        assert!(
            event["content"]["m.relates_to"]["m.in_reply_to"]["event_id"]
                == request.target.as_str()
        );
    });
}

#[test]
#[ignore = "requires isolated homeserver; needs the external test harness (not in this repo)"]
fn disposable_history_applies_replacement_with_changed_message_type() {
    let config = fixture();
    runtime().block_on(async {
        let created = room_request(
            &config,
            "alice",
            reqwest::Method::POST,
            "createRoom",
            serde_json::json!({"name":"type","visibility":"private"}),
        )
        .await;
        let room = created["room_id"].as_str().unwrap();
        let original = room_request(
            &config,
            "alice",
            reqwest::Method::PUT,
            &format!("rooms/{room}/send/m.room.message/original"),
            serde_json::json!({"msgtype":"m.text","body":"Originale città 🦀"}),
        )
        .await;
        room_request(
            &config,
            "alice",
            reqwest::Method::PUT,
            &format!("rooms/{room}/send/m.room.message/changed-type"),
            serde_json::json!({"msgtype":"m.notice","body":"* Modificato",
                "m.new_content":{"msgtype":"m.notice","body":"Modificato"},
                "m.relates_to":{"rel_type":"m.replace","event_id":original["event_id"]}}),
        )
        .await;
        let mut sync = crate::room_sync::RoomSync::new(login(&config, "alice", 51).await);
        sync.sliding_round().await.unwrap();
        let mut views = crate::ViewRequests::new();
        let page = sync
            .history_page(
                views
                    .start(matrix_domain::RoomScope {
                        account_id: AccountId::new(51),
                        room_id: matrix_domain::RoomId::new(room),
                    })
                    .unwrap(),
                None,
            )
            .await
            .unwrap();
        // The spec lets a replacement change `msgtype` (only the event type must match): same message, new text.
        let messages: Vec<_> = page.events.iter().filter(|e| !e.status).collect();
        assert_eq!(messages.len(), 1);
        assert!(messages[0].event_id.as_str() == original["event_id"].as_str().unwrap());
        assert_eq!(messages[0].body, "Modificato");
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_operation_edit_uses_replacement_without_second_message() {
    use crate::{
        ViewRequests,
        operations::{Operation, OperationRequest},
        room_sync::RoomSync,
    };
    use matrix_domain::{EventId, RoomId, RoomScope, TransactionId};
    let config = fixture();
    runtime().block_on(async {
        let created = room_request(
            &config,
            "alice",
            reqwest::Method::POST,
            "createRoom",
            serde_json::json!({"name":"edit","visibility":"private"}),
        )
        .await;
        let room = created["room_id"].as_str().unwrap();
        let target = room_request(
            &config,
            "alice",
            reqwest::Method::PUT,
            &format!("rooms/{room}/send/m.room.message/target"),
            serde_json::json!({"msgtype":"m.text","body":"Prima"}),
        )
        .await;
        let mut sync = RoomSync::new(login(&config, "alice", 21).await);
        sync.sliding_round().await.unwrap();
        let request = OperationRequest {
            scope: RoomScope {
                account_id: AccountId::new(21),
                room_id: RoomId::new(room),
            },
            transaction_id: TransactionId::new("p021-edit"),
            target: EventId::new(target["event_id"].as_str().unwrap()),
            operation: Operation::Edit {
                body: "Modificato città\nseconda riga".into(),
            },
        };
        let sent = sync.operate(&request).await.expect("edit accepted");
        let event = room_request(
            &config,
            "alice",
            reqwest::Method::GET,
            &format!("rooms/{room}/event/{}", sent.as_str()),
            serde_json::json!({}),
        )
        .await;
        assert!(event["content"]["m.new_content"]["body"] == "Modificato città\nseconda riga");
        assert!(event["content"]["m.relates_to"]["rel_type"] == "m.replace");
        assert!(event["content"]["m.relates_to"]["event_id"] == request.target.as_str());
        let mut views = ViewRequests::new();
        let page = sync
            .history_page(views.start(request.scope).unwrap(), None)
            .await
            .unwrap();
        assert_eq!(page.events.len(), 1, "edit is not a second chat bubble");
        assert!(page.events[0].event_id == request.target);
        assert!(page.events[0].body == "Modificato città\nseconda riga");
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_operation_edit_and_reply_carry_markdown_formatting() {
    use crate::{
        operations::{Operation, OperationRequest},
        room_sync::RoomSync,
    };
    use matrix_domain::{EventId, RoomId, RoomScope, TransactionId};
    let config = fixture();
    runtime().block_on(async {
        let room = room_request(&config, "alice", reqwest::Method::POST, "createRoom",
            serde_json::json!({"name":"markdown","visibility":"private"})).await["room_id"]
            .as_str().unwrap().to_owned();
        let target = room_request(&config, "alice", reqwest::Method::PUT,
            &format!("rooms/{room}/send/m.room.message/target"),
            serde_json::json!({"msgtype":"m.text","body":"Prima"})).await["event_id"]
            .as_str().unwrap().to_owned();
        let mut sync = RoomSync::new(login(&config, "alice", 21).await);
        sync.sliding_round().await.unwrap();
        let scope = RoomScope { account_id: AccountId::new(21), room_id: RoomId::new(&room) };
        for (txn, operation) in [
            ("p281b-edit-md", Operation::Edit { body: "**x** ok".into() }),
            ("p281b-reply-md", Operation::Reply { body: "**y** ok".into() }),
        ] {
            let edit = matches!(operation, Operation::Edit { .. });
            let sent = sync.operate(&OperationRequest {
                scope: scope.clone(), transaction_id: TransactionId::new(txn),
                target: EventId::new(&target), operation,
            }).await.expect("accepted");
            let event = room_request(&config, "alice", reqwest::Method::GET,
                &format!("rooms/{room}/event/{}", sent.as_str()), serde_json::json!({})).await;
            let content = if edit { &event["content"]["m.new_content"] } else { &event["content"] };
            assert!(content["formatted_body"].as_str().unwrap().contains("<strong>"), "{event}");
            assert_eq!(content["format"], "org.matrix.custom.html");
        }
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_operation_rejects_edit_of_another_sender() {
    use crate::{
        operations::{Operation, OperationError, OperationRequest},
        room_sync::RoomSync,
    };
    use matrix_domain::{EventId, RoomId, RoomScope, TransactionId};
    let config = fixture();
    runtime().block_on(async {
        let created = room_request(&config, "alice", reqwest::Method::POST, "createRoom",
            serde_json::json!({"name":"permission","visibility":"private","invite":["@bob:matrix-desktop.test"]})).await;
        let room = created["room_id"].as_str().unwrap();
        room_request(&config, "bob", reqwest::Method::POST, &format!("rooms/{room}/join"), serde_json::json!({})).await;
        let target = room_request(&config, "alice", reqwest::Method::PUT,
            &format!("rooms/{room}/send/m.room.message/target"),
            serde_json::json!({"msgtype":"m.text","body":"Non modificare"})).await;
        let mut sync = RoomSync::new(login(&config, "bob", 21).await);
        sync.sliding_round().await.unwrap();
        let request = OperationRequest {
            scope: RoomScope { account_id: AccountId::new(21), room_id: RoomId::new(room) },
            transaction_id: TransactionId::new("p021-denied-edit"),
            target: EventId::new(target["event_id"].as_str().unwrap()),
            operation: Operation::Edit { body: "Non autorizzato".into() },
        };
        let details = sync.message_details(&request.scope, &request.target).await.expect("message permissions");
        assert!(!details.permissions.edit && !details.permissions.redact);
        assert!(details.permissions.reply && details.permissions.react);
        assert!(details.body == "Non modificare");
        assert!(matches!(sync.operate(&request).await, Err(OperationError::Forbidden)));
        let events = room_request(&config, "bob", reqwest::Method::GET,
            &format!("rooms/{room}/messages?dir=b&limit=100"), serde_json::json!({})).await;
        assert_eq!(events["chunk"].as_array().unwrap().iter().filter(|e| e["type"] == "m.room.message").count(), 1);
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_operation_redaction_removes_content_but_retains_timeline_identity() {
    use crate::{
        ViewRequests,
        operations::{Operation, OperationRequest},
        room_sync::RoomSync,
    };
    use matrix_domain::{EventId, RoomId, RoomScope, TransactionId};
    let config = fixture();
    runtime().block_on(async {
        let created = room_request(
            &config,
            "alice",
            reqwest::Method::POST,
            "createRoom",
            serde_json::json!({"name":"redact","visibility":"private"}),
        )
        .await;
        let room = created["room_id"].as_str().unwrap();
        let target = room_request(
            &config,
            "alice",
            reqwest::Method::PUT,
            &format!("rooms/{room}/send/m.room.message/target"),
            serde_json::json!({"msgtype":"m.text","body":"Disposable removal only"}),
        )
        .await;
        let mut sync = RoomSync::new(login(&config, "alice", 21).await);
        sync.sliding_round().await.unwrap();
        let request = OperationRequest {
            scope: RoomScope {
                account_id: AccountId::new(21),
                room_id: RoomId::new(room),
            },
            transaction_id: TransactionId::new("p021-redact"),
            target: EventId::new(target["event_id"].as_str().unwrap()),
            operation: Operation::Redact,
        };
        let sent = sync.operate(&request).await.expect("redaction accepted");
        assert!(sync.operate(&request).await.unwrap() == sent);
        let original = room_request(
            &config,
            "alice",
            reqwest::Method::GET,
            &format!("rooms/{room}/event/{}", request.target.as_str()),
            serde_json::json!({}),
        )
        .await;
        assert!(original["content"].get("body").is_none());
        assert!(original["unsigned"]["redacted_because"]["event_id"] == sent.as_str());
        let mut views = ViewRequests::new();
        let page = sync
            .history_page(views.start(request.scope).unwrap(), None)
            .await
            .unwrap();
        assert_eq!(page.events.len(), 1, "redacted placeholder must remain");
        assert!(page.events[0].event_id == request.target);
        assert!(page.events[0].body == "[Messaggio eliminato]");
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_operation_reaction_is_idempotent_and_can_be_removed() {
    use crate::{
        operations::{Operation, OperationRequest},
        room_sync::RoomSync,
    };
    use matrix_domain::{EventId, RoomId, RoomScope, TransactionId};
    let config = fixture();
    runtime().block_on(async {
        let created = room_request(
            &config,
            "alice",
            reqwest::Method::POST,
            "createRoom",
            serde_json::json!({"name":"reaction","visibility":"private"}),
        )
        .await;
        let room = created["room_id"].as_str().unwrap();
        let target = room_request(
            &config,
            "alice",
            reqwest::Method::PUT,
            &format!("rooms/{room}/send/m.room.message/target"),
            serde_json::json!({"msgtype":"m.text","body":"Reazione"}),
        )
        .await;
        let mut sync = RoomSync::new(login(&config, "alice", 21).await);
        sync.sliding_round().await.unwrap();
        let mut request = OperationRequest {
            scope: RoomScope {
                account_id: AccountId::new(21),
                room_id: RoomId::new(room),
            },
            transaction_id: TransactionId::new("p021-react"),
            target: EventId::new(target["event_id"].as_str().unwrap()),
            operation: Operation::React { key: "👍".into() },
        };
        let sent = sync.operate(&request).await.expect("reaction accepted");
        assert!(sync.operate(&request).await.unwrap() == sent);
        let event = room_request(
            &config,
            "alice",
            reqwest::Method::GET,
            &format!("rooms/{room}/event/{}", sent.as_str()),
            serde_json::json!({}),
        )
        .await;
        assert!(event["type"] == "m.reaction");
        assert!(event["content"]["m.relates_to"]["rel_type"] == "m.annotation");
        assert!(event["content"]["m.relates_to"]["event_id"] == request.target.as_str());
        assert!(event["content"]["m.relates_to"]["key"] == "👍");
        request.operation = Operation::Redact;
        request.target = sent;
        request.transaction_id = TransactionId::new("p021-remove-reaction");
        sync.operate(&request)
            .await
            .expect("remove reaction accepted");
        let event = room_request(
            &config,
            "alice",
            reqwest::Method::GET,
            &format!("rooms/{room}/event/{}", request.target.as_str()),
            serde_json::json!({}),
        )
        .await;
        assert!(event["content"].as_object().unwrap().is_empty());
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_operation_redaction_denial_is_typed() {
    use crate::{
        operations::{Operation, OperationError, OperationRequest},
        room_sync::RoomSync,
    };
    use matrix_domain::{EventId, RoomId, RoomScope, TransactionId};
    let config = fixture();
    runtime().block_on(async {
        let created = room_request(&config, "alice", reqwest::Method::POST, "createRoom",
            serde_json::json!({"name":"forbidden","visibility":"private","invite":["@bob:matrix-desktop.test"]})).await;
        let room = created["room_id"].as_str().unwrap();
        room_request(&config, "bob", reqwest::Method::POST, &format!("rooms/{room}/join"), serde_json::json!({})).await;
        let target = room_request(&config, "alice", reqwest::Method::PUT,
            &format!("rooms/{room}/send/m.room.message/target"),
            serde_json::json!({"msgtype":"m.text","body":"Protected"})).await;
        let mut sync = RoomSync::new(login(&config, "bob", 21).await);
        sync.sliding_round().await.unwrap();
        let request = OperationRequest {
            scope: RoomScope { account_id: AccountId::new(21), room_id: RoomId::new(room) },
            transaction_id: TransactionId::new("p021-denied-redact"),
            target: EventId::new(target["event_id"].as_str().unwrap()),
            operation: Operation::Redact,
        };
        assert!(matches!(sync.operate(&request).await, Err(OperationError::Forbidden)));
        let event = room_request(&config, "alice", reqwest::Method::GET,
            &format!("rooms/{room}/event/{}", request.target.as_str()), serde_json::json!({})).await;
        assert!(event["content"]["body"] == "Protected");
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_operation_worker_routes_inspection_and_durable_reply() {
    use crate::{
        ViewRequests,
        operations::{Operation, OperationCommand, OperationRequest, OperationResult},
        room_sync::RoomListWorker,
    };
    use matrix_domain::{EventId, RoomId, RoomScope, TransactionId};
    let config = fixture();
    let (room, target) = runtime().block_on(async {
        let created = room_request(
            &config,
            "alice",
            reqwest::Method::POST,
            "createRoom",
            serde_json::json!({"name":"worker","visibility":"private"}),
        )
        .await;
        let room = created["room_id"].as_str().unwrap().to_owned();
        let target = room_request(
            &config,
            "alice",
            reqwest::Method::PUT,
            &format!("rooms/{room}/send/m.room.message/target"),
            serde_json::json!({"msgtype":"m.text","body":"Worker original"}),
        )
        .await;
        (room, EventId::new(target["event_id"].as_str().unwrap()))
    });
    let login_config = config.clone();
    let (mut worker, mut rooms) =
        RoomListWorker::spawn(move || async move { Ok(login(&login_config, "alice", 21).await) })
            .unwrap();
    let (mut commands, mut results) = worker.take_operation_route().expect("operation route");
    runtime().block_on(async {
        while !matches!(
            rooms.recv().await,
            Some(crate::RoomListEvent::Status(crate::RoomSyncStatus::Ready))
        ) {}
        let scope = RoomScope {
            account_id: AccountId::new(21),
            room_id: RoomId::new(&room),
        };
        let mut views = ViewRequests::new();
        let tag = views.start(scope.clone()).unwrap();
        assert!(
            commands
                .send(OperationCommand::Inspect {
                    tag: tag.clone(),
                    target: target.clone()
                })
                .await
                .is_ok()
        );
        let result = tokio::time::timeout(std::time::Duration::from_secs(8), results.recv())
            .await
            .unwrap()
            .unwrap();
        let OperationResult::Inspected {
            tag: actual,
            target: actual_id,
            details,
        } = result
        else {
            panic!("expected inspection");
        };
        assert!(views.accepts(&actual) && actual_id == target);
        let details = details.expect("inspection succeeded");
        assert!(details.body == "Worker original");
        assert!(
            details.permissions.edit
                && details.permissions.redact
                && details.permissions.reply
                && details.permissions.react
        );
        let request = OperationRequest {
            scope,
            transaction_id: TransactionId::new("p021-worker-reply"),
            target,
            operation: Operation::Reply {
                body: "Worker reply".into(),
            },
        };
        assert!(
            commands
                .send(OperationCommand::Apply(request.clone()))
                .await
                .is_ok()
        );
        views.cancel();
        let result = tokio::time::timeout(std::time::Duration::from_secs(8), results.recv())
            .await
            .unwrap()
            .unwrap();
        let OperationResult::Applied {
            request: actual,
            result,
        } = result
        else {
            panic!("expected durable result");
        };
        assert!(actual.scope == request.scope && actual.transaction_id == request.transaction_id);
        let id = result.expect("reply accepted after view cancellation");
        let event = room_request(
            &config,
            "alice",
            reqwest::Method::GET,
            &format!("rooms/{room}/event/{}", id.as_str()),
            serde_json::json!({}),
        )
        .await;
        assert!(event["content"]["body"] == "Worker reply");
    });
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_send_reads_actual_event() {
    use crate::{room_sync::RoomSync, sending::SendRequest};
    use matrix_domain::{RoomId, RoomScope, TransactionId};
    let config = fixture();
    runtime().block_on(async {
        let created = room_request(
            &config,
            "alice",
            reqwest::Method::POST,
            "createRoom",
            serde_json::json!({"name":"send","visibility":"private"}),
        )
        .await;
        let room = created["room_id"].as_str().unwrap();
        let mut sync = RoomSync::new(login(&config, "alice", 20).await);
        sync.sliding_round().await.unwrap();
        let request = SendRequest {
            sticker: None,
            scope: RoomScope {
                account_id: AccountId::new(20),
                room_id: RoomId::new(room),
            },
            transaction_id: TransactionId::new("p020-stable-transaction"),
            body: "città · prima riga\nseconda riga".into(),
            attachment: None, poll: None, 
            mentions: Vec::new(),
        };
        let first = sync.send_text(&request).await.expect("SDK send accepted");
        let event = room_request(
            &config,
            "alice",
            reqwest::Method::GET,
            &format!("rooms/{room}/event/{}", first.as_str()),
            serde_json::json!({}),
        )
        .await;
        assert!(event["event_id"] == first.as_str());
        assert!(event["content"]["body"] == request.body);
        assert!(event["sender"] == "@alice:matrix-desktop.test");
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_send_worker_survives_offline_retry() {
    use crate::{room_sync::RoomListWorker, sending::SendRequest};
    use matrix_domain::{RoomId, RoomScope, TransactionId};
    let config = fixture();
    let id = runtime().block_on(async {
        room_request(
            &config,
            "alice",
            reqwest::Method::POST,
            "createRoom",
            serde_json::json!({"name":"worker","visibility":"private"}),
        )
        .await["room_id"]
            .as_str()
            .unwrap()
            .to_owned()
    });
    let login_config = config.clone();
    let relay = Relay::start(&config);
    let behind = relay.config(&login_config);
    let (mut worker, mut rooms) =
        RoomListWorker::spawn(move || async move { Ok(login(&behind, "alice", 20).await) })
            .unwrap();
    let (mut commands, mut results) = worker.take_send_route().expect("durable route");
    runtime().block_on(async {
        while !matches!(
            rooms.recv().await,
            Some(crate::RoomListEvent::Status(crate::RoomSyncStatus::Ready))
        ) {}
        let request = SendRequest {
            sticker: None,
            scope: RoomScope {
                account_id: AccountId::new(20),
                room_id: RoomId::new(&id),
            },
            transaction_id: TransactionId::new("p020-offline-retry"),
            body: "Offline retry preserves città\nsecond line".into(),
            attachment: None, poll: None, 
            mentions: Vec::new(),
        };
        relay.go_offline();
        assert!(commands.send(request.clone()).await.is_ok());
        // The SDK gives up after a few tries; the queue reports it and switches itself off.
        let failed = next_result(&mut results, 60).await;
        assert!(failed.result.is_err(), "offline send must report failure");
        assert!(failed.transaction_id == request.transaction_id && failed.scope == request.scope);
        // The failure of /sync as well must not close the send route.
        tokio::time::sleep(std::time::Duration::from_secs(6)).await;
        relay.go_online();
        // Nothing is sent again by hand: the queue switches itself back on and resends the message.
        let sent = sent_all(&mut results, &["p020-offline-retry"], 40).await;
        let event_id = sent["p020-offline-retry"].clone();
        let messages = room_request(
            &config,
            "alice",
            reqwest::Method::GET,
            &format!("rooms/{id}/messages?dir=b&limit=100"),
            serde_json::json!({}),
        )
        .await;
        let matching: Vec<_> = messages["chunk"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["type"] == "m.room.message")
            .collect();
        assert_eq!(
            matching.len(),
            1,
            "offline retry must not duplicate server event"
        );
        assert!(matching[0]["event_id"] == event_id.as_str());
        assert!(matching[0]["content"]["body"] == request.body);
    });
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_timeline_pages_preserve_server_order_and_ids() {
    use crate::{ViewRequests, room_sync::RoomSync};
    use matrix_domain::{RoomId, RoomScope};
    let config = fixture();
    runtime().block_on(async {
        let created = room_request(
            &config,
            "alice",
            reqwest::Method::POST,
            "createRoom",
            serde_json::json!({"name":"pages","visibility":"private"}),
        )
        .await;
        let id = created["room_id"].as_str().unwrap();
        let mut ids = Vec::new();
        for i in 0..65 {
            let sent = room_request(
                &config,
                "alice",
                reqwest::Method::PUT,
                &format!("rooms/{id}/send/m.room.message/p019-{i}"),
                serde_json::json!({"msgtype":"m.text","body":format!("message {i:03}")}),
            )
            .await;
            ids.push(sent["event_id"].as_str().unwrap().to_owned());
        }
        let mut sync = RoomSync::new(login(&config, "alice", 19).await);
        sync.sliding_round().await.unwrap();
        let mut views = ViewRequests::new();
        let scope = RoomScope {
            account_id: AccountId::new(19),
            room_id: RoomId::new(id),
        };
        let tag = views.start(scope).unwrap();
        let mut cursor = None;
        let mut collected = Vec::new();
        for _ in 0..10 {
            let page = sync
                .history_page(tag.clone(), cursor.clone())
                .await
                .expect("server history");
            let mut older = page
                .events
                .into_iter()
                .map(|e| (e.event_id.as_str().to_owned(), e.body))
                .collect::<Vec<_>>();
            older.append(&mut collected);
            collected = older;
            cursor = page.next;
            if cursor.is_none() {
                break;
            }
        }
        assert!(cursor.is_none(), "reached server history start");
        assert_eq!(collected.len(), 65);
        for (i, (id, body)) in collected.iter().enumerate() {
            assert!(id == &ids[i], "server event identity/order retained");
            assert!(body == &format!("message {i:03}"), "server text retained");
        }
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_timeline_worker_routes_history_beside_sync() {
    use crate::{ViewRequests, history::HistoryRequest, room_sync::RoomListWorker};
    use matrix_domain::{RoomId, RoomScope};
    let config = fixture();
    let id = runtime().block_on(async {
        let created = room_request(
            &config,
            "alice",
            reqwest::Method::POST,
            "createRoom",
            serde_json::json!({"name":"worker","visibility":"private"}),
        )
        .await;
        let id = created["room_id"].as_str().unwrap().to_owned();
        room_request(
            &config,
            "alice",
            reqwest::Method::PUT,
            &format!("rooms/{id}/send/m.room.message/worker"),
            serde_json::json!({"msgtype":"m.text","body":"Worker history"}),
        )
        .await;
        id
    });
    let (mut worker, mut rooms) =
        RoomListWorker::spawn(move || async move { Ok(login(&config, "alice", 19).await) })
            .unwrap();
    let (mut commands, mut history) = worker.take_history_route().unwrap();
    runtime().block_on(async {
        loop {
            if matches!(
                rooms.recv().await,
                Some(crate::RoomListEvent::Status(crate::RoomSyncStatus::Ready))
            ) {
                break;
            }
        }
        let mut views = ViewRequests::new();
        let tag = views
            .start(RoomScope {
                account_id: AccountId::new(19),
                room_id: RoomId::new(id),
            })
            .unwrap();
        assert!(
            commands
                .send(HistoryRequest {
                    tag,
                    before: None,
                    open: false,
                })
                .await
                .is_ok()
        );
        let result = tokio::time::timeout(std::time::Duration::from_secs(5), history.recv())
            .await
            .unwrap()
            .unwrap();
        let page = result.page.expect("history while sync long-polls");
        assert!(views.accepts(&page.tag));
        assert_eq!(page.events.len(), 1);
        assert_eq!(page.events[0].body, "Worker history");
    });
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_timeline_cancels_inflight_request_without_server_reply() {
    use crate::{ViewRequests, history::HistoryError, room_sync::RoomSync};
    use matrix_domain::{RoomId, RoomScope};
    let config = fixture();
    runtime().block_on(async {
        let created = room_request(
            &config,
            "alice",
            reqwest::Method::POST,
            "createRoom",
            serde_json::json!({"name":"cancellation","visibility":"private"}),
        )
        .await;
        let mut sync = RoomSync::new(login(&config, "alice", 19).await);
        sync.sliding_round().await.unwrap();
        let mut views = ViewRequests::new();
        let tag = views
            .start(RoomScope {
                account_id: AccountId::new(19),
                room_id: RoomId::new(created["room_id"].as_str().unwrap()),
            })
            .unwrap();
        let pid = config["server_pid"].to_string();
        struct Resume(String);
        impl Drop for Resume {
            fn drop(&mut self) {
                let _ = std::process::Command::new("/usr/bin/kill")
                    .args(["-CONT", &self.0])
                    .status();
            }
        }
        assert!(
            std::process::Command::new("/usr/bin/kill")
                .args(["-STOP", &pid])
                .status()
                .unwrap()
                .success()
        );
        let _resume = Resume(pid);
        let cancel = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            views.cancel();
        });
        let result = tokio::time::timeout(
            std::time::Duration::from_millis(750),
            sync.history_page(tag, None),
        )
        .await;
        cancel.await.unwrap();
        assert!(
            matches!(result, Ok(Err(HistoryError::Cancelled))),
            "room navigation must cancel actual pending HTTP within 750ms"
        );
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_room_list_sync_tracks_created_room() {
    use crate::RoomListDiff;
    use crate::room_sync::RoomSync;
    let config = fixture();
    runtime().block_on(async {
        let response = http(&config)
            .post(format!(
                "{}_matrix/client/v3/createRoom",
                config["url"].as_str().unwrap()
            ))
            .bearer_auth(config["alice_token"].as_str().unwrap())
            .header("Content-Type", "application/json")
            .body(serde_json::json!({"name": "laboratorio", "visibility": "private"}).to_string())
            .send()
            .await
            .unwrap();
        assert!(response.status().is_success(), "fixture create accepted");
        let room_id = serde_json::from_str::<serde_json::Value>(&response.text().await.unwrap())
            .unwrap()["room_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let mut sync = RoomSync::new(login(&config, "alice", 18).await);
        let changes = sync.sliding_round().await.expect("room sync");
        let room = changes
            .iter()
            .find_map(|change| match change {
                RoomListDiff::Upsert(room) if room.scope.room_id.as_str() == room_id => Some(room),
                _ => None,
            })
            .expect("created room is projected");
        assert_eq!(room.scope.account_id, AccountId::new(18));
        assert_eq!(room.name, "laboratorio");
        assert_eq!(room.unread, 0);
        assert!(
            sync.sliding_round().await.unwrap().is_empty(),
            "unchanged rooms produce no diffs"
        );
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_spaces_room_details_from_sync() {
    use crate::{RoomListDiff, room_sync::RoomSync};
    let config = fixture();
    runtime().block_on(async {
        let created = room_request(
            &config,
            "alice",
            reqwest::Method::POST,
            "createRoom",
            serde_json::json!({"name":"Lab", "topic":"Topic from server", "visibility":"private"}),
        )
        .await;
        let id = created["room_id"].as_str().unwrap();
        let mut sync = RoomSync::new(login(&config, "alice", 29).await);
        let batch = sync.sliding_round().await.unwrap();
        let room = batch
            .iter()
            .find_map(|d| match d {
                RoomListDiff::Upsert(r) if r.scope.room_id.as_str() == id => Some(r),
                _ => None,
            })
            .unwrap();
        assert_eq!(room.info.topic.as_deref(), Some("Topic from server"));
        assert_eq!(
            room.info.avatar, None,
            "no avatar from the server means None"
        );
        assert_eq!(room.info.joined_members, 1);
        assert!(!room.info.is_space);
        assert_eq!(room.info.encrypted, Some(false));
        assert!(sync.sliding_round().await.unwrap().is_empty());
        let mxc = "mxc://matrix-desktop.test/avatarOne";
        room_request(
            &config,
            "alice",
            reqwest::Method::PUT,
            &format!("rooms/{id}/state/m.room.avatar/"),
            serde_json::json!({"url": mxc}),
        )
        .await;
        let mut found = None;
        for _ in 0..20 {
            for d in sync.sliding_round().await.unwrap() {
                if let RoomListDiff::Upsert(r) = d
                    && r.scope.room_id.as_str() == id
                    && r.info.avatar.is_some()
                {
                    found = r.info.avatar;
                }
            }
            if found.is_some() {
                break;
            }
        }
        assert_eq!(found.as_deref(), Some(mxc));
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_spaces_children_follow_server_state() {
    use crate::{RoomListDiff, room_sync::RoomSync};
    let config = fixture();
    runtime().block_on(async {
        let child = room_request(&config, "alice", reqwest::Method::POST, "createRoom",
            serde_json::json!({"name":"Child", "visibility":"private"})).await;
        let child = child["room_id"].as_str().unwrap();
        let space = room_request(&config, "alice", reqwest::Method::POST, "createRoom",
            serde_json::json!({"name":"Space", "visibility":"private", "creation_content":{"type":"m.space"}})).await;
        let space = space["room_id"].as_str().unwrap();
        let path = format!("rooms/{space}/state/m.space.child/{child}");
        room_request(&config, "alice", reqwest::Method::PUT, &path,
            serde_json::json!({"via":["matrix-desktop.test"]})).await;
        let mut sync = RoomSync::new(login(&config, "alice", 29).await);
        let batch = sync.sliding_round().await.unwrap();
        let summary = batch.iter().find_map(|d| match d {
            RoomListDiff::Upsert(r) if r.scope.room_id.as_str() == space => Some(r), _ => None,
        }).unwrap();
        assert!(summary.info.is_space);
        assert_eq!(summary.info.children.len(), 1);
        assert_eq!(summary.info.children[0].as_str(), child);
        assert!(sync.sliding_round().await.unwrap().is_empty());
        let batch = sync.sliding_round_after(async {
            room_request(&config, "alice", reqwest::Method::PUT, &path, serde_json::json!({})).await;
        }).await.unwrap();
        assert!(batch.iter().any(|d| matches!(d, RoomListDiff::Upsert(r) if r.scope.room_id.as_str() == space && r.info.children.is_empty())));
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_spaces_invalid_links_redaction_no_autojoin() {
    use crate::{RoomListDiff, room_sync::RoomSync};
    let config = fixture();
    runtime().block_on(async {
        let room = room_request(&config, "alice", reqwest::Method::POST, "createRoom",
            serde_json::json!({"name":"Encrypted", "topic":"Original", "invite":["@bob:matrix-desktop.test"],
                "initial_state":[{"type":"m.room.encryption","state_key":"","content":{"algorithm":"m.megolm.v1.aes-sha2"}}]})).await;
        let room = room["room_id"].as_str().unwrap();
        let hidden = room_request(&config, "bob", reqwest::Method::POST, "createRoom",
            serde_json::json!({"name":"Not joined"})).await;
        let hidden = hidden["room_id"].as_str().unwrap();
        let space = room_request(&config, "alice", reqwest::Method::POST, "createRoom",
            serde_json::json!({"name":"Space", "creation_content":{"type":"m.space"}})).await;
        let space = space["room_id"].as_str().unwrap();
        let nested = room_request(&config, "alice", reqwest::Method::POST, "createRoom",
            serde_json::json!({"name":"Nested", "creation_content":{"type":"m.space"}})).await;
        let nested = nested["room_id"].as_str().unwrap();
        let mut linked_event = None;
        for (parent, child) in [(space, room), (space, nested), (space, hidden), (nested, space), (room, hidden)] {
            let event = room_request(&config, "alice", reqwest::Method::PUT,
                &format!("rooms/{parent}/state/m.space.child/{child}"), serde_json::json!({"via":["matrix-desktop.test"]})).await;
            if parent == space && child == room { linked_event = event["event_id"].as_str().map(str::to_owned); }
        }
        for content in [serde_json::json!({}), serde_json::json!({"via":[]}), serde_json::json!({"via":["not a server"]})] {
            room_request(&config, "alice", reqwest::Method::PUT,
                &format!("rooms/{space}/state/m.space.child/!invalid:matrix-desktop.test"), content).await;
        }
        let mut sync = RoomSync::new(login(&config, "alice", 29).await);
        let batch = sync.sliding_round().await.unwrap();
        assert_eq!(batch.len(), 3, "no unjoined child is joined or projected");
        let summaries: Vec<_> = batch.iter().filter_map(|d| match d { RoomListDiff::Upsert(r) => Some(r), _ => None }).collect();
        let parent = summaries.iter().find(|r| r.scope.room_id.as_str() == space).unwrap();
        // space<->nested is a cycle: the SDK graph drops one edge, which one depends on the room ids.
        assert!(parent.info.children.iter().any(|id| id.as_str() == room) && parent.info.children.len() <= 2, "children are the known rooms of the SDK space graph");
        let encrypted = summaries.iter().find(|r| r.scope.room_id.as_str() == room).unwrap();
        assert_eq!(encrypted.info.encrypted, Some(true));
        assert!(encrypted.info.children.is_empty(), "ordinary rooms cannot invent Spaces");
        let batch = sync.sliding_round_after(async {
            room_request(&config, "bob", reqwest::Method::POST, &format!("join/{room}"), serde_json::json!({})).await;
            room_request(&config, "alice", reqwest::Method::PUT, &format!("rooms/{room}/state/m.room.topic"), serde_json::json!({"topic":"Updated"})).await;
            room_request(&config, "alice", reqwest::Method::PUT,
                &format!("rooms/{space}/redact/{}/p029-link-redact", linked_event.unwrap()), serde_json::json!({})).await;
        }).await.unwrap();
        assert!(batch.iter().any(|d| matches!(d, RoomListDiff::Upsert(r) if r.scope.room_id.as_str() == room && r.info.topic.as_deref() == Some("Updated") && r.info.joined_members == 2 && r.info.encrypted == Some(true))));
        assert!(batch.iter().any(|d| matches!(d, RoomListDiff::Upsert(r) if r.scope.room_id.as_str() == space && !r.info.children.iter().any(|id| id.as_str() == room))));
        assert!(sync.sliding_round().await.unwrap().is_empty());
    });
}

async fn room_request(
    config: &serde_json::Value,
    actor: &str,
    method: reqwest::Method,
    path: &str,
    body: serde_json::Value,
) -> serde_json::Value {
    let (status, text) = room_request_status(config, actor, method, path, body).await;
    assert!(status < 300, "room fixture request accepted: status {status} {path}: {text}");
    serde_json::from_str(&text).unwrap()
}

/// The status and body of a fixture request, whatever the status (to check what the server refuses).
async fn room_request_status(
    config: &serde_json::Value,
    actor: &str,
    method: reqwest::Method,
    path: &str,
    body: serde_json::Value,
) -> (u16, String) {
    // The first room request of a fresh Synapse on a loaded host can pass the client's 10 s timeout: creating or joining a
    // room is repeated up to 5 times (a second room, or joining again, changes nothing for the fixture); other requests are not.
    // A send with a transaction ID is repeated too: the server answers the same event.
    let repeat = if path == "createRoom" || path.starts_with("join/") || path.contains("/send/") { 5 } else { 0 };
    let mut attempt = 0;
    let response = loop {
        let sent = http(config)
            .request(
                method.clone(),
                format!(
                    "{}_matrix/client/v3/{path}",
                    config["url"].as_str().unwrap()
                ),
            )
            .bearer_auth(config[format!("{actor}_token")].as_str().unwrap())
            .header("Content-Type", "application/json")
            .body(body.to_string())
            .send()
            .await;
        match sent {
            Err(e) if e.is_timeout() && attempt < repeat => attempt += 1,
            sent => break sent.unwrap(),
        }
    };
    let status = response.status().as_u16();
    (status, response.text().await.unwrap())
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_room_list_sync_removes_left_room() {
    use crate::{RoomListDiff, room_sync::RoomSync};
    let config = fixture();
    runtime().block_on(async {
        let created = room_request(&config, "alice", reqwest::Method::POST, "createRoom", serde_json::json!({"name": "leave", "visibility": "private"})).await;
        let id = created["room_id"].as_str().unwrap();
        let mut sync = RoomSync::new(login(&config, "alice", 18).await);
        assert_eq!(sync.sliding_round().await.unwrap().len(), 1);
        room_request(&config, "alice", reqwest::Method::POST, &format!("rooms/{id}/leave"), serde_json::json!({})).await;
        let changes = sync.sliding_round().await.unwrap();
        assert!(changes.iter().any(|change| matches!(change, RoomListDiff::Remove(scope) if scope.room_id.as_str() == id && scope.account_id == AccountId::new(18))), "left room must be removed");
        assert!(sync.sliding_round().await.unwrap().is_empty());
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_room_list_sync_tracks_name_unread_read_marker() {
    use crate::{RoomListDiff, room_sync::RoomSync};
    let config = fixture();
    runtime().block_on(async {
        let created = room_request(&config, "bob", reqwest::Method::POST, "createRoom", serde_json::json!({"name": "shared", "visibility": "private", "invite": ["@alice:matrix-desktop.test"]})).await;
        let id = created["room_id"].as_str().unwrap();
        room_request(&config, "alice", reqwest::Method::POST, &format!("rooms/{id}/join"), serde_json::json!({})).await;
        let mut sync = RoomSync::new(login(&config, "alice", 18).await);
        assert_eq!(sync.sliding_round().await.unwrap().len(), 1);
        let mut sent = serde_json::Value::Null;
        let changes = sync.sliding_round_after(async {
            room_request(&config, "bob", reqwest::Method::PUT, &format!("rooms/{id}/state/m.room.name"), serde_json::json!({"name": "renamed"})).await;
            sent = room_request(&config, "bob", reqwest::Method::PUT, &format!("rooms/{id}/send/m.room.message/p018-message"), serde_json::json!({"msgtype": "m.text", "body": "Disposable unread fixture"})).await;
        }).await.unwrap();
        // The rename and the message may come in separate deliveries: the last upsert is the result.
        let room = changes.iter().rev().find_map(|change| match change {
            RoomListDiff::Upsert(room) if room.scope.room_id.as_str() == id => Some(room), _ => None,
        }).expect("rename/message updated room");
        assert_eq!(room.name, "renamed");
        assert!(room.unread >= 1, "server notification count must reach projection");
        let changes = sync.sliding_round_after(async {
            room_request(&config, "alice", reqwest::Method::POST, &format!("rooms/{id}/read_markers"), serde_json::json!({"m.fully_read": sent["event_id"], "m.read": sent["event_id"]})).await;
        }).await.unwrap();
        assert!(changes.iter().any(|change| matches!(change, RoomListDiff::Upsert(room) if room.scope.room_id.as_str() == id && room.unread == 0)), "read marker must clear projected notification count");
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_unnamed_room_is_listed_by_participants_not_by_id() {
    use crate::{RoomListDiff, room_sync::RoomSync};
    let config = fixture();
    runtime().block_on(async {
        let created = room_request(
            &config,
            "alice",
            reqwest::Method::POST,
            "createRoom",
            serde_json::json!({"visibility": "private", "invite": ["@bob:matrix-desktop.test"]}),
        )
        .await;
        let id = created["room_id"].as_str().unwrap().to_owned();
        room_request(
            &config,
            "bob",
            reqwest::Method::POST,
            &format!("rooms/{id}/join"),
            serde_json::json!({}),
        )
        .await;
        let mut sync = RoomSync::new(login(&config, "alice", 18).await);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let name = loop {
            let found =
                sync.sliding_round()
                    .await
                    .unwrap()
                    .into_iter()
                    .find_map(|change| match change {
                        RoomListDiff::Upsert(room)
                            if room.scope.room_id.as_str() == id && room.name != id =>
                        {
                            Some(room.name)
                        }
                        _ => None,
                    });
            if let Some(name) = found {
                break name;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "unnamed room never got a computed name"
            );
        };
        assert!(
            name.contains("bob"),
            "computed name should come from the participant, got {name}"
        );
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_room_list_preview_is_last_real_message_and_clears_when_deleted() {
    use crate::{RoomListDiff, room_sync::RoomSync};
    let config = fixture();
    runtime().block_on(async {
        let created = room_request(&config, "alice", reqwest::Method::POST, "createRoom",
            serde_json::json!({"visibility": "private", "name": "preview", "invite": ["@bob:matrix-desktop.test"]})).await;
        let id = created["room_id"].as_str().unwrap().to_owned();
        room_request(&config, "bob", reqwest::Method::POST, &format!("rooms/{id}/join"), serde_json::json!({})).await;
        let send = async |txn: &str, body: &str| room_request(&config, "bob", reqwest::Method::PUT,
            &format!("rooms/{id}/send/m.room.message/{txn}"), serde_json::json!({"msgtype": "m.text", "body": body})).await;
        send("t1", "primo").await;
        let last = send("t2", "ultimo messaggio").await["event_id"].as_str().unwrap().to_owned();
        let mut sync = RoomSync::new(login(&config, "alice", 19).await);
        let wait_for = async |sync: &mut RoomSync, ok: &dyn Fn(Option<&str>) -> bool, mut batch: Vec<RoomListDiff>| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            loop {
                for change in batch {
                    if let RoomListDiff::Upsert(room) = change
                        && room.scope.room_id.as_str() == id
                        && ok(room.info.preview.as_deref())
                    {
                        return;
                    }
                }
                assert!(std::time::Instant::now() < deadline, "preview never matched");
                batch = sync.sliding_round().await.unwrap();
            }
        };
        let first = sync.sliding_round().await.unwrap();
        wait_for(&mut sync, &|p| p == Some("ultimo messaggio"), first).await;
        let redacted = sync.sliding_round_after(async {
            room_request(&config, "bob", reqwest::Method::PUT, &format!("rooms/{id}/redact/{last}/t3"), serde_json::json!({})).await;
        }).await.unwrap();
        // The SDK latest event drops the deleted message (it may show the one before it).
        wait_for(&mut sync, &|p| p != Some("ultimo messaggio"), redacted).await;
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_room_list_worker_delivers_on_bounded_background_route() {
    use crate::{
        RoomListDiff,
        room_sync::{RoomListEvent, RoomListWorker},
    };
    let config = fixture();
    runtime().block_on(async {
        room_request(
            &config,
            "alice",
            reqwest::Method::POST,
            "createRoom",
            serde_json::json!({"name": "worker", "visibility": "private"}),
        )
        .await;
    });
    let start = std::time::Instant::now();
    let (worker, mut receiver) =
        RoomListWorker::spawn(move || async move { Ok(login(&config, "alice", 18).await) })
            .unwrap();
    assert!(
        start.elapsed() < std::time::Duration::from_secs(1),
        "startup must not await login or network"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if let Ok(RoomListEvent::Diff(RoomListDiff::Upsert(room))) = receiver.try_recv() {
            assert_eq!(room.name, "worker");
            assert_eq!(room.scope.account_id, AccountId::new(18));
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "worker update deadline"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let stop = std::time::Instant::now();
    worker.shutdown().unwrap();
    assert!(
        stop.elapsed() < std::time::Duration::from_secs(2),
        "shutdown must cancel sync"
    );
}

#[cfg(unix)]
#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_room_list_gui_store_trusted_restore() {
    let config = fixture();
    let root = std::path::Path::new(config["ca"].as_str().unwrap())
        .parent()
        .unwrap();
    let phrase = "disposable GUI passphrase only";
    runtime().block_on(async {
        let session = AccountStore::create(root, AccountId::new(18))
            .unwrap()
            .password_login_with_http(
                HomeserverUrl::parse(config["url"].as_str().unwrap()).unwrap(),
                "@alice:matrix-desktop.test",
                config["alice_password"].as_str().unwrap(),
                phrase,
                http(&config),
            )
            .await
            .unwrap();
        assert_eq!(
            session.whoami().await.unwrap().user_id(),
            "@alice:matrix-desktop.test"
        );
    });
    runtime().block_on(async {
        let session = AccountStore::open(root, AccountId::new(18))
            .unwrap()
            .restore_with_trusted_root(
                phrase,
                &std::fs::read(config["ca"].as_str().unwrap()).unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            session.whoami().await.unwrap().user_id(),
            "@alice:matrix-desktop.test"
        );
    });
}

#[cfg(unix)]
#[test]
#[ignore = "requires the closed disposable GUI profile"]
fn disposable_gui_delivery_exact_transaction_readback() {
    let config = fixture();
    let root = std::path::Path::new(config["ca"].as_str().unwrap())
        .parent()
        .unwrap();
    let output = std::path::Path::new(config["delivery_readback"].as_str().unwrap());
    let evidence: serde_json::Value = serde_json::from_slice(
        &std::fs::read(output.join("delivery-server-readback.json")).unwrap(),
    )
    .unwrap();
    runtime().block_on(async {
        let session = AccountStore::open(root, AccountId::new(18)).unwrap()
            .restore_with_http("disposable GUI passphrase only", http(&config)).await.unwrap();
        let identity = session.whoami().await.unwrap();
        assert_eq!(identity.user_id(), "@alice:matrix-desktop.test");
        let token = session.client.as_ref().unwrap().access_token().unwrap();
        let client = http(&config);
        let room = evidence["room"].as_str().unwrap();
        let event_id = evidence["event"]["event_id"].as_str().unwrap();
        let base = format!("{}_matrix/client/v3/rooms/{room}", config["url"].as_str().unwrap());
        let response = client.get(format!("{base}/event/{event_id}")).bearer_auth(&token)
            .send().await.unwrap().error_for_status().unwrap();
        let event: serde_json::Value = serde_json::from_str(&response.text().await.unwrap()).unwrap();
        assert_eq!(event["event_id"], event_id);
        assert_eq!(event["sender"], identity.user_id());
        assert_eq!(event["type"], "m.room.message");
        assert_eq!(event["content"], evidence["event"]["content"]);
        let tx = event["unsigned"]["transaction_id"].as_str().expect("same-device transaction proof");
        assert!(!tx.is_empty());
        let response = client.put(format!("{base}/send/m.room.message/{tx}"))
            .bearer_auth(&token).header("Content-Type", "application/json")
            .body(event["content"].to_string()).send().await.unwrap().error_for_status().unwrap();
        let replay: serde_json::Value = serde_json::from_str(&response.text().await.unwrap()).unwrap();
        assert_eq!(replay["event_id"], event_id);
        let response = client.get(format!("{base}/messages?dir=b&limit=100")).bearer_auth(&token)
            .send().await.unwrap().error_for_status().unwrap();
        let history: serde_json::Value = serde_json::from_str(&response.text().await.unwrap()).unwrap();
        let matching = history["chunk"].as_array().unwrap().iter()
            .filter(|row| row["content"] == event["content"]).collect::<Vec<_>>();
        assert_eq!(matching.len(), 1);
        assert_eq!(matching[0]["event_id"], event_id);
        std::fs::write(output.join("delivery-transaction-readback.json"), serde_json::to_vec_pretty(
            &serde_json::json!({"room": room, "event_id": event_id, "sender": identity.user_id(),
                "device": identity.device_id(), "transaction_id": tx, "replay_event_id": replay["event_id"],
                "matching_events_after_replay": matching.len()})).unwrap()).unwrap();
    });
}

async fn token_status(config: &serde_json::Value, token: &str) -> u16 {
    http(config)
        .get(format!(
            "{}_matrix/client/v3/account/whoami",
            config["url"].as_str().unwrap()
        ))
        .bearer_auth(token)
        .send()
        .await
        .expect("whoami HTTP response")
        .status()
        .as_u16()
}

#[cfg(unix)]
#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_persistent_session_restores_after_runtime_restart() {
    let config = fixture();
    let root = std::path::Path::new(config["ca"].as_str().unwrap())
        .parent()
        .unwrap();
    let passphrase = "long disposable restore fixture passphrase";
    let (user, device, token, signing_key) = runtime().block_on(async {
        let store = AccountStore::create(root, AccountId::new(117)).unwrap();
        let session = store
            .password_login_with_http(
                HomeserverUrl::parse(config["url"].as_str().unwrap()).unwrap(),
                "@alice:matrix-desktop.test",
                config["alice_password"].as_str().unwrap(),
                passphrase,
                http(&config),
            )
            .await
            .expect("persistent login");
        let identity = session.whoami().await.unwrap();
        (
            identity.user_id().to_owned(),
            identity.device_id().to_owned(),
            session.client.as_ref().unwrap().access_token().unwrap(),
            session
                .client
                .as_ref()
                .unwrap()
                .encryption()
                .get_own_device()
                .await
                .unwrap()
                .expect("own crypto device")
                .ed25519_key()
                .expect("signing key")
                .to_base64(),
        )
    });
    // Dropping the entire runtime closes the SDK pools/tasks, not just the wrapper.
    runtime().block_on(async {
        let store = AccountStore::open(root, AccountId::new(117)).unwrap();
        let session = store
            .restore_with_http(passphrase, http(&config))
            .await
            .expect("restore");
        assert_eq!(session.account_id(), AccountId::new(117));
        let identity = session.whoami().await.unwrap();
        assert!(identity.user_id() == user);
        assert!(identity.device_id() == device);
        assert!(session.client.as_ref().unwrap().access_token().unwrap() == token);
        let restored_key = session
            .client
            .as_ref()
            .unwrap()
            .encryption()
            .get_own_device()
            .await
            .unwrap()
            .expect("restored own crypto device")
            .ed25519_key()
            .expect("restored signing key")
            .to_base64();
        assert!(
            restored_key == signing_key,
            "crypto identity must survive restart"
        );
        assert_eq!(token_status(&config, &token).await, 200);
    });
    for entry in std::fs::read_dir(root.join("account-117")).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            let bytes = std::fs::read(path).unwrap();
            for secret in [
                token.as_str(),
                passphrase,
                config["alice_password"].as_str().unwrap(),
            ] {
                assert!(
                    !bytes.windows(secret.len()).any(|w| w == secret.as_bytes()),
                    "secret on disk"
                );
            }
        }
    }
}

#[cfg(unix)]
#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_persistent_logout_preserves_other_account() {
    let config = fixture();
    let root = std::path::Path::new(config["ca"].as_str().unwrap())
        .parent()
        .unwrap();
    let passphrase = "long disposable account separation passphrase";
    runtime().block_on(async {
        let mut alice = AccountStore::create(root, AccountId::new(117))
            .unwrap()
            .password_login_with_http(
                HomeserverUrl::parse(config["url"].as_str().unwrap()).unwrap(),
                "@alice:matrix-desktop.test",
                config["alice_password"].as_str().unwrap(),
                passphrase,
                http(&config),
            )
            .await
            .unwrap();
        let bob = AccountStore::create(root, AccountId::new(118))
            .unwrap()
            .password_login_with_http(
                HomeserverUrl::parse(config["url"].as_str().unwrap()).unwrap(),
                "@bob:matrix-desktop.test",
                config["bob_password"].as_str().unwrap(),
                passphrase,
                http(&config),
            )
            .await
            .unwrap();
        let token = alice.client.as_ref().unwrap().access_token().unwrap();
        alice.logout().await.expect("persistent logout");
        assert!(
            !root.join("account-117/session.sealed").exists(),
            "logout must remove its durable credential"
        );
        assert!(root.join("account-118/session.sealed").is_file());
        assert_eq!(token_status(&config, &token).await, 401);
        assert!(bob.whoami().await.unwrap().user_id() == "@bob:matrix-desktop.test");
    });
    runtime().block_on(async {
        let alice = AccountStore::open(root, AccountId::new(117))
            .unwrap()
            .restore_with_http(passphrase, http(&config))
            .await;
        assert!(matches!(alice, Err(AuthError::Storage)));
        let bob = AccountStore::open(root, AccountId::new(118))
            .unwrap()
            .restore_with_http(passphrase, http(&config))
            .await
            .unwrap();
        assert!(bob.whoami().await.unwrap().user_id() == "@bob:matrix-desktop.test");
    });
}

#[cfg(unix)]
#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_persistent_restore_fails_closed_after_revocation() {
    let config = fixture();
    let root = std::path::Path::new(config["ca"].as_str().unwrap())
        .parent()
        .unwrap();
    let passphrase = "long disposable revocation fixture passphrase";
    let token = runtime().block_on(async {
        let session = AccountStore::create(root, AccountId::new(117))
            .unwrap()
            .password_login_with_http(
                HomeserverUrl::parse(config["url"].as_str().unwrap()).unwrap(),
                "@alice:matrix-desktop.test",
                config["alice_password"].as_str().unwrap(),
                passphrase,
                http(&config),
            )
            .await
            .unwrap();
        session.client.as_ref().unwrap().access_token().unwrap()
    });
    runtime().block_on(async {
        let sealed = root.join("account-117/session.sealed");
        let before = std::fs::read(&sealed).unwrap();
        let wrong_key = AccountStore::open(root, AccountId::new(117))
            .unwrap()
            .restore("wrong disposable unlock passphrase")
            .await;
        assert!(matches!(wrong_key, Err(AuthError::Storage)));
        assert_eq!(std::fs::read(&sealed).unwrap(), before);
        assert_eq!(token_status(&config, &token).await, 200);
        let response = http(&config)
            .post(format!(
                "{}_matrix/client/v3/logout",
                config["url"].as_str().unwrap()
            ))
            .bearer_auth(&token)
            .header("Content-Type", "application/json")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 200);
        assert_eq!(token_status(&config, &token).await, 401);
        let revoked = AccountStore::open(root, AccountId::new(117))
            .unwrap()
            .restore_with_http(passphrase, http(&config))
            .await;
        assert!(matches!(revoked, Err(AuthError::SessionExpired)));
        assert_eq!(std::fs::read(sealed).unwrap(), before);
    });
}

#[cfg(unix)]
#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_persistent_restore_works_with_homeserver_unreachable() {
    let config = fixture();
    let root = std::path::Path::new(config["ca"].as_str().unwrap())
        .parent()
        .unwrap();
    let passphrase = "long disposable offline fixture passphrase";
    let (user, token) = runtime().block_on(async {
        let session = AccountStore::create(root, AccountId::new(117))
            .unwrap()
            .password_login_with_http(
                HomeserverUrl::parse(config["url"].as_str().unwrap()).unwrap(),
                "@alice:matrix-desktop.test",
                config["alice_password"].as_str().unwrap(),
                passphrase,
                http(&config),
            )
            .await
            .unwrap();
        let identity = session.whoami().await.unwrap();
        (
            identity.user_id().to_owned(),
            session.client.as_ref().unwrap().access_token().unwrap(),
        )
    });
    let pid = config["server_pid"].to_string();
    struct Resume(String);
    impl Drop for Resume {
        fn drop(&mut self) {
            let _ = std::process::Command::new("/usr/bin/kill")
                .args(["-CONT", &self.0])
                .status();
        }
    }
    assert!(
        std::process::Command::new("/usr/bin/kill")
            .args(["-STOP", &pid])
            .status()
            .unwrap()
            .success()
    );
    let _resume = Resume(pid);
    runtime().block_on(async {
        let session = AccountStore::open(root, AccountId::new(117))
            .unwrap()
            .restore_with_http(passphrase, http(&config))
            .await
            .expect("restore must not need the homeserver");
        let client = session.client.as_ref().unwrap();
        assert!(client.access_token().unwrap() == token);
        assert!(client.user_id().unwrap().as_str() == user);
    });
}

#[cfg(unix)]
#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_persistent_room_list_shows_saved_rooms_with_homeserver_unreachable() {
    use crate::{
        RoomListDiff, RoomListEvent,
        room_sync::{RoomListWorker, RoomSync},
    };
    let config = fixture();
    let root = std::path::Path::new(config["ca"].as_str().unwrap())
        .parent()
        .unwrap()
        .to_owned();
    let passphrase = "long disposable saved rooms fixture passphrase";
    runtime().block_on(async {
        let session = AccountStore::create(&root, AccountId::new(119))
            .unwrap()
            .password_login_with_http(
                HomeserverUrl::parse(config["url"].as_str().unwrap()).unwrap(),
                "@alice:matrix-desktop.test",
                config["alice_password"].as_str().unwrap(),
                passphrase,
                http(&config),
            )
            .await
            .unwrap();
        let created = room_request(&config, "alice", reqwest::Method::POST, "createRoom",
            serde_json::json!({"visibility": "private", "name": "saved room"})).await;
        let id = created["room_id"].as_str().unwrap().to_owned();
        room_request(&config, "alice", reqwest::Method::PUT, &format!("rooms/{id}/send/m.room.message/s1"),
            serde_json::json!({"msgtype": "m.text", "body": "last saved message"})).await;
        let mut sync = RoomSync::new(session);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            let seen = sync.sliding_round().await.unwrap().iter().any(|d| matches!(d,
                RoomListDiff::Upsert(r) if r.scope.room_id.as_str() == id && r.info.preview.as_deref() == Some("last saved message")));
            if seen {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "room and preview seen online");
        }
    });
    let pid = config["server_pid"].to_string();
    struct Resume(String);
    impl Drop for Resume {
        fn drop(&mut self) {
            let _ = std::process::Command::new("/usr/bin/kill")
                .args(["-CONT", &self.0])
                .status();
        }
    }
    assert!(
        std::process::Command::new("/usr/bin/kill")
            .args(["-STOP", &pid])
            .status()
            .unwrap()
            .success()
    );
    let _resume = Resume(pid);
    let ca = std::fs::read(config["ca"].as_str().unwrap()).unwrap();
    let (worker, mut receiver) = RoomListWorker::spawn(move || async move {
        AccountStore::open(&root, AccountId::new(119))
            .unwrap()
            .restore_with_trusted_root(passphrase, &ca)
            .await
    })
    .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if let Ok(RoomListEvent::Diff(RoomListDiff::Upsert(room))) = receiver.try_recv() {
            assert_eq!(room.name, "saved room");
            assert_eq!(room.info.preview.as_deref(), Some("last saved message"));
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "saved rooms must not wait for the first sync answer"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    worker.shutdown().unwrap();
}

#[cfg(unix)]
#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_persistent_existing_store_cannot_be_rebound() {
    let config = fixture();
    let root = std::path::Path::new(config["ca"].as_str().unwrap())
        .parent()
        .unwrap();
    let passphrase = "long disposable rebinding fixture passphrase";
    runtime().block_on(async {
        let mut alice = AccountStore::create(root, AccountId::new(117))
            .unwrap()
            .password_login_with_http(
                HomeserverUrl::parse(config["url"].as_str().unwrap()).unwrap(),
                "@alice:matrix-desktop.test",
                config["alice_password"].as_str().unwrap(),
                passphrase,
                http(&config),
            )
            .await
            .unwrap();
        alice.logout().await.unwrap();
    });
    runtime().block_on(async {
        let result = AccountStore::open(root, AccountId::new(117))
            .unwrap()
            .password_login_with_http(
                HomeserverUrl::parse(config["url"].as_str().unwrap()).unwrap(),
                "@bob:matrix-desktop.test",
                config["bob_password"].as_str().unwrap(),
                passphrase,
                http(&config),
            )
            .await;
        assert!(
            matches!(result, Err(AuthError::Storage)),
            "retained crypto store must never be reused by a new login"
        );
        assert!(!root.join("account-117/session.sealed").exists());
    });
}

#[test]
fn public_login_rejects_localparts_before_network() {
    runtime().block_on(async {
        let result = AccountSession::password_login(
            AccountId::new(16),
            HomeserverUrl::parse("https://fixture.invalid").unwrap(),
            "@alice",
            "unused-fixture-password",
        )
        .await;
        assert!(matches!(result, Err(AuthError::InvalidUserId)));
    });
}

#[test]
fn authentication_errors_contain_only_fixed_labels() {
    for (error, label) in [
        (AuthError::Transport, "Transport"),
        (AuthError::InvalidUserId, "InvalidUserId"),
        (AuthError::LoginFailed, "LoginFailed"),
        (AuthError::RateLimited, "RateLimited"),
        (AuthError::CredentialsRejected, "CredentialsRejected"),
        (AuthError::IdentityMismatch, "IdentityMismatch"),
        (AuthError::LoggedOut, "LoggedOut"),
        (AuthError::SessionExpired, "SessionExpired"),
        (AuthError::Storage, "Storage"),
    ] {
        assert_eq!(format!("{error:?}"), label);
    }
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_login_rate_limit_has_operation_deadline() {
    let config = fixture();
    runtime().block_on(async {
        let url = format!("{}_matrix/client/v3/login", config["url"].as_str().unwrap());
        let body = serde_json::json!({"type": "m.login.password", "identifier": {
            "type": "m.id.user", "user": "@alice:matrix-desktop.test"},
            "password": config["alice_password"].as_str().unwrap()})
        .to_string();
        let mut limited = false;
        for _ in 0..12 {
            let response = http(&config)
                .post(&url)
                .header("Content-Type", "application/json")
                .body(body.clone())
                .send()
                .await
                .expect("fixture HTTP response");
            if response.status().as_u16() == 429 {
                limited = true;
                break;
            }
            assert_eq!(response.status().as_u16(), 200);
        }
        assert!(limited, "fixture must actually enforce login rate limit");
        let outcome = tokio::time::timeout(
            std::time::Duration::from_secs(15),
            AccountSession::password_login_with_http(
                AccountId::new(16),
                HomeserverUrl::parse(config["url"].as_str().unwrap()).unwrap(),
                "@alice:matrix-desktop.test",
                config["alice_password"].as_str().unwrap(),
                http(&config),
            ),
        )
        .await;
        assert!(
            matches!(outcome, Ok(Err(AuthError::RateLimited))),
            "a 429 is reported as rate limiting, within the whole-operation deadline"
        );
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_public_login_rejects_untrusted_ca() {
    let config = fixture();
    runtime().block_on(async {
        let result = AccountSession::password_login(
            AccountId::new(16),
            HomeserverUrl::parse(config["url"].as_str().unwrap()).unwrap(),
            "@alice:matrix-desktop.test",
            config["alice_password"].as_str().unwrap(),
        )
        .await;
        assert!(
            matches!(result, Err(AuthError::Transport | AuthError::LoginFailed)),
            "untrusted TLS must not authenticate"
        );
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_logout_timeout_retains_session_for_retry() {
    let config = fixture();
    runtime().block_on(async {
        let mut alice = login(&config, "alice", 16).await;
        let pid = config["server_pid"].as_u64().unwrap().to_string();
        struct ResumeServer(String);
        impl Drop for ResumeServer {
            fn drop(&mut self) {
                let _ = std::process::Command::new("/usr/bin/kill")
                    .args(["-CONT", &self.0])
                    .status();
            }
        }
        assert!(
            std::process::Command::new("/usr/bin/kill")
                .args(["-STOP", &pid])
                .status()
                .unwrap()
                .success()
        );
        let resume = ResumeServer(pid);
        let outcome =
            tokio::time::timeout(std::time::Duration::from_secs(15), alice.logout()).await;
        assert!(
            matches!(outcome, Ok(Err(AuthError::Transport))),
            "logout must have a bounded operation deadline"
        );
        assert!(
            alice.client.is_some(),
            "timeout must not claim local logout success"
        );
        drop(resume);
        // A timed-out request may still reach the server: revocation is uncertain
        // until retry, not proof that the old token remains remotely valid.
        alice.logout().await.expect("retry confirms revocation");
        assert!(matches!(alice.whoami().await, Err(AuthError::LoggedOut)));
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_remotely_revoked_session_can_be_cleared() {
    let config = fixture();
    runtime().block_on(async {
        let mut alice = login(&config, "alice", 16).await;
        let token = alice.client.as_ref().unwrap().access_token().unwrap();
        let response = http(&config)
            .post(format!(
                "{}_matrix/client/v3/logout",
                config["url"].as_str().unwrap()
            ))
            .bearer_auth(&token)
            .header("Content-Type", "application/json")
            .body("{}")
            .send()
            .await
            .expect("external fixture revocation response");
        assert_eq!(response.status().as_u16(), 200);
        assert_eq!(token_status(&config, &token).await, 401);
        assert!(matches!(
            alice.whoami().await,
            Err(AuthError::SessionExpired)
        ));
        alice
            .logout()
            .await
            .expect("already revoked token is safe to clear");
        assert!(matches!(alice.whoami().await, Err(AuthError::LoggedOut)));
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_worker_logout_and_stop_revokes_only_its_session() {
    use crate::room_sync::RoomListWorker;
    let config = fixture();
    let (token_tx, token_rx) = std::sync::mpsc::channel();
    let worker_config = config.clone();
    let (worker, _events) = RoomListWorker::spawn(move || async move {
        let session = login(&worker_config, "alice", 30).await;
        let _ = token_tx.send(session.client.as_ref().unwrap().access_token().unwrap());
        Ok(session)
    })
    .unwrap();
    let token = token_rx
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("worker signed in");
    runtime().block_on(async {
        assert_eq!(token_status(&config, &token).await, 200);
    });
    let control = worker.control();
    control.logout_and_stop();
    let start = std::time::Instant::now();
    while !control.is_done() {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(60),
            "worker ends"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = worker.shutdown();
    runtime().block_on(async {
        assert_eq!(token_status(&config, &token).await, 401);
        for other in ["alice_token", "bob_token"] {
            assert_eq!(
                token_status(&config, config[other].as_str().unwrap()).await,
                200
            );
        }
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_logout_revokes_only_this_session() {
    let config = fixture();
    runtime().block_on(async {
        let mut alice = login(&config, "alice", 16).await;
        let bob = login(&config, "bob", 17).await;
        let alice_token = alice
            .client
            .as_ref()
            .unwrap()
            .access_token()
            .expect("authenticated token");
        assert_eq!(token_status(&config, &alice_token).await, 200);
        alice.logout().await.expect("server logout accepted");
        assert_eq!(token_status(&config, &alice_token).await, 401);
        assert!(matches!(alice.whoami().await, Err(AuthError::LoggedOut)));
        assert_eq!(alice.account_id(), AccountId::new(16));
        assert!(
            bob.whoami()
                .await
                .expect("other account still active")
                .user_id()
                == "@bob:matrix-desktop.test"
        );
        // The independent provisioning session of the SAME user must survive too.
        assert_eq!(
            token_status(&config, config["alice_token"].as_str().unwrap()).await,
            200
        );
        assert_eq!(
            token_status(&config, config["bob_token"].as_str().unwrap()).await,
            200
        );
        alice
            .logout()
            .await
            .expect("repeat logout is locally idempotent");
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_invalid_password_is_typed_rejection() {
    let config = fixture();
    runtime().block_on(async {
        let result = AccountSession::password_login_with_http(
            AccountId::new(16),
            HomeserverUrl::parse(config["url"].as_str().unwrap()).unwrap(),
            "@alice:matrix-desktop.test",
            "incorrect-disposable-fixture-password",
            http(&config),
        )
        .await;
        assert!(matches!(result, Err(AuthError::CredentialsRejected)));
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_password_login_is_confirmed_by_server_whoami() {
    let config = fixture();
    runtime().block_on(async {
        let session = AccountSession::password_login_with_http(
            AccountId::new(16),
            HomeserverUrl::parse(config["url"].as_str().unwrap()).unwrap(),
            "@alice:matrix-desktop.test",
            config["alice_password"].as_str().unwrap(),
            http(&config),
        )
        .await
        .expect("password login accepted");
        assert_eq!(session.account_id(), AccountId::new(16));
        let identity = session.whoami().await.expect("server whoami accepted");
        assert!(identity.user_id() == "@alice:matrix-desktop.test");
        assert!(!identity.device_id().is_empty());
    });
}

#[test]
fn poll_start_content_is_msc3381_with_ids_kind_and_selections() {
    use matrix_sdk::ruma::events::AnyMessageLikeEventContent;
    let draft = matrix_domain::PollDraft {
        question: " Dove? ".into(),
        answers: vec![" Mare ".into(), "Monti".into(), "Lago".into()],
        multiple: true,
        disclosed: true,
    };
    let content = AnyMessageLikeEventContent::from(crate::sending::poll_start(&draft));
    let json = serde_json::to_value(&content).unwrap();
    let start = &json["org.matrix.msc3381.poll.start"];
    assert_eq!(start["kind"], "org.matrix.msc3381.poll.disclosed");
    assert_eq!(start["max_selections"], 3);
    assert_eq!(start["question"]["org.matrix.msc1767.text"], "Dove?");
    assert_eq!(start["answers"][0]["id"], "1");
    assert_eq!(start["answers"][2]["id"], "3");
    assert_eq!(start["answers"][0]["org.matrix.msc1767.text"], "Mare");
    assert_eq!(json["org.matrix.msc1767.text"], "Dove?\n1. Mare\n2. Monti\n3. Lago");
    let single = crate::sending::poll_start(&matrix_domain::PollDraft { multiple: false, disclosed: false, ..draft });
    let json = serde_json::to_value(&single).unwrap();
    assert_eq!(json["org.matrix.msc3381.poll.start"]["kind"], "org.matrix.msc3381.poll.undisclosed");
    assert_eq!(json["org.matrix.msc3381.poll.start"]["max_selections"], 1);
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_poll_send_vote_end_and_limits() {
    use crate::{
        operations::{Operation, OperationError, OperationRequest},
        room_sync::RoomSync,
        sending::{SendError, SendRequest},
    };
    use matrix_domain::{EventId, PollDraft, RoomId, RoomScope, TransactionId};
    let config = fixture();
    runtime().block_on(async {
        let room = room_request(&config, "alice", reqwest::Method::POST, "createRoom",
            serde_json::json!({"name":"poll","visibility":"private","invite":["@bob:matrix-desktop.test"]})).await["room_id"].as_str().unwrap().to_owned();
        room_request(&config, "bob", reqwest::Method::POST, &format!("rooms/{room}/join"), serde_json::json!({})).await;
        let foreign = room_request(&config, "bob", reqwest::Method::PUT, &format!("rooms/{room}/send/org.matrix.msc3381.poll.start/bobpoll"),
            serde_json::json!({"org.matrix.msc3381.poll.start":{"kind":"org.matrix.msc3381.poll.disclosed","max_selections":1,
              "question":{"org.matrix.msc1767.text":"Altro?"},
              "answers":[{"id":"1","org.matrix.msc1767.text":"a"},{"id":"2","org.matrix.msc1767.text":"b"}]},
              "org.matrix.msc1767.text":"Altro?"})).await["event_id"].as_str().unwrap().to_owned();
        let mut sync = RoomSync::new(login(&config, "alice", 61).await);
        sync.sliding_round().await.unwrap();
        let scope = RoomScope { account_id: AccountId::new(61), room_id: RoomId::new(&room) };
        let draft = PollDraft { question: "Dove?".into(), answers: vec!["Mare".into(), "Monti".into(), "Lago".into()], multiple: true, disclosed: false };
        let send = |poll| SendRequest { sticker: None, scope: scope.clone(), transaction_id: TransactionId::new("p61-poll"), body: String::new(), attachment: None, poll, mentions: Vec::new() };
        let invalid = PollDraft { answers: vec!["solo".into()], ..draft.clone() };
        assert_eq!(sync.send_text(&send(Some(invalid))).await, Err(SendError::InvalidInput));
        let start = sync.send_text(&send(Some(draft))).await.expect("poll start accepted");
        let get = |id: String| { let (config, room) = (config.clone(), room.clone()); async move {
            room_request(&config, "alice", reqwest::Method::GET, &format!("rooms/{room}/event/{id}"), serde_json::json!({})).await } };
        let event = get(start.as_str().to_owned()).await;
        assert_eq!(event["type"], "org.matrix.msc3381.poll.start");
        let block = &event["content"]["org.matrix.msc3381.poll.start"];
        assert_eq!(block["kind"], "org.matrix.msc3381.poll.undisclosed");
        assert_eq!(block["max_selections"], 3);
        assert_eq!(block["answers"][1]["id"], "2");
        let op = |tx: &str, target: &EventId, operation| OperationRequest { scope: scope.clone(), transaction_id: TransactionId::new(tx), target: target.clone(), operation };
        let vote = sync.operate(&op("p61-vote", &start, Operation::Vote { answers: vec!["1".into(), "3".into()] })).await.expect("vote accepted");
        let event = get(vote.as_str().to_owned()).await;
        assert_eq!(event["type"], "org.matrix.msc3381.poll.response");
        assert_eq!(event["content"]["m.relates_to"]["rel_type"], "m.reference");
        assert_eq!(event["content"]["m.relates_to"]["event_id"], start.as_str());
        assert_eq!(event["content"]["org.matrix.msc3381.poll.response"]["answers"], serde_json::json!(["1", "3"]));
        let too_many = Operation::Vote { answers: (0..21).map(|n| n.to_string()).collect() };
        assert_eq!(sync.operate(&op("p61-many", &start, too_many)).await, Err(OperationError::InvalidInput));
        let too_long = Operation::Vote { answers: vec!["x".repeat(341)] };
        assert_eq!(sync.operate(&op("p61-long", &start, too_long)).await, Err(OperationError::InvalidInput));
        let bobs = EventId::new(&foreign);
        assert_eq!(sync.operate(&op("p61-foreign", &bobs, Operation::EndPoll)).await, Err(OperationError::Forbidden));
        let end = sync.operate(&op("p61-end", &start, Operation::EndPoll)).await.expect("end accepted");
        let event = get(end.as_str().to_owned()).await;
        assert_eq!(event["type"], "org.matrix.msc3381.poll.end");
        assert_eq!(event["content"]["m.relates_to"]["rel_type"], "m.reference");
        assert_eq!(event["content"]["m.relates_to"]["event_id"], start.as_str());
        assert_eq!(event["content"]["org.matrix.msc1767.text"], "Sondaggio chiuso");
    });
}

#[test]
fn bare_localpart_matches_whoami_of_any_server_name() {
    use super::is_same_user;
    // Server name (mecomsrl.com) differs from the host (matrix.mecomsrl.com): the localpart alone is what we know.
    assert!(is_same_user("tmatrix", "@tmatrix:mecomsrl.com"));
    assert!(is_same_user("TMatrix", "@tmatrix:mecomsrl.com"));
    assert!(!is_same_user("tmatrix", "@other:mecomsrl.com"));
    assert!(is_same_user("@tmatrix:mecomsrl.com", "@tmatrix:mecomsrl.com"));
    assert!(!is_same_user("@tmatrix:matrix.mecomsrl.com", "@tmatrix:mecomsrl.com"));
    assert!(super::check_login_name("tmatrix").is_ok());
    assert!(super::check_login_name("@tmatrix").is_err());
    assert!(super::check_login_name("").is_err());
}

/// A plain-HTTP loopback homeserver answering login, versions and whoami; the receiver gets the login body.
async fn plain_homeserver(logouts: Option<std::sync::Arc<std::sync::atomic::AtomicUsize>>) -> (String, tokio::sync::oneshot::Receiver<String>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut tx = Some(tx);
    tokio::spawn(async move {
        loop {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let text = loop {
                let mut chunk = [0u8; 4096];
                let n = s.read(&mut chunk).await.unwrap_or(0);
                buf.extend_from_slice(&chunk[..n]);
                let t = String::from_utf8_lossy(&buf).to_string();
                let Some(i) = t.find("\r\n\r\n") else {
                    if n == 0 { break t } else { continue }
                };
                let len = t[..i].to_lowercase().lines()
                    .find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse().unwrap()))
                    .unwrap_or(0usize);
                if buf.len() >= i + 4 + len || n == 0 { break t }
            };
            if text.starts_with("POST /_matrix/client/v3/logout ") {
                if let Some(logouts) = &logouts { logouts.fetch_add(1, std::sync::atomic::Ordering::SeqCst); }
            }
            // Typed host is 127.0.0.1; the server_name is another one.
            let body = if text.contains("/login") {
                if let Some(tx) = tx.take() {
                    let _ = tx.send(text.split("\r\n\r\n").nth(1).unwrap_or("").to_owned());
                }
                r#"{"user_id":"@meska:me.comsrl.com","access_token":"t","device_id":"D"}"#
            } else if text.contains("versions") {
                r#"{"versions":["v1.11"]}"#
            } else if text.contains("whoami") {
                r#"{"user_id":"@meska:me.comsrl.com","device_id":"D"}"#
            } else {
                "{}"
            };
            let reply = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = s.write_all(reply.as_bytes()).await;
            let _ = s.shutdown().await;
        }
    });
    (url, rx)
}

#[test]
fn bare_localpart_goes_to_login_as_typed_and_server_completes_it() {
    runtime().block_on(async {
        let (url, rx) = plain_homeserver(None).await;
        let session = AccountSession::password_login(
            AccountId::new(16),
            HomeserverUrl::parse(&url).unwrap(),
            "meska",
            "unused-fixture-password",
        )
        .await
        .expect("login");
        let body: serde_json::Value = serde_json::from_str(&rx.await.unwrap()).unwrap();
        assert_eq!(body["identifier"]["type"], "m.id.user");
        assert_eq!(body["identifier"]["user"], "meska");
        assert_eq!(session.whoami().await.unwrap().user_id(), "@meska:me.comsrl.com");
    });
}

#[cfg(unix)]
#[test]
fn poster_logout_waits_for_decoder_before_single_remote_revocation() {
    use std::{os::unix::fs::DirBuilderExt, sync::{Arc, atomic::{AtomicUsize, Ordering}}};
    let root = std::env::current_exe().unwrap().parent().unwrap().join(format!("poster-logout-real-{}", std::process::id()));
    std::fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    runtime().block_on(async {
        let count = Arc::new(AtomicUsize::new(0));
        let (url, _) = plain_homeserver(Some(count.clone())).await;
        let mut session = AccountSession::password_login(AccountId::new(19), HomeserverUrl::parse(&url).unwrap(), "meska", "fixture").await.unwrap();
        let store = AccountStore::create(&root, AccountId::new(19)).unwrap();
        std::fs::write(store.path.join("session.sealed"), b"fixture").unwrap();
        std::fs::write(store.path.join("cache.db"), b"fixture").unwrap();
        let (dir, lock, gate) = store.poster_context().unwrap();
        let poster = dir.join("active.mp4");
        std::fs::write(&poster, b"active").unwrap();
        let active = gate.decoding.lock().await;
        session.store = Some(store);
        let logout = session.logout();
        tokio::pin!(logout);
        assert!(tokio::time::timeout(std::time::Duration::from_millis(100), &mut logout).await.is_err());
        assert_eq!(count.load(Ordering::SeqCst), 0);
        assert_eq!(std::fs::read(&poster).unwrap(), b"active");
        assert!(!gate.enabled.load(Ordering::Acquire));
        let queued_gate = gate.clone();
        let queued = tokio::task::spawn_blocking(move || {
            let _guard = queued_gate.decoding.blocking_lock();
            queued_gate.enabled.load(Ordering::Acquire)
        });
        drop(active);
        logout.await.unwrap();
        assert!(!queued.await.unwrap());
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert!(!root.join("account-19/session.sealed").exists());
        assert!(!root.join("account-19/cache.db").exists());
        assert!(!poster.exists());
        drop(lock);
    });
    std::fs::remove_dir_all(&root).unwrap();
}

#[cfg(unix)]
#[test]
fn stored_login_on_typed_loopback_http_restores_over_plain_http() {
    use std::os::unix::fs::DirBuilderExt;
    let root = std::env::current_exe().unwrap().parent().unwrap().join(format!("loopback-http-{}", std::process::id()));
    std::fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    let passphrase = "long disposable loopback fixture passphrase";
    runtime().block_on(async {
        let (url, _login) = plain_homeserver(None).await;
        let session = AccountStore::create(&root, AccountId::new(19))
            .unwrap()
            .password_login(HomeserverUrl::parse(&url).unwrap(), "@meska:me.comsrl.com", "unused-fixture-password", passphrase)
            .await
            .expect("login");
        drop(session);
        // `restore` keeps a saved login when the server is unreachable: whoami is what proves plain HTTP went through.
        let restored = AccountStore::open(&root, AccountId::new(19)).unwrap().restore(passphrase).await.expect("restore");
        assert_eq!(restored.whoami().await.unwrap().user_id(), "@meska:me.comsrl.com");
    });
    std::fs::remove_dir_all(&root).unwrap();
}

/// A homeserver that answers the login request with 429 M_LIMIT_EXCEEDED and a long Retry-After (like Tuwunel after failed logins).
async fn rate_limited_homeserver() -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut chunk = [0u8; 4096];
            let n = s.read(&mut chunk).await.unwrap_or(0);
            let (status, body) = if String::from_utf8_lossy(&chunk[..n]).contains("/login") {
                (429, r#"{"errcode":"M_LIMIT_EXCEEDED","error":"Too many requests","retry_after_ms":30000}"#)
            } else {
                (200, r#"{"versions":["v1.11"]}"#)
            };
            let reply = format!("HTTP/1.1 {status} X\r\ncontent-type: application/json\r\nretry-after: 30\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            let _ = s.write_all(reply.as_bytes()).await;
            let _ = s.shutdown().await;
        }
    });
    url
}

#[test]
fn login_429_is_rate_limited_not_a_transport_failure() {
    runtime().block_on(async {
        let url = rate_limited_homeserver().await;
        let plain = AccountSession::password_login(AccountId::new(30), HomeserverUrl::parse(&url).unwrap(), "@alice:example.org", "pw").await;
        assert!(matches!(plain, Err(AuthError::RateLimited)));
        let root = std::env::temp_dir().join(format!("gnobbi-429-{}", std::process::id()));
        crate::fsx::create_private_dir(&root).unwrap();
        let durable = AccountStore::create(&root, AccountId::new(31))
            .unwrap()
            .password_login(HomeserverUrl::parse(&url).unwrap(), "@alice:example.org", "pw", "a passphrase of 16+ chars")
            .await;
        let _ = std::fs::remove_dir_all(&root);
        assert!(matches!(durable, Err(AuthError::RateLimited)));
    });
}
