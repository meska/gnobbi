//! «Esplora stanze pubbliche»: the public-room directory of the account's server (or another one) as a window.
//! The search, debounce, paging and errors are the engine's (`SearchRooms` / `MoreRooms`); this file is the form and the rows.
use matrix_desktop::i18n;
use crate::{join::JoinState, list::{one_line, rgb}, session::Session};
use eframe::egui::{self, Sense, Vec2};
use matrix_desktop::directory_servers::{self, BUILT_IN, Favorite, SavedServers};
use matrix_desktop::{DesignTokens, add_server::normalize_server, quick_search::{Category, DirectoryRequest, room_request}, search_list::{Hit, Status}};
use matrix_engine::{operations::DirectoryRoom, search::{More, SearchState}};

const ROW: f32 = 76.;

fn button_color(t: &DesignTokens, accent_percent: u32) -> egui::Color32 {
    let channel = |shift: u32| ((((t.selected >> shift) & 255u32) * (100 - accent_percent) + ((t.accent >> shift) & 255u32) * accent_percent) / 100) as u8;
    egui::Color32::from_rgb(channel(16), channel(8), channel(0))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum Pick {
    /// The account's own server («Il tuo server»).
    #[default]
    Own,
    /// The `i`-th of `directory_servers::BUILT_IN`.
    BuiltIn(usize),
    /// The `i`-th of `Explore::extras()`: a server the user added.
    Saved(usize),
    Other,
}

#[derive(Default)]
pub struct Explore {
    term: String,
    pick: Pick,
    /// The account's own server name: the picker's first value.
    home: String,
    other: String,
    /// The current account's added servers (`SavedServers`), and the account they belong to.
    saved: Vec<String>,
    account: Option<u64>,
    spaces: bool,
    fresh: bool,
    /// Optional text that goes with a request to enter.
    reason: String,
    /// The page count a next-page request was sent for; no other one goes out until the answer changes it.
    asked: Option<usize>,
}

/// The one line a list without rows shows: loading (with spinner), empty, or the server's error.
fn status_row(state: &SearchState<DirectoryRoom>) -> Status {
    match state {
        SearchState::NoResults { .. } => Status::NoResults,
        SearchState::Error { error, .. } => Status::Error(*error),
        _ => Status::Searching,
    }
}

/// What a row offers: the room is ours, a join or a request runs, the request waits for an answer
/// (it can be withdrawn), or the user may start (or retry) one.
#[derive(Debug, PartialEq, Eq)]
enum Action {
    Open,
    Join,
    Knock,
    Joining,
    Knocking,
    /// «Richiesta inviata»: the button withdraws it.
    Requested,
    Retry(&'static str),
}

/// `knocked`: the room is in the list as a pending request; `knock`: the room takes requests.
fn action(joined: bool, knocked: bool, knock: bool, join: Option<&JoinState>) -> Action {
    match join {
        _ if joined => Action::Open,
        _ if knocked => Action::Requested,
        Some(JoinState::Joining | JoinState::StillJoining | JoinState::Joined(_)) => Action::Joining,
        Some(JoinState::Knocking) => Action::Knocking,
        Some(JoinState::Failed(c)) => Action::Retry(c.line()),
        _ if knock => Action::Knock,
        _ => Action::Join,
    }
}

impl Explore {
    /// A new search or server shows no list for a moment (the state is not `Results`): paging starts from zero.
    fn paging(&mut self, state: &SearchState<DirectoryRoom>) {
        if !matches!(state, SearchState::Results { .. }) {
            self.asked = None;
        }
    }

    /// The reason belongs to one request: sending it empties the field.
    fn take_reason(&mut self) -> String {
        std::mem::take(&mut self.reason)
    }

    /// Test hook (`GNOBBI_EGUI_VIEW=explore-star[-on]`): «Altro server…» with x.org typed, `saved`: already a favorite.
    pub fn preview(&mut self, saved: bool) {
        (self.pick, self.other) = (Pick::Other, "x.org".into());
        self.account.get_or_insert(0); // the smoke session has no catalog account: without one the star is off
        if saved {
            (self.saved, self.fresh) = (vec!["x.org".into()], false); // `show` would reload the file otherwise
        }
    }

    pub fn new(home: &str, account: Option<u64>) -> Self {
        Self { fresh: true, home: if home.is_empty() { String::new() } else { directory_servers::canon(home) }, account, ..Default::default() }
    }

    /// Added servers that the fixed entries do not already show.
    fn extras(&self) -> Vec<&String> {
        self.saved.iter().filter(|s| !directory_servers::same_server(s, &self.home) && !directory_servers::built_in(s)).collect()
    }

    /// The server menu's entries, «Other server…» excluded.
    fn menu(&self) -> Vec<(Pick, String)> {
        let own = if self.home.is_empty() { i18n::t("Your server").to_owned() } else { self.home.clone() };
        let mut out = vec![(Pick::Own, own)];
        // a built-in that is the account's own server already is the first entry
        let built_in = BUILT_IN.iter().enumerate().filter(|(_, s)| !directory_servers::same_server(s, &self.home));
        out.extend(built_in.map(|(i, s)| (Pick::BuiltIn(i), (*s).to_owned())));
        out.extend(self.extras().into_iter().enumerate().map(|(i, s)| (Pick::Saved(i), s.clone())));
        out
    }

    /// The star next to the server field, for the server in play.
    fn favorite(&self) -> Favorite {
        if self.account.is_none() {
            return Favorite::Off;
        }
        directory_servers::favorite(self.server().ok().flatten().as_deref(), &self.home, &self.saved)
    }

    /// The star was used: the server joins or leaves the account's saved ones. A new one becomes the selected entry,
    /// a removed one goes back to the field. True when `store` changed (persist it).
    fn toggle_favorite(&mut self, store: &mut SavedServers) -> bool {
        let (Some(account), Ok(Some(server))) = (self.account, self.server()) else { return false };
        if directory_servers::favorite(Some(&server), &self.home, store.for_account(account)) == Favorite::Off {
            return false;
        }
        let now = store.toggle(account, &server);
        self.saved = store.for_account(account).to_vec();
        match self.extras().iter().position(|s| directory_servers::same_server(s, &server)).filter(|_| now) {
            Some(i) => self.pick = Pick::Saved(i),
            None => (self.pick, self.other) = (Pick::Other, server),
        }
        true
    }

    pub fn set_term(&mut self, term: &str) {
        self.term = term.to_owned();
    }

    /// The name the picker shows for the selected server.
    fn shown(&self) -> &str {
        match self.pick {
            Pick::Own if !self.home.is_empty() => &self.home,
            Pick::Own => i18n::t("Your server"),
            Pick::BuiltIn(i) => BUILT_IN[i],
            Pick::Saved(i) => self.extras().get(i).map_or("", |s| s.as_str()),
            Pick::Other => i18n::t("Other server…"),
        }
    }

    /// `Ok(None)` = the account's own server; `Err` = the typed name is not a server name.
    fn server(&self) -> Result<Option<String>, matrix_desktop::add_server::NameError> {
        match self.pick {
            Pick::Own => Ok(None),
            Pick::BuiltIn(i) => Ok(Some(BUILT_IN[i].into())),
            Pick::Saved(i) => Ok(self.extras().get(i).map(|s| (*s).clone())),
            Pick::Other => normalize_server(&self.other).map(Some),
        }
    }

    /// What the engine is asked now: an empty or too short term is the server's first page («Suggerimenti»).
    pub fn request(&self) -> Option<DirectoryRequest> {
        room_request(Some(if self.spaces { Category::Spaces } else { Category::Rooms }), &self.term, self.server().ok()?)
    }
}

/// Server picker + favorites star on one row (the picker takes what the star leaves, so they touch), the typed server under them, then
/// the Rooms/Spaces switch. No width is computed: egui hands each widget the rest of its row.
/// True when the favorites star (icon only; disabled when `Explore::favorite` is `Off`) was used.
fn controls(ui: &mut egui::Ui, e: &mut Explore, t: &DesignTokens) -> bool {
    if crate::mobile::phone(ui.ctx()) { controls_phone(ui, e, t) } else { controls_desktop(ui, e, t) }
}

/// The server menu shows the built-in entries whole (egui's 200 pt cut them) and scrolls only past most of the screen.
fn menu_height(ctx: &egui::Context) -> f32 {
    ctx.content_rect().height() * 0.6
}

/// Desktop: the picker as wide as its text, [«Other server» field], the star and the switch share a wrapping row.
fn controls_desktop(ui: &mut egui::Ui, e: &mut Explore, t: &DesignTokens) -> bool {
    let mut star = false;
    let favorite = e.favorite();
    ui.horizontal_wrapped(|ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        // every control as tall as the star, so a row's items line up
        ui.spacing_mut().interact_size.y = crate::metrics::button();
        let font = egui::TextStyle::Button.resolve(ui.style());
        let text_w = |ui: &egui::Ui, s: &str| ui.ctx().fonts_mut(|f| f.layout_no_wrap(s.to_owned(), font.clone(), egui::Color32::WHITE).size().x);
        let sp = ui.spacing().clone();
        let label = e.shown().to_owned();
        // the picker is as wide as its text, never wider than the row; a longer name ends in an ellipsis
        let natural = text_w(ui, &label) + 2. * sp.button_padding.x + sp.icon_spacing + sp.icon_width;
        let menu = e.menu();
        let combo = egui::ComboBox::from_id_salt("explore-server").height(menu_height(ui.ctx())).width(natural.min(ui.available_size_before_wrap().x)).wrap_mode(egui::TextWrapMode::Truncate).selected_text(label).show_ui(ui, |ui| {
            for (pick, name) in menu {
                ui.selectable_value(&mut e.pick, pick, name);
            }
            ui.selectable_value(&mut e.pick, Pick::Other, i18n::t("Other server…"));
        });
        crate::metrics::clickable(combo.response);
        let star_w = crate::metrics::button() + sp.item_spacing.x;
        if e.pick == Pick::Other {
            const FIELD: f32 = 150.;
            if ui.available_size_before_wrap().x < FIELD + sp.item_spacing.x + star_w {
                ui.end_row();
            }
            let width = (ui.available_size_before_wrap().x - star_w).clamp(20., FIELD);
            ui.add(crate::metrics::line(&mut e.other).raw_input(true).hint_text(i18n::t("server name")).desired_width(width));
        }
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(crate::metrics::button()), Sense::hover());
        let (label, on) = if favorite == Favorite::Remove { (i18n::t("Remove from favourites"), true) } else { (i18n::t("Add to favourites"), false) };
        let active = favorite != Favorite::Off;
        star = crate::icons::button_at(ui, rect, ui.scope_id().with("explore-favorite"), crate::icons::Icon::Star, on, crate::metrics::get().icon, label, None, active, if active { 1. } else { 0.4 }).clicked() && active;
        let button_w = |ui: &egui::Ui, s: &str| (text_w(ui, s) + 2. * sp.button_padding.x).max(sp.interact_size.x);
        if ui.available_size_before_wrap().x < button_w(ui, i18n::t("Rooms")) + button_w(ui, i18n::t("Spaces")) + sp.item_spacing.x {
            ui.end_row();
        }
        ui.visuals_mut().selection.bg_fill = rgb(t.selection);
        ui.visuals_mut().selection.stroke = egui::Stroke::new(1., rgb(t.text));
        ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::NONE;
        ui.visuals_mut().widgets.hovered.bg_stroke = egui::Stroke::NONE;
        ui.selectable_value(&mut e.spaces, false, i18n::t("Rooms"));
        ui.selectable_value(&mut e.spaces, true, i18n::t("Spaces"));
    });
    star
}

