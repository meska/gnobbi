use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Instant;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn activity_sync() -> RoomSync {
    let mut sync = RoomSync::new(AccountSession {
        account_id: matrix_domain::AccountId::new(55),
        client: None,
        store: None,
    });
    let scope = RoomScope {
        account_id: matrix_domain::AccountId::new(55),
        room_id: RoomId::new("!activity:test"),
    };
    sync.previous.insert(
        scope.room_id.as_str().to_owned(),
        RoomSummary {
            scope,
            name: String::new(),
            unread: 0,
            info: Default::default(),
        },
    );
    sync
}

#[test]
fn repeated_timeline_head_does_not_repeat_activity() {
    let mut sync = activity_sync();
    let update = || {
        vec![(
            "!activity:test".to_owned(),
            matrix_domain::EventId::new("$one"),
        )]
    };
    assert_eq!(sync.timeline_activity(update()).len(), 1);
    assert!(
        sync.timeline_activity(update()).is_empty(),
        "duplicate sync delivery must be idempotent"
    );
}

#[test]
fn departed_room_retires_timeline_head() {
    let mut sync = activity_sync();
    let update = || {
        vec![(
            "!activity:test".to_owned(),
            matrix_domain::EventId::new("$one"),
        )]
    };
    assert_eq!(sync.timeline_activity(update()).len(), 1);
    let joined = sync.previous.clone();
    sync.previous.clear();
    assert!(sync.timeline_activity(update()).is_empty());
    assert!(
        sync.timeline_heads.is_empty(),
        "departed rooms must not accumulate heads"
    );
    sync.previous = joined;
    assert_eq!(
        sync.timeline_activity(update()).len(),
        1,
        "rejoined room must invalidate again"
    );
}

#[test]
fn timeline_activity_uses_only_current_account_joined_rooms() {
    let mut sync = activity_sync();
    let scopes = sync.timeline_activity(vec![
        ("!activity:test".into(), matrix_domain::EventId::new("$one")),
        ("!foreign:test".into(), matrix_domain::EventId::new("$two")),
    ]);
    assert_eq!(
        scopes,
        vec![RoomScope {
            account_id: matrix_domain::AccountId::new(55),
            room_id: RoomId::new("!activity:test"),
        }]
    );
    assert_eq!(sync.timeline_heads.len(), 1);
    assert!(sync.timeline_activity(Vec::new()).is_empty());
    let new = sync.timeline_activity(vec![(
        "!activity:test".into(),
        matrix_domain::EventId::new("$three"),
    )]);
    assert_eq!(
        new, scopes,
        "new tail invalidates even with unchanged summary"
    );
    let mut other = activity_sync();
    other.previous.values_mut().next().unwrap().scope.account_id =
        matrix_domain::AccountId::new(56);
    let scopes = other.timeline_activity(vec![(
        "!activity:test".into(),
        matrix_domain::EventId::new("$one"),
    )]);
    assert_eq!(
        scopes[0].account_id,
        matrix_domain::AccountId::new(56),
        "heads are owned by one session, not shared across accounts"
    );
}

#[test]
fn closed_activity_route_returns_unsent_scope() {
    runtime().block_on(async {
        let (mut sender, receiver) = crate::bounded(std::num::NonZeroUsize::new(1).unwrap());
        drop(receiver);
        let scope = activity_sync().previous.values().next().unwrap().scope.clone();
        let result = sender.send(RoomListEvent::TimelineActivity(scope.clone())).await;
        assert!(matches!(result, Err(crate::TrySendError::Closed(RoomListEvent::TimelineActivity(actual))) if actual == scope));
    });
}

#[test]
fn shutdown_reports_unconfirmed_media_accepted_before_login_finishes() {
    let (mut worker, _status) = RoomListWorker::spawn(|| {
        std::future::pending::<Result<AccountSession, crate::auth::AuthError>>()
    })
    .unwrap();
    let (mut commands, _results) = worker.take_media_route().unwrap();
    assert!(
        commands
            .try_send(crate::media::MediaCommand::Send {
                scope: RoomScope {
                    account_id: matrix_domain::AccountId::new(26),
                    room_id: RoomId::new("!media:test")
                },
                transaction: matrix_domain::TransactionId::new("p026-unstarted"),
                bytes: vec![1],
            })
            .is_ok()
    );
    assert_eq!(worker.shutdown(), Err(ShutdownError::WriteUnconfirmed));
}

#[test]
fn shutdown_interrupts_the_maximum_reconnect_delay() {
    runtime().block_on(async {
        let stop = Arc::new(AtomicBool::new(false));
        let signal = stop.clone();
        let mut retry = crate::reconnect::Backoff::new(22);
        for _ in 0..100 {
            retry.next_delay();
        }
        let delay = retry.next_delay();
        assert!(delay >= Duration::from_secs(15));
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            signal.store(true, Ordering::Release);
        });
        let start = Instant::now();
        assert!(
            until_stopped(&stop, tokio::time::sleep(delay))
                .await
                .is_none()
        );
        assert!(start.elapsed() < Duration::from_millis(500));
    });
}

#[test]
fn shutdown_interrupts_a_full_status_route_without_dropping_accepted_items() {
    runtime().block_on(async {
        let (mut sender, mut receiver) = crate::bounded(std::num::NonZeroUsize::new(1).unwrap());
        sender.send(22).await.unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let signal = stop.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            signal.store(true, Ordering::Release);
        });
        let start = Instant::now();
        assert!(until_stopped(&stop, sender.send(23)).await.is_none());
        assert!(start.elapsed() < Duration::from_millis(500));
        assert_eq!(receiver.recv().await, Some(22));
        drop(sender);
        assert_eq!(receiver.recv().await, None);
    });
}

#[test]
fn shutdown_receive_closes_intake_before_draining_with_a_live_producer() {
    runtime().block_on(async {
        let stop = AtomicBool::new(true);
        let (mut sender, mut receiver) = crate::bounded(std::num::NonZeroUsize::new(2).unwrap());
        sender.send(22).await.unwrap();
        assert_eq!(shutdown_receive(&stop, &mut receiver).await, Some(22));
        assert_eq!(sender.send(23).await, Err(crate::TrySendError::Closed(23)));
        assert_eq!(shutdown_receive(&stop, &mut receiver).await, None);
    });
}

#[test]
fn room_label_prefers_the_computed_name_and_uses_the_id_last() {
    use matrix_sdk::RoomDisplayName as N;
    let id = "!AHaFoh:example.org";
    assert_eq!(room_label(Some(N::Named("Team".into())), id, false), "Team");
    assert_eq!(
        room_label(Some(N::Aliased("#team:example.org".into())), id, false),
        "#team:example.org"
    );
    assert_eq!(
        room_label(Some(N::Calculated("Anna, Luca".into())), id, false),
        "Anna, Luca"
    );
    assert_eq!(room_label(Some(N::EmptyWas("Anna".into())), id, false), "Anna");
    assert_eq!(room_label(Some(N::Empty), id, false), "Stanza vuota");
    assert_eq!(room_label(None, id, false), id);
    assert_eq!(room_label(Some(N::Empty), id, true), id, "a request has no name yet: the id, never «Stanza vuota»");
}

fn label_of(json: serde_json::Value) -> String {
    message_label(&serde_json::from_value::<MessageType>(json).unwrap())
}

