//! Who voted what in a poll, for the UI.
//!
//! SDK first: `matrix-sdk-ui` already aggregates the `m.poll.response` events (`PollState::results()`:
//! last response of each user wins, spoiled votes and votes after the end dropped, selections capped
//! at `max_selections`) and exposes `PollResult::votes`, option id -> voters. This module only maps
//! that result into the view-model below and resolves the room-member profile of each voter.
//!
//! Contract (shared with the UI):
//! - `PollVotesViewModel { question, undisclosed, multiple_choice, total_votes, options }`
//! - `total_votes` = distinct users with a counted vote (a multiple-choice voter counts once).
//! - `PollOptionVotes { id, text, vote_count, percentage, voters }`, options in start-event order;
//!   `vote_count` = users who picked the option; `percentage` = `vote_count / total_votes * 100`
//!   (0.0 with no voters); `voters` sorted by user id, EMPTY for an undisclosed poll
//!   (counts only, even after the end).
//! - `PollVoter { user_id, display_name, avatar_url }`: profile from the room member, `None` when unknown.
//! - Updates: `poll_votes_updates` yields a new view-model whenever the votes of the poll change.
//! Private user data: never log.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use futures_util::{Stream, StreamExt};
use matrix_sdk::ruma::{
    EventId, OwnedEventId, OwnedMxcUri, OwnedUserId, UserId, events::poll::start::PollKind,
};
use matrix_sdk_ui::timeline::{MsgLikeKind, PollResult, Timeline, TimelineItemContent};

#[derive(Clone, Debug, PartialEq)]
pub struct PollVotesViewModel {
    pub question: String,
    pub undisclosed: bool,
    pub multiple_choice: bool,
    pub total_votes: u32,
    pub options: Vec<PollOptionVotes>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PollOptionVotes {
    pub id: String,
    pub text: String,
    pub vote_count: u32,
    pub percentage: f32,
    pub voters: Vec<PollVoter>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PollVoter {
    pub user_id: OwnedUserId,
    pub display_name: Option<String>,
    pub avatar_url: Option<OwnedMxcUri>,
}

type Profile = (Option<String>, Option<OwnedMxcUri>);

/// Pure mapping, split from `view_model` because the SDK's `PollResultAnswer` cannot be named in a test.
pub(crate) fn view_model_from_parts<'a>(
    question: &str,
    kind: &PollKind,
    max_selections: u64,
    answers: impl Iterator<Item = (&'a str, &'a str)>,
    votes: &HashMap<String, Vec<String>>,
    profile: impl Fn(&UserId) -> Profile,
) -> PollVotesViewModel {
    let undisclosed = *kind != PollKind::Disclosed;
    let mut distinct = std::collections::HashSet::new();
    let mut options: Vec<_> = answers
        .map(|(id, text)| {
            let mut who: Vec<OwnedUserId> =
                votes.get(id).into_iter().flatten().filter_map(|u| UserId::parse(u).ok()).collect();
            who.sort();
            distinct.extend(who.iter().cloned());
            PollOptionVotes {
                id: id.to_owned(),
                text: text.to_owned(),
                vote_count: who.len() as u32,
                percentage: 0.0,
                voters: if undisclosed {
                    Vec::new()
                } else {
                    who.into_iter()
                        .map(|user_id| {
                            let (display_name, avatar_url) = profile(&user_id);
                            PollVoter { user_id, display_name, avatar_url }
                        })
                        .collect()
                },
            }
        })
        .collect();
    let total_votes = distinct.len() as u32;
    for o in &mut options {
        if total_votes > 0 {
            o.percentage = o.vote_count as f32 / total_votes as f32 * 100.0;
        }
    }
    PollVotesViewModel { question: question.to_owned(), undisclosed, multiple_choice: max_selections > 1, total_votes, options }
}

/// View-model of an SDK poll result; member profiles come from the room (no network).
pub async fn view_model(room: &matrix_sdk::Room, r: &PollResult) -> PollVotesViewModel {
    let mut profiles: BTreeMap<OwnedUserId, Profile> = BTreeMap::new();
    if r.kind == PollKind::Disclosed {
        for u in r.votes.values().flatten().filter_map(|u| UserId::parse(u).ok()) {
            if !profiles.contains_key(&u) {
                let m = room.get_member_no_sync(&u).await.ok().flatten();
                let p = (m.as_ref().and_then(|m| m.display_name().map(str::to_owned)), m.and_then(|m| m.avatar_url().map(ToOwned::to_owned)));
                profiles.insert(u, p);
            }
        }
    }
    let votes: HashMap<String, Vec<String>> = r.votes.iter().map(|(k, v)| (k.clone(), v.iter().map(ToString::to_string).collect())).collect();
    view_model_from_parts(
        &r.question,
        &r.kind,
        r.max_selections,
        r.answers.iter().map(|a| (a.id.as_str(), a.text.as_str())),
        &votes,
        |u| profiles.get(u).cloned().unwrap_or_default(),
    )
}

/// Current view-model of the poll `event_id`; `None` when the event is not a poll of this timeline.
pub async fn poll_votes(room: &matrix_sdk::Room, timeline: &Timeline, event_id: &EventId) -> Option<PollVotesViewModel> {
    let item = timeline.item_by_event_id(event_id).await?;
    let TimelineItemContent::MsgLike(m) = item.content() else { return None };
    let MsgLikeKind::Poll(state) = &m.kind else { return None };
    Some(view_model(room, &state.results()).await)
}

/// `poll_votes` for the room of `scope` (a joined room of this account) and the event id as the UI holds it.
pub(crate) async fn poll_votes_in(
    client: &matrix_sdk::Client,
    timelines: &crate::room_sync::Timelines,
    account: matrix_domain::AccountId,
    scope: &matrix_domain::RoomScope,
    event_id: &str,
) -> Option<PollVotesViewModel> {
    if scope.account_id != account {
        return None;
    }
    let room = client.get_room(matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).ok()?.as_ref())?;
    let timeline = timelines.get(&room).await.ok()?;
    poll_votes(&room, &timeline, &EventId::parse(event_id).ok()?).await
}

