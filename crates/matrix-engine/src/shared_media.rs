//! The «Media, file e link» tabs of a room: its history paged back with the SDK's `Room::messages`.
//! An unencrypted room lets the server drop what is not a message with a URL (`contains_url`); an encrypted room has the URL
//! inside the ciphertext, so its decrypted pages are filtered here. The Links tab always reads the body. One pass reads at most
//! `PASS_PAGES` pages and then stops until the next ask, so nothing loops until the room ends.
use crate::operations::{MoreHits, SharedItem, SharedJump, SharedKind, SharedLive, SharedState, SharedTab};
use matrix_sdk::{Client, ruma::{OwnedRoomId, api::client::filter::{RoomEventFilter, UrlFilter}}};
use serde_json::Value;
use std::{
    collections::HashSet,
    future::Future,
    sync::{Arc, Mutex},
};
use tokio::{sync::watch, task::JoinHandle};

#[cfg(test)]
#[path = "shared_media_tests.rs"]
mod tests;

/// Events asked for per page.
pub const PAGE_EVENTS: u32 = 50;
/// Pages one pass reads at most, whatever it finds.
pub const PASS_PAGES: usize = 10;
/// A pass stops as soon as it has this many items.
pub const PASS_ITEMS: usize = 30;

fn is_edit(event: &Value) -> bool {
    event["content"]["m.relates_to"]["rel_type"] == "m.replace"
}

/// Characters of a message kept on the Links tab: the rest is never shown and a body can be 64 KB.
const LINK_TEXT_CHARS: usize = 200;

/// The first web address in `body`. Not `matrix_desktop::links::message_links`: that one decides what is clickable in the chat, this
/// one what the Links tab lists, so edge cases (`http://a`, a trailing parenthesis) can differ. shortcut: unaligned, align if reported.
/// (`http(s)://`, without the punctuation around it).
fn first_url(body: &str) -> Option<&str> {
    body.split_whitespace()
        .map(|w| w.trim_matches(|c: char| "()[]<>\"'.,;!".contains(c)))
        .find(|w| {
            let lower = w.get(..8).unwrap_or(w).to_ascii_lowercase();
            (lower.starts_with("http://") || lower.starts_with("https://")) && w.len() > 8
        })
}

/// What `event` is on `tab`, if anything. Redacted messages and edits are never listed.
pub fn classify(tab: SharedTab, event: &Value) -> Option<SharedItem> {
    if is_edit(event) || !event["unsigned"]["redacted_because"].is_null() {
        return None;
    }
    let content = &event["content"];
    // A sticker is an event type of its own, with no `msgtype`: it is listed with the pictures.
    let msgtype = match event["type"].as_str()? {
        "m.room.message" => content["msgtype"].as_str()?,
        "m.sticker" => "m.sticker",
        _ => return None,
    };
    let info = &content["info"];
    let body = content["body"].as_str()?;
    let (kind, name, url) = match (tab, msgtype) {
        (SharedTab::Media, "m.image" | "m.sticker") => (SharedKind::Image, None, None),
        (SharedTab::Media, "m.video") => (SharedKind::Video, None, None),
        (SharedTab::Files, "m.file") => (SharedKind::File, None, None),
        // A voice note is a message, not a file.
        (SharedTab::Files, "m.audio") if content.get("org.matrix.msc3245.voice").is_none() => (SharedKind::File, None, None),
        (SharedTab::Links, "m.text" | "m.notice" | "m.emote") => (SharedKind::Link, Some(body.chars().take(LINK_TEXT_CHARS).collect()), Some(first_url(body)?.to_owned())),
        _ => return None,
    };
    // With a `filename` the body is the caption (MSC2530).
    let name = name.unwrap_or_else(|| content["filename"].as_str().unwrap_or(body).to_owned());
    Some(SharedItem {
        event_id: event["event_id"].as_str()?.to_owned(),
        kind,
        sender: event["sender"].as_str()?.to_owned(),
        sender_name: String::new(),
        ts: event["origin_server_ts"].as_u64()?,
        name,
        size: info["size"].as_u64(),
        duration_ms: info["duration"].as_u64(),
        url,
        thread_root: (content["m.relates_to"]["rel_type"] == "m.thread").then(|| content["m.relates_to"]["event_id"].as_str().map(str::to_owned)).flatten(),
    })
}

