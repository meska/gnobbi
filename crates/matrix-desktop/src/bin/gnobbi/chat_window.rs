//! Secondary window of one room: header, history and composer, on the account's own session (no second login).
//! Immediate viewport: it draws with `&mut Session`, so the timeline and the composer are the main window's own.
use crate::timeline;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use crate::{composer, wallpaper};
use eframe::egui;
use matrix_desktop::{DemoHistory, HistorySession};
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use matrix_desktop::DesignTokens;
use matrix_domain::RoomScope;
use matrix_engine::history::{HistoryRequest, HistoryResult};
use std::time::{Duration, Instant};

/// A burst of messages sends one receipt: it waits until the room has been quiet this long.
pub const READ_DEBOUNCE: Duration = Duration::from_millis(500);

pub struct ChatWindow {
    pub history: HistorySession,
    pub pending: Option<HistoryRequest>,
    pub messages: Option<DemoHistory>,
    pub heights: timeline::Heights,
    pub first_visible: usize,
    pub threads: crate::session::ThreadAsk,
    pub near_top: bool,
    pub draft: String,
    pub mentions: Vec<matrix_engine::sending::Mention>,
    /// (this window has the focus, the newest message is in view) as of the last drawn frame.
    pub reading: (bool, bool),
    pub read_dirty: bool,
    pub read_after: Option<Instant>,
    /// Info and search panels of this window (the main window's are the session's).
    pub info_open: bool,
    pub search_open: bool,
    pub search_term: String,
    /// Files and voice note waiting to go out from this window's composer (not the main window's).
    pub attachment: Option<crate::attach::Pending>,
    /// The «New poll» dialog is open in this window, and what is typed in it.
    pub poll_open: bool,
    pub poll_form: crate::poll::Form,
    /// The moderation button of the member card waiting for its second click.
    pub confirm: Option<&'static str>,
    /// What this window's Info panel reads about its room; empty again when the panel closes.
    pub info: InfoData,
}

/// The Info panel of a window: the main window keeps the same things in the session, about its own room.
#[derive(Default)]
pub struct InfoData {
    pub members: Option<crate::members::MemberList>,
    pub members_failed: bool,
    /// Joined count the member list was asked for; `None`: not asked.
    pub members_requested: Option<u64>,
    pub members_page: bool,
    pub member_query: String,
    pub admin: Option<crate::members::Admin>,
    pub aliases: Option<matrix_engine::alias::RoomAliases>,
    pub aliases_requested: bool,
    pub alias_error: Option<&'static str>,
    pub alias_input: String,
    /// Debug mode «Cache»: asked once (inner `None`: still loading).
    pub room_cache: Option<Option<matrix_engine::room_cache::RoomCache>>,
}

impl ChatWindow {
    pub fn new(scope: &RoomScope, draft: String) -> Self {
        let mut history = HistorySession::new();
        let pending = history.select(Some(scope.clone()));
        let messages = pending.as_ref().map(|r| DemoHistory::new(r.tag.scope().clone(), 0));
        Self { history, pending, messages, heights: Default::default(), first_visible: 0, threads: Default::default(), near_top: false, draft, mentions: Vec::new(), reading: (false, false), read_dirty: true, read_after: None, info_open: false, search_open: false, search_term: String::new(), attachment: None, poll_open: false, poll_form: Default::default(), confirm: None, info: Default::default() }
    }

    /// Reads the room from the start again: the rows held may no longer be what the room shows.
    pub fn reload(&mut self, scope: &RoomScope) {
        self.history = HistorySession::new();
        self.pending = self.history.select(Some(scope.clone()));
        self.messages = self.pending.as_ref().map(|r| DemoHistory::new(r.tag.scope().clone(), 0));
        self.heights = Default::default();
    }

