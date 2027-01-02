// The Timeline futures nest deeper than the default 128 once awaited in the operations worker.
#![recursion_limit = "256"]

//! Headless backend/UI boundary with an opt-in Matrix SDK adapter surface.
//!
//! Enable `sdk` only in backend consumers; domain/UI DTOs remain SDK-free.
//! This re-export is the adapter integration point, not login/sync support.
//! It does not start a runtime or create a client on the UI thread.
#[cfg(feature = "sdk")]
pub use matrix_sdk as sdk;
#[cfg(feature = "sdk")]
pub use matrix_sdk_ui as sdk_ui;
#[cfg(feature = "sdk")]
pub mod svg_raster;
#[cfg(feature = "sdk")]
mod avif;
#[cfg(feature = "sdk")]
pub mod svg_sandbox;
#[cfg(all(test, feature = "sdk"))]
mod svg_hostile_tests;
#[cfg(feature = "sdk")]
pub mod accounts;
#[cfg(feature = "sdk")]
pub mod auth;
pub mod avatar;
#[cfg(all(test, feature = "sdk"))]
mod first_sign_in_tests;
pub mod native_fullscreen;
#[cfg(feature = "sdk")]
pub mod avatar_cache;
#[cfg(feature = "sdk")]
pub mod presence;
#[cfg(feature = "sdk")]
pub mod profile;
#[cfg(feature = "sdk")]
pub mod key_export;
#[cfg(feature = "sdk")]
pub mod recovery;
#[cfg(feature = "sdk")]
pub mod identity_reset;
#[cfg(feature = "sdk")]
mod outbox;
#[cfg(feature = "sdk")]
#[doc(hidden)]
pub use outbox::TestOutbox;
#[cfg(feature = "sdk")]
pub use outbox::{lock_for_update, unsent_messages};
#[cfg(feature = "sdk")]
pub mod poll_votes;
#[cfg(feature = "sdk")]
pub mod room_sync;
#[cfg(feature = "sdk")]
pub mod access;
pub mod alias;
#[cfg(feature = "sdk")]
pub mod alias_ops;
pub mod join;
#[cfg(feature = "sdk")]
pub mod knock;
pub mod knock_requests;
pub mod message_match;
#[cfg(feature = "sdk")]
pub mod link_preview;
#[cfg(feature = "sdk")]
pub mod account_search;
#[cfg(feature = "sdk")]
pub mod message_search;
#[cfg(feature = "sdk")]
pub mod search_index;
#[cfg(feature = "sdk")]
pub mod shared_media;
/// «Go to date»: the calendar's data and the chat opened on a day.
#[cfg(feature = "sdk")]
pub mod date_jump;
#[cfg(feature = "sdk")]
pub mod notify;
#[cfg(feature = "sdk")]
pub mod push;
#[cfg(feature = "sdk")]
mod location;
pub mod live_location;
#[cfg(feature = "sdk")]
pub mod pinned;
#[cfg(feature = "sdk")]
pub mod room_tags;
pub mod room_chain;
pub mod search;
pub mod share;
#[cfg(feature = "sdk")]
pub mod sliding;
#[cfg(feature = "sdk")]
mod stable_waker;
#[cfg(feature = "sdk")]
mod read_progress;
#[cfg(feature = "sdk")]
mod typing;
#[cfg(feature = "sdk")]
pub mod thread_watch;
pub mod threads;
#[cfg(feature = "sdk")]
mod thread_counts;
#[cfg(feature = "sdk")]
mod thread_badge;
#[cfg(feature = "sdk")]
pub mod timeline_mirror;
#[cfg(feature = "sdk")]
pub mod user_search;
pub mod verification;
#[cfg(feature = "sdk")]
pub mod email_capabilities;
#[cfg(feature = "sdk")]
pub mod email_account;
pub mod password_reset;
pub mod email_push;
#[cfg(feature = "sdk")]
mod warm;
#[cfg(feature = "sdk")]
mod own_sent;
#[cfg(feature = "sdk")]
pub mod call;

/// A server-backed room-list projection; never log remote names or identities.
#[derive(Clone, PartialEq, Eq)]
pub struct RoomSummary {
    pub scope: matrix_domain::RoomScope,
    pub name: String,
    /// Server notification count, not a locally inferred read receipt.
    pub unread: u64,
    pub info: RoomInfo,
}

