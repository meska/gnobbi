use super::*;
use serde_json::json;

fn msg(id: &str, sender: &str, ts: u64, body: &str) -> Value {
    json!({"type":"m.room.message","event_id":id,"sender":sender,"origin_server_ts":ts,"content":{"msgtype":"m.text","body":body}})
}

fn edit(id: &str, of: &str, sender: &str, ts: u64, body: &str) -> Value {
    json!({"type":"m.room.message","event_id":id,"sender":sender,"origin_server_ts":ts,"content":{
        "msgtype":"m.text","body":format!("* {body}"),"m.new_content":{"msgtype":"m.text","body":body},
        "m.relates_to":{"rel_type":"m.replace","event_id":of}}})
}

fn ids(hits: &[MessageHit]) -> Vec<&str> {
    hits.iter().map(|h| h.event_id.as_str()).collect()
}

#[test]
fn ranges_ignore_case_and_accents_and_are_byte_ranges_of_the_text() {
    let text = "Perché è già CAFÉ, cafe";
    let found = find_ranges(text, "cafe");
    let words: Vec<&str> = found.iter().map(|r| &text[r.clone()]).collect();
    assert_eq!(words, ["CAFÉ", "cafe"]);
    assert_eq!(find_ranges(text, "PERCHE").len(), 1);
    assert!(find_ranges(text, "").is_empty());
    assert!(find_ranges(text, "zebra").is_empty());
}

#[test]
fn local_hits_use_the_latest_edit_drop_redacted_and_sort_newest_first() {
    let events = vec![
        msg("$a", "@al:s", 10, "ciao mondo"),
        msg("$b", "@al:s", 20, "altro testo"),
        edit("$e1", "$b", "@al:s", 25, "ciao dopo la modifica"),
        msg("$c", "@bo:s", 30, "ciao da bob"),
        json!({"type":"m.room.redaction","event_id":"$r","sender":"@bo:s","redacts":"$c","origin_server_ts":31,"content":{}}),
        msg("$d", "@bo:s", 40, "CIAO"),
        // An edit by someone else is not an edit: the original text stays.
        edit("$e2", "$d", "@al:s", 41, "niente"),
        json!({"type":"m.room.message","event_id":"$x","sender":"@al:s","origin_server_ts":50,"content":{},
               "unsigned":{"redacted_because":{"type":"m.room.redaction"}}}),
    ];
    let hits = local_hits(&events, "ciao");
    assert_eq!(ids(&hits), ["$d", "$b", "$a"]);
    assert_eq!(hits[1].excerpt, "ciao dopo la modifica");
    assert_eq!(hits[1].matches.len(), 1);
    assert_eq!(hits[1].matches[0], 0..4);
    // The old text of an edited message no longer matches.
    assert!(local_hits(&events, "altro").is_empty());
}

#[test]
fn local_hits_mark_thread_replies_and_flatten_lines() {
    let mut reply = msg("$t", "@al:s", 5, "riga uno\nriga due");
    reply["content"]["m.relates_to"] = json!({"rel_type":"m.thread","event_id":"$root"});
    let hits = local_hits(&[reply], "due");
    assert_eq!(hits[0].thread_root.as_deref(), Some("$root"));
    assert_eq!(hits[0].excerpt, "riga uno riga due");
    assert_eq!(hits[0].matches.len(), 1);
    assert_eq!(hits[0].matches[0], 14..17);
}

#[test]
fn long_bodies_are_cut_around_the_first_match() {
    let body = format!("{} ago {}", "x ".repeat(300), "y ".repeat(300));
    let hit = &local_hits(&[msg("$a", "@al:s", 1, &body)], "ago")[0];
    assert!(hit.excerpt.starts_with('…'));
    assert!(hit.excerpt.chars().count() <= EXCERPT_CHARS + 1);
    assert_eq!(&hit.excerpt[hit.matches[0].clone()], "ago");
}

