//! Bottom bar: multi-line text box. Enter sends, Shift+Enter adds a line, one draft per room.
use crate::icons::Icon;
use eframe::egui::{self, Key, Modifiers, RichText};
use matrix_desktop::i18n;
use crate::composer_state::{Handover, Slot, Tray, slot_for};
use crate::emoji_picker::{Head, SIDE_PAD};

/// Opacity of the phone bar's fill: the timeline scrolls under it.
pub const PHONE_GLASS: f32 = 0.8;

pub fn panel(frame: egui::Frame, phone: bool) -> egui::Panel {
    let margin = if phone { egui::Margin { left: 0, right: 0, top: 4, bottom: 0 } } else { egui::Margin::symmetric(0, 4) };
    egui::Panel::bottom("composer").min_size(40.).show_separator_line(false).frame(frame.inner_margin(margin))
}

/// What the user asked of the microphone this frame.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum VoiceAct {
    Start,
    Send,
    Cancel,
}

/// What the next Enter does.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Send,
    Reply,
    Edit,
}

/// Ctx key of [`Translate`]: present when the draft can be translated.
pub const TRANSLATE: &str = "composer-translate";
/// Ctx key of the [`TranslateAct`] the bar asks for.
pub const TRANSLATE_ACT: &str = "composer-translate-act";

#[derive(Clone, Default)]
pub struct Translate {
    /// The draft is a translation: the menu offers what was written.
    pub translated: bool,
    /// The language chosen last in this room, listed first.
    pub last: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TranslateAct { To(&'static str), Original }

/// Returns the text to send when Enter was pressed on a non-empty draft.
/// Suffix of the widget ids of the thread drawer's composer, so it can sit beside the main one.
pub const THREAD: &str = "-thread";
/// Scope of the composer in a secondary chat window: `WINDOW` followed by the window's room, so two windows never share a widget id
/// (the text field's undo history is kept by id); only the suffix of its widget ids and state; it is the room bar in everything else
/// (its files, voice notes, stickers and polls go to the window's room). Location is not offered: it is sent to the open room only.
pub const WINDOW: &str = "-window";

/// From the field's last control (mic or send) to the far edge of the bar: what sits above the field ends on the same line.
pub fn trailing_inset(ui: &egui::Ui) -> f32 {
    if crate::mobile::touch() { PHONE_EDGE } else { ui.spacing().item_spacing.x + 4. }
}

/// A line of activity over the field (download, waiting, recording): `add` from the reading start, an X named `label` at the far end,
/// in the column of the mic. True on the X.
pub fn activity_bar(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) -> bool {
    let inset = trailing_inset(ui);
    ui.horizontal(|ui| {
        ui.add_space(12.);
        ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
            ui.add_space(inset);
            let pressed = crate::info::close_icon(ui, label).clicked();
            ui.with_layout(crate::dir::row(egui::Align::Center), add);
            pressed
        }).inner
    }).inner
}

/// The bar over the field while replying or editing, Telegram-style: an accent edge, whose message, one line of it, an X. True on the X.
pub fn quote_bar(ui: &mut egui::Ui, title: &str, preview: &str, t: &matrix_desktop::DesignTokens) -> bool {
    let mut cancel = false;
    ui.horizontal(|ui| {
        ui.add_space(12.);
        ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
            cancel = crate::info::close_icon(ui, i18n::t("Cancel")).clicked();
            ui.with_layout(crate::dir::row(egui::Align::Center), |ui| {
                let (edge, _) = ui.allocate_exact_size(egui::vec2(3., 32.), egui::Sense::hover());
                ui.painter().rect_filled(edge, 1., crate::list::rgb(t.accent));
                ui.with_layout(crate::dir::col(), |ui| {
                    ui.spacing_mut().item_spacing.y = 0.;
                    ui.add(egui::Label::new(RichText::new(title).size(12.).strong().color(crate::list::rgb(t.accent))).truncate());
                    if !preview.is_empty() {
                        ui.add(egui::Label::new(RichText::new(crate::list::clean_single_line(preview)).size(12.).color(crate::list::rgb(t.secondary))).truncate());
                    }
                });
            });
        });
    });
    cancel
}

/// The one line of a message quoted in [`quote_bar`]: its first line of text, else what kind of attachment it is.
pub fn quote_line(row: &matrix_desktop::DemoEvent) -> String {
    let line = matrix_engine::history::quote_preview(&row.text, row.media.as_ref(), 120);
    if row.text.trim().is_empty() { i18n::t(&line).to_owned() } else { line }
}

/// Which composer (its scope) the menu asked to focus; kept until that composer is drawn, then taken: one shared place for chat and thread.
const FOCUS_ASK: &str = "composer-focus-ask";

pub fn ask_focus(ctx: &egui::Context, scope: &str) { ctx.data_mut(|d| d.insert_temp(egui::Id::new(FOCUS_ASK), scope.to_owned())); }

/// `scope` is `""` for the room composer and `THREAD` for the drawer: the same bar without the wide Emoji and Sticker buttons (their rows are in the attach menu) and without Poll and Location in the attach menu.
pub fn show(ui: &mut egui::Ui, scope: &str, draft: &mut String, mode: Mode, attachment: Option<&mut crate::attach::Pending>, attach_acts: &mut crate::attach::Acts, poll: &mut bool, picked: &mut Vec<std::path::PathBuf>, pasted: &mut Option<Pasted>, recording: Option<u64>, voice: &mut Option<VoiceAct>, members: &[matrix_engine::operations::Member], mentions: &mut Vec<matrix_engine::sending::Mention>, stickers: Option<(&mut crate::stickers::Panel, &crate::avatar::Avatars)>, t: &matrix_desktop::DesignTokens) -> Option<String> {
    crate::layout_boxes::around(ui, crate::layout_boxes::Kind::Composer, |ui| show_bar(ui, scope, draft, mode, attachment, attach_acts, poll, picked, pasted, recording, voice, members, mentions, stickers, t))
}

