//! Tests for the macOS app menu (`codemason_gui::platform::menu`).
//!
//! The menu model, its Mac layout and the command mapping are platform-free,
//! so they are tested on every platform; only the muda backend that shows
//! the menu is macOS-only. A stand-in [`Backend`] reports menu clicks into a
//! shell, as the macOS backend does between frames.

#[path = "support/mod.rs"]
mod support;

use std::sync::{Arc, Mutex};

use codemason_app_core::input_event::{Key, KeyInput, Modifiers};
use codemason_app_core::log_channel::tui_log_channel;
use codemason_gui::Shell;
use codemason_gui::dialogs::confirm::QUIT_CONFIRM_TITLE;
use codemason_gui::keys::default_keymap;
use codemason_gui::platform::menu::{
    ABOUT_COMMAND, MenuAction, RESEARCH_CREATE_COMMAND, RESEARCH_LIST_COMMAND, RESEARCH_MENU,
    SPEC_CREATE_COMMAND, SPEC_IMPLEMENT_COMMAND, SPEC_LIST_COMMAND, SPEC_MENU, mac_menu_layout,
    menu_action, menu_bar,
};
use craft_keymap::{Chord, CommandRef, Platform};
use craft_menu::{Backend, Builtin, Dispatch, Event, ItemRole, MenuBar, MenuRole, NativeMenu};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// The items directly in `menu`, in order.
fn items(menu: &craft_menu::Menu) -> Vec<&craft_menu::Item> {
    menu.children
        .iter()
        .filter_map(|node| match node {
            craft_menu::Node::Item(item) => Some(item),
            _ => None,
        })
        .collect()
}

#[test]
fn test_menu_bar_lists_about_and_no_view_menu() {
    let bar = menu_bar(&default_keymap(Platform::Mac));
    let about = bar
        .find(&CommandRef::new(ABOUT_COMMAND))
        .expect("About item");
    assert_eq!(about.role, Some(ItemRole::About));
    // Every left-column panel is its own dock tab, opened by its tab or its
    // chord: the menu bar carries no View menu of panel toggles.
    assert!(
        bar.menu(MenuRole::View).is_none(),
        "the View menu still lists panel toggles"
    );
    assert!(bar.find(&CommandRef::new("panel.log")).is_none());
}

#[test]
fn test_mac_layout_has_about_and_a_quit_that_asks_the_window_to_close() {
    let layout = mac_menu_layout(&default_keymap(Platform::Mac));
    let app_menu = layout.bar.menu(MenuRole::App).expect("app menu");
    let items = items(app_menu);
    assert!(
        items
            .iter()
            .any(|i| i.command == CommandRef::new(ABOUT_COMMAND)),
        "About in the app menu"
    );
    let quit = items
        .iter()
        .find(|i| i.role == Some(ItemRole::Quit))
        .expect("Quit item");
    assert_eq!(
        quit.command,
        Builtin::Quit.command(),
        "Quit closes the window"
    );
    assert_eq!(quit.shortcut, Some(Chord::parse("Cmd+Q").expect("chord")));
    assert!(layout.clashes.is_empty(), "{:?}", layout.clashes);
}

