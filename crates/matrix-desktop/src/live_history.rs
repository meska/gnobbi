//! SDK- and toolkit-free lifecycle for the selected read-only server timeline.
use matrix_domain::{EventId, RoomScope};
use matrix_engine::{
    ViewRequests,
    history::{HistoryEvent, HistoryRequest, HistoryResult},
};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HistoryStatus {
    Empty,
    Loading,
    More,
    Start,
    Failed,
}

impl HistoryStatus {
    /// Visible strip text; the keyboard shortcut and the accessible action carry no on-screen label.
    pub fn strip_label(self) -> Option<&'static str> {
        match self {
            Self::Loading => Some("Caricamento…"),
            Self::Failed => Some("Impossibile caricare · scorri o clicca per riprovare"),
            _ => None,
        }
    }
}

/// How long after new rows a room with threads is read once more.
pub const SETTLE: std::time::Duration = std::time::Duration::from_millis(1500);

type SeenEvent = (String, Option<(Option<u32>, u32, u32)>, Option<matrix_domain::Poll>, Option<matrix_engine::history::ReplyRef>, Vec<matrix_engine::history::Reaction>);

fn seen_of(event: &HistoryEvent) -> SeenEvent {
    (event.body.clone(), event.thread.as_ref().map(|t| (t.num_replies, t.unread, t.mentions)), event.poll.clone(), event.reply_to.clone(), event.reactions.clone())
}

/// A quote still waiting for its original: the room is read again shortly.
fn quote_loading(event: &HistoryEvent) -> bool {
    event.reply_to.as_ref().is_some_and(|r| r.state == matrix_engine::history::ReplyState::Loading)
}

pub struct HistorySession {
    views: ViewRequests,
    pagination_tag: Option<matrix_engine::RequestTag>,
    scope: Option<RoomScope>,
    next: Option<String>,
    status: HistoryStatus,
    confirmed_start: bool,
    /// Body, thread reply count, poll, quote and reactions: a change of any must hand the row over again.
    seen: HashMap<EventId, SeenEvent>,
    live_views: ViewRequests,
    live_pending: bool,
    dirty: bool,
    /// The open's first page has not come yet: it may have been the saved one, with the full list cancelled behind it.
    fresh: bool,
    /// One more refresh due at this time: the SDK updates a thread root's summary after the reply row.
    settle: Option<std::time::Instant>,
    live_failed: bool,
    /// Top row seen since the older page failed; a different row means the reader scrolled.
    failed_row: Option<usize>,
    /// Older-page requests started so far: the loading indicator restarts its timer when it changes.
    requests: u32,
    live_before: Option<String>,
    live_rows: Vec<HistoryEvent>,
    live_cursors: HashSet<String>,
    /// The unsent messages of the newest read, until the window takes them (`take_local`).
    local: Option<Vec<matrix_engine::history::LocalEcho>>,
    /// Rows of the saved list that the full one replaces, until the window takes them (`take_superseded`).
    superseded: Option<HashSet<EventId>>,
}
impl Default for HistorySession {
    fn default() -> Self {
        Self::new()
    }
}
impl HistorySession {
    pub fn new() -> Self {
        Self {
            views: ViewRequests::new(),
            pagination_tag: None,
            scope: None,
            next: None,
            status: HistoryStatus::Empty,
            confirmed_start: false,
            seen: HashMap::new(),
            live_views: ViewRequests::new(),
            live_pending: false,
            dirty: false,
            fresh: false,
            settle: None,
            live_failed: false,
            failed_row: None,
            requests: 0,
            live_before: None,
            live_rows: Vec::new(),
            live_cursors: HashSet::new(),
            local: None,
            superseded: None,
        }
    }
    /// None cancels on removal of the selected room. Same-room sync is a no-op.
    pub fn select(&mut self, scope: Option<RoomScope>) -> Option<HistoryRequest> {
        if self.scope == scope {
            return None;
        }
        self.views.cancel();
        self.live_views.cancel();
        self.live_pending = false;
        self.dirty = false;
        self.fresh = scope.is_some();
        self.live_failed = false;
        self.failed_row = None;
        self.live_before = None;
        self.live_rows.clear();
        self.live_cursors.clear();
        self.local = None;
        self.superseded = None;
        self.pagination_tag = None;
        self.scope = scope.clone();
        self.next = None;
        self.seen.clear();
        self.status = HistoryStatus::Empty;
        self.confirmed_start = false;
        let tag = self.views.start(scope?).ok()?;
        self.pagination_tag = Some(tag.clone());
        self.status = HistoryStatus::Loading;
        Some(HistoryRequest {
            tag,
            before: None,
            open: true,
            until: None,
        })
    }
    /// The same room on a new worker (back from the background), with its rows still on screen.
    /// The window keeps those rows, so what the new worker reads goes in as the room's newer messages, below them:
    /// opened again it would answer with older pages, which go on top and push the last shown messages up.
    pub fn reconnect(&mut self, scope: Option<RoomScope>) -> Option<HistoryRequest> {
        // Nothing shown yet (or another room): a plain opening.
        let Some(shown) = scope.clone().filter(|_| self.scope == scope && !self.seen.is_empty()) else {
            *self = Self::new();
            return self.select(scope);
        };
        // What the old worker was asked is lost with it.
        self.pagination_tag = self.views.start(shown).ok();
        self.live_views.cancel();
        (self.live_pending, self.live_failed, self.fresh) = (false, false, false);
        self.live_before = None;
        self.live_rows.clear();
        self.live_cursors.clear();
        self.superseded = None;
        if self.status == HistoryStatus::Loading {
            self.status = HistoryStatus::More;
        }
        self.dirty = true;
        self.refresh()
    }

