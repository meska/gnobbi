//! WebM and Matroska on Apple: AVFoundation does not open the container, but its decoders take H.264/HEVC/VP9/AV1, AAC and Opus. The tracks are unpacked
//! here (`matroska-demuxer`) and packed again, untouched, as an MP4 in memory (`mp4-atom`), so the player, seek, mute, the
//! poster and the system controller are the ones of any MP4. The system has no Vorbis decoder: that sound is decoded here
//! (`lewton`) into PCM. A sound that cannot be taken never refuses the pictures, and pictures that cannot be shown leave the
//! sound. The file comes from a stranger: everything is bounded.

use matroska_demuxer::{Frame, MatroskaFile, TrackEntry, TrackType};
use mp4_atom::*;
use std::{
    cell::Cell,
    io::{Cursor, Read, Seek, SeekFrom},
    result::Result,
};

const MAX_BYTES: usize = crate::media::MAX_SAVE_BYTES;
const MAX_SAMPLES: usize = 1_000_000;
const MAX_SECONDS: u64 = 4 * 3600;
/// Frames the demuxer may hand over, empty ones and other tracks' too: a 7-byte block can hold 256.
const MAX_FRAMES: usize = 4_000_000;
/// Reads and seeks the demuxer may make. Opening keeps 48 bytes or more for every element it walks over, so this is also
/// its memory bound.
// shortcut: an index of some 50 000 cues (or a live recording of 500 000 blocks) is refused; raise it if a real file is.
const OPEN_STEPS: usize = 1 << 21;
/// The same for the frames that follow, where empty elements make it run without returning. A frame costs about 15.
// shortcut: past some 2 million frames the video ends there; raise it if a real file is cut.
const FRAME_STEPS: usize = 1 << 25;
pub(crate) const MAX_SIDE: u64 = 4096;
pub(crate) const MAX_PIXELS: u64 = 4096 * 2304;

/// Video units per second of the MP4 written here (microseconds); Opus always runs at 48 kHz.
const VIDEO_SCALE: u32 = 1_000_000;
const AUDIO_SCALE: u32 = 48_000;
/// How long a track goes on in the file before the other one takes its turn (nanoseconds).
const CHUNK_NS: u64 = 500_000_000;

/// Whether `bytes` are a Matroska/WebM file (the EBML magic).
pub fn is_webm(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3])
}

/// The bytes of the file, readable only as long as the budget of steps lasts.
struct Budgeted<'a> {
    bytes: Cursor<&'a [u8]>,
    steps: &'a Cell<usize>,
}

impl Budgeted<'_> {
    fn step(&self) -> std::io::Result<()> {
        self.steps.set(self.steps.get().checked_sub(1).ok_or_else(|| std::io::Error::other("step cap"))?);
        Ok(())
    }
}

impl Read for Budgeted<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.step()?;
        self.bytes.read(buf)
    }
}

impl Seek for Budgeted<'_> {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.step()?;
        self.bytes.seek(to)
    }
}

fn open<'a>(webm: &'a [u8], steps: &'a Cell<usize>) -> Result<MatroskaFile<Budgeted<'a>>, &'static str> {
    steps.set(OPEN_STEPS);
    MatroskaFile::open(Budgeted { bytes: Cursor::new(webm), steps }).map_err(|_| "damaged file")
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
    to_mp4_until(webm, decodes, &std::sync::atomic::AtomicBool::new(false), true).map(|(mp4, _)| mp4)
}

/// The part of the file that the MP4 goes without.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Left {
    Sound,
    Picture,
}

/// `to_mp4` that gives up when `stop` is set: decoding a VP8 clip or a Vorbis track takes a while. Without
/// `with_sound` (a poster) the sound is not even looked at.
fn to_mp4_until(webm: &[u8], decodes: impl Fn(&[u8; 4]) -> bool, stop: &std::sync::atomic::AtomicBool, with_sound: bool) -> Result<(Vec<u8>, Option<Left>), &'static str> {
    // The demuxer is not ours and the input is hostile: a panic in it (an overflow in a debug build) is a bad file.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut tracks = demux(webm, stop)?;
        if !with_sound {
            (tracks.audio, tracks.sounds) = (None, Vec::new());
        }
        convert(tracks, decodes, stop)
    }))
    .unwrap_or(Err("damaged file"))
}

struct Tracks {
    video: TrackEntry,
    audio: Option<TrackEntry>,
    pictures: Vec<Sample>,
    sounds: Vec<Sample>,
}

fn demux(webm: &[u8], stop: &std::sync::atomic::AtomicBool) -> Result<Tracks, &'static str> {
    if webm.len() > MAX_BYTES {
        return Err("file too large");
    }
    let steps = Cell::new(0);
    let mut file = open(webm, &steps)?;
    let scale = file.info().timestamp_scale().get();
    let first = |kind| file.tracks().iter().find(|t| t.track_type() == kind);
    let video = first(TrackType::Video).ok_or("no video track")?.clone();
    // A film may carry several sounds: the first one that can be taken, else the first (and the pictures go mute).
    let playable = |t: &&TrackEntry| t.track_type() == TrackType::Audio && matches!(t.codec_id(), "A_OPUS" | "A_AAC" | "A_VORBIS");
    let audio = file.tracks().iter().find(playable).or_else(|| first(TrackType::Audio)).cloned();
    let (mut pictures, mut sounds) = (Vec::<Sample>::new(), Vec::<Sample>::new());
    let (mut frame, mut total) = (Frame::default(), 0usize);
    // A frame cut off ends the reading, the ones before it stay (an index cut off with it refuses the file at `open`).
    steps.set(FRAME_STEPS);
    let mut frames = 0;
    while let Ok(true) = file.next_frame(&mut frame) {
        frames += 1;
        if frames > MAX_FRAMES {
            return Err("too many frames");
        }
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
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

fn convert(tracks: Tracks, decodes: impl Fn(&[u8; 4]) -> bool, stop: &std::sync::atomic::AtomicBool) -> Result<(Vec<u8>, Option<Left>), &'static str> {
    let Tracks { video, audio, mut pictures, mut sounds } = tracks;
    let start = pictures.iter().chain(&sounds).map(|s| s.at).min().unwrap_or(0);
    // What the sound leaves of the size limit is for re-encoded pictures.
    let budget = MAX_BYTES.saturating_sub(sounds.iter().map(|s| s.data.len()).sum());
    let (mut tracks, mut refused) = (Vec::new(), None);
    match picture(&video, &mut pictures, start, budget, decodes, stop) {
        Ok(track) => tracks.push(track),
        // Pictures nothing here can show: the sound alone is still worth playing.
        Err(reason @ ("video codec not supported" | "video format not supported" | "picture too large" | "no system decoder for this video" | "compressed or encrypted track")) => {
            refused = Some(reason);
            pictures.clear();
        }
        Err(reason) => return Err(reason),
    }
    let mut left = refused.map(|_| Left::Picture);
    if let (Some(audio), false) = (&audio, sounds.is_empty()) {
        // Without pictures the sound starts at once.
        let start = if refused.is_some() { sounds[0].at } else { start };
        // What the pictures leave of the size limit is for the decoded sound.
        let budget = MAX_BYTES.saturating_sub(pictures.iter().map(|s| s.data.len()).sum());
        // A panic in the sound decoder must not cost the pictures.
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sound(audio, &mut sounds, start, budget, stop))).unwrap_or(Err("damaged sound")) {
            Ok(track) => tracks.push(track),
            Err(reason) => {
                report(reason);
                left = Some(Left::Sound);
                sounds.clear();
            }
        }
    }
    if let Some(reason) = refused {
        if tracks.is_empty() {
            return Err(reason);
        }
        report(reason);
        return Ok((write(tracks, [&sounds, &[]])?, Some(Left::Picture)));
    }
    Ok((write(tracks, [&pictures, &sounds])?, left))
}

