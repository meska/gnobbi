//! Microphone capture (cpal) into mono 16-bit samples; encoding lives in `matrix_desktop::voice`.
use cpal::{
    FromSample, Sample, SampleFormat, SizedSample,
    traits::{DeviceTrait, StreamTrait},
};
use crate::audio_session::Hold;
use std::sync::{Arc, Mutex};

fn peak(samples: &[i16]) -> f32 {
    f32::from(samples.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0).min(i16::MAX as u16)) / f32::from(i16::MAX)
}

pub struct Recorder {
    _stream: cpal::Stream,
    samples: Arc<Mutex<Vec<i16>>>,
    rate: u32,
    max: usize,
    started: std::time::Instant,
    /// The audio session stays the recorder's. After `_stream`: drop order matters.
    _hold: Hold,
}

/// Mono mix of interleaved frames, appended as i16.
fn push<T: SizedSample>(data: &[T], channels: usize, max: usize, out: &Mutex<Vec<i16>>)
where
    f32: FromSample<T>,
{
    let Ok(mut out) = out.lock() else { return };
    if out.len() >= max {
        return;
    }
    out.extend(data.chunks(channels).map(|frame| {
        let mean = frame.iter().map(|s| f32::from_sample(*s)).sum::<f32>() / channels as f32;
        (mean.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16
    }));
}

/// `start` error that is not an error: the system permission prompt is up (raised by `start` on iOS, by `pick::mic_allowed` on Android); the app retries on `permission_granted`.
pub const PERMISSION_PENDING: &str = "";

/// Where the sound of the call comes out, as the system routes it now.
#[cfg(target_os = "ios")]
pub fn call_output() -> Option<crate::call_state::Output> {
    use crate::call_state::Output;
    use objc2_avf_audio::{AVAudioSession, AVAudioSessionPortBuiltInReceiver, AVAudioSessionPortBuiltInSpeaker};
    // No pool on the tokio thread that polls this: what the route read autoreleases would stay for good.
    objc2::rc::autoreleasepool(|_| {
        // SAFETY: plain AVAudioSession reads on the shared session.
        unsafe {
            let outputs = AVAudioSession::sharedInstance().currentRoute().outputs();
            let port = outputs.firstObject()?.portType();
            Some(match () {
                () if AVAudioSessionPortBuiltInReceiver.is_some_and(|p| *p == *port) => Output::Earpiece,
                () if AVAudioSessionPortBuiltInSpeaker.is_some_and(|p| *p == *port) => Output::Speaker,
                () => Output::External,
            })
        }
    })
}

/// The loudspeaker, or (`false`) whatever the system routes to by itself.
#[cfg(target_os = "ios")]
pub fn call_speaker(on: bool) {
    use objc2_avf_audio::{AVAudioSession, AVAudioSessionPortOverride};
    objc2::rc::autoreleasepool(|_| {
        let port = if on { AVAudioSessionPortOverride::Speaker } else { AVAudioSessionPortOverride::None };
        // SAFETY: plain AVAudioSession call on the shared session.
        if let Err(error) = unsafe { AVAudioSession::sharedInstance().overrideOutputAudioPort_error(port) } {
            log::warn!("gnobbi call speaker: {error}");
        }
    });
}

#[cfg(any(target_os = "ios", target_os = "android"))]
static GRANTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(any(target_os = "ios", target_os = "android"))]
static DENIED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// True once, after the user taps «Consenti» on the system prompt.
pub fn permission_granted() -> bool {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    return GRANTED.swap(false, std::sync::atomic::Ordering::Relaxed);
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    false
}

/// The line to show, once, after the user refused the system prompt.
pub fn permission_denied() -> Option<&'static str> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    if DENIED.swap(false, std::sync::atomic::Ordering::Relaxed) {
        return Some(denied());
    }
    None
}

/// Android: the answer of `MainActivity.requestMic`, from `Native.onMicPermission`.
#[cfg(target_os = "android")]
mod jni_entry {
    use jni::{EnvUnowned, objects::JClass};
    use std::sync::atomic::Ordering::Relaxed;

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_Native_nativeOnMicPermission<'l>(_: EnvUnowned<'l>, _: JClass<'l>, ok: jni::sys::jboolean) {
        (if ok { &super::GRANTED } else { &super::DENIED }).store(true, Relaxed);
    }
}

/// iOS: the first use raises the system permission prompt (`PERMISSION_PENDING`, retried after «Consenti»).
#[cfg(target_os = "ios")]
#[allow(deprecated)] // the AVAudioApplication replacement is iOS 17+ only and this one still works
pub fn mic_permission(repaint: impl Fn() + Send + 'static) -> Result<(), &'static str> {
    use objc2_avf_audio::{AVAudioSession, AVAudioSessionRecordPermission as P};
    // SAFETY: plain AVAudioSession calls; the block outlives the call (UIKit copies it).
    unsafe {
        let session = AVAudioSession::sharedInstance();
        match session.recordPermission() {
            P::Granted => Ok(()),
            P::Undetermined => {
                session.requestRecordPermission(&block2::RcBlock::new(move |ok: objc2::runtime::Bool| {
                    (if ok.as_bool() { &GRANTED } else { &DENIED }).store(true, std::sync::atomic::Ordering::Relaxed);
                    repaint();
                }));
                Err(PERMISSION_PENDING)
            }
            P::Denied => Err(denied()), // same line as the first refusal
            _ => Err(no_mic()),
        }
    }
}

/// The session must be PlayAndRecord and active or the input unit stays silent.
#[cfg(target_os = "ios")]
fn record_session() -> Result<(), &'static str> {
    use objc2_avf_audio::{AVAudioSession, AVAudioSessionCategoryOptions, AVAudioSessionCategoryPlayAndRecord};
    // SAFETY: plain AVAudioSession calls on the shared session.
    unsafe {
        let session = AVAudioSession::sharedInstance();
        let category = AVAudioSessionCategoryPlayAndRecord.ok_or(no_mic())?;
        let options = AVAudioSessionCategoryOptions(crate::audio_session::record_options() as _);
        session.setCategory_withOptions_error(category, options).map_err(|_| no_mic())?;
        session.setActive_error(true).map_err(|_| no_mic())
    }
}