/// New view-model each time the votes of the poll change (the SDK timeline re-aggregates on every
/// `m.poll.response`, edit and end). Ends when the timeline is dropped.
pub async fn poll_votes_updates(
    room: matrix_sdk::Room,
    timeline: Arc<Timeline>,
    event_id: OwnedEventId,
) -> impl Stream<Item = PollVotesViewModel> {
    let (_, updates) = timeline.subscribe().await;
    let last: Arc<std::sync::Mutex<Option<PollVotesViewModel>>> = Arc::default();
    updates.filter_map(move |_| {
        let (room, timeline, event_id, last) = (room.clone(), timeline.clone(), event_id.clone(), last.clone());
        async move {
            let now = poll_votes(&room, &timeline, &event_id).await?;
            let mut last = last.lock().ok()?;
            (last.as_ref() != Some(&now)).then(|| {
                *last = Some(now.clone());
                now
            })
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_sdk::ruma::{
        MilliSecondsSinceUnixEpoch, event_id, mxc_uri, uint,
        events::poll::{
            compile_unstable_poll_results, unstable_response::UnstablePollResponseEventContent, PollResponseData,
        },
    };
    use matrix_domain::PollDraft;

    /// Real start event (the one we send) and real `m.poll.response` contents, aggregated by the
    /// same ruma function the SDK timeline uses, then mapped like `PollState::results()` does.
    fn model(multiple: bool, disclosed: bool, responses: &[(&str, u64, &[&str])]) -> PollVotesViewModel {
        let draft = PollDraft {
            question: "Dove?".into(),
            answers: vec!["Mare".into(), "Monti".into(), "Lago".into()],
            multiple,
            disclosed,
        };
        let block = crate::sending::poll_start(&draft).poll_start().clone();
        let contents: Vec<_> = responses
            .iter()
            .map(|(u, ts, ans)| {
                let c = UnstablePollResponseEventContent::new(ans.iter().map(|a| a.to_string()).collect(), event_id!("$poll").to_owned());
                (UserId::parse(*u).unwrap(), *ts, c.poll_response.answers)
            })
            .collect();
        let results = compile_unstable_poll_results(
            &block,
            contents.iter().map(|(u, ts, a)| PollResponseData {
                sender: u,
                origin_server_ts: MilliSecondsSinceUnixEpoch(uint!(0) + (*ts).try_into().unwrap()),
                selections: a,
            }),
            None,
        );
        let votes: HashMap<String, Vec<String>> =
            results.iter().map(|(a, u)| ((*a).to_owned(), u.iter().map(|u| u.to_string()).collect())).collect();
        view_model_from_parts(
            &block.question.text,
            &block.kind,
            block.max_selections.into(),
            block.answers.iter().map(|a| (a.id.as_str(), a.text.as_str())),
            &votes,
            |u| (u.localpart().eq("anna").then(|| "Anna".to_owned()), u.localpart().eq("anna").then(|| mxc_uri!("mxc://x/a").to_owned())),
        )
    }

    fn who(o: &PollOptionVotes) -> Vec<&str> {
        o.voters.iter().map(|v| v.user_id.as_str()).collect()
    }

    #[test]
    fn single_choice_voters_percentages_and_profile() {
        let m = model(false, true, &[("@anna:x", 1, &["1"]), ("@bob:x", 2, &["1"]), ("@carl:x", 3, &["2"])]);
        assert_eq!((m.question.as_str(), m.undisclosed, m.multiple_choice, m.total_votes), ("Dove?", false, false, 3));
        assert_eq!(m.options.iter().map(|o| (o.id.as_str(), o.text.as_str(), o.vote_count)).collect::<Vec<_>>(), [("1", "Mare", 2), ("2", "Monti", 1), ("3", "Lago", 0)]);
        assert_eq!(who(&m.options[0]), ["@anna:x", "@bob:x"]);
        assert!((m.options[0].percentage - 66.666_67).abs() < 1e-3 && (m.options[1].percentage - 33.333_34).abs() < 1e-3);
        assert_eq!(m.options[2].percentage, 0.0);
        let anna = &m.options[0].voters[0];
        assert_eq!((anna.display_name.as_deref(), anna.avatar_url.as_deref().map(|u| u.as_str())), (Some("Anna"), Some("mxc://x/a")));
        assert_eq!(m.options[0].voters[1].display_name, None);
    }

    #[test]
    fn multiple_choice_counts_a_voter_once_in_the_total() {
        let m = model(true, true, &[("@anna:x", 1, &["1", "3"]), ("@bob:x", 2, &["3"])]);
        assert!(m.multiple_choice);
        assert_eq!(m.total_votes, 2);
        assert_eq!(m.options.iter().map(|o| o.vote_count).collect::<Vec<_>>(), [1, 0, 2]);
        assert_eq!((m.options[0].percentage, m.options[2].percentage), (50.0, 100.0));
        assert_eq!(who(&m.options[2]), ["@anna:x", "@bob:x"]);
    }

    #[test]
    fn changed_vote_only_the_last_counts() {
        let m = model(false, true, &[("@anna:x", 1, &["1"]), ("@bob:x", 2, &["1"]), ("@anna:x", 5, &["2"])]);
        assert_eq!(m.total_votes, 2);
        assert_eq!((who(&m.options[0]), who(&m.options[1])), (vec!["@bob:x"], vec!["@anna:x"]));
        // arrival order must not matter: the later timestamp wins
        let m = model(false, true, &[("@anna:x", 5, &["2"]), ("@anna:x", 1, &["1"])]);
        assert_eq!((m.options[0].vote_count, m.options[1].vote_count), (0, 1));
    }

    #[test]
    fn undisclosed_poll_has_counts_but_no_voters() {
        let m = model(false, false, &[("@anna:x", 1, &["1"]), ("@bob:x", 2, &["1"])]);
        assert!(m.undisclosed);
        assert_eq!((m.total_votes, m.options[0].vote_count, m.options[0].percentage), (2, 2, 100.0));
        assert!(m.options.iter().all(|o| o.voters.is_empty()));
    }

    #[test]
    fn no_votes_is_all_zero() {
        let m = model(false, true, &[]);
        assert_eq!(m.total_votes, 0);
        assert!(m.options.iter().all(|o| o.vote_count == 0 && o.percentage == 0.0 && o.voters.is_empty()));
    }

    #[test]
    fn unknown_option_spoils_the_vote() {
        let m = model(false, true, &[("@anna:x", 1, &["9"])]);
        assert_eq!(m.total_votes, 0);
    }
}
