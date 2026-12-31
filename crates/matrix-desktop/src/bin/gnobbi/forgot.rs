//! Sign-in → «Forgot password?»: the look of `matrix_engine::password_reset::PasswordReset` (the machine owns the steps).
//! The network runs on a short-lived thread per command; the page keeps its state in egui's temp data, so the
//! sign-in form only asks `link` (is the link offered) and `page` (draw the steps instead of the fields).
use crate::list::rgb;
use eframe::egui::{self, RichText};
use matrix_desktop::{DesignTokens, i18n};
use matrix_engine::password_reset::{PasswordReset, ResetCommand, ResetError, ResetEvent, SdkReset, Step, run};
use std::sync::{Arc, Mutex, mpsc};
use zeroize::Zeroize;

const PAGE: &str = "forgot-page";
const PROBE: &str = "forgot-probe";
const DONE: &str = "forgot-done";

/// The line for a failed step, one line, no explanation.
pub fn error_line(error: ResetError) -> &'static str {
    use ResetError::*;
    match error {
        InvalidEmail => i18n::t("Enter a valid email address"),
        EmptyPassword => i18n::t("Enter a new password"),
        Mismatch => i18n::t("Passwords do not match"),
        NotFound => i18n::t("No account uses this email address"),
        Denied => i18n::t("The server does not accept this email address"),
        Unsupported => i18n::t("This server cannot reset passwords by email"),
        NotConfigured => i18n::t("The server cannot send email"),
        NotConfirmed => i18n::t("The link has not been opened yet"),
        WeakPassword => i18n::t("Password not accepted by the server"),
        RateLimited => i18n::t("Too many attempts: try again in a moment."),
        NoConnection => i18n::t("No connection"),
        Failed => i18n::t("Failed"),
    }
}

/// What the page holds; the passwords are wiped when it goes.
struct Page {
    machine: PasswordReset,
    server: String,
    trust: Option<Vec<u8>>,
    email: String,
    new: String,
    again: String,
    inbox: (mpsc::Sender<ResetEvent>, mpsc::Receiver<ResetEvent>),
}

impl Drop for Page {
    fn drop(&mut self) {
        self.new.zeroize();
        self.again.zeroize();
    }
}

impl Page {
    fn spawn(&mut self, ctx: &egui::Context, command: Option<ResetCommand>) {
        let Some(command) = command else { return };
        let (server, trust, tx, ctx) = (self.server.clone(), self.trust.clone(), self.inbox.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            let event = tokio::runtime::Builder::new_current_thread().enable_all().build().map_or(ResetEvent::Failed(ResetError::Failed), |rt| {
                rt.block_on(async {
                    match SdkReset::connect(&server, trust.as_deref()).await {
                        Ok(api) => run(&api, command).await,
                        Err(e) => ResetEvent::Failed(e),
                    }
                })
            });
            let _ = tx.send(event);
            ctx.request_repaint();
        });
    }
}

type Shared = Arc<Mutex<Page>>;

fn page_of(ctx: &egui::Context) -> Option<Shared> {
    ctx.data(|d| d.get_temp::<Shared>(egui::Id::new(PAGE)))
}

pub fn is_open(ctx: &egui::Context) -> bool {
    page_of(ctx).is_some()
}

/// The line the sign-in form shows after a finished reset (until the next sign-in attempt).
pub fn done_line(ctx: &egui::Context) -> Option<&'static str> {
    ctx.data(|d| d.get_temp::<bool>(egui::Id::new(DONE))).unwrap_or(false).then(|| i18n::t("Password changed: all devices were signed out. Sign in again."))
}

pub fn clear_done(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<bool>(egui::Id::new(DONE)));
}

/// Server probe, one per typed server: (server asked about, answer once known).
#[derive(Clone, Default)]
struct Probe {
    asked: String,
    stable_since: Option<std::time::Instant>,
    answer: Arc<Mutex<Option<(String, bool)>>>,
    started: String,
}