#[test]
fn marcos_event_has_no_mxc_the_pill_was_a_reaction_key() {
    // The event of the report, verbatim: nothing in it is media, the row text is the body untouched.
    let event = serde_json::json!({"body":"can you write in chat with a S pen","msgtype":"m.text","m.mentions":{}});
    assert_eq!(label_of(event), "can you write in chat with a S pen");
    // What carried an mxc:// on that row is a custom-emoji reaction (MSC4027): the engine hands its key on as is
    // (it is the key to take the reaction back with) and the pill, not the text, must hide it (desktop `reactions.rs`).
    let uri = "mxc://matrix.org/TgDWlYkloVkZul";
    let rs = crate::history::aggregate_reactions(vec![(uri.into(), vec![("@me:x".into(), false)])], "@me:x");
    assert_eq!((rs[0].key.as_str(), rs[0].count, rs[0].mine), (uri, 1, true));
}

#[test]
fn non_text_message_types_get_real_labels() {
    let table = [
        (
            serde_json::json!({"msgtype":"m.video","body":"clip.mp4","filename":"clip.mp4","url":"mxc://t/v",
                "info":{"size":307200,"duration":12000,"mimetype":"video/mp4"},
                "com.beeper.disappearing_timer":{"type":"after_read","timer":60000}}),
            "Video · 0:12 · 300 KB",
        ),
        (
            serde_json::json!({"msgtype":"m.video","body":"v","url":"mxc://t/v"}),
            "Video",
        ),
        (
            serde_json::json!({"msgtype":"m.audio","body":"a.ogg","url":"mxc://t/a","org.matrix.msc3245.voice":{}}),
            "Voice message",
        ),
        (
            serde_json::json!({"msgtype":"m.audio","body":"a.mp3","url":"mxc://t/a"}),
            "Audio",
        ),
        (
            serde_json::json!({"msgtype":"m.audio","body":"a.ogg","url":"mxc://t/a","info":{"duration":75000},"org.matrix.msc3245.voice":{}}),
            "Voice message · 1:15",
        ),
        (
            serde_json::json!({"msgtype":"m.audio","body":"a.mp3","url":"mxc://t/a","info":{"duration":12000}}),
            "Audio · 0:12",
        ),
        (
            serde_json::json!({"msgtype":"m.file","body":"r.pdf","filename":"relazione.pdf","url":"mxc://t/f","info":{"size":2097152}}),
            "File · relazione.pdf · 2.0 MB",
        ),
        (
            serde_json::json!({"msgtype":"m.file","body":"r.pdf","url":"mxc://t/f"}),
            "File · r.pdf",
        ),
        (
            serde_json::json!({"msgtype":"m.location","body":"qui","geo_uri":"geo:1,2"}),
            "Location",
        ),
        (serde_json::json!({"msgtype":"m.foo","body":"x"}), "m.foo"),
        (
            serde_json::json!({"msgtype":"m.text","body":""}),
            "Message without text",
        ),
        // Blank is empty: a body of spaces or line breaks is a bubble with nothing in it.
        (serde_json::json!({"msgtype":"m.text","body":" \n\u{a0} "}), "Message without text"),
        (serde_json::json!({"msgtype":"m.emote","body":"  "}), "Message without text"),
        (
            serde_json::json!({"msgtype":"m.text","body":"ciao"}),
            "ciao",
        ),
    ];
    for (json, expected) in table {
        let label = label_of(json.clone());
        assert_eq!(label, expected, "{json}");
        assert!(!label.contains("supporto non disponibile"));
    }
}

#[test]
fn video_info_is_a_typed_value_for_every_combination() {
    use matrix_sdk::ruma::events::room::MediaSource;
    let video = |info: serde_json::Value| {
        let mut json = serde_json::json!({"msgtype":"m.video","body":"c.mp4","url":"mxc://t/v"});
        if !info.is_null() {
            json["info"] = info;
        }
        match serde_json::from_value::<MessageType>(json).unwrap() {
            MessageType::Video(v) => video_info(&v),
            _ => unreachable!(),
        }
    };
    let all = video(serde_json::json!({"size":307200,"duration":12000,
        "thumbnail_url":"mxc://t/th","thumbnail_info":{"mimetype":"image/jpeg"}}));
    assert_eq!(all.duration_ms, Some(12000));
    assert_eq!(all.size, Some(307200));
    assert!(matches!(all.thumbnail, Some(MediaSource::Plain(u)) if u.as_str() == "mxc://t/th"));
    let bare = video(serde_json::json!({"size":10}));
    assert_eq!(
        (bare.duration_ms, bare.size, bare.thumbnail.is_none()),
        (None, Some(10), true)
    );
    let no_size = video(serde_json::json!({"duration":500}));
    assert_eq!((no_size.duration_ms, no_size.size), (Some(500), None));
    let none = video(serde_json::Value::Null);
    assert_eq!(
        (none.duration_ms, none.size, none.thumbnail.is_none()),
        (None, None, true)
    );
}

#[test]
fn video_info_table_gives_the_values_the_bubble_shows() {
    // (info, duration_ms, size, has_thumbnail, row label)
    let table = [
        (
            serde_json::json!({"size":307200,"duration":75000,"thumbnail_url":"mxc://t/th",
                "thumbnail_info":{"mimetype":"image/jpeg"}}),
            Some(75000),
            Some(307200),
            true,
            "Video · 1:15 · 300 KB",
        ),
        (
            serde_json::json!({"size":3145728,"duration":12000}),
            Some(12000),
            Some(3145728),
            false,
            "Video · 0:12 · 3.0 MB",
        ),
        (
            serde_json::json!({"size":10,"thumbnail_url":"mxc://t/th"}),
            None,
            Some(10),
            true,
            "Video · 10 B",
        ),
        (
            serde_json::json!({"duration":500}),
            Some(500),
            None,
            false,
            "Video · 0:00",
        ),
        (serde_json::Value::Null, None, None, false, "Video"),
    ];
    for (info, duration_ms, size, thumb, label) in table {
        let mut json = serde_json::json!({"msgtype":"m.video","body":"c.mp4","url":"mxc://t/v"});
        if !info.is_null() {
            json["info"] = info.clone();
        }
        let msgtype = serde_json::from_value::<MessageType>(json).unwrap();
        let MessageType::Video(v) = &msgtype else {
            unreachable!()
        };
        let got = video_info(v);
        assert_eq!(
            (got.duration_ms, got.size, got.thumbnail.is_some()),
            (duration_ms, size, thumb),
            "{info}"
        );
        assert_eq!(message_label(&msgtype), label, "{info}");
    }
}

#[test]
fn audio_info_takes_duration_size_voice_and_waveform_and_never_a_thumbnail() {
    let audio = |json: serde_json::Value| match serde_json::from_value::<MessageType>(json).unwrap() {
        MessageType::Audio(a) => audio_info(&a),
        _ => unreachable!(),
    };
    let got = audio(serde_json::json!({"msgtype":"m.audio","body":"a","url":"mxc://t/a","info":{"duration":3000,"size":10}}));
    assert_eq!((got.duration_ms, got.size, got.voice), (Some(3000), Some(10), false));
    assert!(got.waveform.is_empty());
    // Element's amplitudes are integers 0..=1024.
    let waved = audio(serde_json::json!({"msgtype":"m.audio","body":"a","url":"mxc://t/a","org.matrix.msc1767.audio":{"duration":3000,"waveform":[0,512,1024]}}));
    assert_eq!(waved.waveform, vec![0.0, 0.5, 1.0]);
    // The MSC3245 marker is what makes the row a voice note.
    let voice = audio(serde_json::json!({"msgtype":"m.audio","body":"a","url":"mxc://t/a","org.matrix.msc3245.voice":{}}));
    assert!(voice.voice);
    let bare = audio(serde_json::json!({"msgtype":"m.audio","body":"a","url":"mxc://t/a"}));
    assert_eq!((bare.duration_ms, bare.size), (None, None));
}

