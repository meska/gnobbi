//! Playback of animated pictures (GIF, WebP, APNG). The texture stays the one of the existing caches (the timeline's
//! `pictures`, the sticker tab's `avatars`): a step uploads the frame due into it. No frame is asked for while the
//! picture is not painted, so an idle window with no animated picture on screen costs nothing.
use eframe::egui;
use matrix_engine::anim::{Frames, frame_at};
use std::{cell::RefCell, collections::{HashMap, HashSet, VecDeque}, time::{Duration, Instant}};

/// Decoded frames kept in all; past this the oldest animation not on screen goes.
const MAX_BYTES: usize = 96 * 1024 * 1024;

/// Hard cap: past this even a visible one goes (painting it again asks for its frames, so it restarts by itself).
const HARD_BYTES: usize = 2 * MAX_BYTES;

/// A player stepped within this long is on screen (a playing one repaints at least every frame).
const VISIBLE_FOR: Duration = Duration::from_secs(2);

/// The clock; in tests frozen per thread, so a loaded machine cannot age a picture the test has just painted.
#[cfg(not(test))]
fn now() -> Instant { Instant::now() }
#[cfg(test)]
fn now() -> Instant { thread_local!(static T: Instant = Instant::now()); T.with(|t| *t) + SKEW.with(|d| d.get()) }
#[cfg(test)]
thread_local!(static SKEW: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) });

/// Test clock: moves this thread's time on.
#[cfg(test)]
pub fn advance(ms: u64) { SKEW.with(|d| d.set(d.get() + Duration::from_millis(ms))); }

/// Test hook: the players of the viewer and of the send previews (their keys start with «own:»).
#[cfg(test)]
pub fn owned() -> usize { STATE.with_borrow(|s| s.players.keys().filter(|k| k.starts_with("own:")).count()) }

/// Where the loop of `key` starts. The cells of the sticker/GIF tabs (mxc keys) all count from one instant, so equal delays
/// end at the same instant and one repaint serves them all (12 GIFs at 80 ms: ~12 passes/s, not one per cell per frame).
fn phase_start(key: &str) -> Instant {
    thread_local!(static EPOCH: Instant = now());
    if key.starts_with("mxc://") { EPOCH.with(|e| *e) } else { now() }
}

struct Player {
    frames: Frames,
    started: Instant,
    shown: usize,
    seen: Option<Instant>,
}

#[derive(Default)]
struct State {
    players: HashMap<String, Player>,
    order: VecDeque<String>,
    bytes: usize,
    wanted: Option<String>,
    asked: HashSet<String>,
    /// Keys dropped for memory (with their bytes): painted again, they ask for their frames again if they fit.
    dropped: HashMap<String, usize>,
    reload: Vec<String>,
}

thread_local! {
    // UI thread only.
    static STATE: RefCell<State> = RefCell::default();
}

/// Frames of the viewer or of a send preview: their own player, gone with whoever holds this (closed, stepped away,
/// removed, sent). The keys start with [`OWN`], which `retain` (a room change) leaves alone.
pub struct Owned {
    key: String,
    /// Frames being decoded off the UI thread.
    reading: Option<std::sync::mpsc::Receiver<Option<Frames>>>,
    /// The file gave no animation: not read again.
    still: bool,
}

const OWN: &str = "own:";
/// Largest file read for a preview (as the still thumbnail of a share).
const MAX_FILE: u64 = 25 << 20;

