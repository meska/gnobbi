//! When the user last sent something in each room, from what the SDK knows: the share picker orders chats by it
//! (never by what was received or read). Kept per room in the account's state store: a timestamp, no content.
use matrix_sdk::{
    Client, Room,
    deserialized_responses::TimelineEvent,
    room::MessagesOptions,
    ruma::{UserId, uint},
};
use matrix_sdk_base::latest_event::LatestEventValue;
use std::sync::atomic::{AtomicBool, Ordering};

/// What counts as «sent by the user» (encrypted events hide their type).
const SENT: [&str; 4] = ["m.room.message", "m.room.encrypted", "m.sticker", "org.matrix.msc3381.poll.start"];

fn name(room: &Room) -> Vec<u8> {
    format!("gnobbi.own_sent.{}", room.room_id()).into_bytes()
}

/// None = never asked; 0 = asked, nothing of the user's.
async fn stored(room: &Room) -> Option<u64> {
    let bytes = room.client().state_store().get_custom_value(&name(room)).await.ok().flatten()?;
    Some(u64::from_le_bytes(bytes.try_into().ok()?))
}

async fn store(room: &Room, ts: u64) {
    // Best effort: a lost write is found again in the cache or asked again.
    let _ = room.client().state_store().set_custom_value_no_read(&name(room), ts.to_le_bytes().to_vec()).await;
}

fn sent_by(event: &TimelineEvent, me: &UserId) -> Option<u64> {
    if event.sender()? != me {
        return None;
    }
    let kind = event.raw().get_field::<String>("type").ok().flatten()?;
    event.timestamp().filter(|_| SENT.contains(&kind.as_str())).map(|t| u64::from(t.0))
}

/// What was kept, without looking at the room's history.
pub(crate) async fn saved(room: &Room) -> Option<u64> {
    stored(room).await.filter(|&ts| ts > 0)
}

/// The newest of: what was kept, the loaded events of the cache, a message of ours on its way. Kept when it moved.
pub(crate) async fn latest(room: &Room) -> Option<u64> {
    let client = room.client();
    let me = client.user_id()?;
    let before = stored(room).await;
    let cached = async {
        let (cache, _keep) = client.event_cache()?.room(room.room_id()).await.ok()?;
        cache.rfind_map_event_in_memory_by(|event| sent_by(event, me)).await.ok().flatten()
    }
    .await;
    let local = match room.latest_event() {
        LatestEventValue::LocalIsSending(local) | LatestEventValue::LocalHasBeenSent { value: local, .. } => Some(u64::from(local.timestamp.0)),
        _ => None,
    };
    let now = cached.max(local);
    if let Some(ts) = now && now > before {
        store(room, ts).await;
    }
    before.max(now).filter(|&ts| ts > 0)
}

/// Asks the server once for each room that has nothing kept: the sync brings only the last events.
// shortcut: an empty page means «never», even if the server stopped scanning early; a later send corrects it.
pub(crate) async fn backfill(client: &Client, stop: &AtomicBool) {
    let Some(me) = client.user_id().map(ToOwned::to_owned) else { return };
    for room in client.joined_rooms() {
        if stop.load(Ordering::Acquire) {
            return;
        }
        if room.is_space() || latest(&room).await.is_some() || stored(&room).await.is_some() {
            continue;
        }
        let mut options = MessagesOptions::backward();
        // Not 1: the server cannot see the type of an encrypted event (call signals, verification, votes are no messages).
        options.limit = uint!(50);
        options.filter.senders = Some(vec![me.clone()]);
        options.filter.types = Some(SENT.map(str::to_owned).to_vec());
        // A failure keeps nothing: asked again at the next start.
        if let Ok(page) = room.messages(options).await {
            store(&room, page.chunk.iter().find_map(|event| sent_by(event, &me)).unwrap_or(0)).await;
        }
    }
}
