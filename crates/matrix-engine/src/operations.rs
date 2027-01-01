//! Scoped message operations. Payloads intentionally do not implement Debug.
use matrix_domain::{EventId, RoomScope, TransactionId};

#[derive(Clone, PartialEq, Eq)]
pub enum Operation {
    Reply { body: String },
    Edit { body: String },
    React { key: String },
    /// Take back our own reaction `key` on `target`, whenever it was sent (the SDK shows no event ID for a confirmed one).
    Unreact { key: String },
    Redact,
    /// Replace own votes with these option ids (empty = withdraw). `target` is the poll start.
    Vote { answers: Vec<String> },
    /// Close an own poll. `target` is the poll start.
    EndPoll,
}
#[derive(Clone, PartialEq, Eq)]
pub struct OperationRequest {
    pub scope: RoomScope,
    pub transaction_id: TransactionId,
    pub target: EventId,
    pub operation: Operation,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationError {
    WrongScope,
    InvalidInput,
    Unavailable,
    /// The server knows the endpoint but not the event or room (`M_NOT_FOUND`); only reports tell it from `Unavailable`.
    NotFound,
    Forbidden,
    Transport,
    /// A file over the size a feature accepts.
    TooLarge,
    /// A video over the length a feature accepts.
    TooLong,
    /// A file of a kind the feature cannot use.
    Unsupported,
    /// A sticker pack with no sticker.
    Empty,
}

/// User search types live here, outside the `sdk` feature, because the desktop shows them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserHit {
    pub user_id: String,
    pub display_name: Option<String>,
    pub avatar_url: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    SameInstance,
    All,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchState {
    Idle,
    Searching,
    /// `direct` is the «Avvia con @nome:server» entry: set when the term is a valid user ID,
    /// even if the directory did not return it (then `hits` may be empty).
    Results {
        hits: Vec<UserHit>,
        direct: Option<String>,
    },
    NoResults,
    /// One line in the UI, no detail.
    Error,
}

/// Message search of one room («Cerca» in the chat header) or of all rooms (room list). Same rule as `SearchState`: the
/// desktop reads these, so they live outside the `sdk` feature. Terms and excerpts are private:
/// nothing logs them, and no `Debug` shows them in a trace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageSource {
    Server,
    LocalCache,
}

#[derive(Clone, PartialEq, Eq)]
pub struct MessageHit {
    /// The room of the message (search of all rooms; also set by the search of one room).
    pub room_id: String,
    pub event_id: String,
    pub sender: String,
    /// Display name of the sender in the room, else the user ID.
    pub sender_name: String,
    /// `origin_server_ts` in ms.
    pub ts: u64,
    /// Body on one line (newlines become spaces), at most ~200 characters.
    pub excerpt: String,
    /// Byte ranges of the term inside `excerpt`, on char boundaries.
    pub matches: Vec<std::ops::Range<usize>>,
    /// `Some(root)` for a reply inside a thread.
    pub thread_root: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MoreHits {
    None,
    #[default]
    Available,
    Loading,
    Failed,
}

#[derive(Clone, PartialEq, Eq)]
pub enum MessageSearchState {
    /// Term shorter than the minimum, or search closed.
    Idle,
    Searching { term: String },
    /// `partial`: encrypted room whose cache stops short of the room start (cap or no server).
    Results { term: String, source: MessageSource, hits: Vec<MessageHit>, more: MoreHits, partial: bool },
    NoResults { term: String, source: MessageSource },
    /// One line in the UI, no detail.
    Error { term: String },
}

/// The tabs of «Media, file e link» of a room.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SharedTab {
    Media,
    Files,
    Links,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SharedKind {
    Image,
    Video,
    File,
    Link,
}

/// One message of the shared-media tabs: an image, a video, a file, or a text with a link. Names and URLs are private.
#[derive(Clone, PartialEq, Eq)]
pub struct SharedItem {
    pub event_id: String,
    pub kind: SharedKind,
    pub sender: String,
    /// Display name of the sender in the room, else the user ID.
    pub sender_name: String,
    /// `origin_server_ts` in ms.
    pub ts: u64,
    /// File name; the whole text of a link message.
    pub name: String,
    pub size: Option<u64>,
    pub duration_ms: Option<u64>,
    /// First web address of a link message.
    pub url: Option<String>,
    /// Root of the thread the message is in; none for a message of the main timeline.
    pub thread_root: Option<String>,
}

/// What a tab shows: the items found so far, newest first, and whether older ones can be asked for.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct SharedState {
    pub items: Vec<SharedItem>,
    pub more: MoreHits,
    /// Token of the next older page: a reopened tab asks for history from here, not from the newest page.
    pub next: Option<String>,
    /// Set on a list opened on a date: it does not have to reach the live end.
    pub jump: Option<SharedJump>,
}

/// The newer side of a list opened on a date.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct SharedJump {
    /// The instant the list was opened at: the end of the chosen day.
    pub before_ms: u64,
    /// Token of the next newer page; none at the live end.
    pub newer: Option<String>,
    /// Where the newer side stands (`SharedState::more` is the older one).
    pub newer_more: MoreHits,
    /// The event at the date itself, until the first newer page takes it in.
    pub anchor: Option<SharedItem>,
}

/// What the sync told about a room that matters to its shared-media lists: new items, redacted event ids, and whether the room's
/// timeline had a gap (then nothing held for the room can be trusted).
#[derive(Clone, PartialEq, Eq, Default)]
pub struct SharedLive {
    pub added: Vec<(SharedTab, SharedItem)>,
    pub redacted: Vec<String>,
    pub stale: bool,
}

/// Avatar of a new space: the image bytes and their MIME type, already read by the caller.
#[derive(Clone, PartialEq, Eq)]
pub struct SpaceAvatar {
    pub data: Vec<u8>,
    pub mime: String,
}

/// A space that exists but not exactly as asked; never fatal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpaceNotice {
    /// The server refused the directory listing (e.g. Synapse `room_list_publication_rules`).
    NotPublished,
    AvatarFailed(OperationError),
}

impl SpaceNotice {
    /// The one line the UI shows.
    pub fn line(self) -> &'static str {
        match self {
            Self::NotPublished => "Spazio creato, non pubblicato nella directory",
            Self::AvatarFailed(_) => "Spazio creato, immagine non caricata",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpaceCreated {
    pub scope: RoomScope,
    pub notices: Vec<SpaceNotice>,
}

/// A space as offered to the user for one room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpaceRef {
    pub scope: RoomScope,
    pub name: String,
    /// The user may send `m.space.child` there (read from the power levels, never assumed).
    pub editable: bool,
}

/// Spaces for one room, from `SpaceService`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpaceChoices {
    /// Spaces the user can edit that do not contain the room yet («Aggiungi a uno spazio…»).
    pub addable: Vec<SpaceRef>,
    /// Joined spaces that contain the room; «Togli da <spazio>» only for the `editable` ones.
    pub containing: Vec<SpaceRef>,
}

/// One direct child of a space, from the space hierarchy (rooms the user has not joined included).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpaceChild {
    pub scope: RoomScope,
    pub name: String,
    pub avatar_url: Option<String>,
    pub joined: bool,
}

/// Children of one space plus whether the user may change them (`m.space.child` power level).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpaceChildren {
    pub children: Vec<SpaceChild>,
    pub editable: bool,
    /// The user is the last owner of the space (SDK leave handle); false when unknown.
    pub last_owner: bool,
    /// Joined and invited members besides the user, from the room summary (what «Elimina spazio» would kick).
    pub other_members: u64,
}

/// What «Elimina spazio» did; every step is tried on its own and reported, none is silent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpaceDeleted {
    pub unlinked: usize,
    pub unlink_failed: usize,
    pub kicked: usize,
    /// Display names of the members that could not be kicked (or `None` when the member list was not readable).
    pub kick_failed: Option<Vec<String>>,
    /// `None` = the space was not left because members remain (the user can run it again).
    pub left: Option<Result<bool, OperationError>>,
}

/// The one line the UI shows when adding to or removing from a space failed.
pub fn space_error_line(error: OperationError) -> &'static str {
    match error {
        OperationError::Forbidden => "Not allowed by the server",
        OperationError::Unavailable | OperationError::NotFound | OperationError::WrongScope | OperationError::InvalidInput => "Space not found",
        OperationError::Transport | OperationError::TooLarge | OperationError::TooLong | OperationError::Unsupported | OperationError::Empty => "Operation failed, try again",
    }
}

/// Pubblicazione nell'elenco pubblico del server, com'è sul server; `can_change` solo con regola `public` e permessi.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VisibilityInfo {
    pub listed: bool,
    pub can_change: bool,
}

/// Regola di accesso attuale, quelle che la room version permette e se l'utente può cambiarla.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessInfo {
    pub current: String,
    pub offered: Vec<String>,
    pub can_change: bool,
}

