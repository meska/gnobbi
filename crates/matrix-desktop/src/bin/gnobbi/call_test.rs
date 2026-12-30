//! «Call test», a page of the «Calls» settings: the microphone recorded and played back here, the
//! test of the server's calls (`matrix_desktop::call_test`, it only ever sends a tone) and our own
//! camera shown here only.
use crate::list::rgb;
use eframe::egui::{self, RichText};
use matrix_desktop::audio_player::{AudioOutput, Player};
use matrix_desktop::call::{Picture, Preview};
use matrix_domain::call::AudioSettings;
use matrix_desktop::call_state::{ServerTest, TestFailure};
use matrix_desktop::voice_recorder::Recorder;
use matrix_desktop::{DesignTokens, i18n};

/// The recording stops by itself and is played back.
const SECONDS: u64 = 5;

/// The microphone while it records: [`Recorder`], or a stand-in in tests, which have no device.
trait Capture {
    fn elapsed_secs(&self) -> u64;
    fn level(&self) -> f32;
    fn finish(self: Box<Self>) -> (Vec<i16>, u32);
}

impl Capture for Recorder {
    fn elapsed_secs(&self) -> u64 {
        Recorder::elapsed_secs(self)
    }

    fn level(&self) -> f32 {
        Recorder::level(self)
    }

    fn finish(self: Box<Self>) -> (Vec<i16>, u32) {
        Recorder::finish(*self)
    }
}

/// `level` times a volume of «Audio», in percent.
fn scaled(level: f32, percent: u16) -> f32 {
    (level * f32::from(percent) / 100.).clamp(-1., 1.)
}

#[derive(Default)]
enum Mic {
    #[default]
    Idle,
    Recording(Box<dyn Capture>),
    Playing(AudioOutput),
    Failed(&'static str),
}

/// The camera while it shows: [`Preview`], or a stand-in in tests, which have no device.
trait Viewfinder {
    fn news(&mut self) -> Option<Option<Picture>>;
    fn failed(&mut self) -> bool;
}

impl Viewfinder for Preview {
    fn news(&mut self) -> Option<Option<Picture>> {
        self.take()
    }

    fn failed(&mut self) -> bool {
        Preview::failed(self)
    }
}

#[derive(Default)]
enum Cam {
    /// Dropping it switches the camera off.
    #[default]
    Off,
    Live(Box<dyn Viewfinder>, Option<egui::TextureHandle>),
    Failed,
}

/// What was picked for the test; the calls keep the system's camera.
#[derive(Default)]
struct Choice {
    /// Desktop: `(source, name)` of the camera.
    device: Option<(String, String)>,
    /// Phone: the rear one.
    back: bool,
}

#[derive(Default)]
pub struct State {
    mic: Mic,
    cam: Cam,
    choice: Choice,
    /// Read when the camera starts.
    cameras: Vec<(String, String)>,
    /// What «Audio» chose, copied in by the page.
    audio: AudioSettings,
    /// The server test of the shown account, copied in by the window.
    pub server: Option<ServerTest>,
    /// A call runs, or a voice note has the microphone: nothing starts.
    pub busy: bool,
    /// «Test» of the server was pressed: the window takes it.
    pub asked: bool,
}

/// What the microphone row shows.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Meter {
    Idle,
    Recording(f32),
    Playing,
    Failed(&'static str),
}

impl State {
    /// The page is left: microphone and speaker are given back.
    pub fn close(&mut self) {
        self.mic = Mic::Idle;
        self.cam = Cam::Off;
        self.server = None;
    }

    fn press(&mut self, ctx: &egui::Context) {
        self.mic = match std::mem::take(&mut self.mic) {
            Mic::Idle | Mic::Failed(_) => record(ctx, self.audio.microphone.as_deref()),
            Mic::Recording(recorder) => play(recorder, &self.audio),
            Mic::Playing(_) => Mic::Idle,
        };
    }

