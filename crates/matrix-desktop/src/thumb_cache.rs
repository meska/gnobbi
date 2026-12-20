//! In-memory LRU of decoded thumbnails (textures), capped in bytes. Nothing is written to disk:
//! a chat seen a moment ago shows its pictures again with no network and no decoding.
use std::collections::HashMap;

/// Ceiling for the decoded thumbnails of one account: roomy on a desktop, small on a phone.
pub const DESKTOP_CAP_BYTES: usize = 96 << 20;
pub const PHONE_CAP_BYTES: usize = 32 << 20;

pub fn cap_bytes(phone: bool) -> usize {
    if phone { PHONE_CAP_BYTES } else { DESKTOP_CAP_BYTES }
}

/// Weight of a decoded RGBA8 picture.
pub fn rgba_bytes(width: usize, height: usize) -> usize {
    width.saturating_mul(height).saturating_mul(4)
}

pub struct ThumbCache<V> {
    cap: usize,
    used: usize,
    tick: u64,
    // key -> (value, weight, last use)
    entries: HashMap<String, (V, usize, u64)>,
}

impl<V: Clone> ThumbCache<V> {
    pub fn new(cap: usize) -> Self {
        Self { cap, used: 0, tick: 0, entries: HashMap::new() }
    }

    pub fn used(&self) -> usize {
        self.used
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The picture, now the most recently used.
    pub fn get(&mut self, key: &str) -> Option<V> {
        self.tick += 1;
        let tick = self.tick;
        self.entries.get_mut(key).map(|e| {
            e.2 = tick;
            e.0.clone()
        })
    }

    pub fn remove(&mut self, key: &str) {
        if let Some((_, bytes, _)) = self.entries.remove(key) {
            self.used -= bytes;
        }
    }

    /// Stores `value` weighing `bytes`, then drops the least recently used until the cap holds.
    /// A picture heavier than the whole cap is not kept.
    pub fn insert(&mut self, key: String, value: V, bytes: usize) {
        if let Some((_, old, _)) = self.entries.remove(&key) {
            self.used -= old;
        }
        if bytes > self.cap {
            return;
        }
        self.tick += 1;
        self.entries.insert(key, (value, bytes, self.tick));
        self.used += bytes;
        // shortcut: linear scan per eviction, fine for hundreds of thumbnails; use a linked map past thousands.
        while self.used > self.cap {
            let Some(oldest) = self.entries.iter().min_by_key(|(_, e)| e.2).map(|(k, _)| k.clone()) else { break };
            if let Some((_, w, _)) = self.entries.remove(&oldest) {
                self.used -= w;
            }
        }
    }

    /// Logout: every picture goes.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.used = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_under_the_cap_and_drops_the_least_recently_used() {
        let mut c = ThumbCache::new(100);
        for k in ["a", "b", "c"] { c.insert(k.into(), k, 40); }
        assert!(c.used() <= 100);
        assert_eq!((c.get("a"), c.get("b"), c.get("c")), (None, Some("b"), Some("c")));
    }

    #[test]
    fn a_read_counts_as_a_use() {
        let mut c = ThumbCache::new(100);
        c.insert("a".into(), 1, 40);
        c.insert("b".into(), 2, 40);
        c.get("a");
        c.insert("c".into(), 3, 40);
        assert_eq!((c.get("a"), c.get("b"), c.get("c")), (Some(1), None, Some(3)));
    }

    #[test]
    fn replacing_a_key_does_not_double_count_and_an_oversize_picture_is_refused() {
        let mut c = ThumbCache::new(100);
        c.insert("a".into(), 1, 60);
        c.insert("a".into(), 2, 70);
        assert_eq!((c.used(), c.len(), c.get("a")), (70, 1, Some(2)));
        c.insert("a".into(), 3, 101);
        assert!(c.is_empty() && c.used() == 0);
    }

    #[test]
    fn removing_one_picture_updates_the_budget() {
        let mut c = ThumbCache::new(100);
        c.insert("a".into(), 1, 40);
        c.insert("b".into(), 2, 30);
        c.remove("a");
        c.remove("a");
        assert_eq!((c.used(), c.len(), c.get("a"), c.get("b")), (30, 1, None, Some(2)));
    }

    #[test]
    fn clear_empties_it() {
        let mut c = ThumbCache::new(100);
        c.insert("a".into(), 1, 10);
        c.clear();
        assert!(c.is_empty() && c.used() == 0 && c.get("a").is_none());
    }

    #[test]
    fn caps_differ_and_weight_is_decoded_size() {
        assert!(cap_bytes(true) < cap_bytes(false));
        assert_eq!(rgba_bytes(320, 240), 307_200);
    }

    /// Resident set size in MB via ps (macOS and Linux); None where ps is missing.
    fn rss_mb() -> Option<f64> {
        let out = std::process::Command::new("ps").args(["-o", "rss=", "-p", &std::process::id().to_string()]).output().ok()?;
        Some(String::from_utf8(out.stdout).ok()?.trim().parse::<f64>().ok()? / 1024.0)
    }

    /// Scrolling 600 real RGBA buffers (~600 MB if all kept) past the 96 MB cap: the byte counter and the
    /// process RSS stop growing at the cap instead of following the picture count.
    #[test]
    fn scrolling_many_pictures_keeps_rss_near_the_cap() {
        let (w, h) = (512usize, 512usize); // 1 MiB decoded each
        let mut c = ThumbCache::new(DESKTOP_CAP_BYTES);
        let mut rows = vec![("before", 0usize, rss_mb())];
        for i in 1..=600usize {
            c.insert(format!("img{i}"), vec![(i % 251) as u8; rgba_bytes(w, h)], rgba_bytes(w, h));
            assert!(c.used() <= DESKTOP_CAP_BYTES);
            if i == 100 || i == 300 || i == 600 { rows.push(("scroll", i, rss_mb())); }
        }
        // back into the room: the oldest are gone (miss), the newest hit
        assert!(c.get("img1").is_none() && c.get("img600").is_some());
        rows.push(("after", 600, rss_mb()));
        for r in &rows { eprintln!("RSS {:>6} n={:<4} {:?} MB", r.0, r.1, r.2.map(|v| v.round())); }
        assert_eq!(c.len(), 96);
        if let (Some(a), Some(b), Some(z)) = (rows[2].2, rows[3].2, rows[4].2) {
            // 300 -> 600 pictures adds ~300 MB of input but RSS must not follow (allocator slack allowed)
            assert!(z - a < 48.0 && b - a < 48.0, "rss grew with picture count: {a} -> {b} -> {z}");
        }
    }
}
