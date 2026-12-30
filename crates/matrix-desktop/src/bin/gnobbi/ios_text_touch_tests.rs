//! iOS: a finger on a text field behaves like on a `UITextField` (measured on the iOS 27.2 simulator). The gestures
//! are egui's, the menu and the magnifier are the system's: here we check what egui asks for.
use eframe::egui::{self, OutputCommand, Pos2, TextTouch, TouchPhase, Vec2, vec2};

const TEXT: &str = "casa bella giornata";

struct Field {
    ctx: egui::Context,
    text: String,
    multiline: bool,
    time: f64,
    scrolled: f32,
    password: bool,
    /// egui asked to end the keyboard's composition in the last frames.
    interrupted: bool,
}

impl Field {
    fn new(text: &str, multiline: bool) -> Self {
        let ctx = egui::Context::default();
        ctx.set_os(egui::os::OperatingSystem::IOS);
        let mut field = Field { ctx, text: text.to_owned(), multiline, time: 0.0, scrolled: 0.0, password: false, interrupted: false };
        field.frame(vec![]);
        field.frame(vec![]);
        field
    }

    fn id() -> egui::Id {
        egui::Id::new("field")
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> Vec<TextTouch> {
        let raw = egui::RawInput {
            time: Some(self.time),
            events,
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(400., 800.))),
            ..Default::default()
        };
        let (text, multiline, password, scrolled) = (&mut self.text, self.multiline, self.password, &mut self.scrolled);
        let mut out = self.ctx.run_ui(raw, |ui| {
            egui::ScrollArea::vertical().scroll_source(egui::scroll_area::ScrollSource::ALL).show(ui, |ui| {
                ui.add_space(100.);
                let edit = if multiline { egui::TextEdit::multiline(text) } else { egui::TextEdit::singleline(text) };
                ui.add(edit.id(Self::id()).password(password).desired_width(300.));
                ui.add_space(2000.);
            });
            *scrolled = ui.ctx().read_response(Self::id()).map_or(0.0, |r| r.rect.top());
        });
        out.textures_delta.clear();
        self.interrupted |= out.platform_output.ime.is_some_and(|ime| ime.should_interrupt_composition);
        out.platform_output
            .commands
            .into_iter()
            .filter_map(|c| match c {
                OutputCommand::TextTouch(t) => Some(t),
                _ => None,
            })
            .collect()
    }

    fn finger(phase: TouchPhase, pos: Pos2) -> Vec<egui::Event> {
        let touch = egui::Event::Touch { device_id: egui::TouchDeviceId(0), id: egui::TouchId(0), phase, pos, force: None };
        let pressed = phase == TouchPhase::Start;
        let button = egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        match phase {
            TouchPhase::Start => vec![touch, egui::Event::PointerMoved(pos), button],
            TouchPhase::Move => vec![touch, egui::Event::PointerMoved(pos)],
            _ => vec![touch, button, egui::Event::PointerGone],
        }
    }

    fn step(&mut self, dt: f64, events: Vec<egui::Event>) -> Vec<TextTouch> {
        self.time += dt;
        self.frame(events)
    }

    /// A tap; 0.5 s after the previous gesture, so it is not counted as a double tap.
    fn tap(&mut self, pos: Pos2) -> Vec<TextTouch> {
        self.tap_after(0.5, pos)
    }

    fn tap_after(&mut self, pause: f64, pos: Pos2) -> Vec<TextTouch> {
        let mut out = self.step(pause, Self::finger(TouchPhase::Start, pos));
        out.extend(self.step(0.05, Self::finger(TouchPhase::End, pos)));
        out.extend(self.step(0.01, vec![]));
        out
    }

    fn cursor(&self) -> (usize, usize) {
        let state = egui::TextEdit::load_state(&self.ctx, Self::id()).unwrap();
        let [a, b] = state.cursor.char_range().unwrap().sorted_cursors();
        (a.index.0, b.index.0)
    }

    fn focused(&self) -> bool {
        self.ctx.memory(|m| m.has_focus(Self::id()))
    }

    /// A point on the given character of the first line (the middle of its left half).
    fn at(&self, index: usize) -> Pos2 {
        let rect = self.ctx.read_response(Self::id()).unwrap().rect;
        let font = egui::TextStyle::Body.resolve(&self.ctx.global_style());
        let width = |n: usize| {
            let head: String = self.text.chars().take(n).collect();
            self.ctx.fonts_mut(|f| f.layout_no_wrap(head, font.clone(), egui::Color32::WHITE)).size().x
        };
        let (from, to) = (width(index), width(index + 1));
        rect.left_top() + vec2(4. + from + (to - from) * 0.25, 9.)
    }
}

