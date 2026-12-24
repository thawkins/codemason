//! A tab leaves the main window by a gesture on the tab itself.

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use codemason_app_core::sessions_sidebar_state;
use codemason_gui::dock::PaneId;
use codemason_gui::dock_tabs::MOVE_TO_WINDOW;
use codemason_gui::panel_windows::{WAITING, viewport_id};
use codemason_gui::panels::diff::pane_focus_id;
use codemason_gui::shell::PROMPT_LABEL;
use egui::accesskit::Role;
use egui::{Event, ImeEvent, Key, Modifiers, PointerButton, pos2};
use egui_kittest::kittest::Queryable;
use rig::{CTRL, Rig, press, rig};

/// The first entry that craft-ui puts in the menu of a tab that can be moved.
const STOCK_ENTRY: &str = "Float Panel";

/// Presses and releases the right button on the tab of `pane`.
fn right_click(rig: &mut Rig, pane: PaneId) {
    let title = rig.find_tab(pane).expect("a tab");
    let tab = rig.harness.get_by_role_and_label(Role::Tab, &title);
    tab.click_secondary();
    rig.steps(4);
}

fn choose(rig: &mut Rig) {
    rig.harness.get_by_label(MOVE_TO_WINDOW).click();
    rig.steps(5);
}

/// The items of the Material menus that are open.
fn menu_items(rig: &Rig) -> usize {
    rig.harness.query_all_by_role(Role::MenuItem).count()
}

fn is_open(rig: &Rig) -> bool {
    rig.harness.query_by_label(MOVE_TO_WINDOW).is_some()
}

/// Whether craft-ui has opened a menu of its own. That of the transcript is empty.
fn has_stock_menu(rig: &Rig) -> bool {
    egui::Popup::is_any_open(&rig.harness.ctx)
}

/// A turn that runs, and whether it was stopped.
fn run_turn(rig: &mut Rig) -> Arc<AtomicBool> {
    let cancel = Arc::new(AtomicBool::new(false));
    rig.app_mut().session.is_processing = true;
    rig.app_mut().session.cancel_flag = Some(Arc::clone(&cancel));
    cancel
}

fn focus_prompt(rig: &mut Rig) {
    let prompt = rig
        .harness
        .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL);
    prompt.click();
    rig.steps(3);
}

// ------------------------------------------------------------------- the menu

#[test]
fn the_menu_moves_a_tab_out() {
    for pane in [PaneId::Workflow, PaneId::Diff] {
        let mut rig = rig();
        right_click(&mut rig, pane);
        let entry = rig.harness.get_by_label(MOVE_TO_WINDOW).rect();
        let stock = rig.harness.get_by_label(STOCK_ENTRY).rect();
        assert!(entry.bottom() <= stock.top(), "{pane:?}: above the others");

        // `steps` checks that the tab and the window never share a frame.
        choose(&mut rig);
        assert_eq!(rig.windows.open(), [viewport_id(pane)], "{pane:?}");
        assert!(!rig.is_docked(pane), "{pane:?}");
        assert!(!is_open(&rig), "{pane:?}: the menu is closed");
    }
}

#[test]
fn a_fixed_tab_has_a_menu_with_one_entry() {
    let mut rig = rig();
    for pane in PaneId::LEFT_TABS {
        right_click(&mut rig, pane);
        assert_eq!(menu_items(&rig), 1, "{pane:?}");
        assert!(!has_stock_menu(&rig), "{pane:?}");

        choose(&mut rig);
        assert_eq!(rig.windows.open(), [viewport_id(pane)], "{pane:?}");
        assert!(!is_open(&rig), "{pane:?}: the menu is closed");
        rig.close_window(pane);
    }
}

#[test]
fn sessions_and_transcript_have_no_such_entry() {
    let mut rig = rig();
    right_click(&mut rig, PaneId::Sessions);
    assert!(!is_open(&rig));
    assert_eq!(menu_items(&rig), 0);
    assert!(!has_stock_menu(&rig));

    right_click(&mut rig, PaneId::Messages);
    assert!(has_stock_menu(&rig), "the menu is open");
    assert!(!is_open(&rig));
}

// ------------------------------------------------------------------- its keys

