//! A chat-like screen on a headless context: room list, chat over its composer, thread column, side panel, dialog, viewer.
use eframe::egui::{self, Id, Key, Pos2, Vec2};

#[derive(Default)]
struct Screen {
    ctx: egui::Context,
    events: Vec<egui::Event>,
    composer: String,
    thread_composer: String,
    dialog: bool,
    viewer: bool,
    /// A small menu over the middle of the chat.
    menu: bool,
    /// A side page with its own list, over a scrim that covers everything.
    drawer: bool,
    /// A separate window drawn in the middle of the main one's pass.
    child: bool,
    /// A list drawn after that window.
    late: bool,
    /// Offset and view height of each list after the last frame.
    at: std::collections::HashMap<&'static str, (f32, f32, f32)>,
}

fn list(ui: &mut egui::Ui, name: &'static str, rows: usize, at: &mut std::collections::HashMap<&'static str, (f32, f32, f32)>) {
    let out = egui::ScrollArea::vertical().id_salt(name).auto_shrink(false).show_rows(ui, 20., rows, |ui, range| {
        for i in range {
            ui.label(format!("{name} {i}"));
        }
    });
    at.insert(name, (out.state.offset().y, out.inner_rect.height(), (out.content_size.y - out.inner_rect.height()).max(0.)));
}

impl Screen {
    fn new() -> Self {
        let mut s = Screen::default();
        super::install(&s.ctx);
        s.frames(3);
        s
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(1280., 800.))), events: std::mem::take(&mut self.events), ..Default::default() };
            let Screen { ctx, composer, thread_composer, dialog, viewer, menu, drawer, child, late, at, .. } = self;
            let mut out = ctx.run_ui(raw, |ui| {
                egui::Panel::left("rooms").exact_size(250.).show(ui, |ui| list(ui, "rooms", 200, at));
                egui::Panel::right("info").exact_size(250.).show(ui, |ui| list(ui, "info", 200, at));
                egui::Panel::right("thread").exact_size(250.).show(ui, |ui| {
                    egui::Panel::bottom("thread-compose").show(ui, |ui| ui.add(egui::TextEdit::singleline(thread_composer).id(Id::new("thread-field"))));
                    list(ui, "thread", 200, at);
                });
                egui::CentralPanel::default().show(ui, |ui| {
                    egui::Panel::bottom("compose").show(ui, |ui| ui.add(egui::TextEdit::singleline(composer).id(Id::new("field"))));
                    list(ui, "chat", 300, at);
                });
                if *dialog {
                    egui::Modal::new(Id::new("settings")).show(ui.ctx(), |ui| {
                        ui.set_width(300.);
                        ui.set_height(300.);
                        list(ui, "settings", 100, at);
                    });
                }
                if *menu {
                    egui::Area::new(Id::new("menu")).order(egui::Order::Foreground).fixed_pos(Pos2::new(465., 330.)).show(ui.ctx(), |ui| {
                        ui.allocate_exact_size(Vec2::splat(100.), egui::Sense::click());
                    });
                }
                if *drawer {
                    egui::Area::new(Id::new("scrim")).order(egui::Order::Middle).fixed_pos(Pos2::ZERO).show(ui.ctx(), |ui| {
                        ui.allocate_exact_size(Vec2::new(1280., 800.), egui::Sense::click());
                    });
                    egui::Area::new(Id::new("drawer")).order(egui::Order::Middle).fixed_pos(Pos2::ZERO).show(ui.ctx(), |ui| {
                        ui.set_width(380.);
                        ui.set_height(800.);
                        list(ui, "drawer", 200, at);
                    });
                }
                if *child {
                    ui.ctx().show_viewport_immediate(egui::ViewportId::from_hash_of("child"), egui::ViewportBuilder::default(), |ui, _| {
                        ui.label("child");
                    });
                }
                if *late {
                    egui::Area::new(Id::new("late")).order(egui::Order::Foreground).fixed_pos(Pos2::new(500., 250.)).show(ui.ctx(), |ui| {
                        ui.set_width(300.);
                        ui.set_height(300.);
                        list(ui, "late", 100, at);
                    });
                }
                if *viewer {
                    egui::Area::new(Id::new("viewer")).order(egui::Order::Foreground).fixed_pos(Pos2::ZERO).show(ui.ctx(), |ui| {
                        ui.allocate_exact_size(Vec2::new(1280., 800.), egui::Sense::click());
                    });
                }
            });
            out.textures_delta.clear();
        }
    }

    fn key(&mut self, key: Key) {
        for pressed in [true, false] {
            self.events.push(egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE });
        }
        self.frames(3);
    }

    fn hover(&mut self, x: f32) {
        self.events.push(egui::Event::PointerMoved(Pos2::new(x, 300.)));
        self.frames(2);
    }

    fn offset(&self, name: &str) -> f32 {
        self.at[name].0
    }

    /// Only `name` moved away from the top.
    fn only(&self, name: &str) {
        for (n, (offset, ..)) in &self.at {
            assert_eq!(*offset > 0., *n == name, "{n} is at {offset}, expected only {name} to have moved");
        }
    }

    /// The four keys on the list `name`: a screenful down and up, the very end, the very top.
    fn all_keys(&mut self, name: &str) {
        let (_, view, max) = self.at[name];
        self.key(Key::PageDown);
        assert_eq!(self.offset(name), view, "PageDown on {name}");
        self.only(name);
        self.key(Key::End);
        assert_eq!(self.offset(name), max, "End on {name}");
        self.key(Key::PageUp);
        assert_eq!(self.offset(name), max - view, "PageUp on {name}");
        self.key(Key::Home);
        assert_eq!(self.offset(name), 0., "Home on {name}");
    }
}

