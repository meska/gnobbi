//! Brightness policy shared by platform poster decoders.
pub(crate) const MIN_LIGHT: u64 = 32;

pub(crate) fn mean_light(rgba: &[u8]) -> Option<u64> {
    if rgba.is_empty() || rgba.len() % 4 != 0 { return None; }
    let pixels = rgba.chunks_exact(4);
    let count = pixels.len() as u64;
    Some(pixels.map(|p| (p[0] as u64 + p[1] as u64 + p[2] as u64) / 3).sum::<u64>() / count)
}
