//! Debug builds, `GNOBBI_EGUI_VIEW=viewer-download[-shown|-unknown]`: the viewer on a made-up video 37 % down, over the
//! sign-in screen, for screenshots without an account. Controls put away unless `-shown`.
use super::*;

thread_local!(static DEMO: std::cell::RefCell<Option<(Viewer, egui::TextureHandle)>> = const { std::cell::RefCell::new(None) });

pub fn demo(ctx: &egui::Context) {
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(state) = view.strip_prefix("viewer-download") else { return };
    DEMO.with_borrow_mut(|demo| {
        let (viewer, poster) = demo.get_or_insert_with(|| {
            let mut viewer = Viewer::new(EventId::new("$demo"), true, "video.mp4".into());
            (viewer.opening, viewer.bare) = (true, state != "-shown");
            let pixels = (0..640 * 360).map(|i| egui::Color32::from_rgb((i % 640 / 4) as u8, 90, (i / 640 / 2) as u8)).collect();
            (viewer, ctx.load_texture("viewer-demo", egui::ColorImage::new([640, 360], pixels), Default::default()))
        });
        viewer.show(ctx, Some(poster), &[], Some((37, (state != "-unknown").then_some(100))));
    });
}
