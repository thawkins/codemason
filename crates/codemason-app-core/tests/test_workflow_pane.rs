//! The state behind the workflow pane: what a view holds, and when the pane
//! reads.
//!
//! Views are built from made-up reports. The reads go through the app and its
//! real storage; `read_at` is moved back where the time between reads matters.
#![allow(unsafe_code)]
#![cfg(test)]
// The env lock is held across the async test bodies on purpose.
#![allow(clippy::await_holding_lock)]
// The fixture owns the lock guard, so its futures stay on the test thread.
#![allow(clippy::future_not_send)]

use std::path::Path;
use std::time::{Duration, Instant};

use codemason_agent::event::Event;
use codemason_agent::workflow::{DisplayStatus, RunReport};
use codemason_app_core::app::{App, HOUSEKEEPING_INTERVAL};
use codemason_app_core::workflow_pane::{
    RunView, StepState, StepView, WorkflowPaneAction, shown_text,
};
use codemason_storage::{
    DecideOutcome, NewWorkflowRun, RunOwner, WorkflowRunRow, WorkflowRunStatus, WorkflowStepRow,
    WorkflowStepStatus,
};
use codemason_types::{JobSource, RunTrigger, ScheduledRun};
use codemason_workflow::Exit;
use serde_json::{Value, json};

#[path = "workflow_support/mod.rs"]
mod workflow_support;

use workflow_support::slash_support::all_messages;
use workflow_support::{ASKS, Fixture, SESSION, approvals, flow};

/// The time between two reads of a shown pane.
const REFRESH: Duration = Duration::from_secs(3);

/// A report of a run of `source` with these attempts.
fn report(source: &str, status: DisplayStatus, steps: Vec<WorkflowStepRow>) -> RunReport {
    RunReport {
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
        waiting: Vec::new(),
    }
}

/// An attempt of `step`, finished when it has an `exit`.
fn attempt(
    step: &str,
    attempt: u32,
    status: WorkflowStepStatus,
    exit: Option<Exit>,
) -> WorkflowStepRow {
    WorkflowStepRow {
        run_id: "run".to_string(),
        step: step.to_string(),
        attempt,
        status,
        exit: exit.map(|exit| exit.as_str().to_string()),
        output: None,
        reason: None,
        session_id: None,
        finish_order: None,
        started_ms: 1,
        ended_ms: None,
    }
}

/// `z-build`, then the check `test` that repeats from it, then `accept`.
fn repeating() -> Value {
    flow(
        json!({
            "z-build": { "type": "agent", "role": "builder", "prompt": "Build" },
            "test": {
                "type": "check",
                "run": "true",
                "repeat": { "from": "z-build", "max_attempts": 3 },
            },
            "accept": { "type": "approval", "message": "Fine?" },
        }),
        json!([
            { "from": "z-build", "on": "done", "to": "test" },
            { "from": "test", "on": "confirmed", "to": "accept" },
        ]),
    )
}

fn ids(steps: &[StepView]) -> Vec<&str> {
    steps.iter().map(|step| step.id.as_str()).collect()
}

/// The state of `step` in the shown run.
fn shown_state(app: &App, step: &str) -> Option<StepState> {
    let run = app.workflow_pane.run.as_ref()?;
    run.steps.iter().find(|s| s.id == step).map(|s| s.state)
}

/// The id of the shown run.
fn shown_run(app: &App) -> Option<&str> {
    let run = app.workflow_pane.run.as_ref()?;
    Some(run.report.run.id.as_str())
}

/// Makes the last read look as old as the time between two reads.
fn let_refresh_time_pass(app: &mut App) {
    app.workflow_pane.read_at = Some(Instant::now().checked_sub(REFRESH).expect("clock"));
}

/// The event of a change to a run.
fn run_updated() -> Event {
    Event::WorkflowRunUpdated {
        session_id: "starter".to_string(),
        run_id: "run".to_string(),
        run_session_id: "run-session".to_string(),
        workflow: "flow".to_string(),
        step_id: None,
        step_session_id: None,
        item: None,
        status: "running".to_string(),
        message: None,
    }
}

impl Fixture {
    /// Stores a run of `workflow` in `folder` that a live process owns, as
    /// another process would. Runs with a later `started` are newer.
    fn store_run(&self, id: &str, folder: &Path, workflow: &Value, started: i64) {
        let run = NewWorkflowRun {
            id: id.to_string(),
            name: "flow".to_string(),
            source: workflow.to_string(),
            inputs_json: "{}".to_string(),
            blueprints_json: None,
            working_dir: folder.display().to_string(),
            run_session_id: format!("session-{id}"),
            starter_session_id: None,
        };
        // A heartbeat of the future keeps the run live during the test.
        let storage = &self.app.storage;
        storage
            .insert_workflow_run(&run, "other", i64::MAX / 2 + started)
            .expect("run");
    }

    /// Records that the owner of `run` started `step`.
    fn start_step(&self, run: &str, step: &str, status: WorkflowStepStatus) {
        let storage = &self.app.storage;
        let started = storage.start_workflow_step(run, "other", step, status, false, 1);
        assert_eq!(started.expect("step"), Some(1));
    }

    /// The folder of the focused session, spelled as the app stores it.
    fn folder(&self) -> std::path::PathBuf {
        self.app.cwd_path.clone()
    }
}

