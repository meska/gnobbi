#![recursion_limit = "256"]
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! Gnobbi, egui frontend. S1: shell with the saved theme and accent, window identity and the
//! single-instance gate (same profile, never two processes on it).
use list::rgb;
use matrix_desktop::i18n;
use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke, ViewportBuilder, Visuals};
use matrix_desktop::{
    AppDirs, DesignTokens, FormStatus, Platform, Preferences, Theme,
    app_id::{APP_ID, TITLE},
};
use matrix_engine::RoomSyncStatus;
use std::time::Duration;

mod about;
mod cache_rows;
mod error_bar;
mod frame_times;
mod layout_boxes;
mod sync_state;
mod password;
#[cfg(any(target_os = "android", test))]
mod paste_menu;
#[cfg(test)]
mod ios_text_touch_tests;
mod email;
mod ignored;
mod forgot;
mod chat_window;
mod accounts;
mod animation;
mod attach;
mod autofill;
mod gallery;
mod avatar;
mod avatar_editor;
mod camera;
mod pick;
#[cfg(test)]
mod picker_tests;
#[cfg(test)]
mod account_title_tests;
mod choice_sheet;
mod composer;
mod composer_state;
mod dialog;
mod mention_popup;
mod customize;
mod devices;
mod dir;
mod explore;
mod emoji_picker;
mod calendar;
#[cfg(feature = "calls")]
mod calls;
#[cfg(feature = "calls")]
mod group_calls;
#[cfg(feature = "calls")]
mod call_audio;
#[cfg(feature = "calls")]
mod call_test;
mod forward_picker;
mod pinned;
mod thread_list;
mod page;
#[cfg(target_os = "linux")]
mod desktop_entry;
mod highlight;
mod icons;
mod info;
mod invite;
mod knocks;
mod join;
mod layout;
mod link_card;
mod link_route;
mod list;
mod loading;
mod location;
mod map_pick;
mod members;
mod report;
mod upgrade;
mod media_cards;
mod renderer;
#[cfg(test)]
mod members_bench;
mod message_hits;
mod metrics;
mod mobile;
#[cfg(target_os = "ios")]
mod native_video;
mod network;
mod push_choice;
mod newchat;
mod place;
mod live_location;
mod tiles;
mod map_view;
mod poll;
mod poll_votes;
mod rail;
#[cfg(test)]
mod focus_tests;
#[cfg(test)]
mod signin_tests;
#[cfg(test)]
mod exact_fields_tests;
#[cfg(test)]
mod nav_opacity_tests;
#[cfg(test)]
mod stacked_page_tests;
#[cfg(test)]
mod offline_line_tests;
#[cfg(test)]
mod menu_place_tests;
mod reactions;
mod rows;
mod roomedit;
mod space;
mod stickers;
mod screen_awake;
#[cfg(any(debug_assertions, feature = "test-hooks"))]
mod scroll_bench;
mod scroll_keys;
mod secret_clip;
mod session;
mod shared;
mod suspend;
#[cfg(target_os = "ios")]
mod suggestions;
#[cfg(test)]
mod unread_synapse_test;
mod settings;
// Not opened by a release build until the incoming share is wired to it.
mod share_sheet;
mod share_flow;
mod status_pill;
mod timeline;
mod update_button;
mod gnome_offer;
mod verify;
mod touch_list;
mod touch_menu;
#[cfg(feature = "stt-whisper")]
mod transcription;
#[cfg(feature = "stt-whisper")]
mod speech_job;
#[cfg(feature = "mt-local")]
mod msg_translate;
mod video_ui;
mod viewer;
mod wallpaper;
use session::Session;

/// Above the composer: the translation bar (models, draft), and what the composer's button shows.
#[cfg(feature = "mt-local")]
fn translate_before(ui: &mut egui::Ui, s: &mut Session, prefs: &Preferences, dirs: Option<&AppDirs>, t: &DesignTokens) {
    let room = s.draft_scope.clone();
    if let (Some(room), Some(dirs)) = (&room, dirs)
        && let Some(bar) = s.translate.bar(dirs, room)
        && let Some(press) = msg_translate::show_bar(ui, &bar, t)
    {
        match press {
            msg_translate::Press::Download => s.translate.download(dirs, room),
            msg_translate::Press::Cancel => s.translate.cancel(),
        }
        ui.ctx().request_repaint();
    }
    let last = room.and_then(|r| prefs.translate_out.get(r.room_id.as_str())).and_then(|code| msg_translate::served(code));
    let state = composer::Translate { translated: s.draft_is_translated(), last };
    ui.data_mut(|d| d.insert_temp(egui::Id::new(composer::TRANSLATE), state));
}

/// What the composer's «Translate» was asked for; the language is remembered for the room.
#[cfg(feature = "mt-local")]
fn translate_after(ctx: &egui::Context, s: &mut Session, prefs: &mut Preferences, dirs: Option<&AppDirs>) {
    let id = egui::Id::new(composer::TRANSLATE_ACT);
    let asked = ctx.data_mut(|d| { let act = d.get_temp::<composer::TranslateAct>(id); d.remove::<composer::TranslateAct>(id); act });
    let Some(act) = asked else { return };
    match act {
        composer::TranslateAct::Original => s.restore_draft(),
        composer::TranslateAct::To(code) => {
            s.translate_draft(code, ctx);
            if let Some(room) = s.draft_scope.as_ref().map(|r| r.room_id.as_str().to_owned()) {
                prefs.translate_out.insert(room, code.to_owned());
                if let Some(dirs) = dirs {
                    let out = prefs.translate_out.clone();
                    Preferences::update_later(dirs, move |p| p.translate_out = out, |e| matrix_domain::qeprintln!("translation language not saved: {e}"));
                }
            }
        }
    }
    ctx.request_repaint();
}

/// Avatar fallback colour (identity, not theme).
pub const AVATAR: u32 = matrix_desktop::AVATAR_FALLBACK;

/// File in the data folder with the profile folder of the account on screen.
const LAST_ACCOUNT: &str = "last_account";

/// egui visuals from the shared design tokens.
fn visuals(t: &DesignTokens, dark: bool) -> Visuals {
    let mut v = if dark { Visuals::dark() } else { Visuals::light() };
    v.panel_fill = rgb(t.timeline);
    v.window_fill = rgb(t.surface);
    v.extreme_bg_color = rgb(t.input);
    v.faint_bg_color = rgb(t.surface);
    v.override_text_color = Some(rgb(t.text));
    v.hyperlink_color = rgb(t.accent);
    v.selection.bg_fill = rgb(t.selection);
    v.selection.stroke = Stroke::new(1., rgb(t.text));
    v.error_fg_color = rgb(t.error);
    v.widgets.noninteractive.bg_fill = rgb(t.surface);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1., rgb(t.border));
    v.widgets.inactive.bg_fill = rgb(t.input);
    v.widgets.inactive.weak_bg_fill = rgb(t.input);
    v.widgets.hovered.bg_fill = rgb(t.selected);
    v.widgets.hovered.weak_bg_fill = rgb(t.selected);
    v.widgets.active.bg_fill = rgb(t.selected);
    v.widgets.active.weak_bg_fill = rgb(t.selected);
    v.widgets.open.bg_fill = rgb(t.selected);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(10);
    v
}

/// An account that is not on screen: its profile folder and its live session.
struct Parked<S = Session> {
    root: std::path::PathBuf,
    session: S,
    recorded: bool,
}

/// Below this the window is one column; the chat needs ≥360 next to the rail.
const MIN_WIDTH: f32 = 436.;
const MIN_HEIGHT: f32 = 420.;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Side { Member, Info, Search, Thread }

/// One column: the side panel drawn in place of the chat, which is also the one «back» closes.
fn side_on_top(info: bool, member: bool, search: bool, thread: bool) -> Option<Side> {
    if info && member { Some(Side::Member) } else if info { Some(Side::Info) } else if search { Some(Side::Search) } else if thread { Some(Side::Thread) } else { None }
}

fn list_max_width(window_width: f32) -> f32 { (window_width - MIN_WIDTH).clamp(240., 600.) }

/// Writes `share-index.json` (see gnobbi-share) for the accounts that already know their store tag (the others keep what they
/// had), and deletes the share suggestions of what is gone. `suggest`: previews and notifications are both shown.
#[cfg(target_os = "ios")]
fn publish_share_index(data: &std::path::Path, accounts: &[(&Session, &std::path::Path)], suggest: bool, pictures: &mut suggestions::Pictures) {
    let rooms: Vec<Vec<matrix_engine::RoomSummary>> = accounts.iter().map(|(s, _)| s.sidebar.rooms().iter().map(|r| matrix_engine::RoomSummary {
        scope: r.scope.clone(), name: r.name.clone(), unread: 0,
        info: r.info.clone(),
    }).collect()).collect();
    let tags: Vec<Option<String>> = accounts.iter().map(|(s, root)| suggestions::tag(data, root, s)).collect();
    let secrets: Vec<_> = accounts.iter().zip(&tags).map(|((s, _), tag)| suggestions::secret(data, s, tag.as_deref()?)).collect();
    let index: Vec<_> = accounts.iter().zip(&rooms).zip(&tags).zip(&secrets).filter_map(|((((s, _), rooms), tag), secret)| Some(gnobbi_share::IndexAccount { tag: tag.as_deref()?, label: &s.account_name, rooms, loaded: s.room_list_arrived(), secret: secret.as_ref().map(|s| s.as_str()), avatar: s.verification.as_ref().and_then(|v| v.profile_avatar()) })).collect();
    let written = gnobbi_share::write_index(data, &index, suggest, &pictures.ready);
    pictures.published();
    if let Ok(published) = &written {
        for (tag, mxc) in &published.missing {
            if let Some(((s, _), _)) = accounts.iter().zip(&tags).find(|(_, t)| t.as_deref() == Some(tag.as_str())) {
                pictures.ask(s, mxc);
            }
        }
    }
    match written.map(|p| p.gone) {
        Ok(Some(gone)) if suggest => suggestions::forget(&gone),
        Ok(_) => suggestions::forget_all(),
        Err(e) => {
            eprintln!("share index: {e}");
            // Without a current index nothing can be checked: keep no suggestion that should be gone.
            suggestions::forget_all();
        }
    }
}

struct App {
    prefs: Preferences,
    dirs: Option<AppDirs>,
    /// Narrow window only: the room list replaces the chat while true.
    list_open: bool,
    /// The slide between the chat and the list in one column.
    nav: mobile::Nav,
    rail: rail::State,
    /// Catalog id of the shown account (the rail layout is stored under it), with the profile folder it was read for.
    rail_account: Option<(std::path::PathBuf, u64)>,
    /// Profile folder this window runs on, and whether its login is already in the catalog.
    root: std::path::PathBuf,
    recorded: bool,
    /// The other accounts of the catalog, running at the same time as the shown one (own worker, own notifications).
    parked: Vec<Parked>,
    /// The merged chat list of «Non lette» / «Tutte le chat» over every account, and the room a click on another account's row chose.
    merged: matrix_desktop::UnifiedList,
    merged_open: Option<(usize, matrix_domain::RoomScope)>,
    /// A message of another account chosen in the merged list's «Messaggi».
    merged_hit: Option<(usize, matrix_engine::operations::MessageHit)>,
    /// iOS: what the share extension's room index was last written for (sidebar revision, list arrived, account name, catalog id and suggestions on, per account).
    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    share_key: Vec<(u64, bool, String, Option<u64>, Option<String>, bool)>,
    /// iOS: the chat pictures on their way to that index.
    #[cfg(target_os = "ios")]
    share_pictures: suggestions::Pictures,
    trust: Option<Vec<u8>>,
    /// A parked account to bring forward at the end of the frame (a click on one of its notifications).
    wake: Option<usize>,
    tray: Option<TrayHandle>,
    /// macOS: the menu bar, built on the first frame (winit installs its own after launch) and kept alive here.
    #[cfg(target_os = "macos")]
    /// The macOS menu bar and the language it was built in: it is rebuilt when the language changes (hot switch).
    menubar: Option<(tray_icon::menu::Menu, &'static str)>,
    insets: mobile::Insets,
    quitting: bool,
    window_visible: bool,
    /// Last total sent to the Windows taskbar overlay.
    overlay_total: Option<u32>,
    /// Linux: the same total on the launcher icon (dock, task manager).
    #[cfg(target_os = "linux")]
    launcher: matrix_desktop::launcher_badge::LauncherBadge,
    new_form: newchat::Form,
    device_fields: devices::Fields,
    password_fields: password::Fields,
    /// A change was handed to the engine and the dialog has not failed: when it closes, the change went through.
    password_sent: bool,
    email_fields: email::Fields,
    account_form: accounts::Form,
    poll_form: poll::Form,
    confirm: Option<&'static str>,
    /// «Esci» on an account: the confirmation and what follows it.
    sign_out: Option<accounts::SignOut>,
    theme: Theme,
    tokens: DesignTokens,
    /// What `visuals` was last built for: rebuilt only when it changes.
    applied: Option<(Option<u64>, Theme, u32, matrix_desktop::TextSize, matrix_desktop::Density, u32, u32)>,
    /// OS text scale (1.0 when unknown), read at start and when the window regains focus.
    system_scale: f32,
    was_focused: bool,
    /// The colour the open viewer gave the system bars; `None`: the usual ones.
    viewer_bars: Option<Color32>,
    was_away: bool,
    session: Option<Session>,
    /// Test hook: GNOBBI_EGUI_SHOT=<file.png> saves what the window paints after a few frames and exits.
    shot: Option<(std::path::PathBuf, std::time::Instant)>,
    /// Test hook: GNOBBI_EGUI_LOGIN=<json {homeserver,user,password,phrase?}> signs in by itself (disposable servers only).
    auto_login: Option<serde_json::Value>,
    /// The login hook submits once per account, not on every frame (an error leaves the form on its prompt).
    login_sent: bool,
    shot_sent: bool,
    /// The «Frame times» overlay: `Some` only while debug mode and its switch are both on.
    frame_times: Option<frame_times::FrameTimes>,
    pending_link: Option<(matrix_domain::MatrixLink, std::time::Instant)>,
    pending_web: Option<matrix_desktop::SafeWebUrl>,
    opening_web: Option<(matrix_desktop::SafeWebUrl, std::sync::mpsc::Receiver<bool>)>,
    failed_web: Option<matrix_desktop::SafeWebUrl>,
    hook_sent: bool,
    hook_added: bool,
    auto_login2: Option<serde_json::Value>,
    hook_type: bool,
    hook_alias: bool,
    hook_member: bool,
    hook_hit: bool,
    alias_input: String,
    hook_keys: bool,
    hook_menu_at: Option<std::time::Instant>,
    /// Test hook «viewer»: when the viewer was opened, and whether the step was made.
    hook_viewer: Option<(std::time::Instant, bool)>,
    /// Why the backend could not start, shown instead of the form.
    start_error: Option<String>,
    startup: Option<std::collections::VecDeque<std::path::PathBuf>>,
    startup_notice: Option<String>,
    account_notice: Option<String>,
    /// «Link timed out»: drawn in every state, gone after 6 s (a stale line must not wait for a room to open).
    link_notice: Option<std::time::Instant>,
    reopening: Option<(Option<matrix_engine::WorkerControl>, bool)>,
    remembered_root: Option<std::path::PathBuf>,
    signing_in_again: bool,
    recovery_switch: bool,
    /// Add-account mode: the account that was on screen when the sign-in form opened (it keeps running, parked).
    add_from: Option<std::path::PathBuf>,
    /// Cancelled new profiles: removed once their worker has ended and let go of the store.
    discarding: Vec<(matrix_engine::WorkerControl, std::path::PathBuf)>,
    /// An incoming share (Android «Share to Gnobbi»): the «Share to…» sheet is on screen instead of the app while this is Some.
    share: Option<share_flow::Flow>,
    /// Direct Share tiles published for the newest chats (Android).
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    shortcuts: share_flow::Shortcuts,
    ime_keyboard: autofill::KeyboardFocus,
}

impl App {
    fn new(dirs: Option<&AppDirs>, root: std::path::PathBuf, trust: Option<Vec<u8>>, link: Option<matrix_domain::MatrixLink>, multi: bool) -> App {
        let prefs = dirs.map(Preferences::load).unwrap_or_else(Preferences::default);
        matrix_desktop::i18n::apply(prefs.language, None);
        // Before any account opens: its store must not be cleaned down to another size.
        matrix_engine::media_cache::set_limit(u64::from(prefs.media_cache_mb) << 20);
        matrix_engine::media::set_preview_percent(prefs.media_preview.percent());
        #[cfg(any(target_os = "ios", target_os = "android"))]
        if let Some(dirs) = dirs {
            matrix_desktop::push::init(dirs);
        }
        #[cfg(target_os = "linux")]
        if dirs.is_some() {
            desktop_entry::install_at_start(prefs.icon, prefs.desktop_entry_dont_ask);
        }
        #[cfg(target_os = "macos")]
        mac_dock_icon(prefs.icon);
        let theme = Theme::Classic;
        let candidates = if multi {
            dirs.map(|d| {
                let catalog = matrix_desktop::AccountCatalog::load(d);
                let roots = catalog.accounts().iter().filter_map(|e| catalog.data_dir(d, e.id)).collect();
                let last = std::fs::read_to_string(d.data.join(LAST_ACCOUNT)).ok();
                startup_roots(root.clone(), roots, last.as_deref().map(str::trim))
            }).unwrap_or_else(|| vec![root.clone()])
        } else { vec![root.clone()] };
        let root = candidates[0].clone();
        let startup = multi.then(|| candidates.into_iter().skip(1).collect());
        let (session, start_error) = match dirs.map(|d| Session::start(d, root.clone(), trust.clone())) {
            Some(Ok(s)) => (Some(s), None),
            Some(Err(e)) => (None, Some(e)),
            None => (None, Some(i18n::t("Data folder not available").to_owned())),
        };
        // The default window runs every account of the catalog at once; `--signin <folder>` runs just that one.
        let mut parked = Vec::new();
        if multi && let Some(d) = dirs {
            let catalog = matrix_desktop::AccountCatalog::load(d);
            for entry in catalog.accounts() {
                if let Some(dir) = catalog.data_dir(d, entry.id)
                    && dir != root
                    && let Ok(session) = Session::start(d, dir.clone(), trust.clone())
                {
                    parked.push(Parked { root: dir, session, recorded: true });
                }
            }
        }
        let frame_times = (prefs.debug && prefs.frame_times).then(frame_times::FrameTimes::new);
        App { prefs, dirs: dirs.cloned(), list_open: false, nav: mobile::Nav::from_env(), rail: rail::State { layouts: dirs.map(matrix_desktop::RailLayouts::load).unwrap_or_default(), ..Default::default() }, rail_account: None, root: root.clone(), recorded: false, parked, merged: Default::default(), merged_open: None, merged_hit: None, share_key: Vec::new(), #[cfg(target_os = "ios")] share_pictures: Default::default(), trust: trust.clone(), wake: None, tray: TrayHandle::start(), #[cfg(target_os = "macos")] menubar: None, insets: mobile::Insets::from_env(), quitting: false, window_visible: true, overlay_total: None, #[cfg(target_os = "linux")] launcher: matrix_desktop::launcher_badge::LauncherBadge::new(matrix_desktop::desktop_entry::detect::Env::from_process(), zbus::blocking::Connection::session().ok()), new_form: Default::default(), device_fields: Default::default(), password_fields: Default::default(), password_sent: false, email_fields: Default::default(), account_form: Default::default(), poll_form: Default::default(), confirm: None, sign_out: None, theme, tokens: theme.tokens_with(matrix_desktop::current_accent()), applied: None, system_scale: metrics::system_scale(), was_focused: true, viewer_bars: None, was_away: false, shot: matrix_desktop::hooks::var_os("GNOBBI_EGUI_SHOT").map(|p| (p.into(), std::time::Instant::now())),
            pending_link: link.map(|l| (l, std::time::Instant::now())), pending_web: None, opening_web: None, failed_web: None, shot_sent: false, frame_times, hook_sent: false, hook_added: false, auto_login2: matrix_desktop::hooks::var_os("GNOBBI_EGUI_LOGIN2").and_then(|p| serde_json::from_slice(&std::fs::read(p).ok()?).ok()), hook_type: false, hook_alias: false, hook_member: false, hook_hit: false, alias_input: String::new(), hook_keys: false, hook_menu_at: None, hook_viewer: None,
            auto_login: matrix_desktop::hooks::var_os("GNOBBI_EGUI_LOGIN").and_then(|p| serde_json::from_slice(&std::fs::read(p).ok()?).ok()), session, start_error, login_sent: false, startup, startup_notice: None, account_notice: None, link_notice: None, reopening: None, remembered_root: None, signing_in_again: false, recovery_switch: false, add_from: None, discarding: Vec::new(), share: None, shortcuts: Default::default(), ime_keyboard: Default::default() }
    }

    /// One sound, fit/fill and Autoplay choice of the viewer for every account: a change made in any of them reaches the others and the settings.
    fn sync_viewer_choices(&mut self) {
        let (muted, fill, autoplay) = (&mut self.prefs.video_viewer_muted, &mut self.prefs.video_viewer_fill, &mut self.prefs.video_autoplay);
        let (mut sound, mut filled, mut flipped) = (false, false, false);
        for s in self.session.iter_mut().chain(self.parked.iter_mut().map(|p| &mut p.session)) {
            sound |= s.sync_viewer_muted(muted);
            filled |= s.sync_viewer_fill(fill);
            flipped |= s.sync_autoplay(autoplay);
        }
        if !sound && !filled && !flipped { return; }
        // Those already visited above still hold the old value.
        for s in self.session.iter_mut().chain(self.parked.iter_mut().map(|p| &mut p.session)) {
            s.sync_viewer_muted(muted);
            s.sync_viewer_fill(fill);
            s.sync_autoplay(autoplay);
        }
        if let Some(dirs) = &self.dirs {
            let (muted, fill, autoplay) = (*muted, *fill, *autoplay);
            Preferences::update_later(dirs, move |p| (p.video_viewer_muted, p.video_viewer_fill, p.video_autoplay) = (muted, fill, autoplay), |e| matrix_domain::qeprintln!("video viewer choice not saved: {e}"));
        }
    }

    /// Brings parked account `i` on screen; the shown one takes its place in the list.
    fn switch_to(&mut self, i: usize) -> bool {
        if i >= self.parked.len() || self.account_form.hold_switch(&self.parked[i].root, self.rail.accounts) { return false; }
        #[cfg(feature = "stt-whisper")]
        {
            if let Some(session) = self.session.as_mut() { session.clear_transcripts(); }
            self.parked[i].session.clear_transcripts();
        }
        let target = self.dirs.as_ref().and_then(|d| matrix_desktop::AccountCatalog::load(d).id_for_root(d, &self.parked[i].root)).map(|id| id.as_u64());
        matrix_domain::qeprintln!("Gnobbi: switch request catalog={target:?}");
        self.wake = None;
        self.add_from = None;
        let mut p = self.parked.remove(i);
        p.session.cancel_json_copy();
        let (unread_view, query) = self.session.as_ref().map(|s| (s.sidebar.unread_view(), s.query.clone())).unwrap_or_default();
        if let Some(mut session) = self.session.take() {
            session.cancel_json_copy();
            self.parked.push(Parked { root: self.root.clone(), session, recorded: self.recorded });
        }
        (self.session, self.root, self.recorded) = (Some(p.session), p.root, p.recorded);
        self.start_error = None;
        self.account_notice = None;
        self.signing_in_again = false;
        self.recovery_switch = false;
        self.remembered_root = None;
        self.reset_account_ui();
        // The merged list stays whole from every way of switching: a space left picked on the account coming forward is closed, view and search carried.
        let unified = matrix_desktop::unified_applies(self.prefs.unified_list, self.prefs.unified_all, self.rail.one_account, self.parked.len(), false);
        if let Some(s) = self.session.as_mut().filter(|_| unified) {
            matrix_desktop::carry_view(&mut s.sidebar, unread_view, &query);
            s.query = query;
        }
        self.remember_current();
        true
    }

    /// `switch_to` for a row of the merged list: the account that comes forward keeps the view and the search term of the one shown.
    fn switch_keeping_view(&mut self, parked: usize) -> bool {
        let (unread_view, query) = self.session.as_ref().map(|s| (s.sidebar.unread_view(), s.query.clone())).unwrap_or_default();
        if !self.switch_to(parked) {
            return false;
        }
        let Some(s) = &mut self.session else { return true };
        matrix_desktop::carry_view(&mut s.sidebar, unread_view, &query);
        s.query = query;
        true
    }

    /// A row of another account in the merged list: that account comes forward with the same view and search, and the room opens in it.
    fn open_merged_room(&mut self, parked: usize, scope: matrix_domain::RoomScope) {
        if !self.switch_keeping_view(parked) {
            return;
        }
        let Some(s) = &mut self.session else { return };
        s.open_room(&scope);
    }

    /// «Apri risultato» of the multi-account message search: `parked[i]` (the account that found the message) comes forward
    /// (`switch_to`, the one switch there is) and its room opens on the message. An account that is gone, or a room that is,
    /// does nothing and says nothing. True when the room is opening.
    pub(crate) fn open_account_hit(&mut self, parked: usize, hit: &matrix_engine::operations::MessageHit) -> bool {
        if !self.switch_keeping_view(parked) {
            return false;
        }
        let Some(s) = self.session.as_mut() else { return false };
        // The account's room list may still be filling: the jump starts when the room is there.
        if !s.open_message_hit(hit) {
            s.hit_wait = Some((hit.clone(), std::time::Instant::now()));
        }
        true
    }

    fn reset_account_ui(&mut self) {
        (self.new_form, self.device_fields, self.password_fields, self.password_sent, self.email_fields, self.poll_form, self.confirm) = Default::default();
        self.rail.settings = false;
        self.rail.accounts = false;
        self.rail.devices = false;
        self.rail.customize = false;
        (self.rail.call_audio, self.rail.call_test_open) = (false, false);
        self.rail.about = false;
        self.rail.password = false;
        self.rail.email = false;
        self.rail.ignored = false;
        self.rail.speech_page = false;
        self.rail.category = None;
        self.rail_account = None;
    }

    fn catalog_entry(&self) -> Option<matrix_desktop::AccountEntry> {
        let d = self.dirs.as_ref()?;
        let c = matrix_desktop::AccountCatalog::load(d);
        c.accounts().iter().find(|e| c.data_dir(d, e.id).as_deref() == Some(&self.root)).cloned()
    }

    fn open_failed(&self) -> bool {
        self.reopening.is_none() && (self.start_error.is_some() || (self.catalog_entry().is_some()
            && self.session.as_ref().is_some_and(|s| s.account.is_none()
                && if self.signing_in_again { matches!(s.status(), FormStatus::Failed(_)) } else { restore_failed(s.status()) })))
    }

    fn remember_current(&mut self) {
        let opened = self.session.as_ref().is_some_and(|s| s.account.is_some());
        if opened && self.remembered_root.as_ref() != Some(&self.root)
            && let Some(d) = &self.dirs
            && remember_open_account(&d.data.join(LAST_ACCOUNT), &self.root, opened).is_ok()
        {
            let id = self.catalog_entry().map(|e| e.id.as_u64());
            matrix_domain::qeprintln!("Gnobbi: switch result catalog={id:?} result=Ok");
            self.remembered_root = Some(self.root.clone());
        }
    }

    /// Wait for the actual authentication outcome, not just the worker's creation.
    fn selection_step(&mut self) {
        let opened = self.session.as_ref().is_some_and(|s| s.account.is_some());
        let failed = !opened && self.open_failed();
        match startup_step(&mut self.startup, opened, failed) {
            StartupAction::Ready => {
                self.start_error = None;
                if let Some(line) = self.startup_notice.take() {
                    let id = self.catalog_entry().map(|e| e.id.as_u64());
                    matrix_domain::qeprintln!("Gnobbi: fallback chosen catalog={id:?} result=Ok");
                    self.account_notice = Some(line);
                }
                self.remember_current();
            }
            StartupAction::Open(next) => {
                if self.startup_notice.is_none() {
                    let identity = self.catalog_entry().map(|e| e.user_id.unwrap_or(e.label)).unwrap_or_default();
                    self.startup_notice = Some(i18n::t("Could not open {account}. Switched to another account.").replace("{account}", &identity));
                }
                self.open_account(next);
            }
            StartupAction::Exhausted => self.startup_notice = None,
            StartupAction::Wait => {}
        }
    }

    /// Starts every account again from its saved profile (after the background, which ended the workers).
    fn restart_accounts(&mut self) {
        let Some(d) = self.dirs.clone() else { return };
        if let Some(session) = &mut self.session {
            if let Err(error) = session.reconnect(&d, self.root.clone(), self.trust.clone()) {
                matrix_domain::qeprintln!("Gnobbi: reconnect failed: {error}");
            }
        }
        for p in &mut self.parked {
            if let Err(error) = p.session.reconnect(&d, p.root.clone(), self.trust.clone()) {
                matrix_domain::qeprintln!("Gnobbi: reconnect failed: {error}");
            }
        }
    }

    /// The About page over the settings: real build data; «‹» returns to the settings, the link opens in the system browser.
    fn about_page(&mut self, ctx: &egui::Context, t: &DesignTokens) {
        let b = &matrix_desktop::build_info::BUILD_INFO;
        let built = b.built();
        let rows = match &self.session {
            Some(s) if self.prefs.debug => s.sync_state.rows(s.sync, &s.user, s.sidebar.rooms().len()),
            _ => Vec::new(),
        };
        let (self_dirs, self_root, theme, prefs) = (&self.dirs, &self.root, self.theme, self.prefs.clone());
        let info = about::Info { icon: self.prefs.icon_on(settings::os()), version: b.version, sha: b.shown_sha(), date: &built, copyright: matrix_desktop::build_info::COPYRIGHT, site: "gnobbi.chat", github: matrix_desktop::build_info::GITHUB_URL, license: "MIT OR Apache-2.0", diagnostics: &|| diagnostics(ctx, self_dirs, self_root, theme, &prefs), sync: &rows };
        let out = about::show(ctx, self.rail.panel, self.rail.about, &info, &mut self.prefs.debug, &mut self.prefs.frame_times, &mut self.prefs.layout_boxes, &mut self.prefs.origin_labels, t);
        if out.debug_changed || out.frame_times_changed || out.layout_boxes_changed || out.origin_labels_changed {
            // On: the buffer is created here; off: it is dropped.
            self.frame_times = (self.prefs.debug && self.prefs.frame_times).then(frame_times::FrameTimes::new);
            settings::persist(self.dirs.as_ref(), &self.prefs);
        }
        // Same path as a link in a message: a refusal shows «Could not open the link.».
        for (clicked, address) in [(out.open_site, "https://gnobbi.chat"), (out.open_github, matrix_desktop::build_info::GITHUB_URL)] {
            if clicked && let Some(url) = matrix_desktop::SafeWebUrl::parse(address) {
                self.opening_web = Some((url.clone(), matrix_desktop::open_url(&url)));
            }
        }
        if out.back {
            self.rail.set_settings(true);
        } else if out.closed {
            self.rail.about = false;
        }
    }

    /// «Email» over the account page; «‹» returns to it. The list is asked once when the page opens, a pending address is dropped when it closes.
    fn email_page(&mut self, ctx: &egui::Context, t: &DesignTokens) {
        use matrix_engine::verification::EmailCommand;
        let shown = self.rail.email;
        let mut verification = self.session.as_mut().and_then(|s| s.verification.as_mut());
        let (view, busy) = verification.as_ref().map(|v| (v.email().view.clone(), v.email().busy)).unwrap_or_default();
        if shown && !self.email_fields.asked && let Some(v) = verification.as_mut() {
            self.email_fields.asked = v.email_command(EmailCommand::Refresh);
        }
        let out = email::show(ctx, self.rail.panel, shown, &mut self.email_fields, &view, busy, t);
        if let (Some(command), Some(v)) = (out.command, verification.as_mut()) {
            v.email_command(command);
        }
        if out.back {
            self.rail.set_accounts(true);
        } else if out.closed {
            self.rail.email = false;
        }
        if !self.rail.email && self.email_fields.asked {
            if view.pending.is_some() && let Some(v) = verification.as_mut() {
                v.email_command(EmailCommand::Cancel);
            }
            self.email_fields.wipe();
        }
    }

    /// «Cambia password» over the settings; «‹» returns to «Privacy and security». What was typed is wiped as soon as the page goes.
    fn password_page(&mut self, ctx: &egui::Context, t: &DesignTokens) {
        let sent = &mut self.password_sent;
        let verification = self.session.as_mut().and_then(|s| s.verification.as_mut());
        if let Some(v) = verification {
            if !self.rail.password {
                v.close_password_change();
                *sent = false;
            } else if v.password_change().is_none() && (!*sent || self.password_fields.typed()) {
                // After a success the user typing again is a new change: the page is live again.
                v.open_password_change();
                *sent = false;
            }
        }
        let verification = self.session.as_mut().and_then(|s| s.verification.as_mut());
        let change = verification.as_ref().and_then(|v| v.password_change());
        let error = change.and_then(|c| c.error);
        if error.is_some() {
            *sent = false;
        }
        let state = match change {
            Some(c) if c.busy => password::State::Busy,
            Some(_) => error.map_or(password::State::Idle, password::State::Failed),
            None if *sent => password::State::Done,
            None => password::State::Idle,
        };
        let out = password::show(ctx, self.rail.panel, self.rail.password, &mut self.password_fields, state, t);
        if out.submit && let Some(v) = self.session.as_mut().and_then(|s| s.verification.as_mut()) {
            // Copies go to the engine; the fields stay for a retry after a local refusal and are wiped once it is accepted.
            let z = |s: &str| zeroize::Zeroizing::new(s.to_owned());
            let f = &self.password_fields;
            if v.submit_password_change(z(&f.current), z(&f.new), z(&f.confirm)) {
                *sent = true;
                self.password_fields.wipe();
                password::Fields::forget(ctx);
            }
        }
        if out.back {
            self.rail.set_category(rail::Category::Privacy);
        } else if out.closed {
            self.rail.password = false;
        }
        if !self.rail.password {
            self.password_fields.wipe();
            password::Fields::forget(ctx);
        }
    }

    /// Read from the state, so no way out of the viewer can leave the screen on: before each frame (early returns
    /// included) and after painting it.
    fn keep_awake(&self) {
        screen_awake::set("viewer", self.session.as_ref().is_some_and(|s| s.viewer.is_some()));
        #[cfg(feature = "calls")]
        screen_awake::set("call", self.session.iter().chain(self.parked.iter().map(|p| &p.session)).any(|s| s.calls.model.busy()));
    }

    /// «Esci» on an account: confirm, revoke the device on the server, then delete the account from this device.
    /// What the presence machine hears this frame: input and focus from egui, minimized or tray-hidden, the mobile lifecycle.
    fn presence_event(&mut self, ctx: &egui::Context) -> Option<matrix_engine::presence::Event> {
        use matrix_engine::presence::Event;
        let (focused, minimized, input) = ctx.input(|i| {
            (i.focused, i.viewport().minimized == Some(true), i.events.iter().any(|e| !matches!(e, egui::Event::WindowFocused(false) | egui::Event::PointerGone)))
        });
        let away = suspend::away();
        let back = std::mem::replace(&mut self.was_away, away) && !away;
        if away || (cfg!(target_os = "android") && !focused) {
            Some(Event::Closed)
        } else if minimized || !self.window_visible {
            Some(Event::Hidden)
        } else {
            (input || back).then_some(Event::Active)
        }
    }

    /// The call test of Settings speaks for the shown account; leaving its page ends it.
    #[cfg(feature = "calls")]
    fn sync_call_test(&mut self) {
        let test = &mut self.rail.call_test;
        let Some(s) = &mut self.session else { return test.close() };
        if std::mem::take(&mut test.asked) {
            s.calls.test();
        }
        if !self.rail.call_test_open {
            test.close();
            if s.calls.model.test != Some(matrix_desktop::call_state::ServerTest::Running) {
                s.calls.model.test = None;
            }
            return;
        }
        test.server = s.calls.model.test;
        test.busy = s.calls.model.busy() || s.recorder.is_some();
    }

    fn sign_out_step(&mut self, ctx: &egui::Context) {
        let Some(so) = &mut self.sign_out else { return };
        let dir = so.dir.clone();
        match so.show(ctx) {
            None => {}
            Some(accounts::SignOutStep::Close) => self.sign_out = None,
            Some(accounts::SignOutStep::Start) => {
                let session = if dir == self.root { self.session.as_ref() } else { self.parked.iter().find(|p| p.root == dir).map(|p| &p.session) };
                if let Some(session) = session {
                    let control = session.control();
                    control.logout_and_stop();
                    #[cfg(feature = "stt-whisper")]
                    if dir == self.root { if let Some(s) = self.session.as_mut() { s.clear_transcripts(); } } else if let Some(p) = self.parked.iter_mut().find(|p| p.root == dir) { p.session.clear_transcripts(); }
                    // The pictures of this account must not outlive its session.
                    if dir == self.root { if let Some(s) = self.session.as_mut() { s.thumbs.clear(); } } else if let Some(p) = self.parked.iter_mut().find(|p| p.root == dir) { p.session.thumbs.clear(); }
                    so.wait_for(control);
                } else {
                    so.local_only();
                }
            }
            // The worker was stopped for the logout: the account starts again from its saved profile.
            Some(accounts::SignOutStep::Restart) => {
                self.sign_out = None;
                if let Some(d) = &self.dirs
                    && let Ok(fresh) = Session::start(d, dir.clone(), self.trust.clone())
                {
                    if dir == self.root {
                        self.session = Some(fresh);
                        self.start_error = None;
                        self.signing_in_again = false;
                    } else if let Some(p) = self.parked.iter_mut().find(|p| p.root == dir) {
                        p.session = fresh;
                    }
                }
            }
            Some(accounts::SignOutStep::Remove) => {
                self.sign_out = None;
                self.remove_account(&dir);
            }
        }
    }

    /// Takes the account out of the app and the catalog and deletes its files and vault items; no other account is touched.
    fn remove_account(&mut self, dir: &std::path::Path) {
        let Some(d) = self.dirs.clone() else { return };
        self.add_from = None;
        if dir == self.root {
            self.start_error = None;
            self.startup = None;
            self.signing_in_again = false;
            self.remembered_root = None;
            self.account_notice = None;
            // The next remaining account comes on screen; with none left the sign-in screen starts on a fresh folder.
            if self.parked.is_empty() {
                let next = matrix_desktop::AccountCatalog::load(&d).next_root(&d);
                self.session = None;
                match Session::start(&d, next.clone(), self.trust.clone()) {
                    Ok(s) => (self.session, self.root, self.recorded) = (Some(s), next, false),
                    Err(e) => self.start_error = Some(e),
                }
            } else {
                let p = self.parked.remove(0);
                self.session = Some(p.session);
                (self.root, self.recorded) = (p.root, p.recorded);
                (self.new_form, self.device_fields, self.password_fields, self.password_sent, self.email_fields, self.poll_form, self.confirm) = Default::default();
                self.rail.settings = false;
                self.rail.devices = false;
                self.rail.customize = false;
                (self.rail.call_audio, self.rail.call_test_open) = (false, false);
                self.rail.about = false;
                self.rail.password = false;
                self.rail.email = false;
                self.rail.ignored = false;
                self.rail.speech_page = false;
                self.rail.category = None;
                self.remembered_root = None;
                self.remember_current();
            }
        } else {
            self.parked.retain(|p| p.root != dir);
        }
        let mut catalog = matrix_desktop::AccountCatalog::load(&d);
        let id = catalog.id_for_root(&d, dir);
        accounts::wipe(dir, id.and_then(|id| catalog.cache_dir(&d, id)));
        if let Some(id) = id && catalog.remove(id) {
            let _ = catalog.save(&d);
        }
        if let Some(id) = id {
            accounts::forget_servers(&d, id);
        }
    }

