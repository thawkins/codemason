//! The questions of the workflow editor
//! (`codemason_gui::dialogs::workflow_editor`): what each says, what each answer
//! does by keyboard and mouse, and that no press or typed text is lost or counts
//! twice.
//!
//! Every test runs the whole window of `test_workflow_editor_gui`. The runs that
//! are started only ask for an approval.

use codemason_agent::workflow::render::visible;
use std::sync::Arc;

use codemason_agent::workflow::LoadedWorkflow;
use codemason_app_core::app::RollbackOfferState;
use codemason_app_core::app::workflow_editor::{Next, Question};
use codemason_app_core::workflow_editor::{
    Edit, Field, Issue, Named, Owner, Severity, Unfinished, Workflow,
};
use codemason_config::permission::PermissionRequest;
use codemason_gui::dialogs::confirm::{
    QUIT_ACTION, QUIT_CANCEL, QUIT_CONFIRM_TITLE, ROLLBACK_TITLE,
};
use codemason_gui::dialogs::workflow_editor::{
    CANCEL, CHANGED_TITLE, DELETED_TITLE, DISCARD, LEFT_OUT, LOAD_FROM_DISK, OVERWRITE, SAVE,
    START, START_TITLE, UNSAVED_TITLE,
};
use codemason_gui::dialogs::{ActiveDialog, about, active};
use codemason_gui::panels::prompt::PROMPT_LABEL;
use codemason_gui::panels::workflow_editor::STEPS_LABEL;
use codemason_gui::written_out::written_out;
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, Rect, vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::{Value, json};

use crate::test_workflow_editor_gui::{CTRL, Rig, open_with};

/// Only an approval, so that a run of it does nothing.
fn quiet() -> Value {
    json!({
        "version": 1,
        "name": "flow",
        "steps": { "accept": { "type": "approval", "message": "Fine?" } },
    })
}

/// [`quiet`] with a required input, one with a default and an optional one.
fn with_inputs() -> Value {
    let mut workflow = quiet();
    workflow["inputs"] = json!({
        "goal": { "required": true },
        "note": {},
        "tone": { "default": "calm" },
    });
    workflow
}

/// The workflow with another description.
fn theirs() -> Value {
    let mut workflow = quiet();
    workflow["description"] = json!("their words");
    workflow
}

impl Rig {
    fn describe(&mut self, text: &str) {
        let edit = Edit::SetDescription(text.to_string());
        self.act(|app| assert!(app.change_workflow(|document| document.edit(&edit, None))));
        self.harness.run_steps(2);
    }

    fn on_disk(&self) -> String {
        std::fs::read_to_string(self.path("flow")).expect("file")
    }

    fn is_asked(&self, title: &str) -> bool {
        let mut dialogs = self
            .harness
            .query_all_by_role_and_label(Role::Dialog, title);
        dialogs.next().is_some()
    }

    /// Where the button of the question is. The pane has one of the same name,
    /// which cannot be used now.
    fn choice(&self, label: &str) -> Option<Rect> {
        let mut buttons = self
            .harness
            .query_all_by_role_and_label(Role::Button, label);
        buttons
            .find(|button| !button.accesskit_node().is_disabled())
            .map(|button| button.rect())
    }

    fn give(&mut self, label: &str) {
        let at = self.choice(label).expect("the button of the question");
        self.press_at(at.center());
        self.settle();
    }

    /// The label of what has the focus.
    fn on(&self) -> String {
        let mut nodes = self.harness.query_all_by(|node| node.is_focused());
        let node = nodes.next();
        node.and_then(|node| node.accesskit_node().label())
            .unwrap_or_default()
    }

    fn next(&self) -> Option<&Next> {
        match self.app().workflow_editor.question.as_ref()? {
            Question::Unsaved(next) => Some(next),
            Question::Changed { .. } | Question::Start { .. } => None,
        }
    }

    fn is_open(&self) -> bool {
        self.app().workflow_editor.document.is_some()
    }

    /// Whether some text on screen has `part` in it.
    fn reads(&self, part: &str) -> bool {
        self.harness
            .query_all_by_label_contains(part)
            .next()
            .is_some()
    }

    fn close_window(&mut self) {
        let viewports = &mut self.harness.input_mut().viewports;
        let window = viewports.entry(egui::ViewportId::ROOT).or_default();
        window.events.push(egui::ViewportEvent::Close);
        self.harness.run_steps(3);
    }

    /// Presses `key` without letting go: `Harness::key_press` lets go.
    fn hold(&mut self, key: Key) {
        self.harness.input_mut().events.push(Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        self.harness.step();
    }

    /// Presses the pointer or lets go, in a frame of its own.
    fn push_pointer(&mut self, at: egui::Pos2, pressed: bool) {
        self.harness.input_mut().events.push(Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        self.harness.step();
    }

    fn run_count(&self) -> usize {
        self.app().storage.workflow_runs(10).expect("runs").len()
    }

    /// Asks whether to run the workflow.
    fn ask_to_start(&mut self) {
        self.act(|app| app.run_edited_workflow());
        self.settle();
        assert!(self.is_asked(START_TITLE));
    }

    /// Makes the file differ from what was opened, and saves.
    fn ask_about_the_file(&mut self) {
        self.write("flow", &theirs().to_string());
        self.act(|app| app.save_workflow());
        self.settle();
        assert!(self.is_asked(CHANGED_TITLE));
    }

    /// Replaces the file with a folder, so that saving it fails.
    fn block_saving(&self) {
        std::fs::remove_file(self.path("flow")).expect("remove");
        std::fs::create_dir(self.path("flow")).expect("folder");
    }

    fn typed_inputs(&self) -> Vec<(&str, &str)> {
        match &self.app().workflow_editor.question {
            Some(Question::Start { inputs, .. }) => inputs
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str()))
                .collect(),
            other => panic!("not asked: {other:?}"),
        }
    }
}

// -------------------------------------------------------------- unsaved changes

#[test]
fn unsaved_question_save_discard_cancel() {
    for next in [Next::Close, Next::New("fresh".to_string()), Next::Quit] {
        for (answer, by_mouse) in [(SAVE, false), (DISCARD, true), (CANCEL, true)] {
            let what = format!("{next:?}: {answer}");
            let mut rig = open_with(&quiet());
            rig.describe("mine");
            let mine = rig.document().text().to_string();
            let leave = next.clone();
            rig.act(|app| match leave {
                Next::Close => app.close_workflow_editor(),
                Next::New(name) | Next::Open(name) => app.new_workflow(name),
                Next::CloseWindow => unreachable!("not in the list"),
                Next::Quit => app.request_quit(),
            });
            rig.harness.run_steps(3);
            assert!(rig.is_asked(UNSAVED_TITLE), "{what}");
            assert_eq!(rig.on(), SAVE, "what loses nothing: {what}");
            if by_mouse {
                rig.give(answer);
            } else {
                rig.press(Key::Enter);
                rig.settle();
            }
            assert!(!rig.is_asked(UNSAVED_TITLE), "{what}");
            assert_eq!(rig.on_disk() == mine, answer == SAVE, "{what}");
            let has_left = answer != CANCEL;
            assert_eq!(rig.app().quit_confirm_open, has_left && next == Next::Quit);
            assert!(rig.app().is_running);
            let name = rig.app().workflow_editor.document.as_ref();
            let name = name.map(|document| document.file().name.as_str());
            let expected = match (&next, has_left) {
                (Next::Close | Next::CloseWindow, true) => None,
                (Next::New(name) | Next::Open(name), true) => Some(name.as_str()),
                (Next::Quit, true) | (_, false) => Some("flow"),
            };
            assert_eq!(name, expected, "{what}");
            if !has_left || next == Next::Quit {
                assert_eq!(rig.document().text(), mine, "{what}");
            }
        }
    }
}

