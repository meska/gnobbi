//! Untrusted SVG bytes to a straight-alpha RGBA image. Pure and synchronous (no I/O): call it from a worker, not the UI thread.
//! No image hrefs (external, local or data:), no text/fonts (resvg is built without them), bounded input, element count and raster side.
use resvg::{tiny_skia, usvg};
use std::collections::HashMap;
use usvg::roxmltree::{self, Node};

pub const MAX_INPUT_BYTES: usize = 5 * 1024 * 1024;
/// Elements after expanding every `use` (an SVG "bomb" reaches billions from a few KB).
pub const MAX_NODES: u64 = 50_000;
pub const BUBBLE_SIDE: u32 = 512;
pub const VIEWER_SIDE: u32 = 2048;
const MAX_SIDE: u32 = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SvgError {
    Invalid,
    InputTooLarge,
    TooManyNodes,
    RasterTooLarge,
}

impl std::fmt::Display for SvgError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Self::Invalid => "invalid SVG",
            Self::InputTooLarge => "SVG too large",
            Self::TooManyNodes => "SVG too complex",
            Self::RasterTooLarge => "raster side out of range",
        })
    }
}

impl std::error::Error for SvgError {}

fn options() -> usvg::Options<'static> {
    let mut o = usvg::Options::default(); // resources_dir stays None
    o.image_href_resolver = usvg::ImageHrefResolver { resolve_data: Box::new(|_, _, _| None), resolve_string: Box::new(|_, _| None) };
    o
}

fn href<'a>(n: Node<'a, '_>) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == "href").and_then(|a| a.value().strip_prefix('#'))
}

/// Element count once every `use` is expanded, saturating; links to an element being visited (cycles) count as nothing.
fn expanded<'a>(n: Node<'a, '_>, ids: &HashMap<&'a str, Node<'a, '_>>, memo: &mut HashMap<&'a str, u64>, open: &mut Vec<&'a str>) -> u64 {
    let id = n.attribute("id");
    if let Some(v) = id.and_then(|i| memo.get(i)) {
        return *v;
    }
    open.extend(id);
    let mut sum = 1u64;
    for c in n.children().filter(Node::is_element) {
        sum = sum.saturating_add(expanded(c, ids, memo, open));
    }
    if n.has_tag_name("use") {
        if let Some(t) = href(n).filter(|h| !open.contains(h)).and_then(|h| ids.get(h)) {
            sum = sum.saturating_add(expanded(*t, ids, memo, open));
        }
    }
    if let Some(i) = id {
        open.pop();
        memo.insert(i, sum);
    }
    sum
}

/// Rasterises so the longer side is `max_side` px (1..=4096), keeping the aspect ratio.
pub fn render_svg(bytes: &[u8], max_side: u32) -> Result<image::RgbaImage, SvgError> {
    if !(1..=MAX_SIDE).contains(&max_side) {
        return Err(SvgError::RasterTooLarge);
    }
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(SvgError::InputTooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| SvgError::Invalid)?; // no from_data: it would gunzip without a bound
    let xml = roxmltree::Document::parse_with_options(text, roxmltree::ParsingOptions { allow_dtd: true, nodes_limit: MAX_NODES as u32, ..Default::default() })
        .map_err(|e| if e == roxmltree::Error::NodesLimitReached { SvgError::TooManyNodes } else { SvgError::Invalid })?;
    let ids: HashMap<_, _> = xml.descendants().filter(Node::is_element).filter_map(|n| Some((n.attribute("id")?, n))).collect();
    if expanded(xml.root_element(), &ids, &mut HashMap::new(), &mut Vec::new()) > MAX_NODES {
        return Err(SvgError::TooManyNodes);
    }
    let tree = usvg::Tree::from_xmltree(&xml, &options()).map_err(|_| SvgError::Invalid)?;
    let (w, h) = (tree.size().width(), tree.size().height());
    let k = max_side as f32 / w.max(h);
    let dim = |v: f32| ((v * k).round() as u32).clamp(1, max_side);
    let mut pm = tiny_skia::Pixmap::new(dim(w), dim(h)).ok_or(SvgError::Invalid)?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(pm.width() as f32 / w, pm.height() as f32 / h), &mut pm.as_mut());
    to_rgba(&pm).ok_or(SvgError::Invalid)
}