#[test]
fn view_shows_every_step_in_order() {
    let steps = vec![
        attempt(
            "z-build",
            1,
            WorkflowStepStatus::Finished,
            Some(Exit::Failed),
        ),
        attempt("z-build", 2, WorkflowStepStatus::Finished, Some(Exit::Done)),
        attempt("test", 1, WorkflowStepStatus::Running, None),
    ];
    let source = repeating().to_string();
    let view = RunView::new(report(&source, DisplayStatus::Running, steps), true);

    assert!(view.own_folder);
    assert_eq!(ids(&view.steps), ["z-build", "test", "accept"]);
    let kinds: Vec<_> = view.steps.iter().map(|step| step.kind).collect();
    assert_eq!(kinds, [Some("agent"), Some("check"), Some("approval")]);
    let states: Vec<_> = view.steps.iter().map(|step| step.state).collect();
    assert_eq!(
        states,
        [
            StepState::Finished(Exit::Done),
            StepState::Running,
            StepState::NotStarted
        ]
    );
    let names: Vec<_> = states.iter().map(|state| state.as_str()).collect();
    assert_eq!(names, ["done", "running", "not started"]);
    let attempts: Vec<_> = view.steps[0].attempts.iter().map(|a| a.attempt).collect();
    assert_eq!(attempts, [1, 2], "oldest first");
    assert_eq!(view.steps[2].attempts.len(), 0);
}

#[test]
fn interrupted_run_has_no_running_step() {
    let steps = || {
        vec![
            attempt("z-build", 1, WorkflowStepStatus::Running, None),
            attempt("accept", 1, WorkflowStepStatus::Waiting, None),
        ]
    };
    let source = repeating().to_string();
    let state = |status, step: usize| {
        RunView::new(report(&source, status, steps()), true).steps[step].state
    };
    assert_eq!(state(DisplayStatus::Running, 0), StepState::Running);
    assert_eq!(state(DisplayStatus::Interrupted, 0), StepState::Interrupted);
    // It can still be decided.
    assert_eq!(state(DisplayStatus::Interrupted, 2), StepState::Waiting);
}

#[test]
fn links_carry_exits_and_the_repeat_limit() {
    let source = repeating().to_string();
    let view = RunView::new(report(&source, DisplayStatus::Running, vec![]), true);
    let graph = view.graph.expect("a graph");
    let links: Vec<_> = graph
        .links
        .iter()
        .map(|l| (l.from.as_str(), l.to.as_str(), l.label.as_str(), l.repeat))
        .collect();
    assert_eq!(
        links,
        [
            ("z-build", "test", "done", false),
            ("test", "accept", "confirmed", false),
            ("test", "z-build", "contradicted, max 3", true),
        ]
    );
    let placed: Vec<_> = graph.positions.keys().map(String::as_str).collect();
    assert_eq!(placed, ["accept", "test", "z-build"]);
}

#[test]
fn unreadable_file_keeps_the_step_list() {
    let steps = vec![
        attempt("z-build", 1, WorkflowStepStatus::Finished, Some(Exit::Done)),
        attempt("test", 1, WorkflowStepStatus::Waiting, None),
        attempt("z-build", 2, WorkflowStepStatus::Running, None),
    ];
    let view = RunView::new(report("{ broken", DisplayStatus::Running, steps), false);
    let why = view.graph.expect_err("no graph");
    assert!(why.contains("invalid workflow file"), "{why}");
    assert_eq!(ids(&view.steps), ["z-build", "test"], "in start order");
    assert_eq!(view.steps[0].state, StepState::Running);
    assert_eq!(view.steps[0].attempts.len(), 2);
    assert_eq!(view.steps[0].kind, None);
}

#[test]
fn long_output_is_cut() {
    let long = "\u{e9}".repeat(512 * 1024);
    let (shown, cut) = shown_text(&long);
    assert_eq!((shown.len(), cut), (32768, true));
    // One byte in front moves the limit into the middle of a character.
    let shifted = format!("a{long}");
    let (shown, cut) = shown_text(&shifted);
    assert_eq!((shown.len(), cut), (32767, true));

    let fits = "a".repeat(32768);
    assert_eq!(shown_text(&fits), (fits.as_str(), false));
}

#[tokio::test]
async fn event_refreshes_the_pane() {
    let mut f = Fixture::new();
    f.app.open_workflow_pane(None);
    f.finish_reads().await;
    f.save(&approvals(&["accept"]));
    f.run("/workflow run flow").await;

    let deadline = Instant::now() + Duration::from_secs(60);
    while shown_state(&f.app, "accept") != Some(StepState::Waiting) {
        assert!(Instant::now() < deadline, "{:?}", f.app.workflow_pane);
        // The time between reads never passes, so only events start one.
        f.app.workflow_pane.read_at = Some(Instant::now());
        if let Ok(event) = tokio::time::timeout(Duration::from_millis(20), f.events.recv()).await {
            f.app.handle_event(event.expect("event")).await;
        }
        let processor = std::sync::Arc::clone(&f.app.session_processor);
        f.app.housekeeping(&processor).await;
    }
    let run = f.newest_run();
    let pane = &f.app.workflow_pane;
    assert_eq!(pane.selected_run.as_deref(), Some(run.as_str()));
    assert_eq!(pane.selected_step(), Some("accept"));
    assert_eq!(pane.runs.len(), 1);
    assert!(pane.run.as_ref().is_some_and(|run| run.own_folder));
}

#[tokio::test]
async fn an_event_during_a_read_starts_another() {
    let mut f = Fixture::new();
    f.store_run("a", &f.folder(), &approvals(&["accept"]), 1);
    f.app.open_workflow_pane(None);
    assert!(f.app.workflow_pane.is_reading());
    f.app.handle_event(run_updated()).await;
    let first = f.app.workflow_pane.read_at;
    f.finish_reads().await;
    assert_ne!(f.app.workflow_pane.read_at, first, "it was read again");
}

