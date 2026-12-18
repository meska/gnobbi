//! Exact public receipt markers, not inferred reading of earlier events.
use matrix_domain::EventId;

/// shortcut: rooms above this get no reader circles, when a cheaper per-room receipt query exists lift it.
pub const MAX_RECEIPT_ROOM: u64 = 30;

#[derive(Clone, PartialEq, Eq)]
pub struct PublicReadReceipt {
    pub event_id: EventId,
    pub readers: u64,
    /// Who the markers on this event belong to, oldest read first (own user excluded).
    pub users: Vec<crate::history::HistorySender>,
    /// `ts` of each marker (ms since epoch), same order as `users`; the server may omit it.
    pub times: Vec<Option<u64>>,
}

/// How many readers a list shows before the «+N» of the rest.
pub const READERS_SHOWN: usize = 8;

/// Readers (user, ts), newest first; the ones without ts go last, in their given order.
pub fn newest_first<T>(mut readers: Vec<(T, Option<u64>)>) -> Vec<(T, Option<u64>)> {
    readers.sort_by(|a, b| b.1.is_some().cmp(&a.1.is_some()).then(b.1.cmp(&a.1)));
    readers
}

/// The first `READERS_SHOWN` readers and how many are left out (the «+N»).
pub fn shown_and_rest<T>(readers: &[T]) -> (&[T], usize) {
    let n = readers.len().min(READERS_SHOWN);
    (&readers[..n], readers.len() - n)
}

/// Peers of an SDK item's receipts (`m.read` and `m.read.private`), oldest first, as (user, ts).
#[cfg(feature = "sdk")]
pub(crate) fn peer_readers<'a>(
    receipts: impl IntoIterator<Item = (&'a matrix_sdk::ruma::OwnedUserId, &'a matrix_sdk::ruma::events::receipt::Receipt)>,
    own_user: &str,
) -> Vec<(&'a matrix_sdk::ruma::OwnedUserId, Option<u64>)> {
    let mut out: Vec<_> = receipts.into_iter().filter(|(u, _)| u.as_str() != own_user).map(|(u, r)| (u, r.ts.map(|t| u64::from(t.0)))).collect();
    out.sort_by_key(|(_, ts)| *ts);
    out
}

/// Other people's public read markers from the SDK Timeline items (the SDK folds threads into
/// the main view and keeps only each user's newest marker); `own_user` is not a peer.
#[cfg(feature = "sdk")]
pub(crate) async fn peer_receipts(
    timeline: &matrix_sdk_ui::timeline::Timeline,
    own_user: &str,
) -> Vec<PublicReadReceipt> {
    let mut out = Vec::new();
    for item in timeline.items().await.iter() {
        let Some(event) = item.as_event() else {
            continue;
        };
        let Some(id) = event.event_id() else {
            continue;
        };
        // The peer's marker may sit on their own newer event (reply, or reading up to it): it still covers earlier rows.
        let readers = peer_readers(event.read_receipts(), own_user);
        if readers.is_empty() {
            continue;
        }
        let mut users = Vec::new();
        for (user, _) in &readers {
            users.push(crate::room_sync::history_sender(timeline.room(), user).await);
        }
        let times = readers.iter().map(|(_, ts)| *ts).collect();
        out.push(PublicReadReceipt { event_id: EventId::new(id.to_string()), readers: users.len() as u64, users, times });
    }
    out
}

/// What the user can see right now; receipts leave only when the newest message is really in view.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ReadVisibility {
    pub window_focused: bool,
    pub room_foreground: bool,
    /// Pixels between the viewport bottom and the end of the timeline.
    pub bottom_gap_px: f32,
    /// «Conferme di lettura» setting: off sends the private receipt instead of the public one.
    pub public_receipts: bool,
}

impl ReadVisibility {
    /// Further than this from the bottom, the newest message is not in view.
    pub const NEAR_BOTTOM_PX: f32 = 200.0;

    pub fn sees_last_message(&self) -> bool {
        self.window_focused && self.room_foreground && self.bottom_gap_px <= Self::NEAR_BOTTOM_PX
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readers_are_newest_first_without_ts_last_and_cut_to_eight_plus_rest() {
        let list = newest_first(vec![("a", None), ("b", Some(10)), ("c", Some(30)), ("d", None), ("e", Some(20))]);
        assert_eq!(list, [("c", Some(30)), ("e", Some(20)), ("b", Some(10)), ("a", None), ("d", None)]);
        assert_eq!(shown_and_rest(&list), (&list[..], 0));
        let many: Vec<_> = (0..11).collect();
        let (shown, rest) = shown_and_rest(&many);
        assert_eq!((shown.len(), rest), (8, 3));
        assert_eq!(shown_and_rest::<u8>(&[]), (&[][..], 0));
    }

    #[cfg(feature = "sdk")]
    #[test]
    fn sdk_receipts_give_peer_with_ts_and_a_missing_ts_stays() {
        use matrix_sdk::ruma::{MilliSecondsSinceUnixEpoch as Ms, OwnedUserId, UInt, events::receipt::Receipt, user_id};
        let at = |t: Option<u32>| { let mut r = Receipt::default(); r.ts = t.map(|t| Ms(UInt::from(t))); r };
        let map: std::collections::BTreeMap<OwnedUserId, Receipt> = [
            (user_id!("@me:t").to_owned(), at(Some(5))),
            (user_id!("@bob:t").to_owned(), at(Some(200))),
            (user_id!("@amy:t").to_owned(), at(None)),
            (user_id!("@cy:t").to_owned(), at(Some(100))),
        ].into();
        let got: Vec<_> = peer_readers(&map, "@me:t").into_iter().map(|(u, t)| (u.as_str(), t)).collect();
        assert_eq!(got, [("@amy:t", None), ("@cy:t", Some(100)), ("@bob:t", Some(200))]);
        let newest: Vec<_> = newest_first(got).into_iter().map(|(u, _)| u).collect();
        assert_eq!(newest, ["@bob:t", "@cy:t", "@amy:t"]);
    }

    #[test]
    fn last_message_is_seen_only_with_focus_foreground_room_and_timeline_near_bottom() {
        let seen = ReadVisibility {
            window_focused: true,
            room_foreground: true,
            bottom_gap_px: 0.0,
            public_receipts: true,
        };
        assert!(seen.sees_last_message());
        assert!(
            ReadVisibility {
                bottom_gap_px: ReadVisibility::NEAR_BOTTOM_PX,
                ..seen
            }
            .sees_last_message()
        );
        for hidden in [
            ReadVisibility {
                window_focused: false,
                ..seen
            },
            ReadVisibility {
                room_foreground: false,
                ..seen
            },
            ReadVisibility {
                bottom_gap_px: 5000.0,
                ..seen
            },
        ] {
            assert!(!hidden.sees_last_message());
        }
    }
}
