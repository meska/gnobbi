use matrix_desktop::video_backend::*;
use matrix_desktop::video_player::*;
use std::{cell::RefCell, rc::Rc};

#[derive(Default)]
struct State {
    log: Vec<String>,
    duration: f64,
    ready_unknown_duration: bool,
    poll_while_paused: bool,
    position: f64,
    playing: bool,
    failed: bool,
    ended: bool,
    frames: u32,
    dropped: bool,
}

struct Fake(Rc<RefCell<State>>);

impl Playback for Fake {
    fn play(&self) { let mut s = self.0.borrow_mut(); s.playing = true; s.log.push("play".into()) }
    fn pause(&self) { let mut s = self.0.borrow_mut(); s.playing = false; s.log.push("pause".into()) }
    fn mute(&self, m: bool) { self.0.borrow_mut().log.push(format!("mute {m}")) }
    fn set_looping(&self, on: bool) { self.0.borrow_mut().log.push(format!("loop {on}")) }
    fn seek(&self, t: f64) { let mut s = self.0.borrow_mut(); s.position = t; s.log.push(format!("seek {t}")) }
    fn position(&self) -> f64 { self.0.borrow().position }
    fn duration(&self) -> f64 { self.0.borrow().duration }
    fn ready(&self) -> bool { let s = self.0.borrow(); s.duration > 0. || s.ready_unknown_duration }
    fn poll_while_paused(&self) -> bool { self.0.borrow().poll_while_paused }
    fn playing(&self) -> bool { self.0.borrow().playing }
    fn failed(&self) -> bool { self.0.borrow().failed }
    fn ended(&self) -> bool { self.0.borrow().ended }
    fn frame(&self) -> Option<Frame> {
        let mut s = self.0.borrow_mut();
        (s.frames > 0).then(|| { s.frames -= 1; Frame { width: 1, height: 1, rgba: vec![1, 2, 3, 255] } })
    }
}

impl Drop for Fake {
    fn drop(&mut self) { self.0.borrow_mut().dropped = true }
}

/// A backend whose `open` hands out fakes (one shared state per key) and refuses the key «nope».
fn rig() -> (Backend, Players, Rc<RefCell<State>>) {
    let st = Rc::new(RefCell::new(State { duration: 5., ..Default::default() }));
    let shared = st.clone();
    let open: Open = Box::new(move |_, key| (key != "nope").then(|| Box::new(Fake(shared.clone())) as Box<dyn Playback>));
    (Backend::new(open), Players::new(), st)
}

fn vis(key: &str) -> Visible {
    Visible { key: key.into(), downloaded: true }
}

#[test]
fn an_inline_video_starts_muted_and_looping_then_plays_once_loaded() {
    let (mut b, mut p, st) = rig();
    let cmds = p.sync(&[vis("a")]);
    st.borrow_mut().duration = 0.;
    b.run(&mut p, cmds);
    assert_eq!(st.borrow().log, ["mute true", "loop true"]);
    assert_eq!(p.state("a"), PlayerState::Loading);
    assert!(b.poll(&mut p).repaint_after.is_some(), "loading keeps the polls going");
    st.borrow_mut().duration = 5.;
    b.poll(&mut p);
    assert_eq!(p.state("a"), PlayerState::Playing);
    assert!(st.borrow().playing);
}

#[test]
fn a_ready_video_with_unknown_duration_plays_without_seek() {
    let (mut b, mut p, st) = rig();
    let cmds = p.open_fullscreen("a");
    { let mut s = st.borrow_mut(); s.duration = 0.; s.ready_unknown_duration = true; s.position = 2.; }
    b.run(&mut p, cmds);
    b.poll(&mut p);
    b.poll(&mut p);
    let view = p.fullscreen_view().unwrap();
    assert_eq!(view.state, PlayerState::Playing);
    assert_eq!((view.position, view.duration), (2., 0.));
    assert!(p.fullscreen_seek(1.).is_empty());
}

#[test]
fn frames_come_out_once_and_an_idle_backend_asks_for_no_repaint() {
    let (mut b, mut p, st) = rig();
    let cmds = p.sync(&[vis("a")]);
    b.run(&mut p, cmds);
    st.borrow_mut().frames = 1;
    let polled = b.poll(&mut p);
    assert_eq!(polled.frames.len(), 1);
    assert_eq!(polled.frames[0].0, Surface::Inline);
    assert_eq!(polled.frames[0].1, "a");
    assert!(b.poll(&mut p).frames.is_empty());
    let none = Backend::new(Box::new(|_, _| None)).poll(&mut p);
    assert!(none.frames.is_empty() && none.repaint_after.is_none());
}

