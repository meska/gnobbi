//! Ringing of a call: can the server call at all, the MSC4075 notification both ways and the
//! MSC4310 decline.

use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use matrix_sdk::event_handler::RawEvent;
use matrix_sdk::notification_settings::RoomNotificationMode;
use matrix_domain::call::TestFailure;
use matrix_sdk::ruma::api::FeatureFlag;
use matrix_sdk::ruma::api::client::rtc::RtcTransport;
use matrix_sdk::ruma::events::rtc::notification::NotificationType;
use matrix_sdk::ruma::events::room::encrypted::OriginalSyncRoomEncryptedEvent;
use matrix_sdk::ruma::events::{AnySyncMessageLikeEvent, AnySyncTimelineEvent, SyncMessageLikeEvent};
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{
    EventId, MilliSecondsSinceUnixEpoch, OwnedEventId, OwnedRoomId, OwnedUserId,
};
use matrix_sdk::{Client, Room, RoomMemberships};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep};

use super::{encrypted, may_join, memberships};

/// The unstable name, the one Element Call sends and reads.
const RING_TYPE: &str = "org.matrix.msc4075.rtc.notification";
const DECLINE_TYPE: &str = "org.matrix.msc4310.rtc.decline";
const DECLINE_STICKY: Duration = Duration::from_secs(120);
/// How long a call rings (Element Call's value).
pub const RING: Duration = Duration::from_secs(30);
/// In rooms with more members nothing rings: the call is only told (an ordinary notification).
/// Ten: a family or a team expects to ring, more phones ringing at once are a disturbance.
pub use gnobbi_nse::RING_MAX_MEMBERS;
/// A membership may reach us a little after the ring that follows it.
const MEMBERSHIP_GRACE: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_secs(1);

/// What keeps the server from carrying a call, which needs a LiveKit transport, sticky events and
/// delayed events. `Ok(None)`: it can. `Err`: not known (the server did not answer), ask again.
pub async fn call_blocker(client: &Client) -> Result<Option<&'static str>, matrix_sdk::HttpError> {
    Ok(transport(client).await?.err().map(|missing| match missing {
        TestFailure::Sticky => "the server lacks sticky events (msc4354)",
        TestFailure::Delayed => "the server lacks delayed events (msc4140)",
        _ => "the server offers no LiveKit transport",
    }))
}

/// The URL of the server's LiveKit transport, or the first thing missing to carry a call.
pub(super) async fn transport(client: &Client) -> Result<Result<String, TestFailure>, matrix_sdk::HttpError> {
    let cached = client.unstable_features().await?;
    let found = transport_with(client, &cached).await?;
    if found.is_ok() {
        return Ok(found);
    }
    // The SDK's cache (a day, served even when older) may predate a server upgrade: ask the server.
    let fresh = client.fetch_server_versions(None).await?.as_supported_versions().features;
    if fresh == cached {
        return Ok(found);
    }
    // Everything else of the SDK reads the cache too.
    if let Err(error) = client.reset_supported_versions().await {
        tracing::warn!(%error, "stale server versions not removed");
    }
    transport_with(client, &fresh).await
}

async fn transport_with(client: &Client, features: &BTreeSet<FeatureFlag>) -> Result<Result<String, TestFailure>, matrix_sdk::HttpError> {
    let has = |name| features.contains(&FeatureFlag::from(name));
    if !has("org.matrix.msc4354") {
        return Ok(Err(TestFailure::Sticky));
    }
    if !has("org.matrix.msc4140") {
        return Ok(Err(TestFailure::Delayed));
    }
    // `None`: the server has no transport discovery.
    let transports = client.fetch_rtc_transports().await?;
    let livekit = transports.into_iter().flatten().find_map(|t| match t {
        RtcTransport::LiveKit(info) => Some(info.url),
        _ => None,
    });
    Ok(livekit.ok_or(TestFailure::Transport))
}

/// The MSC4075 notification: a ring naming the others in a small room, else a silent one.
fn ring_content(members: u64, others: &[OwnedUserId]) -> serde_json::Value {
    let ring = members <= RING_MAX_MEMBERS;
    serde_json::json!({
        "sender_ts": u64::from(MilliSecondsSinceUnixEpoch::now().0),
        "lifetime": RING.as_millis() as u64,
        "notification_type": if ring { "ring" } else { "notification" },
        "m.mentions": if ring {
            serde_json::json!({ "user_ids": others })
        } else {
            serde_json::json!({ "room": true })
        },
        "m.call.intent": "audio",
    })
}

