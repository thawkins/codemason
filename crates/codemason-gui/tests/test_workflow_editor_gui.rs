//! The Editor pane (`codemason_gui::panels::workflow_editor`): changing a
//! workflow by keyboard and mouse, what the pane says, and that nothing typed in
//! it reaches the chat.
//!
//! Every test runs the whole window over real files in a project folder of its
//! own, with an empty user config.

#[path = "support/mod.rs"]
mod support;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use codemason_app_core::app::App;
use codemason_app_core::app::workflow_editor::{Answer, Question};
use codemason_app_core::workflow_editor::{Document, Selection};
use codemason_gui::Shell;
use codemason_gui::dialogs;
use codemason_gui::keys::default_keymap;
use codemason_gui::panels::prompt::PROMPT_LABEL;
use codemason_gui::panels::workflow_editor::{
    ADD_AGENT, ADD_APPROVAL, ADD_CHECK, ADD_COMMAND, ANSWER_NEEDED, ARRANGE, CREATE, FIT,
    NAME_LABEL, NO_PROBLEMS, REDO, RUN, SAVE, SETTINGS_LABEL, STEPS_LABEL, UNDO, UNSAVED,
    workflow_editor_ui,
};
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, Pos2, Rect, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::{Value, json};

const WINDOW: egui::Vec2 = vec2(1600.0, 1000.0);

/// `Ctrl` as the window reports it on Linux.
const CTRL: Modifiers = Modifiers {
    ctrl: true,
    command: true,
    ..Modifiers::NONE
};

/// `build` (a command), which leads to the approval `accept`.
fn flow() -> Value {
    json!({
        "version": 1,
        "name": "flow",
        "steps": {
            "accept": { "type": "approval", "message": "Fine?" },
            "build": { "type": "command", "run": "true" },
        },
        "links": [{ "from": "build", "on": "done", "to": "accept" }],
    })
}

/// A running window over a project folder of its own.
struct Rig {
    runtime: tokio::runtime::Runtime,
    harness: Harness<'static, Shell>,
    dir: tempfile::TempDir,
    _config: support::ScratchGlobalConfig,
}

/// A window with nothing open, over a project with the workflow [`flow`].
fn rig() -> Rig {
    let config = support::scratch_global_config("{}");
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let dir = crate::scratch_tempdir("workflow-editor-");
    // Without it the folder of the checkout around `target/temp` is found.
    std::fs::create_dir_all(dir.path().join(".codemason/workflows")).expect("folder");
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        let folder = dir.path().canonicalize().expect("folder");
        app.cwd_path = folder.clone();
        app.session.directory = folder.clone();
        app.cwd = folder.display().to_string();
        app.sidebar.visible = false;
        app
    };
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = codemason_app_core::log_channel::tui_log_channel(64);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let harness = Harness::builder()
        .with_size(WINDOW)
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    let mut rig = Rig {
        runtime,
        harness,
        dir,
        _config: config,
    };
    rig.write("flow", &flow().to_string());
    rig.harness.run_steps(5);
    rig
}

/// [`rig`] with the workflow [`flow`] open.
fn open() -> Rig {
    open_with(&flow())
}

/// [`rig`] with `workflow` open, which is called `flow`.
fn open_with(workflow: &Value) -> Rig {
    let mut rig = rig();
    rig.write("flow", &workflow.to_string());
    rig.act(|app| app.edit_workflow("flow".to_string()));
    rig.settle();
    assert_eq!(rig.app().workflow_editor.error, None);
    assert!(rig.app().workflow_editor.document.is_some());
    rig
}

impl Rig {
    fn app(&self) -> &App {
        self.harness.state().app()
    }

    /// Does with the App what a command would do. Its tasks need the runtime.
    fn act(&mut self, act: impl FnOnce(&mut App)) {
        let _enter = self.runtime.enter();
        act(self.harness.state_mut().app_mut());
    }

    fn app_mut(&mut self) -> &mut App {
        self.harness.state_mut().app_mut()
    }

    fn document(&self) -> &Document {
        let document = self.app().workflow_editor.document.as_ref();
        document.expect("a document is open")
    }

    fn selected(&self) -> &Selection {
        self.document().selection()
    }

