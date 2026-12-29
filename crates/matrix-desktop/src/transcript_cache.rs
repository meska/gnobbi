//! Bounded, process-local transcript storage. No transcript is formatted or serialized.
use std::collections::VecDeque;
use matrix_engine::transcribe::{EngineId, Lang, Transcript};

#[derive(Clone, PartialEq, Eq)]
pub struct Key {
    pub account: u64,
    pub room: String,
    pub event: String,
    pub media_hash: [u8; 32],
    pub engine: EngineId,
    pub lang: Lang,
    /// `None`: the transcript itself; otherwise its translation into this language.
    pub target: Option<Lang>,
    /// The translation models used (`transcribe::route_identity`); empty for the transcript itself.
    pub via: String,
}

pub struct TranscriptCache {
    entries: VecDeque<(Key, Transcript)>,
    max_entries: usize,
    max_bytes: usize,
    bytes: usize,
    generation: std::sync::Arc<()>,
}

/// A job may cache its result only while the generation it started in is current.
pub struct Generation(std::sync::Arc<()>);

impl TranscriptCache {
    pub fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self { entries: VecDeque::new(), max_entries, max_bytes, bytes: 0, generation: std::sync::Arc::new(()) }
    }

    pub fn generation(&self) -> Generation { Generation(self.generation.clone()) }

    pub fn put_if_current(&mut self, generation: Generation, key: Key, value: Transcript) -> bool {
        if !std::sync::Arc::ptr_eq(&generation.0, &self.generation) { return false; }
        self.put(key, value);
        true
    }

    pub fn get(&mut self, key: &Key) -> Option<&Transcript> {
        let index = self.entries.iter().position(|(k, _)| k == key)?;
        let entry = self.entries.remove(index)?;
        self.entries.push_back(entry);
        self.entries.back().map(|(_, value)| value)
    }

    fn put(&mut self, key: Key, value: Transcript) {
        if let Some(i) = self.entries.iter().position(|(k, _)| *k == key) { self.remove(i); }
        let bytes = value.text.capacity();
        if self.max_entries == 0 || bytes > self.max_bytes { return; }
        while self.entries.len() >= self.max_entries || bytes > self.max_bytes - self.bytes {
            self.remove(0);
        }
        self.bytes += bytes;
        self.entries.push_back((key, value));
    }

    pub fn invalidate(&mut self, account: u64, room: &str, event: &str) {
        self.generation = std::sync::Arc::new(());
        let mut i = 0;
        while i < self.entries.len() {
            let k = &self.entries[i].0;
            if k.account == account && k.room == room && k.event == event { self.remove(i); } else { i += 1; }
        }
    }

    pub fn invalidate_room(&mut self, account: u64, room: &str) {
        self.generation = std::sync::Arc::new(());
        let mut i = 0;
        while i < self.entries.len() {
            let k = &self.entries[i].0;
            if k.account == account && k.room == room { self.remove(i); } else { i += 1; }
        }
    }

    pub fn clear(&mut self) {
        self.generation = std::sync::Arc::new(());
        self.entries.clear();
        self.bytes = 0;
    }

    fn remove(&mut self, index: usize) {
        if let Some((_, value)) = self.entries.remove(index) { self.bytes -= value.text.capacity(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_engine::transcribe::{EngineId, Lang, Transcript};
    use zeroize::Zeroizing;

    fn key(event: &str) -> Key {
        Key { account: 1, room: "!room".into(), event: event.into(), media_hash: [1; 32], engine: EngineId::Whisper("v1".into()), lang: Lang::Auto, target: None, via: String::new() }
    }
    fn value(text: &str) -> Transcript {
        Transcript { text: Zeroizing::new(text.into()), lang: None, engine: EngineId::Whisper("v1".into()) }
    }
    #[test]
    fn invalidation_rejects_an_inflight_result() {
        let mut c = TranscriptCache::new(4, 100);
        let ticket = c.generation();
        c.invalidate(1, "!room", "a");
        assert!(!c.put_if_current(ticket, key("a"), value("late")));
        assert!(c.get(&key("a")).is_none());
        assert!(c.put_if_current(c.generation(), key("a"), value("fresh")));
        let ticket = c.generation();
        c.clear();
        assert!(!c.put_if_current(ticket, key("a"), value("late")));
        let different_cache = TranscriptCache::new(4, 100);
        assert!(!c.put_if_current(different_cache.generation(), key("a"), value("foreign")));
    }

    #[test]
    fn identity_changes_are_misses() {
        let mut c = TranscriptCache::new(8, 100);
        let original = key("a");
        c.put(original.clone(), value("secret"));
        let mut changed = original.clone(); changed.account = 2; assert!(c.get(&changed).is_none());
        changed = original.clone(); changed.room = "!other".into(); assert!(c.get(&changed).is_none());
        changed = original.clone(); changed.event = "b".into(); assert!(c.get(&changed).is_none());
        changed = original.clone(); changed.media_hash[0] = 2; assert!(c.get(&changed).is_none());
        changed = original.clone(); changed.engine = EngineId::Whisper("v2".into()); assert!(c.get(&changed).is_none());
        changed = original.clone(); changed.lang = Lang::Tag("it".into()); assert!(c.get(&changed).is_none());
        changed = original.clone(); changed.target = Some(Lang::Tag("en".into())); assert!(c.get(&changed).is_none());
        changed = original.clone(); changed.via = "custom-it-en".into(); assert!(c.get(&changed).is_none());
        assert!(c.get(&original).is_some());
    }

    #[test]
    fn redaction_removes_all_variants_only_for_the_scoped_event() {
        let mut c = TranscriptCache::new(8, 100);
        let first = key("a");
        let mut variant = first.clone(); variant.target = Some(Lang::Tag("en".into()));
        let mut other = first.clone(); other.room = "!other".into();
        c.put(first.clone(), value("one"));
        c.put(variant.clone(), value("two"));
        c.put(other.clone(), value("three"));
        c.invalidate(1, "!room", "a");
        assert!(c.get(&first).is_none() && c.get(&variant).is_none());
        assert!(c.get(&other).is_some());
        c.clear();
        assert!(c.get(&other).is_none());
    }

    #[test]
    fn lru_obeys_entry_and_byte_limits() {
        let mut c = TranscriptCache::new(2, 4);
        c.put(key("a"), value("aa"));
        c.put(key("b"), value("bb"));
        assert!(c.get(&key("a")).is_some());
        c.put(key("c"), value("cc"));
        assert!(c.get(&key("b")).is_none());
        assert!(c.get(&key("a")).is_some());
        c.put(key("a"), value("oversized"));
        assert!(c.get(&key("a")).is_none());
    }
}
