//! The open room's threads, followed live: the server's list (`ThreadListService`) marked with the same
//! per-thread counters the room badge adds up (`thread_badge`).
use crate::history::HistoryEvent;
use crate::operations::OperationResult;
use crate::pinned::Following;
use crate::thread_badge::State;
use crate::threads::ThreadSummary;
use matrix_domain::{EventId, RoomScope};
use matrix_sdk::{Client, ruma::OwnedEventId};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use tokio::sync::broadcast::error::{RecvError::{Closed, Lagged}, TryRecvError::{Closed as TryClosed, Empty}};
use tokio::sync::mpsc::UnboundedSender;

const TICK: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThreadList {
    /// Newest activity first.
    pub threads: Vec<ThreadSummary>,
    /// Threads with something unread; `mentioned` of them name us.
    pub unread: u32,
    pub mentioned: u32,
    /// The server's list could not be read: `threads` is the last one that was.
    pub failed: bool,
}

/// The oldest of the newest `unread` replies of others.
pub(crate) fn first_unread(replies: &[HistoryEvent], unread: u64) -> Option<EventId> {
    let others = replies.iter().rev().filter(|r| !r.outgoing && !r.status);
    others.take(unread.try_into().unwrap_or(usize::MAX)).last().map(|r| r.event_id.clone())
}

/// `listed` marked with the badge's numbers, newest first.
pub(crate) fn project(listed: &[ThreadSummary], states: &BTreeMap<OwnedEventId, State>, failed: bool) -> ThreadList {
    let mut threads = listed.to_vec();
    for t in &mut threads {
        let state = states.iter().find(|(root, _)| root.as_str() == t.root.as_str()).map(|(_, s)| s);
        t.unread = state.is_some_and(|s| s.unread > 0);
        t.mention = state.is_some_and(|s| s.mentions > 0);
    }
    threads.sort_by(|a, b| (b.latest_ts_ms, b.root.as_str()).cmp(&(a.latest_ts_ms, a.root.as_str())));
    let count = |f: fn(&State) -> u64| states.values().filter(|s| f(s) > 0).count() as u32;
    ThreadList { threads, unread: count(|s| s.unread), mentioned: count(|s| s.mentions), failed }
}

/// Publishes the room's threads now and whenever a reply arrives or a thread is read, until dropped.
/// The server's list is asked again only when a thread moved.
pub(crate) fn follow(client: Client, account: matrix_domain::AccountId, scope: RoomScope, out: UnboundedSender<OperationResult>) -> Following {
    Following(tokio::spawn(async move {
        let Ok(room) = crate::read_progress::room_of(&client, account, &scope) else { return };
        let Some(events) = client.event_cache() else { return };
        let mut updates = events.subscribe_to_room_generic_updates();
        let (mut listed, mut seen, mut sent, mut failed_at) = (Vec::new(), None, None, None::<Instant>);
        loop {
            let states = crate::thread_badge::states(&room).await;
            if seen.as_ref() != Some(&states) || failed_at.is_some_and(|at| at.elapsed() >= RETRY) {
                let wanted: Vec<_> = states.iter().filter(|(_, s)| s.unread > 0).map(|(root, _)| root.clone()).collect();
                match crate::threads::list(&room, &wanted).await {
                    Ok(threads) => (listed, failed_at) = (threads, None),
                    Err(_) => failed_at = Some(Instant::now()),
                }
                seen = Some(states.clone());
            }
            let list = project(&listed, &states, failed_at.is_some());
            if sent.as_ref() != Some(&list) {
                if out.send(OperationResult::ThreadList { scope: scope.clone(), list: list.clone() }).is_err() {
                    return;
                }
                sent = Some(list);
            }
            // The tick catches what no cache update announces: a mute, another client's unthreaded receipt, a
            // root remembered after its events were applied.
            let changed = async {
                loop {
                    match updates.recv().await {
                        Ok(update) if update.room_id == room.room_id() => return true,
                        Ok(_) => {}
                        Err(Lagged(_)) => return true,
                        Err(Closed) => return false,
                    }
                }
            };
            if matches!(tokio::time::timeout(TICK, changed).await, Ok(false)) {
                return;
            }
            // One pass for a burst.
            tokio::time::sleep(Duration::from_millis(300)).await;
            while !matches!(updates.try_recv(), Err(Empty | TryClosed)) {}
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(id: &str, outgoing: bool) -> HistoryEvent {
        HistoryEvent {
            forwarded: false, poll: None, location: None, redacted: false, event_id: EventId::new(id), body: id.into(), outgoing, timestamp_ms: 0,
            sender: crate::history::HistorySender::new("@a:x.invalid", None), video: None, audio: None, styles: Vec::new(), mentions: Vec::new(),
            highlighted: false, thread: None, thread_root: None, reply_to: None, status: false, status_row: None, reactions: Vec::new(), utd: false,
            attachment_name: None, attachment_size: None, media: None,
        }
    }

    #[test]
    fn the_first_unread_is_the_oldest_of_the_newest_replies_of_others() {
        let rows = [reply("$1", false), reply("$2", false), reply("$mine", true), reply("$3", false)];
        let first = |n| first_unread(&rows, n).map(|id| id.as_str().to_owned());
        assert_eq!(first(0), None);
        assert_eq!(first(1).as_deref(), Some("$3"));
        assert_eq!(first(2).as_deref(), Some("$2"), "our own reply is not counted");
        assert_eq!(first(9).as_deref(), Some("$1"), "more unread than held: the oldest held");
    }
}