#[test]
fn nonempty_treats_missing_and_empty_avatar_as_absent() {
    use matrix_sdk::ruma::MxcUri;
    assert_eq!(nonempty(None), None);
    assert_eq!(nonempty(Some(<&MxcUri>::from(""))), None);
    assert_eq!(
        nonempty(Some(<&MxcUri>::from("mxc://s/abc"))).as_deref(),
        Some("mxc://s/abc")
    );
}

#[test]
fn unique_name_alone_ambiguous_keeps_id_missing_name_none() {
    let id = |n: &str| format!("@{n}:example.org");
    assert_eq!(
        super::disambiguated_name(Some("Anna"), true, &id("anna1")).as_deref(),
        Some("Anna (@anna1:example.org)")
    );
    assert_eq!(
        super::disambiguated_name(Some("Anna"), true, &id("anna2")).as_deref(),
        Some("Anna (@anna2:example.org)")
    );
    assert_eq!(
        super::disambiguated_name(Some("Anna"), false, &id("anna1")).as_deref(),
        Some("Anna")
    );
    assert_eq!(super::disambiguated_name(None, true, &id("x")), None);
}

mod poll_mapping {
    use super::super::poll_from_parts;
    use matrix_domain::Poll;

    fn poll(disclosed: bool, max: u64, ended: bool, own_event: bool, votes: &[(&str, &[&str])]) -> Poll {
        let votes = votes
            .iter()
            .map(|(a, u)| (a.to_string(), u.iter().map(|u| matrix_sdk::ruma::UserId::parse(*u).unwrap()).collect()))
            .collect();
        poll_from_parts("Q", disclosed, max, [("a", "A"), ("b", "B"), ("c", "C")].into_iter(), &votes, ended, "@me:x", own_event)
    }

    #[test]
    fn distinct_voters_and_own_vote() {
        let p = poll(true, 2, false, false, &[("a", &["@me:x", "@u:x"]), ("b", &["@u:x"])]);
        assert_eq!(p.voters, 2);
        assert_eq!(p.answers.iter().map(|a| (a.votes, a.own)).collect::<Vec<_>>(), [(2, true), (1, false), (0, false)]);
        assert_eq!((p.multiple, p.max_selections, p.disclosed, p.ended, p.can_end), (true, 2, true, false, false));
        assert_eq!(p.question, "Q");
    }

    #[test]
    fn two_swapped_votes_with_equal_counts_still_differ() {
        let before = poll(true, 1, false, false, &[("a", &["@anna:x"]), ("b", &["@bob:x"])]);
        let after = poll(true, 1, false, false, &[("a", &["@bob:x"]), ("b", &["@anna:x"])]);
        assert_eq!(before.answers.iter().map(|a| a.votes).collect::<Vec<_>>(), after.answers.iter().map(|a| a.votes).collect::<Vec<_>>());
        assert_ne!(before, after);
    }

    #[test]
    fn undisclosed_closed_and_can_end() {
        let open = poll(false, 1, false, true, &[]);
        assert!(!open.disclosed && !open.results_visible() && open.can_end);
        let closed = poll(false, 1, true, true, &[]);
        assert!(closed.ended && closed.results_visible() && !closed.can_end);
    }

    #[test]
    fn zero_max_selections_becomes_single() {
        let p = poll(true, 0, false, false, &[]);
        assert_eq!((p.max_selections, p.multiple), (1, false));
    }
}

fn msgtype_of(json: serde_json::Value) -> MessageType {
    serde_json::from_value(json).unwrap()
}

#[test]
fn attachment_caption_comes_from_the_sdk_not_from_the_file_name() {
    for kind in ["m.image", "m.video", "m.audio", "m.file"] {
        let with = |extra: serde_json::Value| {
            let mut j = serde_json::json!({"msgtype":kind,"url":"mxc://t/x"});
            j.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            msgtype_of(j)
        };
        let t = with(serde_json::json!({"body":"Ecco i dati 😀","filename":"a.png"}));
        assert_eq!(caption_sources(&t).0, Some("Ecco i dati 😀"), "{kind}");
        let t = with(serde_json::json!({"body":"a.png","filename":"a.png"}));
        assert!(caption_sources(&t).0.is_none() && caption_sources(&t).1.is_none(), "{kind}: body = file name");
        let t = with(serde_json::json!({"body":"a.png"}));
        assert!(caption_sources(&t).0.is_none() && caption_sources(&t).1.is_none(), "{kind}: old style");
        let t = with(serde_json::json!({"body":"*x*","filename":"a.png","format":"org.matrix.custom.html","formatted_body":"<em>x</em>"}));
        assert_eq!(caption_sources(&t).1.map(|f| f.body.as_str()), Some("<em>x</em>"), "{kind}");
        let m = media_of(&t).unwrap();
        assert!(!m.label.contains("Ecco") && !m.label.is_empty(), "{kind}");
    }
    assert!(media_of(&msgtype_of(serde_json::json!({"msgtype":"m.text","body":"ciao"}))).is_none());
    assert!(caption_sources(&msgtype_of(serde_json::json!({"msgtype":"m.text","body":"ciao"}))).0.is_none());
    let image = media_of(&msgtype_of(serde_json::json!({"msgtype":"m.image","body":"x","filename":"a.png","url":"mxc://t/x"}))).unwrap();
    assert_eq!((image.kind, image.label.as_str()), (crate::history::MediaKind::Image, "Image"));
    // A file with a picture MIME is a picture (no card, no name in the label); any other file stays a file.
    let file = |mime: &str| media_of(&msgtype_of(serde_json::json!({"msgtype":"m.file","body":"Screenshot_1.jpg","filename":"Screenshot_1.jpg","url":"mxc://t/x","info":{"mimetype":mime}}))).unwrap();
    let jpeg = file("image/jpeg");
    assert_eq!((jpeg.kind, jpeg.label.as_str(), jpeg.thumb.is_some()), (crate::history::MediaKind::Image, "Image", true));
    assert!(file("image/gif").animated && file("image/gif").thumb.is_none());
    for other in ["image/tiff", "application/pdf"] {
        assert_eq!(file(other).kind, crate::history::MediaKind::File, "{other}");
    }
    // Encrypted source => `encrypted` (the sticker confirmation depends on it), for m.image and a picture m.file alike.
    let enc = serde_json::json!({"url":"mxc://t/x","key":{"kty":"oct","key_ops":["encrypt","decrypt"],"alg":"A256CTR","k":"A".repeat(43),"ext":true},"iv":"A".repeat(22),"hashes":{"sha256":"A".repeat(43)},"v":"v2"});
    for kind in ["m.image", "m.file"] {
        let j = |encrypted: bool| {
            let mut j = serde_json::json!({"msgtype":kind,"body":"a.png","filename":"a.png","info":{"mimetype":"image/png"}});
            if encrypted { j["file"] = enc.clone() } else { j["url"] = "mxc://t/x".into() }
            media_of(&msgtype_of(j)).unwrap()
        };
        assert!(j(true).encrypted && j(true).kind == crate::history::MediaKind::Image, "{kind}");
        assert!(!j(false).encrypted, "{kind}");
    }
}

