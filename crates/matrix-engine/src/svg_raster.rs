//! Untrusted SVG bytes to a straight-alpha RGBA image. Pure and synchronous (no I/O): call it from a worker, not the UI thread.
//! No image hrefs (external, local or data:), no text/fonts (resvg is built without them), bounded input, element count and raster side.
use resvg::{tiny_skia, usvg};
use std::collections::HashMap;
use usvg::roxmltree::{self, Node};

pub const MAX_INPUT_BYTES: usize = 5 * 1024 * 1024;
/// Elements after expanding every `use` and every `url(#id)` link (an SVG "bomb" reaches billions from a few KB).
pub const MAX_NODES: u64 = 20_000;
/// Element nesting, measured on the parsed tree (no second reading of the text) before usvg walks it recursively.
const MAX_DEPTH: u32 = 48;
/// Stack of the thread that parses and converts: roxmltree recurses per nesting level (about 5 KB a level in a debug build, 20 000 levels at most), usvg per level and link hop. Reserved, not committed.
const STACK_BYTES: usize = 192 << 20;
/// Recursion of `expanded` (nesting plus reference hops); a chain of masks or uses this long is refused.
const MAX_LINK_DEPTH: u32 = 96;
/// Isolated layers, masks, clips and filter images alive at once.
const MAX_LAYERS: u32 = 12;
/// Bytes of those pixmaps alive at once (resvg sizes each by its box clipped to -2w..3w, up to 25 canvases).
const MAX_LIVE_BYTES: f64 = 192.0 * 1048576.0;
/// Ids named in a style sheet times elements (each pair is one link followed).
const MAX_STYLE_LINKS: usize = 4_000_000;
/// Dashes in all strokes together (a dash costs about 100 ns; 0.0002 over a 100 long line is 250 000 of them).
const MAX_DASHES: f64 = 4e6;
/// Painted pixels (bounding boxes clipped to the canvas, summed over every shape, layer and filter pass): about 1-2 s of raster.
const PIXEL_BUDGET: f64 = 5e8;
/// A filter region or pattern tile larger than this many canvases is refused (one buffer of it is allocated).
const MAX_REGION_CANVASES: f32 = 2.25;
pub const BUBBLE_SIDE: u32 = 512;
pub const VIEWER_SIDE: u32 = 2048;
const MAX_SIDE: u32 = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SvgError {
    Invalid,
    InputTooLarge,
    TooManyNodes,
    RasterTooLarge,
    /// Nesting, a filter, a pattern or a layer stack that would take too long or too much memory.
    TooExpensive,
}

impl std::fmt::Display for SvgError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Self::Invalid => "invalid SVG",
            Self::InputTooLarge => "SVG too large",
            Self::TooManyNodes => "SVG too complex",
            Self::RasterTooLarge => "raster side out of range",
            Self::TooExpensive => "SVG too expensive",
        })
    }
}

impl std::error::Error for SvgError {}

fn options() -> usvg::Options<'static> {
    let mut o = usvg::Options::default(); // resources_dir stays None
    o.image_href_resolver = usvg::ImageHrefResolver { resolve_data: Box::new(|_, _, _| None), resolve_string: Box::new(|_, _| None) };
    o
}

/// Whitespace svgtypes skips before `#` (a character reference such as `&#9;` survives XML normalisation).
const WS: [char; 4] = [' ', '\t', '\n', '\r'];

/// Ids of the elements a node points to: `href` and every `url(#id)` in any attribute (fill, mask, filter, style...).
fn links<'a>(n: Node<'a, '_>) -> Vec<&'a str> {
    n.attributes().flat_map(|a| url_ids(a.value()).into_iter().chain((a.name() == "href").then(|| a.value().trim_start_matches(WS).strip_prefix('#')?.split(WS).next()).flatten())).collect()
}

fn url_ids(v: &str) -> Vec<&str> {
    v.split("url(").skip(1).filter_map(|s| s.trim_start_matches(|c| WS.contains(&c) || c == '\'' || c == '"').strip_prefix('#')?.split(|c| WS.contains(&c) || c == ')' || c == '\'' || c == '"').next()).collect()
}

