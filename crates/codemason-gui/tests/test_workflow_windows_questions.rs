//! What the workflows in windows of their own ask: each in its window. And the question
//! about all of them before the app quits.

#[path = "support/panel_windows.rs"]
#[allow(dead_code)]
mod rig;
#[path = "support/mod.rs"]
mod support;
#[path = "support/workflow_windows.rs"]
#[allow(dead_code)]
mod workflows;

use std::time::{Duration, Instant};

use codemason_agent::permission::PermissionRequest;
use codemason_agent::workflow::DisplayStatus;
use codemason_app_core::app::workflow_editor::{Answer, Question};
use codemason_app_core::app::{App, QuitWorkflowsAnswer};
use codemason_app_core::workflow_editor::{Edit, Selection};
use codemason_app_core::workflow_pane::WorkflowSide;
use codemason_gui::dialogs::confirm::QUIT_CONFIRM_TITLE;
use codemason_gui::dialogs::permission::ALLOW;
use codemason_gui::dialogs::quit_workflows::{DISCARD_ALL, QUIT_WORKFLOWS_TITLE, SAVE_ALL};
use codemason_gui::dialogs::workflow_cancel::{CANCEL_RUN_TITLE, CONFIRM_CANCEL_RUN, KEEP_RUN};
use codemason_gui::dialogs::workflow_editor::{
    CANCEL, DISCARD, SAVING, START, START_TITLE, UNSAVED_TITLE,
};
use codemason_gui::dialogs::{ActiveDialog, active};
use codemason_gui::panel_windows::{WAITING, WindowKey, viewport_id};
use codemason_gui::panels::status_bar::QUIT_WAITS;
use codemason_gui::panels::workflow::CANCEL_RUN;
use codemason_gui::panels::workflow_editor::RUN;
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, ViewportCommand, ViewportId};
use egui_kittest::kittest::Queryable;
use rig::{CTRL, Rig, open_sessions, press, rig, view};
use workflows::{
    ATTENTION, CARD, describe, description_in, name_in_main, selection_in, two_windows,
    type_description,
};

// ------------------------------------------------- one window, and the main tab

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
    stop_waiting(&mut rig, &a);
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
    stop_waiting(&mut rig, &b);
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
    stop_waiting(&mut rig, &a);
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

/// Tells the app that the step `accept` of the run in `window` has this status now.
fn report_approval(rig: &Rig, window: &WindowKey, status: &str) {
    let run = rig.in_workflow(window, |app| {
        let run = app.workflow_pane.run.as_ref().expect("a run");
        run.report.run.clone()
    });
    let event = codemason_agent::event::Event::WorkflowRunUpdated {
        session_id: "not-open".to_string(),
        run_id: run.id,
        run_session_id: run.run_session_id,
        workflow: run.name,
        step_id: Some("accept".to_string()),
        step_session_id: None,
        item: None,
        status: status.to_string(),
        message: None,
    };
    rig.agent.send(event).expect("the window listens");
    rig.harness.ctx.request_repaint_of(ViewportId::ROOT);
}

/// Has the app take the run in `window` for one that waits for nobody. From now on it
/// knows only what it is told of the run: every read of it fails.
fn stop_waiting(rig: &mut Rig, window: &WindowKey) {
    rig.in_workflow(window, |app| {
        app.workflow_pane.selected_run = Some("not-stored".to_string());
    });
    report_approval(rig, window, "completed");
    let deadline = Instant::now() + Duration::from_secs(30);
    while rig
        .windows
        .title(viewport_id(window))
        .contains("answer needed")
    {
        assert!(Instant::now() < deadline, "it still waits");
        std::thread::sleep(Duration::from_millis(5));
        rig.steps(1);
    }
    // The line about the failed read moves the buttons, so a click before it comes
    // can miss.
    rig.step_until_in(window, "the read fails", |app| {
        app.workflow_pane.error.is_some()
    });
}