    /// Opens the profile in `dir` next to the others (or shows it when it already runs) and brings it on screen.
    fn open_account(&mut self, dir: std::path::PathBuf) {
        if dir == self.root {
            return;
        }
        if let Some(i) = self.parked.iter().position(|p| p.root == dir) {
            self.switch_to(i);
            return;
        }
        // Before starting a stopped account: `switch_to` would ask only after its session is already running.
        if self.account_form.hold_switch(&dir, self.rail.accounts) {
            return;
        }
        if crate::suspend::is_suspended() {
            matrix_domain::qeprintln!("Gnobbi: account switch request result=suspended");
            return;
        }
        let Some(d) = &self.dirs else {
            matrix_domain::qeprintln!("Gnobbi: account switch request result=no-data-directory");
            return;
        };
        match Session::start(d, dir.clone(), self.trust.clone()) {
            Ok(session) => {
                self.parked.push(Parked { root: dir, session, recorded: false });
                let last = self.parked.len() - 1;
                self.switch_to(last);
            }
            Err(error) => {
                #[cfg(feature = "stt-whisper")]
                if let Some(session) = self.session.as_mut() { session.clear_transcripts(); }
                if let Some(mut session) = self.session.take() {
                    session.cancel_json_copy();
                    self.parked.push(Parked { root: self.root.clone(), session, recorded: self.recorded });
                }
                self.root = dir;
                self.recorded = true;
                self.start_error = Some(error);
                self.signing_in_again = false;
                self.remembered_root = None;
                self.reset_account_ui();
            }
        }
    }

    /// Leaves the add-account sign-in form: the previous account comes back on screen (it never stopped), the half-created
    /// profile ends its worker and is wiped by `logic` once that has let go of the store. Nothing of the previous account is written.
    fn cancel_add(&mut self) {
        let Some(previous) = self.add_from.take() else { return };
        let Some((new, new_root)) = cancel_add(&mut self.session, &mut self.root, &mut self.recorded, &mut self.parked, &previous) else { return };
        let control = new.control();
        control.stop();
        self.discarding.push((control, new_root));
        self.start_error = None;
        self.account_notice = None;
        self.signing_in_again = false;
        self.remembered_root = Some(self.root.clone()); // LAST_ACCOUNT still names it: no write
        self.reset_account_ui();
    }

    /// Theme and accent for now (OS appearance, saved choice, automatic night); re-read every minute.
    fn refresh(&mut self, ctx: &egui::Context) {
        #[cfg(target_os = "ios")]
        let system_dark = mobile::system_dark();
        #[cfg(not(target_os = "ios"))]
        let system_dark = ctx.system_theme().is_some_and(|t| t == egui::Theme::Dark) || (cfg!(target_os = "android") && matrix_desktop::system_theme::android_dark());
        let hour = matrix_desktop::local_hour();
        #[cfg(target_os = "ios")]
        mobile::set_keyboard_theme(self.prefs.keyboard_appearance(system_dark, hour), system_dark);
        let focused = ctx.input(|i| i.focused);
        if cfg!(target_os = "ios") || (focused && !self.was_focused) {
            self.system_scale = metrics::system_scale();
        }
        self.was_focused = focused;
        self.theme = self.prefs.effective_theme(system_dark, hour);
        self.tokens = self.theme.tokens_with(self.prefs.effective_accent());
        let account = self.rail_account.as_ref().map(|a| a.1);
        let key = (account, self.theme, self.tokens.accent, self.prefs.text_size, self.prefs.density, self.system_scale.to_bits(), (ctx.content_rect().width() * ctx.zoom_factor()).round() as u32); // the width: a rotation changes the zoom the screen allows
        if self.applied != Some(key) {
            ctx.set_visuals(visuals(&self.tokens, self.theme.is_dark()));
            #[cfg(target_os = "android")]
            mobile::set_bar_icons(!self.theme.is_dark());
            metrics::apply(ctx, &self.prefs, self.system_scale);
            // The error log header: the catalog number of the account, never its name.
            matrix_desktop::error_log::set_context(&format!("{:?}", self.theme), self.prefs.text_size.zoom(self.system_scale), account.map(|id| format!("#{id}")).as_deref());
            if mobile::touch() { touch_list::apply_touch(ctx); }
            self.applied = Some(key);
        }
    }
}

thread_local! { static UI_BEGAN: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) }; }

/// The short notice over the chat. Above everything (the phone viewer covers the chat) and inside the safe area, never at the screen edge.
fn notice_toast(ctx: &egui::Context, notice: &str) {
    let screen = ctx.content_rect();
    egui::Area::new(egui::Id::new("notice-toast")).order(egui::Order::Foreground).interactable(false).pivot(egui::Align2::CENTER_BOTTOM)
        .fixed_pos(egui::pos2(screen.center().x, screen.bottom() - 88.)).show(ctx, |ui| {
            ui.set_max_width(screen.width() - 32.);
            egui::Frame::popup(ui.style()).show(ui, |ui| ui.label(notice));
            // Above the viewer too, which is in the same order and may be newer.
            ui.ctx().move_to_top(ui.layer_id());
        });
}

fn chat_background(t: &DesignTokens) -> Color32 {
    if t.timeline == matrix_desktop::NIGHT.timeline { rgb(0x050a07) } else { rgb(t.timeline) }
}

fn bar(t: &DesignTokens) -> egui::Frame {
    egui::Frame::NONE.fill(list_fill(t))
}

fn list_fill(t: &DesignTokens) -> Color32 {
    if t.timeline == matrix_desktop::NIGHT.timeline {
        return rgb(0x0b130e);
    }
    let surface = rgb(t.surface);
    Color32::from_rgb(surface.r().saturating_sub(3), surface.g().saturating_sub(3), surface.b().saturating_sub(3))
}

impl eframe::App for App {
    /// Runs before every frame and also with the window minimized, occluded or hidden (then `ui` does not run):
    /// draining the backend here lets notifications go out with the window out of sight.
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.keep_awake();
        // Here, not in `ui`: the microphone test gives the microphone back on time also out of sight.
        #[cfg(feature = "calls")]
        {
            let seen = self.window_visible && !suspend::away() && ctx.input(|i| i.viewport().minimized != Some(true));
            self.rail.call_test.tick(ctx, self.rail.call_test_open && !suspend::is_suspended(), seen);
        }
        // Back from the background: the workers were ended (store and locks released); start them again.
        if suspend::take_resumed() {
            // The window focus does not follow the app lifecycle on iOS: do not wait for it to rewrite the badge.
            matrix_desktop::notifications::reset_badge();
            self.restart_accounts();
        }
        if suspend::is_suspended() {
            matrix_desktop::notifications::set_visible(None);
            return;
        }
        if let Some(d) = &self.dirs {
            self.discarding.retain(|(control, dir)| {
                let done = control.is_done();
                if done { discard_new_profile(d, dir); }
                !done
            });
        }
        if self.reopening.as_ref().is_some_and(|(control, _)| control.as_ref().is_none_or(|c| c.is_done())) {
            let (_, again) = self.reopening.take().unwrap();
            self.reopen_account(again);
        }
        let presence = self.presence_event(ctx);
        let watching = ctx.input(|i| i.focused && i.viewport().minimized != Some(true) && i.viewport().occluded != Some(true)) && self.window_visible && !suspend::away();
        // Here, not in `ui`: a window hidden to the tray is never drawn (on Wayland it gets no frame callbacks), and a tray click must still reach it.
        self.tray(ctx);
        let total = matrix_desktop::notifications::badge_total(self.session.iter().chain(self.parked.iter().map(|p| &p.session)).map(|s| s.unread_total()));
        matrix_desktop::taskbar_badge::sync_overlay(&mut self.overlay_total, frame, total);
        #[cfg(target_os = "linux")]
        self.launcher.sync(total);
        // Before the polls: parked accounts draw their own windows, so they share the viewer's choices too.
        self.sync_viewer_choices();
        let Some(session) = &mut self.session else {
            // Signed out of every account: the share extension must not keep offering their chats.
            #[cfg(target_os = "ios")]
            if let Some(d) = &self.dirs && !self.share_key.is_empty() && self.parked.is_empty() {
                publish_share_index(&d.data, &[], false, &mut self.share_pictures);
                self.share_key.clear();
            }
            self.selection_step();
            return;
        };
        // Out of sight nothing is being read: the flags of the last painted frame would still say "focused".
        if ctx.input(|i| i.viewport().minimized == Some(true) || i.viewport().occluded == Some(true)) {
            session.reading.0 = false;
        }
        let mut tapped = None;
        if matrix_desktop::notifications::tap_waiting() {
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
        // Catalog id and the other accounts' names: read once the account is signed in (the catalog file is small).
        if let Some(d) = &self.dirs {
            let mut catalog = None;
            for (s, root) in std::iter::once((&mut *session, &self.root)).chain(self.parked.iter_mut().map(|p| (&mut p.session, &p.root))) {
                if s.catalog_id.is_none() && s.account.is_some() {
                    let catalog = catalog.get_or_insert_with(|| matrix_desktop::AccountCatalog::load(d));
                    s.catalog_id = catalog.id_for_root(d, root);
                    s.catalog_user = s.catalog_id.and_then(|id| catalog.get(id)?.user_id.clone());
                    // The pusher of this account says which store the notification extension must open.
                    if let Some(id) = s.catalog_id && let Ok(dir) = root.strip_prefix(&d.data) {
                        matrix_engine::push::set_account(root.clone(), matrix_engine::push::AccountTag { catalog: id, dir: dir.to_string_lossy().into_owned() });
                    }
                }
            }
            // iOS: the share extension lists the rooms of every account from a file in the App Group; rewritten when any room list changed.
            #[cfg(target_os = "ios")]
            {
                let all: Vec<_> = std::iter::once((&*session, self.root.as_path())).chain(self.parked.iter().map(|p| (&p.session, p.root.as_path()))).collect();
                // Previews or notifications hidden: nothing is suggested, and what was is deleted.
                let suggest = self.prefs.notifications && self.prefs.message_preview;
                // An empty list arrives without a revision change, the account's name after the rooms of the cache.
                let key: Vec<_> = all.iter().map(|(s, _)| (s.sidebar.revision(), s.room_list_arrived(), s.account_name.clone(), s.catalog_id.map(|c| c.as_u64()), s.verification.as_ref().and_then(|v| v.profile_avatar()).map(str::to_owned), suggest)).collect();
                if self.share_pictures.arrived() || key != self.share_key {
                    publish_share_index(&d.data, &all, suggest, &mut self.share_pictures);
                    self.share_key = key;
                }
                for (s, root) in std::iter::once((&mut *session, self.root.as_path())).chain(self.parked.iter_mut().map(|p| (&mut p.session, p.root.as_path()))) {
                    if let Some(scope) = s.sent_to.take() {
                        suggestions::sent(&d.data, root, s, &scope);
                    }
                }
            }
            let names: Vec<String> = std::iter::once(&session.account_name).chain(self.parked.iter().map(|p| &p.session.account_name)).cloned().collect();
            for (i, s) in std::iter::once(&mut *session).chain(self.parked.iter_mut().map(|p| &mut p.session)).enumerate() {
                s.peers = names.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, n)| n.clone()).collect();
            }
        }
        let ids: Vec<_> = std::iter::once(session.catalog_id).chain(self.parked.iter().map(|p| p.session.catalog_id)).flatten().collect();
        let all_known = ids.len() == 1 + self.parked.len();
        // A tapped notification goes to its account's session; the window comes forward also to say why it cannot.
        use matrix_desktop::notifications::Tap;
        if let Some(tap) = matrix_desktop::notifications::take_tap(&ids, all_known, std::time::Instant::now()) {
            match tap {
                // No catalog id on both sides is a match too: the `--signin` account, also once parked.
                Tap::Open(target) => match self.parked.iter().position(|p| p.session.catalog_id == target.catalog).filter(|_| session.catalog_id != target.catalog) {
                    Some(i) => {
                        self.parked[i].session.open_target(target);
                        tapped = Some(i);
                    }
                    None => session.open_target(target),
                },
                Tap::AccountGone => session.tap_failed(false, "Account no longer connected"),
                Tap::Expired => session.tap_failed(false, "Message not available"),
            }
            // Hidden to the tray or minimized: a bare Focus would leave the window out of sight.
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        #[cfg(any(target_os = "ios", target_os = "android"))]
        if matrix_desktop::push::take_granted() && self.dirs.as_ref().is_some_and(matrix_desktop::push::grant_default) {
            self.prefs.notifications = true;
        }
        #[cfg(any(target_os = "ios", target_os = "android"))]
        matrix_desktop::push::set_enabled(self.prefs.notifications);
        session.link_previews = self.prefs.link_previews;
        session.set_system_video(self.prefs.system_video);
        session.developer = self.prefs.debug;
        session.origin_labels = self.prefs.shows_origin_labels();
        #[cfg(feature = "mt-local")]
        {
            let to = self.prefs.translate_to.as_deref().and_then(msg_translate::served).or_else(|| msg_translate::served(i18n::current()));
            session.translate.configure(&self.prefs, to);
            // Their separate windows follow the same choices.
            for p in &mut self.parked { p.session.translate.configure(&self.prefs, to); }
        }
        session.presence_event = presence;
        session.watching = watching;
        #[cfg(feature = "calls")]
        {
            session.calls.model.filter = self.prefs.call_filter();
            session.calls.set_audio(&self.prefs.call_audio);
        }
        session.poll(ctx, self.prefs.notifications, self.prefs.message_preview);
        #[cfg(feature = "stt-whisper")]
        session.speech_settings(&mut self.rail.transcription, self.rail.settings || self.rail.speech_page, ctx);
        matrix_desktop::notifications::set_visible(session.reading.0.then(|| session.sidebar.selected().map(|r| (session.catalog_id, r.scope.clone()))).flatten());
        // The other accounts keep syncing: unread counts and notifications go on, read markers do not.
        let mut wake = None;
        // Under the merged list the other accounts search their own index for the shown account's term; otherwise they do not search.
        let merged = matrix_desktop::unified_applies(self.prefs.unified_list, self.prefs.unified_all, self.rail.one_account, self.parked.len(), session.sidebar.active_space().is_some());
        session.search_from = None;
        for (i, p) in self.parked.iter_mut().enumerate() {
            p.session.search_from = Some(if merged { session.query.clone() } else { String::new() });
            p.session.reading = (false, false, self.prefs.read_receipts);
            p.session.presence_event = presence;
            p.session.watching = watching;
            p.session.cancel_json_copy();
            #[cfg(feature = "calls")]
            {
                p.session.calls.model.filter = self.prefs.call_filter();
                p.session.calls.set_audio(&self.prefs.call_audio);
            }
            p.session.poll(ctx, self.prefs.notifications, self.prefs.message_preview);
            if let Some(v) = &p.session.verification
                && let Some((id, name)) = v.profile()
            {
                let shown = name.clone().unwrap_or_else(|| id.clone());
                if p.session.account_name != shown {
                    p.session.account_name = shown;
                }
            }
            // A click on one of its notifications brings that account to the front.
            if p.session.pending_select.is_some() {
                wake = Some(i);
            }
        }
        self.wake = tapped.or(wake);
        self.selection_step();
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        #[cfg(target_os = "android")]
        {
            use matrix_desktop::soft_keyboard::Input;
            let waker = ctx.clone();
            matrix_desktop::soft_keyboard::set_waker(move || waker.request_repaint());
            for input in matrix_desktop::soft_keyboard::take() {
                match input {
                    Input::Text(t) => raw.events.push(egui::Event::Text(t)),
                    Input::Key(k) => raw.events.extend(soft_key_events(k)),
                    Input::Paste(t) => raw.events.push(egui::Event::Paste(t)),
                    // The same hand-over as iOS Passwords AutoFill: sign_in_form applies it.
                    Input::Autofill(user, password) => ctx.data_mut(|d| { d.insert_temp(egui::Id::new("winit_autofill_credentials"), (user, password)); }),
                }
            }
            autofill::tick();
        }
        if raw.events.iter().any(|event| matches!(event, egui::Event::Copy | egui::Event::Cut)) {
            touch_menu::note_copy();
        }
        // A keyboard left open across a rotation stays in the old orientation: close it (and forget its height).
        if self.insets.apply(raw, ctx.pixels_per_point()) && mobile::touch() {
            ctx.memory_mut(|m| if let Some(id) = m.focused() { m.surrender_focus(id) });
            mobile::set_keyboard(0.); mobile::set_keyboard_moving(false);
        }
        // Read by the vendored egui-winit: a tap on a focused field asks the system to show the keyboard only when it is not up.
        #[cfg(target_os = "android")]
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("android_keyboard_shown"), mobile::keyboard() > 0.));
    }

    // The trait signature differs with eframe's `glow` feature (Linux only).
    #[cfg(target_os = "linux")]
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) { self.exit() }
    #[cfg(not(target_os = "linux"))]
    fn on_exit(&mut self) { self.exit() }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
        // Android: the keyboard must know what the focused field takes (iOS gets the purpose through winit). Here, so
        // that a screen leaving `draw` early (share sheet) tells it too.
        self.ime_keyboard.tell(ui.ctx());
    }
}

impl App {
    fn draw(&mut self, ui: &mut egui::Ui) {
        // First frame drawn: a freshly installed build is confirmed (else the next starts would roll it back).
        #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
        {
            static CONFIRM: std::sync::Once = std::sync::Once::new();
            CONFIRM.call_once(|| { std::thread::spawn(matrix_desktop::update::startup::confirm_update); });
        }
        if let Some(f) = &mut self.frame_times { f.begin(); }
        // Before any early return (share page, full screen call): a copied secret is wiped on time on every screen.
        secret_clip::tick(ui.ctx());
        // Test hook (debug/test-hooks builds only; hooks::var is always Err in release): GNOBBI_EGUI_SLOW_FRAME_MS=<n> makes every frame take n ms longer, to reproduce slow-device bugs.
        static SLOW: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
        let slow = *SLOW.get_or_init(|| matrix_desktop::hooks::var("GNOBBI_EGUI_SLOW_FRAME_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(0));
        if slow > 0 { std::thread::sleep(Duration::from_millis(slow)); }
        if matrix_desktop::hooks::menu_trace_on() {
            thread_local! { static LAST_FRAME: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) }; }
            let now = std::time::Instant::now();
            UI_BEGAN.with(|b| b.set(Some(now)));
            if let Some(gap) = LAST_FRAME.with(|l| l.replace(Some(now))).map(|t| now - t) && gap > Duration::from_millis(1000) { matrix_desktop::menu_trace!("frame gap {:.3}s since the previous frame", gap.as_secs_f64()); }
        }
        let ctx = ui.ctx().clone();
        #[cfg(target_os = "android")]
        paste_menu::show(ui);
        layout_boxes::set(&ctx, self.prefs.debug && self.prefs.layout_boxes);
        if self.shot.is_some() && matrix_desktop::hooks::var_os("GNOBBI_EGUI_A11Y_DUMP").is_some() { ctx.keep_accesskit_update(); }
        self.refresh(&ctx);
        ctx.request_repaint_after(Duration::from_secs(if cfg!(target_os = "ios") { 1 } else { 60 }));
        if let Some((path, frame)) = &mut self.shot {
            let secs: u64 = matrix_desktop::hooks::var("GNOBBI_EGUI_SHOT_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
            if frame.elapsed().as_secs() >= secs && !self.shot_sent {
                self.shot_sent = true;
                let path = path.clone();
                if let Some(out) = matrix_desktop::hooks::var_os("GNOBBI_EGUI_A11Y_DUMP") {
                    if let Some(tree) = ctx.last_accesskit_update() {
                        let size = ctx.content_rect().size();
                        let json = matrix_desktop::a11y_dump::to_json(&tree, ctx.pixels_per_point(), (size.x, size.y));
                        let _ = std::fs::write(out, serde_json::to_vec_pretty(&json).unwrap_or_default());
                    }
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    let [w, h] = img.size;
                    let rgba: Vec<u8> = img.pixels.iter().flat_map(|p| p.to_array()).collect();
                    let _ = image::save_buffer(&path, &rgba, w as u32, h as u32, image::ColorType::Rgba8);
                    std::process::exit(0);
                })));
            }
            ctx.request_repaint();
        }
        // Test hook: GNOBBI_EGUI_EMOJI_PROBE=1 draws thumbs-up, ZWJ family, flag, keycap and toned hand (label + text field) over everything, for GNOBBI_EGUI_SHOT.
        if matrix_desktop::hooks::var_os("GNOBBI_EGUI_EMOJI_PROBE").is_some() {
            let mut samples = ["\u{1F44D}", "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}", "\u{1F1EE}\u{1F1F9}", "1\u{FE0F}\u{20E3}", "\u{1F44B}\u{1F3FD}"].map(String::from);
            egui::Area::new(egui::Id::new("emoji-probe")).fixed_pos(egui::pos2(0., 80.)).order(egui::Order::Debug).show(&ctx, |ui| {
                egui::Frame::new().fill(egui::Color32::WHITE).show(ui, |ui| {
                    for s in &mut samples {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(s.as_str()).size(48.).color(egui::Color32::BLACK));
                            ui.add(egui::TextEdit::singleline(s).font(egui::FontId::proportional(48.)).desired_width(120.));
                        });
                    }
                });
            });
        }
        let dropped: Vec<_> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        // Files over the window: the chat says it takes them (Telegram does the same).
        if self.session.as_ref().is_some_and(|s| s.messages.is_some()) && ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let screen = ctx.content_rect();
            let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::new("drop-hint"));
            let painter = ctx.layer_painter(layer);
            painter.rect_filled(screen, 0., egui::Color32::from_black_alpha(140));
        }
        if let Some(session) = &mut self.session {
            if let Some(path) = dropped.first() {
                // With the account window open a dropped picture is the profile photo (kept for «Salva»), otherwise an attachment.
                match &mut session.verification {
                    _ if session.main_edit() => {
                        if let Some(e) = &mut session.edit {
                            e.avatar = Some(path.clone());
                        }
                    }
                    _ if self.rail.accounts && session.profile_caps.is_some_and(|c| c.1) => self.account_form.pick(path.clone(), &self.root, &ctx),
                    _ => session.attach_all(&dropped, session::Target::Room),
                }
            }
            if session.account.is_some() && !session.recovering() {
                let command = |key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, key));
                if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::E)) && !session.new_open && !session.quick_open && !self.rail.settings {
                    session.open_explore();
                } else if command(egui::Key::K) && !session.new_open && !session.explore.is_some() && !self.rail.settings {
                    session.quick_open = !session.quick_open; session.quick_sel = 0;
                    session.new_term.clear();
                    if session.quick_open { ctx.memory_mut(|m| m.request_focus(egui::Id::unique("quick-search-field"))); }
                } else if !session.quick_open && !session.new_open && session.explore.is_none() && !self.rail.settings {
                    if command(egui::Key::F) {
                        session.focus_search = true;
                    } else if command(egui::Key::Comma) {
                        self.rail.set_settings(true);
                    } else if command(egui::Key::N) {
                        session.new_open = true;
                    } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::I)) {
                        session.info_open = session.sidebar.selected().is_some() && !session.info_open;
                        session.search_open = false;
                    } else {
                        let previous = ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::Tab) || i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowUp));
                        let next = !previous && ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::Tab) || i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowDown));
                        if (next || previous)
                            && session.sidebar.navigate(if previous { matrix_desktop::Navigation::Previous } else { matrix_desktop::Navigation::Next }).is_some()
                        {
                            session.remember_room();
                        }
                        let menu = ctx.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, egui::Key::F10) || i.consume_key(egui::Modifiers::NONE, egui::Key::Menu));
                        if menu && let Some(id) = session.messages.as_ref().and_then(|m| m.events().last().map(|e| e.id.clone())) {
                            session.open_menu(id, ctx.content_rect().center());
                        }
                    }
                }
                // The viewer and the popup menus are on top and close themselves: the panel behind them stays.
                // A call in full screen takes Esc for itself (in `calls::Video`): what is under it stays.
                #[cfg(feature = "calls")]
                let call_has_window = session.call_video.is_full_screen() || self.parked.iter().any(|p| p.session.call_video.is_full_screen());
                #[cfg(not(feature = "calls"))]
                let call_has_window = false;
                if !call_has_window && ctx.input(|i| i.key_pressed(egui::Key::Escape))
                    && (session.viewer.is_none() || session.viewer_in_window()) && !egui::Popup::is_any_open(&ctx) && !choice_sheet::is_open(&ctx)
                    && !session.new_open && session.explore.is_none() && !session.poll_open && session.poll_votes.is_none() && !session.main_edit()
                    && !((self.rail.devices || self.rail.category == Some(rail::Category::Privacy)) && session.verification.as_ref().is_some_and(devices::modal_open)) && self.pending_web.is_none() && self.sign_out.is_none() && !self.account_form.editing()
                    && ![session.attachment.as_ref(), session.thread.as_ref().and_then(|th| th.attachment.as_ref())].into_iter().flatten().any(|p| p.shown.is_some())
                {
                    if self.rail.any_drawer() { self.rail.close_drawers(); }
                    else if session.quick_open { session.quick_open = false; }
                    else if let Some(a) = session.admin.as_mut().filter(|a| !a.busy && (a.dialog.is_some() || a.inviting)) { (a.dialog, a.inviting, a.failed) = (None, false, false); }
                    else if session.space_view.is_some() { session.space_view = None; }
                    else if session.date.calendar.is_some() { session.date.calendar = None; }
                    else if session.menu.is_some() { session.close_menu(); }
                    else if session.threads_open { session.threads_open = false; }
                    else if session.thread.is_some() { session.thread = None; }
                    else if session.main_profile() { session.profile = None; }
                    else if session.members_page { session.members_page = false; }
                    else if session.info_open {
                        if let Some(scope) = session.shared.as_ref().filter(|s| !s.in_window).map(|s| s.scope.clone()) { session.close_shared(scope); } else { session.info_open = false; }
                    }
                    else if session.search_open { session.search_open = false; }
                }
            }
            if self.rail.settings || self.rail.accounts || self.rail.customize || self.rail.call_audio || self.rail.call_test_open || self.rail.about || self.rail.password || self.rail.email || self.rail.speech_page || self.rail.ignored || self.rail.category.is_some() || self.pending_web.is_some() || session.new_open || session.explore.is_some() || session.quick_open || session.poll_open || session.poll_votes.is_some() || session.threads_open || session.main_edit() || self.rail.devices || (session.viewer.is_some() && !session.viewer_in_window()) {
                if let Some(thread) = &mut session.thread { thread.tail_visible = false; }
            }
            // Narrow layout with the chat list on top: the selected room is not on screen.
            let room_hidden = self.list_open && layout::compact(&ctx);
            session.live_frame(&ctx, ctx.input(|i| i.focused));
            session.reading = (ctx.input(|i| i.focused) && !room_hidden, session.heights.at_bottom && !session.date_view(), self.prefs.read_receipts);
            session.auto = (self.prefs.auto_download, network::current());
            place::set_auto(self.prefs.auto_maps);
            // The room is not on screen: nothing is fetched for it.
            if room_hidden { session.heights.on_screen.clear(); }
            if !self.recorded
                && let (Some(v), Some(dirs)) = (&session.verification, &self.dirs)
                && let Some((id, name)) = v.profile()
            {
                let _ = matrix_desktop::AccountCatalog::update(dirs, |c| {
                    c.record_login(dirs, &self.root, id, name.as_deref().unwrap_or(id))
                });
                self.recorded = true;
            }
            if let Some(v) = &session.verification
                && let Some((id, name)) = v.profile()
            {
                let shown = name.clone().unwrap_or_else(|| id.clone());
                if session.account_name != shown {
                    session.account_name = shown;
                    // A changed name goes into the saved catalog too.
                    self.recorded = false;
                }
            }
            if let Some(messages) = &mut session.messages
                && {
                    let hide = session.status_choices.get(messages.scope().room_id.as_str()).hides(self.prefs.show_status);
                    // Not `||`: both projections must run.
                    messages.set_hide_redacted(self.prefs.hide_redacted) | messages.set_hide_status(hide)
                }
            {
                // A room opened just now is projected for the first time here (the default is «show»): its saved reading position must survive.
                let restore = session.heights.restore.take();
                session.heights = Default::default();
                session.heights.restore = restore;
            }
        }
        self.open_pending_link();
        // The limits are Instant comparisons: nothing else wakes an idle UI when they pass.
        let wake = self.pending_link.as_ref().map(|(_, at)| std::time::Duration::from_secs(61).saturating_sub(at.elapsed()));
        if let Some(d) = wake.into_iter().chain(self.session.as_ref().and_then(|s| s.link_wake())).min() { ctx.request_repaint_after(d); }
        self.test_hooks(&ctx);
        // A second launch hands its `matrix:` link (or just «raise») to this instance.
        #[cfg(target_os = "linux")]
        for incoming in matrix_desktop::single_instance::take_incoming() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            if let Ok(link) = matrix_engine::matrix_link::parse_matrix_link(&incoming) {
                self.pending_link = Some((link, std::time::Instant::now()));
            }
        }
        if let Some(i) = self.wake.take() {
            self.switch_to(i);
        }
        let t = self.tokens;
        static WAKER: std::sync::Once = std::sync::Once::new();
        WAKER.call_once(|| { let c = ctx.clone(); matrix_desktop::share_intake::set_waker(move || c.request_repaint()); });
        #[cfg(target_os = "android")]
        self.shortcuts_step(&ctx);
        if self.share_step(&ctx, &t) { return; }
        let ui = &mut mobile::safe_ui(ui, list_fill(&t));
        // macOS: the content runs under the transparent titlebar; paint that strip like the bars below it.
        #[cfg(target_os = "macos")]
        viewer::titlebar_strip(ui, rgb(t.surface));
        if let Some(line) = &self.account_notice {
            egui::Panel::top("account-selection-notice").frame(bar(&t)).show(ui, |ui| {
                ui.add(egui::Label::new(line).wrap());
            });
        }
        // Windows not drawn this frame (recovery, sign-in) read nothing: `chat_windows` writes the flags back when it draws.
        for s in self.session.iter_mut().chain(self.parked.iter_mut().map(|p| &mut p.session)) { s.windows_unseen(); }
        if let Some(at) = self.link_notice {
            if at.elapsed() >= std::time::Duration::from_secs(6) { self.link_notice = None; } else {
                egui::Panel::top("link-timed-out-notice").frame(bar(&t)).show(ui, |ui| { ui.add(egui::Label::new(i18n::t("Link timed out")).wrap()); });
                ctx.request_repaint_after(std::time::Duration::from_secs(6).saturating_sub(at.elapsed()));
            }
        }
        if self.open_failed() {
            self.account_recovery(ui, &t);
        } else if self.session.as_ref().is_some_and(|s| s.account.is_some() && !s.recovering()) {
            self.add_from = None;
            self.shell(ui, &t);
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            self.chat_windows(ui.ctx(), &t);
            #[cfg(feature = "mt-local")]
            self.translation_choices();
            if self.nav.wants_repaint(self.list_open) {
                ctx.request_repaint();
            }
        } else {
            let back = signin_back(self.signing_in_again, self.add_from.as_ref().is_some_and(|p| self.parked.iter().any(|q| &q.root == p)), self.session.as_ref().is_some_and(|s| s.account.is_some()));
            let mut go = false;
            if back.is_some() {
                egui::Panel::top("account-sign-in-back").frame(bar(&t)).show(ui, |ui| {
                    go = icons::button(ui, icons::Icon::CaretLeft, false, i18n::t("Back")).clicked();
                });
                // Esc on desktop, the left-edge swipe on a phone.
                go |= ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
                    || (mobile::touch() && mobile::back_drag(&ctx) == Some(mobile::BackDrag::Released(true)));
            }
            match back {
                Some(SigninBack::Recovery) if go => self.signing_in_again = false,
                Some(SigninBack::Previous) if go => self.cancel_add(),
                _ => {}
            }
            if !go { self.sign_in(ui, &t); }
        }
        if self.open_failed() { self.sign_out_step(&ctx); }
        if let Some(s) = &mut self.session && !s.viewer_in_window() { s.show_viewer(&ctx); }
        // Read after the frame's close, so every way out of the viewer gives the bars back.
        let bars = self.session.as_ref().filter(|s| s.viewer.is_some() && !s.viewer_in_window()).map(|_| ctx.global_style().visuals.panel_fill);
        if std::mem::replace(&mut self.viewer_bars, bars) != bars { mobile::set_viewer_bars(bars); }
        if let Some(s) = &mut self.session {
            #[cfg(debug_assertions)]
            stickers::fixture(&ctx, &mut s.stickers, &mut s.avatars);
            stickers::windows(&ctx, &mut s.stickers, &s.avatars, &t);
        }
        #[cfg(debug_assertions)]
        stickers::demo(&ctx, &t);
        #[cfg(debug_assertions)]
        list::sticker_sheet_demo(&ctx);
        #[cfg(debug_assertions)]
        mention_popup::demo(&ctx, &t);
        #[cfg(any(debug_assertions, feature = "test-hooks"))]
        gallery::demo(&ctx, &t);
        #[cfg(debug_assertions)]
        forward_picker::demo(&ctx, &t);
        #[cfg(debug_assertions)]
        calendar::demo(&ctx, &t);
        #[cfg(debug_assertions)]
        pinned::demo(&ctx, &t);
        #[cfg(debug_assertions)]
        thread_list::demo(&ctx, &t);
        #[cfg(all(debug_assertions, feature = "mt-local"))]
        msg_translate::bar::demo(&ctx, &t);
        #[cfg(debug_assertions)]
        message_hits::demo(&ctx, &t);
        #[cfg(debug_assertions)]
        shared::demo(&ctx, &t);
        #[cfg(debug_assertions)]
        report::demo(&ctx, &t);
        #[cfg(debug_assertions)]
        link_card::demo(&ctx, &t);
        #[cfg(debug_assertions)]
        invite::demo(&ctx, &t);
        #[cfg(all(debug_assertions, feature = "calls"))]
        calls::demo(&ctx, &t);
        #[cfg(all(debug_assertions, feature = "calls"))]
        group_calls::demo(&ctx, &t);
        #[cfg(all(debug_assertions, feature = "calls"))]
        call_test::demo(&ctx, &t);
        #[cfg(debug_assertions)]
        viewer::download_demo::demo(&ctx);
        #[cfg(debug_assertions)]
        devices::demo(&ctx, &t);
        #[cfg(debug_assertions)]
        live_location::demo(&ctx, &t);
        #[cfg(debug_assertions)]
        location::demo(&ctx, &t);
        #[cfg(debug_assertions)]
        map_pick::demo(&ctx, &t);
        #[cfg(debug_assertions)]
        verify::demo(&ctx, &t);
        #[cfg(debug_assertions)]
        emoji_picker::demo(&ctx, &t);
        #[cfg(debug_assertions)]
        about::demo(&ctx, &t);
        #[cfg(debug_assertions)]
        gnome_offer::demo(&ctx, &t);
        #[cfg(debug_assertions)]
        password::demo(&ctx, &t);
        #[cfg(debug_assertions)]
        poll::demo(&ctx, chat_background(&t), &t);
        #[cfg(debug_assertions)]
        composer::demo(&ctx, chat_background(&t), bar(&t), &t);
        #[cfg(debug_assertions)]
        share_sheet::demo(&ctx, &t);
        #[cfg(debug_assertions)]
        if matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").as_deref() == Ok("avatar-editor") { self.account_form.demo(&ctx, &t); }
        #[cfg(debug_assertions)]
        if let Ok(view) = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW") && view.starts_with("loading-") { loading::demo(&ctx, &view, chat_background(&t), list_fill(&t), &t); }
        if let Some(s) = &mut self.session && s.quick_open { quick_search(&ctx, s, &t); }
        if let Some(url) = self.session.as_mut().and_then(|s| s.stickers.reopen.take()) {
            self.pending_web = Some(url);
        }
        // A tapped room link (id, alias, event) opens in the app; a `!id` first tries the pack sheet and, found no pack, comes back as a room link. The rest asks to open the browser.
        if let Some(url) = self.pending_web.take() {
            match link_route::click(url.as_str()) {
                link_route::Click::Web => self.pending_web = Some(url),
                link_route::Click::User(l) => self.pending_link = Some((l, std::time::Instant::now())),
                click => {
                    let pack = matches!(click, link_route::Click::Pack(_)) && self.session.as_mut().is_some_and(|s| s.stickers.open_link(&url));
                    if let (false, link_route::Click::Pack(l) | link_route::Click::Room(l)) = (pack, click) { self.pending_link = Some((l, std::time::Instant::now())); }
                }
            }
        }
        if let Some(url) = self.pending_web.clone() {
            let mut choice = None;
            let modal = egui::Modal::new(egui::Id::unique("confirm-web-link")).show(&ctx, |ui| dir::scope(ui, |ui| {
                ui.set_max_width(dir::fit(ui, 320.));
                ui.heading(i18n::t("Open link"));
                ui.label(url.as_str());
                let (no, yes) = dialog::actions(ui, i18n::t("Cancel"), i18n::t("Open"), (true, true), false, dialog::Tone::Primary(&self.tokens));
                if no { choice = Some(false); }
                if yes.clicked() { choice = Some(true); }
            }));
            if choice == Some(true) {
                self.opening_web = Some((url.clone(), matrix_desktop::open_url(&url)));
            }
            if choice.is_some() || modal.should_close() {
                self.pending_web = None;
            }
        }
        if let Some((url, rx)) = &self.opening_web {
            match rx.try_recv() {
                Ok(true) => self.opening_web = None,
                Ok(false) => { self.failed_web = Some(url.clone()); self.opening_web = None; }
                Err(std::sync::mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
                Err(_) => self.opening_web = None,
            }
        }
        if let Some(url) = self.failed_web.clone() {
            let mut done = false;
            let modal = egui::Modal::new(egui::Id::unique("failed-web-link")).show(&ctx, |ui| dir::scope(ui, |ui| {
                ui.heading(i18n::t("Could not open the link."));
                ui.label(url.as_str());
                ui.horizontal(|ui| {
                    if ui.button(i18n::t("Copy link")).clicked() { touch_menu::note_copy(); ctx.copy_text(url.as_str().to_owned()); done = true; }
                    if ui.button(i18n::t("Close")).clicked() { done = true; }
                });
            }));
            if done || modal.should_close() { self.failed_web = None; }
        }
        #[cfg(feature = "calls")]
        self.call_ring(&ctx, &t);
        secret_clip::forward_copies(&ctx);
        self.keep_awake();
        if matrix_desktop::hooks::menu_trace_on() && let Some(t) = UI_BEGAN.with(|b| b.get()) && t.elapsed() > Duration::from_millis(500) { matrix_desktop::menu_trace!("ui() itself took {:.3}s", t.elapsed().as_secs_f64()); }
        if let Some(f) = &mut self.frame_times { f.end(); f.show(&ctx, &self.tokens); }
    }
}

