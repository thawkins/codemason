//! The Workflow pane (`codemason_gui::panels::workflow`): reaching and acting
//! on every step by keyboard, the graph, and what the pane says and offers.
//!
//! Tests about actions run the whole window over stored runs. Tests about
//! drawing draw the pane alone over a made-up run.

#[path = "support/mod.rs"]
mod support;

use std::path::Path;
use std::time::{Duration, Instant};

use codemason_agent::workflow::{DisplayStatus, RunHead, RunReport, WaitingApproval};
use codemason_app_core::app::App;
use codemason_app_core::workflow_pane::{RunView, WorkflowPaneAction};
use codemason_gui::Shell;
use codemason_gui::dialogs::workflow_cancel::{self, CONFIRM_CANCEL_RUN, KEEP_RUN};
use codemason_gui::dock::{HiddenPanes, PaneId, default_layout, save_dock};
use codemason_gui::keys::default_keymap;
use codemason_gui::material::step_card;
use codemason_gui::panels::workflow::{
    ALREADY_DECIDED, APPROVE, CANCEL_RUN, DECISION_NEEDS_RESUME, FIT, LIST_STALE, NOTE_LABEL,
    OPEN_SESSION, REJECT, RESUME, RUN_LABEL, SHOW_APPROVAL, STALE, STEPS_LABEL, follow_pointer,
    workflow_ui,
};
use codemason_gui::panels::workflow_tab::NO_ACTIVE_WORKFLOW;
use codemason_storage::{
    DecideOutcome, NewWorkflowRun, WorkflowRunRow, WorkflowRunStatus, WorkflowStepRow,
    WorkflowStepStatus,
};
use craft_keymap::Platform;
use craft_ui::docking::{Action, Layout, Placement, Zone};
use egui::Key;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::{Value, json};

/// The owner of the stored runs: another process that is alive.
const OWNER: &str = "other";

/// The workflow `flow` with these steps and links.
fn flow(steps: Value, links: Value) -> Value {
    json!({
        "version": 1,
        "name": "flow",
        "description": "A test flow",
        "roles": { "builder": { "agent": "general" } },
        "steps": steps,
        "links": links,
    })
}

/// `build`, which leads to the approvals `accept` and `ship`.
fn two_approvals() -> Value {
    flow(
        json!({
            "build": { "type": "agent", "role": "builder", "prompt": "Build" },
            "accept": { "type": "approval", "message": "Accept this change?" },
            "ship": { "type": "approval", "message": "Ship it today?" },
        }),
        json!([
            { "from": "build", "on": "done", "to": "accept" },
            { "from": "build", "on": "done", "to": "ship" },
        ]),
    )
}

/// `build`, the check `test` that repeats from it, then `accept`; `test` also
/// leads to `fix`, and `build` leads past `test` to `accept`.
fn branching() -> Value {
    flow(
        json!({
            "build": { "type": "agent", "role": "builder", "prompt": "Build" },
            "test": {
                "type": "check",
                "run": "true",
                "repeat": { "from": "build", "max_attempts": 3 },
            },
            "accept": { "type": "approval", "message": "Fine?" },
            "fix": { "type": "agent", "role": "builder", "prompt": "Fix" },
        }),
        json!([
            { "from": "build", "on": "done", "to": "test" },
            { "from": "build", "on": "failed", "to": "accept" },
            { "from": "test", "on": "confirmed", "to": "accept" },
            { "from": "test", "on": "contradicted", "to": "fix" },
        ]),
    )
}

// ---------------------------------------------------------------- the window

/// The window: low, so that the decision starts below the pane's edge.
const WINDOW: egui::Vec2 = egui::vec2(1400.0, 640.0);

/// A running window over stored runs, in a project folder of its own.
struct Rig {
    runtime: tokio::runtime::Runtime,
    harness: Harness<'static, Shell>,
    _dir: tempfile::TempDir,
}

/// Stores the run `id` of [`two_approvals`] in `folder`, with `build` done and
/// both approvals waiting. Its owner was last alive at `heartbeat`.
fn store_run(app: &App, id: &str, folder: &Path, heartbeat: i64) {
    let run = NewWorkflowRun {
        id: id.to_string(),
        name: "flow".to_string(),
        source: two_approvals().to_string(),
        inputs_json: "{}".to_string(),
        blueprints_json: None,
        working_dir: folder.display().to_string(),
        run_session_id: format!("session-{id}"),
        starter_session_id: None,
    };
    let storage = &app.storage;
    storage
        .insert_workflow_run(&run, OWNER, heartbeat)
        .expect("run");
    let start = |step, status| {
        let started = storage.start_workflow_step(id, OWNER, step, status, false, 1);
        assert_eq!(started.expect("start"), Some(1));
    };
    start("build", WorkflowStepStatus::Running);
    let session = format!("{id}-build");
    storage
        .create_session(&session, &folder.display().to_string())
        .expect("session");
    assert!(
        storage
            .set_workflow_step_session(id, OWNER, "build", 1, &session)
            .expect("step session")
    );
    assert!(
        storage
            .finish_workflow_step(id, OWNER, "build", 1, "done", "built", None, 2)
            .expect("finish")
    );
    start("accept", WorkflowStepStatus::Waiting);
    start("ship", WorkflowStepStatus::Waiting);
}

/// A heartbeat of the future: the run stays live during the test.
const ALIVE: i64 = i64::MAX / 2;

/// A heartbeat of long ago: the run is interrupted.
const DEAD: i64 = 1;

/// A draft that the App runs as soon as an `Enter` reaches it, which leaves its
/// answer in the transcript.
const DRAFT: &str = "/help";

/// A window whose Workflow pane shows the run `run-a`; `run-b` is stored too.
fn rig() -> Rig {
    rig_with(ALIVE)
}

/// [`rig`], with this heartbeat for the owner of both runs.
fn rig_with(heartbeat: i64) -> Rig {
    rig_in(heartbeat, &default_layout())
}

/// [`rig`], with the Workflow tab moved to the right of the transcript, where a
/// divider follows it.
fn rig_beside() -> Rig {
    let mut layout = default_layout();
    let beside = Action::Move {
        panel: PaneId::Workflow,
        anchor: PaneId::Messages,
        placement: Placement::Split(Zone::Right),
    };
    layout.apply(beside).expect("move");
    rig_in(ALIVE, &layout)
}

/// [`rig_with`] this layout of the window.
fn rig_in(heartbeat: i64, layout: &Layout<PaneId>) -> Rig {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let dir = crate::scratch_tempdir("workflow-pane-");
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        let folder = dir.path().canonicalize().expect("folder");
        app.cwd_path = folder.clone();
        app.session.directory = folder.clone();
        app.cwd = folder.display().to_string();
        app.sidebar.visible = false;
        store_run(&app, "run-a", &folder, heartbeat);
        store_run(&app, "run-b", &folder, heartbeat);
        app.open_workflow_pane(Some("run-a".to_string()));
        app
    };
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = codemason_app_core::log_channel::tui_log_channel(64);
    let layout_file = dir.path().join("gui-layout.json");
    save_dock(&layout_file, layout, &HiddenPanes::new()).expect("save layout");
    let shell = Shell::new(app)
        .with_layout_file(layout_file)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let harness = Harness::builder()
        .with_size(WINDOW)
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    let mut rig = Rig {
        runtime,
        harness,
        _dir: dir,
    };
    rig.step_until("the run is read", |app| app.workflow_pane.run.is_some());
    // The pane has faded in.
    rig.harness.run_steps(20);
    rig
}