    /// From `logic`, which also runs with the window out of sight (`ui` then does not): the
    /// microphone is given back when its time is up, or with the page. The camera also goes off when
    /// nobody can see it (`seen`) or a call starts.
    pub fn tick(&mut self, ctx: &egui::Context, open: bool, seen: bool) {
        if !open || !seen || self.busy {
            self.cam = Cam::Off;
        }
        if open {
            self.meter(ctx);
        } else {
            self.mic = Mic::Idle;
        }
    }

    fn open_camera(&mut self, ctx: &egui::Context) {
        // Off first: a phone runs one camera at a time.
        self.cam = Cam::Off;
        self.cameras = matrix_desktop::call::cameras();
        // A made-up camera for tests (`videotestsrc is-live=true`), as in a call.
        let source = match &self.choice.device {
            Some((source, _)) => source.clone(),
            None => matrix_desktop::hooks::var("GNOBBI_CAMERA_SRC").unwrap_or_else(|_| "v4l2src".into()),
        };
        let ctx = ctx.clone();
        self.cam = match Preview::start(&source, self.choice.back, move || ctx.request_repaint()) {
            Ok(preview) => Cam::Live(Box::new(preview), None),
            Err(error) => {
                tracing::warn!(%error, "camera test not started");
                Cam::Failed
            }
        };
    }

    /// The newest picture, or the camera giving up.
    fn look(&mut self, ctx: &egui::Context) {
        let Cam::Live(finder, texture) = &mut self.cam else { return };
        if finder.failed() {
            self.cam = Cam::Failed;
            return;
        }
        match finder.news() {
            Some(Some(p)) => {
                let image = egui::ColorImage::from_rgba_unmultiplied([p.width, p.height], &p.rgba);
                match texture {
                    Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
                    None => *texture = Some(ctx.load_texture("call-test-camera", image, egui::TextureOptions::LINEAR)),
                }
            }
            Some(None) => *texture = None,
            None => {}
        }
        // The word of a failure may come after the last wake.
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }

    /// Moves the recording and the playback on; returns what to draw.
    fn meter(&mut self, ctx: &egui::Context) -> Meter {
        if matches!(&self.mic, Mic::Recording(r) if r.elapsed_secs() >= SECONDS) {
            self.press(ctx);
        }
        if let Mic::Playing(out) = &mut self.mic
            && !out.sync()
        {
            self.mic = Mic::Idle;
        }
        if matches!(self.mic, Mic::Recording(_) | Mic::Playing(_)) {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }
        match &self.mic {
            Mic::Idle => Meter::Idle,
            Mic::Recording(r) => Meter::Recording(scaled(r.level(), self.audio.input_volume)),
            Mic::Playing(_) => Meter::Playing,
            Mic::Failed(line) => Meter::Failed(line),
        }
    }
}

fn record(ctx: &egui::Context, microphone: Option<&str>) -> Mic {
    // shortcut: on a phone the first tap only raises the permission prompt, a second one records.
    #[cfg(target_os = "android")]
    if !crate::pick::mic_allowed() {
        return Mic::Idle;
    }
    let ctx = ctx.clone();
    match Recorder::start_on(microphone, 10 << 20, move || ctx.request_repaint()) {
        Ok(recorder) => Mic::Recording(Box::new(recorder)),
        Err(matrix_desktop::voice_recorder::PERMISSION_PENDING) => Mic::Idle,
        Err(line) => Mic::Failed(line),
    }
}

fn play(recorder: Box<dyn Capture>, audio: &AudioSettings) -> Mic {
    let (samples, rate) = recorder.finish();
    if samples.is_empty() {
        return Mic::Failed(i18n::t("No audio recorded"));
    }
    // As in a call: what would be sent, at the volume it would be played.
    let samples = samples.into_iter().map(|s| scaled(scaled(f32::from(s) / f32::from(i16::MAX), audio.input_volume), audio.output_volume)).collect();
    // shortcut: played at the microphone's own rate; resample if an output ever refuses it.
    match AudioOutput::start_on(audio.speaker.as_deref(), Player::new(samples, rate)) {
        Ok(out) => Mic::Playing(out),
        Err(line) => Mic::Failed(line),
    }
}

/// The one line of the server test.
fn outcome(test: ServerTest) -> &'static str {
    let ServerTest::Done(result) = test else { return i18n::t("Testing…") };
    let Err(failure) = result else { return i18n::t("Test tone sent and received through LiveKit") };
    match failure {
        TestFailure::Unreachable => i18n::t("The homeserver did not answer"),
        TestFailure::Sticky => i18n::t("The homeserver has no sticky events (MSC4354)"),
        TestFailure::Delayed => i18n::t("The homeserver has no delayed events (MSC4140)"),
        TestFailure::Transport => i18n::t("The homeserver offers no LiveKit transport"),
        TestFailure::NoRoom => i18n::t("No chat to test with"),
        TestFailure::Token => i18n::t("No LiveKit token received"),
        TestFailure::Sfu => i18n::t("LiveKit not reached"),
        TestFailure::Silence => i18n::t("LiveKit connected, but no sound came back"),
    }
}