#[test]
fn image_caption_rule_body_vs_file_name_edge_cases() {
    let cap = |j: serde_json::Value| caption_sources(&msgtype_of(j)).0.map(str::to_owned);
    for kind in ["m.image", "m.file"] {
        let m = |body: &str, name: Option<&str>| {
            let mut j = serde_json::json!({"msgtype":kind,"body":body,"url":"mxc://t/x"});
            if let Some(n) = name { j["filename"] = n.into(); }
            cap(j)
        };
        assert_eq!(m("a.png", Some("a.png")), None, "{kind}: body = filename -> no caption");
        assert_eq!(m("Ciao", Some("a.png")).as_deref(), Some("Ciao"), "{kind}: MSC2530 caption");
        // Without `filename` the body IS the file name (pre-MSC2530 clients): never a caption.
        assert_eq!(m("Ciao", None), None, "{kind}: no filename, body present");
        // Pinned as found: the SDK compares exactly, so a case/space difference is a caption (the UI trims blanks later).
        assert_eq!(m("A.PNG", Some("a.png")).as_deref(), Some("A.PNG"), "{kind}: case differs");
        assert_eq!(m(" a.png ", Some("a.png")).as_deref(), Some(" a.png "), "{kind}: spaces differ");
        assert_eq!(m("", Some("a.png")).as_deref().map(str::trim).filter(|c| !c.is_empty()), None, "{kind}: empty body, no visible caption");
        assert_eq!(m("", None).as_deref().map(str::trim).filter(|c| !c.is_empty()), None, "{kind}: empty body, no filename");
    }
}

#[test]
fn picture_only_vs_file_card_choice() {
    use crate::history::MediaKind::{File, Image};
    let kind = |t: &str, mime: Option<&str>| {
        let mut j = serde_json::json!({"msgtype":t,"body":"a","filename":"a","url":"mxc://t/x"});
        if let Some(m) = mime { j["info"] = serde_json::json!({"mimetype":m}); }
        media_of(&msgtype_of(j)).unwrap().kind
    };
    for ok in ["image/png", "image/jpeg", "image/webp", "image/gif"] {
        assert_eq!(kind("m.file", Some(ok)), Image, "m.file {ok}");
        assert_eq!(kind("m.image", Some(ok)), Image, "m.image {ok}");
    }
    // image/* the decoder does not know, not images, and no MIME: m.file stays a card; m.image is always a picture.
    for no in ["image/tiff", "application/pdf", "video/mp4", "IMAGE/PNG", ""] {
        assert_eq!(kind("m.file", Some(no)), File, "m.file {no:?}");
    }
    assert_eq!(kind("m.file", None), File, "m.file without info");
    assert_eq!(kind("m.image", Some("image/tiff")), Image);
    assert_eq!(kind("m.file", Some("image/svg+xml")), Image);
}

#[test]
fn a_file_named_svg_is_a_picture_whatever_its_mime() {
    use crate::history::MediaKind::{File, Image};
    let kind = |name: &str, mime: Option<&str>| {
        let mut j = serde_json::json!({"msgtype":"m.file","body":name,"filename":name,"url":"mxc://t/x"});
        if let Some(m) = mime { j["info"] = serde_json::json!({"mimetype":m}); }
        let m = media_of(&msgtype_of(j)).unwrap();
        (m.kind, m.thumb.is_some())
    };
    for mime in [None, Some("application/octet-stream"), Some("text/xml")] {
        assert_eq!(kind("Logo La bottega della vespa.svg", mime), (Image, true), "{mime:?}");
    }
    assert_eq!(kind("LOGO.SVG", None), (Image, true));
    assert_eq!(kind("svg", None).0, File);
    assert_eq!(kind("a.svgz", None).0, File);
}

#[test]
fn latest_event_ts_is_none_for_no_event_and_for_invites() {
    use matrix_sdk_ui::timeline::{LatestEventValue, TimelineDetails};
    assert_eq!(latest_event_ts(&LatestEventValue::None), None);
    let invite = LatestEventValue::RemoteInvite {
        inviter: None,
        inviter_profile: TimelineDetails::Unavailable,
    };
    assert_eq!(latest_event_ts(&invite), None, "invites carry no event time");
}

#[test]
fn activity_fallback_keeps_the_date_until_the_stamp_moves() {
    let mut seen = BTreeMap::new();
    assert_eq!(activity_fallback(&mut seen, "!a", Some(5), 100), 100);
    assert_eq!(activity_fallback(&mut seen, "!a", Some(5), 200), 100, "same stamp, same date");
    assert_eq!(activity_fallback(&mut seen, "!a", Some(6), 300), 300, "new activity");
    assert_eq!(activity_fallback(&mut seen, "!b", None, 400), 400);
}

/// Real `row_preview` / `latest_event_text` / `latest_event_ts` on real SDK values: the mapping only. Message, edit,
/// poll, sticker and state contents cannot be built outside the SDK crate (private fields), and the SDK never offers an
/// undecryptable, deleted or foreign state event as latest (it falls back to the own join): what the app shows for
/// those is proved on a real server in tests/sliding_adapter.rs, not by the UTD/Redacted cases here.
mod row_preview_cases {
    use super::*;
    use matrix_sdk::ruma::MilliSecondsSinceUnixEpoch;
    use matrix_sdk_ui::timeline::{
        EncryptedMessage, LatestEventValue, MsgLikeContent, TimelineDetails, TimelineItemContent as C,
    };

    const TS: u64 = 1_700_000_000_123;

    fn ts() -> MilliSecondsSinceUnixEpoch {
        MilliSecondsSinceUnixEpoch(TS.try_into().unwrap())
    }

    fn remote(content: C) -> LatestEventValue {
        LatestEventValue::Remote {
            timestamp: ts(),
            sender: matrix_sdk::ruma::user_id!("@a:t").to_owned(),
            is_own: false,
            profile: TimelineDetails::Unavailable,
            content,
        }
    }

    fn local(content: C) -> LatestEventValue {
        LatestEventValue::Local {
            timestamp: ts(),
            sender: matrix_sdk::ruma::user_id!("@a:t").to_owned(),
            profile: TimelineDetails::Unavailable,
            content,
            state: matrix_sdk_ui::timeline::LatestEventValueLocalState::IsSending,
        }
    }

    fn row(latest: &LatestEventValue, unread: bool) -> (Option<String>, Option<u64>) {
        let (preview, date, _) = row_preview(latest, unread, &mut BTreeMap::new(), "!r", Some(7), 5_000);
        (preview, date)
    }

    #[test]
    fn utd_redaction_and_call_have_label_and_event_date() {
        let cases = [
            (C::MsgLike(MsgLikeContent::unable_to_decrypt(EncryptedMessage::Unknown)), "Encrypted message"),
            (C::MsgLike(MsgLikeContent::redacted()), "Message deleted"),
            (C::CallInvite, "Call"),
        ];
        for (content, want) in cases {
            for latest in [remote(content.clone()), local(content.clone())] {
                for unread in [true, false] {
                    assert_eq!(row(&latest, unread), (Some(want.to_owned()), Some(TS)), "{want} unread={unread}");
                }
            }
        }
    }

    #[test]
    fn no_event_with_unread_gets_label_and_fallback_date() {
        let mut seen = BTreeMap::new();
        let first = row_preview(&LatestEventValue::None, true, &mut seen, "!r", Some(7), 5_000);
        assert_eq!(first, (Some("New message".to_owned()), Some(5_000), true));
        let again = row_preview(&LatestEventValue::None, true, &mut seen, "!r", Some(7), 9_000);
        assert_eq!(again.1, Some(5_000), "the date does not slide while nothing happens");
        let moved = row_preview(&LatestEventValue::None, true, &mut seen, "!r", Some(8), 9_000);
        assert_eq!(moved.1, Some(9_000), "new activity moves it");
        let no_stamp = row_preview(&LatestEventValue::None, true, &mut seen, "!x", None, 1_000);
        assert_eq!(no_stamp, (Some("New message".to_owned()), Some(1_000), true));
    }