#[test]
fn escape_is_cancel() {
    let mut rig = open_with(&with_inputs());
    rig.ask_to_start();
    rig.press(Key::Escape);
    assert!(rig.app().workflow_question().is_none());
    assert_eq!(rig.run_count(), 0);

    rig.describe("mine");
    let mine = rig.document().text().to_string();
    rig.act(|app| app.close_workflow_editor());
    rig.harness.run_steps(3);
    rig.press(Key::Escape);
    assert!(rig.app().workflow_question().is_none() && rig.is_unsaved());

    rig.ask_about_the_file();
    let on_disk = rig.on_disk();
    rig.press(Key::Escape);
    assert!(rig.app().workflow_question().is_none());
    assert_eq!(rig.on_disk(), on_disk);
    assert_eq!(rig.document().text(), mine);
}

/// The close button of the window, the File tab, the command and the keys.
#[test]
fn window_close_asks_about_unsaved_changes_first() {
    let ways: [(&str, fn(&mut Rig)); 4] = [
        ("window", Rig::close_window),
        ("command", |rig| rig.run_command("/quit")),
        ("keys", |rig| {
            rig.harness
                .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
                .focus();
            rig.harness.run_steps(2);
            // What the window makes of Ctrl+C.
            rig.harness.event_modifiers(Event::Copy, CTRL);
            rig.harness.run_steps(3);
            rig.press_with(CTRL, Key::D);
        }),
        ("menu", |rig| {
            let tab = rig.node_rect(Role::Tab, "File");
            rig.press_at(tab.center());
            rig.click("Quit");
        }),
    ];
    for (way, quit) in ways {
        let mut rig = open_with(&quiet());
        rig.describe("mine");
        quit(&mut rig);
        rig.harness.run_steps(3);
        assert!(rig.is_asked(UNSAVED_TITLE), "{way}");
        assert!(!rig.is_asked(QUIT_CONFIRM_TITLE), "{way}");
        assert_eq!(rig.next(), Some(&Next::Quit), "{way}");
        // Asking again changes nothing.
        rig.close_window();
        assert!(rig.is_asked(UNSAVED_TITLE) && rig.app().is_running, "{way}");
        rig.give(CANCEL);
        assert!(rig.is_unsaved() && rig.app().is_running, "{way}");
        assert!(!rig.app().quit_confirm_open, "{way}");
    }
}

#[test]
fn discard_then_cancel_quit_keeps_the_changes() {
    let mut rig = open_with(&quiet());
    rig.describe("mine");
    let mine = rig.document().text().to_string();
    rig.close_window();
    rig.give(DISCARD);
    assert!(rig.is_asked(QUIT_CONFIRM_TITLE));
    rig.give(QUIT_CANCEL);
    assert!(!rig.app().quit_confirm_open);
    assert_eq!(rig.document().text(), mine);
    assert!(rig.is_unsaved());
}

#[test]
fn half_typed_text_counts_as_unsaved() {
    let accept = Named::Step("accept".to_string());
    let timeout = Field {
        owner: Owner::Workflow,
        name: "Minutes".to_string(),
    };
    for is_name in [true, false] {
        let mut rig = open_with(&quiet());
        rig.act(|app| {
            app.change_workflow(|document| {
                if is_name {
                    document.type_name(accept.clone(), "agree".to_string());
                } else {
                    let bad = Unfinished {
                        text: "9y".to_string(),
                        why: "use a whole number".to_string(),
                    };
                    document.set_unfinished(&timeout, Some(bad));
                }
                Ok(())
            });
        });
        rig.close_window();
        assert!(rig.is_asked(UNSAVED_TITLE));
        rig.press(Key::Enter);
        rig.settle();
        if is_name {
            assert!(rig.on_disk().contains("agree"));
            assert!(rig.app().quit_confirm_open);
            continue;
        }
        // The person is told which field, and can still choose.
        let why = "Error: Finish `Minutes` first: use a whole number";
        let error = rig.harness.get_by_role_and_label(Role::Alert, why);
        let error = error.rect();
        let save = rig.choice(SAVE).expect("the question is still there");
        assert!(error.bottom() < save.top());
        assert_eq!(
            rig.document().unfinished_in(&timeout).expect("kept").text,
            "9y"
        );
        rig.give(CANCEL);
        assert_eq!(
            rig.document().unfinished_in(&timeout).expect("kept").text,
            "9y"
        );
        assert!(!rig.is_shown(why), "it was about the question");
    }
}

// ------------------------------------------------------------- the file on disk

#[test]
fn difference_shows_both_versions() {
    let mut rig = open_with(&quiet());
    rig.describe("my words");
    let mine = rig.document().text().to_string();
    rig.ask_about_the_file();
    assert_eq!(rig.on(), CANCEL, "what loses nothing");
    assert!(rig.reads("their words") && rig.reads("my words"));
    assert_eq!(rig.on_disk(), theirs().to_string(), "nothing was written");

    rig.give(LOAD_FROM_DISK);
    assert_eq!(rig.document().text(), theirs().to_string());
    assert!(!rig.is_unsaved());
    rig.act(|app| {
        app.change_workflow(|document| {
            assert!(document.undo());
            Ok(())
        });
    });
    assert_eq!(rig.document().text(), mine);

    rig.write("flow", &quiet().to_string());
    rig.act(|app| app.save_workflow());
    rig.settle();
    rig.give(OVERWRITE);
    assert_eq!(rig.on_disk(), mine);
    assert!(!rig.is_unsaved());
}

#[test]
fn deleted_file_says_so() {
    let mut rig = open_with(&quiet());
    rig.describe("mine");
    std::fs::remove_file(rig.path("flow")).expect("remove");
    rig.act(|app| app.save_workflow());
    rig.settle();
    assert!(rig.is_asked(DELETED_TITLE) && !rig.is_asked(CHANGED_TITLE));
    assert!(
        rig.choice(LOAD_FROM_DISK).is_none(),
        "there is nothing to load"
    );
    assert_eq!(rig.on(), CANCEL);
    rig.give(OVERWRITE);
    assert_eq!(rig.on_disk(), rig.document().text());
}

#[test]
fn what_is_not_compared_is_named() {
    let mut rig = open_with(&quiet());
    rig.write("flow", &theirs().to_string());
    rig.act(|app| {
        app.save_workflow();
        // The person goes on during the save.
        let minutes = Field {
            owner: Owner::Workflow,
            name: "Minutes".to_string(),
        };
        let bad = Unfinished {
            text: "9y".to_string(),
            why: "use a whole number".to_string(),
        };
        app.change_workflow(|document| {
            document.set_unfinished(&minutes, Some(bad));
            Ok(())
        });
    });
    rig.settle();
    assert!(rig.is_asked(CHANGED_TITLE));
    assert!(rig.is_shown(LEFT_OUT));
    assert!(rig.is_shown("`Minutes`: 9y"));
}