pub enum OperationCommand {
    /// Our own typing notice for `scope` (the SDK limits the resend rate); answered with `OperationResult::Typed`.
    Typing {
        scope: RoomScope,
        typing: bool,
    },
    /// Spaces that can take / already hold `scope`; answered with `OperationResult::SpaceChoices`.
    SpaceChoices {
        scope: RoomScope,
    },
    /// Children of `scope` (a space) and the user's right to edit them; answered with `OperationResult::SpaceChildren`.
    SpaceChildren {
        scope: RoomScope,
    },
    /// Put `scope` under `space` (`m.space.child`; `m.space.parent` too when the room's levels allow it).
    /// Needs the right on the space only, not on the room. Answered with `OperationResult::SpaceChanged`.
    AddToSpace {
        scope: RoomScope,
        space: RoomScope,
    },
    /// Take `scope` out of `space`; answered with `OperationResult::SpaceChanged`.
    RemoveFromSpace {
        scope: RoomScope,
        space: RoomScope,
    },
    /// Move `scope` from the space `from` to the space `to`, right before the child `before` (`None` = last);
    /// `to` = `from` only reorders, no `to` only takes it out. Answered with `OperationResult::SpacePlaced`.
    PlaceInSpace {
        scope: RoomScope,
        from: Option<RoomScope>,
        to: Option<RoomScope>,
        before: Option<RoomScope>,
    },
    /// Search the messages of one room; an empty term closes the search. Answered with
    /// `OperationResult::MessageSearch` as it progresses.
    SearchMessages {
        scope: RoomScope,
        term: String,
    },
    /// Search the messages of every room of the account; an empty term closes the search. Answered with
    /// `OperationResult::AllMessageSearch` as it progresses.
    SearchAllMessages {
        term: String,
    },
    /// Opens the shared media of one room on a tab (a tab change restarts it); `None` closes it. Answered with
    /// `OperationResult::SharedMedia` as it progresses.
    /// `resume`: the list the session already holds and live: the tab then goes on from its `next` token without a new pass.
    SharedMedia {
        scope: RoomScope,
        tab: Option<SharedTab>,
        resume: Option<SharedState>,
    },
    /// «Go to date»: the time of the room's first event, answered with `OperationResult::DateRange` (also says whether the server can).
    DateRange {
        scope: RoomScope,
    },
    /// Cached pictures for the days `bounds[i]..bounds[i + 1]`; answered with `OperationResult::DayThumbs`. No network.
    DayThumbs {
        scope: RoomScope,
        bounds: Vec<u64>,
    },
    /// The chat at the first message from `since_ms` on; answered with `OperationResult::DateView`.
    OpenDate {
        scope: RoomScope,
        since_ms: u64,
        /// Comes back with the answer: the app drops the ones it no longer waits for.
        request: u64,
    },
    /// The chat around one event, without reading what lies between it and the live end; answered with `OperationResult::DateView`.
    OpenEvent {
        scope: RoomScope,
        event: EventId,
        request: u64,
    },
    /// Older or newer messages of the view `OpenDate` or `OpenEvent` opened; the answer holds the whole view again.
    DatePage {
        scope: RoomScope,
        newer: bool,
        request: u64,
    },
    /// One more pass over the room's older history for the open tab.
    MoreSharedMedia,
    /// Opens a tab of the shared media on a date: what is older than `before_ms`, the newer part asked page by page.
    JumpSharedMedia {
        scope: RoomScope,
        tab: SharedTab,
        before_ms: u64,
    },
    /// One pass towards the live end, for a list opened on a date.
    NewerSharedMedia,
    /// Next page of the open message search.
    MoreMessages,
    /// Next page of the search of all rooms.
    MoreAllMessages,
    Inspect {
        tag: crate::RequestTag,
        target: EventId,
    },
    Apply(OperationRequest),
    /// Joined members for the @ completion and the member list.
    Members {
        scope: RoomScope,
    },
    /// Global profile of another user (name, avatar), for the profile panel.
    Profile {
        user_id: String,
    },
    /// Room-level read marker from the room menu; `public` is the «Conferme di lettura» setting.
    MarkRoom {
        scope: RoomScope,
        read: bool,
        public: bool,
        /// Opening the room: receipt `main` only, so unread threads stay unread. The menu reads everything.
        main_only: bool,
    },
    /// How far the user has read the room's main timeline (opening a room with unread messages).
    ReadMarkers {
        scope: RoomScope,
    },
    /// Receipt `main` (public or private per the setting) and `m.fully_read` on one event in the middle of the room.
    MarkReadTo {
        scope: RoomScope,
        target: EventId,
        public: bool,
    },
    /// New direct chat with `user_id` (reuses an existing one).
    StartDm {
        user_id: String,
    },
    /// New room; `public` joins by anyone and lists it in the directory.
    CreateRoom {
        name: String,
        topic: Option<String>,
        public: bool,
    },
    /// New space (`m.space`); `public` lists it in the directory, otherwise it is private and not encrypted.
    CreateSpace {
        name: String,
        topic: Option<String>,
        public: bool,
        avatar: Option<SpaceAvatar>,
    },
    /// «Modifica stanza»: only the parts that changed; avatar is an image file read here.
    EditRoom {
        scope: RoomScope,
        name: Option<String>,
        topic: Option<String>,
        avatar: Option<std::path::PathBuf>,
    },
    /// Indirizzi (alias) di una stanza: lettura e modifica, risposta `OperationResult::Aliases`.
    Aliases {
        scope: RoomScope,
        action: crate::alias::AliasAction,
    },
    /// Regola di accesso di una stanza: `set` la cambia (`public`, `knock`, `invite`); risposta `OperationResult::Access`.
    Access {
        scope: RoomScope,
        set: Option<String>,
    },
    /// Pubblicazione di una stanza o di uno spazio nell'elenco pubblico: `set` pubblica o ritira; risposta `OperationResult::Visibility`.
    Visibility {
        scope: RoomScope,
        set: Option<bool>,
    },
    /// Join by alias (`#a:server`) or room ID (`!id:server`), typed or taken from the directory.
    JoinRoom {
        target: String,
        /// Servers that can answer the join (`server_name`); empty = the target's own server.
        via: Vec<String>,
        from_directory: bool,
    },
    /// «Chiedi di entrare»: a request to a `knock` room; `reason` is optional text for the moderators.
    Knock {
        target: String,
        via: Vec<String>,
        reason: Option<String>,
    },
    /// Whether the room behind a link or alias asks to be knocked on: `OperationResult::RoomPreview`.
    PreviewRoom {
        target: String,
        via: Vec<String>,
    },
    /// «Unisciti» search of a public room directory (`server` None = the account's own),
    /// answered with `OperationResult::RoomSearch` as it progresses. The term is never logged.
    SearchRooms {
        term: String,
        server: Option<String>,
        /// Only rooms or only spaces; with an empty `term` the directory's first page («Suggerimenti»).
        kind: Option<DirectoryKind>,
    },
    /// «Altri risultati» of the running room search.
    MoreRooms,
    /// «Aggiungi nuovo server…»: one directory request to see whether `server` answers.
    ProbeServer {
        server: String,
    },
    /// «Esci»: leave the joined room and forget it, so it drops out of the list.
    LeaveRoom {
        scope: RoomScope,
    },
    /// «Esci dallo spazio»: leaves only the space (never the rooms inside); `forget` = «Dimentica» switch.
    LeaveSpace {
        scope: RoomScope,
        forget: bool,
    },
    /// «Inoltra»: the message `target` of `scope` into each room of `rooms` (room IDs); answered with `OperationResult::Forwarded`.
    Forward {
        scope: RoomScope,
        target: EventId,
        rooms: Vec<String>,
    },
    /// Debug mode, «Copy JSON source»: the SDK's raw event `target` of `scope`; answered with `OperationResult::EventJson`.
    #[cfg(feature = "sdk")]
    EventJson { scope: RoomScope, target: EventId, request: u64 },
    /// Debug mode, «Copy room state»: the SDK's view of `scope`; answered with `OperationResult::EventJson` (empty `target`).
    #[cfg(feature = "sdk")]
    RoomStateJson { scope: RoomScope, request: u64 },
    /// Debug mode, «Cache» in room info: what the local stores hold for `scope`; answered with `OperationResult::RoomCache`.
    #[cfg(feature = "sdk")]
    RoomCache { scope: RoomScope },
    /// «Condividi pack» → «Invia in una chat»: `link` as a plain message into each room of `rooms`; answered with `OperationResult::LinkSent`.
    SendLink {
        link: String,
        rooms: Vec<String>,
    },
    /// «Elimina spazio» (soft delete, Matrix has no real one): unlink the children, kick the members, leave and forget.
    DeleteSpace {
        scope: RoomScope,
    },
    /// Answer to an invitation, only on the user's click: accept joins, reject leaves (both SDK).
    AnswerInvite {
        scope: RoomScope,
        accept: bool,
    },
    /// «Nuova chat» search; answered with `OperationResult::UserSearch` as it progresses.
    SearchUsers {
        term: String,
        all: bool,
    },
    /// Group (room tag) change asked for by the user in «Modifica»; the only writer of tags.
    EditTags(TagEdit),
    /// The room's notification mode as an account push rule; the outcome comes back as
    /// `NotificationModeSet` and the next sync projects it.
    SetNotificationMode {
        scope: RoomScope,
        mode: matrix_domain::notifications::RoomNotifyMode,
    },
    /// Read-only thread panel: the root and the newest `want` replies (SDK thread timeline).
    /// The page proves nothing about the receipt; the panel asks for that separately with `ThreadRead`.
    Thread {
        tag: crate::RequestTag,
        root: EventId,
        want: usize,
    },
    /// The thread's read receipt on one explicit event the panel already shows. The worker polls it
    /// beside the commands (one in flight per account), so a frozen server never blocks a page.
    ThreadRead {
        tag: crate::RequestTag,
        root: EventId,
        target: EventId,
        /// «Conferme di lettura»: `m.read` when public, `m.read.private` otherwise. Never no receipt.
        public: bool,
    },
    /// Reply counts of the thread roots a view shows; one `OperationResult::ThreadCount` per root.
    ThreadCounts { scope: RoomScope, roots: Vec<EventId> },
    /// Follow state of a thread (`set` None = just ask); answered with `OperationResult::ThreadFollow`.
    ThreadFollow { scope: RoomScope, root: EventId, set: Option<bool> },
    /// Account-wide ignore (`ignore`) or unignore of `user_id`.
    Ignore { user_id: String, ignore: bool },
    /// The account's ignore list: `OperationResult::IgnoredUsers`, then one `OperationResult::Profile` per user.
    IgnoredUsers,
    /// Report `event` of `scope` (`report_message`); `ignore_sender` = the user to ignore too. Answered with `OperationResult::Reported`.
    Report { scope: RoomScope, event: String, reason: String, ignore_sender: Option<String> },
    /// Report the whole room (`report_room`), the reason is required. Answered with `OperationResult::Reported` (`Ok(true)`).
    ReportRoom { scope: RoomScope, reason: String },
    /// The room version the server recommends (`/capabilities`); answered with `OperationResult::RoomVersionAdvice`.
    RecommendedRoomVersion,
    /// Upgrade the room to the recommended version; answered with `OperationResult::RoomUpgraded` (the new room).
    UpgradeRoom { scope: RoomScope },
    /// Who voted what in the poll started by `event_id`; answered with `OperationResult::PollVotes`.
    #[cfg(feature = "sdk")]
    PollVotes { scope: RoomScope, event_id: String },
    /// Whether the SDK can fetch `event_id` of this joined room (one request); answered with `OperationResult::EventChecked`.
    #[cfg(feature = "sdk")]
    EventExists { scope: RoomScope, event_id: String },
    /// What the current user may do to `user_id` in this room (moderation entries of the profile).
    MemberRights { scope: RoomScope, user_id: String },
    /// A moderation action on `user_id` in a room or space; answered with `OperationResult::Moderated`.
    Moderate { scope: RoomScope, user_id: String, action: Moderation },
    /// Members banned from the room or space; answered with `OperationResult::BannedMembers`.
    BannedMembers { scope: RoomScope },
    /// What the current user may do with members of the room or space; answered with `OperationResult::MemberPermissions`.
    MemberPermissions { scope: RoomScope },
    /// Watches the join requests of `scope` (one watch at a time, the previous closes); `None` closes it. Answered with
    /// `OperationResult::KnockRequests` on every change.
    WatchKnocks { scope: Option<RoomScope> },
    /// The moderator saw the requests of these users; the watch answers again with `seen` set.
    MarkKnocksSeen { scope: RoomScope, user_ids: Vec<String> },
    /// Sticker packs usable in `scope` (account packs + the room's own); answered with `OperationResult::StickerPacks`.
    StickerPacks { scope: RoomScope },
    /// Packs in the room's state that the account has not enabled; answered with `OperationResult::RoomPacks`.
    RoomPacks { scope: RoomScope },
    /// Send an `m.location` (the SDK's `send_location`); `moved`: a hand-picked point (`m.pin`, no GPS accuracy) instead of the GPS one; answered with `OperationResult::LocationSent`.
    SendLocation { scope: RoomScope, fix: matrix_domain::Fix, moved: bool },
    /// Keep the sent point and zoom for the next start, sealed on this device; no answer.
    RememberPlace { fix: matrix_domain::Fix, zoom: f64 },
    /// Follow the pinned events of this room (None: of no room); answered, now and on every change, with `OperationResult::Pinned`.
    WatchPinned { scope: Option<RoomScope> },
    /// Follow the threads of the open room (`None` = stop); answered with `OperationResult::ThreadList` on every change.
    WatchThreads { scope: Option<RoomScope> },
    /// Pin or unpin an event; answered with `OperationResult::PinSet`.
    SetPinned { scope: RoomScope, event: EventId, on: bool },
    /// One change of the sticker packs; answered with `OperationResult::StickerEdited`.
    StickerEdit { edit: crate::stickers::PackEdit },
    /// The pack a link (`room`, as for `PackEdit::Import`) leads to; answered with `OperationResult::PackPreview`.
    PackPreview { room: String },
    /// Follow the live shares of `scope` (the open room; `None` stops); answered with `OperationResult::LiveShares` now and at every change.
    LiveObserve { scope: Option<RoomScope> },
    /// Start sharing the position live in `scope`, read from `position`; answered with `OperationResult::LiveStarted`.
    LiveStart { scope: RoomScope, duration: crate::live_location::ShareDuration, position: crate::live_location::LivePosition },
    /// Stop the user's share in `scope`; answered with `OperationResult::LiveStopped`.
    LiveStop { scope: RoomScope },
    /// The app is in front (`true`) or not: a share that cannot run in the background pauses.
    LiveApp { active: bool },
    /// A text into the thread: a plain thread message, or a reply to `reply_to` (a thread event).
    /// With `attachment` (file, image or voice note) `body` is its caption.
    ThreadSend {
        scope: RoomScope,
        root: EventId,
        reply_to: Option<EventId>,
        body: String,
        attachment: Option<crate::sending::Attachment>,
    },
    /// Presence of a direct-chat peer (`@user:server`); answered with `OperationResult::PresenceRead`.
    ReadPresence {
        user: String,
    },
    /// Publish our own presence (the machine of `presence::Machine` decides it); answered with `OperationResult::PresencePublished`.
    PublishPresence {
        state: matrix_sdk::ruma::presence::PresenceState,
    },
    /// Set our phrase (`status_msg`), empty to remove it; cleaned as `presence::clean_status`. Answered with
    /// `OperationResult::StatusSet`.
    SetStatus {
        status: String,
    },
    /// Whether the server has presence at all (ask after the first `PublishPresence`); answered with `OperationResult::PresenceSupport`.
    PresenceSupport,
}
/// One explicit change of the personal groups. `tag` is the full tag name (`m.favourite`,
/// `m.lowpriority` or `u.<name>`); a group exists as long as one room carries its tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TagEdit {
    Assign { room_id: String, tag: String, on: bool },
    /// Moves every room of user group `from` to `to` (both `u.*`).
    Rename { from: String, to: String },
    /// Removes user group `tag` from every room.
    Delete { tag: String },
}
pub enum OperationResult {
    DateRange {
        scope: RoomScope,
        result: Result<u64, crate::date_jump::DateError>,
    },
    DayThumbs {
        scope: RoomScope,
        bounds: Vec<u64>,
        thumbs: Vec<crate::date_jump::DayThumb>,
    },
    DateView {
        scope: RoomScope,
        request: u64,
        result: Result<crate::date_jump::DateView, crate::date_jump::DateError>,
    },
    StickerPacks {
        scope: RoomScope,
        result: Result<Vec<crate::stickers::StickerPack>, OperationError>,
    },
    RoomPacks {
        scope: RoomScope,
        result: Result<Vec<crate::stickers::StickerPack>, OperationError>,
    },
    StickerEdited {
        result: Result<(), OperationError>,
    },
    PackPreview {
        room: String,
        result: Result<crate::stickers::StickerPack, OperationError>,
    },
    /// The point and zoom kept by `OperationCommand::RememberPlace`, sent once when the account starts (if there is one).
    LastPlace(matrix_domain::Fix, f64),
    LocationSent {
        scope: RoomScope,
        result: Result<(), OperationError>,
    },
    /// The live shares of the observed room; `can_share` = the power levels let the user start one, `own` = the user's ID.
    LiveShares {
        scope: RoomScope,
        can_share: bool,
        own: String,
        shares: Vec<crate::live_location::Received>,
    },
    LiveStarted {
        scope: RoomScope,
        result: Result<(), OperationError>,
    },
    LiveStopped {
        scope: RoomScope,
        result: Result<(), OperationError>,
    },
    /// The SDK's pinned events of the watched room, with whether the user may change them.
    Pinned {
        scope: RoomScope,
        entries: Vec<matrix_domain::pinned::PinnedEntry>,
        may_pin: bool,
    },
    ThreadList {
        scope: RoomScope,
        list: crate::thread_watch::ThreadList,
    },
    PinSet {
        scope: RoomScope,
        on: bool,
        result: Result<(), OperationError>,
    },
    SharedMedia {
        scope: RoomScope,
        tab: SharedTab,
        state: SharedState,
    },
    /// A sync gap or redaction invalidates private in-memory derivatives.
    #[cfg(feature = "stt-whisper")]
    TranscriptInvalidated { scope: Option<RoomScope>, events: Vec<String> },
    /// The sync's news for a room whose shared-media lists were opened.
    SharedMediaLive {
        scope: RoomScope,
        live: SharedLive,
    },
    MessageSearch {
        scope: RoomScope,
        state: MessageSearchState,
    },
    AllMessageSearch {
        state: MessageSearchState,
    },
    /// The server accepted the text; `Ok` carries the new event's ID.
    ThreadSent {
        scope: RoomScope,
        root: EventId,
        result: Result<EventId, OperationError>,
    },
    Thread {
        tag: crate::RequestTag,
        root: EventId,
        // Boxed: the page is far bigger than the other results.
        result: Result<Box<crate::history::ThreadPage>, OperationError>,
    },
    /// `Ok(true)` is the server ACK; `Ok(false)` is the SDK's no-op (no send, not a confirmed read).
    ThreadRead {
        tag: crate::RequestTag,
        root: EventId,
        target: EventId,
        result: Result<bool, OperationError>,
    },
    /// `None` = not known (yet).
    ThreadCount { scope: RoomScope, root: EventId, count: Option<u32> },
    /// `None` = the server has no thread subscriptions.
    ThreadFollow { scope: RoomScope, root: EventId, following: Option<bool> },
    Profile {
        user_id: String,
        result: Result<UserProfile, OperationError>,
    },
    /// Sent apart from `Profile`: see `user_verified`.
    Identity {
        user_id: String,
        verified: Option<bool>,
    },
    Ignored {
        user_id: String,
        ignore: bool,
        result: Result<(), OperationError>,
    },
    RoomVersionAdvice {
        result: Result<String, OperationError>,
    },
    RoomUpgraded {
        result: Result<RoomScope, OperationError>,
    },
    /// `Ok(false)`: the report went out but the sender could not be ignored.
    Reported {
        result: Result<bool, OperationError>,
    },
    /// `None`: the room or the poll is not there (any more).
    #[cfg(feature = "sdk")]
    PollVotes {
        scope: RoomScope,
        event_id: String,
        votes: Option<crate::poll_votes::PollVotesViewModel>,
    },
    #[cfg(feature = "sdk")]
    EventChecked {
        /// `Some`: the event is never a row; see `shown_instead`.
        instead: Option<Option<String>>,
        scope: RoomScope,
        event_id: String,
        exists: bool,
        /// The root of the thread the event replies in.
        thread_root: Option<String>,
    },
    MemberRights {
        scope: RoomScope,
        user_id: String,
        result: Result<MemberRights, OperationError>,
    },
    IgnoredUsers {
        result: Result<Vec<String>, OperationError>,
    },
    BannedMembers {
        scope: RoomScope,
        result: Result<Vec<BannedMember>, OperationError>,
    },
    MemberPermissions {
        scope: RoomScope,
        result: Result<MemberPermissions, OperationError>,
    },
    KnockRequests {
        scope: RoomScope,
        requests: Vec<KnockRequestItem>,
    },
    Moderated {
        scope: RoomScope,
        user_id: String,
        action: Moderation,
        result: Result<(), OperationError>,
    },
    RoomSearch {
        state: crate::search::SearchState<DirectoryRoom>,
    },
    ServerProbed {
        server: String,
        result: Result<(), crate::search::SearchError>,
    },
    RoomLeft {
        scope: RoomScope,
        result: Result<(), OperationError>,
    },
    /// `is_last_owner`: the SDK handle's answer for the space (None when the handle was not obtained);
    /// `Ok(forgot)`: the leave is done or confirmed, `forgot` = `Room::forget` ran too.
    SpaceLeft {
        scope: RoomScope,
        is_last_owner: Option<bool>,
        result: Result<bool, OperationError>,
    },
    SpaceDeleted {
        scope: RoomScope,
        result: Result<SpaceDeleted, OperationError>,
    },
    /// One result per destination room, in the order asked; a message that is queued appears in that room's timeline as any sent one.
    #[cfg(feature = "sdk")]
    Forwarded {
        scope: RoomScope,
        target: EventId,
        results: Vec<(String, Result<(), crate::forward::ForwardError>)>,
    },
    #[cfg(feature = "sdk")]
    EventJson {
        target: EventId,
        request: u64,
        json: Option<String>,
    },
    #[cfg(feature = "sdk")]
    RoomCache {
        scope: RoomScope,
        cache: Option<crate::room_cache::RoomCache>,
    },
    #[cfg(feature = "sdk")]
    LinkSent {
        link: String,
        results: Vec<(String, Result<(), crate::forward::ForwardError>)>,
    },
    UserSearch {
        state: SearchState,
        all_available: bool,
    },
    TagsEdited {
        result: Result<(), OperationError>,
    },
    RoomStarted {
        result: Result<RoomScope, OperationError>,
    },
    SpaceCreated {
        result: Result<SpaceCreated, OperationError>,
    },
    SpaceChoices {
        scope: RoomScope,
        result: Result<SpaceChoices, OperationError>,
    },
    SpaceChildren {
        scope: RoomScope,
        result: Result<SpaceChildren, OperationError>,
    },
    /// `added` tells which command it answers. The space list changes at the next sync.
    SpaceChanged {
        scope: RoomScope,
        space: RoomScope,
        added: bool,
        result: Result<(), OperationError>,
    },
    /// The space tree changes at the next sync.
    SpacePlaced {
        scope: RoomScope,
        result: Result<(), OperationError>,
    },
    /// Progress of a `JoinRoom`; `target` is the command's string, echoed unchanged.
    Join {
        target: String,
        phase: crate::join::JoinPhase,
    },
    /// The request went out (the room is now `knocked`), or why not.
    Knocked {
        target: String,
        result: Result<RoomScope, OperationError>,
    },
    /// `Ok(true)`: the room takes requests, the button says «Chiedi di entrare».
    RoomPreview {
        target: String,
        result: Result<bool, OperationError>,
    },
    /// A request ended by somebody else (kick or ban).
    KnockDeclined {
        scope: RoomScope,
    },
    InviteAnswered {
        scope: RoomScope,
        accept: bool,
        result: Result<(), OperationError>,
    },
    RoomEdited {
        result: Result<(), OperationError>,
    },
    /// `aliases`: l'elenco riletto dal server (anche dopo un errore); `None` se la rilettura è fallita.
    Aliases {
        scope: RoomScope,
        action: crate::alias::AliasAction,
        result: Result<(), crate::alias::AliasOpError>,
        aliases: Option<crate::alias::RoomAliases>,
    },
    Access {
        scope: RoomScope,
        result: Result<AccessInfo, OperationError>,
    },
    Visibility {
        scope: RoomScope,
        result: Result<VisibilityInfo, OperationError>,
    },
    Members {
        scope: RoomScope,
        members: Result<Vec<Member>, OperationError>,
        /// The server's upload limit in bytes (media config); `None` when it could not be read.
        upload_limit: Option<u64>,
        /// `Some(joined count)`: only the members the store already had; the full list follows.
        partial: Option<u64>,
    },
    RoomMarked {
        scope: RoomScope,
        read: bool,
        /// Asked from the room's menu; false = the receipt the app sends on its own while the room is on screen.
        by_user: bool,
        result: Result<(), OperationError>,
    },
    /// Candidate read markers (`m.fully_read`, own receipts); the UI keeps the newest in its loaded rows.
    ReadMarkers {
        scope: RoomScope,
        markers: Result<Vec<EventId>, OperationError>,
    },
    /// `Ok(true)` = a receipt went out, `Ok(false)` = already there.
    ReadAdvanced {
        scope: RoomScope,
        result: Result<bool, OperationError>,
    },
    Typed {
        scope: RoomScope,
        result: Result<(), OperationError>,
    },
    NotificationModeSet {
        scope: RoomScope,
        result: Result<(), OperationError>,
    },
    Inspected {
        tag: crate::RequestTag,
        target: EventId,
        details: Result<MessageDetails, OperationError>,
    },
    Applied {
        request: OperationRequest,
        result: Result<EventId, OperationError>,
    },
    /// `None`: nothing to show (presence off on the server, unknown user, any failure).
    PresenceRead {
        user: String,
        presence: Option<crate::presence::Presence>,
        /// The user's phrase: untrusted text, already one bounded line. Draw it as a plain label, never as markup or a link.
        status: Option<String>,
        /// False when the read failed: then `None` above says nothing.
        ok: bool,
    },
    PresencePublished,
    /// `status`: what was sent (`None` = removed). `ok` also when the server rate limit delays it; false = not applied.
    StatusSet {
        status: Option<String>,
        ok: bool,
    },
    PresenceSupport {
        supported: bool,
    },
}

/// What a directory search lists: rooms (`room_types: [null]`) or spaces (`["m.space"]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectoryKind {
    Rooms,
    Spaces,
}

/// Some servers ignore the `room_types` filter: the answer is checked on each chunk's own type too.
#[cfg(feature = "sdk")]
pub fn kind_matches(kind: Option<DirectoryKind>, room_type: Option<&matrix_sdk::ruma::room::RoomType>) -> bool {
    use matrix_sdk::ruma::room::RoomType;
    match kind {
        None => true,
        Some(DirectoryKind::Spaces) => room_type == Some(&RoomType::Space),
        Some(DirectoryKind::Rooms) => room_type.is_none(),
    }
}

/// One public-directory hit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectoryRoom {
    pub room_id: String,
    pub alias: Option<String>,
    pub name: String,
    pub topic: Option<String>,
    pub members: u64,
    pub avatar_url: Option<String>,
    pub world_readable: bool,
    pub guest_can_join: bool,
    /// `public`, `knock`, `invite`...: only `public` can be joined straight away.
    pub join_rule: String,
    /// Server whose directory listed the room, not evidence that it is joined.
    pub origin: String,
}
impl DirectoryRoom {
    /// The room asks for a request instead of a join (`knock`, `knock_restricted`).
    pub fn knock(&self) -> bool {
        matches!(self.join_rule.as_str(), "knock" | "knock_restricted")
    }
    /// What `JoinRoom` takes: the alias when the room has one, else the room ID.
    pub fn target(&self) -> &str {
        self.alias.as_deref().unwrap_or(&self.room_id)
    }