/// Where [`Owned::play`] finds the picture.
pub enum Source<'a> {
    Bytes(&'a [u8]),
    File(&'a std::path::Path),
}

impl Default for Owned {
    fn default() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Self { key: format!("{OWN}{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)), reading: None, still: false }
    }
}

impl Owned {
    pub fn new(frames: Frames) -> Self {
        let own = Self::default();
        insert(own.key.clone(), frames);
        own
    }

    /// As [`step`], while the picture is painted.
    // shortcut: frames dropped over the hard cap stay still (the viewer has no bytes to decode again); reopening plays.
    pub fn step(&self, ctx: &egui::Context, tex: &egui::TextureHandle) {
        step(ctx, &self.key, tex, true);
    }

    /// As [`Self::step`] for a picture whose file is at hand: read and decoded off the UI thread, the first time and again
    /// if the frames went for memory and fit once more.
    pub fn play(&mut self, ctx: &egui::Context, tex: &egui::TextureHandle, source: Source) {
        if let Some(rx) = &self.reading {
            match rx.try_recv() {
                Ok(Some(frames)) => insert(self.key.clone(), frames),
                Ok(None) => self.still = true,
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.still = true,
            }
            self.reading = None;
        }
        let missing = STATE.with_borrow(|s| !s.players.contains_key(&self.key) && fits(s, &self.key));
        if missing && !self.still && !crate::mobile::reduce_motion() {
            let (tx, rx) = std::sync::mpsc::channel();
            let (ctx, viewport) = (ctx.clone(), ctx.viewport_id());
            let (bytes, path) = match source {
                Source::Bytes(data) => (Some(data.to_vec()), None),
                Source::File(path) => (None, Some(path.to_owned())),
            };
            std::thread::spawn(move || {
                // One at a time: an album of ten would otherwise hold ten sets of frames while decoding.
                static DECODING: std::sync::Mutex<()> = std::sync::Mutex::new(());
                let _one = DECODING.lock().unwrap_or_else(|e| e.into_inner());
                let read = |path: std::path::PathBuf| std::fs::metadata(&path).ok().filter(|m| m.len() <= MAX_FILE).and_then(|_| std::fs::read(path).ok());
                let _ = tx.send(bytes.or_else(|| path.and_then(read)).and_then(|data| matrix_engine::anim::decode(&data)));
                ctx.request_repaint_of(viewport);
            });
            self.reading = Some(rx);
        } else {
            self.step(ctx, tex);
        }
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        remove(&self.key);
    }
}

/// Registers the frames of picture `key` (an event id in the chat, an mxc in the sticker tab).
pub fn insert(key: String, frames: Frames) {
    STATE.with_borrow_mut(|s| {
        s.bytes += frames.bytes();
        // A reloaded one is about to be painted: counts as in view meanwhile, so the others do not ask for the room it takes.
        let seen = s.dropped.contains_key(&key).then(now);
        if let Some(old) = s.players.insert(key.clone(), Player { frames, started: phase_start(&key), shown: 0, seen }) {
            s.bytes -= old.frames.bytes();
        } else {
            s.order.push_back(key.clone());
        }
        s.dropped.remove(&key);
        s.asked.remove(&key); // the fetch is over: a later hover may ask again if it gets dropped
        while s.bytes > MAX_BYTES {
            let hidden = s.order.iter().position(|k| k != &key && s.players[k].seen.is_none_or(|t| now().saturating_duration_since(t) > VISIBLE_FOR));
            let oldest = || (s.bytes > HARD_BYTES).then(|| s.order.iter().position(|k| k != &key)).flatten();
            let Some(k) = hidden.or_else(oldest).and_then(|i| s.order.remove(i)) else { break }; // all on screen and under the hard cap
            if let Some(p) = s.players.remove(&k) {
                s.bytes -= p.frames.bytes();
                s.dropped.insert(k, p.frames.bytes());
            }
        }
    });
}

/// Whether the frames of `key` went for memory and are not back yet.
#[cfg(test)]
pub fn is_dropped(key: &str) -> bool {
    STATE.with_borrow(|s| s.dropped.contains_key(key))
}

/// Forgets the animation of `key` (a closed editor does not keep up to 64 MiB until the room changes).
pub fn remove(key: &str) {
    STATE.with_borrow_mut(|s| {
        if let Some(p) = s.players.remove(key) {
            s.bytes -= p.frames.bytes();
            s.order.retain(|k| k != key);
        }
        s.dropped.remove(key);
    });
}

/// Forgets every animation (a room change drops the pictures too).
pub fn clear() {
    STATE.with_borrow_mut(|s| *s = State::default());
}

/// Forgets every animation whose key `keep` refuses (a room change keeps the rows other windows still show).
pub fn retain(keep: impl Fn(&str) -> bool) {
    let keep = |k: &str| k.starts_with(OWN) || keep(k);
    STATE.with_borrow_mut(|s| {
        s.players.retain(|k, _| keep(k));
        s.order.retain(|k| keep(k));
        s.bytes = s.players.values().map(|p| p.frames.bytes()).sum();
        s.dropped.retain(|k, _| keep(k));
        s.asked.retain(|k| keep(k));
        s.reload.retain(|k| keep(k));
        s.wanted = None;
    });
}

/// Sticker tab: the pointer is on `key`; asks once for its frames unless motion is reduced or the picture is still.
pub fn hover(key: &str) {
    if crate::mobile::reduce_motion() {
        return;
    }
    STATE.with_borrow_mut(|s| {
        if !s.players.contains_key(key) && s.asked.insert(key.to_owned()) {
            s.wanted = Some(key.to_owned());
        }
    });
}

/// GIF tab: `key` is painted and moves; asks for its frames if it has none yet. One ask per call (a free slot only), the
/// next cell asks on a later frame, so none is lost; true when it asked (the caller repaints once).
pub fn want(key: &str) -> bool {
    !crate::mobile::reduce_motion() && fetch(key)
}

/// As [`want`] also with «reduce motion»: for a picture that has no still but the first of its frames (a video).
pub fn fetch(key: &str) -> bool {
    STATE.with_borrow_mut(|s| {
        // Same room rule as `step`: over the hard cap the cell stays still, asks again once there is room and the slot is free.
        let ask = s.wanted.is_none() && !s.players.contains_key(key) && fits(s, key) && s.asked.insert(key.to_owned());
        if ask { s.wanted = Some(key.to_owned()); }
        ask
    })
}

/// Whether the dropped `key` fits under the hard cap next to the pictures in view and the reloads already asked for.
fn fits(s: &State, key: &str) -> bool {
    let Some(b) = s.dropped.get(key) else { return true };
    let seen: usize = s.players.values().filter(|p| p.seen.is_some_and(|t| now().saturating_duration_since(t) <= VISIBLE_FOR)).map(|p| p.frames.bytes()).sum();
    // The reloads already asked for take their room too (one frame may ask for several).
    let asked: usize = s.asked.iter().filter(|k| *k != key).filter_map(|k| s.dropped.get(k)).sum();
    seen + asked + b <= HARD_BYTES
}

/// A timeline picture dropped for memory that is on screen again: its event id, for the session to decode once more.
pub fn take_reload() -> Option<String> {
    STATE.with_borrow_mut(|s| s.reload.pop())
}

/// The picture whose frames the session should fetch next.
pub fn take_wanted() -> Option<String> {
    STATE.with_borrow_mut(|s| s.wanted.take())
}

/// Call each time `key` is painted with `tex`: with `play` it shows the frame due now and asks for the next repaint when
/// that frame ends (true then); without it (or with «reduce motion», or in the background) it rests on the first frame.
pub fn step(ctx: &egui::Context, key: &str, tex: &egui::TextureHandle, play: bool) -> bool {
    let play = play && !crate::mobile::reduce_motion() && !crate::suspend::is_suspended();
    let next = STATE.with_borrow_mut(|s| {
        let Some(p) = s.players.get_mut(key) else {
            // Over the hard cap with the pictures in view: stay still (no reload loop) until one leaves the view.
            // An mxc (sticker/GIF cell) is asked for by `want`, never through the timeline's reload queue.
            if play && !key.starts_with("mxc://") && !key.starts_with(OWN) && s.dropped.contains_key(key) && fits(s, key) && s.asked.insert(key.to_owned()) {
                s.reload.push(key.to_owned());
            }
            return None;
        };
        if play {
            p.seen = Some(now());
        } else {
            p.started = phase_start(key);
        }
        let (due, wait) = if play { frame_at(&p.frames.delays_ms, now().saturating_duration_since(p.started).as_millis() as u64) } else { (0, 0) };
        if due != p.shown {
            p.shown = due;
            let image = egui::ColorImage::from_rgba_unmultiplied([p.frames.width as usize, p.frames.height as usize], &p.frames.rgba[due]);
            tex.clone().set(image, Default::default());
        }
        play.then_some(wait)
    });
    if let Some(wait) = next {
        ctx.request_repaint_after(Duration::from_millis(u64::from(wait.max(1))));
    }
    next.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_frames() -> Frames {
        Frames { width: 1, height: 1, rgba: vec![vec![255, 0, 0, 255], vec![0, 255, 0, 255]], delays_ms: vec![20, 20], scaled: false }
    }

    #[test]
    fn repaint_only_while_playing_and_oldest_goes_over_the_cap() {
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()); // `step` reads the suspend flag, which the suspend test sets
        clear();
        let ctx = egui::Context::default();
        let tex = ctx.load_texture("t", egui::ColorImage::example(), Default::default());
        insert("a".into(), two_frames());
        assert!(!step(&ctx, "a", &tex, false));
        assert!(step(&ctx, "a", &tex, true));
        assert!(!step(&ctx, "unknown", &tex, true));
        hover("x");
        assert_eq!(take_wanted().as_deref(), Some("x"));
        hover("x");
        assert_eq!(take_wanted(), None);
        clear();
    }

    /// 40 MB of frames: three of them go over the 96 MiB cap.
    fn big() -> Frames {
        Frames { width: 1000, height: 1000, rgba: (0..10).map(|_| vec![0u8; 4_000_000]).collect(), delays_ms: vec![20; 10], scaled: false }
    }

    fn tex(ctx: &egui::Context) -> egui::TextureHandle {
        ctx.load_texture("t", egui::ColorImage::example(), Default::default())
    }

    /// Cells of the GIF tab inserted at different moments share one phase: same delays, same repaint deadline.
    #[test]
    fn mxc_players_share_the_phase_and_timeline_ones_do_not() {
        clear();
        for (i, k) in ["mxc://x/a", "mxc://x/b", "mxc://x/c", "$e1", "$e2"].into_iter().enumerate() {
            SKEW.with(|d| d.set(Duration::from_millis(30 * i as u64)));
            insert(k.into(), two_frames());
        }
        let started = |k: &str| STATE.with_borrow(|s| s.players[k].started);
        assert_eq!(started("mxc://x/a"), started("mxc://x/b"));
        assert_eq!(started("mxc://x/a"), started("mxc://x/c"));
        assert_ne!(started("$e1"), started("$e2"));
        SKEW.with(|d| d.set(Duration::ZERO));
        clear();
    }

    /// Six 40 MB animations in view (240 MB > hard cap): the session fetches at once, yet the GIF tab does not loop.
    #[test]
    fn gif_tab_over_the_hard_cap_does_not_loop_downloads() {
        clear();
        let ctx = egui::Context::default();
        let t = tex(&ctx);
        let keys = ["mxc://x/1", "mxc://x/2", "mxc://x/3", "mxc://x/4", "mxc://x/5", "mxc://x/6"];
        for k in keys { insert(k.into(), big()); step(&ctx, k, &t, true); }
        let mut downloads = 0;
        for _ in 0..20 {
            for k in keys { want(k); step(&ctx, k, &t, true); }
            if let Some(k) = take_wanted() { downloads += 1; insert(k, big()); }
            assert_eq!(take_reload(), None, "an mxc never goes to the timeline's reload queue");
        }
        assert!(downloads <= 1, "{downloads} downloads in 20 passes");
        clear();
    }

    /// A dropped cell painted while another took the slot is asked for again on a later pass.
    #[test]
    fn gif_tab_dropped_cell_with_busy_slot_is_asked_again() {
        clear();
        let ctx = egui::Context::default();
        let t = tex(&ctx);
        insert("mxc://x/a".into(), big());
        step(&ctx, "mxc://x/a", &t, true);
        STATE.with_borrow_mut(|s| s.players.get_mut("mxc://x/a").unwrap().seen = Some(Instant::now() - VISIBLE_FOR * 2));
        insert("mxc://x/b".into(), big());
        insert("mxc://x/c".into(), big());
        assert!(is_dropped("mxc://x/a"));
        assert!(want("mxc://x/z"), "z takes the slot");
        assert!(!want("mxc://x/a"));
        step(&ctx, "mxc://x/a", &t, true);
        assert_eq!(take_reload(), None);
        assert_eq!(take_wanted().as_deref(), Some("mxc://x/z"));
        assert!(want("mxc://x/a"), "slot free again: a is asked");
        assert_eq!(take_wanted().as_deref(), Some("mxc://x/a"));
        clear();
    }

    /// Still playing, or at least somebody asks for its frames again (either fix is fine).
    fn alive(ctx: &egui::Context, key: &str, tex: &egui::TextureHandle) -> bool {
        step(ctx, key, tex, true) || take_reload().as_deref() == Some(key) || take_wanted().as_deref() == Some(key)
    }

    // REGRESSION (timeline): dropped while off screen for more than 2 s, then back in view: the frames are asked for again.
    #[test]
    fn dropped_off_screen_then_back_in_view_asks_again_and_plays() {
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()); // `step` reads the suspend flag, which the suspend test sets
        clear();
        let ctx = egui::Context::default();
        let t = tex(&ctx);
        insert("a".into(), big());
        assert!(step(&ctx, "a", &t, true));
        STATE.with_borrow_mut(|s| s.players.get_mut("a").unwrap().seen = Some(now() - VISIBLE_FOR * 2));
        insert("b".into(), big());
        insert("c".into(), big());
        assert!(!step(&ctx, "a", &t, false), "off screen: nothing asked");
        assert_eq!(take_reload(), None);
        assert!(!step(&ctx, "a", &t, true), "dropped: no frames yet");
        assert_eq!(take_reload().as_deref(), Some("a"));
        assert!(!step(&ctx, "a", &t, true));
        assert_eq!(take_reload(), None, "asked once while the fetch runs");
        insert("a".into(), big()); // the session decoded it again
        assert!(step(&ctx, "a", &t, true));
        clear();
    }

    // Hard cap: visible animations never hold more than 2x the cap; the dropped ones wait for room.
    #[test]
    fn visible_animations_are_bounded_by_the_hard_cap() {
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()); // `step` reads the suspend flag, which the suspend test sets
        clear();
        let ctx = egui::Context::default();
        let t = tex(&ctx);
        for k in 0..8 {
            insert(format!("v{k}"), big());
            assert!(step(&ctx, &format!("v{k}"), &t, true));
        }
        let bytes = STATE.with_borrow(|s| s.bytes);
        assert!(bytes <= HARD_BYTES, "{bytes} bytes held");
        assert!(!step(&ctx, "v0", &t, true));
        assert_eq!(take_reload(), None, "no room for it while the others are in view: stays still");
        clear();
    }

    // REGRESSION (endless reload): 6 and 8 visible of 40 MB are over the hard cap; the state must settle.
    #[test]
    fn visible_over_the_hard_cap_settles_without_reload_loop() {
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()); // `step` reads the suspend flag, which the suspend test sets
        for n in [6, 8] {
            clear();
            let ctx = egui::Context::default();
            let t = tex(&ctx);
            let keys: Vec<String> = (0..n).map(|k| format!("v{k}")).collect();
            for k in &keys {
                insert(k.clone(), big());
                step(&ctx, k, &t, true);
            }
            let mut reloads = 0;
            for _ in 0..300 {
                for k in &keys {
                    step(&ctx, k, &t, true);
                }
                while let Some(k) = take_reload() {
                    reloads += 1;
                    insert(k, big());
                }
                assert!(STATE.with_borrow(|s| s.bytes) <= HARD_BYTES);
            }
            assert!(reloads <= n, "{n} visible: {reloads} reloads");
            // One leaves the view: a still one starts again by itself.
            let still = keys.iter().find(|k| !STATE.with_borrow(|s| s.players.contains_key(*k))).unwrap().clone();
            let gone = keys.iter().find(|k| **k != still && STATE.with_borrow(|s| s.players.contains_key(*k))).unwrap().clone();
            STATE.with_borrow_mut(|s| s.players.get_mut(&gone).unwrap().seen = Some(now() - VISIBLE_FOR * 2));
            step(&ctx, &still, &t, true);
            assert_eq!(take_reload().as_deref(), Some(still.as_str()), "{n} visible: nothing restarts");
            insert(still, big());
            assert!(STATE.with_borrow(|s| s.bytes) <= HARD_BYTES);
            clear();
        }
    }

    // A reloaded picture is no longer «dropped»: closed afterwards, painting it again asks for nothing.
    #[test]
    fn reinserted_picture_is_not_dropped_any_more() {
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()); // `step` reads the suspend flag, which the suspend test sets
        clear();
        let ctx = egui::Context::default();
        let t = tex(&ctx);
        for k in 0..8 {
            insert(format!("v{k}"), big());
            step(&ctx, &format!("v{k}"), &t, true);
        }
        insert("v0".into(), big());
        remove("v0");
        step(&ctx, "v0", &t, true);
        assert_eq!(take_reload(), None);
        clear();
    }

    // REGRESSION (animations freeze): the cache drops the oldest animation even while it is on screen, and never reloads it.
    #[test]
    fn visible_animation_survives_going_over_the_cache_cap() {
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()); // `step` reads the suspend flag, which the suspend test sets
        clear();
        let ctx = egui::Context::default();
        let t = tex(&ctx);
        insert("a".into(), big());
        assert!(step(&ctx, "a", &t, true));
        insert("b".into(), big());
        insert("c".into(), big());
        assert!(alive(&ctx, "a", &t), "a is painted with play=true but is frozen: evicted and never asked for again");
        clear();
    }

    // Same, many cycles later: the frame shown still changes with time.
    #[test]
    fn frame_still_changes_after_many_cycles_and_eviction_pressure() {
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()); // `step` reads the suspend flag, which the suspend test sets
        clear();
        let ctx = egui::Context::default();
        let t = tex(&ctx);
        insert("a".into(), two_frames());
        for k in 0..20 {
            insert(format!("filler{k}"), big()); // keeps pushing the cache over the cap
            assert!(alive(&ctx, "a", &t), "frozen after {k} fillers");
            STATE.with_borrow_mut(|s| s.players.get_mut("a").unwrap().started = now() - Duration::from_millis(25));
            step(&ctx, "a", &t, true);
            assert_eq!(STATE.with_borrow(|s| s.players["a"].shown), 1, "frame {k} must have moved on");
        }
        clear();
    }

    // Hover/touch must restart a stopped animation each time, not just the first time (`asked` is never cleared).
    #[test]
    fn hover_restarts_an_animation_stopped_again() {
        clear();
        hover("a");
        assert_eq!(take_wanted().as_deref(), Some("a"));
        insert("a".into(), big());
        insert("b".into(), big());
        insert("c".into(), big()); // "a" stopped again
        hover("a");
        assert_eq!(take_wanted().as_deref(), Some("a"), "second hover on a stopped animation does nothing");
        clear();
    }

    // Guard (green today, must stay so): not playing (off screen, minimized) -> no repaint request at all.
    #[test]
    fn not_playing_asks_no_repaint() {
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()); // `step` reads the suspend flag, which the suspend test sets
        clear();
        let ctx = egui::Context::default();
        let t = tex(&ctx);
        insert("a".into(), two_frames());
        for _ in 0..3 {
            ctx.run_ui(Default::default(), |_| {}).textures_delta.clear(); // the first passes ask for repaints of their own
        }
        let mut out = ctx.run_ui(Default::default(), |ui| assert!(!step(ui.ctx(), "a", &t, false)));
        out.textures_delta.clear();
        let d = out.viewport_output.values().next().unwrap().repaint_delay;
        assert!(d > Duration::from_secs(1), "repaint requested while not playing: {d:?}");
        clear();
    }

    /// 40 MB in one still frame: the same weight as `big()`, without the copies a frame change costs.
    fn heavy() -> Frames {
        Frames { width: 1, height: 1, rgba: vec![vec![0u8; 40_000_000]], delays_ms: vec![20], scaled: false }
    }

    // REGRESSION (reload chain): a window of `w` 40 MB pictures scrolls one at a time over 12; each scroll costs few reloads.
    #[test]
    fn scrolling_over_the_hard_cap_costs_one_or_two_reloads_per_scroll() {
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()); // `step` reads the suspend flag, which the suspend test sets
        let ctx = egui::Context::default();
        let t = tex(&ctx);
        for (w, limit) in [(4usize, 1), (5, 1), (6, 2), (8, 2)] {
            clear();
            let mut loaded = HashSet::new();
            let mut worst = 0;
            for shift in 0..36usize {
                let vis: Vec<usize> = (0..w).map(|k| (shift + k) % 12).collect();
                STATE.with_borrow_mut(|s| for (k, p) in s.players.iter_mut() {
                    if !vis.iter().any(|v| format!("g{v}") == *k) { p.seen = Some(now() - VISIBLE_FOR * 2); }
                });
                let mut reloads = 0;
                for _ in 0..60 {
                    for &v in &vis {
                        let k = format!("g{v}");
                        if loaded.insert(v) { insert(k.clone(), heavy()); }
                        step(&ctx, &k, &t, true);
                    }
                    if let Some(k) = take_reload() { reloads += 1; insert(k, heavy()); } // the session serves one per frame
                }
                worst = worst.max(reloads);
                assert!(STATE.with_borrow(|s| s.bytes) <= HARD_BYTES);
            }
            assert!(worst <= limit, "{w} visible: {worst} reloads in one scroll (limit {limit})");
        }
        clear();
    }

    // REGRESSION (secondary windows): a room change keeps the animations of the rows other windows still show.
    #[test]
    fn retain_keeps_only_the_wanted_keys() {
        clear();
        insert("keep".into(), two_frames());
        insert("drop".into(), two_frames());
        retain(|k| k == "keep");
        STATE.with_borrow(|s| {
            assert!(s.players.contains_key("keep") && !s.players.contains_key("drop"));
            assert_eq!(s.order.len(), 1);
            assert_eq!(s.bytes, s.players["keep"].frames.bytes());
        });
        clear();
    }

    // Guard: works without a fixed 100 ms tick (19e97ce3): the step itself asks for a repaint within the frame duration.
    #[test]
    fn playing_asks_repaint_within_the_frame_duration() {
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()); // `step` reads the suspend flag, which the suspend test sets
        clear();
        let ctx = egui::Context::default();
        let t = tex(&ctx);
        insert("a".into(), two_frames());
        let mut out = ctx.run_ui(Default::default(), |ui| assert!(step(ui.ctx(), "a", &t, true)));
        out.textures_delta.clear();
        let d = out.viewport_output.values().next().unwrap().repaint_delay;
        assert!(d <= Duration::from_millis(20), "repaint_delay={d:?}");
        clear();
    }
}
