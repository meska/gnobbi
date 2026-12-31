use crate::ROOMS;
use crate::i18n;
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::RoomListDiff;

/// Presentation row, either explicit offline fixture or server projection.
pub struct SidebarRoom {
    pub scope: RoomScope,
    pub name: String,
    pub initials: String,
    pub preview: String,
    pub time: &'static str,
    pub color: u32,
    pub unread: u64,
    pub info: matrix_engine::RoomInfo,
}

impl SidebarRoom {
    /// Right-hand stamp of the row: from the last event, else the offline fixture's; None shows nothing.
    pub fn stamp(&self) -> Option<String> {
        crate::time_fmt::last_message_stamp(self.info.last_event_ts)
            .or_else(|| (!self.time.is_empty()).then(|| self.time.to_owned()))
    }

    /// Screen-reader form of `stamp()`.
    pub fn stamp_spoken(&self) -> Option<String> {
        match self.info.last_event_ts {
            Some(ms) => Some(crate::time_fmt::last_message_spoken_ms(ms)),
            None => self.stamp().map(|s| crate::time_fmt::last_message_spoken(&s)),
        }
    }

    /// Pinned (`m.favourite`) row: it carries the pin where the unread badge goes.
    pub fn pinned(&self) -> bool {
        !self.info.pending() && self.info.tags.iter().any(|t| t == FAVOURITE)
    }

    /// Low-priority row (never also pinned: pinned wins when another client set both).
    pub fn low_priority(&self) -> bool {
        !self.info.pending() && !self.pinned() && self.info.tags.iter().any(|t| t == LOW_PRIORITY)
    }
}

/// Session-local navigation projection. `Some` is a joined Matrix Space, not a local folder.
pub struct NavigationEntry {
    pub scope: Option<RoomScope>,
    pub name: String,
    pub unread: u64,
    pub mentions: u64,
    pub selected: bool,
    /// mxc URI of the space avatar; None for «Tutte» and for spaces without one.
    pub avatar: Option<String>,
}

fn next_revision() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

const FAVOURITE: &str = "m.favourite";
const LOW_PRIORITY: &str = "m.lowpriority";

/// Label of a tag: the part after `u.`, or the Italian name of the two standard ones.
pub fn group_label(tag: &str) -> String {
    match tag {
        "m.favourite" => crate::i18n::t("Favorites").into(),
        "m.lowpriority" => crate::i18n::t("Low priority").into(),
        _ => tag.strip_prefix("u.").unwrap_or(tag).to_owned(),
    }
}

/// Where the answer to an invitation stands; drives the buttons of its row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InviteState {
    Idle,
    /// «Rifiuta» was clicked once: the next one leaves the room.
    ConfirmReject,
    Busy,
    /// The last answer failed; «Accetta» / «Rifiuta» try again.
    Failed,
}

pub enum Navigation {
    Previous,
    Next,
    First,
    Last,
}

pub struct Sidebar {
    navigation_revision: u64,
    navigation_context: Option<(AccountId, bool)>,
    navigation_visibility: (bool, bool, bool),
    account_id: AccountId,
    rooms: Vec<SidebarRoom>,
    /// Position of each room in the `RoomListService` order (most recent first).
    order: std::collections::HashMap<RoomScope, usize>,
    visible: Vec<usize>,
    query: String,
    space: Option<RoomScope>,
    /// «Non lette» view: only joined rooms with unread messages or a manual mark. Exclusive with `space`.
    unread_view: bool,
    selected: Option<usize>,
    /// The open chat was just left: the panel stays empty until the user picks one (no automatic first pick).
    emptied: bool,
    /// Explicit choices; the automatic first pick and `select_outside_view` do not count.
    picks: u64,
    keyboard_focus: Option<RoomScope>,
    /// Invitations whose answer is on its way, and those whose last answer failed.
    answering: std::collections::HashSet<RoomScope>,
    failed: std::collections::HashSet<RoomScope>,
    reject_armed: Option<RoomScope>,
    /// The room whose last «Esci» failed, with the one-line reason shown in its row.
    leave_error: Option<(RoomScope, &'static str)>,
    /// The tag toggle in flight: the room and ALL its tags and pin order before the optimistic flip.
    tag: Option<(RoomScope, Vec<String>, Option<u64>)>,
    /// Rooms and spaces whose leave request is in flight: the row is dimmed and no second request goes out.
    leaving: std::collections::HashSet<RoomScope>,
    /// One-line reason of the last failed toggle, until the next one.
    tag_error: Option<&'static str>,
    /// A notification-mode write in flight: the room and the mode it had before.
    mode: Option<(RoomScope, matrix_domain::notifications::RoomNotifyMode)>,
    mode_error: Option<&'static str>,
    /// Rooms in «Non lette» and unread messages of the unmuted rooms, kept up to date by `refresh_counts` (read every frame by the rail).
    counts: (u64, u64),
    /// Changes (globally unique) whenever a room or a count does: the merged multi-account list is rebuilt only then.
    revision: u64,
    /// Every id under each joined space, at any depth; dropped only when a room comes or goes or a space's children change.
    reach: std::cell::OnceCell<std::collections::HashMap<RoomId, std::collections::HashSet<RoomId>>>,
    /// Directory names of the rooms the user asked to enter: a request has no room state, so its row would show the id.
    request_names: std::collections::HashMap<RoomId, String>,
    /// Rooms a joined room replaces (`room_chain::superseded`): out of the list and the counters; rebuilt by `refresh_counts`.
    replaced: std::collections::HashSet<RoomId>,
}

/// Ids reachable from `root` through `children` (rooms and subspaces, any depth), once each; a cycle ends at the visited set.
/// `root` is in the result only when a cycle leads back to it.
pub fn descendants<'a>(root: &'a RoomId, children: &std::collections::HashMap<&'a RoomId, &'a [RoomId]>) -> std::collections::HashSet<RoomId> {
    let (mut seen, mut todo) = (std::collections::HashSet::new(), vec![root]);
    while let Some(space) = todo.pop() {
        for child in children.get(space).copied().unwrap_or_default() {
            if seen.insert(child.clone()) {
                todo.push(child);
            }
        }
    }
    seen
}

impl Sidebar {
    fn reach(&self) -> &std::collections::HashMap<RoomId, std::collections::HashSet<RoomId>> {
        self.reach.get_or_init(|| {
            let children: std::collections::HashMap<_, _> = self.spaces().map(|s| (&s.scope.room_id, s.info.children.as_slice())).collect();
            children.keys().map(|&id| (id.clone(), descendants(id, &children))).collect()
        })
    }

    pub fn connected(account_id: AccountId) -> Self {
        Self {
            navigation_revision: 0,
            navigation_context: None,
            navigation_visibility: (true, true, false),
            account_id,
            rooms: Vec::new(),
            order: std::collections::HashMap::new(),
            visible: Vec::new(),
            query: String::new(),
            selected: None,
            emptied: false,
            picks: 0,
            keyboard_focus: None,
            space: None,
            unread_view: false,
            answering: Default::default(),
            failed: Default::default(),
            reject_armed: None,
            leave_error: None,
            leaving: Default::default(),
            tag: None,
            tag_error: None,
            mode: None,
            mode_error: None,
            counts: (0, 0),
            revision: next_revision(),
            reach: Default::default(),
            request_names: Default::default(),
            replaced: Default::default(),
        }
    }

    pub fn apply_diff(&mut self, diff: RoomListDiff) -> bool {
        let summary = match diff {
            RoomListDiff::Upsert(summary) => summary,
            RoomListDiff::Remove(scope) => {
                if scope.account_id != self.account_id {
                    return false;
                }
                let selected = self.selected.map(|i| self.rooms[i].scope.clone());
                self.answering.remove(&scope);
                self.failed.remove(&scope);
                let old_len = self.rooms.len();
                self.rooms.retain(|room| room.scope != scope);
                if old_len != self.rooms.len() {
                    self.reach.take();
                    self.retire_navigation();
                }
                self.selected = selected
                    .and_then(|scope| self.rooms.iter().position(|room| room.scope == scope));
                self.set_query(&self.query.clone());
                // Fallback: first visible row, never a space (spaces are not in `visible`). Not after the open chat was left: the panel stays empty.
                if self.selected.is_none() && !self.emptied {
                    self.selected = self.visible.first().copied();
                }
                return old_len != self.rooms.len();
            }
        };
        if summary.scope.account_id != self.account_id {
            return false;
        }
        if !summary.info.pending() {
            self.answering.remove(&summary.scope);
            self.failed.remove(&summary.scope);
        }
        let name = match self.request_names.get(&summary.scope.room_id) {
            Some(known) if summary.info.knocked && summary.name == summary.scope.room_id.as_str() => known.clone(),
            _ => summary.name,
        };
        let row = SidebarRoom {
            scope: summary.scope,
            initials: name.chars().take(2).collect(),
            name,
            preview: summary.info.preview.clone().unwrap_or_default(),
            time: "",
            color: crate::AVATAR_FALLBACK,
            unread: summary.unread,
            info: summary.info,
        };
        let visible = self.visible.clone();
        if let Some(index) = self.rooms.iter().position(|room| room.scope == row.scope) {
            if self.rooms[index].info.is_space != row.info.is_space || self.rooms[index].info.pending() != row.info.pending() || self.rooms[index].info.children != row.info.children {
                self.reach.take();
            }
            if self.rooms[index].info.is_space != row.info.is_space {
                self.retire_navigation();
            }
            self.rooms[index] = row;
        } else {
            self.reach.take();
            if row.info.is_space {
                self.retire_navigation();
            }
            self.rooms.push(row);
        }
        self.set_query(&self.query.clone());
        if self.selected.is_none() && !self.emptied {
            self.selected = self.visible.first().copied();
        }
        if self.visible != visible {
            self.retire_navigation();
        }
        true
    }

    /// New SDK order (most recent first); rooms it does not know yet go last until the next one.
    pub fn set_order(&mut self, order: Vec<RoomScope>) {
        self.order = order.into_iter().zip(0..).collect();
        let visible = self.visible.clone();
        self.set_query(&self.query.clone());
        if self.visible != visible {
            self.retire_navigation();
        }
    }

