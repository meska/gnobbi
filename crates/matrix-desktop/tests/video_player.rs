use matrix_desktop::video_player::*;

fn vis(key: &str, downloaded: bool) -> Visible {
    Visible { key: key.into(), downloaded }
}
fn cmd(surface: Surface, key: &str, op: Op) -> Cmd {
    Cmd { surface, key: key.into(), op }
}
fn inline(key: &str, op: Op) -> Cmd {
    cmd(Surface::Inline, key, op)
}
fn fs(key: &str, op: Op) -> Cmd {
    cmd(Surface::Fullscreen, key, op)
}
const PREPARE_INLINE: Op = Op::Prepare { muted: true, looping: true };

/// A player with one visible, downloaded video that is already playing.
fn playing(key: &str) -> Players {
    let mut p = Players::new();
    p.sync(&[vis(key, true)]);
    p.loaded(Surface::Inline, key);
    p
}

#[test]
fn visible_downloaded_video_loads_muted_and_looping_with_its_thumbnail_until_it_plays() {
    let mut p = Players::new();
    assert_eq!(p.sync(&[vis("a", true)]), vec![inline("a", PREPARE_INLINE)]);
    assert_eq!(p.state("a"), PlayerState::Loading);
    assert!(p.thumbnail_visible("a"));
    assert_eq!(p.loaded(Surface::Inline, "a"), vec![inline("a", Op::Play)]);
    assert_eq!(p.state("a"), PlayerState::Playing);
    assert!(!p.thumbnail_visible("a"));
}

#[test]
fn a_video_not_downloaded_stays_idle_on_its_thumbnail() {
    let mut p = Players::new();
    assert_eq!(p.sync(&[vis("a", false)]), vec![]);
    assert_eq!(p.state("a"), PlayerState::Idle);
    assert!(p.thumbnail_visible("a"));
    // Once the download ends, the next sync starts it.
    assert_eq!(p.sync(&[vis("a", true)]), vec![inline("a", PREPARE_INLINE)]);
}

#[test]
fn syncing_again_changes_nothing() {
    let mut p = playing("a");
    assert_eq!(p.sync(&[vis("a", true)]), vec![]);
    assert_eq!(p.state("a"), PlayerState::Playing);
}

#[test]
fn a_video_leaving_the_screen_is_stopped_and_released() {
    let mut p = playing("a");
    assert_eq!(p.sync(&[]), vec![inline("a", Op::Release)]);
    assert_eq!(p.state("a"), PlayerState::Idle);
    assert!(p.thumbnail_visible("a"));
}

#[test]
fn a_video_leaving_while_still_loading_is_released_and_a_late_load_is_ignored() {
    let mut p = Players::new();
    p.sync(&[vis("a", true)]);
    assert_eq!(p.sync(&[]), vec![inline("a", Op::Release)]);
    assert_eq!(p.loaded(Surface::Inline, "a"), vec![]);
    assert_eq!(p.state("a"), PlayerState::Idle);
}

#[test]
fn at_most_three_videos_are_active_the_first_visible_ones_win() {
    let mut p = Players::new();
    let list: Vec<_> = ["a", "b", "c", "d"].iter().map(|k| vis(k, true)).collect();
    let cmds = p.sync(&list);
    assert_eq!(cmds.len(), MAX_ACTIVE);
    assert_eq!(MAX_ACTIVE, 3);
    assert_eq!(p.state("d"), PlayerState::Idle);
    // `a` scrolls away: the freed slot goes to `d`.
    let cmds = p.sync(&list[1..]);
    assert_eq!(cmds, vec![inline("a", Op::Release), inline("d", PREPARE_INLINE)]);
}

#[test]
fn a_failed_video_shows_its_thumbnail_and_is_not_retried_in_a_loop() {
    let mut p = Players::new();
    p.sync(&[vis("a", true)]);
    p.failed(Surface::Inline, "a");
    assert_eq!(p.state("a"), PlayerState::Error);
    assert!(p.thumbnail_visible("a"));
    assert_eq!(p.sync(&[vis("a", true)]), vec![]);
    // Leaving and coming back tries again.
    p.sync(&[]);
    assert_eq!(p.sync(&[vis("a", true)]), vec![inline("a", PREPARE_INLINE)]);
}