impl Rig {
    fn app(&self) -> &App {
        self.harness.state().app()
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

    /// Presses and releases `key`, and draws the frames after it.
    fn press(&mut self, key: Key) {
        self.harness.key_press(key);
        self.harness.run_steps(3);
    }

    /// Presses Tab until the control with this role and label has the focus.
    /// The window has more buttons called [`RESUME`]; the pane's is meant.
    fn tab_to(&mut self, role: Role, label: &str) {
        for _ in 0..150 {
            let pane = self
                .harness
                .get_by_role_and_label(Role::ComboBox, RUN_LABEL);
            let from = pane.rect().min;
            let reached = self
                .harness
                .query_all_by_role_and_label(role, label)
                .any(|node| {
                    node.is_focused() && node.rect().min.x >= from.x && node.rect().min.y >= from.y
                });
            if reached {
                return;
            }
            self.press(Key::Tab);
        }
        panic!("Tab never reached {label}");
    }

    /// Clicks the control with this label, scrolled into view.
    fn click(&mut self, label: &str) {
        self.harness.get_by_label(label).scroll_to_me();
        self.harness.run_steps(20);
        self.harness.get_by_label(label).click();
        self.harness.run_steps(3);
    }

    /// Presses and releases the pointer at `at`, in a frame each.
    fn click_at(&mut self, at: egui::Pos2) {
        self.harness.event(egui::Event::PointerMoved(at));
        for pressed in [true, false] {
            self.harness.event(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        self.harness.step();
    }

    /// Shows `run-a` with `build` selected, which waits for nobody.
    fn select_build(&mut self) {
        let pane = &mut self.harness.state_mut().app_mut().workflow_pane;
        pane.select_step(Some("build".to_string()));
        self.harness.run_steps(3);
    }

    fn selected(&self) -> Option<&str> {
        self.app().workflow_pane.selected_step()
    }

    /// How `step` of `run` is stored: its exit, once it has one.
    fn stored_exit(&self, run: &str, step: &str) -> Option<String> {
        let steps = self.app().storage.workflow_steps(run).expect("steps");
        let step = steps.into_iter().find(|s| s.step == step).expect("step");
        step.exit
    }

    fn cancel_requested(&self, run: &str) -> bool {
        let row = self.app().storage.workflow_run(run).expect("read");
        row.expect("run").cancel_requested
    }

    /// Puts [`DRAFT`] in the prompt.
    fn type_draft(&mut self) {
        self.harness.state_mut().app_mut().session.input = DRAFT.to_string();
        self.harness.step();
    }

    /// Presses Enter once more, which must leave the draft alone.
    fn enter_keeps_the_draft(&mut self) {
        self.press(Key::Enter);
        let session = &self.app().session;
        assert_eq!(session.input, DRAFT);
        assert!(session.messages.is_empty(), "{:?}", session.messages);
    }

    /// Finishes the waiting `step` of `run-a` as another process would, and
    /// waits until the pane shows it.
    fn approve_elsewhere(&mut self, step: &'static str) {
        let storage = &self.app().storage;
        let done = storage.decide_workflow_step("run-a", step, None, "approved", "", 3);
        assert_eq!(done.expect("decide"), DecideOutcome::Recorded);
        self.harness.state_mut().app_mut().workflow_pane.read_at = None;
        self.step_until("the decision is shown", |app| {
            let run = app.workflow_pane.run.as_ref().expect("a run");
            let shown = run.steps.iter().find(|s| s.id == step).expect("step");
            shown.state.as_str() == "approved"
        });
    }

    /// Waits for the action in flight and for the read after it.
    fn finish_action(&mut self) {
        self.step_until("the action is done", |app| {
            !app.workflow_actions_blocked() && !app.workflow_pane.is_reading()
        });
    }
}

#[test]
fn step_list_is_usable_by_keyboard() {
    let mut rig = rig();
    assert_eq!(rig.selected(), Some("accept"));
    rig.tab_to(Role::ListBox, STEPS_LABEL);

    rig.press(Key::ArrowDown);
    assert_eq!(rig.selected(), Some("ship"));
    rig.harness.get_by_label("Ship it today?");
    let card = rig
        .harness
        .get_by_role_and_label(Role::Button, "ship, approval, waiting");
    assert_eq!(card.accesskit_node().is_selected(), Some(true));
    rig.harness
        .get_by_role_and_label(Role::ListBox, STEPS_LABEL);
    rig.press(Key::ArrowDown);
    assert_eq!(rig.selected(), Some("ship"), "it is the last step");

    rig.tab_to(Role::Button, APPROVE);
    rig.harness.run_steps(20);
    let approve = rig
        .harness
        .get_by_role_and_label(Role::Button, APPROVE)
        .rect();
    assert!(
        approve.bottom() < WINDOW.y,
        "Tab brings it into view: {approve}"
    );
    rig.press(Key::Enter);
    rig.finish_action();
    assert_eq!(
        rig.stored_exit("run-a", "ship").as_deref(),
        Some("approved")
    );
    assert_eq!(rig.stored_exit("run-a", "accept"), None, "the other waits");
    assert_eq!(rig.selected(), Some("ship"), "the selection does not jump");
}

#[test]
fn keys_on_the_pane_do_not_send_the_draft() {
    let mut rig = rig();
    rig.type_draft();
    rig.tab_to(Role::ListBox, STEPS_LABEL);
    rig.press(Key::Space);
    rig.enter_keeps_the_draft();
}

#[test]
fn enter_after_resume_does_not_send_the_draft() {
    let mut rig = rig_with(DEAD);
    rig.type_draft();
    rig.tab_to(Role::Button, RESUME);
    rig.press(Key::Enter);
    let changed = |app: &App| {
        let run = app.workflow_pane.run.as_ref();
        app.workflow_actions_blocked()
            || run.is_some_and(|run| run.report.status != DisplayStatus::Interrupted)
    };
    assert!(changed(rig.app()), "the run was asked to go on");
    rig.enter_keeps_the_draft();
}

#[test]
fn enter_after_the_cancel_question_does_not_send_the_draft() {
    // Kept with Esc, kept with its button, confirmed.
    for answer in [Some(Key::Escape), None, Some(Key::Enter)] {
        let mut rig = rig();
        rig.type_draft();
        rig.tab_to(Role::Button, CANCEL_RUN);
        rig.press(Key::Enter);
        rig.harness.get_by_label(CONFIRM_CANCEL_RUN);
        match answer {
            Some(key) => rig.press(key),
            None => rig.click(KEEP_RUN),
        }
        assert!(rig.harness.query_by_label(CONFIRM_CANCEL_RUN).is_none());
        rig.enter_keeps_the_draft();
        rig.finish_action();
        assert_eq!(rig.cancel_requested("run-a"), answer == Some(Key::Enter));
        rig.enter_keeps_the_draft();
    }
}

#[test]
fn enter_after_choosing_a_run_does_not_send_the_draft() {
    // The run that is shown already, and another one.
    for option in ["flow run-a, running", "flow run-b, running"] {
        let mut rig = rig();
        rig.type_draft();
        rig.tab_to(Role::ComboBox, RUN_LABEL);
        rig.press(Key::Enter);
        rig.tab_to(Role::MenuItem, option);
        rig.press(Key::Enter);
        assert!(rig.harness.query_by_label(option).is_none(), "closed");
        rig.enter_keeps_the_draft();
    }
}

#[test]
fn enter_after_a_focused_button_went_away_does_not_send_the_draft() {
    let mut rig = rig();
    rig.type_draft();
    rig.tab_to(Role::Button, APPROVE);
    rig.approve_elsewhere("accept");
    assert!(rig.harness.query_by_label(APPROVE).is_none());
    rig.enter_keeps_the_draft();
}

#[test]
fn typing_a_note_goes_on_after_someone_else_decided() {
    let mut rig = rig();
    rig.type_draft();
    rig.tab_to(Role::MultilineTextInput, NOTE_LABEL);
    rig.harness.event(egui::Event::Text("looks ".into()));
    rig.harness.run_steps(3);
    rig.approve_elsewhere("accept");
    rig.harness.get_by_label(ALREADY_DECIDED);
    for button in [APPROVE, REJECT] {
        assert!(rig.harness.query_by_label(button).is_none(), "{button}");
    }
    rig.harness.event(egui::Event::Text("good".into()));
    rig.harness.run_steps(3);
    rig.enter_keeps_the_draft();
    let steps = rig.app().storage.workflow_steps("run-a").expect("steps");
    let accept = steps.iter().find(|s| s.step == "accept").expect("accept");
    assert_eq!(accept.output.as_deref().unwrap_or(""), "");

    // The field goes when the person leaves it, and what was typed with it.
    rig.press(Key::Escape);
    assert!(rig.harness.query_by_label(NOTE_LABEL).is_none());
    assert!(rig.harness.query_by_label(ALREADY_DECIDED).is_none());
    assert_eq!(rig.app().workflow_pane.note, "");
    rig.enter_keeps_the_draft();
}

/// Whether a divider between two panes has the focus.
fn on_a_divider(rig: &Rig) -> bool {
    let mut dividers = rig.harness.query_all_by_role(Role::Splitter);
    dividers.any(|divider| divider.is_focused())
}

#[test]
fn enter_on_the_divider_after_the_pane_does_not_send_the_draft() {
    // From the last button, and from the note field of a decided approval.
    for decided in [false, true] {
        let mut rig = rig_beside();
        rig.type_draft();
        if decided {
            rig.tab_to(Role::MultilineTextInput, NOTE_LABEL);
            rig.approve_elsewhere("accept");
            rig.harness.get_by_label(ALREADY_DECIDED);
        } else {
            rig.tab_to(Role::Button, REJECT);
        }
        rig.press(Key::Tab);
        assert!(on_a_divider(&rig), "the divider is the next stop");
        rig.enter_keeps_the_draft();
        assert!(on_a_divider(&rig), "it keeps the focus");
    }
}

#[test]
fn a_divider_keeps_its_arrows_and_leaves_typing_to_the_prompt() {
    let mut rig = rig_beside();
    rig.type_draft();
    rig.tab_to(Role::Button, REJECT);
    rig.press(Key::Tab);
    assert!(on_a_divider(&rig));
    let width = |rig: &Rig| {
        let picker = rig.harness.get_by_role_and_label(Role::ComboBox, RUN_LABEL);
        picker.rect().width()
    };
    let before = width(&rig);
    rig.press(Key::ArrowLeft);
    rig.harness.run_steps(20);
    assert_ne!(width(&rig), before, "the pane is resized");
    assert!(on_a_divider(&rig));

    // A space is typing too: a divider has nothing to press.
    for (key, text) in [(Key::Space, " "), (Key::X, "x")] {
        rig.harness.key_down(key);
        rig.harness.event(egui::Event::Text(text.to_string()));
        rig.harness.key_up(key);
        rig.harness.run_steps(3);
    }
    let input = &rig.app().session.input;
    assert!(input.contains(' ') && input.contains('x'), "{input:?}");
}

#[test]
fn a_note_goes_with_no_other_approval() {
    let mut rig = rig();
    rig.tab_to(Role::MultilineTextInput, NOTE_LABEL);
    rig.harness.event(egui::Event::Text("for accept".into()));
    rig.harness.run_steps(3);
    assert_eq!(rig.app().workflow_pane.note, "for accept");

    // A refresh that keeps the selection keeps the note.
    rig.harness.state_mut().app_mut().workflow_pane.read_at = None;
    rig.harness.step();
    rig.step_until("read again", |app| !app.workflow_pane.is_reading());
    assert_eq!(rig.app().workflow_pane.note, "for accept");

    // Someone else decides while the note is being typed.
    rig.approve_elsewhere("accept");
    rig.tab_to(Role::ListBox, STEPS_LABEL);
    rig.press(Key::ArrowDown);
    assert_eq!(rig.selected(), Some("ship"));
    assert_eq!(rig.app().workflow_pane.note, "");
    rig.click(APPROVE);
    rig.finish_action();
    let steps = rig.app().storage.workflow_steps("run-a").expect("steps");
    let ship = steps.iter().find(|s| s.step == "ship").expect("ship");
    assert_eq!(ship.exit.as_deref(), Some("approved"));
    assert_ne!(ship.output.as_deref(), Some("for accept"));
}

#[test]
fn view_command_shows_its_run_without_more_input() {
    let mut rig = rig();
    assert_eq!(
        rig.harness.state().layout().panel_state(&PaneId::Workflow),
        craft_ui::docking::PanelState::Front
    );
    rig.harness.state_mut().app_mut().session.input = "/workflow view run-b".to_string();
    let prompt = codemason_gui::panels::prompt::prompt_id(&rig.harness.ctx);
    rig.harness.ctx.memory_mut(|m| m.request_focus(prompt));
    rig.harness.step();
    rig.harness.key_press(Key::Enter);
    rig.harness.step();
    // From here on, a frame is drawn only when the window asks for one.
    let deadline = Instant::now() + Duration::from_secs(30);
    let shown = |rig: &Rig| {
        let run = rig.app().workflow_pane.run.as_ref();
        run.is_some_and(|run| run.report.run.id == "run-b")
    };
    while !shown(&rig) {
        assert!(Instant::now() < deadline, "run-b is never shown");
        let views = &rig.harness.output().viewport_output;
        let delay = views[&egui::ViewportId::ROOT].repaint_delay;
        assert!(delay < Duration::from_secs(1), "no frame is due: {delay:?}");
        std::thread::sleep(delay);
        rig.harness.step();
    }
}

#[test]
fn note_typing_stays_in_the_note() {
    let mut rig = rig();
    rig.harness.state_mut().app_mut().session.input = "draft".to_string();
    // Tab brings the field into view; a click would need it there already.
    rig.tab_to(Role::MultilineTextInput, NOTE_LABEL);
    rig.harness.run_steps(20);
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, WINDOW);
    let field = rig.harness.get_by_label(NOTE_LABEL).rect();
    assert!(window.contains_rect(field), "{field}");
    rig.harness
        .event(egui::Event::Text("looks good".to_string()));
    rig.harness.run_steps(3);
    assert_eq!(rig.app().workflow_pane.note, "looks good");
    assert_eq!(rig.app().session.input, "draft");

    rig.click(REJECT);
    rig.finish_action();
    let steps = rig.app().storage.workflow_steps("run-a").expect("steps");
    let accept = steps.iter().find(|s| s.step == "accept").expect("accept");
    assert_eq!(accept.exit.as_deref(), Some("rejected"));
    assert_eq!(accept.output.as_deref(), Some("looks good"));
}

#[test]
fn a_decision_is_about_the_question_on_screen() {
    let mut rig = rig();
    rig.tab_to(Role::Button, APPROVE);
    // The step is asked again, and the pane has not read that yet.
    rig.harness.state_mut().app_mut().workflow_pane.read_at = Some(Instant::now());
    let storage = &rig.app().storage;
    let decided = storage.decide_workflow_step("run-a", "accept", None, "rejected", "", 3);
    assert_eq!(decided.expect("decide"), DecideOutcome::Recorded);
    let waiting = WorkflowStepStatus::Waiting;
    let again = storage.start_workflow_step("run-a", OWNER, "accept", waiting, false, 4);
    assert_eq!(again.expect("step"), Some(2));
    rig.press(Key::Enter);
    rig.finish_action();

    let steps = rig.app().storage.workflow_steps("run-a").expect("steps");
    let asked_again = steps.iter().find(|s| s.step == "accept" && s.attempt == 2);
    assert_eq!(asked_again.expect("attempt 2").exit, None);
    let error = rig.app().workflow_pane.action_error.as_deref();
    assert!(error.is_some_and(|e| e.contains("attempt 1")), "{error:?}");
}

#[test]
fn show_goes_through_all_waiting_steps() {
    let mut rig = rig();
    rig.select_build();
    for step in ["accept", "ship", "accept"] {
        rig.click(SHOW_APPROVAL);
        assert_eq!(rig.selected(), Some(step));
    }
    assert_eq!(rig.stored_exit("run-a", "accept"), None);
    assert_eq!(rig.stored_exit("run-a", "ship"), None);
}

/// The window after a click on the left end of [`SHOW_APPROVAL`] that has brought
/// [`REJECT`] of `accept` to the pointer, and where that is. Two frames are as far
/// apart as two slow clicks.
fn reject_under_pointer() -> (Rig, egui::Pos2) {
    let mut rig = rig();
    // The pane has room for the whole question, but not for the list as well.
    rig.harness.set_size(egui::vec2(400.0, 720.0));
    rig.click(SHOW_APPROVAL);
    rig.harness.run_steps(10);
    // The status bar can still grow meanwhile, which moves the lower edge.
    for _ in 0..5 {
        let target = rig.harness.get_by_label(REJECT).rect().center();
        rig.select_build();
        rig.harness.run_steps(10);
        let show = |rig: &Rig| {
            let show = rig
                .harness
                .get_by_role_and_label(Role::Button, SHOW_APPROVAL);
            show.rect().left_center() + egui::vec2(8.0, 0.0)
        };
        // Scroll the button to where Reject was, with the pointer beside the list.
        let beside = egui::pos2(20.0, 380.0);
        rig.harness.event(egui::Event::PointerMoved(beside));
        rig.harness.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, target.y - show(&rig).y),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
        rig.harness.run_steps(20);
        let at = show(&rig);
        rig.click_at(at);
        rig.harness.run_steps(10);
        let reject = rig.harness.query_by_label(REJECT).map(|it| it.rect());
        if reject.is_some_and(|it| it.shrink(4.0).contains(at)) {
            assert_eq!(rig.selected(), Some("accept"));
            return (rig, at);
        }
        rig.click(SHOW_APPROVAL);
        rig.harness.run_steps(10);
    }
    panic!("Reject never comes under the pointer");
}

#[test]
fn a_slow_second_click_on_show_decides_nothing() {
    let (mut rig, at) = reject_under_pointer();
    // A hand is never quite still, and drifts more than a click may move.
    let drift = at + egui::vec2(12.0, 2.0);
    let reject = rig.harness.get_by_label(REJECT).rect();
    assert!(reject.contains(drift), "{reject}");
    for place in [at, at + egui::vec2(3.0, 1.0), drift, at] {
        rig.click_at(place);
        rig.harness.run_steps(5);
        assert!(!rig.app().workflow_action_running(), "at {place}");
        assert_eq!(rig.stored_exit("run-a", "accept"), None, "at {place}");
    }

    // The pointer has been elsewhere.
    rig.harness
        .event(egui::Event::PointerMoved(at - egui::vec2(0.0, 60.0)));
    rig.harness.step();
    rig.click_at(at);
    rig.finish_action();
    let exit = rig.stored_exit("run-a", "accept");
    assert_eq!(exit.as_deref(), Some("rejected"));
}

#[test]
fn a_pointer_that_left_while_the_run_was_hidden_decides() {
    let (mut rig, at) = reject_under_pointer();
    let alt = |rig: &mut Rig, key| {
        rig.harness.key_press_modifiers(egui::Modifiers::ALT, key);
        rig.harness.run_steps(10);
    };
    alt(&mut rig, Key::Num1);
    assert!(rig.harness.query_by_label(REJECT).is_none());
    for place in [egui::Pos2::ZERO, at] {
        rig.harness.event(egui::Event::PointerMoved(place));
        rig.harness.step();
    }
    alt(&mut rig, Key::Num2);
    let reject = rig.harness.get_by_label(REJECT).rect();
    assert!(reject.contains(at), "{reject}");
    rig.click_at(at);
    rig.finish_action();
    let exit = rig.stored_exit("run-a", "accept");
    assert_eq!(exit.as_deref(), Some("rejected"));
}

#[test]
fn a_key_decides_with_the_pointer_where_show_was() {
    let (mut rig, _) = reject_under_pointer();
    rig.harness.get_by_label(REJECT).focus();
    rig.harness.run_steps(3);
    assert!(rig.harness.get_by_label(REJECT).is_focused());
    rig.press(Key::Enter);
    rig.finish_action();
    let exit = rig.stored_exit("run-a", "accept");
    assert_eq!(exit.as_deref(), Some("rejected"));
}

#[test]
fn a_tap_elsewhere_decides_at_once() {
    let (mut rig, at) = reject_under_pointer();
    let reject = rig.harness.get_by_label(REJECT).rect();
    // Show began 8 points to the left of where it was pressed.
    let elsewhere = egui::pos2(reject.left() + 6.0, at.y);
    assert!(elsewhere.x < at.x - 8.0, "{elsewhere}");
    // Move and press arrive in one frame.
    let button = |pressed| egui::Event::PointerButton {
        pos: elsewhere,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let events = &mut rig.harness.input_mut().events;
    events.extend([
        egui::Event::PointerMoved(elsewhere),
        button(true),
        button(false),
    ]);
    rig.harness.step();
    rig.finish_action();
    let exit = rig.stored_exit("run-a", "accept");
    assert_eq!(exit.as_deref(), Some("rejected"));
}

#[test]
fn show_by_keyboard_decides_nothing() {
    let mut rig = rig();
    rig.type_draft();
    rig.select_build();
    rig.tab_to(Role::Button, SHOW_APPROVAL);
    for (key, step) in [
        (Key::Enter, "accept"),
        (Key::Enter, "ship"),
        (Key::Space, "accept"),
    ] {
        rig.press(key);
        // The details have scrolled into view.
        rig.harness.run_steps(20);
        assert_eq!(rig.selected(), Some(step));
        let show = rig
            .harness
            .get_by_role_and_label(Role::Button, SHOW_APPROVAL);
        assert!(show.is_focused(), "after {key:?}");
    }
    assert!(!rig.app().workflow_action_running());
    assert_eq!(rig.stored_exit("run-a", "accept"), None);
    assert_eq!(rig.stored_exit("run-a", "ship"), None);
    let session = &rig.app().session;
    assert_eq!(session.input, DRAFT);
    assert!(session.messages.is_empty(), "{:?}", session.messages);
}

#[test]
fn show_keeps_the_note_of_its_step_only() {
    let mut rig = rig();
    rig.approve_elsewhere("ship");
    rig.harness.state_mut().app_mut().workflow_pane.note = "for accept".to_string();
    rig.click(SHOW_APPROVAL);
    assert_eq!(rig.selected(), Some("accept"));
    assert_eq!(rig.app().workflow_pane.note, "for accept");

    rig.select_build();
    rig.harness.state_mut().app_mut().workflow_pane.note = "for build".to_string();
    rig.click(SHOW_APPROVAL);
    assert_eq!(rig.app().workflow_pane.note, "");
}

#[test]
fn cancel_asks_first() {
    let mut rig = rig();
    rig.click(CANCEL_RUN);
    rig.harness.get_by_label(CONFIRM_CANCEL_RUN);
    // Drawn as plain text, so Markdown marks would be seen.
    rig.harness
        .get_by_label_contains("Run run-a of \"flow\" stops");
    rig.press(Key::Escape);
    assert!(rig.harness.query_by_label(CONFIRM_CANCEL_RUN).is_none());
    assert!(!rig.app().workflow_action_running());
    assert!(!rig.cancel_requested("run-a"));

    rig.click(CANCEL_RUN);
    rig.click(KEEP_RUN);
    assert!(!rig.cancel_requested("run-a"));

    rig.click(CANCEL_RUN);
    rig.click(CONFIRM_CANCEL_RUN);
    rig.finish_action();
    assert!(rig.cancel_requested("run-a"));
    assert!(!rig.cancel_requested("run-b"));
}

/// A key that is held down on `Cancel run` opens the question, and answers nothing.
#[test]
fn a_held_enter_does_not_confirm_the_cancel_question() {
    let mut rig = rig();
    rig.tab_to(Role::Button, CANCEL_RUN);
    // egui takes each press without a release between them for a repeated one.
    for _ in 0..6 {
        rig.harness.key_down(Key::Enter);
        rig.harness.step();
        assert!(!rig.app().workflow_action_running());
    }
    rig.harness.get_by_label(CONFIRM_CANCEL_RUN);
    rig.harness.key_up(Key::Enter);
    rig.harness.run_steps(3);
    assert!(!rig.cancel_requested("run-a"));

    // A new press is an answer.
    rig.press(Key::Enter);
    rig.finish_action();
    assert!(rig.cancel_requested("run-a"));
}

/// The key has decided about one attempt. When the step asks again, it is the same step
/// in the same place, and only a new press decides.
#[test]
fn a_held_enter_does_not_decide_when_the_step_asks_again() {
    for (button, exit) in [(APPROVE, "approved"), (REJECT, "rejected")] {
        let mut rig = rig();
        rig.tab_to(Role::Button, button);
        let hold = |rig: &mut Rig| {
            // egui takes each press without a release between them for a repeated one.
            rig.harness.key_down(Key::Enter);
            rig.harness.step();
        };
        hold(&mut rig);
        let deadline = Instant::now() + Duration::from_secs(30);
        while rig.stored_exit("run-a", "accept").is_none() {
            assert!(Instant::now() < deadline, "never decided");
            std::thread::sleep(Duration::from_millis(5));
            hold(&mut rig);
        }
        assert_eq!(rig.stored_exit("run-a", "accept").as_deref(), Some(exit));
        let waiting = WorkflowStepStatus::Waiting;
        let storage = &rig.app().storage;
        let again = storage.start_workflow_step("run-a", OWNER, "accept", waiting, false, 4);
        assert_eq!(again.expect("step"), Some(2));
        let asks_again = |app: &App| {
            let run = app.workflow_pane.run.as_ref().expect("a run");
            let step = run.steps.iter().find(|s| s.id == "accept").expect("step");
            step.attempts.len() == 2 && !app.workflow_actions_blocked()
        };
        rig.harness.state_mut().app_mut().workflow_pane.read_at = None;
        while !asks_again(rig.app()) {
            assert!(Instant::now() < deadline, "never asked again");
            std::thread::sleep(Duration::from_millis(5));
            hold(&mut rig);
        }
        assert_eq!(rig.selected(), Some("accept"));
        for _ in 0..10 {
            hold(&mut rig);
            assert!(!rig.app().workflow_action_running(), "{button}");
        }
        rig.harness.get_by_role_and_label(Role::Button, button);
        let steps = rig.app().storage.workflow_steps("run-a").expect("steps");
        let second = steps
            .iter()
            .find(|s| s.step == "accept" && s.attempt == 2)
            .expect("attempt 2");
        assert_eq!(second.exit, None, "{button}");
        assert_eq!(rig.stored_exit("run-a", "ship"), None, "{button}");
    }
}

/// The second click of a double click must not cancel the run, nor close the
/// question unread.
#[test]
fn a_double_click_on_cancel_run_only_asks() {
    let mut rig = rig();
    let entry = rig.harness.get_by_label(CANCEL_RUN).rect().center();
    rig.click(CANCEL_RUN);
    let confirm = rig.harness.get_by_label(CONFIRM_CANCEL_RUN).rect().center();
    rig.press(Key::Escape);
    // On the button of the pane, and where the question puts its own.
    for at in [entry, confirm] {
        // Frames of the test are too long for a double click, so time stands still.
        let now = rig.harness.ctx.input(|i| i.time) + 2.0;
        rig.harness.input_mut().time = Some(now);
        for click in ["first", "second"] {
            for pressed in [true, false] {
                rig.harness.event(egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            rig.harness.run_steps(3);
            if at == confirm && click == "first" {
                workflow_cancel::open(&rig.harness.ctx, "run-a");
                rig.harness.run_steps(3);
            }
            let is_open = workflow_cancel::is_open(&rig.harness.ctx);
            assert!(is_open, "at {at:?}: open after the {click} click");
        }
        rig.harness.input_mut().time = Some(now + 2.0);
        rig.press(Key::Escape);
        assert!(!workflow_cancel::is_open(&rig.harness.ctx));
        assert!(!rig.app().workflow_action_running());
        assert!(!rig.cancel_requested("run-a"));
    }
}

#[test]
fn cancel_question_is_only_about_its_run() {
    let mut rig = rig();
    rig.click(CANCEL_RUN);
    rig.harness.get_by_label(CONFIRM_CANCEL_RUN);
    {
        let _enter = rig.runtime.enter();
        let app = rig.harness.state_mut().app_mut();
        app.select_workflow_run("run-b".to_string());
    }
    // Enter would confirm the question if it were still there.
    rig.press(Key::Enter);
    rig.step_until("the other run is read", |app| {
        app.workflow_pane.run.is_some()
    });
    assert!(rig.harness.query_by_label(CONFIRM_CANCEL_RUN).is_none());
    assert!(!rig.app().workflow_action_running());
    assert!(!rig.cancel_requested("run-a"));
    assert!(!rig.cancel_requested("run-b"));
}

#[test]
fn cancel_question_closes_when_another_run_is_shown() {
    let stays_open = |asked: &'static str| {
        let palette = palette();
        let mut app = support::make_app();
        app.workflow_pane.shown = true;
        show(
            &mut app,
            waiting_view(DisplayStatus::Waiting, true),
            "accept",
        );
        let mut harness = Harness::new_ui_state(
            move |ui, app: &mut App| workflow_cancel::show(ui.ctx(), app, &palette),
            app,
        );
        workflow_cancel::open(&harness.ctx, asked);
        harness.run_steps(2);
        workflow_cancel::is_open(&harness.ctx)
    };
    assert!(stays_open("run"));
    assert!(!stays_open("another run"));
}

#[test]
fn open_session_focuses_the_step_session() {
    let mut rig = rig();
    rig.tab_to(Role::ListBox, STEPS_LABEL);
    rig.press(Key::Home);
    assert_eq!(rig.selected(), Some("build"));
    rig.click(OPEN_SESSION);
    let app = rig.app();
    assert_eq!(app.workflow_pane.action_error, None);
    assert_eq!(app.session.session_id.as_deref(), Some("run-a-build"));
    let layout = rig.harness.state().layout();
    assert_eq!(
        layout.panel_state(&PaneId::Messages),
        craft_ui::docking::PanelState::Front,
        "what the step did can be seen"
    );
}

#[test]
fn another_run_is_chosen_in_the_picker() {
    let mut rig = rig();
    rig.harness.get_by_role(Role::ComboBox).click();
    rig.harness.run_steps(3);
    rig.harness
        .get_by_role_and_label(Role::MenuItem, "flow run-b, running")
        .click();
    rig.harness.run_steps(2);
    rig.step_until("the other run is read", |app| {
        let run = app.workflow_pane.run.as_ref();
        run.is_some_and(|run| run.report.run.id == "run-b")
    });
}

#[test]
fn opening_the_pane_again_brings_it_to_the_front() {
    let mut rig = rig();
    rig.harness
        .key_press_modifiers(egui::Modifiers::ALT, Key::Num1);
    rig.harness.run_steps(3);
    let front = |rig: &Rig| rig.harness.state().layout().panel_state(&PaneId::Workflow);
    assert_eq!(front(&rig), craft_ui::docking::PanelState::Open, "covered");
    {
        let _enter = rig.runtime.enter();
        rig.harness.state_mut().app_mut().open_workflow_pane(None);
    }
    rig.harness.run_steps(3);
    assert_eq!(front(&rig), craft_ui::docking::PanelState::Front);
}

#[test]
fn a_pane_shown_again_does_not_take_the_keyboard() {
    let mut rig = rig();
    rig.type_draft();
    rig.tab_to(Role::Button, APPROVE);
    // The transcript covers it, and its button goes away meanwhile.
    rig.harness
        .key_press_modifiers(egui::Modifiers::ALT, Key::Num1);
    rig.harness.run_steps(3);
    let front = |rig: &Rig| rig.harness.state().layout().panel_state(&PaneId::Workflow);
    assert_eq!(front(&rig), craft_ui::docking::PanelState::Open, "covered");
    let prompt = Some(codemason_gui::panels::prompt::prompt_id(&rig.harness.ctx));
    let focused = |rig: &Rig| rig.harness.ctx.memory(|m| m.focused());
    assert_eq!(focused(&rig), prompt);

    rig.harness.state_mut().app_mut().workflow_pane.raise = true;
    rig.approve_elsewhere("accept");
    rig.harness.run_steps(3);
    assert_eq!(front(&rig), craft_ui::docking::PanelState::Front);
    assert_eq!(focused(&rig), prompt, "nobody gave it the keyboard");
}

// ------------------------------------------------------------ the pane alone

/// An attempt of `step`, finished when it has an `exit`.
pub(crate) fn attempt(
    step: &str,
    attempt: u32,
    status: WorkflowStepStatus,
    exit: Option<&str>,
) -> WorkflowStepRow {
    WorkflowStepRow {
        run_id: "run".to_string(),
        step: step.to_string(),
        attempt,
        status,
        exit: exit.map(str::to_string),
        output: None,
        reason: None,
        session_id: None,
        finish_order: None,
        started_ms: 1,
        ended_ms: None,
    }
}

/// A run of `source` with these attempts, in the folder `/project`.
pub(crate) fn view(
    source: &str,
    status: DisplayStatus,
    steps: Vec<WorkflowStepRow>,
    own: bool,
) -> RunView {
    let waiting = steps
        .iter()
        .filter(|step| step.status == WorkflowStepStatus::Waiting)
        .map(|step| WaitingApproval {
            step: step.step.clone(),
            message: format!("Is {} fine?", step.step),
        })
        .collect();
    let report = RunReport {
        cost: Default::default(),
        parts: Vec::new(),
        run: WorkflowRunRow {
            id: "run".to_string(),
            name: "flow".to_string(),
            source: source.to_string(),
            inputs_json: "{}".to_string(),
            blueprints_json: None,
            working_dir: "/project".to_string(),
            run_session_id: "run-session".to_string(),
            starter_session_id: None,
            status: WorkflowRunStatus::Running,
            reason: None,
            cancel_requested: false,
            owner: None,
            heartbeat_ms: 1,
            active_ms: 0,
            agent_starts: 0,
            started_ms: 1,
            ended_ms: None,
            from_job: false,
        },
        status,
        steps,
        waiting,
    };
    RunView::new(report, own)
}

/// A run of [`branching`] that waits for `accept`.
fn waiting_view(status: DisplayStatus, own: bool) -> RunView {
    let steps = vec![
        attempt("build", 1, WorkflowStepStatus::Finished, Some("done")),
        attempt("test", 1, WorkflowStepStatus::Finished, Some("confirmed")),
        attempt("accept", 1, WorkflowStepStatus::Waiting, None),
    ];
    view(&branching().to_string(), status, steps, own)
}

/// Shows `run` with `step` selected.
pub(crate) fn show(app: &mut App, run: RunView, step: &str) {
    let head = &run.report;
    app.workflow_pane.runs = vec![RunHead {
        id: head.run.id.clone(),
        name: head.run.name.clone(),
        working_dir: head.run.working_dir.clone(),
        status: head.status,
        started_ms: 1,
    }];
    app.workflow_pane.selected_run = Some(head.run.id.clone());
    app.workflow_pane.select_step(Some(step.to_string()));
    app.workflow_pane.run = Some(run);
}

/// The pane alone, `size` large, over an app that `setup` prepared.
pub(crate) fn pane(size: egui::Vec2, setup: impl FnOnce(&mut App)) -> Harness<'static, App> {
    pane_at(0.25, size, setup)
}

/// [`pane`], in which a frame takes `frame_time` seconds. With the time of
/// [`pane`], two clicks are never a double click.
fn pane_at(
    frame_time: f32,
    size: egui::Vec2,
    setup: impl FnOnce(&mut App),
) -> Harness<'static, App> {
    let mut app = support::make_app();
    app.workflow_pane.shown = true;
    setup(&mut app);
    let palette = palette();
    let mut harness = Harness::builder()
        .with_step_dt(frame_time)
        .with_size(size)
        .with_context_setup(|ctx| {
            codemason_gui::fonts::install(ctx, craft_ui::fonts::SystemFonts::Off);
        })
        .build_ui_state(
            move |ui, app: &mut App| {
                // As the shell does.
                follow_pointer(ui.ctx());
                workflow_ui(ui, app, &palette);
            },
            app,
        );
    harness.run_steps(3);
    harness
}

fn palette() -> codemason_gui::palette::Palette {
    codemason_gui::palette::Palette::from_tokens(
        &codemason_app_core::theme_tokens::ThemeCatalog::builtin()
            .get("document-light")
            .expect("built-in"),
    )
}

pub(crate) const WIDE: egui::Vec2 = egui::vec2(900.0, 900.0);

/// Every text painted in the last frame, with the rect it covers.
pub(crate) fn painted(harness: &Harness<'_, App>) -> Vec<(String, egui::Rect)> {
    fn collect(shape: &egui::Shape, into: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::Shape::Text(text) => into.push((
                text.galley.text().to_string(),
                text.galley.rect.translate(text.pos.to_vec2()),
            )),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, into)),
            _ => {}
        }
    }
    let mut texts = Vec::new();
    for clipped in &harness.output().shapes {
        collect(&clipped.shape, &mut texts);
    }
    texts
}

