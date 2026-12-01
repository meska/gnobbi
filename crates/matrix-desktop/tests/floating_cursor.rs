//! iOS floating cursor (space-bar trackpad): the focused TextEdit places its caret by displacement.
use eframe::egui::{Context, Event, FloatingCursor, ImeEvent, Id, RawInput, Rect, TextEdit, pos2, vec2};

struct Field {
    ctx: Context,
    id: Id,
    text: String,
    focus: bool,
    time: f64,
}

impl Field {
    fn new(text: &str, focus: bool) -> Self {
        let mut f = Self { ctx: Context::default(), id: Id::unique("f"), text: text.into(), focus, time: 0.0 };
        f.frame(vec![]);
        f
    }

    /// Returns the caret (char index) after the frame.
    fn frame(&mut self, events: Vec<Event>) -> Option<usize> {
        self.time += 0.1;
        let (id, focus) = (self.id, self.focus);
        let text = &mut self.text;
        let mut out = self.ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(300.0, 300.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            },
            |ui| {
                if focus {
                    ui.memory_mut(|m| m.request_focus(id));
                }
                ui.add(TextEdit::multiline(text).id(id).desired_width(300.0));
            },
        );
        out.textures_delta.clear();
        eframe::egui::TextEdit::load_state(&self.ctx, self.id)
            .and_then(|s| s.cursor.char_range())
            .map(|r| r.primary.index.0)
    }

    fn gesture(&mut self, steps: Vec<FloatingCursor>) -> Option<usize> {
        let mut last = None;
        for s in steps {
            last = self.frame(vec![Event::FloatingCursor(s)]);
        }
        last
    }
}

fn start() -> FloatingCursor {
    FloatingCursor::Begin(pos2(500.0, 500.0))
}

#[test]
fn moving_right_on_one_line_lands_on_a_later_character_and_release_keeps_it() {
    let mut f = Field::new("hello world", true);
    f.frame(vec![]); // caret at the end (11); go to the start
    let home = f.gesture(vec![start(), FloatingCursor::Update(pos2(0.0, 500.0)), FloatingCursor::End]);
    assert_eq!(home, Some(0), "a big move left lands on the first character");
    let there = f.gesture(vec![start(), FloatingCursor::Update(pos2(530.0, 500.0)), FloatingCursor::End]);
    let there = there.unwrap();
    assert!((1..11).contains(&there), "30 points right of the start is inside the text: {there}");
    assert_eq!(f.frame(vec![]), Some(there), "no residual gesture: the caret stays");
}

#[test]
fn vertical_movement_changes_line() {
    let mut f = Field::new("aaaa\nbbbb\ncccc", true);
    // caret at the end of "cccc" (14); go up two lines, then release
    let up = f.gesture(vec![start(), FloatingCursor::Update(pos2(500.0, 460.0)), FloatingCursor::End]).unwrap();
    assert!(up <= 4, "two lines up is the first line: {up}");
    let down = f.gesture(vec![start(), FloatingCursor::Update(pos2(500.0, 600.0)), FloatingCursor::End]).unwrap();
    assert!(down >= 10, "far down is the last line: {down}");
}

#[test]
fn end_without_begin_and_events_without_focus_do_nothing() {
    let mut f = Field::new("hello", true);
    let before = f.frame(vec![]);
    assert_eq!(f.gesture(vec![FloatingCursor::Update(pos2(0.0, 0.0)), FloatingCursor::End]), before);

    let mut unfocused = Field::new("hello", false);
    let before = unfocused.frame(vec![]);
    assert_eq!(
        unfocused.gesture(vec![start(), FloatingCursor::Update(pos2(0.0, 0.0)), FloatingCursor::End]),
        before
    );
}

#[test]
fn gesture_during_a_composition_does_not_duplicate_the_preedit() {
    let mut f = Field::new("hello ", true);
    let preedit = |t: &str| Event::Ime(ImeEvent::Preedit { text: t.into(), active_range_chars: None });
    f.frame(vec![preedit("xy")]);
    assert_eq!(f.text, "hello xy");
    f.gesture(vec![start(), FloatingCursor::Update(pos2(0.0, 500.0)), FloatingCursor::End]);
    f.frame(vec![preedit("xyz")]);
    assert_eq!(f.text, "hello xyz");
}
