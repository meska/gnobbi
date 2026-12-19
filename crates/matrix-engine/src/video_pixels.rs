//! Pixel work of the Media Foundation reader that needs no Windows: rows of a BGRX picture to tight RGBA, the display
//! aperture, the rotation tag. Kept apart from `mf.rs` so it is tested on every platform.

use crate::video_play::Frame;

/// Visible part of a decoded picture (the decoder pads the height to a multiple of 16).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

/// `MF_MT_MINIMUM_DISPLAY_APERTURE` (an `MFVideoArea`: x and y as 16.16 fixed point, then width and height) inside a `w`×`h` picture.
/// `None` when the blob is short, empty or reaches outside the picture: the whole picture is shown.
pub fn aperture(blob: &[u8], w: usize, h: usize) -> Option<Rect> {
    let blob: &[u8; 16] = blob.get(..16)?.try_into().ok()?;
    let at = |i: usize| i16::from_le_bytes([blob[i], blob[i + 1]]);
    let size = |i: usize| i32::from_le_bytes([blob[i], blob[i + 1], blob[i + 2], blob[i + 3]]);
    let (x, y) = (usize::try_from(at(2)).ok()?, usize::try_from(at(6)).ok()?);
    let (cx, cy) = (
        usize::try_from(size(8)).ok()?,
        usize::try_from(size(12)).ok()?,
    );
    (cx > 0 && cy > 0 && x + cx <= w && y + cy <= h).then_some(Rect { x, y, w: cx, h: cy })
}

/// The `height` rows of `width` BGRX pixels in `data`, top row first. A negative `pitch` is a bottom-up picture (the last row in memory is the top one).
pub fn rows(data: &[u8], pitch: isize, width: usize, height: usize) -> Option<Vec<&[u8]>> {
    let stride = pitch.unsigned_abs();
    if width == 0
        || height == 0
        || stride < width.checked_mul(4)?
        || data.len() < stride.checked_mul(height - 1)?.checked_add(width * 4)?
    {
        return None;
    }
    let row = |memory: usize| &data[memory * stride..][..width * 4];
    Some(
        (0..height)
            .map(|top| row(if pitch < 0 { height - 1 - top } else { top }))
            .collect(),
    )
}

