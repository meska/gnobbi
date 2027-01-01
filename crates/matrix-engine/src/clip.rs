//! A short MP4/MOV used as a GIF: the file stays a video (never re-encoded), silent and looping. Everything happens in memory.

use crate::{anim::Frames, video_play::Frame};

pub const MAX_SECONDS: u64 = 10;
pub const MAX_BYTES: usize = 10 << 20;
/// Longest side of the video itself.
const MAX_SOURCE_SIDE: u32 = 1920;
/// Longest side and rate of the pictures shown in the loop.
const SIDE: usize = 320;
const FPS: u64 = 10;

/// The marks other clients (mautrix bridges, gomuks, Beeper) read on an `m.video` that is a GIF.
pub const MARKS: [&str; 5] = ["fi.mau.gif", "fi.mau.loop", "fi.mau.autoplay", "fi.mau.hide_controls", "fi.mau.no_audio"];

/// Why a video cannot be a GIF.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    TooLong,
    TooLarge,
    Unusable,
}

impl Refused {
    /// The one line shown (an `i18n` key).
    pub fn line(self) -> &'static str {
        match self {
            Refused::TooLong => "Video too long",
            Refused::TooLarge => "Video too large",
            Refused::Unusable => "This video cannot be used",
        }
    }
}

#[derive(Debug)]
pub struct Clip {
    /// The same file with everything but the pictures blanked.
    pub bytes: Vec<u8>,
    pub mimetype: &'static str,
    pub width: u32,
    pub height: u32,
}

/// An MP4 or MOV by its first bytes; HEIF and AVIF pictures use the same box and are not.
pub fn is_clip(data: &[u8]) -> bool {
    match data.get(4..8) {
        Some(b"ftyp") => !matches!(data.get(8..12), Some(b"heic" | b"heix" | b"heim" | b"heis" | b"hevc" | b"mif1" | b"msf1" | b"avif" | b"avis" | b"M4A " | b"M4B ")),
        Some(b"moov" | b"mdat" | b"wide") => true,
        _ => false,
    }
}

pub fn is_video_mime(mime: Option<&str>) -> bool {
    matches!(mime, Some("video/mp4" | "video/quicktime"))
}

/// Whether a video of this declared size and length can be a GIF; unknown is yes, `prepare` checks the file.
pub fn fits(size: Option<u64>, duration_ms: Option<u64>) -> bool {
    size.is_none_or(|n| n <= MAX_BYTES as u64) && duration_ms.is_none_or(|ms| ms <= MAX_SECONDS * 1000 + 500)
}

/// Whether the event `content` is a video marked as a GIF and small enough to be played as one.
pub fn is_marked(content: &serde_json::Value) -> bool {
    let info = &content["info"];
    content["msgtype"] == "m.video" && info["fi.mau.gif"] == true && fits(info["size"].as_u64(), info["duration"].as_u64())
}

/// A box: its type and the ranges of the whole box and of its payload in the file.
#[derive(Clone)]
struct Atom {
    kind: [u8; 4],
    start: usize,
    body: std::ops::Range<usize>,
}

/// The boxes of `data[range]`; stops at the first one that does not fit.
fn atoms(data: &[u8], range: std::ops::Range<usize>) -> Vec<Atom> {
    let mut out = Vec::new();
    let mut at = range.start;
    while let Some(head) = data.get(at..at.saturating_add(8)).filter(|_| at + 8 <= range.end) {
        let (size, header) = match be32(head, 0) {
            Some(0) => (range.end - at, 8),
            Some(1) => (data.get(at + 8..at + 16).and_then(|b| b.try_into().ok()).and_then(|b| usize::try_from(u64::from_be_bytes(b)).ok()).unwrap_or(0), 16),
            Some(n) => (n as usize, 8),
            None => break,
        };
        let Some(end) = at.checked_add(size).filter(|end| size >= header && *end <= range.end) else { break };
        out.push(Atom { kind: [head[4], head[5], head[6], head[7]], start: at, body: at + header..end });
        at = end;
    }
    out
}

