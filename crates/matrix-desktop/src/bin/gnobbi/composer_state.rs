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
    /// Height of the keyboard last seen, which the panel takes over.
    kept: f32,
    /// The panel was closed for the keyboard, which has not arrived yet: its space stays reserved so the bar does not drop.
    opening: bool,
    /// When `opening` began.
    since: f64,
    /// The picker's search field has the focus: its keyboard is not the message keyboard, the panel stays.
    search: bool,
    /// The search keyboard has been up: only then is its height gone for good a system close, and the panel shrinks above it.
    seen: bool,
}

/// A keyboard that does not show up (hardware keyboard) stops being waited for after this many seconds.
pub const OPENING_MAX: f64 = 1.;

impl Tray {
    /// Called every frame with the keyboard height now (0 = closed), in the same points the layout reserves for it, and the time.
    pub fn observe(&mut self, keyboard: f32, now: f64) {
        if keyboard <= 0. {
            self.closing = false;
            if self.search && self.seen { self.search = false; self.seen = false; } // the system closed the search keyboard: back to the full panel
        } else {
            self.seen = self.seen || self.search;
            self.opening = false;
            if self.panel && !self.closing && !self.search {
                self.panel = false; // the field was tapped: the keyboard is back and the panel gives way
            }
        }
        if self.opening && now - self.since > OPENING_MAX { self.opening = false; }
        if keyboard > 0. && !self.panel {
            self.kept = keyboard;
        }
    }

    /// The Emoji/Keyboard button was tapped.
    pub fn toggle(&mut self, keyboard: f32, now: f64) -> Handover {
        self.panel = !self.panel;
        self.search = false;
        self.closing = self.panel && keyboard > 0.;
        self.opening = !self.panel && keyboard <= 0.;
        self.since = now;
        if self.panel { Handover::ToPanel } else { Handover::ToKeyboard }
    }

    pub fn open(&self) -> bool { self.panel }

    /// The picker's search field took the focus: the keyboard that follows belongs to the search, the panel stays.
    pub fn search_focus(&mut self) { self.search = self.panel; if !self.search { self.seen = false; } }

    /// The panel is open with the search field's keyboard up.
    pub fn search(&self) -> bool { self.search }

    /// The search keyboard is up: the panel shrinks to the field and a few results above it.
    pub fn compact(&self) -> bool { self.search && self.seen }

    /// Esc or a tap outside the search field: the keyboard goes, the full panel stays. False when no search was active.
    pub fn dismiss_search(&mut self) -> bool {
        let was = self.search;
        if was { self.search = false; self.closing = self.seen; self.seen = false; }
        was
    }

    /// Android Back: first the search and its keyboard, then the panel. False when there was nothing to close.
    pub fn back(&mut self) -> bool { self.dismiss_search() || { let was = self.panel; self.close(); was } }