    pub fn demo(account_id: AccountId) -> Self {
        let rooms = (0..300)
            .map(|i| {
                let seed = &ROOMS[i % ROOMS.len()];
                SidebarRoom {
                    scope: RoomScope {
                        account_id,
                        room_id: RoomId::new(format!("!offline-demo-{}:fixture.invalid", i + 1)),
                    },
                    name: if i < ROOMS.len() {
                        seed.name.to_owned()
                    } else {
                        crate::i18n::t("Demo room {n}").replace("{n}", &format!("{:03}", i + 1))
                    },
                    initials: if i < ROOMS.len() {
                        seed.initials.to_owned()
                    } else {
                        format!("{:02}", (i + 1) % 100)
                    },
                    preview: seed.preview.to_owned(),
                    time: seed.time,
                    color: seed.color,
                    unread: 0,
                    // The offline demo has no server: its rooms stay editable so the sheet and the dialog can be shown.
                    info: matrix_engine::RoomInfo { edit_rights: matrix_engine::EditRights { name: true, topic: true, avatar: true, access: true }, ..Default::default() },
                }
            })
            .collect();
        Self {
            navigation_revision: 0,
            navigation_context: None,
            navigation_visibility: (true, true, false),
            account_id,
            rooms,
            order: Default::default(),
            visible: (0..300).collect(),
            query: String::new(),
            selected: Some(0),
            emptied: false,
            picks: 0,
            keyboard_focus: None,
            space: None,
            unread_view: false,
            answering: Default::default(),
            failed: Default::default(),
            reject_armed: None,
            leave_error: None,
            leaving: Default::default(),
            tag: None,
            tag_error: None,
            mode: None,
            mode_error: None,
            counts: (0, 0),
            revision: next_revision(),
            reach: Default::default(),
            request_names: Default::default(),
            replaced: Default::default(),
        }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn navigation_revision(&self) -> u64 {
        self.navigation_revision
    }

    /// Capture the painted source before queuing a native navigation callback.
    pub fn navigation_callback(&self) -> impl Fn(&Self) -> bool + use<> {
        let account = self.account_id;
        let revision = self.navigation_revision;
        move |current| {
            current.navigation_visibility.1
                && current.account_id == account
                && current.navigation_revision == revision
        }
    }

    pub fn set_navigation_context(&mut self, account: AccountId, connected: bool) {
        let context = Some((account, connected));
        if self.navigation_context != context {
            self.keyboard_focus = None;
            self.retire_navigation();
            self.navigation_context = context;
        }
    }

    pub fn set_navigation_visibility(&mut self, persistent: bool, visible: bool, menu_open: bool) {
        let visibility = (persistent, visible, !persistent && visible && menu_open);
        if self.navigation_visibility != visibility {
            if !visible {
                self.keyboard_focus = None;
            }
            self.retire_navigation();
            self.navigation_visibility = visibility;
        }
    }

    fn retire_navigation(&mut self) {
        self.reject_armed = None;
        self.navigation_revision = self
            .navigation_revision
            .checked_add(1)
            .expect("navigation revision exhausted");
    }

    pub fn spaces(&self) -> impl Iterator<Item = &SidebarRoom> {
        self.rooms.iter().filter(|room| room.info.is_space && !room.info.pending())
    }

    pub fn invite_count(&self) -> usize {
        self.rooms.iter().filter(|room| room.info.invited).count()
    }

    pub fn invite_state(&self, scope: &RoomScope) -> InviteState {
        if self.answering.contains(scope) {
            InviteState::Busy
        } else if self.reject_armed.as_ref() == Some(scope) {
            InviteState::ConfirmReject
        } else if self.failed.contains(scope) {
            InviteState::Failed
        } else {
            InviteState::Idle
        }
    }

    /// The user clicked «Accetta» (`accept`) or «Rifiuta» on an invitation. Returns the answer to send:
    /// accepting is one click, rejecting needs a second click on the same row. Nothing is ever sent unasked.
    pub fn answer_invite(&mut self, scope: &RoomScope, accept: bool) -> Option<bool> {
        let open = self.rooms.iter().any(|r| r.scope == *scope && r.info.invited);
        if !open || self.answering.contains(scope) {
            return None;
        }
        if !accept && self.reject_armed.as_ref() != Some(scope) {
            self.reject_armed = Some(scope.clone());
            return None;
        }
        self.reject_armed = None;
        self.failed.remove(scope);
        self.answering.insert(scope.clone());
        Some(accept)
    }

    /// Outcome of an answer. Success changes nothing here: the next sync upserts the joined room or removes the left one.
    pub fn invite_answered(&mut self, scope: &RoomScope, ok: bool) {
        self.answering.remove(scope);
        if !ok {
            self.failed.insert(scope.clone());
        }
    }

    /// Outcome of «Esci». The engine confirmed the leave with the server (or the SDK no longer has the room joined:
    /// the sync projection has dropped it), so the row goes now and the selection moves like a sync `Remove`.
    /// True when the removed row was the open chat: the caller returns to the list.
    pub fn room_left(&mut self, scope: &RoomScope, result: Result<(), matrix_engine::operations::OperationError>) -> bool {
        use matrix_engine::operations::OperationError::{Forbidden, Unavailable};
        self.leaving.remove(scope);
        if matches!(result, Ok(()) | Err(Unavailable)) && !self.rooms.iter().any(|r| r.scope == *scope && r.info.invited) {
            self.leave_error = None;
            let was_open = self.selected().is_some_and(|r| r.scope == *scope);
            self.apply_diff(RoomListDiff::Remove(scope.clone()));
            // Two columns: an empty panel, not the first row of the list. One column goes back to the list on `was_open`.
            if was_open { self.selected = None; self.emptied = true; }
            return was_open;
        }
        self.leave_error = result.err().map(|e| {
            let text = match e {
                Forbidden => i18n::t("Not allowed by the server"),
                Unavailable => i18n::t("Room not found"),
                _ => i18n::t("Connection failed"),
            };
            (scope.clone(), text)
        });
        false
    }

    /// Marks the leave of `scope` (room or space) as in flight; false (do not send) when one already is.
    pub fn begin_leave(&mut self, scope: RoomScope) -> bool {
        self.leave_error = None;
        self.leaving.insert(scope)
    }

    /// True only while the request runs: the row is dimmed and the controls stay disabled exactly that long.
    pub fn is_leaving(&self, scope: &RoomScope) -> bool {
        self.leaving.contains(scope)
    }

    /// Outcome of «Esci dallo spazio»: as `room_left`. Success drops the space from the rail and, when it was
    /// selected, returns the list to «Tutte»; failure leaves the one-line error.
    pub fn space_left(&mut self, scope: &RoomScope, result: Result<(), matrix_engine::operations::OperationError>) {
        self.room_left(scope, result);
    }

    /// The failure of the last «Esci» on this row, until the next click or menu.
    pub fn leave_error(&self, scope: &RoomScope) -> Option<&'static str> {
        self.leave_error.as_ref().filter(|(s, _)| s == scope).map(|(_, t)| *t)
    }

    pub fn clear_leave_error(&mut self) {
        self.leave_error = None;
    }

    /// The one state every UI and the list order read: the room carries `tag`.
    pub fn has_tag(&self, scope: &RoomScope, tag: &str) -> bool {
        self.rooms.iter().any(|r| r.scope == *scope && r.info.tags.iter().any(|t| t == tag))
    }

    pub fn is_favourite(&self, scope: &RoomScope) -> bool {
        self.has_tag(scope, FAVOURITE)
    }

    /// Room-menu entry for the room's current state.
    pub fn tag_pending(&self) -> bool {
        self.tag.is_some()
    }