fn find(data: &[u8], range: std::ops::Range<usize>, path: &[&[u8; 4]]) -> Option<Atom> {
    let (first, rest) = path.split_first()?;
    let atom = atoms(data, range).into_iter().find(|a| &a.kind == *first)?;
    if rest.is_empty() { Some(atom) } else { find(data, atom.body, rest) }
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

/// Length in milliseconds of `moov/mvhd`; `None` when it says nothing.
fn duration_ms(data: &[u8]) -> Option<u64> {
    let mvhd = find(data, 0..data.len(), &[b"moov", b"mvhd"])?;
    let body = data.get(mvhd.body)?;
    let (scale, length) = if *body.first()? == 1 {
        (be32(body, 20)?, u64::from_be_bytes(body.get(24..32)?.try_into().ok()?))
    } else {
        (be32(body, 12)?, u64::from(be32(body, 16)?))
    };
    (scale > 0 && length > 0).then(|| length.saturating_mul(1000) / u64::from(scale))
}

/// Where the samples of a track are in the file: its chunk offsets, samples per chunk and sample sizes.
/// `left` is what samples may still claim: a file cannot hold more than itself.
fn sample_ranges(data: &[u8], trak: &Atom, left: &mut usize) -> Option<Vec<std::ops::Range<usize>>> {
    let stbl = find(data, trak.body.clone(), &[b"mdia", b"minf", b"stbl"])?;
    let table = |kind: &[u8; 4]| find(data, stbl.body.clone(), &[kind]).and_then(|a| data.get(a.body));
    let (offsets, wide) = match table(b"stco") {
        Some(t) => (t, false),
        None => (table(b"co64")?, true),
    };
    let (stsc, stsz) = (table(b"stsc")?, table(b"stsz")?);
    let (fixed, samples) = (be32(stsz, 4)? as usize, be32(stsz, 8)? as usize);
    let runs: Vec<(u32, u32)> = (0..be32(stsc, 4)? as usize).map(|i| Some((be32(stsc, 8 + i * 12)?, be32(stsc, 12 + i * 12)?))).collect::<Option<_>>()?;
    if !runs.windows(2).all(|w| w[0].0 < w[1].0) {
        return None;
    }
    let (mut out, mut sample, mut next, mut per) = (Vec::new(), 0usize, 0usize, None);
    for chunk in 0..be32(offsets, 4)? as usize {
        let start = if wide {
            usize::try_from(u64::from_be_bytes(offsets.get(8 + chunk * 8..16 + chunk * 8)?.try_into().ok()?)).ok()?
        } else {
            be32(offsets, 8 + chunk * 4)? as usize
        };
        while let Some((_, n)) = runs.get(next).filter(|(first, _)| *first as usize <= chunk + 1) {
            per = Some(*n as usize);
            next += 1;
        }
        let count = per?.min(samples - sample);
        let length = if fixed > 0 {
            fixed.checked_mul(count)?
        } else {
            (sample..sample + count).try_fold(0usize, |sum, i| sum.checked_add(be32(stsz, 12 + i * 4)? as usize))?
        };
        sample += count;
        *left = left.checked_sub(length)?;
        let end = start.checked_add(length).filter(|end| *end <= data.len())?;
        out.push(start..end);
    }
    // A sample left unplaced would stay in the file.
    (sample == samples).then_some(out)
}

/// Turns a box into `free` space of the same size, so no offset in the file moves.
fn blank(data: &mut [u8], atom: &Atom) {
    data[atom.start + 4..atom.start + 8].copy_from_slice(b"free");
    data[atom.body.clone()].fill(0);
}

/// Zeroes creation and modification time of `mvhd`, `tkhd` or `mdhd`: 64-bit in version 1, else 32-bit.
fn undate(data: &mut [u8], atom: &Atom) {
    let body = &mut data[atom.body.clone()];
    let end = if body.first() == Some(&1) { 20 } else { 12 };
    if let Some(dates) = body.get_mut(4..end) {
        dates.fill(0);
    }
}

/// The picked or received video as a GIF: checked against the limits, then sound, other tracks and metadata
/// (place, date, device) are blanked out in place. Nothing is decoded or re-encoded.
pub fn prepare(data: &[u8]) -> Result<Clip, Refused> {
    use Refused::*;
    if !is_clip(data) {
        return Err(Unusable);
    }
    if data.len() > MAX_BYTES {
        return Err(TooLarge);
    }
    let length = duration_ms(data).ok_or(Unusable)?;
    if !fits(None, Some(length)) {
        return Err(TooLong);
    }
    let top = atoms(data, 0..data.len());
    let moov = top.iter().find(|a| &a.kind == b"moov").ok_or(Unusable)?;
    let inside = atoms(data, moov.body.clone());
    let video = |trak: &Atom| find(data, trak.body.clone(), &[b"mdia", b"hdlr"]).is_some_and(|h| data[h.body].get(8..12) == Some(b"vide"));
    let picture = inside.iter().find(|a| &a.kind == b"trak" && video(a)).ok_or(Unusable)?;
    // The shown size is the last two 16.16 numbers of `tkhd`, before its turn.
    let tkhd = &data[find(data, picture.body.clone(), &[b"tkhd"]).ok_or(Unusable)?.body];
    let side = |back: usize| tkhd.len().checked_sub(back).and_then(|at| be32(tkhd, at)).map(|v| v >> 16);
    let (mut width, mut height) = (side(8).ok_or(Unusable)?, side(4).ok_or(Unusable)?);
    if width == 0 || height == 0 {
        return Err(Unusable);
    }
    if width.max(height) > MAX_SOURCE_SIDE {
        return Err(TooLarge);
    }
    if matches!(crate::video_orientation::orientation(data).turn, 90 | 270) {
        std::mem::swap(&mut width, &mut height);
    }
    let mut bytes = data.to_vec();
    let others: Vec<&Atom> = inside.iter().filter(|a| &a.kind == b"trak" && !video(a)).collect();
    // A fragmented file keeps its samples where this cannot find them: taken only when it has pictures alone.
    if !others.is_empty() && top.iter().any(|a| &a.kind == b"moof") {
        return Err(Unusable);
    }
    let mut left = data.len();
    for trak in others {
        for range in sample_ranges(data, trak, &mut left).ok_or(Unusable)? {
            bytes[range].fill(0);
        }
        blank(&mut bytes, trak);
    }
    let metadata = |a: &Atom| matches!(&a.kind, b"udta" | b"meta" | b"uuid");
    for trak in inside.iter().filter(|a| &a.kind == b"trak" && video(a)) {
        for path in [&[b"tkhd"][..], &[b"mdia", b"mdhd"]] {
            if let Some(head) = find(data, trak.body.clone(), path) {
                undate(&mut bytes, &head);
            }
        }
    }
    if let Some(mvhd) = inside.iter().find(|a| &a.kind == b"mvhd") {
        undate(&mut bytes, mvhd);
    }
    let traks = inside.iter().filter(|a| &a.kind == b"trak" && video(a)).flat_map(|t| atoms(data, t.body.clone()));
    for atom in top.iter().chain(&inside).cloned().chain(traks).filter(|a| metadata(a)) {
        blank(&mut bytes, &atom);
    }
    let mimetype = if data.get(4..8) != Some(b"ftyp") || data.get(8..12) == Some(b"qt  ") { "video/quicktime" } else { "video/mp4" };
    Ok(Clip { bytes, mimetype, width, height })
}

/// The instants (seconds) of the loop's pictures.
fn times(length_ms: u64) -> Vec<f64> {
    let n = (length_ms.min(MAX_SECONDS * 1000) * FPS).div_ceil(1000).max(1);
    (0..n).map(|i| i as f64 / FPS as f64).collect()
}

/// Decoded pictures as an animation no wider than `SIDE`; pictures of another size than the first are dropped.
fn assemble(pictures: impl Iterator<Item = Frame>) -> Option<Frames> {
    let (mut rgba, mut size, mut scaled) = (Vec::new(), None, false);
    for frame in pictures {
        let (w, h) = (frame.width, frame.height);
        let Some(image) = image::RgbaImage::from_raw(w as u32, h as u32, frame.rgba).filter(|_| w > 0 && h > 0) else { continue };
        let longest = w.max(h);
        let image = if longest > SIDE {
            scaled = true;
            image::imageops::thumbnail(&image, (w * SIDE / longest).max(1) as u32, (h * SIDE / longest).max(1) as u32)
        } else {
            image
        };
        if *size.get_or_insert(image.dimensions()) == image.dimensions() {
            rgba.push(image.into_raw());
        }
    }
    let (width, height) = size?;
    let delays_ms = vec![(1000 / FPS) as u32; rgba.len()];
    Some(Frames { width, height, rgba, delays_ms, scaled })
}

/// The loop of a clip, decoded by the system (blocking: never on the UI thread). `None`: not decodable or over a limit.
pub fn frames(data: &[u8]) -> Option<Frames> {
    if !is_clip(data) || data.len() > MAX_BYTES {
        return None;
    }
    let length = duration_ms(data)?;
    if !fits(None, Some(length)) {
        return None;
    }
    // One at a time: a screen of GIFs must not start a system decoder per cell.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    assemble(decode(data, &times(length)))
}

#[cfg(any(target_os = "ios", target_os = "macos"))]
fn decode(data: &[u8], times: &[f64]) -> impl Iterator<Item = Frame> {
    crate::video_play::memory_pictures(data.into(), times, SIDE).into_iter()
}

#[cfg(windows)]
fn decode(data: &[u8], times: &[f64]) -> impl Iterator<Item = Frame> {
    crate::video_child::pictures(data, times)
}

#[cfg(target_os = "android")]
fn decode(data: &[u8], times: &[f64]) -> impl Iterator<Item = Frame> {
    let us: Vec<i64> = times.iter().map(|t| (t * 1e6) as i64).collect();
    let mut out = Vec::new();
    // Shrunk as they come: a hundred full-size pictures do not fit a phone's memory.
    crate::video_frame::android_pictures(data, &us, &mut |frame| {
        out.push(crate::video_frame::fit_to(frame, SIDE));
        true
    });
    out.into_iter()
}

#[cfg(target_os = "linux")]
fn decode(data: &[u8], _times: &[f64]) -> impl Iterator<Item = Frame> {
    LINUX.get().map_or_else(Vec::new, |decode| decode(data)).into_iter()
}

#[cfg(not(any(target_os = "ios", target_os = "macos", windows, target_os = "android", target_os = "linux")))]
fn decode(_data: &[u8], _times: &[f64]) -> impl Iterator<Item = Frame> {
    std::iter::empty()
}

/// Linux decodes in the optional helper process of `matrix-desktop`, which installs this: the pictures of a clip, ten a second.
#[cfg(target_os = "linux")]
static LINUX: std::sync::OnceLock<fn(&[u8]) -> Vec<Frame>> = std::sync::OnceLock::new();

#[cfg(target_os = "linux")]
pub fn set_linux_decoder(decoder: fn(&[u8]) -> Vec<Frame>) {
    let _ = LINUX.set(decoder);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 64x48, 1 s, H.264 + AAC, with a place and a title.
    const SOUND: &[u8] = include_bytes!("../tests/fixtures/gif_sound.mp4");

    #[test]
    fn a_video_is_told_from_a_picture_by_its_first_bytes() {
        for head in [&b"\0\0\0\x18ftypisom"[..], b"\0\0\0\x14ftypqt  ", b"\0\0\x01\0moov"] {
            assert!(is_clip(head), "{head:?}");
        }
        for head in [&b"\0\0\0\x18ftypheic"[..], b"\0\0\0\x1cftypavif", b"GIF89a\0\0\0\0\0\0", b""] {
            assert!(!is_clip(head), "{head:?}");
        }
    }

    #[test]
    fn the_sound_and_the_metadata_go_and_the_pictures_stay_byte_for_byte() {
        let clip = prepare(SOUND).expect("a short video");
        assert_eq!((clip.mimetype, clip.width, clip.height, clip.bytes.len()), ("video/mp4", 64, 48, SOUND.len()));
        let has = |data: &[u8], what: &[u8]| data.windows(what.len()).any(|w| w == what);
        assert!(has(SOUND, b"soun") && has(SOUND, b"gnobbi-secret"));
        assert!(!has(&clip.bytes, b"soun") && !has(&clip.bytes, b"gnobbi-secret"));
        let tracks = |data: &[u8]| {
            let moov = find(data, 0..data.len(), &[b"moov"]).unwrap();
            atoms(data, moov.body).into_iter().filter(|a| &a.kind == b"trak").collect::<Vec<_>>()
        };
        let before = tracks(SOUND);
        assert_eq!((before.len(), tracks(&clip.bytes).len()), (2, 1));
        let [picture, sound] = [&before[0], &before[1]].map(|t| sample_ranges(SOUND, t, &mut SOUND.len()).unwrap());
        assert!(picture.into_iter().all(|r| clip.bytes[r.clone()] == SOUND[r]));
        assert!(!sound.is_empty() && sound.into_iter().all(|r| clip.bytes[r].iter().all(|b| *b == 0)));
    }

    #[test]
    fn the_creation_and_modification_dates_go_in_both_box_versions() {
        let mut dated = SOUND.to_vec();
        let moov = find(SOUND, 0..SOUND.len(), &[b"moov"]).unwrap();
        let trak = atoms(SOUND, moov.body.clone()).into_iter().find(|a| &a.kind == b"trak").unwrap();
        let heads = [
            find(SOUND, moov.body.clone(), &[b"mvhd"]).unwrap().body.start,
            find(SOUND, trak.body.clone(), &[b"tkhd"]).unwrap().body.start,
            find(SOUND, trak.body.clone(), &[b"mdia", b"mdhd"]).unwrap().body.start,
        ];
        // `tkhd` as version 1: two 64-bit dates.
        dated[heads[1]] = 1;
        for (at, long) in [(heads[0], 8), (heads[1], 16), (heads[2], 8)] {
            dated[at + 4..at + 4 + long].fill(0x5a);
        }
        let bytes = prepare(&dated).unwrap().bytes;
        for (at, long) in [(heads[0], 8), (heads[1], 16), (heads[2], 8)] {
            assert_eq!(&bytes[at + 4..at + 4 + long], &vec![0; long][..], "box at {at}");
            assert_eq!(bytes[at + 4 + long..at + 8 + long], dated[at + 4 + long..at + 8 + long], "what follows stays");
        }
    }

    /// A `trak` that is only its sample tables: `chunks` chunks at offset 0, `runs` of `stsc`, `samples` of `fixed` bytes.
    fn tables(chunks: u32, runs: &[(u32, u32)], fixed: u32, samples: u32) -> (Vec<u8>, Atom) {
        let boxed = |kind: &[u8; 4], body: &[u8]| [&(body.len() as u32 + 8).to_be_bytes()[..], kind, body].concat();
        let words = |w: &[u32]| w.iter().flat_map(|w| w.to_be_bytes()).collect::<Vec<u8>>();
        let stco = boxed(b"stco", &[words(&[0, chunks]), vec![0; chunks as usize * 4]].concat());
        let flat: Vec<u32> = runs.iter().flat_map(|(first, per)| [*first, *per, 1]).collect();
        let stsc = boxed(b"stsc", &words(&[&[0, runs.len() as u32][..], &flat].concat()));
        let stsz = boxed(b"stsz", &words(&[0, fixed, samples]));
        let data = boxed(b"trak", &boxed(b"mdia", &boxed(b"minf", &boxed(b"stbl", &[stco, stsc, stsz].concat()))));
        let trak = atoms(&data, 0..data.len()).remove(0);
        (data, trak)
    }

    #[test]
    fn large_sample_tables_are_read_in_one_pass_and_cannot_claim_more_than_the_file() {
        let started = std::time::Instant::now();
        let runs: Vec<(u32, u32)> = (1..=100_000).map(|first| (first, 1)).collect();
        let (data, trak) = tables(100_000, &runs, 1, 100_000);
        assert_eq!(sample_ranges(&data, &trak, &mut data.len()).unwrap().len(), 100_000);
        // Billions of samples in one chunk.
        let (data, trak) = tables(1, &[(1, u32::MAX)], 1, u32::MAX);
        assert!(sample_ranges(&data, &trak, &mut data.len()).is_none());
        // Every chunk claims most of the file again.
        let (data, trak) = tables(100_000, &[(1, 1)], 400_000, 100_000);
        assert!(sample_ranges(&data, &trak, &mut data.len()).is_none());
        // Runs out of order are not a table.
        let (data, trak) = tables(2, &[(2, 1), (1, 1)], 1, 2);
        assert!(sample_ranges(&data, &trak, &mut data.len()).is_none());
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "{:?}", started.elapsed());
    }

    #[test]
    fn what_is_over_a_limit_or_not_a_video_is_refused() {
        assert_eq!(prepare(b"GIF89a").unwrap_err(), Refused::Unusable);
        assert_eq!(prepare(&SOUND[..64]).unwrap_err(), Refused::Unusable, "cut");
        let mut long = SOUND.to_vec();
        let mvhd = find(SOUND, 0..SOUND.len(), &[b"moov", b"mvhd"]).unwrap().body.start;
        long[mvhd + 16..mvhd + 20].copy_from_slice(&11_000u32.to_be_bytes());
        long[mvhd + 12..mvhd + 16].copy_from_slice(&1000u32.to_be_bytes());
        assert_eq!(prepare(&long).unwrap_err(), Refused::TooLong);
        let mut big = SOUND.to_vec();
        big.resize(MAX_BYTES + 1, 0);
        assert_eq!(prepare(&big).unwrap_err(), Refused::TooLarge);
        assert!(!fits(Some(MAX_BYTES as u64 + 1), None) && !fits(None, Some(60_000)) && fits(None, None));
    }

    #[test]
    fn the_loop_has_ten_pictures_a_second_no_wider_than_the_side() {
        assert_eq!((times(1000).len(), times(60_000).len(), times(1).len()), (10, 100, 1));
        let frame = |w: usize, h: usize| Frame { width: w, height: h, rgba: vec![255; w * h * 4] };
        let anim = assemble([frame(640, 320), frame(640, 320), frame(2, 2)].into_iter()).unwrap();
        assert_eq!((anim.width, anim.height, anim.rgba.len(), anim.delays_ms[0]), (320, 160, 2, 100));
        assert!(assemble(std::iter::empty()).is_none());
    }

    #[cfg(any(target_os = "ios", target_os = "macos"))]
    #[test]
    fn the_system_decodes_the_silenced_clip_from_memory() {
        let anim = crate::anim::decode(&prepare(SOUND).unwrap().bytes).expect("pictures");
        assert_eq!((anim.width, anim.height), (64, 48));
        assert!(anim.rgba.len() >= 9, "{}", anim.rgba.len());
        assert!(anim.rgba.windows(2).any(|w| w[0] != w[1]), "it moves");
    }
}
