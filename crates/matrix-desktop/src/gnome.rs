// SPDX-License-Identifier: MIT OR Apache-2.0
//! Gnome avatar generator: pure port of the Go `gnomeSVG(seed, female)`; same seed, same SVG, byte for byte.
use sha2::{Digest, Sha256};

const BGS: [&str; 16] = [
    "#cfe8ff",
    "#ffe3b8",
    "#d9f2c4",
    "#f6cfe6",
    "#e3d7ff",
    "#ffd6d0",
    "#c9f1ee",
    "#f3efb0",
    "#b8c6ff",
    "#ffc9a8",
    "#d0f0e0",
    "#e8e8e8",
    "#ffd9ec",
    "#c7f0a8",
    "#a8d8f0",
    "#fff0c2",
];

const HATS: [&str; 18] = [
    "#d62828",
    "#2a6fdb",
    "#2e9e4f",
    "#8e44ad",
    "#f07f13",
    "#e6b800",
    "#d6336c",
    "#16a5a5",
    "#1d3557",
    "#6a994e",
    "#9b2226",
    "#7b5e3b",
    "#0b7285",
    "#c2255c",
    "#5f3dc4",
    "#e8590c",
    "#495057",
    "#82c91e",
];

const BANDS: [&str; 6] = [
    "#f5d142",
    "#ffffff",
    "#222222",
    "#d62828",
    "#2a6fdb",
    "#e0e0e0",
];

const SKINS: [&str; 8] = [
    "#f6c9a4",
    "#eab08a",
    "#d99a6c",
    "#fbd9c0",
    "#c68642",
    "#8d5524",
    "#a5d6a7",
    "#b39ddb",
];

const BEARDS: [&str; 12] = [
    "#f5f5f5",
    "#c9ccd1",
    "#8a5a33",
    "#e07a1f",
    "#4a3b32",
    "#e8d9a0",
    "#a33b20",
    "#222222",
    "#6d6d6d",
    "#d4a373",
    "#ff8fab",
    "#74c0fc",
];

const TUNICS: [&str; 12] = [
    "#3b7a3b",
    "#7a4a2b",
    "#35508f",
    "#8f3535",
    "#5a5a5a",
    "#6b3f8f",
    "#2f6f73",
    "#a0742c",
    "#c0392b",
    "#2c3e50",
    "#1e8449",
    "#d68910",
];

const NOSES: [&str; 4] = [
    "#e58a7d",
    "#d9776a",
    "#e8a090",
    "#c9645a",
];

/// 0..10 are the Go originals; 10..15 (short, forked, braided, very long, brush) are Rust-only, see `NEW_BEARDS`.
const BEARD_PATHS: [&str; 15] = [
    "M76 122 Q78 238 128 238 Q178 238 180 122 Q128 160 76 122Z",
    "M78 122 Q88 205 128 248 Q168 205 178 122 Q128 164 78 122Z",
    "M78 122 Q84 192 128 196 Q172 192 178 122 Q128 158 78 122Z",
    "M78 122 Q78 205 102 236 L128 196 L154 236 Q178 205 178 122 Q128 160 78 122Z",
    "",
    "M104 160 Q128 172 152 160 Q150 210 128 218 Q106 210 104 160Z",
    "M76 122 Q70 170 92 196 Q100 222 128 232 Q156 222 164 196 Q186 170 180 122 Q128 160 76 122Z",
    "M80 130 Q70 200 92 240 Q104 200 112 150 Q128 165 144 150 Q152 200 164 240 Q186 200 176 130 Q128 160 80 130Z",
    "M76 122 Q74 170 100 176 Q128 164 156 176 Q182 170 180 122 Q128 156 76 122Z",
    "M76 122 Q70 160 90 180 Q76 210 110 236 Q128 226 146 236 Q180 210 166 180 Q186 160 180 122 Q128 160 76 122Z",
    "M78 124 Q80 176 128 184 Q176 176 178 124 Q128 160 78 124Z",
    "M78 122 Q70 180 96 238 Q116 200 124 176 L128 172 L132 176 Q140 200 160 238 Q186 180 178 122 Q128 160 78 122Z",
    "M104 160 Q128 172 152 160 Q158 176 150 186 Q162 198 148 210 Q160 224 146 236 Q128 252 110 236 Q96 224 108 210 Q94 198 106 186 Q98 176 104 160Z",
    "M76 122 Q64 200 84 256 L172 256 Q192 200 180 122 Q128 160 76 122Z",
    "M78 122 Q76 160 84 190 L172 190 Q180 160 178 122 Q128 160 78 122Z",
];

