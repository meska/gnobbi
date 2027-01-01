//! The card of a link preview, under the text of a message and inside its bubble: only the look.
//! The caller owns the data (already fetched) and the small picture, and opens the link when the returned response is clicked.
use crate::list::{clean_single_line, rgb};
use eframe::egui::{self, Color32, Rect, Sense, Vec2, pos2};
use matrix_desktop::DesignTokens;
use std::sync::Arc;

/// The accent bar at the start, the space around the text, the picture and the widest card.
const BAR: f32 = 3.;
const PAD: Vec2 = Vec2::new(10., 8.);
const THUMB: f32 = 56.;
const MAX_WIDTH: f32 = 360.;
const ROUND: u8 = 6;
/// Lines kept of the title and of the description; the rest ends with an ellipsis.
const TITLE_ROWS: usize = 2;
const TEXT_ROWS: usize = 3;
/// How much accent tints the card over the bubble: at rest, and under the pointer or a finger.
const TINT: f32 = 0.10;
const TINT_ON: f32 = 0.14;

/// What the card shows; an empty text or no picture leaves its place out.
pub struct Preview<'a> {
    pub title: &'a str,
    pub description: &'a str,
    pub image: Option<&'a egui::TextureHandle>,
}

struct Laid {
    size: Vec2,
    title: Option<Arc<egui::Galley>>,
    text: Option<Arc<egui::Galley>>,
}

fn lines(ui: &egui::Ui, text: &str, size: f32, color: Color32, width: f32, rows: usize, rtl: bool) -> Option<Arc<egui::Galley>> {
    let text = clean_single_line(text);
    if text.is_empty() {
        return None;
    }
    let mut job = egui::text::LayoutJob::simple(text, egui::FontId::proportional(size), color, width);
    job.wrap.max_rows = rows;
    job.sections[0].format.line_height = Some(size + 4.);
    job.halign = if rtl { egui::Align::RIGHT } else { egui::Align::LEFT };
    Some(ui.painter().layout_job(job))
}

/// Texts and size of the card in `avail` of width. A picture keeps the card as tall as itself; on touch the card is a full target.
fn lay(ui: &egui::Ui, p: &Preview, avail: f32, rtl: bool, t: &DesignTokens) -> Laid {
    let m = crate::metrics::get();
    let mut width = avail.min(MAX_WIDTH);
    let column = (width - BAR - 2. * PAD.x - if p.image.is_some() { THUMB + PAD.x } else { 0. }).max(40.);
    let title = lines(ui, p.title, m.body, rgb(t.text), column, TITLE_ROWS, rtl);
    let text = lines(ui, p.description, m.secondary + 1., rgb(t.secondary), column, TEXT_ROWS, rtl);
    if title.is_none() && text.is_none() && p.image.is_some() {
        width = width.min(BAR + 2. * PAD.x + THUMB); // a picture alone: the card is its frame
    }
    let high = |g: &Option<Arc<egui::Galley>>| g.as_ref().map_or(0., |g| g.size().y);
    let gap = if title.is_some() && text.is_some() { 2. } else { 0. };
    let content = (high(&title) + gap + high(&text)).max(if p.image.is_some() { THUMB } else { 0. });
    Laid { size: Vec2::new(width, (content + 2. * PAD.y).max(crate::mobile::target(0.))), title, text }
}

/// The card, as wide as `ui` lets it (360 at most). The whole card is the link: act on `clicked()`.
pub fn show(ui: &mut egui::Ui, p: &Preview, t: &DesignTokens) -> egui::Response {
    // The card follows what it says, as the bubble's text does.
    let rtl = crate::dir::content_rtl(if p.title.trim().is_empty() { p.description } else { p.title });
    let laid = lay(ui, p, ui.available_width(), rtl, t);
    let (rect, resp) = ui.allocate_exact_size(laid.size, Sense::click());
    let resp = crate::metrics::clickable(resp);
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let side = |x: f32| if rtl { rect.left() + rect.right() - x } else { x };
    let on = resp.is_pointer_button_down_on() || (resp.hovered() && crate::mobile::hover(ui.ctx()));
    let accent = rgb(t.accent);
    ui.painter().rect_filled(rect, ROUND, accent.gamma_multiply(if on { TINT_ON } else { TINT }));
    let bar = Rect::from_x_y_ranges(side(rect.left()).min(side(rect.left() + BAR))..=side(rect.left()).max(side(rect.left() + BAR)), rect.y_range());
    let round = egui::CornerRadius { nw: ROUND, sw: ROUND, ne: 0, se: 0 };
    ui.painter().rect_filled(bar, if rtl { egui::CornerRadius { nw: 0, sw: 0, ne: ROUND, se: ROUND } } else { round }, accent);
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, ROUND, ui.visuals().selection.stroke, egui::StrokeKind::Inside);
    }
    if let Some(tex) = p.image {
        let far = side(rect.right() - PAD.x);
        let r = Rect::from_min_size(pos2(far.min(side(rect.right() - PAD.x - THUMB)), rect.top() + PAD.y), Vec2::splat(THUMB));
        egui::Image::new(tex).uv(crate::media_cards::cover(tex.size_vec2(), r.size())).fit_to_exact_size(r.size()).corner_radius(ROUND).paint_at(ui, r);
    }
    // A galley aligned to the end hangs from its anchor: the text edge on either side.
    let edge = side(rect.left() + BAR + PAD.x);
    let both: f32 = [&laid.title, &laid.text].into_iter().flatten().map(|g| g.size().y).sum::<f32>() + if laid.title.is_some() && laid.text.is_some() { 2. } else { 0. };
    // With a picture the text starts at its top; alone it sits in the middle of the card.
    let mut y = if p.image.is_some() { rect.top() + PAD.y } else { rect.center().y - both / 2. };
    for (galley, ink) in [(&laid.title, t.text), (&laid.text, t.secondary)] {
        if let Some(g) = galley {
            ui.painter().galley(pos2(edge, y), g.clone(), rgb(ink));
            y += g.size().y + 2.;
        }
    }
    let spoken = [p.title, p.description].map(clean_single_line).into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(". ");
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, &spoken));
    resp
}

