//! Our own frame key: when to make a new one and who still has to get it.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use super::wire::KEY_LEN;

/// A newcomer within this time gets the current key instead of causing a new one (matrix-js-sdk).
const REUSE_FOR: Duration = Duration::from_secs(10);

/// One membership to share the key with: (user id, device id, member id). A rejoin has a new member id.
pub(super) type Target = (String, String, String);

pub(super) struct Ring {
    pub index: u8,
    pub key: Zeroizing<Vec<u8>>,
    made: Instant,
    /// Memberships the current key was meant for.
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
            made: now,
            holders: BTreeSet::new(),
            delivered: BTreeSet::new(),
        })
    }

    /// Follow the membership. `true` when a new key was made (someone left, or joined after the
    /// current one had been in use): switch to it only once it had time to arrive.
    pub fn follow(
        &mut self,
        members: BTreeSet<Target>,
        now: Instant,
    ) -> Result<bool, getrandom::Error> {
        let left = !self.holders.is_subset(&members);
        let joined = !members.is_subset(&self.holders);
        let rotate = left || (joined && now.duration_since(self.made) >= REUSE_FOR);
        if rotate {
            self.index = self.index.wrapping_add(1);
            self.key = random_key()?;
            self.made = now;
            self.delivered.clear();
        }
        self.holders = members;
        Ok(rotate)
    }

    /// Who the current key has not reached yet.
    pub fn missing(&self) -> Vec<Target> {
        self.holders.difference(&self.delivered).cloned().collect()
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
            ring.follow(set(&["a", "b", "c"]), start + REUSE_FOR)
                .unwrap()
        );
        assert_eq!(ring.missing().len(), 3);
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