fn menu(out: &[TextTouch]) -> Option<bool> {
    out.iter().rev().find_map(|t| match t {
        TextTouch::Menu { selection, .. } => Some(Some(*selection)),
        TextTouch::HideMenu => Some(None),
        TextTouch::Loupe(_) => None,
    })?
}

#[test]
fn a_tap_on_an_unfocused_field_goes_to_the_nearest_word_edge_without_a_menu() {
    let mut field = Field::new(TEXT, false);
    let out = field.tap(field.at(3));
    assert!(field.focused());
    assert_eq!(field.cursor(), (4, 4), "end of «casa»");
    assert_eq!(menu(&out), None);
}

#[test]
fn a_tap_elsewhere_in_the_focused_field_moves_the_cursor_without_a_menu() {
    let mut field = Field::new(TEXT, false);
    field.tap(field.at(3));
    let out = field.tap(field.at(6));
    assert_eq!(field.cursor(), (5, 5), "start of «bella»");
    assert_eq!(menu(&out), None);
}

#[test]
fn a_tap_on_the_cursor_shows_the_menu() {
    let mut field = Field::new(TEXT, false);
    field.tap(field.at(3));
    let out = field.tap(field.at(3));
    assert_eq!(menu(&out), Some(false));
    assert_eq!(field.cursor(), (4, 4));
}

#[test]
fn a_double_tap_selects_the_word_and_shows_the_menu() {
    let mut field = Field::new(TEXT, false);
    field.tap(field.at(7));
    let mut out = field.tap(field.at(7));
    out.extend(field.tap_after(0.1, field.at(7)));
    assert_eq!(field.cursor(), (5, 10));
    assert_eq!(menu(&out), Some(true));
}

#[test]
fn a_tap_on_the_selection_hides_and_shows_the_menu_and_keeps_it() {
    let mut field = Field::new(TEXT, false);
    field.tap(field.at(7));
    field.tap_after(0.1, field.at(7));
    let out = field.tap(field.at(7));
    assert_eq!((field.cursor(), menu(&out)), ((5, 10), None));
    assert!(out.contains(&TextTouch::HideMenu));
    let out = field.tap(field.at(7));
    assert_eq!((field.cursor(), menu(&out)), ((5, 10), Some(true)));
    let out = field.tap(field.at(1));
    assert_eq!(field.cursor(), (0, 0), "outside the selection: the cursor, at the nearest word edge");
    assert_eq!(menu(&out), None);
}

#[test]
fn a_tap_in_the_blank_after_fully_selected_text_drops_the_selection() {
    let mut field = Field::new("proissimo", false);
    field.tap(field.at(3));
    field.tap_after(0.1, field.at(3));
    assert_eq!(field.cursor(), (0, 9));
    // As a UITextField: the blank right of the highlight is outside the selection.
    let blank = field.at(8) + vec2(150., 0.);
    let out = field.tap(blank);
    assert_eq!((field.cursor(), menu(&out)), ((9, 9), None));
}

#[test]
fn in_a_multiline_field_the_blank_after_a_line_or_below_the_text_is_outside_the_selection() {
    let mut field = Field::new("casa\nbella", true);
    let first = field.at(3);
    field.tap(first);
    field.tap_after(0.1, first);
    assert_eq!(field.cursor(), (0, 4));
    let out = field.tap(first + vec2(150., 0.));
    assert_eq!((field.cursor(), menu(&out)), ((4, 4), None), "right of the line");

    // The second line, and well under it.
    let second = field.ctx.read_response(Field::id()).unwrap().rect.left_top() + vec2(14., 26.);
    field.tap_after(1.0, second);
    field.tap_after(0.1, second);
    assert_eq!(field.cursor(), (5, 10));
    let out = field.tap(second + vec2(0., 28.));
    assert_eq!((field.cursor(), menu(&out)), ((10, 10), None), "below the text");
}

#[test]
fn a_triple_tap_selects_the_paragraph_and_shows_the_menu() {
    let mut field = Field::new("casa bella\nseconda riga", true);
    field.tap(field.at(2));
    field.tap_after(0.08, field.at(2));
    let out = field.tap_after(0.08, field.at(2));
    assert_eq!(field.cursor().0, 0);
    assert!((10..=11).contains(&field.cursor().1), "{:?}", field.cursor());
    assert_eq!(menu(&out), Some(true));
}

