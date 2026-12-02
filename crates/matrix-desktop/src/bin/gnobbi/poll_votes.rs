//! «Poll results»: who voted what. A card over the app in a wide window, the whole screen with a back arrow on a phone:
//! the question, then one section per option (a band with text, share, votes and a thin bar) with its voters under it. Only the look:
//! the caller owns the view-model and the list of unfolded options, draws them with `show` and acts on the returned `Action`.
//! Nothing here reads the poll, asks for the pictures or opens a profile.
use crate::icons::Icon;
use crate::list::{one_line, rgb};
use eframe::egui::{self, Color32, Rect, Sense, Vec2, pos2};
use matrix_desktop::{DesignTokens, i18n};
use matrix_engine::poll_votes::{PollOptionVotes, PollVoter, PollVotesViewModel};

const PAD: f32 = 12.;
const AVATAR: f32 = 36.;
const BAR_H: f32 = 4.;
/// Voters on show in a folded section. One more is shown as it is: a button would take its place.
const FOLD: usize = 10;
/// The card of a wide window: its width, and how short and tall it may be (it follows its content).
const CARD: Vec2 = Vec2::new(400., 560.);
const CARD_MIN: f32 = 220.;
const TALL_ID: &str = "poll-votes-tall";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Close,
    /// Indexes in the view-model: a tap on that voter.
    Voter { option: usize, voter: usize },
}

fn voter_id(option: &str, user: &str) -> egui::Id {
    egui::Id::unique(("poll-voter", option, user))
}

fn more_id(option: &str) -> egui::Id {
    egui::Id::unique(("poll-votes-more", option))
}

/// `unfolded` holds the ids of the options whose long list is open; `avatars` is the window's picture map (by mxc).
pub fn show(ctx: &egui::Context, vm: &PollVotesViewModel, unfolded: &mut Vec<String>, avatars: &crate::avatar::Avatars, t: &DesignTokens) -> Option<Action> {
    let mut action = None;
    if crate::layout::compact(ctx) {
        let (all, safe) = (ctx.viewport_rect(), ctx.content_rect());
        let fill = crate::list_fill(t);
        egui::Area::new(egui::Id::unique("poll-votes")).order(egui::Order::Foreground).fixed_pos(all.min).show(ctx, |ui| {
            // The bands outside the safe area too: the area's own painter is clipped to it.
            egui::Painter::new(ctx.clone(), ui.layer_id(), all).rect_filled(all, 0., fill);
            ui.allocate_rect(all, Sense::click()); // nothing under the page gets the taps
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(safe));
            ui.set_clip_rect(safe);
            action = body(&mut ui, safe, true, vm, unfolded, avatars, t);
        });
    } else {
        // As tall as what it showed in the last frame.
        let tall = ctx.data(|d| d.get_temp::<f32>(egui::Id::unique(TALL_ID))).unwrap_or(CARD.y);
        let size = Vec2::new(CARD.x, tall.clamp(CARD_MIN, CARD.y)).min(ctx.content_rect().size() - Vec2::splat(48.));
        let frame = egui::Frame::popup(&ctx.style_of(ctx.theme())).fill(rgb(t.surface)).stroke(egui::Stroke::NONE).corner_radius(12).inner_margin(0);
        let modal = egui::Modal::new(egui::Id::unique("poll-votes")).frame(frame).show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            ui.set_clip_rect(rect);
            action = body(ui, rect, false, vm, unfolded, avatars, t);
        });
        if modal.should_close() {
            action = Some(Action::Close);
        }
    }
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        action = Some(Action::Close);
    }
    action
}

/// Up to `rows` lines, the last one cut with an ellipsis. Paint it with `put`.
fn wrapped(ui: &egui::Ui, text: &str, size: f32, color: Color32, width: f32, rows: usize) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), egui::FontId::proportional(size), color, width);
    job.wrap.max_rows = rows;
    if crate::dir::rtl() {
        job.halign = egui::Align::Max;
    }
    ui.painter().layout_job(job)
}

/// A `wrapped` text whose slot starts at `at` (worked out for LTR): mirrored, its anchor is the slot's other edge.
fn put(ui: &egui::Ui, outer: Rect, at: egui::Pos2, text: std::sync::Arc<egui::Galley>, color: Color32) {
    ui.painter().galley(crate::dir::flip_pos(outer, at), text, color);
}