/// What the user may change of the room (power levels for m.room.name/topic/avatar).
/// Default = nothing: unknown levels never show an edit.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct EditRights {
    pub name: bool,
    pub topic: bool,
    pub avatar: bool,
    /// Who can join and the public listing; false too for a join rule the picker cannot show.
    pub access: bool,
}

impl EditRights {
    /// Something on the edit page is editable.
    pub fn any(self) -> bool {
        self.name || self.topic || self.avatar || self.access
    }

    /// Rights from the room's power levels; the permission test is ruma's.
    #[cfg(feature = "sdk")]
    pub fn from_levels(
        levels: &matrix_sdk::ruma::events::room::power_levels::RoomPowerLevels,
        user: &matrix_sdk::ruma::UserId,
    ) -> Self {
        use matrix_sdk::ruma::events::StateEventType as T;
        let can = |t| levels.user_can_send_state(user, t);
        Self { name: can(T::RoomName), topic: can(T::RoomTopic), avatar: can(T::RoomAvatar), access: can(T::RoomJoinRules) }
    }
}

/// What the user may do besides editing; default = nothing, as for `EditRights`.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct ModerationRights {
    pub invite: bool,
    pub kick: bool,
    pub ban: bool,
    pub pin: bool,
    pub addresses: bool,
    pub roles: bool,
}

impl ModerationRights {
    #[cfg(feature = "sdk")]
    pub fn from_levels(
        levels: &matrix_sdk::ruma::events::room::power_levels::RoomPowerLevels,
        user: &matrix_sdk::ruma::UserId,
    ) -> Self {
        use matrix_sdk::ruma::events::StateEventType as T;
        let can = |t| levels.user_can_send_state(user, t);
        Self {
            invite: levels.user_can_invite(user),
            kick: levels.user_can_kick(user),
            ban: levels.user_can_ban(user),
            pin: can(T::RoomPinnedEvents),
            addresses: can(T::RoomCanonicalAlias),
            roles: can(T::RoomPowerLevels),
        }
    }
}

/// Room versions are plain numbers ("10", "12"); a custom or unparsable one is never offered an upgrade.
pub fn upgrade_offered(room_version: Option<&str>, recommended: Option<&str>) -> bool {
    let n = |v: Option<&str>| v.and_then(|v| v.parse::<u32>().ok());
    matches!((n(room_version), n(recommended)), (Some(room), Some(rec)) if rec > room)
}

/// The user may send `m.room.tombstone`, which is what a room upgrade does to the old room.
#[cfg(feature = "sdk")]
pub fn can_upgrade(levels: &matrix_sdk::ruma::events::room::power_levels::RoomPowerLevels, user: &matrix_sdk::ruma::UserId) -> bool {
    levels.user_can_send_state(user, matrix_sdk::ruma::events::StateEventType::RoomTombstone)
}

/// Who sent a pending invitation (SDK `Room::invite_details`). Name and picture are None when the SDK has no member for the id.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Inviter {
    pub user_id: String,
    pub name: Option<String>,
    /// mxc URI; not downloaded here.
    pub avatar: Option<String>,
}