#[test]
fn an_inline_video_that_ends_loops_and_keeps_playing() {
    let mut p = playing("a");
    assert_eq!(p.ended(Surface::Inline, "a"), vec![inline("a", Op::Seek(0.0)), inline("a", Op::Play)]);
    assert_eq!(p.state("a"), PlayerState::Playing);
}

#[test]
fn reduce_motion_means_no_autoplay_and_stops_what_is_playing() {
    let mut p = Players::new();
    p.set_reduce_motion(true);
    assert_eq!(p.sync(&[vis("a", true)]), vec![]);
    assert_eq!(p.state("a"), PlayerState::Idle);
    assert!(p.thumbnail_visible("a"));

    let mut p = playing("b");
    p.set_reduce_motion(true);
    assert_eq!(p.sync(&[vis("b", true)]), vec![inline("b", Op::Release)]);
    assert!(p.thumbnail_visible("b"));
    p.set_reduce_motion(false);
    assert_eq!(p.sync(&[vis("b", true)]), vec![inline("b", PREPARE_INLINE)]);
}

#[test]
fn reduce_motion_still_lets_the_user_open_the_fullscreen() {
    let mut p = Players::new();
    p.set_reduce_motion(true);
    assert_eq!(p.tap(Tap::Bubble, "a"), Some(Action::OpenFullscreen("a".into())));
    assert_eq!(p.open_fullscreen("a"), vec![fs("a", Op::Prepare { muted: false, looping: false })]);
}

#[test]
fn opening_the_fullscreen_stops_the_inline_players_and_starts_with_sound() {
    let mut p = playing("a");
    let cmds = p.open_fullscreen("a");
    assert_eq!(cmds, vec![inline("a", Op::Release), fs("a", Op::Prepare { muted: false, looping: false })]);
    assert_eq!(p.state("a"), PlayerState::Idle);
    assert_eq!(p.fullscreen_key(), Some("a"));
    assert_eq!(p.loaded(Surface::Fullscreen, "a"), vec![fs("a", Op::Play)]);
    let v = p.fullscreen_view().unwrap();
    assert_eq!(v.state, PlayerState::Playing);
    assert!(!v.muted);
}

#[test]
fn while_the_fullscreen_is_open_no_inline_player_starts() {
    let mut p = Players::new();
    p.open_fullscreen("a");
    assert_eq!(p.sync(&[vis("a", true), vis("b", true)]), vec![]);
}

#[test]
fn closing_the_fullscreen_releases_it_and_lets_the_inline_ones_restart() {
    let mut p = playing("a");
    p.open_fullscreen("a");
    p.loaded(Surface::Fullscreen, "a");
    assert_eq!(p.close_fullscreen(), vec![fs("a", Op::Release)]);
    assert_eq!(p.fullscreen_key(), None);
    assert!(p.fullscreen_view().is_none());
    assert_eq!(p.sync(&[vis("a", true)]), vec![inline("a", PREPARE_INLINE)]);
    assert_eq!(p.close_fullscreen(), vec![]);
}

#[test]
fn fullscreen_controls_play_pause_mute_and_seek() {
    let mut p = Players::new();
    p.open_fullscreen("a");
    p.loaded(Surface::Fullscreen, "a");
    p.progress("a", 2.0, 10.0);

    assert_eq!(p.fullscreen_toggle_play(), vec![fs("a", Op::Pause)]);
    assert_eq!(p.fullscreen_view().unwrap().state, PlayerState::Paused);
    assert_eq!(p.fullscreen_toggle_play(), vec![fs("a", Op::Play)]);
    assert_eq!(p.fullscreen_view().unwrap().state, PlayerState::Playing);

    assert_eq!(p.fullscreen_toggle_mute(), vec![fs("a", Op::SetMuted(true))]);
    assert!(p.fullscreen_view().unwrap().muted);
    assert_eq!(p.fullscreen_toggle_mute(), vec![fs("a", Op::SetMuted(false))]);

    assert_eq!(p.fullscreen_seek(4.0), vec![fs("a", Op::Seek(4.0))]);
    assert_eq!(p.fullscreen_view().unwrap().position, 4.0);
    // The bar never goes outside the video.
    assert_eq!(p.fullscreen_seek(99.0), vec![fs("a", Op::Seek(10.0))]);
    assert_eq!(p.fullscreen_seek(-3.0), vec![fs("a", Op::Seek(0.0))]);
    let v = p.fullscreen_view().unwrap();
    assert_eq!((v.position, v.duration), (0.0, 10.0));
}