    /// The ids of the steps.
    fn steps(&self) -> Vec<&str> {
        let steps = self.document().workflow().steps.keys();
        steps.map(String::as_str).collect()
    }

    fn at(&self, step: &str) -> [f64; 2] {
        self.document().graph().positions[step]
    }

    fn path(&self, name: &str) -> PathBuf {
        let folder = self.dir.path().join(".codemason/workflows");
        folder.join(format!("{name}.json"))
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.path(name), text).expect("write");
    }

    /// Draws frames until `done`.
    fn step_until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !done(self.app()) {
            assert!(Instant::now() < deadline, "never: {what}");
            std::thread::sleep(Duration::from_millis(5));
            self.harness.step();
        }
        self.harness.step();
    }

    /// Draws frames until the editor has nothing left to do and is still.
    fn settle(&mut self) {
        self.harness.run_steps(2);
        self.step_until("the editor is done", |app| {
            let looks_up = app
                .edited_workflow_can_run()
                .is_err_and(|why| why.contains("Looking up"));
            !app.workflow_editor_busy() && !looks_up
        });
        // The pane has faded in.
        self.harness.run_steps(20);
    }

    fn press(&mut self, key: Key) {
        self.press_with(Modifiers::NONE, key);
    }

    fn press_with(&mut self, modifiers: Modifiers, key: Key) {
        self.harness.key_press_modifiers(modifiers, key);
        self.harness.run_steps(3);
    }

    fn type_text(&mut self, text: &str) {
        self.harness.event(Event::Text(text.into()));
        self.harness.run_steps(3);
    }

    fn node_rect(&self, role: Role, label: &str) -> Rect {
        self.harness.get_by_role_and_label(role, label).rect()
    }

    /// Presses Tab until the control with this role and label has the focus.
    fn tab_to(&mut self, role: Role, label: &str) {
        for _ in 0..80 {
            let is_reached = self
                .harness
                .query_all_by_role_and_label(role, label)
                .any(|node| node.is_focused());
            if is_reached {
                return;
            }
            self.press(Key::Tab);
        }
        panic!("Tab never reached {label}");
    }

    fn press_at(&mut self, at: Pos2) {
        self.harness.hover_at(at);
        self.harness.drag_at(at);
        self.harness.drop_at(at);
        self.harness.run_steps(3);
    }

    /// Clicks the button with this label.
    fn click(&mut self, label: &str) {
        let at = self.node_rect(Role::Button, label).center();
        self.press_at(at);
    }

    /// The card of a step in the graph.
    fn card(&self, label: &str) -> Rect {
        self.node_rect(Role::Button, label)
    }

    /// Drags from one place to another, without letting go.
    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.harness.hover_at(from);
        self.harness.drag_at(from);
        for part in [0.3, 0.6, 1.0] {
            self.harness.hover_at(from.lerp(to, part));
        }
        self.harness.run_steps(2);
    }

    fn is_shown(&self, label: &str) -> bool {
        self.harness.query_all_by_label(label).next().is_some()
    }

    fn is_disabled(&self, label: &str) -> bool {
        let button = self.harness.get_by_role_and_label(Role::Button, label);
        button.accesskit_node().is_disabled()
    }

    /// Whether the step list has the focus.
    fn list_has_focus(&self) -> bool {
        self.harness
            .get_by_role_and_label(Role::ListBox, STEPS_LABEL)
            .is_focused()
    }

    fn is_unsaved(&self) -> bool {
        self.app().workflow_editor.has_unsaved_changes()
    }
}

// ---------------------------------------------------------------- the document

