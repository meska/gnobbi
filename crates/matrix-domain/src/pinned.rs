//! Pinned messages of one room, SDK-free: the order the UI shows, the «1/3» cycle and the
//! Pin/Unpin menu entry. The events themselves come from the SDK `PinnedEventsCache`
//! (see `matrix_engine::pinned`); nothing here stores or fetches them.

/// One pinned event as the SDK cache reports it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PinnedEntry {
    pub event_id: String,
    /// `origin_server_ts` in ms; 0 when the SDK has none.
    pub ts: u64,
    /// Sender user id and what the message says (body, caption or file name), as the SDK cache has it.
    pub sender: String,
    pub text: String,
    pub kind: PinKind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PinKind {
    #[default]
    Text,
    Image,
    File,
    /// Redacted: there is no content, only the sender.
    Deleted,
}

/// The pinned events of a room, newest first, plus the one the banner currently shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PinnedList {
    entries: Vec<PinnedEntry>,
    current: usize,
}

impl PinnedList {
    /// Replace the content (a live update from the SDK). Order: newest first, ties by event id.
    /// The current position follows its event; if that event is gone it falls back to the first.
    pub fn set(&mut self, entries: impl IntoIterator<Item = PinnedEntry>) {
        let shown = self.current_event().map(str::to_owned);
        let newest = self.entries.first().map(|e| e.ts);
        self.entries = entries.into_iter().collect();
        self.entries.sort_by(|a, b| b.ts.cmp(&a.ts).then_with(|| a.event_id.cmp(&b.event_id)));
        self.entries.dedup_by(|a, b| a.event_id == b.event_id);
        self.current = shown.and_then(|id| self.entries.iter().position(|e| e.event_id == id)).unwrap_or(0);
        // The bar shows the latest pin: one newer than all the previous ones takes it over (the first list has no previous ones).
        if newest.is_some_and(|old| self.entries.first().is_some_and(|f| f.ts > old)) {
            self.current = 0;
        }
    }

    /// Newest first.
    pub fn entries(&self) -> &[PinnedEntry] {
        &self.entries
    }

    pub fn count(&self) -> usize {
        self.entries.len()
    }

    pub fn is_pinned(&self, event_id: &str) -> bool {
        self.entries.iter().any(|e| e.event_id == event_id)
    }

    /// Event the banner shows; None when nothing is pinned.
    pub fn current_event(&self) -> Option<&str> {
        self.entries.get(self.current).map(|e| e.event_id.as_str())
    }

    /// «n/total» for the banner, n starting at 1; None when nothing is pinned.
    pub fn position(&self) -> Option<(usize, usize)> {
        (!self.entries.is_empty()).then(|| (self.current + 1, self.entries.len()))
    }

    /// Move to the next pinned event (1/3 -> 2/3 -> 3/3 -> 1/3) and return it: the event to
    /// jump to in the timeline. None when nothing is pinned; with one it stays on it.
    pub fn advance(&mut self) -> Option<&str> {
        if self.entries.is_empty() {
            return None;
        }
        self.current = (self.current + 1) % self.entries.len();
        self.current_event()
    }

    /// Point the banner at `event_id` (the user jumped to it by other means); false if not pinned.
    pub fn select(&mut self, event_id: &str) -> bool {
        match self.entries.iter().position(|e| e.event_id == event_id) {
            Some(i) => {
                self.current = i;
                true
            }
            None => false,
        }
    }
}

/// What the message menu entry does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinAction {
    Pin,
    Unpin,
}

impl PinAction {
    /// Entry text as an i18n key (English is the key; Italian: «Fissa» / «Sgancia»).
    pub fn label(self) -> &'static str {
        match self {
            PinAction::Pin => "Pin",
            PinAction::Unpin => "Unpin",
        }
    }
}

