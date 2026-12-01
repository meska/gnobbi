//! Join requests («knock») of a room, for the moderators: the SDK's `Room::subscribe_to_knock_requests` (which already
//! joins the seen ids kept in the local store) shown as `KnockRequestItem`s. Accept and decline go through `Moderate`.
use crate::operations::KnockRequestItem;

/// Who may review the requests: a joined room with a knock rule, and the right to invite (accept) and to kick (decline).
pub fn may_review(joined: bool, knock_rule: bool, can_invite: bool, can_kick: bool) -> bool {
    joined && knock_rule && can_invite && can_kick
}

/// Oldest first; the SDK promises no order. Requests without a time go last.
pub fn ordered(mut items: Vec<KnockRequestItem>) -> Vec<KnockRequestItem> {
    items.sort_by(|a, b| (a.ts.is_none(), a.ts, &a.user_id).cmp(&(b.ts.is_none(), b.ts, &b.user_id)));
    items
}

/// Requests the moderator has not seen yet: the badge.
pub fn unseen(items: &[KnockRequestItem]) -> usize {
    items.iter().filter(|i| !i.seen).count()
}

/// The users of the requests not seen yet, to mark as seen when the list is opened.
pub fn unseen_users(items: &[KnockRequestItem]) -> Vec<String> {
    items.iter().filter(|i| !i.seen).map(|i| i.user_id.clone()).collect()
}

#[cfg(feature = "sdk")]
pub use sdk::{Watch, mark_seen, open, still_knocking};

#[cfg(feature = "sdk")]
mod sdk {
    use super::*;
    use matrix_sdk::{Room, RoomState, ruma::OwnedUserId};
    use futures_util::StreamExt;
    use tokio::{sync::mpsc, task::AbortHandle};

    /// A request may be declined only while its author still knocks: a member who was accepted meanwhile is not kicked.
    pub fn still_knocking(member: Option<&matrix_sdk::ruma::events::room::member::MembershipState>) -> bool {
        matches!(member, Some(matrix_sdk::ruma::events::room::member::MembershipState::Knock))
    }

    /// One live subscription; dropping it stops both SDK tasks (the stream pump and the seen-ids cleanup).
    pub struct Watch {
        pub rx: mpsc::Receiver<Vec<KnockRequestItem>>,
        tasks: [AbortHandle; 2],
    }

    impl Drop for Watch {
        fn drop(&mut self) {
            self.tasks.iter().for_each(AbortHandle::abort);
        }
    }

    fn item(r: &matrix_sdk::room::knock_requests::KnockRequest) -> KnockRequestItem {
        let m = &r.member_info;
        let text = |s: &Option<String>| s.clone().filter(|s| !s.trim().is_empty());
        KnockRequestItem {
            event_id: r.event_id.to_string(),
            user_id: m.user_id.to_string(),
            name: text(&m.display_name).unwrap_or_else(|| m.user_id.to_string()),
            avatar: m.avatar_url.as_ref().map(ToString::to_string).filter(|s| !s.is_empty()),
            reason: text(&m.reason),
            ts: r.timestamp.map(u64::from),
            seen: r.is_seen,
        }
    }

    /// Starts watching `room`; `None` when the user may not review its requests or the SDK cannot subscribe.
    pub async fn open(room: &Room) -> Option<Watch> {
        let me = room.client().user_id()?.to_owned();
        let pl = room.power_levels().await.ok()?;
        let knock_rule = matches!(room.join_rule(), Some(matrix_sdk::ruma::events::room::join_rules::JoinRule::Knock | matrix_sdk::ruma::events::room::join_rules::JoinRule::KnockRestricted(_)));
        if !may_review(room.state() == RoomState::Joined, knock_rule, pl.user_can_invite(&me), pl.user_can_kick(&me)) {
            return None;
        }
        let (stream, cleanup) = room.subscribe_to_knock_requests().await.ok()?;
        let (tx, rx) = mpsc::channel(8);
        let pump = tokio::spawn(async move {
            let mut stream = Box::pin(stream);
            while let Some(requests) = stream.next().await {
                let items = ordered(requests.iter().map(item).collect());
                if tx.send(items).await.is_err() {
                    break;
                }
            }
        });
        Some(Watch { rx, tasks: [pump.abort_handle(), cleanup.abort_handle()] })
    }

    /// The SDK stores the ids; the stream then re-emits the requests with `seen = true`.
    pub async fn mark_seen(room: &Room, users: &[String]) {
        let users: Vec<OwnedUserId> = users.iter().filter_map(|u| OwnedUserId::try_from(u.as_str()).ok()).collect();
        if !users.is_empty() {
            let _ = room.mark_knock_requests_as_seen(&users).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(user: &str, ts: Option<u64>, seen: bool) -> KnockRequestItem {
        KnockRequestItem { event_id: format!("$e{user}"), user_id: user.into(), name: user.into(), avatar: None, reason: None, ts, seen }
    }

    #[test]
    fn review_needs_joined_knock_invite_and_kick() {
        assert!(may_review(true, true, true, true));
        for (j, k, i, kk) in [(false, true, true, true), (true, false, true, true), (true, true, false, true), (true, true, true, false)] {
            assert!(!may_review(j, k, i, kk));
        }
    }

    #[test]
    fn requests_are_oldest_first_and_without_time_last() {
        let out = ordered(vec![req("@c:x", None, false), req("@b:x", Some(20), false), req("@z:x", Some(10), false), req("@a:x", Some(10), false)]);
        let users: Vec<_> = out.iter().map(|i| i.user_id.as_str()).collect();
        assert_eq!(users, ["@a:x", "@z:x", "@b:x", "@c:x"]);
    }

    #[test]
    fn badge_counts_only_unseen_and_seen_marks_exactly_those() {
        let items = vec![req("@a:x", Some(1), true), req("@b:x", Some(2), false), req("@c:x", Some(3), false)];
        assert_eq!(unseen(&items), 2);
        assert_eq!(unseen_users(&items), ["@b:x", "@c:x"]);
        assert_eq!(unseen(&[req("@a:x", Some(1), true)]), 0);
        assert_eq!(unseen(&[]), 0);
    }

    #[cfg(feature = "sdk")]
    #[test]
    fn a_request_is_declined_only_while_the_user_still_knocks() {
        use matrix_sdk::ruma::events::room::member::MembershipState as M;
        assert!(still_knocking(Some(&M::Knock)));
        for gone in [M::Join, M::Invite, M::Leave, M::Ban] {
            assert!(!still_knocking(Some(&gone)));
        }
        assert!(!still_knocking(None));
    }
}
