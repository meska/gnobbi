//! Sign-in and restore for the egui frontend: the same engine route and form state machine as the
//! GPUI app (`SignInForm`), so messages, vault restore and error categories stay identical.
use matrix_desktop::i18n;
use eframe::egui;
use crate::avatar::Avatar;
use matrix_desktop::{AppDirs, DemoHistory, FormStatus, HistorySession, LiveMedia, LiveOperations, SignInForm};
use matrix_domain::{EventId, TimelineId};
use matrix_engine::history::MediaKind;
use matrix_engine::media::{MediaCommand, MediaEvent};
use matrix_engine::operations::{MoreHits, Operation, OperationCommand, OperationResult, SharedState, SharedTab};
use matrix_engine::{
    Receiver, RoomListEvent, RoomSyncStatus,
    room_sync::RoomListWorker,
    signin::{self, RecoveryState, SignInEvent, SignInMode, SignInUi},
};

/// Least time between two read receipts of a thread panel.
const THREAD_READ_GAP: std::time::Duration = std::time::Duration::from_secs(1);

#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub(crate) struct PendingSave {
    scope: matrix_domain::RoomScope,
    event: EventId,
    answer: std::sync::mpsc::Receiver<Option<std::path::PathBuf>>,
}

/// A tapped notification not yet on screen.
struct PendingOpen {
    target: matrix_desktop::notifications::OpenTarget,
    since: std::time::Instant,
    /// The list's user picks when last looked: a change means the user went elsewhere.
    picks: u64,
    opened: bool,
    /// When the event lookup may be sent (again); `resolved` once it answered.
    ask_after: Option<std::time::Instant>,
    resolved: bool,
}

/// The open thread: its page as last read, and the line being typed.
pub struct ThreadState {
    pub root: EventId,
    views: matrix_engine::ViewRequests,
    /// The root (when the room holds it) and the replies, as timeline rows; `None` until the first page.
    pub history: Option<matrix_desktop::DemoHistory>,
    /// The first page of replies has arrived (until then `history` holds at most the root).
    pub loaded: bool,
    at_start: bool,
    /// The first full page has placed the reader (on the first unread reply); later reads leave them there.
    placed: bool,
    pub heights: crate::timeline::Heights,
    pub failed: bool,
    pub draft: String,
    /// File, picture or voice note going out with the next send.
    pub attachment: Option<crate::attach::Pending>,
    pub reply_to: Option<(EventId, String)>,
    /// Right-clicked reply and where.
    pub menu: Option<(EventId, egui::Pos2)>,
    want: usize,
    /// Replies held when an older page was asked for; `Some` = that request is on its way.
    pub growing: Option<usize>,
    stalled: bool,
    pub tail_visible: bool,
    read_views: matrix_engine::ViewRequests,
    read_target: Option<EventId>,
    read_pending: bool,
    read_public: Option<bool>,
    read_at: Option<std::time::Instant>,
    /// Next re-read; the thread has no live feed of its own here.
    pub next_read: std::time::Instant,
    /// The read in flight: when it left and the `want` it asked for.
    pending: Option<(std::time::Instant, usize)>,
    /// Followed or not; `None` until the server answers, and for good when it has no thread subscriptions (no entry then).
    pub following: Option<bool>,
    /// Last time the follow state was asked; asked again while the thread shows «not followed» (a reply of ours subscribes on the server).
    follow_asked: Option<std::time::Instant>,
}

/// Older replies are asked for when the reader is near the top: one request at a time, never once the thread is whole
/// (`total` replies when the root says so, else the timeline's own start) or after a request that brought nothing.
fn wants_older(first_visible: usize, held: usize, total: Option<usize>, at_start: bool, stalled: bool, loading: bool) -> bool {
    first_visible <= 3 && !loading && !stalled && !total.map_or(at_start, |n| held >= n)
}

#[test]
fn thread_pages_back_near_the_top_once_and_stops_at_the_root() {
    assert!(wants_older(0, 50, Some(120), true, false, false), "the count wins over an early `at_start`");
    assert!(wants_older(3, 50, None, false, false, false));
    assert!(!wants_older(4, 50, Some(120), false, false, false), "not near the top");
    assert!(!wants_older(0, 50, Some(120), false, false, true), "one load at a time");
    assert!(!wants_older(0, 50, Some(120), false, true, false), "a page that brought nothing ends it");
    assert!(!wants_older(0, 120, Some(120), false, false, false), "whole thread");
    assert!(!wants_older(0, 3, None, true, false, false), "start reached");
}

impl ThreadState {
    /// A panel just opened: `seed` is the root as the room's timeline holds it (shown at once), the first
    /// read asks the cache alone (`want` 0).
    pub fn open(root: EventId, seed: Option<matrix_desktop::DemoHistory>) -> Self {
        Self { root, views: Default::default(), history: seed, loaded: false, at_start: false, placed: false, heights: Default::default(), failed: false, draft: String::new(), attachment: None, reply_to: None, menu: None, want: 0, growing: None, stalled: false, tail_visible: false, read_views: Default::default(), read_target: None, read_pending: false, read_public: None, read_at: None, next_read: std::time::Instant::now(), pending: None, following: None, follow_asked: None }
    }

    /// Time for a read. One in flight is not cancelled by the next (its answer would be thrown away): the next waits for it,
    /// unless it asks for something else or the first looks lost.
    fn read_due(&self) -> bool {
        self.next_read <= std::time::Instant::now()
            && !self.pending.is_some_and(|(at, asked)| asked == self.want && at.elapsed() < std::time::Duration::from_secs(15))
    }

    /// New activity in `room`: only the open room's concerns the open thread.
    fn activity(&mut self, room: &matrix_domain::RoomScope, open: Option<&matrix_domain::RoomScope>) {
        if open == Some(room) {
            self.next_read = std::time::Instant::now();
        }
    }

    /// The answer to the read in flight. The first one comes from the cache (`want` 0): it shows what is saved but
    /// the panel stays «loading» until the full page, which is asked for at once.
    pub fn page(&mut self, scope: &matrix_domain::RoomScope, result: Result<Box<matrix_engine::history::ThreadPage>, matrix_engine::operations::OperationError>) {
        let cached = self.pending.take().map_or(self.want == 0, |(_, asked)| asked == 0);
        let Ok(page) = result else {
            self.failed = true;
            self.growing = None;
            return;
        };
        let page = *page;
        if cached {
            self.want = 50;
            self.next_read = std::time::Instant::now();
        }
        if let Some(before) = self.growing.take() {
            self.stalled = page.replies.len() <= before;
        }
        // An empty cache answer leaves what is on screen (the root seeded from the room) alone.
        if !cached || !page.replies.is_empty() {
            // Rebuilt from the page: older replies land between the root and the ones held, which an append could not do.
            let mut rows = matrix_desktop::DemoHistory::new(scope.clone(), 0);
            rows.append_server(page.root.into_iter().chain(page.replies).collect());
            // The unsent ones come as pending rows («in invio», or failed), keyed by the queue's transaction ID.
            rows.project_local(page.local);
            self.history = Some(rows);
            self.at_start = page.at_start;
        }
        if !cached && !std::mem::replace(&mut self.placed, true) && let Some(first) = page.first_unread {
            self.heights.open_at(first);
            // Not read from where it was: the receipt waits until the newest reply is in view again.
            self.tail_visible = false;
        }
        self.loaded |= !cached;
        self.failed = false;
    }

    /// Rows pinned on top of the list: the root, when it is there.
    pub fn head(&self) -> usize {
        self.history.as_ref().and_then(|h| h.events().first()).is_some_and(|e| e.id.id == TimelineId::Server(self.root.clone())) as usize
    }

    /// The list scrolled to `first_visible`: asks for the older replies when it is time.
    pub fn scrolled(&mut self, first_visible: usize) {
        let Some(h) = self.history.as_ref().filter(|_| self.loaded) else { return };
        let held = h.events().len() - self.head();
        // A page that held no reply has nothing older to ask for (the root alone does not report a start).
        if held == 0 { return; }
        let total = h.events().first().filter(|_| self.head() == 1).and_then(|e| e.thread.as_ref()).and_then(|t| t.num_replies).map(|n| n as usize);
        if wants_older(first_visible, held, total, self.at_start, self.stalled, self.growing.is_some()) {
            self.growing = Some(held);
            self.want = self.want.saturating_add(50);
            self.next_read = std::time::Instant::now();
        }
    }
}

/// «Modifica stanza» form: what is typed, the picture dropped on it and whether the last try failed.
pub struct RoomEdit {
    /// Opened from a separate window of `scope`: drawn there, not in the main window.
    pub in_window: bool,
    pub name: String,
    pub topic: String,
    pub avatar: Option<std::path::PathBuf>,
    pub failed: bool,
    pub busy: bool,
    /// The room or space being edited.
    pub scope: matrix_domain::RoomScope,
    pub(crate) original: (String, String),
    /// Access rule as the server has it, and the one picked in the form.
    pub access: Option<matrix_engine::operations::AccessInfo>,
    pub join: String,
    /// Publication in the public directory as the server has it (never kept locally), or why it could not be read/written.
    pub visibility: Option<Result<matrix_engine::operations::VisibilityInfo, matrix_engine::operations::OperationError>>,
    /// Writes sent by «Save» and not answered yet (the rule and the room part are separate requests).
    pending: u8,
    /// A directory write is in flight: no second write and no Save until the server answers, so its error cannot be lost.
    pub listing: bool,
}

impl RoomEdit {
    /// One write answered; `true` when the last one is in and none failed: the form closes. A failure keeps it open.
    fn settled(&mut self, ok: bool) -> bool {
        self.pending = self.pending.saturating_sub(1);
        self.failed |= !ok;
        self.busy = self.pending > 0;
        !self.busy && !self.failed
    }
}

/// What «Retry» beside a failed action runs again.
enum Retry {
    Mark(matrix_domain::RoomScope, bool),
    Leave(matrix_domain::RoomScope),
    Feedback,
}

/// «Could not …», with the cause after it when there is one worth saying.
fn failed(what: &str, cause: Option<&str>) -> String {
    let what = i18n::t(what);
    cause.map_or_else(|| what.to_owned(), |cause| format!("{what}: {cause}"))
}

fn refusal(error: matrix_engine::operations::OperationError) -> Option<&'static str> {
    matches!(error, matrix_engine::operations::OperationError::Forbidden).then(|| i18n::t("Not allowed by the server"))
}

pub enum RoomAction {
    Mark(bool),
    Tag(&'static str),
    Mode(matrix_domain::notifications::RoomNotifyMode),
    Leave,
    /// Ask the engine which spaces can take or already hold the room (the menu shows the entries when the answer is in).
    Spaces,
    AddTo(matrix_domain::RoomScope),
    RemoveFrom(matrix_domain::RoomScope),
    /// Open the room in its own window (or bring the open one forward).
    OpenWindow,
    /// «Media, files and links» of the room, straight from the menu.
    Media,
    /// Bring back the translation bar the user put away.
    ShowTranslationBar,
}

/// Where a composer's files and voice note go: the open room's, the thread drawer's, or a secondary window's own room.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Target {
    #[default]
    Room,
    Thread,
    Window(matrix_domain::RoomScope),
}

/// Files read from disk: `(the composer they were picked in, [(name, bytes or None when unreadable / too big)])`.
type FileBatch = (Target, Option<matrix_domain::RoomScope>, Vec<(Option<String>, Option<Vec<u8>>)>);

/// Pause between two older pages that brought no picture: the viewer at the edge walks any gap of text without a fixed ceiling, but not in a tight loop.
const VIEWER_PAGE_PAUSE: std::time::Duration = std::time::Duration::from_millis(100);
/// Retries of a failed older page for the viewer (no ceiling), and the pause before each (both restart when a picture arrives or the user steps).
const VIEWER_RETRY_PAUSE: std::time::Duration = std::time::Duration::from_secs(1);
const VIEWER_RETRY_MAX: std::time::Duration = std::time::Duration::from_secs(30);

/// The pause before the `retries`-th new try of a failed older page: it doubles up to `VIEWER_RETRY_MAX`, so a slow server is asked at most twice a minute and the viewer never gives up while the SDK says there is more.
fn viewer_retry_pause(retries: u8) -> std::time::Duration {
    (VIEWER_RETRY_PAUSE * 2u32.pow(u32::from(retries.min(5)))).min(VIEWER_RETRY_MAX)
}

/// An attachment on its way out.
pub struct Upload {
    pub id: matrix_domain::TransactionId,
    pub name: String,
    pub sent: u64,
    pub total: u64,
    /// The room it goes to: its card is shown there only (`None`: in every room).
    pub room: Option<matrix_domain::RoomScope>,
}

/// The «Poll results» screen: the poll, its voters once the engine has answered, the options with a long list unfolded.
pub struct PollVotesScreen {
    pub event: EventId,
    pub votes: Option<matrix_engine::poll_votes::PollVotesViewModel>,
    pub unfolded: Vec<String>,
    /// The poll as the timeline showed it when the voters were last asked for.
    seen: Option<matrix_domain::Poll>,
}

/// The list of a «Media, files and links» tab the session holds. `live`: read by the engine and followed by the sync since, so a
/// reopening needs no pass from the newest page; the sync's gap (limited timeline) drops the entry.
#[derive(Default)]
struct SharedHeld { state: SharedState, live: bool, used: u64 }

/// Lists held at most (every tab of every room counts); the least recently used goes first.
const SHARED_CACHE_CAP: usize = 256;

#[cfg(feature = "calls")]
struct Ringing {
    event: String,
    scope: matrix_domain::RoomScope,
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    _sound: Option<matrix_desktop::audio_player::AudioOutput>,
}

/// A direct chat of two: its call rings, is answered and ends as a whole.
#[cfg(feature = "calls")]
pub fn direct_call(info: &matrix_engine::RoomInfo) -> bool {
    matrix_engine::call::ringing::two_of_us(info.dm_user_id.is_some(), info.joined_members)
}

/// Any other room with somebody to call: people come and go from its call.
#[cfg(feature = "calls")]
pub fn group_call(info: &matrix_engine::RoomInfo) -> bool {
    info.joined_members >= 2 && !direct_call(info)
}

pub struct Session {
    pub form: SignInForm,
    reconnecting: bool,
    ui: SignInUi,
    /// The voice calls of this account, and the ring being played: notification and, on desktop, sound.
    #[cfg(feature = "calls")]
    pub calls: matrix_desktop::call::Account,
    #[cfg(feature = "calls")]
    pub call_video: crate::calls::Video,
    #[cfg(feature = "calls")]
    ringing: Option<Ringing>,
    /// Android and iOS: the call that waits for the microphone prompt (`Some(None)` = answering the ring).
    #[cfg(all(feature = "calls", any(target_os = "android", target_os = "ios")))]
    call_pending: Option<Option<String>>,
    /// Kept alive for the whole session: dropping it stops the backend.
    _worker: RoomListWorker,
    rooms: Receiver<RoomListEvent>,
    pub account: Option<matrix_domain::AccountId>,
    /// Catalog id of this account (worker ids repeat between profile folders); set by the window.
    pub catalog_id: Option<matrix_domain::AccountId>,
    /// The user id the catalog keeps for this account: known without the network, unlike the profile.
    pub catalog_user: Option<String>,
    /// Display names of the other connected accounts, set by the window (a title names the recipient only with 2+ accounts).
    pub peers: Vec<String>,
    /// A notification click waiting for its room: when it came and how many rooms the user had opened by then.
    pending_open: Option<PendingOpen>,
    /// The jump of a notification tap and when the tap arrived: it waits for the sync, not for the history's start.
    tap_jump: Option<(EventId, std::time::Instant)>,
    /// A tapped notification's event: if its row turns out to be a call still on, the answer card comes up.
    #[cfg(feature = "calls")]
    tap_call: Option<(EventId, std::time::Instant)>,
    /// The notified reply, to light in the thread panel once it is there.
    pub thread_flash: Option<EventId>,
    pub sidebar: matrix_desktop::Sidebar,
    /// The room «Esci» was picked for: the confirmation modal is open on it.
    pub leave_ask: Option<matrix_domain::RoomScope>,
    /// The open chat was just left: the shell goes back to the list (one column), then clears it.
    pub left_open: bool,
    pub room_error: Option<String>,
    /// A position was sent and the server has not answered yet (up to the engine's wait): the room shows «Sending location…».
    pub location_pending: bool,
    /// The last place sent from this account's map, for its next opening. Memory only: it leaves with the session.
    pub last_place: Option<crate::location::Place>,
    /// Live location: the shares of the room on screen and the user's own running one.
    pub live: crate::live_location::Shares,
    /// What «Retry» beside `room_error` runs, with the line it was offered for (another line has no button).
    room_retry: Option<(String, Retry)>,
    pub stickers: crate::stickers::Panel,
    /// The message whose picture is being fetched for the sticker editor.
    pub sticker_from: Option<EventId>,
    /// Animated-looking pictures (by mimetype) that decoded to one frame: still, so «Add to my stickers».
    pub(crate) still: std::collections::HashSet<EventId>,
    /// The sheet a tap on a sticker opens: message, sticker, moving.
    pub sticker_sheet: Option<(EventId, matrix_engine::stickers::Sticker, bool)>,
    /// An encrypted picture waits for the «saved unencrypted» confirmation: (message, animated).
    pub sticker_ask: Option<(EventId, bool)>,
    /// Spaces for the room whose menu was opened last; `None` inside until the engine answers.
    pub space_choices: Option<(matrix_domain::RoomScope, Option<matrix_engine::operations::SpaceChoices>)>,
    /// «Aggiungi a uno spazio» window: the room and the space picked so far.
    pub space_pick: Option<(matrix_domain::RoomScope, Option<matrix_domain::RoomScope>)>,
    /// «Inoltra a…» is open on a message.
    pub forward: Option<crate::forward_picker::Open>,
    /// Window of the selected space («Info spazio» / «Membri»).
    pub space_view: Option<crate::space::SpaceView>,
    /// What «Esci dallo spazio» is judged on, for the space whose «⋮» was opened last; `None` inside until the engine answers.
    pub space_facts: Option<(matrix_domain::RoomScope, Option<matrix_engine::operations::SpaceChildren>)>,
    /// The engine's answer to the last `place_space`, until the rail takes it.
    pub space_placed: Option<Result<(), matrix_engine::operations::OperationError>>,
    /// «Esci dallo spazio» window: the space and the «Dimentica» switch.
    pub space_exit: Option<(matrix_domain::RoomScope, bool)>,
    /// «Elimina spazio» window: the space and the name typed so far.
    pub space_delete: Option<(matrix_domain::RoomScope, String)>,
    /// The deletion runs (one at a time).
    pub space_deleting: bool,
    /// What the last «Elimina spazio» did: the space name and the report; shown until closed.
    pub space_report: Option<(String, Result<matrix_engine::operations::SpaceDeleted, matrix_engine::operations::OperationError>)>,
    /// Rights and banned users of the member list on screen.
    pub admin: Option<crate::members::Admin>,
    /// «Ignored users» of this account.
    pub ignored: crate::ignored::State,
    /// Join requests of the room whose info is open, when the user may review them.
    pub knocks: Option<crate::knocks::State>,
    history: HistorySession,
    /// Secondary windows, one per room (desktop): each reads the room through its own `HistorySession` on the same routes.
    pub windows: matrix_desktop::chat_windows::ChatWindows<crate::chat_window::ChatWindow>,
    pending: Option<matrix_engine::history::HistoryRequest>,
    route: Option<(matrix_engine::Sender<matrix_engine::history::HistoryRequest>, Receiver<matrix_engine::history::HistoryResult>)>,
    pub messages: Option<DemoHistory>,
    /// «Messaggi di stato» per room, saved in the profile folder.
    pub status_choices: matrix_desktop::RoomStatusChoices,
    send: Option<(matrix_engine::Sender<matrix_engine::sending::SendRequest>, Receiver<matrix_engine::sending::SendEvent>)>,
    drafts: std::collections::HashMap<matrix_domain::RoomScope, String>,
    pub draft: String,
    pub ops: LiveOperations,
    /// Joined members of the open room and the server's upload limit.
    pub members: Option<crate::members::MemberList>,
    /// The info panel shows the full member list (with search) instead of the room facts.
    pub members_page: bool,
    pub member_query: String,
    /// The member order was refreshed since the info panel opened: rows do not move while it is open.
    pub member_order_fresh: bool,
    /// Room and joined count the members list was asked for: a different count from the sync asks again.
    members_requested: Option<(matrix_domain::RoomScope, u64)>,
    /// The members read of the open room failed (error or timeout): «Retry» instead of the spinner.
    pub members_failed: bool,
    /// A role was changed here: members and rights are read again when the room's next event arrives.
    roles_stale: Option<matrix_domain::RoomScope>,
    upload_limit: Option<u64>,
    pub info_open: bool,
    /// «Media, files and links» open inside the Info panel.
    pub shared: Option<crate::shared::State>,
    /// Last list the engine gave for each (room, tab), shown at once on reopening; the engine's refresh replaces it. Memory only, dies with the session.
    shared_cache: std::collections::HashMap<(matrix_domain::RoomScope, SharedTab), SharedHeld>,
    shared_tick: u64,
    /// The open viewer steps through the shared media list, not through the chat.
    viewer_shared: bool,
    /// The voice note being played; dropping the output stops the sound.
    audio: Option<(EventId, matrix_desktop::audio_player::AudioOutput)>,
    /// Click/drag on a note whose download is still running: applied when it lands.
    audio_seek: Option<PendingSeek>,
    /// Waveform of the decoded note in `audio`: what the bubble draws when the sender sent none.
    audio_wave: Vec<f32>,
    /// Attachments going out, shown as cards with their progress until the server has them (or the user cancels).
    pub uploads: Vec<Upload>,
    /// Requests the send route had no room for yet: they go out in order as it frees up.
    outgoing: std::collections::VecDeque<matrix_engine::sending::SendRequest>,
    /// The room of the last send, until the app takes it (iOS donates it to the share sheet).
    pub sent_to: Option<matrix_domain::RoomScope>,
    /// A leave went through: an empty room list is then the truth, not a list still to arrive.
    pub left_any: bool,
    /// Files being read off the UI thread: batches (`thread`, files) arrive here; `reads` counts the batches on their way.
    shelf: crate::attach::Shelf<matrix_domain::RoomScope>,
    files_in: (std::sync::mpsc::Sender<FileBatch>, std::sync::mpsc::Receiver<FileBatch>),
    reads: usize,
    /// When the open viewer last asked for an older page, since the list last grew: the next one waits `VIEWER_PAGE_PAUSE`.
    viewer_asked_at: Option<std::time::Instant>,
    /// How many pictures the viewer's list had at the last tick: a different count means a page brought some.
    viewer_seen: usize,
    /// Since when the older page the viewer needs is `Failed`, and the retries made.
    viewer_failed_at: Option<std::time::Instant>,
    viewer_retries: u8,
    /// The full picture of the element the viewer left, read after it left: back on it, it shows at once.
    /// Cancel and progress of the sends, filled once the worker's session is up.
    send_control: matrix_engine::sending::ControlSlot,
    /// The file a card asked to open: its download ends in the system opener, with no viewer in between.
    opening_file: Option<EventId>,
    /// The attachment name (cleaned) the file is offered under when it is shared (Android).
    opening_name: String,
    /// The file being fetched goes to the share sheet (Share) rather than the system viewer (tap).
    opening_share: bool,
    opener: Option<std::sync::mpsc::Receiver<bool>>,
    /// A voice note being recorded (the microphone is open); `voice` is the note waiting to be sent with the next send.
    pub recorder: Option<matrix_desktop::voice_recorder::Recorder>,
    /// The composer the recording was started from: its bar shows there and the note goes to its room, thread or window.
    record_target: Target,
    /// Set by the app each frame: the window has focus, the newest message is in view, the «Conferme di lettura» setting.
    /// That setting (`Preferences::read_receipts`, on by default) is also the privacy switch for «is typing» and online presence:
    /// `reading.2` off = no typing notice and no presence is published.
    pub reading: (bool, bool, bool),
    /// The «Download automatico» settings and the network now in use, set by the app every frame.
    pub auto: (matrix_desktop::auto_download::AutoDownload, matrix_desktop::auto_download::Network),
    read_dirty: bool,
    /// Debounce for the receipt after a new event: nothing goes out before this.
    read_after: Option<std::time::Instant>,
    /// Rooms seen with unread messages: when one reaches zero its delivered alerts are removed.
    alerted_unread: std::collections::HashSet<String>,
    /// The shown room was opened with unread messages: first-unread anchor and progressive reading.
    unread_open: Option<unread::UnreadOpen>,
    pub unread_notice: Option<std::time::Instant>,
    /// People picked from the «@» list in the text being written.
    pub mentions: Vec<matrix_engine::sending::Mention>,
    pub aliases: Option<matrix_engine::alias::RoomAliases>,
    aliases_requested: Option<matrix_domain::RoomScope>,
    pub alias_error: Option<&'static str>,
    pub alias_input: String,
    pub focus_search: bool,
    pub quick_open: bool,
    pub edit: Option<RoomEdit>,
    notifications: matrix_domain::notifications::NotificationPolicy,
    _notify_worker: Option<matrix_desktop::notifications::NotificationWorker>,
    notify: Option<matrix_desktop::notifications::NotificationHandle>,
    /// Name the alerts carry as title (the account's own name once known).
    pub account_name: String,
    pub poll_open: bool,
    /// The «Poll results» screen of one poll.
    pub poll_votes: Option<PollVotesScreen>,
    pub thread: Option<ThreadState>,
    /// The open room's threads and how many are unread, followed live (`WatchThreads`).
    pub threads: matrix_engine::thread_watch::ThreadList,
    /// The «Threads» list of the open room is on screen.
    pub threads_open: bool,
    /// Since when the room's threads are awaited; None once the engine has answered.
    pub threads_wait: Option<std::time::Instant>,
    /// `(latest_ts_ms, root)` of the thread «next unread» last went to.
    thread_cursor: Option<(u64, EventId)>,
    pub verification: Option<matrix_desktop::DeviceVerification>,
    ver_route: Option<(matrix_engine::Sender<matrix_engine::verification::VerificationCommand>, Receiver<matrix_engine::verification::VerificationEvent>)>,
    /// Whether the server lets this account change its (name, picture); None until it has answered.
    pub profile_caps: Option<(bool, bool)>,
    /// A profile save is on its way; then its answer (the error is one line for the card).
    pub profile_busy: bool,
    pub profile_saved: Option<Result<(), &'static str>>,
    /// The file the running save writes; on iOS it goes to the share sheet when the save is done.
    share_after: std::path::PathBuf,
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    pub(crate) pending_save: Option<PendingSave>,
    /// Where each file saved this session went (memory only), for «Show in folder».
    saved_files: std::collections::HashMap<EventId, std::path::PathBuf>,
    sharing: bool,
    /// iOS: the share sheet shows the held video file; it is dropped (and deleted) when the sheet closes.
    sheet_on_video: bool,
    /// The video players of the chat and of the viewer (Apple: from memory), and what they are asked for.
    video: crate::video_ui::VideoUi,
    /// iOS: the viewer's video in AVKit's controller over egui, and where that stands.
    #[cfg(target_os = "ios")]
    native: Option<crate::native_video::Native>,
    #[cfg(target_os = "ios")]
    native_state: matrix_engine::native_fullscreen::NativeFullscreenState,
    /// The downloaded video bubbles drawn on screen last frame.
    pub video_seen: Vec<String>,
    /// The thread roots of the open room.
    pub thread_ask: ThreadAsk,
    /// The video the viewer waits for the bytes of, to play it with sound.
    video_wanted: Option<EventId>,
    /// Videos whose bytes could not be had; `true` when it is final. A passing failure is asked again only on the user's own step.
    video_failed: std::collections::HashMap<String, bool>,
    /// `Preferences::video_viewer_muted`, mirrored by [`Session::sync_viewer_muted`].
    viewer_muted: Option<bool>,
    /// `Preferences::video_viewer_volume`, mirrored by [`Session::sync_viewer_volume`].
    viewer_volume: u8,
    viewer_volume_unsaved: bool,
    /// The user changed it in the viewer and the preference does not know yet.
    viewer_muted_unsaved: bool,
    /// `Preferences::video_autoplay`, mirrored by [`Session::sync_autoplay`].
    autoplay: bool,
    /// The switch was flipped in the viewer and the preference does not know yet.
    autoplay_changed: Option<bool>,
    /// `Preferences::video_viewer_fill`, mirrored by [`Session::sync_viewer_fill`].
    viewer_fill: bool,
    /// What the viewer's button chose, until the settings take it.
    viewer_fill_changed: Option<bool>,
    /// The viewer's item was reached by autoplay, not by the user: the sound it carries on with (`true` = muted).
    autoplayed: Option<bool>,
    /// Videos in a row autoplay has skipped because they did not load.
    autoplay_skips: u8,
    /// The user's last step in the viewer went towards the newer items (the lists are newest first); `None` before any step.
    stepped_newer: Option<bool>,
    /// The video being read ahead of the one that plays.
    precache: Option<EventId>,
    /// Composer (thread or room) that asked for the microphone while the permission prompt was up.
    mic_pending: Option<Target>,
    pub new_open: bool,
    pub new_term: String,
    new_sent: String,
    pub users: matrix_engine::operations::SearchState,
    /// A new user search went out and its first answer (Searching/Idle) is not in yet: older answers are stale.
    users_gate: bool,
    /// Public rooms for the quick search, and the term last sent for them (None: nothing asked).
    pub public_rooms: matrix_engine::search::SearchState<matrix_engine::operations::DirectoryRoom>,
    rooms_sent: Option<matrix_desktop::quick_search::DirectoryRequest>,
    /// «Esplora stanze pubbliche» (own term/server/kind; shares `public_rooms` with the quick search, never both open).
    pub explore: Option<crate::explore::Explore>,
    /// Highlighted row of the quick search, counted over all groups.
    pub quick_sel: usize,
    pub new_failed: bool,
    /// The server's answer to the last failed «Nuova chat» start (empty: the plain «Failed»).
    pub new_error: &'static str,
    /// The DM being started is the feedback one: its composer gets the diagnostic line, a failure is a list line.
    feedback_pending: bool,
    feedback_focus: Option<matrix_domain::RoomScope>,
    /// Joins asked from the quick search or «Unisciti», by the command's target; a successful one is removed.
    pub joins: std::collections::HashMap<String, crate::join::JoinState>,
    /// Typed addresses whose room asks for a request (`true`) or can be joined (`false`), from `PreviewRoom`.
    pub knock_rooms: std::collections::HashMap<String, bool>,
    /// «Crea spazio» was sent and its answer is not in yet.
    pub new_busy: bool,
    pub pending_select: Option<matrix_domain::RoomScope>,
    /// The room of an upgrade link (`open_chain_room`) being joined: it opens when the join lands.
    follow_join: Option<String>,
    /// `pending_select` just landed on a room: the one-column shell leaves the list for it (also when the room was already listed).
    pub opened: bool,
    /// The space just created, shown in the rail as soon as the sync lists it.
    pending_space: Option<matrix_domain::RoomScope>,
    /// `last_room` in the profile folder: the room on screen, written at every change and reopened at the next start.
    last_file: std::path::PathBuf,
    last_room: Option<String>,
    /// `shared_view` in the profile folder: room, tab and first item on screen (id and date) of the open «Media, files and links», no content.
    shared_file: std::path::PathBuf,
    shared_saved: String,
    /// What `shared_file` held at the start, until the last room is back on screen and the panel reopens (or the user went elsewhere).
    shared_restore: Option<String>,
    /// The saved room is still to reopen.
    restoring: bool,
    /// Start-up restore: the user's room openings (`Sidebar::picks`) and when the sync went live (the 20 s run from there: the saved room can come after the first pages of the list).
    restore_ready_since: Option<std::time::Instant>,
    /// Commands from the UI waiting for the single send slot.
    op_queue: Vec<OperationCommand>,
    /// Our own typing notices, and who types where (for the room line and the chat list).
    typing_sender: matrix_desktop::typing::Sender,
    pub typers: matrix_desktop::typing::Typers,
    /// DM peers' presence; ours is decided by `presence_machine`, fed with `presence_event` (set by the window once per frame).
    pub presence: Presences,
    /// Status phrase of others, by user id: untrusted text, already one bounded line.
    pub statuses: std::collections::HashMap<String, String>,
    /// Ours as the server holds it; None until read (nothing to edit yet), Some(None) = no phrase.
    pub own_status: Option<Option<String>>,
    /// The server has presence: without it there is no phrase to set.
    pub presence_supported: bool,
    presence_asked: bool,
    /// The last phrase set here was refused.
    pub status_failed: bool,
    presence_machine: matrix_engine::presence::Machine,
    presence_t0: std::time::Instant,
    pub presence_event: Option<matrix_engine::presence::Event>,
    /// Somebody can see the app (focused, not minimized or hidden, not in the background): the only time peers' presence is read.
    pub watching: bool,
    /// Member whose card is open and what the engine answered about them.
    /// Open member card: seeded with what is known locally, then filled as the answers arrive.
    pub profile: Option<(String, matrix_engine::operations::UserProfile)>,
    /// A read for the open card failed.
    pub profile_failed: bool,
    /// What the user may do to the member of the open card, and the confirmation step of the action asked.
    pub rights: Option<matrix_engine::operations::MemberRights>,
    pub moderation_failed: bool,
    /// An action of the card went out and its answer is not in yet.
    pub moderating: bool,
    pub search_open: bool,
    pub search_term: String,
    search_sent: String,
    pub search: matrix_engine::operations::MessageSearchState,
    pub search_jump: Option<(EventId, bool)>,
    /// «Go to date»: the calendar and the day's chat.
    pub date: date::GoDate,
    /// Pinned events of the open room as the SDK reports them, whether the user may change them, and the list window.
    pub pins: matrix_domain::pinned::PinnedList,
    pub pins_may: bool,
    pub pins_open: bool,
    /// Messages of every room that match the room list's search field, and the term already sent for them.
    pub all_search: matrix_engine::operations::MessageSearchState,
    /// Since when `all_search` has been searching: the ghost rows of «Messaggi» fade in from it.
    pub search_wait: crate::loading::Clock,
    all_sent: String,
    /// The event a link asked for: if its jump gives up, the notice says so (a search hit keeps the generic one).
    link_jump: Option<EventId>,
    /// When the link's open began (the jump has `LINK_LIMIT` from here) and the SDK fetch of its event still in flight.
    link_started: Option<std::time::Instant>,
    link_check: Option<(matrix_domain::RoomScope, EventId)>,
    /// The term of the shown account's field while this account is parked under the merged list: it searches its own index for it.
    pub search_from: Option<String>,
    /// A message chosen in `all_search` of a room that is not open yet: the jump waits for the room.
    jump_after_open: Option<(matrix_domain::RoomScope, (EventId, bool))>,
    /// The message a jump landed on and when: drawn lit for a moment.
    pub flash: crate::highlight::Highlight,
    /// The searched word of the jump in flight (search hit), for `flash` to mark in the bubble.
    pub jump_term: Option<String>,
    /// A search hit of this account, tapped while it was still parked: its room opens as soon as the room list has the room (see `HIT_WAIT`).
    pub hit_wait: Option<(matrix_engine::operations::MessageHit, std::time::Instant)>,
    /// The «who reacted» popup: the pill it hangs from and the reaction it lists (a snapshot).
    pub who: Option<(eframe::egui::Rect, matrix_engine::history::Reaction)>,
    /// The separate window `who` belongs to.
    who_in: Option<matrix_domain::RoomScope>,
    media: LiveMedia,
    pub viewer: Option<crate::viewer::Viewer>,
    /// The full picture of the avatar the viewer shows, on its way.
    avatar_full: Option<std::sync::mpsc::Receiver<matrix_engine::avatar::AvatarPicture>>,
    /// The member card was opened from a message, not from the info panel: it stands alone (the info panel is off) and holds whether the panel was open before, to give it back on closing.
    pub chat_profile: Option<bool>,
    /// The separate window the member card belongs to.
    pub profile_window: Option<matrix_domain::RoomScope>,
    media_route: Option<(matrix_engine::Sender<MediaCommand>, Receiver<MediaEvent>)>,
    /// Thumbnails of the open room's pictures and videos, by event.
    pub pictures: std::collections::HashMap<EventId, egui::TextureHandle>,
    /// Decoded thumbnails of chats seen before, by MXC + size + method: coming back needs no network and no decoding. Emptied at logout.
    pub thumbs: matrix_desktop::thumb_cache::ThumbCache<egui::TextureHandle>,
    /// The column the pictures in memory were read for.
    preview_column: f32,
    #[cfg(feature = "stt-whisper")]
    pub transcripts: matrix_desktop::transcript_cache::TranscriptCache,
    #[cfg(feature = "stt-whisper")]
    pub speech: crate::transcription::View,
    #[cfg(feature = "stt-whisper")]
    speech_run: crate::speech_job::Run,
    #[cfg(feature = "stt-whisper")]
    speech_back: crate::speech_job::Back,
    #[cfg(feature = "stt-whisper")]
    translation: crate::speech_job::Translation,
    /// Translation of messages and of the draft.
    #[cfg(feature = "mt-local")]
    pub translate: crate::msg_translate::Run,
    /// The draft before its translation and after: «Show original» puts the first back while the second is untouched.
    #[cfg(feature = "mt-local")]
    draft_translated: Option<(matrix_domain::RoomScope, zeroize::Zeroizing<String>, zeroize::Zeroizing<String>)>,
    /// Sender photos by mxc; `None` = asked and none came (initials stay).
    pub avatars: crate::avatar::Avatars,
    avatar_failed: std::collections::HashMap<String, std::time::Instant>,
    /// Member pictures asked for through `MEMBER_AVATARS`, oldest first (see `avatar::trim_members`).
    member_avatars: Vec<String>,
    avatar_slot: matrix_engine::avatar::AvatarSlot,
    /// The «Link previews» setting (set by the app every frame); the engine's rule adds the room's encryption.
    pub link_previews: bool,
    /// The «Debug mode» setting (set by the app every frame): «Copy JSON source» in the message menu.
    pub developer: bool,
    /// Debug mode and «Origin labels» both on (set by the app every frame): the timeline paints the origin labels.
    pub origin_labels: bool,
    /// The source JSON the engine answered, waiting for the next `poll` to put it on the clipboard.
    json_copy: Option<String>,
    json_request: u64,
    json_copy_generation: u64,
    /// Debug mode: the «Cache» of the open room info, asked once per opening (`None` data: still loading).
    pub room_cache: Option<(matrix_domain::RoomScope, Option<matrix_engine::room_cache::RoomCache>)>,
    /// Previews the server returned, by URL; the cards read it through `Acts`. A URL with none is only in `previews_asked`.
    previews: std::sync::Arc<std::collections::HashMap<String, matrix_engine::link_preview::LinkPreview>>,
    previews_asked: std::collections::HashSet<String>,
    previews_chan: (std::sync::mpsc::Sender<(String, Option<matrix_engine::link_preview::LinkPreview>)>, std::sync::mpsc::Receiver<(String, Option<matrix_engine::link_preview::LinkPreview>)>),
    /// Sends of an incoming share still out, and how they ended (true = sent); see `share_try_send`.
    share_wait: std::collections::HashSet<matrix_domain::TransactionId>,
    pub share_done: Vec<(matrix_domain::TransactionId, bool)>,
    avatar_chan: (std::sync::mpsc::Sender<matrix_engine::avatar::AvatarPicture>, std::sync::mpsc::Receiver<matrix_engine::avatar::AvatarPicture>),
    op_route: Option<(matrix_engine::Sender<OperationCommand>, Receiver<OperationResult>)>,
    op_pending: Option<OperationCommand>,
    /// Message the next Enter replies to or edits; the draft it replaced waits in `parked`.
    pub target: Option<(matrix_domain::ScopedTimelineId, crate::composer::Mode)>,
    parked: String,
    /// Right-click menu: where it opened; "delete" waits for a second click.
    pub menu: Option<eframe::egui::Pos2>,
    /// The menu was opened by a long press: the message is lifted and the touch menu is shown instead (it outlives `menu` while it fades out).
    pub lift: Option<crate::touch_menu::Lift>,
    /// File dropped on the window, sent with the next Enter (the text is its caption).
    pub attachment: Option<crate::attach::Pending>,
    /// Short result line for the last save or refused attachment.
    pub notice: Option<String>,
    pub notice_shown: Option<(String, std::time::Instant)>,
    /// The failed tap's line and its room: it does not expire until touched or the room changes (it comes 45 s after the tap).
    notice_held: Option<(Option<matrix_domain::RoomScope>, String)>,
    pub confirm_delete: bool,
    /// The «Report» dialog.
    pub report: Option<crate::report::Dialog>,
    /// The «Upgrade room version» confirmation.
    pub upgrade: Option<crate::upgrade::Dialog>,
    /// The server's recommended room version; asked once per session (None until answered, or when the server gives none).
    pub recommended_version: Option<String>,
    pub version_asked: bool,
    pub confirm_end_poll: bool,
    /// The menu opened this frame: the click that opened it must not close it.
    pub menu_fresh: bool,
    pub(crate) draft_scope: Option<matrix_domain::RoomScope>,
    pub heights: crate::timeline::Heights,
    /// Reading position per room, saved on room change and on quit.
    scroll: crate::timeline::ScrollMemory,
    scroll_file: std::path::PathBuf,
    pub first_visible: usize,
    /// The reader is within the preload distance of the top (set by the list after each frame).
    pub near_top: bool,
    pub query: String,
    pub sync: Option<RoomSyncStatus>,
    /// What the debug mode's «Sync status» shows.
    pub sync_state: crate::sync_state::SyncState,
    /// Since when the room list has been waiting for the first sync.
    pub list_wait: crate::loading::Clock,
    pub homeserver: String,
    pub user: String,
    pub password: String,
    pub phrase: String,
}

/// The thread roots one chat view shows, and which of them it last asked the reply count of.
#[derive(Default)]
pub struct ThreadAsk {
    /// Set after drawing: the roots on screen and whether each has a count.
    pub seen: Vec<(EventId, bool)>,
    sent: Vec<(EventId, bool)>,
    /// A sync brought something: ask once more, for the rows the live read does not reach.
    again: Option<std::time::Instant>,
}

impl ThreadAsk {
    pub fn activity(&mut self) {
        self.again.get_or_insert_with(|| std::time::Instant::now() + matrix_desktop::SETTLE);
    }

    /// The view changed since the last ask: another frame must run to send it.
    pub fn changed(&self) -> bool {
        self.seen != self.sent
    }

    fn due(&mut self, now: std::time::Instant) -> Option<Vec<EventId>> {
        let again = self.again.is_some_and(|at| at <= now);
        if again {
            self.again = None;
        }
        if !again && !self.changed() {
            return None;
        }
        self.sent.clone_from(&self.seen);
        (!self.seen.is_empty()).then(|| self.seen.iter().map(|(id, _)| id.clone()).collect())
    }
}

/// The open room and the windows on `scope` read it again.
fn history_activity(history: &mut HistorySession, windows: &mut matrix_desktop::chat_windows::ChatWindows<crate::chat_window::ChatWindow>, scope: &matrix_domain::RoomScope) {
    history.activity(scope);
    for (s, w) in windows.iter_mut() {
        if s == scope { w.activity(scope); }
    }
}

/// A new message in the open room is read after this quiet time, so a burst sends one receipt.
const READ_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(500);

impl Session {
    /// Opens the default profile under the app data directory; a saved account unlocks by itself through the OS vault.
    /// Remote to end this account's worker with a server logout («Esci»).
    pub fn control(&self) -> matrix_engine::WorkerControl {
        self._worker.control()
    }

    pub fn start(dirs: &AppDirs, root: std::path::PathBuf, trust: Option<Vec<u8>>) -> Result<Session, String> {
        Self::start_mode(dirs, root, trust, false)
    }

    pub fn start_mode(dirs: &AppDirs, root: std::path::PathBuf, trust: Option<Vec<u8>>, password_login: bool) -> Result<Session, String> {
        matrix_desktop::create_private_dir(&root).map_err(|e| e.to_string())?;
        let status_dir = root.clone();
        let last_file = root.join("last_room");
        let sticker_file = root.join("stickers.json");
        let shared_file = root.join("shared_view");
        let shared_saved = std::fs::read_to_string(&shared_file).unwrap_or_default();
        let scroll_file = root.join("scroll_pos.json");
        let last_room = std::fs::read_to_string(&last_file).ok().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        let vault = signin::platform_source();
        let with_vault = vault.is_some();
        let (ui, pending) = match vault {
            Some(source) => signin::interactive_with_source(root, trust, source),
            None => signin::interactive(root, trust),
        };
        let pending = if password_login { pending.with_password_login() } else { pending };
        let (mut worker, rooms) = RoomListWorker::spawn(move || async move {
            pending.run().await.map_err(|_| matrix_engine::auth::AuthError::Storage)
        })
        .map_err(|e| e.to_string())?;
        crate::suspend::register(worker.control());
        let route = worker.take_history_route();
        let send = worker.take_send_route();
        let send_control = worker.send_control();
        let op_route = worker.take_operation_route();
        let notify_worker = matrix_desktop::notifications::NotificationWorker::spawn().ok();
        let ver_route = worker.take_verification_route();
        let media_route = worker.take_media_route();
        let avatar_slot = worker.avatar_slot();
        let mut form = SignInForm::default();
        form.vault = with_vault;
        #[cfg(feature = "calls")]
        let calls = {
            let (calls, job) = matrix_desktop::call::Account::new();
            worker.run_with_client(job);
            calls
        };
        Ok(Session {
            #[cfg(feature = "calls")]
            calls,
            #[cfg(feature = "calls")]
            call_video: Default::default(),
            #[cfg(all(feature = "calls", any(target_os = "android", target_os = "ios")))]
            call_pending: None,
            #[cfg(feature = "calls")]
            ringing: None,
            form,
            reconnecting: false,
            ui,
            _worker: worker,
            rooms,
            account: None,
            catalog_id: None,
            catalog_user: None,
            peers: Vec::new(),
            pending_open: None,
            tap_jump: None,
            #[cfg(feature = "calls")]
            tap_call: None,
            thread_flash: None,
            history: HistorySession::new(),
            ignored: Default::default(),
            windows: Default::default(),
            pending: None,
            route,
            send,
            drafts: Default::default(),
            status_choices: matrix_desktop::RoomStatusChoices::load(&status_dir),
            draft: String::new(),
            ops: LiveOperations::default(),
            members: None,
            members_page: false,
            member_query: String::new(),
            member_order_fresh: false,
            members_requested: None,
            members_failed: false,
            roles_stale: None,
            upload_limit: None,
            info_open: false,
            shared: None,
            shared_cache: Default::default(),
            shared_tick: 0,
            viewer_shared: false,
            audio: None,
            audio_seek: None,
            audio_wave: Vec::new(),
            uploads: Vec::new(),
            outgoing: Default::default(),
            sent_to: None,
            left_any: false,
            shelf: Default::default(),
            files_in: std::sync::mpsc::channel(),
            reads: 0,
            viewer_asked_at: None,
            viewer_seen: 0,
            viewer_failed_at: None,
            viewer_retries: 0,
            send_control,
            opening_file: None,
            opening_name: String::new(),
            opening_share: false,
            opener: None,
            recorder: None,
            record_target: Target::Room,
            reading: (false, false, true),
            auto: Default::default(),
            read_dirty: true,
            read_after: None,
            alerted_unread: Default::default(),
            unread_open: None,
            unread_notice: None,
            mentions: Vec::new(),
            aliases: None,
            aliases_requested: None,
            alias_error: None,
            alias_input: String::new(),
            focus_search: false,
            quick_open: false,
            edit: None,
            notifications: matrix_domain::notifications::NotificationPolicy::new(matrix_domain::AccountId::new(0)),
            notify: notify_worker.as_ref().map(|w| w.handle()),
            _notify_worker: notify_worker,
            account_name: String::new(),
            poll_open: false,
            poll_votes: None,
            thread: None,
            threads: Default::default(),
            threads_open: false,
            threads_wait: None,
            thread_cursor: None,
            verification: None,
            ver_route,
            profile_caps: None,
            profile_busy: false,
            profile_saved: None,
            share_after: std::path::PathBuf::new(),
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            pending_save: None,
            saved_files: Default::default(),
            sharing: false,
            sheet_on_video: false,
            video: crate::video_ui::VideoUi::system(),
            #[cfg(target_os = "ios")]
            native: None,
            #[cfg(target_os = "ios")]
            native_state: Default::default(),
            video_seen: Vec::new(),
            thread_ask: Default::default(),
            video_wanted: None,
            video_failed: Default::default(),
            viewer_muted: None,
            viewer_volume: 100,
            viewer_volume_unsaved: false,
            viewer_muted_unsaved: false,
            autoplay: false,
            autoplay_changed: None,
            viewer_fill: false,
            viewer_fill_changed: None,
            autoplayed: None,
            autoplay_skips: 0,
            stepped_newer: None,
            precache: None,
            mic_pending: None,
            new_open: false,
            new_term: String::new(),
            new_sent: String::new(),
            users: matrix_engine::operations::SearchState::Idle,
            users_gate: false,
            public_rooms: matrix_engine::search::SearchState::Idle,
            rooms_sent: None,
            explore: None,
            quick_sel: 0,
            new_failed: false,
            new_error: "",
            feedback_pending: false,
            feedback_focus: None,
            joins: Default::default(),
            knock_rooms: Default::default(),
            new_busy: false,
            pending_space: None,
            pending_select: None,
            follow_join: None,
            opened: false,
            last_file,
            restoring: last_room.is_some(),
            last_room,
            shared_restore: Some(shared_saved.clone()).filter(|s| !s.is_empty()),
            shared_saved,
            shared_file,
            restore_ready_since: None,
            op_queue: Vec::new(),
            typing_sender: Default::default(),
            typers: Default::default(),
            presence: Default::default(),
            statuses: Default::default(),
            own_status: None,
            presence_supported: false,
            presence_asked: false,
            status_failed: false,
            presence_machine: matrix_engine::presence::Machine::new(false, std::time::Duration::ZERO),
            presence_t0: std::time::Instant::now(),
            presence_event: None,
            watching: false,
            space_placed: None,
            profile: None,
            profile_failed: false,
            rights: None,
            moderation_failed: false,
            moderating: false,
            search_open: false,
            date: Default::default(),
            search_term: String::new(),
            search_sent: String::new(),
            search: matrix_engine::operations::MessageSearchState::Idle,
            search_jump: None,
            pins: Default::default(),
            pins_may: false,
            pins_open: false,
            all_search: matrix_engine::operations::MessageSearchState::Idle,
            search_wait: Default::default(),
            all_sent: String::new(),
            link_jump: None,
            link_started: None,
            link_check: None,
            search_from: None,
            jump_after_open: None,
            flash: Default::default(),
            jump_term: None,
            hit_wait: None,
            who: None,
            who_in: None,
            media: LiveMedia::default(),
            viewer: None,
            avatar_full: None,
            chat_profile: None,
            profile_window: None,
            media_route,
            pictures: Default::default(),
            thumbs: matrix_desktop::thumb_cache::ThumbCache::new(matrix_desktop::thumb_cache::cap_bytes(crate::mobile::touch())),
            preview_column: f32::INFINITY,
            #[cfg(feature = "stt-whisper")]
            transcripts: matrix_desktop::transcript_cache::TranscriptCache::new(128, 2 * 1024 * 1024),
            #[cfg(feature = "stt-whisper")]
            speech: Default::default(),
            #[cfg(feature = "stt-whisper")]
            speech_run: Default::default(),
            #[cfg(feature = "stt-whisper")]
            speech_back: crate::speech_job::Back::new(dirs.clone()),
            #[cfg(feature = "stt-whisper")]
            translation: crate::speech_job::Translation::new(dirs.clone()),
            #[cfg(feature = "mt-local")]
            translate: Default::default(),
            #[cfg(feature = "mt-local")]
            draft_translated: None,
            avatars: Default::default(),
            avatar_failed: Default::default(),
            member_avatars: Vec::new(),
            avatar_slot,
            link_previews: true,
            developer: false,
            origin_labels: false,
            json_copy: None,
            json_request: 0,
            json_copy_generation: crate::touch_menu::copy_generation(),
            room_cache: None,
            previews: Default::default(),
            previews_asked: Default::default(),
            previews_chan: std::sync::mpsc::channel(),
            share_wait: Default::default(),
            share_done: Vec::new(),
            avatar_chan: std::sync::mpsc::channel(),
            op_route,
            op_pending: None,
            target: None,
            parked: String::new(),
            menu: None,
            lift: None,
            attachment: None,
            notice: None,
            notice_shown: None,
            notice_held: None,
            confirm_delete: false,
            report: None,
            upgrade: None,
            recommended_version: None,
            version_asked: false,
            confirm_end_poll: false,
            menu_fresh: false,
            draft_scope: None,
            messages: None,
            heights: Default::default(),
            scroll: crate::timeline::ScrollMemory::from_json(&std::fs::read_to_string(&scroll_file).unwrap_or_default()),
            scroll_file,
            first_visible: usize::MAX,
            near_top: false,
            sidebar: matrix_desktop::Sidebar::connected(matrix_domain::AccountId::new(0)),
            query: String::new(),
            leave_ask: None,
            left_open: false,
            room_error: None,
            room_retry: None,
            location_pending: false,
            last_place: None,
            live: crate::live_location::Shares::new(),
            stickers: crate::stickers::Panel::load(sticker_file),
            sticker_from: None,
            still: Default::default(),
            sticker_sheet: None,
            sticker_ask: None,
            space_choices: None,
            space_pick: None,
            forward: None,
            space_view: None,
            space_facts: None,
            space_exit: None,
            space_delete: None,
            space_deleting: false,
            space_report: None,
            admin: None,
            knocks: None,
            sync: None,
            sync_state: Default::default(),
            list_wait: Default::default(),
            homeserver: SignInForm::default().homeserver,
            user: String::new(),
            password: String::new(),
            phrase: String::new(),
        })
    }

    /// Reconnect the transport without replacing the visible room, drafts or scroll state.
    pub fn reconnect(&mut self, dirs: &AppDirs, root: std::path::PathBuf, trust: Option<Vec<u8>>) -> Result<(), String> {
        let mut new = Self::start(dirs, root, trust)?;
        if self.account.is_none() {
            *self = new;
            return Ok(());
        }
        std::mem::swap(&mut self.form, &mut new.form);
        std::mem::swap(&mut self.ui, &mut new.ui);
        std::mem::swap(&mut self._worker, &mut new._worker);
        std::mem::swap(&mut self.rooms, &mut new.rooms);
        std::mem::swap(&mut self.route, &mut new.route);
        std::mem::swap(&mut self.send, &mut new.send);
        std::mem::swap(&mut self.op_route, &mut new.op_route);
        std::mem::swap(&mut self.ver_route, &mut new.ver_route);
        std::mem::swap(&mut self.media_route, &mut new.media_route);
        self.media.rerouted();
        std::mem::swap(&mut self.avatar_slot, &mut new.avatar_slot);
        #[cfg(feature = "calls")]
        self.calls.adopt(new.calls);
        // The old worker never answers what it had in flight: ask again (and free the member places).
        self.avatars.retain(|_, a| !matches!(a, Avatar::Loading));
        self.pending = self.history.reconnect(self.sidebar.selected().map(|r| r.scope.clone()));
        self.forget_shared_lists();
        #[cfg(feature = "stt-whisper")]
        self.clear_transcripts();
        self.reconnecting = true;
        Ok(())
    }

    /// Whether an alert of `scope` is kept back: the chat is being read, or it is of a call the settings do not let ring.
    fn holds_alert(&self, scope: &matrix_domain::RoomScope, message: Option<&matrix_domain::notifications::MessagePreview>) -> bool {
        #[cfg(feature = "calls")]
        if message.is_some_and(|m| self.calls.model.silences(&m.content)) {
            return true;
        }
        #[cfg(not(feature = "calls"))]
        let _ = message;
        matrix_desktop::notifications::reading(self.reading.0, self.sidebar.selected().map(|r| &r.scope), scope)
            || self.windows.iter().any(|(s, w)| s == scope && w.reading.0)
    }

    /// The small picture of `mxc` from the avatar source (cache first); None without one.
    #[cfg(target_os = "ios")]
    pub fn picture_of(&self, mxc: &str) -> Option<std::sync::mpsc::Receiver<matrix_engine::avatar::AvatarPicture>> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.avatar_slot.try_lock().ok()?.as_ref()?.request(mxc.to_owned(), tx);
        Some(rx)
    }

    /// The OS notification of something in `scope`, if the account's settings let it through.
    fn raise_alert(&mut self, scope: &matrix_domain::RoomScope, message: Option<matrix_domain::notifications::MessagePreview>) {
        if let (Some(alert), Some(handle), Some(_)) = (self.notifications.alert(scope, message), &self.notify, self.account) {
            let name = if self.account_name.is_empty() { "Gnobbi".to_owned() } else { crate::list::clean_single_line(&self.account_name) };
            let user = self.verification.as_ref().and_then(|v| v.profile()).map(|(id, _)| id.clone()).unwrap_or_default();
            let room_row = self.sidebar.rooms().iter().find(|r| r.scope == *scope);
            let room = room_row.map(|r| r.name.clone());
            let peers: Vec<&str> = self.peers.iter().map(String::as_str).collect();
            let alert = alert.from_account(self.alert_account(), name.clone()).titled(&name, &user, room.as_deref(), &peers);
            // The picture is fetched by the existing avatar source (cache first); the notification worker waits for it briefly.
            let picture = alert.avatar_mxc(room_row.and_then(|r| r.info.avatar.as_deref())).and_then(|mxc| {
                let (tx, rx) = std::sync::mpsc::channel();
                self.avatar_slot.try_lock().ok()?.as_ref()?.request(mxc.to_owned(), tx);
                Some(rx)
            });
            handle.submit_with_avatar(alert, picture);
        }
    }

    /// What the call rows of the open chat may offer: the same chats as the header's «Call».
    #[cfg(feature = "calls")]
    pub fn call_offer(&self, room: Option<&matrix_desktop::SidebarRoom>) -> crate::timeline::CallOffer {
        let direct = room.is_some_and(|r| direct_call(&r.info));
        let free = direct && !self.calls.model.busy();
        crate::timeline::CallOffer { answer: free, back: free && self.calls.model.capable, ringing: self.calls.model.ring.as_ref().map(|r| r.event.clone()) }
    }

    /// «Answer» (`answer`) or «Call back» of the call row `id` of `room`.
    #[cfg(feature = "calls")]
    pub fn press_call_row(&mut self, room: &str, id: &EventId, answer: bool) {
        if answer {
            // Past its 30 s the ring is gone but the call is not: join it as the pushed answer does, without ringing back.
            self.calls.ring_pushed(room.to_owned(), id.as_str().to_owned(), String::new());
            self.call(None);
        } else {
            self.call(Some(room));
        }
    }

    /// The tapped notification was a call: once its row says it is still on, ring here (answer or decline).
    #[cfg(feature = "calls")]
    fn ring_tapped_call(&mut self) {
        let Some((id, since)) = &self.tap_call else { return };
        let live = self.messages.as_ref().and_then(|m| m.row(id)).is_some_and(|e| matches!(e.status_row.as_ref().map(|r| &r.status), Some(matrix_engine::status_line::Status::Call { mine: false, live: true, .. })));
        if live && let Some(room) = self.messages.as_ref().map(|m| m.scope().room_id.as_str().to_owned()) {
            self.calls.ring_pushed(room, id.as_str().to_owned(), String::new());
            self.tap_call = None;
        } else if since.elapsed() > TAP_CALL_WAIT {
            self.tap_call = None;
        }
    }

    /// Calls: news from the service, and the sound and notification that follow the ring.
    /// Start the call of `room` (`None`: answer the one ringing). On a phone the microphone is asked for first.
    #[cfg(feature = "calls")]
    pub fn call(&mut self, room: Option<&str>) {
        #[cfg(target_os = "android")]
        if !crate::pick::mic_allowed() {
            return self.call_pending = Some(room.map(str::to_owned)); // the prompt is up; poll() answers
        }
        #[cfg(target_os = "ios")]
        match matrix_desktop::voice_recorder::mic_permission(|| {}) {
            Ok(()) => {}
            Err(matrix_desktop::voice_recorder::PERMISSION_PENDING) => {
                return self.call_pending = Some(room.map(str::to_owned)); // the prompt is up; poll() answers
            }
            Err(_) => return self.calls.refuse(room, matrix_domain::call::CallError::MicrophoneDenied),
        }
        match room {
            Some(room) => self.calls.start(room),
            None => self.calls.answer(),
        }
    }

    /// «Retry» of the bar: through `call`, which asks for the microphone.
    #[cfg(feature = "calls")]
    pub fn retry_call(&mut self) {
        let Some(room) = self.calls.model.call.as_ref().map(|c| c.room.clone()) else { return };
        self.calls.press(matrix_desktop::call_state::Press::Dismiss);
        self.call(Some(&room));
    }

    /// Who is in the call of the open group, and of the group we are in a call with.
    #[cfg(feature = "calls")]
    fn watch_calls(&mut self) {
        let open = self.sidebar.selected().map(|r| r.scope.room_id.as_str());
        let call = self.calls.model.call.as_ref().map(|c| c.room.as_str());
        let mut rooms: Vec<String> = open
            .into_iter()
            .chain(call)
            .filter(|id| self.sidebar.rooms().iter().any(|r| r.scope.room_id.as_str() == *id && group_call(&r.info)))
            .map(str::to_owned)
            .collect();
        rooms.dedup();
        self.calls.watch(rooms);
    }

    #[cfg(feature = "calls")]
    fn drive_calls(&mut self, ctx: &egui::Context, notifications: bool, preview: bool) -> bool {
        let mut changed = self.calls.poll();
        self.watch_calls();
        #[cfg(target_os = "android")]
        if let Some(account) = self.account
            && let Some((scope, event, caller)) = matrix_desktop::call::take_pushed_answer(self.catalog_id, account)
        {
            self.calls.ring_pushed(scope.room_id.as_str().to_owned(), event, caller);
            self.open_target(matrix_desktop::notifications::OpenTarget { catalog: self.catalog_id, scope, event: None, thread: None });
            self.call(None);
            changed = true;
        }
        self.ring_tapped_call();
        let now = std::time::Instant::now();
        let ring = self.calls.model.ring.as_ref();
        if ring.map(|r| &r.event) != self.ringing.as_ref().map(|r| &r.event) {
            if let Some(old) = self.ringing.take() {
                #[cfg(target_os = "android")]
                matrix_desktop::call::ring_over(&old.event);
                matrix_desktop::notifications::clear_rooms(self.catalog_id, vec![old.scope]);
            }
            if let (Some(ring), Some(account_id)) = (self.calls.model.ring.clone(), self.account) {
                let scope = matrix_domain::RoomScope { account_id, room_id: matrix_domain::RoomId::new(&ring.room) };
                #[cfg(not(any(target_os = "ios", target_os = "android")))]
                let sound = {
                    use matrix_desktop::audio_player::{AudioOutput, Player};
                    let bell = matrix_desktop::call::ringtone(ring.left(now));
                    AudioOutput::start(Player::new(bell, matrix_desktop::call::PCM_RATE))
                        .inspect_err(|error| tracing::warn!(error, "call ring not played"))
                        .ok()
                };
                tracing::info!("call ringing in");
                let name = self.sidebar.rooms().iter().find(|r| r.scope == scope).map(|r| r.name.clone());
                self.notifications.set_enabled(notifications);
                self.notifications.set_message_preview(preview);
                self.raise_alert(&scope, Some(matrix_domain::notifications::MessagePreview {
                    content: matrix_domain::notifications::PreviewContent::Call, // the filter let it ring
                    // A group is named after its room, the caller is who rings.
                    sender: Some(ring.caller).filter(|c| ring.group && !c.is_empty()).or(name),
                    direct: !ring.group,
                    sender_avatar: None,
                    event_id: None,
                }));
                self.ringing = Some(Ringing {
                    event: ring.event,
                    scope,
                    #[cfg(not(any(target_os = "ios", target_os = "android")))]
                    _sound: sound,
                });
            }
        }
        if let Some(at) = self.calls.model.deadline() {
            ctx.request_repaint_after(at.saturating_duration_since(now));
        }
        changed
    }

    /// Drains what the backend sent since the last frame. True when something changed.
    pub fn poll(&mut self, ctx: &egui::Context, notifications: bool, preview: bool) -> bool {
        let mut changed = false;
        #[cfg(feature = "calls")]
        {
            changed |= self.drive_calls(ctx, notifications, preview);
        }
        #[cfg(all(feature = "calls", any(target_os = "android", target_os = "ios")))]
        if self.call_pending.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
            if matrix_desktop::voice_recorder::permission_granted() {
                if let Some(room) = self.call_pending.take() {
                    self.call(room.as_deref());
                    changed = true;
                }
            } else if matrix_desktop::voice_recorder::permission_denied().is_some() {
                if let Some(room) = self.call_pending.take() {
                    self.calls.refuse(room.as_deref(), matrix_domain::call::CallError::MicrophoneDenied);
                }
                changed = true;
            }
        }
        if self.json_copy_generation != crate::touch_menu::copy_generation() {
            self.cancel_json_copy();
        }
        if let Some(json) = self.json_copy.take() {
            crate::touch_menu::copy_message(ctx, json);
        }
        while let Ok(event) = self.ui.setup.try_recv() {
            self.form.apply_setup(event);
            changed = true;
        }
        while let Ok(event) = self.ui.events.try_recv() {
            changed = true;
            self.form.apply(event);
            match event {
                SignInEvent::Prompt(p) if p.mode == SignInMode::UnlockVault && p.error.is_none() => self.send_submit(),
                SignInEvent::Authenticated(account) => {
                    let reconnecting = self.reconnecting && self.account == Some(account);
                    self.account = Some(account);
                    if reconnecting {
                        if let Some(v) = &mut self.verification { v.refresh(); }
                    } else {
                        let mut v = matrix_desktop::DeviceVerification::new(account);
                        v.refresh();
                        self.verification = Some(v);
                        self.notifications = matrix_domain::notifications::NotificationPolicy::new(account);
                        self.sidebar = matrix_desktop::Sidebar::connected(account);
                    }
                }
                SignInEvent::Recovery(RecoveryState::Offered) if self.reconnecting => self.defer_recovery(),
                _ => {}
            }
        }
        while let Ok(event) = self.rooms.try_recv() {
            changed = true;
            match event {
                RoomListEvent::Status(s) => {
                    if s == RoomSyncStatus::Ready { self.reconnecting = false; }
                    if s == RoomSyncStatus::AuthenticationFailed
                        && let Some(h) = &self.notify
                    {
                        h.cancel_pending();
                    }
                    self.sync_state.status(s);
                    self.sync = Some(s);
                }
                RoomListEvent::Diff(diff) => {
                    self.sync_state.synced();
                    self.apply_room_diff(diff);
                }
                // A new event in a room (an upload that finished, a reply from someone else): read the open room again.
                RoomListEvent::TimelineActivity(scope) => {
                    // Only the open room's activity concerns the open thread.
                    if let Some(th) = &mut self.thread {
                        th.activity(&scope, self.draft_scope.as_ref());
                    }
                    self.room_activity(&scope);
                    // The reader is at the live end of a day's chat and something new came.
                    if self.draft_scope.as_ref() == Some(&scope) && self.heights.at_bottom && self.date_view_at_end() && self.date.opening.is_none() {
                        self.leave_date_view();
                    }
                    if self.draft_scope.as_ref() == Some(&scope) {
                        self.thread_ask.activity();
                    }
                    if self.roles_stale.as_ref() == Some(&scope) {
                        self.roles_stale = None;
                        self.members_requested = None;
                        if let Some(p) = self.window_info(&scope) { p.members_requested = None; }
                        if let Some((user_id, _)) = &self.profile && self.profile_scope().as_ref() == Some(&scope) {
                            self.op_queue.push(OperationCommand::MemberRights { scope: scope.clone(), user_id: user_id.clone() });
                        }
                    }
                    history_activity(&mut self.history, &mut self.windows, &scope)
                }
                RoomListEvent::Order(order) => self.sidebar.set_order(order),
                RoomListEvent::Typing(scope, names) => self.typers.set(scope, names),
                RoomListEvent::IgnoreListChanged => self.ignore_list_changed(),
                RoomListEvent::Alert(scope, message) => {
                    self.notifications.set_enabled(notifications);
                    self.notifications.set_message_preview(preview);
                    if !self.holds_alert(&scope, message.as_ref()) {
                        self.raise_alert(&scope, message);
                    }
                }
                // Alerts and timeline activity belong to later slices.
                _ => {}
            }
        }
        if let (Some(v), Some((tx, rx))) = (&mut self.verification, &mut self.ver_route) {
            while let Ok(event) = rx.try_recv() {
                use matrix_engine::verification::VerificationEvent as E;
                match &event {
                    E::ProfileCapabilities { name, avatar, .. } => self.profile_caps = Some((*name, *avatar)),
                    E::ProfileSaved { result, message, .. } => {
                        self.profile_busy = false;
                        self.profile_saved = Some(result.as_ref().map(|_| ()).map_err(|_| message.map_or(i18n::t("Failed"), i18n::t)));
                    }
                    // A restored session never typed a login: our own id comes with the profile.
                    E::Profile { user_id, .. } => self.user.clone_from(user_id),
                    _ => {}
                }
                v.apply(event);
                changed = true;
            }
            v.flush(tx);
        }
        if let Some((hit, since)) = self.hit_wait.take()
            && !self.open_message_hit(&hit)
            && since.elapsed() < HIT_WAIT
        {
            self.hit_wait = Some((hit, since));
        }
        changed |= self.drive_history();
        // The wait for a tapped notification ends on time also when nothing else wakes the window.
        if self.pending_open.is_some() || self.tap_jump.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
        changed |= self.drive_windows(ctx);
        // The privacy option is the read-receipts one (`reading.2`).
        let now = std::time::Instant::now();
        for (scope, typing) in self.typing_sender.observe(now, self.draft_scope.as_ref(), &self.draft, self.reading.2) {
            self.op_queue.push(OperationCommand::Typing { scope, typing });
            changed = true;
        }
        if let Some(left) = self.typing_sender.wake(now) {
            ctx.request_repaint_after(left);
        }
        changed |= self.drive_presence(ctx, now);
        // The debounced receipt wakes the app once when it falls due (no frame is otherwise asked for).
        if self.read_dirty && let Some(left) = self.read_after.and_then(|at| at.checked_duration_since(std::time::Instant::now())) {
            ctx.request_repaint_after(left);
        }
        // Same for the thread panel's receipt: its 1 s debounce has no timer of its own.
        if let Some(left) = self.thread.as_ref().and_then(|th| th.read_at).and_then(|at| (at + THREAD_READ_GAP).checked_duration_since(std::time::Instant::now())) {
            ctx.request_repaint_after(left);
        }
        if let Some(target) = self.mic_pending.clone() && matrix_desktop::voice_recorder::permission_granted() {
            self.mic_pending = None;
            self.start_recording(target, ctx);
            changed = true;
        }
        if self.mic_pending.is_some() && let Some(error) = matrix_desktop::voice_recorder::permission_denied() {
            self.mic_pending = None;
            self.notice = Some(error.to_owned());
            changed = true;
        }
        changed |= self.drive_media(ctx);
        if let Some(wait) = self.viewer_retry_wait() { ctx.request_repaint_after(wait); }
        changed |= self.drive_stickers(ctx);
        changed |= self.drive_date(ctx);
        changed |= self.drive_avatars(ctx);
        self.refresh_poll_votes();
        if self.thread_ask.again.is_some() || self.windows.iter_mut().any(|(_, w)| w.threads.again.is_some()) {
            ctx.request_repaint_after(matrix_desktop::SETTLE);
        }
        // Commands the engine did not take yet (a full route takes one per pass) and that never answer, so nothing else wakes the app; ends when the queues are empty.
        if self.op_route.is_some() && (self.op_pending.is_some() || !self.op_queue.is_empty()) || self.route.is_some() && self.pending.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        changed
    }

    /// While the Sticker tab is shown: asks for the packs of the open room (again after 30 s) and queues their pictures as avatars.
    fn drive_stickers(&mut self, ctx: &egui::Context) -> bool {
        if let Some(sheet) = self.stickers.link.as_mut().filter(|l| !l.asked) {
            sheet.asked = true;
            self.op_queue.push(OperationCommand::PackPreview { room: sheet.url_str().to_owned() });
        }
        let Some(scope) = self.draft_scope.clone() else { return false };
        if self.stickers.scope.as_ref() != Some(&scope) {
            // The account's packs are the same in every room: keep them on screen until the new room's answer.
            (self.stickers.scope, self.stickers.fetched) = (Some(scope.clone()), None);
        }
        let opening = self.stickers.tab_opening();
        let open = self.stickers.wants_packs();
        if cfg!(debug_assertions) && matrix_desktop::hooks::var_os("GNOBBI_DEBUG_STICKER_FIXTURE").is_some() {
            self.stickers.edits.clear(); // painted packs, nothing to ask or change on a server
            self.stickers.busy = false;
            let demo = |name: &str, n: usize| matrix_engine::stickers::StickerPack { id: format!("!fixture:x/{name}"), name: name.to_owned(), avatar: None, own: false, enabled: false, shared: None, link: None, stickers: vec![matrix_engine::stickers::Sticker { shortcode: "a".into(), body: "a".into(), url: "mxc://fixture/a".into(), mimetype: None, width: None, height: None, size: None }; n] };
            self.stickers.room_packs.entry(scope).or_insert_with(|| crate::stickers::RoomPacks::Ready(vec![demo("GIF", 9), demo("Gatti", 1)]));
            return false;
        }
        let now = std::time::Instant::now();
        if self.stickers.ask_room_packs(&scope, now, opening) {
            self.op_queue.push(OperationCommand::RoomPacks { scope: scope.clone() });
        }
        if let Some(wait) = self.stickers.room_packs_retry_in(&scope, now) { ctx.request_repaint_after(wait); }
        for edit in self.stickers.edits.drain(..) {
            self.op_queue.push(OperationCommand::StickerEdit { edit });
        }
        if let Some(link) = self.stickers.send_link.take() {
            self.forward = Some(crate::forward_picker::Open::link(link));
        }
        if open && self.stickers.fetched.is_none_or(|at| at.elapsed() > std::time::Duration::from_secs(30)) {
            self.stickers.fetched = Some(std::time::Instant::now());
            self.op_queue.push(OperationCommand::StickerPacks { scope });
        }
        false
    }

    /// The decoder's verdict on a picture of the chat, as `media_route` records it: no moving frames means a still one (a one-frame GIF), whatever its mimetype says.
    pub fn note_frames(still: &mut std::collections::HashSet<EventId>, id: &EventId, moving: bool) {
        if moving { still.remove(id); } else { still.insert(id.clone()); }
    }

    /// Whether a picture or sticker moves: what the decoder said when it has (the bytes are already in the cache), else its mimetype; unknown is «sticker».
    pub fn moving(&self, media: &matrix_engine::history::Media, id: &EventId) -> bool {
        media.animated && !self.still.contains(id)
    }

    /// A tap on a sticker: the sheet with its actions, not the viewer.
    pub fn open_sticker_sheet(&mut self, id: EventId, sticker: matrix_engine::stickers::Sticker, animated: bool) {
        let moving = animated && !self.still.contains(&id);
        self.stickers.open = true; // asks for the packs once, to know whether it is already in one
        self.sticker_sheet = Some((id, sticker, moving));
    }

    /// «Add to my stickers» on a picture or sticker message: its original, then the editor.
    /// An `animated` one (GIF, WebP) is saved as it is, with its own mxc, never through the editor's PNG.
    /// An `encrypted` one first asks: the sticker goes up as an unencrypted file, and nothing is read or sent before the answer.
    pub fn sticker_from_message(&mut self, id: EventId, animated: bool, encrypted: bool) {
        if encrypted {
            self.sticker_ask = Some((id, animated));
        } else {
            self.sticker_save(id, animated);
        }
    }

    pub fn sticker_save(&mut self, id: EventId, animated: bool) {
        let Some(scope) = self.draft_scope.clone() else { return };
        if animated {
            self.stickers.edit(matrix_engine::stickers::PackEdit::AddMessage { pack: None, default_name: i18n::t("Stickers").to_owned(), room: scope.room_id.as_str().to_owned(), event: id.as_str().to_owned(), gif: true });
            return;
        }
        self.media.cancel_original();
        self.media.request_original(scope, id.clone());
        self.sticker_from = Some(id);
    }

    /// «Copy» on a picture: its original (from the engine's caches), then the clipboard.
    pub fn copy_picture(&mut self, id: EventId) {
        let Some(scope) = self.draft_scope.clone() else { return };
        crate::touch_menu::note_copy();
        self.sticker_from = None;
        self.media.request_copy(scope, id, crate::touch_menu::copy_generation());
    }

    /// Pins or unpins a message of the open room; the bar and the list change when the SDK cache does.
    pub fn set_pin(&mut self, event: EventId, on: bool) {
        if let Some(scope) = self.draft_scope.clone() {
            self.room_error = None;
            self.op_queue.push(OperationCommand::SetPinned { scope, event, on });
        }
    }

    /// Goes to a message of the open room (as a reply's quote does): scrolled to when loaded, else opened on its own.
    pub fn jump_to(&mut self, event: &str) {
        self.search_jump = Some((EventId::new(event), false));
        self.jump_term = None;
    }

    pub fn send_sticker(&mut self, sticker: matrix_engine::stickers::Sticker) {
        if let Some(scope) = self.draft_scope.clone() { self.send_sticker_to(scope, sticker); }
    }

    /// A sticker picked in a secondary window: it goes to that window's room.
    pub fn send_sticker_to(&mut self, scope: matrix_domain::RoomScope, sticker: matrix_engine::stickers::Sticker) {
        if self.draft_scope.as_ref() == Some(&scope) { self.leave_date_view(); self.heights.go_bottom = true; }
        self.queue_sticker(scope, sticker, None);
    }

    /// The texts' road: the send queue shows the echo at once and keeps the message for «Retry».
    fn queue_sticker(&mut self, scope: matrix_domain::RoomScope, sticker: matrix_engine::stickers::Sticker, thread: Option<EventId>) {
        let Some((tx, _)) = &mut self.send else { return };
        tx.hold(true);
        let transaction_id = matrix_engine::sending::fresh_transaction_id();
        self.stickers.queued(transaction_id.clone(), &sticker.url);
        self.history.activity(&scope);
        self.sent_to = Some(scope.clone());
        self.outgoing.push_back(matrix_engine::sending::SendRequest {
            scope,
            transaction_id,
            body: String::new(),
            attachment: None,
            poll: None,
            mentions: Vec::new(),
            sticker: Some(matrix_engine::sending::StickerSend { sticker, thread }),
        });
        self.flush_outgoing();
    }

    /// «Retry» under a message the queue gave up on: the same queued message, never a second one.
    pub fn retry_send(&mut self, id: &matrix_domain::TransactionId) {
        if let Some(control) = self.send_control.lock().unwrap().as_ref() {
            control.retry(id);
        }
    }

    /// A sticker picked in the thread drawer: an answer in that thread.
    pub fn send_sticker_thread(&mut self, sticker: matrix_engine::stickers::Sticker) {
        if let (Some(scope), Some(th)) = (self.draft_scope.clone(), &mut self.thread) {
            th.heights.go_bottom = true;
            let root = th.root.clone();
            self.queue_sticker(scope, sticker, Some(root));
        }
    }

    /// The preview's «Send»: the position goes to the open room.
    pub fn send_location(&mut self, fix: matrix_domain::Fix, moved: bool) {
        if let Some(scope) = self.draft_scope.clone() {
            self.leave_date_view();
            self.location_pending = true;
            self.sent_to = Some(scope.clone());
            self.room_error = None;
            self.op_queue.push(OperationCommand::SendLocation { scope, fix, moved });
        }
    }

    #[cfg(test)]
    pub fn take_queued(&mut self) -> Vec<OperationCommand> {
        std::mem::take(&mut self.op_queue)
    }

    #[cfg(test)]
    pub fn answer(&mut self, result: OperationResult) {
        self.handle_result(result);
    }

    /// The sent point and zoom: the map reopens there, also after a restart.
    pub fn remember_place(&mut self, fix: matrix_domain::Fix, zoom: f64) {
        self.last_place = Some((fix, zoom));
        self.op_queue.push(OperationCommand::RememberPlace { fix, zoom });
    }

    /// The dialog's «Share live»: the share starts in the open room with the point just read as its first position.
    pub fn start_live(&mut self, span: crate::live_location::Span, fix: matrix_domain::Fix) {
        if let Some(scope) = self.draft_scope.clone() {
            let now = crate::live_location::now_ms();
            self.live.position.set(fix);
            self.live.mine = Some((scope.clone(), now + span.secs() * 1000));
            self.room_error = None;
            self.op_queue.push(OperationCommand::LiveStart { scope, duration: span.duration(), position: self.live.position.clone() });
        }
    }

    /// «Stop» of the bar or the bubble.
    pub fn stop_live(&mut self) {
        if let (Some(scope), false) = (self.live.mine.as_ref().map(|(s, _)| s.clone()).or_else(|| self.draft_scope.clone()), self.live.stopping) {
            self.live.stopping = true;
            self.op_queue.push(OperationCommand::LiveStop { scope });
        }
    }

    /// Every frame: tells the engine when the app leaves or returns, hands it the newest reading and asks for the next one.
    pub fn live_frame(&mut self, ctx: &egui::Context, focused: bool) {
        if self.live.active != focused {
            self.live.active = focused;
            self.op_queue.push(OperationCommand::LiveApp { active: focused });
        }
        if let Some(fix) = crate::location::take_live() {
            self.live.position.set(fix);
        }
        if self.live.read_due(crate::live_location::now_ms()) {
            crate::location::poll(ctx);
        }
        if self.live.mine.is_some() {
            ctx.request_repaint_after(crate::live_location::READ_EVERY);
        } else if self.live.bar(crate::live_location::now_ms()).is_some() {
            ctx.request_repaint_after(std::time::Duration::from_secs(30)); // the end of a share on screen
        }
    }

    /// Not asked yet, or a transient failure older than 30 s.
    fn avatar_wanted(&self, mxc: &str) -> bool {
        match self.avatars.get(mxc) {
            None => true,
            Some(Avatar::Missing) => self.avatar_failed.get(mxc).is_some_and(|at| at.elapsed() >= std::time::Duration::from_secs(30)),
            Some(_) => false,
        }
    }

    /// The user search runs (and its rows are drawn) in «Nuova chat», the quick search and the «Invita» dialog.
    fn user_search_open(&self) -> bool { crate::rows::user_search_open(self.new_open, self.quick_open, self.admin.as_ref().is_some_and(|a| a.inviting) || self.windows.iter().any(|(_, w)| w.info.admin.as_ref().is_some_and(|a| a.inviting))) }

    /// Asks for the senders' photos of the open room and turns the answers into textures.
    /// A transient failure is asked again after 30 s (like the GPUI timeline); initials stay meanwhile.
    fn drive_avatars(&mut self, ctx: &egui::Context) -> bool {
        let mut changed = false;
        changed |= crate::avatar::drain(&self.avatar_chan.1, ctx, &mut self.avatars, &mut self.avatar_failed);
        let slot_arc = self.avatar_slot.clone(); // not a borrow of `self`: `drive_previews` takes it whole
        let Ok(slot) = slot_arc.try_lock() else { return changed };
        let Some(source) = slot.as_ref() else { return changed };
        // Room, DM and space pictures of the list and the rail: a few per tick, so a long list does not burst the media worker.
        let mut budget = 6;
        let mut wanted: Vec<String> = ctx.data_mut(|d| d.remove_temp::<Vec<String>>(egui::Id::new(crate::avatar::MENTION_AVATARS))).unwrap_or_default();
        let on_screen = ctx.data_mut(|d| d.remove_temp::<Vec<String>>(egui::Id::new(crate::avatar::MEMBER_AVATARS))).unwrap_or_default();
        wanted.extend(on_screen.iter().cloned());
        let mut members_loading = self.member_avatars.iter().filter(|m| matches!(self.avatars.get(*m), Some(Avatar::Loading))).count();
        wanted.extend(self.sidebar.rooms().iter().filter_map(|r| r.info.avatar.clone()));
        wanted.extend(self.sidebar.navigation_entries().into_iter().filter_map(|e| e.avatar));
        if let Some(crate::space::SpaceView { children: Some(Ok(c)), .. }) = &self.space_view { wanted.extend(c.children.iter().filter_map(|c| c.avatar_url.clone())); }
        wanted.extend(self.sidebar.selected().into_iter().flat_map(|r| &r.info.public_read_receipts).flat_map(|r| &r.users).filter_map(|u| u.avatar.clone()));
        wanted.extend(self.verification.as_ref().and_then(|v| v.profile_avatar()).map(str::to_owned));
        wanted.extend(self.sidebar.selected_invite().and_then(|r| r.info.inviter.as_ref()).and_then(|i| i.avatar.clone()));
        wanted.extend(crate::rows::result_avatars(self.user_search_open(), &self.users));
        wanted.extend(crate::stickers::urls(&self.stickers).map(str::to_owned));
        wanted.extend(self.poll_votes.iter().filter_map(|s| s.votes.as_ref()).flat_map(|v| &v.options).flat_map(|o| &o.voters).filter_map(|v| v.avatar_url.as_ref()).map(|m| m.to_string()));
        if let (Some(_), matrix_engine::search::SearchState::Results { hits, .. }) = (&self.explore, &self.public_rooms) { wanted.extend(hits.iter().filter_map(|h| h.avatar_url.clone())); }
        for mxc in wanted {
            let member = on_screen.contains(&mxc);
            if budget > 0 && self.avatar_wanted(&mxc) && !(member && members_loading >= crate::avatar::MEMBER_IN_FLIGHT) {
                budget -= 1;
                members_loading += usize::from(member);
                self.avatars.insert(mxc.clone(), Avatar::Loading);
                source.request(mxc, self.avatar_chan.0.clone());
            }
        }
        for m in &on_screen {
            if self.avatars.contains_key(m) && !self.member_avatars.contains(m) { self.member_avatars.push(m.clone()); }
        }
        crate::avatar::trim_members(&mut self.avatars, &mut self.member_avatars, &on_screen);
        if let Some((_, p)) = &self.profile && let Some(mxc) = &p.avatar && self.avatar_wanted(&matrix_engine::avatar::large_key(mxc)) {
            self.avatars.insert(matrix_engine::avatar::large_key(mxc), Avatar::Loading);
            source.request_large(mxc.clone(), self.avatar_chan.0.clone());
        }
        if let Some(mxc) = crate::animation::take_wanted() { source.request_animated(mxc, self.avatar_chan.0.clone()); }
        changed |= self.drive_previews(source.as_ref());
        let thread = self.thread.iter().filter_map(|th| th.history.as_ref());
        let windows = self.windows.iter().filter_map(|(_, w)| w.messages.as_ref());
        for mxc in self.messages.iter().chain(thread).chain(windows).flat_map(|h| h.sender_avatar_mxcs()) {
            if self.avatar_wanted(mxc) {
                self.avatars.insert(mxc.to_owned(), Avatar::Loading);
                source.request(mxc.to_owned(), self.avatar_chan.0.clone());
            }
        }
        changed
    }

    /// Whether the open room gets link previews: the setting and the engine's rule (encrypted rooms are off by default).
    fn previews_allowed(&self) -> bool {
        let opts = matrix_engine::link_preview::LinkPreviewOptions { enabled: self.link_previews, ..Default::default() };
        self.sidebar.selected().is_some_and(|r| matrix_engine::link_preview::should_preview(opts, r.info.encrypted, None))
    }

    /// What the cards of the open room may show: nothing when previews are off here.
    pub fn previews_view(&self) -> std::sync::Arc<std::collections::HashMap<String, matrix_engine::link_preview::LinkPreview>> {
        if self.previews_allowed() { self.previews.clone() } else { Default::default() }
    }

    /// Asks the server for the first link of the messages on screen (once per URL) and for the picture of what comes back.
    fn drive_previews(&mut self, source: &dyn matrix_engine::avatar::AvatarSource) -> bool {
        let mut changed = false;
        while let Ok((url, got)) = self.previews_chan.1.try_recv() {
            if let Some(p) = got {
                std::sync::Arc::make_mut(&mut self.previews).insert(url, p);
                changed = true;
            }
        }
        if self.previews_allowed() && let Some(messages) = &self.messages {
            let thread = self.thread.iter().filter_map(|th| th.history.as_ref()).flat_map(|h| h.events());
            let shown: std::collections::HashSet<&EventId> = self.heights.on_screen.iter().chain(self.thread.iter().flat_map(|th| th.heights.on_screen.iter())).collect();
            for e in messages.events().iter().chain(thread) {
                if let (TimelineId::Server(id), Some(url)) = (&e.id.id, matrix_engine::link_preview::first_url(&e.text))
                    && shown.contains(id)
                    && matrix_desktop::SafeWebUrl::parse(url).is_some() // the same check as for a click: nothing unsafe leaves for the server
                    && self.previews_asked.insert(url.to_owned())
                {
                    source.request_link_preview(url.to_owned(), self.previews_chan.0.clone());
                }
            }
            let images: Vec<String> = self.previews.values().filter_map(|p| p.image.clone()).collect();
            for mxc in images {
                if self.avatar_wanted(&mxc) {
                    self.avatars.insert(mxc.clone(), Avatar::Loading);
                    source.request(mxc, self.avatar_chan.0.clone());
                }
            }
        }
        changed
    }

    /// One thumbnail at a time, newest first; a picture that failed stays a text row.
    /// Logout, account change, replaced session: cache, rows, queue and the job in flight all go.
    #[cfg(feature = "stt-whisper")]
    pub fn clear_transcripts(&mut self) {
        self.transcripts.clear();
        self.speech_run.reset(&mut self.speech);
        #[cfg(feature = "mt-local")]
        { self.translate.reset(); self.draft_translated = None; }
    }

    /// The translated draft takes the place of what was written, unless it changed meanwhile.
    #[cfg(feature = "mt-local")]
    fn apply_translated_draft(&mut self) {
        let Some((scope, done)) = self.translate.draft_done.take() else { return };
        if self.draft_scope.as_ref() != Some(&scope) || self.draft != *done.source { return; }
        self.draft = done.text.to_string();
        self.draft_translated = Some((scope, done.source, done.text));
    }

    /// The draft is the translation just made: «Show original» can undo it.
    #[cfg(feature = "mt-local")]
    pub fn draft_is_translated(&self) -> bool {
        self.draft_translated.as_ref().is_some_and(|(scope, _, text)| self.draft_scope.as_ref() == Some(scope) && self.draft == **text)
    }

    #[cfg(feature = "mt-local")]
    pub fn restore_draft(&mut self) {
        if self.draft_is_translated() && let Some((_, source, _)) = self.draft_translated.take() { self.draft = source.to_string(); }
    }

    /// «Translate» in the composer: of the original when the draft is already a translation.
    #[cfg(feature = "mt-local")]
    pub fn translate_draft(&mut self, to: &'static str, ctx: &egui::Context) {
        self.restore_draft();
        let Some(scope) = self.draft_scope.clone() else { return };
        self.speech_back.set_ctx(ctx);
        self.translate.write(scope, &self.draft, &self.mentions, i18n::current(), to);
    }

    /// A press on a voice note (bubble or menu), or on the «Transcription» settings.
    #[cfg(feature = "stt-whisper")]
    pub fn speech_act(&mut self, id: matrix_domain::ScopedTimelineId, press: crate::transcription::Press, ctx: &egui::Context) {
        self.speech_back.set_ctx(ctx);
        // An account off screen never runs `speech_settings`: a note asked there takes the saved choice.
        if matches!(press, crate::transcription::Press::Start) {
            let id = self.speech_back.saved();
            self.speech_run.use_model(&mut self.speech, &id);
            self.speech_back.select(&id);
        }
        self.speech_back.check_model();
        self.speech_run.press(&mut self.speech, &mut self.transcripts, matrix_engine::transcribe::availability(&self.speech_run.lang()), id, press);
        ctx.request_repaint();
    }

    /// The settings and the session share the language and the model row; `visible` is the settings page being open.
    #[cfg(feature = "stt-whisper")]
    pub fn speech_settings(&mut self, state: &mut crate::transcription::Settings, visible: bool, ctx: &egui::Context) {
        self.speech_back.set_ctx(ctx);
        self.speech_run.set_language(state.language);
        match self.speech_run.take_switch() {
            Some(Some(id)) => (state.selected, state.picked) = (Some(id), true),
            Some(None) => { self.speech_back.forget_choice(); state.selected = None; }
            None => {}
        }
        let id = state.selected.get_or_insert_with(|| self.speech_back.saved());
        if std::mem::take(&mut state.picked) { self.speech_back.choose(id); }
        self.speech_run.use_model(&mut self.speech, id);
        self.speech_back.select(id);
        if visible { self.speech_back.check_model(); }
        // The next action on any model takes the last refused file off the page.
        if state.action.is_some() || state.own_action.is_some() || state.translation_action.is_some() {
            self.speech_run.clear_import_error();
            self.translation.clear_error();
        }
        state.model = self.speech_run.model();
        state.importing = self.speech_run.importing();
        state.import_error = self.speech_run.import_error();
        if visible { state.custom = self.speech_back.custom(); }
        let pick = i18n::t("Load from file");
        if let Some(path) = crate::pick::done(pick) { self.speech_run.import(path); }
        self.translation.poll(ctx);
        state.translation = (cfg!(feature = "mt-local") && visible).then(|| self.translation.rows(ctx));
        if let Some(press) = state.own_action.take() {
            self.translation.own_press(press, ctx);
            ctx.request_repaint();
        }
        if visible { state.own = self.translation.own(); }
        (state.own_busy, state.own_error) = (self.translation.importing(), self.translation.error());
        if let Some((lang, press)) = state.translation_action.take() {
            self.translation.press(lang, press, ctx);
            ctx.request_repaint();
        }
        if let Some(press) = state.action.take() {
            if matches!(press, crate::transcription::Press::Import) {
                crate::pick::start_up_to(ctx, pick, matrix_desktop::speech_models::LIMIT);
            } else {
                self.speech_run.settings(&mut self.speech, press);
            }
            ctx.request_repaint();
        }
    }

    #[cfg(feature = "stt-whisper")]
    fn drive_speech(&mut self, ctx: &egui::Context) -> bool {
        use crate::speech_job::{Order, Update};
        self.speech_back.set_ctx(ctx);
        let mut changed = false;
        self.speech_run.check_translation_models(&mut self.speech);
        if let Some((id, press)) = self.speech.action.take() { self.speech_act(id, press, ctx); }
        if let Some((event, audio)) = self.media.take_speech() {
            self.speech_run.on_audio(&mut self.speech, &mut self.transcripts, &event, audio);
            changed = true;
        }
        for update in self.speech_back.poll() {
            let avail = matrix_engine::transcribe::availability(&self.speech_run.lang());
            changed |= !matches!(update, Update::Progress(_) | Update::Translation(crate::speech_job::TranslationUpdate::Progress { .. }));
            match update {
                Update::Checked(installed) => self.speech_run.set_checked(&mut self.speech, &mut self.transcripts, avail, installed),
                Update::Progress(percent) => self.speech_run.on_download_progress(&mut self.speech, percent),
                Update::Downloaded(outcome) => self.speech_run.on_download(&mut self.speech, &mut self.transcripts, avail, outcome),
                Update::Imported(outcome) => self.speech_run.on_imported(outcome),
                Update::Event(event) => self.speech_run.on_event(&mut self.speech, &mut self.transcripts, event),
                #[cfg(feature = "mt-local")]
                Update::Translation(update) if update.job() & crate::msg_translate::JOBS != 0 => self.translate.on_update(update),
                Update::Translation(update) => self.speech_run.on_translation(&mut self.speech, &mut self.transcripts, update),
            }
        }
        // An account off screen never runs `speech_settings`: it returns to the default here.
        if self.search_from.is_some() && self.speech_run.take_fallback() {
            self.speech_back.forget_choice();
            let id = self.speech_back.saved();
            self.speech_run.use_model(&mut self.speech, &id);
            self.speech_back.select(&id);
            changed = true;
        }
        #[cfg(feature = "mt-local")]
        {
            self.apply_translated_draft();
            for order in std::mem::take(&mut self.translate.orders) { self.speech_back.exec(order); }
        }
        for order in std::mem::take(&mut self.speech_run.orders) {
            match order {
                Order::Fetch(id) => if let matrix_domain::TimelineId::Server(event) = id.id { self.media.request_speech(id.scope, event); },
                Order::CancelFetch => self.media.cancel_speech(),
                other => self.speech_back.exec(other),
            }
            changed = true;
        }
        changed
    }

    fn drive_media(&mut self, ctx: &egui::Context) -> bool {
        self.drive_video(ctx);
        let mut changed = false;
        // Bigger previews than before: what is drawn was read for a smaller box and is read again, only when on screen.
        let column = crate::media_cards::column(ctx);
        if column > std::mem::replace(&mut self.preview_column, column) {
            self.thumbs.clear();
            for id in self.pictures.keys() { self.media.refresh_later(id); }
        }
        // The tiles on screen are the shown account's: parked ones (marked by `search_from`) neither take nor publish.
        let shown = self.search_from.is_none();
        for id in if shown { crate::media_cards::take_retries(ctx) } else { Vec::new() } {
            self.media.try_again(&EventId::new(&id));
            changed = true;
        }
        // An animation dropped from memory that is painted again: the bytes are in the SDK's media cache, decode them once more, with the scope of the room (main or a window) that shows it.
        let mut reload = None;
        if !self.media.loading() {
            let rows = |m: &matrix_desktop::DemoHistory| m.events().iter().filter_map(|e| match &e.id.id { TimelineId::Server(id) => Some(id.clone()), _ => None }).collect::<Vec<_>>();
            let thread: Vec<EventId> = self.thread.iter().filter_map(|th| th.history.as_ref()).flat_map(|h| h.events()).filter_map(|e| match &e.id.id { TimelineId::Server(id) => Some(id.clone()), _ => None }).collect();
            let rooms: Vec<_> = self.draft_scope.iter().map(|s| (s, self.messages.iter().flat_map(rows).chain(thread.iter().cloned()).collect::<Vec<_>>()))
                .chain(self.windows.iter().map(|(s, w)| (s, w.messages.iter().flat_map(rows).collect()))).collect();
            reload = std::iter::from_fn(crate::animation::take_reload).map(|k| EventId::new(&k))
                .find_map(|id| self.pictures.contains_key(&id).then(|| owner_of(&id, rooms.iter().map(|(s, ids)| (*s, ids.iter()))).cloned().map(|s| (s, id))).flatten());
            if let Some((_, id)) = &reload { self.media.forget(id); }
        }
        if let (Some(messages), Some(scope)) = (&self.messages, &self.draft_scope) {
            let (policy, net) = self.auto;
            let thread = self.thread.iter().filter_map(|th| th.history.as_ref()).flat_map(|h| h.events()).collect::<Vec<_>>();
            let on_screen: std::collections::HashSet<&EventId> = self.heights.on_screen.iter().chain(self.thread.iter().flat_map(|th| th.heights.on_screen.iter())).collect();
            let media = &self.media;
            let MediaPick { mut videos, mut wanted, files } = pick_media(messages.events().iter().chain(thread.iter().copied()).rev(), &on_screen, policy, net, |id| media.fetched(id));
            // A picture seen before comes back from memory: no request, no decoding.
            for e in messages.events().iter().chain(thread.iter().copied()) {
                if let (Some(key), TimelineId::Server(id)) = (e.media.as_ref().and_then(|m| m.thumb.as_deref()), &e.id.id)
                    && !self.pictures.contains_key(id)
                    && let Some(tex) = self.thumbs.get(key)
                {
                    self.pictures.insert(id.clone(), tex);
                    changed = true;
                }
            }
            wanted.retain(|id| !self.pictures.contains_key(id) || self.media.needs_refresh(id));
            for id in wanted.iter().filter(|id| on_screen.contains(id) && !self.pictures.contains_key(id)) { self.media.lost(id); }
            // The viewer's own picture first: its thumbnail is what shows if the original does not open.
            if let Some(v) = self.viewer.as_ref().filter(|v| v.window.is_none() && v.is_event() && !self.pictures.contains_key(&v.id)) { wanted.insert(0, v.id.clone()); }
            for (id, kind) in files {
                if kind == matrix_desktop::auto_download::Kind::Photo && (!self.pictures.contains_key(&id) || (self.media.loading() && self.media.event() == Some(&id))) { continue; }
                if self.media.request_fetch(scope.clone(), id, matrix_desktop::auto_download::cap(kind) as usize, false) { break; }
            }
            // The grid's pictures on screen come first (a window's view is picked with that window, below).
            if let Some(shared) = self.shared.as_ref().filter(|s| !s.in_window && s.tab.list() == SharedTab::Media) {
                let on_screen: Vec<_> = shared.visible.iter().filter(|id| !self.pictures.contains_key(*id)).cloned().collect();
                for id in &on_screen { self.media.lost(id); }
                videos.extend(shared.items.iter().filter(|i| i.kind == matrix_engine::operations::SharedKind::Video).map(|i| EventId::new(&i.event_id)));
                wanted.splice(0..0, on_screen);
            }
            // After the grid's splice, so it stays first.
            if let Some((_, id)) = reload.take_if(|(s, _)| *s == *scope) {
                wanted.insert(0, id);
            }
            self.media.mark_videos(videos);
            if !self.media.loading() {
                for id in &wanted { if self.media.needs_refresh(id) { self.media.forget(id); } }
            }
            if self.media.next_inline(scope.clone(), wanted) && let Some(id) = self.media.event().cloned() {
                let row = messages.events().iter().chain(thread.iter().copied()).find(|e| matches!(&e.id.id, TimelineId::Server(i) if *i == id));
                let size = self.shared.as_ref().filter(|s| !s.in_window && s.tab.list() == SharedTab::Media && s.visible.contains(&id))
                    .and_then(|s| s.items.iter().find(|item| item.event_id == id.as_str()).map(|item| item.size))
                    .or_else(|| row.map(media_size));
                self.media.authorize_inline_original(size.is_some_and(|size| policy.original_allowed(matrix_desktop::auto_download::Kind::Photo, net, size)));
                self.media.refreshed(&id);
            }
        }
        // The windows' rows: the same picks, thumbnails only, each asked with its own window's scope.
        let (policy, net) = self.auto;
        for (scope, w) in self.windows.iter() {
            let Some(messages) = &w.messages else { continue };
            let on_screen = w.heights.on_screen.iter().collect();
            let media = &self.media;
            let MediaPick { mut videos, mut wanted, files } = pick_media(messages.events().iter().rev(), &on_screen, policy, net, |id| media.fetched(id));
            for (id, kind) in files {
                if kind == matrix_desktop::auto_download::Kind::Photo && self.pictures.contains_key(&id) && !(self.media.loading() && self.media.event() == Some(&id)) && self.media.request_fetch(scope.clone(), id, matrix_desktop::auto_download::cap(kind) as usize, false) { break; }
            }
            for e in messages.events() {
                if let (Some(key), TimelineId::Server(id)) = (e.media.as_ref().and_then(|m| m.thumb.as_deref()), &e.id.id)
                    && !self.pictures.contains_key(id)
                    && let Some(tex) = self.thumbs.get(key)
                {
                    self.pictures.insert(id.clone(), tex);
                    changed = true;
                }
            }
            wanted.retain(|id| !self.pictures.contains_key(id) || self.media.needs_refresh(id));
            for id in wanted.iter().filter(|id| w.heights.on_screen.contains(id) && !self.pictures.contains_key(id)) { self.media.lost(id); }
            let grid = self.shared.as_ref().filter(|s| s.in_window && s.tab.list() == SharedTab::Media && s.scope == *scope);
            if let Some(grid) = grid {
                let on_screen: Vec<_> = grid.visible.iter().filter(|id| !self.pictures.contains_key(*id)).cloned().collect();
                for id in &on_screen { self.media.lost(id); }
                videos.extend(grid.items.iter().filter(|i| i.kind == matrix_engine::operations::SharedKind::Video).map(|i| EventId::new(&i.event_id)));
                wanted.splice(0..0, on_screen);
            }
            if let Some(v) = self.viewer.as_ref().filter(|v| v.window.as_ref() == Some(scope) && v.is_event() && !self.pictures.contains_key(&v.id)) { wanted.insert(0, v.id.clone()); }
            if let Some((_, id)) = reload.take_if(|(s, _)| *s == *scope) {
                wanted.insert(0, id);
            }
            self.media.mark_videos(videos);
            if !self.media.loading() {
                for id in &wanted { if self.media.needs_refresh(id) { self.media.forget(id); } }
            }
            if self.media.next_inline(scope.clone(), wanted) && let Some(id) = self.media.event().cloned() {
                let row = messages.events().iter().find(|e| matches!(&e.id.id, TimelineId::Server(i) if *i == id));
                let size = grid.and_then(|s| s.items.iter().find(|item| item.event_id == id.as_str())).map(|item| item.size).or_else(|| row.map(media_size));
                self.media.authorize_inline_original(size.is_some_and(|size| policy.original_allowed(matrix_desktop::auto_download::Kind::Photo, net, size)));
                self.media.refreshed(&id);
            }
        }
        if !self.uploads.is_empty() {
            if let Some(control) = self.send_control.lock().unwrap().as_ref() {
                for (id, sent, total) in control.uploads() {
                    if let Some(u) = self.uploads.iter_mut().find(|u| u.id == id) {
                        (u.sent, u.total) = (sent, if total > 0 { total } else { u.total });
                    }
                }
            }
            changed = true;
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if self.reads > 0 { ctx.request_repaint_after(std::time::Duration::from_millis(50)); }
        if self.media.transfer().is_some() { changed = true; }
        if let Some(rx) = &self.opener && let Ok(ok) = rx.try_recv() {
            self.opener = None;
            if !ok { self.notice = Some(i18n::t("Cannot open the content").to_owned()); }
            changed = true;
        }
        if self.media.take_fetch_failed() {
            self.notice_shown = None;
            self.notice = Some(i18n::t("Download failed").to_owned());
            changed = true;
        }
        if let Some((id, result)) = self.media.take_saved() {
            let ok = result.is_ok();
            if ok && !cfg!(any(target_os = "ios", target_os = "android")) { self.saved_files.insert(id, self.share_after.clone()); }
            if ok && cfg!(target_os = "ios") {
                // iOS: the file sits in a private folder until the share sheet takes it; «Saved» waits for the sheet's answer.
                crate::pick::share(&crate::pick::with_extension(&std::mem::take(&mut self.share_after)), "save");
                self.sharing = true;
            } else {
                    self.notice_shown = None;
                self.notice = Some(i18n::t(if ok { "Saved" } else { "Saving failed" }).to_owned());
            }
            changed = true;
        }
        if self.sheet_on_video {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
            if crate::pick::shared("video").is_some() {
                self.sheet_on_video = false;
                self.media.release_playing();
            }
        }
        if self.sharing {
            // The sheet's answer arrives from UIKit, which does not wake egui: poll for it.
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
            if let Some(result) = crate::pick::shared("save") {
                self.sharing = false;
                if let Some(ok) = result {
                    self.notice_shown = None;
                    self.notice = Some(i18n::t(if ok { "Saved" } else { "Saving failed" }).to_owned());
                }
                changed = true;
            }
        }
        #[cfg(feature = "stt-whisper")]
        { changed |= self.drive_speech(ctx); }
        if let Some((id, result)) = self.media.take_audio() {
            let seek = PendingSeek::land(&mut self.audio_seek, &id);
            match result {
                Ok(opened) => {
                    self.audio_wave = opened.waveform.clone();
                    let mut player = matrix_desktop::audio_player::Player::new(opened.samples, opened.sample_rate);
                    if let Some(seek) = seek { seek.apply(&mut player); }
                    match matrix_desktop::audio_player::AudioOutput::start(player) {
                        Ok(out) => self.audio = Some((id, out)),
                        Err(e) => self.notice = Some(e.to_owned()),
                    }
                }
                Err(_) => self.notice = Some(i18n::t("Voice message cannot be played").to_owned()),
            }
            changed = true;
        }
        // The end of a note is only seen by polling: frames keep coming while it is active.
        // shortcut: no frames in background, so a note ending there gives the session back on return; use a timer if it matters.
        if let Some((_, out)) = &mut self.audio && out.sync() && cfg!(target_os = "ios") {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        self.poll_save();
        if let Some((tx, rx)) = &mut self.media_route {
            self.media.flush(tx);
            while let Ok(event) = rx.try_recv() {
                self.media.debug = self.developer;
                if self.media.apply(event) {
                    changed = true;
                    if let (Some(p), Some(id)) = (self.media.take_preview(), self.media.event().cloned()) {
                        let image = egui::ColorImage::from_rgba_unmultiplied([p.width as usize, p.height as usize], &p.rgba);
                        // shortcut: no cap on thumbnails, freed only on room change (as in the chat); cap when long grids show memory growth.
                        let tex = ctx.load_texture(id.as_str(), image, Default::default());
                        let rows = self.messages.iter().chain(self.windows.iter().filter_map(|(_, w)| w.messages.as_ref())).chain(self.thread.iter().filter_map(|t| t.history.as_ref())).flat_map(|m| m.events());
                        let key = rows.into_iter().find(|e| matches!(&e.id.id, TimelineId::Server(i) if *i == id)).and_then(|e| e.media.as_ref()?.thumb.clone());
                        if let Some(key) = key {
                            if p.anim.is_some() {
                                self.thumbs.remove(&key);
                            } else {
                                self.thumbs.insert(key, tex.clone(), matrix_desktop::thumb_cache::rgba_bytes(p.width as usize, p.height as usize));
                            }
                        }
                        self.pictures.insert(id.clone(), tex);
                        Self::note_frames(&mut self.still, &id, p.anim.is_some());
                        if let Some(frames) = p.anim { crate::animation::insert(id.as_str().to_owned(), frames); }
                    }
                }
            }
            // A cell whose media the server says is gone leaves the grid; the ones after it move up, no hole.
            if let Some(shared) = self.shared.as_mut() {
                changed |= shared.drop_gone(|id| self.media.gone(id));
            }
            self.forget_redacted();
            if let Some(wait) = self.media.retry_in() { ctx.request_repaint_after(wait); }
        }
        self.trim_pictures();
        if shown { crate::media_cards::set_failed(ctx, self.media.failed().iter().map(|e| e.as_str().to_owned()).collect()); }
        if let Some((id, result)) = self.media.take_original() {
            if let Some(generation) = self.media.take_copy() {
                // A later copy wins over this answer.
                if generation == crate::touch_menu::copy_generation() {
                    use matrix_engine::media::MediaError;
                    let line = match result {
                        Ok(p) => if matrix_desktop::clipboard_image::copy(p) { i18n::t("Image copied") } else { i18n::t("Copy failed") },
                        Err(MediaError::InvalidImage | MediaError::UnsupportedType) => i18n::t("Image cannot be used"),
                        Err(_) => i18n::t("Copy failed"),
                    };
                    self.notice_shown = None;
                    self.notice = Some(line.to_owned());
                }
            } else if self.sticker_from.as_ref() == Some(&id) {
                self.sticker_from = None;
                match result {
                    Ok(p) => self.stickers.add_rgba(p.width, p.height, p.rgba),
                    Err(_) => self.stickers.error = Some(i18n::t("Image cannot be used")),
                }
            } else if let Some(viewer) = &mut self.viewer && viewer.id == id { viewer.set_original(ctx, result); }
            else { matrix_domain::vtrace!("session original dropped id={} ok={} viewer={:?}", id.as_str(), result.is_ok(), self.viewer.as_ref().map(|v| v.id.as_str().to_owned())); }
            changed = true;
        }
        if let Some(rx) = &self.avatar_full && let Ok(p) = rx.try_recv() {
            self.avatar_full = None;
            if let (Some(viewer), Some(rgba)) = (&mut self.viewer, p.rgba) { viewer.set_avatar(ctx, rgba); }
            changed = true;
        }
        if let Some((id, result)) = self.media.take_video() {
            if self.opening_file.as_ref() == Some(&id) {
                self.opening_file = None;
                match result {
                    Ok(file) => {
                        let path = file.path().to_owned();
                        self.media.hold_playing(file);
                        self.sheet_on_video = cfg!(target_os = "ios");
                        self.opener = Some(if self.opening_share { crate::viewer::open_external(path, &self.opening_name) } else { crate::viewer::open_document(path, &self.opening_name) });
                    }
                    Err(_) => self.notice = Some(i18n::t("Cannot open the content").to_owned()),
                }
            } else if let Some(viewer) = &mut self.viewer && viewer.id == id {
                match result {
                    Ok(file) => {
                        let path = file.path().to_owned();
                        self.media.hold_playing(file);
                        viewer.open_file(path);
                        self.sheet_on_video = cfg!(target_os = "ios");
                    }
                    Err(_) => { viewer.failed = true; viewer.opening = false; },
                }
            }
            changed = true;
        }
        changed
    }

    /// Writes the shown room's reading position (room change, quit); a room not laid out yet keeps its old entry.
    pub fn remember_scroll(&mut self) {
        // A day's view is not the place to come back to.
        if self.date_view() { return; }
        let Some(room) = self.messages.as_ref().and_then(|m| m.events().first()).map(|e| e.id.scope.room_id.as_str().to_owned()) else { return };
        if let Some(pos) = self.heights.position()
            && self.scroll.set(&room, pos)
        {
            let _ = std::fs::write(&self.scroll_file, self.scroll.to_json());
        }
    }

    /// Opens the selected room's history, applies the pages that came back and asks for older ones near the top.
    pub(crate) fn drive_history(&mut self) -> bool {
        let mut changed = false;
        let scope = self.sidebar.selected().map(|r| r.scope.clone());
        // A jump to a message the day's chat does not hold is the live chat's to make.
        if scope == self.draft_scope && self.date_view() && let Some((id, _)) = &self.search_jump
            && !self.messages.as_ref().is_some_and(|m| m.row(id).is_some())
        {
            self.leave_date_view();
        }
        if let Some(request) = self.history.select(scope.clone()) {
            self.remember_scroll();
            self.read_dirty = true;
            self.read_after = None;
            self.messages = Some(DemoHistory::new(request.tag.scope().clone(), 0));
            if !self.viewer_in_window() { self.close_viewer(); }
            self.video_seen.clear();
            self.thread_ask = Default::default();
            self.media.clear();
            // The original a window's viewer waits for went with the clear: ask again.
            if let Some(v) = self.viewer.as_ref().filter(|v| v.window.is_some() && v.waits_original())
                && let Some(scope) = self.media_scope(&v.id) { self.media.request_original(scope, v.id.clone()); }
            if self.window_view().is_none() { self.close_shared(request.tag.scope().clone()); }
            // A note started in a window keeps playing.
            if !self.audio.as_ref().is_some_and(|(id, _)| self.window_of(id).is_some()) { self.audio = None; }
            self.audio_seek = None;
            // The windows keep the pictures of their rows.
            let kept: std::collections::HashSet<&EventId> = self.windows.iter().filter_map(|(_, w)| w.messages.as_ref()).flat_map(|m| m.events()).filter_map(|e| match &e.id.id { TimelineId::Server(id) => Some(id), _ => None }).collect();
            let grid: std::collections::HashSet<&str> = self.shared.iter().filter(|s| s.in_window).flat_map(|s| &s.items).map(|i| i.event_id.as_str()).collect();
            self.pictures.retain(|id, _| kept.contains(id) || grid.contains(id.as_str()));
            crate::animation::retain(|k| grid.contains(k) || kept.iter().any(|id| id.as_str() == k));
            self.members = None;
            self.members_failed = false;
            (self.members_page, self.member_order_fresh) = (false, false);
            self.member_query.clear();
            self.thread = None;
            self.thread_flash = None;
            self.upload_limit = None;
            crate::pick::UPLOAD_LIMIT.store(50 << 20, std::sync::atomic::Ordering::Relaxed);
            self.search_sent.clear();
            self.date.reset();
            self.search_jump = self.jump_after_open.take().filter(|(room, _)| Some(room) == scope.as_ref()).map(|(_, jump)| jump);
            self.search = matrix_engine::operations::MessageSearchState::Idle;
            self.heights = Default::default();
            self.heights.restore = scope.as_ref().and_then(|s| self.scroll.get(s.room_id.as_str()));
            self.start_unread();
            self.pending = Some(request);
            changed = true;
        } else if scope.is_none() && self.messages.take().is_some() {
            if !self.viewer_in_window() { self.close_viewer(); }
            self.video_seen.clear();
            self.media.clear();
            changed = true;
        }
        // The draft follows the room: stored when leaving, restored when coming back.
        if self.draft_scope != scope {
            self.target = None;
            self.parked.clear();
            self.menu = None;
            let old = self.draft_scope.take();
            // A failure line belongs to the room it happened in.
            if old.is_some() { self.room_error = None; }
            self.shelf.switch(&mut self.attachment, old.clone(), scope.as_ref());
            if let Some(old) = old {
                self.drafts.insert(old, std::mem::take(&mut self.draft));
            }
            self.draft = scope.as_ref().and_then(|s| self.drafts.remove(s)).unwrap_or_default();
            (self.pins, self.pins_may, self.pins_open) = Default::default();
            self.op_queue.push(OperationCommand::WatchPinned { scope: scope.clone() });
            (self.threads, self.thread_cursor, self.threads_open) = Default::default();
            self.threads_wait = scope.as_ref().map(|_| std::time::Instant::now());
            self.op_queue.push(OperationCommand::WatchThreads { scope: scope.clone() });
            self.draft_scope = scope;
        }
        changed |= self.drive_operations();
        if self.live.follow(self.draft_scope.clone()) {
            self.op_queue.push(OperationCommand::LiveObserve { scope: self.draft_scope.clone() });
        }
        changed |= self.flush_outgoing();
        changed |= self.take_files();
        if let Some((_, rx)) = &mut self.send {
            // Outcomes show up as the message's own row once the live view refreshes (S5: no separate failure UI yet); a share waits for its own, an upload's card goes away.
            while let Ok(event) = rx.try_recv() {
                use matrix_engine::sending::{SendEvent, SendNotice};
                self.sync_state.send(&event);
                // Every word of the send queue (queued, sent, failed, retried) changes a row: read the room now, not at the next sync.
                history_activity(&mut self.history, &mut self.windows, match &event { SendEvent::Result(r) => &r.scope, SendEvent::Notice { scope, .. } => scope });
                // A failure before the echo (nothing queued, no row to retry from) is said above the composer.
                match &event {
                    SendEvent::Result(r) => if self.stickers.answered(&r.transaction_id) {
                        if r.result.is_err() { self.room_error = Some(i18n::t("Sticker not sent").into()); } else if self.room_error.as_deref() == Some(i18n::t("Sticker not sent")) { self.room_error = None; }
                    },
                    SendEvent::Notice { transaction_id, notice: SendNotice::Queued, .. } => self.stickers.echoed(transaction_id),
                    SendEvent::Notice { transaction_id, notice: SendNotice::Cancelled, .. } => { self.stickers.answered(transaction_id); }
                    SendEvent::Notice { .. } => {}
                }
                if let Some(th) = &mut self.thread { th.activity(match &event { SendEvent::Result(r) => &r.scope, SendEvent::Notice { scope, .. } => scope }, self.draft_scope.as_ref()); }
                if let SendEvent::Result(r) = &event && self.share_wait.remove(&r.transaction_id) {
                    self.share_done.push((r.transaction_id.clone(), r.result.is_ok()));
                }
                let done = match event {
                    SendEvent::Result(r) => {
                        // A file that did not go out says so: its card was the only sign of it.
                        if let Err(e) = &r.result && *e != matrix_engine::sending::SendError::Cancelled && self.uploads.iter().any(|u| u.id == r.transaction_id) {
                            self.notice = Some(i18n::t(if *e == matrix_engine::sending::SendError::TooLarge { "File too large for the server" } else { "File not sent" }).to_owned());
                        }
                        Some(r.transaction_id)
                    }
                    SendEvent::Notice { transaction_id, notice: SendNotice::Cancelled, .. } => Some(transaction_id),
                    SendEvent::Notice { .. } => None,
                };
                if let Some(id) = done { self.uploads.retain(|u| u.id != id); changed = true; }
            }
        }
        let mut pages = Vec::new();
        if !crate::loading::debug_hold(false) && let Some((_, rx)) = &mut self.route {
            while let Ok(result) = rx.try_recv() {
                pages.push(result);
            }
        }
        for result in pages {
            if !self.history.owns(&result.tag) && let Some((_, w)) = self.windows.iter_mut().find(|(_, w)| w.history.owns(&result.tag)) {
                w.apply(result);
                changed = true;
                continue;
            }
            // The live chat is not on screen: its pages are read again on the way back.
            if self.date_view() { continue; }
            let live = self.history.is_live(&result.tag);
            let events = if live { self.history.apply_live(result) } else { self.history.apply(result) };
            if let (Some(events), Some(messages)) = (events, &mut self.messages) {
                if let Some(saved) = self.history.take_superseded() { messages.forget_server(&saved); }
                if live { messages.refresh_server(events); } else { messages.prepend_server(events); }
                changed = true;
            }
            if let (Some(local), Some(messages)) = (self.history.take_local(), &mut self.messages) {
                changed |= messages.project_local(local);
            }
            if !live {
                self.heights.restore_wait.0 = self.heights.restore_wait.0.saturating_add(1);
                // The next request waits for a frame drawn after this page: no chain from a stale position.
                (self.first_visible, self.near_top) = (usize::MAX, false);
            }
        }
        if !self.unread_pending() && let (Some((id, _)), Some(messages)) = (&self.heights.restore, &self.messages) {
            let found = messages.events().iter().any(|e| e.id.id == TimelineId::Server(id.clone()));
            let (pages, since) = &mut self.heights.restore_wait;
            let waited = since.get_or_insert_with(std::time::Instant::now).elapsed();
            if !found && restore_gave_up(self.history.status(), *pages, waited) {
                self.heights.restore = None;
            }
        }
        if self.pending.is_none() && !self.date_view() {
            self.pending = self.history.refresh();
        }
        let link_waited = self.link_started.map(|t| t.elapsed());
        if self.tap_jump.as_ref().is_some_and(|(tapped, _)| self.search_jump.as_ref().is_none_or(|(id, _)| id != tapped)) {
            self.tap_jump = None;
        }
        if let Some((id, _)) = self.search_jump.clone() {
            let found = self.messages.as_ref().is_some_and(|m| m.row(&id).is_some());
            // A tapped notification is often newer than what has synced: the sync gets a moment to bring it.
            let waits = self.tap_jump.as_ref().is_some_and(|(_, since)| since.elapsed() < TAP_SYNC_WAIT);
            if self.tap_jump.as_ref().is_some_and(|(_, since)| tap_unavailable(self.history.status(), found, since.elapsed())) {
                (self.search_jump, self.jump_term) = (None, None);
                self.notice = Some(i18n::t("Message not available").to_owned());
                self.tap_failed(true, "Message not available");
            } else if !found && !waits && self.messages.is_some() && !self.date_view() && self.history.status() != matrix_desktop::HistoryStatus::Loading {
                self.open_event(id);
            }
        }
        if self.link_check.is_some() && link_waited.is_some_and(link_expired) {
            (self.link_check, self.link_jump, self.link_started) = (None, None, None);
            self.notice = Some(i18n::t("Link timed out").to_owned());
        }
        // The jump landed (or was replaced): the link's mark must not tint the next failed jump.
        if self.search_jump.is_none() && self.jump_after_open.is_none() && self.link_check.is_none() {
            (self.link_jump, self.link_started) = (None, None);
        }
        if self.pending.is_none() && self.messages.is_some() && !self.date_view() {
            // The counters restart only when a page OLDER than the open picture brought pictures (it moved the picture up the list).
            let seen = self.viewer.as_ref().and_then(|v| self.viewer_items().iter().position(|i| i.id == v.id)).unwrap_or(0);
            if seen > std::mem::replace(&mut self.viewer_seen, seen) {
                (self.viewer_asked_at, self.viewer_failed_at, self.viewer_retries) = (None, None, 0);
            }
            let older = self.viewer_wants_older();
            // A failed page is asked again after a pause, a few times: the viewer is not on a chat row, so `load_older_near_top` would never retry it.
            let failed = older && self.history.older_failed() && !self.unread_pending() && self.search_jump.is_none();
            if !failed { self.viewer_failed_at = None; } // a stale pause would wake the UI at every frame
            let retry = failed && self.viewer_failed_at.get_or_insert_with(std::time::Instant::now).elapsed() >= viewer_retry_pause(self.viewer_retries);
            self.pending = if self.unread_pending() { self.unread_history_step() } else if retry { self.history.load_older() } else { self.history.load_older_near_top(self.near_top || older, if older { 0 } else { self.first_visible }) };
            if retry { (self.viewer_failed_at, self.viewer_retries) = (None, self.viewer_retries.saturating_add(1)); } // counted even when nothing is sent
            if older && self.pending.is_some() { self.viewer_asked_at = Some(std::time::Instant::now()); }
        }
        if let (Some(request), Some((tx, _))) = (self.pending.take(), &mut self.route) {
            if let Err(e) = tx.try_send(request) {
                match e {
                    matrix_engine::TrySendError::Full(r) | matrix_engine::TrySendError::Busy(r) => self.pending = Some(r),
                    matrix_engine::TrySendError::Closed(_) => {}
                }
            } else {
                crate::loading::debug_hold(true);
            }
        }
        changed
    }

    /// Test fixture: this room open with its timeline already loaded (rows, nothing in flight), as the app sits at rest.
    #[cfg(test)]
    pub fn rest_in(&mut self, scope: &matrix_domain::RoomScope, rows: usize) {
        self.rest_in_with(scope, rows, None);
    }

    /// `rest_in` with older history behind the loaded rows (`next` is the page cursor).
    #[cfg(test)]
    pub fn rest_in_with(&mut self, scope: &matrix_domain::RoomScope, rows: usize, next: Option<String>) {
        use matrix_engine::history::{HistoryPage, HistoryResult};
        self.account = Some(scope.account_id.clone());
        assert!(self.sidebar.select(scope));
        let tag = self.history.select(Some(scope.clone())).expect("request").tag;
        self.history.apply(HistoryResult { tag: tag.clone(), page: Ok(HistoryPage { tag, events: vec![], next, local: vec![] }) });
        self.messages = Some(DemoHistory::new(scope.clone(), rows));
    }

    /// The engine's answer to the message being opened.
    #[cfg(test)]
    pub fn answer_event(&mut self, result: Result<matrix_engine::date_jump::DateView, matrix_engine::date_jump::DateError>) {
        let scope = self.draft_scope.clone().expect("room");
        let request = self.date.request();
        assert!(self.handle_result(OperationResult::DateView { scope, request, result }));
    }

    /// The open room's history requests go to the returned end instead of the engine.
    #[cfg(test)]
    pub fn capture_history(&mut self) -> (matrix_engine::Receiver<matrix_engine::history::HistoryRequest>, matrix_engine::Sender<matrix_engine::history::HistoryResult>) {
        let (tx, rx) = matrix_engine::bounded(std::num::NonZeroUsize::new(8).unwrap());
        let (results_tx, results) = matrix_engine::bounded(std::num::NonZeroUsize::new(8).unwrap());
        self.route = Some((tx, results));
        (rx, results_tx)
    }

    /// Where the open room's history request stands, for the loading feedback.
    pub fn fetch(&self) -> crate::loading::Fetch {
        use matrix_desktop::HistoryStatus::*;
        if let Some(fetch) = self.date_view_fetch() { return fetch; }
        match self.history.status() {
            Loading => crate::loading::Fetch::Busy,
            // The first-unread search tries again by itself: still loading, not a failure to retry by hand.
            Failed if self.unread_pending() => crate::loading::Fetch::Busy,
            Failed => crate::loading::Fetch::Failed,
            // A first page without rows but with more behind it: the older one is asked for at once.
            More if self.messages.as_ref().is_some_and(|m| m.events().is_empty()) => crate::loading::Fetch::Busy,
            _ => crate::loading::Fetch::Done,
        }
    }

    /// «Retry» on a failed members read: the next `queue_lookups` asks again.
    pub fn retry_members(&mut self) {
        (self.members_failed, self.members_requested) = (false, None);
        if let Some(list) = &mut self.members { list.failed = false; }
    }

    /// The same for the space window, which asks for its list itself.
    pub fn retry_space_members(&mut self) {
        let Some(v) = &mut self.space_view else { return };
        self.op_queue.push(OperationCommand::Members { scope: v.scope.clone() });
        // With nothing to keep, back to the ring.
        v.members = v.members.take().filter(|l| l.len() > 0);
        if let Some(list) = &mut v.members { list.failed = false; }
    }

    pub fn page_request(&self) -> u32 { self.history.requests() }
    pub fn history_status(&self) -> matrix_desktop::HistoryStatus { self.history.status() }

    /// «Retry» on a failed history load: the same request again (a failed live read is taken up by the next refresh).
    pub fn retry_history(&mut self) {
        if self.pending.is_none() {
            self.pending = self.history.load_older();
        }
    }

    /// The account an alert names: the catalog one, else 0 (unnamed). Never the worker's id, the same in every store.
    fn alert_account(&self) -> matrix_domain::AccountId {
        self.catalog_id.unwrap_or(matrix_domain::AccountId::new(0))
    }

    /// Opens what a tapped notification points at, as soon as the account's list and timeline allow it.
    pub fn open_target(&mut self, target: matrix_desktop::notifications::OpenTarget) {
        // A tap that launched the app must not lose to the room restored from the last run.
        self.restoring = false;
        self.room_error = None;
        self.pending_open = Some(PendingOpen { target, since: std::time::Instant::now(), picks: self.sidebar.picks(), opened: false, ask_after: None, resolved: false });
    }

    /// One line, never silence: in the list while the room is not there, over the chat once it is.
    pub fn tap_failed(&mut self, in_room: bool, line: &str) {
        let line = i18n::t(line).to_owned();
        if in_room {
            self.notice_held = Some((self.draft_scope.clone(), line.clone()));
            self.notice = Some(line);
        } else {
            self.room_error = Some(line);
        }
    }

    /// Ages the toast over the chat; the time left until it goes, None with nothing to show.
    pub fn expire_notice(&mut self, brief: &str, now: std::time::Instant, pressed: bool) -> Option<std::time::Duration> {
        let held = self.notice_held.as_ref().is_some_and(|(room, line)| *room == self.draft_scope && Some(line) == self.notice.as_ref());
        if held && !pressed { self.notice_shown = None; } else { self.notice_held = None; }
        crate::status_pill::expire_line(&mut self.notice, &mut self.notice_shown, brief, now)
    }

    fn follow_tap(&mut self) -> bool {
        let Some(mut p) = self.pending_open.take() else { return false };
        let scope = p.target.scope.clone();
        let mut changed = false;
        if click_wait_over(&mut p.since, std::time::Instant::now(), !self.sidebar.rooms().is_empty()) {
            self.tap_failed(p.opened, "Message not available");
            return true;
        }
        // A room the user opened meanwhile ends the wait.
        if self.sidebar.picks() != p.picks || p.opened && self.sidebar.selected().is_none_or(|r| r.scope != scope) {
            return false;
        }
        if !p.opened && self.open_room(&scope) {
            (p.opened, p.picks, changed) = (true, self.sidebar.picks(), true);
            (self.opened, self.chat_profile, self.info_open) = (true, None, false);
            if self.profile_window.is_none() { self.profile = None; }
        }
        // The timeline follows the list one frame later.
        if !p.opened || self.draft_scope.as_ref() != Some(&scope) {
            self.pending_open = Some(p);
            return changed;
        }
        let jump = match (&p.target.thread, &p.target.event) {
            (Some(root), _) => (root.clone(), true),
            (None, Some(event)) if p.resolved => (event.clone(), false),
            (None, Some(event)) => {
                // Whether it replies in a thread: the payload does not always say (extension failed, Android, local alerts).
                let now = std::time::Instant::now();
                if p.ask_after.is_none_or(|at| now >= at) {
                    self.op_queue.push(OperationCommand::EventExists { scope, event_id: event.as_str().to_owned() });
                    p.ask_after = Some(now + std::time::Duration::from_secs(25));
                }
                self.pending_open = Some(p);
                return changed;
            }
            (None, None) => return true,
        };
        self.cancel_unread_search();
        self.heights.restore = None;
        (self.link_check, self.link_jump, self.link_started, self.jump_after_open, self.jump_term) = (None, None, None, None, None);
        (self.info_open, self.search_open, self.notice) = (false, false, None);
        if !jump.1 { self.thread = None; }
        self.thread_flash = p.target.event.filter(|event| jump.1 && *event != jump.0);
        self.tap_jump = Some((jump.0.clone(), p.since));
        #[cfg(feature = "calls")]
        { self.tap_call = (!jump.1).then(|| (jump.0.clone(), std::time::Instant::now())); }
        self.search_jump = Some(jump);
        true
    }

    /// The SDK's answer on the notified event. A failure is asked again until the tap expires (the app just started).
    fn tap_event_checked(&mut self, scope: &matrix_domain::RoomScope, event_id: &str, exists: bool, thread_root: Option<&str>, instead: Option<&Option<String>>) -> bool {
        let Some(p) = &mut self.pending_open else { return false };
        if p.ask_after.is_none() || p.target.scope != *scope || p.target.event.as_ref().is_none_or(|e| e.as_str() != event_id) {
            return false;
        }
        if let (true, Some(about)) = (exists, instead) {
            // Never a row: go to the one it is about (asked again, it may sit in a thread), else just the room.
            p.target.event = about.as_deref().map(EventId::new);
            p.ask_after = None;
        } else if exists {
            p.target.thread = thread_root.map(EventId::new);
            p.resolved = true;
        } else {
            p.ask_after = Some(std::time::Instant::now() + std::time::Duration::from_secs(3));
        }
        true
    }

    fn drive_operations(&mut self) -> bool {
        let mut changed = self.follow_pending_open();
        changed |= self.restore_or_remember_room();
        // Opening or receiving in the room on screen: the read marker goes out once the newest message is in view (main only, so threads stay unread).
        changed |= self.drive_unread();
        self.queue_read_marker();
        self.clear_read_alerts();
        self.queue_lookups();
        self.queue_thread_requests();
        self.queue_thread_counts();
        self.queue_aliases_load();
        self.send_next_command();
        for result in self.take_results() {
            changed |= self.handle_result(result);
        }
        changed
    }

    /// An explicit open wins over startup restore and is saved before returning to the UI.
    pub fn open_room(&mut self, scope: &matrix_domain::RoomScope) -> bool {
        if !self.sidebar.select_in_any_view(scope) {
            return false;
        }
        self.remember_room();
        true
    }

    /// Selects the room just started or joined as soon as the list has it; opens a space just created.
    fn follow_pending_open(&mut self) -> bool {
        let mut changed = false;
        // The new room shows up in the list with the next sync: select it as soon as it does.
        changed |= self.follow_tap();
        if let Some(scope) = self.pending_select.clone()
            && self.open_room(&scope)
        {
            self.pending_select = None;
            self.opened = true;
            if self.profile_window.is_none() { self.profile = None; }
            self.chat_profile = None;
            self.info_open = false;
            changed = true;
        }
        if let Some(scope) = self.pending_space.clone()
            && self.sidebar.set_space(Some(scope))
        {
            self.pending_space = None;
            changed = true;
        }
        changed
    }

    /// Restores the room open at the last run once the list is there; afterwards remembers the room on screen.
    fn restore_or_remember_room(&mut self) -> bool {
        let mut changed = false;
        let current = self.sidebar.selected().map(|r| r.scope.clone());
        if self.restoring && let Some(want) = &self.last_room {
            let now = current.as_ref().map(|c| c.room_id.as_str());
            if self.sidebar.rooms().is_empty() {
                self.restore_ready_since = None;
            }
            if self.restore_ready_since.is_none() && self.sync == Some(RoomSyncStatus::Ready) {
                self.restore_ready_since = Some(std::time::Instant::now());
            }
            let waited = self.restore_ready_since.map(|t| t.elapsed()).unwrap_or_default();
            if self.sidebar.rooms().is_empty() {
                // list not loaded yet: wait
            } else if restore_over(want, now, self.sidebar.picks() != 0, waited) {
                self.restoring = false;
            } else if let Some(scope) = self.sidebar.rooms().iter().find(|r| r.scope.room_id.as_str() == want).map(|r| r.scope.clone())
                && self.sidebar.select_outside_view(&scope)
            {
                self.restoring = false;
                changed = true;
            }
        }
        self.remember_room();
        changed | self.restore_or_remember_shared()
    }

    /// The media panel of the last run reopens on its tab and position; afterwards what is open is written at every change
    /// (a suspended app can be terminated with no further call).
    fn restore_or_remember_shared(&mut self) -> bool {
        let selected = self.sidebar.selected().map(|r| r.scope.clone());
        if let Some(saved) = &self.shared_restore {
            let mut lines = saved.lines();
            let (room, tab, anchor) = (lines.next(), lines.next().and_then(crate::shared::Tab::from_key), lines.next().map(str::to_owned).filter(|a| !a.is_empty()));
            // Opened from the ⋮ menu: «‹» goes back to the chat, not to the info page.
            let direct = lines.next() == Some("direct");
            let ts = lines.next().and_then(|t| t.parse().ok());
            let elsewhere = self.sidebar.picks() != 0 || self.pending_open.is_some() || self.shared.is_some()
                || !self.restoring && selected.as_ref().is_some_and(|s| Some(s.room_id.as_str()) != room);
            let Some(tab) = tab.filter(|_| !elsewhere) else {
                self.shared_restore = None;
                return false;
            };
            // Not yet: the room, or the composer that follows it, is not there.
            if self.restoring || selected.is_none() || self.draft_scope != selected {
                return false;
            }
            self.shared_restore = None;
            // The panel goes on screen, not behind the list a phone starts on.
            (self.opened, self.info_open) = (true, true);
            self.open_shared(tab);
            if let Some(shared) = &mut self.shared {
                shared.direct = direct;
                if let Some(anchor) = anchor { shared.restore(&anchor, ts); }
            }
            return true;
        }
        let open = self.shared.as_ref().filter(|s| self.info_open && !s.in_window && selected.as_ref() == Some(&s.scope));
        let now = open.map(|s| format!("{}\n{}\n{}\n{}\n{}", s.scope.room_id.as_str(), s.tab.key(), s.anchor().filter(|_| s.jump.is_none()).unwrap_or_default(), if s.direct { "direct" } else { "" }, s.anchor_ts().filter(|_| s.jump.is_none()).map(|t| t.to_string()).unwrap_or_default())).unwrap_or_default();
        if now != self.shared_saved {
            let tmp = self.shared_file.with_extension("tmp");
            let done = if now.is_empty() { std::fs::remove_file(&self.shared_file) } else { std::fs::write(&tmp, &now).and_then(|()| std::fs::rename(&tmp, &self.shared_file)) };
            if done.is_ok() {
                self.shared_saved = now;
            }
        }
        false
    }

    /// Writes the room on screen to `last_room`. Also called at exit: a click lands after this frame's poll, so a close
    /// before the next poll would lose it. A click while still restoring is the user's choice and ends the restore.
    pub fn remember_room(&mut self) {
        if self.restoring && self.sidebar.picks() != 0 {
            self.restoring = false;
        }
        if !self.restoring && let Some(id) = self.sidebar.selected().map(|r| r.scope.room_id.as_str().to_owned())
            && self.last_room.as_deref() != Some(id.as_str())
        {
            // Atomic (temp + rename): a kill mid-write never leaves an empty or torn file.
            // `last_room` moves only once the file is in place, so a failed write is retried at the next poll (shortcut: every frame while the disk fails).
            let tmp = self.last_file.with_extension("tmp");
            if std::fs::write(&tmp, &id).is_ok() && std::fs::rename(&tmp, &self.last_file).is_ok() {
                self.last_room = Some(id);
            } else {
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }

    /// Opens the room in its own window; already open: the window comes forward (see `ChatWindows::take_raise`).
    pub fn open_window(&mut self, scope: matrix_domain::RoomScope) {
        // A message being edited or replied to stays in the main composer with its text.
        let from_main = self.draft_scope.as_ref() == Some(&scope) && self.target.is_none();
        self.windows.open(scope.clone(), || {
            // The draft of a room belongs to whoever shows it.
            let (draft, mentions) = if from_main { (std::mem::take(&mut self.draft), std::mem::take(&mut self.mentions)) } else { (self.drafts.remove(&scope).unwrap_or_default(), Vec::new()) };
            let mut w = crate::chat_window::ChatWindow::new(&scope, draft);
            w.mentions = mentions;
            w
        });
    }

    /// A closed window gives its draft back; a non-empty one wins over the one kept meanwhile.
    pub fn return_draft(&mut self, scope: matrix_domain::RoomScope, draft: String) {
        if draft.is_empty() { return; }
        if self.draft_scope.as_ref() == Some(&scope) { self.draft = draft; } else { self.drafts.insert(scope, draft); }
    }

    /// The windows are about to be drawn, or not: whoever draws them sets `reading` again, so a window left undrawn never reads.
    pub fn windows_unseen(&mut self) {
        for (_, w) in self.windows.iter_mut() { w.reading = (false, false); }
    }

    /// Feeds each window's history and queues its read receipt (the badge in the list clears from the SDK's answer).
    fn drive_windows(&mut self, ctx: &egui::Context) -> bool {
        let mut changed = false;
        for (scope, w) in self.windows.iter_mut() {
            w.next_request();
            if let (Some(request), Some((tx, _))) = (w.pending.take(), &mut self.route) {
                match tx.try_send(request) {
                    Ok(()) => changed = true,
                    Err(matrix_engine::TrySendError::Full(r) | matrix_engine::TrySendError::Busy(r)) => w.pending = Some(r),
                    Err(matrix_engine::TrySendError::Closed(_)) => {}
                }
            }
            if w.read_due() && self.op_pending.is_none() && self.account.is_some() {
                w.read_dirty = false;
                w.read_after = None;
                self.op_pending = Some(OperationCommand::MarkRoom { scope: scope.clone(), read: true, public: self.reading.2, main_only: true });
            } else if w.read_dirty && let Some(left) = w.read_after.and_then(|at| at.checked_duration_since(std::time::Instant::now())) {
                ctx.request_repaint_after(left);
            }
        }
        changed
    }

    /// A new event in `scope`: when it is the room on screen, its receipt is owed again after the debounce.
    /// shortcut: trailing debounce only, a message every <500 ms without a pause never sends the receipt; upgrade with a maximum wait if that room shows up.
    fn room_activity(&mut self, scope: &matrix_domain::RoomScope) {
        if self.sidebar.selected().is_some_and(|r| &r.scope == scope) {
            self.read_dirty = true;
            self.read_after = Some(std::time::Instant::now() + READ_DEBOUNCE);
        }
    }

    /// Queues the read marker for the room on screen once it is read.
    fn queue_read_marker(&mut self) {
        let (focused, at_bottom, public) = self.reading;
        if self.read_dirty
            && !self.unread_pending()
            && focused
            && at_bottom
            && self.op_pending.is_none()
            && self.account.is_some()
            && let Some(scope) = self.sidebar.selected().map(|r| r.scope.clone())
            && self.messages.is_some()
        {
            // A burst of messages sends one receipt: wait until it has been quiet for the debounce (`poll` asks for the wake-up).
            if self.read_after.is_some_and(|at| std::time::Instant::now() < at) {
                return;
            }
            self.read_dirty = false;
            self.read_after = None;
            // The tracker of an open with unread rows counts from its own read id: move it, or the badge lights up again next frame.
            self.unread_follow_read(&scope);
            self.op_pending = Some(OperationCommand::MarkRoom { scope, read: true, public, main_only: true });
        }
    }

    /// Queues the members read and the message, user and room searches that follow the UI state.
    fn queue_lookups(&mut self) {
        self.watch_knocks();
        self.queue_date_range();
        self.queue_window_info();
        if !self.info_open && let Some(scope) = self.shared.as_ref().filter(|s| !s.in_window).map(|s| s.scope.clone()) {
            self.close_shared(scope);
        }
        let joined = self.sidebar.selected().map_or(0, |r| r.info.joined_members);
        if self.op_pending.is_none()
            && let Some(scope) = &self.draft_scope
            && self.members_requested.as_ref() != Some(&(scope.clone(), joined))
        {
            self.op_pending = Some(OperationCommand::Members { scope: scope.clone() });
            self.members_requested = Some((scope.clone(), joined));
        }
        // The term in the box follows to the engine; closing the panel sends an empty one, which ends the search.
        let wanted = if self.search_open { self.search_term.trim().to_owned() } else { String::new() };
        if self.op_pending.is_none()
            && wanted != self.search_sent
            && let Some(scope) = &self.draft_scope
        {
            self.op_queue.retain(|op| !matches!(op, OperationCommand::MoreMessages));
            self.op_pending = Some(OperationCommand::SearchMessages { scope: scope.clone(), term: wanted.clone() });
            self.search_sent = wanted;
        }
        // The room list's field also searches the messages of every room (the engine ignores a term that is too short).
        let wanted = self.all_term().to_owned();
        if self.op_pending.is_none() && wanted != self.all_sent {
            self.op_queue.retain(|op| !matches!(op, OperationCommand::MoreAllMessages));
            self.op_pending = Some(OperationCommand::SearchAllMessages { term: wanted.clone() });
            self.all_sent = wanted;
        }
        let wanted = if self.user_search_open() { self.new_term.trim().to_owned() } else { String::new() };
        if self.op_pending.is_none() && wanted != self.new_sent {
            self.op_pending = Some(OperationCommand::SearchUsers { term: wanted.clone(), all: false });
            self.new_sent = wanted;
            self.users_gate = true;
        }
        let wanted = match &self.explore {
            Some(e) => e.request(),
            None if self.quick_open => matrix_desktop::quick_search::room_request(None, &self.new_term, None),
            None => None,
        };
        if self.op_pending.is_none() && wanted != self.rooms_sent {
            self.op_pending = Some(match &wanted {
                Some((term, server, kind)) => OperationCommand::SearchRooms { term: term.clone(), server: server.clone(), kind: *kind },
                None => OperationCommand::SearchRooms { term: String::new(), server: None, kind: None },
            });
            // The old server's or term's rows must not show under the new request.
            if self.explore.is_some() { self.public_rooms = matrix_engine::search::SearchState::Idle; }
            self.rooms_sent = wanted;
        }
    }

    /// What the open Info panels of the windows still miss about their rooms.
    fn queue_window_info(&mut self) {
        for (scope, w) in self.windows.iter_mut() {
            if !w.info_open {
                w.info = Default::default();
                continue;
            }
            let joined = self.sidebar.rooms().iter().find(|r| r.scope == *scope).map_or(0, |r| r.info.joined_members);
            let p = &mut w.info;
            if p.members_requested != Some(joined) {
                p.members_requested = Some(joined);
                self.op_queue.push(OperationCommand::Members { scope: scope.clone() });
            }
            if !std::mem::replace(&mut p.aliases_requested, true) {
                self.op_queue.push(OperationCommand::Aliases { scope: scope.clone(), action: matrix_engine::alias::AliasAction::Load });
            }
            if p.admin.is_none() {
                p.admin = Some(crate::members::Admin::new(scope.clone()));
                self.op_queue.push(OperationCommand::MemberPermissions { scope: scope.clone() });
                self.op_queue.push(OperationCommand::BannedMembers { scope: scope.clone() });
            }
            if !self.developer {
                p.room_cache = None;
            } else if p.room_cache.is_none() {
                p.room_cache = Some(None);
                self.op_queue.push(OperationCommand::RoomCache { scope: scope.clone() });
            }
        }
    }

    /// The Info data of the window on `scope`.
    fn window_info(&mut self, scope: &matrix_domain::RoomScope) -> Option<&mut crate::chat_window::InfoData> {
        self.windows.iter_mut().find(|(s, _)| *s == scope).map(|(_, w)| &mut w.info)
    }

    /// Asks the reply counts of the thread roots on screen (the engine keeps them: asking again is free).
    fn queue_thread_counts(&mut self) {
        let now = std::time::Instant::now();
        match &self.draft_scope {
            Some(scope) => if let Some(roots) = self.thread_ask.due(now) {
                self.op_queue.push(OperationCommand::ThreadCounts { scope: scope.clone(), roots });
            },
            // No room open: a pending ask would wake the app forever.
            None => self.thread_ask = Default::default(),
        }
        for (scope, w) in self.windows.iter_mut() {
            if let Some(roots) = w.threads.due(now) {
                self.op_queue.push(OperationCommand::ThreadCounts { scope: scope.clone(), roots });
            }
        }
    }

    /// Queues the page and the read receipt of the open thread panel.
    fn queue_thread_requests(&mut self) {
        let (focused, _, public) = self.reading;
        if let (Some(th), Some(scope)) = (&mut self.thread, &self.draft_scope)
            && th.read_due()
            && let Ok(tag) = th.views.start(scope.clone())
        {
            th.next_read = std::time::Instant::now() + std::time::Duration::from_secs(5);
            th.pending = Some((std::time::Instant::now(), th.want));
            self.op_queue.push(OperationCommand::Thread { tag, root: th.root.clone(), want: th.want });
        }
        if let (Some(th), Some(scope)) = (&mut self.thread, &self.draft_scope)
            && th.follow_asked.is_none_or(|at| th.following == Some(false) && at.elapsed() >= std::time::Duration::from_secs(3))
        {
            th.follow_asked = Some(std::time::Instant::now());
            self.op_queue.push(OperationCommand::ThreadFollow { scope: scope.clone(), root: th.root.clone(), set: None });
        }
        if let (Some(th), Some(scope)) = (&mut self.thread, &self.draft_scope) {
            // Before the full page the reader is not placed yet: nothing is read.
            if !focused || !th.loaded || !th.tail_visible || th.read_public.is_some_and(|previous| previous != public) {
                th.read_views.cancel();
                th.read_pending = false;
                th.read_at = None;
                th.read_public = None;
            } else if let Some(target) = th.history.as_ref().and_then(|h| h.events().iter().rev().find_map(|e| match &e.id.id { TimelineId::Server(id) => Some(id.clone()), _ => None }))
                && th.read_target.as_ref() != Some(&target)
                && !th.read_pending
                && th.read_at.is_none_or(|at| at.elapsed() >= THREAD_READ_GAP)
                && let Ok(tag) = th.read_views.start(scope.clone())
            {
                th.read_at = Some(std::time::Instant::now());
                th.read_pending = true;
                th.read_public = Some(public);
                self.op_queue.push(OperationCommand::ThreadRead { tag, root: th.root.clone(), target, public });
            }
        }
    }

    /// Queues the read of the addresses shown in the Info panel.
    fn queue_aliases_load(&mut self) {
        // The addresses of the room shown in the Info panel are read once per room.
        if self.info_open
            && let Some(scope) = self.draft_scope.clone()
            && self.aliases_requested.as_ref() != Some(&scope)
        {
            self.aliases_requested = Some(scope.clone());
            self.aliases = None;
            self.alias_error = None;
            self.op_queue.push(OperationCommand::Aliases { scope, action: matrix_engine::alias::AliasAction::Load });
        }
    }

    /// Publishes our presence when the option changes and re-reads DM peers' presence, one read at a time and each peer at most
    /// every `PRESENCE_EVERY`: the open chat first, then the other direct chats for the dots in the list. Only while `watching`:
    /// nothing is read in the background. Regaining focus reads at once what is older than the interval.
    fn drive_presence(&mut self, ctx: &egui::Context, now: std::time::Instant) -> bool {
        let mut changed = false;
        // Frames already come at least every 60 s (`main.rs` repaint), so the idle threshold needs no timer of its own.
        let t = now.duration_since(self.presence_t0);
        let from_option = self.presence_machine.set_share_online(self.reading.2, t);
        let from_event = self.presence_event.take().and_then(|e| self.presence_machine.event(e, t));
        if let Some(state) = from_event.or(from_option) {
            self.op_queue.push(OperationCommand::PublishPresence { state });
            // The answer is only meaningful after the first publish.
            if !std::mem::replace(&mut self.presence_asked, true) {
                self.op_queue.push(OperationCommand::PresenceSupport);
            }
            changed = true;
        }
        let reading = |c: &OperationCommand| matches!(c, OperationCommand::ReadPresence { .. });
        if self.watching && !self.op_queue.iter().any(reading) && !self.op_pending.as_ref().is_some_and(reading) {
            let open = self.sidebar.selected().and_then(|r| r.info.dm_user_id.as_deref());
            let card = self.profile.as_ref().map(|(id, _)| id.as_str());
            let peers = card.into_iter().chain(open).chain(self.sidebar.rooms().iter().filter_map(|r| r.info.dm_user_id.as_deref()));
            let (mut any, mut due) = (false, None);
            for u in peers {
                any = true;
                if due.is_none() && presence_due(self.presence.get(u), now, PRESENCE_EVERY) { due = Some(u.to_owned()); }
            }
            if let Some(user) = due {
                // Keep the shown value while the read is in flight, so the header does not blink.
                let shown = self.presence.get(&user).and_then(|(_, p)| *p);
                self.presence.insert(user.clone(), (now, shown));
                self.op_queue.push(OperationCommand::ReadPresence { user });
            }
            if any { ctx.request_repaint_after(PRESENCE_EVERY); }
        }
        changed
    }

    /// Re-reads our own phrase (another device may change it) while the Account page or menu shows it; true = a read was queued.
    pub fn read_own_status(&mut self, now: std::time::Instant) -> bool {
        // The first read does not wait for focus: the page on screen needs it to show the field.
        if !self.presence_asked || (!self.watching && self.own_status.is_some()) || !presence_due(self.presence.get(&self.user), now, OWN_STATUS_EVERY) { return false; }
        let shown = self.presence.get(&self.user).and_then(|(_, p)| *p);
        self.presence.insert(self.user.clone(), (now, shown));
        // Not seen yet: the answer after the first publish may have been too early (rate limit), ask again.
        self.op_queue.push(if self.presence_supported { OperationCommand::ReadPresence { user: self.user.clone() } } else { OperationCommand::PresenceSupport });
        true
    }

    /// Sets our phrase; empty removes it.
    pub fn set_status(&mut self, status: String) {
        self.status_failed = false;
        self.op_queue.push(OperationCommand::SetStatus { status });
    }

    fn note_status(&mut self, user: &str, status: Option<&String>) {
        match status {
            Some(s) => { self.statuses.insert(user.to_owned(), s.clone()); }
            None => { self.statuses.remove(user); }
        }
    }

    #[cfg(test)]
    pub fn sent_statuses(&self) -> Vec<String> {
        self.op_queue.iter().filter_map(|c| match c { OperationCommand::SetStatus { status } => Some(status.clone()), _ => None }).collect()
    }

    /// «Waiting for network…» while the SyncService is offline (`SyncFailed`, gated by the engine against blips); gone with `Ready`.
    pub fn offline_line(&self) -> Option<&'static str> {
        (self.sync == Some(RoomSyncStatus::SyncFailed)).then(|| matrix_desktop::i18n::t("Waiting for network…"))
    }

    /// Second line of the header of room `scope` (the main one's or a window's): who is typing, else a DM peer's «online» / «last seen»; None = nothing.
    pub fn header_status(&self, scope: &matrix_domain::RoomScope) -> Option<String> {
        let room = self.sidebar.rooms().iter().find(|r| r.scope == *scope)?;
        self.typers.line(&room.scope).or_else(|| {
            let peer = room.info.dm_user_id.as_deref()?;
            self.with_phrase(peer, self.presence.get(peer).and_then(|(_, p)| matrix_desktop::time_fmt::presence_line(*p)))
        })
    }

    /// «online · phrase»; either alone when the other is missing.
    fn with_phrase(&self, peer: &str, presence: Option<String>) -> Option<String> {
        match (presence, self.statuses.get(peer)) {
            (Some(p), Some(s)) => Some(format!("{p} · {s}")),
            (p, s) => p.or_else(|| s.cloned()),
        }
    }

    /// Shorter second line for a narrow header (the last-seen time without its words); None = no short form.
    pub fn header_status_short(&self, scope: &matrix_domain::RoomScope) -> Option<String> {
        let room = self.sidebar.rooms().iter().find(|r| r.scope == *scope)?;
        if self.typers.line(&room.scope).is_some() { return None; }
        let peer = room.info.dm_user_id.as_deref()?;
        let (_, presence) = self.presence.get(peer)?;
        self.with_phrase(peer, Some(matrix_desktop::time_fmt::presence_short(*presence)?))
    }

    /// The action worked: its own failure line goes, the line of another action stays.
    fn succeeded(&mut self, what: &str) {
        let what = i18n::t(what).split("{cause}").next().unwrap_or_default();
        if !what.is_empty() && self.room_error.as_deref().is_some_and(|line| line.starts_with(what)) { self.room_error = None; }
    }

    fn fail_with_retry(&mut self, line: String, retry: Retry) {
        self.room_retry = Some((line.clone(), retry));
        self.room_error = Some(line);
    }

    pub fn can_retry(&self) -> bool {
        self.room_retry.as_ref().is_some_and(|(line, _)| self.room_error.as_ref() == Some(line))
    }

    pub fn retry_failed(&mut self) {
        if !self.can_retry() { return; }
        self.room_error = None;
        match self.room_retry.take().map(|(_, retry)| retry) {
            Some(Retry::Mark(scope, read)) => self.room_action(scope, RoomAction::Mark(read)),
            Some(Retry::Leave(scope)) => self.leave_room(scope),
            Some(Retry::Feedback) => self.send_feedback(),
            None => {}
        }
    }

    /// The popup's Inspect goes before any command holding the slot (read marker, lookups): the menu block waits for it. The bumped command goes first in the queue.
    pub(crate) fn inspect_first(&mut self) {
        if let Some(inspect) = self.ops.take_inspection() && let Some(bumped) = self.op_pending.replace(inspect) {
            self.op_queue.insert(0, bumped);
        }
    }

    /// Hands the next command to the engine; a full route keeps it for the next turn.
    fn send_next_command(&mut self) {
        self.inspect_first();
        if matrix_desktop::hooks::menu_trace_on() && self.menu.is_some() && self.ops.details().is_none() && let Some(c) = &self.op_pending {
            // The popup waits for its Inspect while another command already took the slot this frame.
            let kind = match c { OperationCommand::Members { .. } => "members", OperationCommand::MarkRoom { .. } => "mark-read", OperationCommand::Inspect { .. } => "inspect", _ => "other" };
            matrix_desktop::menu_trace!("inspect waits: slot taken by {kind}, queue {}", self.op_queue.len());
        }
        if self.op_pending.is_none() && !self.op_queue.is_empty() {
            self.op_pending = Some(self.op_queue.remove(0));
        }
        for scope in self.ops.tick(std::time::Instant::now()) {
            self.history.activity(&scope);
        }
        if self.op_pending.is_none() {
            self.op_pending = self.ops.take_command();
        }
        if let (Some(command), Some((tx, _))) = (self.op_pending.take(), &mut self.op_route) {
            let inspect = matches!(command, OperationCommand::Inspect { .. });
            match tx.try_send(command) {
                Err(matrix_engine::TrySendError::Full(c) | matrix_engine::TrySendError::Busy(c)) => {
                    if matrix_desktop::hooks::menu_trace_on() {
                        static LAST: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
                        let kind = match &c { OperationCommand::Inspect { .. } => 1, OperationCommand::Members { .. } => 2, OperationCommand::MarkRoom { .. } => 3, _ => 4 };
                        if LAST.swap(kind, std::sync::atomic::Ordering::Relaxed) != kind { matrix_desktop::menu_trace!("command not sent, route full/busy: kind {kind} (1 inspect, 2 members, 3 mark-read, 4 other), queue {}", self.op_queue.len()); }
                    }
                    self.op_pending = Some(c)
                }
                _ => if inspect { matrix_desktop::menu_trace!("inspect sent to the engine"); },
            }
        }
    }

    /// Collects the results the engine has sent back.
    fn take_results(&mut self) -> Vec<OperationResult> {
        let mut results = Vec::new();
        if let Some((_, rx)) = &mut self.op_route {
            while let Ok(r) = rx.try_recv() {
                if let OperationResult::Inspected { details, .. } = &r { matrix_desktop::menu_trace!("inspect answered ok={}", details.is_ok()); }
                results.push(r);
            }
        }
        results
    }

    /// Tag, mode, leave and space results; `Some` (changed) when settled here.
    fn result_room_and_space(&mut self, result: &OperationResult) -> Option<bool> {
        match result {
            OperationResult::TagsEdited { result } => {
                self.sidebar.tag_done(result.clone());
                match result { Ok(()) => self.succeeded("Could not change the label"), Err(_) => self.room_error = Some(failed("Could not change the label", self.sidebar.tag_error())) }
                return Some(true);
            }
            OperationResult::NotificationModeSet { result, .. } => {
                self.sidebar.mode_done(result.clone());
                match result { Ok(()) => self.succeeded("Could not change notifications"), Err(_) => self.room_error = Some(failed("Could not change notifications", self.sidebar.mode_error())) }
                return Some(true);
            }
            OperationResult::RoomLeft { scope, result } => {
                self.left_any |= result.is_ok();
                if result.is_ok() { self.shared_cache.retain(|(sc, _), _| sc != scope); }
                self.left_open |= self.sidebar.room_left(scope, result.clone());
                match self.sidebar.leave_error(scope) {
                    Some(cause) => self.fail_with_retry(failed("Could not leave the room", Some(cause)), Retry::Leave(scope.clone())),
                    None => self.succeeded("Could not leave the room"),
                }
                return Some(true);
            }
            OperationResult::SpaceLeft { scope, result, .. } => {
                self.sidebar.space_left(scope, result.clone().map(drop));
                match self.sidebar.leave_error(scope) {
                    Some(cause) => self.room_error = Some(failed("Could not leave the space", Some(cause))),
                    None => self.succeeded("Could not leave the space"),
                }
                return Some(true);
            }
            OperationResult::SpaceDeleted { scope, result } => {
                let name = self.sidebar.spaces().find(|r| &r.scope == scope).map_or_else(String::new, |r| r.name.clone());
                self.space_deleting = false;
                // Left for good: the space drops out of the rail; otherwise it stays and the report says why.
                if result.as_ref().is_ok_and(|d| matches!(d.left, Some(Ok(_)))) { self.sidebar.space_left(scope, Ok(())); }
                self.space_report = Some((name, result.clone()));
                self.space_facts_for(scope.clone());
                return Some(true);
            }
            OperationResult::Forwarded { scope, target, results } => {
                if let Some(open) = &mut self.forward { open.done(scope, target, results); }
                return Some(true);
            }
            OperationResult::LinkSent { link, results } => {
                if let Some(open) = &mut self.forward { open.link_done(link, results); }
                return Some(true);
            }
            OperationResult::SpaceChoices { scope, result } => {
                if let (Some((asked, slot)), Ok(choices)) = (&mut self.space_choices, result) && asked == scope { *slot = Some(choices.clone()); }
                return Some(true);
            }
            OperationResult::SpaceChildren { scope, result } => {
                if let Some(v) = &mut self.space_view && &v.scope == scope { v.children = Some(result.clone().map_err(|_| ())); }
                if let (Some((asked, slot)), Ok(c)) = (&mut self.space_facts, result) && asked == scope { *slot = Some(c.clone()); }
                return Some(true);
            }
            OperationResult::SpacePlaced { result, .. } => {
                self.space_placed = Some(*result);
                return Some(true);
            }
            OperationResult::SpaceChanged { space, added, result, .. } => {
                self.space_choices = None;
                // The open space window reads its rooms again.
                if let Some(v) = &self.space_view { self.op_queue.push(OperationCommand::SpaceChildren { scope: v.scope.clone() }); }
                // From the space window's «Aggiungi (N)»: counted, the other rooms stay added.
                match result {
                    Ok(()) => self.succeeded("Could not update the space"),
                    Err(e) if !self.space_view.as_mut().is_some_and(|v| v.count_failed_add(space, *added)) => {
                        use matrix_engine::operations::OperationError as E;
                        let cause = refusal(*e).or_else(|| matches!(e, E::Unavailable | E::NotFound | E::WrongScope | E::InvalidInput).then(|| i18n::t("Space not found")));
                        self.room_error = Some(failed("Could not update the space", cause));
                    }
                    Err(_) => {}
                }
                return Some(true);
            }
            OperationResult::RoomMarked { scope, read, by_user, result } => {
                let what = if *read { "Could not mark as read" } else { "Could not mark as unread" };
                match result {
                    Ok(()) => self.succeeded(what),
                    Err(e) => {
                        // Only a network error can heal: the other errors (refused, room not joined) would be retried every 2 s for ever.
                        // shortcut: fixed delay, no backoff; upgrade if a flaky network makes the 2 s retries noisy.
                        if matches!(e, matrix_engine::operations::OperationError::Transport) && self.sidebar.selected().is_some_and(|r| &r.scope == scope) {
                            self.read_dirty = true;
                            self.read_after = Some(std::time::Instant::now() + unread::RETRY);
                        }
                        // The app's own receipt is background work: the engine logs it, the screen says nothing.
                        if *by_user { self.fail_with_retry(failed(what, refusal(*e)), Retry::Mark(scope.clone(), *read)); }
                    }
                }
                return Some(true);
            }
            _ => {}
        }
        None
    }

    /// Address results; `Some` (changed) when settled here.
    fn result_aliases(&mut self, result: &OperationResult) -> Option<bool> {
        let mut changed = false;
        if let OperationResult::Aliases { scope, result, aliases, .. } = result {
            use matrix_engine::alias::AliasOpError as E;
            let error = result.as_ref().err().map(|e| match e {
                E::AliasInUse => i18n::t("Address already in use"),
                E::Forbidden => i18n::t("Not allowed"),
                E::InvalidName => i18n::t("Invalid name"),
                _ => i18n::t("Failed"),
            });
            if let Some(p) = self.window_info(scope).filter(|p| p.aliases_requested) {
                if aliases.is_some() {
                    p.aliases = aliases.clone();
                }
                p.alias_error = error;
                changed = true;
            }
            if self.draft_scope.as_ref() == Some(scope) {
                if aliases.is_some() {
                    self.aliases = aliases.clone();
                }
                self.alias_error = error;
                changed = true;
            }
            return Some(changed);
        }
        None
    }

    /// Member rights, ban list, permissions and moderation results; `Some` (changed) when settled here.
    fn result_members_and_moderation(&mut self, result: &OperationResult) -> Option<bool> {
        let mut changed = false;
        match result {
            OperationResult::MemberRights { scope, user_id, result } => {
                // Reads run side by side: a late one of another room must not give its rights to this card.
                if self.profile_window.as_ref().or(self.draft_scope.as_ref()) == Some(scope) && self.profile.as_ref().is_some_and(|(open, _)| open == user_id) {
                    self.rights = result.clone().ok();
                    self.profile_failed |= result.is_err();
                    changed = true;
                }
                return Some(changed);
            }
            OperationResult::BannedMembers { scope, result } => {
                let windows = self.windows.iter_mut().filter_map(|(_, w)| w.info.admin.as_mut());
                for a in self.admin.iter_mut().chain(windows).filter(|a| &a.scope == scope) {
                    a.banned = result.as_ref().map(|list| list.clone()).map_err(|_| ());
                    changed = true;
                }
                return Some(changed);
            }
            OperationResult::MemberPermissions { scope, result } => {
                let windows = self.windows.iter_mut().filter_map(|(_, w)| w.info.admin.as_mut());
                for a in self.admin.iter_mut().chain(windows).filter(|a| &a.scope == scope) {
                    a.perms = result.as_ref().ok().copied().unwrap_or_default();
                    changed = true;
                }
                return Some(changed);
            }
            OperationResult::KnockRequests { scope, requests } => {
                if let Some(k) = self.knocks.as_mut().filter(|k| &k.scope == scope) {
                    if k.set(requests.clone()) {
                        let user_ids = k.unseen_users();
                        self.op_queue.push(OperationCommand::MarkKnocksSeen { scope: scope.clone(), user_ids });
                    }
                    changed = true;
                }
                return Some(changed);
            }
            OperationResult::Moderated { scope, user_id, action, result } => {
                if result.is_err() && let Some(k) = self.knocks.as_mut().filter(|k| &k.scope == scope) {
                    k.failed(user_id);
                }
                if let Some(a) = &mut self.admin && &a.scope == scope && a.done(user_id, action, result.is_ok()) {
                    if let Some(list) = self.members.as_mut().filter(|l| &l.scope == scope) { list.retain(|m| &m.user_id != user_id); }
                    if let Some(list) = self.space_view.as_mut().filter(|v| &v.scope == scope).and_then(|v| v.members.as_mut()) { list.retain(|m| &m.user_id != user_id); }
                }
                if let Some(p) = self.window_info(scope)
                    && let Some(a) = &mut p.admin && a.done(user_id, action, result.is_ok())
                    && let Some(list) = &mut p.members
                {
                    list.retain(|m| &m.user_id != user_id);
                }
                self.moderation_failed = result.is_err();
                // A new admin: the space is no longer «last admin», «Esci dallo spazio» follows the new facts.
                if result.is_ok() && matches!(action, matrix_engine::operations::Moderation::SetPower(_)) && self.space_facts.as_ref().is_some_and(|(s, _)| s == scope) {
                    self.space_facts_for(scope.clone());
                }
                let open = self.profile.as_ref().is_some_and(|(open, _)| open == user_id);
                self.moderating &= !open;
                if result.is_ok() && open {
                    if let matrix_engine::operations::Moderation::SetPower(level) = action {
                        // The engine reads the local store, which follows with the next sync: the new role is shown at once and read again then.
                        let role = matrix_domain::role::MemberRole::from_power_level(*level);
                        if let Some(r) = &mut self.rights {
                            r.role = role;
                        }
                        let activity = self.member_activity(scope);
                        if let Some(list) = self.members.as_mut().filter(|l| &l.scope == scope) { list.set_role(user_id, role, &activity); }
                        if let Some(list) = self.window_info(scope).and_then(|p| p.members.as_mut()) { list.set_role(user_id, role, &activity); }
                        self.roles_stale = Some(scope.clone());
                    } else {
                        // A kicked member is gone: the list is read again.
                        self.profile = None;
                        self.members_requested = None;
                        if let Some(p) = self.window_info(scope) { p.members_requested = None; }
                    }
                }
                changed = true;
                return Some(changed);
            }
            _ => {}
        }
        None
    }

    /// Room edit result; `Some` (changed) when settled here.
    fn result_room_edited(&mut self, result: &OperationResult) -> Option<bool> {
        if let OperationResult::RoomEdited { result } = result {
            if self.edit.as_mut().is_some_and(|e| e.settled(result.is_ok())) {
                self.edit = None;
            }
            return Some(true);
        }
        None
    }

    /// Access rule results for the «Modifica stanza» form; `Some` (changed) when settled here.
    fn result_access(&mut self, result: &OperationResult) -> Option<bool> {
        let OperationResult::Access { scope, result } = result else { return None };
        let Some(e) = self.edit.as_mut().filter(|e| &e.scope == scope) else { return Some(false) };
        match result {
            Ok(_) | Err(_) if e.busy => {
                if e.settled(result.is_ok()) {
                    self.edit = None;
                }
            }
            Ok(info) => {
                // The first answer fills the picker; later ones must not undo a pick.
                if e.access.is_none() {
                    e.join = info.current.clone();
                }
                e.access = Some(info.clone());
            }
            Err(_) => {}
        }
        Some(true)
    }

    /// Public-directory listing results for the «Modifica stanza» form; `Some` (changed) when settled here.
    fn result_visibility(&mut self, result: &OperationResult) -> Option<bool> {
        let OperationResult::Visibility { scope, result } = result else { return None };
        let Some(e) = self.edit.as_mut().filter(|e| &e.scope == scope) else { return Some(false) };
        // A refused change keeps the switch as the server last showed it and reports through the form's «Failed» line.
        match (result, e.listing) {
            (Err(_), true) => e.failed = true,
            _ => e.visibility = Some(result.clone()),
        }
        e.listing = false;
        Some(true)
    }

    /// Sticker results; `Some` (changed) when settled here.
    fn result_stickers(&mut self, result: &OperationResult) -> Option<bool> {
        match result {
            OperationResult::StickerPacks { scope, result } => {
                // A failed read leaves the packs already on screen.
                if self.draft_scope.as_ref() == Some(scope) && (result.is_ok() || !matches!(self.stickers.packs, Some(Ok(_)))) {
                    self.stickers.packs = Some(result.clone().map_err(|_| ()));
                }
                return Some(true);
            }
            OperationResult::RoomPacks { scope, result } => {
                self.stickers.room_packs_answer(scope, result, std::time::Instant::now());
                return Some(true);
            }
            OperationResult::PackPreview { room, result } => {
                self.stickers.previewed(room, result);
                return Some(true);
            }
            OperationResult::Pinned { scope, entries, may_pin } => {
                if self.draft_scope.as_ref() == Some(scope) {
                    self.pins.set(entries.iter().cloned());
                    self.pins_may = *may_pin;
                    self.pins_open &= self.pins.count() > 0;
                }
                return Some(true);
            }
            OperationResult::ThreadList { scope, list } => {
                if self.draft_scope.as_ref() == Some(scope) {
                    let mut list = list.clone();
                    // A new read that failed brings no rows: the last known ones stay.
                    if list.failed && list.threads.is_empty() {
                        list.threads = std::mem::take(&mut self.threads.threads);
                    }
                    (self.threads, self.threads_wait) = (list, None);
                }
                return Some(true);
            }
            OperationResult::PinSet { result, .. } => {
                // The list itself follows the SDK cache; only a failure needs a word.
                match result {
                    Ok(()) => self.succeeded("Could not change the pinned message"),
                    Err(e) => self.room_error = Some(failed("Could not change the pinned message", refusal(*e))),
                }
                return Some(true);
            }
            OperationResult::StickerEdited { result } => {
                if let Some(line) = self.stickers.edited(result) {
                    self.notice = Some(line.to_owned());
                }
                return Some(true);
            }
            OperationResult::LastPlace(fix, zoom) => {
                self.last_place.get_or_insert((*fix, *zoom)); // a place sent in this run is newer
                return Some(false);
            }
            OperationResult::LocationSent { result, .. } => {
                self.location_pending = false;
                if result.is_err() { self.room_error = Some(i18n::t("Location not sent").into()); } else { self.succeeded("Location not sent"); }
                return Some(true);
            }
            OperationResult::LiveShares { scope, can_share, own, shares } => {
                if self.live.observed.as_ref() == Some(scope) {
                    self.live.set(*can_share, own.clone(), shares.clone());
                }
                return Some(true);
            }
            OperationResult::LiveStarted { result, .. } => {
                if result.is_err() {
                    self.live.mine = None;
                    self.room_error = Some(i18n::t("Live location not started").into());
                } else {
                    self.succeeded("Live location not started");
                }
                return Some(true);
            }
            OperationResult::LiveStopped { result, .. } => {
                self.live.stopping = false;
                // The user asked to stop: the readings end either way; the bar (from `rows`) keeps «Stop» for a failed one.
                self.live.mine = None;
                match result {
                    Ok(()) => self.succeeded("Live location not stopped: {cause}"),
                    // The engine has stopped sending; «Stop» stays on the bar to end the share in the room again.
                    Err(e) => {
                        let cause = i18n::t(if *e == matrix_engine::operations::OperationError::Forbidden { "Not allowed by the server" } else { "Operation failed, try again" });
                        self.room_error = Some(i18n::t("Live location not stopped: {cause}").replace("{cause}", cause));
                    }
                }
                return Some(true);
            }
            _ => {}
        }
        None
    }

    /// User and room search, creation, profile, ignore and join results; `Some` (changed) when settled here.
    fn result_searches_and_joins(&mut self, result: &OperationResult) -> Option<bool> {
        let mut changed = false;
        match result {
            OperationResult::UserSearch { state, .. } => {
                if accept_user_answer(&mut self.users_gate, state) {
                    self.users = state.clone();
                    changed = true;
                }
                return Some(changed);
            }
            OperationResult::RoomSearch { state } => {
                if accept_room_answer(state.term(), &self.explore.as_ref().map_or_else(|| self.new_term.clone(), |e| e.request().map(|r| r.0).unwrap_or_default())) {
                    self.public_rooms = state.clone();
                    changed = true;
                }
                return Some(changed);
            }
            OperationResult::SpaceCreated { result } => {
                self.new_busy = false;
                match result {
                    // shortcut: the notices (not listed, picture refused) are not shown, add a line when someone misses them.
                    Ok(created) => {
                        self.pending_space = Some(created.scope.clone());
                        self.new_open = false;
                    }
                    Err(_) => self.new_failed = true,
                }
                return Some(true);
            }
            OperationResult::RoomStarted { result } => {
                self.new_busy = false;
                match result {
                    Ok(scope) => {
                        if std::mem::take(&mut self.feedback_pending) {
                            self.succeeded("Could not send feedback");
                            self.attach_log(scope);
                            // A line the user already typed there is theirs: keep it.
                            let slot = if self.draft_scope.as_ref() == Some(scope) { &mut self.draft } else { self.drafts.entry(scope.clone()).or_default() };
                            if slot.is_empty() {
                                *slot = format!("{}\n\n", matrix_desktop::feedback::diagnostic());
                                self.feedback_focus = Some(scope.clone());
                            }
                        }
                        self.pending_select = Some(scope.clone());
                        self.new_open = false;
                        self.new_failed = false;
                    }
                    Err(e) if std::mem::take(&mut self.feedback_pending) => {
                        use matrix_engine::operations::OperationError as E;
                        let cause = refusal(*e).or_else(|| matches!(e, E::Unavailable | E::WrongScope | E::InvalidInput).then(|| i18n::t("Feedback address not found")));
                        self.fail_with_retry(failed("Could not send feedback", cause), Retry::Feedback);
                    }
                    Err(e) => {
                        use matrix_engine::operations::OperationError as E;
                        self.new_failed = true;
                        self.new_error = match e { E::Unavailable | E::WrongScope | E::InvalidInput => "User not found", e => matrix_engine::operations::space_error_line(*e) };
                    }
                }
                return Some(true);
            }
            OperationResult::Profile { user_id, result } => {
                if let Some((open, p)) = &mut self.profile
                    && open == user_id
                {
                    match result {
                        Ok(new) => {
                            // A server without a name or picture for them keeps the ones of the room.
                            if new.name != new.user_id { p.name.clone_from(&new.name); }
                            if new.avatar.is_some() { p.avatar.clone_from(&new.avatar); }
                        }
                        Err(_) => self.profile_failed = true,
                    }
                    changed = true;
                }
                return Some(changed);
            }
            OperationResult::Identity { user_id, verified } => {
                if let Some((open, p)) = &mut self.profile
                    && open == user_id
                {
                    p.verified = *verified;
                    changed = true;
                }
                return Some(changed);
            }
            OperationResult::Ignored { user_id, ignore, result: Ok(_) } => {
                if let Some((open, p)) = &mut self.profile
                    && open == user_id
                {
                    p.ignored = Some(*ignore);
                    changed = true;
                }
                return Some(changed);
            }
            // The ignore list could not be read or written.
            OperationResult::Ignored { user_id, .. } => {
                if self.profile.as_ref().is_some_and(|(open, _)| open == user_id) {
                    self.profile_failed = true;
                    changed = true;
                }
                return Some(changed);
            }
            OperationResult::RoomVersionAdvice { result } => {
                self.recommended_version = result.clone().ok();
                self.version_asked &= result.is_ok();
                return Some(true);
            }
            OperationResult::RoomUpgraded { result } => {
                match result {
                    Ok(scope) => {
                        // Asked from a separate window: the main one stays on its room.
                        if !self.upgrade.take().is_some_and(|d| d.in_window) { self.pending_select = Some(scope.clone()); }
                        self.notice = Some(i18n::t("Room upgraded").to_owned());
                    }
                    Err(e) => {
                        if let Some(d) = &mut self.upgrade {
                            (d.busy, d.error) = (false, Some(i18n::t(matrix_engine::operations::upgrade_error_line(*e))));
                        }
                    }
                }
                return Some(true);
            }
            OperationResult::Reported { result } => {
                match result {
                    Ok(true) => (self.report, self.notice) = (None, Some(i18n::t("Report sent").to_owned())),
                    Ok(false) => (self.report, self.notice) = (None, Some(i18n::t("Report sent, user not ignored").to_owned())),
                    Err(e) => {
                        if let Some(d) = &mut self.report {
                            (d.busy, d.error) = (false, Some(i18n::t(matrix_engine::operations::report_error_line(*e))));
                        }
                    }
                }
                return Some(true);
            }
            OperationResult::InviteAnswered { scope, result, .. } => {
                self.sidebar.invite_answered(scope, result.is_ok());
                return Some(true);
            }
            OperationResult::Knocked { target, result } => {
                if *result == Err(matrix_engine::operations::OperationError::Forbidden) {
                    self.knock_rooms.remove(target); // the rule changed since it was read
                }
                let online = self.sync != Some(RoomSyncStatus::SyncFailed);
                if let Some(join) = self.joins.get_mut(target) {
                    join.knocked(result.clone(), online);
                }
                return Some(true);
            }
            OperationResult::RoomPreview { target, result } => {
                // The click that asked is waiting: a room that takes requests stops at its button, any other is joined now.
                // An error is not an answer: it is not remembered, the address is asked again next time.
                let knock = matches!(result, Ok(true));
                if let Ok(k) = result {
                    self.knock_rooms.insert(target.clone(), *k);
                }
                if let Some(join) = self.joins.get_mut(target) {
                    *join = crate::join::JoinState::Idle;
                }
                if !knock {
                    self.start_join(target.clone(), Vec::new(), false);
                }
                return Some(true);
            }
            OperationResult::KnockDeclined { .. } => {
                self.room_error = Some(i18n::t("Request declined").to_owned());
                return Some(true);
            }
            OperationResult::Join { target, phase } => {
                if *phase == matrix_engine::join::JoinPhase::Refused(matrix_engine::operations::OperationError::Forbidden) {
                    self.knock_rooms.remove(target);
                }
                // shortcut: «offline» is read from our own sync being down, use a system network probe if the two get confused.
                let online = self.sync != Some(RoomSyncStatus::SyncFailed);
                if let Some(join) = self.joins.get_mut(target) {
                    join.apply(phase.clone(), online);
                    if let crate::join::JoinState::Joined(scope) = join {
                        if self.follow_join.as_deref() == Some(target.as_str()) {
                            self.pending_select = Some(scope.clone());
                            self.follow_join = None;
                        }
                        // Opened only for a user still waiting in the window that asked for it.
                        if self.quick_open || self.new_open || self.explore.is_some() {
                            self.pending_select = Some(scope.clone());
                            (self.quick_open, self.new_open) = (false, false);
                            self.close_explore();
                        }
                        self.joins.remove(target);
                    }
                }
                return Some(true);
            }
            _ => {}
        }
        None
    }

    /// Applies one engine result to the UI state; `true` when something on screen changed.
    fn handle_result(&mut self, result: OperationResult) -> bool {
        if let OperationResult::EventJson { request, json, .. } = result {
            if request == self.json_request {
                self.json_copy = json;
            }
            return true; // a repaint, so the next poll copies it
        }
        if let OperationResult::RoomCache { scope, cache } = result {
            if let Some(slot) = self.window_info(&scope).and_then(|p| p.room_cache.as_mut()) {
                *slot = cache.clone();
            }
            if self.developer && let Some(slot) = self.room_cache.as_mut().filter(|(s, _)| *s == scope) {
                slot.1 = cache;
            }
            return true;
        }
        // Before the profile card below, which takes some of the same answers.
        self.ignored.answer(&result);
        if matches!(result, OperationResult::IgnoredUsers { .. }) {
            return true;
        }
        if let Some(changed) = self.result_room_and_space(&result) {
            return changed;
        }
        if let Some(changed) = self.result_aliases(&result) {
            return changed;
        }
        if let Some(changed) = self.result_access(&result) {
            return changed;
        }
        if let Some(changed) = self.result_visibility(&result) {
            return changed;
        }
        if let Some(changed) = self.result_members_and_moderation(&result) {
            return changed;
        }
        if let Some(changed) = self.result_room_edited(&result) {
            return changed;
        }
        let mut changed = false;
        let result = match self.date_result(result) {
            Ok(changed) => return changed,
            Err(other) => other,
        };
        if let OperationResult::Thread { tag, root, result } = result {
            if let Some(th) = &mut self.thread
                && th.root == root
                && th.views.accepts(&tag)
            {
                match &self.draft_scope {
                    Some(scope) => th.page(scope, result),
                    None => { th.failed = true; th.growing = None; th.pending = None; }
                }
                changed = true;
            }
            return changed;
        }
        if let OperationResult::EventChecked { scope, event_id, exists, thread_root, instead } = &result {
            if self.tap_event_checked(scope, event_id, *exists, thread_root.as_deref(), instead.as_ref()) {
                return true;
            }
            if self.link_check.as_ref().is_some_and(|(s, e)| s == scope && e.as_str() == event_id) {
                match instead {
                    // Not a row of the chat: nothing to jump to, the room opens.
                    Some(None) => {
                        (self.link_check, self.link_jump, self.link_started) = (None, None, None);
                        self.open_room(scope);
                    }
                    other => {
                        if let Some(Some(about)) = other {
                            self.link_check = Some((scope.clone(), EventId::new(about.as_str())));
                            self.link_jump = Some(EventId::new(about.as_str()));
                        }
                        self.link_event_checked(scope, *exists);
                    }
                }
                return true;
            }
            return false;
        }
        if let OperationResult::PollVotes { event_id, votes, .. } = result {
            let Some(screen) = self.poll_votes.as_mut().filter(|s| s.event.as_str() == event_id) else { return false };
            match votes {
                Some(v) => screen.votes = Some(v),
                None => self.poll_votes = None, // the poll is not there any more
            }
            return true;
        }
        if let OperationResult::PresenceRead { user, presence, status, ok } = &result {
            self.presence.insert(user.clone(), (std::time::Instant::now(), *presence));
            self.note_status(user, status.as_ref());
            // A failed read must not pass for «ours was removed».
            if *user == self.user && *ok {
                self.own_status = Some(status.clone());
            }
            return true;
        }
        if let OperationResult::PresenceSupport { supported } = result {
            if supported && !self.presence_supported {
                // Read our phrase at once.
                self.presence.remove(&self.user);
            }
            self.presence_supported = supported;
            return true;
        }
        if let OperationResult::StatusSet { status, ok } = &result {
            self.status_failed = !ok;
            if *ok {
                let user = self.user.clone();
                self.note_status(&user, status.as_ref());
                self.own_status = Some(status.clone());
                // A set delayed by the server's limit must not be read back stale at once.
                let shown = self.presence.get(&user).and_then(|(_, p)| *p);
                self.presence.insert(user, (std::time::Instant::now(), shown));
                if !self.profile_busy && self.profile_saved.is_none() {
                    self.profile_saved = Some(Ok(()));
                }
            }
            return true;
        }
        if let OperationResult::ReadMarkers { scope, markers } = result {
            self.unread_markers(&scope, markers);
            changed = true;
            return changed;
        }
        if let OperationResult::ThreadCount { scope, root, count } = &result {
            if self.draft_scope.as_ref() == Some(scope) {
                self.history.note_thread_count(root, *count);
                changed |= self.messages.as_mut().is_some_and(|m| m.set_thread_count(root, *count));
            }
            for (s, w) in self.windows.iter_mut() {
                if s == scope {
                    w.history.note_thread_count(root, *count);
                    changed |= w.messages.as_mut().is_some_and(|m| m.set_thread_count(root, *count));
                }
            }
            return changed;
        }
        if let OperationResult::ThreadFollow { root, following, .. } = &result {
            if let Some(th) = &mut self.thread && th.root == *root { th.following = *following; }
            return true;
        }
        if let OperationResult::ThreadRead { tag, root, target, result } = &result {
            if let Some(th) = &mut self.thread && th.root == *root && th.read_views.accepts(tag) {
                th.read_pending = false;
                if matches!(result, Ok(true)) { th.read_target = Some(target.clone()); }
            }
            // The summary's badge in the room timeline drops at once; the engine recomputes it on the next refresh.
            if matches!(result, Ok(true)) && let Some(m) = &mut self.messages && m.clear_thread_unread(root) { changed = true; }
            return changed;
        }
        if let Some(changed) = self.result_stickers(&result) {
            return changed;
        }
        if matches!(result, OperationResult::ThreadSent { .. }) {
            if let Some(th) = &mut self.thread { th.next_read = std::time::Instant::now(); }
            return changed;
        }
        if let Some(changed) = self.result_searches_and_joins(&result) {
            return changed;
        }
        if let OperationResult::AllMessageSearch { state } = result {
            use matrix_engine::operations::MessageSearchState as S;
            let term = match &state {
                S::Idle => None,
                S::Searching { term } | S::Results { term, .. } | S::NoResults { term, .. } | S::Error { term } => Some(term.as_str()),
            };
            if term.is_none_or(|t| t == self.all_term()) {
                self.all_search = state;
                changed = true;
            }
            return changed;
        }
        if let OperationResult::SharedMedia { scope, tab, state } = result {
            let asked = state.jump.as_ref().map(|j| j.before_ms);
            if let Some(shared) = self.shared.as_mut().filter(|s| s.scope == scope && s.tab.list() == tab && s.jump == asked) {
                // A list opened on a date is the engine's whole, and is not what the next opening shows.
                if asked.is_some() {
                    shared.set(state);
                    shared.drop_gone(|id| self.media.gone(id));
                    return true;
                }
                let ok = matches!(state.more, MoreHits::Available | MoreHits::None);
                let next = state.next.clone();
                shared.refresh(state);
                shared.drop_gone(|id| self.media.gone(id));
                // A failed refresh is not kept: the next opening starts from the list, not from «Retry».
                self.shared_tick += 1;
                let held = self.shared_cache.entry((scope, tab)).or_default();
                held.used = self.shared_tick;
                // Only a read that found something (or reached the room's start) says where the older history goes on.
                if ok { (held.state.next, held.live) = (next, true); }
                held.state.more = match shared.more { MoreHits::Failed => MoreHits::Available, MoreHits::Loading if !ok => held.state.more, m => m };
                held.state.items.clone_from(&shared.items);
                if self.shared_cache.len() > SHARED_CACHE_CAP && let Some(old) = self.shared_cache.iter().min_by_key(|(_, h)| h.used).map(|(k, _)| k.clone()) { self.shared_cache.remove(&old); }
                changed = true;
            }
            return changed;
        }
        #[cfg(feature = "stt-whisper")]
        if let OperationResult::TranscriptInvalidated { ref scope, ref events } = result {
            match scope {
                None => self.clear_transcripts(),
                Some(scope) => {
                    let (account, room) = (scope.account_id.as_u64(), scope.room_id.as_str());
                    if events.is_empty() { self.transcripts.invalidate_room(account, room); } else { for event in events { self.transcripts.invalidate(account, room, event); } }
                    // The view and the job in flight go with the cache: no late answer comes back.
                    self.speech_run.forget(&mut self.speech, account, Some(room), events);
                    #[cfg(feature = "mt-local")]
                    self.translate.forget(account, Some(room), events);
                }
            }
            return true;
        }
        if let OperationResult::SharedMediaLive { scope, live } = result {
            self.shared_live(&scope, &live);
            return true;
        }
        if let OperationResult::MessageSearch { scope, state } = result {
            let matches_term = match &state {
                matrix_engine::operations::MessageSearchState::Idle => self.search_term.trim().len() < matrix_engine::message_match::MIN_CHARS,
                matrix_engine::operations::MessageSearchState::Searching { term } | matrix_engine::operations::MessageSearchState::Results { term, .. } | matrix_engine::operations::MessageSearchState::NoResults { term, .. } | matrix_engine::operations::MessageSearchState::Error { term } => term == self.search_term.trim(),
            };
            if self.search_open && matches_term && self.draft_scope.as_ref() == Some(&scope) {
                self.search = state;
                changed = true;
            }
            return changed;
        }
        if let OperationResult::Members { scope, members, upload_limit, partial } = result {
            let activity = self.member_activity(&scope);
            let mark = self.timeline_mark(&scope);
            let me = self.user.clone();
            let listed = |rows| {
                let mut list = crate::members::MemberList::new(scope.clone(), rows, &me, &activity, mark);
                list.partial = partial;
                list
            };
            let mut window = false;
            if let Some(p) = self.window_info(&scope).filter(|p| p.members_requested.is_some()) {
                window = true;
                p.members_failed = members.is_err();
                crate::members::receive(&mut p.members, members.clone().map(listed).map_err(drop));
            }
            // An answer for a room already left is dropped.
            if self.draft_scope.as_ref() == Some(&scope) {
                // The early, local answer has not asked for the limit.
                if partial.is_none() {
                    self.upload_limit = upload_limit;
                    crate::pick::UPLOAD_LIMIT.store(upload_limit.unwrap_or(50 << 20), std::sync::atomic::Ordering::Relaxed);
                }
                self.members_failed = members.is_err();
                crate::members::receive(&mut self.members, members.map(listed).map_err(drop));
                changed = true;
            } else if let Some(v) = &mut self.space_view && v.scope == scope {
                // A space has no info panel to show the error in: an empty list carries it and «Retry».
                if members.is_err() && v.members.is_none() {
                    v.members = Some(listed(Vec::new()));
                }
                crate::members::receive(&mut v.members, members.map(listed).map_err(drop));
                changed = true;
            }
            return changed || window;
        }
        let done = matches!(&result, OperationResult::Applied { result: Ok(_), .. });
        if let OperationResult::Applied { request, .. } = &result
            && done
        {
            self.history.activity(&request.scope);
        }
        self.ops.apply(result) | done
    }

    /// Moves the space `scope` from the space `from` under `to`, before `before`; the answer lands in `space_placed`.
    pub fn place_space(&mut self, scope: matrix_domain::RoomScope, from: Option<matrix_domain::RoomScope>, to: Option<matrix_domain::RoomScope>, before: Option<matrix_domain::RoomScope>) {
        self.op_queue.push(OperationCommand::PlaceInSpace { scope, from, to, before });
    }

    /// Whether the chat menu of `room` offers to bring its translation bar back.
    pub fn translation_hidden(&self, _room: &str) -> bool {
        #[cfg(feature = "mt-local")]
        return self.translate.is_hidden(_room);
        #[cfg(not(feature = "mt-local"))]
        false
    }

    pub fn room_action(&mut self, scope: matrix_domain::RoomScope, action: RoomAction) {
        self.room_error = None;
        let command = match action {
            RoomAction::Mark(read) => Some(OperationCommand::MarkRoom { scope, read, public: self.reading.2, main_only: false }),
            RoomAction::Tag(tag) => self.sidebar.toggle_tag(&scope, tag).map(OperationCommand::EditTags),
            RoomAction::Mode(mode) => self.sidebar.set_mode(&scope, mode).then_some(OperationCommand::SetNotificationMode { scope, mode }),
            RoomAction::Leave => { self.leave_ask = Some(scope); None }
            RoomAction::Spaces => { self.space_choices = Some((scope.clone(), None)); Some(OperationCommand::SpaceChoices { scope }) }
            RoomAction::AddTo(space) => Some(OperationCommand::AddToSpace { scope, space }),
            RoomAction::RemoveFrom(space) => Some(OperationCommand::RemoveFromSpace { scope, space }),
            RoomAction::OpenWindow => { self.open_window(scope); None }
            RoomAction::Media => { self.open_room_media(scope); None }
            RoomAction::ShowTranslationBar => {
                #[cfg(feature = "mt-local")]
                self.translate.ask_show_again(scope);
                None
            }
        };
        if let Some(command) = command { self.op_queue.push(command); }
    }

    /// The main window's «Media, files and links» from a room menu; the room may not be the open one yet.
    fn open_room_media(&mut self, scope: matrix_domain::RoomScope) {
        let info_was_open = self.info_open && !self.direct_gallery(false);
        if !self.open_room(&scope) { return; }
        // Switched now: the room change closes the gallery of the room left, it must not close this one.
        if self.draft_scope.as_ref() != Some(&scope) { self.drive_history(); }
        (self.opened, self.info_open, self.search_open, self.profile, self.chat_profile) = (true, true, false, None, None);
        self.open_shared_direct(scope, false, info_was_open);
    }

    /// «Send feedback»: opens the DM with the feedback user (the SDK reuses or creates it), diagnostic line in its composer.
    pub fn send_feedback(&mut self) {
        self.room_error = None;
        self.feedback_focus = None;
        self.feedback_pending = true;
        self.op_queue.push(OperationCommand::StartDm { user_id: matrix_desktop::feedback::target() });
    }

    /// The filtered log joins the feedback room's pending files; the user reads it, removes it or sends it. None when there is no log or it exceeds the upload limit.
    fn attach_log(&mut self, scope: &matrix_domain::RoomScope) {
        const NAME: &str = "gnobbi-log.txt";
        let Some(data) = matrix_desktop::error_log::read_log().map(String::into_bytes) else { return };
        if data.len() as u64 > self.upload_limit.unwrap_or(50 << 20) { return; }
        if self.draft_scope.as_ref() == Some(scope) {
            if !self.attachment.as_ref().is_some_and(|p| p.items.iter().any(|i| i.name == NAME)) { self.add_attachment(&Target::Room, NAME.into(), data); }
        } else if !self.shelf.has(scope, NAME) {
            self.shelf.add(scope.clone(), NAME.into(), data);
        }
    }

    pub fn focus_feedback_composer(&mut self, ctx: &egui::Context) {
        if self.feedback_focus.is_some() && self.feedback_focus == self.draft_scope {
            self.feedback_focus = None;
            let id = egui::Id::new("composer-text");
            let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(self.draft.chars().count()))));
            state.store(ctx, id);
            ctx.memory_mut(|m| m.request_focus(id));
        }
    }

    pub fn start_dm(&mut self, user_id: String) {
        // One DM request at a time: a second click before the answer would race the first and create another room.
        if self.new_busy { return; }
        self.new_busy = true;
        self.new_failed = false;
        self.new_error = "";
        self.op_queue.push(OperationCommand::StartDm { user_id });
    }

    pub fn create_room(&mut self, name: String, topic: String, public: bool) {
        self.new_failed = false;
        self.new_error = "";
        let topic = Some(topic.trim().to_owned()).filter(|t| !t.is_empty());
        self.op_queue.push(OperationCommand::CreateRoom { name: name.trim().to_owned(), topic, public });
    }

    pub fn create_space(&mut self, name: &str, public: bool, avatar: Option<matrix_engine::operations::SpaceAvatar>) {
        self.new_failed = false;
        self.new_error = "";
        self.new_busy = true;
        self.op_queue.push(OperationCommand::CreateSpace { name: name.trim().to_owned(), topic: None, public, avatar });
    }

    /// A public directory hit has no `via` of its own; its room ID and alias identify candidates.
    pub fn join_public(&mut self, room: &matrix_engine::operations::DirectoryRoom) {
        self.start_join(room.room_id.clone(), room.join_via(&[]), true);
    }

    pub fn open_explore(&mut self) {
        self.public_rooms = matrix_engine::search::SearchState::Idle;
        let home = self.verification.as_ref().and_then(|v| v.profile()).and_then(|(id, _)| matrix_engine::signin::server_of_id(id)).unwrap_or_default();
        self.explore = Some(crate::explore::Explore::new(home, self.catalog_id.map(|id| id.as_u64())));
    }

    pub fn more_rooms(&mut self) {
        self.op_queue.push(OperationCommand::MoreRooms);
    }

    pub fn close_explore(&mut self) {
        self.explore = None;
        self.public_rooms = matrix_engine::search::SearchState::Idle;
    }

    /// The typed address: the room's rule is looked up first, then it is joined, or (a room that takes
    /// requests, asked again with the same address) the request goes out with its reason.
    pub fn join(&mut self, target: &str, reason: &str) {
        let target = target.trim().to_owned();
        match self.knock_rooms.get(&target) {
            Some(true) => self.start_knock(target, Vec::new(), reason),
            Some(false) => self.start_join(target, Vec::new(), false),
            None => {
                if self.joins.entry(target.clone()).or_default().start() {
                    self.op_queue.push(OperationCommand::PreviewRoom { target, via: Vec::new() });
                }
            }
        }
    }

    /// A directory row of a room that takes requests.
    pub fn knock_public(&mut self, room: &matrix_engine::operations::DirectoryRoom, reason: &str) {
        self.sidebar.name_request(&room.room_id, &room.name);
        self.start_knock(room.room_id.clone(), room.join_via(&[]), reason);
    }

    fn start_knock(&mut self, target: String, via: Vec<String>, reason: &str) {
        self.new_failed = false;
        let join = self.joins.entry(target.clone()).or_default();
        if join.start() {
            *join = crate::join::JoinState::Knocking;
            self.op_queue.push(OperationCommand::Knock { target, via, reason: Some(reason.trim().to_owned()).filter(|r| !r.is_empty()) });
        }
    }

    /// «Vai alla nuova stanza» / «Messaggi precedenti»: opens the room, joining it first when the user is not in it.
    pub fn open_chain_room(&mut self, id: &str) {
        match self.sidebar.rooms().iter().find(|r| r.scope.room_id.as_str() == id && !r.info.pending()) {
            Some(room) => self.pending_select = Some(room.scope.clone()),
            None => {
                self.follow_join = Some(id.to_owned());
                let known: matrix_desktop::room_chain::Known = self.sidebar.rooms().iter().map(|r| (r.scope.room_id.as_str(), &r.info)).collect();
                let via = matrix_desktop::room_chain::join_via(&known, id);
                self.start_join(id.to_owned(), via, false);
            }
        }
    }

    /// Nothing is sent while a join of the same target is running.
    fn start_join(&mut self, target: String, via: Vec<String>, from_directory: bool) {
        self.new_failed = false;
        if self.joins.entry(target.clone()).or_default().start() {
            self.op_queue.push(OperationCommand::JoinRoom { target, via, from_directory });
        }
    }

    /// One click answers; nothing is sent while an answer to the same invitation is running.
    pub fn answer_invite(&mut self, scope: matrix_domain::RoomScope, accept: bool) {
        if !accept {
            self.sidebar.answer_invite(&scope, false); // the list's two-click reject: the screen's button is the deliberate one
        }
        if let Some(accept) = self.sidebar.answer_invite(&scope, accept) {
            self.op_queue.push(OperationCommand::AnswerInvite { scope, accept });
        }
    }

    /// The term the messages of every room are searched for: the field's, or the shown account's one while parked.
    pub fn all_term(&self) -> &str {
        self.search_from.as_deref().unwrap_or(&self.query).trim()
    }

    /// The failed search under the room list's field again: the engine ignores the term it already has, so it is cleared first.
    pub fn retry_all_messages(&mut self) {
        use matrix_engine::operations::MessageSearchState as S;
        let term = self.all_term().to_owned();
        if matches!(&self.all_search, S::Error { term: t } if *t == term) {
            self.all_search = S::Searching { term: term.clone() };
            self.op_queue.extend([OperationCommand::SearchAllMessages { term: String::new() }, OperationCommand::SearchAllMessages { term }]);
        }
    }

    /// The next page of the messages under the room list's field.
    pub fn more_all_messages(&mut self) {
        use matrix_engine::operations::{MessageSearchState as S, MoreHits};
        let wanted = self.all_term().to_owned();
        if let S::Results { term, more: more @ (MoreHits::Available | MoreHits::Failed), .. } = &mut self.all_search
            && *term == wanted
        {
            *more = MoreHits::Loading;
            self.op_queue.push(OperationCommand::MoreAllMessages);
        }
    }

    /// Opens the room of a message found by the room list's search on that message (as a reply's jump does).
    /// The room may be hidden by the field's own filter: it is opened anyway. False when the room is gone.
    pub fn open_message_hit(&mut self, hit: &matrix_engine::operations::MessageHit) -> bool {
        let Some(scope) = self.sidebar.rooms().iter().find(|r| r.scope.room_id.as_str() == hit.room_id && !r.info.pending()).map(|r| r.scope.clone()) else {
            return false;
        };
        self.jump_term = hit.matches.first().and_then(|r| hit.excerpt.get(r.clone())).map(str::to_owned);
        let jump = (EventId::new(hit.thread_root.as_deref().unwrap_or(&hit.event_id)), hit.thread_root.is_some());
        self.jump_in_room(scope, jump);
        true
    }

    /// A result of the open room's own search: the same jump as the room list's search. A single column shows the chat, not the search panel over it.
    pub fn open_room_search_hit(&mut self, hit: &matrix_engine::operations::MessageHit, one_column: bool) -> bool {
        let found = self.open_message_hit(hit);
        if found && one_column { self.search_open = false; }
        found
    }

    /// A link to an event: one SDK fetch of it first (an event that is not there opens nothing), then the jump.
    pub fn open_link_event(&mut self, scope: matrix_domain::RoomScope, event: &str) {
        self.jump_term = None;
        self.link_jump = Some(EventId::new(event));
        self.link_started = Some(std::time::Instant::now());
        self.link_check = Some((scope.clone(), EventId::new(event)));
        self.op_queue.push(OperationCommand::EventExists { scope, event_id: event.to_owned() });
        self.notice = None;
    }

    /// The SDK's answer on the event of a link: jump to it, or open the room with the one-line error.
    fn link_event_checked(&mut self, scope: &matrix_domain::RoomScope, exists: bool) {
        let Some((_, event)) = self.link_check.take() else { return };
        if exists {
            self.jump_in_room(scope.clone(), (event, false));
        } else {
            (self.link_jump, self.link_started) = (None, None);
            self.open_room(scope);
            self.notice = Some(i18n::t("Message not found or inaccessible").to_owned());
        }
    }

    fn jump_in_room(&mut self, scope: matrix_domain::RoomScope, jump: (EventId, bool)) {
        let already_open = self.sidebar.selected().is_some_and(|r| r.scope == scope);
        if !self.open_room(&scope) {
            return;
        }
        if already_open {
            self.search_jump = Some(jump);
        } else {
            self.jump_after_open = Some((scope, jump));
        }
        self.notice = None;
    }

    pub fn more_messages(&mut self) {
        if self.search_open && matches!(&self.search, matrix_engine::operations::MessageSearchState::Results { term, more: matrix_engine::operations::MoreHits::Available | matrix_engine::operations::MoreHits::Failed, .. } if term == self.search_term.trim()) {
            self.op_queue.push(OperationCommand::MoreMessages);
            if let matrix_engine::operations::MessageSearchState::Results { more, .. } = &mut self.search {
                *more = matrix_engine::operations::MoreHits::Loading;
            }
        }
    }

    fn receipts_of(&self, scope: &matrix_domain::RoomScope) -> &[matrix_engine::receipts::PublicReadReceipt] {
        self.sidebar.rooms().iter().find(|r| &r.scope == scope).map_or(&[], |r| &r.info.public_read_receipts)
    }

    /// (events, last timestamp, receipts) of the open room's timeline when it is `scope`'s: tells whether the member order is out of date.
    fn timeline_mark(&self, scope: &matrix_domain::RoomScope) -> crate::members::Mark {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.receipts_of(scope).iter().for_each(|r| (r.event_id.as_str(), r.users.iter().map(|u| &u.id).collect::<Vec<_>>()).hash(&mut h));
        let (n, last) = self.messages.as_ref().filter(|m| m.scope() == scope).map_or((0, 0), |m| (m.events().len(), m.events().last().map_or(0, |e| e.timestamp_ms)));
        (n, last, h.finish())
    }

    fn member_activity(&self, scope: &matrix_domain::RoomScope) -> crate::members::Activity {
        let window = || self.windows.iter().find(|(s, _)| *s == scope).and_then(|(_, w)| w.messages.as_ref());
        self.messages.as_ref().filter(|m| m.scope() == scope).or_else(window).map_or_else(Default::default, |m| crate::members::activity(m.events(), self.receipts_of(scope), &self.user))
    }

    /// Called while the info panel is open: sorts again once per opening, and only if messages arrived since the last sort.
    pub fn refresh_member_order(&mut self) {
        if std::mem::replace(&mut self.member_order_fresh, true) {
            return;
        }
        let Some(scope) = self.members.as_ref().map(|l| l.scope.clone()) else { return };
        let mark = self.timeline_mark(&scope);
        if self.members.as_ref().is_some_and(|l| l.mark() != mark) {
            let activity = self.member_activity(&scope);
            if let Some(l) = &mut self.members { l.resort(mark, &activity); }
        }
    }

    pub fn open_thread(&mut self, root: EventId) {
        // The root is already in the room's timeline: show it at once, the page only adds the replies.
        let seed = self.messages.as_ref().and_then(|m| m.row(&root).map(|r| matrix_desktop::DemoHistory::seeded(m.scope().clone(), r.clone())));
        self.thread = Some(ThreadState::open(root, seed));
        self.info_open = false;
        self.search_open = false;
    }

    /// Follows the open room's threads from the start: the server's list is read again («Retry»).
    pub fn watch_threads(&mut self) {
        self.op_queue.push(OperationCommand::WatchThreads { scope: self.draft_scope.clone() });
    }

    /// Opens the next unread thread of the room (see `thread_nav` for the order); nothing when none is.
    pub fn open_next_unread_thread(&mut self) {
        let after = self.thread_cursor.as_ref().map(|(ts, root)| (*ts, root.as_str()));
        let Some(next) = matrix_desktop::thread_nav::next_unread(&self.threads.threads, after) else { return };
        let (ts, root) = (next.latest_ts_ms, next.root.clone());
        self.thread_cursor = Some((ts, root.clone()));
        // Already open (the only unread one, not yet read): it keeps its place and draft.
        if self.thread.as_ref().is_none_or(|th| th.root != root) {
            self.open_thread(root);
        }
    }

    pub fn follow_thread(&mut self, follow: bool) {
        if let (Some(th), Some(scope)) = (&self.thread, self.draft_scope.clone()) {
            self.op_queue.push(OperationCommand::ThreadFollow { scope, root: th.root.clone(), set: Some(follow) });
        }
    }

    pub fn send_thread(&mut self, mut body: String) {
        let (Some(th), Some(scope)) = (&mut self.thread, self.draft_scope.clone()) else { return };
        // One command per file, in order; the caption rides on the last one.
        let mut files: Vec<_> = th.attachment.take().map(crate::attach::Pending::into_attachments).unwrap_or_default().into_iter().map(Some).collect();
        if files.is_empty() { files.push(None); }
        let last = files.len() - 1;
        let reply_to = th.reply_to.take().map(|(id, _)| id);
        self.sent_to = Some(scope.clone());
        for (i, attachment) in files.into_iter().enumerate() {
            let body = if i == last { std::mem::take(&mut body) } else { String::new() };
            self.op_queue.push(OperationCommand::ThreadSend { scope: scope.clone(), root: th.root.clone(), reply_to: reply_to.clone(), body, attachment });
        }
        // The echo is in the thread's Timeline once queued: read the page now, not when the server answers.
        th.next_read = std::time::Instant::now();
    }

    /// Opens «Poll results» for the poll started by `target`; the screen appears when the engine answers.
    pub fn open_poll_votes(&mut self, target: EventId) {
        let Some(scope) = self.draft_scope.clone() else { return };
        let seen = self.poll_of(&target);
        self.op_queue.push(OperationCommand::PollVotes { scope, event_id: target.as_str().to_owned() });
        self.poll_votes = Some(PollVotesScreen { event: target, votes: None, unfolded: Vec::new(), seen });
    }

    fn poll_of(&self, target: &EventId) -> Option<matrix_domain::Poll> {
        self.messages.as_ref()?.events().iter().find(|e| e.id.id == TimelineId::Server(target.clone())).and_then(|e| e.poll.clone())
    }

    /// The poll under an open screen changed in the timeline (a vote came, it ended): asks for the voters again.
    fn refresh_poll_votes(&mut self) {
        let Some(screen) = &self.poll_votes else { return };
        let now = self.poll_of(&screen.event);
        if now == screen.seen { return; }
        let (Some(scope), Some(screen)) = (self.draft_scope.clone(), &mut self.poll_votes) else { return };
        screen.seen = now;
        self.op_queue.push(OperationCommand::PollVotes { scope, event_id: screen.event.as_str().to_owned() });
    }

    /// Votes for option `ix` of the poll started by `target` (the engine replaces own votes; the same option again withdraws).
    pub fn vote(&mut self, target: EventId, ix: usize) {
        let (Some(scope), Some(messages)) = (self.draft_scope.clone(), &self.messages) else { return };
        let Some(poll) = messages.events().iter().find(|e| e.id.id == TimelineId::Server(target.clone())).and_then(|e| e.poll.clone()) else { return };
        self.ops.vote(scope, target, &poll, ix, matrix_engine::sending::fresh_transaction_id());
    }

    pub fn send_poll(&mut self, scope: matrix_domain::RoomScope, draft: matrix_domain::PollDraft) {
        if self.draft_scope.as_ref() == Some(&scope) { self.leave_date_view(); }
        let Some((tx, _)) = &mut self.send else { return };
        tx.hold(true);
        self.sent_to = Some(scope.clone());
        let request = matrix_engine::sending::SendRequest {
            sticker: None,
            scope,
            transaction_id: matrix_engine::sending::fresh_transaction_id(),
            body: String::new(),
            attachment: None,
            poll: Some(draft),
            mentions: Vec::new(),
        };
        // Through the same queue as the files: Busy/Full keeps the poll for the next frame instead of dropping it.
        self.outgoing.push_back(request);
        self.flush_outgoing();
    }

    pub fn open_edit(&mut self) {
        if let Some(scope) = self.sidebar.selected().map(|r| r.scope.clone()) { self.open_edit_of(&scope); }
    }

    /// «Modifica» is open in the main window (not in a room's separate one).
    pub fn main_edit(&self) -> bool {
        self.edit.as_ref().is_some_and(|e| !e.in_window)
    }

    pub fn load_ignored(&mut self) {
        self.ignored.failed = false;
        self.op_queue.push(OperationCommand::IgnoredUsers);
    }

    pub fn unignore(&mut self, user_id: String) {
        self.op_queue.extend(self.ignored.unignore(user_id));
    }

    /// The engine dropped the saved history: what is on screen may hold messages that must go (or come back), and a
    /// later read only adds and updates rows. Every view starts over, as on a change of room.
    fn ignore_list_changed(&mut self) {
        if self.ignored.changed() {
            self.load_ignored();
        }
        self.history = HistorySession::new(); // `drive_history` selects the room again and resets its views
        for (scope, w) in self.windows.iter_mut() {
            w.reload(scope);
        }
        // The held media lists may show theirs too: none is kept.
        if let Some(scope) = self.shared.as_ref().map(|s| s.scope.clone()) {
            self.close_shared(scope);
        }
        self.shared_cache.clear();
        if self.draft_scope.is_some() {
            (self.pins, self.pins_open) = Default::default();
            self.op_queue.push(OperationCommand::WatchPinned { scope: self.draft_scope.clone() });
            self.watch_threads();
        }
    }

    /// A room summary from the sync. When the power levels changed what the user may do, the answers read under the old
    /// ones are asked again, so no panel keeps a command the user lost (or lacks one just gained).
    fn apply_room_diff(&mut self, diff: matrix_engine::RoomListDiff) {
        // A room that leaves the list (left, or an invitation of someone now ignored) takes its alerts with it.
        if let matrix_engine::RoomListDiff::Remove(scope) = &diff {
            matrix_desktop::notifications::clear_rooms(self.catalog_id, vec![scope.clone()]);
        }
        let changed = match &diff {
            matrix_engine::RoomListDiff::Upsert(new) => self.sidebar.rooms().iter().find(|r| r.scope == new.scope)
                .filter(|old| (old.info.edit_rights, old.info.moderation, old.info.child_rights) != (new.info.edit_rights, new.info.moderation, new.info.child_rights))
                .map(|_| (new.scope.clone(), new.info.moderation.pin)),
            _ => None,
        };
        self.sidebar.apply_diff(diff);
        if let Some((scope, pin)) = changed {
            self.rights_changed(scope, pin);
        }
    }

    fn rights_changed(&mut self, scope: matrix_domain::RoomScope, pin: bool) {
        if self.draft_scope.as_ref() == Some(&scope) {
            self.pins_may = pin;
        }
        let windows_admin = self.windows.iter().any(|(s, w)| *s == scope && w.info.admin.is_some());
        if windows_admin || self.admin.as_ref().is_some_and(|a| a.scope == scope) {
            self.op_queue.push(OperationCommand::MemberPermissions { scope: scope.clone() });
        }
        if self.aliases_requested.as_ref() == Some(&scope) {
            self.op_queue.push(OperationCommand::Aliases { scope: scope.clone(), action: matrix_engine::alias::AliasAction::Load });
        }
        if let Some(p) = self.window_info(&scope) {
            p.aliases_requested = false;
        }
        if let Some((user_id, _)) = &self.profile && self.profile_scope().as_ref() == Some(&scope) {
            self.op_queue.push(OperationCommand::MemberRights { scope: scope.clone(), user_id: user_id.clone() });
        }
        if let Some(e) = self.edit.as_mut().filter(|e| e.scope == scope && !e.busy) {
            (e.access, e.visibility) = (None, None);
            self.op_queue.push(OperationCommand::Access { scope: scope.clone(), set: None });
            self.op_queue.push(OperationCommand::Visibility { scope: scope.clone(), set: None });
        }
        if self.space_facts.as_ref().is_some_and(|(s, _)| *s == scope) {
            self.space_facts_for(scope.clone());
        }
        if self.space_view.as_ref().is_some_and(|v| v.scope == scope) {
            self.op_queue.push(OperationCommand::SpaceChildren { scope });
        }
    }

    /// «Modifica» of a room or of a space.
    pub fn open_edit_of(&mut self, scope: &matrix_domain::RoomScope) {
        let Some(room) = self.sidebar.rooms().iter().find(|r| &r.scope == scope && r.info.edit_rights.any()) else { return };
        let (name, topic) = (room.name.clone(), room.info.topic.clone().unwrap_or_default());
        self.edit = Some(RoomEdit { name: name.clone(), topic: topic.clone(), avatar: None, failed: false, busy: false, scope: scope.clone(), original: (name, topic), access: None, join: String::new(), visibility: None, pending: 0, listing: false, in_window: false });
        self.op_queue.push(OperationCommand::Access { scope: scope.clone(), set: None });
        self.op_queue.push(OperationCommand::Visibility { scope: scope.clone(), set: None });
    }

    /// «⋮» of the space was opened: asks again what «Esci dallo spazio» depends on; the last answer for the same space stays meanwhile.
    pub fn space_facts_for(&mut self, scope: matrix_domain::RoomScope) {
        let known = self.space_facts.take().filter(|(s, _)| *s == scope).and_then(|(_, c)| c);
        self.op_queue.push(OperationCommand::SpaceChildren { scope: scope.clone() });
        self.space_facts = Some((scope, known));
    }

    /// «Esci» of the room confirmation: the row waits for the server, the removal comes with its answer (`RoomLeft`).
    pub fn leave_room(&mut self, scope: matrix_domain::RoomScope) {
        self.room_error = None;
        if self.sidebar.begin_leave(scope.clone()) { self.op_queue.push(OperationCommand::LeaveRoom { scope }); }
    }

    /// «Esci» of the confirmation window; one leave at a time.
    pub fn leave_space(&mut self, scope: matrix_domain::RoomScope, forget: bool) {
        self.room_error = None;
        if self.sidebar.begin_leave(scope.clone()) { self.op_queue.push(crate::space::leave_command(scope, forget)); }
    }

    /// Opens the space window on its rooms or on its members and asks the engine for that list.
    pub fn open_space(&mut self, scope: matrix_domain::RoomScope, members_page: bool) {
        self.room_error = None;
        self.op_queue.push(if members_page { OperationCommand::Members { scope: scope.clone() } } else { OperationCommand::SpaceChildren { scope: scope.clone() } });
        self.space_view = Some(crate::space::SpaceView { scope, members_page, children: None, members: None, query: String::new(), adding: None, add_failed: 0, promote: false });
    }

    /// «Passa il ruolo di amministratore…»: the members page with a «Rendi amministratore» button per candidate.
    pub fn open_promote(&mut self, scope: matrix_domain::RoomScope) {
        self.moderation_failed = false;
        self.open_space(scope, true);
        if let Some(v) = &mut self.space_view { v.promote = true; }
    }

    /// «Elimina spazio» of the confirmation window: one deletion at a time.
    pub fn delete_space(&mut self, scope: matrix_domain::RoomScope) {
        if !std::mem::replace(&mut self.space_deleting, true) {
            self.op_queue.push(OperationCommand::DeleteSpace { scope });
        }
    }

    /// Sends only what changed, so a field the user may not edit is never touched.
    pub fn save_edit(&mut self) {
        let Some(e) = &mut self.edit else { return };
        if e.listing {
            return;
        }
        let scope = e.scope.clone();
        let changed = |new: &str, old: &str| (new.trim() != old).then(|| new.trim().to_owned());
        let (name, topic) = (changed(&e.name, &e.original.0), changed(&e.topic, &e.original.1));
        let rule = e.access.as_ref().filter(|a| a.can_change && a.current != e.join && !e.join.is_empty()).map(|_| e.join.clone());
        let room_part = name.is_some() || topic.is_some() || e.avatar.is_some();
        if !room_part && rule.is_none() {
            self.edit = None;
            return;
        }
        e.busy = true;
        e.failed = false;
        e.pending = u8::from(rule.is_some()) + u8::from(room_part);
        if let Some(set) = rule {
            self.op_queue.push(OperationCommand::Access { scope: scope.clone(), set: Some(set) });
        }
        if room_part {
            self.op_queue.push(OperationCommand::EditRoom { scope, name, topic, avatar: e.avatar.take() });
        }
    }

    /// Publishes (`true`) or unpublishes the edited room or space in the public directory; the answer refills `visibility`.
    pub fn set_visibility(&mut self, listed: bool) {
        let Some(e) = &mut self.edit else { return };
        if e.listing {
            return;
        }
        e.listing = true;
        self.op_queue.push(OperationCommand::Visibility { scope: e.scope.clone(), set: Some(listed) });
    }

    pub fn alias_action(&mut self, action: matrix_engine::alias::AliasAction) {
        let Some(scope) = self.draft_scope.clone() else { return };
        self.alias_error = None;
        self.alias_action_in(scope, action);
    }

    pub fn alias_action_in(&mut self, scope: matrix_domain::RoomScope, action: matrix_engine::alias::AliasAction) {
        self.op_queue.push(OperationCommand::Aliases { scope, action });
    }

    pub fn mention_profile(&mut self, user_id: String, name: &str) {
        append_profile_mention(&mut self.draft, &mut self.mentions, user_id, name);
    }

    /// A sender's name or picture in a message was clicked: the member card opens alone and replaces the info panel while it is on screen.
    pub fn open_profile_from_chat(&mut self, user_id: String) {
        (self.chat_profile, self.info_open) = open_from_chat(self.chat_profile, self.info_open);
        self.open_profile(user_id);
    }

    /// The card asked from a separate window: drawn there, about that room. A card on its own in the main window goes away.
    pub fn open_profile_in(&mut self, scope: matrix_domain::RoomScope, user_id: String) {
        if let Some(was) = self.chat_profile.take() { self.info_open = was; }
        self.read_profile(Some(scope), user_id);
    }

    /// Room the card on screen is about.
    fn profile_scope(&self) -> Option<matrix_domain::RoomScope> {
        self.profile_window.clone().or_else(|| self.draft_scope.clone())
    }

    /// Gives the info panel back once the chat card is closed; drops the chat card when the user opened the panel, search or a thread over it.
    pub fn settle_chat_profile(&mut self) {
        let other = self.search_open || self.thread.is_some();
        (self.chat_profile, self.profile, self.info_open) = settle_chat_card(self.chat_profile, self.profile.take(), self.info_open, other);
    }

    /// A card is open and belongs to the main window.
    pub fn main_profile(&self) -> bool {
        self.profile.is_some() && self.profile_window.is_none()
    }

    /// The member card is on screen: from the info panel, or alone from a message.
    pub fn card_open(&self) -> bool {
        self.main_profile() && (self.info_open || self.chat_profile.is_some())
    }

    /// The card's picture, big (falls back to the small one while the big one comes).
    pub fn profile_picture(&self, mxc: Option<&str>) -> crate::avatar::Avatar {
        let big = mxc.map(matrix_engine::avatar::large_key);
        match big.as_deref().map(|k| crate::avatar::lookup(&self.avatars, Some(k))) {
            Some(Avatar::Ready(t)) => Avatar::Ready(t),
            _ => crate::avatar::lookup(&self.avatars, mxc),
        }
    }

    /// Opens the picture full size in the viewer.
    pub fn open_avatar_viewer(&mut self, mxc: &str, name: String) {
        let Avatar::Ready(tex) = self.profile_picture(Some(mxc)) else { return };
        self.avatar_full = self.avatar_original(mxc);
        self.viewer = Some(crate::viewer::Viewer::for_avatar(name, tex));
    }

    pub fn open_profile(&mut self, user_id: String) {
        self.read_profile(None, user_id);
    }

    fn read_profile(&mut self, window: Option<matrix_domain::RoomScope>, user_id: String) {
        self.profile_window = window;
        self.new_failed = false;
        self.rights = None;
        (self.moderation_failed, self.moderating) = (false, false);
        if let Some(scope) = self.profile_scope() {
            self.op_queue.push(OperationCommand::MemberRights { scope, user_id: user_id.clone() });
        }
        self.op_queue.push(OperationCommand::Profile { user_id: user_id.clone() });
        self.profile_failed = false;
        let known = self.known_user(&user_id);
        self.profile = Some((user_id, known));
    }

    /// Name and picture of `user_id` as the member lists or the loaded messages already have them.
    fn known_user(&self, user_id: &str) -> matrix_engine::operations::UserProfile {
        let of_windows = self.windows.iter().filter_map(|(_, w)| w.info.members.as_ref());
        let lists = self.members.iter().chain(self.space_view.iter().filter_map(|v| v.members.as_ref())).chain(of_windows);
        let member = lists.flat_map(|l| l.rows()).find(|m| m.user_id == user_id);
        let thread = self.thread.iter().filter_map(|th| th.history.as_ref());
        let windows = self.windows.iter().filter_map(|(_, w)| w.messages.as_ref());
        let sender = self.messages.iter().chain(thread).chain(windows)
            .flat_map(|h| h.events().iter().rev())
            .filter_map(|e| e.sender.as_ref())
            .find(|s| s.id == user_id);
        matrix_engine::operations::UserProfile {
            user_id: user_id.to_owned(),
            name: member.map(|m| m.name.clone()).or_else(|| sender.and_then(|s| s.name.clone())).unwrap_or_else(|| user_id.to_owned()),
            avatar: member.and_then(|m| m.avatar.clone()).or_else(|| sender.and_then(|s| s.avatar.clone())),
            verified: None,
            ignored: None,
        }
    }

    pub fn moderate(&mut self, user_id: String, action: matrix_engine::operations::Moderation) {
        let Some(scope) = self.profile_scope() else { return };
        (self.moderation_failed, self.moderating) = (false, true);
        self.op_queue.push(OperationCommand::Moderate { scope, user_id, action });
    }

    /// Reads the rights and the banned users of the list on screen; the answers of another room are dropped.
    pub fn admin_for(&mut self, scope: Option<matrix_domain::RoomScope>) {
        if self.admin.as_ref().map(|a| &a.scope) == scope.as_ref() {
            return;
        }
        if let Some(scope) = &scope {
            self.op_queue.push(OperationCommand::MemberPermissions { scope: scope.clone() });
            self.op_queue.push(OperationCommand::BannedMembers { scope: scope.clone() });
        }
        self.admin = scope.map(crate::members::Admin::new);
    }

    pub fn moderate_in(&mut self, scope: matrix_domain::RoomScope, user_id: String, action: matrix_engine::operations::Moderation) {
        self.op_queue.push(OperationCommand::Moderate { scope, user_id, action });
    }

    /// Keeps one watch on the join requests of a room whose info is open, while the user may review them.
    /// shortcut: the engine watches one room at a time: the focused window's wins, a second open Info shows none until focused.
    fn watch_knocks(&mut self) {
        let main = self.sidebar.selected().filter(|r| self.info_open && r.info.knock_admin).map(|r| r.scope.clone());
        let may_review = |scope: &matrix_domain::RoomScope| self.sidebar.rooms().iter().any(|r| r.scope == *scope && r.info.knock_admin);
        let windows: Vec<_> = self.windows.iter().filter(|(scope, w)| w.info_open && may_review(scope)).map(|(s, w)| (s.clone(), w.reading.0)).collect();
        let focused = windows.iter().find(|w| w.1).map(|w| w.0.clone()).or_else(|| main.clone().filter(|_| self.reading.0));
        let current = self.knocks.as_ref().map(|k| k.scope.clone()).filter(|c| main.as_ref() == Some(c) || windows.iter().any(|w| w.0 == *c));
        let want = focused.or(current).or(main).or_else(|| windows.first().map(|w| w.0.clone()));
        if self.knocks.as_ref().map(|k| &k.scope) != want.as_ref() {
            self.op_queue.push(OperationCommand::WatchKnocks { scope: want.clone() });
            self.knocks = want.map(crate::knocks::State::new);
        }
    }

    pub fn knock_act(&mut self, act: crate::knocks::Act) {
        use crate::knocks::Act;
        use matrix_engine::operations::Moderation;
        let Some(k) = self.knocks.as_mut() else { return };
        let scope = k.scope.clone();
        match act {
            Act::Toggle => {
                k.open = !k.open;
                // Opening the list is what marks the requests as seen.
                if k.open && !k.unseen_users().is_empty() {
                    let user_ids = k.unseen_users();
                    self.op_queue.push(OperationCommand::MarkKnocksSeen { scope, user_ids });
                }
            }
            Act::Accept(user_id) => {
                k.sent(&user_id);
                self.moderate_in(scope, user_id, Moderation::Invite);
            }
            Act::Decline(user_id, reason) => {
                k.sent(&user_id);
                self.moderate_in(scope, user_id, Moderation::Decline(reason));
            }
        }
    }

    /// What was clicked in a member list.
    pub fn member_act(&mut self, act: crate::members::Act) {
        use crate::members::Act;
        match act {
            Act::Profile(user) => return self.open_profile(user),
            Act::Retry => return self.retry_members(),
            _ => {}
        }
        let Some(mut a) = self.admin.take() else { return };
        self.admin_act(&mut a, act);
        self.admin = Some(a);
    }

    /// A list's action on the rights of its room (the main window's or a window's).
    pub fn admin_act(&mut self, a: &mut crate::members::Admin, act: crate::members::Act) {
        use crate::members::Act;
        a.failed = false;
        match act {
            Act::Ask { user_id, name, ban } => a.dialog = Some(crate::members::Dialog { user_id, name, ban, reason: String::new() }),
            Act::Invite => {
                a.inviting = true;
                self.new_term.clear();
            }
            Act::Unban(user_id) => {
                a.busy = true;
                let scope = a.scope.clone();
                self.moderate_in(scope, user_id, matrix_engine::operations::Moderation::Unban(None));
            }
            Act::Profile(_) | Act::Retry => {}
        }
    }

    /// Sends the open dialog's report; the answer comes back as `OperationResult::Reported`.
    pub fn send_report(&mut self) {
        let Some(d) = self.report.as_mut().filter(|d| d.can_send()) else { return };
        (d.busy, d.error) = (true, None);
        let scope = d.scope.clone();
        self.op_queue.push(match d.event.clone() {
            Some(event) => OperationCommand::Report { scope, event, reason: d.reason.clone(), ignore_sender: d.ignore.then(|| d.sender.clone()) },
            None => OperationCommand::ReportRoom { scope, reason: d.reason.clone() },
        });
    }

    /// Confirmed: upgrades the room; a second tap while it runs does nothing.
    pub fn send_upgrade(&mut self) {
        let Some(d) = self.upgrade.as_mut().filter(|d| !d.busy) else { return };
        (d.busy, d.error) = (true, None);
        self.op_queue.push(OperationCommand::UpgradeRoom { scope: d.scope.clone() });
    }

    /// Asks the server for its recommended room version, once, the first time a room that could be upgraded is shown.
    pub fn ask_recommended_version(&mut self) {
        if !std::mem::replace(&mut self.version_asked, true) {
            self.op_queue.push(OperationCommand::RecommendedRoomVersion);
        }
    }

    pub fn set_ignored(&mut self, user_id: String, ignore: bool) {
        self.op_queue.push(OperationCommand::Ignore { user_id, ignore });
    }

    /// Opens the menu for a right-clicked message and asks the engine what the user may do with it.
    pub fn open_menu(&mut self, id: matrix_domain::ScopedTimelineId, pos: eframe::egui::Pos2) {
        let ok = self.ops.select(id.clone());
        matrix_desktop::menu_trace!("popup requested id={:?} accepted={ok}", id.id);
        if ok {
            self.menu = Some(pos);
            self.menu_fresh = true;
            self.confirm_delete = false;
            self.confirm_end_poll = false;
        }
    }

    pub fn close_menu(&mut self) {
        self.menu = None;
        self.confirm_delete = false;
        self.confirm_end_poll = false;
        self.ops.clear_selection();
    }

    /// The viewer on a picture of the shared media grid: it steps through that list.
    pub fn open_shared_viewer(&mut self, id: EventId, video: bool, name: String) {
        self.open_viewer_from(id, video, name, true);
        self.viewer_shared = self.viewer.is_some();
        let window = self.window_view().cloned();
        if let Some(viewer) = &mut self.viewer { viewer.window = window; }
        self.shared_more_for_viewer();
    }

    /// The viewer reached the last pictures the grid has: one more pass is asked for. Called when the viewer moves, and every frame by
    /// autoplay on the last loaded video: then pass follows pass, with or without videos, until one comes, the history ends or a pass fails.
    fn shared_more_for_viewer(&mut self) {
        let (Some(shared), Some(viewer)) = (&mut self.shared, &self.viewer) else { return };
        let items = shared.viewer_items();
        let Some(at) = items.iter().position(|i| i.id == viewer.id).filter(|_| self.viewer_shared) else { return };
        if shared.more == MoreHits::Available && at + 3 >= items.len() {
            shared.more = MoreHits::Loading;
            self.op_queue.push(OperationCommand::MoreSharedMedia);
        }
        // Newest first: a list opened on a date goes on before its first picture.
        if shared.newer == MoreHits::Available && at < 3 {
            shared.newer = MoreHits::Loading;
            self.op_queue.push(OperationCommand::NewerSharedMedia);
        }
    }

    pub fn open_viewer(&mut self, id: EventId, video: bool, name: String) {
        self.open_viewer_from(id, video, name, false);
    }

    /// `shared`: opened from the media grid, known before its video starts.
    fn open_viewer_from(&mut self, id: EventId, video: bool, name: String, shared: bool) {
        let Some(scope) = self.media_scope(&id) else { return };
        self.close_viewer();
        self.media.cancel_video_bytes();
        self.viewer_shared = shared;
        (self.autoplayed, self.stepped_newer) = (None, None);
        self.media.cancel_original();
        (self.viewer_asked_at, self.viewer_failed_at, self.viewer_retries) = (None, None, 0);
        if !video { self.media.request_original(scope, id.clone()); }
        // The tap is the user's Play: with the «System player» preference (Linux) it goes straight there, no viewer in between.
        if video {
            self.video.request_probe();
            if self.video.external() {
                self.open_file(id, name);
                return;
            }
        }
        self.viewer = Some(crate::viewer::Viewer::new(id.clone(), video, name));
        if video { self.viewer_video_start(&id); }
    }

    /// A picture or video clicked among the messages of a separate window.
    pub fn open_viewer_in(&mut self, scope: matrix_domain::RoomScope, id: EventId, video: bool, name: String) {
        self.open_viewer(id, video, name);
        if let Some(viewer) = &mut self.viewer { viewer.window = Some(scope); }
    }

    /// A video of the viewer plays in the app where the system can (from memory); until its bytes are here the viewer waits.
    fn viewer_video_start(&mut self, id: &EventId) {
        #[cfg(target_os = "ios")]
        self.native_close();
        self.video.close_fullscreen();
        self.video_wanted = None;
        self.video.request_probe();
        if self.video.probe_pending() {
            self.video_wanted = Some(id.clone());
            if let Some(viewer) = &mut self.viewer { viewer.opening = true; }
            return;
        }
        if !self.video.supported() {
            if self.video.missing() && let Some(viewer) = &mut self.viewer { (viewer.opening, viewer.failed) = (false, true); }
            self.read_video_for_label(id);
            return;
        }
        // A passing failure (a read ahead may have met it) is tried again on arrival, the user's or autoplay's: it skips only if that fails too.
        if self.video_failed.get(id.as_str()) == Some(&false) {
            self.video_failed.remove(id.as_str());
        }
        if self.video_failed.contains_key(id.as_str()) {
            if self.autoplayed.is_some() && let Some(viewer) = &mut self.viewer { viewer.failed = true; }
            return;
        }
        if self.video.has(id.as_str()) {
            self.viewer_video_play(id);
        } else {
            self.video_wanted = Some(id.clone());
            if let Some(viewer) = &mut self.viewer { viewer.opening = true; }
        }
    }

    /// Debug mode: where the app cannot play the video its bytes are read anyway, only for the format label.
    fn read_video_for_label(&mut self, id: &EventId) {
        if self.developer && self.media.format(id).is_none() && let Some(scope) = self.media_scope(id) {
            self.media.debug = true;
            self.media.request_video_bytes(scope, id.clone());
        }
    }

    fn viewer_video_play(&mut self, id: &EventId) {
        // Autoplay carries the sound on; else the remembered choice.
        self.video.open_fullscreen(id.as_str(), self.autoplayed.or(self.viewer_muted));
        if let Some(viewer) = self.viewer.as_mut().filter(|v| v.id == *id) { viewer.opening = false; }
    }

    /// The saved sound choice of the viewer, both ways, once per frame; true when the user just changed it (to be saved).
    pub fn sync_viewer_muted(&mut self, preference: &mut Option<bool>) -> bool {
        let chosen = std::mem::take(&mut self.viewer_muted_unsaved);
        if chosen { *preference = self.viewer_muted; } else { self.viewer_muted = *preference; }
        chosen
    }

    /// Like `sync_viewer_muted`, for `Preferences::video_viewer_volume`.
    pub fn sync_viewer_volume(&mut self, preference: &mut u8) -> bool {
        let chosen = std::mem::take(&mut self.viewer_volume_unsaved);
        if chosen { *preference = self.viewer_volume; } else { self.viewer_volume = *preference; }
        self.video.set_start_volume(self.viewer_volume);
        chosen
    }

    /// The slider: 0 mutes, anything else is the level to remember (and unmutes).
    fn viewer_set_volume(&mut self, percent: u8) {
        let before = self.viewer_muted_now();
        self.video.set_volume(percent);
        self.keep_sound_choice(before);
        if let Some(volume) = self.video.fullscreen().map(|(_, view)| view.volume) && volume != self.viewer_volume {
            (self.viewer_volume, self.viewer_volume_unsaved) = (volume, true);
            self.video.set_start_volume(volume);
        }
    }

    fn viewer_toggle_mute(&mut self) {
        let before = self.viewer_muted_now();
        self.video.toggle_mute();
        self.keep_sound_choice(before);
    }

    /// The sound differs from `before`: the user changed it, and that is remembered.
    fn keep_sound_choice(&mut self, before: Option<bool>) {
        let now = self.viewer_muted_now();
        if now.is_some() && now != before {
            (self.viewer_muted, self.viewer_muted_unsaved) = (now, true);
        }
    }

    fn viewer_muted_now(&self) -> Option<bool> { self.video.fullscreen().map(|(_, view)| view.muted) }

    /// The saved fit/fill choice of the viewer, both ways, once per frame; true when the user just changed it (to be saved).
    pub fn sync_viewer_fill(&mut self, preference: &mut bool) -> bool {
        match self.viewer_fill_changed.take() {
            Some(on) => { *preference = on; true }
            None => { self.viewer_fill = *preference; false }
        }
    }

    /// The Autoplay preference, both ways, once per frame; true when the viewer's switch changed it (to be saved).
    pub fn sync_autoplay(&mut self, preference: &mut bool) -> bool {
        match self.autoplay_changed.take() {
            Some(on) => { *preference = on; true }
            None => { self.autoplay = *preference; false }
        }
    }

    /// The viewer was opened from the Videos tab and the app has a player: the only place with autoplay.
    fn autoplay_offered(&self) -> bool {
        self.viewer_shared && self.video.supported() && self.shared.as_ref().is_some_and(|s| s.tab == crate::shared::Tab::Videos)
    }

    /// The video autoplay goes to from `items[at]`: the way of the user's last step; before any, towards the older ones,
    /// or towards the newer ones in a list opened on a date.
    fn autoplay_following<'a>(&self, items: &'a [crate::viewer::Item], at: usize) -> Option<&'a crate::viewer::Item> {
        crate::viewer::following(items, at, self.autoplay_newer())
    }

    fn autoplay_newer(&self) -> bool {
        self.stepped_newer.unwrap_or_else(|| self.shared.as_ref().is_some_and(|s| s.jump.is_some()))
    }

    /// The video right after the one that plays, read ahead while autoplay is on. After the last loaded one the next pages are
    /// asked for now: waiting for the end would leave no time to read it ahead.
    fn precache_target(&mut self) -> Option<EventId> {
        use matrix_desktop::video_player::PlayerState::{Paused, Playing};
        if !self.autoplay || !self.autoplay_offered() { return None; }
        let id = &self.viewer.as_ref()?.id;
        self.video.fullscreen().filter(|(key, view)| *key == id.as_str() && matches!(view.state, Playing | Paused))?;
        let items = self.viewer_items();
        let at = items.iter().position(|i| i.id == *id)?;
        let next = self.autoplay_following(&items, at).map(|i| i.id.clone());
        if next.is_none() { self.shared_more_for_viewer(); }
        next
    }

    /// The viewer's video reached its end, or the one autoplay went to did not load: the following one of the list starts; after
    /// the last loaded one that way the next page is asked for. After three in a row that did not load it stays on the error (no network: no burst).
    /// Looked at every frame, so it also goes on when that page arrives.
    fn autoplay_next(&mut self, ctx: &egui::Context) {
        if !self.autoplay || !self.autoplay_offered() || crate::suspend::away() { return; }
        let Some((id, failed)) = self.viewer.as_ref().map(|v| (v.id.clone(), v.failed)) else { return };
        let skipped = self.autoplayed.filter(|_| failed);
        if skipped.is_some() && self.autoplay_skips >= 2 { return; }
        let Some(muted) = skipped.or_else(|| self.video.ended(id.as_str())) else { return };
        let items = self.viewer_items();
        let Some(at) = items.iter().position(|i| i.id == id) else { return };
        match self.autoplay_following(&items, at) {
            Some(next) => {
                if skipped.is_none() && !self.video.has(next.id.as_str()) { tracing::warn!("autoplay: the following video was not ready at the end"); }
                self.autoplay_skips = if skipped.is_some() { self.autoplay_skips + 1 } else { 0 };
                self.viewer_show(next, Some(muted));
                ctx.request_repaint();
            }
            // Asks only while there is more and no request is out; at the end of the history (or on an error) it stays.
            None => self.shared_more_for_viewer(),
        }
    }

    /// The Linux preference «System player», mirrored every frame.
    pub fn set_system_video(&mut self, on: bool) { self.video.set_system(on); }

    /// iOS: shows the player in AVKit's controller; if that cannot start, the egui viewer simply goes on playing it.
    #[cfg(target_os = "ios")]
    fn native_open(&mut self) {
        use matrix_engine::native_fullscreen::{Event, NativeFullscreenState as State};
        self.native_close();
        let (state, _) = State::Closed.transition(Event::OpenRequested);
        let native = self.video.native_player().and_then(|player| crate::native_video::present(&player));
        (self.native_state, _) = state.transition(if native.is_some() { Event::Started } else { Event::Failed });
        self.native = native;
    }

    #[cfg(target_os = "ios")]
    fn native_close(&mut self) {
        self.native = None;
        self.native_state = Default::default();
    }

    /// iOS, once per frame: what the controller reports moves the state; leaving it returns to the egui viewer at the same time.
    #[cfg(target_os = "ios")]
    fn drive_native(&mut self, ctx: &egui::Context) {
        use crate::native_video::Raw;
        use matrix_engine::native_fullscreen::{Event, NativeFullscreenState as State};
        // Going to the background with the egui player in front (no controller on screen, no Picture in Picture): it stops.
        // With the controller present, closing it goes through Dismissed and the pause below; a PipStarted still queued must not be paused here.
        if crate::suspend::away() && self.native_state != State::PictureInPicture && self.native.is_none() {
            self.video.pause_fullscreen();
        }
        if self.native.is_some() { self.video.sync_muted(); self.video.sync_playing(); }
        let Some(native) = &self.native else { return };
        let mut events: Vec<Event> = native.take().into_iter().map(|raw| match raw {
            Raw::PipStarted => Event::PipStarted,
            Raw::Restore => Event::RestoreFromPip,
            Raw::PipStopped => Event::PipStopped(0.),
        }).collect();
        if events.is_empty() && self.native_state == State::Playing && native.gone() { events.push(Event::Dismissed(0.)); }
        // One by one, in order; the return position is the player's at the moment of the close.
        let (state, back) = self.native_state.apply(events, || self.video.live_position().unwrap_or(0.));
        self.native_state = state;
        if let Some(time) = back {
            // The player is the same one: it goes on from here, paused, under the egui controls.
            self.video.pause_fullscreen();
            let duration = self.video.fullscreen().map_or(0., |(_, view)| f64::from(view.duration));
            self.video.seek(matrix_engine::native_fullscreen::resume_position(time, duration) as f32);
            self.native = None;
            ctx.request_repaint();
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }

    /// The picture of each inline video that plays, for the bubbles to draw.
    pub fn video_frames(&self) -> std::collections::HashMap<EventId, egui::TextureHandle> {
        self.video.inline_frames()
    }

    /// The chat moved under the reader: the videos in the bubbles hold still.
    pub fn list_scrolled(&mut self, ctx: &egui::Context) {
        self.video.scrolled(ctx);
    }

    #[cfg(test)]
    pub fn video_held(&self) -> bool {
        self.video.held()
    }

    /// The video players, once per frame: the bytes that arrived, the one asked next, and what plays now.
    fn drive_video(&mut self, ctx: &egui::Context) {
        if !self.video_seen.is_empty() { self.video.request_probe(); }
        let pending = self.video.probe_pending();
        self.video.poll_probe(ctx);
        if pending && !self.video.probe_pending() {
            if !self.video.supported() {
                let waiting = self.video_wanted.take();
                let failed = self.video.missing();
                if let Some(viewer) = self.viewer.as_mut().filter(|v| waiting.as_ref() == Some(&v.id)) { (viewer.opening, viewer.failed) = (false, failed); }
                if let Some(id) = waiting { self.read_video_for_label(&id); }
            } else if let Some(id) = self.video_wanted.clone() && self.video.has(id.as_str()) {
                self.video_wanted = None;
                self.viewer_video_play(&id);
            }
        }
        if !self.video.supported() {
            // Read for the debug label only (`read_video_for_label`): nothing plays them.
            let _ = self.media.take_video_bytes();
            return;
        }
        if let Some((id, result)) = self.media.take_video_bytes() {
            let waiting = self.video_wanted.as_ref() == Some(&id) && self.viewer.as_ref().is_some_and(|viewer| viewer.id == id);
            match result {
                Ok(bytes) => {
                    self.video.put(id.as_str(), bytes);
                    if waiting { self.video_wanted = None; self.viewer_video_play(&id); }
                }
                Err(error) => {
                    use matrix_engine::media::MediaError::{InvalidImage, NotFound, TooLarge};
                    // For the error log, to tell the cases apart on a phone: the kind of failure only, never which video.
                    let ahead = self.precache.as_ref() == Some(&id) && !waiting;
                    if ahead || (waiting && self.autoplayed.is_some()) { tracing::warn!("autoplay: video download failed, {error:?}, read ahead {ahead}"); }
                    // `true`: asking again gives the same answer (gone, over the cap, does not decrypt).
                    self.video_failed.insert(id.as_str().to_owned(), matches!(error, InvalidImage | NotFound | TooLarge));
                    if waiting {
                        self.video_wanted = None;
                        let failed = self.autoplayed.is_some();
                        if let Some(viewer) = self.viewer.as_mut().filter(|v| v.id == id) { (viewer.opening, viewer.failed) = (false, failed); }
                    }
                }
            }
        }
        let next = self.precache_target();
        // Not wanted any more (switch off, another item): the read stops and `frame` drops what came.
        if let Some(old) = self.precache.take().filter(|old| next.as_ref() != Some(old))
            && self.video_wanted.as_ref() != Some(&old) && self.media.video_bytes_pending() == Some(&old)
        {
            self.media.cancel_video_bytes();
        }
        self.video.keep(next.as_ref().map(EventId::as_str));
        self.precache = next;
        // Bubbles under the viewer get nothing: `frame` would drop their bytes and they would be read over and over.
        let covered = self.viewer.is_some() && !self.viewer_in_window();
        if let Some(key) = self.video_wanted.iter().chain(&self.precache).map(|id| id.as_str().to_owned()).chain(self.video_seen.iter().filter(|_| !covered).cloned())
                .find(|key| !self.video.has(key) && !self.video_failed.contains_key(key))
            && let id = EventId::new(&key)
            && let Some(scope) = self.media_scope(&id)
        {
            self.media.request_video_bytes(scope, id);
        }
        // Nothing plays in the bubbles while the app sleeps or the viewer covers them.
        #[cfg(target_os = "ios")]
        {
            // The system controller has its own sound button on the same player.
            let before = self.viewer_muted_now();
            self.drive_native(ctx);
            self.keep_sound_choice(before);
        }
        let seen = std::mem::take(&mut self.video_seen);
        if let Some(line) = self.video.frame(ctx, if crate::suspend::is_suspended() || covered { &[] } else { &seen }) {
            // The line above passes; a viewer with no poster keeps saying it.
            if line == crate::video_ui::BLIND && let Some(viewer) = &mut self.viewer { viewer.blind = true; }
            self.notice = Some(i18n::t(line).to_owned());
        }
        // The player cannot play this clip: the error line with its button, never another app opening by itself.
        if let Some(viewer) = &mut self.viewer && self.video.fullscreen().is_some_and(|(key, view)| key == viewer.id.as_str() && view.state == matrix_desktop::video_player::PlayerState::Error) {
            tracing::warn!("video: the player could not play the clip");
            self.video.close_fullscreen();
            viewer.failed = true;
        }
        self.autoplay_next(ctx);
    }

    /// The pictures and videos of the loaded chat, oldest first: what the viewer steps through.
    fn viewer_items(&self) -> Vec<crate::viewer::Item> {
        self.viewer_items_of(None)
    }

    fn viewer_items_of(&self, rows: Option<&DemoHistory>) -> Vec<crate::viewer::Item> {
        if self.viewer_shared && let Some(shared) = &self.shared {
            return shared.viewer_items();
        }
        let messages = match self.viewer.as_ref().and_then(|v| v.window.as_ref()) {
            Some(scope) => rows.or_else(|| self.windows.iter().find(|(s, _)| *s == scope).and_then(|(_, w)| w.messages.as_ref())),
            None => self.messages.as_ref(),
        };
        let Some(messages) = messages else { return Vec::new() };
        messages.events().iter().filter(|e| !e.redacted && !e.status).filter_map(|e| match (&e.media, &e.id.id) {
            (Some(m), TimelineId::Server(id)) if matches!(m.kind, MediaKind::Image | MediaKind::Video) && m.label != "Sticker" => {
                let video = m.kind == MediaKind::Video;
                Some(crate::viewer::Item { id: id.clone(), video, name: e.attachment_name.clone().unwrap_or_else(|| i18n::t(if video { "video" } else { "image" }).into()) })
            }
            _ => None,
        }).collect()
    }

    /// Time left before the viewer may ask an older page again: the pause after a failed one, or after a page without pictures (the background frame is 60 s on desktop).
    fn viewer_retry_wait(&self) -> Option<std::time::Duration> {
        let failed = self.viewer_failed_at.map(|t| viewer_retry_pause(self.viewer_retries).saturating_sub(t.elapsed()));
        let paged = self.viewer_asked_at.filter(|t| self.viewer.is_some() && t.elapsed() < VIEWER_PAGE_PAUSE).map(|t| VIEWER_PAGE_PAUSE - t.elapsed());
        failed.into_iter().chain(paged).min()
    }

    /// While the viewer is open every thumbnail it steps over stays in `pictures` (it frees only on room change): over twice the cap of `thumbs`, the still ones out of sight go;
    /// the LRU hands the recent ones back and the rest is asked again if it comes into view, so a walk through hundreds of pictures holds at most ~2 caps of thumbnails.
    fn trim_pictures(&mut self) {
        const WINDOW: usize = 3;
        if self.viewer.is_none() || self.pictures.len() < 32 { return; }
        let weight = |t: &egui::TextureHandle| matrix_desktop::thumb_cache::rgba_bytes(t.size()[0], t.size()[1]);
        if self.pictures.values().map(weight).sum::<usize>() <= 2 * matrix_desktop::thumb_cache::cap_bytes(crate::mobile::touch()) { return; }
        let items = self.viewer_items();
        let at = self.viewer.as_ref().and_then(|v| items.iter().position(|i| i.id == v.id)).unwrap_or(0);
        let near = items[at.saturating_sub(WINDOW)..(at + WINDOW + 1).min(items.len())].iter().map(|i| &i.id).chain(self.viewer.iter().map(|v| &v.id));
        let keep: std::collections::HashSet<&EventId> = near.chain(&self.heights.on_screen).chain(self.shared.iter().flat_map(|s| &s.visible)).chain(self.thread.iter().flat_map(|t| &t.heights.on_screen)).chain(self.windows.iter().flat_map(|(_, w)| &w.heights.on_screen)).collect();
        let still = &self.still;
        self.pictures.retain(|id, _| keep.contains(id) || !still.contains(id));
    }

    /// The viewer is near the oldest loaded picture: the chat may load an older page.
    fn viewer_wants_older(&self) -> bool {
        // shortcut: a window's viewer walks the loaded messages only; give it its own paging when someone asks for it.
        viewer_asks_older(self.viewer_shared || self.viewer_in_window(), self.viewer_asked_at, self.viewer.as_ref().map(|v| (v, self.viewer_items())))
    }

    /// Test hook: the first picture of the loaded chat.
    pub fn viewer_start(&self) -> Option<crate::viewer::Item> {
        self.viewer_items().into_iter().next()
    }

    /// Test hook: the open viewer goes `by` pictures on (or back).
    pub fn step_viewer(&mut self, by: isize) {
        let items = self.viewer_items();
        let Some(at) = self.viewer.as_ref().and_then(|v| items.iter().position(|i| i.id == v.id)) else { return };
        if let Some(item) = at.checked_add_signed(by).and_then(|to| items.get(to)) { self.viewer_go(item); }
    }

    /// The user's own step (arrow or swipe).
    fn viewer_go(&mut self, item: &crate::viewer::Item) {
        let items = self.viewer_items();
        let find = |id: &EventId| items.iter().position(|i| i.id == *id);
        if let (Some(from), Some(to)) = (self.viewer.as_ref().and_then(|v| find(&v.id)), find(&item.id)) { self.stepped_newer = Some(to < from); }
        self.viewer_show(item, None);
    }

    fn viewer_show(&mut self, item: &crate::viewer::Item, autoplayed: Option<bool>) {
        self.autoplayed = autoplayed;
        matrix_domain::vtrace!("session viewer_go from={:?} to={} video={}", self.viewer.as_ref().map(|v| v.id.as_str().to_owned()), item.id.as_str(), item.video);
        self.media.cancel_original();
        // A read ahead of this very item goes on: no second download.
        if self.media.video_bytes_pending() != Some(&item.id) { self.media.cancel_video_bytes(); }
        // The user's own step rearms the paging and the retries.
        (self.viewer_asked_at, self.viewer_failed_at, self.viewer_retries) = (None, None, 0);
        if let Some(viewer) = &mut self.viewer { viewer.go(item); }
        #[cfg(target_os = "ios")]
        self.native_close();
        self.video.close_fullscreen();
        self.video_wanted = None;
        if item.video { self.viewer_video_start(&item.id); }
        if !item.video && let Some(scope) = self.media_scope(&item.id) { self.media.request_original(scope, item.id.clone()); }
        self.shared_more_for_viewer();
    }

    /// The original of the viewer's picture did not come and its wait is over: ask again, on the lane that drops any earlier request.
    fn viewer_retry(&mut self, ctx: &egui::Context, now: std::time::Instant) {
        let scope = self.viewer.as_ref().and_then(|v| self.media_scope(&v.id));
        let Some(viewer) = &mut self.viewer else { return };
        if viewer.retry_due(now) && let Some(scope) = scope { matrix_domain::vtrace!("session retry request id={}", viewer.id.as_str()); self.media.request_original(scope, viewer.id.clone()); }
        if let Some(wait) = viewer.retry_wait(now) { ctx.request_repaint_after(wait); }
    }

    /// Close the picture viewer; false when none was open.
    pub fn close_viewer(&mut self) -> bool {
        if self.viewer.is_none() { return false; }
        if let (true, Some(shared), Some(v)) = (self.viewer_shared, &mut self.shared, &self.viewer) { shared.reveal_viewed(&v.id); }
        self.media.cancel_original();
        self.media.cancel_video_bytes();
        self.avatar_full = None;
        self.viewer = None;
        #[cfg(target_os = "ios")]
        self.native_close();
        self.video.close_fullscreen();
        self.video_wanted = None;
        true
    }

    pub fn show_viewer(&mut self, ctx: &egui::Context) {
        self.show_viewer_in(ctx, None);
    }

    /// `rows`: the messages of the window that draws it, which is out of `windows` meanwhile.
    pub fn show_viewer_in(&mut self, ctx: &egui::Context, rows: Option<&DemoHistory>) {
        if self.viewer.is_none() { return; }
        self.viewer_retry(ctx, std::time::Instant::now());
        let items = self.viewer_items_of(rows);
        let matches_viewer = |t: &&(EventId, u64, Option<u64>)| self.viewer.as_ref().is_some_and(|v| v.id == t.0);
        let progress = self.media.transfer().filter(matches_viewer);
        let transfer = self.media.video_transfer().filter(matches_viewer).or(progress).map(|(_, got, total)| (*got, *total));
        let autoplay = self.autoplay_offered().then_some(self.autoplay);
        let newer = self.autoplay_newer();
        let Some(viewer) = &mut self.viewer else { return };
        viewer.set_autoplay(autoplay);
        viewer.autoplay_newer = newer;
        viewer.set_fill(self.viewer_fill);
        viewer.set_debug((self.developer && viewer.is_event()).then(|| self.media.format(&viewer.id).cloned()));
        viewer.set_video(self.video.fullscreen().filter(|(key, _)| *key == viewer.id.as_str()).map(|(_, view)| (self.video.fullscreen_texture().cloned(), view)));
        viewer.no_sound = !self.video.has_sound();
        let action = viewer.show(ctx, self.pictures.get(&viewer.id), &items, transfer);
        // A read asked during this frame leaves at the next flush: with no input nothing would draw that frame (a retry waited 12 s).
        if self.media.large_waiting() { ctx.request_repaint_after(std::time::Duration::from_millis(50)); }
        #[cfg(target_os = "ios")]
        let drives = matrix_engine::native_fullscreen::viewer_drives_player(self.native_state);
        #[cfg(not(target_os = "ios"))]
        let drives = true;
        let mut to_native = false;
        for control in viewer.take_controls().into_iter().filter(|_| drives) {
            match control {
                crate::viewer::Control::TogglePlay => self.video.toggle_play(),
                crate::viewer::Control::ToggleMute => self.viewer_toggle_mute(),
                crate::viewer::Control::Volume(percent) => self.viewer_set_volume(percent),
                crate::viewer::Control::Seek(secs) => self.video.seek(secs),
                crate::viewer::Control::NativeFullscreen => to_native = true,
                crate::viewer::Control::Fill(on) => {
                    (self.viewer_fill, self.viewer_fill_changed) = (on, Some(on));
                    ctx.request_repaint();
                }
                crate::viewer::Control::Autoplay(on) => {
                    (self.autoplay, self.autoplay_changed) = (on, Some(on));
                    ctx.request_repaint();
                }
            }
        }
        let Some(viewer) = &mut self.viewer else { return };
        match action {
            crate::viewer::Action::Go(item) => {
                self.viewer_go(&item);
                // The arrow of the way autoplay goes turns with it.
                ctx.request_repaint();
            }
            crate::viewer::Action::Close => { self.close_viewer(); }
            crate::viewer::Action::Retry => {
                viewer.again();
                let id = viewer.id.clone();
                if let Some(scope) = self.media_scope(&id) { self.media.request_original(scope, id); }
                ctx.request_repaint();
            }
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            crate::viewer::Action::SaveAs(name) => {
                let event = viewer.id.clone();
                self.save(ctx, event, &name);
            }
            crate::viewer::Action::Open => {
                viewer.failed = false;
                let id = viewer.id.clone();
                if let Some(scope) = self.media_scope(&id) { self.media.request_video(scope, id); }
            }
            crate::viewer::Action::Origin => self.go_to_original(crate::layout::compact(ctx)),
            crate::viewer::Action::None => {}
        }
        #[cfg(target_os = "ios")]
        if to_native { self.native_open(); }
        #[cfg(not(target_os = "ios"))]
        let _ = to_native;
        // The viewer covers the chat, where the notice is otherwise drawn (and timed out).
        let copied = i18n::t("Image copied");
        let brief = if self.notice.as_deref() == Some(copied) { copied } else { i18n::t("Saved") };
        if self.viewer.is_some() && let Some(remaining) = self.expire_notice(brief, std::time::Instant::now(), ctx.input(|i| i.pointer.any_pressed())) {
            if let Some(notice) = &self.notice { crate::notice_toast(ctx, notice); }
            ctx.request_repaint_after(remaining);
        }
    }

    /// The viewer (and the media panel under it) closes and the room opens on the message of the item on screen, as a reply's quote does.
    /// An item of the open thread is not in the main timeline: it goes through the thread's root, as the search does. One column: the info page would cover the timeline.
    fn go_to_original(&mut self, one_column: bool) {
        let Some(id) = self.viewer.as_ref().filter(|v| v.is_event()).map(|v| v.id.clone()) else { return };
        // Read before the panel closes: only its items know the thread root.
        let root = self.shared.as_ref().and_then(|s| s.items.iter().find(|i| i.event_id == id.as_str())).and_then(|i| i.thread_root.clone());
        self.close_viewer();
        if let Some(scope) = self.shared.as_ref().filter(|s| !s.in_window).map(|s| s.scope.clone()) { self.close_shared(scope); }
        if one_column { self.info_open = false; }
        let open = |t: &ThreadState| t.root != id && (t.history.as_ref().is_some_and(|h| h.row(&id).is_some()) || root.as_deref() == Some(t.root.as_str()));
        match self.thread.as_ref().filter(|t| open(t)) {
            // Already open: the thread stays as it is (draft, file, reply), only the info page above it goes.
            Some(_) => self.info_open = false,
            None => match root {
                // Like a search hit in a thread: the room goes to the root and opens the thread.
                Some(root) => self.search_jump = Some((EventId::new(root), true)),
                // One column: an open thread would hide the jump, which waits for «back».
                None => { if one_column { self.thread = None; } self.jump_to(id.as_str()); }
            },
        }
        self.jump_term = None;
    }

    /// The separate window that shows the media view, if one does.
    pub fn window_view(&self) -> Option<&matrix_domain::RoomScope> {
        self.shared.as_ref().filter(|s| s.in_window).map(|s| &s.scope)
    }

    /// The open viewer belongs to a separate window: it is drawn there, and the main window leaves it alone.
    pub fn viewer_in_window(&self) -> bool {
        self.viewer_window().is_some()
    }

    pub fn viewer_window(&self) -> Option<&matrix_domain::RoomScope> {
        self.viewer.as_ref().and_then(|v| v.window.as_ref())
    }

    /// The separate window whose loaded messages hold `event`.
    fn window_of(&self, event: &EventId) -> Option<&matrix_domain::RoomScope> {
        self.windows.iter().find(|(_, w)| w.messages.as_ref().is_some_and(|m| m.row(event).is_some())).map(|(s, _)| s)
    }

    /// Room a media action on `event` goes to: a window's for one of its messages or of its media view, else the open room.
    fn media_scope(&self, event: &EventId) -> Option<matrix_domain::RoomScope> {
        // What a window's viewer shows is that window's, also while the windows are out for drawing.
        if !self.viewer_shared && let Some(v) = self.viewer.as_ref().filter(|v| v.id == *event) && let Some(scope) = &v.window { return Some(scope.clone()); }
        self.shared.as_ref().filter(|s| s.in_window && s.items.iter().any(|i| i.event_id == event.as_str())).map(|s| s.scope.clone()).or_else(|| self.window_of(event).cloned()).or_else(|| self.draft_scope.clone())
    }

    /// Opens «Media, files and links» of the open room (on its first tab, or on `tab`).
    pub fn open_shared(&mut self, tab: crate::shared::Tab) {
        let Some(scope) = self.draft_scope.clone() else { return };
        self.open_shared_in(scope, tab, false);
    }

    /// The gallery on screen came from a room menu: the Info flag under it is not a page the user opened.
    pub fn direct_gallery(&self, in_window: bool) -> bool {
        self.shared.as_ref().is_some_and(|s| s.direct && s.in_window == in_window)
    }

    /// Opened from a room menu: unless the Info page was already there, «back» closes it with the gallery.
    pub fn open_shared_direct(&mut self, scope: matrix_domain::RoomScope, in_window: bool, info_was_open: bool) {
        self.open_shared_in(scope, crate::shared::Tab::Photos, in_window);
        if let Some(shared) = &mut self.shared { shared.direct = !info_was_open; }
    }

    /// One view per account (the engine reads one list at a time): the last one opened, in the main window or in a room's own, wins.
    pub fn open_shared_in(&mut self, scope: matrix_domain::RoomScope, tab: crate::shared::Tab, in_window: bool) {
        if self.viewer_shared && self.viewer_in_window() && !(in_window && self.window_view() == Some(&scope)) { self.close_viewer(); }
        self.forget_redacted();
        // Photos and videos are two views of one held list: nothing to ask the engine, and a read in flight goes on.
        if let Some(shared) = self.shared.as_mut().filter(|s| s.scope == scope && s.tab != tab && s.tab.list() == tab.list()) {
            shared.in_window = in_window;
            return shared.switch(tab);
        }
        let mut shared = crate::shared::State::new(scope.clone(), tab);
        shared.in_window = in_window;
        // A tab change keeps the way back.
        shared.direct = self.shared.as_ref().is_some_and(|s| s.direct && s.scope == scope && s.in_window == in_window);
        let tab = tab.list();
        // A live list is not read again: the engine goes on from its token. Any other (missing, failed, after a gap) is read from the newest page.
        self.shared_tick += 1;
        let held = self.shared_cache.get_mut(&(scope.clone(), tab)).map(|h| { h.used = self.shared_tick; &*h });
        let resume = held.filter(|h| h.live && (h.state.next.is_some() || h.state.more == MoreHits::None)).map(|h| h.state.clone());
        if let Some(cached) = held {
            shared.set(cached.state.clone());
            shared.drop_gone(|id| self.media.gone(id));
        }
        self.op_queue.push(OperationCommand::SharedMedia { scope, tab: Some(tab), resume });
        self.shared = Some(shared);
    }

    /// A new engine knows nothing of the news missed meanwhile: no list is live any more, each one stays on screen while it is read
    /// again (the open tab now, the others when opened), so the view does not move.
    fn forget_shared_lists(&mut self) {
        self.shared_cache.values_mut().for_each(|h| h.live = false);
        if let Some(shared) = self.shared.as_mut() {
            let (scope, tab) = (shared.scope.clone(), shared.tab.list());
            if let Some(before_ms) = shared.jump {
                self.op_queue.push(match shared.resumable(before_ms) {
                    Some(held) => OperationCommand::SharedMedia { scope, tab: Some(tab), resume: Some(held) },
                    None => OperationCommand::JumpSharedMedia { scope, tab, before_ms },
                });
            } else {
                shared.more = MoreHits::Loading;
                self.op_queue.push(OperationCommand::SharedMedia { scope, tab: Some(tab), resume: None });
            }
        }
    }

    /// What the sync says about a room whose lists are held: new items in, redacted ones out, and after a gap nothing held is trusted.
    fn shared_live(&mut self, scope: &matrix_domain::RoomScope, live: &matrix_engine::operations::SharedLive) {
        if live.stale {
            self.shared_cache.retain(|(sc, _), _| sc != scope);
            // The open tab stays on screen until the new read is merged over it.
            // shortcut: an item redacted inside the gap and older than the first window stays until paging rereads it.
            // A list opened on a date stays: a gap at the live end is no reason to leave the date. The engine reads over it.
            if let Some(shared) = self.shared.as_mut().filter(|s| &s.scope == scope && s.jump.is_none()) {
                shared.more = MoreHits::Loading;
                self.op_queue.push(OperationCommand::SharedMedia { scope: scope.clone(), tab: Some(shared.tab.list()), resume: None });
            }
            return;
        }
        for ((_, tab), held) in self.shared_cache.iter_mut().filter(|(k, _)| &k.0 == scope) {
            matrix_engine::shared_media::apply_live(&mut held.state.items, *tab, live);
        }
        if let Some(shared) = self.shared.as_mut().filter(|s| &s.scope == scope) {
            // Short of the live end a new message would leave a hole under it.
            if shared.jump.is_some() && shared.newer != MoreHits::None {
                shared.drop_gone(|id| live.redacted.iter().any(|r| r == id));
            } else {
                matrix_engine::shared_media::apply_live(&mut shared.items, shared.tab.list(), live);
            }
        }
    }

    /// A row the open room's timeline shows as redacted leaves the held lists and the open tab (a redaction seen in a room never opened
    /// is not covered: the engine's refresh tells it).
    fn forget_redacted(&mut self) {
        let Some(messages) = self.messages.as_ref() else { return };
        let gone: Vec<String> = messages.events().iter().filter(|e| e.redacted).filter_map(|e| match &e.id.id { TimelineId::Server(i) => Some(i.as_str().to_owned()), _ => None }).collect();
        if gone.is_empty() { return; }
        let scope = messages.scope().clone();
        for (_, cached) in self.shared_cache.iter_mut().filter(|(k, _)| k.0 == scope) { cached.state.items.retain(|i| !gone.contains(&i.event_id)); }
        if let Some(shared) = self.shared.as_mut().filter(|s| s.scope == scope) { shared.drop_gone(|id| gone.iter().any(|g| g == id)); }
    }

    /// One more pass over older history for the open tab.
    pub fn more_shared(&mut self) {
        if let Some(shared) = self.shared.as_mut().filter(|s| matches!(s.more, MoreHits::Available | MoreHits::Failed)) {
            shared.more = MoreHits::Loading;
            self.op_queue.push(OperationCommand::MoreSharedMedia);
        }
    }

    /// One pass towards the live end of a list opened on a date.
    pub fn newer_shared(&mut self) {
        if let Some(shared) = self.shared.as_mut().filter(|s| matches!(s.newer, MoreHits::Available | MoreHits::Failed)) {
            shared.newer = MoreHits::Loading;
            self.op_queue.push(OperationCommand::NewerSharedMedia);
        }
    }

    /// The calendar of the gallery: its list is opened again at the end of `date`.
    fn jump_shared(&mut self, date: chrono::NaiveDate) {
        self.date.calendar = None;
        let (Some(old), Some(next)) = (&self.shared, date.succ_opt()) else { return };
        let (scope, tab) = (old.scope.clone(), old.tab);
        let mut shared = crate::shared::State::new(scope.clone(), tab);
        (shared.in_window, shared.direct) = (old.in_window, old.direct);
        let before_ms = matrix_desktop::calendar::day_start_ms(&chrono::Local, next);
        shared.jump = Some(before_ms);
        if self.viewer_shared { self.close_viewer(); }
        self.op_queue.push(OperationCommand::JumpSharedMedia { scope, tab: tab.list(), before_ms });
        self.shared = Some(shared);
    }

    /// Closes it; the engine stops reading for it.
    pub fn close_shared(&mut self, scope: matrix_domain::RoomScope) {
        if self.viewer_shared && self.viewer_in_window() { self.close_viewer(); }
        if let Some(shared) = self.shared.take() {
            // No Info page to go back to. A window's flag is its own (`chat_window`).
            if shared.direct && !shared.in_window { self.info_open = false; }
            self.viewer_shared = false;
            if self.date.gallery_open() { self.date.calendar = None; }
            self.op_queue.push(OperationCommand::SharedMedia { scope, tab: None, resume: None });
        }
    }

    /// Draws «Media, files and links» in the panel of the window that owns it and applies what was done there. Returns a clicked link.
    pub fn shared_view(&mut self, ui: &mut egui::Ui, width: f32, page: bool, cols: usize, t: &matrix_desktop::DesignTokens) -> Option<matrix_desktop::SafeWebUrl> {
        let mut st = self.shared.take()?;
        let (transfer, saved, scope, tab, in_window) = (self.transfer(), self.saved_ids(), st.scope.clone(), st.tab, st.in_window);
        let mut out = crate::shared::Out::default();
        st.calendar = self.gallery_calendar_for(&st.scope);
        crate::dir::panel_end("shared").exact_size(width).resizable(false).show_separator_line(false).frame(crate::bar(t)).show(ui, |ui| crate::dir::scope(ui, |ui| {
            // `page`: alone on a phone, with no chat header above it.
            if page { ui.add_space(4.); }
            out = crate::shared::show(ui, &mut st, &self.pictures, transfer, &saved, cols, t);
        }));
        self.shared = Some(st);
        if out.back { self.close_shared(scope); return None; }
        if let Some(next) = out.tab.filter(|n| *n != tab) { self.open_shared_in(scope, next, in_window); }
        if let Some((id, video, name)) = out.picture { self.open_shared_viewer(id, video, name); }
        if let Some((id, name)) = out.open { self.open_file(id, name); }
        if let Some((id, name)) = out.share { self.share_file(id, name); }
        if let Some((id, name)) = out.save { self.save(ui.ctx(), id, &name); }
        if let Some(id) = out.reveal { self.reveal_file(&id); }
        if out.cancel { self.cancel_transfer(); }
        if out.more { self.more_shared(); }
        if out.newer { self.newer_shared(); }
        if out.calendar { self.open_gallery_calendar(); }
        out.link
    }

    /// On desktop the three attachment actions ask first; mobile stages as before.
    pub fn save(&mut self, _ctx: &egui::Context, event: EventId, name: &str) {
        let Some(scope) = self.media_scope(&event) else { return };
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        {
            if self.pending_save.is_some() { return; }
            let room_id = scope.room_id.as_str();
            let server = matrix_engine::signin::server_of_id(&self.user).or_else(|| room_id.split_once(':').map(|(_, s)| s)).unwrap_or_default();
            let room = self.sidebar.rooms().iter().find(|r| r.scope == scope).map_or("", |r| r.name.as_str());
            let answer = crate::pick::attachment_save(_ctx, server, room, room_id, name);
            self.pending_save = Some(PendingSave { scope, event, answer });
        }
        #[cfg(any(target_os = "ios", target_os = "android"))]
        {
            let dir = crate::pick::save_dir();
            let _ = std::fs::create_dir_all(&dir);
            self.queue_save(scope, event, crate::pick::unused_name(&dir, name));
        }
    }

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    fn poll_save(&mut self) {
        use std::sync::mpsc::TryRecvError;
        let Some(pending) = &self.pending_save else { return };
        let answer = match pending.answer.try_recv() {
            Err(TryRecvError::Empty) => return,
            result => result.ok().flatten(),
        };
        let Some(PendingSave { scope, event, .. }) = self.pending_save.take() else { return };
        if let Some(path) = answer {
            // rfd does not say whether replacement was confirmed. Don't authorize it from a path alone.
            if path.symlink_metadata().is_ok() {
                self.notice = Some(i18n::t("Choose a file that does not exist yet").to_owned());
            } else {
                self.queue_save(scope, event, path);
            }
        }
    }

    fn queue_save(&mut self, scope: matrix_domain::RoomScope, event: EventId, path: std::path::PathBuf) {
        let queued = self.media.request_save(scope, event, path.clone());
        if queued { self.share_after = path; }
        self.notice = (!queued).then(|| i18n::t("A save is already in progress").to_owned());
    }

    /// Adds the picked, dropped or pasted files to the room's (or the thread's) preview, each up to the server's upload limit
    /// (50 MB until it is known). A file that cannot be read or does not fit is reported and skipped.
    /// `target`: the composer they join (the room's, the open thread's or a window's).
    pub fn attach_all(&mut self, paths: &[std::path::PathBuf], target: Target) {
        if paths.is_empty() { return; }
        let (paths, limit, tx, room) = (paths.to_vec(), self.upload_limit.unwrap_or(50 << 20), self.files_in.0.clone(), self.draft_scope.clone());
        self.reads += 1;
        // Off the UI thread: a file may be as big as the server's limit.
        std::thread::spawn(move || {
            let files = paths.iter().map(|path| {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
                let data = std::fs::metadata(path).ok().filter(|m| 0 < m.len() && m.len() <= limit).and_then(|_| std::fs::read(path).ok());
                (name, data)
            }).collect();
            let _ = tx.send((target, room, files));
        });
    }

    /// The files read in the background join the previews, in the order they were picked.
    fn take_files(&mut self) -> bool {
        let mut changed = false;
        while let Ok((target, room, files)) = self.files_in.1.try_recv() {
            self.reads = self.reads.saturating_sub(1);
            changed = true;
            let elsewhere = room.filter(|r| target == Target::Room && self.draft_scope.as_ref() != Some(r));
            for (name, data) in files {
                match (name, data) {
                    // The room was changed while the file was being read: it joins the preview of the room it was picked in.
                    (Some(name), Some(data)) => match &elsewhere {
                        Some(r) => if !self.shelf.add(r.clone(), name, data) { self.notice = Some(i18n::t("At most 10 files").to_owned()); },
                        None => self.add_attachment(&target, name, data),
                    },
                    _ => self.notice = Some(i18n::t("File cannot be attached").to_owned()),
                }
            }
        }
        changed
    }

    pub fn attach(&mut self, path: &std::path::Path, target: Target) {
        self.attach_all(&[path.to_path_buf()], target);
    }

    /// A pasted picture goes out as a PNG; a pasted GIF as its original bytes, so it stays animated.
    pub fn attach_image(&mut self, pasted: crate::composer::Pasted, target: Target) {
        use crate::composer::Pasted;
        let limit = self.upload_limit.unwrap_or(50 << 20);
        match pasted {
            Pasted::Picture(image) => match matrix_desktop::composer_image::prepare(&image, limit) {
                Ok(data) => self.add_attachment(&target, i18n::t("Image.png").to_owned(), data),
                Err(_) => self.notice = Some(i18n::t("Image cannot be attached").to_owned()),
            },
            Pasted::Gif(data) if data.len() as u64 <= limit => self.add_attachment(&target, "Image.gif".to_owned(), data),
            Pasted::Gif(_) => self.notice = Some(i18n::t("Image cannot be attached").to_owned()),
        }
    }

    /// What the preview card asked for: take one file out, or all of them.
    pub fn attach_acts(&mut self, acts: &crate::attach::Acts, target: Target) {
        let Some(slot) = self.slot(&target) else { return };
        if let Some(i) = acts.remove && let Some(p) = slot.as_mut() && i < p.items.len() {
            p.items.remove(i);
        }
        if acts.clear || slot.as_ref().is_some_and(|p| p.items.is_empty()) {
            *slot = None;
        }
    }

    /// The pending files of a composer; none when its thread or window is gone.
    pub fn slot(&mut self, target: &Target) -> Option<&mut Option<crate::attach::Pending>> {
        match target {
            Target::Room => Some(&mut self.attachment),
            Target::Thread => self.thread.as_mut().map(|th| &mut th.attachment),
            Target::Window(scope) => self.windows.iter_mut().find(|(s, _)| *s == scope).map(|(_, w)| &mut w.attachment),
        }
    }

    /// Appends to the pending files of a composer (a voice note starts its own).
    fn add_attachment(&mut self, target: &Target, name: String, data: Vec<u8>) {
        let Some(slot) = self.slot(target) else { return };
        let full = match slot.as_mut() {
            Some(pending) => !pending.push(name, data),
            None => {
                *slot = Some(crate::attach::Pending::single(name, data, None));
                false
            }
        };
        // Only a problem sets the notice: a file added after a refused one must not wipe its warning.
        if full { self.notice = Some(i18n::t("At most 10 files").to_owned()); }
    }

    /// A voice note ready to go out.
    fn set_voice(&mut self, target: &Target, name: String, data: Vec<u8>, voice: Option<matrix_engine::sending::Voice>) {
        if let Some(slot) = self.slot(target) { *slot = Some(crate::attach::Pending::single(name, data, voice)); }
        self.notice = None;
    }

    /// Reply or edit: the composer works on the selected message until Enter or X.
    pub fn begin(&mut self, mode: crate::composer::Mode) {
        let Some(id) = self.ops.selection().cloned() else { return };
        self.parked = std::mem::take(&mut self.draft);
        if mode == crate::composer::Mode::Edit
            && let Some(body) = self.ops.details().map(|d| d.body.clone())
        {
            self.draft = body;
        }
        self.target = Some((id, mode));
        self.menu = None;
    }

    pub fn cancel_target(&mut self) {
        if self.target.take().is_some() {
            self.draft = std::mem::take(&mut self.parked);
            self.ops.clear_selection();
        }
    }

    /// Asks for an avatar as uploaded (not the thumbnail), to retouch it; `None` while the account is not connected.
    pub fn avatar_original(&self, mxc: &str) -> Option<std::sync::mpsc::Receiver<matrix_engine::avatar::AvatarPicture>> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.avatar_slot.try_lock().ok()?.as_ref()?.request_original(mxc.to_owned(), tx);
        Some(rx)
    }

    /// Hands one message of an incoming share to the send queue of this account (any of its rooms, not only the open one).
    /// The request comes back when the queue is full for now (`Ok(Some)`: try again later); `Err` when the account has no queue.
    pub fn share_try_send(&mut self, request: matrix_engine::sending::SendRequest) -> Result<Option<matrix_engine::sending::SendRequest>, ()> {
        let Some((tx, _)) = &mut self.send else { return Err(()) };
        let id = request.transaction_id.clone();
        match tx.try_send(request) {
            Ok(()) => { self.share_wait.insert(id); Ok(None) }
            Err(matrix_engine::TrySendError::Busy(r) | matrix_engine::TrySendError::Full(r)) => Ok(Some(r)),
            Err(matrix_engine::TrySendError::Closed(_)) => Err(()),
        }
    }

    /// The upload limit of this account's server when known, else the 50 MB the composer assumes.
    pub fn share_limit(&self) -> u64 {
        self.upload_limit.unwrap_or(50 << 20)
    }

    /// Asks for the picture `mxc` (cache first); the answer arrives on `out`. False while the account has no avatar source.
    pub fn request_avatar(&self, mxc: &str, out: std::sync::mpsc::Sender<matrix_engine::avatar::AvatarPicture>) -> bool {
        let Ok(slot) = self.avatar_slot.try_lock() else { return false };
        slot.as_ref().map(|s| s.request(mxc.to_owned(), out)).is_some()
    }

    /// The account's own picture, once downloaded (the spaces rail and the tray draw it).
    pub fn own_avatar(&self) -> crate::avatar::Avatar {
        crate::avatar::lookup(&self.avatars, self.verification.as_ref().and_then(|v| v.profile_avatar()))
    }

    /// The menu chose `key` on the selected message: adds it, or takes ours back when the row already shows it.
    pub fn react(&mut self, key: &str) {
        let mine = self.reacted(key);
        self.ops.toggle_reaction(key, mine, matrix_engine::sending::fresh_transaction_id());
        self.close_menu_keep_selection();
    }

    /// The reactions of the selected message as drawn: the server's with the taps on their way.
    pub fn selected_reactions(&self) -> Vec<matrix_engine::history::Reaction> {
        #[cfg(debug_assertions)]
        if let Some(fake) = crate::reactions::fixture() {
            return fake;
        }
        let Some(row) = crate::touch_menu::selected(self) else { return Vec::new() };
        match &row.id.id {
            TimelineId::Server(id) => matrix_desktop::overlay_reactions(self.ops.wishes(), id, &row.reactions),
            _ => row.reactions.clone(),
        }
    }

    /// The selected message carries our reaction `key`.
    pub fn reacted(&self, key: &str) -> bool {
        self.selected_reactions().iter().any(|r| r.key == key && r.mine)
    }

    /// What the pills asked for in this frame: a tap adds or takes back ours (shown at once, rolled back if the send fails), a long
    /// press or right click opens the list of who reacted.
    pub fn reaction_acts(&mut self, acts: crate::reactions::Acts, ctx: &eframe::egui::Context, t: &matrix_desktop::DesignTokens) {
        self.reaction_acts_in(None, acts, ctx, t);
    }

    /// Same for the pills of a separate window (`None` = the main one): «who reacted» is drawn where it was asked.
    pub fn reaction_acts_in(&mut self, window: Option<&matrix_domain::RoomScope>, acts: crate::reactions::Acts, ctx: &eframe::egui::Context, t: &matrix_desktop::DesignTokens) {
        if let Some((target, key, mine)) = acts.toggle && let Some(scope) = window.cloned().or_else(|| self.draft_scope.clone()) {
            self.ops.react_direct(scope, target, &key, mine, matrix_engine::sending::fresh_transaction_id());
        }
        let fresh = acts.who.is_some();
        if acts.who.is_some() {
            self.who = acts.who;
            self.who_in = window.cloned();
        }
        if let Some((at, r)) = &self.who && self.who_in.as_ref() == window && !crate::reactions::popup(ctx, *at, r, fresh, t) {
            self.who = None;
        }
        if !self.ops.wishes().is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
    }

    pub fn end_poll(&mut self) {
        self.ops.submit(Operation::EndPoll, matrix_engine::sending::fresh_transaction_id());
        self.close_menu_keep_selection();
    }

    /// The chosen chats of the open picker get the message; their send queues show it as any sent one.
    pub fn forward_send(&mut self, scope: matrix_domain::RoomScope, target: EventId, rooms: Vec<String>) {
        self.op_queue.push(OperationCommand::Forward { scope, target, rooms });
    }

    /// Debug mode: asks the engine for the raw JSON of `target`.
    pub fn request_json(&mut self, scope: matrix_domain::RoomScope, target: EventId) {
        self.cancel_json_copy();
        self.op_queue.push(OperationCommand::EventJson { scope, target, request: self.json_request });
    }

    /// Debug mode: asks the engine for the SDK's state of the room; the answer is copied like the JSON source.
    pub fn request_room_state(&mut self, scope: matrix_domain::RoomScope) {
        self.cancel_json_copy();
        self.op_queue.push(OperationCommand::RoomStateJson { scope, request: self.json_request });
    }

    pub(crate) fn cancel_json_copy(&mut self) {
        self.json_copy = None;
        self.json_request = self.json_request.checked_add(1).expect("JSON request counter exhausted");
        self.json_copy_generation = crate::touch_menu::copy_generation();
    }

    /// Debug mode: asks once for the cache of `scope` (room info open). With the switch off nothing is read and nothing is kept.
    pub fn want_room_cache(&mut self, scope: &matrix_domain::RoomScope) {
        if !self.developer {
            self.room_cache = None;
        } else if self.room_cache.as_ref().is_none_or(|(s, _)| s != scope) {
            self.room_cache = Some((scope.clone(), None));
            self.op_queue.push(OperationCommand::RoomCache { scope: scope.clone() });
        }
    }

    /// A sticker pack's link, as a plain message, into each of `rooms`.
    pub fn link_send(&mut self, link: String, rooms: Vec<String>) {
        self.op_queue.push(OperationCommand::SendLink { link, rooms });
    }

    pub fn delete(&mut self) {
        self.ops.submit(Operation::Redact, matrix_engine::sending::fresh_transaction_id());
        self.close_menu_keep_selection();
    }

    fn close_menu_keep_selection(&mut self) {
        self.menu = None;
        self.confirm_delete = false;
        self.confirm_end_poll = false;
    }

    /// Enter in the composer: a plain message, or the reply/edit of the chosen one.
    pub fn submit_draft(&mut self, body: String) {
        self.leave_date_view();
        match self.target.take() {
            Some((_, mode)) => {
                let op = if mode == crate::composer::Mode::Edit { Operation::Edit { body } } else { Operation::Reply { body } };
                self.ops.submit(op, matrix_engine::sending::fresh_transaction_id());
                self.draft = std::mem::take(&mut self.parked);
            }
            None => self.send(body),
        }
    }

    /// Sends the text to the open room; the live view picks up the echo.
    pub fn send(&mut self, body: String) {
        let Some(scope) = self.draft_scope.clone() else { return };
        if self.send.is_none() { return; }
        let (attachment, mentions) = (self.attachment.take(), std::mem::take(&mut self.mentions));
        self.send_to(scope, body, attachment, mentions);
    }

    /// Sends the text (and files) to `scope`: the open room, or the one of a secondary window.
    pub fn send_to(&mut self, scope: matrix_domain::RoomScope, body: String, attachment: Option<crate::attach::Pending>, mentions: Vec<matrix_engine::sending::Mention>) {
        if self.draft_scope.as_ref() == Some(&scope) { self.leave_date_view(); }
        let Some((tx, _)) = &mut self.send else { return };
        tx.hold(true); // before the first push: the updater must never see the gap between queueing and try_send
        // One request per file, in order; the caption and its mentions ride on the last one (the album's caption).
        let mut files: Vec<_> = attachment.map(crate::attach::Pending::into_attachments).unwrap_or_default().into_iter().map(Some).collect();
        if files.is_empty() { files.push(None); }
        let last = files.len() - 1;
        let (mut body, mut mentions) = (body, mentions);
        for (i, attachment) in files.into_iter().enumerate() {
            let request = matrix_engine::sending::SendRequest {
                sticker: None,
                scope: scope.clone(),
                transaction_id: matrix_engine::sending::fresh_transaction_id(),
                body: if i == last { std::mem::take(&mut body) } else { String::new() },
                attachment,
                poll: None,
                mentions: if i == last { std::mem::take(&mut mentions) } else { Vec::new() },
            };
            let card = request.attachment.as_ref().filter(|a| a.voice.is_none()).map(|a| Upload { id: request.transaction_id.clone(), name: a.filename.clone(), sent: 0, total: a.data.len() as u64, room: Some(scope.clone()) });
            self.history.activity(&scope);
            self.sent_to = Some(scope.clone());
            self.uploads.extend(card);
            self.outgoing.push_back(request);
        }
        self.flush_outgoing();
    }

    /// Hands the waiting requests to the send route, in order, until it is full (the rest wait for the next frame).
    fn flush_outgoing(&mut self) -> bool {
        let Some((tx, _)) = &mut self.send else { return false };
        let before = self.outgoing.len();
        for closed in flush_requests(&mut self.outgoing, tx) {
            self.uploads.retain(|u| u.id != closed);
            self.notice = Some(i18n::t("File not sent").to_owned());
        }
        before != self.outgoing.len()
    }

    /// The upload cards of one room (a window's).
    pub fn uploads_of<'a>(&'a self, scope: &'a matrix_domain::RoomScope) -> impl Iterator<Item = &'a Upload> {
        self.uploads.iter().filter(move |u| u.room.as_ref() == Some(scope))
    }

    /// The upload cards of the open room.
    pub fn room_uploads(&self) -> impl Iterator<Item = &Upload> {
        self.uploads.iter().filter(|u| u.room.is_none() || u.room == self.draft_scope)
    }

    /// The download of a file now running, `(file, bytes received, declared size)`.
    pub fn transfer(&self) -> Option<(EventId, u64, Option<u64>)> {
        // Test hook: the first file of the chat 44 % downloaded.
        if matrix_desktop::hooks::var_os("GNOBBI_EGUI_TRANSFER_FIXTURE").is_some() {
            let file = self.messages.as_ref()?.events().iter().find_map(|e| match (&e.media, &e.id.id) {
                (Some(m), TimelineId::Server(id)) if m.kind == MediaKind::File => Some(id.clone()),
                _ => None,
            });
            return file.map(|id| (id, 2_306_867, Some(5_242_880)));
        }
        self.media.transfer().cloned()
    }

    pub fn cancel_transfer(&mut self) {
        self.media.cancel_transfer();
        self.opening_file = None;
    }

    /// Withdraws an upload: the one running stops, one waiting for its turn never starts.
    pub fn cancel_upload(&mut self, id: &matrix_domain::TransactionId) {
        if let Some(control) = self.send_control.lock().unwrap().as_ref() {
            control.cancel_upload(id);
        }
        // One that never reached the send route is simply dropped.
        self.outgoing.retain(|r| &r.transaction_id != id);
        if let Some((tx, _)) = &mut self.send { tx.hold(!self.outgoing.is_empty()); }
        self.uploads.retain(|u| &u.id != id);
    }

    /// What the rows need for the download button: the settings, the network and what is in memory.
    pub fn auto_view(&self) -> crate::timeline::AutoView {
        crate::timeline::AutoView { policy: self.auto.0, net: self.auto.1, fetched: self.media.fetched_ids(), stopped: self.media.stopped_ids() }
    }

    /// The download button of an attachment was pressed: fetch its original into memory, with progress.
    pub fn fetch_media(&mut self, event: EventId, kind: matrix_desktop::auto_download::Kind) {
        let Some(scope) = self.media_scope(&event) else { return };
        self.media.request_fetch(scope, event, matrix_desktop::auto_download::cap(kind) as usize, true);
    }

    /// The files saved this session: only these have «Show in folder».
    pub fn saved_ids(&self) -> std::collections::HashSet<EventId> {
        self.saved_files.keys().cloned().collect()
    }

    /// Shows the file saved from `event` selected in the file manager.
    pub fn reveal_file(&mut self, event: &EventId) {
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        if let Some(path) = self.saved_files.get(event) { self.opener = Some(crate::viewer::reveal(path.clone())); }
        #[cfg(any(target_os = "ios", target_os = "android"))]
        let _ = event;
    }

    /// Downloads the file of `event` and opens it with the system's program for it.
    pub fn open_file(&mut self, event: EventId, name: String) { self.fetch_file(event, name, false); }

    /// Downloads the file of `event` and offers it to the system share sheet.
    pub fn share_file(&mut self, event: EventId, name: String) { self.fetch_file(event, name, true); }

    /// Test hook: a file download is under way, and whether it ends in the share sheet (`Some(true)`) or in the viewer.
    #[cfg(test)]
    pub fn file_request(&self) -> Option<bool> { self.opening_file.as_ref().map(|_| self.opening_share) }

    fn fetch_file(&mut self, event: EventId, name: String, share: bool) {
        let Some(scope) = self.media_scope(&event) else { return };
        self.opening_share = share;
        self.media.cancel_original();
        self.opening_file = Some(event.clone());
        self.opening_name = crate::pick::safe_name(&name);
        self.media.request_video(scope, event);
    }

    /// Hands the typed fields to the form and sends the command it builds, if it is ready.
    pub fn submit(&mut self) {
        self.form.homeserver = self.homeserver.trim().to_owned();
        self.form.user = self.user.trim().to_owned();
        self.form.password.replace(None, &self.password);
        self.form.phrase.replace(None, &self.phrase);
        self.password.clear();
        self.phrase.clear();
        self.send_submit();
    }

    fn send_submit(&mut self) {
        if let Some(command) = self.form.submit() {
            let _ = self.ui.commands.try_send(command);
        }
    }

    /// The «Cronologia cifrata» step is open: signed in, recovery offered, being checked or failed.
    pub fn recovering(&self) -> bool {
        !self.reconnecting && recovery_open(self.form.recovery())
    }

    pub fn defer_recovery(&mut self) {
        let Some(source) = self.form.source() else { return };
        let command = if self.form.recovery_key().is_some() {
            self.form.confirm_saved_source(source)
        } else {
            self.form.defer_source(source)
        };
        if let Some(command) = command && self.ui.commands.try_send(command).is_err() {
            self.form.apply(SignInEvent::Failed(signin::SignInError::NoSession));
        }
    }

    pub fn setup_recovery(&mut self) {
        if let Some(command) = self.form.source().and_then(|source| self.form.setup_source(source))
            && self.ui.commands.try_send(command).is_err()
        {
            self.form.apply_setup(signin::SetupEvent::Failed(signin::SetupFailure::Other));
        }
    }

    /// Sends the recovery key typed in `phrase`; it never stays in the form.
    pub fn recover(&mut self) {
        self.form.phrase.replace(None, &self.phrase);
        self.phrase.clear();
        if let Some(command) = self.form.source().and_then(|src| self.form.recover_source(src)) {
            let _ = self.ui.commands.try_send(command);
        }
    }

    /// Seconds recorded so far, for the composer the recording belongs to.
    pub fn recording(&self, target: &Target) -> Option<u64> {
        self.recorder.as_ref().filter(|_| self.record_target == *target).map(|r| r.elapsed_secs())
    }

    /// One microphone: a second start (the other composer) while a note is being recorded does nothing.
    pub fn start_recording(&mut self, target: Target, ctx: &egui::Context) {
        if self.recorder.is_some() { return; }
        #[cfg(target_os = "android")]
        if !crate::pick::mic_allowed() { return self.mic_pending = Some(target); } // first tap: the prompt is up; poll() answers
        match matrix_desktop::voice_recorder::Recorder::start(self.upload_limit.unwrap_or(50 << 20), { let ctx = ctx.clone(); move || ctx.request_repaint() }) {
            Ok(recorder) => {
                self.record_target = target;
                self.recorder = Some(recorder);
                self.notice = None;
            }
            // First tap: the permission prompt is up; poll() restarts after «Consenti».
            Err(matrix_desktop::voice_recorder::PERMISSION_PENDING) => self.mic_pending = Some(target),
            Err(error) => self.notice = Some(error.to_owned()),
        }
    }

    /// Ends the recording; `send` puts the note out like «Invia nota», otherwise it is thrown away.
    pub fn stop_recording(&mut self, send: bool) {
        let Some(recorder) = self.recorder.take() else { return };
        let (samples, rate) = recorder.finish();
        if !send {
            return;
        }
        match matrix_desktop::voice_attachment(&samples, rate, self.upload_limit.unwrap_or(50 << 20)) {
            Some(note) => { let target = self.record_target.clone(); self.send_voice(target, note); }
            None => self.notice = Some(i18n::t("No audio recorded").to_owned()),
        }
    }

    /// The finished note goes out from the composer that recorded it. A thread or window closed meanwhile: it has nowhere to go and is dropped.
    fn send_voice(&mut self, target: Target, note: matrix_engine::sending::Attachment) {
        self.set_voice(&target, note.filename, note.data, note.voice);
        match target {
            Target::Thread => self.send_thread(String::new()),
            Target::Room => self.send(String::new()),
            Target::Window(scope) => if let Some(voice) = self.slot(&Target::Window(scope.clone())).and_then(Option::take) { self.send_to(scope, String::new(), Some(voice), Vec::new()) },
        }
    }

    /// Play / pause of a voice note; the first press downloads and decodes it, which starts it.
    pub fn play_audio(&mut self, id: EventId) {
        if let Some((current, out)) = &mut self.audio
            && *current == id
        {
            out.player().lock().unwrap_or_else(|e| e.into_inner()).toggle();
            out.sync();
        } else if let Some(scope) = self.media_scope(&id) {
            self.audio = None;
            if self.audio_seek.as_ref().is_some_and(|s| s.id != id) { self.audio_seek = None; }
            self.media.request_audio(scope, id);
        }
    }

    /// Click or drag on a note's waveform; `frac` is 0..=1 along it. A note not loaded yet is downloaded
    /// and the gesture waits for it (`audio_seek`); a release during the download plays from where it ended.
    pub fn scrub_audio(&mut self, id: &EventId, frac: f32, phase: crate::timeline::Scrub) {
        use crate::timeline::Scrub::*;
        if self.audio.as_ref().is_none_or(|(current, _)| current != id) {
            if PendingSeek::track(&mut self.audio_seek, id, frac, phase) && let Some(scope) = self.media_scope(id) {
                self.audio = None; // as play_audio does for another note
                self.media.request_audio(scope, id.clone());
            }
            return;
        }
        let Some((_, out)) = &mut self.audio else { return };
        let player = out.player();
        let mut p = player.lock().unwrap_or_else(|e| e.into_inner());
        let secs = matrix_desktop::audio_player::x_to_secs(frac, 1., p.duration_ms() as f32 / 1000.);
        match phase {
            Start => { p.begin_scrub(); p.seek_secs(secs); }
            Move | Click => p.seek_secs(secs),
            End => { if !frac.is_nan() { p.seek_secs(secs); } p.end_scrub(); }
        }
        drop(p);
        out.sync();
    }

    /// (note, playing, progress, waveform) of the loaded note.
    pub fn audio_now(&self) -> Option<(EventId, bool, f32, Vec<f32>)> {
        let (id, out) = self.audio.as_ref()?;
        let p = out.player();
        let p = p.lock().unwrap_or_else(|e| e.into_inner());
        Some((id.clone(), p.is_playing(), p.progress(), self.audio_wave.clone()))
    }

    pub fn status(&self) -> FormStatus {
        let status = self.form.status();
        if self.reconnecting && !matches!(status, FormStatus::Failed(_) | FormStatus::Prompt(matrix_engine::signin::SignInPrompt { error: Some(_), .. })) {
            if let Some(account) = self.account { return FormStatus::Authenticated(account); }
        }
        status
    }
}

/// A waveform gesture on a note that is still downloading.
struct PendingSeek { id: EventId, frac: f32, held: bool }

impl PendingSeek {
    /// A gesture on a note that is not loaded. True: it begins a new one (the caller requests the download).
    /// The tail (Move/End) of a gesture that was never tracked does nothing.
    fn track(slot: &mut Option<Self>, id: &EventId, frac: f32, phase: crate::timeline::Scrub) -> bool {
        use crate::timeline::Scrub::*;
        if let Some(s) = slot.as_mut().filter(|s| s.id == *id) {
            s.update(frac, phase);
            return false;
        }
        if !matches!(phase, Start | Click) { return false; }
        let mut s = Self { id: id.clone(), frac, held: false };
        s.update(frac, phase);
        *slot = Some(s);
        true
    }

    /// `id` just finished loading (or failed): its gesture is taken; one for another note stays for its own answer.
    fn land(slot: &mut Option<Self>, id: &EventId) -> Option<Self> {
        slot.take_if(|s| s.id == *id)
    }

    fn update(&mut self, frac: f32, phase: crate::timeline::Scrub) {
        use crate::timeline::Scrub::*;
        if !frac.is_nan() { self.frac = frac; } // a release outside the window keeps the last position
        self.held = matches!(phase, Start | Move);
    }

    /// The note just decoded: seek like the live gesture would; a finger still down mutes until its End arrives.
    fn apply(&self, p: &mut matrix_desktop::audio_player::Player) {
        let secs = matrix_desktop::audio_player::x_to_secs(self.frac, 1., p.duration_ms() as f32 / 1000.);
        if self.held { p.begin_scrub(); }
        p.seek_secs(secs);
    }
}

/// Hands `queue` to the engine in order until it refuses (Full/Busy: the rest stays, in order). Returns the ids dropped
/// because the engine is gone. The sender is told whether the queue still holds writes, so the updater waits for them.
fn flush_requests(
    queue: &mut std::collections::VecDeque<matrix_engine::sending::SendRequest>,
    tx: &mut matrix_engine::Sender<matrix_engine::sending::SendRequest>,
) -> Vec<matrix_domain::TransactionId> {
    let mut closed = Vec::new();
    while let Some(request) = queue.pop_front() {
        match tx.try_send(request) {
            Ok(()) => {}
            Err(matrix_engine::TrySendError::Full(r) | matrix_engine::TrySendError::Busy(r)) => {
                queue.push_front(r);
                break;
            }
            Err(matrix_engine::TrySendError::Closed(r)) => closed.push(r.transaction_id),
        }
    }
    tx.hold(!queue.is_empty());
    closed
}

#[cfg(test)]
mod pending_seek_tests {
    use super::*;
    use crate::timeline::Scrub::*;
    use matrix_desktop::audio_player::Player;

    fn note() -> Player { Player::new(vec![0.; 10_000], 1000) } // 10 s
    fn id(s: &str) -> EventId { EventId::new(s) }

    #[test]
    fn a_click_on_an_unloaded_note_starts_it_from_that_point() {
        let mut slot = None;
        assert!(PendingSeek::track(&mut slot, &id("$a"), 0.5, Click), "asks for the download");
        let mut p = note();
        PendingSeek::land(&mut slot, &id("$a")).unwrap().apply(&mut p);
        assert!(p.is_playing());
        assert!((p.progress() - 0.5).abs() < 1e-3);
    }

    #[test]
    fn a_drag_still_down_when_the_note_lands_stays_muted_until_release() {
        let mut slot = None;
        assert!(PendingSeek::track(&mut slot, &id("$a"), 0.2, Start));
        assert!(!PendingSeek::track(&mut slot, &id("$a"), 0.7, Move), "one download per gesture");
        let mut p = note();
        PendingSeek::land(&mut slot, &id("$a")).unwrap().apply(&mut p);
        assert!(!p.is_playing());
        assert!((p.progress() - 0.7).abs() < 1e-3);
        p.seek_secs(8.); p.end_scrub(); // End arrives on the loaded note
        assert!(p.is_playing());
    }

    #[test]
    fn a_release_during_the_download_plays_from_the_release_point() {
        let mut slot = None;
        PendingSeek::track(&mut slot, &id("$a"), 0.2, Start);
        PendingSeek::track(&mut slot, &id("$a"), 0.9, End);
        let mut p = note();
        PendingSeek::land(&mut slot, &id("$a")).unwrap().apply(&mut p);
        assert!(p.is_playing() && (p.progress() - 0.9).abs() < 1e-3);
        // Released outside the window (NaN): the last position stays.
        PendingSeek::track(&mut slot, &id("$a"), 0.4, Start);
        PendingSeek::track(&mut slot, &id("$a"), f32::NAN, End);
        let mut p = note();
        PendingSeek::land(&mut slot, &id("$a")).unwrap().apply(&mut p);
        assert!(p.is_playing() && (p.progress() - 0.4).abs() < 1e-3);
    }

    #[test]
    fn another_note_replaces_the_gesture_and_a_stale_answer_drops_it() {
        let mut slot = None;
        PendingSeek::track(&mut slot, &id("$a"), 0.2, Click);
        assert!(PendingSeek::track(&mut slot, &id("$b"), 0.6, Click), "the other note asks for its own download");
        assert!(PendingSeek::land(&mut slot, &id("$a")).is_none(), "a's answer is stale");
        let mut p = note();
        PendingSeek::land(&mut slot, &id("$b")).unwrap().apply(&mut p);
        assert!((p.progress() - 0.6).abs() < 1e-3, "b keeps its own gesture");
        // The tail of a gesture that was never tracked (note already playing elsewhere / dropped) does nothing.
        assert!(!PendingSeek::track(&mut slot, &id("$c"), 0.5, End));
        assert!(!PendingSeek::track(&mut slot, &id("$c"), 0.5, Move));
        assert!(slot.is_none());
    }

    #[test]
    fn a_failed_load_drops_its_gesture() {
        let mut slot = None;
        PendingSeek::track(&mut slot, &id("$a"), 0.5, Click);
        assert!(PendingSeek::land(&mut slot, &id("$a")).is_some() && slot.is_none());
    }
}


fn recovery_open(state: Option<RecoveryState>) -> bool {
    matches!(state, Some(RecoveryState::Offered | RecoveryState::Pending | RecoveryState::Failed(_) | RecoveryState::Unsupported))
}

/// A click on a sender: the card stands alone and the info panel goes off, remembered only by the first click.
pub fn open_from_chat(chat: Option<bool>, info: bool) -> (Option<bool>, bool) {
    (Some(chat.unwrap_or(info)), false)
}

/// State of a card opened from a message: (chat card, card, info panel) after one settle.
fn settle_chat_card<T>(chat: Option<bool>, card: Option<T>, info: bool, other_panel: bool) -> (Option<bool>, Option<T>, bool) {
    match chat {
        None => (None, card, info),
        Some(_) if other_panel => (None, None, info),
        Some(_) if info => (None, card, info), // the user opened the info panel: the card now belongs to it
        Some(was) if card.is_none() => (None, None, was),
        Some(_) => (chat, card, info),
    }
}

/// The viewer on the chat's first pictures asks for older history; on the shared-media grid never (the grid has its own passes).
fn viewer_asks_older(shared: bool, asked_at: Option<std::time::Instant>, viewer: Option<(&crate::viewer::Viewer, Vec<crate::viewer::Item>)>) -> bool {
    !shared && asked_at.is_none_or(|t| t.elapsed() >= VIEWER_PAGE_PAUSE) && viewer.is_some_and(|(v, items)| v.near_start(&items))
}

#[test]
fn the_viewer_opened_from_the_shared_grid_never_pages_the_chat() {
    let item = |id: &str| crate::viewer::Item { id: EventId::new(id), video: false, name: String::new() };
    let items = vec![item("$new"), item("$b"), item("$old")];
    let viewer = crate::viewer::Viewer::new(EventId::new("$new"), false, String::new());
    assert!(viewer_asks_older(false, None, Some((&viewer, items.clone()))), "chat: first picture asks");
    assert!(!viewer_asks_older(true, None, Some((&viewer, items))), "grid: first picture does not");
}

#[test]
fn a_chat_card_never_opens_the_info_panel() {
    assert_eq!(open_from_chat(None, false), (Some(false), false));
    assert_eq!(open_from_chat(None, true), (Some(true), false), "replaces the open panel");
    assert_eq!(open_from_chat(Some(true), false), (Some(true), false), "a second click keeps what the first remembered");
}

#[test]
fn chat_card_gives_the_info_panel_back() {
    assert_eq!(settle_chat_card(Some(false), Some(1), false, false), (Some(false), Some(1), false), "card on screen, alone");
    assert_eq!(settle_chat_card(Some(false), None::<u8>, false, false), (None, None, false), "closed: no panel as before");
    assert_eq!(settle_chat_card(Some(true), None::<u8>, false, false), (None, None, true), "closed: info panel back");
    assert_eq!(settle_chat_card(Some(true), Some(1), true, false), (None, Some(1), true), "panel opened over the card: the card is the panel's");
    assert_eq!(settle_chat_card(Some(true), Some(1), false, true), (None, None, false), "search or thread opened: the card goes");
    assert_eq!(settle_chat_card(None, None::<u8>, true, false), (None, None, true), "info panel opened by the user stays");
}

pub(crate) fn append_profile_mention(draft: &mut String, mentions: &mut Vec<matrix_engine::sending::Mention>, user_id: String, name: &str) {
    if !draft.is_empty() && !draft.ends_with(char::is_whitespace) { draft.push(' '); }
    let label = format!("@{}", name.trim_start_matches('@'));
    draft.push_str(&label);
    draft.push(' ');
    mentions.push(matrix_engine::sending::Mention { user_id, label });
}

#[test]
fn profile_mention_preserves_draft_and_user() {
    let mut draft = "Ciao".to_owned();
    let mut mentions = Vec::new();
    append_profile_mention(&mut draft, &mut mentions, "@alice:example.org".into(), "@Àlice");
    assert_eq!(draft, "Ciao @Àlice ");
    assert_eq!(mentions[0].user_id, "@alice:example.org");
    assert_eq!(mentions[0].label, "@Àlice");
}

/// How often the open DM peer's presence is re-read; the dot in the list trusts a value for at most twice this.
const PRESENCE_EVERY: std::time::Duration = std::time::Duration::from_secs(60);
/// Ours while the Account page is open; also longer than the server's 10 s limit, so a delayed set is not read back stale.
const OWN_STATUS_EVERY: std::time::Duration = std::time::Duration::from_secs(15);

/// DM peers' presence: when it was asked and what the server said (None = nothing to show).
pub type Presences = std::collections::HashMap<String, (std::time::Instant, Option<matrix_engine::presence::Presence>)>;

/// A peer's presence is due when never asked or asked `every` ago.
fn presence_due(entry: Option<&(std::time::Instant, Option<matrix_engine::presence::Presence>)>, now: std::time::Instant, every: std::time::Duration) -> bool {
    entry.is_none_or(|(at, _)| now.duration_since(*at) >= every)
}

/// The peer is online right now (a dot on the avatar); a free function so the list can borrow the field next to the sidebar.
pub fn is_online(presence: &Presences, user: Option<&str>) -> bool { is_online_at(presence, user, std::time::Instant::now()) }

/// Only a fresh value counts: chats no longer open are not re-read, so an old «online» must not stay lit.
fn is_online_at(presence: &Presences, user: Option<&str>, now: std::time::Instant) -> bool {
    user.and_then(|u| presence.get(u)).is_some_and(|(at, p)| *p == Some(matrix_engine::presence::Presence::Online) && now.duration_since(*at) < 2 * PRESENCE_EVERY)
}

/// Room-directory answers name their term (engine `SearchState`): one for a term no longer typed is stale.
fn accept_room_answer(answer: Option<&str>, typed: &str) -> bool {
    answer.is_none_or(|t| t == typed.trim())
}

/// User-search answers carry no term, so order decides: after a new request, anything but its
/// first Searching/Idle is an older query's answer. shortcut: a coalesced Searching would leave the gate shut until the next keystroke.
fn accept_user_answer(gate: &mut bool, state: &matrix_engine::operations::SearchState) -> bool {
    use matrix_engine::operations::SearchState as S;
    if matches!(state, S::Searching | S::Idle) {
        *gate = false;
        return true;
    }
    !*gate
}

mod unread;
mod date;
#[cfg(test)]
mod thread_tests;
#[cfg(test)]
mod shared_resume_tests;
#[cfg(test)]
mod shared_reopen_tests;
#[cfg(test)]
mod shared_cache_tests;
#[cfg(test)]
mod shared_jump_tests;
#[cfg(test)]
mod viewer_state_tests;
#[cfg(test)]
mod viewer_sound_tests;
#[cfg(test)]
mod viewer_paging_tests;
#[cfg(test)]
mod viewer_anim_tests;

/// How long after a tap its call row may still turn out to be live (the membership comes with the first sync).
#[cfg(feature = "calls")]
const TAP_CALL_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// How long a tapped hit waits for its room to show in the list of the account that just came forward.
const HIT_WAIT: std::time::Duration = std::time::Duration::from_secs(30);
/// How long a tapped notification waits for the sync before its message is opened on its own.
const TAP_SYNC_WAIT: std::time::Duration = std::time::Duration::from_secs(3);
/// A tapped notification and the check of a link's event give up after this.
const LINK_LIMIT: std::time::Duration = std::time::Duration::from_secs(45);
impl Session {
    /// The room list is the truth, also when empty: the share index may drop what it no longer lists (main.rs).
    #[cfg(any(test, target_os = "ios", target_os = "android"))]
    pub(crate) fn room_list_arrived(&self) -> bool {
        !self.sidebar.rooms().is_empty() || self.left_any || self.sync == Some(RoomSyncStatus::Ready)
    }

    /// Time left until the link's jump hits `LINK_LIMIT` (the repaint that lets the error line out on an idle UI).
    pub(crate) fn link_wake(&self) -> Option<std::time::Duration> {
        self.link_started.map(|t| LINK_LIMIT.saturating_sub(t.elapsed()))
    }
}
fn link_expired(waited: std::time::Duration) -> bool {
    waited >= LINK_LIMIT
}
/// A tapped notification waits `LINK_LIMIT` from when the room list is there: a cold start (sign-in, recovery, first sync) can outlast it.
// shortcut: an account with no rooms at all waits without the error line; use a «list loaded» flag if the sidebar gets one.
fn click_wait_over(since: &mut std::time::Instant, now: std::time::Instant, list_ready: bool) -> bool {
    if !list_ready {
        *since = now;
    }
    now.duration_since(*since) >= LINK_LIMIT
}
/// A tapped notification is often newer than what has synced: only a failed page or the time limit gives up.
fn tap_unavailable(status: matrix_desktop::HistoryStatus, found: bool, waited: std::time::Duration) -> bool {
    !found && (matches!(status, matrix_desktop::HistoryStatus::Failed) || link_expired(waited))
}

/// A saved position whose row is not loaded: wait for the saved page and the full one (both can come after the first), page back up to a cap, give up when history ends or fails.
fn restore_gave_up(status: matrix_desktop::HistoryStatus, pages: u8, waited: std::time::Duration) -> bool {
    use matrix_desktop::HistoryStatus::*;
    pages >= 12 || matches!(status, Failed) || (matches!(status, Start) && (pages >= 2 || waited.as_secs() >= 3))
}

/// Start-up reopening of the saved room `want` ends when it is on screen, when the user opened a room themselves
/// (the list's own first pick, moved or not by later diffs, is not a choice), or after a while (a room that left the list must not pop up later).
fn restore_over(want: &str, now: Option<&str>, user_picked: bool, waited: std::time::Duration) -> bool {
    now == Some(want) || user_picked || waited > std::time::Duration::from_secs(20)
}

/// What the media of the rows ask for: `files` to fetch (video and file originals), `videos` to mark, `wanted` thumbnails.
#[derive(Default, Debug, PartialEq)]
struct MediaPick {
    videos: Vec<EventId>,
    wanted: Vec<EventId>,
    files: Vec<(EventId, matrix_desktop::auto_download::Kind)>,
}

fn media_size(e: &matrix_desktop::DemoEvent) -> Option<u64> {
    e.attachment_size.or_else(|| e.media.as_ref()?.sticker.as_ref()?.size.map(u64::from))
}

/// The room (scope) whose rows hold `id`.
fn owner_of<'a, 'b>(id: &EventId, mut rooms: impl Iterator<Item = (&'a matrix_domain::RoomScope, impl Iterator<Item = &'b EventId>)>) -> Option<&'a matrix_domain::RoomScope> {
    rooms.find_map(|(scope, mut ids)| ids.any(|i| i == id).then_some(scope))
}

/// Only rows on screen trigger originals according to settings; thumbnails remain independent of that policy.
/// A video's poster and a sticker are always candidates.
fn pick_media<'a>(
    events: impl Iterator<Item = &'a matrix_desktop::DemoEvent>,
    on_screen: &std::collections::HashSet<&EventId>,
    policy: matrix_desktop::auto_download::AutoDownload,
    net: matrix_desktop::auto_download::Network,
    _fetched: impl Fn(&EventId) -> bool,
) -> MediaPick {
    use matrix_desktop::auto_download::{Decision, Kind};
    let mut out = MediaPick::default();
    for e in events {
        let (Some(media), TimelineId::Server(id)) = (&e.media, &e.id.id) else { continue };
        let sticker = e.text.is_empty() && media.label == "Sticker";
        let shown = on_screen.contains(id);
        let fetch = !sticker && shown && policy.decide(Kind::of(media.kind).unwrap_or(Kind::File), net, e.attachment_size) == Decision::Fetch;
        match media.kind {
            MediaKind::Video => {
                out.videos.push(id.clone());
                if fetch { out.files.push((id.clone(), Kind::Video)); }
            }
            MediaKind::File => {
                if fetch { out.files.push((id.clone(), Kind::File)); }
                continue;
            }
            MediaKind::Image => {
                if shown && !sticker && policy.original_allowed(Kind::Photo, net, e.attachment_size) {
                    out.files.push((id.clone(), Kind::Photo));
                }
            }
            _ => continue,
        }
        if media.kind == MediaKind::Video || sticker || shown {
            out.wanted.push(id.clone());
        }
    }
    out
}

#[cfg(test)]
mod media_pick_tests {
    use super::*;
    use matrix_desktop::auto_download::{AutoDownload, Kind, Limit, Network};

    fn pick(events: &[matrix_desktop::DemoEvent], seen: &[&str], policy: AutoDownload, fetched: &[&str]) -> MediaPick {
        let ids: Vec<EventId> = seen.iter().map(|s| EventId::new(*s)).collect();
        let on_screen = ids.iter().collect();
        pick_media(events.iter(), &on_screen, policy, Network::Wifi, |id| fetched.contains(&id.as_str()))
    }

    #[test]
    fn allowed_photo_original_is_prefetched_but_never_and_offscreen_are_not() {
        let photo = crate::timeline::test_media("$photo", MediaKind::Image, "Image", Some(1 << 20));
        let rows = [photo];
        let allowed = AutoDownload::default();
        assert_eq!(pick(&rows, &["$photo"], allowed, &[]).files, [(EventId::new("$photo"), Kind::Photo)]);
        assert!(pick(&rows, &[], allowed, &[]).files.is_empty());
        let mut never = allowed;
        never.set(Kind::Photo, Network::Wifi, Limit::Never);
        assert!(pick(&rows, &["$photo"], never, &[]).files.is_empty());
    }

    #[test]
    fn media_is_fetched_for_rows_on_screen_only_and_as_far_as_the_settings_go() {
        use MediaKind::{File, Image, Video};
        let id = |s: &str| EventId::new(s);
        let rows = [crate::timeline::test_media("$file", File, "File", Some(1 << 20)), crate::timeline::test_media("$photo", Image, "Image", Some(1 << 20))];
        assert_eq!(pick(&rows, &[], AutoDownload::default(), &[]), MediaPick::default(), "off screen: no fetch, no thumbnail");
        let on = pick(&rows, &["$file", "$photo"], AutoDownload::default(), &[]);
        assert_eq!(on.files, [(id("$file"), Kind::File), (id("$photo"), Kind::Photo)], "originals under the limit on screen");
        assert_eq!(on.wanted, [id("$photo")]);
        let big = [crate::timeline::test_media("$file", File, "File", Some(100 << 20))];
        assert!(pick(&big, &["$file"], AutoDownload::default(), &[]).files.is_empty(), "over the limit: the button's");
        // Never still allows thumbnails, but not automatic originals.
        let mut never = AutoDownload::default();
        never.set(Kind::Photo, Network::Wifi, Limit::Never);
        assert_eq!(pick(&rows, &["$photo"], never, &[]).wanted, [id("$photo")]);
        assert_eq!(pick(&rows, &["$photo"], never, &["$photo"]).wanted, [id("$photo")]);
        assert!(pick(&rows, &[], never, &["$photo"]).wanted.is_empty(), "and still only on screen");
        // A video's poster and a sticker always, the video's original only on screen.
        let rows = [crate::timeline::test_media("$video", Video, "Video", Some(1 << 20)), crate::timeline::test_media("$sticker", Image, "Sticker", None)];
        let off = pick(&rows, &[], never, &[]);
        assert_eq!((off.videos, off.wanted, off.files), (vec![id("$video")], vec![id("$video"), id("$sticker")], vec![]));
        assert_eq!(pick(&rows, &["$video", "$sticker"], never, &[]).files, [(id("$video"), Kind::Video)]);
    }
}

#[cfg(test)]
mod members_block_tests {
    use crate::info::{MembersBlock::*, members_block};

    #[test]
    fn a_failed_members_read_ends_in_the_error_never_in_an_endless_spinner() {
        assert_eq!(members_block(false, true), Failed);
        assert_eq!(members_block(false, false), Loading);
        assert_eq!(members_block(true, true), List);
    }
}

#[cfg(test)]
mod stale_tests {
    use super::*;

    use matrix_engine::operations::SearchState as S;

    #[test]
    fn saved_room_is_reopened_unless_the_user_chose_or_time_passed() {
        let s = std::time::Duration::from_secs;
        assert!(!restore_over("!last", Some("!first"), false, s(1)));
        // the list's pick moved to another room by itself (a diff): still waiting
        assert!(!restore_over("!last", Some("!other"), false, s(1)));
        assert!(restore_over("!last", Some("!first"), true, s(1)));
        assert!(restore_over("!last", Some("!last"), false, s(1)));
        assert!(restore_over("!last", Some("!first"), false, s(21)));
    }

    #[test]
    fn saved_position_waits_for_both_emissions_then_gives_up() {
        use matrix_desktop::HistoryStatus::*;
        let s = std::time::Duration::from_secs;
        assert!(!restore_gave_up(Start, 1, s(0))); // saved page lacks the anchor, the full one is still to come
        assert!(!restore_gave_up(More, 5, s(30)));
        assert!(restore_gave_up(Start, 2, s(0)));
        assert!(restore_gave_up(Start, 1, s(3)));
        assert!(restore_gave_up(More, 12, s(0)));
        assert!(restore_gave_up(Failed, 1, s(0)));
    }

    #[test]
    fn recovery_screen_stays_open_for_first_setup_and_closes_after_confirmation() {
        assert!(recovery_open(Some(RecoveryState::Unsupported)));
        assert!(recovery_open(Some(RecoveryState::Offered)));
        assert!(!recovery_open(Some(RecoveryState::Deferred)));
        assert!(!recovery_open(Some(RecoveryState::Recovered)));
    }

    #[test]
    fn setup_key_requires_explicit_saved_confirmation() {
        use matrix_engine::signin::{SetupEvent, SignInCommand};
        let mut form = SignInForm::default();
        form.apply(SignInEvent::Recovery(RecoveryState::Unsupported));
        assert!(matches!(form.setup_source(form.source().unwrap()), Some(SignInCommand::SetupRecovery)));
        assert!(form.source().is_none());
        form.apply_setup(SetupEvent::Ready(matrix_engine::recovery::RecoverySecret::fixture("fixture key")));
        assert_eq!(form.recovery_key(), Some("fixture key"));
        let source = form.source().unwrap();
        assert!(form.defer_source(source).is_none());
        assert!(matches!(form.confirm_saved_source(source), Some(SignInCommand::DeferRecovery)));
        assert!(form.recovery_key().is_none());
    }

    #[test]
    fn older_answers_are_dropped() {
        assert!(accept_room_answer(Some("caf"), " caf "));
        assert!(!accept_room_answer(Some("ca"), "caf"));
        assert!(accept_room_answer(None, "caf"));
        let mut gate = true;
        assert!(!accept_user_answer(&mut gate, &S::NoResults));
        assert!(accept_user_answer(&mut gate, &S::Searching));
        assert!(accept_user_answer(&mut gate, &S::NoResults));
    }
}

#[cfg(test)]
mod outgoing_queue_tests {
    use super::*;
    use matrix_engine::sending::{Attachment, SendRequest};
    use std::{collections::VecDeque, num::NonZeroUsize, sync::Mutex};

    static SERIAL: Mutex<()> = Mutex::new(()); // the send guard is process-wide

    fn req(id: &str, body: &str, file: bool, poll: bool) -> SendRequest {
        SendRequest {
            sticker: None,
            scope: matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!r:test") },
            transaction_id: matrix_domain::TransactionId::new(id),
            body: body.into(),
            attachment: file.then(|| Attachment { filename: format!("{id}.png"), data: vec![1], ..Default::default() }),
            poll: poll.then(|| matrix_domain::PollDraft { question: "q".into(), answers: vec!["a".into(), "b".into()], multiple: false, disclosed: true }),
            mentions: Vec::new(),
        }
    }

    /// Album of two files with caption, then a poll; the route takes two at a time and, once, is closed by the updater.
    #[test]
    fn busy_full_and_restart_keep_files_caption_and_poll_in_order_and_block_the_updater() {
        let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (mut tx, mut rx) = matrix_engine::bounded_writes(NonZeroUsize::new(2).unwrap(), |_| true);
        let mut queue: VecDeque<_> = [req("a", "", true, false), req("b", "caption", true, false), req("c", "", false, true)].into();
        assert!(flush_requests(&mut queue, &mut tx).is_empty());
        assert_eq!(queue.len(), 1, "Full: the poll waits");
        assert!(matrix_engine::lock_for_update().is_none(), "the UI still holds the poll");
        let ids = |rx: &mut matrix_engine::Receiver<SendRequest>| std::iter::from_fn(|| rx.try_recv().ok()).map(|r| r.transaction_id.as_str().to_owned()).collect::<Vec<_>>();
        assert_eq!(ids(&mut rx), ["a", "b"]);
        assert!(matrix_engine::lock_for_update().is_none(), "poll still waiting after the engine drained the others");
        // Free again: the poll goes through, text and attachments intact.
        assert!(flush_requests(&mut queue, &mut tx).is_empty() && queue.is_empty());
        let last = rx.try_recv().unwrap();
        assert!(last.poll.is_some() && last.transaction_id.as_str() == "c");
        assert!(rx.try_recv().is_err());
        // The updater closes the gate: Busy, everything stays queued and the updater cannot have missed it.
        let lock = matrix_engine::lock_for_update().expect("idle");
        queue.extend([req("d", "text", true, false), req("e", "", false, true)]);
        assert!(flush_requests(&mut queue, &mut tx).is_empty());
        assert_eq!(queue.iter().map(|r| (r.transaction_id.as_str(), r.body.as_str(), r.attachment.is_some(), r.poll.is_some())).collect::<Vec<_>>(),
            [("d", "text", true, false), ("e", "", false, true)]);
        drop(lock); // the install failed
        assert!(flush_requests(&mut queue, &mut tx).is_empty() && queue.is_empty());
        assert_eq!(ids(&mut rx), ["d", "e"]);
        assert!(rx.try_recv().is_err());
        drop(tx);
    }

    #[test]
    fn a_closed_route_reports_the_dropped_ids_and_releases_the_updater() {
        let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (mut tx, rx) = matrix_engine::bounded_writes(NonZeroUsize::new(2).unwrap(), |_| true);
        drop(rx);
        let mut queue: VecDeque<_> = [req("x", "", true, false)].into();
        let closed = flush_requests(&mut queue, &mut tx);
        assert_eq!(closed.len(), 1);
        assert!(queue.is_empty());
        assert!(matrix_engine::lock_for_update().is_some(), "nothing held after the drop");
    }
}

/// «Esci» of a room: the confirmation modal, the request only on confirm, the removal only on the server's ok.
#[cfg(test)]
mod leave_tests {
    use super::*;

    use eframe::egui;
    use matrix_domain::{AccountId, RoomId, RoomScope};
    use matrix_engine::operations::OperationError;
    use matrix_engine::{RoomInfo, RoomListDiff, RoomSummary};

    pub(super) fn scope(id: &str) -> RoomScope { RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(id) } }

    // REGRESSION (secondary windows): a dropped animation is asked for with the scope of the room that shows it.
    #[test]
    fn reload_goes_to_the_room_that_shows_the_picture() {
        let (main, window) = (scope("main"), scope("window"));
        let (a, b) = (EventId::new("$a"), EventId::new("$b"));
        let rooms = [(&main, vec![&a]), (&window, vec![&b])];
        assert_eq!(owner_of(&b, rooms.iter().map(|(s, ids)| (*s, ids.iter().copied()))), Some(&window));
        assert_eq!(owner_of(&a, rooms.iter().map(|(s, ids)| (*s, ids.iter().copied()))), Some(&main));
        assert_eq!(owner_of(&EventId::new("$z"), rooms.iter().map(|(s, ids)| (*s, ids.iter().copied()))), None);
    }

    #[test]
    fn a_member_card_shows_local_data_then_each_answer_as_it_arrives() {
        use matrix_engine::operations::{Member, UserProfile};
        let mut s = session();
        let id = "@bob:t.invalid";
        s.draft_scope = Some(scope("!r:x"));
        let bob = Member { user_id: id.into(), name: "Bob".into(), avatar: Some("mxc://t.invalid/b".into()), role: Default::default() };
        s.members = Some(crate::members::MemberList::new(scope("!r:x"), vec![bob], "@me:t.invalid", &Default::default(), (0, 0, 0)));
        s.open_profile(id.into());
        let shown = |s: &Session| s.profile.as_ref().map(|(_, p)| (p.name.clone(), p.avatar.is_some(), p.verified, p.ignored)).expect("card");
        assert_eq!(shown(&s), ("Bob".into(), true, None, None), "local data before any answer");

        // The rights (which wait for `/members`) have not answered: identity and profile show all the same.
        assert!(s.handle_result(OperationResult::Identity { user_id: id.into(), verified: Some(true) }));
        let server = UserProfile { user_id: id.into(), name: "Robert".into(), avatar: None, verified: None, ignored: None };
        assert!(s.handle_result(OperationResult::Profile { user_id: id.into(), result: Ok(server) }));
        assert_eq!(shown(&s), ("Robert".into(), true, Some(true), None));
        assert!(s.handle_result(OperationResult::Ignored { user_id: id.into(), ignore: true, result: Ok(()) }));
        assert_eq!(shown(&s).3, Some(true));

        s.open_profile(id.into());
        assert!(s.handle_result(OperationResult::Profile { user_id: id.into(), result: Err(OperationError::Transport) }));
        assert_eq!(shown(&s).0, "Bob", "a failed read leaves the card as it was");
        assert!(s.profile_failed);
        s.open_profile(id.into());
        assert!(!s.profile_failed, "opening again clears the error");
        assert!(s.handle_result(OperationResult::Ignored { user_id: id.into(), ignore: false, result: Err(OperationError::Transport) }));
        assert!(s.profile_failed && shown(&s).3.is_none(), "an unreadable ignore list is an error line, not «off»");
    }

    #[test]
    fn the_room_cache_is_asked_once_and_never_with_the_switch_off() {
        let mut s = session();
        let (a, b) = (scope("a"), scope("b"));
        s.want_room_cache(&a);
        assert!(s.room_cache.is_none() && s.op_queue.is_empty(), "switch off: nothing asked, nothing kept");
        s.developer = true;
        s.want_room_cache(&a);
        s.want_room_cache(&a);
        assert_eq!(s.op_queue.len(), 1);
        assert!(s.handle_result(OperationResult::RoomCache { scope: b.clone(), cache: Some(Default::default()) }));
        assert!(s.room_cache.as_ref().is_some_and(|(_, c)| c.is_none()), "the answer of another room is dropped");
        assert!(s.handle_result(OperationResult::RoomCache { scope: a.clone(), cache: Some(Default::default()) }));
        assert!(s.room_cache.as_ref().is_some_and(|(_, c)| c.is_some()));
        s.want_room_cache(&b);
        assert_eq!(s.op_queue.len(), 2);
    }

    #[test]
    fn only_the_latest_json_choice_reaches_the_clipboard() {
        let ctx = crate::icons::test_context();
        for order in [["$a", "$b"], ["$b", "$a"]] {
            let mut s = session();
            for id in ["$a", "$b"] { s.request_json(scope("!r:x"), EventId::new(id)); }
            let mut copied = Vec::new();
            for id in order {
                let request = if id == "$a" { 1 } else { 2 };
                s.handle_result(OperationResult::EventJson { target: EventId::new(id), request, json: Some(id.to_string()) });
                let mut out = ctx.run_ui(Default::default(), |ui| { s.poll(ui.ctx(), false, false); });
                out.textures_delta.clear();
                for command in out.platform_output.commands {
                    if let egui::OutputCommand::CopyText(text) = command { copied.push(text); }
                }
            }
            assert_eq!(copied, ["$b"], "order={order:?}");
        }
    }

    #[test]
    fn json_choice_invalidates_pending_copy_and_ignores_late_none() {
        let ctx = crate::icons::test_context();
        let mut s = session();
        let target = EventId::new("$a");
        s.request_json(scope("!r:x"), target.clone());
        s.handle_result(OperationResult::EventJson { target: target.clone(), request: 1, json: Some("old".into()) });
        s.request_json(scope("!r:x"), target.clone());
        let mut out = ctx.run_ui(Default::default(), |ui| { s.poll(ui.ctx(), false, false); });
        out.textures_delta.clear();
        assert!(!out.platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(_))));
        s.handle_result(OperationResult::EventJson { target: target.clone(), request: 2, json: Some("new".into()) });
        s.handle_result(OperationResult::EventJson { target, request: 1, json: None });
        let mut out = ctx.run_ui(Default::default(), |ui| { s.poll(ui.ctx(), false, false); });
        out.textures_delta.clear();
        assert!(out.platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(text) if text == "new")));
    }

    #[test]
    fn room_state_and_event_json_share_the_latest_choice() {
        let ctx = crate::icons::test_context();
        let mut s = session();
        s.request_room_state(scope("!r:x"));
        s.request_json(scope("!r:x"), EventId::new("$a"));
        assert!(matches!(&s.op_queue[0], OperationCommand::RoomStateJson { request: 1, .. }));
        assert!(matches!(&s.op_queue[1], OperationCommand::EventJson { request: 2, .. }));
        s.handle_result(OperationResult::EventJson { target: EventId::new("$a"), request: 2, json: Some("event".into()) });
        s.handle_result(OperationResult::EventJson { target: EventId::new(""), request: 1, json: Some("state".into()) });
        let mut out = ctx.run_ui(Default::default(), |ui| { s.poll(ui.ctx(), false, false); });
        out.textures_delta.clear();
        assert!(out.platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(text) if text == "event")));
        s.request_room_state(scope("!r:x"));
        s.handle_result(OperationResult::EventJson { target: EventId::new(""), request: 3, json: Some("state".into()) });
        let mut out = ctx.run_ui(Default::default(), |ui| { s.poll(ui.ctx(), false, false); });
        out.textures_delta.clear();
        assert!(out.platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(text) if text == "state")));
    }

    #[test]
    fn the_engine_answer_with_a_source_waits_for_the_clipboard() {
        let mut s = session();
        s.request_json(scope("!r:x"), EventId::new("$a"));
        assert!(s.handle_result(OperationResult::EventJson { target: EventId::new("$a"), request: 1, json: Some("{}".into()) }));
        assert_eq!(s.json_copy.as_deref(), Some("{}"));
    }

    /// The debug label needs the video's bytes even where the app has no player for them.
    #[test]
    fn debug_mode_reads_a_video_the_app_cannot_play() {
        for developer in [false, true] {
            let mut s = session();
            s.developer = developer;
            s.draft_scope = Some(scope("a"));
            s.video = crate::video_ui::VideoUi::with(false, |_| Box::new(|_, _| panic!("no in-app player is opened")));
            s.open_viewer(EventId::new("$video"), true, "clip.mp4".into());
            let (mut tx, mut rx) = matrix_engine::bounded(std::num::NonZeroUsize::new(4).unwrap());
            s.media.flush(&mut tx);
            assert_eq!(matches!(rx.try_recv(), Ok(matrix_engine::media::MediaCommand::VideoBytes { .. })), developer);
            // A second video opened while that read is still running takes its place.
            s.open_viewer(EventId::new("$second"), true, "two.mp4".into());
            assert_eq!(s.media.video_bytes_pending().map(EventId::as_str), developer.then_some("$second"));
        }
    }

    /// The viewer covers the chat, so it draws the notice itself («Sound not supported» was never seen on a phone).
    #[test]
    fn a_notice_raised_under_the_viewer_is_drawn_over_it() {
        fn texts(shape: &egui::Shape, into: &mut Vec<String>) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| texts(s, into)),
                egui::Shape::Text(t) => into.push(t.galley.text().to_owned()),
                _ => {}
            }
        }
        let ctx = crate::icons::test_context();
        let mut s = session();
        s.draft_scope = Some(scope("a"));
        s.open_viewer(EventId::new("$video"), true, "v.mkv".into());
        s.notice = Some(i18n::t("Sound not supported").to_owned());
        let mut shown = Vec::new();
        for _ in 0..3 {
            let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 800.))), ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| s.show_viewer(ui.ctx()));
            out.textures_delta.clear();
            shown.clear();
            out.shapes.iter().for_each(|c| texts(&c.shape, &mut shown));
        }
        // The last shapes are the topmost ones.
        assert_eq!(shown.last().map(String::as_str), Some(i18n::t("Sound not supported")), "{shown:?}");
    }

    /// The format is known either way: only debug mode puts it on a viewer that failed.
    #[test]
    fn the_session_shows_the_format_label_only_in_debug_mode() {
        fn texts(shape: &egui::Shape, into: &mut Vec<String>) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| texts(s, into)),
                egui::Shape::Text(t) => into.push(t.galley.text().to_owned()),
                _ => {}
            }
        }
        for developer in [false, true] {
            let ctx = crate::icons::test_context();
            let mut s = session();
            s.developer = developer;
            s.draft_scope = Some(scope("a"));
            let id = EventId::new("$picture");
            s.open_viewer(id.clone(), false, "p.jpg".into());
            s.media.debug = true;
            s.media.apply(matrix_engine::media::MediaEvent::Format { event: id, format: matrix_engine::media::MediaFormat { mime: Some("image/jpeg"), ..Default::default() } });
            s.viewer.as_mut().unwrap().failed = true;
            let mut shown = Vec::new();
            for _ in 0..3 {
                let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 800.))), ..Default::default() };
                let mut out = ctx.run_ui(raw, |ui| s.show_viewer(ui.ctx()));
                out.textures_delta.clear();
                shown.clear();
                out.shapes.iter().for_each(|c| texts(&c.shape, &mut shown));
            }
            assert!(shown.iter().any(|t| t.contains("Cannot open")), "{shown:?}");
            assert_eq!(shown.iter().any(|t| t == "image/jpeg"), developer, "{shown:?}");
        }
    }

    #[test]
    fn viewer_starts_video_muted_for_cached_and_later_downloaded_bytes() {
        use matrix_desktop::video_backend::{Frame, Playback};
        use std::{cell::RefCell, rc::Rc};
        struct Player(Rc<RefCell<Vec<String>>>);
        impl Playback for Player {
            fn play(&self) { self.0.borrow_mut().push("play".into()); }
            fn pause(&self) {}
            fn mute(&self, muted: bool) { self.0.borrow_mut().push(format!("mute {muted}")); }
            fn set_looping(&self, _: bool) {}
            fn seek(&self, _: f64) {}
            fn position(&self) -> f64 { 0. }
            fn duration(&self) -> f64 { 5. }
            fn playing(&self) -> bool { true }
            fn failed(&self) -> bool { false }
            fn ended(&self) -> bool { false }
            fn frame(&self) -> Option<Frame> { None }
        }
        for cached in [true, false] {
            let mut s = session();
            s.draft_scope = Some(scope("a"));
            let log = Rc::new(RefCell::new(Vec::new()));
            let track = log.clone();
            s.video = crate::video_ui::VideoUi::with(true, move |bytes| Box::new(move |_, key| {
                bytes.borrow().contains_key(key).then(|| Box::new(Player(track.clone())) as Box<dyn Playback>)
            }));
            let event = EventId::new("$video");
            if cached { s.video.put(event.as_str(), vec![1u8].into()); }
            s.open_viewer(event.clone(), true, "clip.mp4".into());
            let ctx = crate::icons::test_context();
            if !cached {
                assert!(s.viewer.as_ref().unwrap().opening);
                s.drive_video(&ctx);
                let (mut tx, mut rx) = matrix_engine::bounded(std::num::NonZeroUsize::new(4).unwrap());
                s.media.flush(&mut tx);
                let matrix_engine::media::MediaCommand::VideoBytes { tag, event: asked } = rx.try_recv().unwrap() else { panic!("expected video bytes") };
                assert_eq!(asked, event);
                assert!(s.media.apply(matrix_engine::media::MediaEvent::VideoBytes { tag, event: asked, result: Ok(vec![1u8].into()) }));
            }
            s.drive_video(&ctx);
            assert_eq!(&*log.borrow(), &["mute true", "play"], "cached={cached}");
            assert!(!s.viewer.as_ref().unwrap().opening);
        }
    }

    /// «System player» is the user's choice: the tap goes straight to it, no viewer, and nothing before that tap. Without the
    /// preference a missing player never opens another app: the viewer shows its error line.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_tap_goes_to_the_system_player_only_when_the_preference_says_so() {
        let ctx = crate::icons::test_context();
        let no_player = || crate::video_ui::VideoUi::with(false, |_| Box::new(|_, _| panic!("no in-app player is opened")));
        let preference = || { let mut ui = crate::video_ui::VideoUi::with(true, |_| Box::new(|_, _| panic!("no in-app player is opened"))); ui.set_system(true); ui };
        for (name, video, external) in [("no backend", no_player as fn() -> crate::video_ui::VideoUi, false), ("preference", preference, true)] {
            let mut s = session();
            s.draft_scope = Some(scope("a"));
            s.video = video();
            s.video_seen = vec!["$clip".into()];
            s.drive_video(&ctx);
            assert!(s.file_request().is_none() && s.viewer.is_none(), "{name}: showing the bubble starts nothing");
            s.open_viewer(EventId::new("$clip"), true, "clip.webm".into());
            s.drive_video(&ctx);
            assert_eq!(s.file_request(), external.then_some(false), "{name}");
            assert_eq!(s.viewer.as_ref().map(|v| (v.failed, v.opening)), (!external).then_some((true, false)), "{name}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_tap_that_waits_for_the_probe_ends_on_the_error_line_when_there_is_no_helper() {
        let ctx = crate::icons::test_context();
        let mut s = session();
        s.draft_scope = Some(scope("a"));
        s.video = crate::video_ui::VideoUi::with(false, |_| Box::new(|_, _| panic!("no in-app player is opened")));
        s.video.settle_probe_unavailable();
        s.open_viewer(EventId::new("$clip"), true, "clip.webm".into());
        assert!(s.viewer.as_ref().unwrap().opening && s.file_request().is_none(), "waiting for the probe, nothing opened");
        s.drive_video(&ctx);
        let viewer = s.viewer.as_ref().expect("the viewer stays");
        assert_eq!((viewer.failed, viewer.opening, s.file_request()), (true, false, None));
    }

    /// The player is there but cannot play this clip (a codec is missing), at once or half way: the error line, never another app.
    #[test]
    fn a_clip_the_player_cannot_play_ends_on_the_error_line_and_opens_nothing() {
        use matrix_desktop::video_backend::{Frame, Playback};
        use std::{cell::Cell, rc::Rc};
        struct Player(Rc<Cell<bool>>);
        impl Playback for Player {
            fn play(&self) {}
            fn pause(&self) {}
            fn mute(&self, _: bool) {}
            fn set_looping(&self, _: bool) {}
            fn seek(&self, _: f64) {}
            fn position(&self) -> f64 { 0. }
            fn duration(&self) -> f64 { 5. }
            fn playing(&self) -> bool { true }
            fn failed(&self) -> bool { self.0.get() }
            fn ended(&self) -> bool { false }
            fn frame(&self) -> Option<Frame> { None }
        }
        for played_first in [false, true] {
            let mut s = session();
            s.draft_scope = Some(scope("a"));
            let fail = Rc::new(Cell::new(!played_first));
            let flag = fail.clone();
            s.video = crate::video_ui::VideoUi::with(true, move |bytes| Box::new(move |_, key| {
                bytes.borrow().contains_key(key).then(|| Box::new(Player(flag.clone())) as Box<dyn Playback>)
            }));
            let event = EventId::new("$clip");
            s.video.put(event.as_str(), vec![1u8].into());
            s.open_viewer(event, true, "clip.webm".into());
            let ctx = crate::icons::test_context();
            for _ in 0..3 { s.drive_video(&ctx); }
            fail.set(true);
            for _ in 0..3 { s.drive_video(&ctx); }
            let viewer = s.viewer.as_ref().expect("the viewer stays");
            assert_eq!((viewer.failed, s.file_request()), (true, None), "played_first={played_first}");
        }
    }

    /// The passing line is not enough: a viewer with no poster has to keep saying it has no pictures.
    #[test]
    fn a_viewer_whose_player_shows_no_pictures_keeps_saying_so() {
        use matrix_desktop::video_backend::{Frame, Playback};
        struct Blind;
        impl Playback for Blind {
            fn play(&self) {} fn pause(&self) {} fn mute(&self, _: bool) {} fn set_looping(&self, _: bool) {}
            fn seek(&self, _: f64) {} fn position(&self) -> f64 { 0. } fn duration(&self) -> f64 { 5. }
            fn playing(&self) -> bool { true } fn failed(&self) -> bool { false } fn ended(&self) -> bool { false }
            fn frame(&self) -> Option<Frame> { None }
            fn blind(&self) -> bool { true }
        }
        let mut s = session();
        s.draft_scope = Some(scope("a"));
        s.video = crate::video_ui::VideoUi::with(true, |bytes| Box::new(move |_, key| bytes.borrow().contains_key(key).then(|| Box::new(Blind) as Box<dyn Playback>)));
        let event = EventId::new("$clip");
        s.video.put(event.as_str(), vec![1u8].into());
        s.open_viewer(event, true, "clip.mkv".into());
        let ctx = crate::icons::test_context();
        for _ in 0..3 { s.drive_video(&ctx); }
        assert!(s.viewer.as_ref().expect("the viewer stays").blind);
    }

    /// The viewer on the first of the Videos tab's `ids`, with a player that ends when told to.
    struct Autoplay { _lock: std::sync::MutexGuard<'static, ()>, broken: std::rc::Rc<std::cell::RefCell<Vec<String>>>, s: Session, ctx: eframe::egui::Context, ended: std::rc::Rc<std::cell::Cell<bool>>, muted: std::rc::Rc<std::cell::Cell<bool>>, tx: matrix_engine::Sender<matrix_engine::media::MediaCommand>, rx: matrix_engine::Receiver<matrix_engine::media::MediaCommand> }

    fn shared_video(id: &str) -> matrix_engine::operations::SharedItem {
        matrix_engine::operations::SharedItem { event_id: id.into(), kind: matrix_engine::operations::SharedKind::Video, sender: "@a:s".into(), sender_name: "A".into(), ts: 0, name: String::new(), size: None, duration_ms: None, url: None, thread_root: None }
    }

    impl Autoplay {
        fn new(on: bool, ids: &[&str]) -> Self {
            use matrix_desktop::video_backend::{Frame, Playback};
            use std::{cell::Cell, rc::Rc};
            // The away test flips a global: the autoplay tests take turns.
            let lock = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            struct Player(Rc<Cell<bool>>, Rc<Cell<bool>>, bool);
            impl Playback for Player {
                fn play(&self) {} fn pause(&self) {} fn mute(&self, m: bool) { self.1.set(m) } fn set_looping(&self, _: bool) {}
                fn seek(&self, _: f64) {} fn position(&self) -> f64 { 1. } fn duration(&self) -> f64 { 5. }
                fn playing(&self) -> bool { !self.0.get() } fn failed(&self) -> bool { self.2 } fn ended(&self) -> bool { self.0.get() }
                fn frame(&self) -> Option<Frame> { None }
            }
            let broken: Rc<std::cell::RefCell<Vec<String>>> = Default::default();
            let unplayable = broken.clone();
            let (ended, muted) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
            let mut s = session();
            s.draft_scope = Some(bots());
            let (end, mute) = (ended.clone(), muted.clone());
            s.video = crate::video_ui::VideoUi::with(true, move |bytes| Box::new(move |_, key| {
                end.set(false);
                let fails = unplayable.borrow().iter().any(|k| k == key);
                bytes.borrow().contains_key(key).then(|| Box::new(Player(end.clone(), mute.clone(), fails)) as Box<dyn Playback>)
            }));
            let mut st = crate::shared::State::new(bots(), crate::shared::Tab::Videos);
            st.items = ids.iter().map(|id| shared_video(id)).collect();
            st.more = MoreHits::None;
            s.shared = Some(st);
            assert!(!s.sync_autoplay(&mut { on }));
            s.open_shared_viewer(EventId::new(ids[0]), true, "a.mp4".into());
            let (tx, rx) = matrix_engine::bounded(std::num::NonZeroUsize::new(16).unwrap());
            let mut a = Self { _lock: lock, broken, s, ctx: crate::icons::test_context(), ended, muted, tx, rx };
            a.deliver(true);
            a
        }

        /// Answers the pending request for the viewer's video bytes, then lets a few frames go by.
        fn deliver(&mut self, ok: bool) {
            use matrix_engine::media::{MediaCommand, MediaError, MediaEvent};
            self.s.drive_video(&self.ctx);
            self.s.media.flush(&mut self.tx);
            while let Ok(command) = self.rx.try_recv() {
                if let MediaCommand::VideoBytes { tag, event } = command && !tag.is_cancelled() {
                    let result = if ok { Ok(vec![1u8].into()) } else { Err(MediaError::Failed) };
                    self.s.media.apply(MediaEvent::VideoBytes { tag, event, result });
                }
            }
            self.frames();
        }

        /// The video reads asked and not yet answered.
        fn asked(&mut self) -> Vec<(matrix_engine::RequestTag, EventId)> {
            self.s.media.flush(&mut self.tx);
            std::iter::from_fn(|| self.rx.try_recv().ok()).filter_map(|c| match c { matrix_engine::media::MediaCommand::VideoBytes { tag, event } => Some((tag, event)), _ => None }).collect()
        }

        /// Answers every video read until no more are asked, `fail` ones with an error; returns what was asked.
        fn serve(&mut self, fail: &[&str]) -> Vec<String> {
            use matrix_engine::media::{MediaError, MediaEvent};
            let mut all = Vec::new();
            for _ in 0..16 {
                self.frames();
                let asked = self.asked();
                if asked.is_empty() { return all; }
                for (tag, event) in asked {
                    all.push(event.as_str().to_owned());
                    let result = if fail.contains(&event.as_str()) { Err(MediaError::Failed) } else { Ok(vec![1u8].into()) };
                    self.s.media.apply(MediaEvent::VideoBytes { tag, event, result });
                }
            }
            panic!("the same reads are asked over and over: {all:?}");
        }

        fn playing(&self) -> Option<&str> {
            self.s.video.fullscreen().filter(|(_, view)| view.state == matrix_desktop::video_player::PlayerState::Playing).map(|(key, _)| key)
        }

        fn frames(&mut self) { for _ in 0..4 { self.s.drive_video(&self.ctx); } }
        fn end(&mut self) { self.ended.set(true); self.frames(); }
        fn at(&self) -> &str { self.s.viewer.as_ref().unwrap().id.as_str() }
        fn pages_asked(&mut self) -> usize {
            std::mem::take(&mut self.s.op_queue).iter().filter(|c| matches!(c, OperationCommand::MoreSharedMedia)).count()
        }
    }

    #[test]
    fn autoplay_starts_the_next_video_at_the_end_and_keeps_the_sound_chosen() {
        for mute in [false, true] {
            let mut a = Autoplay::new(true, &["$a", "$b", "$c"]);
            if !mute { a.s.video.toggle_mute(); }
            a.end();
            assert_eq!(a.at(), "$b");
            a.muted.set(!mute);
            a.deliver(true);
            let (key, view) = a.s.video.fullscreen().expect("the next one plays");
            assert_eq!((key, view.state, view.muted), ("$b", matrix_desktop::video_player::PlayerState::Playing, mute));
            assert_eq!(a.muted.get(), mute);
        }
    }

    /// `Autoplay` on `ids`, newest first, with the viewer opened on `ids[at]` of a list reached by a date jump or not.
    fn autoplay_on(ids: &[&str], at: usize, jumped: bool) -> Autoplay {
        let mut a = Autoplay::new(true, ids);
        a.s.shared.as_mut().unwrap().jump = jumped.then_some(1);
        a.s.open_shared_viewer(EventId::new(ids[at]), true, "a.mp4".into());
        a.deliver(true);
        a
    }

    #[test]
    fn autoplay_goes_the_way_of_the_users_last_step() {
        // No step yet: towards the older ones.
        let mut a = autoplay_on(&["$a", "$b", "$c", "$d", "$e"], 2, false);
        a.end();
        assert_eq!(a.at(), "$d");
        // A step back: towards the newer ones, also after autoplay's own moves.
        a.s.step_viewer(-1);
        a.deliver(true);
        a.end();
        assert_eq!(a.at(), "$b");
        a.deliver(true);
        a.end();
        assert_eq!(a.at(), "$a");
        // A step on again: towards the older ones.
        a.s.step_viewer(1);
        a.deliver(true);
        a.end();
        assert_eq!(a.at(), "$c");
        // Another opening forgets the step.
        a.s.step_viewer(-1);
        a.s.open_shared_viewer(EventId::new("$c"), true, "a.mp4".into());
        a.deliver(true);
        a.end();
        assert_eq!(a.at(), "$d");
    }

    #[test]
    fn autoplay_after_a_date_jump_goes_to_the_newer_ones_until_the_user_steps_back() {
        let mut a = autoplay_on(&["$a", "$b", "$c"], 1, true);
        a.end();
        assert_eq!(a.at(), "$a");
        drop(a);
        let mut a = autoplay_on(&["$a", "$b", "$c", "$d"], 1, true);
        a.s.step_viewer(1);
        a.deliver(true);
        a.end();
        assert_eq!(a.at(), "$d");
    }

    #[test]
    fn autoplay_follows_an_arrow_key() {
        let mut a = autoplay_on(&["$a", "$b", "$c", "$d"], 2, false);
        let events = vec![egui::Event::Key { key: egui::Key::ArrowLeft, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }];
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 800.))), events, ..Default::default() };
        a.ctx.run_ui(raw, |ui| a.s.show_viewer(ui.ctx())).textures_delta.clear();
        assert_eq!(a.at(), "$b");
        a.deliver(true);
        a.end();
        assert_eq!(a.at(), "$a");
    }

    /// The real viewer on screen, driven by input events; what a screen reader finds after each pass.
    #[derive(Default)]
    struct Screen { time: f64, nodes: Vec<(String, egui::Rect)> }

    impl Screen {
        fn frame(&mut self, a: &mut Autoplay, events: Vec<egui::Event>) {
            self.time += 0.05;
            a.ctx.enable_accesskit();
            let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 800.))), time: Some(self.time), events, ..Default::default() };
            let mut out = a.ctx.run_ui(raw, |ui| a.s.show_viewer(ui.ctx()));
            out.textures_delta.clear();
            if let Some(update) = out.platform_output.accesskit_update {
                self.nodes = update.nodes.into_iter().filter_map(|(_, n)| {
                    let b = n.bounds()?;
                    Some((n.label().or(n.value())?.to_owned(), egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32))))
                }).collect();
            }
        }

        fn settle(&mut self, a: &mut Autoplay) { for _ in 0..3 { self.frame(a, vec![]); } }

        fn find(&self, label: &str) -> Option<egui::Rect> { self.nodes.iter().find(|(l, _)| l == label).map(|(_, r)| *r) }

        /// The way the arrow says: `true` = towards the newer videos.
        fn newer(&self) -> bool {
            let (newer, older) = (self.find(i18n::t("Autoplay towards newer videos")), self.find(i18n::t("Autoplay towards older videos")));
            assert!(newer.is_some() != older.is_some(), "one arrow, one way: {:?}", self.nodes.iter().map(|n| &n.0).collect::<Vec<_>>());
            newer.is_some()
        }

        fn drag(&mut self, a: &mut Autoplay, from: egui::Pos2, to: egui::Pos2) {
            let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            self.frame(a, vec![egui::Event::PointerMoved(from)]);
            self.frame(a, vec![button(from, true)]);
            self.frame(a, vec![egui::Event::PointerMoved(to)]);
            self.frame(a, vec![button(to, false)]);
            self.settle(a);
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum Way { Arrows, Keys, Trackpad, Drag }

    /// One step of the user on a desktop, then the video that follows has been read and plays.
    fn step(a: &mut Autoplay, screen: &mut Screen, way: Way, newer: bool) {
        let middle = egui::pos2(640., 300.);
        // Right-to-left mirrors it all: the newer videos are on the right.
        let side: f32 = if i18n::rtl() { -1. } else { 1. };
        match way {
            Way::Arrows => {
                let at = screen.find(i18n::t(if newer { "Previous" } else { "Next" })).expect("the arrow on screen").center();
                screen.drag(a, at, at);
            }
            Way::Keys => {
                let key = if newer != i18n::rtl() { egui::Key::ArrowLeft } else { egui::Key::ArrowRight };
                screen.frame(a, vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
                screen.settle(a);
            }
            Way::Trackpad => {
                screen.frame(a, vec![egui::Event::PointerMoved(middle)]);
                // Two fingers: a run of small moves, then the momentum that follows them: one step in all.
                for _ in 0..20 {
                    let delta = egui::vec2(side * if newer { 12. } else { -12. }, 1.);
                    screen.frame(a, vec![egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: Default::default() }]);
                }
                // The fingers are off: the next gesture is a new one.
                for _ in 0..8 { screen.frame(a, vec![]); }
            }
            Way::Drag => screen.drag(a, middle, middle + egui::vec2(side * if newer { 200. } else { -200. }, 0.)),
        }
        a.deliver(true);
        screen.settle(a);
    }

    #[test]
    fn every_desktop_step_turns_autoplay_and_its_arrow() {
        for (language, window) in [("en", false), ("en", true), ("he", false), ("he", true)] {
            i18n::apply(i18n::Preference::Fixed(language), None);
            for way in [Way::Arrows, Way::Keys, Way::Trackpad, Way::Drag] {
                let case = format!("{way:?}, {language}, separate window {window}");
                let mut a = autoplay_on(&["$a", "$b", "$c", "$d", "$e"], 2, false);
                if window {
                    a.s.shared.as_mut().unwrap().in_window = true;
                    a.s.open_shared_viewer(EventId::new("$c"), true, "a.mp4".into());
                    assert!(a.s.viewer_in_window());
                    a.deliver(true);
                }
                let mut screen = Screen::default();
                screen.settle(&mut a);
                assert!(!screen.newer(), "{case}: older until a step");
                let x = |label| screen.find(i18n::t(label)).expect("the arrow on screen").center().x;
                assert_eq!(x("Previous") > x("Next"), i18n::rtl(), "{case}: previous is on the side reading starts from");
                step(&mut a, &mut screen, way, true);
                assert_eq!((a.at(), screen.newer()), ("$b", true), "{case}");
                a.end();
                assert_eq!(a.at(), "$a", "{case}: autoplay goes back up");
                a.deliver(true);
                screen.settle(&mut a);
                step(&mut a, &mut screen, way, false);
                assert_eq!((a.at(), screen.newer()), ("$b", false), "{case}");
                a.end();
                assert_eq!(a.at(), "$c", "{case}");
            }
        }
        i18n::apply(i18n::Preference::Fixed("en"), None);
    }

    #[test]
    fn a_vertical_wheel_still_zooms_and_does_not_step() {
        let mut a = autoplay_on(&["$a", "$b", "$c"], 1, false);
        let mut screen = Screen::default();
        screen.settle(&mut a);
        screen.frame(&mut a, vec![egui::Event::PointerMoved(egui::pos2(640., 300.))]);
        for _ in 0..10 {
            screen.frame(&mut a, vec![egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(2., 40.), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: Default::default() }]);
        }
        assert_eq!(a.at(), "$b");
    }

    #[test]
    fn the_arrow_sits_between_the_label_and_the_switch_in_both_directions() {
        for (language, rtl) in [("en", false), ("he", true)] {
            i18n::apply(i18n::Preference::Fixed(language), None);
            let mut a = autoplay_on(&["$a", "$b"], 0, false);
            let mut screen = Screen::default();
            screen.settle(&mut a);
            let pill = screen.find(i18n::t("Autoplay")).expect("the switch");
            let arrow = screen.find(i18n::t("Autoplay towards older videos")).expect("the arrow");
            assert!(pill.contains_rect(arrow), "{language}: {arrow:?} in {pill:?}");
            // 56 pt of the far side are the switch and its margin; the arrow comes right before it.
            let gap = if rtl { arrow.left() - pill.left() } else { pill.right() - arrow.right() };
            assert!((gap - (12. + crate::settings::TOGGLE.x + 8.)).abs() < 1., "{language}: {gap}");
        }
        i18n::apply(i18n::Preference::Fixed("en"), None);
    }

    #[test]
    fn at_the_end_of_the_way_autoplay_goes_the_controls_come_back() {
        // Towards the newer ones: at the oldest video there is one to go to, at the newest there is not.
        for (at, goes_on) in [(2, true), (0, false)] {
            let mut a = autoplay_on(&["$a", "$b", "$c"], at, true);
            let mut screen = Screen::default();
            screen.settle(&mut a);
            a.s.viewer.as_mut().unwrap().put_controls_away();
            a.ended.set(true);
            // The frame that sees the video ended, before autoplay moves on.
            a.s.video.frame(&a.ctx, &[]);
            screen.frame(&mut a, vec![]);
            assert_eq!(a.s.viewer.as_ref().unwrap().controls_away(), goes_on, "at {at}");
        }
    }

    #[test]
    fn autoplay_reads_ahead_the_way_it_goes() {
        let mut a = autoplay_on(&["$a", "$b", "$c"], 1, true);
        a.serve(&[]);
        assert!(a.s.video.has("$a") && !a.s.video.has("$c"));
    }

    #[test]
    fn autoplay_towards_the_newer_ones_reads_their_pages_and_stops_at_the_live_end() {
        let mut a = autoplay_on(&["$b", "$c"], 0, true);
        let newer_asked = |a: &mut Autoplay| std::mem::take(&mut a.s.op_queue).iter().filter(|c| matches!(c, OperationCommand::NewerSharedMedia)).count();
        newer_asked(&mut a);
        a.s.shared.as_mut().unwrap().newer = MoreHits::Available;
        a.end();
        assert_eq!((newer_asked(&mut a), a.at()), (1, "$b"), "a page is still to come: not the end");
        let shared = a.s.shared.as_mut().unwrap();
        shared.items.insert(0, shared_video("$a"));
        shared.newer = MoreHits::None;
        a.frames();
        assert_eq!(a.at(), "$a");
        a.deliver(true);
        a.end();
        assert_eq!((newer_asked(&mut a), a.at()), (0, "$a"));
    }

    #[test]
    fn with_autoplay_off_the_viewer_stays_on_the_ended_video() {
        let mut a = Autoplay::new(false, &["$a", "$b"]);
        a.end();
        assert_eq!(a.at(), "$a");
    }

    #[test]
    fn autoplay_is_only_for_the_viewer_of_the_videos_tab() {
        let mut a = Autoplay::new(true, &["$a", "$b"]);
        a.s.open_viewer(EventId::new("$a"), true, "a.mp4".into());
        a.deliver(true);
        a.end();
        assert_eq!(a.at(), "$a");
    }

    #[test]
    fn autoplay_at_the_last_loaded_video_asks_for_the_next_page_and_stops_at_the_end_of_history() {
        let mut a = Autoplay::new(true, &["$a"]);
        a.pages_asked();
        a.s.shared.as_mut().unwrap().more = MoreHits::Available;
        a.end();
        assert_eq!((a.pages_asked(), a.at()), (1, "$a"), "one request, however many frames");
        // A page of photos only: the next one is asked for too.
        a.s.shared.as_mut().unwrap().more = MoreHits::Available;
        a.frames();
        assert_eq!(a.pages_asked(), 1);
        let shared = a.s.shared.as_mut().unwrap();
        shared.items.push(shared_video("$b"));
        shared.more = MoreHits::None;
        a.frames();
        assert_eq!(a.at(), "$b");
        a.deliver(true);
        a.end();
        assert_eq!((a.pages_asked(), a.at()), (0, "$b"));
    }

    #[test]
    fn autoplay_reads_only_the_next_video_ahead_and_plays_it_without_a_second_download() {
        let mut a = Autoplay::new(true, &["$a", "$b", "$c"]);
        assert_eq!(a.serve(&[]), ["$b"]);
        assert!(a.s.video.has("$b") && !a.s.video.has("$c"));
        a.end();
        assert_eq!(a.playing(), Some("$b"));
        assert_eq!(a.serve(&[]), ["$c"]);
    }

    #[test]
    fn autoplay_goes_on_with_a_read_ahead_still_in_flight() {
        let mut a = Autoplay::new(true, &["$a", "$b"]);
        let asked = a.asked();
        a.end();
        assert_eq!(a.at(), "$b");
        let [(tag, event)] = &asked[..] else { panic!("one read ahead: {}", asked.len()) };
        assert!(!tag.is_cancelled() && a.asked().is_empty());
        a.s.media.apply(matrix_engine::media::MediaEvent::VideoBytes { tag: tag.clone(), event: event.clone(), result: Ok(vec![1u8].into()) });
        a.frames();
        assert_eq!(a.playing(), Some("$b"));
    }

    #[test]
    fn a_step_to_the_next_video_keeps_its_read_ahead_in_flight() {
        let mut a = Autoplay::new(true, &["$a", "$b"]);
        let asked = a.asked();
        a.s.step_viewer(1);
        a.frames();
        let [(tag, event)] = &asked[..] else { panic!("one read ahead: {}", asked.len()) };
        assert!(!tag.is_cancelled() && a.asked().is_empty());
        a.s.media.apply(matrix_engine::media::MediaEvent::VideoBytes { tag: tag.clone(), event: event.clone(), result: Ok(vec![1u8].into()) });
        a.frames();
        assert_eq!(a.playing(), Some("$b"));
    }

    #[test]
    fn the_autoplay_lines_pass_the_error_log_filter_whole() {
        for line in ["autoplay: video download failed, Deadline, read ahead true", "autoplay: the following video was not ready at the end", "autoplay: the player could not play the video"] {
            assert_eq!(matrix_desktop::error_log::redact(line), line);
        }
    }

    #[test]
    fn the_read_ahead_is_dropped_with_the_switch_the_item_and_the_viewer() {
        let mut off = Autoplay::new(false, &["$a", "$b"]);
        assert!(off.serve(&[]).is_empty(), "switch off: nothing read ahead");
        drop(off);
        for stop in 0..3 {
            let mut a = Autoplay::new(true, &["$a", "$b", "$c"]);
            let pending = a.asked();
            match stop {
                0 => { a.s.autoplay = false; }
                1 => { a.s.step_viewer(2); }
                _ => { a.s.close_viewer(); }
            }
            a.frames();
            assert!(pending[0].0.is_cancelled(), "stop={stop}");
            drop(a);
            let mut a = Autoplay::new(true, &["$a", "$b", "$c"]);
            a.serve(&[]);
            match stop {
                0 => { a.s.autoplay = false; }
                1 => { a.s.step_viewer(2); }
                _ => { a.s.close_viewer(); }
            }
            a.frames();
            assert!(!a.s.video.has("$b"), "stop={stop}");
        }
    }

    #[test]
    fn autoplay_skips_a_video_that_does_not_download_or_cannot_play() {
        let mut a = Autoplay::new(true, &["$a", "$b", "$c"]);
        assert_eq!(a.serve(&["$b"]), ["$b"]);
        a.end();
        assert_eq!(a.serve(&["$b"]), ["$b", "$c"], "tried once more, then skipped");
        assert_eq!((a.at(), a.playing()), ("$c", Some("$c")));
        // The user's own step tries the failed one again.
        a.s.step_viewer(-1);
        assert_eq!(a.serve(&[])[0], "$b");
        assert_eq!(a.playing(), Some("$b"));
        drop(a);
        // Not one that would fail the same way again (here: does not decrypt).
        let mut a = Autoplay::new(true, &["$a", "$b"]);
        for (tag, event) in a.asked() {
            a.s.media.apply(matrix_engine::media::MediaEvent::VideoBytes { tag, event, result: Err(matrix_engine::media::MediaError::InvalidImage) });
        }
        a.frames();
        a.s.step_viewer(1);
        assert!(a.serve(&[]).is_empty() && a.at() == "$b");
        drop(a);
        let mut a = Autoplay::new(true, &["$a", "$b", "$c"]);
        a.broken.borrow_mut().push("$b".into());
        a.serve(&[]);
        a.end();
        a.serve(&[]);
        assert_eq!((a.at(), a.playing()), ("$c", Some("$c")));
    }

    #[test]
    fn a_read_ahead_that_failed_in_passing_is_tried_again_when_autoplay_gets_there() {
        let mut a = Autoplay::new(true, &["$a", "$b", "$c"]);
        assert_eq!(a.serve(&["$b"]), ["$b"]);
        // The line is back by the end of the video.
        a.end();
        assert_eq!(a.serve(&[])[0], "$b");
        assert_eq!((a.at(), a.playing()), ("$b", Some("$b")));
    }

    #[test]
    fn autoplay_goes_on_after_a_video_started_by_the_system_controller() {
        let mut a = Autoplay::new(true, &["$a", "$b"]);
        a.s.video.toggle_play();
        // The controller presses Play on the same player: the view is told only by looking at it.
        a.s.video.sync_playing();
        a.end();
        assert_eq!(a.at(), "$b");
    }

    #[test]
    fn the_last_loaded_video_reads_ahead_the_next_page_when_it_arrives() {
        let mut a = Autoplay::new(true, &["$a"]);
        assert!(a.serve(&[]).is_empty());
        a.s.shared.as_mut().unwrap().items.push(shared_video("$b"));
        assert_eq!(a.serve(&[]), ["$b"]);
        a.end();
        assert_eq!(a.playing(), Some("$b"));
    }

    #[test]
    fn pages_without_a_video_are_read_past_while_the_last_one_still_plays() {
        let mut a = Autoplay::new(true, &["$a"]);
        a.pages_asked();
        // A page of photos only came: the history goes on.
        a.s.shared.as_mut().unwrap().more = MoreHits::Available;
        a.frames();
        assert_eq!(a.pages_asked(), 1, "asked while $a plays, not only at its end");
        let shared = a.s.shared.as_mut().unwrap();
        shared.items.push(shared_video("$b"));
        shared.more = MoreHits::None;
        assert_eq!(a.serve(&[]), ["$b"]);
        a.end();
        assert_eq!(a.playing(), Some("$b"));
        assert!(a.asked().is_empty());
    }

    #[test]
    fn a_bubble_the_viewer_covers_does_not_take_the_lane_of_the_read_ahead() {
        let mut a = Autoplay::new(true, &["$a", "$b"]);
        a.s.media.cancel_video_bytes();
        a.asked();
        a.s.precache = None;
        // The chat behind the viewer still draws its video, before the read ahead is asked.
        a.s.video.put("$b", vec![1u8].into());
        a.s.video_seen = vec!["$clip".into()];
        a.s.drive_video(&a.ctx);
        assert!(a.asked().is_empty(), "its bytes would be dropped at once, and asked again and again");
    }

    #[test]
    fn autoplay_stops_on_the_error_after_three_in_a_row_that_did_not_load() {
        let ids = ["$a", "$b", "$c", "$d", "$e"];
        let mut a = Autoplay::new(true, &ids);
        let fail = ["$b", "$c", "$d", "$e"];
        assert_eq!(a.serve(&fail), ["$b"]);
        a.end();
        assert_eq!(a.serve(&fail), ["$b", "$c", "$d"]);
        assert_eq!(a.at(), "$d");
        let viewer = a.s.viewer.as_ref().unwrap();
        assert!(viewer.failed && !viewer.opening && a.s.video.fullscreen().is_none(), "the error line shows");
        drop(a);
        // One that loads starts the count again.
        let ids = ["$a", "$b", "$c", "$d", "$e", "$f", "$g"];
        let mut a = Autoplay::new(true, &ids);
        let fail = ["$b", "$c", "$e", "$f"];
        a.serve(&fail);
        a.end();
        a.serve(&fail);
        assert_eq!(a.playing(), Some("$d"));
        a.end();
        a.serve(&fail);
        assert_eq!(a.playing(), Some("$g"));
    }

    #[test]
    fn autoplay_waits_for_the_app_to_come_back() {
        let mut a = Autoplay::new(true, &["$a", "$b"]);
        crate::suspend::background();
        a.end();
        let away = a.at().to_owned();
        crate::suspend::foreground();
        a.frames();
        assert_eq!((away.as_str(), a.at()), ("$a", "$b"));
    }

    #[test]
    fn a_video_the_user_opens_does_not_carry_on_from_autoplay() {
        let mut a = Autoplay::new(true, &["$a", "$b", "$c"]);
        a.s.video.toggle_mute();
        a.serve(&[]);
        a.end();
        assert!(!a.s.video.fullscreen().unwrap().1.muted);
        a.s.open_shared_viewer(EventId::new("$c"), true, "c.mp4".into());
        a.serve(&[]);
        let (key, view) = a.s.video.fullscreen().unwrap();
        assert_eq!((key, view.muted), ("$c", true));
    }

    #[test]
    fn the_viewer_switch_changes_the_preference_once() {
        let mut a = Autoplay::new(false, &["$a", "$b"]);
        a.end();
        use eframe::egui;
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        let (mut switch, mut time) = (None, 0.);
        for step in 0..5 {
            let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            let events = match (step, switch) { (2, Some(p)) => vec![egui::Event::PointerMoved(p)], (3, Some(p)) => vec![button(p, true)], (4, Some(p)) => vec![button(p, false)], _ => vec![] };
            time += 0.05;
            let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 800.))), time: Some(time), events, ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| a.s.show_viewer(ui.ctx()));
            out.textures_delta.clear();
            if step == 1 {
                let nodes = out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes);
                switch = nodes.into_iter().find(|(_, n)| n.label() == Some(i18n::t("Autoplay"))).and_then(|(_, n)| n.bounds()).map(|b| egui::pos2(((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32));
                assert!(switch.is_some(), "no switch in the viewer of the Videos tab");
            }
        }
        let mut preference = false;
        assert!(a.s.sync_autoplay(&mut preference) && preference);
        assert!(!a.s.sync_autoplay(&mut preference) && preference);
        a.frames();
        assert_eq!(a.at(), "$b");
    }

    #[test]
    fn closing_slow_video_allows_next_video_and_rejects_late_answer() {
        let mut s = session();
        s.draft_scope = Some(scope("a"));
        s.video = crate::video_ui::VideoUi::with(true, |_| Box::new(|_, _| None));
        let ctx = crate::icons::test_context();
        let a = EventId::new("$a");
        let b = EventId::new("$b");
        s.open_viewer(a.clone(), true, "a.mp4".into());
        s.drive_video(&ctx);
        let (mut tx, mut rx) = matrix_engine::bounded(std::num::NonZeroUsize::new(4).unwrap());
        s.media.flush(&mut tx);
        let matrix_engine::media::MediaCommand::VideoBytes { tag, event } = rx.try_recv().unwrap() else { panic!("expected A") };
        assert_eq!(event, a);
        assert!(s.close_viewer());
        s.open_viewer(b.clone(), true, "b.mp4".into());
        s.drive_video(&ctx);
        s.media.flush(&mut tx);
        assert!(matches!(rx.try_recv(), Ok(matrix_engine::media::MediaCommand::VideoBytes { event, .. }) if event == b), "B must not wait for A");
        assert!(tag.is_cancelled());
        assert!(!s.media.apply(matrix_engine::media::MediaEvent::VideoBytes { tag, event: a, result: Ok(vec![1u8].into()) }));
    }

    #[test]
    fn changing_room_releases_video_and_cancels_pending_video() {
        use matrix_desktop::video_backend::{Frame, Playback};
        use std::{cell::RefCell, rc::Rc};
        struct Player(Rc<RefCell<usize>>);
        impl Drop for Player { fn drop(&mut self) { *self.0.borrow_mut() += 1; } }
        impl Playback for Player {
            fn play(&self) {} fn pause(&self) {} fn mute(&self, _: bool) {} fn set_looping(&self, _: bool) {}
            fn seek(&self, _: f64) {} fn position(&self) -> f64 { 0. } fn duration(&self) -> f64 { 5. }
            fn playing(&self) -> bool { true } fn failed(&self) -> bool { false } fn ended(&self) -> bool { false }
            fn frame(&self) -> Option<Frame> { None }
        }
        for cached in [true, false] {
            let mut s = session();
            s.sidebar.select_outside_view(&bots());
            s.drive_history();
            let released = Rc::new(RefCell::new(0));
            let track = released.clone();
            s.video = crate::video_ui::VideoUi::with(true, move |bytes| Box::new(move |_, key| {
                bytes.borrow().contains_key(key).then(|| Box::new(Player(track.clone())) as Box<dyn Playback>)
            }));
            let id = EventId::new("$old");
            if cached { s.video.put(id.as_str(), vec![1u8].into()); }
            s.open_viewer(id.clone(), true, "old.mp4".into());
            let ctx = crate::icons::test_context();
            s.drive_video(&ctx);
            let (mut tx, mut rx) = matrix_engine::bounded(std::num::NonZeroUsize::new(4).unwrap());
            s.media.flush(&mut tx);
            let pending = if cached { None } else {
                let matrix_engine::media::MediaCommand::VideoBytes { tag, event } = rx.try_recv().unwrap() else { panic!("expected video") };
                Some((tag, event))
            };
            s.sidebar.select_outside_view(&other());
            s.drive_history();
            assert!(s.viewer.is_none() && s.video_wanted.is_none());
            assert!(s.video.fullscreen().is_none());
            if cached { assert_eq!(*released.borrow(), 1); }
            if let Some((tag, event)) = pending {
                assert!(tag.is_cancelled());
                assert!(!s.media.apply(matrix_engine::media::MediaEvent::VideoBytes { tag, event, result: Ok(vec![1u8].into()) }));
            }
            s.drive_video(&ctx);
            assert!(s.video.fullscreen().is_none());
        }
    }

    /// The reply count is asked when a root shows, not again while the same roots stay, and again once a sync brought news.
    #[test]
    fn thread_counts_are_asked_for_the_roots_on_screen_once() {
        let mut s = session();
        s.draft_scope = Some(bots());
        let asked = |s: &mut Session| {
            s.queue_thread_counts();
            std::mem::take(&mut s.op_queue).into_iter().filter_map(|c| match c { OperationCommand::ThreadCounts { roots, .. } => Some(roots), _ => None }).collect::<Vec<_>>()
        };
        assert!(asked(&mut s).is_empty(), "no root on screen: nothing asked");
        let root = EventId::new("$root:t.invalid");
        s.thread_ask.seen = vec![(root.clone(), false)];
        assert_eq!(asked(&mut s), [vec![root.clone()]]);
        assert!(asked(&mut s).is_empty(), "the next frames ask nothing");
        s.thread_ask.again = Some(std::time::Instant::now());
        assert_eq!(asked(&mut s), [vec![root]], "after news from sync");
        assert!(asked(&mut s).is_empty());
    }

    /// News from sync arms one more ask; with the room closed it must not keep waking the app.
    #[test]
    fn a_closed_room_leaves_no_thread_count_wakeup() {
        let mut s = session();
        s.thread_ask.again = Some(std::time::Instant::now() + matrix_desktop::SETTLE);
        s.queue_thread_counts();
        assert!(s.thread_ask.again.is_none() && s.op_queue.is_empty());
    }

    #[test]
    fn a_failed_packs_read_keeps_the_packs_already_on_screen() {
        let mut s = session();
        s.draft_scope = Some(bots());
        let read = |s: &mut Session, result| s.handle_result(OperationResult::StickerPacks { scope: bots(), result });
        read(&mut s, Err(matrix_engine::operations::OperationError::Transport));
        assert_eq!(s.stickers.packs, Some(Err(())), "nothing to keep yet");
        read(&mut s, Ok(Vec::new()));
        read(&mut s, Err(matrix_engine::operations::OperationError::Transport));
        assert_eq!(s.stickers.packs, Some(Ok(Vec::new())));
    }

    #[cfg(feature = "calls")]
    #[test]
    fn only_a_direct_chat_of_two_has_the_call_of_two() {
        let info = |dm: bool, joined_members| RoomInfo { dm_user_id: dm.then(|| "@a:t.invalid".into()), joined_members, ..Default::default() };
        for (dm, joined, direct, group) in [(true, 2, true, false), (false, 2, false, true), (true, 3, false, true), (false, 5, false, true), (true, 1, false, false)] {
            assert_eq!((direct_call(&info(dm, joined)), group_call(&info(dm, joined))), (direct, group), "{dm} {joined}");
        }
    }

    #[cfg(feature = "calls")]
    #[test]
    fn the_alert_of_a_call_that_may_not_ring_is_held() {
        use matrix_domain::notifications::{MessagePreview, PreviewContent};
        let mut s = session();
        let call = MessagePreview { content: PreviewContent::Call, sender: None, direct: true, sender_avatar: None, event_id: None };
        assert!(!s.holds_alert(&bots(), Some(&call)));
        s.calls.model.filter.receive = false;
        assert!(s.holds_alert(&bots(), Some(&call)));
        assert!(!s.holds_alert(&bots(), None));
    }

    /// A real session (its worker idles on the sign-in) with two rooms, «Bots» and «Other».
    pub(super) fn session() -> Session {
        let (s, dir) = session_in_dir();
        // The worker idles on the sign-in and the tests never read the files: no folder left in tmp per test.
        let _ = std::fs::remove_dir_all(&dir);
        s
    }

    fn session_in_dir() -> (Session, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("gnobbi-leave-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
        let _ = std::fs::remove_dir_all(&dir);
        let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
        s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
        for (id, name) in [("!bots:t.invalid", "Bots"), ("!other:t.invalid", "Other")] {
            s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope(id), name: name.into(), unread: 0, info: RoomInfo { joined_members: 2, preview: Some("x".into()), ..Default::default() } })));
        }
        (s, dir)
    }

    fn bots() -> RoomScope { scope("!bots:t.invalid") }

    const OTHER: &str = "!other:t.invalid";

    fn tap(s: &mut Session, room: &str, event: &str, thread: Option<&str>) {
        s.open_target(matrix_desktop::notifications::OpenTarget { catalog: None, scope: scope(room), event: Some(EventId::new(event)), thread: thread.map(EventId::new) });
    }
    fn frames(s: &mut Session) {
        let ctx = egui::Context::default();
        for _ in 0..3 { s.poll(&ctx, false, false); }
    }
    fn looked_up(s: &mut Session, event: &str, exists: bool, root: Option<&str>) {
        s.handle_result(OperationResult::EventChecked { scope: scope(OTHER), event_id: event.into(), exists, thread_root: root.map(str::to_owned), instead: None });
        frames(s);
    }
    fn row(s: &mut Session, id: &str) {
        s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope(id), name: id.into(), unread: 0, info: RoomInfo { joined_members: 2, preview: Some("x".into()), ..Default::default() } })));
    }
    fn open_room_is(s: &Session, id: &str) -> bool { s.sidebar.selected().is_some_and(|r| r.scope == scope(id)) }

    #[test]
    fn a_cold_start_tap_waits_for_the_list_and_keeps_its_jump() {
        let mut s = session();
        s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1)); // launched by the tap: no list yet
        tap(&mut s, OTHER, "$reply", Some("$root"));
        frames(&mut s);
        assert!(s.search_jump.is_none() && s.room_error.is_none());
        // The list's first row is another room, auto-selected before the tapped one is opened.
        row(&mut s, "!bots:t.invalid");
        row(&mut s, OTHER);
        frames(&mut s);
        assert!(open_room_is(&s, OTHER));
        assert_eq!(s.search_jump, Some((EventId::new("$root"), true)), "thread: the panel opens on the root");
        assert_eq!(s.thread_flash, Some(EventId::new("$reply")));
    }

    #[test]
    fn the_tap_time_limit_runs_only_once_the_room_list_is_there() {
        let mut s = session();
        s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
        tap(&mut s, "!not-synced:t.invalid", "$msg", None);
        s.pending_open.as_mut().unwrap().since -= LINK_LIMIT; // sign-in and first sync outlast the limit
        frames(&mut s);
        assert!(s.pending_open.is_some() && s.room_error.is_none(), "no list yet: still waiting");
        row(&mut s, OTHER);
        frames(&mut s);
        assert!(s.pending_open.is_some() && s.room_error.is_none(), "the limit starts with the list");
        s.pending_open.as_mut().unwrap().since -= LINK_LIMIT;
        frames(&mut s);
        assert!(s.pending_open.is_none());
        assert_eq!(s.room_error.as_deref(), Some(i18n::t("Message not available")));
    }

    #[test]
    fn a_tap_on_a_plain_message_jumps_to_it_without_a_thread() {
        let mut s = session();
        frames(&mut s);
        tap(&mut s, OTHER, "$msg", None);
        frames(&mut s);
        assert!(open_room_is(&s, OTHER) && s.search_jump.is_none(), "first ask whether it replies in a thread");
        s.handle_result(OperationResult::EventChecked { scope: bots(), event_id: "$msg".into(), exists: true, thread_root: None, instead: None });
        looked_up(&mut s, "$other", true, None);
        assert!(s.search_jump.is_none(), "another room's or event's answer is not this tap's");
        s.thread = Some(ThreadState::open(EventId::new("$t"), None)); // a plain jump closes it
        looked_up(&mut s, "$msg", true, None);
        assert_eq!(s.search_jump, Some((EventId::new("$msg"), false)));
        assert!(s.thread_flash.is_none() && s.thread.is_none() && s.notice.is_none());
    }

    #[test]
    fn a_tap_without_thread_root_takes_it_from_the_event_also_after_a_failed_lookup() {
        let mut s = session();
        assert!(s.open_room(&scope(OTHER)));
        frames(&mut s); // the room is already on screen
        tap(&mut s, OTHER, "$reply", None);
        frames(&mut s);
        looked_up(&mut s, "$reply", false, None);
        assert!(s.search_jump.is_none() && s.notice.is_none(), "asked again, not given up");
        s.pending_open.as_mut().unwrap().ask_after = Some(std::time::Instant::now());
        frames(&mut s);
        looked_up(&mut s, "$reply", true, Some("$root"));
        assert_eq!(s.search_jump, Some((EventId::new("$root"), true)));
        assert_eq!(s.thread_flash, Some(EventId::new("$reply")));
    }

    #[test]
    fn a_tap_that_cannot_be_opened_says_so() {
        let mut s = session();
        frames(&mut s);
        tap(&mut s, "!not-synced:t.invalid", "$msg", None);
        s.pending_open.as_mut().unwrap().since -= LINK_LIMIT;
        frames(&mut s);
        assert_eq!(s.room_error.as_deref(), Some(i18n::t("Message not available")));
        assert!(s.pending_open.is_none());
        // Room there, event not: the line goes over the chat.
        tap(&mut s, OTHER, "$gone", None);
        frames(&mut s);
        looked_up(&mut s, "$gone", false, None);
        s.pending_open.as_mut().unwrap().since -= LINK_LIMIT;
        frames(&mut s);
        assert_eq!(s.notice.as_deref(), Some(i18n::t("Message not available")));
    }

    #[test]
    fn the_line_of_a_failed_tap_waits_for_the_user() {
        let mut s = session();
        frames(&mut s);
        tap(&mut s, OTHER, "$gone", None);
        frames(&mut s);
        s.pending_open.as_mut().unwrap().since -= LINK_LIMIT;
        frames(&mut s);
        let line = Some(i18n::t("Message not available").to_owned());
        let (now, later) = (std::time::Instant::now(), std::time::Duration::from_secs(120));
        s.expire_notice("Saved", now, false);
        s.expire_notice("Saved", now + later, false);
        assert_eq!(s.notice, line, "nobody touched the screen: still there");
        s.expire_notice("Saved", now + later, true);
        s.expire_notice("Saved", now + later * 2, false);
        assert!(s.notice.is_none(), "after a touch it goes like any notice");
        // Another room on screen (system back, no press): not held over there.
        s.tap_failed(true, "Message not available");
        s.draft_scope = Some(bots());
        s.expire_notice("Saved", now, false);
        s.expire_notice("Saved", now + later, false);
        assert!(s.notice.is_none());
    }

    #[test]
    fn a_room_the_user_opens_meanwhile_drops_the_tap() {
        let mut s = session();
        frames(&mut s);
        tap(&mut s, "!not-synced:t.invalid", "$msg", None);
        assert!(s.open_room(&scope(OTHER)));
        frames(&mut s);
        assert!(s.pending_open.is_none() && s.room_error.is_none() && open_room_is(&s, OTHER));
    }

    /// The rows on screen after a tap whose open answered with the saved page, then with the timeline's full list.
    fn tapped_rows(saved: &[&str], full: &[&str]) -> Vec<String> {
        use matrix_engine::history::{HistoryEvent, HistoryPage, HistoryResult, HistorySender};
        let mut s = session();
        frames(&mut s);
        let (mut asked, mut results) = s.capture_history();
        tap(&mut s, OTHER, "$new", None);
        frames(&mut s);
        looked_up(&mut s, "$new", true, None);
        let open = std::iter::from_fn(|| asked.try_recv().ok()).filter(|r| r.open).last().expect("open request");
        let row = |id: &&str| HistoryEvent {
            forwarded: false, poll: None, location: None, redacted: false, event_id: EventId::new(*id), body: "text".into(), outgoing: false,
            timestamp_ms: 1, sender: HistorySender::new("@peer:t.invalid", None), video: None, audio: None,
            styles: Vec::new(), mentions: Vec::new(), highlighted: false, thread: None, thread_root: None, reply_to: None,
            status: false, status_row: None, reactions: Vec::new(), utd: false, attachment_name: None, attachment_size: None, media: None,
        };
        for ids in [saved, full] {
            let page = HistoryPage { tag: open.tag.clone(), events: ids.iter().map(row).collect(), next: Some("older".into()), local: vec![] };
            assert!(results.try_send(HistoryResult { tag: open.tag.clone(), page: Ok(page) }).is_ok());
            frames(&mut s);
        }
        s.messages.as_ref().unwrap().events().iter().map(|e| match &e.id.id { TimelineId::Server(id) => id.as_str().to_owned(), other => format!("{other:?}") }).collect()
    }

    /// The saved list is older than the sync that brought the notified message: the full list must not land above it.
    #[test]
    fn a_tapped_message_the_saved_list_lacks_stays_in_server_order() {
        assert_eq!(tapped_rows(&["$later", "$latest"], &["$old", "$later", "$latest", "$new"]), ["$old", "$later", "$latest", "$new"]);
    }

    /// After a long absence the full list shares no row with the saved one: the saved rows are older and page back in later.
    #[test]
    fn a_full_list_past_a_hole_replaces_the_saved_one() {
        assert_eq!(tapped_rows(&["$saved"], &["$new", "$newest"]), ["$new", "$newest"]);
    }

    /// iOS stops the workers in the background: a call placed or answered after the return must reach the new service.
    #[cfg(feature = "calls")]
    #[test]
    fn a_call_after_the_return_from_the_background_reaches_the_call_service() {
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()); // `stop_all` ends every worker
        let (mut s, dir) = session_in_dir();
        let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let old = s._worker.control();
        s.account = Some(AccountId::new(1));
        old.stop(); // as `suspend::stop_all` does, and the restart waits for the worker to end
        while !old.is_done() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(s.reconnect(&dirs, dir.join("root"), None).is_ok());
        std::thread::sleep(std::time::Duration::from_millis(200)); // the old jobs are dropped as its thread ends
        s.calls.model.capable = true; // the server probe, already answered before the background
        s.calls.start("!bots:t.invalid");
        let phase = s.calls.model.phase(std::time::Instant::now());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(phase, Some(matrix_desktop::call_state::Phase::Calling));
    }

    /// Back from the background: the rows on screen stay where they are and what arrived meanwhile lands below them,
    /// even when the new worker's saved list holds only the newest ones.
    #[test]
    fn the_rows_on_screen_stay_in_order_when_the_app_comes_back() {
        use matrix_engine::history::{HistoryEvent, HistoryPage, HistoryResult, HistorySender};
        let (mut s, dir) = session_in_dir();
        let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let row = |id: &&str| HistoryEvent {
            forwarded: false, poll: None, location: None, redacted: false, event_id: EventId::new(*id), body: "text".into(), outgoing: false,
            timestamp_ms: 1, sender: HistorySender::new("@peer:t.invalid", None), video: None, audio: None,
            styles: Vec::new(), mentions: Vec::new(), highlighted: false, thread: None, thread_root: None, reply_to: None,
            status: false, status_row: None, reactions: Vec::new(), utd: false, attachment_name: None, attachment_size: None, media: None,
        };
        let answer = |results: &mut matrix_engine::Sender<HistoryResult>, tag: &matrix_engine::RequestTag, ids: &[&str]| {
            let page = HistoryPage { tag: tag.clone(), events: ids.iter().map(row).collect(), next: Some(ids[0].into()), local: vec![] };
            assert!(results.try_send(HistoryResult { tag: tag.clone(), page: Ok(page) }).is_ok());
        };
        assert!(s.open_room(&scope(OTHER)));
        let (mut asked, mut results) = s.capture_history();
        frames(&mut s);
        let open = asked.try_recv().expect("open request");
        answer(&mut results, &open.tag, &["$a", "$b", "$c", "$d"]);
        frames(&mut s);
        s.account = Some(AccountId::new(1));
        assert!(s.reconnect(&dirs, dir.join("root"), None).is_ok());
        let (mut asked, mut results) = s.capture_history();
        frames(&mut s);
        let back = asked.try_recv().expect("read after the return");
        // The new worker: its saved list first (newest chunk only), then what the sync brought.
        answer(&mut results, &back.tag, &["$c", "$d"]);
        frames(&mut s);
        if back.open {
            answer(&mut results, &back.tag, &["$c", "$d", "$e"]);
        } else {
            s.history.activity(&scope(OTHER));
            frames(&mut s);
            let next = asked.try_recv().expect("read after the sync");
            answer(&mut results, &next.tag, &["$c", "$d", "$e"]);
        }
        frames(&mut s);
        let shown: Vec<_> = s.messages.as_ref().unwrap().events().iter().map(|e| match &e.id.id { TimelineId::Server(id) => id.as_str().to_owned(), other => format!("{other:?}") }).collect();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(shown, ["$a", "$b", "$c", "$d", "$e"]);
    }

    /// Two sessions in the real window; a tap on the other room, drawn for a few frames.
    fn app_tap(shown: Option<u64>, parked: Option<Option<u64>>, catalog: impl FnOnce(&Session) -> Option<AccountId>) -> crate::App {
        use eframe::App as _;
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()); // the pending tap is process-wide
        let mut app = crate::App::new(None, std::env::temp_dir().join("gnobbi-tap-app"), None, None, false);
        let make = |id: Option<u64>| {
            let mut s = session();
            (s.account, s.catalog_id) = (Some(AccountId::new(1)), id.map(AccountId::new));
            s
        };
        app.session = Some(make(shown));
        if let Some(id) = parked {
            app.parked.push(crate::Parked { root: "parked".into(), session: make(id), recorded: false });
        }
        let target = app.parked.first().map_or(app.session.as_ref(), |p| Some(&p.session)).unwrap();
        matrix_desktop::notifications::push_tap(matrix_desktop::notifications::OpenTarget { catalog: catalog(target), scope: scope(OTHER), event: None, thread: None });
        let (ctx, mut frame) = (crate::icons::test_context(), eframe::Frame::_new_kittest());
        for _ in 0..10 {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 800.))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| { app.logic(ui.ctx(), &mut frame); app.ui(ui, &mut frame); });
            out.textures_delta.clear();
        }
        assert!(!matrix_desktop::notifications::tap_waiting());
        app
    }

    #[test]
    fn a_click_on_the_alert_of_an_account_outside_the_catalog_opens_its_room() {
        // What the delivered alert carries, not the worker's id.
        let app = app_tap(None, None, |s| {
            let mut policy = matrix_domain::notifications::NotificationPolicy::new(AccountId::new(1));
            policy.set_enabled(true);
            let alert = policy.alert(&scope(OTHER), None).expect("alert").from_account(s.alert_account(), "x".into());
            alert.target().0
        });
        assert!(open_room_is(app.session.as_ref().unwrap(), OTHER));
    }

    #[test]
    fn a_tap_for_a_parked_account_brings_it_forward_on_its_room() {
        for (shown, parked) in [(Some(3), Some(4)), (Some(3), None)] {
            let app = app_tap(shown, Some(parked), |s| s.catalog_id);
            let s = app.session.as_ref().unwrap();
            assert_eq!(s.catalog_id, parked.map(AccountId::new));
            assert!(open_room_is(s, OTHER));
        }
    }

    #[test]
    fn a_cold_start_tap_wins_over_the_room_of_the_last_run() {
        let mut s = session();
        s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
        (s.restoring, s.last_room) = (true, Some("!bots:t.invalid".into()));
        tap(&mut s, OTHER, "$reply", Some("$root"));
        row(&mut s, "!first:t.invalid");
        row(&mut s, "!bots:t.invalid");
        frames(&mut s);
        assert!(!open_room_is(&s, "!bots:t.invalid"), "the last run's room must not come up while the tapped one syncs");
        row(&mut s, OTHER);
        frames(&mut s);
        assert!(open_room_is(&s, OTHER));
    }

    #[test]
    fn a_tap_on_an_event_that_is_not_a_row_opens_the_room_and_never_waits() {
        let mut s = session();
        s.rest_in(&scope(OTHER), 3);
        frames(&mut s);
        tap(&mut s, OTHER, "$reaction", None);
        frames(&mut s);
        s.handle_result(OperationResult::EventChecked { scope: scope(OTHER), event_id: "$reaction".into(), exists: true, thread_root: None, instead: Some(None) });
        frames(&mut s);
        assert!(s.pending_open.is_none() && s.search_jump.is_none() && s.room_error.is_none() && open_room_is(&s, OTHER));
        tap(&mut s, OTHER, "$edit", None);
        frames(&mut s);
        s.handle_result(OperationResult::EventChecked { scope: scope(OTHER), event_id: "$edit".into(), exists: true, thread_root: None, instead: Some(Some("$msg".into())) });
        frames(&mut s);
        s.handle_result(OperationResult::EventChecked { scope: scope(OTHER), event_id: "$msg".into(), exists: true, thread_root: None, instead: None });
        frames(&mut s);
        assert_eq!(s.search_jump, Some((EventId::new("$msg"), false)), "the message it is about");
    }

    #[cfg(feature = "calls")]
    #[test]
    fn a_tapped_call_rings_here_only_while_it_is_on() {
        for (live, rings) in [(true, true), (false, false)] {
            let mut s = session();
            s.rest_in(&scope(OTHER), 0);
            frames(&mut s);
            s.tap_call = Some((EventId::new("$call0:fixture.invalid"), std::time::Instant::now()));
            s.messages.as_mut().unwrap().refresh_server(vec![crate::timeline::demo_call(0, false, live)]);
            s.ring_tapped_call();
            assert_eq!(s.calls.model.ring.is_some(), rings, "live {live}");
        }
    }

    #[test]
    fn an_ignore_change_reads_the_open_room_again_from_scratch() {
        let mut s = session();
        s.rest_in(&scope(OTHER), 3);
        frames(&mut s);
        assert_eq!(s.messages.as_ref().map(|m| m.events().len()), Some(3));
        s.ignore_list_changed();
        frames(&mut s);
        // A later read only adds and updates rows: what the ignored user wrote goes only with the old rows.
        assert_eq!(s.messages.as_ref().map(|m| m.events().len()), Some(0));
        assert!(s.history_status() == matrix_desktop::HistoryStatus::Loading);
        // «Ignored users» is read again only once it has been shown.
        let asked = |s: &Session| s.op_queue.iter().chain(&s.op_pending).any(|c| matches!(c, OperationCommand::IgnoredUsers));
        assert!(!asked(&s));
        s.handle_result(OperationResult::IgnoredUsers { result: Ok(vec!["@a:x".into()]) });
        s.ignore_list_changed();
        assert!(asked(&s));
    }

    #[test]
    fn a_tap_jump_waits_for_its_message_at_the_history_start() {
        let mut s = session();
        s.rest_in(&scope(OTHER), 3);
        frames(&mut s);
        tap(&mut s, OTHER, "$new", Some("$root"));
        frames(&mut s);
        assert!(s.history_status() == matrix_desktop::HistoryStatus::Start);
        assert_eq!(s.search_jump, Some((EventId::new("$root"), true)));
        assert!(s.notice.is_none());
    }

    #[test]
    fn a_tapped_message_not_synced_yet_is_not_given_up_at_the_history_start() {
        use matrix_desktop::HistoryStatus::{Failed, Start};
        assert!(!tap_unavailable(Start, false, std::time::Duration::ZERO));
        assert!(tap_unavailable(Failed, false, std::time::Duration::ZERO) && tap_unavailable(Start, false, LINK_LIMIT));
        assert!(!tap_unavailable(Failed, true, LINK_LIMIT));
    }

    #[test]
    fn a_window_draws_and_stays_while_its_room_is_listed_and_closes_when_it_is_gone() {
        let (mut s, ctx) = (session(), crate::icons::test_context());
        s.open_window(bots());
        let mut frame = |s: &mut Session| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| { crate::chat_window::show(ui.ctx(), s, std::path::Path::new("root"), &matrix_desktop::Preferences::default(), None, &matrix_desktop::DARK); });
            out.textures_delta.clear();
        };
        frame(&mut s);
        frame(&mut s);
        assert_eq!(s.windows.len(), 1);
        s.sidebar.apply_diff(RoomListDiff::Remove(bots()));
        frame(&mut s);
        assert!(s.windows.is_empty());
    }

    /// One frame of the open windows: every text drawn, with its centre.
    fn window_frame(ctx: &egui::Context, s: &mut Session, events: Vec<egui::Event>) -> Vec<(String, egui::Pos2)> {
        window_frame_at(ctx, s, egui::RawInput { events, ..Default::default() })
    }

    /// Same, with the rest of the input (time, dropped files) set by the caller.
    fn window_frame_at(ctx: &egui::Context, s: &mut Session, mut input: egui::RawInput) -> Vec<(String, egui::Pos2)> {
        fn texts(shape: &egui::epaint::Shape, into: &mut Vec<(String, egui::Pos2)>) {
            match shape {
                egui::epaint::Shape::Text(t) => into.push((t.galley.text().to_owned(), t.pos + t.galley.rect.center().to_vec2())),
                egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| texts(s, into)),
                _ => {}
            }
        }
        input.screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.)));
        let mut out = ctx.run_ui(input, |ui| { crate::chat_window::show(ui.ctx(), s, std::path::Path::new("root"), &matrix_desktop::Preferences::default(), None, &matrix_desktop::DARK); });
        out.textures_delta.clear();
        let mut found = Vec::new();
        out.shapes.iter().for_each(|c| texts(&c.shape, &mut found));
        found
    }

    fn text_at(shown: &[(String, egui::Pos2)], text: &str) -> egui::Pos2 {
        shown.iter().find(|(t, _)| t == text).map(|(_, p)| *p).unwrap_or_else(|| panic!("{text:?} not drawn: {shown:?}"))
    }

    fn click_at(ctx: &egui::Context, s: &mut Session, p: egui::Pos2) -> Vec<(String, egui::Pos2)> {
        let b = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        window_frame(ctx, s, vec![egui::Event::PointerMoved(p)]);
        window_frame(ctx, s, vec![b(true)]);
        window_frame(ctx, s, vec![b(false)]);
        window_frame(ctx, s, vec![])
    }

    /// A session whose main composer is on «Other» and that has a window on «Bots», with a send queue to read.
    fn window_on_bots() -> (Session, egui::Context, matrix_engine::Receiver<matrix_engine::sending::SendRequest>) {
        use std::num::NonZeroUsize;
        let (mut s, ctx) = (session(), crate::icons::test_context());
        s.sidebar.select_outside_view(&other());
        s.drive_history();
        s.open_window(bots());
        let (tx, rx) = matrix_engine::bounded_writes::<matrix_engine::sending::SendRequest>(NonZeroUsize::new(4).unwrap(), |_| true);
        let (_tx_events, rx_events) = matrix_engine::bounded::<matrix_engine::sending::SendEvent>(NonZeroUsize::new(4).unwrap());
        s.send = Some((tx, rx_events));
        window_frame(&ctx, &mut s, vec![]);
        (s, ctx, rx)
    }

    fn window_files(s: &Session) -> Option<usize> { s.windows.iter().next().unwrap().1.attachment.as_ref().map(|p| p.items.len()) }

    // The window's composer routes through the real frame: a file dropped on it or picked in its menu joins ITS preview.
    #[test]
    fn a_file_dropped_on_a_window_joins_its_preview_not_the_main_one() {
        let (mut s, ctx, _rx) = window_on_bots();
        let path = std::env::temp_dir().join(format!("gnobbi-drop-{}.txt", std::process::id()));
        std::fs::write(&path, b"x").unwrap();
        #[derive(Debug)]
        struct Dropped(std::path::PathBuf);
        impl egui::DroppedFile for Dropped {
            fn path(&self) -> &std::path::Path { &self.0 }
            fn bytes(&self) -> Result<Vec<u8>, String> { std::fs::read(&self.0).map_err(|e| e.to_string()) }
        }
        window_frame_at(&ctx, &mut s, egui::RawInput { dropped_files: vec![std::sync::Arc::new(Dropped(path.clone()))], ..Default::default() });
        for _ in 0..200 { if s.take_files() { break; } std::thread::sleep(std::time::Duration::from_millis(10)); }
        let _ = std::fs::remove_file(path);
        assert_eq!((window_files(&s), s.attachment.is_none()), (Some(1), true));
    }

    // A pasted picture, the preview's X and the microphone go through the deferred loop: all for the window.
    #[test]
    fn a_picture_pasted_in_a_window_joins_its_preview_and_its_x_clears_only_it() {
        let (mut s, ctx, _rx) = window_on_bots();
        let shown = window_frame(&ctx, &mut s, vec![]);
        click_at(&ctx, &mut s, text_at(&shown, i18n::t("Write a message")));
        let image = std::sync::Arc::new(egui::ColorImage::filled([2, 2], egui::Color32::RED));
        window_frame(&ctx, &mut s, vec![egui::Event::PasteImage(image)]);
        assert_eq!((window_files(&s), s.attachment.is_none()), (Some(1), true));
        s.attachment = Some(crate::attach::Pending::single("main".into(), vec![1], None));
        s.attach_acts(&crate::attach::Acts { clear: true, ..Default::default() }, Target::Window(bots()));
        assert_eq!((window_files(&s), s.attachment.is_some()), (None, true));
    }

    #[test]
    fn a_poll_sent_from_the_window_dialog_goes_to_the_window_room() {
        let (mut s, ctx, mut rx) = window_on_bots();
        s.windows.iter_mut().next().unwrap().1.poll_open = true;
        s.windows.iter_mut().next().unwrap().1.poll_form = crate::poll::Form::filled("Q", ["a", "b"]);
        let shown = (0..4).map(|_| window_frame(&ctx, &mut s, vec![])).last().unwrap();
        click_at(&ctx, &mut s, text_at(&shown, i18n::t("Send")));
        let poll = rx.try_recv().expect("the poll is sent");
        assert_eq!((poll.scope, poll.poll.is_some()), (bots(), true));
    }

    #[test]
    fn a_sticker_chosen_while_the_window_draws_goes_to_the_window_room() {
        let (mut s, ctx, mut rx) = window_on_bots();
        s.stickers.chosen = Some(matrix_engine::stickers::Sticker { shortcode: "s".into(), body: "s".into(), url: "mxc://t/s".into(), mimetype: None, width: None, height: None, size: None });
        window_frame(&ctx, &mut s, vec![]);
        assert!(s.stickers.chosen.is_none());
        let sent = rx.try_recv().expect("the sticker is sent");
        assert_eq!((sent.scope, sent.sticker.is_some()), (bots(), true));
    }

    // The echo comes from the send queue: a sticker takes the texts' road, not the operations' one (busy with pack reads).
    #[test]
    fn a_sticker_goes_on_the_send_route_at_once() {
        let (mut s, _ctx, mut rx) = window_on_bots();
        s.send_sticker_to(bots(), matrix_engine::stickers::Sticker { shortcode: "s".into(), body: "s".into(), url: "mxc://t/s".into(), mimetype: None, width: None, height: None, size: None });
        assert_eq!(rx.try_recv().map(|r| r.scope).ok(), Some(bots()));
    }

    // The echo is not the end of the send: the picture stays taken until the server confirms or the send fails.
    #[test]
    fn a_sticker_stays_taken_after_its_echo_until_the_send_ends() {
        use matrix_engine::sending::{SendError, SendEvent, SendNotice, SendResult};
        let (mut s, _ctx, _old) = window_on_bots();
        let (tx, mut rx) = matrix_engine::bounded_writes::<matrix_engine::sending::SendRequest>(std::num::NonZeroUsize::new(4).unwrap(), |_| true);
        let (mut events, rx_events) = matrix_engine::bounded::<SendEvent>(std::num::NonZeroUsize::new(4).unwrap());
        s.send = Some((tx, rx_events));
        let url = "mxc://t/s";
        for outcome in [Ok(matrix_domain::EventId::new("$e")), Err(SendError::Transport)] {
            s.send_sticker_to(bots(), matrix_engine::stickers::Sticker { shortcode: "s".into(), body: "s".into(), url: url.into(), mimetype: None, width: None, height: None, size: None });
            let id = rx.try_recv().ok().expect("sent").transaction_id;
            assert!(events.try_send(SendEvent::Notice { scope: bots(), transaction_id: id.clone(), notice: SendNotice::Queued }).is_ok());
            s.drive_history();
            s.stickers.age();
            assert!(s.stickers.is_sending(url), "echoed, still on its way");
            assert!(events.try_send(SendEvent::Result(SendResult { scope: bots(), transaction_id: id, result: outcome })).is_ok());
            s.drive_history();
            assert!(!s.stickers.is_sending(url), "a second send on purpose goes");
        }
        assert_eq!(s.room_error, None, "after the echo «Retry» under the message says it");
    }

    // The note a window recorded goes to the window's room, whatever the main composer shows (no microphone needed).
    #[test]
    fn a_voice_note_recorded_for_a_window_is_sent_to_the_window_room() {
        let (mut s, _ctx, mut rx) = window_on_bots();
        let note = matrix_desktop::voice_attachment(&[1000; 800], 8000, 1 << 20).expect("note");
        s.send_voice(Target::Window(bots()), note);
        let sent = rx.try_recv().expect("the note is sent");
        assert_eq!((sent.scope, sent.attachment.is_some()), (bots(), true));
        assert!(rx.try_recv().is_err() && s.attachment.is_none());
    }

    fn at(t: f64, events: Vec<egui::Event>) -> egui::RawInput { egui::RawInput { time: Some(t), events, ..Default::default() } }

    fn ctrl_z() -> egui::Event {
        egui::Event::Key { key: egui::Key::Z, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers { ctrl: true, command: true, ..Default::default() } }
    }

    /// Clicks the window's message field (at `t`) and returns the position it was found at.
    fn click_field(ctx: &egui::Context, s: &mut Session, t: f64) {
        window_frame_at(ctx, s, at(t, vec![]));
        let field = text_at(&window_frame_at(ctx, s, at(t + 0.1, vec![])), i18n::t("Write a message"));
        let e = |pressed| egui::Event::PointerButton { pos: field, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for (dt, events) in [(0.2, vec![egui::Event::PointerMoved(field)]), (0.3, vec![e(true)]), (0.4, vec![e(false)])] { window_frame_at(ctx, s, at(t + dt, events)); }
    }

    fn window_draft(s: &Session) -> &str { &s.windows.iter().next().unwrap().1.draft }

    /// «hello world» typed in the window's field in two steps, seconds apart (two undo states).
    fn type_hello_world(ctx: &egui::Context, s: &mut Session) {
        click_field(ctx, s, 1.);
        for (i, word) in ["hello ", "world"].iter().enumerate() { window_frame_at(ctx, s, at(3. + 3. * i as f64, vec![egui::Event::Text((*word).into())])); }
        window_frame_at(ctx, s, at(10., vec![]));
        assert_eq!(window_draft(s), "hello world");
    }

    // Two windows draw the composer with the same widget id and the text editor keeps its undo history by id:
    // Ctrl+Z in B must not bring back what was typed in A. A and B are two sessions on one context (the test
    // context cannot open real viewports, so two windows would share one focus).
    #[test]
    fn ctrl_z_in_a_window_does_not_bring_back_the_text_of_another_window() {
        // Control, on its own context: the same keys do undo in the window that typed, so the probe below can see it.
        let (ctx, mut a) = (crate::icons::test_context(), session());
        a.open_window(bots());
        type_hello_world(&ctx, &mut a);
        window_frame_at(&ctx, &mut a, at(15., vec![ctrl_z()]));
        window_frame_at(&ctx, &mut a, at(16., vec![]));
        assert_eq!(window_draft(&a), "hello ", "Ctrl+Z undoes nothing: the probe would prove nothing");
        // Probe: A types, then B (another room) is focused and gets Ctrl+Z.
        let (ctx, mut a, mut b) = (crate::icons::test_context(), session(), session());
        a.open_window(bots());
        b.open_window(other());
        type_hello_world(&ctx, &mut a);
        click_field(&ctx, &mut b, 20.);
        window_frame_at(&ctx, &mut b, at(21., vec![ctrl_z()]));
        window_frame_at(&ctx, &mut b, at(22., vec![]));
        assert_eq!(window_draft(&b), "", "B got A's text back");
    }

    #[test]
    fn a_window_has_its_own_header_and_its_info_and_search_open_inside_it_not_in_the_main_window() {
        use crate::icons::Icon;
        let (mut s, ctx) = (session(), crate::icons::test_context());
        s.sidebar.select_outside_view(&other());
        s.open_window(bots());
        window_frame(&ctx, &mut s, vec![]);
        let shown = window_frame(&ctx, &mut s, vec![]);
        let at = |glyph: char| shown.iter().find(|(t, _)| t.chars().eq([glyph])).map(|(_, p)| *p).unwrap_or_else(|| panic!("{glyph:?} not drawn: {shown:?}"));
        assert!(shown.iter().any(|(t, _)| t == "Bots"), "the room's name is in the header: {shown:?}");
        let (info, search, _dots) = (at(Icon::Info.ch()), at(Icon::MagnifyingGlass.ch()), at(Icon::DotsThreeVertical.ch()));
        let click = |ctx: &egui::Context, s: &mut Session, p: egui::Pos2| {
            let b = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            window_frame(ctx, s, vec![egui::Event::PointerMoved(p)]);
            window_frame(ctx, s, vec![b(true)]);
            window_frame(ctx, s, vec![b(false)]);
            window_frame(ctx, s, vec![])
        };
        click(&ctx, &mut s, info);
        fn flags(s: &Session) -> (bool, bool) { let (_, w) = s.windows.iter().next().unwrap(); (w.info_open, w.search_open) }
        assert_eq!(flags(&s), (true, false));
        click(&ctx, &mut s, search);
        assert_eq!(flags(&s), (false, true));
        assert!(!s.info_open && !s.search_open, "the main window's panels are untouched");
        assert_eq!(s.sidebar.selected().unwrap().scope, other());
    }

    // The Info panel of a window: everything is about the window's room («Bots»), the main window stays on «Other».
    mod window_info {
        use super::*;
        use matrix_domain::role::MemberRole;
        use matrix_engine::operations::{Member, MemberPermissions};

        fn info_on_bots(setup: impl FnOnce(&mut Session)) -> (Session, egui::Context) {
            let (mut s, ctx, _rx) = window_on_bots();
            setup(&mut s);
            s.windows.iter_mut().next().unwrap().1.info_open = true;
            frame(&mut s, &ctx);
            (s, ctx)
        }

        /// What `poll` does for the panel, then the frames that draw it.
        fn frame(s: &mut Session, ctx: &egui::Context) -> Vec<(String, egui::Pos2)> {
            s.queue_lookups();
            (0..3).map(|_| window_frame(ctx, s, vec![])).last().unwrap()
        }

        fn click(s: &mut Session, ctx: &egui::Context, text: &str) -> Vec<(String, egui::Pos2)> {
            let p = find(s, ctx, text);
            click_at(ctx, s, p);
            frame(s, ctx)
        }

        /// The panel is scrolled down until `text` is on screen.
        fn find(s: &mut Session, ctx: &egui::Context, text: &str) -> egui::Pos2 {
            let mut shown = frame(s, ctx);
            for _ in 0..80 {
                if let Some((_, p)) = shown.iter().find(|(t, p)| t.contains(text) && p.y < 560.) { return *p; }
                let over = egui::Event::PointerMoved(egui::pos2(380., 300.));
                let wheel = egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0., -60.), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: Default::default() };
                window_frame(ctx, s, vec![over, wheel]);
                shown = frame(s, ctx);
            }
            panic!("{text:?} not drawn: {shown:?}")
        }

        fn queued(s: &Session) -> impl Iterator<Item = &OperationCommand> { s.op_queue.iter().chain(&s.op_pending) }

        fn member(id: &str, name: &str) -> Member { Member { user_id: id.into(), name: name.into(), avatar: None, role: MemberRole::Member } }

        fn answer_members(s: &mut Session, members: Vec<Member>) {
            s.handle_result(OperationResult::Members { scope: bots(), members: Ok(members), upload_limit: None, partial: None });
        }

        fn asked_members(s: &Session) -> usize { queued(s).filter(|c| matches!(c, OperationCommand::Members { scope } if *scope == bots())).count() }

        fn answer(s: &mut Session, members: Result<Vec<Member>, matrix_engine::operations::OperationError>, partial: Option<u64>) {
            s.handle_result(OperationResult::Members { scope: bots(), members, upload_limit: None, partial });
        }

        #[test]
        fn a_slow_then_failed_members_read_keeps_the_local_rows_with_retry() {
            let (mut s, ctx) = info_on_bots(|_| {});
            answer(&mut s, Ok(vec![member("@bob:t.invalid", "Bob")]), Some(4000));
            find(&mut s, &ctx, "Bob");
            find(&mut s, &ctx, "4000");
            answer(&mut s, Err(matrix_engine::operations::OperationError::Transport), None);
            find(&mut s, &ctx, i18n::t("Couldn't load members"));
            find(&mut s, &ctx, "Bob");
            s.op_queue.clear();
            s.op_pending = None;
            click(&mut s, &ctx, i18n::t("Retry"));
            assert_eq!(asked_members(&s), 1);
            answer(&mut s, Ok(vec![member("@bob:t.invalid", "Bob"), member("@eve:t.invalid", "Eve")]), None);
            find(&mut s, &ctx, "Eve");
            // A later local-only answer never shrinks a complete list.
            answer(&mut s, Ok(vec![member("@bob:t.invalid", "Bob")]), Some(4000));
            find(&mut s, &ctx, "Eve");
        }

        #[test]
        fn a_space_whose_members_fail_offers_retry() {
            let (mut s, _ctx, _rx) = window_on_bots();
            s.open_space(bots(), true);
            answer(&mut s, Err(matrix_engine::operations::OperationError::Transport), None);
            assert!(s.space_view.as_ref().unwrap().members.as_ref().is_some_and(|l| l.failed));
            s.op_queue.clear();
            s.retry_space_members();
            assert!(s.space_view.as_ref().unwrap().members.is_none(), "back to the ring");
            assert_eq!(asked_members(&s), 1);
        }

        #[test]
        fn the_members_of_the_window_room_are_asked_and_listed() {
            let (mut s, ctx) = info_on_bots(|_| {});
            assert_eq!(asked_members(&s), 1);
            answer_members(&mut s, vec![member("@bob:t.invalid", "Bob")]);
            find(&mut s, &ctx, "Bob");
            assert!(s.members.is_none(), "the main window's list is untouched");
            assert_eq!(s.sidebar.selected().unwrap().scope, other());
        }

        #[test]
        fn retry_reads_the_window_members_again() {
            let (mut s, ctx) = info_on_bots(|_| {});
            s.handle_result(OperationResult::Members { scope: bots(), members: Err(matrix_engine::operations::OperationError::Unavailable), upload_limit: None, partial: None });
            s.op_queue.clear();
            s.op_pending = None;
            click(&mut s, &ctx, i18n::t("Retry"));
            assert_eq!(asked_members(&s), 1);
        }

        #[test]
        fn a_member_clicked_in_the_window_opens_its_card_there() {
            let (mut s, ctx) = info_on_bots(|_| {});
            answer_members(&mut s, vec![member("@bob:t.invalid", "Bob")]);
            click(&mut s, &ctx, "Bob");
            assert_eq!(s.profile_window, Some(bots()));
            assert_eq!(s.profile.as_ref().map(|(id, p)| (id.as_str(), p.name.as_str())), Some(("@bob:t.invalid", "Bob")));
            assert!(queued(&s).any(|c| matches!(c, OperationCommand::MemberRights { scope, .. } if *scope == bots())));
            assert!(s.chat_profile.is_none() && !s.info_open);
        }

        #[test]
        fn all_members_opens_the_page_inside_the_window() {
            let (mut s, ctx) = info_on_bots(|_| {});
            answer_members(&mut s, (0..30).map(|i| member(&format!("@u{i}:t.invalid"), &format!("User {i:02}"))).collect());
            let shown = click(&mut s, &ctx, i18n::t("All members"));
            assert!(shown.iter().any(|(t, _)| t == i18n::t("Members")) && shown.iter().any(|(t, _)| t == i18n::t("Search")), "{shown:?}");
            assert!(!s.members_page);
        }

        #[test]
        fn invite_and_unban_in_the_window_are_about_its_room() {
            let (mut s, ctx) = info_on_bots(|_| {});
            for c in [matches!(queued(&s).find(|c| matches!(c, OperationCommand::MemberPermissions { scope } if *scope == bots())), Some(_)), queued(&s).any(|c| matches!(c, OperationCommand::BannedMembers { scope } if *scope == bots()))] {
                assert!(c);
            }
            answer_members(&mut s, vec![member("@bob:t.invalid", "Bob")]);
            s.handle_result(OperationResult::MemberPermissions { scope: bots(), result: Ok(MemberPermissions { can_invite: true, can_kick: true, can_ban: true }) });
            s.handle_result(OperationResult::BannedMembers { scope: bots(), result: Ok(vec![matrix_engine::operations::BannedMember { user_id: "@eve:t.invalid".into(), name: "Eve".into(), avatar: None, reason: None }]) });
            click(&mut s, &ctx, i18n::t("Unban"));
            assert!(queued(&s).any(|c| matches!(c, OperationCommand::Moderate { scope, user_id, .. } if *scope == bots() && user_id == "@eve:t.invalid")));
            find(&mut s, &ctx, i18n::t("Invite"));
            let shown = click(&mut s, &ctx, i18n::t("Invite"));
            assert!(shown.iter().any(|(t, _)| t == i18n::t("Search people")), "the invite search is open in the window: {shown:?}");
            assert!(s.user_search_open() && s.admin.is_none());
        }

        #[test]
        fn addresses_of_the_window_room_are_read_and_changed() {
            let (mut s, ctx) = info_on_bots(|_| {});
            assert!(queued(&s).any(|c| matches!(c, OperationCommand::Aliases { scope, .. } if *scope == bots())));
            let aliases = matrix_engine::alias::RoomAliases { canonical: Default::default(), local: vec!["#bots:t.invalid".into()], can_edit_aliases: true, server: "t.invalid".into() };
            s.handle_result(OperationResult::Aliases { scope: bots(), action: matrix_engine::alias::AliasAction::Load, result: Ok(()), aliases: Some(aliases) });
            find(&mut s, &ctx, "#bots:t.invalid");
            s.op_queue.clear();
            s.op_pending = None;
            click(&mut s, &ctx, i18n::t("Main"));
            assert!(queued(&s).any(|c| matches!(c, OperationCommand::Aliases { scope, action: matrix_engine::alias::AliasAction::SetCanonical { .. } } if *scope == bots())));
            assert!(s.aliases.is_none());
        }

        #[test]
        fn join_requests_of_the_window_room_are_watched_and_accepted() {
            let (mut s, ctx) = info_on_bots(|s| {
                s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: bots(), name: "Bots".into(), unread: 0, info: RoomInfo { joined_members: 2, knock_admin: true, preview: Some("x".into()), ..Default::default() } })));
            });
            assert!(queued(&s).any(|c| matches!(c, OperationCommand::WatchKnocks { scope: Some(r) } if *r == bots())));
            let request = matrix_engine::operations::KnockRequestItem { event_id: "$k".into(), user_id: "@kim:t.invalid".into(), name: "Kim".into(), avatar: None, reason: None, ts: Some(1), seen: true };
            s.handle_result(OperationResult::KnockRequests { scope: bots(), requests: vec![request] });
            click(&mut s, &ctx, &i18n::t("Join requests ({n})").replace("{n}", "1"));
            click(&mut s, &ctx, i18n::t("Accept"));
            assert!(queued(&s).any(|c| matches!(c, OperationCommand::Moderate { scope, user_id, .. } if *scope == bots() && user_id == "@kim:t.invalid")));
        }

        #[test]
        fn debug_mode_copies_the_state_and_reads_the_cache_of_the_window_room() {
            let (mut s, ctx) = info_on_bots(|s| s.developer = true);
            assert!(queued(&s).any(|c| matches!(c, OperationCommand::RoomCache { scope } if *scope == bots())));
            find(&mut s, &ctx, i18n::t("Cache"));
            let (mut s, ctx) = info_on_bots(|s| s.developer = true);
            click(&mut s, &ctx, i18n::t("Copy room state"));
            assert!(queued(&s).any(|c| matches!(c, OperationCommand::RoomStateJson { scope, .. } if *scope == bots())));
        }
    }

    #[test]
    fn a_window_takes_the_room_draft_once_and_gives_it_back_on_close() {
        let mut s = session();
        s.drafts.insert(bots(), "hello".into());
        s.open_window(bots());
        s.open_window(bots());
        assert_eq!(s.windows.len(), 1);
        assert!(!s.drafts.contains_key(&bots()));
        assert_eq!(s.windows.iter().next().unwrap().1.draft, "hello");
        assert_eq!(s.windows.take_raise(), Some(bots()));
        let w = s.windows.close(&bots()).unwrap();
        s.return_draft(bots(), w.draft + "!");
        assert_eq!(s.drafts[&bots()], "hello!");
    }

    #[test]
    fn presence_is_due_when_never_read_or_a_minute_old() {
        let (t0, every) = (std::time::Instant::now(), std::time::Duration::from_secs(60));
        assert!(presence_due(None, t0, every));
        assert!(!presence_due(Some(&(t0, None)), t0 + every / 2, every));
        assert!(presence_due(Some(&(t0, None)), t0 + every, every));
    }

    #[test]
    fn presence_online_dot_goes_out_when_the_value_is_old() {
        let t0 = std::time::Instant::now();
        let p: Presences = [("@a:t".to_owned(), (t0, Some(matrix_engine::presence::Presence::Online)))].into();
        assert!(is_online_at(&p, Some("@a:t"), t0));
        assert!(!is_online_at(&p, Some("@a:t"), t0 + std::time::Duration::from_secs(600)));
    }

    fn queued_reads(s: &Session) -> Vec<String> {
        s.op_queue.iter().filter_map(|c| match c { OperationCommand::ReadPresence { user } => Some(user.clone()), _ => None }).collect()
    }

    fn dm(s: &mut Session, room: &str, peer: &str) {
        s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope(room), name: "Dm".into(), unread: 0,
            info: RoomInfo { joined_members: 2, dm_user_id: Some(peer.into()), ..Default::default() } })));
    }

    #[test]
    fn presence_reads_every_direct_chat_one_at_a_time_and_only_while_watched() {
        let (mut s, ctx) = (session(), egui::Context::default());
        let now = std::time::Instant::now();
        dm(&mut s, "!a:t.invalid", "@a:t");
        dm(&mut s, "!b:t.invalid", "@b:t");
        s.sidebar.select(&bots());
        s.watching = false;
        s.drive_presence(&ctx, now);
        assert!(queued_reads(&s).is_empty(), "nobody is looking");
        s.reading.2 = false;
        s.watching = true;
        s.drive_presence(&ctx, now);
        assert_eq!(queued_reads(&s).len(), 1, "one at a time, whatever the receipts switch says");
        let mut seen = queued_reads(&s);
        for i in 1..=2u32 {
            s.op_queue.clear();
            s.drive_presence(&ctx, now + std::time::Duration::from_millis(i.into()));
            seen.extend(queued_reads(&s));
        }
        seen.sort();
        assert_eq!(seen, ["@a:t", "@b:t"], "each direct chat once; the third round has nothing due");
        s.sidebar.select(&scope("!a:t.invalid"));
        s.op_queue.clear();
        s.presence.clear();
        s.drive_presence(&ctx, now);
        assert_eq!(queued_reads(&s), ["@a:t"], "the open chat goes first");
    }

    fn read(s: &mut Session, user: &str, presence: Option<matrix_engine::presence::Presence>, status: Option<&str>) {
        let ok = presence.is_some() || status.is_some();
        s.handle_result(OperationResult::PresenceRead { user: user.into(), presence, status: status.map(str::to_owned), ok });
    }

    #[test]
    fn presence_support_is_asked_once_after_the_first_publish() {
        let (mut s, ctx) = (session(), egui::Context::default());
        s.watching = false;
        let now = std::time::Instant::now();
        s.drive_presence(&ctx, now);
        assert!(matches!(s.op_queue.as_slice(), [OperationCommand::PublishPresence { .. }, OperationCommand::PresenceSupport]), "{:?}", s.op_queue.len());
        s.op_queue.clear();
        s.reading.2 = !s.reading.2;
        s.drive_presence(&ctx, now);
        assert!(!s.op_queue.iter().any(|c| matches!(c, OperationCommand::PresenceSupport)), "asked once");
        assert!(!s.presence_supported);
        s.handle_result(OperationResult::PresenceSupport { supported: true });
        assert!(s.presence_supported);
    }

    #[test]
    fn a_phrase_follows_what_the_server_says() {
        use matrix_engine::presence::Presence;
        let mut s = session();
        read(&mut s, "@a:t", None, Some("in ferie"));
        assert_eq!(s.statuses.get("@a:t").map(String::as_str), Some("in ferie"));
        read(&mut s, "@a:t", Some(Presence::Online), None);
        assert_eq!(s.statuses.get("@a:t"), None, "removed there, removed here");
        s.user = "@me:t".into();
        assert_eq!(s.own_status, None);
        read(&mut s, "@me:t", None, None);
        assert_eq!(s.own_status, None, "a failed read says nothing");
        read(&mut s, "@me:t", Some(Presence::Online), Some("in ferie"));
        assert_eq!(s.own_status, Some(Some("in ferie".into())));
        read(&mut s, "@me:t", None, None);
        assert_eq!(s.own_status, Some(Some("in ferie".into())), "a failed read never empties ours");
        read(&mut s, "@me:t", Some(Presence::Online), None);
        assert_eq!(s.own_status, Some(None), "removed from another device");
        s.own_status = None;
        s.handle_result(OperationResult::PresenceRead { user: "@me:t".into(), presence: None, status: None, ok: true });
        assert_eq!(s.own_status, Some(None), "never seen online and no phrase: read, and empty");
    }

    #[test]
    fn a_restored_session_learns_its_own_id_from_the_profile() {
        use matrix_engine::verification::VerificationEvent;
        let mut s = session();
        assert_eq!(s.user, "", "nothing was typed");
        let (commands, _keep) = matrix_engine::bounded(std::num::NonZero::new(8).unwrap());
        let (mut events, received) = matrix_engine::bounded(std::num::NonZero::new(8).unwrap());
        s.verification = Some(matrix_desktop::DeviceVerification::new(matrix_domain::AccountId::new(1)));
        s.ver_route = Some((commands, received));
        events.try_send(VerificationEvent::Profile { account_id: matrix_domain::AccountId::new(1), user_id: "@me:t".into(), display_name: None, device_id: None, avatar: None }).ok().expect("room");
        s.poll(&eframe::egui::Context::default(), false, false);
        assert_eq!(s.user, "@me:t");
    }

    #[test]
    fn setting_the_phrase_queues_it_and_takes_the_answer() {
        let mut s = session();
        s.user = "@me:t".into();
        s.own_status = Some(None);
        s.set_status("in ferie".into());
        assert_eq!(s.sent_statuses(), ["in ferie"]);
        s.handle_result(OperationResult::StatusSet { status: Some("in ferie".into()), ok: false });
        assert!(s.status_failed);
        assert_eq!(s.own_status, Some(None), "refused: the server still has none");
        s.set_status("in ferie".into());
        assert!(!s.status_failed, "a new try drops the old error");
        s.handle_result(OperationResult::StatusSet { status: Some("in ferie".into()), ok: true });
        assert_eq!(s.own_status, Some(Some("in ferie".into())));
        assert_eq!(s.statuses.get("@me:t").map(String::as_str), Some("in ferie"), "our own card shows it");
    }

    #[test]
    fn our_phrase_is_read_again_only_when_shown_supported_and_old() {
        let mut s = session();
        s.user = "@me:t".into();
        s.watching = true;
        let now = std::time::Instant::now();
        assert!(!s.read_own_status(now), "nothing published yet");
        s.presence_asked = true;
        assert!(s.read_own_status(now), "unsupported so far: asked again");
        assert!(matches!(s.op_queue.as_slice(), [OperationCommand::PresenceSupport]));
        s.op_queue.clear();
        s.handle_result(OperationResult::PresenceSupport { supported: true });
        assert!(s.read_own_status(now));
        assert_eq!(queued_reads(&s), ["@me:t"]);
        assert!(!s.read_own_status(now + std::time::Duration::from_secs(1)));
        assert!(s.read_own_status(now + OWN_STATUS_EVERY));
    }

    #[test]
    fn the_open_member_card_is_read_first() {
        let (mut s, ctx) = (session(), egui::Context::default());
        dm(&mut s, "!a:t.invalid", "@a:t");
        s.watching = true;
        s.profile = Some(("@card:t".into(), matrix_engine::operations::UserProfile { user_id: "@card:t".into(), name: "C".into(), avatar: None, verified: None, ignored: None }));
        s.drive_presence(&ctx, std::time::Instant::now());
        assert_eq!(queued_reads(&s), ["@card:t"]);
    }

    #[test]
    fn the_header_puts_the_phrase_after_presence_and_typing_wins() {
        use matrix_engine::presence::Presence;
        let mut s = session();
        dm(&mut s, "!a:t.invalid", "@a:t");
        let room = scope("!a:t.invalid");
        assert_eq!(s.header_status(&room), None);
        read(&mut s, "@a:t", None, Some("in ferie"));
        assert_eq!(s.header_status(&room).as_deref(), Some("in ferie"), "a phrase with no presence");
        read(&mut s, "@a:t", Some(Presence::Online), Some("in ferie"));
        let online = matrix_desktop::time_fmt::presence_line(Some(Presence::Online)).unwrap();
        assert_eq!(s.header_status(&room), Some(format!("{online} · in ferie")));
    }

    fn other() -> RoomScope { scope("!other:t.invalid") }

    mod window_shared_tests;
    mod window_dialog_tests;
    mod rights_tests;
    mod window_timeline_tests;

    fn image_row(id: &str) -> matrix_desktop::DemoEvent {
        crate::timeline::test_media(id, matrix_engine::history::MediaKind::Image, "Image", Some(1 << 10))
    }

    #[test]
    fn review_webp_sticker() {
        let mut s = session(); s.media_route = None;
        let id = EventId::new("$sticker:t.invalid");
        let mut row = crate::timeline::test_media(id.as_str(), matrix_engine::history::MediaKind::Image, "Sticker", None);
        let m = row.media.as_mut().unwrap(); m.animated = true;
        m.sticker = Some(matrix_engine::stickers::Sticker { shortcode: "s".into(), body: "s".into(), url: "mxc://t/s".into(), mimetype: Some("image/webp".into()), width: Some(64), height: Some(64), size: Some(1024) });
        s.draft_scope = Some(bots()); s.messages = Some(DemoHistory::seeded(bots(), row)); s.heights.on_screen = vec![id.clone()];
        s.drive_media(&crate::icons::test_context());
        let (mut tx, mut rx) = matrix_engine::bounded(std::num::NonZeroUsize::new(4).unwrap()); s.media.flush(&mut tx);
        let matrix_engine::media::MediaCommand::Download { original_allowed, .. } = rx.try_recv().unwrap() else { panic!() };
        assert!(original_allowed, "WebP sticker requires original; no thumbnail path");
    }

    #[test]
    fn sticker_size_obeys_photo_policy_and_cap() {
        use matrix_desktop::auto_download::{AutoDownload, Kind, Limit, Network, cap};
        let mut row = crate::timeline::test_media("$s:t.invalid", matrix_engine::history::MediaKind::Image, "Sticker", None);
        row.media.as_mut().unwrap().sticker = Some(matrix_engine::stickers::Sticker { shortcode: "s".into(), body: "s".into(), url: "mxc://t/s".into(), mimetype: Some("image/gif".into()), width: None, height: None, size: Some(1024) });
        let mut policy = AutoDownload::default();
        assert!(policy.original_allowed(Kind::Photo, Network::Wifi, media_size(&row)));
        policy.set(Kind::Photo, Network::Wifi, Limit::Never);
        assert!(!policy.original_allowed(Kind::Photo, Network::Wifi, media_size(&row)));
        policy.set(Kind::Photo, Network::Wifi, Limit::Always);
        row.media.as_mut().unwrap().sticker.as_mut().unwrap().size = Some((cap(Kind::Photo) + 1) as u32);
        assert!(!policy.original_allowed(Kind::Photo, Network::Wifi, media_size(&row)));
        row.media.as_mut().unwrap().sticker.as_mut().unwrap().size = None;
        assert!(!policy.original_allowed(Kind::Photo, Network::Wifi, media_size(&row)));
    }

    #[test]
    fn review_unknown_photo_button() {
        let row = crate::timeline::test_media("$p:t.invalid", matrix_engine::history::MediaKind::Image, "Image", None);
        let view = crate::timeline::AutoView { policy: Default::default(), net: matrix_desktop::auto_download::Network::Wifi, fetched: Default::default(), stopped: Default::default() };
        assert!(view.button(&row).is_some(), "no dimensions, no thumbnail, no authorized automatic original: manual action required");
    }

    #[test]
    fn photo_waits_for_inline_result_before_prefetching() {
        let (mut s, ctx) = (session(), crate::icons::test_context());
        s.media_route = None;
        let id = EventId::new("$inline-first:t.invalid");
        s.draft_scope = Some(bots());
        s.messages = Some(DemoHistory::seeded(bots(), image_row(id.as_str())));
        s.heights.on_screen = vec![id.clone()];
        s.drive_media(&ctx);
        assert_eq!(s.media.event(), Some(&id));
        assert!(!s.media.fetching(&id), "do not race the inline fallback with a second original download");
    }

    #[test]
    fn the_viewer_asks_for_the_thumbnail_of_its_own_picture_before_the_others() {
        let (mut s, ctx) = (session(), crate::icons::test_context());
        s.media_route = None;
        let (shown, viewed) = (EventId::new("$shown:t.invalid"), EventId::new("$viewed:t.invalid"));
        s.draft_scope = Some(bots());
        s.messages = Some(DemoHistory::seeded(bots(), image_row(shown.as_str())));
        s.heights.on_screen = vec![shown.clone()];
        s.viewer = Some(crate::viewer::Viewer::new(viewed.clone(), false, "p.png".into()));
        s.drive_media(&ctx);
        assert_eq!(s.media.event(), Some(&viewed), "its thumbnail is what shows if the original does not open");
    }

    #[test]
    fn closing_the_shared_viewer_asks_the_panel_for_the_item_on_screen() {
        use matrix_engine::operations::{SharedItem, SharedKind};
        let mut s = session();
        s.draft_scope = Some(bots());
        let mut st = crate::shared::State::new(bots(), crate::shared::Tab::Photos);
        let ids = ["$a", "$b", "$c", "$d", "$e"];
        for (n, id) in ids.iter().enumerate() {
            let kind = if n == 2 { SharedKind::Video } else { SharedKind::Image };
            st.items.push(SharedItem { event_id: (*id).into(), kind, sender: "@a:s".into(), sender_name: "A".into(), ts: 0, name: String::new(), size: None, duration_ms: None, url: None, thread_root: None });
        }
        s.shared = Some(st);
        let reveal = |s: &Session| s.shared.as_ref().unwrap().reveal.clone();
        // Opened on a photo, forward over the video ($c is not in this tab), back one, closed there: that item.
        s.open_shared_viewer(EventId::new("$a"), false, "a".into());
        s.step_viewer(3); s.step_viewer(-1);
        assert!(s.close_viewer());
        assert_eq!(reveal(&s), Some(EventId::new("$d")));
        assert_eq!(s.shared.as_ref().unwrap().tab, crate::shared::Tab::Photos, "closing keeps the tab");
        // Edges: last item, then first.
        for (open, by, want) in [("$a", 3, "$e"), ("$e", 1, "$e"), ("$d", -2, "$a"), ("$a", -1, "$a")] {
            s.shared.as_mut().unwrap().reveal = None;
            s.open_shared_viewer(EventId::new(open), false, "x".into());
            s.step_viewer(by);
            s.close_viewer();
            assert_eq!(reveal(&s), Some(EventId::new(want)), "{open} {by}");
        }
        // The item left the list while the viewer was open: no request, no panic.
        s.shared.as_mut().unwrap().reveal = None;
        s.open_shared_viewer(EventId::new("$b"), false, "b".into());
        s.shared.as_mut().unwrap().drop_gone(|id| id == "$b");
        s.close_viewer();
        assert_eq!(reveal(&s), None);
        // A viewer opened from the chat leaves the panel alone.
        s.open_viewer(EventId::new("$d"), false, "d".into());
        s.close_viewer();
        assert_eq!(reveal(&s), None);
    }

    #[test]
    fn the_message_icon_closes_the_viewer_and_jumps_to_the_item_it_stepped_to() {
        let mut s = session();
        s.draft_scope = Some(bots());
        s.open_viewer(EventId::new("$a:t.invalid"), false, "a.png".into());
        s.viewer_go(&crate::viewer::Item { id: EventId::new("$b:t.invalid"), video: false, name: "b.png".into() });
        s.info_open = true;
        s.go_to_original(false);
        assert!(s.viewer.is_none());
        assert_eq!(s.search_jump, Some((EventId::new("$b:t.invalid"), false)));
        assert!(s.info_open, "two columns: the side panel stays");
        // One column: the info page would cover the timeline. A failed item still has the icon's action.
        s.open_viewer(EventId::new("$a:t.invalid"), false, "a.png".into());
        s.viewer.as_mut().unwrap().failed = true;
        s.go_to_original(true);
        assert!(!s.info_open && s.viewer.is_none());
        // An item of the open thread leaves the thread as it is.
        let row = |id: &str| { let mut r = image_row(id); r.thread_root = Some(EventId::new("$root")); r };
        s.thread = Some(ThreadState::open(EventId::new("$root"), Some(DemoHistory::seeded(bots(), row("$t:t.invalid")))));
        s.thread.as_mut().unwrap().draft = "typed".into();
        (s.info_open, s.search_jump) = (true, None);
        s.open_viewer(EventId::new("$t:t.invalid"), false, "t.png".into());
        s.go_to_original(false);
        assert_eq!(s.thread.as_ref().unwrap().draft, "typed", "the open thread is not opened again");
        assert!(s.search_jump.is_none() && !s.info_open && s.viewer.is_none());
    }

    #[test]
    fn the_message_icon_of_a_thread_item_opens_its_thread_and_a_main_item_closes_a_hidden_one() {
        use matrix_engine::operations::{SharedItem, SharedKind};
        let mut s = session();
        s.draft_scope = Some(bots());
        let item = |id: &str, root: Option<&str>| SharedItem { event_id: id.into(), kind: SharedKind::Image, sender: "@a:s".into(), sender_name: "A".into(), ts: 0, name: String::new(), size: None, duration_ms: None, url: None, thread_root: root.map(str::to_owned) };
        let mut st = crate::shared::State::new(bots(), crate::shared::Tab::Photos);
        st.items = vec![item("$in:t.invalid", Some("$root")), item("$main:t.invalid", None)];
        s.shared = Some(st);
        s.open_shared_viewer(EventId::new("$in:t.invalid"), false, "a.png".into());
        s.go_to_original(false);
        assert_eq!(s.search_jump, Some((EventId::new("$root"), true)));
        assert!(s.viewer.is_none() && s.shared.is_none());
        // The thread of the item is already open, its row not loaded yet: it stays, no jump.
        s.search_jump = None;
        s.thread = Some(ThreadState::open(EventId::new("$root"), None));
        s.thread.as_mut().unwrap().draft = "typed".into();
        let mut st = crate::shared::State::new(bots(), crate::shared::Tab::Photos);
        st.items = vec![item("$in:t.invalid", Some("$root"))];
        s.shared = Some(st);
        s.open_shared_viewer(EventId::new("$in:t.invalid"), false, "a.png".into());
        s.go_to_original(true);
        assert!(s.search_jump.is_none());
        assert_eq!(s.thread.as_ref().unwrap().draft, "typed");
        // A main-timeline item with another thread open: one column closes it, two keep it.
        for (one_column, thread_stays) in [(false, true), (true, false)] {
            s.thread = Some(ThreadState::open(EventId::new("$other"), None));
            let mut st = crate::shared::State::new(bots(), crate::shared::Tab::Photos);
            st.items = vec![item("$main:t.invalid", None)];
            s.shared = Some(st);
            s.open_shared_viewer(EventId::new("$main:t.invalid"), false, "m.png".into());
            s.go_to_original(one_column);
            assert_eq!(s.search_jump, Some((EventId::new("$main:t.invalid"), false)));
            assert_eq!(s.thread.is_some(), thread_stays);
        }
    }

    #[test]
    fn the_viewer_asks_its_original_again_twice_and_a_new_item_cancels_the_waiting_retry() {
        use matrix_engine::media::{MediaCommand, MediaError};
        let (mut s, ctx) = (session(), crate::icons::test_context());
        s.draft_scope = Some(bots());
        let (a, b) = (EventId::new("$a:t.invalid"), EventId::new("$b:t.invalid"));
        s.open_viewer(a.clone(), false, "a.png".into());
        let (mut tx, mut rx) = matrix_engine::bounded(std::num::NonZeroUsize::new(8).unwrap());
        let mut asked = |s: &mut Session| { s.media.flush(&mut tx); std::iter::from_fn(|| rx.try_recv().ok()).filter_map(|c| match c { MediaCommand::Download { event, original: true, .. } => Some(event), _ => None }).collect::<Vec<_>>() };
        assert_eq!(asked(&mut s), vec![a.clone()], "first read");
        let later = std::time::Instant::now() + std::time::Duration::from_secs(600);
        for round in 1..=2 {
            s.viewer.as_mut().unwrap().set_original(&ctx, Err(MediaError::Failed));
            s.viewer_retry(&ctx, std::time::Instant::now());
            assert!(asked(&mut s).is_empty(), "retry {round} waits");
            s.viewer_retry(&ctx, later);
            assert_eq!(asked(&mut s), vec![a.clone()], "retry {round}");
        }
        s.viewer.as_mut().unwrap().set_original(&ctx, Err(MediaError::Failed));
        s.viewer_retry(&ctx, later);
        assert!(asked(&mut s).is_empty() && s.viewer.as_ref().unwrap().failed, "after two retries it stays failed");
        // A failure waiting for its retry, then another item: nothing is asked for the one left.
        s.viewer = None;
        s.open_viewer(a.clone(), false, "a.png".into());
        asked(&mut s);
        s.viewer.as_mut().unwrap().set_original(&ctx, Err(MediaError::Failed));
        s.viewer_go(&crate::viewer::Item { id: b.clone(), video: false, name: "b.png".into() });
        assert_eq!(asked(&mut s), vec![b], "only the new item is read");
        s.viewer_retry(&ctx, later);
        assert!(asked(&mut s).is_empty(), "the retry of the item left is gone");
    }

    #[test]
    fn a_bigger_preview_size_reads_the_drawn_picture_again() {
        use matrix_desktop::PreviewSize::{Large, Normal, Small};
        let (mut s, ctx) = (session(), crate::icons::test_context());
        let id = EventId::new("$photo:t.invalid");
        let tex = ctx.load_texture("old", egui::ColorImage::example(), Default::default());
        s.pictures.insert(id.clone(), tex.clone());
        s.thumbs.insert("mxc://t/thumb".into(), tex, 16);
        for size in [Normal, Small] {
            crate::media_cards::set_size(&ctx, size);
            s.drive_media(&ctx);
            assert!(!s.media.needs_refresh(&id), "{size:?}: nothing bigger to read");
        }
        assert!(s.thumbs.get("mxc://t/thumb").is_some());
        crate::media_cards::set_size(&ctx, Large);
        s.drive_media(&ctx);
        assert!(s.media.needs_refresh(&id) && s.pictures.contains_key(&id), "read again, the old one stays up");
        assert!(s.thumbs.get("mxc://t/thumb").is_none());
    }

    #[test]
    fn prefetched_photo_reloads_an_already_drawn_thumbnail() {
        use matrix_engine::media::{MediaCommand, MediaEvent};
        let (mut s, ctx) = (session(), crate::icons::test_context());
        s.media_route = None;
        let id = EventId::new("$photo:t.invalid");
        s.sidebar.select_outside_view(&bots());
        s.drive_history();
        s.draft_scope = Some(bots());
        let mut row = image_row(id.as_str());
        row.media.as_mut().unwrap().thumb = Some("mxc://t/photo-thumb".into());
        s.messages = Some(DemoHistory::seeded(bots(), row));
        s.heights.on_screen = vec![id.clone()];
        let old = ctx.load_texture("old", egui::ColorImage::example(), Default::default());
        s.thumbs.insert("mxc://t/photo-thumb".into(), old.clone(), 16);
        s.pictures.insert(id.clone(), old);
        assert!(s.media.request_fetch(bots(), id.clone(), 1024, false));
        let (mut tx, mut rx) = matrix_engine::bounded(std::num::NonZeroUsize::new(4).unwrap());
        s.media.flush(&mut tx);
        let MediaCommand::Prefetch { tag, .. } = rx.try_recv().unwrap() else { panic!("expected prefetch") };
        assert!(s.media.apply(MediaEvent::Prefetched { tag, event: id.clone(), result: Ok(()) }));
        s.drive_media(&ctx);
        assert_eq!(s.media.event(), Some(&id), "the already painted thumbnail must be upgraded");
        assert!(s.pictures.contains_key(&id), "keep the old thumbnail until replacement");
        let (commands, mut command_rx) = matrix_engine::bounded(std::num::NonZeroUsize::new(4).unwrap());
        let (mut event_tx, event_rx) = matrix_engine::bounded(std::num::NonZeroUsize::new(4).unwrap());
        s.media_route = Some((commands, event_rx));
        s.drive_media(&ctx);
        let MediaCommand::Download { tag, .. } = command_rx.try_recv().unwrap() else { panic!("expected inline reload") };
        let response = || {
            let frames = matrix_engine::anim::Frames { width: 1, height: 1, rgba: vec![vec![0, 0, 0, 255], vec![255, 0, 0, 255]], delays_ms: vec![100, 100], scaled: false };
            let preview = matrix_engine::media::Preview { width: 1, height: 1, rgba: frames.rgba[0].clone(), anim: Some(frames) };
            matrix_engine::media::DownloadedPng { variant: matrix_engine::media::MediaVariant::Original, bytes: Vec::new(), preview }
        };
        event_tx.try_send(MediaEvent::Downloaded { tag, event: id.clone(), result: Ok(response()) }).ok().unwrap();
        s.drive_media(&ctx);
        assert!(s.thumbs.get("mxc://t/photo-thumb").is_none(), "animated upgrade must invalidate the old still");
        s.sidebar.select_outside_view(&other());
        s.drive_history();
        assert!(!s.pictures.contains_key(&id));
        s.sidebar.select_outside_view(&bots());
        s.drive_history();
        let mut row = image_row(id.as_str());
        row.media.as_mut().unwrap().thumb = Some("mxc://t/photo-thumb".into());
        s.messages = Some(DemoHistory::seeded(bots(), row));
        s.heights.on_screen = vec![id.clone()];
        s.drive_media(&ctx);
        assert_eq!(s.media.event(), Some(&id), "return must request the cached original, not restore the old still");
        let MediaCommand::Download { tag, .. } = command_rx.try_recv().unwrap() else { panic!("expected cached inline reload") };
        event_tx.try_send(MediaEvent::Downloaded { tag, event: id.clone(), result: Ok(response()) }).ok().unwrap();
        s.drive_media(&ctx);
        assert!(s.pictures.contains_key(&id));
        s.sidebar.select_outside_view(&other());
        s.drive_history();
        let mut row = image_row(id.as_str());
        row.media.as_mut().unwrap().thumb = Some("mxc://t/photo-thumb".into());
        window_with_rows(&mut s, bots(), vec![row]);
        s.windows.iter_mut().next().unwrap().1.heights.on_screen = vec![id.clone()];
        s.drive_media(&ctx);
        assert_eq!(s.media.event(), Some(&id), "a window must also reload the cached original");
        let MediaCommand::Download { tag, .. } = command_rx.try_recv().unwrap() else { panic!("expected window reload") };
        event_tx.try_send(MediaEvent::Downloaded { tag, event: id.clone(), result: Ok(response()) }).ok().unwrap();
        s.drive_media(&ctx);
        assert!(s.pictures.contains_key(&id));
        assert!(!s.still.contains(&id), "the window received animated frames");
    }

    fn window_with_rows(s: &mut Session, room: RoomScope, rows: Vec<matrix_desktop::DemoEvent>) {
        s.open_window(room.clone());
        let (_, w) = s.windows.iter_mut().find(|(sc, _)| **sc == room).unwrap();
        let mut history = DemoHistory::new(room, 0);
        for r in rows { history = DemoHistory::seeded(history.events().first().map_or(r.id.scope.clone(), |e| e.id.scope.clone()), r); }
        w.messages = Some(history);
    }

    #[test]
    fn a_visible_window_photo_starts_the_authorized_original_fetch() {
        let (mut s, ctx) = (session(), crate::icons::test_context());
        s.media_route = None;
        let id = EventId::new("$window-photo:t.invalid");
        window_with_rows(&mut s, bots(), vec![image_row(id.as_str())]);
        s.windows.iter_mut().next().unwrap().1.heights.on_screen = vec![id.clone()];
        s.pictures.insert(id.clone(), ctx.load_texture("old-window", egui::ColorImage::example(), Default::default()));
        let w = &s.windows.iter().next().unwrap().1;
        let on_screen = w.heights.on_screen.iter().collect();
        let picked = pick_media(w.messages.as_ref().unwrap().events().iter(), &on_screen, s.auto.0, s.auto.1, |_| false);
        assert_eq!(picked.files.len(), 1, "window selection: {picked:?}");
        s.drive_media(&ctx);
        assert!(s.media.fetching(&id), "visible photos in windows need the same authorized prefetch");
    }

    #[test]
    fn a_window_on_another_room_asks_for_its_thumbnail_and_keeps_its_pictures_when_the_main_room_changes() {
        let (mut s, ctx) = (session(), crate::icons::test_context());
        s.sidebar.select_outside_view(&other());
        s.drive_history();
        window_with_rows(&mut s, bots(), vec![image_row("$pic:t.invalid")]);
        let id = EventId::new("$pic:t.invalid");
        s.windows.iter_mut().next().unwrap().1.heights.on_screen = vec![id.clone()];
        s.drive_media(&ctx);
        assert_eq!(s.media.event(), Some(&id), "the window's picture is asked for although the main room is another");
        // Pictures: the window's row stays, a row of the old main room goes.
        let tex = || ctx.load_texture("t", egui::ColorImage::example(), Default::default());
        s.pictures.insert(id.clone(), tex());
        s.pictures.insert(EventId::new("$gone:t.invalid"), tex());
        s.sidebar.select_outside_view(&bots());
        s.drive_history();
        assert_eq!(s.pictures.keys().collect::<Vec<_>>(), [&id]);
    }

    #[test]
    fn a_window_picture_already_in_the_thumbnail_cache_comes_back_without_a_request() {
        let (mut s, ctx) = (session(), crate::icons::test_context());
        let mut row = image_row("$cached:t.invalid");
        row.media.as_mut().unwrap().thumb = Some("mxc://t/thumb".into());
        window_with_rows(&mut s, bots(), vec![row]);
        let tex = ctx.load_texture("t", egui::ColorImage::example(), Default::default());
        s.thumbs.insert("mxc://t/thumb".into(), tex, 16);
        s.drive_media(&ctx);
        assert!(s.pictures.contains_key(&EventId::new("$cached:t.invalid")));
        assert!(s.media.event().is_none());
    }

    #[test]
    fn a_grid_thumbnail_dropped_by_the_viewer_is_asked_again_when_it_shows() {
        use matrix_engine::media::{DownloadedPng, MediaCommand, MediaEvent, MediaVariant, Preview};
        let (mut s, ctx) = (session(), crate::icons::test_context());
        let one = std::num::NonZeroUsize::new(2).unwrap();
        let (tx, mut asked) = matrix_engine::bounded_writes::<MediaCommand>(one, |_| false);
        let (mut answers, rx) = matrix_engine::bounded(one);
        s.media_route = Some((tx, rx));
        s.draft_scope = Some(bots());
        s.messages = Some(DemoHistory::new(bots(), 0));
        s.shared = Some(crate::shared::State::new(bots(), crate::shared::Tab::Photos));
        let old = EventId::new("$old:t.invalid");
        s.shared.as_mut().unwrap().visible = vec![old.clone()];
        s.drive_media(&ctx);
        let Ok(MediaCommand::Download { tag, event, .. }) = asked.try_recv() else { panic!("the visible tile is asked for") };
        let preview = Preview { width: 1, height: 1, rgba: vec![255; 4], anim: None };
        let _ = answers.try_send(MediaEvent::Downloaded { tag, event, result: Ok(DownloadedPng { variant: MediaVariant::Thumbnail, bytes: Vec::new(), preview }) });
        s.drive_media(&ctx);
        assert!(s.pictures.contains_key(&old));
        // Scrolled away, then a long walk in the viewer fills the memory over its cap.
        s.shared.as_mut().unwrap().visible.clear();
        let heavy = ctx.load_texture("heavy", egui::ColorImage::filled([1300, 1300], egui::Color32::GRAY), Default::default());
        for n in 0..40 { s.pictures.insert(EventId::new(&format!("$p{n}:t.invalid")), heavy.clone()); }
        s.viewer = Some(crate::viewer::Viewer::new(EventId::new("$p0:t.invalid"), false, "p.png".into()));
        s.drive_media(&ctx);
        assert!(!s.pictures.contains_key(&old), "dropped to hold the cap");
        // Closed, scrolled back to it.
        s.viewer = None;
        s.shared.as_mut().unwrap().visible = vec![old.clone()];
        while asked.try_recv().is_ok() {}
        s.drive_media(&ctx);
        assert!(matches!(asked.try_recv(), Ok(MediaCommand::Download { event, .. }) if event == old), "the tile on screen has no picture: it must be asked again");
    }

    type CountedRoute = matrix_engine::Receiver<matrix_engine::media::MediaCommand>;
    type RouteAnswers = matrix_engine::Sender<matrix_engine::media::MediaEvent>;

    /// A counted media route in place of the worker's.
    fn media_route(s: &mut Session) -> (CountedRoute, RouteAnswers) {
        let two = std::num::NonZeroUsize::new(2).unwrap();
        let (tx, asked) = matrix_engine::bounded_writes(two, |_| false);
        let (answers, rx) = matrix_engine::bounded(two);
        s.media_route = Some((tx, rx));
        (asked, answers)
    }

    /// The thumbnails asked since the last call.
    fn thumbnails_asked(asked: &mut CountedRoute) -> Vec<(matrix_engine::RequestTag, EventId)> {
        std::iter::from_fn(|| asked.try_recv().ok()).filter_map(|c| match c { matrix_engine::media::MediaCommand::Download { tag, event, original: false, .. } => Some((tag, event)), _ => None }).collect()
    }

    fn thumbnail_answer(answers: &mut RouteAnswers, (tag, event): (matrix_engine::RequestTag, EventId), ok: bool) {
        use matrix_engine::media::{DownloadedPng, MediaError, MediaEvent, MediaVariant, Preview};
        let result = if ok { Ok(DownloadedPng { variant: MediaVariant::Thumbnail, bytes: Vec::new(), preview: Preview { width: 1, height: 1, rgba: vec![255; 4], anim: None } }) } else { Err(MediaError::Failed) };
        assert!(answers.try_send(MediaEvent::Downloaded { tag, event, result }).is_ok());
    }

    /// The shared-media grid of the open room with `ids` on screen.
    fn grid_on_screen(s: &mut Session, ids: &[&EventId]) {
        s.draft_scope = Some(bots());
        if s.messages.is_none() { s.messages = Some(DemoHistory::new(bots(), 0)); }
        let mut grid = crate::shared::State::new(bots(), crate::shared::Tab::Photos);
        grid.visible = ids.iter().map(|i| (*i).clone()).collect();
        s.shared = Some(grid);
    }

    #[test]
    fn a_thumbnail_in_flight_is_asked_again_after_the_return_from_the_background() {
        let ((mut s, dir), ctx) = (session_in_dir(), crate::icons::test_context());
        let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        assert!(s.open_room(&bots()));
        for _ in 0..3 { s.poll(&ctx, false, false); }
        let (mut asked, _answers) = media_route(&mut s);
        let old = EventId::new("$old:t.invalid");
        grid_on_screen(&mut s, &[&old]);
        s.drive_media(&ctx);
        assert_eq!(thumbnails_asked(&mut asked).len(), 1, "in flight");
        s.account = Some(AccountId::new(1));
        assert!(s.reconnect(&dirs, dir.join("root"), None).is_ok());
        let (mut asked, _answers) = media_route(&mut s);
        for _ in 0..6 { s.poll(&ctx, false, false); }
        grid_on_screen(&mut s, &[&old]);
        s.drive_media(&ctx);
        let again: Vec<_> = thumbnails_asked(&mut asked).into_iter().map(|(_, e)| e).collect();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(again, vec![old], "the new worker must be asked");
    }

    #[test]
    fn a_parked_account_does_not_hide_or_take_the_retry_of_the_shown_one() {
        let (mut s, mut parked, ctx) = (session(), session(), crate::icons::test_context());
        // As main.rs marks them before polling each with the same context.
        parked.search_from = Some(String::new());
        let (mut asked, mut answers) = media_route(&mut s);
        let old = EventId::new("$old:t.invalid");
        grid_on_screen(&mut s, &[&old]);
        s.drive_media(&ctx);
        thumbnail_answer(&mut answers, thumbnails_asked(&mut asked).remove(0), false);
        s.drive_media(&ctx);
        parked.drive_media(&ctx);
        assert!(crate::media_cards::is_failed(&ctx, old.as_str()), "the shown account's failed tile keeps «Retry»");
        crate::media_cards::press_retry(&ctx, old.as_str());
        parked.drive_media(&ctx);
        s.drive_media(&ctx);
        assert_eq!(thumbnails_asked(&mut asked).len(), 1, "the press reaches the shown account");
    }

    #[test]
    fn a_tile_on_screen_under_the_viewer_is_read_once() {
        let (mut s, ctx) = (session(), crate::icons::test_context());
        let (mut asked, mut answers) = media_route(&mut s);
        let old = EventId::new("$old:t.invalid");
        grid_on_screen(&mut s, &[&old]);
        let heavy = ctx.load_texture("heavy", egui::ColorImage::filled([1300, 1300], egui::Color32::GRAY), Default::default());
        for n in 0..40 { s.pictures.insert(EventId::new(&format!("$p{n}:t.invalid")), heavy.clone()); }
        s.viewer = Some(crate::viewer::Viewer::new(EventId::new("$p0:t.invalid"), false, "p.png".into()));
        let mut reads = 0;
        for _ in 0..10 {
            s.drive_media(&ctx);
            for read in thumbnails_asked(&mut asked) {
                reads += usize::from(read.1 == old);
                thumbnail_answer(&mut answers, read, true);
            }
        }
        assert_eq!((reads, s.pictures.contains_key(&old)), (1, true));
    }

    /// The picture of `id` is delivered, dropped from memory, and must be asked again while on screen.
    fn dropped_is_asked_again(s: &mut Session, id: &EventId) {
        let ctx = crate::icons::test_context();
        let (mut asked, mut answers) = media_route(s);
        s.drive_media(&ctx);
        thumbnail_answer(&mut answers, thumbnails_asked(&mut asked).remove(0), true);
        s.drive_media(&ctx);
        assert!(s.pictures.remove(id).is_some());
        s.thumbs.clear();
        thumbnails_asked(&mut asked);
        s.drive_media(&ctx);
        assert_eq!(thumbnails_asked(&mut asked).into_iter().map(|(_, e)| e).collect::<Vec<_>>(), vec![id.clone()]);
    }

    #[test]
    fn a_dropped_picture_of_the_chat_is_asked_again() {
        let (mut s, id) = (session(), EventId::new("$chat:t.invalid"));
        s.draft_scope = Some(bots());
        s.messages = Some(DemoHistory::seeded(bots(), image_row(id.as_str())));
        s.heights.on_screen = vec![id.clone()];
        dropped_is_asked_again(&mut s, &id);
    }

    #[test]
    fn a_dropped_picture_of_a_window_is_asked_again() {
        let (mut s, id) = (session(), EventId::new("$window:t.invalid"));
        window_with_rows(&mut s, bots(), vec![image_row(id.as_str())]);
        s.windows.iter_mut().next().unwrap().1.heights.on_screen = vec![id.clone()];
        dropped_is_asked_again(&mut s, &id);
    }

    #[test]
    fn a_dropped_thumbnail_of_a_window_grid_is_asked_again() {
        let (mut s, id) = (session(), EventId::new("$grid:t.invalid"));
        window_with_rows(&mut s, bots(), Vec::new());
        s.windows.iter_mut().next().unwrap().1.messages = Some(DemoHistory::new(bots(), 0));
        let mut grid = crate::shared::State::new(bots(), crate::shared::Tab::Photos);
        (grid.visible, grid.in_window) = (vec![id.clone()], true);
        s.shared = Some(grid);
        dropped_is_asked_again(&mut s, &id);
    }

    fn sender_row(id: &str, avatar: &str) -> matrix_desktop::DemoEvent {
        let mut row = image_row(id);
        row.media = None;
        row.sender = Some(matrix_engine::history::HistorySender::new("@peer:t.invalid", None).with_avatar(Some(avatar.into())));
        row
    }

    /// Records the pictures asked for.
    struct Asked(std::sync::Arc<std::sync::Mutex<Vec<String>>>);
    impl matrix_engine::avatar::AvatarSource for Asked {
        fn request(&self, mxc: String, _: std::sync::mpsc::Sender<matrix_engine::avatar::AvatarPicture>) { self.0.lock().unwrap().push(mxc); }
        fn request_large(&self, _: String, _: std::sync::mpsc::Sender<matrix_engine::avatar::AvatarPicture>) {}
        fn request_original(&self, _: String, _: std::sync::mpsc::Sender<matrix_engine::avatar::AvatarPicture>) {}
        fn request_animated(&self, _: String, _: std::sync::mpsc::Sender<matrix_engine::avatar::AvatarPicture>) {}
        fn request_link_preview(&self, _: String, _: std::sync::mpsc::Sender<(String, Option<matrix_engine::link_preview::LinkPreview>)>) {}
    }

    #[test]
    fn the_senders_of_a_window_get_their_avatars_while_the_main_room_is_another() {
        // The folder stays to the end: removed under the opening worker, it ends and empties the slot that holds `Asked`.
        let ((mut s, dir), ctx) = (session_in_dir(), crate::icons::test_context());
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        *s.avatar_slot.lock().unwrap() = Some(Box::new(Asked(asked.clone())));
        window_with_rows(&mut s, bots(), vec![sender_row("$a:t.invalid", "mxc://t/peer")]);
        s.drive_avatars(&ctx);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(asked.lock().unwrap().contains(&"mxc://t/peer".to_owned()));
    }

    #[test]
    fn member_pictures_in_flight_are_capped_and_a_freed_place_goes_to_a_row_on_screen() {
        let ((mut s, dir), ctx) = (session_in_dir(), crate::icons::test_context());
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        *s.avatar_slot.lock().unwrap() = Some(Box::new(Asked(asked.clone())));
        let rows = |from: usize| (from..from + 12).map(|i| format!("mxc://t/m{i}")).collect::<Vec<_>>();
        let show = |s: &mut Session, from: usize| {
            ctx.data_mut(|d| d.insert_temp(egui::Id::new(crate::avatar::MEMBER_AVATARS), rows(from)));
            s.drive_avatars(&ctx);
        };
        let answer = |s: &Session, mxc: String| s.avatar_chan.0.send(matrix_engine::avatar::AvatarPicture { mxc, rgba: None, retry: false, anim: None }).unwrap();
        // Hundreds of rows scrolled past a source that never answers.
        for from in 0..500 { show(&mut s, from); }
        assert_eq!(asked.lock().unwrap().len(), crate::avatar::MEMBER_IN_FLIGHT);
        let first = asked.lock().unwrap()[0].clone();
        answer(&s, first);
        show(&mut s, 500);
        assert_eq!(asked.lock().unwrap()[crate::avatar::MEMBER_IN_FLIGHT..], ["mxc://t/m500".to_owned()]);
        // A still list: each answer brings the next row, until all on screen are done.
        let mut done = 1;
        loop {
            let Some(mxc) = asked.lock().unwrap().get(done).cloned() else { break };
            answer(&s, mxc);
            done += 1;
            show(&mut s, 500);
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(rows(500).iter().all(|m| matches!(s.avatars.get(m), Some(Avatar::Missing))));
    }

    #[test]
    fn a_picture_in_flight_at_reconnect_is_asked_again() {
        let (mut s, dir) = session_in_dir();
        let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        s.avatars.insert("mxc://t/lost".into(), Avatar::Loading);
        s.account = Some(AccountId::new(1));
        assert!(s.reconnect(&dirs, dir.join("root"), None).is_ok());
        let wanted = s.avatar_wanted("mxc://t/lost");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(wanted, "the old worker's answer never comes");
    }

    fn event(id: &str) -> matrix_engine::history::HistoryEvent {
        matrix_engine::history::HistoryEvent {
            forwarded: false, poll: None, location: None, redacted: false, event_id: EventId::new(id), body: "text".into(), outgoing: false,
            timestamp_ms: 1, sender: matrix_engine::history::HistorySender::new("@peer:t.invalid", None), video: None, audio: None,
            styles: Vec::new(), mentions: Vec::new(), highlighted: false, thread: None, thread_root: None, reply_to: None,
            status: false, status_row: None, reactions: Vec::new(), utd: false, attachment_name: None, attachment_size: None, media: None,
        }
    }

    fn answer(tag: &matrix_engine::RequestTag, id: &str) -> matrix_engine::history::HistoryResult {
        matrix_engine::history::HistoryResult { tag: tag.clone(), page: Ok(matrix_engine::history::HistoryPage { tag: tag.clone(), events: vec![event(id)], next: None, local: Vec::new() }) }
    }

    fn ids(h: &Option<DemoHistory>) -> Vec<String> {
        h.iter().flat_map(|m| m.events()).filter_map(|e| match &e.id.id { TimelineId::Server(i) => Some(i.as_str().to_owned()), _ => None }).collect()
    }

    #[test]
    fn two_views_on_one_room_each_get_their_own_page_and_a_closed_window_answer_is_dropped() {
        use std::num::NonZeroUsize;
        let mut s = session();
        let (tx_req, mut rx_req) = matrix_engine::bounded::<matrix_engine::history::HistoryRequest>(NonZeroUsize::new(8).unwrap());
        let (mut tx_res, rx_res) = matrix_engine::bounded::<matrix_engine::history::HistoryResult>(NonZeroUsize::new(8).unwrap());
        s.route = Some((tx_req, rx_res));
        s.sidebar.select_outside_view(&bots());
        s.drive_history();
        s.open_window(bots());
        s.drive_history();
        s.drive_windows(&egui::Context::default());
        let (main_tag, win_tag) = (rx_req.try_recv().expect("main request").tag, rx_req.try_recv().expect("window request").tag);
        // The window's answer first: it must not land in the main room.
        tx_res.try_send(answer(&win_tag, "$w:t.invalid")).ok().unwrap();
        tx_res.try_send(answer(&main_tag, "$m:t.invalid")).ok().unwrap();
        s.drive_history();
        assert_eq!(ids(&s.messages), ["$m:t.invalid"]);
        assert_eq!(ids(&s.windows.iter().next().unwrap().1.messages), ["$w:t.invalid"]);
        // The window is closed: its late answer touches nobody.
        s.windows.close(&bots());
        tx_res.try_send(answer(&win_tag, "$late:t.invalid")).ok().unwrap();
        s.drive_history();
        assert_eq!(ids(&s.messages), ["$m:t.invalid"]);
    }

    #[test]
    fn a_window_reads_its_room_only_with_focus_at_the_bottom_after_the_debounce() {
        let (mut s, ctx) = (session(), egui::Context::default());
        s.account = Some(AccountId::new(1));
        s.open_window(bots());
        let marks = |s: &Session| matches!(&s.op_pending, Some(OperationCommand::MarkRoom { scope, read: true, .. }) if *scope == bots());
        let mut set = |s: &mut Session, reading, after: Option<std::time::Instant>| {
            let w = &mut s.windows.iter_mut().next().unwrap().1;
            (w.reading, w.read_dirty, w.read_after) = (reading, true, after);
        };
        for reading in [(false, true), (true, false), (false, false)] {
            set(&mut s, reading, None);
            s.drive_windows(&ctx);
            assert!(!marks(&s), "no receipt with {reading:?}");
        }
        set(&mut s, (true, true), Some(std::time::Instant::now() + std::time::Duration::from_secs(60)));
        s.drive_windows(&ctx);
        assert!(!marks(&s), "debounce still running");
        set(&mut s, (true, true), Some(std::time::Instant::now()));
        s.drive_windows(&ctx);
        assert!(marks(&s));
        assert!(!s.windows.iter().next().unwrap().1.read_dirty, "owed once");
    }

    #[test]
    fn windows_not_drawn_do_not_read() {
        let mut s = session();
        s.open_window(bots());
        s.windows.iter_mut().next().unwrap().1.reading = (true, true);
        s.windows_unseen();
        assert_eq!(s.windows.iter().next().unwrap().1.reading, (false, false));
    }

    #[test]
    fn a_window_sends_to_its_own_room_while_the_main_one_shows_another() {
        use std::num::NonZeroUsize;
        let mut s = session();
        s.sidebar.select_outside_view(&other());
        s.drive_history();
        let (tx, mut rx) = matrix_engine::bounded_writes::<matrix_engine::sending::SendRequest>(NonZeroUsize::new(4).unwrap(), |_| true);
        let (_tx_events, rx_events) = matrix_engine::bounded::<matrix_engine::sending::SendEvent>(NonZeroUsize::new(4).unwrap());
        s.send = Some((tx, rx_events));
        s.send_to(bots(), "hi".into(), None, Vec::new());
        let request = rx.try_recv().expect("sent");
        assert_eq!((request.scope, request.body.as_str()), (bots(), "hi"));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn every_send_names_its_room_for_the_share_suggestions_and_a_leave_is_remembered() {
        use std::num::NonZeroUsize;
        let mut s = session();
        s.sidebar.select_outside_view(&other());
        s.drive_history();
        let (tx, _rx) = matrix_engine::bounded_writes::<matrix_engine::sending::SendRequest>(NonZeroUsize::new(8).unwrap(), |_| true);
        let (_tx_events, rx_events) = matrix_engine::bounded::<matrix_engine::sending::SendEvent>(NonZeroUsize::new(4).unwrap());
        s.send = Some((tx, rx_events));
        assert_eq!(s.sent_to, None);
        s.send_to(bots(), "hi".into(), None, Vec::new());
        assert_eq!(s.sent_to.take(), Some(bots()));
        s.send_poll(bots(), matrix_domain::PollDraft { question: "Q".into(), answers: vec!["a".into(), "b".into()], multiple: false, disclosed: false });
        assert_eq!(s.sent_to.take(), Some(bots()));
        assert!(!s.left_any);
        s.handle_result(OperationResult::RoomLeft { scope: bots(), result: Ok(()) });
        assert!(s.left_any);
    }

    #[test]
    fn an_empty_room_list_counts_as_arrived_only_once_the_sync_delivered_it() {
        let mut s = session();
        s.sidebar = matrix_desktop::Sidebar::connected(matrix_domain::AccountId::new(1));
        for pending in [None, Some(RoomSyncStatus::Connecting), Some(RoomSyncStatus::SyncFailed)] {
            s.sync = pending;
            assert!(!s.room_list_arrived(), "app start: what was published stays");
        }
        // The last room was left from another device: nothing local says so.
        s.sync = Some(RoomSyncStatus::Ready);
        assert!(!s.left_any);
        assert!(s.room_list_arrived());
    }

    #[test]
    fn a_window_composer_has_the_four_icons_of_the_main_one() {
        use crate::icons::Icon;
        let (mut s, ctx) = (session(), crate::icons::test_context());
        s.sidebar.select_outside_view(&other());
        s.open_window(bots());
        window_frame(&ctx, &mut s, vec![]);
        let shown = window_frame(&ctx, &mut s, vec![]);
        for icon in [Icon::Smiley, Icon::Sticker, Icon::Paperclip, Icon::Microphone] {
            assert!(shown.iter().any(|(t, _)| t.chars().eq([icon.ch()])), "{icon:?} not drawn: {shown:?}");
        }
    }

    #[test]
    fn a_window_attachment_and_poll_go_to_its_room_and_stay_out_of_the_main_composer() {
        use std::num::NonZeroUsize;
        use crate::composer::Pasted;
        let mut s = session();
        s.sidebar.select_outside_view(&other());
        s.drive_history();
        s.open_window(bots());
        let (tx, mut rx) = matrix_engine::bounded_writes::<matrix_engine::sending::SendRequest>(NonZeroUsize::new(4).unwrap(), |_| true);
        let (_tx_events, rx_events) = matrix_engine::bounded::<matrix_engine::sending::SendEvent>(NonZeroUsize::new(4).unwrap());
        s.send = Some((tx, rx_events));
        let window = Target::Window(bots());
        s.attach_image(Pasted::Gif(vec![1, 2, 3]), window.clone());
        assert!(s.attachment.is_none(), "the main composer has nothing");
        assert_eq!(s.windows.iter().next().unwrap().1.attachment.as_ref().map(|p| p.items.len()), Some(1));
        // And the other way: a file for the main composer stays out of the window's.
        s.attach_image(Pasted::Gif(vec![4]), Target::Room);
        assert_eq!(s.attachment.as_ref().map(|p| p.items.len()), Some(1));
        assert_eq!(s.windows.iter().next().unwrap().1.attachment.as_ref().map(|p| p.items.len()), Some(1));
        // The card's X clears the window's own files only.
        s.attach_acts(&crate::attach::Acts { clear: true, ..Default::default() }, window.clone());
        assert!(s.windows.iter().next().unwrap().1.attachment.is_none() && s.attachment.is_some());
        // Send and poll carry the window's scope, never the open room's.
        s.attach_image(Pasted::Gif(vec![5]), window);
        let files = s.windows.iter_mut().next().unwrap().1.attachment.take();
        s.send_to(bots(), String::new(), files, Vec::new());
        s.send_poll(bots(), matrix_domain::PollDraft { question: "Q".into(), answers: vec!["a".into(), "b".into()], multiple: false, disclosed: false });
        let (file, poll) = (rx.try_recv().expect("file"), rx.try_recv().expect("poll"));
        assert_eq!((file.scope, file.attachment.is_some()), (bots(), true));
        assert_eq!((poll.scope, poll.poll.is_some()), (bots(), true));
    }

    #[test]
    fn opening_a_window_takes_the_draft_with_its_mentions_unless_a_reply_or_edit_is_open() {
        let mention = || matrix_engine::sending::Mention { user_id: "@a:t.invalid".into(), label: "@A".into() };
        let mut s = session();
        s.sidebar.select_outside_view(&bots());
        s.drive_history();
        (s.draft, s.mentions) = ("hi @A".into(), vec![mention()]);
        s.open_window(bots());
        let w = s.windows.iter().next().unwrap().1;
        assert_eq!((w.draft.as_str(), w.mentions.len()), ("hi @A", 1));
        assert!(s.draft.is_empty() && s.mentions.is_empty());
        // A reply in progress stays in the main composer.
        s.windows.close(&bots());
        let target = matrix_domain::ScopedTimelineId { scope: bots(), id: TimelineId::Server(EventId::new("$t:t.invalid")) };
        (s.draft, s.target) = ("edit text".into(), Some((target, crate::composer::Mode::Edit)));
        s.open_window(bots());
        assert_eq!(s.draft, "edit text");
        assert!(s.windows.iter().next().unwrap().1.draft.is_empty());
    }

    #[test]
    fn a_link_to_an_event_the_sdk_cannot_fetch_opens_the_room_with_the_error_and_pages_nothing() {
        let mut s = session();
        s.open_link_event(bots(), "$gone:t.invalid");
        assert!(s.search_jump.is_none() && s.jump_after_open.is_none(), "nothing pages before the SDK has answered");
        s.handle_result(OperationResult::EventChecked { scope: bots(), event_id: "$gone:t.invalid".into(), exists: false, thread_root: None, instead: None });
        assert!(s.search_jump.is_none() && s.jump_after_open.is_none(), "no jump, so no page");
        assert_eq!(s.notice.as_deref(), Some(i18n::t("Message not found or inaccessible")));
        assert_eq!(s.sidebar.selected().map(|r| r.scope.clone()), Some(bots()), "the room is open");
        assert!(s.link_jump.is_none() && s.link_started.is_none());
    }

    #[test]
    fn a_link_to_an_event_the_sdk_fetched_jumps_to_it() {
        let mut s = session();
        s.open_link_event(bots(), "$here:t.invalid");
        // an answer for another event is not this link's
        s.handle_result(OperationResult::EventChecked { scope: bots(), event_id: "$other:t.invalid".into(), exists: true, thread_root: None, instead: None });
        assert!(s.search_jump.is_none() && s.jump_after_open.is_none());
        s.handle_result(OperationResult::EventChecked { scope: bots(), event_id: "$here:t.invalid".into(), exists: true, thread_root: None, instead: None });
        assert!(s.search_jump.is_some() || s.jump_after_open.is_some());
        assert!(s.notice.is_none());
    }

    fn put(s: &mut Session, id: &str, name: &str, info: RoomInfo) {
        s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope(id), name: name.into(), unread: 0, info })));
    }

    #[test]
    fn a_replaced_room_opens_from_the_new_ones_link_although_the_list_hides_it() {
        let mut s = session();
        put(&mut s, "!old:t.invalid", "Old", RoomInfo { tombstoned: true, successor: Some("!new:t.invalid".into()), ..Default::default() });
        put(&mut s, "!new:t.invalid", "New", RoomInfo { predecessor: Some("!old:t.invalid".into()), joined_members: 2, ..Default::default() });
        assert!(!s.sidebar.visible_indices().iter().any(|&i| s.sidebar.rooms()[i].name == "Old"), "replaced: not in the list");
        s.open_chain_room("!old:t.invalid");
        assert!(s.follow_pending_open() && s.pending_select.is_none() && s.opened);
        assert_eq!(s.sidebar.selected().map(|r| r.name.as_str()), Some("Old"));
    }

    #[test]
    fn the_new_room_of_another_server_is_joined_with_the_servers_the_chain_knows() {
        let mut s = session();
        put(&mut s, "!old:a.org", "Old", RoomInfo { tombstoned: true, successor: Some("!new".into()), successor_via: vec!["b.org".into()], ..Default::default() });
        s.open_chain_room("!new");
        assert!(matches!(s.op_queue.last(), Some(OperationCommand::JoinRoom { via, from_directory: false, .. }) if via == &["b.org", "a.org"]));
    }

    #[test]
    fn a_new_room_the_active_filter_hides_is_still_selected() {
        let mut s = session();
        s.sidebar.set_query("Bots");
        s.open_chain_room("!other:t.invalid");
        assert!(s.follow_pending_open() && s.pending_select.is_none() && s.opened);
        assert_eq!(s.sidebar.selected().map(|r| r.name.as_str()), Some("Other"));
    }
    fn has(s: &Session, sc: &RoomScope) -> bool { s.sidebar.rooms().iter().any(|r| r.scope == *sc) }
    /// Commands the engine never answers (so nothing wakes the app) still go out, one per pass, without input; then the app rests.
    #[test]
    fn commands_for_the_engine_are_delivered_by_the_repaints_the_app_asks_for() {
        let mut s = session();
        for active in [true, false, true] { s.op_queue.push(OperationCommand::LiveApp { active }); }
        let ctx = egui::Context::default();
        let (mut t, mut passes) = (0., 0);
        loop {
            let input = egui::RawInput { time: Some(t), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| { s.poll(ui.ctx(), false, false); });
            out.textures_delta.clear();
            passes += 1;
            let wait = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            if wait >= std::time::Duration::from_secs(1) { break; }
            t += wait.as_secs_f64().max(0.001);
            // As the app does: the engine's thread needs real time to free the route on a loaded machine.
            std::thread::sleep(wait);
            assert!(passes < 200, "still asking for passes");
        }
        assert!(s.op_queue.is_empty() && s.op_pending.is_none(), "{} commands left when the app went to rest", s.op_queue.len() + usize::from(s.op_pending.is_some()));
    }

    fn leaves(s: &Session) -> usize { s.op_queue.iter().chain(s.op_pending.iter()).filter(|c| matches!(c, OperationCommand::LeaveRoom { .. })).count() }

    /// One frame of the modal; returns the texts drawn with their centre.
    fn frame(ctx: &egui::Context, s: &mut Session, events: Vec<egui::Event>) -> Vec<(String, egui::Pos2)> {
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600., 500.))), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| { crate::list::leave_modal(ui.ctx(), s); crate::list::sticker_ask_modal(ui.ctx(), s); });
        out.textures_delta.clear();
        fn walk(shape: &egui::epaint::Shape, into: &mut Vec<(String, egui::Pos2)>) {
            match shape {
                egui::epaint::Shape::Text(t) => into.push((t.galley.text().to_owned(), t.pos + t.galley.rect.center().to_vec2())),
                egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| walk(s, into)),
                _ => {}
            }
        }
        let mut texts = Vec::new();
        out.shapes.iter().for_each(|c| walk(&c.shape, &mut texts));
        texts
    }

    /// What the modal draws once laid out (the first frame of an area only measures).
    fn seen(ctx: &egui::Context, s: &mut Session) -> Vec<(String, egui::Pos2)> {
        frame(ctx, s, vec![]);
        frame(ctx, s, vec![])
    }

    /// Clicks the button with this label: move, press, release, one settling frame.
    fn click(ctx: &egui::Context, s: &mut Session, label: &str) {
        let at = seen(ctx, s).into_iter().find(|(t, _)| t == label).unwrap_or_else(|| panic!("no «{label}» on screen")).1;
        let b = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for events in [vec![egui::Event::PointerMoved(at)], vec![b(true)], vec![b(false)], vec![]] { frame(ctx, s, events); }
    }

    #[test]
    fn exit_opens_the_modal_with_the_room_name_and_cancel_sends_nothing() {
        let (ctx, mut s) = (crate::icons::test_context(), session());
        s.room_action(bots(), RoomAction::Leave);
        assert_eq!(s.leave_ask, Some(bots()));
        assert_eq!(leaves(&s), 0, "picking «Esci» only asks");
        let texts = seen(&ctx, &mut s);
        assert!(texts.iter().any(|(t, _)| *t == crate::list::leave_question("Bots")), "the question names the room: {texts:?}");
        click(&ctx, &mut s, &i18n::t("Cancel"));
        assert!(s.leave_ask.is_none(), "Cancel closes the modal");
        assert_eq!(leaves(&s), 0, "and sends no leave");
        assert!(!s.sidebar.is_leaving(&bots()) && has(&s, &bots()));
    }

    #[test]
    fn the_red_button_sends_one_leave_and_keeps_the_room_until_the_answer() {
        let (ctx, mut s) = (crate::icons::test_context(), session());
        s.room_action(bots(), RoomAction::Leave);
        click(&ctx, &mut s, &i18n::t("Leave"));
        assert!(s.leave_ask.is_none());
        assert_eq!(leaves(&s), 1);
        assert!(s.sidebar.is_leaving(&bots()) && has(&s, &bots()), "the row waits, nothing is removed before the ok");
        s.leave_room(bots());
        assert_eq!(leaves(&s), 1, "no second request while one is in flight");
    }

    fn members_reads(s: &Session) -> usize { s.op_queue.iter().chain(s.op_pending.iter()).filter(|c| matches!(c, OperationCommand::Members { .. })).count() }

    #[test]
    fn the_members_list_is_read_again_when_the_joined_count_changes() {
        let mut s = session();
        s.sidebar.select(&bots());
        s.draft_scope = Some(bots());
        s.queue_lookups();
        assert_eq!(members_reads(&s), 1);
        s.op_pending = None;
        s.queue_lookups();
        assert_eq!(members_reads(&s), 0, "same count: no new read");
        put(&mut s, "!bots:t.invalid", "Bots", RoomInfo { joined_members: 3, preview: Some("x".into()), ..Default::default() });
        s.queue_lookups();
        assert_eq!(members_reads(&s), 1, "a join from the sync asks again");
    }

    fn live_stops(s: &Session) -> usize { s.op_queue.iter().filter(|c| matches!(c, OperationCommand::LiveStop { .. })).count() }

    /// A refused or failed stop names the cause, ends the readings (the user asked to stop) and leaves «Stop» usable again.
    #[test]
    fn a_failed_live_stop_names_the_cause_stops_the_readings_and_can_be_asked_again() {
        use matrix_engine::operations::OperationError;
        for (error, cause) in [(OperationError::Forbidden, "Not allowed by the server"), (OperationError::Transport, "Operation failed, try again")] {
            let mut s = session();
            s.draft_scope = Some(bots());
            s.live.active = true;
            s.live.mine = Some((bots(), crate::live_location::now_ms() + 3_600_000));
            s.stop_live();
            assert!(s.live.stopping && live_stops(&s) == 1);
            s.op_queue.clear();
            s.handle_result(OperationResult::LiveStopped { scope: bots(), result: Err(error) });
            assert!(!s.live.stopping, "{error:?}: the button is usable again");
            assert_eq!(s.room_error, Some(i18n::t("Live location not stopped: {cause}").replace("{cause}", i18n::t(cause))), "{error:?}");
            assert!(!s.live.read_due(crate::live_location::now_ms()), "{error:?}: the phone is not asked for positions any more");
            s.stop_live();
            assert_eq!(live_stops(&s), 1, "{error:?}: a second «Stop» is queued again");
        }
    }

    fn saves(s: &Session) -> usize { s.stickers.edits.len() + usize::from(s.sticker_from.is_some()) }

    #[test]
    fn a_waiting_room_left_behind_asks_no_repaint_and_reads_again_on_return() {
        use matrix_engine::operations::OperationError as E;
        let (ctx, mut s) = (crate::icons::test_context(), session());
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = asked.clone();
        ctx.set_request_repaint_callback(move |info| sink.lock().unwrap().push(info.delay));
        let a = bots();
        let b = matrix_domain::RoomScope { account_id: a.account_id, room_id: RoomId::new("!other:fixture.invalid") };
        let packs = |s: &Session| s.op_queue.iter().filter(|c| matches!(c, OperationCommand::RoomPacks { .. })).count();
        s.draft_scope = Some(a.clone());
        s.drive_stickers(&ctx);
        // The transient answer came 6 s ago: the 5 s wait is over.
        s.stickers.room_packs_answer(&a, &Err(E::Transport), std::time::Instant::now() - std::time::Duration::from_secs(6));
        s.draft_scope = Some(b.clone());
        s.drive_stickers(&ctx);
        s.stickers.room_packs_answer(&b, &Ok(Vec::new()), std::time::Instant::now());
        for _ in 0..2 {
            ctx.run_ui(Default::default(), |_ui| {}).textures_delta.clear(); // flushes the request made by the drive above, in B before its answer
        }
        asked.lock().unwrap().clear();
        let before = packs(&s);
        for _ in 0..3 {
            ctx.run_ui(Default::default(), |_ui| {}).textures_delta.clear(); // a frame: egui reports repaint requests per pass
            s.drive_stickers(&ctx);
        }
        assert_eq!(*asked.lock().unwrap(), Vec::<std::time::Duration>::new(), "a room left behind must not keep the app repainting");
        assert_eq!(packs(&s), before, "no read for the room left behind");
        s.draft_scope = Some(a);
        s.drive_stickers(&ctx);
        assert_eq!(packs(&s), before + 1, "back in the room, the due read starts");
    }

    #[test]
    fn an_encrypted_picture_asks_first_and_cancel_downloads_and_uploads_nothing() {
        let (ctx, mut s) = (crate::icons::test_context(), session());
        s.draft_scope = Some(bots());
        s.sticker_from_message(EventId::new("$e:t.invalid"), true, true);
        assert!(s.sticker_ask.is_some() && saves(&s) == 0, "asking only");
        let q = i18n::t("The sticker will be saved as an unencrypted file on your server, like all stickers. Continue?");
        assert!(seen(&ctx, &mut s).iter().any(|(t, _)| *t == q), "the question is on screen");
        click(&ctx, &mut s, &i18n::t("Cancel"));
        assert!(s.sticker_ask.is_none() && saves(&s) == 0, "no AddMessage, no original requested");
    }

    /// «Copy» from the tap to the toast, with the engine's answers played on the media route.
    #[test]
    fn copy_picture_answers_with_a_toast_and_a_stale_answer_says_nothing() {
        use matrix_engine::media::{DownloadedPng, MediaCommand, MediaError, MediaEvent, MediaVariant, Preview};
        let (ctx, mut s) = (crate::icons::test_context(), session());
        s.draft_scope = Some(bots());
        let (commands, mut asked) = matrix_engine::bounded::<MediaCommand>(std::num::NonZeroUsize::new(8).unwrap());
        let (mut answers, events) = matrix_engine::bounded::<MediaEvent>(std::num::NonZeroUsize::new(8).unwrap());
        s.media_route = Some((commands, events));
        let picture = |len| DownloadedPng { variant: MediaVariant::Original, bytes: Vec::new(), preview: Preview { width: 1, height: 1, rgba: vec![255; len], anim: None } };
        for (answer, later_copy, expected) in [
            (Err(MediaError::Failed), false, Some("Copy failed")),
            (Err(MediaError::InvalidImage), false, Some("Image cannot be used")),
            (Err(MediaError::UnsupportedType), false, Some("Image cannot be used")),
            (Err(MediaError::TooLarge), false, Some("Copy failed")),
            // Bytes that do not match the size never reach the clipboard.
            (Ok(picture(3)), false, Some("Copy failed")),
            (Err(MediaError::Failed), true, None),
        ] {
            s.notice = None;
            s.copy_picture(EventId::new("$pic:t.invalid"));
            s.drive_media(&ctx);
            let Ok(MediaCommand::Download { tag, event, original: true, .. }) = asked.try_recv() else { panic!("the original is asked for") };
            if later_copy {
                crate::touch_menu::note_copy();
            }
            assert!(answers.try_send(MediaEvent::Downloaded { tag, event, result: answer }).is_ok());
            s.drive_media(&ctx);
            assert_eq!(s.notice.as_deref(), expected.map(i18n::t));
        }
        assert_eq!(saves(&s), 0, "a copy adds no sticker");
    }

    #[test]
    fn save_after_the_question_sends_the_edit_and_a_plain_picture_never_asks() {
        let (ctx, mut s) = (crate::icons::test_context(), session());
        s.draft_scope = Some(bots());
        s.sticker_from_message(EventId::new("$e:t.invalid"), true, true);
        click(&ctx, &mut s, &i18n::t("Save"));
        assert!(s.sticker_ask.is_none());
        assert_eq!(saves(&s), 1);
        s.sticker_from_message(EventId::new("$f:t.invalid"), true, false);
        assert!(s.sticker_ask.is_none(), "plain: no question");
        assert_eq!(saves(&s), 2, "and saved at once");
    }

    #[test]
    fn ok_removes_the_room_at_once_without_a_sync() {
        let mut s = session();
        assert!(s.sidebar.select(&scope("!other:t.invalid")), "another chat is the open one");
        s.leave_room(bots());
        assert!(has(&s, &bots()));
        s.handle_result(OperationResult::RoomLeft { scope: bots(), result: Ok(()) });
        assert!(!has(&s, &bots()) && has(&s, &scope("!other:t.invalid")));
        assert!(!s.sidebar.is_leaving(&bots()) && s.room_error.is_none());
        assert!(!s.left_open, "a room that was not open does not send the shell back to the list");
    }

    #[test]
    fn an_error_keeps_the_room_and_shows_the_error() {
        let mut s = session();
        s.leave_room(bots());
        s.handle_result(OperationResult::RoomLeft { scope: bots(), result: Err(OperationError::Forbidden) });
        assert!(has(&s, &bots()), "the room stays");
        assert!(!s.sidebar.is_leaving(&bots()), "and can be left again");
        assert_eq!(s.room_error, Some(failed("Could not leave the room", Some(i18n::t("Not allowed by the server")))));
        assert!(!s.left_open);
    }

    #[test]
    fn leaving_the_open_chat_goes_back_to_the_list_only_after_the_ok() {
        let mut s = session();
        assert!(s.sidebar.select(&bots()));
        s.leave_room(bots());
        assert!(!s.left_open, "not before the answer");
        s.handle_result(OperationResult::RoomLeft { scope: bots(), result: Err(OperationError::Transport) });
        assert!(!s.left_open && has(&s, &bots()));
        s.leave_room(bots());
        s.handle_result(OperationResult::RoomLeft { scope: bots(), result: Ok(()) });
        assert!(s.left_open && !has(&s, &bots()));
    }

    /// The header «⋮», the long press and the right click all end in `room_action(Leave)`; the space window in `leave_space`.
    #[test]
    fn space_leave_waits_for_the_answer_too() {
        let mut s = session();
        let space = scope("!space:t.invalid");
        s.leave_space(space.clone(), false);
        assert!(s.sidebar.is_leaving(&space));
        s.leave_space(space.clone(), false);
        assert_eq!(s.op_queue.len(), 1, "one request only");
        let answer = |result| OperationResult::SpaceLeft { scope: space.clone(), is_last_owner: None, result };
        s.handle_result(answer(Err(OperationError::Forbidden)));
        assert!(!s.sidebar.is_leaving(&space), "the answer ends the wait");
        assert_eq!(s.room_error, Some(failed("Could not leave the space", Some(i18n::t("Not allowed by the server")))));
        s.leave_space(space.clone(), false);
        s.handle_result(answer(Ok(false)));
        assert!(!s.sidebar.is_leaving(&space) && s.room_error.is_none());
    }

    #[test]
    fn a_failed_room_preview_is_not_remembered_and_a_refusal_forgets_the_rule() {
        let mut s = session();
        let preview = |result| OperationResult::RoomPreview { target: "#a:t.invalid".into(), result };
        s.handle_result(preview(Err(OperationError::Transport)));
        assert!(s.knock_rooms.is_empty(), "an error is not an answer");
        s.handle_result(preview(Ok(true)));
        assert_eq!(s.knock_rooms.get("#a:t.invalid"), Some(&true));
        s.joins.insert("#a:t.invalid".into(), crate::join::JoinState::Knocking);
        s.handle_result(OperationResult::Knocked { target: "#a:t.invalid".into(), result: Err(OperationError::Forbidden) });
        assert!(s.knock_rooms.is_empty(), "the rule changed: asked again next time");
        s.knock_rooms.insert("#a:t.invalid".into(), false);
        s.handle_result(OperationResult::Join { target: "#a:t.invalid".into(), phase: matrix_engine::join::JoinPhase::Refused(OperationError::Forbidden) });
        assert!(s.knock_rooms.is_empty());
    }

    #[test]
    fn declining_a_request_sends_the_decline_that_checks_the_request_is_still_there() {
        use matrix_engine::operations::Moderation;
        let mut s = session();
        s.knocks = Some(crate::knocks::State::new(bots()));
        s.knock_act(crate::knocks::Act::Decline("@u:t.invalid".into(), "no".into()));
        let sent = s.op_queue.iter().any(|c| matches!(c, OperationCommand::Moderate { action: Moderation::Decline(r), .. } if r == "no"));
        assert!(sent, "never a plain kick");
    }

    #[test]
    fn the_edit_form_closes_only_when_every_write_worked() {
        let edit = |pending| RoomEdit { name: "n".into(), topic: String::new(), avatar: None, failed: false, busy: true, scope: bots(), original: ("n".into(), String::new()), access: None, join: String::new(), visibility: None, pending, listing: false, in_window: false };
        let access = |ok: bool| OperationResult::Access { scope: bots(), result: if ok { Ok(matrix_engine::operations::AccessInfo { current: "knock".into(), offered: vec![], can_change: true }) } else { Err(OperationError::Forbidden) } };
        // Name saved, rule refused: the form stays open with «Failed», in either order.
        let mut s = session();
        s.edit = Some(edit(2));
        s.handle_result(OperationResult::RoomEdited { result: Ok(()) });
        assert!(s.edit.as_ref().is_some_and(|e| e.busy), "still waiting for the rule");
        s.handle_result(access(false));
        assert!(s.edit.as_ref().is_some_and(|e| e.failed && !e.busy));
        s.edit = Some(edit(2));
        s.handle_result(access(false));
        s.handle_result(OperationResult::RoomEdited { result: Ok(()) });
        assert!(s.edit.as_ref().is_some_and(|e| e.failed && !e.busy));
        // Both worked: it closes.
        s.edit = Some(edit(2));
        s.handle_result(access(true));
        s.handle_result(OperationResult::RoomEdited { result: Ok(()) });
        assert!(s.edit.is_none());

        // A refused listing change keeps the switch as the server showed it and raises «Failed».
        s.edit = Some(edit(0));
        let listing = |r| OperationResult::Visibility { scope: bots(), result: r };
        let shown = matrix_engine::operations::VisibilityInfo { listed: false, can_change: true };
        s.handle_result(listing(Ok(shown.clone())));
        s.set_visibility(true);
        s.handle_result(listing(Err(OperationError::Forbidden)));
        assert!(s.edit.as_ref().is_some_and(|e| e.failed && e.visibility == Some(Ok(shown))));
    }

    /// The edit form of `title` drawn headless: (label, enabled) of every widget the accessibility tree names.
    fn edit_form(access_can_change: bool, listing: Option<bool>, current: &str, title: &str) -> Vec<(String, bool)> {
        use matrix_engine::operations::{AccessInfo, VisibilityInfo};
        let (mut s, ctx) = (session(), crate::icons::test_context());
        ctx.enable_accesskit();
        let mut e = RoomEdit { name: "n".into(), topic: String::new(), avatar: None, failed: false, busy: false, scope: bots(), original: ("n".into(), String::new()), access: None, join: current.into(), visibility: None, pending: 0, listing: false, in_window: false };
        e.access = Some(AccessInfo { current: current.into(), offered: vec!["public".into(), "knock".into(), "invite".into()], can_change: access_can_change });
        e.visibility = if current == "test-missing-endpoint" { Some(Err(matrix_engine::operations::OperationError::NotFound)) } else { listing.map(|can_change| Ok(VisibilityInfo { listed: true, can_change })) };
        s.edit = Some(e);
        let rights = matrix_engine::EditRights { name: true, topic: true, avatar: false, access: true };
        let mut seen = vec![];
        for _ in 0..3 {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| crate::roomedit::show(ui.ctx(), &mut s, rights, title, &matrix_desktop::DARK));
            out.textures_delta.clear();
            seen = out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes).filter_map(|(_, n)| n.label().or(n.value()).map(|l| (l.to_string(), !n.is_disabled()))).collect();
        }
        seen
    }

    fn state(seen: &[(String, bool)], label: &str) -> Option<bool> { seen.iter().find(|(l, _)| l == label).map(|(_, on)| *on) }

    const SWITCH: &str = "Show in the public directory";

    #[test]
    fn directory_write_error_is_not_lost_when_save_is_pressed() {
        let mut s = session();
        s.edit = Some(RoomEdit { name: "n".into(), topic: String::new(), avatar: None, failed: false, busy: false, scope: bots(), original: ("n".into(), String::new()), access: None, join: String::new(), visibility: Some(Ok(matrix_engine::operations::VisibilityInfo { listed: false, can_change: true })), pending: 0, listing: false, in_window: false });
        s.set_visibility(true);
        s.save_edit();
        s.handle_result(OperationResult::Visibility { scope: bots(), result: Err(OperationError::Forbidden) });
        assert!(s.edit.as_ref().is_some_and(|e| e.failed), "server error lost when Save closes the pending form");
        assert!(s.edit.as_ref().is_some_and(|e| !e.listing && matches!(e.visibility, Some(Ok(matrix_engine::operations::VisibilityInfo { listed: false, .. })))), "switch keeps the server's value");
    }

    #[test]
    fn one_directory_write_at_a_time_and_cancel_drops_the_answer() {
        let mut s = session();
        s.edit = Some(RoomEdit { name: "n".into(), topic: String::new(), avatar: None, failed: false, busy: false, scope: bots(), original: ("n".into(), String::new()), access: None, join: String::new(), visibility: Some(Ok(matrix_engine::operations::VisibilityInfo { listed: false, can_change: true })), pending: 0, listing: false, in_window: false });
        let before = s.op_queue.len();
        s.set_visibility(true);
        s.set_visibility(false);
        assert_eq!(s.op_queue.len(), before + 1, "second write while one is in flight");
        s.handle_result(OperationResult::Visibility { scope: bots(), result: Ok(matrix_engine::operations::VisibilityInfo { listed: true, can_change: true }) });
        assert!(s.edit.as_ref().is_some_and(|e| !e.failed && !e.listing && matches!(e.visibility, Some(Ok(matrix_engine::operations::VisibilityInfo { listed: true, .. })))));
        s.set_visibility(false);
        s.edit = None;
        s.handle_result(OperationResult::Visibility { scope: bots(), result: Err(OperationError::Forbidden) });
        assert!(s.edit.is_none());
    }

    #[test]
    fn missing_directory_endpoint_shows_an_error() {
        for title in ["Edit space", "Edit room"] {
            let seen = edit_form(true, None, "test-missing-endpoint", title);
            assert_eq!(state(&seen, "Operation failed, try again"), Some(true), "{title}: {seen:?}");
        }
    }

    #[test]
    fn the_space_panel_has_the_access_row_and_the_directory_switch() {
        let seen = edit_form(true, Some(true), "public", "Edit space");
        assert!(seen.iter().any(|(l, _)| l == "Edit space"), "{seen:?}");
        // «Chi può entrare»: the three rules offered, usable.
        for rule in ["Public", "On request", "Invite only"] {
            assert_eq!(state(&seen, rule), Some(true), "{rule}: {seen:?}");
        }
        assert_eq!(state(&seen, SWITCH), Some(true), "{seen:?}");
    }

    #[test]
    fn without_rights_neither_the_access_row_nor_the_switch_is_drawn() {
        let seen = edit_form(false, Some(false), "public", "Edit space");
        for label in [SWITCH, "Public", "On request", "Invite only"] {
            assert_eq!(state(&seen, label), None, "{label}: {seen:?}");
        }
    }

    #[test]
    fn with_rights_but_a_rule_that_is_not_public_there_is_the_row_and_no_switch() {
        let seen = edit_form(true, Some(false), "knock", "Edit space");
        assert_eq!(state(&seen, SWITCH), None, "{seen:?}");
        assert_eq!(state(&seen, "Public"), Some(true), "{seen:?}");
    }

    #[test]
    fn the_room_panel_has_the_switch_too_and_none_when_the_server_lacks_the_endpoint() {
        let seen = edit_form(true, Some(true), "public", "Edit room");
        assert!(seen.iter().any(|(l, _)| l == "Edit room"), "{seen:?}");
        assert_eq!(state(&seen, SWITCH), Some(true), "{seen:?}");
        assert_eq!(state(&edit_form(true, None, "public", "Edit room"), SWITCH), None);
    }
}

#[cfg(all(test, not(any(target_os = "ios", target_os = "android"))))]
mod desktop_save_tests {
    use super::*;

    #[test]
    fn the_popups_inspect_goes_before_a_command_holding_the_slot() {
        let dir = std::env::temp_dir().join(format!("gnobbi-inspect-first-{}", std::process::id()));
        let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
        let _ = std::fs::remove_dir_all(&dir);
        let e = crate::timeline::test_media("$m", MediaKind::File, "File", None);
        let id = e.id.clone();
        s.messages = Some(DemoHistory::seeded(id.scope.clone(), e));
        s.open_menu(id.clone(), egui::pos2(100., 120.));
        s.op_pending = Some(OperationCommand::MarkRoom { scope: id.scope, read: true, public: false, main_only: true });
        s.inspect_first();
        assert!(matches!(s.op_pending, Some(OperationCommand::Inspect { .. })));
        assert!(matches!(s.op_queue.first(), Some(OperationCommand::MarkRoom { .. })), "the bumped command is kept");
    }

    #[test]
    fn desktop_save_icon_menu_and_viewer_ask_before_queueing_the_chosen_path() {
        use matrix_domain::{AccountId, RoomId};
        use matrix_engine::{RoomInfo, RoomListDiff, RoomSummary};
        use std::{fs, path::PathBuf, sync::mpsc::Sender};
        for entry in ["icon", "menu", "viewer"] {
            for choice in ["cancel", "alternate", "occupied"] {
                let root = tempfile::tempdir().unwrap();
                let d = root.path();
                let downloads = d.join("System Downloads");
                let server = downloads.join("Gnobbi/mine.invalid");
                fs::create_dir_all(&server).unwrap();
                let room = server.join("Team");
                // The menu exercises fallback; the other two exercise the preferred folder.
                let suggested_dir = if entry == "menu" {
                    fs::write(&room, b"blocks the room folder").unwrap();
                    server
                } else {
                    fs::create_dir(&room).unwrap();
                    room
                };
                let occupied = suggested_dir.join("photo.png");
                fs::write(&occupied, b"keep me").unwrap();
                let elsewhere = d.join("elsewhere");
                fs::create_dir(&elsewhere).unwrap();
                let picked = elsewhere.join("renamed.png");
                let dirs = AppDirs { config: d.join("c"), data: d.join("d"), cache: d.join("k") };
                let mut app = crate::App::new(Some(&dirs), d.join("root"), None, None, false);
                let tokens = app.tokens.clone();
                let kind = if entry == "menu" { MediaKind::File } else { MediaKind::Image };
                let mut row = crate::timeline::test_media("$p", kind, "Image", Some(1024));
                row.attachment_name = Some("photo.png".into());
                row.media.as_mut().unwrap().dims = Some((320, 240));
                let id = row.id.clone();
                let event = EventId::new("$p");
                let scope = id.scope.clone();
                let s = app.session.as_mut().unwrap();
                s.user = "@user:mine.invalid".into();
                s.draft_scope = Some(scope.clone());
                s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
                s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope.clone(), name: "Team".into(), unread: 0, info: RoomInfo::default() })));
                s.messages = Some(DemoHistory::seeded(scope.clone(), row));
                if entry == "menu" {
                    s.open_menu(id, egui::pos2(100., 120.));
                    let tag = s.ops.selection_tag().unwrap().clone();
                    use matrix_engine::operations::MessageDetails;
                    assert!(s.ops.apply(OperationResult::Inspected { tag, target: event.clone(), details: Ok(MessageDetails { body: String::new(), permissions: Default::default() }) }));
                } else if entry == "viewer" {
                    s.viewer = Some(crate::viewer::Viewer::new(event.clone(), false, "photo.png".into()));
                }
                crate::mobile::FORCE_TOUCH.set(false);
                type Proposal = (Option<PathBuf>, String, Sender<Option<PathBuf>>);
                let mut proposal = None;
                let label = i18n::t(if entry == "viewer" { "Save as" } else { "Save" });
                crate::media_cards::probe::press(egui::vec2(1280., 800.), Some(label), |ui| {
                    let ctx = ui.ctx().clone();
                    ctx.data_mut(|d| d.insert_temp(egui::Id::new("test-downloads"), downloads.clone()));
                    match entry {
                        "icon" => app.timeline_panel(ui, &tokens, false),
                        "menu" => crate::message_menu(&ctx, app.session.as_mut().unwrap(), &tokens),
                        _ => app.session.as_mut().unwrap().show_viewer(&ctx),
                    }
                    if let Some(p) = ctx.data(|d| d.get_temp::<Proposal>(egui::Id::new("test-save-proposal"))) {
                        proposal = Some(p);
                    }
                });
                let (dir, filename, reply) = proposal.unwrap_or_else(|| panic!("{entry} did not open the attachment picker"));
                assert_eq!((dir.as_deref(), filename.as_str()), (Some(suggested_dir.as_path()), "2-photo.png"));
                let s = app.session.as_mut().unwrap();
                let capacity = std::num::NonZeroUsize::new(8).unwrap();
                let (commands, mut receiver) = matrix_engine::bounded(capacity);
                let (_events, event_rx) = matrix_engine::bounded(capacity);
                s.media_route = Some((commands, event_rx));
                let ctx = egui::Context::default();
                let tick = |s: &mut Session| {
                    ctx.run_ui(Default::default(), |ui| { s.poll(ui.ctx(), false, false); }).textures_delta.clear();
                };
                tick(s);
                assert!(receiver.try_recv().is_err(), "{entry} must not queue a download while the panel is open");
                assert!(!suggested_dir.join(&filename).exists() && !picked.exists());
                s.close_viewer();
                s.draft_scope = Some(matrix_domain::RoomScope { account_id: scope.account_id, room_id: RoomId::new("!other:fixture.invalid") });
                reply.send(match choice { "alternate" => Some(picked.clone()), "occupied" => Some(occupied.clone()), _ => None }).unwrap();
                tick(s);
                if choice == "alternate" {
                    let MediaCommand::Save { tag, event: target, path } = receiver.try_recv().unwrap() else { panic!("expected a save") };
                    assert_eq!((tag.scope(), target, path), (&scope, event, picked));
                } else {
                    assert!(receiver.try_recv().is_err(), "{entry}/{choice} must not queue a download");
                }
                assert_eq!(fs::read(&occupied).unwrap(), b"keep me");
                assert!(s.pending_save.is_none());
            }
        }
    }
}

/// Reopening the room of the last run (`restore_or_remember_room`) across a restart, on real sessions sharing one root.
#[cfg(test)]
mod restore_tests {
    use super::*;
    use matrix_domain::{AccountId, RoomId, RoomScope};
    use matrix_engine::{RoomInfo, RoomListDiff, RoomSummary};

    const A: &str = "!a:t.invalid";
    const B: &str = "!b:t.invalid";

    fn scope(id: &str) -> RoomScope { RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(id) } }

    /// A session on `dir` (kept, `last_room` lives there) whose list holds rooms A and B.
    fn session(dir: &std::path::Path) -> Session {
        let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
        s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
        for (id, name) in [(A, "A"), (B, "B")] {
            s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope(id), name: name.into(), unread: 0, info: RoomInfo { joined_members: 2, preview: Some("x".into()), ..Default::default() } })));
        }
        s
    }

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("gnobbi-restore-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn saved(d: &std::path::Path) -> String { std::fs::read_to_string(d.join("root/last_room")).unwrap_or_default() }
    fn open(s: &Session) -> Option<String> { s.sidebar.selected().map(|r| r.scope.room_id.as_str().to_owned()) }

    #[cfg(feature = "stt-whisper")]
    fn cached(s: &mut Session, room: &str, event: &str) -> matrix_desktop::transcript_cache::Key {
        use matrix_engine::transcribe::{EngineId, Lang, Transcript};
        let key = matrix_desktop::transcript_cache::Key { account: 1, room: room.into(), event: event.into(), media_hash: [1; 32], engine: EngineId::Apple, lang: Lang::Auto, target: None, via: String::new() };
        s.transcripts.put_if_current(s.transcripts.generation(), key.clone(), Transcript { text: zeroize::Zeroizing::new("synthetic".into()), lang: None, engine: EngineId::Apple });
        key
    }

    #[cfg(feature = "stt-whisper")]
    #[test]
    fn an_account_off_screen_asks_with_the_saved_model() {
        use crate::transcription::{Press, Row};
        let d = dir("transcript-model");
        let mut s = session(&d);
        // Chosen elsewhere, after this session started: it never ran `speech_settings`.
        let dirs = AppDirs { config: d.join("c"), data: d.join("d"), cache: d.join("k") };
        matrix_desktop::speech_models::select(&dirs, "ggml-small-q5_1").unwrap();
        let (ctx, id) = (egui::Context::default(), matrix_domain::ScopedTimelineId { scope: scope(A), id: matrix_domain::TimelineId::Server(EventId::new("$one")) });
        s.speech_act(id.clone(), Press::Start, &ctx);
        let start = std::time::Instant::now();
        while matches!(s.speech.rows.get(&id), Some(Row::Queued)) && start.elapsed() < std::time::Duration::from_secs(10) {
            s.drive_speech(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(matches!(s.speech.rows.get(&id), Some(Row::Consent(m)) if m.id == "ggml-small-q5_1"));
        drop(s);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// «Transcribe» pressed, driven until the model check has answered.
    #[cfg(feature = "stt-whisper")]
    fn ask_transcript(s: &mut Session) -> Option<crate::transcription::Row> {
        use crate::transcription::{Press, Row};
        let (ctx, id) = (egui::Context::default(), matrix_domain::ScopedTimelineId { scope: scope(A), id: matrix_domain::TimelineId::Server(EventId::new("$one")) });
        s.speech_act(id.clone(), Press::Start, &ctx);
        let start = std::time::Instant::now();
        while matches!(s.speech.rows.get(&id), Some(Row::Queued)) && start.elapsed() < std::time::Duration::from_secs(10) {
            s.drive_speech(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        s.speech.rows.get(&id).cloned()
    }

    #[cfg(feature = "stt-whisper")]
    #[test]
    fn an_account_off_screen_checks_the_saved_own_file() {
        use sha2::{Digest, Sha256};
        let d = dir("transcript-own");
        let mut s = session(&d);
        let dirs = AppDirs { config: d.join("c"), data: d.join("d"), cache: d.join("k") };
        let own = format!("custom-{}", Sha256::digest(b"x").iter().map(|b| format!("{b:02x}")).collect::<String>());
        std::fs::write(matrix_desktop::speech_models::path(&dirs, &own).unwrap(), b"x").unwrap();
        matrix_desktop::speech_models::select(&dirs, &own).unwrap();
        // The default is not installed: the job starts only if the saved file is the one checked.
        assert!(matches!(ask_transcript(&mut s), Some(crate::transcription::Row::Running(_))));
        drop(s);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(feature = "stt-whisper")]
    #[test]
    fn an_account_off_screen_returns_to_the_default_when_its_own_file_is_gone() {
        use matrix_desktop::speech_models::{self, DEFAULT};
        let d = dir("transcript-gone");
        let mut s = session(&d);
        s.search_from = Some(String::new());
        let dirs = AppDirs { config: d.join("c"), data: d.join("d"), cache: d.join("k") };
        speech_models::select(&dirs, &format!("custom-{}", "1".repeat(64))).unwrap();
        ask_transcript(&mut s);
        assert_eq!(speech_models::selected(&dirs), DEFAULT);
        assert!(!dirs.models().unwrap().join("speech-model").exists(), "the default is not saved as a choice");
        assert!(matches!(ask_transcript(&mut s), Some(crate::transcription::Row::Consent(m)) if m.id == DEFAULT));
        // A finished import is another matter: it waits for the settings, which take it.
        s.speech_run.on_imported(Ok("ggml-small-q5_1".into()));
        s.drive_speech(&egui::Context::default());
        assert_eq!(s.speech_run.take_switch(), Some(Some("ggml-small-q5_1".into())));
        drop(s);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(feature = "stt-whisper")]
    #[test]
    fn a_base_install_without_a_choice_stays_on_base_and_only_a_pick_is_saved() {
        use matrix_desktop::speech_models;
        let (base, small) = ("ggml-base-q5_1", "ggml-small-q5_1");
        let d = dir("transcript-base");
        let mut s = session(&d);
        let dirs = AppDirs { config: d.join("c"), data: d.join("d"), cache: d.join("k") };
        std::fs::write(speech_models::path(&dirs, base).unwrap(), b"x").unwrap();
        let choice = dirs.models().unwrap().join("speech-model");
        let (ctx, mut state) = (egui::Context::default(), crate::transcription::Settings::default());
        s.speech_settings(&mut state, false, &ctx);
        assert_eq!((state.selected.as_deref(), choice.exists()), (Some(base), false));
        (state.selected, state.picked) = (Some(small.into()), true);
        s.speech_settings(&mut state, false, &ctx);
        assert_eq!(std::fs::read_to_string(&choice).unwrap(), small);
        // A finished import is a choice too.
        s.speech_run.on_imported(Ok(base.into()));
        s.speech_settings(&mut state, false, &ctx);
        assert_eq!(std::fs::read_to_string(&choice).unwrap(), base);
        drop(s);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(feature = "stt-whisper")]
    #[test]
    fn the_next_action_on_the_models_takes_the_refusal_off_the_page() {
        use crate::transcription::{OwnPress, Press};
        let d = dir("model-refusal");
        let mut s = session(&d);
        let ctx = egui::Context::default();
        let actions: [fn(&mut crate::transcription::Settings); 3] = [
            |state| state.action = Some(Press::Delete),
            |state| state.own_action = Some(OwnPress::Delete("en-nl".into())),
            |state| state.translation_action = Some(("it", Press::Cancel)),
        ];
        for (n, act) in actions.into_iter().enumerate() {
            let mut state = crate::transcription::Settings::default();
            s.speech_settings(&mut state, false, &ctx);
            s.speech_run.on_imported(Err(matrix_desktop::speech_models::Refused::Invalid));
            s.translation.refuse();
            s.speech_settings(&mut state, false, &ctx);
            assert!(state.import_error.is_some() && state.own_error.is_some(), "{n}: a frame without actions keeps the lines");
            act(&mut state);
            s.speech_settings(&mut state, false, &ctx);
            assert!(state.import_error.is_none() && state.own_error.is_none(), "{n}");
        }
        drop(s);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(feature = "stt-whisper")]
    #[test]
    fn sync_redaction_and_gap_remove_cached_transcripts() {
        let d = dir("transcript-redaction");
        let mut s = session(&d);
        let a = cached(&mut s, A, "$one");
        let b = cached(&mut s, B, "$two");
        s.handle_result(OperationResult::TranscriptInvalidated { scope: Some(scope(A)), events: vec!["$one".into()] });
        assert!(s.transcripts.get(&a).is_none());
        assert!(s.transcripts.get(&b).is_some());
        s.handle_result(OperationResult::TranscriptInvalidated { scope: None, events: Vec::new() });
        assert!(s.transcripts.get(&b).is_none());
        drop(s);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(feature = "stt-whisper")]
    #[test]
    fn redaction_logout_and_gap_also_clear_the_transcript_rows_and_the_job() {
        use crate::transcription::Row;
        let d = dir("transcript-rows");
        let mut s = session(&d);
        let (a, b) = (scope(A), scope(B));
        let id = |scope: &matrix_domain::RoomScope, e: &str| matrix_domain::ScopedTimelineId { scope: scope.clone(), id: matrix_domain::TimelineId::Server(matrix_domain::EventId::new(e)) };
        let rows = |s: &mut Session| { let m = std::sync::Arc::make_mut(&mut s.speech.rows); m.insert(id(&a, "$one"), Row::Empty); m.insert(id(&a, "$two"), Row::Empty); m.insert(id(&b, "$one"), Row::Empty); };
        rows(&mut s);
        s.handle_result(OperationResult::TranscriptInvalidated { scope: Some(a.clone()), events: vec!["$one".into()] });
        assert!(s.speech.rows.get(&id(&a, "$one")).is_none() && s.speech.rows.get(&id(&a, "$two")).is_some() && s.speech.rows.get(&id(&b, "$one")).is_some());
        s.handle_result(OperationResult::TranscriptInvalidated { scope: Some(a.clone()), events: Vec::new() });
        assert!(s.speech.rows.get(&id(&a, "$two")).is_none() && s.speech.rows.get(&id(&b, "$one")).is_some(), "a gap in a room empties that room only");
        s.handle_result(OperationResult::TranscriptInvalidated { scope: None, events: Vec::new() });
        assert!(s.speech.rows.is_empty());
        rows(&mut s);
        s.clear_transcripts();
        assert!(s.speech.rows.is_empty(), "logout and account change empty the view with the cache");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(feature = "stt-whisper")]
    #[test]
    fn account_switch_discards_both_sessions_transcripts() {
        let (mut app, dirs) = two_accounts_one_in_a_space("transcript-switch", true);
        let a = cached(app.session.as_mut().unwrap(), A, "$one");
        let b = cached(&mut app.parked[0].session, B, "$two");
        app.switch_to(0);
        assert!(app.session.as_mut().unwrap().transcripts.get(&b).is_none());
        assert!(app.parked[0].session.transcripts.get(&a).is_none());
        drop(app);
        for d in dirs { let _ = std::fs::remove_dir_all(&d); }
    }

    #[test]
    fn repeated_clicks_start_one_direct_chat() {
        let d = dir("dm-once");
        let mut s = session(&d);
        s.start_dm("@b:x.test".into());
        s.start_dm("@b:x.test".into());
        assert_eq!(s.op_queue.len(), 1);
        s.handle_result(OperationResult::RoomStarted { result: Ok(scope(B)) });
        s.start_dm("@b:x.test".into());
        assert_eq!(s.op_queue.len(), 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn feedback_composer_has_blank_line_after_diagnostic() {
        let d = dir("feedback-composer");
        let mut s = session(&d);
        s.send_feedback();
        s.handle_result(OperationResult::RoomStarted { result: Ok(scope(B)) });
        assert_eq!(s.drafts.get(&scope(B)).unwrap(), &format!("{}\n\n", matrix_desktop::feedback::diagnostic()));
        s.draft = s.drafts.remove(&scope(B)).unwrap();
        s.draft_scope = Some(scope(B));
        let ctx = egui::Context::default();
        s.focus_feedback_composer(&ctx);
        let cursor = egui::TextEdit::load_state(&ctx, egui::Id::new("composer-text")).unwrap().cursor.char_range().unwrap();
        assert_eq!(usize::from(cursor.primary.index), s.draft.chars().count());
        assert!(cursor.is_empty());
        assert_eq!(ctx.memory(|m| m.focused()), Some(egui::Id::new("composer-text")));
        s.draft.clear();
        s.send_feedback();
        s.handle_result(OperationResult::RoomStarted { result: Ok(scope(B)) });
        assert_eq!(s.draft, format!("{}\n\n", matrix_desktop::feedback::diagnostic()));
        s.draft = "my draft".into();
        s.send_feedback();
        s.handle_result(OperationResult::RoomStarted { result: Ok(scope(B)) });
        assert_eq!(s.draft, "my draft");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn feedback_attaches_the_log_only_when_there_is_one() {
        let d = dir("feedback-log");
        let mut s = session(&d);
        s.draft_scope = Some(scope(B));
        s.attach_log(&scope(B));
        let has = matrix_desktop::error_log::read_log().is_some();
        assert_eq!(s.attachment.is_some(), has, "no log, no file");
        s.attach_log(&scope(B));
        assert_eq!(s.attachment.as_ref().map_or(0, |p| p.items.len()), usize::from(has), "a second click adds nothing");
        // Same for a room that is not the open one: its file waits on the shelf, once.
        s.draft_scope = None;
        s.attachment = None;
        s.attach_log(&scope(B));
        s.attach_log(&scope(B));
        s.shelf.switch(&mut s.attachment, None, Some(&scope(B)));
        assert_eq!(s.attachment.as_ref().map_or(0, |p| p.items.len()), usize::from(has), "one file on the shelf");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn open_a_then_b_and_restart_reopens_b() {
        let d = dir("ab");
        let mut s = session(&d);
        for room in [A, B] {
            assert!(s.sidebar.select(&scope(room)));
            s.restore_or_remember_room();
        }
        assert_eq!(saved(&d), B);
        drop(s);
        let mut s = session(&d);
        s.restore_or_remember_room();
        assert_eq!(open(&s).as_deref(), Some(B), "the list's own first pick must not win over the saved room");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn closing_right_after_the_click_keeps_the_new_room_without_the_restoring_window() {
        let d = dir("quick");
        std::fs::create_dir_all(d.join("root")).unwrap();
        std::fs::write(d.join("root/last_room"), "!c:t.invalid").unwrap();
        // Restart on C, not in the list yet: still restoring, no live sync yet (the 20 s window has not started), the user clicks B at once.
        let mut s = session(&d);
        s.restore_or_remember_room();
        assert!(s.restoring && open(&s).as_deref() == Some(A), "waiting for C on the list's first pick");
        assert!(s.sidebar.select(&scope(B)));
        s.restore_or_remember_room();
        assert!(!s.restoring, "the user's click ends the restore");
        assert_eq!(open(&s).as_deref(), Some(B), "the restore must not pull the room back");
        assert_eq!(saved(&d), B, "a quit after the click must reopen B, not A");
        s.restore_or_remember_room();
        assert_eq!(open(&s).as_deref(), Some(B));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_filter_hiding_the_saved_room_still_opens_it() {
        let d = dir("filter");
        std::fs::create_dir_all(d.join("root")).unwrap();
        std::fs::write(d.join("root/last_room"), B).unwrap();
        let mut s = session(&d);
        s.sidebar.set_query("a");
        assert!(s.sidebar.visible_indices().iter().all(|&i| s.sidebar.rooms()[i].scope.room_id.as_str() != B), "B is hidden by the filter");
        s.restore_or_remember_room();
        assert_eq!(open(&s).as_deref(), Some(B), "the saved room opens outside the view");
        assert_eq!(s.sidebar.position_of(&scope(B)), None);
        assert_eq!(s.sidebar.picks(), 0);
        assert!(!s.opened, "automatic restore does not dismiss the compact list");
        assert!(!s.restoring);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn review_pending_filtered_room_must_override_restore() {
        let d = dir("review-pending-filtered");
        std::fs::create_dir_all(d.join("root")).unwrap();
        std::fs::write(d.join("root/last_room"), "!c:t.invalid").unwrap();
        let mut s = session(&d);
        s.sidebar.set_query("a");
        s.restore_or_remember_room();
        s.pending_select = Some(scope(B));
        assert!(s.follow_pending_open());
        assert!(s.opened, "an explicit open dismisses the compact list");
        s.restore_or_remember_room();
        assert_eq!(open(&s).as_deref(), Some(B));
        assert_eq!(saved(&d), B);
        assert!(!s.restoring);
        assert_eq!(s.sidebar.position_of(&scope(B)), None);
        s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary {
            scope: scope("!c:t.invalid"), name: "C".into(), unread: 0,
            info: RoomInfo { joined_members: 2, preview: Some("x".into()), ..Default::default() },
        })));
        assert!(!s.restore_or_remember_room());
        assert_eq!(open(&s).as_deref(), Some(B), "the late sync of C must not steal B");
        assert_eq!(saved(&d), B);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn filtered_room_link_saves_even_if_its_event_is_missing() {
        let d = dir("filtered-link");
        std::fs::create_dir_all(d.join("root")).unwrap();
        std::fs::write(d.join("root/last_room"), A).unwrap();
        let mut s = session(&d);
        s.sidebar.set_query("a");
        s.open_link_event(scope(B), "$missing");
        s.link_event_checked(&scope(B), false);
        assert_eq!(open(&s).as_deref(), Some(B));
        assert_eq!(saved(&d), B);
        assert_eq!(s.sidebar.position_of(&scope(B)), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn room_started_before_first_restore_tick_is_saved_before_exit() {
        let d = dir("started-first-tick");
        std::fs::create_dir_all(d.join("root")).unwrap();
        std::fs::write(d.join("root/last_room"), A).unwrap();
        let mut s = session(&d);
        s.sidebar.set_query("a");
        assert!(s.handle_result(OperationResult::RoomStarted { result: Ok(scope(B)) }));
        assert!(s.follow_pending_open());
        assert_eq!(saved(&d), B, "no second poll or exit callback is needed");
        assert!(!s.restore_or_remember_room());
        assert_eq!(open(&s).as_deref(), Some(B));
        drop(s);
        let mut restarted = session(&d);
        restarted.restore_or_remember_room();
        assert_eq!(open(&restarted).as_deref(), Some(B));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn review_json_parked() {
        let ctx = crate::icons::test_context();
        let (source, target) = (dir("probe-source"), dir("probe-target"));
        let mut app = crate::App::new(None, source.join("root"), None, None, false);
        app.session = Some(session(&source));
        app.parked.push(crate::Parked { root: target.join("root"), session: session(&target), recorded: false });
        app.session.as_mut().unwrap().request_json(scope(A), matrix_domain::EventId::new("$a"));
        let old_request = app.session.as_ref().unwrap().json_request;
        app.switch_to(0);
        app.session.as_mut().unwrap().request_json(scope(B), matrix_domain::EventId::new("$b"));
        let mut copies = vec![];
        for (i,id) in ["$b","$a"].into_iter().enumerate() {
            let s = if i==0 {app.session.as_mut().unwrap()} else {&mut app.parked[0].session};
            let request = if i == 0 { s.json_request } else { old_request };
            s.handle_result(super::OperationResult::EventJson {target: matrix_domain::EventId::new(id), request, json:Some(id.into())});
            let mut out = ctx.run_ui(Default::default(), |ui| {
                app.session.as_mut().unwrap().poll(ui.ctx(),false,false);
                app.parked[0].session.poll(ui.ctx(),false,false);
            });
            out.textures_delta.clear();
            for c in out.platform_output.commands {if let egui::OutputCommand::CopyText(t)=c { copies.push(t); }}
        }
        assert_eq!(copies,["$b"]);
    }

    #[test]
    fn review_json_widget() {
        for cut in [false, true] {
            for ready in [false, true] {
                json_widget_copy_case(cut, ready);
            }
        }
    }

    fn json_widget_copy_case(cut: bool, ready: bool) {
        let ctx = crate::icons::test_context();
        let source = dir("widget-selection");
        let mut app = crate::App::new(None, source.join("root"), None, None, false);
        app.session = Some(session(&source));
        let id = egui::Id::new("draft");
        let mut draft = String::from("B");
        let mut copies = vec![];
        let s = app.session.as_mut().unwrap();
        s.request_json(scope(A), matrix_domain::EventId::new("$a"));
        let request = s.json_request;
        for frame in 0..3 {
            let mut raw = egui::RawInput::default();
            if frame == 1 { raw.events.push(if cut { egui::Event::Cut } else { egui::Event::Copy }); }
            if frame == 1 && ready {
                app.session.as_mut().unwrap().handle_result(super::OperationResult::EventJson { target: matrix_domain::EventId::new("$a"), request, json: Some("A".into()) });
            }
            eframe::App::raw_input_hook(&mut app, &ctx, &mut raw);
            let s = app.session.as_mut().unwrap();
            if frame == 2 && !ready { s.handle_result(super::OperationResult::EventJson {target: matrix_domain::EventId::new("$a"), request, json:Some("A".into())}); }
            let mut out = ctx.run_ui(raw, |ui| {
                s.poll(ui.ctx(),false,false);
                let mut o = egui::TextEdit::multiline(&mut draft).id(id).show(ui);
                if frame == 0 {
                    o.response.request_focus();
                    o.state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0),egui::text::CCursor::new(1))));
                    o.state.store(ui.ctx(),id);
                }
            });
            out.textures_delta.clear();
            for c in out.platform_output.commands {if let egui::OutputCommand::CopyText(t)=c { copies.push(t); }}
        }
        assert_eq!(copies,["B"], "cut={cut}, ready={ready}");
        assert_eq!(draft, if cut { "" } else { "B" });
        let s = app.session.as_mut().unwrap();
        s.request_json(scope(A), matrix_domain::EventId::new("$fresh"));
        s.handle_result(super::OperationResult::EventJson { target: matrix_domain::EventId::new("$fresh"), request: s.json_request, json: Some("fresh".into()) });
        let mut out = ctx.run_ui(Default::default(), |ui| { s.poll(ui.ctx(), false, false); });
        out.textures_delta.clear();
        assert!(out.platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t == "fresh")));
    }

    #[test]
    fn review_json_then_copy_text() {
        let ctx = crate::icons::test_context();
        let mut s = session(&dir("probe-text"));
        s.request_json(scope(A), matrix_domain::EventId::new("$a"));
        let mut copies = vec![];
        for i in 0..2 {
            if i==1 { s.handle_result(super::OperationResult::EventJson {target: matrix_domain::EventId::new("$a"), request:s.json_request, json:Some("$a".into())}); }
            let mut out = ctx.run_ui(Default::default(), |ui| {
                s.poll(ui.ctx(),false,false);
                if i==0 {crate::touch_menu::copy_message(ui.ctx(),"text B".into());}
            });
            out.textures_delta.clear();
            for c in out.platform_output.commands {if let egui::OutputCommand::CopyText(t)=c { copies.push(t); }}
        }
        assert_eq!(copies,["text B"]);
    }

    #[test]
    fn ready_room_state_is_cancelled_by_text_and_fresh_request_still_copies() {
        let ctx = crate::icons::test_context();
        let mut s = session(&dir("copy-state"));
        s.request_room_state(scope(A));
        s.handle_result(super::OperationResult::EventJson { target: matrix_domain::EventId::new("$state"), request: s.json_request, json: Some("state".into()) });
        let mut out = ctx.run_ui(Default::default(), |ui| crate::touch_menu::copy_message(ui.ctx(), "text".into()));
        out.textures_delta.clear();
        let mut out = ctx.run_ui(Default::default(), |ui| { s.poll(ui.ctx(), false, false); });
        out.textures_delta.clear();
        assert!(!out.platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(_))));
        s.request_room_state(scope(A));
        s.handle_result(super::OperationResult::EventJson { target: matrix_domain::EventId::new("$state"), request: s.json_request, json: Some("fresh".into()) });
        let mut out = ctx.run_ui(Default::default(), |ui| { s.poll(ui.ctx(), false, false); });
        out.textures_delta.clear();
        assert!(out.platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t == "fresh")));
    }

    #[test]
    fn returning_to_an_account_does_not_restore_its_json_copy() {
        let ctx = crate::icons::test_context();
        let (source, target) = (dir("return-source"), dir("return-target"));
        let mut app = crate::App::new(None, source.join("root"), None, None, false);
        app.session = Some(session(&source));
        app.parked.push(crate::Parked { root: target.join("root"), session: session(&target), recorded: false });
        let s = app.session.as_mut().unwrap();
        s.request_json(scope(A), matrix_domain::EventId::new("$a"));
        let request = s.json_request;
        s.handle_result(super::OperationResult::EventJson { target: matrix_domain::EventId::new("$a"), request, json: Some("ready".into()) });
        app.switch_to(0);
        app.switch_to(0);
        let s = app.session.as_mut().unwrap();
        s.handle_result(super::OperationResult::EventJson { target: matrix_domain::EventId::new("$a"), request, json: Some("late".into()) });
        let mut out = ctx.run_ui(Default::default(), |ui| { s.poll(ui.ctx(), false, false); });
        out.textures_delta.clear();
        assert!(!out.platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(_))));
    }

    #[test]
    fn merged_open_saves_the_destination_before_switching_back() {
        let (source, target) = (dir("merged-source"), dir("merged-target"));
        std::fs::create_dir_all(target.join("root")).unwrap();
        std::fs::write(target.join("root/last_room"), A).unwrap();
        let mut app = crate::App::new(None, source.join("root"), None, None, false);
        let mut current = session(&source);
        current.query = "a".into();
        current.sidebar.set_query("a");
        current.restore_or_remember_room();
        app.session = Some(current);
        app.parked.push(crate::Parked { root: target.join("root"), session: session(&target), recorded: false });
        app.open_merged_room(0, scope(B));
        let active = app.session.as_ref().unwrap();
        assert_eq!(open(active).as_deref(), Some(B));
        assert_eq!(active.sidebar.position_of(&scope(B)), None);
        app.switch_to(0);
        assert_eq!(saved(&target), B, "no poll or exit callback ran before switching away");
        assert_eq!(saved(&source), A);
        drop(app);
        for d in [source, target] { let _ = std::fs::remove_dir_all(&d); }
    }

    /// Two accounts, `unified_list` on; the one parked still has a space picked from when it was shown.
    fn two_accounts_one_in_a_space(name: &str, unified_all: bool) -> (crate::App, [std::path::PathBuf; 2]) {
        let (source, target) = (dir(&format!("{name}-source")), dir(&format!("{name}-target")));
        let mut app = crate::App::new(None, source.join("root"), None, None, false);
        app.prefs.unified_list = true;
        app.prefs.unified_all = unified_all;
        let mut parked = session(&target);
        parked.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope("!s:t.invalid"), name: "S".into(), unread: 0, info: RoomInfo { is_space: true, children: vec![RoomId::new(A)], ..Default::default() } })));
        assert!(parked.sidebar.set_space(Some(scope("!s:t.invalid"))));
        app.session = Some(session(&source));
        app.parked.push(crate::Parked { root: target.join("root"), session: parked, recorded: false });
        (app, [source, target])
    }

    fn in_space(app: &crate::App) -> bool { app.session.as_ref().unwrap().sidebar.active_space().is_some() }

    #[test]
    fn opening_a_stopped_account_asks_about_unsaved_profile_edits_first() {
        let (mut app, dirs) = two_accounts_one_in_a_space("unsaved-open", false);
        let base = dirs[0].join("app");
        app.dirs = Some(matrix_desktop::AppDirs { config: base.join("c"), data: base.join("d"), cache: base.join("k") });
        let shown = app.root.clone();
        app.rail.accounts = true;
        app.account_form.pretend_unsaved();
        app.open_account(dirs[1].join("stopped"));
        assert!(app.root == shown && app.parked.len() == 1, "the account on screen stays until the answer");
        for d in dirs { let _ = std::fs::remove_dir_all(&d); }
    }

    #[test]
    fn every_way_to_switch_account_keeps_the_unified_list_whole() {
        // switch_to is what the tray, the drawer, the wake-up and the links call; open_account is the menu's; the merged row carries view and search too.
        for via in 0..3 {
            let (mut app, dirs) = two_accounts_one_in_a_space(&format!("unified-{via}"), true);
            match via {
                0 => { app.switch_to(0); }
                1 => { let root = app.parked[0].root.clone(); app.open_account(root) }
                _ => { app.switch_keeping_view(0); }
            }
            assert!(!in_space(&app), "via {via}: the space left over from before narrows the unified list");
            for d in dirs { let _ = std::fs::remove_dir_all(&d); }
        }
    }

    #[test]
    fn switch_to_closes_the_space_when_the_list_is_merged_without_an_account_picked() {
        let (mut app, dirs) = two_accounts_one_in_a_space("unified-nopick", false);
        app.rail.one_account = false;
        app.switch_to(0);
        assert!(!in_space(&app));
        for d in dirs { let _ = std::fs::remove_dir_all(&d); }
    }

    #[test]
    fn switch_to_carries_view_and_search_when_the_list_is_merged() {
        let (mut app, dirs) = two_accounts_one_in_a_space("unified-carry", true);
        { let s = app.session.as_mut().unwrap(); s.query = "ab".into(); s.sidebar.set_query("ab"); s.sidebar.set_unread_view(true); }
        app.switch_to(0);
        let s = app.session.as_ref().unwrap();
        assert_eq!((s.query.as_str(), s.sidebar.query(), s.sidebar.unread_view()), ("ab", "ab", true));
        for d in dirs { let _ = std::fs::remove_dir_all(&d); }
    }

    #[test]
    fn foreign_space_is_set_after_the_switch() {
        let (mut app, dirs) = two_accounts_one_in_a_space("unified-foreign", true);
        app.switch_to(0);
        assert!(!in_space(&app));
        assert!(app.session.as_mut().unwrap().sidebar.set_space(Some(scope("!s:t.invalid"))), "set_space after switch_to sticks");
        assert!(in_space(&app));
        for d in dirs { let _ = std::fs::remove_dir_all(&d); }
    }

    #[test]
    fn switching_account_with_every_account_off_keeps_the_space_of_the_one_chosen() {
        let (mut app, dirs) = two_accounts_one_in_a_space("unified-off", false);
        app.rail.one_account = true;
        app.switch_to(0);
        assert!(in_space(&app));
        for d in dirs { let _ = std::fs::remove_dir_all(&d); }
    }

    #[test]
    fn message_hit_in_the_already_open_room_overrides_restore() {
        let d = dir("message-hit");
        std::fs::create_dir_all(d.join("root")).unwrap();
        std::fs::write(d.join("root/last_room"), "!c:t.invalid").unwrap();
        let mut s = session(&d);
        s.restore_or_remember_room();
        assert!(s.restoring);
        assert_eq!(open(&s).as_deref(), Some(A));
        let hit = matrix_engine::operations::MessageHit {
            room_id: A.into(), event_id: "$hit".into(), sender: "@a:t.invalid".into(),
            sender_name: "A".into(), ts: 0, excerpt: "hello".into(), matches: Vec::new(), thread_root: None,
        };
        assert!(s.open_message_hit(&hit));
        assert_eq!(saved(&d), A);
        assert_eq!(s.search_jump, Some((EventId::new("$hit"), false)));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn room_search_hit_jumps_like_the_list_search_and_leaves_the_panel_on_one_column() {
        let d = dir("room-search-hit");
        let mut s = session(&d);
        s.sidebar.select(&scope(A));
        let hit = |thread_root: Option<&str>| matrix_engine::operations::MessageHit {
            room_id: A.into(), event_id: "$old".into(), sender: "@a:t.invalid".into(),
            sender_name: "A".into(), ts: 0, excerpt: "quasar".into(), matches: vec![0..6], thread_root: thread_root.map(str::to_owned),
        };
        s.search_open = true;
        assert!(s.open_room_search_hit(&hit(None), false));
        assert_eq!(s.search_jump, Some((EventId::new("$old"), false)));
        assert_eq!(s.jump_term.as_deref(), Some("quasar"));
        assert!(s.search_open, "two columns: the panel stays next to the chat");
        assert!(s.open_room_search_hit(&hit(Some("$root")), true));
        assert_eq!(s.search_jump, Some((EventId::new("$root"), true)), "a thread message goes through its root");
        assert!(!s.search_open, "one column: the chat shows the highlighted message");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn first_start_without_a_saved_room_remembers_the_first_pick() {
        let d = dir("first");
        let mut s = session(&d);
        assert!(!s.restoring && s.last_room.is_none());
        s.sidebar.select(&scope(A));
        s.restore_or_remember_room();
        assert_eq!(saved(&d), A);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn empty_or_blank_saved_file_is_like_no_file() {
        let d = dir("blank");
        std::fs::create_dir_all(d.join("root")).unwrap();
        std::fs::write(d.join("root/last_room"), " \n").unwrap();
        let s = session(&d);
        assert!(!s.restoring && s.last_room.is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn garbage_or_vanished_saved_room_never_overwrites_nor_steals_a_later_pick() {
        for (name, junk) in [("junk", "\u{1}\u{2} not a room"), ("gone", "!gone:t.invalid")] {
            let d = dir(name);
            std::fs::create_dir_all(d.join("root")).unwrap();
            std::fs::write(d.join("root/last_room"), junk).unwrap();
            let mut s = session(&d);
            s.restore_or_remember_room();
            assert!(s.restoring, "{name}: waits for the room (up to 20 s of live sync)");
            assert_eq!(saved(&d), junk, "{name}: nothing written while restoring");
            assert!(s.sidebar.select(&scope(B)));
            s.restore_or_remember_room();
            assert!(!s.restoring);
            assert_eq!(open(&s).as_deref(), Some(B));
            assert_eq!(saved(&d), B, "{name}: the user's pick replaces the dead id in the same frame");
            assert!(!d.join("root/last_room.tmp").exists(), "{name}: no temp file left");
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn two_profiles_keep_their_own_last_room() {
        let (d1, d2) = (dir("p1"), dir("p2"));
        let (mut s1, mut s2) = (session(&d1), session(&d2));
        s1.sidebar.select(&scope(A));
        s2.sidebar.select(&scope(B));
        s1.restore_or_remember_room();
        s2.restore_or_remember_room();
        assert_eq!((saved(&d1).as_str(), saved(&d2).as_str()), (A, B));
        for d in [d1, d2] { let _ = std::fs::remove_dir_all(&d); }
    }

    #[test]
    fn click_then_close_without_another_poll_keeps_the_new_room() {
        // Closing right after a click: no restore_or_remember_room in between (the poll runs before the list is drawn).
        let d = dir("click-close");
        std::fs::create_dir_all(d.join("root")).unwrap();
        std::fs::write(d.join("root/last_room"), "!c:t.invalid").unwrap();
        let mut s = session(&d);
        s.restore_or_remember_room();
        assert!(s.restoring);
        assert!(s.sidebar.select(&scope(B)));
        s.remember_room();
        assert_eq!(saved(&d), B);
        // Same after the restore ended: A, poll, click B, close.
        let d2 = dir("click-close2");
        let mut s2 = session(&d2);
        s2.sidebar.select(&scope(A));
        s2.restore_or_remember_room();
        assert!(s2.sidebar.select(&scope(B)));
        s2.remember_room();
        assert_eq!(saved(&d2), B);
        // A room outside the view is saved at the choice boundary, without the exit fallback.
        assert!(s2.open_room(&scope(A)));
        assert_eq!(saved(&d2), A);
        s2.sidebar.set_query("a");
        assert!(s2.open_room(&scope(B)));
        assert_eq!(saved(&d2), B);
        for d in [d, d2] { let _ = std::fs::remove_dir_all(&d); }
    }

    #[test]
    fn a_failed_write_is_retried_and_does_not_mark_the_room_saved() {
        let d = dir("write-fail");
        let mut s = session(&d);
        s.sidebar.select(&scope(A));
        s.restore_or_remember_room();
        assert_eq!(saved(&d), A);
        // The rename fails (a directory sits on the target): nothing changes in memory, no temp file left.
        std::fs::remove_file(d.join("root/last_room")).unwrap();
        std::fs::create_dir(d.join("root/last_room")).unwrap();
        assert!(s.sidebar.select(&scope(B)));
        s.remember_room();
        assert_eq!(s.last_room.as_deref(), Some(A));
        assert!(!d.join("root/last_room.tmp").exists());
        std::fs::remove_dir(d.join("root/last_room")).unwrap();
        s.remember_room();
        assert_eq!(saved(&d), B);
        let _ = std::fs::remove_dir_all(&d);
    }
}
