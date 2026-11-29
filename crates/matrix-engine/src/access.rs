//! «Chi può entrare» di una stanza: regola di accesso letta e scritta con l'SDK.
//! `knock_restricted` non si offre finché non c'è la UI delle regole restricted.
use crate::operations::{AccessInfo, OperationError};
use matrix_sdk::ruma::{events::room::join_rules::JoinRule, events::StateEventType, RoomVersionId};

/// Regole che la versione della stanza permette; versione ignota o custom: solo le due sempre valide.
pub fn offered(version: Option<&RoomVersionId>) -> Vec<String> {
    let mut rules = vec!["public".to_owned(), "invite".to_owned()];
    if version.and_then(|v| v.rules()).is_some_and(|r| r.authorization.knocking) {
        rules.insert(1, "knock".to_owned());
    }
    rules
}

pub async fn access(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    scope: &matrix_domain::RoomScope,
    set: Option<&str>,
) -> Result<AccessInfo, OperationError> {
    if scope.account_id != account {
        return Err(OperationError::WrongScope);
    }
    let id = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).map_err(|_| OperationError::WrongScope)?;
    let room = client.get_room(&id).filter(|r| r.state() == matrix_sdk::RoomState::Joined).ok_or(OperationError::Unavailable)?;
    let me = client.user_id().ok_or(OperationError::Unavailable)?;
    let can_change = room.power_levels().await.map_err(|_| OperationError::Unavailable)?.user_can_send_state(me, StateEventType::RoomJoinRules);
    let offered = offered(room.version().as_ref());
    if let Some(rule) = set {
        if !can_change {
            return Err(OperationError::Forbidden);
        }
        if !offered.iter().any(|o| o == rule) {
            return Err(OperationError::InvalidInput);
        }
        let new = match rule {
            "public" => JoinRule::Public,
            "knock" => JoinRule::Knock,
            _ => JoinRule::Invite,
        };
        tokio::time::timeout(std::time::Duration::from_secs(20), room.privacy_settings().update_join_rule(new))
            .await
            .map_err(|_| OperationError::Transport)?
            .map_err(|_| OperationError::Transport)?;
    }
    // After a write the synced state is stale: report what was just written.
    let current = match set {
        Some(rule) => rule.to_owned(),
        None => room.join_rule().map(|r| r.as_str().to_owned()).unwrap_or_default(),
    };
    Ok(AccessInfo { current, offered, can_change })
}
