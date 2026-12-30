//! Scroll benchmark (debug / `test-hooks` builds): the real timeline, video players and animations over a synthetic room,
//! scrolled up and down by itself; prints frame times and where they go. Run with `scripts/scroll-bench.sh`.
//! `GNOBBI_SCROLL_BENCH=<media dir>`, `GNOBBI_BENCH_SET=text|photo|video|gif|sticker|mixed`, `GNOBBI_BENCH_AUTOPLAY=0|1`.
use crate::{timeline, video_ui::VideoUi};
use eframe::egui::{self, Event, vec2};
use matrix_desktop::video_backend::{Frame, Playback, apple_open};
use matrix_desktop::{DemoHistory, Theme};
use matrix_engine::history::{Media, MediaKind};
use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc, time::Instant};

const WARMUP: f64 = 4.;
/// A whole number of `LEG` pairs: the scroll ends where it began, at the bottom, on the media rows.
const SCROLL: f64 = 25.;
const IDLE: f64 = 4.;
/// Points per second of the automatic scroll.
const SPEED: f32 = 1500.;
/// Seconds in one direction before turning back.
const LEG: f64 = 2.5;
const ROWS: usize = 40;
const MEDIA_ROWS: usize = 14;

#[derive(Default)]
struct Probe {
    /// Milliseconds of each call, on the UI thread.
    open: Vec<f64>,
    copy: Vec<f64>,
    release: Vec<f64>,
    bytes: u64,
}

struct Timed(Box<dyn Playback>, Rc<RefCell<Probe>>);

fn ms(at: Instant) -> f64 { at.elapsed().as_secs_f64() * 1000. }

impl Playback for Timed {
    fn play(&self) { self.0.play() }
    fn pause(&self) { self.0.pause() }
    fn mute(&self, m: bool) { self.0.mute(m) }
    fn set_looping(&self, on: bool) { self.0.set_looping(on) }
    fn seek(&self, s: f64) { self.0.seek(s) }
    fn position(&self) -> f64 { self.0.position() }
    fn duration(&self) -> f64 { self.0.duration() }
    fn playing(&self) -> bool { self.0.playing() }
    fn failed(&self) -> bool { self.0.failed() }
    fn ended(&self) -> bool { self.0.ended() }
    fn limit(&self, side: u32) { self.0.limit(side) }
    fn frame(&self) -> Option<Frame> {
        let at = Instant::now();
        let frame = self.0.frame();
        if let Some(f) = &frame {
            let mut p = self.1.borrow_mut();
            p.copy.push(ms(at));
            p.bytes += f.rgba.len() as u64;
        }
        frame
    }
}

impl Drop for Timed {
    fn drop(&mut self) {
        let at = Instant::now();
        drop(std::mem::replace(&mut self.0, Box::new(Gone)));
        self.1.borrow_mut().release.push(ms(at));
    }
}

struct Gone;
impl Playback for Gone {
    fn play(&self) {}
    fn pause(&self) {}
    fn mute(&self, _: bool) {}
    fn set_looping(&self, _: bool) {}
    fn seek(&self, _: f64) {}
    fn position(&self) -> f64 { 0. }
    fn duration(&self) -> f64 { 0. }
    fn playing(&self) -> bool { false }
    fn failed(&self) -> bool { false }
    fn ended(&self) -> bool { false }
    fn frame(&self) -> Option<Frame> { None }
}

struct Bench {
    set: String,
    autoplay: bool,
    history: DemoHistory,
    heights: timeline::Heights,
    pictures: timeline::Pictures,
    avatars: timeline::Avatars,
    video: VideoUi,
    videos: HashMap<String, Arc<[u8]>>,
    probe: Rc<RefCell<Probe>>,
    started: Option<Instant>,
    measuring: bool,
    seen: Vec<String>,
    /// Per frame of the scroll phase.
    interval: Vec<f64>,
    cpu: Vec<f64>,
    video_ms: Vec<f64>,
    timeline_ms: Vec<f64>,
    last: Option<Instant>,
    idle_frames: u32,
    done: bool,
    ui_ms: Vec<f64>,
    /// Videos on screen, per frame of the scroll.
    visible: Vec<f64>,
    /// Animated pictures: their bytes, to decode again the ones `animation` dropped for memory (as the session does, off the UI thread).
    animated: HashMap<String, Arc<[u8]>>,
    decoded: (std::sync::mpsc::Sender<(String, matrix_engine::anim::Frames)>, std::sync::mpsc::Receiver<(String, matrix_engine::anim::Frames)>),
    reloads: u32,
}