/// A run that starts to wait says so in the title of its window, also while no window
/// is drawn, and calls for that window once.
#[test]
fn a_run_that_waits_in_a_window_calls_for_it() {
    let (mut rig, [a, b]) = two_runs();
    stop_waiting(&mut rig, &a);
    stop_waiting(&mut rig, &b);
    let ids = [&a, &b].map(viewport_id);
    for id in ids {
        rig.windows.set_focused(id, false);
    }
    rig.steps(10);
    rig.wait_without_main();
    assert_eq!(rig.windows.title(ids[0]), "codemason - flow");
    for id in ids {
        rig.windows.commands(id);
    }
    let titles = |commands: &[ViewportCommand]| -> Vec<String> {
        let titles = commands.iter().filter_map(|it| match it {
            ViewportCommand::Title(title) => Some(title.clone()),
            _ => None,
        });
        titles.collect()
    };

    let frames = rig.windows.frames(ids[0]);
    report_approval(&rig, &a, "waiting");
    for _ in 0..3 {
        rig.wait_hidden();
    }
    let hidden = rig.windows.commands(ids[0]);
    assert_eq!(titles(&hidden), ["codemason - flow (answer needed)"]);
    assert_eq!(
        rig.windows.frames(ids[0]),
        frames,
        "it is not drawn for that"
    );
    assert_eq!(titles(&rig.windows.commands(ids[1])), [""; 0]);

    for _ in 0..3 {
        rig.wait_without_main();
    }
    rig.steps(10);
    let drawn = rig.windows.commands(ids[0]);
    let called = hidden.iter().chain(&drawn).filter(|it| **it == ATTENTION);
    assert_eq!(called.count(), 1, "{drawn:?}");
    assert!(!drawn.contains(&ViewportCommand::Focus), "{drawn:?}");
    assert_eq!(calls(&rig, ids[1]), 0);

    report_approval(&rig, &a, "completed");
    rig.wait_hidden();
    let commands = rig.windows.commands(ids[0]);
    assert_eq!(titles(&commands), ["codemason - flow"]);
}

