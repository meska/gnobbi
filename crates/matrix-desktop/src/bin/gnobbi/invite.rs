//! The screen of a pending invitation, in place of the timeline: only the look.
//! The caller owns the data and sends the answer that `show` returns.
use crate::avatar::{Avatar, Avatars};
use crate::list::{clean_single_line, rgb};
use eframe::egui::{self, Align, Color32, Layout, Rect, RichText, Sense, Stroke, Vec2, vec2};
use matrix_desktop::{DesignTokens, InviteState, SidebarRoom, i18n};

const PICTURE: f32 = 96.;
/// The widest column, its distance from the panel's sides, and the narrowest button.
const WIDTH: f32 = 360.;
const MARGIN: f32 = 24.;
const BUTTON: f32 = 160.;
const GAP: f32 = 12.;
/// Space under the picture, under the room's name and above the buttons.
const UNDER_PICTURE: f32 = 20.;
const UNDER_NAME: f32 = 4.;
const ABOVE_BUTTONS: f32 = 28.;

/// What the screen shows.
pub struct Invite<'a> {
    pub room: &'a str,
    /// Display name or Matrix ID of who invited; empty leaves the line out.
    pub sender: &'a str,
    pub picture: Avatar,
    pub initials: String,
    pub color: u32,
    pub busy: bool,
    pub failed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Accept,
    Decline,
}

impl<'a> Invite<'a> {
    /// The sender's picture and name; the room's picture when the SDK knows nothing of the sender but the id.
    pub fn of(room: &'a SidebarRoom, avatars: &Avatars, state: InviteState) -> Self {
        let by = room.info.inviter.as_ref();
        let name = by.and_then(|i| i.name.as_deref()).filter(|n| !n.trim().is_empty());
        let id = by.map_or("", |i| i.user_id.as_str());
        let (mxc, initials, color) = match by.filter(|i| i.avatar.is_some() || name.is_some()) {
            Some(i) => (i.avatar.as_deref(), matrix_desktop::initials(name.unwrap_or(id)), matrix_desktop::AVATAR_FALLBACK),
            None => (room.info.avatar.as_deref(), room.initials.clone(), room.color),
        };
        Invite {
            room: &room.name,
            // A direct chat is named after its sender: the second line then tells who that is.
            sender: name.filter(|n| *n != room.name).unwrap_or(id),
            picture: crate::avatar::lookup(avatars, mxc),
            initials,
            color,
            busy: state == InviteState::Busy,
            failed: state == InviteState::Failed,
        }
    }
}

/// Where the two buttons went: «Accept» first.
pub struct Drawn {
    pub answer: Option<Answer>,
    pub buttons: [Rect; 2],
}

pub fn show(ui: &mut egui::Ui, inv: &Invite, t: &DesignTokens) -> Option<Answer> {
    draw(ui, inv, t).answer
}