fn show_bar(ui: &mut egui::Ui, scope: &str, draft: &mut String, mode: Mode, mut attachment: Option<&mut crate::attach::Pending>, attach_acts: &mut crate::attach::Acts, poll: &mut bool, picked: &mut Vec<std::path::PathBuf>, pasted: &mut Option<Pasted>, recording: Option<u64>, voice: &mut Option<VoiceAct>, members: &[matrix_engine::operations::Member], mentions: &mut Vec<matrix_engine::sending::Mention>, mut stickers: Option<(&mut crate::stickers::Panel, &crate::avatar::Avatars)>, t: &matrix_desktop::DesignTokens) -> Option<String>{
    let avatars = stickers.as_ref().map(|(_, a)| *a);
    // The suggestions take Up/Down/Enter/Tab/Esc first, so Enter picks instead of sending.
    crate::mention_popup::keys(ui, egui::Id::new(format!("composer-text{scope}")), draft, members, mentions);
    // Taken before the editor sees it, so a bare Enter never inserts a newline.
    // consume_key matches Shift loosely, so Shift+Enter is checked on the event and left to the TextEdit (it inserts the newline).
    let shift_enter = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Enter, pressed: true, modifiers, .. } if modifiers.shift)));
    let nid = |base: &str| egui::Id::new(format!("{base}{scope}"));
    let thread = scope == THREAD;
    let window = scope.starts_with(WINDOW);
    // Two composers on screen: Enter belongs to the focused one; the room one also keeps it when nothing is focused.
    let focus = ui.memory(|m| m.focused());
    let mine = focus == Some(nid("composer-text")) || (scope.is_empty() && focus != Some(egui::Id::new(format!("composer-text{THREAD}"))));
    // On touch the on-screen Return stays with the TextEdit (newline) and only the Send button sends; an Enter with a physical key
    // is a hardware keyboard (the iOS view reports only those), which sends like on desktop.
    let hardware = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Enter, pressed: true, physical_key: Some(_), .. })));
    let enter = mine && !shift_enter && (!crate::mobile::touch() || hardware) && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
    // The Enter that confirms an IME / dead-key composition must not send: ignore it while composing and in the frame of the IME event.
    let ime_id = nid("composer-ime");
    let ime_event = ui.input(|i| i.events.iter().find_map(|e| match e {
        egui::Event::Ime(egui::ImeEvent::Preedit { text, .. }) => Some(!text.is_empty()),
        egui::Event::Ime(egui::ImeEvent::Commit(_)) => Some(false),
        _ => None,
    }));
    let composing = ui.data(|d| d.get_temp::<bool>(ime_id)).unwrap_or(false);
    ui.data_mut(|d| d.insert_temp(ime_id, ime_event.unwrap_or(composing)));
    let enter = enter && !composing && ime_event.is_none();
    let has_attachment = attachment.is_some();
    // The room composer only, with something written.
    let translate = ui.data(|d| d.get_temp::<Translate>(egui::Id::new(TRANSLATE))).filter(|_| scope.is_empty() && !draft.trim().is_empty());
    let error_id = nid("composer-image-error");
    feed_keyboard_content(ui, nid("composer-text"), matrix_desktop::soft_keyboard::take_content);
    if let Some(gif) = take_gif_input(ui, nid("composer-text"), mode != Mode::Edit && recording.is_none()) {
        *pasted = Some(Pasted::Gif(gif));
    }
    let image_input = take_image_input(ui, nid("composer-text"), if recording.is_some() { Mode::Edit } else { mode }, false, draft);
    let inserting_image = image_input.is_some();
    if mode != Mode::Edit && recording.is_none() && ui.memory(|m| m.has_focus(nid("composer-text"))) {
        picked.extend(take_pasted_files(ui, inserting_image));
    }
    if let Some(result) = image_input {
        match result {
            Ok(image) => {
                *pasted = Some(Pasted::Picture(image));
                ui.data_mut(|d| d.remove::<String>(error_id));
            }
            Err(error) => { ui.data_mut(|d| d.insert_temp(error_id, error)); }
        }
    }
    if let Some(error) = ui.data(|d| d.get_temp::<String>(error_id)) {
        // Icon first, right-aligned: the wrapping text takes what is left and never pushes it off the edge.
        ui.horizontal(|ui| ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if crate::info::close_icon(ui, i18n::t("Close")).clicked() {
                ui.data_mut(|d| d.remove::<String>(error_id));
            }
            ui.add(egui::Label::new(egui::RichText::new(i18n::t(&error)).color(ui.visuals().error_fg_color)).wrap());
        }));
    }
    if let Some(pending) = attachment.as_mut() {
        if pending.voice.is_some() {
            // A voice note waiting to go out: its name and a remove button.
            ui.horizontal(|ui| {
                ui.add_space(12.);
                ui.label(crate::icons::with_label(crate::icons::Icon::Paperclip, &pending.items[0].name));
                if crate::info::close_icon(ui, i18n::t("Remove attachment")).clicked() {
                    attach_acts.clear = true;
                }
            });
        } else {
            let a = crate::attach::card(ui, pending, t, stickers.is_some());
            if a.sticker && let Some((panel, _)) = stickers.as_mut() && let Some(item) = pending.items.first() {
                // A picture (pasted, picked, or a Memoji from the iOS keyboard) can become a sticker instead of a message.
                panel.add_picture(&item.data);
                attach_acts.clear = true;
            }
            attach_acts.add |= a.add;
            attach_acts.remove = attach_acts.remove.or(a.remove);
            attach_acts.clear |= a.clear;
        }
    }
    if let Some(secs) = recording {
        let cancelled = activity_bar(ui, i18n::t("Cancel"), |ui| {
            let red = ui.visuals().error_fg_color;
            ui.label(crate::icons::rich(Icon::Record, true, crate::metrics::get().icon).color(red));
            ui.colored_label(red, format!("{}:{:02}", secs / 60, secs % 60));
            ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
                if ui.button(i18n::t("Send note")).clicked() {
                    *voice = Some(VoiceAct::Send);
                }
            });
        });
        if cancelled {
            *voice = Some(VoiceAct::Cancel);
        }
        return None;
    }
    let mut send_click = false;
    let slot = crate::metrics::button(); // side of an icon button: the scale's button height, 44 on touch
    let gap = ui.spacing().item_spacing.x;
    // Wide desktop (room composer only): Emoji and Sticker buttons; Emoji hover shows a small popup, a click toggles the drawer above the bar.
    let extra = if thread { 0 } else { wide_extra_slots(crate::mobile::touch(), ui.available_width() - 12. - gap, slot, gap, stickers.is_some()) };
    let touch = crate::mobile::touch();
    let dock_id = egui::Id::new(DOCK_ID);
    // Phone room composer: one Emoji button swaps the keyboard for the panel (and back); see composer_state.
    let phone_panel = crate::mobile::phone(ui.ctx()) && !thread;
    let tray_id = egui::Id::new(TRAY_ID);
    let mut tray: Tray = ui.data(|d| d.get_temp(tray_id)).unwrap_or_default();
    let (keyboard, now, screen) = (crate::mobile::keyboard_egui(ui.ctx()), ui.input(|i| i.time), ui.ctx().content_rect().height());
    // The one Tray belongs to the room bar: when it was not drawn in the frame before (thread open, other screen) the panel closes.
    let (seen_id, frame) = (egui::Id::new("composer-tray-seen"), ui.ctx().cumulative_frame_nr());
    if phone_panel {
        if ui.data(|d| d.get_temp::<u64>(seen_id)).is_some_and(|seen| seen + 1 < frame) { tray.close(); }
        ui.data_mut(|d| d.insert_temp(seen_id, frame));
        // The picker's search field (`metrics::search` leaves the frame it had focus) owns the keyboard that follows: the panel stays; focus lost = Esc or a tap outside.
        let focus = ui.data(|d| d.get_temp::<u64>(egui::Id::new(SEARCH_FOCUS_ID))).is_some_and(|f| f + 1 >= frame);
        // A tap on the message field while searching: its keyboard is the one that stays, the panel gives way.
        if focus { tray.search_focus(); } else if tray.search() && ui.memory(|m| m.has_focus(nid("composer-text"))) { tray.close(); } else { tray.dismiss_search(); }
        let was = tray.search();
        tray.observe(keyboard, crate::mobile::keyboard_moving(), now);
        // The system closed the search keyboard without taking the focus: let go of the field too.
        if was && !tray.search() && let Some(s) = ui.data(|d| d.get_temp::<egui::Id>(egui::Id::new(SEARCH_ID))) { ui.memory_mut(|m| m.surrender_focus(s)); }
    }
    if extra > 0 && ui.data(|d| d.get_temp::<bool>(dock_id)).unwrap_or(false) {
        dock(ui, dock_id, nid("emoji-dock-grid"), nid("composer-text"), draft, &mut stickers, t);
    }
    // Not horizontal_centered: it fills the panel's height from the previous frame, so the bar never shrank after a narrow-window wrap.
    // Phone (LTR maths, mirrored by `dir::flip`). Empty: attach icon, the pill with the text and the emoji button at its end, mic icon.
    // With something to send (`grow` 0 to 1): attach and mic go, the pill spans the bar and holds emoji and the round send at its end.
    let (bar, panel_bottom) = (ui.available_rect_before_wrap(), ui.max_rect().bottom()); // before anything grows the ui
    let full = touch && slot_for(draft, has_attachment) == Slot::Send;
    let grow = if touch { ui.ctx().animate_bool_with_time(nid("composer-pill-grow"), full, 0.15) } else { 0. };
    let side = (1. - grow) * (slot + PHONE_GAP);
    let pill_x = (bar.left() + PHONE_EDGE + side)..=(bar.right() - PHONE_EDGE - side);
    let (disc, edge, on_accent) = (crate::list::rgb(t.input), crate::list::rgb(t.border), crate::list::rgb(t.on_accent));
    let row_bottom = ui.horizontal_top(|ui| {
        if crate::mobile::phone(ui.ctx()) { ui.spacing_mut().item_spacing.x = 0.; }
        if !touch { ui.add_space(12.); }
        // All on the right: text, attach (menu), then the mic/send slot.
        let slots = 2. + extra as f32 + f32::from(translate.is_some());
        let w = if touch { pill_x.end() - pill_x.start() - PHONE_TEXT_PAD - (1. + grow + f32::from(translate.is_some())) * slot - 8. } else { ui.available_width() - slots * slot - (slots + 1.) * gap - 12. }.max(80.); // Keep the right gap close to the 12 px left pad.
        let id = nid("composer-text");
        format_shortcuts(ui, id, draft);
        // Borderless like Telegram; grows with the text up to 8 rows, then scrolls. The 6 px vertical padding makes one row as tall as the icon buttons.
        let row = ui.text_style_height(&egui::TextStyle::Body);
        let pad = ((slot - row) / 2.).max(0.); // centres one text row on the icon buttons
        let max_h = if touch { 5. } else { 8. } * row + 2. * pad;
        // A child ui with its own max height: inside a horizontal row the available height is one row, which would cap the scroll area.
        // RTL: the row runs from the right, the box ends at the cursor's right edge.
        let top = ui.cursor().top();
        let pill_bg = ui.painter().add(egui::Shape::Noop); // under the text; its height is known after the text is laid out
        let corner = if touch { crate::dir::flip(bar, egui::Rect::from_min_size(egui::pos2(pill_x.start() + PHONE_TEXT_PAD, top), egui::vec2(w + 8., 0.))).min } else if crate::dir::rtl() { egui::pos2(ui.cursor().right() - (w + 8.), ui.cursor().top()) } else { ui.cursor().min };
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(corner, egui::vec2(w + 8., max_h))));
        if touch { child.spacing_mut().scroll.fade.strength = 0.; } // the fade is painted in the bar's colour, not the pill's
        let scroll = egui::ScrollArea::vertical().max_height(max_h).min_scrolled_height(0.).id_salt(nid("composer-scroll")).show(&mut child, |ui| {
            egui::Frame::NONE.inner_margin(egui::Margin::symmetric(4, pad as i8)).show(ui, |ui| {
                ui.spacing_mut().interact_size.y = row; // else the editor is 20 px tall and the text sits at its top
                egui::TextEdit::multiline(draft).id(id).ime_purpose(if mode == Mode::Edit { egui::IMEPurpose::Normal } else { egui::IMEPurpose::Message }).desired_rows(1).hint_text(crate::list::one_line(ui, if thread { i18n::t("Reply in thread") } else if touch { i18n::t("Message") } else { i18n::t("Write a message") }, egui::TextStyle::Body.resolve(ui.style()).size, crate::list::rgb(t.placeholder), w)).desired_width(w).horizontal_align(crate::dir::start()).lock_focus(true).frame(egui::Frame::NONE).margin(egui::Margin::ZERO).show(ui)
            }).inner
        });
        let text_h = scroll.content_size.y.min(max_h);
        ui.allocate_space(egui::vec2(if touch { ui.available_width() } else { w + 8. }, if crate::mobile::phone(ui.ctx()) { text_h.max(slot) } else { text_h }));
        // Phone: attach, emoji and mic/send slots on the last row of the pill. Send takes the mic's place, the pill grows around it.
        let phone = touch.then(|| [bar.left() + PHONE_EDGE, pill_x.end() - (1. + grow) * slot, bar.right() - PHONE_EDGE - slot].map(|x| crate::dir::flip(bar, egui::Rect::from_min_size(egui::pos2(x, top + text_h.max(slot) - slot), egui::Vec2::splat(slot)))));
        if touch {
            let pill = crate::dir::flip(bar, egui::Rect::from_x_y_ranges(pill_x.clone(), top..=top + text_h.max(slot)));
            ui.painter().set(pill_bg, egui::epaint::RectShape::new(pill, slot / 2., disc, egui::Stroke::new(1., edge), egui::StrokeKind::Inside));
        }
        let out = scroll.inner;
        let ask = egui::Id::new(FOCUS_ASK);
        if ui.data(|d| d.get_temp::<String>(ask)).as_deref() == Some(scope) {
            ui.data_mut(|d| d.remove::<String>(ask));
            ui.memory_mut(|m| m.request_focus(id)); // on a phone: the keyboard comes up, as with a tap
        }
        crate::mention_popup::show(ui, id, out.response.rect, draft, members, mentions, avatars, t);
        // The picker restores focus to the composer after inserting at its saved selection.
        // Icons stay at the bottom of a tall box.
        ui.with_layout(crate::dir::col(), |ui| {
        ui.spacing_mut().item_spacing.y = 0.; // else the space above adds a gap and the icons sit lower than the text
        ui.add_space((text_h - slot).max(0.));
        ui.horizontal(|ui| {
        if let Some(state) = &translate {
            // Phone: inside the pill, before the emoji.
            let rect = if touch { crate::dir::flip(bar, egui::Rect::from_min_size(egui::pos2(pill_x.end() - (2. + grow) * slot, top + text_h.max(slot) - slot), egui::Vec2::splat(slot))) } else { ui.allocate_exact_size(egui::Vec2::splat(slot), egui::Sense::hover()).0 };
            translate_button(ui, rect, &format!("composer-translate{scope}"), state);
        }
        // Wide desktop: the Emoji and Sticker buttons sit before the attach one.
        let wide: Vec<egui::Rect> = (0..extra).map(|_| ui.allocate_exact_size(egui::Vec2::splat(slot), egui::Sense::hover()).0).collect();
        let mut wide = wide.into_iter();
        let (wide_emoji, wide_sticker) = (wide.next(), wide.next());
        let rect = phone.map_or_else(|| ui.allocate_exact_size(egui::Vec2::splat(slot), egui::Sense::hover()).0, |p| p[0]);
        let attach_id = format!("composer-attach{scope}");
        let attach = icon_at(ui, rect, &attach_id, Icon::Paperclip, 1. - grow, !full, i18n::t("Attach a file"));
        // Invisible twin of the button: the emoji popup hangs from it, opened by the menu entry.
        let emoji = ui.interact(wide_emoji.or(phone.map(|p| p[1])).unwrap_or(rect), egui::Id::new(format!("composer-emoji{scope}")), egui::Sense::hover());
        if let Some(p) = phone {
            // One emoji button, always inside the pill. Room bar: it swaps the keyboard for the panel (keyboard icon while open); the thread bar has no panel and opens the popup.
            let open = phone_panel && tray.keyboard_icon();
            if round_at(ui, p[1], &format!("composer-emoji-button{scope}"), if open { Icon::Keyboard } else { Icon::Smiley }, None, 1., true, if open { i18n::t("Keyboard") } else { i18n::t("Emoji") }).clicked() {
                if phone_panel {
                    match tray.toggle(keyboard, now) {
                        Handover::ToPanel => ui.memory_mut(|m| m.surrender_focus(id)),
                        Handover::ToKeyboard => ui.memory_mut(|m| m.request_focus(id)),
                    }
                } else if !egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&emoji)) {
                    open_popup(ui.ctx(), Popup::Emoji);
                    egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&emoji));
                }
            }
        }
        // The picker answers by its title, the same for both bars: remember which one asked.
        let asker = egui::Id::new("composer-attach-asker");
        // The picker answers once for the whole app: the composer (bar and window) that asked takes the files.
        let who = (scope.to_owned(), ui.ctx().viewport_id());
        let tab_id = egui::Id::new(crate::stickers::TAB_ID);
        let mut emoji_hover = None;
        if let Some(r) = wide_emoji {
            let button = icon_at(ui, r, &format!("composer-emoji-button{scope}"), Icon::Smiley, 1., true, i18n::t("Emoji"));
            // Emoji and Sticker open the same drawer on their own tab: a click on the tab already shown closes it.
            let toggle = |ui: &mut egui::Ui, sticker: bool| {
                let open = ui.data(|d| d.get_temp::<bool>(dock_id)).unwrap_or(false);
                let shown = ui.data(|d| d.get_temp::<bool>(tab_id)).unwrap_or(false);
                let open = !(open && shown == sticker);
                ui.data_mut(|d| { d.insert_temp(dock_id, open); d.insert_temp(tab_id, sticker); d.insert_temp(egui::Id::new(crate::stickers::GIF_ID), false); });
                if open { open_popup(ui.ctx(), Popup::Drawer); }
            };
            if button.clicked() { toggle(ui, false); }
            emoji_hover = Some(button);
            if let Some(r) = wide_sticker && icon_at(ui, r, &format!("composer-sticker-button{scope}"), Icon::Sticker, 1., true, i18n::t("Sticker")).clicked() { toggle(ui, true); }
        }
        // The paperclip always opens the same popup, anchored to it, on every screen.
        let rows = attach_rows(extra, thread, window, stickers.is_some());
        let mut row = None;
        let mut gallery = None;
        if attach.clicked() {
            open_popup(ui.ctx(), Popup::Attach);
            if crate::mobile::touch() { crate::gallery::open(ui.ctx()); }
        }
        // Stays open on taps in the grid; the rows and «Send» close it themselves.
        egui::Popup::menu(&attach).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            if crate::mobile::touch() && let Some(ids) = crate::gallery::show(ui, t, rows.len()) {
                gallery = Some(ids);
                ui.close();
            }
            crate::list::menu_style(ui);
            for r in &rows {
                if ui.add(r.button()).clicked() {
                    row = Some(*r);
                    ui.close();
                }
            }
        });
        if let Some(r) = row {
            match r {
                crate::attach::SheetRow::Media | crate::attach::SheetRow::File => {
                    ui.data_mut(|d| d.insert_temp(asker, who.clone()));
                    let media = r == crate::attach::SheetRow::Media;
                    ui.data_mut(|d| d.insert_temp(egui::Id::new("composer-attach-media"), media));
                    crate::pick::start_many(ui.ctx(), i18n::t(if media { "Photo or video" } else { "Attach a file" }), media);
                }
                crate::attach::SheetRow::Poll => *poll = true,
                crate::attach::SheetRow::Location => crate::location::start(ui.ctx()),
                crate::attach::SheetRow::Emoji | crate::attach::SheetRow::Sticker => {
                    // The same popup, on the tab the row names.
                    ui.data_mut(|d| { d.insert_temp(tab_id, r == crate::attach::SheetRow::Sticker); d.insert_temp(egui::Id::new(crate::stickers::GIF_ID), false); });
                    open_popup(ui.ctx(), Popup::Emoji);
                    egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&emoji));
                }
            }
        }
        if let Some(ids) = gallery {
            ui.data_mut(|d| { d.insert_temp(asker, who.clone()); d.insert_temp(egui::Id::new("composer-attach-media"), true); });
            crate::pick::start_assets(ui.ctx(), i18n::t("Photo or video"), ids);
        }
        // The preview's «Add» opens the same file dialog.
        if attach_acts.add {
            attach_acts.add = false;
            ui.data_mut(|d| d.insert_temp(asker, who.clone()));
            // The picker that began the series, so a phone adds the next photo from the library and not from Files.
            let media = ui.data(|d| d.get_temp::<bool>(egui::Id::new("composer-attach-media"))).unwrap_or(false);
            crate::pick::start_many(ui.ctx(), i18n::t(if media { "Photo or video" } else { "Attach a file" }), media);
        }
        // Stays open on clicks inside (tabs, search, pack bar); a picked emoji or sticker closes it itself.
        let mut popup = egui::Popup::menu(&emoji).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        // One box for both tabs, so switching tabs moves and resizes nothing.
        let safe = ui.ctx().content_rect();
        let width = crate::stickers::width(safe.width());
        let x = (emoji.rect.center().x - width / 2.).clamp(safe.left() + 4., (safe.right() - width - 16.).max(safe.left() + 4.));
        popup = popup.anchor(egui::Rect::from_min_max(egui::pos2(x, emoji.rect.top()), egui::pos2(x, emoji.rect.bottom())));
        popup.show(|ui| crate::dir::popup(ui, |ui| {
            let tab = egui::Id::new(crate::stickers::TAB_ID);
            let head = Head { tabs: stickers.is_some(), ..Default::default() };
            let sticker_tab = head.tabs && ui.data(|d| d.get_temp::<bool>(tab)).unwrap_or(false);
            let width = crate::stickers::width(ui.ctx().content_rect().width());
            if let (true, Some((panel, textures))) = (sticker_tab, stickers.as_mut()) {
                sticker_tab_view(ui, panel, textures, t, width, crate::stickers::ROWS, head);
                return;
            }
            if emoji_picker(ui, nid("emoji-grid"), id, draft, t, egui::vec2(width, crate::stickers::body_height(width - 2. * SIDE_PAD, crate::stickers::ROWS, ui.spacing().item_spacing.y)), head) {
                ui.close();
            }
        }));
        // Wide desktop only (the button does not exist on touch): hovering the Emoji button shows the grid alone; clicking it toggles the drawer.
        if let Some(button) = emoji_hover {
            let hid = nid("emoji-hover");
            let now = ui.input(|i| i.time);
            let drawer = ui.data(|d| d.get_temp::<bool>(dock_id)).unwrap_or(false);
            let (open, last) = ui.data(|d| d.get_temp::<(bool, f64)>(hid)).unwrap_or((false, 0.));
            let (mut open, last) = hover_step((open, last), button.hovered(), drawer, now);
            if open {
                open_popup(ui.ctx(), Popup::EmojiHover);
                let safe = ui.ctx().content_rect();
                // Same frame as the context menus; its 8 px margin is the same on all four sides.
                let frame = egui::Frame::popup(ui.style()).inner_margin(8).corner_radius(10).stroke(egui::Stroke::NONE).fill(crate::list::rgb(t.surface));
                let area = egui::Area::new(hid).order(egui::Order::Foreground).pivot(egui::Align2::RIGHT_BOTTOM).fixed_pos(egui::pos2(button.rect.right().min(safe.right() - 4.), button.rect.top() - 2.)).show(ui.ctx(), |ui| {
                    frame.show(ui, |ui| crate::dir::popup(ui, |ui| {
                        ui.spacing_mut().scroll.floating = true;
                        emoji_picker(ui, nid("emoji-hover-grid"), id, draft, t, egui::vec2(HOVER_SIZE.0, HOVER_SIZE.1), Head::default())
                    })).inner
                });
                let on_popup = ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| area.response.rect.union(button.rect).contains(p));
                let (still, last) = hover_step((true, last), on_popup, false, now);
                open = still && !area.inner;
                ui.data_mut(|d| d.insert_temp(hid, (open, last)));
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            } else {
                ui.data_mut(|d| d.insert_temp(hid, (false, last)));
            }
        }
        if ui.data(|d| d.get_temp::<(String, egui::ViewportId)>(asker)).as_ref() == Some(&who) {
            for title in ["Photo or video", "Attach a file"] {
                picked.extend(crate::pick::done_many(i18n::t(title)));
            }
        }
        // Voice and Send share one slot and cross-fade; the one fading out is inert.
        let has_text = slot_for(draft, has_attachment) == Slot::Send;
        let t = ui.ctx().animate_bool_with_time(nid("composer-send-fade"), has_text, 0.15);
        let rect = phone.map_or_else(|| ui.allocate_exact_size(egui::Vec2::splat(slot), egui::Sense::hover()).0, |p| p[2]);
        let accent = ui.visuals().hyperlink_color;
        // Phone: the send button is the one round, filled button of the bar; the rest are plain icons.
        let button = |ui: &mut egui::Ui, id: &str, icon, alpha, active, label| if touch && icon == Icon::PaperPlaneRight { round_at(ui, rect, &format!("{id}{scope}"), icon, Some((accent, on_accent)), alpha, active, label) } else { icon_at(ui, rect, &format!("{id}{scope}"), icon, alpha, active, label) };
        if t < 1. && button(ui, "composer-voice", Icon::Microphone, 1. - t, !has_text, i18n::t("Voice message")).clicked() {
            *voice = Some(VoiceAct::Start);
        }
        if t > 0. && button(ui, "composer-send", Icon::PaperPlaneRight, t, has_text, i18n::t("Send")).clicked() {
            send_click = true;
        }
        });
        });
    }).response.rect.bottom();
    if phone_panel {
        ui.data_mut(|d| d.insert_temp(tray_id, tray));
        let height = tray.height(screen);
        let reserved = ui.ctx().viewport_rect().bottom() - ui.ctx().content_rect().bottom();
        // Keyboard heights include the home indicator; the fallback is measured inside the safe area.
        // Search: the keyboard is up and already out of the layout, so the panel shrinks to the search field and a row or two above it.
        let strip = if tray.compact() { crate::emoji_picker::compact_height() } else if tray.has_keyboard_height() { (height - reserved).max(0.) } else { height };
        // With the keyboard's inset in the layout the strip is nothing, but while the panel is held (the keyboard still rising) it is drawn
        // over the keyboard's place, outside the layout: the bar stays where it is and nothing flashes.
        let draw = if keyboard > 0. && !tray.compact() && tray.over_keyboard() { height } else { strip };
        if height > 0. {
            if !tray.open() { ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(crate::composer_state::OPENING_MAX)); }
            phone_panel_view(ui, row_bottom, strip, draw, tray.shown().then(|| nid("composer-text")), tray.compact(), draft, &mut stickers, t);
        }
        // The bottom panel is as tall as it was last frame: when the strip appears or goes, draw again at once so the bar does not jump for a frame.
        let strip_id = egui::Id::new("composer-tray-strip");
        let before = ui.data(|d| d.get_temp::<f32>(strip_id)).unwrap_or(0.);
        ui.data_mut(|d| d.insert_temp(strip_id, strip));
        if (strip > 0. || before > 0.) && (panel_bottom - row_bottom - strip).abs() > 0.5 { ui.ctx().request_discard("phone panel size"); }
    }
    // A native insertion is first validated and attached by the session after this call.
    // Never send a caption before that validation succeeds in the same frame.
    if !inserting_image && (enter || send_click) && (has_attachment || !draft.trim().is_empty()) {
        let mut body = std::mem::take(draft);
        body.truncate(body.trim_end().len());
        return Some(body);
    }
    None
}

/// Ctx key of the phone's `Tray` (keyboard/panel hand-over).
pub const TRAY_ID: &str = "composer-tray";

/// Ctx key (u64 frame) of the last frame a picker search field had the focus.
pub const SEARCH_FOCUS_ID: &str = "picker-search-focus";
/// Ctx key: the picker search field's id.
pub const SEARCH_ID: &str = "picker-search-id";

/// A picker's search field (emoji, sticker): tells the room bar it has the focus.
pub fn note_search_focus(ui: &egui::Ui, r: &egui::Response) {
    if r.has_focus() { let frame = ui.ctx().cumulative_frame_nr(); ui.data_mut(|d| { d.insert_temp(egui::Id::new(SEARCH_FOCUS_ID), frame); d.insert_temp(egui::Id::new(SEARCH_ID), r.id); }); }
}

/// Close the room panel without asking for the keyboard; also cancel an in-flight handover.
pub fn dismiss_phone_panel(ctx: &egui::Context) -> bool { phone_panel_step(ctx, |t| { let was = t.open(); t.close(); was }) }

/// Android Back on the room panel: the search and its keyboard first (the full panel stays), then the panel. False when there was nothing to close.
pub fn back_phone_panel(ctx: &egui::Context) -> bool { phone_panel_step(ctx, Tray::back) }

fn phone_panel_step(ctx: &egui::Context, step: impl FnOnce(&mut Tray) -> bool) -> bool {
    let (id, frame) = (egui::Id::new(TRAY_ID), ctx.cumulative_frame_nr());
    let done = ctx.data_mut(|d| {
        let mut tray: Tray = d.get_temp(id).unwrap_or_default();
        // A panel whose bar was not drawn lately (a side panel covers it) is not on screen: Back has nothing to close there.
        let seen = tray.open() && d.get_temp::<u64>(egui::Id::new("composer-tray-seen")).is_some_and(|seen| seen + 1 >= frame);
        let done = step(&mut tray) && seen;
        d.insert_temp(id, tray);
        done
    });
    if done { ctx.memory_mut(|m| if let Some(f) = m.focused() { m.surrender_focus(f) }); } // the search field lets go of its keyboard
    done
}

/// A downward drag starting on the timeline dismisses the composer input without claiming the scroll.
pub fn timeline_pull(ui: &egui::Ui, timeline: egui::Rect) {
    if !crate::mobile::phone(ui.ctx()) { return; }
    let (origin, pos) = ui.input(|i| (i.pointer.press_origin().filter(|_| i.pointer.primary_down()), i.pointer.latest_pos()));
    if let (Some(o), Some(p)) = (origin, pos) {
        let delta = p - o;
        if timeline.contains(o) && !crate::mobile::in_back_edge(ui.ctx(), o) && delta.y > 24. && delta.y > 2. * delta.x.abs() {
            if dismiss_phone_panel(ui.ctx()) { ui.ctx().request_repaint(); }
            ui.memory_mut(|m| m.surrender_focus(egui::Id::new("composer-text")));
        }
    }
}