/// Every `#name` in the style sheets. A sheet links elements by selector, which is not followed: each of these counts as a link of every element.
fn style_ids<'a>(xml: &'a roxmltree::Document<'a>) -> Vec<&'a str> {
    xml.descendants().filter(|n| n.has_tag_name("style")).flat_map(|s| s.descendants().filter_map(|d| d.text())).flat_map(|t| t.split('#').skip(1).filter_map(|r| r.split(|c: char| !(c.is_alphanumeric() || "-_.:".contains(c))).next()).filter(|i| !i.is_empty())).collect()
}

/// Rough vertex count of a shape: every vertex takes at least two bytes of its `d` or `points`.
fn vertices(n: Node) -> u64 {
    ["d", "points"].iter().filter_map(|a| n.attribute(*a)).map(|v| v.len() as u64 / 2).sum()
}

/// Element count once every link is expanded, saturating; links to an element being visited (cycles) count as nothing.
/// A shape with a marker counts the marker once per vertex.
fn expanded<'a>(n: Node<'a, '_>, ids: &HashMap<&'a str, Node<'a, '_>>, extra: &[&'a str], memo: &mut HashMap<&'a str, u64>, open: &mut Vec<&'a str>, depth: u32) -> u64 {
    if depth > MAX_LINK_DEPTH {
        return u64::MAX;
    }
    let id = n.attribute("id");
    if let Some(v) = id.and_then(|i| memo.get(i)) {
        return *v;
    }
    open.extend(id);
    let mut sum = 1u64;
    for c in n.children().filter(Node::is_element) {
        sum = sum.saturating_add(expanded(c, ids, extra, memo, open, depth + 1));
    }
    let verts = vertices(n).max(1);
    for h in links(n).into_iter().chain(extra.iter().copied()) {
        if let Some(t) = ids.get(h).filter(|_| !open.contains(&h)) {
            let mult = if t.has_tag_name("marker") { verts } else { 1 };
            sum = sum.saturating_add(mult.saturating_mul(expanded(*t, ids, extra, memo, open, depth + 1)));
        }
    }
    if let Some(i) = id {
        open.pop();
        memo.insert(i, sum);
    }
    sum
}

/// Element nesting of the parsed tree, without recursion (parents come before children in document order).
fn depth_ok(xml: &roxmltree::Document) -> bool {
    let mut depth = vec![0u32; xml.descendants().count()];
    xml.descendants().all(|n| {
        let d = n.parent().map_or(0, |p| depth[p.id().get_usize()] + 1);
        depth[n.id().get_usize()] = d;
        d <= MAX_DEPTH
    })
}

/// What the raster will cost, from the converted tree (units: canvas units squared; times `k2` they are pixels).
struct Cost {
    units: f64,
    canvas: f32,
    w: f32,
    h: f32,
    k2: f64,
    dashes: f64,
}

type Box4 = (f32, f32, f32, f32);

macro_rules! bx {
    ($r:expr) => {{
        let r = $r;
        (r.left(), r.top(), r.right(), r.bottom())
    }};
}

/// Length of the control polygon of a path (never shorter than the path itself).
fn polyline_len(p: &usvg::tiny_skia_path::Path) -> f64 {
    use usvg::tiny_skia_path::PathSegment as S;
    let d = |a: usvg::tiny_skia_path::Point, b: usvg::tiny_skia_path::Point| f64::from(a.x - b.x).hypot(f64::from(a.y - b.y));
    let (mut last, mut len) = (usvg::tiny_skia_path::Point::zero(), 0.0);
    for s in p.segments() {
        let pts: &[_] = match &s {
            S::MoveTo(a) | S::LineTo(a) => &[*a][..],
            S::QuadTo(a, b) => &[*a, *b],
            S::CubicTo(a, b, c) => &[*a, *b, *c],
            S::Close => &[],
        };
        for q in pts {
            len += if matches!(s, S::MoveTo(_)) { 0.0 } else { d(last, *q) };
            last = *q;
        }
    }
    len
}