#[test]
fn build_a_workflow_by_keyboard() {
    let mut rig = rig();
    rig.harness
        .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
        .focus();
    rig.harness.run_steps(2);
    rig.type_text("/workflow new demo");
    // The first Enter can belong to the completion of the command.
    for _ in 0..2 {
        if !rig.app().workflow_editor.shown {
            rig.press(Key::Enter);
        }
    }
    rig.step_until("the editor opens", |app| {
        app.workflow_editor.document.is_some()
    });
    rig.settle();
    assert_eq!(rig.steps(), [""; 0]);

    // Escape leaves the prompt, as everywhere in the window.
    rig.press(Key::Escape);
    rig.tab_to(Role::Button, ADD_COMMAND);
    rig.press(Key::Enter);
    rig.tab_to(Role::Button, ADD_APPROVAL);
    rig.press(Key::Space);
    assert_eq!(rig.steps(), ["approval-1", "command-1"]);

    rig.tab_to(Role::ListBox, STEPS_LABEL);
    rig.press(Key::End);
    assert_eq!(rig.selected(), &Selection::Step("command-1".to_string()));
    let before = rig.at("command-1");
    rig.press_with(Modifiers::ALT, Key::ArrowDown);
    rig.press_with(Modifiers::ALT, Key::ArrowRight);
    assert_eq!(rig.at("command-1"), [before[0] + 20.0, before[1] + 20.0]);
    assert!(rig.list_has_focus(), "the arrows did not move the focus");

    assert!(rig.is_shown(UNSAVED));
    rig.press_with(CTRL, Key::S);
    rig.settle();
    assert_eq!(rig.app().workflow_editor.error, None);
    assert!(!rig.is_shown(UNSAVED));
    let saved = std::fs::read_to_string(rig.path("demo")).expect("saved");
    assert_eq!(saved, rig.document().text());
    assert!(saved.contains("command-1"));
}

#[test]
fn palette_adds_and_selects_a_step() {
    let mut rig = open();
    for (button, id) in [
        (ADD_AGENT, "agent-1"),
        (ADD_COMMAND, "command-1"),
        (ADD_CHECK, "check-1"),
        (ADD_APPROVAL, "approval-1"),
    ] {
        rig.click(button);
        assert_eq!(rig.selected(), &Selection::Step(id.to_string()));
        assert!(rig.is_shown(&format!("Step {id}")), "{id} in the settings");
    }
    assert_eq!(rig.steps().len(), 6);
}

#[test]
fn step_list_selects_the_workflow_and_its_steps() {
    let mut rig = open();
    rig.tab_to(Role::ListBox, STEPS_LABEL);
    assert_eq!(rig.selected(), &Selection::Workflow);
    rig.press(Key::ArrowDown);
    assert_eq!(rig.selected(), &Selection::Step("accept".to_string()));
    rig.press(Key::ArrowDown);
    rig.press(Key::ArrowDown);
    assert_eq!(rig.selected(), &Selection::Step("build".to_string()));
    rig.press(Key::Home);
    assert_eq!(rig.selected(), &Selection::Workflow);
    let row = rig.node_rect(Role::ListBoxOption, "build, command, ready");
    rig.press_at(row.center());
    assert_eq!(rig.selected(), &Selection::Step("build".to_string()));
}

#[test]
fn dragging_a_card_is_one_undo_step() {
    let mut rig = open();
    assert_eq!(rig.selected(), &Selection::Workflow);
    let text = rig.document().text().to_string();
    let before = rig.at("accept");
    let from = rig.card("accept, approval, ready").center();
    let to = from + vec2(30.0, 40.0);
    rig.drag(from, to);
    assert_eq!(rig.document().text(), text, "nothing before the release");
    rig.harness.drop_at(to);
    rig.harness.run_steps(3);
    assert_ne!(rig.at("accept"), before);
    assert_eq!(rig.selected(), &Selection::Step("accept".to_string()));

    rig.press_with(CTRL, Key::Z);
    assert_eq!(rig.document().text(), text);
    assert!(!rig.document().can_undo(), "it was one step");
}

#[test]
fn dragging_an_exit_to_a_card_links_them() {
    let mut rig = open();
    let accept = rig.card("accept, approval, ready").center();
    rig.press_at(accept);
    let exit = rig.harness.get_by_label("rejected, exit").rect().center();
    let build = rig.card("build, command, ready").center();
    rig.drag(exit, build);
    rig.harness.drop_at(build);
    rig.harness.run_steps(3);
    let links = &rig.document().workflow().links;
    assert_eq!(links.len(), 2);
    assert_eq!(
        (links[1].from.as_str(), links[1].to.as_str()),
        ("accept", "build")
    );

    // The same link again is refused, in words.
    let exit = rig.harness.get_by_label("rejected, exit").rect().center();
    let build = rig.card("build, command, ready").center();
    rig.drag(exit, build);
    rig.harness.drop_at(build);
    rig.harness.run_steps(3);
    assert_eq!(rig.document().workflow().links.len(), 2);
    let refused = rig.app().workflow_editor.refused.clone().expect("a reason");
    assert!(rig.is_shown(&refused), "{refused}");
}