/// Title row, question and total at the top; the sections scroll in what is left of `rect`.
fn body(ui: &mut egui::Ui, rect: Rect, phone: bool, vm: &PollVotesViewModel, unfolded: &mut Vec<String>, avatars: &crate::avatar::Avatars, t: &DesignTokens) -> Option<Action> {
    let mut action = None;
    let (m, side) = (crate::metrics::get(), crate::metrics::button());
    let inner = (rect.width() - 2. * PAD).max(20.);
    let question = wrapped(ui, &vm.question, m.body + 1., rgb(t.text), inner, 2);
    let total = i18n::plural(u64::from(vm.total_votes), "{n} vote", "{n} votes");
    let count = one_line(ui, &total, m.secondary, rgb(t.secondary), inner);
    let asked = rect.top() + 8. + side + 4.;
    let head_h = 8. + side + 4. + question.size().y + 2. + count.size().y + 10.;
    let (head, rows) = rect.split_top_bottom_at_y((rect.top() + head_h).min(rect.bottom()));

    // The back arrow sits closer to the edge than the text column.
    let bar = Rect::from_min_max(pos2(head.left() + if phone { 4. } else { PAD }, head.top() + 8.), pos2(head.right() - PAD, head.top() + 8. + side));
    ui.scope_builder(egui::UiBuilder::new().max_rect(crate::dir::flip(head, bar)), |ui| crate::dir::scope(ui, |ui| {
        let title = |ui: &mut egui::Ui| {
            ui.add(egui::Label::new(egui::RichText::new(i18n::t("Poll results")).size(m.title).strong().color(rgb(t.text))).truncate().selectable(false));
        };
        if phone {
            ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), side), crate::dir::row(egui::Align::Center), |ui| {
                if crate::icons::button(ui, Icon::CaretLeft, false, i18n::t("Back")).clicked() {
                    action = Some(Action::Close);
                }
                title(ui);
            });
        } else {
            ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), side), crate::dir::row_rev(egui::Align::Center), |ui| {
                if ui.add(egui::Button::new(i18n::t("Close")).min_size(Vec2::new(side, side))).clicked() {
                    action = Some(Action::Close);
                }
                ui.with_layout(crate::dir::row(egui::Align::Center), title);
            });
        }
    }));
    let spoken = Rect::from_min_max(pos2(head.left(), asked), head.max);
    ui.interact(spoken, egui::Id::unique("poll-votes-question"), Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{}, {total}", vm.question)));
    let below = asked + question.size().y + 2.;
    put(ui, head, pos2(head.left() + PAD, asked), question, rgb(t.text));
    ui.painter().galley(crate::dir::place(head, pos2(head.left() + PAD, below), count.size().x), count, rgb(t.secondary));

    ui.painter().hline(rows.x_range(), rows.top(), egui::Stroke::new(1., rgb(t.border)));
    let mut content = 160.;
    ui.scope_builder(egui::UiBuilder::new().max_rect(rows), |ui| crate::dir::scope(ui, |ui| {
        ui.set_clip_rect(rows.intersect(ui.clip_rect()));
        if vm.total_votes == 0 {
            let (c, text) = (rows.center(), i18n::t("No votes"));
            crate::icons::paint(ui.painter(), c - Vec2::new(0., 18.), Icon::ChartBarHorizontal, false, 28., rgb(t.secondary));
            let g = one_line(ui, text, 14., rgb(t.secondary), inner);
            ui.painter().galley(pos2(c.x - g.size().x / 2., c.y + 6.), g, rgb(t.secondary));
            ui.allocate_rect(rows, Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
            return;
        }
        let out = egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            for (i, option) in vm.options.iter().enumerate() {
                if let Some(voter) = section(ui, option, vm.undisclosed, unfolded, avatars, t) {
                    action = Some(Action::Voter { option: i, voter });
                }
            }
            ui.add_space(8.);
        });
        crate::touch_list::after(ui.ctx(), &out);
        content = out.content_size.y;
    }));
    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique(TALL_ID), head_h + content));
    action
}

/// The row under the pointer or the finger, and the keyboard focus.
fn lit(ui: &egui::Ui, rect: Rect, resp: &egui::Response, t: &DesignTokens) {
    if crate::touch_list::pressed(ui, resp) {
        ui.painter().rect_filled(rect, 0., rgb(t.input));
    }
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, 0., ui.visuals().selection.stroke, egui::StrokeKind::Inside);
    }
}