impl App {
    fn exit(&mut self) {
        if let Some(s) = &mut self.session {
            s.remember_scroll();
            s.remember_room();
        }
        matrix_desktop::flush_writes();
        // A closed app has nothing unread to show on its launcher (the tray icon goes away with the process).
        #[cfg(target_os = "linux")]
        self.launcher.sync(0);
        // Each worker tells the server «offline» when it stops; the close waits for that one second at most.
        let controls: Vec<_> = self.session.iter().chain(self.parked.iter().map(|p| &p.session)).map(|s| s.control()).collect();
        controls.iter().for_each(|c| c.stop());
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while !controls.iter().all(|c| c.is_done()) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl App {
    /// Opens the `matrix:`/matrix.to link given at launch or tapped in a chat: the room in the account that has it (never an autojoin, no fetch elsewhere).
    /// A room in no account opens the «Unisciti» form once every account has its first list, or after 60 s.
    fn open_pending_link(&mut self) {
        use matrix_domain::MatrixLink;
        let Some((link, at)) = self.pending_link.clone() else { return };
        let timed_out = at.elapsed().as_secs() > 60;
        if !self.session.as_ref().is_some_and(|s| s.account.is_some()) {
            if timed_out {
                self.pending_link = None;
                self.link_notice = Some(std::time::Instant::now());
            }
            return;
        }
        match &link {
            MatrixLink::Room { target, event, .. } => {
                let Some(s) = &self.session else { return };
                fn keys(s: &Session) -> Vec<link_route::RoomKey<'_>> { s.sidebar.rooms().iter().map(|r| (r.scope.room_id.as_str(), r.info.aliases.as_slice())).collect() }
                // Catalog order, not `parked` order (switching reshuffles it); accounts without a catalog id go last.
                let mut order: Vec<usize> = (0..self.parked.len()).collect();
                order.sort_by_key(|&i| self.parked[i].session.catalog_id.map_or(u64::MAX, |id| id.as_u64()));
                let others: Vec<_> = order.iter().map(|&i| keys(&self.parked[i].session)).collect();
                let route = link_route::pick(target, keys(s), others);
                let loaded: Vec<bool> = std::iter::once(&*s).chain(self.parked.iter().map(|p| &p.session)).map(|s| link_route::list_loaded(!s.sidebar.rooms().is_empty(), s.sync)).collect();
                let all_loaded = loaded.iter().all(|&l| l);
                if !link_route::settled(&route, loaded, timed_out) { return; }
                let gave_up = link_route::gave_up(&route, all_loaded, timed_out);
                match route {
                    link_route::Route::Shown => self.select_link_room(target, event.as_deref()),
                    link_route::Route::Other(n) => {
                        if self.switch_to(order[n]) {
                            self.select_link_room(target, event.as_deref());
                        }
                    }
                    // The form resolves the alias itself and says so when it cannot.
                    link_route::Route::None => {
                        if let Some(s) = &mut self.session { s.new_open = true; }
                        if gave_up { self.link_notice = Some(std::time::Instant::now()); }
                        self.new_form.prefill_join(target);
                    }
                }
            }
            MatrixLink::User { user_id } => {
                let Some(s) = &self.session else { return };
                let dm = s.sidebar.rooms().iter()
                    .filter(|r| !r.info.tombstoned && r.info.dm_user_id.as_deref() == Some(user_id.as_str()))
                    .max_by_key(|r| r.info.last_event_ts)
                    .map(|r| r.scope.room_id.as_str().to_owned());
                if let Some(room) = dm {
                    self.select_link_room(&room, None);
                } else if !timed_out && !link_route::list_loaded(!s.sidebar.rooms().is_empty(), s.sync) {
                    return; // a link given at launch: the DM may not be listed yet
                } else if let Some(s) = &mut self.session {
                    s.open_profile_from_chat(user_id.clone());
                }
            }
        }
        self.pending_link = None;
    }

    /// Selects the room named by a link (room id or alias) in the shown account; it is known to be there.
    fn select_link_room(&mut self, target: &str, event: Option<&str>) {
        let Some(s) = &mut self.session else { return };
        let Some(scope) = s.sidebar.rooms().iter().find(|r| r.scope.room_id.as_str() == target || r.info.aliases.iter().any(|a| a == target)).map(|r| r.scope.clone()) else { return };
        match event {
            Some(event) => s.open_link_event(scope, event),
            None => { s.open_room(&scope); }
        }
    }

    /// Test hooks (env only): sign in with the given account, then open the view named in GNOBBI_EGUI_VIEW.
    fn test_hooks(&mut self, ctx: &egui::Context) {
        // GNOBBI_EGUI_PICK=file|image|photos|files|share: opens that system dialog once (from frame 60; photos and files take several) and prints the answer; for a simulator run.
        if let Ok(kind) = matrix_desktop::hooks::var("GNOBBI_EGUI_PICK") {
            static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if ctx.cumulative_pass_nr() < 60 { ctx.request_repaint(); } // an idle login screen never reaches frame 60 by itself
            if ctx.cumulative_pass_nr() >= 60 && !STARTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                match kind.as_str() {
                    "share" => {
                        #[cfg(any(target_os = "ios", target_os = "android"))]
                        {
                            let p = pick::save_dir().join("prova.txt");
                            let _ = std::fs::write(&p, b"gnobbi share sheet test");
                            pick::share(&p, "other");
                        }
                    }
                    k @ ("photos" | "files") => pick::start_many(ctx, "hook", k == "photos"),
                    k => pick::start(ctx, "hook", k == "image"),
                }
            }
            for p in pick::done_many("hook") {
                matrix_domain::qeprintln!("gnobbi: picked {} ({} bytes)", p.display(), std::fs::metadata(&p).map_or(0, |m| m.len()));
            }
        }
        // GNOBBI_EGUI_ADD=1: once the first account is in the catalog, add a second one (signed in by GNOBBI_EGUI_LOGIN2).
        if !self.hook_added
            && self.recorded
            && matrix_desktop::hooks::var_os("GNOBBI_EGUI_ADD").is_some()
            && let Some(d) = &self.dirs
        {
            self.hook_added = true;
            self.login_sent = false;
            let next = matrix_desktop::AccountCatalog::load(d).next_root(d);
            self.open_account(next);
        }
        let Some(s) = &mut self.session else { return };
        // The test accounts have nothing to recover: skip the step so the other views can be reached.
        if self.auto_login.is_some() && s.recovering() && s.form.recovery_key().is_none() && matrix_desktop::hooks::var_os("GNOBBI_EGUI_KEEP_RECOVERY").is_none() {
            s.defer_recovery();
        }
        if let Some(login) = if self.hook_added { &self.auto_login2 } else { &self.auto_login }
            && s.account.is_none()
            && matches!(s.status(), FormStatus::Prompt(_))
            && take_once(&mut self.login_sent)
        {
            let get = |k: &str| login.get(k).and_then(|v| v.as_str()).unwrap_or("").to_owned();
            s.homeserver = get("homeserver");
            s.user = get("user");
            s.password = get("password");
            s.phrase = get("phrase");
            s.submit();
        }
        if s.account.is_some() && matrix_desktop::hooks::var_os("GNOBBI_EGUI_VIEW").is_some() {
            let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
            // The first room with something to read, once the list has arrived.
            // GNOBBI_EGUI_ROOM=<name>: that room instead of the first.
            let wanted = matrix_desktop::hooks::var("GNOBBI_EGUI_ROOM").ok();
            let pick = |s: &Session| {
                let rooms = s.sidebar.rooms();
                hook_room(s.sidebar.visible_indices().iter().map(|&i| (i, rooms[i].name.as_str())), wanted.as_deref())
            };
            if let Some(w) = wanted.as_deref() {
                // Only the named room is ever opened; after 30 s without it the hook gives up.
                static SINCE: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
                static GAVE_UP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                if pick(s).is_none() && SINCE.get_or_init(std::time::Instant::now).elapsed().as_secs() >= 30 && !GAVE_UP.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    matrix_domain::qeprintln!("gnobbi: GNOBBI_EGUI_ROOM {w:?} not in the room list after 30 s; no room selected");
                }
                ctx.request_repaint_after(std::time::Duration::from_millis(500)); // an idle list still gets checked
            }
            let target = wanted.as_deref().and_then(|w| s.sidebar.rooms().iter().find(|r| r.name == w).map(|r| r.scope.clone()));
            if (s.sidebar.selected().is_none() || target.as_ref().is_some_and(|t| s.sidebar.selected().map(|r| &r.scope) != Some(t)))
                && let Some(first) = pick(s)
            {
                let scope = s.sidebar.rooms()[first].scope.clone();
                s.sidebar.select(&scope);
                s.opened = true; // one column: the room, not the list behind it
            }
            // GNOBBI_EGUI_EXPORT=<passphrase> / GNOBBI_EGUI_NEWKEY=1: the two key actions of the Devices window, once.
            if !self.hook_keys
                && let Some(v) = &mut s.verification
                && v.own().is_some()
            {
                if let Ok(pass) = matrix_desktop::hooks::var("GNOBBI_EGUI_EXPORT") {
                    let path = matrix_desktop::hooks::var_os("GNOBBI_EGUI_EXPORT_PATH").map(std::path::PathBuf::from).unwrap_or_default();
                    devices::start_export(v, path, &zeroize::Zeroizing::new(pass));
                    self.hook_keys = true;
                } else if matrix_desktop::hooks::var_os("GNOBBI_EGUI_NEWKEY").is_some() {
                    v.keys = Some(matrix_desktop::key_export::KeysPage::new(matrix_desktop::key_export::KeysKind::Reset));
                    v.reset_recovery(None);
                    self.hook_keys = true;
                }
            }
            // GNOBBI_EGUI_ALIAS=<local>: adds that address to the open room once its addresses are loaded.
            if !self.hook_alias
                && s.aliases.is_some()
                && let Ok(local) = matrix_desktop::hooks::var("GNOBBI_EGUI_ALIAS")
            {
                s.alias_action(matrix_engine::alias::AliasAction::Add { local, make_canonical: None });
                self.hook_alias = true;
            }
            // GNOBBI_EGUI_TYPE=<text>: puts the text in the composer and focuses it (to see the «@» list).
            if !self.hook_type
                && s.messages.is_some()
                && s.members.is_some()
                && let Ok(text) = matrix_desktop::hooks::var("GNOBBI_EGUI_TYPE")
            {
                s.draft = text;
                ctx.memory_mut(|m| m.request_focus(egui::Id::new("composer-text")));
                self.hook_type = true;
            }
            // GNOBBI_EGUI_EMOJI=hover|click|sticker|attach: keeps the small popup shown (hover) or opens the docked drawer on the Emoji (click) or Sticker tab, or the attach menu; for screenshots on a seat without a pointer.
            if s.messages.is_some() && let Ok(mode) = matrix_desktop::hooks::var("GNOBBI_EGUI_EMOJI") {
                static OPENED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                if mode == "attach" {
                    // The desktop attach menu, opened as a click on the paperclip would.
                    if let Some(attach) = ctx.read_response(egui::Id::new("composer-attach")) && !OPENED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                        egui::Popup::open_id(ctx, egui::Popup::default_response_id(&attach));
                    }
                } else if mode == "phone" {
                    // The phone's Emoji | Sticker panel (with GNOBBI_EGUI_TOUCH), opened once.
                    if !OPENED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                        let mut tray = composer_state::Tray::default();
                        // Seed a previous keyboard without reserving the space of a currently open one.
                        let kept = matrix_desktop::hooks::var("GNOBBI_EGUI_PANEL_KEPT").ok().and_then(|v| v.parse().ok()).unwrap_or(0.);
                        tray.observe(kept, false, 0.);
                        tray.toggle(0., 0.);
                        ctx.data_mut(|d| d.insert_temp(egui::Id::new(composer::TRAY_ID), tray));
                    }
                } else if mode == "hover" {
                    let now = ctx.input(|i| i.time);
                    ctx.data_mut(|d| d.insert_temp(egui::Id::new("emoji-hover"), (true, now)));
                } else if !OPENED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    ctx.data_mut(|d| {
                        d.insert_temp(egui::Id::new(stickers::TAB_ID), mode == "sticker");
                        d.insert_temp(egui::Id::new(composer::DOCK_ID), true);
                    });
                }
            }
            // GNOBBI_EGUI_ATTACH=<path>[:<path>...]: attaches those files to the open room's composer once (the same call a drop makes).
            // With GNOBBI_EGUI_ROOM the hooks wait for that room: the list may open another one first.
            let in_room = target.as_ref().is_none_or(|t| s.sidebar.selected().map(|r| &r.scope) == Some(t));
            if s.messages.is_some() && in_room && let Ok(path) = matrix_desktop::hooks::var("GNOBBI_EGUI_ATTACH") {
                static ATTACHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                if !ATTACHED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    let files: Vec<_> = path.split(':').map(std::path::PathBuf::from).collect();
                    s.attach_all(&files, session::Target::Room);
                }
            }
            // A headless seat never focuses the window, and egui drops the text focus with it: say it is focused.
            if self.hook_type && matrix_desktop::hooks::var_os("GNOBBI_EGUI_TYPE").is_some() {
                ctx.input_mut(|i| i.events.push(egui::Event::WindowFocused(true)));
                ctx.memory_mut(|m| m.request_focus(egui::Id::new("composer-text")));
            }
            // GNOBBI_EGUI_SEND=<text>: sends it once into the open room (disposable servers only); GNOBBI_EGUI_SEND_AFTER=<secs>: not before that long after the start.
            if !self.hook_sent
                && in_room
                && matrix_desktop::hooks::var("GNOBBI_EGUI_SEND_AFTER").ok().and_then(|n| n.parse::<u64>().ok()).is_none_or(|n| self.shot.as_ref().is_some_and(|(_, t)| t.elapsed().as_secs() >= n))
                && s.messages.as_ref().is_some_and(|m| !m.events().is_empty())
                && (matrix_desktop::hooks::var_os("GNOBBI_EGUI_ATTACH").is_none() || s.attachment.is_some()) // the files are read in the background: wait for the card
                && let Ok(text) = matrix_desktop::hooks::var("GNOBBI_EGUI_SEND")
            {
                s.send(text);
                self.hook_sent = true;
                self.hook_menu_at = Some(std::time::Instant::now());
            }
            // View «viewer»: the viewer on the room's first picture once it is loaded; GNOBBI_EGUI_VIEWER_STEP=<n> then steps n pictures on, 4 s later.
            // GNOBBI_EGUI_UPLOAD_FIXTURE=1: one upload card at 40 %.
            if view == "viewer" && s.viewer.is_none() && self.hook_viewer.is_none() && let Some(item) = s.viewer_start() {
                s.open_viewer(item.id, item.video, item.name);
                self.hook_viewer = Some((std::time::Instant::now(), false));
            }
            if let Some((at, false)) = self.hook_viewer && at.elapsed().as_secs() >= 4 && let Some(n) = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEWER_STEP").ok().and_then(|n| n.parse().ok()) {
                s.step_viewer(n);
                self.hook_viewer = Some((at, true));
            }
            if matrix_desktop::hooks::var_os("GNOBBI_EGUI_UPLOAD_FIXTURE").is_some() && s.uploads.is_empty() {
                s.uploads.push(session::Upload { id: matrix_engine::sending::fresh_transaction_id(), name: "vacanze-2026.mov".into(), sent: 12 << 20, total: 30 << 20, room: None });
            }
            // View «thread»: the drawer of the room's first thread; GNOBBI_EGUI_THREAD_TYPE=<text> is typed into its composer.
            if view == "thread"
                && s.thread.is_none()
                && let Some(matrix_domain::TimelineId::Server(root)) = s.messages.as_ref().and_then(|m| m.events().iter().find(|e| e.thread.is_some()).map(|e| e.id.id.clone()))
            {
                s.open_thread(root);
                if let (Some(th), Ok(text)) = (&mut s.thread, matrix_desktop::hooks::var("GNOBBI_EGUI_THREAD_TYPE")) { th.draft = text; }
            }
            // View «menu»: right-click menu of the newest message, a few seconds after the send.
            if view == "menu"
                && let Some(at) = self.hook_menu_at
                && at.elapsed().as_secs() >= 6
                && s.menu.is_none()
                && let Some(id) = s.messages.as_ref().and_then(|m| m.events().last().map(|e| e.id.clone()))
            {
                s.open_menu(id, egui::pos2(900., 300.));
                self.hook_menu_at = None;
            }
            // Views «sp-menu», «sp-info», «sp-members», «sp-add»: a space (the one named in GNOBBI_EGUI_ROOM, else the first) is picked in the rail, then its menu or window is shown.
            if let Some(page) = view.strip_prefix("sp-") {
                let first = s.sidebar.spaces().find(|r| wanted.as_deref().is_none_or(|w| r.name == w)).map(|r| r.scope.clone());
                if s.sidebar.active_space().is_none() && first.is_some() {
                    s.sidebar.set_space(first);
                }
                // «sp-exit»: the confirmation window once the space may be left; GNOBBI_EGUI_CONFIRM=forget|keep confirms it, once.
                if page == "exit" && !self.hook_member && let Some(scope) = s.sidebar.active_space().cloned() {
                    match &s.space_facts {
                        None => s.space_facts_for(scope),
                        Some((_, Some(c))) if space::leave_block(s.sidebar.rooms(), &scope, c).is_none() => {
                            self.hook_member = true;
                            match matrix_desktop::hooks::var("GNOBBI_EGUI_CONFIRM") {
                                Ok(how) => s.leave_space(scope, how == "forget"),
                                Err(_) => s.space_exit = Some((scope, false)),
                            }
                        }
                        _ => {}
                    }
                }
                if !matches!(page, "menu" | "exit") && s.space_view.is_none() && let Some(scope) = s.sidebar.active_space().cloned() {
                    s.open_space(scope, page == "members");
                }
                if page == "add" && let Some(v) = &mut s.space_view && matches!(v.children, Some(Ok(_))) && v.adding.is_none() {
                    v.adding = Some(crate::space::AddPick::default());
                }
            }
            // GNOBBI_EGUI_MEMBER=profile|role: the card of the first other member, or of the last one, who is made «Moderatore» once the rights are in.
            if !self.hook_member
                && let Ok(what @ ("profile" | "role")) = matrix_desktop::hooks::var("GNOBBI_EGUI_MEMBER").as_deref()
                && let Some(user) = s.members.as_ref().and_then(|l| {
                    let mut others = l.rows().iter().filter(|m| m.user_id != s.user);
                    if what == "role" { others.next_back() } else { others.next() }.map(|m| m.user_id.clone())
                })
            {
                if s.profile.is_none() {
                    s.open_profile(user);
                    self.hook_member = what == "profile";
                } else if s.rights.is_some() {
                    self.hook_member = true;
                    s.moderate(user, matrix_engine::operations::Moderation::SetPower(50));
                }
            }
            // GNOBBI_EGUI_MEMBER=kick|ban|invite|unban: that action on the first other (or first banned) member, once the rights and the lists are in.
            // With GNOBBI_EGUI_CONFIRM the «Espelli»/«Blocca» window is confirmed too (reason from GNOBBI_EGUI_REASON).
            if !self.hook_member
                && let Ok(what) = matrix_desktop::hooks::var("GNOBBI_EGUI_MEMBER")
                && let Some(a) = s.admin.as_ref().filter(|a| a.perms.can_kick || a.perms.can_invite)
            {
                let list = s.space_view.as_ref().and_then(|v| v.members.as_ref()).or(s.members.as_ref()).map(|l| l.rows());
                let act = match (what.as_str(), list.and_then(|l| l.iter().find(|m| m.user_id != s.user)), a.banned.as_ref().ok().and_then(|b| b.first())) {
                    ("invite", _, _) => Some(members::Act::Invite),
                    ("kick" | "ban", Some(m), _) => Some(members::Act::Ask { user_id: m.user_id.clone(), name: m.name.clone(), ban: what == "ban" }),
                    ("unban", _, Some(b)) => Some(members::Act::Unban(b.user_id.clone())),
                    _ => None,
                };
                if let Some(act) = act {
                    self.hook_member = true;
                    s.member_act(act);
                    // GNOBBI_EGUI_TERM=<text>: typed in the «Invita» search.
                    if what == "invite" { s.new_term = matrix_desktop::hooks::var("GNOBBI_EGUI_TERM").unwrap_or_default(); }
                    if let Some(a) = &mut s.admin
                        && let Some(d) = &mut a.dialog
                    {
                        d.reason = matrix_desktop::hooks::var("GNOBBI_EGUI_REASON").unwrap_or_default();
                        if matrix_desktop::hooks::var_os("GNOBBI_EGUI_CONFIRM").is_some() {
                            a.busy = true;
                            use matrix_engine::operations::Moderation;
                            let (scope, user, action) = (a.scope.clone(), d.user_id.clone(), if d.ban { Moderation::BanWith(d.reason.clone()) } else { Moderation::KickWith(d.reason.clone()) });
                            s.moderate_in(scope, user, action);
                        }
                    }
                }
            }
            // Views «join-<state>» / «qjoin-<state>» (state: go, slow, missing, offline, unreachable, generic): «Unisciti» / the quick search with a join seeded in that state; nothing is sent.
            if let Some((quick, kind)) = view.strip_prefix("join-").map(|k| (false, k)).or(view.strip_prefix("qjoin-").map(|k| (true, k))) {
                use matrix_engine::{join::JoinPhase, operations::OperationError};
                let demo = "#grande:matrix.org";
                let mut join = join::JoinState::default();
                join.start();
                match kind {
                    "slow" => join.apply(JoinPhase::Slow, true),
                    "missing" => join.apply(JoinPhase::Refused(OperationError::Unavailable), true),
                    "offline" => join.apply(JoinPhase::Unconfirmed, false),
                    "unreachable" => join.apply(JoinPhase::Unconfirmed, true),
                    "generic" => join.apply(JoinPhase::Refused(OperationError::InvalidInput), true),
                    _ => {}
                }
                s.joins.insert(demo.to_owned(), join);
                if quick {
                    s.quick_open = true;
                    s.new_term = "grande".to_owned();
                    let hit = matrix_engine::operations::DirectoryRoom { room_id: demo.to_owned(), alias: None, name: "Stanza grande".to_owned(), topic: None, members: 40000, avatar_url: None, world_readable: false, guest_can_join: false, join_rule: "public".to_owned(), origin: "matrix.org".to_owned() };
                    s.public_rooms = matrix_engine::search::SearchState::Results { term: s.new_term.clone(), hits: vec![hit], more: matrix_engine::search::More::None };
                } else if !s.new_open {
                    s.new_open = true;
                    self.new_form.prefill_join(demo);
                }
            }
            match view.as_str() {
                "info" => s.info_open = true,
                // Test hook: the card of the first other member opened as a click on a sender in the chat does.
                "chat-profile" if s.profile.is_none() && let Some(user) = s.members.as_ref().and_then(|l| l.rows().iter().find(|m| m.user_id != s.user).map(|m| m.user_id.clone())) => s.open_profile_from_chat(user),
                "search" => s.search_open = true,
                // Test hook: «Media, files and links» (GNOBBI_EGUI_SHARED_TAB=videos|files|links picks the tab) 30 s after the hook's own send, once it is in the room.
                "shared" if s.shared.is_none() && self.hook_sent && self.hook_menu_at.is_some_and(|t| t.elapsed().as_secs() >= 30) => {
                    s.info_open = true;
                    s.open_shared(match matrix_desktop::hooks::var("GNOBBI_EGUI_SHARED_TAB").as_deref() { Ok("videos") => shared::Tab::Videos, Ok("files") => shared::Tab::Files, Ok("links") => shared::Tab::Links, _ => shared::Tab::Photos });
                }
                // Test hook: GNOBBI_EGUI_TERM=<text> typed in the room list's field after GNOBBI_EGUI_TERM_AFTER seconds, so the index has filled (the messages of every room are searched for real).
                "list-search" | "list-search-open" if s.query.is_empty() && self.shot.as_ref().is_some_and(|(_, t0)| t0.elapsed().as_secs() >= matrix_desktop::hooks::var("GNOBBI_EGUI_TERM_AFTER").ok().and_then(|v| v.parse().ok()).unwrap_or(0)) => {
                    s.query = matrix_desktop::hooks::var("GNOBBI_EGUI_TERM").unwrap_or_default();
                    s.sidebar.set_query(&s.query);
                }
                // The same, then the first message found is chosen once (as a tap would): its room opens on that message.
                "list-search-open" if !self.hook_hit => {
                    if let matrix_engine::operations::MessageSearchState::Results { hits, .. } = &s.all_search
                        && let Some(hit) = hits.first().cloned()
                    {
                        self.hook_hit = s.open_message_hit(&hit);
                    }
                }
                "devices" => self.rail.set_devices(true),
                "new" => s.new_open = true,
                // Test hook (runs every frame, so only while closed): «Esplora stanze pubbliche», with a term when written «explore-<term>».
                // Test hook: the dialog over a fake directory whose next page never arrives (the spinner under the rows).
                "explore-loading" => {
                    if s.explore.is_none() { s.open_explore(); }
                    let room = |n: u64| matrix_engine::operations::DirectoryRoom { room_id: format!("!r{n}:x"), alias: Some(format!("#r{n}:x")), name: format!("Stanza {n}"), topic: Some("Argomento".to_owned()), members: 10 * n, avatar_url: None, world_readable: false, guest_can_join: false, join_rule: "public".to_owned(), origin: "x".to_owned() };
                    s.public_rooms = matrix_engine::search::SearchState::Results { term: String::new(), hits: (1..=3).map(room).collect(), more: matrix_engine::search::More::Loading };
                }
                // Test hook: the dialog on «Altro server…» with x.org typed; «-on»: x.org already a favorite (filled star).
                "explore-star" | "explore-star-on" if s.explore.is_none() => {
                    s.open_explore();
                    if let Some(e) = &mut s.explore { e.preview(view == "explore-star-on"); }
                }
                v if v.starts_with("explore") && s.explore.is_none() => {
                    s.open_explore();
                    if let (Some(e), Some(term)) = (&mut s.explore, v.strip_prefix("explore-")) { e.set_term(term); }
                }
                "space" | "space-public" => {
                    s.new_open = true;
                    self.new_form.open_space(view == "space-public");
                }
                "poll" => s.poll_open = true,
                "location" => location::seed(ctx, location::sample()),
                "location-denied" => location::seed(ctx, location::Outcome::Denied),
                // «reply»: the reply banner over the composer; «message-menu»: the menu of the last message.
                "reply" | "message-menu" if s.target.is_none() && s.menu.is_none() => {
                    if let Some(id) = s.messages.as_ref().and_then(|m| m.events().last().map(|e| e.id.clone())) {
                        s.open_menu(id, ctx.content_rect().center());
                        if view == "reply" { s.begin(composer::Mode::Reply); }
                    }
                }
                "settings" => self.rail.set_settings(true),
                "notifications" => self.rail.set_category(rail::Category::Notifications),
                "privacy" if self.rail.category.is_none() => self.rail.set_category(rail::Category::Privacy),
                "chat" => self.rail.set_category(rail::Category::Chat),
                "data" => self.rail.set_category(rail::Category::Data),
                "language" => self.rail.set_category(rail::Category::Language),
                "system" => self.rail.set_category(rail::Category::System),
                // «Send feedback» as if tapped; once more after a failure, as a retry by the user.
                "feedback" if s.sync == Some(RoomSyncStatus::Ready) => {
                    static TAPS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
                    let taps = TAPS.load(std::sync::atomic::Ordering::Relaxed);
                    if taps == 0 || (taps == 1 && s.room_error.is_some()) {
                        TAPS.store(taps + 1, std::sync::atomic::Ordering::Relaxed);
                        s.send_feedback();
                    }
                }
                "accounts" => self.rail.set_accounts(true),
                "customize" => self.rail.set_customize(true),
                #[cfg(feature = "calls")]
                "call-audio" => self.rail.set_call_audio(true),
                #[cfg(feature = "calls")]
                "call-test" => self.rail.set_call_test(true),
                _ => {}
            }
        }
    }

    /// Tray clicks, the menu and icon state, and what closing the window does (hide when the tray can be reached).
    #[cfg(any(target_os = "ios", target_os = "android"))]
    fn tray(&mut self, ctx: &egui::Context) {
        // mobile: no tray, no close-to-tray; the icon badge is the unread total of every account.
        let total = matrix_desktop::notifications::badge_total(self.session.iter().chain(self.parked.iter().map(|p| &p.session)).map(|s| s.unread_total()));
        matrix_desktop::notifications::set_badge(total, ctx.input(|i| i.focused));
    }

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    fn tray(&mut self, ctx: &egui::Context) {
        use matrix_desktop::tray_menu::{CloseAction, TrayAction, close_action, tray_menu};
        let show = |ctx: &egui::Context| {
            #[cfg(target_os = "macos")]
            mac_app(false);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        };
        #[cfg(target_os = "macos")]
        if self.menubar.as_ref().is_none_or(|(_, lang)| *lang != matrix_desktop::i18n::current()) {
            self.menubar = Some((matrix_desktop::tray::mac_menubar(), matrix_desktop::i18n::current()));
        }
        // The Dock click (or Cmd+Tab) shows the app without a tray action.
        if ctx.input(|i| i.focused) {
            self.window_visible = true;
        }
        let reachable = self.tray.as_ref().is_some_and(|t| t.host_present());
        // Ctrl/Cmd+Q is a real quit (not hide-to-tray), also while a TextEdit has the focus; Super+Q reaches us as a close request.
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Q)) {
            self.quitting = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        let actions = self.tray.as_ref().map(|tray| tray.actions()).unwrap_or_default();
        if !actions.is_empty() {
            for action in actions {
                match action {
                    TrayAction::ToggleWindow if self.window_visible => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                    }
                    TrayAction::ToggleWindow | TrayAction::ShowWindow => {
                        show(ctx);
                        self.window_visible = true;
                    }
                    TrayAction::ToggleNotifications => {
                        let on = !self.prefs.notifications;
                        self.prefs.notifications = on;
                        if let Some(dirs) = &self.dirs {
                            Preferences::update_later(dirs, move |p| p.notifications = on, |_| {});
                        }
                    }
                    TrayAction::Quit => {
                        self.quitting = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    TrayAction::Settings => {
                        show(ctx);
                        self.window_visible = true;
                        self.rail.set_settings(true);
                    }
                    TrayAction::Edit(edit) => match edit_input(edit) {
                        EditInput::Request(cmd) => ctx.send_viewport_cmd(cmd),
                        EditInput::Key(key, modifiers) => ctx.input_mut(|i| {
                            i.events.push(egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers });
                        }),
                    },
                    TrayAction::SwitchAccount(id) => {
                        if let Some(dirs) = &self.dirs {
                            let catalog = matrix_desktop::AccountCatalog::load(dirs);
                            if let Some(path) = catalog.data_dir(dirs, id) {
                                if let Some(i) = self.parked.iter().position(|p| p.root == path) { self.switch_to(i); }
                                show(ctx);
                                self.window_visible = true;
                            }
                        }
                    }
                }
            }
        }
        if ctx.input(|i| i.viewport().close_requested())
            && !self.quitting
            && close_action(self.prefs.closes_to_tray(settings::os()), reachable) == CloseAction::HideToTray
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            #[cfg(target_os = "macos")]
            mac_app(true);
            #[cfg(not(target_os = "macos"))]
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.window_visible = false;
            #[cfg(feature = "calls")]
            for s in self.session.iter_mut().chain(self.parked.iter_mut().map(|p| &mut p.session)) {
                s.calls.stop_share();
            }
        }
        if let Some(tray) = &mut self.tray {
            let mut rows = Vec::new();
            if let Some(dirs) = &self.dirs {
                let catalog = matrix_desktop::AccountCatalog::load(dirs);
                for entry in catalog.accounts() {
                    let Some(path) = catalog.data_dir(dirs, entry.id) else { continue };
                    let current = path == self.root;
                    let session = if current { self.session.as_ref() } else { self.parked.iter().find(|p| p.root == path).map(|p| &p.session) };
                    let Some(session) = session else { continue };
                    let unread = session.sidebar.navigation_entries().first().map_or(0, |e| e.unread);
                    // The server in brackets tells apart accounts with the same name (Marco, 19/11); the unread count follows after a dot.
                    let server = entry.user_id.as_deref().and_then(|u| u.split_once(':')).map(|(_, s)| s);
                    let label = match server { Some(s) => format!("{} ({s})", session.account_name), None => session.account_name.clone() };
                    let name = crate::list::clean_single_line(&if unread > 0 { format!("{label} · {unread}") } else { label });
                    rows.push(matrix_desktop::AccountRow { id: entry.id, initials: matrix_desktop::initials(&session.account_name), name, user_id: session.user.clone(), avatar: None, current, unread, mentions: 0 });
                }
            }
            let unread = rows.iter().fold(0u64, |n, row| n.saturating_add(row.unread));
            let items = tray_menu(self.window_visible, self.prefs.notifications, &rows);
            tray.update(&items, unread, Vec::new());
        }
    }

    fn shell(&mut self, ui: &mut egui::Ui, t: &DesignTokens) {
        let state = match self.session.as_ref().and_then(|s| s.sync) {
            Some(RoomSyncStatus::Ready) => i18n::t("Connected"),
            Some(RoomSyncStatus::AuthenticationFailed) => i18n::t("Sign-in failed"),
            Some(RoomSyncStatus::SyncFailed) => i18n::t("Sync interrupted"),
            _ => i18n::t("Connecting…"),
        };
        // A call in full screen is alone on the window: its bar and its pictures.
        #[cfg(feature = "calls")]
        if self.call_full_screen() {
            self.call_bar(ui, t, false);
            return;
        }
        // One layout switch: Compact = one column (list, or chat, or a side panel); the old «narrow» middle tier is gone.
        let single = layout::compact(ui.ctx());
        if !single {
            self.list_open = false;
        }
        // Test hook: GNOBBI_EGUI_VIEW=list shows the list of a narrow window without a click.
        if single && matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").as_deref() == Ok("list") {
            self.list_open = true;
        }
        let drag = self.back_swipe(ui, single);
        let side = self.side_on_top_now(ui, single);
        let covered = side.is_some();
        // One column with a room: the chat slides over the list; while it is on the way both pages are drawn, each in its shifted rect.
        let sliding = single && !self.rail.any_drawer() && self.session.as_ref().is_some_and(|s| s.sidebar.has_page());
        // shortcut: a side panel (info, member, search, thread) is part of the chat page, so the page does not follow the finger while one is on top (the swipe closes it on release); give the panels their own page to animate them.
        let held = match drag { Some(mobile::BackDrag::Moving(p)) if !covered => Some(p), _ => None };
        let both = self.nav.step(sliding, self.list_open, held, std::time::Instant::now(), mobile::reduce_motion());
        let screen_width = ui.ctx().viewport_rect().width();
        let (mut list_dx, chat_dx) = if both { mobile::nav_offsets(self.nav.progress, screen_width, dir::rtl()) } else { (0., 0.) };
        // A drawer page on its way over the list: the list trails under it like under the chat.
        if single && self.list_open && !both {
            list_dx = mobile::nav_offsets(1. - rail::pages_open(ui.ctx()).1, screen_width, dir::rtl()).0;
        }
        let show_list = self.list_open || both;
        // A phone on its chat list has no header: the call bar takes the top before the list does.
        #[cfg(feature = "calls")]
        let on_list = single && self.list_open && !both;
        #[cfg(feature = "calls")]
        if on_list {
            self.call_bar(ui, t, false);
        }
        let (pick_account, list_only) = self.rail_and_list(ui, t, single, both, list_dx, show_list);
        if let Some((i, scope)) = self.merged_open.take() {
            self.open_merged_room(i, scope);
        }
        if let Some((i, scope)) = self.rail.foreign.take() {
            if self.switch_to(i) && let Some(s) = &mut self.session { s.sidebar.set_space(Some(scope)); }
        }
        if let Some((i, hit)) = self.merged_hit.take() {
            self.open_account_hit(i, &hit);
        }
        let (pick, list_only) = account_switch_effect(pick_account, &self.root, list_only);
        if let Some(root) = pick {
            self.rail.one_account = true;
            // Merged list kept after the pick: the new account shows the view and search the list had.
            let view = self.session.as_ref()
                .filter(|s| matrix_desktop::unified_applies(self.prefs.unified_list, self.prefs.unified_all, true, self.parked.len(), s.sidebar.active_space().is_some()))
                .map(|s| (s.sidebar.unread_view(), s.query.clone()));
            self.open_account(root);
            if let (Some((unread_view, query)), Some(s)) = (view, &mut self.session) {
                matrix_desktop::carry_view(&mut s.sidebar, unread_view, &query);
                s.query = query;
            }
        }
        if list_only {
            self.overlays(ui, t);
            return;
        }
        let mut over = both.then(|| {
            mobile::nav_cover(ui, self.nav.progress, chat_dx, list_fill(t));
            mobile::nav_layer(ui, chat_dx)
        });
        let ui: &mut egui::Ui = match &mut over { Some(layer) => layer, None => ui };
        // The chat's header and the bars under it belong to the chat: a page on top of it (one column) is alone, with its own «back».
        if !covered {
            self.header(ui, t, state, single);
        }
        #[cfg(feature = "calls")]
        if !on_list {
            self.call_bar(ui, t, !covered);
        }
        #[cfg(feature = "calls")]
        if !covered {
            self.call_join(ui, t);
        }
        if !covered && let Some(s) = &mut self.session {
            pinned::show_bar(ui, s, t);
        }
        self.info_panel(ui, t, single, side);
        self.member_panel(ui, t, single, side);
        self.search_panel(ui, t, single, side);
        self.thread_panel(ui, t, single, side);
        // After the side panels, so it takes the chat's column only; before the composer, which must not repeat what it offers.
        #[cfg(feature = "mt-local")]
        if !covered { self.translation_bar(ui, t); }
        self.composer_bar(ui, t, covered);
        self.overlays(ui, t);
        self.timeline_panel(ui, t, covered);
        // On the way the pages take no taps or scrolls: a shield on top of both swallows them (the finger that drags is already down).
        if both && !self.nav.dragging {
            ui.interact(ui.ctx().viewport_rect(), egui::Id::new("nav-shield"), egui::Sense::click_and_drag());
        }
    }

    /// The translation bar over the messages of the open room.
    #[cfg(feature = "mt-local")]
    fn translation_bar(&mut self, ui: &mut egui::Ui, t: &DesignTokens) {
        let (Some(s), Some(dirs)) = (&mut self.session, &self.dirs) else { return };
        let Some(messages) = &s.messages else { return };
        if s.sidebar.selected_invite().is_some() || s.sidebar.selected().is_none_or(|r| r.scope != *messages.scope()) { return; }
        s.translate.top_bar_ui(ui, &self.prefs, dirs, messages.scope(), messages.events().iter(), t);
    }

    /// What was picked on the translation bars and chat menus of every account, main window and separate ones.
    #[cfg(feature = "mt-local")]
    fn translation_choices(&mut self) {
        let Some(dirs) = &self.dirs else { return };
        for s in self.session.iter_mut().chain(self.parked.iter_mut().map(|p| &mut p.session)) {
            s.translate.apply(&mut self.prefs, dirs);
        }
    }

    /// Left-edge swipe = the back button; the chat follows the finger.
    fn back_swipe(&mut self, ui: &mut egui::Ui, single: bool) -> Option<mobile::BackDrag> {
        let ctx = ui.ctx().clone();
        // Back closes what is on top first: the viewer, then (below) the message menu, the panel, the chat.
        let key = mobile::back_key(&ctx);
        #[cfg(feature = "calls")]
        if key && self.session.iter_mut().chain(self.parked.iter_mut().map(|p| &mut p.session)).any(|s| s.call_video.close_full()) { return None; }
        if key && self.session.as_mut().is_some_and(|s| s.close_viewer()) { return None; }
        if key && self.session.as_mut().is_some_and(|s| s.poll_votes.take().is_some()) { return None; }
        if key && self.session.as_mut().is_some_and(|s| std::mem::take(&mut s.threads_open)) { return None; }
        let drag = if !(single && !self.list_open && !self.rail.any_drawer()) { None } else if key {
            let menu = self.session.as_ref().is_some_and(|s| s.lift.is_some());
            if !menu && composer::back_phone_panel(&ctx) { None } else { Some(mobile::BackDrag::Released(true)) }
        } else { mobile::back_drag(&ctx) };
        // The touch menu is open: the swipe closes it and goes no further.
        let drag = match &mut self.session {
            Some(s) if drag.is_some() && s.lift.is_some() => {
                if s.menu.is_some() { s.close_menu(); }
                mobile::cancel_back_drag(ui.ctx());
                None
            }
            // An opaque page (poll results, the threads list) is on top: the swipe closes it and goes no further.
            Some(s) if drag.is_some() && (s.poll_votes.is_some() || s.threads_open) => {
                (s.poll_votes, s.threads_open) = (None, false);
                mobile::cancel_back_drag(ui.ctx());
                None
            }
            _ => drag,
        };
        if let Some(mobile::BackDrag::Released(back)) = drag {
            self.list_open = back;
        }
        drag
    }

    /// The side panel on top (one column only), after «Back» has closed what it had to.
    fn side_on_top_now(&mut self, ui: &mut egui::Ui, single: bool) -> Option<Side> {
        let mut side = None;
        if let Some(s) = &mut self.session {
            let room = s.sidebar.selected().map(|r| r.scope.clone());
            // A room just created, joined or opened from an alert is shown, not left behind the list.
            let started = egui::Id::new("shell-started");
            let opened = std::mem::take(&mut s.opened);
            if opened {
                self.list_open = false;
            }
            // The open chat was left: back to the list, not into another chat.
            if std::mem::take(&mut s.left_open) {
                self.list_open = true;
            }
            // Started as one column (a phone): the list comes first, the room reopened from the last run stays behind it.
            if single && !opened && ui.data(|d| d.get_temp::<bool>(started)).is_none() {
                self.list_open = true;
            }
            ui.data_mut(|d| d.insert_temp(started, true));
            #[cfg(debug_assertions)]
            if room.is_some() && matrix_desktop::hooks::var_os("GNOBBI_DEBUG_LONGPRESS_MSG").is_some() {
                self.list_open = false; // test hook: the long-pressed message needs the chat on screen
            }
            s.settle_chat_profile();
            if single {
                side = side_on_top((s.info_open || s.chat_profile.is_some()) && room.is_some(), s.main_profile(), s.search_open, s.thread.is_some());
                // «Back» closes the side panel on top before it shows the list.
                if self.list_open && room.is_some() && let Some(top) = side {
                    match top {
                        Side::Member => s.profile = None,
                        Side::Info => if s.members_page { s.members_page = false } else if let Some(scope) = s.shared.as_ref().filter(|x| !x.in_window).map(|x| x.scope.clone()) { s.close_shared(scope); } else { s.info_open = false },
                        Side::Search => s.search_open = false,
                        Side::Thread => s.thread = None,
                    }
                    self.list_open = false;
                    s.settle_chat_profile();
                    side = side_on_top(s.info_open || s.chat_profile.is_some(), s.main_profile(), s.search_open, s.thread.is_some());
                }
                // Without a room there is nothing to show but the list.
                self.list_open |= !s.sidebar.has_page();
            }
        }
        side
    }

    /// The spaces rail and the room list left of the chat: the account picked in the rail menu and whether only the list is on screen.
    fn rail_and_list(&mut self, ui: &mut egui::Ui, t: &DesignTokens, single: bool, both: bool, list_dx: f32, show_list: bool) -> (Option<std::path::PathBuf>, bool) {
        // The shown account sits on top of the spaces rail: a click lists the others, each with a dot below it (filled = unread).
        let mut pick_account = None;
        let mut list_only = false;
        let mut others = Vec::new();
        let (active_id, active_label, account) = self.account_rows(&mut others);
        // The badges of «Non lette» and «Tutte le chat» count every account, the parked ones too (cached per sidebar, no walk of the rooms).
        // With «Lista unica» off they count the shown account only, as the list does.
        let totals = matrix_desktop::badge_totals(self.prefs.unified_list, self.session.iter().chain(self.parked.iter().map(|p| &p.session)).map(|s| s.sidebar.counts()));
        if let Some(session) = &mut self.session {
            if std::mem::take(&mut self.rail.feedback) {
                session.send_feedback();
                self.rail.close_drawers();
            }
            // «Lista unica»: the rail and «Organizza spazi» hold the spaces of every account, also while a space is open (the list then narrows, they do not).
            let every = matrix_desktop::rail_unified(self.prefs.unified_list, self.prefs.unified_all, self.parked.len());
            let spaces = if every { rail_others(self.dirs.as_ref(), &self.parked, &self.rail.layouts) } else { Vec::new() };
            if every { rail::observe(&mut self.rail, &session.sidebar, account, &spaces, self.dirs.as_ref()); }
            rail::edit_window(ui.ctx(), session, &mut self.new_form, &mut self.rail, account, &spaces, self.dirs.as_ref(), t);
            let mut under = (both || list_dx != 0.).then(|| mobile::nav_layer(ui, list_dx));
            let ui: &mut egui::Ui = match &mut under { Some(layer) => layer, None => &mut *ui };
            if !single || show_list {
                if single { mobile::rail_background(ui, chat_background(t), list_dx); }
                pick_account = rail_panel(ui, session, &mut self.rail, account, totals, &spaces, &others, (&active_label, &active_id), t);
            }
            // More than one running account and no account or space picked in the rail: the list holds the rooms of all of them.
            let merged = matrix_desktop::unified_applies(self.prefs.unified_list, self.prefs.unified_all, self.rail.one_account, self.parked.len(), session.sidebar.active_space().is_some());
            let unified = merged.then(|| list::Unified { parked: &mut self.parked, cache: &mut self.merged, open: &mut self.merged_open, hit: &mut self.merged_hit });
            if !single || show_list {
                // One column: the list takes the whole width left of the rail and the chat is not drawn; a tap on a row, the open one too, goes to the chat.
                let list_fill = list_fill(t);
                if single {
                    narrow_list(ui, session, &mut self.list_open, &self.root, self.dirs.as_ref(), list_fill, unified, t);
                } else {
                    wide_list(ui, session, &mut self.prefs, &self.root, self.dirs.as_ref(), list_fill, unified, t);
                }
                if single && !both {
                    list_only = true;
                }
            }
        }
        (pick_account, list_only)
    }

    /// The other accounts (parked or in the catalog) and the shown one, for the rail.
    fn account_rows(&mut self, others: &mut Vec<(std::path::PathBuf, String, String, avatar::Avatar, Option<u64>)>) -> (String, String, u64) {
        let unread = |s: &Session| s.sidebar.navigation_entries().first().map_or(0, |e| e.unread);
        let catalog = self.dirs.as_ref().map(matrix_desktop::AccountCatalog::load);
        let entry_for = |root: &std::path::Path| catalog.as_ref().zip(self.dirs.as_ref()).and_then(|(c, d)| c.accounts().iter().find(|e| c.data_dir(d, e.id).as_deref() == Some(root)));
        *others = self.parked.iter().map(|p| {
            let entry = entry_for(&p.root);
            let id = entry.and_then(|e| e.user_id.as_deref()).unwrap_or(&p.session.user);
            let name = account_row_label(Some(&p.session.account_name), entry.map(|e| e.label.as_str()), Some(id));
            (p.root.clone(), name.to_owned(), id.to_owned(), p.session.own_avatar(), Some(unread(&p.session)))
        }).collect();
        if let (Some(c), Some(d)) = (&catalog, &self.dirs) {
            for entry in c.accounts() {
                if let Some(root) = c.data_dir(d, entry.id)
                    && root != self.root && !others.iter().any(|row| row.0 == root)
                {
                    let id = entry.user_id.as_deref().unwrap_or("");
                    let name = account_row_label(None, Some(&entry.label), Some(id));
                    others.push((root, name.to_owned(), id.to_owned(), avatar::Avatar::Missing, None));
                }
            }
        }
        let active_entry = entry_for(&self.root);
        let active_id = active_entry.and_then(|e| e.user_id.as_deref()).filter(|id| !id.trim().is_empty()).or_else(|| self.session.as_ref().map(|s| s.user.as_str())).unwrap_or_default().to_owned();
        let active_label = account_row_label(self.session.as_ref().map(|s| s.account_name.as_str()), active_entry.map(|e| e.label.as_str()), Some(&active_id)).to_owned();
        // The catalog lists the account once its login is recorded; until then the layout is the default one, kept under 0.
        if self.recorded && self.rail_account.as_ref().is_none_or(|(root, _)| *root != self.root)
            && let Some(d) = &self.dirs
        {
            self.rail_account = matrix_desktop::AccountCatalog::load(d).id_for_root(d, &self.root).map(|id| (self.root.clone(), id.as_u64()));
        }
        let account = self.rail_account.as_ref().filter(|(root, _)| *root == self.root).map_or(0, |(_, id)| *id);
        (active_id, active_label, account)
    }

    /// Whether the running call has the window; one that is over gives it back here, whichever screen follows.
    #[cfg(feature = "calls")]
    fn call_full_screen(&mut self) -> bool {
        let now = std::time::Instant::now();
        let sessions = self.session.iter_mut().chain(self.parked.iter_mut().map(|p| &mut p.session));
        sessions.fold(false, |any, s| s.call_video.keeps_full_screen(s.calls.model.phase(now)) || any)
    }

    /// The bar of the running call, of whichever account has it: it follows the user into every room.
    /// `people`: the chat is on screen, so the call of a group lists who is in it, in its own room.
    #[cfg(feature = "calls")]
    fn call_bar(&mut self, ui: &mut egui::Ui, t: &DesignTokens, people: bool) {
        let shown = self.session.as_ref().is_some_and(|s| s.calls.model.call.is_some());
        let sessions = self.session.iter_mut().chain(self.parked.iter_mut().map(|p| &mut p.session));
        let Some(s) = sessions.into_iter().find(|s| s.calls.model.call.is_some()) else { return };
        let Some(phase) = s.calls.model.phase(std::time::Instant::now()) else { return };
        let room = s.calls.model.call.as_ref().and_then(|c| s.sidebar.rooms().iter().find(|r| r.scope.room_id.as_str() == c.room));
        let name = calls::name(room.map(|r| r.name.as_str()), s.calls.model.call.as_ref().map_or("", |c| c.caller.as_str()));
        let camera = Some(s.calls.model.camera());
        let flip = cfg!(any(target_os = "ios", target_os = "android"));
        let group = s.calls.model.call.as_ref().is_some_and(|c| c.group());
        let share = matrix_desktop::call::share_available().then(|| s.calls.model.share());
        if let Some(press) = calls::bar(ui, &calls::Bar { name: &name, phase, camera, flip, group, share, speaker: s.calls.model.speaker() }, t) {
            match press {
                matrix_desktop::call_state::Press::Retry => s.retry_call(),
                press => s.calls.press(press),
            }
            ui.ctx().request_repaint();
        }
        if people
            && shown
            && group
            && !matches!(phase, calls::Phase::Failed(_))
            && let Some(open) = s.sidebar.selected().map(|r| r.scope.room_id.as_str().to_owned())
            && s.calls.model.call.as_ref().is_some_and(|c| c.room == open)
        {
            call_people(ui, s, &open, true, |ui, people| group_calls::people(ui, people, t));
        }
        s.call_video.show(ui, &s.calls.screen, &name, t);
    }

    /// «Join»: the call that runs in the open group while we are out of it.
    #[cfg(feature = "calls")]
    fn call_join(&mut self, ui: &mut egui::Ui, t: &DesignTokens) {
        let Some(s) = &mut self.session else { return };
        let Some(room) = s.sidebar.selected().filter(|r| session::group_call(&r.info)).map(|r| r.scope.room_id.as_str().to_owned()) else { return };
        // In it, or it failed to start here: the call bar says it.
        if s.calls.model.call.as_ref().is_some_and(|c| c.room == room) || s.calls.model.seats(&room, false).is_empty() {
            return;
        }
        let allowed = !s.calls.model.busy() && s.calls.model.rooms.get(&room).is_some_and(|r| r.allowed);
        let mut join = false;
        call_people(ui, s, &room, false, |ui, people| join = group_calls::join_bar(ui, people, allowed, t));
        if join {
            // The engine rings nobody when somebody is in the call already.
            s.call(Some(&room));
            ui.ctx().request_repaint();
        }
    }

    /// The card of a call that comes in, whatever is on screen; none while a call runs.
    #[cfg(feature = "calls")]
    fn call_ring(&mut self, ctx: &egui::Context, t: &DesignTokens) {
        let mut sessions: Vec<_> = self.session.iter_mut().chain(self.parked.iter_mut().map(|p| &mut p.session)).collect();
        if sessions.iter().any(|s| s.calls.model.busy()) {
            return;
        }
        let Some(s) = sessions.iter_mut().find(|s| s.calls.model.ring.is_some()) else { return };
        let room = s.calls.model.ring.as_ref().and_then(|c| s.sidebar.rooms().iter().find(|r| r.scope.room_id.as_str() == c.room));
        let name = calls::name(room.map(|r| r.name.as_str()), s.calls.model.ring.as_ref().map_or("", |c| c.caller.as_str()));
        let initials = room.map_or_else(|| matrix_desktop::initials(&name), |r| r.initials.clone());
        let color = room.map_or(t.accent, |r| r.color);
        let picture = room.map_or(avatar::Avatar::Missing, |r| avatar::lookup(&s.avatars, r.info.avatar.as_deref()));
        match calls::ring(ctx, &calls::Ring { name: &name, picture: &picture, initials: &initials, color }, t).answer {
            Some(calls::Answer::Accept) => s.call(None),
            Some(calls::Answer::Decline) => s.calls.decline(),
            None => return,
        }
        ctx.request_repaint();
    }

    /// The header bar of the chat.
    fn header(&mut self, ui: &mut egui::Ui, t: &DesignTokens, state: &str, single: bool) {
        let has_room = self.session.as_ref().is_some_and(|s| s.messages.is_some());
        let scope = self.session.as_ref().and_then(|s| s.sidebar.selected().map(|r| r.scope.clone()));
        // A phone turned on its side with the keyboard up: the header would take what is left of the height (the composer needs it).
        let type_in_landscape = header_hidden(mobile::touch() && mobile::keyboard() > 0., ui.ctx().content_rect().height());
        if !type_in_landscape {
        egui::Panel::top("header").exact_size(t.header).show_separator_line(false).frame(bar(t)).show(ui, |ui| dir::scope(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.add_space(if single { 4. } else { 16. });
                // One column: the list is the previous screen, so the button reads «back».
                if single && icons::button(ui, icons::Icon::CaretLeft, false, i18n::t("Back")).clicked() {
                    self.list_open = true;
                }
                let (mut info, mut search) = self.session.as_ref().map_or((false, false), |s| (s.info_open, s.search_open));
                let was = (info, search);
                if let Some(s) = &self.session { invite_account(ui, s, t); }
                room_head(ui, t, self.session.as_mut(), scope.as_ref(), state, has_room, false, single, (&mut info, &mut search));
                if let Some(s) = self.session.as_mut().filter(|_| (info, search) != was) { (s.info_open, s.search_open) = (info, search); }
            });
        }));
        if single && let Some(s) = self.session.as_mut().filter(|s| s.room_error.is_some()) {
            egui::Panel::top("room-error").show_separator_line(false).frame(bar(t)).show(ui, |ui| dir::scope(ui, |ui| error_bar::show(ui, s, t)));
        }
        if single && self.session.as_ref().is_some_and(|s| s.location_pending) {
            egui::Panel::top("location-pending").show_separator_line(false).frame(bar(t)).show(ui, |ui| dir::scope(ui, |ui| { ui.colored_label(rgb(t.secondary), i18n::t("Sending location…")); }));
        }
        if has_room && let Some(s) = &mut self.session {
            let mut open = None;
            if live_location::room(ui, &s.live, &mut open, t) { s.stop_live(); }
            if open.is_some() { self.pending_web = open; }
        }
        }
    }

    /// The room info panel (right).
    fn info_panel(&mut self, ui: &mut egui::Ui, t: &DesignTokens, single: bool, side: Option<Side>) {
        if let Some(s) = &mut self.session {
            if s.info_open && s.sidebar.selected().is_some() {
                s.refresh_member_order();
                if let Some(scope) = s.sidebar.selected().map(|r| r.scope.clone()) {
                    s.want_room_cache(&scope);
                }
            } else {
                s.room_cache = None; // reopened: read again
                (s.member_order_fresh, s.members_page) = (false, false);
                s.member_query.clear();
            }
        }
        if self.session.as_ref().is_some_and(|s| s.info_open && s.shared.as_ref().is_some_and(|x| !x.in_window) && (!single || side == Some(Side::Info)) && s.sidebar.selected().is_some()) {
            self.shared_panel(ui, t, single);
            return;
        }
        if let Some(s) = &mut self.session
            && s.info_open
            && (!single || side == Some(Side::Info))
            && let Some(room) = s.sidebar.selected()
        {
            let (mut page_back, mut back) = (false, false);
            let mut out = info::Out::default();
            let mut alias_input = std::mem::take(&mut self.alias_input);
            let mut alias_action = None;
            let room_id = room.scope.room_id.as_str().to_owned();
            let room_scope = room.scope.clone();
            let mut status = s.status_choices.get(&room_id);
            let (status_was, hidden_status) = (status, s.messages.as_ref().filter(|m| m.scope() == &room.scope).map_or(0, |m| m.hidden_status_count()));
            let ask_version = room.info.upgradable_from.is_some();
            let upgrade = matrix_engine::upgrade_offered(room.info.upgradable_from.as_deref(), s.recommended_version.as_deref());
            let mut view = info::AliasView { data: s.aliases.as_ref(), error: s.alias_error, input: &mut alias_input, action: None };
            let below = composer_height(ui.ctx());
            let mut translate = cfg!(feature = "mt-local").then(|| self.prefs.translate_rooms.contains(&room_id));
            let translate_was = translate;
            layout::side_panel(ui, "info", (!single).then_some(300.), below, |ui, width, _| dir::panel_end("info").exact_size(width).resizable(false).show_separator_line(false).frame(bar(t)).show(ui, |ui| dir::scope(ui, |ui| {
                let admin = s.admin.as_ref().filter(|a| a.scope == room.scope);
                // With no chat header above, a page keeps its own air from the top edge.
                if single { ui.add_space(4.); }
                if s.members_page && let Some(list) = s.members.as_mut() {
                    let p = members::page(ui, list, &mut s.member_query, None, admin, &s.user, &s.avatars, t);
                    (out.member, page_back) = (p.act, p.back);
                } else {
                    if single {
                        ui.horizontal(|ui| {
                            ui.add_space(4.);
                            back = icons::button(ui, icons::Icon::CaretLeft, false, i18n::t("Back")).clicked();
                        });
                    }
                    out = info::show(ui, room, s.members.as_ref(), s.members_failed, admin, s.knocks.as_mut().filter(|k| k.scope == room.scope), &s.user, room.info.dm_user_id.as_deref().and_then(|u| s.statuses.get(u)).map(String::as_str), &mut view, (&mut status, hidden_status), upgrade, s.developer.then(|| s.room_cache.as_ref().filter(|(c, _)| *c == room.scope).and_then(|(_, d)| d.as_ref())), &s.avatars, translate.as_mut(), t);
                }
            })));
            alias_action = view.action.take();
            // Same «back» as the chat header's: `side_on_top_now` closes the page on top.
            self.list_open |= back;
            self.alias_input = alias_input;
            if let Some(s) = &mut self.session {
                if out.retry_members { s.retry_members(); }
                s.members_page = (s.members_page && !page_back) || out.members_page;
            }
            if translate != translate_was && let Some(on) = translate {
                if on { self.prefs.translate_rooms.insert(room_id.clone()); } else { self.prefs.translate_rooms.remove(&room_id); }
                if let Some(dirs) = self.dirs.as_ref() {
                    let rooms = self.prefs.translate_rooms.clone();
                    Preferences::update_later(dirs, move |p| p.translate_rooms = rooms, |e| matrix_domain::qeprintln!("translation switch not saved: {e}"));
                }
            }
            if status != status_was && let Some(s) = &mut self.session {
                s.status_choices.set(&room_id, status);
            }
            if out.open_link.is_some() {
                self.pending_web = out.open_link.take();
            }
            if let (Some(action), Some(s)) = (alias_action, &mut self.session) {
                s.alias_action(action);
            }
            if let (Some(act), Some(s)) = (out.member, &mut self.session) {
                s.member_act(act);
            }
            if let (Some(act), Some(s)) = (out.knock, &mut self.session) {
                s.knock_act(act);
            }
            if out.edit && let Some(s) = &mut self.session {
                s.open_edit();
            }
            if out.copy_state && let Some(s) = &mut self.session {
                s.request_room_state(room_scope.clone());
            }
            if out.report && let Some(s) = &mut self.session {
                s.report = Some(report::Dialog::new(room_scope.clone(), None, String::new()));
            }
            if ask_version && let Some(s) = &mut self.session {
                s.ask_recommended_version();
            }
            if out.upgrade && let Some(s) = &mut self.session {
                s.upgrade = Some(upgrade::Dialog { scope: room_scope.clone(), busy: false, error: None, in_window: false });
            }
            if out.shared && let Some(s) = &mut self.session {
                s.open_shared(shared::Tab::Photos);
            }
        }
    }

    /// «Media, files and links» in place of the info panel.
    fn shared_panel(&mut self, ui: &mut egui::Ui, t: &DesignTokens, single: bool) {
        let Some(s) = &mut self.session else { return };
        let below = composer_height(ui.ctx());
        let link = layout::side_panel(ui, "shared", (!single).then_some(420.), below, |ui, width, _| s.shared_view(ui, width, single, shared::columns(single), t));
        if link.is_some() { self.pending_web = link; }
    }

    /// The member card panel (right).
    fn member_panel(&mut self, ui: &mut egui::Ui, t: &DesignTokens, single: bool, side: Option<Side>) {
        if let Some(s) = &mut self.session
            && s.card_open()
            // One column: a card opened by this frame's tap waits for the next one, the page it came from holds the width now.
            && (!single || side == Some(Side::Member))
            && let Some((id, profile)) = s.profile.clone()
        {
            let (mut close, mut flip, mut moderation, mut action) = (false, None, None, None);
            let (rights, failed, busy, load_failed) = (s.rights.clone(), s.moderation_failed, s.moderating, s.profile_failed);
            let me = id == s.user;
            let can_verify = s.verification.as_ref().is_some_and(|v| v.can_begin());
            let picture = s.profile_picture(profile.avatar.as_deref());
            let copy_json = info::user_copy(s.developer, &id, Some(&profile), rights.as_ref(), s.presence.get(&id).and_then(|(_, x)| *x));
            let who = list::AccountMark::of(s);
            let below = composer_height(ui.ctx());
            layout::side_panel(ui, "member", (!single).then_some(300.), below, |ui, width, _| { dir::panel_end("member").exact_size(width).resizable(false).show_separator_line(false).frame(bar(t)).show(ui, |ui| dir::scope(ui, |ui| flip = info::card(ui, &id, s.statuses.get(&id).map(String::as_str), &profile, rights.as_ref(), load_failed, failed, busy, s.new_failed, me, can_verify, &picture, &mut action, &mut self.confirm, &mut moderation, &mut close, copy_json.as_deref(), &who, t))); });
            match action {
                Some(info::ProfileAction::Message) => s.start_dm(id.clone()),
                Some(info::ProfileAction::Mention) => {
                    s.mention_profile(id.clone(), &profile.name);
                    let composer = egui::Id::unique("composer-text");
                    let mut state = egui::TextEdit::load_state(ui.ctx(), composer).unwrap_or_default();
                    state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(s.draft.chars().count()))));
                    state.store(ui.ctx(), composer);
                    ui.ctx().memory_mut(|m| m.request_focus(composer));
                    (s.info_open, s.chat_profile) = (false, None);
                    close = true;
                }
                Some(info::ProfileAction::Picture) => {
                    if let Some(mxc) = &profile.avatar { s.open_avatar_viewer(mxc, profile.name.clone()); }
                }
                Some(info::ProfileAction::Verify) => { if let Some(v) = &mut s.verification { v.begin_user(id.clone()); } }
                Some(info::ProfileAction::ReadReceipt) => {
                    if let Some(event) = rights.as_ref().and_then(|r| r.read_receipt.as_ref()) {
                        s.search_jump = Some((matrix_domain::EventId::new(event), false));
                        s.jump_term = None;
                        s.notice = None;
                        (s.info_open, s.chat_profile) = (false, None);
                        close = true;
                    }
                }
                None => {}
            }
            if let Some(action) = moderation {
                s.moderate(id.clone(), action);
            }
            if let Some(ignore) = flip {
                s.set_ignored(id, ignore);
            }
            if close {
                s.profile = None;
            }
        }
    }

    /// The in-room search panel (right).
    fn search_panel(&mut self, ui: &mut egui::Ui, t: &DesignTokens, single: bool, side: Option<Side>) {
        if let Some(s) = &mut self.session
            && s.search_open
            && (!single || side == Some(Side::Search))
        {
            let state = s.search.clone();
            let mut selected = None;
            let (mut more, mut back, mut pick_date) = (false, false, false);
            let calendar = s.calendar_ready();
            let below = composer_height(ui.ctx());
            layout::side_panel(ui, "search", (!single).then_some(300.), below, |ui, width, _| { dir::panel_end("search").exact_size(width).resizable(false).show_separator_line(false).frame(bar(t)).show(ui, |ui| dir::scope(ui, |ui| selected = info::search(ui, &mut s.search_term, &state, &mut more, single.then_some(&mut back), calendar.then_some(&mut pick_date), t))); });
            self.list_open |= back;
            if more { s.more_messages(); }
            if pick_date { s.open_calendar(); }
            if let Some(hit) = selected {
                s.notice = None;
                s.open_room_search_hit(&hit, single);
            }
        }
    }

    /// The thread panel (right).
    fn thread_panel(&mut self, ui: &mut egui::Ui, t: &DesignTokens, single: bool, side: Option<Side>) {
        if let Some(s) = &mut self.session
            && (!single || side == Some(Side::Thread))
            && let Some(mut th) = s.thread.take()
        {
            let (mut close, mut out) = (false, info::ThreadOut::default());
            let mut acts = timeline::Acts { #[cfg(feature = "stt-whisper")] speech: s.speech.frame(), #[cfg(feature = "mt-local")] translate: s.translate.frame(), now_playing: s.audio_now(), wishes: s.ops.wishes().to_vec(), transfer: s.transfer(), saved: s.saved_ids(), auto: Some(s.auto_view()), previews: s.previews_view(), origin_labels: s.origin_labels, ..Default::default() };
            // The notified reply: scrolled to and lit once the thread's page holds it.
            let mut jump = None;
            if th.loaded && let Some((id, history)) = s.thread_flash.as_ref().zip(th.history.as_ref())
                && let Some(i) = history.events().iter().position(|e| e.id.id == matrix_domain::TimelineId::Server(id.clone()))
            {
                jump = Some(i);
                s.flash.set_target(id.clone(), None);
                s.thread_flash = None;
            }
            let (now, still) = (std::time::Instant::now(), mobile::reduce_motion());
            s.flash.clear_if_over(now, still);
            if let Some(after) = s.flash.repaint_in(now, still) { ui.ctx().request_repaint_after(after); }
            acts.flash = s.flash.lit(now, still).cloned();
            acts.flash_alpha = acts.flash.as_ref().map_or(0., |id| s.flash.opacity_for(id, now, still));
            let members = s.sidebar.selected().map_or(3, |r| r.info.joined_members);
            let recording = s.recording(&session::Target::Thread);
            let w = self.prefs.thread_width.map_or(320., |w| w as f32);
            let hovered = ui.style().visuals.widgets.hovered.fg_stroke;
            let active = ui.style().visuals.widgets.active.fg_stroke;
            ui.style_mut().visuals.widgets.hovered.fg_stroke = Stroke::NONE;
            ui.style_mut().visuals.widgets.active.fg_stroke = Stroke::NONE;
            // A wide remembered width gives way to the chat first; only when even the narrowest does not fit beside it, it goes over.
            let beside = ui.available_width() - layout::CHAT_MIN;
            let want = (!single).then(|| w.min(beside.max(260.)));
            let below = composer_height(ui.ctx());
            let mut over_chat = false;
            let shown = layout::side_panel(ui, "thread", want, below, |ui, width, over| {
                over_chat = over;
                // Its own id in one column and over the chat: neither width must become the remembered one of the resizable panel.
                let panel = if single { dir::panel_end("thread-single").exact_size(width).resizable(false) }
                    else if over { dir::panel_end("thread-over").exact_size(width).resizable(false) }
                    else { dir::panel_end("thread").default_size(width).size_range(260. ..=beside.clamp(260., 640.)).resizable(true) };
                panel.show_separator_line(false).frame(bar(t)).show(ui, |ui| {
                    ui.style_mut().visuals.widgets.hovered.fg_stroke = hovered;
                    ui.style_mut().visuals.widgets.active.fg_stroke = active;
                    out = info::thread(ui, &mut th, &s.pictures, &s.avatars, members, recording, &mut s.stickers, &mut acts, &mut close, t, jump);
                    if acts.flash_drawn && let Some(id) = &acts.flash { s.flash.mark_drawn(id, std::time::Instant::now()); }
                })
            });
            ui.style_mut().visuals.widgets.hovered.fg_stroke = hovered;
            ui.style_mut().visuals.widgets.active.fg_stroke = active;
            // Saved once the drag is over, not on every frame of it.
            let now = shown.response.rect.width().round() as u32;
            if !single && !over_chat && !ui.input(|i| i.pointer.any_down()) && self.prefs.thread_width.unwrap_or(320) != now
                // Shrunk to leave the chat its room, not by the user: the chosen width stays.
                && !(w > beside && now as f32 >= beside - 1.) && let Some(dirs) = &self.dirs {
                self.prefs.thread_width = Some(now);
                Preferences::update_later(dirs, move |p| p.thread_width = Some(now), |e| matrix_domain::qeprintln!("thread width not saved: {e}"));
            }
            if !close {
                s.thread = Some(th);
            } else if recording.is_some() {
                s.stop_recording(false);
            }
            if let Some(image) = out.pasted { s.attach_image(image, session::Target::Thread); }
            s.attach_all(&out.picked, session::Target::Thread);
            s.attach_acts(&out.attach, session::Target::Thread);
            match out.voice {
                Some(composer::VoiceAct::Start) => s.start_recording(session::Target::Thread, ui.ctx()),
                Some(composer::VoiceAct::Send) => s.stop_recording(true),
                Some(composer::VoiceAct::Cancel) => s.stop_recording(false),
                None => {}
            }
            if let Some(follow) = out.follow { s.follow_thread(follow); }
            if let Some(body) = out.send { s.send_thread(body); }
            if let Some(sticker) = s.stickers.chosen.take() { s.send_sticker_thread(sticker); }
            if let Some((id, name)) = out.save { s.save(ui.ctx(), id, &name); }
            if let Some((id, video, name)) = acts.picture.take() { s.open_viewer(id, video, name); }
            if let Some((id, sticker, animated)) = acts.sticker.take() { s.open_sticker_sheet(id, sticker, animated); }
            if let Some(id) = acts.retry.take() { s.retry_send(&id); }
            if let Some((id, kind)) = acts.fetch.take() { s.fetch_media(id, kind); }
            if let Some((id, name)) = acts.open_file.take() { s.open_file(id, name); }
            if let Some((id, name)) = acts.share_file.take() { s.share_file(id, name); }
            if let Some(id) = acts.reveal_file.take() { s.reveal_file(&id); }
            if std::mem::take(&mut acts.cancel_transfer) { s.cancel_transfer(); }
            if let Some(user) = acts.profile.take() { s.open_profile_from_chat(user); }
            if let Some(id) = acts.play.take() { s.play_audio(id); }
            #[cfg(feature = "stt-whisper")]
            if let Some((id, press)) = acts.speech.action.take() { s.speech_act(id, press, ui.ctx()); }
            #[cfg(feature = "mt-local")]
            {
                s.translate.take(std::mem::take(&mut acts.translate));
                if !s.translate.orders.is_empty() { ui.ctx().request_repaint(); }
            }
            if let Some((id, frac, phase)) = acts.scrub.take() { s.scrub_audio(&id, frac, phase); }
            s.reaction_acts(std::mem::take(&mut acts.react), ui.ctx(), t);
            if acts.open_link.is_some() { self.pending_web = acts.open_link; }
        }
    }

    /// The secondary chat windows of every account (desktop, not touch), after the main window is drawn: the main one is never held up by them.
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    fn chat_windows(&mut self, ctx: &egui::Context, t: &DesignTokens) {
        if mobile::touch() { return; }
        let mut link = None;
        if let Some(s) = &mut self.session { link = chat_window::show(ctx, s, &self.root, &self.prefs, self.dirs.as_ref(), t); }
        for p in &mut self.parked {
            link = chat_window::show(ctx, &mut p.session, &p.root, &self.prefs, self.dirs.as_ref(), t).or(link);
        }
        if link.is_some() { self.pending_web = link; }
    }

    /// The composer at the bottom of the chat.
    fn composer_bar(&mut self, ui: &mut egui::Ui, t: &DesignTokens, covered: bool) {
        if !mobile::phone(ui.ctx()) {
            self.composer_bar_inner(ui, t, covered);
            return;
        }
        // The phone composer floats in the foreground: under a page it would be painted over the page's last rows.
        if covered || self.rail.any_drawer() || dialog::page_open(ui.ctx()) {
            return;
        }
        ui.ctx().options_mut(|o| o.max_passes = o.max_passes.max(std::num::NonZeroUsize::new(3).unwrap()));
        let rect = ui.available_rect_before_wrap();
        let id = egui::Id::new("phone-composer-height");
        let height = ui.ctx().data(|d| d.get_temp::<f32>(id)).unwrap_or(48.);
        // A sublayer of the chat's, never `Foreground`: back from landscape the area is new to egui and would land over the viewer and the other overlays.
        let chat = ui.layer_id();
        let shown = egui::Area::new(egui::Id::new("phone-composer-overlay"))
            .order(chat.order)
            .fade_in(false)
            .fixed_pos(egui::pos2(rect.left(), rect.bottom() - height))
            .constrain(false)
            .show(ui.ctx(), |overlay| {
                overlay.set_clip_rect(overlay.clip_rect().intersect(rect));
                overlay.set_min_size(egui::vec2(rect.width(), height));
                overlay.set_max_size(egui::vec2(rect.width(), height));
                self.composer_bar_inner(overlay, t, covered);
            });
        ui.ctx().set_sublayer(chat, shown.response.layer_id);
    }

    fn composer_bar_inner(&mut self, ui: &mut egui::Ui, t: &DesignTokens, covered: bool) {
        let mut to_send = None;
        // The drawer's open flag lives in the context while drawing and is saved to the preferences when it changes.
        let dock_id = egui::Id::new(composer::DOCK_ID);
        let dock = ui.data(|d| d.get_temp::<bool>(dock_id)).unwrap_or(self.prefs.emoji_dock);
        // Same for the drawer's tab (shared with the narrow popup): seeded from the preferences once, saved when it changes.
        let tab_id = egui::Id::new(stickers::TAB_ID);
        let tab = ui.data(|d| d.get_temp::<bool>(tab_id)).unwrap_or(self.prefs.emoji_sticker_tab);
        ui.data_mut(|d| { d.insert_temp(dock_id, dock); d.insert_temp(tab_id, tab); });
        let phone = mobile::phone(ui.ctx());
        let mut frame = bar(t);
        if phone { frame.fill = frame.fill.linear_multiply(composer::PHONE_GLASS); }
        let panel = composer::panel(frame, phone).show(ui, |ui| {
            dir::scope(ui, |ui| {
            if let Some(s) = &mut self.session
                && s.messages.is_some()
                && !covered
            {
                // Notices and a full recording are handled in every room, the replaced one included.
                let copied = i18n::t("Image copied");
                // The confirmations stay 3 s, any other line 6 s.
                let brief = [copied, i18n::t("Added to my GIFs")].into_iter().find(|&l| s.notice.as_deref() == Some(l)).unwrap_or_else(|| i18n::t("Saved"));
                // With the viewer on top the notice is the viewer's to draw.
                if (s.viewer.is_none() || s.viewer_in_window())
                    && let Some(remaining) = s.expire_notice(brief, std::time::Instant::now(), ui.input(|i| i.pointer.any_pressed())) {
                    if let Some(notice) = &s.notice { notice_toast(ui.ctx(), notice); }
                    ui.ctx().request_repaint_after(remaining);
                }
                // At the cap the note goes out by itself; the timer repaints the elapsed seconds.
                if s.recorder.as_ref().is_some_and(|r| r.is_full()) {
                    s.stop_recording(true);
                }
                // A replaced room takes no messages: the composer gives way to the line that leads to the new one.
                if let Some(room) = s.sidebar.selected().filter(|r| r.info.tombstoned) {
                    let target = s.sidebar.replacement_of(&room.scope);
                    let join = target.as_deref().and_then(|id| s.joins.get(id));
                    let (busy, error) = (join.is_some_and(|j| j.is_running()), join.and_then(|j| j.error()));
                    let line = join.and_then(|j| j.line());
                    let mut go = false;
                    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(12, 4)).show(ui, |ui| {
                        let label = i18n::t("Go to the new room");
                        let width = if target.is_some() { metrics::button_width(ui, label) } else { 0. };
                        go = metrics::action_row(ui, i18n::t("This room has been replaced"), width, |ui| {
                            target.is_some() && ui.add_enabled(!busy, egui::Button::new(label).min_size(egui::Vec2::splat(metrics::button()))).clicked()
                        });
                        if let Some(line) = line.filter(|_| busy || error.is_some()) {
                            let color = if error.is_some() { ui.visuals().error_fg_color } else { ui.visuals().weak_text_color() };
                            ui.with_layout(dir::col(), |ui| ui.add(egui::Label::new(egui::RichText::new(line).color(color)).wrap()));
                        }
                    });
                    if let (true, Some(id)) = (go, target) { s.open_chain_room(&id); }
                    return;
                }
                let mode = s.target.as_ref().map_or(composer::Mode::Send, |(_, m)| *m);
                let mut cancel = false;
                let mut attach_acts = attach::Acts::default();
                let mut open_poll = false;
                let mut picked_files = Vec::new();
                let mut pasted_image = None;
                let mut voice_act = None;
                s.focus_feedback_composer(ui.ctx());
                #[cfg(feature = "mt-local")]
                translate_before(ui, s, &self.prefs, self.dirs.as_ref(), t);
                let members = s.members.as_ref().map_or(&[][..], |l| l.rows());
                let recording = s.recording(&session::Target::Room);
                let mut stop = None;
                for u in s.room_uploads() {
                    if ui.push_id(("upload", u.id.as_str()), |ui| media_cards::upload_card(ui, &u.name, u.sent, u.total, t)).inner { stop = Some(u.id.clone()); }
                }
                if let Some(scope) = s.stickers.scope.clone() { stickers::room_packs_box(ui, &mut s.stickers, &scope); }
                if let Some((target, _)) = &s.target {
                    let row = match &target.id {
                        matrix_domain::TimelineId::Server(id) => s.messages.as_ref().and_then(|m| m.row(id)),
                        _ => None,
                    };
                    // Editing says so; a reply names whom it answers (an own message carries no sender: the account's name).
                    let title = if mode == composer::Mode::Edit {
                        i18n::t("Edit").to_owned()
                    } else {
                        row.and_then(|r| match &r.sender {
                            Some(who) => Some(who.name.clone().unwrap_or_else(|| who.id.clone())),
                            None => s.verification.as_ref().and_then(|v| v.profile()).map(|(id, name)| name.clone().unwrap_or_else(|| id.clone())),
                        }).map_or_else(|| i18n::t_ctx("banner", "Reply").to_owned(), |n| list::clean_single_line(&n))
                    };
                    cancel = composer::quote_bar(ui, &title, &row.map(composer::quote_line).unwrap_or_default(), t);
                }
                to_send = composer::show(ui, "", &mut s.draft, mode, s.attachment.as_mut(), &mut attach_acts, &mut open_poll, &mut picked_files, &mut pasted_image, recording, &mut voice_act, &members, &mut s.mentions, Some((&mut s.stickers, &s.avatars)), t);
                #[cfg(feature = "mt-local")]
                translate_after(ui.ctx(), s, &mut self.prefs, self.dirs.as_ref());
                if let Some(id) = stop { s.cancel_upload(&id); } // after the composer: `members` borrows the session until then
                if let Some(image) = pasted_image {
                    s.attach_image(image, session::Target::Room);
                }
                s.attach_acts(&attach_acts, session::Target::Room);
                s.poll_open |= open_poll;
                if let Some(sticker) = s.stickers.chosen.take() {
                    s.send_sticker(sticker);
                }
                s.attach_all(&picked_files, session::Target::Room);
                match voice_act {
                    Some(composer::VoiceAct::Start) => s.start_recording(session::Target::Room, ui.ctx()),
                    Some(composer::VoiceAct::Send) => s.stop_recording(true),
                    Some(composer::VoiceAct::Cancel) => s.stop_recording(false),
                    None => {}
                }
                if cancel {
                    s.cancel_target();
                }
            }
            });
            ui.min_rect().height()
        });
        // A side panel over the chat stops above the composer, and is drawn before it: the height of the last pass.
        let id = composer_height_id(ui.ctx());
        let height = panel.response.rect.height();
        if ui.ctx().data(|d| d.get_temp::<f32>(id)) != Some(height) {
            ui.ctx().data_mut(|d| d.insert_temp(id, height));
            ui.ctx().request_repaint();
        }
        if phone {
            let id = egui::Id::new("phone-composer-height");
            let height = panel.inner + 4.;
            if ui.ctx().data(|d| d.get_temp::<f32>(id)) != Some(height) {
                ui.ctx().data_mut(|d| d.insert_temp(id, height));
                ui.ctx().request_discard("phone composer height");
            }
            if (panel.response.rect.bottom() - ui.max_rect().bottom()).abs() > 0.5 {
                ui.ctx().request_discard("phone composer alignment");
            }
        }
        let now = ui.data(|d| d.get_temp::<bool>(dock_id)).unwrap_or(dock);
        if now != self.prefs.emoji_dock && let Some(dirs) = &self.dirs {
            self.prefs.emoji_dock = now;
            Preferences::update_later(dirs, move |p| p.emoji_dock = now, |e| matrix_domain::qeprintln!("emoji drawer state not saved: {e}"));
            ui.ctx().request_repaint();
        }
        let tab_now = ui.data(|d| d.get_temp::<bool>(tab_id)).unwrap_or(tab);
        if tab_now != self.prefs.emoji_sticker_tab && let Some(dirs) = &self.dirs {
            self.prefs.emoji_sticker_tab = tab_now;
            Preferences::update_later(dirs, move |p| p.emoji_sticker_tab = tab_now, |e| matrix_domain::qeprintln!("emoji drawer tab not saved: {e}"));
        }
        if let (Some(body), Some(s)) = (to_send, &mut self.session) {
            s.submit_draft(body);
        }
    }

    /// The timeline (or the invite) in the central panel.
    fn timeline_panel(&mut self, ui: &mut egui::Ui, t: &DesignTokens, covered: bool) {
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(chat_background(t))).show(ui, |ui| dir::scope(ui, |ui| {
            wallpaper::paint(ui, ui.max_rect(), t, self.prefs.wallpaper);
            layout_boxes::mark(ui, ui.max_rect(), layout_boxes::Kind::Panel);
            // The click that changes room lands before `drive_history` swaps the messages: drawing the old room under the new room's scroll state moved it to the bottom and saved that as its reading position.
            // A side panel has taken the whole width: nothing is laid out in the sliver left.
            if covered {
                return;
            }
            let phone = mobile::phone(ui.ctx());
            let mut timeline_view = ui.available_rect_before_wrap();
            if phone {
                let height = ui.ctx().data(|d| d.get_temp::<f32>(egui::Id::new("phone-composer-height"))).unwrap_or(0.);
                timeline_view.max.y = (timeline_view.max.y - height).max(timeline_view.min.y);
            }
            let scroll = ui.input(|i| i.pointer.hover_pos().is_some_and(|p| timeline_view.contains(p)) && (i.smooth_scroll_delta.y != 0. || (i.pointer.primary_down() && (!phone || i.pointer.press_origin().is_some_and(|p| timeline_view.contains(p))) && i.pointer.delta().y.abs() > 1.)));
            if scroll && let Some(s) = &mut self.session { s.cancel_unread_search(); }
            let stale = self.session.as_ref().is_some_and(|s| s.messages.as_ref().is_some_and(|m| s.sidebar.selected().is_some_and(|r| r.scope != *m.scope())));
            if stale {
                ui.ctx().request_repaint();
            }
            let invite = self.session.as_ref().and_then(|s| s.sidebar.selected_invite().map(|r| (r.scope.clone(), r.name.clone(), r.info.knocked)));
            if let (Some((scope, name, knocked)), Some(s)) = (invite, &mut self.session) {
                if knocked {
                    ui.vertical_centered(|ui| {
                        ui.add_space(ui.available_height() / 3.);
                        ui.heading(crate::list::clean_single_line(&name));
                        ui.add_space(12.);
                        ui.label(i18n::t("Request sent"));
                        if ui.button(i18n::t("Cancel request")).clicked() {
                            s.leave_room(scope);
                        }
                    });
                } else if let Some(answer) = s.sidebar.selected_invite().and_then(|room| invite::show(ui, &invite::Invite::of(room, &s.avatars, s.sidebar.invite_state(&room.scope)), t)) {
                    s.answer_invite(scope, answer == invite::Answer::Accept);
                }
            } else if let Some(s) = &mut self.session
                && let Some(messages) = &s.messages
                && !stale
            {
                composer::timeline_pull(ui, timeline_view);
                let (now, still) = (std::time::Instant::now(), mobile::reduce_motion());
                s.flash.clear_if_over(now, still);
                if let Some(after) = s.flash.repaint_in(now, still) { ui.ctx().request_repaint_after(after); }
                let flash = s.flash.lit(now, still).cloned();
                let mut acts = timeline::Acts { #[cfg(feature = "stt-whisper")] speech: s.speech.frame(), #[cfg(feature = "mt-local")] translate: s.translate.frame(), now_playing: s.audio_now(), flash_alpha: flash.as_ref().map_or(0., |id| s.flash.opacity_for(id, now, still)), flash_term: s.flash.term().map(str::to_owned), flash, lift: s.lift.as_ref().map(|l| (l.id.clone(), l.lifted())), wishes: s.ops.wishes().to_vec(), transfer: s.transfer(), saved: s.saved_ids(), auto: Some(s.auto_view()), previews: s.previews_view(), video_frames: s.video_frames(), origin_labels: s.origin_labels, ..Default::default() };
                #[cfg(feature = "calls")]
                { acts.calls = s.call_offer(s.sidebar.selected()); }
                acts.threads = thread_list::unread(&s.threads);
                let jump = s.search_jump.as_ref().and_then(|(id, _)| messages.events().iter().position(|e| e.id.id == matrix_domain::TimelineId::Server(id.clone())));
                let room = s.sidebar.selected();
                let members = room.map_or(3, |r| r.info.joined_members);
                let readers = room.map(|r| messages.readers_by_row(&r.info.public_read_receipts)).unwrap_or_default();
                s.heights.fetch = s.fetch();
                s.heights.request = s.page_request();
                s.heights.detached = s.date_view();
                // Scroll state per room: one shared id carried the old room's offset into the new one (jump on switch).
                // The room this one replaces: the «Previous room» row at the start of the history opens it (joining when needed).
                let previous = room.and_then(|r| r.info.predecessor.clone()).filter(|id| timeline::previous_room_shows(s.history_status(), Some(id)));
                acts.previous = previous.as_deref().filter(|_| !s.date_view()).map(|id| {
                    let join = s.joins.get(id);
                    let failed = join.is_some_and(|j| j.error().is_some());
                    timeline::PreviousRoom { busy: join.is_some_and(|j| j.is_running()), failed, line: join.and_then(|j| j.line()).filter(|_| join.is_some_and(|j| j.is_running()) || failed) }
                });
                let (first, near_top, menu, save, thread) = ui.push_id(room.map(|r| r.scope.room_id.as_str()), |ui| timeline::show(ui, room.map_or(0, |r| r.unread), messages.events(), messages, &mut s.heights, &s.pictures, &s.avatars, &mut acts, members, &readers, t, jump, None)).inner;
                if let (true, Some(id)) = (acts.open_previous, &previous) { s.open_chain_room(id); }
                #[cfg(feature = "calls")]
                if let Some((id, answer)) = acts.call.take()
                    && let Some(room) = s.sidebar.selected().map(|r| r.scope.room_id.as_str().to_owned())
                {
                    s.press_call_row(&room, &id, answer);
                }
                s.video_seen = acts.video_seen.iter().map(|id| id.as_str().to_owned()).collect();
                if acts.scrolled { s.list_scrolled(ui.ctx()); }
                s.thread_ask.seen = std::mem::take(&mut acts.thread_seen);
                if s.thread_ask.changed() { ui.ctx().request_repaint(); }
                if acts.flash_drawn && let Some(id) = &acts.flash { s.flash.mark_drawn(id, now); }
                if jump.is_some() && let Some((root, open_thread)) = s.search_jump.take() {
                    if open_thread { s.open_thread(root); } else { s.flash.set_target(root, s.jump_term.take()); }
                }
                // The older page's own line sits above the first row, out of sight: a jump shows its wait over the chat.
                if s.search_jump.is_some() || s.date.opening.is_some() {
                    let band = egui::Rect::from_min_size(timeline_view.left_top() + egui::vec2(0., 8.), egui::vec2(timeline_view.width(), 32.));
                    loading::status_line(ui, band, loading::Line::Busy { slow: false }, true, 1., loading::motion(ui), t);
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
                }
                // The touch menu is open: it follows its bubble, and the chat under it takes nothing (the finger that opened it is still down).
                let (menu, save, thread) = match &mut s.lift {
                    Some(lift) => {
                        lift.rect = acts.lift_rect.unwrap_or(lift.rect);
                        lift.view = acts.view.unwrap_or(lift.view);
                        if lift.desktop {
                            (menu, save, thread)
                        } else {
                            (acts.reply_jump, acts.picture, acts.play, acts.vote, acts.votes, acts.open_link, acts.profile, acts.scrub) = (None, None, None, None, None, None, None, None);
                            #[cfg(feature = "stt-whisper")]
                            { acts.speech.action = None; }
                            acts.call = None;
                            acts.sticker = None;
                            acts.open_file = None;
                            acts.share_file = None;
                            acts.fetch = None;
                            acts.cancel_transfer = false;
                            acts.react = Default::default();
                            acts.next_thread = false;
                            (None, None, None)
                        }
                    }
                    None => (menu, save, thread),
                };
                // Not in memory: the same loop as a search hit loads older pages until it shows up.
                if let Some(id) = acts.reply_jump.take() { s.search_jump = Some((id, false)); s.jump_term = None; }
                (s.first_visible, s.near_top) = (first, near_top);
                // A day's chat pages only while the reader is moving in it: never on its own.
                if scroll || scroll_keys::used(ui.ctx(), s.heights.area) { s.date_scrolled(near_top, s.heights.at_bottom); }
                if std::mem::take(&mut s.heights.to_live) { s.leave_date_view(); }
                if std::mem::take(&mut s.heights.retry) { s.retry_history(); }
                if acts.press.is_some() && menu.is_none() { matrix_desktop::menu_trace!("long press lost: no popup requested (lift active={}) at {:?} list view {:?} ", s.lift.is_some(), acts.press, acts.view); }
                if let Some((id, pos)) = menu {
                    s.open_menu(id.clone(), pos);
                    ui.ctx().request_repaint(); // the Inspect goes out in the next frame's pump: an idle app draws none by itself
                    // A long press: lift the bubble; whatever the finger was dragging lets go.
                    if let (Some(rect), Some(view), true) = (acts.held, acts.view, s.ops.selection() == Some(&id)) {
                        s.lift = Some(touch_menu::Lift::new(id, rect, view, acts.by_click));
                        if !acts.by_click {
                            ui.ctx().stop_dragging();
                            mobile::haptic_tick();
                        }
                    }
                }
                if let Some((id, name)) = save {
                    s.save(ui.ctx(), id, &name);
                }
                if let Some(root) = thread {
                    s.open_thread(root);
                }
                if std::mem::take(&mut acts.next_thread) { s.open_next_unread_thread(); }
                if let Some((id, video, name)) = acts.picture.take() { s.open_viewer(id, video, name); }
            if let Some((id, sticker, animated)) = acts.sticker.take() { s.open_sticker_sheet(id, sticker, animated); }
            if let Some(id) = acts.retry.take() { s.retry_send(&id); }
                if let Some((id, kind)) = acts.fetch.take() { s.fetch_media(id, kind); }
                if let Some((id, name)) = acts.open_file.take() { s.open_file(id, name); }
                if let Some((id, name)) = acts.share_file.take() { s.share_file(id, name); }
                if let Some(id) = acts.reveal_file.take() { s.reveal_file(&id); }
                if std::mem::take(&mut acts.cancel_transfer) { s.cancel_transfer(); }
                if let Some(user) = acts.profile.take() { s.open_profile_from_chat(user); }
                if let Some(id) = acts.play.take() {
                    s.play_audio(id);
                }
                #[cfg(feature = "stt-whisper")]
                if let Some((id, press)) = acts.speech.action.take() { s.speech_act(id, press, ui.ctx()); }
                #[cfg(feature = "mt-local")]
                {
                    // Under the lifted touch menu the chat takes nothing.
                    if s.lift.as_ref().is_some_and(|l| !l.desktop) { acts.translate.click = None; }
                    s.translate.take(std::mem::take(&mut acts.translate));
                    // The orders go out with the next pump: an idle app draws no frame by itself.
                    if !s.translate.orders.is_empty() { ui.ctx().request_repaint(); }
                }
                if let Some((id, frac, phase)) = acts.scrub.take() { s.scrub_audio(&id, frac, phase); }
                if let Some((id, ix)) = acts.vote {
                    s.vote(id, ix);
                }
                if let Some(id) = acts.votes.take() { s.open_poll_votes(id); }
                s.reaction_acts(std::mem::take(&mut acts.react), ui.ctx(), t);
                if acts.open_link.is_some() {
                    self.pending_web = acts.open_link;
                }
            }
            if !stale && let Some(s) = &mut self.session {
                // While the first unread is looked for the rows are hidden: the timeline draws its loading view (`loading`).
                if let Some(at) = s.unread_notice {
                    if status_pill::notice_alive(at.elapsed(), false) {
                        status_pill::show(ui, timeline_view, i18n::t("Unread messages not found"), at.elapsed(), t);
                    } else { s.unread_notice = None; }
                }
            }
            #[cfg(debug_assertions)]
            if matrix_desktop::hooks::var_os("GNOBBI_EGUI_FAKE_UNREAD_NOTICE").is_some() {
                status_pill::show(ui, timeline_view, i18n::t("Unread messages not found"), Duration::from_secs(1), t);
            }
        }));
    }

    /// The windows and drawers of the session (settings, account, devices, new chat…). Drawn in every layout: the one-column list returns before the chat.
    fn overlays(&mut self, ui: &mut egui::Ui, t: &DesignTokens) {
        if let Some(s) = &mut self.session {
            message_menu(ui.ctx(), s, t);
            touch_menu::show(ui.ctx(), s, t);
            pinned::show_list(ui.ctx(), s, t);
            thread_list::show_list(ui.ctx(), s, t);
            if s.calendar_window().is_none() && let Some(cal) = &mut s.date.calendar && let Some(action) = calendar::show(ui.ctx(), cal, t) {
                s.calendar_action(action, layout::compact(ui.ctx()));
            }
        }
        if let Some(s) = &mut self.session
            && s.new_open
        {
            newchat::show(ui.ctx(), s, &mut self.new_form, t);
        }
        if let Some(s) = &mut self.session {
            explore::show(ui.ctx(), s, t, self.dirs.as_ref());
        }
        if let Some(s) = &mut self.session {
            forward_picker::drive(ui.ctx(), s, t);
            list::space_picker(ui.ctx(), s, t);
            space::window(ui.ctx(), s, t);
            space::exit_window(ui.ctx(), s, t);
            list::leave_modal(ui.ctx(), s);
            list::sticker_ask_modal(ui.ctx(), s);
            list::sticker_sheet(ui.ctx(), s);
            space::delete_window(ui.ctx(), s, t);
            members::windows(ui.ctx(), s, t);
            report::window(ui.ctx(), s, None, t);
            upgrade::window(ui.ctx(), s, None, t);
        }
        for p in &mut self.parked {
            list::leave_modal(ui.ctx(), &mut p.session);
            // Only the shown account's shell reads it; left on, it would send the first tap on this account back to the list.
            p.session.left_open = false;
        }
        let account = self.session.as_ref().and_then(|s| s.account);
        // Taken here, not inside the `if let`: with no verification service the request must not wait for a later frame.
        let reset_identity = std::mem::take(&mut self.rail.reset_identity);
        if let Some(s) = &mut self.session
            && let Some(v) = &mut s.verification
        {
            // Debug builds only (screenshots): a fixed list of other devices, every frame so the engine's own answer cannot replace it.
            #[cfg(debug_assertions)]
            if let (Some(account_id), true) = (account, matrix_desktop::hooks::var_os("GNOBBI_EGUI_FAKE_DEVICES").is_some()) {
                let d = |id: &str, name: Option<&str>, verified, ago_min: u64, ip: &str| matrix_engine::verification::VerificationDevice {
                    user_id: String::new(),
                    device_id: id.into(),
                    verified,
                    display_name: name.map(Into::into),
                    last_seen_ts: Some(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |n| n.as_millis() as u64) - ago_min * 60_000),
                    last_seen_ip: Some(ip.into()),
                };
                v.apply(matrix_engine::verification::VerificationEvent::Devices {
                    account_id,
                    devices: vec![
                        d("QPLRTXWKAB", Some("Gnobbi (macOS)"), true, 3, "192.0.2.17"),
                        d("HJ7DKXQ2ZM", Some("Element iOS"), false, 60 * 26, "203.0.113.14"),
                        d("W4N8CCEYTU", Some("Firefox su Linux"), false, 60 * 24 * 9, "2001:db8:85a3::8a2e:370:7334"),
                        d("ZZ91ABCDEF", None, false, 60 * 24 * 40, "203.0.113.9"),
                        d("LAPTOP001", Some("Gnobbi Linux"), true, 30, "198.51.100.21"),
                        d("PHONE0001", Some("Android"), true, 90, "198.51.100.22"),
                        d("BROWSER01", Some("Safari"), true, 120, "198.51.100.23"),
                        d("TABLET001", Some("iPad"), true, 240, "198.51.100.24"),
                        d("DESKTOP01", Some("Windows"), true, 480, "198.51.100.25"),
                    ],
                });
            }
            if std::mem::take(&mut self.rail.refresh_devices) {
                v.refresh();
            }
            let picture = crate::avatar::lookup(&s.avatars, v.profile_avatar());
            devices::show(ui.ctx(), v, &picture, &mut self.rail, t);
            devices::dialogs(ui.ctx(), v, &mut self.device_fields, t);
            verify::popup(ui.ctx(), v, t);
            devices::new_key(ui.ctx(), v, t);
            if reset_identity {
                v.open_identity_reset();
            }
            if let Some(url) = devices::identity_reset(ui.ctx(), v, &mut self.device_fields, t) {
                self.opening_web = Some((url.clone(), matrix_desktop::open_url(&url)));
            }
            // Test hook: GNOBBI_EGUI_NO_OFFER keeps the recovery-key offer out of a screenshot.
            let suppressed = account.is_some_and(|a| self.prefs.no_recovery_offer_accounts.contains(&a.as_u64())) || matrix_desktop::hooks::var_os("GNOBBI_EGUI_NO_OFFER").is_some();
            match devices::offer(ui.ctx(), v, suppressed, &mut self.device_fields, t) {
                Some(devices::Offer::Create) => v.accept_offer(),
                Some(devices::Offer::Recover(key)) => { v.recover_keys(key); }
                Some(devices::Offer::NotNow) => v.decline_offer(),
                Some(devices::Offer::Never) => {
                    v.decline_offer();
                    if let (Some(d), Some(a)) = (&self.dirs, account)
                        && let Ok(p) = matrix_desktop::Preferences::suppress_recovery_offer(d, a.as_u64())
                    {
                        self.prefs.no_recovery_offer_accounts = p.no_recovery_offer_accounts;
                    }
                }
                None => {}
            }
        }
        if let Some(s) = &mut self.session
            && s.poll_open
        {
            if let Some(done) = poll::show(ui.ctx(), &mut self.poll_form, t) {
                s.poll_open = false;
                if let (Some(draft), Some(scope)) = (done, s.draft_scope.clone()) { s.send_poll(scope, draft); }
            }
        }
        if let Some(s) = &mut self.session
            && s.poll_votes.as_ref().is_some_and(|p| p.votes.is_none())
            && ui.ctx().input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            s.poll_votes = None; // not answered yet: nothing to show, Esc still backs out
        }
        if let Some(s) = &mut self.session
            && let Some(screen) = &mut s.poll_votes
            && let Some(vm) = &screen.votes
        {
            match poll_votes::show(ui.ctx(), vm, &mut screen.unfolded, &s.avatars, t) {
                Some(poll_votes::Action::Close) => s.poll_votes = None,
                Some(poll_votes::Action::Voter { option, voter }) => {
                    let user = vm.options[option].voters[voter].user_id.to_string();
                    s.poll_votes = None;
                    s.open_profile_from_chat(user);
                }
                None => {}
            }
        }
        if let Some(s) = &mut self.session
            && let Some(url) = location::show(ui.ctx(), s, t)
        {
            self.pending_web = Some(url);
        }
        if let Some(s) = &mut self.session {
            roomedit::window(ui.ctx(), s, None, t);
        }
        let running: Vec<_> = self.parked.iter().map(|p| accounts::Running { dir: p.root.clone(), picture: p.session.own_avatar(), unread: p.session.sidebar.navigation_entries().first().map_or(0, |e| e.unread) }).collect();
        let email_row = self.session.as_ref().and_then(|s| s.verification.as_ref()).is_none_or(|v| v.email_available());
        // The root first: every page that comes out of it is drawn over it.
        let launch = {
            let mut root = settings::Root { dirs: self.dirs.as_ref(), current: &self.root, session: self.session.as_mut(), running: &running, launch: None };
            settings::show(ui.ctx(), &mut self.rail, &self.prefs, Some(&mut root), t);
            root.launch
        };
        let new = settings::category_page(ui.ctx(), &mut self.rail, &self.prefs, !self.parked.is_empty(), self.session.as_mut(), &mut self.device_fields, self.dirs.as_ref(), t);
        let launch = accounts::show(ui.ctx(), &mut self.rail, &self.root, self.session.as_mut(), &mut self.account_form, email_row, t).or(launch);
        if let Some(launch) = launch {
            self.account_launch(launch);
        }
        self.sign_out_step(ui.ctx());
        #[cfg(feature = "calls")]
        self.sync_call_test();
        let new = new.or_else(|| customize::show(ui.ctx(), &mut self.rail, &self.prefs, self.system_scale, self.dirs.as_ref(), t));
        #[cfg(feature = "calls")]
        let new = new.or_else(|| call_audio::page(ui.ctx(), &mut self.rail, &self.prefs, self.dirs.as_ref(), t));
        #[cfg(feature = "calls")]
        call_test::page(ui.ctx(), &mut self.rail, &self.prefs.call_audio, t);
        // Drawn after the settings, which stay under them on a phone.
        #[cfg(feature = "stt-whisper")]
        let new = transcription::pages(ui.ctx(), &mut self.rail, &self.prefs, self.dirs.as_ref(), t).or(new);
        self.about_page(ui.ctx(), t);
        self.password_page(ui.ctx(), t);
        self.email_page(ui.ctx(), t);
        ignored::show(ui.ctx(), &mut self.rail, self.session.as_mut(), t);
        if let Some(new) = new {
            #[cfg(target_os = "ios")]
            if new.icon != self.prefs.icon {
                mobile::set_app_icon(new.icon);
            }
            if new.icon != self.prefs.icon
                && let Some(icon) = app_icon(new.icon)
            {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Icon(Some(std::sync::Arc::new(icon))));
                #[cfg(target_os = "macos")]
                mac_dock_icon(new.icon);
            }
            if new.language != self.prefs.language {
                matrix_desktop::i18n::apply(new.language, Some(ui.ctx()));
            }
            // Switching it back on merges the list at once, even after an account was picked from the menu.
            if new.unified_list && !self.prefs.unified_list {
                self.rail.one_account = false;
            }
            matrix_engine::media_cache::set_limit(u64::from(new.media_cache_mb) << 20);
            matrix_engine::media::set_preview_percent(new.media_preview.percent());
            self.prefs = new;
            self.applied = None;
        }
    }

    /// What «Settings» and «Profile» ask about the accounts.
    fn account_launch(&mut self, launch: accounts::Launch) {
        let Some(dirs) = self.dirs.clone() else { return };
        match launch {
            accounts::Launch::Open(dir) => {
                // The switch closes every drawer; the settings stay as they were, on the new account. Not when it did not start: its error must show.
                let drawer = self.rail.settings;
                self.open_account(dir);
                self.rail.settings = drawer && self.start_error.is_none();
            }
            accounts::Launch::Add => {
                let next = matrix_desktop::AccountCatalog::load(&dirs).next_root(&dirs);
                let previous = self.root.clone();
                self.open_account(next.clone());
                // The way back from the sign-in form: only if the new profile really is on screen and the old one runs.
                self.add_from = (self.root == next && self.session.is_some()).then_some(previous);
            }
            accounts::Launch::SignOut(dir) => {
                let catalog = matrix_desktop::AccountCatalog::load(&dirs);
                let entry = catalog.id_for_root(&dirs, &dir).and_then(|id| catalog.get(id));
                let id = entry.and_then(|e| e.user_id.as_deref().or(e.homeserver.as_deref())).unwrap_or_default();
                let name = entry.map(|e| e.label.as_str()).filter(|l| !l.is_empty()).unwrap_or(id);
                self.sign_out = Some(accounts::SignOut::new(dir, name, id));
            }
        }
    }

    fn account_recovery(&mut self, ui: &mut egui::Ui, t: &DesignTokens) {
        let entry = self.catalog_entry();
        let mut retry = false;
        let mut again = false;
        let mut switch = None;
        let line = self.session.as_ref().and_then(|s| s.status().error_message()).unwrap_or(i18n::t("Could not open this account."));
        let who = entry.as_ref().map(|e| (e.label.as_str(), e.user_id.as_deref()));
        let (r, a, out) = recovery_screen(ui, t, who, line, |ui, size| {
            if let Some(d) = &self.dirs {
                let c = matrix_desktop::AccountCatalog::load(d);
                let others: Vec<_> = c.accounts().iter().filter_map(|e| {
                    let path = c.data_dir(d, e.id)?;
                    (path != self.root && self.parked.iter().any(|p| p.root == path && p.session.account.is_some()))
                        .then(|| (path, e.label.clone(), e.user_id.clone().unwrap_or_default()))
                }).collect();
                if ui.add_enabled(!others.is_empty(), egui::Button::new(i18n::t("Switch account")).min_size(size)).clicked() {
                    self.recovery_switch = !self.recovery_switch;
                }
                if self.recovery_switch {
                    for (path, name, id) in others {
                        if accounts::switch_row(ui, &name, &id, &avatar::Avatar::Missing, false, 0, t).clicked() { switch = Some(path); }
                    }
                }
            }
        });
        (retry, again) = (r, a);
        if out {
            let name = entry.as_ref().map_or("", |e| e.label.as_str());
            let id = entry.as_ref().and_then(|e| e.user_id.as_deref()).unwrap_or("");
            self.sign_out = Some(accounts::SignOut::new(self.root.clone(), name, id));
        }
        if let Some(path) = switch {
            self.startup = None;
            self.open_account(path);
        } else if retry || again {
            self.startup = None;
            self.account_notice = None;
            self.sign_out = None;
            let control = self.session.take().map(|s| {
                let c = s.control();
                c.stop();
                c
            });
            self.reopening = Some((control, again));
        }
    }

    fn reopen_account(&mut self, again: bool) {
        let entry = self.catalog_entry();
        if let Some(d) = &self.dirs {
            match Session::start_mode(d, self.root.clone(), self.trust.clone(), again) {
                Ok(mut s) => {
                    if again && let Some(e) = entry {
                        let (server, user) = account_login_fields(e.homeserver.as_deref(), e.user_id.as_deref());
                        s.homeserver = server;
                        s.user = user;
                    }
                    self.session = Some(s);
                    self.start_error = None;
                    self.signing_in_again = again;
                    self.remembered_root = None;
                    self.login_sent = false;
                }
                Err(e) => self.start_error = Some(e),
            }
        }
    }

    fn sign_in(&mut self, ui: &mut egui::Ui, t: &DesignTokens) {
        let mut retry = false;
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(rgb(t.timeline))).show(ui, |ui| {
            let room = ui.available_height();
            // Scrolls when the keyboard (it shrinks the content rect) or a large text size leaves too little room.
            // The keyboard shrinks `room` in the very frame it opens; a scroll applied after layout comes a frame late, the focused TextEdit is
            // already clipped, stops asking for the IME and Android closes the keyboard (the show/hide loop). So the offset is fixed before layout.
            let (height_id, focus_id, scroll_id) = (egui::Id::new("signin_height"), egui::Id::new("signin_focus"), egui::Id::new("signin_scroll"));
            let (gap3, last) = (crate::metrics::get().gap * 3., ui.data(|d| d.get_temp::<f32>(height_id)).unwrap_or(0.));
            let spacer = ((room - last) / 2.).max(gap3);
            let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
            if let (Some((top, bottom)), Some(cur)) = (ui.data(|d| d.get_temp::<(f32, f32)>(focus_id)), ui.data(|d| d.get_temp::<f32>(scroll_id)))
                && mobile::keyboard() > 0.
            {
                let want = keep_in_view(cur, spacer + top, spacer + bottom, room);
                if want != cur { area = area.vertical_scroll_offset(want); }
            }
            let out = area.show(ui, |ui| {
                let m = crate::metrics::get();
                let width = (ui.available_width() - 2. * m.gap * 3.).clamp(200., 400.).min(ui.available_width()); // never wider than the screen at a huge text size
                ui.add_space(spacer);
                let top = ui.cursor().top();
                ui.vertical_centered(|ui| {
                    ui.allocate_ui_with_layout(egui::vec2(width, 0.), dir::col(), |ui| match &mut self.session {
                        Some(session) => retry = sign_in_form(ui, session, self.trust.as_deref(), t, self.prefs.icon_on(settings::os())),
                        None if self.reopening.is_some() => { ui.spinner(); }
                        None => { ui.label(i18n::t("Start failed")); }
                    });
                });
                ui.add_space(m.gap * 3.);
                let used = ui.cursor().top() - top;
                ui.data_mut(|d| d.insert_temp(height_id, used));
                // The focused field (any form: sign-in, unlock, recovery) relative to the form top, for the next frame.
                let field = ui.memory(|mem| mem.focused()).and_then(|id| ui.ctx().read_response(id)).map(|r| r.rect).filter(|r| r.top() >= top);
                ui.data_mut(|d| match field {
                    Some(r) => { d.insert_temp(focus_id, (r.top() - top, r.bottom() - top)); }
                    None => d.remove::<(f32, f32)>(focus_id),
                });
            });
            ui.data_mut(|d| d.insert_temp(scroll_id, out.state.offset().y));
        });
        if retry {
            let control = self.session.take().map(|s| { let c = s.control(); c.stop(); c });
            self.reopening = Some((control, false));
        }
    }
}

