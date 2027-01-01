//! «Media, files and links» of the open room: three tabs inside the info panel, which on a phone is already the whole screen.
//! The engine pages the history (`matrix_engine::shared_media`); this draws what it found and says when the list's end was reached.
use crate::list::rgb;
use eframe::egui::{self, RichText, Vec2};
use matrix_desktop::{DesignTokens, i18n, time_fmt};
use matrix_domain::EventId;
use matrix_engine::operations::{MoreHits, SharedItem, SharedKind, SharedState, SharedTab};

/// Columns of the media grid: three on a phone, five where the panel is wide.
pub fn columns(single: bool) -> usize {
    if single { 3 } else { 5 }
}

const GAP: f32 = 2.;
/// Items a round of older-history search brings to the tab, at least, before it may stop on a full screen.
const ROUND: usize = 12;

/// The tabs of the panel. Photos and videos are two views of the engine's one media list, so switching between them asks for nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Photos,
    Videos,
    Files,
    Links,
}

impl Tab {
    /// Name on disk.
    pub fn key(self) -> &'static str {
        match self {
            Tab::Photos => "photos",
            Tab::Videos => "videos",
            Tab::Files => "files",
            Tab::Links => "links",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        [Tab::Photos, Tab::Videos, Tab::Files, Tab::Links].into_iter().find(|t| t.key() == key)
    }

    pub fn list(self) -> SharedTab {
        match self {
            Tab::Photos | Tab::Videos => SharedTab::Media,
            Tab::Files => SharedTab::Files,
            Tab::Links => SharedTab::Links,
        }
    }

    /// Whether an item of the list is on this tab (stickers and GIFs are images).
    fn holds(self, kind: SharedKind) -> bool {
        match self {
            Tab::Photos => kind == SharedKind::Image,
            Tab::Videos => kind == SharedKind::Video,
            Tab::Files | Tab::Links => true,
        }
    }
}

/// The items of `tab` with the newest month first; inside a month they keep the list's order. A list already in time order is unchanged:
/// only an item stamped out of turn moves, so a month is never opened twice.
fn shown<'a, Tz: chrono::TimeZone>(items: &'a [SharedItem], tab: Tab, tz: &Tz) -> Vec<&'a SharedItem> {
    let mut shown: Vec<&SharedItem> = items.iter().filter(|i| tab.holds(i.kind)).collect();
    shown.sort_by_key(|i| std::cmp::Reverse(time_fmt::month_in(i.ts, tz)));
    shown
}

/// The line that opens the month of `i` when it is another than `last`'s: its name at the panel's margin, nothing to press.
fn month_row(ui: &mut egui::Ui, i: &SharedItem, last: &mut Option<(i32, u32)>, now: u64, t: &DesignTokens) {
    let Some(month) = time_fmt::month_in(i.ts, &chrono::Local) else { return };
    if *last == Some(month) {
        return;
    }
    // The name belongs to the items under it: more air above than below, none above the first.
    let m = crate::metrics::get();
    if last.replace(month).is_some() {
        ui.add_space(m.gap);
    }
    ui.scope(|ui| {
        // Nothing to press: the line is as tall as its text, not as a button.
        ui.spacing_mut().interact_size.y = 0.;
        ui.horizontal(|ui| {
            ui.add_space(f32::from(crate::metrics::BAR_MARGIN));
            let name = RichText::new(time_fmt::month_label_in(i.ts, now, &chrono::Local)).size(m.secondary).color(rgb(t.secondary));
            ui.add(egui::Label::new(name).selectable(false).truncate());
        });
    });
    ui.add_space(m.gap / 2.);
}

/// Side of a grid cell for `width` points and `cols` columns.
fn side(width: f32, cols: usize) -> f32 {
    ((width - GAP * (cols as f32 - 1.)) / cols as f32).floor().max(1.)
}

pub struct State {
    pub scope: matrix_domain::RoomScope,
    pub tab: Tab,
    /// Shown by the separate window of `scope`, not by the main one.
    pub in_window: bool,
    /// Opened from a room menu, with no Info page under it: «back» goes to the chat.
    pub direct: bool,
    pub items: Vec<SharedItem>,
    pub more: MoreHits,
    /// Pictures on screen this frame: the thumbnails the session asks for first.
    pub visible: Vec<EventId>,
    /// The round of search in progress: the items the tab must reach. Set when the screen runs short, kept until reached and filled.
    goal: Option<usize>,
    /// The picture the closed viewer stopped on: the grid scrolls to it and lights it for a moment.
    pub reveal: Option<EventId>,
    lit: Option<(EventId, f64)>,
    /// The first item on screen at the last frame: its id, its offset from the view's top and its place in the list.
    top: Option<(String, f32, usize)>,
    /// An item the view must be scrolled back to (id, offset from the top), as soon as it is in the list.
    hold: Option<(String, f32)>,
    /// The date (ms) of the item given to `restore`: the search for it ends at older ones.
    sought: Option<u64>,
    /// The list's id at the last frame, for the page keys.
    area: Option<egui::Id>,
    /// The room's calendar can be opened: the server has `timestamp_to_event` and said when the room began.
    pub calendar: bool,
    /// Opened on a date (the instant the chosen day ends): the list may stop short of the live end. The viewer reads it too.
    pub jump: Option<u64>,
    /// The newer side of a list opened on a date; `None` once the live end is held.
    pub newer: MoreHits,
    /// Where the engine's two sides go on, for a list opened on a date that a new engine must take over.
    tokens: (Option<String>, Option<String>),
    /// The event at the date, while no newer page holds it: the new engine needs it too.
    at_date: Option<SharedItem>,
    /// The view was further than a quarter of a screen from the top at the last frame.
    below: bool,
}

impl State {
    pub fn new(scope: matrix_domain::RoomScope, tab: Tab) -> Self {
        Self { scope, tab, in_window: false, direct: false, items: Vec::new(), more: MoreHits::Loading, visible: Vec::new(), goal: None, reveal: None, lit: None, top: None, hold: None, sought: None, area: None, calendar: false, jump: None, newer: MoreHits::None, tokens: Default::default(), at_date: None, below: false }
    }

    /// The item that says where the view is, for a later `restore`; `None` at the top of the list.
    pub fn anchor(&self) -> Option<&str> {
        match (&self.hold, &self.top) {
            (Some((id, _)), _) => Some(id),
            (None, Some((id, _, at))) if *at > 0 => Some(id),
            _ => None,
        }
    }

    /// The date of `anchor`, also while it is still searched for.
    pub fn anchor_ts(&self) -> Option<u64> {
        let id = self.anchor()?;
        self.items.iter().find(|i| i.event_id == id).map(|i| i.ts).or(self.sought)
    }

    /// Opens on `anchor`: older history is asked for until it is in the list or what is read is older than `ts`.
    /// With no date only the first read is looked at.
    pub fn restore(&mut self, anchor: &str, ts: Option<u64>) {
        (self.hold, self.sought) = (Some((anchor.to_owned(), 0.)), ts);
    }

    /// Item `id`, number `at` of the tab, is drawn at `rect`: notes where the held one is and which is the first on screen.
    fn see(&self, ui: &egui::Ui, rect: egui::Rect, id: &str, at: usize, top: &mut Option<(String, f32, usize)>, held: &mut Option<(f32, usize)>) {
        if self.hold.as_ref().is_some_and(|(h, _)| h == id) {
            *held = Some((rect.top(), at));
        } else if top.is_none() && rect.bottom() > ui.clip_rect().top() {
            *top = Some((id.to_owned(), rect.top() - ui.clip_rect().top(), at));
        }
    }