/// A label and, at the other end, its button.
fn row(ui: &mut egui::Ui, label: &str, button: &str, enabled: bool) -> bool {
    let mut pressed = false;
    ui.horizontal(|ui| {
        ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
            let resp = ui.add_enabled(enabled, egui::Button::new(button).min_size(egui::vec2(0., crate::metrics::button())));
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, format!("{label}: {button}")));
            pressed = resp.clicked();
            crate::settings::wrapped_label(ui, label);
        });
    });
    pressed
}

/// The third row: «Test», then the choice of camera and what it sees.
fn camera_rows(ui: &mut egui::Ui, state: &mut State, t: &DesignTokens) {
    state.look(ui.ctx());
    let live = matches!(state.cam, Cam::Live(..));
    let button = if live { i18n::t("Stop") } else { i18n::t("Test") };
    if row(ui, i18n::t("Camera"), button, live || !state.busy) {
        if live {
            state.cam = Cam::Off;
        } else {
            state.open_camera(ui.ctx());
        }
        ui.ctx().request_repaint();
    }
    match state.cam {
        Cam::Off => return,
        Cam::Failed => {
            ui.add(egui::Label::new(RichText::new(i18n::t("Camera not available")).color(rgb(t.error))).wrap());
        }
        Cam::Live(..) => {}
    }
    // Also under the error: another camera may work.
    let mut changed = false;
    if crate::mobile::touch() {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().interact_size.y = crate::metrics::button();
            for (back, label) in [(false, i18n::t("Front camera")), (true, i18n::t("Rear camera"))] {
                changed |= ui.selectable_value(&mut state.choice.back, back, label).changed();
            }
        });
    } else if !state.cameras.is_empty() {
        let shown = state.choice.device.as_ref().map_or_else(|| i18n::t("Default"), |(_, name)| name);
        let list = egui::ComboBox::from_id_salt("call-test-camera")
            .selected_text(shown)
            .width(ui.available_width())
            .truncate()
            .show_ui(ui, |ui| {
                crate::dir::scope(ui, |ui| {
                    changed |= ui.selectable_value(&mut state.choice.device, None, i18n::t("Default")).changed();
                    for camera in &state.cameras {
                        changed |= ui.selectable_value(&mut state.choice.device, Some(camera.clone()), &camera.1).changed();
                    }
                });
            });
        crate::metrics::clickable(list.response).widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, i18n::t("Camera")));
    }
    if changed {
        state.open_camera(ui.ctx());
        ui.ctx().request_repaint();
    }
    if let Cam::Live(_, Some(texture)) = &state.cam {
        let size = texture.size_vec2();
        let scale = (ui.available_width() / size.x).min(320. / size.y);
        let (at, resp) = ui.allocate_exact_size(size * scale, egui::Sense::hover());
        // Mirrored like one's own picture in a call; the rear camera of a phone is not.
        let (left, right) = if crate::mobile::touch() && state.choice.back { (0., 1.) } else { (1., 0.) };
        ui.painter().image(texture.id(), at, egui::Rect::from_min_max(egui::pos2(left, 0.), egui::pos2(right, 1.)), egui::Color32::WHITE);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, i18n::t("Camera")));
    }
}

