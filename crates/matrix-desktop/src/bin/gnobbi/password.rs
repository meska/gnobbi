//! «Change password» page, opened from Account → Active account: current, new and confirm password, one button, one status line.
//! Only the look: the caller owns the state and sends the change.
use crate::list::rgb;
use eframe::egui::{self, RichText, Vec2};
use matrix_desktop::{DesignTokens, i18n};

/// What the user is typing; wiped when dropped.
#[derive(Default)]
pub struct Fields {
    pub current: String,
    pub new: String,
    pub confirm: String,
}

impl Fields {
    pub fn wipe(&mut self) {
        for s in [&mut self.current, &mut self.new, &mut self.confirm] {
            zeroize::Zeroize::zeroize(s);
        }
    }
}

impl Fields {
    /// What egui keeps of the fields: the undo history holds every typed text in the clear, and the eyes go back to «hidden».
    pub fn forget(ctx: &egui::Context) {
        ctx.data_mut(|d| {
            for i in 0..3 {
                d.remove::<egui::text_edit::TextEditState>(field_id(i));
                d.remove_temp::<bool>(field_id(i).with("eye"));
            }
        });
    }

    pub fn typed(&self) -> bool {
        [&self.current, &self.new, &self.confirm].iter().any(|s| !s.is_empty())
    }
}

impl Drop for Fields {
    fn drop(&mut self) {
        self.wipe();
    }
}

/// Where the change stands; `Failed` carries the one line to show.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State<'a> {
    Idle,
    Busy,
    Failed(&'a str),
    Done,
}

/// What the user did on the page in this frame.
#[derive(Default)]
pub struct Out {
    pub closed: bool,
    pub back: bool,
    /// The button or Enter on the last field, with the three fields filled and nothing in flight.
    pub submit: bool,
}

/// The page as a drawer beside the rail (`panel`), with «‹» back to the account page.
pub fn show(ctx: &egui::Context, panel: Option<egui::Rect>, shown: bool, f: &mut Fields, state: State, t: &DesignTokens) -> Out {
    let (mut back, mut submit) = (false, false);
    // With a real keyboard the first field has the focus when the page opens; on touch the keyboard waits for a tap.
    let opened = egui::Id::new("password-opened");
    let focus = shown && !crate::mobile::touch() && !ctx.data(|d| d.get_temp::<bool>(opened)).unwrap_or(false);
    ctx.data_mut(|d| d.insert_temp(opened, shown));
    let closed = crate::rail::drawer_back(ctx, panel, "password-drawer", i18n::t("Change password"), shown, t, Some(&mut back), |ui, rect| {
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                egui::Frame::NONE.inner_margin(egui::Margin { left: 20, right: 20, top: 0, bottom: 20 }).show(ui, |ui| submit = body(ui, f, state, focus, t).0);
            });
        });
    });
    Out { closed, back, submit }
}

/// By position, not by label: the label changes with the language.
fn field_id(i: usize) -> egui::Id {
    egui::Id::new(("password-field", i))
}

