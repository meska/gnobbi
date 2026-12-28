//! Days of the «go to date» calendar: which instant a local day starts at, the bounds of a month and the days a room can be asked
//! for. A day is a wall-clock day in the zone (23 or 25 hours across a DST switch), never a 24 h block.
use chrono::{DateTime, Datelike, NaiveDate, NaiveTime, TimeZone};
use std::ops::RangeInclusive;

/// First instant of `date` in `tz`, in ms since the epoch: the moment the local date becomes `date`, whether midnight exists
/// once, twice or not at all. Searched on the UTC -> local side only, which is never ambiguous (`from_local_datetime` of
/// `chrono::Local` gives the later of two midnights in America/Havana).
pub fn day_start_ms<Tz: TimeZone>(tz: &Tz, date: NaiveDate) -> u64 {
    let midnight = date.and_time(NaiveTime::MIN).and_utc().timestamp();
    // No zone is two days away from UTC.
    let (mut low, mut high) = (midnight - 2 * 86_400, midnight + 2 * 86_400);
    while low < high {
        let mid = low + (high - low) / 2;
        match DateTime::from_timestamp(mid, 0) {
            Some(at) if at.with_timezone(tz).date_naive() < date => low = mid + 1,
            _ => high = mid,
        }
    }
    u64::try_from(low).unwrap_or(0) * 1000
}

/// The start of every day of the month, plus the start of the next month: day `n` (from 1) is `bounds[n - 1]..bounds[n]`.
/// Empty for a month that does not exist.
pub fn month_bounds<Tz: TimeZone>(tz: &Tz, year: i32, month: u32) -> Vec<u64> {
    let Some(first) = NaiveDate::from_ymd_opt(year, month, 1) else { return Vec::new() };
    let mut bounds: Vec<u64> = first.iter_days().take_while(|d| d.month() == month).map(|d| day_start_ms(tz, d)).collect();
    if let Some(next) = first.checked_add_months(chrono::Months::new(1)) {
        bounds.push(day_start_ms(tz, next));
    }
    bounds
}

/// The days that can be picked: from the room's first event to today. Anything outside is disabled.
pub fn valid_days<Tz: TimeZone>(tz: &Tz, first_ms: u64, now_ms: u64) -> Option<RangeInclusive<NaiveDate>> {
    let day = |ms: u64| Some(DateTime::from_timestamp_millis(i64::try_from(ms).ok()?)?.with_timezone(tz).date_naive());
    let (first, today) = (day(first_ms)?, day(now_ms)?);
    // A server clock ahead of ours must not empty the calendar.
    Some(first.min(today)..=today)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, MappedLocalTime, NaiveDateTime, Utc};

    /// Europe/Rome-like zone of one year, built by hand so the tests do not depend on the machine: +1, +2 between the two
    /// instants; `jump_at_midnight` moves the spring switch to local midnight (as Santiago or Havana do).
    #[derive(Clone, Copy, Debug)]
    struct Zone {
        jump_at_midnight: bool,
    }
    impl Zone {
        fn switches(&self) -> [NaiveDateTime; 2] {
            let at = |m, d, h| NaiveDate::from_ymd_opt(2027, m, d).unwrap().and_hms_opt(h, 0, 0).unwrap();
            // UTC instants.
            [if self.jump_at_midnight { at(3, 27, 23) } else { at(3, 28, 1) }, at(10, 31, 1)]
        }
        fn at(&self, utc: &NaiveDateTime) -> FixedOffset {
            let [on, off] = self.switches();
            FixedOffset::east_opt(if *utc >= on && *utc < off { 7200 } else { 3600 }).unwrap()
        }
    }
    impl TimeZone for Zone {
        type Offset = FixedOffset;
        fn from_offset(_: &FixedOffset) -> Self {
            Zone { jump_at_midnight: false }
        }
        fn offset_from_local_date(&self, _: &NaiveDate) -> MappedLocalTime<FixedOffset> {
            unimplemented!()
        }
        fn offset_from_local_datetime(&self, _: &NaiveDateTime) -> MappedLocalTime<FixedOffset> {
            unimplemented!("days are found from the UTC side")
        }
        fn offset_from_utc_date(&self, _: &NaiveDate) -> FixedOffset {
            unimplemented!()
        }
        fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> FixedOffset {
            self.at(utc)
        }
    }

    const HOUR: u64 = 3_600_000;
    fn date(m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2027, m, d).unwrap()
    }
    fn utc(m: u32, d: u32, h: u32) -> u64 {
        date(m, d).and_hms_opt(h, 0, 0).unwrap().and_utc().timestamp_millis() as u64
    }
    const ROME: Zone = Zone { jump_at_midnight: false };

    #[test]
    fn a_day_starts_at_local_midnight() {
        assert_eq!(day_start_ms(&ROME, date(1, 15)), utc(1, 14, 23));
        assert_eq!(day_start_ms(&ROME, date(7, 15)), utc(7, 14, 22));
        assert_eq!(day_start_ms(&Utc, date(1, 15)), utc(1, 15, 0));
    }

    #[test]
    fn dst_days_last_23_and_25_hours() {
        let march = month_bounds(&ROME, 2027, 3);
        assert_eq!(march.len(), 32);
        assert_eq!(march[28] - march[27], 23 * HOUR);
        let october = month_bounds(&ROME, 2027, 10);
        assert_eq!(october[31] - october[30], 25 * HOUR);
        assert_eq!(october[30] - october[29], 24 * HOUR);
        assert_eq!(march[31], month_bounds(&ROME, 2027, 4)[0]);
        assert!(month_bounds(&ROME, 2027, 13).is_empty());
        assert_eq!(month_bounds(&ROME, 2027, 12).len(), 32);
    }

    #[test]
    fn a_skipped_midnight_starts_the_day_at_the_first_time_that_exists() {
        let zone = Zone { jump_at_midnight: true };
        // 00:00 does not exist on the 28th: the day starts at 01:00 local (+2) = 23:00 UTC of the 27th.
        assert_eq!(day_start_ms(&zone, date(3, 28)), utc(3, 27, 23));
        assert_eq!(day_start_ms(&zone, date(3, 29)) - day_start_ms(&zone, date(3, 28)), 23 * HOUR);
    }

    #[test]
    fn pickable_days_go_from_the_first_event_to_today() {
        // 23:30 UTC is already the next day in the zone.
        let range = valid_days(&ROME, utc(1, 9, 23) + HOUR / 2, utc(3, 5, 12)).unwrap();
        assert_eq!(range, date(1, 10)..=date(3, 5));
        assert!(!range.contains(&date(1, 9)) && !range.contains(&date(3, 6)));
        assert_eq!(valid_days(&ROME, utc(3, 9, 12), utc(3, 5, 12)).unwrap(), date(3, 5)..=date(3, 5));
    }

    /// Under the machine's own zone (run it with `TZ=America/Santiago`, `America/Havana`, ...): every day of five years starts
    /// on its own date and the millisecond before belongs to the day before.
    #[test]
    fn every_day_starts_where_the_local_date_changes() {
        let on = |ms: u64| DateTime::from_timestamp_millis(ms as i64).unwrap().with_timezone(&chrono::Local).date_naive();
        for day in NaiveDate::from_ymd_opt(2024, 1, 1).unwrap().iter_days().take(5 * 365) {
            let start = day_start_ms(&chrono::Local, day);
            assert_eq!(on(start), day, "{day}");
            assert!(on(start - 1) < day, "{day}");
        }
    }
}
