//! The one line that says which action failed, with its close (and «Retry») button.
use crate::session::Session;
use eframe::egui;
use matrix_desktop::{DesignTokens, i18n};

pub fn show(ui: &mut egui::Ui, session: &mut Session, t: &DesignTokens) {
    let Some(error) = session.room_error.clone() else { return };
    let retry = session.can_retry().then(|| i18n::t("Retry"));
    let margin = egui::Margin::symmetric(crate::metrics::PAGE_MARGIN, 4);
    egui::Frame::NONE.inner_margin(margin).show(ui, |ui| {
        let width = crate::metrics::button() + retry.map_or(0., |label| ui.spacing().item_spacing.x + crate::metrics::button_width(ui, label));
        crate::metrics::action_row(ui, egui::RichText::new(error).color(crate::rgb(t.error)), width, |ui| {
            if crate::icons::button(ui, crate::icons::Icon::X, false, i18n::t("Close")).clicked() { session.room_error = None; }
            if retry.is_some_and(|label| ui.button(label).clicked()) { session.retry_failed(); }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_keeps_the_margin_and_its_close_button_removes_it() {
        let root = std::env::temp_dir().join(format!("gnobbi-error-bar-{}", std::process::id()));
        let dirs = matrix_desktop::AppDirs { config: root.join("c"), data: root.join("d"), cache: root.join("k") };
        let mut s = Session::start(&dirs, root.join("s"), None).expect("offline session");
        s.room_error = Some("Could not mark as read".into());
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let mut frame = |s: &mut Session, events: Vec<egui::Event>| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 200.))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| show(ui, s, &matrix_desktop::NIGHT));
            out.textures_delta.clear();
            let nodes = out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes);
            nodes.filter_map(|(_, n)| {
                let b = n.bounds()?;
                Some((n.label().or(n.value())?.to_owned(), egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32))))
            }).collect::<Vec<_>>()
        };
        frame(&mut s, Vec::new());
        let nodes = frame(&mut s, Vec::new());
        let find = |name: &str| nodes.iter().find(|n| n.0 == name).unwrap_or_else(|| panic!("no «{name}»: {nodes:?}")).1;
        let (line, close) = (find("Could not mark as read"), find(matrix_desktop::i18n::t("Close")));
        assert!(line.left() >= f32::from(crate::metrics::PAGE_MARGIN) && close.left() >= line.right() && close.right() <= 436. - f32::from(crate::metrics::PAGE_MARGIN), "{line:?} {close:?}");
        let at = close.center();
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(&mut s, vec![egui::Event::PointerMoved(at)]);
        frame(&mut s, vec![button(true)]);
        frame(&mut s, vec![button(false)]);
        assert_eq!(s.room_error, None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
