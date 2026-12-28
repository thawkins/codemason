//! A tab leaves the main window by a gesture on the tab itself.

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use codemason_app_core::app::research_review::PendingReview;
use codemason_app_core::app::research_review_edit::{Property, RecipePlan, ResearchKind};
use codemason_app_core::sessions_sidebar_state;
use codemason_config::permission::PermissionRequest;
use codemason_gui::dialogs::research_review::TRACK_TITLE;
use codemason_gui::dock::{PaneId, default_layout};
use codemason_gui::dock_tabs::{LET_GO, MOVE_TO_WINDOW, dock_id};
use codemason_gui::panel_windows::{OWN_WINDOW_NOTE, WAITING, WindowKey, viewport_id};
use codemason_gui::panels::diff::{MARK_REVIEWED, pane_focus_id};
use codemason_gui::shell::PROMPT_LABEL;
use craft_ui::docking::{Action, Layout, PanelState, is_dragging};
use egui::accesskit::Role;
use egui::{Event, ImeEvent, Key, Modifiers, PointerButton, Pos2, ViewportId, pos2, vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use rig::{CTRL, Rig, beside, draft, open_sessions, press, rig, rig_with, select, selected, view};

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
    for pane in [PaneId::SessionMap, PaneId::Diff] {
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

/// The window of what the Workflow tab shows. The tab itself stays.
fn workflow_window(rig: &Rig) -> egui::ViewportId {
    viewport_id(rig.last_workflow_window())
}

#[test]
fn the_menu_moves_what_the_workflow_tab_shows_out() {
    let mut rig = rig();
    right_click(&mut rig, PaneId::Workflow);
    let entry = rig.harness.get_by_label(MOVE_TO_WINDOW).rect();
    let stock = rig.harness.get_by_label(STOCK_ENTRY).rect();
    assert!(entry.bottom() <= stock.top(), "above the others");
    let before = layout(&rig);

    choose(&mut rig);
    assert_eq!(rig.windows.open(), [workflow_window(&rig)]);
    assert_eq!(layout(&rig), before, "the tab stays");
    assert!(!is_open(&rig), "the menu is closed");
}

#[test]
fn a_fixed_tab_has_a_menu_with_one_entry() {
    let mut rig = rig();
    for pane in std::iter::once(PaneId::Sessions).chain(PaneId::LEFT_TABS) {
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
fn the_transcript_has_a_menu_with_one_entry() {
    for start in [default_layout(), beside()] {
        let mut rig = rig_with(&start);
        right_click(&mut rig, PaneId::Messages);
        assert!(is_open(&rig));
        assert_eq!(menu_items(&rig), 1);
        assert!(!has_stock_menu(&rig));
        rig.press_with(Modifiers::NONE, Key::Escape);
        assert!(!is_open(&rig));

        // The tabs beside it keep theirs.
        right_click(&mut rig, PaneId::Workflow);
        assert!(has_stock_menu(&rig));
        assert_eq!(menu_items(&rig), 0);
    }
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
        assert!(is_open(&rig), "{other:?}");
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

// ------------------------------------------------------------------- the drag

/// Outside the main window, to the left of it.
const OUTSIDE: Pos2 = pos2(-80.0, 40.0);

/// The primary button in the main window.
fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

/// Draws one frame with all of `events`, then a quiet one.
fn frame(rig: &mut Rig, events: impl IntoIterator<Item = Event>) {
    rig.harness.input_mut().events.extend(events);
    rig.steps(2);
}

fn tab_at(rig: &Rig, pane: PaneId) -> Pos2 {
    let title = rig.find_tab(pane).expect("a tab");
    let tab = rig.harness.get_by_role_and_label(Role::Tab, &title);
    tab.rect().center()
}

/// Presses the button at `from` and moves to `to` without letting go.
fn drag_from(rig: &mut Rig, from: Pos2, to: Pos2) {
    frame(rig, [Event::PointerMoved(from)]);
    frame(rig, [button(from, true)]);
    frame(rig, [Event::PointerMoved(from + vec2(12.0, 6.0))]);
    frame(rig, [Event::PointerMoved(to)]);
}

/// Drags the tab of `pane` to `to` without letting go.
fn drag(rig: &mut Rig, pane: PaneId, to: Pos2) {
    let from = tab_at(rig, pane);
    drag_from(rig, from, to);
}

fn layout(rig: &Rig) -> Layout<PaneId> {
    rig.shell().layout().clone()
}

fn has_drag_label(rig: &Rig) -> bool {
    rig.harness.query_by_label(LET_GO).is_some()
}

#[test]
fn a_drop_outside_opens_a_window() {
    for pane in [PaneId::SessionMap, PaneId::Log] {
        let mut rig = rig();
        let root = rig.harness.input_mut().viewports.entry(ViewportId::ROOT);
        let screen = egui::Rect::from_min_size(pos2(500.0, 200.0), vec2(1400.0, 900.0));
        root.or_default().inner_rect = Some(screen);
        drag(&mut rig, pane, OUTSIDE);
        assert!(rig.windows.open().is_empty(), "{pane:?}: not yet let go");
        frame(&mut rig, [button(OUTSIDE, false)]);
        rig.steps(3);
        let id = viewport_id(pane);
        assert_eq!(rig.windows.open(), [id], "{pane:?}");
        assert!(!rig.is_docked(pane), "{pane:?}");
        assert_eq!(rig.windows.position(id), Some(pos2(420.0, 240.0)));
        assert!(layout(&rig).floating.is_empty(), "{pane:?}");
        assert!(!has_drag_label(&rig), "{pane:?}");

        // Closing the window puts the tab back, and nothing takes it out again.
        rig.close_window(pane);
        rig.steps(5);
        assert!(rig.windows.open().is_empty(), "{pane:?}");
        assert!(rig.is_docked(pane), "{pane:?}");
    }
}

#[test]
fn leaving_the_window_opens_one() {
    for pane in [PaneId::SessionMap, PaneId::Log] {
        let mut rig = rig();
        // The release is never seen.
        drag(&mut rig, pane, pos2(2.0, 40.0));
        assert!(rig.windows.open().is_empty(), "{pane:?}");
        frame(&mut rig, [Event::PointerGone]);
        rig.steps(3);
        assert_eq!(rig.windows.open(), [viewport_id(pane)], "{pane:?}");

        // The pointer comes back with the button still down for egui.
        frame(&mut rig, [Event::PointerMoved(pos2(700.0, 300.0))]);
        frame(&mut rig, [Event::PointerGone]);
        assert_eq!(rig.windows.open(), [viewport_id(pane)], "{pane:?}");
    }
}

#[test]
fn a_drop_outside_opens_a_window_for_the_workflow() {
    let mut rig = rig();
    let root = rig.harness.input_mut().viewports.entry(ViewportId::ROOT);
    let screen = egui::Rect::from_min_size(pos2(500.0, 200.0), vec2(1400.0, 900.0));
    root.or_default().inner_rect = Some(screen);
    let place = rig.place_of(PaneId::Workflow);
    drag(&mut rig, PaneId::Workflow, OUTSIDE);
    assert!(rig.windows.open().is_empty(), "not yet let go");
    frame(&mut rig, [button(OUTSIDE, false)]);
    rig.steps(3);
    let id = workflow_window(&rig);
    assert_eq!(rig.windows.open(), [id]);
    assert_eq!(rig.place_of(PaneId::Workflow), place, "the tab stays");
    assert_eq!(rig.windows.position(id), Some(pos2(420.0, 240.0)));
    assert!(layout(&rig).floating.is_empty(), "nothing floats");
    assert!(!has_drag_label(&rig));

    // Closing the window opens no other one.
    rig.close_window(rig.last_workflow_window());
    rig.steps(5);
    assert_eq!(rig.windows.open(), []);
    assert_eq!(rig.place_of(PaneId::Workflow), place);
}

#[test]
fn leaving_the_window_opens_one_for_the_workflow() {
    let mut rig = rig();
    // The release is never seen.
    drag(&mut rig, PaneId::Workflow, pos2(2.0, 40.0));
    assert_eq!(rig.windows.open(), []);
    frame(&mut rig, [Event::PointerGone]);
    rig.steps(3);
    assert_eq!(rig.windows.open(), [workflow_window(&rig)]);

    // The pointer comes back with the button still down for egui.
    frame(&mut rig, [Event::PointerMoved(pos2(700.0, 300.0))]);
    frame(&mut rig, [Event::PointerGone]);
    assert_eq!(rig.windows.open(), [workflow_window(&rig)]);
}

#[test]
fn the_new_window_gets_the_first_click_and_key() {
    let mut rig = rig();
    drag(&mut rig, PaneId::Diff, pos2(2.0, 40.0));
    frame(&mut rig, [Event::PointerGone]);
    rig.click_in(PaneId::Diff, MARK_REVIEWED);
    assert_eq!(rig.app().diff_pane.reviewed.len(), 1);
    rig.close_window(PaneId::Diff);

    drag(&mut rig, PaneId::Log, pos2(2.0, 40.0));
    frame(&mut rig, [Event::PointerGone]);
    rig.press_in(PaneId::Log, CTRL, Key::P);
    assert!(rig.app().palette.is_some());
}

#[test]
fn a_second_drag_opens_a_second_window() {
    let mut rig = rig();
    // The release of the first one is never seen.
    drag(&mut rig, PaneId::Log, pos2(2.0, 40.0));
    frame(&mut rig, [Event::PointerGone]);
    drag(&mut rig, PaneId::Tasks, OUTSIDE);
    assert_eq!(rig.windows.open(), [viewport_id(PaneId::Log)]);
    frame(&mut rig, [button(OUTSIDE, false), Event::PointerGone]);
    let mut open = rig.windows.open();
    open.sort();
    let mut wanted = [viewport_id(PaneId::Log), viewport_id(PaneId::Tasks)];
    wanted.sort();
    assert_eq!(open, wanted);
}

#[test]
fn the_label_shows_only_outside() {
    for pane in [PaneId::Workflow, PaneId::Log] {
        let mut rig = rig();
        let inside = pos2(700.0, 300.0);
        drag(&mut rig, pane, inside);
        assert!(!has_drag_label(&rig), "{pane:?}");
        let window = egui::Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0));
        for at in [OUTSIDE, pos2(1500.0, 950.0), pos2(700.0, -30.0)] {
            frame(&mut rig, [Event::PointerMoved(at)]);
            rig.steps(1);
            let label = rig.harness.get_by_label(LET_GO).rect();
            assert!(window.contains_rect(label), "{pane:?} {at}: {label}");
        }
        frame(&mut rig, [Event::PointerMoved(inside)]);
        assert!(!has_drag_label(&rig), "{pane:?}");
    }
}

#[test]
fn escape_cancels_the_drag() {
    for pane in [PaneId::Workflow, PaneId::Log] {
        let mut rig = rig();
        focus_prompt(&mut rig);
        let is_stopped = run_turn(&mut rig);
        rig.steps(2);
        let before = layout(&rig);
        drag(&mut rig, pane, OUTSIDE);
        assert!(has_drag_label(&rig), "{pane:?}");
        frame(&mut rig, [press(Modifiers::NONE, Key::Escape)]);
        assert!(!has_drag_label(&rig), "{pane:?}");
        // Still held.
        let repeat = Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: true,
            modifiers: Modifiers::NONE,
        };
        frame(&mut rig, [repeat]);
        frame(&mut rig, [button(OUTSIDE, false), Event::PointerGone]);
        rig.steps(3);
        assert!(rig.windows.open().is_empty(), "{pane:?}");
        assert_eq!(layout(&rig), before, "{pane:?}");
        assert!(!is_stopped.load(Ordering::Relaxed), "{pane:?}");
        rig.type_text("a");
        assert_eq!(rig.app().session.input, "a", "{pane:?}");
    }
}

/// Drags from `from` to `to`, presses `Esc` there, holds it and lets go of the
/// button. No turn is stopped, and the prompt keeps the keyboard.
fn escape_a_group_drag(rig: &mut Rig, from: Pos2, to: Pos2) {
    focus_prompt(rig);
    let is_stopped = run_turn(rig);
    rig.steps(2);
    let before = layout(rig);
    drag_from(rig, from, to);
    let ctx = rig.harness.ctx.clone();
    assert!(is_dragging::<PaneId>(&ctx, dock_id()), "{from}");
    let held = Event::Key {
        key: Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: true,
        modifiers: Modifiers::NONE,
    };
    frame(rig, [press(Modifiers::NONE, Key::Escape)]);
    assert!(!is_dragging::<PaneId>(&ctx, dock_id()), "{from}");
    frame(rig, [held]);
    frame(rig, [button(to, false)]);
    rig.steps(3);
    assert!(!is_stopped.load(Ordering::Relaxed), "{from}");
    assert_eq!(layout(rig), before, "{from}");
    let rects = |layout: &Layout<PaneId>| layout.floating.first().map(|it| it.rect);
    assert_eq!(rects(&layout(rig)), rects(&before), "{from}");
    rig.type_text("a");
    assert_eq!(rig.app().session.input, "a", "{from}");
}

#[test]
fn escape_cancels_the_drag_of_a_group() {
    let bars = |rig: &Rig| -> Vec<Pos2> {
        let bars = rig.harness.query_all_by_label("Move tab group");
        bars.map(|bar| bar.rect().center()).collect()
    };
    let to = pos2(700.0, 300.0);
    let mut dragged = Vec::new();
    let all = bars(&rig_with(&beside()));
    for from in all {
        // One rig at a time.
        let is_draggable = {
            let mut rig = rig_with(&beside());
            drag_from(&mut rig, from, to);
            is_dragging::<PaneId>(&rig.harness.ctx, dock_id())
        };
        // Every bar is, that of the transcript too, whose group stays where it is.
        if is_draggable {
            escape_a_group_drag(&mut rig_with(&beside()), from, to);
            dragged.push(from.x);
        }
    }
    // That of the left column, which stays fixed, and one that can be moved.
    assert!(dragged.iter().any(|x| *x < 500.0), "{dragged:?}");
    assert!(dragged.iter().any(|x| *x > 500.0), "{dragged:?}");
}

#[test]
fn escape_puts_a_floating_pane_window_back() {
    let mut floating = beside();
    floating
        .apply(Action::MoveGroup {
            panel: PaneId::Workflow,
            to: craft_ui::docking::Target::Float {
                rect: Some([500.0, 200.0, 500.0, 400.0]),
            },
        })
        .expect("float");
    let mut rig = rig_with(&floating);
    escape_a_group_drag(&mut rig, pos2(750.0, 210.0), pos2(850.0, 330.0));
}

#[test]
fn a_dialog_ends_the_drag() {
    for pane in [PaneId::Workflow, PaneId::Log] {
        let mut rig = rig();
        let before = layout(&rig);
        drag(&mut rig, pane, OUTSIDE);
        rig.app_mut().show_shortcuts = true;
        rig.steps(2);
        assert!(!has_drag_label(&rig), "{pane:?}");
        frame(&mut rig, [button(OUTSIDE, false)]);
        rig.press_with(Modifiers::NONE, Key::Escape);
        assert!(!rig.app().show_shortcuts);
        rig.steps(3);
        assert!(rig.windows.open().is_empty(), "{pane:?}");
        assert_eq!(layout(&rig), before, "{pane:?}");
    }
}

#[test]
fn a_dialog_gets_the_first_escape_of_a_drag() {
    for pane in [PaneId::Workflow, PaneId::Log] {
        let mut rig = rig();
        drag(&mut rig, pane, OUTSIDE);
        rig.app_mut().show_shortcuts = true;
        rig.steps(1);
        frame(&mut rig, [press(Modifiers::NONE, Key::Escape)]);
        assert!(!rig.app().show_shortcuts, "{pane:?}");
    }
}

#[test]
fn a_drag_does_not_go_on_after_a_dialog() {
    for pane in [PaneId::Workflow, PaneId::Log] {
        let mut rig = rig();
        let before = layout(&rig);
        drag(&mut rig, pane, OUTSIDE);
        rig.app_mut().show_shortcuts = true;
        rig.steps(2);
        // Closed with the button still down.
        rig.app_mut().show_shortcuts = false;
        rig.steps(2);
        frame(&mut rig, [Event::PointerMoved(OUTSIDE + vec2(0.0, 5.0))]);
        assert!(!has_drag_label(&rig), "{pane:?}");
        frame(&mut rig, [button(OUTSIDE, false)]);
        rig.steps(3);
        assert_eq!(rig.windows.open(), [], "{pane:?}");
        assert_eq!(layout(&rig), before, "{pane:?}");
    }
}

#[test]
fn escape_cancels_the_drag_of_an_icon() {
    let mut icons = beside();
    icons
        .apply(Action::MovePanel {
            panel: PaneId::Diff,
            to: craft_ui::docking::Target::NewDock {
                side: craft_ui::docking::Side::End,
            },
        })
        .expect("a column");
    let panel = PaneId::Diff;
    let iconic = true;
    let icon = Action::SetIconic { panel, iconic };
    icons.apply(icon).expect("icons");
    let mut rig = rig_with(&icons);
    focus_prompt(&mut rig);
    let is_stopped = run_turn(&mut rig);
    rig.steps(2);
    let before = layout(&rig);
    let buttons = rig.harness.query_all_by_role(Role::Button);
    let names: Vec<_> = buttons
        .filter_map(|it| it.accesskit_node().label())
        .collect();
    let name = names.iter().find(|name| name.starts_with("Diff"));
    let name = name.unwrap_or_else(|| panic!("no icon in {names:?}"));
    let icon = rig.harness.get_by_role_and_label(Role::Button, name).rect();
    drag_from(&mut rig, icon.center(), OUTSIDE);
    assert!(has_drag_label(&rig));

    frame(&mut rig, [press(Modifiers::NONE, Key::Escape)]);
    assert!(!has_drag_label(&rig));
    frame(&mut rig, [button(OUTSIDE, false)]);
    rig.steps(3);
    assert!(!is_stopped.load(Ordering::Relaxed));
    assert_eq!(rig.windows.open(), []);
    assert_eq!(layout(&rig), before);
}

#[test]
fn a_drop_on_the_top_edge_stays_beside_the_sidebar() {
    let mut rig = rig();
    let sidebar = tab_at(&rig, PaneId::Sessions);
    // The edge is the line along the top of the transcript's tabs.
    let title = rig.find_tab(PaneId::Messages).expect("a tab");
    let tab = rig.harness.get_by_role_and_label(Role::Tab, &title);
    let at = pos2(800.0, tab.rect().top() + 1.0);
    drag(&mut rig, PaneId::Diff, at);
    frame(&mut rig, [button(at, false)]);
    rig.steps(3);
    let diff = tab_at(&rig, PaneId::Diff);
    assert_eq!(diff.y, sidebar.y, "a row along the top");
    assert_eq!(tab_at(&rig, PaneId::Sessions), sidebar, "not above it");
    let chat = tab_at(&rig, PaneId::Messages);
    assert!(chat.y > diff.y + 100.0, "above the transcript");
    assert!((chat.x - diff.x).abs() < 40.0, "{chat} {diff}");
}

#[test]
fn a_tab_that_goes_away_ends_the_drag() {
    let mut rig = rig();
    drag(&mut rig, PaneId::Diff, OUTSIDE);
    assert!(has_drag_label(&rig));
    rig.app_mut().diff_pane.shown = false;
    rig.steps(2);
    assert!(!has_drag_label(&rig));
    frame(&mut rig, [button(OUTSIDE, false)]);
    rig.app_mut().diff_pane.shown = true;
    rig.steps(4);
    assert_eq!(rig.windows.open(), []);
    assert!(rig.is_docked(PaneId::Diff));
}

#[test]
fn a_drop_inside_moves_the_workflow_as_before() {
    let mut rig = rig();
    // On the right edge of the transcript.
    let at = pos2(1030.0, 300.0);
    drag(&mut rig, PaneId::Workflow, at);
    frame(&mut rig, [button(at, false)]);
    rig.steps(3);
    assert_eq!(rig.windows.open(), []);
    assert_eq!(layout(&rig).floating, []);
    for pane in [PaneId::Messages, PaneId::Workflow] {
        assert_eq!(rig.state_of(pane), PanelState::Front, "beside each other");
    }
}

#[test]
fn a_fixed_tab_stays_when_dropped_inside() {
    let mut rig = rig();
    let targets = [
        pos2(700.0, 300.0),
        tab_at(&rig, PaneId::Workflow),
        tab_at(&rig, PaneId::Tasks),
        pos2(1390.0, 300.0),
    ];
    for to in targets {
        let before = layout(&rig);
        drag(&mut rig, PaneId::Log, to);
        frame(&mut rig, [button(to, false)]);
        rig.steps(3);
        assert_eq!(layout(&rig), before, "{to}");

        // A touch loses the pointer with every release.
        drag(&mut rig, PaneId::Log, to);
        frame(&mut rig, [button(to, false), Event::PointerGone]);
        rig.steps(3);
        assert_eq!(layout(&rig), before, "{to}");
        assert!(rig.windows.open().is_empty(), "{to}");
    }
}

#[test]
fn the_left_group_cannot_be_dragged() {
    let mut rig = rig();
    let before = layout(&rig);
    // The bar after the last tab, and the band along the top of the tabs.
    let last = rig.find_tab(PaneId::Memory).expect("a tab");
    let last = rig.harness.get_by_role_and_label(Role::Tab, &last).rect();
    let sessions = tab_at(&rig, PaneId::Sessions);
    for from in [
        last.right_center() + vec2(4.0, 0.0),
        pos2(sessions.x, last.top() + 1.0),
    ] {
        for to in [pos2(700.0, 300.0), pos2(1390.0, 300.0), OUTSIDE] {
            drag_from(&mut rig, from, to);
            frame(&mut rig, [button(to, false)]);
            rig.steps(3);
            assert_eq!(layout(&rig), before, "{from} {to}");
            assert!(rig.windows.open().is_empty(), "{from} {to}");
        }
    }
}

#[test]
fn a_click_still_selects_a_fixed_tab() {
    let mut rig = rig();
    for pane in PaneId::LEFT_TABS {
        let at = tab_at(&rig, pane);
        frame(&mut rig, [Event::PointerMoved(at)]);
        frame(&mut rig, [button(at, true)]);
        frame(&mut rig, [button(at, false)]);
        rig.steps(2);
        assert_eq!(rig.state_of(pane), PanelState::Front, "{pane:?}");
    }
}

#[test]
fn a_fixed_group_has_no_entry_to_move_it() {
    // The menu of its drag bar opens with the keyboard.
    let mut rig = rig();
    let bars = rig.harness.query_all_by_label("Move tab group");
    let bar = bars.min_by(|a, b| a.rect().left().total_cmp(&b.rect().left()));
    bar.expect("the bar of the left group").focus();
    rig.steps(2);
    rig.press_with(Modifiers::NONE, Key::Enter);
    assert!(has_stock_menu(&rig));
    assert!(rig.harness.query_by_label("Move Group To").is_none());
}

#[test]
fn the_sidebar_cannot_be_floated() {
    let mut rig = rig();
    let before = layout(&rig);
    let to = pos2(700.0, 300.0);
    for modifiers in [Modifiers::NONE, CTRL] {
        frame(&mut rig, [Event::ModifiersChanged(modifiers)]);
        drag(&mut rig, PaneId::Sessions, to);
        let release = Event::PointerButton {
            pos: to,
            button: PointerButton::Primary,
            pressed: false,
            modifiers,
        };
        frame(&mut rig, [release]);
        rig.steps(3);
        assert_eq!(layout(&rig), before, "{modifiers:?}");
        assert_eq!(rig.windows.open(), [], "{modifiers:?}");
    }
}

#[test]
fn a_sidebar_that_was_saved_floating_is_docked() {
    let mut floating = default_layout();
    floating
        .apply(Action::MoveGroup {
            panel: PaneId::Sessions,
            to: craft_ui::docking::Target::Float {
                rect: Some([300.0, 200.0, 500.0, 400.0]),
            },
        })
        .expect("float");
    let docked = layout(&rig());
    assert_eq!(layout(&rig_with(&floating)), docked);
}

#[test]
fn sessions_can_be_dragged_out_and_the_others_stay() {
    let mut rig = rig();
    let before = layout(&rig);
    drag(&mut rig, PaneId::Sessions, OUTSIDE);
    assert!(has_drag_label(&rig));
    frame(&mut rig, [button(OUTSIDE, false)]);
    rig.steps(3);
    assert_eq!(rig.windows.open(), [viewport_id(PaneId::Sessions)]);
    assert!(!rig.is_docked(PaneId::Sessions));
    for pane in PaneId::LEFT_TABS {
        assert!(rig.is_docked(pane), "{pane:?}");
    }
    assert_eq!(layout(&rig).floating, []);
    rig.close_window(PaneId::Sessions);
    assert_eq!(layout(&rig), before);
}

// ------------------------------------------------- a pane that floats inside

/// The close button of a floating pane window.
const CLOSE_FLOATING: &str = "Close panel window";

#[test]
fn closing_a_floating_window_docks_what_is_in_it() {
    for start in [default_layout(), beside()] {
        for pane in [PaneId::Workflow, PaneId::SessionMap, PaneId::Diff] {
            let mut rig = rig_with(&start);
            frame(&mut rig, [Event::ModifiersChanged(CTRL)]);
            let to = pos2(700.0, 400.0);
            drag(&mut rig, pane, to);
            let place = rig.place_of(pane);
            let release = Event::PointerButton {
                pos: to,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: CTRL,
            };
            frame(&mut rig, [release]);
            frame(&mut rig, [Event::ModifiersChanged(Modifiers::NONE)]);
            rig.steps(3);
            assert_eq!(layout(&rig).floating.len(), 1, "{pane:?}");

            rig.harness.get_by_label(CLOSE_FLOATING).click();
            rig.steps(5);
            assert_eq!(layout(&rig).floating, [], "{pane:?}");
            assert_eq!(rig.place_of(pane), place, "{pane:?}");
            assert_eq!(rig.state_of(pane), PanelState::Front, "{pane:?}");
        }
    }
}

#[test]
fn a_window_that_was_saved_floating_can_be_closed_too() {
    let mut both = default_layout();
    let rect = [300.0, 200.0, 500.0, 400.0];
    let panel = PaneId::Workflow;
    both.apply(Action::Float { panel, rect }).expect("float");
    both.apply(Action::Move {
        panel: PaneId::Diff,
        anchor: panel,
        placement: craft_ui::docking::Placement::Tab { before: None },
    })
    .expect("join");
    let mut rig = rig_with(&both);
    assert_eq!(layout(&rig).floating.len(), 1);
    rig.harness.get_by_label(CLOSE_FLOATING).click();
    rig.steps(5);
    assert_eq!(layout(&rig).floating, []);
    assert!(rig.is_docked(PaneId::Workflow) && rig.is_docked(PaneId::Diff));
    assert!(rig.app().diff_pane.shown, "the diff stays open");
}

// ------------------------------------------------------------- the transcript

/// Drags the transcript out of the main window and lets go there.
fn drag_transcript_out(rig: &mut Rig) {
    drag(rig, PaneId::Messages, OUTSIDE);
    frame(rig, [button(OUTSIDE, false), Event::PointerGone]);
    rig.steps(3);
}

/// The window of the session `id`.
fn window_of(id: &str) -> ViewportId {
    viewport_id(WindowKey::Session(id.to_string()))
}

#[test]
fn the_transcript_can_be_dragged_out_and_its_tab_stays() {
    let mut rig = rig();
    let [_, id] = open_sessions(&mut rig, ["a", "b"]);
    let root = rig.harness.input_mut().viewports.entry(ViewportId::ROOT);
    let screen = egui::Rect::from_min_size(pos2(500.0, 200.0), vec2(1400.0, 900.0));
    root.or_default().inner_rect = Some(screen);
    let before = layout(&rig);
    drag(&mut rig, PaneId::Messages, OUTSIDE);
    assert!(has_drag_label(&rig));
    assert_eq!(rig.windows.open(), [], "not yet let go");
    frame(&mut rig, [button(OUTSIDE, false)]);
    rig.steps(3);
    let window = window_of(&id);
    assert_eq!(rig.windows.open(), [window]);
    assert_eq!(rig.windows.position(window), Some(pos2(420.0, 240.0)));
    assert!(rig.windows.has_label_with(window, "message of b"));
    assert_eq!(selected(&rig), Some(id));
    assert!(!has_drag_label(&rig));
    assert_eq!(layout(&rig), before, "the tab stays");
    assert!(rig.find_tab(PaneId::Messages).is_some());
    assert!(rig.harness.query_by_label(OWN_WINDOW_NOTE).is_some());

    // While the note is shown, it raises the window.
    rig.steps(5);
    rig.windows.commands(window);
    drag_transcript_out(&mut rig);
    assert_eq!(rig.windows.open(), [window]);
    assert_eq!(rig.times_raised(window), 1);
    assert_eq!(layout(&rig), before);
}

/// X11 and Windows do not report the release.
#[test]
fn leaving_the_window_with_the_transcript_opens_one() {
    let mut rig = rig();
    let [id] = open_sessions(&mut rig, ["a"]);
    let window = window_of(&id);
    drag(&mut rig, PaneId::Messages, pos2(2.0, 40.0));
    assert_eq!(rig.windows.open(), []);
    frame(&mut rig, [Event::PointerGone]);
    rig.steps(3);
    assert_eq!(rig.windows.open(), [window]);

    // The pointer comes back with the button still down for egui. The tab is still
    // there, but its drag is over.
    rig.steps(5);
    rig.windows.commands(window);
    frame(&mut rig, [Event::PointerMoved(pos2(700.0, 300.0))]);
    frame(&mut rig, [Event::PointerGone]);
    rig.steps(3);
    assert_eq!(rig.windows.open(), [window]);
    assert_eq!(rig.times_raised(window), 0);
}

#[test]
fn a_transcript_that_is_not_stored_yet_keeps_its_draft() {
    for (way, tear_off) in WAYS {
        let mut rig = rig();
        assert_eq!(selected(&rig), None);
        focus_prompt(&mut rig);
        rig.type_text("the draft");
        let picture = rig.dir.path().join("picture.png");
        rig.act(|app| app.session.pending_attachments.push(picture.clone()));
        tear_off(&mut rig);
        let id = selected(&rig).expect("it is stored");
        assert_eq!(rig.windows.open(), [window_of(&id)], "{way}");
        assert_eq!(draft(&rig, &id), "the draft", "{way}");
        let attached = view(&rig, &id, |view| view.pending_attachments.clone());
        assert_eq!(attached, [picture], "{way}");
    }
}

/// The ways in which a person gives the selected session a window.
const WAYS: [(&str, fn(&mut Rig)); 3] = [
    ("drag", drag_transcript_out),
    ("menu", choose_in_menu),
    ("palette", |rig| rig.run("window.transcript")),
];

fn choose_in_menu(rig: &mut Rig) {
    right_click(rig, PaneId::Messages);
    choose(rig);
}

#[test]
fn the_menu_and_the_palette_do_the_same() {
    for (way, tear_off) in WAYS {
        let mut rig = rig();
        let [_, id] = open_sessions(&mut rig, ["a", "b"]);
        let window = window_of(&id);
        let before = layout(&rig);
        tear_off(&mut rig);
        assert_eq!(rig.windows.open(), [window], "{way}");
        assert_eq!(layout(&rig), before, "{way}: the tab stays");
        assert_eq!(selected(&rig), Some(id), "{way}");
        assert!(rig.harness.query_by_label(OWN_WINDOW_NOTE).is_some());

        // While the note is shown, it raises the window.
        rig.steps(5);
        rig.windows.commands(window);
        tear_off(&mut rig);
        assert_eq!(rig.windows.open(), [window], "{way}");
        assert_eq!(rig.times_raised(window), 1, "{way}");
    }
}

/// The selected session is torn off, then the next one, and so on.
#[test]
fn several_transcripts_are_torn_off_in_turn() {
    for (first, second) in [(0, 1), (1, 2), (2, 0)] {
        let ways = [WAYS[first], WAYS[second]];
        let what = ways.map(|(way, _)| way).join(", ");
        let mut rig = rig();
        let [a, b, c] = open_sessions(&mut rig, ["a", "b", "c"]);
        for (id, (_, tear_off)) in [&a, &b].into_iter().zip(ways) {
            select(&mut rig, id);
            tear_off(&mut rig);
        }
        select(&mut rig, &c);
        let mut wanted = [&a, &b].map(|id| window_of(id));
        wanted.sort();
        let mut open = rig.windows.open();
        open.sort();
        assert_eq!(open, wanted, "{what}");
        assert!(rig.harness.query_by_label(OWN_WINDOW_NOTE).is_none());

        rig.type_in(WindowKey::Session(a.clone()), "in a");
        focus_prompt(&mut rig);
        rig.type_text("in c");
        rig.type_in(WindowKey::Session(b.clone()), "in b");
        let drafts = [&a, &b, &c].map(|id| draft(&rig, id));
        assert_eq!(drafts, ["in a", "in b", "in c"], "{what}");
    }
}

/// The transcript is in its window already, so the entry of the palette there goes to
/// its prompt, and does nothing to the session that is selected.
#[test]
fn the_palette_of_a_window_opens_no_other_window() {
    let mut rig = rig();
    let [a, _] = open_sessions(&mut rig, ["a", "b"]);
    let window = rig.tear_off_session(&a);
    rig.press_in(&window, CTRL, Key::P);
    rig.type_in(&window, "Move Transcript to Own Window");
    rig.press_in(&window, Modifiers::NONE, Key::Enter);
    assert!(rig.app().palette.is_none());
    assert_eq!(rig.windows.open(), [window_of(&a)]);
    assert!(rig.windows.is_focused(window_of(&a), PROMPT_LABEL));
}

fn show_shortcuts(rig: &mut Rig, _: &str) {
    rig.app_mut().show_shortcuts = true;
}

fn ask_permission(rig: &mut Rig, id: &str) {
    let request = PermissionRequest {
        id: "one".to_string(),
        session_id: id.to_string(),
        permission: "bash".to_string(),
        patterns: vec!["ls".to_string()],
        metadata: serde_json::Value::Null,
        tool_call_id: None,
    };
    rig.app_mut().session.permission_queue.push_back(request);
}

/// What can come up before the choice is made, unseen.
const IN_FRONT: [(&str, fn(&mut Rig, &str)); 2] =
    [("a dialog", show_shortcuts), ("a question", ask_permission)];

#[test]
fn no_window_opens_from_the_menu_or_the_palette_under_a_dialog() {
    for (what, come_up) in IN_FRONT {
        let mut rig = rig();
        let [id] = open_sessions(&mut rig, ["a"]);
        right_click(&mut rig, PaneId::Messages);
        come_up(&mut rig, &id);
        rig.harness.get_by_label(MOVE_TO_WINDOW).click();
        rig.steps(5);
        assert_eq!(rig.windows.open(), [], "{what}, menu");
        assert!(!is_open(&rig), "{what}");
    }
    for (what, come_up) in IN_FRONT {
        let mut rig = rig();
        let [id] = open_sessions(&mut rig, ["a"]);
        rig.press_with(CTRL, Key::P);
        rig.type_text("Move Transcript to Own Window");
        come_up(&mut rig, &id);
        rig.press_with(Modifiers::NONE, Key::Enter);
        rig.steps(5);
        assert_eq!(rig.windows.open(), [], "{what}, palette");
    }
}

/// A research list that nobody has seen yet goes along, and still waits.
#[test]
fn a_research_review_that_was_not_drawn_comes_up_in_the_window() {
    let mut rig = rig();
    let [id] = open_sessions(&mut rig, ["a"]);
    drag(&mut rig, PaneId::Messages, OUTSIDE);
    let waiting = PendingReview {
        name: "one".to_string(),
        topic: "topic".to_string(),
        plan: RecipePlan {
            kind: ResearchKind::Track,
            ranked_by: String::new(),
            alternatives: Vec::new(),
            also_seen: Vec::new(),
            item_kind: "kind".to_string(),
            properties: vec![Property::named("Version")],
        },
        // An edit would stop the clock.
        deadline: Some(Instant::now() + Duration::from_mins(5)),
        session_id: Some(id.clone()),
    };
    rig.app_mut().research_reviews.push(waiting.clone());
    frame(&mut rig, [button(OUTSIDE, false)]);
    // More than the screen waits for after a press.
    rig.steps(15);
    let window = window_of(&id);
    assert_eq!(rig.windows.open(), [window]);
    assert!(rig.windows.has_label(window, TRACK_TITLE));
    assert!(rig.harness.query_by_label(TRACK_TITLE).is_none());
    assert_eq!(rig.app().research_reviews, [waiting]);
}

#[test]
fn a_dialog_or_a_question_ends_the_drag_of_the_transcript() {
    for (what, come_up) in IN_FRONT {
        let mut rig = rig();
        let [id] = open_sessions(&mut rig, ["a"]);
        drag(&mut rig, PaneId::Messages, OUTSIDE);
        assert!(has_drag_label(&rig), "{what}");
        // Nobody has seen it when the button is let go.
        come_up(&mut rig, &id);
        frame(&mut rig, [button(OUTSIDE, false)]);
        rig.steps(3);
        assert_eq!(rig.windows.open(), [], "{what}");
        assert!(!rig.app().has_session_window(&id), "{what}");
    }
}

/// The sessions `a`, `b` and `c`, with `a` selected and a window for `c`, whose queue
/// can select `b`.
fn rig_that_can_switch() -> (Rig, [String; 3]) {
    let mut rig = rig();
    let ids = open_sessions(&mut rig, ["a", "b", "c"]);
    rig.tear_off_session(&ids[2]);
    select(&mut rig, &ids[0]);
    (rig, ids)
}

/// The person has taken hold of the session that was shown then, not of the one that
/// is selected before they let go.
#[test]
fn a_switch_ends_the_drag_of_the_transcript() {
    for is_drawn in [true, false] {
        let what = format!("drawn before the release: {is_drawn}");
        let (mut rig, [_, b, c]) = rig_that_can_switch();
        drag(&mut rig, PaneId::Messages, OUTSIDE);
        assert!(has_drag_label(&rig), "{what}");
        rig.run_in_window(&c, &[&format!("/session switch {b}")]);
        if is_drawn {
            frame(&mut rig, []);
            assert!(!has_drag_label(&rig), "{what}");
        }
        frame(&mut rig, [button(OUTSIDE, false)]);
        rig.steps(3);
        assert_eq!(selected(&rig), Some(b), "{what}");
        assert_eq!(rig.windows.open(), [window_of(&c)], "{what}");
    }
}

/// The same for the menu, whatever is chosen in it before it is seen to be closed.
#[test]
fn a_switch_closes_the_menu_of_the_transcript() {
    for is_drawn in [true, false] {
        for by_key in [true, false] {
            let what = format!("drawn before the choice: {is_drawn}, by key: {by_key}");
            let (mut rig, [_, b, c]) = rig_that_can_switch();
            right_click(&mut rig, PaneId::Messages);
            let entry = rig.harness.get_by_label(MOVE_TO_WINDOW).rect().center();
            rig.run_in_window(&c, &[&format!("/session switch {b}")]);
            if is_drawn {
                frame(&mut rig, []);
            }
            if by_key {
                frame(&mut rig, [press(Modifiers::NONE, Key::Enter)]);
            } else {
                frame(&mut rig, [Event::PointerMoved(entry)]);
                frame(&mut rig, [button(entry, true)]);
                frame(&mut rig, [button(entry, false)]);
            }
            rig.steps(5);
            assert_eq!(selected(&rig), Some(b), "{what}");
            assert_eq!(rig.windows.open(), [window_of(&c)], "{what}");
            assert!(!is_open(&rig), "{what}");
        }
    }
}

/// It is still the session that the person has taken hold of.
#[test]
fn a_session_that_is_stored_meanwhile_is_torn_off() {
    for by_menu in [true, false] {
        let mut rig = rig();
        focus_prompt(&mut rig);
        rig.type_text("the draft");
        if by_menu {
            right_click(&mut rig, PaneId::Messages);
        } else {
            drag(&mut rig, PaneId::Messages, OUTSIDE);
        }
        assert_eq!(selected(&rig), None);
        rig.act(|app| assert!(app.ensure_session()));
        frame(&mut rig, []);
        let id = selected(&rig).expect("it is stored");
        if by_menu {
            choose(&mut rig);
        } else {
            frame(&mut rig, [button(OUTSIDE, false)]);
            rig.steps(3);
        }
        assert_eq!(rig.windows.open(), [window_of(&id)], "menu: {by_menu}");
        assert_eq!(draft(&rig, &id), "the draft", "menu: {by_menu}");
        assert_eq!(selected(&rig), Some(id), "menu: {by_menu}");
    }
}

#[test]
fn the_transcript_cannot_be_moved_inside() {
    for start in [default_layout(), beside()] {
        let mut rig = rig_with(&start);
        open_sessions(&mut rig, ["a"]);
        let targets = [
            pos2(700.0, 300.0),
            tab_at(&rig, PaneId::Workflow),
            tab_at(&rig, PaneId::Tasks),
            pos2(1390.0, 300.0),
        ];
        for to in targets {
            let before = layout(&rig);
            drag(&mut rig, PaneId::Messages, to);
            frame(&mut rig, [button(to, false)]);
            rig.steps(3);
            assert_eq!(layout(&rig), before, "{to}");
            assert_eq!(rig.windows.open(), [], "{to}");
        }
    }
}

/// The bar of the transcript's tabs can be picked up and goes nowhere, as that of the
/// left column (`the_left_group_cannot_be_dragged`).
#[test]
fn the_group_of_the_transcript_stays() {
    for start in [default_layout(), beside()] {
        let mut rig = rig_with(&start);
        open_sessions(&mut rig, ["a"]);
        let tab = tab_at(&rig, PaneId::Messages);
        let bar_of = |rig: &Rig| {
            let bars = rig.harness.query_all_by_label("Move tab group");
            let mut centers = bars.map(|bar| bar.rect().center());
            centers.find(|bar| bar.x > tab.x).expect("a bar")
        };
        let before = layout(&rig);
        for to in [pos2(700.0, 300.0), pos2(1390.0, 300.0), OUTSIDE] {
            let from = bar_of(&rig);
            drag_from(&mut rig, from, to);
            let is_dragged = is_dragging::<PaneId>(&rig.harness.ctx, dock_id());
            assert!(is_dragged, "it can be picked up: {to}");
            assert!(!has_drag_label(&rig), "{to}");
            frame(&mut rig, [button(to, false)]);
            rig.steps(3);
            assert_eq!(layout(&rig), before, "{to}");
            assert_eq!(rig.windows.open(), [], "{to}");
        }
        // Nor does its menu, which opens with the keyboard, offer to move it.
        let bars = rig.harness.query_all_by_label("Move tab group");
        let mut bars = bars.filter(|bar| bar.rect().center().x > tab.x);
        bars.next().expect("a bar").focus();
        drop(bars);
        rig.steps(2);
        rig.press_with(Modifiers::NONE, Key::Enter);
        assert!(has_stock_menu(&rig));
        assert!(rig.harness.query_by_label("Move Group To").is_none());
    }
}
