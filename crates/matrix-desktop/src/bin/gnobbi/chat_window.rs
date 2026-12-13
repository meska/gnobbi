//! Secondary window of one room: history and composer only, on the account's own session (no second login).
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
    pub near_top: bool,
    pub draft: String,
    pub mentions: Vec<matrix_engine::sending::Mention>,
    /// (this window has the focus, the newest message is in view) as of the last drawn frame.
    pub reading: (bool, bool),
    pub read_dirty: bool,
    pub read_after: Option<Instant>,
}

impl ChatWindow {
    pub fn new(scope: &RoomScope, draft: String) -> Self {
        let mut history = HistorySession::new();
        let pending = history.select(Some(scope.clone()));
        let messages = pending.as_ref().map(|r| DemoHistory::new(r.tag.scope().clone(), 0));
        Self { history, pending, messages, heights: Default::default(), first_visible: 0, near_top: false, draft, mentions: Vec::new(), reading: (false, false), read_dirty: true, read_after: None }
    }

    /// A page or live read that belongs to this window's history.
    pub fn apply(&mut self, result: HistoryResult) {
        let live = self.history.is_live(&result.tag);
        let events = if live { self.history.apply_live(result) } else { self.history.apply(result) };
        if let (Some(events), Some(messages)) = (events, &mut self.messages) {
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

pub fn viewport_id(root: &std::path::Path, scope: &RoomScope) -> egui::ViewportId {
    egui::ViewportId::from_hash_of(("chat-window", root, scope.room_id.as_str()))
}

/// Draws the open windows of one account. Returns a link the user clicked (the app confirms it).
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub fn show(ctx: &egui::Context, s: &mut crate::session::Session, root: &std::path::Path, variant: wallpaper::Variant, t: &DesignTokens) -> Option<matrix_desktop::SafeWebUrl> {
    if let Some(scope) = s.windows.take_raise() {
        ctx.send_viewport_cmd_to(viewport_id(root, &scope), egui::ViewportCommand::Focus);
    }
    if s.windows.is_empty() {
        return None;
    }
    // Taken out for the frame: the callback needs the session whole (send), and no window opens while it draws.
    let mut windows = std::mem::take(&mut s.windows);
    let (mut closed, mut link) = (Vec::new(), None);
    for (scope, w) in windows.iter_mut() {
        let room = s.sidebar.rooms().iter().find(|r| r.scope == *scope);
        let Some(room) = room else {
            closed.push(scope.clone());
            continue;
        };
        let name = crate::list::clean_single_line(&room.name);
        let (unread, members, tombstoned) = (room.unread, room.info.joined_members, room.info.tombstoned);
        let readers = w.messages.as_ref().map(|m| m.readers_by_row(&room.info.public_read_receipts)).unwrap_or_default();
        let builder = egui::ViewportBuilder::default();
        #[cfg(target_os = "macos")]
        let builder = crate::viewer::integrated_titlebar(builder);
        let builder = builder
            .with_title(name)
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
            let mut to_send = None;
            if !tombstoned {
                composer::panel(crate::bar(t)).show(ui, |ui| crate::dir::scope(ui, |ui| {
                    let (mut cancel, mut attach, mut poll, mut picked, mut pasted, mut voice) = (false, crate::attach::Acts::default(), false, Vec::new(), None, None);
                    to_send = composer::show(ui, composer::WINDOW, &mut w.draft, composer::Mode::Send, None, &mut cancel, &mut attach, &mut poll, &mut picked, &mut pasted, None, &mut voice, &[], &mut w.mentions, None, t);
                }));
            }
            egui::CentralPanel::default().frame(egui::Frame::NONE.fill(crate::chat_background(t))).show(ui, |ui| crate::dir::scope(ui, |ui| {
                wallpaper::paint(ui, ui.max_rect(), t, variant);
                let Some(messages) = &w.messages else { return };
                w.heights.fetch = w.fetch();
                w.heights.request = w.history.requests();
                let mut acts = timeline::Acts { auto: Some(s.auto_view()), previews: s.previews_view(), ..Default::default() };
                let (first, near_top, ..) = ui.push_id(scope.room_id.as_str(), |ui| timeline::show(ui, unread, messages.events(), messages, &mut w.heights, &s.pictures, &s.avatars, &mut acts, members, &readers, t, None, None)).inner;
                (w.first_visible, w.near_top) = (first, near_top);
                if std::mem::take(&mut w.heights.retry) && w.pending.is_none() {
                    w.pending = w.history.load_older();
                }
                link = link.take().or(acts.open_link.take());
            }));
            w.reading = (ui.input(|i| i.focused), w.heights.at_bottom);
            if let Some(body) = to_send {
                s.send_to(scope.clone(), body, None, std::mem::take(&mut w.mentions));
                w.activity(scope);
            }
        });
    }
    for scope in closed {
        if let Some(w) = windows.close(&scope) {
            s.return_draft(scope, w.draft);
        }
    }
    s.windows = windows;
    link
}