/// Local conversations and server users use the same search models as the GPUI switcher.
/// The header of a pending invitation (or request) names the account that will enter, before the room.
fn invite_account(ui: &mut egui::Ui, s: &Session, t: &DesignTokens) {
    if s.sidebar.selected_invite().is_some() {
        list::AccountMark::of(s).title(ui, t);
    }
}

fn quick_search(ctx: &egui::Context, s: &mut Session, t: &DesignTokens) {
    use matrix_desktop::quick_search::{Entry, Index};
    use matrix_engine::operations::SearchState;
    let who = list::AccountMark::of(s);
    let rooms = s.sidebar.rooms();
    let count = rooms.len() as u64;
    let index = Index::new(rooms.iter().enumerate().filter(|(_, r)| !r.info.is_space && !r.info.pending() && !s.sidebar.is_replaced(r)).map(|(i, r)| Entry::from_room(r, count - i as u64)));
    let hits = quick_hits(&index, &s.new_term);
    let typed = !s.new_term.trim().is_empty();
    let users: Vec<_> = match &s.users {
        SearchState::Results { hits, .. } if typed => hits.iter().take(5).cloned().collect(),
        _ => Vec::new(),
    };
    let public: Vec<_> = match &s.public_rooms {
        matrix_engine::search::SearchState::Results { hits, .. } if typed => hits.iter().take(matrix_desktop::quick_search::ROOMS_LIMIT).cloned().collect(),
        _ => Vec::new(),
    };
    let joins: Vec<_> = public.iter().map(|h| s.joins.get(&h.room_id).map(|j| (j.is_running(), j.line(), j.error().is_some()))).collect();
    let total = hits.len() + users.len() + public.len();
    // Up/Down/Enter are taken before the field sees them; Esc closes through the modal.
    let (down, up, enter) = ctx.input_mut(|i| (i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown), i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp), i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)));
    if total > 0 {
        if down { s.quick_sel = (s.quick_sel + 1) % total; }
        if up { s.quick_sel = (s.quick_sel + total - 1) % total; }
    }
    s.quick_sel = s.quick_sel.min(total.saturating_sub(1));
    let sel = s.quick_sel;
    let moved = down || up;
    let mut picked = if enter && total > 0 { Some(sel) } else { None };
    let mut closed = false;
    let dismissed = page::show(ctx, "quick-search", t, |ui| {
        if !layout::compact(ui.ctx()) { ui.set_width(crate::dir::fit(ui, 360.)); }
        closed = page::head_for(ui, Some(&who), i18n::t("Search"), i18n::t("Close"), t, |_| {});
        let width = ui.available_width();
        let field = metrics::search_as(ui, Some(egui::Id::unique("quick-search-field")), [width, metrics::button()], &mut s.new_term, i18n::t("Search"));
        if field.changed() {
            s.users = SearchState::Idle;
            s.public_rooms = matrix_engine::search::SearchState::Idle;
            s.quick_sel = 0;
        }
        let height = if layout::compact(ui.ctx()) { ui.available_height() } else { 360. };
        egui::ScrollArea::vertical().max_height(height).show(ui, |ui| {
            if !hits.is_empty() { ui.label(i18n::t("Conversations")); }
            for (i, hit) in hits.iter().enumerate() {
                let room = rooms.iter().find(|r| r.scope.room_id.as_str() == hit.id);
                let picture = avatar::lookup(&s.avatars, room.and_then(|r| r.info.avatar.as_deref()));
                let initials = matrix_desktop::initials(&hit.name);
                let r = ui.push_id(&hit.id, |ui| rows::named_row(ui, &hit.name, None, i == sel, &picture, &initials, t)).inner;
                if i == sel && moved { r.scroll_to_me(None); }
                if r.clicked() { picked = Some(i); }
            }
            if !users.is_empty() { ui.label(i18n::t("Users")); }
            let duplicates = crate::rows::duplicate_names(users.iter().map(|hit| hit.display_name.as_deref().unwrap_or(&hit.user_id)));
            for (i, (hit, duplicate)) in users.iter().zip(duplicates).enumerate() {
                let name = hit.display_name.as_deref().unwrap_or(&hit.user_id);
                let index = hits.len() + i;
                let r = ui.push_id(&hit.user_id, |ui| crate::rows::person_row(ui, name, &hit.user_id, duplicate, index == sel, &crate::avatar::lookup(&s.avatars, hit.avatar_url.as_deref()), t)).inner;
                if index == sel && moved { r.scroll_to_me(None); }
                if r.clicked() { picked = Some(index); }
            }
            if !public.is_empty() { ui.label(i18n::t("Public rooms")); }
            for (i, hit) in public.iter().enumerate() {
                let r = public_room_row(ui, hits.len() + users.len() + i == sel, hit.name.clone(), joins[i]);
                if hits.len() + users.len() + i == sel && moved { r.scroll_to_me(None); }
                if r.clicked() { picked = Some(hits.len() + users.len() + i); }
            }
        });
    });
    if let Some(i) = picked {
        if let Some(hit) = hits.get(i) {
            let scope = s.sidebar.rooms().iter().find(|r| r.scope.room_id.as_str() == hit.id).map(|r| r.scope.clone());
            if let Some(scope) = scope { s.open_room(&scope); }
        } else if let Some(hit) = users.get(i - hits.len()) {
            s.start_dm(hit.user_id.clone());
        } else if let Some(hit) = public.get(i - hits.len() - users.len()) {
            let joined = s.sidebar.rooms().iter().find(|r| !r.info.pending() && r.scope.room_id.as_str() == hit.room_id).map(|r| r.scope.clone());
            match joined {
                Some(scope) => { s.open_room(&scope); }
                // The search stays open on the row until the join's real outcome.
                None => { s.join_public(hit); return; }
            }
        }
        s.quick_open = false;
    }
    if closed || dismissed { s.quick_open = false; }
}