/// What the server is asked to drop. `encrypted`: nothing (the type and the URL are hidden in the ciphertext).
pub fn filter(tab: SharedTab, encrypted: bool) -> RoomEventFilter {
    let mut filter = RoomEventFilter::default();
    if !encrypted {
        let mut types = vec!["m.room.message".to_owned()];
        if tab == SharedTab::Media {
            types.push("m.sticker".to_owned());
        }
        filter.types = Some(types);
        if tab != SharedTab::Links {
            filter.url_filter = Some(UrlFilter::EventsWithUrl);
        }
    }
    filter
}

/// One pass over the history: `fetch(from)` answers a page of events and the token of the next one (none at the room's start).
/// Reads pages until `PASS_ITEMS` items are found, the room starts or `PASS_PAGES` pages are read.
pub async fn pass<F, Fut>(tab: SharedTab, mut from: Option<String>, mut fetch: F) -> Result<(Vec<SharedItem>, Option<String>, bool), ()>
where
    F: FnMut(Option<String>) -> Fut,
    Fut: Future<Output = Result<(Vec<Value>, Option<String>), ()>>,
{
    let mut items = Vec::new();
    for _ in 0..PASS_PAGES {
        let (events, next) = fetch(from.clone()).await?;
        items.extend(events.iter().filter_map(|e| classify(tab, e)));
        match next {
            None => return Ok((items, None, true)),
            Some(next) => from = Some(next),
        }
        if items.len() >= PASS_ITEMS {
            break;
        }
    }
    Ok((items, from, false))
}

#[derive(Default)]
struct Paging {
    items: Vec<SharedItem>,
    next: Option<String>,
    done: bool,
    /// The older side's state; `done` wins over it.
    more: MoreHits,
    /// A list opened on a date: its newer side.
    jump: Option<SharedJump>,
    /// Opened on a date and the server not yet asked where it is.
    unanchored: bool,
    /// The ids held before a sync gap not yet read over (a list opened on a date that holds the live end).
    gap: Option<HashSet<String>>,
}

impl Paging {
    /// Live items do not belong to a list that stops short of the live end: they would leave a hole under them.
    fn detached(&self) -> bool {
        self.unanchored || self.jump.as_ref().is_some_and(|j| j.newer.is_some())
    }

    /// Opened on a date and holding the live end. Nobody opens it again after a gap, as a normal list is.
    fn dated_live(&self) -> bool {
        self.jump.is_some() && !self.detached()
    }

    /// Notes what is held before a gap; a gap already noted and not read over keeps its own.
    fn mark_gap(&mut self) {
        let items = &self.items;
        self.gap.get_or_insert_with(|| items.iter().map(|i| i.event_id.clone()).collect());
    }
}

pub struct SharedMedia {
    client: Client,
    room_id: OwnedRoomId,
    tab: SharedTab,
    paging: Arc<Mutex<Paging>>,
    tx: Arc<watch::Sender<SharedState>>,
    older: Option<JoinHandle<()>>,
    ahead: Option<JoinHandle<()>>,
}

fn state(p: &Paging) -> SharedState {
    SharedState { items: p.items.clone(), more: if p.done { MoreHits::None } else { p.more }, next: p.next.clone(), jump: p.jump.clone() }
}

/// Changes the paging and publishes it in one step, so the two sides never overwrite each other with a stale snapshot.
fn publish(paging: &Mutex<Paging>, tx: &watch::Sender<SharedState>, change: impl FnOnce(&mut Paging)) {
    let mut p = paging.lock().unwrap();
    change(&mut p);
    tx.send_replace(state(&p));
}

const TABS: [SharedTab; 3] = [SharedTab::Media, SharedTab::Files, SharedTab::Links];

/// What the sync's `events` of one room mean for its lists. An event that could not be decrypted may be a media: the lists go stale.
pub fn live_of(limited: bool, events: &[Value]) -> SharedLive {
    let mut live = SharedLive { stale: limited, ..Default::default() };
    for e in events {
        match e["type"].as_str() {
            Some("m.room.redaction") => live.redacted.extend(e["redacts"].as_str().or(e["content"]["redacts"].as_str()).map(str::to_owned)),
            Some("m.room.encrypted") => live.stale = true,
            _ => live.added.extend(TABS.into_iter().filter_map(|t| classify(t, e).map(|i| (t, i)))),
        }
    }
    live
}