/// The cards of the graph, by step, where they are on screen.
fn cards(harness: &Harness<'_, App>) -> Vec<(String, egui::Rect)> {
    let run = harness.state().workflow_pane.run.as_ref().expect("a run");
    run.steps
        .iter()
        .map(|step| {
            let name = format!(
                "{}, {}, {}",
                step.id,
                step.kind.unwrap_or("step"),
                step.state.as_str()
            );
            let card = harness.get_by_role_and_label(Role::Button, &name);
            (step.id.clone(), card.rect())
        })
        .collect()
}

#[test]
fn clicking_a_card_selects_the_step() {
    let mut harness = pane(WIDE, |app| {
        show(app, waiting_view(DisplayStatus::Waiting, true), "accept");
    });
    harness
        .get_by_role_and_label(Role::Button, "test, check, confirmed")
        .click();
    harness.run_steps(3);
    let selected = harness.state().workflow_pane.selected_step();
    assert_eq!(selected, Some("test"));
    let row = harness.get_by_role_and_label(Role::ListBoxOption, "test, check, confirmed");
    assert_eq!(row.accesskit_node().is_selected(), Some(true));
}

#[test]
fn view_only_run_names_its_folder() {
    let harness = pane(WIDE, |app| {
        show(
            app,
            waiting_view(DisplayStatus::Interrupted, false),
            "accept",
        );
    });
    for action in [APPROVE, REJECT, CANCEL_RUN, RESUME] {
        assert!(harness.query_by_label(action).is_none(), "{action}");
    }
    harness.get_by_label_contains("/project");
    harness.get_by_label("Is accept fine?");
}