    pub fn tag_error(&self) -> Option<&'static str> {
        self.tag_error
    }

    fn set_tags(&mut self, scope: &RoomScope, tags: Vec<String>, order: Option<u64>) {
        if let Some(room) = self.rooms.iter_mut().find(|r| r.scope == *scope) {
            room.info.tags = tags;
            room.info.favourite_order = order;
        }
        self.set_query(&self.query.clone());
    }

    /// The single favourite / low-priority action (context menu and drawer): flips the room now so the list
    /// follows, and returns the tag edit to send. Turning one on drops the other, as the SDK does, so the write
    /// stays ONE edit. None while another toggle waits or for an unknown room.
    pub fn toggle_tag(&mut self, scope: &RoomScope, tag: &'static str) -> Option<matrix_engine::operations::TagEdit> {
        if self.tag.is_some() {
            return None;
        }
        let room = self.rooms.iter().find(|r| r.scope == *scope)?;
        let (before, before_order) = (room.info.tags.clone(), room.info.favourite_order);
        let on = !before.iter().any(|t| t == tag);
        let mut tags = before.clone();
        if on {
            let other = if tag == FAVOURITE { LOW_PRIORITY } else { FAVOURITE };
            tags.retain(|t| t != other);
            tags.push(tag.into());
            tags.sort();
        } else {
            tags.retain(|t| t != tag);
        }
        self.tag = Some((scope.clone(), before, before_order));
        self.tag_error = None;
        // Pinned now = above every pinned room (order 0.0); the server's real `order` replaces it with the next sync.
        let order = if on && tag == FAVOURITE { Some(0) } else { None };
        self.set_tags(scope, tags, order);
        Some(matrix_engine::operations::TagEdit::Assign {
            room_id: scope.room_id.as_str().to_owned(),
            tag: tag.into(),
            on,
        })
    }

    /// The engine's answer: on failure the room gets all its real tags back and one line says why.
    pub fn tag_done(&mut self, result: Result<(), matrix_engine::operations::OperationError>) {
        let Some((scope, before, before_order)) = self.tag.take() else { return };
        if let Err(e) = result {
            self.set_tags(&scope, before, before_order);
            self.tag_error = Some(match e {
                matrix_engine::operations::OperationError::Forbidden => i18n::t("Not allowed by the server"),
                _ => i18n::t("Connection failed"),
            });
        }
    }

    pub fn notify_mode(&self, scope: &RoomScope) -> matrix_domain::notifications::RoomNotifyMode {
        self.rooms.iter().find(|r| r.scope == *scope).map(|r| r.info.notification_mode).unwrap_or_default()
    }

    pub fn mode_error(&self) -> Option<&'static str> {
        self.mode_error
    }

    /// The single notification-mode action (context menu, drawer, Notifications panel): the row changes now.
    /// True when the command must be sent; false for an unknown room, an unchanged mode or a write in flight.
    pub fn set_mode(&mut self, scope: &RoomScope, mode: matrix_domain::notifications::RoomNotifyMode) -> bool {
        let Some(room) = self.rooms.iter_mut().find(|r| r.scope == *scope) else { return false };
        if self.mode.is_some() || room.info.notification_mode == mode {
            return false;
        }
        self.mode = Some((scope.clone(), room.info.notification_mode));
        self.mode_error = None;
        room.info.notification_mode = mode;
        self.refresh_counts();
        true
    }

    /// The engine's answer: on failure the room gets its real mode back and one line says why.
    pub fn mode_done(&mut self, result: Result<(), matrix_engine::operations::OperationError>) {
        let Some((scope, before)) = self.mode.take() else { return };
        if let Err(e) = result {
            if let Some(room) = self.rooms.iter_mut().find(|r| r.scope == scope) {
                room.info.notification_mode = before;
            }
            self.refresh_counts();
            self.mode_error = Some(match e {
                matrix_engine::operations::OperationError::Forbidden => i18n::t("Not allowed by the server"),
                _ => i18n::t("Connection failed"),
            });
        }
    }

    /// The name the directory showed for a room being asked to enter.
    pub fn name_request(&mut self, room_id: &str, name: &str) {
        self.request_names.insert(RoomId::new(room_id), name.to_owned());
    }

    /// A row is under the cursor, conversation or invitation: on a phone that is a page of its own.
    pub fn has_page(&self) -> bool {
        self.selected.is_some()
    }

    /// The invitation or request under the cursor, if the cursor is on one.
    pub fn selected_invite(&self) -> Option<&SidebarRoom> {
        self.selected.map(|i| &self.rooms[i]).filter(|r| r.info.pending())
    }

    pub fn is_joined(&self, scope: &RoomScope) -> bool {
        self.rooms.iter().any(|r| r.scope == *scope && !r.info.pending())
    }

    /// List header: name, initials and colour of the selected space; «Tutte» (no colour) otherwise.
    pub fn list_header(&self) -> (String, String, Option<u32>) {
        match self
            .space
            .as_ref()
            .and_then(|s| self.spaces().find(|r| r.scope == *s))
        {
            Some(space) => (
                space.name.clone(),
                space.initials.clone(),
                Some(space.color),
            ),
            None => ((if self.unread_view { crate::i18n::t("Unread") } else { crate::i18n::t("All") }).into(), "▦".into(), None),
        }
    }

    /// Avatar (mxc) of the space shown in the list header; none for «Tutte».
    pub fn list_header_avatar(&self) -> Option<&str> {
        let scope = self.space.as_ref()?;
        self.spaces().find(|r| r.scope == *scope)?.info.avatar.as_deref()
    }

    /// Counts each joined row once; independent of transient search/unread filters.
    pub fn navigation_entries(&self) -> Vec<NavigationEntry> {
        let total = |keep: &dyn Fn(&SidebarRoom) -> bool| {
            self.rooms
                .iter()
                // Muted rooms never count: same rule for the list, the drawer and the tray.
                .filter(|room| !room.info.muted() && !self.replaced.contains(&room.scope.room_id) && keep(room))
                .fold((0u64, 0u64), |(u, m), room| {
                    (
                        u.saturating_add(room.unread),
                        m.saturating_add(room.info.mentions),
                    )
                })
        };
        let (unread, mentions) = total(&|_| true);
        let mut entries = vec![NavigationEntry {
            scope: None,
            name: crate::i18n::t("All").into(),
            unread,
            mentions,
            selected: self.space.is_none() && !self.unread_view,
            avatar: None,
        }];
        entries.extend(self.spaces().map(|space| {
            let (unread, mentions) = total(&|room| {
                room.scope == space.scope || self.reach().get(&space.scope.room_id).is_some_and(|r| r.contains(&room.scope.room_id))
            });
            NavigationEntry {
                scope: Some(space.scope.clone()),
                name: space.name.clone(),
                unread,
                mentions,
                selected: self.space.as_ref() == Some(&space.scope),
                avatar: space.info.avatar.clone(),
            }
        }));
        entries
    }

    /// Optimistic drop once the read receipt is sent: zero this room's counters now,
    /// the next server projection of the room (apply_diff) overwrites them. Other accounts are ignored.
    pub fn mark_read_optimistic(&mut self, scope: &RoomScope) -> bool {
        let Some(room) = self.rooms.iter_mut().find(|room| room.scope == *scope) else {
            return false;
        };
        // Reading the room leaves its threads unread.
        let left = (room.info.thread_unread, room.info.thread_mentions);
        if (room.unread, room.info.mentions) == left {
            return false;
        }
        (room.unread, room.info.mentions) = left;
        self.set_query(&self.query.clone());
        self.retire_navigation();
        true
    }

    /// The open room's main-timeline counter while it is read message by message; the next server projection overwrites it.
    pub fn set_unread(&mut self, scope: &RoomScope, n: u64) -> bool {
        if n == 0 {
            return self.mark_read_optimistic(scope);
        }
        match self.rooms.iter_mut().find(|room| room.scope == *scope) {
            Some(room) if room.unread != n + room.info.thread_unread => {
                room.unread = n + room.info.thread_unread;
                self.refresh_counts();
                true
            }
            _ => false,
        }
    }

    pub fn active_space(&self) -> Option<&RoomScope> {
        self.space.as_ref()
    }

    /// Only locally joined Spaces. Filtering never changes the active conversation.
    pub fn set_space(&mut self, scope: Option<RoomScope>) -> bool {
        if scope
            .as_ref()
            .is_some_and(|s| !self.spaces().any(|room| room.scope == *s))
        {
            return false;
        }
        if self.space != scope || self.unread_view {
            self.retire_navigation();
        }
        self.unread_view = false;
        self.space = scope;
        self.set_query(&self.query.clone());
        true
    }

    /// A joined, unmuted room that counts for «Non lette» (same muted rule as the other badges).
    fn in_unread_view(room: &SidebarRoom) -> bool {
        !room.info.pending() && !room.info.is_space && !room.info.muted() && (room.unread > 0 || room.info.marked_unread)
    }

    /// How many rooms «Non lette» holds (rooms, not messages, like Telegram's chat counter).
    pub fn unread_rooms(&self) -> usize {
        self.counts.0 as usize
    }

    /// (rooms in «Non lette», unread messages of the unmuted rooms): the account's two rail badges.
    pub fn counts(&self) -> (u64, u64) {
        self.counts
    }

    /// Position of the room in the SDK order (0 = most recent), `usize::MAX` while the SDK has not placed it.
    pub fn rank(&self, room: &SidebarRoom) -> usize {
        self.order.get(&room.scope).copied().unwrap_or(usize::MAX)
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Indices into `rooms()` of the rows «Tutte le chat» (or, with `unread_view`, «Non lette») shows for the lowercase `needle`
    /// in the multi-account list: the same filter as `set_query` without a space (room name only, not the DM peer's MXID).
    pub fn unified_matches<'a>(&'a self, unread_view: bool, needle: &'a str) -> impl Iterator<Item = usize> + 'a {
        self.rooms.iter().enumerate().filter_map(move |(i, room)| {
            let shown = (room.info.pending() || !room.info.is_space) && !self.replaced.contains(&room.scope.room_id) && (needle.is_empty() || room.name.to_lowercase().contains(needle)) && (!unread_view || Self::in_unread_view(room));
            shown.then_some(i)
        })
    }

    fn refresh_counts(&mut self) {
        self.revision = next_revision();
        let known: crate::room_chain::Known = self.rooms.iter().map(|r| (r.scope.room_id.as_str(), &r.info)).collect();
        self.replaced = self.rooms.iter().filter(|r| r.info.successor.is_some() && crate::room_chain::superseded(&known, r.scope.room_id.as_str())).map(|r| r.scope.room_id.clone()).collect();
        self.counts = self.rooms.iter().filter(|r| !self.replaced.contains(&r.scope.room_id)).fold((0, 0), |(rooms, all), r| {
            (rooms + u64::from(Self::in_unread_view(r)), if r.info.muted() { all } else { all.saturating_add(r.unread) })
        });
    }

    /// A joined room replaces this one: not a destination to offer.
    pub fn is_replaced(&self, room: &SidebarRoom) -> bool {
        self.replaced.contains(&room.scope.room_id)
    }

    /// Where the banner of the open, replaced room leads: the newest room of its chain (`room_chain::latest`).
    pub fn replacement_of(&self, scope: &RoomScope) -> Option<String> {
        let known: crate::room_chain::Known = self.rooms.iter().map(|r| (r.scope.room_id.as_str(), &r.info)).collect();
        crate::room_chain::latest(&known, scope.room_id.as_str()).map(str::to_owned)
    }

    pub fn unread_view(&self) -> bool {
        self.unread_view
    }

    /// Shows «Non lette» (leaving any Space) or, with false, «Tutte le chat». True when something changed.
    pub fn set_unread_view(&mut self, on: bool) -> bool {
        if self.unread_view == on {
            return false;
        }
        self.retire_navigation();
        self.unread_view = on;
        self.space = None;
        self.set_query(&self.query.clone());
        true
    }

    /// Search room names locally; hidden selection is retained until explicit selection.
    pub fn set_query(&mut self, query: &str) {
        self.refresh_counts();
        if self.query != query {
            self.retire_navigation();
        }
        self.query = query.to_owned();
        if self
            .space
            .as_ref()
            .is_some_and(|scope| !self.spaces().any(|r| r.scope == *scope))
        {
            self.space = None;
        }
        let needle = query.trim().to_lowercase();
        let space = self.space.as_ref().map(|scope| self.reach().get(&scope.room_id));
        self.visible = self
            .rooms
            .iter()
            .enumerate()
            .filter(|(_, room)| {
                // Joined spaces live in the rail only; an invitation to one stays an invite row.
                (room.info.pending() || !room.info.is_space)
                    && !self.replaced.contains(&room.scope.room_id)
                    && room.name.to_lowercase().contains(&needle)
                    && (room.info.invited || space.is_none_or(|s| s.is_some_and(|r| r.contains(&room.scope.room_id))))
                    && (!self.unread_view || Self::in_unread_view(room))
            })
            .map(|(i, _)| i)
            .collect();
        // List and search follow the SDK order (last message, not opening), rooms not yet ordered last by name.
        let (rooms, order) = (&self.rooms, &self.order);
        self.visible.sort_by_cached_key(|&i| {
            (
                order.get(&rooms[i].scope).copied().unwrap_or(usize::MAX),
                rooms[i].name.to_lowercase(),
            )
        });
        // Invitations wait for an answer: first. Then the pinned (lowest `order` first, those without one last in
        // activity order), the rest, and low priority at the bottom: whatever the search. Stable: ties keep the order above.
        let rooms = &self.rooms;
        self.visible.sort_by_key(|&i| {
            let r = &rooms[i];
            let has = |t: &str| r.info.tags.iter().any(|x| x == t);
            let (class, pin) = if has(FAVOURITE) { (0, r.info.favourite_order.unwrap_or(u64::MAX)) } else if has(LOW_PRIORITY) { (2, 0) } else { (1, 0) };
            (!r.info.pending(), class, pin)
        });
        if self.keyboard_focus.as_ref().is_some_and(|scope| self.position_of(scope).is_none()) {
            self.keyboard_focus = None;
        }
    }

    pub fn clear_focus(&mut self) {
        self.keyboard_focus = None;
    }

    pub fn focus_room(&mut self, scope: &RoomScope) -> bool {
        if self.position_of(scope).is_none() { return false; }
        self.keyboard_focus = Some(scope.clone());
        true
    }

    pub fn focused_room(&self) -> Option<&SidebarRoom> {
        let position = self.position_of(self.keyboard_focus.as_ref()?)?;
        Some(&self.rooms[self.visible[position]])
    }

    pub fn navigate_focus(&mut self, direction: Navigation) -> Option<usize> {
        let last = self.visible.len().checked_sub(1)?;
        let current = self.keyboard_focus.as_ref().and_then(|s| self.position_of(s));
        let position = match direction {
            Navigation::First => 0,
            Navigation::Last => last,
            Navigation::Next => current.map_or(0, |i| (i + 1).min(last)),
            Navigation::Previous => current.map_or(last, |i| i.saturating_sub(1)),
        };
        self.keyboard_focus = Some(self.rooms[self.visible[position]].scope.clone());
        Some(position)
    }

    /// Discard automatic selection without moving keyboard focus.
    pub fn clear_selection(&mut self) {
        self.selected = None;
    }

    /// Reject foreign account/room identities and rows outside the current filter.
    pub fn select(&mut self, scope: &RoomScope) -> bool {
        self.leave_error = None;
        if let Some(&i) = self
            .visible
            .iter()
            .find(|&&i| self.rooms[i].scope == *scope)
        {
            if self.selected != Some(i) {
                self.retire_navigation();
            }
            self.selected = Some(i);
            self.emptied = false;
            self.picks += 1;
            self.keyboard_focus = Some(scope.clone());
            true
        } else {
            false
        }
    }

    /// Records a user choice even if the active view hides the joined room.
    pub fn select_in_any_view(&mut self, scope: &RoomScope) -> bool {
        if self.select(scope) {
            return true;
        }
        if self.select_outside_view(scope) {
            self.picks += 1;
            return true;
        }
        false
    }

    /// Restores a joined room without changing the active view or recording a user choice.
    pub fn select_outside_view(&mut self, scope: &RoomScope) -> bool {
        let Some(i) = self.rooms.iter().position(|r| r.scope == *scope && !r.info.pending()) else {
            return false;
        };
        if self.selected != Some(i) {
            self.retire_navigation();
        }
        self.selected = Some(i);
        self.emptied = false;
        true
    }

    /// Returns the filtered position for the view to reveal, not a global room index.
    pub fn navigate(&mut self, direction: Navigation) -> Option<usize> {
        let last = self.visible.len().checked_sub(1)?;
        let current = self.visible.iter().position(|&i| Some(i) == self.selected);
        let position = match direction {
            Navigation::First => 0,
            Navigation::Last => last,
            Navigation::Next => current.map_or(0, |i| (i + 1).min(last)),
            Navigation::Previous => current.map_or(last, |i| i.saturating_sub(1)),
        };
        if self.selected != Some(self.visible[position]) {
            self.retire_navigation();
        }
        self.selected = Some(self.visible[position]);
        self.emptied = false;
        self.picks += 1;
        self.keyboard_focus = Some(self.rooms[self.visible[position]].scope.clone());
        Some(position)
    }

    /// Position of a room in the visible order, if it is shown.
    pub fn position_of(&self, scope: &RoomScope) -> Option<usize> {
        self.visible
            .iter()
            .position(|&i| self.rooms[i].scope == *scope)
    }

    /// How many times the user opened a room; a start-up restore gives way once it grows.
    pub fn picks(&self) -> u64 {
        self.picks
    }

    pub fn rooms(&self) -> &[SidebarRoom] {
        &self.rooms
    }
    pub fn visible_indices(&self) -> &[usize] {
        &self.visible
    }
    /// The open conversation; an invitation under the cursor is not one (see `selected_invite`).
    pub fn selected(&self) -> Option<&SidebarRoom> {
        self.selected.map(|i| &self.rooms[i]).filter(|r| !r.info.pending())
    }
}