/// The phone panel under the bar: Emoji | Sticker tabs (`id` = the text field; None = blank while the keyboard is on its way).
fn phone_panel_view(ui: &mut egui::Ui, row_bottom: f32, h: f32, draw: f32, id: Option<egui::Id>, compact: bool, draft: &mut String, stickers: &mut Option<(&mut crate::stickers::Panel, &crate::avatar::Avatars)>, t: &matrix_desktop::DesignTokens) {
    // The bar's row may have grown the ui past the screen: the panel is never wider than the screen. Its width must not depend on
    // where the page is: sliding out on «Back» it would shrink under zero.
    let w = ui.available_width().min(ui.ctx().content_rect().width());
    let left = ui.max_rect().left();
    ui.allocate_rect(egui::Rect::from_min_size(egui::pos2(left, row_bottom), egui::vec2(w, h)), egui::Sense::hover());
    // The phone bar is see-through over the timeline; under the panel the messages would show behind the emoji.
    // The colour is the bar's over the chat background, so there is no step where the bar ends.
    let fill = crate::chat_background(t).blend(crate::list_fill(t).linear_multiply(PHONE_GLASS));
    let under = egui::Rect::from_min_size(egui::pos2(left, row_bottom), egui::vec2(w, h.max(draw)));
    egui::Painter::new(ui.ctx().clone(), ui.layer_id(), ui.ctx().viewport_rect()).rect_filled(under, 0., fill);
    let Some(id) = id.filter(|_| draw > 0.) else { return };
    // The tab row starts 6 pt under the bar's pill (the strip keeps its bottom edge, so it only loses 6 pt of body).
    // Only the height is cut to the screen: a page sliding out keeps its layout, the clip hides what is off the screen.
    let screen = ui.ctx().viewport_rect();
    let mut rect = egui::Rect::from_min_size(egui::pos2(left, row_bottom + 6.), egui::vec2(w, (draw - 6.).max(0.)));
    rect.max.y = rect.max.y.min(screen.bottom());
    let tab = egui::Id::new(crate::stickers::TAB_ID);
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    ui.set_clip_rect(rect.intersect(screen));
    let ui = &mut ui;
    let head = Head { tabs: stickers.is_some(), ..Default::default() };
    let sticker_tab = head.tabs && ui.data(|d| d.get_temp::<bool>(tab)).unwrap_or(false);
    let (w, spacing, body) = (ui.available_width(), ui.spacing().item_spacing.y, ui.available_height());
    if let (true, Some((panel, textures))) = (sticker_tab, stickers.as_mut()) {
        let inner = w - 2. * SIDE_PAD;
        let rows = ((body - crate::stickers::body_height(inner, 0., spacing)) / crate::stickers::grid(inner).1).max(1.);
        sticker_tab_view(ui, panel, textures, t, w, rows, head);
    } else {
        emoji_picker(ui, egui::Id::new("composer-phone-emoji-grid"), id, draft, t, egui::vec2(w, body), head);
    }
    // A touch on the compact panel (an emoji, a tab) must not take the focus from the search field: its keyboard stays and the results go on.
    // Done after the widgets, which let go of the focus when pressed or released.
    if compact && ui.input(|i| (i.pointer.any_pressed() || i.pointer.any_released()) && i.pointer.interact_pos().is_some_and(|p| rect.contains(p))) {
        if let Some(search) = ui.data(|d| d.get_temp::<egui::Id>(egui::Id::new(SEARCH_ID))) {
            let frame = ui.ctx().cumulative_frame_nr();
            ui.memory_mut(|m| m.request_focus(search));
            ui.data_mut(|d| d.insert_temp(egui::Id::new(SEARCH_FOCUS_ID), frame));
        }
    }
}

/// Debug builds, GNOBBI_EGUI_VIEW=bar | bar-text | bar-lines | bar-long | bar-panel | bar-panel-sticker | bar-panel-gif | bar-activity | bar-recording: the composer alone over the sign-in screen
/// (empty, one row, three rows, more rows than it shows, panel open on Emoji or on Sticker with GNOBBI_DEBUG_STICKER_FIXTURE); for screenshots without an account.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, back: egui::Color32, bar: egui::Frame, t: &matrix_desktop::DesignTokens) {
    thread_local!(static DEMO: std::cell::RefCell<Option<(String, crate::stickers::Panel, crate::avatar::Avatars)>> = const { std::cell::RefCell::new(None) });
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(state) = view.strip_prefix("bar") else { return };
    // GNOBBI_EGUI_KEYBOARD_SEARCH=<points>: the keyboard of a phone, up while the picker's search field has the focus.
    if let Some(k) = matrix_desktop::hooks::var("GNOBBI_EGUI_KEYBOARD_SEARCH").ok().and_then(|v| v.parse::<f32>().ok()) {
        let frame = ctx.cumulative_frame_nr();
        let focus = ctx.data(|d| d.get_temp::<u64>(egui::Id::new(SEARCH_FOCUS_ID))).is_some_and(|f| f + 2 >= frame);
        let want = if focus { k } else { 0. };
        if crate::mobile::keyboard() != want { crate::mobile::set_keyboard(want); ctx.request_repaint(); }
        ctx.request_repaint_after(std::time::Duration::from_millis(100)); // the real keyboard wakes the app by itself
    }
    DEMO.with_borrow_mut(|d| {
        let (draft, stickers, avatars) = d.get_or_insert_with(|| {
            ctx.data_mut(|d| { d.insert_temp(egui::Id::new(DOCK_ID), state.starts_with("-panel")); d.insert_temp(egui::Id::new(crate::stickers::TAB_ID), state.starts_with("-panel-sticker") || state == "-panel-gif"); d.insert_temp(egui::Id::new(crate::stickers::GIF_ID), state == "-panel-gif"); });
            if state.starts_with("-panel") { let mut tray = Tray::default(); tray.toggle(0., 0.); ctx.data_mut(|d| d.insert_temp(egui::Id::new(TRAY_ID), tray)); } // the phone panel
            let text = match state {
                "-text" => "Ci vediamo alle otto?".to_owned(),
                "-lines" => "Ciao Anna,\nci vediamo alle otto\ndavanti al cinema?".to_owned(),
                "-long" => (1..=9).map(|i| format!("Riga {i}")).collect::<Vec<_>>().join("\n"),
                _ => String::new(),
            };
            (text, Default::default(), crate::avatar::Avatars::new())
        });
        crate::stickers::fixture(ctx, stickers, avatars);
        egui::Area::new(egui::Id::new("composer-demo")).order(egui::Order::Foreground).fixed_pos(egui::Pos2::ZERO).show(ctx, |ui| {
            let paint = egui::Painter::new(ctx.clone(), ui.layer_id(), ctx.viewport_rect());
            paint.rect_filled(ctx.viewport_rect(), 0., bar.fill);
            paint.rect_filled(ctx.content_rect(), 0., back);
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(ctx.content_rect()));
            // A phone's bar is see-through, as in the room: lines of a stand-in timeline behind it show where it is and where it must not be.
            let phone = crate::mobile::phone(ui.ctx());
            if phone { let paint = paint.with_clip_rect(ctx.content_rect()); for i in 0..60 { paint.text(ctx.content_rect().left_top() + egui::vec2(16., 8. + 28. * i as f32), egui::Align2::LEFT_TOP, format!("Riga di prova {i}"), egui::FontId::proportional(16.), crate::rgb(t.text)); } }
            let bar = if phone { bar.fill(bar.fill.linear_multiply(PHONE_GLASS)) } else { bar };
            panel(bar, phone).show(&mut ui, |ui| crate::dir::scope(ui, |ui| {
                let (mut acts, mut poll, mut picked, mut pasted, mut voice) = (crate::attach::Acts::default(), false, Vec::new(), None, None);
                // bar-activity: what can sit over the field while something runs.
                if state == "-activity" {
                    #[cfg(feature = "mt-local")]
                    { let _ = crate::msg_translate::show_bar(ui, &crate::msg_translate::Bar::Download(72), t); }
                    ui.push_id("upload", |ui| crate::media_cards::upload_card(ui, "Relazione trimestrale.pdf", 12 << 20, 30 << 20, t));
                    #[cfg(feature = "stt-whisper")]
                    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(12, 4)).show(ui, |ui| ui.allocate_ui_with_layout(egui::vec2(260., 0.), crate::dir::col(), |ui| {
                        ui.set_width(260.);
                        crate::transcription::bubble(ui, &crate::transcription::Row::Running(Some(40)), t);
                    }));
                }
                let recording = (state == "-recording").then_some(65);
                show(ui, "", draft, Mode::Send, None, &mut acts, &mut poll, &mut picked, &mut pasted, recording, &mut voice, &[], &mut Vec::new(), Some((stickers, avatars)), t);
            }));
        });
    });
}

/// Phone bar: space at the screen edges, between an icon and the pill, before the text inside the pill, and the send disc's diameter.
const PHONE_EDGE: f32 = 8.;
const PHONE_GAP: f32 = 6.;
const PHONE_TEXT_PAD: f32 = 12.;
const PHONE_SEND: f32 = 36.;

/// Ctx flag: the Emoji | Sticker drawer above the bar is open (mirrored to the preferences by the caller).
pub const DOCK_ID: &str = "emoji-dock-open";
/// Width and height of the hover popup.
const HOVER_SIZE: (f32, f32) = (360., 320.);
/// Sticker rows the docked drawer shows (half a row hints at the scroll); the popup shows `stickers::ROWS`.
const DOCK_ROWS: f32 = 2.5;

/// Emoji (and Sticker, when there are stickers) buttons shown beside the attach one: 0 on touch or when the field would fall under `MIN_WIDE_FIELD` with them.
fn wide_extra_slots(touch: bool, available: f32, slot: f32, gap: f32, stickers: bool) -> usize {
    const MIN_WIDE_FIELD: f32 = 240.;
    let extra = 1 + usize::from(stickers);
    let slots = (extra + 2) as f32; // plus attach and mic/send
    let field = available - slots * slot - (slots + 1.) * gap - 12.;
    if touch || field < MIN_WIDE_FIELD { 0 } else { extra }
}

/// The rows of the attach menu, in order. Emoji only when the bar has no Emoji button; Sticker only when the bar has no Sticker button; a thread has no Poll and no Location.
fn attach_rows(extra: usize, thread: bool, window: bool, stickers: bool) -> Vec<crate::attach::SheetRow> {
    use crate::attach::SheetRow::*;
    let mut rows = vec![];
    if extra == 0 && !crate::mobile::touch() { rows.push(Emoji); } // the phone has the button in the bar
    if extra == 0 && !crate::mobile::touch() && stickers { rows.push(Sticker); }
    rows.extend([Media, File]);
    if crate::location::ENABLED && !thread && !window { rows.push(Location); }
    if !thread { rows.push(Poll); }
    rows
}

/// The full picker in a `size` box; true when an emoji was inserted.
fn emoji_picker(ui: &mut egui::Ui, picker_id: egui::Id, id: egui::Id, draft: &mut String, t: &matrix_desktop::DesignTokens, size: egui::Vec2, head: Head) -> bool {
    let Some(emoji) = crate::emoji_picker::picker(ui, picker_id, size, head, &|_| false, t) else { return false };
    insert_emoji(ui.ctx(), id, draft, emoji);
    true
}

/// The sticker tab in a `w` box, inset like the emoji one so the tab row stays put between the two.
fn sticker_tab_view(ui: &mut egui::Ui, panel: &mut crate::stickers::Panel, textures: &crate::avatar::Avatars, t: &matrix_desktop::DesignTokens, w: f32, rows: f32, head: Head) {
    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(SIDE_PAD as i8, 0)).show(ui, |ui| crate::stickers::show(ui, panel, textures, t, w - 2. * SIDE_PAD, rows, head));
}

/// The drawer docked above the bar: as wide as the bar, Emoji | Sticker tabs, one fixed height for both; X or Esc closes it.
#[allow(clippy::too_many_arguments)]
fn dock(ui: &mut egui::Ui, dock_id: egui::Id, grid_id: egui::Id, id: egui::Id, draft: &mut String, stickers: &mut Option<(&mut crate::stickers::Panel, &crate::avatar::Avatars)>, t: &matrix_desktop::DesignTokens) {
    let tab = egui::Id::new(crate::stickers::TAB_ID);
    let mut close = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    ui.separator();
    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(12, 4)).show(ui, |ui| {
        let w = ui.available_width();
        let slot = crate::metrics::button();
        // Close shares the row of the tabs and the search: both tabs leave it the last slot.
        let head = Head { tabs: stickers.is_some(), end: slot + ui.spacing().item_spacing.x, actions: 0. };
        let sticker_tab = head.tabs && ui.data(|d| d.get_temp::<bool>(tab)).unwrap_or(false);
        let row = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(w, slot)).shrink2(egui::vec2(SIDE_PAD, 0.));
        if let (true, Some((panel, textures))) = (sticker_tab, stickers.as_mut()) {
            sticker_tab_view(ui, panel, textures, t, w, DOCK_ROWS, head);
        } else {
            emoji_picker(ui, grid_id, id, draft, t, egui::vec2(w, crate::stickers::body_height(w - 2. * SIDE_PAD, DOCK_ROWS, ui.spacing().item_spacing.y)), head);
        }
        let x = crate::dir::flip(row, egui::Rect::from_min_size(egui::pos2(row.right() - slot, row.top()), egui::Vec2::splat(slot)));
        close |= crate::icons::button_at(ui, x, dock_id.with("close"), Icon::X, false, crate::metrics::get().icon, i18n::t("Close"), None, true, 1.).clicked();
    });
    if close {
        ui.data_mut(|d| d.insert_temp(dock_id, false));
    }
}

/// The composer popup that is open. Every opening goes through `open_popup`, the one place that closes the others.
/// The docked drawer is a bar above the composer, not a popup: opening the attach menu leaves it, opening it closes the menu.
#[derive(Clone, Copy, PartialEq)]
pub enum Popup { Attach, Emoji, EmojiHover, Drawer, Mention }

/// Id of the flag set when another popup took over from the mention list: it stays shut until the `@` is gone.
pub const MENTION_HIDDEN: &str = "composer-mention-hidden";

pub fn open_popup(ctx: &egui::Context, which: Popup) {
    let current = egui::Id::new("composer-popup");
    if ctx.data(|d| d.get_temp::<Popup>(current)) == Some(which) { return; }
    ctx.data_mut(|d| {
        d.insert_temp(current, which);
        if which != Popup::EmojiHover { d.insert_temp(egui::Id::new("emoji-hover"), (false, 0.)); }
        if which != Popup::Mention { d.insert_temp(egui::Id::new(MENTION_HIDDEN), true); }
    });
    // egui keeps a single menu open (attach or emoji) by itself; the other three are not egui menus.
    if !matches!(which, Popup::Attach | Popup::Emoji) { egui::Popup::close_all(ctx); }
}

/// Hover state of the small emoji popup: (open, last time the pointer was on the button or the popup).
const HOVER_CLOSE_DELAY: f64 = 0.3;
fn hover_step((open, last): (bool, f64), over: bool, drawer_open: bool, now: f64) -> (bool, f64) {
    if drawer_open { return (false, last); }
    if over { return (true, now); }
    (open && now - last <= HOVER_CLOSE_DELAY, last)
}

/// `name` cut with «…» until `fits` accepts it, keeping a short extension: `documento_molto_lu….pdf`.
pub(crate) fn fit_name(name: &str, fits: impl Fn(&str) -> bool) -> String {
    if fits(name) { return name.to_owned(); }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 && name.len() - i <= 6 => name.split_at(i),
        _ => (name, ""),
    };
    let chars: Vec<char> = stem.chars().collect();
    let cut = |n: usize| format!("{}…{ext}", chars[..n].iter().collect::<String>());
    // Longest prefix that fits (widths only grow with n); at least one character stays.
    let (mut lo, mut hi) = (1, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if fits(&cut(mid)) { lo = mid } else { hi = mid - 1 }
    }
    cut(lo)
}

fn insert_emoji(ctx: &egui::Context, id: egui::Id, draft: &mut String, emoji: &str) {
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let len = draft.chars().count();
    let (a, b) = state.cursor.char_range().map_or((len, len), |r| {
        let (p, q): (usize, usize) = (r.primary.index.into(), r.secondary.index.into());
        (p.min(q).min(len), p.max(q).min(len))
    });
    let byte = |n| draft.char_indices().nth(n).map_or(draft.len(), |(i, _)| i);
    draft.replace_range(byte(a)..byte(b), emoji);
    let end = a + emoji.chars().count();
    state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(end))));
    state.store(ctx, id);
    // On the phone the open panel is where the keyboard was: focusing the room field would bring the keyboard back over it (the thread's has no panel).
    if id != egui::Id::new("composer-text") || !ctx.data(|d| d.get_temp::<Tray>(egui::Id::new(TRAY_ID))).is_some_and(|t| t.open()) {
        ctx.memory_mut(|m| m.request_focus(id));
    }
}

/// What a paste or a keyboard insertion hands over: a picture (sent as PNG) or the bytes of a GIF (sent as they are, still animated).
pub enum Pasted {
    Picture(egui::ColorImage),
    Gif(Vec<u8>),
}

/// An image the Android keyboard committed goes in as an iOS keyboard insertion would: `take_gif_input` keeps a GIF's bytes,
/// `take_image_input` decodes the rest. Only the focused composer takes it; otherwise it waits in the queue.
/// `take` is only called with the focus, so unfocused content stays where it is.
fn feed_keyboard_content(ui: &egui::Ui, id: egui::Id, take: impl FnOnce() -> Option<Vec<u8>>) {
    type Batch = (Option<egui::Id>, Vec<Result<(Vec<u8>, Option<String>), String>>);
    if !ui.memory(|m| m.has_focus(id)) { return; }
    if let Some(bytes) = take() {
        ui.data_mut(|d| d.insert_temp::<Batch>(egui::Id::new("winit_image_insertions"), (Some(id), vec![Ok((bytes, None))])));
    }
}

