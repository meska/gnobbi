use matrix_desktop::{DemoHistory, LiveOperations};
use matrix_domain::{
    AccountId, EventId, RoomId, RoomScope, ScopedTimelineId, TimelineId, TransactionId,
};
use matrix_engine::{
    history::HistoryEvent,
    operations::{
        MessageDetails, MessagePermissions, Operation, OperationCommand, OperationResult,
    },
};

#[test]
fn edited_body_copy_does_not_include_status_annotation() {
    let (mut rows, mut actions) = fixture();
    ack(
        &mut actions,
        Operation::Edit {
            body: "edited".into(),
        },
        "$edit",
    );
    rows.project_operations(actions.confirmed());
    assert_eq!(rows.events()[0].text, "edited");
    assert!(rows.events()[0].time.ends_with(" · edited"));
}

#[test]
fn acknowledged_redaction_keeps_placeholder_at_same_identity() {
    let (mut rows, mut actions) = fixture();
    ack(&mut actions, Operation::Redact, "$redaction");
    rows.project_operations(actions.confirmed());
    assert_eq!(rows.events().len(), 1);
    assert_eq!(rows.events()[0].text, "[Message deleted]");
    assert_eq!(
        rows.events()[0].id.id,
        TimelineId::Server(EventId::new("$first"))
    );
}

#[test]
fn an_acknowledged_reaction_changes_no_row_the_timeline_shows_it() {
    let (mut rows, mut actions) = fixture();
    ack(
        &mut actions,
        Operation::React { key: "+1".into() },
        "$reaction",
    );
    rows.project_operations(actions.confirmed());
    rows.project_operations(actions.confirmed());
    assert_eq!(rows.events().len(), 1);
    assert_eq!(rows.events()[0].text, "old");
    // The pill comes from the server's reactions (`DemoEvent::reactions`), not from the acknowledgement.
    assert_eq!(rows.events()[0].annotation, "");
    assert!(rows.events()[0].reactions.is_empty());
}

#[test]
fn acknowledged_reply_adds_one_identified_bubble() {
    let (mut rows, mut actions) = fixture();
    ack(
        &mut actions,
        Operation::Reply {
            body: "reply".into(),
        },
        "$reply",
    );
    rows.project_operations(actions.confirmed());
    rows.project_operations(actions.confirmed());
    assert_eq!(rows.events().len(), 2);
    assert_eq!(rows.events()[1].text, "reply");
    assert!(rows.events()[1].time.contains("Reply"));
    assert_eq!(
        rows.events()[1].id.id,
        TimelineId::Server(EventId::new("$reply"))
    );
}

fn fixture() -> (DemoHistory, LiveOperations) {
    let scope = RoomScope {
        account_id: AccountId::new(21),
        room_id: RoomId::new("!room:test"),
    };
    let mut rows = DemoHistory::new(scope.clone(), 0);
    rows.prepend_server(vec![HistoryEvent {
        forwarded: false,
        poll: None, location: None,
        redacted: false,
        event_id: EventId::new("$first"),
        body: "old".into(),
        outgoing: true,
        timestamp_ms: 0,
        sender: matrix_engine::history::HistorySender::new("@peer:test", None),
        video: None,
        audio: None,
        styles: Vec::new(), mentions: Vec::new(), highlighted: false,
        thread: None, thread_root: None, reply_to: None,
        status: false, status_row: None,
        reactions: Vec::new(), utd: false,
        attachment_name: None,
        attachment_size: None, media: None,
    }]);
    let mut actions = LiveOperations::default();
    actions.select(ScopedTimelineId {
        scope,
        id: TimelineId::Server(EventId::new("$first")),
    });
    let Some(OperationCommand::Inspect { tag, target }) = actions.take_command() else {
        panic!("inspect");
    };
    actions.apply(OperationResult::Inspected {
        tag,
        target,
        details: Ok(MessageDetails {
            body: "old".into(),
            permissions: MessagePermissions {
                edit: true,
                reply: true,
                react: true,
                redact: true,
                forward: false,
            },
        }),
    });
    (rows, actions)
}
fn ack(actions: &mut LiveOperations, operation: Operation, event: &str) {
    assert!(actions.submit(operation, TransactionId::new(event)));
    let Some(OperationCommand::Apply(request)) = actions.take_command() else {
        panic!("apply");
    };
    assert!(actions.apply(OperationResult::Applied {
        request,
        result: Ok(EventId::new(event))
    }));
}

