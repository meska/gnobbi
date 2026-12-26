//! «Messaggi»: under the chats that match the room list's search field, the messages of every room that
//! match it, as in Telegram: chat avatar and name, date, then who wrote and the text with the term marked. With more than one
//! account open each row carries the small picture of its account, as the rows of the merged chat list do.
use crate::list::rgb;
use eframe::egui::{self, Align2, Color32, FontId, Sense, Vec2, text::{LayoutJob, TextFormat}};
use matrix_desktop::{DesignTokens, SidebarRoom, i18n};
use matrix_engine::operations::{MessageHit, MessageSearchState, MoreHits};

use crate::rows::ROW;
const HEADER: f32 = 30.;

/// What the section shows for the engine's state and the text in the field.
pub(crate) enum Section<'a> {
    Hidden,
    Searching,
    Failed,
    Empty,
    Hits(&'a [MessageHit], MoreHits),
}

/// Nothing for a state of another term (it would flash old results while typing).
pub(crate) fn section<'a>(state: &'a MessageSearchState, term: &str) -> Section<'a> {
    match state {
        MessageSearchState::Searching { term: t } if t == term => Section::Searching,
        MessageSearchState::Error { term: t } if t == term => Section::Failed,
        MessageSearchState::Results { term: t, hits, more, .. } if t == term && !hits.is_empty() => Section::Hits(hits, *more),
        MessageSearchState::Results { term: t, .. } | MessageSearchState::NoResults { term: t, .. } if t == term => Section::Empty,
        _ => Section::Hidden,
    }
}

/// The «Messaggi» of every open account as one section: the hits in the engine's merge order, each tied to its account.
pub(crate) struct Merged {
    accounts: Vec<matrix_domain::AccountId>,
    hits: Vec<MessageHit>,
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Hidden,
    Searching,
    Failed,
    Empty,
    Hits(MoreHits),
}

impl Merged {
    /// `answers`: the shown account first. Its own state decides whether the section shows at all (a term too short for the engine hides it);
    /// an account with nothing to say (no answer yet for this term, worker ended, index unusable) is skipped without a word.
    pub(crate) fn of(answers: &[(Option<matrix_domain::AccountId>, &MessageSearchState)], term: &str) -> Self {
        let secs: Vec<_> = answers.iter().map(|(a, s)| (*a, section(s, term))).collect();
        let kind_of = |f: fn(&Section) -> bool| secs.iter().any(|(_, s)| f(s));
        let per: Vec<(matrix_domain::AccountId, &[MessageHit])> = secs.iter().filter_map(|(a, s)| Some((((*a)?), match s { Section::Hits(h, _) => *h, _ => return None }))).collect();
        let merged = matrix_engine::account_search::merge(&per);
        let more = |m: MoreHits| secs.iter().any(|(_, s)| matches!(s, Section::Hits(_, x) if *x == m));
        let kind = if matches!(secs.first(), Some((_, Section::Hidden)) | None) {
            Kind::Hidden
        } else if !merged.is_empty() {
            Kind::Hits(if more(MoreHits::Available) { MoreHits::Available } else if more(MoreHits::Loading) { MoreHits::Loading } else if more(MoreHits::Failed) { MoreHits::Failed } else { MoreHits::None })
        } else if matches!(secs.first(), Some((_, Section::Failed))) {
            Kind::Failed
        } else if kind_of(|s| matches!(s, Section::Searching)) {
            Kind::Searching
        } else if kind_of(|s| matches!(s, Section::Empty)) {
            Kind::Empty
        } else {
            Kind::Failed
        };
        let (accounts, hits) = merged.into_iter().map(|h| (h.account, h.hit)).unzip();
        Self { accounts, hits, kind }
    }

    pub(crate) fn section(&self) -> Section<'_> {
        match self.kind {
            Kind::Hidden => Section::Hidden,
            Kind::Searching => Section::Searching,
            Kind::Failed => Section::Failed,
            Kind::Empty => Section::Empty,
            Kind::Hits(more) => Section::Hits(&self.hits, more),
        }
    }

    /// The slot (0 = shown account, n = `parked[n - 1]`) the hit at `index` was found by.
    pub(crate) fn slot_of(&self, index: usize) -> Option<usize> {
        self.accounts.get(index).map(|a| a.as_u64() as usize)
    }
}