/// Debug builds, GNOBBI_EGUI_VIEW=link-preview: made-up bubbles with every state of the card (picture, no picture, long title,
/// title alone, picture alone on a narrow text), for screenshots without an account. `link-preview-rtl` writes them in Arabic.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    thread_local!(static PICTURE: std::cell::RefCell<Option<egui::TextureHandle>> = const { std::cell::RefCell::new(None) });
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(state) = view.strip_prefix("link-preview") else { return };
    let picture = PICTURE.with_borrow_mut(|p| p.get_or_insert_with(|| ctx.load_texture("link-preview-demo", egui::ColorImage::from_rgb([3, 2], &[0x6a, 0x9f, 0xc8, 0x9c, 0xc3, 0xd9, 0xe8, 0xd2, 0x8a, 0x3f, 0x7a, 0x55, 0x2c, 0x4d, 0x3a, 0x5a, 0x6b, 0x3a]), egui::TextureOptions::LINEAR)).clone());
    let (all, safe) = (ctx.viewport_rect(), ctx.content_rect());
    egui::Area::new(egui::Id::unique("link-preview-demo")).order(egui::Order::Middle).fixed_pos(all.min).show(ctx, |ui| {
        egui::Painter::new(ctx.clone(), ui.layer_id(), all).rect_filled(all, 0., crate::chat_background(t));
        crate::wallpaper::paint(ui, all, t, Default::default());
        ui.allocate_rect(all, Sense::hover());
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(safe.shrink2(Vec2::new(12., 10.))));
        ui.spacing_mut().item_spacing.y = 8.;
        for (i, (link, time, p)) in fixture(state == "-rtl", Some(&picture)).iter().enumerate() {
            let outgoing = i % 2 == 1;
            ui.with_layout(egui::Layout::top_down(if outgoing { egui::Align::Max } else { egui::Align::Min }), |ui| {
                egui::Frame::NONE.fill(rgb(if outgoing { t.outgoing } else { t.surface })).corner_radius(14).inner_margin(egui::Margin::symmetric(12, 7)).show(ui, |ui| {
                    ui.set_width((ui.available_width() - 24.).min(320.));
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 5.;
                        ui.add(egui::Label::new(egui::RichText::new(*link).size(14.).color(rgb(t.accent))).truncate().selectable(false));
                        show(ui, p, t);
                        ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| ui.add(egui::Label::new(egui::RichText::new(*time).size(crate::metrics::get().secondary).color(rgb(t.secondary))).selectable(false)));
                    });
                });
            });
        }
    });
}