/// The column in the middle of what is left of `ui`: picture, room, sender, the two buttons, then the state of the answer.
pub fn draw(ui: &mut egui::Ui, inv: &Invite, t: &DesignTokens) -> Drawn {
    let m = crate::metrics::get();
    let panel = ui.available_rect_before_wrap();
    let width = (panel.width() - 2. * MARGIN).clamp(0., WIDTH);
    let high = crate::metrics::button();
    let labels = [i18n::t("Accept"), i18n::t("Decline")];
    let (title, small) = (egui::FontId::proportional(m.title + 2.), egui::FontId::proportional(m.body));
    let widest = labels.iter().map(|l| ui.painter().layout_no_wrap((*l).to_owned(), small.clone(), rgb(t.text)).size().x).fold(0., f32::max);
    let each = BUTTON.max(widest + 2. * m.pad_x);
    // Side by side when both fit; one above the other at full width otherwise (large text, narrow phone).
    let stacked = 2. * each + GAP > width;
    let (row, size) = if stacked { (vec2(width, 2. * high + GAP), vec2(width, high)) } else { (vec2(2. * each + GAP, high), vec2(each, high)) };
    let rows = |f: &egui::FontId| ui.ctx().fonts_mut(|fonts| fonts.row_height(f));
    let sender = clean_single_line(inv.sender);
    let text = rows(&title) + if sender.is_empty() { 0. } else { UNDER_NAME + rows(&small) };
    // The state line under the buttons is not counted: it comes and goes without moving them.
    let total = PICTURE + UNDER_PICTURE + text + ABOVE_BUTTONS + row.y;
    // A little above the middle, where the eye puts the centre. shortcut: no scroll, a panel lower than the column (~270 pt) cuts its end; add one if such a window shows up.
    let top = panel.top() + ((panel.height() - total) * 0.44).max(MARGIN / 2.);
    let column = Rect::from_min_max(egui::pos2(panel.center().x - width / 2., top), egui::pos2(panel.center().x + width / 2., panel.bottom().max(top)));
    let mut drawn = Drawn { answer: None, buttons: [Rect::NOTHING; 2] };
    ui.scope_builder(egui::UiBuilder::new().max_rect(column).layout(Layout::top_down(Align::Center)), |ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        let (picture, _) = ui.allocate_exact_size(Vec2::splat(PICTURE), Sense::hover());
        crate::avatar::paint(ui, picture.center(), PICTURE, rgb(inv.color), &inv.picture, &inv.initials, 36., rgb(t.avatar_text));
        ui.add_space(UNDER_PICTURE);
        ui.add(egui::Label::new(RichText::new(clean_single_line(inv.room)).font(title).strong().color(rgb(t.text))).truncate().selectable(false));
        if !sender.is_empty() {
            ui.add_space(UNDER_NAME);
            ui.add(egui::Label::new(RichText::new(sender).font(small.clone()).color(rgb(t.secondary))).truncate().selectable(false));
        }
        ui.add_space(ABOVE_BUTTONS);
        let (row, _) = ui.allocate_exact_size(row, Sense::hover());
        let second = if stacked { vec2(0., high + GAP) } else { vec2(each + GAP, 0.) };
        drawn.buttons = [row.min, row.min + second].map(|at| crate::dir::flip(row, Rect::from_min_size(at, size)));
        let (accent, error) = (rgb(t.accent), rgb(t.error));
        if button(ui, drawn.buttons[0], labels[0], accent, rgb(t.on_accent), accent, !inv.busy, t) {
            drawn.answer = Some(Answer::Accept);
        }
        // Outlined, like the red words of the other «Decline» / «Delete» buttons: the filled one is the answer wanted most of the time.
        if button(ui, drawn.buttons[1], labels[1], Color32::TRANSPARENT, error, error, !inv.busy, t) {
            drawn.answer = Some(Answer::Decline);
        }
        ui.add_space(GAP);
        if inv.busy {
            ui.spinner();
        } else if inv.failed {
            ui.add(egui::Label::new(RichText::new(i18n::t("Operation failed, try again")).font(small).color(error)).selectable(false));
        }
    });
    drawn
}

/// A button of the screen's own colours in `rect`; under the pointer its fill takes a little of the ink.
pub fn button(ui: &mut egui::Ui, rect: Rect, label: &str, fill: Color32, ink: Color32, line: Color32, on: bool, t: &DesignTokens) -> bool {
    let m = crate::metrics::get();
    let (fill, ink, line) = if !on { (rgb(t.input), rgb(t.secondary), rgb(t.border)) } else if ui.rect_contains_pointer(rect) { (fill.lerp_to_gamma(ink, 0.14), ink, line) } else { (fill, ink, line) };
    let look = egui::Button::new(RichText::new(label).size(m.body).strong().color(ink)).fill(fill).stroke(Stroke::new(1.5, line)).corner_radius(m.radius + 2.).truncate();
    let resp = crate::metrics::legible(ui, on, |ui| ui.put(rect, look));
    if resp.has_focus() {
        // The explicit stroke replaces the theme's focus mark: the ring says where the keyboard is.
        ui.painter().rect_stroke(rect.expand(3.), m.radius + 5., Stroke::new(2., rgb(t.text)), egui::StrokeKind::Inside);
    }
    resp.clicked()
}