pub(crate) enum Out {
    /// The hit and its place in the section's hits.
    Open(usize, Box<MessageHit>),
    More,
    Retry,
}

/// Where a hit comes from: its chat and the pictures of that chat's account; `account` = the mark of the account (more than one open).
pub(crate) struct Origin<'a> {
    pub room: Option<&'a SidebarRoom>,
    pub avatars: &'a crate::avatar::Avatars,
    pub account: Option<crate::list::AccountMark>,
}

/// Where the visible text starts, as in Telegram: the beginning of the excerpt while the first matched word fits
/// in `room` (a text width), else a little before that word, so the marked word is never cut off.
fn first_match(hit: &MessageHit) -> Option<&std::ops::Range<usize>> {
    hit.matches.iter().find(|r| r.start <= r.end && r.end <= hit.excerpt.len() && hit.excerpt.is_char_boundary(r.start) && hit.excerpt.is_char_boundary(r.end))
}

fn start_of(hit: &MessageHit, room: f32, measure: &dyn Fn(&str) -> f32) -> usize {
    let Some(first) = first_match(hit) else { return 0 };
    if measure(&hit.excerpt[..first.end]) <= room {
        return 0;
    }
    // About a quarter of the line stays before the word (less when the word needs the room), behind the «…».
    let keep = (room / 4.).min(room - measure(&hit.excerpt[first.clone()]));
    let mut at = first.start;
    for (i, _) in hit.excerpt[..first.start].char_indices().rev() {
        if measure(&format!("…{}", &hit.excerpt[i..first.start])) > keep {
            break;
        }
        at = i;
    }
    at
}

/// Who wrote it, then the text on one line, the matched words in the accent colour; `measure` is the width of a text.
pub(crate) fn line(hit: &MessageHit, size: f32, who: Color32, text: Color32, mark: Color32, width: f32, measure: &dyn Fn(&str) -> f32) -> LayoutJob {
    let font = FontId::proportional(size);
    let mut job = LayoutJob { wrap: egui::text::TextWrapping::truncate_at_width(width), ..Default::default() };
    let mut add = |s: &str, color: Color32| {
        if !s.is_empty() {
            job.append(s, 0., TextFormat::simple(font.clone(), color));
        }
    };
    // The «…» the line ends with when cut takes room too: the marked word must fit before it.
    let width = width - measure("…");
    let mut sender = format!("{}: ", hit.sender_name);
    // A long name must not push the marked word out: first name only, when the word would not fit with the whole name.
    if let Some(m) = first_match(hit)
        && measure(&sender) + measure("…") + measure(&hit.excerpt[m.clone()]) > width
    {
        sender = format!("{}: ", hit.sender_name.split_whitespace().next().unwrap_or_default());
    }
    add(&sender, who);
    let start = start_of(hit, width - measure(&sender), &|s| measure(s));
    if start > 0 {
        add("…", text);
    }
    let mut at = start;
    for r in &hit.matches {
        if r.start < at || r.end > hit.excerpt.len() {
            continue;
        }
        add(&hit.excerpt[at..r.start], text);
        add(&hit.excerpt[r.clone()], mark);
        at = r.end;
    }
    add(&hit.excerpt[at..], text);
    job
}

/// The account is spoken right after the chat, as on the rows of the merged list; it is not text on screen.
fn label(chat: &str, account: Option<&str>, hit: &MessageHit, date: Option<&str>) -> String {
    let chat = account.map_or_else(|| chat.to_owned(), |a| format!("{chat}, {a}"));
    format!("{chat}, {}, {}, {}", hit.sender_name, date.unwrap_or_default(), hit.excerpt)
}