/// One option: text at the start, share and votes at the end, the bar, then its voters (none in an undisclosed poll).
/// Returns the index of the voter tapped in this frame.
fn section(ui: &mut egui::Ui, o: &PollOptionVotes, undisclosed: bool, unfolded: &mut Vec<String>, avatars: &crate::avatar::Avatars, t: &DesignTokens) -> Option<usize> {
    let (m, side, w) = (crate::metrics::get(), crate::metrics::button(), ui.available_width());
    let (share, votes) = (format!("{:.0}%", o.percentage), i18n::plural(u64::from(o.vote_count), "{n} vote", "{n} votes"));
    let pct = ui.painter().layout_no_wrap(share.clone(), egui::FontId::proportional(m.body + 1.), rgb(t.text));
    let count = ui.painter().layout_no_wrap(votes.clone(), egui::FontId::proportional(m.secondary), rgb(t.secondary));
    let end = pct.size().x + 8. + count.size().x;
    let name = wrapped(ui, &o.text, m.body + 1., rgb(t.text), (w - 2. * PAD - end - 12.).max(40.), 3);
    let line = name.size().y.max(pct.size().y);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 10. + line + 8. + BAR_H + 10.), Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Heading, true, format!("{}, {share}, {votes}", o.text)));
    // Worked out for LTR; `put`/`flip`/`flip_pos`/`place` put each piece on its side.
    // A faint band sets the option apart from the voters around it.
    ui.painter().rect_filled(rect, 0., rgb(t.text).gamma_multiply(0.05));
    let top = rect.top() + 10.;
    put(ui, rect, pos2(rect.left() + PAD, top), name, rgb(t.text));
    let at = rect.right() - PAD - count.size().x;
    ui.painter().galley(crate::dir::place(rect, pos2(at, top + pct.size().y - count.size().y - 1.), count.size().x), count, rgb(t.secondary));
    ui.painter().galley(crate::dir::place(rect, pos2(at - 8. - pct.size().x, top), pct.size().x), pct.clone(), rgb(t.text));
    let track = Rect::from_min_size(pos2(rect.left() + PAD, top + line + 8.), Vec2::new(w - 2. * PAD, BAR_H));
    ui.painter().rect_filled(track, BAR_H / 2., rgb(t.text).gamma_multiply(0.12));
    if o.vote_count > 0 {
        let fill = Rect::from_min_size(track.min, Vec2::new((track.width() * (o.percentage / 100.).clamp(0., 1.)).max(BAR_H), BAR_H));
        ui.painter().rect_filled(crate::dir::flip(rect, fill), BAR_H / 2., rgb(t.accent));
    }
    if undisclosed {
        return None;
    }

    let mut tapped = None;
    let open = unfolded.contains(&o.id);
    let folds = o.voters.len() > FOLD + 1;
    let row_h = crate::rows::ROW.max(side);
    for (i, v) in o.voters.iter().enumerate().take(if folds && !open { FOLD } else { usize::MAX }) {
        if voter(ui, &o.id, v, row_h, avatars, t) {
            tapped = Some(i);
        }
    }
    if folds {
        let label = if open { i18n::t("Show less").to_owned() } else { i18n::plural((o.voters.len() - FOLD) as u64, "Show {n} more", "Show {n} more") };
        let (rect, _) = ui.allocate_exact_size(Vec2::new(w, side.max(40.)), Sense::hover());
        let resp = crate::metrics::clickable(ui.interact(rect, more_id(&o.id), Sense::click()));
        lit(ui, rect, &resp, t);
        let c = crate::dir::flip_pos(rect, pos2(rect.left() + PAD + AVATAR / 2., rect.center().y));
        crate::icons::paint(ui.painter(), c, if open { Icon::CaretUp } else { Icon::CaretDown }, false, 16., rgb(t.accent));
        let text = one_line(ui, &label, m.body, rgb(t.accent), (w - 3. * PAD - AVATAR).max(20.));
        ui.painter().galley(crate::dir::place(rect, pos2(rect.left() + PAD + AVATAR + PAD, rect.center().y - text.size().y / 2.), text.size().x), text, rgb(t.accent));
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
        if crate::touch_list::tapped(&resp) {
            match unfolded.iter().position(|id| *id == o.id) {
                Some(i) => drop(unfolded.remove(i)),
                None => unfolded.push(o.id.clone()),
            }
        }
    }
    tapped
}

