//! WebM on Apple: AVFoundation does not open the container, but its decoders take VP9/AV1 and Opus. The tracks are unpacked
//! here (`matroska-demuxer`) and packed again, untouched, as an MP4 in memory (`mp4-atom`), so the player, seek, mute, the
//! poster and the system controller are the ones of any MP4. The file comes from a stranger: everything is bounded.

use matroska_demuxer::{Frame, MatroskaFile, TrackEntry, TrackType};
use mp4_atom::*;
use std::{io::Cursor, result::Result};

const MAX_BYTES: usize = crate::media::MAX_SAVE_BYTES;
const MAX_SAMPLES: usize = 1_000_000;
const MAX_SECONDS: u64 = 4 * 3600;
pub(crate) const MAX_SIDE: u64 = 4096;
pub(crate) const MAX_PIXELS: u64 = 4096 * 2304;

/// Video units per second of the MP4 written here (microseconds); Opus always runs at 48 kHz.
const VIDEO_SCALE: u32 = 1_000_000;
const AUDIO_SCALE: u32 = 48_000;

/// Whether `bytes` are a Matroska/WebM file (the EBML magic).
pub fn is_webm(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3])
}

struct Sample {
    /// Nanoseconds.
    at: u64,
    key: bool,
    data: Vec<u8>,
}

/// The same pictures and sound as an MP4. `decodes` says whether the system has a decoder for a video codec; the error is
/// a short reason with nothing from the file in it.
pub fn to_mp4(webm: &[u8], decodes: impl Fn(&[u8; 4]) -> bool) -> Result<Vec<u8>, &'static str> {
    to_mp4_until(webm, decodes, &std::sync::atomic::AtomicBool::new(false))
}

/// `to_mp4` that gives up when `stop` is set: a VP8 clip is decoded and encoded again, which takes a while.
fn to_mp4_until(webm: &[u8], decodes: impl Fn(&[u8; 4]) -> bool, stop: &std::sync::atomic::AtomicBool) -> Result<Vec<u8>, &'static str> {
    // The demuxer is not ours and the input is hostile: a panic in it (an overflow in a debug build) is a bad file.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| convert(demux(webm)?, decodes, stop))).unwrap_or(Err("damaged file"))
}

struct Tracks {
    video: TrackEntry,
    audio: Option<TrackEntry>,
    pictures: Vec<Sample>,
    sounds: Vec<Sample>,
}

fn demux(webm: &[u8]) -> Result<Tracks, &'static str> {
    if webm.len() > MAX_BYTES {
        return Err("file too large");
    }
    let mut file = MatroskaFile::open(Cursor::new(webm)).map_err(|_| "damaged file")?;
    let scale = file.info().timestamp_scale().get();
    let first = |kind| file.tracks().iter().find(|t| t.track_type() == kind);
    let video = first(TrackType::Video).ok_or("no video track")?.clone();
    let audio = first(TrackType::Audio).cloned();
    if video.content_encodings().is_some() || audio.as_ref().is_some_and(|a| a.content_encodings().is_some()) {
        return Err("compressed or encrypted track");
    }
    let (mut pictures, mut sounds) = (Vec::<Sample>::new(), Vec::<Sample>::new());
    let (mut frame, mut total) = (Frame::default(), 0usize);
    // A file cut in the middle plays up to the cut.
    while let Ok(true) = file.next_frame(&mut frame) {
        let track = if frame.track == video.track_number().get() {
            &mut pictures
        } else if audio.as_ref().is_some_and(|a| frame.track == a.track_number().get()) {
            &mut sounds
        } else {
            continue;
        };
        let at = frame.timestamp.checked_mul(scale).filter(|at| *at <= MAX_SECONDS * 1_000_000_000).ok_or("video too long")?;
        total += frame.data.len();
        if total > webm.len() || track.len() >= MAX_SAMPLES {
            return Err("too many frames");
        }
        if !frame.data.is_empty() {
            track.push(Sample { at, key: frame.is_keyframe == Some(true), data: std::mem::take(&mut frame.data) });
        }
    }
    Ok(Tracks { video, audio, pictures, sounds })
}

/// VP8 has no system decoder: it is taken only where the build can encode it again (`video_vp8`).
const VP8: bool = cfg!(all(feature = "vp8", any(target_os = "ios", target_os = "macos")));