/// Scroll distance that keeps the row at the top of the viewport in place when it moves
/// from `old` to `new` in the list; at the very top the list follows the new order.
pub fn reading_offset(offset: f32, row_height: f32, old: Option<usize>, new: Option<usize>) -> f32 {
    match (old, new) {
        (Some(old), Some(new)) if offset > 0. && row_height > 0. => {
            (offset + (new as f32 - old as f32) * row_height).max(0.)
        }
        _ => offset,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_engine::{RoomInfo, RoomSummary};

    fn names(sidebar: &Sidebar) -> Vec<&str> {
        sidebar
            .visible_indices()
            .iter()
            .map(|&i| sidebar.rooms()[i].name.as_str())
            .collect()
    }

    thread_local! {
        static ACTIVITY: std::cell::RefCell<Vec<(String, Option<u64>)>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// Upserts the rooms and sets the order the SDK sorter would give: newest first, then name,
    /// rooms without activity last (this stands in for `RoomListEvent::Order`).
    fn fill(sidebar: &mut Sidebar, account: &AccountId, rooms: &[(&str, Option<u64>)]) {
        for (name, last_activity) in rooms {
            ACTIVITY.with(|a| {
                let mut a = a.borrow_mut();
                a.retain(|(n, _)| n != name);
                a.push(((*name).into(), *last_activity));
            });
            sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary {
                scope: RoomScope {
                    account_id: *account,
                    room_id: RoomId::new(format!("!{name}:t.invalid")),
                },
                name: (*name).into(),
                unread: 0,
                info: RoomInfo {
                    preview: Some("x".into()),
                    ..Default::default()
                },
            })));
        }
        let mut all = ACTIVITY.with(|a| a.borrow().clone());
        all.sort_by_key(|(n, at)| (std::cmp::Reverse(*at), n.to_lowercase()));
        sidebar.set_order(
            all.into_iter()
                .map(|(n, _)| RoomScope {
                    account_id: *account,
                    room_id: RoomId::new(format!("!{n}:t.invalid")),
                })
                .collect(),
        );
    }

    #[test]
    fn reading_a_room_leaves_its_thread_unreads() {
        let account = AccountId::new(1);
        let scope = RoomScope { account_id: account, room_id: RoomId::new("!a:t.invalid") };
        let mut sidebar = Sidebar::connected(account);
        let info = RoomInfo { mentions: 2, thread_unread: 3, thread_mentions: 1, ..Default::default() };
        sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope.clone(), name: "a".into(), unread: 5, info })));
        assert!(sidebar.mark_read_optimistic(&scope));
        assert_eq!((sidebar.rooms()[0].unread, sidebar.rooms()[0].info.mentions), (3, 1));
        assert!(!sidebar.set_unread(&scope, 0));
        assert!(sidebar.set_unread(&scope, 2));
        assert_eq!(sidebar.rooms()[0].unread, 5);
    }

    #[test]
    fn muted_rooms_do_not_count_in_the_account_unread_total() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        for (id, unread, muted) in [("a", 2, false), ("b", 5, true)] {
            sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary {
                scope: RoomScope { account_id: account, room_id: RoomId::new(format!("!{id}:t.invalid")) },
                name: id.into(),
                unread,
                info: RoomInfo { notification_mode: if muted { matrix_domain::notifications::RoomNotifyMode::Mute } else { Default::default() }, mentions: unread, ..Default::default() },
            })));
        }
        let all = &sidebar.navigation_entries()[0];
        assert_eq!((all.unread, all.mentions), (2, 2));
        // The cached rail badges follow: «Non lette» counts rooms, «Tutte» messages, both without the muted room.
        assert_eq!(sidebar.counts(), (1, 2));
        assert!(sidebar.set_unread(&RoomScope { account_id: account, room_id: RoomId::new("!a:t.invalid") }, 7));
        assert_eq!(sidebar.counts(), (1, 7));
        assert!(sidebar.set_mode(&RoomScope { account_id: account, room_id: RoomId::new("!a:t.invalid") }, matrix_domain::notifications::RoomNotifyMode::Mute));
        assert_eq!(sidebar.counts(), (0, 0));
    }

    #[test]
    fn rooms_are_ordered_by_recent_activity_then_name_with_idle_rooms_last() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        fill(
            &mut sidebar,
            &account,
            &[
                ("zeta", None),
                ("beta", Some(10)),
                ("alfa", None),
                ("old", Some(5)),
                ("Gamma", Some(10)),
                ("new", Some(99)),
            ],
        );
        assert_eq!(
            names(&sidebar),
            ["new", "beta", "Gamma", "old", "alfa", "zeta"]
        );
        // a newer message moves the room to the top
        fill(&mut sidebar, &account, &[("old", Some(100))]);
        assert_eq!(names(&sidebar)[0], "old");
        // search keeps the same order (newest first, then name)
        sidebar.set_query("a");
        assert_eq!(names(&sidebar), ["beta", "Gamma", "alfa", "zeta"]);
    }

    #[test]
    fn row_stamp_is_present_with_a_timestamp_and_absent_without() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        fill(&mut sidebar, &account, &[("no-ts", None)]);
        assert_eq!(sidebar.rooms()[0].stamp(), None);
        let now = chrono::Utc::now().timestamp_millis() as u64;
        sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary {
            scope: scope(&account, "ts"),
            name: "ts".into(),
            unread: 0,
            info: matrix_engine::RoomInfo { last_event_ts: Some(now), ..Default::default() },
        })));
        let room = sidebar.rooms().iter().find(|r| r.name == "ts").unwrap();
        assert_eq!(room.stamp().map(|s| s.len()), Some(5)); // «HH:MM»
    }

    fn scope(account: &AccountId, name: &str) -> RoomScope {
        RoomScope {
            account_id: *account,
            room_id: RoomId::new(format!("!{name}:t.invalid")),
        }
    }

    #[test]
    fn a_new_message_keeps_the_open_room_selected() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        fill(
            &mut sidebar,
            &account,
            &[("a", Some(3)), ("b", Some(2)), ("c", Some(1))],
        );
        let open = scope(&account, "c");
        assert!(sidebar.select(&open));
        // another room gets the newest message, the open one is pushed down
        fill(&mut sidebar, &account, &[("b", Some(50))]);
        assert_eq!(names(&sidebar), ["b", "a", "c"]);
        assert_eq!(
            sidebar.selected().map(|r| r.scope.clone()),
            Some(open.clone())
        );
        // the open room itself moving to the top stays selected too
        fill(&mut sidebar, &account, &[("c", Some(60))]);
        assert_eq!(names(&sidebar)[0], "c");
        assert_eq!(sidebar.selected().map(|r| r.scope.clone()), Some(open));
    }

    #[test]
    fn a_new_message_reorders_inside_a_selected_space() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        fill(
            &mut sidebar,
            &account,
            &[("x", Some(1)), ("y", Some(2)), ("z", Some(3))],
        );
        sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary {
            scope: scope(&account, "space"),
            name: "space".into(),
            unread: 0,
            info: RoomInfo {
                is_space: true,
                children: vec![RoomId::new("!x:t.invalid"), RoomId::new("!y:t.invalid")],
                ..Default::default()
            },
        })));
        assert!(sidebar.set_space(Some(scope(&account, "space"))));
        assert!(sidebar.select(&scope(&account, "x")));
        fill(&mut sidebar, &account, &[("x", Some(9))]);
        assert_eq!(
            names(&sidebar),
            ["x", "y", "space"][..names(&sidebar).len()]
        );
        assert_eq!(sidebar.selected().map(|r| r.name.as_str()), Some("x"));
    }

    #[test]
    fn space_leave_disables_only_while_running_and_success_returns_to_tutte() {
        use matrix_engine::operations::OperationError::Forbidden;
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary {
            scope: scope(&account, "bots"),
            name: "Bots".into(),
            unread: 0,
            info: RoomInfo { is_space: true, ..Default::default() },
        })));
        let bots = scope(&account, "bots");
        assert!(sidebar.set_space(Some(bots.clone())));
        assert!(sidebar.begin_leave(bots.clone()) && sidebar.is_leaving(&bots));
        assert!(!sidebar.begin_leave(bots.clone()), "no second request while one runs");
        sidebar.space_left(&bots, Err(Forbidden));
        assert!(!sidebar.is_leaving(&bots) && sidebar.leave_error(&bots) == Some("Not allowed by the server"));
        assert_eq!(sidebar.active_space(), Some(&bots));
        assert!(sidebar.begin_leave(bots.clone()));
        sidebar.space_left(&bots, Ok(()));
        assert!(!sidebar.is_leaving(&bots) && sidebar.leave_error(&bots).is_none());
        assert_eq!((sidebar.active_space(), sidebar.spaces().count()), (None, 0));
    }

    #[test]
    fn list_header_names_the_selected_space_with_initials_or_tutte() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        assert_eq!(sidebar.list_header(), ("All".into(), "▦".into(), None));
        assert_eq!(sidebar.list_header_avatar(), None);
        sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary {
            scope: scope(&account, "bots"),
            name: "Bots".into(),
            unread: 0,
            info: RoomInfo {
                is_space: true,
                avatar: Some("mxc://s/bots".into()),
                ..Default::default()
            },
        })));
        assert!(sidebar.set_space(Some(scope(&account, "bots"))));
        let (name, initials, color) = sidebar.list_header();
        assert_eq!((name.as_str(), initials.as_str()), ("Bots", "Bo"));
        assert!(color.is_some());
        assert_eq!(sidebar.list_header_avatar(), Some("mxc://s/bots"));
    }

    #[test]
    fn list_header_without_avatar_falls_back_to_deterministic_initials_and_colour() {
        let header = || {
            let account = AccountId::new(1);
            let mut sidebar = Sidebar::connected(account);
            sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary {
                scope: scope(&account, "bots"),
                name: "Bots".into(),
                unread: 0,
                info: RoomInfo { is_space: true, ..Default::default() },
            })));
            assert!(sidebar.set_space(Some(scope(&account, "bots"))));
            assert_eq!(sidebar.list_header_avatar(), None);
            sidebar.list_header()
        };
        let (name, initials, color) = header();
        assert_eq!((name.as_str(), initials.as_str()), ("Bots", "Bo"));
        assert!(color.is_some());
        assert_eq!(header(), (name, initials, color), "same input, same fallback");
    }

    #[test]
    fn position_of_gives_the_row_position_in_the_visible_order() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        fill(&mut sidebar, &account, &[("a", Some(3)), ("b", Some(2))]);
        assert_eq!(sidebar.position_of(&scope(&account, "b")), Some(1));
        assert_eq!(sidebar.position_of(&scope(&account, "nope")), None);
    }

    #[test]
    fn reading_offset_follows_the_row_that_was_at_the_top() {
        // at the top the list shows the new room: no shift
        assert_eq!(reading_offset(0., 56., Some(0), Some(1)), 0.);
        // scrolled 3 rows and a half; the anchor row moved down one place: scroll one row more
        assert_eq!(reading_offset(196., 56., Some(3), Some(4)), 252.);
        // anchor moved up (room removed ahead of it)
        assert_eq!(reading_offset(196., 56., Some(3), Some(2)), 140.);
        // anchor vanished or no row height: untouched; never negative
        assert_eq!(reading_offset(196., 56., Some(3), None), 196.);
        assert_eq!(reading_offset(196., 0., Some(3), Some(4)), 196.);
        assert_eq!(reading_offset(10., 56., Some(1), Some(0)), 0.);
    }

    #[test]
    fn optimistic_read_lowers_room_space_and_mention_counters() {
        let other = AccountId::new(2);
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        let upsert = |sidebar: &mut Sidebar, id: &str, unread, mentions, children: &[&str]| {
            sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary {
                scope: scope(&account, id),
                name: id.into(),
                unread,
                info: RoomInfo {
                    mentions,
                    is_space: !children.is_empty(),
                    children: children
                        .iter()
                        .map(|c| RoomId::new(format!("!{c}:t.invalid")))
                        .collect(),
                    ..Default::default()
                },
            })));
        };
        upsert(&mut sidebar, "a", 3, 2, &[]);
        upsert(&mut sidebar, "b", 4, 1, &[]);
        upsert(&mut sidebar, "s", 0, 0, &["a"]);
        assert_eq!(names(&sidebar), ["a", "b"]);
        let counts = |s: &Sidebar| {
            s.navigation_entries()
                .iter()
                .map(|e| (e.unread, e.mentions))
                .collect::<Vec<_>>()
        };
        assert_eq!(counts(&sidebar), [(7, 3), (3, 2)]);

        // a foreign account's room with the same id is not touched
        assert!(!sidebar.mark_read_optimistic(&scope(&other, "a")));
        assert_eq!(counts(&sidebar), [(7, 3), (3, 2)]);

        assert!(sidebar.mark_read_optimistic(&scope(&account, "a")));
        assert_eq!(counts(&sidebar), [(4, 1), (0, 0)]); // all, space
        assert_eq!(names(&sidebar), ["a", "b"]); // no unread filter: the row stays
        assert!(!sidebar.mark_read_optimistic(&scope(&account, "a"))); // idempotent

        // the next server projection wins
        upsert(&mut sidebar, "a", 1, 0, &[]);
        assert_eq!(counts(&sidebar), [(5, 1), (1, 0)]);

        // reading message by message: the counter goes down step by step (rail and space follow), never touches other rooms or accounts
        assert!(sidebar.set_unread(&scope(&account, "b"), 2));
        assert!(!sidebar.set_unread(&scope(&account, "b"), 2));
        assert!(!sidebar.set_unread(&scope(&other, "b"), 1));
        assert_eq!(counts(&sidebar), [(3, 1), (1, 0)]);
        assert!(sidebar.set_unread(&scope(&account, "b"), 0));
        assert_eq!(counts(&sidebar), [(1, 0), (1, 0)]);
    }

    fn pinned(sidebar: &mut Sidebar, account: &AccountId, name: &str, unread: u64, tags: &[&str], order: Option<f64>) {
        sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary {
            scope: scope(account, name),
            name: name.into(),
            unread,
            info: RoomInfo {
                preview: Some("x".into()),
                tags: tags.iter().map(|t| (*t).into()).collect(),
                favourite_order: order.map(f64::to_bits),
                ..Default::default()
            },
        })));
    }

    #[test]
    fn pinned_rooms_lead_by_order_then_unordered_by_activity_and_low_priority_ends_the_list() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        // SDK order (newest first): n1, f_none1, low1, f_old, f_new, f_none2, n2, low2
        fill(&mut sidebar, &account, &[("n1", Some(90)), ("f_none1", Some(80)), ("low1", Some(70)), ("f_old", Some(60)), ("f_new", Some(50)), ("f_none2", Some(40)), ("n2", Some(30)), ("low2", Some(20))]);
        pinned(&mut sidebar, &account, "f_old", 0, &["m.favourite"], Some(0.5));
        pinned(&mut sidebar, &account, "f_new", 0, &["m.favourite"], Some(0.25));
        pinned(&mut sidebar, &account, "f_none1", 0, &["m.favourite"], None);
        pinned(&mut sidebar, &account, "f_none2", 7, &["m.favourite"], None);
        pinned(&mut sidebar, &account, "low1", 0, &["m.lowpriority"], None);
        pinned(&mut sidebar, &account, "low2", 0, &["m.lowpriority"], None);
        // Unread has no special rank: n2 stays below n1.
        assert_eq!(names(&sidebar), ["f_new", "f_old", "f_none1", "f_none2", "n1", "n2", "low1", "low2"]);
        // Search: only the matches, pinned still first, low priority last.
        sidebar.set_query("o");
        assert_eq!(names(&sidebar), ["f_old", "f_none1", "f_none2", "low1", "low2"]);
        sidebar.set_query("");
        let (pin, low) = (|n: &str| sidebar.rooms().iter().find(|r| r.name == n).unwrap().pinned(), |n: &str| sidebar.rooms().iter().find(|r| r.name == n).unwrap().low_priority());
        assert!(pin("f_new") && !pin("n1") && !pin("low1") && low("low1") && !low("f_new"));
        // Both tags set by another client: pinned wins.
        pinned(&mut sidebar, &account, "n1", 0, &["m.favourite", "m.lowpriority"], Some(0.9));
        assert_eq!(names(&sidebar)[..4], ["f_new", "f_old", "n1", "f_none1"]);
    }

    #[test]
    fn search_puts_pinned_first_then_newest_and_low_priority_last_even_when_newest() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        // Arrival order is the opposite of the recency one, so only the sort can produce the expected result.
        fill(&mut sidebar, &account, &[("x_low", Some(100)), ("x_old", Some(10)), ("x_new", Some(90)), ("x_mid", Some(50)), ("x_pin_a", Some(5)), ("x_pin_b", Some(6)), ("skip", Some(99))]);
        pinned(&mut sidebar, &account, "x_pin_a", 0, &["m.favourite"], Some(0.25));
        pinned(&mut sidebar, &account, "x_pin_b", 0, &["m.favourite"], Some(0.5));
        pinned(&mut sidebar, &account, "x_low", 0, &["m.lowpriority"], None);
        sidebar.set_query("x_");
        assert_eq!(names(&sidebar), ["x_pin_a", "x_pin_b", "x_new", "x_mid", "x_old", "x_low"]);
    }

    #[test]
    fn unread_view_lists_rooms_with_unread_or_manual_mark_in_list_order_and_counts_rooms() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        fill(&mut sidebar, &account, &[("a", Some(4)), ("b", Some(3)), ("c", Some(2)), ("d", Some(1))]);
        pinned(&mut sidebar, &account, "b", 5, &[], None);
        pinned(&mut sidebar, &account, "d", 2, &["m.favourite"], Some(0.5));
        sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary {
            scope: scope(&account, "c"),
            name: "c".into(),
            unread: 0,
            info: RoomInfo { marked_unread: true, preview: Some("x".into()), ..Default::default() },
        })));
        assert_eq!(sidebar.unread_rooms(), 3);
        assert!(sidebar.set_unread_view(true) && !sidebar.set_unread_view(true));
        assert_eq!(sidebar.list_header().0, "Unread");
        assert_eq!(names(&sidebar), ["d", "b", "c"]); // pinned first, then activity
        assert!(!sidebar.navigation_entries()[0].selected);
        sidebar.set_query("c");
        assert_eq!(names(&sidebar), ["c"]); // search inside the view
        // Reading a room drops it from the view and the counter; all read: empty, no badge.
        sidebar.set_query("");
        for n in ["b", "d"] {
            sidebar.mark_read_optimistic(&scope(&account, n));
        }
        assert_eq!(names(&sidebar), ["c"]);
        assert_eq!(sidebar.unread_rooms(), 1);
        pinned(&mut sidebar, &account, "c", 0, &[], None);
        assert_eq!((sidebar.unread_rooms(), names(&sidebar).len()), (0, 0));
        // Leaving the view: «Tutte le chat» is selected again.
        assert!(sidebar.set_unread_view(false));
        assert_eq!(names(&sidebar).len(), 4);
        assert!(sidebar.navigation_entries()[0].selected);
    }

    #[test]
    fn a_space_lists_the_rooms_of_all_its_subspaces_once_each_even_around_a_cycle() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        let upsert = |sidebar: &mut Sidebar, id: &str, unread, is_space, children: &[&str]| {
            sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary {
                scope: scope(&account, id),
                name: id.into(),
                unread,
                info: RoomInfo { is_space, children: children.iter().map(|c| RoomId::new(format!("!{c}:t.invalid"))).collect(), ..Default::default() },
            })));
        };
        for (id, unread) in [("a", 1), ("b", 2), ("c", 4), ("out", 8)] {
            upsert(&mut sidebar, id, unread, false, &[]);
        }
        // top > mid > deep; «a» sits in top and deep (once), deep points back at top (cycle).
        upsert(&mut sidebar, "deep", 0, true, &["b", "a", "top"]);
        upsert(&mut sidebar, "mid", 0, true, &["deep", "c"]);
        upsert(&mut sidebar, "top", 0, true, &["mid", "a"]);
        let ids = |sidebar: &mut Sidebar, space: &str| {
            assert!(sidebar.set_space(Some(scope(&account, space))));
            let mut v = names(sidebar);
            v.sort();
            v.join("")
        };
        assert_eq!(ids(&mut sidebar, "top"), "abc");
        assert_eq!(ids(&mut sidebar, "mid"), "abc");
        assert_eq!(ids(&mut sidebar, "deep"), "abc"); // the cycle puts the whole tree under it
        let unread = |sidebar: &Sidebar, space: &str| sidebar.navigation_entries().iter().find(|e| e.scope == Some(scope(&account, space))).unwrap().unread;
        assert_eq!((unread(&sidebar, "top"), unread(&sidebar, "deep")), (7, 7));
        // A room entering a subspace shows up: the cache follows the hierarchy.
        upsert(&mut sidebar, "deep", 0, true, &["b", "a", "top", "out"]);
        assert_eq!(ids(&mut sidebar, "top"), "abcout");
    }

    #[test]
    fn descendants_ends_on_cycles_and_unknown_ids() {
        let id = |s: &str| RoomId::new(s);
        let (a, b, x) = (id("a"), id("b"), id("x"));
        let (ab, ba) = ([b.clone(), x.clone()], [a.clone()]);
        let hierarchy = std::collections::HashMap::from([(&a, &ab[..]), (&b, &ba[..])]);
        assert_eq!(super::descendants(&a, &hierarchy), [a.clone(), b, x].into_iter().collect());
    }

    #[test]
    fn views_are_exclusive_a_space_shows_its_rooms_unread_shows_unread_of_every_space_and_all_shows_everything() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        let upsert = |sidebar: &mut Sidebar, id: &str, unread, children: &[&str]| {
            sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary {
                scope: scope(&account, id),
                name: id.into(),
                unread,
                info: RoomInfo {
                    is_space: !children.is_empty(),
                    children: children.iter().map(|c| RoomId::new(format!("!{c}:t.invalid"))).collect(),
                    ..Default::default()
                },
            })));
        };
        upsert(&mut sidebar, "a", 2, &[]);
        upsert(&mut sidebar, "b", 3, &[]);
        upsert(&mut sidebar, "c", 0, &[]);
        upsert(&mut sidebar, "s", 0, &["a", "c"]);
        let s = scope(&account, "s");
        assert!(sidebar.set_space(Some(s.clone())));
        assert_eq!(names(&sidebar), ["a", "c"]);
        sidebar.set_unread_view(true);
        assert_eq!((sidebar.active_space(), names(&sidebar)), (None, vec!["a", "b"]));
        assert!(sidebar.set_space(Some(s)) && !sidebar.unread_view());
        assert_eq!(names(&sidebar), ["a", "c"]);
        sidebar.set_unread_view(true);
        assert!(sidebar.set_space(None) && !sidebar.unread_view());
        assert_eq!(names(&sidebar), ["a", "b", "c"]);
        assert!(sidebar.navigation_entries()[0].selected);
    }

    #[test]
    fn pinning_puts_the_room_above_the_pinned_and_unpinning_returns_it_to_its_place() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        fill(&mut sidebar, &account, &[("a", Some(3)), ("b", Some(2)), ("c", Some(1))]);
        let (b, c) = (scope(&account, "b"), scope(&account, "c"));
        sidebar.toggle_tag(&c, FAVOURITE);
        sidebar.tag_done(Ok(()));
        // The server answers with the real order of c; then b is pinned: optimistic order beats it.
        pinned(&mut sidebar, &account, "c", 0, &["m.favourite"], Some(0.5));
        sidebar.toggle_tag(&b, FAVOURITE);
        assert_eq!(names(&sidebar), ["b", "c", "a"]);
        sidebar.tag_done(Ok(()));
        sidebar.toggle_tag(&b, FAVOURITE);
        sidebar.tag_done(Ok(()));
        assert_eq!(names(&sidebar), ["c", "a", "b"]);
    }

    #[test]
    fn a_rejected_pin_gives_the_room_back_its_order_and_place() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        fill(&mut sidebar, &account, &[("a", Some(3)), ("b", Some(2))]);
        pinned(&mut sidebar, &account, "a", 0, &["m.favourite"], Some(0.5));
        let b = scope(&account, "b");
        sidebar.toggle_tag(&b, FAVOURITE);
        assert_eq!(names(&sidebar), ["b", "a"]);
        sidebar.tag_done(Err(matrix_engine::operations::OperationError::Forbidden));
        assert_eq!(names(&sidebar), ["a", "b"]);
        assert_eq!(sidebar.rooms()[sidebar.visible_indices()[1]].info.favourite_order, None);
    }

    #[test]
    fn there_is_no_limit_to_the_pinned_rooms() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        for i in 0..40 {
            pinned(&mut sidebar, &account, &format!("r{i:02}"), 0, &["m.favourite"], Some(1.0 / (i + 2) as f64));
        }
        assert_eq!(names(&sidebar).len(), 40);
        assert_eq!(names(&sidebar)[0], "r39");
    }
}
#[cfg(test)]
mod invite_tests {
    use super::*;
    use matrix_engine::{RoomInfo, RoomSummary};

