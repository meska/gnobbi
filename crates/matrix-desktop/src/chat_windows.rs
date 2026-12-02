//! Registry of secondary chat windows (one per room), without egui: `V` is the per-window state.
//! A `Vec` keeps open order; windows are few.

use matrix_domain::RoomScope;

#[derive(Debug, PartialEq, Eq)]
pub enum Opened {
    New,
    /// Already open: nothing is duplicated, the caller must bring it to front (`take_raise`).
    Raised,
}

pub struct ChatWindows<V> {
    open: Vec<(RoomScope, V)>,
    raise: Option<RoomScope>,
}

impl<V> Default for ChatWindows<V> {
    fn default() -> Self {
        Self { open: Vec::new(), raise: None }
    }
}

impl<V> ChatWindows<V> {
    pub fn open(&mut self, scope: RoomScope, make: impl FnOnce() -> V) -> Opened {
        if self.open.iter().any(|(s, _)| *s == scope) {
            self.raise = Some(scope);
            return Opened::Raised;
        }
        self.open.push((scope, make()));
        Opened::New
    }

    /// Returns the window state (e.g. the draft to put back).
    pub fn close(&mut self, scope: &RoomScope) -> Option<V> {
        let i = self.open.iter().position(|(s, _)| s == scope)?;
        if self.raise.as_ref() == Some(scope) {
            self.raise = None;
        }
        Some(self.open.remove(i).1)
    }

    pub fn close_all(&mut self) -> Vec<(RoomScope, V)> {
        self.raise = None;
        std::mem::take(&mut self.open)
    }

    pub fn take_raise(&mut self) -> Option<RoomScope> {
        self.raise.take()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&RoomScope, &V)> {
        self.open.iter().map(|(s, v)| (s, v))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&RoomScope, &mut V)> {
        self.open.iter_mut().map(|(s, v)| (&*s, v))
    }

    pub fn len(&self) -> usize {
        self.open.len()
    }

    pub fn is_empty(&self) -> bool {
        self.open.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_domain::{AccountId, RoomId};

    fn scope(room: &str) -> RoomScope {
        RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(room) }
    }

    #[test]
    fn open_new_room() {
        let mut w = ChatWindows::default();
        assert_eq!(w.open(scope("!a:x"), || 1), Opened::New);
        assert_eq!(w.len(), 1);
        assert_eq!(w.take_raise(), None);
    }

    #[test]
    fn reopen_same_room_raises_without_duplicate() {
        let mut w = ChatWindows::default();
        w.open(scope("!a:x"), || 1);
        assert_eq!(w.open(scope("!a:x"), || panic!("must not rebuild")), Opened::Raised);
        assert_eq!(w.len(), 1);
        assert_eq!(w.take_raise(), Some(scope("!a:x")));
        assert_eq!(w.take_raise(), None);
    }

    #[test]
    fn several_rooms_keep_open_order() {
        let mut w = ChatWindows::default();
        for (i, r) in ["!a:x", "!b:x", "!c:x"].into_iter().enumerate() {
            assert_eq!(w.open(scope(r), || i), Opened::New);
        }
        let order: Vec<_> = w.iter_mut().map(|(s, v)| (s.room_id.as_str().to_owned(), *v)).collect();
        assert_eq!(order, [("!a:x".into(), 0), ("!b:x".into(), 1), ("!c:x".into(), 2)]);
    }

    #[test]
    fn same_room_other_account_is_distinct() {
        let mut w = ChatWindows::default();
        w.open(scope("!a:x"), || 1);
        let other = RoomScope { account_id: AccountId::new(2), room_id: RoomId::new("!a:x") };
        assert_eq!(w.open(other, || 2), Opened::New);
    }

    #[test]
    fn close_single_returns_state() {
        let mut w = ChatWindows::default();
        w.open(scope("!a:x"), || 1);
        w.open(scope("!b:x"), || 2);
        assert_eq!(w.close(&scope("!a:x")), Some(1));
        assert_eq!(w.len(), 1);
        assert_eq!(w.close(&scope("!a:x")), None);
    }

    #[test]
    fn close_drops_pending_raise() {
        let mut w = ChatWindows::default();
        w.open(scope("!a:x"), || 1);
        w.open(scope("!a:x"), || 1);
        w.close(&scope("!a:x"));
        assert_eq!(w.take_raise(), None);
    }

    #[test]
    fn close_all_empties() {
        let mut w = ChatWindows::default();
        w.open(scope("!a:x"), || 1);
        w.open(scope("!b:x"), || 2);
        w.open(scope("!b:x"), || 2);
        let closed = w.close_all();
        assert_eq!(closed.len(), 2);
        assert!(w.is_empty());
        assert_eq!(w.take_raise(), None);
    }

    #[test]
    fn reopen_after_close_is_new() {
        let mut w = ChatWindows::default();
        w.open(scope("!a:x"), || 1);
        w.close(&scope("!a:x"));
        assert_eq!(w.open(scope("!a:x"), || 2), Opened::New);
        assert_eq!(w.len(), 1);
    }
}