/// The content alone, in the width it gets: (submit asked, the button).
pub fn body(ui: &mut egui::Ui, f: &mut Fields, state: State, focus: bool, t: &DesignTokens) -> (bool, egui::Response) {
    use crate::icons::{self, Icon};
    let m = crate::metrics::get();
    let (width, height) = (ui.available_width(), crate::metrics::button());
    let radius = egui::CornerRadius::same(m.radius.max(12.) as u8);
    let busy = state == State::Busy;
    // Fields as on the sign-in form: fill from the theme, no outline, accent ring while focused.
    let v = ui.visuals_mut();
    v.extreme_bg_color = rgb(t.input);
    v.selection.stroke = egui::Stroke::new(2., rgb(t.accent));
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.bg_stroke = egui::Stroke::NONE;
        w.corner_radius = radius;
    }
    // iOS Passwords AutoFill offers the saved password on the first field (see the sign-in form).
    if let Some((_, Some(pass))) = ui.data_mut(|d| d.remove_temp::<(Option<String>, Option<String>)>(egui::Id::new("winit_autofill_credentials"))) {
        f.current = pass;
        crate::cursor_to_end(ui.ctx(), field_id(0), &f.current);
    }
    let ready = !busy && !(f.current.is_empty() || f.new.is_empty() || f.confirm.is_empty());
    let labels = [i18n::t("Current password"), i18n::t("New password"), i18n::t("Confirm new password")];
    let (mut enter, mut focused, mut gained, mut eyes) = (false, None, false, Vec::new());
    ui.add_space(m.gap);
    for (i, text) in [&mut f.current, &mut f.new, &mut f.confirm].into_iter().enumerate() {
        let label = labels[i];
        let title = ui.label(RichText::new(label).size(m.secondary).color(rgb(t.secondary)));
        ui.add_space(m.gap / 2.);
        let eye = field_id(i).with("eye");
        let shown = ui.data(|d| d.get_temp::<bool>(eye)).unwrap_or(false);
        let (near, far) = (14, height as i8);
        let margin = if crate::dir::rtl() { egui::Margin { left: far, right: near, top: 0, bottom: 0 } } else { egui::Margin { left: near, right: far, top: 0, bottom: 0 } };
        // No «new password» purpose in the vendored egui: only the first field is offered to the system's saved passwords.
        let purpose = if i == 0 { egui::IMEPurpose::LoginPassword } else { egui::IMEPurpose::Password };
        let r = ui.add_enabled_ui(!busy, |ui| ui.add_sized([width, height], crate::metrics::line(text).id(field_id(i)).password(!shown).ime_purpose(purpose).margin(margin))).inner.labelled_by(title.id);
        eyes.push((crate::dir::flip(r.rect, egui::Rect::from_center_size(egui::pos2(r.rect.right() - height / 2., r.rect.center().y), Vec2::splat(height))), eye, shown));
        if focus && i == 0 {
            r.request_focus();
        }
        gained |= r.gained_focus();
        if r.has_focus() {
            focused = Some(r.rect);
        }
        // Enter: on to the following field, on the last one confirm.
        // Consumed: the next field must not see the same Enter and give its focus up.
        if r.lost_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
            if i < 2 {
                ui.memory_mut(|mem| mem.request_focus(field_id(i + 1)));
            } else {
                enter = true;
            }
        }
        ui.add_space(m.gap * 1.5);
    }
    // The one status line: the error, or the outcome. Icon and words, never the colour alone.
    let line = match state {
        State::Failed(error) => Some((Icon::WarningCircle, error, t.error)),
        State::Done => Some((Icon::CheckCircle, i18n::t("Password changed"), t.text)),
        _ => None,
    };
    if let Some((icon, text, ink)) = line {
        ui.scope(|ui| {
            ui.visuals_mut().override_text_color = Some(rgb(ink));
            ui.add(egui::Label::new(icons::with_label(icon, text)).wrap());
        });
        ui.add_space(m.gap * 1.5);
    }
    // Nothing to send yet: a quiet button that still reads (egui's own fade made the label vanish).
    let (fill, ink) = if ready { (rgb(t.accent), t.on_accent) } else { (rgb(t.input), t.secondary) };
    let button = egui::Button::new(RichText::new(i18n::t("Change password")).strong().color(rgb(ink))).fill(fill).corner_radius(radius);
    let r = crate::metrics::legible(ui, ready, |ui| ui.add_sized([width, height + 4.], button));
    if r.has_focus() {
        // The focused fill is the accent the button already has: a ring apart from it.
        ui.painter().rect_stroke(r.rect.expand(3.), radius + egui::CornerRadius::same(3), egui::Stroke::new(2., rgb(t.accent)), egui::StrokeKind::Outside);
    }
    if busy {
        let rect = crate::dir::flip(r.rect, egui::Rect::from_center_size(egui::pos2(r.rect.left() + height / 2. + 4., r.rect.center().y), Vec2::splat(m.icon)));
        egui::Spinner::new().color(rgb(t.secondary)).paint_at(ui, rect);
    }
    // The eyes come after the button, so Tab walks field, field, field, button.
    for (rect, id, shown) in eyes {
        let (icon, name) = if shown { (Icon::EyeSlash, i18n::t("Hide password")) } else { (Icon::Eye, i18n::t("Show password")) };
        if icons::button_at(ui, rect, id.with("button"), icon, false, m.icon, name, None, true, 1.).clicked() {
            ui.data_mut(|d| d.insert_temp(id, !shown));
        }
    }
    // When a field takes the focus or the keyboard opens or closes, bring the button into view with the field, if both fit above the
    // keyboard. Also whenever the field is out of sight: a TextEdit pushed out of the scroll area stops asking for the IME (see the sign-in form).
    let (kb_id, kb) = (egui::Id::new("password-keyboard"), crate::mobile::keyboard());
    let moved = ui.data(|d| d.get_temp::<f32>(kb_id)) != Some(kb);
    ui.data_mut(|d| d.insert_temp(kb_id, kb));
    if let Some(field) = focused && (moved || gained || !ui.is_rect_visible(field)) {
        // With some air around; by hand, `scroll_to_rect` stopped a few points short of the button's lower edge.
        let (clip, both) = (ui.clip_rect(), field.union(r.rect).expand2(Vec2::new(0., m.gap)));
        let want = if both.height() <= clip.height() { both } else { field };
        let down = if want.bottom() > clip.bottom() { want.bottom() - clip.bottom() } else { (want.top() - clip.top()).min(0.) };
        ui.scroll_with_delta(Vec2::new(0., -down));
    }
    (ready && (r.clicked() || enter), r)
}

