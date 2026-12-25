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
/// Style rules (`{` in a sheet) times elements: usvg tries every rule on every element, about 15-30 ns a pair.
const MAX_STYLE_PAIRS: usize = 20_000_000;
/// Bytes of style sheets times elements (about 4 ns each: 2e8 is under a second); then per element `class` and `style` lengths, `=` between two `<`, and `xmlns` in the file.
const MAX_SHEET_WORK: usize = 200_000_000;
const MAX_CLASS_BYTES: usize = 256;
const MAX_STYLE_ATTR_BYTES: usize = 4096;
const MAX_ATTRS_PER_TAG: usize = 1024;
const MAX_XMLNS: usize = 256;
/// Entities declared in a DTD (the reader looks each reference up one by one), and the bytes all references may expand to.
const MAX_ENTITIES: usize = 256;
const MAX_ENTITY_BYTES: usize = MAX_INPUT_BYTES;
/// Pixel rows crossed by the edges of all paths, and the sum of their squares per row (many edges alive on one row cost more than linearly): about 1.3 s and 1 s.
const MAX_EDGE_ROWS: f64 = 4e6;
const MAX_EDGE_SQ: f64 = 4e10;
/// Painted pixels (bounding boxes clipped to the canvas, summed over every shape, layer and filter pass): about 1-2 s of raster.
const PIXEL_BUDGET: f64 = 5e8;
/// A filter region or pattern tile larger than this many canvases is refused (one buffer of it is allocated).
const MAX_REGION_CANVASES: f32 = 2.25;
/// Stops of one gradient (a logo needs a handful).
const MAX_STOPS: usize = 64;
/// C11: a raster measured at a smaller side must predict (time x area ratio x margin) under this, else the smaller one stays. Real 512 -> 2048 ratios reached 30x for a ratio of 16.
const TIME_LIMIT: f64 = if cfg!(debug_assertions) { 60.0 } else { 3.0 }; // an unoptimised build is 10-30x slower
const TIME_MARGIN: f64 = 2.0;
const PROBE_SIDE: u32 = 64;
pub const BUBBLE_SIDE: u32 = 512;
pub const VIEWER_SIDE: u32 = 2048;
const MAX_SIDE: u32 = 4096;
/// Smallest width or height of a drawing, in its own units.
const MIN_SIZE: f32 = 1e-3;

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

fn options() -> usvg::Options {
    usvg::Options::default() // resources_dir stays None
}

/// No `<image>` href is ever read: not a file, not a `data:` URL.
fn resolvers() -> usvg::Resolvers<'static> {
    usvg::Resolvers { image_href: usvg::ImageHrefResolver { resolve_data: Box::new(|_, _, _, _| None), resolve_string: Box::new(|_, _, _| None) } }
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
    xml.descendants().filter(|n| n.has_tag_name("style")).flat_map(|s| s.descendants().filter_map(|d| d.text())).flat_map(|t| url_ids(t).into_iter().chain(t.split('#').skip(1).filter_map(|r| r.split(|c: char| !(c.is_alphanumeric() || "-_.:".contains(c))).next()).filter(|i| !i.is_empty()))).collect()
}

/// Before the reader: it is quadratic in the attributes of an element and the namespaces in scope (a value cannot hold `<`, so `=` between two `<` bounds the attributes).
fn raw_ok(text: &str) -> bool {
    text.matches("xmlns").count() <= MAX_XMLNS && text.split('<').all(|t| t.matches('=').count() <= MAX_ATTRS_PER_TAG)
}

/// The reader has no bound on entity expansion, so it is bounded here: every `&` times the longest declared value,
/// times 256 if values refer to each other (roxmltree stops at 255 references inside one).
fn entities_ok(text: &str) -> bool {
    if text.matches("<!ENTITY").count() > MAX_ENTITIES {
        return false;
    }
    let (mut longest, mut nested) = (0, 1);
    // from each declaration to the end of the file, never split at the next one: a value may hold `<!ENTITY`
    for (at, key) in text.match_indices("<!ENTITY") {
        let d = text[at + key.len()..].trim_start_matches(WS);
        let d = d.strip_prefix('%').unwrap_or(d).trim_start_matches(WS);
        let d = d.trim_start_matches(|c| !WS.contains(&c)).trim_start_matches(WS); // past the name
        if let Some(q) = d.chars().next().filter(|c| matches!(c, '"' | '\'')) {
            let value = d[1..].split(q).next().unwrap_or_default();
            longest = longest.max(value.len());
            if value.contains('&') {
                nested = 256;
            }
        }
    }
    text.matches('&').count().saturating_mul(longest).saturating_mul(nested) <= MAX_ENTITY_BYTES
}

/// A selector with a combinator (descendant, `>`, `+`, `~`) is tried against every ancestor: only `.c`, `tag`, `tag.c`, `#id`, `*` and comma lists are accepted.
fn sheet_selectors_ok(css: &str) -> bool {
    let (mut depth, mut prelude, mut rest) = (0u32, String::new(), css);
    while let Some(c) = rest.chars().next() {
        if let Some(r) = rest.strip_prefix("/*") {
            rest = r.split_once("*/").map_or("", |(_, r)| r);
            continue;
        }
        rest = &rest[c.len_utf8()..];
        match c {
            '{' => {
                if depth == 0 && prelude.split(',').any(|p| p.trim().contains(|c: char| c.is_whitespace() || ">+~".contains(c))) {
                    return false;
                }
                depth += 1;
                prelude.clear();
            }
            '}' => depth = depth.saturating_sub(1),
            _ if depth == 0 => prelude.push(c),
            _ => {}
        }
    }
    true
}

