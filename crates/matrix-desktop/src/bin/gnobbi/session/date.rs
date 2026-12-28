//! «Go to date»: the calendar of the room search and the chat it opens on the chosen day. The day's chat takes the place of the
//! live one in `Session::messages`; the live history waits, and leaving reads the room again.
use super::Session;
use crate::{avatar::Avatar, calendar};
use chrono::{Datelike, NaiveDate};
use eframe::egui;
use matrix_desktop::{DemoHistory, calendar as days, i18n};
use matrix_domain::{EventId, RoomScope, TimelineId};
use matrix_engine::{
    date_jump::{DateError, DateView, DayThumb},
    operations::{OperationCommand, OperationResult},
};

/// Pixels of a day's picture: the largest disc at twice its points and some zoom.
const THUMB: u32 = 144;

type Pictures = std::sync::mpsc::Receiver<Vec<(u32, egui::ColorImage)>>;

#[derive(Default)]
pub struct GoDate {
    /// The room asked about and its first message's time; `None` while the answer is out.
    range: Option<(RoomScope, Option<Result<u64, DateError>>)>,
    pub calendar: Option<calendar::Calendar>,
    /// A chosen day whose chat is on its way.
    pub opening: Option<RoomScope>,
    /// The latest day or page asked: only its answer is taken. It outlives the room (see `Session`'s reset).
    request: u64,
    /// The chat shows a day's view.
    view: Option<View>,
    /// Pictures of a month being decoded.
    pictures: Option<((i32, u32), Pictures)>,
}

impl GoDate {
    /// Another room: all forgotten but the count of what was asked.
    pub(super) fn reset(&mut self) {
        *self = Self { request: self.request, ..Default::default() };
    }
}

#[derive(Clone, Copy)]
struct View {
    at_start: bool,
    at_end: bool,
    /// The page asked and not answered: `true` = newer.
    paging: Option<bool>,
}

impl Session {
    /// The chat on screen is a day's view, not the live one.
    pub fn date_view(&self) -> bool {
        self.date.view.is_some()
    }

    /// The end of a day's view is the live end of the room.
    pub(super) fn date_view_at_end(&self) -> bool {
        self.date.view.is_some_and(|v| v.at_end)
    }

    pub(super) fn date_view_fetch(&self) -> Option<crate::loading::Fetch> {
        self.date.view.map(|v| if v.paging == Some(false) { crate::loading::Fetch::Busy } else { crate::loading::Fetch::Done })
    }

    /// The room search shows its calendar button: the server answered for this room and nothing is on the way.
    pub fn calendar_ready(&self) -> bool {
        self.date.opening.is_none()
            && self.date.view.is_none_or(|v| v.paging.is_none())
            && matches!(&self.date.range, Some((scope, Some(Ok(_)))) if Some(scope) == self.draft_scope.as_ref())
    }

    /// Asks, once per room, whether the server can go to a date; a failure is asked again when the search is opened again.
    pub(super) fn queue_date_range(&mut self) {
        if !self.search_open {
            if matches!(self.date.range, Some((_, Some(Err(DateError::Unavailable))))) {
                self.date.range = None;
            }
            return;
        }
        let Some(scope) = &self.draft_scope else { return };
        if self.date.range.as_ref().is_none_or(|(asked, _)| asked != scope) {
            self.date.range = Some((scope.clone(), None));
            self.op_queue.push(OperationCommand::DateRange { scope: scope.clone() });
        }
    }

    pub fn open_calendar(&mut self) {
        let Some((_, Some(Ok(first_ms)))) = self.date.range else { return };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        let Some(valid) = days::valid_days(&chrono::Local, first_ms, now) else { return };
        let mut cal = calendar::Calendar::new(*valid.start(), *valid.end());
        cal.week_start = matrix_desktop::time_fmt::week_start();
        let month = cal.month;
        self.date.calendar = Some(cal);
        self.ask_pictures(month);
    }

    fn ask_pictures(&mut self, (year, month): (i32, u32)) {
        self.date.pictures = None;
        if let Some(scope) = self.draft_scope.clone() {
            // Only what the device already holds: no request leaves it.
            self.op_queue.push(OperationCommand::DayThumbs { scope, bounds: days::month_bounds(&chrono::Local, year, month) });
        }
    }

