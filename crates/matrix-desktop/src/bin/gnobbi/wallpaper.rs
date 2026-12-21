//! Chat background: gradient (vertex-coloured mesh) and doodle pattern (one tiled quad), built once and cached in the
//! egui context. A frame only clones two `Arc`s; the cache is rebuilt when theme colours, accent, variant, panel size or
//! pixel density change. Static by design: there is nothing to animate, so Reduce motion needs no branch.
use crate::list::rgb;
use eframe::egui::{self, Color32, Mesh, Rect, Shape, TextureHandle, TextureOptions, TextureWrapMode, epaint::Vertex, pos2};
use matrix_desktop::DesignTokens;
use std::sync::Arc;

/// Gradient cells per side (see the design spec): one quad would show the diagonal.
const CELLS: usize = 8;

pub use matrix_desktop::Wallpaper as Variant;

fn svg(v: Variant) -> Option<&'static str> {
    match v {
        Variant::Gnomes => Some(include_str!("../../../assets/wallpaper/gnomes.svg")),
        Variant::Woods => Some(include_str!("../../../assets/wallpaper/woods.svg")),
        Variant::Waves => Some(include_str!("../../../assets/wallpaper/waves.svg")),
        Variant::None => None,
    }
}

#[derive(Clone, PartialEq)]
struct Key {
    variant: Variant,
    corners: [u32; 4],
    accent: u32,
    rect: [i32; 4],
    ppp: u32,
}

#[derive(Clone)]
struct Built {
    key: Key,
    gradient: Arc<Mesh>,
    pattern: Option<Arc<Mesh>>,
    /// Keeps the tile texture alive; reused while only the size or the colours change.
    tile: Option<(Variant, u32, TextureHandle, f32)>,
}

/// Per channel in sRGB, as the spec says: `(a(1-u) + b u)(1-v) + (d(1-u) + c u) v`, corners TL, TR, BR, BL.
fn gradient(rect: Rect, c: [u32; 4]) -> Mesh {
    let [a, b, cc, d] = c.map(rgb);
    let mix = |x: Color32, y: Color32, k: f32| -> [f32; 3] { [0, 1, 2].map(|i| x.to_array()[i] as f32 * (1. - k) + y.to_array()[i] as f32 * k) };
    let mut mesh = Mesh::default();
    for j in 0..=CELLS {
        for i in 0..=CELLS {
            let (u, v) = (i as f32 / CELLS as f32, j as f32 / CELLS as f32);
            let (top, bottom) = (mix(a, b, u), mix(d, cc, u));
            let [r, g, bl] = [0, 1, 2].map(|k| (top[k] * (1. - v) + bottom[k] * v).round() as u8);
            mesh.vertices.push(Vertex { pos: rect.min + rect.size() * egui::vec2(u, v), uv: egui::epaint::WHITE_UV, color: Color32::from_rgb(r, g, bl) });
        }
    }
    let w = (CELLS + 1) as u32;
    for j in 0..CELLS as u32 {
        for i in 0..CELLS as u32 {
            let k = j * w + i;
            mesh.indices.extend([k, k + 1, k + w, k + 1, k + w + 1, k + w]);
        }
    }
    mesh
}

/// The SVG is a coverage mask (alpha only): 1 SVG unit = 1 point, rasterised at the screen density. Returns the image and the tile side in points.
fn raster(svg: &str, ppp: f32) -> Option<(egui::ColorImage, f32)> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default(), &usvg::Resolvers::default()).ok()?;
    let points = tree.size().width();
    let side = (points * ppp).round().max(1.) as u32;
    let mut pm = tiny_skia::Pixmap::new(side, side)?;
    let k = side as f32 / points;
    resvg::render(&tree, tiny_skia::Transform::from_scale(k, k), &mut pm.as_mut());
    let px = pm.pixels().iter().map(|p| Color32::from_white_alpha(p.alpha())).collect();
    Some((egui::ColorImage { size: [side as usize; 2], source_size: egui::vec2(side as f32, side as f32), pixels: px }, points))
}

