//! Vorbis headers from a stranger: a few bytes must not make the decoder take gigabytes, abort or run for seconds.
//! `catch_unwind` sees none of that, so these count what the calling thread allocates.
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    io::Cursor,
    time::{Duration, Instant},
};

thread_local! { static LIVE: Cell<(isize, isize)> = const { Cell::new((0, 0)) }; } // (now, highest)

struct Counting;

fn count(bytes: isize) {
    let _ = LIVE.try_with(|v| {
        let (now, highest) = v.get();
        v.set((now + bytes, highest.max(now + bytes)));
    });
}

// SAFETY: every call is passed to `System` unchanged; only sizes are counted.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size() as isize);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        count(-(layout.size() as isize));
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// What the calling thread held at most while doing `work`.
pub(crate) fn peak<T>(work: impl FnOnce() -> T) -> (T, usize) {
    LIVE.set((0, 0));
    let result = work();
    (result, LIVE.get().1 as usize)
}

/// `work` within one second and 64 MB.
pub(crate) fn cheap<T>(what: &str, work: impl FnOnce() -> T) -> T {
    LIVE.set((0, 0));
    let start = Instant::now();
    let result = work();
    let (took, highest) = (start.elapsed(), LIVE.get().1);
    assert!(highest < 64 << 20, "{what}: {highest} bytes");
    assert!(took < Duration::from_secs(1), "{what}: {took:?}");
    result
}

/// A setup header of `books` codebooks, each declaring 2^23 entries in one «ordered» run, with a lookup table.
fn hostile_setup(books: u32, dimensions: u32) -> Vec<u8> {
    let (mut out, mut used) = (b"\x05vorbis".to_vec(), 0u32);
    let mut put = |value: u32, bits: u32| {
        for i in 0..bits {
            if used % 8 == 0 {
                out.push(0);
            }
            *out.last_mut().unwrap() |= (((value >> i) & 1) as u8) << (used % 8);
            used += 1;
        }
    };
    const ENTRIES: u32 = 1 << 23;
    put(books - 1, 8);
    for _ in 0..books {
        put(0x56_4342, 24);
        put(dimensions, 16);
        put(ENTRIES, 24);
        put(1, 1); // ordered
        put(22, 5); // every entry 23 bits long: a complete tree
        put(ENTRIES, 24);
        put(1, 4); // lookup type 1
        put(0, 32);
        put(0, 32);
        put(0, 5); // 1 bit values, no sequence
        let values = match dimensions {
            0 => 0,
            d => (1u32..).take_while(|r| r.checked_pow(d).is_some_and(|p| p <= ENTRIES)).count() as u32,
        };
        for _ in 0..values {
            put(0, 1);
        }
    }
    out
}

const HOSTILE: [(u32, u32); 4] = [(1, 8), (4, 8), (1, 4096), (1, 0)];

#[test]
fn a_hostile_vorbis_setup_in_a_webm_costs_nothing() {
    let webm: &[u8] = include_bytes!("../tests/fixtures/vp9_vorbis_tone.webm");
    let file = matroska_demuxer::MatroskaFile::open(Cursor::new(webm)).unwrap();
    let private = file.tracks().iter().find_map(|t| t.codec_private().filter(|p| p.windows(7).any(|w| w == b"\x01vorbis"))).unwrap();
    let from = webm.windows(private.len()).position(|w| w == private).unwrap();
    let setup = from + private.windows(7).position(|w| w == b"\x05vorbis").unwrap();
    for (books, dimensions) in HOSTILE {
        let hostile = hostile_setup(books, dimensions);
        let mut bytes = webm.to_vec();
        // Same length, so no size of the container changes.
        let slot = &mut bytes[setup..from + private.len()];
        slot.fill(0);
        slot[..hostile.len()].copy_from_slice(&hostile);
        let mp4 = cheap("webm", || crate::video_webm::to_mp4(&bytes, |_| true));
        assert!(mp4.expect("the video is never refused").len() < webm.len(), "{books}x{dimensions}: mute");
    }
}