/// The session of a call, until dropped: voice notes and videos leave it alone. WebRTC's VPIO unit adds the
/// voice-chat mode itself.
#[cfg(target_os = "ios")]
pub fn call_session() -> Result<Hold, &'static str> {
    let hold = Hold::call();
    record_session().inspect_err(|error| log::warn!("gnobbi call audio session: {error}"))?;
    Ok(hold)
}

/// Again once the media runs: WebRTC may have set the category with its own options.
#[cfg(target_os = "ios")]
pub fn call_route() {
    if let Err(error) = record_session() {
        log::warn!("gnobbi call audio route: {error}");
    }
}

#[cfg(any(target_os = "ios", target_os = "android"))]
fn denied() -> &'static str {
    crate::i18n::t("Microphone access was denied. Allow it in the system settings and try again.")
}

fn no_mic() -> &'static str {
    crate::i18n::t("Microphone not available")
}

impl Recorder {
    /// Starts capturing from the default input device; the error is the one line shown to the user.
    pub fn start(upload_limit: u64, repaint: impl Fn() + Send + 'static) -> Result<Self, &'static str> {
        Self::start_on(None, upload_limit, repaint)
    }

    /// Like `start`, from the microphone chosen in «Audio» while it is plugged in.
    pub fn start_on(microphone: Option<&str>, upload_limit: u64, _repaint: impl Fn() + Send + 'static) -> Result<Self, &'static str> {
        // A failed start drops it, which gives the session back.
        let hold = Hold::recording();
        #[cfg(target_os = "ios")]
        {
            mic_permission(_repaint)?;
            record_session()?;
        }
        let device = crate::audio_device::input(microphone).ok_or(no_mic())?;
        let config = device.default_input_config().map_err(|_| no_mic())?;
        let channels = usize::from(config.channels()).max(1);
        let rate = config.sample_rate();
        let samples = Arc::new(Mutex::new(Vec::new()));
        let sink = samples.clone();
        // The note stops growing at 5 minutes or at the server's upload limit; the composer then ends it (`is_full`).
        let max = crate::max_note_samples(rate, upload_limit);
        let err = |_| {};
        let format = config.sample_format();
        let mut config: cpal::StreamConfig = config.into();
        crate::audio_device::short_buffer(&device, &mut config);
        let stream = match format {
            SampleFormat::F32 => device.build_input_stream(
                config,
                move |d: &[f32], _: &_| push(d, channels, max, &sink),
                err,
                None,
            ),
            SampleFormat::I16 => device.build_input_stream(
                config,
                move |d: &[i16], _: &_| push(d, channels, max, &sink),
                err,
                None,
            ),
            SampleFormat::I32 => device.build_input_stream(
                config,
                move |d: &[i32], _: &_| push(d, channels, max, &sink),
                err,
                None,
            ),
            _ => return Err(no_mic()),
        }
        .map_err(|_| no_mic())?;
        stream.play().map_err(|_| no_mic())?;
        Ok(Self {
            _stream: stream,
            samples,
            rate,
            max,
            started: std::time::Instant::now(),
            _hold: hold,
        })
    }

    /// The cap is reached: nothing more is captured.
    pub fn is_full(&self) -> bool {
        self.samples.lock().unwrap_or_else(|e| e.into_inner()).len() >= self.max
    }

    pub fn elapsed_secs(&self) -> u64 {
        self.started.elapsed().as_secs()
    }

    /// How loud the last tenth of a second was, 0..=1: what a level meter shows.
    pub fn level(&self) -> f32 {
        let samples = self.samples.lock().unwrap_or_else(|e| e.into_inner());
        peak(&samples[samples.len().saturating_sub(self.rate as usize / 10)..])
    }

    /// Stops the stream and returns what was captured.
    pub fn finish(self) -> (Vec<i16>, u32) {
        let Self {
            _stream,
            samples,
            rate,
            ..
        } = self;
        drop(_stream);
        let samples = std::mem::take(&mut *samples.lock().unwrap_or_else(|e| e.into_inner()));
        (samples, rate)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_level_is_the_loudest_sample() {
        assert_eq!(super::peak(&[]), 0.0);
        assert_eq!(super::peak(&[0, 0]), 0.0);
        assert_eq!(super::peak(&[10, i16::MIN, 3]), 1.0);
        assert!((super::peak(&[-16384, 100]) - 0.5).abs() < 0.001);
    }
}