// -------------------------------------------------------------------- the start

#[test]
fn start_lists_agents_commands_and_warnings() {
    // Longer than what a message in the chat shows of a command.
    let long = format!("echo {}THE-END", "word ".repeat(120));
    let sly = "rm -rf ./x\u{202e} # **bold** [link](http://x) `code`\n  second line";
    let workflow = json!({
        "version": 1,
        "name": "flow",
        "inputs": { "unused": {} },
        "roles": {
            "coder": { "agent": "general", "model": "some/model" },
            "judge": { "agent": "general" },
        },
        "steps": {
            "build": { "type": "command", "run": long },
            "clean": { "type": "command", "run": sly },
            "make": { "type": "agent", "role": "coder", "prompt": "Do it" },
            "review": {
                "type": "check", "role": "judge", "prompt": "Is it good?",
                "repeat": { "from": "make", "max_attempts": 3 },
            },
            "test": { "type": "check", "run": "make test" },
            "accept": { "type": "approval", "message": "All **fine**?" },
        },
        "links": [{ "from": "make", "on": "done", "to": "review" }],
    });
    let mut rig = open_with(&workflow);
    let warnings: Vec<String> = rig
        .document()
        .issues()
        .iter()
        .map(|issue| issue.message.clone())
        .collect();
    assert!(!warnings.is_empty(), "the test needs one");
    rig.ask_to_start();
    for text in [
        "build: command",
        &long,
        "clean: command",
        "rm -rf ./x\\u{202e} # **bold** [link](http://x) `code`\n  second line",
        "make: agent general on some/model",
        "review: check by agent general, repeats from make up to 3 attempts",
        "test: check by command",
        "make test",
        "accept: asks you to approve",
        "All **fine**?",
    ] {
        assert!(rig.is_shown(text), "{text}");
    }
    for warning in warnings {
        assert!(rig.reads(&warning), "{warning}");
    }
    assert!(rig.reads("Warning: "));
    assert_eq!(rig.run_count(), 0);
}

#[test]
fn start_needs_its_required_inputs() {
    let mut rig = open_with(&with_inputs());
    rig.ask_to_start();
    assert_eq!(rig.on(), "goal", "the first field");
    assert_eq!(rig.typed_inputs(), [("tone", "calm")]);
    rig.give(START);
    assert!(rig.is_asked(START_TITLE));
    let error = rig.app().workflow_editor.error.clone().expect("a reason");
    assert!(error.contains("goal"), "{error}");
    assert!(rig.is_shown(&format!("Error: {error}")));
    assert_eq!(rig.run_count(), 0);
    assert_eq!(rig.on(), "goal", "where it has to be typed");

    rig.type_text("ship it");
    rig.give(START);
    assert!(rig.app().workflow_question().is_none());
    assert_eq!(rig.run_count(), 1);
    assert!(rig.app().workflow_pane.shown);
    let runs = rig.app().storage.workflow_runs(1).expect("runs");
    let inputs: Value = serde_json::from_str(&runs[0].inputs_json).expect("inputs");
    assert_eq!(
        inputs,
        json!({ "goal": "ship it", "note": "", "tone": "calm" })
    );
}

#[test]
fn enter_in_an_input_field_does_not_start() {
    let mut rig = open_with(&with_inputs());
    rig.ask_to_start();
    rig.type_text("ship");
    for _ in 0..3 {
        rig.press(Key::Enter);
    }
    rig.settle();
    assert!(rig.is_asked(START_TITLE));
    assert_eq!(rig.run_count(), 0);
    assert_eq!(rig.on(), "goal", "typing can go on");
    rig.type_text(" it");
    assert_eq!(rig.typed_inputs()[0], ("goal", "ship it"));

    // One window at a time: each holds the lock of the global config.
    drop(rig);

    // Without inputs the first focus is on what starts nothing.
    let mut rig = open_with(&quiet());
    rig.ask_to_start();
    assert_eq!(rig.on(), CANCEL);
}

#[test]
fn a_failed_start_keeps_the_question_and_what_was_typed() {
    let mut rig = open_with(&with_inputs());
    rig.ask_to_start();
    rig.type_text("ship it");
    rig.block_saving();
    rig.give(START);
    assert!(rig.is_asked(START_TITLE));
    assert!(rig.reads("not a regular file"));
    assert_eq!(rig.typed_inputs()[0], ("goal", "ship it"));
    assert_eq!(rig.run_count(), 0);
}

#[test]
fn long_lists_scroll_and_keep_the_buttons_visible() {
    let mut workflow = with_inputs();
    for at in 0..60 {
        workflow["steps"][format!("s{at:02}")] =
            json!({ "type": "approval", "message": format!("Is {at} fine?") });
    }
    for size in [vec2(1600.0, 1000.0), vec2(520.0, 420.0)] {
        let mut rig = open_with(&workflow);
        rig.ask_to_start();
        rig.harness.set_size(size);
        rig.harness.run_steps(5);
        let window = Rect::from_min_size(egui::Pos2::ZERO, size);
        let last = "s59: asks you to approve";
        let place = |rig: &Rig| rig.harness.get_by_label(last).rect();
        let buttons = [START, CANCEL].map(|it| rig.choice(it).expect(it));
        for at in buttons {
            assert!(window.contains_rect(at), "{at} in {size}");
        }
        let top = buttons[0].top();
        assert!(place(&rig).top() > top, "it is not in sight at first");
        for _ in 0..40 {
            rig.press(Key::PageDown);
        }
        rig.harness.run_steps(30);
        assert!(place(&rig).bottom() < top, "{} in {size}", place(&rig));
        assert_eq!([START, CANCEL].map(|it| rig.choice(it).expect(it)), buttons);
        assert_eq!(rig.run_count(), 0);
    }
}

/// What is further down than the dialog is high.
#[test]
fn the_rows_of_a_long_list_do_not_overlap() {
    let mut workflow = quiet();
    for at in 0..40 {
        workflow["steps"][format!("s{at:02}")] =
            json!({ "type": "approval", "message": format!("Is {at:02} fine?") });
    }
    let mut rig = open_with(&workflow);
    rig.ask_to_start();
    let mut above = f32::NEG_INFINITY;
    for at in 0..40 {
        for text in [
            format!("s{at:02}: asks you to approve"),
            format!("Is {at:02} fine?"),
        ] {
            let row = rig.harness.get_by_label(&text).rect();
            assert!(row.top() >= above, "{text}: {row} starts above {above}");
            above = row.bottom();
        }
    }
}

#[test]
fn a_narrow_window_shows_the_whole_question() {
    for size in [vec2(420.0, 640.0), vec2(300.0, 500.0)] {
        let mut rig = open_with(&quiet());
        rig.describe("mine");
        rig.ask_about_the_file();
        rig.harness.set_size(size);
        rig.harness.run_steps(5);
        let window = Rect::from_min_size(egui::Pos2::ZERO, size);
        let title = rig
            .harness
            .get_by_role_and_label(Role::Dialog, CHANGED_TITLE);
        let left = title.rect().left();
        assert!(window.contains_rect(title.rect()), "{}", title.rect());
        for label in [LOAD_FROM_DISK, OVERWRITE, CANCEL] {
            let at = rig.choice(label).expect(label);
            assert!(
                window.contains_rect(at) && at.left() >= left,
                "{label}: {at}"
            );
        }
    }
}