#[test]
fn acknowledged_edit_replaces_bubble_without_duplication_or_cross_room_change() {
    let scope = RoomScope {
        account_id: AccountId::new(21),
        room_id: RoomId::new("!room:test"),
    };
    let mut rows = DemoHistory::new(scope.clone(), 0);
    rows.prepend_server(vec![HistoryEvent {
        forwarded: false,
        poll: None, location: None,
        redacted: false,
        event_id: EventId::new("$first"),
        body: "old".into(),
        outgoing: true,
        timestamp_ms: 0,
        sender: matrix_engine::history::HistorySender::new("@peer:test", None),
        video: None,
        audio: None,
        styles: Vec::new(), mentions: Vec::new(), highlighted: false,
        thread: None, thread_root: None, reply_to: None,
        status: false, status_row: None,
        reactions: Vec::new(), utd: false,
        attachment_name: None,
        attachment_size: None, media: None,
    }]);
    let mut actions = LiveOperations::default();
    actions.select(ScopedTimelineId {
        scope: scope.clone(),
        id: TimelineId::Server(EventId::new("$first")),
    });
    let Some(OperationCommand::Inspect { tag, target }) = actions.take_command() else {
        panic!("inspect");
    };
    actions.apply(OperationResult::Inspected {
        tag,
        target,
        details: Ok(MessageDetails {
            body: "old".into(),
            permissions: MessagePermissions {
                edit: true,
                ..Default::default()
            },
        }),
    });
    assert!(actions.submit(
        Operation::Edit {
            body: "edited".into()
        },
        TransactionId::new("edit")
    ));
    let Some(OperationCommand::Apply(request)) = actions.take_command() else {
        panic!("apply");
    };
    actions.apply(OperationResult::Applied {
        request,
        result: Ok(EventId::new("$edit")),
    });
    rows.project_operations(actions.confirmed());
    rows.project_operations(actions.confirmed());
    assert_eq!(rows.events().len(), 1);
    assert_eq!(rows.events()[0].text, "edited");
    assert_eq!(
        rows.events()[0].id.id,
        TimelineId::Server(EventId::new("$first"))
    );
    let other_scope = RoomScope {
        account_id: AccountId::new(22),
        ..scope
    };
    let mut other = DemoHistory::new(other_scope, 0);
    other.prepend_server(vec![HistoryEvent {
        forwarded: false,
        poll: None, location: None,
        redacted: false,
        event_id: EventId::new("$first"),
        body: "other".into(),
        outgoing: true,
        timestamp_ms: 0,
        sender: matrix_engine::history::HistorySender::new("@peer:test", None),
        video: None,
        audio: None,
        styles: Vec::new(), mentions: Vec::new(), highlighted: false,
        thread: None, thread_root: None, reply_to: None,
        status: false, status_row: None,
        reactions: Vec::new(), utd: false,
        attachment_name: None,
        attachment_size: None, media: None,
    }]);
    other.project_operations(actions.confirmed());
    assert_eq!(other.events()[0].text, "other");
}

#[test]
fn refresh_server_keeps_edited_suffix_on_local_clock_time() {
    let (mut rows, mut actions) = fixture();
    ack(&mut actions, Operation::Edit { body: "edited".into() }, "$edit");
    rows.project_operations(actions.confirmed());
    let ts = 1_784_158_200_000;
    rows.refresh_server(vec![HistoryEvent {
        forwarded: false,
        poll: None, location: None,
        redacted: false,
        event_id: EventId::new("$first"),
        body: "edited".into(),
        outgoing: true,
        timestamp_ms: ts,
        sender: matrix_engine::history::HistorySender::new("@peer:test", None),
        video: None,
        audio: None,
        styles: Vec::new(), mentions: Vec::new(), highlighted: false,
        thread: None,
        thread_root: None, reply_to: None,
        status: false, status_row: None,
        reactions: Vec::new(), utd: false,
        attachment_name: None,
        attachment_size: None, media: None,
    }]);
    let expected = format!("{} · edited", matrix_desktop::time_fmt::clock_time(ts));
    assert_eq!(rows.events()[0].time, expected);
}
