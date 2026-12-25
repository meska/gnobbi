//! «Nuovo sondaggio» window (question, options, the two switches) and the poll as drawn inside a bubble.
use crate::icons::Icon;
use crate::list::rgb;
use crate::session::Session;
use eframe::egui::{self, Rect, RichText, Sense, Vec2};
use matrix_desktop::{DesignTokens, i18n, poll_text};
use matrix_domain::{Poll, PollDraft};

/// Radio / box column: glyph size and the gap to the text. Text and bar of every option start at `MARK + GAP`.
const MARK: f32 = 18.;
const GAP: f32 = 8.;
const BAR_H: f32 = 4.;

/// The poll inside a bubble, as wide as the bubble: header, question, one row per option, footer.
/// What was clicked in this frame.
pub enum Click { Vote(usize), Votes }

pub fn bubble(ui: &mut egui::Ui, poll: &Poll, t: &DesignTokens) -> Option<Click> {
    let vote = draw(ui, poll, t).0.map(Click::Vote);
    // Who voted what: only where the counts are shown, and only when someone voted.
    if poll.results_visible() && poll.voters > 0 {
        let label = i18n::t("See votes ({n})").replace("{n}", &poll.voters.to_string());
        let button = egui::Button::new(RichText::new(label).color(rgb(t.accent))).frame(false).min_size(Vec2::new(0., crate::metrics::button()));
        if crate::metrics::clickable(ui.add(button)).clicked() { return Some(Click::Votes); }
    }
    vote
}

/// `bubble` plus the rectangle of every option row (for the layout test).
fn draw(ui: &mut egui::Ui, poll: &Poll, t: &DesignTokens) -> (Option<usize>, Vec<Rect>) {
    let (text, secondary, accent) = (ui.visuals().text_color(), rgb(t.secondary), rgb(t.accent));
    // Icon and label in one job (a `horizontal` row would take the button height).
    let mut head = egui::text::LayoutJob::default();
    // One direction for the whole poll: the bubble's, which follows the question (the timeline decides it).
    let rtl = ui.layout().horizontal_align() == egui::Align::Max;
    if rtl { head.direction = egui::epaint::text::TextDirection::RightToLeft; }
    let part = |font| egui::TextFormat { font_id: font, color: secondary, valign: egui::Align::Center, ..Default::default() };
    head.append(&Icon::ChartBarHorizontal.ch().to_string(), 0., part(egui::FontId::new(13., crate::icons::family(false))));
    head.append(&poll_text::header(poll), 4., part(egui::FontId::proportional(11.5)));
    ui.label(head);
    ui.label(RichText::new(&poll.question).strong().size(crate::metrics::get().body + 1.));
    ui.add_space(2.);
    let width = ui.available_width();
    let options = poll_text::option_views(poll);
    let shown = options.iter().any(|o| o.percent.is_some());
    let font = |size: f32| egui::FontId::proportional(size);
    // One percent column for every row, as wide as «100%», so the texts wrap at the same width.
    let pct_w = if shown { ui.painter().layout_no_wrap("100%".into(), font(12.5), text).size().x + GAP } else { 0. };
    let (mut vote, mut rects) = (None, Vec::new());
    let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.);
    for (ix, o) in options.into_iter().enumerate() {
        let mut job = egui::text::LayoutJob::simple(o.text.clone(), font(crate::metrics::get().body), text, (width - MARK - GAP - pct_w).max(40.));
        // Wrapped lines line up on the side the text starts from; the galley is then anchored at that edge.
        if rtl { job.halign = egui::Align::Max; }
        let galley = ui.painter().layout_job(job);
        let line = galley.size().y.max(MARK);
        let height = (line + 20.).max(crate::metrics::button());
        let (rect, r) = ui.allocate_exact_size(Vec2::new(width, height), if poll.ended { Sense::hover() } else { Sense::click() });
        let r = crate::metrics::clickable(r);
        let flip = |r: Rect| crate::dir::mirror(rect, r, rtl);
        let flip_pos = |p: egui::Pos2| flip(Rect::from_min_max(p, p)).min;
        r.widget_info(|| egui::WidgetInfo::selected(if o.checkbox { egui::Role::CheckBox } else { egui::Role::RadioButton }, !poll.ended, o.own, o.accessible.clone()));
        let p = ui.painter();
        if (r.hovered() && !poll.ended) || r.has_focus() {
            p.rect_filled(rect.expand2(Vec2::new(4., 0.)), 6., text.gamma_multiply(0.07));
        }
        if r.has_focus() {
            p.rect_stroke(rect.expand2(Vec2::new(4., 0.)), 6., egui::Stroke::new(1.5, accent), egui::StrokeKind::Inside);
        }
        let top = rect.top() + (height - line - 6. - BAR_H) / 2.;
        // My choices: filled check in accent. Others: empty radio / box while the poll is open, nothing once closed.
        let mark = flip_pos(egui::pos2(rect.left() + MARK / 2., top + line / 2.));
        match (o.own, o.checkbox) {
            (true, true) => crate::icons::paint(p, mark, Icon::CheckSquare, true, MARK, accent),
            (true, false) => crate::icons::paint(p, mark, Icon::CheckCircle, true, MARK, accent),
            (false, _) if poll.ended => {}
            (false, true) => crate::icons::paint(p, mark, Icon::Square, false, MARK, secondary),
            (false, false) => crate::icons::paint(p, mark, Icon::Circle, false, MARK, secondary),
        }
        let at = egui::pos2(rect.left() + MARK + GAP, top + (line - galley.size().y) / 2.);
        p.galley(flip_pos(at), galley, text);
        if let Some(pct) = o.percent {
            p.text(flip_pos(egui::pos2(rect.right(), top + line / 2.)), if rtl { egui::Align2::LEFT_CENTER } else { egui::Align2::RIGHT_CENTER }, format!("{pct}%"), font(12.5), if o.own { text } else { secondary });
        }
        // Thin bar under the text: the track is always there (the row does not jump when the results appear), the fill is the share.
        let track = Rect::from_min_size(egui::pos2(rect.left() + MARK + GAP, top + line + 6.), Vec2::new(width - MARK - GAP, BAR_H));
        p.rect_filled(flip(track), BAR_H / 2., text.gamma_multiply(0.12));
        if o.bar > 0. {
            let fill = Rect::from_min_size(track.min, Vec2::new((track.width() * o.bar).max(BAR_H), BAR_H));
            p.rect_filled(flip(fill), BAR_H / 2., if o.own { accent } else { secondary });
        }
        if r.clicked() { vote = Some(ix); }
        rects.push(rect);
    }
    ui.add_space(2.);
    ui.label(RichText::new(poll_text::footer(poll)).size(11.).color(secondary));
    ui.spacing_mut().item_spacing.y = gap;
    (vote, rects)
}

