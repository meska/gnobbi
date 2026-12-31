//! «Share to…» wiring: an incoming share (`share_intake`) is shown on the sheet instead of the app, the chats come from the
//! shared logic (`matrix_engine::share`), the messages go out through each account's own send queue (same encryption and
//! upload limit as the composer), then the shell finishes and gives the screen back to the app the share came from.
//! Also publishes the newest chats as Direct Share tiles. Look: `share_sheet`; everything here is state and sending.
use crate::avatar;
use crate::list::AccountMark;
use crate::share_sheet::{self, Action, Item, Kind, Phase, Sheet, Target};
use crate::{mobile, App};
use eframe::egui;
use matrix_desktop::{i18n, share_intake, DesignTokens};
use matrix_domain::{RoomScope, TransactionId};
use matrix_engine::sending::{fresh_transaction_id, Attachment, SendRequest};
use matrix_engine::share::{self, AttachmentKind, ShareDraft};
use matrix_engine::{room_chain, RoomSummary};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How many chats become Direct Share tiles.
#[cfg(target_os = "android")]
const TILES: usize = 6;
/// A Direct Share tile that is not found in the lists after this long is given up (the account may be gone).
const WANT_FOR: Duration = Duration::from_secs(20);
/// Messages on their way that make no progress for this long (no network, account gone) end as failed: the sheet gets its buttons back.
const STALL: Duration = Duration::from_secs(120);

/// A message to send: `file` is its attachment (path, display name), `body` the text or the caption.
#[derive(Clone)]
struct Job {
    /// The account's user id, not its slot: the slots swap under an open sheet; the slot is looked up again each time (`slot_of`).
    user: String,
    scope: RoomScope,
    body: String,
    file: Option<(std::path::PathBuf, String)>,
}

#[derive(Default)]
struct Sending {
    queue: VecDeque<Job>,
    /// The queue of an account was full: the request waits for the next frame.
    held: Option<(SendRequest, Job)>,
    waiting: Vec<(TransactionId, Job)>,
    failed: Vec<Job>,
    total: usize,
    /// How many jobs were open the last time that number changed, and when.
    seen: Option<(usize, Instant)>,
}

impl Sending {
    /// Jobs of an account that is gone, or that make no progress for `STALL`, end as failed (they would wait for ever).
    fn reap(&mut self, users: &[String], now: Instant) {
        let gone = |j: &Job| !users.contains(&j.user);
        let (lost, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.waiting).into_iter().partition(|(_, j)| gone(j));
        self.waiting = waiting;
        self.failed.extend(lost.into_iter().map(|(_, j)| j));
        if self.held.as_ref().is_some_and(|(_, j)| gone(j)) {
            self.failed.extend(self.held.take().map(|(_, j)| j));
        }
        let open = self.queue.len() + self.waiting.len() + self.held.iter().count();
        match self.seen {
            Some((n, since)) if n == open && open > 0 && now.saturating_duration_since(since) > STALL => {
                self.failed.extend(self.waiting.drain(..).map(|(_, j)| j).chain(self.held.take().map(|(_, j)| j)).chain(self.queue.drain(..)));
            }
            Some((n, _)) if n == open => {}
            _ => self.seen = Some((open, now)),
        }
    }
}

/// The slot the account of a job has now.
fn slot_of(users: &[String], job: &Job) -> Option<usize> {
    users.iter().position(|u| *u == job.user)
}

pub struct Flow {
    sheet: Sheet,
    draft: ShareDraft,
    names: Vec<String>,
    /// Direct Share: the chat to tick as soon as the lists have it, `(user id, room id)`.
    want: Option<((String, String), Instant)>,
    sending: Option<Sending>,
    born: Instant,
    /// Where one has shared to before, read once when the sheet opens.
    usage: share::Usage,
}

fn is_link(text: &str) -> bool {
    (text.starts_with("http://") || text.starts_with("https://")) && !text.contains(char::is_whitespace)
}

/// «2,4 MB» without locale rules: one decimal above 1 MB, whole kB below.
fn size_label(bytes: u64) -> String {
    if bytes >= 1 << 20 { format!("{:.1} MB", bytes as f64 / (1u64 << 20) as f64) } else { format!("{} kB", bytes.div_ceil(1024).max(1)) }
}