    fn scope(account: AccountId, id: &str) -> RoomScope {
        RoomScope { account_id: account, room_id: RoomId::new(id) }
    }

    fn upsert(sidebar: &mut Sidebar, account: AccountId, id: &str, name: &str, info: RoomInfo) {
        sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary {
            scope: scope(account, id),
            name: name.into(),
            unread: 0,
            info,
        })));
    }

    fn invite() -> RoomInfo {
        RoomInfo { invited: true, ..Default::default() }
    }

    fn names(sidebar: &Sidebar) -> Vec<&str> {
        sidebar.visible_indices().iter().map(|&i| sidebar.rooms()[i].name.as_str()).collect()
    }

    /// Search by name only: the DM peer's MXID is not matched, in the list and in the multi-account list alike.
    #[test]
    fn the_unified_filter_and_set_query_agree_on_name_and_mxid_queries() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        let dm = RoomInfo { preview: Some("x".into()), joined_members: 2, dm_user_id: Some("@bob:t.invalid".into()), ..Default::default() };
        upsert(&mut sidebar, account, "!dm:t.invalid", "Alice", dm);
        upsert(&mut sidebar, account, "!r:t.invalid", "Team", RoomInfo::default());
        for query in ["", "ali", "team", "bob", "@bob:t.invalid", "zzz"] {
            sidebar.set_query(query);
            let unified: Vec<usize> = sidebar.unified_matches(false, &query.trim().to_lowercase()).collect();
            let mut single = sidebar.visible.clone();
            single.sort_unstable();
            assert_eq!(unified, single, "query {query:?}");
        }
        sidebar.set_query("bob");
        assert!(sidebar.visible.is_empty());
    }

    #[test]
    fn a_replaced_room_leaves_the_list_once_the_new_one_is_joined_and_comes_back_if_it_is_left() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        let old = RoomInfo { tombstoned: true, successor: Some("!new:t.invalid".into()), ..Default::default() };
        upsert(&mut sidebar, account, "!old:t.invalid", "old", old);
        assert_eq!(names(&sidebar), ["old"], "not joined yet: the old room stays");
        assert_eq!(sidebar.replacement_of(&scope(account, "!old:t.invalid")).as_deref(), Some("!new:t.invalid"));
        upsert(&mut sidebar, account, "!new:t.invalid", "new", RoomInfo { predecessor: Some("!old:t.invalid".into()), ..Default::default() });
        assert_eq!(names(&sidebar), ["new"]);
        assert_eq!(sidebar.unified_matches(false, "").count(), 1);
        sidebar.apply_diff(RoomListDiff::Remove(scope(account, "!new:t.invalid")));
        assert_eq!(names(&sidebar), ["old"]);
    }

    /// The reproduction of the federated invite: the engine projects it as `invited`
    /// (also over federation) and the list used to drop it.
    #[test]
    fn a_federated_invite_gets_a_row_first_in_the_list_and_never_opens_a_conversation() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        let chat = RoomInfo { preview: Some("x".into()), joined_members: 2, ..Default::default() };
        upsert(&mut sidebar, account, "!a:t.invalid", "chat", chat);
        upsert(&mut sidebar, account, "!inv:127.0.0.1:8448", "gnobbi-test-fed-invite", invite());
        assert_eq!(names(&sidebar), ["gnobbi-test-fed-invite", "chat"]);
        assert_eq!(sidebar.invite_count(), 1);
        sidebar.select(&scope(account, "!inv:127.0.0.1:8448"));
        assert!(sidebar.selected().is_none(), "an invitation is not an open conversation");
        assert!(sidebar.selected_invite().is_some());
    }

    #[test]
    fn a_request_row_opens_a_page_and_takes_the_directory_name() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        sidebar.name_request("!k:t.invalid", "Cantina");
        let request = RoomInfo { invited: true, knocked: true, ..Default::default() };
        upsert(&mut sidebar, account, "!k:t.invalid", "!k:t.invalid", request.clone());
        assert_eq!(names(&sidebar), ["Cantina"]);
        sidebar.select(&scope(account, "!k:t.invalid"));
        assert!(sidebar.selected().is_none() && sidebar.has_page(), "the phone must leave the list for it");
        upsert(&mut sidebar, account, "!k:t.invalid", "Cantina vera", request);
        assert_eq!(names(&sidebar), ["Cantina vera"], "the name from the server wins once it arrives");
    }

    #[test]
    fn invites_ignore_the_empty_rule_spaces_and_survive_a_restart_projection() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        // Alone in the room and nothing unread: a joined room like this is listed too, and an invitation is.
        let lonely = RoomInfo { invited: true, joined_members: 1, ..Default::default() };
        upsert(&mut sidebar, account, "!dm:t.invalid", "Anna", lonely);
        let space = RoomInfo { invited: true, is_space: true, ..Default::default() };
        upsert(&mut sidebar, account, "!sp:t.invalid", "Spazio", space);
        assert_eq!(names(&sidebar), ["Anna", "Spazio"]);
        assert_eq!(sidebar.spaces().count(), 0, "an invited space is not in the rail");
        sidebar.set_query("ann");
        assert_eq!(names(&sidebar), ["Anna"]);
    }

    #[test]
    fn a_room_without_a_name_is_listed_under_the_label_the_engine_gives() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        upsert(&mut sidebar, account, "!x:t.invalid", "!x:t.invalid", invite());
        assert_eq!(names(&sidebar), ["!x:t.invalid"]);
    }

    #[test]
    fn many_invites_stay_ahead_of_more_than_twenty_rooms() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        for i in 0..30 {
            let info = RoomInfo { preview: Some("x".into()), joined_members: 2, ..Default::default() };
            upsert(&mut sidebar, account, &format!("!r{i}:t.invalid"), &format!("room{i:02}"), info);
        }
        for i in 0..3 {
            upsert(&mut sidebar, account, &format!("!i{i}:t.invalid"), &format!("inv{i}"), invite());
        }
        assert_eq!(sidebar.visible_indices().len(), 33);
        assert!(names(&sidebar)[..3].iter().all(|n| n.starts_with("inv")));
        assert!(sidebar.rooms()[sidebar.visible_indices()[3]].name.starts_with("room"));
    }

    #[test]
    fn a_room_outside_the_active_view_can_still_be_opened() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        let info = || RoomInfo { joined_members: 2, preview: Some("x".into()), ..Default::default() };
        upsert(&mut sidebar, account, "!a:t.invalid", "a", info());
        upsert(&mut sidebar, account, "!b:t.invalid", "b", info());
        sidebar.set_query("b");
        let a = scope(account, "!a:t.invalid");
        assert!(!sidebar.select(&a));
        assert!(sidebar.select_outside_view(&a));
        assert_eq!(sidebar.selected().map(|r| &r.scope), Some(&a));
    }

    #[test]
    fn only_the_user_counts_as_opening_a_room() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        let info = || RoomInfo { joined_members: 2, preview: Some("x".into()), ..Default::default() };
        upsert(&mut sidebar, account, "!a:t.invalid", "a", info());
        upsert(&mut sidebar, account, "!b:t.invalid", "b", info());
        let (a, b) = (scope(account, "!a:t.invalid"), scope(account, "!b:t.invalid"));
        // the automatic first pick, its removal (the pick moves on) and the restore's own open are not the user
        sidebar.apply_diff(RoomListDiff::Remove(a.clone()));
        assert!(sidebar.select_outside_view(&b));
        assert_eq!(sidebar.picks(), 0);
        assert!(sidebar.select(&b));
        assert_eq!(sidebar.picks(), 1, "a click on the open row is a choice too");
    }

    #[test]
    fn successful_leave_removes_the_row_without_waiting_for_sync() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        let room = scope(account, "!a:t.invalid");
        upsert(&mut sidebar, account, "!a:t.invalid", "a", RoomInfo { joined_members: 2, preview: Some("x".into()), ..Default::default() });
        assert_eq!(sidebar.selected().map(|r| &r.scope), Some(&room));
        sidebar.room_left(&room, Ok(()));
        assert!(sidebar.rooms().iter().all(|r| r.scope != room));
        assert!(sidebar.selected().is_none());
    }

    #[test]
    fn a_leave_in_flight_keeps_the_row_until_the_server_answers_and_reports_the_open_chat() {
        use matrix_engine::operations::OperationError::Transport;
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        let (a, b) = (scope(account, "!a:t.invalid"), scope(account, "!b:t.invalid"));
        upsert(&mut sidebar, account, "!a:t.invalid", "a", RoomInfo { joined_members: 2, preview: Some("x".into()), ..Default::default() });
        upsert(&mut sidebar, account, "!b:t.invalid", "b", RoomInfo { joined_members: 2, preview: Some("x".into()), ..Default::default() });
        assert!(sidebar.select(&a));
        assert!(sidebar.begin_leave(a.clone()) && sidebar.is_leaving(&a) && !sidebar.is_leaving(&b));
        assert!(!sidebar.begin_leave(a.clone()), "no second request while one runs");
        assert!(sidebar.rooms().iter().any(|r| r.scope == a), "nothing is removed before the answer");
        assert!(!sidebar.room_left(&a, Err(Transport)) && !sidebar.is_leaving(&a));
        assert!(sidebar.rooms().iter().any(|r| r.scope == a) && sidebar.leave_error(&a).is_some());
        assert!(sidebar.begin_leave(a.clone()));
        assert!(sidebar.room_left(&a, Ok(())), "the open chat was left");
        assert!(sidebar.rooms().iter().all(|r| r.scope != a) && !sidebar.is_leaving(&a));
        assert!(sidebar.selected().is_none(), "two columns: an empty panel, not the first row");
        upsert(&mut sidebar, account, "!b:t.invalid", "b2", RoomInfo { joined_members: 2, preview: Some("y".into()), ..Default::default() });
        assert!(sidebar.selected().is_none(), "a sync does not pick one either");
        assert!(sidebar.select(&b) && sidebar.selected().is_some(), "the user's pick works again");
    }

    #[test]
    fn leaving_a_room_that_is_not_open_keeps_the_open_one() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        let (a, b) = (scope(account, "!a:t.invalid"), scope(account, "!b:t.invalid"));
        for id in ["!a:t.invalid", "!b:t.invalid"] {
            upsert(&mut sidebar, account, id, id, RoomInfo { joined_members: 2, preview: Some("x".into()), ..Default::default() });
        }
        assert!(sidebar.select(&b));
        assert!(!sidebar.room_left(&a, Ok(())));
        assert_eq!(sidebar.selected().map(|r| &r.scope), Some(&b));
    }

    #[test]
    fn a_room_the_sdk_no_longer_has_joined_is_dropped_not_reported_as_not_found() {
        use matrix_engine::operations::OperationError::Unavailable;
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        let a = scope(account, "!a:t.invalid");
        upsert(&mut sidebar, account, "!a:t.invalid", "a", RoomInfo { joined_members: 2, preview: Some("x".into()), ..Default::default() });
        sidebar.room_left(&a, Err(Unavailable));
        assert!(sidebar.rooms().is_empty() && sidebar.leave_error(&a).is_none());
    }

    #[test]
    fn an_empty_room_is_listed_and_leaving_it_removes_it() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        let e = scope(account, "!e:t.invalid");
        upsert(&mut sidebar, account, "!e:t.invalid", "vuota", RoomInfo { joined_members: 1, ..Default::default() });
        assert_eq!(names(&sidebar), ["vuota"]);
        upsert(&mut sidebar, account, "!t:t.invalid", "t", RoomInfo { joined_members: 2, preview: Some("x".into()), tags: vec!["u.work".into()], ..Default::default() });
        sidebar.room_left(&e, Ok(()));
        assert_eq!(names(&sidebar), ["t"]);
    }

    #[test]
    fn a_failed_leave_shows_one_error_line_on_its_row_until_the_next_click() {
        use matrix_engine::operations::OperationError::{Forbidden, Transport};
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        let (a, b) = (scope(account, "!a:t.invalid"), scope(account, "!b:t.invalid"));
        upsert(&mut sidebar, account, "!a:t.invalid", "a", RoomInfo { joined_members: 2, preview: Some("x".into()), ..Default::default() });
        upsert(&mut sidebar, account, "!b:t.invalid", "b", RoomInfo { joined_members: 2, preview: Some("x".into()), ..Default::default() });
        sidebar.room_left(&a, Err(Transport));
        assert_eq!(sidebar.leave_error(&a), Some("Connection failed"));
        assert_eq!(sidebar.leave_error(&b), None);
        sidebar.room_left(&a, Err(Forbidden));
        assert_eq!(sidebar.leave_error(&a), Some("Not allowed by the server"));
        assert!(sidebar.rooms().iter().any(|r| r.scope == a), "a refused leave never removes the row");
        assert!(sidebar.select(&b));
        assert_eq!(sidebar.leave_error(&a), None);
        sidebar.room_left(&a, Err(Transport));
        sidebar.room_left(&a, Ok(()));
        assert_eq!(sidebar.leave_error(&a), None);
    }

    #[test]
    fn accepting_is_one_click_rejecting_needs_a_second_and_nothing_goes_out_unasked() {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        let (inv, other) = (scope(account, "!i:t.invalid"), scope(account, "!o:t.invalid"));
        upsert(&mut sidebar, account, "!i:t.invalid", "inv", invite());
        upsert(&mut sidebar, account, "!o:t.invalid", "other", invite());
        assert_eq!(sidebar.invite_state(&inv), InviteState::Idle);
        // reject: first click only asks; a click elsewhere disarms
        assert_eq!(sidebar.answer_invite(&inv, false), None);
        assert_eq!(sidebar.invite_state(&inv), InviteState::ConfirmReject);
        assert_eq!(sidebar.answer_invite(&other, false), None);
        assert_eq!(sidebar.invite_state(&inv), InviteState::Idle);
        assert_eq!(sidebar.answer_invite(&other, false), Some(false));
        assert_eq!(sidebar.invite_state(&other), InviteState::Busy);
        assert_eq!(sidebar.answer_invite(&other, true), None, "busy rows take no second answer");
        // accept fails: the row stays, shows the error, and Riprova sends again
        assert_eq!(sidebar.answer_invite(&inv, true), Some(true));
        sidebar.invite_answered(&inv, false);
        assert_eq!(sidebar.invite_state(&inv), InviteState::Failed);
        assert_eq!(sidebar.answer_invite(&inv, true), Some(true));
        // the sync then joins the room: the row becomes a conversation and the state is gone
        upsert(&mut sidebar, account, "!i:t.invalid", "inv", RoomInfo { joined_members: 2, preview: Some("x".into()), ..Default::default() });
        assert_eq!(sidebar.invite_state(&inv), InviteState::Idle);
        assert!(sidebar.is_joined(&inv));
        assert_eq!(sidebar.invite_count(), 1);
        // the other one is left: the sync removes it
        sidebar.apply_diff(RoomListDiff::Remove(other.clone()));
        assert_eq!(sidebar.invite_count(), 0);
        assert_eq!(sidebar.answer_invite(&other, true), None, "no invitation, no answer");
    }
}

