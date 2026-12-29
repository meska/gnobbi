//! Our own frame key: when to make a new one and who still has to get it.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use super::wire::KEY_LEN;

/// Time for a new key to arrive before we encrypt with it (MSC4143).
const SWITCH: Duration = Duration::from_secs(5);
/// The first key is in use at once: those found this soon were already in the call, and get it
/// instead of causing a new one (matrix-js-sdk's grace period).
const FIRST_FRESH: Duration = Duration::from_secs(10);

/// One membership to share the key with: (user id, device id, member id). A rejoin has a new member id.
pub(super) type Target = (String, String, String);

pub(super) struct Ring {
    pub index: u8,
    pub key: Zeroizing<Vec<u8>>,
    /// Until then a newcomer gets the current key; also when to start using a new one.
    fresh_until: Instant,
    /// The current key is still travelling: nothing was encrypted with it.
    pending: bool,
    /// Memberships of the last `follow`.
    members: BTreeSet<Target>,
    /// Memberships the current key was meant for, those gone since included.
    holders: BTreeSet<Target>,
    /// Those it really reached.
    delivered: BTreeSet<Target>,
}

fn random_key() -> Result<Zeroizing<Vec<u8>>, getrandom::Error> {
    let mut key = Zeroizing::new(vec![0; KEY_LEN]);
    getrandom::fill(&mut key)?;
    Ok(key)
}

impl Ring {
    pub fn new(now: Instant) -> Result<Self, getrandom::Error> {
        Ok(Self {
            index: 0,
            key: random_key()?,
            fresh_until: now + FIRST_FRESH,
            pending: false,
            members: BTreeSet::new(),
            holders: BTreeSet::new(),
            delivered: BTreeSet::new(),
        })
    }

    /// Follow the membership. `true` when a new key was made (someone left, or joined after the
    /// current one had been in use): switch to it at `switch_at`. While one is travelling no other
    /// is made, so that a busy call cannot put the switch off for ever.
    pub fn follow(
        &mut self,
        members: BTreeSet<Target>,
        now: Instant,
    ) -> Result<bool, getrandom::Error> {
        let left = !self.holders.is_subset(&members);
        let joined = now >= self.fresh_until && !members.is_subset(&self.holders);
        let rotate = !self.pending && (left || joined);
        if rotate {
            self.index = self.index.wrapping_add(1);
            self.key = random_key()?;
            self.fresh_until = now + SWITCH;
            self.pending = true;
            self.delivered.clear();
            self.holders = members.clone();
        } else {
            self.holders.extend(members.iter().cloned());
        }
        self.members = members;
        Ok(rotate)
    }

    /// When to start encrypting with the key that is travelling.
    pub fn switch_at(&self) -> Option<Instant> {
        self.pending.then_some(self.fresh_until)
    }

    /// `true` once, when it is time: use the key, then `follow` again for what changed meanwhile.
    pub fn switched(&mut self, now: Instant) -> bool {
        let due = self.pending && now >= self.fresh_until;
        self.pending &= !due;
        due
    }

    /// Who the current key has not reached yet.
    pub fn missing(&self) -> Vec<Target> {
        self.members.difference(&self.delivered).cloned().collect()
    }

    pub fn delivered(&mut self, target: Target) {
        self.delivered.insert(target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(n: &str) -> Target {
        (format!("@{n}:x"), format!("D{n}"), format!("m{n}"))
    }

    fn set(names: &[&str]) -> BTreeSet<Target> {
        names.iter().map(|n| target(n)).collect()
    }

    #[test]
    fn a_leaver_gets_no_further_key() {
        let start = Instant::now();
        let mut ring = Ring::new(start).unwrap();
        assert!(
            !ring.follow(set(&["a", "b"]), start).unwrap(),
            "first members get the first key"
        );
        ring.delivered(target("a"));
        assert_eq!(
            ring.missing(),
            vec![target("b")],
            "a failed send is retried without a new key"
        );
        let old = ring.key.clone();
        assert!(ring.follow(set(&["a"]), start).unwrap());
        assert_eq!((ring.index, ring.missing()), (1, vec![target("a")]));
        assert_ne!(*ring.key, *old);
    }

    #[test]
    fn a_late_newcomer_rotates_an_early_one_does_not() {
        let start = Instant::now();
        let mut ring = Ring::new(start).unwrap();
        ring.follow(set(&["a"]), start).unwrap();
        ring.delivered(target("a"));
        assert!(
            !ring
                .follow(set(&["a", "b"]), start + Duration::from_secs(5))
                .unwrap()
        );
        assert_eq!(ring.missing(), vec![target("b")]);
        assert!(
            ring.follow(set(&["a", "b", "c"]), start + FIRST_FRESH)
                .unwrap()
        );
        assert_eq!(ring.missing().len(), 3);
    }

    #[test]
    fn once_a_key_is_in_use_every_join_makes_a_new_one() {
        let start = Instant::now();
        let mut ring = Ring::new(start).unwrap();
        ring.follow(set(&["a"]), start).unwrap();
        let later = start + FIRST_FRESH;
        assert!(ring.follow(set(&["a", "b"]), later).unwrap());
        assert_eq!(ring.switch_at(), Some(later + SWITCH));
        assert!(ring.switched(later + SWITCH));
        assert!(
            ring.follow(set(&["a", "b", "c"]), later + SWITCH).unwrap(),
            "no grace for a key already heard"
        );
    }

    #[test]
    fn changes_while_a_key_travels_wait_for_it_and_do_not_put_it_off() {
        let start = Instant::now();
        let mut ring = Ring::new(start).unwrap();
        ring.follow(set(&["a", "b"]), start).unwrap();
        assert!(ring.follow(set(&["a"]), start).unwrap(), "b left");
        let switch = start + SWITCH;
        ring.delivered(target("a"));
        // c joins and gets the key nothing was encrypted with yet; then a leaves.
        let soon = start + Duration::from_secs(1);
        assert!(!ring.follow(set(&["a", "c"]), soon).unwrap());
        assert_eq!(ring.missing(), vec![target("c")]);
        ring.delivered(target("c"));
        assert!(!ring.follow(set(&["c"]), soon).unwrap());
        assert_eq!(
            (ring.index, ring.switch_at()),
            (1, Some(switch)),
            "not put off"
        );
        assert!(!ring.switched(soon), "not yet");
        assert!(ring.switched(switch));
        assert!(ring.follow(set(&["c"]), switch).unwrap(), "a holds key 1");
        assert_eq!(ring.index, 2);
    }

    #[test]
    fn index_wraps() {
        let start = Instant::now();
        let mut ring = Ring::new(start).unwrap();
        ring.index = 255;
        ring.follow(set(&["a"]), start).unwrap();
        assert!(ring.follow(set(&[]), start).unwrap());
        assert_eq!(ring.index, 0);
    }
}