fn thumbnail(ctx: &egui::Context, path: &std::path::Path) -> Option<egui::TextureHandle> {
    // shortcut: decoded here once per share (one photo of 12 MP takes a few hundred ms); a thumbnail made by the shell would avoid it.
    if std::fs::metadata(path).ok()?.len() > 25 << 20 {
        return None;
    }
    let small = image::load_from_memory(&std::fs::read(path).ok()?).ok()?.thumbnail(96, 96).to_rgba8();
    Some(ctx.load_texture("share-thumb", egui::ColorImage::from_rgba_unmultiplied([small.width() as usize, small.height() as usize], &small), Default::default()))
}

/// What the sheet shows of the share: the text (or the link), then one line per file.
fn items(ctx: &egui::Context, draft: &ShareDraft, names: &[String]) -> Vec<Item> {
    let mut out = Vec::new();
    if let Some(text) = &draft.text {
        let link = is_link(text);
        let host = text.split("://").nth(1).and_then(|r| r.split('/').next()).unwrap_or_default().to_owned();
        out.push(Item { kind: if link { Kind::Link } else { Kind::Text }, thumb: None, title: text.clone(), detail: if link { host } else { String::new() }, anim: None });
    }
    for (att, name) in draft.attachments.iter().zip(names) {
        let path = std::path::Path::new(&att.uri);
        let kind = match att.kind {
            AttachmentKind::Image => Kind::Image,
            AttachmentKind::Video => Kind::Video,
            AttachmentKind::File => Kind::File,
        };
        let thumb = (kind == Kind::Image).then(|| thumbnail(ctx, path)).flatten();
        let detail = std::fs::metadata(path).map(|m| size_label(m.len())).unwrap_or_default();
        let anim = (kind == Kind::Image).then(|| (path.to_owned(), Default::default()));
        out.push(Item { kind, thumb, title: name.clone(), detail, anim });
    }
    out
}

/// The shared text and what the user typed, as one caption (or message).
fn caption(draft: &ShareDraft, typed: &str) -> String {
    [draft.text.as_deref().unwrap_or_default(), typed.trim()].iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join("\n")
}

/// One job per chat and file: the caption goes with the first file of each chat; no files: the text is the message.
fn jobs(draft: &ShareDraft, names: &[String], typed: &str, chats: &[(String, RoomScope)]) -> VecDeque<Job> {
    let caption = caption(draft, typed);
    chats
        .iter()
        .flat_map(|(user, scope)| {
            let (user, scope, caption) = (user.clone(), scope.clone(), caption.clone());
            let files: Vec<Option<(std::path::PathBuf, String)>> = if draft.attachments.is_empty() {
                vec![None]
            } else {
                draft.attachments.iter().zip(names).map(|(a, n)| Some((std::path::PathBuf::from(&a.uri), n.clone()))).collect()
            };
            files.into_iter().enumerate().map(move |(i, file)| Job { user: user.clone(), scope: scope.clone(), body: if i == 0 { caption.clone() } else { String::new() }, file })
        })
        .collect()
}

/// The request for a job: the file is read now (and not before, so a long queue does not hold every file in memory); None when it cannot be attached.
fn request(job: &Job, limit: u64) -> Option<SendRequest> {
    let attachment = match &job.file {
        Some((path, name)) => {
            std::fs::metadata(path).ok().filter(|m| 0 < m.len() && m.len() <= limit)?;
            Some(Attachment { filename: name.clone(), data: std::fs::read(path).ok()?, voice: None, delivery: Default::default(), album: None })
        }
        None => None,
    };
    Some(SendRequest { sticker: None, scope: job.scope.clone(), transaction_id: fresh_transaction_id(), body: job.body.clone(), attachment, poll: None, mentions: Vec::new() })
}

/// The tick of a chat: the account's user id, not its slot (a tap on a notification swaps the slots under an open sheet).
fn key(user: &str, scope: &RoomScope) -> String {
    format!("{user}\t{}", scope.room_id.as_str())
}

/// The slot the account of a `key` has now, and the room id.
fn locate<'a>(users: &[String], key: &'a str) -> Option<(usize, &'a str)> {
    let (user, room) = key.split_once('\t')?;
    Some((users.iter().position(|u| u == user)?, room))
}

/// The user id of the account: from its profile, or from the catalog while the network has not answered.
fn known_user(s: &crate::session::Session) -> Option<String> {
    s.verification.as_ref().and_then(|v| v.profile()).map(|(id, _)| id.clone()).or_else(|| s.catalog_user.clone())
}

