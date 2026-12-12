//! State of the phone composer, no drawing: which of mic/send shows, and the hand-over between the on-screen keyboard and the
//! Emoji | Sticker panel (Telegram's: the panel takes the keyboard's place at the same height, so nothing jumps).

/// Panel height when no keyboard was ever seen (hardware keyboard, first open): this share of the screen, about a phone keyboard.
const DEFAULT_SHARE: f32 = 0.4;

/// The one button that shares the slot at the right of the bar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Slot {
    Mic,
    Send,
}

/// Send when there is text or an attachment, else the microphone.
pub fn slot_for(draft: &str, has_attachment: bool) -> Slot {
    if draft.trim().is_empty() && !has_attachment { Slot::Mic } else { Slot::Send }
}

/// What the Emoji/Keyboard button asks the view to do with the text field.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Handover {
    /// Drop the text focus (the keyboard closes) and show the panel.
    ToPanel,
    /// Focus the text field (the keyboard opens) and hide the panel.
    ToKeyboard,
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Tray {
    panel: bool,
    /// The keyboard was told to close and has not finished: its height must not close the panel.
    closing: bool,
    /// The keyboard that was closing settled on a lower height and stays (the bar of a hardware keyboard): the panel is all there is.
    down: bool,
    /// Height of the keyboard last seen, which the panel takes over.
    kept: f32,
    /// The panel gives way to a keyboard that is not all the way up yet (asked for, or the field was tapped): the panel stays drawn
    /// in the keyboard's place and its space reserved, so nothing flashes and the bar does not move.
    opening: bool,
    /// When `opening` began.
    since: f64,
    /// The picker's search field has the focus: its keyboard is not the message keyboard, the panel stays.
    search: bool,
    /// The search keyboard has been up: only then is its height gone for good a system close, and the panel shrinks above it.
    seen: bool,
    /// The keyboard height of the last `observe` is its end frame, not yet where the keyboard is (iOS: until the keyboard stopped).
    moving: bool,
    /// Since the toggle the keyboard was seen lower than `kept` (on its way down): from then on a stopped `kept` is the keyboard back.
    away: bool,
}

/// A keyboard that does not show up (hardware keyboard) stops being waited for after this many seconds.
pub const OPENING_MAX: f64 = 1.;

impl Tray {
    /// Called every frame with the keyboard height now (0 = closed), in the same points the layout reserves for it, whether that height
    /// is still on its way (`moving`: the system gives the final height at once and the keyboard follows), and the time.
    pub fn observe(&mut self, keyboard: f32, moving: bool, now: f64) {
        self.moving = moving;
        if self.closing && keyboard < self.kept - 0.5 { self.away = true; }
        if keyboard <= 0. {
            if !moving { self.closing = false; self.down = false; self.away = false; } // gone, not just on its way down
            if self.search && self.seen { self.search = false; self.seen = false; } // the system closed the search keyboard: back to the full panel
        } else {
            self.seen = self.seen || self.search;
            if self.panel && !self.closing && !self.search {
                // The field was tapped: the keyboard is coming back and the panel gives way, but only once it is up.
                self.panel = false;
                self.opening = true;
                self.since = now;
            } else if self.closing && self.away && !moving && !self.search && keyboard >= self.kept - 0.5 {
                // The field was tapped while the keyboard was still going down and it came back without a settled 0 (UIKit may send no
                // DidHide): the panel gives way as for a tap on the field.
                self.closing = false;
                self.away = false;
                self.panel = false;
                self.opening = true;
                self.since = now;
            } else if self.closing && !moving && keyboard < self.kept - 0.5 {
                self.down = true;
            }
            if self.opening && !moving { self.opening = false; }
        }
        if self.opening && now - self.since > OPENING_MAX { self.opening = false; }
        if keyboard > 0. && !self.panel && !self.opening {
            self.kept = keyboard;
        }
    }

