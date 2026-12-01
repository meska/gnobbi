//! Message search across every open account («Messaggi» of the room list, all rooms).
//!
//! Where the work happens: every open account has its own live worker whose client already holds the key of
//! its local index and whose room indexes are already open (the backfill opens them at start). Each worker
//! answers `OperationCommand::SearchAllMessages` from ITS OWN local index (`MessageSearch::everywhere`: debounce,
//! generation counter, abort of the previous search, 20 s timeout, 30 hits per room, read-only). So a search never
//! starts a client, never asks for a passphrase, never opens an index nobody had open, never touches the network,
//! and a parked account whose worker ended (iOS in the background) or failed simply answers `Error`/`Idle`.
//! This module only MERGES what the accounts answered; the term is never seen here and nothing here logs.
//!
//! Cost: no extra memory (no index is opened or kept by this module); CPU = one tantivy query per joined room
//! of each account, run by that account's own worker.
//!
//! STABLE TYPE for the UI: [`AccountHit`] (account id + the engine's `MessageHit`: room id, event id, `ts` in ms,
//! excerpt with highlight ranges, sender, thread root) and [`AccountResults`]. Avatar and colour of the account are
//! the app's own data about that account id (its session), not the engine's.
use crate::operations::{MessageHit, MessageSearchState};
use matrix_domain::AccountId;

/// One message found in the local index of `account`.
#[derive(Clone, PartialEq, Eq)]
pub struct AccountHit {
    pub account: AccountId,
    pub hit: MessageHit,
}

/// What the accounts have answered so far. `pending`: at least one account is still searching (show the rest).
#[derive(Clone, PartialEq, Eq, Default)]
pub struct AccountResults {
    pub hits: Vec<AccountHit>,
    pub pending: bool,
}

/// THE merge policy, in one place. Order: relevance (words of the term found in the excerpt), then newest first, then
/// the order the accounts were given in, then event id (so the order never flickers between two refreshes).
/// The same room seen by two accounts is listed ONCE PER ACCOUNT: tapping must switch to that account, and the
/// event may differ there (encryption, history access). To show one row instead, dedupe here by `(room_id, event_id)`
/// keeping the first account: nothing else changes.
pub fn merge(per_account: &[(AccountId, &[MessageHit])]) -> Vec<AccountHit> {
    let mut all: Vec<(usize, AccountHit)> = per_account
        .iter()
        .enumerate()
        .flat_map(|(order, (account, hits))| hits.iter().map(move |h| (order, AccountHit { account: *account, hit: h.clone() })))
        .collect();
    all.sort_by(|(oa, a), (ob, b)| {
        b.hit.matches.len().cmp(&a.hit.matches.len())
            .then(b.hit.ts.cmp(&a.hit.ts))
            .then(oa.cmp(ob))
            .then_with(|| a.hit.event_id.cmp(&b.hit.event_id))
    });
    all.into_iter().map(|(_, h)| h).collect()
}

/// The answers of the accounts (in a stable account order) as one list. An account that is `Idle`, in `Error`, or has
/// no answer is skipped silently; `Searching` only sets `pending`.
pub fn merge_states(answers: &[(AccountId, &MessageSearchState)]) -> AccountResults {
    let pending = answers.iter().any(|(_, s)| matches!(s, MessageSearchState::Searching { .. }));
    let hits: Vec<_> = answers
        .iter()
        .map(|(a, s)| (*a, match s { MessageSearchState::Results { hits, .. } => hits.as_slice(), _ => &[] }))
        .collect();
    AccountResults { hits: merge(&hits), pending }
}

#[cfg(test)]
#[path = "account_search_tests.rs"]
mod tests;
