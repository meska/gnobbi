//! Android: winit reports no system theme, so `MainActivity` hands over `Configuration.uiMode` (`Native.onUiMode`).
use std::sync::atomic::{AtomicI32, Ordering::Relaxed};

const NIGHT_MASK: i32 = 0x30; // Configuration.UI_MODE_NIGHT_MASK
const NIGHT_YES: i32 = 0x20; // Configuration.UI_MODE_NIGHT_YES

static UI_MODE: AtomicI32 = AtomicI32::new(0);

/// True when a `uiMode` says the phone is in dark mode.
pub fn is_night(ui_mode: i32) -> bool {
    ui_mode & NIGHT_MASK == NIGHT_YES
}

/// The last `uiMode` the Activity delivered: dark mode on, false until one arrives.
pub fn android_dark() -> bool {
    is_night(UI_MODE.load(Relaxed))
}

#[cfg(target_os = "android")]
mod jni_entry {
    use jni::{EnvUnowned, objects::JClass};

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_Native_nativeOnUiMode<'l>(_: EnvUnowned<'l>, _: JClass<'l>, ui_mode: jni::sys::jint) {
        super::UI_MODE.store(ui_mode, super::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn night_bits_map_to_dark_and_the_rest_to_light() {
        assert!(is_night(0x21)); // UI_MODE_TYPE_NORMAL | NIGHT_YES
        assert!(is_night(0x20 | 0x04)); // with another type bit set
        assert!(!is_night(0x11)); // NIGHT_NO
        assert!(!is_night(0x01)); // NIGHT_UNDEFINED
        assert!(!is_night(0));
    }
}