/// Ring the others of the room, unless one of them is already in the call. `None`: nothing rings.
pub async fn ring(room: &Room) -> Option<OwnedEventId> {
    let own = room.own_user_id();
    let running = memberships(room, encrypted(room).await).await;
    if running.values().any(|m| m.user_id != own.as_str()) {
        return None;
    }
    let members = room.joined_members_count();
    // A large room is told as a whole: no need of its member list.
    let others: Vec<OwnedUserId> = if members > RING_MAX_MEMBERS {
        Vec::new()
    } else {
        room.members(RoomMemberships::ACTIVE)
            .await
            .ok()?
            .iter()
            .map(|m| m.user_id().to_owned())
            .filter(|id| id != own)
            .collect()
    };
    let content = ring_content(members, &others);
    match room.send_raw(RING_TYPE, content).await {
        Ok(sent) => Some(sent.response.event_id),
        Err(error) => {
            tracing::warn!(%error, "call ring not sent");
            None
        }
    }
}

/// Refuse a ringing call: the caller and our other devices stop. Sticky, as Element Call sends it:
/// that is where it looks in an encrypted room.
pub async fn decline(room: &Room, ring: &EventId) -> bool {
    let content = match room.make_decline_call_event(ring).await {
        Ok(content) => serde_json::to_value(content),
        Err(error) => {
            tracing::warn!(%error, "call not declined");
            return false;
        }
    };
    let Ok(mut content) = content else {
        return false;
    };
    content["msc4354_sticky_key"] = ring.as_str().into();
    let sent = room
        .send_raw(DECLINE_TYPE, content)
        .with_sticky_duration(DECLINE_STICKY)
        .await;
    if let Err(error) = &sent {
        tracing::warn!(%error, "call decline not sent");
    }
    sent.is_ok()
}

/// A direct chat of two: its call rings, is answered and ends as a whole. The one rule, window included.
pub fn two_of_us(direct: bool, joined: u64) -> bool {
    direct && joined == 2
}

/// Any other room: one person's answer or absence does not speak for the others.
pub fn group(room: &Room) -> bool {
    !two_of_us(
        !room.direct_targets().is_empty(),
        room.joined_members_count(),
    )
}

/// Resolves when the other one of a two-person call declines our `ring`; never if nobody does,
/// nor in a group, where the call goes on for the others.
pub async fn declined(room: Room, ring: OwnedEventId) {
    if group(&room) {
        std::future::pending::<()>().await;
    }
    let (_guard, mut declines) = room.subscribe_to_call_decline_events(&ring);
    loop {
        match declines.recv().await {
            Ok(who) if who != room.own_user_id() => return,
            Ok(_) => {}
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
            Err(_) => std::future::pending().await,
        }
    }
}

/// A call that rings for us.
pub struct Incoming {
    pub room: Room,
    /// The notification: what a decline refers to.
    pub event_id: OwnedEventId,
    pub caller: OwnedUserId,
    /// How long it still rings.
    pub left: Duration,
}

/// The ring of `event`, when it is one for us that still counts.
async fn incoming(event: AnySyncMessageLikeEvent, room: Room) -> Option<Incoming> {
    let AnySyncMessageLikeEvent::RtcNotification(SyncMessageLikeEvent::Original(event)) = event
    else {
        return None;
    };
    let own = room.own_user_id();
    if event.sender == own || event.content.notification_type != NotificationType::Ring {
        return None;
    }
    // Why a ring of somebody else does not ring: no ids, no content. A warning, so it reaches the error log;
    // not named `reason`, which that log redacts.
    let dropped = |why: &str| {
        tracing::warn!(why, "call ring dropped");
        None
    };
    if !event
        .content
        .mentions
        .as_ref()
        .is_some_and(|m| m.room || m.user_ids.contains(own))
    {
        return dropped("we are not mentioned");
    }
    // History replayed by the sync is past its time.
    let until = event.content.expiration_ts(event.origin_server_ts, None).0;
    let left = Duration::from_millis(
        u64::from(until).saturating_sub(u64::from(MilliSecondsSinceUnixEpoch::now().0)),
    )
    .min(RING);
    if left.is_zero() {
        return dropped("expired");
    }
    // Whatever the sender asked, a large room does not ring; one of unknown size counts as large.
    let members = room.joined_members_count();
    if members == 0 {
        return dropped("the room size is unknown");
    }
    if members > RING_MAX_MEMBERS {
        return dropped("the room has too many members");
    }
    // A muted room does not ring: its call is still shown, to be joined.
    if room.user_defined_notification_mode().await == Some(RoomNotificationMode::Mute) {
        return dropped("the room is muted");
    }
    // Who may not take part may not make us ring.
    let levels = room.power_levels_or_default().await;
    let encrypted = encrypted(&room).await;
    if !may_join(&levels, &event.sender, encrypted) {
        return dropped("the caller may not take part");
    }
    // Nor is there a ring we could only fail to answer.
    if !may_join(&levels, own, encrypted) {
        return dropped("we may not take part");
    }
    Some(Incoming {
        event_id: event.event_id,
        caller: event.sender,
        left,
        room,
    })
}

/// The groups whose running call has rung here already.
type Rung = Arc<Mutex<HashSet<OwnedRoomId>>>;