    /// Candidates from the room itself first. A directory can list rooms it has never joined.
    #[cfg(feature = "sdk")]
    pub fn join_via(&self, known: &[String]) -> Vec<String> {
        use matrix_sdk::ruma::RoomOrAliasId;

        let room_servers = std::iter::once(self.room_id.as_str())
            .chain(self.alias.as_deref())
            .filter_map(|id| <&RoomOrAliasId>::try_from(id).ok()?.server_name())
            .map(ToString::to_string);
        let known_servers = known.iter()
            .filter_map(|s| parse_server(s).ok())
            .filter(|s| !s.as_str().eq_ignore_ascii_case(self.origin.trim()))
            .map(|s| s.to_string());
        let mut via = Vec::<String>::new();
        for server in room_servers.chain(known_servers) {
            if !via.iter().any(|s| s.eq_ignore_ascii_case(&server)) {
                via.push(server);
            }
        }
        via
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub user_id: String,
    /// Display name, or the user id when the member has none.
    pub name: String,
    /// `mxc://` avatar of the member in this room (an empty string counts as none).
    pub avatar: Option<String>,
    /// Role from the power level (v12 creators count as `Admin`), read with the list.
    pub role: matrix_domain::role::MemberRole,
}

/// A request to join a room with a knock rule, as shown to the moderators.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnockRequestItem {
    pub event_id: String,
    pub user_id: String,
    /// Display name, or the user id when there is none.
    pub name: String,
    /// `mxc://` avatar (an empty string counts as none).
    pub avatar: Option<String>,
    pub reason: Option<String>,
    /// Milliseconds since the epoch.
    pub ts: Option<u64>,
    pub seen: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserProfile {
    pub user_id: String,
    /// Display name, or the user id when the profile has none.
    pub name: String,
    pub avatar: Option<String>,
    /// Cross-signing trust of the user (`user_verified`); `None` when not known or the SDK has no identity for them.
    pub verified: Option<bool>,
    /// On the account's ignore list (`user_ignored`); `None` until read.
    pub ignored: Option<bool>,
}

/// A member banned from a room or space (membership `ban`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BannedMember {
    pub user_id: String,
    /// Display name, or the user id when the member has none.
    pub name: String,
    pub avatar: Option<String>,
    /// Reason of the ban event, when it has one.
    pub reason: Option<String>,
}

/// Room-wide member rights of the current user from the standard power levels (`invite`, `kick`, `ban`);
/// the UI hides the action when its flag is false. Unban needs `ban` (and `kick`) on top of the target's level:
/// `Moderate` with `Unban` re-checks it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemberPermissions {
    pub can_invite: bool,
    pub can_kick: bool,
    pub can_ban: bool,
}

/// Moderation of a room or space member. `Kick`/`Ban` carry no reason; `KickWith`/`BanWith`/`Unban` take one
/// (blank counts as none, so `Unban(None)` is a plain unban). `Invite` adds `user_id` to the room.
/// `RedactMessages` carries the exact events the user confirmed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Moderation {
    Kick,
    Ban,
    KickWith(String),
    BanWith(String),
    Unban(Option<String>),
    Invite,
    /// Refuses a join request (blank reason = none): a kick that only happens while the user still knocks.
    Decline(String),
    SetPower(i64),
    RedactMessages(Vec<String>),
}

/// Power levels the profile offers; a custom level of the member shows only as «not one of these».
pub const POWER_LEVELS: [i64; 3] = [0, 50, 100];

/// What the current user may do to a joined member, per the room power levels.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemberRights {
    /// Current role from the member's power level (also for oneself and non-members).
    pub role: matrix_domain::role::MemberRole,
    /// Privileged room creator (room v12+, infinite power level): read-only, nobody can change it.
    /// shortcut: creators of rooms before v12 are plain admins here; upgrade via `Room::creators()` if the UI needs them.
    pub creator: bool,
    /// The member's power level as the room has it; `None` for a room creator (infinite).
    pub level: Option<i64>,
    /// The user may change this member's role: may edit power levels and the member ranks strictly below them.
    pub can_change_role: bool,
    pub kick: bool,
    pub ban: bool,
    /// Levels of `POWER_LEVELS` the user may give (at most their own, not the member's current one).
    pub levels: Vec<i64>,
    /// Loaded, not yet deleted messages of the member the user may delete; the confirmation counts these.
    pub recent: Vec<String>,
    /// Last event the member has read, only when that event is among the loaded ones.
    pub read_receipt: Option<String>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct MessagePermissions {
    pub reply: bool,
    pub edit: bool,
    pub redact: bool,
    pub react: bool,
    /// `forward::can_forward_item`: a sent, readable message of a forwardable kind.
    pub forward: bool,
}
pub struct MessageDetails {
    pub body: String,
    pub permissions: MessagePermissions,
}

#[cfg(feature = "sdk")]
const WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// The room's Timeline (the one the history uses) and the message item for `target`; pages back a
/// little when the message is not loaded yet.
#[cfg(feature = "sdk")]
async fn locate(
    client: &matrix_sdk::Client,
    timelines: &crate::room_sync::Timelines,
    account: matrix_domain::AccountId,
    scope: &RoomScope,
    target: &matrix_sdk::ruma::EventId,
    page: bool,
) -> Result<
    (
        matrix_sdk::Room,
        std::sync::Arc<matrix_sdk_ui::timeline::Timeline>,
        Option<matrix_sdk_ui::timeline::EventTimelineItem>,
    ),
    OperationError,
> {
    if scope.account_id != account {
        return Err(OperationError::WrongScope);
    }
    let id = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str())
        .map_err(|_| OperationError::WrongScope)?;
    let room = client
        .get_room(&id)
        .filter(|r| r.state() == matrix_sdk::RoomState::Joined)
        .ok_or(OperationError::Unavailable)?;
    let timeline = timelines
        .get(&room)
        .await
        .map_err(|_| OperationError::Unavailable)?;
    let mut item = timeline.item_by_event_id(target).await;
    // shortcut: about 3 s of polling (sync or pagination apply in the timeline's own task), one
    // page of 25 back every fifth step; then the message counts as not found.
    for step in 0..20 {
        if item.is_some() || !page {
            break;
        }
        if step % 5 == 4 {
            let _ = timeline.paginate_backwards(25).await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        item = timeline.item_by_event_id(target).await;
    }
    Ok((room, timeline, item))
}

#[cfg(feature = "sdk")]
pub(crate) async fn details(
    client: &matrix_sdk::Client,
    timelines: &crate::room_sync::Timelines,
    account: matrix_domain::AccountId,
    scope: &RoomScope,
    target: &EventId,
) -> Result<MessageDetails, OperationError> {
    use matrix_sdk::ruma::events::MessageLikeEventType;
    let target = matrix_sdk::ruma::EventId::parse(target.as_str())
        .map_err(|_| OperationError::InvalidInput)?;
    tokio::time::timeout(WAIT, async {
        let (room, _, item) = locate(client, timelines, account, scope, &target, true).await?;
        let item = item.ok_or(OperationError::Unavailable)?;
        // A poll start is acted on like a message (EndPoll needs its redact right).
        // An undecryptable message has no text and nothing to reply to, edit, forward or react to: only delete (and report) work on its event id.
        let utd = item.content().as_unable_to_decrypt().is_some();
        let body = match (item.content().as_message(), item.content().as_poll(), item.content().as_sticker()) {
            _ if utd => String::new(),
            (Some(message), ..) => crate::room_sync::own_content(&item)
                .and_then(|own| crate::room_sync::shown_text(&own, crate::room_sync::edit_content(&item).as_ref(), message.is_edited()))
                .unwrap_or_else(|| message.body().to_owned()),
            (None, Some(poll), _) => poll.results().question,
            // A sticker is replied to, reacted to and deleted like a message (never edited: `is_editable` is false for it).
            (None, None, Some(sticker)) => sticker.content().body.clone(),
            _ => return Err(OperationError::Unavailable),
        };
        let user = client.user_id().ok_or(OperationError::Unavailable)?;
        // The SDK has no permission check: power levels stay ours.
        let levels = room
            .power_levels()
            .await
            .map_err(|_| OperationError::Unavailable)?;
        let send = levels.user_can_send_message(user, MessageLikeEventType::RoomMessage);
        let redact = if item.is_own() {
            levels.user_can_redact_own_event(user)
        } else {
            levels.user_can_redact_event_of_other(user)
        };
        let permissions = if utd {
            MessagePermissions { redact, ..Default::default() }
        } else {
            MessagePermissions {
                reply: send && item.can_be_replied_to(),
                edit: send && item.is_editable(),
                redact,
                react: levels.user_can_send_message(user, MessageLikeEventType::Reaction),
                forward: crate::forward::can_forward_item(&item),
            }
        };
        Ok(MessageDetails { body, permissions })
    })
    .await
    .map_err(|_| OperationError::Transport)?
}

/// Names the request that failed in the technical log (status and error kind only, no content). A refusal of the
/// server (4xx) is not a network fault: `Transport` is retried for as long as the room is on screen.
#[cfg(feature = "sdk")]
fn mark_failed(step: &str, room: &matrix_sdk::ruma::RoomId, error: &matrix_sdk::Error) -> OperationError {
    let status = error.as_client_api_error().map(|e| e.status_code.as_u16());
    match status {
        Some(status) => tracing::warn!("mark as read failed: step={step} room={room} http={status} kind={:?}", error.client_api_error_kind()),
        None => tracing::warn!("mark as read failed: step={step} room={room} cause={error}"),
    }
    match status {
        Some(429) | None => OperationError::Transport,
        Some(400..=499) => OperationError::Unavailable,
        Some(_) => OperationError::Transport,
    }
}

/// Read: receipts for the newest stored event, then the SDK unread flag off. Unread: the SDK unread flag on.
#[cfg(feature = "sdk")]
pub(crate) async fn mark_room(
    client: &matrix_sdk::Client,
    timelines: &crate::room_sync::Timelines,
    account: matrix_domain::AccountId,
    scope: &RoomScope,
    read: bool,
    public: bool,
    main_only: bool,
) -> Result<(), OperationError> {
    if scope.account_id != account {
        return Err(OperationError::WrongScope);
    }
    let id = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str())
        .map_err(|_| OperationError::WrongScope)?;
    let room = client
        .get_room(&id)
        .filter(|r| r.state() == matrix_sdk::RoomState::Joined)
        .ok_or(OperationError::Unavailable)?;
    let mut threads_failed = None;
    if read {
        use matrix_sdk::ruma::api::client::receipt::create_receipt::v3::ReceiptType;
        let timeline = timelines.get(&room).await.map_err(|e| {
            tracing::warn!("mark as read failed: step=timeline room={id} cause={e:?}");
            OperationError::Unavailable
        })?;
        let kind = if public { ReceiptType::Read } else { ReceiptType::ReadPrivate };
        if main_only {
            crate::threads::mark_main(&room, &timeline, public).await.map_err(|e| mark_failed("receipt", &id, &e))?;
        } else {
            timeline.mark_as_read(kind.clone()).await.map_err(|e| mark_failed("receipt", &id, &e))?;
            // «Mark as read» on the room reads its threads too.
            // A thread that fails does not keep the others, or the fully-read marker, unread.
            for root in crate::thread_badge::unread_roots(&room).await {
                match timelines.thread(&room, &root).await {
                    Ok(thread) => {
                        if let Err(e) = thread.mark_as_read(kind.clone()).await {
                            threads_failed = Some(mark_failed("thread-receipt", &id, &e));
                        }
                    }
                    Err(e) => {
                        tracing::warn!("mark as read failed: step=thread-timeline room={id} cause={e:?}");
                        threads_failed = Some(OperationError::Unavailable);
                    }
                }
            }
        }
        timeline
            .mark_as_read(ReceiptType::FullyRead)
            .await
            .map_err(|e| mark_failed("fully-read", &id, &e))?;
    }
    room.set_unread_flag(!read).await.map_err(|e| mark_failed("unread-flag", &id, &e))?;
    threads_failed.map_or(Ok(()), Err)
}

/// Direct chat: the SDK writes `m.direct`; an existing DM with the user is returned instead of a duplicate.
/// A user the server does not know stops here (`Unavailable`) so no orphan room is created.
/// Callers run it one at a time per account: it does not guard against concurrent calls.
#[cfg(feature = "sdk")]
pub async fn start_dm(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    user_id: &str,
) -> Result<RoomScope, OperationError> {
    let user = matrix_sdk::ruma::UserId::parse(user_id.trim())
        .map_err(|_| OperationError::InvalidInput)?;
    use matrix_sdk::ruma::events::room::member::MembershipState;
    // Reuse unless the store says B left/was banned: B's membership may not have synced yet (None/Err), which is not a reason for a second room.
    // get_dm_room() takes an arbitrary DM: after a declined invite there are two, so pick the first one B has not left.
    let mut reusable = None;
    for room in client.get_dm_rooms(&user) {
        let gone = matches!(room.get_member_no_sync(&user).await, Ok(Some(m)) if matches!(m.membership(), MembershipState::Leave | MembershipState::Ban));
        if !gone {
            reusable = Some(room);
            break;
        }
    }
    let room = match reusable {
        Some(room) => room,
        None => {
            let room = timeout_create(async {
                // Only NotFound stops: other profile failures (private profiles, network) fall through to create_dm.
                if let Err(e) = client.account().fetch_user_profile_of(&user).await
                    && is_not_found(&e)
                {
                    return Err(e);
                }
                client.create_dm(&user).await
            })
            .await?;
            // m.direct reaches the store with the next sync: return only once get_dm_rooms sees the room, or the next start makes a second one.
            // Bounded; on expiry the room is still returned (outside timeout_create, so a created room never becomes Transport).
            let seen = async {
                while !client.get_dm_rooms(&user).any(|r| r.room_id() == room.room_id()) {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
            };
            let _ = tokio::time::timeout(std::time::Duration::from_secs(10), seen).await;
            room
        }
    };
    Ok(RoomScope {
        account_id: account,
        room_id: matrix_domain::RoomId::new(room.room_id().as_str()),
    })
}

/// Accept (`Room::join`: the server finds the inviting server from the invite, also over federation)
/// or reject (`Room::leave`) an invitation. Anything that is not an open invitation stops here.
#[cfg(feature = "sdk")]
pub async fn answer_invite(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    scope: &RoomScope,
    accept: bool,
) -> Result<(), OperationError> {
    if scope.account_id != account {
        return Err(OperationError::WrongScope);
    }
    let id = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str())
        .map_err(|_| OperationError::WrongScope)?;
    let room = client.get_room(&id).ok_or(OperationError::Unavailable)?;
    if room.state() != matrix_sdk::RoomState::Invited {
        return Err(OperationError::Unavailable);
    }
    let answer = async { if accept { room.join().await } else { room.leave().await } };
    tokio::time::timeout(std::time::Duration::from_secs(30), answer)
        .await
        .map_err(|_| OperationError::Transport)?
        .map_err(|e| classify(&e))
}

/// Join by alias or room ID (`Client::join_room_by_id_or_alias`; the server resolves an alias).
/// `via` = servers to try; empty and a room ID: the ID's own
/// server. A room that needs an invite or a knock: the server says no, `Forbidden`.
#[cfg(feature = "sdk")]
pub async fn join_room(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    target: &str,
    via: &[String],
) -> Result<RoomScope, OperationError> {
    use matrix_sdk::ruma::OwnedRoomOrAliasId;
    let target = OwnedRoomOrAliasId::try_from(target.trim()).map_err(|_| OperationError::InvalidInput)?;
    let via = join_via(&target, via)?;
    let room = timeout_create(client.join_room_by_id_or_alias(&target, &via)).await?;
    Ok(RoomScope {
        account_id: account,
        room_id: matrix_domain::RoomId::new(room.room_id().as_str()),
    })
}

/// The `via` list of a join: the given servers (deduplicated, each a valid server name), else the
/// server of a room ID, else nothing (an alias resolves on its own server).
#[cfg(feature = "sdk")]
pub fn join_via(
    target: &matrix_sdk::ruma::OwnedRoomOrAliasId,
    via: &[String],
) -> Result<Vec<matrix_sdk::ruma::OwnedServerName>, OperationError> {
    let mut out: Vec<matrix_sdk::ruma::OwnedServerName> = Vec::new();
    for v in via {
        let v = matrix_sdk::ruma::OwnedServerName::try_from(v.trim()).map_err(|_| OperationError::InvalidInput)?;
        if !out.contains(&v) {
            out.push(v);
        }
    }
    if out.is_empty() && target.is_room_id() {
        out.extend(target.server_name().map(ToOwned::to_owned));
    }
    Ok(out)
}

/// A Matrix server name (`host`, `host:port`, `[v6]:port`) from the user's text; checked before any request.
#[cfg(feature = "sdk")]
pub fn parse_server(text: &str) -> Result<matrix_sdk::ruma::OwnedServerName, crate::search::SearchError> {
    matrix_sdk::ruma::OwnedServerName::try_from(text.trim()).map_err(|_| crate::search::SearchError::InvalidServer)
}

/// The POST /publicRooms body and query. `server` = another server's directory (our homeserver
/// relays); `None` or our own server name = the local directory, no `server` parameter.
#[cfg(feature = "sdk")]
pub fn directory_request(
    term: &str,
    server: Option<&str>,
    local: Option<&matrix_sdk::ruma::ServerName>,
    since: Option<String>,
    limit: u32,
    kind: Option<DirectoryKind>,
) -> Result<matrix_sdk::ruma::api::client::directory::get_public_rooms_filtered::v3::Request, crate::search::SearchError> {
    let mut request = matrix_sdk::ruma::api::client::directory::get_public_rooms_filtered::v3::Request::new();
    request.server = match server.map(parse_server).transpose()? {
        Some(s) if Some(&*s) != local => Some(s),
        _ => None,
    };
    request.limit = Some(limit.into());
    request.since = since;
    request.filter.generic_search_term = Some(term.trim().to_owned()).filter(|t| !t.is_empty());
    request.filter.room_types = match kind {
        None => Vec::new(),
        Some(DirectoryKind::Rooms) => vec![matrix_sdk::ruma::directory::RoomTypeFilter::Default],
        Some(DirectoryKind::Spaces) => vec![matrix_sdk::ruma::directory::RoomTypeFilter::Space],
    };
    Ok(request)
}

/// Directory answer to hits; `origin` is the server that was asked.
#[cfg(feature = "sdk")]
pub fn directory_page(
    response: matrix_sdk::ruma::api::client::directory::get_public_rooms_filtered::v3::Response,
    origin: &str,
) -> crate::search::Page<DirectoryRoom> {
    crate::search::Page {
        hits: response
            .chunk
            .into_iter()
            .map(|d| DirectoryRoom {
                room_id: d.room_id.to_string(),
                alias: d.canonical_alias.as_ref().map(ToString::to_string),
                name: d.name.clone().unwrap_or_else(|| d.canonical_alias.as_ref().map_or_else(|| d.room_id.to_string(), ToString::to_string)),
                topic: d.topic.filter(|t| !t.trim().is_empty()),
                members: d.num_joined_members.into(),
                avatar_url: d.avatar_url.map(|u| u.to_string()),
                world_readable: d.world_readable,
                guest_can_join: d.guest_can_join,
                join_rule: d.join_rule.as_str().to_owned(),
                origin: origin.to_owned(),
            })
            .collect(),
        next_batch: response.next_batch.filter(|b| !b.is_empty()),
    }
}