/// Returns which button was pressed: (microphone, server).
fn draw(ui: &mut egui::Ui, mic: Meter, server: Option<ServerTest>, busy: bool, t: &DesignTokens) -> (bool, bool) {
    let active = matches!(mic, Meter::Recording(_) | Meter::Playing);
    let button = if active { i18n::t("Stop") } else { i18n::t("Test") };
    let mic_pressed = row(ui, i18n::t("Microphone"), button, active || !busy);
    match mic {
        Meter::Recording(level) => {
            let (bar, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.), egui::Sense::hover());
            ui.painter().rect_filled(bar, 3., rgb(t.input));
            let filled = egui::Rect::from_min_size(bar.min, egui::vec2(bar.width() * level.clamp(0., 1.), bar.height()));
            ui.painter().rect_filled(crate::dir::flip(bar, filled), 3., rgb(t.accent));
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ProgressIndicator, true, format!("{}: {:.0} %", i18n::t("Microphone"), level * 100.)));
        }
        Meter::Failed(line) => {
            ui.add(egui::Label::new(RichText::new(line).color(rgb(t.error))).wrap());
        }
        Meter::Idle | Meter::Playing => {}
    }
    let running = server == Some(ServerTest::Running);
    let server_pressed = row(ui, i18n::t("Call server"), i18n::t("Test"), !busy && !running);
    if let Some(test) = server {
        let ink = match test {
            ServerTest::Done(Err(_)) => t.error,
            ServerTest::Done(Ok(())) => t.text,
            ServerTest::Running => t.secondary,
        };
        ui.add(egui::Label::new(RichText::new(outcome(test)).color(rgb(ink))).wrap());
    }
    (mic_pressed, server_pressed)
}

pub fn page(ctx: &egui::Context, rail: &mut crate::rail::State, audio: &AudioSettings, t: &DesignTokens) {
    // Left by «‹», by the swipe or by another drawer: nothing keeps recording, playing or filming behind.
    if !rail.call_test_open {
        rail.call_test.mic = Mic::Idle;
        rail.call_test.cam = Cam::Off;
    }
    let mut back = false;
    let state = &mut rail.call_test;
    state.audio.clone_from(audio);
    let closed = crate::rail::drawer_back(ctx, rail.panel, "call-test-drawer", i18n::t("Call test"), rail.call_test_open, t, Some(&mut back), |ui, rect| {
        crate::settings::page_body(ui, rect, |ui| rows(ui, state, t));
    });
    if back {
        rail.set_settings(true);
    } else if closed {
        rail.call_test_open = false;
    }
}

fn rows(ui: &mut egui::Ui, state: &mut State, t: &DesignTokens) {
    let mic = state.meter(ui.ctx());
    let (mic_pressed, server_pressed) = draw(ui, mic, state.server, state.busy, t);
    if mic_pressed {
        state.press(ui.ctx());
        ui.ctx().request_repaint();
    }
    state.asked |= server_pressed;
    camera_rows(ui, state, t);
}

