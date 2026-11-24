//! Runs one share send and prints the event id, ms and peak footprint. usage: share_probe <data_dir> <tag> <pass> <room> <file> <mime> [caption]
use std::path::Path;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let t = std::time::Instant::now();
    let dir = Path::new(&a[1]).join(gnobbi_nse::store_path(&a[2]).expect("tag"));
    let name = Path::new(&a[5]).file_name().unwrap().to_string_lossy().into_owned();
    let r = gnobbi_nse::send_image(&dir, &a[3], &a[4], Path::new(&a[5]), &name, &a[6], a.get(7).map(String::as_str));
    println!("{r:?} ms={} peak_kb={}", t.elapsed().as_millis(), gnobbi_nse_peak() / 1024);
}

fn gnobbi_nse_peak() -> u64 {
    gnobbi_nse::gnobbi_nse_peak_footprint()
}