    pub fn apply(&mut self, result: HistoryResult) -> Option<Vec<HistoryEvent>> {
        if !self.views.accepts(&result.tag) {
            return None;
        }
        match result.page {
            Ok(page) if self.views.accepts(&page.tag) => {
                // A second answer to the same request: the room's full list after the saved one. It may hold messages
                // newer than the saved ones, so it replaces them: put above, they would show out of order.
                if self.status != HistoryStatus::Loading && !page.events.is_empty() {
                    self.superseded = Some(self.seen.drain().map(|(id, _)| id).collect());
                }
                // An older page asked right after the saved one (a jump) cancels the full list behind it: read the newest rows once.
                self.dirty |= std::mem::take(&mut self.fresh);
                // An empty projection has no cursor even when the SDK has not reached the start.
                self.confirmed_start = page.next.is_none() && !page.events.is_empty();
                // An older page lists none: only the room's opening can carry some (a message left in the queue).
                if !page.local.is_empty() {
                    self.local = Some(page.local);
                }
                self.next = page.next;
                self.status = if self.next.is_some() {
                    HistoryStatus::More
                } else {
                    HistoryStatus::Start
                };
                let rows: Vec<_> = page
                    .events
                    .into_iter()
                    .filter(|event| {
                        if self.seen.contains_key(&event.event_id) {
                            return false;
                        }
                        self.seen.insert(event.event_id.clone(), seen_of(event));
                        true
                    })
                    .collect();
                if rows.iter().any(quote_loading) {
                    self.settle_soon();
                }
                Some(rows)
            }
            _ => {
                self.status = HistoryStatus::Failed;
                None
            }
        }
    }
    /// The row got this count outside a page: a later read with another one must hand the row over again.
    pub fn note_thread_count(&mut self, root: &EventId, count: Option<u32>) {
        if let Some((_, Some(thread), ..)) = self.seen.get_mut(root) {
            thread.0 = count;
        }
    }