/// Test hook, debug builds only: GNOBBI_EGUI_VIEW=password[-filled|-busy|-error|-done] shows the page alone on the sign-in
/// screen, with no account; the fields can be typed in.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    thread_local! { static FIELDS: std::cell::RefCell<Option<Fields>> = const { std::cell::RefCell::new(None) }; }
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(kind) = view.strip_prefix("password") else { return };
    let state = match kind {
        "-busy" => State::Busy,
        "-error" => State::Failed(i18n::t("Incorrect password")),
        "-done" => State::Done,
        _ => State::Idle,
    };
    let content = ctx.content_rect();
    // No rail on the sign-in screen: an empty one at the window's start edge.
    let panel = crate::dir::flip(content, egui::Rect::from_min_size(content.min, Vec2::new(0., content.height())));
    FIELDS.with_borrow_mut(|f| {
        let f = f.get_or_insert_with(|| {
            let typed = |n: usize| if matches!(kind, "" | "-done") { String::new() } else { "x".repeat(n) };
            Fields { current: typed(9), new: typed(14), confirm: typed(14) }
        });
        show(ctx, Some(panel), true, f, state, t);
    });
}

#[cfg(test)]
mod tests {
    use super::{Fields, State, field_id};
    use eframe::egui::{self, Event, Modifiers, PointerButton};