/// Lets `room` ring again once its call is empty (or never came).
async fn forget_when_over(room: Room, rung: Rung, rings: mpsc::Sender<Incoming>) {
    let encrypted = encrypted(&room).await;
    let start = Instant::now();
    let mut seen = false;
    while !rings.is_closed() {
        let running = !memberships(&room, encrypted).await.is_empty();
        seen |= running;
        if !running && (seen || start.elapsed() >= MEMBERSHIP_GRACE) {
            break;
        }
        sleep(POLL).await;
    }
    if let Ok(mut rung) = rung.lock() {
        rung.remove(room.room_id());
    }
}

/// The event inside an encrypted one whose key is still on its way: keys travel on a sync connection of their own, so
/// an app just opened by a call's push often has the ring first. Given up when a ring of that age would be over.
async fn opened(sealed: Raw<OriginalSyncRoomEncryptedEvent>, room: &Room, rings: &mpsc::Sender<Incoming>) -> Option<AnySyncMessageLikeEvent> {
    let sent = u64::from(sealed.deserialize().ok()?.origin_server_ts.0);
    let age = || Duration::from_millis(u64::from(MilliSecondsSinceUnixEpoch::now().0).saturating_sub(sent));
    while age() < RING && !rings.is_closed() {
        let event = room.decrypt_event(&sealed, None).await.ok()?;
        if !event.kind.is_utd() {
            return match event.raw().deserialize() {
                Ok(AnySyncTimelineEvent::MessageLike(event)) => Some(event),
                _ => None,
            };
        }
        sleep(POLL).await;
    }
    None
}

async fn offer(event: AnySyncMessageLikeEvent, room: Room, rung: Rung, rings: mpsc::Sender<Incoming>) {
    let Some(ring) = incoming(event, room).await else { return };
    if group(&ring.room) {
        let room_id = ring.room.room_id().to_owned();
        if !rung.lock().is_ok_and(|mut r| r.insert(room_id)) {
            return;
        }
        tokio::spawn(forget_when_over(ring.room.clone(), rung, rings.clone()));
    }
    let _ = rings.try_send(ring);
}

/// Every ring for this account while the receiver lives. A group rings once per call: after a
/// refusal or the end of the ring, not again until the call is empty. Needs a running sync.
pub fn watch(client: &Client) -> mpsc::Receiver<Incoming> {
    let (rings, out) = mpsc::channel(8);
    let rung = Rung::default();
    let handle = client.add_event_handler(move |event: AnySyncMessageLikeEvent, raw: RawEvent, room: Room| {
        let rings = rings.clone();
        let rung = rung.clone();
        async move {
            if !matches!(event, AnySyncMessageLikeEvent::RoomEncrypted(_)) {
                return offer(event, room, rung, rings).await;
            }
            // The wait must not hold up the sync.
            tokio::spawn(async move {
                if let Some(event) = opened(Raw::from_json(raw.0), &room, &rings).await {
                    offer(event, room, rung, rings).await;
                }
            });
        }
    });
    // shortcut: the handler lives as long as the client, which ends with the account.
    let _ = handle;
    out
}

/// Resolves when `ring` stops ringing on this device: out of time, the caller not in the call or
/// gone from it (in a group: once they were in it, nobody left), or answered or declined on another
/// device of ours.
pub async fn over(ring: &Incoming) {
    let room = &ring.room;
    let own = room.own_user_id().to_owned();
    let device = room.client().device_id().map(ToOwned::to_owned);
    let (_guard, mut declines) = room.subscribe_to_call_decline_events(&ring.event_id);
    let start = Instant::now();
    let mut seen = false;
    let group = group(room);
    let encrypted = encrypted(room).await;
    while start.elapsed() < ring.left {
        let members = memberships(room, encrypted).await;
        let caller = members.values().any(|m| m.user_id == ring.caller.as_str());
        // Who rings must be in the call themselves; a group's call then goes on without them.
        let running = if group {
            members.values().any(|m| m.user_id != own.as_str())
        } else {
            caller
        };
        seen |= caller;
        if (seen && !running) || (!seen && start.elapsed() >= MEMBERSHIP_GRACE) {
            tracing::info!(seen, group, "call ring over: nobody to answer in the call");
            return;
        }
        // shortcut: in a clear room the answering device is only claimed.
        if members.values().any(|m| {
            m.user_id == own.as_str()
                && Some(m.device_id.as_str()) != device.as_deref().map(|d| d.as_str())
        }) {
            tracing::info!("call ring over: answered on another device");
            return;
        }
        tokio::select! {
            who = declines.recv() => if matches!(who, Ok(who) if who == own) { return },
            () = sleep(POLL.min(ring.left.saturating_sub(start.elapsed()))) => {}
        }
    }
}

#[cfg(test)]
#[path = "ringing_tests.rs"]
mod tests;
