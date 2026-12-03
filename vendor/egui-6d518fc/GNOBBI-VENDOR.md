# Vendored egui fork

Source: https://github.com/storytold/egui rev 6d518fc799681571963842f95b55a6b68431b15a (egui 0.37.0, MIT OR Apache-2.0).
Unmodified sources. Kept: ecolor, emath, epaint, epaint_default_fonts, egui, egui-winit, egui-wgpu, egui_glow, eframe, egui_system_font_provider.
Dropped: demos, plots, web, kittest, inspection, extras, examples, tests. The root Cargo.toml is the upstream one with `members` trimmed to the kept crates (workspace inheritance).

## Local patch: explicit message image input on iOS
`IMEPurpose::Message`, accepted by `TextEdit::ime_purpose`, maps to winit's opt-in message purpose. On iOS, every `State::take_egui_input` drains the native image insertion queue into context temporary data at `Id::new("winit_image_insertions")` as `(Option<egui::Id>, Vec<Result<(Vec<u8>, Option<String>), String>>)`: the focused widget and PNG bytes with the optional adaptive glyph description, or actionable errors. The composer preserves the description as editable caption text after successful decode, removing control and bidi formatting characters. Each frame replaces the value, including empty batches, so a later focus cannot consume stale images. Only the matching message composer should consume it; the application validates and sanitizes the PNG and uses its standard attachment path. Native queue reset/focus rules and conversion limitations are documented in winit's `GNOBBI-VENDOR.md`.

## Local patch: iOS keyboard stays up on a tap and on a focus move (egui-winit)
`egui-winit/src/lib.rs`, iOS only (`cfg(target_os = "ios")`): winit's iOS `set_ime_allowed(false)` is `resignFirstResponder`, so every `set_ime_allowed(false)`+`(true)` made the keyboard slide down and up (measured in the simulator: 1 hide+show per tap in the focused field, also when switching fields, 2 per tap on the same field).
- The stock "interrupt composition" (`should_interrupt_composition`: a press in the focused field) no longer toggles `set_ime_allowed`; it calls `window.reset_ime()`, which drops the composition without committing and leaves the first responder alone.
- `ime_hold`: when egui stops asking for the IME (the old field loses focus a frame before the new one gains it), the request is held for `IOS_IME_HOLD` (150 ms, `request_repaint_after` guarantees a frame); only a request that stays off that long becomes `set_ime_allowed(false)`. Pure function with a unit test (`ios_ime_is_held_across_a_focus_move_but_released_for_real`).
- Cost: after a real focus loss the keyboard goes away 150 ms later. A purpose change between fields (Password/Terminal/Normal) still does `reloadInputViews` in winit (UIKit re-reads the traits): UIKit posts WillChangeFrame/WillShow with the same frame, no hide.
Drop it when egui-winit/winit handle this upstream.

## Local patch: IME purposes for sign-in AutoFill
- `IMEPurpose::{Username, Url, LoginPassword, Search}` (Search: winit `ImePurpose::Search`, no OS autocorrection on iOS) and `IMEPurpose::is_secret()` (Password and LoginPassword are secrets: used in `ime_context.rs`, `ime_surrounding.rs`, web `text_agent.rs`). `TextEdit::ime_purpose()` sets the purpose without changing how the text is drawn (the eye toggle of the sign-in password keeps `LoginPassword`).
- egui-winit: off iOS the new purposes map to Terminal/Password; on iOS to the winit ones. On iOS the purpose is sent BEFORE `set_ime_allowed(true)` so the traits are in place when the keyboard comes up, and `take_egui_input` moves `winit::platform::ios::take_autofill_credentials()` into egui's data store (`Id::new("winit_autofill_credentials")`, `(Option<String>, Option<String>)`).

## Local patch: iOS floating cursor (space-bar trackpad)
- `egui::Event::FloatingCursor(FloatingCursor::{Begin(Pos2), Update(Pos2), End})`, logical points. egui-winit produces it from winit's `WindowEvent::ImeFloatingCursor` (physical / `pixels_per_point`, `consumed: true`, `repaint: true`).
- `TextEdit` (focused only; others ignore it): at `Begin` it stores the anchor (its caret in the galley and the touch point) in `TextEditState::floating_cursor` (not persisted); each `Update` looks up `Galley::cursor_from_pos(caret + (point - begin))` clamped to the galley, so vertical movement changes line; at `End` the caret is set on that character. While the gesture runs the real caret is dimmed (alpha 0.3) and an accent line (`visuals.selection.stroke.color`) is drawn on the target character. The state is dropped if the field loses the IME focus. No new channel to UIKit: the usual IME cursor area is emitted by the following frame.
- `FloatingCursor::Begin` is ignored while an IME composition is live (otherwise the preedit stays as text and the next one is inserted again). Limit: in a single-line field narrower than its text the floating caret can be drawn outside the field and the field scrolls only at `End`.
- Tests: `cargo test -p matrix-desktop --test floating_cursor` (the vendored egui workspace has no tests of its own).
Drop it when egui handles the floating cursor upstream.

## Local patch: copy of the last AccessKit tree (test hook)
`Context::keep_accesskit_update()` enables AccessKit and keeps a clone of each frame's `TreeUpdate`; `Context::last_accesskit_update()` returns it. Used only by `GNOBBI_EGUI_A11Y_DUMP` (matrix-desktop `a11y_dump`): without a screen reader egui builds no tree, and the app cannot see `PlatformOutput` from `ui`. Off by default, no cost otherwise.

## Local patch: iOS on-screen Return is the Enter key (egui-winit)
`egui-winit/src/lib.rs`, `key_from_winit_key`: `Key::Character("\n")` maps to `egui::Key::Enter` (3 lines). `"\r"` is deliberately not mapped: iOS sends only `"\n"` for the on-screen Return, and a pasted CRLF text goes through winit's `handle_insert_text` as one KeyEvent per character, so mapping `"\r"` would give two Enters per line.
- Why: winit iOS delivers the on-screen Return as `Character("\n")`, not `Named(Enter)`. `Key::from_name("\n")` does not know it, and the Text branch drops control characters, so egui saw nothing and the composer never inserted a line.
- Test: `ios_virtual_return_character_newline_is_the_enter_key` (also asserts `"\r"` stays `None`); composer test in matrix-desktop `composer.rs`. `cargo test -p egui-winit` does not run from the app workspace (egui-winit is not a member: "requires dev-dependencies"). Recipe: copy `vendor/egui-6d518fc` and `vendor/winit-a517b38` to /tmp; in the copy's `Cargo.toml` remove `"crates/eframe",` from `members` and in `[patch.crates-io]` replace the existing `winit = { git = ... }` line with `winit = { path = "../winit-a517b38" }` (a second key is a duplicate-key error); then `cargo test -p egui-winit --lib ios_virtual` (whole crate: 133 tests).
Drop it when egui-winit maps the Return character to `Key::Enter` upstream (check `key_from_winit_key` on the next vendor update; keep the test until then).
