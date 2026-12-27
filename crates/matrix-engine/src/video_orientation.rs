//! How an MP4/MOV wants its pictures shown: the matrix of the video track (`tkhd`). Phones record the sensor's pixels and only
//! write the turn (or the front camera's mirroring) there, and the decoders used here hand the pixels over as recorded.
//! Plain `std`: the Linux helper includes this file too.

/// Mirror left to right first, then turn clockwise by `turn` degrees (0, 90, 180, 270; anything else is 0).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Orientation {
    pub turn: u32,
    pub mirrored: bool,
}

/// The boxes of `data` as (type, payload); stops at the first one that does not fit.
fn boxes(mut data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let head = data.get(..8)?;
        let (size, header) = match u32::from_be_bytes(head[..4].try_into().ok()?) {
            0 => (data.len(), 8),
            1 => (usize::try_from(u64::from_be_bytes(data.get(8..16)?.try_into().ok()?)).ok()?, 16),
            n => (n as usize, 8),
        };
        let payload = data.get(header..size)?;
        data = &data[size..];
        Some((&head[4..], payload))
    })
}

fn child<'a>(data: &'a [u8], kind: &[u8]) -> Option<&'a [u8]> {
    boxes(data).find(|b| b.0 == kind).map(|b| b.1)
}

/// The orientation of the first video track of `file`; upright when the file says nothing usable (other containers,
/// cut or odd files, a matrix that is not a quarter turn).
pub fn orientation(file: &[u8]) -> Orientation {
    fn track(file: &[u8]) -> Option<Orientation> {
        let video = |trak: &[u8]| Some(child(child(trak, b"mdia")?, b"hdlr")?.get(8..12)? == b"vide");
        let trak = boxes(child(file, b"moov")?).filter(|b| b.0 == b"trak").map(|b| b.1).find(|t| video(t) == Some(true))?;
        let tkhd = child(trak, b"tkhd")?;
        let matrix = if *tkhd.first()? == 1 { 52 } else { 40 };
        let at = |i: usize| Some(i32::from_be_bytes(tkhd.get(matrix + i * 4..)?.get(..4)?.try_into().ok()?).signum());
        let (mut a, mut b, c, d) = (at(0)?, at(1)?, at(3)?, at(4)?);
        // A negative determinant is a mirrored picture: undo the mirroring, what is left is the turn.
        let mirrored = a * d - b * c < 0;
        if mirrored {
            (a, b) = (-a, -b);
        }
        let turn = match (a, b, c, d) {
            (1, 0, 0, 1) => 0,
            (0, 1, -1, 0) => 90,
            (-1, 0, 0, -1) => 180,
            (0, -1, 1, 0) => 270,
            _ => return None,
        };
        Some(Orientation { turn, mirrored })
    }
    track(file).unwrap_or_default()
}

/// The tightly packed RGBA picture `rgba` as it is to be shown, with its new width and height.
pub fn orient(rgba: Vec<u8>, width: usize, height: usize, how: Orientation) -> (usize, usize, Vec<u8>) {
    let turn = if matches!(how.turn, 90 | 180 | 270) { how.turn } else { 0 };
    if (turn == 0 && !how.mirrored) || Some(rgba.len()) != width.checked_mul(height).and_then(|n| n.checked_mul(4)) {
        return (width, height, rgba);
    }
    let (w, h) = if turn % 180 == 0 { (width, height) } else { (height, width) };
    let mut shown = vec![0u8; rgba.len()];
    for (i, px) in rgba.as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = (i % width, i / width);
        let x = if how.mirrored { width - 1 - x } else { x };
        let (nx, ny) = match turn {
            90 => (height - 1 - y, x),
            180 => (width - 1 - x, height - 1 - y),
            270 => (y, width - 1 - x),
            _ => (x, y),
        };
        shown[(ny * w + nx) * 4..][..4].copy_from_slice(px);
    }
    (w, h, shown)
}
