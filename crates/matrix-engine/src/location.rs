//! Sending a position: the SDK's `Timeline::send_location` (RFC 5870 `geo_uri`, plain `body`, MSC3488 block and `m.self`
//! asset by ruma), through the room's send queue like every other message.
use crate::operations::{OperationError, sent_event};
use matrix_domain::{Fix, RoomScope};

/// Queues the location in the room's own timeline and returns once the server has the event. When the server does not confirm in
/// time the event is withdrawn from the send queue: left there it would go out when the network returns, after the user was
/// told «not sent». An error is returned only when the withdrawal worked; when it did not, the event is already on its way.
pub(crate) async fn send(
    client: &matrix_sdk::Client,
    timelines: &crate::room_sync::Timelines,
    account: matrix_domain::AccountId,
    scope: &RoomScope,
    fix: &Fix,
) -> Result<(), OperationError> {
    use matrix_sdk::ruma::{RoomId, events::location::AssetType};
    if scope.account_id != account {
        return Err(OperationError::WrongScope);
    }
    // The sender checks again what `Fix::new` promised: a hand-built value must not reach the wire.
    let fix = Fix::new(fix.lat, fix.lon, fix.accuracy).ok_or(OperationError::InvalidInput)?;
    let id = RoomId::parse(scope.room_id.as_str()).map_err(|_| OperationError::WrongScope)?;
    let room = client.get_room(&id).filter(|r| r.state() == matrix_sdk::RoomState::Joined).ok_or(OperationError::Unavailable)?;
    let timeline = timelines.get(&room).await.map_err(|_| OperationError::Unavailable)?;
    let mut updates = client.send_queue().subscribe();
    let handle = timeline
        .send_location(fix.body(), fix.geo_uri(), None, None, Some(AssetType::Self_), None)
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