/// `live` over the held list of `tab`: redacted items leave, new ones go in by time (the newest in front). True when the list changed.
pub fn apply_live(items: &mut Vec<SharedItem>, tab: SharedTab, live: &SharedLive) -> bool {
    let before = items.len();
    items.retain(|i| !live.redacted.contains(&i.event_id));
    let mut changed = items.len() != before;
    for (_, new) in live.added.iter().filter(|(t, _)| *t == tab) {
        if items.iter().any(|i| i.event_id == new.event_id) {
            continue;
        }
        items.insert(items.iter().position(|i| i.ts <= new.ts).unwrap_or(items.len()), new.clone());
        changed = true;
    }
    changed
}

/// The news of one sync for the rooms in `watched`; a lagging receiver (`updates` = None) or a left room makes them all stale.
pub async fn live_updates(client: &Client, updates: Option<&matrix_sdk::sync::RoomUpdates>, watched: &std::collections::HashSet<OwnedRoomId>) -> Vec<(OwnedRoomId, SharedLive)> {
    let Some(updates) = updates else { return watched.iter().map(|r| (r.clone(), SharedLive { stale: true, ..Default::default() })).collect() };
    let mut found: Vec<_> = updates.left.keys().filter(|r| watched.contains(*r)).map(|r| (r.clone(), SharedLive { stale: true, ..Default::default() })).collect();
    for (id, update) in updates.joined.iter().filter(|(id, _)| watched.contains(*id)) {
        let events: Vec<Value> = update.timeline.events.iter().filter_map(|e| serde_json::from_str(e.raw().json().get()).ok()).collect();
        let mut live = live_of(update.timeline.limited, &events);
        if live.added.is_empty() && live.redacted.is_empty() && !live.stale {
            continue;
        }
        if let Some(room) = client.get_room(id) {
            let mut items: Vec<_> = live.added.iter().map(|(_, i)| i.clone()).collect();
            name_senders(&room, &mut items).await;
            for ((_, slot), named) in live.added.iter_mut().zip(items) {
                *slot = named;
            }
        }
        found.push((id.clone(), live));
    }
    found
}

impl SharedMedia {
    fn new(client: Client, room_id: OwnedRoomId, tab: SharedTab, paging: Paging) -> Self {
        let tx = Arc::new(watch::channel(state(&paging)).0);
        Self { client, room_id, tab, paging: Arc::new(Mutex::new(paging)), tx, older: None, ahead: None }
    }

    /// Starts reading at once: the first pass runs in the background.
    pub fn open(client: Client, room_id: OwnedRoomId, tab: SharedTab) -> Self {
        let mut this = Self::new(client, room_id, tab, Paging { more: MoreHits::Loading, ..Default::default() });
        this.more();
        this
    }

    /// Opens a tab on a date (`timestamp_to_event`): reads what is older than `before_ms`; `newer` pages from there to the live end.
    pub fn jump(client: Client, room_id: OwnedRoomId, tab: SharedTab, before_ms: u64) -> Self {
        let jump = SharedJump { before_ms, newer: None, newer_more: MoreHits::None, anchor: None };
        let mut this = Self::new(client, room_id, tab, Paging { more: MoreHits::Loading, jump: Some(jump), unanchored: true, ..Default::default() });
        this.more();
        this
    }

    /// A tab the session holds a list of: goes on from its tokens, reads nothing until asked.
    pub fn resume(client: Client, room_id: OwnedRoomId, tab: SharedTab, held: SharedState) -> Self {
        let jump = held.jump.map(|j| SharedJump { newer_more: if j.newer.is_some() { MoreHits::Available } else { MoreHits::None }, ..j });
        let paging = Paging { items: held.items, next: held.next, done: held.more == MoreHits::None, more: MoreHits::Available, jump, ..Default::default() };
        let mut this = Self::new(client, room_id, tab, paging);
        // The news missed while there was no engine is a gap too.
        let dated_live = {
            let mut p = this.paging.lock().unwrap();
            let dated_live = p.dated_live();
            if dated_live {
                p.mark_gap();
            }
            dated_live
        };
        if dated_live {
            this.catch_up();
        }
        this
    }

    /// The sync's news for this room, so that the next pass answers a list that has them.
    pub fn apply_live(&mut self, live: &SharedLive) {
        let mut p = self.paging.lock().unwrap();
        let gap = live.stale && p.dated_live();
        if gap {
            p.mark_gap();
        }
        if p.detached() {
            p.items.retain(|i| !live.redacted.contains(&i.event_id));
            if let Some(jump) = &mut p.jump {
                jump.anchor.take_if(|i| live.redacted.contains(&i.event_id));
            }
        } else {
            apply_live(&mut p.items, self.tab, live);
        }
        drop(p);
        if gap {
            self.catch_up();
        }
    }

