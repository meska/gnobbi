//! Apple 26 backend (SpeechAnalyzer + SpeechTranscriber) over the C boundary of
//! `packaging/apple/stt/gnobbi_stt.h`. The PCM is handed over as a raw pointer and copied into an
//! in-memory buffer by the Swift side: no URL, no file, no temporary storage.
use crate::transcribe::{Availability, EngineId, Lang, Pcm16k, SttError, Transcript};
use std::ffi::{c_char, c_void, CString};
use std::sync::atomic::AtomicBool;
use zeroize::Zeroizing;

unsafe extern "C" {
    fn gnobbi_stt_availability(locale: *const c_char) -> i32;
    fn gnobbi_stt_install(locale: *const c_char, cancel: *const u8, progress: Option<unsafe extern "C" fn(*mut c_void, f64)>, ctx: *mut c_void) -> i32;
    fn gnobbi_stt_transcribe(pcm: *const f32, len: usize, rate: i32, locale: *const c_char, cancel: *const u8, on_text: Option<unsafe extern "C" fn(*mut c_void, *const u8, usize)>, ctx: *mut c_void) -> i32;
}

/// `Auto` becomes the system locale (empty tag); the Swift side decides which languages are served.
fn tag(lang: &Lang) -> Result<CString, SttError> {
    match lang {
        Lang::Auto => Ok(CString::default()),
        Lang::Tag(_) => lang.apple_locale().and_then(|l| CString::new(l).ok()).ok_or(SttError::Unsupported),
    }
}

fn code(result: i32) -> Result<(), SttError> {
    match result {
        0 => Ok(()),
        1 => Err(SttError::Unsupported),
        2 => Err(SttError::NoModel),
        3 => Err(SttError::Cancelled),
        _ => Err(SttError::Engine),
    }
}

/// Read at run time: `SpeechTranscriber.isAvailable`, locale served, asset installed.
pub fn availability(lang: &Lang) -> Availability {
    let Ok(tag) = tag(lang) else { return Availability::Unsupported };
    // SAFETY: `tag` is a valid NUL-terminated string for the duration of the call.
    match unsafe { gnobbi_stt_availability(tag.as_ptr()) } {
        0 => Availability::Ready,
        1 => Availability::NeedsSystemAsset,
        _ => Availability::Unsupported,
    }
}

/// Downloads the system asset. Call only after the user's explicit consent; `progress` is 0..1.
pub fn install_asset<F: FnMut(f32)>(lang: &Lang, cancel: &AtomicBool, mut progress: F) -> Result<(), SttError> {
    unsafe extern "C" fn report<G: FnMut(f32)>(ctx: *mut c_void, fraction: f64) {
        // SAFETY: ctx is the live `&mut F` below, used only while the blocking call runs.
        let callback = unsafe { &mut *ctx.cast::<G>() };
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback(fraction.clamp(0.0, 1.0) as f32)));
    }
    let tag = tag(lang)?;
    // SAFETY: pointers outlive the blocking call; AtomicBool is one byte.
    code(unsafe { gnobbi_stt_install(tag.as_ptr(), (cancel as *const AtomicBool).cast(), Some(report::<F>), (&mut progress as *mut F).cast()) })
}

/// Blocking transcription of one in-memory job. Text stays in zeroizing memory.
pub fn transcribe(pcm: Pcm16k, lang: &Lang, cancel: &AtomicBool) -> Result<Transcript, SttError> {
    unsafe extern "C" fn append(ctx: *mut c_void, text: *const u8, len: usize) {
        // SAFETY: ctx is the live `&mut Zeroizing<String>` below; Swift passes `len` valid bytes.
        let (out, bytes) = unsafe { (&mut *ctx.cast::<Zeroizing<String>>(), std::slice::from_raw_parts(text, len)) };
        if let Ok(s) = std::str::from_utf8(bytes) {
            if !out.is_empty() && !out.ends_with(char::is_whitespace) { out.push(' '); }
            out.push_str(s.trim());
        }
    }
    if cancel.load(std::sync::atomic::Ordering::Acquire) { return Err(SttError::Cancelled); }
    if pcm.0.len() > crate::transcribe::LIMITE_DURATA as usize * 16_000 { return Err(SttError::TooLong); }
    if pcm.0.is_empty() || pcm.0.iter().all(|s| *s == 0.0) { return Err(SttError::NoSpeech); }
    let tag = tag(lang)?;
    let mut text = Zeroizing::new(String::new());
    // SAFETY: pcm, tag, cancel and text outlive the blocking call; Swift copies the samples.
    code(unsafe { gnobbi_stt_transcribe(pcm.0.as_ptr(), pcm.0.len(), 16_000, tag.as_ptr(), (cancel as *const AtomicBool).cast(), Some(append), (&mut text as *mut Zeroizing<String>).cast()) })?;
    if text.trim().is_empty() { return Err(SttError::NoSpeech); }
    Ok(Transcript { text, lang: None, engine: EngineId::Apple })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn availability_is_read_without_crashing_and_other_languages_are_unsupported() {
        assert!(matches!(availability(&Lang::Tag("it".into())), Availability::Ready | Availability::NeedsSystemAsset | Availability::Unsupported));
        assert_eq!(availability(&Lang::Tag("pt".into())), Availability::Unsupported);
        assert_eq!(availability(&Lang::Tag("en\0it".into())), Availability::Unsupported);
    }

    #[test]
    fn unsupported_language_is_reported_before_any_engine_work() {
        let cancel = AtomicBool::new(false);
        let tone = Pcm16k(Zeroizing::new((0..16_000).map(|i| (i as f32 * 0.05).sin() * 0.3).collect()));
        assert!(matches!(transcribe(tone, &Lang::Tag("pt".into()), &cancel), Err(SttError::Unsupported)));
    }

    #[test]
    fn cancelled_silent_and_too_long_inputs_return_before_the_bridge() {
        let cancel = AtomicBool::new(true);
        assert!(matches!(transcribe(Pcm16k(Zeroizing::new(vec![0.1; 16_000])), &Lang::Auto, &cancel), Err(SttError::Cancelled)));
        let idle = AtomicBool::new(false);
        assert!(matches!(transcribe(Pcm16k(Zeroizing::new(vec![0.0; 16_000])), &Lang::Auto, &idle), Err(SttError::NoSpeech)));
        assert!(matches!(transcribe(Pcm16k(Zeroizing::new(vec![0.1; crate::transcribe::LIMITE_DURATA as usize * 16_000 + 1])), &Lang::Auto, &idle), Err(SttError::TooLong)));
    }
}