#[test]
fn only_possible_actions_are_offered() {
    let offered = |status, step: &str| {
        let harness = pane(WIDE, |app| show(app, waiting_view(status, true), step));
        [APPROVE, REJECT, CANCEL_RUN, RESUME, DECISION_NEEDS_RESUME]
            .map(|label| harness.query_by_label(label).is_some())
    };
    let waiting = DisplayStatus::Waiting;
    assert_eq!(offered(waiting, "accept"), [true, true, true, false, false]);
    assert_eq!(
        offered(waiting, "build"),
        [false, false, true, false, false]
    );
    let interrupted = DisplayStatus::Interrupted;
    assert_eq!(offered(interrupted, "accept"), [true; 5]);
    let ended = DisplayStatus::Failed;
    assert_eq!(offered(ended, "accept"), [false; 5]);
}

#[test]
fn buttons_are_disabled_while_an_action_runs() {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let _enter = runtime.enter();
    let mut harness = pane(WIDE, |app| {
        show(
            app,
            waiting_view(DisplayStatus::Interrupted, true),
            "accept",
        );
    });
    // Nothing adopts the result here, so the action stays in flight.
    harness
        .state_mut()
        .request_workflow_action(WorkflowPaneAction::Resume);
    harness.run_steps(2);
    for action in [APPROVE, REJECT, CANCEL_RUN, RESUME] {
        let button = harness.get_by_role_and_label(Role::Button, action);
        assert!(button.accesskit_node().is_disabled(), "{action}");
    }
    let show = harness.get_by_role_and_label(Role::Button, SHOW_APPROVAL);
    assert!(!show.accesskit_node().is_disabled(), "it only selects");
}