/// Test hook, debug builds only: GNOBBI_EGUI_VIEW=poll-demo draws the four states (not voted, voted, closed, multiple choice)
/// in bubbles on the chat background, with no account; poll-demo-2 skips the first two (a phone shows two at a time). Clicks do nothing.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, pane_fill: egui::Color32, t: &DesignTokens) {
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(skip) = view.strip_prefix("poll-demo") else { return };
    let skip: usize = skip.trim_start_matches('-').parse().unwrap_or(0);
    use matrix_domain::PollAnswer;
    let answer = |text: &str, votes, own| PollAnswer { id: text.into(), text: text.into(), votes, own, voted_by: Vec::new() };
    // In an RTL interface the polls of the first column are Arabic, the others stay Italian: both directions in one shot.
    let poll = |question: &str, own: [bool; 3], multiple, disclosed: bool, ended: bool| Poll {
        question: if crate::dir::rtl() && (!disclosed || ended) { "متى نلتقي؟".into() } else { question.into() },
        answers: if crate::dir::rtl() && (!disclosed || ended) {
            vec![answer("مساء الثلاثاء", 5, own[0]), answer("الخميس بعد السادسة مساءً إذا انتهى الاجتماع في الوقت المحدد", 2, own[1]), answer("صباح السبت", 1, own[2])]
        } else {
            vec![answer("Martedì sera", 5, own[0]), answer("Giovedì dopo le 18, se finiamo la riunione in tempo", 2, own[1]), answer("Sabato mattina", 1, own[2])]
        },
        max_selections: if multiple { 3 } else { 1 }, multiple, disclosed, ended, voters: if multiple { 6 } else { 8 }, can_end: false,
    };
    let polls = [
        (poll("Quando ci vediamo?", [false; 3], false, false, false), false),
        (poll("Quando ci vediamo?", [true, false, false], false, true, false), true),
        (poll("Quando ci vediamo?", [false, true, false], false, true, true), false),
        (poll("Quali giorni vanno bene?", [true, false, true], true, true, false), true),
    ];
    let screen = ctx.content_rect();
    egui::Area::new(egui::Id::new("poll-demo")).order(egui::Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| crate::dir::scope(ui, |ui| {
        ui.painter().rect_filled(screen, 0., pane_fill);
        let width = (screen.width() - 44.).min(320.);
        let columns = if crate::layout::compact(ctx) { 1 } else { 2 };
        for row in polls[skip.min(polls.len())..].chunks(columns) {
            ui.horizontal_top(|ui| for (poll, outgoing) in row {
                egui::Frame::NONE.fill(rgb(if *outgoing { t.outgoing } else { t.surface })).corner_radius(14).inner_margin(egui::Margin::symmetric(10, 6)).outer_margin(8).show(ui, |ui| {
                    ui.set_width(width);
                    ui.with_layout(crate::dir::col_of(crate::dir::content_rtl(&poll.question)), |ui| bubble(ui, poll, t));
                });
            });
        }
    }));
}