#[tokio::test]
async fn the_step_to_act_on_is_selected_and_a_choice_is_kept() {
    let mut f = Fixture::new();
    let steps = approvals(&["a", "b", "c"]);
    f.store_run("run", &f.folder(), &steps, 1);
    let selected = |app: &App| app.workflow_pane.selected_step().map(str::to_string);

    f.app.open_workflow_pane(None);
    f.finish_reads().await;
    assert_eq!(selected(&f.app).as_deref(), Some("a"), "the first step");

    f.start_step("run", "b", WorkflowStepStatus::Running);
    f.app.select_workflow_run("run".to_string());
    f.finish_reads().await;
    assert_eq!(selected(&f.app).as_deref(), Some("b"), "the running step");

    f.start_step("run", "c", WorkflowStepStatus::Waiting);
    let_refresh_time_pass(&mut f.app);
    f.finish_reads().await;
    assert_eq!(shown_state(&f.app, "c"), Some(StepState::Waiting));
    assert_eq!(selected(&f.app).as_deref(), Some("b"), "the choice is kept");

    f.app.workflow_pane.note = "for b".to_string();
    let_refresh_time_pass(&mut f.app);
    f.finish_reads().await;
    assert_eq!(f.app.workflow_pane.note, "for b", "nor does the note go");

    f.app.workflow_pane.select_step(Some("gone".to_string()));
    f.app.workflow_pane.note = "for gone".to_string();
    let_refresh_time_pass(&mut f.app);
    f.finish_reads().await;
    assert_eq!(selected(&f.app).as_deref(), Some("c"), "the waiting step");
    assert_eq!(f.app.workflow_pane.note, "", "it was for another step");
}

#[tokio::test]
async fn other_process_changes_are_seen_without_events() {
    let mut f = Fixture::new();
    f.store_run("run", &f.folder(), &approvals(&["accept"]), 1);
    f.app.open_workflow_pane(None);
    f.finish_reads().await;
    assert_eq!(shown_state(&f.app, "accept"), Some(StepState::NotStarted));

    f.start_step("run", "accept", WorkflowStepStatus::Waiting);
    f.app.refresh_workflow_pane();
    assert!(!f.app.workflow_pane.is_reading(), "it is not due yet");

    let_refresh_time_pass(&mut f.app);
    f.finish_reads().await;
    assert_eq!(shown_state(&f.app, "accept"), Some(StepState::Waiting));
}

#[tokio::test]
async fn late_answer_is_dropped() {
    let mut f = Fixture::new();
    f.store_run("a", &f.folder(), &approvals(&["one"]), 1);
    f.store_run("b", &f.folder(), &approvals(&["two"]), 2);
    f.app.open_workflow_pane(Some("a".to_string()));
    assert!(
        f.app.workflow_pane.is_reading(),
        "the read of a is on its way"
    );
    f.app.workflow_pane.note = "for a".to_string();

    f.app.select_workflow_run("b".to_string());
    assert_eq!(f.app.workflow_pane.note, "");
    let deadline = Instant::now() + Duration::from_secs(30);
    while f.app.workflow_pane.run.is_none() {
        assert!(Instant::now() < deadline, "b is never shown");
        tokio::time::sleep(Duration::from_millis(2)).await;
        f.app.refresh_workflow_pane();
    }
    assert_eq!(shown_run(&f.app), Some("b"));
    assert_eq!(f.app.workflow_pane.selected_run.as_deref(), Some("b"));
}

#[tokio::test]
async fn an_answer_for_another_folder_is_dropped() {
    let mut f = Fixture::new();
    let other = f.folder().join("other");
    std::fs::create_dir(&other).expect("folder");
    f.store_run("mine", &f.folder(), &approvals(&["one"]), 2);
    f.store_run("theirs", &other, &approvals(&["two"]), 1);
    f.app.open_workflow_pane(None);
    assert!(f.app.workflow_pane.is_reading());

    f.app.session.directory = other;
    f.finish_reads().await;
    assert_eq!(shown_run(&f.app), Some("theirs"));
}

#[tokio::test]
async fn failed_read_keeps_the_last_view() {
    let mut f = Fixture::new();
    f.store_run("run", &f.folder(), &approvals(&["accept"]), 1);
    f.app.open_workflow_pane(None);
    f.finish_reads().await;
    assert_eq!(f.app.workflow_pane.error, None);

    let sql = |app: &App, sql: &str| {
        let conn = app.storage.conn_lock_for_test().expect("connection");
        conn.execute_batch(sql).expect("sql");
    };
    sql(&f.app, "ALTER TABLE workflow_steps RENAME TO hidden_steps;");
    let_refresh_time_pass(&mut f.app);
    f.finish_reads().await;
    let error = f.app.workflow_pane.error.clone().expect("an error");
    assert!(error.contains("workflow_steps"), "{error}");
    assert_eq!(shown_run(&f.app), Some("run"));
    assert_eq!(f.app.workflow_pane.runs.len(), 1);

    sql(&f.app, "ALTER TABLE hidden_steps RENAME TO workflow_steps;");
    let_refresh_time_pass(&mut f.app);
    f.finish_reads().await;
    assert_eq!(f.app.workflow_pane.error, None);
}

#[tokio::test]
async fn an_unreadable_run_in_the_list_does_not_block_the_shown_one() {
    let mut f = Fixture::new();
    f.store_run("run", &f.folder(), &approvals(&["accept"]), 1);
    f.store_run("broken", &f.folder(), &approvals(&["accept"]), 2);
    f.show("run").await;
    {
        let conn = f.app.storage.conn_lock_for_test().expect("connection");
        // A name that is not text, as a damaged row can have.
        conn.execute_batch("UPDATE workflow_runs SET name = x'ff' WHERE id = 'broken'")
            .expect("sql");
    }
    f.app.request_workflow_action(WorkflowPaneAction::Cancel);
    f.finish_action().await;
    f.finish_reads().await;

    assert!(!f.app.workflow_actions_blocked(), "the run was read again");
    let pane = &f.app.workflow_pane;
    let run = pane.run.as_ref().expect("a run");
    assert!(run.report.run.cancel_requested, "as it is now");
    assert_eq!(pane.error, None, "nothing is wrong with the shown run");
    let error = pane.list_error.as_ref().expect("the list's error");
    assert!(error.contains("name"), "{error}");
    assert_eq!(pane.runs.len(), 2, "the last list is kept");

    {
        let conn = f.app.storage.conn_lock_for_test().expect("connection");
        conn.execute_batch("UPDATE workflow_runs SET name = 'flow'")
            .expect("sql");
    }
    let_refresh_time_pass(&mut f.app);
    f.finish_reads().await;
    assert_eq!(f.app.workflow_pane.list_error, None);
}

