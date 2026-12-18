//! Probe: egui layout cost of the text the engine flattens a hostile table/details body into (bubble: `LayoutJob::simple`,
//! `BODY` size, wrap at the bubble's inner width). Run: `cargo test -p matrix-desktop --test hostile_layout -- --nocapture`.
use eframe::egui;
use std::time::Instant;

fn job(text: &str, width: f32) -> egui::text::LayoutJob {
    let mut j = egui::text::LayoutJob::simple(text.to_owned(), egui::FontId::proportional(15.), egui::Color32::WHITE, width);
    j.sections[0].format.line_height = Some(20.);
    j
}

fn layout(ctx: &egui::Context, text: &str, width: f32) -> (f64, f64, egui::Vec2, usize) {
    let t = Instant::now();
    let g = ctx.fonts_mut(|f| f.layout_job(job(text, width)));
    let first = t.elapsed().as_secs_f64() * 1000.0;
    let t = Instant::now();
    let _ = ctx.fonts_mut(|f| f.layout_job(job(text, width)));
    let again = t.elapsed().as_secs_f64() * 1000.0;
    (first, again, g.size(), g.rows.len())
}

#[test]
#[ignore = "measurement only, no assert"]
fn probe() {
    let ctx = egui::Context::default();
    ctx.begin_pass(egui::RawInput::default());
    {
        let ctx = &ctx;
        let cases: Vec<(&str, String)> = vec![
            ("tree7 flattened (26 lines)", "✼\n".repeat(26)),
            ("rows 1000 lines", "✼\n".repeat(1000)),
            ("rows 6000 lines", "✼\n".repeat(6000)),
            ("rows 21000 lines", "✼\n".repeat(21000)),
            ("wide 6000 cells in one line", "✼ ".repeat(6000)),
            ("wide 21000 cells in one line", "✼ ".repeat(21000)),
        ];
        for width in [300.0_f32, 600.0] {
            for (name, text) in &cases {
                let (first, again, size, rows) = layout(ctx, text, width);
                println!("LAYOUT width={width} case={name:?} first_ms={first:.2} cached_ms={again:.3} size={}x{} rows={rows}", size.x as i32, size.y as i32);
            }
        }
    }
}