/// One voter: picture, name, the Matrix id under it; the id alone when there is no name. True when tapped.
fn voter(ui: &mut egui::Ui, option: &str, v: &PollVoter, row_h: f32, avatars: &crate::avatar::Avatars, t: &DesignTokens) -> bool {
    let m = crate::metrics::get();
    let id = v.user_id.as_str();
    let named = v.display_name.as_deref().filter(|n| !n.trim().is_empty());
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::hover());
    let resp = crate::metrics::clickable(ui.interact(rect, voter_id(option, id), Sense::click()));
    lit(ui, rect, &resp, t);
    // Worked out for LTR; `flip_pos`/`place` put each piece on its side.
    let c = crate::dir::flip_pos(rect, pos2(rect.left() + PAD + AVATAR / 2., rect.center().y));
    let picture = crate::avatar::lookup(avatars, v.avatar_url.as_ref().map(|u| u.as_str()));
    crate::avatar::paint(ui, c, AVATAR, rgb(matrix_desktop::AVATAR_FALLBACK), &picture, &matrix_desktop::initials(named.unwrap_or(v.user_id.localpart())), 14., rgb(t.avatar_text));
    let left = rect.left() + PAD + AVATAR + PAD;
    let room = (rect.right() - PAD - left).max(20.);
    let name = one_line(ui, named.unwrap_or(id), m.body + 1., rgb(t.text), room);
    match named {
        Some(_) => {
            let under = one_line(ui, id, m.secondary, rgb(t.secondary), room);
            let top = rect.center().y - (name.size().y + 2. + under.size().y) / 2.;
            ui.painter().galley(crate::dir::place(rect, pos2(left, top + name.size().y + 2.), under.size().x), under, rgb(t.secondary));
            ui.painter().galley(crate::dir::place(rect, pos2(left, top), name.size().x), name, rgb(t.text));
        }
        None => {
            ui.painter().galley(crate::dir::place(rect, pos2(left, rect.center().y - name.size().y / 2.), name.size().x), name, rgb(t.text));
        }
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, named.map_or_else(|| id.to_owned(), |n| format!("{n}, {id}"))));
    crate::touch_list::tapped(&resp)
}

/// Debug builds, GNOBBI_EGUI_VIEW=poll-votes[-long|-open|-multi|-anon|-empty]: the screen alone with a made-up poll,
/// for screenshots without an account. «Show more» answers taps.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    thread_local!(static DEMO: std::cell::RefCell<Option<(PollVotesViewModel, Vec<String>)>> = const { std::cell::RefCell::new(None) });
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(state) = view.strip_prefix("poll-votes") else { return };
    DEMO.with_borrow_mut(|d| {
        let (vm, unfolded) = d.get_or_insert_with(|| fixture(state.trim_start_matches('-')));
        show(ctx, vm, unfolded, &Default::default(), t);
    });
}