#[test]
fn with_no_pointer_the_keys_drive_the_largest_list_the_chat() {
    Screen::new().all_keys("chat");
}

#[test]
fn the_list_under_the_pointer_takes_the_keys() {
    for (x, name) in [(100., "rooms"), (1150., "info"), (900., "thread")] {
        let mut s = Screen::new();
        s.hover(x);
        s.all_keys(name);
    }
}

#[test]
fn a_field_with_text_keeps_home_and_end_and_pages_its_own_column() {
    for (field, chat) in [("field", "chat"), ("thread-field", "thread")] {
        let mut s = Screen::new();
        s.composer = "hello".into();
        s.thread_composer = "hello".into();
        s.ctx.memory_mut(|m| m.request_focus(Id::new(field)));
        s.frames(3);
        s.hover(100.);
        let caret = |s: &Screen| egui::text_edit::TextEditState::load(&s.ctx, Id::new(field)).and_then(|t| t.cursor.char_range()).map(|r| r.primary.index.0);
        s.key(Key::End);
        assert_eq!(caret(&s), Some(5), "End stays with the text");
        s.key(Key::Home);
        assert_eq!(caret(&s), Some(0), "Home stays with the text");
        assert!(s.at.values().all(|(offset, ..)| *offset == 0.), "no list moved: {:?}", s.at);
        s.key(Key::PageDown);
        assert_eq!(s.offset(chat), s.at[chat].1, "PageDown pages {chat} while typing");
        s.only(chat);
        s.key(Key::PageUp);
        assert_eq!(s.offset(chat), 0.);
    }
}

#[test]
fn an_empty_field_leaves_all_four_keys_to_the_list() {
    let mut s = Screen::new();
    s.ctx.memory_mut(|m| m.request_focus(Id::new("field")));
    s.frames(3);
    s.all_keys("chat");
}

#[test]
fn a_dialog_takes_the_keys_from_what_it_covers() {
    let mut s = Screen::new();
    s.dialog = true;
    s.frames(3);
    s.all_keys("settings");
}