impl Cost {
    /// Area of a box in canvas units²: inside the canvas, or (`wide`) inside -2w..3w, the part resvg allocates for a layer or a filter.
    fn area(&self, (l, t, r, b): Box4, wide: bool) -> f64 {
        let (x0, y0, x1, y1) = if wide { (-2.0 * self.w, -2.0 * self.h, 3.0 * self.w, 3.0 * self.h) } else { (0.0, 0.0, self.w, self.h) };
        f64::from((r.min(x1) - l.max(x0)).max(0.0)) * f64::from((b.min(y1) - t.max(y0)).max(0.0))
    }

    fn add(&mut self, r: Box4, passes: f64, wide: bool) {
        self.units += self.area(r, wide) * passes;
    }

    /// Bytes of the pixmap resvg allocates for a layer with this box.
    fn bytes(&self, r: Box4) -> f64 {
        self.area(r, true) * self.k2 * 4.0
    }

    /// `live`: bytes of the pixmaps alive around this group.
    fn walk(&mut self, g: &usvg::Group, layers: u32, live: f64, in_pattern: bool) -> Result<(), SvgError> {
        use usvg::{Node as N, filter::Kind, Paint};
        if layers > MAX_LAYERS || live > MAX_LIVE_BYTES {
            return Err(SvgError::TooExpensive);
        }
        let layers = layers + u32::from(g.should_isolate());
        let (mut live, mut own) = (live, 0.0);
        if g.should_isolate() {
            let r = bx!(g.abs_layer_bounding_box());
            own = self.bytes(r);
            live += own;
            self.add(r, 1.0, true);
            if live > MAX_LIVE_BYTES {
                return Err(SvgError::TooExpensive);
            }
        }
        for f in g.filters() {
            let r = f.rect().transform(g.abs_transform()).ok_or(SvgError::TooExpensive)?;
            if r.width() * r.height() > self.canvas * MAX_REGION_CANVASES {
                return Err(SvgError::TooExpensive);
            }
            // a blur takes about three times what a flood or an offset does
            let weight: f64 = f.primitives().iter().map(|p| if matches!(p.kind(), Kind::GaussianBlur(_) | Kind::DropShadow(_)) { 24.0 } else { 8.0 }).sum();
            self.add(bx!(r), weight, true);
            let buffers = live + 2.0 * self.bytes(bx!(r)); // source and result next to the layer
            for p in f.primitives() {
                match p.kind() {
                    Kind::Morphology(_) | Kind::Turbulence(_) | Kind::ConvolveMatrix(_) => return Err(SvgError::TooExpensive),
                    Kind::Image(i) => self.walk(i.root(), layers + 1, buffers, in_pattern)?,
                    _ => {}
                }
            }
            if buffers > MAX_LIVE_BYTES {
                return Err(SvgError::TooExpensive);
            }
        }
        // each link of a mask or clip chain holds a pixmap of the masked layer while the next one is drawn
        let (mut mask, mut lm) = (g.mask(), live);
        for n in 0..MAX_LAYERS {
            let Some(m) = mask else { break };
            let r = m.rect().transform(g.abs_transform()).ok_or(SvgError::TooExpensive)?;
            self.add(bx!(r), 2.0, true);
            lm += own.max(self.bytes(bx!(r)));
            self.walk(m.root(), layers + n + 1, lm, in_pattern)?;
            mask = m.mask();
        }
        let (mut clip, mut lc) = (g.clip_path(), live);
        for n in 0..MAX_LAYERS {
            let Some(c) = clip else { break };
            lc += own;
            self.walk(c.root(), layers + n + 1, lc, in_pattern)?;
            clip = c.clip_path();
        }
        if mask.is_some() || clip.is_some() {
            return Err(SvgError::TooExpensive);
        }
        for n in g.children() {
            match n {
                N::Group(c) => self.walk(c, layers, live, in_pattern)?,
                N::Path(p) if p.is_visible() => {
                    self.add(bx!(p.abs_stroke_bounding_box()), 1.0, layers > 0);
                    if let Some(d) = p.stroke().and_then(|s| s.dasharray()) {
                        // dashes in user space: the whole path is cut before anything is clipped to the canvas
                        self.dashes += polyline_len(p.data()) / f64::from(d.iter().sum::<f32>()) * (d.len() / 2).max(1) as f64;
                        if !(self.dashes <= MAX_DASHES) {
                            return Err(SvgError::TooExpensive);
                        }
                    }
                    let (sx, sy) = p.abs_transform().get_scale();
                    for paint in p.fill().map(|f| f.paint()).into_iter().chain(p.stroke().map(|s| s.paint())) {
                        if let Paint::Pattern(pt) = paint {
                            let t = pt.rect();
                            let tile = t.width() * sx * t.height() * sy;
                            if in_pattern || tile > self.canvas * MAX_REGION_CANVASES {
                                return Err(SvgError::TooExpensive);
                            }
                            self.units += f64::from(tile);
                            self.walk(pt.root(), layers + 1, live + f64::from(tile) * self.k2 * 4.0, true)?;
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// Style sheets are not walked link by link: a marker or a pattern reached from one is refused.
fn style_ok<'a>(xml: &roxmltree::Document<'a>, ids: &HashMap<&str, Node>) -> bool {
    xml.descendants().filter(|n| n.has_tag_name("style")).all(|s| {
        let css: String = s.descendants().filter_map(|d| d.text()).collect();
        !css.contains("marker") && url_ids(&css).iter().all(|i| ids.get(i).is_none_or(|t| !t.has_tag_name("pattern")))
    })
}

/// Rasterises so the longer side is `max_side` px (1..=4096), keeping the aspect ratio; a drawing too heavy for it comes out smaller (down to the bubble size).
pub fn render_svg(bytes: &[u8], max_side: u32) -> Result<image::RgbaImage, SvgError> {
    if !(1..=MAX_SIDE).contains(&max_side) {
        return Err(SvgError::RasterTooLarge);
    }
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(SvgError::InputTooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| SvgError::Invalid)?; // no from_data: it would gunzip without a bound
    // Parsing and conversion recurse; whatever the caller's stack, they run on one sized for the node limit.
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(STACK_BYTES)
            .spawn_scoped(s, || render(text, max_side))
            .map_err(|_| SvgError::TooExpensive)?
            .join()
            .unwrap_or(Err(SvgError::Invalid))
    })
}

fn render(text: &str, max_side: u32) -> Result<image::RgbaImage, SvgError> {
    let xml = roxmltree::Document::parse_with_options(text, roxmltree::ParsingOptions { allow_dtd: true, nodes_limit: MAX_NODES as u32, ..Default::default() })
        .map_err(|e| if e == roxmltree::Error::NodesLimitReached { SvgError::TooManyNodes } else { SvgError::Invalid })?;
    if !depth_ok(&xml) {
        return Err(SvgError::TooExpensive);
    }
    let mut ids = HashMap::new();
    for n in xml.descendants().filter(Node::is_element) {
        // usvg keeps the first of two equal ids, a map the last: a copy would hide what is counted
        if let Some(i) = n.attribute("id").filter(|i| !i.is_empty()) {
            if ids.insert(i, n).is_some() {
                return Err(SvgError::Invalid);
            }
        }
    }
    let mut cited = style_ids(&xml);
    cited.retain(|i| ids.contains_key(i));
    cited.sort_unstable();
    cited.dedup();
    // every element links every cited id: the walk below would cost elements x ids
    if cited.len() * xml.descendants().count() > MAX_STYLE_LINKS {
        return Err(SvgError::TooManyNodes);
    }
    if expanded(xml.root_element(), &ids, &cited, &mut HashMap::new(), &mut Vec::new(), 0) > MAX_NODES {
        return Err(SvgError::TooManyNodes);
    }
    if !style_ok(&xml, &ids) {
        return Err(SvgError::TooExpensive);
    }
    let tree = usvg::Tree::from_xmltree(&xml, &options()).map_err(|_| SvgError::Invalid)?;
    let (w, h) = (tree.size().width(), tree.size().height());
    let (floor, mut side) = (max_side.min(BUBBLE_SIDE), max_side);
    loop {
        let k = f64::from(side) / f64::from(w.max(h));
        let mut cost = Cost { units: 0.0, canvas: w * h, w, h, k2: k * k, dashes: 0.0 };
        match cost.walk(tree.root(), 0, 0.0, false).and_then(|()| if cost.units * cost.k2 > PIXEL_BUDGET { Err(SvgError::TooExpensive) } else { Ok(()) }) {
            Ok(()) => break,
            Err(_) if side / 2 >= floor => side /= 2,
            Err(e) => return Err(e),
        }
    }
    let k = side as f32 / w.max(h);
    let dim = |v: f32| ((v * k).round() as u32).clamp(1, side);
    let mut pm = tiny_skia::Pixmap::new(dim(w), dim(h)).ok_or(SvgError::Invalid)?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(pm.width() as f32 / w, pm.height() as f32 / h), &mut pm.as_mut());
    to_rgba(&pm).ok_or(SvgError::Invalid)
}

pub fn to_rgba(pm: &tiny_skia::Pixmap) -> Option<image::RgbaImage> {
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

    // The review attacks, each on a 2 MiB thread (the stack of a tokio blocking thread). Memory ceiling checked in release by the probe run: 1.5 GB.
    const NS: &str = r#"xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink""#;

    fn doc(body: &str) -> String {
        format!(r#"<svg {NS} width="100" height="100">{body}</svg>"#)
    }

    fn filter(prim: &str) -> String {
        doc(&format!(r##"<defs><filter id="f" x="0" y="0" width="1" height="1">{prim}</filter></defs><rect width="100" height="100" fill="#f00" filter="url(#f)"/>"##))
    }

    fn attack(svg: String, side: u32) -> Result<(), SvgError> {
        let t = Instant::now();
        let r = std::thread::Builder::new().stack_size(2 << 20).spawn(move || render_svg(svg.as_bytes(), side).map(|_| ())).unwrap().join().unwrap();
        assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
        r
    }

    #[test]
    fn b1_deep_nesting_is_refused_before_the_parser() {
        let deep = |k: usize| doc(&format!("{}<rect width='1' height='1'/>{}", "<g>".repeat(k), "</g>".repeat(k)));
        assert!(matches!(attack(deep(45_000), 512), Err(SvgError::TooExpensive | SvgError::TooManyNodes)));
        assert_eq!(attack(deep(19_000), 512), Err(SvgError::TooExpensive)); // under the node limit: the parser itself recurses 19 000 levels
        assert_eq!(attack(deep(MAX_DEPTH as usize + 1), 512), Err(SvgError::TooExpensive));
        assert!(attack(deep(MAX_DEPTH as usize - 2), 512).is_ok());
        // comments, CDATA and quoted `>` do not count as nesting
        let hidden = doc(&format!("<!--{}--><g a='>'/><![CDATA[{}]]>", "<g>".repeat(100), "<g>".repeat(100)));
        assert!(attack(hidden, 64).is_ok());
    }

    #[test]
    fn b2_use_chains_are_refused() {
        let chain = |k: usize| {
            let uses: String = (1..=k).rev().map(|i| format!(r##"<use id="l{i}" xlink:href="#l{}"/>"##, i - 1)).collect();
            doc(&format!(r##"<defs>{uses}<rect id="l0" width="1" height="1"/></defs>"##))
        };
        assert_eq!(attack(chain(45_000), 512), Err(SvgError::TooManyNodes));
        assert_eq!(attack(chain(19_000), 512), Err(SvgError::TooManyNodes)); // under the node limit: the hop limit answers
        assert!(attack(chain(10), 512).is_ok());
    }

    #[test]
    fn b3_filter_regions_beyond_the_canvas_are_refused() {
        for r in [20_000, 2_000] {
            let svg = doc(&format!(r##"<defs><filter id="f" filterUnits="userSpaceOnUse" x="-{r}" y="-{r}" width="{}" height="{}"><feFlood flood-color="#00f"/></filter></defs><rect width="100" height="100" filter="url(#f)"/>"##, 2 * r, 2 * r));
            assert_eq!(attack(svg.clone(), 512), Err(SvgError::TooExpensive));
            assert_eq!(attack(svg, 2048), Err(SvgError::TooExpensive));
        }
    }

    #[test]
    fn b4_unlimitable_costs_are_refused_before_the_raster() {
        for prim in [r#"<feMorphology operator="dilate" radius="20"/>"#, r#"<feTurbulence baseFrequency="0.05" numOctaves="100000"/>"#, &format!(r#"<feConvolveMatrix order="60" kernelMatrix="{}"/>"#, "1 ".repeat(3600))] {
            assert_eq!(attack(filter(prim), 512), Err(SvgError::TooExpensive), "{prim:.40}");
        }
        // 5 levels of patterns, 10 uses each (attribute fills)
        let mut s = String::from(r##"<pattern id="p0" width="1" height="1" patternUnits="userSpaceOnUse"><rect width="1" height="1" fill="#f00"/></pattern>"##);
        for i in 1..=5 {
            s += &*format!(r##"<pattern id="p{i}" width="50" height="50" patternUnits="userSpaceOnUse">{}</pattern>"##, format!(r##"<rect width="50" height="50" fill="url(#p{})"/>"##, i - 1).repeat(10));
        }
        assert!(attack(doc(&format!(r##"<defs>{s}</defs><rect width="100" height="100" fill="url(#p5)"/>"##)), 512).is_err());
        // a pattern inside a pattern, one level, and the same hidden in a style sheet
        let two = r##"<defs><pattern id="a" width="5" height="5" patternUnits="userSpaceOnUse"><rect width="5" height="5" fill="#f00"/></pattern><pattern id="b" width="50" height="50" patternUnits="userSpaceOnUse"><rect width="50" height="50" fill="url('#a')"/></pattern></defs><rect width="100" height="100" fill="url(#b)"/>"##;
        assert_eq!(attack(doc(two), 512), Err(SvgError::TooExpensive));
        let css = r##"<style>.c{fill:url(#a)}</style><defs><pattern id="a" width="5" height="5" patternUnits="userSpaceOnUse"><rect width="5" height="5"/></pattern></defs><rect class="c" width="100" height="100"/>"##;
        assert_eq!(attack(doc(css), 512), Err(SvgError::TooExpensive));
        // full-canvas shapes: the node limit, and the pixel budget at both sizes
        assert_eq!(attack(doc(&r##"<rect width="100" height="100" fill="#f00" fill-opacity=".5"/>"##.repeat(49_900)), 512), Err(SvgError::TooManyNodes));
        let rects = |k| doc(&r##"<rect width="100" height="100" fill="#f00" fill-opacity=".5"/>"##.repeat(k));
        assert_eq!(attack(rects(19_000), 512), Err(SvgError::TooExpensive));
        assert_eq!(attack(rects(2_000), 2048), Err(SvgError::TooExpensive));
        assert_eq!(attack(rects(19_000), 2048), Err(SvgError::TooExpensive));
    }

    #[test]
    fn b5_markers_and_mask_chains_are_refused() {
        let marker = doc(&format!(r##"<defs><marker id="m" markerWidth="2" markerHeight="2">{}</marker></defs><path d="M0 0{}" stroke="#000" fill="none" marker-mid="url(#m)"/>"##, "<rect width='1' height='1'/>".repeat(100), "l1 1".repeat(100_000)));
        assert_eq!(attack(marker, 512), Err(SvgError::TooManyNodes));
        let chain = |k: usize| {
            let mut s = String::from(r##"<mask id="k0"><rect width="100" height="100" fill="#fff"/></mask>"##);
            for i in 1..=k {
                s += &*format!(r##"<mask id="k{i}"><rect width="100" height="100" fill="#fff" mask="url(#k{})"/></mask>"##, i - 1);
            }
            doc(&format!(r##"<defs>{s}</defs><rect width="100" height="100" fill="#f00" mask="url(#k{k})"/>"##))
        };
        assert_eq!(attack(chain(300), 512), Err(SvgError::TooManyNodes));
        assert_eq!(attack(chain(20), 2048), Err(SvgError::TooExpensive));
        assert!(attack(chain(2), 512).is_ok());
    }

    fn nest(k: usize) -> String {
        format!("{}<rect width='1' height='1'/>{}", "<g>".repeat(k), "</g>".repeat(k))
    }

    #[test]
    fn b6_nesting_the_dtd_scan_could_not_see_is_measured_on_the_tree() {
        for decl in ["<!ELEMENT a '>", "<!ELEMENT a [>"] {
            let svg = format!(r#"<!DOCTYPE svg [{decl}]><svg {NS} width="100" height="100">{}</svg>"#, nest(4000));
            assert_eq!(attack(svg, 512), Err(SvgError::TooExpensive), "{decl}");
        }
        for k in [4000, 19_000, 45_000] {
            let svg = format!(r#"<!DOCTYPE svg [<!ENTITY e "{}">]><svg {NS} width="100" height="100">&e;</svg>"#, nest(k));
            assert!(attack(svg, 512).is_err(), "{k}");
        }
    }

    /// Mask i holds `m` rects, each drawn through mask i-1; linked by `mode`: attribute, tab inside `url()`, or a style sheet.
    fn maskfan(k: usize, m: usize, mode: &str) -> String {
        let link = |i: usize| match mode {
            "css" => format!(r#"class="c{i}""#),
            "tab" => format!(r#"mask="url(&#9;#k{i})""#),
            _ => format!(r#"mask="url(#k{i})""#),
        };
        let css = if mode == "css" { format!("<style>{}</style>", (0..=k).map(|i| format!(".c{i}{{mask:url(#k{i})}}")).collect::<String>()) } else { String::new() };
        let mut s = String::from(r##"<mask id="k0"><rect width="100" height="100" fill="#fff"/></mask>"##);
        for i in 1..=k {
            s += &*format!(r##"<mask id="k{i}">{}</mask>"##, format!(r##"<rect width="100" height="100" fill="#fff" {}/>"##, link(i - 1)).repeat(m));
        }
        doc(&format!(r##"{css}<defs>{s}</defs><rect width="100" height="100" fill="#f00" {}/>"##, link(k)))
    }

    #[test]
    fn b7_a_mask_chain_linked_by_a_style_sheet_is_refused() {
        for k in [1000, 9000] {
            let css: String = (0..=k).map(|i| format!(".c{i}{{mask:url(#k{i})}}")).collect();
            let mut s = String::from(r##"<mask id="k0"><rect width="100" height="100" fill="#fff"/></mask>"##);
            for i in 1..=k {
                s += &*format!(r##"<mask id="k{i}"><rect width="100" height="100" fill="#fff" class="c{}"/></mask>"##, i - 1);
            }
            let svg = doc(&format!(r##"<style>{css}</style><defs>{s}</defs><rect width="100" height="100" fill="#f00" class="c{k}"/>"##));
            let t = Instant::now();
            assert!(attack(svg, 512).is_err());
            assert!(t.elapsed() < Duration::from_secs(2), "{k}: {:?}", t.elapsed());
        }
        // one mask reached by a rule is normal
        let one = doc(r##"<style>.c{mask:url(#k)}</style><mask id="k"><rect width="100" height="100" fill="#fff"/></mask><rect class="c" width="100" height="100"/>"##);
        assert!(attack(one, 512).is_ok());
    }

    #[test]
    fn b8_links_are_read_like_the_engine_reads_them() {
        for mode in ["attr", "tab", "css"] {
            assert!(attack(maskfan(8, 10, mode), 512).is_err(), "maskfan {mode}");
            assert!(attack(maskfan(7, 10, mode), 512).is_err(), "maskfan 7 {mode}");
        }
        // marker reached through url(<tab>#m), 100 children x 100 000 vertices
        let marker = doc(&format!(r##"<defs><marker id="m" markerWidth="2" markerHeight="2">{}</marker></defs><path d="M0 0{}" stroke="#000" fill="none" marker-mid="url(&#9;#m)"/>"##, "<rect width='1' height='1'/>".repeat(100), "l1 1".repeat(100_000)));
        assert!(attack(marker, 512).is_err());
        // use bomb with a space before `#`, and with a second element per id
        let bomb = |sp: &str, decoys: bool| {
            let mut defs = String::from(r##"<rect id="l0" width="1" height="1"/>"##);
            for i in 1..=10 {
                defs += &*format!(r##"<g id="l{i}">{}</g>"##, format!(r##"<use xlink:href="{sp}#l{}"/>"##, i - 1).repeat(10));
            }
            if decoys {
                defs += &*(0..=10).map(|i| format!(r##"<rect id="l{i}" width="1" height="1"/>"##)).collect::<String>();
            }
            doc(&format!(r##"<defs>{defs}</defs><use xlink:href="{sp}#l10"/>"##))
        };
        assert!(attack(bomb(" ", false), 512).is_err());
        assert!(attack(bomb("&#9;", false), 512).is_err());
        assert_eq!(attack(bomb("", true), 512), Err(SvgError::Invalid));
    }

    #[test]
    fn b9_layers_are_counted_in_bytes_over_the_area_resvg_allocates() {
        let one = doc(r##"<g opacity=".9"><rect x="-200" y="-200" width="500" height="500" fill="#f00"/></g>"##);
        // 25 canvases at 2048 are 400 MB: the viewer gets a smaller picture instead
        let img = render_svg(one.as_bytes(), VIEWER_SIDE).unwrap();
        assert!(img.width() <= 1024, "{}", img.width());
        assert!(render_svg(one.as_bytes(), BUBBLE_SIDE).unwrap().width() == 512);
        let twelve = doc(&format!(r##"{}{}"##, (0..12).map(|i| format!(r##"<g opacity=".9" transform="translate({i} 0)"><rect x="-200" y="-200" width="500" height="500" fill="#f00"/>"##)).collect::<String>(), "</g>".repeat(12)));
        assert_eq!(attack(twelve.clone(), 2048), Err(SvgError::TooExpensive));
        assert_eq!(attack(twelve, 512), Err(SvgError::TooExpensive));
    }

    #[test]
    fn b10_dashes_and_work_outside_the_canvas_are_counted() {
        let dash = |d: &str, n: usize| doc(&format!(r##"<path d="{d}" stroke="#000" stroke-width="0.01" stroke-dasharray="0.0002"/>"##).repeat(n));
        assert_eq!(attack(dash("M0 50L100 50", 1000), 512), Err(SvgError::TooExpensive));
        assert!(attack(dash("M0 50L100 50", 19_000), 512).is_err());
        assert!(attack(dash("M-300 -300L-200 -200", 19_000), 512).is_err());
        let off = |n: usize| doc(&format!(r##"<defs><filter id="f" x="0" y="0" width="1" height="1"><feGaussianBlur stdDeviation="3"/></filter></defs>{}"##, r##"<rect x="-150" y="-150" width="150" height="150" fill="#f00" filter="url(#f)"/>"##.repeat(n)));
        for n in [300, 1000, 19_000] {
            assert!(attack(off(n), 512).is_err(), "{n}");
        }
        let groups = doc(&r##"<g opacity=".5"><rect x="-200" y="-200" width="200" height="200" fill="#f00"/></g>"##.repeat(9900));
        assert!(attack(groups, 512).is_err());
        // an ordinary dashed outline is fine
        assert!(attack(doc(r##"<rect width="90" height="90" x="5" y="5" fill="none" stroke="#000" stroke-dasharray="4 2"/>"##), 512).is_ok());
    }

    #[test]
    fn a_normal_logo_still_renders_at_both_sizes() {
        let logo = doc(r##"<defs>
            <linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#f00"/><stop offset="1" stop-color="#00f"/></linearGradient>
            <clipPath id="c"><circle cx="50" cy="50" r="40"/></clipPath>
            <mask id="m"><rect width="100" height="100" fill="#fff"/><circle cx="50" cy="50" r="10" fill="#000"/></mask>
            <filter id="f"><feGaussianBlur stdDeviation="1"/></filter></defs>
            <rect width="100" height="100" fill="url(#g)" clip-path="url(#c)" mask="url(#m)"/><circle cx="20" cy="20" r="5" fill="#0f0" filter="url(#f)"/>"##);
        for side in [BUBBLE_SIDE, VIEWER_SIDE] {
            let img = render_svg(logo.as_bytes(), side).unwrap();
            assert_eq!(img.dimensions(), (side, side));
            assert!(img.pixels().filter(|p| p.0[3] != 0).count() > (side * side / 4) as usize);
        }
    }
}