/// What is typed is needed first, and what runs is not below a long list.
#[test]
fn the_start_shows_inputs_then_steps_then_warnings() {
    let mut workflow = with_inputs();
    for at in 0..12 {
        workflow["steps"][format!("s{at:02}")] =
            json!({ "type": "command", "run": format!("make part-{at}") });
    }
    let mut rig = open_with(&workflow);
    let count = rig.document().issues().len();
    assert!(count > 20, "the test needs many");
    rig.ask_to_start();
    let line = format!("{count} warnings are listed below the steps");
    let labels = rig.harness.query_all_by_label_contains("Warning: ");
    let warnings: Vec<Rect> = labels.map(|label| label.rect()).collect();
    assert_eq!(warnings.len(), count);
    // The pane behind it has headings of the same names, and is drawn first.
    let top = |label: &str| {
        let last = rig.harness.query_all_by_label(label).last();
        last.expect(label).rect().top()
    };
    let first = warnings.iter().map(Rect::top).fold(f32::MAX, f32::min);
    let tops = [
        top("Inputs"),
        top(&line),
        top("Steps"),
        top("accept: asks you to approve"),
        top("s11: command"),
        top("Warnings"),
        first,
    ];
    assert!(tops.is_sorted(), "{tops:?}");
    assert!(top("Steps") < rig.choice(START).expect("Start").top());

    drop(rig);
    let mut rig = open_with(&with_inputs());
    rig.ask_to_start();
    assert!(!rig.reads("warning") && !rig.reads("Warning"));
}

/// Whatever is not drawn would hide a part of what runs.
#[test]
fn nothing_in_the_start_question_is_hidden() {
    let sly = |text: &str| format!("{text}\u{200b}\u{202e}\u{feff}\u{e0041}\u{305}");
    let seen =
        |text: &str| format!("{text}\\u{{200b}}\\u{{202e}}\\u{{feff}}\\u{{e0041}}\\u{{305}}");
    let workflow = json!({
        "version": 1,
        "name": "flow",
        "inputs": { "goal": { "default": sly("calm") }, "plain": { "default": "calm" } },
        "roles": { "coder": { "agent": sly("general"), "model": sly("some/model") } },
        "steps": {
            "accept": { "type": "approval", "message": sly("Fine?") },
            "clean": { "type": "command", "run": format!("{}\r\nls", sly("rm")) },
            "make": { "type": "agent", "role": "coder", "prompt": "Do it" },
            "test": { "type": "check", "run": sly("make test") },
        },
    });
    let mut rig = open_with(&quiet());
    // Only what is shown counts here, so it need not be able to run.
    let loaded = LoadedWorkflow {
        workflow: Arc::new(Workflow::parse(&workflow.to_string()).expect("workflow")),
        source: workflow.to_string(),
        warnings: vec![Issue {
            step: Some(sly("make")),
            severity: Severity::Warning,
            message: sly("careful"),
        }],
        blueprints: Default::default(),
    };
    let inputs = [("goal", sly("calm")), ("plain", "calm".to_string())];
    let inputs = inputs.map(|(name, value)| (name.to_string(), value));
    rig.act(|app| {
        app.workflow_editor.question = Some(Question::Start {
            loaded,
            inputs: inputs.into(),
            unpriced: Vec::new(),
        });
    });
    rig.harness.run_steps(3);
    for text in [
        seen("Fine?"),
        format!("{}\\u{{d}}\nls", seen("rm")),
        format!("make: agent {} on {}", seen("general"), seen("some/model")),
        seen("make test"),
        format!("Warning: step {}: {}", seen("make"), seen("careful")),
        // Beside the field, which keeps the value.
        seen("calm"),
    ] {
        assert!(rig.is_shown(&text), "{text}");
    }
    assert!(!rig.is_shown("calm"), "a plain value is only in its field");
    assert_eq!(rig.typed_inputs()[0], ("goal", &*sly("calm")));
}

/// The first and the last of each range with characters that may be drawn as
/// nothing: all marks, format characters and controls of Unicode 17, the skin
/// tones, the fillers that [`visible`] writes out, and what lies between them.
///
/// Of all others up to U+1FFFF none was drawn as nothing when this was written.
/// They are left out because egui takes more than a minute to draw them.
const MAYBE_NOTHING: &[u32] = &[
    0x0, 0x1f, 0x7f, 0xad, 0x300, 0x36f, 0x483, 0x489, 0x591, 0x5c7, 0x600, 0x61c, 0x64b, 0x65f,
    0x670, 0x670, 0x6d6, 0x6ed, 0x70f, 0x711, 0x730, 0x74a, 0x7a6, 0x7b0, 0x7eb, 0x7fd, 0x816,
    0x82d, 0x859, 0x85b, 0x890, 0x89f, 0x8ca, 0x903, 0x93a, 0x963, 0x981, 0x983, 0x9bc, 0x9e3,
    0x9fe, 0xa03, 0xa3c, 0xa51, 0xa70, 0xa83, 0xabc, 0xacd, 0xae2, 0xae3, 0xafa, 0xb03, 0xb3c,
    0xb63, 0xb82, 0xb82, 0xbbe, 0xbd7, 0xc00, 0xc04, 0xc3c, 0xc63, 0xc81, 0xc83, 0xcbc, 0xd03,
    0xd3b, 0xd63, 0xd81, 0xd83, 0xdca, 0xddf, 0xdf2, 0xdf3, 0xe31, 0xe4e, 0xeb1, 0xece, 0xf18,
    0xf19, 0xf35, 0xf3f, 0xf71, 0xfc6, 0x102b, 0x103e, 0x1056, 0x109d, 0x115f, 0x1160, 0x135d,
    0x135f, 0x1712, 0x1715, 0x1732, 0x1734, 0x1752, 0x1753, 0x1772, 0x1773, 0x17b4, 0x17dd, 0x180b,
    0x180f, 0x1885, 0x1886, 0x18a9, 0x18a9, 0x1920, 0x193b, 0x1a17, 0x1a1b, 0x1a55, 0x1a7f, 0x1ab0,
    0x1aeb, 0x1b00, 0x1b04, 0x1b34, 0x1b44, 0x1b6b, 0x1b82, 0x1ba1, 0x1bad, 0x1be6, 0x1bf3, 0x1c24,
    0x1c37, 0x1cd0, 0x1cf9, 0x1dc0, 0x1dff, 0x200b, 0x200f, 0x2028, 0x202e, 0x2060, 0x206f, 0x20d0,
    0x20f0, 0x2800, 0x2800, 0x2cef, 0x2cf1, 0x2d7f, 0x2d7f, 0x2de0, 0x2dff, 0x302a, 0x302f, 0x3099,
    0x309a, 0x3164, 0x3164, 0xa66f, 0xa67d, 0xa69e, 0xa69f, 0xa6f0, 0xa6f1, 0xa802, 0xa80b, 0xa823,
    0xa82c, 0xa880, 0xa881, 0xa8b4, 0xa8c5, 0xa8e0, 0xa8ff, 0xa926, 0xa92d, 0xa947, 0xa953, 0xa980,
    0xa983, 0xa9b3, 0xa9c0, 0xa9e5, 0xa9e5, 0xaa29, 0xaa4d, 0xaa7b, 0xaa7d, 0xaab0, 0xaac1, 0xaaeb,
    0xaaf6, 0xabe3, 0xabed, 0xfb1e, 0xfb1e, 0xfe00, 0xfe0f, 0xfe20, 0xfe2f, 0xfeff, 0xfeff, 0xff9e,
    0xffa0, 0xfff0, 0xfffb, 0x101fd, 0x101fd, 0x102e0, 0x102e0, 0x10376, 0x1037a, 0x10a01, 0x10a0f,
    0x10a38, 0x10a3f, 0x10ae5, 0x10ae6, 0x10d24, 0x10d27, 0x10d69, 0x10d6d, 0x10eab, 0x10eac,
    0x10efa, 0x10eff, 0x10f46, 0x10f50, 0x10f82, 0x10f85, 0x11000, 0x11002, 0x11038, 0x11046,
    0x11070, 0x11082, 0x110b0, 0x110cd, 0x11100, 0x11102, 0x11127, 0x11134, 0x11145, 0x11146,
    0x11173, 0x11182, 0x111b3, 0x111cf, 0x1122c, 0x11241, 0x112df, 0x112ea, 0x11300, 0x11303,
    0x1133b, 0x11374, 0x113b8, 0x113e2, 0x11435, 0x11446, 0x1145e, 0x1145e, 0x114b0, 0x114c3,
    0x115af, 0x115c0, 0x115dc, 0x115dd, 0x11630, 0x11640, 0x116ab, 0x116b7, 0x1171d, 0x1172b,
    0x1182c, 0x1183a, 0x11930, 0x11943, 0x119d1, 0x119e4, 0x11a01, 0x11a0a, 0x11a33, 0x11a5b,
    0x11a8a, 0x11a99, 0x11b60, 0x11b67, 0x11c2f, 0x11c3f, 0x11c92, 0x11cb6, 0x11d31, 0x11d47,
    0x11d8a, 0x11d97, 0x11ef3, 0x11f03, 0x11f34, 0x11f42, 0x11f5a, 0x11f5a, 0x13430, 0x13455,
    0x1611e, 0x1612f, 0x16af0, 0x16af4, 0x16b30, 0x16b36, 0x16f4f, 0x16f92, 0x16fe4, 0x16ff1,
    0x1bc9d, 0x1bca3, 0x1cf00, 0x1cf46, 0x1d165, 0x1d18b, 0x1d1aa, 0x1d1ad, 0x1d242, 0x1d244,
    0x1da00, 0x1da84, 0x1da9b, 0x1daaf, 0x1e000, 0x1e02a, 0x1e08f, 0x1e08f, 0x1e130, 0x1e136,
    0x1e2ae, 0x1e2ae, 0x1e2ec, 0x1e2ef, 0x1e4ec, 0x1e4ef, 0x1e5ee, 0x1e5ef, 0x1e6e3, 0x1e6f5,
    0x1e8d0, 0x1e8d6, 0x1e944, 0x1e94a, 0x1f3fb, 0x1f3ff, 0xe0000, 0xe0fff,
];

