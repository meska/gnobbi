//! The bubble of a received video: one download icon at most, a thumbnail (or a tile with the play badge) and never the bare word
//! «Video», and a tap on the download button that fetches, shows progress and then plays. Written RED on main for the video defects.
use super::*;
use crate::icons::Icon;
use egui::{ColorImage, Event, Pos2, PointerButton, RawInput, Rect, Shape, vec2};
use matrix_desktop::auto_download::{AutoDownload, Kind, Limit, Network};

thread_local! { pub(super) static FORCE_APPLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

const VIDEO_BYTES: u64 = 3_400_266;

#[test]
fn apple_video_bubble_opens_viewer_before_and_during_download() {
    FORCE_APPLE.set(true);
    for width in [436., 1280.] {
        for running in [None, Some(1 << 20)] {
            let case = Case { size: Some(VIDEO_BYTES), dims: Some((480, 270)), running, ..BARE };
            let tile = *run(case, width, None).tiles.first().unwrap();
            let f = run(case, width, Some(tile.center()));
            assert!(f.acts.picture.as_ref().is_some_and(|(_, video, _)| *video), "video must open the viewer: width={width}, running={running:?}");
            assert!(f.acts.fetch.is_none());
        }
    }
    FORCE_APPLE.set(false);
}

#[derive(Clone, Copy)]
struct Case {
    size: Option<u64>,
    dims: Option<(u32, u32)>,
    thumb: bool,
    /// In memory already (the download finished): no button any more.
    fetched: bool,
    /// Bytes received so far of a running download.
    running: Option<u64>,
    /// The in-app player already hands over pictures for it.
    playing: bool,
    /// Those pictures are upright (270x480) although the thumbnail lies on its side.
    upright: bool,
}

const BARE: Case = Case { size: None, dims: None, thumb: false, fetched: false, running: None, playing: false, upright: false };

struct Frame {
    texts: Vec<(String, Pos2)>,
    tiles: Vec<Rect>,
    /// Centres of the 14 pt discs: the fullscreen icon.
    discs: Vec<Pos2>,
    /// Image shapes (a thumbnail painted from a texture).
    pictures: usize,
    /// Where those textures are drawn.
    images: Vec<Rect>,
    acts: Acts,
}

impl Frame {
    fn glyphs(&self, icon: Icon) -> Vec<Pos2> {
        self.texts.iter().filter(|(t, _)| *t == icon.ch().to_string()).map(|(_, p)| *p).collect()
    }
}

/// Runs the bubble of one received video for a few frames; `click` presses and releases the primary button at that point in the last two.
fn run(case: Case, width: f32, click: Option<Pos2>) -> Frame {
    crate::mobile::FORCE_TOUCH.set(width < 600.);
    let ctx = crate::icons::test_context();
    crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
    let mut e = test_media("$video:fixture.invalid", matrix_engine::history::MediaKind::Video, "Video", case.size);
    e.attachment_name = Some("prova.mp4".into());
    {
        let media = e.media.as_mut().unwrap();
        media.dims = case.dims;
        media.thumb = case.thumb.then(|| "thumb-key".to_owned());
    }
    let id = matrix_domain::EventId::new("$video:fixture.invalid");
    let mut pictures = Pictures::new();
    if case.thumb {
        pictures.insert(id.clone(), ctx.load_texture("thumb", ColorImage::filled([480, 270], Color32::GRAY), Default::default()));
    }
    let mut last = None;
    let playing = case.playing.then(|| ctx.load_texture("playing", ColorImage::filled(if case.upright { [270, 480] } else { [480, 270] }, Color32::RED), Default::default()));
    for frame in 0..6 {
        let events = match (click, frame) {
            (Some(pos), 4) => vec![Event::PointerMoved(pos), Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Default::default() }],
            (Some(pos), 5) => vec![Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Default::default() }],
            _ => vec![],
        };
        let mut policy = AutoDownload::default();
        policy.set(Kind::Video, Network::Wifi, Limit::Mb1); // 3.4 MB is above it: held back behind the button
        let mut auto = AutoView { policy, net: Network::Wifi, ..Default::default() };
        if case.fetched { auto.fetched.insert(id.clone()); }
        let mut acts = Acts { auto: Some(auto), ..Default::default() };
        if let Some(texture) = &playing { acts.video_frames.insert(id.clone(), texture.clone()); }
        acts.transfer = case.running.map(|got| (id.clone(), got, case.size.or(Some(VIDEO_BYTES))));
        let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 600.))), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            row(ui, &e, &pictures, &Default::default(), &mut acts, None, (false, false), false, &[], &[], &matrix_desktop::LIGHT);
        });
        out.textures_delta.clear();
        let mut f = Frame { texts: Vec::new(), tiles: Vec::new(), discs: Vec::new(), pictures: 0, images: Vec::new(), acts };
        for s in &out.shapes {
            match &s.shape {
                Shape::Text(t) => f.texts.push((t.galley.text().to_owned(), t.pos + t.galley.rect.center().to_vec2())),
                Shape::Rect(r) if r.fill_texture_id() != egui::TextureId::default() => { f.pictures += 1; f.images.push(r.rect); }
                Shape::Rect(r) if r.corner_radius == CornerRadius::same(8) && r.rect.height() > 60. => f.tiles.push(r.rect),
                Shape::Mesh(_) => f.pictures += 1,
                Shape::Circle(c) if c.radius == 14. => f.discs.push(c.center),
                _ => {}
            }
        }
        last = Some(f);
    }
    last.unwrap()
}