fn user_id(s: &crate::session::Session) -> String {
    known_user(s).unwrap_or_else(|| s.user.clone())
}

fn summaries(s: &crate::session::Session) -> Vec<RoomSummary> {
    s.sidebar.rooms().iter().map(|r| RoomSummary { scope: r.scope.clone(), name: r.name.clone(), unread: r.unread, info: r.info.clone() }).collect()
}

/// The chats of every account that match `query`, in the order of the picker (`matrix_engine::share`).
fn targets(sessions: &[&crate::session::Session], rooms: &[Vec<RoomSummary>], query: &str, usage: &share::Usage) -> Vec<share::ShareTarget> {
    let refs: Vec<&[RoomSummary]> = rooms.iter().map(Vec::as_slice).collect();
    let users: Vec<String> = sessions.iter().map(|s| user_id(s)).collect();
    let now = share::now_ms();
    share::share_targets(&refs, query, |account, r| usage.score(&share::share_key(&users[account], r.scope.room_id.as_str()), now))
}

/// Drops the habits of left rooms and signed-out accounts, only once every account's list and user id are there.
#[cfg(any(test, target_os = "android"))]
fn forget_left(data: &std::path::Path, sessions: &[&crate::session::Session], rooms: &[Vec<RoomSummary>]) {
    if sessions.iter().all(|s| s.account.is_some() && s.room_list_arrived() && known_user(s).is_some()) {
        let listed = sessions.iter().zip(rooms).flat_map(|(s, r)| r.iter().map(|r| share::share_key(&user_id(s), r.scope.room_id.as_str()))).collect();
        share::Usage::retain(data, &listed);
    }
}

impl App {
    fn share_sessions(&self) -> Vec<&crate::session::Session> {
        self.session.iter().chain(self.parked.iter().map(|p| &p.session)).collect()
    }

    fn share_session_mut(&mut self, slot: usize) -> Option<&mut crate::session::Session> {
        if slot == 0 { self.session.as_mut() } else { self.parked.get_mut(slot - 1).map(|p| &mut p.session) }
    }

    fn share_usage(&self) -> share::Usage {
        self.dirs.as_ref().map(|d| share::Usage::load(&d.data)).unwrap_or_default()
    }

    /// Rows of the sheet: the chats of every account that match the search, in the shared order, with the Direct Share tile ticked.
    fn share_fill(&self, flow: &mut Flow) {
        let sessions = self.share_sessions();
        let rooms: Vec<Vec<RoomSummary>> = sessions.iter().map(|s| summaries(s)).collect();
        let users: Vec<String> = sessions.iter().map(|s| user_id(s)).collect();
        let several = sessions.iter().filter(|s| s.account.is_some()).count() > 1;
        flow.sheet.targets = targets(&sessions, &rooms, &flow.sheet.query, &flow.usage)
            .into_iter()
            .map(|t| {
                let (owner, room) = (sessions[t.account], &sessions[t.account].sidebar.rooms()[t.room]);
                Target {
                    key: key(&users[t.account], &room.scope),
                    name: room.name.clone(),
                    initials: room.initials.clone(),
                    color: room.color,
                    avatar: avatar::lookup(&owner.avatars, room.info.avatar.as_deref()),
                    account: several.then(|| AccountMark::of(owner)),
                }
            })
            .collect();
        if let Some(((user, room), since)) = flow.want.clone() {
            let found = sessions.iter().enumerate().filter(|&(slot, _)| users[slot] == user).find_map(|(slot, s)| {
                // A tile published before a room upgrade leads to the new room.
                let known: room_chain::Known = rooms[slot].iter().map(|r| (r.scope.room_id.as_str(), &r.info)).collect();
                let room = room_chain::current(&known, &room).unwrap_or(&room);
                s.sidebar.rooms().iter().find(|r| r.scope.room_id.as_str() == room).map(|r| key(&users[slot], &r.scope))
            });
            if let Some(k) = found {
                if matches!(flow.sheet.phase, Phase::Pick) && !flow.sheet.selected.contains(&k) {
                    flow.sheet.selected.push(k); // added to what was ticked meanwhile, not instead of it
                }
                flow.want = None;
            } else if since.elapsed() > WANT_FOR {
                flow.want = None;
            }
        }
    }

