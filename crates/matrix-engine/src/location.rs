//! Sending a position: the SDK's `Timeline::send_location` (RFC 5870 `geo_uri`, plain `body`, MSC3488 block and `m.self`
//! asset by ruma), through the room's send queue like every other message.
use crate::operations::{OperationError, sent_event};
use matrix_domain::{Fix, RoomScope};
use matrix_sdk::media::{MediaFormat, MediaRequestParameters, store::IgnoreMediaRetentionPolicy};
use matrix_sdk::ruma::events::location::AssetType;
use matrix_sdk::ruma::events::room::MediaSource;

/// The geo URI and asset of the event: the GPS fix is `m.self` with its accuracy; a point the user moved is an `m.pin`
/// (MSC3488) and declares no accuracy, which would be the GPS one's.
fn wire(fix: &Fix, moved: bool) -> (String, AssetType) {
    if moved { (Fix { accuracy: None, ..*fix }.geo_uri(), AssetType::Pin) } else { (fix.geo_uri(), AssetType::Self_) }
}

/// Queues the location in the room's own timeline and returns once the server has the event. When the server does not confirm in
/// time the event is withdrawn from the send queue: left there it would go out when the network returns, after the user was
/// told «not sent». An error is returned only when the withdrawal worked; when it did not, the event is already on its way.
pub(crate) async fn send(
    client: &matrix_sdk::Client,
    timelines: &crate::room_sync::Timelines,
    account: matrix_domain::AccountId,
    scope: &RoomScope,
    fix: &Fix,
    moved: bool,
) -> Result<(), OperationError> {
    use matrix_sdk::ruma::RoomId;
    if scope.account_id != account {
        return Err(OperationError::WrongScope);
    }
    // The sender checks again what `Fix::new` promised: a hand-built value must not reach the wire.
    let fix = Fix::new(fix.lat, fix.lon, fix.accuracy).ok_or(OperationError::InvalidInput)?;
    let id = RoomId::parse(scope.room_id.as_str()).map_err(|_| OperationError::WrongScope)?;
    let room = client.get_room(&id).filter(|r| r.state() == matrix_sdk::RoomState::Joined).ok_or(OperationError::Unavailable)?;
    let timeline = timelines.get(&room).await.map_err(|_| OperationError::Unavailable)?;
    let (uri, asset) = wire(&fix, moved);
    let mut updates = client.send_queue().subscribe();
    let handle = timeline
        .send_location(fix.body(), uri, None, None, Some(asset), None)
        .await
        .map_err(|_| OperationError::Transport)?;
    match sent_event(&mut updates, &room, |e| e["content"]["msgtype"] == "m.location").await {
        Ok(_) => Ok(()),
        Err(e) => match handle.abort().await {
            Ok(true) => Err(e),
            _ => Ok(()),
        },
    }
}

/// The last sent point and zoom, kept in the account's sealed media store.
pub(crate) async fn remember(client: &matrix_sdk::Client, fix: &Fix, zoom: f64) {
    let Ok(bytes) = serde_json::to_vec(&(fix.lat, fix.lon, zoom)) else { return };
    let Ok(store) = client.media_store().lock().await else { return };
    // The store encrypts the bytes; a row that ignores the retention policy survives every cleanup. A failed write only
    // means the map does not reopen there.
    let _ = store.add_media_content(&place_key(), bytes, IgnoreMediaRetentionPolicy::Yes).await;
}

/// What `remember` kept; `None` when there is nothing or it cannot be read.
pub(crate) async fn last_place(client: &matrix_sdk::Client) -> Option<(Fix, f64)> {
    let bytes = crate::media_cache::read(async { client.media_store().lock().await.ok()?.get_media_content(&place_key()).await.ok()? }).await?;
    let (lat, lon, zoom): (f64, f64, f64) = serde_json::from_slice(&bytes).ok()?;
    zoom.is_finite().then_some((Fix::new(lat, lon, None)?, zoom))
}

/// A name under which no server has media.
fn place_key() -> MediaRequestParameters {
    MediaRequestParameters { source: MediaSource::Plain("mxc://gnobbi.invalid/last-place".into()), format: MediaFormat::File }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moved_point_is_a_pin_without_accuracy_and_gps_stays_self() {
        let fix = Fix::new(12.345678, -23.456789, Some(15.2)).unwrap();
        assert_eq!(wire(&fix, false), ("geo:12.345678,-23.456789;u=16".to_owned(), AssetType::Self_));
        assert_eq!(wire(&fix, true), ("geo:12.345678,-23.456789".to_owned(), AssetType::Pin));
    }
}
