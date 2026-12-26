//! The SVG child process against the real app binary. Desktop only, like the child.
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::{
    ViewRequests,
    media::MediaError,
    media_sdk::{LARGE_VIEW_SIDE, decode_within},
    svg_raster::{BUBBLE_SIDE, MAX_INPUT_BYTES, VIEWER_SIDE, render_svg},
    svg_sandbox::{self, KILL_AFTER},
};
use std::{
    process::Command,
    time::{Duration, Instant},
};

const APP: &str = env!("CARGO_BIN_EXE_gnobbi");
const SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><rect width="150" height="100" fill="#f00" fill-opacity="0.5"/></svg>"##;

fn child(side: &str) -> Command {
    let mut command = Command::new(APP);
    command.args(["--svg-raster", side]).env_clear();
    command
}

#[test]
fn the_child_draws_the_same_picture_as_the_library() {
    for side in [BUBBLE_SIDE, VIEWER_SIDE] {
        let got = svg_sandbox::render_in_child(child(&side.to_string()), side, SVG.to_vec(), KILL_AFTER).unwrap();
        assert_eq!(got, render_svg(SVG, side).unwrap(), "side {side}");
    }
    let big = vec![b' '; MAX_INPUT_BYTES + 1];
    assert!(matches!(svg_sandbox::render_in_child(child("512"), 512, big, KILL_AFTER), Err(MediaError::TooLarge)));
    // any other side is not a drawing
    assert!(matches!(svg_sandbox::render_in_child(child("4096"), 4096, SVG.to_vec(), KILL_AFTER), Err(MediaError::InvalidImage)));
}

/// 511 bytes that keep the style matcher busy far longer than anyone waits (each extra `g ` multiplies the time by 4-5).
fn endless() -> Vec<u8> {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="100" height="100"><style>x{{y:"{{"}} nope g g g g g g g g g rect{{fill:red}}</style>{}<rect width="1" height="1"/>{}</svg>"#,
        "<g>".repeat(44),
        "</g>".repeat(44)
    )
    .into_bytes()
}

#[tokio::test]
async fn an_svg_that_never_ends_is_killed_and_the_next_one_is_drawn() {
    svg_sandbox::set_program(APP.into());
    let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!svg:fixture") };
    let mut views = ViewRequests::new();
    let tag = views.start(scope).unwrap();
    let hostile = endless();
    assert_eq!(hostile.len(), 511);

    let began = Instant::now();
    let r = decode_within(hostile, "image/svg+xml", &tag, (320, 240)).await;
    assert!(matches!(r, Err(MediaError::InvalidImage)), "{:?}", r.map(|p| (p.width, p.height)));
    // The slot is held until the child is dead: in a release build that is before the caller gave up.
    let drawn = loop {
        match decode_within(SVG.to_vec(), "image/svg+xml", &tag, (LARGE_VIEW_SIDE, LARGE_VIEW_SIDE)).await {
            Err(MediaError::Failed) if cfg!(debug_assertions) && began.elapsed() < KILL_AFTER => continue,
            drawn => break drawn.unwrap(),
        }
    };
    assert_eq!((drawn.width, drawn.height), (VIEWER_SIDE, VIEWER_SIDE / 2));
    assert!(began.elapsed() < KILL_AFTER + Duration::from_secs(10), "{:?}", began.elapsed());
    eprintln!("killed and drawn again after {:?}", began.elapsed());
}

/// The `hog` side exists in debug builds only.
#[cfg(all(debug_assertions, any(target_os = "linux", target_os = "macos")))]
#[test]
fn a_child_over_its_memory_limit_dies() {
    let began = Instant::now();
    let status = child("hog").status().unwrap();
    assert!(!status.success(), "2 GiB were granted: {status}");
    assert!(began.elapsed() < KILL_AFTER, "it was the clock, not the memory: {:?}", began.elapsed());
    assert!(matches!(svg_sandbox::render_in_child(child("hog"), 512, SVG.to_vec(), KILL_AFTER), Err(MediaError::InvalidImage)));
}