/// LSB-first bits, as Vorbis packs them.
struct Bits(Vec<u8>, usize);

impl Bits {
    fn put(&mut self, value: u32, bits: u32) {
        for i in 0..bits {
            if self.1 % 8 == 0 {
                self.0.push(0);
            }
            *self.0.last_mut().unwrap() |= (((value >> i) & 1) as u8) << (self.1 % 8);
            self.1 += 1;
        }
    }
}

/// A complete, valid setup header. Each codebook is (dimensions, entries = 2^length, length, lookup type).
/// One floor without partitions, one residue without value books, a short and a long mode, no coupling.
fn setup(books: &[(u32, u32, u32, u32)]) -> Vec<u8> {
    let mut w = Bits(b"\x05vorbis".to_vec(), 0);
    w.put(books.len() as u32 - 1, 8);
    for &(dimensions, entries, length, lookup) in books {
        w.put(0x56_4342, 24);
        w.put(dimensions, 16);
        w.put(entries, 24);
        w.put(1, 1); // ordered
        w.put(length - 1, 5);
        w.put(entries, 32 - entries.leading_zeros());
        w.put(lookup, 4);
        if lookup == 1 {
            w.put(0, 32);
            w.put(0, 32);
            w.put(0, 5); // 1 bit values, no sequence
            let values = match dimensions {
                0 => 0, // the decoder would ask for u32::MAX of them
                d => (1u32..).take_while(|r| r.checked_pow(d).is_some_and(|p| p <= entries)).count(),
            };
            for _ in 0..values {
                w.put(1, 1);
            }
        }
    }
    for (value, bits) in [
        (0, 6), (0, 16), // one time transform
        (0, 6), (1, 16), (0, 5), (0, 2), (4, 4), // one floor of type 1
        (0, 6), (1, 16), (0, 24), (0, 24), (31, 24), (0, 6), (0, 8), (0, 3), (0, 1), // one residue
        (0, 6), (0, 16), (0, 1), (0, 1), (0, 2), (0, 8), (0, 8), (0, 8), // one mapping
        (1, 6), (0, 1), (0, 16), (0, 16), (0, 8), (1, 1), (0, 16), (0, 16), (0, 8), // two modes
        (1, 1),
    ] {
        w.put(value, bits);
    }
    w.0
}

#[test]
fn each_codebook_ceiling_stands_on_its_own() {
    let parse = |books: &[(u32, u32, u32, u32)]| {
        let header = setup(books);
        cheap("setup", || lewton::header::read_header_setup(&header, 2, (6, 13)).is_ok())
    };
    // Exactly 2^17 entries and 2^20 values pass: the headers below are refused for the one thing they add.
    assert!(parse(&[(1, 1 << 16, 16, 0), (15, 1 << 16, 16, 1)]));
    assert!(!parse(&[(1, 1 << 16, 16, 0), (1, 1 << 16, 16, 1), (1, 2, 1, 1)]), "entries");
    assert!(!parse(&[(1, 64, 6, 0), (4096, 512, 9, 1)]), "values");
    assert!(!parse(&[(1, 64, 6, 0), (0, 1, 1, 1)]), "no dimensions");
}

/// An Ogg/Vorbis file of `packets` silent long blocks, one byte each: 4096 samples a packet after the first.
fn silent_ogg(channels: u8, rate: u32, packets: usize) -> Vec<u8> {
    use ogg::writing::PacketWriteEndInfo as End;
    let mut ident = b"\x01vorbis\0\0\0\0".to_vec();
    ident.push(channels);
    ident.extend(rate.to_le_bytes());
    ident.extend([0; 12]);
    ident.extend([6 | 13 << 4, 1]);
    let mut writer = ogg::PacketWriter::new(Vec::new());
    let mut put = |data: Vec<u8>, end| writer.write_packet(data.into_boxed_slice(), 1, end, 0).unwrap();
    put(ident, End::EndPage);
    put(b"\x03vorbis".to_vec(), End::NormalPacket);
    put(setup(&[(1, 64, 6, 0)]), End::EndPage);
    for _ in 1..packets {
        put(vec![2], End::NormalPacket);
    }
    // The last page's position is past the sound, so nothing is trimmed.
    writer.write_packet(Box::new([2]), 1, End::EndStream, u64::MAX >> 1).unwrap();
    writer.into_inner()
}