/// Seeds with `h[28] % 4 == 0` swap their beard for one of the Rust-only ones (`h[29]`); the rest stay identical to the Go output.
pub fn has_new_beard(seed: &str) -> bool {
    Sha256::digest(seed.as_bytes())[28] % 4 == 0
}

/// Rust-only female hairstyles (braids, bun, bangs, pigtails): back layer drawn behind the head, then the bangs overlay.
const NEW_HAIR: [(&str, &str); 4] = [
    ("M72 118 Q60 150 76 160 Q60 170 76 180 Q60 190 76 200 Q60 212 76 222 Q94 200 90 150Z M184 118 Q196 150 180 160 Q196 170 180 180 Q196 190 180 200 Q196 212 180 222 Q162 200 166 150Z", ""),
    ("M70 120 Q62 170 98 182 L128 150 L158 182 Q194 170 186 120 Q128 160 70 120Z M186 150 Q214 150 212 176 Q210 202 184 198 Q166 190 170 170Q172 150 186 150Z", ""),
    ("M76 118 Q60 160 80 200 Q100 190 98 140Z M180 118 Q196 160 176 200 Q156 190 158 140Z", "M82 124 Q80 94 128 90 Q176 94 174 124 Q166 108 152 120 Q140 106 128 122 Q116 106 104 120 Q90 108 82 124Z"),
    ("M66 112 Q34 150 50 206 Q78 176 76 122Z M190 112 Q222 150 206 206 Q178 176 180 122Z", ""),
];

/// Female seeds with `h[28] % 3 == 0` use one of `NEW_HAIR` (`h[29]`, the males' beard bytes, free for females); the rest stay identical to the Go output.
pub fn has_new_hair(seed: &str, female: bool) -> bool {
    female && Sha256::digest(seed.as_bytes())[28] % 3 == 0
}

const MUSTACHES: [&str; 6] = [
    "",
    "M128 152 Q100 144 84 164 Q104 160 128 160 Q152 160 172 164 Q156 144 128 152Z",
    "M128 148 Q92 142 88 170 Q110 166 128 160 Q146 166 168 170 Q164 142 128 148Z",
    "",
    "M128 152 Q110 146 94 158 Q86 150 80 158 Q90 176 104 168 Q118 162 128 162 Q138 162 152 168 Q166 176 176 158 Q170 150 162 158 Q146 146 128 152Z",
    "M128 146 Q84 140 80 178 Q104 170 128 162 Q152 170 176 178 Q172 140 128 146Z",
];

const HAT_PATHS: [&str; 11] = [
    "M66 110 Q128 88 190 110 L136 10 Q128 0 120 10Z",
    "M66 110 Q128 88 190 110 Q176 60 140 44 Q170 30 214 62 Q160 0 118 34 Q84 62 66 110Z",
    "M66 110 Q128 88 190 110 Q180 52 128 46 Q76 52 66 110Z",
    "M66 110 Q128 88 190 110 L140 14 Q128 2 116 14Z",
    "M190 110 Q128 88 66 110 Q80 60 116 44 Q86 30 42 62 Q96 0 138 34 Q172 62 190 110Z",
    "M66 110 Q128 88 190 110 Q150 56 128 40 Q106 56 66 110Z",
    "M66 110 Q128 88 190 110 Q170 50 160 6 Q100 40 66 110Z",
    "M190 110 Q128 88 66 110 Q86 50 96 6 Q156 40 190 110Z",
    "M70 110 Q128 90 186 110 L130 4 Q128 0 126 4Z",
    "M66 110 Q128 88 190 110 Q192 62 128 56 Q64 62 66 110Z",
    "M66 110 Q128 88 190 110 Q172 56 150 36 Q176 44 196 78 Q180 30 134 8 Q120 30 66 110Z",
];