    /// The Emoji/Keyboard button was tapped.
    pub fn toggle(&mut self, keyboard: f32, now: f64) -> Handover {
        self.panel = !self.panel;
        self.search = false;
        self.down = false;
        self.away = false;
        self.closing = self.panel && keyboard > 0.;
        if self.closing { self.kept = keyboard; } // the keyboard that is up now is the one the panel takes over (it may still be rising)
        self.opening = !self.panel && (keyboard <= 0. || self.moving); // not all the way up: its space stays reserved
        self.since = now;
        if self.panel { Handover::ToPanel } else { Handover::ToKeyboard }
    }

    pub fn open(&self) -> bool { self.panel }

    /// The drawn panel may reach below the layout: the keyboard's inset is not (yet, any more) what the layout reserves.
    pub fn over_keyboard(&self) -> bool { self.moving || (self.closing && !self.down) }

    /// The panel is drawn: open, or kept in place while the keyboard rises (never a blank hole between the two).
    pub fn shown(&self) -> bool { self.panel || self.opening }

    /// The toggle shows the keyboard icon: the panel is in place (the keyboard is gone) or still there waiting for the keyboard. Never ahead of the panel.
    pub fn keyboard_icon(&self) -> bool { (self.panel && (!self.closing || self.down)) || self.opening }

    /// The picker's search field took the focus: the keyboard that follows belongs to the search, the panel stays.
    pub fn search_focus(&mut self) { self.search = self.panel; if !self.search { self.seen = false; } }

    /// The panel is open with the search field's keyboard up.
    pub fn search(&self) -> bool { self.search }

    /// The search keyboard is up: the panel shrinks to the field and a few results above it.
    pub fn compact(&self) -> bool { self.search && self.seen }

    /// Esc or a tap outside the search field: the keyboard goes, the full panel stays. False when no search was active.
    pub fn dismiss_search(&mut self) -> bool {
        let was = self.search;
        if was { self.search = false; self.closing = self.seen; self.away = false; self.seen = false; }
        was
    }

    /// Android Back: first the search and its keyboard, then the panel. False when there was nothing to close.
    pub fn back(&mut self) -> bool { self.dismiss_search() || { let was = self.panel; self.close(); was } }

    /// The bar is not in the room any more: no panel, nothing reserved.
    pub fn close(&mut self) { self.panel = false; self.search = false; self.seen = false; self.closing = false; self.down = false; self.away = false; self.opening = false; }

    pub fn has_keyboard_height(&self) -> bool { self.kept > 0. }