/// A GIF pasted into the focused composer: iOS hands over the pasteboard's own bytes; elsewhere a copied `.gif` file
/// is read from the clipboard's file list (arboard has no raw GIF data, and a decoded paste would lose the animation).
/// `free`: nothing else is attached and the composer is not in edit mode; otherwise the usual error is left to `take_image_input`.
fn take_gif_input(ui: &egui::Ui, id: egui::Id, free: bool) -> Option<Vec<u8>> {
    type Batch = (Option<egui::Id>, Vec<Result<(Vec<u8>, Option<String>), String>>);
    if !free || !ui.memory(|m| m.has_focus(id)) { return None; }
    let key = egui::Id::new("winit_image_insertions");
    if let Some((Some(owner), items)) = ui.data(|d| d.get_temp::<Batch>(key))
        && owner == id
        && let [Ok((bytes, _))] = items.as_slice()
        && bytes.starts_with(b"GIF8")
    {
        ui.data_mut(|d| d.remove::<Batch>(key));
        return Some(bytes.clone());
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        let asked = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_) | egui::Event::PasteImage(_))
            || matches!(e, egui::Event::Key { key: Key::V, pressed: true, modifiers, .. } if modifiers.command)));
        if asked && let Some(bytes) = clipboard_gif() {
            ui.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Paste(_) | egui::Event::PasteImage(_))));
            return Some(bytes);
        }
    }
    None
}

/// The one `.gif` file on the clipboard (copied in a file manager), if it is one.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn clipboard_gif() -> Option<Vec<u8>> {
    use std::io::Read as _;
    let files = arboard::Clipboard::new().ok()?.get().file_list().ok()?;
    let [path] = files.as_slice() else { return None };
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("gif")) { return None; }
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(matrix_desktop::composer_image::MAX_IMAGE_BYTES as u64 + 1).read_to_end(&mut bytes).ok()?;
    (bytes.starts_with(b"GIF8") && bytes.len() <= matrix_desktop::composer_image::MAX_IMAGE_BYTES).then_some(bytes)
}

/// A pasted text that names existing files (a screenshot tool puts only a path or `file://` URI on the clipboard) is consumed
/// and returned instead of being typed. `image_won`: a picture came with it, so its path text is dropped and not attached.
pub fn take_pasted_files(ui: &egui::Ui, image_won: bool) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    ui.input_mut(|i| i.events.retain(|e| {
        let egui::Event::Paste(text) = e else { return true };
        match matrix_desktop::paste_files::classify_fs(text) {
            matrix_desktop::paste_files::Pasted::Files(f) => { if !image_won { files.extend(f); } false }
            matrix_desktop::paste_files::Pasted::Text => true,
        }
    }));
    files
}

/// Image events belong only to the focused composer. Text paste remains in egui's event stream.
fn take_image_input(ui: &egui::Ui, id: egui::Id, mode: Mode, occupied: bool, draft: &mut String) -> Option<Result<egui::ColorImage, String>> {
    if !ui.memory(|m| m.has_focus(id)) { return None; }
    let mut images = Vec::new();
    ui.input_mut(|i| i.events.retain(|event| {
        if let egui::Event::PasteImage(image) = event {
            images.push(image.clone());
            false
        } else { true }
    }));
    let native = ui.data_mut(|d| d.remove_temp::<(Option<egui::Id>, Vec<Result<(Vec<u8>, Option<String>), String>>)>(egui::Id::new("winit_image_insertions")));
    let mut native = native.filter(|(owner, _)| *owner == Some(id)).map(|(_, items)| items).unwrap_or_default();
    let count = images.len() + native.len();
    if count == 0 { return None; }
    if mode == Mode::Edit { return Some(Err("Image cannot be attached".to_owned())); }
    if occupied || count != 1 { return Some(Err("Only one attachment is supported".to_owned())); }
    if let Some(result) = native.pop() {
        return Some(result.and_then(|(bytes, description)| {
            let image = matrix_desktop::composer_image::decode(&bytes).map_err(|_| "Image cannot be attached".to_owned())?;
            // A flattened adaptive glyph becomes one ordinary attachment. Preserve its
            // accessibility description as editable caption text, never as a filesystem path.
            if let Some(description) = description {
                let caption: String = description.chars().filter(|c| {
                    !c.is_control() && !matches!(*c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                }).collect();
                let caption = caption.trim();
                if !caption.is_empty() {
                    if !draft.is_empty() { draft.push('\n'); }
                    draft.push_str(caption);
                }
            }
            Ok(image)
        }));
    }
    let image = images.pop().unwrap();
    let pixels = image.size[0].checked_mul(image.size[1]);
    if pixels.is_none_or(|p| p == 0 || p > matrix_desktop::composer_image::MAX_IMAGE_PIXELS || p != image.pixels.len()) {
        return Some(Err("Image cannot be attached".to_owned()));
    }
    Some(Ok(image.as_ref().clone()))
}

#[cfg(test)]
mod image_tests {
    use super::*;

    type Batch = (Option<egui::Id>, Vec<Result<(Vec<u8>, Option<String>), String>>);

    fn image_input(scope: &str, focus: &str, mode: Mode, occupied: bool, events: Vec<egui::Event>, native: Option<Batch>) -> (Option<Result<egui::ColorImage, String>>, bool) {
        let ctx = crate::icons::test_context();
        let mut result = None;
        let mut text_paste = false;
        let mut output = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
            ui.memory_mut(|m| m.request_focus(egui::Id::new(focus)));
            if let Some(batch) = native.clone() {
                ui.data_mut(|d| d.insert_temp(egui::Id::new("winit_image_insertions"), batch));
            }
            result = take_image_input(ui, egui::Id::new(format!("composer-text{scope}")), mode, occupied, &mut String::new());
            text_paste = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_))));
        });
        output.textures_delta.clear();
        (result, text_paste)
    }

    #[test]
    fn pasted_file_paths_become_files_and_a_picture_wins() {
        let ctx = crate::icons::test_context();
        let path = std::env::current_exe().unwrap();
        let text = path.to_string_lossy().into_owned();
        let run = |events: Vec<egui::Event>, won: bool| {
            let (mut files, mut left) = (vec![], 0);
            let mut output = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                files = take_pasted_files(ui, won);
                left = ui.input(|i| i.events.len());
            });
            output.textures_delta.clear();
            (files, left)
        };
        assert_eq!(run(vec![egui::Event::Paste(text.clone())], false), (vec![path], 0));
        assert_eq!(run(vec![egui::Event::Paste(text)], true), (vec![], 0));
        assert_eq!(run(vec![egui::Event::Paste("hello".into())], false), (vec![], 1));
    }

    #[test]
    fn a_pasted_gif_keeps_its_bytes_and_a_png_stays_on_the_image_path() {
        let gif = b"GIF89a\x01\x00\x01\x00 whatever follows".to_vec();
        let run = |bytes: Vec<u8>, free: bool| {
            let ctx = crate::icons::test_context();
            let (mut gif_out, mut left) = (None, true);
            let id = egui::Id::new("composer-text");
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.memory_mut(|m| m.request_focus(id));
                ui.data_mut(|d| d.insert_temp::<Batch>(egui::Id::new("winit_image_insertions"), (Some(id), vec![Ok((bytes.clone(), None))])));
                gif_out = take_gif_input(ui, id, free);
                left = ui.data(|d| d.get_temp::<Batch>(egui::Id::new("winit_image_insertions"))).is_some();
            });
            output.textures_delta.clear();
            (gif_out, left)
        };
        assert_eq!(run(gif.clone(), true), (Some(gif.clone()), false));
        assert_eq!(run(gif, false), (None, true)); // occupied: take_image_input reports it
        let png = matrix_desktop::composer_image::prepare(&image(), 1 << 20).unwrap();
        assert_eq!(run(png, true), (None, true));
    }

    #[test]
    fn a_keyboard_gif_reaches_the_composer_as_pasted_gif_and_a_png_as_a_picture() {
        let gif = b"GIF89a\x01\x00\x01\x00 more".to_vec();
        let png = matrix_desktop::composer_image::prepare(&image(), 1 << 20).unwrap();
        let id = egui::Id::new("composer-text");
        let run = |mime: &str, bytes: Vec<u8>, focus: bool| {
            assert!(["image/gif", "image/png"].contains(&mime));
            let (mut queued, mut taken) = (Some(bytes), false); // not the process-wide slot: other tests share it
            let ctx = crate::icons::test_context();
            let (mut gif_out, mut pic) = (None, None);
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                if focus { ui.memory_mut(|m| m.request_focus(id)); }
                feed_keyboard_content(ui, id, || { taken = true; queued.take() });
                gif_out = take_gif_input(ui, id, true);
                pic = take_image_input(ui, id, Mode::Send, false, &mut String::new());
            });
            output.textures_delta.clear();
            (gif_out, pic.map(|r| r.is_ok()), !taken)
        };
        assert_eq!(run("image/gif", gif.clone(), true), (Some(gif.clone()), None, false));
        assert_eq!(run("image/png", png, true), (None, Some(true), false));
        assert_eq!(run("image/gif", gif, false), (None, None, true)); // unfocused: stays queued
    }

    fn image() -> egui::ColorImage { egui::ColorImage::filled([2, 1], egui::Color32::RED) }
    fn event() -> egui::Event { egui::Event::PasteImage(std::sync::Arc::new(image())) }

    #[test]
    fn image_paste_requires_the_focused_room_or_thread_composer_and_preserves_text_paste() {
        for (scope, focus) in [("", "composer-text"), (THREAD, "composer-text-thread")] {
            let (result, text) = image_input(scope, focus, Mode::Send, false, vec![event(), egui::Event::Paste("caption".into())], None);
            assert_eq!(result.unwrap().unwrap().size, [2, 1]);
            assert!(text);
        }
        for focus in ["password", "search", "composer-text-thread"] {
            assert!(image_input("", focus, Mode::Send, false, vec![event()], None).0.is_none());
        }
    }

    #[test]
    fn native_png_is_routed_to_its_owner_and_errors_are_explicit() {
        let png = matrix_desktop::composer_image::prepare(&image(), 1024).unwrap();
        let owner = egui::Id::new("composer-text");
        let input = |items| image_input("", "composer-text", Mode::Send, false, vec![], Some((Some(owner), items))).0.unwrap();
        assert_eq!(input(vec![Ok((png.clone(), None))]).unwrap().size, [2, 1]);
        assert_eq!(input(vec![Err("Image is too large".into())]).err().as_deref(), Some("Image is too large"));
        assert_eq!(input(vec![Ok((b"invalid PNG".to_vec(), None))]).err().as_deref(), Some("Image cannot be attached"));
        assert!(image_input(THREAD, "composer-text-thread", Mode::Send, false, vec![], Some((Some(owner), vec![Ok((png, None))]))).0.is_none());
    }

    #[test]
    fn multiple_images_existing_attachment_and_edit_are_refused() {
        let error = |mode, occupied, events| image_input("", "composer-text", mode, occupied, events, None).0.unwrap().err().unwrap();
        assert_eq!(error(Mode::Send, false, vec![event(), event()]), "Only one attachment is supported");
        assert_eq!(error(Mode::Reply, true, vec![event()]), "Only one attachment is supported");
        assert_eq!(error(Mode::Edit, false, vec![event()]), "Image cannot be attached");
    }

    #[test]
    fn image_and_send_in_same_frame_keep_caption_until_attachment_is_validated() {
        let ctx = crate::icons::test_context();
        let mut draft = "caption".to_owned();
        for frame in 0..4 {
            let mut events = vec![];
            if frame == 3 {
                events.push(event());
                events.push(egui::Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
            }
            let mut output = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 600.))), events, ..Default::default() }, |ui| {
                ui.memory_mut(|m| m.request_focus(egui::Id::new("composer-text")));
                let (mut drop, mut poll, mut picked, mut pasted, mut voice) = (crate::attach::Acts::default(), false, Vec::new(), None, None);
                let sent = show(ui, "", &mut draft, Mode::Send, None, &mut drop, &mut poll, &mut picked, &mut pasted, None, &mut voice, &[], &mut vec![], None, &matrix_desktop::LIGHT);
                assert!(sent.is_none());
                if frame == 3 { assert!(matches!(pasted, Some(Pasted::Picture(_)))); }
            });
            output.textures_delta.clear();
        }
        assert_eq!(draft, "caption");
    }
}

#[cfg(all(test, unix))]
mod paste_path_tests {
    use super::*;

    /// Runs the whole composer over a few frames, the events arriving on the last one: (queued files, draft, picture pasted).
    fn run(events: Vec<egui::Event>) -> (Vec<std::path::PathBuf>, String, bool) { run_recording(events, None) }

