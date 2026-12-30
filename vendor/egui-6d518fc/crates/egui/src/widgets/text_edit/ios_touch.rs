//! A finger on a text field on iOS, as on a `UITextField`: taps snap to word edges, the system edit menu comes with a
//! tap on the cursor or the selection and with a double or triple tap, holding brings the magnifier.

use emath::{Pos2, Rect, pos2};
use epaint::text::cursor::CCursor;
use unicode_segmentation::UnicodeSegmentation as _;

use crate::{
    Event, Key, OutputCommand, Response, TextTouch, Ui,
    text_selection::{CCursorRange, TextCursorState, text_cursor_state},
};

/// How long a still finger takes to become a long press, as in UIKit.
const HOLD: f64 = 0.5;

#[derive(Clone, Copy)]
struct Press {
    at: f64,
    pos: Pos2,
    selection: Option<CCursorRange>,
    focused: bool,
    held: bool,
    moved: bool,
}

/// Runs every frame; true when the field takes the focus and its cursor was placed.
/// `cursor_at` and `caret` map between global points and the text.
pub(super) fn interact(
    ui: &Ui,
    response: &Response,
    state: &mut TextCursorState,
    text: &str,
    cursor_at: impl Fn(Pos2) -> CCursor,
    caret: impl Fn(CCursor) -> Rect,
) -> bool {
    let id = response.id.with("ios_touch");
    let menu_id = response.id.with("ios_menu_open");
    let mut menu_open = ui.data(|d| d.get_temp::<bool>(menu_id)).unwrap_or(false);
    let mut press = ui.data(|d| d.get_temp::<Press>(id));
    let (time, pos, pressed, down, released, edited, selected_all) = ui.input(|i| {
        let edited = i.events.iter().any(|e| {
            matches!(e, Event::Copy | Event::Cut | Event::Paste(_) | Event::Text(_) | Event::Key { pressed: true, .. })
        });
        let selected_all = i.events.iter().any(
            |e| matches!(e, Event::Key { key: Key::A, pressed: true, modifiers, .. } if modifiers.command),
        );
        let p = &i.pointer;
        (i.time, p.interact_pos(), p.primary_pressed(), p.primary_down(), p.primary_released(), edited, selected_all)
    });
    let send = |request| ui.ctx().send_cmd(OutputCommand::TextTouch(request));
    // The system menu does not see the keyboard: close it. Not after «Select All», which keeps it up.
    if menu_open && edited && !selected_all {
        menu_open = false;
        send(TextTouch::HideMenu);
    }

    if pressed
        && (response.is_pointer_button_down_on() || response.contains_pointer())
        && let Some(pos) = pos
    {
        press = Some(Press {
            at: time,
            pos,
            selection: state.char_range(),
            focused: response.has_focus(),
            held: false,
            moved: false,
        });
    }

    // A touch cancelled by the system never releases the button: the pointer is gone with the button still down.
    // The gesture ends with nothing done, as before the touch.
    if down
        && ui.input(|i| i.pointer.latest_pos().is_none())
        && let Some(cancelled) = press.take()
        && cancelled.held
    {
        send(TextTouch::Loupe(None));
        state.set_char_range(cancelled.selection);
        if !cancelled.focused {
            response.surrender_focus();
        }
    }

    let mut focus = false;
    let mut show_menu = false;
    if let Some(mut current) = press {
        let finger = pos.unwrap_or(current.pos);
        let slack = ui.ctx().options(|o| o.input_options.max_click_dist);
        if !current.held && !current.moved && (finger - current.pos).length() > slack {
            // A scroll.
            current.moved = true;
            menu_open = false;
            send(TextTouch::HideMenu);
        }
        if down && !current.held && !current.moved {
            if time - current.at >= HOLD {
                current.held = true;
                menu_open = false;
                send(TextTouch::HideMenu);
            } else {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(HOLD - (time - current.at)));
            }
        }
        if current.held && down {
            // The drag is the magnifier's, not the scroll area's.
            ui.ctx().set_dragged_id(response.id);
            // As UITextField, the finger's column on the nearest row: off the rows the galley answers with the text's ends.
            let first = caret(CCursor::new(0)).center().y;
            let last = caret(CCursor::new(text.chars().count())).center().y;
            let cursor = cursor_at(pos2(finger.x, finger.y.clamp(first, last)));
            state.set_char_range(Some(CCursorRange::one(cursor)));
            send(TextTouch::Loupe(Some((finger, caret(cursor)))));
            focus = true;
        }
        press = down.then_some(current);

        if !down {
            if current.held {
                send(TextTouch::Loupe(None));
                // Held on the cursor itself: the menu. After placing it elsewhere: nothing.
                let on_cursor = state.char_range().is_some_and(|now| {
                    now.is_empty() && current.selection.is_some_and(|was| was.is_empty() && was.primary.index == now.primary.index)
                });
                show_menu = released && current.focused && on_cursor;
                focus = true;
            } else if released && !current.moved {
                let cursor = cursor_at(finger);
                let selection = state.char_range().filter(|range| !range.is_empty());
                // In the blank past a line or the text `cursor_at` still gives the nearest character: the finger
                // has to be on it too.
                let at = caret(cursor);
                let on_selection = selection.is_some_and(|range| {
                    let [min, max] = range.sorted_cursors();
                    (min.index..=max.index).contains(&cursor.index)
                        && at.expand2(emath::vec2(at.height() / 2.0, 0.0)).contains(finger)
                });
                focus = true;
                if response.double_clicked() {
                    state.set_char_range(Some(word_at(text, cursor)));
                    show_menu = true;
                } else if response.triple_clicked() {
                    state.set_char_range(Some(text_cursor_state::select_line_at(text, cursor)));
                    show_menu = true;
                } else {
                    let target = word_edge(text, cursor);
                    let on_cursor = selection.is_none()
                        && state.char_range().is_some_and(|old| old.primary.index == target.index);
                    if current.focused && (on_selection || on_cursor) {
                        // On the cursor or the selection the tap shows and hides the menu.
                        show_menu = !menu_open;
                        if menu_open {
                            menu_open = false;
                            send(TextTouch::HideMenu);
                        }
                    } else {
                        state.set_char_range(Some(CCursorRange::one(target)));
                        menu_open = false;
                        send(TextTouch::HideMenu);
                    }
                }
            }
        }
    } else if pressed && menu_open {
        // A finger somewhere else.
        menu_open = false;
        send(TextTouch::HideMenu);
    }

    if show_menu && let Some(range) = state.char_range() {
        let [min, max] = range.sorted_cursors();
        send(TextTouch::Menu {
            rect: caret(min).union(caret(max)),
            selection: min.index != max.index,
            select_all: min.index == max.index && !text.is_empty(),
        });
        menu_open = true;
    }

    ui.data_mut(|d| {
        d.insert_temp(menu_id, menu_open);
        if let Some(press) = press {
            d.insert_temp(id, press);
        } else {
            d.remove::<Press>(id);
        }
    });
    focus
}

/// The word (or run of spaces) holding the character `at`. Not egui's `select_word_at`, which at the start of a word
/// also takes the one before it.
fn segment(text: &str, at: usize) -> (usize, usize) {
    let mut start = 0;
    for word in text.split_word_bounds() {
        let end = start + word.chars().count();
        if at < end {
            return (start, end);
        }
        start = end;
    }
    (start, start)
}

/// The word under a double tap; right after it, iOS still means that word.
fn word_at(text: &str, cursor: CCursor) -> CCursorRange {
    let mut at = cursor.index.0;
    if text.chars().nth(at).is_none_or(char::is_whitespace) {
        at = at.saturating_sub(1);
    }
    let (start, end) = segment(text, at);
    CCursorRange::two(CCursor::new(start), CCursor::new(end))
}

/// iOS puts a tapped cursor at the nearer edge of the word.
fn word_edge(text: &str, cursor: CCursor) -> CCursor {
    let at = cursor.index.0;
    let (start, end) = segment(text, at);
    if at <= start || at >= end || text.chars().nth(at).is_some_and(char::is_whitespace) {
        cursor
    } else if at - start < end - at {
        CCursor::new(start)
    } else {
        CCursor::new(end)
    }
}
