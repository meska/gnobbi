//! The format of a picture or video, read from its bytes (headers only): the viewer's debug label.
use crate::media::MediaFormat;
use std::io::{BufRead, Read, Seek, SeekFrom};

/// Boxes looked at before giving up on a file: a hostile one cannot make the walk long.
const MAX_BOXES: usize = 4096;
/// The same for Matroska, whose walk is the demuxer's own: reads and seeks it may make (a few dozen per element).
const MAX_STEPS: usize = 1 << 18;
/// Bytes it may read in all: a seek head that points back at itself must not read a huge string over and over.
const MAX_WALK_BYTES: usize = 4 << 20;

/// A source that fails once the caps are spent.
struct Capped<R> {
    inner: R,
    steps: usize,
    bytes: usize,
}

impl<R> Capped<R> {
    fn new(inner: R) -> Self {
        Self { inner, steps: MAX_STEPS, bytes: MAX_WALK_BYTES }
    }

    fn step(&mut self, bytes: usize) -> std::io::Result<()> {
        self.steps = self.steps.checked_sub(1).ok_or_else(|| std::io::Error::other("step cap"))?;
        self.bytes = self.bytes.checked_sub(bytes).ok_or_else(|| std::io::Error::other("byte cap"))?;
        Ok(())
    }
}

impl<R: Read> Read for Capped<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.step(buf.len())?;
        self.inner.read(buf)
    }
}

impl<R: Seek> Seek for Capped<R> {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.step(0)?;
        self.inner.seek(to)
    }

    // Kept apart from `seek`, which would throw a `BufReader`'s buffer away.
    fn stream_position(&mut self) -> std::io::Result<u64> {
        self.step(0)?;
        self.inner.stream_position()
    }
}

pub fn describe<R: BufRead + Seek>(mut r: R) -> MediaFormat {
    let mut format = MediaFormat::default();
    let _ = read(&mut r, &mut format);
    format
}

/// Fills what it can; an I/O error or a cut file leaves what was found.
fn read<R: BufRead + Seek>(r: &mut R, format: &mut MediaFormat) -> Option<()> {
    format.bytes = r.seek(SeekFrom::End(0)).ok()?;
    let head = at(r, 0, 4096)?;
    if head.get(4..8) == Some(b"ftyp") {
        iso(r, &head, format)
    } else if head.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        matroska(r, &head, format)
    } else if head.starts_with(b"OggS") {
        format.mime = Some("application/ogg");
        Some(())
    } else if head.starts_with(b"RIFF") && head.get(8..12) == Some(b"AVI ") {
        format.mime = Some("video/x-msvideo");
        Some(())
    } else if let Ok(kind) = image::guess_format(&head) {
        format.mime = Some(kind.to_mime_type());
        r.seek(SeekFrom::Start(0)).ok()?;
        format.size = image::ImageReader::with_format(r, kind).into_dimensions().ok();
        Some(())
    } else {
        let text = head.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&head).trim_ascii_start();
        format.mime = (text.starts_with(b"<") && text.windows(4).any(|w| w == b"<svg")).then_some("image/svg+xml");
        Some(())
    }
}

/// Up to `len` bytes from `from`.
fn at<R: Read + Seek>(r: &mut R, from: u64, len: u64) -> Option<Vec<u8>> {
    r.seek(SeekFrom::Start(from)).ok()?;
    let mut out = Vec::new();
    r.by_ref().take(len).read_to_end(&mut out).ok()?;
    Some(out)
}

fn be16(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from(u16::from_be_bytes(b.get(i..i + 2)?.try_into().ok()?)))
}

/// A codec name from the file, safe to show: a few printable ASCII characters.
fn codec(raw: &str) -> String {
    let name = match raw {
        "avc1" | "avc3" | "MPEG4/ISO/AVC" => "H.264",
        "hvc1" | "hev1" | "dvh1" | "MPEGH/ISO/HEVC" => "HEVC",
        "vp08" | "VP8" => "VP8",
        "vp09" | "VP9" => "VP9",
        "av01" | "AV1" => "AV1",
        "OPUS" => "Opus",
        "VORBIS" => "Vorbis",
        other => other,
    };
    name.chars().filter(|c| c.is_ascii_graphic()).take(16).collect()
}

