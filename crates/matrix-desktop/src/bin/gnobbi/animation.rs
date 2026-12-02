//! Playback of animated pictures (GIF, WebP, APNG). The texture stays the one of the existing caches (the timeline's
//! `pictures`, the sticker tab's `avatars`): a step uploads the frame due into it. No frame is asked for while the
//! picture is not painted, so an idle window with no animated picture on screen costs nothing.
use eframe::egui;
use matrix_engine::anim::{Frames, frame_at};
use std::{cell::RefCell, collections::{HashMap, HashSet, VecDeque}, time::{Duration, Instant}};

/// Decoded frames kept in all; past this the oldest animation not on screen goes (a visible one is never dropped).
const MAX_BYTES: usize = 96 * 1024 * 1024;

/// A player stepped within this long is on screen (a playing one repaints at least every frame).
const VISIBLE_FOR: Duration = Duration::from_secs(2);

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
}

thread_local! {
    // UI thread only.
    static STATE: RefCell<State> = RefCell::default();
}

/// Registers the frames of picture `key` (an event id in the chat, an mxc in the sticker tab).
pub fn insert(key: String, frames: Frames) {
    STATE.with_borrow_mut(|s| {
        s.bytes += frames.bytes();
        if let Some(old) = s.players.insert(key.clone(), Player { frames, started: Instant::now(), shown: 0, seen: None }) {
            s.bytes -= old.frames.bytes();
        } else {
            s.order.push_back(key.clone());
        }
        s.asked.remove(&key); // the fetch is over: a later hover may ask again if it gets dropped
        while s.bytes > MAX_BYTES {
            let hidden = s.order.iter().position(|k| k != &key && s.players[k].seen.is_none_or(|t| t.elapsed() > VISIBLE_FOR));
            let Some(k) = hidden.and_then(|i| s.order.remove(i)) else { break }; // all on screen: bounded by what is visible
            if let Some(p) = s.players.remove(&k) {
                s.bytes -= p.frames.bytes();
            }
        }
    });
}

/// Forgets the animation of `key` (a closed editor does not keep up to 64 MiB until the room changes).
pub fn remove(key: &str) {
    STATE.with_borrow_mut(|s| {
        if let Some(p) = s.players.remove(key) {
            s.bytes -= p.frames.bytes();
            s.order.retain(|k| k != key);
        }
    });
}

/// Forgets every animation (a room change drops the pictures too).
pub fn clear() {
    STATE.with_borrow_mut(|s| *s = State::default());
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

/// The picture whose frames the session should fetch next.
pub fn take_wanted() -> Option<String> {
    STATE.with_borrow_mut(|s| s.wanted.take())
}

/// Call each time `key` is painted with `tex`: with `play` it shows the frame due now and asks for the next repaint when
/// that frame ends (true then); without it (or with «reduce motion», or in the background) it rests on the first frame.
pub fn step(ctx: &egui::Context, key: &str, tex: &egui::TextureHandle, play: bool) -> bool {
    let play = play && !crate::mobile::reduce_motion() && !crate::suspend::is_suspended();
    let next = STATE.with_borrow_mut(|s| {
        let p = s.players.get_mut(key)?;
        if play {
            p.seen = Some(Instant::now());
        }
        if !play {
            p.started = Instant::now();
        }
        let (due, wait) = if play { frame_at(&p.frames.delays_ms, p.started.elapsed().as_millis() as u64) } else { (0, 0) };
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

    /// Still playing, or at least somebody asks for its frames again (either fix is fine).
    fn alive(ctx: &egui::Context, key: &str, tex: &egui::TextureHandle) -> bool {
        step(ctx, key, tex, true) || take_wanted().as_deref() == Some(key)
    }

    // REGRESSION (animations freeze): the cache drops the oldest animation even while it is on screen, and never reloads it.
    #[test]
    fn visible_animation_survives_going_over_the_cache_cap() {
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
        clear();
        let ctx = egui::Context::default();
        let t = tex(&ctx);
        insert("a".into(), two_frames());
        for k in 0..20 {
            insert(format!("filler{k}"), big()); // keeps pushing the cache over the cap
            assert!(alive(&ctx, "a", &t), "frozen after {k} fillers");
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

    // Guard: works without a fixed 100 ms tick (19e97ce3): the step itself asks for a repaint within the frame duration.
    #[test]
    fn playing_asks_repaint_within_the_frame_duration() {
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