    pub fn calendar_action(&mut self, action: calendar::Action, one_column: bool) {
        match action {
            calendar::Action::Close => self.date.calendar = None,
            calendar::Action::Month(year, month) => self.ask_pictures((year, month)),
            calendar::Action::Retry => {
                if let Some(cal) = &mut self.date.calendar {
                    cal.phase = calendar::Phase::Loading;
                    let month = cal.month;
                    self.ask_pictures(month);
                }
            }
            calendar::Action::Day(date) => self.open_date(date, one_column),
        }
    }

    fn open_date(&mut self, date: NaiveDate, one_column: bool) {
        self.date.calendar = None;
        let Some(scope) = self.draft_scope.clone() else { return };
        (self.search_jump, self.jump_term, self.unread_open, self.notice) = (None, None, None, None);
        // One column: the chat must be what is on screen.
        if one_column {
            (self.search_open, self.thread) = (false, None);
        }
        self.date.opening = Some(scope.clone());
        self.date.request += 1;
        // A page of the day being left is no longer waited for.
        if let Some(view) = &mut self.date.view {
            view.paging = None;
        }
        self.op_queue.push(OperationCommand::OpenDate { scope, since_ms: days::day_start_ms(&chrono::Local, date), request: self.date.request });
    }

    /// The reader scrolled a day's view: the next page at the end they reached, one at a time.
    pub fn date_scrolled(&mut self, near_top: bool, near_bottom: bool) {
        let Some(scope) = self.draft_scope.clone() else { return };
        let Some(view) = self.date.view.as_mut().filter(|v| v.paging.is_none() && self.date.opening.is_none()) else { return };
        let newer = if near_bottom && !view.at_end {
            true
        } else if near_top && !view.at_start {
            false
        } else {
            return;
        };
        view.paging = Some(newer);
        self.date.request += 1;
        self.op_queue.push(OperationCommand::DatePage { scope, newer, request: self.date.request });
    }

    /// Back to the live chat: the room is read again as when it was opened, at its end (or at `search_jump`).
    pub fn leave_date_view(&mut self) {
        // A day still on its way is not wanted either.
        self.date.opening = None;
        if self.date.view.take().is_none() {
            return;
        }
        if let Some(scope) = self.draft_scope.clone() {
            self.scroll.set(scope.room_id.as_str(), None);
            self.jump_after_open = self.search_jump.take().map(|jump| (scope, jump));
        }
        self.messages = None;
        self.history.select(None);
    }

    /// The calendar's answers; the others come back.
    pub(super) fn date_result(&mut self, result: OperationResult) -> Result<bool, OperationResult> {
        match result {
            OperationResult::DateRange { scope, result } => {
                if let Some((asked, answer)) = &mut self.date.range && *asked == scope {
                    *answer = Some(result);
                }
            }
            OperationResult::DayThumbs { scope, bounds, thumbs } => self.decode_pictures(scope, bounds, thumbs),
            OperationResult::DateView { scope, request, result } => self.apply_date_view(scope, request, result),
            other => return Err(other),
        }
        Ok(true)
    }

