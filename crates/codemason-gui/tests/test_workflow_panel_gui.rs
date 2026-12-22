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
use codemason_gui::dock::PaneId;
use codemason_gui::keys::default_keymap;
use codemason_gui::material::step_card;
use codemason_gui::panels::workflow::{
    APPROVE, CANCEL_RUN, DECISION_NEEDS_RESUME, FIT, NO_RUNS, NOTE_LABEL, OPEN_SESSION, REJECT,
    RESUME, STALE, STEPS_LABEL, workflow_ui,
};
use codemason_storage::{
    NewWorkflowRun, WorkflowRunRow, WorkflowRunStatus, WorkflowStepRow, WorkflowStepStatus,
};
use craft_keymap::Platform;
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
/// both approvals waiting.
fn store_run(app: &App, id: &str, folder: &Path) {
    let run = NewWorkflowRun {
        id: id.to_string(),
        name: "flow".to_string(),
        source: two_approvals().to_string(),
        inputs_json: "{}".to_string(),
        working_dir: folder.display().to_string(),
        run_session_id: format!("session-{id}"),
        starter_session_id: None,
    };
    let storage = &app.storage;
    // A heartbeat of the future keeps the run live during the test.
    storage
        .insert_workflow_run(&run, OWNER, i64::MAX / 2)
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

/// A window whose Workflow pane shows the run `run-a`; `run-b` is stored too.
fn rig() -> Rig {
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
        store_run(&app, "run-a", &folder);
        store_run(&app, "run-b", &folder);
        app.open_workflow_pane(Some("run-a".to_string()));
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
    fn tab_to(&mut self, role: Role, label: &str) {
        for _ in 0..150 {
            let reached = self
                .harness
                .query_by_role_and_label(role, label)
                .is_some_and(|node| node.is_focused());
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

    fn selected(&self) -> Option<&str> {
        self.app().workflow_pane.selected_step.as_deref()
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
    rig.harness.state_mut().app_mut().session.input = "a draft".to_string();
    rig.tab_to(Role::ListBox, STEPS_LABEL);
    rig.press(Key::Enter);
    rig.press(Key::Space);
    let app = rig.app();
    assert_eq!(app.session.input, "a draft");
    assert!(
        app.session.messages.is_empty(),
        "{:?}",
        app.session.messages
    );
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
fn cancel_asks_first() {
    let mut rig = rig();
    rig.click(CANCEL_RUN);
    rig.harness.get_by_label(CONFIRM_CANCEL_RUN);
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
    rig.harness
        .get_by_role_and_label(Role::ListBoxOption, "build, agent, done")
        .click();
    rig.harness.run_steps(3);
    assert_eq!(rig.selected(), Some("build"));
    rig.click(OPEN_SESSION);
    let app = rig.app();
    assert_eq!(app.workflow_pane.action_error, None);
    assert_eq!(app.session.session_id.as_deref(), Some("run-a-build"));
    assert!(rig.app().workflow_pane.shown, "the pane stays");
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
    rig.harness.state_mut().app_mut().diff_pane.shown = true;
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
fn closing_the_pane_clears_its_flag() {
    let mut app = support::make_app();
    app.workflow_pane.shown = true;
    assert!(codemason_gui::dock::pane_wanted(&app, PaneId::Workflow));
    assert!(codemason_gui::dock::close_in_app(&mut app, PaneId::Workflow).is_none());
    assert!(!app.workflow_pane.shown);
    assert!(!codemason_gui::dock::pane_wanted(&app, PaneId::Workflow));
}

// ------------------------------------------------------------ the pane alone

/// An attempt of `step`, finished when it has an `exit`.
fn attempt(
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
fn view(source: &str, status: DisplayStatus, steps: Vec<WorkflowStepRow>, own: bool) -> RunView {
    let waiting = steps
        .iter()
        .filter(|step| step.status == WorkflowStepStatus::Waiting)
        .map(|step| WaitingApproval {
            step: step.step.clone(),
            message: format!("Is {} fine?", step.step),
        })
        .collect();
    let report = RunReport {
        run: WorkflowRunRow {
            id: "run".to_string(),
            name: "flow".to_string(),
            source: source.to_string(),
            inputs_json: "{}".to_string(),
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
fn show(app: &mut App, run: RunView, step: &str) {
    let head = &run.report;
    app.workflow_pane.runs = vec![RunHead {
        id: head.run.id.clone(),
        name: head.run.name.clone(),
        working_dir: head.run.working_dir.clone(),
        status: head.status,
        started_ms: 1,
    }];
    app.workflow_pane.selected_run = Some(head.run.id.clone());
    app.workflow_pane.selected_step = Some(step.to_string());
    app.workflow_pane.run = Some(run);
}

/// The pane alone, `size` large, over an app that `setup` prepared.
fn pane(size: egui::Vec2, setup: impl FnOnce(&mut App)) -> Harness<'static, App> {
    let mut app = support::make_app();
    app.workflow_pane.shown = true;
    setup(&mut app);
    let palette = palette();
    let mut harness = Harness::builder()
        .with_size(size)
        .with_context_setup(|ctx| {
            codemason_gui::fonts::install(ctx, craft_ui::fonts::SystemFonts::Off);
        })
        .build_ui_state(move |ui, app: &mut App| workflow_ui(ui, app, &palette), app);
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

const WIDE: egui::Vec2 = egui::vec2(900.0, 900.0);

/// Every text painted in the last frame, with the rect it covers.
fn painted(harness: &Harness<'_, App>) -> Vec<(String, egui::Rect)> {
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
    let selected = harness.state().workflow_pane.selected_step.as_deref();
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
    for action in [FIT, CANCEL_RUN, RESUME, APPROVE, REJECT, OPEN_SESSION] {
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
    harness.get_by_label(NO_RUNS);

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
}

#[test]
fn waiting_approvals_are_announced_above_the_list() {
    let harness = pane(WIDE, |app| {
        show(app, waiting_view(DisplayStatus::Waiting, true), "build");
    });
    harness.get_by_label("1 approval waits for you");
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