fn convert(tracks: Tracks, decodes: impl Fn(&[u8; 4]) -> bool, stop: &std::sync::atomic::AtomicBool) -> Result<Vec<u8>, &'static str> {
    let Tracks { video, mut audio, mut pictures, mut sounds } = tracks;
    let fourcc: &[u8; 4] = match video.codec_id() {
        "V_VP9" => b"vp09",
        "V_AV1" => b"av01",
        "V_VP8" if VP8 => b"vp08",
        _ => return Err("video codec not supported"),
    };
    if audio.as_ref().is_some_and(|a| a.codec_id() != "A_OPUS") {
        if fourcc != b"vp08" {
            return Err("audio codec not supported");
        }
        // The pictures of a VP8 clip are worth showing without their sound.
        report("sound codec not supported, playing without sound");
        (audio, sounds) = (None, Vec::new());
    }
    let size = video.video().ok_or("damaged file")?;
    let (mut width, mut height) = (size.pixel_width().get(), size.pixel_height().get());
    if width > MAX_SIDE || height > MAX_SIDE || width * height > MAX_PIXELS {
        return Err("picture too large");
    }
    if fourcc != b"vp08" && !decodes(fourcc) {
        return Err("no system decoder for this video");
    }
    let Some(head) = pictures.first() else { return Err("no pictures") };
    let codec = match fourcc {
        b"vp09" => vp9(&head.data, width as u16, height as u16)?,
        b"av01" => av1(&video, width as u16, height as u16)?,
        #[cfg(all(feature = "vp8", any(target_os = "ios", target_os = "macos")))]
        _ => {
            // What the sound leaves of the size limit is for the new pictures.
            let budget = MAX_BYTES.saturating_sub(sounds.iter().map(|s| s.data.len()).sum());
            let h264 = crate::video_vp8::to_h264(pictures.iter().map(|s| (s.at, &s.data[..])), budget, stop)?;
            pictures = h264.pictures.into_iter().map(|p| Sample { at: pictures[p.source].at, key: p.key, data: p.data }).collect();
            (width, height) = (h264.width.into(), h264.height.into());
            let avcc = Avcc::new(&h264.sps, &h264.pps).map_err(|_| "cannot write")?;
            Codec::Avc1(Avc1 { visual: visual(h264.width, h264.height), avcc, ..Default::default() })
        }
        #[cfg(not(all(feature = "vp8", any(target_os = "ios", target_os = "macos"))))]
        _ => {
            let _ = stop;
            return Err("video codec not supported");
        }
    };
    let start = pictures.iter().chain(&sounds).map(|s| s.at).min().unwrap_or(0);

    // Each picture lasts until the next one, the last as long as the one before it.
    let units = |ns: u64| (ns - start) / 1000;
    let mut durations: Vec<u32> = pictures.windows(2).map(|w| clamp(units(w[1].at).saturating_sub(units(w[0].at)))).collect();
    durations.push(durations.last().copied().unwrap_or(VIDEO_SCALE / 30));
    let delay = units(pictures[0].at) / 1000;
    let mut tracks = vec![track(1, *b"vide", VIDEO_SCALE, codec, &pictures, &durations, delay, 0, Some((width as u16, height as u16)))];
    if let (Some(audio), false) = (&audio, sounds.is_empty()) {
        let (codec, skip) = opus(audio)?;
        let durations = opus_durations(&sounds, start);
        let delay = (sounds[0].at - start) / 1_000_000;
        tracks.push(track(2, *b"soun", AUDIO_SCALE, codec, &sounds, &durations, delay, skip, None));
    }
    write(tracks, [&pictures, &sounds])
}

fn clamp(n: u64) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn visual(width: u16, height: u16) -> Visual {
    Visual { data_reference_index: 1, width, height, horizresolution: 72.into(), vertresolution: 72.into(), frame_count: 1, compressor: Default::default(), depth: 24 }
}

fn vp9(first: &[u8], width: u16, height: u16) -> Result<Codec, &'static str> {
    // Frame header: marker (2 bits), then the low and high bit of the profile; 2 and 3 carry more than 8 bits.
    let head = first.first().copied().unwrap_or(0);
    let profile = ((head >> 5) & 1) | (((head >> 4) & 1) << 1);
    // Profiles 1 and 3 are 4:2:2 and 4:4:4, which the system decoder refuses.
    if profile & 1 == 1 {
        return Err("video format not supported");
    }
    let level = if u32::from(width) * u32::from(height) > 1920 * 1088 { 51 } else { 41 };
    Ok(Codec::Vp09(Vp09 {
        visual: visual(width, height),
        // shortcut: BT.709 whatever the file's Colour element says; read it if HDR or BT.601 clips look off.
        vpcc: VpcC { profile, level, bit_depth: if profile < 2 { 8 } else { 10 }, chroma_subsampling: 1, video_full_range_flag: false, color_primaries: 1, transfer_characteristics: 1, matrix_coefficients: 1, codec_initialization_data: vec![] },
        ..Default::default()
    }))
}