/// Transport failure = our homeserver is down; 400 = it rejected the server name; 401/403/404 =
/// the remote refuses its directory to us (many servers do, or do not federate it); the rest
/// (5xx relayed: the remote does not answer) = unreachable. No status but `answered` (our server replied,
/// the body was not a Matrix error, e.g. an unreadable 2xx) is unreachable too, not a connection failure.
#[cfg(feature = "sdk")]
pub fn directory_error(status: Option<u16>, kind: Option<&ErrorKind>, answered: bool) -> crate::search::SearchError {
    use crate::search::SearchError::*;
    match (status, kind) {
        (None, _) if answered => Unreachable,
        (None, _) => Network,
        (_, Some(ErrorKind::InvalidParam)) | (Some(400), _) => InvalidServer,
        (_, Some(ErrorKind::Forbidden | ErrorKind::Unrecognized | ErrorKind::NotFound)) => Refused,
        (Some(401 | 403 | 404), _) => Refused,
        _ => Unreachable,
    }
}

/// One page of a public room directory (`Client::public_rooms_filtered`, POST /publicRooms), `term`
/// matched by the server. No debounce or timeout here: the driver aborts the future when superseded.
/// Privacy: the term is never logged.
#[cfg(feature = "sdk")]
pub async fn public_rooms(
    client: &matrix_sdk::Client,
    term: &str,
    server: Option<&str>,
    since: Option<String>,
    limit: u32,
    kind: Option<DirectoryKind>,
) -> Result<crate::search::Page<DirectoryRoom>, crate::search::SearchError> {
    let local = client.user_id().map(|u| u.server_name().to_owned());
    let request = directory_request(term, server, local.as_deref(), since, limit, kind)?;
    let origin = request.server.as_ref().map(ToString::to_string).or_else(|| local.map(|l| l.to_string())).unwrap_or_default();
    // The SDK retries 5xx; a home server's 502 for a dead remote must surface at once, not as a 20 s timeout.
    let response = client.send(request).with_request_config(matrix_sdk::config::RequestConfig::new().disable_retry()).await.map_err(|e| {
        let api = e.as_client_api_error();
        directory_error(api.map(|a| a.status_code.as_u16()), e.client_api_error_kind(), matches!(e, matrix_sdk::HttpError::Api(_)))
    })?;
    let mut response = response;
    response.chunk.retain(|d| kind_matches(kind, d.room_type.as_ref()));
    Ok(directory_page(response, &origin))
}

/// Leave a joined room (`Room::leave`). No `forget`: the room stays in the store as Left (history kept) and the
/// list projection skips Left rooms, also after a restart.
/// A leave the server refuses comes back as `Forbidden` (vendored SDK, patch to `Room::leave`);
/// after `Ok` the server is asked for our own membership: `join` or an unreadable answer becomes `Forbidden`.
#[cfg(feature = "sdk")]
pub async fn leave_room(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    scope: &RoomScope,
) -> Result<(), OperationError> {
    if scope.account_id != account {
        return Err(OperationError::WrongScope);
    }
    let id = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str())
        .map_err(|_| OperationError::WrongScope)?;
    let room = client
        .get_room(&id)
        .filter(|r| matches!(r.state(), matrix_sdk::RoomState::Joined | matrix_sdk::RoomState::Knocked))
        .ok_or(OperationError::Unavailable)?;
    let left = tokio::time::timeout(std::time::Duration::from_secs(30), room.leave())
        .await
        .map_err(|_| OperationError::Transport)?
        .map_err(|e| classify(&e));
    left_or_refused(client, &id, left).await
}

/// The vendored SDK returns Forbidden without touching the local state; only the server decides
/// whether we are still in: already out (kicked/left elsewhere) counts as a completed leave.
#[cfg(feature = "sdk")]
async fn left_or_refused(
    client: &matrix_sdk::Client,
    id: &matrix_sdk::ruma::RoomId,
    left: Result<(), OperationError>,
) -> Result<(), OperationError> {
    match left {
        Err(e) if e != OperationError::Forbidden => Err(e),
        _ => match membership(client, id).await {
            Membership::NotJoined => Ok(()),
            // Still in, or unreadable: the row must stay, with the error line.
            Membership::Joined | Membership::Unknown => Err(OperationError::Forbidden),
        },
    }
}

/// SDK leave handle of a joined space (also tells whether we are its last owner); shared by the check and the leave.
#[cfg(feature = "sdk")]
async fn leave_handle(
    client: &matrix_sdk::Client,
    id: &matrix_sdk::ruma::RoomId,
) -> Result<matrix_sdk_ui::spaces::leave::LeaveSpaceHandle, OperationError> {
    // The space graph also holds the plain rooms a space lists as children: only a space may be left here.
    if !client.get_room(id).is_some_and(|r| r.is_space()) {
        return Err(OperationError::Unavailable);
    }
    let service = matrix_sdk_ui::spaces::SpaceService::new(client.clone()).await;
    service.top_level_joined_spaces().await; // fills the space graph, as in `space_choices`
    match tokio::time::timeout(std::time::Duration::from_secs(20), service.leave_space(id)).await {
        Ok(Ok(handle)) => Ok(handle),
        Ok(Err(e)) => Err(classify_space(&e)),
        Err(_) => Err(OperationError::Transport),
    }
}

/// «Esci dallo spazio»: `SpaceService::leave_space` → handle (whose `is_last_owner` is returned for the
/// confirmation text) → `handle.leave` filtered to the space itself, so the contained rooms stay joined.
/// Same already-out recheck as `leave_room` (Synapse 403, Tuwunel 200). `Room::forget` only after a leave
/// that succeeded or was confirmed by the recheck; a failing forget does not undo the leave (`Ok(false)`).
#[cfg(feature = "sdk")]
pub async fn leave_space(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    scope: &RoomScope,
    forget: bool,
) -> (Option<bool>, Result<bool, OperationError>) {
    let id = match room_id_of(account, scope) {
        Ok(id) => id,
        Err(e) => return (None, Err(e)),
    };
    // Already out (left elsewhere): nothing to leave, only the forget remains.
    let already_out = client.get_room(&id).is_some_and(|r| r.is_space() && r.state() == matrix_sdk::RoomState::Left);
    let mut is_last_owner = None;
    if !already_out {
        let handle = match leave_handle(client, &id).await {
            Ok(handle) => handle,
            Err(e) => return (None, Err(e)),
        };
        is_last_owner = handle.rooms().iter().find(|r| r.space_room.room_id == id).map(|r| r.is_last_owner);
        let left = match tokio::time::timeout(std::time::Duration::from_secs(30), handle.leave(|r| r.space_room.room_id == id)).await {
            Ok(left) => left.map_err(|e| classify_space(&e)),
            Err(_) => Err(OperationError::Transport),
        };
        if let Err(e) = left_or_refused(client, &id, left).await {
            return (is_last_owner, Err(e));
        }
    }
    let forgot = match client.get_room(&id).filter(|_| forget) {
        Some(room) => room.forget().await.map_err(|e| tracing::warn!(%e, "forget after leaving a space failed")).is_ok(),
        None => false,
    };
    (is_last_owner, Ok(forgot))
}

/// «Elimina spazio»: only for the last owner who may edit the space (rechecked here). Standard calls only:
/// `remove_from_space` for every child (the rooms stay), a kick for every other member, then `leave_space` with
/// forget. A failed step is counted, not fatal; with members left over the space is NOT left (no orphan without admin).
#[cfg(feature = "sdk")]
pub async fn delete_space(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    scope: &RoomScope,
) -> Result<SpaceDeleted, OperationError> {
    use matrix_sdk::RoomMemberships;
    let facts = space_children(client, account, scope).await?;
    if !facts.last_owner || !facts.editable {
        return Err(OperationError::Forbidden);
    }
    let (mut unlinked, mut unlink_failed) = (0, 0);
    for child in &facts.children {
        match remove_from_space(client, account, &child.scope, scope).await {
            Ok(()) => unlinked += 1,
            Err(_) => unlink_failed += 1,
        }
    }
    let me = client.user_id().ok_or(OperationError::Unavailable)?;
    let room = client.get_room(&room_id_of(account, scope)?).filter(|r| r.state() == matrix_sdk::RoomState::Joined).ok_or(OperationError::Unavailable)?;
    let people = tokio::time::timeout(std::time::Duration::from_secs(15), room.members(RoomMemberships::JOIN | RoomMemberships::INVITE)).await;
    let (mut kicked, mut failed) = (0, Vec::new());
    let kick_failed = match people {
        Ok(Ok(people)) => {
            for m in people.iter().filter(|m| m.user_id() != me) {
                match moderate(client, account, scope, m.user_id().as_str(), &Moderation::Kick).await {
                    Ok(()) => kicked += 1,
                    Err(_) => failed.push(m.display_name().map_or_else(|| m.user_id().to_string(), str::to_owned)),
                }
            }
            Some(failed)
        }
        _ => None,
    };
    let left = if kick_failed.as_ref().is_some_and(Vec::is_empty) { Some(leave_space(client, account, scope, true).await.1) } else { None };
    Ok(SpaceDeleted { unlinked, unlink_failed, kicked, kick_failed, left })
}

#[cfg(feature = "sdk")]
pub(crate) enum Membership {
    Joined,
    NotJoined,
    Unknown,
}

/// Server-side check of our own `m.room.member` content. Only an answer proves we are out (a membership that
/// is not `join`, or 404: no member state); any other failure to ask is `Unknown`, never «not joined».
#[cfg(feature = "sdk")]
pub(crate) async fn membership(client: &matrix_sdk::Client, room: &matrix_sdk::ruma::RoomId) -> Membership {
    use matrix_sdk::ruma::{api::client::state::get_state_event_for_key::v3::Request, events::StateEventType};
    let Some(me) = client.user_id() else { return Membership::Unknown };
    let request = Request::new(room.to_owned(), StateEventType::RoomMember, me.to_string());
    match tokio::time::timeout(std::time::Duration::from_secs(10), client.send(request)).await {
        Ok(Ok(r)) if content_is_join(r.event_or_content.get()) => Membership::Joined,
        Ok(Ok(_)) => Membership::NotJoined,
        Ok(Err(e)) if e.as_client_api_error().is_some_and(|a| a.status_code.as_u16() == 404) => Membership::NotJoined,
        _ => Membership::Unknown,
    }
}

#[cfg(feature = "sdk")]
fn content_is_join(json: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(json).is_ok_and(|v| v["membership"] == "join")
}

/// Name, topic and avatar through the SDK state-event setters; the server decides on permissions.
#[cfg(feature = "sdk")]
pub async fn edit_room(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    scope: &RoomScope,
    name: Option<&str>,
    topic: Option<&str>,
    avatar: Option<&std::path::Path>,
) -> Result<(), OperationError> {
    if scope.account_id != account {
        return Err(OperationError::WrongScope);
    }
    let id = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str())
        .map_err(|_| OperationError::WrongScope)?;
    let room = client
        .get_room(&id)
        .filter(|r| r.state() == matrix_sdk::RoomState::Joined)
        .ok_or(OperationError::Unavailable)?;
    let name = name.map(str::trim);
    if name == Some("") {
        return Err(OperationError::InvalidInput);
    }
    if let Some(name) = name {
        within(room.set_name(name.to_owned())).await?;
    }
    if let Some(topic) = topic {
        within(room.set_room_topic(topic.trim_end())).await?;
    }
    if let Some(path) = avatar {
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        if mime.type_() != mime_guess::mime::IMAGE {
            return Err(OperationError::InvalidInput);
        }
        let data = tokio::fs::read(path).await.map_err(|_| OperationError::InvalidInput)?;
        within(room.upload_avatar(&mime, data, None)).await?;
    }
    Ok(())
}

#[cfg(feature = "sdk")]
async fn within<T>(call: impl std::future::Future<Output = matrix_sdk::Result<T>>) -> Result<(), OperationError> {
    tokio::time::timeout(std::time::Duration::from_secs(20), call)
        .await
        .map_err(|_| OperationError::Transport)?
        .map(drop)
        .map_err(|e| classify(&e))
}

/// Private rooms are born encrypted (like the SDK's DMs); public ones are not.
#[cfg(feature = "sdk")]
pub async fn create_room(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    name: &str,
    topic: Option<&str>,
    public: bool,
) -> Result<RoomScope, OperationError> {
    use matrix_sdk::ruma::{
        api::client::room::{
            Visibility,
            create_room::v3::{Request, RoomPreset},
        },
        events::{InitialStateEvent, room::encryption::RoomEncryptionEventContent},
    };
    let name = name.trim();
    if name.is_empty() {
        return Err(OperationError::InvalidInput);
    }
    let mut request = Request::new();
    request.name = Some(name.to_owned());
    request.topic = topic.map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned);
    (request.preset, request.visibility) = if public {
        (Some(RoomPreset::PublicChat), Visibility::Public)
    } else {
        request.initial_state = vec![
            InitialStateEvent::with_empty_state_key(
                RoomEncryptionEventContent::with_recommended_defaults(),
            )
            .to_raw_any(),
        ];
        (Some(RoomPreset::PrivateChat), Visibility::Private)
    };
    let room = timeout_create(client.create_room(request)).await?;
    Ok(RoomScope {
        account_id: account,
        room_id: matrix_domain::RoomId::new(room.room_id().as_str()),
    })
}

/// A space has no messages, so unlike `create_room` it never gets `m.room.encryption`.
/// Public ones are created private and listed afterwards, so a refused listing leaves a space, not an error.
#[cfg(feature = "sdk")]
fn space_request(name: &str, topic: Option<&str>, public: bool) -> matrix_sdk::ruma::api::client::room::create_room::v3::Request {
    use matrix_sdk::ruma::{
        api::client::room::{
            Visibility,
            create_room::v3::{CreationContent, Request, RoomPreset},
        },
        room::RoomType,
        serde::Raw,
    };
    let mut creation = CreationContent::new();
    creation.room_type = Some(RoomType::Space);
    let mut request = Request::new();
    request.name = Some(name.to_owned());
    request.topic = topic.map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned);
    request.creation_content = Raw::new(&creation).ok();
    request.visibility = Visibility::Private;
    request.preset = Some(if public { RoomPreset::PublicChat } else { RoomPreset::PrivateChat });
    request
}

#[cfg(feature = "sdk")]
pub async fn create_space(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    name: &str,
    topic: Option<&str>,
    public: bool,
    avatar: Option<&SpaceAvatar>,
) -> Result<SpaceCreated, OperationError> {
    let name = name.trim();
    let mime = match avatar {
        Some(a) => Some(a.mime.parse::<mime_guess::mime::Mime>().map_err(|_| OperationError::InvalidInput)?),
        None => None,
    };
    if name.is_empty() || mime.as_ref().is_some_and(|m| m.type_() != mime_guess::mime::IMAGE) {
        return Err(OperationError::InvalidInput);
    }
    let room = timeout_create(client.create_room(space_request(name, topic, public))).await?;
    let mut notices = Vec::new();
    // Any refusal or timeout of the listing is the same outcome for the user: created, not listed.
    if public
        && within(room.privacy_settings().update_room_visibility(matrix_sdk::ruma::api::client::room::Visibility::Public))
            .await
            .is_err()
    {
        notices.push(SpaceNotice::NotPublished);
    }
    if let (Some(a), Some(mime)) = (avatar, mime.as_ref())
        && let Err(e) = within(room.upload_avatar(mime, a.data.clone(), None)).await
    {
        notices.push(SpaceNotice::AvatarFailed(e));
    }
    Ok(SpaceCreated {
        scope: RoomScope {
            account_id: account,
            room_id: matrix_domain::RoomId::new(room.room_id().as_str()),
        },
        notices,
    })
}

#[cfg(feature = "sdk")]
use matrix_sdk::ruma::api::error::ErrorKind;

/// Synapse answers 404 `M_UNKNOWN` ("No row found") for a missing profile, Tuwunel `M_NOT_FOUND`.
#[cfg(feature = "sdk")]
fn is_not_found(error: &matrix_sdk::Error) -> bool {
    matches!(error.client_api_error_kind(), Some(ErrorKind::NotFound))
        || error.as_client_api_error().is_some_and(|e| e.status_code == 404)
}

/// Server answer by Matrix error code; no client API error means the network failed.
#[cfg(feature = "sdk")]
pub(crate) fn classify(error: &matrix_sdk::Error) -> OperationError {
    if is_not_found(error) {
        OperationError::Unavailable
    } else if matches!(error.client_api_error_kind(), Some(ErrorKind::Forbidden)) {
        OperationError::Forbidden
    } else {
        OperationError::Transport
    }
}

/// Like `classify`, but a report answered `M_NOT_FOUND` means the event or room is unknown (or hidden, e.g. its author is ignored),
/// while a 404 `M_UNRECOGNIZED` stays the server without the endpoint.
#[cfg(feature = "sdk")]
fn classify_report(error: &matrix_sdk::Error) -> OperationError {
    if matches!(error.client_api_error_kind(), Some(ErrorKind::NotFound)) { OperationError::NotFound } else { classify(error) }
}

#[cfg(feature = "sdk")]
async fn timeout_create(
    create: impl std::future::Future<Output = matrix_sdk::Result<matrix_sdk::Room>>,
) -> Result<matrix_sdk::Room, OperationError> {
    tokio::time::timeout(std::time::Duration::from_secs(20), create)
        .await
        .map_err(|_| OperationError::Transport)?
        .map_err(|e| classify(&e))
}

#[cfg(feature = "sdk")]
fn room_id_of(account: matrix_domain::AccountId, scope: &RoomScope) -> Result<matrix_sdk::ruma::OwnedRoomId, OperationError> {
    if scope.account_id != account {
        return Err(OperationError::WrongScope);
    }
    matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).map_err(|_| OperationError::WrongScope)
}

/// Error of a `SpaceService` call by what the server said (403 stays distinct from a network fault).
#[cfg(feature = "sdk")]
fn classify_space(error: &matrix_sdk_ui::spaces::Error) -> OperationError {
    use matrix_sdk_ui::spaces::Error as E;
    match error {
        E::UpdateRelationship(e) | E::UpdateInverseRelationship(e) | E::LeaveSpace(e) | E::LoadRoomMembers(e) => classify(e),
        E::RoomNotFound(_) | E::MissingState(..) => OperationError::Unavailable,
        E::UserIdNotFound => OperationError::Transport,
    }
}

/// One `SpaceService` write with the usual 20 s limit. A failed `m.space.parent` after the `m.space.child`
/// change is not an error: the parent link is optional and the change the user asked for is done.
#[cfg(feature = "sdk")]
async fn space_write(
    call: impl std::future::Future<Output = Result<(), matrix_sdk_ui::spaces::Error>>,
) -> Result<(), OperationError> {
    match tokio::time::timeout(std::time::Duration::from_secs(20), call)
        .await
        .map_err(|_| OperationError::Transport)?
    {
        Err(matrix_sdk_ui::spaces::Error::UpdateInverseRelationship(_)) | Ok(()) => Ok(()),
        Err(e) => Err(classify_space(&e)),
    }
}