    /// The scope of each ticked chat.
    fn share_chats(&self, selected: &[String]) -> Vec<(String, RoomScope)> {
        let sessions = self.share_sessions();
        let users: Vec<String> = sessions.iter().map(|s| user_id(s)).collect();
        selected
            .iter()
            .filter_map(|k| {
                let (slot, room) = locate(&users, k)?;
                sessions.get(slot)?.sidebar.rooms().iter().find(|r| r.scope.room_id.as_str() == room).map(|r| (users[slot].clone(), r.scope.clone()))
            })
            .collect()
    }

    /// Moves the queue on: hands requests to the accounts, collects how they ended. Some(true): everything went; Some(false): some did not.
    fn share_drive(&mut self, sending: &mut Sending) -> Option<bool> {
        let users: Vec<String> = self.share_sessions().iter().map(|s| user_id(s)).collect();
        sending.reap(&users, Instant::now());
        loop {
            let (req, job) = match sending.held.take() {
                Some(held) => held,
                None => {
                    let Some(job) = sending.queue.pop_front() else { break };
                    let limit = slot_of(&users, &job).and_then(|n| self.share_session_mut(n)).map_or(0, |s| s.share_limit());
                    match request(&job, limit) {
                        Some(r) => (r, job),
                        None => { sending.failed.push(job); continue }
                    }
                }
            };
            let id = req.transaction_id.clone();
            match slot_of(&users, &job).and_then(|n| self.share_session_mut(n)).map(|s| s.share_try_send(req)) {
                Some(Ok(None)) => sending.waiting.push((id, job)),
                Some(Ok(Some(back))) => { sending.held = Some((back, job)); break; }
                _ => sending.failed.push(job),
            }
        }
        for slot in 0..=self.parked.len() {
            let done = self.share_session_mut(slot).map(|s| std::mem::take(&mut s.share_done)).unwrap_or_default();
            for (id, ok) in done {
                if let Some(at) = sending.waiting.iter().position(|(w, _)| *w == id) {
                    let (_, job) = sending.waiting.remove(at);
                    if !ok { sending.failed.push(job); }
                }
            }
        }
        (sending.queue.is_empty() && sending.held.is_none() && sending.waiting.is_empty()).then(|| sending.failed.is_empty())
    }