    /// Coalesce only the selected view; later selection fetches its own current page.
    pub fn activity(&mut self, scope: &RoomScope) {
        if self.scope.as_ref() == Some(scope) {
            self.dirty = true;
            // The Timeline applies a sync batch in its own task: a read right now can still hold the
            // old body of a redacted/edited row, and nothing else would announce it again.
            self.settle_soon();
        }
    }

    /// Read the room once more shortly: our own receipt comes back through sync after the request returned.
    pub fn settle_soon(&mut self) {
        self.settle = Some(std::time::Instant::now() + SETTLE);
    }

    /// One history job at a time, without replacing the older-history cursor.
    pub fn refresh(&mut self) -> Option<HistoryRequest> {
        if self.settle.is_some_and(|at| at <= std::time::Instant::now()) {
            self.settle = None;
            self.dirty = true;
        }
        if (!self.dirty && self.live_before.is_none())
            || self.live_pending
            || self.status == HistoryStatus::Loading
        {
            return None;
        }
        let tag = self.live_views.start(self.scope.clone()?).ok()?;
        if self.live_before.is_none() {
            self.dirty = false;
        }
        self.live_pending = true;
        self.live_failed = false;
        Some(HistoryRequest {
            tag,
            before: self.live_before.clone(),
            open: false,
            until: None,
        })
    }

    /// The result answers a request of this view (a page or a live read), not another view's.
    pub fn owns(&self, tag: &matrix_engine::RequestTag) -> bool {
        self.views.accepts(tag) || self.live_views.accepts(tag)
    }

    pub fn is_live(&self, tag: &matrix_engine::RequestTag) -> bool {
        self.live_pending && self.live_views.accepts(tag)
    }

    pub fn apply_live(&mut self, result: HistoryResult) -> Option<Vec<HistoryEvent>> {
        if !self.live_pending || !self.live_views.accepts(&result.tag) {
            return None;
        }
        self.live_pending = false;
        let page = match result.page {
            Ok(page) if self.live_views.accepts(&page.tag) => page,
            _ => {
                self.live_views.cancel();
                self.live_before = None;
                self.live_rows.clear();
                self.live_cursors.clear();
                self.live_failed = true;
                return None;
            }
        };
        self.live_views.cancel();
        // Only the read of the newest page lists the unsent messages (a later one steps back through older rows).
        if self.live_before.is_none() {
            self.local = Some(page.local);
        }
        // Stop at the newest loaded ID: older unseen rows belong to pagination, not append.
        let overlap = page
            .events
            .iter()
            .rposition(|event| self.seen.contains_key(&event.event_id));
        let mut rows: Vec<_> = page
            .events
            .into_iter()
            .enumerate()
            .filter(|(index, event)| {
                overlap.is_none_or(|overlap| *index > overlap)
                    || self.seen.contains_key(&event.event_id)
            })
            .map(|(_, event)| event)
            .collect();
        rows.append(&mut self.live_rows);
        self.live_rows = rows;
        if overlap.is_none()
            && let Some(next) = page.next
        {
            if !self.live_cursors.insert(next.clone()) {
                self.live_rows.clear();
                self.live_before = None;
                self.live_cursors.clear();
                self.live_failed = true;
                return None;
            }
            self.live_before = Some(next);
            return None;
        }
        self.live_before = None;
        self.live_cursors.clear();
        // Unchanged rows are not published, yet a quote still Loading must be read again until the fetch ends.
        let loading = self.live_rows.iter().any(quote_loading);
        let published: Vec<_> = std::mem::take(&mut self.live_rows)
                .into_iter()
                .filter(|event| {
                    if self.seen.get(&event.event_id) == Some(&seen_of(event)) {
                        return false;
                    }
                    self.seen.insert(event.event_id.clone(), seen_of(event));
                    true
                })
                .collect();
        if loading {
            self.settle_soon();
        }
        // Only rooms that have threads pay for the second look (shortcut: a fixed delay, no stream).
        if !published.is_empty() && self.seen.values().any(|(_, n, ..)| n.is_some()) {
            self.settle = Some(std::time::Instant::now() + SETTLE);
        }
        Some(published)
    }