/// `GNOBBI_EGUI_VIEW=invite[-room|-busy|-failed|-long]`: the screen alone, with a made-up invitation.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    thread_local!(static PICTURE: std::cell::RefCell<Option<egui::TextureHandle>> = const { std::cell::RefCell::new(None) });
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(state) = view.strip_prefix("invite") else { return };
    let face = PICTURE.with_borrow_mut(|p| {
        p.get_or_insert_with(|| {
            let img = matrix_desktop::gnome::render_gnome("invite-demo", false, 192).expect("demo gnome");
            ctx.load_texture("invite-demo", egui::ColorImage::from_rgba_unmultiplied([192, 192], img.as_raw()), egui::TextureOptions::LINEAR)
        })
        .clone()
    });
    let (room, sender) = if state == "-long" {
        ("Condominio di via Garibaldi 12, scala B: avvisi, assemblee e turni delle pulizie", "@amministratore.condominio.garibaldi:server-con-un-nome-lungo.example.org")
    } else {
        ("Gita a Venezia", "Anna Bianchi")
    };
    let inv = Invite {
        room,
        sender,
        picture: if matches!(state, "-room" | "-long") { Avatar::Missing } else { Avatar::Ready(face) },
        initials: matrix_desktop::initials(room),
        color: matrix_desktop::AVATAR_FALLBACK,
        busy: state == "-busy",
        failed: state == "-failed",
    };
    let (all, safe) = (ctx.viewport_rect(), ctx.content_rect());
    egui::Area::new(egui::Id::unique("invite-demo")).order(egui::Order::Middle).fixed_pos(all.min).show(ctx, |ui| {
        egui::Painter::new(ctx.clone(), ui.layer_id(), all).rect_filled(all, 0., crate::chat_background(t));
        ui.allocate_rect(all, Sense::hover());
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(safe));
        crate::dir::scope(&mut ui, |ui| show(ui, &inv, t));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invite(busy: bool) -> Invite<'static> {
        Invite { room: "Gita", sender: "Anna", picture: Avatar::Missing, initials: "Gi".to_owned(), color: 0, busy, failed: false }
    }

    /// A few frames at `width`, then a click at `at(buttons)`.
    fn run(width: f32, inv: &Invite, at: impl Fn(&[Rect; 2]) -> egui::Pos2) -> (Drawn, Rect) {
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 800.));
        let mut last = Drawn { answer: None, buttons: [Rect::NOTHING; 2] };
        let mut answer = None;
        for frame in 0..6 {
            let p = at(&last.buttons);
            let events = match frame {
                3 => vec![egui::Event::PointerMoved(p)],
                4 => vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }],
                5 => vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }],
                _ => vec![],
            };
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                egui::CentralPanel::default().show(ui, |ui| last = draw(ui, inv, &matrix_desktop::DARK));
            });
            out.textures_delta.clear();
            answer = answer.or(last.answer);
        }
        last.answer = answer;
        (last, screen)
    }

    #[test]
    fn the_buttons_are_centred_equal_and_answer_once_each() {
        for (touch, width, stacked) in [(false, 1280., false), (true, 436., false), (true, 290., true)] {
            crate::mobile::FORCE_TOUCH.set(touch);
            let (d, screen) = run(width, &invite(false), |b| b[0].center());
            let [a, b] = d.buttons;
            assert_eq!(d.answer, Some(Answer::Accept), "{width}");
            assert_eq!((a.size(), a.height()), (b.size(), crate::metrics::button()), "{width}");
            assert!((a.union(b).center().x - screen.center().x).abs() <= 1., "{width}: {a:?} {b:?}");
            assert_eq!(a.left() == b.left(), stacked, "{width}");
            assert!(screen.contains_rect(a.union(b)), "{width}");
            assert_eq!(run(width, &invite(false), |b| b[1].center()).0.answer, Some(Answer::Decline), "{width}");
            assert_eq!(run(width, &invite(true), |b| b[0].center()).0.answer, None, "busy takes no answer");
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn the_sender_gives_picture_and_name_and_the_room_fills_in() {
        use matrix_engine::Inviter;
        let room = |inviter| SidebarRoom {
            scope: matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!r:x") },
            name: "Gita".to_owned(),
            initials: "Gi".to_owned(),
            preview: String::new(),
            time: "",
            color: 7,
            unread: 0,
            info: matrix_engine::RoomInfo { invited: true, avatar: Some("mxc://x/room".to_owned()), inviter, ..Default::default() },
        };
        let avatars = Avatars::new();
        let id = || "@anna:x".to_owned();
        // The SDK has only the id: the room's picture, the id as the name.
        let r = room(Some(Inviter { user_id: id(), ..Default::default() }));
        let i = Invite::of(&r, &avatars, InviteState::Busy);
        assert_eq!((i.sender, i.initials.as_str(), i.color, i.busy, i.failed), ("@anna:x", "Gi", 7, true, false));
        assert!(matches!(i.picture, Avatar::Loading), "the room's picture is asked for");
        // A name and no picture: her initials.
        let r = room(Some(Inviter { user_id: id(), name: Some("Anna".to_owned()), avatar: None }));
        let i = Invite::of(&r, &avatars, InviteState::Failed);
        assert_eq!((i.sender, i.initials.as_str(), i.failed), ("Anna", "AN", true));
        assert!(matches!(i.picture, Avatar::Missing));
        // A direct chat carries her name already: the line shows the id.
        let r = room(Some(Inviter { user_id: id(), name: Some("Gita".to_owned()), avatar: Some("mxc://x/anna".to_owned()) }));
        assert_eq!(Invite::of(&r, &avatars, InviteState::Idle).sender, "@anna:x");
        // No invite event in the store: no line at all.
        assert_eq!(Invite::of(&room(None), &avatars, InviteState::Idle).sender, "");
    }

    /// Every text the screen paints in one frame, in the shapes the context hands to the renderer.
    fn texts(inv: &Invite) -> Vec<String> {
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(436., 800.));
        let mut out = vec![];
        for _ in 0..3 {
            let mut full = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                egui::CentralPanel::default().show(ui, |ui| draw(ui, inv, &matrix_desktop::DARK));
            });
            full.textures_delta.clear();
            out = full.shapes.iter().filter_map(|s| if let egui::epaint::Shape::Text(t) = &s.shape { Some(t.galley.text().to_owned()) } else { None }).collect();
        }
        out
    }

    #[test]
    fn the_screen_shows_picture_room_sender_two_buttons_and_one_error_line() {
        let has = |t: &[String], x: &str| t.iter().any(|s| s == x);
        let ok = texts(&invite(false));
        for want in ["Gi", "Gita", "Anna", i18n::t("Accept"), i18n::t("Decline")] {
            assert!(has(&ok, want), "{want} in {ok:?}");
        }
        let error = i18n::t("Operation failed, try again");
        assert!(!has(&ok, error));
        assert!(has(&texts(&Invite { failed: true, ..invite(false) }), error));
        assert!(!has(&texts(&invite(true)), error), "busy shows the spinner, not the error");
    }

    #[test]
    fn without_an_inviter_the_room_gives_the_picture_and_there_is_no_sender_line() {
        let room = SidebarRoom {
            scope: matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!r:x") },
            name: "Gita".to_owned(),
            initials: "Gi".to_owned(),
            preview: String::new(),
            time: "",
            color: 7,
            unread: 0,
            info: matrix_engine::RoomInfo { invited: true, avatar: Some("mxc://x/room".to_owned()), ..Default::default() },
        };
        let i = Invite::of(&room, &Avatars::new(), InviteState::Idle);
        assert!(matches!(i.picture, Avatar::Loading) && (i.initials.as_str(), i.color, i.sender) == ("Gi", 7, ""));
    }
}