fn bare_label_only(f: &Frame) -> bool {
    f.glyphs(Icon::Play).is_empty() && f.tiles.is_empty() && f.pictures == 0
}

#[test]
fn video_bubble_has_at_most_one_download_icon() {
    for width in [1280., 436.] {
        for (name, case) in [("no declared size", BARE), ("3.4 MB declared, held back", Case { size: Some(VIDEO_BYTES), ..BARE })] {
            let f = run(case, width, None);
            let icons = f.glyphs(Icon::DownloadSimple);
            assert!(icons.len() <= 1, "{name} at {width}: {} download icons at {icons:?}", icons.len());
        }
    }
}

#[test]
fn video_with_a_thumbnail_shows_it_with_the_play_badge() {
    for width in [1280., 436.] {
        let f = run(Case { size: Some(VIDEO_BYTES), dims: Some((480, 270)), thumb: true, fetched: true, ..BARE }, width, None);
        assert!(f.pictures > 0, "the thumbnail is drawn at {width}");
        assert_eq!(f.glyphs(Icon::Play).len(), 1, "play badge over the thumbnail at {width}");
    }
}

#[test]
fn video_without_a_thumbnail_is_a_tile_with_the_play_icon_never_the_word_video() {
    for width in [1280., 436.] {
        for (name, case) in [
            ("held back, nothing declared", BARE),
            ("held back, size declared", Case { size: Some(VIDEO_BYTES), ..BARE }),
            ("downloaded, nothing declared", Case { fetched: true, ..BARE }),
            ("downloaded, size declared", Case { size: Some(VIDEO_BYTES), fetched: true, ..BARE }),
        ] {
            let f = run(case, width, None);
            assert!(!bare_label_only(&f), "{name} at {width}: only the text {:?}", f.texts.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>());
            assert_eq!(f.glyphs(Icon::Play).len(), 1, "{name} at {width}: play icon on the tile");
        }
    }
}

#[test]
fn tap_on_the_download_pill_fetches_the_video() {
    for width in [1280., 436.] {
        let probe = run(BARE, width, None);
        let pill = *probe.glyphs(Icon::DownloadSimple).first().expect("a download pill");
        let f = run(BARE, width, Some(pill));
        assert_eq!(f.acts.fetch, Some((matrix_domain::EventId::new("$video:fixture.invalid"), Kind::Video)), "pill tap at {width}");
    }
}

#[cfg(not(any(target_os = "ios", target_os = "macos")))]
#[test]
fn tap_on_a_held_back_video_tile_starts_the_download_instead_of_an_empty_viewer() {
    for width in [1280., 436.] {
        let probe = run(Case { size: Some(VIDEO_BYTES), dims: Some((480, 270)), ..BARE }, width, None);
        let tile = *probe.tiles.first().expect("a tile");
        // The tile's own centre, away from the pill (top left) and the disc (bottom right).
        let f = run(Case { size: Some(VIDEO_BYTES), dims: Some((480, 270)), ..BARE }, width, Some(tile.center()));
        assert!(f.acts.fetch.is_some(), "a video not in memory fetches before the viewer shows it, at {width} (picture={:?})", f.acts.picture.is_some());
    }
}