    /// Scrolls the held item, drawn at `y`, back to its place. A restored one waits for a screen of rows from it down,
    /// or for the room's start: a shorter list would clamp the view somewhere else.
    fn place(&mut self, ui: &egui::Ui, y: f32, at: usize, top: &mut Option<(String, f32, usize)>) {
        let (more, waits) = (self.more, self.sought.is_some());
        let below = ui.cursor().top() - y;
        let Some((id, dy)) = self.hold.take_if(|(_, dy)| !waits || more == MoreHits::None || below + *dy >= ui.clip_rect().height()) else { return };
        self.sought = None;
        let delta = dy - (y - ui.clip_rect().top());
        ui.scroll_with_delta_animation(Vec2::new(0., delta), egui::style::ScrollAnimation::none());
        // This pass has the rows in the wrong place: draw it again instead of painting it.
        if delta.abs() > 0.5 {
            ui.ctx().request_discard("gallery anchor");
        }
        ui.ctx().request_repaint();
        *top = Some((id, dy, at));
    }

    pub fn set(&mut self, state: SharedState) {
        let (newer, token, at_date) = state.jump.map_or((MoreHits::None, None, None), |j| (j.newer_more, j.newer, j.anchor));
        self.at_date = at_date;
        (self.items, self.more, self.newer, self.tokens) = (state.items, state.more, newer, (state.next, token));
    }

    /// What a new engine needs to go on with a list opened on `before_ms`; `None` if the date was never found, so it is asked again.
    pub fn resumable(&mut self, before_ms: u64) -> Option<SharedState> {
        if self.tokens == (None, None) && self.more != MoreHits::None {
            return None;
        }
        // What was being read died with the old engine.
        for side in [&mut self.more, &mut self.newer] {
            if *side == MoreHits::Loading { *side = MoreHits::Available; }
        }
        let (next, newer) = self.tokens.clone();
        let jump = matrix_engine::operations::SharedJump { before_ms, newer, newer_more: self.newer, anchor: self.at_date.clone() };
        Some(SharedState { items: self.items.clone(), more: self.more, next, jump: Some(jump) })
    }

    /// The engine's answer over what is held. A refresh reads only the newest window, so it never shortens the list: the held items older
    /// than the window stay, the ones inside it follow the answer (new in front, redacted out). A refresh with nothing read changes
    /// `more` only; a complete one (`None`) replaces the list. Items are told apart by event id, so a later «more» that rereads held pages adds no duplicate.
    pub fn refresh(&mut self, state: SharedState) {
        // Nothing read (failed, loading, a first pass that found none): keep the list, take the state.
        if state.items.is_empty() && state.more != MoreHits::None {
            self.more = state.more;
            return;
        }
        // Read to the room's start: the answer is the whole list, so nothing held may outlive it (a redacted item leaves).
        if state.more == MoreHits::None {
            return self.set(state);
        }
        // Held items after the last one the answer also holds; with no overlap, the ones older than the answer's oldest.
        let overlap = self.items.iter().rposition(|h| state.items.iter().any(|n| n.event_id == h.event_id));
        let oldest = state.items.last().map_or(0, |n| n.ts);
        let tail: Vec<SharedItem> = match overlap {
            Some(i) => self.items.split_off(i + 1),
            None => self.items.iter().filter(|h| h.ts < oldest).cloned().collect(),
        };
        self.items = state.items;
        self.items.extend(tail);
        self.more = state.more;
    }

    /// Drop the items whose media is gone for good; the rest keep their order. True when one left.
    pub fn drop_gone(&mut self, gone: impl Fn(&str) -> bool) -> bool {
        let before = self.items.len();
        self.items.retain(|i| !gone(&i.event_id));
        self.at_date.take_if(|i| gone(&i.event_id));
        self.items.len() != before
    }

    /// The viewer closed on `id`: the grid shows it, if it is still held (a redacted one leaves the position as it is).
    pub fn reveal_viewed(&mut self, id: &EventId) {
        self.reveal = self.items.iter().any(|i| i.event_id == id.as_str()).then(|| id.clone());
    }

    /// The other view of the held media list: its own scroll, and its own search for what fills it.
    pub fn switch(&mut self, tab: Tab) {
        (self.tab, self.goal, self.reveal, self.top, self.hold, self.sought) = (tab, None, None, None, None, None);
    }

    /// The pictures or the videos of the tab, in the order of the grid: what the viewer steps through.
    pub fn viewer_items(&self) -> Vec<crate::viewer::Item> {
        shown(&self.items, self.tab, &chrono::Local).into_iter().filter(|i| matches!(i.kind, SharedKind::Image | SharedKind::Video)).map(item).collect()
    }
}

fn item(i: &SharedItem) -> crate::viewer::Item {
    let video = i.kind == SharedKind::Video;
    crate::viewer::Item { id: EventId::new(&i.event_id), video, name: picture_name(i) }
}

fn picture_name(i: &SharedItem) -> String {
    if i.name.is_empty() { i18n::t(if i.kind == SharedKind::Video { "video" } else { "image" }).to_owned() } else { i.name.clone() }
}

/// What the user did in the panel this frame.
#[derive(Default)]
pub struct Out {
    pub back: bool,
    pub tab: Option<Tab>,
    pub picture: Option<(EventId, bool, String)>,
    pub open: Option<(EventId, String)>,
    /// The Export icon of a touch card.
    pub share: Option<(EventId, String)>,
    pub save: Option<(EventId, String)>,
    pub reveal: Option<EventId>,
    pub cancel: bool,
    pub link: Option<matrix_desktop::SafeWebUrl>,
    pub more: bool,
    /// The calendar button.
    pub calendar: bool,
    /// The reader asks for what is newer than a list opened on a date holds.
    pub newer: bool,
}

fn tab_label(tab: Tab) -> &'static str {
    match tab {
        Tab::Photos => i18n::t("Photos"),
        Tab::Videos => i18n::t("Videos"),
        Tab::Files => i18n::t("Files"),
        Tab::Links => i18n::t("Links"),
    }
}

/// Sender and day under an item.
fn byline(i: &SharedItem, t: &DesignTokens) -> RichText {
    let day = time_fmt::day_label(i.ts);
    RichText::new(format!("{} · {day}", crate::list::clean_single_line(&i.sender_name))).size(crate::metrics::get().secondary).color(rgb(t.secondary))
}

const TABS: [Tab; 4] = [Tab::Photos, Tab::Videos, Tab::Files, Tab::Links];

fn tabs(ui: &mut egui::Ui, current: Tab, widths: [f32; 4], out: &mut Out) {
    for (tab, w) in TABS.into_iter().zip(widths) {
        let on = current == tab;
        // Sized, not `min_size`: a label wider than `w` is cut, it does not push the next tabs out.
        if ui.add_sized([w, crate::mobile::target(crate::metrics::button())], egui::Button::new(egui::RichText::new(tab_label(tab))).truncate().selected(on)).clicked() && !on {
            out.tab = Some(tab);
        }
    }
}

