//! The form of an Ask step in the Workflow pane: filling it in, sending and declining it
//! by keyboard and by mouse, and what it says before and afterwards.
//!
//! Tests that send something run the whole window over a stored run. Those of the
//! drawing use the pane of `test_workflow_panel_gui`.

#[path = "support/mod.rs"]
mod support;

use std::time::{Duration, Instant};

use codemason_agent::workflow::DisplayStatus;
use codemason_app_core::app::App;
use codemason_gui::Shell;
use codemason_gui::keys::default_keymap;
use codemason_gui::panels::workflow::form::{
    ALREADY_ANSWERED, ASKS_AGAIN, DECLINE, EARLIER_FORM, EMPTY_ANSWER, NO_ANSWER, SEND, STORED_NOTE,
};
use codemason_gui::panels::workflow::{APPROVE, RUN_LABEL};
use codemason_storage::{DecideOutcome, NewWorkflowRun, WorkflowStepRow, WorkflowStepStatus};
use craft_keymap::Platform;
use egui::Key;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::{Value, json};

use crate::test_workflow_panel_gui::{WIDE, attempt, painted, pane, show, view};

const RUN: &str = "run-a";

/// The window, high enough for the whole form.
const WINDOW: egui::Vec2 = egui::vec2(1000.0, 1650.0);

fn flow(fields: &Value) -> Value {
    json!({
        "version": 5,
        "name": "flow",
        "steps": {
            "details": { "type": "ask", "message": "Which release is this?", "fields": fields },
            "other": { "type": "approval", "message": "Fine?" },
        },
        "links": [],
    })
}

/// One field of each type.
fn fields() -> Value {
    json!([
        { "name": "version", "label": "Version", "type": "text", "required": true },
        { "name": "testers", "label": "How many testers", "type": "number", "default": 3,
          "help": "People outside the team" },
        { "name": "channel", "type": "choice", "required": true, "options": ["stable", "beta"] },
        { "name": "publish", "label": "Publish notes", "type": "yes_no" },
    ])
}

struct Rig {
    harness: Harness<'static, Shell>,
    _runtime: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

/// A window whose Workflow pane shows a run that another process advances, in which
/// `details` and `other` wait.
fn rig(fields: &Value) -> Rig {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let dir = crate::scratch_tempdir("workflow-ask-");
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        let folder = dir.path().canonicalize().expect("folder");
        app.cwd_path = folder.clone();
        app.session.directory = folder.clone();
        app.cwd = folder.display().to_string();
        app.sidebar.visible = false;
        let run = NewWorkflowRun {
            id: RUN.to_string(),
            name: "flow".to_string(),
            source: flow(fields).to_string(),
            inputs_json: "{}".to_string(),
            blueprints_json: None,
            working_dir: app.cwd.clone(),
            run_session_id: "run-session".to_string(),
            starter_session_id: None,
        };
        let storage = &app.storage;
        let alive = i64::MAX / 2;
        storage
            .insert_workflow_run(&run, "other", alive)
            .expect("run");
        for step in ["details", "other"] {
            let waiting = WorkflowStepStatus::Waiting;
            let started = storage.start_workflow_step(RUN, "other", step, waiting, false, 1);
            assert_eq!(started.expect("start"), Some(1));
        }
        app.open_workflow_pane(Some(RUN.to_string()));
        app
    };
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = codemason_app_core::log_channel::tui_log_channel(64);
    let shell = Shell::new(app)
        .with_layout_file(dir.path().join("gui-layout.json"))
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let harness = Harness::builder().with_size(WINDOW).allow_missing_glyphs();
    #[cfg(feature = "screenshots")]
    let harness = harness
        .with_pixels_per_point(1.5)
        .with_context_setup(|ctx| {
            codemason_gui::fonts::install(ctx, craft_ui::fonts::SystemFonts::AfterCraft);
        })
        .wgpu();
    let harness = harness.build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    let mut rig = Rig {
        harness,
        _runtime: runtime,
        _dir: dir,
    };
    rig.step_until("the run is read", |app| app.workflow_pane.run.is_some());
    rig.select("details");
    rig.harness.run_steps(20);
    rig
}

impl Rig {
    fn app(&self) -> &App {
        self.harness.state().app()
    }