/// Whether to offer «Forgot password?»: the server (stable for a moment) answered that it has password accounts.
fn offered(ctx: &egui::Context, server: &str, trust: Option<&[u8]>) -> bool {
    let id = egui::Id::new(PROBE);
    let mut p = ctx.data(|d| d.get_temp::<Probe>(id)).unwrap_or_default();
    let server = server.trim().to_owned();
    if p.asked != server {
        p.asked = server.clone();
        p.stable_since = Some(std::time::Instant::now());
    }
    let wait = std::time::Duration::from_millis(800);
    let settled = p.stable_since.is_some_and(|s| s.elapsed() >= wait);
    if !server.is_empty() && !settled {
        ctx.request_repaint_after(wait);
    }
    if !server.is_empty() && settled && p.started != server {
        p.started = server.clone();
        let (answer, ctx2, trust) = (p.answer.clone(), ctx.clone(), trust.map(<[u8]>::to_vec));
        std::thread::spawn(move || {
            let ok = tokio::runtime::Builder::new_current_thread().enable_all().build().is_ok_and(|rt| {
                rt.block_on(async { match SdkReset::connect(&server, trust.as_deref()).await { Ok(api) => api.can_reset_password().await, Err(_) => false } })
            });
            *answer.lock().unwrap() = Some((server, ok));
            ctx2.request_repaint();
        });
    }
    let shown = matches!(&*p.answer.lock().unwrap(), Some((s, true)) if *s == p.asked);
    ctx.data_mut(|d| d.insert_temp(id, p));
    shown
}

/// «Forgot password?» under the password field, only when the server offers the flow. True when opened.
pub fn link(ui: &mut egui::Ui, server: &str, trust: Option<&[u8]>, t: &DesignTokens) -> bool {
    if !offered(ui.ctx(), server, trust) {
        return false;
    }
    let m = crate::metrics::get();
    let r = ui.add(egui::Label::new(RichText::new(i18n::t("Forgot password?")).size(m.secondary).color(rgb(t.accent))).sense(egui::Sense::click()));
    ui.add_space(m.gap * 1.5);
    if r.clicked() {
        clear_done(ui.ctx());
        let page = Page { machine: PasswordReset::new(), server: server.trim().to_owned(), trust: trust.map(<[u8]>::to_vec), email: String::new(), new: String::new(), again: String::new(), inbox: mpsc::channel() };
        ui.data_mut(|d| d.insert_temp::<Shared>(egui::Id::new(PAGE), Arc::new(Mutex::new(page))));
        return true;
    }
    false
}

/// The steps, in the place of the sign-in fields. Closing (or finishing) drops the page, wiping the passwords.
pub fn page(ui: &mut egui::Ui, t: &DesignTokens) {
    let Some(shared) = page_of(ui.ctx()) else { return };
    let mut guard = shared.lock().unwrap();
    let p = &mut *guard;
    while let Ok(event) = p.inbox.1.try_recv() {
        p.machine.apply(event);
    }
    if p.machine.step() == Step::Done {
        drop(guard);
        close(ui.ctx());
        ui.data_mut(|d| d.insert_temp(egui::Id::new(DONE), true));
        return;
    }
    let m = crate::metrics::get();
    let (width, height) = (ui.available_width(), crate::metrics::button());
    let radius = egui::CornerRadius::same(m.radius.max(12.) as u8);
    let v = ui.visuals_mut();
    v.extreme_bg_color = rgb(t.input);
    v.selection.stroke = egui::Stroke::new(2., rgb(t.accent));
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.bg_stroke = egui::Stroke::NONE;
        w.corner_radius = radius;
    }
    let (step, busy) = (p.machine.step(), p.machine.busy());
    let mut field = |ui: &mut egui::Ui, text: &mut String, label: &str, secret: bool| -> bool {
        ui.label(RichText::new(label).size(m.secondary).color(rgb(t.secondary)));
        ui.add_space(m.gap / 2.);
        let r = ui.add_enabled_ui(!busy, |ui| ui.add_sized([width, height], crate::metrics::line(text).id(egui::Id::new(("forgot-field", label))).password(secret).raw_input(!secret).margin(egui::Margin::symmetric(14, 0)))).inner;
        if !secret {
            crate::autofill::email_field(&r); // the page's only field in clear is the address
        }
        ui.add_space(m.gap * 1.5);
        // Consumed: the next field must not see the same Enter and give its focus up.
        r.lost_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
    };
    let (mut go, mut leave) = (false, false);
    match step {
        Step::Email => go = field(ui, &mut p.email, i18n::t("Email address"), false),
        Step::Passwords => {
            if field(ui, &mut p.new, i18n::t("New password"), true) {
                ui.memory_mut(|m| m.request_focus(egui::Id::new(("forgot-field", i18n::t("Confirm new password")))));
            }
            go = field(ui, &mut p.again, i18n::t("Confirm new password"), true);
        }
        Step::Link | Step::Done => {}
    }
    if let Some(error) = p.machine.error() {
        ui.label(RichText::new(error_line(error)).color(rgb(t.error)));
        ui.add_space(m.gap * 1.5);
    }
    let label = match (step, busy) {
        (Step::Email, false) => i18n::t("Send link"),
        (Step::Email | Step::Passwords, true) => i18n::t("Sending…"),
        (Step::Link, _) => i18n::t("I opened the link"),
        (Step::Passwords, false) => i18n::t("Reset password"),
        (Step::Done, _) => "",
    };
    let button = egui::Button::new(RichText::new(label).strong().color(rgb(t.on_accent))).fill(if busy { rgb(t.accent).gamma_multiply(0.6) } else { rgb(t.accent) }).corner_radius(radius);
    let clicked = ui.add_enabled_ui(!busy, |ui| ui.add_sized([width, height + 4.], button)).inner.clicked() || (go && !busy);
    let ctx = ui.ctx().clone();
    if clicked {
        match step {
            Step::Email => { let c = p.machine.submit_email(&p.email); p.spawn(&ctx, c); }
            Step::Link => p.machine.link_opened(),
            Step::Passwords => { let c = p.machine.submit_passwords(&p.new, &p.again); p.spawn(&ctx, c); }
            Step::Done => {}
        }
    }
    ui.add_space(m.gap);
    // «Back»: one step back from the link or the passwords, out of the page from the first step.
    if ui.add_enabled(!busy, egui::Button::new(RichText::new(i18n::t("Back")).color(rgb(t.secondary))).frame(false)).clicked() {
        if step == Step::Email { leave = true; } else { p.machine.back(); }
    }
    drop(guard);
    if leave { close(&ctx); }
}