/// No character is left alone that egui draws as nothing after a letter. Blanks
/// are not meant: they are as wide as they look.
#[test]
fn no_character_is_drawn_as_nothing() {
    let ctx = egui::Context::default();
    codemason_gui::fonts::install(&ctx, craft_ui::fonts::SystemFonts::Off);
    ctx.run_ui(egui::RawInput::default(), |_| {})
        .textures_delta
        .clear();
    let ranges = MAYBE_NOTHING.chunks(2).flat_map(|it| it[0]..=it[1]);
    let (left_alone, written): (Vec<char>, Vec<char>) = ranges
        .filter_map(char::from_u32)
        .partition(|c| visible(&c.to_string()) == c.to_string());
    let left_alone: Vec<char> = left_alone
        .into_iter()
        .filter(|c| !c.is_whitespace())
        .collect();
    for font in [
        egui::FontId::monospace(14.0),
        egui::FontId::proportional(14.0),
    ] {
        let mut hidden = Vec::new();
        for some in left_alone.chunks(100) {
            // Each has a line of its own: a glyph looks different at another
            // place in the line.
            let lines: String = some.iter().map(|c| format!("\nr{c}")).collect();
            let galley = ctx.fonts_mut(|fonts| {
                fonts.layout_no_wrap(format!("r{lines}"), font.clone(), egui::Color32::WHITE)
            });
            assert_eq!(galley.rows.len(), some.len() + 1, "a row for each");
            let mut rows = galley.rows.iter().map(|row| {
                let drawn = row.glyphs.iter().map(|glyph| glyph.uv_rect);
                drawn.filter(|uv| !uv.is_nothing()).collect::<Vec<_>>()
            });
            let alone = rows.next().expect("the letter alone");
            let nothing = some.iter().zip(rows).filter(|(_, row)| *row == alone);
            hidden.extend(nothing.map(|(c, _)| *c));
        }
        let marks = hidden.len();
        assert!(marks > 100, "only {marks} marks depend on the font");
        for c in hidden.iter().chain(&written) {
            let shown = written_out(&ctx, &font, &format!("r{c}"));
            assert_eq!(shown, format!("r{}", c.escape_unicode()));
        }
    }
}

#[test]
fn a_long_default_is_shown_in_full() {
    let long = "all the words of a goal that nobody could read in one line ".repeat(4);
    let mut workflow = with_inputs();
    workflow["inputs"]["goal"] = json!({ "default": long });
    let mut rig = open_with(&workflow);
    rig.ask_to_start();
    let field = |rig: &Rig, role, name| {
        let mut fields = rig.harness.query_all_by_role_and_label(role, name);
        fields.next().is_some()
    };
    assert!(field(&rig, Role::MultilineTextInput, "goal"));
    assert!(field(&rig, Role::TextInput, "tone"));
    // It stays the same field when the text gets shorter.
    rig.press_with(CTRL, Key::A);
    rig.type_text("x");
    assert_eq!(rig.typed_inputs()[0], ("goal", "x"));
    assert!(field(&rig, Role::MultilineTextInput, "goal"));
}

/// A person sees where they type, however long the question is.
#[test]
fn the_focus_of_the_question_is_in_sight() {
    let mut workflow = quiet();
    for at in 0..20 {
        workflow["inputs"][format!("in{at:02}")] = json!({ "required": at >= 18 });
    }
    let mut rig = open_with(&workflow);
    rig.ask_to_start();
    assert_eq!(rig.on(), "in00");
    rig.give(START);
    assert_eq!(rig.on(), "in18", "the first one that is missing");
    let field = rig.node_rect(Role::TextInput, "in18");
    let start = rig.choice(START).expect("Start").top();
    assert!(field.bottom() < start, "{field} is below {start}");
}

// ----------------------------------------------------------------- all of them

#[test]
fn a_failed_save_shows_its_reason_in_the_question() {
    let mut rig = open_with(&quiet());
    rig.describe("mine");
    rig.block_saving();
    rig.close_window();
    rig.give(SAVE);
    assert!(rig.is_asked(UNSAVED_TITLE) && rig.is_open());
    let error = rig.app().workflow_editor.error.clone().expect("a reason");
    assert!(error.contains("not a regular file"), "{error}");
    let shown = format!("Error: {error}");
    let alert = rig
        .harness
        .get_by_role_and_label(Role::Alert, &shown)
        .rect();
    assert!(alert.bottom() < rig.choice(SAVE).expect("Save").top());
    assert_eq!(rig.on(), SAVE);

    std::fs::remove_dir(rig.path("flow")).expect("remove");
    rig.write("flow", &quiet().to_string());
    rig.press(Key::Enter);
    rig.settle();
    assert!(rig.is_asked(QUIT_CONFIRM_TITLE), "it goes on");
    assert!(!rig.is_unsaved());
}