/// Snapshot from SDK state after /sync. No remote payload formatting traits.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct RoomInfo {
    /// What the user may edit; see `EditRights`.
    pub edit_rights: EditRights,
    /// Invite, remove, pin and the like; see `ModerationRights`.
    pub moderation: ModerationRights,
    /// The room's version when the user may upgrade it (`can_upgrade`, not already replaced); None otherwise.
    pub upgradable_from: Option<String>,
    /// A space whose children the user may change (`m.space.child` power level); false when unknown.
    pub child_rights: bool,
    /// The user may review the join requests of this room: joined, knock rule, and the rights to invite and to kick.
    pub knock_admin: bool,
    /// The power levels say the user cannot send messages here; false when unknown.
    pub read_only: bool,
    /// The part of `unread` and `mentions` that sits in threads: reading the room does not clear it.
    pub thread_unread: u64,
    pub thread_mentions: u64,
    /// Observed public peer markers only; empty means no known marker, not unread.
    pub public_read_receipts: Vec<receipts::PublicReadReceipt>,
    pub topic: Option<String>,
    /// The topic as shown (markdown / `m.topic` html rendered); None = not computed, see `shown_topic`.
    pub topic_view: Option<rich_text::Topic>,
    /// mxc URI of the avatar to show: the room's own, else the other person's in a 1:1 DM; None means initials. Not downloaded here.
    pub avatar: Option<String>,
    /// Text of the SDK latest event when it is a message; None otherwise.
    pub preview: Option<String>,
    /// `preview` is an English engine label («Sticker», «Call»…), shown translated; false for text a person wrote.
    pub preview_is_label: bool,
    /// The latest event is a forwarded message: `preview` is its true text, the row says «Forwarded».
    pub forwarded: bool,
    /// Timestamp (ms since epoch) of the SDK latest event; None when the room has none yet.
    pub last_event_ts: Option<u64>,
    /// When the user last sent something here (ms since epoch); None when unknown or never. Orders the share picker.
    pub own_sent_ts: Option<u64>,
    /// The user has an invitation to this room and has not answered it. Listed by the SDK
    /// filter; the other fields describe the room as the invite shows it.
    pub invited: bool,
    /// Sender of that invitation; None when not invited or the invite event is not in the store.
    pub inviter: Option<Inviter>,
    /// The user asked to enter (knock) and nobody has answered yet; the room stays in the list.
    pub knocked: bool,
    pub joined_members: u64,
    /// The user flagged the room unread by hand (SDK marker), independent of the counters.
    pub marked_unread: bool,
    /// Server highlight (mention) count; shown with the unread badge.
    pub mentions: u64,
    pub is_space: bool,
    /// Direct m.space.child links with valid nonempty via; never autojoin.
    pub children: Vec<matrix_domain::RoomId>,
    /// None means the SDK has insufficient state, not unencrypted.
    pub encrypted: Option<bool>,
    /// Group tags of the room (`m.favourite`, `m.lowpriority`, `u.*`), sorted; see `room_tags`.
    pub tags: Vec<String>,
    /// `order` of the `m.favourite` tag (0..=1, lowest = pinned highest) as f64 bits: bits of a non-negative
    /// finite f64 sort like the number, and RoomInfo stays `Eq`. None: not a favourite, or one without `order`.
    pub favourite_order: Option<u64>,
    /// The user's push rules for the room (`NotificationSettings`), on every device; no rule = all messages.
    pub notification_mode: matrix_domain::notifications::RoomNotifyMode,
    /// Canonical alias then alternative aliases, as the SDK room info has them (may hold
    /// empty strings from servers that send them; callers drop those).
    pub aliases: Vec<String>,
    /// Direct room: the peer's Matrix user ID from `m.direct` (SDK `direct_targets`).
    pub dm_user_id: Option<String>,
    /// The room has an `m.room.tombstone`: it was replaced and nothing is sent here any more.
    pub tombstoned: bool,
    /// Room that replaces this one (SDK `successor_room`); None while not tombstoned or without a replacement.
    pub successor: Option<String>,
    /// Room this one replaces (SDK `predecessor_room`, from `m.room.create`).
    pub predecessor: Option<String>,
    /// Version from `m.room.create` (SDK `Room::version`); None while the state has not arrived.
    pub room_version: Option<String>,
    /// Server of whoever sent the tombstone: it knows the room that replaces this one (a v12 room ID names no server).
    pub successor_via: Vec<String>,
}
impl RoomInfo {
    /// An invitation or a request: a row the user is not inside of.
    pub fn pending(&self) -> bool {
        self.invited || self.knocked
    }
    pub fn muted(&self) -> bool {
        self.notification_mode == matrix_domain::notifications::RoomNotifyMode::Mute
    }
}

impl RoomInfo {
    /// The topic to draw: the rendered one, else the plain text unstyled.
    pub fn shown_topic(&self) -> Option<rich_text::Topic> {
        self.topic_view
            .clone()
            .or_else(|| self.topic.clone().map(|text| rich_text::Topic { text, ..Default::default() }))
    }
}