    /// Runs every frame while the app is on screen. True when the sheet took the screen (the app must not draw under it).
    pub fn share_step(&mut self, ctx: &egui::Context, t: &DesignTokens) -> bool {
        let mut flow = self.share.take();
        let ready = self.session.as_ref().is_some_and(|s| s.account.is_some() && !s.recovering());
        // A new share replaces the open sheet unless messages are on their way.
        if ready && flow.as_ref().is_none_or(|f| !matches!(f.sheet.phase, Phase::Sending(_))) && let Some(inc) = share_intake::take() {
            let want = inc.shortcut.as_deref().and_then(|s| s.split_once('\t')).map(|(u, r)| ((u.to_owned(), r.to_owned()), Instant::now()));
            let sheet = Sheet { query: String::new(), caption: String::new(), targets: Vec::new(), selected: Vec::new(), multi: true, items: items(ctx, &inc.draft, &inc.names), phase: Phase::Pick };
            flow = Some(Flow { sheet, draft: inc.draft, names: inc.names, want, sending: None, born: Instant::now(), usage: self.share_usage() });
        }
        let Some(mut f) = flow else { return false };
        // The Back key (Android) or Esc is Cancel, as on the button.
        // While the messages go out it does nothing: ending the process would leave the queued requests to start on the next launch.
        let busy = matches!(f.sheet.phase, Phase::Sending(_));
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::BrowserBack) | i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) && !busy {
            mobile::finish_share(None);
            return true;
        }
        if let Some(mut sending) = f.sending.take() {
            if matches!(f.sheet.phase, Phase::Sending(_)) {
                match self.share_drive(&mut sending) {
                    Some(true) => {
                        if let Some(dirs) = &self.dirs {
                            let keys: Vec<_> = self.share_chats(&f.sheet.selected).iter().map(|(user, scope)| share::share_key(user, scope.room_id.as_str())).collect();
                            share::Usage::record(&dirs.data, &keys, share::now_ms());
                        }
                        mobile::finish_share(Some(i18n::t("Sent")));
                        return true;
                    }
                    Some(false) => {
                        sending.queue = std::mem::take(&mut sending.failed).into();
                        f.sheet.phase = Phase::Failed(i18n::t("Failed").to_owned());
                    }
                    None => {
                        let open = sending.queue.len() + sending.waiting.len() + sending.held.iter().count();
                        f.sheet.phase = Phase::Sending(1. - open as f32 / sending.total.max(1) as f32);
                        ctx.request_repaint_after(Duration::from_millis(100));
                    }
                }
            }
            f.sending = Some(sending);
        }
        self.share_fill(&mut f);
        // Cold start: the chats arrive with the first sync; a list that is still empty is a wait, not «No chats».
        if f.sheet.targets.is_empty() && f.sheet.query.is_empty() && f.born.elapsed() < Duration::from_secs(10) {
            let all = ctx.viewport_rect();
            egui::Area::new(egui::Id::new("share-wait")).order(egui::Order::Foreground).fixed_pos(all.min).show(ctx, |ui| {
                egui::Painter::new(ctx.clone(), ui.layer_id(), all).rect_filled(all, 0., crate::list_fill(t));
                ui.put(egui::Rect::from_center_size(all.center(), egui::Vec2::splat(32.)), egui::Spinner::new());
            });
            ctx.request_repaint_after(Duration::from_millis(100));
            self.share = Some(f);
            return true;
        }
        match share_sheet::show(ctx, &mut f.sheet, t) {
            Some(Action::Cancel) if !busy => { mobile::finish_share(None); return true; }
            Some(Action::Cancel) => {}
            Some(Action::Send) => {
                let mut sending = match f.sending.take() {
                    Some(retry) => retry, // after a failure: only what did not go
                    None => {
                        let chats = self.share_chats(&f.sheet.selected);
                        let queue = jobs(&f.draft, &f.names, &f.sheet.caption, &chats);
                        Sending { total: queue.len(), queue, ..Default::default() }
                    }
                };
                sending.total = sending.queue.len();
                sending.seen = None;
                if sending.total > 0 {
                    f.sheet.phase = Phase::Sending(0.);
                    f.sending = Some(sending);
                }
            }
            None => {}
        }
        self.share = Some(f);
        true
    }

    /// Direct Share: publishes the newest chats as tiles of the system share menu, with their pictures once they are known.
    #[cfg(target_os = "android")]
    pub fn shortcuts_step(&mut self, ctx: &egui::Context) {
        let mut state = std::mem::take(&mut self.shortcuts);
        if state.pending.is_none() && state.checked.is_some_and(|c| c.elapsed() < Duration::from_secs(10)) {
            self.shortcuts = state;
            return;
        }
        if state.pending.is_none() {
            state.checked = Some(Instant::now());
            let sessions = self.share_sessions();
            let rooms: Vec<Vec<RoomSummary>> = sessions.iter().map(|s| summaries(s)).collect();
            // Left rooms and signed-out accounts are forgotten, once every list is there.
            if let Some(dirs) = &self.dirs && !sessions.is_empty() {
                forget_left(&dirs.data, &sessions, &rooms);
            }
            let entries: Vec<Tile> = targets(&sessions, &rooms, "", &self.share_usage())
                .into_iter()
                .take(TILES)
                .map(|t| {
                    let room = &sessions[t.account].sidebar.rooms()[t.room];
                    Tile { id: format!("{}\t{}", user_id(sessions[t.account]), room.scope.room_id.as_str()), label: room.name.clone(), color: room.color, initials: room.initials.clone(), mxc: room.info.avatar.clone(), slot: t.account }
                })
                .collect();
            let ids: Vec<String> = entries.iter().map(|e| e.id.clone()).collect();
            // No chat left (signed out everywhere): the tiles go too.
            if entries.is_empty() && !state.published.is_empty() {
                mobile::commit_shortcuts();
                state.published.clear();
                if let Some(dirs) = &self.dirs && sessions.iter().all(|s| s.account.is_none()) {
                    share::Usage::retain(&dirs.data, &Default::default());
                }
            }
            if entries.is_empty() || ids == state.published {
                self.shortcuts = state;
                return;
            }
            let (tx, rx) = std::sync::mpsc::channel();
            let asked = entries.iter().filter(|e| e.mxc.as_ref().is_some_and(|m| sessions[e.slot].request_avatar(m, tx.clone()))).count();
            state.pending = Some(Pending { entries, rx, asked, answered: 0, pictures: Default::default(), since: Instant::now() });
        }
        if let Some(p) = &mut state.pending {
            while let Ok(pic) = p.rx.try_recv() {
                p.answered += 1;
                if let Some((w, h, rgba)) = pic.rgba && let Some(img) = image::RgbaImage::from_raw(w, h, rgba) {
                    let mut png = std::io::Cursor::new(Vec::new());
                    if img.write_to(&mut png, image::ImageFormat::Png).is_ok() {
                        p.pictures.insert(pic.mxc, png.into_inner());
                    }
                }
            }
            if p.answered >= p.asked || p.since.elapsed() > Duration::from_secs(5) {
                for e in &p.entries {
                    mobile::add_shortcut(&e.id, &e.label, e.color, &e.initials, e.mxc.as_ref().and_then(|m| p.pictures.get(m)).map(Vec::as_slice));
                }
                mobile::commit_shortcuts();
                state.published = p.entries.iter().map(|e| e.id.clone()).collect();
                state.pending = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(200));
            }
        }
        self.shortcuts = state;
    }

}

