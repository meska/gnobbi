//! No text, pill or badge of these screens is smaller than the shared secondary size (`metrics::get().secondary`).
const FILES: [&str; 9] = ["list.rs", "rows.rs", "media_cards.rs", "poll.rs", "link_card.rs", "live_location.rs", "devices.rs", "share_sheet.rs", "tiles.rs"];

#[test]
fn no_hand_written_text_size_of_eleven_points() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/bin/gnobbi");
    let mut found = Vec::new();
    for file in FILES.into_iter().chain(["place.rs", "map_pick.rs", "location.rs"]) {
        let source = std::fs::read_to_string(dir.join(file)).expect("source");
        for (n, line) in source.lines().enumerate() {
            if ["size(11", "proportional(11", "credit(ui, 11"].iter().any(|small| line.contains(small)) {
                found.push(format!("{file}:{}", n + 1));
            }
        }
    }
    assert!(found.is_empty(), "text under the secondary size: {found:?}");
}
