//! State of the keyboard's floating cursor (space-bar trackpad): which UIKit calls become events.
//!
//! UIKit calls `beginFloatingCursorAtPoint:`, then `updateFloatingCursorAtPoint:` while the finger
//! moves and `endFloatingCursor` on release. winit can't map a point to a character (it doesn't
//! see the app's text), so the app gets the points and places the caret itself.

/// What is forwarded to the app, with the point in view coordinates (UIKit points).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Step {
    Begin(f64, f64),
    Update(f64, f64),
    End,
}

#[derive(Debug, Default)]
pub(super) struct FloatingCursor {
    active: bool,
}

impl FloatingCursor {
    /// Only a gesture can be refused for a disabled IME, here: once begun, `update`/`end` always
    /// pass, so the app never misses the `End` if the IME is disabled mid-gesture.
    pub fn begin(&mut self, x: f64, y: f64, ime_allowed: bool) -> Option<Step> {
        (ime_allowed && x.is_finite() && y.is_finite()).then(|| {
            self.active = true;
            Step::Begin(x, y)
        })
    }

    /// Ignored outside a gesture: a late update after `end` must not leave the app with a caret.
    pub fn update(&mut self, x: f64, y: f64) -> Option<Step> {
        (self.active && x.is_finite() && y.is_finite()).then_some(Step::Update(x, y))
    }

    pub fn end(&mut self) -> Option<Step> {
        std::mem::take(&mut self.active).then_some(Step::End)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gesture_is_begin_updates_end() {
        let mut cursor = FloatingCursor::default();
        assert_eq!(cursor.begin(1.0, 2.0, true), Some(Step::Begin(1.0, 2.0)));
        assert_eq!(cursor.update(5.0, 2.0), Some(Step::Update(5.0, 2.0)));
        assert_eq!(cursor.end(), Some(Step::End));
    }

    #[test]
    fn nothing_is_left_pending_after_end() {
        let mut cursor = FloatingCursor::default();
        cursor.begin(0.0, 0.0, true);
        cursor.end();
        assert_eq!(cursor.update(3.0, 3.0), None);
        assert_eq!(cursor.end(), None);
    }

    #[test]
    fn calls_outside_a_gesture_and_bad_points_are_ignored() {
        let mut cursor = FloatingCursor::default();
        assert_eq!(cursor.update(1.0, 1.0), None);
        assert_eq!(cursor.end(), None);
        assert_eq!(cursor.begin(f64::NAN, 0.0, true), None);
        assert_eq!(cursor.update(1.0, 1.0), None);
        cursor.begin(0.0, 0.0, true);
        assert_eq!(cursor.update(f64::INFINITY, 0.0), None);
    }

    #[test]
    fn a_disabled_ime_refuses_begin_only() {
        let mut cursor = FloatingCursor::default();
        assert_eq!(cursor.begin(1.0, 1.0, false), None);
        assert_eq!(cursor.update(2.0, 1.0), None, "update without begin");
        assert_eq!(cursor.end(), None);
    }

    #[test]
    fn update_and_end_pass_when_the_ime_is_disabled_mid_gesture() {
        let mut cursor = FloatingCursor::default();
        cursor.begin(1.0, 1.0, true);
        // The view's `ime_allowed` is not consulted any more: the gesture still ends.
        assert_eq!(cursor.update(4.0, 1.0), Some(Step::Update(4.0, 1.0)));
        assert_eq!(cursor.end(), Some(Step::End));
    }
}