/// Puts `room` under `space` with `SpaceService::add_child_to_space`, which writes `m.space.parent` only when
/// the room's own power levels allow it. Only the right on the space is needed (not admin of the room).
/// Idempotent: adding twice rewrites the same state.
#[cfg(feature = "sdk")]
pub async fn add_to_space(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    room: &RoomScope,
    space: &RoomScope,
) -> Result<(), OperationError> {
    let (room, space) = (room_id_of(account, room)?, room_id_of(account, space)?);
    let service = matrix_sdk_ui::spaces::SpaceService::new(client.clone()).await;
    space_write(service.add_child_to_space(room, space)).await
}

/// Takes `room` out of `space` with `SpaceService::remove_child_from_space` (an empty `m.space.child`,
/// and an empty `m.space.parent` when allowed). A room that is not in the space is a no-op.
#[cfg(feature = "sdk")]
pub async fn remove_from_space(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    room: &RoomScope,
    space: &RoomScope,
) -> Result<(), OperationError> {
    let (room, space) = (room_id_of(account, room)?, room_id_of(account, space)?);
    let service = matrix_sdk_ui::spaces::SpaceService::new(client.clone()).await;
    space_write(service.remove_child_from_space(room, space)).await
}

/// Live `m.space.child` events of a joined space in the spec order (`order`, then age, then room id); emptied
/// (removed) children are left out.
#[cfg(feature = "sdk")]
pub(crate) async fn ordered_children(
    space: &matrix_sdk::Room,
) -> Vec<(matrix_sdk::ruma::OwnedRoomId, matrix_sdk::ruma::events::space::child::SpaceChildEventContent)> {
    use matrix_sdk::deserialized_responses::SyncOrStrippedState::Sync;
    use matrix_sdk::ruma::events::{SyncStateEvent::Original, space::child::SpaceChildEventContent};
    let mut children: Vec<_> = space
        .get_state_events_static::<SpaceChildEventContent>()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|raw| match raw.deserialize() {
            Ok(Sync(Original(e))) if !e.content.via.is_empty() => Some((e.origin_server_ts, e.state_key, e.content)),
            _ => None,
        })
        .collect();
    children.sort_by(|(a_ts, a_id, a), (b_ts, b_id, b)| {
        (a.order.is_none(), &a.order, a_ts, a_id).cmp(&(b.order.is_none(), &b.order, b_ts, b_id))
    });
    children.into_iter().map(|(_, id, content)| (id, content)).collect()
}

/// Moves `child` under the space `to`, right before `before` (`None` = last), and out of the space `from`.
/// The SDK's `add_child_to_space` cannot set `order`, so the `m.space.child` is sent here with the SDK state
/// call: `via` from the child's route, `order` from `space_order::plan` (other children are rewritten, content
/// kept, only when no key fits). `m.space.parent` (canonical) is written when the child's levels allow it and
/// never fails the move. The new link is written before the old one is removed: a failure in between leaves
/// the child in both spaces, never in none.
#[cfg(feature = "sdk")]
pub async fn place_in_space(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    child: &RoomScope,
    from: Option<&RoomScope>,
    to: Option<&RoomScope>,
    before: Option<&RoomScope>,
) -> Result<(), OperationError> {
    use matrix_sdk::ruma::events::{StateEventType, space::{child::SpaceChildEventContent, parent::SpaceParentEventContent}};
    const LIMIT: std::time::Duration = std::time::Duration::from_secs(20);
    let child_id = room_id_of(account, child)?;
    if let Some(to) = to {
        let joined = |id| client.get_room(id).filter(|r| r.state() == matrix_sdk::RoomState::Joined).ok_or(OperationError::Unavailable);
        let (space, room) = (joined(&room_id_of(account, to)?)?, joined(&child_id)?);
        let current = ordered_children(&space).await;
        let keys: Vec<(String, Option<String>)> = current.iter().map(|(id, c)| (id.to_string(), c.order.as_ref().map(|o| o.as_str().to_owned()))).collect();
        for (id, key) in matrix_domain::space_order::plan(&keys, child_id.as_str(), before.map(|b| b.room_id.as_str())) {
            let mut content = match current.iter().find(|(c, _)| c.as_str() == id) {
                Some((_, content)) => content.clone(),
                None => SpaceChildEventContent::new(room.route().await.map_err(|e| classify(&e))?),
            };
            content.order = Some(matrix_sdk::ruma::SpaceChildOrder::parse(&key).map_err(|_| OperationError::InvalidInput)?.to_owned());
            let id = matrix_sdk::ruma::RoomId::parse(&id).map_err(|_| OperationError::WrongScope)?;
            tokio::time::timeout(LIMIT, space.send_state_event_for_key(&id, content))
                .await
                .map_err(|_| OperationError::Transport)?
                .map_err(|e| classify(&e))?;
        }
        if from != Some(to)
            && let (Ok(levels), Some(me), Ok(via)) = (room.power_levels().await, client.user_id(), space.route().await)
            && levels.user_can_send_state(me, StateEventType::SpaceParent)
        {
            let mut parent = SpaceParentEventContent::new(via);
            parent.canonical = true;
            let _ = tokio::time::timeout(LIMIT, room.send_state_event_for_key(space.room_id(), parent)).await;
        }
    }
    match from {
        Some(from) if Some(from) != to => remove_from_space(client, account, child, from).await,
        _ => Ok(()),
    }
}

/// Whether the user may send `m.space.child` in `space`, from its power levels (the defaults differ per server).
#[cfg(feature = "sdk")]
pub async fn can_edit_space(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    space: &RoomScope,
) -> Result<bool, OperationError> {
    let id = room_id_of(account, space)?;
    let me = client.user_id().ok_or(OperationError::Unavailable)?;
    let room = client.get_room(&id).filter(|r| r.state() == matrix_sdk::RoomState::Joined).ok_or(OperationError::Unavailable)?;
    let levels = room.power_levels().await.map_err(|_| OperationError::Unavailable)?;
    Ok(levels.user_can_send_state(me, matrix_sdk::ruma::events::StateEventType::SpaceChild))
}

/// Direct children of `space` from the server hierarchy (all pages), with the edit right from its power levels.
#[cfg(feature = "sdk")]
pub async fn space_children(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    space: &RoomScope,
) -> Result<SpaceChildren, OperationError> {
    use matrix_sdk_ui::spaces::room_list::SpaceRoomListPaginationState::Idle;
    let id = room_id_of(account, space)?;
    let editable = can_edit_space(client, account, space).await?;
    let last_owner = match leave_handle(client, &id).await {
        Ok(h) => h.rooms().iter().any(|r| r.space_room.room_id == id && r.is_last_owner),
        Err(_) => false,
    };
    let service = matrix_sdk_ui::spaces::SpaceService::new(client.clone()).await;
    let list = service.space_room_list(id.clone()).await;
    // Bounded: a huge space stops at 50 pages rather than holding the command task.
    for _ in 0..50 {
        tokio::time::timeout(std::time::Duration::from_secs(20), list.paginate())
            .await
            .map_err(|_| OperationError::Transport)?
            .map_err(|e| classify(&e))?;
        if matches!(list.pagination_state(), Idle { end_reached: true }) {
            break;
        }
    }
    let children = list
        .rooms()
        .await
        .into_iter()
        .map(|r| SpaceChild {
            scope: RoomScope { account_id: account, room_id: matrix_domain::RoomId::new(r.room_id.as_str()) },
            name: r.display_name,
            avatar_url: r.avatar_url.map(|u| u.to_string()),
            joined: r.state == Some(matrix_sdk::RoomState::Joined),
        })
        .collect();
    // The member list, not the sync summary counts (Synapse leaves them stale for a while); unknown reads as 0.
    let other_members = match client.get_room(&id) {
        Some(r) => tokio::time::timeout(std::time::Duration::from_secs(10), r.members(matrix_sdk::RoomMemberships::JOIN | matrix_sdk::RoomMemberships::INVITE))
            .await
            .ok()
            .and_then(Result::ok)
            .map_or(0, |m| m.iter().filter(|m| Some(m.user_id()) != client.user_id()).count() as u64),
        None => 0,
    };
    Ok(SpaceChildren { children, editable, last_owner, other_members })
}

/// Spaces that can take `room` and spaces that already hold it. The SDK graph is rebuilt on each call, so
/// the answer follows the last sync; a built `SpaceService` is not kept because the command task has no `RoomSync`.
#[cfg(feature = "sdk")]
pub async fn space_choices(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    room: &RoomScope,
) -> Result<SpaceChoices, OperationError> {
    let id = room_id_of(account, room)?;
    let service = matrix_sdk_ui::spaces::SpaceService::new(client.clone()).await;
    service.top_level_joined_spaces().await;
    let editable = service.editable_spaces().await;
    let parents = service.joined_parent_ids_of_child(&id).await;
    let of = |room_id: &matrix_sdk::ruma::RoomId, name: String, editable: bool| SpaceRef {
        scope: RoomScope { account_id: account, room_id: matrix_domain::RoomId::new(room_id.as_str()) },
        name,
        editable,
    };
    let addable = editable
        .iter()
        .filter(|s| s.room_id != id && !parents.contains(&s.room_id))
        .map(|s| of(&s.room_id, s.display_name.clone(), true))
        .collect();
    let mut containing = Vec::new();
    for parent in &parents {
        if let Some(space) = service.get_space_room(parent).await {
            containing.push(of(parent, space.display_name, editable.iter().any(|e| &e.room_id == parent)));
        }
    }
    Ok(SpaceChoices { addable, containing })
}

/// Deadline of a full members read. The SDK's own `/members` request waits up to 60 s; a shorter cut here
/// dropped it half way, so a big room never got its list, not even with «Retry».
#[cfg(feature = "sdk")]
const MEMBERS_WAIT: std::time::Duration = std::time::Duration::from_secs(90);

#[cfg(feature = "sdk")]
fn members_room(client: &matrix_sdk::Client, account: matrix_domain::AccountId, scope: &RoomScope) -> Result<matrix_sdk::Room, OperationError> {
    if scope.account_id != account {
        return Err(OperationError::WrongScope);
    }
    let id = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str())
        .map_err(|_| OperationError::WrongScope)?;
    client
        .get_room(&id)
        .filter(|r| r.state() == matrix_sdk::RoomState::Joined)
        .ok_or(OperationError::Unavailable)
}

#[cfg(feature = "sdk")]
fn listed_members(joined: Vec<matrix_sdk::room::RoomMember>) -> Vec<Member> {
    let mut list: Vec<Member> = joined
        .into_iter()
        .map(|m| Member {
            user_id: m.user_id().to_string(),
            name: m
                .display_name()
                .map_or_else(|| m.user_id().to_string(), str::to_owned),
            avatar: m.avatar_url().map(ToString::to_string).filter(|u| !u.is_empty()),
            role: role_of(m.power_level()).0,
        })
        .collect();
    list.sort_by(|a, b| {
        matrix_domain::role::cmp_by_role_then_name((a.role, &a.name), (b.role, &b.name))
    });
    list
}

/// The members already in the store, with the room's joined count, to show while `/members` is still to come.
/// `None` when the store is complete (then `members` is immediate).
#[cfg(feature = "sdk")]
pub async fn local_members(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    scope: &RoomScope,
) -> Option<(Vec<Member>, u64)> {
    let room = members_room(client, account, scope).ok()?;
    if room.are_members_synced() {
        return None;
    }
    let local = room.members_no_sync(matrix_sdk::RoomMemberships::JOIN).await.ok()?;
    Some((listed_members(local), room.joined_members_count()))
}

#[cfg(feature = "sdk")]
pub async fn members(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    scope: &RoomScope,
) -> Result<Vec<Member>, OperationError> {
    let room = members_room(client, account, scope)?;
    // Lazy loading leaves the list partial until the full membership is fetched.
    let joined = tokio::time::timeout(MEMBERS_WAIT, room.members(matrix_sdk::RoomMemberships::JOIN))
        .await
        .map_err(|_| OperationError::Transport)?
        .map_err(|_| OperationError::Transport)?;
    Ok(listed_members(joined))
}

/// Role and "creator" flag (infinite PL, v12) of a power level.
#[cfg(feature = "sdk")]
fn role_of(pl: matrix_sdk::ruma::events::room::power_levels::UserPowerLevel) -> (matrix_domain::role::MemberRole, bool) {
    use matrix_domain::role::MemberRole;
    use matrix_sdk::ruma::events::room::power_levels::UserPowerLevel;
    match pl {
        UserPowerLevel::Int(i) => (MemberRole::from_power_level(i64::from(i)), false),
        _ => (MemberRole::Admin, true), // non-exhaustive enum: the only other value is Infinite
    }
}

/// Profile of `user_id` from the homeserver (`Account::fetch_user_profile_of`): name and avatar only,
/// so that the answer does not wait for the identity or the ignore list.
#[cfg(feature = "sdk")]
pub async fn user_profile(
    client: &matrix_sdk::Client,
    user_id: &str,
) -> Result<UserProfile, OperationError> {
    use matrix_sdk::ruma::api::client::profile::{AvatarUrl, DisplayName};
    let id = matrix_sdk::ruma::UserId::parse(user_id.trim()).map_err(|_| OperationError::InvalidInput)?;
    let fetched = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        client.account().fetch_user_profile_of(&id),
    )
    .await
    .map_err(|_| OperationError::Transport)?;
    let profile = match fetched {
        Ok(p) => p,
        // Synapse answers 404 for a user with no display name and no avatar: a user we share a room with is an empty profile, not a missing one.
        Err(e) if is_not_found(&e) && shares_room_with(client, &id).await => Default::default(),
        Err(e) => return Err(classify(&e)),
    };
    Ok(UserProfile {
        user_id: id.to_string(),
        name: profile
            .get_static::<DisplayName>()
            .ok()
            .flatten()
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| id.to_string()),
        avatar: profile.get_static::<AvatarUrl>().ok().flatten().map(|u| u.to_string()).filter(|u| !u.is_empty()),
        verified: None,
        ignored: None,
    })
}

#[cfg(feature = "sdk")]
async fn shares_room_with(client: &matrix_sdk::Client, id: &matrix_sdk::ruma::UserId) -> bool {
    for room in client.joined_rooms() {
        if matches!(room.get_member_no_sync(id).await, Ok(Some(_))) {
            return true;
        }
    }
    false
}

/// Cross-signing trust of `user_id`: the local store first, else `/keys/query`.
#[cfg(feature = "sdk")]
pub async fn user_verified(client: &matrix_sdk::Client, user_id: &str) -> Option<bool> {
    let id = matrix_sdk::ruma::UserId::parse(user_id.trim()).ok()?;
    user_identity(client, &id).await.map(|i| i.is_verified())
}

/// Whether `user_id` is on the ignore list, as the local account data has it (no request).
#[cfg(feature = "sdk")]
pub async fn user_ignored(client: &matrix_sdk::Client, user_id: &str) -> Result<bool, OperationError> {
    use matrix_sdk::ruma::events::ignored_user_list::IgnoredUserListEventContent;
    let id = matrix_sdk::ruma::UserId::parse(user_id.trim()).map_err(|_| OperationError::InvalidInput)?;
    let list = client.account().account_data::<IgnoredUserListEventContent>().await.map_err(|e| classify(&e))?;
    Ok(list.and_then(|raw| raw.deserialize().ok()).is_some_and(|c| c.ignored_users.contains_key(&id)))
}

/// The account's ignore list, as the local account data has it (no request), ordered by id.
#[cfg(feature = "sdk")]
pub async fn ignored_users(client: &matrix_sdk::Client) -> Result<Vec<String>, OperationError> {
    use matrix_sdk::ruma::events::ignored_user_list::IgnoredUserListEventContent;
    let list = client.account().account_data::<IgnoredUserListEventContent>().await.map_err(|e| classify(&e))?;
    let list = list.map(|raw| raw.deserialize().map_err(|_| OperationError::Unavailable)).transpose()?;
    // A `BTreeMap` on the wire type: already ordered.
    Ok(list.map(|c| c.ignored_users.keys().map(ToString::to_string).collect()).unwrap_or_default())
}

/// Adds `user_id` to the account's ignore list, or removes it (`Account::ignore_user` / `unignore_user`).
#[cfg(feature = "sdk")]
pub async fn set_ignored(client: &matrix_sdk::Client, user_id: &str, ignore: bool) -> Result<(), OperationError> {
    let id = matrix_sdk::ruma::UserId::parse(user_id.trim()).map_err(|_| OperationError::InvalidInput)?;
    let account = client.account();
    tokio::time::timeout(WAIT, async {
        if ignore { account.ignore_user(&id).await } else { account.unignore_user(&id).await }.map_err(|e| classify(&e))
    })
    .await
    .map_err(|_| OperationError::Transport)?
}

/// The reason as the server gets it: blank means none.
pub fn report_reason(reason: &str) -> Option<String> {
    Some(reason.trim()).filter(|r| !r.is_empty()).map(str::to_owned)
}

/// The reason of a room report: required, so blank is rejected before any request.
pub fn room_report_reason(reason: &str) -> Result<String, OperationError> {
    report_reason(reason).ok_or(OperationError::InvalidInput)
}

/// A failed report is the error; a sent one is `true` when the sender was ignored too (or not asked), `false` when only the ignore failed.
pub fn report_outcome(report: Result<(), OperationError>, ignore: Option<Result<(), OperationError>>) -> Result<bool, OperationError> {
    report.map(|()| ignore.is_none_or(|i| i.is_ok()))
}

/// The one line the UI shows when a room upgrade failed.
pub fn upgrade_error_line(error: OperationError) -> &'static str {
    match error {
        OperationError::Forbidden => "Not allowed by the server",
        OperationError::Unavailable => "This server does not offer a newer room version",
        _ => "Operation failed, try again",
    }
}

/// The server's default room version (`/capabilities`, `m.room_versions`), only when it also lists it as available.
#[cfg(feature = "sdk")]
pub async fn recommended_room_version(client: &matrix_sdk::Client) -> Result<String, OperationError> {
    default_room_version(client).await.map(|v| v.to_string())
}

#[cfg(feature = "sdk")]
async fn default_room_version(client: &matrix_sdk::Client) -> Result<matrix_sdk::ruma::RoomVersionId, OperationError> {
    let versions = tokio::time::timeout(WAIT, client.homeserver_capabilities().room_versions())
        .await
        .map_err(|_| OperationError::Transport)?
        .map_err(|e| classify(&e))?;
    let default = versions.default;
    if versions.available.contains_key(&default) { Ok(default) } else { Err(OperationError::Unavailable) }
}