/// ISO base media file: AVIF/HEIC pictures, else the tracks of an MP4 or QuickTime movie.
fn iso<R: Read + Seek>(r: &mut R, head: &[u8], format: &mut MediaFormat) -> Option<()> {
    let brand = head.get(8..12)?;
    let brands = &head[8..(u32::from_be_bytes(head[..4].try_into().ok()?) as usize).clamp(8, head.len())];
    if brands.chunks(4).any(|b| b == b"avif" || b == b"avis") {
        format.mime = Some("image/avif");
        if format.bytes <= crate::media::MAX_MEDIA_BYTES as u64 {
            format.size = crate::avif::dimensions(&at(r, 0, format.bytes)?).ok();
        }
        return Some(());
    }
    if [b"heic", b"heix", b"mif1", b"msf1"].iter().any(|b| brand == *b) {
        format.mime = Some("image/heic");
        return Some(());
    }
    format.mime = Some(if brand == b"qt  " { "video/quicktime" } else { "video/mp4" });
    let mut left = MAX_BOXES;
    let end = format.bytes;
    for (kind, start, end) in boxes(r, 0, end, &mut left) {
        if &kind != b"moov" {
            continue;
        }
        for (kind, start, end) in boxes(r, start, end, &mut left) {
            if &kind == b"trak" {
                track(r, start, end, &mut left, format);
            }
        }
    }
    if format.video.is_none() && format.audio.is_some() && brand != b"qt  " {
        format.mime = Some("audio/mp4");
    }
    Some(())
}

/// The child boxes in `from..end`: `(type, body start, body end)`, a cut box ending with its parent.
fn boxes<R: Read + Seek>(r: &mut R, mut from: u64, end: u64, left: &mut usize) -> Vec<([u8; 4], u64, u64)> {
    let mut found = Vec::new();
    while *left > 0 && end.saturating_sub(from) >= 8 {
        *left -= 1;
        let Some(head) = at(r, from, 16).filter(|h| h.len() >= 8) else { break };
        let (size, header) = match u32::from_be_bytes([head[0], head[1], head[2], head[3]]) {
            0 => (end - from, 8),
            1 => match head.get(8..16).and_then(|b| b.try_into().ok()) {
                Some(b) => (u64::from_be_bytes(b), 16),
                None => break,
            },
            n => (u64::from(n), 8),
        };
        if size < header {
            break;
        }
        let next = from.saturating_add(size).min(end);
        found.push(([head[4], head[5], head[6], head[7]], (from + header).min(next), next));
        from = next;
    }
    found
}

fn child<R: Read + Seek>(r: &mut R, (from, end): (u64, u64), name: &[u8; 4], left: &mut usize) -> Option<(u64, u64)> {
    boxes(r, from, end, left).into_iter().find(|b| &b.0 == name).map(|b| (b.1, b.2))
}

/// `mdia` → `hdlr` says picture or sound, `minf/stbl/stsd` holds the codec of the first sample entry.
fn track<R: Read + Seek>(r: &mut R, start: u64, end: u64, left: &mut usize, format: &mut MediaFormat) -> Option<()> {
    let mdia = child(r, (start, end), b"mdia", left)?;
    let hdlr = child(r, mdia, b"hdlr", left)?;
    let handler = at(r, hdlr.0, 12)?;
    let minf = child(r, mdia, b"minf", left)?;
    let stbl = child(r, minf, b"stbl", left)?;
    let stsd = child(r, stbl, b"stsd", left)?;
    // Version/flags and entry count, then the entry: size, fourcc and, for pictures, width and height at 32.
    let entry = at(r, stsd.0 + 8, 36)?;
    let name = codec(&String::from_utf8_lossy(entry.get(4..8)?));
    match handler.get(8..12)? {
        b"vide" if format.video.is_none() => {
            format.video = Some(name);
            format.size = be16(&entry, 32).zip(be16(&entry, 34));
        }
        b"soun" if format.audio.is_none() => format.audio = Some(name),
        _ => {}
    }
    Some(())
}

fn matroska<R: Read + Seek>(r: &mut R, head: &[u8], format: &mut MediaFormat) -> Option<()> {
    use matroska_demuxer::{MatroskaFile, TrackType};
    let webm = head[..head.len().min(64)].windows(4).any(|w| w == b"webm");
    format.mime = Some(if webm { "video/webm" } else { "video/x-matroska" });
    // shortcut: past the caps only the container is said (an index of many thousands of cues); raise them if a real file needs it.
    r.seek(SeekFrom::Start(0)).ok()?;
    // The demuxer is not ours and the input is hostile: a panic in it is just a file that says no more.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let file = MatroskaFile::open(Capped::new(r)).ok()?;
        for track in file.tracks() {
            let id = track.codec_id();
            let name = codec(id.strip_prefix("V_").or_else(|| id.strip_prefix("A_")).unwrap_or(id));
            match track.track_type() {
                TrackType::Video if format.video.is_none() => {
                    format.video = Some(name);
                    format.size = track.video().and_then(|v| Some((v.pixel_width().get().try_into().ok()?, v.pixel_height().get().try_into().ok()?)));
                }
                TrackType::Audio if format.audio.is_none() => format.audio = Some(name),
                _ => {}
            }
        }
        Some(())
    }))
    .ok()?
}

#[cfg(test)]
#[path = "media_format_tests.rs"]
mod tests;
