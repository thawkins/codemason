//! The notice that a workflow run of a job waits for an approval, and answering
//! such a run while another project is open.
//!
//! The jobs run in a folder of their own through a real engine, which shares the
//! database with the app. What another process does is done without telling the
//! app: its events are thrown away.

#![allow(unsafe_code)]
// The lock of the environment is held across the async test bodies on purpose.
#![allow(clippy::await_holding_lock)]
// The fixture owns the lock guard, so its futures stay on the test thread.
#![allow(clippy::future_not_send)]

#[path = "workflow_support/mod.rs"]
mod workflow_support;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use chrono::Utc;
use codemason_agent::Config;
use codemason_agent::event::Event;
use codemason_agent::permission::PermissionChecker;
use codemason_agent::scheduled::{ConfigSource, JobEngine, NewAppWorkflow, add_app_workflow};
use codemason_agent::workflow::{DisplayStatus, PromptMode, WorkflowService};
use codemason_app_core::app::App;
use codemason_app_core::app::job_notice::JobNotice;
use codemason_app_core::workflow_pane::WorkflowPaneAction;
use codemason_storage::{Storage, WorkflowRunStatus};
use codemason_types::{JobWorkflow, RunStanding};
use serde_json::{Value, json};

use workflow_support::slash_support::app_with_session;
use workflow_support::support::make_app_with_storage;
use workflow_support::{ASKS, Fixture, approvals, flow};

/// What [`ASKS`] creates in the folder that it runs in.
const MARKER: &str = "made-by-the-step";

/// The folder of a project that is not open, with `config` as its own.
fn job_folder(config: &Value) -> tempfile::TempDir {
    let dir = crate::test_temp_dir().expect("tempdir");
    std::fs::create_dir_all(dir.path().join(".git")).expect("checkout");
    std::fs::create_dir_all(dir.path().join(".codemason/workflows")).expect("folder");
    let file = dir.path().join(".codemason/codemason.json");
    std::fs::write(file, config.to_string()).expect("config");
    dir
}

/// Every command, allowed or denied.
fn commands(action: &str) -> Value {
    let rule = json!({ "permission": "bash:execute", "pattern": "**", "action": action });
    json!({ "permission": [rule] })
}

/// Accept, then a command that needs a rule.
fn accept_then_command() -> Value {
    flow(
        json!({
            "accept": { "type": "approval", "message": "The secret text" },
            "test": { "type": "command", "run": ASKS },
        }),
        json!([{ "from": "accept", "on": "approved", "to": "test" }]),
    )
}

/// An engine with the database of `app`, as each process has one.
fn engine(app: &App, folder: &Path) -> Arc<JobEngine> {
    let source = ConfigSource::Fixed(Default::default());
    let processor = Arc::clone(&app.session_processor);
    JobEngine::new(processor, source, folder.to_path_buf())
}

/// Adds the job `id` that runs `workflow` in `folder`, and runs it until it waits.
/// Returns the id of the workflow run.
async fn wait_in_job(app: &App, id: &str, folder: &Path, workflow: &Value) -> String {
    let file = folder.join(".codemason/workflows/flow.json");
    std::fs::write(file, workflow.to_string()).expect("workflow");
    let new = NewAppWorkflow {
        id,
        schedule: "every 1d",
        folder,
        workflow: JobWorkflow {
            name: "flow".to_string(),
            inputs: Default::default(),
        },
    };
    add_app_workflow(&app.storage, &new, Utc::now()).expect("job");
    let ended = engine(app, folder).run_by_name_to_end(id, folder).await;
    let run = ended.expect("it starts").run;
    assert_eq!(run.standing, Some(RunStanding::Waiting), "{run:?}");
    run.workflow_run_id.expect("a workflow run")
}

impl Fixture {
    /// Throws the events away that the app has not seen.
    fn lose_events(&mut self) {
        self.events = self.app.event_bus.subscribe();
    }