/// Upgrades the room to the recommended version (SDK request on the standard endpoint; `Room` has no upgrade call in 0.19.1)
/// and returns the replacement room. Refuses a room that is already at the recommended version.
#[cfg(feature = "sdk")]
pub async fn upgrade_room(client: &matrix_sdk::Client, account: matrix_domain::AccountId, scope: &RoomScope) -> Result<RoomScope, OperationError> {
    use matrix_sdk::ruma::{RoomVersionId, api::client::room::upgrade_room::v3::Request};
    let id = room_id_of(account, scope)?;
    let room = client.get_room(&id).filter(|r| r.state() == matrix_sdk::RoomState::Joined).ok_or(OperationError::Unavailable)?;
    // A timed-out request may have gone through: the room is then already replaced.
    if room.is_tombstoned() {
        return Err(OperationError::Unavailable);
    }
    let recommended = default_room_version(client).await?;
    if !crate::upgrade_offered(room.clone_info().room_version().map(RoomVersionId::as_str), Some(recommended.as_str())) {
        return Err(OperationError::Unavailable);
    }
    // The server may take long on a big room: the client's own request timeout (10 s) would report a failure for an upgrade the server then completes.
    let request = matrix_sdk::config::RequestConfig::new().retry_limit(0).timeout(std::time::Duration::from_secs(60));
    let response = client.send(Request::new(id, recommended)).with_request_config(request).await.map_err(|e| classify(&matrix_sdk::Error::from(e)))?;
    Ok(RoomScope { account_id: account, room_id: matrix_domain::RoomId::new(response.replacement_room.as_str()) })
}

/// The one line the UI shows when a report failed (404 is a server without the endpoint).
pub fn report_error_line(error: OperationError) -> &'static str {
    match error {
        OperationError::Unavailable => "Reporting is not supported by this server",
        OperationError::NotFound => "Not found on this server",
        OperationError::Forbidden => "Not allowed by the server",
        _ => "Operation failed, try again",
    }
}

/// Reports `event` to the server administrators (`Room::report_content`, MSC4151); `ignore_sender` also adds that user to the ignore list,
/// only after the report went through. See `report_outcome` for the answer.
#[cfg(feature = "sdk")]
pub async fn report_message(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    scope: &RoomScope,
    event: &str,
    reason: &str,
    ignore_sender: Option<&str>,
) -> Result<bool, OperationError> {
    let event = matrix_sdk::ruma::EventId::parse(event).map_err(|_| OperationError::InvalidInput)?;
    let room = client.get_room(&room_id_of(account, scope)?).ok_or(OperationError::Unavailable)?;
    let sent = tokio::time::timeout(WAIT, room.report_content(event, report_reason(reason)))
        .await
        .map_err(|_| OperationError::Transport)
        .and_then(|r| r.map(drop).map_err(|e| classify_report(&e)));
    let ignored = match (&sent, ignore_sender) {
        (Ok(()), Some(user)) => Some(set_ignored(client, user, true).await),
        _ => None,
    };
    report_outcome(sent, ignored)
}

/// Reports the whole room to the server administrators (`Room::report_room`); the reason is required.
#[cfg(feature = "sdk")]
pub async fn report_room(client: &matrix_sdk::Client, account: matrix_domain::AccountId, scope: &RoomScope, reason: &str) -> Result<bool, OperationError> {
    let reason = room_report_reason(reason)?;
    let room = client.get_room(&room_id_of(account, scope)?).ok_or(OperationError::Unavailable)?;
    let sent = tokio::time::timeout(WAIT, room.report_room(reason))
        .await
        .map_err(|_| OperationError::Transport)
        .and_then(|r| r.map(drop).map_err(|e| classify_report(&e)));
    report_outcome(sent, None)
}

/// E2EE identity of `id`: the local store first, else one `/keys/query` (same on Synapse and Tuwunel).
#[cfg(feature = "sdk")]
pub(crate) async fn user_identity(
    client: &matrix_sdk::Client,
    id: &matrix_sdk::ruma::UserId,
) -> Option<matrix_sdk::encryption::identities::UserIdentity> {
    let encryption = client.encryption();
    if let Ok(Some(identity)) = encryption.get_user_identity(id).await {
        return Some(identity);
    }
    tokio::time::timeout(WAIT, encryption.request_user_identity(id))
        .await
        .ok()?
        .ok()?
}

/// Rights of `me` over `target` from the room power levels (SDK checks stay with ruma). The bool is
/// whether `me` may delete the messages of others. Nothing for oneself or a non-member.
#[cfg(feature = "sdk")]
fn member_rights(
    pl: &matrix_sdk::ruma::events::room::power_levels::RoomPowerLevels,
    me: &matrix_sdk::ruma::UserId,
    target: &matrix_sdk::ruma::UserId,
    joined: bool,
) -> (MemberRights, bool) {
    use matrix_sdk::ruma::{Int, events::room::power_levels::UserPowerLevel};
    let (mine, theirs) = (pl.for_user(me), pl.for_user(target));
    let (role, creator) = role_of(theirs);
    let level = match theirs {
        UserPowerLevel::Int(i) => Some(i64::from(i)),
        _ => None,
    };
    if !joined || me == target {
        return (MemberRights { role, creator, level, ..Default::default() }, false);
    }
    let levels = if pl.user_can_change_user_power_level(me, target) {
        POWER_LEVELS
            .into_iter()
            .filter(|l| {
                let l = UserPowerLevel::Int(Int::from(*l as i32));
                l <= mine && l != theirs
            })
            .collect()
    } else {
        Vec::new()
    };
    let rights = MemberRights {
        role,
        creator,
        level,
        can_change_role: !levels.is_empty(),
        kick: pl.user_can_kick_user(me, target),
        ban: pl.user_can_ban_user(me, target),
        levels,
        recent: Vec::new(),
        read_receipt: None,
    };
    (rights, pl.user_can_redact_event_of_other(me))
}

#[cfg(feature = "sdk")]
async fn moderation_room(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    scope: &RoomScope,
    user_id: &str,
) -> Result<(matrix_sdk::Room, matrix_sdk::ruma::OwnedUserId), OperationError> {
    if scope.account_id != account {
        return Err(OperationError::WrongScope);
    }
    let target = matrix_sdk::ruma::UserId::parse(user_id.trim()).map_err(|_| OperationError::InvalidInput)?;
    let id = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).map_err(|_| OperationError::WrongScope)?;
    let room = client
        .get_room(&id)
        .filter(|r| r.state() == matrix_sdk::RoomState::Joined)
        .ok_or(OperationError::Unavailable)?;
    Ok((room, target))
}

/// The event to jump to for «Last read»: the SDK's receipt when a message row can show it, else (join/state row, or none) the server's.
/// shortcut: a server receipt is taken as is, even on a non-message event; upgrade by checking it once paged in.
#[cfg(feature = "sdk")]
async fn resolve_read_receipt<F: std::future::Future<Output = Option<matrix_sdk::ruma::OwnedEventId>>>(
    sdk: Option<(matrix_sdk::ruma::OwnedEventId, bool)>,
    ask_server: impl FnOnce() -> F,
) -> Option<matrix_sdk::ruma::OwnedEventId> {
    match sdk {
        Some((id, true)) => Some(id),
        _ => ask_server().await,
    }
}

/// The user's newest unthreaded `m.read` receipt in an `m.receipt` event.
#[cfg(feature = "sdk")]
fn latest_read_in(content: &matrix_sdk::ruma::events::receipt::ReceiptEventContent, user: &matrix_sdk::ruma::UserId) -> Option<matrix_sdk::ruma::OwnedEventId> {
    use matrix_sdk::ruma::events::receipt::{ReceiptThread, ReceiptType};
    content
        .iter()
        .filter_map(|(event, by_type)| {
            let r = by_type.get(&ReceiptType::Read)?.get(user)?;
            matches!(r.thread, ReceiptThread::Unthreaded | ReceiptThread::Main).then(|| (r.ts, event))
        })
        .max_by_key(|(ts, _)| *ts)
        .map(|(_, event)| event.clone())
}

/// One `/sync` limited to this room's `m.receipt` ephemeral events (the SDK only knows the receipts sliding sync sent for the timeline window;
/// it has no API that asks the server). Any failure or timeout is `None`: the caller then behaves as without a receipt.
#[cfg(feature = "sdk")]
async fn server_read_receipt(client: &matrix_sdk::Client, room: &matrix_sdk::Room, user: &matrix_sdk::ruma::UserId) -> Option<matrix_sdk::ruma::OwnedEventId> {
    use matrix_sdk::ruma::{
        api::client::{filter::FilterDefinition, sync::sync_events::v3::{Filter, Request}},
        events::AnySyncEphemeralRoomEvent,
    };
    let filter: FilterDefinition = serde_json::from_value(serde_json::json!({
        "presence": {"types": []}, "account_data": {"types": []},
        "room": {"rooms": [room.room_id()], "timeline": {"limit": 0}, "state": {"types": []}, "account_data": {"types": []}, "ephemeral": {"types": ["m.receipt"]}}
    }))
    .ok()?;
    let mut request = Request::new();
    request.filter = Some(Filter::FilterDefinition(filter));
    request.timeout = Some(std::time::Duration::ZERO);
    let response = tokio::time::timeout(std::time::Duration::from_secs(3), client.send(request).with_request_config(matrix_sdk::config::RequestConfig::new().disable_retry())).await.ok()?.ok()?;
    response.rooms.join.get(room.room_id())?.ephemeral.events.iter().filter_map(|e| match e.deserialize().ok()? {
        AnySyncEphemeralRoomEvent::Receipt(r) => latest_read_in(&r.content, user),
        _ => None,
    }).next_back()
}

/// One SDK fetch (`Room::event`, bounded) of an event of a joined room of this account. `None`: it is not there or cannot
/// be read; `Some` carries the thread root it replies in, if any (`m.relates_to` is readable on encrypted events too).
#[cfg(feature = "sdk")]
pub(crate) async fn event_exists(client: &matrix_sdk::Client, account: matrix_domain::AccountId, scope: &RoomScope, event_id: &str) -> Option<(Option<String>, Option<Option<String>>)> {
    use matrix_sdk::ruma::{EventId, RoomId};
    let (room_id, event_id) = (RoomId::parse(scope.room_id.as_str()).ok()?, EventId::parse(event_id).ok()?);
    let room = client.get_room(&room_id).filter(|_| scope.account_id == account)?;
    let event = tokio::time::timeout(std::time::Duration::from_secs(20), room.event(&event_id, None)).await.ok()?.ok()?;
    let content = event.raw().get_field::<serde_json::Value>("content").ok().flatten().unwrap_or_default();
    let kind = event.raw().get_field::<String>("type").ok().flatten().unwrap_or_default();
    Some((thread_root_of(&content), shown_instead(&kind, &content)))
}

/// `None`: the event is a row of the timeline. Else it never will be (edit, reaction, decline, call membership…) and
/// jumping to it would wait for nothing: the row it is about, or `Some(None)` for just the room.
#[cfg(feature = "sdk")]
fn shown_instead(kind: &str, content: &serde_json::Value) -> Option<Option<String>> {
    let row = matches!(kind, "m.room.message" | "m.room.encrypted" | "m.sticker" | "m.poll.start" | "org.matrix.msc3381.poll.start"
        | "m.rtc.notification" | "org.matrix.msc4075.rtc.notification"
        | "m.room.member" | "m.room.create" | "m.room.name" | "m.room.topic" | "m.room.avatar" | "org.matrix.msc3672.beacon_info");
    let relation = &content["m.relates_to"];
    let edit = relation["rel_type"] == "m.replace";
    (!row || edit).then(|| {
        let about = edit || relation["rel_type"] == "m.annotation" || relation["rel_type"] == "m.reference";
        relation["event_id"].as_str().filter(|_| about).map(str::to_owned)
    })
}

#[cfg(all(test, feature = "sdk"))]
#[test]
fn an_event_that_is_not_a_row_points_at_the_one_it_is_about() {
    let related = |kind: &str| serde_json::json!({"m.relates_to": {"rel_type": kind, "event_id": "$a"}});
    let none = serde_json::json!({});
    assert_eq!(shown_instead("org.matrix.msc4075.rtc.notification", &none), None);
    assert_eq!(shown_instead("m.room.message", &related("m.thread")), None);
    assert_eq!(shown_instead("m.room.message", &related("m.replace")), Some(Some("$a".to_owned())));
    assert_eq!(shown_instead("m.reaction", &related("m.annotation")), Some(Some("$a".to_owned())));
    assert_eq!(shown_instead("org.matrix.msc4310.rtc.decline", &related("m.reference")), Some(Some("$a".to_owned())));
    assert_eq!(shown_instead("m.rtc.member", &none), Some(None));
}

#[cfg(feature = "sdk")]
fn thread_root_of(content: &serde_json::Value) -> Option<String> {
    let relation = &content["m.relates_to"];
    relation["event_id"].as_str().filter(|_| relation["rel_type"] == "m.thread").map(str::to_owned)
}

#[cfg(all(test, feature = "sdk"))]
#[test]
fn thread_root_is_read_only_from_a_thread_relation() {
    let relation = |kind: &str| serde_json::json!({"m.relates_to": {"rel_type": kind, "event_id": "$root"}});
    assert_eq!(thread_root_of(&relation("m.thread")).as_deref(), Some("$root"));
    assert_eq!(thread_root_of(&relation("m.replace")), None);
    assert_eq!(thread_root_of(&serde_json::json!({"body": "x"})), None);
}

#[cfg(feature = "sdk")]
pub(crate) async fn load_member_rights(
    client: &matrix_sdk::Client,
    timelines: &crate::room_sync::Timelines,
    account: matrix_domain::AccountId,
    scope: &RoomScope,
    user_id: &str,
) -> Result<MemberRights, OperationError> {
    use matrix_sdk_ui::timeline::{MsgLikeKind, TimelineItemContent};
    let (room, target) = moderation_room(client, account, scope, user_id).await?;
    let me = client.user_id().ok_or(OperationError::Unavailable)?;
    tokio::time::timeout(WAIT, async {
        let pl = room.power_levels().await.map_err(|_| OperationError::Unavailable)?;
        let joined = room
            .get_member(&target)
            .await
            .ok()
            .flatten()
            .is_some_and(|m| matches!(m.membership(), matrix_sdk::ruma::events::room::member::MembershipState::Join));
        let (mut rights, redact) = member_rights(&pl, me, &target, joined);
        if joined && me != target {
            let timeline = timelines.get(&room).await.map_err(|_| OperationError::Unavailable)?;
            // A jump onto an event the history has not loaded opens its own view; but a receipt on a non-message row (the user's join event is their only
            // receipt when sliding sync sent none for an older message) draws nothing to land on: then ask the server for the real one.
            let sdk = match timeline.latest_user_read_receipt(&target).await {
                Some((id, _)) => Some(match timeline.item_by_event_id(&id).await {
                    Some(item) => (id, matches!(item.content(), TimelineItemContent::MsgLike(_))),
                    None => (id, true),
                }),
                None => None,
            };
            rights.read_receipt = resolve_read_receipt(sdk, || server_read_receipt(client, &room, &target)).await.map(|id| id.to_string());
            if redact {
                // shortcut: only messages the timeline has loaded count as «recent»; upgrade by paginating if wanted.
                rights.recent = timeline
                    .items()
                    .await
                    .iter()
                    .filter_map(|i| i.as_event())
                    .filter(|e| e.sender() == target && matches!(e.content(), TimelineItemContent::MsgLike(m) if !matches!(m.kind, MsgLikeKind::Redacted))) // real messages only: membership/profile/state events must never be redacted
                    .filter_map(|e| e.event_id().map(ToString::to_string))
                    .collect();
            }
        }
        Ok(rights)
    })
    .await
    .map_err(|_| OperationError::Transport)?
}

#[cfg(feature = "sdk")]
fn reason(r: Option<&String>) -> Option<&str> {
    r.map(|r| r.trim()).filter(|r| !r.is_empty())
}

/// Members with membership `ban` in the room or space, each with the reason of its ban event.
#[cfg(feature = "sdk")]
pub async fn banned_members(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    scope: &RoomScope,
) -> Result<Vec<BannedMember>, OperationError> {
    let id = room_id_of(account, scope)?;
    let room = client.get_room(&id).filter(|r| r.state() == matrix_sdk::RoomState::Joined).ok_or(OperationError::Unavailable)?;
    let members = tokio::time::timeout(WAIT, room.members(matrix_sdk::RoomMemberships::BAN))
        .await
        .map_err(|_| OperationError::Transport)?
        .map_err(|e| classify(&e))?;
    Ok(members
        .iter()
        .map(|m| BannedMember {
            user_id: m.user_id().to_string(),
            name: m.display_name().filter(|n| !n.is_empty()).unwrap_or(m.user_id().as_str()).to_string(),
            avatar: m.avatar_url().map(|u| u.to_string()).filter(|u| !u.is_empty()),
            reason: m.event().reason().map(str::trim).filter(|r| !r.is_empty()).map(str::to_string),
        })
        .collect())
}

/// Invite/kick/ban rights of the current user in the room or space, from its power levels.
#[cfg(feature = "sdk")]
pub async fn member_permissions(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    scope: &RoomScope,
) -> Result<MemberPermissions, OperationError> {
    let id = room_id_of(account, scope)?;
    let me = client.user_id().ok_or(OperationError::Unavailable)?;
    let room = client.get_room(&id).filter(|r| r.state() == matrix_sdk::RoomState::Joined).ok_or(OperationError::Unavailable)?;
    let pl = room.power_levels().await.map_err(|_| OperationError::Unavailable)?;
    Ok(MemberPermissions { can_invite: pl.user_can_invite(me), can_kick: pl.user_can_kick(me), can_ban: pl.user_can_ban(me) })
}

/// Re-checks the rights at the moment of the action (the levels may have changed since the panel loaded),
/// then runs it through the SDK. Redaction deletes exactly the events given, nothing else.
#[cfg(feature = "sdk")]
pub(crate) async fn moderate(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    scope: &RoomScope,
    user_id: &str,
    action: &Moderation,
) -> Result<(), OperationError> {
    let (room, target) = moderation_room(client, account, scope, user_id).await?;
    let me = client.user_id().ok_or(OperationError::Unavailable)?;
    let pl = room.power_levels().await.map_err(|_| OperationError::Unavailable)?;
    let (rights, redact) = member_rights(&pl, me, &target, true);
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        match action {
            Moderation::Kick if rights.kick => room.kick_user(&target, None).await.map_err(|e| classify(&e)),
            Moderation::KickWith(r) if rights.kick => room.kick_user(&target, reason(Some(r))).await.map_err(|e| classify(&e)),
            Moderation::Ban if rights.ban => room.ban_user(&target, None).await.map_err(|e| classify(&e)),
            Moderation::BanWith(r) if rights.ban => room.ban_user(&target, reason(Some(r))).await.map_err(|e| classify(&e)),
            Moderation::Unban(r) if pl.user_can_unban_user(me, &target) => room.unban_user(&target, reason(r.as_ref())).await.map_err(|e| classify(&e)),
            Moderation::Decline(r) if rights.kick => {
                // Another moderator may have accepted meanwhile: kicking then would remove a member who just joined.
                let member = room.get_member_no_sync(&target).await.map_err(|e| classify(&e))?;
                if !crate::knock_requests::still_knocking(member.as_ref().map(|m| m.membership())) {
                    return Err(OperationError::Unavailable);
                }
                room.kick_user(&target, reason(Some(r))).await.map_err(|e| classify(&e))
            }
            Moderation::Invite if pl.user_can_invite(me) => room.invite_user_by_id(&target).await.map_err(|e| classify(&e)),
            Moderation::SetPower(l) if rights.levels.contains(l) => room
                .update_power_levels(vec![(&*target, matrix_sdk::ruma::Int::from(*l as i32))])
                .await
                .map(drop)
                .map_err(|e| classify(&e)),
            Moderation::RedactMessages(ids) if redact && me != target => {
                for id in ids {
                    let id = matrix_sdk::ruma::EventId::parse(id).map_err(|_| OperationError::InvalidInput)?;
                    room.redact(&id, None, None).await.map_err(|e| classify(&e.into()))?;
                }
                Ok(())
            }
            _ => Err(OperationError::Forbidden),
        }
    })
    .await
    .map_err(|_| OperationError::Transport)?
}