    /// Reads from the newest event down to what was held before the gap and puts what is new in front. With nothing held, one
    /// pass is the list and older history goes on from there. A failed read leaves the gap for the next one.
    /// shortcut: no «Retry» for it, the next gap or a new opening reads it; add one if reported.
    fn catch_up(&mut self) {
        if let Some(task) = self.ahead.take() {
            task.abort();
        }
        let Some(held) = self.paging.lock().unwrap().gap.clone() else { return };
        // Its token would put the older side below a hole.
        if held.is_empty() && let Some(task) = self.older.take() {
            task.abort();
        }
        let (client, room_id, tab, paging, tx) = (self.client.clone(), self.room_id.clone(), self.tab, self.paging.clone(), self.tx.clone());
        self.ahead = Some(tokio::spawn(async move {
            let Some(room) = client.get_room(&room_id) else { return };
            let (mut found, mut from) = (Vec::new(), None);
            let (next, done) = loop {
                let Ok((items, next, done)) = read(&room, tab, from, false).await else { return };
                let reached = items.iter().position(|i| held.contains(&i.event_id));
                found.extend(items.into_iter().take(reached.unwrap_or(usize::MAX)));
                if reached.is_some() || done || held.is_empty() {
                    break (next, done);
                }
                from = next;
            };
            publish(&paging, &tx, |p| {
                let rest = unknown(&found, std::mem::take(&mut p.items));
                p.items = found;
                p.items.extend(rest);
                p.gap = None;
                if held.is_empty() {
                    (p.next, p.done, p.more) = (next, done, MoreHits::Available);
                }
            });
        }));
    }

    pub fn subscribe(&self) -> watch::Receiver<SharedState> {
        self.tx.subscribe()
    }

    /// One more pass towards the room's start. Ignored while one runs or when the start was reached.
    pub fn more(&mut self) {
        if self.older.as_ref().is_some_and(|t| !t.is_finished()) || self.paging.lock().unwrap().done {
            return;
        }
        let (client, room_id, tab, paging, tx) = (self.client.clone(), self.room_id.clone(), self.tab, self.paging.clone(), self.tx.clone());
        publish(&paging, &tx, |p| p.more = MoreHits::Loading);
        self.older = Some(tokio::spawn(async move {
            let Some(room) = client.get_room(&room_id) else {
                matrix_domain::qeprintln!("Gnobbi: shared media: room not found");
                return publish(&paging, &tx, |p| p.more = MoreHits::Failed);
            };
            let pending = {
                let p = paging.lock().unwrap();
                p.jump.as_ref().filter(|_| p.unanchored).map(|j| j.before_ms)
            };
            if let Some(before_ms) = pending {
                let Ok(found) = crate::date_jump::around(&room, before_ms).await else {
                    matrix_domain::qeprintln!("Gnobbi: shared media: date lookup failed");
                    return publish(&paging, &tx, |p| p.more = MoreHits::Failed);
                };
                if let Some(around) = found {
                    let mut at: Vec<_> = classify(tab, &around.event).into_iter().collect();
                    name_senders(&room, &mut at).await;
                    let done = around.older.is_none();
                    publish(&paging, &tx, |p| {
                        (p.unanchored, p.next, p.done) = (false, around.older, done);
                        if around.newer.is_none() {
                            p.items = std::mem::take(&mut at);
                        }
                        if let Some(jump) = &mut p.jump {
                            jump.anchor = at.pop();
                            jump.newer_more = if around.newer.is_some() { MoreHits::Available } else { MoreHits::None };
                            jump.newer = around.newer;
                        }
                    });
                    if done {
                        return;
                    }
                } else {
                    // Past the live end: the newest page is the day's.
                    paging.lock().unwrap().unanchored = false;
                }
            }
            let from = paging.lock().unwrap().next.clone();
            match read(&room, tab, from, false).await {
                Ok((items, next, done)) => publish(&paging, &tx, |p| {
                    let new = unknown(&p.items, items);
                    p.items.extend(new);
                    (p.next, p.done, p.more) = (next, done, MoreHits::Available);
                }),
                Err(()) => publish(&paging, &tx, |p| p.more = MoreHits::Failed),
            }
        }));
    }