#[cfg(test)]
mod favourite_tests {
    use super::*;
    use matrix_engine::operations::{OperationError, TagEdit};

    fn one() -> (Sidebar, RoomScope) {
        let account = AccountId::new(1);
        let mut sidebar = Sidebar::connected(account);
        let scope = RoomScope { account_id: account, room_id: RoomId::new("!r:x") };
        sidebar.rooms.push(SidebarRoom {
            scope: scope.clone(),
            name: "r".into(),
            initials: "R".into(),
            preview: String::new(),
            time: "",
            color: 0,
            unread: 0,
            info: Default::default(),
        });
        sidebar.set_query("");
        (sidebar, scope)
    }

    #[test]
    fn mode_flips_at_once_and_a_failed_write_restores_it_with_one_line() {
        use matrix_domain::notifications::RoomNotifyMode::*;
        let (mut s, scope) = one();
        assert!(s.set_mode(&scope, Mute) && s.rooms()[0].info.muted());
        assert!(!s.set_mode(&scope, AllMessages), "one write at a time");
        s.mode_done(Err(matrix_engine::operations::OperationError::Forbidden));
        assert_eq!((s.notify_mode(&scope), s.mode_error()), (AllMessages, Some("Not allowed by the server")));
        assert!(!s.set_mode(&scope, AllMessages), "unchanged mode sends nothing");
        assert!(s.set_mode(&scope, MentionsAndKeywordsOnly) && s.mode_error().is_none());
        s.mode_done(Ok(()));
        assert_eq!(s.notify_mode(&scope), MentionsAndKeywordsOnly);
    }