#[test]
fn ogg_vorbis_takes_one_to_eight_channels() {
    for channels in [1, 8] {
        assert_eq!(crate::audio_file::decode_audio(&silent_ogg(channels, 44_100, 3)).unwrap().samples.len(), 8_192);
    }
    for channels in [0, 9, 255] {
        let got = crate::audio_file::decode_audio(&silent_ogg(channels, 44_100, 3));
        assert!(matches!(got, Err(crate::media::MediaError::UnsupportedType)), "{channels}");
    }
}

#[test]
fn a_long_silent_ogg_vorbis_stops_at_the_sample_ceiling_without_taking_much_more() {
    let ogg = silent_ogg(1, 192_000, crate::media::MAX_SAVE_BYTES / 4 / 4096 + 2);
    LIVE.set((0, 0));
    let got = crate::audio_file::decode_audio(&ogg).map(|a| a.samples.len());
    let highest = LIVE.get().1;
    assert!(matches!(got, Err(crate::media::MediaError::TooLarge)), "{got:?}");
    assert!(highest < 300_000_000, "{highest} bytes");
}

/// `vorbis_tone.ogg` with its header packets (0 identification, 1 comment, 2 setup) passed through `change`.
fn ogg_with(change: impl Fn(usize, &mut Vec<u8>)) -> Vec<u8> {
    use ogg::writing::PacketWriteEndInfo as End;
    let mut reader = ogg::PacketReader::new(Cursor::new(&include_bytes!("../tests/fixtures/vorbis_tone.ogg")[..]));
    let mut writer = ogg::PacketWriter::new(Vec::new());
    let mut index = 0;
    while let Some(mut packet) = reader.read_packet().unwrap() {
        change(index, &mut packet.data);
        index += 1;
        let end = if packet.last_in_stream() { End::EndStream } else if packet.last_in_page() { End::EndPage } else { End::NormalPacket };
        let (serial, position) = (packet.stream_serial(), packet.absgp_page());
        writer.write_packet(packet.data.into_boxed_slice(), serial, end, position).unwrap();
    }
    writer.into_inner()
}

#[test]
fn hostile_vorbis_headers_in_an_ogg_cost_nothing() {
    let decode = |bytes: &[u8]| cheap("ogg", || crate::audio_file::decode_audio(bytes).map(|a| a.samples.len()));
    // The rewriting itself leaves a good file.
    assert_eq!(decode(&ogg_with(|_, _| ())).unwrap(), 44_100);
    for (books, dimensions) in HOSTILE {
        let hostile = hostile_setup(books, dimensions);
        assert!(decode(&ogg_with(|i, data| if i == 2 { data.clone_from(&hostile) })).is_err(), "{books}x{dimensions}");
    }
    // The comment header is not needed, so its lengths (vendor, then number of comments) are never believed.
    for at in [7, 11 + usize::from(comment_vendor_length())] {
        let bytes = ogg_with(|i, data| if i == 1 { data[at..at + 4].fill(0xff) });
        assert_eq!(decode(&bytes).unwrap(), 44_100);
    }
    // A declared rate outside what sound has would lift every limit given in seconds.
    for rate in [1u32, 7_999, 192_001, u32::MAX] {
        let bytes = ogg_with(|i, data| if i == 0 { data[12..16].copy_from_slice(&rate.to_le_bytes()) });
        assert!(matches!(crate::audio_file::decode_audio(&bytes), Err(crate::media::MediaError::UnsupportedType)), "{rate}");
    }
}

fn comment_vendor_length() -> u8 {
    let mut reader = ogg::PacketReader::new(Cursor::new(&include_bytes!("../tests/fixtures/vorbis_tone.ogg")[..]));
    reader.read_packet().unwrap();
    reader.read_packet().unwrap().unwrap().data[7]
}