#[test]
fn holding_shows_the_magnifier_the_cursor_follows_the_finger_and_lifting_shows_no_menu() {
    let mut field = Field::new(TEXT, false);
    field.tap(field.at(3));
    let (from, to, top) = (field.at(7), field.at(13), field.scrolled);
    let mut out = field.step(0.5, Field::finger(TouchPhase::Start, from));
    assert_eq!(field.cursor(), (4, 4), "nothing moves on the press");
    out.extend(field.step(0.55, vec![]));
    assert_eq!(field.cursor(), (7, 7), "the exact character, not the word edge");
    assert!(out.iter().any(|t| matches!(t, TextTouch::Loupe(Some(_)))), "{out:?}");
    out.extend(field.step(0.4, Field::finger(TouchPhase::Move, to)));
    let end = field.cursor();
    assert!(end.0 == end.1 && (12..=13).contains(&end.0), "no selection while dragging, the cursor at the finger: {end:?}");
    out.extend(field.step(0.2, Field::finger(TouchPhase::End, to)));
    out.extend(field.step(0.01, vec![]));
    assert!(out.contains(&TextTouch::Loupe(None)));
    assert_eq!((field.cursor(), menu(&out)), (end, None));
    assert_eq!(field.scrolled, top, "the page stays while the magnifier is up");
}

#[test]
fn holding_on_the_cursor_without_moving_shows_the_menu() {
    let mut field = Field::new(TEXT, false);
    field.tap(field.at(3));
    let at = field.at(4);
    let mut out = field.step(0.5, Field::finger(TouchPhase::Start, at));
    out.extend(field.step(0.55, vec![]));
    out.extend(field.step(0.5, Field::finger(TouchPhase::End, at)));
    out.extend(field.step(0.01, vec![]));
    assert_eq!((field.cursor(), menu(&out)), ((4, 4), Some(false)));
}

#[test]
fn holding_an_unfocused_field_focuses_it_without_a_menu() {
    let mut field = Field::new(TEXT, false);
    let at = field.at(7);
    let mut out = field.step(0.5, Field::finger(TouchPhase::Start, at));
    out.extend(field.step(0.55, vec![]));
    out.extend(field.step(0.5, Field::finger(TouchPhase::End, at)));
    out.extend(field.step(0.01, vec![]));
    assert!(field.focused());
    assert_eq!((field.cursor(), menu(&out)), ((7, 7), None));
}

#[test]
fn scrolling_from_the_field_scrolls_closes_the_menu_and_keeps_the_selection() {
    let mut field = Field::new(TEXT, false);
    field.tap(field.at(7));
    field.tap_after(0.1, field.at(7));
    let (start, top) = (field.at(1), field.scrolled);
    let mut out = field.step(0.5, Field::finger(TouchPhase::Start, start));
    for step in 1..=5 {
        out.extend(field.step(0.02, Field::finger(TouchPhase::Move, start - Vec2::new(0., 12. * step as f32))));
    }
    out.extend(field.step(0.02, Field::finger(TouchPhase::End, start - vec2(0., 60.))));
    assert!(field.scrolled < top, "the page scrolls");
    assert_eq!(field.cursor(), (5, 10));
    assert!(out.contains(&TextTouch::HideMenu));
    assert_eq!(menu(&out), None);
}

#[test]
fn a_tap_outside_closes_the_menu() {
    let mut field = Field::new(TEXT, false);
    field.tap(field.at(7));
    field.tap_after(0.1, field.at(7));
    let out = field.tap(egui::pos2(380., 700.));
    assert_eq!(menu(&out), None);
    assert!(out.contains(&TextTouch::HideMenu));
}

#[test]
fn elsewhere_than_ios_nothing_changes() {
    let mut field = Field::new(TEXT, false);
    field.ctx.set_os(egui::os::OperatingSystem::Nix);
    let mut out = field.tap(field.at(7));
    out.extend(field.tap_after(0.1, field.at(7)));
    assert_eq!(field.cursor(), (5, 10));
    assert!(out.is_empty());
    field.tap(field.at(7));
    assert_eq!(field.cursor(), (7, 7), "the exact character");
}