#[test]
fn narrow_pane_keeps_actions_reachable() {
    let size = egui::vec2(280.0, 760.0);
    let mut harness = pane(size, |app| {
        let mut run = waiting_view(DisplayStatus::Interrupted, true);
        run.report.run.name = "a-workflow-with-quite-a-long-name".to_string();
        run.steps[2].attempts[0].session_id = Some("s".to_string());
        show(app, run, "accept");
    });
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    for action in [
        FIT,
        CANCEL_RUN,
        RESUME,
        SHOW_APPROVAL,
        APPROVE,
        REJECT,
        OPEN_SESSION,
    ] {
        harness
            .get_by_role_and_label(Role::Button, action)
            .scroll_to_me();
        harness.run_steps(10);
        let rect = harness.get_by_role_and_label(Role::Button, action).rect();
        assert!(window.contains_rect(rect), "{action}: {rect}");
    }
    let picker = harness.get_by_role(Role::ComboBox).rect();
    for (text, rect) in painted(&harness) {
        if picker.contains(rect.center()) && text.starts_with("a-workflow") {
            assert!(picker.contains_rect(rect), "{text} leaves the picker");
        }
    }
}

#[test]
fn output_is_plain_text() {
    let text = "# Title\n[click](https://example.com) **bold** ![x](file:///etc/passwd)";
    let harness = pane(WIDE, |app| {
        let mut run = waiting_view(DisplayStatus::Waiting, true);
        run.steps[0].attempts[0].output = Some(text.to_string());
        run.steps[0].attempts[0].reason = Some("*why*".to_string());
        show(app, run, "build");
    });
    harness.get_by_label(text);
    harness.get_by_label("*why*");
    assert_eq!(harness.query_all_by_role(Role::Link).count(), 0);
    assert_eq!(harness.query_all_by_role(Role::Image).count(), 0);
}

#[test]
fn long_output_scrolls_in_its_own_area() {
    let harness = pane(WIDE, |app| {
        let mut run = waiting_view(DisplayStatus::Waiting, true);
        run.steps[0].attempts[0].output = Some("line\n".repeat(20_000));
        run.steps[0].attempts[0].session_id = Some("s".to_string());
        show(app, run, "build");
    });
    harness.get_by_label_contains("first 32 KB");
    let open = harness.get_by_role_and_label(Role::Button, OPEN_SESSION);
    assert!(open.rect().bottom() < WIDE.y, "{}", open.rect());
}

#[test]
fn earlier_attempts_open_and_close() {
    let mut harness = pane(WIDE, |app| {
        let mut first = attempt("build", 1, WorkflowStepStatus::Finished, Some("failed"));
        first.reason = Some("the first reason".to_string());
        let mut second = attempt("build", 2, WorkflowStepStatus::Running, None);
        second.reason = Some("the second reason".to_string());
        let source = branching().to_string();
        let run = view(&source, DisplayStatus::Running, vec![first, second], true);
        show(app, run, "build");
    });
    harness.get_by_label("the second reason");
    assert!(harness.query_by_label("the first reason").is_none());
    harness.get_by_label("Attempt 1: failed").click();
    harness.run_steps(3);
    harness.get_by_label("the first reason");
    harness.get_by_label("Attempt 1: failed").click();
    harness.run_steps(3);
    assert!(harness.query_by_label("the first reason").is_none());
}