#[tokio::test]
async fn unknown_run_is_an_error_and_the_list_is_still_read() {
    let mut f = Fixture::new();
    f.store_run("run", &f.folder(), &approvals(&["accept"]), 1);
    f.app.open_workflow_pane(Some("nope".to_string()));
    f.finish_reads().await;
    let pane = &f.app.workflow_pane;
    assert!(pane.error.as_ref().is_some_and(|e| e.contains("nope")));
    assert!(pane.run.is_none());
    assert_eq!(pane.runs.len(), 1);
}

#[tokio::test]
async fn the_newest_run_of_this_folder_is_shown_first() {
    let mut f = Fixture::new();
    let other = f.folder().join("other");
    std::fs::create_dir(&other).expect("folder");
    f.store_run("other-0", &other, &approvals(&["accept"]), 100);
    f.app.open_workflow_pane(None);
    f.finish_reads().await;
    let pane = &f.app.workflow_pane;
    assert!(pane.run.is_none(), "no run of this folder");
    assert_eq!((pane.error.as_ref(), pane.runs.len()), (None, 1));

    // Stored with another spelling of the folder.
    let spelled = f.folder().join("other").join("..");
    f.store_run("mine-old", &f.folder(), &approvals(&["accept"]), 1);
    f.store_run("mine-new", &spelled, &approvals(&["accept"]), 2);
    let_refresh_time_pass(&mut f.app);
    f.finish_reads().await;
    assert_eq!(shown_run(&f.app), Some("mine-new"));

    // Behind more newer runs of other folders than the list holds.
    for i in 1..=20 {
        f.store_run(&format!("other-{i}"), &other, &approvals(&["accept"]), 100);
    }
    f.app.open_workflow_pane(None);
    f.finish_reads().await;
    assert_eq!(f.app.workflow_pane.runs.len(), 20);
    let run = f.app.workflow_pane.run.as_ref();
    assert!(run.is_some_and(|run| run.own_folder), "still found");
}

#[tokio::test]
async fn a_run_is_opened_by_the_start_of_its_id() {
    let mut f = Fixture::new();
    let other = f.folder().join("other");
    std::fs::create_dir(&other).expect("folder");
    f.store_run("1234-5678", &other, &approvals(&["accept"]), 1);
    f.app.open_workflow_pane(Some("1234".to_string()));
    f.finish_reads().await;
    let pane = &f.app.workflow_pane;
    assert_eq!(pane.selected_run.as_deref(), Some("1234-5678"));
    assert!(pane.run.as_ref().is_some_and(|run| !run.own_folder));
}

#[tokio::test]
async fn hidden_pane_reads_nothing() {
    let mut f = Fixture::new();
    f.app.sidebar.visible = false;
    f.store_run("run", &f.folder(), &approvals(&["accept"]), 1);
    f.app.refresh_workflow_pane();
    assert!(!f.app.workflow_pane.is_reading());
    assert!(!f.app.has_pending_work());
    assert_eq!(f.app.next_periodic_due(), None);

    f.app.open_workflow_pane(None);
    assert!(f.app.has_pending_work(), "a pass has to adopt the read");
    f.app.workflow_pane.shown = false;
    assert!(!f.app.has_pending_work(), "nobody sees the read");
    f.finish_reads().await;
    assert!(!f.app.has_pending_work());
    let_refresh_time_pass(&mut f.app);
    f.app.refresh_workflow_pane();
    assert!(!f.app.workflow_pane.is_reading());
    assert_eq!(f.app.next_periodic_due(), None);
}

#[tokio::test]
async fn a_shown_pane_wakes_for_its_next_read() {
    let mut f = Fixture::new();
    f.app.sidebar.visible = false;
    f.app.open_workflow_pane(None);
    f.finish_reads().await;
    assert!(!f.app.has_pending_work(), "it sleeps between two reads");
    let read = f.app.workflow_pane.read_at.expect("it has read");
    assert_eq!(f.app.next_periodic_due(), Some(read + REFRESH));

    // The sidebar has its own, later step.
    f.app.sidebar.visible = true;
    f.app.last_request_sweep = Some(Instant::now() + Duration::from_secs(600));
    assert_eq!(f.app.next_periodic_due(), Some(read + REFRESH));

    // An event wants a read as soon as a pass can run.
    f.app.handle_event(run_updated()).await;
    let due = f.app.next_periodic_due().expect("a read is due");
    assert!(due <= Instant::now() + HOUSEKEEPING_INTERVAL, "at once");
}

fn approve(step: &str, note: &str) -> WorkflowPaneAction {
    WorkflowPaneAction::Approve {
        step: step.to_string(),
        attempt: 1,
        note: note.to_string(),
    }
}

fn reject(step: &str, note: &str) -> WorkflowPaneAction {
    WorkflowPaneAction::Reject {
        step: step.to_string(),
        attempt: 1,
        note: note.to_string(),
    }
}

/// All four actions, the decisions on `step`.
fn every_action(step: &str) -> [WorkflowPaneAction; 4] {
    [
        approve(step, ""),
        reject(step, ""),
        WorkflowPaneAction::Cancel,
        WorkflowPaneAction::Resume,
    ]
}