    /// The unsent messages the last page of the room's tail listed (empty: none), once.
    pub fn take_local(&mut self) -> Option<Vec<matrix_engine::history::LocalEcho>> {
        self.local.take()
    }

    /// The rows to drop before the page just applied goes in, once.
    pub fn take_superseded(&mut self) -> Option<HashSet<EventId>> {
        self.superseded.take()
    }

    /// An older page failed (not the tail read, which `load_older` cannot retry).
    pub fn older_failed(&self) -> bool { self.status == HistoryStatus::Failed && !self.live_failed }

    pub fn status(&self) -> HistoryStatus {
        if self.live_failed {
            HistoryStatus::Failed
        } else {
            self.status
        }
    }
    pub fn requests(&self) -> u32 { self.requests }
    pub fn confirmed_start(&self) -> bool { self.status() == HistoryStatus::Start && self.confirmed_start }

    /// Opaque lifecycle identity, never a server cursor or credential.
    pub fn pagination_tag(&self) -> Option<matrix_engine::RequestTag> {
        self.pagination_tag.clone()
    }
    /// Queued UI/assistive intents cannot advance a newer page or room.
    pub fn load_older_if_current(
        &mut self,
        tag: &matrix_engine::RequestTag,
    ) -> Option<HistoryRequest> {
        if !self.views.accepts(tag) {
            return None;
        }
        self.load_older()
    }
    /// The older page for a jump to a row not in memory: the engine goes back to `until` inside this one
    /// request, however far it lies (a page per round trip stalled on a slow server).
    pub fn load_older_for_jump(&mut self, until: &EventId) -> Option<HistoryRequest> {
        let mut request = self.load_older_near_top(true, 0)?;
        request.until = Some(until.clone());
        Some(request)
    }

    /// Scroll-driven paging: only from a healthy `More` state, so a failed page waits for an explicit retry.
    /// `near_top`: the reader is within the preload distance of the oldest loaded row (see the timeline).
    pub fn load_older_near_top(&mut self, near_top: bool, first_visible_row: usize) -> Option<HistoryRequest> {
        if !near_top {
            return None;
        }
        if self.status == HistoryStatus::Failed && !self.live_failed {
            // A failed page retries once per scroll, never per tick.
            if self
                .failed_row
                .replace(first_visible_row)
                .is_none_or(|row| row == first_visible_row)
            {
                return None;
            }
        } else if self.status != HistoryStatus::More {
            return None;
        }
        self.load_older()
    }

    pub fn load_older(&mut self) -> Option<HistoryRequest> {
        if self.live_failed {
            self.dirty = true;
            return None;
        }
        if self.live_pending
            || self.live_before.is_some()
            || !matches!(self.status, HistoryStatus::More | HistoryStatus::Failed)
        {
            return None;
        }
        let tag = self.views.start(self.scope.clone()?).ok()?;
        self.pagination_tag = Some(tag.clone());
        self.failed_row = None;
        self.requests = self.requests.wrapping_add(1);
        self.status = HistoryStatus::Loading;
        Some(HistoryRequest {
            tag,
            before: self.next.clone(),
            open: false,
            until: None,
        })
    }
}

#[cfg(test)]
mod owns_tests {
    use super::*;
    use matrix_domain::{AccountId, RoomId};

    #[test]
    fn a_result_belongs_to_the_view_that_asked_and_to_no_other() {
        let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!a:x") };
        let (mut main, mut window) = (HistorySession::new(), HistorySession::new());
        let main_tag = main.select(Some(scope.clone())).unwrap().tag;
        let window_tag = window.select(Some(scope)).unwrap().tag;
        assert!(main.owns(&main_tag) && !main.owns(&window_tag));
        assert!(window.owns(&window_tag) && !window.owns(&main_tag));
    }
}