#[test]
fn download_shows_progress_and_then_the_video_can_be_opened() {
    for width in [1280., 436.] {
        // Running: the pill carries the progress (a cross to cancel, bytes over total), not a help sentence.
        let f = run(Case { size: Some(VIDEO_BYTES), dims: Some((480, 270)), running: Some(1 << 20), ..BARE }, width, None);
        assert_eq!(f.glyphs(Icon::X).len(), 1, "cancel cross on the running pill at {width}");
        assert!(f.texts.iter().any(|(t, _)| t.contains("MB") || t.contains('%')), "progress text at {width}: {:?}", f.texts);
        // Done: the bubble is still a tile with play, and a tap on it opens the video.
        let done = Case { size: Some(VIDEO_BYTES), fetched: true, ..BARE };
        let f = run(done, width, None);
        let play = *f.glyphs(Icon::Play).first().expect("play badge after the download");
        let f = run(done, width, Some(play));
        let (_, video, _) = f.acts.picture.expect("the tap opens the video");
        assert!(video, "opened as a video at {width}");
    }
}

const DOWNLOADED: Case = Case { size: Some(VIDEO_BYTES), dims: Some((480, 270)), thumb: true, fetched: true, ..BARE };

#[test]
fn a_downloaded_video_on_screen_asks_to_play_and_one_held_back_does_not() {
    for width in [1280., 436.] {
        let id = matrix_domain::EventId::new("$video:fixture.invalid");
        assert_eq!(run(DOWNLOADED, width, None).acts.video_seen, [id], "downloaded at {width}");
        for (name, case) in [("held back", Case { fetched: false, ..DOWNLOADED }), ("running", Case { fetched: false, running: Some(1 << 20), ..DOWNLOADED })] {
            assert!(run(case, width, None).acts.video_seen.is_empty(), "{name} at {width}");
        }
    }
}

#[test]
fn a_playing_video_shows_its_picture_without_the_play_badge_and_keeps_the_fullscreen_icon() {
    for width in [1280., 436.] {
        let still = run(DOWNLOADED, width, None);
        let moving = run(Case { playing: true, ..DOWNLOADED }, width, None);
        assert_eq!(still.glyphs(Icon::Play).len(), 1, "the thumbnail has its badge at {width}");
        assert!(moving.glyphs(Icon::Play).is_empty() && moving.pictures > 0, "the playing picture has none at {width}");
        // The fullscreen icon (first) and the Save disc.
        assert_eq!(moving.discs.len(), 2, "fullscreen icon and save disc at {width}: {:?}", moving.discs);
        assert!(run(Case { fetched: false, ..DOWNLOADED }, width, None).discs.is_empty(), "no icons on a video not downloaded at {width}");
    }
}

#[test]
fn the_fullscreen_icon_and_a_tap_on_the_bubble_open_the_viewer_and_never_the_share_sheet() {
    for width in [1280., 436.] {
        let probe = run(Case { playing: true, ..DOWNLOADED }, width, None);
        let icon = probe.discs[0];
        // Inside the picture, away from the icon (top right) and the save disc (bottom right).
        let centre = Pos2::new(icon.x - 100., icon.y + 80.);
        for (what, at) in [("fullscreen icon", icon), ("bubble", centre)] {
            let f = run(Case { playing: true, ..DOWNLOADED }, width, Some(at));
            let (id, video, _) = f.acts.picture.clone().unwrap_or_else(|| panic!("{what} at {width} opens the viewer"));
            assert!(video && id.as_str() == "$video:fixture.invalid", "{what} at {width}");
            assert!(f.acts.share_file.is_none() && f.acts.open_file.is_none(), "{what} at {width} never shares");
        }
    }
}

#[test]
fn the_fullscreen_icon_stays_inside_the_window_and_apart_from_the_save_disc_when_the_window_turns_or_narrows() {
    // 800 is a phone turned on its side, 320 the narrowest window.
    for width in [1280., 800., 436., 320.] {
        let f = run(Case { playing: true, ..DOWNLOADED }, width, None);
        assert_eq!(f.discs.len(), 2, "fullscreen icon and save disc at {width}");
        for d in &f.discs {
            assert!(d.x - 14. >= 0. && d.x + 14. <= width && d.y - 14. >= 0., "a disc is cut by the window at {width}: {:?}", f.discs);
        }
        assert!(f.discs[0].distance(f.discs[1]) > 28., "the two discs do not overlap at {width}: {:?}", f.discs);
    }
}

/// A sender's thumbnail without the track's turn: once it plays, the bubble takes the shape of the played picture instead of squashing it.
#[test]
fn a_playing_video_keeps_its_own_proportions() {
    for width in [436., 1280.] {
        let case = Case { thumb: true, fetched: true, playing: true, upright: true, ..BARE };
        let picture = run(case, width, None).images[0];
        assert!((picture.width() / picture.height() - 270. / 480.).abs() < 0.01, "{width}: {picture:?}");
    }
}