fn close(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<Shared>(egui::Id::new(PAGE)));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The email address is typed exactly (no autocorrect or capitals); the two new passwords are secrets.
    #[test]
    fn keyboard_purposes_of_the_reset_steps() {
        use egui::IMEPurpose::{Password, Terminal};
        for (passwords, expected) in [(false, vec![Terminal]), (true, vec![Password, Password])] {
            let ctx = crate::exact_fields_tests::context();
            let mut machine = PasswordReset::new();
            if passwords {
                machine.submit_email("a@example.org");
                machine.apply(ResetEvent::TokenSent("sid".into()));
                machine.link_opened();
            }
            let page_state = Page { machine, server: String::new(), trust: None, email: String::new(), new: String::new(), again: String::new(), inbox: mpsc::channel() };
            ctx.data_mut(|d| d.insert_temp::<Shared>(egui::Id::new(PAGE), Arc::new(Mutex::new(page_state))));
            assert_eq!(crate::exact_fields_tests::purposes(&ctx, |ui| page(ui, &matrix_desktop::LIGHT)), expected);
        }
    }

    #[test]
    fn the_reset_address_gets_the_email_keyboard_on_android() {
        let ctx = crate::exact_fields_tests::context();
        let page_state = Page { machine: PasswordReset::new(), server: String::new(), trust: None, email: String::new(), new: String::new(), again: String::new(), inbox: mpsc::channel() };
        ctx.data_mut(|d| d.insert_temp::<Shared>(egui::Id::new(PAGE), Arc::new(Mutex::new(page_state))));
        assert_eq!(crate::exact_fields_tests::keyboard_told(&ctx, |ui| page(ui, &matrix_desktop::LIGHT)), Some(crate::autofill::EMAIL));
    }

    #[test]
    fn enter_on_the_new_password_goes_on_to_the_confirmation() {
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let mut machine = PasswordReset::new();
        machine.submit_email("a@example.org");
        machine.apply(ResetEvent::TokenSent("sid".into()));
        machine.link_opened();
        assert!(machine.step() == Step::Passwords);
        let page_state = Page { machine, server: String::new(), trust: None, email: String::new(), new: String::new(), again: String::new(), inbox: mpsc::channel() };
        let shared: Shared = Arc::new(Mutex::new(page_state));
        ctx.data_mut(|d| d.insert_temp(egui::Id::new(PAGE), shared.clone()));
        let frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 800.))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| page(ui, &matrix_desktop::LIGHT));
            out.textures_delta.clear();
        };
        let id = |label: &str| egui::Id::new(("forgot-field", label));
        frame(vec![]);
        ctx.memory_mut(|m| m.request_focus(id(i18n::t("New password"))));
        frame(vec![]);
        frame(vec![egui::Event::Text("abc".into())]);
        frame([true, false].map(|pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: Default::default() }).into());
        frame(vec![]);
        assert_eq!(ctx.memory(|m| m.focused()), Some(id(i18n::t("Confirm new password"))));
        frame(vec![egui::Event::Text("def".into())]);
        let page_state = shared.lock().unwrap();
        assert_eq!((page_state.new.as_str(), page_state.again.as_str()), ("abc", "def"));
    }
}
