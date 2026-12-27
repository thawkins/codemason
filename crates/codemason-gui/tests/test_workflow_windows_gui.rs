//! What the Workflow tab shows gets a window of its own, one workflow after another.

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
mod support;

use std::time::{Duration, Instant};

use codemason_agent::workflow::DisplayStatus;
use codemason_app_core::app::workflow_editor::{Answer, Question};
use codemason_app_core::app::{App, QuitWorkflowsAnswer};
use codemason_app_core::workflow_editor::{Edit, Selection};
use codemason_app_core::workflow_pane::WorkflowSide;
use codemason_gui::dialogs::confirm::QUIT_CONFIRM_TITLE;
use codemason_gui::dialogs::quit_workflows::{DISCARD_ALL, QUIT_WORKFLOWS_TITLE, SAVE_ALL};
use codemason_gui::dialogs::workflow_cancel::{CANCEL_RUN_TITLE, CONFIRM_CANCEL_RUN, KEEP_RUN};
use codemason_gui::dialogs::workflow_editor::{
    CANCEL, DISCARD, SAVING, START, START_TITLE, UNSAVED_TITLE,
};
use codemason_gui::dialogs::{ActiveDialog, active};
use codemason_gui::dock::PaneId;
use codemason_gui::dock_tabs::{LET_GO, MOVE_TO_WINDOW};
use codemason_gui::panel_windows::{WAITING, WindowKey, viewport_id};
use codemason_gui::panels::status_bar::QUIT_WAITS;
use codemason_gui::panels::workflow::CANCEL_RUN;
use codemason_gui::panels::workflow_editor::{NAME_LABEL, RUN, STEPS_LABEL, settings};
use craft_ui::docking::PanelState;
use egui::accesskit::Role;
use egui::{
    Event, Key, Modifiers, PointerButton, Pos2, UserAttentionType, ViewportCommand, ViewportId,
    pos2, vec2,
};
use egui_kittest::kittest::Queryable;
use rig::{CTRL, Rig, open_sessions, press, rig, select};

/// The card of the step of a stored workflow.
const CARD: &str = "build, command, ready";

/// What a window sends to call for a person when it does not get the focus.
const ATTENTION: ViewportCommand =
    ViewportCommand::RequestUserAttention(UserAttentionType::Informational);

/// Two workflows in windows, in the order of their names, and an empty main tab.
fn two_windows() -> (Rig, [WindowKey; 2]) {
    let mut rig = rig();
    rig.write_workflow("other");
    let windows = ["flow", "other"].map(|name| {
        rig.open_workflow(name);
        rig.tear_off_workflow()
    });
    (rig, windows)
}

/// The name of the workflow that is open in the main tab.
fn name_in_main(rig: &Rig) -> Option<String> {
    let app = rig.app();
    let document = app.workflow_editor.document.as_ref();
    document.map(|it| it.file().name.clone())
}

fn name_in(rig: &Rig, window: &WindowKey) -> String {
    rig.read_in(window, |document| document.file().name.clone())
}

fn description_in(rig: &Rig, window: &WindowKey) -> String {
    rig.read_in(window, |document| document.workflow().description.clone())
}

fn selection_in(rig: &Rig, window: &WindowKey) -> Selection {
    rig.read_in(window, |document| document.selection().clone())
}

/// Changes the description in `window`, so that there are unsaved changes.
fn describe(rig: &Rig, window: &WindowKey, text: &str) {
    let edit = Edit::SetDescription(text.to_string());
    rig.in_workflow(window, |app| {
        assert!(app.change_workflow(|document| document.edit(&edit, None)));
    });
}

/// Types `text` at the end of the description in `window`.
fn type_description(rig: &mut Rig, window: &WindowKey, text: &str) {
    rig.click_in(window, settings::DESCRIPTION);
    rig.press_in(window, CTRL, Key::End);
    rig.type_in(window, text);
}

/// How wide the card is drawn in `window`, which changes with the zoom.
fn card_width(rig: &Rig, window: &WindowKey) -> f32 {
    let rect = (rig.windows).rect(viewport_id(window), Role::Button, CARD);
    rect.width()
}

/// Zooms the graph in `window` with the pointer over the card.
fn zoom_in(rig: &mut Rig, window: &WindowKey, factor: f32) {
    let id = viewport_id(window);
    let at = rig.windows.rect(id, Role::Button, CARD).center();
    rig.windows.push(id, Event::PointerMoved(at));
    rig.steps(2);
    rig.windows.push(id, Event::Zoom(factor));
    rig.steps(3);
}

#[track_caller]
fn assert_same_width(a: f32, b: f32) {
    assert!((a - b).abs() < 1.0, "{a} and {b}");
}

// ----------------------------------------------------------------- tearing off

/// The tab of the workflow in the main window.
fn tab_center(rig: &Rig) -> Pos2 {
    let title = rig.find_tab(PaneId::Workflow).expect("a tab");
    let tab = rig.harness.get_by_role_and_label(Role::Tab, &title);
    tab.rect().center()
}

fn drag_out(rig: &mut Rig) {
    let outside = pos2(-80.0, 40.0);
    let from = tab_center(rig);
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    for event in [
        Event::PointerMoved(from),
        button(from, true),
        Event::PointerMoved(from + vec2(12.0, 6.0)),
        Event::PointerMoved(outside),
    ] {
        rig.harness.event(event);
        rig.steps(2);
    }
    assert!(rig.harness.query_by_label(LET_GO).is_some());
    rig.harness.event(button(outside, false));
    rig.steps(3);
    rig.harness.event(Event::PointerGone);
    rig.steps(3);
    assert!(rig.harness.query_by_label(LET_GO).is_none());
}

fn choose_in_menu(rig: &mut Rig) {
    let title = rig.find_tab(PaneId::Workflow).expect("a tab");
    let tab = rig.harness.get_by_role_and_label(Role::Tab, &title);
    tab.click_secondary();
    rig.steps(4);
    rig.harness.get_by_label(MOVE_TO_WINDOW).click();
    rig.steps(5);
}

fn choose_in_palette(rig: &mut Rig) {
    rig.run("window.workflow");
}