fn row(ui: &mut egui::Ui, hit: &MessageHit, from: &Origin<'_>, t: &DesignTokens) -> egui::Response {
    let (room, avatars) = (from.room, from.avatars);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW), Sense::click());
    let resp = crate::metrics::clickable(resp);
    let pressed = crate::touch_list::pressed(ui, &resp);
    if pressed {
        ui.painter().rect_filled(rect, 0., rgb(t.input));
    }
    let (flip, place) = (|p: egui::Pos2| crate::dir::flip_pos(rect, p), |p: egui::Pos2, g: &egui::Galley| crate::dir::place(rect, p, g.size().x));
    let (name, color, initials, avatar) = room.map_or(("", 0x808080, "", None), |r| (r.name.as_str(), r.color, r.initials.as_str(), r.info.avatar.as_deref()));
    crate::avatar::paint(ui, flip(egui::pos2(rect.left() + 36., rect.center().y)), 40., rgb(color), &crate::avatar::lookup(avatars, avatar), initials, 15., rgb(t.avatar_text));
    if let Some(m) = &from.account {
        m.paint(ui, flip(egui::pos2(rect.left() + 36. + 14., rect.center().y + 14.)), if pressed { rgb(t.input) } else { crate::list_fill(t) }, t);
    }
    let text_left = rect.left() + 68.;
    let date = matrix_desktop::time_fmt::last_message_stamp(Some(hit.ts));
    let date_w = date.as_ref().map_or(0., |d| ui.painter().layout_no_wrap(d.clone(), FontId::proportional(12.), rgb(t.secondary)).size().x);
    let title = crate::list::one_line(ui, name, 15., rgb(t.text), (rect.right() - 12. - text_left - date_w - 8.).max(20.));
    ui.painter().galley(place(egui::pos2(text_left, rect.top() + 8.), &title), title, rgb(t.text));
    if let Some(d) = &date {
        ui.painter().text(flip(egui::pos2(rect.right() - 12., rect.top() + 10.)), crate::dir::align(Align2::RIGHT_TOP), d, FontId::proportional(12.), rgb(t.secondary));
    }
    let measure = |s: &str| ui.painter().layout_no_wrap(s.to_owned(), FontId::proportional(13.), Color32::WHITE).size().x;
    let job = line(hit, 13., rgb(t.text), rgb(t.secondary), rgb(t.accent), (rect.right() - 12. - text_left).max(20.), &measure);
    let body = ui.painter().layout_job(job);
    ui.painter().galley(place(egui::pos2(text_left, rect.top() + 29.), &body), body, rgb(t.secondary));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label(name, from.account.as_ref().map(|m| m.name.as_str()), hit, date.as_deref())));
    resp
}

/// Ghost rows while a search runs: no spinner, and nothing at all for a search that answers at once (they fade in after a moment).
fn ghosts(ui: &mut egui::Ui, rows: usize, waited: std::time::Duration, t: &DesignTokens) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), rows as f32 * ROW), Sense::hover());
    let motion = crate::loading::motion(ui);
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| crate::loading::skeleton_list(ui, crate::list_fill(t), ROW, crate::loading::stage(waited).ghosts, motion, i18n::t("Searching"), t));
    if motion.is_some() || waited < crate::loading::LINE_DELAY + crate::loading::FADE {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(8));
    }
}

/// The header and the rows; `origin` tells where the hit at an index comes from. `waited`: for how long the search has been
/// running, `None` once every account answered; with hits already on screen one ghost row follows them.
pub(crate) fn show<'a>(ui: &mut egui::Ui, section: &Section<'_>, origin: impl Fn(usize, &MessageHit) -> Origin<'a>, waited: Option<std::time::Duration>, t: &DesignTokens) -> Option<Out> {
    let mut out = None;
    let (header, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), HEADER), Sense::hover());
    let title = ui.painter().layout_no_wrap(i18n::t("Messages").to_owned(), FontId::proportional(13.), rgb(t.secondary));
    let at = egui::pos2(header.left() + 16., header.center().y - title.size().y / 2.);
    ui.painter().galley(crate::dir::place(header, at, title.size().x), title, rgb(t.secondary));
    match section {
        Section::Hidden => {}
        Section::Searching => ghosts(ui, 3, waited.unwrap_or_default(), t),
        Section::Failed => {
            egui::Frame::NONE.inner_margin(egui::Margin::symmetric(16, 0)).show(ui, |ui| {
                if crate::loading::error_line(ui, i18n::t("Search failed"), true, rgb(t.error), egui::Align::Min) {
                    out = Some(Out::Retry);
                }
            });
        }
        Section::Empty => {
            ui.horizontal(|ui| {
                ui.add_space(16.);
                ui.colored_label(rgb(t.secondary), i18n::t("No results"));
            });
        }
        Section::Hits(hits, more) => {
            for (i, hit) in hits.iter().enumerate() {
                if crate::touch_list::tapped(&row(ui, hit, &origin(i, hit), t)) {
                    out = Some(Out::Open(i, Box::new(hit.clone())));
                }
            }
            if let Some(waited) = waited {
                ghosts(ui, 1, waited, t);
            }
            match more {
                MoreHits::Available | MoreHits::Failed => {
                    let text = if matches!(more, MoreHits::Failed) { i18n::t("Retry") } else { i18n::t("More results") };
                    ui.horizontal(|ui| {
                        ui.add_space(12.);
                        if crate::touch_list::tapped(&ui.button(text)) {
                            out = Some(Out::More);
                        }
                    });
                }
                MoreHits::Loading => {
                    ui.vertical_centered(|ui| ui.spinner());
                }
                MoreHits::None => {}
            }
        }
    }
    out
}