    /// One pass towards the live end, for a list opened on a date.
    pub fn newer(&mut self) {
        if self.ahead.as_ref().is_some_and(|t| !t.is_finished()) {
            return;
        }
        let Some(from) = self.paging.lock().unwrap().jump.as_ref().and_then(|j| j.newer.clone()) else { return };
        let (client, room_id, tab, paging, tx) = (self.client.clone(), self.room_id.clone(), self.tab, self.paging.clone(), self.tx.clone());
        let set = |p: &mut Paging, more| if let Some(jump) = &mut p.jump { jump.newer_more = more };
        publish(&paging, &tx, |p| set(p, MoreHits::Loading));
        self.ahead = Some(tokio::spawn(async move {
            let found = match client.get_room(&room_id) {
                Some(room) => read(&room, tab, Some(from), true).await,
                None => Err(()),
            };
            match found {
                Ok((mut items, next, done)) => publish(&paging, &tx, |p| {
                    // Read oldest first; the list is newest first and the date's own event is the oldest of this side.
                    items.reverse();
                    items.extend(p.jump.as_mut().and_then(|j| j.anchor.take()));
                    let mut new = unknown(&p.items, items);
                    new.append(&mut p.items);
                    p.items = new;
                    if let Some(jump) = &mut p.jump {
                        jump.newer_more = if done { MoreHits::None } else { MoreHits::Available };
                        jump.newer = next;
                    }
                }),
                Err(()) => publish(&paging, &tx, |p| set(p, MoreHits::Failed)),
            }
        }));
    }
}

fn unknown(held: &[SharedItem], found: Vec<SharedItem>) -> Vec<SharedItem> {
    let known: std::collections::HashSet<_> = held.iter().map(|i| i.event_id.as_str()).collect();
    found.into_iter().filter(|i| !known.contains(i.event_id.as_str())).collect()
}

/// One pass over `/messages` in one direction, with the senders named.
async fn read(room: &matrix_sdk::Room, tab: SharedTab, from: Option<String>, forward: bool) -> Result<(Vec<SharedItem>, Option<String>, bool), ()> {
    // Decided on every pass: a room can become encrypted. Unknown counts as encrypted (nothing is filtered by the server).
    let encrypted = !matches!(room.latest_encryption_state().await, Ok(matrix_sdk::EncryptionState::NotEncrypted));
    let (mut items, next, done) = pass(tab, from, |from| {
        let room = room.clone();
        async move {
            let mut options = if forward { matrix_sdk::room::MessagesOptions::forward() } else { matrix_sdk::room::MessagesOptions::backward() };
            options.from = from;
            options.limit = PAGE_EVENTS.into();
            options.filter = filter(tab, encrypted);
            let page = room.messages(options).await.map_err(|e| matrix_domain::qeprintln!("Gnobbi: shared media: page failed: {}", error_kind(&e)))?;
            let events: Vec<Value> = page.chunk.iter().filter_map(|e| serde_json::from_str(e.raw().json().get()).ok()).collect();
            // Forwards, an empty page is the live end even when the server repeats a token.
            let next = page.end.filter(|_| !forward || !page.chunk.is_empty());
            Ok((events, next))
        }
    })
    .await?;
    name_senders(room, &mut items).await;
    Ok((items, next, done))
}

impl Drop for SharedMedia {
    fn drop(&mut self) {
        for task in [self.older.take(), self.ahead.take()].into_iter().flatten() {
            task.abort();
        }
    }
}

async fn name_senders(room: &matrix_sdk::Room, items: &mut [SharedItem]) {
    for item in items {
        let member = match matrix_sdk::ruma::UserId::parse(&item.sender) {
            Ok(user) => room.get_member_no_sync(&user).await.ok().flatten(),
            Err(_) => None,
        };
        item.sender_name = member.and_then(|m| m.display_name().map(str::to_owned)).unwrap_or_else(|| item.sender.clone());
    }
}

/// The kind of an error, never its text: that can carry a room ID, a URL or a name.
fn error_kind(e: &matrix_sdk::Error) -> &'static str {
    match e {
        matrix_sdk::Error::Http(_) => "http",
        matrix_sdk::Error::DecryptorError(_) => "decryption",
        matrix_sdk::Error::StateStore(_) | matrix_sdk::Error::EventCacheStore(_) => "store",
        _ => "other",
    }
}