/// The video track of the MP4. VP8 `pictures` are replaced by the H.264 ones made from them.
fn picture(video: &TrackEntry, pictures: &mut Vec<Sample>, start: u64, budget: usize, decodes: impl Fn(&[u8; 4]) -> bool, stop: &std::sync::atomic::AtomicBool) -> Result<Trak, &'static str> {
    if video.content_encodings().is_some() {
        return Err("compressed or encrypted track");
    }
    let fourcc: &[u8; 4] = match video.codec_id() {
        "V_MPEG4/ISO/AVC" => b"avc1",
        "V_MPEGH/ISO/HEVC" => b"hvc1",
        "V_VP9" => b"vp09",
        "V_AV1" => b"av01",
        "V_VP8" if VP8 => b"vp08",
        _ => return Err("video codec not supported"),
    };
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
        b"avc1" => h264(video, width as u16, height as u16)?,
        b"hvc1" => h265(video, width as u16, height as u16)?,
        b"vp09" => vp9(&head.data, width as u16, height as u16)?,
        b"av01" => av1(video, width as u16, height as u16)?,
        #[cfg(all(feature = "vp8", any(target_os = "ios", target_os = "macos")))]
        _ => {
            let h264 = crate::video_vp8::to_h264(pictures.iter().map(|s| (s.at, &s.data[..])), budget, stop)?;
            *pictures = h264.pictures.into_iter().map(|p| Sample { at: pictures[p.source].at, key: p.key, data: p.data }).collect();
            (width, height) = (h264.width.into(), h264.height.into());
            let avcc = Avcc::new(&h264.sps, &h264.pps).map_err(|_| "cannot write")?;
            Codec::Avc1(Avc1 { visual: visual(h264.width, h264.height), avcc, ..Default::default() })
        }
        #[cfg(not(all(feature = "vp8", any(target_os = "ios", target_os = "macos"))))]
        _ => {
            let _ = (stop, budget);
            return Err("video codec not supported");
        }
    };

    // Pictures are stored in the order they are decoded and stamped with the time they are shown, which differs with
    // B-frames. Each lasts until the next one shown, the last as long as the one before it.
    let units = |ns: u64| (ns - start) / 1000;
    let at: Vec<u64> = pictures.iter().map(|s| units(s.at)).collect();
    let mut shown = at.clone();
    shown.sort_unstable();
    let mut durations: Vec<u32> = shown.windows(2).map(|w| clamp(w[1] - w[0])).collect();
    durations.push(durations.last().copied().unwrap_or(VIDEO_SCALE / 30));
    let delay = shown[0] / 1000;
    let mut video = track(1, *b"vide", VIDEO_SCALE, codec, pictures, &durations, delay, 0, Some((width as u16, height as u16)));
    reorder(&mut video, &at, &shown);
    Ok(video)
}

/// Decoding follows the shown times in order, each picture then waits for its own (`ctts`); the longest a picture is
/// ahead of its turn is added to every wait, and taken off again by the edit list.
fn reorder(video: &mut Trak, at: &[u64], shown: &[u64]) {
    if at == shown {
        return;
    }
    let ahead = at.iter().zip(shown).map(|(at, turn)| turn.saturating_sub(*at)).max().unwrap_or(0);
    let mut entries: Vec<CttsEntry> = vec![];
    for (at, turn) in at.iter().zip(shown) {
        let sample_offset = (at + ahead - turn) as i64;
        match entries.last_mut() {
            Some(e) if e.sample_offset == sample_offset => e.sample_count += 1,
            _ => entries.push(CttsEntry { sample_count: 1, sample_offset }),
        }
    }
    video.mdia.minf.stbl.ctts = Some(Ctts { entries });
    if let Some(edit) = video.edts.as_mut().and_then(|e| e.elst.as_mut()).and_then(|e| e.entries.last_mut()) {
        edit.media_time = Some(ahead);
    }
}

/// The sound track of the MP4, or why the pictures go without it. For Vorbis `sounds` becomes blocks of PCM.
fn sound(audio: &TrackEntry, sounds: &mut Vec<Sample>, start: u64, budget: usize, stop: &std::sync::atomic::AtomicBool) -> Result<Trak, &'static str> {
    if audio.content_encodings().is_some() {
        return Err("compressed or encrypted sound");
    }
    let delay = (sounds[0].at - start) / 1_000_000;
    match audio.codec_id() {
        "A_OPUS" => {
            let (codec, skip) = opus(audio)?;
            let durations = packet_durations(sounds, start, AUDIO_SCALE, opus_length);
            Ok(track(2, *b"soun", AUDIO_SCALE, codec, sounds, &durations, delay, skip, None))
        }
        "A_AAC" => {
            let (codec, rate, length) = aac(audio)?;
            let durations = packet_durations(sounds, start, rate, |_| length);
            Ok(track(2, *b"soun", rate, codec, sounds, &durations, delay, 0, None))
        }
        "A_VORBIS" => {
            let (rate, channels, data) = vorbis(audio.codec_private().ok_or("damaged sound")?, sounds, budget, stop)?;
            let size = 2 * u32::from(channels);
            let count = clamp(data.len() as u64 / u64::from(size));
            let audio = Audio { data_reference_index: 1, channel_count: channels.into(), sample_size: 16, sample_rate: rate.into() };
            let codec = Codec::Sowt(Sowt { audio, pcmc: None, chnl: None, btrt: None });
            let mut trak = track(2, *b"soun", rate.into(), codec, &[], &[count], delay, 0, None);
            // Every PCM frame is a sample of one tick: the tables say it once instead of listing them.
            let table = &mut trak.mdia.minf.stbl;
            table.stts = Stts { entries: vec![SttsEntry { sample_count: count, sample_delta: 1 }] };
            table.stsz = Stsz { samples: StszSamples::Identical { size, count } };
            // In pieces of a turn each, so `write` can lay them between the pictures.
            let from = sounds[0].at;
            let piece = (usize::from(rate) / 2).max(1) * size as usize;
            *sounds = data.chunks(piece).zip((from..).step_by(CHUNK_NS as usize)).map(|(data, at)| Sample { at, key: true, data: data.to_vec() }).collect();
            Ok(trak)
        }
        _ => Err("sound codec not supported"),
    }
}