/// Test hook GNOBBI_EGUI_VIEW=hits[-loading|-pending|-empty|-failed|-one]: the section alone, with made-up chats of two accounts,
/// under two rows of the merged list. GNOBBI_DEBUG_LOADING_T = seconds the search has been running.
#[cfg(debug_assertions)]
pub(crate) fn demo(ctx: &egui::Context, t: &DesignTokens) {
    use crate::{avatar::Avatar, list::AccountMark};
    use matrix_domain::{AccountId, RoomId, RoomScope};
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(state) = view.strip_prefix("hits") else { return };
    thread_local!(static PICTURES: std::cell::RefCell<Option<(egui::TextureHandle, egui::TextureHandle)>> = const { std::cell::RefCell::new(None) });
    let texture = |name: &str, rgb: &[u8]| ctx.load_texture(name, egui::ColorImage::from_rgb([2, 2], rgb), egui::TextureOptions::LINEAR);
    let (family, marta) = PICTURES.with_borrow_mut(|p| p.get_or_insert_with(|| (texture("hits-demo-room", &[0xd9, 0xc0, 0x7a, 0xc8, 0x7a, 0x5a, 0x6a, 0x9f, 0xc8, 0x3f, 0x7a, 0x55]), texture("hits-demo-account", &[0xe8, 0x8a, 0x9a, 0xf2, 0xc2, 0x6b, 0x9a, 0x6a, 0xc8, 0xe8, 0x6a, 0x6a]))).clone());
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    let ago = |minutes: u64| now.saturating_sub(minutes * 60_000);
    let room = |id: &str, name: &str, avatar: Option<&str>, preview: &str, minutes: u64| {
        let mut info = matrix_engine::RoomInfo { last_event_ts: Some(ago(minutes)), ..Default::default() };
        info.avatar = avatar.map(str::to_owned);
        SidebarRoom { scope: RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(id) }, name: name.to_owned(), initials: matrix_desktop::initials(name), preview: preview.to_owned(), time: "", color: matrix_desktop::AVATAR_FALLBACK, unread: 0, info }
    };
    let rooms = [
        room("!f", "Famiglia", Some("mxc://demo/f"), "", 3),
        room("!c", "Condominio via Roma 12", None, "", 50),
        room("!p", "Paolo Neri", None, "", 60 * 26),
        room("!s", "Amministrazione e contabilità dello studio associato Verdi", None, "", 60 * 24 * 40),
        room("!b", "Bollette e scadenze", None, "Paolo: fatto, grazie", 12),
    ];
    let avatars: crate::avatar::Avatars = [("mxc://demo/f".to_owned(), Avatar::Ready(family))].into();
    let found = |room: &str, sender: &str, text: &str, minutes: u64| {
        let at = text.find("bollett").unwrap_or(0);
        MessageHit { room_id: room.to_owned(), event_id: "$e".into(), sender: "@a:s".into(), sender_name: sender.into(), ts: ago(minutes), excerpt: text.into(), matches: vec![at..at + 8], thread_root: None }
    };
    // (hit, account): the chat with Paolo is in both accounts, one row each.
    let hits = [
        (found("!f", "Anna", "Ho pagato la bolletta della luce ieri sera", 3), 0),
        (found("!c", "Amministratore", "Buongiorno a tutti, ricordo che entro venerdì va saldata la bolletta dell'acqua", 50), 1),
        (found("!p", "Paolo Neri", "Mi giri la bolletta del gas?", 60 * 26), 0),
        (found("!p", "Paolo Neri", "Mi giri la bolletta del gas?", 60 * 26), 1),
        (found("!s", "Giovanna De Angelis Montefiore", "In allegato le bollette del trimestre", 60 * 24 * 40), 1),
    ];
    let mark = |account: usize| if account == 0 { AccountMark { avatar: Avatar::Ready(marta.clone()), initial: "M".into(), name: "Marta Verdi".into() } } else { AccountMark { avatar: Avatar::Missing, initial: "S".into(), name: "Studio Verdi".into() } };
    let only: Vec<MessageHit> = hits.iter().map(|h| h.0.clone()).collect();
    let waited = std::time::Duration::from_secs_f64(matrix_desktop::hooks::var("GNOBBI_DEBUG_LOADING_T").ok().and_then(|v| v.parse().ok()).unwrap_or(0.5));
    let (section, waited) = match state {
        "-loading" => (Section::Searching, Some(waited)),
        "-pending" => (Section::Hits(&only[..2], MoreHits::None), Some(waited)),
        "-empty" => (Section::Empty, None),
        "-failed" => (Section::Failed, None),
        _ => (Section::Hits(&only, MoreHits::Available), None),
    };
    let (all, safe) = (ctx.viewport_rect(), ctx.content_rect());
    egui::Area::new(egui::Id::new("hits-demo")).order(egui::Order::Middle).fixed_pos(all.min).show(ctx, |ui| {
        egui::Painter::new(ctx.clone(), ui.layer_id(), all).rect_filled(all, 0., crate::chat_background(t));
        ui.allocate_rect(all, Sense::hover());
        let list = if crate::layout::compact(ctx) { safe } else { egui::Rect::from_min_size(safe.min, Vec2::new(320., safe.height())) };
        egui::Painter::new(ctx.clone(), ui.layer_id(), all).rect_filled(list.with_min_y(all.top()).with_max_y(all.bottom()), 0., crate::list_fill(t));
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(list));
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        crate::dir::scope(&mut ui, |ui| {
            // The chat that matches by name, as the merged list draws it: another account's row has the mark, the shown one's has not.
            for (i, shown) in [(4, false), (2, true)] {
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW), Sense::click());
                crate::list::paint_row(ui, rect, &resp, &rooms[i], egui::Id::new(("hits-demo-row", i)), &avatars, false, (!shown && state != "-one").then(|| mark(1)).as_ref(), (None, false), t);
            }
            let origin = |i: usize, hit: &MessageHit| Origin { room: rooms.iter().find(|r| r.scope.room_id.as_str() == hit.room_id), avatars: &avatars, account: (state != "-one").then(|| mark(hits[i].1)) };
            show(ui, &section, origin, waited, t);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_search_offers_retry() {
        let t = matrix_desktop::Theme::Dark.tokens();
        let (mut asked, avatars) = (false, crate::avatar::Avatars::default());
        crate::media_cards::probe::press(Vec2::new(436., 400.), Some(i18n::t("Retry")), |ui| {
            let out = show(ui, &Section::Failed, |_, _| Origin { room: None, avatars: &avatars, account: None }, None, &t);
            asked |= matches!(out, Some(Out::Retry));
        });
        assert!(asked);
    }

    fn hit(sender: &str, excerpt: &str, matches: Vec<std::ops::Range<usize>>) -> MessageHit {
        MessageHit { room_id: "!r:s".into(), event_id: "$e".into(), sender: "@a:s".into(), sender_name: sender.into(), ts: 1, excerpt: excerpt.into(), matches, thread_root: None }
    }

    fn results(term: &str, hits: Vec<MessageHit>) -> MessageSearchState {
        MessageSearchState::Results { term: term.into(), source: matrix_engine::operations::MessageSource::LocalCache, hits, more: MoreHits::None, partial: false }
    }

    #[test]
    fn merged_section_keeps_one_row_per_account_and_skips_silent_accounts() {
        use matrix_domain::AccountId;
        let (a, b) = (AccountId::new(1), AccountId::new(2));
        let (mine, theirs) = (results("ciao", vec![hit("x", "ciao", vec![0..4])]), results("ciao", vec![hit("x", "ciao", vec![0..4])]));
        let m = Merged::of(&[(Some(a), &mine), (Some(b), &theirs)], "ciao");
        assert!(matches!(m.section(), Section::Hits(h, _) if h.len() == 2));
        assert_eq!((m.slot_of(0), m.slot_of(1)), (Some(1), Some(2)));
        // The other account has no answer for this term: its silence changes nothing.
        let idle = MessageSearchState::Idle;
        assert!(matches!(Merged::of(&[(Some(a), &mine), (Some(b), &idle)], "ciao").section(), Section::Hits(h, _) if h.len() == 1));
        // The shown account decides whether the section shows; others still searching keep the ghost rows when nothing is found.
        assert!(matches!(Merged::of(&[(Some(a), &idle), (Some(b), &theirs)], "ciao").section(), Section::Hidden));
        let none = MessageSearchState::NoResults { term: "ciao".into(), source: matrix_engine::operations::MessageSource::LocalCache };
        let busy = MessageSearchState::Searching { term: "ciao".into() };
        assert!(matches!(Merged::of(&[(Some(a), &none), (Some(b), &busy)], "ciao").section(), Section::Searching));
        assert!(matches!(Merged::of(&[(Some(a), &none), (Some(b), &idle)], "ciao").section(), Section::Empty));
        let bad = MessageSearchState::Error { term: "ciao".into() };
        assert!(matches!(Merged::of(&[(Some(a), &bad), (Some(b), &bad)], "ciao").section(), Section::Failed));
        // The shown account failed: another account's "no results" does not hide it.
        assert!(matches!(Merged::of(&[(Some(a), &bad), (Some(b), &none)], "ciao").section(), Section::Failed));
    }

    /// Seven points a character.
    fn chars(s: &str) -> f32 {
        s.chars().count() as f32 * 7.
    }

    fn pieces(job: &LayoutJob) -> Vec<(&str, Color32)> {
        job.sections.iter().map(|s| (&job.text[s.byte_range.start.0..s.byte_range.end.0], s.format.color)).collect()
    }

    #[test]
    fn the_matched_words_are_marked_and_the_rest_keeps_its_colour() {
        let (who, text, mark) = (Color32::RED, Color32::WHITE, Color32::BLUE);
        let job = line(&hit("Anna", "ciao mondo bello", vec![0..4, 11..16]), 13., who, text, mark, 300., &chars);
        assert_eq!(pieces(&job), [("Anna: ", who), ("ciao", mark), (" mondo ", text), ("bello", mark)]);
        let job = line(&hit("Anna", "nessun segno", vec![]), 13., who, text, mark, 300., &chars);
        assert_eq!(pieces(&job), [("Anna: ", who), ("nessun segno", text)]);
    }

    #[test]
    fn a_word_beyond_the_visible_part_starts_the_text_a_little_before_it() {
        let (who, text, mark) = (Color32::RED, Color32::WHITE, Color32::BLUE);
        let body = "uno due tre quattro cinque sei sette otto nove dieci";
        let at = body.find("nove").unwrap();
        // 150 points = 21 characters: «Anna: » and the first words fit, «nove» does not.
        let job = line(&hit("Anna", body, vec![at..at + 4]), 13., who, text, mark, 150., &chars);
        let shown = pieces(&job);
        assert_eq!(shown.iter().find(|p| p.1 == mark).unwrap().0, "nove");
        // The word is inside the width, as the screen measures it, after a «…» and a little of the words before.
        let before: String = shown.iter().take_while(|p| p.1 != mark).map(|p| p.0).collect();
        assert!(before.starts_with("Anna: …") && before.len() > "Anna: …".len(), "{before}");
        assert!(chars(&format!("{before}nove")) <= 150., "{before}");
        // Too narrow for the whole name and the word: the first name only.
        let job = line(&hit("Anna Maria Rossi", body, vec![at..at + 4]), 13., who, text, mark, 100., &chars);
        assert!(job.text.starts_with("Anna: …"), "{}", job.text);
        // Fits from the start: no «…».
        let job = line(&hit("Anna", body, vec![0..3]), 13., who, text, mark, 150., &chars);
        assert_eq!(pieces(&job)[1], ("uno", mark));
    }

    #[test]
    fn a_range_outside_the_excerpt_is_ignored_not_a_panic() {
        let job = line(&hit("Anna", "ciao", vec![2..40, 0..2]), 13., Color32::RED, Color32::WHITE, Color32::BLUE, 300., &chars);
        assert_eq!(job.text, "Anna: ciao");
    }

    #[test]
    fn only_the_answer_to_the_text_in_the_field_shows() {
        let results = |term: &str, n: usize| MessageSearchState::Results { term: term.into(), source: matrix_engine::operations::MessageSource::LocalCache, hits: vec![hit("A", "x", vec![]); n], more: MoreHits::None, partial: false };
        assert!(matches!(section(&results("ciao", 2), "ciao"), Section::Hits(h, _) if h.len() == 2));
        assert!(matches!(section(&results("cia", 2), "ciao"), Section::Hidden));
        assert!(matches!(section(&results("ciao", 0), "ciao"), Section::Empty));
        assert!(matches!(section(&results("cia", 0), "ciao"), Section::Hidden));
        assert!(matches!(section(&MessageSearchState::Searching { term: "ciao".into() }, "ciao"), Section::Searching));
        assert!(matches!(section(&MessageSearchState::Error { term: "ciao".into() }, "ciao"), Section::Failed));
        assert!(matches!(section(&MessageSearchState::NoResults { term: "ciao".into(), source: matrix_engine::operations::MessageSource::LocalCache }, "ciao"), Section::Empty));
        assert!(matches!(section(&MessageSearchState::Idle, "ciao"), Section::Hidden));
    }

    #[test]
    fn the_screen_reader_reads_chat_account_sender_date_and_text() {
        assert_eq!(label("Famiglia", None, &hit("Anna", "ciao a tutti", vec![]), Some("Lun")), "Famiglia, Anna, Lun, ciao a tutti");
        assert_eq!(label("Famiglia", Some("Marta Verdi"), &hit("Anna", "ciao a tutti", vec![]), Some("Lun")), "Famiglia, Marta Verdi, Anna, Lun, ciao a tutti");
    }

    /// What one frame of the section paints at `width`: the texts and the circles.
    fn painted(width: f32, found: &Section<'_>, mark: bool, waited: Option<std::time::Duration>) -> (Vec<(String, egui::Rect)>, Vec<(egui::Pos2, f32)>, f32) {
        let ctx = crate::icons::test_context();
        let t = matrix_desktop::Theme::Dark.tokens();
        let none = Default::default();
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 600.))), ..Default::default() };
        let mut top = 0.;
        let mut output = ctx.run_ui(input, |ui| {
            top = ui.cursor().top();
            let origin = |_, _: &MessageHit| Origin { room: None, avatars: &none, account: mark.then(|| crate::list::AccountMark { avatar: crate::avatar::Avatar::Missing, initial: "M".into(), name: "Marta Verdi".into() }) };
            show(ui, found, origin, waited, &t);
        });
        output.textures_delta.clear();
        let (mut texts, mut circles) = (vec![], vec![]);
        for s in &output.shapes {
            match &s.shape {
                egui::Shape::Text(g) => texts.push((g.galley.text().to_owned(), g.visual_bounding_rect())),
                egui::Shape::Circle(c) => circles.push((c.center, c.radius)),
                _ => {}
            }
        }
        (texts, circles, top)
    }

    #[test]
    fn the_account_mark_is_whole_on_a_phone_and_no_text_runs_under_it_or_names_the_account() {
        let hits = vec![hit("Anna Maria Rossi", "una frase molto lunga che non entra in una riga stretta e finisce con ciao", vec![70..74])];
        for width in [436., 1280.] {
            let (texts, circles, top) = painted(width, &Section::Hits(&hits, MoreHits::None), true, None);
            // Ring 10, picture 8.5, over the lower corner of the 40 pt chat avatar.
            let ring = circles.iter().find(|c| c.1 == 10.).expect("ring");
            assert!(circles.iter().any(|c| c.1 == 8.5 && c.0 == ring.0));
            // Inside the row: the chat avatar is centred in it, 6 pt from its edges.
            let chat = circles.iter().find(|c| c.1 == 20.).expect("chat avatar");
            assert!(ring.0.x - 10. >= 0. && ring.0.y + 10. <= chat.0.y + ROW / 2., "{ring:?} {chat:?}");
            for (text, rect) in texts.iter().filter(|(_, r)| r.top() >= top + HEADER) {
                assert!(!text.contains("Marta"), "{text}");
                assert!(text == "M" || rect.left() >= ring.0.x + 10., "{text} {rect:?}");
                assert!(rect.right() <= width, "{text} {rect:?}");
            }
            assert!(painted(width, &Section::Hits(&hits, MoreHits::None), false, None).1.iter().all(|c| c.1 != 10.), "one account: no mark");
        }
    }

    #[test]
    fn a_running_search_keeps_room_for_its_ghost_rows() {
        let slow = Some(std::time::Duration::from_secs(1));
        let height = |found: &Section<'_>, waited| {
            let ctx = crate::icons::test_context();
            let t = matrix_desktop::Theme::Dark.tokens();
            let (none, mut h) = (Default::default(), 0.);
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let start = ui.cursor().top();
                show(ui, found, |_, _| Origin { room: None, avatars: &none, account: None }, waited, &t);
                h = ui.cursor().top() - start;
            });
            output.textures_delta.clear();
            h
        };
        // Room is kept from the first frame: the rows under it do not jump when the ghosts fade in.
        assert!(height(&Section::Searching, None) >= HEADER + 3. * ROW);
        let hits = vec![hit("Anna", "ciao", vec![0..4])];
        let (done, more) = (height(&Section::Hits(&hits, MoreHits::None), None), height(&Section::Hits(&hits, MoreHits::None), slow));
        assert!(more >= done + ROW, "{done} {more}");
    }

    #[test]
    fn hit_row_opens_on_tap_and_not_on_scroll_or_catch() {
        let (h, t) = (hit("Anna", "ciao", vec![0..4]), matrix_desktop::Theme::Dark.tokens());
        let mk = || {
            let (h, t) = (h.clone(), t);
            crate::touch_list::pad::Pad::new(move |ui, range, seen| {
                for _ in range {
                    let r = row(ui, &h, &Origin { room: None, avatars: &Default::default(), account: None }, &t);
                    seen.tapped.set(seen.tapped.get() | crate::touch_list::tapped(&r));
                }
            })
        };
        let p = egui::pos2(100., 300.);
        let mut pad = mk();
        pad.down(p);
        pad.drag(p, p - egui::vec2(0., 20.), 4);
        pad.up(p - egui::vec2(0., 20.));
        assert!(!pad.seen.tapped.get(), "a scroll");
        let mut pad = mk();
        pad.fling();
        pad.down(egui::pos2(100., 100.));
        pad.up(egui::pos2(100., 100.));
        assert!(!pad.seen.tapped.get(), "a catch");
        let mut pad = mk();
        pad.down(egui::pos2(100., 100.));
        pad.up(egui::pos2(100., 100.));
        assert!(pad.seen.tapped.get(), "a tap");
    }

    #[test]
    fn the_section_has_a_header_and_a_row_per_hit_and_a_more_button() {
        let ctx = crate::icons::test_context();
        let t = matrix_desktop::Theme::Dark.tokens();
        let hits = vec![hit("Anna", "ciao mondo", vec![0..4]), hit("Luca", "altro ciao", vec![6..10])];
        let found = Section::Hits(&hits, MoreHits::Available);
        let mut height = 0.;
        let none = Default::default();
        let mut out = None;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let start = ui.cursor().top();
            out = show(ui, &found, |_, _| Origin { room: None, avatars: &none, account: None }, None, &t);
            height = ui.cursor().top() - start;
        });
        output.textures_delta.clear();
        assert!(out.is_none());
        assert!(height >= HEADER + 2. * ROW, "{height}");
    }
}