#[test]
fn one_press_answers_one_question() {
    // A key that is held down.
    let mut rig = open_with(&quiet());
    rig.describe("mine");
    rig.close_window();
    rig.press(Key::Tab);
    assert_eq!(rig.on(), DISCARD);
    for _ in 0..20 {
        rig.hold(Key::Enter);
    }
    assert!(rig.is_asked(QUIT_CONFIRM_TITLE), "it was not answered too");
    assert!(rig.app().is_running);

    drop(rig);

    // Or that opened the question.
    let mut rig = open_with(&quiet());
    rig.describe("mine");
    rig.click("Save");
    rig.settle();
    rig.tab_to(Role::Button, "Run");
    for _ in 0..60 {
        rig.hold(Key::Enter);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    rig.settle();
    assert!(rig.is_asked(START_TITLE));
}

/// The key was pressed before the person could see what is asked.
#[test]
fn a_key_from_before_the_question_is_no_answer() {
    let mut rig = open_with(&quiet());
    rig.describe("mine");
    rig.act(|app| app.close_workflow_editor());
    rig.push(&[(Modifiers::NONE, Key::Escape)]);
    rig.harness.run_steps(3);
    assert!(rig.is_asked(UNSAVED_TITLE));
    rig.press(Key::Escape);
    assert!(!rig.is_asked(UNSAVED_TITLE));
}

/// Saving fails at once here, and the same question is asked in the same place.
#[test]
fn a_double_click_is_one_answer() {
    let mut rig = open_with(&quiet());
    let minutes = Field {
        owner: Owner::Workflow,
        name: "Minutes".to_string(),
    };
    let bad = Unfinished {
        text: "9y".to_string(),
        why: "use a whole number".to_string(),
    };
    rig.act(|app| {
        app.change_workflow(|document| {
            document.set_unfinished(&minutes, Some(bad));
            Ok(())
        });
        app.close_workflow_editor();
    });
    rig.harness.run_steps(3);
    rig.press(Key::Enter);
    let number = |rig: &Rig| rig.app().workflow_question().expect("asked").number;
    let before = number(&rig);
    let at = rig.choice(SAVE).expect("Save").center();
    rig.harness.hover_at(at);
    rig.harness.run_steps(2);
    // Two frames of the test are too long for a double click.
    let now = rig.harness.ctx.input(|i| i.time);
    rig.harness.input_mut().time = Some(now);
    for _ in 0..2 {
        rig.push_click(at);
        rig.harness.run_steps(2);
    }
    assert_eq!(number(&rig), before + 1);
}

/// `Quit` lies under both buttons. A second click there would end the app.
#[test]
fn a_double_click_does_not_quit() {
    for label in [SAVE, DISCARD] {
        let mut rig = open_with(&quiet());
        rig.close_window();
        assert!(rig.is_asked(QUIT_CONFIRM_TITLE));
        let quit = rig.choice(QUIT_ACTION).expect("Quit");
        rig.give(QUIT_CANCEL);
        rig.describe("mine");
        rig.close_window();
        let both = rig.choice(label).expect(label).intersect(quit);
        assert!(both.is_positive(), "{label} is over {quit}");
        let at = both.center();
        rig.harness.hover_at(at);
        rig.harness.run_steps(8);

        // The time of the window stands still during the clicks.
        let now = rig.harness.ctx.input(|i| i.time);
        rig.harness.input_mut().time = Some(now);
        rig.push_pointer(at, true);
        rig.push_pointer(at, false);
        rig.step_until("the quit is confirmed", |app| app.quit_confirm_open);
        rig.harness.run_steps(3);
        for _ in 0..3 {
            rig.push_pointer(at, true);
            rig.push_pointer(at, false);
            rig.harness.run_steps(2);
            assert!(rig.app().is_running, "{label}");
            assert!(rig.is_asked(QUIT_CONFIRM_TITLE), "{label}");
        }

        // A new click is an answer.
        rig.harness.input_mut().time = Some(now + 2.0);
        rig.harness.run_steps(2);
        rig.push_pointer(at, true);
        rig.push_pointer(at, false);
        rig.harness.run_steps(2);
        assert!(!rig.app().is_running, "{label}");
    }
}

/// The typed inputs are there again when the person stays.
#[test]
fn the_start_question_waits_for_the_quit_question() {
    let mut rig = open_with(&with_inputs());
    rig.ask_to_start();
    rig.type_text("ship it");
    rig.close_window();
    assert!(rig.is_asked(QUIT_CONFIRM_TITLE) && !rig.is_asked(START_TITLE));
    for _ in 0..5 {
        rig.hold(Key::Escape);
    }
    rig.harness.run_steps(3);
    assert!(rig.app().is_running && !rig.is_asked(QUIT_CONFIRM_TITLE));
    assert!(rig.is_asked(START_TITLE), "one press, one answer");
    assert_eq!(rig.typed_inputs()[0], ("goal", "ship it"));
    assert_eq!(rig.on(), "goal");
    rig.give(START);
    assert_eq!(rig.run_count(), 1);
}

/// Keys of one frame that hold each other back for later frames. The last Enter
/// would answer a question that comes up meanwhile.
fn held_back() -> [Vec<Event>; 6] {
    let key = |key, modifiers| {
        [true, false].map(|pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        })
    };
    let plain = |it| key(it, Modifiers::NONE);
    let late = [&[Event::Text("z".into())][..], &plain(Key::Enter)].concat();
    let tab_key = key(Key::Num2, Modifiers::ALT);
    [
        // The prompt holds back what follows its own keys.
        [&plain(Key::Tab)[..], &late].concat(),
        [&plain(Key::Tab)[..], &plain(Key::ArrowRight), &late].concat(),
        // The window holds back what follows a key of the tabs.
        [&tab_key[..], &late].concat(),
        [&tab_key[..], &plain(Key::ArrowRight), &late].concat(),
        [&tab_key[..], &plain(Key::Tab), &late].concat(),
        // Both do, so that some of it waits for two frames.
        [&plain(Key::Tab)[..], &tab_key, &late].concat(),
    ]
}

impl Rig {
    /// Types into the prompt, which has the keyboard then.
    fn type_into_prompt(&mut self, text: &str) {
        self.press_with(Modifiers::ALT, Key::Num1);
        self.harness
            .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
            .focus();
        self.harness.run_steps(2);
        self.type_text(text);
        assert_eq!(self.app().session.input, text);
    }

    /// Adds Enter and then `events` to the next frame.
    fn push_enter_and(&mut self, events: &[Event]) {
        self.push(&[(Modifiers::NONE, Key::Enter)]);
        self.harness.input_mut().events.extend_from_slice(events);
    }
}

