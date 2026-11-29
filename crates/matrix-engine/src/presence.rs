//! Presence through the SDK: ours is the client-owned value (`Client::set_presence`, sent with every sync and,
//! immediately, to the endpoint); the others' is one `get_presence` call. A server with presence off gives an error
//! or an offline user with no last activity: both mean «nothing to show», never an error for the user.
use matrix_sdk::ruma::{
    OwnedUserId,
    api::client::presence::get_presence,
    presence::PresenceState,
};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Online,
    /// Epoch ms of the last activity.
    LastSeen(u64),
}

/// `None` when the server says nothing useful (presence disabled, or an offline user never seen).
pub fn classify(state: &PresenceState, last_active_ago: Option<Duration>, now_ms: u64) -> Option<Presence> {
    match state {
        // «Unavailable» is idle, still connected.
        PresenceState::Online | PresenceState::Unavailable => Some(Presence::Online),
        PresenceState::Offline => last_active_ago.map(|ago| Presence::LastSeen(now_ms.saturating_sub(ago.as_millis() as u64))),
        _ => None,
    }
}

/// The presence of `user`; any failure (endpoint off, forbidden, network) is `None`, without a log line.
pub(crate) async fn read(client: &matrix_sdk::Client, user: &str) -> Option<Presence> {
    let user: OwnedUserId = user.parse().ok()?;
    let answer = client.send(get_presence::v3::Request::new(user)).await.ok()?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as u64;
    classify(&answer.presence, answer.last_active_ago, now)
}

/// Our own presence: online only when the privacy option allows it, offline (not published as online) otherwise.
/// Errors are dropped: the next sync carries the same value anyway.
pub(crate) async fn publish(client: &matrix_sdk::Client, share_online: bool) {
    let _ = client.set_presence(if share_online { PresenceState::Online } else { PresenceState::Offline }, None, true).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_become_what_the_ui_shows() {
        let ago = Some(Duration::from_secs(90));
        assert_eq!(classify(&PresenceState::Online, None, 1_000_000), Some(Presence::Online));
        assert_eq!(classify(&PresenceState::Unavailable, ago, 1_000_000), Some(Presence::Online));
        assert_eq!(classify(&PresenceState::Offline, ago, 1_000_000), Some(Presence::LastSeen(910_000)));
        assert_eq!(classify(&PresenceState::Offline, Some(Duration::from_secs(5_000)), 1_000), Some(Presence::LastSeen(0)));
    }

    #[test]
    fn presence_off_on_the_server_shows_nothing() {
        // Synapse and Tuwunel with presence disabled answer offline with no last activity.
        assert_eq!(classify(&PresenceState::Offline, None, 1_000_000), None);
    }
}