    #[test]
    fn toggle_flips_at_once_and_the_row_pins() {
        let (mut s, scope) = one();
        assert!(!s.rooms()[0].pinned());
        let edit = s.toggle_tag(&scope, FAVOURITE);
        assert_eq!(edit, Some(TagEdit::Assign { room_id: "!r:x".into(), tag: FAVOURITE.into(), on: true }));
        assert!(s.is_favourite(&scope) && s.rooms()[0].pinned());
        assert!(s.toggle_tag(&scope, FAVOURITE).is_none(), "one toggle at a time");
        s.tag_done(Ok(()));
        assert!(s.is_favourite(&scope) && s.tag_error().is_none());
        let off = s.toggle_tag(&scope, FAVOURITE);
        assert!(matches!(off, Some(TagEdit::Assign { on: false, .. })));
        assert!(!s.rooms()[0].pinned());
    }

    #[test]
    fn menu_label_follows_the_state() {
        let (mut s, scope) = one();
        assert!(!s.is_favourite(&scope));
        s.toggle_tag(&scope, FAVOURITE);
        assert!(s.is_favourite(&scope));
        s.tag_done(Ok(()));
        s.toggle_tag(&scope, FAVOURITE);
        assert!(!s.is_favourite(&scope));
    }

    #[test]
    fn failure_restores_the_real_state_with_one_line() {
        let (mut s, scope) = one();
        s.toggle_tag(&scope, FAVOURITE);
        s.tag_done(Err(OperationError::Transport));
        assert!(!s.is_favourite(&scope));
        assert_eq!(s.tag_error(), Some("Connection failed"));
        assert!(!s.tag_pending());
        // the same from the favourite side
        s.tag_done(Ok(()));
        s.toggle_tag(&scope, FAVOURITE);
        s.tag_done(Ok(()));
        s.toggle_tag(&scope, FAVOURITE);
        s.tag_done(Err(OperationError::Forbidden));
        assert!(s.is_favourite(&scope));
        assert_eq!(s.tag_error(), Some("Not allowed by the server"));
    }

