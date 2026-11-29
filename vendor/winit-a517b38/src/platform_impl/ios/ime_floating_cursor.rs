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
    pub fn begin(&mut self, x: f64, y: f64) -> Option<Step> {
        (x.is_finite() && y.is_finite()).then(|| {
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
        assert_eq!(cursor.begin(1.0, 2.0), Some(Step::Begin(1.0, 2.0)));
        assert_eq!(cursor.update(5.0, 2.0), Some(Step::Update(5.0, 2.0)));
        assert_eq!(cursor.end(), Some(Step::End));
    }

    #[test]
    fn nothing_is_left_pending_after_end() {
        let mut cursor = FloatingCursor::default();
        cursor.begin(0.0, 0.0);
        cursor.end();
        assert_eq!(cursor.update(3.0, 3.0), None);
        assert_eq!(cursor.end(), None);
    }

    #[test]
    fn calls_outside_a_gesture_and_bad_points_are_ignored() {
        let mut cursor = FloatingCursor::default();
        assert_eq!(cursor.update(1.0, 1.0), None);
        assert_eq!(cursor.end(), None);
        assert_eq!(cursor.begin(f64::NAN, 0.0), None);
        assert_eq!(cursor.update(1.0, 1.0), None);
        cursor.begin(0.0, 0.0);
        assert_eq!(cursor.update(f64::INFINITY, 0.0), None);
    }
}