/// The question was not on the screen when they were pressed.
#[test]
fn keys_that_were_held_back_do_not_quit() {
    let mut wrong = Vec::new();
    for (at, events) in held_back().into_iter().enumerate() {
        let mut rig = open_with(&quiet());
        // With the blank no completion is open that would take the Enter.
        rig.type_into_prompt("/quit ");
        rig.push_enter_and(&events);
        rig.harness.run_steps(8);
        if !rig.app().is_running {
            wrong.push(format!("{at}: ended the app"));
            continue;
        }
        if !rig.is_asked(QUIT_CONFIRM_TITLE) || rig.app().quit_confirm_is_quit() {
            wrong.push(format!("{at}: reached the question"));
            continue;
        }
        rig.give(QUIT_CANCEL);
        rig.harness.run_steps(5);
        assert!(!rig.app().quit_confirm_open, "{at}");
        assert_eq!(rig.app().session.input, "", "{at}: nothing comes back");
        // A new press counts.
        rig.act(|app| app.request_quit());
        rig.harness.run_steps(2);
        rig.press(Key::ArrowRight);
        rig.press(Key::Enter);
        assert!(!rig.app().is_running, "{at}");
    }
    assert_eq!(wrong, [""; 0]);
}

/// The pane of the editor holds keys back as well.
#[test]
fn keys_that_the_editor_held_back_do_not_quit() {
    let mut rig = open_with(&quiet());
    rig.press_with(Modifiers::ALT, Key::Num2);
    rig.harness.event_modifiers(Event::Copy, CTRL);
    rig.harness.run_steps(3);
    rig.push(&[
        (CTRL, Key::D),
        (Modifiers::NONE, Key::Delete),
        (Modifiers::NONE, Key::ArrowRight),
        (Modifiers::NONE, Key::Enter),
    ]);
    rig.harness.run_steps(8);
    assert!(rig.app().is_running);
    assert!(rig.is_asked(QUIT_CONFIRM_TITLE));
    assert!(!rig.app().quit_confirm_is_quit());
}

#[test]
fn keys_that_were_held_back_do_not_answer_about_unsaved_changes() {
    let mut wrong = Vec::new();
    for (at, events) in held_back().into_iter().enumerate() {
        let mut rig = open_with(&quiet());
        rig.describe("mine");
        let on_disk = rig.on_disk();
        // The first time, a second pass over the same frame measures the dialog,
        // and that would use the keys up.
        rig.act(|app| app.request_quit());
        rig.harness.run_steps(3);
        rig.give(CANCEL);
        rig.type_into_prompt("/quit ");
        rig.push_enter_and(&events);
        rig.harness.run_steps(8);
        rig.settle();
        if !rig.is_asked(UNSAVED_TITLE) {
            let is_saved = rig.on_disk() != on_disk;
            wrong.push(format!("{at}: answered, saved: {is_saved}"));
            continue;
        }
        assert!(rig.is_unsaved(), "{at}");
        rig.give(CANCEL);
        rig.harness.run_steps(5);
        assert_eq!(rig.app().session.input, "", "{at}: nothing comes back");
    }
    assert_eq!(wrong, [""; 0]);
}

/// Holds keys back while `workflow` is open, lets the question that `ask` brings
/// up come up in the next frame, as it does when a task has ended, and checks
/// that it is not answered.
fn assert_held_back_keys_do_not_answer(title: &str, workflow: &Value, ask: fn(&mut Rig)) {
    let mut wrong = Vec::new();
    let mut rig = open_with(workflow);
    for (at, events) in held_back().into_iter().enumerate() {
        rig.app_mut().session.input.clear();
        ask(&mut rig);
        let question = rig.app_mut().workflow_editor.question.take();
        let on_disk = rig.on_disk();
        rig.harness.run_steps(3);
        rig.type_into_prompt("a");
        rig.harness.input_mut().events.push(Event::Text("b".into()));
        rig.harness.input_mut().events.extend(events);
        rig.harness.step();
        let typed = rig.app().session.input.clone();
        rig.act(|app| app.workflow_editor.question = question);
        rig.harness.run_steps(8);
        rig.settle();
        if !rig.is_asked(title) {
            wrong.push(format!("{at}: answered"));
            continue;
        }
        assert_eq!(rig.on_disk(), on_disk, "{at}");
        assert_eq!(rig.run_count(), 0, "{at}");
        if title == START_TITLE && rig.typed_inputs().iter().any(|(_, it)| it.contains('z')) {
            wrong.push(format!("{at}: typed into an input"));
        }
        rig.give(CANCEL);
        rig.harness.run_steps(5);
        if rig.app().session.input != typed {
            wrong.push(format!("{at}: typed into the prompt"));
        }
    }
    assert_eq!(wrong, [""; 0]);
}

#[test]
fn keys_that_were_held_back_do_not_start_a_workflow() {
    assert_held_back_keys_do_not_answer(START_TITLE, &quiet(), Rig::ask_to_start);
}

#[test]
fn keys_that_were_held_back_do_not_reach_the_inputs_of_a_start() {
    assert_held_back_keys_do_not_answer(START_TITLE, &with_inputs(), Rig::ask_to_start);
}

#[test]
fn keys_that_were_held_back_do_not_answer_about_a_changed_file() {
    assert_held_back_keys_do_not_answer(CHANGED_TITLE, &quiet(), Rig::ask_about_the_file);
}

/// One press of `key`, with the text that it types.
fn pressed(modifiers: Modifiers, key: Key, text: &str) -> Vec<Event> {
    let mut events = vec![Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }];
    if !text.is_empty() {
        events.push(Event::Text(text.into()));
    }
    events
}

/// Who holds a key back until the next frame.
#[derive(Debug, Clone, Copy)]
enum HeldBy {
    Prompt,
    Window,
    Editor,
}

impl HeldBy {
    const ALL: [Self; 3] = [Self::Prompt, Self::Window, Self::Editor];

    /// Draws one frame in which `late` is pressed, but held back.
    fn hold_back(self, rig: &mut Rig, late: &[Event]) {
        let first = match self {
            Self::Prompt => {
                rig.type_into_prompt("a");
                vec![Event::Text("b".into())]
            }
            Self::Window => {
                rig.type_into_prompt("a");
                pressed(Modifiers::ALT, Key::Num2, "")
            }
            Self::Editor => {
                rig.describe("mine");
                rig.press_with(Modifiers::ALT, Key::Num2);
                rig.tab_to(Role::ListBox, STEPS_LABEL);
                pressed(CTRL, Key::Z, "")
            }
        };
        let events = &mut rig.harness.input_mut().events;
        events.extend(first);
        events.extend_from_slice(late);
        rig.harness.step();
    }
}

/// It comes up by itself when a loop ends, and Enter rolls the files back.
#[test]
fn keys_that_were_held_back_do_not_roll_back() {
    let mut wrong = Vec::new();
    for by in HeldBy::ALL {
        let mut rig = open_with(&quiet());
        by.hold_back(&mut rig, &pressed(Modifiers::NONE, Key::Enter, ""));
        let typed = rig.app().session.input.clone();
        rig.app_mut().session.pending_rollback = Some(RollbackOfferState {
            session_id: "no-such-session".to_string(),
            status: "completed".to_string(),
            iterations: 1,
            diffstat: "1 file changed".to_string(),
            files: vec!["src/lib.rs".to_string()],
            ..RollbackOfferState::default()
        });
        rig.harness.run_steps(8);
        if rig.app().session.pending_rollback.is_none() {
            wrong.push(format!("{by:?}: answered"));
            continue;
        }
        assert!(rig.is_asked(ROLLBACK_TITLE), "{by:?}");
        // A new press counts, and the old one does not come back after it.
        rig.press(Key::Escape);
        rig.harness.run_steps(5);
        assert!(rig.app().session.pending_rollback.is_none(), "{by:?}");
        assert_eq!(rig.app().session.input, typed, "{by:?}");
        assert_eq!(rig.app().session.messages.len(), 0, "{by:?}");
    }
    assert_eq!(wrong, [""; 0]);
}