#[test]
fn delete_removes_the_selected_step_or_link() {
    let mut rig = open();
    // The link runs level between the two cards.
    let (build, accept) = (
        rig.card("build, command, ready"),
        rig.card("accept, approval, ready"),
    );
    let on_link = build.right_center().lerp(accept.left_center(), 0.25);
    rig.press_at(on_link);
    assert!(
        matches!(rig.selected(), Selection::Link(_)),
        "{:?}",
        rig.selected()
    );
    rig.press(Key::Delete);
    assert_eq!(rig.document().workflow().links, []);
    assert_eq!(rig.steps(), ["accept", "build"]);

    // From the canvas, with the card itself focused by keyboard.
    rig.tab_to(Role::Button, "accept, approval, ready");
    rig.press(Key::Enter);
    assert_eq!(rig.selected(), &Selection::Step("accept".to_string()));
    rig.press(Key::Delete);
    assert_eq!(rig.steps(), ["build"]);
    assert!(
        rig.app().workflow_editor.question.is_none(),
        "it asks nothing"
    );
    assert!(rig.list_has_focus(), "the pane keeps the keyboard");
    rig.press_with(CTRL, Key::Z);
    assert_eq!(rig.steps(), ["accept", "build"]);

    // The workflow itself cannot be deleted.
    rig.press(Key::Home);
    let text = rig.document().text().to_string();
    rig.press(Key::Delete);
    assert_eq!(rig.document().text(), text);
}

#[test]
fn delete_in_a_text_field_does_not() {
    let mut rig = open();
    let row = rig.node_rect(Role::ListBoxOption, "build, command, ready");
    rig.press_at(row.center());
    assert_eq!(rig.selected(), &Selection::Step("build".to_string()));
    rig.harness
        .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
        .focus();
    rig.harness.run_steps(2);
    rig.type_text("ab");
    rig.press(Key::Backspace);
    rig.press(Key::Home);
    rig.press(Key::Delete);
    assert_eq!(rig.app().session.input, "");
    assert_eq!(rig.steps(), ["accept", "build"]);

    // Nor on a button, which is not a step.
    rig.tab_to(Role::Button, FIT);
    rig.press(Key::Delete);
    assert_eq!(rig.steps(), ["accept", "build"]);
}

#[test]
fn undo_and_redo_keys_and_buttons() {
    let mut rig = open();
    let text = rig.document().text().to_string();
    assert!(rig.is_disabled(UNDO) && rig.is_disabled(REDO));
    rig.click(ADD_COMMAND);
    let added = rig.document().text().to_string();
    let shift = Modifiers {
        shift: true,
        ..CTRL
    };
    for redo in [(shift, Key::Z), (CTRL, Key::Y)] {
        rig.press_with(CTRL, Key::Z);
        assert_eq!(rig.document().text(), text);
        rig.press_with(redo.0, redo.1);
        assert_eq!(rig.document().text(), added);
    }
    rig.click(UNDO);
    assert_eq!(rig.document().text(), text);
    assert!(rig.is_disabled(UNDO));
    rig.click(REDO);
    assert_eq!(rig.document().text(), added);

    // In the prompt the keys are the prompt's.
    rig.harness
        .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
        .focus();
    rig.harness.run_steps(2);
    rig.press_with(CTRL, Key::Z);
    rig.press_with(CTRL, Key::S);
    rig.harness.run_steps(5);
    assert_eq!(rig.document().text(), added);
    assert!(rig.is_unsaved());
}