    fn tags(s: &Sidebar, scope: &RoomScope) -> Vec<String> {
        s.rooms.iter().find(|r| r.scope == *scope).unwrap().info.tags.clone()
    }

    #[test]
    fn low_priority_label_and_row_flip_at_once() {
        let (mut s, scope) = one();
        assert!(!s.has_tag(&scope, LOW_PRIORITY));
        assert!(!s.rooms()[0].low_priority());
        let edit = s.toggle_tag(&scope, LOW_PRIORITY);
        assert_eq!(edit, Some(TagEdit::Assign { room_id: "!r:x".into(), tag: LOW_PRIORITY.into(), on: true }));
        assert!(s.has_tag(&scope, LOW_PRIORITY));
        assert!(s.rooms()[0].low_priority());
        s.tag_done(Ok(()));
        let off = s.toggle_tag(&scope, LOW_PRIORITY);
        assert!(matches!(off, Some(TagEdit::Assign { on: false, .. })));
        assert!(!s.rooms()[0].low_priority());
    }

    #[test]
    fn each_tag_turns_the_other_off_in_the_same_flip() {
        let (mut s, scope) = one();
        s.toggle_tag(&scope, FAVOURITE);
        s.tag_done(Ok(()));
        let edit = s.toggle_tag(&scope, LOW_PRIORITY);
        assert!(matches!(edit, Some(TagEdit::Assign { on: true, .. })), "one edit, no second request");
        assert!(s.has_tag(&scope, LOW_PRIORITY) && !s.is_favourite(&scope));
        s.tag_done(Ok(()));
        s.toggle_tag(&scope, FAVOURITE);
        assert!(s.is_favourite(&scope) && !s.has_tag(&scope, LOW_PRIORITY));
    }

    #[test]
    fn failure_restores_both_tags() {
        let (mut s, scope) = one();
        s.toggle_tag(&scope, FAVOURITE);
        s.tag_done(Ok(()));
        let before = tags(&s, &scope);
        s.toggle_tag(&scope, LOW_PRIORITY);
        s.tag_done(Err(OperationError::Transport));
        assert_eq!(tags(&s, &scope), before);
        assert!(s.is_favourite(&scope) && !s.has_tag(&scope, LOW_PRIORITY));
        assert_eq!(s.tag_error(), Some("Connection failed"));
    }
}

#[cfg(test)]
mod space_tree_tests {
    use super::*;
    use matrix_engine::{RoomInfo, RoomSummary};

    const ACCOUNT: AccountId = AccountId::new(1);

    fn scope(id: &str) -> RoomScope {
        RoomScope { account_id: ACCOUNT, room_id: RoomId::new(format!("!{id}:t.invalid")) }
    }

    /// Upserts a room (`kids` = `m.space.child` ids; a space when `is_space`).
    fn put(s: &mut Sidebar, id: &str, is_space: bool, kids: &[&str], unread: u64, tags: &[&str]) {
        s.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary {
            scope: scope(id),
            name: id.into(),
            unread,
            info: RoomInfo {
                preview: Some("x".into()),
                is_space,
                children: kids.iter().map(|k| RoomId::new(format!("!{k}:t.invalid"))).collect(),
                tags: tags.iter().map(|t| (*t).into()).collect(),
                ..Default::default()
            },
        })));
    }

    fn rooms(s: &mut Sidebar, ids: &[&str]) {
        ids.iter().for_each(|id| put(s, id, false, &[], 0, &[]));
    }

    fn spaces(s: &mut Sidebar, list: &[(&str, &[&str])]) {
        list.iter().for_each(|(id, kids)| put(s, id, true, kids, 0, &[]));
    }

    /// Names shown with `space` selected, sorted (the order has its own test).
    fn inside(s: &mut Sidebar, space: &str) -> Vec<String> {
        assert!(s.set_space(Some(scope(space))));
        let mut v: Vec<String> = s.visible_indices().iter().map(|&i| s.rooms()[i].name.clone()).collect();
        v.sort();
        v
    }

    fn badge(s: &Sidebar, space: &str) -> u64 {
        s.navigation_entries().iter().find(|e| e.scope == Some(scope(space))).unwrap().unread
    }

    #[test]
    fn two_levels_of_subspaces_all_show_up() {
        let mut s = Sidebar::connected(ACCOUNT);
        rooms(&mut s, &["r1", "r2", "r3"]);
        spaces(&mut s, &[("top", &["r1", "mid"]), ("mid", &["r2", "deep"]), ("deep", &["r3"])]);
        assert_eq!(inside(&mut s, "top"), ["r1", "r2", "r3"]);
    }

    #[test]
    fn a_room_in_two_subspaces_shows_once() {
        let mut s = Sidebar::connected(ACCOUNT);
        rooms(&mut s, &["shared", "x", "y"]);
        spaces(&mut s, &[("top", &["m1", "m2", "shared"]), ("m1", &["shared", "x"]), ("m2", &["shared", "y"])]);
        assert_eq!(inside(&mut s, "top"), ["shared", "x", "y"]);
    }

    #[test]
    fn a_cycle_between_spaces_ends_and_each_side_sees_both_rooms() {
        let mut s = Sidebar::connected(ACCOUNT);
        rooms(&mut s, &["ra", "rb"]);
        spaces(&mut s, &[("A", &["B", "ra"]), ("B", &["A", "rb"])]);
        assert_eq!(inside(&mut s, "A"), ["ra", "rb"]);
        assert_eq!(inside(&mut s, "B"), ["ra", "rb"]);
        // Self-loop too.
        spaces(&mut s, &[("S", &["S", "ra"])]);
        assert_eq!(inside(&mut s, "S"), ["ra"]);
    }

    #[test]
    fn a_selected_subspace_shows_only_its_branch() {
        let mut s = Sidebar::connected(ACCOUNT);
        rooms(&mut s, &["top_room", "mid_room", "deep_room", "other_room", "loose"]);
        spaces(&mut s, &[("top", &["top_room", "mid", "other"]), ("mid", &["mid_room", "deep"]), ("deep", &["deep_room"]), ("other", &["other_room"])]);
        assert_eq!(inside(&mut s, "mid"), ["deep_room", "mid_room"]);
        assert_eq!(inside(&mut s, "deep"), ["deep_room"]);
        assert_eq!(inside(&mut s, "other"), ["other_room"]);
        // No parent leaks down: «loose» is in no space.
        assert!(!inside(&mut s, "top").contains(&"loose".to_string()));
    }

    #[test]
    fn spaces_are_never_listed_but_dms_are() {
        let mut s = Sidebar::connected(ACCOUNT);
        rooms(&mut s, &["r"]);
        s.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary {
            scope: scope("dm"),
            name: "dm".into(),
            unread: 0,
            info: RoomInfo { preview: Some("x".into()), joined_members: 2, dm_user_id: Some("@u:t.invalid".into()), ..Default::default() },
        })));
        spaces(&mut s, &[("top", &["mid", "r", "dm"]), ("mid", &["deep"]), ("deep", &[])]);
        assert_eq!(inside(&mut s, "top"), ["dm", "r"]);
    }

    #[test]
    fn a_space_without_children_is_empty() {
        let mut s = Sidebar::connected(ACCOUNT);
        rooms(&mut s, &["r"]);
        spaces(&mut s, &[("empty", &[])]);
        assert!(inside(&mut s, "empty").is_empty());
        assert_eq!(badge(&s, "empty"), 0);
    }

    #[test]
    fn a_subspace_not_joined_or_only_invited_adds_nothing() {
        let mut s = Sidebar::connected(ACCOUNT);
        rooms(&mut s, &["r", "hidden"]);
        spaces(&mut s, &[("top", &["ghost", "inv", "r"])]); // «ghost»: no row at all
        put(&mut s, "inv", true, &["hidden"], 0, &[]);
        s.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary {
            scope: scope("inv"),
            name: "inv".into(),
            unread: 0,
            info: RoomInfo { is_space: true, invited: true, children: vec![RoomId::new("!hidden:t.invalid")], ..Default::default() },
        })));
        let seen = inside(&mut s, "top");
        assert!(seen.contains(&"r".to_string()) && !seen.contains(&"hidden".to_string()), "{seen:?}");
    }

    #[test]
    fn order_is_pinned_then_recency_then_low_priority() {
        let mut s = Sidebar::connected(ACCOUNT);
        put(&mut s, "new", false, &[], 0, &[]);
        put(&mut s, "old", false, &[], 0, &[]);
        put(&mut s, "pin", false, &[], 0, &["m.favourite"]);
        put(&mut s, "low", false, &[], 0, &["m.lowpriority"]);
        spaces(&mut s, &[("top", &["mid", "low", "old"]), ("mid", &["new", "pin"])]);
        // SDK order: low is the most recent, then new, pin, old.
        s.set_order(["low", "new", "pin", "old"].map(scope).to_vec());
        assert!(s.set_space(Some(scope("top"))));
        assert_eq!(names(&s), ["pin", "new", "old", "low"]);
    }

    fn names(s: &Sidebar) -> Vec<&str> {
        s.visible_indices().iter().map(|&i| s.rooms()[i].name.as_str()).collect()
    }

    #[test]
    fn the_badge_sums_the_same_rooms_the_list_shows() {
        let mut s = Sidebar::connected(ACCOUNT);
        put(&mut s, "a", false, &[], 1, &[]);
        put(&mut s, "b", false, &[], 2, &[]);
        put(&mut s, "c", false, &[], 4, &[]);
        put(&mut s, "out", false, &[], 8, &[]);
        spaces(&mut s, &[("top", &["mid", "a"]), ("mid", &["b", "deep", "a"]), ("deep", &["c", "top"])]);
        let listed: u64 = {
            inside(&mut s, "top");
            s.visible_indices().iter().map(|&i| s.rooms()[i].unread).sum()
        };
        assert_eq!((listed, badge(&s, "top"), badge(&s, "mid")), (7, 7, 7)); // a counted once, «out» never
        assert_eq!(badge(&s, "deep"), 7); // cycle: the whole tree sits under it
    }

    #[test]
    fn the_cache_follows_hierarchy_changes_and_rooms_entering_or_leaving() {
        let mut s = Sidebar::connected(ACCOUNT);
        put(&mut s, "a", false, &[], 1, &[]);
        spaces(&mut s, &[("top", &["mid"]), ("mid", &[])]);
        assert_eq!(inside(&mut s, "top"), Vec::<String>::new());
        // The subspace gains a child that is already joined.
        spaces(&mut s, &[("mid", &["a"])]);
        assert_eq!(inside(&mut s, "top"), ["a"]);
        assert_eq!(badge(&s, "top"), 1);
        // A room that was only named by the hierarchy arrives.
        spaces(&mut s, &[("mid", &["a", "late"])]);
        put(&mut s, "late", false, &[], 2, &[]);
        assert_eq!(inside(&mut s, "top"), ["a", "late"]);
        assert_eq!(badge(&s, "top"), 3);
        // The room leaves.
        s.apply_diff(RoomListDiff::Remove(scope("late")));
        assert_eq!(inside(&mut s, "top"), ["a"]);
        // The subspace is detached from the top.
        spaces(&mut s, &[("top", &[])]);
        assert!(inside(&mut s, "top").is_empty());
        // A new subspace joins: the top follows it down.
        put(&mut s, "z", false, &[], 0, &[]);
        spaces(&mut s, &[("new", &["z"]), ("top", &["new"])]);
        assert_eq!(inside(&mut s, "top"), ["z"]);
    }
}
