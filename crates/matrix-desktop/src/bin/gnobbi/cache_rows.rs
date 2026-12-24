//! Debug mode, «Cache» in room info: the labelled values and the text «Copy» puts on the clipboard.
use chrono::TimeZone;
use matrix_desktop::i18n;
use matrix_engine::room_cache::{KnownEvent, RoomCache};

fn yes_no(v: bool) -> String {
    i18n::t(if v { "Yes" } else { "No" }).to_owned()
}

/// One line of the section. `event`: the whole event ID, when the value is a known event (the section shows it shortened).
pub struct Row {
    pub label: String,
    pub value: String,
    pub event: Option<String>,
    /// The known event's date, empty when it has none.
    pub date: String,
}

/// The ID cut in the middle for display («$abcdef…vwxyz»); short IDs are untouched. Works on chars, never on bytes.
pub fn shorten_id(id: &str) -> String {
    const HEAD: usize = 7;
    const TAIL: usize = 5;
    let n = id.chars().count();
    if n <= HEAD + TAIL + 1 {
        return id.to_owned();
    }
    id.chars().take(HEAD).chain(['…']).chain(id.chars().skip(n - TAIL)).collect()
}

/// The date of a known event, empty when it has none.
fn date<Tz: TimeZone>(e: &KnownEvent, tz: &Tz, p: &matrix_desktop::time_fmt::Patterns) -> String {
    e.ts.map(|ms| matrix_desktop::time_fmt::date_time_in(ms, tz, p)).unwrap_or_default()
}

fn event<Tz: TimeZone>(label: &str, e: Option<&KnownEvent>, tz: &Tz, p: &matrix_desktop::time_fmt::Patterns) -> Row {
    let label = i18n::t(label).to_owned();
    let Some(e) = e else { return Row { label, value: i18n::t("None").to_owned(), event: None, date: String::new() } };
    let date = date(e, tz, p);
    let value = if date.is_empty() { e.event_id.clone() } else { format!("{} · {date}", e.event_id) };
    Row { label, value, event: Some(e.event_id.clone()), date }
}

pub fn rows<Tz: TimeZone>(c: &RoomCache, tz: &Tz, p: &matrix_desktop::time_fmt::Patterns) -> Vec<Row> {
    let row = |k: &str, v: String| Row { label: i18n::t(k).to_owned(), value: v, event: None, date: String::new() };
    vec![
        row("Events in memory", c.in_memory.to_string()),
        row("Events on disk", c.on_disk.to_string()),
        event("First known event", c.first.as_ref(), tz, p),
        event("Last known event", c.last.as_ref(), tz, p),
        row("Back token", yes_no(c.back_token)),
        row("Forward token", yes_no(c.forward_token)),
        row("Start of history reached", c.start_reached.map_or_else(|| i18n::t("unknown").to_owned(), yes_no)),
        row("Indexed messages", c.indexed.map_or_else(|| i18n::t("None").to_owned(), |n| n.to_string())),
    ]
}

/// One «label: value» line per row.
pub fn summary(rows: &[Row]) -> String {
    rows.iter().map(|r| format!("{}: {}", r.label, r.value)).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cache() -> RoomCache {
        RoomCache {
            in_memory: 3,
            on_disk: 40,
            first: Some(KnownEvent { event_id: "$a".into(), ts: Some(0) }),
            last: Some(KnownEvent { event_id: "$z".into(), ts: None }),
            back_token: true,
            forward_token: false,
            start_reached: Some(false),
            indexed: Some(12),
        }
    }

    #[test]
    fn every_value_is_in_the_rows_and_in_the_copied_text() {
        let rows = rows(&cache(), &chrono::Utc, &matrix_desktop::time_fmt::Patterns::fallback());
        assert_eq!(rows.len(), 8);
        assert_eq!(rows[2].event.as_deref(), Some("$a"));
        let text = summary(&rows);
        assert_eq!(text.lines().count(), 8);
        for v in ["3", "40", "$a · 01/01/70 00:00", "$z", "12"] {
            assert!(text.lines().any(|l| l.ends_with(&format!(": {v}"))), "{v} missing: {text}");
        }
    }

    #[test]
    fn long_ids_are_cut_in_the_middle_short_ones_stay() {
        assert_eq!(shorten_id(""), "");
        assert_eq!(shorten_id("$abc"), "$abc");
        let thirteen = "$123456789abc";
        assert_eq!(shorten_id(thirteen), thirteen);
        let long = format!("${}", "abcdef0123456789".repeat(3));
        assert_eq!(shorten_id(&long), "$abcdef…56789");
        assert_eq!(shorten_id(&long).chars().count(), 13);
        // Multibyte: cut on chars, no panic, the cut lands inside a codepoint sequence of 3-byte chars.
        let wide = format!("{}{}{}", "é".repeat(8), "漢".repeat(10), "ü".repeat(6));
        assert_eq!(shorten_id(&wide), format!("{}…{}", "é".repeat(7), "ü".repeat(5)));
        assert_eq!(shorten_id(&"😀".repeat(13)), "😀".repeat(13));
        assert_eq!(shorten_id(&"😀".repeat(14)), format!("{}…{}", "😀".repeat(7), "😀".repeat(5)));
    }

    #[test]
    fn nothing_known_still_has_every_row() {
        let rows = rows(&RoomCache::default(), &chrono::Utc, &matrix_desktop::time_fmt::Patterns::fallback());
        assert_eq!(rows.len(), 8);
        assert_eq!((rows[2].value.as_str(), rows[6].value.as_str(), rows[7].value.as_str()), ("None", "unknown", "None"));
    }

    /// The reference room: 120 events on disk, 40 in memory, older history still to fetch.
    #[test]
    fn the_reference_room_shows_and_copies_its_numbers() {
        let ms = |s: u64| s * 1000;
        let mut c = RoomCache {
            in_memory: 40,
            on_disk: 120,
            first: Some(KnownEvent { event_id: "$first".into(), ts: Some(ms(86_400)) }),
            last: Some(KnownEvent { event_id: "$last".into(), ts: Some(ms(172_800)) }),
            back_token: true,
            forward_token: false,
            start_reached: Some(false),
            indexed: Some(118),
        };
        let p = matrix_desktop::time_fmt::Patterns::fallback();
        let want = |c: &RoomCache| summary(&rows(c, &chrono::Utc, &p));
        let text = want(&c);
        for line in [
            "Events in memory: 40",
            "Events on disk: 120",
            "First known event: $first · 02/01/70 00:00",
            "Last known event: $last · 03/01/70 00:00",
            "Back token: Yes",
            "Forward token: No",
            "Start of history reached: No",
            "Indexed messages: 118",
        ] {
            assert!(text.lines().any(|l| l == line), "{line} missing: {text}");
        }
        // History finished: no back token, start reached.
        c.back_token = false;
        c.start_reached = Some(true);
        let done = want(&c);
        assert!(done.contains("Back token: No") && done.contains("Start of history reached: Yes"), "{done}");
        // No index yet: «None», never a blank or a false «0», and the rest is untouched.
        c.indexed = None;
        assert!(want(&c).contains("Indexed messages: None"));
    }
}