#[test]
fn escape_closes_the_menu_only() {
    for pane in [PaneId::Log, PaneId::Workflow, PaneId::Diff] {
        let mut rig = rig();
        focus_prompt(&mut rig);
        let is_stopped = run_turn(&mut rig);
        right_click(&mut rig, pane);
        assert!(is_open(&rig), "{pane:?}");

        rig.press_with(Modifiers::NONE, Key::Escape);
        assert!(!is_open(&rig), "{pane:?}");
        assert!(!is_stopped.load(Ordering::Relaxed), "{pane:?}");
        assert!(rig.is_docked(pane), "{pane:?}");
    }
}

#[test]
fn escape_leaves_the_keyboard_in_the_prompt() {
    let mut rig = rig();
    focus_prompt(&mut rig);
    let is_stopped = run_turn(&mut rig);
    right_click(&mut rig, PaneId::Log);
    rig.press_with(Modifiers::NONE, Key::Escape);
    rig.press_with(Modifiers::NONE, Key::Escape);
    assert!(is_stopped.load(Ordering::Relaxed), "the next one stops it");
}

#[test]
fn escape_leaves_the_keyboard_in_the_workflow() {
    let mut rig = rig();
    rig.open_flow();
    rig.press_with(Modifiers::ALT, Key::Num2);
    right_click(&mut rig, PaneId::Log);
    rig.press_with(Modifiers::NONE, Key::Escape);
    assert!(!is_open(&rig));
    rig.type_text("x");
    assert_eq!(rig.app().session.input, "");
}

#[test]
fn keys_do_not_reach_the_prompt_under_the_menu() {
    let mut rig = rig();
    focus_prompt(&mut rig);
    rig.type_text("abc");
    let messages = rig.app().session.messages.len();
    let agent = rig.app().session.agent_name.clone();
    right_click(&mut rig, PaneId::Log);
    for event in [
        Event::Text("x".into()),
        Event::Paste("pasted".into()),
        Event::Ime(ImeEvent::Commit("ime".into())),
        Event::Cut,
        press(Modifiers::NONE, Key::Backspace),
        press(Modifiers::NONE, Key::Tab),
    ] {
        rig.harness.event(event);
        rig.steps(2);
    }
    assert!(is_open(&rig));
    assert_eq!(rig.app().session.input, "abc");
    assert_eq!(rig.app().session.messages.len(), messages);
    assert_eq!(rig.app().session.agent_name, agent);

    // The prompt has the keyboard again after it.
    rig.press_with(Modifiers::NONE, Key::Escape);
    rig.type_text("d");
    assert_eq!(rig.app().session.input, "abcd");
}

#[test]
fn enter_chooses_the_entry() {
    let mut rig = rig();
    focus_prompt(&mut rig);
    rig.type_text("abc");
    let messages = rig.app().session.messages.len();
    right_click(&mut rig, PaneId::Log);
    rig.press_with(Modifiers::NONE, Key::Enter);
    assert_eq!(rig.windows.open(), [viewport_id(PaneId::Log)]);
    assert!(!is_open(&rig));
    assert_eq!(rig.app().session.input, "abc");
    assert_eq!(rig.app().session.messages.len(), messages);
}

#[test]
fn escape_gives_the_focus_back_to_the_diff() {
    let mut rig = rig();
    let diff = pane_focus_id();
    rig.harness.ctx.memory_mut(|m| m.request_focus(diff));
    rig.steps(3);
    let focused = |rig: &Rig| rig.harness.ctx.memory(|m| m.focused());
    assert_eq!(focused(&rig), Some(diff));

    right_click(&mut rig, PaneId::Log);
    rig.press_with(Modifiers::NONE, Key::Escape);
    assert!(!is_open(&rig));
    assert_eq!(focused(&rig), Some(diff));
}

#[test]
fn a_word_that_is_being_composed_is_dropped() {
    let mut rig = rig();
    focus_prompt(&mut rig);
    rig.type_text("a");
    rig.harness.event(Event::Ime(ImeEvent::Preedit {
        text: "ka".into(),
        active_range_chars: None,
    }));
    rig.steps(2);
    assert_eq!(rig.app().session.input, "aka");
    right_click(&mut rig, PaneId::Log);
    rig.harness.event(Event::Ime(ImeEvent::Commit("ka".into())));
    rig.steps(2);
    assert_eq!(rig.app().session.input, "a");
}

