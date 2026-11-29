//! «Chiedi di entrare»: knock on a room, and what becomes of the request. State comes from the SDK
//! room state only (`Knocked`, then `Invited`/`Joined`/`Left`); this file adds no state of its own.
use crate::operations::{join_via, classify, OperationError, OperationResult};
use matrix_domain::RoomScope;
use matrix_sdk::{ruma::{OwnedRoomOrAliasId, RoomOrAliasId}, Client, Room, RoomState};
use std::time::Duration;

const CALL: Duration = Duration::from_secs(30);

/// What the engine does with a room that was knocked on, given its state now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Still asking.
    Wait,
    /// Accepted (invite arrived): join it, the user already asked for that.
    Join,
    /// Someone else ended the request (kick or ban): tell the user.
    Declined,
    /// Joined, or withdrawn by the user: nothing to do.
    Done,
}

/// `by_other`: the last change of our membership was made by somebody else.
pub fn step(state: RoomState, by_other: bool) -> Step {
    match state {
        RoomState::Knocked => Step::Wait,
        RoomState::Invited => Step::Join,
        RoomState::Left | RoomState::Banned if by_other => Step::Declined,
        _ => Step::Done,
    }
}

/// Sends the request; `reason` empty counts as none. The room is `Knocked` in the SDK store when this returns.
pub async fn knock(client: &Client, account: matrix_domain::AccountId, target: &str, via: &[String], reason: Option<&str>) -> Result<RoomScope, OperationError> {
    let target = OwnedRoomOrAliasId::try_from(target.trim()).map_err(|_| OperationError::InvalidInput)?;
    let via = join_via(&target, via)?;
    let reason = reason.map(str::trim).filter(|r| !r.is_empty()).map(str::to_owned);
    let room = tokio::time::timeout(CALL, client.knock(target, reason, via))
        .await
        .map_err(|_| OperationError::Transport)?
        .map_err(|e| classify(&e))?;
    Ok(RoomScope { account_id: account, room_id: matrix_domain::RoomId::new(room.room_id().as_str()) })
}

/// Whether the room asks to be knocked on (`knock`, `knock_restricted`), from its public summary.
/// An error means «unknown»: the caller keeps the plain join.
pub async fn takes_knock(client: &Client, target: &str, via: &[String]) -> Result<bool, OperationError> {
    let target = <&RoomOrAliasId>::try_from(target.trim()).map_err(|_| OperationError::InvalidInput)?.to_owned();
    let via = join_via(&target, via)?;
    let preview = tokio::time::timeout(Duration::from_secs(15), client.get_room_preview(&target, via))
        .await
        .map_err(|_| OperationError::Transport)?
        .map_err(|e| classify(&e))?;
    Ok(preview.join_rule.is_some_and(|r| is_knock(&r)))
}

fn is_knock(rule: &matrix_sdk::ruma::room::JoinRuleSummary) -> bool {
    use matrix_sdk::ruma::room::JoinRuleSummary as R;
    matches!(rule, R::Knock | R::KnockRestricted(_))
}

/// Follows one request until it ends. Accepted: joins. Refused by someone else: the notice.
/// Lost at a restart (the invite then shows as a normal invitation).
pub async fn watch(room: Room, me: matrix_sdk::ruma::OwnedUserId, account: matrix_domain::AccountId) -> Option<OperationResult> {
    let mut changes = room.subscribe_info();
    loop {
        let by_other = match room.get_member_no_sync(&me).await {
            Ok(Some(m)) => m.event().sender() != me,
            _ => false,
        };
        match step(room.state(), by_other) {
            Step::Wait => {}
            Step::Join => {
                let _ = room.join().await;
                return None;
            }
            Step::Declined => {
                let scope = RoomScope { account_id: account, room_id: matrix_domain::RoomId::new(room.room_id().as_str()) };
                return Some(OperationResult::KnockDeclined { scope });
            }
            Step::Done => return None,
        }
        changes.next().await?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request_follows_the_room_state() {
        assert_eq!(step(RoomState::Knocked, false), Step::Wait);
        assert_eq!(step(RoomState::Invited, true), Step::Join);
        assert_eq!(step(RoomState::Joined, false), Step::Done);
        assert_eq!(step(RoomState::Left, true), Step::Declined);
        assert_eq!(step(RoomState::Banned, true), Step::Declined);
        assert_eq!(step(RoomState::Left, false), Step::Done, "withdrawn by the user: no notice");
    }

    #[test]
    fn only_knock_rules_ask_for_a_request() {
        use matrix_sdk::ruma::room::JoinRuleSummary as R;
        assert!(is_knock(&R::Knock));
        assert!(is_knock(&R::KnockRestricted(Default::default())));
        assert!(!is_knock(&R::Public) && !is_knock(&R::Invite));
    }
}