    #[test]
    fn no_event_and_nothing_unread_stays_empty() {
        assert_eq!(row(&LatestEventValue::None, false), (None, None));
    }

    #[test]
    fn an_invite_gets_no_label_and_no_client_date() {
        let invite = LatestEventValue::RemoteInvite { inviter: None, inviter_profile: TimelineDetails::Unavailable };
        assert_eq!(row(&invite, true), (None, None));
    }

    #[test]
    fn unread_row_is_never_without_date_or_preview() {
        let contents = [
            C::MsgLike(MsgLikeContent::unable_to_decrypt(EncryptedMessage::Unknown)),
            C::MsgLike(MsgLikeContent::redacted()),
            C::CallInvite,
        ];
        let mut latests = vec![LatestEventValue::None];
        latests.extend(contents.iter().flat_map(|c| [remote(c.clone()), local(c.clone())]));
        for latest in latests {
            let (preview, date) = row(&latest, true);
            assert!(preview.is_some_and(|p| !p.trim().is_empty()), "{latest:?}");
            assert!(date.is_some(), "{latest:?}");
        }
    }
}

/// A forwarded message shows its true text in the room list from the first moment: from the local echo too (queued, sending,
/// failed, sent and not echoed yet), whose typed content has lost the mark.
#[test]
fn forwarded_latest_reads_the_local_echo_and_the_remote_event() {
    use matrix_sdk::{deserialized_responses::TimelineEvent, ruma::{MilliSecondsSinceUnixEpoch, events::AnySyncTimelineEvent, serde::Raw}, store::SerializableEventContent};
    use matrix_sdk_base::latest_event::{LatestEventValue::{self, LocalCannotBeSent, LocalHasBeenSent, LocalIsSending, Remote}, LocalLatestEventValue};
    let forwarded = |body: &str| crate::forward::build(
        &crate::forward::Source { room_id: "!o:t", event_id: "$o", sender: "@bob:t", origin_server_ts: 1, event_type: "m.room.message", content: &serde_json::json!({"msgtype": "m.text", "body": body}), edit: None },
        false,
    );
    let crate::forward::Forward::Send { content, .. } = forwarded("the real text").unwrap() else { panic!("send") };
    assert!(content["body"].as_str().unwrap().starts_with("Forwarded from"), "the typed body is the fallback");
    let local = || LocalLatestEventValue {
        timestamp: MilliSecondsSinceUnixEpoch(1_u32.into()),
        content: SerializableEventContent::from_raw(Raw::new(&content).unwrap().cast_unchecked(), "m.room.message".to_owned()),
    };
    for value in [LocalIsSending(local()), LocalCannotBeSent(local()), LocalHasBeenSent { event_id: matrix_sdk::ruma::event_id!("$x").to_owned(), value: local() }] {
        assert_eq!(forwarded_latest(&value).map(|(t, _)| t).as_deref(), Some("the real text"), "{value:?}");
    }
    let event = serde_json::json!({"type": "m.room.message", "event_id": "$x", "sender": "@a:t", "origin_server_ts": 1, "content": content});
    let raw: Raw<AnySyncTimelineEvent> = Raw::new(&event).unwrap().cast_unchecked();
    assert_eq!(forwarded_latest(&Remote(TimelineEvent::from_plaintext(raw))).map(|(t, _)| t).as_deref(), Some("the real text"));
    // A message typed by hand, no event, another kind of content: not forwarded.
    let plain = LocalLatestEventValue { content: SerializableEventContent::from_raw(Raw::new(&serde_json::json!({"msgtype": "m.text", "body": "x"})).unwrap().cast_unchecked(), "m.room.message".to_owned()), ..local() };
    assert_eq!(forwarded_latest(&LocalIsSending(plain)), None);
    assert_eq!(forwarded_latest(&LatestEventValue::None), None);
}

/// The bubble of a local echo: the typed content has the right attachment but the fallback as text; the queued content
/// gives the true one.
#[test]
fn a_local_echo_shows_the_true_text_on_its_own_attachment() {
    let crate::forward::Forward::Send { content: sent, .. } = crate::forward::build(
        &crate::forward::Source { room_id: "!o:t", event_id: "$o", sender: "@bob:t", origin_server_ts: 1, event_type: "m.room.message", content: &serde_json::json!({"msgtype": "m.text", "body": "the real text", "format": "org.matrix.custom.html", "formatted_body": "the <b>real</b> text"}), edit: None },
        false,
    ).unwrap() else { panic!("send") };
    let typed = msgtype_of(sent.clone());
    assert!(typed.body().starts_with("Forwarded from"));
    let shown = crate::forward::shown(&sent).unwrap();
    let MessageType::Text(text) = with_text(&typed, &shown).unwrap() else { panic!("text") };
    assert_eq!((text.body.as_str(), text.formatted.map(|f| f.body)), ("the real text", Some("the <b>real</b> text".to_owned())));
    // A picture: the source stays the echo's own, the caption is the true one.
    let image = msgtype_of(serde_json::json!({"msgtype": "m.image", "body": "Forwarded from @bob:t - view original message: matrix:x\nlook", "filename": "a.png", "url": "mxc://t/own"}));
    let shown = serde_json::json!({"msgtype": "m.image", "body": "look"});
    let MessageType::Image(img) = with_text(&image, &shown).unwrap() else { panic!("image") };
    assert_eq!((img.caption(), img.filename(), matches!(img.source, matrix_sdk::ruma::events::room::MediaSource::Plain(ref u) if u.as_str() == "mxc://t/own")), (Some("look"), "a.png", true));
}

#[path = "../tests/support/fake_homeserver.rs"]
mod fake_homeserver;

#[test]
fn a_profile_answers_while_members_is_still_pending() {
    use crate::operations::{OperationCommand, OperationResult};
    runtime().block_on(async {
        let fake = fake_homeserver::Fake::start().await;
        fake.join_room("!r:fake.test");
        let client = matrix_sdk::Client::builder()
            .homeserver_url(&fake.url)
            .sliding_sync_version_builder(matrix_sdk::sliding_sync::VersionBuilder::None)
            .build()
            .await
            .unwrap();
        client.matrix_auth().login_username("a", "x").send().await.unwrap();
        client.set_sliding_sync_version(matrix_sdk::sliding_sync::Version::Unstable);
        let account = matrix_domain::AccountId::new(57);
        let session = AccountSession { account_id: account, client: Some(client), store: None };
        let (mut worker, mut rooms) = RoomListWorker::spawn(move || async move { Ok(session) }).unwrap();
        let (mut commands, mut results) = worker.take_operation_route().unwrap();
        tokio::time::timeout(Duration::from_secs(20), async {
            while !matches!(rooms.recv().await.unwrap(), RoomListEvent::Diff(crate::RoomListDiff::Upsert(_))) {}
        })
        .await
        .expect("room listed");
        tokio::spawn(async move { while rooms.recv().await.is_some() {} });
        let scope = RoomScope { account_id: account, room_id: RoomId::new("!r:fake.test") };
        let user_id = "@b:fake.test".to_owned();
        assert!(commands.send(OperationCommand::Members { scope: scope.clone() }).await.is_ok());
        assert!(commands.send(OperationCommand::MemberRights { scope, user_id: user_id.clone() }).await.is_ok());
        assert!(commands.send(OperationCommand::Profile { user_id }).await.is_ok());
        let name = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let OperationResult::Profile { result, .. } = results.recv().await.unwrap() {
                    break result.map(|p| p.name);
                }
            }
        })
        .await
        .expect("the profile waited for /members");
        assert_eq!(name.as_deref(), Ok("Bob"));
        assert!(fake.count("members -> held") > 0, "{:?}", fake.log());
        worker.shutdown().unwrap();
    });
}

