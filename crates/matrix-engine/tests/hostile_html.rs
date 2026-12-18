//! Hostile `formatted_body` generator and a measurement probe for `rich_text::from_html`.
//! Reusable from other tests with `#[path = "hostile_html.rs"] mod hostile_html;`.
//! Probe: `HOSTILE_KIND=tree|chain|chain_table HOSTILE_N=<depth> cargo test -p matrix-engine --features sdk --test hostile_html -- --ignored --nocapture`
//! (one case per process: a stack overflow aborts the whole process).
#![cfg(feature = "sdk")]
#![allow(dead_code)]

/// A hostile event: a binary tree of `<table><tr><td>`; the left cell holds `<details><summary>✼</summary>` with the
/// next level, the right cell the next level directly. Leaves: `<table><tr><td>✼</td><td>✼</td></tr></table>`.
/// `depth` 0 = a leaf; leaves = 2^depth.
pub fn hostile_tree(depth: u32) -> String {
    if depth == 0 {
        return "<table><tr><td>✼</td><td>✼</td></tr></table>".into();
    }
    let sub = hostile_tree(depth - 1);
    format!("<table><tr><td><details><summary>✼</summary>{sub}</details></td><td>{sub}</td></tr></table>")
}

/// A single path of `depth` nested `<details>` (no fan-out), to probe recursion depth within the 64 KiB event limit.
pub fn hostile_chain(depth: usize) -> String {
    format!("{}✼{}", "<details><summary>✼</summary>".repeat(depth), "</details>".repeat(depth))
}

/// A single path of `depth` nested `<table><tr><td>`.
pub fn hostile_chain_table(depth: usize) -> String {
    format!("{}✼{}", "<table><tr><td>".repeat(depth), "</td></tr></table>".repeat(depth))
}

fn hwm_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("VmHWM:")).and_then(|l| l.split_whitespace().nth(1)?.parse().ok()))
        .unwrap_or(0)
}

#[test]
fn tree_has_two_pow_depth_leaf_tables() {
    assert_eq!(hostile_tree(3).matches("<td>✼</td><td>✼</td>").count(), 8);
    assert_eq!(hostile_tree(7).matches("<details>").count(), 127);
}

#[test]
#[ignore = "probe: needs HOSTILE_KIND and HOSTILE_N"]
fn probe() {
    let kind = std::env::var("HOSTILE_KIND").unwrap_or_else(|_| "tree".into());
    let n: usize = std::env::var("HOSTILE_N").ok().and_then(|v| v.parse().ok()).unwrap_or(7);
    let html = match kind.as_str() {
        "chain" => hostile_chain(n),
        "chain_table" => hostile_chain_table(n),
        "chain_i" => format!("{}✼{}", "<i>".repeat(n), "</i>".repeat(n)),
        "wide" => format!("<table><tr>{}</tr></table>", "<td>✼</td>".repeat(n)),
        "rows" => format!("<table>{}</table>", "<tr><td>✼</td></tr>".repeat(n)),
        _ => hostile_tree(n as u32),
    };
    let before = hwm_kib();
    let t = std::time::Instant::now();
    let (text, spans) = matrix_engine::rich_text::from_html(&html);
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    let lines: Vec<&str> = text.lines().collect();
    println!(
        "PROBE kind={kind} n={n} html_bytes={} from_html_ms={ms:.2} text_bytes={} lines={} blank_lines={} max_line_chars={} glyphs={} spans={} hwm_kib_before={before} hwm_kib_after={}",
        html.len(),
        text.len(),
        lines.len(),
        lines.iter().filter(|l| l.trim().is_empty()).count(),
        lines.iter().map(|l| l.chars().count()).max().unwrap_or(0),
        text.matches('✼').count(),
        spans.len(),
        hwm_kib(),
    );
    if std::env::var("HOSTILE_DUMP").is_ok() {
        println!("TEXT<<<\n{text}\n>>>");
    }
}
