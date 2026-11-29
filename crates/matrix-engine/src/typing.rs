//! Typing notices: ours go out through the SDK (`Room::typing_notice`, which itself resends at most every 3 s and
//! expires after 4 s); the others' come from `Room::subscribe_to_typing_notifications`, own user already filtered out.
use crate::RoomListEvent;
use crate::operations::OperationError;
use matrix_domain::{RoomId, RoomScope};
use std::collections::HashSet;
use tokio::sync::mpsc::UnboundedSender;

pub(crate) async fn notice(client: &matrix_sdk::Client, account: matrix_domain::AccountId, scope: &RoomScope, typing: bool) -> Result<(), OperationError> {
    let room = crate::read_progress::room_of(client, account, scope)?;
    room.typing_notice(typing).await.map_err(|_| OperationError::Transport)
}

/// One task per joined room, started the first time the room is listed; it ends with the account's runtime.
pub(crate) struct Watch {
    account: matrix_domain::AccountId,
    events: UnboundedSender<RoomListEvent>,
    rooms: HashSet<matrix_sdk::ruma::OwnedRoomId>,
}

impl Watch {
    pub(crate) fn new(account: matrix_domain::AccountId, events: UnboundedSender<RoomListEvent>) -> Self {
        Self { account, events, rooms: HashSet::new() }
    }

    pub(crate) fn ensure(&mut self, room: &matrix_sdk::Room) {
        if room.state() != matrix_sdk::RoomState::Joined || !self.rooms.insert(room.room_id().to_owned()) {
            return;
        }
        let (guard, mut receiver) = room.subscribe_to_typing_notifications();
        let (room, events) = (room.clone(), self.events.clone());
        let scope = RoomScope { account_id: self.account, room_id: RoomId::new(room.room_id().as_str()) };
        tokio::spawn(async move {
            let _guard = guard;
            loop {
                let users = match receiver.recv().await {
                    Ok(users) => users,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                };
                let mut names = Vec::new();
                for user in &users {
                    names.push(match room.get_member_no_sync(user).await {
                        Ok(Some(member)) => member.name().to_owned(),
                        _ => user.localpart().to_owned(),
                    });
                }
                if events.send(RoomListEvent::Typing(scope.clone(), names)).is_err() {
                    break;
                }
            }
        });
    }
}
