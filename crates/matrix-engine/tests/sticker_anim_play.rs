//! Animator and FrameCache: LRU limits, frame per instant, repaint delay, visibility, no disk.

use matrix_engine::anim::Frames;
use matrix_engine::sticker_anim::{Animator, FrameCache};
use image::{Delay, Frame, Rgba, RgbaImage, codecs::gif::GifEncoder};
use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
use std::time::{Duration, Instant};

fn frames(n: usize) -> Arc<Frames> {
    Arc::new(Frames { width: 1, height: 1, rgba: vec![vec![0; 4]; n], delays_ms: vec![40; n], scaled: false })
}

fn gif(delays: &[u32]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut e = GifEncoder::new(&mut out);
        for (i, ms) in delays.iter().enumerate() {
            e.encode_frame(Frame::from_parts(RgbaImage::from_pixel(4, 4, Rgba([(i * 80) as u8, 9, 9, 255])), 0, 0, Delay::from_numer_denom_ms(*ms, 1))).unwrap();
        }
    }
    out
}

#[test]
fn lru_evicts_the_least_recently_used_and_keeps_the_limit() {
    let mut c = FrameCache::new(8); // each entry = 4 bytes per frame
    assert!(c.insert("a", frames(1)));
    assert!(c.insert("b", frames(1)));
    assert!(c.get(&"a").is_some()); // a is now the most recent
    assert!(c.insert("c", frames(1)));
    assert!(c.get(&"b").is_none() && c.get(&"a").is_some() && c.get(&"c").is_some());
    assert_eq!((c.len(), c.used_bytes()), (2, 8));
    assert!(!c.insert("big", frames(3)), "over the limit alone: not stored");
    assert!(c.insert("a", frames(2)), "same key replaces and the used bytes follow");
    assert_eq!(c.used_bytes(), 8);
    assert_eq!(c.len(), 1);
}

fn wait<K: std::hash::Hash + Eq + Clone + Send + 'static>(a: &mut Animator<K>, k: &K, now: Instant) -> matrix_engine::sticker_anim::Tick {
    for _ in 0..500 {
        if let Some(t) = a.tick(k, true, now, || None) {
            return t;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("never decoded");
}

#[test]
fn frame_and_repaint_delay_follow_the_instant_and_hidden_cells_are_untouched() {
    let wakes = Arc::new(AtomicUsize::new(0));
    let w = wakes.clone();
    let mut a = Animator::new(1 << 20, move || {
        w.fetch_add(1, Ordering::SeqCst);
    });
    let t0 = Instant::now();
    let fetched = Arc::new(AtomicUsize::new(0));
    let f = fetched.clone();
    // hidden: no fetch, no decode, no tick
    assert!(a.tick(&1, false, t0, move || { f.fetch_add(1, Ordering::SeqCst); None }).is_none());
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!((fetched.load(Ordering::SeqCst), wakes.load(Ordering::SeqCst)), (0, 0));

    let data = gif(&[100, 200]);
    assert!(a.tick(&1, true, t0, move || Some(data)).is_none(), "first call only starts the decode");
    let t = wait(&mut a, &1, t0);
    assert!(wakes.load(Ordering::SeqCst) >= 1);
    assert_eq!((t.index, t.next_in), (0, Duration::from_millis(100)));
    let t = a.tick(&1, true, t0 + Duration::from_millis(130), || None).unwrap();
    assert_eq!((t.index, t.next_in), (1, Duration::from_millis(170)));
    let t = a.tick(&1, true, t0 + Duration::from_millis(310), || None).unwrap();
    assert_eq!((t.index, t.next_in), (0, Duration::from_millis(90)), "the loop wraps");
}

#[test]
fn not_an_animation_is_decoded_once_and_never_again() {
    let mut a = Animator::new(1 << 20, || {});
    let n = Arc::new(AtomicUsize::new(0));
    for _ in 0..50 {
        let n2 = n.clone();
        a.tick(&7, true, Instant::now(), move || { n2.fetch_add(1, Ordering::SeqCst); Some(b"not an image".to_vec()) });
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(n.load(Ordering::SeqCst), 1);
}