/// Rough vertex count of a shape: every vertex takes at least two bytes of its `d` or `points`.
fn vertices(n: Node) -> u64 {
    ["d", "points"].iter().filter_map(|a| n.attribute(*a)).map(|v| v.len() as u64 / 2).sum()
}

/// Element count once every link is expanded, saturating; links to an element being visited (cycles) count as nothing.
/// `mk`: elements of all markers together; markers are inherited (`g`, `use`, style), so every line or polygon counts it once per vertex.
fn expanded<'a>(n: Node<'a, '_>, ids: &HashMap<&'a str, Node<'a, '_>>, extra: &[&'a str], mk: u64, memo: &mut HashMap<&'a str, u64>, open: &mut Vec<&'a str>, depth: u32) -> u64 {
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
        sum = sum.saturating_add(expanded(c, ids, extra, mk, memo, open, depth + 1));
    }
    if mk > 0 && (n.has_tag_name("path") || n.has_tag_name("polyline") || n.has_tag_name("polygon") || n.has_tag_name("line")) {
        sum = sum.saturating_add(vertices(n).max(2).saturating_mul(mk));
    }
    for h in links(n).into_iter().chain(extra.iter().copied()) {
        if let Some(t) = ids.get(h).filter(|_| !open.contains(&h)) {
            sum = sum.saturating_add(expanded(*t, ids, extra, mk, memo, open, depth + 1));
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
    edge_rows: f64,
    edge_sq: f64,
    /// Edges crossing each row (as differences), reused from path to path; all zero between paths.
    rows: Vec<i32>,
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

    /// Pixel rows crossed by each leg of the control polygon, clipped to the canvas (or its layer area), summed and squared per row.
    /// Only the y axis matters; `ts` is the true transform of the path (a flat fan of crossing edges is slow however small its box).
    fn edges(&mut self, p: &usvg::Path, ts: usvg::Transform, wide: bool) -> Result<(), SvgError> {
        use usvg::tiny_skia_path::PathSegment as S;
        let (k, top) = (self.k2.sqrt(), if wide { -2.0 * f64::from(self.h) } else { 0.0 });
        let n = ((if wide { 5.0 } else { 1.0 }) * f64::from(self.h) * k).ceil() + 1.0;
        if !(n < 1e6) {
            return Err(SvgError::TooExpensive);
        }
        if self.rows.len() < n as usize + 1 {
            self.rows.resize(n as usize + 1, 0);
        }
        let y = |q: usvg::tiny_skia_path::Point| f64::from(ts.ky) * f64::from(q.x) + f64::from(ts.sy) * f64::from(q.y) + f64::from(ts.ty);
        // the stroke outline reaches half the width past the centre line (widest scale, any direction)
        let half = p.stroke().map_or(0.0, |s| f64::from(s.width().get()) * f64::from(ts.get_scale().0.max(ts.get_scale().1)) / 2.0);
        let (mut s1, mut lo_row, mut hi_row) = (0.0f64, usize::MAX, 0usize);
        let rows = &mut self.rows;
        let mut leg = |a: f64, b: f64| {
            let (lo, hi) = ((a.min(b) - half - top) * k, (a.max(b) + half - top) * k);
            if !(lo.is_finite() && hi.is_finite()) {
                s1 = f64::INFINITY;
            } else if hi >= 0.0 && lo < n {
                let (r0, r1) = (lo.max(0.0) as usize, hi.min(n - 1.0) as usize);
                rows[r0] += 1;
                rows[r1 + 1] -= 1;
                s1 += (r1 - r0 + 1) as f64;
                (lo_row, hi_row) = (lo_row.min(r0), hi_row.max(r1 + 1));
            }
        };
        let (mut start, mut last) = (0.0, 0.0);
        for s in p.data().segments() {
            match s {
                S::MoveTo(a) => {
                    leg(last, start);
                    (start, last) = (y(a), y(a));
                }
                S::LineTo(a) => leg(std::mem::replace(&mut last, y(a)), y(a)),
                S::QuadTo(a, b) => {
                    leg(last, y(a));
                    leg(y(a), y(b));
                    last = y(b);
                }
                S::CubicTo(a, b, c) => {
                    leg(last, y(a));
                    leg(y(a), y(b));
                    leg(y(b), y(c));
                    last = y(c);
                }
                S::Close => {
                    leg(last, start);
                    last = start;
                }
            }
        }
        leg(last, start);
        let (mut c, mut s2) = (0i64, 0.0f64);
        for r in self.rows.iter_mut().take(hi_row + 1).skip(lo_row.min(hi_row)) {
            c += i64::from(*r);
            *r = 0;
            s2 += (c as f64) * (c as f64);
        }
        // fill outline once, stroke outline about twice (both sides, joins)
        let w = f64::from(u8::from(p.fill().is_some()) + 2 * u8::from(p.stroke().is_some()));
        self.edge_rows += s1 * w;
        self.edge_sq += s2 * w * w;
        if self.edge_rows > MAX_EDGE_ROWS || self.edge_sq > MAX_EDGE_SQ || self.edge_rows.is_nan() {
            return Err(SvgError::TooExpensive);
        }
        Ok(())
    }

    /// `ts`: the true transform of the parent to the canvas, accumulated here (usvg's `abs_*` of a mask, clip or pattern start from its own root, not from the element that uses it).
    /// `live`: bytes of the pixmaps alive around this group.
    fn walk(&mut self, g: &usvg::Group, ts: usvg::Transform, layers: u32, live: f64, in_pattern: bool) -> Result<(), SvgError> {
        use usvg::{Node as N, Paint, filtra_types::Primitive};
        if layers > MAX_LAYERS || live > MAX_LIVE_BYTES {
            return Err(SvgError::TooExpensive);
        }
        let layers = layers + u32::from(g.should_isolate());
        let ts = ts.pre_concat(g.transform());
        let (mut live, mut own) = (live, 0.0);
        // no layer box: an empty group, resvg draws nothing of it
        if g.should_isolate() && let Some(b) = g.layer_bounding_box() {
            let r = bx!(b.transform(ts).ok_or(SvgError::TooExpensive)?);
            own = self.bytes(r);
            live += own;
            self.add(r, 1.0, true);
            if live > MAX_LIVE_BYTES {
                return Err(SvgError::TooExpensive);
            }
        }
        for f in g.filters() {
            let r = f.rect().transform(ts).ok_or(SvgError::TooExpensive)?;
            if r.width() * r.height() > self.canvas * MAX_REGION_CANVASES {
                return Err(SvgError::TooExpensive);
            }
            // a blur takes about three times what a flood or an offset does
            let weight: f64 = f.nodes().iter().map(|n| if matches!(n.primitive, Primitive::GaussianBlur(_) | Primitive::DropShadow(_)) { 24.0 } else { 8.0 }).sum();
            self.add(bx!(r), weight, true);
            let buffers = live + 2.0 * self.bytes(bx!(r)); // source and result next to the layer
            for node in f.nodes() {
                match &node.primitive {
                    Primitive::Morphology(_) | Primitive::Turbulence(_) | Primitive::ConvolveMatrix(_) => return Err(SvgError::TooExpensive),
                    Primitive::Image(i) => self.walk(i, ts, layers + 1, buffers, in_pattern)?,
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
            let r = m.rect().transform(ts).ok_or(SvgError::TooExpensive)?;
            self.add(bx!(r), 2.0, true);
            lm += own.max(self.bytes(bx!(r)));
            self.walk(m.root(), ts, layers + n + 1, lm, in_pattern)?;
            mask = m.mask();
        }
        let (mut clip, mut lc) = (g.clip_path(), live);
        for n in 0..MAX_LAYERS {
            let Some(c) = clip else { break };
            // a clip draws the shape into a pixmap of the layer's size, then masks the layer with it
            if let Some(b) = g.layer_bounding_box() {
                self.add(bx!(b.transform(ts).ok_or(SvgError::TooExpensive)?), 2.0, true);
            }
            lc += own;
            self.walk(c.root(), ts.pre_concat(c.transform()), layers + n + 1, lc, in_pattern)?;
            clip = c.clip_path();
        }
        if mask.is_some() || clip.is_some() {
            return Err(SvgError::TooExpensive);
        }
        for n in g.children() {
            match n {
                N::Group(c) => self.walk(c, ts, layers, live, in_pattern)?,
                N::Path(p) if p.is_visible() => {
                    if let Some(b) = p.stroke_bounding_box() {
                        self.add(bx!(b.transform(ts).ok_or(SvgError::TooExpensive)?), 1.0, layers > 0);
                    }
                    self.edges(p, ts, layers > 0)?;
                    if let Some((s, d)) = p.stroke().and_then(|s| Some((s, s.dasharray()?))) {
                        // dashes in user space: the whole path is cut before anything is clipped to the canvas
                        self.dashes += polyline_len(p.data()) / f64::from(d.iter().sum::<f32>()) * (d.len() / 2).max(1) as f64;
                        if !(self.dashes <= MAX_DASHES) {
                            return Err(SvgError::TooExpensive);
                        }
                        // each dash is an outline as tall as the stroke is wide, two edges; all of them may sit on the same rows
                        let (cnt, rows) = (polyline_len(p.data()) / f64::from(d.iter().sum::<f32>()) * (d.len() / 2).max(1) as f64, 1.0 + f64::from(s.width().get()) * f64::from(ts.get_scale().0.max(ts.get_scale().1)) * self.k2.sqrt());
                        self.edge_rows += 2.0 * cnt * rows;
                        self.edge_sq += rows * (2.0 * cnt).powi(2);
                        if self.edge_rows > MAX_EDGE_ROWS || self.edge_sq > MAX_EDGE_SQ || self.edge_rows.is_nan() || self.edge_sq.is_nan() {
                            return Err(SvgError::TooExpensive);
                        }
                    }
                    for paint in p.fill().map(|f| f.paint()).into_iter().chain(p.stroke().map(|s| s.paint())) {
                        // tiny-skia walks every stop for every 8 pixels
                        if let Paint::LinearGradient(g) = paint { if g.stops().len() > MAX_STOPS { return Err(SvgError::TooExpensive); } }
                        if let Paint::RadialGradient(g) = paint { if g.stops().len() > MAX_STOPS { return Err(SvgError::TooExpensive); } }
                        if let Paint::Pattern(pt) = paint {
                            // resvg sizes the tile by the scale of path x patternTransform, and draws its content at that scale alone
                            let (sx, sy) = ts.pre_concat(pt.transform()).get_scale();
                            let t = pt.rect();
                            let tile = t.width() * sx * t.height() * sy;
                            if in_pattern || !(tile <= self.canvas * MAX_REGION_CANVASES) {
                                return Err(SvgError::TooExpensive);
                            }
                            self.units += f64::from(tile);
                            self.walk(pt.root(), usvg::Transform::from_scale(sx, sy), layers + 1, live + f64::from(tile) * self.k2 * 4.0, true)?;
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

/// A `width`, `height` or `viewBox` size that nobody draws: boxes relative to it underflow to empty while usvg converts, and tiny-skia panics.
// shortcut: only the drawing's own size is checked; a single shape that small with a pattern still panics (caught, `Invalid`) until tiny-skia stops unwrapping
fn vanishing(root: Node) -> bool {
    let tiny = |v: &str| v.trim().trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%').parse::<f32>().is_ok_and(|v| v > 0.0 && v < MIN_SIZE);
    let view_box = root.attribute("viewBox").into_iter().flat_map(|v| v.split(|c: char| c == ',' || c.is_whitespace()).filter(|s| !s.is_empty()).skip(2));
    ["width", "height"].iter().filter_map(|a| root.attribute(*a)).chain(view_box).any(tiny)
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
    if !raw_ok(text) || !entities_ok(text) {
        return Err(SvgError::TooExpensive);
    }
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
    let mut odd_id = false;
    for n in xml.descendants().filter(Node::is_element) {
        // usvg keeps the first of two equal ids, a map the last: a copy would hide what is counted
        if let Some(i) = n.attribute("id").filter(|i| !i.is_empty()) {
            // svgtypes ends an id at a different character in href, url(#..) and url('#..'): such an id would hide links from `links`
            // (C12: such an id is counted as cited by every element, like a sheet with a backslash)
            odd_id |= i.contains(|c: char| WS.contains(&c) || "'\"()".contains(c));
            if ids.insert(i, n).is_some() {
                return Err(SvgError::Invalid);
            }
        }
    }
    let sheets: Vec<&str> = xml.descendants().filter(|n| n.has_tag_name("style")).flat_map(|s| s.descendants().filter_map(|d| d.text())).collect();
    let rules: usize = sheets.iter().map(|t| t.matches('{').count()).sum();
    let elems = xml.descendants().count();
    if rules.saturating_mul(elems) > MAX_STYLE_PAIRS || sheets.iter().map(|t| t.len()).sum::<usize>().saturating_mul(elems) > MAX_SHEET_WORK || !sheets.iter().all(|t| sheet_selectors_ok(t)) {
        return Err(SvgError::TooExpensive);
    }
    if xml.descendants().filter(Node::is_element).any(|n| n.attribute("class").is_some_and(|v| v.len() > MAX_CLASS_BYTES) || n.attribute("style").is_some_and(|v| v.len() > MAX_STYLE_ATTR_BYTES)) {
        return Err(SvgError::TooExpensive);
    }
    let mut cited = style_ids(&xml);
    // a CSS escape (`#k0\$`) names an id the reader above cannot spell: then every id counts as cited
    if odd_id || sheets.iter().any(|t| t.contains('\\')) {
        cited.extend(ids.keys().copied());
    }
    cited.retain(|i| ids.contains_key(i));
    cited.sort_unstable();
    cited.dedup();
    // every element links every cited id: the walk below would cost elements x ids
    if cited.len() * xml.descendants().count() > MAX_STYLE_LINKS {
        return Err(SvgError::TooManyNodes);
    }
    // a marker's own elements (a marker inside a marker is not drawn), summed over every marker of the document
    let mk = xml.descendants().filter(|n| n.has_tag_name("marker")).fold(0u64, |a, m| a.saturating_add(expanded(m, &ids, &cited, 0, &mut HashMap::new(), &mut Vec::new(), 0)));
    if expanded(xml.root_element(), &ids, &cited, mk, &mut HashMap::new(), &mut Vec::new(), 0) > MAX_NODES {
        return Err(SvgError::TooManyNodes);
    }
    if !style_ok(&xml, &ids) {
        return Err(SvgError::TooExpensive);
    }
    if vanishing(xml.root_element()) {
        return Err(SvgError::Invalid);
    }
    let tree = usvg::Tree::from_xmltree(&xml, &options(), &resolvers()).map_err(|_| SvgError::Invalid)?;
    let (w, h) = (tree.size().width(), tree.size().height());
    let (floor, mut side) = (max_side.min(BUBBLE_SIDE), max_side);
    loop {
        let k = f64::from(side) / f64::from(w.max(h));
        let mut cost = Cost { units: 0.0, canvas: w * h, w, h, k2: k * k, dashes: 0.0, edge_rows: 0.0, edge_sq: 0.0, rows: Vec::new() };
        match cost.walk(tree.root(), usvg::Transform::identity(), 0, 0.0, false).and_then(|()| if cost.units * cost.k2 > PIXEL_BUDGET { Err(SvgError::TooExpensive) } else { Ok(()) }) {
            Ok(()) => break,
            Err(_) if side / 2 >= floor => side /= 2,
            Err(e) => return Err(e),
        }
    }
    // C11: whatever the estimate missed, a small raster tells the time of the big one
    let mut ladder = vec![side];
    for s in [BUBBLE_SIDE, PROBE_SIDE] {
        if s < ladder[0] {
            ladder.insert(0, s);
        }
    }
    let (mut done, mut last): (Option<tiny_skia::Pixmap>, Option<(u32, f64)>) = (None, None);
    for s in ladder {
        if let Some((ls, t)) = last {
            if t * (f64::from(s) / f64::from(ls)).powi(2) * TIME_MARGIN > TIME_LIMIT {
                break;
            }
        }
        let k = s as f32 / w.max(h);
        let dim = |v: f32| ((v * k).round() as u32).clamp(1, s);
        let mut pm = tiny_skia::Pixmap::new(dim(w), dim(h)).ok_or(SvgError::Invalid)?;
        let t = std::time::Instant::now();
        resvg::render(&tree, tiny_skia::Transform::from_scale(pm.width() as f32 / w, pm.height() as f32 / h), &mut pm.as_mut());
        (done, last) = (Some(pm), Some((s, t.elapsed().as_secs_f64())));
    }
    // the first size that counts is the bubble's (or the caller's, if smaller): a probe alone is no picture
    let pm = done.filter(|_| last.is_some_and(|(s, _)| s >= floor)).ok_or(SvgError::TooExpensive)?;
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
        let (o, res) = (options(), resolvers());
        for h in ["https://example.invalid/a.png", "file:///etc/passwd", "/etc/passwd", "../x.svg"] {
            assert!((res.image_href.resolve_string)(h, &o, &res).is_none());
        }
        assert!((res.image_href.resolve_data)("image/png", std::sync::Arc::new(vec![1, 2, 3]), &o, &res).is_none());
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
        // unoptimised and next to the whole suite, the heaviest attacks take 9-14 s (9 s alone)
        let limit = Duration::from_secs(if cfg!(debug_assertions) { 30 } else { 10 });
        assert!(t.elapsed() < limit, "{:?}", t.elapsed());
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

    fn timed(svg: String, side: u32, secs: u64) -> Result<(), SvgError> {
        let t = Instant::now();
        let r = attack(svg, side);
        assert!(t.elapsed() < Duration::from_secs(secs), "{:?}", t.elapsed());
        r
    }

    #[test]
    fn b11_the_pattern_tile_counts_pattern_transform() {
        let pat = |t: &str| doc(&format!(r##"<defs><pattern id="p" width="1" height="1" patternUnits="userSpaceOnUse" patternTransform="{t}"><rect width="1" height="1" fill="#f00"/></pattern></defs><rect width="100" height="100" fill="url(#p)"/>"##));
        for (t, side) in [("scale(1000)", 2048), ("scale(4000)", 512), ("scale(20000)", 512), ("scale(1e30)", 512), ("scale(1000) rotate(30)", 512)] {
            assert_eq!(timed(pat(t), side, 2), Err(SvgError::TooExpensive), "{t}");
        }
        assert!(timed(pat("scale(4)"), 512, 5).is_ok());
    }

    #[test]
    fn b12_ids_the_engine_would_read_differently_are_invalid() {
        let target = |id: &str| format!(r##"<defs><marker id="{id}" markerWidth="2" markerHeight="2"><rect width="1" height="1"/></marker></defs>"##);
        let by_href = doc(&format!(r##"{}<use xlink:href="#m&#9;x"/>"##, target("m&#9;x")));
        let by_url = doc(&format!(r##"{}<path d="M0 0l1 1l1 1" stroke="#000" marker-mid="url(#m&#9;x)"/>"##, target("m&#9;x")));
        let by_quote = doc(&format!(r##"{}<path d="M0 0l1 1l1 1" stroke="#000" marker-mid="url('#m x')"/>"##, target("m x")));
        // C12: not refused any more, only counted as cited by every element; what matters is that they end quickly
        for svg in [by_href, by_url, by_quote, doc(&target("m'x")), doc(&target("m(x)"))] {
            assert!(attack(svg, 512).is_ok());
        }
        // many of them: every element cites every id
        let many: String = (0..3000).map(|i| format!(r#"<g id="a b{i}"/>"#)).collect();
        assert_eq!(attack(doc(&format!("{many}{}", "<g/>".repeat(2000))), 64), Err(SvgError::TooManyNodes));
        assert!(attack(doc(&format!(r##"{}<path d="M0 0l1 1l1 1" stroke="#000" marker-mid="url(#m.x-1_y:z)"/>"##, target("m.x-1_y:z"))), 512).is_ok());
    }

    #[test]
    fn b13_content_of_masks_and_patterns_is_costed_under_the_scale_of_the_user() {
        // groups in a mask, the mask used under scale(1000): usvg measures the mask content without the scale
        let layers = |k: usize| {
            let inner = format!("{}{}", (0..k).map(|i| format!(r##"<g opacity=".9" transform="translate(0.00{i} 0)"><rect x="-0.2" y="-0.2" width="0.5" height="0.5" fill="#fff"/>"##)).collect::<String>(), "</g>".repeat(k));
            doc(&format!(r##"<defs><mask id="k">{inner}</mask></defs><g transform="scale(1000)"><rect width="0.1" height="0.1" fill="#f00" mask="url(#k)"/></g>"##))
        };
        assert_eq!(timed(layers(10), 2048, 5), Err(SvgError::TooExpensive));
        let rects = |k: usize| {
            let r = r##"<rect x="-0.2" y="-0.2" width="0.5" height="0.5" fill="#fff" fill-opacity=".5"/>"##.repeat(k);
            doc(&format!(r##"<defs><mask id="k"><g opacity=".9">{r}</g></mask></defs><g transform="scale(1000)"><rect width="0.1" height="0.1" fill="#f00" mask="url(#k)"/></g>"##))
        };
        assert!(timed(rects(1000), 512, 5).is_err());
        // a pattern drawn through its own patternTransform, content scaled again inside
        let pat = doc(&format!(r##"<defs><pattern id="p" width="10" height="10" patternUnits="userSpaceOnUse" patternTransform="scale(2)"><g opacity=".5" transform="scale(100)">{}</g></pattern></defs><rect width="100" height="100" fill="url(#p)"/>"##, r##"<rect width="1" height="1" fill="#f00" fill-opacity=".5"/>"##.repeat(500)));
        assert!(timed(pat, 512, 5).is_err());
        // the same mask under no scale is fine
        assert!(timed(layers(10).replace("scale(1000)", "scale(1)"), 512, 5).is_ok());
    }

    #[test]
    fn b14_style_rules_times_elements_are_capped() {
        let sheet = |rules: usize, elems: usize| doc(&format!("<style>{}</style>{}", ".a{x:y}".repeat(rules), r#"<g class="b"/>"#.repeat(elems)));
        assert_eq!(timed(sheet(30_000, 19_000), 512, 2), Err(SvgError::TooExpensive));
        assert_eq!(timed(sheet(300_000, 19_000), 512, 2), Err(SvgError::TooExpensive));
        assert!(timed(sheet(200, 2000), 512, 5).is_ok());
    }

    #[test]
    fn b15_edges_crossing_the_same_rows_are_counted() {
        let fan = |k: usize| {
            let d: String = (0..k).map(|i| { let x = i as f64 * 100.0 / k as f64; format!("L{:.3} 0L{:.3} 100", x, 100.0 - x) }).collect();
            doc(&format!(r##"<path d="M0 0{d}" fill="#f00" fill-rule="evenodd"/>"##))
        };
        for (k, side) in [(20_000, 2048), (60_000, 512), (200_000, 512)] {
            assert_eq!(timed(fan(k), side, 3), Err(SvgError::TooExpensive), "{k}");
        }
        // a path that never crosses itself, and an ordinary one, still pass
        let zig: String = (0..3000).map(|i| if i % 2 == 0 { "l.01 99" } else { "l.01-99" }).collect();
        assert!(timed(doc(&format!(r##"<path d="M0 0{zig}" fill="#f00"/>"##)), 512, 5).is_ok());
        assert!(timed(fan(100), 2048, 5).is_ok());
    }

    #[test]
    fn b16_a_marker_is_inherited_from_the_group_or_the_use() {
        let marker = format!(r##"<defs><marker id="m" markerWidth="2" markerHeight="2">{}</marker></defs>"##, "<rect width='1' height='1'/>".repeat(100));
        let d = format!("M0 0{}", "l1 1".repeat(100_000));
        let group = doc(&format!(r##"{marker}<g marker-mid="url(#m)"><path d="{d}" stroke="#000" fill="none"/><path d="{d}" stroke="#000" fill="none"/></g>"##));
        let used = doc(&format!(r##"{marker}<defs><path id="p" d="{d}" stroke="#000" fill="none"/></defs><use xlink:href="#p" marker-mid="url(#m)"/>"##));
        for svg in [group, used] {
            assert_eq!(timed(svg, 512, 2), Err(SvgError::TooManyNodes));
        }
    }

    #[test]
    fn b17_style_sheet_ids_with_other_characters_are_read_whole() {
        for id in ["$", "!", "@"] {
            let svg = (0..=6).fold(maskfan(6, 10, "css"), |s, i| s.replace(&format!(r#"id="k{i}""#), &format!(r#"id="k{i}{id}""#)).replace(&format!("url(#k{i})"), &format!("url(#k{i}{id})")));
            assert_eq!(timed(svg, 512, 2), Err(SvgError::TooManyNodes), "{id}");
        }
    }

    #[test]
    fn b18_a_clip_path_is_costed_under_its_own_transform() {
        let fan = |ts: &str, off: f64| {
            let d: String = (0..20_000).map(|i| { let x = i as f64 * 100.0 / 20_000.0 + off; format!("L{:.3} {off}L{:.3} {}", x, 100.0 + 2.0 * off - x, 100.0 + off) }).collect();
            doc(&format!(r##"<defs><clipPath id="c"{ts}><path d="M{off} {off}{d}" fill-rule="evenodd"/></clipPath></defs><rect width="100" height="100" fill="#f00" clip-path="url(#c)"/>"##))
        };
        assert_eq!(timed(fan("", 0.0), 512, 3), Err(SvgError::TooExpensive));
        assert_eq!(timed(fan(r#" transform="translate(-1000 -1000)""#, 1000.0), 512, 3), Err(SvgError::TooExpensive));
    }

    #[test]
    fn b19_the_outline_of_a_stroke_is_counted() {
        let dashed = |n: usize| doc(&format!(r##"<path d="M0 50L100 50" stroke="#000" stroke-width="100" stroke-dasharray="{}"/>"##, 100.0 / n as f64));
        assert_eq!(timed(dashed(10_000), 2048, 2), Err(SvgError::TooExpensive));
        assert!(timed(dashed(100), 512, 5).is_ok());
        let bars = |w: u32| doc(&format!(r##"<path d="M0 5{}" stroke="#000" stroke-width="{w}"/>"##, "h100m-100 0".repeat(20_000)));
        assert_eq!(timed(bars(100), 512, 2), Err(SvgError::TooExpensive));
        assert!(timed(doc(r##"<path d="M0 5h100" stroke="#000" stroke-width="100"/>"##), 512, 5).is_ok());
    }

    #[test]
    fn b20_gradient_stops_are_capped_whoever_the_paint_comes_from() {
        let grad = |n: usize| (0..n).map(|i| format!(r##"<stop offset="{}" stop-color="#{:06x}"/>"##, i as f64 / n as f64, i * 977 % 0xffffff)).collect::<String>();
        let svg = |n: usize| doc(&format!(r##"<defs><linearGradient id="g">{}</linearGradient></defs><g fill="url(#g)">{}</g>"##, grad(n), r##"<rect width="100" height="100"/>"##.repeat(100)));
        assert_eq!(timed(svg(1000), 2048, 2), Err(SvgError::TooExpensive));
        assert!(timed(svg(32), 512, 30).is_ok()); // slow only unoptimised
    }

    #[test]
    fn c11_the_small_raster_is_the_floor_of_the_ladder() {
        assert_eq!(render_svg(WIDE.as_bytes(), 64).unwrap().width(), 64);
        assert_eq!(render_svg(WIDE.as_bytes(), 100).unwrap().width(), 100);
        assert_eq!(render_svg(WIDE.as_bytes(), BUBBLE_SIDE).unwrap().width(), 512);
    }

    /// C10: every way of linking x every kind of target x scale x place, within a time cap each (no result is asserted but the tab ids, which are invalid).
    #[test]
    fn c10_link_forms_targets_scales_and_places_stay_within_the_time_cap() {
        for (k, m) in [(2, 8), (6, 10)] {
            for form in ["attr", "tab", "css", "quote"] {
                for what in ["mask", "clip", "pattern", "filter", "marker", "use"] {
                    for scale in ["out", "in", "pt"] {
                        for place in ["on", "off"] {
                            let id = |i: usize| if form == "tab" { format!("r{i}&#9;x") } else { format!("r{i}") };
                            let url = |i: usize| match form { "quote" => format!("url('#{}')", id(i)), _ => format!("url(#{})", id(i)) };
                            let pos = if place == "off" { r#"x="1e6" y="1e6""# } else { r#"x="0" y="0""# };
                            let (attr, css_attr) = match what { "mask" => ("mask", "mask"), "clip" => ("clip-path", "clip-path"), "pattern" => ("fill", "fill"), "filter" => ("filter", "filter"), "marker" => ("marker-mid", "marker-mid"), _ => ("", "") };
                            let sc = if scale == "in" { r#" transform="scale(1000)""# } else { "" };
                            let pt = if scale == "pt" { r#" patternTransform="scale(1000)""# } else { "" };
                            let link = |i: usize| match (what, form) {
                                ("use", _) => format!(r##"<use xlink:href="#{}"{sc}/>"##, id(i)),
                                ("filter", _) => format!(r##"<feImage xlink:href="#g{i}"/>"##),
                                (_, "css") => format!(r#"<rect {pos} width="1" height="1" class="c{i}"{sc}/>"#),
                                ("marker", _) => format!(r#"<path d="M0 0l1 1l1 1" stroke="black" {attr}="{}"{sc}/>"#, url(i)),
                                _ => format!(r##"<rect {pos} width="100" height="100" fill="#fff" {attr}="{}"{sc}/>"##, url(i)),
                            };
                            let mut defs = String::new();
                            for i in 0..=k {
                                let body = if i == 0 { format!(r##"<rect {pos} width="1" height="1" fill="#fff"/>"##) } else { link(i - 1).repeat(m) };
                                defs += &*match what {
                                    "mask" => format!(r#"<mask id="{}" maskUnits="userSpaceOnUse" {pos} width="100" height="100">{body}</mask>"#, id(i)),
                                    "clip" => format!(r#"<clipPath id="{}">{body}</clipPath>"#, id(i)),
                                    "pattern" => format!(r#"<pattern id="{}" width="5" height="5" patternUnits="userSpaceOnUse"{pt}>{body}</pattern>"#, id(i)),
                                    "filter" => format!(r##"<filter id="f{i}">{body}</filter><g id="g{i}" filter="url(#f{i})"><rect width="1" height="1"/></g>"##),
                                    "marker" => format!(r#"<marker id="{}" markerWidth="2" markerHeight="2">{body}</marker>"#, id(i)),
                                    _ => format!(r#"<g id="{}">{body}</g>"#, id(i)),
                                };
                            }
                            let css = if form == "css" { format!("<style>{}</style>", (0..=k).map(|i| format!(".c{i}{{{css_attr}:{}}}", url(i))).collect::<String>()) } else { String::new() };
                            let user = match what { "use" => format!(r##"<use xlink:href="#{}"/>"##, id(k)), "filter" => format!(r##"<use xlink:href="#g{k}"/>"##), _ if form == "css" => format!(r#"<rect {pos} width="100" height="100" class="c{k}"/>"#), "marker" => format!(r#"<path d="M0 0l1 1l1 1" stroke="black" {attr}="{}"/>"#, url(k)), _ => format!(r##"<rect {pos} width="100" height="100" fill="#f00" {attr}="{}"/>"##, url(k)) };
                            let user = if scale == "out" { format!(r#"<g transform="scale(1000)">{user}</g>"#) } else { user };
                            let svg = doc(&format!("{css}<defs>{defs}</defs>{user}"));
                            // the 2048 raster of an allowed fan takes tens of seconds unoptimised: the viewer size is timed in release runs (probes) only
                            for side in [BUBBLE_SIDE, VIEWER_SIDE].into_iter().take(if cfg!(debug_assertions) { 1 } else { 2 }) {
                                let t = Instant::now();
                                let r = attack(svg.clone(), side);
                                assert!(t.elapsed() < Duration::from_secs(if cfg!(debug_assertions) { 30 } else { 10 }), "{form} {what} {scale} {place} {k}x{m} side {side}: {:?}", t.elapsed());
                                let _ = r; // C12: a tab id is no longer refused outright; the time bound above is the check
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn b21_to_b24_and_c12() {
        let nest = |sel: &str| doc(&format!("<style>{sel}{{fill:red}}</style>{}<rect width='1' height='1'/>{}", "<g>".repeat(44), "</g>".repeat(44)));
        for sel in ["nope g g g g g g g g rect", "a>b", "a+b", "a~b"] {
            assert_eq!(timed(nest(sel), 512, 2), Err(SvgError::TooExpensive), "{sel}");
        }
        assert!(timed(nest("rect, .a, g.b, #i, *"), 512, 2).is_ok());
        let rects = |m: usize| r#"<rect width="1" height="1"/>"#.repeat(m);
        assert_eq!(timed(doc(&format!("<style>*{{{}}}</style>{}", "fill:red;".repeat(10_000), rects(19_000))), 512, 2), Err(SvgError::TooExpensive));
        assert_eq!(timed(doc(&format!("<style>{}b{{fill:red}}</style>{}", "a,".repeat(100_000), rects(19_000))), 512, 2), Err(SvgError::TooExpensive));
        assert_eq!(timed(doc(&format!(r#"<rect width="1" height="1" class="{}"/>"#, "a ".repeat(200))), 512, 2), Err(SvgError::TooExpensive));
        assert_eq!(timed(doc(&format!(r#"<rect width="1" height="1" style="{}"/>"#, "fill:red;".repeat(50_000))), 512, 2), Err(SvgError::TooExpensive));
        let attrs: String = (0..100_000).map(|i| format!(r#"a{i}="" "#)).collect();
        assert_eq!(timed(doc(&format!(r#"<rect width="1" height="1" {attrs}/>"#)), 512, 2), Err(SvgError::TooExpensive));
        let decl: String = (0..10_000).map(|i| format!(r#"xmlns:p{i}="u{i}" "#)).collect();
        assert_eq!(timed(format!(r#"<svg {NS} {decl}width="10" height="10"/>"#), 512, 2), Err(SvgError::TooExpensive));
        // Illustrator: a few classes, lists with commas
        let ai = doc(r#"<style>.st0,.st1{fill:#f00;}.st2{fill:#00f;}</style><rect class="st0" width="50" height="100"/><rect class="st2" x="50" width="50" height="100"/>"#);
        let img = render_svg(ai.as_bytes(), 64).unwrap();
        assert_eq!((img.get_pixel(5, 5).0, img.get_pixel(60, 5).0), ([255, 0, 0, 255], [0, 0, 255, 255]));
        // C12: ids with a space (Wikimedia world map) are drawn
        let map = doc(r##"<path id="papua new guinea" d="M0 0H100V100H0z" fill="#f00"/>"##);
        assert!(timed(map, 64, 2).is_ok());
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