#[cfg(any(debug_assertions, test))]
fn fixture(state: &str) -> (PollVotesViewModel, Vec<String>) {
    const NAMES: [&str; 14] = ["Anna Rossi", "Luca Bianchi", "", "Maria Antonietta Degli Esposti Castiglioni", "Paolo Verdi", "Giulia", "Elena Ferri", "Marco", "Nonna Pina", "Sara Colombo", "Davide Greco", "Chiara", "Franco Moretti", "Ilaria Conti"];
    let voter = |i: usize| PollVoter {
        user_id: format!("@utente{i}:gnobbi.chat").try_into().expect("made-up id"),
        display_name: Some(NAMES[i % NAMES.len()].to_owned()).filter(|n| !n.is_empty()),
        avatar_url: None,
    };
    let (long, multi) = (matches!(state, "long" | "open"), state == "multi");
    // Who picked each option, as indexes of made-up people.
    let picks: [Vec<usize>; 3] = match state {
        "empty" => Default::default(),
        _ if long => [(0..14).collect(), vec![14, 15, 16], vec![17]],
        _ if multi => [vec![0, 1, 2, 3, 4], vec![0, 2, 5], vec![1, 5]],
        _ => [vec![0, 1, 2, 3, 4], vec![5, 6], vec![7]],
    };
    let total = picks.iter().flatten().collect::<std::collections::HashSet<_>>().len() as u32;
    let texts = [if multi { "Martedì" } else { "Martedì sera" }, "Giovedì dopo le 18, se finiamo la riunione in tempo", "Sabato mattina"];
    let options = texts.iter().zip(picks).enumerate().map(|(i, (text, who))| PollOptionVotes {
        id: i.to_string(),
        text: (*text).to_owned(),
        vote_count: who.len() as u32,
        percentage: if total == 0 { 0. } else { who.len() as f32 * 100. / total as f32 },
        voters: if state == "anon" { Vec::new() } else { who.into_iter().map(voter).collect() },
    }).collect();
    let question = if multi { "Quali giorni vanno bene?" } else { "Quando ci vediamo?" };
    let vm = PollVotesViewModel { question: question.to_owned(), undisclosed: state == "anon", multiple_choice: multi, total_votes: total, options };
    (vm, if state == "open" { vec!["0".to_owned()] } else { Vec::new() })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A few frames of the screen, the last ones with `events`; the first action it returned.
    fn run(ctx: &egui::Context, vm: &PollVotesViewModel, unfolded: &mut Vec<String>, screen: Vec2, events: Vec<Vec<egui::Event>>) -> Option<Action> {
        let mut action = None;
        for frame in std::iter::repeat_n(Vec::new(), 3).chain(events) {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, screen)), events: frame, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| action = action.or(show(ui.ctx(), vm, unfolded, &Default::default(), &matrix_desktop::DARK)));
            out.textures_delta.clear();
        }
        action
    }

    fn tap(at: egui::Pos2) -> Vec<Vec<egui::Event>> {
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        vec![vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![]]
    }

    fn context() -> egui::Context {
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        ctx
    }

    fn rect(ctx: &egui::Context, id: egui::Id) -> Option<Rect> {
        ctx.read_response(id).map(|r| r.rect)
    }

    #[test]
    fn a_long_section_folds_at_ten_unfolds_on_a_tap_and_a_voter_answers_a_tap() {
        crate::mobile::FORCE_TOUCH.set(true);
        // A phone at a large system text size is ~262 pt wide; 436 and 1280 are the two reference widths.
        for screen in [Vec2::new(262., 520.), Vec2::new(436., 860.), Vec2::new(1280., 800.)] {
            let ctx = context();
            let (vm, mut unfolded) = fixture("long");
            let user = |i: usize| vm.options[0].voters[i].user_id.to_string();
            assert_eq!(run(&ctx, &vm, &mut unfolded, screen, vec![]), None);
            let safe = Rect::from_min_size(egui::Pos2::ZERO, screen);
            let (first, more) = (rect(&ctx, voter_id("0", &user(0))).unwrap(), rect(&ctx, more_id("0")).unwrap());
            assert!(safe.contains_rect(first) && first.height() >= crate::metrics::button() && more.height() >= crate::metrics::button(), "{screen:?}: {first:?} {more:?}");
            assert!(rect(&ctx, voter_id("0", &user(FOLD - 1))).is_some() && rect(&ctx, voter_id("0", &user(FOLD))).is_none(), "{screen:?}: ten on show");
            // Three voters: no button for them.
            assert!(rect(&ctx, more_id("1")).is_none());
            assert_eq!(run(&ctx, &vm, &mut unfolded, screen, tap(first.center())), Some(Action::Voter { option: 0, voter: 0 }), "{screen:?}");
            if safe.contains_rect(more) {
                run(&ctx, &vm, &mut unfolded, screen, tap(more.center()));
                assert_eq!(unfolded, ["0"], "{screen:?}");
                assert!(rect(&ctx, voter_id("0", &user(FOLD))).is_some(), "{screen:?}: all on show");
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn an_undisclosed_poll_shows_no_voter_even_when_given_some_and_escape_closes() {
        let ctx = context();
        let (mut vm, mut unfolded) = fixture("");
        vm.undisclosed = true;
        let user = vm.options[0].voters[0].user_id.to_string();
        let screen = Vec2::new(1280., 800.);
        assert_eq!(run(&ctx, &vm, &mut unfolded, screen, vec![]), None);
        assert!(rect(&ctx, voter_id("0", &user)).is_none());
        let esc = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        assert_eq!(run(&ctx, &vm, &mut unfolded, screen, vec![vec![esc]]), Some(Action::Close));
    }
}