/// Which of [`every_action`] the shown run allows.
fn allowed(app: &App, step: &str) -> [bool; 4] {
    let run = app.workflow_pane.run.as_ref().expect("a run is shown");
    every_action(step).map(|action| run.allows(&action))
}

/// Accept, then a command that asks for permission.
fn approval_then_command() -> Value {
    flow(
        json!({
            "accept": { "type": "approval", "message": "Go on?" },
            "test": { "type": "command", "run": ASKS },
        }),
        json!([{ "from": "accept", "on": "approved", "to": "test" }]),
    )
}

impl Fixture {
    /// Shows `run` in the pane and waits for it.
    async fn show(&mut self, run: &str) {
        self.app.open_workflow_pane(Some(run.to_string()));
        self.finish_reads().await;
        assert_eq!(shown_run(&self.app), Some(run));
    }

    /// Runs housekeeping passes until no action is left. Gives the app no
    /// events.
    async fn finish_action(&mut self) {
        let processor = std::sync::Arc::clone(&self.app.session_processor);
        let deadline = Instant::now() + Duration::from_secs(30);
        while self.app.workflow_action_running() {
            assert!(Instant::now() < deadline, "the action never ended");
            tokio::time::sleep(Duration::from_millis(2)).await;
            self.app.housekeeping(&processor).await;
        }
    }

    /// Makes the app do `action` on the shown run and waits for its result.
    async fn act(&mut self, action: WorkflowPaneAction) {
        self.app.request_workflow_action(action);
        assert!(self.app.workflow_action_running(), "it did not start");
        self.finish_action().await;
    }

    /// The latest attempt of `step` as stored: its status, exit and output.
    fn stored(&self, run: &str, step: &str) -> (WorkflowStepStatus, String, String) {
        let steps = self.app.storage.workflow_steps(run).expect("steps");
        let row = steps.into_iter().rfind(|row| row.step == step);
        let row = row.expect("the step has started");
        (
            row.status,
            row.exit.unwrap_or_default(),
            row.output.unwrap_or_default(),
        )
    }

    fn run_status(&self, run: &str) -> WorkflowRunStatus {
        let row = self.app.storage.workflow_run(run).expect("read");
        row.expect("the run").status
    }

    /// Focuses a folder that has no part in any run.
    fn focus_another_folder(&mut self) {
        let other = self.folder().join("other");
        std::fs::create_dir_all(&other).expect("folder");
        self.app.session.directory = other;
    }

    fn action_error(&self) -> &str {
        let error = self.app.workflow_pane.action_error.as_deref();
        error.unwrap_or_default()
    }
}

const STILL_WAITING: (WorkflowStepStatus, String, String) =
    (WorkflowStepStatus::Waiting, String::new(), String::new());

#[test]
fn allowed_actions_follow_the_state_of_the_run() {
    let source = approvals(&["a", "b"]).to_string();
    let allows = |status, own_folder| {
        let steps = vec![attempt("a", 1, WorkflowStepStatus::Waiting, None)];
        let view = RunView::new(report(&source, status, steps), own_folder);
        // `b` has not started, so it has nothing to decide.
        assert!(!view.allows(&approve("b", "")) && !view.allows(&reject("b", "")));
        assert!(!view.allows(&approve("no-step", "")));
        every_action("a").map(|action| view.allows(&action))
    };
    let expected = [
        (DisplayStatus::Running, [true, true, true, false]),
        (DisplayStatus::Waiting, [true, true, true, false]),
        (DisplayStatus::Interrupted, [true; 4]),
        (DisplayStatus::Completed, [false; 4]),
        (DisplayStatus::Failed, [false; 4]),
        (DisplayStatus::Cancelled, [false; 4]),
    ];
    for (status, actions) in expected {
        assert_eq!(allows(status, true), actions, "{status:?}");
        assert_eq!(allows(status, false), [false; 4], "{status:?} elsewhere");
    }
}

#[tokio::test]
async fn approve_decides_the_selected_step() {
    let mut f = Fixture::new();
    let id = f.start_and_park(&approvals(&["a", "b"])).await;
    f.show(&id).await;
    assert_eq!(f.app.workflow_pane.selected_step(), Some("a"));
    f.app.workflow_pane.select_step(Some("b".to_string()));
    f.app.workflow_pane.note = "looks good".to_string();

    f.act(approve("b", "looks good")).await;
    let decided = (
        WorkflowStepStatus::Finished,
        "approved".to_string(),
        "looks good".to_string(),
    );
    assert_eq!(f.stored(&id, "b"), decided);
    assert_eq!(f.stored(&id, "a"), STILL_WAITING);
    assert_eq!(f.app.workflow_pane.note, "", "the note is used");
    assert_eq!(f.app.workflow_pane.action_error, None);

    // The pane shows it without waiting for the next read.
    f.finish_reads().await;
    let state = StepState::Finished(Exit::Approved);
    assert_eq!(shown_state(&f.app, "b"), Some(state));

    f.act(reject("a", "no")).await;
    assert_eq!(f.stored(&id, "a").1, "rejected");
}

#[tokio::test]
async fn approved_run_continues_here_and_is_followed() {
    let mut f = Fixture::new();
    let id = f.start_and_park(&approvals(&["accept"])).await;
    f.run("/session new").await;
    let focused = f.app.session.session_id.clone().expect("a session");
    f.show(&id).await;
    f.act(approve("accept", "")).await;
    let viewers: Vec<_> = f.app.workflow_runs.values().map(|r| &r.viewer).collect();
    assert_eq!(viewers, [&focused]);
    f.pump("the run completes here", |app| {
        all_messages(app).contains("**completed**")
    })
    .await;
    assert_eq!(f.run_status(&id), WorkflowRunStatus::Completed);
    assert!(f.app.workflow_runs.is_empty());
}

