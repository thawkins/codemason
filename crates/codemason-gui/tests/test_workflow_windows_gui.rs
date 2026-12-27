//! What the Workflow tab shows gets a window of its own, one workflow after another.

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
mod support;

use std::time::{Duration, Instant};

use codemason_app_core::app::App;
use codemason_app_core::app::workflow_editor::{Answer, Question};
use codemason_app_core::workflow_editor::{Edit, Selection};
use codemason_app_core::workflow_pane::WorkflowSide;
use codemason_gui::dock::PaneId;
use codemason_gui::dock_tabs::{LET_GO, MOVE_TO_WINDOW};
use codemason_gui::panel_windows::{WAITING, WindowKey, viewport_id};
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
    rig.step_until("the workflows are listed", |app| {
        !app.workflow_editor_reading()
    });
    rig.steps(5);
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
/// answered, no key goes to the editor, to the question or past it.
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
        (Modifiers::NONE, Key::Enter),
        (Modifiers::NONE, Key::Escape),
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
