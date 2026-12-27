// `quad.mp4` (64x48: red, green / blue, white) as a phone would record it: the pixels stay, the track matrix says how to show them.
// Shared by the tests of the Linux helper and of the engine.

/// (name, a, b, c, d, tx, ty of the `tkhd` matrix, displayed size, corners top-left, top-right, bottom-left, bottom-right)
pub type Turn = (&'static str, [i32; 6], (usize, usize), &'static str);

pub const TURNS: [Turn; 8] = [
    ("0", [1, 0, 0, 1, 0, 0], (64, 48), "RGBW"),
    ("90", [0, 1, -1, 0, 48, 0], (48, 64), "BRWG"),
    ("180", [-1, 0, 0, -1, 64, 48], (64, 48), "WBGR"),
    ("270", [0, -1, 1, 0, 0, 64], (48, 64), "GWRB"),
    ("mirrored", [-1, 0, 0, 1, 64, 0], (64, 48), "GRWB"),
    ("mirrored 90", [0, -1, -1, 0, 48, 64], (48, 64), "WGBR"),
    ("mirrored 180", [1, 0, 0, -1, 0, 48], (64, 48), "BWRG"),
    ("mirrored 270", [0, 1, 1, 0, 0, 0], (48, 64), "RBGW"),
];

/// `clip` with the matrix of its first `tkhd` (version 0) replaced.
pub fn turned(clip: &[u8], [a, b, c, d, x, y]: [i32; 6]) -> Vec<u8> {
    let mut out = clip.to_vec();
    let at = out.windows(4).position(|w| w == b"tkhd").expect("tkhd") + 4;
    assert_eq!(out[at], 0, "version 0");
    let matrix = [a << 16, b << 16, 0, c << 16, d << 16, 0, x << 16, y << 16, 1 << 30];
    for (i, v) in matrix.iter().enumerate() {
        out[at + 40 + i * 4..][..4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

/// The colour in the middle of each quarter of an RGBA picture, as in `Turn`.
pub fn corners(width: usize, height: usize, rgba: &[u8]) -> String {
    [(1, 1), (3, 1), (1, 3), (3, 3)]
        .map(|(x, y)| {
            let p = &rgba[(y * height / 4 * width + x * width / 4) * 4..][..3];
            match (p[0] > 128, p[1] > 128, p[2] > 128) {
                (true, false, false) => 'R',
                (false, true, false) => 'G',
                (false, false, true) => 'B',
                (true, true, true) => 'W',
                _ => '?',
            }
        })
        .iter()
        .collect()
}