pub fn show(ui: &mut egui::Ui, st: &mut State, pictures: &crate::timeline::Pictures, transfer: Option<(EventId, u64, Option<u64>)>, saved: &std::collections::HashSet<EventId>, cols: usize, t: &DesignTokens) -> Out {
    let mut out = Out::default();
    // One row: the «‹» (no title: the tabs name the page), then the four tabs sharing what is left.
    let mut below = None;
    ui.horizontal(|ui| {
        ui.add_space(4.);
        if crate::icons::button(ui, crate::icons::Icon::CaretLeft, false, i18n::t("Back")).clicked() {
            out.back = true;
        }
        let (calendar, mut edge) = (st.calendar, 4.);
        let room = |ui: &egui::Ui, edge: f32| {
            let after = if calendar { edge + crate::metrics::button() + ui.spacing().item_spacing.x } else { 12. };
            ((ui.available_width() - after - 3. * ui.spacing().item_spacing.x) / 4.).max(0.)
        };
        let names = TABS.map(|tab| crate::list::one_line(ui, tab_label(tab), crate::metrics::get().body, rgb(t.text), f32::INFINITY).size().x.ceil());
        let total: f32 = names.iter().sum();
        // A name longer than its quarter: the air between and inside the tabs goes before their names do.
        let tight = names.iter().any(|n| n + 2. * ui.spacing().button_padding.x > room(ui, edge));
        if tight {
            (ui.spacing_mut().item_spacing.x, ui.spacing_mut().button_padding.x, edge) = (2., 0., 0.);
        }
        let quarter = room(ui, edge);
        if total <= 4. * quarter {
            let widths = if tight { names.map(|n| n + (4. * quarter - total) / 4.) } else { [quarter; 4] };
            tabs(ui, st.tab, widths, &mut out);
        } else {
            below = Some((names, total));
        }
        if st.calendar && crate::icons::button(ui, crate::icons::Icon::CalendarBlank, false, i18n::t("Calendar")).clicked() {
            out.calendar = true;
        }
    });
    // Names too long to sit beside «‹»: the tabs take the whole next row, shared by name length.
    if let Some((names, total)) = below {
        ui.horizontal(|ui| {
            (ui.spacing_mut().item_spacing.x, ui.spacing_mut().button_padding.x) = (2., 0.);
            ui.add_space(4.);
            let free = (ui.available_width() - 4. - 3. * ui.spacing().item_spacing.x).max(0.);
            let widths = names.map(|n| if total <= free { n + (free - total) / 4. } else { n * free / total });
            tabs(ui, st.tab, widths, &mut out);
        });
    }
    ui.add_space(8.);
    st.visible.clear();
    let tab = st.tab;
    // An animated area moves a frame late even for an instant scroll; only the viewer's `reveal` wants the animation.
    let area = egui::ScrollArea::vertical().id_salt(("shared", tab as u8)).auto_shrink(false).animated(st.reveal.is_some()).show(ui, |ui| {
        let offset = ui.clip_rect().top() - ui.cursor().top();
        let scrolled = offset > 8.;
        // A list opened on a date grows upwards only when the reader goes there: asked on arriving near the top, or on pushing up at it.
        let near = offset < ui.clip_rect().height() / 4.;
        let up = ui.input(|i| i.smooth_scroll_delta().y > 0. || i.pointer.is_decidedly_dragging() && i.pointer.delta().y > 0. || i.key_pressed(egui::Key::PageUp) || i.key_pressed(egui::Key::Home));
        let arrived = std::mem::replace(&mut st.below, !near);
        let mut ask_newer = near && (up || arrived);
        ui.add_space(2.);
        let width = ui.available_width();
        // A finger, the wheel or a page key says where to be: nothing is brought back over it.
        if crate::scroll_keys::used(ui.ctx(), st.area) || ui.input(|i| i.pointer.is_decidedly_dragging() || i.smooth_scroll_delta().y != 0.) {
            (st.hold, st.sought) = (None, None);
        }
        // Items came in or left above the first one on screen (news, a refresh): it stays where it was.
        // A list opened on a date keeps its place at the very top too: what arrives there is newer than what was chosen.
        if st.hold.is_none() && (scrolled || st.jump.is_some()) && let Some((id, dy, at)) = &st.top
            && shown(&st.items, tab, &chrono::Local).iter().position(|i| &i.event_id == id).is_some_and(|now| now != *at)
        {
            st.hold = Some((id.clone(), *dy));
        }
        let (mut top, mut held) = (None, None);
        // Held outside `st` while the rows are drawn, so `st` can take notes on them.
        let items = std::mem::take(&mut st.items);
        let shown = shown(&items, tab, &chrono::Local);
        let mut at = 0;
        let month = |i: &SharedItem| time_fmt::month_in(i.ts, &chrono::Local);
        let (now, mut last) = (time_fmt::now_ms(), None);
        match st.newer {
            MoreHits::Loading => {
                ui.vertical_centered(|ui| ui.spinner());
            }
            MoreHits::Failed => out.newer |= retry(ui),
            MoreHits::Available | MoreHits::None => {}
        }
        // Nothing of this tab up to the date: the newer side is all there is to show.
        ask_newer |= st.more == MoreHits::None && !items.iter().any(|i| tab.holds(i.kind));
        if ask_newer && st.newer == MoreHits::Available {
            out.newer = true;
            ui.ctx().request_repaint();
        }
        match st.tab {
            Tab::Photos | Tab::Videos => {
                let s = side(width, cols);
                ui.spacing_mut().item_spacing = Vec2::splat(GAP);
                // A month's last row ends where the month does: the next one starts on a line of its own, under its name.
                for group in shown.chunk_by(|a, b| month(a) == month(b)) {
                    month_row(ui, group[0], &mut last, now, t);
                    for row in group.chunks(cols) {
                        ui.horizontal(|ui| {
                            for i in row {
                                let (rect, _) = ui.allocate_exact_size(Vec2::splat(s), egui::Sense::hover());
                                st.see(ui, rect, &i.event_id, at, &mut top, &mut held);
                                at += 1;
                                if st.reveal.as_ref().is_some_and(|r| r.as_str() == i.event_id) {
                                    ui.scroll_to_rect(rect, Some(egui::Align::Center));
                                    st.lit = st.reveal.take().map(|r| (r, ui.input(|x| x.time) + 0.8));
                                }
                                let left = st.lit.as_ref().filter(|(l, _)| l.as_str() == i.event_id).map(|(_, until)| until - ui.input(|x| x.time));
                                if left.is_some_and(|l| l <= 0.) { st.lit = None; }
                                if !ui.is_rect_visible(rect) {
                                    continue;
                                }
                                let id = EventId::new(&i.event_id);
                                let video = (i.kind == SharedKind::Video).then(|| i.duration_ms.map(matrix_engine::history::duration_label));
                                if crate::media_cards::square_cell(ui, rect, pictures.get(&id), video.as_ref().map(Option::as_deref), &i.event_id, t) {
                                    out.picture = Some((id.clone(), i.kind == SharedKind::Video, picture_name(i)));
                                }
                                // After the cell: a border under the picture shows only at its rounded corners.
                                if let Some(left) = left.filter(|l| *l > 0.) {
                                    ui.painter().rect_stroke(rect, 0., egui::Stroke::new(3., rgb(t.accent)), egui::StrokeKind::Inside);
                                    ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(left));
                                }
                                st.visible.push(id);
                            }
                        });
                    }
                }
            }
            Tab::Files => {
                for (at, &i) in shown.iter().enumerate() {
                    month_row(ui, i, &mut last, now, t);
                    let id = EventId::new(&i.event_id);
                    let start = ui.cursor().min;
                    ui.add_space(6.);
                    ui.horizontal(|ui| {
                        ui.add_space(12.);
                        ui.with_layout(crate::dir::col(), |ui| {
                            ui.set_max_width(ui.available_width() - 12.);
                            let running = transfer.as_ref().filter(|(e, ..)| *e == id).map(|(_, got, total)| (*got, total.or(i.size)));
                            let card = ui.push_id(("file", &i.event_id), |ui| crate::media_cards::file_card(ui, i.size, &i.name, running, None, saved.contains(&id), t)).inner;
                            if card.reveal { out.reveal = Some(id.clone()); }
                            if card.open { out.open = Some((id.clone(), i.name.clone())); }
                            if card.share { out.share = Some((id.clone(), i.name.clone())); }
                            if card.save { out.save = Some((id.clone(), i.name.clone())); }
                            out.cancel |= card.cancel;
                            ui.label(byline(i, t));
                        });
                    });
                    ui.separator();
                    st.see(ui, egui::Rect::from_min_max(start, ui.cursor().min), &i.event_id, at, &mut top, &mut held);
                }
            }
            Tab::Links => {
                for (at, &i) in shown.iter().enumerate() {
                    month_row(ui, i, &mut last, now, t);
                    let url = i.url.as_deref().and_then(matrix_desktop::SafeWebUrl::parse);
                    let row = ui.scope(|ui| {
                        ui.add_space(6.);
                        ui.horizontal(|ui| {
                            ui.add_space(12.);
                            ui.with_layout(crate::dir::col(), |ui| {
                                ui.set_max_width(ui.available_width() - 12.);
                                ui.add(egui::Label::new(crate::list::clean_single_line(&i.name)).truncate());
                                if let Some(u) = i.url.as_deref() {
                                    let link = RichText::new(crate::list::clean_single_line(u)).color(rgb(t.accent));
                                    ui.add(egui::Label::new(if url.is_some() { link.underline() } else { link }).truncate());
                                }
                                ui.label(byline(i, t));
                            });
                        });
                        ui.add_space(6.);
                    }).response;
                    st.see(ui, row.rect, &i.event_id, at, &mut top, &mut held);
                    if let Some(u) = url {
                        let resp = crate::metrics::clickable(ui.interact(row.rect, ui.id().with(("shared-link", &i.event_id)), egui::Sense::click()));
                        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, i.url.as_deref().unwrap_or_default()));
                        if crate::touch_list::tapped(&resp) { out.link = Some(u); }
                    }
                    ui.separator();
                }
            }
        }
        drop(shown);
        st.items = items;
        if let Some((y, at)) = held {
            st.place(ui, y, at, &mut top);
        }
        st.top = top;
        // A held item further back than what is read: older pages until it shows with enough under it, or until what is read is older.
        let past = held.is_none() && match st.sought {
            Some(ts) => st.items.last().is_some_and(|oldest| oldest.ts < ts),
            None => !st.items.is_empty(),
        };
        if past || st.more == MoreHits::None {
            (st.hold, st.sought) = (None, None);
        }
        let seeking = st.hold.is_some();
        // Less than a quarter of a screen of the tab left below the view (not filled yet, or scrolled near the end) starts a round: one pass
        // at a time (`Loading` in between) until the screen is full and `ROUND` more items are in, however many passes find nothing. An
        // error waits for «Retry», the room's start ends it, and a closed panel or another tab draws no more of this one.
        let count = st.items.iter().filter(|i| tab.holds(i.kind)).count();
        let short = ui.cursor().top() < ui.clip_rect().bottom() + ui.clip_rect().height() / 4.;
        if short {
            st.goal.get_or_insert(count + ROUND);
        } else if st.goal.is_some_and(|goal| count >= goal) {
            st.goal = None;
        }
        let auto = st.more == MoreHits::Available && (st.goal.is_some() || seeking);
        if auto {
            out.more = true;
            // The command leaves on the next frame: without one it would wait for an input.
            ui.ctx().request_repaint();
        }
        ui.add_space(8.);
        match if auto { MoreHits::Loading } else { st.more } {
            MoreHits::Loading => {
                ui.vertical_centered(|ui| ui.spinner());
            }
            MoreHits::Failed => out.more |= retry(ui),
            MoreHits::Available => {}
            MoreHits::None if st.newer == MoreHits::None && !st.items.iter().any(|i| tab.holds(i.kind)) => {
                ui.vertical_centered(|ui| ui.label(RichText::new(i18n::t("No results")).color(rgb(t.secondary))));
            }
            MoreHits::None => {}
        }
        ui.add_space(8.);
    });
    st.area = Some(area.id);
    crate::touch_list::after(ui.ctx(), &area);
    out
}