#[cfg(feature = "sdk")]
#[derive(Default)]
pub(crate) struct OperationJournal {
    /// Request, its confirmed event, and the transaction ID the SDK send queue gave a redaction.
    requests: Vec<(
        OperationRequest,
        Option<EventId>,
        Option<matrix_sdk::ruma::OwnedTransactionId>,
    )>,
}

#[cfg(feature = "sdk")]
pub(crate) async fn perform(
    client: &matrix_sdk::Client,
    timelines: &crate::room_sync::Timelines,
    account: matrix_domain::AccountId,
    state: &tokio::sync::Mutex<OperationJournal>,
    request: &OperationRequest,
) -> Result<EventId, OperationError> {
    if request.scope.account_id != account {
        return Err(OperationError::WrongScope);
    }
    let mut state = state.lock().await;
    let existing = state
        .requests
        .iter()
        .position(|(original, ..)| original.transaction_id == request.transaction_id);
    let mut retry = false;
    let index = if let Some(index) = existing {
        let (original, event, _) = &state.requests[index];
        if original != request {
            return Err(OperationError::InvalidInput);
        }
        if let Some(event) = event {
            return Ok(event.clone());
        }
        retry = true;
        index
    } else {
        if request.transaction_id.as_str().is_empty()
            || matches!(&request.operation, Operation::React { key } if key.trim().is_empty() || key.len() > 32768)
        {
            return Err(OperationError::InvalidInput);
        }
        // shortcut: 128 unconfirmed-or-kept intents per session; replies and edits evict a confirmed
        // one instead of refusing. Use a durable journal before lifting this cap.
        if state.requests.len() >= 128 {
            let confirmed = state.requests.iter().position(|(_, e, _)| e.is_some());
            match (&request.operation, confirmed) {
                (Operation::Reply { .. } | Operation::Edit { .. }, Some(old)) => {
                    state.requests.remove(old);
                }
                _ => return Err(OperationError::Unavailable),
            }
        }
        state.requests.push((request.clone(), None, None));
        state.requests.len() - 1
    };
    let mut queued = state.requests[index].2.clone();
    let event = perform_uncached(client, timelines, account, request, retry, &mut queued).await;
    state.requests[index].2 = queued;
    let event = event?;
    state.requests[index].1 = Some(event.clone());
    Ok(event)
}

/// The id of the next event the send queue reports as sent that satisfies `want` (read back from
/// the server: the queue chooses its own transaction ids).
#[cfg(feature = "sdk")]
pub(crate) async fn sent_event(
    updates: &mut tokio::sync::broadcast::Receiver<matrix_sdk::send_queue::SendQueueUpdate>,
    room: &matrix_sdk::Room,
    want: impl Fn(&serde_json::Value) -> bool,
) -> Result<EventId, OperationError> {
    use matrix_sdk::send_queue::RoomSendQueueUpdate::SentEvent;
    use tokio::sync::broadcast::error::RecvError;
    tokio::time::timeout(WAIT, async {
        loop {
            let update = match updates.recv().await {
                Ok(update) => update,
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return Err(OperationError::Transport),
            };
            let SentEvent { event_id, .. } = update.update else {
                continue;
            };
            if update.room_id != room.room_id() {
                continue;
            }
            let Ok(event) = room.event(&event_id, None).await else {
                continue;
            };
            let event: serde_json::Value = serde_json::from_str(event.raw().json().get())
                .map_err(|_| OperationError::Transport)?;
            if want(&event) {
                return Ok(EventId::new(event_id.as_str()));
            }
        }
    })
    .await
    .map_err(|_| OperationError::Transport)?
}