/// Debug builds, `GNOBBI_EGUI_VIEW=calltest[-level|-testing|-ok|-failed|-silent|-camera]`: the rows in a column as wide as the
/// settings drawer (or the phone), for screenshots without an account or a microphone. `-camera` presses the camera's
/// «Test» (with `GNOBBI_CAMERA_SRC` for a made-up or a missing one).
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(state) = view.strip_prefix("calltest") else { return };
    let (mic, server) = match state {
        "" | "-camera" => (Meter::Idle, None),
        "-level" => (Meter::Recording(0.6), None),
        "-testing" => (Meter::Playing, Some(ServerTest::Running)),
        "-ok" => (Meter::Idle, Some(ServerTest::Done(Ok(())))),
        "-failed" => (Meter::Idle, Some(ServerTest::Done(Err(TestFailure::Sticky)))),
        "-silent" => (Meter::Failed(i18n::t("Microphone not available")), Some(ServerTest::Done(Err(TestFailure::Silence)))),
        _ => return,
    };
    let (all, safe) = (ctx.viewport_rect(), ctx.content_rect());
    egui::Area::new(egui::Id::new("call-test-demo")).order(egui::Order::Foreground).fixed_pos(all.min).show(ctx, |ui| {
        egui::Painter::new(ctx.clone(), ui.layer_id(), all).rect_filled(all, 0., rgb(t.surface));
        ui.allocate_rect(all, egui::Sense::hover());
        // The settings drawer is 380 pt wide.
        let width = safe.width().min(380.);
        let column = egui::Rect::from_min_size(safe.min, egui::vec2(width, safe.height()));
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(column.shrink2(egui::vec2(20., 0.))));
        ui.spacing_mut().item_spacing.y = 6.;
        ui.add_space(8.);
        draw(&mut ui, mic, server, false, t);
        thread_local!(static CAMERA: std::cell::RefCell<Option<State>> = const { std::cell::RefCell::new(None) });
        CAMERA.with_borrow_mut(|camera| {
            let camera = camera.get_or_insert_with(|| {
                let mut camera = State::default();
                if state == "-camera" {
                    camera.open_camera(ui.ctx());
                }
                camera
            });
            camera_rows(&mut ui, camera, t);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, Rect, pos2, vec2};
    use std::{cell::Cell, rc::Rc};

    /// Draws the rows at `width`, then clicks `at`; the painted texts, what was pressed and the buttons.
    fn frame(mic: Meter, server: Option<ServerTest>, busy: bool, width: f32, at: Option<egui::Pos2>) -> (Vec<String>, (bool, bool), Vec<Rect>) {
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        ctx.enable_accesskit();
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let mut steps = vec![vec![]; 3];
        if let Some(at) = at {
            steps.extend([vec![Event::PointerMoved(at)], vec![button(at, true)], vec![button(at, false)], vec![]]);
        }
        let (mut texts, mut pressed, mut buttons) = (vec![], (false, false), vec![]);
        for events in steps {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 600.))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let (m, s) = draw(ui, mic, server, busy, &matrix_desktop::DARK);
                pressed = (pressed.0 | m, pressed.1 | s);
            });
            out.textures_delta.clear();
            texts = out.shapes.iter().filter_map(|c| if let egui::Shape::Text(t) = &c.shape { Some(t.galley.text().to_owned()) } else { None }).collect();
            if let Some(update) = out.platform_output.accesskit_update {
                buttons = update.nodes.iter().filter(|(_, n)| n.role() == egui::accesskit::Role::Button)
                    .filter_map(|(_, n)| n.bounds())
                    .map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)))
                    .collect();
                buttons.sort_by(|a, b| a.top().total_cmp(&b.top()));
            }
        }
        (texts, pressed, buttons)
    }

    /// A microphone that records nothing and tells when it is given back.
    struct Fake(u64, std::rc::Rc<std::cell::Cell<bool>>);
    impl Capture for Fake {
        fn elapsed_secs(&self) -> u64 { self.0 }
        fn level(&self) -> f32 { 0. }
        fn finish(self: Box<Self>) -> (Vec<i16>, u32) { (vec![], 48_000) }
    }
    impl Drop for Fake {
        fn drop(&mut self) { self.1.set(true) }
    }

    /// A camera that films nothing, gives up when told and says when it is switched off.
    struct Lens(Rc<Cell<bool>>, Rc<Cell<bool>>);
    impl Viewfinder for Lens {
        fn news(&mut self) -> Option<Option<Picture>> { Some(Some(Picture { width: 4, height: 3, rgba: vec![255; 48] })) }
        fn failed(&mut self) -> bool { self.1.get() }
    }
    impl Drop for Lens {
        fn drop(&mut self) { self.0.set(true) }
    }

    /// A live camera and whether it was switched off.
    fn filming() -> (Cam, Rc<Cell<bool>>, Rc<Cell<bool>>) {
        let (off, broken) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
        (Cam::Live(Box::new(Lens(off.clone(), broken.clone())), None), off, broken)
    }

    /// The texts and the buttons of the camera rows at `width`; `press` clicks the button of that label.
    fn camera_frame(state: &mut State, width: f32, press: Option<&str>) -> (Vec<String>, Vec<(String, Rect)>) {
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        ctx.enable_accesskit();
        let (mut texts, mut buttons) = (vec![], Vec::<(String, Rect)>::new());
        let mut steps = vec![vec![]; 3];
        for step in 0..7 {
            if step == 3 && let Some(label) = press {
                let at = buttons.iter().find(|(name, _)| name.contains(label)).unwrap_or_else(|| panic!("{label}: {buttons:?}")).1.center();
                let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
                steps.extend([vec![Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![]]);
            }
            let Some(events) = steps.get(step).cloned() else { break };
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 600.))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| camera_rows(ui, state, &matrix_desktop::DARK));
            out.textures_delta.clear();
            texts = out.shapes.iter().filter_map(|c| if let egui::Shape::Text(t) = &c.shape { Some(t.galley.text().to_owned()) } else { None }).collect();
            if let Some(update) = out.platform_output.accesskit_update {
                buttons = update.nodes.iter()
                    .filter_map(|(_, n)| Some((n.label()?.to_owned(), n.bounds()?)))
                    .map(|(label, b)| (label, Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32))))
                    .collect();
            }
        }
        (texts, buttons)
    }

    #[test]
    fn stop_switches_the_camera_off_and_a_failure_says_one_line() {
        let (cam, off, _) = filming();
        let mut state = State { cam, ..Default::default() };
        let (texts, buttons) = camera_frame(&mut state, 436., None);
        assert!(texts.iter().any(|s| s == "Stop") && !off.get(), "{texts:?}");
        assert!(buttons.iter().any(|(name, _)| name == "Camera"), "the picture is there: {buttons:?}");
        camera_frame(&mut state, 436., Some("Camera: Stop"));
        assert!(off.get() && matches!(state.cam, Cam::Off));

        let (cam, off, broken) = filming();
        state.cam = cam;
        broken.set(true);
        let (texts, _) = camera_frame(&mut state, 291., None);
        assert!(off.get() && matches!(state.cam, Cam::Failed));
        assert_eq!(texts.iter().filter(|s| *s == "Camera not available").count(), 1, "{texts:?}");
    }

    #[test]
    fn a_phone_chooses_front_or_rear() {
        crate::mobile::FORCE_TOUCH.set(true);
        let mut state = State { cam: filming().0, ..Default::default() };
        let (texts, _) = camera_frame(&mut state, 436., None);
        crate::mobile::FORCE_TOUCH.set(false);
        assert!(texts.iter().any(|s| s == "Front camera") && texts.iter().any(|s| s == "Rear camera"), "{texts:?}");
    }

    #[test]
    fn a_desktop_lists_the_cameras() {
        let mut state = State { cam: filming().0, cameras: vec![("id".into(), "Webcam".into())], ..Default::default() };
        let (texts, _) = camera_frame(&mut state, 436., None);
        assert!(texts.iter().any(|s| s == "Default"), "{texts:?}");
        state.choice.device = Some(state.cameras[0].clone());
        let (texts, _) = camera_frame(&mut state, 436., None);
        assert!(texts.iter().any(|s| s == "Webcam"), "{texts:?}");
    }

    #[test]
    fn a_call_a_hidden_window_or_leaving_switch_the_camera_off() {
        let ctx = crate::icons::test_context();
        for (open, seen, busy, stays) in [(true, true, false, true), (false, true, false, false), (true, false, false, false), (true, true, true, false)] {
            let (cam, off, _) = filming();
            let mut state = State { cam, busy, ..Default::default() };
            state.tick(&ctx, open, seen);
            assert_eq!(off.get(), !stays, "{open} {seen} {busy}");
        }
        let (cam, off, _) = filming();
        State { cam, ..Default::default() }.close();
        assert!(off.get());
    }

    /// Minimized or hidden, the window runs `logic` only: never `ui`.
    #[test]
    fn a_window_out_of_sight_still_gives_the_microphone_back() {
        use eframe::App as _;
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let ctx = crate::icons::test_context();
        let mut frame = eframe::Frame::_new_kittest();
        let mut app = crate::App::new(None, std::env::temp_dir().join("gnobbi-mic-release"), None, None, false);
        for (elapsed, open, released) in [(0, true, false), (SECONDS, true, true), (0, false, true)] {
            let gone = std::rc::Rc::new(std::cell::Cell::new(false));
            app.rail.call_test_open = open;
            app.rail.call_test.mic = Mic::Recording(Box::new(Fake(elapsed, gone.clone())));
            let mut out = ctx.run_ui(Default::default(), |ui| app.logic(ui.ctx(), &mut frame));
            out.textures_delta.clear();
            assert_eq!(gone.get(), released, "{elapsed} s, page open: {open}");
        }
    }

    #[test]
    fn the_volumes_scale_the_level_and_stop_at_full_scale() {
        assert_eq!(scaled(0.5, 100), 0.5);
        assert_eq!(scaled(0.5, 50), 0.25);
        assert_eq!(scaled(0.8, 200), 1.);
        assert_eq!(scaled(-0.8, 200), -1.);
    }

    #[test]
    fn every_outcome_is_one_line_and_claims_only_what_it_saw() {
        use TestFailure::*;
        let done = |r| ServerTest::Done(r);
        let mut seen = std::collections::HashSet::new();
        for test in [ServerTest::Running, done(Ok(())), done(Err(Unreachable)), done(Err(Sticky)), done(Err(Delayed)), done(Err(Transport)), done(Err(NoRoom)), done(Err(Token)), done(Err(Sfu)), done(Err(Silence))] {
            let line = outcome(test);
            assert!(seen.insert(line), "{test:?} says what another one says: {line}");
            for width in [291., 436.] {
                let (texts, ..) = frame(Meter::Idle, Some(test), false, width, None);
                assert!(texts.iter().any(|s| s == line), "{width} {test:?}: {texts:?}");
            }
        }
        assert!(outcome(done(Ok(()))).contains("tone"), "a success is about a tone, not about the microphone");
        assert!(outcome(done(Err(Sticky))).contains("MSC4354") && outcome(done(Err(Delayed))).contains("MSC4140"));
    }

    #[test]
    fn each_button_answers_for_its_row_and_waits_when_it_must() {
        let (_, _, buttons) = frame(Meter::Idle, None, false, 436., None);
        assert_eq!(buttons.len(), 2, "{buttons:?}");
        let press = |mic, server, busy, i: usize| frame(mic, server, busy, 436., Some(buttons[i].center())).1;
        assert_eq!(press(Meter::Idle, None, false, 0), (true, false));
        assert_eq!(press(Meter::Idle, None, false, 1), (false, true));
        assert_eq!(press(Meter::Idle, None, true, 0), (false, false), "a call or a voice note has the microphone");
        assert_eq!(press(Meter::Idle, None, true, 1), (false, false));
        assert_eq!(press(Meter::Playing, None, true, 0), (true, false), "one can always stop");
        assert_eq!(press(Meter::Idle, Some(ServerTest::Running), false, 1), (false, false), "one test at a time");
    }

    #[test]
    fn leaving_the_page_gives_the_microphone_back() {
        let ctx = crate::icons::test_context();
        let panel = Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(crate::rail::WIDTH, 600.)));
        let (cam, off, _) = filming();
        let mut rail = crate::rail::State { call_test: State { mic: Mic::Failed("x"), cam, ..Default::default() }, call_test_open: true, panel, ..Default::default() };
        let mut frame = |rail: &mut crate::rail::State| {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(436., 600.))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| page(ui.ctx(), rail, &Default::default(), &matrix_desktop::DARK));
            out.textures_delta.clear();
        };
        frame(&mut rail);
        assert!(matches!(rail.call_test.mic, Mic::Failed(_)), "kept while the page is shown");
        assert!(!off.get(), "the camera too");
        rail.set_settings(true); // «‹»
        frame(&mut rail);
        assert!(matches!(rail.call_test.mic, Mic::Idle));
        assert!(off.get(), "leaving the page switches the camera off");
    }

    #[test]
    fn closing_the_drawer_forgets_the_result() {
        let mut state = State { server: Some(ServerTest::Done(Ok(()))), mic: Mic::Failed("x"), ..Default::default() };
        state.close();
        assert!(state.server.is_none() && matches!(state.mic, Mic::Idle));
    }
}