#[test]
fn a_paused_fullscreen_stops_the_ticks_after_its_picture_and_a_seek_wakes_them() {
    let (mut b, mut p, st) = rig();
    let cmds = p.open_fullscreen("a");
    b.run(&mut p, cmds);
    st.borrow_mut().frames = 1;
    b.poll(&mut p);
    let cmds = p.fullscreen_toggle_play();
    b.run(&mut p, cmds);
    assert!(!st.borrow().playing);
    assert!(b.poll(&mut p).repaint_after.is_none(), "paused with its picture shown: no repaint");
    st.borrow_mut().poll_while_paused = true;
    assert_eq!(b.poll(&mut p).repaint_after, Some(std::time::Duration::from_millis(250)));
    st.borrow_mut().poll_while_paused = false;
    let cmds = p.fullscreen_seek(2.0);
    b.run(&mut p, cmds);
    assert_eq!(st.borrow().position, 2.0);
    assert!(b.poll(&mut p).repaint_after.is_some(), "a seek waits for its picture");
    st.borrow_mut().frames = 1;
    assert_eq!(b.poll(&mut p).frames.len(), 1);
    assert!(b.poll(&mut p).repaint_after.is_none());
}

#[test]
fn fullscreen_has_sound_reports_the_playhead_and_mute_toggles() {
    let (mut b, mut p, st) = rig();
    let cmds = p.open_fullscreen("a");
    b.run(&mut p, cmds);
    assert_eq!(st.borrow().log[..2], ["mute false", "loop false"]);
    st.borrow_mut().position = 1.5;
    b.poll(&mut p);
    assert_eq!(p.fullscreen_view().unwrap().position, 1.5);
    assert_eq!(p.fullscreen_view().unwrap().duration, 5.0);
    let cmds = p.fullscreen_toggle_mute();
    b.run(&mut p, cmds);
    assert_eq!(st.borrow().log.last().unwrap(), "mute true");
}

#[test]
fn a_fullscreen_video_that_ends_stops_and_does_not_loop() {
    let (mut b, mut p, st) = rig();
    let cmds = p.open_fullscreen("a");
    b.run(&mut p, cmds);
    b.poll(&mut p);
    st.borrow_mut().ended = true;
    st.borrow_mut().playing = false;
    b.poll(&mut p);
    assert_eq!(p.fullscreen_view().unwrap().state, PlayerState::Paused);
    assert!(!st.borrow().log.iter().any(|l| l.starts_with("seek")));
}

#[test]
fn a_video_the_system_cannot_open_or_decode_ends_in_error_and_frees_its_player() {
    let (mut b, mut p, st) = rig();
    let cmds = p.sync(&[vis("nope")]);
    b.run(&mut p, cmds);
    assert_eq!(p.state("nope"), PlayerState::Error);
    assert_eq!(b.alive(), 0);
    let cmds = p.sync(&[vis("a")]);
    b.run(&mut p, cmds);
    st.borrow_mut().failed = true;
    b.poll(&mut p);
    assert_eq!(p.state("a"), PlayerState::Error);
    assert_eq!(b.alive(), 0);
    assert!(st.borrow().dropped);
}

#[test]
fn a_paused_player_failure_is_reported_and_auto_retry_can_be_disabled() {
    let (mut b, mut p, st) = rig();
    p.remember_errors(true);
    let cmds = p.sync(&[vis("a")]);
    b.run(&mut p, cmds);
    st.borrow_mut().failed = true;
    b.poll(&mut p);
    assert_eq!(p.state("a"), PlayerState::Error);
    assert!(p.sync(&[]).is_empty());
    assert!(p.sync(&[vis("a")]).is_empty());
    let cmds = p.open_fullscreen("a");
    b.run(&mut p, cmds);
    st.borrow_mut().failed = false;
    b.poll(&mut p);
    let cmds = p.fullscreen_toggle_play();
    b.run(&mut p, cmds);
    st.borrow_mut().failed = true;
    b.poll(&mut p);
    assert_eq!(p.fullscreen_view().unwrap().state, PlayerState::Error);
}

#[test]
fn leaving_the_view_and_opening_fullscreen_release_the_players() {
    let (mut b, mut p, st) = rig();
    let cmds = p.sync(&[vis("a")]);
    b.run(&mut p, cmds);
    assert_eq!(b.alive(), 1);
    let cmds = p.sync(&[]);
    b.run(&mut p, cmds);
    assert_eq!((b.alive(), st.borrow().dropped), (0, true));
    let cmds = p.sync(&[vis("a")]);
    b.run(&mut p, cmds);
    let cmds = p.open_fullscreen("a");
    b.run(&mut p, cmds);
    assert_eq!(b.alive(), 1, "the inline player is gone, only the fullscreen one lives");
    let cmds = p.close_fullscreen();
    b.run(&mut p, cmds);
    assert_eq!(b.alive(), 0);
}