/// Vorbis packets to interleaved 16-bit little-endian PCM: (sample rate, channels, bytes), at most `budget` bytes.
/// `private` holds the three Vorbis headers, Xiph-laced.
fn vorbis(private: &[u8], packets: &[Sample], budget: usize, stop: &std::sync::atomic::AtomicBool) -> Result<(u16, u8, Vec<u8>), &'static str> {
    const BAD: &str = "damaged sound";
    let (&2, mut rest) = private.split_first().ok_or(BAD)? else { return Err(BAD) };
    let mut lengths = [0usize; 2];
    for length in &mut lengths {
        loop {
            let (&byte, tail) = rest.split_first().ok_or(BAD)?;
            rest = tail;
            *length += usize::from(byte);
            if byte != 255 {
                break;
            }
        }
    }
    let (ident, rest) = rest.split_at_checked(lengths[0]).ok_or(BAD)?;
    let (_comment, setup) = rest.split_at_checked(lengths[1]).ok_or(BAD)?;
    let ident = lewton::header::read_header_ident(ident).map_err(|_| BAD)?;
    let (rate, channels) = (u16::try_from(ident.audio_sample_rate), ident.audio_channels);
    // The PCM is cut every half second of the declared rate: too low a one would make millions of pieces.
    let (Ok(rate @ 8000..), 1..=2) = (rate, channels) else { return Err("sound layout not supported") };
    let setup = lewton::header::read_header_setup(setup, channels, (ident.blocksize_0, ident.blocksize_1)).map_err(|_| BAD)?;
    let frame = 2 * usize::from(channels);
    let mut window = lewton::audio::PreviousWindowRight::new();
    let mut pcm = Vec::new();
    let first = packets.first().map_or(0, |p| p.at);
    for packet in packets {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("stopped");
        }
        // A damaged packet is a short hole, not the end of the sound.
        let Ok(block) = lewton::audio::read_audio_packet(&ident, &setup, &packet.data, &mut window) else { continue };
        let length = block.first().map_or(0, Vec::len);
        // A real hole in the file is kept as silence; block sizes make the packet times jitter by less than this.
        let at = (u128::from(packet.at.saturating_sub(first)) * u128::from(rate) / 1_000_000_000) as usize;
        let gap = at.saturating_sub(pcm.len() / frame + length);
        let gap = if gap > usize::from(rate) / 5 { gap } else { 0 };
        if pcm.len().saturating_add(gap.saturating_add(length).saturating_mul(frame)) > budget {
            return Err("sound too long");
        }
        pcm.resize(pcm.len() + gap * frame, 0);
        for i in 0..length {
            for channel in &block {
                pcm.extend_from_slice(&channel[i].to_le_bytes());
            }
        }
    }
    if pcm.is_empty() {
        return Err(BAD);
    }
    Ok((rate, channels, pcm))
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

/// Matroska keeps the `avcC` payload as the codec private data, and the samples already carry their lengths.
fn h264(track: &TrackEntry, width: u16, height: u16) -> Result<Codec, &'static str> {
    let mut private = track.codec_private().ok_or("damaged file")?;
    let avcc = Avcc::decode_body(&mut private).map_err(|_| "damaged file")?;
    if avcc.sequence_parameter_sets.is_empty() || avcc.picture_parameter_sets.is_empty() {
        return Err("damaged file");
    }
    Ok(Codec::Avc1(Avc1 { visual: visual(width, height), avcc, ..Default::default() }))
}

/// Matroska keeps the `hvcC` payload as the codec private data. Written as `hvc1`, the only one AVFoundation plays, which
/// needs the parameter sets (VPS 32, SPS 33, PPS 34) there; without them the sound plays alone.
fn h265(track: &TrackEntry, width: u16, height: u16) -> Result<Codec, &'static str> {
    const BAD: &str = "video format not supported";
    // A real hvcC is a few hundred bytes, a few KiB with SEI. A hostile one of empty NALs, 2 bytes each here and 24 in
    // memory, costs hundreds of MB on the main thread: 64 KiB bounds that under 1 MB.
    let mut private = track.codec_private().filter(|p| p.len() <= 64 << 10).ok_or(BAD)?;
    let hvcc = Hvcc::decode_body(&mut private).map_err(|_| BAD)?;
    let has = |kind| hvcc.arrays.iter().any(|a| a.nal_unit_type == kind && a.nalus.iter().any(|n| !n.is_empty()));
    if hvcc.configuration_version != 1 || ![32, 33, 34].into_iter().all(has) {
        return Err(BAD);
    }
    Ok(Codec::Hvc1(Hvc1 { visual: visual(width, height), hvcc, ..Default::default() }))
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