pub(crate) fn to_rgba(pm: &tiny_skia::Pixmap) -> Option<image::RgbaImage> {
    let raw = pm.pixels().iter().flat_map(|p| { let c = p.demultiply(); [c.red(), c.green(), c.blue(), c.alpha()] }).collect();
    image::RgbaImage::from_raw(pm.width(), pm.height(), raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    const WIDE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><rect width="200" height="100" fill="#f00"/></svg>"##;

    #[test]
    fn simple_svg_has_expected_size_for_bubble_and_viewer() {
        let a = render_svg(WIDE.as_bytes(), BUBBLE_SIDE).unwrap();
        assert_eq!(a.dimensions(), (512, 256));
        assert_eq!(a.get_pixel(10, 10).0, [255, 0, 0, 255]);
        assert_eq!(render_svg(WIDE.as_bytes(), VIEWER_SIDE).unwrap().dimensions(), (2048, 1024));
    }

    #[test]
    fn image_hrefs_are_never_resolved() {
        let o = options();
        for h in ["https://example.invalid/a.png", "file:///etc/passwd", "/etc/passwd", "../x.svg"] {
            assert!((o.image_href_resolver.resolve_string)(h, &o).is_none());
        }
        assert!((o.image_href_resolver.resolve_data)("image/png", std::sync::Arc::new(vec![1, 2, 3]), &o).is_none());
        for h in ["https://example.invalid/a.png", "file:///etc/passwd"] {
            let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10"><image xlink:href="{h}" width="10" height="10"/></svg>"#);
            let img = render_svg(svg.as_bytes(), 64).unwrap();
            assert!(img.pixels().all(|p| p.0[3] == 0));
        }
    }

    #[test]
    fn over_the_limits_is_refused_quickly() {
        let t = Instant::now();
        let big = vec![b' '; MAX_INPUT_BYTES + 1];
        assert_eq!(render_svg(&big, 64).unwrap_err(), SvgError::InputTooLarge);
        assert_eq!(render_svg(WIDE.as_bytes(), 0).unwrap_err(), SvgError::RasterTooLarge);
        assert_eq!(render_svg(WIDE.as_bytes(), MAX_SIDE + 1).unwrap_err(), SvgError::RasterTooLarge);
        let flat = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">{}</svg>"#, "<g/>".repeat(MAX_NODES as usize + 1));
        assert_eq!(render_svg(flat.as_bytes(), 64).unwrap_err(), SvgError::TooManyNodes);
        // 10 levels x 10 uses = 10^10 elements from ~2 KB
        let mut bomb = String::from(r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10"><defs><rect id="l0" width="1" height="1"/>"##);
        for i in 1..=10 {
            bomb.push_str(&format!(r##"<g id="l{i}">{}</g>"##, format!(r##"<use xlink:href="#l{}"/>"##, i - 1).repeat(10)));
        }
        bomb += r##"</defs><use href="#l10"/></svg>"##;
        assert_eq!(render_svg(bomb.as_bytes(), 64).unwrap_err(), SvgError::TooManyNodes);
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn self_referencing_use_does_not_hang() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><g id="a"><use href="#a"/></g></svg>"##;
        let t = Instant::now();
        let _ = render_svg(svg.as_bytes(), 64);
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn malformed_input_is_an_error_not_a_panic() {
        for b in [&b""[..], b"<svg", b"not xml", b"\xff\xfe\x00", b"<svg xmlns='http://www.w3.org/2000/svg' width='0' height='0'/>", b"<!DOCTYPE svg [<!ENTITY a '&a;'>]><svg>&a;</svg>"] {
            assert!(render_svg(b, 64).is_err());
        }
    }
}