#[test]
fn a_double_tap_on_the_space_after_a_word_selects_that_word_only() {
    let mut field = Field::new(TEXT, false);
    field.tap(field.at(3));
    field.tap(field.at(10));
    field.tap_after(0.1, field.at(10));
    assert_eq!(field.cursor(), (5, 10), "«bella», not «bella giornata»");
}

#[test]
fn a_double_tap_in_any_word_selects_that_word_only() {
    for (at, word) in [(1, (0, 4)), (7, (5, 10)), (13, (11, 19)), (17, (11, 19))] {
        let mut field = Field::new(TEXT, false);
        field.tap(field.at(3));
        field.tap(field.at(at));
        field.tap_after(0.1, field.at(at));
        assert_eq!(field.cursor(), word, "at {at}");
    }
}

#[test]
fn a_password_field_is_one_word_so_a_double_tap_selects_all_of_it() {
    let mut field = Field::new(TEXT, false);
    field.password = true;
    field.frame(vec![]);
    let at = egui::pos2(field.at(0).x + 20., field.at(0).y);
    field.tap(at);
    assert_eq!(field.cursor(), (0, 0), "no word edges inside a password");
    field.tap(at);
    field.tap_after(0.1, at);
    assert_eq!(field.cursor(), (0, 19));
}

#[test]
fn select_all_is_offered_only_with_text_and_no_selection() {
    let select_all = |out: &[TextTouch]| out.iter().find_map(|t| match t {
        TextTouch::Menu { select_all, .. } => Some(*select_all),
        _ => None,
    });
    for (text, offered) in [(TEXT, true), ("", false)] {
        let mut field = Field::new(text, false);
        let at = egui::pos2(20., field.ctx.read_response(Field::id()).unwrap().rect.center().y);
        field.tap(at);
        assert_eq!(select_all(&field.tap(at)), Some(offered), "{text:?}");
    }
    let mut field = Field::new(TEXT, false);
    field.tap(field.at(7));
    assert_eq!(select_all(&field.tap_after(0.1, field.at(7))), Some(false), "a selection");
}

#[test]
fn off_the_rows_the_magnifier_keeps_the_column_and_the_page_stays() {
    for (multiline, text) in [(false, TEXT), (true, "casa bella giornata\nseconda riga lunga\nterza riga")] {
        let mut field = Field::new(text, multiline);
        field.tap(field.at(3));
        let (from, top) = (field.at(7), field.scrolled);
        // In the multiline field the finger starts on the first of three rows.
        let rows = field.ctx.read_response(Field::id()).unwrap().rect.height() - 4.;
        field.step(0.5, Field::finger(TouchPhase::Start, from));
        field.step(0.55, vec![]);
        for dy in [-20., -60., 0., 20., 60.] {
            field.step(0.1, Field::finger(TouchPhase::Move, from + vec2(0., dy)));
            let (at, _) = field.cursor();
            if !multiline || dy <= 0. {
                assert_eq!(at, 7, "multiline={multiline} dy={dy}");
            } else if dy < rows {
                assert!((20..39).contains(&at), "multiline={multiline} dy={dy}: the second row, {at}");
            } else {
                assert!((40..49).contains(&at), "multiline={multiline} dy={dy}: the last row, not the end, {at}");
            }
            assert_eq!(field.scrolled, top, "multiline={multiline} dy={dy}");
        }
    }
}

#[test]
fn a_second_tap_on_the_cursor_hides_the_menu() {
    let mut field = Field::new(TEXT, false);
    field.tap(field.at(3));
    assert_eq!(menu(&field.tap(field.at(3))), Some(false));
    let out = field.tap(field.at(3));
    assert_eq!((menu(&out), out.contains(&TextTouch::HideMenu)), (None, true));
    assert_eq!(menu(&field.tap(field.at(3))), Some(false));
}

fn key(key: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
    [true, false].map(|pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }).to_vec()
}

#[test]
fn typing_closes_the_menu() {
    let mut field = Field::new(TEXT, false);
    field.tap(field.at(7));
    field.tap_after(0.1, field.at(7));
    let out = field.step(0.3, vec![egui::Event::Text("x".to_owned())]);
    assert_eq!(out, [TextTouch::HideMenu]);
    assert!(field.step(0.1, vec![egui::Event::Text("y".to_owned())]).is_empty(), "already closed");
    // The next tap on the cursor opens it, it does not «hide» a menu that is gone.
    let (at, _) = field.cursor();
    assert_eq!(menu(&field.tap(field.at(at))), Some(false));
}

