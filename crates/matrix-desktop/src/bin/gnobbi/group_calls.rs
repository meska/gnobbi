//! Voice call of a group, only the look: the header button of a room where calling may not be allowed (`head_button`), the bar
//! of a call that runs without us (`join_bar`) and who is in the call we are in (`people`, under `calls::bar`, whose red
//! button leaves). The caller owns every state and acts on what is returned; nothing here talks to Matrix or to the media.
use crate::avatar::Avatar;
use crate::icons::Icon;
use crate::list::rgb;
use eframe::egui::{self, Rect, Sense, Stroke, pos2, vec2};
use matrix_desktop::{DesignTokens, i18n};

const PAD: f32 = 12.;
/// A picture of the «Join» bar, and how much the next one covers of it.
const SMALL: f32 = 28.;
const LAP: f32 = 8.;
/// A picture of the people list, its row and the least width of a column.
const FACE: f32 = 36.;
const ROW: f32 = 48.;
const COLUMN: f32 = 240.;
const MARK: f32 = 18.;
/// Under this width of text the «Join» bar drops pictures.
const TEXT_MIN: f32 = 120.;
/// Between the names of the «Join» bar and how many more there are.
const TAIL: f32 = 4.;

/// Someone in the call. `speaking` and `muted` are known only to who is in the call too.
pub struct Person<'a> {
    pub name: &'a str,
    pub initials: &'a str,
    pub color: u32,
    pub picture: &'a Avatar,
    pub speaking: bool,
    pub muted: bool,
}

/// The header button of a group that can call; struck through and inert where the room does not let us.
pub fn head_button(ui: &mut egui::Ui, allowed: bool, t: &DesignTokens) -> bool {
    if allowed {
        return crate::calls::head_button(ui);
    }
    let size = crate::metrics::get().icon;
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(crate::metrics::button()), Sense::hover());
    let resp = crate::icons::button_at(ui, rect, ui.scope_id().with("call-denied"), Icon::Phone, false, size, "", None, false, 1.);
    // The font has no struck phone: the line is ours, first wide in the bar's colour so that it reads as a cut.
    let (ink, half) = (ui.visuals().widgets.inactive.fg_stroke.color, vec2(-size * 0.42, size * 0.42));
    for (width, color) in [(4.5, crate::list_fill(t)), (1.5, ink)] {
        ui.painter().line_segment([rect.center() - half, rect.center() + half], Stroke::new(width, color));
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, false, i18n::t("You can't call in this room")));
    false
}