#[test]
fn test_menu_bar_carries_the_spec_menu_before_help() {
    // The Spec menu sits before Help wherever it is laid out - with the
    // Research menu between them - and its three items are the ones the
    // ribbon's Spec tab runs.
    let bar = menu_bar(&default_keymap(Platform::Mac));
    let titles: Vec<&str> = bar.menus.iter().map(|m| m.title.as_str()).collect();
    let spec = bar
        .menus
        .iter()
        .position(|m| m.title == SPEC_MENU)
        .expect("Spec menu");
    let research = bar
        .menus
        .iter()
        .position(|m| m.title == RESEARCH_MENU)
        .expect("Research menu");
    assert_eq!(
        research,
        spec + 1,
        "the Research menu comes straight after Spec: {titles:?}"
    );
    assert_eq!(
        research,
        titles.len() - 1,
        "the Research menu comes after every other menu the app owns: {titles:?}"
    );
    let labels: Vec<&str> = items(&bar.menus[spec])
        .iter()
        .map(|i| i.label.as_str())
        .collect();
    assert_eq!(labels, ["Create", "List", "Implement"]);
    // The layout keeps it in place: the Spec menu stays among the app's own
    // menus, before AppKit's Window menu (which closes the bar) and before any
    // Help menu the layout created for an About item, so Help is never to its
    // left.
    let layout = mac_menu_layout(&default_keymap(Platform::Mac));
    let titles: Vec<&str> = layout.bar.menus.iter().map(|m| m.title.as_str()).collect();
    let spec = titles.iter().position(|t| *t == SPEC_MENU).expect("Spec");
    if let Some(window) = titles.iter().position(|t| *t == "Window") {
        assert!(spec < window, "Spec comes before Window: {titles:?}");
    }
    if let Some(help) = titles.iter().position(|t| *t == "Help") {
        assert!(spec < help, "Spec comes before Help: {titles:?}");
    }
}

#[test]
fn test_research_menu_commands_run_their_own_actions() {
    let bar = menu_bar(&default_keymap(Platform::Mac));
    let research = bar
        .menus
        .iter()
        .position(|m| m.title == RESEARCH_MENU)
        .expect("Research menu");
    let labels: Vec<&str> = items(&bar.menus[research])
        .iter()
        .map(|i| i.label.as_str())
        .collect();
    assert_eq!(labels, ["Create", "List"]);
    assert_eq!(
        menu_action(&CommandRef::new(RESEARCH_CREATE_COMMAND)),
        Some(MenuAction::ResearchCreate)
    );
    assert_eq!(
        menu_action(&CommandRef::new(RESEARCH_LIST_COMMAND)),
        Some(MenuAction::ResearchList)
    );
    // The layout keeps the pair in place, as it does Spec.
    let layout = mac_menu_layout(&default_keymap(Platform::Mac));
    let titles: Vec<&str> = layout.bar.menus.iter().map(|m| m.title.as_str()).collect();
    let research = titles
        .iter()
        .position(|t| *t == RESEARCH_MENU)
        .expect("Research");
    if let Some(window) = titles.iter().position(|t| *t == "Window") {
        assert!(
            research < window,
            "Research comes before Window: {titles:?}"
        );
    }
    if let Some(help) = titles.iter().position(|t| *t == "Help") {
        assert!(research <= help, "Research comes before Help: {titles:?}");
    }
}

#[test]
fn test_spec_menu_commands_run_their_own_actions() {
    assert_eq!(
        menu_action(&CommandRef::new(SPEC_CREATE_COMMAND)),
        Some(MenuAction::SpecCreate)
    );
    assert_eq!(
        menu_action(&CommandRef::new(SPEC_LIST_COMMAND)),
        Some(MenuAction::SpecList)
    );
    assert_eq!(
        menu_action(&CommandRef::new(SPEC_IMPLEMENT_COMMAND)),
        Some(MenuAction::SpecImplement)
    );
}

#[test]
fn test_menu_commands_run_the_keymap_chord_or_about() {
    assert_eq!(
        menu_action(&CommandRef::new("panel.log")),
        Some(MenuAction::Key(KeyInput {
            key: Key::Char('l'),
            mods: Modifiers::ALT,
        }))
    );
    assert_eq!(
        menu_action(&CommandRef::new(ABOUT_COMMAND)),
        Some(MenuAction::About)
    );
    assert_eq!(menu_action(&CommandRef::new("no.such.command")), None);
}

/// A native menu stand-in: the test pushes the events the macOS backend
/// would report, and the driver drains them.
#[derive(Default)]
struct FakeMenu {
    events: Arc<Mutex<Vec<Event>>>,
}

impl Backend for FakeMenu {
    fn sync(&mut self, _bar: &MenuBar) {}
    fn drain(&mut self) -> Vec<Event> {
        std::mem::take(&mut *self.events.lock().expect("events"))
    }
    fn attach(&mut self, _dispatch: Dispatch) {}
}