    /// The bar is not in the room any more: no panel, nothing reserved.
    pub fn close(&mut self) { self.panel = false; self.search = false; self.seen = false; self.closing = false; self.opening = false; }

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
        t.observe(336., 0.);
        t.toggle(336., 0.);
        t.observe(0., 0.);
        t.search_focus();
        t.observe(340., 0.);
        t.observe(0., 0.); // the system closed the keyboard
        assert!(t.open() && !t.search());
        t.search_focus();
        t.observe(0., 0.); // not up yet
        assert!(t.search(), "the second tap is waited for like the first");
        t.observe(340., 0.);
        assert!(t.open() && t.search() && t.compact());
    }

    #[test]
    fn keyboard_hands_over_to_the_panel_at_the_same_height_and_back() {
        let mut t = Tray::default();
        t.observe(336., 0.);
        assert_eq!(t.toggle(336., 0.), Handover::ToPanel);
        assert!(t.open() && t.height(852.) == 336.);
        // The keyboard is still sliding down: its height neither closes the panel nor changes the height.
        t.observe(200., 0.);
        assert!(t.open() && t.height(852.) == 336.);
        t.observe(0., 0.);
        assert!(t.open() && t.height(852.) == 336.);
        assert_eq!(t.toggle(0., 0.), Handover::ToKeyboard);
        assert!(!t.open() && t.height(852.) == 336., "blank until the keyboard arrives");
        t.observe(336., 0.);
        assert!(!t.open() && t.height(852.) == 0.);
    }

    #[test]
    fn tapping_the_field_with_the_panel_open_brings_the_keyboard_back_and_closes_the_panel() {
        let mut t = Tray::default();
        t.observe(336., 0.);
        t.toggle(336., 0.);
        t.observe(0., 0.);
        t.observe(340., 0.);
        assert!(!t.open());
    }

    #[test]
    fn panel_without_a_keyboard_uses_the_default_height_and_stays_open_until_closed() {
        let mut t = Tray::default();
        assert_eq!(t.toggle(0., 0.), Handover::ToPanel);
        for _ in 0..3 { t.observe(0., 0.); }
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
        t.observe(336., 0.);
        for i in 0..20 {
            let kb = if i % 2 == 0 { 336. } else { 0. };
            let first = t.toggle(kb, 0.);
            assert_eq!(first, Handover::ToPanel, "round {i}");
            t.observe(0., 0.);
            assert!(t.open() && t.height(852.) == 336., "round {i}");
            assert_eq!(t.toggle(0., 0.), Handover::ToKeyboard);
            t.observe(336., 0.);
            assert!(!t.open() && t.height(852.) == 0., "round {i}");
        }
    }

    #[test]
    fn rotation_with_the_panel_open_keeps_it_open() {
        let mut t = Tray::default();
        t.observe(336., 0.);
        t.toggle(336., 0.);
        t.observe(0., 0.);
        // Rotation: iOS reports no keyboard while the panel is up; the panel must not close or lose its height.
        for _ in 0..5 { t.observe(0., 0.); }
        assert!(t.open() && t.height(852.) == 336.);
    }

    #[test]
    fn rotation_with_the_keyboard_open_updates_the_height_the_panel_will_take() {
        let mut t = Tray::default();
        t.observe(336., 0.);
        t.observe(200., 0.); // landscape keyboard
        t.toggle(200., 0.);
        assert_eq!(t.height(852.), 200.);
    }

    #[test]
    fn going_back_to_the_keyboard_keeps_the_height_reserved_until_it_arrives_or_a_second_passes() {
        let mut t = Tray::default();
        t.observe(336., 0.);
        t.toggle(336., 0.);
        t.observe(0., 0.);
        assert_eq!(t.toggle(0., 5.), Handover::ToKeyboard);
        assert!(!t.open() && t.height(852.) == 336., "blank space where the keyboard will be");
        t.observe(0., 5.5);
        assert_eq!(t.height(852.), 336.);
        t.observe(336., 5.6);
        assert!(t.height(852.) == 0., "keyboard is here: the space is its own");
        t.toggle(336., 6.);
        t.observe(0., 6.);
        t.toggle(0., 7.);
        t.observe(0., 8.5);
        assert!(t.height(852.) == 0., "no keyboard came (hardware keyboard): stop waiting");
    }

    #[test]
    fn close_drops_the_panel_and_the_reserved_space() {
        let mut t = Tray::default();
        t.observe(336., 0.);
        t.toggle(336., 0.);
        t.close();
        assert!(!t.open() && t.height(852.) == 0.);
    }

    #[test]
    fn focusing_the_picker_search_keeps_the_panel_and_its_height_when_the_keyboard_arrives() {
        let mut t = Tray::default();
        t.observe(336., 0.);
        t.toggle(336., 0.);
        t.observe(0., 0.);
        t.search_focus();
        t.observe(340., 0.);
        assert!(t.open() && t.search() && t.height(852.) == 336.);
        t.observe(340., 0.);
        assert!(t.open() && t.search(), "stays so while the keyboard stays");
    }

    #[test]
    fn esc_or_a_tap_outside_the_search_returns_to_the_full_panel_without_keyboard() {
        let mut t = Tray::default();
        t.observe(336., 0.);
        t.toggle(336., 0.);
        t.observe(0., 0.);
        t.search_focus();
        t.observe(340., 0.);
        assert!(t.dismiss_search());
        t.observe(200., 0.); // the keyboard is still sliding down
        t.observe(0., 0.);
        assert!(t.open() && !t.search() && t.height(852.) == 336.);
        assert!(!t.dismiss_search(), "nothing left to dismiss");
    }

    #[test]
    fn only_the_keyboard_icon_leaves_the_panel_for_the_message_keyboard() {
        let mut t = Tray::default();
        t.observe(336., 0.);
        t.toggle(336., 0.);
        t.observe(0., 0.);
        t.search_focus();
        t.observe(340., 0.);
        assert_eq!(t.toggle(340., 1.), Handover::ToKeyboard);
        assert!(!t.open() && !t.search());
    }

    #[test]
    fn android_back_closes_search_and_keyboard_first_then_the_panel() {
        let mut t = Tray::default();
        t.observe(336., 0.);
        t.toggle(336., 0.);
        t.observe(0., 0.);
        t.search_focus();
        t.observe(340., 0.);
        assert!(t.back());
        assert!(t.open() && !t.search(), "first step: the panel stays");
        t.observe(0., 0.);
        assert!(t.open());
        assert!(t.back());
        assert!(!t.open() && !t.search(), "second step: the panel closes");
        assert!(!t.back(), "third Back is the app's");
    }
}
