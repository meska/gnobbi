use matrix_desktop::{AppDirs, NavigationEntry, RailLayout, RailLayouts};
use matrix_domain::{AccountId, RoomId, RoomScope};

fn dirs(name: &str) -> AppDirs {
    let root = std::env::temp_dir().join(format!("rail-layout-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    AppDirs {
        config: root.join("cfg"),
        data: root.join("data"),
        cache: root.join("cache"),
    }
}

fn entries() -> Vec<NavigationEntry> {
    let mk = |id: Option<&str>| NavigationEntry {
        scope: id.map(|id| RoomScope {
            account_id: AccountId::new(1),
            room_id: RoomId::new(id),
        }),
        name: id.unwrap_or("All").into(),
        unread: 0,
        mentions: 0,
        selected: false,
        avatar: None,
    };
    vec![mk(None), mk(Some("a")), mk(Some("b")), mk(Some("c"))]
}

fn shown(layout: &RailLayout) -> Vec<(String, bool)> {
    layout
        .arrange(entries())
        .into_iter()
        .map(|(e, h)| (e.name, h))
        .collect()
}

fn names(v: &[(&str, bool)]) -> Vec<(String, bool)> {
    v.iter().map(|(n, h)| (n.to_string(), *h)).collect()
}

fn current(layout: &RailLayout) -> Vec<String> {
    layout
        .arrange(entries())
        .into_iter()
        .filter_map(|(e, _)| e.scope.map(|s| s.room_id.as_str().to_owned()))
        .collect()
}

#[test]
fn legacy_partial_move_preserves_absent_space_after_restart() {
    let mut l = load_raw("legacy-partial", br#"{"1":{"order":["c","b","a"],"hidden":["b"],"unread":false},"2":{"order":["y","x"],"hidden":[],"unread":false}}"#);
    let before = shown(&l.get(1));
    let mut visible = l.unified();
    for k in [key(1, "b"), key(1, "a"), key(2, "y"), key(2, "x")] {
        if !visible.contains(&k) { visible.push(k); }
    }
    assert!(l.move_unified(&visible, &key(2, "x"), 0));
    let d = dirs("legacy-partial-restart");
    l.save(&d).unwrap();
    let restored = RailLayouts::load(&d);
    assert_eq!(shown(&restored.get(1)), before);
    assert_eq!(restored.unified(), [key(2, "x"), key(1, "c"), key(1, "b"), key(1, "a"), key(2, "y")]);
}

#[test]
fn legacy_hide_does_not_change_global_order() {
    let mut layouts = load_raw("legacy-hide", br#"{"1":{"order":["c","b","a"],"hidden":["b"]},"2":{"order":["y","x"],"hidden":[]}}"#);
    let before = layouts.unified();
    assert_eq!(before, [key(1, "c"), key(1, "b"), key(1, "a"), key(2, "y"), key(2, "x")]);
    let mut b = layouts.get(2);
    b.toggle_hidden("x");
    layouts.set(2, b);
    let d = dirs("legacy-hide-restart");
    layouts.save(&d).unwrap();
    let restored = RailLayouts::load(&d);
    assert_eq!(restored.unified(), before);
    assert_eq!(shown(&restored.get(1)), names(&[("All", false), ("c", false), ("b", true), ("a", false)]));
}

#[test]
fn default_keeps_server_order_and_tutte_first() {
    assert_eq!(
        shown(&RailLayout::default()),
        names(&[("All", false), ("a", false), ("b", false), ("c", false)])
    );
}

#[test]
fn move_and_hide_survive_a_restart() {
    let d = dirs("restart");
    let mut layout = RailLayout::default();
    let cur = current(&layout);
    assert!(layout.shift(&cur, "c", -1));
    let cur = current(&layout);
    assert!(layout.shift(&cur, "c", -1));
    layout.toggle_hidden("b");
    let mut all = RailLayouts::default();
    all.set(7, layout.clone());
    all.save(&d).unwrap();
    // "restart": a new load from disk
    let again = RailLayouts::load(&d).get(7);
    assert_eq!(
        shown(&again),
        names(&[("All", false), ("c", false), ("a", false), ("b", true)])
    );
    assert_eq!(RailLayouts::load(&d).get(8), RailLayout::default()); // other account untouched
}

#[test]
fn edges_do_not_move_and_toggle_shows_again() {
    let mut layout = RailLayout::default();
    let cur = current(&layout);
    assert!(!layout.shift(&cur, "a", -1));
    assert!(!layout.shift(&cur, "c", 1));
    assert!(!layout.shift(&cur, "zz", 1));
    layout.toggle_hidden("a");
    layout.toggle_hidden("a");
    assert_eq!(shown(&layout), shown(&RailLayout::default()));
}

#[test]
fn new_and_vanished_spaces_are_harmless() {
    let mut layout = RailLayout::default();
    let cur = current(&layout);
    layout.shift(&cur, "c", -1); // order a, c, b
    let mut few = entries();
    few.remove(1); // "a" gone
    let out: Vec<_> = layout
        .arrange(few)
        .into_iter()
        .map(|(e, _)| e.name)
        .collect();
    assert_eq!(out, ["All", "c", "b"]);
}

fn load_raw(name: &str, raw: &[u8]) -> RailLayouts {
    let d = dirs(name);
    std::fs::create_dir_all(&d.config).unwrap();
    std::fs::write(d.config.join("rail-layout.json"), raw).unwrap();
    RailLayouts::load(&d)
}

#[test]
fn corrupt_files_fall_back_to_default_order() {
    for (i, raw) in [&b"{not json"[..], b"[]", b"42", b"", b"null", b"\xff\xfe"]
        .iter()
        .enumerate()
    {
        let l = load_raw(&format!("bad{i}"), raw);
        assert_eq!(l, RailLayouts::default(), "{raw:?}");
        assert_eq!(shown(&l.get(1)), shown(&RailLayout::default()));
    }
}

#[test]
fn invalid_fields_reset_only_that_field() {
    let l = load_raw(
        "fields",
        br#"{"1":{"order":["c",3],"hidden":["a"]},"2":{"order":["b","b"],"hidden":"x"},"3":{"order":["c","a"],"hidden":[null]},"x":{},"4":5}"#,
    );
    assert_eq!(
        shown(&l.get(1)),
        names(&[("All", false), ("a", true), ("b", false), ("c", false)])
    ); // bad order only
    assert_eq!(shown(&l.get(2)), shown(&RailLayout::default())); // duplicate and wrong type
    assert_eq!(
        shown(&l.get(3)),
        names(&[("All", false), ("c", false), ("a", false), ("b", false)])
    ); // bad hidden only
    assert_eq!(shown(&l.get(4)), shown(&RailLayout::default()));
}

#[test]
fn only_hidden_spaces_never_remove_tutte() {
    let mut layout = RailLayout::default();
    for id in ["a", "b", "c"] {
        layout.toggle_hidden(id);
    }
    let out = shown(&layout);
    assert_eq!(out[0], ("All".to_string(), false));
    assert!(out[1..].iter().all(|(_, h)| *h));
}

fn order(layout: &RailLayout) -> Vec<String> {
    current(layout)
}

#[test]
fn move_to_start_end_and_same_position() {
    let mut l = RailLayout::default();
    let cur = current(&l);
    assert!(l.move_to(&cur, "c", 0));
    assert_eq!(order(&l), ["c", "a", "b"]);
    let cur = current(&l);
    assert!(l.move_to(&cur, "c", 2));
    assert_eq!(order(&l), ["a", "b", "c"]);
    let before = l.clone();
    assert!(!l.move_to(&current(&l), "b", 1));
    assert_eq!(l, before);
}

#[test]
fn move_to_counts_hidden_spaces_and_keeps_them_hidden() {
    let mut l = RailLayout::default();
    l.toggle_hidden("b");
    // a, b(hidden), c: dropping "a" after the hidden one lands at index 2
    assert!(l.move_to(&current(&l), "a", 2));
    assert_eq!(
        shown(&l),
        names(&[("All", false), ("b", true), ("c", false), ("a", false)])
    );
    assert!(l.move_to(&current(&l), "a", 1));
    assert_eq!(
        shown(&l),
        names(&[("All", false), ("b", true), ("a", false), ("c", false)])
    );
}

#[test]
fn move_to_invalid_indices_change_nothing() {
    let mut l = RailLayout::default();
    let before = l.clone();
    let cur = current(&l);
    assert!(!l.move_to(&cur, "a", 3));
    assert!(!l.move_to(&cur, "a", usize::MAX));
    assert!(!l.move_to(&cur, "zz", 0));
    assert!(!l.move_to(&[], "a", 0));
    assert_eq!(l, before);
}

// «Organizza spazi» in the unified view: one order for the spaces of every account (`"unified"` in the file), `hidden` per account.
// API under test: `RailLayouts::unified() -> Vec<(u64, String)>` and
// `RailLayouts::move_unified(&mut self, current: &[(u64, String)], key: &(u64, String), to: usize) -> bool`
// (`current` = the saved list plus new spaces at the end, absent accounts included).
fn key(account: u64, id: &str) -> (u64, String) {
    (account, id.to_owned())
}

fn file(d: &AppDirs) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(d.config.join("rail-layout.json")).unwrap()).unwrap()
}

fn mixed() -> Vec<(u64, String)> {
    vec![key(1, "a1"), key(2, "b1"), key(1, "a2"), key(2, "b2")]
}

#[test]
fn observed_projection_survives_restart_and_moves_of_the_other_account() {
    for (owner, other) in [(1, 2), (2, 1)] {
        let d = dirs(&format!("observed-{owner}"));
        let mut layouts = RailLayouts::default();
        let mut saved = layouts.get(owner);
        saved.toggle_hidden("absent");
        saved.unread = true;
        assert!(saved.move_to(&["first".into(), "absent".into()], "absent", 0));
        layouts.set(owner, saved);
        assert!(layouts.observe_unified([key(other, "one"), key(owner, "second"), key(other, "two")]));
        let expected = vec![key(owner, "absent"), key(owner, "first"), key(owner, "second")];
        for restart in [false, true] {
            if restart {
                layouts.save(&d).unwrap();
                layouts = RailLayouts::load(&d);
            }
            let before = layouts.get(owner);
            assert!(before.unread);
            assert_eq!(layouts.unified().into_iter().filter(|k| k.0 == owner).collect::<Vec<_>>(), expected);
            layouts.save(&d).unwrap();
            let saved = file(&d);
            assert_eq!(saved[owner.to_string()]["order"], serde_json::json!(["absent", "first", "second"]));
            assert_eq!(saved[owner.to_string()]["hidden"], serde_json::json!(["absent"]));
            let order = layouts.unified();
            let moved = if restart { "one" } else { "two" };
            assert!(layouts.move_unified(&order, &key(other, moved), 0));
            assert_eq!(layouts.get(owner), before);
        }
        layouts.save(&d).unwrap();
        assert_eq!(RailLayouts::load(&d).get(owner), layouts.get(owner));
    }
}

#[test]
fn single_account_move_of_a_new_space_is_preserved_in_unified_view() {
    let d = dirs("unified-new-single");
    let mut layouts = RailLayouts::default();
    let initial = vec![key(1, "a1"), key(1, "a2"), key(2, "b1")];
    assert!(layouts.move_unified(&initial, &key(2, "b1"), 0));
    let mut a = layouts.get(1);
    let current = vec!["a1".into(), "a2".into(), "a3".into()];
    assert!(a.move_to(&current, "a3", 0));
    layouts.set(1, a);
    let saved = layouts.unified();
    let projection: Vec<_> = saved.iter().filter(|k| k.0 == 1).map(|k| k.1.as_str()).collect();
    assert_eq!(projection, ["a3", "a1", "a2"]);
    layouts.save(&d).unwrap();
    let before = file(&d)["1"].clone();
    let now = layouts.unified();
    assert!(layouts.move_unified(&now, &key(2, "b1"), now.len() - 1));
    layouts.save(&d).unwrap();
    assert_eq!(file(&d)["1"], before);
}

#[test]
fn the_unified_order_survives_a_restart_and_a_bad_value_resets_only_itself() {
    let d = dirs("unified-restart");
    let mut layouts = RailLayouts::default();
    assert!(layouts.move_unified(&mixed(), &key(2, "b2"), 0));
    layouts.save(&d).unwrap();
    assert_eq!(RailLayouts::load(&d).unified(), [key(2, "b2"), key(1, "a1"), key(2, "b1"), key(1, "a2")]);
    let bad = load_raw("unified-bad", br#"{"1":{"order":["a1"],"hidden":[],"unread":false},"unified":"x"}"#);
    assert!(bad.unified().is_empty());
    assert_eq!(current(&bad.get(1)), ["a", "b", "c"], "order is read from entries() of account 1: unknown id a1 leaves server order");
}

#[test]
fn moving_a_space_of_b_changes_only_b_and_the_projection_matches_each_order() {
    let d = dirs("unified-b");
    let mut layouts = RailLayouts::default();
    layouts.move_unified(&mixed(), &key(1, "a1"), 3);
    layouts.save(&d).unwrap();
    let before = file(&d);
    let mut layouts = RailLayouts::load(&d);
    let now = layouts.unified();
    assert!(layouts.move_unified(&now, &key(2, "b2"), 0));
    layouts.save(&d).unwrap();
    let after = file(&d);
    // A moved only relative to B, so its own order is the same; B's order follows the unified list.
    assert_eq!(after["1"], before["1"]);
    assert_eq!(after["2"]["order"], serde_json::json!(["b2", "b1"]));
    // Invariant: the projection of "unified" on each account is its "order".
    for (acct, want) in [("1", vec!["a2", "a1"]), ("2", vec!["b2", "b1"])] {
        let proj: Vec<&str> = after["unified"].as_array().unwrap().iter().filter(|k| k[0].to_string() == acct).map(|k| k[1].as_str().unwrap()).collect();
        assert_eq!(proj, want);
        assert_eq!(after[acct]["order"], serde_json::json!(want));
    }
}

#[test]
fn hiding_a_space_of_b_leaves_a_and_the_unified_order_byte_identical() {
    let d = dirs("unified-hide");
    let mut layouts = RailLayouts::default();
    layouts.move_unified(&mixed(), &key(1, "a1"), 3);
    layouts.save(&d).unwrap();
    let before = file(&d);
    let mut layouts = RailLayouts::load(&d);
    let mut b = layouts.get(2);
    b.toggle_hidden("b1");
    layouts.set(2, b);
    layouts.save(&d).unwrap();
    let after = file(&d);
    assert_eq!(after["1"], before["1"]);
    assert_eq!(after["unified"], before["unified"]);
    assert_eq!(after["2"]["hidden"], serde_json::json!(["b1"]));
}

#[test]
fn the_key_of_an_account_that_is_not_running_keeps_its_place_after_a_move() {
    let mut layouts = RailLayouts::default();
    let saved = vec![key(1, "a1"), key(3, "c1"), key(2, "b1")];
    assert!(layouts.move_unified(&saved, &key(1, "a1"), 2));
    assert_eq!(layouts.unified(), [key(3, "c1"), key(2, "b1"), key(1, "a1")]);
}