/// RGBA (opaque) of `area` in `rows`, turned clockwise by `rotation` degrees (0, 90, 180, 270; anything else is 0).
// shortcut: the rotation tag is read as «the stored picture is turned counter-clockwise by this much», so it is undone clockwise; check with a phone clip on Windows and flip 90/270 if it is upside down.
pub fn rgba(rows: &[&[u8]], area: Rect, rotation: u32) -> Option<Frame> {
    let Rect { x, y, w, h } = area;
    if w == 0 || h == 0 || y.checked_add(h)? > rows.len() {
        return None;
    }
    let mut upright = Vec::with_capacity(w * h * 4);
    for row in &rows[y..y + h] {
        for px in row.get(x * 4..(x + w) * 4)?.as_chunks::<4>().0 {
            upright.extend_from_slice(&[px[2], px[1], px[0], 255]);
        }
    }
    let (width, height, rgba) = match rotation {
        90 | 270 => {
            let mut turned = vec![0u8; upright.len()];
            for (i, px) in upright.as_chunks::<4>().0.iter().enumerate() {
                let (sx, sy) = (i % w, i / w);
                let (nx, ny) = if rotation == 90 {
                    (h - 1 - sy, sx)
                } else {
                    (sy, w - 1 - sx)
                };
                turned[(ny * h + nx) * 4..][..4].copy_from_slice(px);
            }
            (h, w, turned)
        }
        180 => {
            let turned = upright
                .as_chunks::<4>()
                .0
                .iter()
                .rev()
                .flatten()
                .copied()
                .collect();
            (w, h, turned)
        }
        _ => (w, h, upright),
    };
    Some(Frame {
        width,
        height,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blob(x: i16, y: i16, cx: i32, cy: i32) -> Vec<u8> {
        let mut b = Vec::new();
        for v in [0i16, x, 0, y] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(&cx.to_le_bytes());
        b.extend_from_slice(&cy.to_le_bytes());
        b
    }

    #[test]
    fn the_aperture_cuts_the_padding_and_rejects_nonsense() {
        assert_eq!(
            aperture(&blob(0, 0, 1920, 1080), 1920, 1088),
            Some(Rect {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080
            })
        );
        assert_eq!(
            aperture(&blob(2, 4, 10, 10), 16, 16),
            Some(Rect {
                x: 2,
                y: 4,
                w: 10,
                h: 10
            })
        );
        assert_eq!(
            aperture(&blob(0, 0, 1920, 1090), 1920, 1088),
            None,
            "outside the picture"
        );
        assert_eq!(
            aperture(&blob(-1, 0, 4, 4), 16, 16),
            None,
            "negative offset"
        );
        assert_eq!(aperture(&blob(0, 0, 0, 4), 16, 16), None, "empty");
        assert_eq!(aperture(&[0; 15], 16, 16), None, "short blob");
    }

    #[test]
    fn rows_follow_the_sign_of_the_pitch() {
        let data: Vec<u8> = (0..24).collect(); // 3 rows of 2 pixels, no padding
        let top_down = rows(&data, 8, 2, 3).unwrap();
        assert_eq!(
            top_down.iter().map(|r| r[0]).collect::<Vec<_>>(),
            [0, 8, 16]
        );
        let bottom_up = rows(&data, -8, 2, 3).unwrap();
        assert_eq!(
            bottom_up.iter().map(|r| r[0]).collect::<Vec<_>>(),
            [16, 8, 0]
        );
        // padded rows: pitch 12 for 8 bytes of pixels; the last row needs no padding
        assert_eq!(rows(&[0; 12 * 2 + 8], 12, 2, 3).unwrap()[2].len(), 8);
        assert!(rows(&[0; 12 * 2 + 7], 12, 2, 3).is_none(), "short buffer");
        assert!(rows(&data, 4, 2, 3).is_none(), "pitch under one row");
        assert!(rows(&data, 8, 0, 3).is_none());
    }

    /// 3×2 picture, BGRX pixels numbered 1..=6 in the blue byte, row by row.
    fn picture() -> Vec<Vec<u8>> {
        vec![
            vec![1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0],
            vec![4, 0, 0, 0, 5, 0, 0, 0, 6, 0, 0, 0],
        ]
    }

    fn blues(f: &Frame) -> Vec<u8> {
        f.rgba.as_chunks::<4>().0.iter().map(|p| p[2]).collect()
    }

    #[test]
    fn bgrx_becomes_opaque_rgba_and_turns_clockwise() {
        let owned = picture();
        let rows: Vec<&[u8]> = owned.iter().map(Vec::as_slice).collect();
        let whole = Rect {
            x: 0,
            y: 0,
            w: 3,
            h: 2,
        };
        let f = rgba(&rows, whole, 0).unwrap();
        assert_eq!((f.width, f.height), (3, 2));
        assert_eq!(&f.rgba[..4], &[0, 0, 1, 255], "B and R swap, alpha forced");
        assert_eq!(blues(&f), [1, 2, 3, 4, 5, 6]);
        let f = rgba(&rows, whole, 90).unwrap();
        assert_eq!((f.width, f.height), (2, 3));
        assert_eq!(blues(&f), [4, 1, 5, 2, 6, 3]);
        let f = rgba(&rows, whole, 180).unwrap();
        assert_eq!(blues(&f), [6, 5, 4, 3, 2, 1]);
        let f = rgba(&rows, whole, 270).unwrap();
        assert_eq!((f.width, f.height), (2, 3));
        assert_eq!(blues(&f), [3, 6, 2, 5, 1, 4]);
        assert_eq!(
            blues(&rgba(&rows, whole, 45).unwrap()),
            [1, 2, 3, 4, 5, 6],
            "an odd tag is no rotation"
        );
    }

    #[test]
    fn the_area_is_cut_before_turning_and_must_fit() {
        let owned = picture();
        let rows: Vec<&[u8]> = owned.iter().map(Vec::as_slice).collect();
        let f = rgba(
            &rows,
            Rect {
                x: 1,
                y: 1,
                w: 2,
                h: 1,
            },
            0,
        )
        .unwrap();
        assert_eq!(blues(&f), [5, 6]);
        assert!(
            rgba(
                &rows,
                Rect {
                    x: 2,
                    y: 0,
                    w: 2,
                    h: 1
                },
                0
            )
            .is_none(),
            "past the row"
        );
        assert!(
            rgba(
                &rows,
                Rect {
                    x: 0,
                    y: 1,
                    w: 1,
                    h: 2
                },
                0
            )
            .is_none(),
            "past the last row"
        );
    }
}
