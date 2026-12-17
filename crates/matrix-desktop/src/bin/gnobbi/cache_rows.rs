//! Debug mode, «Cache» in room info: the labelled values and the text «Copy» puts on the clipboard.
use chrono::TimeZone;
use matrix_desktop::i18n;
use matrix_engine::room_cache::{KnownEvent, RoomCache};

fn yes_no(v: bool) -> String {
    i18n::t(if v { "Yes" } else { "No" }).to_owned()
}

fn event<Tz: TimeZone>(e: Option<&KnownEvent>, tz: &Tz, p: &matrix_desktop::time_fmt::Patterns) -> String {
    let Some(e) = e else { return i18n::t("None").to_owned() };
    match e.ts.map(|ms| matrix_desktop::time_fmt::date_time_in(ms, tz, p)).filter(|d| !d.is_empty()) {
        Some(date) => format!("{} · {date}", e.event_id),
        None => e.event_id.clone(),
    }
}

pub fn rows<Tz: TimeZone>(c: &RoomCache, tz: &Tz, p: &matrix_desktop::time_fmt::Patterns) -> Vec<(String, String)> {
    let row = |k: &str, v: String| (i18n::t(k).to_owned(), v);
    vec![
        row("Events in memory", c.in_memory.to_string()),
        row("Events on disk", c.on_disk.to_string()),
        row("First known event", event(c.first.as_ref(), tz, p)),
        row("Last known event", event(c.last.as_ref(), tz, p)),
        row("Back token", yes_no(c.back_token)),
        row("Forward token", yes_no(c.forward_token)),
        row("Start of history reached", c.start_reached.map_or_else(|| i18n::t("unknown").to_owned(), yes_no)),
        row("Indexed messages", c.indexed.unwrap_or(0).to_string()),
    ]
}

/// One «label: value» line per row.
pub fn summary(rows: &[(String, String)]) -> String {
    rows.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("\n")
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
        let text = summary(&rows);
        assert_eq!(text.lines().count(), 8);
        for v in ["3", "40", "$a · 01/01/70 00:00", "$z", "12"] {
            assert!(text.lines().any(|l| l.ends_with(&format!(": {v}"))), "{v} missing: {text}");
        }
    }

    #[test]
    fn nothing_known_still_has_every_row() {
        let rows = rows(&RoomCache::default(), &chrono::Utc, &matrix_desktop::time_fmt::Patterns::fallback());
        assert_eq!(rows.len(), 8);
        assert_eq!((rows[2].1.as_str(), rows[6].1.as_str(), rows[7].1.as_str()), ("None", "unknown", "0"));
    }
}