    fn select(&mut self, step: &str) {
        let pane = &mut self.harness.state_mut().app_mut().workflow_pane;
        pane.select_step(Some(step.to_string()));
        self.harness.run_steps(3);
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

    fn press(&mut self, key: Key) {
        self.harness.key_press(key);
        self.harness.run_steps(3);
    }

    fn type_text(&mut self, text: &str) {
        self.harness.event(egui::Event::Text(text.into()));
        self.harness.run_steps(3);
    }

    /// Presses Tab until the control with this role and label has the focus.
    fn tab_to(&mut self, role: Role, label: &str) {
        for _ in 0..150 {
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

    fn click(&mut self, label: &str) {
        self.harness.get_by_label(label).click();
        self.harness.run_steps(3);
    }

    /// Presses and releases the pointer at `at`.
    fn click_at(&mut self, at: egui::Pos2) {
        self.harness.event(egui::Event::PointerMoved(at));
        for pressed in [true, false] {
            self.harness.event(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            self.harness.step();
        }
    }

    fn can_send(&self) -> bool {
        let send = self.harness.get_by_role_and_label(Role::Button, SEND);
        !send.accesskit_node().is_disabled()
    }

    fn is_shown(&self, label: &str) -> bool {
        self.harness.query_all_by_label(label).next().is_some()
    }

    fn stored(&self) -> WorkflowStepRow {
        let steps = self.app().storage.workflow_steps(RUN).expect("steps");
        steps
            .into_iter()
            .find(|s| s.step == "details")
            .expect("step")
    }

    fn finish_action(&mut self) {
        self.step_until("the action is done", |app| {
            !app.workflow_actions_blocked() && !app.workflow_pane.is_reading()
        });
    }

    fn assert_answered(&self, output: &str) {
        let stored = self.stored();
        assert_eq!(stored.exit.as_deref(), Some("answered"));
        assert_eq!(stored.output.as_deref(), Some(output));
    }
}

#[test]
fn a_form_is_filled_and_sent_by_keyboard() {
    let mut rig = rig(&fields());
    rig.tab_to(Role::MultilineTextInput, "Version, required");
    rig.type_text("1.0.203");
    rig.tab_to(Role::TextInput, "How many testers");
    rig.harness
        .key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
    rig.type_text("5");
    rig.tab_to(Role::RadioButton, "beta");
    rig.press(Key::Space);
    rig.tab_to(Role::CheckBox, "Publish notes");
    rig.press(Key::Space);
    rig.tab_to(Role::Button, SEND);
    rig.press(Key::Enter);
    rig.finish_action();
    rig.assert_answered(r#"{"version":"1.0.203","testers":5,"channel":"beta","publish":"yes"}"#);
    assert!(rig.app().workflow_forms.is_empty(), "the draft is gone");
}

#[test]
fn a_form_is_filled_and_sent_by_mouse() {
    let mut rig = rig(&fields());
    rig.click("Version, required");
    rig.type_text("1.0");
    rig.click("stable");
    rig.click(SEND);
    rig.finish_action();
    rig.assert_answered(r#"{"version":"1.0","testers":3,"channel":"stable","publish":"no"}"#);
}

#[test]
fn send_waits_for_required_fields_and_valid_numbers() {
    let mut rig = rig(&fields());
    assert!(!rig.can_send());
    rig.click("Version, required");
    rig.type_text("1.0");
    assert!(!rig.can_send(), "no channel is chosen");
    rig.click("beta");
    assert!(rig.can_send());
    rig.click("How many testers");
    rig.type_text("x");
    assert!(!rig.can_send());
    rig.press(Key::Backspace);
    assert!(rig.can_send());
}

#[test]
fn the_reason_appears_after_the_field_was_left() {
    let mut rig = rig(&fields());
    let why = "Needs an answer";
    assert!(!painted_in(&rig, why), "nobody was there yet");
    rig.click("Version, required");
    assert!(!painted_in(&rig, why), "it is being filled in");
    rig.click("How many testers");
    assert!(painted_in(&rig, why));
    assert!(painted_in(&rig, "People outside the team"));
    rig.click("Version, required");
    rig.type_text("1");
    assert!(!painted_in(&rig, why));
}

/// Also a choice says why `Send` is off, as radio buttons and as a menu, and a screen
/// reader gets the reason with the control.
#[test]
fn a_choice_that_was_left_says_that_it_needs_an_answer() {
    for (count, role) in [(2, Role::RadioGroup), (7, Role::ComboBox)] {
        let mut choice = choice(count);
        choice[0]["required"] = json!(true);
        let mut rig = rig(&choice);
        let (first, name) = if count == 2 {
            (Role::RadioButton, "option 1")
        } else {
            (Role::ComboBox, "pick, required")
        };
        let why = "Needs an answer";
        rig.tab_to(first, name);
        assert!(!painted_in(&rig, why), "{count}: it is being filled in");
        rig.tab_to(Role::Button, DECLINE);
        assert!(painted_in(&rig, why), "{count}");
        let control = rig.harness.get_by_role_and_label(role, "pick, required");
        let said = control.accesskit_node().description();
        assert!(said.is_some_and(|said| said.contains(why)), "{count}");
    }
}

/// Whether `text` is painted in the window.
fn painted_in(rig: &Rig, text: &str) -> bool {
    fn has(shape: &egui::Shape, text: &str) -> bool {
        match shape {
            egui::Shape::Text(it) => it.galley.text().contains(text),
            egui::Shape::Vec(shapes) => shapes.iter().any(|shape| has(shape, text)),
            _ => false,
        }
    }
    let shapes = &rig.harness.output().shapes;
    shapes.iter().any(|clipped| has(&clipped.shape, text))
}

#[test]
fn enter_in_a_text_does_not_send() {
    let mut rig = rig(&json!([{ "name": "notes", "type": "text" }]));
    assert!(rig.can_send());
    rig.tab_to(Role::MultilineTextInput, "notes");
    rig.type_text("a");
    rig.press(Key::Enter);
    rig.type_text("b");
    assert!(!rig.app().workflow_action_running());
    rig.click(SEND);
    rig.finish_action();
    rig.assert_answered(r#"{"notes":"a\nb"}"#);
}

#[test]
fn decline_needs_no_answers() {
    let mut rig = rig(&fields());
    assert!(!rig.can_send());
    rig.click(DECLINE);
    rig.finish_action();
    assert_eq!(rig.stored().exit.as_deref(), Some("declined"));
}

#[test]
fn a_late_answer_is_refused_and_the_keyboard_stays() {
    let mut rig = rig(&fields());
    rig.harness.state_mut().app_mut().session.input = "/help".to_string();
    rig.tab_to(Role::MultilineTextInput, "Version, required");
    rig.type_text("1.");
    let storage = &rig.app().storage;
    let output = r#"{"version":"9","testers":3,"channel":"beta","publish":"no"}"#;
    let done = storage.decide_workflow_step(RUN, "details", None, "answered", output, 3);
    assert_eq!(done.expect("decide"), DecideOutcome::Recorded);
    rig.harness.state_mut().app_mut().workflow_pane.read_at = None;
    rig.step_until("the answer is shown", |app| {
        let run = app.workflow_pane.run.as_ref().expect("a run");
        run.steps
            .iter()
            .any(|step| step.state.as_str() == "answered")
    });
    assert!(rig.is_shown(ALREADY_ANSWERED));
    assert!(!rig.is_shown(SEND));
    rig.type_text("0");
    rig.press(Key::Enter);
    let app = rig.app();
    assert_eq!(app.session.input, "/help", "nothing reached the prompt");
    assert!(app.session.messages.is_empty());
    assert!(app.workflow_forms.is_empty());
    rig.assert_answered(output);
    rig.press(Key::Escape);
    assert!(!rig.is_shown(ALREADY_ANSWERED));
}

/// Someone else answers while a person types, and a loop asks at once again: the form
/// says so, and no key lands in the prompt or in the new form.
#[test]
fn a_form_that_is_asked_again_says_so_and_the_keyboard_stays() {
    let mut rig = rig(&fields());
    assert!(!rig.is_shown(ASKS_AGAIN));
    rig.harness.state_mut().app_mut().session.input = "/help".to_string();
    rig.tab_to(Role::MultilineTextInput, "Version, required");
    rig.type_text("1.");
    let storage = &rig.app().storage;
    let output = r#"{"version":"9","testers":3,"channel":"beta","publish":"no"}"#;
    let done = storage.decide_workflow_step(RUN, "details", None, "answered", output, 3);
    assert_eq!(done.expect("decide"), DecideOutcome::Recorded);
    let waiting = WorkflowStepStatus::Waiting;
    let again = storage.start_workflow_step(RUN, "other", "details", waiting, false, 4);
    assert_eq!(again.expect("start"), Some(2));
    rig.harness.state_mut().app_mut().workflow_pane.read_at = None;
    rig.step_until("the new attempt is shown", |app| {
        let run = app.workflow_pane.run.as_ref().expect("a run");
        let mut steps = run.steps.iter();
        steps.any(|step| step.id == "details" && step.attempts.len() == 2)
    });
    assert!(rig.is_shown(ASKS_AGAIN) && rig.is_shown(EARLIER_FORM));
    assert!(!rig.is_shown(ALREADY_ANSWERED));
    rig.type_text("0");
    rig.press(Key::Enter);
    let app = rig.app();
    assert_eq!(app.session.input, "/help", "nothing reached the prompt");
    assert!(app.session.messages.is_empty());
    assert!(app.workflow_forms.is_empty(), "nor the new form");

    rig.press(Key::Escape);
    assert!(rig.is_shown(ASKS_AGAIN) && !rig.is_shown(EARLIER_FORM));
    rig.click("Version, required");
    rig.type_text("2.0");
    rig.click("stable");
    rig.click(SEND);
    rig.finish_action();
    let steps = rig.app().storage.workflow_steps(RUN).expect("steps");
    let mut steps = steps.iter().filter(|step| step.step == "details");
    assert_eq!(steps.next().expect("first").output.as_deref(), Some(output));
    let second = steps.next().expect("second").output.as_deref();
    let sent = r#"{"version":"2.0","testers":3,"channel":"stable","publish":"no"}"#;
    assert_eq!(second, Some(sent));
}

#[test]
fn a_draft_stays_while_another_step_is_looked_at() {
    let mut rig = rig(&fields());
    rig.click("Version, required");
    rig.type_text("1.0");
    rig.click("beta");
    rig.select("other");
    assert!(rig.is_shown(APPROVE) && !rig.is_shown(SEND));
    rig.select("details");
    assert!(!rig.is_shown(APPROVE));
    assert!(rig.can_send());
    rig.click(SEND);
    rig.finish_action();
    rig.assert_answered(r#"{"version":"1.0","testers":3,"channel":"beta","publish":"no"}"#);
}

// ------------------------------------------------------------ the pane alone

fn waiting(app: &mut App, fields: &Value, own: bool) {
    let steps = vec![attempt("details", 1, WorkflowStepStatus::Waiting, None)];
    let run = view(
        &flow(fields).to_string(),
        DisplayStatus::Waiting,
        steps,
        own,
    );
    show(app, run, "details");
}

fn choice(options: usize) -> Value {
    let options: Vec<String> = (1..=options).map(|nr| format!("option {nr}")).collect();
    json!([{ "name": "pick", "type": "choice", "options": options }])
}

#[test]
fn six_options_are_a_menu_and_five_are_radio_buttons() {
    let harness = pane(WIDE, |app| waiting(app, &choice(5), true));
    harness.get_by_role_and_label(Role::RadioGroup, "pick");
    harness.get_by_role_and_label(Role::RadioButton, "option 5");
    // It need not be chosen, and can be left empty again.
    harness.get_by_role_and_label(Role::RadioButton, NO_ANSWER);

    let harness = pane(WIDE, |app| waiting(app, &choice(6), true));
    harness.get_by_role_and_label(Role::ComboBox, "pick");
    // The switch between Edit and Run above the form has radio buttons too.
    for option in ["option 1", "option 6", NO_ANSWER] {
        let radio = harness.query_by_role_and_label(Role::RadioButton, option);
        assert!(radio.is_none(), "{option}");
    }
}

#[test]
fn a_run_of_another_folder_shows_the_form_without_buttons() {
    let harness = pane(WIDE, |app| waiting(app, &fields(), false));
    let version = harness.get_by_role_and_label(Role::MultilineTextInput, "Version, required");
    assert!(version.accesskit_node().is_disabled());
    for button in [SEND, DECLINE, STORED_NOTE] {
        assert!(harness.query_by_label(button).is_none(), "{button}");
    }
}

#[test]
fn every_field_says_its_label_and_required() {
    let harness = pane(WIDE, |app| waiting(app, &fields(), true));
    for (role, name) in [
        (Role::MultilineTextInput, "Version, required"),
        (Role::TextInput, "How many testers"),
        (Role::RadioGroup, "channel, required"),
        (Role::CheckBox, "Publish notes"),
    ] {
        harness.get_by_role_and_label(role, name);
    }
    let texts = painted(&harness);
    for label in ["Version *", "How many testers", "channel *"] {
        assert!(
            texts.iter().any(|(text, _)| text == label),
            "{label}: {texts:?}"
        );
    }
    harness.get_by_label(STORED_NOTE);
    harness.get_by_role_and_label(Role::ComboBox, RUN_LABEL);
}

#[test]
fn the_answers_are_shown_afterwards() {
    let finished = |exit, output: &str| {
        let mut done = attempt("details", 1, WorkflowStepStatus::Finished, Some(exit));
        done.output = Some(output.to_string());
        let source = flow(&fields()).to_string();
        let run = view(&source, DisplayStatus::Completed, vec![done], true);
        let harness = pane(WIDE, |app| show(app, run, "details"));
        painted(&harness)
            .into_iter()
            .map(|(text, _)| text)
            .collect::<Vec<_>>()
    };
    let output = r#"{"version":"1.0","testers":null,"channel":"beta","publish":"yes"}"#;
    let texts = finished("answered", output);
    for text in [
        "Version",
        "1.0",
        "How many testers",
        EMPTY_ANSWER,
        "channel",
        "beta",
        "yes",
    ] {
        assert!(texts.iter().any(|it| it == text), "{text}: {texts:?}");
    }
    assert!(!texts.iter().any(|it| it.contains('{')), "{texts:?}");
    let texts = finished("declined", "{}");
    assert!(
        texts.iter().any(|it| it.starts_with("Declined")),
        "{texts:?}"
    );
}

#[test]
fn twenty_fields_fit_by_scrolling() {
    let field = |nr| json!({ "name": format!("f{nr}"), "type": "text" });
    let fields: Vec<Value> = (1..=20).map(field).collect();
    let mut harness = pane(WIDE, |app| waiting(app, &json!(fields), true));
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, WIDE);
    let send = |harness: &Harness<'_, App>| harness.get_by_label(SEND).rect();
    assert!(!window.contains_rect(send(&harness)));
    harness.get_by_label(SEND).scroll_to_me();
    harness.run_steps(20);
    assert!(window.contains_rect(send(&harness)));
}

#[test]
fn what_waits_is_named_above_the_list() {
    let harness = pane(WIDE, |app| waiting(app, &fields(), true));
    harness.get_by_label("1 form waits for you");
}

/// The picture of a form that is half filled in, for review: see `screenshots.rs`.
#[cfg(feature = "screenshots")]
#[test]
fn picture_of_a_form() {
    let mut rig = rig(&fields());
    let save = |rig: &mut Rig, name: &str| {
        rig.harness.event(egui::Event::PointerGone);
        rig.harness.run_steps(20);
        let image = rig.harness.render().expect("the window is rendered");
        let folder = crate::test_temp_root().join("screenshots/ask");
        std::fs::create_dir_all(&folder).expect("folder");
        image
            .save(folder.join(name))
            .expect("the picture is written");
    };
    save(&mut rig, "form-empty.png");
    rig.click("Version, required");
    rig.click("How many testers");
    save(&mut rig, "form-reason.png");
    rig.click("Version, required");
    rig.type_text("1.0.203");
    rig.click("beta");
    rig.click("Publish notes");
    save(&mut rig, "form-filled.png");
}

/// The second click of a gesture was for what was under the pointer before.
#[test]
fn a_double_click_sends_nothing() {
    for button in [SEND, DECLINE] {
        let mut rig = rig(&json!([{ "name": "notes", "type": "text" }]));
        let at = rig.harness.get_by_label(button).rect().center();
        let delay = |rig: &Rig, secs| {
            let set = |it: &mut egui::Options| it.input_options.max_double_click_delay = secs;
            rig.harness.ctx.options_mut(set);
        };
        delay(&rig, 60.0);
        rig.select("other");
        rig.click_at(at);
        rig.select("details");
        assert!(rig.harness.get_by_label(button).rect().contains(at));
        rig.click_at(at);
        assert!(!rig.app().workflow_action_running(), "{button}");
        assert_eq!(rig.stored().exit, None, "{button}");

        // A click of its own does it.
        delay(&rig, 0.01);
        rig.click_at(at);
        rig.finish_action();
        assert!(rig.stored().exit.is_some(), "{button}");
    }
}
