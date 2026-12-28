use super::*;
use std::io::Cursor;

fn of(bytes: &[u8]) -> MediaFormat {
    describe(Cursor::new(bytes))
}

#[test]
fn pictures_are_told_by_their_bytes() {
    for (format, mime) in [(image::ImageFormat::Png, "image/png"), (image::ImageFormat::Jpeg, "image/jpeg"), (image::ImageFormat::Gif, "image/gif"), (image::ImageFormat::WebP, "image/webp")] {
        let mut out = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(30, 20).write_to(&mut out, format).unwrap();
        let bytes = out.into_inner();
        assert_eq!(of(&bytes), MediaFormat { mime: Some(mime), size: Some((30, 20)), bytes: bytes.len() as u64, ..Default::default() });
    }
    let avif = of(include_bytes!("../tests/fixtures/quad.avif"));
    assert_eq!(avif.mime, Some("image/avif"));
    assert!(avif.size.is_some(), "{avif:?}");
    assert_eq!(of(b"<svg xmlns='http://www.w3.org/2000/svg'/>").mime, Some("image/svg+xml"));
}

/// A picture cut after its header cannot be opened: what is recognised stays.
#[test]
fn a_broken_file_keeps_what_its_header_says() {
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(30, 20).write_to(&mut out, image::ImageFormat::Png).unwrap();
    let whole = out.into_inner();
    let cut = &whole[..whole.len() - 20];
    assert_eq!((of(cut).mime, of(cut).size), (Some("image/png"), Some((30, 20))));
    assert_eq!(of(b"not a picture at all"), MediaFormat { bytes: 20, ..Default::default() });
    assert_eq!(of(b""), MediaFormat::default());
    // Hostile box sizes end the walk instead of looping or allocating.
    assert_eq!(of(b"\0\0\0\x10ftypisom\0\0\0\0\0\0\0\x01moov\xff\xff\xff\xff\xff\xff\xff\xff").mime, Some("video/mp4"));
}

#[test]
fn videos_are_told_by_their_tracks() {
    let mp4 = of(include_bytes!("../tests/fixtures/quad.mp4"));
    assert_eq!((mp4.mime, mp4.video.as_deref()), (Some("video/mp4"), Some("H.264")), "{mp4:?}");
    assert!(mp4.size.is_some_and(|(w, h)| w > 0 && h > 0), "{mp4:?}");
    let hevc = of(include_bytes!("../tests/fixtures/hevc.mp4"));
    assert_eq!(hevc.video.as_deref(), Some("HEVC"), "{hevc:?}");
    let webm = of(include_bytes!("../tests/fixtures/vp9_opus.webm"));
    assert_eq!((webm.mime, webm.video.as_deref(), webm.audio.as_deref()), (Some("video/webm"), Some("VP9"), Some("Opus")));
    assert!(webm.size.is_some());
    let vorbis = of(include_bytes!("../tests/fixtures/vp9_vorbis.webm"));
    assert_eq!(vorbis.audio.as_deref(), Some("Vorbis"));
    assert_eq!(of(include_bytes!("../tests/fixtures/av1.webm")).video.as_deref(), Some("AV1"));
    assert_eq!(of(include_bytes!("../tests/fixtures/vp8.webm")).video.as_deref(), Some("VP8"));
    // Cut before its tracks: the container is still known.
    assert_eq!(of(&include_bytes!("../tests/fixtures/vp9_opus.webm")[..48]).mime, Some("video/webm"));
}

/// Counts what the walk asks of its source, `(steps, bytes)`: never time.
struct Counting<R>(R, std::rc::Rc<std::cell::Cell<(usize, usize)>>);
impl<R> Counting<R> {
    fn count(&self, bytes: usize) {
        let (steps, total) = self.1.get();
        self.1.set((steps + 1, total + bytes));
    }
}
impl<R: Read> Read for Counting<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.0.read(buf)?;
        self.count(n);
        Ok(n)
    }
}
impl<R: Seek> Seek for Counting<R> {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> { self.count(0); self.0.seek(to) }
    fn stream_position(&mut self) -> std::io::Result<u64> { self.count(0); self.0.stream_position() }
}
impl<R: BufRead> BufRead for Counting<R> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> { self.0.fill_buf() }
    fn consume(&mut self, n: usize) { self.0.consume(n) }
}

fn counted<R: BufRead + Seek>(r: R) -> (MediaFormat, usize, usize) {
    let seen = std::rc::Rc::<std::cell::Cell<(usize, usize)>>::default();
    let format = describe(Counting(r, std::rc::Rc::clone(&seen)));
    (format, seen.get().0, seen.get().1)
}

const WEBM: &[u8] = include_bytes!("../tests/fixtures/vp9_opus.webm");

/// The fixture's EBML header and the start of a Segment of unknown size.
fn endless_segment() -> Vec<u8> {
    let segment = WEBM.windows(4).position(|w| w == [0x18, 0x53, 0x80, 0x67]).unwrap();
    [&WEBM[..segment + 4], &[0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]].concat()
}

#[test]
fn a_matroska_of_nothing_but_voids_stops_at_the_step_cap() {
    let mut hostile = endless_segment();
    hostile.extend([0xec, 0x80].repeat(512 * 1024));
    let path = std::env::temp_dir().join(format!("gnobbi-voids-{}.webm", std::process::id()));
    std::fs::write(&path, &hostile).unwrap();
    let from_file = counted(std::io::BufReader::new(std::fs::File::open(&path).unwrap()));
    std::fs::remove_file(&path).unwrap();
    for (format, steps, _) in [counted(Cursor::new(&hostile)), from_file] {
        assert!(steps <= MAX_STEPS + 100, "{steps} steps");
        assert_eq!((format.mime, format.video, format.bytes), (Some("video/webm"), None, hostile.len() as u64));
    }
}

/// A seek head that names itself sends the demuxer round for ever, reading its entries each time.
#[test]
fn a_matroska_seek_head_that_points_at_itself_stops_at_the_caps() {
    let element = |id: &[u8], body: &[u8]| [id, &[0x01], &(body.len() as u64).to_be_bytes()[1..], body].concat();
    let seek = |id: &[u8]| element(&[0x4d, 0xbb], &[element(&[0x53, 0xab], id), element(&[0x53, 0xac], &[0])].concat());
    let head = element(&[0x11, 0x4d, 0x9b, 0x74], &[seek(&vec![0; 1 << 20]), seek(&[0x11, 0x4d, 0x9b, 0x74])].concat());
    let hostile = [endless_segment(), head].concat();
    let (format, steps, bytes) = counted(Cursor::new(&hostile));
    assert!(steps <= MAX_STEPS + 100 && bytes <= MAX_WALK_BYTES + 8192, "{steps} steps, {bytes} bytes");
    assert_eq!((format.mime, format.video), (Some("video/webm"), None));
}
