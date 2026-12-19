//! In-memory audio preparation and the speech-to-text contract.
use zeroize::Zeroizing;

pub const LIMITE_DURATA: u32 = 600;

pub struct Pcm16k(pub Zeroizing<Vec<f32>>);
pub enum Lang { Auto, Tag(String) }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability { Ready, NeedsModel { id: &'static str, bytes: u64 }, NeedsSystemAsset, Unsupported }
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineId { Whisper(String), Apple }
pub struct Transcript {
    pub text: Zeroizing<String>,
    pub lang: Option<String>,
    pub engine: EngineId,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SttError { Unsupported, NoModel, ModelInvalid, TooLong, Decode, NoSpeech, Cancelled, Engine }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend { Whisper, Apple, Unsupported }

pub fn select_backend(os: &str, major: u32) -> Backend {
    match os {
        "linux" | "windows" | "android" => Backend::Whisper,
        "macos" if major >= 26 => Backend::Apple,
        "macos" if major >= 12 => Backend::Whisper,
        "ios" if major >= 26 => Backend::Apple,
        // shortcut: ramo iOS<26 da P10, card TV-P10*
        _ => Backend::Unsupported,
    }
}

pub fn availability(_lang: &Lang) -> Availability {
    #[cfg(feature = "stt-whisper")]
    {
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        let major = u32::try_from(objc2_foundation::NSProcessInfo::processInfo().operatingSystemVersion().majorVersion).unwrap_or(0);
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        let major = 0;
        match select_backend(std::env::consts::OS, major) {
            Backend::Whisper => Availability::NeedsModel { id: "base-q5_1", bytes: 59_707_625 },
            Backend::Apple => Availability::NeedsSystemAsset,
            Backend::Unsupported => Availability::Unsupported,
        }
    }
    #[cfg(not(feature = "stt-whisper"))]
    Availability::Unsupported
}

#[cfg(feature = "stt-whisper")]
pub async fn fetch_audio(
    client: &matrix_sdk::Client,
    source: matrix_sdk::ruma::events::room::MediaSource,
    tag: &crate::RequestTag,
    progress: impl FnMut(usize),
) -> Result<Pcm16k, SttError> {
    let bytes = crate::video_file::fetch_bytes(client, source, crate::media::MAX_MEDIA_BYTES, tag, progress)
        .await.map_err(|e| if e == crate::media::MediaError::Cancelled { SttError::Cancelled } else { SttError::Engine })?;
    decode_bytes(bytes)
}

#[cfg(feature = "stt-whisper")]
pub fn decode_bytes(bytes: Vec<u8>) -> Result<Pcm16k, SttError> {
    let bytes = Zeroizing::new(bytes);
    let decoded = crate::audio_file::decode_audio_limited(&bytes, LIMITE_DURATA)
        .map_err(|e| match e {
            crate::audio_file::LimitedDecodeError::TooLong => SttError::TooLong,
            crate::audio_file::LimitedDecodeError::Decode(_) => SttError::Decode,
        });
    drop(bytes);
    let decoded = decoded?;
    let samples = Zeroizing::new(decoded.samples);
    resample(&samples, decoded.sample_rate)
}

#[cfg(feature = "stt-whisper")]
fn resample(input: &[f32], rate: u32) -> Result<Pcm16k, SttError> {
    if rate == 0 { return Err(SttError::Decode); }
    let len = (input.len() as u64 * 16_000 / u64::from(rate)) as usize;
    let mut output = Zeroizing::new(Vec::with_capacity(len));
    if rate == 16_000 {
        output.extend_from_slice(input);
        return Ok(Pcm16k(output));
    }
    const HALF: i64 = 48;
    const PHASES: usize = 256;
    let cutoff = (7_200.0_f64 / f64::from(rate)).min(0.45);
    let mut kernels = vec![[0.0_f32; 97]; PHASES];
    for (phase, kernel) in kernels.iter_mut().enumerate() {
        let fraction = phase as f64 / PHASES as f64;
        let mut sum = 0.0;
        for (tap, weight) in kernel.iter_mut().enumerate() {
            let x = tap as f64 - HALF as f64 - fraction;
            let sinc = if x.abs() < 1e-12 { 2.0 * cutoff } else { (2.0 * std::f64::consts::PI * cutoff * x).sin() / (std::f64::consts::PI * x) };
            let window = 0.42 + 0.5 * (std::f64::consts::PI * x / (HALF as f64 + 1.0)).cos() + 0.08 * (2.0 * std::f64::consts::PI * x / (HALF as f64 + 1.0)).cos();
            *weight = (sinc * window) as f32;
            sum += f64::from(*weight);
        }
        for weight in kernel { *weight /= sum as f32; }
    }
    for i in 0..len {
        let position = i as u64 * u64::from(rate);
        let center = (position / 16_000) as i64;
        let phase = ((position % 16_000) * PHASES as u64 / 16_000) as usize;
        let mut value = 0.0;
        for (tap, weight) in kernels[phase].iter().enumerate() {
            let index = (center + tap as i64 - HALF).clamp(0, input.len() as i64 - 1) as usize;
            value += input[index] * weight;
        }
        output.push(value.clamp(-1.0, 1.0));
    }
    Ok(Pcm16k(output))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_backend_for_each_platform_and_version() {
        for (os, version, expected) in [
            ("linux", 0, Backend::Whisper), ("windows", 0, Backend::Whisper),
            ("android", 0, Backend::Whisper), ("macos", 12, Backend::Whisper),
            ("macos", 25, Backend::Whisper), ("macos", 26, Backend::Apple),
            ("ios", 17, Backend::Unsupported), ("ios", 25, Backend::Unsupported),
            ("ios", 26, Backend::Apple), ("other", 26, Backend::Unsupported),
        ] { assert_eq!(select_backend(os, version), expected); }
    }

    #[cfg(feature = "stt-whisper")]
    #[test]
    fn fir_rejects_aliasing_and_preserves_speech_band() {
        fn rms(v: &[f32]) -> f32 { (v.iter().map(|x| x*x).sum::<f32>() / v.len() as f32).sqrt() }
        fn tone(hz: f32) -> Vec<f32> { (0..48_000).map(|i| (std::f32::consts::TAU * hz * i as f32 / 48_000.).sin()).collect() }
        let pass = resample(&tone(1000.), 48_000).unwrap();
        let stop = resample(&tone(12_000.), 48_000).unwrap();
        assert_eq!(pass.0.len(), 16_000);
        assert!(rms(&pass.0[100..15_900]) > 0.65);
        assert!(rms(&stop.0[100..15_900]) < 0.03);
    }

    #[cfg(not(feature = "stt-whisper"))]
    #[test]
    fn disabled_feature_is_unsupported() {
        assert_eq!(availability(&Lang::Auto), Availability::Unsupported);
    }

    #[cfg(feature = "stt-whisper")]
    #[test]
    fn wav_limit_is_checked_before_pcm_conversion() {
        fn wav(frames: u32) -> Vec<u8> {
            let mut wav = Vec::new();
            wav.extend_from_slice(b"RIFF");
            wav.extend_from_slice(&(36 + frames * 2).to_le_bytes());
            wav.extend_from_slice(b"WAVEfmt ");
            wav.extend_from_slice(&16u32.to_le_bytes());
            wav.extend_from_slice(&[1, 0, 1, 0]);
            wav.extend_from_slice(&1u32.to_le_bytes());
            wav.extend_from_slice(&2u32.to_le_bytes());
            wav.extend_from_slice(&[2, 0, 16, 0]);
            wav.extend_from_slice(b"data");
            wav.extend_from_slice(&(frames * 2).to_le_bytes());
            wav.resize(wav.len() + frames as usize * 2, 0);
            wav
        }
        assert!(crate::audio_file::decode_audio_limited(&wav(LIMITE_DURATA), LIMITE_DURATA).is_ok());
        assert!(matches!(decode_bytes(wav(LIMITE_DURATA + 1)), Err(SttError::TooLong)));
    }

    #[cfg(feature = "stt-whisper")]
    #[test]
    fn unsupported_input_returns_decode() {
        assert!(matches!(decode_bytes(vec![1, 2, 3]), Err(SttError::Decode)));
    }
}
