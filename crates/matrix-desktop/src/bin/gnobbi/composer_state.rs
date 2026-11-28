//! State of the phone composer, no drawing: which of mic/send shows, and the hand-over between the on-screen keyboard and the
//! Emoji | Sticker panel (Telegram's: the panel takes the keyboard's place at the same height, so nothing jumps).

/// Panel height when no keyboard was ever seen (hardware keyboard, first open): a common phone keyboard.
const DEFAULT_HEIGHT: f32 = 300.;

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
}

impl Tray {
    /// Called every frame with the keyboard height now (0 = closed).
    pub fn observe(&mut self, keyboard: f32) {
        if keyboard <= 0. {
            self.closing = false;
        } else if self.panel && !self.closing {
            self.panel = false; // the field was tapped: the keyboard is back and the panel gives way
        }
        if keyboard > 0. && !self.panel {
            self.kept = keyboard;
        }
    }

    /// The Emoji/Keyboard button was tapped.
    pub fn toggle(&mut self, keyboard: f32) -> Handover {
        self.panel = !self.panel;
        self.closing = self.panel && keyboard > 0.;
        if self.panel { Handover::ToPanel } else { Handover::ToKeyboard }
    }

    pub fn open(&self) -> bool { self.panel }

    /// Height the panel fills (the keyboard's), 0 when it is closed.
    pub fn height(&self) -> f32 {
        if !self.panel { 0. } else if self.kept > 0. { self.kept } else { DEFAULT_HEIGHT }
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
    fn keyboard_hands_over_to_the_panel_at_the_same_height_and_back() {
        let mut t = Tray::default();
        t.observe(336.);
        assert_eq!(t.toggle(336.), Handover::ToPanel);
        assert!(t.open() && t.height() == 336.);
        // The keyboard is still sliding down: its height neither closes the panel nor changes the height.
        t.observe(200.);
        assert!(t.open() && t.height() == 336.);
        t.observe(0.);
        assert!(t.open() && t.height() == 336.);
        assert_eq!(t.toggle(0.), Handover::ToKeyboard);
        assert!(!t.open() && t.height() == 0.);
        t.observe(336.);
        assert!(!t.open());
    }

    #[test]
    fn tapping_the_field_with_the_panel_open_brings_the_keyboard_back_and_closes_the_panel() {
        let mut t = Tray::default();
        t.observe(336.);
        t.toggle(336.);
        t.observe(0.);
        t.observe(340.);
        assert!(!t.open());
    }

    #[test]
    fn panel_without_a_keyboard_uses_the_default_height_and_stays_open_until_closed() {
        let mut t = Tray::default();
        assert_eq!(t.toggle(0.), Handover::ToPanel);
        for _ in 0..3 { t.observe(0.); }
        assert!(t.open() && t.height() == DEFAULT_HEIGHT);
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
        t.observe(336.);
        for i in 0..20 {
            let kb = if i % 2 == 0 { 336. } else { 0. };
            let first = t.toggle(kb);
            assert_eq!(first, Handover::ToPanel, "round {i}");
            t.observe(0.);
            assert!(t.open() && t.height() == 336., "round {i}");
            assert_eq!(t.toggle(0.), Handover::ToKeyboard);
            t.observe(336.);
            assert!(!t.open() && t.height() == 0., "round {i}");
        }
    }

    #[test]
    fn rotation_with_the_panel_open_keeps_it_open() {
        let mut t = Tray::default();
        t.observe(336.);
        t.toggle(336.);
        t.observe(0.);
        // Rotation: iOS reports no keyboard while the panel is up; the panel must not close or lose its height.
        for _ in 0..5 { t.observe(0.); }
        assert!(t.open() && t.height() == 336.);
    }

    #[test]
    fn rotation_with_the_keyboard_open_updates_the_height_the_panel_will_take() {
        let mut t = Tray::default();
        t.observe(336.);
        t.observe(200.); // landscape keyboard
        t.toggle(200.);
        assert_eq!(t.height(), 200.);
    }
}