// Per thread: parallel tests must not count each other's builds.
thread_local!(static BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

fn build(ctx: &egui::Context, old: Option<Built>, key: Key, rect: Rect) -> Built {
    BUILDS.with(|b| b.set(b.get() + 1));
    let tile = old.and_then(|o| o.tile).filter(|(v, p, ..)| (*v, *p) == (key.variant, key.ppp)).or_else(|| {
        let (img, points) = raster(svg(key.variant)?, ctx.pixels_per_point())?;
        let opts = TextureOptions { wrap_mode: TextureWrapMode::Repeat, ..TextureOptions::LINEAR };
        Some((key.variant, key.ppp, ctx.load_texture("chat-wallpaper", img, opts), points))
    });
    let ink = Color32::from_rgba_unmultiplied(rgb(key.accent).r(), rgb(key.accent).g(), rgb(key.accent).b(), (matrix_domain::design::WALLPAPER_INK_OPACITY * 2.55).round() as u8);
    let pattern = tile.as_ref().map(|(_, _, tex, points)| {
        let mut m = Mesh::with_texture(tex.id());
        m.add_rect_with_uv(rect, Rect::from_min_max(pos2(0., 0.), pos2(rect.width() / points, rect.height() / points)), ink);
        Arc::new(m)
    });
    Built { gradient: Arc::new(gradient(rect, key.corners)), pattern, tile, key }
}

/// Paints the background of `rect` (the timeline panel) under whatever is drawn after it.
pub fn paint(ui: &egui::Ui, rect: Rect, t: &DesignTokens, variant: Variant) {
    if variant == Variant::None {
        return;
    }
    let ctx = ui.ctx();
    let key = Key { variant, corners: t.wallpaper, accent: t.accent, rect: [rect.min.x, rect.min.y, rect.max.x, rect.max.y].map(|v| v.round() as i32), ppp: ctx.pixels_per_point().to_bits() };
    // One cache per window: two sizes sharing a slot would rebuild the meshes every frame.
    let id = egui::Id::new(("chat_wallpaper", ctx.viewport_id()));
    let built = match ctx.data(|d| d.get_temp::<Built>(id)) {
        Some(b) if b.key == key => b,
        old => {
            let b = build(ctx, old, key, rect);
            ctx.data_mut(|d| d.insert_temp(id, b.clone()));
            b
        }
    };
    let painter = ui.painter().with_clip_rect(rect);
    painter.add(Shape::mesh(built.gradient));
    if let Some(p) = built.pattern {
        painter.add(Shape::mesh(p));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_desktop::{DARK, LIGHT};
    use std::time::{Duration, Instant};

    fn run(ctx: &egui::Context, size: egui::Vec2, t: &DesignTokens, variant: Variant, rows: bool, step: usize) -> egui::FullOutput {
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0., 0.), size)), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            let rect = ui.max_rect();
            paint(ui, rect, t, variant);
            if rows {
                egui::ScrollArea::vertical().auto_shrink(false).vertical_scroll_offset(step as f32 * 37.).show(ui, |ui| {
                    for i in 0..400 {
                        let r = ui.allocate_space(egui::vec2(220., 34.)).1;
                        ui.painter().rect_filled(r, 8., rgb(t.outgoing)); // opaque bubble
                        ui.painter().text(r.min + egui::vec2(8., 8.), egui::Align2::LEFT_TOP, format!("messaggio {i}"), egui::FontId::proportional(14.), rgb(t.text));
                    }
                });
            }
        });
        out.textures_delta.clear(); // no renderer here
        out
    }

    #[test]
    fn gradient_corners_are_the_tokens() {
        let m = gradient(Rect::from_min_size(pos2(0., 0.), egui::vec2(100., 200.)), LIGHT.wallpaper);
        let at = |p: egui::Pos2| m.vertices.iter().find(|v| v.pos == p).unwrap().color;
        assert_eq!(at(pos2(0., 0.)), rgb(LIGHT.wallpaper[0]));
        assert_eq!(at(pos2(100., 0.)), rgb(LIGHT.wallpaper[1]));
        assert_eq!(at(pos2(100., 200.)), rgb(LIGHT.wallpaper[2]));
        assert_eq!(at(pos2(0., 200.)), rgb(LIGHT.wallpaper[3]));
    }

    #[test]
    fn every_variant_rasterises_something() {
        for v in [Variant::Gnomes, Variant::Woods, Variant::Waves] {
            let (img, points) = raster(svg(v).unwrap(), 2.).unwrap();
            assert_eq!(img.size[0] as f32, points * 2., "{v:?}");
            assert!(img.pixels.iter().any(|p| p.a() > 0) && img.pixels.iter().any(|p| p.a() == 0), "{v:?}");
        }
    }

    #[test]
    fn cache_is_rebuilt_only_when_the_inputs_change() {
        let ctx = egui::Context::default();
        let size = egui::vec2(400., 600.);
        let n = || BUILDS.with(|b| b.get());
        run(&ctx, size, &LIGHT, Variant::Gnomes, false, 0);
        let first = n();
        for s in 0..5 {
            run(&ctx, size, &LIGHT, Variant::Gnomes, true, s); // scrolling
        }
        assert_eq!(n(), first, "scrolling must not rebuild");
        let out = run(&ctx, size, &LIGHT, Variant::Gnomes, false, 0);
        assert!(out.shapes.iter().any(|s| matches!(&s.shape, Shape::Mesh(m) if m.texture_id != egui::TextureId::default())), "pattern drawn");
        run(&ctx, size, &DARK, Variant::Gnomes, false, 0);
        assert_eq!(n(), first + 1, "theme");
        run(&ctx, size, &DARK, Variant::Woods, false, 0);
        assert_eq!(n(), first + 2, "variant");
        run(&ctx, egui::vec2(500., 600.), &DARK, Variant::Woods, false, 0);
        assert_eq!(n(), first + 3, "size");
        let mut accent = DARK;
        accent.accent ^= 0x0000ff;
        run(&ctx, egui::vec2(500., 600.), &accent, Variant::Woods, false, 0);
        assert_eq!(n(), first + 4, "accent");
    }

    /// Reduce motion: the background has no animation, so painting it asks for no more repaints than not painting it.
    #[test]
    fn painting_requests_no_repaint() {
        let delay = |v: Variant| {
            let ctx = egui::Context::default();
            let out = (0..4).map(|_| run(&ctx, egui::vec2(300., 300.), &LIGHT, v, false, 0)).next_back().unwrap();
            out.viewport_output.values().map(|o| o.repaint_delay).min().unwrap()
        };
        for v in [Variant::Gnomes, Variant::Woods, Variant::Waves] {
            assert_eq!(delay(v), delay(Variant::None), "{v:?}");
        }
    }

    #[test]
    fn none_draws_nothing() {
        let out = run(&egui::Context::default(), egui::vec2(300., 300.), &LIGHT, Variant::None, false, 0);
        assert!(out.shapes.iter().all(|s| !matches!(s.shape, Shape::Mesh(_))));
    }

    /// Run in release: `cargo test --release -p matrix-desktop --bin gnobbi wallpaper -- --ignored --nocapture`
    #[test]
    #[ignore = "measurement, run by hand in release"]
    fn scroll_frame_time() {
        for (label, variant) in [("senza sfondo", Variant::None), ("con sfondo", Variant::Gnomes)] {
            let ctx = egui::Context::default();
            let mut times: Vec<Duration> = Vec::new();
            for step in 0..260 {
                let start = Instant::now();
                let out = run(&ctx, egui::vec2(1000., 800.), &LIGHT, variant, true, step);
                let _ = ctx.tessellate(out.shapes, out.pixels_per_point);
                if step >= 10 {
                    times.push(start.elapsed());
                }
            }
            times.sort();
            println!("{label:13} mediana={:>9.2?} p95={:>9.2?} max={:>9.2?}", times[times.len() / 2], times[times.len() * 95 / 100], times[times.len() - 1]);
        }
    }
}
