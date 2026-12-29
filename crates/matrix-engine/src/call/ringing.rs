//! Ringing of a call: can the server call at all, the MSC4075 notification both ways and the
//! MSC4310 decline.

use std::time::Duration;

use matrix_sdk::ruma::api::FeatureFlag;
use matrix_sdk::ruma::api::client::rtc::RtcTransport;
use matrix_sdk::ruma::events::rtc::notification::NotificationType;
use matrix_sdk::ruma::events::{AnySyncMessageLikeEvent, SyncMessageLikeEvent};
use matrix_sdk::ruma::{EventId, MilliSecondsSinceUnixEpoch, OwnedEventId, OwnedUserId, UserId};
use matrix_sdk::{Client, Room, RoomMemberships};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep};

use super::wire;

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

/// Whether the server can carry a call: a LiveKit transport, sticky events and delayed events.
/// `Err`: not known (the server did not answer), ask again.
pub async fn can_call(client: &Client) -> Result<bool, matrix_sdk::HttpError> {
    let features = client.unstable_features().await?;
    let has = |name| features.contains(&FeatureFlag::from(name));
    if !has("org.matrix.msc4354") || !has("org.matrix.msc4140") {
        return Ok(false);
    }
    match client.fetch_rtc_transports().await {
        // `None`: the server has no transport discovery.
        Ok(transports) => Ok(transports
            .into_iter()
            .flatten()
            .any(|t| matches!(t, RtcTransport::LiveKit(_)))),
        Err(error) => Err(error),
    }
}

/// Somebody else of the room has joined its call.
fn joined(room: &Room, who: impl Fn(&UserId, Option<&str>) -> bool) -> bool {
    room.sticky_events().live().iter().any(|event| {
        event.key.event_type.to_string() == wire::MEMBER_TYPE
            && who(
                &event.key.sender,
                event
                    .encryption_info()
                    .and_then(|i| i.sender_device.as_deref())
                    .map(|d| d.as_str()),
            )
            && matches!(event.raw().get_field::<serde_json::Value>("content"), Ok(Some(c)) if wire::is_join(&c))
    })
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
    if joined(room, |sender, _| sender != own) {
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

/// More than the two of us: one person's answer or absence does not speak for the others.
pub fn group(room: &Room) -> bool {
    room.active_members_count() > 2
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
    /// We have a direct chat with the caller.
    pub contact: bool,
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
    if !event
        .content
        .mentions
        .as_ref()
        .is_some_and(|m| m.room || m.user_ids.contains(own))
    {
        return None;
    }
    // History replayed by the sync is past its time.
    let until = event.content.expiration_ts(event.origin_server_ts, None).0;
    let left = Duration::from_millis(
        u64::from(until).saturating_sub(u64::from(MilliSecondsSinceUnixEpoch::now().0)),
    )
    .min(RING);
    // Whatever the sender asked, a large room does not ring.
    if left.is_zero() || room.joined_members_count() > RING_MAX_MEMBERS {
        return None;
    }
    Some(Incoming {
        contact: gnobbi_nse::is_contact(&room.client(), event.sender.as_str()).await,
        event_id: event.event_id,
        caller: event.sender,
        left,
        room,
    })
}

/// Every ring for this account while the receiver lives. Needs a running sync.
pub fn watch(client: &Client) -> mpsc::Receiver<Incoming> {
    let (rings, out) = mpsc::channel(8);
    let handle = client.add_event_handler(move |event: AnySyncMessageLikeEvent, room: Room| {
        let rings = rings.clone();
        async move {
            if let Some(ring) = incoming(event, room).await {
                let _ = rings.try_send(ring);
            }
        }
    });
    // shortcut: the handler lives as long as the client, which ends with the account.
    let _ = handle;
    out
}

/// Resolves when `ring` stops ringing on this device: out of time, the caller gone (in a group:
/// nobody left in the call), or answered or declined on another device of ours.
pub async fn over(ring: &Incoming) {
    let room = &ring.room;
    let own = room.own_user_id().to_owned();
    let device = room.client().device_id().map(ToOwned::to_owned);
    let (_guard, mut declines) = room.subscribe_to_call_decline_events(&ring.event_id);
    let start = Instant::now();
    let mut seen = false;
    let group = group(room);
    while start.elapsed() < ring.left {
        let caller = joined(room, |sender, _| {
            if group {
                sender != own
            } else {
                sender == ring.caller
            }
        });
        seen |= caller;
        if !caller && (seen || start.elapsed() >= MEMBERSHIP_GRACE) {
            return;
        }
        // shortcut: in a clear room the answering device is unknown and any membership of ours counts.
        if joined(room, |sender, from| {
            sender == own && from != device.as_deref().map(|d| d.as_str())
        }) {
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