#[test]
fn server_hits_keep_server_order_skip_edits_and_dedupe() {
    // The server stems («corsa» for «correre»): no local «contains» check on its results.
    let results = vec![
        msg("$2", "@al:s", 20, "ho fatto una corsa"),
        edit("$e", "$2", "@al:s", 21, "ho fatto una corsa lunga"),
        msg("$1", "@al:s", 10, "ho fatto una corsa"),
        msg("$2", "@al:s", 20, "ho fatto una corsa"),
    ];
    let hits = server_hits(&results, "correre");
    assert_eq!(ids(&hits), ["$2", "$1"]);
    assert!(hits[0].matches.is_empty());
}

#[test]
fn results_carry_the_partial_flag_of_the_cache() {
    let p = Paging { term: "x".into(), source: Some(MessageSource::LocalCache), partial: true, ..Paging::default() };
    assert!(matches!(results(&p), MessageSearchState::Results { partial: true, .. }));
    assert!(matches!(results(&Paging::default()), MessageSearchState::Results { partial: false, .. }));
}

#[test]
fn every_word_must_be_in_the_message_and_each_is_marked() {
    let events = [msg("$a", "@al:s", 1, "Il mondo dice ciao"), msg("$b", "@al:s", 2, "solo ciao")];
    let hits = local_hits(&events, "ciao mon");
    assert_eq!(ids(&hits), ["$a"]);
    let marked: Vec<&str> = hits[0].matches.iter().map(|r| &hits[0].excerpt[r.clone()]).collect();
    assert_eq!(marked, ["mon", "ciao"]);
    assert!(word_ranges("ciao ciao", "ci ia").len() == 2);
}

#[test]
fn excerpts_are_plain_text_without_html_tags() {
    let html = r#"Il quasar <img data-mx-emoticon height="32" src="mxc://s/abc" alt=":party:"> piace a <b>tutti</b>"#;
    let hits = server_hits(&[msg("$h", "@al:s", 10, html)], "quasar");
    assert_eq!(hits[0].excerpt, "Il quasar piace a tutti");
    assert_eq!(&hits[0].excerpt[hits[0].matches[0].clone()], "quasar");
    // A lone «<» in a sentence is text, not a tag.
    let hits = server_hits(&[msg("$m", "@al:s", 11, "se a < b e b > c allora")], "allora");
    assert_eq!(hits[0].excerpt, "se a < b e b > c allora");
    let local = local_hits(&[msg("$l", "@al:s", 12, "ciao <img src=\"mxc://s/x\"> mondo")], "mondo");
    assert_eq!(local[0].excerpt, "ciao mondo");
}

#[test]
fn text_between_angle_brackets_that_is_not_html_stays_searchable_and_visible() {
    for (body, term, shown) in [
        ("usa Vec<String> e Option<T> qui", "string", "usa Vec<String> e Option<T> qui"),
        ("premi <Invio> per mandare", "invio", "premi <Invio> per mandare"),
        ("scrivi a Mario <mario@example.com> domani", "example", "scrivi a Mario <mario@example.com> domani"),
        ("vedi <https://example.org/pagina> grazie", "pagina", "vedi <https://example.org/pagina> grazie"),
        ("if a <b && c> d allora", "allora", "if a <b && c> d allora"),
        ("se a <b c> d allora", "allora", "se a <b c> d allora"),
        ("ciao <b>forte</b> <a href=\"https://x.y\">link</a><br/>fine", "forte", "ciao forte link fine"),
    ] {
        let local = local_hits(&[msg("$l", "@al:s", 1, body)], term);
        let server = server_hits(&[msg("$s", "@al:s", 2, body)], term);
        assert_eq!(local.len(), 1, "local: {body}");
        assert_eq!((local[0].excerpt.as_str(), server[0].excerpt.as_str()), (shown, shown), "{body}");
    }
}

#[test]
fn words_inside_bracketed_text_are_searchable_but_tag_attributes_are_not() {
    for (body, term) in [("if a <b && c> d allora", "&&"), ("if a <b && c> d allora", "c> d"), ("x <b && c> y", "x c")] {
        assert_eq!(local_hits(&[msg("$l", "@al:s", 1, body)], term).len(), 1, "{body} / {term}");
    }
    let tagged = "<a href=\"https://x.y/segreto\">link</a>";
    assert!(local_hits(&[msg("$l", "@al:s", 1, tagged)], "segreto").is_empty());
}