#[test]
fn empty_and_error_states() {
    let harness = pane(WIDE, |_| {});
    harness.get_by_label(NO_ACTIVE_WORKFLOW);

    let harness = pane(WIDE, |app| {
        let steps = vec![attempt("build", 1, WorkflowStepStatus::Running, None)];
        let run = view("{ broken", DisplayStatus::Running, steps, true);
        show(app, run, "build");
    });
    harness.get_by_label_contains("invalid workflow file");
    harness.get_by_role_and_label(Role::ListBoxOption, "build, step, running");
    assert!(harness.query_by_label(FIT).is_none(), "there is no graph");

    // Both errors at once, beside the last state.
    let harness = pane(WIDE, |app| {
        show(app, waiting_view(DisplayStatus::Waiting, true), "accept");
        app.workflow_pane.error = Some("the disk is gone".to_string());
        app.workflow_pane.action_error = Some("already decided".to_string());
    });
    let alerts: Vec<String> = harness
        .query_all_by_role(Role::Alert)
        .filter_map(|alert| alert.accesskit_node().label())
        .collect();
    let [read, action] = &alerts[..] else {
        panic!("two alerts, not {alerts:?}");
    };
    assert!(read.contains(STALE) && read.contains("the disk is gone"));
    assert!(action.contains("already decided"), "{action}");
    harness.get_by_role_and_label(Role::Button, APPROVE);

    // Only the list of runs is out of date.
    let harness = pane(WIDE, |app| {
        show(app, waiting_view(DisplayStatus::Waiting, true), "accept");
        app.workflow_pane.list_error = Some("a damaged run".to_string());
    });
    let alert = harness.get_by_role(Role::Alert);
    let text = alert.accesskit_node().label().unwrap_or_default();
    assert!(text.contains(LIST_STALE) && text.contains("a damaged run"));
    assert!(!text.contains(STALE), "{text}");
}

#[test]
fn waiting_approvals_are_announced_above_the_list() {
    let harness = pane(WIDE, |app| {
        show(app, waiting_view(DisplayStatus::Waiting, true), "build");
    });
    harness.get_by_label("1 approval waits for you");
}

/// A pane so low that the decision starts below its edge.
const LOW: egui::Vec2 = egui::vec2(900.0, 420.0);

/// Presses [`SHOW_APPROVAL`] with the pointer, scrolled into view.
fn press_show(harness: &mut Harness<'_, App>) {
    let show = |harness: &Harness<'_, App>| {
        let button = harness.get_by_role_and_label(Role::Button, SHOW_APPROVAL);
        button.rect().center()
    };
    harness
        .get_by_role_and_label(Role::Button, SHOW_APPROVAL)
        .scroll_to_me();
    harness.run_steps(30);
    let at = show(harness);
    click_at(harness, at);
    harness.run_steps(30);
}

/// Presses and releases the pointer at `at`, in a frame each.
fn click_at(harness: &mut Harness<'_, App>, at: egui::Pos2) {
    harness.event(egui::Event::PointerMoved(at));
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();
    }
}

/// Where the text or button `label` is.
fn place(harness: &Harness<'_, App>, label: &str) -> egui::Rect {
    harness.get_by_label(label).rect()
}

#[test]
fn show_goes_to_the_waiting_step() {
    let mut harness = pane(LOW, |app| {
        show(app, waiting_view(DisplayStatus::Waiting, true), "build");
    });
    press_show(&mut harness);
    let selected = harness.state().workflow_pane.selected_step();
    assert_eq!(selected, Some("accept"));
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, LOW);
    let question = place(&harness, "Is accept fine?");
    assert!(window.contains_rect(question), "{question}");
}

#[test]
fn show_brings_the_decision_into_view() {
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, LOW);
    // From another step, and with the step selected already.
    for selected in ["build", "accept"] {
        let mut harness = pane(LOW, |app| {
            show(app, waiting_view(DisplayStatus::Waiting, true), selected);
        });
        if selected == "accept" {
            let approve = place(&harness, APPROVE);
            assert!(!window.contains_rect(approve), "in view at first");
        }
        press_show(&mut harness);
        let approve = place(&harness, APPROVE);
        assert!(window.contains_rect(approve), "{selected}: {approve}");

        // Someone scrolls away; a refresh leaves that alone.
        harness.event(egui::Event::PointerMoved(window.center()));
        harness.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, 2000.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(60);
        let away = place(&harness, APPROVE);
        assert!(!window.contains_rect(away), "{selected}: {away}");
        let run = waiting_view(DisplayStatus::Waiting, true);
        harness.state_mut().workflow_pane.run = Some(run);
        harness.run_steps(30);
        assert_eq!(place(&harness, APPROVE), away, "{selected}");
    }
}

#[test]
fn show_scrolls_to_no_step_that_is_selected_later() {
    let mut harness = pane(LOW, |app| {
        show(app, waiting_view(DisplayStatus::Waiting, true), "build");
    });
    let at = harness
        .get_by_role_and_label(Role::Button, SHOW_APPROVAL)
        .rect()
        .center();
    assert!(at.y < LOW.y, "{at}");
    let is_unmoved = |harness: &Harness<'_, App>, when: &str| {
        let show = harness.get_by_role_and_label(Role::Button, SHOW_APPROVAL);
        assert_eq!(show.rect().center(), at, "it scrolls {when}");
    };
    click_at(&mut harness, at);
    // Another step is selected before the details are drawn, then this one.
    for step in ["build", "accept"] {
        let pane = &mut harness.state_mut().workflow_pane;
        pane.select_step(Some(step.to_string()));
        harness.run_steps(30);
        is_unmoved(&harness, step);
    }

    // Another run is shown before the details are drawn.
    click_at(&mut harness, at);
    let mut other = waiting_view(DisplayStatus::Waiting, true);
    other.report.run.id = "other".to_string();
    show(harness.state_mut(), other, "accept");
    harness.run_steps(30);
    is_unmoved(&harness, "in another run");
}

#[test]
fn show_scrolls_also_when_the_pass_of_the_press_is_discarded() {
    let mut harness = pane(LOW, |app| {
        show(app, waiting_view(DisplayStatus::Waiting, true), "build");
    });
    harness.ctx.on_end_pass(
        "discard",
        std::sync::Arc::new(|ui: &mut egui::Ui| {
            if ui.ctx().current_pass_index() == 0 {
                ui.ctx().request_discard("a test");
            }
        }),
    );
    press_show(&mut harness);
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, LOW);
    let approve = place(&harness, APPROVE);
    assert!(window.contains_rect(approve), "{approve}");
}

#[test]
fn show_starts_a_long_question_at_its_top() {
    let size = egui::vec2(900.0, 300.0);
    let mut harness = pane(size, |app| {
        let mut run = waiting_view(DisplayStatus::Waiting, true);
        run.report.waiting[0].message = "Is this line fine?\n".repeat(40);
        show(app, run, "build");
    });
    press_show(&mut harness);
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    let heading = place(&harness, "Question");
    assert!(window.contains_rect(heading), "{heading}");
    let name = place(&harness, "accept");
    assert!(window.contains_rect(name), "{name}");
    let approve = place(&harness, APPROVE);
    assert!(!window.contains_rect(approve), "all of it fits: {approve}");
}

#[test]
fn a_double_click_on_show_decides_nothing() {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let _enter = runtime.enter();
    // So narrow that Show is at the left edge, as Approve is, and so high that
    // Show is at the lower edge, where the scroll brings Approve.
    let (mut harness, at) = (340..700)
        .step_by(20)
        .find_map(|height| {
            let mut harness = pane_at(1.0 / 60.0, egui::vec2(280.0, height as f32), |app| {
                show(app, waiting_view(DisplayStatus::Waiting, true), "build");
            });
            harness.ctx.all_styles_mut(|style| {
                style.scroll_animation = egui::style::ScrollAnimation::none();
            });
            let show = harness.get_by_role_and_label(Role::Button, SHOW_APPROVAL);
            // Near its edge, so that the pointer soon leaves it.
            let at = show.rect().center_top() + egui::vec2(0.0, 2.0);
            click_at(&mut harness, at);
            harness.run_steps(3);
            let approve = harness.query_by_label(APPROVE)?.rect();
            approve.shrink(1.0).contains(at).then_some((harness, at))
        })
        .expect("a height at which Approve comes under the pointer");
    assert!(!harness.state().workflow_action_running());

    // The second and the third click of the same gesture. The pointer leaves the
    // place of Show in between, so that only the count of the clicks is against them.
    for click in ["second", "third"] {
        harness.event(egui::Event::PointerMoved(at - egui::vec2(0.0, 4.0)));
        harness.step();
        click_at(&mut harness, at);
        assert!(
            !harness.state().workflow_action_running(),
            "the {click} click decides"
        );
    }

    // A click of its own decides.
    harness.run_steps(60);
    harness.event(egui::Event::PointerMoved(egui::Pos2::ZERO));
    harness.step();
    click_at(&mut harness, at);
    assert!(harness.state().workflow_action_running());
}

#[test]
fn show_is_there_for_a_run_of_another_folder() {
    let mut harness = pane(LOW, |app| {
        show(app, waiting_view(DisplayStatus::Waiting, false), "build");
    });
    harness.get_by_label("1 approval waits for a decision");
    press_show(&mut harness);
    let selected = harness.state().workflow_pane.selected_step();
    assert_eq!(selected, Some("accept"));
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, LOW);
    let question = place(&harness, "Is accept fine?");
    assert!(window.contains_rect(question), "{question}");
}

#[test]
fn show_is_gone_when_nothing_waits() {
    let shown = |status, exit| {
        let harness = pane(WIDE, |app| {
            let steps = vec![attempt("accept", 1, status, exit)];
            let source = branching().to_string();
            show(
                app,
                view(&source, DisplayStatus::Running, steps, true),
                "accept",
            );
        });
        let button = harness.query_by_role_and_label(Role::Button, SHOW_APPROVAL);
        button.is_some()
    };
    assert!(shown(WorkflowStepStatus::Waiting, None));
    assert!(!shown(WorkflowStepStatus::Finished, Some("approved")));
}

#[test]
fn a_refresh_keeps_the_view_and_fit_restores_it() {
    let mut harness = pane(WIDE, |app| {
        show(app, waiting_view(DisplayStatus::Waiting, true), "accept");
    });
    let fitted = cards(&harness);
    // Drag the empty space under the first card.
    let from = fitted[0].1.center_top() - egui::vec2(0.0, 12.0);
    harness.drag_at(from);
    harness.step();
    harness.hover_at(from + egui::vec2(60.0, 25.0));
    harness.step();
    harness.drop_at(from + egui::vec2(60.0, 25.0));
    harness.run_steps(3);
    let panned = cards(&harness);
    assert_ne!(fitted, panned);

    let run = waiting_view(DisplayStatus::Waiting, true);
    harness.state_mut().workflow_pane.run = Some(run);
    harness.run_steps(3);
    assert_eq!(cards(&harness), panned, "a refresh moves nothing");

    harness.get_by_label(FIT).click();
    harness.run_steps(3);
    assert_eq!(cards(&harness), fitted);
}