type TearOffWay = (&'static str, fn(&mut Rig));

const WAYS: [TearOffWay; 3] = [
    ("drag", drag_out),
    ("menu", choose_in_menu),
    ("palette", choose_in_palette),
];

#[test]
fn two_workflows_are_torn_off_one_after_the_other() {
    for (way, tear_off) in WAYS {
        let mut rig = rig();
        rig.write_workflow("other");
        let place = rig.place_of(PaneId::Workflow);
        let windows = ["flow", "other"].map(|name| {
            rig.open_workflow(name);
            tear_off(&mut rig);
            assert_eq!(name_in_main(&rig), None, "{way}: the tab is empty");
            assert_eq!(rig.place_of(PaneId::Workflow), place, "{way}: and stays");
            rig.last_workflow_window()
        });
        assert_ne!(windows[0], windows[1], "{way}");
        assert_eq!(rig.windows.open().len(), 2, "{way}");
        for (window, name) in windows.iter().zip(["flow", "other"]) {
            assert_eq!(name_in(&rig, window), name, "{way}");
            let id = viewport_id(window);
            assert_eq!(rig.windows.title(id), format!("codemason - {name}"));
            assert!(rig.windows.is_focused(id, STEPS_LABEL), "{way}: {name}");
        }
    }
}

#[test]
fn an_empty_tab_gets_a_window_that_just_closes() {
    let mut rig = rig();
    rig.run("window.workflow");
    let window = rig.last_workflow_window();
    let id = viewport_id(&window);
    rig.wait_for_list_in(&window);
    assert_eq!(rig.windows.open(), [id]);
    assert_eq!(rig.windows.title(id), "codemason - Workflow");
    assert!(rig.windows.has_label(id, NAME_LABEL));
    rig.close_window(&window);
    assert_eq!(rig.windows.open(), []);
    assert_eq!(rig.app().workflow_windows(), []);
}

// ------------------------------------------------- what stays with each workflow

#[test]
fn each_window_keeps_its_zoom_and_selection() {
    let (mut rig, [a, b]) = two_windows();
    let start = card_width(&rig, &b);
    zoom_in(&mut rig, &a, 0.6);
    let zoomed = card_width(&rig, &a);
    assert!(zoomed < start * 0.8, "{zoomed} of {start}");
    assert_same_width(card_width(&rig, &b), start);

    rig.click_button_in(&a, CARD);
    assert!(matches!(selection_in(&rig, &a), Selection::Step(_)));
    assert!(!matches!(selection_in(&rig, &b), Selection::Step(_)));
    // A third one in the main tab, which is drawn between the two.
    rig.write_workflow("third");
    rig.open_workflow("third");
    for window in [&a, &b] {
        rig.windows.push(viewport_id(window), Event::PointerGone);
        rig.steps(2);
    }
    assert_same_width(card_width(&rig, &a), zoomed);
    assert_same_width(card_width(&rig, &b), start);
    assert!(matches!(selection_in(&rig, &a), Selection::Step(_)));
}

#[test]
fn typing_in_one_changes_only_that_one() {
    let (mut rig, [a, b]) = two_windows();
    rig.write_workflow("third");
    rig.open_workflow("third");
    type_description(&mut rig, &a, "one");
    type_description(&mut rig, &b, "two");
    rig.type_in(&a, " more");
    assert_eq!(description_in(&rig, &a), "one more");
    assert_eq!(description_in(&rig, &b), "two");
    assert_eq!(rig.document().workflow().description, "");
    assert_eq!(rig.app().session.input, "", "the prompt gets nothing");
}

/// What is typed in a field and not in the document yet stays with its workflow.
#[test]
fn a_typed_name_moves_with_its_workflow() {
    let mut rig = rig();
    rig.run("window.workflow");
    let a = rig.last_workflow_window();
    rig.wait_for_list_in(&a);
    rig.click_in(&a, NAME_LABEL);
    rig.type_in(&a, "mine");
    let name = |rig: &Rig, window: &WindowKey| {
        (rig.windows).value(viewport_id(window), Role::TextInput, NAME_LABEL)
    };
    assert_eq!(name(&rig, &a).as_deref(), Some("mine"));
    let b = rig.tear_off_workflow();
    rig.wait_for_list_in(&b);
    assert_eq!(name(&rig, &b).unwrap_or_default(), "");
    assert_eq!(name(&rig, &a).as_deref(), Some("mine"));
}

#[test]
fn undo_acts_in_the_window_with_the_keyboard() {
    let (mut rig, [a, b]) = two_windows();
    describe(&rig, &a, "one");
    describe(&rig, &b, "two");
    rig.steps(3);
    rig.press_in(&a, CTRL, Key::Z);
    assert_eq!(description_in(&rig, &a), "");
    assert_eq!(description_in(&rig, &b), "two");
    rig.press_in(&b, CTRL, Key::Z);
    assert_eq!(description_in(&rig, &b), "");
    rig.press_in(&a, CTRL | Modifiers::SHIFT, Key::Z);
    assert_eq!(description_in(&rig, &a), "one");
    assert_eq!(description_in(&rig, &b), "");
}

#[test]
fn closing_brings_it_back_with_its_zoom() {
    let mut rig = rig();
    rig.open_flow();
    let window = rig.tear_off_workflow();
    let start = card_width(&rig, &window);
    zoom_in(&mut rig, &window, 0.6);
    let zoomed = card_width(&rig, &window);
    assert!(zoomed < start * 0.8, "{zoomed} of {start}");
    describe(&rig, &window, "changed");

    rig.close_window(&window);
    assert_eq!(rig.windows.open(), []);
    assert_eq!(name_in_main(&rig).as_deref(), Some("flow"));
    assert_eq!(rig.document().workflow().description, "changed");
    assert_eq!(rig.state_of(PaneId::Workflow), PanelState::Front);
    let card = rig.harness.get_by_role_and_label(Role::Button, CARD);
    assert_same_width(card.rect().width(), zoomed);

    // And out again.
    let again = rig.tear_off_workflow();
    assert_eq!(again, window, "it is the same workflow");
    assert_same_width(card_width(&rig, &again), zoomed);
}

/// With a workflow in the main tab, a window with changes asks before it goes, and
/// one without goes.
#[test]
fn a_window_that_asks_stays() {
    let (mut rig, [a, b]) = two_windows();
    rig.write_workflow("third");
    rig.open_workflow("third");
    describe(&rig, &a, "changed");
    rig.steps(3);
    rig.windows.commands(viewport_id(&a));
    rig.close_window(&a);
    let commands = rig.windows.commands(viewport_id(&a));
    assert!(commands.contains(&ViewportCommand::CancelClose));
    let asks = rig.in_workflow(&a, |app| {
        matches!(app.workflow_editor.question, Some(Question::Unsaved(_)))
    });
    assert!(asks);
    let title = rig.windows.title(viewport_id(&a));
    assert_eq!(title, "codemason - flow* (answer needed)");
    assert!(!rig.windows.has_label(viewport_id(&a), WAITING));
    // Only that window is stopped.
    assert!(!rig.windows.has_label(viewport_id(&b), WAITING));

    rig.close_window(&b);
    assert_eq!(rig.windows.open(), [viewport_id(&a)]);
    assert_eq!(name_in_main(&rig).as_deref(), Some("third"));
}

/// The question of a window calls for that window and stops no other. Until it is
/// answered, no key goes to the editor or past the question.
#[test]
fn a_question_of_a_window_stops_only_that_window() {
    let (mut rig, [a, b]) = two_windows();
    let ids = [&a, &b].map(viewport_id);
    rig.windows.set_focused(ids[0], false);
    rig.steps(10);
    for id in [ids[0], ids[1], ViewportId::ROOT] {
        rig.windows.commands(id);
    }
    rig.in_workflow(&a, |app| app.run_edited_workflow());
    rig.harness.ctx.request_repaint();
    let asks = |app: &mut App| app.workflow_question().is_some();
    rig.step_until_in(&a, "it asks", asks);
    rig.steps(10);
    let commands = rig.windows.commands(ids[0]);
    assert!(commands.contains(&ATTENTION), "{commands:?}");
    for id in [ids[1], ViewportId::ROOT] {
        let commands = rig.windows.commands(id);
        assert!(!commands.contains(&ViewportCommand::Focus), "{commands:?}");
        assert!(!commands.contains(&ATTENTION), "{commands:?}");
    }
    let title = "codemason - flow (answer needed)";
    assert_eq!(rig.windows.title(ids[0]), title);

    let before = rig.read_in(&a, |document| document.text().to_string());
    for (modifiers, key) in [
        (Modifiers::NONE, Key::Delete),
        (Modifiers::NONE, Key::Y),
        (CTRL, Key::P),
        (Modifiers::ALT, Key::Num1),
    ] {
        rig.press_in(&a, modifiers, key);
    }
    assert!(rig.in_workflow(&a, asks), "nothing has answered it");
    assert_eq!(
        rig.read_in(&a, |document| document.text().to_string()),
        before
    );
    assert!(rig.app().palette.is_none());

    for id in ids {
        assert!(!rig.windows.has_label(id, WAITING));
    }
    type_description(&mut rig, &b, "typed");
    assert_eq!(description_in(&rig, &b), "typed");
    rig.press_with(Modifiers::ALT, Key::Num1);
    rig.type_text("draft");
    assert_eq!(rig.app().session.input, "draft");
}

/// One of the main tab stops every window, as every dialog there.
#[test]
fn a_question_of_the_main_tab_stops_the_windows() {
    let (mut rig, [a, _]) = two_windows();
    describe(&rig, &a, "kept");
    rig.write_workflow("third");
    rig.open_workflow("third");
    rig.times_raised(ViewportId::ROOT);
    rig.act(App::run_edited_workflow);
    rig.step_until("it asks", |app| app.workflow_question().is_some());
    // The person is working in a window.
    assert_eq!(rig.times_raised(ViewportId::ROOT), 1);
    assert!(rig.windows.has_label(viewport_id(&a), WAITING));
    rig.press_in(&a, CTRL, Key::Z);
    rig.type_in(&a, "x");
    assert_eq!(description_in(&rig, &a), "kept");
    assert!(rig.app().workflow_question().is_some());
}

/// Also while the answer is carried out, as the dialog is still there then.
#[test]
fn an_answer_of_the_main_tab_stops_the_windows_until_it_is_done() {
    let (mut rig, [a, _]) = two_windows();
    let id = viewport_id(&a);
    describe(&rig, &a, "kept");
    rig.write_workflow("third");
    rig.write_workflow("fourth");
    rig.open_workflow("third");
    rig.windows.click_role(id, Role::Button, CARD);
    rig.steps(3);
    assert_eq!(selection_in(&rig, &a), Selection::Step("build".to_string()));
    rig.act(|app| {
        let edit = Edit::SetDescription("to be saved".to_string());
        assert!(app.change_workflow(|document| document.edit(&edit, None)));
        app.edit_workflow("fourth".to_string());
    });
    rig.step_until("it asks", |app| app.workflow_question().is_some());
    rig.act(|app| app.answer_workflow_question(Answer::Save));
    // Only the window is drawn, so nothing adopts the save meanwhile.
    for key in [press(Modifiers::NONE, Key::Delete), press(CTRL, Key::Z)] {
        rig.windows.push(id, key);
        for _ in 0..3 {
            rig.windows.draw_waiting(&rig.harness.ctx, 0.25);
        }
        let is_busy = rig.app().workflow_question().map(|asked| asked.is_busy);
        assert_eq!(is_busy, Some(true));
        assert!(rig.windows.has_label(id, WAITING));
        assert_eq!(description_in(&rig, &a), "kept");
        assert!(rig.windows.has_label(id, CARD));
    }

    // Afterwards the same key works again.
    rig.step_until("it is saved", |app| app.workflow_question().is_none());
    rig.windows.click_role(id, Role::Button, CARD);
    rig.steps(3);
    rig.press_in(&a, CTRL, Key::Z);
    assert_ne!(description_in(&rig, &a), "kept");
}

// -------------------------------------------------------------- title and calls

#[test]
fn the_title_follows_a_change_and_another_file() {
    let mut rig = rig();
    rig.open_flow();
    let window = rig.tear_off_workflow();
    let id = viewport_id(&window);
    assert_eq!(rig.windows.title(id), "codemason - flow");
    describe(&rig, &window, "changed");
    rig.harness.ctx.request_repaint();
    rig.steps(3);
    assert_eq!(rig.windows.title(id), "codemason - flow*");
    // Another file in the same window has another name.
    rig.write_workflow("other");
    rig.press_in(&window, CTRL, Key::Z);
    rig.in_workflow(&window, |app| app.edit_workflow("other".to_string()));
    let deadline = Instant::now() + Duration::from_secs(30);
    while rig.windows.title(id) != "codemason - other" {
        assert!(Instant::now() < deadline, "{}", rig.windows.title(id));
        std::thread::sleep(Duration::from_millis(5));
        rig.steps(1);
    }
}

#[test]
fn a_window_comes_to_the_front_for_a_file_that_it_has() {
    let (mut rig, [a, b]) = two_windows();
    let ids = [&a, &b].map(viewport_id);
    for id in ids {
        rig.windows.set_focused(id, false);
        rig.steps(3);
        rig.windows.commands(id);
    }
    rig.act(|app| app.edit_workflow("flow".to_string()));
    rig.steps(10);
    assert_eq!(rig.times_raised(ids[0]), 1);
    assert_eq!(rig.times_raised(ids[1]), 0);
    assert_eq!(name_in_main(&rig), None, "it is open once");
    assert!(rig.windows.is_focused(ids[0], STEPS_LABEL));
}

/// What comes up by itself does not take the keyboard from a person.
#[test]
fn a_window_that_nobody_asked_for_calls_for_attention() {
    let (mut rig, [a, b]) = two_windows();
    let ids = [&a, &b].map(viewport_id);
    for id in ids {
        rig.windows.set_focused(id, false);
    }
    rig.steps(10);
    for id in ids {
        rig.windows.commands(id);
    }
    rig.in_workflow(&a, |app| app.workflow_pane.raise = true);
    rig.harness.ctx.request_repaint();
    rig.steps(10);
    let commands = rig.windows.commands(ids[0]);
    assert!(commands.contains(&ATTENTION), "{commands:?}");
    assert!(!commands.contains(&ViewportCommand::Focus), "{commands:?}");
    assert!(!rig.windows.commands(ids[1]).contains(&ATTENTION));
}

/// Lets a question come up in a window that has the focus by its last frame, while the
/// main window is not drawn. That frame has found the question.
fn ask_without_main() -> (Rig, ViewportId) {
    let (mut rig, [a, b]) = two_windows();
    let id = viewport_id(&a);
    rig.windows.set_focused(viewport_id(&b), false);
    rig.windows.set_focused(id, true);
    rig.steps(10);
    rig.wait_without_main();
    rig.windows.commands(id);
    rig.in_workflow(&a, App::run_edited_workflow);
    let deadline = Instant::now() + Duration::from_secs(30);
    while rig.in_workflow(&a, |app| app.workflow_question().is_none()) {
        assert!(Instant::now() < deadline, "it never asks");
        std::thread::sleep(Duration::from_millis(5));
        rig.harness.ctx.request_repaint_of(ViewportId::ROOT);
        rig.wait_hidden();
    }
    // One frame finds the question, and still has the focus.
    rig.windows.draw_waiting(&rig.harness.ctx, 0.0);
    (rig, id)
}

/// How often the window of [`ask_without_main`] calls for a person; `keeps_focus` says
/// whether it still has the focus after that frame.
fn calls_without_main(keeps_focus: bool) -> usize {
    let (mut rig, id) = ask_without_main();
    rig.windows.set_focused(id, keeps_focus);
    // Nothing but the wait itself wakes the app.
    for _ in 0..3 {
        rig.wait_without_main();
    }
    let commands = rig.windows.commands(id);
    assert!(!commands.contains(&ViewportCommand::Focus), "{commands:?}");
    assert_sleeps(&mut rig, &[id]);
    commands.iter().filter(|it| **it == ATTENTION).count()
}

#[test]
fn a_window_that_a_person_has_just_left_calls_for_attention() {
    assert_eq!(calls_without_main(false), 1);
}

#[test]
fn a_window_that_keeps_the_focus_does_not_call() {
    assert_eq!(calls_without_main(true), 0);
}

/// The window waits to see whether it has kept the focus. A dialog that comes up
/// meanwhile does not bring the main window in front of the other program.
#[test]
fn a_dialog_after_a_call_does_not_raise_the_main_window() {
    let (mut rig, id) = ask_without_main();
    rig.windows.set_focused(id, false);
    // It says that it has lost the focus, and the wait goes on.
    rig.windows.draw_waiting(&rig.harness.ctx, 0.0);
    rig.windows.commands(ViewportId::ROOT);
    rig.act(|app| app.quit_confirm_open = true);
    for _ in 0..3 {
        rig.wait_without_main();
    }
    assert_eq!(rig.times_raised(ViewportId::ROOT), 0);
    let commands = rig.windows.commands(id);
    let calls = commands.iter().filter(|it| **it == ATTENTION).count();
    assert_eq!(calls, 1, "{commands:?}");
}

#[test]
fn alt_2_goes_to_the_main_tab() {
    let (mut rig, [a, _]) = two_windows();
    rig.press_with(Modifiers::ALT, Key::Num1);
    rig.times_raised(viewport_id(&a));
    rig.times_raised(ViewportId::ROOT);
    rig.press_in(&a, Modifiers::ALT, Key::Num2);
    assert_eq!(rig.state_of(PaneId::Workflow), PanelState::Front);
    assert_eq!(rig.times_raised(ViewportId::ROOT), 1);
    assert_eq!(rig.times_raised(viewport_id(&a)), 0);
}

// ----------------------------------------------------------- bringing them back

#[test]
fn bring_all_back_leaves_workflows_that_would_be_closed() {
    let (mut rig, [a, b]) = two_windows();
    rig.tear_off(PaneId::Log);
    describe(&rig, &a, "changed");
    rig.run("window.bring_back");
    // The last one has the room of the main tab.
    assert_eq!(name_in_main(&rig).as_deref(), Some("other"));
    assert_eq!(rig.windows.open(), [viewport_id(&a)]);
    assert!(rig.is_docked(PaneId::Log));
    assert_eq!(rig.app().status, "1 workflow stays in its own window");
    assert_eq!(description_in(&rig, &a), "changed");

    // Now the tab is full: nothing moves, and nothing is asked.
    let c = rig.tear_off_workflow();
    assert_eq!(c, b);
    rig.write_workflow("third");
    rig.open_workflow("third");
    rig.run("window.bring_back");
    assert_eq!(name_in_main(&rig).as_deref(), Some("third"));
    assert_eq!(rig.windows.open().len(), 2);
    assert_eq!(rig.app().status, "2 workflows stay in their own windows");
    for window in [&a, &b] {
        assert!(rig.in_workflow(window, |app| app.workflow_question().is_none()));
    }
}

// ------------------------------------------------------ without the main window

/// Nobody does anything and the main window is not drawn, so `ids` are not either.
#[track_caller]
fn assert_sleeps(rig: &mut Rig, ids: &[ViewportId]) {
    // The cursor of a text field that has the keyboard may blink.
    let ctx = rig.harness.ctx.clone();
    ctx.all_styles_mut(|style| style.visuals.text_cursor.blink = false);
    let deadline = Instant::now() + Duration::from_secs(30);
    while rig.app().has_pending_work() {
        assert!(Instant::now() < deadline, "work never ends");
        std::thread::sleep(Duration::from_millis(5));
        rig.wait_without_main();
    }
    // Something that was still due, such as an animation, may end first.
    let frames =
        |rig: &Rig| -> Vec<usize> { ids.iter().map(|id| rig.windows.frames(*id)).collect() };
    let mut quiet = 0;
    for _ in 0..30 {
        let before = frames(rig);
        rig.wait_without_main();
        quiet = if frames(rig) == before { quiet + 1 } else { 0 };
        if quiet == 5 {
            return;
        }
    }
    panic!("they are drawn on and on");
}

#[test]
fn a_window_goes_on_while_the_main_one_is_minimized() {
    let (mut rig, [a, b]) = two_windows();
    let ids = [&a, &b].map(viewport_id);
    rig.wait_without_main();
    for id in ids {
        rig.windows.commands(id);
    }
    // Typing, and the title with it.
    rig.windows.click(ids[0], settings::DESCRIPTION);
    rig.wait_without_main();
    rig.windows.push(ids[0], Event::Text("typed".to_string()));
    rig.wait_without_main();
    rig.wait_without_main();
    assert_eq!(description_in(&rig, &a), "typed");
    let title = ViewportCommand::Title("codemason - flow*".to_string());
    assert!(rig.windows.commands(ids[0]).contains(&title));

    // A request.
    rig.windows.set_focused(ids[1], false);
    rig.wait_without_main();
    rig.windows.commands(ids[1]);
    rig.act(|app| app.edit_workflow("other".to_string()));
    rig.harness.ctx.request_repaint_of(ViewportId::ROOT);
    let deadline = Instant::now() + Duration::from_secs(30);
    while rig.times_raised(ids[1]) == 0 {
        assert!(Instant::now() < deadline, "it is not raised");
        std::thread::sleep(Duration::from_millis(5));
        rig.wait_without_main();
    }

    // Closing: out of sight now, and in the main tab at once.
    rig.windows.commands(ids[0]);
    rig.windows.ask_to_close(ids[0]);
    rig.wait_without_main();
    rig.wait_without_main();
    let commands = rig.windows.commands(ids[0]);
    let minimized = ViewportCommand::Minimized(true);
    let count = commands.iter().filter(|it| **it == minimized).count();
    assert_eq!(count, 1, "{commands:?}");
    assert_eq!(name_in_main(&rig).as_deref(), Some("flow"));
    assert_sleeps(&mut rig, &ids);
    rig.steps(3);
    assert_eq!(rig.windows.open(), [ids[1]]);
    assert_eq!(rig.state_of(PaneId::Workflow), PanelState::Front);
    assert_eq!(rig.document().workflow().description, "typed");
}

#[test]
fn idle_workflow_windows_draw_nothing() {
    let (mut rig, windows) = two_windows();
    let ids = windows.map(viewport_id);
    // The cursor of a text field that has the keyboard may blink.
    let ctx = rig.harness.ctx.clone();
    ctx.all_styles_mut(|style| style.visuals.text_cursor.blink = false);
    let deadline = Instant::now() + Duration::from_secs(30);
    while rig.app().has_pending_work() {
        assert!(Instant::now() < deadline, "work never ends");
        std::thread::sleep(Duration::from_millis(5));
        rig.steps(1);
    }
    rig.steps(20);
    for _ in 0..3 {
        rig.wait_without_main();
    }
    let frames = |rig: &Rig| ids.map(|id| rig.windows.frames(id));
    let before = frames(&rig);
    for _ in 0..5 {
        rig.wait_without_main();
    }
    assert_eq!(frames(&rig), before, "they are drawn on and on");
    // Nor do they wake the main one.
    let ran: usize = (0..5).map(|_| rig.wait_hidden()).sum();
    assert_eq!(ran, 0, "the main window is woken");
}

/// Work that a press in a window starts is adopted, and seen, without another event.
#[test]
fn work_started_in_a_window_wakes_the_app() {
    let (mut rig, [a, _]) = two_windows();
    describe(&rig, &a, "changed");
    rig.steps(3);
    // Until nothing else wakes the main window.
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut quiet = 0;
    while quiet < 5 {
        assert!(Instant::now() < deadline, "it never rests");
        std::thread::sleep(Duration::from_millis(5));
        rig.wait_without_main();
        quiet = if rig.wait_hidden() == 0 { quiet + 1 } else { 0 };
    }
    rig.windows.push(viewport_id(&a), press(CTRL, Key::S));
    // Only the window is drawn.
    rig.windows.draw_waiting(&rig.harness.ctx, 0.0);
    assert!(rig.wait_hidden() > 0, "the main window is not woken");
    let deadline = Instant::now() + Duration::from_secs(30);
    while rig.in_workflow(&a, |app| app.workflow_editor.has_unsaved_changes()) {
        assert!(Instant::now() < deadline, "never saved");
        std::thread::sleep(Duration::from_millis(5));
        rig.wait_without_main();
    }
    rig.wait_without_main();
    let file = rig.dir.path().join(".codemason/workflows/flow.json");
    let text = std::fs::read_to_string(file).expect("file");
    assert!(text.contains("changed"), "{text}");
}

// -------------------------------------------------------------------- sessions

#[test]
fn selecting_a_session_changes_only_the_main_tab() {
    let (mut rig, [a, _]) = two_windows();
    let [one, two] = open_sessions(&mut rig, ["one", "two"]);
    let folder = rig.dir.path().join("elsewhere");
    let flows = folder.join(".codemason/workflows");
    std::fs::create_dir_all(&flows).expect("folder");
    std::fs::copy(
        rig.dir.path().join(".codemason/workflows/flow.json"),
        flows.join("only_here.json"),
    )
    .expect("copy");
    let mut elsewhere = String::new();
    rig.act(|app| {
        app.open_new_session_in(folder.clone()).expect("session");
        elsewhere = app.session.session_id.clone().expect("id");
    });
    rig.run("view.workflow");
    let has = |app: &App, name: &str| {
        let found = &app.workflow_editor.found;
        found.iter().any(|it| it.name == name)
    };
    rig.step_until("it lists the other folder", |app| has(app, "only_here"));
    select(&mut rig, &one);
    rig.run("view.workflow");
    rig.step_until("it lists the project", |app| has(app, "other"));
    describe(&rig, &a, "kept");
    for id in [&two, &elsewhere, &one] {
        select(&mut rig, id);
        assert_eq!(name_in(&rig, &a), "flow");
        assert_eq!(description_in(&rig, &a), "kept");
        let title = rig.windows.title(viewport_id(&a));
        assert_eq!(title, "codemason - flow*");
        assert_eq!(rig.windows.open().len(), 2);
    }
}

#[test]
fn a_workflow_torn_off_in_a_new_session_can_still_run_after_another_is_selected() {
    let mut rig = rig();
    assert_eq!(rig::selected(&rig), None, "it is not stored yet");
    rig.open_flow();
    let window = rig.tear_off_workflow();
    let home = rig::selected(&rig);
    assert!(home.is_some(), "it is stored now");
    let [other] = open_sessions(&mut rig, ["other"]);
    assert_eq!(rig::selected(&rig), Some(other));
    rig.click_button_in(&window, RUN);
    let deadline = Instant::now() + Duration::from_secs(30);
    let asks_to_start = |rig: &Rig| {
        rig.in_workflow(&window, |app| {
            assert_eq!(app.workflow_editor.error, None);
            matches!(app.workflow_editor.question, Some(Question::Start { .. }))
        })
    };
    while !asks_to_start(&rig) {
        assert!(Instant::now() < deadline, "it never asks");
        std::thread::sleep(Duration::from_millis(5));
        rig.steps(1);
    }
    let start = codemason_app_core::app::workflow_editor::Answer::Start;
    rig.in_workflow(&window, |app| app.answer_workflow_question(start));
    // The run is shown in the window, not in the main tab.
    while rig.in_workflow(&window, |app| app.workflow_side != WorkflowSide::Run) {
        rig.in_workflow(&window, |app| {
            assert_eq!(app.workflow_editor.error, None, "it is not refused");
        });
        assert!(Instant::now() < deadline, "it never starts");
        std::thread::sleep(Duration::from_millis(5));
        rig.steps(1);
    }
    assert_eq!(rig.app().workflow_side, WorkflowSide::Edit);
}

// ---------------------------------------------- the questions of a window, in it

/// [`two_windows`] with a workflow in the main tab, so that a window with changes has
/// to ask before it closes.
fn two_windows_and_a_tab() -> (Rig, [WindowKey; 2]) {
    let (mut rig, windows) = two_windows();
    rig.write_workflow("third");
    rig.open_workflow("third");
    (rig, windows)
}

/// Changes the workflow of `window` and tries to close it, so that it asks.
fn ask_to_close(rig: &mut Rig, window: &WindowKey) {
    describe(rig, window, "changed");
    rig.close_window(window);
    assert!(asks(rig, window));
}

/// Whether the workflow of `window` asks something.
fn asks(rig: &Rig, window: &WindowKey) -> bool {
    rig.in_workflow(window, |app| app.workflow_question().is_some())
}

fn main_asks(rig: &Rig, title: &str) -> bool {
    let dialog = rig.harness.query_by_role_and_label(Role::Dialog, title);
    dialog.is_some()
}

/// Whether `window` shows the dialog with this title.
fn shows(rig: &Rig, window: &WindowKey, title: &str) -> bool {
    (rig.windows).has_role(viewport_id(window), Role::Dialog, title)
}

/// Where the dialog with this title is: in the main window, and in each of `windows`.
fn places(rig: &Rig, windows: [&WindowKey; 2], title: &str) -> [bool; 3] {
    let [a, b] = windows.map(|it| shows(rig, it, title));
    [main_asks(rig, title), a, b]
}

/// Where the note `text` is that a dialog is open elsewhere, as in [`places`].
fn waits(rig: &Rig, windows: [&WindowKey; 2], text: &str) -> [bool; 3] {
    let [a, b] = windows.map(|it| rig.windows.has_label(viewport_id(it), text));
    [rig.harness.query_by_label(text).is_some(), a, b]
}

/// A click at `pos`, as events of one frame.
fn click(pos: Pos2) -> [Event; 3] {
    let button = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    [Event::PointerMoved(pos), button(true), button(false)]
}

/// Stores a workflow `name` that waits for an approval as soon as it runs.
fn write_waiting_workflow(rig: &Rig, name: &str) {
    let flow = serde_json::json!({
        "version": 1,
        "name": name,
        "inputs": { "goal": { "default": "calm" } },
        "steps": { "accept": { "type": "approval", "message": "Fine?" } },
    });
    let file = format!(".codemason/workflows/{name}.json");
    std::fs::write(rig.dir.path().join(file), flow.to_string()).expect("write");
}

/// Presses `Run` in `window` until it asks whether to start.
fn ask_to_start(rig: &mut Rig, window: &WindowKey) {
    rig.click_button_in(window, RUN);
    rig.step_until_in(window, "it asks", |app| app.workflow_question().is_some());
}

/// Two windows, each with a run that waits for an approval.
fn two_runs() -> (Rig, [WindowKey; 2]) {
    let mut rig = rig();
    let windows = ["flow", "other"].map(|name| {
        write_waiting_workflow(&rig, name);
        rig.open_workflow(name);
        let window = rig.tear_off_workflow();
        ask_to_start(&mut rig, &window);
        rig.click_button_in(&window, START);
        rig.step_until_in(&window, "the run waits", |app| {
            app.workflow_pane.run.as_ref().is_some_and(|run| {
                run.allows(&codemason_app_core::workflow_pane::WorkflowPaneAction::Cancel)
                    && !run.report.waiting.is_empty()
            })
        });
        rig.steps(20);
        window
    });
    (rig, windows)
}

fn run_status(rig: &Rig, window: &WindowKey) -> codemason_storage::WorkflowRunStatus {
    let id = rig.in_workflow(window, |app| {
        let run = app.workflow_pane.run.as_ref().expect("a run");
        run.report.run.id.clone()
    });
    let run = rig.app().storage.workflow_run(&id).expect("read");
    run.expect("the run").status
}

#[test]
fn a_question_blocks_only_its_window() {
    let (mut rig, [a, b]) = two_windows_and_a_tab();
    ask_to_close(&mut rig, &a);
    assert_eq!(places(&rig, [&a, &b], UNSAVED_TITLE), [false, true, false]);
    assert_eq!(waits(&rig, [&a, &b], WAITING), [false; 3]);

    type_description(&mut rig, &b, "typed");
    assert_eq!(description_in(&rig, &b), "typed");
    rig.press_with(Modifiers::ALT, Key::Num1);
    rig.type_text("draft");
    assert_eq!(rig.app().session.input, "draft");
    // What is typed there does not reach the editor behind the question.
    rig.type_in(&a, "x");
    rig.press_in(&a, CTRL, Key::Z);
    assert_eq!(description_in(&rig, &a), "changed");
    assert!(asks(&rig, &a));
    assert_eq!(rig.app().session.input, "draft");
}

/// Lets go of the keys that answer questions in window `id`.
fn release_keys(rig: &Rig, id: ViewportId) {
    for key in [Key::Enter, Key::Escape, Key::Space] {
        let mut released = press(Modifiers::NONE, key);
        if let Event::Key { pressed, .. } = &mut released {
            *pressed = false;
        }
        rig.windows.push(id, released);
    }
}

/// Nor does a click, or a key that was held down before.
#[test]
fn a_key_typed_before_the_question_was_seen_does_not_answer_it() {
    let (mut rig, [a, _]) = two_windows_and_a_tab();
    let id = viewport_id(&a);
    ask_to_close(&mut rig, &a);
    let discard = rig.windows.rect(id, Role::Button, DISCARD).center();
    rig.press_in(&a, Modifiers::NONE, Key::Escape);
    assert!(!asks(&rig, &a));

    let keys = [Key::Enter, Key::Escape, Key::Space].map(|key| vec![press(Modifiers::NONE, key)]);
    let mut unseen = keys.to_vec();
    unseen.push(click(discard).to_vec());
    for events in unseen {
        // The question comes up between two frames, and the events are older.
        rig.in_workflow(&a, App::close_workflow_editor);
        assert!(asks(&rig, &a));
        for event in &events {
            rig.windows.push(id, event.clone());
        }
        rig.steps(5);
        assert!(asks(&rig, &a), "{events:?}");
        assert_eq!(description_in(&rig, &a), "changed", "{events:?}");
        let is_busy = |app: &mut App| app.workflow_question().map(|asked| asked.is_busy);
        assert_eq!(rig.in_workflow(&a, is_busy), Some(false), "{events:?}");

        // Nor does the key while it is still held, which egui sees as pressed again.
        for event in events.iter().filter(|it| matches!(it, Event::Key { .. })) {
            rig.windows.push(id, event.clone());
            rig.steps(3);
            assert_eq!(rig.in_workflow(&a, is_busy), Some(false), "{event:?}");
        }
        release_keys(&rig, id);
        // A new press does.
        rig.press_in(&a, Modifiers::NONE, Key::Escape);
        assert!(!asks(&rig, &a), "{events:?}");
    }
}

/// Nor does it go to what is behind the question, or in the first field of it.
#[test]
fn what_is_typed_before_the_question_was_seen_goes_nowhere() {
    let mut rig = rig();
    write_waiting_workflow(&rig, "flow");
    rig.open_flow();
    let a = rig.tear_off_workflow();
    let id = viewport_id(&a);
    // Only `logic` runs until the question is there.
    rig.in_workflow(&a, App::run_edited_workflow);
    let deadline = Instant::now() + Duration::from_secs(30);
    while !asks(&rig, &a) {
        assert!(Instant::now() < deadline, "it never asks");
        std::thread::sleep(Duration::from_millis(5));
        rig.harness.ctx.request_repaint_of(ViewportId::ROOT);
        rig.wait_hidden();
    }
    assert!(!shows(&rig, &a, START_TITLE), "it is on the screen already");
    // It is drawn, and answered by nobody, in a frame that has older input.
    let input = |rig: &Rig| {
        rig.in_workflow(&a, |app| match app.workflow_question()?.question {
            Question::Start { inputs, .. } => inputs.get("goal").cloned(),
            _ => None,
        })
    };
    rig.windows.push(id, press(Modifiers::NONE, Key::Tab));
    rig.windows.push(id, Event::Text("x".to_string()));
    rig.windows.push(id, press(Modifiers::NONE, Key::Enter));
    rig.steps(5);
    assert_eq!(input(&rig).as_deref(), Some("calm"));
    assert!(rig.windows.is_focused(id, "goal"));
    rig.type_in(&a, "er");
    assert_eq!(input(&rig).as_deref(), Some("calmer"));

    // Nor into its field when it comes back after a dialog elsewhere.
    rig.act(|app| app.show_shortcuts = true);
    rig.steps(3);
    assert!(!shows(&rig, &a, START_TITLE));
    rig.act(|app| app.show_shortcuts = false);
    rig.windows.push(id, Event::Text("x".to_string()));
    rig.steps(5);
    assert!(shows(&rig, &a, START_TITLE));
    assert_eq!(input(&rig).as_deref(), Some("calmer"));
}

/// The same for a field behind it and for a button behind it.
#[test]
fn older_input_does_not_reach_the_editor_behind_a_question() {
    let (mut rig, [a, _]) = two_windows_and_a_tab();
    let id = viewport_id(&a);
    type_description(&mut rig, &a, "typed");
    let card = rig.windows.rect(id, Role::Button, CARD).center();
    let selected = selection_in(&rig, &a);
    rig.in_workflow(&a, App::close_workflow_editor);
    assert!(asks(&rig, &a));
    rig.windows.push(id, Event::Text("x".to_string()));
    for event in click(card) {
        rig.windows.push(id, event);
    }
    rig.steps(5);
    assert!(asks(&rig, &a));
    assert_eq!(description_in(&rig, &a), "typed");
    assert_eq!(selection_in(&rig, &a), selected);
}

#[test]
fn start_in_a_window_asks_there_and_starts_there() {
    let (mut rig, [a, b]) = two_windows_and_a_tab();
    ask_to_start(&mut rig, &a);
    assert_eq!(places(&rig, [&a, &b], START_TITLE), [false, true, false]);
    rig.click_button_in(&a, START);
    rig.step_until_in(&a, "the run is shown", |app| {
        assert_eq!(app.workflow_editor.error, None);
        app.workflow_side == WorkflowSide::Run
    });
    assert!(!asks(&rig, &a));
    assert_eq!(rig.app().workflow_side, WorkflowSide::Edit);
    let side = rig.in_workflow(&b, |app| app.workflow_side);
    assert_eq!(side, WorkflowSide::Edit);
}

/// The questions of a window have its keyboard, as those of the main tab have that of
/// the main window.
#[test]
fn the_questions_of_a_window_have_its_keyboard() {
    let mut rig = rig();
    write_waiting_workflow(&rig, "flow");
    rig.open_flow();
    let a = rig.tear_off_workflow();
    rig.write_workflow("other");
    rig.open_workflow("other");

    // An input of the run, which is a field.
    ask_to_start(&mut rig, &a);
    rig.press_in(&a, CTRL, Key::End);
    rig.type_in(&a, "er");
    rig.in_workflow(&a, |app| {
        let question = app.workflow_question().expect("a question").question;
        let Question::Start { inputs, .. } = question else {
            panic!("{question:?}");
        };
        assert_eq!(inputs.get("goal").map(String::as_str), Some("calmer"));
    });
    rig.press_in(&a, Modifiers::NONE, Key::Escape);
    assert!(!asks(&rig, &a));

    // The first button of a question without a field, which `Enter` presses.
    ask_to_close(&mut rig, &a);
    rig.press_in(&a, Modifiers::NONE, Key::Tab);
    assert!(rig.windows.is_focused(viewport_id(&a), DISCARD));
    rig.press_in(&a, Modifiers::SHIFT, Key::Tab);
    rig.press_in(&a, Modifiers::NONE, Key::Enter);
    rig.step_until("it is saved and closed", |app| {
        app.workflow_windows().is_empty()
    });
    let file = rig.dir.path().join(".codemason/workflows/flow.json");
    let text = std::fs::read_to_string(file).expect("file");
    assert!(text.contains("changed"), "{text}");
    assert_eq!(rig.app().session.input, "");
}

#[test]
fn closing_with_changes_asks_in_the_window() {
    for answer in [CANCEL, DISCARD] {
        let (mut rig, [a, b]) = two_windows_and_a_tab();
        ask_to_close(&mut rig, &a);
        assert_eq!(places(&rig, [&a, &b], UNSAVED_TITLE), [false, true, false]);
        rig.click_button_in(&a, answer);
        rig.steps(3);
        if answer == CANCEL {
            assert!(!asks(&rig, &a));
            assert!(!shows(&rig, &a, UNSAVED_TITLE));
            assert_eq!(description_in(&rig, &a), "changed");
            let title = rig.windows.title(viewport_id(&a));
            assert_eq!(title, "codemason - flow*");
            assert_eq!(rig.windows.open().len(), 2);
            // The editor has the keyboard again.
            rig.press_in(&a, CTRL, Key::Z);
            assert_eq!(description_in(&rig, &a), "");
        } else {
            assert_eq!(rig.windows.open(), [viewport_id(&b)]);
        }
        assert_eq!(name_in_main(&rig).as_deref(), Some("third"));
    }
}

#[test]
fn cancel_run_is_asked_in_its_window() {
    use codemason_storage::WorkflowRunStatus;
    let (mut rig, [a, b]) = two_runs();
    let id = viewport_id(&a);
    let before = run_status(&rig, &a);
    let title = rig.windows.title(id);
    rig.click_button_in(&a, CANCEL_RUN);
    rig.steps(3);
    assert_eq!(
        places(&rig, [&a, &b], CANCEL_RUN_TITLE),
        [false, true, false]
    );
    assert_eq!(waits(&rig, [&a, &b], WAITING), [false; 3]);
    assert_eq!(rig.windows.title(id), format!("{title} (answer needed)"));

    // The others go on, and one can ask the same.
    rig.type_text("draft");
    assert_eq!(rig.app().session.input, "draft");
    rig.click_button_in(&b, CANCEL_RUN);
    rig.steps(3);
    assert_eq!(
        places(&rig, [&a, &b], CANCEL_RUN_TITLE),
        [false, true, true]
    );
    rig.click_button_in(&b, KEEP_RUN);
    assert_eq!(
        places(&rig, [&a, &b], CANCEL_RUN_TITLE),
        [false, true, false]
    );
    assert_eq!(run_status(&rig, &a), before);

    // A key of before is no answer, and a shortcut goes nowhere.
    rig.press_in(&a, CTRL, Key::P);
    assert!(rig.app().palette.is_none());
    rig.click_button_in(&a, CONFIRM_CANCEL_RUN);
    let deadline = Instant::now() + Duration::from_secs(30);
    while run_status(&rig, &a) != WorkflowRunStatus::Cancelled {
        assert!(Instant::now() < deadline, "never cancelled");
        std::thread::sleep(Duration::from_millis(5));
        rig.steps(1);
    }
    rig.steps(3);
    assert_eq!(rig.windows.title(id), title);
    assert_ne!(run_status(&rig, &b), WorkflowRunStatus::Cancelled);
}

/// The question whether to cancel a run ends with its window.
#[test]
fn a_cancel_question_closes_with_its_window() {
    let (mut rig, [a, b]) = two_runs();
    rig.click_button_in(&b, CANCEL_RUN);
    rig.steps(3);
    rig.close_window(&b);
    assert_eq!(rig.windows.open(), [viewport_id(&a)]);
    assert!(!main_asks(&rig, CANCEL_RUN_TITLE));
    // It is not there again when the workflow gets a window again.
    let again = rig.tear_off_workflow();
    assert_eq!(again, b);
    rig.steps(3);
    assert_eq!(places(&rig, [&a, &b], CANCEL_RUN_TITLE), [false; 3]);
    let title = rig.windows.title(viewport_id(&b));
    assert!(!title.contains("answer needed"), "{title}");
}

/// It also ends with the run. The title says so at once, though the App, which gives the
/// windows their titles, has nothing else to do.
#[test]
fn a_cancel_question_ends_with_its_run() {
    let (mut rig, [a, _]) = two_runs();
    let id = viewport_id(&a);
    let title = rig.windows.title(id);
    rig.click_button_in(&a, CANCEL_RUN);
    rig.steps(3);
    assert_eq!(rig.windows.title(id), format!("{title} (answer needed)"));
    let deadline = Instant::now() + Duration::from_secs(30);
    while rig.wait_hidden() > 0 {
        assert!(Instant::now() < deadline, "it never rests");
        std::thread::sleep(Duration::from_millis(5));
    }
    rig.in_workflow(&a, |app| {
        let run = app.workflow_pane.run.as_mut().expect("a run");
        run.report.status = DisplayStatus::Completed;
    });
    rig.windows.commands(id);
    rig.harness.ctx.request_repaint_of(id);
    rig.windows.draw_waiting(&rig.harness.ctx, 0.0);
    assert!(!shows(&rig, &a, CANCEL_RUN_TITLE));
    let shell = rig.harness.state().shell();
    let logic = |ctx: &egui::Context| shell.borrow_mut().logic(ctx);
    let ran = rig.windows.step_hidden(&rig.harness.ctx, 0.0, logic);
    assert!(ran, "the main window is not woken");
    let commands = rig.windows.commands(id);
    assert!(
        commands.contains(&ViewportCommand::Title(title)),
        "{commands:?}"
    );
}

#[test]
fn a_window_with_a_question_waits_for_a_dialog_elsewhere() {
    let (mut rig, [a, b]) = two_windows_and_a_tab();
    ask_to_close(&mut rig, &a);
    rig.act(|app| app.show_shortcuts = true);
    rig.steps(3);
    assert_eq!(waits(&rig, [&a, &b], WAITING), [false, true, true]);
    assert_eq!(places(&rig, [&a, &b], UNSAVED_TITLE), [false; 3]);
    for key in [Key::Enter, Key::Escape] {
        rig.press_in(&a, Modifiers::NONE, key);
    }
    assert!(asks(&rig, &a));

    // It comes back, and nobody has seen it before that.
    rig.act(|app| app.show_shortcuts = false);
    rig.windows
        .push(viewport_id(&a), press(Modifiers::NONE, Key::Escape));
    rig.steps(5);
    assert!(asks(&rig, &a), "the key is older than the question");
    assert_eq!(places(&rig, [&a, &b], UNSAVED_TITLE), [false, true, false]);
    release_keys(&rig, viewport_id(&a));
    rig.press_in(&a, Modifiers::NONE, Key::Escape);
    assert!(!asks(&rig, &a));
}

/// The same for the question whether to cancel a run.
#[test]
fn a_cancel_question_waits_for_a_dialog_elsewhere() {
    let (mut rig, [a, b]) = two_runs();
    let before = run_status(&rig, &a);
    rig.click_button_in(&a, CANCEL_RUN);
    rig.steps(3);
    rig.act(|app| app.show_shortcuts = true);
    rig.steps(3);
    assert_eq!(places(&rig, [&a, &b], CANCEL_RUN_TITLE), [false; 3]);
    rig.act(|app| app.show_shortcuts = false);
    for event in [
        press(Modifiers::NONE, Key::Enter),
        press(Modifiers::NONE, Key::Escape),
    ] {
        rig.windows.push(viewport_id(&a), event);
    }
    rig.steps(5);
    assert_eq!(
        places(&rig, [&a, &b], CANCEL_RUN_TITLE),
        [false, true, false]
    );
    assert_eq!(run_status(&rig, &a), before);
}

/// How often `id` has asked for attention since the last look.
fn calls(rig: &Rig, id: ViewportId) -> usize {
    let commands = rig.windows.commands(id);
    commands.iter().filter(|it| **it == ATTENTION).count()
}

/// A question that comes up while the main tab asks something calls for its window
/// when that is over, once, whether the main window is drawn or not.
#[test]
fn a_question_that_waited_for_the_main_tab_calls_once() {
    for is_main_drawn in [true, false] {
        let (mut rig, [a, b]) = two_windows_and_a_tab();
        let ids = [&a, &b].map(viewport_id);
        for id in ids {
            rig.windows.set_focused(id, false);
        }
        rig.steps(10);
        rig.act(App::run_edited_workflow);
        rig.step_until("the tab asks", |app| app.workflow_question().is_some());
        rig.in_workflow(&a, App::run_edited_workflow);
        rig.harness.ctx.request_repaint();
        rig.step_until_in(&a, "it asks", |app| app.workflow_question().is_some());
        rig.steps(10);
        for id in ids {
            assert_eq!(calls(&rig, id), 0, "it waits");
        }
        rig.act(|app| app.answer_workflow_question(Answer::Cancel));
        rig.harness.ctx.request_repaint();
        for _ in 0..4 {
            if is_main_drawn {
                rig.steps(5);
            } else {
                rig.wait_without_main();
            }
        }
        assert_eq!(ids.map(|id| calls(&rig, id)), [1, 0], "{is_main_drawn}");
        assert!(shows(&rig, &a, START_TITLE));
    }
}

// -------------------------------------------------------------------- quitting

/// Two workflows with changes in windows, and the sessions `one` and `two`, the first
/// one in a window too.
fn windows_and_a_session() -> (Rig, [WindowKey; 2], WindowKey) {
    let (mut rig, windows) = two_windows();
    for window in &windows {
        describe(&rig, window, "changed");
    }
    let [one, _] = open_sessions(&mut rig, ["one", "two"]);
    let session = rig.tear_off_session(&one);
    rig.steps(3);
    (rig, windows, session)
}

#[test]
fn quit_names_all_in_the_window_that_asked() {
    let (mut rig, [a, b], session) = windows_and_a_session();
    let id = viewport_id(&session);
    rig.type_in(&session, "/quit");
    rig.press_in(&session, Modifiers::NONE, Key::Enter);
    assert_eq!(active(&rig.app()), Some(ActiveDialog::QuitWorkflows));
    let title = QUIT_WORKFLOWS_TITLE;
    assert!(shows(&rig, &session, title));
    assert_eq!(places(&rig, [&a, &b], title), [false; 3]);
    for name in ["flow", "other"] {
        assert!(rig.windows.has_label(id, name), "{name}");
    }
    let note = format!("Waiting for an answer in \"{}\"", rig.windows.title(id));
    assert_eq!(waits(&rig, [&a, &b], &note), [true; 3]);

    // Escape cancels.
    rig.press_in(&session, Modifiers::NONE, Key::Escape);
    assert!(rig.app().quit_workflows().is_none());
    assert!(!rig.app().quit_confirm_open && rig.app().is_running);
    assert!(!shows(&rig, &session, title));
    assert_eq!(description_in(&rig, &a), "changed");

    // The confirmation follows in the same window.
    rig.type_in(&session, "/quit");
    rig.press_in(&session, Modifiers::NONE, Key::Enter);
    rig.click_button_in(&session, DISCARD_ALL);
    assert!(rig.app().quit_confirm_open);
    assert!(shows(&rig, &session, QUIT_CONFIRM_TITLE));
    assert!(!main_asks(&rig, QUIT_CONFIRM_TITLE));
}

/// `Save all` has the first focus, and nothing older than the question answers it.
#[test]
fn quitting_in_the_main_window_asks_there_and_saves_all() {
    let (mut rig, [a, b], session) = windows_and_a_session();
    let close = |rig: &mut Rig| {
        let input = rig.harness.input_mut();
        let main = input.viewports.entry(ViewportId::ROOT).or_default();
        main.events.push(egui::ViewportEvent::Close);
        rig.steps(3);
    };
    rig.harness.event(press(Modifiers::NONE, Key::Enter));
    close(&mut rig);
    assert!(main_asks(&rig, QUIT_WORKFLOWS_TITLE));
    assert_eq!(waits(&rig, [&a, &b], WAITING), [false, true, true]);
    assert!(rig.windows.has_label(viewport_id(&session), WAITING));
    let question = |rig: &Rig| rig.app().quit_workflows().cloned();
    let first = question(&rig);
    assert!(first.as_ref().is_some_and(|it| !it.is_saving));
    let save = rig.harness.get_by_role_and_label(Role::Button, SAVE_ALL);
    assert!(save.is_focused());
    // The key is still held, which egui sees as pressed again.
    rig.harness.event(press(Modifiers::NONE, Key::Enter));
    rig.steps(3);
    assert_eq!(question(&rig), first);
    rig.harness.key_up(Key::Enter);
    // Closing again asks nothing new.
    close(&mut rig);
    assert_eq!(question(&rig), first);
    rig.press_with(Modifiers::NONE, Key::Enter);
    rig.step_until("all are saved", |app| app.quit_confirm_open);
    for name in ["flow", "other"] {
        let file = format!(".codemason/workflows/{name}.json");
        let text = std::fs::read_to_string(rig.dir.path().join(file)).expect("file");
        assert!(text.contains("changed"), "{name}: {text}");
    }
    assert!(main_asks(&rig, QUIT_CONFIRM_TITLE));
    assert_eq!(rig.app().session.input, "");
}

/// A window without a prompt shows no dialog of the app, so what is asked there is in the
/// main window, which comes to the front.
#[test]
fn quitting_in_a_workflow_window_asks_in_the_main_one() {
    let (mut rig, [a, b]) = two_windows();
    describe(&rig, &a, "changed");
    rig.steps(3);
    rig.times_raised(ViewportId::ROOT);
    // As after `Ctrl+C`.
    rig.app_mut().quit_armed = true;
    rig.press_in(&a, CTRL, Key::D);
    let title = QUIT_WORKFLOWS_TITLE;
    assert_eq!(places(&rig, [&a, &b], title), [true, false, false]);
    assert_eq!(rig.times_raised(ViewportId::ROOT), 1);
}

/// While they are saved, the dialog says so and takes no answer.
#[test]
fn the_quit_question_says_that_it_saves() {
    let (mut rig, _, session) = windows_and_a_session();
    let id = viewport_id(&session);
    rig.type_in(&session, "/quit");
    rig.press_in(&session, Modifiers::NONE, Key::Enter);
    assert!(!rig.windows.has_label(id, SAVING));
    rig.act(|app| app.answer_quit_workflows(QuitWorkflowsAnswer::SaveAll));
    // Only the window is drawn, so nothing adopts the saves meanwhile.
    for _ in 0..3 {
        rig.windows.push(id, press(Modifiers::NONE, Key::Escape));
        rig.windows.draw_waiting(&rig.harness.ctx, 0.0);
        assert!(rig.windows.has_label(id, SAVING));
        assert!(rig.app().quit_workflows().is_some_and(|it| it.is_saving));
    }
}

/// A quit that waits for a save says so, and what it asks then is where the person
/// has quit, or in the main window when that window is gone.
#[test]
fn a_quit_that_waited_for_a_save_asks_where_it_was_typed() {
    for (has_more, is_closed) in [(true, false), (false, false), (true, true)] {
        let (mut rig, [a, b], session) = windows_and_a_session();
        let id = viewport_id(&session);
        rig.in_workflow(&a, App::save_workflow);
        if !has_more {
            rig.in_workflow(&b, App::save_workflow);
        }
        rig.windows.push(id, Event::Text("/quit".to_string()));
        rig.windows.draw_waiting(&rig.harness.ctx, 0.0);
        rig.windows.push(id, press(Modifiers::NONE, Key::Enter));
        rig.windows.draw_waiting(&rig.harness.ctx, 0.0);
        rig.windows.draw_waiting(&rig.harness.ctx, 0.0);
        assert!(rig.app().is_quit_waiting());
        assert!(rig.windows.has_label(id, QUIT_WAITS));
        if is_closed {
            rig.windows.ask_to_close(id);
            rig.windows.draw_waiting(&rig.harness.ctx, 0.0);
            // The main window comes to the front for the session. The save is not
            // adopted before that is over.
            rig.app_mut().jobs_last_poll = Instant::now() + Duration::from_secs(3600);
            // The person goes to another program: a dialog raises the main window by
            // itself while one of the others has the focus.
            for window in [&a, &b] {
                rig.windows.set_focused(viewport_id(window), false);
            }
            rig.steps(10);
            assert!(rig.app().is_quit_waiting());
            rig.windows.commands(ViewportId::ROOT);
            rig.app_mut().jobs_last_poll = Instant::now();
        }
        rig.step_until("it goes on", |app| !app.is_quit_waiting());
        let title = if has_more {
            QUIT_WORKFLOWS_TITLE
        } else {
            QUIT_CONFIRM_TITLE
        };
        assert_eq!(main_asks(&rig, title), is_closed, "{has_more}");
        if is_closed {
            rig.steps(10);
            let calls = calls(&rig, ViewportId::ROOT);
            assert_eq!(calls, 1, "the main window calls for a person");
        }
        if !is_closed {
            assert!(shows(&rig, &session, title), "{has_more}");
            assert!(!rig.windows.has_label(id, QUIT_WAITS));
        }
        // A later one from the main window is not asked there.
        if !is_closed {
            rig.press_in(&session, Modifiers::NONE, Key::Escape);
            describe(&rig, &b, "again");
            rig.act(App::request_quit);
            rig.steps(3);
            assert!(main_asks(&rig, QUIT_WORKFLOWS_TITLE));
        }
    }
}