/// The window can stand still for longer than a request waits for its answer.
#[test]
fn a_key_that_was_held_back_does_not_grant_a_permission() {
    let mut rig = open_with(&quiet());
    HeldBy::Window.hold_back(&mut rig, &pressed(Modifiers::NONE, Key::Y, "y"));
    let app = rig.app_mut();
    app.session.permission_queue.push_back(PermissionRequest {
        id: "asked".to_string(),
        session_id: "no-such-session".to_string(),
        permission: "bash".to_string(),
        patterns: vec!["true".to_string()],
        metadata: Value::Null,
        tool_call_id: None,
    });
    app.note_permission_front();
    app.advance_permission_clock_for_tests(std::time::Duration::from_secs(1));
    rig.harness.run_steps(8);
    assert_eq!(rig.app().session.permission_queue.len(), 1);
    assert!(
        rig.app().permission_answerable(),
        "only the key was dropped"
    );
    assert_eq!(rig.app().session.input, "a");
}

/// What follows the key that opens a dialog is meant for the dialog.
#[test]
fn a_dialog_that_a_key_opened_gets_the_keys_that_were_held_back() {
    let palette = || pressed(CTRL, Key::P, "");
    let letter = || pressed(Modifiers::NONE, Key::F, "f");
    let query = |rig: &Rig| rig.app().palette.as_ref().map(|it| it.query.clone());
    // The first time, a second pass over the same frame measures the dialog, and
    // that would use the keys up.
    let open = || {
        let mut rig = open_with(&quiet());
        rig.press_with(CTRL, Key::P);
        rig.press(Key::Escape);
        assert!(rig.app().palette.is_none());
        rig
    };

    // The window holds back the key of the tab, and the editor its own key.
    for held in [(Modifiers::ALT, Key::Num2), (CTRL, Key::Z)] {
        let mut rig = open();
        rig.press_with(Modifiers::ALT, Key::Num2);
        rig.tab_to(Role::ListBox, STEPS_LABEL);
        let events = [palette(), pressed(held.0, held.1, ""), letter()].concat();
        rig.harness.input_mut().events.extend(events);
        rig.harness.run_steps(8);
        assert_eq!(query(&rig).as_deref(), Some("f"), "{held:?}");
    }

    // The prompt holds back the Enter, which runs the first entry.
    let mut rig = open();
    rig.type_into_prompt("a");
    let enter = pressed(Modifiers::NONE, Key::Enter, "");
    let events = [palette(), letter(), enter].concat();
    rig.harness.input_mut().events.extend(events);
    rig.harness.step();
    assert!(rig.app().palette.is_some());
    rig.harness.run_steps(8);
    assert!(rig.app().palette.is_none());
}

#[test]
fn one_dialog_at_a_time() {
    let mut rig = open_with(&quiet());
    rig.describe("mine");
    rig.act(|app| {
        app.close_workflow_editor();
        app.notice_open = true;
        app.notice_title = "Notice".to_string();
    });
    about::open(&rig.harness.ctx);
    rig.harness.run_steps(3);
    assert!(rig.is_asked("Notice") && !rig.is_asked(UNSAVED_TITLE));

    // The Escape that answers it is not an answer to what is behind it.
    rig.push(&[(Modifiers::NONE, Key::Escape)]);
    rig.harness.run_steps(3);
    assert!(!rig.app().notice_open);
    assert!(!rig.is_asked("Notice"));
    assert!(rig.is_asked(UNSAVED_TITLE));
    assert_eq!(rig.on(), SAVE);
    // egui adds a node without a name around each.
    let dialogs = rig.harness.query_all_by_role(Role::Dialog);
    let names: Vec<_> = dialogs
        .filter_map(|dialog| dialog.accesskit_node().label())
        .collect();
    assert_eq!(names, [UNSAVED_TITLE], "the overlay waits");
    rig.press(Key::Escape);
    assert!(rig.app().workflow_question().is_none());
    assert!(about::is_open(&rig.harness.ctx), "it is back");
}

/// Nothing of what is behind it can be used, and nothing typed is lost.
#[test]
fn a_question_over_the_transcript_is_answered_at_once() {
    let mut rig = open_with(&quiet());
    rig.describe("mine");
    rig.press_with(Modifiers::ALT, Key::Num1);
    rig.type_text("a message");
    rig.close_window();
    assert!(rig.is_asked(UNSAVED_TITLE));
    assert_eq!(active(rig.app()), Some(ActiveDialog::WorkflowQuestion));
    for expected in [SAVE, DISCARD, CANCEL, SAVE] {
        assert_eq!(rig.on(), expected, "Tab stays in the dialog");
        rig.type_text("x");
        rig.press(Key::Tab);
    }
    rig.press_with(CTRL, Key::P);
    assert!(rig.app().palette.is_none());
    assert_eq!(rig.app().session.input, "a message");
    // A click beside it is no answer.
    rig.press_at(egui::pos2(8.0, 500.0));
    assert!(rig.is_asked(UNSAVED_TITLE));
    rig.press(Key::Escape);
    assert!(rig.is_unsaved());
    assert_eq!(rig.app().session.input, "a message");
}

/// The pane had the keyboard, so it gets it back.
#[test]
fn the_keyboard_returns_after_the_answer() {
    let mut rig = open_with(&quiet());
    rig.describe("mine");
    rig.click("Fit");
    rig.act(|app| app.close_workflow_editor());
    rig.harness.run_steps(3);
    rig.give(CANCEL);
    rig.type_text("x");
    assert_eq!(rig.app().session.input, "");
    rig.press_with(CTRL, Key::S);
    rig.settle();
    assert!(!rig.is_unsaved(), "its keys work");
}

/// The start lists each teammate of a team step's blueprint, with its agent.
#[test]
fn start_lists_each_teammate_with_its_agent() {
    let workflow = json!({
        "version": 2,
        "name": "flow",
        "steps": {
            "crew": { "type": "team", "blueprint": "pair", "context": "Look at the parser." },
        },
    });
    let mut rig = open_with(&workflow);
    // The blueprint is in the project, beside `.codemason/workflows`.
    // `<project>/.codemason/workflows/flow.json`: three folders up is the project.
    let project = rig
        .path("flow")
        .ancestors()
        .nth(3)
        .expect("project")
        .to_path_buf();
    let dir = project.join(".codemason/blueprints/teams/pair");
    std::fs::create_dir_all(&dir).expect("blueprint folder");
    let spawns = json!([
        { "tool": "team_spawn", "args": { "teammate_name": "al", "agent_type": "general", "prompt": "Look." } },
    ]);
    std::fs::write(dir.join("task-seed.json"), "[]").expect("tasks");
    std::fs::write(dir.join("spawn-prompts.json"), spawns.to_string()).expect("spawns");
    rig.ask_to_start();
    assert!(rig.is_shown("teammate al, agent general"));
}