impl eframe::App for Bench {
    fn raw_input_hook(&mut self, _: &egui::Context, input: &mut egui::RawInput) {
        // The real mouse stays out: a run does not depend on where it is.
        input.events.clear();
        let Some(t) = self.started.map(|s| s.elapsed().as_secs_f64() - WARMUP) else { return };
        // GNOBBI_BENCH_STILL: the list stays put, the videos play under it.
        if !(0. ..SCROLL).contains(&t) || std::env::var_os("GNOBBI_BENCH_STILL").is_some() { return; }
        let back = ((t / LEG) as u64).is_multiple_of(2);
        let step = SPEED * input.predicted_dt * if back { 1. } else { -1. };
        let at = input.screen_rect.map_or(egui::pos2(500., 400.), |r| r.center());
        input.events.push(Event::PointerMoved(at));
        input.events.push(Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0., step), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: egui::Modifiers::NONE });
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let now = Instant::now();
        let t = now.duration_since(*self.started.get_or_insert(now)).as_secs_f64() - WARMUP;
        let measuring = (0. ..SCROLL).contains(&t);
        if measuring {
            if !self.measuring {
                *self.probe.borrow_mut() = Probe::default();
            } else {
                if let Some(last) = self.last { self.interval.push(now.duration_since(last).as_secs_f64() * 1000.); }
                // The previous frame: ui, tessellation, texture uploads and paint; no vsync wait.
                if let Some(cpu) = frame.info().cpu_usage { self.cpu.push(f64::from(cpu) * 1000.); }
            }
        } else if self.measuring {
            self.report();
        }
        self.measuring = measuring;
        self.last = Some(now);

        while let Some(key) = crate::animation::take_reload() {
            if let Some(data) = self.animated.get(&key).cloned() {
                let (tx, ctx) = (self.decoded.0.clone(), ui.ctx().clone());
                std::thread::spawn(move || {
                    if let Some(frames) = matrix_engine::anim::decode(&data) { let _ = tx.send((key, frames)); ctx.request_repaint(); }
                });
            }
        }
        while let Ok((key, frames)) = self.decoded.1.try_recv() {
            if measuring { self.reloads += 1; }
            crate::animation::insert(key, frames);
        }

        // As `Session::drive_video`: the bytes of one video on screen a frame, then the players.
        if let Some((key, data)) = self.seen.iter().find(|k| !self.video.has(k)).and_then(|k| self.videos.get_key_value(k)) {
            self.video.put(key, data.clone());
        }
        let at = Instant::now();
        let ctx = ui.ctx().clone();
        self.video.frame(&ctx, &self.seen);
        if measuring { self.video_ms.push(ms(at)); }

        let fetched = self.videos.keys().map(|k| matrix_domain::EventId::new(k)).collect();
        let mut acts = timeline::Acts { video_frames: self.video.inline_frames(), auto: Some(timeline::AutoView { fetched, ..Default::default() }), ..Default::default() };
        let tokens = Theme::Classic.tokens();
        let at = Instant::now();
        egui::CentralPanel::default().show(ui, |ui| {
            timeline::show(ui, 0, self.history.events(), &self.history, &mut self.heights, &self.pictures, &self.avatars, &mut acts, 3, &Default::default(), &tokens, None, None);
        });
        if acts.scrolled { self.video.scrolled(&ctx); }
        if measuring {
            self.timeline_ms.push(ms(at));
            self.visible.push(acts.video_seen.len() as f64);
            self.ui_ms.push(ms(now));
        }
        self.seen = if self.autoplay { acts.video_seen.iter().map(|id| id.as_str().to_owned()).collect() } else { Vec::new() };

        if t < SCROLL {
            ctx.request_repaint();
        } else if t < SCROLL + IDLE {
            // Nothing asks but what is on screen; the first second is the scroll settling.
            if t > SCROLL + 1. { self.idle_frames += 1; }
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        } else if !std::mem::replace(&mut self.done, true) {
            println!("RESULT set={} autoplay={} idle_repaints_per_s={:.1}", self.set, u8::from(self.autoplay), f64::from(self.idle_frames) / (IDLE - 1.));
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

fn line(name: &str, v: &[f64]) {
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    let q = |p: f64| s.get(((s.len() as f64 - 1.) * p).round() as usize).copied().unwrap_or(0.);
    let over = |b: f64| s.iter().filter(|x| **x > b).count();
    println!("  {name:<12} n={:<5} p50={:<7.2} p95={:<7.2} p99={:<7.2} max={:<7.2} sum={:<8.0} >8.3ms={} >16.7ms={}", s.len(), q(0.5), q(0.95), q(0.99), q(1.), s.iter().sum::<f64>(), over(8.34), over(16.7));
}

impl Bench {
    fn report(&self) {
        let p = self.probe.borrow();
        println!("RESULT set={} autoplay={} scroll_s={SCROLL} speed_pt_s={SPEED}", self.set, u8::from(self.autoplay));
        line("interval", &self.interval);
        line("cpu_frame", &self.cpu);
        line("ui", &self.ui_ms);
        line("video_frame", &self.video_ms);
        line("timeline", &self.timeline_ms);
        line("player_open", &p.open);
        line("frame_copy", &p.copy);
        line("player_drop", &p.release);
        let lost = self.interval.iter().filter(|x| **x > 25.).count();
        println!("  missed_vsync={lost} video_rgba_MB_per_s={:.0} videos_on_screen_avg={:.1} animation_reloads={}", p.bytes as f64 / 1e6 / SCROLL, self.visible.iter().sum::<f64>() / self.visible.len().max(1) as f64, self.reloads);
    }
}

fn files(dir: &std::path::Path, prefix: &str, ext: &str) -> Vec<Vec<u8>> {
    let mut paths: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().filter_map(|e| Some(e.ok()?.path())).filter(|p| {
        p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(prefix) && n.ends_with(ext))
    }).collect();
    paths.sort();
    assert!(!paths.is_empty(), "no {prefix}*{ext} in {}", dir.display());
    paths.iter().map(|p| std::fs::read(p).unwrap()).collect()
}