    fn run_recording(events: Vec<egui::Event>, recording: Option<u64>) -> (Vec<std::path::PathBuf>, String, bool) {
        let ctx = crate::icons::test_context();
        let (mut draft, mut picked, mut picture) = (String::new(), Vec::new(), false);
        for frame in 0..4 {
            let events = if frame == 3 { events.clone() } else { vec![] };
            let mut output = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 600.))), events, ..Default::default() }, |ui| {
                ui.memory_mut(|m| m.request_focus(egui::Id::new("composer-text")));
                let (mut acts, mut poll, mut pasted, mut voice) = (crate::attach::Acts::default(), false, None, None);
                let mut got = Vec::new();
                show(ui, "", &mut draft, Mode::Send, None, &mut acts, &mut poll, &mut got, &mut pasted, recording, &mut voice, &[], &mut vec![], None, &matrix_desktop::LIGHT);
                if frame == 3 { picked = got; picture = matches!(pasted, Some(Pasted::Picture(_))); }
            });
            output.textures_delta.clear();
        }
        (picked, draft, picture)
    }

    /// Files made by the test itself, in a directory of its own.
    fn files(tag: &str, names: &[&str]) -> (std::path::PathBuf, Vec<std::path::PathBuf>) {
        let dir = std::env::temp_dir().join(format!("gnobbi-paste-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let paths = names.iter().map(|n| { let p = dir.join(n); std::fs::write(&p, b"x").unwrap(); p }).collect();
        (dir, paths)
    }

    fn paste(s: impl Into<String>) -> egui::Event { egui::Event::Paste(s.into()) }
    fn text(p: &std::path::Path) -> String { p.to_string_lossy().into_owned() }

    #[test]
    fn a_pasted_path_or_file_uri_is_queued_and_the_field_stays_empty() {
        let (dir, f) = files("uri", &["a b.png"]);
        let uri = format!("file://{}", f[0].display());
        assert_eq!(run(vec![paste(text(&f[0]))]), (f.clone(), String::new(), false));
        assert_eq!(run(vec![paste(uri)]), (f, String::new(), false));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn several_pasted_lines_queue_several_files() {
        let (dir, f) = files("lines", &["a.png", "b.png"]);
        let both = format!("{}\n{}\n", text(&f[0]), format_args!("file://{}", f[1].display()));
        assert_eq!(run(vec![paste(both)]), (f, String::new(), false));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_missing_path_or_mixed_text_stays_text_and_queues_nothing() {
        let (dir, f) = files("mixed", &["a.png"]);
        let missing = text(&dir.join("nope.png"));
        assert_eq!(run(vec![paste(missing.clone())]), (vec![], missing, false));
        let mixed = format!("{}\nhello", text(&f[0]));
        assert_eq!(run(vec![paste(mixed.clone())]), (vec![], mixed, false));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_picture_with_a_path_in_the_same_frame_is_one_picture_and_no_text() {
        let (dir, f) = files("picture", &["a.png"]);
        let image = egui::Event::PasteImage(std::sync::Arc::new(egui::ColorImage::filled([2, 1], egui::Color32::RED)));
        assert_eq!(run(vec![image, paste(text(&f[0]))]), (vec![], String::new(), true));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_path_pasted_while_recording_queues_no_file() {
        let (dir, f) = files("recording", &["a.png"]);
        assert!(run_recording(vec![paste(text(&f[0]))], Some(3)).0.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn plain_text_is_pasted_as_text() {
        assert_eq!(run(vec![paste("hello")]), (vec![], "hello".to_owned(), false));
    }
}

/// Markdown marks the send path already turns into `formatted_body`: Cmd/Ctrl+B bold, +I italic, +Shift+X strike, +E code.
/// Wraps the selection (or inserts an empty pair with the cursor inside).
fn format_shortcuts(ui: &egui::Ui, id: egui::Id, draft: &mut String) {
    if !ui.memory(|m| m.has_focus(id)) {
        return;
    }
    let mark = ui.input_mut(|i| {
        [(Modifiers::COMMAND, Key::B, "**"), (Modifiers::COMMAND, Key::I, "*"), (Modifiers::COMMAND | Modifiers::SHIFT, Key::X, "~~"), (Modifiers::COMMAND, Key::E, "`")]
            .into_iter()
            .find(|(m, k, _)| i.consume_key(*m, *k))
            .map(|(_, _, mark)| mark)
    });
    let Some(mark) = mark else { return };
    let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    let (a, b) = state.cursor.char_range().map_or((draft.chars().count(), draft.chars().count()), |r| {
        let (p, q): (usize, usize) = (r.primary.index.into(), r.secondary.index.into());
        (p.min(q), p.max(q))
    });
    let (a, b) = wrap(draft, a, b, mark);
    state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(a), egui::text::CCursor::new(b))));
    state.store(ui.ctx(), id);
}

/// Puts `mark` around the char range `a..b`; returns the new selection (inside the marks).
/// shortcut: no toggle-off of an already wrapped selection, upgrade if users ask.
fn wrap(text: &mut String, a: usize, b: usize, mark: &str) -> (usize, usize) {
    let byte = |c: usize| text.char_indices().nth(c).map_or(text.len(), |(i, _)| i);
    let (ba, bb) = (byte(a), byte(b));
    text.insert_str(bb, mark);
    text.insert_str(ba, mark);
    let n = mark.chars().count();
    (a + n, b + n)
}

#[cfg(test)]
mod tests {
    use super::wrap;

    #[test]
    fn hover_opens_the_small_popup_and_closes_after_a_delay_but_not_over_the_drawer() {
        let s = super::hover_step((false, 0.), true, false, 1.);
        assert_eq!(s, (true, 1.));
        assert_eq!(super::hover_step(s, false, false, 1.2), (true, 1.), "still open inside the delay");
        assert_eq!(super::hover_step(s, false, false, 1.5).0, false);
        assert!(!super::hover_step((false, 0.), true, true, 1.).0, "the clicked drawer replaces the small popup");
        // Touch has no Emoji button, so nothing can hover.
        assert_eq!(super::wide_extra_slots(true, 900., 44., 8., true), 0);
    }

    #[test]
    fn long_attachment_names_are_cut_keeping_the_extension() {
        let long = format!("{}.pdf", "documento_molto_lungo_".repeat(4));
        let cut = super::fit_name(&long, |s| s.chars().count() <= 24);
        assert_eq!(cut.chars().count(), 24);
        assert!(cut.ends_with("….pdf") && cut.starts_with("documento_molto_lu"), "{cut}");
        assert_eq!(super::fit_name("a.txt", |_| true), "a.txt");
        assert_eq!(super::fit_name("nome_lungo", |s| s.chars().count() <= 5), "nome…");
        assert_eq!(super::fit_name("x.jpeg", |_| false), "x….jpeg", "never under one character");
    }

    #[test]
    fn wide_desktop_has_emoji_and_sticker_buttons_and_the_field_keeps_its_minimum() {
        assert_eq!(super::wide_extra_slots(false, 900., 36., 8., true), 2);
        assert_eq!(super::wide_extra_slots(false, 900., 36., 8., false), 1, "no stickers: no slot for them");
        assert_eq!(super::wide_extra_slots(false, 340., 36., 8., true), 0, "narrow window keeps the menu");
        assert_eq!(super::wide_extra_slots(true, 900., 44., 8., true), 0, "phone keeps the menu");
        for stickers in [true, false] {
            assert!((240..900).all(|a| {
                let e = super::wide_extra_slots(false, a as f32, 36., 8., stickers);
                let slots = (e + 2) as f32;
                e == 0 || a as f32 - slots * 36. - (slots + 1.) * 8. - 12. >= 240.
            }));
        }
    }

    #[test]
    fn emoji_popup_paints_inside_the_safe_screen() {
        use eframe::egui;
        for zoom in [1., 1.15, 1.34] {
            let ctx = crate::icons::test_context();
            ctx.set_zoom_factor(zoom);
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(402. / zoom, 800. / zoom))), ..Default::default() };
            let mut count = 0;
            for frame in 0..6 {
                let mut out = ctx.run_ui(input.clone(), |ui| {
                    super::panel(egui::Frame::NONE, crate::mobile::phone(ui.ctx())).show(ui, |ui| {
                        let (mut draft, mut b, mut c, mut d, mut e, mut f) = (String::new(), crate::attach::Acts::default(), false, Vec::new(), None, None);
                        super::show(ui, "", &mut draft, super::Mode::Send, None, &mut b, &mut c, &mut d, &mut e, None, &mut f, &[], &mut Vec::new(), None, &matrix_desktop::LIGHT);
                    });
                });
                if frame == 0 {
                    let button = ctx.read_response(egui::Id::new("composer-emoji")).unwrap();
                    egui::Popup::open_id(&ctx, egui::Popup::default_response_id(&button));
                }
                if frame == 5 {
                    let button = ctx.read_response(egui::Id::new("composer-emoji")).unwrap();
                    let popup = ctx.read_response(egui::Popup::default_response_id(&button)).unwrap().rect;
                    let safe = ctx.content_rect();
                    assert!(popup.left() >= safe.left() && popup.right() <= safe.right(), "zoom={zoom} popup={popup:?} safe={safe:?}");
                    for clipped in &out.shapes {
                        if let egui::epaint::Shape::Text(text) = &clipped.shape {
                            if matrix_desktop::big_emoji::is_emoji(text.galley.text()) && clipped.clip_rect.intersects(text.visual_bounding_rect()) {
                                count += 1;
                                let rect = text.visual_bounding_rect();
                                assert!(rect.left() >= clipped.clip_rect.left() - 1. && rect.right() <= clipped.clip_rect.right() + 1., "zoom={zoom} rect={rect:?} clip={:?}", clipped.clip_rect);
                                assert!(rect.left() >= ctx.content_rect().left() && rect.right() <= ctx.content_rect().right(), "zoom={zoom} rect={rect:?}");
                            }
                        }
                    }
                }
                out.textures_delta.clear();
            }
            assert!(count > 0, "popup had no visible emoji at zoom {zoom}");
        }
    }

    /// The X of an activity line over the field sits in the column of the composer's last control (mic), mirrored in RTL.
    #[test]
    fn the_cancel_of_every_bar_over_the_field_is_an_x_in_the_mic_column() {
        use eframe::egui;
        use matrix_desktop::i18n;
        type Above = fn(&mut egui::Ui) -> bool;
        let mut bars: Vec<(&str, &str, Above)> = vec![
            ("recording", "Cancel", |ui| {
                let (mut b, mut c, mut d, mut e, mut voice) = (crate::attach::Acts::default(), false, Vec::new(), None, None);
                super::show(ui, "", &mut String::new(), super::Mode::Send, None, &mut b, &mut c, &mut d, &mut e, Some(65), &mut voice, &[], &mut Vec::new(), None, &matrix_desktop::LIGHT);
                voice == Some(super::VoiceAct::Cancel)
            }),
            ("upload", "Cancel", |ui| crate::media_cards::upload_card(ui, "documento_con_un_nome_molto_lungo_davvero.pdf", 1 << 20, 30 << 20, &matrix_desktop::LIGHT)),
        ];
        #[cfg(feature = "mt-local")]
        {
            use crate::msg_translate::{show_bar, Bar, Press};
            bars.push(("translation download", "Cancel", |ui| show_bar(ui, &Bar::Download(72), &matrix_desktop::LIGHT) == Some(Press::Cancel)));
            bars.push(("translation waiting", "Cancel", |ui| show_bar(ui, &Bar::Waiting, &matrix_desktop::LIGHT) == Some(Press::Cancel)));
            bars.push(("translation failed", "Close", |ui| show_bar(ui, &Bar::Failed, &matrix_desktop::LIGHT) == Some(Press::Cancel)));
        }
        let mut wrong = Vec::new();
        // 291 and 853 pt are 436 and 1280 at zoom 150.
        for (width, touch) in [(436., true), (291., true), (1280., false), (853., false)] {
            for lang in ["en", "ar"] {
                i18n::apply(i18n::Preference::Fixed(lang), None);
                crate::mobile::FORCE_TOUCH.set(touch);
                for &(what, label, above) in &bars {
                    let ctx = crate::icons::test_context();
                    ctx.enable_accesskit();
                    crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
                    let mut pressed = false;
                    let mut draw = |events: Vec<egui::Event>| {
                        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.))), events, ..Default::default() };
                        let mut out = ctx.run_ui(input, |ui| {
                            super::panel(egui::Frame::NONE, crate::mobile::phone(ui.ctx())).show(ui, |ui| crate::dir::scope(ui, |ui| {
                                pressed |= above(ui);
                                let (mut b, mut c, mut d, mut e, mut f) = (crate::attach::Acts::default(), false, Vec::new(), None, None);
                                super::show(ui, "", &mut String::new(), super::Mode::Send, None, &mut b, &mut c, &mut d, &mut e, None, &mut f, &[], &mut Vec::new(), None, &matrix_desktop::LIGHT);
                            }));
                        });
                        out.textures_delta.clear();
                        out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes).filter_map(|(_, n)| {
                            let b = n.bounds()?;
                            Some((n.label()?.to_owned(), egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32))))
                        }).collect::<Vec<_>>()
                    };
                    let mut nodes = Vec::new();
                    for _ in 0..4 { nodes = draw(Vec::new()); }
                    let find = |name: &str| nodes.iter().find(|(l, _)| l == i18n::t(name)).map(|n| n.1);
                    let at = format!("{what}, {width} pt, {lang}");
                    let (Some(x), Some(mic)) = (find(label), find("Voice message")) else { wrong.push(format!("{at}: nodes {nodes:?}")); continue };
                    let side = crate::metrics::button();
                    if (x.center().x - mic.center().x).abs() > 0.5 { wrong.push(format!("{at}: X {x:?} mic {mic:?}")); }
                    if (x.width() - side).abs() > 0.5 || (x.height() - side).abs() > 0.5 { wrong.push(format!("{at}: X {x:?}, want {side}")); }
                    if (x.center().x < width / 2.) != (lang == "ar") { wrong.push(format!("{at}: not at the far end {x:?}")); }
                    let button = |pressed| egui::Event::PointerButton { pos: x.center(), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
                    for events in [vec![egui::Event::PointerMoved(x.center())], vec![button(true)], vec![button(false)]] { draw(events); }
                    if !pressed { wrong.push(format!("{at}: the X does not cancel")); }
                }
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
        i18n::apply(i18n::Preference::Fixed("en"), None);
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// Two bars with an X on screen at once (a reply and a download, two models downloading) each keep their own widget id.
    #[test]
    fn two_bars_with_an_x_do_not_share_a_widget_id() {
        use eframe::egui::{self, epaint::Shape};
        let ctx = crate::icons::test_context();
        let mut clashes = Vec::new();
        for _ in 0..3 {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 800.))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                super::quote_bar(ui, "Anna", "ciao", &matrix_desktop::LIGHT);
                super::activity_bar(ui, "Cancel", |ui| { ui.label("Download 72 %"); });
                super::activity_bar(ui, "Cancel", |ui| { ui.label("In progress"); });
            });
            out.textures_delta.clear();
            clashes.extend(out.shapes.iter().filter_map(|c| match &c.shape { Shape::Text(t) if t.galley.text().contains("widget ID") => Some(t.galley.text().to_owned()), _ => None }));
        }
        assert!(clashes.is_empty(), "{clashes:?}");
    }

    use crate::attach::SheetRow::{self, *};

    /// The bar driven with a pointer; `width` 1280 is the wide desktop, 436 the narrow one (or a phone with `FORCE_TOUCH`).
    struct Bar { ctx: eframe::egui::Context, width: f32, height: f32, scope: &'static str, poll: std::cell::Cell<bool>, labels: std::cell::RefCell<Vec<(String, eframe::egui::Pos2)>>, picked: std::cell::RefCell<Vec<std::path::PathBuf>>, rows: std::cell::RefCell<Vec<(SheetRow, eframe::egui::Pos2, eframe::egui::Rect)>> }

    impl Bar {
        fn new(width: f32) -> Self { Self::with(width, "") }
        fn with(width: f32, scope: &'static str) -> Self { Self::sized(width, 1200., scope) }
        fn sized(width: f32, height: f32, scope: &'static str) -> Self {
            let ctx = crate::icons::test_context();
            ctx.enable_accesskit();
            let bar = Bar { ctx, width, height, scope, poll: Default::default(), labels: Default::default(), picked: Default::default(), rows: Default::default() };
            for _ in 0..4 { bar.frame(vec![]); }
            bar
        }
        fn frame(&self, events: Vec<eframe::egui::Event>) {
            use eframe::egui;
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(self.width, self.height))), events, ..Default::default() }; // tall: the open drawer pushes the bar down
            let mut out = self.ctx.run_ui(input, |ui| {
                super::panel(egui::Frame::NONE, crate::mobile::phone(ui.ctx())).show(ui, |ui| {
                    let (mut draft, mut b, mut c, mut d, mut e, mut f) = (String::new(), crate::attach::Acts::default(), false, Vec::new(), None, None);
                    c |= self.poll.get();
                    let (mut panel, avatars) = (crate::stickers::Panel::default(), crate::avatar::Avatars::new());
                    super::show(ui, self.scope, &mut draft, super::Mode::Send, None, &mut b, &mut c, &mut d, &mut e, None, &mut f, &[], &mut Vec::new(), Some((&mut panel, &avatars)), &matrix_desktop::LIGHT);
                    self.poll.set(c);
                    self.picked.borrow_mut().extend(d);
                });
            });
            out.textures_delta.clear();
            let nodes: Vec<_> = out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes).collect();
            *self.labels.borrow_mut() = nodes.iter().filter_map(|(_, n)| { let (l, b) = (n.label()?, n.bounds()?); Some((l.to_owned(), egui::pos2(((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32))) }).collect();
            // The attach menu as the screen reader sees it: a button per row, «icon name», top to bottom.
            let mut rows: Vec<_> = nodes.into_iter().filter_map(|(_, n)| {
                let (label, b) = (n.label()?, n.bounds()?);
                let row = [Emoji, Sticker, Media, File, Location, Poll].into_iter().find(|r| label.starts_with(r.icon().ch()) && label.ends_with(r.label()))?;
                Some((row, egui::pos2(((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32), egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32))))
            }).collect();
            rows.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));
            *self.rows.borrow_mut() = rows;
        }
        fn center(&self, id: &str) -> eframe::egui::Pos2 { self.ctx.read_response(eframe::egui::Id::new(id)).unwrap().rect.center() }
        fn has(&self, id: &str) -> bool { self.ctx.read_response(eframe::egui::Id::new(format!("{id}{}", self.scope))).is_some() }
        fn hover(&self, id: &str) {
            let pos = self.center(id);
            for _ in 0..3 { self.frame(vec![eframe::egui::Event::PointerMoved(pos)]); }
        }
        fn press(&self, pos: eframe::egui::Pos2) {
            use eframe::egui::{Event, Modifiers, PointerButton};
            let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            self.frame(vec![Event::PointerMoved(pos)]);
            self.frame(vec![button(true)]);
            self.frame(vec![button(false)]);
            self.frame(vec![]);
        }
        fn click(&self, id: &str) {
            for _ in 0..6 { self.frame(vec![]); }
            self.press(self.center(id));
        }
        /// The rows of the open attach menu, top to bottom.
        fn menu_rows(&self) -> Vec<SheetRow> { self.rows.borrow().iter().map(|r| r.0).collect() }
        /// Opens the menu with the paperclip and taps one of its rows.
        fn pick(&self, row: SheetRow) {
            self.click(&format!("composer-attach{}", self.scope));
            for _ in 0..3 { self.frame(vec![]); }
            let at = self.rows.borrow().iter().find(|r| r.0 == row).unwrap_or_else(|| panic!("no {row:?} row in {:?}", self.menu_rows())).1;
            self.press(at);
        }
        fn small_popup(&self) -> bool { self.ctx.data(|d| d.get_temp::<(bool, f64)>(eframe::egui::Id::new("emoji-hover"))).is_some_and(|s| s.0) }
        fn drawer(&self) -> bool { self.ctx.data(|d| d.get_temp::<bool>(eframe::egui::Id::new(super::DOCK_ID))).unwrap_or(false) }
        /// What the file dialog was asked for last: `Some(true)` pictures and videos, `Some(false)` any file.
        fn asked_media(&self) -> Option<bool> { self.ctx.data(|d| d.get_temp::<bool>(eframe::egui::Id::new("composer-attach-media"))) }
    }

    #[test]
    fn the_gallery_grid_selects_in_order_and_send_hands_the_chosen_ones_to_the_preview() {
        let _turn = crate::gallery::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::mobile::FORCE_TOUCH.set(true);
        crate::gallery::set_items((0..8).map(|i| (format!("asset-{i}"), i == 1)).collect());
        let bar = Bar::new(436.);
        bar.click("composer-attach");
        for _ in 0..3 { bar.frame(vec![]); }
        let cell = |i: usize| bar.ctx.read_response(eframe::egui::Id::new(("gallery-cell", format!("asset-{i}")))).map(|r| r.rect);
        assert!(cell(5).is_some() && cell(6).is_some() && cell(6).unwrap().top() >= cell(5).unwrap().bottom(), "3 columns, 2 rows, the third below");
        assert!(cell(0).unwrap().width() >= 44. && cell(0).unwrap().height() >= 44.);
        assert!(!bar.labels.borrow().iter().any(|l| l.0.starts_with("Send (")), "no Send before a selection");
        for i in [4, 0, 2] { bar.press(cell(i).unwrap().center()); }
        let send = bar.labels.borrow().iter().find(|l| l.0 == "Send (3)").map(|l| l.1).expect("Send (3)");
        bar.press(send);
        for _ in 0..3 { bar.frame(vec![]); }
        assert_eq!(bar.picked.borrow().iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>(), ["asset-4", "asset-0", "asset-2"]);
        assert_eq!(bar.asked_media(), Some(true));
        crate::gallery::set_items(Vec::new());
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn a_phone_held_sideways_keeps_every_row_and_send_on_screen() {
        let _turn = crate::gallery::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::mobile::FORCE_TOUCH.set(true);
        crate::gallery::set_items((0..8).map(|i| (format!("asset-{i}"), false)).collect());
        for (w, h) in [(852., 393.), (667., 375.), (932., 430.)] {
            let bar = Bar::sized(w, h, "");
            let screen = eframe::egui::Rect::from_min_size(eframe::egui::Pos2::ZERO, eframe::egui::vec2(w, h));
            bar.click("composer-attach");
            for _ in 0..3 { bar.frame(vec![]); }
            assert_eq!(bar.menu_rows().len(), 4);
            let cell = bar.ctx.read_response(eframe::egui::Id::new(("gallery-cell", "asset-0"))).map(|r| r.rect);
            let cell = cell.unwrap_or_else(|| panic!("no grid at {w}x{h}: one row of cells of 44 pt or more fits"));
            assert!(cell.width() >= 44. && cell.height() >= 44., "{cell:?} at {w}x{h}");
            bar.press(cell.center());
            let send = bar.labels.borrow().iter().find(|l| l.0 == "Send (1)").map(|l| l.1).expect("Send (1)");
            assert!(screen.contains(send + eframe::egui::vec2(0., 22.)) && screen.contains(send - eframe::egui::vec2(0., 22.)), "Send at {send:?} on {w}x{h}");
            assert!(bar.rows.borrow().iter().all(|r| screen.contains_rect(r.2)), "rows {:?} outside {screen:?}", bar.rows.borrow());
        }
        crate::gallery::set_items(Vec::new());
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn without_a_gallery_the_phone_popup_has_only_the_rows() {
        let _turn = crate::gallery::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::mobile::FORCE_TOUCH.set(true);
        crate::gallery::set_items(Vec::new());
        let bar = Bar::new(436.);
        bar.click("composer-attach");
        for _ in 0..3 { bar.frame(vec![]); }
        assert_eq!(bar.menu_rows(), menu_with_location(&[Media, File, Location, Poll]));
        crate::mobile::FORCE_TOUCH.set(false);
    }

    fn tab(bar: &Bar) -> Option<bool> { bar.ctx.data(|d| d.get_temp::<bool>(eframe::egui::Id::new(crate::stickers::TAB_ID))) }

    fn menu_with_location(rows: &[SheetRow]) -> Vec<SheetRow> {
        rows.iter().copied().filter(|r| *r != Location || crate::location::ENABLED).collect()
    }

    #[test]
    fn wide_bar_has_emoji_sticker_attach_in_that_order_before_the_mic_and_no_poll_button() {
        let bar = Bar::new(1280.);
        let x = |id: &str| bar.center(id).x;
        let xs = [x("composer-emoji-button"), x("composer-sticker-button"), x("composer-attach"), x("composer-voice")];
        assert!(xs.windows(2).all(|w| w[0] < w[1]), "{xs:?}");
        assert!(!bar.has("composer-poll-button"), "Poll lives in the attach menu");
    }

    #[test]
    fn sticker_button_opens_the_drawer_on_its_tab_switches_tab_and_closes() {
        let bar = Bar::new(1280.);
        bar.click("composer-sticker-button");
        assert!(bar.drawer() && tab(&bar) == Some(true));
        bar.click("composer-emoji-button");
        assert!(bar.drawer() && tab(&bar) == Some(false), "open on Sticker: Emoji switches tab");
        bar.click("composer-sticker-button");
        assert!(bar.drawer() && tab(&bar) == Some(true), "open on Emoji: Sticker switches tab");
        bar.click("composer-sticker-button");
        assert!(!bar.drawer(), "open on Sticker: Sticker closes");
        bar.click("composer-emoji-button");
        assert!(bar.drawer() && tab(&bar) == Some(false));
    }

    #[test]
    fn wide_paperclip_opens_a_menu_with_photo_document_location_poll() {
        let bar = Bar::new(1280.);
        bar.click("composer-attach");
        assert_eq!(bar.menu_rows(), menu_with_location(&[Media, File, Location, Poll]));
        assert!(bar.asked_media().is_none(), "opening the menu asks for no file dialog");
    }

    #[test]
    fn the_rows_do_their_job_poll_sets_poll_document_any_file_photo_only_media() {
        let bar = Bar::new(1280.);
        bar.pick(Poll);
        assert!(bar.poll.get());
        bar.pick(File);
        assert_eq!(bar.asked_media(), Some(false), "Document: any file");
        bar.pick(Media);
        assert_eq!(bar.asked_media(), Some(true), "Photo or video: filtered");
    }

    #[test]
    fn narrow_desktop_menu_starts_with_emoji_and_sticker_and_has_no_extra_buttons() {
        let bar = Bar::new(436.);
        assert!(!bar.has("composer-emoji-button") && !bar.has("composer-sticker-button") && !bar.has("composer-poll-button"));
        bar.click("composer-attach");
        assert_eq!(bar.menu_rows(), menu_with_location(&[Emoji, Sticker, Media, File, Location, Poll]));
    }

    #[test]
    fn thread_bar_at_1280_has_no_emoji_sticker_or_poll_button_and_its_menu_has_emoji_and_sticker_without_poll_or_location() {
        let bar = Bar::with(1280., super::THREAD);
        assert!(!bar.has("composer-emoji-button") && !bar.has("composer-sticker-button") && !bar.has("composer-poll-button"));
        bar.click("composer-attach-thread");
        assert_eq!(bar.menu_rows(), [Emoji, Sticker, Media, File]);
    }

    #[test]
    fn thread_menu_at_436_has_emoji_and_sticker_without_poll_or_location_and_the_room_menu_is_unchanged() {
        let bar = Bar::with(436., super::THREAD);
        assert!(!bar.has("composer-sticker-button-thread"));
        bar.click("composer-attach-thread");
        assert_eq!(bar.menu_rows(), [Emoji, Sticker, Media, File]);
        let room = Bar::new(436.);
        room.click("composer-attach");
        assert_eq!(room.menu_rows(), menu_with_location(&[Emoji, Sticker, Media, File, Location, Poll]));
    }

    #[test]
    fn the_sticker_row_opens_the_same_popup_on_the_sticker_tab_in_the_thread_and_at_436() {
        for (width, scope) in [(1280., super::THREAD), (436., super::THREAD), (436., "")] {
            let bar = Bar::with(width, scope);
            assert!(bar.has("composer-attach"), "{width} {scope}");
            bar.pick(Sticker);
            assert_eq!(tab(&bar), Some(true), "{width} {scope}");
            bar.pick(Emoji);
            assert_eq!(tab(&bar), Some(false), "{width} {scope}");
        }
    }

    #[test]
    fn the_clicked_drawer_replaces_the_hover_popup() {
        let bar = Bar::new(900.);
        bar.click("composer-emoji-button");
        assert!(bar.drawer());
        bar.hover("composer-emoji-button");
        assert!(bar.drawer() && !bar.small_popup(), "the clicked drawer replaces the small popup");
    }

    /// The open attach popup's rect, the paperclip's rect and the row rects.
    fn popup_geometry(bar: &Bar) -> (eframe::egui::Rect, eframe::egui::Rect, Vec<(SheetRow, eframe::egui::Rect)>) {
        let rows = bar.rows.borrow();
        let layer = bar.ctx.layer_id_at(rows[0].1).expect("a layer under the first row");
        let popup = bar.ctx.memory(|m| m.area_rect(layer.id)).expect("the popup's area");
        let clip = bar.ctx.read_response(eframe::egui::Id::new("composer-attach")).unwrap().rect;
        (popup, clip, rows.iter().map(|r| (r.0, r.2)).collect())
    }

    fn tray(bar: &Bar) -> crate::composer_state::Tray { bar.ctx.data(|d| d.get_temp(eframe::egui::Id::new(super::TRAY_ID))).unwrap_or_default() }

    /// «Back» slides the room page off the screen with the panel still open: the panel keeps its width and goes with it.
    #[test]
    fn phone_panel_slides_out_with_the_page_without_squeezing() {
        use eframe::egui;
        let _one = crate::mobile::KEYBOARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        crate::mobile::FORCE_TOUCH.set(true);
        // 0 Emoji, 1 Sticker, 2 GIF
        for tab in 0..3 {
            let bar = Bar::new(436.);
            bar.ctx.data_mut(|d| { d.insert_temp(egui::Id::new(crate::stickers::TAB_ID), tab > 0); d.insert_temp(egui::Id::new(crate::stickers::GIF_ID), tab == 2); });
            bar.click("composer-emoji-button");
            for _ in 0..6 { bar.frame(vec![]); }
            let search_width = |dx: f32| {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 1200.))), ..Default::default() };
                let mut out = bar.ctx.run_ui(input, |ui| {
                    let mut page = crate::mobile::nav_layer(ui, dx);
                    super::panel(egui::Frame::NONE, true).show(&mut page, |ui| {
                        let (mut draft, mut b, mut c, mut d, mut e, mut f) = (String::new(), crate::attach::Acts::default(), false, Vec::new(), None, None);
                        let (mut panel, avatars) = (crate::stickers::Panel::default(), crate::avatar::Avatars::new());
                        super::show(ui, "", &mut draft, super::Mode::Send, None, &mut b, &mut c, &mut d, &mut e, None, &mut f, &[], &mut Vec::new(), Some((&mut panel, &avatars)), &matrix_desktop::LIGHT);
                    });
                });
                out.textures_delta.clear();
                let tree = out.platform_output.accesskit_update.expect("accesskit");
                let width = tree.nodes.iter().find(|(_, n)| n.role() == egui::accesskit::Role::TextInput).and_then(|(_, n)| n.bounds()).map(|r| r.x1 - r.x0);
                width
            };
            let rest = search_width(0.);
            assert!(rest.is_some(), "tab {tab}: the search field is drawn");
            for dx in [100., 300., 420., 436.] { assert_eq!(search_width(dx), rest, "tab {tab}, dx {dx}"); }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    /// The phone panel's tab row starts below the message field, not against it, at every zoom and on both tabs.
    #[test]
    fn phone_panel_tabs_keep_a_gap_below_the_message_field_at_every_zoom() {
        use eframe::egui;
        let _one = crate::mobile::KEYBOARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        crate::mobile::FORCE_TOUCH.set(true);
        for zoom in [1., 1.2, 1.5] {
            for sticker in [true, false] {
                let bar = Bar::new(436.);
                bar.ctx.set_zoom_factor(zoom);
                bar.ctx.data_mut(|d| d.insert_temp(eframe::egui::Id::new(crate::stickers::TAB_ID), sticker));
                bar.click("composer-emoji-button");
                for _ in 0..6 { bar.frame(vec![]); }
                // The field as drawn: the pill (the one shape with a big corner radius), not the text edit inside it.
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 1200.))), ..Default::default() };
                let out = bar.ctx.run_ui(input, |ui| {
                    super::panel(egui::Frame::NONE, crate::mobile::phone(ui.ctx())).show(ui, |ui| {
                        let (mut draft, mut b, mut c, mut d, mut e, mut f) = (String::new(), crate::attach::Acts::default(), false, Vec::new(), None, None);
                        let (mut panel, avatars) = (crate::stickers::Panel::default(), crate::avatar::Avatars::new());
                        super::show(ui, "", &mut draft, super::Mode::Send, None, &mut b, &mut c, &mut d, &mut e, None, &mut f, &[], &mut Vec::new(), Some((&mut panel, &avatars)), &matrix_desktop::LIGHT);
                    });
                });
                let field = out.shapes.iter().find_map(|s| match &s.shape { egui::Shape::Rect(r) if r.corner_radius.nw >= 20 => Some(r.rect), _ => None }).expect("the pill");
                let tabs = bar.labels.borrow().iter().filter(|l| l.0 == "Sticker").map(|l| l.1.y).fold(f32::MAX, f32::min);
                let top = tabs - bar.ctx.global_style().spacing.interact_size.y / 2.; // the tab button is one interact-size tall
                assert!(tabs < f32::MAX && top - field.bottom() >= 4., "zoom {zoom} sticker tab {sticker}: field {field:?}, tab row top {top}");
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    /// The phone bar lets the timeline show through; the panel under it does not, on both tabs and at every zoom.
    #[test]
    fn phone_panel_hides_the_timeline_under_it() {
        use eframe::egui;
        let _one = crate::mobile::KEYBOARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        crate::mobile::FORCE_TOUCH.set(true);
        for zoom in [1., 1.5] {
            for sticker in [true, false] {
                let bar = Bar::new(436.);
                bar.ctx.set_zoom_factor(zoom);
                bar.ctx.data_mut(|d| d.insert_temp(eframe::egui::Id::new(crate::stickers::TAB_ID), sticker));
                bar.click("composer-emoji-button");
                for _ in 0..6 { bar.frame(vec![]); }
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 1200.))), ..Default::default() };
                let out = bar.ctx.run_ui(input, |ui| {
                    super::panel(egui::Frame::NONE, crate::mobile::phone(ui.ctx())).show(ui, |ui| {
                        let (mut draft, mut b, mut c, mut d, mut e, mut f) = (String::new(), crate::attach::Acts::default(), false, Vec::new(), None, None);
                        let (mut panel, avatars) = (crate::stickers::Panel::default(), crate::avatar::Avatars::new());
                        super::show(ui, "", &mut draft, super::Mode::Send, None, &mut b, &mut c, &mut d, &mut e, None, &mut f, &[], &mut Vec::new(), Some((&mut panel, &avatars)), &matrix_desktop::LIGHT);
                    });
                });
                let screen = bar.ctx.content_rect();
                let field = out.shapes.iter().find_map(|s| match &s.shape { egui::Shape::Rect(r) if r.corner_radius.nw >= 20 => Some(r.rect), _ => None }).expect("the pill");
                let tabs = bar.labels.borrow().iter().filter(|l| l.0 == "Sticker").map(|l| l.1.y).fold(f32::MAX, f32::min);
                let top = tabs - bar.ctx.global_style().spacing.interact_size.y / 2.;
                let solid: Vec<_> = out.shapes.iter().filter_map(|s| match &s.shape { egui::Shape::Rect(r) if r.fill.a() == 255 && r.rect.width() >= screen.width() - 1. => Some(r.rect), _ => None }).collect();
                assert!(solid.iter().any(|r| r.top() >= field.bottom() && r.top() <= top && r.bottom() >= screen.bottom() - 1.), "zoom {zoom} sticker tab {sticker}: no opaque fill from the bar ({field:?}) over the tabs ({top}) to the screen's end ({screen:?}); found {solid:?}");
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn phone_emoji_button_swaps_the_keyboard_for_the_panel_and_back_and_the_sheet_has_no_emoji_row() {
        let _one = crate::mobile::KEYBOARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        crate::mobile::FORCE_TOUCH.set(true);
        let bar = Bar::new(436.);
        assert!(!tray(&bar).open());
        bar.click("composer-emoji-button");
        assert!(tray(&bar).open() && tray(&bar).height(1200.) > 0., "panel open, with the height of the keyboard");
        bar.click("composer-emoji-button");
        assert!(!tray(&bar).open(), "second tap: the keyboard is back, the panel closed");
        assert!(bar.ctx.read_response(eframe::egui::Id::new("composer-sticker-button")).is_none(), "no separate Sticker button");
        crate::mobile::FORCE_TOUCH.set(false);
    }

    /// The Tray is one for the whole app: it belongs to the room bar. A thread (or any screen) drawn instead closes it, and the thread's own
    /// emoji insertions keep giving its field the focus.
    #[test]
    fn the_panel_closes_when_the_room_bar_is_not_shown_and_the_thread_field_keeps_its_focus() {
        use eframe::egui;
        let _one = crate::mobile::KEYBOARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        crate::mobile::FORCE_TOUCH.set(true);
        let bar = Bar::new(436.);
        bar.click("composer-emoji-button");
        assert!(tray(&bar).open());
        let room_id = egui::Id::new("composer-text");
        let mut draft = String::new();
        super::insert_emoji(&bar.ctx, room_id, &mut draft, "x");
        assert!(!bar.ctx.memory(|m| m.has_focus(room_id)), "room bar, panel open: an emoji does not bring the keyboard back");
        let thread_id = egui::Id::new(format!("composer-text{}", super::THREAD));
        for _ in 0..2 {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 1200.))), ..Default::default() };
            let mut out = bar.ctx.run_ui(input, |ui| {
                super::panel(egui::Frame::NONE, crate::mobile::phone(ui.ctx())).show(ui, |ui| {
                    let (mut draft, mut b, mut c, mut d, mut e, mut f) = (String::new(), crate::attach::Acts::default(), false, Vec::new(), None, None);
                    super::show(ui, super::THREAD, &mut draft, super::Mode::Send, None, &mut b, &mut c, &mut d, &mut e, None, &mut f, &[], &mut Vec::new(), None, &matrix_desktop::LIGHT);
                });
            });
            out.textures_delta.clear();
        }
        assert!(tray(&bar).open(), "the thread bar does not touch the room's Tray");
        super::insert_emoji(&bar.ctx, thread_id, &mut draft, "x");
        assert!(bar.ctx.memory(|m| m.has_focus(thread_id)), "with the room's panel open the thread field still gets the focus");
        bar.frame(vec![]);
        assert!(!tray(&bar).open(), "back on the room bar: the panel is closed, not left open from before");
        crate::mobile::FORCE_TOUCH.set(false);
    }

    /// The room bar on a phone with a given keyboard height (also in the safe area, as on a device) and the events of one frame.
    fn phone_frame(bar: &Bar, draft: &mut String, kb: f32, events: Vec<eframe::egui::Event>) -> Option<eframe::egui::Rect> {
        phone_step(bar, draft, kb, false, events).0
    }

    /// One frame as the app lays it out (the root ui cut to the safe area, which the keyboard's height is part of), the keyboard height
    /// `moving` or not. Returns the search field's rect when the panel is drawn, and the message field's y in the last pass.
    fn phone_step(bar: &Bar, draft: &mut String, kb: f32, moving: bool, events: Vec<eframe::egui::Event>) -> (Option<eframe::egui::Rect>, f32) {
        let (field, y, _) = phone_paint(bar, draft, kb, moving, events);
        (field, y)
    }

    /// `phone_step` plus how many shapes are painted below the message field inside the keyboard's place (under the layout's edge).
    fn phone_paint(bar: &Bar, draft: &mut String, kb: f32, moving: bool, events: Vec<eframe::egui::Event>) -> (Option<eframe::egui::Rect>, f32, usize) {
        use eframe::egui;
        crate::mobile::set_keyboard(kb);
        crate::mobile::set_keyboard_moving(moving);
        let insets = egui::SafeAreaInsets(egui::epaint::MarginF32 { top: 59., bottom: if kb > 0. { kb } else { 34. }, ..Default::default() });
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 900.))), safe_area_insets: Some(insets), events, ..Default::default() };
        let mut out = bar.ctx.run_ui(input, |ui| { let mut ui = crate::mobile::safe_ui(ui, egui::Color32::BLACK); super::panel(egui::Frame::NONE, crate::mobile::phone(ui.ctx())).show(&mut ui, |ui| {
            let (mut b, mut c, mut d, mut e, mut f) = (crate::attach::Acts::default(), false, Vec::new(), None, None);
            let (mut panel, avatars) = (crate::stickers::Panel::default(), crate::avatar::Avatars::new());
            super::show(ui, "", draft, super::Mode::Send, None, &mut b, &mut c, &mut d, &mut e, None, &mut f, &[], &mut Vec::new(), Some((&mut panel, &avatars)), &matrix_desktop::LIGHT);
        }); });
        out.textures_delta.clear();
        crate::mobile::set_keyboard_moving(false);
        // The whole tree of the last pass (`read_response` would still give the discarded one). The message field is the multiline input,
        // the picker's search field the only other.
        let nodes: Vec<_> = out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes).filter_map(|(_, n)| Some((format!("{:?}", n.role()), n.bounds()?))).collect();
        let field = nodes.iter().find(|(r, _)| r == "TextInput").map(|(_, b)| egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32)));
        let y = nodes.iter().find(|(r, _)| r == "MultilineTextInput").map(|(_, b)| ((b.y0 + b.y1) / 2.) as f32).expect("the message field");
        let edge = 900. - if kb > 0. { kb } else { 34. };
        let zone = out.shapes.iter().filter(|c| { let r = c.shape.visual_bounding_rect().intersect(c.clip_rect); r.is_positive() && r.height() < 800. && r.center().y > edge && r.center().y > y + 30. }).count();
        (field, y, zone)
    }

    /// Panel open, a tap on «Search», the search keyboard (340) up. Returns the bar, its draft and the field's id.
    fn searching() -> (Bar, String, eframe::egui::Id) {
        use eframe::egui::{self, Event, Modifiers, PointerButton};
        let bar = Bar::sized(436., 900., "");
        let mut draft = String::new();
        let tap = |bar: &Bar, draft: &mut String, kb: f32, pos: egui::Pos2| {
            let b = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            for ev in [vec![Event::PointerMoved(pos)], vec![b(true)], vec![b(false)], vec![]] { phone_frame(bar, draft, kb, ev); }
        };
        for _ in 0..6 { phone_frame(&bar, &mut draft, 0., vec![]); }
        tap(&bar, &mut draft, 0., bar.center("composer-emoji-button"));
        let mut field = None;
        for _ in 0..4 { field = phone_frame(&bar, &mut draft, 0., vec![]); }
        tap(&bar, &mut draft, 0., field.expect("the picker's search field was drawn").center());
        assert!(!tray(&bar).compact(), "no keyboard yet: the panel is not reduced");
        for _ in 0..6 { phone_frame(&bar, &mut draft, 340., vec![]); }
        let search = bar.ctx.data(|d| d.get_temp::<egui::Id>(egui::Id::new(super::SEARCH_ID))).expect("the search field has the focus");
        assert!(tray(&bar).search() && tray(&bar).compact() && bar.ctx.memory(|m| m.has_focus(search)));
        (bar, draft, search)
    }

    #[test]
    fn tapping_the_message_field_while_searching_leaves_the_message_keyboard_and_no_panel() {
        use eframe::egui::{Event, Modifiers, PointerButton};
        let _one = crate::mobile::KEYBOARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        crate::mobile::FORCE_TOUCH.set(true);
        let (bar, mut draft, _) = searching();
        let pos = bar.center("composer-text");
        let b = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        for ev in [vec![Event::PointerMoved(pos)], vec![b(true)], vec![b(false)], vec![]] { phone_frame(&bar, &mut draft, 340., ev); }
        for _ in 0..10 { phone_frame(&bar, &mut draft, 340., vec![]); }
        assert!(bar.ctx.memory(|m| m.has_focus(eframe::egui::Id::new("composer-text"))), "the message field has the focus");
        assert!(!tray(&bar).open() && !tray(&bar).search(), "the panel gave way: never open with the message keyboard up");
        for _ in 0..6 { phone_frame(&bar, &mut draft, 0., vec![]); }
        assert!(!tray(&bar).open(), "the panel does not come back when the keyboard goes");
        crate::mobile::set_keyboard(0.);
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn the_system_closing_the_search_keyboard_closes_the_search_and_one_back_closes_the_panel() {
        let _one = crate::mobile::KEYBOARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        crate::mobile::FORCE_TOUCH.set(true);
        let (bar, mut draft, search) = searching();
        for _ in 0..6 { phone_frame(&bar, &mut draft, 0., vec![]); } // the keyboard goes, egui keeps the focus
        assert!(tray(&bar).open() && !tray(&bar).search(), "full panel, search closed");
        assert!(!bar.ctx.memory(|m| m.has_focus(search)), "the field let go of the focus");
        { // a second tap on the search field behaves like the first: focus kept while the keyboard comes, then the compact panel
            use eframe::egui::{Event, Modifiers, PointerButton};
            let field = phone_frame(&bar, &mut draft, 0., vec![]).expect("the search field is drawn in the full panel");
            let pos = field.center();
            let b = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            for ev in [vec![Event::PointerMoved(pos)], vec![b(true)], vec![b(false)], vec![]] { phone_frame(&bar, &mut draft, 0., ev); }
            for _ in 0..4 { phone_frame(&bar, &mut draft, 0., vec![]); }
            assert!(tray(&bar).search() && bar.ctx.memory(|m| m.has_focus(search)), "keyboard not up yet: search and focus held");
            for _ in 0..6 { phone_frame(&bar, &mut draft, 340., vec![]); }
            assert!(tray(&bar).open() && tray(&bar).search() && tray(&bar).compact(), "second search: compact panel, not closed");
            for _ in 0..6 { phone_frame(&bar, &mut draft, 0., vec![]); }
        }
        assert!(super::back_phone_panel(&bar.ctx));
        phone_frame(&bar, &mut draft, 0., vec![]);
        assert!(!tray(&bar).open(), "one Back closes the panel");
        assert!(!super::back_phone_panel(&bar.ctx), "the next Back is the app's");
        crate::mobile::set_keyboard(0.);
        crate::mobile::FORCE_TOUCH.set(false);
    }

    /// What the phone shows in each frame of a keyboard <-> emoji round trip as iOS reports it: the keyboard's end height at once (`rise` and
    /// `fall` frames, still moving), then the settled height. Returns (what, panel drawn, bar's y) per frame.
    fn ios_round_trip(back: f32) -> Vec<(&'static str, bool, f32)> {
        use eframe::egui::{self, Event, Modifiers, PointerButton};
        let bar = Bar::sized(436., 900., "");
        let mut draft = String::new();
        let mut seen = vec![];
        let mut step = |what: &'static str, kb: f32, moving: bool, ev: Vec<Event>| {
            let (field, y) = phone_step(&bar, &mut draft, kb, moving, ev);
            seen.push((what, field.is_some(), y));
        };
        let tap = |pos: egui::Pos2| {
            let b = move |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            [vec![Event::PointerMoved(pos)], vec![b(true)], vec![b(false)]]
        };
        for _ in 0..6 { step("up", 336., false, vec![]); }
        for ev in tap(bar.center("composer-emoji-button")) { step("tap", 336., false, ev); }
        for _ in 0..2 { step("tapped", 336., false, vec![]); }
        for _ in 0..2 { step("fall", 0., true, vec![]); }
        for _ in 0..3 { step("down", 0., false, vec![]); }
        for ev in tap(bar.center("composer-emoji-button")) { step("tap back", 0., false, ev); }
        for _ in 0..2 { step("asked", 0., false, vec![]); }
        for _ in 0..4 { step("rise", back, true, vec![]); }
        for _ in 0..3 { step("up again", back, false, vec![]); }
        seen
    }

    #[test]
    fn the_panel_stays_drawn_and_the_bar_does_not_move_while_the_ios_keyboard_comes_and_goes() {
        let _one = crate::mobile::KEYBOARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        crate::mobile::FORCE_TOUCH.set(true);
        for back in [336., 291.] {
            let seen = ios_round_trip(back);
            let rest = seen[5].2;
            let at = |what: &str| seen.iter().enumerate().filter(move |(_, s)| s.0 == what).map(|(i, _)| i).collect::<Vec<_>>();
            let (released, last_rise, first_back) = (at("tap")[2], *at("rise").last().unwrap(), at("up again")[0]);
            for (i, (what, drawn, y)) in seen.iter().enumerate().skip(5) {
                let moving_to_new = i >= first_back && back != 336.; // a shorter keyboard moves the bar once, when it has stopped
                assert!(*y == rest || moving_to_new, "frame {i} {what} (keyboard back at {back}): bar at {y}, was {rest}");
                assert_eq!(*drawn, (released..=last_rise).contains(&i), "frame {i} {what} (keyboard back at {back}): panel drawn?");
            }
            let end: Vec<f32> = seen[first_back..].iter().map(|s| s.2).collect();
            assert!(end.iter().all(|y| *y == end[0]), "bar settled in one step: {end:?}");
        }
        crate::mobile::set_keyboard(0.);
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn tapping_the_field_with_the_panel_open_keeps_the_panel_drawn_until_the_ios_keyboard_has_stopped() {
        let _one = crate::mobile::KEYBOARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        crate::mobile::FORCE_TOUCH.set(true);
        let bar = Bar::sized(436., 900., "");
        let mut draft = String::new();
        for _ in 0..6 { phone_step(&bar, &mut draft, 336., false, vec![]); }
        let pos = bar.center("composer-emoji-button");
        let b = |pressed| eframe::egui::Event::PointerButton { pos, button: eframe::egui::PointerButton::Primary, pressed, modifiers: eframe::egui::Modifiers::NONE };
        for ev in [vec![eframe::egui::Event::PointerMoved(pos)], vec![b(true)], vec![b(false)]] { phone_step(&bar, &mut draft, 336., false, ev); }
        for (kb, moving) in [(0., true), (0., true), (0., false), (0., false)] { phone_step(&bar, &mut draft, kb, moving, vec![]); }
        let (rest, _) = phone_step(&bar, &mut draft, 0., false, vec![]);
        assert!(rest.is_some() && tray(&bar).open(), "panel open, no keyboard");
        let y = phone_step(&bar, &mut draft, 0., false, vec![]).1;
        for i in 0..4 { // the field is tapped: the end height at once, the keyboard still rising
            let (field, now_y) = phone_step(&bar, &mut draft, 336., true, vec![]);
            assert!(field.is_some() && tray(&bar).shown(), "rising frame {i}: panel drawn");
            assert_eq!(now_y, y, "rising frame {i}: bar moved");
        }
        let (field, now_y) = phone_step(&bar, &mut draft, 336., false, vec![]);
        assert!(field.is_none() && !tray(&bar).shown() && now_y == y, "stopped: panel gone, bar where it was");
        crate::mobile::set_keyboard(0.);
        crate::mobile::FORCE_TOUCH.set(false);
    }

    /// The emoji button is tapped on a phone with the keyboard at `kb`, then `frames` of (height, moving).
    fn emoji_tap_then(bar: &Bar, draft: &mut String, kb: f32, frames: &[(f32, bool)]) {
        use eframe::egui::{Event, Modifiers, PointerButton};
        let pos = bar.center("composer-emoji-button");
        let b = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        for ev in [vec![Event::PointerMoved(pos)], vec![b(true)], vec![b(false)]] { phone_step(bar, draft, kb, false, ev); }
        for &(k, m) in frames { phone_step(bar, draft, k, m, vec![]); }
    }

    #[test]
    fn the_field_tapped_while_the_keyboard_goes_down_leaves_no_panel_behind_the_keyboard_and_the_next_emoji_tap_works() {
        let _one = crate::mobile::KEYBOARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        crate::mobile::FORCE_TOUCH.set(true);
        let bar = Bar::sized(436., 900., "");
        let mut draft = String::new();
        for _ in 0..6 { phone_step(&bar, &mut draft, 336., false, vec![]); }
        emoji_tap_then(&bar, &mut draft, 336., &[(336., false), (0., true), (0., true), (336., true), (336., true), (336., false), (336., false)]);
        assert!(!tray(&bar).open() && !tray(&bar).shown(), "keyboard up, no panel behind it");
        emoji_tap_then(&bar, &mut draft, 336., &[]);
        assert!(tray(&bar).open(), "the tap on Emoji opens the panel");
        crate::mobile::set_keyboard(0.);
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn a_settled_hardware_keyboard_bar_paints_nothing_below_the_layout() {
        let _one = crate::mobile::KEYBOARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        crate::mobile::FORCE_TOUCH.set(true);
        let bar = Bar::sized(436., 900., "");
        let mut draft = String::new();
        for _ in 0..6 { phone_step(&bar, &mut draft, 336., false, vec![]); }
        emoji_tap_then(&bar, &mut draft, 336., &[(55., true), (55., true), (55., false)]);
        let (field, _, zone) = phone_paint(&bar, &mut draft, 55., false, vec![]);
        assert!(tray(&bar).open() && field.is_some(), "the panel is open");
        assert_eq!(zone, 0, "nothing under the layout's edge: the panel is all inside the layout");
        crate::mobile::set_keyboard(0.);
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn the_search_keyboard_never_has_the_panel_drawn_under_the_layout() {
        let _one = crate::mobile::KEYBOARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        crate::mobile::FORCE_TOUCH.set(true);
        let (bar, mut draft, _) = searching();
        for moving in [true, false] {
            let (field, _, zone) = phone_paint(&bar, &mut draft, 340., moving, vec![]);
            assert!(field.is_some() && tray(&bar).compact(), "compact search panel");
            assert_eq!(zone, 0, "moving {moving}: the compact panel stays in the layout");
        }
        crate::mobile::set_keyboard(0.);
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn desktop_never_opens_the_phone_panel() {
        let _one = crate::mobile::KEYBOARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let bar = Bar::new(1280.);
        bar.click("composer-emoji-button");
        assert!(bar.drawer() && !tray(&bar).open(), "desktop: click opens the drawer, not the phone panel");
    }

    #[test]
    fn the_attach_popup_is_compact_anchored_above_the_paperclip_with_icons_on_phone_and_desktop() {
        let _turn = crate::gallery::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()); // the grid of another test would sit in the popup
        for (width, touch) in [(436., true), (436., false), (1280., false)] {
            crate::mobile::FORCE_TOUCH.set(touch);
            let bar = Bar::new(width);
            bar.click("composer-attach");
            for _ in 0..3 { bar.frame(vec![]); }
            assert!(!bar.small_popup());
            let want = menu_with_location(if width < 800. && !touch { &[Emoji, Sticker, Media, File, Location, Poll] } else { &[Media, File, Location, Poll] });
            assert_eq!(bar.menu_rows(), want);
            let (popup, clip, rows) = popup_geometry(&bar);
            let screen = eframe::egui::Rect::from_min_size(eframe::egui::Pos2::ZERO, eframe::egui::vec2(width, 1200.));
            assert!(screen.contains_rect(popup), "{popup:?} outside {screen:?} at {width}");
            assert!(popup.width() <= width * 0.7, "{} wide at {width}", popup.width());
            assert!(popup.bottom() <= clip.top() + 1., "{popup:?} not above {clip:?}");
            assert!(popup.right() >= clip.center().x && popup.left() <= clip.center().x, "{popup:?} not anchored to {clip:?}");
            if touch { assert!(rows.iter().all(|(_, rect)| rect.height() >= 44.), "{rows:?}"); }
            crate::mobile::FORCE_TOUCH.set(false);
        }
    }

    /// Phone bar. Empty: plain attach icon, the pill with the text and the one emoji button inside, plain mic; nothing round.
    /// With text: no attach nor mic, the pill spans the bar and holds emoji and the round send on its last row; the text wraps before them.
    #[test]
    fn phone_bar_is_attach_then_pill_with_the_emoji_button_inside_then_mic_or_send() {
        use eframe::egui::{self, Shape};
        crate::mobile::FORCE_TOUCH.set(true);
        let long = "parola ".repeat(60);
        for (width, zoom) in [(320., 1.), (436., 1.), (436., 1.5)] {
            let mut heights = vec![];
            for text in ["", "ciao", "a\nb\nc", &"x\n".repeat(40), &"x\n".repeat(80), &long] {
                let ctx = crate::icons::test_context();
                ctx.set_zoom_factor(zoom);
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 900.))), ..Default::default() };
                let mut shapes = vec![];
                for _ in 0..4 {
                    let mut out = ctx.run_ui(input.clone(), |ui| {
                        let r = super::panel(egui::Frame::NONE, crate::mobile::phone(ui.ctx())).show(ui, |ui| {
                            let (mut draft, mut b, mut c, mut d, mut e, mut f) = (text.to_owned(), crate::attach::Acts::default(), false, Vec::new(), None, None);
                            super::show(ui, "", &mut draft, super::Mode::Send, None, &mut b, &mut c, &mut d, &mut e, None, &mut f, &[], &mut Vec::new(), None, &matrix_desktop::LIGHT);
                        });
                        heights.push(r.response.rect.height());
                    });
                    out.textures_delta.clear();
                    shapes = out.shapes;
                }
                let msg = format!("width {width} zoom {zoom} text {:?}", &text[..text.len().min(8)]);
                let live = |id: &str| ctx.read_response(egui::Id::new(id)).filter(|r| r.sense.senses_click()).map(|r| r.rect);
                let r = |id: &str| live(id).unwrap_or_else(|| panic!("{id} missing or inert {msg}"));
                let pill = shapes.iter().find_map(|s| match &s.shape { Shape::Rect(r) if r.corner_radius.nw >= 20 => Some(r.rect), _ => None }).unwrap_or_else(|| panic!("no pill {msg}"));
                let discs: Vec<_> = shapes.iter().filter_map(|s| match &s.shape { Shape::Circle(c) => Some(egui::Rect::from_center_size(c.center, egui::Vec2::splat(2. * c.radius))), _ => None }).collect();
                let (field, emoji) = (r("composer-text"), r("composer-emoji-button"));
                let last = r(if text.is_empty() { "composer-voice" } else { "composer-send" });
                assert!(field.left() >= pill.left() && field.right() <= emoji.left() + 1. && field.width() >= 80., "the text stops before the buttons {msg}");
                assert!(pill.contains_rect(emoji) && emoji.right() <= last.left() + 0.5 && last.right() <= width, "emoji inside the pill, before mic/send {msg}");
                assert!(emoji.bottom() == last.bottom() && last.bottom() == pill.bottom() && pill.bottom() <= 900., "buttons on the pill's last row {msg}: emoji={emoji:?} last={last:?} pill={pill:?}");
                assert!([emoji, last].iter().all(|b| b.width() >= 44. && b.height() >= 44.), "44 pt targets {msg}");
                if text.is_empty() {
                    let attach = r("composer-attach");
                    assert!(attach.left() >= 0. && attach.right() <= pill.left() && pill.right() <= last.left(), "attach | pill | mic {msg}");
                    assert!(attach.bottom() == last.bottom() && attach.width() >= 44. && attach.height() >= 44., "attach on the same row, 44 pt {msg}");
                    assert!(discs.is_empty(), "no round buttons while empty {msg}");
                } else {
                    assert!(live("composer-attach").is_none() && live("composer-voice").is_none(), "no attach nor mic with text {msg}");
                    assert!(pill.left() <= super::PHONE_EDGE + 0.5 && pill.right() >= width - super::PHONE_EDGE - 0.5 && pill.contains_rect(last), "the pill spans the bar and holds send {msg}");
                    assert!(discs.len() == 1 && last.contains_rect(discs[0]) && discs[0].width() < last.width(), "send is the one round button, inside the pill {msg}");
                    let ink = shapes.iter().find_map(|s| match &s.shape { Shape::Text(t) if t.galley.text() == text => Some(t.pos.x + t.galley.rect.right()), _ => None }).unwrap_or_else(|| panic!("text not painted {msg}"));
                    assert!(ink <= emoji.left() + 1., "the text does not run under the buttons: {ink} {msg}");
                }
            }
            let h = |text: usize| heights[text * 4 + 3];
            let row = (h(2) - h(0)) / 2.;
            assert!(row > 0. && h(1) == h(0) && h(4) == h(3) && h(5) > h(1), "{heights:?}");
            assert!(((h(3) - h(0)) / row - 4.).abs() < 0.5, "grows to five rows, then scrolls: {heights:?}");
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    /// Height of the composer bar after laying it out in a window `width` wide, reusing `ctx` so panel memory carries over.
    fn bar_height(ctx: &eframe::egui::Context, width: f32) -> f32 {
        bar_height_with(ctx, width, "")
    }

    fn bar_height_with(ctx: &eframe::egui::Context, width: f32, text: &str) -> f32 {
        use eframe::egui;
        let mut h = 0.;
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 600.))), ..Default::default() };
        for _ in 0..4 {
            let mut out = ctx.run_ui(input.clone(), |ui| {
                let r = super::panel(egui::Frame::NONE, crate::mobile::phone(ui.ctx())).show(ui, |ui| {
                    let (mut draft, mut b, mut c, mut d, mut e, mut f) = (text.to_owned(), crate::attach::Acts::default(), false, Vec::new(), None, None);
                    super::show(ui, "", &mut draft, super::Mode::Send, None, &mut b, &mut c, &mut d, &mut e, None, &mut f, &[], &mut Vec::new(), None, &matrix_desktop::LIGHT);
                });
                h = r.response.rect.height();
            });
            out.textures_delta.clear();
        }
        h
    }

    #[test]
    fn composer_height_returns_to_one_row_after_a_narrow_window() {
        let ctx = crate::icons::test_context();
        let wide = bar_height(&ctx, 900.);
        assert!(wide <= 44., "single row bar too tall: {wide}");
        bar_height(&ctx, 120.);
        assert_eq!(bar_height(&ctx, 900.), wide);
    }

    #[test]
    fn composer_grows_with_newlines_up_to_a_cap_then_shrinks_back() {
        let h = |text: &str| bar_height_with(&crate::icons::test_context(), 900., text);
        let (one, three, many, more) = (h(""), h("a\nb\nc"), h(&"x\n".repeat(40)), h(&"x\n".repeat(80)));
        assert!(three > one && many > three, "{one} {three} {many} {more}");
        assert_eq!(many, more, "capped, scrolls inside");
        // Back to one row on the same context (no remembered height).
        let ctx = crate::icons::test_context();
        bar_height_with(&ctx, 900., "a\nb\nc");
        assert_eq!(bar_height(&ctx, 900.), one);
    }

    /// Runs the composer for a few frames with the text box focused; `events` go in the last frame. Returns (sent, draft, hint-text centre y, icon centre y, panel right, mic right).
    fn run(text: &str, events: Vec<eframe::egui::Event>) -> (Option<String>, String, f32, f32, f32, f32, f32, f32) {
        use eframe::egui;
        let ctx = crate::icons::test_context();
        let mut draft = text.to_owned();
        let (mut sent, mut hint_y, mut panel_right, mut panel_bottom) = (None, 0., 0., 0.);
        for frame in 0..5 {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 600.))), events: if frame == 4 { events.clone() } else { vec![] }, ..Default::default() };
            if frame == 3 {
                ctx.memory_mut(|m| m.request_focus(egui::Id::new("composer-text")));
            }
            let mut out = ctx.run_ui(input, |ui| {
                let r = super::panel(egui::Frame::NONE, crate::mobile::phone(ui.ctx())).show(ui, |ui| {
                    let (mut b, mut c, mut d, mut e, mut f) = (crate::attach::Acts::default(), false, Vec::new(), None, None);
                    sent = super::show(ui, "", &mut draft, super::Mode::Send, None, &mut b, &mut c, &mut d, &mut e, None, &mut f, &[], &mut Vec::new(), None, &matrix_desktop::LIGHT);
                });
                panel_right = r.response.rect.right();
                panel_bottom = r.response.rect.bottom();
            });
            out.textures_delta.clear();
            for s in &out.shapes {
                if let egui::epaint::Shape::Text(t) = &s.shape {
                    if t.galley.text() == matrix_desktop::i18n::t("Write a message") {
                        hint_y = (t.pos + t.galley.rect.center().to_vec2()).y;
                    }
                }
            }
        }
                let mic = ctx.read_response(egui::Id::new("composer-voice")).or_else(|| ctx.read_response(egui::Id::new("composer-send"))).unwrap().rect;
        (sent, draft, hint_y, mic.center().y, panel_right, mic.right(), panel_bottom, mic.bottom())
    }

    fn enter(shift: bool) -> Vec<eframe::egui::Event> {
        let modifiers = eframe::egui::Modifiers { shift, ..Default::default() };
        vec![eframe::egui::Event::Key { key: eframe::egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers }]
    }

    #[test]
    fn shift_enter_adds_a_line_and_plain_enter_sends() {
        let (sent, draft, ..) = run("ab", enter(true));
        assert_eq!((sent, draft.as_str()), (None, "ab\n"));
        let (sent, ..) = run("ab", enter(false));
        assert_eq!(sent.as_deref(), Some("ab"));
    }

    #[test]
    fn on_touch_enter_adds_a_line_and_never_sends() {
        crate::mobile::FORCE_TOUCH.set(true);
        let (sent, draft, ..) = run("ab", enter(false));
        crate::mobile::FORCE_TOUCH.set(false);
        assert_eq!((sent, draft.as_str()), (None, "ab\n"));
    }

    #[test]
    fn on_touch_a_hardware_enter_sends_and_hardware_shift_enter_adds_a_line() {
        let hw = |shift| { let mut e = enter(shift); if let Some(eframe::egui::Event::Key { physical_key, .. }) = e.first_mut() { *physical_key = Some(eframe::egui::Key::Enter); } e };
        crate::mobile::FORCE_TOUCH.set(true);
        let (sent, ..) = run("ab", hw(false));
        let (none, draft, ..) = run("ab", hw(true));
        crate::mobile::FORCE_TOUCH.set(false);
        assert_eq!(sent.as_deref(), Some("ab"));
        assert_eq!((none, draft.as_str()), (None, "ab\n"));
    }

    /// What egui gets for the iOS virtual Return once translated (press + release, `physical_key` None, no Text, no Ime): two taps make two lines and nothing is sent.
    #[test]
    fn on_touch_two_virtual_returns_make_two_lines_and_never_send() {
        use eframe::egui::{Event, Key, Modifiers};
        let tap = |pressed| Event::Key { key: Key::Enter, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
        crate::mobile::FORCE_TOUCH.set(true);
        let one = run("ab", vec![tap(true), tap(false)]);
        let two = run("ab", vec![tap(true), tap(false), tap(true), tap(false)]);
        crate::mobile::FORCE_TOUCH.set(false);
        assert_eq!((one.0, one.1.as_str()), (None, "ab\n"));
        assert_eq!((two.0, two.1.matches('\n').count()), (None, 2), "{:?}", two.1);
    }

    /// Android: the on-screen Return reaches the composer as `soft_key_events` builds it, and with touch active it adds a line instead of sending.
    #[test]
    fn on_touch_the_soft_keyboard_return_adds_a_line_and_never_sends() {
        let events = crate::soft_key_events(matrix_desktop::soft_keyboard::Key::Enter).to_vec();
        crate::mobile::FORCE_TOUCH.set(true);
        let (sent, draft, ..) = run("ab", events);
        crate::mobile::FORCE_TOUCH.set(false);
        assert_eq!((sent, draft.as_str()), (None, "ab\n"));
    }

    #[test]
    fn single_row_text_and_icons_share_a_centre_line_with_a_small_right_margin() {
        let (_, _, text_y, icon_y, panel_right, mic_right, panel_bottom, mic_bottom) = run("", vec![]);
        assert!((text_y - icon_y).abs() <= 1., "text {text_y} icons {icon_y}");
        assert!((6. ..=16.).contains(&(panel_right - mic_right)), "right gap {}", panel_right - mic_right);
        let (_, _, _, _, _, _, tall_bottom, tall_icon_bottom) = run("a\nb\nc", vec![]);
        assert!((panel_bottom - mic_bottom - (tall_bottom - tall_icon_bottom)).abs() <= 1., "multiline icons must stay at the bottom");
    }

    /// The thread bar is the room bar: microphone in the last slot while empty, send in the same slot with text, emoji and attach where they were.
    #[test]
    fn thread_bar_swaps_microphone_and_send_in_one_slot_like_the_room_bar() {
        use eframe::egui;
        let rects = |text: &str| {
            let ctx = crate::icons::test_context();
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320., 600.))), predicted_dt: 1., ..Default::default() };
            for _ in 0..4 {
                let mut out = ctx.run_ui(input.clone(), |ui| {
                    let (mut draft, mut b, mut c, mut d, mut e, mut f) = (text.to_owned(), crate::attach::Acts::default(), false, Vec::new(), None, None);
                    super::show(ui, super::THREAD, &mut draft, super::Mode::Send, None, &mut b, &mut c, &mut d, &mut e, None, &mut f, &[], &mut Vec::new(), None, &matrix_desktop::LIGHT);
                });
                out.textures_delta.clear();
            }
            let r = |id: &str| ctx.read_response(egui::Id::new(id)).map(|r| (r.rect, r.sense.senses_click()));
            (r("composer-attach-thread"), r("composer-voice-thread"), r("composer-send-thread"))
        };
        let (attach, voice, send) = rects("");
        let (attach2, voice2, send2) = rects("ciao");
        assert_eq!(attach.unwrap().0, attach2.unwrap().0, "attach does not move");
        let (mic, plane) = (voice.unwrap(), send2.unwrap());
        assert!(mic.1 && plane.1, "microphone clickable when empty, send with text");
        assert_eq!(mic.0, plane.0, "one slot for both");
        assert!(send.is_none_or(|s| !s.1) && voice2.is_none_or(|v| !v.1), "the faded one is inert");
        assert!(320. - mic.0.right() <= 16., "no empty slot at the right edge");
    }

    /// Telegram layout at every width and text scale: the field takes the remaining width, attach and mic/send sit right on the field's last row, nothing leaves the panel.
    #[test]
    fn field_takes_the_remaining_width_with_attach_and_send_anchored_right_at_every_scale() {
        use eframe::egui;
        for (width, zoom) in [(240., 1.5), (390., 1.), (436., 1.5), (900., 1.)] {
            for text in ["", "a\nb\nc\nd"] {
                let ctx = crate::icons::test_context();
                ctx.set_zoom_factor(zoom);
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 600.))), ..Default::default() };
                for _ in 0..4 {
                    let mut out = ctx.run_ui(input.clone(), |ui| {
                        super::panel(egui::Frame::NONE, crate::mobile::phone(ui.ctx())).show(ui, |ui| {
                            let (mut draft, mut b, mut c, mut d, mut e, mut f) = (text.to_owned(), crate::attach::Acts::default(), false, Vec::new(), None, None);
                            super::show(ui, "", &mut draft, super::Mode::Send, None, &mut b, &mut c, &mut d, &mut e, None, &mut f, &[], &mut Vec::new(), None, &matrix_desktop::LIGHT);
                        });
                    });
                    out.textures_delta.clear();
                }
                let r = |id: &str| ctx.read_response(egui::Id::new(id)).unwrap_or_else(|| panic!("{id} missing")).rect;
                let (field, attach) = (r("composer-text"), r("composer-attach"));
                let mic = ctx.read_response(egui::Id::new("composer-voice")).or_else(|| ctx.read_response(egui::Id::new("composer-send"))).unwrap().rect;
                let slot = crate::metrics::button();
                let ctx_msg = format!("width {width} zoom {zoom} text {text:?}");
                assert!(field.width() >= 0.4 * width, "field too narrow: {} {ctx_msg}", field.width());
                assert!(field.right() <= attach.left() + 1., "field overlaps attach {ctx_msg}");
                assert!(attach.right() <= mic.left() + 1. && mic.right() <= width, "buttons leave the panel {ctx_msg}");
                assert!((mic.left() - attach.right()).abs() <= 8. && attach.size() == mic.size() && attach.bottom() == mic.bottom(), "buttons are one uniform row {ctx_msg}");
                let below = mic.bottom() - field.bottom(); // the field has its vertical padding outside its rect
                assert!((0. ..=slot / 2. + 1.).contains(&below), "buttons stay on the field's last row: {below} {ctx_msg}");
            }
        }
    }

    #[test]
    fn pasted_image_is_a_png_with_unpremultiplied_alpha() {
        let image = eframe::egui::ColorImage::from_rgba_unmultiplied([1, 1], &[200, 100, 50, 128]);
        let png = matrix_desktop::composer_image::prepare(&image, 25 << 20).unwrap();
        let decoded = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (1, 1));
        assert_eq!(decoded.as_raw()[3], 128);
        assert!((decoded.as_raw()[0] as i16 - 200).abs() <= 1);
    }

    #[test]
    fn emoji_replaces_selection_and_advances_cursor_by_chars() {
        use eframe::egui::{self, text::{CCursor, CCursorRange}};
        let ctx = crate::icons::test_context();
        let id = egui::Id::new("composer-text");
        let mut state = egui::text_edit::TextEditState::default();
        state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(3), CCursor::new(1))));
        state.store(&ctx, id);
        let mut text = "èabc".to_owned();
        super::insert_emoji(&ctx, id, &mut text, "👩‍💻");
        assert_eq!(text, "è👩‍💻c");
        let range = egui::TextEdit::load_state(&ctx, id).unwrap().cursor.char_range().unwrap();
        assert_eq!(usize::from(range.primary.index), 4);
        assert_eq!(usize::from(range.secondary.index), 4);
        super::insert_emoji(&ctx, id, &mut text, "❤️");
        assert_eq!(text, "è👩‍💻❤️c");
        let range = egui::TextEdit::load_state(&ctx, id).unwrap().cursor.char_range().unwrap();
        assert_eq!(usize::from(range.primary.index), 6);
    }

    #[test]
    fn wraps_selection_and_empty_cursor_by_chars() {
        let mut t = "è ciao mondo".to_owned();
        assert_eq!(wrap(&mut t, 2, 6, "**"), (4, 8));
        assert_eq!(t, "è **ciao** mondo");
        let mut t = "ab".to_owned();
        assert_eq!(wrap(&mut t, 1, 1, "`"), (2, 2));
        assert_eq!(t, "a``b");
    }
}