/// As a question does ([`a_question_that_waited_for_the_main_tab_calls_once`]).
#[test]
fn a_run_that_waits_behind_a_dialog_calls_after_it() {
    let (mut rig, [a, _]) = two_runs();
    let id = viewport_id(&a);
    rig.windows.set_focused(id, false);
    rig.act(|app| app.show_shortcuts = true);
    rig.steps(10);
    rig.windows.commands(id);
    report_approval(&rig, &a, "waiting");
    rig.steps(10);
    assert_eq!(calls(&rig, id), 0, "it waits");
    rig.act(|app| app.show_shortcuts = false);
    rig.harness.ctx.request_repaint();
    rig.steps(10);
    assert_eq!(calls(&rig, id), 1);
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

// -------------------------------------------------------------------- permissions

/// Has a step of the run in `window` ask for a permission in the session that is
/// selected now, and selects another one.
///
/// # Returns
///
/// The session that is asked.
fn ask_and_look_elsewhere(rig: &mut Rig, window: &WindowKey, command: &str) -> String {
    let run = rig.in_workflow(window, |app| {
        let run = app.workflow_pane.run.as_ref().expect("a run");
        run.report.run.run_session_id.clone()
    });
    let asked = rig.app().session.session_id.clone().expect("a session");
    let request = PermissionRequest {
        id: "asked".to_string(),
        session_id: "step".to_string(),
        permission: "bash".to_string(),
        patterns: vec![command.to_string()],
        metadata: serde_json::json!({
            "workflow_step": "flow / build",
            "workflow_run_session": run,
            "tool_call": { "name": "bash", "input": { "command": command } },
        }),
        tool_call_id: None,
    };
    rig.act(|app| {
        app.advance_permission_clock_for_tests(Duration::ZERO);
        app.session.permission_queue.push_back(request);
    });
    open_sessions(rig, ["elsewhere"]);
    asked
}

/// Presses `Y` in `window` and lets it go: a key that is held answers nothing.
fn press_yes(rig: &mut Rig, window: &WindowKey) {
    rig.press_in(window, Modifiers::NONE, Key::Y);
    let mut released = press(Modifiers::NONE, Key::Y);
    if let Event::Key { pressed, .. } = &mut released {
        *pressed = false;
    }
    rig.windows.push(viewport_id(window), released);
    rig.steps(3);
}

fn is_asked(rig: &Rig, session: &str) -> bool {
    view(rig, session, |view| !view.permission_queue.is_empty())
}

/// The window keeps its run when another session is selected, and so its question,
/// which is answered by a click or by a key there.
#[test]
fn a_window_asks_for_its_run_whatever_session_is_selected() {
    for by_key in [false, true] {
        let (mut rig, [a, b]) = two_runs();
        let asked = ask_and_look_elsewhere(&mut rig, &a, "ls");
        let allow = |rig: &Rig, window: &WindowKey| {
            rig.windows
                .has_role(viewport_id(window), Role::Button, ALLOW)
        };
        assert!(allow(&rig, &a), "by key: {by_key}");
        assert!(!allow(&rig, &b), "only in the window of the run");

        // Not before a person could read it.
        press_yes(&mut rig, &a);
        assert!(is_asked(&rig, &asked));
        rig.act(support::let_answer_delay_elapse);
        rig.steps(3);
        press_yes(&mut rig, &b);
        assert!(is_asked(&rig, &asked), "a key in another window");
        if by_key {
            press_yes(&mut rig, &a);
        } else {
            rig.click_button_in(&a, ALLOW);
        }
        assert!(!is_asked(&rig, &asked), "by key: {by_key}");
        rig.steps(5);
        assert!(!allow(&rig, &a));
        assert_eq!(rig.app().session.input, "", "no key went to the prompt");
    }
}

/// The key after the leader belongs to its sequence: `a` chooses an agent there, and
/// must not allow anything for good.
#[test]
fn a_leader_sequence_in_a_window_answers_no_permission() {
    for in_one_frame in [false, true] {
        let (mut rig, [a, _]) = two_runs();
        let asked = ask_and_look_elsewhere(&mut rig, &a, "ls");
        rig.act(support::let_answer_delay_elapse);
        rig.steps(3);
        let id = viewport_id(&a);
        rig.windows.push(id, press(CTRL, Key::G));
        if !in_one_frame {
            rig.steps(1);
        }
        rig.windows.push(id, press(Modifiers::NONE, Key::A));
        rig.windows.push(id, Event::Text("a".into()));
        rig.steps(3);
        assert!(is_asked(&rig, &asked), "in one frame: {in_one_frame}");
    }
}

/// The main tab asks for the session that is selected, and for no other one: that one
/// can have a question of its own in front.
#[test]
fn the_main_tab_does_not_show_the_question_of_another_session() {
    let mut rig = rig();
    write_waiting_workflow(&rig, "flow");
    rig.open_workflow("flow");
    let window = rig.tear_off_workflow();
    ask_to_start(&mut rig, &window);
    rig.click_button_in(&window, START);
    rig.step_until_in(&window, "the run waits", |app| {
        let run = app.workflow_pane.run.as_ref();
        run.is_some_and(|run| !run.report.waiting.is_empty())
    });
    let run = rig.in_workflow(&window, |app| app.workflow_pane.run.clone());
    let asked = ask_and_look_elsewhere(&mut rig, &window, "ls");
    rig.close_window(&window);
    rig.act(|app| {
        app.workflow_pane.run = run;
        app.workflow_side = WorkflowSide::Run;
    });
    let selected = rig.app().session.session_id.clone().expect("a session");
    rig.tear_off_session(&selected);
    rig.act(|app| {
        let mut other = app
            .background
            .iter()
            .find(|view| view.session_id.as_deref() == Some(&asked))
            .and_then(|view| view.permission_queue.front().cloned())
            .expect("asked");
        other.id = "other".to_string();
        other.metadata = serde_json::json!({});
        app.switch_to_session(&selected).expect("select");
        app.session.permission_queue.push_back(other);
    });
    rig.run("view.workflow");
    rig.steps(5);
    let shown = rig.harness.query_all_by_role_and_label(Role::Button, ALLOW);
    assert_eq!(shown.count(), 0);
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

/// The person has just chosen `Save all`, so the first window whose save has failed comes
/// to the front. The other one calls for attention.
#[test]
fn a_failed_save_all_brings_the_first_window_to_the_front() {
    let (mut rig, [a, b]) = two_windows();
    let ids = [&a, &b].map(viewport_id);
    for (window, name) in [(&a, "flow"), (&b, "other")] {
        describe(&rig, window, "changed");
        rig.windows.set_focused(viewport_id(window), false);
        // A folder in its place cannot be written.
        let file = format!(".codemason/workflows/{name}.json");
        let file = rig.dir.path().join(file);
        std::fs::remove_file(&file).expect("remove");
        std::fs::create_dir(&file).expect("folder");
    }
    rig.steps(10);
    rig.act(App::request_quit);
    rig.steps(3);
    assert!(main_asks(&rig, QUIT_WORKFLOWS_TITLE));
    for id in ids {
        rig.windows.commands(id);
    }
    rig.harness.get_by_label(SAVE_ALL).click();
    rig.steps(1);
    rig.step_until("the app goes on", |app| app.quit_workflows().is_none());
    rig.steps(10);
    assert!(!rig.app().quit_confirm_open);
    let [first, second] = ids.map(|id| rig.windows.commands(id));
    let raised = first.iter().filter(|it| **it == ViewportCommand::Focus);
    assert_eq!(raised.count(), 1, "{first:?}");
    assert!(!second.contains(&ViewportCommand::Focus), "{second:?}");
    assert!(second.contains(&ATTENTION), "{second:?}");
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
