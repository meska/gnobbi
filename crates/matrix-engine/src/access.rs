//! «Chi può entrare» di una stanza: regola di accesso letta e scritta con l'SDK.
//! `knock_restricted` non si offre finché non c'è la UI delle regole restricted.
use crate::operations::{AccessInfo, OperationError, VisibilityInfo};
use matrix_sdk::ruma::{api::client::room::Visibility, events::room::join_rules::JoinRule, events::StateEventType, RoomVersionId};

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
    let (room, can_change) = joined_room(client, account, scope).await?;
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

/// Joined room (or space) of `scope` and whether we may change its access: the one permission check of «Chi può entrare» and of the public listing.
async fn joined_room(client: &matrix_sdk::Client, account: matrix_domain::AccountId, scope: &matrix_domain::RoomScope) -> Result<(matrix_sdk::Room, bool), OperationError> {
    if scope.account_id != account {
        return Err(OperationError::WrongScope);
    }
    let id = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).map_err(|_| OperationError::WrongScope)?;
    let room = client.get_room(&id).filter(|r| r.state() == matrix_sdk::RoomState::Joined).ok_or(OperationError::Unavailable)?;
    let me = client.user_id().ok_or(OperationError::Unavailable)?;
    let can_change = room.power_levels().await.map_err(|_| OperationError::Unavailable)?.user_can_send_state(me, StateEventType::RoomJoinRules);
    Ok((room, can_change))
}

/// 403 stays `Forbidden` and a missing endpoint `NotFound`; anything else (and timeouts) is `Transport`, as for the access rule.
async fn timed<T>(f: impl std::future::Future<Output = matrix_sdk::Result<T>>) -> Result<T, OperationError> {
    tokio::time::timeout(std::time::Duration::from_secs(20), f).await.map_err(|_| OperationError::Transport)?.map_err(visibility_error)
}

fn visibility_error(error: matrix_sdk::Error) -> OperationError {
    match error.as_client_api_error().map(|e| e.status_code.as_u16()) {
        Some(403) => OperationError::Forbidden,
        Some(404 | 405) => OperationError::NotFound,
        _ => OperationError::Transport,
    }
}

/// Publication of a room or space in the server's public directory: read from the server (never kept locally);
/// `set` publishes (`true`) or unpublishes (`false`) first. `can_change` is the access permission and only while the rule is `public`.
/// Publishing under another rule is `InvalidInput`; unpublishing is always allowed to who may change access.
pub async fn visibility(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    scope: &matrix_domain::RoomScope,
    set: Option<bool>,
) -> Result<VisibilityInfo, OperationError> {
    let (room, may_change) = joined_room(client, account, scope).await?;
    let public = matches!(room.join_rule(), Some(JoinRule::Public));
    let settings = room.privacy_settings();
    if let Some(listed) = set {
        if !may_change {
            return Err(OperationError::Forbidden);
        }
        if listed && !public {
            return Err(OperationError::InvalidInput);
        }
        timed(settings.update_room_visibility(if listed { Visibility::Public } else { Visibility::Private })).await?;
    }
    let listed = timed(settings.get_room_visibility()).await? == Visibility::Public;
    Ok(VisibilityInfo { listed, can_change: may_change && public })
}