/// A composer icon button in `rect` at opacity `alpha`; clickable only when `active`. The send icon takes the link colour.
fn icon_at(ui: &mut egui::Ui, rect: egui::Rect, id: &str, icon: Icon, alpha: f32, active: bool, label: &str) -> egui::Response {
    let color = id.starts_with("composer-send").then(|| ui.visuals().hyperlink_color);
    let resp = crate::icons::button_at(ui, rect, egui::Id::new(id), icon, id.starts_with("composer-send"), crate::metrics::get().icon, label, color, active, alpha);
    if active && !crate::mobile::touch() { resp.on_hover_text(label) } else { resp }
}

#[cfg(not(feature = "stt-whisper"))]
fn translate_button(_: &mut egui::Ui, _: egui::Rect, _: &str, _: &Translate) {}

#[cfg(feature = "stt-whisper")]
/// «Translate»: the languages, the room's last one first; after a translation also the way back.
fn translate_button(ui: &mut egui::Ui, rect: egui::Rect, id: &str, state: &Translate) {
    let button = icon_at(ui, rect, id, Icon::Globe, 1., true, i18n::t("Translate"));
    let mut act = None;
    egui::Popup::menu(&button).show(|ui| {
        crate::list::menu_style(ui);
        if state.translated && ui.button(i18n::t("Show original")).clicked() { act = Some(TranslateAct::Original); }
        let codes = state.last.into_iter().chain(matrix_engine::transcribe::served_languages().into_iter().filter(|c| Some(*c) != state.last));
        for code in codes {
            if ui.button(crate::transcription::language_name(code)).clicked() { act = Some(TranslateAct::To(code)); }
        }
    });
    if let Some(act) = act {
        ui.data_mut(|d| d.insert_temp(egui::Id::new(TRANSLATE_ACT), act));
    }
}