/// The menu entry for a message, or None (entry hidden) when the user may not send
/// `m.room.pinned_events`. Unknown power levels must be passed as `false`.
pub fn pin_action(may_pin: bool, is_pinned: bool) -> Option<PinAction> {
    may_pin.then_some(if is_pinned { PinAction::Unpin } else { PinAction::Pin })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(id: &str, ts: u64) -> PinnedEntry {
        PinnedEntry { event_id: id.into(), ts, ..Default::default() }
    }
    fn list(items: &[(&str, u64)]) -> PinnedList {
        let mut l = PinnedList::default();
        l.set(items.iter().map(|(i, t)| e(i, *t)));
        l
    }

    #[test]
    fn empty_has_nothing_to_show_or_cycle() {
        let mut l = PinnedList::default();
        assert_eq!((l.count(), l.position(), l.current_event()), (0, None, None));
        assert_eq!(l.advance(), None);
    }

    #[test]
    fn one_pinned_stays_on_itself() {
        let mut l = list(&[("$a", 1)]);
        assert_eq!(l.position(), Some((1, 1)));
        assert_eq!(l.advance(), Some("$a"));
        assert_eq!(l.position(), Some((1, 1)));
    }

    #[test]
    fn newest_first_and_cycle_wraps_to_first() {
        let mut l = list(&[("$old", 1), ("$new", 3), ("$mid", 2)]);
        assert_eq!(l.entries().iter().map(|x| x.event_id.as_str()).collect::<Vec<_>>(), ["$new", "$mid", "$old"]);
        assert_eq!(l.position(), Some((1, 3)));
        assert_eq!(l.advance(), Some("$mid"));
        assert_eq!(l.position(), Some((2, 3)));
        assert_eq!(l.advance(), Some("$old"));
        assert_eq!(l.position(), Some((3, 3)));
        assert_eq!(l.advance(), Some("$new"));
        assert_eq!(l.position(), Some((1, 3)));
    }

    #[test]
    fn live_update_keeps_position_on_same_event_or_resets() {
        let mut l = list(&[("$a", 1), ("$b", 2), ("$c", 3)]);
        l.advance(); // on $b
        l.set([e("$a", 1), e("$b", 2), e("$c", 3), e("$d", 0)]); // an older one joins: stays
        assert_eq!((l.current_event(), l.position()), (Some("$b"), Some((2, 4))));
        l.set([e("$a", 1), e("$b", 2), e("$c", 3), e("$d", 0), e("$n", 4)]); // newer than all: the bar moves to it
        assert_eq!((l.current_event(), l.position()), (Some("$n"), Some((1, 5))));
        l.set([e("$a", 1), e("$c", 3)]); // $b unpinned
        assert_eq!(l.position(), Some((1, 2)));
        l.set([]);
        assert_eq!(l.position(), None);
    }

    #[test]
    fn duplicates_collapse_and_select_works() {
        let mut l = list(&[("$a", 1), ("$a", 1), ("$b", 2)]);
        assert_eq!(l.count(), 2);
        assert!(l.select("$a") && l.position() == Some((2, 2)));
        assert!(!l.select("$zzz"));
        assert!(l.is_pinned("$b") && !l.is_pinned("$zzz"));
    }

    #[test]
    fn menu_entry_hidden_without_permission_and_flips() {
        assert_eq!(pin_action(false, false), None);
        assert_eq!(pin_action(false, true), None);
        assert_eq!(pin_action(true, false), Some(PinAction::Pin));
        assert_eq!(pin_action(true, true), Some(PinAction::Unpin));
        assert_eq!((PinAction::Pin.label(), PinAction::Unpin.label()), ("Pin", "Unpin"));
        // pinning an event flips the entry
        let mut l = PinnedList::default();
        assert_eq!(pin_action(true, l.is_pinned("$a")), Some(PinAction::Pin));
        l.set([e("$a", 1)]);
        assert_eq!(pin_action(true, l.is_pinned("$a")), Some(PinAction::Unpin));
    }
}