/// A logged-in client on the fake server whose one room is listed, with the operation route of its worker.
async fn members_room(fake: &fake_homeserver::Fake, account: u64, store: Option<&std::path::Path>) -> (RoomListWorker, crate::Sender<crate::operations::OperationCommand>, crate::Receiver<crate::operations::OperationResult>, RoomScope) {
    fake.join_room("!r:fake.test");
    let mut builder = matrix_sdk::Client::builder().homeserver_url(&fake.url).sliding_sync_version_builder(matrix_sdk::sliding_sync::VersionBuilder::None);
    if let Some(dir) = store {
        builder = builder.sqlite_store(dir, Some("test"));
    }
    let client = builder.build().await.unwrap();
    client.matrix_auth().login_username("a", "x").send().await.unwrap();
    client.set_sliding_sync_version(matrix_sdk::sliding_sync::Version::Unstable);
    let account = matrix_domain::AccountId::new(account);
    let session = AccountSession { account_id: account, client: Some(client), store: None };
    let (mut worker, mut rooms) = RoomListWorker::spawn(move || async move { Ok(session) }).unwrap();
    let (commands, results) = worker.take_operation_route().unwrap();
    tokio::time::timeout(Duration::from_secs(20), async {
        while !matches!(rooms.recv().await.unwrap(), RoomListEvent::Diff(crate::RoomListDiff::Upsert(_))) {}
    })
    .await
    .expect("room listed");
    tokio::spawn(async move { while rooms.recv().await.is_some() {} });
    (worker, commands, results, RoomScope { account_id: account, room_id: RoomId::new("!r:fake.test") })
}

#[test]
fn a_listed_room_carries_its_version() {
    runtime().block_on(async {
        let fake = fake_homeserver::Fake::start().await;
        fake.join_room("!r:fake.test");
        let client = matrix_sdk::Client::builder().homeserver_url(&fake.url).sliding_sync_version_builder(matrix_sdk::sliding_sync::VersionBuilder::None).build().await.unwrap();
        client.matrix_auth().login_username("a", "x").send().await.unwrap();
        client.set_sliding_sync_version(matrix_sdk::sliding_sync::Version::Unstable);
        let session = AccountSession { account_id: matrix_domain::AccountId::new(58), client: Some(client), store: None };
        let (mut worker, mut rooms) = RoomListWorker::spawn(move || async move { Ok(session) }).unwrap();
        let version = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                if let RoomListEvent::Diff(crate::RoomListDiff::Upsert(room)) = rooms.recv().await.unwrap() && room.info.room_version.is_some() {
                    break room.info.room_version;
                }
            }
        })
        .await;
        worker.shutdown().unwrap();
        assert_eq!(version.ok().flatten().as_deref(), Some("10"));
    });
}

/// The app publishes «offline» as it goes to the background: on a dead network that request must not keep the
/// account's store open, or iOS kills the app before it can be suspended.
#[test]
fn a_presence_request_nobody_answers_does_not_delay_the_stop() {
    use crate::operations::OperationCommand;
    runtime().block_on(async {
        let fake = fake_homeserver::Fake::start().await;
        let (worker, mut commands, _results, _scope) = members_room(&fake, 58, None).await;
        fake.hold_presence();
        assert!(commands.send(OperationCommand::PublishPresence { state: matrix_sdk::ruma::presence::PresenceState::Unavailable }).await.is_ok());
        tokio::time::timeout(Duration::from_secs(5), async {
            while fake.count("presence -> held") == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("presence asked");
        let start = std::time::Instant::now();
        tokio::task::spawn_blocking(move || worker.shutdown()).await.unwrap().unwrap();
        // 1 s for the bounded «offline» of the shutdown itself; the drain deadline is 6 s.
        assert!(start.elapsed() < Duration::from_secs(4), "stop took {:?}", start.elapsed());
    });
}

/// (milliseconds, members) of every `Members` answer, up to the full list or the error that ends the read.
async fn member_answers(joined: usize, status: u16, delay: Duration, account: u64) -> Vec<(u128, Result<usize, crate::operations::OperationError>)> {
    use crate::operations::{OperationCommand, OperationResult};
    let fake = fake_homeserver::Fake::start().await;
    fake.serve_members(status, joined, delay);
    let dir = std::env::temp_dir().join(format!("gnobbi-members-{}-{account}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (mut worker, mut commands, mut results, scope) = members_room(&fake, account, Some(&dir)).await;
    let start = std::time::Instant::now();
    assert!(commands.send(OperationCommand::Members { scope }).await.is_ok());
    let mut answers = Vec::new();
    tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            if let OperationResult::Members { members, .. } = results.recv().await.unwrap() {
                let n = members.map(|m| m.len());
                eprintln!("MEASURE joined={joined} delay={delay:?} status={status}: {:?} after {:?}", n, start.elapsed());
                let end = n.as_ref().map_or(true, |n| *n == joined);
                answers.push((start.elapsed().as_millis(), n));
                if end {
                    break;
                }
            }
        }
    })
    .await
    .expect("the members read never ended");
    worker.shutdown().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    answers
}

#[test]
fn a_slow_members_read_shows_the_local_members_first_and_still_completes() {
    runtime().block_on(async {
        // Longer than the 10 s the read used to be cut at.
        let answers = member_answers(50, 200, Duration::from_secs(12), 58).await;
        assert_eq!(answers.iter().map(|a| a.1.clone()).collect::<Vec<_>>(), [Ok(2), Ok(50)], "{answers:?}");
        assert!(answers[0].0 < 3000, "local members waited for the server: {answers:?}");
    });
}

#[test]
fn a_failed_members_read_keeps_the_local_members() {
    runtime().block_on(async {
        let answers = member_answers(50, 403, Duration::ZERO, 59).await;
        assert_eq!(answers.first().map(|a| a.1.clone()), Some(Ok(2)), "{answers:?}");
        assert!(answers.len() == 2 && answers[1].1.is_err(), "{answers:?}");
    });
}

#[test]
#[ignore = "measurement, run by hand in release"]
fn members_read_of_a_huge_room() {
    runtime().block_on(async {
        for (n, delay, account) in [(1000, 0, 60), (8000, 0, 61), (8000, 12, 62), (40000, 0, 63)] {
            member_answers(n, 200, Duration::from_secs(delay), account).await;
        }
    });
}
/// A homeserver that answers only `/sync` (the batches given, in order) and `/messages` (the page given).
fn scripted_server(syncs: Vec<serde_json::Value>, messages: serde_json::Value) -> String {
    logged_server(syncs, messages).0
}

/// `scripted_server` that also keeps the request line of every `/messages`.
fn logged_server(syncs: Vec<serde_json::Value>, messages: serde_json::Value) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use std::io::{BufRead, Read, Write};
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = asked.clone();
    std::thread::spawn(move || {
        let mut syncs = syncs.into_iter();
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
            let (status, body) = if first.contains("/sync") {
                ("200 OK", syncs.next().expect("scripted sync"))
            } else if first.contains("/messages") {
                log.lock().unwrap().push(first.clone());
                ("200 OK", messages.clone())
            } else {
                ("404 Not Found", serde_json::json!({"errcode": "M_UNRECOGNIZED", "error": ""}))
            };
            let body = body.to_string();
            let _ = write!(stream, "HTTP/1.1 {status}\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}", body.len());
        }
    });
    (url, asked)
}

