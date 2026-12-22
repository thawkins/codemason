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
use codemason_app_core::workflow_pane::{RunView, StepState, StepView, shown_text};
use codemason_storage::{
    NewWorkflowRun, WorkflowRunRow, WorkflowRunStatus, WorkflowStepRow, WorkflowStepStatus,
};
use codemason_workflow::Exit;
use serde_json::{Value, json};

#[path = "workflow_support/mod.rs"]
mod workflow_support;

use workflow_support::{Fixture, approvals, flow};

/// The time between two reads of a shown pane.
const REFRESH: Duration = Duration::from_secs(3);

/// A report of a run of `source` with these attempts.
fn report(source: &str, status: DisplayStatus, steps: Vec<WorkflowStepRow>) -> RunReport {
    RunReport {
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

/// Refreshes until no read is on its way. Does not wait for the next one.
async fn finish_reads(app: &mut App) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        app.refresh_workflow_pane();
        if !app.workflow_pane.is_reading() {
            return;
        }
        assert!(Instant::now() < deadline, "the read never landed");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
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
    finish_reads(&mut f.app).await;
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
    assert_eq!(pane.selected_step.as_deref(), Some("accept"));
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
    finish_reads(&mut f.app).await;
    assert_ne!(f.app.workflow_pane.read_at, first, "it was read again");
}

#[tokio::test]
async fn the_step_to_act_on_is_selected_and_a_choice_is_kept() {
    let mut f = Fixture::new();
    let steps = approvals(&["a", "b", "c"]);
    f.store_run("run", &f.folder(), &steps, 1);
    let selected = |app: &App| app.workflow_pane.selected_step.clone();

    f.app.open_workflow_pane(None);
    finish_reads(&mut f.app).await;
    assert_eq!(selected(&f.app).as_deref(), Some("a"), "the first step");

    f.start_step("run", "b", WorkflowStepStatus::Running);
    f.app.select_workflow_run("run".to_string());
    finish_reads(&mut f.app).await;
    assert_eq!(selected(&f.app).as_deref(), Some("b"), "the running step");

    f.start_step("run", "c", WorkflowStepStatus::Waiting);
    let_refresh_time_pass(&mut f.app);
    finish_reads(&mut f.app).await;
    assert_eq!(shown_state(&f.app, "c"), Some(StepState::Waiting));
    assert_eq!(selected(&f.app).as_deref(), Some("b"), "the choice is kept");

    f.app.workflow_pane.selected_step = Some("gone".to_string());
    let_refresh_time_pass(&mut f.app);
    finish_reads(&mut f.app).await;
    assert_eq!(selected(&f.app).as_deref(), Some("c"), "the waiting step");
}

#[tokio::test]
async fn other_process_changes_are_seen_without_events() {
    let mut f = Fixture::new();
    f.store_run("run", &f.folder(), &approvals(&["accept"]), 1);
    f.app.open_workflow_pane(None);
    finish_reads(&mut f.app).await;
    assert_eq!(shown_state(&f.app, "accept"), Some(StepState::NotStarted));

    f.start_step("run", "accept", WorkflowStepStatus::Waiting);
    f.app.refresh_workflow_pane();
    assert!(!f.app.workflow_pane.is_reading(), "it is not due yet");

    let_refresh_time_pass(&mut f.app);
    finish_reads(&mut f.app).await;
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
    finish_reads(&mut f.app).await;
    assert_eq!(shown_run(&f.app), Some("theirs"));
}

#[tokio::test]
async fn failed_read_keeps_the_last_view() {
    let mut f = Fixture::new();
    f.store_run("run", &f.folder(), &approvals(&["accept"]), 1);
    f.app.open_workflow_pane(None);
    finish_reads(&mut f.app).await;
    assert_eq!(f.app.workflow_pane.error, None);

    let sql = |app: &App, sql: &str| {
        let conn = app.storage.conn_lock_for_test().expect("connection");
        conn.execute_batch(sql).expect("sql");
    };
    sql(&f.app, "ALTER TABLE workflow_steps RENAME TO hidden_steps;");
    let_refresh_time_pass(&mut f.app);
    finish_reads(&mut f.app).await;
    let error = f.app.workflow_pane.error.clone().expect("an error");
    assert!(error.contains("workflow_steps"), "{error}");
    assert_eq!(shown_run(&f.app), Some("run"));
    assert_eq!(f.app.workflow_pane.runs.len(), 1);

    sql(&f.app, "ALTER TABLE hidden_steps RENAME TO workflow_steps;");
    let_refresh_time_pass(&mut f.app);
    finish_reads(&mut f.app).await;
    assert_eq!(f.app.workflow_pane.error, None);
}

#[tokio::test]
async fn unknown_run_is_an_error_and_the_list_is_still_read() {
    let mut f = Fixture::new();
    f.store_run("run", &f.folder(), &approvals(&["accept"]), 1);
    f.app.open_workflow_pane(Some("nope".to_string()));
    finish_reads(&mut f.app).await;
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
    finish_reads(&mut f.app).await;
    let pane = &f.app.workflow_pane;
    assert!(pane.run.is_none(), "no run of this folder");
    assert_eq!((pane.error.as_ref(), pane.runs.len()), (None, 1));

    // Stored with another spelling of the folder.
    let spelled = f.folder().join("other").join("..");
    f.store_run("mine-old", &f.folder(), &approvals(&["accept"]), 1);
    f.store_run("mine-new", &spelled, &approvals(&["accept"]), 2);
    let_refresh_time_pass(&mut f.app);
    finish_reads(&mut f.app).await;
    assert_eq!(shown_run(&f.app), Some("mine-new"));

    // Behind more newer runs of other folders than the list holds.
    for i in 1..=20 {
        f.store_run(&format!("other-{i}"), &other, &approvals(&["accept"]), 100);
    }
    f.app.open_workflow_pane(None);
    finish_reads(&mut f.app).await;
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
    finish_reads(&mut f.app).await;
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
    finish_reads(&mut f.app).await;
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
    finish_reads(&mut f.app).await;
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
