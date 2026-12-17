//! «Frame times» overlay of the debug mode: the time `App::ui` takes per frame, over the last 60 frames.
//! The `FrameTimes` exists only while the switch is on: `App.frame_times` is `None` otherwise and nothing here runs.
use eframe::egui;
use matrix_desktop::DesignTokens;
use std::time::Instant;

/// Frames the average and the maximum look back over.
pub const WINDOW: usize = 60;
/// A frame over this many milliseconds (60 Hz budget) is drawn in the error colour.
pub const SLOW_MS: f32 = 16.;

pub struct FrameTimes {
    /// Ring buffer, allocated once at its final size.
    ring: Vec<f32>,
    next: usize,
    repaints: u64,
    began: Option<Instant>,
}

impl FrameTimes {
    pub fn new() -> Self {
        FrameTimes { ring: Vec::with_capacity(WINDOW), next: 0, repaints: 0, began: None }
    }

    pub fn begin(&mut self) {
        self.began = Some(Instant::now());
    }

    /// Closes the frame opened by `begin`; the overlay's own drawing is not counted.
    pub fn end(&mut self) {
        if let Some(at) = self.began.take() {
            self.push(at.elapsed().as_secs_f32() * 1000.);
        }
    }

    pub fn push(&mut self, ms: f32) {
        if self.ring.len() < WINDOW { self.ring.push(ms) } else { self.ring[self.next] = ms }
        self.next = (self.next + 1) % WINDOW;
        self.repaints += 1;
    }

    pub fn last(&self) -> f32 {
        // Not full: `next == len`, so this is the last pushed; full: the slot before `next`.
        self.ring.len().checked_sub(1).map_or(0., |_| self.ring[(self.next + self.ring.len() - 1) % self.ring.len()])
    }

    pub fn average(&self) -> f32 {
        if self.ring.is_empty() { 0. } else { self.ring.iter().sum::<f32>() / self.ring.len() as f32 }
    }

    pub fn max(&self) -> f32 {
        self.ring.iter().copied().fold(0., f32::max)
    }

    /// Frames drawn since the switch went on.
    pub fn repaints(&self) -> u64 {
        self.repaints
    }

    /// The overlay, in the top-right corner of the window, over everything and out of the way of clicks.
    pub fn show(&self, ctx: &egui::Context, t: &DesignTokens) {
        let slow = self.last() > SLOW_MS || self.max() > SLOW_MS;
        let text = matrix_desktop::i18n::t("Frame {last} ms · avg {avg} · max {max} · repaints {n}")
            .replace("{last}", &format!("{:.1}", self.last()))
            .replace("{avg}", &format!("{:.1}", self.average()))
            .replace("{max}", &format!("{:.1}", self.max()))
            .replace("{n}", &self.repaints.to_string());
        let color = crate::rgb(if self.last() > SLOW_MS { t.error } else { t.secondary });
        egui::Area::new(egui::Id::new("frame-times")).order(egui::Order::Debug).anchor(egui::Align2::RIGHT_TOP, egui::vec2(-4., 4.)).interactable(false).show(ctx, |ui| {
            let frame = egui::Frame::NONE.fill(crate::rgb(t.surface).gamma_multiply(0.9)).corner_radius(6).inner_margin(egui::Margin::symmetric(6, 2));
            let frame = if slow { frame.stroke(egui::Stroke::new(1.5, crate::rgb(t.error))) } else { frame };
            frame.show(ui, |ui| {
                ui.add(egui::Label::new(egui::RichText::new(text).size(11.).monospace().color(color)).wrap_mode(egui::TextWrapMode::Extend));
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fed(values: impl IntoIterator<Item = f32>) -> FrameTimes {
        let mut f = FrameTimes::new();
        values.into_iter().for_each(|v| f.push(v));
        f
    }

    #[test]
    fn empty_is_all_zero() {
        let f = FrameTimes::new();
        assert_eq!((f.last(), f.average(), f.max(), f.repaints()), (0., 0., 0., 0));
    }

    #[test]
    fn fewer_than_a_window_averages_only_what_it_has() {
        let f = fed([2., 4., 12.]);
        assert_eq!((f.last(), f.average(), f.max(), f.repaints()), (12., 6., 12., 3));
    }

    #[test]
    fn exactly_a_window() {
        let f = fed((1..=60).map(|v| v as f32));
        assert_eq!((f.last(), f.average(), f.max()), (60., 30.5, 60.));
    }

    #[test]
    fn overflow_forgets_the_oldest_and_a_spike_leaves_the_maximum() {
        // A 100 ms spike first, then 60 frames of 1..=60 ms push it out; 5 more frames replace 1..=5.
        let mut f = fed([100.]);
        (1..=65).for_each(|v| f.push(v as f32));
        assert_eq!(f.repaints(), 66);
        assert_eq!(f.last(), 65.);
        assert_eq!(f.max(), 65.);
        assert_eq!(f.average(), (6..=65).sum::<i32>() as f32 / 60.);
        assert_eq!(f.ring.len(), WINDOW);
        assert_eq!(f.ring.capacity(), WINDOW, "the buffer never grows");
    }

    #[test]
    fn spike_stays_while_inside_the_window() {
        let mut f = fed([100.]);
        (0..59).for_each(|_| f.push(1.));
        assert_eq!(f.max(), 100.);
        f.push(1.);
        assert_eq!(f.max(), 1.);
    }

    #[test]
    fn end_records_the_time_since_begin_and_a_lone_end_records_nothing() {
        let mut f = FrameTimes::new();
        f.end();
        assert_eq!(f.repaints(), 0);
        f.begin();
        std::thread::sleep(std::time::Duration::from_millis(5));
        f.end();
        assert!(f.last() >= 5. && f.last() < 1000., "{}", f.last());
    }
}