fn quick_hits(index: &matrix_desktop::quick_search::Index, term: &str) -> Vec<matrix_desktop::quick_search::Hit> {
    index.search(term, 20)
}

/// Right-click menu: only what the engine says the user may do with the message (a long press shows the same entries in `touch_menu`).
/// One card: the reactions as its first row, then the entries or the emoji grid. It opens across at the click, under the bubble (over it with no room below)
/// (`touch_menu::desktop_block`), and keeps that place whatever it shows.
fn message_menu(ctx: &egui::Context, s: &mut Session, t: &DesignTokens) {
    if s.lift.as_ref().is_some_and(|l| !l.desktop) { return; }
    let Some(pos) = s.menu else { return };
    let fresh = std::mem::take(&mut s.menu_fresh);
    if fresh {
        ctx.data_mut(|d| {
            d.remove_temp::<bool>(egui::Id::new(touch_menu::MORE_ID));
            d.remove_temp::<egui::Pos2>(touch_menu::origin_id());
            d.insert_temp(touch_menu::hull_id(), egui::Rect::NOTHING);
        });
    }
    let entries = touch_menu::entries(s);
    let readers = touch_menu::readers(s);
    let mut pick = None;
    let own = |key: &str| s.reacted(key);
    let frame = egui::Frame::menu(&ctx.global_style()).fill(rgb(t.surface));
    // Where it opens, once the engine has answered (its size is known then): the timeline and the window as they were.
    let size = entries.as_ref().map(|(p, items)| touch_menu::desktop_size(ctx, &frame, p.react, items, readers.len()));
    let at = match (&size, ctx.data(|d| d.get_temp::<egui::Pos2>(touch_menu::origin_id()))) {
        (_, Some(at)) => at,
        (Some((_, size)), None) => {
            let window = ctx.content_rect().shrink(8.);
            let view = s.lift.as_ref().map_or(window, |l| l.view);
            let view = egui::Rect::from_x_y_ranges(view.x_range(), window.y_range()).shrink2(egui::vec2(8., 0.));
            let bubble = s.lift.as_ref().map_or(egui::Rect::from_min_max(pos, pos), |l| l.rect);
            let at = touch_menu::desktop_block(window, view, pos, bubble, size.x, size.y);
            ctx.data_mut(|d| d.insert_temp(touch_menu::origin_id(), at));
            at
        }
        (None, None) => pos,
    };
    let (cards, _, outside) = touch_menu::desktop_menu(ctx, at, |ui, cards| {
        let (Some((p, items)), Some((inner, _))) = (&entries, size) else {
            cards.push(frame.show(ui, |ui| ui.spinner()).response.rect);
            return;
        };
        if !p.react && items.is_empty() && readers.is_empty() {
            cards.push(frame.show(ui, |ui| ui.label("—")).response.rect);
            return;
        }
        cards.push(frame.show(ui, |ui| {
            ui.set_width(inner);
            let content = touch_menu::Content { react: p.react, grid: touch_menu::more_open(ui.ctx()), own: &own, items, readers: &readers, avatars: &s.avatars, scroll: false, cell: touch_menu::quick_side(ui.ctx()), row: touch_menu::row_height(), gap: touch_menu::QUICK_GAP, picker: touch_menu::desktop_picker(ui.ctx(), touch_menu::quick_side(ui.ctx())) };
            pick = touch_menu::block(ui, &content, t);
        }).response.rect);
    });
    match pick {
        Some(touch_menu::Pick::Do(action)) => touch_menu::apply(ctx, s, action),
        Some(touch_menu::Pick::React(key)) => s.react(key),
        Some(touch_menu::Pick::Picker) => {
            let open = touch_menu::more_open(ctx);
            ctx.data_mut(|d| d.insert_temp(egui::Id::new(touch_menu::MORE_ID), !open));
        }
        None => {
            // The card as drawn, not `area.response`: an area pushed inside the window keeps the rect it had before the push for hit-testing.
            let outside = !fresh && outside;
            if outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                s.close_menu();
            }
        }
    }
}