#[derive(Default)]
#[cfg_attr(not(target_os = "android"), allow(dead_code))] // read on Android only
pub struct Shortcuts {
    published: Vec<String>,
    checked: Option<Instant>,
    pending: Option<Pending>,
}

#[allow(dead_code)] // read on Android only
struct Tile {
    id: String,
    label: String,
    color: u32,
    initials: String,
    mxc: Option<String>,
    slot: usize,
}

#[allow(dead_code)] // read on Android only
struct Pending {
    entries: Vec<Tile>,
    rx: std::sync::mpsc::Receiver<matrix_engine::avatar::AvatarPicture>,
    asked: usize,
    answered: usize,
    pictures: std::collections::HashMap<String, Vec<u8>>,
    since: Instant,
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_domain::{AccountId, RoomId};

    #[test]
    fn the_keyboard_is_told_about_the_fields_of_the_share_sheet_too() {
        let ctx = crate::icons::test_context();
        let mut app = crate::App::new(None, std::env::temp_dir().join("gnobbi-share-ime"), None, None, false);
        let (draft, names) = draft(Some("ciao"), &[]);
        let sheet = Sheet { query: String::new(), caption: String::new(), targets: Vec::new(), selected: Vec::new(), multi: true, items: Vec::new(), phase: Phase::Pick };
        // Old enough to show the sheet with its search field rather than the wait for the first sync.
        let born = Instant::now() - Duration::from_secs(11);
        app.share = Some(Flow { sheet, draft, names, want: None, sending: None, born, usage: Default::default() });
        let mut frame = eframe::Frame::_new_kittest();
        let mut told = None;
        let purposes = crate::exact_fields_tests::purposes(&ctx, |ui| {
            eframe::App::ui(&mut app, ui, &mut frame);
            told = told.or(app.ime_keyboard.told());
        });
        assert!(!purposes.is_empty(), "the sheet has a text field");
        assert_eq!(told, Some(crate::autofill::URI));
    }