#[test]
fn fullscreen_does_not_loop_it_stops_at_the_end_and_play_restarts() {
    let mut p = Players::new();
    p.open_fullscreen("a");
    p.loaded(Surface::Fullscreen, "a");
    p.progress("a", 10.0, 10.0);
    assert_eq!(p.ended(Surface::Fullscreen, "a"), vec![]);
    assert_eq!(p.fullscreen_view().unwrap().state, PlayerState::Paused);
    assert_eq!(p.fullscreen_toggle_play(), vec![fs("a", Op::Seek(0.0)), fs("a", Op::Play)]);
    assert_eq!(p.fullscreen_view().unwrap().state, PlayerState::Playing);
}

#[test]
fn a_fullscreen_that_fails_reports_the_error_and_can_still_be_closed() {
    let mut p = Players::new();
    p.open_fullscreen("a");
    p.failed(Surface::Fullscreen, "a");
    assert_eq!(p.fullscreen_view().unwrap().state, PlayerState::Error);
    assert_eq!(p.fullscreen_toggle_play(), vec![]);
    assert_eq!(p.close_fullscreen(), vec![fs("a", Op::Release)]);
}

#[test]
fn tapping_the_bubble_or_the_fullscreen_icon_opens_the_fullscreen_never_the_share_sheet() {
    let p = Players::new();
    assert_eq!(p.tap(Tap::Bubble, "a"), Some(Action::OpenFullscreen("a".into())));
    assert_eq!(p.tap(Tap::FullscreenIcon, "a"), Some(Action::OpenFullscreen("a".into())));
    assert_eq!(p.tap(Tap::ShareIcon, "a"), Some(Action::OpenShare("a".into())));
}

#[test]
fn a_tap_on_a_bubble_in_the_fullscreen_does_nothing() {
    let mut p = Players::new();
    p.open_fullscreen("a");
    assert_eq!(p.tap(Tap::Bubble, "a"), None);
    assert_eq!(p.tap(Tap::ShareIcon, "a"), Some(Action::OpenShare("a".into())));
}

fn phone() -> Players {
    let mut p = Players::new();
    p.set_start_muted(true);
    p
}

fn muted(p: &Players) -> bool {
    p.fullscreen_view().unwrap().muted
}

#[test]
fn a_video_opened_on_a_phone_starts_muted_and_the_button_toggles() {
    let mut p = phone();
    assert_eq!(p.open_fullscreen("a"), vec![fs("a", Op::Prepare { muted: true, looping: false })]);
    assert!(muted(&p));
    assert_eq!(p.fullscreen_toggle_mute(), vec![fs("a", Op::SetMuted(false))]);
    assert!(!muted(&p));
    assert_eq!(p.fullscreen_toggle_mute(), vec![fs("a", Op::SetMuted(true))]);
    assert!(muted(&p));
}

#[test]
fn sound_lasts_only_for_the_video_being_watched() {
    let mut p = phone();
    p.open_fullscreen("a");
    p.fullscreen_toggle_mute();
    p.open_fullscreen("b");
    assert!(muted(&p), "another video");
    p.fullscreen_toggle_mute();
    p.close_fullscreen();
    p.open_fullscreen("b");
    assert!(muted(&p), "the same video, opened again");
}

#[test]
fn going_to_the_system_fullscreen_and_back_keeps_the_sound_as_it_was_left() {
    let mut p = phone();
    p.open_fullscreen("a");
    for player_muted in [true, false, true] {
        // The return reports what the player says, which the system controls may have changed.
        p.fullscreen_set_muted(player_muted);
        assert_eq!(muted(&p), player_muted);
    }
    p.close_fullscreen();
    p.fullscreen_set_muted(false);
    assert!(p.fullscreen_view().is_none(), "a late report reopens nothing");
}

#[test]
fn a_muted_video_leaves_other_apps_audio_alone() {
    assert_eq!(audio_session(true), AudioSession::Ambient);
    assert_eq!(audio_session(false), AudioSession::Playback);
}