/// The bar of a call that runs in the room while we are out of it, a top panel of `ui` (call it right after the header):
/// who is in, and «Join». True when «Join» is pressed; `allowed` false leaves the button off.
pub fn join_bar(ui: &mut egui::Ui, people: &[Person], allowed: bool, t: &DesignTokens) -> bool {
    let (m, high) = (crate::metrics::get(), crate::metrics::button());
    let label = i18n::t("Join call");
    let word = ui.painter().layout_no_wrap(label.to_owned(), egui::FontId::proportional(m.body), rgb(t.text)).size().x + 2. * ui.spacing().button_padding.x + 8.;
    let faces = |n: usize| if n == 0 { 0. } else { SMALL + (n - 1) as f32 * (SMALL - LAP) + 10. };
    let text = |n: usize| ui.available_width() - 2. * PAD - faces(n) - m.gap - word;
    // Large text or a narrow phone: the words keep the room, pictures go first.
    let mut shown = people.len().min(3);
    while shown > 0 && text(shown) < TEXT_MIN {
        shown -= 1;
    }
    let room = text(shown).max(20.);
    let title = crate::list::one_line(ui, i18n::t("Call in progress"), m.body, rgb(t.text), room);
    // Two names, then how many more: the count is never the part that is cut.
    let more = people.len().saturating_sub(2);
    let tail = ui.painter().layout_no_wrap(if more > 0 { format!("+{more}") } else { String::new() }, egui::FontId::proportional(m.secondary + 1.), rgb(t.secondary));
    let names = people.iter().take(2).map(|p| p.name).collect::<Vec<_>>().join(", ");
    let under = crate::list::one_line(ui, &names, m.secondary + 1., rgb(t.secondary), (room - tail.size().x - TAIL).max(20.));
    let all = title.size().y + 2. + under.size().y;
    let mut pressed = false;
    egui::Panel::top("call-join").exact_size(high.max(all) + 12.).show_separator_line(false).frame(egui::Frame::NONE.fill(crate::list_fill(t))).show(ui, |ui| {
        let rect = ui.max_rect();
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1., rgb(t.border)));
        // Worked out for LTR; `flip`/`place` put each piece on its side.
        let slot = crate::dir::flip(rect, Rect::from_min_size(pos2(rect.right() - PAD - word, rect.center().y - high / 2.), vec2(word, high)));
        let accent = rgb(t.accent);
        pressed = crate::invite::button(ui, slot, label, accent, rgb(t.on_accent), accent, allowed, t);
        // The first on top.
        for (i, p) in people.iter().enumerate().take(shown).rev() {
            let at = crate::dir::flip_pos(rect, pos2(rect.left() + PAD + SMALL / 2. + i as f32 * (SMALL - LAP), rect.center().y));
            ui.painter().circle_filled(at, SMALL / 2. + 2., crate::list_fill(t));
            crate::avatar::paint(ui, at, SMALL, rgb(p.color), p.picture, p.initials, 11., rgb(t.avatar_text));
        }
        let left = rect.left() + PAD + faces(shown);
        let top = rect.center().y - all / 2.;
        let line = top + title.size().y + 2.;
        let wide = under.size().x;
        ui.painter().galley(crate::dir::place(rect, pos2(left, top), title.size().x), title, rgb(t.text));
        ui.painter().galley(crate::dir::place(rect, pos2(left, line), wide), under, rgb(t.secondary));
        ui.painter().galley(crate::dir::place(rect, pos2(left + wide + TAIL, line), tail.size().x), tail, rgb(t.secondary));
        let spoken = format!("{}, {}", i18n::t("Call in progress"), people.iter().map(|p| p.name).collect::<Vec<_>>().join(", "));
        ui.interact(crate::dir::flip(rect, Rect::from_min_size(pos2(left, top), vec2(room, all))), egui::Id::new("call-join-text"), Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &spoken));
    });
    pressed
}

/// Who is in the call we are in, a top panel of `ui` right under `calls::bar`: one column on a phone, more in a wide window.
/// It scrolls past two fifths of the height left, so the chat keeps the larger part. Nothing without people.
pub fn people(ui: &mut egui::Ui, people: &[Person], t: &DesignTokens) {
    if people.is_empty() {
        return;
    }
    let m = crate::metrics::get();
    let wide = ui.available_width() - 2. * PAD;
    let columns = ((wide / COLUMN) as usize).clamp(1, people.len().min(4));
    let all = people.len().div_ceil(columns) as f32 * ROW + m.gap;
    let high = all.min((ui.available_height() * 0.4).max(ROW + m.gap));
    egui::Panel::top("call-people").exact_size(high).show_separator_line(false).frame(egui::Frame::NONE.fill(crate::list_fill(t))).show(ui, |ui| {
        let rect = ui.max_rect();
        // The fade is painted in the window's colour, not the bar's.
        ui.spacing_mut().scroll.fade.strength = 0.;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let (grid, _) = ui.allocate_exact_size(vec2(ui.available_width(), all), Sense::hover());
            let each = wide / columns as f32;
            for (i, p) in people.iter().enumerate() {
                let cell = Rect::from_min_size(pos2(grid.left() + PAD + (i % columns) as f32 * each, grid.top() + m.gap / 2. + (i / columns) as f32 * ROW), vec2(each, ROW));
                if ui.is_rect_visible(cell) {
                    person(ui, grid, cell, i, p, t);
                }
            }
        });
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1., rgb(t.border)));
    });
}