    /// A page or live read that belongs to this window's history.
    pub fn apply(&mut self, result: HistoryResult) {
        let live = self.history.is_live(&result.tag);
        let events = if live { self.history.apply_live(result) } else { self.history.apply(result) };
        if let (Some(events), Some(messages)) = (events, &mut self.messages) {
            if let Some(saved) = self.history.take_superseded() { messages.forget_server(&saved); }
            if live { messages.refresh_server(events); } else { messages.prepend_server(events); }
        }
        if let (Some(local), Some(messages)) = (self.history.take_local(), &mut self.messages) {
            messages.project_local(local);
        }
        if !live {
            // The next page waits for a frame drawn after this one.
            (self.first_visible, self.near_top) = (usize::MAX, false);
        }
    }

    pub fn activity(&mut self, scope: &RoomScope) {
        self.history.activity(scope);
        self.threads.activity();
        self.read_dirty = true;
        self.read_after = Some(Instant::now() + READ_DEBOUNCE);
    }

    /// The next history request, if one is due and none waits for the route.
    pub fn next_request(&mut self) {
        if self.pending.is_none() {
            self.pending = self.history.refresh();
        }
        if self.pending.is_none() && self.messages.is_some() {
            self.pending = self.history.load_older_near_top(self.near_top, self.first_visible);
        }
    }

    pub fn fetch(&self) -> crate::loading::Fetch {
        use matrix_desktop::HistoryStatus::*;
        match self.history.status() {
            Loading => crate::loading::Fetch::Busy,
            Failed => crate::loading::Fetch::Failed,
            More if self.messages.as_ref().is_some_and(|m| m.events().is_empty()) => crate::loading::Fetch::Busy,
            _ => crate::loading::Fetch::Done,
        }
    }

    /// The read receipt is due: window focused, newest message in view, quiet for the debounce.
    pub fn read_due(&self) -> bool {
        let (focused, at_bottom) = self.reading;
        self.read_dirty && focused && at_bottom && self.messages.is_some() && self.read_after.is_none_or(|at| Instant::now() >= at)
    }
}

/// «Search in room» of a window: the loaded messages that contain `term` (the engine's search follows the main window's room only).
/// shortcut: no engine search and no jump to a hit, a window searches what it has loaded; upgrade when the engine takes a scope per search.
fn local_search(messages: &DemoHistory, term: &str) -> matrix_engine::operations::MessageSearchState {
    use matrix_engine::operations::{MessageHit, MessageSearchState as S, MessageSource};
    let term = term.trim();
    if term.is_empty() { return S::Idle; }
    let needle = term.to_lowercase();
    let hits: Vec<MessageHit> = messages.events().iter().rev().filter(|e| !e.redacted && e.text.to_lowercase().contains(&needle)).filter_map(|e| {
        let matrix_domain::TimelineId::Server(id) = &e.id.id else { return None };
        let excerpt: String = e.text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect();
        let lower = excerpt.to_lowercase();
        // Lowercasing can change byte lengths: marks only when the offsets still line up.
        let matches = if lower.len() == excerpt.len() { lower.match_indices(&needle).map(|(i, m)| i..i + m.len()).collect() } else { Vec::new() };
        let sender = e.sender.as_ref();
        Some(MessageHit { room_id: e.id.scope.room_id.as_str().to_owned(), event_id: id.as_str().to_owned(), sender: sender.map_or_else(String::new, |s| s.id.clone()), sender_name: sender.map_or_else(String::new, |s| s.name.clone().unwrap_or_else(|| s.id.clone())), ts: e.timestamp_ms, excerpt, matches, thread_root: None })
    }).collect();
    let term = term.to_owned();
    if hits.is_empty() { S::NoResults { term, source: MessageSource::LocalCache } } else { S::Results { term, source: MessageSource::LocalCache, hits, more: matrix_engine::operations::MoreHits::None, partial: false } }
}

pub fn viewport_id(root: &std::path::Path, scope: &RoomScope) -> egui::ViewportId {
    egui::ViewportId::from_hash_of(("chat-window", root, scope.room_id.as_str()))
}

