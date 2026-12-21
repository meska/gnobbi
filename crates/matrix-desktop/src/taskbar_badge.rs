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

    #[test]
    fn sends_only_when_the_total_changes() {
        let mut last = None;
        assert!(changed(&mut last, 0)); // first value is always sent, also 0 (clears a stale overlay)
        assert!(!changed(&mut last, 0));
        assert!(changed(&mut last, 3));
        assert!(!changed(&mut last, 3));
        assert!(changed(&mut last, 0));
    }

    #[test]
    fn off_windows_the_overlay_is_a_no_op() {
        set_taskbar_overlay(0, 5); // must not touch anything
    }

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

/// Sets (or, for 0, clears) the unread overlay on the taskbar button of `hwnd`. Call from the UI thread.
/// Off Windows it does nothing. Failures are only logged: no taskbar must never break the app.
pub fn set_taskbar_overlay(hwnd: isize, total: u32) {
    #[cfg(windows)]
    win::set_overlay(hwnd, total);
    #[cfg(not(windows))]
    let _ = (hwnd, total);
}

/// True (and remembers `total`) only when it differs from the last one sent: focus changes and idle frames never repeat it.
pub fn changed(last: &mut Option<u32>, total: u32) -> bool {
    last.replace(total) != Some(total)
}

/// Main window only: pushes the unread total (muted rooms already excluded) to its taskbar overlay when it changed.
/// Without an HWND yet (or off Windows) nothing is sent and nothing remembered.
pub fn sync_overlay(last: &mut Option<u32>, frame: &eframe::Frame, total: u64) {
    if let Some(hwnd) = main_hwnd(frame) {
        let total = total.min(u32::MAX as u64) as u32;
        if changed(last, total) {
            set_taskbar_overlay(hwnd, total);
        }
    }
}

fn main_hwnd(frame: &eframe::Frame) -> Option<isize> {
    #[cfg(windows)]
    return win::hwnd(frame);
    #[cfg(not(windows))]
    {
        let _ = frame;
        None
    }
}

#[cfg(windows)]
mod win {
    use super::{overlay_description, overlay_image, OverlayImage};
    use std::cell::OnceCell;
    use windows::{
        core::{Result, HSTRING, PCWSTR},
        Win32::{
            Foundation::HWND,
            Graphics::Gdi::{CreateBitmap, DeleteObject, HGDIOBJ},
            System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED},
            UI::{
                HiDpi::GetDpiForWindow,
                Shell::{ITaskbarList3, TaskbarList},
                WindowsAndMessaging::{CreateIconIndirect, DestroyIcon, HICON, ICONINFO},
            },
        },
    };

    thread_local! {
        // Created once on the UI thread; `None` when the shell has no taskbar (logged once).
        static TASKBAR: OnceCell<Option<ITaskbarList3>> = const { OnceCell::new() };
    }

    fn create() -> Result<ITaskbarList3> {
        // S_FALSE / RPC_E_CHANGED_MODE (winit already initialized COM) are fine: ignored on purpose.
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let list: ITaskbarList3 = unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER) }?;
        unsafe { list.HrInit() }?;
        Ok(list)
    }

    /// Premultiplied BGRA icon; the bitmaps are freed here, the caller owns (and destroys) the HICON.
    fn icon(img: &OverlayImage) -> Result<HICON> {
        let bgra: Vec<u8> = img
            .rgba
            .chunks_exact(4)
            .flat_map(|p| {
                let m = |c: u8| ((c as u32 * p[3] as u32 + 127) / 255) as u8;
                [m(p[2]), m(p[1]), m(p[0]), p[3]]
            })
            .collect();
        let (w, h) = (img.width as i32, img.height as i32);
        let color = unsafe { CreateBitmap(w, h, 1, 32, Some(bgra.as_ptr().cast())) };
        let mask = unsafe { CreateBitmap(w, h, 1, 1, None) };
        let info = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = unsafe { CreateIconIndirect(&info) };
        // CreateIconIndirect copies the bitmaps.
        unsafe {
            let _ = DeleteObject(HGDIOBJ(color.0));
            let _ = DeleteObject(HGDIOBJ(mask.0));
        }
        icon
    }

    pub fn hwnd(frame: &eframe::Frame) -> Option<isize> {
        use eframe::wgpu::rwh::{HasWindowHandle, RawWindowHandle};
        match frame.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
            _ => None,
        }
    }

    pub fn set_overlay(hwnd: isize, total: u32) {
        let hwnd = HWND(hwnd as *mut _);
        TASKBAR.with(|cell| {
            let Some(list) = cell.get_or_init(|| create().map_err(|e| tracing::debug!("taskbar overlay unavailable: {e}")).ok()) else {
                return;
            };
            // 16px at 100% scale, 32px from 150% up.
            let size = if unsafe { GetDpiForWindow(hwnd) } >= 144 { 32 } else { 16 };
            let hicon = match overlay_image(total, size).map(|img| icon(&img)) {
                Some(Ok(i)) => i,
                Some(Err(e)) => return tracing::debug!("taskbar overlay icon failed: {e}"),
                None => HICON::default(),
            };
            let description = overlay_description(total).map(HSTRING::from);
            let text = description.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr()));
            if let Err(e) = unsafe { list.SetOverlayIcon(hwnd, hicon, text) } {
                tracing::debug!("SetOverlayIcon failed: {e}");
            }
            if !hicon.is_invalid() {
                let _ = unsafe { DestroyIcon(hicon) };
            }
        });
    }
}