/// The continued run works while its handle still waits for a pass.
#[tokio::test]
async fn prompt_before_the_handle_is_adopted_is_kept() {
    let mut f = Fixture::new();
    let id = f.start_and_park(&approval_then_command()).await;
    f.run("/session new").await;
    f.show(&id).await;
    f.app.request_workflow_action(approve("accept", ""));
    f.pump("the command asks here", |app| {
        !app.session.permission_queue.is_empty()
    })
    .await;
    assert!(f.app.workflow_action_running(), "no pass has run");
    f.finish_action().await;
    assert_eq!(f.app.session.permission_queue.len(), 1);
    let focused = f.app.session.session_id.clone().expect("a session");
    let viewers: Vec<_> = f.app.workflow_runs.values().map(|r| &r.viewer).collect();
    assert_eq!(viewers, [&focused]);
}

#[tokio::test]
async fn run_that_ended_before_the_handle_is_adopted_is_not_followed() {
    let mut f = Fixture::new();
    let id = f.start_and_park(&approvals(&["accept"])).await;
    f.show(&id).await;
    f.app.request_workflow_action(approve("accept", ""));
    f.pump("the run completes", |app| {
        all_messages(app).contains("**completed**")
    })
    .await;
    assert!(f.app.workflow_action_running(), "no pass has run");
    f.finish_action().await;
    assert!(f.app.workflow_runs.is_empty(), "nothing would remove it");
}

#[tokio::test]
async fn refused_action_is_shown() {
    let mut f = Fixture::new();
    let id = f.start_and_park(&approvals(&["accept"])).await;
    f.show(&id).await;
    let now = chrono::Utc::now().timestamp_millis();
    let cancelled = f.app.storage.request_workflow_cancel(&id, now, i64::MAX);
    cancelled.expect("cancel");
    let before = f.stored(&id, "accept");

    f.app.workflow_pane.note = "fine".to_string();
    f.act(approve("accept", "fine")).await;
    let refusal = format!("run `{id}` has already ended: cancelled");
    assert_eq!(f.action_error(), refusal);
    assert_eq!(f.stored(&id, "accept"), before);
    assert_eq!(f.app.workflow_pane.note, "fine", "it was not used");

    // Reads that succeed do not take the message away.
    f.finish_reads().await;
    let_refresh_time_pass(&mut f.app);
    f.finish_reads().await;
    assert_eq!(allowed(&f.app, "accept"), [false; 4]);
    assert_eq!(f.app.workflow_pane.error, None);
    assert_eq!(f.action_error(), refusal);

    f.app.select_workflow_run(id);
    assert_eq!(f.app.workflow_pane.action_error, None);
}

#[tokio::test]
async fn decision_on_an_attempt_that_waits_no_more_is_refused() {
    let mut f = Fixture::new();
    f.store_run("run", &f.folder(), &approvals(&["accept"]), 1);
    f.start_step("run", "accept", WorkflowStepStatus::Waiting);
    f.show("run").await;
    // The step is asked again before the pane reads the run again.
    let storage = &f.app.storage;
    let decided = storage.decide_workflow_step("run", "accept", None, "rejected", "", 2);
    assert_eq!(decided.expect("decide"), DecideOutcome::Recorded);
    let waiting = WorkflowStepStatus::Waiting;
    let again = storage.start_workflow_step("run", "other", "accept", waiting, false, 3);
    assert_eq!(again.expect("step"), Some(2));

    f.act(approve("accept", "fine")).await;
    let error = f.action_error();
    assert!(error.contains("attempt 1 of step `accept`"), "{error}");
    assert_eq!(f.stored("run", "accept"), STILL_WAITING);
}

#[tokio::test]
async fn next_action_clears_the_refusal() {
    let mut f = Fixture::new();
    let id = f.start_and_park(&approvals(&["accept"])).await;
    f.show(&id).await;
    f.app.workflow_pane.action_error = Some("refused".to_string());
    f.app.request_workflow_action(WorkflowPaneAction::Cancel);
    assert_eq!(f.app.workflow_pane.action_error, None);
}

#[tokio::test]
async fn run_of_another_folder_is_view_only() {
    let mut f = Fixture::new();
    let id = f.start_and_park(&approvals(&["accept"])).await;
    f.show(&id).await;
    assert_eq!(allowed(&f.app, "accept"), [true, true, true, false]);

    f.focus_another_folder();
    // Due at once, although the last read has just started.
    f.app.workflow_pane.read_at = Some(Instant::now());
    let due = f.app.next_periodic_due().expect("a read is due");
    assert!(due <= Instant::now() + HOUSEKEEPING_INTERVAL);
    f.finish_reads().await;
    assert_eq!(shown_run(&f.app), Some(id.as_str()), "it stays shown");
    let run = f.app.workflow_pane.run.as_ref();
    assert!(run.is_some_and(|run| !run.own_folder));
    assert_eq!(allowed(&f.app, "accept"), [false; 4]);
    for action in every_action("accept") {
        f.app.request_workflow_action(action);
        assert!(!f.app.workflow_action_running());
    }
    assert_eq!(f.stored(&id, "accept"), STILL_WAITING);
}

/// What is drawn can be older than the switch to another folder.
#[tokio::test]
async fn folder_is_checked_when_the_action_runs() {
    let mut f = Fixture::new();
    let id = f.start_and_park(&approvals(&["accept"])).await;
    f.show(&id).await;
    f.focus_another_folder();
    for action in [
        approve("accept", ""),
        reject("accept", ""),
        WorkflowPaneAction::Cancel,
    ] {
        // As drawn before the switch.
        f.app.workflow_pane.run.as_mut().expect("a run").own_folder = true;
        f.act(action).await;
        assert!(
            f.action_error().contains("belongs to"),
            "{:?}",
            f.app.workflow_pane
        );
        f.finish_reads().await;
    }
    assert_eq!(f.stored(&id, "accept"), STILL_WAITING);
    assert_eq!(f.run_status(&id), WorkflowRunStatus::Waiting);
}

