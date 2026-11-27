//! «About Gnobbi» page, opened from the settings: app icon, name, version, build line, copyright, site link, licence.
//! Only the look: the caller gives the values and opens the link.
use crate::list::rgb;
use eframe::egui::{self, RichText, Vec2};
use matrix_desktop::{DesignTokens, IconChoice, i18n};

/// What the page shows, as it is; an empty value drops its line.
pub struct Info<'a> {
    pub icon: IconChoice,
    pub version: &'a str,
    pub sha: &'a str,
    pub date: &'a str,
    pub copyright: &'a str,
    /// The link as written on screen («gnobbi.chat»); the address is the caller's.
    pub site: &'a str,
    pub license: &'a str,
}

/// What the user did on the page in this frame.
#[derive(Default)]
pub struct Out {
    pub closed: bool,
    pub back: bool,
    pub open_site: bool,
}

/// The page as a drawer beside the rail (`panel`), with «‹» back to the settings.
pub fn show(ctx: &egui::Context, panel: Option<egui::Rect>, shown: bool, info: &Info, t: &DesignTokens) -> Out {
    let (mut back, mut open_site) = (false, false);
    let closed = crate::rail::drawer_back(ctx, panel, "about-drawer", i18n::t_ctx("menu", "About Gnobbi"), shown, t, Some(&mut back), |ui, rect| {
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                egui::Frame::NONE.inner_margin(egui::Margin { left: 20, right: 20, top: 0, bottom: 20 }).show(ui, |ui| open_site = body(ui, info, t).clicked());
            });
        });
    });
    Out { closed, back, open_site }
}

/// The content alone, centred in the width it gets; the response is the site link's.
pub fn body(ui: &mut egui::Ui, info: &Info, t: &DesignTokens) -> egui::Response {
    let m = crate::metrics::get();
    let small = m.body - 1.; // as the settings section titles
    let id = egui::Id::new(format!("about-icon-{:?}", info.icon));
    let texture = ui.data(|d| d.get_temp::<egui::TextureHandle>(id)).or_else(|| {
        let image = crate::app_icon(info.icon)?;
        let texture = ui.ctx().load_texture(format!("about-icon-{:?}", info.icon), egui::ColorImage::from_rgba_unmultiplied([image.width as usize, image.height as usize], &image.rgba), Default::default());
        ui.data_mut(|d| d.insert_temp(id, texture.clone()));
        Some(texture)
    });
    let build = [info.sha, info.date].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
    ui.spacing_mut().item_spacing.y = 4.;
    ui.vertical_centered(|ui| {
        ui.add_space(20.);
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(96.), egui::Sense::hover());
        if let Some(texture) = &texture {
            egui::Image::new(texture).corner_radius(24).paint_at(ui, rect);
        }
        ui.add_space(12.);
        ui.label(RichText::new("Gnobbi").size(m.title * 1.5).strong().color(rgb(t.text)));
        for (text, size, color) in [(info.version, m.body, t.text), (build.as_str(), small, t.text), (info.copyright, small, t.secondary)] {
            if !text.is_empty() {
                ui.label(RichText::new(text).size(size).color(rgb(color)));
            }
        }
    });
    ui.add_space(8.);
    // The link: accent text in a target as tall as a settings row, lit the same way.
    let site = ui.vertical_centered(|ui| {
        let text = ui.painter().layout_no_wrap(info.site.to_owned(), egui::FontId::proportional(m.body), rgb(t.accent));
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(text.size().x + 32., crate::metrics::button() + 8.), egui::Sense::click());
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        crate::rail::lit(ui, &resp, rect, 8., t);
        ui.painter().galley(rect.center() - text.size() / 2., text, rgb(t.accent));
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, true, info.site));
        ui.add_space(4.);
        ui.label(RichText::new(info.license).size(small).color(rgb(t.secondary)));
        resp
    }).inner;
    site
}

/// Test hook, debug builds only: GNOBBI_EGUI_VIEW=about shows the page alone on the sign-in screen, with sample values.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    if matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").as_deref() != Ok("about") {
        return;
    }
    let content = ctx.content_rect();
    // No rail on the sign-in screen: an empty one at the window's start edge.
    let panel = crate::dir::flip(content, egui::Rect::from_min_size(content.min, Vec2::new(0., content.height())));
    show(ctx, Some(panel), true, &sample(), t);
}

#[cfg(any(debug_assertions, test))]
fn sample() -> Info<'static> {
    Info { icon: IconChoice::default(), version: "0.31.0", sha: "abc1234", date: "01/02/2026 03:04", copyright: "© 2026 Meskatech", site: "gnobbi.chat", license: "MIT OR Apache-2.0" }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{self, Event, Modifiers, PointerButton};

    /// Lays the page out in a `width` wide window, clicks the link; gives the link's rect and whether the click arrived.
    fn run(width: f32, touch: bool) -> (egui::Rect, bool, f32) {
        crate::mobile::FORCE_TOUCH.set(touch);
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let (mut link, mut clicked, mut bottom) = (egui::Rect::NOTHING, false, 0.);
        for step in 0..4 {
            let pos = link.center();
            let events = match step {
                2 => vec![Event::PointerMoved(pos), Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }],
                3 => vec![Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }],
                _ => vec![],
            };
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.))), events, ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| {
                let r = super::body(ui, &super::sample(), &matrix_desktop::LIGHT);
                (link, bottom) = (r.rect, ui.min_rect().bottom());
                clicked |= r.clicked();
            });
            output.textures_delta.clear();
        }
        crate::mobile::FORCE_TOUCH.set(false);
        (link, clicked, bottom)
    }

    #[test]
    fn the_link_is_a_44pt_target_on_a_phone_and_the_page_fits_both_widths() {
        let (link, clicked, bottom) = run(436., true);
        assert!(clicked);
        assert!(link.height() >= 44., "{link:?}");
        assert!(link.left() >= 0. && link.right() <= 436., "{link:?}");
        assert!(bottom < 800., "{bottom}");
        let (link, clicked, _) = run(1280., false);
        assert!(clicked);
        assert!(link.right() <= 1280., "{link:?}");
    }
}