/// The card of a sender clicked in this window. Its actions that only the main window can show (verification, the jump to
/// the read receipt) are not offered.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn member_card(ui: &mut egui::Ui, s: &mut crate::session::Session, w: &mut ChatWindow, t: &DesignTokens) {
    use crate::info::ProfileAction;
    let (Some((id, profile)), Some(scope)) = (s.profile.clone(), s.profile_window.clone()) else { return };
    let (mut close, mut flip, mut moderation, mut action) = (false, None, None, None);
    let mut rights = s.rights.clone();
    if let Some(r) = &mut rights { r.read_receipt = None; }
    let picture = s.profile_picture(profile.avatar.as_deref());
    let copy_json = crate::info::user_copy(s.developer, &id, Some(&profile), rights.as_ref(), s.presence.get(&id).and_then(|(_, x)| *x));
    crate::layout::side_panel(ui, "member", Some(300.), 0., |ui, width, _| { crate::dir::panel_end("member").exact_size(width).resizable(false).show_separator_line(false).frame(crate::bar(t)).show(ui, |ui| crate::dir::scope(ui, |ui| {
        flip = crate::info::card(ui, &id, s.statuses.get(&id).map(String::as_str), &profile, rights.as_ref(), s.profile_failed, s.moderation_failed, s.moderating, s.new_failed, id == s.user, false, &picture, &mut action, &mut w.confirm, &mut moderation, &mut close, copy_json.as_deref(), &crate::list::AccountMark::of(s), t);
    })); });
    match action {
        Some(ProfileAction::Message) => s.start_dm(id.clone()),
        Some(ProfileAction::Mention) => {
            crate::session::append_profile_mention(&mut w.draft, &mut w.mentions, id.clone(), &profile.name);
            close = true;
        }
        Some(ProfileAction::Picture) => if let Some(mxc) = &profile.avatar {
            s.open_avatar_viewer(mxc, profile.name.clone());
            if let Some(viewer) = &mut s.viewer { viewer.window = Some(scope); }
        },
        Some(ProfileAction::Verify | ProfileAction::ReadReceipt) | None => {}
    }
    if let Some(action) = moderation { s.moderate(id.clone(), action); }
    if let Some(ignore) = flip { s.set_ignored(id, ignore); }
    if close { s.profile = None; }
}

