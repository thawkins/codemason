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
use codemason_app_core::app::workflow_editor::{Next, Question};
use codemason_app_core::workflow_editor::{
    Edit, Field, Issue, Named, Owner, Severity, Unfinished, Workflow,
};
use codemason_gui::dialogs::confirm::{QUIT_ACTION, QUIT_CANCEL, QUIT_CONFIRM_TITLE};
use codemason_gui::dialogs::workflow_editor::{
    CANCEL, CHANGED_TITLE, DELETED_TITLE, DISCARD, LEFT_OUT, LOAD_FROM_DISK, OVERWRITE, SAVE,
    START, START_TITLE, UNSAVED_TITLE,
};
use codemason_gui::dialogs::{ActiveDialog, about, active};
use codemason_gui::panels::prompt::PROMPT_LABEL;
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
                (Next::Close, true) => None,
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
    };
    let inputs = [("goal", sly("calm")), ("plain", "calm".to_string())];
    let inputs = inputs.map(|(name, value)| (name.to_string(), value));
    rig.act(|app| {
        app.workflow_editor.question = Some(Question::Start {
            loaded,
            inputs: inputs.into(),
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

/// No character is left alone that egui draws as nothing after a letter. Blanks
/// are not meant: they are as wide as they look.
#[test]
fn no_character_is_drawn_as_nothing() {
    let ctx = egui::Context::default();
    codemason_gui::fonts::install(&ctx, craft_ui::fonts::SystemFonts::Off);
    ctx.run_ui(egui::RawInput::default(), |_| {})
        .textures_delta
        .clear();
    // The rest was looked at once; it takes minutes. It has marks too, but no
    // other character that is not drawn.
    let ranges = [
        '\u{0}'..='\u{33ff}',
        '\u{fb00}'..='\u{ffff}',
        '\u{1bc00}'..='\u{1bcff}',
        '\u{1d100}'..='\u{1d1ff}',
        '\u{e0000}'..='\u{e01ff}',
    ];
    let mut hidden = Vec::new();
    let mut marks = 0;
    for font in [
        egui::FontId::monospace(14.0),
        egui::FontId::proportional(14.0),
    ] {
        let glyphs = |text: String| {
            let galley = ctx
                .fonts_mut(|fonts| fonts.layout_no_wrap(text, font.clone(), egui::Color32::WHITE));
            let glyphs = galley.rows.iter().flat_map(|row| row.glyphs.clone());
            let drawn = glyphs.filter(|glyph| !glyph.uv_rect.is_nothing());
            drawn.map(|glyph| glyph.uv_rect).collect::<Vec<_>>()
        };
        let alone = glyphs("r".to_string());
        for c in ranges.clone().into_iter().flatten() {
            let text = format!("r{c}");
            if c.is_whitespace() && visible(&text) == text {
                continue;
            }
            let shown = written_out(&ctx, &font, &text);
            if shown == text {
                if glyphs(text) == alone {
                    hidden.push(c.escape_unicode().to_string());
                }
            } else {
                assert_eq!(shown, format!("r{}", c.escape_unicode()));
                marks += usize::from(visible(&text) == text);
            }
        }
    }
    assert_eq!(hidden, [""; 0]);
    assert!(marks > 100, "only {marks} marks depend on the font");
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