/// A shell with a stand-in native menu, the queue its clicks go into, and
/// the runtime driving it.
fn rig(
    configure: impl FnOnce(&mut codemason_app_core::app::App),
) -> (
    tokio::runtime::Runtime,
    Arc<Mutex<Vec<Event>>>,
    Harness<'static, Shell>,
) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        app.session.session_id = Some("session-menu".to_string());
        configure(&mut app);
        app
    };
    let fake = FakeMenu::default();
    let events = Arc::clone(&fake.events);
    let (_events_tx, agent_events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(16);
    let keymap = default_keymap(Platform::Mac);
    let shell = Shell::new(app)
        .with_keymap(keymap.clone())
        .with_sources(agent_events, logs, runtime.handle().clone())
        .with_native_menu(NativeMenu::new(Box::new(fake)), &keymap);
    let harness = Harness::builder()
        .with_size(egui::vec2(1000.0, 800.0))
        .build_ui_state(
            |ui, shell: &mut Shell| {
                let mut raw = egui::RawInput::default();
                shell.native_menu_input(&mut raw);
                for event in raw.events {
                    ui.ctx().input_mut(|i| i.events.push(event));
                }
                shell.update(ui);
            },
            shell,
        );
    (runtime, events, harness)
}

#[test]
fn test_menu_click_runs_a_keymap_command_as_its_key_press() {
    // The menu no longer lists the panel toggles, but a command it reports
    // still runs through the same path: a keymap command becomes its key
    // press, so the menu and the keyboard cannot drift.
    let (_runtime, events, mut harness) = rig(|_| {});
    harness.run();
    assert!(!harness.state().app().show_log);

    events
        .lock()
        .expect("events")
        .push(Event::Click(CommandRef::new("panel.log")));
    harness.step();
    harness.step();

    assert!(
        harness.state().app().show_log,
        "the panel.log command toggled the log panel"
    );
}

#[test]
fn test_menu_click_does_nothing_under_the_menu_of_a_tab() {
    let (_runtime, events, mut harness) = rig(|app| app.sidebar.visible = true);
    harness.run();
    harness
        .get_by_role_and_label(Role::Tab, "Log")
        .click_secondary();
    harness.run_steps(4);
    let click = || Event::Click(CommandRef::new("panel.log"));
    events.lock().expect("events").push(click());
    harness.run_steps(2);
    assert!(!harness.state().app().show_log);

    harness.key_press(egui::Key::Escape);
    harness.run_steps(3);
    events.lock().expect("events").push(click());
    harness.run_steps(2);
    assert!(harness.state().app().show_log, "after the menu is closed");
}

#[test]
fn test_menu_quit_takes_the_close_path() {
    let (_runtime, events, mut harness) = rig(|app| app.session.is_processing = true);
    harness.run();

    // Cmd+Q on the built-in Quit item asks the window to close; with a
    // running turn the close confirmation answers it.
    events
        .lock()
        .expect("events")
        .push(Event::Click(Builtin::Quit.command()));
    harness.step();
    let close_sent = harness
        .output()
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .is_some_and(|o| o.commands.contains(&egui::ViewportCommand::Close));
    assert!(close_sent, "Quit asks the window to close");
    harness
        .input_mut()
        .viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .events
        .push(egui::ViewportEvent::Close);
    harness.step();
    harness.step();
    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, QUIT_CONFIRM_TITLE)
            .is_some()
    );
    assert!(harness.state().app().is_running);
}

#[test]
fn test_raw_input_hook_forwards_to_the_native_menu() {
    let (_runtime, events, mut harness) = rig(|_| {});
    harness.run();
    events
        .lock()
        .expect("events")
        .push(Event::Key(Chord::parse("Cmd+L").expect("chord")));
    let ctx = egui::Context::default();
    let mut raw = egui::RawInput::default();
    eframe::App::raw_input_hook(harness.state_mut(), &ctx, &mut raw);
    assert!(
        raw.events.iter().any(|event| matches!(
            event,
            egui::Event::Key {
                key: egui::Key::L,
                pressed: true,
                ..
            }
        )),
        "the hook must forward raw input to the native menu: {:?}",
        raw.events
    );
}