/// Hats added after the Go port, in order: crooked point, cuffed, pom-pom, patched, short cone, star.
/// Not in `HAT_PATHS` so the Go-parity selection of the original hats stays untouched (see `new_hat`).
pub const NEW_HAT_PATHS: [&str; 6] = [
    "M66 110 Q128 88 190 110 Q168 72 158 48 Q152 26 180 14 Q130 8 112 44 Q84 70 66 110Z",
    "M72 100 Q128 86 184 100 Q176 50 128 36 Q80 50 72 100Z",
    "M66 110 Q128 88 190 110 Q180 56 128 44 Q76 56 66 110Z",
    "M66 110 Q128 88 190 110 L138 12 Q128 0 118 12Z",
    "M66 110 Q128 88 190 110 Q160 70 140 50 Q128 42 116 50 Q96 70 66 110Z",
    "M66 110 Q128 88 190 110 Q180 52 128 46 Q76 52 66 110Z",
];
/// Accent layer drawn over each new hat in a BANDS colour (cuff, pom-pom, patch, star); None = nothing.
const NEW_HAT_ACCENTS: [&str; 6] = [
    "",
    "M64 112 Q128 90 192 112 L188 94 Q128 74 68 94Z",
    "M128 42 m-13 0 a13 13 0 1 0 26 0 a13 13 0 1 0 -26 0Z",
    "M110 64 L136 60 L140 82 L114 88Z",
    "",
    "M128 53 L133 66 L146 66 L136 74 L139 87 L128 80 L117 87 L120 74 L110 66 L123 66Z",
];

/// 1 seed in 3 gets one of the new hats (own hash bytes 30/31 (28/29 are the new beards), so every other seed keeps its Go hat).
fn new_hat(h: &[u8; 32]) -> Option<usize> {
    (pick(h, 30, 3) == 0).then(|| pick(h, 31, NEW_HAT_PATHS.len()))
}

// Optional accessories (Rust-only): colour tables, indexed by `h[17] / 3`.
const FRAMES: [&str; 5] = ["#333333", "#7b5e3b", "#d6336c", "#1971c2", "#e6b800"];
const FRECKLES: [&str; 4] = ["#a0522d", "#b5651d", "#8d5524", "#c4723a"];
const PETALS: [&str; 6] = ["#ffffff", "#ff8fab", "#fcc2d7", "#d0bfff", "#ffd8a8", "#b2f2bb"];
const SCARVES: [&str; 7] = ["#e03131", "#f08c00", "#1c7ed6", "#2f9e44", "#ae3ec9", "#f783ac", "#fff3bf"];
const EARRINGS: [&str; 4] = ["#f5c518", "#c9ccd1", "#ff8fab", "#74c0fc"];
const ROSY: [&str; 3] = ["#e5484d", "#e03131", "#f03e3e"];

const GLASSES: u8 = 1;
const FRECKLED: u8 = 2;
const FLOWER: u8 = 4;
const SCARF: u8 = 8;
const EARRING: u8 = 16;
const RED_CHEEKS: u8 = 32;

/// Bitmask of the optional accessories a seed draws: 1 seed in 3 has any (`h[17] % 3`), `h[18]` bits 0..6 say which.
pub fn accessories(seed: &str, female: bool) -> u8 {
    build(seed, female).1
}

fn pick(h: &[u8; 32], i: usize, n: usize) -> usize {
    h[i] as usize % n
}

pub fn gnome_svg(seed: &str, female: bool) -> String {
    build(seed, female).0
}