    /// Every text the frame painted, with where.
    fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, egui::Pos2)> {
        fn walk(s: &egui::Shape, out: &mut Vec<(String, egui::Pos2)>) {
            match s {
                egui::Shape::Text(t) => out.push((t.galley.text().to_owned(), t.pos)),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        shapes.iter().for_each(|c| walk(&c.shape, &mut out));
        out
    }

    /// Lays the page out in a `width` wide window and clicks the button: (the three fields, the button, submit asked, texts painted).
    /// No assertion reads a translated text: the language is process-wide here and another test switches it.
    fn run(width: f32, touch: bool, filled: bool, state: State) -> ([egui::Rect; 3], egui::Rect, bool, Vec<String>) {
        crate::mobile::FORCE_TOUCH.set(touch);
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let text = || if filled { "segreta".to_owned() } else { String::new() };
        let mut f = Fields { current: text(), new: text(), confirm: text() };
        let (mut button, mut submit, mut seen) = (egui::Rect::NOTHING, false, vec![]);
        for step in 0..4 {
            let pos = button.center();
            let events = match step {
                2 => vec![Event::PointerMoved(pos), Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }],
                3 => vec![Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }],
                _ => vec![],
            };
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let (asked, r) = super::body(ui, &mut f, state, false, &matrix_desktop::LIGHT);
                submit |= asked;
                button = r.rect;
            });
            out.textures_delta.clear();
            seen = texts(&out.shapes).into_iter().map(|(t, _)| t).collect();
        }
        let fields = [0, 1, 2].map(|i| ctx.read_response(super::field_id(i)).unwrap().rect);
        crate::mobile::FORCE_TOUCH.set(false);
        (fields, button, submit, seen)
    }

    /// One frame of the page (or none, when closed) with `events`.
    fn frame(ctx: &egui::Context, f: &mut Fields, t: &mut f64, events: Vec<Event>, draw: bool) {
        *t += 0.1;
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 800.))), time: Some(*t), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            if draw {
                super::body(ui, f, State::Idle, false, &matrix_desktop::LIGHT);
            }
        });
        out.textures_delta.clear();
    }

    fn enter() -> Vec<Event> {
        [true, false].map(|pressed| Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE }).into()
    }

    #[test]
    fn enter_goes_on_field_by_field() {
        crate::mobile::FORCE_TOUCH.set(true);
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let (mut f, mut t) = (Fields::default(), 0.);
        frame(&ctx, &mut f, &mut t, vec![], true);
        ctx.memory_mut(|m| m.request_focus(super::field_id(0)));
        frame(&ctx, &mut f, &mut t, vec![], true);
        for (i, text) in ["abc", "def", "ghi"].into_iter().enumerate() {
            assert_eq!(ctx.memory(|m| m.focused()), Some(super::field_id(i)), "field {i}");
            frame(&ctx, &mut f, &mut t, vec![Event::Text(text.into())], true);
            frame(&ctx, &mut f, &mut t, enter(), true);
            frame(&ctx, &mut f, &mut t, vec![], true);
        }
        assert_eq!((f.current.as_str(), f.new.as_str(), f.confirm.as_str()), ("abc", "def", "ghi"));
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn typing_after_autofill_goes_to_the_end() {
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let (mut f, mut t) = (Fields::default(), 0.);
        frame(&ctx, &mut f, &mut t, vec![], true);
        ctx.memory_mut(|m| m.request_focus(super::field_id(0)));
        frame(&ctx, &mut f, &mut t, vec![], true);
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("winit_autofill_credentials"), (None::<String>, Some("segreta".to_owned()))));
        frame(&ctx, &mut f, &mut t, vec![], true);
        frame(&ctx, &mut f, &mut t, vec![Event::Text("z".into())], true);
        assert_eq!(f.current, "segretaz");
    }

    /// Typed text must not come back with Ctrl+Z after the fields are wiped, and an open eye must not survive the page.
    #[test]
    fn wiped_fields_keep_no_undo_history_and_the_eyes_close() {
        crate::mobile::FORCE_TOUCH.set(false);
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let (mut f, mut t) = (Fields::default(), 0.);
        frame(&ctx, &mut f, &mut t, vec![], true);
        ctx.memory_mut(|m| m.request_focus(super::field_id(0)));
        frame(&ctx, &mut f, &mut t, vec![], true);
        frame(&ctx, &mut f, &mut t, vec![Event::Text("segreta-zz".into())], true);
        assert_eq!(f.current, "segreta-zz");
        let eye = super::field_id(0).with("eye");
        ctx.data_mut(|d| d.insert_temp(eye, true));
        for _ in 0..30 {
            frame(&ctx, &mut f, &mut t, vec![], true);
        }
        f.wipe();
        Fields::forget(&ctx);
        frame(&ctx, &mut f, &mut t, vec![], false);
        frame(&ctx, &mut f, &mut t, vec![], true);
        assert_eq!(ctx.data(|d| d.get_temp::<bool>(eye)), None, "the eye is closed again");
        ctx.memory_mut(|m| m.request_focus(super::field_id(0)));
        frame(&ctx, &mut f, &mut t, vec![], true);
        let z = |pressed| Event::Key { key: egui::Key::Z, physical_key: None, pressed, repeat: false, modifiers: Modifiers { ctrl: true, command: true, ..Modifiers::NONE } };
        for _ in 0..3 {
            frame(&ctx, &mut f, &mut t, vec![z(true)], true);
            frame(&ctx, &mut f, &mut t, vec![z(false)], true);
            assert_eq!(f.current, "", "undo brought the password back");
        }
    }

    #[test]
    fn phone_targets_are_44pt_and_the_button_asks_only_when_filled_and_idle() {
        let (fields, button, submit, _) = run(436., true, true, State::Idle);
        assert!(submit);
        for r in fields.iter().chain([&button]) {
            assert!(r.height() >= 44. && r.left() >= 0. && r.right() <= 436., "{r:?}");
        }
        assert!(fields[0].bottom() < fields[1].top() && fields[1].bottom() < fields[2].top() && fields[2].bottom() < button.top());
        assert!(!run(436., true, false, State::Idle).2, "empty fields");
        assert!(!run(1280., false, true, State::Busy).2, "in flight");
    }

    /// The keyboard leaves a short strip: the field that takes the focus comes into it together with the button.
    #[test]
    fn a_focused_field_brings_the_button_into_view() {
        crate::mobile::FORCE_TOUCH.set(true);
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let mut f = Fields::default();
        let last = super::field_id(2);
        let (mut button, mut view) = (egui::Rect::NOTHING, egui::Rect::NOTHING);
        for frame in 0..40 {
            if frame == 3 {
                assert!(button.bottom() > view.bottom(), "the button must start out of the strip: {button:?} in {view:?}");
                ctx.memory_mut(|m| m.request_focus(last));
            }
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 400.))), time: Some(frame as f64 * 0.1), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                view = egui::ScrollArea::vertical().max_height(180.).show(ui, |ui| {
                    // The page's own margins.
                    egui::Frame::NONE.inner_margin(egui::Margin { left: 20, right: 20, top: 0, bottom: 20 }).show(ui, |ui| button = super::body(ui, &mut f, State::Idle, false, &matrix_desktop::LIGHT).1.rect);
                }).inner_rect;
            });
            out.textures_delta.clear();
        }
        let field = ctx.read_response(last).unwrap().rect;
        assert!(view.contains_rect(field) && view.contains_rect(button), "field {field:?} and button {button:?} in {view:?}");
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn the_status_line_is_the_error_or_the_outcome() {
        let idle = run(436., true, true, State::Idle).3;
        assert!(idle.iter().all(|t| !t.contains("zz-wrong")), "{idle:?}");
        let failed = run(436., true, true, State::Failed("zz-wrong")).3;
        assert!(failed.len() == idle.len() + 1 && failed.iter().any(|t| t.contains("zz-wrong")), "one more line, the error: {failed:?}");
        let (empty, done) = (run(1280., false, false, State::Idle).3, run(1280., false, false, State::Done).3);
        assert_eq!(done.len(), empty.len() + 1, "one more line, the outcome: {done:?}");
    }

    /// All three fields are secrets for the keyboard, with «show password» on or off.
    #[test]
    fn change_password_fields_stay_secret_when_shown() {
        use egui::IMEPurpose::{LoginPassword, Password};
        crate::mobile::FORCE_TOUCH.set(true); // no field focused on open: Tab starts from the first
        for shown in [false, true] {
            let ctx = crate::exact_fields_tests::context();
            for i in 0..3 { ctx.data_mut(|d| d.insert_temp(field_id(i).with("eye"), shown)); }
            let mut f = Fields::default();
            let panel = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(72., 900.)));
            let found = crate::exact_fields_tests::purposes(&ctx, |ui| { super::show(ui.ctx(), panel, true, &mut f, State::Idle, &matrix_desktop::DARK); });
            assert_eq!(found, [LoginPassword, Password, Password], "shown {shown}");
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    /// Opened from «Privacy and security» (the shell does this with `out.back`): «‹» returns there.
    /// Desktop width: the phone's slide runs on the wall clock (see about.rs).
    #[test]
    fn back_returns_to_privacy_and_security() {
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let mut rail = crate::rail::State { panel: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(72., 1300.))), ..Default::default() };
        rail.set_category(crate::rail::Category::Privacy);
        rail.set_password(true);
        let mut f = Fields::default();
        for i in 0..12 {
            let click = (i == 6).then(|| egui::pos2(72. + 30., 28.));
            let button = |pressed| click.map(|pos| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
            let mut events: Vec<Event> = click.map(Event::PointerMoved).into_iter().collect();
            events.extend(button(true));
            events.extend(button(false));
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 1300.))), time: Some(i as f64 * 0.5), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let o = super::show(ui.ctx(), rail.panel, rail.password, &mut f, State::Idle, &matrix_desktop::DARK);
                if o.back { rail.set_category(crate::rail::Category::Privacy); } else if o.closed { rail.password = false; }
            });
            out.textures_delta.clear();
        }
        assert!(rail.category == Some(crate::rail::Category::Privacy) && !rail.password && !rail.settings, "back did not return to «Privacy and security»");
    }
}
