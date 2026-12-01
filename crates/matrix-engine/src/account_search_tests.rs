use super::*;
use crate::operations::MessageSource;
use serde_json::json;

const A: AccountId = AccountId::new(1);
const B: AccountId = AccountId::new(2);


/// A synthetic account index: the hits of `term` among the given (event id, ts, body) messages of one room.
fn index(room: &str, term: &str, messages: &[(&str, u64, &str)]) -> MessageSearchState {
    let events: Vec<_> = messages
        .iter()
        .map(|(id, ts, body)| json!({"type":"m.room.message","event_id":id,"sender":"@x:s","origin_server_ts":ts,"content":{"msgtype":"m.text","body":body}}))
        .collect();
    let mut hits = crate::message_search::local_hits(&events, term);
    hits.iter_mut().for_each(|h| h.room_id = room.to_owned());
    if hits.is_empty() {
        MessageSearchState::NoResults { term: term.to_owned(), source: MessageSource::LocalCache }
    } else {
        MessageSearchState::Results { term: term.to_owned(), source: MessageSource::LocalCache, hits, more: crate::operations::MoreHits::None, partial: false }
    }
}

fn ids(r: &AccountResults) -> Vec<(u64, &str)> {
    r.hits.iter().map(|h| (h.account.as_u64(), h.hit.event_id.as_str())).collect()
}

#[test]
fn term_in_both_accounts_is_listed_per_account_newest_first_with_its_account() {
    let a = index("!dm:s", "ciao", &[("$a1", 10, "ciao"), ("$a2", 30, "ciao")]);
    let b = index("!dm:s", "ciao", &[("$b1", 20, "ciao"), ("$a2", 30, "ciao")]);
    let r = merge_states(&[(A, &a), (B, &b)]);
    // Same room and event seen by both accounts: one row per account, account order on a tie.
    assert_eq!(ids(&r), [(1, "$a2"), (2, "$a2"), (2, "$b1"), (1, "$a1")]);
    assert!(!r.pending);
}

#[test]
fn term_in_one_account_only() {
    let a = index("!r:s", "ciao", &[("$a1", 10, "altro")]);
    let b = index("!r:s", "ciao", &[("$b1", 20, "ciao")]);
    assert_eq!(ids(&merge_states(&[(A, &a), (B, &b)])), [(2, "$b1")]);
}

#[test]
fn term_in_no_account() {
    let a = index("!r:s", "zzz", &[("$a1", 10, "altro")]);
    let b = index("!r:s", "zzz", &[("$b1", 20, "niente")]);
    assert!(merge_states(&[(A, &a), (B, &b)]).hits.is_empty());
}

#[test]
fn an_account_whose_index_cannot_be_opened_is_skipped_and_the_others_answer() {
    let a = MessageSearchState::Error { term: "ciao".into() };
    let idle = MessageSearchState::Idle;
    let b = index("!r:s", "ciao", &[("$b1", 20, "ciao")]);
    let r = merge_states(&[(A, &a), (B, &b), (AccountId::new(3), &idle)]);
    assert_eq!(ids(&r), [(2, "$b1")]);
    assert!(!r.pending);
}

#[test]
fn a_searching_account_only_marks_the_answer_pending() {
    let a = MessageSearchState::Searching { term: "ciao".into() };
    let b = index("!r:s", "ciao", &[("$b1", 20, "ciao")]);
    let r = merge_states(&[(A, &a), (B, &b)]);
    assert!(r.pending);
    assert_eq!(ids(&r), [(2, "$b1")]);
}

#[test]
fn relevance_comes_before_recency() {
    let a = index("!r:s", "ciao", &[("$old", 10, "ciao ciao ciao")]);
    let b = index("!r:s", "ciao", &[("$new", 99, "ciao")]);
    assert_eq!(ids(&merge_states(&[(A, &a), (B, &b)])), [(1, "$old"), (2, "$new")]);
}