// ------------------------------------------------------------- how it closes

#[test]
fn a_press_elsewhere_closes_the_menu() {
    let mut rig = rig();
    right_click(&mut rig, PaneId::Log);
    focus_prompt(&mut rig);
    assert!(!is_open(&rig), "a press in the prompt");

    // A right-click on the strip never reaches egui.
    right_click(&mut rig, PaneId::Log);
    right_click(&mut rig, PaneId::Sessions);
    assert!(!is_open(&rig), "a right-click on a tab without a menu");

    // On another tab it opens the menu of that one. The menu covers those to
    // the right.
    right_click(&mut rig, PaneId::Log);
    right_click(&mut rig, PaneId::Context);
    assert_eq!(menu_items(&rig), 1);
    choose(&mut rig);
    assert_eq!(rig.windows.open(), [viewport_id(PaneId::Context)]);

    // In another window.
    right_click(&mut rig, PaneId::Log);
    assert!(is_open(&rig));
    for pressed in [true, false] {
        let at = pos2(200.0, 300.0);
        let button = PointerButton::Primary;
        let modifiers = Modifiers::NONE;
        let event = Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers,
        };
        rig.windows.push(viewport_id(PaneId::Context), event);
    }
    rig.steps(3);
    assert!(!is_open(&rig), "a press in a panel window");
}

#[test]
fn only_one_menu_is_open() {
    for other in [PaneId::Log, PaneId::Sessions] {
        let mut rig = rig();
        right_click(&mut rig, PaneId::Workflow);
        assert!(has_stock_menu(&rig));
        right_click(&mut rig, other);
        assert!(!has_stock_menu(&rig), "{other:?}");
        assert_eq!(is_open(&rig), other == PaneId::Log, "{other:?}");
    }
}

#[test]
fn a_dialog_closes_the_menu() {
    let mut rig = rig();
    right_click(&mut rig, PaneId::Log);
    assert!(is_open(&rig));
    rig.app_mut().show_shortcuts = true;
    rig.steps(2);
    assert!(!is_open(&rig));

    // Nor does it open under one that came between the press and the release.
    rig.press_with(Modifiers::NONE, Key::Escape);
    assert!(!rig.app().show_shortcuts);
    let title = rig.find_tab(PaneId::Log).expect("a tab");
    let tab = rig.harness.get_by_role_and_label(Role::Tab, &title);
    let at = tab.rect().center();
    let button = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Secondary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    rig.harness.event(button(true));
    rig.steps(1);
    rig.app_mut().show_shortcuts = true;
    rig.harness.event(button(false));
    rig.steps(3);
    rig.press_with(Modifiers::NONE, Key::Escape);
    assert!(!rig.app().show_shortcuts);
    assert!(!is_open(&rig));
}

#[test]
fn the_menu_goes_with_its_tab() {
    let mut rig = rig();
    right_click(&mut rig, PaneId::Log);
    assert!(is_open(&rig));
    rig.act(sessions_sidebar_state::hide);
    rig.steps(2);
    assert!(!rig.is_docked(PaneId::Log));
    assert!(!is_open(&rig));
}

#[test]
fn the_menu_does_not_dim_the_panel_windows() {
    let mut rig = rig();
    rig.tear_off(PaneId::Tasks);
    right_click(&mut rig, PaneId::Log);
    assert!(is_open(&rig));
    assert!(!rig.windows.has_label(viewport_id(PaneId::Tasks), WAITING));

    // As under the other context menus, their shortcuts wait.
    rig.press_in(PaneId::Tasks, CTRL, Key::P);
    assert!(rig.app().palette.is_none());
    rig.press_with(Modifiers::NONE, Key::Escape);
    let release = Event::Key {
        key: Key::P,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: CTRL,
    };
    rig.windows.push(viewport_id(PaneId::Tasks), release);
    rig.press_in(PaneId::Tasks, CTRL, Key::P);
    assert!(rig.app().palette.is_some());
}