#[test]
fn a_video_held_by_a_scroll_gets_play_again_when_the_list_stops() {
    let mut p = playing("a");
    p.set_scrolling(true);
    assert_eq!(p.sync(&[vis("a", true)]), vec![inline("a", Op::Pause)]);
    p.set_scrolling(false);
    assert_eq!(p.sync(&[vis("a", true)]), vec![inline("a", Op::Play)]);
    assert_eq!(p.state("a"), PlayerState::Playing);
}

#[test]
fn a_video_that_finishes_loading_during_a_scroll_stays_paused_until_it_stops() {
    let mut p = Players::new();
    p.sync(&[vis("a", true)]);
    p.set_scrolling(true);
    assert_eq!(p.loaded(Surface::Inline, "a"), vec![]);
    assert_eq!(p.state("a"), PlayerState::Paused);
    p.set_scrolling(false);
    assert_eq!(p.sync(&[vis("a", true)]), vec![inline("a", Op::Play)]);
}

#[test]
fn opening_the_viewer_during_a_scroll_releases_the_paused_bubble() {
    let mut p = playing("a");
    p.set_scrolling(true);
    p.sync(&[vis("a", true)]);
    assert_eq!(p.open_fullscreen("a"), vec![inline("a", Op::Release), fs("a", Op::Prepare { muted: false, looping: false })]);
}

#[test]
fn reduce_motion_switched_on_during_a_scroll_releases_the_bubbles() {
    let mut p = playing("a");
    p.set_scrolling(true);
    p.sync(&[vis("a", true)]);
    p.set_reduce_motion(true);
    assert_eq!(p.sync(&[vis("a", true)]), vec![inline("a", Op::Release)]);
}

#[test]
fn during_a_scroll_a_video_in_view_keeps_its_player_even_when_others_outrank_it() {
    let mut p = Players::new();
    let list: Vec<_> = ["d", "a", "b", "c"].iter().map(|k| vis(k, true)).collect();
    p.sync(&list[1..]);
    for k in ["a", "b", "c"] {
        p.loaded(Surface::Inline, k);
    }
    p.set_scrolling(true);
    assert_eq!(p.sync(&list), ["a", "b", "c"].map(|k| inline(k, Op::Pause)));
    assert_eq!(p.state("c"), PlayerState::Paused);
    p.set_scrolling(false);
    assert_eq!(p.sync(&list), vec![inline("c", Op::Release), inline("d", PREPARE_INLINE), inline("a", Op::Play), inline("b", Op::Play)]);
}

fn opened(volume: u8) -> Players {
    let mut p = Players::new();
    p.set_start_volume(volume);
    p.open_fullscreen("a");
    p
}
fn sound(p: &Players) -> (bool, u8) {
    let v = p.fullscreen_view().unwrap();
    (v.muted, v.volume)
}

#[test]
fn the_volume_scales_the_player_and_the_next_video_opens_with_it() {
    let mut p = opened(100);
    assert_eq!(p.fullscreen_set_volume(40), vec![fs("a", Op::SetVolume(40))]);
    assert_eq!(sound(&p), (false, 40));
    assert!(p.fullscreen_set_volume(40).is_empty(), "nothing changed");
    p.set_start_volume(40);
    assert_eq!(p.open_fullscreen("b").last(), Some(&fs("b", Op::SetVolume(40))));
    assert_eq!(sound(&p), (false, 40));
}

#[test]
fn mute_and_unmute_bring_the_volume_back() {
    let mut p = opened(30);
    assert_eq!(p.fullscreen_toggle_mute(), vec![fs("a", Op::SetMuted(true))]);
    assert_eq!(sound(&p), (true, 30));
    assert_eq!(p.fullscreen_toggle_mute(), vec![fs("a", Op::SetMuted(false))]);
    assert_eq!(sound(&p), (false, 30));
}

#[test]
fn zero_mutes_keeping_the_level_and_raising_it_unmutes() {
    let mut p = opened(70);
    assert_eq!(p.fullscreen_set_volume(0), vec![fs("a", Op::SetMuted(true))]);
    assert_eq!(sound(&p), (true, 70));
    assert_eq!(p.fullscreen_set_volume(20), vec![fs("a", Op::SetVolume(20)), fs("a", Op::SetMuted(false))]);
    assert_eq!(sound(&p), (false, 20));
}