/// The `esds` of the AudioSpecificConfig in the codec private data, with the sample rate and the samples per packet.
fn aac(track: &TrackEntry) -> Result<(Codec, u32, u32), &'static str> {
    const RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];
    let config = track.codec_private().filter(|c| (2..=256).contains(&c.len())).ok_or("damaged sound")?;
    let (object, freq_index, chan_conf) = (config[0] >> 3, (config[0] & 7) << 1 | config[1] >> 7, config[1] >> 3 & 15);
    let rate = *RATES.get(usize::from(freq_index)).ok_or("sound layout not supported")?;
    let channels = match chan_conf {
        1..=6 => u16::from(chan_conf),
        7 => 8,
        _ => return Err("sound layout not supported"),
    };
    // With SBR announced this is still the core: its rate and its 1024 samples give the same time.
    let length = if object == 2 && config[1] & 4 != 0 { 960 } else { 1024 };
    let specific = esds::DecoderSpecific { profile: object, freq_index, chan_conf, raw: config.to_vec() };
    let dec_config = esds::DecoderConfig { object_type_indication: 0x40, stream_type: 5, dec_specific: Some(specific), ..Default::default() };
    let audio = Audio { data_reference_index: 1, channel_count: channels, sample_size: 16, sample_rate: u16::try_from(rate).unwrap_or(u16::MAX).into() };
    let esds = Esds { es_desc: esds::EsDescriptor { dec_config, ..Default::default() } };
    Ok((Codec::Mp4a(Mp4a { audio, esds, btrt: None, taic: None }), rate, length))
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
fn packet_durations(sounds: &[Sample], start: u64, rate: u32, holds: impl Fn(&[u8]) -> u32) -> Vec<u32> {
    let at = |s: &Sample| (s.at - start) / 1000 * u64::from(rate) / 1_000_000;
    let mut clock = sounds.first().map_or(0, at);
    (0..sounds.len())
        .map(|i| {
            let mut length = u64::from(holds(&sounds[i].data));
            if let Some(next) = sounds.get(i + 1) {
                let gap = at(next).saturating_sub(clock + length);
                if gap > u64::from(rate) / 20 {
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
        mvhd: Mvhd { timescale: 1000, duration: Some(length), rate: 1.into(), volume: 1.into(), next_track_id: tracks.iter().map(|t| t.tkhd.track_id).max().unwrap_or(0) + 1, ..Default::default() },
        trak: tracks,
        ..Default::default()
    };
    let mut out = vec![];
    Ftyp { major_brand: FourCC::new(b"isom"), minor_version: 512, compatible_brands: vec![FourCC::new(b"isom"), FourCC::new(b"mp41")] }
        .encode(&mut out)
        .map_err(|_| "cannot write")?;
    // The player reads pictures and sound together, so they take turns in the file: a chunk is what a track has of one
    // half second. (Running maximum: pictures stored before the ones shown ahead of them stay in their chunk.)
    let mut chunks: Vec<(u64, usize, &[Sample])> = vec![];
    for (track, samples) in samples.into_iter().enumerate() {
        let (mut from, mut now, mut latest) = (0, 0, 0);
        for (i, sample) in samples.iter().enumerate() {
            latest = latest.max(sample.at);
            if latest / CHUNK_NS != now {
                if i > from {
                    chunks.push((now, track, &samples[from..i]));
                }
                (from, now) = (i, latest / CHUNK_NS);
            }
        }
        if from < samples.len() {
            chunks.push((now, track, &samples[from..]));
        }
    }
    // Stable, so the chunks of one track stay in their order.
    chunks.sort_by_key(|&(now, track, _)| (now, track));
    for (index, trak) in moov.trak.iter_mut().enumerate() {
        let table = &mut trak.mdia.minf.stbl;
        // In the PCM of a decoded sound a sample is one frame of `size` bytes, many to a `Sample`.
        let size = match table.stsz.samples {
            StszSamples::Identical { size, .. } => Some(size as usize),
            _ => None,
        };
        let mut runs: Vec<StscEntry> = vec![];
        let mut count = 0;
        for (_, _, chunk) in chunks.iter().filter(|c| c.1 == index) {
            count += 1;
            let held = size.map_or(chunk.len(), |size| chunk.iter().map(|s| s.data.len()).sum::<usize>() / size);
            let held = clamp(held as u64);
            if runs.last().is_none_or(|run| run.samples_per_chunk != held) {
                runs.push(StscEntry { first_chunk: count, samples_per_chunk: held, sample_description_index: 1 });
            }
        }
        table.stsc = Stsc { entries: runs };
        table.stco = Some(Stco { entries: vec![0; count as usize] });
    }
    // Written twice: the offsets into `mdat` are known only once the size of `moov` is, and do not change it.
    let mut measured = vec![];
    moov.encode(&mut measured).map_err(|_| "cannot write")?;
    let payload: u64 = chunks.iter().flat_map(|c| c.2).map(|s| s.data.len() as u64).sum();
    let mut offset = (out.len() + measured.len() + 8) as u64;
    let mut offsets = vec![vec![]; moov.trak.len()];
    for (_, track, chunk) in &chunks {
        offsets[*track].push(clamp(offset));
        offset += chunk.iter().map(|s| s.data.len() as u64).sum::<u64>();
    }
    for (trak, entries) in moov.trak.iter_mut().zip(offsets) {
        trak.mdia.minf.stbl.stco = Some(Stco { entries });
    }
    moov.encode(&mut out).map_err(|_| "cannot write")?;
    // Once: growing piece by piece copies, and holds far more than the file at its peak.
    out.reserve(payload as usize + 8);
    out.extend_from_slice(&clamp(payload + 8).to_be_bytes());
    out.extend_from_slice(b"mdat");
    for sample in chunks.iter().flat_map(|c| c.2) {
        out.extend_from_slice(&sample.data);
    }
    Ok(out)
}

/// Whether `bytes` are a WebM whose pictures are VP8 and this build can show them.
#[cfg(any(target_os = "ios", target_os = "macos"))]
pub(crate) fn is_vp8(bytes: &[u8]) -> bool {
    VP8 && has_track(bytes, "V_VP8")
}

/// Whether converting `bytes` takes a while (VP8 pictures or Vorbis sound to decode): not for the main thread.
#[cfg(any(target_os = "ios", target_os = "macos"))]
pub(crate) fn is_slow(bytes: &[u8]) -> bool {
    is_vp8(bytes) || has_track(bytes, "A_VORBIS")
}

#[cfg(any(target_os = "ios", target_os = "macos"))]
fn has_track(bytes: &[u8], codec: &str) -> bool {
    is_webm(bytes)
        && std::panic::catch_unwind(|| {
            let steps = Cell::new(0);
            open(bytes, &steps).is_ok_and(|file| file.tracks().iter().any(|t| t.codec_id() == codec))
        })
        .unwrap_or(false)
}

/// The pictures of a VP8 clip at these times (nanoseconds), decoded without converting the file.
#[cfg(all(feature = "vp8", any(target_os = "ios", target_os = "macos")))]
pub(crate) fn vp8_pictures(bytes: &[u8], times: &[u64]) -> Vec<crate::video_play::Frame> {
    std::panic::catch_unwind(|| demux(bytes, &Default::default()).map(|t| crate::video_vp8::pictures(t.pictures.iter().map(|s| (s.at, &s.data[..])), times)).unwrap_or_default()).unwrap_or_default()
}

/// `bytes` as the Apple player can open them: a WebM is repacked, anything else passes. `None` when it cannot be played.
/// The second value says what was left out. Call it off the main thread when `is_slow`; `stop` gives up.
/// A poster passes `with_sound` false.
#[cfg(any(target_os = "ios", target_os = "macos"))]
pub(crate) fn playable(bytes: std::sync::Arc<[u8]>, stop: &std::sync::atomic::AtomicBool, with_sound: bool) -> Option<(std::sync::Arc<[u8]>, Option<Left>)> {
    if !is_webm(&bytes) {
        return Some((bytes, None));
    }
    // shortcut: VP9/AV1 are repacked on the caller's (main) thread, a copy of the file; move it off if long clips stutter the UI.
    match to_mp4_until(&bytes, system::decodes, stop, with_sound) {
        Ok((mp4, left)) => Some((mp4.into(), left)),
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

    fn tracks_of(webm: &[u8]) -> Result<Tracks, &'static str> {
        demux(webm, &Default::default())
    }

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
    fn writing_the_mp4_takes_little_more_than_its_content() {
        const PIECE: usize = 64 << 10;
        let samples: Vec<Sample> = (0..128).map(|i| Sample { at: i * CHUNK_NS, key: true, data: vec![0; PIECE] }).collect();
        let (mp4, highest) = crate::vorbis_limits_tests::peak(|| write(vec![Trak::default()], [&samples, &[]]).unwrap());
        assert!(mp4.len() > 128 * PIECE);
        assert!(highest < 128 * PIECE * 5 / 4, "{highest} bytes");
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
            assert_eq!(samples(&mp4, trak), frames);
        }
    }

    #[test]
    fn what_the_system_cannot_play_is_named() {
        if !VP8 {
            let vp8 = to_mp4(include_bytes!("../tests/fixtures/vp8.webm"), |_| true);
            assert_eq!(vp8.unwrap_err(), "video codec not supported");
        }
        let rgb = to_mp4(include_bytes!("../tests/fixtures/vp9_444.webm"), |_| true);
        assert_eq!(rgb.unwrap_err(), "video format not supported");
        let av1 = include_bytes!("../tests/fixtures/av1.webm");
        assert!(matches!(&moov(&to_mp4(av1, |c| c == b"av01").unwrap()).trak[0].mdia.minf.stbl.stsd.codecs[0], Codec::Av01(_)));
    }

    // ffmpeg -f lavfi -i color=c=red:s=320x240:r=10:d=1 -f lavfi -i sine=frequency=440:sample_rate=44100:duration=1 -ac 2
    //   -c:v libvpx-vp9 -pix_fmt yuv420p -g 5 -c:a libvorbis -fflags +bitexact vp9_vorbis_tone.webm
    const VP9_VORBIS: &[u8] = include_bytes!("../tests/fixtures/vp9_vorbis_tone.webm");

    #[test]
    fn a_vp9_vorbis_webm_keeps_its_sound_as_pcm() {
        let mp4 = to_mp4(VP9_VORBIS, |_| true).unwrap();
        let moov = moov(&mp4);
        assert_eq!(moov.trak.len(), 2);
        let sound = &moov.trak[1].mdia;
        let table = &sound.minf.stbl;
        assert!(matches!(&table.stsd.codecs[0], Codec::Sowt(p) if p.audio.channel_count == 2 && p.audio.sample_size == 16));
        assert_eq!(sound.mdhd.timescale, 44_100);
        let StszSamples::Identical { size: 4, count } = table.stsz.samples else { panic!("{:?}", table.stsz.samples) };
        assert!((43_000..=46_000).contains(&count), "{count}");
        let pcm = samples(&mp4, &moov.trak[1]).concat();
        assert_eq!(pcm.len(), count as usize * 4);
        assert!(pcm.chunks_exact(2).any(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs() > 1000), "the tone is there");
    }

    /// `webm` with the first byte of `marker` damaged.
    fn damaged(webm: &[u8], marker: &[u8]) -> Vec<u8> {
        let mut bytes = webm.to_vec();
        let at = bytes.windows(marker.len()).position(|w| w == marker).expect("the marker");
        bytes[at] ^= 0x20;
        bytes
    }

    #[test]
    fn a_sound_that_cannot_be_decoded_leaves_the_pictures_mute() {
        for bytes in [damaged(VP9_VORBIS, b"\x01vorbis"), damaged(VP9_VORBIS, b"\x05vorbis"), damaged(VP9_VORBIS, b"A_VORBIS"), damaged(VP9_OPUS, b"OpusHead")] {
            assert_eq!(moov(&to_mp4(&bytes, |_| true).expect("the video is never refused")).trak.len(), 1);
        }
    }

    /// The sound is cut into pieces of half its declared rate: a tiny rate would make one of every frame.
    #[test]
    fn a_vorbis_rate_too_low_leaves_the_pictures_mute() {
        let at = VP9_VORBIS.windows(7).position(|w| w == b"\x01vorbis").unwrap() + 12;
        for (rate, traks) in [(1u32, 1), (7_999, 1), (8_000, 2)] {
            let mut bytes = VP9_VORBIS.to_vec();
            bytes[at..at + 4].copy_from_slice(&rate.to_le_bytes());
            assert_eq!(moov(&to_mp4(&bytes, |_| true).unwrap()).trak.len(), traks, "{rate} Hz");
        }
    }

    #[test]
    fn hostile_vorbis_never_refuses_the_pictures_by_panicking() {
        // Only the bytes of the sound track are damaged (codec private data and packets): the pictures must stay.
        let tracks = tracks_of(VP9_VORBIS).unwrap();
        let private = tracks.audio.as_ref().unwrap().codec_private().unwrap();
        let mut bytes = VP9_VORBIS.to_vec();
        for part in std::iter::once(private).chain(tracks.sounds.iter().map(|s| &s.data[..])) {
            let from = VP9_VORBIS.windows(part.len()).position(|w| w == part).unwrap();
            for i in (from..from + part.len()).step_by(5) {
                bytes[i] ^= 0x5a;
                let mp4 = to_mp4(&bytes, |_| true).unwrap_or_else(|reason| panic!("byte {i}: {reason}"));
                assert!(!moov(&mp4).trak.is_empty());
                bytes[i] ^= 0x5a;
            }
        }
    }

    #[test]
    fn a_poster_or_a_closed_viewer_does_not_decode_the_sound() {
        let stop = std::sync::atomic::AtomicBool::new(false);
        let (pictures_only, left) = to_mp4_until(VP9_VORBIS, |_| true, &stop, false).unwrap();
        assert_eq!((moov(&pictures_only).trak.len(), left), (1, None));
        // Stopped between the reading of the file and the decoding of its sound.
        let tracks = tracks_of(VP9_VORBIS).unwrap();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let (stopped, left) = convert(tracks, |_| true, &stop).unwrap();
        // The dropped sound is not left in the file either (the pictures only gain the delay they had behind it).
        assert_eq!((moov(&stopped).trak.len(), left), (1, Some(Left::Sound)));
        assert!(stopped.len() < pictures_only.len() + 64, "{} {}", stopped.len(), pictures_only.len());
    }

    // Made only for the tests, H.264 High with two B-frames between references:
    // ffmpeg -nostdin -f lavfi -i color=c=red:s=320x240:r=10:d=1 -f lavfi -i sine=frequency=440:sample_rate=48000:duration=1
    //   -c:v libx264 -profile:v high -pix_fmt yuv420p -g 5 -bf 2 -b_strategy 0 -flags +bitexact -fflags +bitexact
    //   -map_metadata -1 -c:a {libopus|aac|ac3} -ac 2 h264_{opus|aac|ac3}.mkv
    const H264_OPUS: &[u8] = include_bytes!("../tests/fixtures/h264_opus.mkv");
    const H264_AAC: &[u8] = include_bytes!("../tests/fixtures/h264_aac.mkv");
    const H264_AC3: &[u8] = include_bytes!("../tests/fixtures/h264_ac3.mkv");

    /// (offset in the file, bytes) of each sample of a track, read back through the tables.
    fn places(trak: &Trak) -> Vec<(usize, usize)> {
        let table = &trak.mdia.minf.stbl;
        let (mut places, mut sample) = (Vec::new(), 0);
        for (chunk, &offset) in table.stco.as_ref().unwrap().entries.iter().enumerate() {
            let held = table.stsc.entries.iter().rev().find(|e| e.first_chunk as usize <= chunk + 1).unwrap().samples_per_chunk;
            let mut at = offset as usize;
            for _ in 0..held {
                let size = match &table.stsz.samples {
                    StszSamples::Identical { size, .. } => *size as usize,
                    StszSamples::Different { sizes } => sizes[sample] as usize,
                };
                places.push((at, size));
                (at, sample) = (at + size, sample + 1);
            }
        }
        places
    }

    fn samples<'a>(mp4: &'a [u8], trak: &Trak) -> Vec<&'a [u8]> {
        places(trak).into_iter().map(|(at, size)| &mp4[at..at + size]).collect()
    }

    /// The player reads pictures and sound together: one must not sit a whole file away from the other (a film of
    /// 90 MB laid out as all pictures then all sound stops after two seconds).
    #[test]
    fn pictures_and_sound_of_the_same_moment_are_close_in_the_file() {
        // Ten seconds: 30 pictures of 1000 bytes and 50 sound packets of 100 bytes a second, pictures out of order.
        let pictures: Vec<Sample> = (0..300u64).map(|i| Sample { at: (i ^ 1) * 1_000_000_000 / 30, key: i == 0, data: vec![1; 1000] }).collect();
        let sounds: Vec<Sample> = (0..500u64).map(|i| Sample { at: i * 20_000_000, key: true, data: vec![2; 100] }).collect();
        let codec = || Codec::Sowt(Sowt { audio: Audio { data_reference_index: 1, channel_count: 1, sample_size: 16, sample_rate: 48_000.into() }, pcmc: None, chnl: None, btrt: None });
        let tracks = vec![track(1, *b"vide", 1000, codec(), &pictures, &vec![33; 300], 0, 0, Some((16, 16))), track(2, *b"soun", 1000, codec(), &sounds, &vec![20; 500], 0, 0, None)];
        let mp4 = write(tracks, [&pictures, &sounds]).unwrap();
        let moov = moov(&mp4);
        let (video, sound) = (places(&moov.trak[0]), places(&moov.trak[1]));
        for (trak, expected) in moov.trak.iter().zip([&pictures, &sounds]) {
            assert_eq!(samples(&mp4, trak), expected.iter().map(|s| &s.data[..]).collect::<Vec<_>>());
        }
        for second in 0..10 {
            let apart = video[second * 30].0.abs_diff(sound[second * 50].0);
            assert!(apart < 40_000, "second {second}: {apart} bytes apart");
        }
    }

    /// When each picture is shown, in the order they are stored (microseconds).
    fn shown(trak: &Trak) -> Vec<i64> {
        let table = &trak.mdia.minf.stbl;
        let skip = trak.edts.as_ref().unwrap().elst.as_ref().unwrap().entries.last().unwrap().media_time.unwrap() as i64;
        let deltas: Vec<i64> = table.stts.entries.iter().flat_map(|e| std::iter::repeat_n(i64::from(e.sample_delta), e.sample_count as usize)).collect();
        let offsets: Vec<i64> = table.ctts.iter().flat_map(|c| &c.entries).flat_map(|e| std::iter::repeat_n(e.sample_offset, e.sample_count as usize)).collect();
        deltas.iter().scan(0, |clock, d| { let now = *clock; *clock += d; Some(now) }).enumerate().map(|(i, dts)| dts + offsets.get(i).copied().unwrap_or(0) - skip).collect()
    }

    #[test]
    fn an_h264_opus_mkv_becomes_an_mp4_shown_in_the_right_order() {
        let mp4 = to_mp4(H264_OPUS, |_| true).unwrap();
        let moov = moov(&mp4);
        assert_eq!(moov.trak.len(), 2);
        let video = &moov.trak[0];
        assert!(matches!(&video.mdia.minf.stbl.stsd.codecs[0], Codec::Avc1(v) if (v.visual.width, v.visual.height) == (320, 240) && v.avcc.avc_profile_indication == 100 && v.avcc.length_size == 4 && !v.avcc.picture_parameter_sets.is_empty()));
        assert!(matches!(&moov.trak[1].mdia.minf.stbl.stsd.codecs[0], Codec::Opus(o) if o.dops.output_channel_count == 2));
        let tracks = tracks_of(H264_OPUS).unwrap();
        for (trak, expected) in moov.trak.iter().zip([&tracks.pictures, &tracks.sounds]) {
            assert_eq!(samples(&mp4, trak), expected.iter().map(|s| &s.data[..]).collect::<Vec<_>>());
        }
        // B-frames: stored out of the order they are shown in.
        let at: Vec<i64> = tracks.pictures.iter().map(|s| (s.at / 1000) as i64).collect();
        assert!(!at.is_sorted(), "{at:?}");
        let shown = shown(video);
        assert_eq!(shown.iter().map(|t| t - shown[0]).collect::<Vec<_>>(), at.iter().map(|t| t - at[0]).collect::<Vec<_>>());
        assert!((950..=1100).contains(&moov.mvhd.duration.unwrap()), "{:?}", moov.mvhd.duration);
    }

    #[test]
    fn an_h264_aac_mkv_keeps_the_aac_and_its_configuration() {
        let mp4 = to_mp4(H264_AAC, |_| true).unwrap();
        let moov = moov(&mp4);
        assert_eq!(moov.trak.len(), 2);
        let sound = &moov.trak[1].mdia;
        let Codec::Mp4a(aac) = &sound.minf.stbl.stsd.codecs[0] else { panic!("{:?}", sound.minf.stbl.stsd.codecs[0]) };
        let private = tracks_of(H264_AAC).unwrap().audio.unwrap().codec_private().unwrap().to_vec();
        assert_eq!(aac.esds.es_desc.dec_config.object_type_indication, 0x40);
        assert_eq!(aac.esds.es_desc.dec_config.dec_specific.as_ref().unwrap().raw, private);
        assert_eq!((aac.audio.channel_count, sound.mdhd.timescale), (2, 48_000));
        assert_eq!(sound.minf.stbl.stts.entries, [SttsEntry { sample_count: samples(&mp4, &moov.trak[1]).len() as u32, sample_delta: 1024 }]);
    }

    #[test]
    fn the_sound_that_can_be_taken_is_chosen() {
        // As the files above, with `-map 0 -map 1 -map 1 -c:a:0 ac3 -c:a:1 aac`.
        let mp4 = to_mp4(include_bytes!("../tests/fixtures/h264_ac3_aac.mkv"), |_| true).unwrap();
        assert!(matches!(&moov(&mp4).trak[1].mdia.minf.stbl.stsd.codecs[0], Codec::Mp4a(_)));
    }

    #[test]
    fn an_h264_mkv_with_a_sound_nobody_takes_plays_mute() {
        let (mp4, left) = to_mp4_until(H264_AC3, |_| true, &std::sync::atomic::AtomicBool::new(false), true).unwrap();
        assert_eq!((moov(&mp4).trak.len(), left), (1, Some(Left::Sound)));
    }

    // The same commands as above with `-c:v libx265 -x265-params bframes=2:b-adapt=0:info=0`: h265_{opus|aac}.mkv
    const H265_OPUS: &[u8] = include_bytes!("../tests/fixtures/h265_opus.mkv");
    const H265_AAC: &[u8] = include_bytes!("../tests/fixtures/h265_aac.mkv");

    #[test]
    fn an_h265_mkv_becomes_an_mp4_with_its_hvcc_and_both_tracks() {
        for file in [H265_AAC, H265_OPUS] {
            let (mp4, left) = to_mp4_until(file, |c| c == b"hvc1", &std::sync::atomic::AtomicBool::new(false), true).unwrap();
            let moov = moov(&mp4);
            assert_eq!((left, moov.trak.len()), (None, 2));
            let tracks = tracks_of(file).unwrap();
            let Codec::Hvc1(v) = &moov.trak[0].mdia.minf.stbl.stsd.codecs[0] else { panic!("{:?}", moov.trak[0].mdia.minf.stbl.stsd.codecs[0]) };
            assert_eq!((v.visual.width, v.visual.height, v.hvcc.length_size_minus_one), (320, 240, 3));
            assert_eq!(v.hvcc, Hvcc::decode_body(&mut tracks.video.codec_private().unwrap()).unwrap());
            for (trak, expected) in moov.trak.iter().zip([&tracks.pictures, &tracks.sounds]) {
                assert_eq!(samples(&mp4, trak), expected.iter().map(|s| &s.data[..]).collect::<Vec<_>>());
            }
            // B-frames: shown at the file's times.
            let at: Vec<i64> = tracks.pictures.iter().map(|s| (s.at / 1000) as i64).collect();
            assert!(!at.is_sorted(), "{at:?}");
            let shown = shown(&moov.trak[0]);
            assert_eq!(shown.iter().map(|t| t - shown[0]).collect::<Vec<_>>(), at.iter().map(|t| t - at[0]).collect::<Vec<_>>());
        }
        // No decoder here: the sound alone.
        let (mp4, left) = to_mp4_until(H265_AAC, |_| false, &std::sync::atomic::AtomicBool::new(false), true).unwrap();
        assert_eq!((left, moov(&mp4).trak.len()), (Some(Left::Picture), 1));
    }

    #[test]
    fn a_malformed_hvcc_leaves_the_sound_and_hostile_h265_never_panics() {
        let tracks = tracks_of(H265_AAC).unwrap();
        let private = tracks.video.codec_private().unwrap();
        let start = H265_AAC.windows(private.len()).position(|w| w == private).unwrap();
        // Wrong version, more arrays than there are, a truncated record and one without parameter sets.
        let sound = laced_block(1, &[&tracks.sounds[0].data, &tracks.sounds[1].data]);
        for bytes in [
            with(start, &[9]),
            with(start + 22, &[255]),
            mkv_of(H265_AAC, Some(&private[..30]), None, &[], &sound, &[]),
            mkv_of(H265_AAC, Some(&[&private[..22], &[0]].concat()), None, &[], &sound, &[]),
        ] {
            let (mp4, left) = to_mp4_until(&bytes, |_| true, &std::sync::atomic::AtomicBool::new(false), true).unwrap();
            assert_eq!((left, moov(&mp4).trak.len()), (Some(Left::Picture), 1));
        }
        for end in (0..H265_AAC.len()).step_by(13) {
            let _ = to_mp4(&H265_AAC[..end], |_| true);
        }
        let mut bytes = H265_AAC.to_vec();
        for i in (start..start + private.len()).chain((0..bytes.len()).step_by(17)) {
            for mask in [0x01, 0x80, 0xff] {
                bytes[i] ^= mask;
                let _ = to_mp4(&bytes, |_| true);
                bytes[i] ^= mask;
            }
        }

        fn with(at: usize, patch: &[u8]) -> Vec<u8> {
            let mut bytes = H265_AAC.to_vec();
            bytes[at..at + patch.len()].copy_from_slice(patch);
            bytes
        }
    }

    fn element(id: u32, body: &[u8]) -> Vec<u8> {
        let id: Vec<u8> = id.to_be_bytes().into_iter().skip_while(|&b| b == 0).collect();
        let size = (body.len() as u64 | 1 << 56).to_be_bytes();
        [&id[..], &size, body].concat()
    }

    fn number(id: u32, n: u64) -> Vec<u8> {
        element(id, &n.to_be_bytes())
    }

    /// An MKV of one H.264 picture and an AAC track: `private` of the two, more elements before the only cluster and in it.
    fn mkv(video_private: Option<&[u8]>, audio_private: Option<&[u8]>, top: &[u8], blocks: &[u8], info_more: &[u8]) -> Vec<u8> {
        mkv_of(H264_AAC, video_private, audio_private, top, blocks, info_more)
    }

    fn mkv_of(source: &[u8], video_private: Option<&[u8]>, audio_private: Option<&[u8]>, top: &[u8], blocks: &[u8], info_more: &[u8]) -> Vec<u8> {
        let tracks = tracks_of(source).unwrap();
        let entry = |n, kind, track: &TrackEntry, private: Option<&[u8]>, extra: Vec<u8>| {
            let private = private.unwrap_or(track.codec_private().unwrap());
            element(0xae, &[number(0xd7, n), number(0x73c5, n), number(0x83, kind), element(0x86, track.codec_id().as_bytes()), element(0x63a2, private), extra].concat())
        };
        let video = entry(1, 1, &tracks.video, video_private, element(0xe0, &[number(0xb0, 320), number(0xba, 240)].concat()));
        let audio = entry(2, 2, tracks.audio.as_ref().unwrap(), audio_private, vec![]);
        let picture = element(0xa3, &[&[0x81, 0, 0, 0x80][..], &tracks.pictures[0].data].concat());
        let info = element(0x1549a966, &[number(0x2ad7b1, 1_000_000), element(0x4d80, b"t"), element(0x5741, b"t"), info_more.to_vec()].concat());
        let cluster = element(0x1f43b675, &[&number(0xe7, 0)[..], &picture, blocks].concat());
        let head = element(0x1a45dfa3, &[number(0x4287, 4), number(0x4285, 2), element(0x4282, b"matroska")].concat());
        [head, element(0x18538067, &[&info[..], &element(0x1654ae6b, &[video, audio].concat()), top, &cluster].concat())].concat()
    }

    /// `sounds` in a single laced block (1 Xiph, 2 fixed, 3 EBML).
    fn laced_block(lacing: u8, sounds: &[&[u8]]) -> Vec<u8> {
        let mut block = vec![0x82, 0, 0, 0x80 | lacing << 1, (sounds.len() - 1) as u8];
        let rest = &sounds[..sounds.len() - 1];
        match lacing {
            1 => rest.iter().for_each(|s| { block.extend(std::iter::repeat_n(255, s.len() / 255)); block.push((s.len() % 255) as u8); }),
            3 => rest.iter().enumerate().for_each(|(i, s)| {
                // Four bytes each: the first size as it is, then the differences, shifted to be unsigned.
                let value = if i == 0 { s.len() as i64 } else { s.len() as i64 - rest[i - 1].len() as i64 + 0x07ff_ffff };
                block.extend((value as u32 | 1 << 28).to_be_bytes());
            }),
            _ => {}
        }
        sounds.iter().for_each(|s| block.extend_from_slice(s));
        element(0xa3, &block)
    }

    fn laced(lacing: u8, sounds: &[&[u8]]) -> Vec<u8> {
        mkv(None, None, &[], &laced_block(lacing, sounds), &[])
    }

    #[test]
    fn laced_sound_is_unpacked() {
        let sounds = tracks_of(H264_AAC).unwrap().sounds;
        let different: Vec<&[u8]> = sounds.iter().take(5).map(|s| &s.data[..]).collect();
        let equal = vec![different[0]; 4];
        for (lacing, sounds) in [(1, &different), (3, &different), (2, &equal)] {
            let mp4 = to_mp4(&laced(lacing, sounds), |_| true).unwrap();
            let moov = moov(&mp4);
            assert_eq!(moov.trak.len(), 2, "lacing {lacing}");
            assert_eq!(&samples(&mp4, &moov.trak[1]), sounds, "lacing {lacing}");
        }
    }

    #[test]
    fn hostile_h264_never_panics_and_damaged_configurations_are_refused() {
        for file in [H264_OPUS, H264_AAC, &laced(1, &[&[1; 600], &[2; 3]]), &laced(3, &[&[1; 600], &[2; 3], &[3; 9]])] {
            for end in (0..file.len()).step_by(13) {
                let _ = to_mp4(&file[..end], |_| true);
            }
            let mut bytes = file.to_vec();
            for i in (0..900.min(bytes.len())).chain((900..bytes.len()).step_by(17)) {
                for mask in [0x01, 0x80, 0xff] {
                    bytes[i] ^= mask;
                    let _ = to_mp4(&bytes, |_| true);
                    bytes[i] ^= mask;
                }
            }
        }
        // The avcC of the pictures: a wrong version refuses the file, a damaged AAC one only its sound.
        let tracks = tracks_of(H264_AAC).unwrap();
        let start = |private: &[u8]| H264_AAC.windows(private.len()).position(|w| w == private).unwrap();
        let mut bytes = H264_AAC.to_vec();
        bytes[start(tracks.video.codec_private().unwrap())] = 9;
        assert_eq!(to_mp4(&bytes, |_| true).unwrap_err(), "damaged file");
        let mut bytes = H264_AAC.to_vec();
        let at = start(tracks.audio.as_ref().unwrap().codec_private().unwrap());
        bytes[at..at + 2].fill(0);
        assert_eq!(moov(&to_mp4(&bytes, |_| true).unwrap()).trak.len(), 1);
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

    #[test]
    fn pictures_nothing_can_show_leave_the_sound() {
        let stop = std::sync::atomic::AtomicBool::new(false);
        let mut unknown = H264_AAC.to_vec();
        let at = unknown.windows(15).position(|w| w == b"V_MPEG4/ISO/AVC").unwrap();
        unknown[at + 14] = b'X';
        // No decoder for it (VP9 with Opus), a codec nobody here knows (H.264 with AAC, renamed).
        for (bytes, decodes) in [(VP9_OPUS, false), (&unknown[..], true)] {
            let (mp4, left) = to_mp4_until(bytes, |_| decodes, &stop, true).unwrap();
            let moov = moov(&mp4);
            assert_eq!((left, moov.trak.len()), (Some(Left::Picture), 1));
            assert!(moov.trak[0].mdia.minf.smhd.is_some() && moov.mvhd.next_track_id > moov.trak[0].tkhd.track_id);
            assert!((950..=1100).contains(&moov.mvhd.duration.unwrap()), "{:?}", moov.mvhd.duration);
            assert_eq!(samples(&mp4, &moov.trak[0]), tracks_of(bytes).unwrap().sounds.iter().map(|s| &s.data[..]).collect::<Vec<_>>());
            // A poster has nothing to show.
            assert!(to_mp4_until(bytes, |_| decodes, &stop, false).is_err());
        }
        // Neither pictures nor sound.
        let mut nothing = H264_AC3.to_vec();
        let at = nothing.windows(15).position(|w| w == b"V_MPEG4/ISO/AVC").unwrap();
        nothing[at + 14] = b'X';
        assert_eq!(to_mp4(&nothing, |_| true).unwrap_err(), "video codec not supported");
    }

    /// Every element the demuxer walks over while opening costs it at least 48 bytes, for 2 in the file.
    #[test]
    fn a_header_of_empty_elements_is_refused_without_taking_memory() {
        let voids = [0xec, 0x80].repeat(2 << 20);
        let tags = element(0x1254c367, &[0x73, 0x73, 0x80].repeat(1 << 20));
        for (what, bytes) in [("voids in the info", mkv(None, None, &[], &[], &voids)), ("empty tags", mkv(None, None, &tags, &[], &[]))] {
            let result = crate::vorbis_limits_tests::cheap(what, || to_mp4(&bytes, |_| true));
            assert!(result.is_err(), "{what}");
        }
    }

    /// An empty NAL is 2 bytes in the file and 24 in memory, on the main thread.
    #[test]
    fn an_oversized_hvcc_leaves_the_sound_without_taking_memory() {
        let tracks = tracks_of(H265_AAC).unwrap();
        let mut private = tracks.video.codec_private().unwrap().to_vec();
        private[22] += 100;
        for _ in 0..100 {
            private.extend([39, 0xff, 0xff]);
            private.resize(private.len() + 2 * 65535, 0);
        }
        let sound = laced_block(1, &[&tracks.sounds[0].data, &tracks.sounds[1].data]);
        let bytes = mkv_of(H265_AAC, Some(&private), None, &[], &sound, &[]);
        let (mp4, left) = crate::vorbis_limits_tests::cheap("empty NALs in the hvcC", || to_mp4_until(&bytes, |_| true, &std::sync::atomic::AtomicBool::new(false), true)).unwrap();
        assert_eq!((left, moov(&mp4).trak.len()), (Some(Left::Picture), 1));
    }

    #[test]
    fn a_long_index_still_opens() {
        let cue = element(0xbb, &[number(0xb3, 1), element(0xb7, &[number(0xf7, 1), number(0xf1, 1)].concat())].concat());
        let bytes = mkv(None, None, &element(0x1c53bb6b, &cue.repeat(20_000)), &[], &[]);
        assert_eq!(moov(&to_mp4(&bytes, |_| true).unwrap()).trak.len(), 1);
    }

    /// Frames that carry nothing, and elements that are no frame, must not keep the thread for seconds.
    #[test]
    fn empty_laced_frames_and_void_floods_are_bounded_in_time() {
        // Blocks of 7 bytes, each 256 empty frames.
        let empty = mkv(None, None, &[], &[0xa3, 0x85, 0x82, 0, 0, 0x04, 0xff].repeat(1 << 18), &[]);
        let voids = mkv(None, None, &[], &[0xec, 0x80].repeat(32 << 20), &[]);
        // Unoptimised build on a loaded machine; without the caps they take 4 times as long or more.
        for (what, bytes, limit) in [("lacing", empty, 5), ("voids", voids, 15)] {
            let start = std::time::Instant::now();
            let _ = to_mp4(&bytes, |_| true);
            assert!(start.elapsed() < std::time::Duration::from_secs(limit), "{what}: {:?}", start.elapsed());
        }
    }

    #[test]
    fn a_closed_viewer_stops_the_reading() {
        let stop = std::sync::atomic::AtomicBool::new(true);
        let tracks = demux(H264_AAC, &stop).unwrap();
        assert!(tracks.pictures.is_empty() && tracks.sounds.is_empty());
    }

    #[test]
    fn the_first_picture_shown_is_at_the_start_despite_b_frames() {
        let mp4 = to_mp4(H264_OPUS, |_| true).unwrap();
        assert_eq!(shown(&moov(&mp4).trak[0]).into_iter().min(), Some(0));
    }

    #[test]
    fn an_avcc_without_parameter_sets_is_refused() {
        let bytes = mkv(Some(&[1, 66, 0, 30, 0xff, 0xe0, 0]), None, &[], &[], &[]);
        assert_eq!(to_mp4(&bytes, |_| true).unwrap_err(), "damaged file");
    }

    #[test]
    fn aac_frames_of_960_samples_last_960() {
        let sounds = tracks_of(H264_AAC).unwrap().sounds;
        let four: Vec<&[u8]> = sounds.iter().take(4).map(|s| &s.data[..]).collect();
        // AAC-LC, 48 kHz, stereo, frameLengthFlag set.
        let bytes = mkv(None, Some(&[0x11, 0x94]), &[], &laced_block(1, &four), &[]);
        let moov = moov(&to_mp4(&bytes, |_| true).unwrap());
        assert_eq!(moov.trak[1].mdia.minf.stbl.stts.entries, [SttsEntry { sample_count: 4, sample_delta: 960 }]);
    }
}
