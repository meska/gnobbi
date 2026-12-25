//! Hostile SVG as received from other users: no network or file access, bounded size, time and memory.
use crate::svg_raster::{BUBBLE_SIDE, MAX_INPUT_BYTES, SvgError, VIEWER_SIDE, render_svg};
use std::time::{Duration, Instant};

const NS: &str = r#"xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink""#;

fn doc(body: &str) -> String {
    format!(r#"<svg {NS} width="100" height="100">{body}</svg>"#)
}

/// On a 2 MiB thread (a tokio blocking thread), printing the time for the report.
fn run(name: &str, bytes: Vec<u8>, side: u32) -> Result<image::RgbaImage, SvgError> {
    let t = Instant::now();
    let r = std::thread::Builder::new().stack_size(2 << 20).spawn(move || render_svg(&bytes, side)).unwrap().join().expect("panic");
    let took = t.elapsed();
    println!("{name} @{side}: {took:?} {:?}", r.as_ref().map(|i| i.dimensions()));
    assert!(took < Duration::from_secs(if cfg!(debug_assertions) { 30 } else { 10 }), "{name}: {took:?}");
    if let Ok(i) = &r {
        assert!(i.width() <= side && i.height() <= side && i.width() > 0 && i.height() > 0, "{name}: {:?}", i.dimensions());
    }
    r
}

#[test]
fn external_references_touch_neither_network_nor_files() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let http = format!("http://{}", listener.local_addr().unwrap());
    let dir = std::env::temp_dir().join(format!("svg-hostile-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // canaries: if any of them is read, red pixels show up
    image::RgbaImage::from_pixel(10, 10, image::Rgba([255, 0, 0, 255])).save(dir.join("c.png")).unwrap();
    std::fs::write(dir.join("c.svg"), doc(r##"<rect id="r" width="100" height="100" fill="#f00"/>"##)).unwrap();
    std::fs::write(dir.join("c.css"), "rect{fill:#f00}").unwrap();
    let path = dir.to_str().unwrap();
    let data_svg = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='10' height='10'%3E%3Crect width='10' height='10' fill='red'/%3E%3C/svg%3E";
    let data_png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
    let mut cases = vec![data_svg.to_owned(), data_png.to_owned(), "c.png".into(), "../../etc/passwd".into()];
    for base in [format!("{http}/"), format!("file://{path}/"), format!("{path}/"), format!("//{}/", listener.local_addr().unwrap())] {
        cases.extend(["c.png", "c.svg", "c.svg#r", "c.css"].map(|f| format!("{base}{f}")));
    }
    for u in &cases {
        let u = u.replace('\'', "&apos;");
        for (what, svg) in [
            ("image", doc(&format!(r##"<image xlink:href="{u}" width="100" height="100"/><image href="{u}" width="100" height="100"/>"##))),
            ("use", doc(&format!(r##"<use xlink:href="{u}" width="100" height="100"/><use href="{u}"/>"##))),
            ("feImage", doc(&format!(r##"<filter id="f"><feImage href="{u}"/></filter><rect width="100" height="100" filter="url(#f)"/>"##))),
            ("paint", doc(&format!(r##"<rect width="100" height="100" fill="url({u})" mask="url({u})" clip-path="url({u})" filter="url({u})"/>"##))),
            ("import", doc(&format!(r##"<style>@import url("{u}"); @import "{u}";</style><rect width="100" height="100" fill="#000"/>"##))),
            ("font", doc(&format!(r##"<style>@font-face{{font-family:x;src:url("{u}")}}</style><font-face-uri href="{u}"/><text x="0" y="50" font-family="x" font-size="50">AAAA</text>"##))),
            ("pi", format!(r#"<?xml-stylesheet type="text/css" href="{u}"?>{}"#, doc(r##"<rect width="100" height="100" fill="#000"/>"##))),
            ("dtd", format!(r#"<!DOCTYPE svg SYSTEM "{u}">{}"#, doc(""))),
            ("entity", format!(r#"<!DOCTYPE svg [<!ENTITY x SYSTEM "{u}">]>{}"#, doc("<style>&x;</style><desc>&x;</desc>"))),
        ] {
            let got = std::thread::spawn(move || render_svg(svg.as_bytes(), 64)).join().expect("panic");
            if let Ok(img) = got {
                assert!(img.pixels().all(|p| p.0[3] == 0 || p.0[0] == 0), "{what} {u}: external content drawn");
            }
        }
    }
    std::thread::sleep(Duration::from_millis(200));
    assert!(matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock), "a network request was made");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn nested_entities_are_refused() {
    let lol: String = (1..10).map(|i| format!(r#"<!ENTITY l{i} "{}">"#, format!("&l{};", i - 1).repeat(10))).collect();
    for body in ["<desc>&l9;</desc>", r#"<g id="&l9;"/>"#, "<style>&l9;</style>"] {
        let svg = format!(r#"<!DOCTYPE svg [<!ENTITY l0 "lol">{lol}]>{}"#, doc(body));
        assert_eq!(run("billion laughs", svg.into_bytes(), 512).unwrap_err(), SvgError::Invalid);
    }
    let elems = format!(r#"<!DOCTYPE svg [<!ENTITY a "{}">]>{}"#, "<g/>".repeat(10_000), doc(&"&a;".repeat(1000)));
    assert_eq!(run("entity elements", elems.into_bytes(), 512).unwrap_err(), SvgError::TooExpensive);
}

#[test]
fn absurd_dimensions_stay_within_the_requested_side() {
    let rect = r##"<rect width="100%" height="100%" fill="#f00"/>"##;
    let blur = r##"<filter id="f"><feGaussianBlur stdDeviation="1e9"/></filter><rect width="100%" height="100%" filter="url(#f)"/>"##;
    let pat = r##"<pattern id="p" width="50%" height="50%"><rect width="1e9" height="1e9"/></pattern><rect width="100%" height="100%" fill="url(#p)"/>"##;
    let values = ["1e9", "1e20", "1e38", "1e39", "1e999", "-1", "0", "NaN", "Infinity", "-Infinity", "1e-30", "1e-45", "1000000000px", "1e9in", "100%", "1e9%", ""];
    for w in values {
        for (n, body) in [rect, blur, pat].into_iter().enumerate() {
            // unoptimised, filters and patterns at the viewer side take seconds each: only the plain rect goes there
            let heights: &[&str] = if n == 0 { &[w, "1", "1e9"] } else { &[w] };
            let sides: &[u32] = if n == 0 { &[BUBBLE_SIDE, VIEWER_SIDE] } else { &[BUBBLE_SIDE] };
            for h in heights {
                for head in [format!(r#"width="{w}" height="{h}""#), format!(r#"viewBox="0 0 {w} {h}""#), format!(r#"width="100" height="100" viewBox="-{w} -{w} {w} {h}""#)] {
                    for &side in sides {
                        let _ = run(&format!("{head} body{n}"), format!("<svg {NS} {head}>{body}</svg>").into_bytes(), side);
                    }
                }
            }
        }
    }
}

#[test]
fn heavy_drawings_end_in_time() {
    let stop = r##"<linearGradient id="g"><stop offset="0"/><stop offset="1" stop-color="#f00"/></linearGradient>"##;
    let cases = [
        ("thousands of shapes", doc(&format!("{stop}{}", r##"<circle cx="50" cy="50" r="49" fill="url(#g)" opacity=".5"/>"##.repeat(19_000)))),
        ("many blurs", doc(&format!(r##"<filter id="f"><feGaussianBlur stdDeviation="1000"/></filter>{}"##, r##"<rect width="100" height="100" filter="url(#f)"/>"##.repeat(5000)))),
        ("long filter", doc(&format!(r##"<filter id="f">{}</filter><rect width="100" height="100" filter="url(#f)"/>"##, "<feOffset dx='1'/>".repeat(19_000)))),
        ("lighting", doc(&format!(r##"<filter id="f">{}</filter><rect width="100" height="100" filter="url(#f)"/>"##, "<feSpecularLighting><fePointLight z='9'/></feSpecularLighting>".repeat(200)))),
        ("huge path", doc(&format!(r#"<path d="M0 0{}"/>"#, "C9 9 90 9 50 50".repeat(300_000)))),
        ("huge arcs", doc(&format!(r#"<path d="M0 0{}"/>"#, "a50 50 0 1 1 1 1".repeat(200_000)))),
    ];
    for (name, svg) in cases {
        for side in [BUBBLE_SIDE, VIEWER_SIDE] {
            let _ = run(name, svg.clone().into_bytes(), side);
        }
    }
}

#[test]
fn malformed_and_oddly_encoded_input_never_panics() {
    let good = doc(r##"<defs><linearGradient id="g"><stop offset="0"/></linearGradient></defs><path d="M0 0h9v9z" fill="url(#g)" transform="rotate(3)"/>"##);
    for n in 0..good.len() {
        assert!(run("truncated", good.as_bytes()[..n].to_vec(), 64).is_err(), "{n}");
    }
    // every single byte replaced by a hostile one
    for n in 0..good.len() {
        for b in [0u8, b'<', b'"', b'&', 0xff] {
            let mut v = good.clone().into_bytes();
            v[n] = b;
            let _ = run("mutated", v, 64);
        }
    }
    let utf16: Vec<u8> = [0xfeff].into_iter().chain(good.encode_utf16()).flat_map(u16::to_le_bytes).collect();
    let cases: [(&str, Vec<u8>); 6] = [
        ("utf16", utf16),
        ("latin1", b"<?xml version='1.0' encoding='ISO-8859-1'?><svg xmlns='http://www.w3.org/2000/svg' width='1' height='1'><desc>\xe8</desc></svg>".to_vec()),
        ("gzip", vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3]),
        ("nul after", [good.as_bytes(), b"\0"].concat()),
        ("nul inside", doc("<desc>\0</desc>").into_bytes()),
        ("two roots", format!("{good}{good}").into_bytes()),
    ];
    for (name, bytes) in cases {
        assert!(run(name, bytes, 64).is_err(), "{name}");
    }
    assert!(run("utf8 bom", format!("\u{feff}{good}").into_bytes(), 64).is_ok());
    assert_eq!(run("too big", vec![b'<'; MAX_INPUT_BYTES + 1], 64).unwrap_err(), SvgError::InputTooLarge);
    for filler in [b'<', b'&', b'a', b'#', b'='] {
        assert!(run("filler at the size limit", vec![filler; MAX_INPUT_BYTES], 64).is_err());
    }
}

#[test]
fn flat_entity_expansion_is_refused() {
    let head = format!(r#"<!DOCTYPE svg [<!ENTITY a "{}">]>"#, "a".repeat(100_000));
    let refs = "&a;".repeat(2000); // 106 KB of input, 200 MB of text
    let accepted: Vec<&str> = [("text", format!("<desc>{refs}</desc>")), ("attribute", format!(r#"<g data-x="{refs}"/>"#))]
        .into_iter()
        .filter(|(name, body)| run(name, format!("{head}{}", doc(body)).into_bytes(), 64).is_ok())
        .map(|(name, _)| name)
        .collect();
    assert!(accepted.is_empty(), "200 MB expanded and accepted: {accepted:?}");
}

#[test]
fn entity_expansion_cannot_hide_behind_the_declarations() {
    let big = "a".repeat(100_000);
    let refs = "&a;".repeat(2000);
    for dtd in [
        format!(r#"<!ENTITY a "{big}<!ENTITY">"#), // the value holds the keyword
        format!(r#"<!ENTITY % a '{big}'>"#),       // the reader takes it as a general entity
        format!(r#"<!ENTITY a "{}"><!ENTITY b "{big}">"#, "&b;".repeat(200)),
    ] {
        let svg = format!("<!DOCTYPE svg [{dtd}]>{}", doc(&format!("<desc>{refs}</desc>")));
        assert_eq!(run("disguised entity", svg.into_bytes(), 64).unwrap_err(), SvgError::TooExpensive);
    }
}

/// Illustrator declares its namespaces (and sometimes styles) as entities.
#[test]
fn an_illustrator_export_with_entities_is_drawn() {
    let svg = r##"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd" [
    <!ENTITY ns_extend "http://ns.adobe.com/Extensibility/1.0/">
    <!ENTITY ns_ai "http://ns.adobe.com/AdobeIllustrator/10.0/">
    <!ENTITY ns_svg "http://www.w3.org/2000/svg">
    <!ENTITY ns_xlink "http://www.w3.org/1999/xlink">
    <!ENTITY st0 "fill:#f00;">
]>
<svg xmlns:x="&ns_extend;" xmlns:i="&ns_ai;" xmlns="&ns_svg;" xmlns:xlink="&ns_xlink;" width="10" height="10">
"##.to_owned()
        + r#"<rect width="10" height="10" style="&st0;"/>"#.repeat(2000).as_str()
        + "</svg>";
    let img = run("illustrator", svg.into_bytes(), 64).unwrap();
    assert_eq!(img.get_pixel(5, 5).0, [255, 0, 0, 255]);
}

/// The panic is caught by `render_svg` (the result is `Invalid`), but it is still reported by the panic hook.
#[test]
fn a_pattern_in_a_vanishing_drawing_does_not_panic() {
    static PANICKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    std::panic::set_hook(Box::new(|i| {
        if i.location().is_some_and(|l| l.file().contains("tiny-skia")) {
            PANICKED.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }));
    let svg = format!(r##"<svg {NS} width="1e-45" height="1e-45"><pattern id="p" width="50%" height="50%"><rect width="1" height="1"/></pattern><rect width="100%" height="100%" fill="url(#p)"/></svg>"##);
    let _ = run("vanishing pattern", svg.into_bytes(), 64);
    let boxed = format!(r##"<svg {NS} width="100" height="100" viewBox="0,0 1e-45 1e-45"><pattern id="p" width="50%" height="50%"><rect width="1" height="1"/></pattern><rect width="100%" height="100%" fill="url(#p)"/></svg>"##);
    let _ = run("vanishing viewBox", boxed.into_bytes(), 64);
    let _ = std::panic::take_hook();
    assert!(!PANICKED.load(std::sync::atomic::Ordering::SeqCst), "tiny-skia panicked");
}

/// usvg gives up on any cycle of `use` (its node limit), so the count that skips cycles hides nothing.
#[test]
fn a_use_cycle_is_refused_quickly() {
    for (rects, uses) in [(1, 0), (1, 1), (5000, 150)] {
        let svg = doc(&format!(r##"<defs><g id="a"><use href="#b"/>{}</g><g id="b"><use href="#a"/></g></defs>{}"##, r#"<rect width="100" height="100"/>"#.repeat(rects), r##"<use href="#b"/>"##.repeat(uses)));
        assert!(run("use cycle", svg.into_bytes(), 64).is_err());
    }
}