/// Stable-ID updates independent of the current UI filter or selection.
pub enum RoomListDiff {
    // Boxed: RoomSummary is large next to Remove(RoomScope) (clippy::large_enum_variant).
    Upsert(Box<RoomSummary>),
    Remove(RoomScope),
}

pub enum RoomListEvent {
    Diff(RoomListDiff),
    Status(RoomSyncStatus),
    /// Content-free invalidation, independent of room-summary equality or selection.
    TimelineActivity(RoomScope),
    /// Every listed room, most recent first: the `RoomListService` sorter order (unsent
    /// message, then recency, then name). Sent after the diffs it refers to.
    Order(Vec<RoomScope>),
    /// The push rules say a new message in this room notifies. The preview is None only when the
    /// engine could not read the event; the policy decides what of it the OS may show.
    Alert(RoomScope, Option<matrix_domain::notifications::MessagePreview>),
    /// Who is typing in the room now (display names, own user excluded); empty = nobody.
    Typing(RoomScope, Vec<String>),
    /// The ignore list changed (here or on another device) and the saved history is gone: views read theirs again.
    IgnoreListChanged,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RoomSyncStatus {
    Connecting,
    Ready,
    AuthenticationFailed,
    SyncFailed,
}
#[cfg(feature = "sdk")]
pub mod discovery;
mod generation;
pub mod audio_file;
#[cfg(test)]
mod vorbis_limits_tests;
pub mod transcribe;
#[cfg(feature = "mt-local")]
pub mod translate;
#[cfg(all(feature = "stt-apple", target_vendor = "apple"))]
pub mod transcribe_apple;
pub mod history;
pub mod status_line;
#[cfg(any(
    all(feature = "mac-vault", target_os = "macos"),
    all(feature = "ios-vault", target_os = "ios")
))]
pub mod keychain;
#[cfg(any(all(test, feature = "sdk"), all(feature = "android-vault", target_os = "android")))]
mod android_vault;
pub mod anim;
#[cfg(feature = "sdk")]
pub mod sticker_anim;
#[cfg(feature = "sdk")]
pub mod clip;
#[cfg(feature = "sdk")]
pub mod forward;
#[cfg(feature = "sdk")]
pub mod room_state;
pub mod room_cache;
pub mod media;
pub mod media_cache;
#[cfg(feature = "sdk")]
pub mod matrix_link;
#[cfg(feature = "sdk")]
pub mod media_format;
#[cfg(feature = "sdk")]
pub mod media_sdk;
pub mod operations;
pub mod stickers;
#[cfg(feature = "sdk")]
pub mod fsx;
#[cfg(feature = "sdk")]
pub mod persistence;
pub mod receipts;
pub mod reconnect;
pub mod rich_text;
pub mod sending;
#[cfg(feature = "sdk")]
pub mod signin;
#[cfg(all(feature = "linux-vault", target_os = "linux"))]
pub mod vault;
#[cfg(all(feature = "windows-vault", windows))]
pub mod wincred;
#[cfg(feature = "sdk")]
pub mod video_file;
#[cfg(feature = "sdk")]
mod video_frame;
#[cfg(all(feature = "sdk", target_os = "linux"))]
pub use video_frame::{set_linux_decoder, PosterDecoder};
#[cfg(windows)]
mod mf;
pub mod video_child;
#[allow(dead_code)] // the turn of the pictures is for Apple and Windows; `clip` reads it everywhere
mod video_orientation;
#[cfg(any(windows, target_os = "ios", target_os = "macos", test))]
#[cfg_attr(any(target_os = "ios", target_os = "macos"), allow(dead_code))] // Apple only turns, the rest is Media Foundation's
mod video_pixels;
pub mod video_play;
#[cfg(any(target_os = "ios", target_os = "macos", test))]
pub(crate) mod video_webm;
#[cfg(all(feature = "vp8", any(target_os = "ios", target_os = "macos")))]
mod video_vp8;
pub mod wake;
pub use generation::{GenerationExhausted, RequestTag, ViewRequests};
mod channel;
pub mod send_guard;
mod worker_control;
pub use channel::{Receiver, Sender, TryReceiveError, TrySendError, bounded, bounded_writes};
use matrix_domain::RoomScope;
pub use worker_control::WorkerControl;