/// The run of a job goes by the rules of its own folder, so it does not matter which
/// one is open.
#[tokio::test]
async fn the_run_of_a_job_can_be_answered_in_any_folder() {
    let mut f = Fixture::new();
    let mut job_run = ScheduledRun::start(
        "job-run".to_string(),
        JobSource::App,
        "nightly".to_string(),
        f.folder().display().to_string(),
        RunTrigger::Schedule,
        "local".to_string(),
    );
    job_run.workflow = Some("flow".to_string());
    let owner = RunOwner {
        token: "other",
        now_ms: 1,
        stale_before_ms: 0,
    };
    let storage = &f.app.storage;
    assert!(storage.start_scheduled_run(&job_run, owner).expect("start"));
    let run = NewWorkflowRun {
        id: "run".to_string(),
        name: "flow".to_string(),
        source: approvals(&["accept"]).to_string(),
        inputs_json: "{}".to_string(),
        blueprints_json: None,
        working_dir: f.folder().display().to_string(),
        run_session_id: "session-run".to_string(),
        starter_session_id: None,
    };
    let linked = storage.insert_job_workflow_run(&run, "other", "job-run", "other", 1);
    assert!(linked.expect("link"));
    f.start_step("run", "accept", WorkflowStepStatus::Waiting);
    let parked = f.app.storage.park_workflow_run("run", "other", 1);
    assert!(parked.expect("park"));

    f.focus_another_folder();
    f.show("run").await;
    assert_eq!(allowed(&f.app, "accept"), [true, true, true, false]);
    f.act(approve("accept", "")).await;
    assert_eq!(f.action_error(), "");
    assert_eq!(f.stored("run", "accept").1, "approved");
}

#[tokio::test]
async fn one_action_at_a_time() {
    let mut f = Fixture::new();
    let id = f.start_and_park(&approvals(&["a", "b"])).await;
    f.show(&id).await;
    f.app.request_workflow_action(approve("a", ""));
    f.app.request_workflow_action(approve("b", ""));
    f.finish_action().await;
    assert_eq!(f.stored(&id, "a").1, "approved");
    assert_eq!(f.stored(&id, "b"), STILL_WAITING);
}

/// Between the end of an action and the next read, the pane still shows the
/// decided step as waiting.
#[tokio::test]
async fn second_click_does_not_act_on_the_old_view() {
    let mut f = Fixture::new();
    let id = f.start_and_park(&approvals(&["accept", "publish"])).await;
    f.show(&id).await;
    assert!(!f.app.workflow_actions_blocked());
    f.app.request_workflow_action(approve("accept", ""));
    assert!(f.app.workflow_actions_blocked());
    f.finish_action().await;
    assert_eq!(shown_state(&f.app, "accept"), Some(StepState::Waiting));
    assert!(f.app.workflow_actions_blocked());
    f.app.request_workflow_action(approve("accept", ""));
    assert!(!f.app.workflow_action_running(), "it acted on the old view");
    assert_eq!(f.app.workflow_pane.action_error, None);

    f.finish_reads().await;
    assert!(!f.app.workflow_actions_blocked());
    f.act(approve("publish", "")).await;
    assert_eq!(f.stored(&id, "publish").1, "approved");
}

#[tokio::test]
async fn read_from_before_the_end_of_an_action_does_not_allow_the_next() {
    let mut f = Fixture::new();
    f.store_run("run", &f.folder(), &approvals(&["accept"]), 1);
    f.show("run").await;
    let_refresh_time_pass(&mut f.app);
    f.app.refresh_workflow_pane();
    assert!(f.app.workflow_pane.is_reading());
    let older = f.app.workflow_pane.read_at;
    f.app.request_workflow_action(WorkflowPaneAction::Cancel);
    f.app.workflow_pane.fail_action();
    f.finish_action().await;

    // The pass that adopts the older read starts the next one.
    let deadline = Instant::now() + Duration::from_secs(30);
    while f.app.workflow_pane.read_at == older {
        assert!(f.app.workflow_actions_blocked());
        assert!(Instant::now() < deadline, "the older read never landed");
        tokio::time::sleep(Duration::from_millis(2)).await;
        f.app.refresh_workflow_pane();
    }
    assert!(
        f.app.workflow_actions_blocked(),
        "the older read is adopted"
    );
    f.finish_reads().await;
    assert!(!f.app.workflow_actions_blocked());
}

#[tokio::test]
async fn failed_read_blocks_actions_until_one_succeeds() {
    let mut f = Fixture::new();
    f.store_run("run", &f.folder(), &approvals(&["accept"]), 1);
    f.show("run").await;
    let sql = |app: &App, sql: &str| {
        let conn = app.storage.conn_lock_for_test().expect("connection");
        conn.execute_batch(sql).expect("sql");
    };
    f.app.request_workflow_action(WorkflowPaneAction::Cancel);
    f.app.workflow_pane.fail_action();
    sql(&f.app, "ALTER TABLE workflow_steps RENAME TO hidden_steps;");
    f.finish_action().await;
    f.finish_reads().await;
    assert!(f.app.workflow_pane.error.is_some());
    assert!(f.app.workflow_actions_blocked());

    sql(&f.app, "ALTER TABLE hidden_steps RENAME TO workflow_steps;");
    let_refresh_time_pass(&mut f.app);
    f.finish_reads().await;
    assert_eq!(f.app.workflow_pane.error, None);
    assert!(!f.app.workflow_actions_blocked());
}