/// Matroska keeps the `av1C` payload as the codec private data.
fn av1(track: &TrackEntry, width: u16, height: u16) -> Result<Codec, &'static str> {
    let Some([0x81, b1, b2, b3, config @ ..]) = track.codec_private() else { return Err("damaged file") };
    Ok(Codec::Av01(Av01 {
        visual: visual(width, height),
        av1c: Av1c {
            seq_profile: b1 >> 5,
            seq_level_idx_0: b1 & 31,
            seq_tier_0: b2 & 0x80 != 0,
            high_bitdepth: b2 & 0x40 != 0,
            twelve_bit: b2 & 0x20 != 0,
            monochrome: b2 & 0x10 != 0,
            chroma_subsampling_x: b2 & 8 != 0,
            chroma_subsampling_y: b2 & 4 != 0,
            chroma_sample_position: b2 & 3,
            initial_presentation_delay: (b3 & 0x10 != 0).then_some(b3 & 15),
            config_obus: config.to_vec(),
        },
        ..Default::default()
    }))
}

/// The `dOps` of the `OpusHead` in the codec private data, with the samples to skip at the start.
fn opus(track: &TrackEntry) -> Result<(Codec, u16), &'static str> {
    let head = track.codec_private().filter(|h| h.len() >= 19 && h.starts_with(b"OpusHead")).ok_or("damaged file")?;
    let (channels, family) = (head[9], head[18]);
    if family != 0 || !(1..=2).contains(&channels) {
        return Err("audio layout not supported");
    }
    let pre_skip = u16::from_le_bytes([head[10], head[11]]);
    let dops = Dops {
        output_channel_count: channels,
        pre_skip,
        input_sample_rate: u32::from_le_bytes([head[12], head[13], head[14], head[15]]),
        output_gain: i16::from_le_bytes([head[16], head[17]]),
        channel_mapping: None,
    };
    let audio = Audio { data_reference_index: 1, channel_count: channels.into(), sample_size: 16, sample_rate: 48000.into() };
    Ok((Codec::Opus(mp4_atom::Opus { audio, dops, btrt: None }), pre_skip))
}

/// Samples at 48 kHz that one Opus packet holds (RFC 6716, the first byte).
fn opus_length(packet: &[u8]) -> u32 {
    let toc = packet.first().copied().unwrap_or(0);
    let config = usize::from(toc >> 3);
    let frame = match config {
        0..12 => [480, 960, 1920, 2880][config & 3],
        12..16 => [480, 960][config & 1],
        _ => [120, 240, 480, 960][config & 3],
    };
    frame * match toc & 3 {
        0 => 1,
        3 => u32::from(packet.get(1).copied().unwrap_or(0) & 63),
        _ => 2,
    }
}