#[test]
fn problems_show_on_the_step_and_in_the_count() {
    let mut workflow = flow();
    workflow["steps"]["build"]["run"] = json!("");
    workflow["steps"]["accept"] = json!({ "type": "agent", "role": "nobody", "prompt": "Go" });
    let mut rig = open_with(&workflow);
    assert!(rig.is_shown("1 error, 1 warning"));
    for (role, step) in [
        (Role::Button, "accept, agent, 1 error"),
        (Role::ListBoxOption, "accept, agent, 1 error"),
        (Role::Button, "build, command, 1 warning"),
        (Role::ListBoxOption, "build, command, 1 warning"),
    ] {
        rig.harness.get_by_role_and_label(role, step);
    }
    // Why Run is unavailable can be read without a mouse.
    assert!(rig.is_disabled(RUN) && !rig.is_disabled(SAVE));
    let why = rig.app().edited_workflow_can_run().expect_err("an error");
    assert!(
        rig.is_shown(&format!("Run is not available: {why}")),
        "{why}"
    );

    // A problem of the workflow itself is on its own row.
    let mut wrong_name = flow();
    wrong_name["name"] = json!("other");
    rig = {
        drop(rig);
        open_with(&wrong_name)
    };
    let row = "flow, workflow, 1 error";
    rig.harness.get_by_role_and_label(Role::ListBoxOption, row);
    drop(rig);
    let rig = open();
    assert!(rig.is_shown(NO_PROBLEMS));
    assert!(
        !rig.is_disabled(RUN),
        "{:?}",
        rig.app().edited_workflow_can_run()
    );
}

#[test]
fn arrange_and_fit() {
    let mut workflow = flow();
    workflow["layout"] = json!({ "build": [0, 0], "accept": [3000, 2000] });
    let mut rig = open_with(&workflow);
    let first = rig.card("build, command, ready");
    let distance = |rig: &Rig| {
        let accept = rig.card("accept, approval, ready").center();
        accept - rig.card("build, command, ready").center()
    };
    let far = distance(&rig);
    // Pan the graph away, and back.
    let empty = first.right_top() + vec2(60.0, 0.0);
    rig.drag(empty, empty + vec2(40.0, 60.0));
    rig.harness.drop_at(empty + vec2(40.0, 60.0));
    rig.harness.run_steps(3);
    assert_ne!(rig.card("build, command, ready"), first);
    rig.click(FIT);
    let now = rig.card("build, command, ready");
    assert!((now.min - first.min).length() < 0.5, "{now} {first}");

    rig.click(ARRANGE);
    assert!(rig.document().workflow().layout.is_empty());
    let near = distance(&rig);
    assert_ne!(near, far);
    // The cards have their full size again, in view.
    assert!(rig.card("build, command, ready").width() > 1.5 * first.width());
}

#[test]
fn a_key_moves_the_card_and_keeps_it_in_view() {
    let mut rig = open();
    let row = rig.node_rect(Role::ListBoxOption, "build, command, ready");
    rig.press_at(row.center());
    let graph = Rect::everything_right_of(row.right());
    let settings = rig.harness.get_by_label(SETTINGS_LABEL).rect();
    for _ in 0..40 {
        rig.press_with(Modifiers::ALT, Key::ArrowRight);
    }
    let card = rig.card("build, command, ready");
    assert!(graph.contains_rect(card), "{card}");
    assert!(card.right() < settings.left(), "{card} {settings}");
}

// ----------------------------------------------------------------- the screens

#[test]
fn start_screen_lists_workflows_and_makes_a_new_one() {
    let mut rig = rig();
    rig.write("broken", "{ not json");
    rig.act(App::open_workflow_editor);
    rig.settle();
    rig.harness.get_by_role_and_label(Role::ListItem, "flow");
    assert!(rig.is_disabled(CREATE));
    let unreadable = rig.app().workflow_editor.unreadable.clone();
    assert_eq!(unreadable.len(), 1, "{unreadable:?}");
    assert!(unreadable[0].contains("broken.json"));
    assert!(rig.is_shown(&unreadable[0]));

    // A name that is not valid is refused, and stays to be corrected.
    rig.tab_to(Role::TextInput, NAME_LABEL);
    rig.type_text("Not Valid");
    rig.press(Key::Enter);
    rig.settle();
    let error = rig.app().workflow_editor.error.clone().expect("an error");
    assert!(rig.is_shown(&error), "{error}");
    let field = rig
        .harness
        .get_by_role_and_label(Role::TextInput, NAME_LABEL);
    assert_eq!(field.value().as_deref(), Some("Not Valid"));
    assert!(field.is_focused(), "it can be corrected at once");

    rig.press_with(CTRL, Key::A);
    rig.type_text("fresh");
    rig.press(Key::Enter);
    rig.settle();
    assert_eq!(rig.document().file().name, "fresh");
    assert_eq!(rig.app().workflow_editor.error, None);
    assert!(
        !rig.path("fresh").exists(),
        "nothing is written before Save"
    );
    assert!(rig.list_has_focus());
}