    fn decode_pictures(&mut self, scope: RoomScope, bounds: Vec<u64>, thumbs: Vec<DayThumb>) {
        let Some(cal) = self.date.calendar.as_mut().filter(|_| self.draft_scope.as_ref() == Some(&scope)) else { return };
        let (year, month) = cal.month;
        if days::month_bounds(&chrono::Local, year, month) != bounds {
            return;
        }
        if thumbs.is_empty() {
            cal.phase = calendar::Phase::Ready;
            return;
        }
        // Off the window's thread: an original may be megabytes, and there is one a day.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let pictures = thumbs.iter().filter_map(|t| Some((t.day as u32 + 1, matrix_desktop::composer_image::thumbnail_at(&t.bytes, THUMB)?))).collect();
            let _ = tx.send(pictures);
        });
        self.date.pictures = Some((cal.month, rx));
    }

    /// Puts the decoded pictures on the calendar.
    pub(super) fn drive_date(&mut self, ctx: &egui::Context) -> bool {
        let Some((month, rx)) = &self.date.pictures else { return false };
        let pictures = match rx.try_recv() {
            Ok(pictures) => pictures,
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
                return false;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Vec::new(),
        };
        let month = *month;
        self.date.pictures = None;
        let Some(cal) = self.date.calendar.as_mut().filter(|c| c.month == month) else { return false };
        for (day, image) in pictures {
            let texture = ctx.load_texture(format!("calendar-{}-{}-{day}", month.0, month.1), image, egui::TextureOptions::LINEAR);
            cal.thumbs.insert(day, Avatar::Ready(texture));
        }
        cal.phase = calendar::Phase::Ready;
        true
    }

    fn apply_date_view(&mut self, scope: RoomScope, request: u64, result: Result<DateView, DateError>) {
        if self.draft_scope.as_ref() != Some(&scope) || request != self.date.request {
            return;
        }
        let opening = self.date.opening.take_if(|s| *s == scope).is_some();
        if !opening && self.date.view.is_none_or(|v| v.paging.is_none()) {
            return;
        }
        let view = match result {
            Ok(view) => view,
            Err(error) => {
                if let Some(open) = &mut self.date.view {
                    open.paging = None;
                }
                if error == DateError::Unsupported {
                    self.date.range = Some((scope, Some(Err(error))));
                }
                self.notice = Some(i18n::t(if error == DateError::NoMessage { "Message not available" } else { "Couldn't load messages" }).to_owned());
                return;
            }
        };
        let mut messages = DemoHistory::new(scope, 0);
        messages.prepend_server(view.events);
        if opening {
            self.heights = Default::default();
            self.first_visible = usize::MAX;
            self.near_top = false;
            if messages.events().iter().any(|e| matches!(&e.id.id, TimelineId::Server(id) if *id == view.target)) {
                self.search_jump = Some((EventId::new(view.target.as_str()), false));
            }
        }
        self.messages = Some(messages);
        // shortcut: the view is as the last page saw it (no live edits or reactions until it is left).
        self.date.view = Some(View { at_start: view.at_start, at_end: view.at_end, paging: None });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_engine::history::{HistoryEvent, HistoryPage, HistoryResult, HistorySender};

    fn scope() -> RoomScope {
        super::super::leave_tests::scope("!bots:t.invalid")
    }

    fn row(id: &str) -> HistoryEvent {
        HistoryEvent {
            forwarded: false, poll: None, location: None, redacted: false, event_id: EventId::new(id), body: "text".into(), outgoing: false,
            timestamp_ms: 1, sender: HistorySender::new("@peer:t.invalid", None), video: None, audio: None,
            styles: Vec::new(), mentions: Vec::new(), highlighted: false, thread: None, thread_root: None, reply_to: None,
            status: false, status_row: None, reactions: Vec::new(), utd: false, attachment_name: None, attachment_size: None, media: None,
        }
    }

    fn ids(s: &Session) -> Vec<String> {
        s.messages.as_ref().unwrap().events().iter().filter_map(|e| match &e.id.id { TimelineId::Server(id) => Some(id.as_str().to_owned()), _ => None }).collect()
    }

    /// The answer to the latest thing `s` asked.
    fn view(s: &Session, ids: &[&str], target: &str, at_end: bool) -> OperationResult {
        let view = DateView { target: EventId::new(target), events: ids.iter().map(|id| row(id)).collect(), reactions: Vec::new(), at_start: false, at_end };
        OperationResult::DateView { scope: scope(), request: s.date.request, result: Ok(view) }
    }

    /// A room open on its live chat, with the search panel on it and the engine's history route captured.
    fn open() -> (Session, matrix_engine::Receiver<matrix_engine::history::HistoryRequest>, matrix_engine::Sender<HistoryResult>) {
        let mut s = super::super::leave_tests::session();
        let (requests, results) = s.capture_history();
        s.rest_in(&scope(), 2);
        s.draft_scope = Some(scope());
        (s, requests, results)
    }

    #[test]
    fn the_button_shows_only_when_the_server_can() {
        let (mut s, ..) = open();
        s.queue_date_range();
        assert!(!s.op_queue.iter().any(|c| matches!(c, OperationCommand::DateRange { .. })), "nothing is asked with the search closed");
        s.search_open = true;
        s.queue_date_range();
        s.queue_date_range();
        assert_eq!(s.op_queue.iter().filter(|c| matches!(c, OperationCommand::DateRange { .. })).count(), 1);
        assert!(!s.calendar_ready());
        s.handle_result(OperationResult::DateRange { scope: scope(), result: Err(DateError::Unsupported) });
        assert!(!s.calendar_ready());
        s.search_open = false;
        s.queue_date_range();
        s.search_open = true;
        s.queue_date_range();
        assert_eq!(s.op_queue.iter().filter(|c| matches!(c, OperationCommand::DateRange { .. })).count(), 1, "a server that cannot is not asked again");
        s.date.range = Some((scope(), None));
        s.handle_result(OperationResult::DateRange { scope: scope(), result: Ok(1) });
        assert!(s.calendar_ready());
    }

    #[test]
    fn a_day_opens_the_chat_on_its_first_message_and_bottom_goes_back_live() {
        let (mut s, mut requests, mut results) = open();
        s.search_open = true;
        s.queue_date_range();
        s.handle_result(OperationResult::DateRange { scope: scope(), result: Ok(1_000) });
        s.open_calendar();
        let today = s.date.calendar.as_ref().unwrap().last;
        assert!(matches!(s.op_queue.iter().last(), Some(OperationCommand::DayThumbs { bounds, .. }) if bounds.len() == days::month_bounds(&chrono::Local, today.year(), today.month()).len()));

        s.calendar_action(calendar::Action::Day(today), true);
        assert!(s.date.calendar.is_none() && !s.search_open, "one column: the chat takes the screen");
        assert!(matches!(s.op_queue.iter().last(), Some(OperationCommand::OpenDate { since_ms, .. }) if *since_ms == days::day_start_ms(&chrono::Local, today)));

        let answer = view(&s, &["$before", "$first"], "$first", false);
        s.handle_result(answer);
        assert!(s.date_view());
        assert_eq!(ids(&s), ["$before", "$first"]);
        assert_eq!(s.search_jump, Some((EventId::new("$first"), false)));

        // A live page that was on its way does not land in the day's chat, and nothing older is asked of the live history.
        s.search_jump = None;
        s.history.activity(&scope());
        (s.near_top, s.first_visible) = (true, 0);
        s.drive_history();
        assert!(requests.try_recv().is_err(), "no live read under a day's view");
        let tag = matrix_engine::ViewRequests::new().start(scope()).unwrap();
        assert!(results.try_send(HistoryResult { tag: tag.clone(), page: Ok(HistoryPage { tag, events: vec![row("$live")], next: None, local: vec![] }) }).is_ok());
        s.drive_history();
        assert_eq!(ids(&s), ["$before", "$first"]);

        // Scrolling down asks one newer page at a time.
        s.date_scrolled(false, true);
        s.date_scrolled(false, true);
        assert_eq!(s.op_queue.iter().filter(|c| matches!(c, OperationCommand::DatePage { newer: true, .. })).count(), 1);
        let answer = view(&s, &["$before", "$first", "$after"], "$first", true);
        s.handle_result(answer);
        assert_eq!(ids(&s), ["$before", "$first", "$after"]);
        assert_eq!(s.search_jump, None, "a further page does not move the reader");

        s.leave_date_view();
        assert!(!s.date_view());
        s.drive_history();
        assert!(requests.try_recv().is_ok_and(|r| r.open), "the room is read again");
    }

    #[test]
    fn a_jump_outside_the_day_goes_through_the_live_chat() {
        let (mut s, mut requests, _results) = open();
        s.date.opening = Some(scope());
        let answer = view(&s, &["$first"], "$first", false);
        s.handle_result(answer);
        s.search_jump = None;
        s.jump_to("$elsewhere");
        s.drive_history();
        assert!(!s.date_view());
        assert_eq!(s.search_jump, Some((EventId::new("$elsewhere"), false)), "the jump waits for the room, it is not dropped");
        assert!(requests.try_recv().is_ok_and(|r| r.open));
    }

    #[test]
    fn what_is_sent_from_a_days_view_brings_the_live_chat_back() {
        type Send = fn(&mut Session);
        let sends: [Send; 3] = [
            |s| s.send_sticker_to(scope(), matrix_engine::stickers::Sticker { shortcode: "s".into(), body: "s".into(), url: "mxc://t/s".into(), mimetype: None, width: None, height: None, size: None }),
            |s| s.send_poll(scope(), matrix_domain::PollDraft { question: "q".into(), answers: vec!["a".into(), "b".into()], multiple: false, disclosed: true }),
            |s| s.send_location(matrix_domain::Fix { lat: 0., lon: 0., accuracy: None }, false),
        ];
        for (i, send) in sends.into_iter().enumerate() {
            let (mut s, ..) = open();
            s.date.opening = Some(scope());
            s.handle_result(view(&s, &["$first"], "$first", false));
            assert!(s.date_view());
            send(&mut s);
            assert!(!s.date_view(), "send {i}");
        }
    }

    /// Draws the chat on a phone for some frames, asking for row `jump` on the first one.
    fn draw(ctx: &egui::Context, history: &DemoHistory, heights: &mut crate::timeline::Heights, jump: Option<usize>) -> Vec<usize> {
        for frame in 0..60 {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 700.))), time: Some(frame as f64 / 60.), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let mut acts = Default::default();
                crate::timeline::show(ui, 0, history.events(), history, heights, &Default::default(), &Default::default(), &mut acts, 2, &Default::default(), &matrix_desktop::DARK, jump.filter(|_| frame == 0), None);
            });
            out.textures_delta.clear();
        }
        heights.visible.iter().map(|(i, _)| *i).collect()
    }

    #[test]
    fn a_days_chat_opens_on_its_row_and_never_follows_a_newer_page() {
        let history = |n: usize| {
            let mut h = DemoHistory::new(scope(), 0);
            h.prepend_server((0..n).map(|i| row(&format!("$r{i}"))).collect());
            h
        };
        for detached in [true, false] {
            let ctx = crate::icons::test_context();
            crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
            let mut heights = crate::timeline::Heights::default();
            heights.detached = detached;
            let seen = draw(&ctx, &history(100), &mut heights, Some(50));
            assert!(seen.contains(&50) && !seen.contains(&99), "{detached}: {seen:?}");
            // The reader is at the end of what is loaded when the next page lands.
            assert!(draw(&ctx, &history(100), &mut heights, Some(99)).contains(&99));
            let seen = draw(&ctx, &history(140), &mut heights, None);
            assert_eq!(seen.contains(&139), !detached, "{detached}: {seen:?}");
        }
    }

    #[test]
    fn an_empty_day_and_a_stale_answer_leave_the_chat_alone() {
        let (mut s, ..) = open();
        s.date.opening = Some(scope());
        s.handle_result(OperationResult::DateView { scope: scope(), request: s.date.request, result: Err(DateError::NoMessage) });
        assert!(!s.date_view() && s.date.opening.is_none() && s.notice.is_some());
        let answer = view(&s, &["$late"], "$late", false);
        s.handle_result(answer);
        assert!(!s.date_view(), "an answer nobody waits for");
    }

    fn pick_today(s: &mut Session) {
        s.search_open = true;
        s.queue_date_range();
        s.handle_result(OperationResult::DateRange { scope: scope(), result: Ok(1_000) });
        s.open_calendar();
        let today = s.date.calendar.as_ref().unwrap().last;
        s.calendar_action(calendar::Action::Day(today), true);
    }

    #[test]
    fn a_late_page_of_the_day_just_left_is_not_taken_for_the_new_day() {
        // Left for the live chat, or for another room and back, before picking again.
        for other_room in [false, true] {
            let (mut s, ..) = open();
            pick_today(&mut s);
            let answer = view(&s, &["$a1"], "$a1", false);
            s.handle_result(answer);
            s.date_scrolled(false, true);
            let late = view(&s, &["$a1", "$a2"], "$a1", false);
            s.leave_date_view();
            if other_room {
                s.date.reset();
            }
            pick_today(&mut s);
            s.handle_result(late);
            assert!(!s.date_view() && s.date.opening.is_some(), "{other_room}: the old page is dropped");
            let answer = view(&s, &["$b1"], "$b1", false);
            s.handle_result(answer);
            assert_eq!(ids(&s), ["$b1"]);
        }
    }

    #[test]
    fn a_message_sent_while_a_day_is_on_its_way_cancels_it() {
        let (mut s, ..) = open();
        pick_today(&mut s);
        s.submit_draft("hello".into());
        let answer = view(&s, &["$a1"], "$a1", false);
        s.handle_result(answer);
        assert!(!s.date_view() && s.date.opening.is_none());
    }
}