    /// Offline start: the room list comes from the cache before the profile comes from the network.
    #[test]
    fn habits_survive_a_start_without_the_profile() {
        let base = std::env::temp_dir().join(format!("gnobbi-share-habits-{}", std::process::id()));
        let dirs = matrix_desktop::AppDirs { config: base.join("c"), data: base.join("d"), cache: base.join("k") };
        std::fs::create_dir_all(&dirs.data).unwrap();
        let mut s = crate::session::Session::start(&dirs, base.join("root"), None).expect("session");
        s.account = Some(AccountId::new(1));
        s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
        for name in ["Aaa", "Bbb"] {
            s.sidebar.apply_diff(matrix_engine::RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope(name), name: name.into(), unread: 0, info: Default::default() })));
        }
        let habit = share::share_key("@marco:t.invalid", "!Bbb:t.invalid");
        share::Usage::record(&dirs.data, std::slice::from_ref(&habit), share::now_ms());
        let rooms = vec![summaries(&s)];
        forget_left(&dirs.data, &[&s], &rooms);
        assert!(share::Usage::load(&dirs.data).score(&habit, share::now_ms()) > 0., "user unknown: nothing is forgotten");
        // The account catalog knows the user without the network.
        s.catalog_user = Some("@marco:t.invalid".into());
        let left = share::share_key("@marco:t.invalid", "!left:t.invalid");
        share::Usage::record(&dirs.data, std::slice::from_ref(&left), share::now_ms());
        forget_left(&dirs.data, &[&s], &rooms);
        let usage = share::Usage::load(&dirs.data);
        assert_eq!((usage.score(&habit, share::now_ms()) > 0., usage.score(&left, share::now_ms()) > 0.), (true, false));
        let order: Vec<_> = targets(&[&s], &rooms, "", &usage).iter().map(|t| rooms[0][t.room].name.clone()).collect();
        assert_eq!(order, ["Bbb", "Aaa"]);
        // The user is known but the list is not there yet.
        s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
        assert!(!s.room_list_arrived());
        forget_left(&dirs.data, &[&s], &[summaries(&s)]);
        assert!(share::Usage::load(&dirs.data).score(&habit, share::now_ms()) > 0., "list not arrived: nothing is forgotten");
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// A Direct Share tile published before the upgrade leads to the new room, and «forward» offers only that one.
    #[test]
    fn an_upgraded_room_is_picked_only_in_its_new_version() {
        let base = std::env::temp_dir().join(format!("gnobbi-share-upgrade-{}", std::process::id()));
        let dirs = matrix_desktop::AppDirs { config: base.join("c"), data: base.join("d"), cache: base.join("k") };
        std::fs::create_dir_all(&dirs.data).unwrap();
        let mut s = crate::session::Session::start(&dirs, base.join("root"), None).expect("session");
        s.account = Some(AccountId::new(1));
        s.catalog_user = Some("@marco:t.invalid".into());
        s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
        let old = matrix_engine::RoomInfo { tombstoned: true, successor: Some("!New:t.invalid".into()), ..Default::default() };
        let new = matrix_engine::RoomInfo { predecessor: Some("!Old:t.invalid".into()), ..Default::default() };
        for (id, info) in [("Old", old), ("New", new)] {
            s.sidebar.apply_diff(matrix_engine::RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope(id), name: id.into(), unread: 0, info })));
        }
        s.forward = Some(crate::forward_picker::Open::link("https://matrix.to/#/x".into()));
        let ctx = crate::icons::test_context();
        ctx.run_ui(Default::default(), |ui| crate::forward_picker::drive(ui.ctx(), &mut s, &matrix_desktop::DARK)).textures_delta.clear();
        assert_eq!(s.forward.as_ref().unwrap().offered(), ["!New:t.invalid"]);

        let mut app = crate::App::new(None, base.join("app"), None, None, false);
        app.session = Some(s);
        let (d, names) = draft(Some("ciao"), &[]);
        let sheet = Sheet { query: String::new(), caption: String::new(), targets: Vec::new(), selected: Vec::new(), multi: true, items: Vec::new(), phase: Phase::Pick };
        let want = Some((("@marco:t.invalid".into(), "!Old:t.invalid".into()), Instant::now()));
        let mut flow = Flow { sheet, draft: d, names, want, sending: None, born: Instant::now(), usage: Default::default() };
        app.share_fill(&mut flow);
        assert_eq!(flow.sheet.targets.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["New"]);
        assert_eq!(flow.sheet.selected, [key("@marco:t.invalid", &scope("New"))]);
        std::fs::remove_dir_all(&base).unwrap();
    }

    fn scope(r: &str) -> RoomScope {
        RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(format!("!{r}:t.invalid")) }
    }

    fn draft(text: Option<&str>, files: &[&str]) -> (ShareDraft, Vec<String>) {
        let d = ShareDraft::from_intent(text, files.iter().map(|f| (format!("/cache/{f}"), Some("image/png".to_owned())))).unwrap();
        (d, files.iter().map(|f| (*f).to_owned()).collect())
    }

    #[test]
    fn text_alone_is_the_message_and_the_typed_line_follows_it() {
        let (d, n) = draft(Some("see this"), &[]);
        let q = jobs(&d, &n, "  hello ", &[("@a".into(), scope("a")), ("@b".into(), scope("b"))]);
        assert_eq!(q.iter().map(|j| (j.user.as_str(), j.body.as_str(), j.file.is_some())).collect::<Vec<_>>(), [("@a", "see this\nhello", false), ("@b", "see this\nhello", false)]);
    }

    #[test]
    fn caption_goes_with_the_first_file_of_each_chat_only() {
        let (d, n) = draft(Some("trip"), &["a.png", "b.png"]);
        let q = jobs(&d, &n, "", &[("@a".into(), scope("a")), ("@a".into(), scope("b"))]);
        let sent: Vec<_> = q.iter().map(|j| (j.scope.room_id.as_str().to_owned(), j.body.as_str(), j.file.as_ref().map(|f| f.1.as_str()))).collect();
        assert_eq!(sent, [("!a:t.invalid".to_owned(), "trip", Some("a.png")), ("!a:t.invalid".to_owned(), "", Some("b.png")), ("!b:t.invalid".to_owned(), "trip", Some("a.png")), ("!b:t.invalid".to_owned(), "", Some("b.png"))]);
    }

    #[test]
    fn a_file_over_the_limit_or_empty_or_missing_is_not_sent() {
        let dir = std::env::temp_dir().join(format!("gnobbi-share-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("x.bin");
        std::fs::write(&file, [1u8; 10]).unwrap();
        let job = |p: &std::path::Path| Job { user: "@a".into(), scope: scope("a"), body: "c".into(), file: Some((p.to_path_buf(), "x.bin".into())) };
        let sent = request(&job(&file), 10).unwrap();
        assert_eq!((sent.body.as_str(), sent.attachment.unwrap().data.len()), ("c", 10));
        assert!(request(&job(&file), 9).is_none(), "over the limit");
        std::fs::write(&file, []).unwrap();
        assert!(request(&job(&file), 10).is_none(), "empty");
        assert!(request(&job(&dir.join("gone")), 10).is_none(), "missing");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn links_and_sizes() {
        assert!(is_link("https://example.org/a?b=1") && !is_link("see https://example.org") && !is_link("example.org"));
        assert_eq!((size_label(1), size_label(2048), size_label(5 << 20)), ("1 kB".into(), "2 kB".into(), "5.0 MB".into()));
        assert_eq!(key("@u:t.invalid", &scope("a")), "@u:t.invalid\t!a:t.invalid");
    }

    #[test]
    fn the_tick_follows_the_account_when_the_slots_swap() {
        let users = |a: &str, b: &str| vec![a.to_owned(), b.to_owned()];
        // Two accounts in the same room; the second one is ticked, then a notification brings it to slot 0.
        let ticked = key("@b:t.invalid", &scope("shared"));
        assert_eq!(locate(&users("@a:t.invalid", "@b:t.invalid"), &ticked), Some((1, "!shared:t.invalid")));
        assert_eq!(locate(&users("@b:t.invalid", "@a:t.invalid"), &ticked), Some((0, "!shared:t.invalid")));
        assert_eq!(locate(&users("@a:t.invalid", "@c:t.invalid"), &ticked), None, "the account is gone");
    }

    fn job(user: &str) -> Job {
        Job { user: user.into(), scope: scope("a"), body: String::new(), file: None }
    }

    #[test]
    fn a_job_finds_its_account_again_after_the_slots_swap() {
        let users = |a: &str, b: &str| vec![a.to_owned(), b.to_owned()];
        let q = jobs(&draft(Some("hi"), &[]).0, &[], "", &[("@b".into(), scope("x")), ("@a".into(), scope("y"))]);
        // Halfway through the queue a notification swaps the accounts: each job still goes out of its own account.
        assert_eq!(slot_of(&users("@a", "@b"), &q[0]), Some(1));
        assert_eq!(slot_of(&users("@b", "@a"), &q[0]), Some(0));
        assert_eq!(slot_of(&users("@b", "@a"), &q[1]), Some(1));
        assert_eq!(slot_of(&users("@b", "@c"), &q[1]), None, "the account is gone");
    }

    #[test]
    fn the_sheet_does_not_stay_in_sending_when_the_account_is_gone_or_nothing_moves() {
        let (users, now) = (vec!["@a".to_owned()], Instant::now());
        let tx = || TransactionId::new("t".to_owned());
        let mut s = Sending { queue: [job("@a")].into(), waiting: vec![(tx(), job("@b")), (tx(), job("@a"))], ..Default::default() };
        s.reap(&users, now);
        assert_eq!((s.failed.len(), s.waiting.len(), s.queue.len()), (1, 1, 1), "the waiting job of the gone account failed");
        s.reap(&users, now + STALL / 2);
        assert_eq!(s.failed.len(), 1, "still within the wait");
        s.reap(&users, now + STALL + Duration::from_secs(1));
        assert_eq!((s.failed.len(), s.waiting.len(), s.queue.len()), (3, 0, 0), "no progress: all of it ends as failed");
    }
}