/// Draws the open windows of one account. Returns a link the user clicked (the app confirms it).
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub fn show(ctx: &egui::Context, s: &mut crate::session::Session, root: &std::path::Path, prefs: &matrix_desktop::Preferences, #[cfg_attr(not(feature = "mt-local"), allow(unused_variables))] dirs: Option<&matrix_desktop::AppDirs>, t: &DesignTokens) -> Option<matrix_desktop::SafeWebUrl> {
    if let Some(scope) = s.windows.take_raise() {
        ctx.send_viewport_cmd_to(viewport_id(root, &scope), egui::ViewportCommand::Focus);
    }
    if s.windows.is_empty() {
        return None;
    }
    // Taken out for the frame: the callback needs the session whole (send), and no window opens while it draws.
    let mut windows = std::mem::take(&mut s.windows);
    let (mut closed, mut link) = (Vec::new(), None);
    // What a window's composer asked for that needs the window back in the session (it is taken out while it draws).
    let mut deferred: Vec<(RoomScope, Option<composer::Pasted>, crate::attach::Acts, Option<composer::VoiceAct>)> = Vec::new();
    // What was clicked among the messages: the session finds a message's room in the windows, so they must be back first.
    let mut clicked: Vec<(RoomScope, timeline::Acts, Option<(matrix_domain::EventId, String)>)> = Vec::new();
    // Members clicked in an Info panel, opened once the windows are back.
    let mut opened: Vec<(RoomScope, String)> = Vec::new();
    for (scope, w) in windows.iter_mut() {
        let room = s.sidebar.rooms().iter().find(|r| r.scope == *scope);
        let Some(room) = room else {
            closed.push(scope.clone());
            continue;
        };
        let name = crate::list::clean_single_line(&room.name);
        let (unread, members, tombstoned) = (room.unread, room.info.joined_members, room.info.tombstoned);
        // «Status messages» and «Hide deleted messages», as the main window applies them to its own timeline.
        if let Some(messages) = &mut w.messages {
            let hide = s.status_choices.get(scope.room_id.as_str()).hides(prefs.show_status);
            // Not `||`: both projections must run.
            if messages.set_hide_redacted(prefs.hide_redacted) | messages.set_hide_status(hide) {
                let restore = w.heights.restore.take();
                w.heights = Default::default();
                w.heights.restore = restore;
            }
        }
        let readers = w.messages.as_ref().map(|m| m.readers_by_row(&room.info.public_read_receipts)).unwrap_or_default();
        let builder = egui::ViewportBuilder::default();
        #[cfg(target_os = "macos")]
        let builder = crate::viewer::integrated_titlebar(builder);
        let builder = builder
            .with_title(name.clone())
            .with_app_id(matrix_desktop::app_id::APP_ID)
            .with_inner_size([520., 700.])
            .with_min_inner_size([360., 240.]);
        ctx.show_viewport_immediate(viewport_id(root, scope), builder, |ui, _| {
            if ui.input(|i| i.viewport().close_requested()) {
                closed.push(scope.clone());
                return;
            }
            #[cfg(target_os = "macos")]
            crate::viewer::titlebar_strip(ui, crate::list::rgb(t.surface));
            let panels = (w.info_open, w.search_open);
            egui::Panel::top("header").exact_size(t.header).show_separator_line(false).frame(crate::bar(t)).show(ui, |ui| crate::dir::scope(ui, |ui| ui.horizontal_centered(|ui| {
                ui.add_space(16.);
                crate::room_head(ui, t, Some(&mut *s), Some(scope), &name, true, true, false, (&mut w.info_open, &mut w.search_open));
            })));
            // Info or search asked while the member card covers their place: the card goes.
            if panels != (w.info_open, w.search_open) && s.profile_window.as_ref() == Some(scope) { s.profile = None; }
            let mut to_send = None;
            if !tombstoned {
                composer::panel(crate::bar(t), false).show(ui, |ui| crate::dir::scope(ui, |ui| {
                    let target = crate::session::Target::Window(scope.clone());
                    let (mut attach, mut poll, mut picked, mut pasted, mut voice) = (crate::attach::Acts::default(), false, Vec::new(), None, None);
                    let mut stop = None;
                    for u in s.uploads_of(scope) {
                        if ui.push_id(("upload", u.id.as_str()), |ui| crate::media_cards::upload_card(ui, &u.name, u.sent, u.total, t)).inner { stop = Some(u.id.clone()); }
                    }
                    let recording = s.recording(&target);
                    to_send = composer::show(ui, &format!("{}{}", composer::WINDOW, scope.room_id.as_str()), &mut w.draft, composer::Mode::Send, w.attachment.as_mut(), &mut attach, &mut poll, &mut picked, &mut pasted, recording, &mut voice, &[], &mut w.mentions, Some((&mut s.stickers, &s.avatars)), t);
                    if let Some(id) = stop { s.cancel_upload(&id); }
                    w.poll_open |= poll;
                    // Files dropped on this window and the ones picked in its menu go to its room.
                    let dropped: Vec<_> = ui.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
                    s.attach_all(&dropped, target.clone());
                    s.attach_all(&picked, target);
                    if let Some(sticker) = s.stickers.chosen.take() {
                        w.heights.go_bottom = true;
                        s.send_sticker_to(scope.clone(), sticker);
                    }
                    deferred.push((scope.clone(), pasted, attach, voice));
                }));
            }
            if w.poll_open && let Some(done) = crate::poll::show(ui.ctx(), &mut w.poll_form, t) {
                w.poll_open = false;
                if let Some(draft) = done { s.send_poll(scope.clone(), draft); }
            }
            // Info closed (or search opened) over the media view: it goes, and the engine stops reading for it.
            if !w.info_open && s.window_view() == Some(scope) { s.close_shared(scope.clone()); }
            // Info and search of this window's room, inside the window (the main window's panels and flags stay as they are).
            if s.profile_window.as_ref() == Some(scope) && s.profile.is_some() {
                member_card(ui, s, w, t);
            } else if w.info_open && s.window_view() == Some(scope) {
                // Three columns: the panel is as narrow as a phone.
                let direct = s.shared.as_ref().is_some_and(|x| x.direct);
                link = link.take().or(crate::layout::side_panel(ui, "shared", Some(300.), 0., |ui, width, _| s.shared_view(ui, width, false, crate::shared::columns(true), t)));
                if direct && s.window_view() != Some(scope) { w.info_open = false; }
                if s.calendar_window() == Some(scope) && let Some(cal) = &mut s.date.calendar && let Some(action) = crate::calendar::show(ui.ctx(), cal, t) {
                    s.calendar_action(action, false);
                }
            } else if w.info_open {
                let (mut out, mut alias_action, mut back, mut ask_version) = (crate::info::Out::default(), None, false, false);
                crate::layout::side_panel(ui, "info", Some(300.), 0., |ui, width, _| { crate::dir::panel_end("info").exact_size(width).resizable(false).show_separator_line(false).frame(crate::bar(t)).show(ui, |ui| crate::dir::scope(ui, |ui| {
                    let Some(room) = s.sidebar.rooms().iter().find(|r| r.scope == *scope) else { return };
                    let p = &mut w.info;
                    let admin = p.admin.as_ref();
                    if p.members_page && let Some(list) = p.members.as_mut() {
                        let page = crate::members::page(ui, list, &mut p.member_query, None, admin, &s.user, &s.avatars, t);
                        (out.member, back) = (page.act, page.back);
                        return;
                    }
                    let room_id = scope.room_id.as_str().to_owned();
                    let mut status = s.status_choices.get(&room_id);
                    let was = status;
                    let hidden = w.messages.as_ref().map_or(0, |m| m.hidden_status_count());
                    let upgrade = matrix_engine::upgrade_offered(room.info.upgradable_from.as_deref(), s.recommended_version.as_deref());
                    let mut aliases = crate::info::AliasView { data: p.aliases.as_ref(), error: p.alias_error, input: &mut p.alias_input, action: None };
                    let developer = s.developer.then(|| p.room_cache.as_ref().and_then(|c| c.as_ref()));
                    out = crate::info::show(ui, room, p.members.as_ref(), p.members_failed, admin, s.knocks.as_mut().filter(|k| k.scope == *scope), &s.user, room.info.dm_user_id.as_deref().and_then(|u| s.statuses.get(u)).map(String::as_str), &mut aliases, (&mut status, hidden), upgrade, developer, &s.avatars, None, t);
                    alias_action = aliases.action.take();
                    ask_version = room.info.upgradable_from.is_some();
                    if status != was {
                        s.status_choices.set(&room_id, status);
                        ui.ctx().request_repaint(); // the timeline is filtered at the start of the next frame
                    }
                })); });
                w.info.members_page = (w.info.members_page && !back) || out.members_page;
                if out.retry_members { (w.info.members_failed, w.info.members_requested) = (false, None); }
                link = link.take().or(out.open_link);
                match out.member {
                    // Opened once the windows are back: the card takes the name from this window's list.
                    Some(crate::members::Act::Profile(user)) => { w.confirm = None; opened.push((scope.clone(), user)); }
                    Some(crate::members::Act::Retry) => {
                        w.info.members_requested = None;
                        if let Some(list) = &mut w.info.members { list.failed = false; }
                    }
                    Some(act) => if let Some(admin) = &mut w.info.admin { s.admin_act(admin, act); },
                    None => {}
                }
                if let Some(action) = alias_action { w.info.alias_error = None; s.alias_action_in(scope.clone(), action); }
                if let Some(act) = out.knock { s.knock_act(act); }
                if out.copy_state { s.request_room_state(scope.clone()); }
                if out.edit {
                    s.open_edit_of(scope);
                    if let Some(e) = &mut s.edit { e.in_window = true; }
                }
                if out.report { s.report = Some(crate::report::Dialog { in_window: true, ..crate::report::Dialog::new(scope.clone(), None, String::new()) }); }
                if out.upgrade { s.upgrade = Some(crate::upgrade::Dialog { scope: scope.clone(), busy: false, error: None, in_window: true }); }
                if ask_version { s.ask_recommended_version(); }
                if out.shared { s.open_shared_in(scope.clone(), crate::shared::Tab::Photos, true); }
                if let Some(admin) = &mut w.info.admin { crate::members::dialogs(ui.ctx(), s, admin, t); }
            } else if w.search_open {
                let state = local_search(w.messages.as_ref().unwrap_or(&DemoHistory::new(scope.clone(), 0)), &w.search_term);
                crate::layout::side_panel(ui, "search", Some(300.), 0., |ui, width, _| { crate::dir::panel_end("search").exact_size(width).resizable(false).show_separator_line(false).frame(crate::bar(t)).show(ui, |ui| crate::dir::scope(ui, |ui| {
                    crate::info::search(ui, &mut w.search_term, &state, &mut false, None, None, t);
                    // This window has no jump to a result yet: no pointing hand over the rows.
                    if ui.rect_contains_pointer(ui.max_rect()) && ui.ctx().output(|o| o.cursor_icon) == egui::CursorIcon::PointingHand {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Default);
                    }
                })); });
            }
            // After the side panels: the bar takes the chat's column only.
            #[cfg(feature = "mt-local")]
            if let (Some(dirs), Some(messages)) = (dirs, &w.messages) {
                s.translate.top_bar_ui(ui, prefs, dirs, scope, messages.events().iter(), t);
            }
            egui::CentralPanel::default().frame(egui::Frame::NONE.fill(crate::chat_background(t))).show(ui, |ui| crate::dir::scope(ui, |ui| {
                wallpaper::paint(ui, ui.max_rect(), t, prefs.wallpaper);
                let Some(messages) = &w.messages else { return };
                w.heights.fetch = w.fetch();
                w.heights.request = w.history.requests();
                let mut acts = timeline::Acts { #[cfg(feature = "stt-whisper")] speech: s.speech.frame(), #[cfg(feature = "mt-local")] translate: s.translate.frame(), now_playing: s.audio_now(), wishes: s.ops.wishes().to_vec(), transfer: s.transfer(), saved: s.saved_ids(), auto: Some(s.auto_view()), previews: s.previews_view(), origin_labels: s.origin_labels, ..Default::default() };
                #[cfg(feature = "calls")]
                { acts.calls = s.call_offer(s.sidebar.rooms().iter().find(|r| r.scope == *scope)); }
                let (first, near_top, _, save, _) = ui.push_id(scope.room_id.as_str(), |ui| timeline::show(ui, unread, messages.events(), messages, &mut w.heights, &s.pictures, &s.avatars, &mut acts, members, &readers, t, None, None)).inner;
                (w.first_visible, w.near_top) = (first, near_top);
                w.threads.seen = std::mem::take(&mut acts.thread_seen);
                if w.threads.changed() { ui.ctx().request_repaint(); }
                if std::mem::take(&mut w.heights.retry) && w.pending.is_none() {
                    w.pending = w.history.load_older();
                }
                #[cfg(feature = "mt-local")]
                s.translate.take(std::mem::take(&mut acts.translate));
                link = link.take().or(acts.open_link.take());
                // The same actions as in the main window, for this window's room.
                if acts.profile.is_some() { w.confirm = None; }
                s.reaction_acts_in(Some(scope), std::mem::take(&mut acts.react), ui.ctx(), t);
                clicked.push((scope.clone(), acts, save));
            }));
            w.reading = (ui.input(|i| i.focused), w.heights.at_bottom);
            if let Some(body) = to_send {
                s.send_to(scope.clone(), body, w.attachment.take(), std::mem::take(&mut w.mentions));
                w.activity(scope);
            }
            if s.viewer_window() == Some(scope) { s.show_viewer_in(ui.ctx(), w.messages.as_ref()); }
            crate::roomedit::window(ui.ctx(), s, Some(scope), t);
            crate::report::window(ui.ctx(), s, Some(scope), t);
            crate::upgrade::window(ui.ctx(), s, Some(scope), t);
        });
    }
    for scope in closed {
        if s.recording(&crate::session::Target::Window(scope.clone())).is_some() { s.stop_recording(false); }
        if s.viewer_window() == Some(&scope) { s.close_viewer(); }
        if s.window_view() == Some(&scope) { s.close_shared(scope.clone()); }
        if s.profile_window.as_ref() == Some(&scope) { (s.profile, s.profile_window) = (None, None); }
        // Its dialogs would be left open with nobody drawing them.
        if s.edit.as_ref().is_some_and(|d| d.in_window && d.scope == scope) { s.edit = None; }
        if s.report.as_ref().is_some_and(|d| d.in_window && d.scope == scope) { s.report = None; }
        if s.upgrade.as_ref().is_some_and(|d| d.in_window && d.scope == scope) { s.upgrade = None; }
        if let Some(w) = windows.close(&scope) {
            s.return_draft(scope, w.draft);
        }
    }
    s.windows = windows;
    for (scope, user) in opened { s.open_profile_in(scope, user); }
    for (scope, mut acts, save) in clicked {
        if let Some((id, name)) = save { s.save(ctx, id, &name); }
        if let Some((id, video, name)) = acts.picture.take() { s.open_viewer_in(scope.clone(), id, video, name); }
        if let Some(id) = acts.retry.take() { s.retry_send(&id); }
        if let Some((id, kind)) = acts.fetch.take() { s.fetch_media(id, kind); }
        if let Some((id, name)) = acts.open_file.take() { s.open_file(id, name); }
        if let Some((id, name)) = acts.share_file.take() { s.share_file(id, name); }
        if let Some(id) = acts.reveal_file.take() { s.reveal_file(&id); }
        if std::mem::take(&mut acts.cancel_transfer) { s.cancel_transfer(); }
        if let Some(user) = acts.profile.take() { s.open_profile_in(scope.clone(), user); }
        if let Some(id) = acts.play.take() { s.play_audio(id); }
        #[cfg(feature = "calls")]
        if let Some((id, answer)) = acts.call.take() {
            s.press_call_row(scope.room_id.as_str(), &id, answer);
            // The call's card and bar are the main window's.
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
        }
        #[cfg(feature = "stt-whisper")]
        if let Some((id, press)) = acts.speech.action.take() { s.speech_act(id, press, ctx); }
        if let Some((id, frac, phase)) = acts.scrub.take() { s.scrub_audio(&id, frac, phase); }
    }
    for (scope, pasted, acts, voice) in deferred {
        let target = crate::session::Target::Window(scope);
        if let Some(image) = pasted { s.attach_image(image, target.clone()); }
        s.attach_acts(&acts, target.clone());
        match voice {
            Some(composer::VoiceAct::Start) => s.start_recording(target, ctx),
            Some(composer::VoiceAct::Send) => s.stop_recording(true),
            Some(composer::VoiceAct::Cancel) => s.stop_recording(false),
            None => {}
        }
    }
    link
}

#[cfg(test)]
mod tests {
    use matrix_engine::operations::MessageSearchState as S;

    #[test]
    fn a_window_search_finds_the_loaded_messages_case_blind() {
        let mut row = crate::timeline::test_media("$a:t.invalid", matrix_engine::history::MediaKind::Image, "x", None);
        row.text = "Holiday photo".into();
        let h = matrix_desktop::DemoHistory::seeded(row.id.scope.clone(), row);
        assert!(matches!(super::local_search(&h, " "), S::Idle));
        assert!(matches!(super::local_search(&h, "zzz"), S::NoResults { .. }));
        let S::Results { hits, .. } = super::local_search(&h, "HOLIDAY") else { panic!("hit expected") };
        assert_eq!((hits.len(), hits[0].matches.clone()), (1, vec![0..7]));
    }
}