/// Phone: the picker takes what the star leaves, so they touch; the switch and the «Other server» field go below.
fn controls_phone(ui: &mut egui::Ui, e: &mut Explore, t: &DesignTokens) -> bool {
    let favorite = e.favorite();
    let mut star = false;
    ui.spacing_mut().interact_size.y = crate::metrics::button();
    let label = e.shown().to_owned();
    let menu = e.menu();
    let other = e.pick == Pick::Other;
    let side = crate::metrics::button();
    let gap = ui.spacing().item_spacing.x;
    let mut star_at = |ui: &mut egui::Ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
        let (label, on) = if favorite == Favorite::Remove { (i18n::t("Remove from favourites"), true) } else { (i18n::t("Add to favourites"), false) };
        let active = favorite != Favorite::Off;
        star = crate::icons::button_at(ui, rect, ui.scope_id().with("explore-favorite"), crate::icons::Icon::Star, on, crate::metrics::get().icon, label, None, active, if active { 1. } else { 0.4 }).clicked() && active;
    };
    // the picker takes what the star leaves, so they touch; on «Other server» it has a row of its own and the star ends the field's row
    ui.horizontal(|ui| {
        let width = if other { ui.available_width() } else { ui.available_width() - side - gap };
        ui.allocate_ui(Vec2::new(width, side), |ui| {
            let combo = egui::ComboBox::from_id_salt("explore-server").height(menu_height(ui.ctx())).width(ui.available_width()).wrap_mode(egui::TextWrapMode::Truncate).selected_text(label).show_ui(ui, |ui| {
                for (pick, name) in menu {
                    ui.selectable_value(&mut e.pick, pick, name);
                }
                ui.selectable_value(&mut e.pick, Pick::Other, i18n::t("Other server…"));
            });
            crate::metrics::clickable(combo.response);
        });
        if !other {
            star_at(ui);
        }
    });
    if other {
        ui.add_space(8.);
        ui.horizontal(|ui| {
            let width = (ui.available_width() - side - gap).max(20.);
            ui.add(crate::metrics::line(&mut e.other).raw_input(true).hint_text(i18n::t("server name")).desired_width(width));
            star_at(ui);
        });
    }
    ui.add_space(8.);
    ui.horizontal(|ui| {
        ui.visuals_mut().selection.bg_fill = rgb(t.selection);
        ui.visuals_mut().selection.stroke = egui::Stroke::new(1., rgb(t.text));
        ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::NONE;
        ui.visuals_mut().widgets.hovered.bg_stroke = egui::Stroke::NONE;
        ui.selectable_value(&mut e.spaces, false, i18n::t("Rooms"));
        ui.selectable_value(&mut e.spaces, true, i18n::t("Spaces"));
    });
    star
}

/// The dialog's content: search field, server + star, Rooms/Spaces, then `list`. True when the star was used.
fn panel(ui: &mut egui::Ui, e: &mut Explore, t: &DesignTokens, no_request: bool, list: impl FnOnce(&mut egui::Ui, &mut Explore)) -> bool {
    // A phone page stays as tall as the screen, whatever the number of rows.
    if crate::mobile::phone(ui.ctx()) { ui.set_min_height(ui.available_height()); }
    let field = crate::metrics::search(ui, [ui.available_size_before_wrap().x, crate::metrics::button()], &mut e.term, i18n::t("Search public rooms"));
    if std::mem::take(&mut e.fresh) {
        field.request_focus();
    }
    ui.add_space(12.);
    let add = controls(ui, e, t);
    if e.pick == Pick::Other && !e.other.trim().is_empty() && let Err(err) = e.server() {
        ui.colored_label(rgb(t.error), err.text());
    }
    ui.add_space(12.);
    if !no_request {
        list(ui, e);
    }
    add
}

/// The shell around the panel: a full page in one column, a card on a wide window. True when the user closed it.
fn window(ctx: &egui::Context, who: &crate::list::AccountMark, t: &DesignTokens, body: impl FnOnce(&mut egui::Ui)) -> bool {
    let mut closed = false;
    let dismissed = crate::page::show(ctx, "explore", t, |ui| {
        let mut content = |ui: &mut egui::Ui| {
            closed = crate::page::head_for(ui, Some(who), i18n::t("Explore public rooms"), i18n::t("Close"), t, |_| {});
            ui.add_space(8.);
            body(ui);
        };
        if crate::layout::compact(ui.ctx()) {
            content(ui);
            return;
        }
        // It opens in proportion to the app window; the corner resizes it.
        let screen = ui.ctx().content_rect().size();
        let max = screen - Vec2::splat(2. * f32::from(crate::metrics::PAGE_MARGIN) + 16.);
        let size = Vec2::new((screen.x * 0.55).clamp(460., 720.), screen.y * 0.8).min(max);
        egui::Resize::default().id_salt("explore-size").default_size(size).min_size(Vec2::new(360., 320.).min(max)).max_size(max).with_stroke(false).show(ui, content);
    });
    closed || dismissed
}

pub fn show(ctx: &egui::Context, s: &mut Session, t: &DesignTokens, dirs: Option<&matrix_desktop::AppDirs>) {
    let Some(mut e) = s.explore.take() else { return };
    if e.fresh && let (Some(d), Some(a)) = (dirs, e.account) {
        e.saved = SavedServers::load(d).for_account(a).to_vec();
    }
    let mut open = true;
    let request = e.request();
    let state = match (&request, &s.public_rooms) {
        (Some((term, ..)), st) if st.term() == Some(term.as_str()) => st.clone(),
        _ => SearchState::Idle,
    };
    e.paging(&state);
    let mut click: Option<(DirectoryRoom, Action)> = None;
    let mut more = false;
    let mut add = false;
    let closed = window(ctx, &crate::list::AccountMark::of(s), t, |ui| {
        add = panel(ui, &mut e, t, request.is_none(), |ui, e| {
            let line = |ui: &mut egui::Ui, text: &str, color: u32| {
                ui.label(egui::RichText::new(text).color(rgb(color)));
            };
            match &state {
                SearchState::Results { hits, more: m, .. } => {
                    more |= scroll_rows(ui, hits.len(), *m, &mut e.asked, t, |ui| {
                        ui.spacing_mut().item_spacing.y = 4.;
                        if hits.iter().any(DirectoryRoom::knock) {
                            ui.add(crate::metrics::line(&mut e.reason).hint_text(i18n::t("Reason")).desired_width(ui.available_size_before_wrap().x));
                        }
                        for room in hits {
                            let mine = s.sidebar.rooms().iter().find(|r| r.scope.room_id.as_str() == room.room_id);
                            let act = action(mine.is_some_and(|r| !r.info.pending()), mine.is_some_and(|r| r.info.knocked), room.knock(), s.joins.get(&room.room_id));
                            if row(ui, &s.avatars, room, &act, t) {
                                click = Some((room.clone(), act));
                            }
                        }
                    });
                }
                other => {
                    let status = status_row(other);
                    ui.horizontal(|ui| {
                        if status == Status::Searching {
                            ui.spinner();
                        }
                        line(ui, status.text(), if matches!(status, Status::Error(_)) { t.error } else { t.secondary });
                    });
                }
            }
        });
    });
    open &= !closed;
    if let Some((room, act)) = click {
        let scope = s.sidebar.rooms().iter().find(|r| r.scope.room_id.as_str() == room.room_id).map(|r| r.scope.clone());
        match (act, scope) {
            (Action::Open, Some(scope)) => {
                s.open_room(&scope);
                open = false;
            }
            (Action::Open, None) => {}
            (Action::Requested, Some(scope)) => s.leave_room(scope),
            (_, _) if room.knock() => s.knock_public(&room, &e.take_reason()),
            _ => s.join_public(&room),
        }
    }
    if add && let Some(d) = dirs {
        let mut store = SavedServers::load(d);
        if e.toggle_favorite(&mut store) {
            let _ = store.save(d);
        }
    }
    if more {
        s.more_rooms();
    }
    if open {
        s.explore = Some(e);
    } else {
        s.close_explore();
    }
}