/// A phone button inside the pill, in `rect`: `disc` is (fill, ink) of the send disc, none for the emoji icon; a press darkens it. Clickable only when `active`.
fn round_at(ui: &mut egui::Ui, rect: egui::Rect, id: &str, icon: Icon, disc: Option<(egui::Color32, egui::Color32)>, alpha: f32, active: bool, label: &str) -> egui::Response {
    let resp = ui.interact(rect, egui::Id::new(id), if active { egui::Sense::click() } else { egui::Sense::hover() });
    let (c, r) = (rect.center(), if disc.is_some() { PHONE_SEND } else { rect.width() } / 2.);
    let ink = disc.map_or(ui.visuals().widgets.inactive.fg_stroke.color, |d| d.1);
    if let Some((fill, _)) = disc {
        ui.painter().circle_filled(c, r, fill.gamma_multiply(alpha));
    }
    if active && (resp.is_pointer_button_down_on() || resp.hovered()) {
        ui.painter().circle_filled(c, r, ink.gamma_multiply(0.12 * alpha));
    }
    if resp.has_focus() {
        ui.painter().circle_stroke(c, r - 1., ui.visuals().selection.stroke);
    }
    crate::icons::paint(ui.painter(), c, icon, icon == Icon::PaperPlaneRight, crate::metrics::get().icon, ink.gamma_multiply(alpha));
    if active {
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    }
    resp
}