/// The list builds no Timeline, at start or live (with hundreds of small rooms that held it for seconds): reader
/// circles come when a view opens the room, and follow the receipts that arrive while it is open.
#[test]
fn the_room_list_builds_no_timeline_and_an_open_room_gets_the_readers() {
    use serde_json::json;
    let batch = |batch: &str, event: &str, ts: u64| json!({"next_batch": batch, "rooms": {"join": {"!two:test": {
        "timeline": {"events": [{"type": "m.room.message", "event_id": event, "sender": "@alice:test", "origin_server_ts": ts, "content": {"msgtype": "m.text", "body": "x"}}]},
        "ephemeral": {"events": [{"type": "m.receipt", "content": {event: {"m.read": {"@bob:test": {"ts": ts + 1}}}}}]},
    }}}});
    let url = scripted_server(vec![batch("s1", "$m", 5_000), batch("s2", "$n", 7_000)], json!({}));
    runtime().block_on(async {
        use matrix_sdk::{authentication::matrix::MatrixSession, store::RoomLoadSettings};
        let client = matrix_sdk::Client::builder().homeserver_url(url).server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11]).build().await.unwrap();
        let session: MatrixSession = serde_json::from_value(json!({"user_id": "@alice:test", "device_id": "D", "access_token": "t"})).unwrap();
        client.matrix_auth().restore_session(session, RoomLoadSettings::default()).await.unwrap();
        client.sync_once(Default::default()).await.unwrap();
        let mut sync = RoomSync::from_client(matrix_domain::AccountId::new(1), client.clone());
        let readers_on = |diffs: &[RoomListDiff], event: &str| matches!(diffs, [RoomListDiff::Upsert(room)]
            if matches!(&room.info.public_read_receipts[..], [r] if r.event_id.as_str() == event && r.readers == 1));
        assert_eq!(sync.saved_batch().await.unwrap().len(), 1);
        sync.summarize().await.unwrap();
        assert!(sync.timelines.0.lock().await.is_empty(), "the room list built a timeline");

        let changed = sync.timelines_changed();
        let room = client.get_room(matrix_sdk::ruma::room_id!("!two:test")).unwrap();
        sync.timelines.get(&room).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), changed.notified()).await.expect("opening signals");
        let opened = sync.refresh_receipts().await;
        assert!(readers_on(&opened, "$m"), "the opened room gets its readers");
        assert!(sync.summarize().await.unwrap().is_empty(), "the next round keeps them");

        client.sync_once(Default::default()).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                changed.notified().await;
                if readers_on(&sync.refresh_receipts().await, "$n") {
                    break;
                }
            }
        })
        .await
        .expect("a later receipt reaches the open room");
    });
}

/// The share picker orders by what the user sent: a later received message does not count, a room whose own message is
/// not in the sync is asked to the server once, and both are kept.
#[test]
fn the_last_message_sent_by_the_user_comes_from_the_cache_or_is_asked_once() {
    use serde_json::json;
    let event = |id: &str, sender: &str, ts: u64| json!({"type": "m.room.message", "event_id": id, "sender": sender, "origin_server_ts": ts, "content": {"msgtype": "m.text", "body": "x"}});
    let room = |events: Vec<serde_json::Value>| json!({"timeline": {"events": events}});
    // A reaction of the user is not a message sent.
    let reaction = |id: &str, ts: u64| json!({"type": "m.reaction", "event_id": id, "sender": "@alice:test", "origin_server_ts": ts, "content": {"m.relates_to": {"rel_type": "m.annotation", "event_id": "$theirs", "key": "+"}}});
    let (url, asked) = logged_server(
        vec![json!({"next_batch": "s1", "rooms": {"join": {
            "!seen:test": room(vec![event("$mine", "@alice:test", 5_000), event("$theirs", "@bob:test", 9_000), reaction("$r", 9_500)]),
            "!quiet:test": room(vec![event("$other", "@bob:test", 8_000)]),
        }}})],
        // Encrypted events are filtered by the server as `m.room.encrypted`, so the newest of the page may be no message.
        json!({"start": "a", "chunk": [reaction("$r2", 4_000), event("$old", "@alice:test", 3_000)]}),
    );
    runtime().block_on(async {
        use matrix_sdk::{authentication::matrix::MatrixSession, store::RoomLoadSettings};
        let client = matrix_sdk::Client::builder().homeserver_url(url).server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11]).build().await.unwrap();
        let session: MatrixSession = serde_json::from_value(json!({"user_id": "@alice:test", "device_id": "D", "access_token": "t"})).unwrap();
        client.matrix_auth().restore_session(session, RoomLoadSettings::default()).await.unwrap();
        client.sync_once(Default::default()).await.unwrap();
        let get = |id: &str| client.get_room(<&matrix_sdk::ruma::RoomId>::try_from(id).unwrap()).unwrap();
        let (seen, quiet) = (get("!seen:test"), get("!quiet:test"));
        // The event cache takes the sync on its own task.
        for _ in 0..100 {
            if crate::own_sent::latest(&seen).await.is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(crate::own_sent::latest(&seen).await, Some(5_000));
        assert_eq!(crate::own_sent::latest(&quiet).await, None);
        let stop = std::sync::atomic::AtomicBool::new(false);
        crate::own_sent::backfill(&client, &stop).await;
        crate::own_sent::backfill(&client, &stop).await;
        let asked = asked.lock().unwrap().clone();
        assert_eq!(asked.len(), 1, "once, and only for the room with nothing of the user's: {asked:?}");
        assert!(asked[0].contains("limit=50"), "a page wide enough to get past events that are no messages: {}", asked[0]);
        assert_eq!((crate::own_sent::latest(&seen).await, crate::own_sent::latest(&quiet).await), (Some(5_000), Some(3_000)));
    });
}

/// A room where the user never wrote keeps that answer: it is not asked again at every start.
#[test]
fn a_room_with_nothing_of_the_user_is_asked_once() {
    use serde_json::json;
    let theirs = json!({"type": "m.room.message", "event_id": "$other", "sender": "@bob:test", "origin_server_ts": 8_000, "content": {"msgtype": "m.text", "body": "x"}});
    let (url, asked) = logged_server(
        vec![json!({"next_batch": "s1", "rooms": {"join": {"!quiet:test": {"timeline": {"events": [theirs]}}}}})],
        json!({"start": "a", "chunk": []}),
    );
    runtime().block_on(async {
        use matrix_sdk::{authentication::matrix::MatrixSession, store::RoomLoadSettings};
        let client = matrix_sdk::Client::builder().homeserver_url(url).server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11]).build().await.unwrap();
        let session: MatrixSession = serde_json::from_value(json!({"user_id": "@alice:test", "device_id": "D", "access_token": "t"})).unwrap();
        client.matrix_auth().restore_session(session, RoomLoadSettings::default()).await.unwrap();
        client.sync_once(Default::default()).await.unwrap();
        let stop = std::sync::atomic::AtomicBool::new(false);
        crate::own_sent::backfill(&client, &stop).await;
        crate::own_sent::backfill(&client, &stop).await;
        assert_eq!(asked.lock().unwrap().len(), 1);
    });
}