/// One of the list in `cell` (LTR maths inside `grid`): picture, name on one line, and at the end who speaks or has the microphone off.
fn person(ui: &mut egui::Ui, grid: Rect, cell: Rect, index: usize, p: &Person, t: &DesignTokens) {
    let m = crate::metrics::get();
    let face = crate::dir::flip_pos(grid, pos2(cell.left() + FACE / 2., cell.center().y));
    if p.speaking {
        ui.painter().circle_stroke(face, FACE / 2. + 3., Stroke::new(2., rgb(t.accent)));
    }
    crate::avatar::paint(ui, face, FACE, rgb(p.color), p.picture, p.initials, 13., rgb(t.avatar_text));
    // Never by the ring's colour alone: who speaks has the speaker, who is muted the struck microphone.
    let mark = if p.speaking { Some((Icon::SpeakerHigh, true, t.accent, i18n::t("Speaking"))) } else if p.muted { Some((Icon::MicrophoneSlash, false, t.secondary, i18n::t("Microphone off"))) } else { None };
    let (left, end) = (cell.left() + FACE + 10., cell.right() - PAD);
    let room = (end - left - if mark.is_some() { MARK + m.gap } else { 0. }).max(20.);
    let name = crate::list::one_line(ui, p.name, m.body, rgb(t.text), room);
    ui.painter().galley(crate::dir::place(grid, pos2(left, cell.center().y - name.size().y / 2.), name.size().x), name, rgb(t.text));
    let spoken = match mark {
        Some((icon, fill, ink, state)) => {
            crate::icons::paint(ui.painter(), crate::dir::flip_pos(grid, pos2(end - MARK / 2., cell.center().y)), icon, fill, MARK, rgb(ink));
            format!("{}, {state}", p.name)
        }
        None => p.name.to_owned(),
    };
    ui.interact(crate::dir::flip(grid, cell), egui::Id::new(("call-person", index)), Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &spoken));
}