/// The form for the flow the backend asked for: new profile (server, user, password) or unlock.
/// Scroll offset that keeps the focused field `[top, bottom]` (content coordinates) inside a view `height` tall, moving as little as possible.
fn keep_in_view(offset: f32, top: f32, bottom: f32, height: f32) -> f32 {
    if bottom - top >= height || top < offset { top.max(0.) } else if bottom > offset + height { bottom - height } else { offset }
}

/// True when «Retry» was clicked: the profile failed to open for good (the worker is gone), so the session restarts.
fn sign_in_form(ui: &mut egui::Ui, s: &mut Session, trust: Option<&[u8]>, t: &DesignTokens, icon: matrix_desktop::IconChoice) -> bool {
    use matrix_engine::signin::SignInMode;
    if s.recovering() {
        recovery_form(ui, s, t);
        return false;
    }
    let status = s.status();
    // A failed open is final: no «Unlocking…» spinner on a dead worker, the error and the one action that works.
    if let (FormStatus::Failed(_), Some(message)) = (status, status.error_message()) {
        ui.label(RichText::new(message).color(rgb(t.error)));
        ui.add_space(crate::metrics::get().gap * 1.5);
        let retry = egui::Button::new(RichText::new(i18n::t("Retry")).strong().color(rgb(t.on_accent))).fill(rgb(t.accent)).corner_radius(CornerRadius::same(crate::metrics::get().radius.max(12.) as u8));
        return ui.add_sized([ui.available_width(), crate::metrics::button() + 4.], retry).clicked();
    }
    let prompt = match status {
        FormStatus::Prompt(p) => Some(p),
        _ => None,
    };
    // While no prompt is shown (login in flight, start-up) keep the flow of the last prompt and time the wait.
    let (mode_id, since_id) = (egui::Id::new("signin_mode"), egui::Id::new("signin_wait"));
    if let Some(p) = prompt {
        ui.data_mut(|d| {
            d.insert_temp(mode_id, p.mode);
            d.remove::<std::time::Instant>(since_id);
        });
    }
    let mode = prompt.map_or_else(|| ui.data(|d| d.get_temp(mode_id)).unwrap_or(SignInMode::UnlockVault), |p| p.mode);
    let waited = prompt.is_none().then(|| ui.data_mut(|d| d.get_temp_mut_or_insert_with(since_id, std::time::Instant::now).elapsed()));
    let unlock = mode != SignInMode::Password;
    let m = crate::metrics::get();
    let (width, height) = (ui.available_width(), crate::metrics::button());
    let radius = CornerRadius::same(m.radius.max(12.) as u8);
    {
        let side = (height * 1.5).max(64.);
        let id = egui::Id::unique(("signin-icon", format!("{icon:?}")));
        let texture = ui.data(|d| d.get_temp::<egui::TextureHandle>(id)).or_else(|| {
            let image = app_icon(icon).or_else(|| app_icon(matrix_desktop::IconChoice::default()))?;
            let pixels = egui::ColorImage::from_rgba_unmultiplied([image.width as usize, image.height as usize], &image.rgba);
            let texture = ui.ctx().load_texture(format!("signin-icon-{icon:?}"), pixels, Default::default());
            ui.data_mut(|d| d.insert_temp(id, texture.clone()));
            Some(texture)
        });
        ui.vertical_centered(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
            if let Some(texture) = &texture {
                egui::Image::new(texture).corner_radius(CornerRadius::same((side / 4.) as u8)).paint_at(ui, rect);
            }
            ui.add_space(m.gap * 1.5);
            ui.label(RichText::new("Gnobbi").size(m.title * 1.5).strong().color(rgb(t.text)));
        });
        ui.add_space(m.gap * 3.);
    }
    // Fields: fill from the theme, no outline, accent ring while focused.
    let v = ui.visuals_mut();
    v.extreme_bg_color = rgb(t.input);
    v.selection.stroke = Stroke::new(2., rgb(t.accent));
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.bg_stroke = Stroke::NONE;
        w.corner_radius = radius;
    }
    // iOS Passwords AutoFill (egui-winit hands over what it put in the hidden fields): replaces what the form has.
    if let Some((user, pass)) = ui.data_mut(|d| d.remove_temp::<(Option<String>, Option<String>)>(egui::Id::new("winit_autofill_credentials"))) {
        for (value, text, label) in [(user, &mut s.user, "Username or Matrix ID"), (pass, &mut s.password, "Password")] {
            if let Some(value) = value {
                *text = value;
                cursor_to_end(ui.ctx(), egui::Id::NULL.with(("signin-field", i18n::t(label))), text);
            }
        }
    }
    let mut enter = false;
    let mut focused = None;
    // Android Autofill: the two credential fields (rect, focused) in window pixels.
    let mut credentials = [(egui::Rect::NOTHING, false); 2];
    // A failed sign-in says which field it is about: one line under it, not a generic one at the bottom.
    use matrix_engine::signin::{SignInError, SignInFailure};
    let (server_label, user_label, password_label) = (i18n::t("Server"), i18n::t("Username or Matrix ID"), i18n::t("Password"));
    let (mut server_error, mut user_error, mut password_error, mut targeted) = (None, None, None, false);
    if !unlock && let Some(error) = prompt.and_then(|p| p.error) {
        targeted = true;
        match (error.failure(), error) {
            (Some(SignInFailure::ServerNotFound), _) => server_error = Some(i18n::t("Server not found")),
            (Some(SignInFailure::NotAMatrixServer), _) => server_error = Some(i18n::t("This address is not a Matrix server")),
            (Some(SignInFailure::NoConnection), _) => server_error = Some(i18n::t("No connection")),
            (Some(SignInFailure::InvalidCredentials), _) => password_error = Some(i18n::t("Incorrect username or password")),
            (None, SignInError::InvalidUserId) => user_error = s.form.error_message(),
            _ => targeted = false,
        }
    }
    let mut field = |ui: &mut egui::Ui, text: &mut String, label: &str, secret: bool, purpose: egui::IMEPurpose, hint: &str, next: Option<&str>, error: Option<&str>| {
        ui.label(RichText::new(label).size(m.secondary).color(rgb(t.secondary)));
        ui.add_space(m.gap / 2.);
        let eye_id = egui::Id::new(("signin-eye", label));
        let shown = secret && ui.data(|d| d.get_temp::<bool>(eye_id)).unwrap_or(false);
        let (near, far) = (14, if secret { height as i8 } else { 14 });
        let margin = if dir::rtl() { egui::Margin { left: far, right: near, top: 0, bottom: 0 } } else { egui::Margin { left: near, right: far, top: 0, bottom: 0 } };
        let id = egui::Id::NULL.with(("signin-field", label));
        // A keyboard that adds a space after a dot must not reach the server name; filtered before the field, so the cursor stays right.
        if purpose == egui::IMEPurpose::Url && ui.memory(|mem| mem.has_focus(id)) {
            ui.input_mut(|i| for event in &mut i.events {
                if let egui::Event::Text(t) | egui::Event::Paste(t) = event { t.retain(|c| !c.is_whitespace()); }
            });
        }
        let r = ui.add_sized([width, height], crate::metrics::line(text).id(id).hint_text(hint).password(secret && !shown).ime_purpose(purpose).margin(margin));
        if secret {
            let rect = dir::flip(r.rect, egui::Rect::from_center_size(egui::pos2(r.rect.right() - height / 2., r.rect.center().y), egui::vec2(height, height)));
            let (icon, name) = if shown { (icons::Icon::EyeSlash, i18n::t("Hide password")) } else { (icons::Icon::Eye, i18n::t("Show password")) };
            if icons::button_at(ui, rect, eye_id.with("button"), icon, false, m.icon, name, None, true, 1.).clicked() {
                ui.data_mut(|d| d.insert_temp(eye_id, !shown));
            }
        }
        // Right click. Phones have their own menu on every field: iOS the system one (winit), Android `paste_menu`.
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        r.context_menu(|ui| {
            if ui.button(i18n::t_ctx("menu", "Paste")).clicked() {
                ui.memory_mut(|mem| mem.request_focus(r.id));
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                ui.close();
            }
        });
        // The text focus, not `has_focus`: the system's Autofill popup takes the window focus for a moment and that would end the session.
        let text_focus = ui.memory(|mem| mem.focused()) == Some(r.id);
        if label == user_label { credentials[0] = (r.rect, text_focus); }
        if label == password_label { credentials[1] = (r.rect, text_focus); }
        if r.gained_focus() {
            r.scroll_to_me(None);
        }
        if r.has_focus() {
            focused = Some(r.rect);
            // A TextEdit that the keyboard pushed out of the scroll area stops asking for the IME: it closes, the area grows back, it opens again.
            if !ui.is_rect_visible(r.rect) { r.scroll_to_me(None); }
        }
        // «Next»/Enter: on to the following field, on the last one sign in.
        if r.lost_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) { // consumed: the next field must not see the same Enter and give its focus up
            match next {
                Some(next) => ui.memory_mut(|mem| mem.request_focus(egui::Id::NULL.with(("signin-field", next)))),
                None => enter = true,
            }
        }
        if let Some(error) = error {
            ui.add_space(m.gap / 2.);
            ui.label(RichText::new(error).size(m.secondary).color(rgb(t.error)));
        }
        ui.add_space(m.gap * 1.5);
    };
    if mode == SignInMode::Password && forgot::is_open(ui.ctx()) {
        forgot::page(ui, t);
        return false;
    }
    if let Some(p) = prompt {
        match (p.mode, s.form.vault) {
            (SignInMode::Password, vault) => {
                if let Some(line) = forgot::done_line(ui.ctx()) {
                    ui.label(RichText::new(line).color(rgb(t.text)));
                    ui.add_space(m.gap * 1.5);
                }
                // The server of a full ID fills the Server field (the engine resolves its .well-known at sign-in) until the user types there.
                let (auto_id, focus_id) = (egui::Id::NULL.with("signin_auto_server"), egui::Id::NULL.with("signin_focused"));
                let last = ui.data(|d| d.get_temp::<String>(auto_id)).unwrap_or_default();
                if s.homeserver.is_empty() || s.homeserver == last {
                    s.homeserver = matrix_engine::signin::server_of_id(&s.user).unwrap_or_default().to_owned();
                    ui.data_mut(|d| d.insert_temp(auto_id, s.homeserver.clone()));
                }
                // The user name has the focus when the form opens.
                if !ui.data(|d| d.get_temp::<bool>(focus_id)).unwrap_or(false) {
                    ui.memory_mut(|mem| mem.request_focus(egui::Id::NULL.with(("signin-field", user_label))));
                    ui.data_mut(|d| d.insert_temp(focus_id, true));
                }
                field(ui, &mut s.user, user_label, false, egui::IMEPurpose::Username, "", Some(server_label), user_error);
                field(ui, &mut s.homeserver, server_label, false, egui::IMEPurpose::Url, i18n::t("example.org"), Some(password_label), server_error);
                field(ui, &mut s.password, password_label, true, egui::IMEPurpose::LoginPassword, "", (!vault).then_some(i18n::t("Local passphrase")), password_error);
                forgot::link(ui, &s.homeserver, trust, t);
                if !vault {
                    field(ui, &mut s.phrase, i18n::t("Local passphrase"), true, egui::IMEPurpose::Password, "", None, None);
                }
            }
            (SignInMode::Unlock, _) => field(ui, &mut s.phrase, i18n::t("Local passphrase"), true, egui::IMEPurpose::Password, "", None, None),
            (SignInMode::UnlockVault, _) => {}
        }
    }
    // The engine gives up on its own only after discovery succeeds: after 20 s of a sign-in (not an unlock) say what the form says for an unreachable server.
    let stalled = !unlock && waited.is_some_and(|w| w > std::time::Duration::from_secs(20));
    let error = if stalled { FormStatus::Failed(matrix_engine::signin::SignInError::Discovery).error_message() } else if targeted { None } else { s.form.error_message() };
    if let Some(message) = error {
        ui.label(RichText::new(message).color(rgb(t.error)));
        ui.add_space(m.gap * 1.5);
    }
    let busy = prompt.is_none();
    let label = match (unlock, busy) {
        (false, false) => i18n::t("Sign in"),
        (true, false) => i18n::t("Unlock"),
        (false, true) => i18n::t("Signing in…"),
        (true, true) => i18n::t("Unlocking…"),
    };
    let (fill, ink) = if busy { (rgb(t.input), t.secondary) } else { (rgb(t.accent), t.on_accent) };
    let button = egui::Button::new(RichText::new(label).strong().color(rgb(ink))).fill(fill).corner_radius(radius);
    let ready = !busy;
    let r = metrics::legible(ui, ready, |ui| ui.add_sized([width, height + 4.], button));
    if busy {
        // Loading: a spinner at the left edge of the (inert) button.
        let rect = dir::flip(r.rect, egui::Rect::from_center_size(egui::pos2(r.rect.left() + height / 2. + 4., r.rect.center().y), egui::Vec2::splat(m.icon)));
        egui::Spinner::new().color(rgb(t.secondary)).paint_at(ui, rect);
    } else if ready && (r.clicked() || enter) {
        #[cfg(target_os = "android")]
        autofill::submit(&s.user, &s.password);
        forgot::clear_done(ui.ctx());
        s.submit();
    }
    if !unlock {
        ui.add_space(m.gap);
        let text = RichText::new(i18n::t("By signing in you accept the Terms of Use")).size(m.secondary).color(rgb(t.accent));
        if ui.add_sized([width, height], egui::Label::new(text).sense(egui::Sense::click())).clicked()
            && let Some(url) = matrix_desktop::SafeWebUrl::parse(matrix_desktop::build_info::TERMS_URL)
        {
            drop(matrix_desktop::open_url(&url));
        }
    }
    #[cfg(target_os = "android")]
    if credentials[0].0.is_finite() && credentials[1].0.is_finite() {
        let k = ui.ctx().pixels_per_point();
        let px = |r: egui::Rect| [r.left(), r.top(), r.right(), r.bottom()].map(|v| (v * k).round() as i32);
        let (u, p) = (px(credentials[0].0), px(credentials[1].0));
        let field = if credentials[0].1 { autofill::USER } else if credentials[1].1 { autofill::PASSWORD } else { 0 };
        autofill::frame(field, [u[0], u[1], u[2], u[3], p[0], p[1], p[2], p[3]]);
    } else {
        autofill::keep(); // the sign-in is in flight: the fields are not drawn, the form is not gone
    }
    let _ = credentials;
    // When the keyboard opens or closes, bring the button into view with the focused field, if both fit above the keyboard.
    let (kb_id, kb) = (egui::Id::new("signin_keyboard"), mobile::keyboard());
    let moved = ui.data(|d| d.get_temp::<f32>(kb_id)) != Some(kb);
    ui.data_mut(|d| d.insert_temp(kb_id, kb));
    if moved && let Some(field) = focused {
        let both = field.union(r.rect);
        if both.height() <= ui.clip_rect().height() { ui.scroll_to_rect(both, None); }
    }
    false
}

/// A value written into a field from outside (AutoFill) leaves egui's cursor where it was: put it after the text.
fn cursor_to_end(ctx: &egui::Context, id: egui::Id, text: &str) {
    let mut state = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
    state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(text.chars().count()))));
    state.store(ctx, id);
}

/// «Cronologia cifrata»: the recovery key restores old encrypted messages; it can be skipped.
fn recovery_form(ui: &mut egui::Ui, s: &mut Session, t: &DesignTokens) {
    ui.heading(i18n::t("Encrypted history"));
    ui.add_space(8.);
    let accent = |text: &str| egui::Button::new(egui::RichText::new(text).color(list::rgb(t.on_accent))).fill(list::rgb(t.accent));
    if let Some(key) = s.form.recovery_key() {
        ui.label(i18n::t("Matrix recovery key"));
        let kept_id = egui::Id::new("sign-in-key-kept");
        let mut kept = ui.data(|d| d.get_temp::<bool>(kept_id)).unwrap_or(false);
        devices::key_view(ui, key, &mut kept);
        settings::switch(ui, i18n::t("I kept it elsewhere"), &mut kept, t);
        ui.data_mut(|d| d.insert_temp(kept_id, kept));
        ui.add_space(8.);
        if ui.add_enabled(kept, egui::Button::new(egui::RichText::new(i18n::t("I saved the key: continue")).color(list::rgb(t.on_accent))).fill(list::rgb(t.accent)).min_size(egui::vec2(ui.available_width(), crate::metrics::button()))).clicked() {
            ui.data_mut(|d| d.remove::<bool>(kept_id));
            s.defer_recovery();
        }
        return;
    }
    if matches!(s.form.recovery(), Some(matrix_engine::signin::RecoveryState::Pending))
        || s.form.setup_phase() == Some(matrix_desktop::SetupPhase::Pending)
    {
        ui.spinner();
        return;
    }
    if s.form.recovery() != Some(matrix_engine::signin::RecoveryState::Unsupported) {
        let r = ui.add_sized([ui.available_width(), crate::metrics::button()], crate::metrics::line(&mut s.phrase).hint_text(i18n::t("Matrix recovery key")).password(true));
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        ui.add_space(8.);
        if ui.add_sized([ui.available_width(), crate::metrics::button()], accent(i18n::t("Recover encrypted history"))).clicked() || enter {
            s.recover();
        }
    } else if s.form.setup_offered() {
        let label = if s.form.setup_phase().is_some() { i18n::t("Try creating the key again") } else { i18n::t("Create recovery key") };
        if ui.add_sized([ui.available_width(), crate::metrics::button()], accent(label)).clicked() {
            s.setup_recovery();
        }
    }
    if (s.form.setup_phase().is_some() || matches!(s.form.recovery(), Some(matrix_engine::signin::RecoveryState::Failed(_))))
        && let Some(message) = s.form.error_message()
    {
        ui.colored_label(ui.visuals().error_fg_color, message);
    }
    ui.add_space(6.);
    if ui.add_sized([ui.available_width(), crate::metrics::button()], accent(i18n::t("Continue without recovery"))).clicked() {
        s.defer_recovery();
    }
}

/// First instance listens for later launches; if one is already running
/// the launch is handed to it and this process exits. Socket trouble only costs this behaviour.
#[cfg(target_os = "linux")]
fn single_instance_gate(link: Option<String>) {
    use matrix_desktop::single_instance::{Claim, claim, default_socket_path, outgoing, serve};
    let Some(path) = default_socket_path() else {
        return matrix_domain::qeprintln!("Gnobbi: single instance off (no private state directory)");
    };
    match claim(&path, &outgoing(link)) {
        Ok(Claim::First(listener)) => serve(listener),
        Ok(Claim::Delivered) => std::process::exit(0),
        Err(error) => matrix_domain::qeprintln!("Gnobbi: single instance off ({error})"),
    }
}

#[cfg(windows)]
fn single_instance_gate(_link: Option<String>) {
    use matrix_desktop::windows_link::{Claim, claim};
    match claim("") {
        Ok(Claim::First) => {}
        Ok(Claim::Delivered) => std::process::exit(0),
        Err(error) => matrix_domain::qeprintln!("Gnobbi: single instance off ({error})"),
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
fn single_instance_gate(_link: Option<String>) {}

/// Linux and iOS: the bundled Noto Color Emoji (SIL OFL 1.1, see THIRD_PARTY_NOTICES.md) as the last fallback, so the emoji set is the
/// same on every system and never depends on the app being allowed to read Apple Color Emoji (on iOS the system font provider
/// found nothing on the owner's iPhone). macOS and Windows keep their own emoji font (system_fonts).
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use matrix_desktop::tray::Tray as TrayHandle;
/// Mobile stub: the tray module needs tray-icon, which does not exist on iOS or Android.
#[cfg(any(target_os = "ios", target_os = "android"))]
struct TrayHandle;
#[cfg(any(target_os = "ios", target_os = "android"))]
impl TrayHandle { fn start() -> Option<Self> { None } }

fn register_emoji_font(ctx: &egui::Context) {
    #[cfg(any(target_os = "linux", target_os = "ios", target_os = "android"))]
    {
        static NOTO_COLOR_EMOJI: &[u8] = include_bytes!("../../../assets/fonts/NotoColorEmoji.ttf");
        ctx.add_font(egui::epaint::text::FontInsert::new(
            "noto-color-emoji",
            egui::FontData::from_static(NOTO_COLOR_EMOJI),
            vec![
                egui::epaint::text::InsertFontFamily { family: egui::FontFamily::Proportional, priority: egui::epaint::text::FontPriority::Lowest },
                egui::epaint::text::InsertFontFamily { family: egui::FontFamily::Monospace, priority: egui::epaint::text::FontPriority::Lowest },
            ],
        ));
    }
    #[cfg(not(any(target_os = "linux", target_os = "ios", target_os = "android")))]
    let _ = ctx;
}

/// The icon chosen in Settings as the window/Dock icon (Linux Wayland takes it from the installed desktop entry instead).
fn app_icon(choice: matrix_desktop::IconChoice) -> Option<egui::IconData> {
    let img = image::load_from_memory_with_format(choice.runtime_png(), image::ImageFormat::Png).ok()?.into_rgba8();
    Some(egui::IconData { width: img.width(), height: img.height(), rgba: img.into_raw() })
}

/// macOS: winit ignores the window icon, so the Dock icon is set on NSApplication (the menu bar tray keeps its own template glyph).
#[cfg(target_os = "macos")]
fn mac_dock_icon(choice: matrix_desktop::IconChoice) {
    use cocoa::{appkit::NSApp, base::{id, nil}};
    use objc::{class, msg_send, sel, sel_impl};
    let png = choice.runtime_png();
    // SAFETY: called on the main thread (App::new / update) with a live NSApplication; NSData copies the bytes.
    unsafe {
        let data: id = msg_send![class!(NSData), dataWithBytes: png.as_ptr() length: png.len()];
        let image: id = msg_send![class!(NSImage), alloc];
        let image: id = msg_send![image, initWithData: data];
        if image != nil {
            let _: () = msg_send![NSApp(), setApplicationIconImage: image];
            matrix_domain::qeprintln!("Gnobbi: Dock icon set to {choice:?}");
        }
    }
}

/// macOS: closing to the tray hides the whole app (like Cmd+H) instead of ordering the window out, because a window that is not
/// visible gets no frames, so a tray or Dock click would never reach `update`; the Dock click unhides it by itself.
#[cfg(target_os = "macos")]
fn mac_app(hide: bool) {
    use cocoa::{appkit::NSApp, base::{id, nil, YES}};
    use objc::{msg_send, sel, sel_impl};
    // SAFETY: called from `update`, i.e. on the main thread, with a live NSApplication.
    unsafe {
        let app: id = NSApp();
        if hide {
            let _: () = msg_send![app, hide: nil];
        } else {
            let _: () = msg_send![app, unhide: nil];
            let _: () = msg_send![app, activateIgnoringOtherApps: YES];
        }
    }
}

/// What a macOS Edit menu entry sends to egui: copy/cut/paste take the fork's clipboard path, the rest is the key egui itself binds.
enum EditInput {
    Request(egui::ViewportCommand),
    Key(egui::Key, egui::Modifiers),
}

fn edit_input(edit: matrix_desktop::tray_menu::Edit) -> EditInput {
    use matrix_desktop::tray_menu::Edit;
    let command = egui::Modifiers::COMMAND;
    match edit {
        Edit::Cut => EditInput::Request(egui::ViewportCommand::RequestCut),
        Edit::Copy => EditInput::Request(egui::ViewportCommand::RequestCopy),
        Edit::Paste => EditInput::Request(egui::ViewportCommand::RequestPaste),
        Edit::Undo => EditInput::Key(egui::Key::Z, command),
        Edit::Redo => EditInput::Key(egui::Key::Z, command | egui::Modifiers::SHIFT),
        Edit::SelectAll => EditInput::Key(egui::Key::A, command),
    }
}

fn take_once(done: &mut bool) -> bool {
    !std::mem::replace(done, true)
}

/// Android entry (NativeActivity): the activity's app handle is the only thing the event loop needs besides the options.
#[cfg(target_os = "android")]
static ANDROID_APP: std::sync::OnceLock<android_activity::AndroidApp> = std::sync::OnceLock::new();

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub fn android_main(app: android_activity::AndroidApp) {
    android_logger::init_once(android_logger::Config::default().with_tag("gnobbi").with_max_level(log::LevelFilter::Info));
    // No HOME on Android: the XDG fallbacks of app_dirs then land in the app's private dir.
    // Canonical: /data/user/0 is a symlink to /data/data and the engine refuses store paths with a link in them.
    if let Some(dir) = app.internal_data_path().and_then(|d| d.canonicalize().ok()) {
        unsafe { std::env::set_var("HOME", dir) };
    }
    // shortcut: engine logs always on while the port is a spike; drop with the first release build.
    if std::env::var_os("RUST_LOG").is_none() {
        unsafe { std::env::set_var("RUST_LOG", "info") };
    }
    // Debug and test-hooks builds: an app has no environment on Android, so `files/gnobbi-env` (KEY=VALUE per line, put there with `adb shell run-as`) stands in for the GNOBBI_EGUI_* hooks.
    #[cfg(any(debug_assertions, feature = "test-hooks"))]
    if let Some(text) = std::env::var_os("HOME").and_then(|h| std::fs::read_to_string(std::path::Path::new(&h).join("gnobbi-env")).ok()) {
        for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
            unsafe { std::env::set_var(key, value) };
        }
    }
    let _ = ANDROID_APP.set(app);
    matrix_engine::verification::set_own_flow_hook(mobile::own_flow_hook);
    if let Err(e) = main() {
        log::error!("gnobbi exited: {e}");
    }
}

/// «Copy diagnostics»: the block for a bug report; the account comes from the catalog, the SDK version from the build.
fn diagnostics(ctx: &egui::Context, dirs: &Option<matrix_desktop::AppDirs>, root: &std::path::Path, theme: matrix_desktop::Theme, p: &Preferences) -> String {
    let catalog = dirs.as_ref().map(matrix_desktop::AccountCatalog::load);
    let entry = dirs.as_ref().zip(catalog.as_ref()).and_then(|(d, c)| c.id_for_root(d, root).and_then(|id| c.get(id)));
    let size = ctx.content_rect().size();
    let settings = [("link_previews", p.link_previews.to_string()), ("auto_maps", p.auto_maps.to_string()), ("language", p.language.code().to_owned()), ("text_size", format!("{:?}", p.text_size)), ("density", format!("{:?}", p.density))];
    let facts = matrix_desktop::diagnostics::Facts { system: &matrix_desktop::build_info::system_version(), screen: (size.x, size.y), scale: ctx.pixels_per_point(), theme: &format!("{theme:?}"), user_id: entry.and_then(|e| e.user_id.as_deref()), homeserver: entry.and_then(|e| e.homeserver.as_deref()), accounts: catalog.as_ref().map_or(0, |c| c.accounts().len()), settings: &settings };
    let log = dirs.as_ref().and_then(|d| std::fs::read_to_string(d.data.join("room-open.log")).ok()).unwrap_or_default();
    matrix_desktop::diagnostics::report(&matrix_desktop::build_info::BUILD_INFO, &facts, &matrix_desktop::diagnostics::log_tail(&log, 100, std::env::var_os("RUST_LOG").is_some()))
}

/// The SDK's message index logs every indexed event (the text) at debug level: never, whatever `RUST_LOG` says.
const NO_INDEX_LOG: &str = "matrix_sdk_search=off";

/// The one tracing subscriber: the error log (warn/error, always on, privacy-filtered) plus, as before, the desktop `room-open.log`
/// (emptied at each start; `RUST_LOG` overrides its filter) or, on iOS/Android, stderr only when `RUST_LOG` is set.
fn init_tracing(dir: Option<&std::path::Path>) {
    use tracing_subscriber::{Layer, layer::SubscriberExt, util::SubscriberInitExt};
    type L = Box<dyn Layer<tracing_subscriber::Registry> + Send + Sync>;
    let mut layers: Vec<L> = vec![matrix_desktop::error_log::layer()];
    let filter = |default: &str| tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default)).add_directive(NO_INDEX_LOG.parse().unwrap());
    // tracing-subscriber reports write failures with eprintln!, which panics on a closed stderr.
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    if let Some(file) = dir.and_then(|d| std::fs::File::create(d.join("room-open.log")).ok()) {
        layers.push(tracing_subscriber::fmt::layer().log_internal_errors(false).with_ansi(false).with_writer(std::sync::Mutex::new(file)).with_filter(filter("matrix_engine::room_sync=info")).boxed());
    }
    #[cfg(any(target_os = "ios", target_os = "android"))]
    if std::env::var_os("RUST_LOG").is_some() {
        layers.push(tracing_subscriber::fmt::layer().log_internal_errors(false).with_writer(std::io::stderr).with_filter(filter("error")).boxed());
    }
    let _ = dir;
    let _ = tracing_subscriber::registry().with(layers).try_init();
}

fn main() -> eframe::Result {
    #[cfg(any(debug_assertions, feature = "test-hooks"))]
    if let Some(dir) = matrix_desktop::hooks::var_os("GNOBBI_SCROLL_BENCH") {
        return scroll_bench::run(dir.into());
    }
    // Before any TLS use: with livekit linked rustls has two providers and panics without a choice.
    #[cfg(feature = "calls")]
    matrix_desktop::call::install_crypto_provider();
    // Desktop draws a received SVG in a child process of this executable: in that mode this call serves the parent and never returns.
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    matrix_engine::svg_sandbox::run_if_requested();
    // Windows decodes video in a child process of this executable: in that mode this call serves the parent and never returns.
    matrix_engine::video_child::run_if_requested();
    // Linux: the optional helper decodes the first picture of a video; nothing starts until a clip needs it.
    #[cfg(target_os = "linux")]
    matrix_engine::set_linux_decoder(matrix_desktop::linux_video_helper::poster);
    #[cfg(target_os = "linux")]
    matrix_engine::clip::set_linux_decoder(matrix_desktop::linux_video_playback::clip_pictures);
    // iOS: stderr goes nowhere, so `log` goes to os_log (Console / `log stream`) and stderr is piped into it line by line.
    // Android is the same: stderr (panics included) goes to logcat through the `log` logger set up in android_main.
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        use std::io::BufRead;
        use std::os::fd::FromRawFd;
        #[cfg(target_os = "ios")]
        let _ = oslog::OsLogger::new("app.gnobbi").level_filter(log::LevelFilter::Info).init();
        #[cfg(target_os = "ios")]
        matrix_desktop::audio_session::start();
        let mut fds = [0; 2];
        if unsafe { libc::pipe(fds.as_mut_ptr()) } == 0 {
            unsafe { libc::dup2(fds[1], 2); libc::dup2(fds[1], 1); }
            let rd = unsafe { std::fs::File::from_raw_fd(fds[0]) };
            std::thread::spawn(move || std::io::BufReader::new(rd).lines().map_while(Result::ok).for_each(|l| log::info!("{l}")));
        }
    }
    // Updater (Windows/Linux/macOS): the Windows helper mode and `--self-test` must run before anything else.
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if let Some(code) = matrix_desktop::update::helper::dispatch(&args) {
            std::process::exit(code);
        }
        matrix_desktop::update::startup::run_at_start();
    }
    // `gnobbi account …` is a console command: no window, no notifications, no single-instance gate.
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if args.first().map(String::as_str) == Some("account") {
            std::process::exit(matrix_desktop::account_cli::main(&args[1..]));
        }
    }
    matrix_desktop::notifications::init();
    // Test hook (debug/test-hooks builds only): a cold start from a tapped notification.
    if let Ok(payload) = matrix_desktop::hooks::var("GNOBBI_EGUI_TAP")
        && let Err(e) = matrix_desktop::notifications::tap_from_json(&payload)
    {
        matrix_domain::qeprintln!("Gnobbi: notification tap rejected: {e:?}");
    }
    // A `matrix:` link is not an option: taken out first, validated by the engine, carried out once the rooms are there.
    let (args, raw_link) = matrix_desktop::take_matrix_link(std::env::args().skip(1).collect());
    let link = raw_link.clone().and_then(|raw| matrix_engine::matrix_link::parse_matrix_link(&raw).map_err(|_| matrix_domain::qeprintln!("Gnobbi: ignored matrix link")).ok());
    #[allow(unused_mut)]
    let mut dirs = matrix_desktop::app_dirs(Platform::CURRENT, |k| std::env::var(k).ok());
    if let Some(d) = &dirs {
        emoji_picker::init(d);
        tiles::remove_old_cache(&d.cache);
        matrix_desktop::crash_log::report_previous(&d.data);
        matrix_desktop::crash_log::install(&d.data);
        matrix_desktop::error_log::init(&d.data);
    }
    init_tracing(dirs.as_ref().map(|d| d.data.as_path()));
    // iOS: an ambiguous migration must never fall back to a different store.
    #[cfg(target_os = "ios")]
    if let Some(d) = &mut dirs
        && d.data != d.config
    {
        match matrix_desktop::app_group::migrate(&d.config, &d.data) {
            Ok(()) => (),
            Err(e @ matrix_desktop::app_group::MigrationError::Ambiguous { .. }) => {
                matrix_domain::qeprintln!("Gnobbi: {e}");
                std::process::exit(1);
            }
            Err(matrix_desktop::app_group::MigrationError::Io(e)) => {
                matrix_domain::qeprintln!("Gnobbi: store migration failed: {e}");
                d.data = d.config.clone();
            }
        }
    }
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "android", target_os = "macos"))]
    if let Some(d) = &dirs {
        matrix_desktop::update::scheduler::start(d.clone(), matrix_desktop::update::shared_state(), Default::default());
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    if let Some(d) = &dirs { matrix_desktop::store_update::start(d.clone()); }
    let default_root = dirs.as_ref().map(|d| d.data.join("profile"));
    // `--signin <folder>` runs another account's profile; the default profile is the first install's.
    let mut trust = None;
    let root = match matrix_desktop::SignInOptions::parse(&args) {
        Ok(Some(o)) => {
            // An explicit CA (a test homeserver); read once, at most 1 MiB.
            trust = o.ca_file.as_ref().map(|p| {
                use std::io::Read;
                let mut pem = Vec::new();
                std::fs::File::open(p).and_then(|f| f.take(1 << 20).read_to_end(&mut pem)).unwrap_or_else(|_| {
                    matrix_domain::qeprintln!("Could not read explicit trust root");
                    std::process::exit(2);
                });
                pem
            });
            o.root
        }
        Ok(None) => default_root.clone().unwrap_or_default(),
        Err(e) => {
            matrix_domain::qeprintln!("{e}");
            std::process::exit(2);
        }
    };
    // Another profile given by hand is its own window: only the default one hands launches over to a running instance.
    let multi = Some(&root) == default_root.as_ref();
    if multi {
        single_instance_gate(raw_link);
        if let Some(dirs) = &dirs {
            // A pre-catalog install is listed in place; the profile folder does not move.
            let _ = matrix_desktop::AccountCatalog::update(dirs, |c| c.migrate_legacy(dirs));
        }
    }
    #[cfg(feature = "stt-whisper")]
    if let Some(d) = &dirs {
        if let Err(e) = matrix_desktop::models::cleanup(d) { matrix_domain::qeprintln!("model cleanup: {e}"); }
        matrix_desktop::translation_models::refresh(d);
    }
    let first = Theme::Classic.tokens();
    let icon_pref = dirs.as_ref().map(Preferences::load).unwrap_or_default().icon;
    let make_options = |backend: renderer::Backend| {
    #[cfg(not(target_os = "linux"))]
    let _ = backend;
    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions {
        viewport: viewer::integrated_titlebar(ViewportBuilder::default())
            .with_inner_size([first.width, first.height])
            .with_min_inner_size([MIN_WIDTH, MIN_HEIGHT])
            .with_title(TITLE)
            .with_app_id(APP_ID)
            .with_icon(app_icon(icon_pref.clone()).unwrap_or_default()),
        ..Default::default()
    };
    #[cfg(target_os = "android")]
    {
        options.android_app = ANDROID_APP.get().cloned();
    }
    // iOS: the Metal adapter (the simulator's at least) caps max_inter_stage_shader_variables at 15, below wgpu's default 16 that egui-wgpu requests.
    #[cfg(target_os = "ios")]
    {
        let mut setup = eframe::egui_wgpu::WgpuSetupCreateNew::without_display_handle();
        setup.device_descriptor = std::sync::Arc::new(|adapter| eframe::wgpu::DeviceDescriptor { label: Some("gnobbi"), required_limits: adapter.limits(), ..Default::default() });
        options.wgpu_options.wgpu_setup = eframe::egui_wgpu::WgpuSetup::CreateNew(setup);
    }
    #[cfg(target_os = "linux")]
    {
        options.renderer = match backend { renderer::Backend::Glow => eframe::Renderer::Glow, renderer::Backend::Wgpu => eframe::Renderer::Wgpu };
    }
    options
    };
    // A backend that fails to start never calls the creator, so the state stays in the slot for the next try.
    let slot = std::sync::Arc::new(std::sync::Mutex::new(Some((dirs, root, trust, link, multi))));
    let order = renderer::order(std::env::var("GNOBBI_RENDERER").ok().as_deref(), cfg!(target_os = "linux"));
    let result = renderer::first_ok(&order, |backend| eframe::run_native(TITLE, make_options(backend), {
        let slot = slot.clone();
        Box::new(move |cc| {
        let (dirs, root, trust, link, multi) = slot.lock().unwrap().take().expect("creator runs once");
        register_emoji_font(&cc.egui_ctx);
        scroll_keys::install(&cc.egui_ctx);
        #[cfg(target_os = "android")]
        {
            let _ = eframe::egui_winit::clipboard::ANDROID_TEXT.set(paste_menu::system_text);
        }
        icons::register(&cc.egui_ctx);
        // Every worker that feeds the UI (engine channels, tray, notification taps) wakes it here: no tick while idle.
        let waker = cc.egui_ctx.clone();
        matrix_engine::wake::set(move || waker.request_repaint());
        #[cfg(target_os = "ios")]
        {
            mobile::observe_keyboard(&cc.egui_ctx);
            mobile::observe_lifecycle(&cc.egui_ctx);
            metrics::observe_text_size(&cc.egui_ctx);
        }
        #[cfg(target_os = "ios")]
        pick::purge_temp();
        let app = App::new(dirs.as_ref(), root, trust, link, multi);
        matrix_desktop::i18n::script::use_locale_fonts(&cc.egui_ctx, matrix_desktop::i18n::current());
        Ok(Box::new(app))
        })
    }));
    result
}