#[test]
fn start_screen_opens_a_workflow() {
    let mut rig = rig();
    rig.act(App::open_workflow_editor);
    rig.settle();
    rig.tab_to(Role::ListItem, "flow");
    rig.press(Key::Enter);
    rig.settle();
    assert_eq!(rig.document().file().name, "flow");
    assert!(rig.list_has_focus());
}

#[test]
fn error_screen_names_the_file() {
    let mut rig = rig();
    rig.write("broken", "{ not json");
    rig.act(|app| app.edit_workflow("broken".to_string()));
    rig.settle();
    let error = rig.app().workflow_editor.error.clone().expect("an error");
    assert!(error.contains("broken.json"), "{error}");
    rig.harness.get_by_role_and_label(Role::Alert, &error);
    // Another one can be opened from here.
    rig.harness.get_by_role_and_label(Role::ListItem, "flow");
}

#[test]
fn nothing_can_be_changed_while_a_question_is_open() {
    let mut rig = open();
    rig.click(ADD_COMMAND);
    let text = rig.document().text().to_string();
    for quit in [false, true] {
        if quit {
            rig.app_mut().quit_confirm_open = true;
        } else {
            rig.act(App::close_workflow_editor);
            assert!(matches!(
                rig.app().workflow_editor.question,
                Some(Question::Unsaved(_))
            ));
        }
        rig.harness.run_steps(3);
        assert!(rig.is_shown(ANSWER_NEEDED));
        for button in [ADD_AGENT, UNDO, SAVE, ARRANGE] {
            assert!(rig.is_disabled(button), "{button}");
        }
        rig.press_with(CTRL, Key::Z);
        rig.press_with(CTRL, Key::S);
        rig.press(Key::Delete);
        rig.press_with(Modifiers::ALT, Key::ArrowDown);
        rig.type_text("x");
        assert_eq!(rig.document().text(), text);
        assert!(!rig.path("demo").exists() && rig.is_unsaved());
        assert_eq!(rig.app().session.input, "");
        if quit {
            rig.app_mut().quit_confirm_open = false;
        } else {
            rig.act(|app| app.answer_workflow_question(Answer::Cancel));
        }
        rig.harness.run_steps(3);
        assert!(!rig.is_shown(ANSWER_NEEDED));
        assert!(rig.list_has_focus(), "the pane has the keyboard again");
    }
}

// ---------------------------------------------------------------- the keyboard

#[test]
fn no_key_reaches_the_prompt() {
    let mut rig = open();
    // Its places in the pane: a card, the canvas, a button of the palette, the
    // step list, the empty part under the settings.
    let card = rig.card("accept, approval, ready");
    let settings = rig.harness.get_by_label(SETTINGS_LABEL).rect();
    let places = [
        ("card", card.center()),
        ("canvas", card.center_bottom() + vec2(0.0, 120.0)),
        ("button", rig.node_rect(Role::Button, ADD_AGENT).center()),
        (
            "list",
            rig.node_rect(Role::ListBoxOption, "build, command, ready")
                .center(),
        ),
        ("settings", settings.center_bottom() + vec2(0.0, 200.0)),
        ("disabled", rig.node_rect(Role::Button, REDO).center()),
    ];
    for (what, at) in places {
        // From the prompt, which had the keyboard.
        rig.harness
            .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
            .focus();
        rig.harness.run_steps(2);
        // The first key comes in the frame right after the click.
        rig.harness.hover_at(at);
        rig.harness.drag_at(at);
        rig.harness.drop_at(at);
        rig.harness.event(Event::Text("a".into()));
        rig.harness.event(Event::Paste("pasted".into()));
        rig.harness.run_steps(3);
        rig.type_text("later");
        rig.press(Key::Space);
        assert_eq!(rig.app().session.input, "", "after a press on: {what}");
    }

    // An Enter does not send the draft.
    rig.app_mut().session.input = "/help".to_string();
    rig.tab_to(Role::ListBox, STEPS_LABEL);
    rig.press(Key::Enter);
    assert_eq!(rig.app().session.input, "/help");
    assert!(rig.app().session.messages.is_empty());

    // The prompt is one click away.
    let prompt = rig.node_rect(Role::MultilineTextInput, PROMPT_LABEL);
    rig.press_at(prompt.center());
    rig.app_mut().session.input.clear();
    rig.type_text("hello");
    assert_eq!(rig.app().session.input, "hello");
}

