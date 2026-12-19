//! «Layout boxes» overlay of the debug mode: a thin coloured line round the rectangle of bubbles, media, reaction rows,
//! the composer and panels. Painted on the debug layer, never allocated: it takes no room and no clicks.
use eframe::egui::{self, Color32, Rect};

fn flag() -> egui::Id {
    egui::Id::new("layout-boxes")
}

/// Set by the app at the start of each frame: debug mode and its «Layout boxes» switch are both on.
pub fn set(ctx: &egui::Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(flag(), on));
}

#[derive(Clone, Copy)]
pub enum Kind {
    Bubble,
    Media,
    Reactions,
    Composer,
    Panel,
}

impl Kind {
    fn color(self) -> Color32 {
        match self {
            Kind::Bubble => Color32::from_rgb(255, 64, 64),
            Kind::Media => Color32::from_rgb(64, 200, 64),
            Kind::Reactions => Color32::from_rgb(255, 160, 0),
            Kind::Composer => Color32::from_rgb(64, 160, 255),
            Kind::Panel => Color32::from_rgb(220, 64, 255),
        }
    }
}

/// The outline of `rect` (a bubble also gets its width × height in pt); nothing at all while the switch is off.
pub fn mark(ui: &egui::Ui, rect: Rect, kind: Kind) {
    if !ui.ctx().data(|d| d.get_temp::<bool>(flag())).unwrap_or(false) || !rect.is_positive() {
        return;
    }
    let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Debug, flag())).with_clip_rect(ui.clip_rect());
    p.rect_stroke(rect, 0., egui::Stroke::new(1., kind.color()), egui::StrokeKind::Inside);
    if matches!(kind, Kind::Bubble) {
        let galley = p.layout_no_wrap(format!("{:.0}×{:.0} pt", rect.width(), rect.height()), egui::FontId::monospace(9.), Color32::WHITE);
        let at = rect.left_top() + egui::vec2(2., 1.);
        p.rect_filled(Rect::from_min_size(at, galley.size()), 0., Color32::from_black_alpha(200));
        p.galley(at, galley, Color32::WHITE);
    }
}

/// Runs `body` and outlines what it took in `ui`, from the cursor to the end of the width.
pub fn around<R>(ui: &mut egui::Ui, kind: Kind, body: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let (min, right) = (ui.cursor().min, ui.max_rect().right());
    let r = body(ui);
    mark(ui, Rect::from_min_max(min, egui::pos2(right.max(min.x), ui.cursor().top().max(min.y))), kind);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shapes(on: bool) -> (usize, Rect) {
        let ctx = crate::icons::test_context();
        let mut used = Rect::NOTHING;
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 200.))), ..Default::default() }, |ui| {
            set(&ui.ctx().clone(), on);
            ui.label("x");
            mark(ui, Rect::from_min_size(egui::pos2(10., 10.), egui::vec2(100., 50.)), Kind::Bubble);
            around(ui, Kind::Reactions, |ui| ui.label("y"));
            used = ui.min_rect();
        });
        out.textures_delta.clear();
        (out.shapes.len(), used)
    }

    #[test]
    fn off_paints_nothing_and_on_changes_no_layout() {
        let (off, used_off) = shapes(false);
        let (on, used_on) = shapes(true);
        assert!(on > off, "on {on} off {off}");
        assert_eq!(used_off, used_on);
    }

    #[test]
    fn the_bubble_label_carries_the_unit() {
        let ctx = crate::icons::test_context();
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 200.))), ..Default::default() }, |ui| {
            set(&ui.ctx().clone(), true);
            mark(ui, Rect::from_min_size(egui::pos2(10., 10.), egui::vec2(100., 50.)), Kind::Bubble);
        });
        out.textures_delta.clear();
        let found = out.shapes.iter().any(|c| matches!(&c.shape, egui::Shape::Text(t) if t.galley.text() == "100×50 pt"));
        assert!(found);
    }
}