/// Debug builds, `GNOBBI_EGUI_VIEW=group-call[-denied|-join|-join-one|-join-many|-join-long|-connecting|-failed|-in|-alone|-many|-long]`:
/// a made-up group with the header button, the «Join» bar and the people of a call in every state, for screenshots without an account.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    use crate::calls::{Bar, CallError, Phase};
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(state) = view.strip_prefix("group-call") else { return };
    const NAMES: [&str; 14] = ["Anna Bianchi", "Luca Rossi", "Maria Verdi", "Giovanni Neri", "Paola Gallo", "Franco Costa", "Elena Fontana", "Marco Conti", "Sara Ricci", "Pietro Marino", "Giulia Greco", "Aldo Bruno", "Rita Galli", "Enzo Leone"];
    const LONG: [&str; 4] = ["Maria Antonietta Degli Esposti Venturini (parrocchia di San Giovanni)", "Giovanni Battista Della Rovere Montefeltro", "Associazione Volontari Protezione Civile Valle del Reno", "Pier Francesco Maria Castiglioni"];
    const COLORS: [u32; 5] = [0x4a7fb5, 0xb5654a, 0x5a9a6a, 0x8a6ab5, 0xb59a4a];
    // How many are in, and whether we are one of them.
    let (count, inside, long) = match state {
        "" | "-failed" => (0, false, false),
        "-denied" | "-join" => (3, false, false),
        "-join-one" => (1, false, false),
        "-join-many" => (12, false, false),
        "-join-long" => (4, false, true),
        "-connecting" | "-in" => (4, true, false),
        "-alone" => (1, true, false),
        "-many" => (14, true, false),
        "-long" => (4, true, true),
        _ => return,
    };
    let phase = match state {
        "-failed" => Some(Phase::Failed(CallError::Media)),
        "-connecting" => Some(Phase::Connecting),
        _ if inside => Some(Phase::Talking { secs: 312, muted: state == "-alone", unreachable: false }),
        _ => None,
    };
    let names = if long { &LONG[..] } else { &NAMES[..] };
    let initials: Vec<String> = names.iter().map(|n| matrix_desktop::initials(n)).collect();
    let talking = matches!(phase, Some(Phase::Talking { .. }));
    let people: Vec<Person> = (0..count).map(|i| Person { name: names[i], initials: &initials[i], color: COLORS[i % COLORS.len()], picture: &Avatar::Missing, speaking: talking && i == 1, muted: talking && (i == 0 && state == "-alone" || i % 3 == 2) }).collect();
    let title = "Famiglia Rossi";
    let badge = matrix_desktop::initials(title);
    let (all, safe) = (ctx.viewport_rect(), ctx.content_rect());
    egui::Area::new(egui::Id::new("group-call-demo")).order(egui::Order::Middle).fixed_pos(all.min).show(ctx, |ui| {
        egui::Painter::new(ctx.clone(), ui.layer_id(), all).rect_filled(all, 0., crate::chat_background(t));
        ui.allocate_rect(all, Sense::hover());
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(safe));
        egui::Panel::top("group-call-demo-header").exact_size(t.header).show_separator_line(false).frame(crate::bar(t)).show(&mut ui, |ui| crate::dir::scope(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.add_space(16.);
                let heading = crate::Heading { badge: Some((&badge, 0x5a9a6a)), pic: None, title, status: None, status_short: None };
                crate::head(ui, &heading, t, |ui| {
                    ui.add_space(12.);
                    crate::icons::button(ui, Icon::DotsThreeVertical, false, "");
                    crate::icons::button(ui, Icon::Info, false, "");
                    crate::icons::button(ui, Icon::MagnifyingGlass, false, "");
                    // No button while we are in a call: the bar is the call.
                    if !inside {
                        head_button(ui, state != "-denied", t);
                    }
                });
            });
        }));
        if let Some(phase) = phase {
            crate::calls::bar(&mut ui, &Bar { name: title, phase, camera: None, flip: false, group: true, share: None, speaker: None }, t);
        }
        if inside {
            self::people(&mut ui, &people, t);
        } else if count > 0 {
            join_bar(&mut ui, &people, state != "-denied", t);
        }
        egui::CentralPanel::default().frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(12, 10))).show(&mut ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.;
            for (outgoing, text) in [(false, "Ci sentiamo stasera tutti insieme?"), (true, "Va bene, alle nove"), (false, "Perfetto")] {
                ui.with_layout(egui::Layout::top_down(if outgoing { egui::Align::Max } else { egui::Align::Min }), |ui| {
                    egui::Frame::NONE.fill(rgb(if outgoing { t.outgoing } else { t.surface })).corner_radius(14).inner_margin(egui::Margin::symmetric(12, 7)).show(ui, |ui| {
                        ui.add(egui::Label::new(egui::RichText::new(text).color(rgb(t.text))).selectable(false));
                    });
                });
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton};

    const LONG: &str = "Maria Antonietta Degli Esposti Venturini";

    fn context() -> egui::Context {
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        ctx
    }

    fn frame(ctx: &egui::Context, size: egui::Vec2, events: Vec<Event>, draw: impl FnMut(&mut egui::Ui)) -> egui::FullOutput {
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)), events, ..Default::default() }, draw);
        out.textures_delta.clear();
        out
    }

    fn crowd(n: usize) -> Vec<Person<'static>> {
        (0..n).map(|i| Person { name: LONG, initials: "MA", color: 0, picture: &Avatar::Missing, speaking: i == 1, muted: i == 2 }).collect()
    }

    /// One row of the text that starts with `start`, or 0 when it is not painted.
    fn rows(out: &egui::FullOutput, start: &str) -> usize {
        out.shapes.iter().find_map(|s| if let egui::epaint::Shape::Text(t) = &s.shape { t.galley.text().starts_with(start).then(|| t.galley.rows.len()) } else { None }).unwrap_or(0)
    }

    /// Clicks the middle of the «Join» button and says whether the bar answered.
    fn joined(width: f32, allowed: bool) -> bool {
        let (ctx, people) = (context(), crowd(5));
        let mut at = egui::Pos2::ZERO;
        for _ in 0..2 {
            frame(&ctx, vec2(width, 500.), vec![], |ui| {
                join_bar(ui, &people, allowed, &matrix_desktop::DARK);
                at = crate::icons::interactive_rects(ui.ctx(), ui.layer_id()).first().map_or(at, |r| r.center());
            });
        }
        let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let mut any = false;
        for events in [vec![Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![]] {
            frame(&ctx, vec2(width, 500.), events, |ui| any |= join_bar(ui, &people, allowed, &matrix_desktop::DARK));
        }
        any
    }

    #[test]
    fn join_answers_only_where_the_room_lets_us_call() {
        for (touch, width) in [(false, 1280.), (true, 436.), (true, 291.)] {
            crate::mobile::FORCE_TOUCH.set(touch);
            assert!(joined(width, true), "{width}");
            assert!(!joined(width, false), "{width}");
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn on_the_narrowest_phone_the_join_bar_keeps_its_button_the_count_and_one_line_of_names() {
        crate::mobile::FORCE_TOUCH.set(true);
        let (ctx, people, screen) = (context(), crowd(5), vec2(291., 500.));
        for _ in 0..3 {
            let mut text = Rect::NOTHING;
            let out = frame(&ctx, screen, vec![], |ui| {
                join_bar(ui, &people, true, &matrix_desktop::DARK);
                crate::icons::assert_no_overlap(ui.ctx(), ui.layer_id(), Rect::from_min_size(egui::Pos2::ZERO, screen).shrink2(vec2(PAD - 0.5, 0.)));
                let rects = crate::icons::interactive_rects(ui.ctx(), ui.layer_id());
                assert!(rects.len() == 1 && rects[0].height() == crate::metrics::button(), "{rects:?}");
                text = ui.ctx().read_response(egui::Id::new("call-join-text")).map_or(Rect::NOTHING, |r| r.rect);
                assert!(rects[0].left() - text.right() >= crate::metrics::get().gap - 0.5, "{text:?} {rects:?}");
            });
            assert!(text.width() >= 100., "{text:?}");
            assert_eq!((rows(&out, "Maria"), rows(&out, "+3")), (1, 1));
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn many_people_leave_the_chat_its_room_and_a_wide_window_has_columns() {
        for (size, columns) in [(vec2(1280., 800.), 4), (vec2(436., 860.), 1), (vec2(291., 420.), 1)] {
            let (ctx, people) = (context(), crowd(14));
            let mut left = 0.;
            let mut cells = vec![];
            for _ in 0..2 {
                let out = frame(&ctx, size, vec![], |ui| {
                    self::people(ui, &people, &matrix_desktop::DARK);
                    left = ui.available_height();
                    cells = (0..4).filter_map(|i| ui.ctx().read_response(egui::Id::new(("call-person", i)))).map(|r| r.rect).collect();
                });
                assert_eq!(rows(&out, "Maria"), 1, "{size:?}");
            }
            assert!(left >= size.y * 0.59, "{size:?} {left}");
            let first_row = cells.iter().filter(|c| c.top() == cells[0].top()).count();
            assert_eq!(first_row, columns, "{size:?} {cells:?}");
            assert!(cells.iter().all(|c| c.left() >= PAD - 0.5 && c.right() <= size.x - PAD + 0.5 && c.height() == ROW), "{size:?} {cells:?}");
        }
        let (ctx, mut left) = (context(), 0.);
        frame(&ctx, vec2(436., 860.), vec![], |ui| {
            self::people(ui, &[], &matrix_desktop::DARK);
            left = ui.available_height();
        });
        assert!(left > 850., "no people, no panel: {left}");
    }
}