    /// Height the tray fills (the keyboard's, else `DEFAULT_SHARE` of `screen`): the panel while it is open, blank while the keyboard is on its way, else 0.
    pub fn height(&self, screen: f32) -> f32 {
        if !self.panel && !self.opening { 0. } else if self.kept > 0. { self.kept } else { DEFAULT_SHARE * screen }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_field_shows_the_microphone_and_text_or_an_attachment_shows_send() {
        assert_eq!(slot_for("", false), Slot::Mic);
        assert_eq!(slot_for("  \n", false), Slot::Mic);
        assert_eq!(slot_for("hi", false), Slot::Send);
        assert_eq!(slot_for("", true), Slot::Send);
    }

    #[test]
    fn search_again_after_the_system_closed_the_search_keyboard() {
        let mut t = Tray::default();
        t.observe(336., false, 0.);
        t.toggle(336., 0.);
        t.observe(0., false, 0.);
        t.search_focus();
        t.observe(340., false, 0.);
        t.observe(0., false, 0.); // the system closed the keyboard
        assert!(t.open() && !t.search());
        t.search_focus();
        t.observe(0., false, 0.); // not up yet
        assert!(t.search(), "the second tap is waited for like the first");
        t.observe(340., false, 0.);
        assert!(t.open() && t.search() && t.compact());
    }

    #[test]
    fn keyboard_hands_over_to_the_panel_at_the_same_height_and_back() {
        let mut t = Tray::default();
        t.observe(336., false, 0.);
        assert_eq!(t.toggle(336., 0.), Handover::ToPanel);
        assert!(t.open() && t.height(852.) == 336.);
        // The keyboard is still sliding down: its height neither closes the panel nor changes the height.
        t.observe(200., false, 0.);
        assert!(t.open() && t.height(852.) == 336.);
        t.observe(0., false, 0.);
        assert!(t.open() && t.height(852.) == 336.);
        assert_eq!(t.toggle(0., 0.), Handover::ToKeyboard);
        assert!(!t.open() && t.height(852.) == 336., "blank until the keyboard arrives");
        t.observe(336., false, 0.);
        assert!(!t.open() && t.height(852.) == 0.);
    }

    #[test]
    fn tapping_the_field_with_the_panel_open_brings_the_keyboard_back_and_closes_the_panel() {
        let mut t = Tray::default();
        t.observe(336., false, 0.);
        t.toggle(336., 0.);
        t.observe(0., false, 0.);
        t.observe(340., false, 0.);
        assert!(!t.open());
    }

    #[test]
    fn panel_without_a_keyboard_uses_the_default_height_and_stays_open_until_closed() {
        let mut t = Tray::default();
        assert_eq!(t.toggle(0., 0.), Handover::ToPanel);
        for _ in 0..3 { t.observe(0., false, 0.); }
        assert!(t.open() && t.height(852.) == 0.4 * 852.);
        assert_eq!(t.height(1000.), 400., "the share follows the screen: no state kept");
    }

    #[test]
    fn slot_edge_cases_spaces_deleting_and_multiline_paste() {
        assert_eq!(slot_for(" \t\u{a0}\n\r\n ", false), Slot::Mic, "only blanks: still the microphone");
        assert_eq!(slot_for("a\nb\nc\nd\ne\nf\ng", false), Slot::Send, "multi-line paste");
        assert_eq!(slot_for("\n\nx\n", false), Slot::Send);
        let mut text = String::from("hi");
        let mut seen = vec![];
        while !text.is_empty() { seen.push(slot_for(&text, false)); text.pop(); }
        seen.push(slot_for(&text, false));
        assert_eq!(seen, [Slot::Send, Slot::Send, Slot::Mic], "deleting back to empty returns to the microphone");
        assert_eq!(slot_for("", true), Slot::Send, "attachment alone sends");
    }

    #[test]
    fn opening_and_closing_the_panel_many_times_never_gets_stuck() {
        let mut t = Tray::default();
        t.observe(336., false, 0.);
        for i in 0..20 {
            let kb = if i % 2 == 0 { 336. } else { 0. };
            let first = t.toggle(kb, 0.);
            assert_eq!(first, Handover::ToPanel, "round {i}");
            t.observe(0., false, 0.);
            assert!(t.open() && t.height(852.) == 336., "round {i}");
            assert_eq!(t.toggle(0., 0.), Handover::ToKeyboard);
            t.observe(336., false, 0.);
            assert!(!t.open() && t.height(852.) == 0., "round {i}");
        }
    }

    #[test]
    fn rotation_with_the_panel_open_keeps_it_open() {
        let mut t = Tray::default();
        t.observe(336., false, 0.);
        t.toggle(336., 0.);
        t.observe(0., false, 0.);
        // Rotation: iOS reports no keyboard while the panel is up; the panel must not close or lose its height.
        for _ in 0..5 { t.observe(0., false, 0.); }
        assert!(t.open() && t.height(852.) == 336.);
    }

    #[test]
    fn rotation_with_the_keyboard_open_updates_the_height_the_panel_will_take() {
        let mut t = Tray::default();
        t.observe(336., false, 0.);
        t.observe(200., false, 0.); // landscape keyboard
        t.toggle(200., 0.);
        assert_eq!(t.height(852.), 200.);
    }

    #[test]
    fn going_back_to_the_keyboard_keeps_the_height_reserved_until_it_arrives_or_a_second_passes() {
        let mut t = Tray::default();
        t.observe(336., false, 0.);
        t.toggle(336., 0.);
        t.observe(0., false, 0.);
        assert_eq!(t.toggle(0., 5.), Handover::ToKeyboard);
        assert!(!t.open() && t.height(852.) == 336., "blank space where the keyboard will be");
        t.observe(0., false, 5.5);
        assert_eq!(t.height(852.), 336.);
        t.observe(336., false, 5.6);
        assert!(t.height(852.) == 0., "keyboard is here: the space is its own");
        t.toggle(336., 6.);
        t.observe(0., false, 6.);
        t.toggle(0., 7.);
        t.observe(0., false, 8.5);
        assert!(t.height(852.) == 0., "no keyboard came (hardware keyboard): stop waiting");
    }

    /// A step of what iOS reports: the keyboard height as it goes (end frame at once) and whether it is still on its way.
    type Step = (f32, bool);

    /// Feeds the steps one per frame; at each of them the panel is drawn (`shown`) and has its height reserved exactly when `want` says.
    fn frames(t: &mut Tray, now: &mut f64, steps: &[Step], want: bool, what: &str) {
        for &(k, moving) in steps {
            *now += 0.016;
            t.observe(k, moving, *now);
            assert_eq!((t.shown(), t.height(852.) > 0.), (want, want), "{what}: keyboard {k} moving {moving}");
        }
    }

    /// The panel is open and the keyboard is gone (settled at 0).
    fn panel_open() -> (Tray, f64) {
        let (mut t, mut now) = (Tray::default(), 0.);
        t.observe(336., false, now);
        t.toggle(336., now);
        frames(&mut t, &mut now, &[(0., true), (0., true), (0., false)], true, "keyboard leaves");
        (t, now)
    }

    #[test]
    fn emoji_to_keyboard_holds_the_panel_and_the_height_until_the_keyboard_has_stopped() {
        for back in [336., 291.] {
            let (mut t, mut now) = panel_open();
            t.toggle(0., now);
            assert!(!t.open() && t.keyboard_icon());
            frames(&mut t, &mut now, &[(0., false), (0., false)], true, "asked, not here");
            // iOS: the end frame at once, the keyboard still rising.
            frames(&mut t, &mut now, &[(back, true), (back, true), (back, true)], true, "rising");
            assert!(t.height(852.) == 336. && t.keyboard_icon(), "same space and icon while it rises");
            frames(&mut t, &mut now, &[(back, false), (back, false)], false, "stopped");
            assert!(!t.keyboard_icon() && t.has_keyboard_height());
            assert_eq!(t.kept, back, "the next panel takes this keyboard's height");
        }
    }

    #[test]
    fn tapping_the_field_with_the_panel_open_keeps_the_panel_until_the_keyboard_has_stopped() {
        let (mut t, mut now) = panel_open();
        frames(&mut t, &mut now, &[(0., false)], true, "panel only");
        frames(&mut t, &mut now, &[(336., true), (336., true)], true, "keyboard rising");
        assert!(!t.open(), "the panel has given way");
        frames(&mut t, &mut now, &[(336., false)], false, "keyboard up");
    }

    #[test]
    fn keyboard_to_emoji_changes_the_icon_when_the_keyboard_is_gone() {
        let (mut t, mut now) = (Tray::default(), 0.);
        t.observe(336., false, now);
        t.toggle(336., now);
        frames(&mut t, &mut now, &[(336., false)], true, "asked, still up");
        assert!(t.open() && !t.keyboard_icon());
        frames(&mut t, &mut now, &[(0., true), (0., true)], true, "going");
        assert!(!t.keyboard_icon(), "the keyboard is still on its way down");
        frames(&mut t, &mut now, &[(0., false)], true, "gone");
        assert!(t.keyboard_icon() && t.height(852.) == 336.);
    }

    #[test]
    fn a_keyboard_that_stays_low_after_the_panel_is_asked_does_not_hold_the_icon() {
        let (mut t, mut now) = (Tray::default(), 0.);
        t.observe(336., false, now);
        t.toggle(336., now);
        frames(&mut t, &mut now, &[(55., true), (55., true)], true, "going");
        assert!(!t.keyboard_icon());
        frames(&mut t, &mut now, &[(55., false), (55., false)], true, "stopped at 55");
        assert!(t.open() && t.keyboard_icon(), "panel open: the button offers the keyboard");
    }

    #[test]
    fn a_keyboard_that_never_arrives_stops_being_waited_for_the_height_included() {
        let (mut t, mut now) = panel_open();
        t.toggle(0., now);
        frames(&mut t, &mut now, &[(0., false)], true, "waiting");
        now += OPENING_MAX + 0.1;
        t.observe(0., false, now);
        assert!(!t.shown() && t.height(852.) == 0.);
    }

    /// Taps at every spacing, with the keyboard answering the way iOS does (end height at once, settled a few frames later): at every
    /// frame the bottom is a panel, the reserved blank, or a keyboard that has stopped; the icon is never ahead of the panel.
    #[test]
    fn quick_repeated_taps_never_reserve_zero() {
        for gap in 1..=9 {
            let (mut t, mut now, mut kb, mut moving_for) = (Tray::default(), 0., 336f32, 0);
            t.observe(kb, false, now);
            for frame in 0..120 {
                now += 0.016;
                if moving_for > 0 { moving_for -= 1; }
                t.observe(kb, moving_for > 0, now);
                if frame % gap == 0 {
                    kb = match t.toggle(kb, now) { Handover::ToPanel => 0., Handover::ToKeyboard => 336. };
                    moving_for = 4;
                }
                let h = t.height(852.);
                assert!(h > 0. || kb >= 336. && moving_for == 0, "gap {gap} frame {frame}: keyboard {kb}, nothing reserved");
                assert!(h == 0. || h == 336., "gap {gap} frame {frame}: height {h} jumped");
                assert!(!t.open() || t.shown(), "gap {gap} frame {frame}: panel open but not drawn");
                assert!(!t.keyboard_icon() || t.shown(), "gap {gap} frame {frame}: keyboard icon without a panel");
            }
        }
    }

    #[test]
    fn the_field_tapped_while_the_keyboard_goes_down_gives_the_panel_way_when_it_is_back() {
        let (mut t, mut now) = (Tray::default(), 0.);
        t.observe(336., false, now);
        t.toggle(336., now);
        frames(&mut t, &mut now, &[(336., false)], true, "asked, still up");
        frames(&mut t, &mut now, &[(0., true), (336., true), (336., true)], true, "down, then up again");
        frames(&mut t, &mut now, &[(336., false), (336., false)], false, "no settled 0, ever");
        assert!(!t.open() && !t.keyboard_icon());
        assert_eq!(t.toggle(336., now), Handover::ToPanel, "the next tap on Emoji does something");
    }

    #[test]
    fn a_keyboard_that_has_not_left_yet_keeps_the_panel_and_a_low_one_stays_low() {
        let (mut t, mut now) = (Tray::default(), 0.);
        t.observe(336., false, now);
        t.toggle(336., now);
        frames(&mut t, &mut now, &[(336., false), (336., false)], true, "still up, WillHide not here");
        assert!(t.open());
        frames(&mut t, &mut now, &[(55., true), (55., false)], true, "hardware keyboard bar");
        assert!(t.open() && t.keyboard_icon());
    }

    #[test]
    fn asking_for_the_panel_while_a_shorter_keyboard_rises_does_not_flip_the_icon_early() {
        let (mut t, mut now) = panel_open();
        t.toggle(0., now);
        frames(&mut t, &mut now, &[(0., false), (291., true)], true, "rising");
        t.toggle(291., now);
        frames(&mut t, &mut now, &[(291., true), (291., false)], true, "stopped, WillHide not here");
        assert!(!t.keyboard_icon(), "the keyboard is still up: the icon waits");
        frames(&mut t, &mut now, &[(0., true), (0., false)], true, "gone");
        assert!(t.keyboard_icon());
    }

    #[test]
    fn toggling_back_to_the_keyboard_while_it_moves_holds_the_panel() {
        let mut t = Tray::default();
        t.observe(336., false, 0.);
        t.toggle(336., 0.);
        t.observe(200., true, 0.01);
        assert_eq!(t.toggle(200., 0.02), Handover::ToKeyboard);
        assert!(t.shown() && t.keyboard_icon(), "the keyboard is not all the way up: the panel stays drawn");
    }

    #[test]
    fn a_tap_on_the_field_long_after_the_last_toggle_still_holds_the_panel() {
        let (mut t, _) = panel_open();
        t.observe(336., true, 50.); // the field is tapped much later than OPENING_MAX after the toggle
        assert!(!t.open() && t.shown(), "the panel gave way but is still drawn while the keyboard rises");
        t.observe(336., true, 50.5);
        assert!(t.shown());
        t.observe(336., false, 50.6);
        assert!(!t.shown());
    }

    #[test]
    fn close_drops_the_panel_and_the_reserved_space() {
        let mut t = Tray::default();
        t.observe(336., false, 0.);
        t.toggle(336., 0.);
        t.close();
        assert!(!t.open() && t.height(852.) == 0.);
    }

    #[test]
    fn focusing_the_picker_search_keeps_the_panel_and_its_height_when_the_keyboard_arrives() {
        let mut t = Tray::default();
        t.observe(336., false, 0.);
        t.toggle(336., 0.);
        t.observe(0., false, 0.);
        t.search_focus();
        t.observe(340., false, 0.);
        assert!(t.open() && t.search() && t.height(852.) == 336.);
        t.observe(340., false, 0.);
        assert!(t.open() && t.search(), "stays so while the keyboard stays");
    }

    #[test]
    fn esc_or_a_tap_outside_the_search_returns_to_the_full_panel_without_keyboard() {
        let mut t = Tray::default();
        t.observe(336., false, 0.);
        t.toggle(336., 0.);
        t.observe(0., false, 0.);
        t.search_focus();
        t.observe(340., false, 0.);
        assert!(t.dismiss_search());
        t.observe(200., false, 0.); // the keyboard is still sliding down
        t.observe(0., false, 0.);
        assert!(t.open() && !t.search() && t.height(852.) == 336.);
        assert!(!t.dismiss_search(), "nothing left to dismiss");
    }

    #[test]
    fn only_the_keyboard_icon_leaves_the_panel_for_the_message_keyboard() {
        let mut t = Tray::default();
        t.observe(336., false, 0.);
        t.toggle(336., 0.);
        t.observe(0., false, 0.);
        t.search_focus();
        t.observe(340., false, 0.);
        assert_eq!(t.toggle(340., 1.), Handover::ToKeyboard);
        assert!(!t.open() && !t.search());
    }

    #[test]
    fn android_back_closes_search_and_keyboard_first_then_the_panel() {
        let mut t = Tray::default();
        t.observe(336., false, 0.);
        t.toggle(336., 0.);
        t.observe(0., false, 0.);
        t.search_focus();
        t.observe(340., false, 0.);
        assert!(t.back());
        assert!(t.open() && !t.search(), "first step: the panel stays");
        t.observe(0., false, 0.);
        assert!(t.open());
        assert!(t.back());
        assert!(!t.open() && !t.search(), "second step: the panel closes");
        assert!(!t.back(), "third Back is the app's");
    }
}