#[test]
fn under_the_viewer_nothing_scrolls() {
    let mut s = Screen::new();
    s.hover(600.);
    s.viewer = true;
    s.frames(3);
    for key in [Key::PageDown, Key::End, Key::PageUp, Key::Home, Key::End] {
        s.key(key);
    }
    assert!(s.at.values().all(|(offset, ..)| *offset == 0.), "{:?}", s.at);
}

#[test]
fn repeated_presses_stop_at_the_ends() {
    let mut s = Screen::new();
    let max = s.at["chat"].2;
    for _ in 0..40 {
        s.key(Key::PageDown);
    }
    assert_eq!(s.offset("chat"), max);
    for _ in 0..40 {
        s.key(Key::PageUp);
    }
    assert_eq!(s.offset("chat"), 0.);
}

#[test]
fn closing_a_dialog_gives_the_keys_back_to_the_chat() {
    let mut s = Screen::new();
    s.dialog = true;
    s.frames(3);
    s.key(Key::End);
    assert_eq!(s.offset("chat"), 0.);
    s.dialog = false;
    s.frames(3);
    s.at.remove("settings");
    s.all_keys("chat");
}

#[test]
fn empty_and_short_lists_are_left_alone() {
    let ctx = egui::Context::default();
    super::install(&ctx);
    let mut long = 0.;
    for n in 0..30 {
        let events = if n > 3 && n % 3 == 0 { [Key::PageDown, Key::End, Key::PageUp, Key::Home, Key::End][(n / 3) % 5].into() } else { None };
        let events = events.map_or(vec![], |key| vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }]);
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 600.))), events, ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| {
            egui::Panel::left("l").exact_size(200.).show(ui, |ui| {
                long = egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, 20., 200, |ui, r| for i in r { ui.label(format!("{i}")); }).state.offset().y;
            });
            egui::Panel::right("e").exact_size(200.).show(ui, |ui| egui::ScrollArea::vertical().auto_shrink(false).show(ui, |_| {}));
            egui::CentralPanel::default().show(ui, |ui| {
                let out = egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| ui.label("one"));
                assert_eq!(out.state.offset().y, 0.);
            });
        });
        out.textures_delta.clear();
    }
    assert!(long > 0., "the only list with something to scroll takes the keys: {long}");
}

#[test]
fn a_menu_over_the_chat_does_not_hand_the_keys_to_another_list() {
    // No pointer: the chat is the choice and it is covered, so nothing moves.
    let mut s = Screen::new();
    s.menu = true;
    s.frames(3);
    s.key(Key::PageDown);
    assert!(s.at.values().all(|(offset, ..)| *offset == 0.), "{:?}", s.at);
    // The pointer on the part of the chat in view, and on another list.
    for (x, name) in [(400., "chat"), (900., "thread")] {
        let mut s = Screen::new();
        s.menu = true;
        s.hover(x);
        s.key(Key::PageDown);
        assert!(s.offset(name) > 0., "{name}: {:?}", s.at);
        s.only(name);
    }
}

#[test]
fn a_drawer_takes_the_keys_from_a_draft_left_focused_under_it() {
    let mut s = Screen::new();
    s.composer = "hello".into();
    s.ctx.memory_mut(|m| m.request_focus(Id::new("field")));
    s.frames(3);
    s.drawer = true;
    s.frames(3);
    s.all_keys("drawer");
}

#[test]
fn a_list_drawn_after_a_separate_window_still_scrolls() {
    egui::Context::set_immediate_viewport_renderer(|ctx, mut viewport| {
        let id = viewport.ids.this;
        let raw = egui::RawInput { viewport_id: id, viewports: [(id, egui::ViewportInfo::default())].into_iter().collect(), screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, Vec2::splat(400.))), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| (viewport.viewport_ui_cb)(ui));
        out.textures_delta.clear();
    });
    let mut s = Screen::new();
    s.ctx.set_embed_viewports(false);
    (s.late, s.child) = (true, true);
    s.frames(3);
    s.key(Key::PageDown);
    assert_eq!(s.offset("late"), s.at["late"].1, "{:?}", s.at);
}