#[test]
fn selecting_a_step_out_of_view_brings_its_card_in() {
    let mut harness = pane(WIDE, |app| {
        show(app, waiting_view(DisplayStatus::Waiting, true), "accept");
    });
    let area = cards(&harness)
        .iter()
        .fold(egui::Rect::NOTHING, |all, (_, card)| all.union(*card));
    let from = area.center_top() - egui::vec2(0.0, 12.0);
    harness.drag_at(from);
    harness.step();
    harness.hover_at(from + egui::vec2(2000.0, 0.0));
    harness.step();
    harness.drop_at(from + egui::vec2(2000.0, 0.0));
    harness.run_steps(3);
    assert!(!area.intersects(cards(&harness)[0].1), "panned away");
    harness
        .get_by_role_and_label(Role::ListBoxOption, "build, agent, done")
        .click();
    harness.run_steps(3);
    let pane = egui::Rect::from_min_size(egui::Pos2::ZERO, WIDE);
    assert!(pane.contains_rect(cards(&harness)[0].1));
}

#[test]
fn a_graph_of_any_size_fits() {
    let mut source = branching();
    source["layout"] = json!({ "build": [-900_000, 5], "test": [900_000, 900_000] });
    let harness = pane(WIDE, |app| {
        let steps = vec![attempt("build", 1, WorkflowStepStatus::Running, None)];
        let run = view(&source.to_string(), DisplayStatus::Running, steps, true);
        assert!(run.graph.is_ok(), "{:?}", run.graph);
        show(app, run, "build");
    });
    let pane = egui::Rect::from_min_size(egui::Pos2::ZERO, WIDE);
    for (step, card) in cards(&harness) {
        assert!(pane.contains_rect(card), "{step}: {card}");
    }
}

#[test]
fn link_labels_overlap_no_card() {
    let harness = pane(WIDE, |app| {
        show(app, waiting_view(DisplayStatus::Waiting, true), "accept");
    });
    let cards = cards(&harness);
    let texts = painted(&harness);
    for label in [
        "done",
        "failed",
        "confirmed",
        "contradicted",
        "contradicted, max 3",
    ] {
        let drawn: Vec<_> = texts
            .iter()
            .filter(|(text, rect)| {
                // A card and a row show a state under the same name.
                text == label && !cards.iter().any(|(_, card)| card.contains_rect(*rect))
            })
            .collect();
        assert!(!drawn.is_empty(), "{label} is not drawn");
        for (_, rect) in drawn {
            for (step, card) in &cards {
                assert!(!card.intersects(*rect), "{label} at {rect} covers {step}");
            }
        }
    }
    assert!(
        cards
            .iter()
            .all(|(_, card)| card.width() <= step_card::SIZE.x + 0.5),
        "Fit does not enlarge a small graph"
    );
}

#[test]
fn a_cut_title_is_whole_in_the_details() {
    let id = "a-step-whose-name-is-far-too-long-for-the-card-that-shows-it";
    let steps = json!({ id: { "type": "approval", "message": "Fine?" } });
    let harness = pane(WIDE, |app| {
        let steps_done = vec![attempt(id, 1, WorkflowStepStatus::Waiting, None)];
        let source = flow(steps, json!([])).to_string();
        show(
            app,
            view(&source, DisplayStatus::Waiting, steps_done, true),
            id,
        );
    });
    harness.get_by_label(id);
}

/// A link as painted: its points, from the card it leaves to the one it enters.
fn solid_links(harness: &Harness<'_, App>) -> Vec<Vec<egui::Pos2>> {
    fn collect(shape: &egui::Shape, into: &mut Vec<Vec<egui::Pos2>>) {
        match shape {
            egui::Shape::CubicBezier(curve) => into.push(curve.flatten(Some(0.1))),
            egui::Shape::Path(path) if !path.closed && path.points.len() > 2 => {
                into.push(path.points.clone());
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, into)),
            _ => {}
        }
    }
    let area = cards(harness)
        .iter()
        .fold(egui::Rect::NOTHING, |all, (_, card)| all.union(*card))
        .expand(1.0);
    let mut links = Vec::new();
    for clipped in &harness.output().shapes {
        collect(&clipped.shape, &mut links);
    }
    // Icons are paths too; a link starts and ends at a card.
    links.retain(|points| area.contains(points[0]) && area.contains(points[points.len() - 1]));
    links
}

/// The steps between which each painted link runs, after checking that it
/// crosses no other card.
fn clear_links(harness: &Harness<'_, App>) -> Vec<(String, String)> {
    let cards = cards(harness);
    let mut ends: Vec<(String, String)> = solid_links(harness)
        .iter()
        .map(|points| {
            let at = |point: egui::Pos2, edge: fn(&egui::Rect) -> f32| {
                let card = cards.iter().find(|(_, card)| {
                    (edge(card) - point.x).abs() < 0.5 && card.y_range().contains(point.y)
                });
                card.unwrap_or_else(|| panic!("no card at {point}: {cards:?}"))
            };
            let (from, start) = at(points[0], egui::Rect::right);
            let (to, end) = at(points[points.len() - 1], egui::Rect::left);
            for (step, card) in &cards {
                let inside = card.shrink(0.5);
                let crosses = points.windows(2).any(|leg| {
                    (0..=200).any(|n| inside.contains(leg[0].lerp(leg[1], n as f32 / 200.0)))
                });
                let own = card == start || card == end;
                assert!(own || !crosses, "{from} -> {to} crosses {step}: {points:?}");
            }
            (from.clone(), to.clone())
        })
        .collect();
    ends.sort();
    ends
}

/// The pane over a run of `source` in which `step` has started.
fn graph_of(source: &Value, step: &str) -> Harness<'static, App> {
    pane(egui::vec2(1500.0, 1500.0), |app| {
        let steps = vec![attempt(step, 1, WorkflowStepStatus::Running, None)];
        let run = view(&source.to_string(), DisplayStatus::Running, steps, true);
        assert!(run.graph.is_ok(), "{:?}", run.graph);
        show(app, run, step);
    })
}

#[test]
fn no_link_crosses_a_card_between_its_ends() {
    // Four steps in a row, each also linked past the ones after it.
    let command = json!({ "type": "command", "run": "true" });
    let row = flow(
        json!({ "a": command, "b": command, "c": command, "d": command }),
        json!([
            { "from": "a", "on": "done", "to": "b" },
            { "from": "a", "on": "failed", "to": "d" },
            { "from": "b", "on": "done", "to": "c" },
            { "from": "b", "on": "failed", "to": "d" },
            { "from": "c", "on": "done", "to": "d" },
        ]),
    );
    // Uneven rows, and a card right above the end of a link.
    let mut uneven = row.clone();
    uneven["layout"] = json!({ "a": [0, 150], "b": [230, 110], "c": [470, 190], "d": [700, 130] });
    let mut stacked = row.clone();
    stacked["layout"] = json!({ "a": [0, 0], "b": [240, 0], "c": [480, -100], "d": [480, 0] });
    // `d` is left of `a`.
    let mut backwards = row.clone();
    backwards["layout"] = json!({ "a": [480, 0], "b": [720, 0], "c": [240, 0], "d": [0, 0] });
    for source in [&row, &uneven, &stacked, &backwards] {
        let links = clear_links(&graph_of(source, "a"));
        let expected = [("a", "b"), ("a", "d"), ("b", "c"), ("b", "d"), ("c", "d")]
            .map(|(from, to)| (from.to_string(), to.to_string()));
        assert_eq!(links, expected, "{}", source["layout"]);
    }
    let links = clear_links(&graph_of(&branching(), "build"));
    assert_eq!(links.len(), 4);
}

#[test]
fn a_link_past_a_card_runs_above_with_its_label() {
    let harness = graph_of(&branching(), "build");
    let cards = cards(&harness);
    let top = cards
        .iter()
        .map(|(_, card)| card.top())
        .fold(f32::MAX, f32::min);
    let links = solid_links(&harness);
    let above: Vec<_> = links
        .iter()
        .filter(|points| points.iter().any(|at| at.y < top))
        .collect();
    let [around] = &above[..] else {
        panic!("one link runs above the cards: {links:?}");
    };
    let label = painted(&harness)
        .into_iter()
        .find(|(text, _)| text == "failed")
        .expect("its label");
    let lane = around.iter().map(|at| at.y).fold(f32::MAX, f32::min);
    assert!(
        (label.1.center().y - lane).abs() < 1.0,
        "{label:?} at {lane}"
    );
}

#[test]
fn a_walled_in_step_keeps_its_link() {
    // `b` touches `a`, so nothing can leave `a` to the right.
    let command = json!({ "type": "command", "run": "true" });
    let mut source = flow(
        json!({ "a": command, "b": command, "c": command }),
        json!([
            { "from": "a", "on": "done", "to": "b" },
            { "from": "a", "on": "failed", "to": "c" },
        ]),
    );
    source["layout"] = json!({ "a": [0, 0], "b": [176, 0], "c": [480, 0] });
    let harness = graph_of(&source, "a");
    assert_eq!(solid_links(&harness).len(), 2);
    let cards = cards(&harness);
    let texts = painted(&harness);
    let label = texts.iter().find(|(text, _)| text == "failed");
    let (_, label) = label.expect("the label");
    assert!(cards.iter().all(|(_, card)| !card.intersects(*label)));
}

/// The id of step `n` of a [`chain`].
fn nth(n: usize) -> String {
    format!("s{n:02}")
}