#[test]
fn after_select_all_the_menu_is_still_up() {
    let mut field = Field::new(TEXT, false);
    field.tap(field.at(3));
    field.tap(field.at(3));
    // As the menu's «Select All» arrives from winit, which then shows the menu again.
    let out = field.step(0.3, key(egui::Key::A, egui::Modifiers { command: true, mac_cmd: true, ..Default::default() }));
    assert!(out.is_empty(), "{out:?}");
    let out = field.tap(field.at(7));
    assert_eq!((field.cursor(), out), ((0, 19), vec![TextTouch::HideMenu]));
}

#[test]
fn a_tap_ends_the_keyboard_composition() {
    let mut field = Field::new(TEXT, false);
    field.tap(field.at(3));
    field.step(0.1, vec![egui::Event::Ime(egui::ImeEvent::Preedit { text: "xy".to_owned(), active_range_chars: None })]);
    field.step(0.1, vec![]);
    field.interrupted = false;
    field.tap(field.at(15));
    assert!(field.interrupted);
}

#[test]
fn an_ipad_pointer_keeps_the_pointer_gestures() {
    let mut field = Field::new(TEXT, false);
    field.ctx.data_mut(|d| d.insert_temp(egui::Id::new("winit_pointer_hover"), true));
    field.step(0.1, vec![]);
    field.tap(field.at(3));
    let out = field.tap(field.at(7));
    assert_eq!((field.cursor(), out), ((7, 7), vec![]), "the exact character, no system menu");
}

/// What egui-winit sends when iOS cancels a touch: no button release.
fn cancel(pos: Pos2) -> Vec<egui::Event> {
    let phase = TouchPhase::Cancel;
    let touch = egui::Event::Touch { device_id: egui::TouchDeviceId(0), id: egui::TouchId(0), phase, pos, force: None };
    vec![touch, egui::Event::PointerGone]
}

#[test]
fn a_cancelled_short_touch_does_nothing() {
    let mut field = Field::new(TEXT, false);
    field.tap(field.at(3));
    let at = field.at(12);
    let mut out = field.step(0.5, Field::finger(TouchPhase::Start, at));
    out.extend(field.step(0.1, cancel(at)));
    out.extend(field.step(0.5, vec![]));
    out.extend(field.step(1.0, vec![]));
    assert!(!out.iter().any(|t| matches!(t, TextTouch::Loupe(_))), "{out:?}");
    assert_eq!(field.cursor(), (4, 4));
}

/// A long press on «giornata» that the system cancels with the magnifier up.
fn cancelled_hold(field: &mut Field) -> Vec<TextTouch> {
    let at = field.at(12);
    let mut out = field.step(0.5, Field::finger(TouchPhase::Start, at));
    out.extend(field.step(0.55, vec![]));
    out.extend(field.step(0.1, cancel(at)));
    out
}

#[test]
fn a_cancelled_hold_closes_the_magnifier_and_a_tap_far_away_leaves_the_field_alone() {
    let mut field = Field::new(TEXT, false);
    field.tap(field.at(3));
    let out = cancelled_hold(&mut field);
    assert_eq!(out.last(), Some(&TextTouch::Loupe(None)), "{out:?}");
    assert_eq!(field.cursor(), (4, 4), "as before the touch");
    assert!(field.focused());
    assert!(field.step(1.0, vec![]).is_empty());
    let out = field.tap(egui::pos2(350., 600.));
    assert!(out.is_empty(), "{out:?}");
    assert_eq!(field.cursor(), (4, 4));
}

#[test]
fn after_a_cancelled_hold_a_tap_on_the_field_works() {
    let mut field = Field::new(TEXT, false);
    field.tap(field.at(3));
    cancelled_hold(&mut field);
    field.tap(field.at(16));
    assert_eq!(field.cursor(), (19, 19), "end of «giornata», the nearest word edge");
    assert!(field.step(1.0, vec![]).is_empty());
}

#[test]
fn a_cancelled_hold_keeps_the_selection_and_does_not_focus() {
    let mut field = Field::new(TEXT, false);
    field.tap(field.at(7));
    field.tap_after(0.1, field.at(7));
    cancelled_hold(&mut field);
    assert_eq!(field.cursor(), (5, 10));

    let mut field = Field::new(TEXT, false);
    cancelled_hold(&mut field);
    field.step(0.1, vec![]);
    assert!(!field.focused());
}