#[derive(Debug, PartialEq, Eq)]
enum StartupAction { Wait, Ready, Open(std::path::PathBuf), Exhausted }

fn startup_step(pending: &mut Option<std::collections::VecDeque<std::path::PathBuf>>, opened: bool, failed: bool) -> StartupAction {
    if opened {
        *pending = None;
        return StartupAction::Ready;
    }
    if failed && let Some(queue) = pending {
        if let Some(root) = queue.pop_front() { return StartupAction::Open(root); }
        *pending = None;
        return StartupAction::Exhausted;
    }
    StartupAction::Wait
}

fn startup_roots(default: std::path::PathBuf, mut catalog: Vec<std::path::PathBuf>, saved: Option<&str>) -> Vec<std::path::PathBuf> {
    if catalog.is_empty() { return vec![default]; }
    if let Some(i) = saved.and_then(|s| catalog.iter().position(|p| p.to_str() == Some(s))) {
        let selected = catalog.remove(i);
        catalog.insert(0, selected);
    }
    catalog
}

fn remember_open_account(file: &std::path::Path, root: &std::path::Path, opened: bool) -> std::io::Result<()> {
    if opened { std::fs::write(file, root.to_string_lossy().as_bytes()) } else { Ok(()) }
}

fn restore_failed(status: FormStatus) -> bool {
    use matrix_engine::signin::{SignInMode, SignInPrompt};
    match status {
        FormStatus::Failed(_) => true,
        FormStatus::Prompt(SignInPrompt { mode: SignInMode::Unlock, .. }) => false,
        FormStatus::Prompt(SignInPrompt { mode: SignInMode::UnlockVault, error: None }) => false,
        FormStatus::Prompt(_) => true,
        _ => false,
    }
}

fn account_login_fields(homeserver: Option<&str>, user: Option<&str>) -> (String, String) {
    let user = user.unwrap_or_default().to_owned();
    let server = homeserver.filter(|s| !s.trim().is_empty()).map(str::to_owned).unwrap_or_else(|| server_for_user(&user));
    (server, user)
}

fn server_for_user(user: &str) -> String {
    user.split_once(':').map(|(_, host)| format!("https://{host}")).unwrap_or_default()
}

fn account_row_label<'a>(name: Option<&'a str>, saved: Option<&'a str>, user: Option<&'a str>) -> &'a str {
    [name, saved, user].into_iter().flatten().map(str::trim).find(|s| !s.is_empty()).unwrap_or("?")
}

/// Where the back control of the sign-in form leads. None: no way back (first run, or the account is already in).
#[derive(Debug, PartialEq)]
enum SigninBack {
    /// «Accedi di nuovo»: the recovery screen.
    Recovery,
    /// Add account: the account that was open.
    Previous,
}

fn signin_back(again: bool, previous_running: bool, authenticated: bool) -> Option<SigninBack> {
    if again { Some(SigninBack::Recovery) } else { (previous_running && !authenticated).then_some(SigninBack::Previous) }
}

/// Swaps the previous account back in as the active one and hands out the cancelled new session with its folder.
fn cancel_add<S>(current: &mut Option<S>, root: &mut std::path::PathBuf, recorded: &mut bool, parked: &mut Vec<Parked<S>>, previous: &std::path::Path) -> Option<(S, std::path::PathBuf)> {
    let i = parked.iter().position(|p| p.root == previous)?;
    let back = parked.remove(i);
    let new = current.replace(back.session)?;
    let new_root = std::mem::replace(root, back.root);
    *recorded = back.recorded;
    Some((new, new_root))
}

/// Deletes a profile folder that never got an account: only under `accounts/` and never one the catalog knows.
fn discard_new_profile(dirs: &AppDirs, dir: &std::path::Path) {
    if dir.starts_with(dirs.data.join("accounts")) && matrix_desktop::AccountCatalog::load(dirs).id_for_root(dirs, dir).is_none() {
        accounts::wipe(dir, None);
    }
}

/// The spaces rail: the shown account on top (a click lists the others), then the spaces.
/// The parked accounts as the rail lists them: in the order of the account list, each with its own layout.
fn rail_others<'a>(dirs: Option<&AppDirs>, parked: &'a [Parked], layouts: &matrix_desktop::RailLayouts) -> Vec<rail::Other<'a>> {
    let catalog = dirs.map(matrix_desktop::AccountCatalog::load);
    let id = |root: &std::path::Path| catalog.as_ref().zip(dirs).and_then(|(c, d)| c.id_for_root(d, root)).map(|id| id.as_u64());
    let mut others: Vec<_> = parked.iter().enumerate().map(|(parked, p)| {
        let who = if p.session.account_name.is_empty() { &p.session.user } else { &p.session.account_name };
        let initial = who.trim_start_matches('@').chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".to_owned());
        let key = id(&p.root);
        let at = catalog.as_ref().zip(key).and_then(|(c, k)| c.accounts().iter().position(|e| e.id.as_u64() == k));
        (at, rail::Other { sidebar: &p.session.sidebar, avatars: &p.session.avatars, layout: key.map(|k| layouts.get(k)).unwrap_or_default(), mark: (p.session.own_avatar(), initial), parked, key })
    }).collect();
    // Order of the account list; one not in it yet goes last.
    others.sort_by_key(|(at, _)| at.unwrap_or(usize::MAX));
    others.into_iter().map(|(_, o)| o).collect()
}

fn rail_panel(ui: &mut egui::Ui, session: &mut Session, rail_state: &mut rail::State, account: u64, totals: (u64, u64), spaces: &[rail::Other], others: &[(std::path::PathBuf, String, String, avatar::Avatar, Option<u64>)], (active_label, active_id): (&str, &str), t: &DesignTokens) -> Option<std::path::PathBuf> {
    let mut pick_account = None;
    dir::panel_start("rail").exact_size(rail::WIDTH).resizable(false).show_separator_line(false).frame(egui::Frame::NONE.fill(chat_background(t))).show(ui, |ui| {
        ui.add_space(8.);
        // Five dots per row fit the rail; more accounts wrap onto further rows, each centred.
        let dots = others.len().div_ceil(5) as f32 * 10.;
        let (rect, resp) = ui.allocate_exact_size(egui::Vec2::new(rail::WIDTH, 52. + dots), egui::Sense::click());
        let resp = crate::metrics::clickable(resp);
        let name = active_label;
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
        if resp.hovered() {
            ui.painter().rect_filled(rect.shrink2(egui::Vec2::new(6., 2.)), 10., rgb(t.input));
        }
        let c = rect.center_top() + egui::Vec2::new(0., 26.);
        let initial: String = name.trim_start_matches('@').chars().next().map(|ch| ch.to_uppercase().collect()).unwrap_or_else(|| "?".to_owned());
        avatar::paint(ui, c, 36., rgb(AVATAR), &session.own_avatar(), &initial, 16., rgb(t.on_accent));
        for (i, (_, _, _, _, n)) in others.iter().enumerate() {
            let in_row = (others.len() - i / 5 * 5).min(5);
            let d = egui::Pos2::new(c.x + ((i % 5) as f32 - (in_row - 1) as f32 / 2.) * 10., rect.top() + 55. + (i / 5) as f32 * 10.);
            if n.is_some_and(|n| n > 0) {
                ui.painter().circle_filled(d, 3., rgb(t.accent));
            } else {
                ui.painter().circle_stroke(d, 2.5, egui::Stroke::new(1., rgb(t.secondary)));
            }
        }
        // One account and no presence: nothing to switch to and nothing to set, so no menu.
        if !others.is_empty() || session.presence_supported {
            // Test hook: GNOBBI_EGUI_VIEW=account-menu shows the menu without a click.
            if matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").as_deref() == Ok("account-menu") {
                egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&resp));
            }
            egui::Popup::menu(&resp).align(if dir::rtl() { egui::RectAlign::LEFT_START } else { egui::RectAlign::RIGHT_START }).width(280.).frame(egui::Frame::popup(ui.style()).inner_margin(8).corner_radius(10).stroke(egui::Stroke::NONE).fill(rgb(t.surface))).show(|ui| crate::dir::popup(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                if accounts::switch_row(ui, name, active_id, &session.own_avatar(), true, 0, t).clicked() {
                    rail_state.one_account = true;
                    ui.close();
                }
                // Our phrase, under our name: a tap edits it on the account page.
                if session.read_own_status(std::time::Instant::now()) {
                    ui.ctx().request_repaint();
                }
                if session.presence_supported && let Some(status) = &session.own_status {
                    crate::list::menu_style(ui);
                    let shown = status.as_deref().unwrap_or_else(|| matrix_desktop::i18n::t("Status phrase"));
                    let row = ui.add(egui::Button::new(crate::list::item_job(icons::Icon::PencilSimple, shown, None, t)).truncate().min_size(egui::vec2(ui.available_width(), 0.)));
                    row.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{}: {shown}", matrix_desktop::i18n::t("Status phrase"))));
                    if row.clicked() {
                        rail_state.set_accounts(true);
                        rail_state.edit_status = true;
                        ui.close();
                    }
                }
                for (root, other, id, pic, unread) in others {
                    if accounts::switch_row(ui, other, id, pic, false, unread.unwrap_or(0), t).clicked() {
                        pick_account = Some(root.clone());
                        ui.close();
                    }
                }
            }));
        }
        resp.on_hover_text(name);
        let placed = session.space_placed.take();
        rail::show(ui, &mut session.sidebar, &session.avatars, rail_state, account, placed, totals, spaces, t);
    });
    pick_account
}

fn composer_height_id(ctx: &egui::Context) -> egui::Id { egui::Id::new(("composer-height", ctx.viewport_id())) }

fn composer_height(ctx: &egui::Context) -> f32 { ctx.data(|d| d.get_temp(composer_height_id(ctx))).unwrap_or(0.) }

/// A key of the Android on-screen keyboard as egui events. `physical_key: None`: it is not a hardware key, so the composer keeps Return as a new line.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn soft_key_events(k: matrix_desktop::soft_keyboard::Key) -> [egui::Event; 2] {
    use matrix_desktop::soft_keyboard::Key;
    let key = match k {
        Key::Backspace => egui::Key::Backspace,
        Key::Delete => egui::Key::Delete,
        Key::Enter => egui::Key::Enter,
        Key::Tab => egui::Key::Tab,
        Key::Left => egui::Key::ArrowLeft,
        Key::Right => egui::Key::ArrowRight,
        Key::Up => egui::Key::ArrowUp,
        Key::Down => egui::Key::ArrowDown,
    };
    [true, false].map(|pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE })
}

/// Height left above the keyboard under which the header gives way to the composer: an iPhone on its side (~190 pt), not an iPad (~430 pt).
const HEADER_MIN_HEIGHT: f32 = 300.;

fn header_hidden(keyboard_open: bool, height_left: f32) -> bool { keyboard_open && height_left < HEADER_MIN_HEIGHT }

/// Narrow window: the list takes the whole width left of the rail; a tap on a row, the open one too, goes to the chat.
fn narrow_list(ui: &mut egui::Ui, session: &mut Session, list_open: &mut bool, root: &std::path::Path, dirs: Option<&AppDirs>, list_fill: egui::Color32, unified: Option<list::Unified>, t: &DesignTokens) {
        dir::panel_start("list-narrow").exact_size(ui.available_width()).resizable(false).show_separator_line(false).frame(bar(t).fill(list_fill)).show(ui, |ui| dir::scope(ui, |ui| {
            let mut new_chat = false;
            update_button::bar(ui, dirs, t);
            gnome_offer::of_session(ui, session, root, t);
            if list::rooms(ui, session, &mut new_chat, t, unified) {
                *list_open = false;
            }
            session.new_open |= new_chat;
        }));
}

/// Wide window: the resizable list, its width remembered once the drag is over.
fn wide_list(ui: &mut egui::Ui, session: &mut Session, prefs: &mut Preferences, root: &std::path::Path, dirs: Option<&AppDirs>, list_fill: egui::Color32, unified: Option<list::Unified>, t: &DesignTokens) {
        let max = list_max_width(ui.ctx().content_rect().width());
        let resize_id = ui.scope_id().with_salt(egui::IdSalt::new("list")).with("__resize");
        let hovered = ui.style().visuals.widgets.hovered.fg_stroke;
        let active = ui.style().visuals.widgets.active.fg_stroke;
        let highlight = Stroke::NONE;
        ui.style_mut().visuals.widgets.hovered.fg_stroke = highlight;
        ui.style_mut().visuals.widgets.active.fg_stroke = highlight;
        let response = dir::panel_start("list")
            .default_size(prefs.list_width.map_or(t.sidebar, |w| w as f32))
            .size_range(240. ..=max).resizable(true).show_separator_line(false)
            .frame(bar(t).fill(list_fill)).show(ui, |ui| {
                ui.style_mut().visuals.widgets.hovered.fg_stroke = hovered;
                ui.style_mut().visuals.widgets.active.fg_stroke = active;
                let mut new_chat = false;
                update_button::bar(ui, dirs, t);
                gnome_offer::of_session(ui, session, root, t);
                dir::scope(ui, |ui| list::rooms(ui, session, &mut new_chat, t, unified));
                session.new_open |= new_chat;
            });
        ui.style_mut().visuals.widgets.hovered.fg_stroke = hovered;
        ui.style_mut().visuals.widgets.active.fg_stroke = active;
        if let Some(handle) = ui.read_response(resize_id)
            && handle.drag_stopped()
        {
            let width = handle.interact_pointer_pos().map_or(response.response.rect.width(), |p| if dir::rtl() { response.response.rect.right() - p.x } else { p.x - response.response.rect.left() }).clamp(240., max).round() as u32;
            prefs.list_width = Some(width);
            if let Some(dirs) = dirs
            {
                Preferences::update_later(dirs, move |p| p.list_width = Some(width), |error| matrix_domain::qeprintln!("Gnobbi: list_width {:?}", error.kind()));
            }
        }
}

fn account_switch_effect(pick: Option<std::path::PathBuf>, active: &std::path::Path, narrow: bool) -> (Option<std::path::PathBuf>, bool) {
    (pick.filter(|path| path != active), narrow)
}

/// A public room's row: the name, and under it the join's spinner and one-line state. The state wraps on its own line, so a long name cannot squeeze it to nothing.
fn public_room_row(ui: &mut egui::Ui, selected: bool, name: String, join: Option<(bool, Option<&'static str>, bool)>) -> egui::Response {
    let r = ui.selectable_label(selected, name);
    if let Some((running, line, failed)) = join && (running || line.is_some()) {
        ui.horizontal(|ui| {
            if running { ui.spinner(); }
            if let Some(line) = line {
                ui.add(egui::Label::new(egui::RichText::new(line).color(if failed { ui.visuals().error_fg_color } else { ui.visuals().weak_text_color() })).wrap());
            }
        });
    }
    r
}

/// The «Account unavailable» column: never wider than the window (a phone is under 400 pt), symmetric margins, wrapping error.
/// Returns (retry, sign in again, sign out) clicks; `middle` draws the account switcher between Retry and Sign in again.
fn recovery_screen(ui: &mut egui::Ui, t: &DesignTokens, who: Option<(&str, Option<&str>)>, line: &str, middle: impl FnOnce(&mut egui::Ui, egui::Vec2)) -> (bool, bool, bool) {
    let (mut retry, mut again, mut out) = (false, false, false);
    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(rgb(t.timeline)).inner_margin(16.)).show(ui, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.set_max_width(ui.available_width().min(400.));
            ui.heading(i18n::t("Account unavailable"));
            if let Some((label, id)) = who {
                ui.label(label);
                if let Some(id) = id { ui.label(id); }
            }
            ui.add(egui::Label::new(RichText::new(line).color(rgb(t.error))).wrap());
            let size = egui::vec2(ui.available_width(), metrics::button() + 4.);
            retry = ui.add_sized(size, egui::Button::new(i18n::t("Retry"))).clicked();
            middle(ui, size);
            again = ui.add_enabled(who.is_some(), egui::Button::new(i18n::t("Sign in again")).min_size(size)).clicked();
            out = ui.add_sized(size, egui::Button::new(i18n::t("Sign out of this account"))).clicked();
        });
    });
    (retry, again, out)
}

/// Narrowest title the header keeps before its buttons give way.
const TITLE_MIN: f32 = 100.;

/// The chat header of room `scope` (None: `fallback` as title, no buttons), shared by the main window and a room's own window
/// (`window`: its «⋮» has no «Open in new window»). Info and Search toggle the two flags, which the caller owns (the main
/// window's are the session's, a window's its own); `buttons` false = title only.
#[allow(clippy::too_many_arguments)]
fn room_head(ui: &mut egui::Ui, t: &DesignTokens, mut s: Option<&mut session::Session>, scope: Option<&matrix_domain::RoomScope>, fallback: &str, buttons: bool, window: bool, single: bool, (info, search): (&mut bool, &mut bool)) {
    let room = s.as_deref().zip(scope).and_then(|(s, sc)| s.sidebar.rooms().iter().find(|r| r.scope == *sc).map(|r| (s, r)));
    let title = room.map(|(_, r)| r.name.clone());
    let badge = room.map(|(_, r)| (r.initials.clone(), r.color));
    let pic = room.map(|(s, r)| avatar::lookup(&s.avatars, r.info.avatar.as_deref()));
    // Offline replaces typing and presence: both are stale then.
    let (status, status_short) = room.zip(scope).map_or((None, None), |((s, _), sc)| match s.offline_line() {
        Some(line) => (Some(line.to_owned()), None),
        None => (s.header_status(sc), s.header_status_short(sc)),
    });
    let heading = Heading { badge: badge.as_ref().map(|(i, c)| (i.as_str(), *c)), pic: pic.as_ref(), title: title.as_deref().unwrap_or(fallback), status: status.as_deref(), status_short: status_short.as_deref() };
    let menu = room.is_some_and(|(_, r)| !r.info.pending());
    head(ui, &heading, t, |ui| {
        ui.add_space(if single { 4. } else { 12. });
        let (Some(s), Some(scope), true) = (s.as_deref_mut(), scope, buttons) else { return };
        // «Call»: a server that can, and no call running. A group also tells whether its power levels let us (not shown until
        // known). The bar lives in the main window only.
        // shortcut: a call of another account does not hide it; one call across accounts when someone needs it.
        #[cfg(feature = "calls")]
        let (direct, group) = if menu && !window && s.calls.model.capable && !s.calls.model.busy() {
            let info = s.sidebar.rooms().iter().find(|r| r.scope == *scope).map(|r| &r.info);
            let allowed = s.calls.model.rooms.get(scope.room_id.as_str()).map(|r| r.allowed);
            (info.is_some_and(session::direct_call), allowed.filter(|_| info.is_some_and(session::group_call)))
        } else {
            (false, None)
        };
        #[cfg(feature = "calls")]
        let call = direct || group.is_some();
        #[cfg(not(feature = "calls"))]
        let call = false;
        // Why a chat that looks like a chat of two has no «Call» (the server's side is logged by the call service).
        #[cfg(feature = "calls")]
        if menu && !window && let Some(r) = s.sidebar.rooms().iter().find(|r| r.scope == *scope) {
            static NOT_DIRECT: std::sync::Once = std::sync::Once::new();
            static NOT_TWO: std::sync::Once = std::sync::Once::new();
            match (r.info.dm_user_id.is_some(), r.info.joined_members) {
                (false, 2) => NOT_DIRECT.call_once(|| tracing::warn!("call button hidden, chat of two not marked direct")),
                (true, n) if n != 2 => NOT_TWO.call_once(|| tracing::warn!("call button hidden, direct chat with {n} joined members")),
                _ => {}
            }
        }
        // Buttons that would leave the title a few letters: «Search» and «Info» move into «⋮».
        // «Threads» stays in the bar (main window only): its badge must be seen.
        let buttons = 3. + f32::from(u8::from(call)) + f32::from(u8::from(!window));
        let narrow = menu && ui.available_width() - buttons * (metrics::button() + ui.spacing().item_spacing.x) < TITLE_MIN;
        list::header_menu(ui, s, scope, window, narrow, (&mut *info, &mut *search), t);
        if !narrow {
            if icons::button(ui, icons::Icon::Info, *info, i18n::t("Info")).clicked() {
                (*info, *search) = (!*info, false);
            }
            if icons::button(ui, icons::Icon::MagnifyingGlass, *search, i18n::t("Search in room")).clicked() {
                (*search, *info) = (!*search, false);
            }
        }
        if menu && !window && thread_list::head_button(ui, thread_list::unread(&s.threads), s.threads_open, t).clicked() {
            s.threads_open = !s.threads_open;
        }
        #[cfg(feature = "calls")]
        if match group {
            Some(allowed) => group_calls::head_button(ui, allowed, t),
            None => direct && calls::head_button(ui),
        } {
            s.call(Some(scope.room_id.as_str()));
            ui.ctx().request_repaint();
        }
    });
}

/// The people of the call of `room` as `group_calls` draws them, with their pictures asked for.
#[cfg(feature = "calls")]
fn call_people(ui: &mut egui::Ui, s: &session::Session, room: &str, own_device: bool, draw: impl FnOnce(&mut egui::Ui, &[group_calls::Person])) {
    let seats = s.calls.model.seats(room, own_device);
    members::publish_avatars(ui, seats.iter().map(|p| p.avatar.map(str::to_owned)));
    let shown: Vec<_> = seats.iter().map(|p| (matrix_desktop::initials(p.name), avatar::lookup(&s.avatars, p.avatar))).collect();
    let people: Vec<_> = seats
        .iter()
        .zip(&shown)
        .map(|(p, (initials, picture))| group_calls::Person { name: p.name, initials, color: matrix_desktop::AVATAR_FALLBACK, picture, speaking: p.speaking, muted: p.muted })
        .collect();
    draw(ui, &people);
}

/// What the header shows next to the buttons: avatar, title and the optional second line.
struct Heading<'a> {
    badge: Option<(&'a str, u32)>,
    pic: Option<&'a avatar::Avatar>,
    title: &'a str,
    status: Option<&'a str>,
    /// Used instead of `status` when that does not fit the width left.
    status_short: Option<&'a str>,
}

/// Avatar, then the buttons from the far side (`trailing`), then the text block, all on the avatar's centre line. Last, so the title gets
/// what the buttons leave and is cut with an ellipsis instead of running under them. Returns the avatar and the text block rectangles.
fn head(ui: &mut egui::Ui, h: &Heading, t: &DesignTokens, trailing: impl FnOnce(&mut egui::Ui)) -> (Option<egui::Rect>, egui::Rect) {
    let mut avatar_rect = None;
    if let Some((initials, color)) = h.badge {
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(32.), egui::Sense::hover());
        avatar::paint(ui, rect.center(), 32., rgb(color), h.pic.unwrap_or(&avatar::Avatar::Missing), initials, 13., rgb(t.avatar_text));
        ui.add_space(4.);
        avatar_rect = Some(rect);
    }
    let text = ui.with_layout(dir::row_rev(egui::Align::Center), |ui| {
        trailing(ui);
        ui.with_layout(dir::row(egui::Align::Center), |ui| {
            // egui puts a column at the top of the row, so it is centred by hand from the height it had the pass before.
            dir::v_center(ui, |ui| {
                let mut rect = ui.add(egui::Label::new(crate::list::clean_single_line(h.title)).truncate()).rect;
                if let Some(status) = h.status {
                    let line = |s: &str| egui::RichText::new(s.to_owned()).size(12.).color(rgb(t.secondary));
                    let width = |s: &str| egui::WidgetText::from(line(s)).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Body).size().x;
                    let status = h.status_short.filter(|_| width(status) > ui.available_width()).unwrap_or(status);
                    rect = rect.union(ui.add(egui::Label::new(line(status)).truncate()).rect);
                }
                rect
            })
        }).inner
    }).inner;
    (avatar_rect, text)
}