#[test]
fn leaving_the_pane_gives_the_keyboard_up() {
    let mut rig = open();
    rig.click(ADD_AGENT);
    assert!(rig.list_has_focus());
    rig.press(Key::Escape);
    assert!(!rig.list_has_focus());
    rig.type_text("hello");
    assert_eq!(rig.app().session.input, "hello");

    // A pane that is hidden and shown again does not claim it.
    rig.click(ADD_AGENT);
    assert!(rig.list_has_focus());
    rig.app_mut().workflow_editor.shown = false;
    rig.harness.run_steps(20);
    rig.app_mut().workflow_editor.shown = true;
    rig.harness.run_steps(20);
    rig.type_text(" again");
    assert!(rig.app().session.input.contains("again"));
}

#[test]
fn escape_ends_a_drag_and_not_the_turn() {
    let mut rig = open();
    let stopped = Arc::new(AtomicBool::new(false));
    let app = rig.app_mut();
    app.session.is_processing = true;
    app.session.cancel_flag = Some(Arc::clone(&stopped));
    let text = rig.document().text().to_string();
    let before = rig.card("accept, approval, ready");
    let to = before.center() + vec2(30.0, 60.0);
    rig.drag(before.center(), to);
    // The person goes on in the prompt while they hold the card.
    rig.harness
        .get_by_role_and_label(Role::MultilineTextInput, PROMPT_LABEL)
        .focus();
    rig.harness.run_steps(2);
    assert_ne!(rig.card("accept, approval, ready"), before);
    rig.press(Key::Escape);
    assert_eq!(rig.card("accept, approval, ready"), before);
    assert!(!stopped.load(Ordering::Relaxed), "the turn goes on");
    rig.harness.drop_at(to);
    rig.harness.run_steps(3);
    assert_eq!(rig.document().text(), text);
    rig.press(Key::Escape);
    rig.press(Key::Escape);
    assert!(stopped.load(Ordering::Relaxed), "a fresh press stops it");
}

// ------------------------------------------------------------------- the sizes

#[test]
fn narrow_pane_keeps_every_control_reachable() {
    let mut app = open_document();
    app.workflow_editor.shown = true;
    let palette = palette("document-light");
    let size = vec2(280.0, 500.0);
    let mut harness = Harness::builder()
        .with_size(size)
        .with_context_setup(|ctx| {
            codemason_gui::fonts::install(ctx, craft_ui::fonts::SystemFonts::Off);
        })
        .build_ui_state(
            move |ui, app: &mut App| workflow_editor_ui(ui, app, &palette),
            app,
        );
    harness.run_steps(3);
    let pane = Rect::from_min_size(Pos2::ZERO, size);
    let mut left: Vec<&str> = vec![
        ADD_AGENT,
        ADD_COMMAND,
        ADD_CHECK,
        ADD_APPROVAL,
        ARRANGE,
        FIT,
        SAVE,
        STEPS_LABEL,
        "build, command, ready",
        "accept, approval, ready",
    ];
    for _ in 0..60 {
        harness.key_press(Key::Tab);
        harness.run_steps(12);
        let reached = left.iter().position(|label| {
            let mut nodes = harness.query_all_by_label(label);
            nodes.any(|node| node.is_focused() && pane.contains_rect(node.rect()))
        });
        if let Some(reached) = reached {
            left.remove(reached);
        }
    }
    assert_eq!(left, [""; 0], "Tab brings each of them into view");
    for label in [ADD_APPROVAL, RUN, UNDO, REDO, SAVE] {
        let rect = harness.get_by_role_and_label(Role::Button, label).rect();
        assert!(
            rect.left() >= pane.left() && rect.right() <= pane.right(),
            "{label}: {rect}"
        );
    }
}

