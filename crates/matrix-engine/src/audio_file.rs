//! Ogg/Opus (opus-pure) and Ogg/Vorbis (lewton) decoding in pure Rust, plus the waveform of the same samples.
//!
//! One decode feeds both the player and the bubble's waveform: callers keep the
//! [`DecodedAudio`] and take the waveform from [`waveform`], never a second pass.
use crate::media::MediaError;
use opus_pure::{MAX_PACKET_SAMPLES, OggOpusReader, Trim};
use zeroize::Zeroizing;

#[cfg(test)]
thread_local! { static LIMIT_REJECT_CAPACITY: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

/// Opus decodes to 8/12/16/24/48 kHz only; 48 kHz needs no resampling for playback.
pub const DECODE_RATE: u32 = 48_000;

/// Waveform points the bubble draws (MSC1767 allows up to 120; `voice.rs` sends 100).
pub const WAVEFORM_POINTS: usize = 100;

/// Sample rates sound really has; Vorbis takes its rate from the file.
const VORBIS_RATES: std::ops::RangeInclusive<u32> = 8_000..=192_000;
/// As much PCM as a video's decoded sound may take (`video_webm`), in mono `f32` samples.
const MAX_VORBIS_SAMPLES: usize = crate::media::MAX_SAVE_BYTES / 4;

/// Mono samples at [`DECODE_RATE`]. Stereo and multichannel sources are mixed down.
pub struct DecodedAudio {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

/// Ogg/Opus, Ogg/Vorbis or PCM WAV bytes to mono samples (our own notes are WAV, see `voice.rs` in matrix-desktop).
pub fn decode_audio(bytes: &[u8]) -> Result<DecodedAudio, MediaError> {
    decode_audio_inner(bytes, None).map_err(|error| match error {
        LimitedDecodeError::Decode(error) => error,
        LimitedDecodeError::TooLong => MediaError::TooLarge,
    })
}

#[derive(Debug)]
pub enum LimitedDecodeError {
    TooLong,
    Decode(MediaError),
}
impl From<MediaError> for LimitedDecodeError {
    fn from(error: MediaError) -> Self { Self::Decode(error) }
}

pub fn decode_audio_limited(bytes: &[u8], max_secs: u32) -> Result<DecodedAudio, LimitedDecodeError> {
    decode_audio_inner(bytes, Some(max_secs))
}

fn decode_audio_inner(bytes: &[u8], max_secs: Option<u32>) -> Result<DecodedAudio, LimitedDecodeError> {
    if bytes.get(..4) == Some(b"RIFF") && bytes.get(8..12) == Some(b"WAVE") {
        decode_wav(bytes, max_secs)
    } else if bytes.starts_with(b"OggS") && bytes.get(28..35) == Some(b"\x01vorbis") {
        // The first page holds only the identification header: one segment, so it starts at byte 28.
        // A panic in the decoder is a bad file.
        std::panic::catch_unwind(|| decode_ogg_vorbis(bytes, max_secs)).unwrap_or_else(|_| Err(MediaError::Failed.into()))
    } else {
        decode_ogg_opus_inner(bytes, max_secs)
    }
}

/// Ogg/Vorbis at the file's own sample rate. The comment header is skipped unread: its lengths come from the file.
// shortcut: only the first logical stream is played; read the next one's headers if chained files show up.
fn decode_ogg_vorbis(bytes: &[u8], max_secs: Option<u32>) -> Result<DecodedAudio, LimitedDecodeError> {
    use lewton::{audio, header};
    const BAD: MediaError = MediaError::UnsupportedType;
    let mut reader = ogg::PacketReader::new(std::io::Cursor::new(bytes));
    let first = reader.read_packet_expected().map_err(|_| BAD)?;
    let serial = first.stream_serial();
    let mut next = || loop {
        match reader.read_packet() {
            Ok(Some(packet)) if packet.stream_serial() != serial => continue,
            other => break other,
        }
    };
    let ident = header::read_header_ident(&first.data).map_err(|_| BAD)?;
    let (channels, rate) = (ident.audio_channels, ident.audio_sample_rate);
    // The rate turns `max_secs` into samples, so a made-up one would lift that limit.
    if !(1..=8).contains(&channels) || !VORBIS_RATES.contains(&rate) {
        return Err(BAD.into());
    }
    next().ok().flatten().ok_or(BAD)?;
    let setup = next().ok().flatten().ok_or(BAD)?;
    let setup = header::read_header_setup(&setup.data, channels, (ident.blocksize_0, ident.blocksize_1)).map_err(|_| BAD)?;
    let mut window = audio::PreviousWindowRight::new();
    let ceiling = max_secs.map_or(u64::MAX, |s| u64::from(rate) * u64::from(s)).min(MAX_VORBIS_SAMPLES as u64) as usize;
    let mut samples = Zeroizing::new(Vec::<f32>::new());
    while let Some(packet) = next().map_err(|_| MediaError::Failed)? {
        let block = audio::read_audio_packet(&ident, &setup, &packet.data, &mut window).map_err(|_| MediaError::Failed)?;
        let block: Vec<Zeroizing<Vec<i16>>> = block.into_iter().map(Zeroizing::new).collect();
        let length = block.first().map_or(0, |channel| channel.len());
        let total = samples.len() + length;
        // Silence costs a few bytes a second: the samples are bounded whatever the file's size.
        if total > ceiling {
            return Err(LimitedDecodeError::TooLong);
        }
        // A growing `Vec` holds the old and the new buffer at once: past a sixteenth of the ceiling, take all of it.
        if total > samples.capacity() {
            let next = total.max(samples.capacity() * 2);
            let next = if next > ceiling / 16 { ceiling } else { next };
            let more = next - samples.len();
            samples.reserve_exact(more);
        }
        samples.extend((0..length).map(|i| block.iter().map(|channel| f32::from(channel[i]) / 32768.0).sum::<f32>() / f32::from(channels)));
        // The last page says where the sound ends inside its last block.
        if packet.last_in_stream() {
            samples.truncate(usize::try_from(packet.absgp_page()).unwrap_or(usize::MAX));
        }
    }
    if samples.is_empty() {
        return Err(MediaError::Failed.into());
    }
    Ok(DecodedAudio { samples: std::mem::take(&mut *samples), sample_rate: rate })
}

/// 16-bit PCM WAV, any channel count mixed down. Anything else is `UnsupportedType`, never a panic.
fn decode_wav(bytes: &[u8], max_secs: Option<u32>) -> Result<DecodedAudio, LimitedDecodeError> {
    let (mut channels, mut rate, mut bits, mut data) = (0usize, 0u32, 0u16, None);
    let mut at = 12;
    while let Some(head) = bytes.get(at..at + 8) {
        let size = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        let body = bytes.get(at + 8..(at + 8).saturating_add(size).min(bytes.len())).unwrap_or_default();
        match &head[..4] {
            b"fmt " if body.len() >= 16 => {
                if u16::from_le_bytes([body[0], body[1]]) != 1 {
                    return Err(MediaError::UnsupportedType.into());
                }
                channels = usize::from(u16::from_le_bytes([body[2], body[3]]));
                rate = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
                bits = u16::from_le_bytes([body[14], body[15]]);
            }
            b"data" => data = Some(body),
            _ => {}
        }
        at = (at + 8).saturating_add(size).saturating_add(size & 1);
    }
    let (Some(data), true) = (data, channels > 0 && rate > 0 && bits == 16) else {
        return Err(MediaError::UnsupportedType.into());
    };
    if max_secs.is_some_and(|s| (data.len() / (2 * channels)) as u64 > u64::from(rate) * u64::from(s)) {
        return Err(LimitedDecodeError::TooLong);
    }
    let samples: Vec<f32> = data
        .chunks_exact(2 * channels)
        .map(|frame| frame.as_chunks::<2>().0.iter().map(|&b| f32::from(i16::from_le_bytes(b)) / 32768.0).sum::<f32>() / channels as f32)
        .collect();
    if samples.is_empty() {
        return Err(MediaError::Failed.into());
    }
    Ok(DecodedAudio { samples, sample_rate: rate })
}

/// Ogg/Opus bytes to mono samples. Empty, truncated, non-Ogg or undecodable input is
/// a failure, never a panic.
pub fn decode_ogg_opus(bytes: &[u8]) -> Result<DecodedAudio, MediaError> {
    decode_ogg_opus_inner(bytes, None).map_err(|error| match error {
        LimitedDecodeError::Decode(error) => error,
        LimitedDecodeError::TooLong => MediaError::TooLarge,
    })
}

fn decode_ogg_opus_inner(bytes: &[u8], max_secs: Option<u32>) -> Result<DecodedAudio, LimitedDecodeError> {
    if bytes.is_empty() {
        return Err(MediaError::UnsupportedType.into());
    }
    let mut reader =
        OggOpusReader::new(std::io::Cursor::new(bytes)).map_err(|_| MediaError::UnsupportedType)?;
    let head = reader.head().clone();
    let channels = usize::from(head.channel_count);
    if channels == 0 {
        return Err(MediaError::UnsupportedType.into());
    }
    let rate = DECODE_RATE as i32;
    let mut decoder = head.decoder(rate).map_err(|_| MediaError::Failed)?;
    let mut trim = Trim::new(&head, rate, channels).map_err(|_| MediaError::Failed)?;
    let mut block = Zeroizing::new(vec![0.0f32; MAX_PACKET_SAMPLES * channels]);
    let mut samples = Zeroizing::new(Vec::<f32>::new());
    for packet in reader.packets() {
        let packet = packet.map_err(|_| MediaError::Failed)?;
        let n = decoder
            .decode(&packet.data, MAX_PACKET_SAMPLES, &mut block)
            .map_err(|_| MediaError::Failed)?;
        let kept = trim.keep(&packet, &block[..n * channels]);
        if max_secs.is_some_and(|s| samples.len().saturating_add(kept.len().div_ceil(channels)) as u64 > u64::from(DECODE_RATE) * u64::from(s)) {
            #[cfg(test)]
            LIMIT_REJECT_CAPACITY.with(|v| v.set(samples.capacity()));
            return Err(LimitedDecodeError::TooLong);
        }
        if let Some(seconds) = max_secs {
            let needed = samples.len() + kept.len().div_ceil(channels);
            if needed > samples.capacity() {
                let cap = (u64::from(DECODE_RATE) * u64::from(seconds)).min(usize::MAX as u64) as usize;
                let next = needed.max(samples.capacity().saturating_mul(2)).min(cap);
                let additional = next - samples.len();
                samples.reserve_exact(additional);
            }
        }
        if channels == 1 {
            samples.extend_from_slice(kept);
        } else {
            samples.extend(
                kept.chunks(channels)
                    .map(|frame| frame.iter().sum::<f32>() / channels as f32),
            );
        }
    }
    if samples.is_empty() {
        return Err(MediaError::Failed.into());
    }
    Ok(DecodedAudio {
        samples: std::mem::take(&mut *samples),
        sample_rate: DECODE_RATE,
    })
}

/// MSC1767 waveform: `points` peaks in 0..=1, the same shape `voice.rs` writes.
pub fn waveform(samples: &[f32], points: usize) -> Vec<f32> {
    if samples.is_empty() || points == 0 {
        return Vec::new();
    }
    let chunk = samples.len().div_ceil(points);
    samples
        .chunks(chunk)
        .map(|c| c.iter().fold(0.0f32, |m, s| m.max(s.abs())).min(1.0))
        .collect()
}

/// `values` (0..=1) reduced or stretched to exactly `k` bars: the peak of each bucket.
pub fn bars(values: &[f32], k: usize) -> Vec<f32> {
    let n = values.len();
    (0..if n == 0 { 0 } else { k })
        .map(|i| {
            let from = i * n / k;
            let to = ((i + 1) * n / k).clamp(from + 1, n);
            values[from..to].iter().fold(0.0f32, |m, v| m.max(*v))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{DECODE_RATE, bars, decode_audio, decode_ogg_opus, waveform};

    #[test]
    fn decodes_ogg_vorbis() {
        // ffmpeg -f lavfi -i sine=frequency=440:sample_rate=44100:duration=1 -ac 2 -c:a libvorbis -fflags +bitexact vorbis_tone.ogg
        let ogg = include_bytes!("../tests/fixtures/vorbis_tone.ogg");
        let audio = decode_audio(ogg).unwrap();
        assert_eq!(audio.sample_rate, 44_100);
        assert!((43_000..=46_000).contains(&audio.samples.len()), "{}", audio.samples.len());
        assert!(audio.samples.iter().any(|s| s.abs() > 0.05));
        assert!(super::decode_audio_limited(ogg, 2).is_ok());
        assert!(matches!(super::decode_audio_limited(ogg, 0), Err(super::LimitedDecodeError::TooLong)));
        // Cut anywhere or damaged: an error or less sound, never a panic.
        for end in (0..ogg.len()).step_by(97) {
            let _ = super::decode_ogg_vorbis(&ogg[..end], None);
        }
        let mut bytes = ogg.to_vec();
        for i in (0..bytes.len()).step_by(13) {
            bytes[i] ^= 0x5a;
            let _ = super::decode_ogg_vorbis(&bytes, None);
            bytes[i] ^= 0x5a;
        }
    }

    #[test]
    fn decodes_a_pcm_wav_and_refuses_other_formats() {
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36u32 + 8).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&[1, 0, 1, 0]);
        wav.extend_from_slice(&16_000u32.to_le_bytes());
        wav.extend_from_slice(&32_000u32.to_le_bytes());
        wav.extend_from_slice(&[2, 0, 16, 0]);
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&8u32.to_le_bytes());
        for s in [0i16, 16384, -16384, 32767] {
            wav.extend_from_slice(&s.to_le_bytes());
        }
        let audio = decode_audio(&wav).unwrap();
        assert_eq!((audio.sample_rate, audio.samples.len()), (16_000, 4));
        assert!((audio.samples[1] - 0.5).abs() < 1e-3);
        assert!(decode_audio(&wav[..30]).is_err());
        assert!(decode_audio(b"RIFF\0\0\0\0WAVEjunk").is_err());
    }

    /// A real Ogg/Opus stream: the crate encodes, so no fixture file is needed.
    fn sample_ogg(rate: u32, seconds: f32, amplitude: f32) -> Vec<u8> {
        use opus_pure::{Application, MAX_PACKET_BYTES, OggOpusWriter, OpusEncoder, OpusHead};
        let frame = (rate / 50) as usize; // 20 ms
        let total = ((rate as f32 * seconds) as usize).div_ceil(frame) * frame;
        let pcm: Vec<f32> = (0..total)
            .map(|i| amplitude * (i as f32 * 0.05).sin())
            .collect();
        let mut encoder = OpusEncoder::new(rate as i32, 1, Application::Audio).unwrap();
        let head = OpusHead::for_encoder(&encoder, rate);
        let mut writer = OggOpusWriter::new(Vec::new(), head).unwrap();
        let mut packet = vec![0u8; MAX_PACKET_BYTES];
        for block in pcm.chunks_exact(frame) {
            let n = encoder.encode(block, frame, &mut packet).unwrap();
            writer.write_packet(&packet[..n]).unwrap();
        }
        writer.finish().unwrap()
    }

    #[test]
    fn limited_decode_rejects_long_ogg_and_accepts_short_ogg() {
        let short = sample_ogg(48_000, 0.5, 0.4);
        let long = sample_ogg(48_000, 1.5, 0.4);
        assert!(super::decode_audio_limited(&short, 1).is_ok());
        super::LIMIT_REJECT_CAPACITY.with(|v| v.set(0));
        assert!(matches!(super::decode_audio_limited(&long, 1), Err(super::LimitedDecodeError::TooLong)));
        super::LIMIT_REJECT_CAPACITY.with(|v| assert!((1..=DECODE_RATE as usize).contains(&v.get())));
    }

    #[test]
    fn broken_or_empty_input_fails_without_panicking() {
        assert!(decode_ogg_opus(&[]).is_err());
        assert!(decode_ogg_opus(b"not an ogg file at all").is_err());
        assert!(decode_ogg_opus(&[0u8; 512]).is_err());
        // A truncated real stream: the Ogg header alone is not decodable audio.
        let ogg = sample_ogg(48_000, 0.2, 0.4);
        assert!(decode_ogg_opus(&ogg[..16]).is_err());
    }

    #[test]
    fn a_real_note_decodes_to_mono_at_the_playback_rate() {
        let ogg = sample_ogg(48_000, 0.5, 0.5);
        let audio = decode_ogg_opus(&ogg).unwrap();
        assert_eq!(audio.sample_rate, DECODE_RATE);
        // ~0.5 s at 48 kHz, allowing for Opus pre-skip and frame padding.
        let secs = audio.samples.len() as f32 / DECODE_RATE as f32;
        assert!((0.4..0.6).contains(&secs), "{secs}");
        assert!(audio.samples.iter().all(|s| s.abs() <= 1.0));
    }

    #[test]
    fn waveform_is_bounded_and_has_one_point_per_chunk() {
        let samples: Vec<f32> = (0..48_000).map(|i| (i as f32 / 100.0).sin()).collect();
        for points in [1usize, 10, 100, 500] {
            let w = waveform(&samples, points);
            assert!((1..=points).contains(&w.len()), "{points}: {}", w.len());
            assert!(w.iter().all(|v| (0.0..=1.0).contains(v)));
        }
        assert!(waveform(&[], 10).is_empty());
        assert!(waveform(&samples, 0).is_empty());
    }

    #[test]
    fn the_waveform_tracks_the_boom_of_the_note() {
        // First second quiet, second second loud: the two halves must differ.
        let samples: Vec<f32> = (0..96_000)
            .map(|i| if i < 48_000 { 0.0 } else { 0.8 })
            .collect();
        let w = waveform(&samples, 2);
        assert_eq!(w.len(), 2);
        assert!(w[0] < 0.05, "{}", w[0]);
        assert!(w[1] > 0.7, "{}", w[1]);
    }

    #[test]
    fn bars_take_the_peak_of_each_bucket_and_stretch_short_input() {
        // 1024-scale amplitudes as Element sends them, 8 values -> 4 bars.
        let wave: Vec<f32> = [0, 1024, 512, 256, 0, 0, 1024, 768].iter().map(|v| *v as f32 / 1024.).collect();
        assert_eq!(bars(&wave, 4), vec![1.0, 0.5, 0.0, 1.0]);
        // 2 values -> 4 bars: each repeated.
        assert_eq!(bars(&[0.25, 0.75], 4), vec![0.25, 0.25, 0.75, 0.75]);
        // Raw samples through `waveform` then `bars`: one loud second in the middle shows.
        let samples: Vec<f32> = (0..48_000).map(|i| if (20_000..28_000).contains(&i) { 0.9 } else { 0.0 }).collect();
        let b = bars(&waveform(&samples, 100), 50);
        assert_eq!(b.len(), 50);
        assert!(b[0] == 0.0 && b[49] == 0.0 && b.iter().any(|v| *v > 0.8));
        assert!(bars(&[], 5).is_empty() && bars(&wave, 0).is_empty());
    }
}