/// A link, the time of its message and its preview: with a picture, without, a long title, a title alone, a picture alone.
#[cfg(any(debug_assertions, test))]
fn fixture<'a>(rtl: bool, image: Option<&'a egui::TextureHandle>) -> [(&'static str, &'static str, Preview<'a>); 5] {
    let p = |title, description, image| Preview { title, description, image };
    if rtl {
        return [
            ("https://example.org/khabar", "10:42", p("افتتاح المكتبة الجديدة في وسط المدينة", "تفتح المكتبة أبوابها يوم السبت مع قاعة للقراءة وركن للأطفال وساعات عمل ممتدة حتى المساء.", image)),
            ("https://example.org/taqs", "10:44", p("حالة الطقس لنهاية الأسبوع", "أمطار خفيفة يوم السبت وشمس يوم الأحد.", None)),
            ("https://example.org/a", "10:45", p("جدول القطارات الجديد بين المدينتين يبدأ من الشهر القادم مع رحلات إضافية في الصباح الباكر وفي المساء", "", image)),
            ("https://example.org/b", "10:47", p("دليل المدينة", "", None)),
            ("https://example.org/c", "10:48", p("", "", image)),
        ];
    }
    [
        ("https://www.ricettedellanonna.example/torta-di-mele", "10:42", p("Torta di mele della nonna", "La ricetta classica con mele renette, burro e un pizzico di cannella: pronta in un'ora, resta morbida per tre giorni e piace anche ai bambini che di solito la frutta non la vogliono.", image)),
        ("https://meteo.example/padova", "10:44", p("Meteo Padova: le previsioni per il fine settimana", "Sabato nuvoloso con piogge deboli dal pomeriggio, domenica sole e temperature in aumento.", None)),
        ("https://comune.example/avvisi/2026/1187", "10:45", p("Avviso alla cittadinanza: modifiche alla viabilità in centro storico per i lavori di rifacimento della pavimentazione di piazza delle Erbe e delle vie adiacenti", "Dal 3 al 21 dicembre.", image)),
        ("https://orari.example", "10:47", p("Orari degli autobus", "", None)),
        ("https://foto.example/p/8842", "10:48", p("", "", image)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> egui::Context {
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        ctx
    }

    /// A few frames of `draw`, the last ones with `events`.
    fn run(ctx: &egui::Context, screen: Vec2, events: Vec<Vec<egui::Event>>, mut draw: impl FnMut(&mut egui::Ui)) {
        for frame in std::iter::repeat_n(Vec::new(), 3).chain(events) {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, screen)), events: frame, ..Default::default() };
            let mut out = ctx.run_ui(input, &mut draw);
            out.textures_delta.clear();
        }
    }

    #[test]
    fn every_state_fits_its_width_keeps_its_lines_short_and_the_whole_card_is_the_link() {
        for touch in [false, true] {
            crate::mobile::FORCE_TOUCH.set(touch);
            // A phone at a large system text size is ~262 pt wide; 436 and 1280 are the two reference widths.
            for screen in [Vec2::new(262., 900.), Vec2::new(436., 900.), Vec2::new(1280., 900.)] {
                for rtl in [false, true] {
                    let ctx = context();
                    let picture = ctx.load_texture("t", egui::ColorImage::from_rgb([2, 1], &[0; 6]), Default::default());
                    let previews = fixture(rtl, Some(&picture));
                    for (n, (_, _, p)) in previews.iter().enumerate() {
                        let frames = |events| {
                            let (mut card, mut clicked, mut rows) = (Rect::NOTHING, false, (0, 0));
                            run(&ctx, screen, events, |ui| {
                                let laid = lay(ui, p, ui.available_width(), rtl, &matrix_desktop::DARK);
                                rows = (laid.title.map_or(0, |g| g.rows.len()), laid.text.map_or(0, |g| g.rows.len()));
                                let resp = show(ui, p, &matrix_desktop::DARK);
                                (card, clicked) = (resp.rect, clicked || resp.clicked());
                            });
                            (card, clicked, rows)
                        };
                        let (card, _, rows) = frames(vec![]);
                        let what = format!("touch {touch} {screen:?} rtl {rtl} state {n}: {card:?} rows {rows:?}");
                        assert!(Rect::from_min_size(egui::Pos2::ZERO, screen).contains_rect(card) && card.width() <= MAX_WIDTH, "{what}");
                        assert!(rows.0 <= TITLE_ROWS && rows.1 <= TEXT_ROWS && (rows.0 > 0) == !p.title.is_empty() && (rows.1 > 0) == !p.description.is_empty(), "{what}");
                        assert!(card.height() >= crate::mobile::target(0.) && (p.image.is_none() || card.height() >= THUMB + 2. * PAD.y), "{what}");
                        // The far corner is the card too (the picture, or plain tint).
                        let at = card.right_bottom() - Vec2::splat(4.);
                        let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
                        let (_, clicked, _) = frames(vec![vec![egui::Event::PointerMoved(at)], vec![press(true)], vec![press(false)], vec![]]);
                        assert!(clicked, "{what}");
                    }
                }
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    /// WCAG contrast of two opaque colours.
    fn contrast(a: Color32, b: Color32) -> f32 {
        let lum = |c: Color32| {
            let f = |v: u8| { let v = v as f32 / 255.; if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } };
            0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
        };
        let (x, y) = (lum(a) + 0.05, lum(b) + 0.05);
        x.max(y) / x.min(y)
    }

    #[test]
    fn title_and_description_stay_readable_on_the_tinted_card_in_every_theme_and_both_bubbles() {
        for (name, t) in [("light", matrix_desktop::LIGHT), ("day", matrix_desktop::DAY), ("dark", matrix_desktop::DARK), ("night", matrix_desktop::NIGHT)] {
            for bubble in [t.surface, t.outgoing] {
                for tint in [TINT, TINT_ON] {
                    let card = rgb(bubble).lerp_to_gamma(rgb(t.accent), tint);
                    for ink in [t.text, t.secondary] {
                        assert!(contrast(rgb(ink), card) >= 4.5, "{name} bubble {bubble:06x} tint {tint} ink {ink:06x}: {}", contrast(rgb(ink), card));
                    }
                    // The bar is a graphic: 3:1 against the card.
                    assert!(contrast(rgb(t.accent), card) >= 3., "{name} bar on {bubble:06x} tint {tint}");
                }
            }
        }
    }
}