pub struct Form {
    question: String,
    answers: Vec<String>,
    multiple: bool,
    disclosed: bool,
}

impl Default for Form {
    fn default() -> Self {
        Self { question: String::new(), answers: vec![String::new(); PollDraft::MIN_ANSWERS], multiple: false, disclosed: false }
    }
}

impl Form {
    #[cfg(test)]
    pub fn filled(question: &str, answers: [&str; 2]) -> Self {
        Self { question: question.into(), answers: answers.map(String::from).to_vec(), ..Default::default() }
    }
    fn add_option(&mut self) {
        if self.answers.len() < PollDraft::MAX_ANSWERS { self.answers.push(String::new()); }
    }
    fn remove_option(&mut self, i: usize) {
        if i >= PollDraft::MIN_ANSWERS && i < self.answers.len() { self.answers.remove(i); }
    }
}

/// `Some(Some(draft))`: «Send» was pressed; `Some(None)`: the window was closed; the caller sends it to the room it belongs to.
pub fn show(ctx: &egui::Context, f: &mut Form, t: &matrix_desktop::DesignTokens) -> Option<Option<PollDraft>> {
    let (mut open, mut sent) = (true, None);
    egui::Window::new(i18n::t("New poll")).open(&mut open).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0., 0.]).show(ctx, |ui| crate::dir::scope(ui, |ui| {
        ui.set_min_width(crate::dir::fit(ui, 320.));
        ui.add_sized([ui.available_width(), crate::metrics::button()], crate::metrics::line(&mut f.question).hint_text(i18n::t("Question")));
        let mut remove = None;
        egui::ScrollArea::vertical().max_height(300.).show(ui, |ui| {
            for (i, a) in f.answers.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 32.).max(0.);
                    ui.add_sized([width, crate::metrics::button()], crate::metrics::line(a).hint_text(i18n::t("Option {n}").replace("{n}", &(i + 1).to_string())));
                    if i >= PollDraft::MIN_ANSWERS && crate::icons::button(ui, crate::icons::Icon::X, false, i18n::t("Remove option")).clicked() { remove = Some(i); }
                });
            }
        });
        if let Some(i) = remove { f.remove_option(i); }
        if f.answers.len() < PollDraft::MAX_ANSWERS && ui.button(i18n::t("Add option")).clicked() { f.add_option(); }
        ui.add_space(4.);
        crate::settings::switch(ui, i18n::t("Multiple choice"), &mut f.multiple, t);
        crate::settings::switch(ui, i18n::t("Results visible right away"), &mut f.disclosed, t);
        ui.add_space(6.);
        let draft = PollDraft {
            question: f.question.trim().to_owned(),
            answers: f.answers.iter().map(|a| a.trim().to_owned()).filter(|a| !a.is_empty()).collect(),
            multiple: f.multiple,
            disclosed: f.disclosed,
        };
        let valid = draft.validate().is_ok();
        if ui.add_enabled(valid, egui::Button::new(i18n::t("Send"))).clicked() {
            sent = Some(draft);
            *f = Form::default();
        }
    }));
    if sent.is_some() { Some(sent) } else { (!open).then_some(None) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn poll(own: bool, ended: bool) -> Poll {
        let a = |text: &str, votes, own| matrix_domain::PollAnswer { id: text.into(), text: text.into(), votes, own, voted_by: Vec::new() };
        Poll { question: "Q".into(), answers: vec![a("short", 3, own), a("a much longer option that has to wrap on two lines at least", 1, false)], max_selections: 1, multiple: false, disclosed: true, ended, voters: 4, can_end: false }
    }

    /// One frame of the bubble, 280 pt wide: (clicked option, option rows).
    fn frame(ctx: &egui::Context, poll: &Poll, events: Vec<egui::Event>) -> (Option<usize>, Vec<Rect>) {
        let mut out = (None, Vec::new());
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(400., 600.))), events, ..Default::default() };
        let mut full = ctx.run_ui(input, |ui| {
            ui.set_width(280.);
            out = draw(ui, poll, &matrix_desktop::LIGHT);
        });
        full.textures_delta.clear();
        out
    }

    fn click(ctx: &egui::Context, poll: &Poll, at: egui::Pos2) -> Option<usize> {
        let b = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let mut vote = None;
        for events in [vec![egui::Event::PointerMoved(at)], vec![b(true)], vec![b(false)]] { vote = frame(ctx, poll, events).0.or(vote); }
        vote
    }

    #[test]
    fn rows_share_one_width_and_a_click_votes_only_while_the_poll_is_open() {
        let ctx = crate::icons::test_context();
        for own in [false, true] {
            let rows = frame(&ctx, &poll(own, false), vec![]).1;
            assert_eq!(rows.len(), 2);
            assert!(rows.iter().all(|r| r.width() == 280. && r.left() == rows[0].left()), "uniform rows: {rows:?}");
            assert!(rows[1].height() > rows[0].height(), "a long option wraps instead of widening: {rows:?}");
        }
        let at = frame(&ctx, &poll(false, false), vec![]).1[1].center();
        assert_eq!(click(&ctx, &poll(false, false), at), Some(1));
        assert_eq!(click(&ctx, &poll(true, false), at), Some(1), "the vote can be changed");
        assert_eq!(click(&ctx, &poll(false, true), at), None, "a closed poll takes no vote");
    }

    /// One frame of the whole `bubble` (button included): its answer and the bottom of what it drew.
    fn bubble_frame(ctx: &egui::Context, poll: &Poll, events: Vec<egui::Event>) -> (Option<Click>, f32) {
        let (mut got, mut bottom) = (None, 0.);
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(400., 600.))), events, ..Default::default() };
        ctx.run_ui(input, |ui| { ui.set_width(280.); got = bubble(ui, poll, &matrix_desktop::LIGHT); bottom = ui.min_rect().bottom(); }).textures_delta.clear();
        (got, bottom)
    }

    #[test]
    fn see_votes_is_there_when_the_counts_are_shown_and_someone_voted() {
        let ctx = crate::icons::test_context();
        let mut seen = |poll: &Poll| {
            let at = egui::pos2(20., bubble_frame(&ctx, poll, vec![]).1 - 10.);
            let b = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            let mut got = None;
            for events in [vec![egui::Event::PointerMoved(at)], vec![b(true)], vec![b(false)]] { got = bubble_frame(&ctx, poll, events).0.or(got); }
            matches!(got, Some(Click::Votes))
        };
        assert!(seen(&poll(true, false)));
        assert!(seen(&poll(false, true)), "a closed poll too");
        let mut hidden = poll(false, false);
        hidden.disclosed = false;
        assert!(!seen(&hidden), "the counts of an anonymous open poll are hidden: so are the voters");
        let mut nobody = poll(false, false);
        nobody.voters = 0;
        assert!(!seen(&nobody));
    }

    #[test]
    fn touch_rows_are_at_least_one_target_high() {
        let ctx = crate::icons::test_context();
        crate::mobile::FORCE_TOUCH.set(true);
        let (rows, target) = (frame(&ctx, &poll(false, false), vec![]).1, crate::metrics::button());
        crate::mobile::FORCE_TOUCH.set(false);
        assert!(target >= 44. && rows.iter().all(|r| r.height() >= target), "target {target}: {rows:?}");
    }

    #[test]
    fn the_poll_gives_the_bubble_its_spacing_back_and_mirrors_with_it() {
        let ctx = crate::icons::test_context();
        let mut seen = (0., 0., Vec::new(), Vec::new());
        let mut full = ctx.run_ui(Default::default(), |ui| {
            ui.set_width(280.);
            seen.0 = ui.spacing().item_spacing.y;
            seen.2 = draw(ui, &poll(true, false), &matrix_desktop::LIGHT).1;
            seen.1 = ui.spacing().item_spacing.y;
            ui.with_layout(crate::dir::col_of(true), |ui| seen.3 = draw(ui, &poll(true, false), &matrix_desktop::LIGHT).1);
        });
        full.textures_delta.clear();
        assert!(seen.0 > 0. && seen.0 == seen.1, "item spacing {} -> {}", seen.0, seen.1);
        assert!(seen.3.len() == 2 && seen.3.iter().zip(&seen.2).all(|(a, b)| a.x_range() == b.x_range()), "same rows in both directions: {:?} {:?}", seen.2, seen.3);
    }

    #[test]
    fn options_respect_limits_and_remove_selected_row() {
        let mut f = Form::default();
        assert_eq!(f.answers.len(), PollDraft::MIN_ANSWERS);
        for _ in 0..PollDraft::MAX_ANSWERS + 2 { f.add_option(); }
        assert_eq!(f.answers.len(), PollDraft::MAX_ANSWERS);
        f.answers[2] = "terza".into();
        f.remove_option(2);
        assert!(!f.answers.iter().any(|a| a == "terza"));
        let before = f.answers.len();
        f.remove_option(0);
        f.remove_option(usize::MAX);
        assert_eq!(f.answers.len(), before);
    }
}