/// Packets last what they hold (the file's millisecond times would make the sound jitter); a real hole is kept.
fn opus_durations(sounds: &[Sample], start: u64) -> Vec<u32> {
    let at = |s: &Sample| (s.at - start) * 48 / 1_000_000;
    let mut clock = sounds.first().map_or(0, at);
    (0..sounds.len())
        .map(|i| {
            let mut length = u64::from(opus_length(&sounds[i].data));
            if let Some(next) = sounds.get(i + 1) {
                let gap = at(next).saturating_sub(clock + length);
                if gap > u64::from(AUDIO_SCALE) / 20 {
                    length += gap;
                }
            }
            clock += length;
            clamp(length)
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn track(id: u32, handler: [u8; 4], timescale: u32, codec: Codec, samples: &[Sample], durations: &[u32], delay_ms: u64, skip: u16, size: Option<(u16, u16)>) -> Trak {
    let total: u64 = durations.iter().map(|d| u64::from(*d)).sum();
    let shown_ms = total.saturating_sub(skip.into()) * 1000 / u64::from(timescale);
    let mut stts: Vec<SttsEntry> = vec![];
    for &delta in durations {
        match stts.last_mut() {
            Some(e) if e.sample_delta == delta => e.sample_count += 1,
            _ => stts.push(SttsEntry { sample_count: 1, sample_delta: delta }),
        }
    }
    let mut keys: Vec<u32> = samples.iter().enumerate().filter(|(_, s)| s.key).map(|(i, _)| i as u32 + 1).collect();
    if keys.first() != Some(&1) {
        keys.insert(0, 1);
    }
    let mut edits = vec![];
    if delay_ms > 0 {
        edits.push(ElstEntry { segment_duration: delay_ms, media_time: None, media_rate: 1.into() });
    }
    edits.push(ElstEntry { segment_duration: shown_ms, media_time: Some(skip.into()), media_rate: 1.into() });
    let picture = size.is_some();
    Trak {
        tkhd: Tkhd {
            track_id: id,
            duration: Some(delay_ms + shown_ms),
            enabled: true,
            in_movie: true,
            volume: if picture { 0.into() } else { 1.into() },
            width: size.map_or(0, |s| s.0).into(),
            height: size.map_or(0, |s| s.1).into(),
            ..Default::default()
        },
        edts: Some(Edts { elst: Some(Elst { entries: edits }) }),
        mdia: Mdia {
            mdhd: Mdhd { timescale, duration: Some(total), language: "und".into(), ..Default::default() },
            hdlr: Hdlr { handler: FourCC::new(&handler), name: String::new() },
            minf: Minf {
                vmhd: picture.then(Vmhd::default),
                smhd: (!picture).then(Smhd::default),
                dinf: Dinf { dref: Dref { entries: vec![Url::default().into()] } },
                stbl: Stbl {
                    stsd: Stsd { codecs: vec![codec] },
                    stts: Stts { entries: stts },
                    stss: picture.then_some(Stss { entries: keys }),
                    // One chunk per track: the file is in memory, interleaving would buy nothing.
                    stsc: Stsc { entries: vec![StscEntry { first_chunk: 1, samples_per_chunk: samples.len() as u32, sample_description_index: 1 }] },
                    stsz: Stsz { samples: StszSamples::Different { sizes: samples.iter().map(|s| s.data.len() as u32).collect() } },
                    stco: Some(Stco { entries: vec![0] }),
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        },
        ..Default::default()
    }
}

/// `ftyp`, `moov`, then one `mdat` holding the samples of the tracks one after the other.
fn write(tracks: Vec<Trak>, samples: [&[Sample]; 2]) -> Result<Vec<u8>, &'static str> {
    let length = tracks.iter().filter_map(|t| t.tkhd.duration).max().unwrap_or(0);
    let mut moov = Moov {
        mvhd: Mvhd { timescale: 1000, duration: Some(length), rate: 1.into(), volume: 1.into(), next_track_id: tracks.len() as u32 + 1, ..Default::default() },
        trak: tracks,
        ..Default::default()
    };
    let mut out = vec![];
    Ftyp { major_brand: FourCC::new(b"isom"), minor_version: 512, compatible_brands: vec![FourCC::new(b"isom"), FourCC::new(b"mp41")] }
        .encode(&mut out)
        .map_err(|_| "cannot write")?;
    // Written twice: the offsets into `mdat` are known only once the size of `moov` is, and do not change it.
    let mut measured = vec![];
    moov.encode(&mut measured).map_err(|_| "cannot write")?;
    let payload: u64 = samples.iter().flat_map(|s| s.iter()).map(|s| s.data.len() as u64).sum();
    let mut offset = (out.len() + measured.len() + 8) as u64;
    for (trak, samples) in moov.trak.iter_mut().zip(samples) {
        trak.mdia.minf.stbl.stco = Some(Stco { entries: vec![clamp(offset)] });
        offset += samples.iter().map(|s| s.data.len() as u64).sum::<u64>();
    }
    moov.encode(&mut out).map_err(|_| "cannot write")?;
    out.extend_from_slice(&clamp(payload + 8).to_be_bytes());
    out.extend_from_slice(b"mdat");
    for sample in samples.into_iter().flatten() {
        out.extend_from_slice(&sample.data);
    }
    Ok(out)
}

/// Whether `bytes` are a WebM whose pictures are VP8 and this build can show them: converting them takes a while.
#[cfg(any(target_os = "ios", target_os = "macos"))]
pub(crate) fn is_vp8(bytes: &[u8]) -> bool {
    VP8 && is_webm(bytes)
        && std::panic::catch_unwind(|| {
            MatroskaFile::open(Cursor::new(bytes)).is_ok_and(|file| file.tracks().iter().find(|t| t.track_type() == TrackType::Video).is_some_and(|t| t.codec_id() == "V_VP8"))
        })
        .unwrap_or(false)
}

/// The pictures of a VP8 clip at these times (nanoseconds), decoded without converting the file.
#[cfg(all(feature = "vp8", any(target_os = "ios", target_os = "macos")))]
pub(crate) fn vp8_pictures(bytes: &[u8], times: &[u64]) -> Vec<crate::video_play::Frame> {
    std::panic::catch_unwind(|| demux(bytes).map(|t| crate::video_vp8::pictures(t.pictures.iter().map(|s| (s.at, &s.data[..])), times)).unwrap_or_default()).unwrap_or_default()
}

/// `bytes` as the Apple player can open them: a WebM is repacked, anything else passes. `None` when it cannot be played.
/// For VP8 call it off the main thread (`is_vp8`); `stop` gives up.
#[cfg(any(target_os = "ios", target_os = "macos"))]
pub(crate) fn playable(bytes: std::sync::Arc<[u8]>, stop: &std::sync::atomic::AtomicBool) -> Option<std::sync::Arc<[u8]>> {
    if !is_webm(&bytes) {
        return Some(bytes);
    }
    // shortcut: VP9/AV1 are repacked on the caller's (main) thread, a copy of the file; move it off if long clips stutter the UI.
    match to_mp4_until(&bytes, system::decodes, stop) {
        Ok(mp4) => Some(mp4.into()),
        Err(reason) => {
            report(reason);
            None
        }
    }
}

/// One line in the log, with nothing from the file in it.
fn report(reason: &'static str) {
    #[cfg(feature = "sdk")]
    tracing::warn!("webm: {reason}");
    #[cfg(not(feature = "sdk"))]
    let _ = reason;
}

#[cfg(any(target_os = "ios", target_os = "macos"))]
mod system {
    use std::ffi::{c_char, c_void};

    #[link(name = "CoreMedia", kind = "framework")]
    unsafe extern "C" {
        fn CMVideoFormatDescriptionCreate(allocator: *const c_void, codec: u32, width: i32, height: i32, extensions: *const c_void, out: *mut *const c_void) -> i32;
    }
    #[link(name = "VideoToolbox", kind = "framework")]
    unsafe extern "C" {
        fn VTDecompressionSessionCreate(allocator: *const c_void, format: *const c_void, specification: *const c_void, attributes: *const c_void, callback: *const c_void, out: *mut *const c_void) -> i32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(object: *const c_void);
    }
    unsafe extern "C" {
        fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    }

    const COULD_NOT_FIND_DECODER: i32 = -12906;

    /// VP9 and AV1 decoders are optional parts of the system (none in the iOS Simulator): the player would then run with
    /// no picture and report nothing, so the question is asked first.
    pub(super) fn decodes(fourcc: &[u8; 4]) -> bool {
        static REGISTER: std::sync::Once = std::sync::Once::new();
        let codec = u32::from_be_bytes(*fourcc);
        REGISTER.call_once(|| {
            // macOS 11, iOS 26.2: looked up at run time, the app runs on older ones. RTLD_DEFAULT is -2.
            let found = unsafe { dlsym(-2isize as *mut c_void, c"VTRegisterSupplementalVideoDecoderIfAvailable".as_ptr()) };
            if !found.is_null() {
                let register: unsafe extern "C" fn(u32) = unsafe { std::mem::transmute(found) };
                unsafe { register(u32::from_be_bytes(*b"vp09")) };
            }
        });
        let (mut format, mut session) = (std::ptr::null(), std::ptr::null());
        unsafe {
            if CMVideoFormatDescriptionCreate(std::ptr::null(), codec, 640, 480, std::ptr::null(), &mut format) != 0 {
                return false;
            }
            // Without the codec's configuration a session is refused anyway; only «no decoder» matters here.
            let status = VTDecompressionSessionCreate(std::ptr::null(), format, std::ptr::null(), std::ptr::null(), std::ptr::null(), &mut session);
            if !session.is_null() {
                CFRelease(session);
            }
            CFRelease(format);
            status != COULD_NOT_FIND_DECODER
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VP9_OPUS: &[u8] = include_bytes!("../tests/fixtures/vp9_opus.webm");

    fn moov(mp4: &[u8]) -> Moov {
        let mut input = mp4;
        loop {
            match Any::decode(&mut input).expect("a box") {
                Any::Moov(moov) => return moov,
                _ => {}
            }
        }
    }

    #[test]
    fn a_vp9_opus_webm_becomes_an_mp4_with_the_same_samples() {
        let mp4 = to_mp4(VP9_OPUS, |_| true).unwrap();
        let moov = moov(&mp4);
        assert_eq!(moov.trak.len(), 2);
        let video = &moov.trak[0].mdia.minf.stbl;
        assert!(matches!(&video.stsd.codecs[0], Codec::Vp09(v) if (v.visual.width, v.visual.height) == (320, 240) && v.vpcc.profile == 0));
        assert!(matches!(&moov.trak[1].mdia.minf.stbl.stsd.codecs[0], Codec::Opus(o) if o.dops.output_channel_count == 1 && o.dops.pre_skip > 0));
        // One second at 10 pictures a second, a keyframe every 5.
        assert_eq!(video.stss.as_ref().unwrap().entries, [1, 6]);
        assert!((950..=1100).contains(&moov.mvhd.duration.unwrap()), "{:?}", moov.mvhd.duration);
        // Every sample sits where the tables say, byte for byte as in the WebM.
        let mut file = MatroskaFile::open(Cursor::new(VP9_OPUS)).unwrap();
        let mut frame = Frame::default();
        let mut expected = [vec![], vec![]];
        while file.next_frame(&mut frame).unwrap() {
            expected[frame.track as usize - 1].push(frame.data.clone());
        }
        for (trak, frames) in moov.trak.iter().zip(expected) {
            let table = &trak.mdia.minf.stbl;
            let StszSamples::Different { sizes } = &table.stsz.samples else { panic!("sizes") };
            let mut at = table.stco.as_ref().unwrap().entries[0] as usize;
            assert_eq!(sizes.len(), frames.len());
            for (size, data) in sizes.iter().zip(frames) {
                assert_eq!(&mp4[at..at + *size as usize], &data[..]);
                at += *size as usize;
            }
        }
    }

    #[test]
    fn what_the_system_cannot_play_is_named() {
        if !VP8 {
            let vp8 = to_mp4(include_bytes!("../tests/fixtures/vp8.webm"), |_| true);
            assert_eq!(vp8.unwrap_err(), "video codec not supported");
        }
        let vorbis = to_mp4(include_bytes!("../tests/fixtures/vp9_vorbis.webm"), |_| true);
        assert_eq!(vorbis.unwrap_err(), "audio codec not supported");
        assert_eq!(to_mp4(VP9_OPUS, |_| false).unwrap_err(), "no system decoder for this video");
        let rgb = to_mp4(include_bytes!("../tests/fixtures/vp9_444.webm"), |_| true);
        assert_eq!(rgb.unwrap_err(), "video format not supported");
        let av1 = include_bytes!("../tests/fixtures/av1.webm");
        assert!(matches!(&moov(&to_mp4(av1, |c| c == b"av01").unwrap()).trak[0].mdia.minf.stbl.stsd.codecs[0], Codec::Av01(_)));
    }

    #[test]
    fn hostile_bytes_never_panic() {
        assert!(is_webm(VP9_OPUS) && !is_webm(b"\0\0\0\x18ftypmp42"));
        assert!(to_mp4(b"\x1a\x45\xdf\xa3 junk", |_| true).is_err());
        for end in (0..VP9_OPUS.len()).step_by(7) {
            let _ = to_mp4(&VP9_OPUS[..end], |_| true);
        }
        let mut bytes = VP9_OPUS.to_vec();
        // Every byte of the headers, then a stride through the data.
        for i in (0..600).chain((600..bytes.len()).step_by(11)) {
            for mask in [0x01, 0x80, 0xff] {
                bytes[i] ^= mask;
                let _ = to_mp4(&bytes, |_| true);
                bytes[i] ^= mask;
            }
        }
    }

    #[test]
    fn opus_packets_last_what_their_first_byte_says() {
        // CELT 20 ms (config 31), one frame, two frames, a counted three; SILK 60 ms.
        assert_eq!([opus_length(&[31 << 3]), opus_length(&[(31 << 3) | 1]), opus_length(&[(31 << 3) | 3, 3]), opus_length(&[3 << 3]), opus_length(&[])], [960, 1920, 2880, 2880, 480]);
    }
}
