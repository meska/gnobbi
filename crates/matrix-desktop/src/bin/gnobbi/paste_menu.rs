//! Android: a long press on any text field offers «Paste». One call instead of a menu at every `TextEdit`,
//! so a new field has it too. iOS has the system edit menu; desktops have their shortcuts.
use eframe::egui;

/// Every frame.
pub fn show(ui: &mut egui::Ui) {
    let slot = egui::Id::new("paste-menu-field");
    let again = egui::Id::new("paste-menu-focus");
    // The tap on the button blurs the field after this ran: focus it again for the frame that brings the text.
    if let Some(id) = ui.data(|d| d.get_temp::<egui::Id>(again)) {
        ui.data_mut(|d| d.remove::<egui::Id>(again));
        ui.memory_mut(|m| m.request_focus(id));
    }
    // Not the focus: a finger that is still down has not focused the field yet. The field is kept: tapping the button blurs it.
    if let Some(id) = ui.ctx().interaction_snapshot(|i| i.long_touched)
        && egui::TextEdit::load_state(ui.ctx(), id).is_some()
    {
        ui.data_mut(|d| d.insert_temp(slot, id));
    }
    let Some(field) = ui.data(|d| d.get_temp::<egui::Id>(slot)) else { return };
    let Some(r) = ui.ctx().read_response(field) else { return };
    r.context_menu(|ui| {
        if ui.button(matrix_desktop::i18n::t_ctx("menu", "Paste")).clicked() {
            ui.data_mut(|d| d.insert_temp(again, field));
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            ui.close();
        }
    });
}

/// `ClipboardManager`'s text through `MainActivity.clipboardText`; None when it holds none.
#[cfg(target_os = "android")]
pub fn system_text() -> Option<String> {
    use jni::{jni_sig, jni_str, objects::JString};
    crate::pick::call_activity(|env, activity| {
        let text = env.call_method(activity, jni_str!("clipboardText"), jni_sig!("()Ljava/lang/String;"), &[])?.l()?;
        if text.is_null() {
            return Ok(None);
        }
        env.cast_local::<JString>(text)?.try_to_string(env).map(Some)
    })
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(ctx: &egui::Context, time: f64, events: Vec<egui::Event>, draft: &mut String) -> egui::FullOutput {
        let raw = egui::RawInput { time: Some(time), events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400., 800.))), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| {
            show(ui);
            ui.add(egui::TextEdit::multiline(draft).id(egui::Id::new("field")));
        });
        out.textures_delta.clear();
        out
    }

    fn finger(phase: egui::TouchPhase, pos: egui::Pos2) -> Vec<egui::Event> {
        let pressed = phase == egui::TouchPhase::Start;
        vec![
            egui::Event::Touch { device_id: egui::TouchDeviceId(0), id: egui::TouchId(0), phase, pos, force: None },
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() },
        ]
    }

    fn paste_label(out: &egui::FullOutput) -> Option<egui::Pos2> {
        out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == "Paste" => Some(t.pos + t.galley.size() / 2.),
            _ => None,
        })
    }

    #[test]
    fn a_long_press_on_a_text_field_offers_paste_and_the_button_requests_it() {
        let ctx = egui::Context::default();
        let mut draft = String::new();
        frame(&ctx, 0., vec![], &mut draft);
        let field = ctx.read_response(egui::Id::new("field")).unwrap().rect.center();
        frame(&ctx, 0.1, finger(egui::TouchPhase::Start, field), &mut draft);
        frame(&ctx, 2., vec![], &mut draft);
        frame(&ctx, 2.1, finger(egui::TouchPhase::End, field), &mut draft);
        frame(&ctx, 2.2, vec![egui::Event::PointerGone], &mut draft);
        let button = paste_label(&frame(&ctx, 2.3, vec![], &mut draft)).expect("the menu is open");
        frame(&ctx, 3., finger(egui::TouchPhase::Start, button), &mut draft);
        let out = frame(&ctx, 3.05, finger(egui::TouchPhase::End, button), &mut draft);
        let asked = out.viewport_output.values().any(|v| v.commands.contains(&egui::ViewportCommand::RequestPaste));
        assert!(asked, "no paste requested");
        // egui-winit answers the command with the clipboard's text in the next frame.
        frame(&ctx, 3.1, vec![egui::Event::Paste("da fuori".into())], &mut draft);
        assert_eq!(draft, "da fuori");
    }
}