fn build(seed: &str, female: bool) -> (String, u8) {
    let h: [u8; 32] = Sha256::digest(seed.as_bytes()).into();
    let (hp, mut bp) = (pick(&h, 5, HAT_PATHS.len()) as i32, pick(&h, 6, 10) as i32);
    let (eye, mut nose) = (pick(&h, 7, 11), 13 + pick(&h, 8, 9));
    let mut mu = pick(&h, 9, MUSTACHES.len());
    if bp == 4 && (mu == 0 || mu == 3) {
        mu = 1 + pick(&h, 10, 2);
    }
    if has_new_beard(seed) {
        bp = 10 + pick(&h, 29, BEARD_PATHS.len() - 10) as i32;
    }
    let skin = SKINS[pick(&h, 2, SKINS.len())];
    let beard = BEARDS[pick(&h, 3, BEARDS.len())];
    if female {
        bp = -1;
        mu = 0;
        nose = 10 + pick(&h, 8, 5);
    }
    let nh = new_hat(&h);
    // hat decoration (patch and star sit where the decorations go: skip those two)
    let deco = if matches!(nh, Some(3 | 5)) { 5 } else { pick(&h, 16, 6) };
    let blush = female || pick(&h, 11, 3) == 0;
    let mut acc = if h[17] % 3 == 0 { h[18] & 63 } else { 0 };
    // eyes 7/8 are lopsided and the Go glasses already sit there: no second pair
    if pick(&h, 13, 6) < 2 || eye == 7 || eye == 8 { acc &= !GLASSES; }
    // red cheeks only where there is no blush yet
    if blush { acc &= !RED_CHEEKS; }
    // freckles would clash with blush, red cheeks, lenses or the Go freckles
    if blush || acc & (RED_CHEEKS | GLASSES) != 0 || pick(&h, 19, 7) == 0 { acc &= !FRECKLED; }
    // no flower on pom-poms, stars or a hat that already has a flower
    if matches!(nh, Some(2 | 5)) || (nh.is_none() && matches!(hp, 2 | 5 | 10)) || deco == 1 { acc &= !FLOWER; }
    // the scarf sits at the neck: beards reaching below it (long, forked, braided, very long...) would bury it
    if !(female || matches!(bp, 2 | 4 | 8 | 10 | 14)) { acc &= !SCARF; }
    let ci = h[17] as usize / 3;
    let mut b = String::new();
    macro_rules! f {
        ($($a:tt)*) => { b.push_str(&format!($($a)*)) };
    }
    f!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="24 0 208 208"><rect width="256" height="256" fill="{}"/>"#, BGS[pick(&h, 0, BGS.len())]);
    f!(r#"<path d="M52 256 Q54 188 128 184 Q202 188 204 256Z" fill="{}"/>"#, TUNICS[pick(&h, 4, TUNICS.len())]);
    if acc & SCARF != 0 {
        f!(r#"<path d="M86 188 Q128 176 170 188 L172 204 Q128 216 84 204Z" fill="{}"/>"#, SCARVES[ci % SCARVES.len()]);
    }
    match pick(&h, 23, 4) {
        1 => f!(r##"<circle cx="128" cy="110" r="92" fill="#fff" fill-opacity="0.35"/>"##),
        2 => f!(r##"<circle cx="52" cy="40" r="26" fill="#fff" fill-opacity="0.35"/><circle cx="215" cy="60" r="16" fill="#fff" fill-opacity="0.35"/><circle cx="205" cy="170" r="22" fill="#fff" fill-opacity="0.35"/>"##),
        3 => f!(r##"<rect x="0" y="150" width="256" height="106" fill="#000" fill-opacity="0.08"/>"##),
        _ => {}
    }
    let nair = has_new_hair(seed, female).then(|| pick(&h, 29, NEW_HAIR.len()));
    if let Some(n) = nair {
        f!(r#"<path d="{}" fill="{}"/>"#, NEW_HAIR[n].0, beard);
        if n == 3 {
            // pigtail ties sit at the sides under the hat brim; the scrunchie reuses the hat-band palette
            f!(r#"<circle cx="68" cy="122" r="7" fill="{0}"/><circle cx="188" cy="122" r="7" fill="{0}"/>"#, BANDS[pick(&h, 15, BANDS.len())]);
        }
    } else if female {
        match pick(&h, 27, 3) {
            0 => f!(r#"<path d="M74 104 Q52 200 82 236 Q100 210 98 150Z M182 104 Q204 200 174 236 Q156 210 158 150Z" fill="{}"/>"#, beard),
            1 => f!(r##"<path d="M76 110 Q66 170 84 206 L98 150Z M180 110 Q190 170 172 206 L158 150Z" fill="{0}"/><circle cx="84" cy="214" r="10" fill="{0}"/><circle cx="172" cy="214" r="10" fill="{0}"/><circle cx="84" cy="200" r="4" fill="#ff5c8a"/><circle cx="172" cy="200" r="4" fill="#ff5c8a"/>"##, beard),
            _ => f!(r#"<ellipse cx="128" cy="130" rx="64" ry="62" fill="{}"/>"#, beard),
        }
    }
    if pick(&h, 21, 2) == 0 {
        f!(r#"<path d="M80 116 L52 102 L82 144Z M176 116 L204 102 L174 144Z" fill="{}"/>"#, skin);
    } else {
        f!(r#"<ellipse cx="80" cy="130" rx="9" ry="14" fill="{0}"/><ellipse cx="176" cy="130" rx="9" ry="14" fill="{0}"/>"#, skin);
    }
    if pick(&h, 22, 4) == 0 {
        f!(r##"<circle cx="78" cy="148" r="5" fill="#f5c518"/>"##);
    }
    f!(r#"<ellipse cx="128" cy="124" rx="{}" ry="{}" fill="{}"/>"#, 46 + 4 * pick(&h, 20, 3), 44 + 4 * pick(&h, 24, 3), skin);
    if pick(&h, 11, 3) == 0 {
        f!(r##"<circle cx="94" cy="136" r="9" fill="#f28b82"/><circle cx="162" cy="136" r="9" fill="#f28b82"/>"##);
    }
    if acc & RED_CHEEKS != 0 {
        f!(r#"<circle cx="92" cy="134" r="11" fill="{0}"/><circle cx="164" cy="134" r="11" fill="{0}"/>"#, ROSY[ci % ROSY.len()]);
    }
    if acc & FRECKLED != 0 {
        let c = FRECKLES[ci % FRECKLES.len()];
        for (x, y) in [(86, 126), (93, 130), (94, 122)] {
            f!(r#"<circle cx="{x}" cy="{y}" r="2" fill="{c}"/><circle cx="{}" cy="{y}" r="2" fill="{c}"/>"#, 256 - x);
        }
    }
    if let Some(n) = nair.filter(|&n| !NEW_HAIR[n].1.is_empty()) {
        // bangs sit above the eyes, so every hat (bottom edge y~100) covers or meets them
        f!(r#"<path d="{}" fill="{}"/>"#, NEW_HAIR[n].1, beard);
    }
    if bp >= 0 && !BEARD_PATHS[bp as usize].is_empty() {
        f!(r#"<path d="{}" fill="{}"/>"#, BEARD_PATHS[bp as usize], beard);
    }
    if !female && !MUSTACHES[mu].is_empty() {
        f!(r#"<path d="{}" fill="{}"/>"#, MUSTACHES[mu], beard);
    }
    let nc = NOSES[pick(&h, 12, NOSES.len())];
    f!(r#"<circle cx="128" cy="140" r="{}" fill="{}"/>"#, nose, nc);
    match pick(&h, 25, 3) {
        0 => f!(r#"<circle cx="{}" cy="144" r="{}" fill="{}"/>"#, 128 + nose / 2, nose / 2 + 2, nc),
        1 => f!(r##"<circle cx="122" cy="134" r="3" fill="#fff" fill-opacity="0.6"/>"##),
        _ => {}
    }
    match eye {
        0 => f!(r##"<circle cx="106" cy="114" r="5" fill="#222"/><circle cx="150" cy="114" r="5" fill="#222"/>"##),
        1 => f!(r##"<circle cx="106" cy="114" r="12" fill="#fff"/><circle cx="150" cy="112" r="15" fill="#fff"/><circle cx="108" cy="116" r="5" fill="#222"/><circle cx="147" cy="114" r="6" fill="#222"/>"##),
        2 => f!(r##"<circle cx="106" cy="116" r="5" fill="#222"/><circle cx="150" cy="116" r="5" fill="#222"/><path d="M92 100 L120 108 M164 100 L136 108" stroke="#222" stroke-width="5" fill="none"/>"##),
        3 => f!(r##"<path d="M96 116 Q106 124 116 116 M140 116 Q150 124 160 116" stroke="#222" stroke-width="4" fill="none"/>"##),
        4 => f!(r##"<circle cx="106" cy="114" r="11" fill="#fff"/><circle cx="150" cy="114" r="11" fill="#fff"/><circle cx="106" cy="114" r="3" fill="#222"/><circle cx="150" cy="114" r="3" fill="#222"/>"##),
        5 => f!(r##"<circle cx="106" cy="114" r="5" fill="#222"/><path d="M140 116 Q150 108 160 116" stroke="#222" stroke-width="4" fill="none"/>"##),
        6 => f!(r##"<path d="M96 118 Q106 106 116 118 M140 118 Q150 106 160 118" stroke="#222" stroke-width="4" fill="none"/>"##),
        7 => f!(r##"<circle cx="106" cy="114" r="5" fill="#222"/><path d="M84 98 L172 130" stroke="#222" stroke-width="3" fill="none"/><circle cx="150" cy="116" r="13" fill="#222"/>"##),
        8 => f!(r##"<circle cx="108" cy="116" r="4" fill="#222"/><circle cx="150" cy="112" r="18" fill="#fff"/><circle cx="154" cy="114" r="4" fill="#222"/>"##),
        9 => f!(r##"<circle cx="106" cy="114" r="11" fill="#222"/><circle cx="150" cy="114" r="11" fill="#222"/><circle cx="110" cy="110" r="4" fill="#fff"/><circle cx="154" cy="110" r="4" fill="#fff"/>"##),
        _ => f!(r##"<circle cx="106" cy="114" r="11" fill="#fff"/><circle cx="150" cy="114" r="11" fill="#fff"/><circle cx="111" cy="117" r="4" fill="#222"/><circle cx="145" cy="117" r="4" fill="#222"/>"##),
    }
    if female {
        f!(r##"<circle cx="94" cy="136" r="9" fill="#f28b82" fill-opacity="0.7"/><circle cx="162" cy="136" r="9" fill="#f28b82" fill-opacity="0.7"/>"##);
        f!(r##"<path d="M94 110 L87 104 M98 104 L94 97 M162 110 L169 104 M158 104 L162 97" stroke="#222" stroke-width="3" stroke-linecap="round" fill="none"/>"##);
        f!(r##"<path d="M114 162 Q128 175 142 162" stroke="#c0392b" stroke-width="5" stroke-linecap="round" fill="none"/>"##);
    }
    if !female && eye != 2 && eye != 7 && pick(&h, 26, 3) == 0 {
        f!(r#"<path d="M92 98 Q106 88 120 98 M136 98 Q150 88 164 98" stroke="{}" stroke-width="7" stroke-linecap="round" fill="none"/>"#, beard);
    }
    // the eye patch (eye 7) fills a lens: no glasses on it
    match if eye == 7 { 2 } else { pick(&h, 13, 6) } {
        0 => f!(r##"<circle cx="106" cy="114" r="17" fill="none" stroke="#333" stroke-width="4"/><circle cx="150" cy="114" r="17" fill="none" stroke="#333" stroke-width="4"/><path d="M123 114 L133 114" stroke="#333" stroke-width="4"/>"##),
        1 => f!(r##"<rect x="88" y="99" width="36" height="30" rx="5" fill="none" stroke="#333" stroke-width="4"/><rect x="132" y="99" width="36" height="30" rx="5" fill="none" stroke="#333" stroke-width="4"/><path d="M124 112 L132 112" stroke="#333" stroke-width="4"/>"##),
        _ => {}
    }
    if acc & GLASSES != 0 {
        f!(r#"<circle cx="106" cy="114" r="16" fill="none" stroke="{0}" stroke-width="3"/><circle cx="150" cy="114" r="16" fill="none" stroke="{0}" stroke-width="3"/><path d="M122 112 Q128 108 134 112" stroke="{0}" stroke-width="3" fill="none"/>"#, FRAMES[ci % FRAMES.len()]);
    }
    if acc & EARRING != 0 {
        f!(r#"<circle cx="176" cy="148" r="5" fill="none" stroke="{}" stroke-width="3"/>"#, EARRINGS[ci % EARRINGS.len()]);
    }
    match pick(&h, 19, 7) {
        0 => f!(r##"<circle cx="92" cy="138" r="2" fill="#a0522d"/><circle cx="100" cy="142" r="2" fill="#a0522d"/><circle cx="98" cy="134" r="2" fill="#a0522d"/><circle cx="164" cy="138" r="2" fill="#a0522d"/><circle cx="156" cy="142" r="2" fill="#a0522d"/><circle cx="158" cy="134" r="2" fill="#a0522d"/>"##),
        1 => f!(r##"<circle cx="160" cy="146" r="3" fill="#5a3a22"/>"##),
        2 => f!(r##"<path d="M150 90 L166 128" stroke="#b5483a" stroke-width="3" fill="none"/>"##),
        _ => {}
    }
    let hat = HATS[pick(&h, 1, HATS.len())];
    let band = BANDS[pick(&h, 15, BANDS.len())];
    // an accent equal to the hat colour would vanish: take the next band colour
    let accent = if band == hat { BANDS[(pick(&h, 15, BANDS.len()) + 1) % BANDS.len()] } else { band };
    f!(r#"<path d="{}" fill="{}"/>"#, nh.map_or(HAT_PATHS[hp as usize], |n| NEW_HAT_PATHS[n]), hat);
    if pick(&h, 14, 2) == 0 && !matches!(nh, Some(1)) {
        f!(r#"<path d="M70 102 Q128 82 186 102 L182 114 Q128 94 74 114Z" fill="{}"/>"#, band);
    }
    if let Some(n) = nh.filter(|&n| !NEW_HAT_ACCENTS[n].is_empty()) {
        f!(r#"<path d="{}" fill="{}"/>"#, NEW_HAT_ACCENTS[n], accent);
    }
    if nh.is_none() && hp == 10 {
        f!(r#"<circle cx="128" cy="54" r="11" fill="{}"/>"#, BANDS[pick(&h, 15, BANDS.len())]);
    }
    match deco {
        0 => f!(r##"<circle cx="100" cy="100" r="4" fill="#fff"/><circle cx="128" cy="95" r="4" fill="#fff"/><circle cx="156" cy="100" r="4" fill="#fff"/>"##),
        1 => f!(r##"<circle cx="164" cy="98" r="6" fill="#fff"/><circle cx="170" cy="94" r="5" fill="#ff8fab"/><circle cx="158" cy="94" r="5" fill="#ff8fab"/><circle cx="164" cy="90" r="5" fill="#ff8fab"/><circle cx="164" cy="98" r="3" fill="#f5c518"/>"##),
        2 => f!(r##"<path d="M168 100 Q196 70 188 40 Q172 70 160 100Z" fill="#e63946"/>"##),
        _ => {}
    }
    if nh.is_none() && hp == 2 {
        f!(r##"<circle cx="128" cy="46" r="12" fill="#fff"/>"##);
    }
    if nh.is_none() && hp == 5 {
        f!(r##"<circle cx="128" cy="40" r="10" fill="#fff"/>"##);
    }
    if acc & FLOWER != 0 {
        let p = PETALS[ci % PETALS.len()];
        // a petal the colour of the hat would vanish: take the next one
        let p = if p == hat { PETALS[(ci + 1) % PETALS.len()] } else { p };
        f!(r#"<circle cx="96" cy="86" r="5" fill="{p}"/><circle cx="103" cy="92" r="5" fill="{p}"/><circle cx="96" cy="98" r="5" fill="{p}"/><circle cx="89" cy="92" r="5" fill="{p}"/><circle cx="96" cy="92" r="3.5" fill="{}"/>"#, BANDS[0]);
    }
    f!("</svg>");
    (b, acc)
}

/// Gnome avatar as a straight-alpha `side`×`side` image (the SVG viewBox is 256×256).
pub fn render_gnome(seed: &str, female: bool, side: u32) -> Result<image::RgbaImage, String> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_str(&gnome_svg(seed, female), &usvg::Options::default(), &usvg::Resolvers::default()).map_err(|e| e.to_string())?;
    let mut pm = tiny_skia::Pixmap::new(side, side).ok_or("empty size")?;
    let k = side as f32 / tree.size().width();
    resvg::render(&tree, tiny_skia::Transform::from_scale(k, k), &mut pm.as_mut());
    let raw = pm.pixels().iter().flat_map(|p| { let c = p.demultiply(); [c.red(), c.green(), c.blue(), c.alpha()] }).collect();
    image::RgbaImage::from_raw(side, side, raw).ok_or_else(|| "bad buffer".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_non_empty_square() {
        for (seed, female) in [("alice", false), ("bob", true)] {
            let img = render_gnome(seed, female, 512).unwrap();
            assert_eq!(img.dimensions(), (512, 512));
            assert!(img.pixels().any(|p| p.0[3] == 255) && img.pixels().map(|p| p.0).collect::<std::collections::HashSet<_>>().len() > 5);
        }
    }

    #[test]
    fn every_new_hat_is_drawn_by_some_seed_and_renders() {
        let mut seen = [false; NEW_HAT_PATHS.len()];
        for i in 0..400 {
            let svg = gnome_svg(&format!("seed-{i}"), i % 2 == 0);
            if let Some(n) = NEW_HAT_PATHS.iter().position(|p| svg.contains(p)) {
                seen[n] = true;
            }
            assert!(render_gnome(&format!("seed-{i}"), i % 2 == 0, 64).is_ok());
        }
        assert!(seen.iter().all(|&x| x), "{seen:?}");
    }

    #[test]
    fn deterministic_and_well_formed() {
        for female in [false, true] {
            let s = gnome_svg("alice", female);
            assert_eq!(s, gnome_svg("alice", female));
            assert!(s.starts_with("<svg ") && s.ends_with("</svg>"));
        }
        assert_ne!(gnome_svg("alice", false), gnome_svg("alice", true));
    }

    #[test]
    fn accessories_are_optional_and_each_one_is_reachable() {
        let (mut seen, mut any) = (0u8, 0);
        for i in 0..600 {
            let a = accessories(&format!("acc-{i}"), i % 2 == 0);
            seen |= a;
            any += (a != 0) as u32;
            assert!(render_gnome(&format!("acc-{i}"), i % 2 == 0, 64).is_ok());
        }
        assert_eq!(seen, 63);
        assert!((100..400).contains(&any), "{any}/600 gnomes have an accessory");
    }

    #[test]
    fn every_new_hairstyle_is_reachable_and_only_for_females() {
        let used: std::collections::HashSet<_> = (0..500).filter_map(|i| {
            let s = format!("s{i}");
            assert!(!gnome_svg(&s, false).contains(NEW_HAIR[0].0));
            (0..NEW_HAIR.len()).find(|&n| gnome_svg(&s, true).contains(NEW_HAIR[n].0))
        }).collect();
        assert_eq!(used.len(), NEW_HAIR.len());
    }

    #[test]
    fn eye_patch_never_wears_glasses() {
        let (patch, frame) = (r##"r="13" fill="#222""##, r##"stroke-width="4"/><path d="M12"##);
        let mut patches = 0;
        for (i, female) in (0..2000).flat_map(|i| [(i, false), (i, true)]) {
            let svg = gnome_svg(&format!("grid-{i}"), female);
            patches += svg.contains(patch) as u32;
            assert!(!(svg.contains(patch) && svg.contains(frame)), "grid-{i} female={female}: glasses over the eye patch");
        }
        assert!(patches > 100 && gnome_svg("grid-18", false).contains(patch), "{patches} patches: the pattern no longer matches");
        assert!((0..50).any(|i| gnome_svg(&format!("grid-{i}"), false).contains(frame)), "no glasses at all: the pattern no longer matches");
    }

    #[test]
    fn every_new_beard_is_reachable() {
        let used: std::collections::HashSet<_> = (0..500).filter_map(|i| {
            let s = format!("s{i}");
            let svg = gnome_svg(&s, false);
            (10..BEARD_PATHS.len()).find(|&b| svg.contains(BEARD_PATHS[b]))
        }).collect();
        assert_eq!(used.len(), BEARD_PATHS.len() - 10);
    }
}
