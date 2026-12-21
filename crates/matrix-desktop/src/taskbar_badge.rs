//! Pure, cfg-independent taskbar overlay badge: the text and a red RGBA disc with the number.

/// Square RGBA image (straight alpha, row-major, `width * height * 4` bytes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverlayImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Badge label: none for 0, the number up to 99, «99+» beyond.
pub fn overlay_text(total: u32) -> Option<String> {
    match total {
        0 => None,
        1..=99 => Some(total.to_string()),
        _ => Some("99+".into()),
    }
}

/// Accessible description of the badge, localized like the tray tooltip.
pub fn overlay_description(total: u32) -> Option<String> {
    (total > 0).then(|| crate::i18n::plural(total as u64, "{n} unread", "{n} unread"))
}

const W: usize = 3;
const H: usize = 5;
/// 3x5 glyphs, one row per entry, bit 2 = left column. Order: 0-9, '+'.
const GLYPHS: [[u8; H]; 11] = [
    [7, 5, 5, 5, 7],
    [2, 6, 2, 2, 7],
    [7, 1, 7, 4, 7],
    [7, 1, 7, 1, 7],
    [5, 5, 7, 1, 1],
    [7, 4, 7, 1, 7],
    [7, 4, 7, 5, 7],
    [7, 1, 1, 1, 1],
    [7, 5, 7, 5, 7],
    [7, 5, 7, 1, 7],
    [0, 2, 7, 2, 0],
];

/// Red disc with the white number; `None` for 0. Sizes are meant to be 16 or 32.
pub fn overlay_image(total: u32, size: u32) -> Option<OverlayImage> {
    let text = overlay_text(total)?;
    let n = size as usize;
    let glyphs: Vec<&[u8; H]> = text.bytes().map(|b| &GLYPHS[if b == b'+' { 10 } else { (b - b'0') as usize }]).collect();
    // Glyph scale: 1x at 16px («99+» is 11 columns, fits), 2x at 32px.
    let scale = (n / 16).max(1);
    let gap = scale;
    let tw = glyphs.len() * W * scale + (glyphs.len() - 1) * gap;
    let (x0, y0) = (n.saturating_sub(tw) / 2, n.saturating_sub(H * scale) / 2);
    let mut rgba = vec![0u8; n * n * 4];
    let c = n as f32 / 2.0;
    for y in 0..n {
        for x in 0..n {
            let d = ((x as f32 + 0.5 - c).powi(2) + (y as f32 + 0.5 - c).powi(2)).sqrt();
            let alpha = (c - d + 0.5).clamp(0.0, 1.0); // 1px antialiased edge
            let mut on = false;
            if x >= x0 && y >= y0 && y < y0 + H * scale && x < x0 + tw {
                let (cx, cy) = (x - x0, (y - y0) / scale);
                let (i, col) = (cx / (W * scale + gap), cx % (W * scale + gap));
                on = col < W * scale && (glyphs[i][cy] >> (W - 1 - col / scale)) & 1 == 1;
            }
            let o = (y * n + x) * 4;
            rgba[o..o + 3].copy_from_slice(if on { &[255, 255, 255] } else { &[220, 38, 38] });
            rgba[o + 3] = (alpha * 255.0).round() as u8;
        }
    }
    Some(OverlayImage { width: size, height: size, rgba })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(i: &OverlayImage, x: u32, y: u32) -> [u8; 4] {
        let o = ((y * i.width + x) * 4) as usize;
        i.rgba[o..o + 4].try_into().unwrap()
    }

    #[test]
    fn text_follows_the_contract() {
        for (n, want) in [(0, None), (1, Some("1")), (9, Some("9")), (10, Some("10")), (99, Some("99")), (100, Some("99+")), (u32::MAX, Some("99+"))] {
            assert_eq!(overlay_text(n).as_deref(), want, "{n}");
        }
    }

    #[test]
    fn description_only_when_unread() {
        assert_eq!(overlay_description(0), None);
        assert!(overlay_description(3).unwrap().contains('3'));
    }

    #[test]
    fn image_shape_and_colors() {
        for size in [16, 32] {
            assert_eq!(overlay_image(0, size), None);
            for n in [1, 9, 10, 99, 100] {
                let i = overlay_image(n, size).unwrap();
                assert_eq!((i.width, i.height), (size, size));
                assert_eq!(i.rgba.len() as u32, size * size * 4);
                assert_eq!(px(&i, 0, 0)[3], 0, "corner transparent");
                assert_eq!(px(&i, size - 1, size - 1)[3], 0);
                assert!(i.rgba.chunks(4).any(|p| p == [255, 255, 255, 255]), "white digits {n}@{size}");
                assert!(i.rgba.chunks(4).any(|p| p == [220, 38, 38, 255]), "red disc {n}@{size}");
                assert_eq!(px(&i, size / 2, 2)[3], 255, "opaque inside the disc");
            }
        }
    }

    #[test]
    fn different_totals_differ_and_99_plus_is_stable() {
        for size in [16, 32] {
            assert_ne!(overlay_image(9, size), overlay_image(10, size));
            assert_eq!(overlay_image(100, size), overlay_image(1000, size));
            assert_ne!(overlay_image(99, size), overlay_image(100, size));
        }
    }
}