/// `steps` steps in a row, each leading to the next when done, with these
/// links on top. With `repeat`, the last but two is a check that repeats from
/// the second.
fn chain(steps: usize, more: impl Iterator<Item = (usize, usize)>, repeat: bool) -> Value {
    let check = steps - 3;
    let mut all = serde_json::Map::new();
    for n in 0..steps {
        let step = if repeat && n == check {
            json!({
                "type": "check",
                "run": "true",
                "repeat": { "from": nth(1), "max_attempts": 3 },
            })
        } else {
            json!({ "type": "command", "run": "true" })
        };
        all.insert(nth(n), step);
    }
    let link = |from: usize, on: &str, to: usize| {
        let on = match on {
            "done" if repeat && from == check => "confirmed",
            "failed" if repeat && from == check => "uncertain",
            _ => on,
        };
        json!({ "from": nth(from), "on": on, "to": nth(to) })
    };
    let next = (1..steps).map(|to| link(to - 1, "done", to));
    let more = more.map(|(from, to)| link(from, "failed", to));
    flow(Value::Object(all), next.chain(more).collect())
}

/// The pane over `source`, in a window so large that Fit does not shrink it.
fn whole_graph(source: &Value, columns: usize) -> Harness<'static, App> {
    pane(
        egui::vec2(240.0f32.mul_add(columns as f32, 400.0), 5000.0),
        |app| {
            let steps = vec![attempt(&nth(0), 1, WorkflowStepStatus::Running, None)];
            let run = view(&source.to_string(), DisplayStatus::Running, steps, true);
            assert!(run.graph.is_ok(), "{:?}", run.graph);
            show(app, run, &nth(0));
        },
    )
}

/// Checks the drawing of `source`: each link is there and crosses no card, its
/// label is on it, and near its start when others share its line, no label
/// covers a card or another label, and only links with a common end share a line.
fn assert_readable(source: &Value, columns: usize) {
    let harness = whole_graph(source, columns);
    let mut expected: Vec<(String, String)> = source["links"]
        .as_array()
        .expect("links")
        .iter()
        .map(|link| {
            let id = |key: &str| link[key].as_str().expect("an id").to_string();
            (id("from"), id("to"))
        })
        .collect();
    expected.sort();
    assert_eq!(clear_links(&harness), expected);

    let cards = cards(&harness);
    let mut graph = egui::Rect::NOTHING;
    for (_, card) in &cards {
        graph = graph.union(*card);
    }
    let names = [
        "done",
        "failed",
        "confirmed",
        "uncertain",
        "contradicted, max 3",
    ];
    let labels: Vec<(String, egui::Rect)> = painted(&harness)
        .into_iter()
        .filter(|(text, _)| names.contains(&text.as_str()))
        .collect();
    for (n, (text, label)) in labels.iter().enumerate() {
        for (step, card) in &cards {
            assert!(!card.intersects(*label), "{text} at {label} covers {step}");
        }
        for (other, at) in &labels[..n] {
            assert!(!at.intersects(*label), "{text} and {other} at {label}");
        }
    }

    let links = solid_links(&harness);
    let step_at = |at: egui::Pos2| {
        let card = cards.iter().find(|(_, card)| card.expand(0.5).contains(at));
        card.expect("a card").0.clone()
    };
    for points in &links {
        // A curve has its line to itself, so its label can be anywhere on it. A
        // link around cards has its label where it turns into its lane.
        let turn = (points.len() < 12).then(|| points[4]);
        let named = labels.iter().any(|(_, label)| {
            let near = turn.is_none_or(|turn| label.distance_to_pos(turn) < 240.0);
            near && (points.windows(2))
                .any(|leg| egui::Rect::from_two_pos(leg[0], leg[1]).intersects(*label))
        });
        assert!(named, "{} has no label near it", step_at(points[0]));
    }
    // Curves have no straight legs along an axis.
    let legs: Vec<(usize, egui::Rect)> = (links.iter().enumerate())
        .filter(|(_, points)| points.len() < 12)
        .flat_map(|(link, points)| {
            points
                .windows(2)
                .map(move |leg| (link, egui::Rect::from_two_pos(leg[0], leg[1])))
        })
        .collect();
    for (n, (a, first)) in legs.iter().enumerate() {
        for (b, second) in &legs[..n] {
            let along = |one: egui::Rect, other: egui::Rect| {
                one.width() < 0.01
                    && other.width() < 0.01
                    && (one.left() - other.left()).abs() < 0.4
                    && one.top().max(other.top()) + 1.0 < one.bottom().min(other.bottom())
            };
            let turned = |leg: egui::Rect| {
                egui::Rect::from_min_max(
                    leg.min.to_vec2().yx().to_pos2(),
                    leg.max.to_vec2().yx().to_pos2(),
                )
            };
            if a == b || !(along(*first, *second) || along(turned(*first), turned(*second))) {
                continue;
            }
            let ends = |link: usize| {
                let points = &links[link];
                (step_at(points[0]), step_at(points[points.len() - 1]))
            };
            let (a, b) = (ends(*a), ends(*b));
            assert!(a.0 == b.0 || a.1 == b.1, "{a:?} and {b:?} share {first}");
        }
    }
}

#[test]
fn any_number_of_links_into_one_step_stays_readable() {
    for steps in [9, 14, 40] {
        for repeat in [false, true] {
            let last = steps - 1;
            let source = chain(steps, (0..last).map(|from| (from, last)), repeat);
            assert_readable(&source, steps);
        }
    }
}

#[test]
fn any_number_of_links_out_of_one_step_stays_readable() {
    for steps in [9, 14, 40] {
        for repeat in [false, true] {
            let source = chain(steps, (1..steps).map(|to| (0, to)), repeat);
            assert_readable(&source, steps);
        }
    }
}

#[test]
fn links_past_each_other_stay_readable() {
    // Every step to every later one.
    let all = (0..12).flat_map(|from| (from + 1..12).map(move |to| (from, to)));
    assert_readable(&chain(12, all, true), 12);
}

#[test]
fn links_between_rows_stay_readable() {
    // Four rows of five steps from `s00`. Each step but the last of a row fails
    // to one last step, and `s00` leads to each.
    let mut steps = serde_json::Map::new();
    let mut links = Vec::new();
    let command = json!({ "type": "command", "run": "true" });
    steps.insert(nth(0), command.clone());
    steps.insert(nth(99), command.clone());
    for row in 0..4 {
        for column in 1..=5 {
            let n = row * 5 + column;
            let step = if column == 4 {
                // Each row repeats from its start.
                json!({
                    "type": "check",
                    "run": "true",
                    "repeat": { "from": nth(row * 5 + 1), "max_attempts": 3 },
                })
            } else {
                command.clone()
            };
            steps.insert(nth(n), step);
            let from = if column == 1 { 0 } else { n - 1 };
            let on = if column == 5 { "confirmed" } else { "done" };
            links.push(json!({ "from": nth(from), "on": on, "to": nth(n) }));
            let on = if column == 4 { "uncertain" } else { "failed" };
            links.push(json!({ "from": nth(n), "on": on, "to": nth(99) }));
            if column > 1 {
                links.push(json!({ "from": nth(0), "on": "failed", "to": nth(n) }));
            }
        }
    }
    let source = flow(Value::Object(steps), links.into());
    assert_readable(&source, 7);
}

/// The dashed links as painted, as the rects of their dashes.
fn dashes(harness: &Harness<'_, App>) -> Vec<egui::Rect> {
    fn collect(shape: &egui::Shape, into: &mut Vec<egui::Rect>) {
        match shape {
            egui::Shape::LineSegment { points, .. } => {
                into.push(egui::Rect::from_two_pos(points[0], points[1]));
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, into)),
            _ => {}
        }
    }
    let mut all = Vec::new();
    for clipped in &harness.output().shapes {
        collect(&clipped.shape, &mut all);
    }
    all
}

#[test]
fn a_repeat_link_between_rows_crosses_no_card() {
    // `s00` leads to four rows of three; the check that ends the first row
    // comes from every row, and repeats from the start of the third.
    let command = json!({ "type": "command", "run": "true" });
    let mut steps = serde_json::Map::new();
    let mut links = Vec::new();
    steps.insert(nth(0), command.clone());
    for row in 0..4 {
        for column in 1..=2 {
            let n = row * 2 + column;
            steps.insert(nth(n), command.clone());
            let from = if column == 1 { 0 } else { n - 1 };
            links.push(json!({ "from": nth(from), "on": "done", "to": nth(n) }));
        }
        let check = json!({
            "type": "check",
            "run": "true",
            "repeat": { "from": nth(5), "max_attempts": 3 },
        });
        steps.insert(nth(20 + row), check);
        links.push(json!({ "from": nth(6), "on": "done", "to": nth(20 + row) }));
    }
    let harness = whole_graph(&flow(Value::Object(steps), links.into()), 4);
    let cards = cards(&harness);
    let all = cards
        .iter()
        .fold(egui::Rect::NOTHING, |all, (_, card)| all.union(*card));
    let dashes: Vec<_> = dashes(&harness)
        .into_iter()
        .filter(|dash| all.expand(200.0).contains_rect(*dash))
        .collect();
    assert!(dashes.len() > 40, "{}", dashes.len());
    for dash in dashes {
        for (step, card) in &cards {
            assert!(!card.shrink(1.0).intersects(dash), "{dash} crosses {step}");
        }
    }
}

#[test]
fn no_line_is_painted_over_a_label() {
    fn order(shape: &egui::Shape, into: &mut Vec<&'static str>) {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == "failed" => into.push("label"),
            egui::Shape::Path(path) if !path.closed && path.points.len() == 10 => {
                into.push("line");
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| order(shape, into)),
            _ => {}
        }
    }
    let harness = whole_graph(&chain(9, (1..9).map(|to| (0, to)), false), 9);
    let mut painted = Vec::new();
    for clipped in &harness.output().shapes {
        order(&clipped.shape, &mut painted);
    }
    let last_line = painted.iter().rposition(|what| *what == "line");
    let first_label = painted.iter().position(|what| *what == "label");
    assert!(
        last_line.expect("lines") < first_label.expect("labels"),
        "{painted:?}"
    );
}

#[test]
fn many_links_between_two_columns_stay_readable() {
    // `s00` leads to 40 steps in one column, and each of them to `s99`.
    let steps: serde_json::Map<String, Value> = (0..=40)
        .chain([99])
        .map(|n| (nth(n), json!({ "type": "command", "run": "true" })))
        .collect();
    let links = (1..=40).flat_map(|n| {
        [
            json!({ "from": nth(0), "on": "failed", "to": nth(n) }),
            json!({ "from": nth(n), "on": "failed", "to": nth(99) }),
        ]
    });
    assert_readable(&flow(Value::Object(steps), links.collect()), 3);
}