/// An App with [`flow`] open, without a window or files.
fn open_document() -> App {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let _enter = runtime.enter();
    let mut app = support::make_app();
    let file = codemason_agent::workflow::WorkflowFile {
        name: "flow".to_string(),
        path: PathBuf::from("/project/.codemason/workflows/flow.json"),
        scope: codemason_agent::workflow::Scope::Project,
    };
    let document = Document::open(file, flow().to_string(), vec!["general".to_string()]);
    app.workflow_editor.document = Some(document.expect("a valid file"));
    app
}

fn palette(theme: &str) -> codemason_gui::palette::Palette {
    codemason_gui::palette::Palette::from_tokens(
        &codemason_app_core::theme_tokens::ThemeCatalog::builtin()
            .get(theme)
            .expect("built-in"),
    )
}

#[test]
fn long_and_odd_text_is_literal_and_whole_on_hover() {
    let mut rig = rig();
    let long = format!(
        "**bold** [link](http://example.com) {}",
        "long ".repeat(200)
    );
    rig.app_mut().workflow_editor.shown = true;
    rig.app_mut().workflow_editor.error = Some(long.clone());
    rig.harness.run_steps(20);
    let shown: String = format!("{}...", long.chars().take(600).collect::<String>());
    let banner = rig
        .harness
        .get_by_role_and_label(Role::Alert, &shown)
        .rect();
    assert!(!rig.is_shown(&long));
    rig.harness.hover_at(banner.center());
    rig.harness.run_steps(40);
    assert!(rig.is_shown(&long));
    assert!(!dialogs::locks_prompt(rig.app()));
}

#[test]
fn an_image_pasted_in_the_pane_is_not_attached_to_the_chat() {
    let image = || {
        let pixels = vec![egui::Color32::RED; 4];
        Event::PasteImage(Arc::new(egui::ColorImage::new([2, 2], pixels)))
    };
    let mut rig = open();
    rig.click(ADD_AGENT);
    rig.harness.event(image());
    rig.harness.run_steps(3);
    assert_eq!(
        rig.app().session.pending_attachments,
        [""; 0].map(PathBuf::from)
    );
    rig.press(Key::Escape);
    rig.harness.event(image());
    rig.harness.run_steps(3);
    assert_eq!(rig.app().session.pending_attachments.len(), 1);
}

#[test]
fn opening_again_brings_a_covered_pane_to_the_front() {
    use codemason_gui::dock::{PaneId, default_layout, save_layout};
    use craft_ui::docking::{Action, PanelState, Placement};

    let dir = crate::scratch_tempdir("workflow-editor-layout-");
    let path = dir.path().join("gui-layout.json");
    let mut layout = default_layout();
    let beside_chat = Action::Move {
        panel: PaneId::WorkflowEditor,
        anchor: PaneId::Messages,
        placement: Placement::Tab { before: None },
    };
    layout.apply(beside_chat).expect("move");
    let chat = PaneId::Messages;
    layout
        .apply(Action::Activate { panel: chat })
        .expect("cover");
    save_layout(&path, &layout).expect("save");
    let mut app = open_document();
    app.workflow_editor.shown = true;
    app.sidebar.visible = false;
    let shell = Shell::new(app).with_layout_file(path);
    let mut harness = Harness::builder()
        .with_size(WINDOW)
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    harness.run_steps(3);
    let state = |harness: &Harness<'_, Shell>| {
        let layout = harness.state().layout();
        layout.panel_state(&PaneId::WorkflowEditor)
    };
    assert_eq!(state(&harness), PanelState::Open, "covered");
    harness.state_mut().app_mut().workflow_editor.raise = true;
    harness.run_steps(2);
    assert_eq!(state(&harness), PanelState::Front);
    assert!(
        !harness.state().app().workflow_editor.raise,
        "it is done once"
    );
}