/// Test hook GNOBBI_EGUI_ROOM: the index of the room named exactly `wanted`; with no name, the first. Never another room.
fn hook_room<'a>(mut visible: impl Iterator<Item = (usize, &'a str)>, wanted: Option<&str>) -> Option<usize> {
    match wanted {
        Some(w) => visible.find(|&(_, n)| n == w).map(|(i, _)| i),
        None => visible.next().map(|(i, _)| i),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Own picture in the rail → the phrase under our name → a tap opens the account page on that field.
    #[test]
    fn account_menu_shows_the_phrase_and_a_tap_edits_it() {
        let base = std::env::temp_dir().join(format!("gnobbi-menu-phrase-{}", std::process::id()));
        let dirs = matrix_desktop::AppDirs { config: base.join("c"), data: base.join("d"), cache: base.join("k") };
        let mut session = Session::start(&dirs, base.join("root"), None).expect("session");
        session.presence_supported = true;
        let ctx = crate::icons::test_context();
        let mut state = rail::State::default();
        let mut frame = |session: &mut Session, state: &mut rail::State, events: Vec<egui::Event>| {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 900.));
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                rail_panel(ui, session, state, 0, (0, 0), &[], &[], ("Ann", "@a:x"), &matrix_desktop::DARK);
            });
            out.textures_delta.clear();
            out.shapes.iter().filter_map(|c| match &c.shape { egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.visual_bounding_rect().center())), _ => None }).collect::<Vec<_>>()
        };
        let click = |pos| [true, false].map(|pressed| vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]);
        for (status, shown) in [(None, matrix_desktop::i18n::t("Status phrase")), (Some("in ferie"), "in ferie")] {
            session.own_status = Some(status.map(str::to_owned));
            (state.accounts, state.edit_status) = (false, false);
            frame(&mut session, &mut state, vec![]);
            for events in click(egui::pos2(rail::WIDTH / 2., 34.)) {
                frame(&mut session, &mut state, events);
            }
            frame(&mut session, &mut state, vec![]);
            let painted = frame(&mut session, &mut state, vec![]);
            let at = painted.iter().find(|(text, _)| text.contains(shown)).unwrap_or_else(|| panic!("{shown}: {painted:?}")).1;
            for events in click(at) {
                frame(&mut session, &mut state, events);
            }
            assert!(state.accounts && state.edit_status, "{shown}: opens the account page on the field");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Windows taskbar icon: for every choice the 512 px asset is RGBA8 with transparent rounded corners (a white corner shows on the
    /// taskbar), and `app_icon` hands those pixels to egui untouched (no premultiplication, no opaque background).
    #[test]
    fn app_icon_keeps_the_source_alpha_and_transparent_corners() {
        for choice in matrix_desktop::IconChoice::ALL {
            let src = image::load_from_memory_with_format(choice.runtime_png(), image::ImageFormat::Png).unwrap();
            let src = src.as_rgba8().unwrap_or_else(|| panic!("{choice:?}: runtime PNG is not RGBA8 (no alpha channel)"));
            let icon = app_icon(choice).unwrap();
            let s = icon.width;
            assert_eq!((s, icon.height, icon.rgba.len() as u32), (512, 512, 512 * 512 * 4), "{choice:?} size");
            assert!(icon.rgba == src.as_raw().as_slice(), "{choice:?}: IconData differs from the source pixels");
            let alpha = |x: u32, y: u32| icon.rgba[((y * s + x) * 4 + 3) as usize];
            // the four corners and the diagonal outside the arc (the arc leaves ~0.29 * radius of diagonal clear)
            for k in 0..s / 25 {
                for (x, y) in [(k, k), (s - 1 - k, k), (k, s - 1 - k), (s - 1 - k, s - 1 - k)] {
                    assert_eq!(alpha(x, y), 0, "{choice:?}: pixel ({x},{y}) is not transparent");
                }
            }
            assert_eq!(alpha(s / 2, s / 2), 255, "{choice:?}: centre must stay opaque");
        }
    }

    #[test]
    fn hook_room_picks_only_the_exact_name() {
        let rooms = [(3, "Recipes"), (5, "Weekend trip")];
        assert_eq!(hook_room(rooms.into_iter(), Some("Design team")), None);
        assert_eq!(hook_room(rooms.into_iter(), Some("Weekend")), None);
        assert_eq!(hook_room(rooms.into_iter().chain([(7, "Design team")]), Some("Design team")), Some(7));
        assert_eq!(hook_room(rooms.into_iter(), None), Some(3));
    }

    /// The second line of a phone header (436 wide, back button and three icons) keeps the time of a last-seen line by shortening it; the wide one keeps the full text.
    #[test]
    fn header_second_line_keeps_the_time_on_a_phone() {
        let t = matrix_desktop::DARK;
        let texts = |width: f32| {
            fn walk(shape: &egui::epaint::Shape, into: &mut Vec<String>) {
                match shape {
                    egui::epaint::Shape::Text(t) => into.push(t.galley.text().to_owned()),
                    egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| walk(s, into)),
                    _ => {}
                }
            }
            let ctx = crate::icons::test_context();
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 700.));
            let mut texts = Vec::new();
            for _ in 0..3 {
                let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    egui::Panel::top("header").exact_size(t.header).show_separator_line(false).frame(bar(&t)).show(ui, |ui| {
                        ui.horizontal_centered(|ui| {
                            ui.add_space(4. + 110.); // what the touch size (44 pt buttons) and the larger text of a phone take from the line
                            icons::button(ui, icons::Icon::CaretLeft, false, "Back");
                            let h = Heading { badge: Some(("FE", 0x4a7fb5)), pic: None, title: "Federico", status: Some("ultimo accesso alle 12:14"), status_short: Some("alle 12:14") };
                            head(ui, &h, &t, |ui| {
                                for icon in [icons::Icon::DotsThreeVertical, icons::Icon::Info, icons::Icon::MagnifyingGlass] { icons::button(ui, icon, false, "x"); }
                            });
                        });
                    });
                });
                out.textures_delta.clear();
                texts.clear();
                out.shapes.iter().for_each(|c| walk(&c.shape, &mut texts));
            }
            texts
        };
        let (wide, phone) = (texts(1280.), texts(436.));
        assert!(wide.iter().any(|s| s == "ultimo accesso alle 12:14"), "{wide:?}");
        assert!(phone.iter().any(|s| s == "alle 12:14"), "{phone:?}");
        assert!(!phone.iter().any(|s| s.starts_with("ultimo")), "{phone:?}");
    }

    /// Avatar, text block and right-hand buttons of the chat header share one centre line, with one and two lines of text, wide and narrow.
    #[test]
    fn header_text_and_buttons_are_centred_on_the_avatar() {
        let t = matrix_desktop::DARK;
        for width in [1280., 436.] {
            for status in [None, Some("last seen 5 minutes ago")] {
                let ctx = crate::icons::test_context();
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 700.));
                let (mut avatar_rect, mut text, mut button) = (None, egui::Rect::NOTHING, egui::Rect::NOTHING);
                for _ in 0..4 { // the text column is centred from the height it had the pass before
                    let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
                    let mut out = ctx.run_ui(input, |ui| {
                        egui::Panel::top("header").exact_size(t.header).show_separator_line(false).frame(bar(&t)).show(ui, |ui| {
                            ui.horizontal_centered(|ui| {
                                let h = Heading { badge: Some(("FB", 0x4a7fb5)), pic: None, title: "The Fedibar ☕ - Chiacchiere OT", status, status_short: None };
                                (avatar_rect, text) = head(ui, &h, &t, |ui| { button = icons::button(ui, icons::Icon::Info, false, "Info").rect; });
                            });
                        });
                    });
                    out.textures_delta.clear();
                }
                let centre = avatar_rect.unwrap().center().y;
                assert!((text.center().y - centre).abs() <= 1., "text {} vs avatar {centre} ({width}, {status:?})", text.center().y);
                assert!((button.center().y - centre).abs() <= 1., "button {} vs avatar {centre} ({width}, {status:?})", button.center().y);
            }
        }
    }

    /// The edge swipe with the poll-results page open closes the page and leaves the chat where it is (no list behind it).
    #[test]
    fn edge_swipe_closes_the_poll_votes_page_and_goes_no_further() {
        use matrix_domain::{AccountId, EventId, RoomId, RoomScope};
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("gnobbi-votes-swipe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut session = Session::start(&dirs, dir.join("root"), None).expect("session");
        let _ = std::fs::remove_dir_all(&dir);
        session.draft_scope = Some(RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!a:t.invalid") });
        session.open_poll_votes(EventId::new("$poll"));
        assert!(session.poll_votes.is_some());
        let mut app = App::new(None, dir.join("root"), None, None, false);
        app.session = Some(session);
        let ctx = crate::icons::test_context();
        let button = |x: f32, pressed| egui::Event::PointerButton { pos: egui::pos2(x, 300.), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let moved = |x: f32| egui::Event::PointerMoved(egui::pos2(x, 300.));
        let mut last = None;
        for events in [vec![moved(5.), button(5., true)], vec![moved(105.)], vec![moved(205.)], vec![button(205., false)]] {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 800.))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| last = app.back_swipe(ui, true));
            out.textures_delta.clear();
        }
        assert_eq!(last, None, "the swipe stops at the page");
        assert!(app.session.as_ref().unwrap().poll_votes.is_none(), "page closed");
        assert!(!app.list_open, "the chat list did not open behind it");
    }

    /// Esc while the poll-results page still waits for the voters backs out of it.
    #[test]
    fn escape_backs_out_of_poll_votes_before_the_answer() {
        use matrix_domain::{AccountId, EventId, RoomId, RoomScope};
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("gnobbi-votes-esc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut session = Session::start(&dirs, dir.join("root"), None).expect("session");
        let _ = std::fs::remove_dir_all(&dir);
        session.draft_scope = Some(RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!a:t.invalid") });
        session.open_poll_votes(EventId::new("$poll"));
        let mut app = App::new(None, dir.join("root"), None, None, false);
        app.session = Some(session);
        let ctx = crate::icons::test_context();
        let esc = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 800.))), events: vec![esc], ..Default::default() };
        let t = app.tokens;
        let mut out = ctx.run_ui(input, |ui| app.overlays(ui, &t));
        out.textures_delta.clear();
        assert!(app.session.as_ref().unwrap().poll_votes.is_none(), "page closed");
    }

    /// A session with one open group, its call service idle.
    #[cfg(feature = "calls")]
    fn group_session(name: &str) -> (Session, std::path::PathBuf) {
        use matrix_domain::{AccountId, RoomId, RoomScope};
        use matrix_engine::{RoomInfo, RoomListDiff, RoomSummary};
        let dir = std::env::temp_dir().join(format!("gnobbi-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut session = Session::start(&dirs, dir.join("root"), None).expect("session");
        session.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
        let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!g:t.invalid") };
        session.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope.clone(), name: "Family".into(), unread: 0, info: RoomInfo { joined_members: 3, preview: Some("x".into()), ..Default::default() } })));
        session.rest_in(&scope, 1);
        session.calls.model.capable = true;
        (session, dir)
    }

    /// «Receive calls» reaches the account on screen and the ones that are not.
    #[cfg(feature = "calls")]
    #[test]
    fn the_call_settings_reach_every_account() {
        use eframe::App as _;
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (session, dir) = group_session("call-filter");
        let (parked, other) = group_session("call-filter-parked");
        let mut app = App::new(None, dir.join("root"), None, None, false);
        app.session = Some(session);
        app.parked.push(Parked { root: dir.join("other"), session: parked, recorded: true });
        app.prefs.receive_calls = false;
        let ctx = crate::icons::test_context();
        let mut frame = eframe::Frame::_new_kittest();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| { app.logic(ui.ctx(), &mut frame); app.ui(ui, &mut frame); });
        out.textures_delta.clear();
        let want = matrix_desktop::call_state::CallFilter { receive: false };
        assert_eq!(app.session.as_ref().unwrap().calls.model.filter, want);
        assert_eq!(app.parked[0].session.calls.model.filter, want);
        drop(app);
        for dir in [dir, other] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// The open group is watched for its call, and «Join» enters it.
    #[cfg(feature = "calls")]
    #[test]
    fn join_in_the_open_group_starts_the_call() {
        use eframe::App as _;
        use matrix_desktop::call_state::{Participant, Update};
        fn find(shape: &egui::epaint::Shape, text: &str) -> Option<egui::Pos2> {
            match shape {
                egui::epaint::Shape::Text(t) => (t.galley.text() == text).then(|| t.pos + t.galley.size() / 2.),
                egui::epaint::Shape::Vec(v) => v.iter().find_map(|s| find(s, text)),
                _ => None,
            }
        }
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (session, dir) = group_session("call-join");
        let mut app = App::new(None, dir.join("root"), None, None, false);
        app.session = Some(session);
        let ctx = crate::icons::test_context();
        let mut frame = eframe::Frame::_new_kittest();
        let mut pass = |app: &mut App, events| {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 800.));
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| { app.logic(ui.ctx(), &mut frame); app.ui(ui, &mut frame); });
            out.textures_delta.clear();
            out.shapes.iter().find_map(|c| find(&c.shape, i18n::t("Join call")))
        };
        for _ in 0..3 {
            pass(&mut app, vec![]);
        }
        let them = Participant { user_id: "@a:t.invalid".into(), name: "Anna".into(), avatar: None, identity: "a".into(), own: false };
        // Dropped unless the room was asked for.
        let s = app.session.as_mut().unwrap();
        s.calls.model.update(Update::Room { room: "!g:t.invalid".into(), allowed: true, people: vec![them] }, std::time::Instant::now());
        pass(&mut app, vec![]);
        let at = pass(&mut app, vec![]).expect("the «Join» bar");
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![]] {
            pass(&mut app, events);
        }
        assert!(app.session.as_ref().unwrap().calls.model.call.as_ref().is_some_and(|c| c.room == "!g:t.invalid"));
        drop(app);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(feature = "calls")]
    #[test]
    fn escape_on_a_parked_accounts_full_screen_call_leaves_the_shown_account_as_it_was() {
        use eframe::App as _;
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (session, dir) = group_session("call-full-own");
        let (parked, other) = group_session("call-full-parked");
        let mut app = App::new(None, dir.join("root"), None, None, false);
        app.session = Some(session);
        app.parked.push(Parked { root: other.join("other"), session: parked, recorded: true });
        let ctx = crate::icons::test_context();
        let mut frame = eframe::Frame::_new_kittest();
        let mut pass = |app: &mut App, events| {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 800.));
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| { app.logic(ui.ctx(), &mut frame); app.ui(ui, &mut frame); });
            out.textures_delta.clear();
        };
        pass(&mut app, vec![]);
        app.parked[0].session.call(Some("!g:t.invalid"));
        app.parked[0].session.call_video.test_picture(&ctx);
        app.session.as_mut().unwrap().info_open = true;
        for _ in 0..3 {
            pass(&mut app, vec![]);
        }
        let at = ctx.read_response(egui::Id::new("call-video-full")).expect("the full screen button").rect.center();
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![], vec![]] {
            pass(&mut app, events);
        }
        assert!(app.parked[0].session.call_video.is_full_screen());
        pass(&mut app, vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
        assert!(!app.parked[0].session.call_video.is_full_screen());
        assert!(app.session.as_ref().unwrap().info_open, "Esc only left the full screen");
        drop(app);
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(other);
    }

    #[cfg(feature = "calls")]
    #[test]
    fn a_call_in_full_screen_is_alone_on_the_window_and_leaves_the_app_as_it_was() {
        use eframe::App as _;
        use matrix_desktop::call_state::Press;
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (session, dir) = group_session("call-full");
        let mut app = App::new(None, dir.join("root"), None, None, false);
        app.session = Some(session);
        let ctx = crate::icons::test_context();
        let mut frame = eframe::Frame::_new_kittest();
        let mut pass = |app: &mut App, events| {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 800.));
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| { app.logic(ui.ctx(), &mut frame); app.ui(ui, &mut frame); });
            out.textures_delta.clear();
        };
        let key = |key| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        pass(&mut app, vec![]);
        app.session.as_mut().unwrap().call(Some("!g:t.invalid"));
        app.session.as_mut().unwrap().call_video.test_picture(&ctx);
        for _ in 0..3 {
            pass(&mut app, vec![]);
        }
        app.session.as_mut().unwrap().info_open = true;
        let click = |pass: &mut dyn FnMut(&mut App, Vec<egui::Event>), app: &mut App| {
            for _ in 0..2 {
                pass(app, vec![]);
            }
            let at = ctx.read_response(egui::Id::new("call-video-full")).expect("the full screen button").rect.center();
            let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![], vec![]] {
                pass(app, events);
            }
        };
        click(&mut pass, &mut app);
        assert!(app.session.as_ref().unwrap().call_video.is_full_screen());
        let video = ctx.read_response(egui::Id::new("call-video-remote")).unwrap().rect;
        assert!(video.height() > 650. && video.width() > 900., "no list beside it, no chat under it: {video:?}");
        pass(&mut app, vec![key(egui::Key::Escape)]);
        let s = app.session.as_ref().unwrap();
        assert!(!s.call_video.is_full_screen() && s.info_open && s.calls.model.call.is_some(), "Esc only left the full screen");
        click(&mut pass, &mut app);
        assert!(app.session.as_ref().unwrap().call_video.is_full_screen());
        // A copied recovery key is still wiped while the call has the window.
        crate::secret_clip::test_arm();
        pass(&mut app, vec![]);
        assert!(!crate::secret_clip::test_armed(), "the clipboard wipe stopped in full screen");
        app.session.as_mut().unwrap().calls.press(Press::End);
        pass(&mut app, vec![]);
        let s = app.session.as_ref().unwrap();
        assert!(s.calls.model.call.is_none() && !s.call_video.is_full_screen() && s.info_open);
        drop(app);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The app at rest, as a user sees it (room list with two rooms, one open with its messages loaded, no input, nothing animated), must not keep
    /// redrawing: the repaint the app asks for is followed on a virtual clock, like the window loop does, and counted per second.
    #[test]
    fn idle_app_does_not_repaint_continuously() {
        use eframe::App as _;
        use matrix_domain::{AccountId, RoomId, RoomScope};
        use matrix_engine::{RoomInfo, RoomListDiff, RoomSummary};
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()); // the suspend test stops every worker and sets the process-wide flags
        let dir = std::env::temp_dir().join(format!("gnobbi-idle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut session = Session::start(&dirs, dir.join("root"), None).expect("session");
        let _ = std::fs::remove_dir_all(&dir);
        session.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
        let scope = |id: &str| RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(id) };
        for (id, name) in [("!a:t.invalid", "Recipes"), ("!b:t.invalid", "Weekend trip")] {
            session.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope(id), name: name.into(), unread: 0, info: RoomInfo { joined_members: 2, preview: Some("x".into()), ..Default::default() } })));
        }
        session.rest_in(&scope("!a:t.invalid"), 5);
        let mut app = App::new(None, dir.join("root"), None, None, false);
        app.session = Some(session);
        let ctx = crate::icons::test_context();
        let mut frame = eframe::Frame::_new_kittest();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 800.));
        // Runs the passes the app asks for between `from` and `to` (virtual seconds); returns how many and the texts of the last one.
        let mut run = |from: f64, to: f64| {
            fn walk(shape: &egui::epaint::Shape, into: &mut Vec<String>) {
                match shape {
                    egui::epaint::Shape::Text(t) => into.push(t.galley.text().to_owned()),
                    egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| walk(s, into)),
                    _ => {}
                }
            }
            let (mut t, mut passes, mut texts) = (from, 0, Vec::new());
            while t < to {
                let input = egui::RawInput { screen_rect: Some(screen), time: Some(t), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| { app.logic(ui.ctx(), &mut frame); app.ui(ui, &mut frame); });
                out.textures_delta.clear();
                passes += 1;
                texts.clear();
                out.shapes.iter().for_each(|c| walk(&c.shape, &mut texts));
                let wait = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
                t += wait.as_secs_f64().min(to).max(0.001);
            }
            (passes, texts)
        };
        run(0., 10.); // settling: first layout, fonts, short animations
        let (passes, texts) = run(10., 30.);
        let on_screen = |what: &str| texts.iter().any(|t| t.contains(what));
        for shown in ["Recipes", "Weekend trip", "Write a message"] { assert!(on_screen(shown), "«{shown}» is not on screen: {texts:?}"); }
        for gone in ["Loading messages…", "Account unavailable"] { assert!(!on_screen(gone), "«{gone}» is on screen: {texts:?}"); }
        assert!(passes <= 2 * 20, "{passes} passes in 20 s without input: the app repaints while idle");
    }

    /// The list moved by the reader reaches the video players, which then hold still.
    #[test]
    fn a_wheel_turn_over_the_chat_holds_the_videos_still() {
        use eframe::App as _;
        use matrix_domain::{AccountId, RoomId, RoomScope};
        use matrix_engine::{RoomInfo, RoomListDiff, RoomSummary};
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("gnobbi-wheel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut session = Session::start(&dirs, dir.join("root"), None).expect("session");
        let _ = std::fs::remove_dir_all(&dir);
        session.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
        let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!a:t.invalid") };
        session.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope.clone(), name: "Recipes".into(), unread: 0, info: RoomInfo { joined_members: 2, ..Default::default() } })));
        session.rest_in(&scope, 300);
        let mut app = App::new(None, dir.join("root"), None, None, false);
        app.session = Some(session);
        let ctx = crate::icons::test_context();
        let mut frame = eframe::Frame::_new_kittest();
        let mut time = 0.;
        let mut pass = |app: &mut App, events: Vec<egui::Event>| {
            time += 0.05;
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 800.))), time: Some(time), events, ..Default::default() };
            ctx.run_ui(input, |ui| { app.logic(ui.ctx(), &mut frame); app.ui(ui, &mut frame); }).textures_delta.clear();
        };
        for _ in 0..40 { pass(&mut app, vec![]); }
        assert!(!app.session.as_ref().unwrap().video_held(), "at rest");
        pass(&mut app, vec![egui::Event::PointerMoved(egui::pos2(800., 400.))]);
        pass(&mut app, vec![egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0., 240.), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: Default::default() }]);
        for _ in 0..3 { pass(&mut app, vec![]); }
        assert!(app.session.as_ref().unwrap().video_held(), "the wheel moved the chat");
    }

    /// A tap on a pin far back: the wait is on screen while its own view is opened, and a message that is not there
    /// ends in the one-line error. (What is asked, and once, is tested with the session.)
    #[test]
    fn a_jump_out_of_memory_shows_the_wait_and_reports_a_miss() {
        use eframe::App as _;
        use matrix_domain::{AccountId, RoomId, RoomScope};
        use matrix_engine::{RoomInfo, RoomListDiff, RoomSummary};
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("gnobbi-jump-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut session = Session::start(&dirs, dir.join("root"), None).expect("session");
        let _ = std::fs::remove_dir_all(&dir);
        session.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
        let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!a:t.invalid") };
        session.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope.clone(), name: "Recipes".into(), unread: 0, info: RoomInfo { joined_members: 2, ..Default::default() } })));
        session.rest_in(&scope, 300);
        session.draft_scope = Some(scope.clone());
        let (_requests, _results) = session.capture_history();
        let mut app = App::new(None, dir.join("root"), None, None, false);
        app.session = Some(session);
        let ctx = crate::icons::test_context();
        let mut frame = eframe::Frame::_new_kittest();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 800.));
        let mut clock = 0.;
        let mut texts = |app: &mut App| {
            fn walk(shape: &egui::epaint::Shape, into: &mut Vec<String>) {
                match shape {
                    egui::epaint::Shape::Text(t) => into.push(t.galley.text().to_owned()),
                    egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| walk(s, into)),
                    _ => {}
                }
            }
            let mut v = Vec::new();
            for _ in 0..4 {
                clock += 0.5;
                let input = egui::RawInput { screen_rect: Some(screen), time: Some(clock), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| { app.logic(ui.ctx(), &mut frame); app.ui(ui, &mut frame); });
                out.textures_delta.clear();
                v.clear();
                out.shapes.iter().for_each(|c| walk(&c.shape, &mut v));
            }
            v
        };
        texts(&mut app);
        texts(&mut app);
        app.session.as_mut().unwrap().jump_to("$pinned-old");
        let shown = texts(&mut app);
        assert!(shown.iter().any(|t| t == i18n::t("Loading messages…")), "no sign of the wait: {shown:?}");
        app.session.as_mut().unwrap().answer_event(Err(matrix_engine::date_jump::DateError::NoMessage));
        let shown = texts(&mut app);
        assert!(shown.iter().any(|t| t == i18n::t("Message not available")), "the miss is silent: {shown:?}");
    }

    /// A tapped user link opens the DM with that user when there is one, else their card.
    #[test]
    fn a_user_link_opens_the_dm_else_the_card() {
        use eframe::App as _;
        use matrix_domain::{AccountId, RoomId, RoomScope};
        use matrix_engine::{RoomInfo, RoomListDiff, RoomSummary};
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let ghost = "@wa_lid-1:t.invalid";
        for (dm, link) in [(true, "https://matrix.to/#/@wa_lid-1:t.invalid"), (false, "https://matrix.to/#/@wa_lid-1:t.invalid")] {
            let dir = std::env::temp_dir().join(format!("gnobbi-user-link-{dm}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
            let mut session = Session::start(&dirs, dir.join("root"), None).expect("session");
            let _ = std::fs::remove_dir_all(&dir);
            session.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
            session.account = Some(AccountId::new(1));
            let scope = |id: &str| RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(id) };
            // With a DM there are also an older one and a newer replaced one: the newest live DM wins.
            let peer = || dm.then(|| ghost.to_owned());
            for (id, peer, ts, tombstoned) in [("!bot:t.invalid", None, 9, false), ("!old:t.invalid", peer(), 1, false), ("!dm:t.invalid", peer(), 2, false), ("!dead:t.invalid", peer(), 3, true)] {
                session.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope(id), name: id.into(), unread: 0, info: RoomInfo { joined_members: 2, dm_user_id: peer, last_event_ts: Some(ts), tombstoned, ..Default::default() } })));
            }
            assert!(session.open_room(&scope("!bot:t.invalid")));
            let mut app = App::new(None, dir.join("root"), None, None, false);
            app.session = Some(session);
            app.pending_web = matrix_desktop::SafeWebUrl::parse(link);
            let ctx = crate::icons::test_context();
            let mut frame = eframe::Frame::_new_kittest();
            for _ in 0..3 {
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 800.));
                let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| app.ui(ui, &mut frame));
                out.textures_delta.clear();
            }
            assert!(app.pending_web.is_none(), "no browser question");
            let s = app.session.as_ref().unwrap();
            let shown = s.sidebar.selected().map(|r| r.scope.room_id.as_str().to_owned());
            let card = s.profile.as_ref().map(|(id, _)| id.as_str());
            if dm {
                assert_eq!((shown.as_deref(), card), (Some("!dm:t.invalid"), None));
            } else {
                assert_eq!((shown.as_deref(), card), (Some("!bot:t.invalid"), Some(ghost)));
                assert!(s.card_open());
            }
        }
    }

    /// A user link given at launch waits for the first room list: the DM may be in it.
    #[test]
    fn a_user_link_waits_for_the_first_room_list() {
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("gnobbi-user-wait-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut session = Session::start(&dirs, dir.join("root"), None).expect("session");
        let _ = std::fs::remove_dir_all(&dir);
        session.sidebar = matrix_desktop::Sidebar::connected(matrix_domain::AccountId::new(1));
        session.account = Some(matrix_domain::AccountId::new(1));
        session.sync = None;
        let mut app = App::new(None, dir.join("root"), None, None, false);
        app.session = Some(session);
        app.pending_link = Some((matrix_domain::MatrixLink::User { user_id: "@a:t.invalid".into() }, std::time::Instant::now()));
        app.open_pending_link();
        assert!(app.pending_link.is_some());
        assert!(app.session.as_ref().unwrap().profile.is_none());
    }

    /// Link not found after 60 s, account shown with no list yet and no room open: the line is painted in that very frame (not left for the next room), and goes after 6 s.
    #[test]
    fn link_timed_out_line_is_painted_without_an_open_room() {
        use eframe::App as _;
        use matrix_domain::AccountId;
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("gnobbi-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut session = Session::start(&dirs, dir.join("root"), None).expect("session");
        let _ = std::fs::remove_dir_all(&dir);
        session.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
        session.account = Some(AccountId::new(1));
        let mut app = App::new(None, dir.join("root"), None, None, false);
        app.session = Some(session);
        let old = std::time::Instant::now() - std::time::Duration::from_secs(61);
        app.pending_link = Some((matrix_domain::MatrixLink::Room { target: "#gone:t.invalid".into(), via: vec![], event: None }, old));
        let ctx = crate::icons::test_context();
        let mut frame = eframe::Frame::_new_kittest();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 800.));
        let mut texts = |app: &mut App| {
            fn walk(shape: &egui::epaint::Shape, into: &mut Vec<String>) {
                match shape {
                    egui::epaint::Shape::Text(t) => into.push(t.galley.text().to_owned()),
                    egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| walk(s, into)),
                    _ => {}
                }
            }
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| { if let Some(s) = &mut app.session { s.sync = None; } app.open_pending_link(); app.ui(ui, &mut frame); }); // sync None: a failed test session would count as loaded
            out.textures_delta.clear();
            let mut v = Vec::new();
            out.shapes.iter().for_each(|c| walk(&c.shape, &mut v));
            v
        };
        let shown = texts(&mut app);
        assert!(app.session.as_ref().is_some_and(|s| s.new_open && s.messages.is_none()));
        assert!(shown.iter().any(|t| t == i18n::t("Link timed out")), "line missing: {shown:?}");
        app.link_notice = Some(std::time::Instant::now() - std::time::Duration::from_secs(7));
        let later = texts(&mut app);
        assert!(!later.iter().any(|t| t == i18n::t("Link timed out")), "line stays: {later:?}");
    }

    /// One column: the tap on a member in the info panel opens the card in that same frame, where the panel already takes the whole width.
    #[test]
    fn a_member_tapped_in_the_info_panel_opens_the_card_at_phone_width() {
        use matrix_domain::{role::MemberRole, AccountId, RoomId, RoomScope};
        use matrix_engine::{operations::Member, RoomInfo, RoomListDiff, RoomSummary};
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("gnobbi-member-tap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut session = Session::start(&dirs, dir.join("root"), None).expect("session");
        let _ = std::fs::remove_dir_all(&dir);
        session.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
        session.account = Some(AccountId::new(1));
        let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!dm:x") };
        session.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope.clone(), name: "Dm".into(), unread: 0, info: RoomInfo { joined_members: 2, ..Default::default() } })));
        assert!(session.sidebar.select(&scope));
        let bob = Member { user_id: "@bob:x".into(), name: "Luca Bianchi".into(), avatar: None, role: MemberRole::Member };
        session.members = Some(members::MemberList::new(scope, vec![bob], "@alice:x", &Default::default(), Default::default()));
        let mut app = App::new(None, dir.join("root"), None, None, false);
        app.session = Some(session);
        mobile::FORCE_TOUCH.set(true);
        let ctx = crate::icons::test_context();
        let t = app.tokens.clone();
        let mut clock = 0.;
        let mut paint = |app: &mut App, events: Vec<egui::Event>| {
            clock += 0.05; // past the slide between list and chat, where a shield takes the taps
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 900.))), time: Some(clock), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.shell(ui, &t));
            out.textures_delta.clear();
            out.shapes.iter().filter_map(|c| match &c.shape { egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.visual_bounding_rect().center())), _ => None }).collect::<Vec<_>>()
        };
        paint(&mut app, vec![]); // one column starts on the list
        app.list_open = false;
        app.session.as_mut().unwrap().info_open = true;
        for _ in 0..8 { std::thread::sleep(std::time::Duration::from_millis(80)); paint(&mut app, vec![]); }
        let shown = paint(&mut app, vec![]);
        let at = shown.iter().find(|(t, _)| t == "Luca Bianchi").unwrap_or_else(|| panic!("no member row: {shown:?}")).1;
        let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        paint(&mut app, vec![egui::Event::PointerMoved(at), press(true)]);
        paint(&mut app, vec![press(false)]);
        let shown = paint(&mut app, vec![]);
        mobile::FORCE_TOUCH.set(false);
        assert!(app.session.as_ref().unwrap().card_open(), "the tap opens the card");
        assert!(shown.iter().any(|(t, _)| t == "@bob:x"), "card on screen: {shown:?}");
    }

    /// Esc closes only what is on top: with the viewer or a menu of the chat list open, the info panel behind stays.
    #[test]
    fn escape_on_viewer_or_menu_keeps_the_info_panel() {
        use eframe::App as _;
        use matrix_domain::{AccountId, EventId};
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("gnobbi-info-esc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut session = Session::start(&dirs, dir.join("root"), None).expect("session");
        let _ = std::fs::remove_dir_all(&dir);
        session.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
        session.account = Some(AccountId::new(1));
        let mut app = App::new(None, dir.join("root"), None, None, false);
        app.session = Some(session);
        let ctx = crate::icons::test_context();
        let mut frame = eframe::Frame::_new_kittest();
        let mut esc = |app: &mut App, menu: bool| {
            let key = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 800.))), events: vec![key], ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                if menu { egui::Popup::open_id(ui.ctx(), egui::Id::new("room-menu")); }
                app.ui(ui, &mut frame);
            });
            out.textures_delta.clear();
            app.session.as_ref().unwrap().info_open
        };
        app.session.as_mut().unwrap().info_open = true;
        app.session.as_mut().unwrap().viewer = Some(viewer::Viewer::new(EventId::new("$photo"), false, "a.png".into()));
        let mut quiet = ctx.run_ui(egui::RawInput::default(), |ui| app.ui(ui, &mut eframe::Frame::_new_kittest()));
        quiet.textures_delta.clear();
        assert_eq!(app.viewer_bars, Some(ctx.global_style().visuals.panel_fill), "open viewer: the system bars take its colour");
        assert!(esc(&mut app, false), "viewer on top: the panel stays");
        app.session.as_mut().unwrap().viewer = None;
        assert!(esc(&mut app, true), "menu on top: the panel stays");
        assert_eq!(app.viewer_bars, None, "closed viewer: the usual bars are back");
        egui::Popup::close_all(&ctx);
        choice_sheet::pretend_open(&ctx);
        assert!(esc(&mut app, false), "a sheet on top: the panel stays");
        let _ = ctx.run_ui(egui::RawInput::default(), |_| {});
        assert!(!esc(&mut app, false), "nothing on top: Esc closes the panel");
    }

    /// The viewer keeps the screen on; every way out (closed, dropped by the session, signed out) gives it back.
    #[test]
    fn the_screen_stays_on_only_while_the_viewer_is_open() {
        use eframe::App as _;
        use matrix_domain::{AccountId, EventId};
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("gnobbi-awake-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut session = Session::start(&dirs, dir.join("root"), None).expect("session");
        let _ = std::fs::remove_dir_all(&dir);
        session.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
        session.account = Some(AccountId::new(1));
        let mut app = App::new(None, dir.join("root"), None, None, false);
        app.session = Some(session);
        let ctx = crate::icons::test_context();
        let mut frame = eframe::Frame::_new_kittest();
        let mut paint = |app: &mut App| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 900.))), ..Default::default() };
            ctx.run_ui(input, |ui| app.ui(ui, &mut frame)).textures_delta.clear();
            screen_awake::is_on()
        };
        let open = |app: &mut App| app.session.as_mut().unwrap().viewer = Some(viewer::Viewer::new(EventId::new("$photo"), false, "a.png".into()));
        assert!(!paint(&mut app), "nothing open");
        open(&mut app);
        assert!(paint(&mut app), "viewer open");
        app.session.as_mut().unwrap().close_viewer();
        assert!(!paint(&mut app), "closed by X, gesture or back");
        open(&mut app);
        assert!(paint(&mut app));
        app.session.as_mut().unwrap().viewer = None;
        assert!(!paint(&mut app), "dropped by the session");
        open(&mut app);
        assert!(paint(&mut app));
        app.session = None;
        assert!(!paint(&mut app), "signed out");
    }

    /// Rectangles (text, buttons, frames) the «Account unavailable» screen paints at `width`, except the full-window background.
    fn recovery_rects(width: f32, who: Option<(&str, Option<&str>)>, line: &str) -> Vec<egui::Rect> {
        let ctx = crate::icons::test_context();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 700.));
        let mut rects = Vec::new();
        for _ in 0..3 { // a few passes: egui sizes text and areas from the previous pass
            let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| { recovery_screen(ui, &matrix_desktop::DARK, who, line, |_, _| {}); });
            out.textures_delta.clear();
            rects = out.shapes.iter().map(|s| s.shape.visual_bounding_rect()).filter(|r| r.is_positive() && r.width() < width).collect();
        }
        rects
    }

    /// Public-room row with a 98-character name and a failed join: the state keeps a readable width (at most two lines) and nothing crosses the right edge.
    #[test]
    fn public_room_row_keeps_its_state_readable_after_a_long_name() {
        let ctx = crate::icons::test_context();
        for width in [291., 436.] {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 700.));
            let mut rects = Vec::new();
            for _ in 0..3 {
                let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| { public_room_row(ui, false, "n".repeat(98), Some((false, Some("Could not join this room"), true))); });
                out.textures_delta.clear();
                rects = out.shapes.iter().map(|s| s.shape.visual_bounding_rect()).filter(|r| r.is_positive()).collect();
            }
            let right = rects.iter().fold(f32::MIN, |r, x| r.max(x.max.x));
            let tall = rects.iter().map(|r| r.height()).fold(0., f32::max);
            assert!(right <= width + 1., "{width}: something reaches x={right}");
            assert!(tall <= 2. * 20. + 8., "{width}: a shape is {tall} pt tall");
        }
    }

    const LONG_ERROR: &str = "Impossibile aprire questo account perche il profilo locale non e disponibile su questo telefono e il portachiavi ha rifiutato la richiesta, riprova piu tardi o accedi di nuovo con la tua password";

    /// Phone widths: nothing the screen paints crosses the right edge, and the left and right margins are the same.
    #[test]
    fn account_unavailable_stays_inside_a_phone_with_a_long_error() {
        for width in [320., 436.] {
            for line in [LONG_ERROR, &"x".repeat(200), "/private/var/mobile/Containers/Data/Application/0000-1111-2222-3333/Library/Application Support/Gnobbi/profile"] {
                let rects = recovery_rects(width, Some(("Account di prova con un nome molto molto lungo", Some("@un.utente.con.un.id.lunghissimo:server.example.org"))), line);
                assert!(rects.len() > 6, "{width}: only {} shapes", rects.len());
                let (left, right) = rects.iter().fold((f32::MAX, f32::MIN), |(l, r), x| (l.min(x.min.x), r.max(x.max.x)));
                assert!(right <= width - 16. + 1., "{width}: something reaches x={right} (limit {})", width - 16.);
                assert!(left >= 16. - 1., "{width}: something starts at x={left}");
                // Above 432 the 400 pt cap leaves the extra room on the right (436: 16 left, 20 right).
                assert!(width > 432. || (left - (width - right)).abs() <= 1., "{width}: margins {left} left, {} right", width - right);
            }
        }
    }

    /// Wider windows: the column keeps its 400 pt maximum and stays inside the window.
    #[test]
    fn account_unavailable_is_capped_at_400_on_a_wide_window() {
        let rects = recovery_rects(600., None, LONG_ERROR);
        let right = rects.iter().fold(f32::MIN, |r, x| r.max(x.max.x));
        assert!((right - 416.).abs() <= 0.5, "right edge at {right}, expected 16 + 400");
    }

    /// Narrower than any phone (a stretched-out Mac window): still no crossing the edge.
    #[test]
    fn account_unavailable_fits_a_very_narrow_window() {
        let rects = recovery_rects(240., None, LONG_ERROR);
        let right = rects.iter().fold(f32::MIN, |r, x| r.max(x.max.x));
        assert!(right <= 240. - 16. + 1., "right edge at {right}");
    }

    #[test]
    fn keep_in_view_moves_only_when_the_field_leaves_the_view() {
        assert_eq!(keep_in_view(0., 100., 150., 200.), 0.); // inside: untouched
        assert_eq!(keep_in_view(0., 300., 350., 200.), 150.); // below the keyboard-shrunk view: field bottom on the view bottom
        assert_eq!(keep_in_view(250., 100., 150., 200.), 100.); // above
        assert_eq!(keep_in_view(0., 40., 300., 200.), 40.); // taller than the view: show its top
    }

    #[test]
    fn signin_back_only_with_a_way_to_go() {
        assert_eq!(signin_back(false, true, false), Some(SigninBack::Previous));
        assert_eq!(signin_back(false, false, false), None); // first run / signed out of all
        assert_eq!(signin_back(false, true, true), None); // already signed in: recovery step has its own skip
        assert_eq!(signin_back(true, true, false), Some(SigninBack::Recovery));
        assert_eq!(signin_back(true, false, false), Some(SigninBack::Recovery));
    }

    #[test]
    fn cancelling_add_restores_the_previous_account_and_removes_only_the_new_profile() {
        let root = std::env::temp_dir().join(format!("gnobbi-cancel-add-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dirs = AppDirs { config: root.join("c"), data: root.join("d"), cache: root.join("k") };
        let (old, new) = (dirs.data.join("accounts/1"), dirs.data.join("accounts/2"));
        for d in [&old, &new] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("file"), "x").unwrap();
        }
        // The new profile is on screen, the old one parked (as `open_account` leaves them).
        let (mut current, mut at, mut recorded) = (Some("new"), new.clone(), false);
        let mut parked = vec![Parked { root: old.clone(), session: "old", recorded: true }];
        assert!(cancel_add(&mut current, &mut at, &mut recorded, &mut parked, &root.join("gone")).is_none());
        let (gone, gone_root) = cancel_add(&mut current, &mut at, &mut recorded, &mut parked, &old).unwrap();
        assert_eq!((current, gone, &at, recorded, parked.len()), (Some("old"), "new", &old, true, 0));
        discard_new_profile(&dirs, &gone_root);
        assert!(!new.exists() && old.join("file").exists());
        discard_new_profile(&dirs, &root); // outside accounts/: untouched
        assert!(root.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn account_recovery_fallback_waits_for_open_and_stops_at_first_success() {
        let mut pending = Some(std::collections::VecDeque::from(["/data/a".into(), "/data/c".into()]));
        assert_eq!(startup_step(&mut pending, false, false), StartupAction::Wait);
        assert_eq!(pending.as_ref().unwrap().len(), 2);
        assert_eq!(startup_step(&mut pending, false, true), StartupAction::Open("/data/a".into()));
        assert_eq!(startup_step(&mut pending, false, false), StartupAction::Wait);
        assert_eq!(startup_step(&mut pending, true, false), StartupAction::Ready);
        assert!(pending.is_none());
    }

    #[test]
    fn account_recovery_exhausts_catalog_once_then_leaves_recovery_actions() {
        let mut pending = Some(std::collections::VecDeque::from(["/data/other".into()]));
        assert_eq!(startup_step(&mut pending, false, true), StartupAction::Open("/data/other".into()));
        assert_eq!(startup_step(&mut pending, false, true), StartupAction::Exhausted);
        assert!(pending.is_none());
        assert_eq!(startup_step(&mut pending, false, true), StartupAction::Wait);
    }

    #[test]
    fn account_recovery_translations_cover_english_and_italian() {
        for (source, italian) in [
            ("Account unavailable", "Account non disponibile"),
            ("Could not open this account.", "Impossibile aprire questo account."),
            ("Could not open {account}. Switched to another account.", "Impossibile aprire {account}. Aperto un altro account."),
            ("Switch account", "Cambia account"),
            ("Sign in again", "Accedi di nuovo"),
            ("Retry", "Riprova"),
            ("Sign out of this account", "Esci da questo account"),
        ] {
            assert_eq!(i18n::tr("en", "", source), source);
            assert_eq!(i18n::tr("it", "", source), italian);
        }
    }

    #[test]
    fn account_recovery_prefills_catalog_identity_and_server() {
        let user = Some("@test:example.org:8448");
        assert_eq!(account_login_fields(Some("https://matrix.example.org"), user), ("https://matrix.example.org".into(), "@test:example.org:8448".into()));
        assert_eq!(account_login_fields(None, user).0, "https://example.org:8448");
        assert_eq!(account_login_fields(Some(" "), user).0, "https://example.org:8448");
        assert_eq!(account_login_fields(None, None), (String::new(), String::new()));
    }

    #[test]
    fn account_recovery_startup_order_prefers_saved_then_catalog() {
        let roots: Vec<std::path::PathBuf> = vec!["/data/a".into(), "/data/b".into(), "/data/c".into()];
        assert_eq!(startup_roots("/data/profile".into(), roots.clone(), Some("/data/b")), vec![std::path::PathBuf::from("/data/b"), "/data/a".into(), "/data/c".into()]);
        assert_eq!(startup_roots("/data/profile".into(), roots.clone(), Some("/gone")), roots);
        assert_eq!(startup_roots("/data/profile".into(), vec![], None), vec![std::path::PathBuf::from("/data/profile")]);
    }

    #[test]
    fn account_recovery_last_account_changes_only_after_open() {
        let dir = std::env::temp_dir().join(format!("gnobbi-last-account-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(LAST_ACCOUNT);
        std::fs::write(&file, "previous").unwrap();
        remember_open_account(&file, std::path::Path::new("failed"), false).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "previous");
        remember_open_account(&file, std::path::Path::new("opened"), true).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "opened");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn account_recovery_classifies_saved_profile_prompts() {
        use matrix_engine::signin::{SignInMode, SignInPrompt, SignInError};
        let prompt = |mode, error| FormStatus::Prompt(SignInPrompt { mode, error });
        assert!(!restore_failed(FormStatus::Opening));
        assert!(!restore_failed(FormStatus::Busy));
        assert!(!restore_failed(FormStatus::Authenticated(matrix_domain::AccountId::new(1))));
        assert!(restore_failed(prompt(SignInMode::UnlockVault, Some(SignInError::Storage))));
        assert!(restore_failed(prompt(SignInMode::Password, None)));
        assert!(!restore_failed(prompt(SignInMode::Unlock, None)));
        assert!(!restore_failed(prompt(SignInMode::Unlock, Some(SignInError::InvalidSecret))));
        assert!(!restore_failed(prompt(SignInMode::UnlockVault, None)));
        assert!(restore_failed(FormStatus::Failed(SignInError::NoSession)));
    }

    #[test]
    fn account_row_label_falls_back_without_blank_names() {
        assert_eq!(account_row_label(Some("Marco"), Some("Saved"), Some("@m:s")), "Marco");
        assert_eq!(account_row_label(Some(""), Some("Saved"), Some("@m:s")), "Saved");
        assert_eq!(account_row_label(Some("  "), Some("  "), Some("@m:s")), "@m:s");
        assert_eq!(account_row_label(None, None, None), "?");
    }

    #[test]
    fn header_gives_way_to_the_composer_only_on_a_short_screen_with_the_keyboard_up() {
        assert!(!header_hidden(true, 834. - 400.), "iPad 1194x834 landscape, keyboard 400: header stays");
        assert!(header_hidden(true, 393. - 200.), "iPhone 852x393 landscape, keyboard up: header goes");
        assert!(!header_hidden(false, 393.), "no keyboard: header stays");
    }

    #[test]
    fn account_switch_effect_preserves_narrow_picks() {
        let active = std::path::Path::new("/active");
        let other = std::path::PathBuf::from("/other");
        assert_eq!(account_switch_effect(Some(other.clone()), active, true), (Some(other.clone()), true));
        assert_eq!(account_switch_effect(Some(other.clone()), active, false), (Some(other), false));
        assert_eq!(account_switch_effect(Some(active.into()), active, true), (None, true));
        assert_eq!(account_switch_effect(None, active, false), (None, false));
    }

    #[test]
    fn edit_entries_map_to_egui_input() {
        use matrix_desktop::tray_menu::Edit;
        assert!(matches!(edit_input(Edit::Copy), EditInput::Request(egui::ViewportCommand::RequestCopy)));
        assert!(matches!(edit_input(Edit::Paste), EditInput::Request(egui::ViewportCommand::RequestPaste)));
        assert!(matches!(edit_input(Edit::Redo), EditInput::Key(egui::Key::Z, m) if m.shift && m.command));
        assert!(matches!(edit_input(Edit::SelectAll), EditInput::Key(egui::Key::A, m) if m.command && !m.shift));
    }

    #[test]
    fn login_hook_fires_once_over_many_frames() {
        let mut sent = false;
        assert_eq!((0..50).filter(|_| take_once(&mut sent)).count(), 1);
    }

    #[test]
    fn login_hook_fires_again_only_after_the_second_account_resets_it() {
        let mut sent = false;
        assert!(take_once(&mut sent));
        assert!(!take_once(&mut sent), "an error leaves the form on its prompt: no retry");
        sent = false; // what GNOBBI_EGUI_ADD does when it opens the second account
        assert!(take_once(&mut sent));
        assert!(!take_once(&mut sent));
    }

    #[test]
    fn one_column_shows_one_side_panel_at_a_time() {
        assert_eq!(side_on_top(true, true, false, true), Some(Side::Member));
        assert_eq!(side_on_top(true, false, false, true), Some(Side::Info));
        assert_eq!(side_on_top(false, true, true, true), Some(Side::Search));
        assert_eq!(side_on_top(false, true, false, true), Some(Side::Thread));
        assert_eq!(side_on_top(false, true, false, false), None);
    }

    #[test]
    fn list_width_bounds_and_persistence() {
        assert_eq!(list_max_width(772.), 336.);
        assert_eq!(list_max_width(1600.), 600.);
        let root = std::env::temp_dir().join(format!("gnobbi-list-width-{}", std::process::id()));
        let dirs = AppDirs { config: root.join("config"), data: root.join("data"), cache: root.join("cache") };
        Preferences::update(&dirs, |p| { p.list_width = Some(410); p.debug = true; }).unwrap();
        assert_eq!(Preferences::load(&dirs).list_width, Some(410));
        assert!(Preferences::load(&dirs).debug);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn quick_search_uses_shared_normalized_index() {
        use matrix_desktop::quick_search::{Entry, Index};
        let index = Index::new([Entry { id: "!room:example.org".into(), name: "Caffè".into(), ..Default::default() }]);
        assert!(quick_hits(&index, "").is_empty());
        assert_eq!(quick_hits(&index, "caffe")[0].id, "!room:example.org");
        assert!(quick_hits(&index, "other").is_empty());
    }

    #[test]
    fn list_background_stays_distinct_from_rail_and_timeline() {
        for theme in Theme::ALL {
            let (expected_a, expected_b) = match theme {
                Theme::Classic => (0xe9f0eb, 0xfcfcfc),
                Theme::Day => (0xf4f6f5, 0xfcfcfc),
                Theme::Dark => (0x101b14, 0x142018),
                Theme::Night => (0x050a07, 0x0b130e),
            };
            let t = theme.tokens_with(matrix_desktop::Accent::Blue);
            let timeline = chat_background(&t);
            let rail = egui::Frame::NONE.fill(chat_background(&t)).fill;
            let list = list_fill(&t);
            assert_eq!(timeline, rgb(expected_a), "{theme:?}");
            assert_eq!(list, rgb(expected_b), "{theme:?}");
            assert_eq!(rail, timeline, "{theme:?}");
            assert_eq!(bar(&t).fill, list, "{theme:?}");
            assert_ne!(timeline, list, "{theme:?}");
        }
    }

    #[test]
    fn visuals_follow_the_tokens_in_every_theme() {
        for theme in Theme::ALL {
            let t = theme.tokens_with(matrix_desktop::Accent::Blue);
            let v = visuals(&t, theme.is_dark());
            assert_eq!(v.panel_fill, rgb(t.timeline));
            assert_eq!(v.window_fill, rgb(t.surface));
            assert_eq!(v.widgets.active.bg_fill, rgb(t.selected), "{theme:?}");
            assert_eq!(v.widgets.active.weak_bg_fill, rgb(t.selected), "{theme:?}");
            assert!(v.widgets.active.bg_stroke.width > 0., "{theme:?}");
        }
    }
}