#[tokio::test]
async fn ended_action_blocks_only_its_own_run() {
    let mut f = Fixture::new();
    f.store_run("run", &f.folder(), &approvals(&["accept"]), 1);
    f.store_run("other", &f.folder(), &approvals(&["accept"]), 2);
    f.show("run").await;
    f.app.request_workflow_action(WorkflowPaneAction::Cancel);
    f.show("other").await;
    assert!(f.app.workflow_actions_blocked(), "one action at a time");
    f.finish_action().await;
    assert!(!f.app.workflow_actions_blocked());
}

#[tokio::test]
async fn action_keeps_the_run_and_step_it_was_requested_for() {
    let mut f = Fixture::new();
    let first = f.start_and_park(&approvals(&["a", "b"])).await;
    let other = approvals(&["a", "b"]);
    f.store_run("other", &f.folder(), &other, 1);
    f.start_step("other", "a", WorkflowStepStatus::Waiting);
    f.show(&first).await;
    f.app.request_workflow_action(approve("a", ""));
    f.app.workflow_pane.select_step(Some("b".to_string()));
    f.app.select_workflow_run("other".to_string());
    f.app.workflow_pane.note = "for the other run".to_string();
    f.finish_action().await;
    assert_eq!(f.stored(&first, "a").1, "approved");
    assert_eq!(f.stored(&first, "b"), STILL_WAITING);
    assert_eq!(f.stored("other", "a"), STILL_WAITING);
    assert_eq!(f.app.workflow_pane.note, "for the other run");

    // Nor is a refusal shown with a run it is not about.
    f.show(&first).await;
    let now = chrono::Utc::now().timestamp_millis();
    let cancelled = f.app.storage.request_workflow_cancel(&first, now, i64::MAX);
    cancelled.expect("cancel");
    f.app.request_workflow_action(approve("b", ""));
    f.app.select_workflow_run("other".to_string());
    f.finish_action().await;
    assert_eq!(f.app.workflow_pane.action_error, None);
}

#[tokio::test]
async fn cancel_and_resume_from_the_pane() {
    let mut f = Fixture::new();
    let id = f.interrupted_run();
    f.show(&id).await;
    f.act(WorkflowPaneAction::Resume).await;
    assert_eq!(f.app.workflow_pane.action_error, None);
    f.pump("the run waits here", |app| {
        all_messages(app).contains("**waiting**")
    })
    .await;
    let viewers: Vec<_> = f.app.workflow_runs.values().map(|r| &r.viewer).collect();
    assert_eq!(viewers, [SESSION]);

    f.app.workflow_pane.read_at = None;
    f.finish_reads().await;
    f.app.workflow_pane.note = "a draft".to_string();
    f.act(WorkflowPaneAction::Cancel).await;
    assert_eq!(f.app.workflow_pane.action_error, None);
    assert_eq!(f.run_status(&id), WorkflowRunStatus::Cancelled);
    assert!(f.app.workflow_runs.is_empty());
    assert_eq!(f.app.workflow_pane.note, "a draft", "nothing was decided");
}

#[tokio::test]
async fn cancel_of_an_ended_run_is_refused() {
    let mut f = Fixture::new();
    let id = f.start_and_park(&approvals(&["accept"])).await;
    f.show(&id).await;
    let now = chrono::Utc::now().timestamp_millis();
    let cancelled = f.app.storage.request_workflow_cancel(&id, now, i64::MAX);
    cancelled.expect("cancel");
    f.act(WorkflowPaneAction::Cancel).await;
    assert!(f.action_error().contains("already ended"));
}

#[tokio::test]
async fn hidden_pane_still_adopts_its_action() {
    let mut f = Fixture::new();
    f.app.sidebar.visible = false;
    f.store_run("run", &f.folder(), &approvals(&["accept"]), 1);
    f.show("run").await;
    f.app.workflow_pane.shown = false;
    assert!(!f.app.has_pending_work());
    f.app.request_workflow_action(WorkflowPaneAction::Cancel);
    assert!(f.app.workflow_action_running());
    assert!(f.app.has_pending_work(), "a pass has to adopt the result");
    f.finish_action().await;
    let row = f.app.storage.workflow_run("run").expect("read");
    assert!(row.expect("the run").cancel_requested);

    // The old view takes no action, and nobody wakes up to replace it.
    assert!(f.app.workflow_actions_blocked());
    assert!(!f.app.workflow_pane.is_reading());
    assert_eq!(f.app.next_periodic_due(), None);
    f.show("run").await;
    assert!(!f.app.workflow_actions_blocked());
}

#[tokio::test]
async fn action_that_dies_does_not_block_the_next() {
    let mut f = Fixture::new();
    let id = f.start_and_park(&approvals(&["accept"])).await;
    f.show(&id).await;
    f.app.request_workflow_action(approve("accept", ""));
    f.app.workflow_pane.fail_action();
    f.finish_action().await;
    assert!(f.action_error().contains("unexpectedly"));
    f.finish_reads().await;
    assert_eq!(f.stored(&id, "accept"), STILL_WAITING);
    f.act(approve("accept", "")).await;
    assert_eq!(f.stored(&id, "accept").1, "approved");
}

#[tokio::test]
async fn step_session_opens_or_says_why_not() {
    let mut f = Fixture::new();
    let id = f.interrupted_run();
    f.show(&id).await;
    f.app.open_workflow_step_session("no-such-session");
    assert!(f.action_error().contains("no-such-session"));
    assert_eq!(f.app.session.session_id.as_deref(), Some(SESSION));

    let row = f.app.storage.workflow_run(&id).expect("read").expect("run");
    f.app.workflow_pane.action_error = Some("refused".to_string());
    f.app.open_workflow_step_session(&row.run_session_id);
    assert_eq!(f.action_error(), "refused", "it is about an action");
    assert_eq!(f.app.session.session_id, Some(row.run_session_id));
    assert!(f.app.workflow_pane.shown);
}