    /// Gives the app the events that are there.
    async fn hear(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            self.app.handle_event(event).await;
        }
    }

    /// Runs housekeeping passes until the app knows what waits.
    async fn read_notices(&mut self) {
        let processor = Arc::clone(&self.app.session_processor);
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            self.app.housekeeping(&processor).await;
            if self.app.has_read_job_approvals() {
                return;
            }
            assert!(Instant::now() < deadline, "the read never landed");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// The step that the notice names, once all is read.
    async fn noticed(&mut self) -> Option<String> {
        self.read_notices().await;
        self.app.job_notice().map(|notice| notice.step.clone())
    }

    /// Lets the engine of the app look at the runs, and the app hear of it.
    async fn tick(&mut self) {
        engine(&self.app, self.temp.path()).tick(Utc::now()).await;
        self.hear().await;
    }

    /// Decides `step` as another process does.
    async fn decide_elsewhere(&mut self, run: &str, folder: &Path, step: &str) {
        let processor = Arc::clone(&self.app.session_processor);
        let shell = WorkflowService::new(processor, folder.to_path_buf());
        let decided = shell.decide(run, Some(step), None, true, "", PromptMode::Never);
        decided.await.expect("decided");
        self.lose_events();
    }

    fn status_of(&self, run: &str) -> WorkflowRunStatus {
        let row = self.app.storage.workflow_run(run).expect("read");
        row.expect("the run").status
    }

    /// Waits until `run` has ended.
    async fn ended(&self, run: &str) -> WorkflowRunStatus {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let status = self.status_of(run);
            if status.is_final() {
                return status;
            }
            assert!(Instant::now() < deadline, "it never ends: {status:?}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// Shows `run` in the Workflow tab and does `action` there.
    async fn act_on(&mut self, run: &str, action: WorkflowPaneAction) {
        self.app.go_to_workflow_run(run);
        self.finish_reads().await;
        self.app.request_workflow_action(action);
        assert!(self.app.workflow_action_running(), "it is not allowed");
        let processor = Arc::clone(&self.app.session_processor);
        let deadline = Instant::now() + Duration::from_secs(30);
        while self.app.workflow_action_running() {
            assert!(Instant::now() < deadline, "the action never ends");
            tokio::time::sleep(Duration::from_millis(5)).await;
            self.app.housekeeping(&processor).await;
        }
        assert_eq!(self.app.workflow_pane.action_error, None);
    }
}

fn approve() -> WorkflowPaneAction {
    WorkflowPaneAction::Approve {
        step: "accept".to_string(),
        attempt: 1,
        note: String::new(),
    }
}

fn reject() -> WorkflowPaneAction {
    WorkflowPaneAction::Reject {
        step: "accept".to_string(),
        attempt: 1,
        note: String::new(),
    }
}

/// Makes the run `run`, which nobody advances, one whose last answer was never used.
fn interrupt(storage: &Storage, run: &str) {
    let now = Utc::now().timestamp_millis();
    let decided = storage.decide_workflow_step(run, "accept", None, "approved", "", now);
    decided.expect("decide");
}

#[tokio::test]
async fn a_notice_names_job_step_and_folder() {
    let mut f = Fixture::new();
    let folder = job_folder(&json!({}));
    let run = wait_in_job(&f.app, "nightly", folder.path(), &accept_then_command()).await;
    f.lose_events();
    assert_eq!(f.app.job_notice(), None);
    f.tick().await;
    f.read_notices().await;

    let stored = f.app.storage.workflow_run(&run).expect("read");
    let folder = stored.expect("the run").working_dir;
    let notice = f.app.job_notice().expect("a notice").clone();
    let expected = JobNotice {
        job: "nightly".to_string(),
        workflow: "flow".to_string(),
        run_id: run,
        step: "accept".to_string(),
        attempt: 1,
        folder: folder.clone(),
        kind: codemason_types::WaitKind::Approval,
    };
    assert_eq!(notice, expected);
    let line = format!("Job `nightly` waits for approval: step `accept` in {folder}");
    assert_eq!(notice.message(), line);
    assert!(!format!("{notice:?}").contains("secret"), "{notice:?}");
}

#[test]
fn hidden_characters_of_names_are_written_out() {
    let notice = JobNotice {
        job: "a\u{202e}b".to_string(),
        workflow: "flow".to_string(),
        run_id: "run".to_string(),
        step: "c\nd".to_string(),
        attempt: 1,
        folder: "/e\u{200b}f\tg".to_string(),
        kind: codemason_types::WaitKind::Approval,
    };
    let line = "Job `a\\u{202e}b` waits for approval: step `c\\u{a}d` in /e\\u{200b}f\\u{9}g";
    assert_eq!(notice.message(), line);
}

#[tokio::test]
async fn it_disappears_when_answered_elsewhere() {
    let mut f = Fixture::new();
    let folder = job_folder(&json!({}));
    let run = wait_in_job(&f.app, "nightly", folder.path(), &approvals(&["a", "b"])).await;
    f.tick().await;
    assert_eq!(f.noticed().await.as_deref(), Some("a"));

    f.decide_elsewhere(&run, folder.path(), "a").await;
    f.app.read_session_map(Instant::now());
    assert_eq!(
        f.noticed().await.as_deref(),
        Some("b"),
        "the run still waits"
    );
    f.decide_elsewhere(&run, folder.path(), "b").await;
    f.app.read_session_map(Instant::now());
    assert_eq!(f.noticed().await, None);
}

/// Nothing tells an idle app of an answer in a shell, so it looks by itself.
#[tokio::test]
async fn the_app_looks_again_while_a_notice_is_shown() {
    let mut f = Fixture::new();
    f.app.sidebar.visible = false;
    let folder = job_folder(&json!({}));
    wait_in_job(&f.app, "nightly", folder.path(), &approvals(&["accept"])).await;
    f.tick().await;
    f.read_notices().await;
    assert!(!f.app.has_pending_work(), "it sleeps in between");
    let due = f.app.next_periodic_due().expect("another look");
    assert!(due <= Instant::now() + Duration::from_secs(10));

    f.app.dismiss_job_notice();
    f.tick().await;
    f.app.read_session_map(Instant::now());
    f.read_notices().await;
    assert_eq!(f.app.next_periodic_due(), None, "nothing is shown");
}

#[tokio::test]
async fn three_come_one_after_the_other() {
    let mut f = Fixture::new();
    let folder = job_folder(&json!({}));
    let steps = approvals(&["one", "two", "three"]);
    wait_in_job(&f.app, "nightly", folder.path(), &steps).await;
    f.tick().await;
    let mut seen = Vec::new();
    while let Some(step) = f.noticed().await {
        seen.push(step);
        assert!(seen.len() <= 3, "{seen:?}");
        f.app.dismiss_job_notice();
    }
    // The oldest wait first, as storage lists them.
    let approvals = f.app.storage.waiting_job_approvals().expect("read");
    let waiting: Vec<String> = approvals.into_iter().map(|it| it.step.step).collect();
    assert_eq!(seen, waiting);
    assert_eq!(seen.len(), 3);

    // Dismissed for as long as this app runs, whatever reads them again.
    f.tick().await;
    f.app.read_session_map(Instant::now());
    f.app.tui_event_lag.fetch_add(1, Ordering::Relaxed);
    assert_eq!(f.noticed().await, None);

    // Another app, or this one after a restart, shows them.
    f.app = make_app_with_storage(Arc::clone(&f.app.storage));
    f.lose_events();
    f.tick().await;
    assert_eq!(f.noticed().await, Some(seen[0].clone()));
}

/// The frontend counts the events that it has lost, and nobody sends them again.
#[tokio::test]
async fn a_lost_event_is_made_up_for() {
    let mut f = Fixture::new();
    let folder = job_folder(&json!({}));
    wait_in_job(&f.app, "nightly", folder.path(), &approvals(&["accept"])).await;
    f.lose_events();
    assert_eq!(f.noticed().await, None);
    f.app.tui_event_lag.fetch_add(3, Ordering::Relaxed);
    assert!(f.app.has_pending_work(), "a pass has to look");
    let processor = Arc::clone(&f.app.session_processor);
    let deadline = Instant::now() + Duration::from_secs(30);
    while f.app.job_notice().is_none() {
        assert!(Instant::now() < deadline, "never shown");
        tokio::time::sleep(Duration::from_millis(5)).await;
        f.app.housekeeping(&processor).await;
    }
}

/// The event can come long after its approval was answered.
#[tokio::test]
async fn a_late_event_shows_nothing() {
    let mut f = Fixture::new();
    f.app
        .handle_event(Event::JobApprovalWaiting {
            job: "app:nightly".to_string(),
            workflow: "flow".to_string(),
            run_id: "answered".to_string(),
            step: "accept".to_string(),
            attempt: 1,
            folder: "/project".to_string(),
            kind: codemason_types::WaitKind::Approval,
        })
        .await;
    assert_eq!(f.noticed().await, None);
}

#[tokio::test]
async fn it_shows_a_wait_from_before_the_start() {
    let folder = job_folder(&json!({}));
    let mut f = Fixture::new();
    wait_in_job(&f.app, "nightly", folder.path(), &approvals(&["accept"])).await;
    // The app that is started now has only the database.
    f.app = make_app_with_storage(Arc::clone(&f.app.storage));
    f.lose_events();
    assert_eq!(f.app.job_notice(), None);
    f.tick().await;
    assert_eq!(f.noticed().await.as_deref(), Some("accept"));
}

/// What waits in a run that a person started has its marks, and no notice.
#[tokio::test]
async fn a_run_started_by_hand_has_no_notice() {
    let mut f = Fixture::new();
    f.start_and_park(&approvals(&["accept"])).await;
    f.tick().await;
    assert_eq!(f.noticed().await, None);
}

#[tokio::test]
async fn approve_reject_cancel_and_resume_from_another_project() {
    let mut f = Fixture::new();
    let folder = job_folder(&json!({}));
    let flow = approvals(&["accept"]);
    let actions = [
        ("approve", approve(), WorkflowRunStatus::Completed),
        ("reject", reject(), WorkflowRunStatus::Failed),
        (
            "cancel",
            WorkflowPaneAction::Cancel,
            WorkflowRunStatus::Cancelled,
        ),
        (
            "resume",
            WorkflowPaneAction::Resume,
            WorkflowRunStatus::Completed,
        ),
    ];
    for (name, action, end) in actions {
        for typed in [false, true] {
            let id = format!("{name}-{typed}");
            let run = wait_in_job(&f.app, &id, folder.path(), &flow).await;
            if action == WorkflowPaneAction::Resume {
                interrupt(&f.app.storage, &run);
            }
            if typed {
                let reply = f.run(&format!("/workflow {name} {run}")).await;
                assert!(!reply.contains("belongs to"), "{name}: {reply}");
            } else {
                f.act_on(&run, action.clone()).await;
            }
            assert_eq!(f.ended(&run).await, end, "{id}");
            f.hear().await;
        }
    }
}

/// The run would go on under the rules of the open project.
#[tokio::test]
async fn a_run_that_a_person_started_stays_refused() {
    let mut f = Fixture::new();
    let run = f.start_and_park(&approvals(&["accept"])).await;
    let home = f.app.storage.workflow_run(&run).expect("read");
    let home = home.expect("the run").working_dir;
    let other = job_folder(&json!({}));
    f.app.session.directory = other.path().to_path_buf();
    f.app.go_to_workflow_run(&run);
    f.finish_reads().await;
    let actions = [approve(), reject(), WorkflowPaneAction::Cancel];
    let processor = Arc::clone(&f.app.session_processor);
    for action in actions {
        let view = f.app.workflow_pane.run.as_mut().expect("a run");
        assert!(!view.allows(&action), "{action:?}");
        // As it was drawn before the other project was chosen.
        view.own_folder = true;
        f.app.request_workflow_action(action);
        while f.app.workflow_action_running() {
            tokio::time::sleep(Duration::from_millis(5)).await;
            f.app.housekeeping(&processor).await;
        }
        let refusal = format!("This run belongs to {home}. Here it can only be viewed.");
        assert_eq!(f.app.workflow_pane.action_error, Some(refusal));
        f.finish_reads().await;
    }
    for verb in ["approve", "reject"] {
        let reply = f.run(&format!("/workflow {verb} {run}")).await;
        assert!(reply.contains("Run this command there."), "{reply}");
    }
    assert_eq!(f.status_of(&run), WorkflowRunStatus::Waiting);
    interrupt(&f.app.storage, &run);
    let reply = f.run(&format!("/workflow resume {run}")).await;
    assert!(reply.contains("Run this command there."), "{reply}");
    assert_eq!(f.status_of(&run), WorkflowRunStatus::Waiting);
}

#[tokio::test]
async fn an_approval_from_another_project_changes_no_rules() {
    // What the user's config, the open project and the folder of the job say about
    // commands, and whether the command runs. A project's file cannot allow anything,
    // so the open project allows it as its process does, with "Always" answers.
    let cases = [
        (commands("allow"), "allow", commands("deny"), false),
        (json!({}), "allow", json!({}), false),
        (commands("allow"), "deny", json!({}), true),
    ];
    for (user, open, job, runs) in cases {
        for typed in [false, true] {
            let mut f = Fixture::new();
            let own = f.temp.path().join(".config/codemason");
            std::fs::create_dir_all(&own).expect("folder");
            std::fs::write(own.join("codemason.json"), user.to_string()).expect("config");
            let config = f.temp.path().join(".codemason/codemason.json");
            std::fs::write(config, commands(open).to_string()).expect("config");
            let rules: Config = serde_json::from_value(commands(open)).expect("config");
            let mut checker = PermissionChecker::new(rules.permission);
            if open == "allow" {
                checker.record_always("bash:execute", "test");
                checker.record_always("bash:execute", "touch");
            }
            *f.app.session_processor.permission_checker.write() = checker;
            let folder = job_folder(&job);
            let workflow = accept_then_command();
            let run = wait_in_job(&f.app, "nightly", folder.path(), &workflow).await;
            f.lose_events();
            if typed {
                f.run(&format!("/workflow approve {run}")).await;
            } else {
                f.act_on(&run, approve()).await;
            }
            let end = f.ended(&run).await;
            let steps = f.app.storage.workflow_steps(&run).expect("steps");
            let case = format!("{user} {open} {job} {typed}: {steps:?}");
            assert_eq!(folder.path().join(MARKER).exists(), runs, "{case}");
            assert_eq!(end == WorkflowRunStatus::Completed, runs, "{case}");
            assert!(!f.temp.path().join(MARKER).exists(), "{case}");
            f.hear().await;
            assert_eq!(f.app.session.permission_queue.len(), 0, "nobody is asked");
        }
    }
}

#[tokio::test]
async fn after_the_job_was_deleted_it_can_be_answered() {
    let mut f = Fixture::new();
    let folder = job_folder(&json!({}));
    let run = wait_in_job(&f.app, "nightly", folder.path(), &approvals(&["accept"])).await;
    f.lose_events();
    assert!(f.app.storage.delete_app_job("nightly").expect("delete"));
    f.tick().await;
    assert_eq!(f.noticed().await.as_deref(), Some("accept"));

    f.act_on(&run, approve()).await;
    assert_eq!(f.ended(&run).await, WorkflowRunStatus::Completed);
    f.tick().await;
    assert_eq!(f.noticed().await, None);
    let open = f.app.storage.open_job_workflow_runs().expect("read");
    assert_eq!(open.len(), 0, "the run of the job is closed");
}

/// The command line works in its own folder only.
#[tokio::test]
async fn only_the_app_answers_from_another_folder() {
    let f = Fixture::with_app(app_with_session);
    let folder = job_folder(&json!({}));
    let run = wait_in_job(&f.app, "nightly", folder.path(), &approvals(&["accept"])).await;
    let processor = Arc::clone(&f.app.session_processor);
    let shell = WorkflowService::new(processor, f.temp.path().to_path_buf());
    let refused = shell.decide(&run, None, None, true, "", PromptMode::Never);
    let refused = refused.await.expect_err("another folder").to_string();
    assert!(refused.contains("Run this command there."), "{refused}");
    let report = shell.status(Some(&run)).await.expect("status");
    assert_eq!(report.status, DisplayStatus::Waiting);
}
