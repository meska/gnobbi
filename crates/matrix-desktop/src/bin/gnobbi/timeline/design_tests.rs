//! Pure parts of the anchoring design: `compensation` (rows above the reader) and `near_top` (early paging).
use super::*;

#[test]
fn compensation_is_the_growth_of_the_rows_above_the_anchor_and_ignores_the_rows_below() {
    assert_eq!(compensation(&[50., 50., 50.], &[50., 50., 50.], 2, 0.), 0.);
    assert_eq!(compensation(&[50., 50., 50.], &[80., 50., 90.], 2, 0.), 30.); // row 2 is the anchor: only row 0 counts
    assert_eq!(compensation(&[50., 50.], &[50., 50.], 1, 24.), 24.); // a date divider (lead) appeared over the anchor
    assert_eq!(compensation(&[], &[40., 40., 50.], 2, 0.), 80.); // a page of 2 new rows (slot 0): their whole height
}

#[test]
fn near_top_starts_at_one_and_a_half_screens_from_the_top() {
    assert_eq!(PRELOAD_SCREENS, 1.5);
    assert!(near_top(0., 800.) && near_top(1200., 800.));
    assert!(!near_top(1200.5, 800.) && !near_top(5000., 800.));
}
