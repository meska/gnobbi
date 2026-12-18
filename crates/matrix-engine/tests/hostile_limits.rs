//! RED tests for the table/details limits of `rich_text` (card t_90fcd22a). Contract under test: HTML past the limits is
//! REFUSED (empty text, no spans, no mentions), so every caller falls back to the plain body, exactly as for an event
//! without `formatted_body` (`message_rich`/`caption_rich` already do `if !text.trim().is_empty()`; the chat-list preview
//! is covered in `notify.rs` tests). All paths that draw a `formatted_body` (bubble, reply/quote, caption, chat-list preview,
//! search, notification, topic) go through `rich_text::flatten`, so the limit is tested there.
//! Limits proposed by the diagnosis (t_7c1c967a): nesting of table/details containers <= 4, cells (`<td>`/`<th>`) <= 200,
//! output lines <= ~200 (not tested at the exact edge: only far above).
//! Run: `cargo test -p matrix-engine --features sdk --test hostile_limits`
//! Extreme depth runs on the 64 MiB worker thread; a stack overflow would abort the whole process.
#![cfg(feature = "sdk")]
#[path = "hostile_html.rs"]
mod hostile_html;
use hostile_html::{hostile_chain, hostile_chain_table, hostile_tree};
use matrix_engine::rich_text::{MentionCtx, from_html, from_html_mentions, topic};
use std::time::{Duration, Instant};

const MAX_NEST: usize = 4;
const MAX_CELLS: usize = 200;

/// True when the HTML is refused: nothing to draw, the caller shows the plain body.
fn refused(html: &str) -> bool {
    let users = Default::default();
    let (text, spans, mentions) = from_html_mentions(html, &MentionCtx { users: &users, me: "", at_room: false });
    text.trim().is_empty() && spans.is_empty() && mentions.is_empty()
}

fn kept(html: &str) -> String {
    from_html(html).0
}

#[test]
fn tree_depth_7_is_refused_quickly() {
    let html = hostile_tree(7);
    let t = Instant::now();
    assert!(refused(&html), "tree7 kept {} glyphs (expected refusal)", kept(&html).matches('✼').count());
    assert!(t.elapsed() < Duration::from_secs(2), "took {:?}", t.elapsed());
}

#[test]
fn topic_with_hostile_html_shows_the_plain_text() {
    // the topic path: refused HTML => the plain topic, not the flattened rows
    assert_eq!(topic("✼", Some(&hostile_tree(7))).text, "✼");
}

#[test]
fn extreme_depth_is_refused_without_panic() {
    for html in [hostile_chain(1500), hostile_chain_table(1500), hostile_tree(9)] {
        assert!(refused(&html), "html of {} bytes kept: {:?}", html.len(), kept(&html).chars().take(20).collect::<String>());
    }
}

#[test]
fn small_table_and_details_render_as_before() {
    assert_eq!(kept("<table><tr><td>a</td><td>b</td></tr></table>"), "a b");
    assert_eq!(kept("<details><summary>s</summary>t</details>"), "s\nt");
    assert_eq!(kept("<table><tr><td><details><summary>s</summary>t</details></td></tr></table>"), "s\nt");
}

#[test]
fn nesting_at_the_limit_is_kept_and_one_above_is_refused() {
    for (name, make) in [("details", hostile_chain as fn(usize) -> String), ("table", hostile_chain_table)] {
        assert!(kept(&make(MAX_NEST)).contains('✼'), "{name} x{MAX_NEST} must be kept");
        assert!(refused(&make(MAX_NEST + 1)), "{name} x{} must be refused", MAX_NEST + 1);
    }
}

#[test]
fn cells_at_the_limit_are_kept_and_one_above_is_refused() {
    let wide = |n: usize| format!("<table><tr>{}</tr></table>", "<td>✼</td>".repeat(n));
    assert_eq!(kept(&wide(MAX_CELLS)).matches('✼').count(), MAX_CELLS);
    assert!(refused(&wide(MAX_CELLS + 1)));
    let rows = |n: usize| format!("<table>{}</table>", "<tr><td>✼</td></tr>".repeat(n));
    assert!(refused(&rows(MAX_CELLS + 1)));
}

#[test]
fn a_table_cell_with_thousands_of_lines_is_refused() {
    assert!(refused(&format!("<table><tr><td>{}</td></tr></table>", "✼<br>".repeat(5000))));
}