/// «Retry» alone on its line, at the end of the list that did not load.
fn retry(ui: &mut egui::Ui) -> bool {
    ui.vertical_centered(|ui| ui.add(egui::Button::new(i18n::t("Retry")).min_size(Vec2::splat(crate::mobile::target(0.)))).clicked()).inner
}

/// Debug builds, GNOBBI_EGUI_VIEW=shared-months[-empty] (GNOBBI_EGUI_SHARED_TAB=videos|files|links picks the tab): the panel alone over
/// made-up items of four months, one with a single item and one of last year, for screenshots without an account. Photos and Videos answer taps.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    use chrono::{Datelike, Local, Months};
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(state) = view.strip_prefix("shared-months") else { return };
    thread_local!(static DEMO: std::cell::RefCell<Option<(State, crate::timeline::Pictures)>> = const { std::cell::RefCell::new(None) });
    DEMO.with_borrow_mut(|d| {
        let (st, pictures) = d.get_or_insert_with(|| {
            let tab = match matrix_desktop::hooks::var("GNOBBI_EGUI_SHARED_TAB").as_deref() { Ok("videos") => Tab::Videos, Ok("files") => Tab::Files, Ok("links") => Tab::Links, _ => Tab::Photos };
            let mut st = State::new(matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!demo:x") }, tab);
            let (mut items, mut pictures) = (Vec::new(), crate::timeline::Pictures::default());
            const SHADES: [[u8; 12]; 5] = [
                [0x6a, 0x9f, 0xc8, 0xd9, 0xc0, 0x7a, 0x3f, 0x7a, 0x55, 0x2c, 0x4d, 0x3a],
                [0xe8, 0x8a, 0x9a, 0xf2, 0xc2, 0x6b, 0x9a, 0x6a, 0xc8, 0xe8, 0x6a, 0x6a],
                [0xd9, 0xc0, 0x7a, 0xc8, 0x7a, 0x5a, 0x6a, 0x9f, 0xc8, 0x3f, 0x7a, 0x55],
                [0x2f, 0x4f, 0x6f, 0x8f, 0xb8, 0xd8, 0xf0, 0xe0, 0xc0, 0x5f, 0x7f, 0x4f],
                [0x7a, 0x5a, 0xc8, 0xc8, 0x6a, 0x9f, 0x3a, 0x2c, 0x4d, 0xf2, 0xc2, 0x6b],
            ];
            // (months back, items): this month, a month of one item, a fuller one, last year's.
            for (back, count) in if state == "-empty" { vec![] } else { vec![(0, 7), (1, 1), (2, 5), (13, 4)] } {
                let Some(first) = Local::now().date_naive().with_day(1).and_then(|d| d.checked_sub_months(Months::new(back))) else { continue };
                for n in (0..count).rev() {
                    let ts = first.with_day(n + 1).and_then(|d| d.and_hms_opt(12, 0, 0)).and_then(|d| d.and_local_timezone(Local).earliest()).map_or(0, |d| d.timestamp_millis() as u64);
                    let id = format!("$demo-{back}-{n}");
                    let (kind, name, url) = match tab.list() {
                        SharedTab::Media if n % 3 == 1 => (SharedKind::Video, String::new(), None),
                        SharedTab::Media => (SharedKind::Image, String::new(), None),
                        SharedTab::Files => (SharedKind::File, ["Verbale assemblea.pdf", "Preventivo caldaia.pdf", "Orari palestra.xlsx"][n as usize % 3].to_owned(), None),
                        SharedTab::Links => (SharedKind::Link, "Guarda qui".to_owned(), Some(format!("https://example.org/pagina-{back}-{n}"))),
                    };
                    if tab.list() == SharedTab::Media {
                        let shade = &SHADES[(back + n) as usize % SHADES.len()];
                        pictures.insert(EventId::new(&id), ctx.load_texture(&id, egui::ColorImage::from_rgb([2, 2], shade), egui::TextureOptions::LINEAR));
                    }
                    items.push(SharedItem { event_id: id, kind, sender: "@anna:x".into(), sender_name: "Anna".into(), ts, name, size: Some(1_480_000), duration_ms: Some(65_000 + 7_000 * u64::from(n)), url, thread_root: None });
                }
            }
            st.set(SharedState { items, more: MoreHits::None, next: None, jump: None });
            st.calendar = true;
            (st, pictures)
        });
        let (all, safe, single) = (ctx.viewport_rect(), ctx.content_rect(), crate::layout::compact(ctx));
        egui::Area::new(egui::Id::unique("shared-demo")).order(egui::Order::Middle).fixed_pos(all.min).show(ctx, |ui| {
            egui::Painter::new(ctx.clone(), ui.layer_id(), all).rect_filled(all, 0., crate::chat_background(t));
            ui.allocate_rect(all, egui::Sense::hover());
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(safe));
            let mut out = Out::default();
            crate::dir::panel_end("shared-demo").exact_size(if single { safe.width() } else { 420. }).resizable(false).show_separator_line(false).frame(crate::bar(t)).show(&mut ui, |ui| crate::dir::scope(ui, |ui| {
                if single { ui.add_space(4.); }
                out = show(ui, st, pictures, None, &Default::default(), columns(single), t);
            }));
            // The other two tabs are other lists of the engine: only the two views of the media list switch here.
            if let Some(tab) = out.tab.filter(|n| n.list() == st.tab.list()) { st.switch(tab); }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Noon of a day on the machine's clock: its month is the same in every zone the tests may run in.
    fn at(y: i32, m: u32, d: u32) -> u64 {
        use chrono::TimeZone;
        chrono::Local.with_ymd_and_hms(y, m, d, 12, 0, 0).unwrap().timestamp_millis() as u64
    }

    fn dated(id: &str, kind: SharedKind, ts: u64) -> SharedItem {
        SharedItem { ts, ..picture(id, kind) }
    }

    /// The names of the months drawn over `st`, top to bottom, with where each starts. The fixtures are of 2019 and 2020, so every name carries its year.
    fn month_names(st: &mut State) -> Vec<egui::Pos2> {
        let ctx = crate::icons::test_context();
        let mut output = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(360., 700.))), ..Default::default() }, |ui| {
            show(ui, st, &Default::default(), None, &Default::default(), 3, &matrix_desktop::LIGHT);
        });
        output.textures_delta.clear();
        output.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(x) if x.galley.text().contains("2019") || x.galley.text().contains("2020") => Some(x.pos),
            _ => None,
        }).collect()
    }

    #[test]
    fn months_follow_the_local_clock_and_an_item_out_of_turn_joins_its_month() {
        use chrono::{FixedOffset, TimeZone, Utc};
        use SharedKind::{Image, Video};
        let ms = |y, mo, d, h| Utc.with_ymd_and_hms(y, mo, d, h, 30, 0).unwrap().timestamp_millis() as u64;
        let (utc, rome) = (FixedOffset::east_opt(0).unwrap(), FixedOffset::east_opt(3600).unwrap());
        // Newest first, as the engine gives them. «$late» carries a December stamp among November's; «$edge» is 23:30 UTC of 30 November
        // and «$eve» 23:30 UTC of 31 December 2025: both are in the next month on a clock one hour ahead.
        let items = [
            dated("$dec", Image, ms(2026, 12, 5, 10)), dated("$edge", Image, ms(2026, 11, 30, 23)), dated("$nov", Video, ms(2026, 11, 12, 10)), dated("$late", Image, ms(2026, 12, 1, 10)),
            dated("$one", Image, ms(2026, 10, 3, 10)), dated("$eve", Image, ms(2025, 12, 31, 23)), dated("$old", Image, ms(2025, 12, 1, 10)),
        ];
        let groups = |tz: &FixedOffset| {
            shown(&items, Tab::Photos, tz).chunk_by(|a, b| time_fmt::month_in(a.ts, tz) == time_fmt::month_in(b.ts, tz)).map(|g| g.iter().map(|i| i.event_id.clone()).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>()
        };
        // November holds one photo only (its video is on the other tab) and is still a month of its own.
        assert_eq!(groups(&utc), ["$dec $late", "$edge", "$one", "$eve $old"]);
        assert_eq!(groups(&rome), ["$dec $edge $late", "$one", "$eve", "$old"]);
        assert_eq!(shown(&items, Tab::Videos, &utc).len(), 1);
    }

    #[test]
    fn a_month_is_named_once_over_pages_and_refreshes_and_leaves_with_its_last_item() {
        let page = |ids: &[(&str, u64)], more| SharedState { items: ids.iter().map(|(id, ts)| dated(id, SharedKind::Image, *ts)).collect(), more, next: None, jump: None };
        let (march, feb, dec) = (at(2020, 3, 20), at(2020, 2, 10), at(2019, 12, 24));
        let mut st = State::new(scope(), Tab::Photos);
        st.set(page(&[("$m2", march), ("$m1", at(2020, 3, 2)), ("$f1", feb)], MoreHits::Available));
        let names = month_names(&mut st);
        assert_eq!(names.len(), 2, "March and February");
        assert!(names[0].x >= 12. && names[0].x == names[1].x && names[0].y < names[1].y, "{names:?}");
        // The next page completes February and reaches last year: one more name, not two.
        st.set(page(&[("$m2", march), ("$m1", at(2020, 3, 2)), ("$f1", feb), ("$f0", at(2020, 2, 1)), ("$d", dec)], MoreHits::Available));
        assert_eq!(month_names(&mut st).len(), 3);
        // A new picture arrives in the newest window: it joins March.
        st.refresh(page(&[("$m3", at(2020, 3, 28)), ("$m2", march), ("$m1", at(2020, 3, 2))], MoreHits::Available));
        assert_eq!(month_names(&mut st).len(), 3);
        assert_eq!(st.visible.iter().map(|e| e.as_str().to_owned()).collect::<Vec<_>>(), ["$m3", "$m2", "$m1", "$f1", "$f0", "$d"]);
        assert_eq!(st.viewer_items().iter().map(|i| i.id.as_str().to_owned()).collect::<Vec<_>>(), ["$m3", "$m2", "$m1", "$f1", "$f0", "$d"], "the names are no step of the viewer");
        // The only picture of December 2019 is redacted: its name goes with it.
        assert!(st.drop_gone(|id| id == "$d"));
        assert_eq!(month_names(&mut st).len(), 2);
        // Files and links are grouped the same way.
        for tab in [Tab::Files, Tab::Links] {
            let mut st = State::new(scope(), tab);
            st.set(page(&[("$a", march), ("$b", feb), ("$c", feb)], MoreHits::None));
            assert_eq!(month_names(&mut st).len(), 2, "{tab:?}");
        }
    }

    /// Small text and no button-tall line around it, even where `interact_size` is a finger's.
    #[test]
    fn a_month_name_is_small_and_close_to_its_items() {
        let mut st = State::new(scope(), Tab::Photos);
        st.set(SharedState { items: vec![dated("$m", SharedKind::Image, at(2020, 3, 2)), dated("$f", SharedKind::Image, at(2020, 2, 2))], more: MoreHits::None, next: None, jump: None });
        let ctx = crate::icons::test_context();
        let mut output = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(360., 700.))), ..Default::default() }, |ui| {
            ui.spacing_mut().interact_size.y = 44.;
            show(ui, &mut st, &Default::default(), None, &Default::default(), 3, &matrix_desktop::LIGHT);
        });
        output.textures_delta.clear();
        let names: Vec<_> = output.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(x) if x.galley.text().contains("2020") => Some((x.pos.y, x.galley.size().y, x.galley.job.sections[0].format.font_id.size)),
            _ => None,
        }).collect();
        let cells: Vec<_> = output.shapes.iter().map(|s| s.shape.visual_bounding_rect()).filter(|r| r.width() > 100. && (r.width() - r.height()).abs() < 1.).collect();
        assert_eq!(names.len(), 2);
        let m = crate::metrics::get();
        for (top, height, size) in &names {
            assert_eq!(*size, m.secondary);
            let below = cells.iter().map(|c| c.top()).filter(|y| *y > *top).fold(f32::MAX, f32::min) - (top + height);
            assert!(below <= m.gap, "under the name: {below}");
        }
        let first_end = cells.iter().filter(|c| c.top() < names[1].0).map(|c| c.bottom()).fold(0., f32::max);
        let above = names[1].0 - first_end;
        assert!(above >= m.gap && above <= m.gap + 2. * GAP, "above the second name: {above}");
    }

    fn picture(id: &str, kind: SharedKind) -> SharedItem {
        SharedItem { event_id: id.into(), kind, sender: "@a:s".into(), sender_name: "A".into(), ts: 0, name: String::new(), size: None, duration_ms: None, url: None, thread_root: None }
    }

    fn scope() -> matrix_domain::RoomScope {
        matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!r:x") }
    }

    #[test]
    fn files_tab_exposes_the_saved_pdf_in_its_folder() {
        let mut st = State::new(scope(), Tab::Files);
        st.more = MoreHits::None;
        let id = EventId::new("$pdf");
        st.items.push(SharedItem { name: "relazione.pdf".into(), ..picture("$pdf", SharedKind::File) });
        for (label, saved) in [("Save", false), ("Show in folder", true)] {
            let saved_ids = saved.then(|| id.clone()).into_iter().collect();
            let mut out = Out::default();
            crate::media_cards::probe::press(egui::vec2(420., 460.), Some(label), |ui| {
                out = show(ui, &mut st, &Default::default(), None, &saved_ids, 5, &matrix_desktop::LIGHT);
            });
            assert_eq!(out.save, (!saved).then(|| (id.clone(), "relazione.pdf".into())));
            assert_eq!(out.reveal, saved.then(|| id.clone()));
            assert!(out.open.is_none());
        }
    }

    #[test]
    fn head_is_one_row_with_back_and_four_tabs_and_no_title() {
        let mut st = State::new(scope(), Tab::Photos);
        let ctx = crate::icons::test_context();
        let mut rects = vec![];
        let mut out = Out::default();
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(420., 460.))), ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| {
            out = show(ui, &mut st, &Default::default(), None, &Default::default(), 5, &matrix_desktop::LIGHT);
            rects = crate::icons::interactive_rects(ui.ctx(), ui.layer_id());
        });
        output.textures_delta.clear();
        let row: Vec<_> = rects.iter().take(5).collect();
        assert_eq!(row.len(), 5, "back + 4 tabs");
        assert!(row.windows(2).all(|w| w[0].right() <= w[1].left() + 0.5), "left to right, no overlap");
        assert!(row.iter().all(|r| (r.center().y - row[0].center().y).abs() < 1.), "one row");
        assert!(row[0].top() < 12., "no empty band above");
        assert!(!out.back);
    }

    #[test]
    fn head_stays_inside_the_panel_in_every_language() {
        use matrix_desktop::i18n;
        let mut bad = Vec::new();
        for lang in &i18n::LANGUAGES {
            i18n::apply(i18n::Preference::Fixed(lang.code), None);
            for width in [291., 353., 420., 436.] {
                let mut st = State::new(scope(), Tab::Photos);
                st.calendar = true;
                let out = crate::media_cards::probe::bounds(egui::vec2(width, 700.), |ui| { show(ui, &mut st, &Default::default(), None, &Default::default(), 3, &matrix_desktop::LIGHT); });
                // Found by full name: a cut label still reads whole to a screen reader.
                let row = ["Back", "Photos", "Videos", "Files", "Links", "Calendar"].map(|k| out.iter().find(|n| n.0 && n.1 == i18n::t(k)).unwrap_or_else(|| panic!("{} {width}: no «{k}»: {out:?}", lang.code)).2);
                // Names too long for the row of «‹» and the calendar take the next one whole: only there, only on the narrowest phone.
                let below = width < 300. && ["la", "tlh"].contains(&lang.code);
                let lines = if below { vec![vec![row[0], row[5]], row[1..5].to_vec()] } else { vec![row.to_vec()] };
                let fits = lines.iter().all(|l| l[0].left() >= -0.5 && l[l.len() - 1].right() <= width + 0.5
                    && l.windows(2).all(|w| w[0].right() <= w[1].left() + 0.5)
                    && l.iter().all(|r| (r.center().y - l[0].center().y).abs() < 1.));
                if !fits { bad.push(format!("{} {width}: {row:?}", lang.code)); }
            }
        }
        i18n::apply(i18n::Preference::Fixed("en"), None);
        assert!(bad.is_empty(), "{bad:#?}");
    }

    /// Draws the panel for a few frames over `st` (a phone-sized or desktop-sized screen), scrolling to the end first when `scroll`: whether it asked for more.
    fn asks_more(st: &mut State, size: egui::Vec2, cols: usize, scroll: bool) -> bool {
        let pictures = crate::timeline::Pictures::default();
        let ctx = crate::icons::test_context();
        let mut asked = false;
        for step in 0..10 {
            let events = if scroll && step >= 2 { vec![egui::Event::PointerMoved(egui::pos2(100., 100.)), egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0., -5000.), modifiers: Default::default(), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown }] } else { vec![] };
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0., 0.), size)), time: Some(step as f64 * 0.05), events, ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| asked |= show(ui, st, &pictures, None, &Default::default(), cols, &matrix_desktop::LIGHT).more);
            output.textures_delta.clear();
        }
        asked
    }

    /// A restore still waiting for older pages, then the reader moves with `act`: the first item on screen before and after the page lands.
    fn restore_then(act: Vec<egui::Event>) -> (usize, usize) {
        let ctx = crate::icons::test_context();
        crate::scroll_keys::install(&ctx);
        let mut st = State::new(scope(), Tab::Photos);
        st.set(held(100));
        st.restore("$e150", Some(0));
        let pictures = crate::timeline::Pictures::default();
        let mut step = 0;
        let mut frames = |st: &mut State, mut events: Vec<egui::Event>| {
            for _ in 0..6 {
                step += 1;
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420., 800.))), time: Some(f64::from(step) * 0.05), events: std::mem::take(&mut events), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| { show(ui, st, &pictures, None, &Default::default(), 5, &matrix_desktop::LIGHT); });
                out.textures_delta.clear();
            }
        };
        frames(&mut st, vec![]);
        frames(&mut st, act);
        let before = st.top.as_ref().map_or(0, |t| t.2);
        st.set(SharedState { more: MoreHits::None, ..held(300) });
        frames(&mut st, vec![]);
        (before, st.top.as_ref().map_or(0, |t| t.2))
    }

    #[test]
    fn the_wheel_cancels_a_pending_restore() {
        let wheel = egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0., -300.), modifiers: Default::default(), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown };
        let (before, after) = restore_then(vec![egui::Event::PointerMoved(egui::pos2(100., 300.)), wheel]);
        assert!(before > 0, "the wheel moved");
        assert_eq!(after, before, "the page that lands does not pull the view away");
    }

    #[test]
    fn a_scroll_key_cancels_a_pending_restore_like_the_wheel() {
        let key = |pressed| egui::Event::Key { key: egui::Key::PageDown, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        let (before, after) = restore_then(vec![key(true), key(false)]);
        assert!(before > 0, "PageDown moved");
        assert_eq!(after, before, "the page that lands does not pull the view away");
    }

    fn held(n: usize) -> SharedState {
        SharedState { items: (0..n).map(|i| picture(&format!("$e{i}"), SharedKind::Image)).collect(), more: MoreHits::Available, next: None, jump: None }
    }

    #[test]
    fn a_list_from_the_cache_asks_only_while_the_screen_is_not_full() {
        for (size, cols) in [(egui::vec2(436., 900.), 3), (egui::vec2(420., 800.), 5)] {
            let mut st = State::new(scope(), Tab::Photos);
            st.set(held(60));
            assert!(!asks_more(&mut st, size, cols, false), "a full screen asked for a pass");
            assert!(asks_more(&mut st, size, cols, true), "scrolled to the end, the next pass is asked for");
            st.set(held(3));
            assert!(asks_more(&mut st, size, cols, false), "three pictures leave the screen empty");
            st.switch(Tab::Videos);
            assert!(asks_more(&mut st, size, cols, false), "no video held: the tab looks for them");
        }
    }

    /// Every tap on a grid of points over the panel in turn (a fresh frame sequence each): what the panel reported for each.
    fn taps(st: &mut State, cols: usize) -> Vec<Out> {
        use eframe::egui::{Event, Modifiers, PointerButton};
        let pictures = crate::timeline::Pictures::default();
        let mut found = Vec::new();
        for (x, y) in [60., 180., 300.].into_iter().flat_map(|x| (0..700).step_by(8).map(move |y| (x, y))) {
            let ctx = crate::icons::test_context();
            let pos = egui::pos2(x, y as f32);
            let mut last = Out::default();
            for step in 0..4 {
                let events = match step {
                    2 => vec![Event::PointerMoved(pos), Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }],
                    3 => vec![Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }],
                    _ => vec![],
                };
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(360., 700.))), events, ..Default::default() };
                let mut output = ctx.run_ui(input, |ui| {
                    let out = show(ui, st, &pictures, None, &Default::default(), cols, &matrix_desktop::LIGHT);
                    if out.picture.is_some() || out.link.is_some() || out.tab.is_some() || out.back || out.more { last = out; }
                });
                output.textures_delta.clear();
            }
            found.push(last);
        }
        found
    }

    /// The «File» tab with one file, one of its icons pressed: what the panel reported.
    fn files_pressed(running: Option<(EventId, u64, Option<u64>)>, label: &str) -> (Out, Vec<String>) {
        let mut st = State::new(scope(), Tab::Files);
        let mut file = picture("$f", SharedKind::File);
        (file.name, file.size) = ("a.pdf".into(), Some(1 << 20));
        st.set(SharedState { items: vec![file], more: MoreHits::None, next: None, jump: None });
        let (pictures, mut out) = (crate::timeline::Pictures::default(), Out::default());
        let (_, tip) = crate::media_cards::probe::press(egui::vec2(360., 700.), Some(label), |ui| {
            let o = show(ui, &mut st, &pictures, running.clone(), &Default::default(), 3, &matrix_desktop::LIGHT);
            (out.open, out.save, out.cancel) = (o.open.or(out.open.take()), o.save.or(out.save.take()), out.cancel | o.cancel);
        });
        (out, tip)
    }

    #[test]
    fn the_file_tab_icons_reach_the_same_handlers_as_before() {
        use matrix_desktop::i18n;
        let id = EventId::new("$f");
        let (out, tip) = files_pressed(None, i18n::t("Open"));
        assert_eq!((out.open, out.save, out.cancel), (Some((id.clone(), "a.pdf".into())), None, false));
        assert_eq!(tip, [i18n::t("Open")]);
        let (out, tip) = files_pressed(None, i18n::t("Save"));
        assert_eq!((out.open, out.save, out.cancel), (None, Some((id.clone(), "a.pdf".into())), false));
        assert_eq!(tip, [i18n::t("Save")]);
        let (out, tip) = files_pressed(Some((id, 10, Some(100))), i18n::t("Cancel"));
        assert_eq!((out.open, out.save, out.cancel), (None, None, true));
        assert_eq!(tip, [i18n::t("Cancel")]);
    }

    #[test]
    fn a_tap_on_a_cell_opens_that_picture_and_a_tap_on_a_link_opens_the_link() {
        let mut st = State::new(scope(), Tab::Photos);
        let mut clip = picture("$clip", SharedKind::Video);
        clip.duration_ms = Some(65_000);
        st.set(SharedState { items: vec![picture("$a", SharedKind::Image), clip, picture("$b", SharedKind::Image)], more: MoreHits::None, next: None, jump: None });
        for (tab, want) in [(Tab::Photos, vec![("$a", false), ("$b", false)]), (Tab::Videos, vec![("$clip", true)])] {
            st.tab = tab;
            let opened: Vec<_> = taps(&mut st, 3).into_iter().filter_map(|o| o.picture).collect();
            assert_eq!(opened.iter().map(|(id, video, _)| (id.as_str(), *video)).collect::<std::collections::BTreeSet<_>>(), want.iter().copied().collect(), "{tab:?}");
            // What is on screen is what the thumbnails are asked for first.
            assert_eq!(st.visible.len(), want.len(), "{tab:?}");
        }

        let mut st = State::new(scope(), Tab::Links);
        let mut link = picture("$l", SharedKind::Link);
        (link.name, link.url) = ("guarda https://example.org/x".into(), Some("https://example.org/x".into()));
        st.set(SharedState { items: vec![link], more: MoreHits::None, next: None, jump: None });
        let urls: Vec<_> = taps(&mut st, 3).into_iter().filter_map(|o| o.link).collect();
        assert!(!urls.is_empty() && urls.iter().all(|u| u.as_str() == "https://example.org/x"));
    }

    #[test]
    fn the_grid_fills_the_width_with_square_cells() {
        for cols in [3, 5] {
            let s = side(390., cols);
            assert!(s * cols as f32 + GAP * (cols as f32 - 1.) <= 390.);
            assert!(s * cols as f32 + GAP * (cols as f32 - 1.) > 390. - cols as f32);
        }
        assert_eq!((columns(true), columns(false)), (3, 5));
    }

    #[test]
    fn a_failed_tile_offers_retry_and_the_press_does_not_open_the_picture() {
        let mut st = State::new(scope(), Tab::Photos);
        st.set(SharedState { items: vec![picture("$a", SharedKind::Image)], more: MoreHits::None, next: None, jump: None });
        let (mut opened, mut retried) = (false, Vec::new());
        crate::media_cards::probe::press(egui::vec2(360., 700.), Some(i18n::t("Retry")), |ui| {
            crate::media_cards::set_failed(ui.ctx(), ["$a".to_owned()].into());
            opened |= show(ui, &mut st, &Default::default(), None, &Default::default(), 3, &matrix_desktop::LIGHT).picture.is_some();
            retried.extend(crate::media_cards::take_retries(ui.ctx()));
        });
        assert_eq!((retried, opened), (vec!["$a".to_owned()], false));
    }

    #[test]
    fn a_cell_whose_media_is_gone_leaves_the_grid_and_the_others_keep_their_order() {
        let mut st = State::new(scope(), Tab::Photos);
        st.set(SharedState { items: ["$a", "$b", "$c", "$d"].map(|id| picture(id, SharedKind::Image)).into(), more: MoreHits::None, next: None, jump: None });
        let drawn = |st: &mut State| {
            crate::media_cards::probe::press(egui::vec2(360., 700.), None, |ui| { show(ui, st, &Default::default(), None, &Default::default(), 3, &matrix_desktop::LIGHT); });
            st.visible.iter().map(|e| e.as_str().to_owned()).collect::<Vec<_>>()
        };
        assert_eq!(drawn(&mut st), ["$a", "$b", "$c", "$d"]);
        assert!(!st.drop_gone(|id| id == "$x"), "nothing gone, nothing moves");
        assert!(st.drop_gone(|id| id == "$b"));
        assert_eq!(drawn(&mut st), ["$a", "$c", "$d"]);
        assert_eq!(st.viewer_items().iter().map(|i| i.id.as_str().to_owned()).collect::<Vec<_>>(), ["$a", "$c", "$d"]);
    }

    #[test]
    fn the_viewer_steps_only_through_the_tab_it_was_opened_from() {
        let mut st = State::new(scope(), Tab::Photos);
        st.set(SharedState { items: vec![picture("$new", SharedKind::Image), picture("$clip", SharedKind::Video), picture("$old", SharedKind::Image), picture("$clip2", SharedKind::Video)], more: MoreHits::None, next: None, jump: None });
        let ids = |st: &State| st.viewer_items().iter().map(|i| (i.id.as_str().to_owned(), i.video)).collect::<Vec<_>>();
        assert_eq!(ids(&st), [("$new".into(), false), ("$old".into(), false)]);
        assert_eq!(st.viewer_items()[0].name, i18n::t("image"));
        st.tab = Tab::Videos;
        assert_eq!(ids(&st), [("$clip".into(), true), ("$clip2".into(), true)]);
    }

    #[test]
    fn a_tab_with_nothing_of_its_kind_says_no_results() {
        for (tab, held) in [(Tab::Videos, SharedKind::Image), (Tab::Photos, SharedKind::Video)] {
            let mut st = State::new(scope(), tab);
            st.set(SharedState { items: vec![picture("$a", held)], more: MoreHits::None, next: None, jump: None });
            let ctx = crate::icons::test_context();
            let mut output = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(436., 700.))), ..Default::default() }, |ui| {
                show(ui, &mut st, &Default::default(), None, &Default::default(), 3, &matrix_desktop::LIGHT);
            });
            output.textures_delta.clear();
            let said = output.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(x) if x.galley.text() == i18n::t("No results")));
            assert!(said && st.visible.is_empty(), "{tab:?}");
        }
    }

    #[test]
    fn the_export_icon_of_a_file_in_the_panel_reports_the_share() {
        crate::mobile::FORCE_TOUCH.set(true);
        let mut st = State::new(scope(), Tab::Files);
        let mut file = picture("$f", SharedKind::File);
        (file.name, file.size) = ("relazione.pdf".into(), Some(1 << 20));
        st.set(SharedState { items: vec![file], more: MoreHits::None, next: None, jump: None });
        let (pictures, mut out) = (crate::timeline::Pictures::default(), Out::default());
        let tapped = crate::media_cards::probe::tap_export(egui::vec2(360., 700.), |ui| {
            let o = show(ui, &mut st, &pictures, None, &Default::default(), 3, &matrix_desktop::LIGHT);
            (out.share, out.open) = (o.share.or(out.share.take()), o.open.or(out.open.take()));
        });
        crate::mobile::FORCE_TOUCH.set(false);
        assert!(tapped, "the Export icon is painted");
        assert_eq!(out.share, Some((EventId::new("$f"), "relazione.pdf".into())));
        assert!(out.open.is_none());
    }

    /// The panel drawn over `st` for some frames, the events of each given by `input`; what it asked for.
    fn frames(ctx: &egui::Context, st: &mut State, clock: &mut u32, count: u32, mut input: impl FnMut(u32) -> Vec<egui::Event>) -> (bool, bool) {
        let pictures = crate::timeline::Pictures::default();
        let (mut more, mut newer) = (false, false);
        for step in 0..count {
            *clock += 1;
            let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420., 800.))), time: Some(f64::from(*clock) * 0.05), events: input(step), ..Default::default() };
            let mut output = ctx.run_ui(raw, |ui| {
                let out = show(ui, st, &pictures, None, &Default::default(), 5, &matrix_desktop::LIGHT);
                (more, newer) = (more | out.more, newer | out.newer);
            });
            output.textures_delta.clear();
        }
        (more, newer)
    }

    fn wheel(dy: f32) -> Vec<egui::Event> {
        vec![egui::Event::PointerMoved(egui::pos2(100., 300.)), egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0., dy), modifiers: Default::default(), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown }]
    }

    fn landed(n: usize) -> State {
        let mut st = State::new(scope(), Tab::Photos);
        (st.jump, st.newer) = (Some(1), MoreHits::Available);
        st.set(SharedState { items: held(n).items, more: MoreHits::Available, next: None, jump: Some(matrix_engine::operations::SharedJump { before_ms: 1, newer: Some("t".into()), newer_more: MoreHits::Available, anchor: None }) });
        st
    }

    #[test]
    fn newer_items_are_asked_only_when_the_reader_goes_up_at_the_top() {
        let ctx = crate::icons::test_context();
        let (mut st, mut clock) = (landed(100), 0);
        assert!(!frames(&ctx, &mut st, &mut clock, 8, |_| vec![]).1, "landing on the day asks for nothing newer");
        assert!(!frames(&ctx, &mut st, &mut clock, 8, |i| if i == 0 { wheel(-300.) } else { vec![] }).1, "going to older items");
        assert!(frames(&ctx, &mut st, &mut clock, 30, |i| if i == 0 { wheel(5000.) } else { vec![] }).1, "back at the top");
        let mut st = landed(100);
        assert!(frames(&crate::icons::test_context(), &mut st, &mut 0, 8, |i| if i == 3 { wheel(200.) } else { vec![] }).1, "already at the top, the wheel says up");
    }

    #[test]
    fn newer_items_that_arrive_leave_the_view_where_it_was() {
        let ctx = crate::icons::test_context();
        let (mut st, mut clock) = (landed(100), 0);
        frames(&ctx, &mut st, &mut clock, 4, |_| vec![]);
        let (first, dy, _) = st.top.clone().unwrap();
        assert_eq!(first, "$e0");
        let mut items: Vec<_> = (0..50).map(|i| picture(&format!("$n{i}"), SharedKind::Image)).collect();
        items.extend(held(100).items);
        st.set(SharedState { items, more: MoreHits::Available, next: None, jump: Some(matrix_engine::operations::SharedJump { before_ms: 1, newer: None, newer_more: MoreHits::None, anchor: None }) });
        frames(&ctx, &mut st, &mut clock, 6, |_| vec![]);
        // Ten rows went in above: the first one on screen is now the last of them, a cell above where «$e0» stays.
        let (id, now, at) = st.top.clone().unwrap();
        assert_eq!((id.as_str(), at), ("$n45", 45));
        assert!((now + side(420., 5) + GAP - dy).abs() < 1., "{now} against {dy}");
    }

    #[test]
    fn a_tab_with_nothing_up_to_the_date_looks_among_the_newer_ones_by_itself() {
        let mut st = landed(0);
        st.more = MoreHits::None;
        assert!(frames(&crate::icons::test_context(), &mut st, &mut 0, 4, |_| vec![]).1);
    }

    #[test]
    fn the_tab_names_stay_whole_on_the_narrowest_phone_in_every_language() {
        use matrix_desktop::i18n::{self, Preference};
        crate::mobile::FORCE_TOUCH.set(true);
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let mut cut = Vec::new();
        for language in i18n::LANGUAGES.iter().filter(|l| l.available()) {
            i18n::apply(Preference::Fixed(language.code), None);
            for calendar in [false, true] {
                let mut st = State::new(scope(), Tab::Photos);
                st.calendar = calendar;
                // A 436 pt phone at zoom 150.
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(291., 600.))), ..Default::default() };
                let mut output = ctx.run_ui(input, |ui| {
                    show(ui, &mut st, &Default::default(), None, &Default::default(), 3, &matrix_desktop::LIGHT);
                });
                output.textures_delta.clear();
                for tab in [Tab::Photos, Tab::Videos, Tab::Files, Tab::Links] {
                    let whole = output.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(x) if x.galley.text() == tab_label(tab) && !x.galley.elided && x.pos.x + x.galley.rect.left() >= 0. && x.pos.x + x.galley.rect.right() <= 291.));
                    if !whole {
                        cut.push(format!("{} {tab:?} calendar {calendar}", language.code));
                    }
                }
            }
        }
        i18n::apply(Preference::Fixed("en"), None);
        crate::mobile::FORCE_TOUCH.set(false);
        assert!(cut.is_empty(), "cut: {cut:?}");
    }

    #[test]
    fn the_calendar_button_is_on_the_tabs_row_only_when_the_server_can() {
        for (can, label) in [(false, None), (true, Some("Calendar"))] {
            let mut st = State::new(scope(), Tab::Files);
            st.calendar = can;
            let mut pressed = false;
            let (buttons, _) = crate::media_cards::probe::press(egui::vec2(436., 700.), label, |ui| {
                pressed |= show(ui, &mut st, &Default::default(), None, &Default::default(), 3, &matrix_desktop::LIGHT).calendar;
            });
            assert_eq!((buttons.iter().any(|b| b == i18n::t("Calendar")), pressed), (can, can), "{buttons:?}");
        }
    }
}