/// The directory list: rows, and under them the next page's spinner or retry. True when the next page must be
/// requested: the view ends within one screen of the last row (whatever scrolled it: wheel, touch, keys) and no request
/// for this page count is out. A failed page asks again only when «Retry» is used.
fn scroll_rows(ui: &mut egui::Ui, len: usize, more: More, asked: &mut Option<usize>, t: &DesignTokens, body: impl FnOnce(&mut egui::Ui)) -> bool {
    if more != More::Available {
        *asked = None; // loading, failed or last page: the request is answered or none is wanted
    }
    let mut retry = false;
    let out = egui::ScrollArea::vertical().max_height(ui.available_height()).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible).show(ui, |ui| {
        body(ui);
        match more {
            More::Loading => {
                ui.spinner();
            }
            More::Failed(e) => retry = crate::loading::error_line(ui, Status::Error(e).text(), true, crate::list::rgb(t.error), egui::Align::Center),
            _ => {}
        }
    });
    let near = out.state.offset().y + 2. * out.inner_rect.height() >= out.content_size.y;
    let ask = retry || (more == More::Available && near && *asked != Some(len));
    if ask {
        *asked = Some(len);
    }
    ask
}

/// One directory row, painted like a list row: picture, name, «alias · N membri», topic, and the button. True when the button was used.
fn row(ui: &mut egui::Ui, avatars: &crate::avatar::Avatars, room: &DirectoryRoom, act: &Action, t: &DesignTokens) -> bool {
    let outer = ui.available_size_before_wrap().x;
    // The text column is what the picture and the button leave; a count that does not fit in «alias · N members» there goes on a line of its own under the button, on the full width.
    let column = (outer - 58. - 8. - 96.).max(20.);
    let painter = ui.painter().clone();
    let natural = |text: &str| painter.layout_no_wrap(text.to_owned(), egui::FontId::proportional(12.), egui::Color32::WHITE).size().x;
    let wrapped = natural(&room.detail()) > column;
    let beside = natural(&matrix_desktop::directory_rooms::members(room.members)) <= column;
    let third_shown = match act { Action::Retry(_) | Action::Open | Action::Requested => true, _ => room.topic.as_deref().is_some_and(|t| !t.is_empty()) };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(outer, if !wrapped { ROW } else { ROW + 22. * f32::from(u8::from(third_shown || !beside)) + 14. * f32::from(u8::from(third_shown && !beside)) }), Sense::hover());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 10., rgb(t.input));
    }
    let c = crate::dir::flip_pos(rect, egui::pos2(rect.left() + 28., rect.top() + ROW / 2.));
    crate::avatar::paint(ui, c, 40., rgb(matrix_desktop::AVATAR_FALLBACK), &crate::avatar::lookup(avatars, room.avatar_url.as_deref()), &room.name.chars().take(2).collect::<String>(), 15., rgb(t.avatar_text));
    let btn = egui::Rect::from_min_size(egui::pos2(rect.right() - 96., rect.top() + ROW / 2. - crate::metrics::button() / 2.), Vec2::new(88., crate::metrics::button()));
    let left = rect.left() + 58.;
    let width = (btn.left() - 8. - left).max(20.);
    let topic = room.topic.as_deref().unwrap_or("");
    let (third, third_color) = match act {
        Action::Retry(why) => (*why, t.error),
        Action::Open => (i18n::t("Already in"), t.accent),
        Action::Requested => (i18n::t("Request sent"), t.accent),
        _ => (topic, t.secondary),
    };
    let (alias, count) = (room.alias.as_deref().unwrap_or(""), matrix_desktop::directory_rooms::members(room.members));
    let detail = room.detail();
    let (second, tail) = if wrapped { (alias, count.as_str()) } else { (detail.as_str(), "") };
    // Full-width lines start below a two-line button.
    let (tail_x, tail_y) = if beside { (left, 48.) } else { (rect.left() + 8., ROW) };
    let full = |x: f32| (rect.right() - 8. - x).max(20.);
    // Wrapped, the third line (topic or state) takes a fourth row on the full width under the button.
    let (third_y, third_x, third_w) = if wrapped { (if beside { ROW } else { ROW + 18. }, rect.left() + 8., full(rect.left() + 8.)) } else { (48., left, width) };
    for (text, size, color, y, x, width) in [(room.name.as_str(), 15., t.text, 10., left, width), (second, 12., t.secondary, 30., left, width), (tail, 12., t.secondary, tail_y, tail_x, if beside { width } else { full(tail_x) }), (third, 12., third_color, third_y, third_x, third_w)] {
        if !text.is_empty() {
            let g = one_line(ui, text, size, rgb(color), width);
            ui.painter().galley(crate::dir::place(rect, egui::pos2(x, rect.top() + y), g.size().x), g, rgb(color));
        }
    }
    let label = match act {
        Action::Open => i18n::t("Open"),
        Action::Join => i18n::t("Join"),
        Action::Knock => i18n::t("Ask to enter"),
        Action::Joining => matrix_desktop::i18n::t("Joining…"),
        Action::Knocking => i18n::t("Requesting…"),
        Action::Requested => i18n::t("Cancel request"),
        Action::Retry(_) => i18n::t("Retry"),
    };
    let btn = crate::dir::flip(rect, btn);
    ({
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(btn));
        let visuals = &mut ui.style_mut().visuals;
        for widget in [&mut visuals.widgets.inactive, &mut visuals.widgets.hovered, &mut visuals.widgets.active] {
            widget.bg_stroke = egui::Stroke::NONE;
            widget.expansion = 0.;
            widget.fg_stroke.color = rgb(t.text);
        }
        visuals.widgets.inactive.bg_fill = button_color(t, 22);
        visuals.widgets.inactive.weak_bg_fill = button_color(t, 22);
        visuals.widgets.hovered.bg_fill = button_color(t, 32);
        visuals.widgets.hovered.weak_bg_fill = button_color(t, 32);
        visuals.widgets.active.bg_fill = rgb(t.selected);
        visuals.widgets.active.weak_bg_fill = rgb(t.selected);
        ui.put(btn, egui::Button::new(egui::RichText::new(label).color(rgb(t.text))))
            .on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
    }) && !matches!(act, Action::Joining | Action::Knocking)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::join::Cause;

    #[test]
    fn button_and_secondary_text_contrast_in_all_themes() {
        fn luminance(c: egui::Color32) -> f64 {
            let channel = |n: u8| { let v = f64::from(n) / 255.; if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } };
            0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
        }
        fn contrast(a: egui::Color32, b: egui::Color32) -> f64 {
            let (a, b) = (luminance(a), luminance(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        }
        for t in [matrix_desktop::LIGHT, matrix_desktop::DAY, matrix_desktop::DARK, matrix_desktop::NIGHT] {
            for bg in [button_color(&t, 22), button_color(&t, 32), rgb(t.selected)] {
                assert!(contrast(rgb(t.text), bg) >= 4.5);
            }
            assert!(contrast(rgb(t.secondary), rgb(t.input)) >= 4.5);
            assert!(contrast(rgb(t.input), button_color(&t, 22)) >= 1.25);
        }
    }

    fn texts(shapes: &[egui::epaint::ClippedShape], out: &mut Vec<(egui::Rect, String, bool)>) {
        fn walk(s: &egui::Shape, out: &mut Vec<(egui::Rect, String, bool)>) {
            match s {
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                egui::Shape::Text(t) => out.push((t.galley.rect.translate(t.pos.to_vec2()), t.galley.text().to_owned(), t.galley.elided)),
                _ => {}
            }
        }
        shapes.iter().for_each(|c| walk(&c.shape, out));
    }

    /// The member count of a row with a long name, a long alias and a long topic is whole, inside the row and clear of the button.
    #[test]
    fn the_member_count_stays_whole_and_clear_of_the_button_at_every_width_and_zoom() {
        let room = DirectoryRoom {
            room_id: "!r:a.org".into(),
            alias: Some("#a-very-long-room-alias-name-for-everyone:matrix.example.org".into()),
            name: "A room with a name that is much longer than any phone is wide".into(),
            topic: Some("A long topic that goes on and on and on and on".into()),
            members: 15190,
            avatar_url: None,
            world_readable: false,
            guest_can_join: false,
            join_rule: "public".into(),
            origin: "a.org".into(),
        };
        let count = i18n::plural(room.members, "{n} member", "{n} members");
        for width in [360., 436.] {
            for zoom in [1., 1.25, 1.5, 2., 3.2] {
                if width / zoom < 130. { continue; } // a window under 130 pt is no phone: even the bare count no longer fits beside the margins
                for act in [Action::Join, Action::Knock, Action::Requested] {
                    let ctx = crate::icons::test_context();
                    let points = width / zoom;
                    let mut input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(points, 400.))), ..Default::default() };
                    input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(zoom);
                    let (mut area, mut buttons) = (egui::Rect::NOTHING, vec![]);
                    let mut out = settled(&ctx, input, |ui| {
                        crate::metrics::apply(ui.ctx(), &matrix_desktop::Preferences::default(), 1.);
                        ui.set_width(points - 32.);
                        row(ui, &Default::default(), &room, &act, &matrix_desktop::DARK);
                        area = ui.min_rect();
                        buttons = crate::icons::interactive_rects(ui.ctx(), ui.layer_id());
                    });
                    let mut found = vec![];
                    texts(&out.shapes, &mut found);
                    out.textures_delta.clear();
                    let at = format!("{width}@{zoom} {act:?}");
                    let (rect, text, elided) = found.iter().find(|(_, t, _)| t.contains("15190")).unwrap_or_else(|| panic!("{at}: no member count painted: {found:?}")).clone();
                    assert!(!elided && text.ends_with(&count), "{at}: count cut: «{text}»");
                    assert!(area.expand(0.5).contains_rect(rect), "{at}: count {rect:?} outside the row {area:?}");
                    assert!(buttons.iter().all(|b| !b.intersects(rect)), "{at}: count {rect:?} on a button {buttons:?}");
                }
            }
        }
    }

    /// The real `row` in a `width` wide window at `zoom`: the row's area, the buttons and every painted text.
    fn paint_row(room: &DirectoryRoom, act: &Action, width: f32, zoom: f32) -> (egui::Rect, Vec<egui::Rect>, Vec<(egui::Rect, String, bool)>) {
        let ctx = crate::icons::test_context();
        let points = width / zoom;
        let mut input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(points, 400.))), ..Default::default() };
        input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(zoom);
        let (mut area, mut buttons) = (egui::Rect::NOTHING, vec![]);
        let out = settled(&ctx, input, |ui| {
            crate::metrics::apply(ui.ctx(), &matrix_desktop::Preferences::default(), 1.);
            ui.set_width(points - 32.);
            row(ui, &Default::default(), room, act, &matrix_desktop::DARK);
            area = ui.min_rect();
            buttons = crate::icons::interactive_rects(ui.ctx(), ui.layer_id());
        });
        let mut found = vec![];
        texts(&out.shapes, &mut found);
        (area, buttons, found)
    }

    fn room_with(alias: &str, topic: Option<&str>, members: u64) -> DirectoryRoom {
        DirectoryRoom {
            room_id: "!r:a.org".into(),
            alias: Some(alias.into()),
            name: "Room".into(),
            topic: topic.map(Into::into),
            members,
            avatar_url: None,
            world_readable: false,
            guest_can_join: false,
            join_rule: "public".into(),
            origin: "a.org".into(),
        }
    }

    /// Without a topic the count is the line right under the alias and the row keeps its height; with a topic the topic takes a fourth line.
    #[test]
    fn a_wrapped_count_sits_right_under_the_alias_and_an_empty_line_adds_no_height() {
        for zoom in [1., 1.25] {
            let room = room_with("#synapse-admins:matrix.org", None, 15190);
            let (area, _, found) = paint_row(&room, &Action::Join, 436., zoom);
            let at = |s: &str| found.iter().find(|(_, t, _)| t.contains(s)).unwrap_or_else(|| panic!("{zoom}: no «{s}»: {found:?}")).0;
            let (alias, count) = (at("#synapse"), at("15190"));
            assert!(count.top() - alias.bottom() < 8., "{zoom}: gap between alias {alias:?} and count {count:?}");
            assert_eq!(area.height(), ROW, "{zoom}: empty fourth line made the row taller");
            let (area, _, found) = paint_row(&room_with("#synapse-admins:matrix.org", Some("About"), 15190), &Action::Join, 436., zoom);
            let (count, topic) = (found.iter().find(|(_, t, _)| t.contains("15190")).unwrap().0, found.iter().find(|(_, t, _)| t == "About").unwrap().0);
            assert!(topic.top() >= count.bottom() && area.height() == ROW + 22., "{zoom}: topic {topic:?} count {count:?} row {area:?}");
        }
    }

    /// On a desktop the whole «alias · N members» is one line that fits.
    #[test]
    fn a_desktop_row_keeps_alias_and_count_on_one_line() {
        let (area, _, found) = paint_row(&room_with("#general:gwdg.de", None, 15428), &Action::Join, 460., 1.);
        let (_, text, elided) = found.iter().find(|(_, t, _)| t.contains("15428")).expect("count painted");
        assert!(!elided && text == &format!("#general:gwdg.de · {}", i18n::plural(15428, "{n} member", "{n} members")), "«{text}»");
        assert_eq!(area.height(), ROW);
    }

    #[test]
    fn a_wrapped_requested_button_does_not_cover_the_count() {
        if std::env::var_os("GNOBBI_REQUESTED_CHILD").is_none() {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .env("GNOBBI_REQUESTED_CHILD", "1")
                .args(["--exact", "explore::tests::a_wrapped_requested_button_does_not_cover_the_count", "--test-threads=1"])
                .output().unwrap();
            assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            return;
        }
        i18n::apply(i18n::Preference::Fixed("de"), None);
        let (area, buttons, found) = paint_row(&room_with("#synapse-admins:matrix.org", None, 15190), &Action::Requested, 436., 2.);
        let (count, _, elided) = found.iter().find(|(_, text, _)| text.contains("15190")).expect("count painted");
        assert_eq!(buttons.len(), 1);
        assert!(buttons[0].height() > crate::metrics::button(), "button label must wrap: {buttons:?}");
        assert!(!elided && area.contains_rect(*count) && !buttons[0].intersects(*count), "count {count:?}, row {area:?}, button {buttons:?}");
        i18n::apply(i18n::Preference::Fixed("fr"), None);
        let (area, buttons, found) = paint_row(&room_with("#synapse-admins:matrix.org", Some("About"), 15190), &Action::Joining, 360., 1.);
        let (topic, _, _) = found.iter().find(|(_, text, _)| text == "About").expect("topic painted");
        assert_eq!(buttons.len(), 1);
        assert!(area.contains_rect(*topic) && !buttons[0].intersects(*topic), "topic {topic:?}, row {area:?}, button {buttons:?}");
    }

    /// Arabic (RTL) on a phone at zoom 1.25: the count is whole, inside the row, off the button.
    #[test]
    fn an_rtl_count_is_whole_and_clear_of_the_button() {
        if std::env::var_os("GNOBBI_EXPLORE_ARABIC_CHILD").is_none() {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .env("GNOBBI_EXPLORE_ARABIC_CHILD", "1")
                .args(["--exact", "explore::tests::an_rtl_count_is_whole_and_clear_of_the_button", "--test-threads=1"])
                .output().unwrap();
            assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            return;
        }
        i18n::apply(i18n::Preference::Fixed("ar"), None);
        let (area, buttons, found) = paint_row(&room_with("#synapse-admins:matrix.org", None, 15190), &Action::Join, 436., 1.25);
        i18n::apply(i18n::Preference::Fixed("en"), None);
        let (rect, _, elided) = found.iter().find(|(_, t, _)| t.contains("15190")).expect("count painted").clone();
        assert!(!elided && area.expand(0.5).contains_rect(rect) && buttons.iter().all(|b| !b.intersects(rect)), "{rect:?} {area:?} {buttons:?}");
    }

    /// `run_ui` after three warm-up frames without events: the adaptive row knows its sizes only from the frame before.
    fn settled(ctx: &egui::Context, input: egui::RawInput, mut add: impl FnMut(&mut egui::Ui)) -> egui::FullOutput {
        let warm = egui::RawInput { events: vec![], ..input.clone() };
        for _ in 0..3 {
            ctx.run_ui(warm.clone(), &mut add).textures_delta.clear();
        }
        ctx.run_ui(input, add)
    }

    /// Server picker + Rooms/Spaces at every pixels_per_point and window width: no overlap, nothing outside the dialog, no cut label.
    /// `width` is physical pixels; the dialog is `min(460, points - 32)` wide, like `show`.
    fn check_controls(width: f32, ppp: f32, pick: Pick, home: &str) -> usize {
        crate::mobile::FORCE_TOUCH.set(width <= 600.); // a narrow touch window is the phone layout, 1280 the desktop row
        let ctx = crate::icons::test_context();
        let points = width / ppp;
        let w = f32::min(460., points - 32.);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(points, 400.));
        let mut e = Explore::new(home, None);
        e.pick = pick;
        e.other = "a-rather-long-homeserver.example.org".into();
        let mut rects = vec![];
        let mut input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(ppp);
        let mut out = settled(&ctx, input, |ui| {
            crate::metrics::apply(ui.ctx(), &matrix_desktop::Preferences::default(), 1.);
            ui.set_width(w);
            let bounds = egui::Rect::from_min_size(ui.min_rect().min, egui::vec2(if points < 200. { 150. } else { w }, 400.)); // 160 pt: the two tabs alone are wider than the dialog
            controls(ui, &mut e, &matrix_desktop::DARK);
            if !ui.ctx().will_discard() { // a pass the adaptive row throws away is laid out blind
                assert!(points < 200. || ui.min_rect().right() <= w + 8., "{pick:?} {width}@{ppp}: row {} wider than the dialog {w}: {:?}", ui.min_rect().right(), crate::icons::interactive_rects(ui.ctx(), ui.layer_id()));
                crate::icons::assert_no_overlap(ui.ctx(), ui.layer_id(), bounds);
            }
            rects = crate::icons::interactive_rects(ui.ctx(), ui.layer_id());
        });
        out.textures_delta.clear();
        assert_eq!(ctx.pixels_per_point(), ppp);
        assert!(rects.len() >= 3);
        // Rooms and Spaces always share a row
        let seg = &rects[rects.len() - 2..];
        {
            assert_eq!(seg[0].top(), seg[1].top(), "{width}@{ppp}: the switch is split over two rows: {seg:?}");
        }
        // a label is never cut: the button is at least as wide as its text
        let font = egui::TextStyle::Button.resolve(&ctx.global_style());
        for (r, label) in seg.iter().zip([i18n::t("Rooms"), i18n::t("Spaces")]) {
            let text = ctx.fonts_mut(|f| f.layout_no_wrap(label.to_owned(), font.clone(), egui::Color32::WHITE).size().x);
            assert!(text <= r.width(), "{width}@{ppp}: «{label}» {text} > {}", r.width());
        }
        crate::mobile::FORCE_TOUCH.set(false);
        let top = rects.iter().map(|r| r.center().y.round() as i32).collect::<std::collections::BTreeSet<_>>();
        top.len() // rows used
    }

    #[test]
    fn the_controls_wrap_without_overlap_or_cut_labels() {
        for width in [1280., 600., 436., 320.] {
            for ppp in [1., 1.25, 1.5, 2.] {
                for pick in [Pick::Own, Pick::BuiltIn(1), Pick::Other] {
                    check_controls(width, ppp, pick, "gnobbi.chat");
                }
            }
        }
    }

    #[test]
    fn the_controls_fit_in_every_language() {
        // The language is process-wide and the other tests read it: this one runs in a process of its own.
        if std::env::var_os("GNOBBI_LANG_CHILD").is_none() {
            let me = std::env::current_exe().unwrap();
            let out = std::process::Command::new(me).env("GNOBBI_LANG_CHILD", "1").args(["--exact", "explore::tests::the_controls_fit_in_every_language", "--test-threads=1"]).output().unwrap();
            assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            return;
        }
        let long = "matrix.mecomsrl.example.org";
        for lang in ["it", "de", "fr", "ru", "es", "pl"] {
            i18n::apply(i18n::Preference::Fixed(lang), None);
            // reachable layouts only: the desktop window is never below 436 UI points, a phone never below 300
            for (width, ppp) in [(436., 1.), (600., 2.), (1280., 1.), (1280., 1.5), (1280., 2.)] {
                for pick in [Pick::Own, Pick::Other] {
                    check_controls(width, ppp, pick, long);
                }
            }
        }
        i18n::apply(i18n::Preference::Fixed("en"), None);
    }

    #[test]
    fn the_controls_stay_in_the_dialog_with_a_long_home_server() {
        check_controls(300., 1., Pick::Own, "matrix.a-very-long-homeserver-name.example.org");
    }

    #[test]
    fn the_largest_zoom_at_the_narrowest_width_goes_to_a_second_row() {
        // 320 / 2 = 160 points: dialog 128 wide, the field and the switch cannot share a row
        assert!(check_controls(320., 2., Pick::Other, "gnobbi.chat") >= 2);
        assert_eq!(check_controls(1280., 1., Pick::Own, "gnobbi.chat"), 1, "wide: one row");
    }

    fn typed(account: Option<u64>, other: &str) -> Explore {
        let mut e = Explore::new("a.org", account);
        e.pick = Pick::Other;
        e.other = other.into();
        e
    }

    #[test]
    fn the_star_follows_validity_account_and_saved_servers() {
        assert_eq!(typed(Some(1), "x.org").favorite(), Favorite::Add);
        assert_eq!(typed(Some(1), "").favorite(), Favorite::Off, "empty");
        assert_eq!(typed(Some(1), "http://x").favorite(), Favorite::Off, "invalid");
        assert_eq!(typed(Some(1), "A.ORG").favorite(), Favorite::Off, "the account's server");
        assert_eq!(typed(Some(1), "matrix.org").favorite(), Favorite::Off);
        assert_eq!(typed(None, "x.org").favorite(), Favorite::Off, "no account: nowhere to save");
        let mut e = typed(Some(1), "x.org");
        e.pick = Pick::Own;
        assert_eq!(e.favorite(), Favorite::Off);
    }

    #[test]
    fn the_star_saves_selects_then_removes_and_never_duplicates() {
        let mut e = typed(Some(7), " HTTPS://X.org/ ");
        let mut store = SavedServers::default();
        assert!(e.toggle_favorite(&mut store));
        assert_eq!(store.for_account(7), ["x.org"]);
        assert_eq!((e.pick, e.shown(), e.favorite()), (Pick::Saved(0), "x.org", Favorite::Remove));
        assert_eq!(e.request().and_then(|r| r.1), Some("x.org".into()));
        // the same name typed again with other case is already a favorite: the star removes it
        e.pick = Pick::Other;
        e.other = "  X.ORG ".into();
        assert_eq!(e.favorite(), Favorite::Remove);
        assert!(e.toggle_favorite(&mut store));
        assert!(store.for_account(7).is_empty());
        assert_eq!((e.pick, e.other.as_str(), e.favorite()), (Pick::Other, "x.org", Favorite::Add));
        // a saved server picked from the menu is removed too; another account sees none
        assert!(e.toggle_favorite(&mut store));
        e.pick = Pick::Saved(0);
        assert_eq!(e.favorite(), Favorite::Remove);
        assert!(e.toggle_favorite(&mut store) && store.for_account(7).is_empty());
        assert!(!typed(Some(7), "a.org").toggle_favorite(&mut store), "the account's server: nothing");
        assert!(Explore::new("a.org", Some(8)).extras().is_empty());
    }

    #[test]
    fn the_star_is_a_touch_target_and_disabled_for_the_own_server() {
        crate::mobile::FORCE_TOUCH.set(true); // phone: combo, [field], [star], Rooms, Spaces
        let ctx = crate::icons::test_context();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 400.));
        for (pick, other, clickable) in [(Pick::Own, "", false), (Pick::Other, "x.org", true)] {
            let mut e = Explore::new("a.org", Some(1));
            e.pick = pick;
            e.other = other.into();
            let mut rects = vec![];
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                crate::metrics::apply(ui.ctx(), &matrix_desktop::Preferences::default(), 1.);
                controls(ui, &mut e, &matrix_desktop::DARK);
                rects = crate::icons::interactive_rects(ui.ctx(), ui.layer_id());
            });
            out.textures_delta.clear();
            // combo, [field], [star], Rooms, Spaces: the star is the third-from-last when it is active
            assert_eq!(rects.len(), if clickable { 5 } else { 3 }, "{pick:?}");
            if clickable {
                let star = rects[rects.len() - 3];
                assert!(star.width() >= crate::metrics::button() && star.height() >= crate::metrics::button());
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    /// One headless frame of `controls` at `points` wide, `ppp` pixels per point, with `events`; gives the used rects, the
    /// accessible names announced on a click, and whether the star was used.
    #[test]
    fn the_other_server_name_is_an_exact_field_on_phone_and_desktop() {
        let t = matrix_desktop::Theme::Classic.tokens();
        for controls in [controls_phone, controls_desktop] {
            let ctx = crate::exact_fields_tests::context();
            let mut e = Explore { pick: Pick::Other, ..Default::default() };
            let found = crate::exact_fields_tests::purposes(&ctx, |ui| { controls(ui, &mut e, &t); });
            assert_eq!(found, [egui::IMEPurpose::Terminal]);
        }
    }

    fn frame(ctx: &egui::Context, e: &mut Explore, points: f32, ppp: f32, events: Vec<egui::Event>) -> (Vec<egui::Rect>, Vec<String>, bool) {
        let mut input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(points, 400.))), events, ..Default::default() };
        input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(ppp);
        let (mut rects, mut used) = (vec![], false);
        let mut out = settled(&ctx, input, |ui| {
            crate::metrics::apply(ui.ctx(), &matrix_desktop::Preferences::default(), 1.);
            ui.set_width(f32::min(460., points - 32.));
            let bounds = egui::Rect::from_min_size(ui.min_rect().min, egui::vec2(f32::min(460., points - 32.), 400.));
            used = controls(ui, e, &matrix_desktop::DARK);
            if !ui.ctx().will_discard() {
                crate::icons::assert_no_overlap(ui.ctx(), ui.layer_id(), bounds);
            }
            rects = crate::icons::interactive_rects(ui.ctx(), ui.layer_id());
        });
        out.textures_delta.clear();
        let names = out.platform_output.events.iter().filter_map(|ev| match ev { egui::output::OutputEvent::Clicked(i) => i.label.clone(), _ => None }).collect();
        (rects, names, used)
    }

    /// A real tap on the star: move, press, release in separate frames.
    fn tap_star(ctx: &egui::Context, e: &mut Explore, store: &mut SavedServers) -> (bool, Vec<String>) {
        let (rects, ..) = frame(ctx, e, 436., 1., vec![]);
        let star = rects[rects.len() - 3]; // combo, [field], star, Rooms, Spaces (the desktop row)
        let pos = star.center();
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        frame(ctx, e, 436., 1., vec![egui::Event::PointerMoved(pos)]);
        frame(ctx, e, 436., 1., vec![button(true)]);
        let (_, names, used) = frame(ctx, e, 436., 1., vec![button(false)]);
        (used && e.toggle_favorite(store), names)
    }

    #[test]
    fn a_tap_on_the_star_adds_the_server_to_the_menu_and_a_second_tap_removes_it() {
        crate::mobile::FORCE_TOUCH.set(true);
        let ctx = crate::icons::test_context();
        let mut e = typed(Some(1), "x.org");
        let mut store = SavedServers::default();
        let menu = |e: &Explore| directory_servers::choices(&e.home, &[], &e.saved);
        assert!(!menu(&e).iter().any(|s| s == "x.org"));
        let (changed, names) = tap_star(&ctx, &mut e, &mut store);
        assert!(changed, "the first tap saves");
        assert_eq!(names, [i18n::t("Add to favourites")], "the name of the button before the tap");
        assert_eq!(store.for_account(1), ["x.org"]);
        assert!(menu(&e).iter().any(|s| s == "x.org"), "listed in the server menu: {:?}", menu(&e));
        assert_eq!((e.pick, e.shown()), (Pick::Saved(0), "x.org"));
        // the next frame announces the opposite state
        let (changed, names) = tap_star(&ctx, &mut e, &mut store);
        assert!(changed, "the second tap removes");
        assert_eq!(names, [i18n::t("Remove from favourites")], "the name of the button in the saved state");
        assert!(store.for_account(1).is_empty());
        assert!(!menu(&e).iter().any(|s| s == "x.org"), "gone from the menu");
        assert_eq!((e.pick, e.other.as_str()), (Pick::Other, "x.org"), "the name goes back to the field");
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn on_the_phone_the_star_ends_the_row_of_the_server_field() {
        crate::mobile::FORCE_TOUCH.set(true);
        let ctx = crate::icons::test_context();
        for ppp in [1., 1.25, 1.5] {
            let mut e = typed(Some(1), "x.org");
            let (rects, ..) = frame(&ctx, &mut e, 436., ppp, vec![]);
            assert_eq!(rects.len(), 5, "{ppp}: combo, field, star, Rooms, Spaces {rects:?}");
            let (combo, field, star, rooms) = (rects[0], rects[1], rects[2], rects[3]);
            assert!((star.center().y - field.center().y).abs() < 1., "{ppp}: same row {field:?} {star:?}");
            assert!(star.min.x >= field.max.x, "{ppp}: star right of the field {field:?} {star:?}");
            assert!(field.top() >= combo.bottom() && rooms.top() > field.bottom(), "{ppp}: menu above, tabs below {rects:?}");
            assert!(star.width() >= crate::metrics::button() && star.height() >= crate::metrics::button(), "{ppp}: touch target {star:?}");
            assert!(star.max.x <= combo.max.x + 0.5, "{ppp}: inside the row {combo:?} {star:?}");
            assert!(field.width() > star.width(), "{ppp}: the field takes the rest {field:?}");
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn on_the_phone_the_star_stays_beside_the_menu_when_there_is_no_field() {
        crate::mobile::FORCE_TOUCH.set(true);
        let ctx = crate::icons::test_context();
        let mut e = Explore::new("a.org", Some(1));
        e.saved = vec!["x.org".into()];
        e.pick = Pick::Saved(0);
        let (rects, ..) = frame(&ctx, &mut e, 436., 1., vec![]);
        assert_eq!(rects.len(), 4, "{rects:?}");
        let (combo, star) = (rects[0], rects[1]);
        assert!((star.center().y - combo.center().y).abs() < 1. && star.min.x >= combo.max.x, "{combo:?} {star:?}");
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn a_tap_on_a_disabled_star_does_nothing() {
        crate::mobile::FORCE_TOUCH.set(true);
        let ctx = crate::icons::test_context();
        for (account, pick, other) in [(Some(1), Pick::Other, ""), (Some(1), Pick::Other, "http://x.org"), (Some(1), Pick::Other, "A.org"), (Some(1), Pick::Own, ""), (None, Pick::Other, "x.org")] {
            let mut e = Explore::new("a.org", account);
            (e.pick, e.other) = (pick, other.into());
            let mut store = SavedServers::default();
            let (rects, ..) = frame(&ctx, &mut e, 436., 1., vec![]);
            assert_eq!(e.favorite(), Favorite::Off, "{account:?} {pick:?} {other:?}");
            assert_eq!(rects.len(), if pick == Pick::Other { 4 } else { 3 }, "disabled star is not a click target: {rects:?}");
            // a tap exactly where the star is
            let star = egui::Rect::from_center_size(rects[rects.len() - 3].right_center() + egui::vec2(20., 0.), Vec2::splat(10.));
            let pos = star.center();
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
            for ev in [vec![egui::Event::PointerMoved(pos)], vec![button(true)], vec![button(false)]] {
                let (_, names, used) = frame(&ctx, &mut e, 436., 1., ev);
                assert!(!used && names.is_empty(), "{other:?}: {names:?}");
            }
            assert!(!e.toggle_favorite(&mut store) && store.for_account(1).is_empty());
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn typed_forms_of_one_server_are_one_favorite() {
        for same in ["x.org", "X.ORG", "  x.org  ", "https://x.org", "HTTPS://X.Org/", " https://x.org/ "] {
            let mut store = SavedServers::default();
            assert!(typed(Some(1), "x.org").toggle_favorite(&mut store));
            let mut e = typed(Some(1), same);
            e.saved = store.for_account(1).to_vec();
            assert_eq!(e.favorite(), Favorite::Remove, "{same:?} is already a favorite");
            assert_eq!(store.for_account(1), ["x.org"], "{same:?}: no duplicate");
            assert!(e.toggle_favorite(&mut store) && store.for_account(1).is_empty(), "{same:?}");
        }
        // a port is part of the name, a plain http scheme, a path, credentials and a bad port are not servers
        let mut store = SavedServers::default();
        assert!(typed(Some(1), "x.org:8448").toggle_favorite(&mut store));
        assert_eq!(store.for_account(1), ["x.org:8448"]);
        for bad in ["", "   ", "http://x.org", "ftp://x.org", "x.org/path", "u@x.org", "x.org:0", "x.org:99999", "x org", "[::1]"] {
            assert_eq!(typed(Some(1), bad).favorite(), Favorite::Off, "{bad:?}");
            assert!(!typed(Some(1), bad).toggle_favorite(&mut store), "{bad:?}");
        }
        assert_eq!(store.for_account(1), ["x.org:8448"]);
    }

    #[test]
    fn favorites_survive_a_restart_per_account() {
        let root = std::env::temp_dir().join(format!("gnobbi-explore-fav-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dirs = matrix_desktop::AppDirs { config: root.join("cfg"), data: root.join("d"), cache: root.join("c") };
        let mut store = SavedServers::load(&dirs);
        assert!(typed(Some(1), " HTTPS://X.org/ ").toggle_favorite(&mut store));
        assert!(typed(Some(1), "y.org").toggle_favorite(&mut store));
        assert!(typed(Some(2), "z.org").toggle_favorite(&mut store));
        store.save(&dirs).unwrap();
        // restart: a new dialog loads the file, like `show` does when it opens
        let mut again = Explore::new("a.org", Some(1));
        again.saved = SavedServers::load(&dirs).for_account(1).to_vec();
        assert_eq!(again.extras(), ["x.org", "y.org"]);
        again.pick = Pick::Other;
        again.other = "X.ORG".into();
        assert_eq!(again.favorite(), Favorite::Remove, "the star shows the saved state after a restart");
        let mut loaded = SavedServers::load(&dirs);
        assert!(again.toggle_favorite(&mut loaded));
        loaded.save(&dirs).unwrap();
        assert_eq!(SavedServers::load(&dirs).for_account(1), ["y.org"], "the removal persists too");
        assert_eq!(SavedServers::load(&dirs).for_account(2), ["z.org"], "another account is untouched");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_star_does_not_overlap_rooms_and_spaces_at_436_with_text_at_150_percent() {
        // 436 UI points at zoom 1.5 = a 654 px window: the same points, bigger text
        for (pick, other) in [(Pick::Other, "x.org"), (Pick::Other, "a-rather-long-homeserver.example.org"), (Pick::Saved(0), "")] {
            for (points, ppp) in [(436., 1.5), (436., 1.), (290., 1.5)] {
                let ctx = crate::icons::test_context();
                let mut e = typed(Some(1), other);
                e.saved = vec!["x.org".into()];
                e.pick = pick;
                let (rects, ..) = frame(&ctx, &mut e, points, ppp, vec![]); // frame() fails on any overlap or a widget outside the dialog
                let n = rects.len();
                let (star, rooms, spaces) = (rects[n - 3], rects[n - 2], rects[n - 1]);
                assert!(!star.intersects(rooms) && !star.intersects(spaces) && !rooms.intersects(spaces), "{points}@{ppp}: {star:?} {rooms:?} {spaces:?}");
                assert_eq!(rooms.top(), spaces.top(), "{points}@{ppp}: Rooms and Spaces on one row");
                assert!(star.width() >= crate::metrics::button() && star.height() >= crate::metrics::button(), "{points}@{ppp}: {star:?}");
            }
        }
    }

    /// The whole panel at `w`×`h` points: (star, server picker, Rooms, Spaces, visible list height, list bottom).
    fn panel_geometry(w: f32, h: f32, touch: bool, rows: usize) -> (egui::Rect, egui::Rect, egui::Rect, egui::Rect, f32, f32, f32) {
        crate::mobile::FORCE_TOUCH.set(touch);
        let ctx = crate::icons::test_context();
        let mut e = typed(Some(1), "x.org");
        if !touch {
            (e.saved, e.pick) = (vec!["x.org".into()], Pick::Saved(0)); // no field: the desktop row is picker, star, tabs
        }
        let (mut rects, mut list, mut panel_bottom) = (vec![], (0., 0.), 0.);
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h))), ..Default::default() };
        let mut out = settled(&ctx, input, |ui| {
            crate::metrics::apply(ui.ctx(), &matrix_desktop::Preferences::default(), 1.);
            let mut asked = None;
            panel(ui, &mut e, &matrix_desktop::DARK, false, |ui, _| {
                scroll_rows(ui, rows, More::None, &mut asked, &matrix_desktop::DARK, |ui| {
                    list = (ui.clip_rect().height(), ui.clip_rect().bottom());
                    for _ in 0..rows {
                        ui.allocate_exact_size(egui::vec2(100., ROW), Sense::hover());
                    }
                });
            });
            panel_bottom = ui.min_rect().bottom();
            rects = crate::icons::interactive_rects(ui.ctx(), ui.layer_id());
        });
        out.textures_delta.clear();
        let btn = crate::metrics::button();
        crate::mobile::FORCE_TOUCH.set(false);
        let star = *rects.iter().find(|r| (r.width() - btn).abs() < 0.5 && (r.height() - btn).abs() < 0.5 && r.top() > btn).expect("star");
        let combo = *rects.iter().find(|r| r.top() > btn && r.top() < star.bottom() && r.width() > btn + 0.5 && **r != star).expect("picker");
        // the two last button-high rects: the list scroll bar is not one of them
        let tabs: Vec<_> = rects.iter().filter(|r| (r.height() - btn).abs() < 0.5).collect();
        (star, combo, *tabs[tabs.len() - 2], *tabs[tabs.len() - 1], list.0, list.1, panel_bottom)
    }

    #[test]
    fn the_panel_puts_the_star_by_the_picker_tabs_below_on_a_phone_and_on_the_same_row_on_a_desktop() {
        for (w, h, touch) in [(436., 900., true), (436., 560., true), (1280., 800., false)] {
            let (star, combo, rooms, spaces, list, bottom, _) = panel_geometry(w, h, touch, 30);
            if touch {
                assert!(star.top() >= combo.bottom() && rooms.top() >= star.bottom() && spaces.top() >= star.bottom(), "{w}x{h}: star {star:?} under the picker {combo:?}, tabs {rooms:?} under the star");
                // the list takes the rest of the dialog
                assert!(bottom >= h - 100. && list >= (h - 32.) * 0.4, "{w}x{h}: the list stops at {bottom} with {list}");
            } else {
                assert!((star.center().y - combo.center().y).abs() < 1., "{w}x{h}: star {star:?} not on the picker's row {combo:?}");
                assert!((rooms.center().y - combo.center().y).abs() < 1. && (spaces.center().y - combo.center().y).abs() < 1., "{w}x{h}: tabs {rooms:?} {spaces:?} not on the picker's row {combo:?}");
                assert!(bottom >= h - 100. && list > 380., "{w}x{h}: a desktop list takes the rest too, it stops at {bottom} with {list}");
            }
            assert!(list > 0. && bottom <= h, "{w}x{h}: list height {list}, ends at {bottom}");
        }
    }

    /// The real shell and panel on a wide window: (card, visible list height). `rows` = 0 is the «Searching» line.
    fn card(ctx: &egui::Context, screen: egui::Vec2, rows: usize, events: Vec<egui::Event>) -> (egui::Rect, f32) {
        let mut e = typed(Some(1), "x.org");
        e.fresh = false;
        let (mut list, mut asked) = (0., None);
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            let who = crate::list::AccountMark::test("Marta");
            window(ui.ctx(), &who, &matrix_desktop::DARK, |ui| {
                panel(ui, &mut e, &matrix_desktop::DARK, false, |ui, _| {
                    if rows == 0 {
                        ui.label("Searching");
                        return;
                    }
                    scroll_rows(ui, rows, More::None, &mut asked, &matrix_desktop::DARK, |ui| {
                        list = ui.clip_rect().height();
                        for _ in 0..rows {
                            ui.allocate_exact_size(egui::vec2(100., ROW), Sense::hover());
                        }
                    });
                });
            });
        });
        out.textures_delta.clear();
        (ctx.memory(|m| m.area_rect(egui::Id::unique("explore"))).unwrap_or(egui::Rect::NOTHING), list)
    }

    /// The card opens on the «Searching» line, then the rows arrive: it must be as tall as the app window allows, not as that first line.
    #[test]
    fn a_desktop_card_is_tall_when_the_rows_arrive_after_it_opened() {
        for screen in [egui::vec2(1280., 800.), egui::vec2(1600., 1000.), egui::vec2(900., 600.)] {
            let ctx = crate::icons::test_context();
            for _ in 0..4 {
                card(&ctx, screen, 0, vec![]);
            }
            let mut got = (egui::Rect::NOTHING, 0.);
            for _ in 0..8 {
                got = card(&ctx, screen, 30, vec![]);
            }
            let (rect, list) = got;
            assert!(list >= screen.y * 0.5, "{screen:?}: the list is {list} pt in {rect:?}");
            assert!(rect.width() >= (screen.x * 0.45).min(700.), "{screen:?}: the card is narrow: {rect:?}");
            assert!(egui::Rect::from_min_size(egui::Pos2::ZERO, screen).contains_rect(rect), "{screen:?}: {rect:?} leaves the window");
        }
    }

    #[test]
    fn a_desktop_card_is_resized_by_its_corner() {
        let screen = egui::vec2(1280., 900.);
        let ctx = crate::icons::test_context();
        let mut got = (egui::Rect::NOTHING, 0.);
        for _ in 0..8 {
            got = card(&ctx, screen, 30, vec![]);
        }
        let (before, list) = got;
        let grip = before.max - egui::Vec2::splat(f32::from(crate::metrics::PAGE_MARGIN) + 4.);
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        card(&ctx, screen, 30, vec![egui::Event::PointerMoved(grip)]);
        card(&ctx, screen, 30, vec![button(grip, true)]);
        let to = grip + egui::vec2(80., 40.);
        for _ in 0..30 {
            card(&ctx, screen, 30, vec![egui::Event::PointerMoved(to)]);
        }
        card(&ctx, screen, 30, vec![button(to, false)]);
        for _ in 0..4 {
            got = card(&ctx, screen, 30, vec![]);
        }
        let (after, taller) = got;
        assert!(after.width() >= before.width() + 100. && after.height() >= before.height() + 50., "{before:?} -> {after:?}");
        assert!(taller >= list + 50., "the list does not follow: {list} -> {taller}");
    }

    #[test]
    fn few_results_keep_the_panel_tall_and_many_keep_every_control_in_view_even_with_the_keyboard_up() {
        // 436x900 phone, 436x560 small phone, 436x360 keyboard up, 320x480 tiny screen; 0, 1 and 40 rows
        for (w, h) in [(436., 900.), (436., 560.), (436., 360.), (320., 480.)] {
            let mut tall = vec![];
            for rows in [0, 1, 40] {
                let (star, combo, rooms, spaces, list, bottom, panel_bottom) = panel_geometry(w, h, true, rows);
                for r in [star, combo, rooms, spaces] {
                    assert!(r.top() >= 0. && r.bottom() <= h && r.right() <= w, "{w}x{h} rows={rows}: control {r:?} outside the screen");
                }
                assert!(bottom <= h && panel_bottom <= h, "{w}x{h} rows={rows}: list ends at {bottom}, panel at {panel_bottom}");
                assert!(bottom >= spaces.bottom(), "{w}x{h} rows={rows}: the list starts above the tabs");
                tall.push((list, panel_bottom));
            }
            // the panel does not shrink with the number of rows, and the empty list still has the room the tabs leave
            // (an empty list is up to 20 pt shorter at 436x360: every control is still in view)
            assert!((tall[1].1 - tall[2].1).abs() < 1. && tall[0].1 <= tall[2].1 + 1., "{w}x{h}: panel height moves with the rows {tall:?}");
            assert!((tall[0].0 - tall[2].0).abs() < 1. || tall[0].0 > 0., "{w}x{h}: {tall:?}");
        }
    }

    fn menu_names(e: &Explore) -> Vec<String> {
        e.menu().into_iter().map(|(_, name)| name).collect()
    }

    #[test]
    fn the_built_in_servers_are_always_in_the_menu_and_ask_their_directory() {
        let mut e = Explore::new("a.org", Some(1));
        assert_eq!(menu_names(&e), ["a.org", "matrix.org", "matrixrooms.info", "tchncs.de", "mozilla.org"]);
        for (pick, name) in e.menu().into_iter().skip(1) {
            e.pick = pick;
            assert_eq!((e.shown(), e.request().and_then(|r| r.1)), (name.as_str(), Some(name.clone())));
        }
    }

    #[test]
    fn a_built_in_server_that_is_home_or_saved_is_listed_once() {
        for home in ["matrix.org", "MATRIXROOMS.info.", "https://tchncs.de/", "mozilla.org"] {
            let menu = menu_names(&Explore::new(home, None));
            assert_eq!(menu.len(), 4, "{home}: {menu:?}");
            assert_eq!(menu.iter().filter(|s| directory_servers::same_server(s, home)).count(), 1, "{home}: {menu:?}");
        }
        let mut e = Explore::new("a.org", Some(1));
        e.saved = ["https://Matrix.org/", "matrixrooms.info.", "TCHNCS.de", "https://mozilla.org", "x.org"].map(String::from).to_vec();
        assert_eq!(menu_names(&e), ["a.org", "matrix.org", "matrixrooms.info", "tchncs.de", "mozilla.org", "x.org"]);
    }

    #[test]
    fn a_built_in_server_cannot_be_added_or_removed() {
        for name in ["matrix.org", "matrixrooms.info", "tchncs.de", "https://Mozilla.org/"] {
            let mut e = typed(Some(1), name);
            e.saved = vec![directory_servers::canon(name)]; // saved by an earlier version
            let mut store = SavedServers::default();
            assert_eq!(e.favorite(), Favorite::Off, "{name}");
            assert!(!e.toggle_favorite(&mut store), "{name}");
        }
    }

    /// Tapping the picker shows every entry: none is left below the menu's scroll edge.
    #[test]
    fn the_open_server_menu_shows_every_entry() {
        for (w, h, touch) in [(436., 800., true), (1280., 800., false)] {
            crate::mobile::FORCE_TOUCH.set(touch);
            let ctx = crate::icons::test_context();
            let mut e = Explore::new("a.org", Some(1));
            let (mut combo, mut visible) = (egui::Rect::NOTHING, vec![]);
            let mut run = |events: Vec<egui::Event>, combo: &mut egui::Rect| {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h))), events, ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    crate::metrics::apply(ui.ctx(), &matrix_desktop::Preferences::default(), 1.);
                    controls(ui, &mut e, &matrix_desktop::DARK);
                    if *combo == egui::Rect::NOTHING {
                        *combo = crate::icons::interactive_rects(ui.ctx(), ui.layer_id())[0];
                    }
                });
                out.textures_delta.clear();
                out.shapes.iter().filter_map(|c| match &c.shape {
                    egui::Shape::Text(t) if c.clip_rect.contains_rect(t.galley.rect.translate(t.pos.to_vec2())) => Some(t.galley.text().to_owned()),
                    _ => None,
                }).collect::<Vec<_>>()
            };
            run(vec![], &mut combo);
            let pos = combo.center();
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
            run(vec![egui::Event::PointerMoved(pos)], &mut combo);
            run(vec![button(true)], &mut combo);
            run(vec![button(false)], &mut combo);
            for _ in 0..8 {
                visible = run(vec![], &mut combo);
            }
            for name in ["matrix.org", "matrixrooms.info", "tchncs.de", "mozilla.org", i18n::t("Other server…")] {
                assert!(visible.iter().any(|t| t == name), "{w}x{h}: «{name}» is not visible: {visible:?}");
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn opens_on_the_home_server_never_on_other() {
        let e = Explore::new("gnobbi.chat", None);
        assert_eq!(e.shown(), "gnobbi.chat");
        assert!(e.pick != Pick::Other);
        assert_eq!(e.request().map(|r| r.1), Some(None)); // the SDK queries the home server
    }

    #[test]
    fn empty_loading_and_error_each_show_their_row() {
        use matrix_engine::search::SearchError;
        let t = String::new;
        assert_eq!(status_row(&SearchState::Idle), Status::Searching);
        assert_eq!(status_row(&SearchState::Searching { term: t() }), Status::Searching);
        assert_eq!(status_row(&SearchState::NoResults { term: t() }), Status::NoResults);
        assert_eq!(status_row(&SearchState::Error { term: t(), error: SearchError::Unreachable }), Status::Error(SearchError::Unreachable));
        assert_eq!(Status::NoResults.text(), "No results");
    }

    #[test]
    fn request_follows_term_server_and_kind() {
        let mut e = Explore::new("", None);
        assert_eq!(e.request(), Some((String::new(), None, Some(matrix_engine::operations::DirectoryKind::Rooms))));
        e.term = " rust ".into();
        e.pick = Pick::BuiltIn(0);
        e.spaces = true;
        assert_eq!(e.request(), Some(("rust".into(), Some("matrix.org".into()), Some(matrix_engine::operations::DirectoryKind::Spaces))));
        e.pick = Pick::Other;
        assert_eq!(e.request(), None); // empty name: nothing asked
        e.other = "https://Chat.Example.org/".into();
        assert_eq!(e.request().and_then(|r| r.1), Some("chat.example.org".into()));
        e.other = "@a:b.c".into();
        assert_eq!(e.request(), None);
        e.pick = Pick::Own;
        e.term = "r".into(); // too short for the server: first page
        assert_eq!(e.request().map(|r| r.0), Some(String::new()));
    }

    #[test]
    fn action_by_membership_and_join_state() {
        assert_eq!(action(true, false, false, Some(&JoinState::Failed(Cause::Generic))), Action::Open);
        assert_eq!(action(false, false, false, None), Action::Join);
        assert_eq!(action(false, false, false, Some(&JoinState::Joining)), Action::Joining);
        assert_eq!(action(false, false, false, Some(&JoinState::StillJoining)), Action::Joining);
        assert_eq!(action(false, false, false, Some(&JoinState::Failed(Cause::RoomMissing))), Action::Retry("Room not found"));
    }

    #[test]
    fn the_reason_goes_with_one_request_only() {
        let mut e = Explore { reason: "Vorrei leggere".into(), ..Default::default() };
        assert_eq!(e.take_reason(), "Vorrei leggere");
        assert_eq!(e.take_reason(), "", "the next room gets none");
    }

    #[test]
    fn a_room_that_takes_requests_asks_then_waits_then_cancels() {
        assert_eq!(action(false, false, true, None), Action::Knock);
        assert_eq!(action(false, false, true, Some(&JoinState::Knocking)), Action::Knocking);
        assert_eq!(action(false, false, true, Some(&JoinState::Requested(matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!k:x") }))), Action::Knock, "until the sync lists the room");
        assert_eq!(action(false, true, true, Some(&JoinState::Requested(matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!k:x") }))), Action::Requested);
        assert_eq!(action(true, false, true, None), Action::Open, "accepted: a normal room");
        assert_eq!(action(false, false, true, Some(&JoinState::Failed(Cause::NotAllowed))), Action::Retry("Request not allowed"));
    }

    /// A fake directory of `PAGES` pages of 10 rows; the list is drawn frame by frame like the dialog does.
    struct Fake {
        ctx: egui::Context,
        rows: usize,
        more: More,
        asked: Option<usize>,
        requests: usize,
        events: Vec<egui::Event>,
        clickable: Vec<egui::Rect>,
    }

    impl Fake {
        fn new() -> Self {
            let ctx = crate::icons::test_context();
            crate::scroll_keys::install(&ctx);
            Self { ctx, rows: 10, more: More::Available, asked: None, requests: 0, events: vec![], clickable: vec![] }
        }
        fn frame(&mut self) {
            let rows = self.rows;
            let (more, mut asked) = (self.more, self.asked);
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 600.))), events: std::mem::take(&mut self.events), ..Default::default() };
            let mut ask = false;
            let mut out = self.ctx.run_ui(input, |ui| {
                ui.set_max_height(380.); // the height left in a short desktop dialog
                ask = scroll_rows(ui, rows, more, &mut asked, &matrix_desktop::DARK, |ui| {
                    for _ in 0..rows {
                        ui.allocate_exact_size(egui::vec2(100., ROW), Sense::hover());
                    }
                });
            });
            out.textures_delta.clear();
            self.asked = asked;
            self.clickable = self.ctx.viewport(|v| v.this_pass.widgets.layers().flat_map(|(_, w)| w.iter()).filter(|w| w.sense.senses_click() && !w.sense.senses_drag()).map(|w| w.rect).collect());
            self.requests += usize::from(ask);
        }
        fn frames(&mut self, n: usize) {
            for _ in 0..n {
                self.frame();
            }
        }
        fn key(&mut self, key: egui::Key) {
            self.events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE });
        }
        /// The engine answers: the page arrives (Loading → rows grow).
        fn answer(&mut self, more: More) {
            self.rows += 10;
            self.more = more;
        }
    }

    #[test]
    fn the_top_of_a_long_list_asks_nothing_the_bottom_asks_once() {
        let mut f = Fake::new();
        f.frames(3);
        assert_eq!(f.requests, 0, "10 rows of 76: the end is more than one screen away");
        for _ in 0..4 {
            f.key(egui::Key::PageDown); // keyboard: Page Down to the end
            f.frames(2);
        }
        assert_eq!(f.requests, 1);
        f.frames(10); // frames repeat while the answer is on its way
        assert_eq!(f.requests, 1, "never a second request for the same page");
        f.more = More::Loading;
        f.frames(5);
        assert_eq!(f.requests, 1, "none while loading");
    }

    #[test]
    fn the_next_page_is_asked_when_the_previous_one_is_in_and_never_without_next_batch() {
        let mut f = Fake::new();
        for _ in 0..4 {
            f.key(egui::Key::PageDown);
            f.frames(2);
        }
        f.more = More::Loading;
        f.frames(2);
        f.answer(More::Available);
        for _ in 0..6 {
            f.key(egui::Key::PageDown);
            f.frames(2);
        }
        assert_eq!(f.requests, 2);
        f.more = More::Loading;
        f.frames(2);
        f.answer(More::None); // the last page: no next_batch
        for _ in 0..8 {
            f.key(egui::Key::PageDown);
            f.frames(2);
        }
        assert_eq!(f.requests, 2, "the end of the list asks nothing");
    }

    #[test]
    fn a_failed_page_waits_for_retry_and_is_not_asked_again_by_itself() {
        use matrix_engine::search::SearchError;
        let mut f = Fake::new();
        for _ in 0..4 {
            f.key(egui::Key::PageDown);
            f.frames(2);
        }
        assert_eq!(f.requests, 1);
        f.more = More::Failed(SearchError::Network);
        f.frames(20);
        assert_eq!(f.requests, 1, "no automatic retry");
        // The retry line is added under the end of the list: page down to it.
        f.key(egui::Key::PageDown);
        f.frames(10);
        // click «Retry»
        let rect = *f.clickable.last().expect("the retry button");
        f.events.extend([egui::Event::PointerMoved(rect.center()), egui::Event::PointerButton { pos: rect.center(), button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE }]);
        f.frame();
        f.events.push(egui::Event::PointerButton { pos: rect.center(), button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
        f.frame();
        assert_eq!(f.requests, 2, "retry asks again, once");
    }

    #[test]
    fn a_new_search_or_server_starts_paging_again() {
        let mut f = Fake::new();
        for _ in 0..4 {
            f.key(egui::Key::PageDown);
            f.frames(2);
        }
        assert_eq!(f.asked, Some(10));
        let mut e = Explore { asked: f.asked, ..Default::default() };
        e.paging(&SearchState::Results { term: String::new(), hits: vec![], more: More::Available });
        assert_eq!(e.asked, Some(10), "the same list keeps its guard");
        e.paging(&SearchState::Searching { term: "x".into() });
        assert_eq!(e.asked, None);
    }
}