#[cfg(feature = "sdk")]
async fn perform_uncached(
    client: &matrix_sdk::Client,
    timelines: &crate::room_sync::Timelines,
    account: matrix_domain::AccountId,
    request: &OperationRequest,
    retry: bool,
    queued: &mut Option<matrix_sdk::ruma::OwnedTransactionId>,
) -> Result<EventId, OperationError> {
    use matrix_sdk::{room::edit::EditedContent, ruma::EventId as MatrixEventId};
    let target =
        MatrixEventId::parse(request.target.as_str()).map_err(|_| OperationError::InvalidInput)?;
    if request.transaction_id.as_str().is_empty() {
        return Err(OperationError::InvalidInput);
    }
    let text = match &request.operation {
        Operation::Reply { body } | Operation::Edit { body } => Some(body),
        Operation::React { key } | Operation::Unreact { key } => Some(key),
        Operation::Redact | Operation::EndPoll | Operation::Vote { .. } => None,
    };
    if matches!(&request.operation, Operation::Vote { answers } if answers.len() > 20 || answers.iter().any(|a| a.chars().count() > 340)) {
        return Err(OperationError::InvalidInput);
    }
    if text.is_some_and(|text| text.trim().is_empty() || text.len() > 32768) {
        return Err(OperationError::InvalidInput);
    }
    let user = client.user_id().ok_or(OperationError::Unavailable)?;
    let redact = matches!(request.operation, Operation::Redact);
    let (room, timeline, mut item) =
        locate(client, timelines, account, &request.scope, &target, !redact).await?;
    // A reaction is no Timeline item: look further only for a message.
    if redact && item.is_none() && !is_reaction(&room, &target).await {
        item = locate(client, timelines, account, &request.scope, &target, true)
            .await?
            .2;
        if item.is_none() {
            return Err(OperationError::Unavailable);
        }
    }
    let relation = |e: &serde_json::Value| e["content"]["m.relates_to"].clone();
    match &request.operation {
        Operation::Redact => {
            let Some(item) = item else {
                return redact_reaction(&room, user, request, retry).await;
            };
            // The SDK has no permission check: power levels stay ours.
            let levels = room
                .power_levels()
                .await
                .map_err(|_| OperationError::Unavailable)?;
            let allowed = if item.is_own() {
                levels.user_can_redact_own_event(user)
            } else {
                levels.user_can_redact_event_of_other(user)
            };
            if !allowed {
                return Err(OperationError::Forbidden);
            }
            // An uncertain retry never queues a second redaction: it only looks for the first.
            if !retry {
                use matrix_sdk::send_queue::{
                    LocalEcho, LocalEchoContent, RoomSendQueueUpdate::NewLocalEvent,
                };
                let mut updates = client.send_queue().subscribe();
                timeline
                    .redact(&item.identifier(), None)
                    .await
                    .map_err(|_| OperationError::Transport)?;
                // The SDK picks the transaction ID of the queued redaction; it is the proof later.
                while let Ok(update) = updates.try_recv() {
                    if let NewLocalEvent(LocalEcho {
                        transaction_id,
                        content: LocalEchoContent::Redaction { redacts, .. },
                    }) = update.update
                        && redacts == target
                    {
                        *queued = Some(transaction_id);
                    }
                }
            }
            // Only a retry needs the proof: the first attempt queued this very redaction. A server
            // that omits `unsigned.transaction_id` never confirms a retry (it stays Transport).
            let proof = queued.as_ref().filter(|_| retry).map(|t| t.as_str());
            tokio::time::timeout(WAIT, async {
                loop {
                    if let Ok(id) = redaction_of(&room, user, &target, proof).await {
                        return id;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                }
            })
            .await
            .map_err(|_| OperationError::Transport)
        }
        Operation::React { key } => {
            let item = item.ok_or(OperationError::Unavailable)?;
            let reacted = item.reactions().get(key.as_str()).is_some_and(|by| by.contains_key(user));
            if retry {
                // The SDK shows no event ID for a reaction it already confirmed.
                if let Ok(id) = own_reaction(&room, user, &target, key).await {
                    return Ok(id);
                }
            } else if reacted {
                return Err(OperationError::InvalidInput);
            }
            let mut updates = client.send_queue().subscribe();
            let id = item.identifier();
            // One reaction per user: the SDK takes back every other of ours first (the new one replaces it).
            let others: Vec<String> = item
                .reactions()
                .iter()
                .filter(|(k, by)| k.as_str() != key && by.contains_key(user))
                .map(|(k, _)| k.clone())
                .collect();
            for other in others {
                timeline.toggle_reaction(&id, &other).await.map_err(|_| OperationError::Transport)?;
            }
            let added = timeline
                .toggle_reaction(&id, key)
                .await
                .map_err(|_| OperationError::Transport)?;
            // `false`: it removed a queued echo of the first attempt; add it again.
            if !added {
                timeline
                    .toggle_reaction(&id, key)
                    .await
                    .map_err(|_| OperationError::Transport)?;
            }
            sent_event(&mut updates, &room, |e| {
                let r = relation(e);
                e["type"] == "m.reaction"
                    && r["rel_type"] == "m.annotation"
                    && r["event_id"].as_str() == Some(target.as_str())
                    && r["key"].as_str() == Some(key.as_str())
            })
            .await
        }
        Operation::Unreact { key } => {
            // On a retry the reaction may already be gone: then only the redaction (our txn as proof) tells.
            let reaction = match own_reaction(&room, user, &target, key).await {
                Ok(id) => id,
                Err(_) if retry => return Err(OperationError::Transport),
                Err(e) => return Err(e),
            };
            let request = OperationRequest { target: reaction, operation: Operation::Redact, ..request.clone() };
            redact_reaction(&room, user, &request, retry).await
        }
        Operation::Edit { body } => {
            let item = item.ok_or(OperationError::Unavailable)?;
            if item.content().as_message().is_none() {
                return Err(OperationError::Unavailable);
            }
            if !item.is_own() {
                return Err(OperationError::Forbidden);
            }
            if !item.is_editable() {
                return Err(OperationError::Unavailable);
            }
            let mut updates = client.send_queue().subscribe();
            let content = crate::sending::markdown_content(body, &[]);
            timeline
                .edit(
                    &item.identifier(),
                    EditedContent::RoomMessage(content.into()),
                )
                .await
                .map_err(|_| OperationError::Transport)?;
            sent_event(&mut updates, &room, |e| {
                let r = relation(e);
                r["rel_type"] == "m.replace" && r["event_id"].as_str() == Some(target.as_str())
            })
            .await
        }
        Operation::Vote { .. } | Operation::EndPoll => {
            use matrix_sdk::ruma::events::poll::{unstable_end::UnstablePollEndEventContent, unstable_response::UnstablePollResponseEventContent};
            let item = item.ok_or(OperationError::Unavailable)?;
            if item.content().as_poll().is_none() {
                return Err(OperationError::Unavailable);
            }
            let ending = matches!(request.operation, Operation::EndPoll);
            if ending && !item.is_own() {
                return Err(OperationError::Forbidden);
            }
            let mut updates = client.send_queue().subscribe();
            let kind = if let Operation::Vote { answers } = &request.operation {
                timeline
                    .send(UnstablePollResponseEventContent::new(answers.clone(), target.clone()).into())
                    .await
            } else {
                timeline
                    .send(UnstablePollEndEventContent::new("Sondaggio chiuso", target.clone()).into())
                    .await
            };
            kind.map_err(|_| OperationError::Transport)?;
            let wanted = if ending { "org.matrix.msc3381.poll.end" } else { "org.matrix.msc3381.poll.response" };
            sent_event(&mut updates, &room, |e| {
                e["type"] == wanted && relation(e)["event_id"].as_str() == Some(target.as_str())
            })
            .await
        }
        Operation::Reply { body } => {
            if item.is_none() {
                return Err(OperationError::Unavailable);
            }
            let mut updates = client.send_queue().subscribe();
            let content = crate::sending::markdown_content(body, &[]);
            timeline
                .send_reply(content.into(), target.clone())
                .await
                .map_err(|_| OperationError::Transport)?;
            sent_event(&mut updates, &room, |e| {
                relation(e)["m.in_reply_to"]["event_id"].as_str() == Some(target.as_str())
            })
            .await
        }
    }
}

#[cfg(feature = "sdk")]
async fn is_reaction(room: &matrix_sdk::Room, id: &matrix_sdk::ruma::EventId) -> bool {
    let Ok(Ok(event)) = tokio::time::timeout(WAIT, room.event(id, None)).await else {
        return false;
    };
    serde_json::from_str::<serde_json::Value>(event.raw().json().get())
        .is_ok_and(|event| event["type"] == "m.reaction")
}

/// A reaction is not a Timeline item, so the SDK cannot address it by event ID: removing one by
/// its ID stays a plain redaction with our transaction ID, recoverable with that ID as proof.
#[cfg(feature = "sdk")]
async fn redact_reaction(
    room: &matrix_sdk::Room,
    user: &matrix_sdk::ruma::UserId,
    request: &OperationRequest,
    retry: bool,
) -> Result<EventId, OperationError> {
    let target = matrix_sdk::ruma::EventId::parse(request.target.as_str())
        .map_err(|_| OperationError::InvalidInput)?;
    if retry {
        return redaction_of(room, user, &target, Some(request.transaction_id.as_str())).await;
    }
    let event = tokio::time::timeout(WAIT, room.event(&target, None))
        .await
        .map_err(|_| OperationError::Transport)?
        .map_err(|_| OperationError::Unavailable)?;
    let event: serde_json::Value =
        serde_json::from_str(event.raw().json().get()).map_err(|_| OperationError::Unavailable)?;
    if event["type"] != "m.reaction" {
        return Err(OperationError::Unavailable);
    }
    let response = tokio::time::timeout(
        WAIT,
        room.redact(&target, None, Some(request.transaction_id.as_str().into())),
    )
    .await
    .map_err(|_| OperationError::Transport)?
    .map_err(|error| {
        if matches!(
            error.client_api_error_kind(),
            Some(matrix_sdk::ruma::api::error::ErrorKind::Forbidden)
        ) {
            OperationError::Forbidden
        } else {
            OperationError::Transport
        }
    })?;
    Ok(EventId::new(response.event_id.as_str()))
}

/// The redaction of `target` as stored by the server, if this user made it. With `transaction`,
/// only the one sent with that transaction ID counts. A deleted row alone is no proof.
#[cfg(feature = "sdk")]
async fn redaction_of(
    room: &matrix_sdk::Room,
    user: &matrix_sdk::ruma::UserId,
    target: &matrix_sdk::ruma::EventId,
    transaction: Option<&str>,
) -> Result<EventId, OperationError> {
    use matrix_sdk::ruma::EventId as MatrixEventId;
    tokio::time::timeout(WAIT, async {
        let original = room
            .event(target, None)
            .await
            .map_err(|_| OperationError::Transport)?;
        let original: serde_json::Value = serde_json::from_str(original.raw().json().get())
            .map_err(|_| OperationError::Transport)?;
        let id = original["unsigned"]["redacted_because"]["event_id"]
            .as_str()
            .ok_or(OperationError::Transport)?;
        let id = MatrixEventId::parse(id).map_err(|_| OperationError::Transport)?;
        let event = room
            .event(&id, None)
            .await
            .map_err(|_| OperationError::Transport)?;
        let event: serde_json::Value = serde_json::from_str(event.raw().json().get())
            .map_err(|_| OperationError::Transport)?;
        let redacts = event["content"].get("redacts").unwrap_or(&event["redacts"]);
        if original["event_id"].as_str() != Some(target.as_str())
            || event["event_id"].as_str() != Some(id.as_str())
            || event["type"] != "m.room.redaction"
            || event["sender"].as_str() != Some(user.as_str())
            || event["room_id"]
                .as_str()
                .is_some_and(|id| id != room.room_id().as_str())
            || redacts.as_str() != Some(target.as_str())
            || transaction.is_some_and(|t| event["unsigned"]["transaction_id"].as_str() != Some(t))
        {
            return Err(OperationError::Transport);
        }
        Ok(EventId::new(id.as_str()))
    })
    .await
    .map_err(|_| OperationError::Transport)?
}

/// The user's own reaction `key` on `target` as stored by the server (the SDK shows no event ID for
/// one it already confirmed).
#[cfg(feature = "sdk")]
async fn own_reaction(
    room: &matrix_sdk::Room,
    user: &matrix_sdk::ruma::UserId,
    target: &matrix_sdk::ruma::EventId,
    key: &str,
) -> Result<EventId, OperationError> {
    use matrix_sdk::{
        room::{IncludeRelations, RelationsOptions},
        ruma::events::relation::RelationType,
    };
    tokio::time::timeout(WAIT, async {
        let mut from = None;
        // shortcut: 20 pages of 25 annotations, then the reaction counts as not found.
        for _ in 0..20 {
            let page = room
                .relations(
                    target.to_owned(),
                    RelationsOptions {
                        from,
                        limit: Some(25u32.into()),
                        include_relations: IncludeRelations::RelationsOfType(
                            RelationType::Annotation,
                        ),
                        ..Default::default()
                    },
                )
                .await
                .map_err(|_| OperationError::Transport)?;
            for event in page.chunk {
                let value: serde_json::Value = serde_json::from_str(event.raw().json().get())
                    .map_err(|_| OperationError::Transport)?;
                if value["sender"].as_str() == Some(user.as_str())
                    && value["type"] == "m.reaction"
                    && value["content"]["m.relates_to"]["key"].as_str() == Some(key)
                    && let Some(id) = value["event_id"].as_str()
                {
                    return Ok(EventId::new(id));
                }
            }
            from = page.next_batch_token;
            if from.is_none() {
                break;
            }
        }
        Err(OperationError::Transport)
    })
    .await
    .map_err(|_| OperationError::Transport)?
}
#[cfg(all(test, feature = "sdk"))]
mod tests {

    #[cfg(feature = "sdk")]
    fn api_error(status: u16, kind: Option<matrix_sdk::ruma::api::error::ErrorKind>) -> matrix_sdk::Error {
        use matrix_sdk::ruma::api::error::{Error, ErrorBody, FromHttpResponseError, StandardErrorBody};
        let body = match kind {
            Some(kind) => ErrorBody::Standard(StandardErrorBody::new(kind, "no".into())),
            None => ErrorBody::Json(serde_json::json!({})),
        };
        let status = matrix_sdk::reqwest::StatusCode::from_u16(status).unwrap();
        let error = Error::new(status, body);
        matrix_sdk::Error::Http(Box::new(matrix_sdk::HttpError::Api(Box::new(FromHttpResponseError::Server(matrix_sdk::ruma::api::client::uiaa::UiaaResponse::MatrixError(error))))))
    }
    #[cfg(feature = "sdk")]
    #[tokio::test]
    async fn last_read_asks_the_server_when_the_sdk_receipt_is_on_a_join_row() {
        use matrix_sdk::ruma::{event_id, OwnedEventId};
        let join: OwnedEventId = event_id!("$join").to_owned();
        let msg: OwnedEventId = event_id!("$m100").to_owned();
        let server = || async { Some(event_id!("$server").to_owned()) };
        assert_eq!(resolve_read_receipt(Some((join.clone(), false)), server).await, Some(event_id!("$server").to_owned()));
        assert_eq!(resolve_read_receipt(None, server).await, Some(event_id!("$server").to_owned()));
        assert_eq!(resolve_read_receipt(Some((msg.clone(), true)), || async { panic!("must not ask") }).await, Some(msg));
        assert_eq!(resolve_read_receipt(Some((join, false)), || async { None }).await, None, "server failing: no button");
    }
    #[cfg(feature = "sdk")]
    #[test]
    fn the_server_receipt_is_the_newest_unthreaded_read_of_that_user() {
        use matrix_sdk::ruma::{events::receipt::ReceiptEventContent, user_id};
        let content: ReceiptEventContent = serde_json::from_value(serde_json::json!({
            "$old": {"m.read": {"@carla:x": {"ts": 1}}},
            "$m100": {"m.read": {"@carla:x": {"ts": 5}, "@bob:x": {"ts": 9}}},
            "$thr": {"m.read": {"@carla:x": {"ts": 8, "thread_id": "$root"}}},
            "$priv": {"m.read.private": {"@carla:x": {"ts": 7}}}
        }))
        .unwrap();
        assert_eq!(latest_read_in(&content, user_id!("@carla:x")).as_deref().map(|e| e.as_str()), Some("$m100"));
        assert_eq!(latest_read_in(&content, user_id!("@nobody:x")), None);
    }
    #[test]
    fn report_reason_is_optional() {
        assert_eq!(report_reason(""), None);
        assert_eq!(report_reason("  \n "), None);
        assert_eq!(report_reason("  spam "), Some("spam".into()));
    }
    #[test]
    fn a_room_report_without_a_reason_is_rejected() {
        assert_eq!(room_report_reason(""), Err(OperationError::InvalidInput));
        assert_eq!(room_report_reason("  \n"), Err(OperationError::InvalidInput));
        assert_eq!(room_report_reason(" spam "), Ok("spam".into()));
    }
    #[test]
    fn a_sent_room_report_is_ok_and_an_unsupported_endpoint_says_so() {
        assert_eq!(report_outcome(Ok(()), None), Ok(true));
        let failed = report_outcome(Err(OperationError::Unavailable), None);
        assert_eq!(failed.map_err(report_error_line), Err("Reporting is not supported by this server"));
    }
    #[test]
    fn report_outcome_ignores_only_after_a_sent_report() {
        use OperationError::*;
        assert_eq!(report_outcome(Ok(()), None), Ok(true));
        assert_eq!(report_outcome(Ok(()), Some(Ok(()))), Ok(true));
        assert_eq!(report_outcome(Ok(()), Some(Err(Transport))), Ok(false), "sent, sender not ignored");
        assert_eq!(report_outcome(Err(Unavailable), None), Err(Unavailable));
    }
    #[test]
    fn report_errors_have_a_clear_line() {
        assert_eq!(report_error_line(OperationError::Unavailable), "Reporting is not supported by this server");
        assert_eq!(report_error_line(OperationError::Forbidden), "Not allowed by the server");
        assert_eq!(report_error_line(OperationError::Transport), "Operation failed, try again");
    }
    #[cfg(feature = "sdk")]
    #[test]
    fn a_server_without_the_report_endpoint_is_unavailable() {
        assert_eq!(classify(&api_error(404, Some(ErrorKind::Unrecognized))), OperationError::Unavailable);
        assert_eq!(classify(&api_error(502, None)), OperationError::Transport);
    }
    #[cfg(feature = "sdk")]
    #[test]
    fn a_report_of_an_unknown_event_is_not_found_but_other_404s_keep_their_meaning() {
        let (missing, absent) = (api_error(404, Some(ErrorKind::NotFound)), api_error(404, Some(ErrorKind::Unrecognized)));
        assert_eq!(classify_report(&missing), OperationError::NotFound);
        assert_eq!(classify_report(&absent), OperationError::Unavailable);
        assert_eq!(classify_report(&api_error(403, Some(ErrorKind::Forbidden))), OperationError::Forbidden);
        assert_eq!(classify(&missing), OperationError::Unavailable, "other operations are unchanged");
        assert_eq!(report_error_line(OperationError::NotFound), "Not found on this server");
    }
    #[cfg(feature = "sdk")]
    #[test]
    fn space_errors_keep_forbidden_apart_from_the_network() {
        use matrix_sdk_ui::spaces::Error as E;
        let forbidden = api_error(403, Some(ErrorKind::Forbidden));
        assert_eq!(classify_space(&E::UpdateRelationship(forbidden)), OperationError::Forbidden);
        assert_eq!(classify_space(&E::UpdateRelationship(api_error(502, None))), OperationError::Transport);
        assert_eq!(classify_space(&E::RoomNotFound(matrix_sdk::ruma::owned_room_id!("!a:b.c"))), OperationError::Unavailable);
        assert_eq!(classify_space(&E::UserIdNotFound), OperationError::Transport);
        assert_eq!(space_error_line(OperationError::Forbidden), "Not allowed by the server");
        assert!(!space_error_line(OperationError::Transport).contains('\n'));
    }
    #[cfg(feature = "sdk")]
    #[tokio::test(start_paused = true)]
    async fn space_write_times_out_and_tolerates_a_missing_parent_link() {
        use matrix_sdk_ui::spaces::Error as E;
        let slow = space_write(std::future::pending());
        assert_eq!(slow.await, Err(OperationError::Transport));
        assert_eq!(space_write(async { Err(E::UpdateInverseRelationship(api_error(403, Some(ErrorKind::Forbidden)))) }).await, Ok(()));
        assert_eq!(
            space_write(async { Err(E::UpdateRelationship(api_error(403, Some(ErrorKind::Forbidden)))) }).await,
            Err(OperationError::Forbidden)
        );
    }

    #[cfg(feature = "sdk")]
    #[test]
    fn blank_reason_counts_as_none() {
        assert_eq!(reason(None), None);
        assert_eq!(reason(Some(&"  ".to_string())), None);
        assert_eq!(reason(Some(&" spam ".to_string())), Some("spam"));
    }

    #[test]
    fn space_request_is_an_unencrypted_private_m_space() {
        use matrix_sdk::ruma::{api::client::room::{Visibility, create_room::v3::RoomPreset}, room::RoomType};
        for (public, preset) in [(false, RoomPreset::PrivateChat), (true, RoomPreset::PublicChat)] {
            let r = space_request("Casa", Some(" tema "), public);
            assert_eq!(r.creation_content.unwrap().deserialize().unwrap().room_type, Some(RoomType::Space));
            assert_eq!(r.preset, Some(preset));
            // Public is only requested after creation.
            assert_eq!(r.visibility, Visibility::Private);
            assert!(r.initial_state.is_empty());
            assert_eq!(r.topic.as_deref(), Some("tema"));
        }
    }

    #[test]
    fn partial_space_outcomes_are_distinct_one_line_notices() {
        assert_eq!(SpaceNotice::NotPublished.line(), "Spazio creato, non pubblicato nella directory");
        assert_ne!(SpaceNotice::AvatarFailed(OperationError::Transport), SpaceNotice::NotPublished);
        assert!(!SpaceNotice::AvatarFailed(OperationError::Forbidden).line().contains('\n'));
    }
    #[cfg(feature = "sdk")]
    #[test]
    fn only_a_join_content_counts_as_still_joined() {
        use super::content_is_join;
        assert!(content_is_join(r#"{"membership":"join"}"#));
        assert!(!content_is_join(r#"{"membership":"leave"}"#));
        assert!(!content_is_join("not json"));
    }

    use super::*;

    fn levels(users: &[(&str, i32)]) -> matrix_sdk::ruma::events::room::power_levels::RoomPowerLevels {
        use matrix_sdk::ruma::{Int, events::room::power_levels::*, room_version_rules::AuthorizationRules};
        let rules = AuthorizationRules::V10;
        let mut c = RoomPowerLevelsEventContent::new(&rules);
        for (u, l) in users {
            c.users.insert(matrix_sdk::ruma::UserId::parse(*u).unwrap(), Int::from(*l));
        }
        RoomPowerLevels::new(c.into(), &rules, [])
    }

    #[test]
    fn moderator_rights_stop_at_own_level_and_at_peers() {
        let id = |s| matrix_sdk::ruma::UserId::parse(s).unwrap();
        let pl = levels(&[("@mod:x", 50), ("@mod2:x", 50), ("@admin:x", 100)]);
        let rights = |me, who, joined| member_rights(&pl, &id(me), &id(who), joined);
        // a plain user may do nothing, and deletes nothing (but still reports its real level, 0)
        assert_eq!(
            rights("@u:x", "@v:x", true),
            (MemberRights { level: Some(0), ..MemberRights::default() }, false)
        );
        // the moderator: kick/ban a plain member, offers Moderatore and no Utente (already 0), nothing above self
        let (r, redact) = rights("@mod:x", "@v:x", true);
        assert!(r.kick && r.ban && redact);
        assert_eq!(r.levels, vec![50]);
        // not over a peer or a superior, not over self, not over a non-member
        for who in ["@mod2:x", "@admin:x", "@mod:x"] {
            let (r, _) = rights("@mod:x", who, true);
            assert!(!r.kick && !r.ban, "{who}");
            assert!(r.levels.is_empty() || who == "@mod:x", "{who}");
        }
        assert_eq!(rights("@mod:x", "@v:x", false).0, MemberRights { level: Some(0), ..MemberRights::default() });
        // the admin may give every level the member does not have yet
        assert_eq!(rights("@admin:x", "@mod:x", true).0.levels, vec![0, 100]);
        // role and can_change_role for the UI: custom levels map to the nearest role below, peers/superiors are locked
        use matrix_domain::role::MemberRole::*;
        let by = |me, who| { let r = rights(me, who, true).0; (r.role, r.creator, r.can_change_role) };
        assert_eq!(by("@mod:x", "@v:x"), (Member, false, true));
        assert_eq!(by("@mod:x", "@mod2:x"), (Moderator, false, false));
        assert_eq!(by("@mod:x", "@admin:x"), (Admin, false, false));
        assert_eq!(by("@u:x", "@v:x"), (Member, false, false));
        assert_eq!(by("@admin:x", "@mod:x"), (Moderator, false, true));
        assert_eq!(rights("@admin:x", "@admin:x", true).0.role, Admin);
    }
    #[test]
    fn v12_creator_is_locked_and_admin() {
        use matrix_sdk::ruma::{UserId, events::room::power_levels::*, room_version_rules::AuthorizationRules};
        let id = |s| UserId::parse(s).unwrap();
        let rules = AuthorizationRules::V12;
        let c = RoomPowerLevelsEventContent::new(&rules);
        let pl = RoomPowerLevels::new(c.into(), &rules, [id("@c:x")]);
        let (r, _) = member_rights(&pl, &id("@c:x"), &id("@o:x"), true);
        assert!(!r.creator && r.can_change_role && r.levels == vec![50, 100]);
        let (r, _) = member_rights(&pl, &id("@o:x"), &id("@c:x"), true);
        assert!(r.creator && !r.can_change_role && r.role == matrix_domain::role::MemberRole::Admin);
    }
    #[test]
    fn upgrade_is_offered_only_to_tombstone_senders_and_only_for_an_older_version() {
        use matrix_sdk::ruma::{Int, UserId, events::{TimelineEventType, room::power_levels::*}, room_version_rules::AuthorizationRules};
        let rules = AuthorizationRules::V10;
        let mut c = RoomPowerLevelsEventContent::new(&rules);
        c.users.insert(UserId::parse("@admin:x").unwrap(), Int::from(100));
        c.events.insert(TimelineEventType::RoomTombstone, Int::from(100));
        let pl = RoomPowerLevels::new(c.into(), &rules, []);
        assert!(crate::can_upgrade(&pl, &UserId::parse("@admin:x").unwrap()));
        assert!(!crate::can_upgrade(&pl, &UserId::parse("@u:x").unwrap()));
        assert!(crate::upgrade_offered(Some("10"), Some("11")));
        assert!(crate::upgrade_offered(Some("9"), Some("12")), "numeric, not textual: 9 < 12");
        for (room, rec) in [(Some("11"), Some("11")), (Some("12"), Some("11")), (None, Some("11")), (Some("10"), None), (Some("org.x.custom"), Some("11")), (Some("10"), Some("custom"))] {
            assert!(!crate::upgrade_offered(room, rec), "{room:?} {rec:?}");
        }
        assert_eq!(upgrade_error_line(OperationError::Forbidden), "Not allowed by the server");
    }
    #[test]
    fn edit_rights_follow_the_state_event_levels() {
        use matrix_sdk::ruma::{Int, UserId, events::{TimelineEventType, room::power_levels::*}, room_version_rules::AuthorizationRules};
        let rules = AuthorizationRules::V10;
        let mut c = RoomPowerLevelsEventContent::new(&rules);
        c.users.insert(UserId::parse("@mod:x").unwrap(), Int::from(50));
        c.events.insert(TimelineEventType::RoomTopic, Int::from(0));
        c.events.insert(TimelineEventType::RoomAvatar, Int::from(100));
        let pl = RoomPowerLevels::new(c.into(), &rules, []);
        let rights = |u| crate::EditRights::from_levels(&pl, &UserId::parse(u).unwrap());
        // plain user: only what the room opened to level 0
        assert_eq!(rights("@u:x"), crate::EditRights { name: false, topic: true, avatar: false, access: false });
        // moderator (50, default for name): name and topic, not the avatar set to 100
        assert_eq!(rights("@mod:x"), crate::EditRights { name: true, topic: true, avatar: false, access: true });
        assert!(!crate::EditRights::default().any());
    }
    #[test]
    fn one_right_is_enough_and_moderation_follows_the_levels() {
        use matrix_sdk::ruma::{Int, UserId, events::{TimelineEventType, room::power_levels::*}, room_version_rules::AuthorizationRules};
        let rules = AuthorizationRules::V10;
        let mut c = RoomPowerLevelsEventContent::new(&rules);
        c.events.insert(TimelineEventType::RoomJoinRules, Int::from(0));
        c.events.insert(TimelineEventType::RoomPinnedEvents, Int::from(0));
        let pl = RoomPowerLevels::new(c.into(), &rules, []);
        let me = UserId::parse("@u:x").unwrap();
        let edit = crate::EditRights::from_levels(&pl, &me);
        assert_eq!(edit, crate::EditRights { access: true, ..Default::default() });
        assert!(edit.any());
        let moderation = crate::ModerationRights::from_levels(&pl, &me);
        assert_eq!(moderation, crate::ModerationRights { invite: true, pin: true, ..Default::default() });
        let admin = levels(&[("@u:x", 100)]);
        assert_eq!(crate::ModerationRights::from_levels(&admin, &me), crate::ModerationRights { invite: true, kick: true, ban: true, pin: true, addresses: true, roles: true });
    }

    #[test]
    fn edit_rights_by_role_with_default_levels() {
        let id = |s| matrix_sdk::ruma::UserId::parse(s).unwrap();
        let pl = levels(&[("@admin:x", 100), ("@mod:x", 50)]);
        let rights = |u| crate::EditRights::from_levels(&pl, &id(u));
        let all = crate::EditRights { name: true, topic: true, avatar: true, access: true };
        assert_eq!(rights("@admin:x"), all);
        // default room: name/topic/avatar need 50, so the moderator qualifies
        assert_eq!(rights("@mod:x"), all);
        // plain member (0): nothing, so «Modifica» stays hidden
        assert!(!rights("@u:x").any());
    }

    #[test]
    fn edit_rights_follow_promotion_and_demotion() {
        let id = matrix_sdk::ruma::UserId::parse("@u:x").unwrap();
        let rights = |pl| crate::EditRights::from_levels(&pl, &id);
        assert!(!rights(levels(&[])).any());
        assert!(rights(levels(&[("@u:x", 50)])).any(), "promoted");
        assert!(!rights(levels(&[("@u:x", 49)])).any(), "just below the threshold");
        assert!(!rights(levels(&[("@u:x", 0)])).any(), "demoted again");
    }

    #[test]
    fn edit_rights_can_be_partial() {
        use matrix_sdk::ruma::{Int, UserId, events::{TimelineEventType, room::power_levels::*}, room_version_rules::AuthorizationRules};
        let rules = AuthorizationRules::V10;
        let mut c = RoomPowerLevelsEventContent::new(&rules);
        c.users.insert(UserId::parse("@mod:x").unwrap(), Int::from(50));
        c.events.insert(TimelineEventType::RoomName, Int::from(100));
        c.events.insert(TimelineEventType::RoomTopic, Int::from(100));
        let pl = RoomPowerLevels::new(c.into(), &rules, []);
        let r = crate::EditRights::from_levels(&pl, &UserId::parse("@mod:x").unwrap());
        assert_eq!(r, crate::EditRights { name: false, topic: false, avatar: true, access: true });
        assert!(r.any(), "one field is enough to keep the entry");
    }

    #[test]
    fn full_reaction_journal_keeps_confirmed_identity_without_accepting_new_writes() {
        use matrix_domain::{AccountId, RoomId};
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let client = matrix_sdk::Client::builder()
                .homeserver_url("https://example.invalid")
                .server_versions(vec![matrix_sdk::ruma::api::MatrixVersion::V1_0])
                .build()
                .await
                .unwrap();
            let request = OperationRequest {
                scope: RoomScope {
                    account_id: AccountId::new(52),
                    room_id: RoomId::new("!room:example.invalid"),
                },
                transaction_id: TransactionId::new("0"),
                target: EventId::new("$target"),
                operation: Operation::React { key: "👍".into() },
            };
            let state = tokio::sync::Mutex::new(OperationJournal {
                requests: (0..128)
                    .map(|n| {
                        (
                            OperationRequest {
                                transaction_id: TransactionId::new(n.to_string()),
                                ..request.clone()
                            },
                            Some(EventId::new("$confirmed")),
                            None,
                        )
                    })
                    .collect(),
            });
            assert_eq!(
                perform(&client, &crate::room_sync::Timelines::default(), AccountId::new(52), &state, &request).await,
                Ok(EventId::new("$confirmed"))
            );
            let new = OperationRequest {
                transaction_id: TransactionId::new("new"),
                ..request
            };
            assert_eq!(
                perform(&client, &crate::room_sync::Timelines::default(), AccountId::new(52), &state, &new).await,
                Err(OperationError::Unavailable)
            );
            assert_eq!(state.lock().await.requests.len(), 128);
        });
    }
}

#[cfg(all(test, feature = "sdk"))]
#[path = "operations_directory_tests.rs"]
mod directory_tests;