fn texture(ctx: &egui::Context, name: &str, data: &[u8]) -> egui::TextureHandle {
    let rgba = image::load_from_memory(data).unwrap().to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    ctx.load_texture(name, egui::ColorImage::from_rgba_unmultiplied(size, &rgba), Default::default())
}

impl Bench {
    fn new(ctx: &egui::Context, dir: &std::path::Path, set: String, autoplay: bool) -> Self {
        let scope = matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!bench:fixture.invalid") };
        let mut history = DemoHistory::new(scope, ROWS);
        let mut pictures = timeline::Pictures::new();
        let mut videos = HashMap::new();
        let mut animated = HashMap::new();
        let clips = files(dir, "video", ".mp4");
        let posters = files(dir, "video", ".png");
        let gifs = files(dir, "gif", ".gif");
        let stickers = files(dir, "sticker", ".png");
        let kinds: &[&str] = match set.as_str() {
            "text" => &[],
            "photo" => &["photo"],
            "video" => &["video"],
            "gif" => &["gif"],
            "sticker" => &["sticker"],
            _ => &["video", "video", "gif", "video", "sticker"],
        };
        for (n, e) in history.events_mut().iter_mut().skip(ROWS - MEDIA_ROWS).enumerate() {
            let Some(kind) = kinds.get(n % kinds.len().max(1)) else { break };
            let matrix_domain::TimelineId::Server(id) = e.id.id.clone() else { continue };
            e.text = String::new();
            let sticker = *kind == "sticker";
            let (data, animation, dims) = match *kind {
                "gif" => (&gifs[n % gifs.len()], true, (480, 270)),
                "sticker" => (&stickers[n % stickers.len()], true, (512, 512)),
                _ => (&posters[n % posters.len()], false, (1280, 720)),
            };
            pictures.insert(id.clone(), texture(ctx, id.as_str(), data));
            if animation {
                animated.insert(id.as_str().to_owned(), Arc::<[u8]>::from(data.clone()));
                crate::animation::insert(id.as_str().to_owned(), matrix_engine::anim::decode(data).expect("animated fixture"));
            }
            let video = *kind == "video";
            if video {
                videos.insert(id.as_str().to_owned(), Arc::<[u8]>::from(clips[n % clips.len()].clone()));
            }
            e.media = Some(Media {
                kind: if video { MediaKind::Video } else { MediaKind::Image },
                label: if sticker { "Sticker".into() } else if video { "Video".into() } else { "Image".into() },
                animated: animation, encrypted: false, dims: Some(dims), album: None, thumb: None,
                sticker: sticker.then(|| matrix_engine::stickers::Sticker { shortcode: "s".into(), body: "s".into(), url: "mxc://fixture/s".into(), mimetype: Some("image/png".into()), width: Some(512), height: Some(512), size: None }),
            });
        }
        let probe = Rc::new(RefCell::new(Probe::default()));
        let shared = probe.clone();
        let video = VideoUi::with(true, move |bytes| {
            let mut real = apple_open(move |key| bytes.borrow().get(key).cloned());
            Box::new(move |surface, key| {
                let at = Instant::now();
                let player = real(surface, key)?;
                shared.borrow_mut().open.push(ms(at));
                Some(Box::new(Timed(player, shared.clone())) as Box<dyn Playback>)
            })
        });
        Self {
            set, autoplay, history, pictures, videos, video, probe, heights: Default::default(), avatars: Default::default(),
            started: None, measuring: false, seen: Vec::new(), interval: Vec::new(), cpu: Vec::new(), video_ms: Vec::new(), timeline_ms: Vec::new(), last: None, idle_frames: 0, done: false, ui_ms: Vec::new(), visible: Vec::new(), animated, decoded: std::sync::mpsc::channel(), reloads: 0,
        }
    }
}

pub fn run(dir: std::path::PathBuf) -> eframe::Result {
    let set = std::env::var("GNOBBI_BENCH_SET").unwrap_or_else(|_| "mixed".into());
    let autoplay = std::env::var("GNOBBI_BENCH_AUTOPLAY").as_deref() != Ok("0");
    let viewport = egui::ViewportBuilder::default().with_inner_size([1000., 900.]).with_title("Gnobbi scroll bench").with_always_on_top().with_active(false);
    eframe::run_native("Gnobbi scroll bench", eframe::NativeOptions { viewport, ..Default::default() }, Box::new(move |cc| {
        crate::icons::register(&cc.egui_ctx);
        Ok(Box::new(Bench::new(&cc.egui_ctx, &dir, set, autoplay)))
    }))
}
