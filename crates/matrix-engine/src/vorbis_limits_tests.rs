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