/// New messages from a limited sync unload all but the newest chunk of the Timeline: the page older than
/// the rows already on screen must still arrive, in server order.
#[test]
fn older_page_arrives_after_new_messages_unloaded_the_rows_on_screen() {
    use serde_json::json;
    let room_id = "!gap:test";
    let event = |n: usize| json!({"type": "m.room.message", "event_id": format!("$e{n:03}"), "sender": "@bob:test",
        "origin_server_ts": 1_000_000 + n, "content": {"msgtype": "m.text", "body": format!("msg {n:03}")}});
    let sync = |batch: &str, numbers: std::ops::Range<usize>, limited: bool| {
        let mut timeline = json!({"events": numbers.map(event).collect::<Vec<_>>(), "limited": limited});
        if limited {
            timeline["prev_batch"] = json!("gap");
        }
        json!({"next_batch": batch, "rooms": {"join": {room_id: {"timeline": timeline}}}})
    };
    let url = scripted_server(
        vec![sync("s1", 0..300, false), sync("s2", 300..303, true)],
        json!({"start": "gap", "end": "older", "chunk": (275..300).rev().map(event).collect::<Vec<_>>()}),
    );
    runtime().block_on(async {
        use matrix_sdk::{authentication::matrix::MatrixSession, store::RoomLoadSettings};
        let client = matrix_sdk::Client::builder()
            .homeserver_url(url)
            .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
            .build()
            .await
            .unwrap();
        let session: MatrixSession = serde_json::from_value(json!({"user_id": "@alice:test", "device_id": "D", "access_token": "t"})).unwrap();
        client.matrix_auth().restore_session(session, RoomLoadSettings::default()).await.unwrap();
        client.sync_once(Default::default()).await.unwrap();
        let account = matrix_domain::AccountId::new(56);
        let timelines = Timelines::new(None);
        let mut views = crate::ViewRequests::new();
        let mut page = async |before: Option<String>| {
            let tag = views.start(RoomScope { account_id: account, room_id: RoomId::new(room_id) }).unwrap();
            fetch_history(&client, &timelines, account, tag, before).await
        };
        let ids = |page: &crate::history::HistoryPage| page.events.iter().map(|e| e.event_id.as_str().to_owned()).collect::<Vec<_>>();
        let expected = |numbers: std::ops::Range<usize>| numbers.map(|n| format!("$e{n:03}")).collect::<Vec<_>>();
        let mut next = page(None).await.unwrap().next;
        for _ in 0..8 {
            next = page(next).await.unwrap().next;
        }
        assert_eq!(next.as_deref(), Some("$e075"), "nine pages on screen, more than one saved chunk");

        client.sync_once(matrix_sdk::config::SyncSettings::default().token("s1")).await.unwrap();
        let timeline = timelines.get(&client.get_room(<&matrix_sdk::ruma::RoomId>::try_from(room_id).unwrap()).unwrap()).await.unwrap();
        for _ in 0..200 {
            if timeline.item_by_event_id(matrix_sdk::ruma::event_id!("$e075")).await.is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(timeline.item_by_event_id(matrix_sdk::ruma::event_id!("$e075")).await.is_none(), "the SDK unloaded the older rows");

        let older = page(next).await.expect("older page after new messages");
        assert_eq!(ids(&older), expected(50..75));
    });
}

/// Temporary measurement (not committed): 800 small rooms in a sqlite store, time of the first live projection.
#[test]
#[ignore = "measurement"]
fn measure_first_live_round_800() {
    use serde_json::json;
    let join: serde_json::Map<String, serde_json::Value> = (0..800).map(|n| {
        let id = format!("$m{n}");
        let member = |u: &str| json!({"type": "m.room.member", "state_key": u, "sender": u, "event_id": format!("$j{n}{u}"), "origin_server_ts": 1_000, "content": {"membership": "join", "displayname": u}});
        (format!("!r{n}:test"), json!({
            "summary": {"m.joined_member_count": 2},
            "state": {"events": [
                {"type": "m.room.create", "state_key": "", "sender": "@alice:test", "event_id": format!("$c{n}"), "origin_server_ts": 500, "content": {"room_version": "11"}},
                member("@alice:test"), member("@bob:test"),
            ]},
            "timeline": {"events": [{"type": "m.room.message", "event_id": id, "sender": "@alice:test", "origin_server_ts": 5_000 + n, "content": {"msgtype": "m.text", "body": "x"}}]},
            "ephemeral": {"events": [{"type": "m.receipt", "content": {id.clone(): {"m.read": {"@bob:test": {"ts": 6_000}}}}}]},
        }))
    }).collect();
    let url = scripted_server(vec![json!({"next_batch": "s1", "rooms": {"join": join}})], json!({}));
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        use matrix_sdk::{authentication::matrix::MatrixSession, store::RoomLoadSettings};
        let dir = std::env::temp_dir().join(format!("gnobbi-measure-{}", std::process::id()));
        let client = matrix_sdk::Client::builder().homeserver_url(url).server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11]).sqlite_store(&dir, None).build().await.unwrap();
        let session: MatrixSession = serde_json::from_value(json!({"user_id": "@alice:test", "device_id": "D", "access_token": "t"})).unwrap();
        client.matrix_auth().restore_session(session, RoomLoadSettings::default()).await.unwrap();
        client.sync_once(Default::default()).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        let mut sync = RoomSync::from_client(matrix_domain::AccountId::new(1), client);
        let t = std::time::Instant::now();
        let saved = sync.saved_batch().await.unwrap().len();
        println!("MEASURE saved_batch rooms={saved} ms={}", t.elapsed().as_millis());
        let t = std::time::Instant::now();
        let live = sync.summarize().await.unwrap().len();
        println!("MEASURE first_live_round changed={live} ms={}", t.elapsed().as_millis());
        let t = std::time::Instant::now();
        let again = sync.summarize().await.unwrap().len();
        println!("MEASURE next_round changed={again} ms={}", t.elapsed().as_millis());
        let _ = std::fs::remove_dir_all(&dir);
    });
}

/// A server that answers the receipt with a refusal (here 404) is not a network fault: `Transport` would be retried
/// every 2 s for as long as the room stays open.
#[test]
fn a_refused_read_receipt_is_not_a_network_error() {
    use serde_json::json;
    let batch = json!({"next_batch": "s1", "rooms": {"join": {"!r:test": {"timeline": {"events": [
        {"type": "m.room.message", "event_id": "$m", "sender": "@bob:test", "origin_server_ts": 5000, "content": {"msgtype": "m.text", "body": "x"}}]}}}}});
    let url = scripted_server(vec![batch], json!({}));
    runtime().block_on(async {
        use matrix_sdk::{authentication::matrix::MatrixSession, store::RoomLoadSettings};
        let client = matrix_sdk::Client::builder().homeserver_url(url).server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11]).build().await.unwrap();
        let session: MatrixSession = serde_json::from_value(json!({"user_id": "@alice:test", "device_id": "D", "access_token": "t"})).unwrap();
        client.matrix_auth().restore_session(session, RoomLoadSettings::default()).await.unwrap();
        client.sync_once(Default::default()).await.unwrap();
        let sync = RoomSync::from_client(matrix_domain::AccountId::new(1), client.clone());
        let scope = matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!r:test") };
        let result = crate::operations::mark_room(&client, &sync.timelines, scope.account_id, &scope, true, true, true).await;
        assert_eq!(result, Err(crate::operations::OperationError::Unavailable));
    });
}
