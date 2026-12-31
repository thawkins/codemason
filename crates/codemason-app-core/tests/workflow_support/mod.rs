//! An app in an isolated project that runs real workflows, shared by the test
//! files about workflows.
//!
//! Including files opt in with `#![allow(unsafe_code)]`, as `slash_support`
//! asks.

#![allow(dead_code)]

use std::time::{Duration, Instant};

use codemason_agent::event::Event;
use codemason_app_core::app::App;
use codemason_storage::{NewWorkflowRun, SessionKind, WorkflowStepStatus};
use serde_json::{Value, json};
use tokio::sync::broadcast::Receiver;

#[path = "../slash_support/mod.rs"]
pub mod slash_support;
#[path = "../support/mod.rs"]
pub mod support;

use slash_support::{EnvGuard, all_messages, app_with_session, enter_project, last_message};

/// The session [`app_with_session`] opens.
pub const SESSION: &str = "slash-support";

/// A command that needs permission.
pub const ASKS: &str = "test -d . && touch made-by-the-step";

/// An app in an isolated project. Fields drop in order, so the lock goes last.
pub struct Fixture {
    pub app: App,
    pub events: Receiver<Event>,
    _env: EnvGuard,
    pub temp: tempfile::TempDir,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl Fixture {
    /// An app whose focused session is [`SESSION`].
    pub fn new() -> Self {
        Self::with_app(app_with_session)
    }

    /// The app that `app` makes once the project is entered.
    pub fn with_app(app: impl FnOnce() -> App) -> Self {
        let (lock, env, temp) = enter_project(r#"{ "defaultAgent": "general" }"#);
        // The nearest such folder above is used, which would else be that of the
        // checkout around `target/temp`, with whatever workflows it has.
        std::fs::create_dir_all(temp.path().join(".codemason/workflows")).expect("folder");
        let app = app();
        Self {
            events: app.event_bus.subscribe(),
            app,
            _env: env,
            temp,
            _lock: lock,
        }
    }

    /// Writes `workflow` to the project's folder of workflows.
    pub fn save(&self, workflow: &Value) {
        let dir = self.temp.path().join(".codemason/workflows");
        std::fs::create_dir_all(&dir).expect("workflows folder");
        let name = workflow["name"].as_str().expect("name");
        std::fs::write(dir.join(format!("{name}.json")), workflow.to_string()).expect("workflow");
    }

    /// Runs a command and returns its reply.
    pub async fn run(&mut self, command: &str) -> String {
        self.app.execute_slash_command(command).await;
        last_message(&self.app)
    }

    /// The id of the run started last.
    pub fn newest_run(&self) -> String {
        let runs = self.app.storage.workflow_runs(1).expect("runs");
        runs.first().expect("a run").id.clone()
    }

    /// Gives the app the published events until `done`.
    pub async fn pump(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        while !done(&self.app) {
            let event = tokio::time::timeout(Duration::from_secs(60), self.events.recv())
                .await
                .unwrap_or_else(|_| panic!("never: {what}: {}", all_messages(&self.app)))
                .expect("event");
            self.app.handle_event(event).await;
        }
    }

    /// Starts `workflow` and waits until it has parked. Returns its id.
    pub async fn start_and_park(&mut self, workflow: &Value) -> String {
        self.save(workflow);
        let name = workflow["name"].as_str().expect("name");
        self.run(&format!("/workflow run {name}")).await;
        self.pump("the run waits", |app| {
            all_messages(app).contains("**waiting**")
        })
        .await;
        self.newest_run()
    }

    /// Stores an interrupted run whose step `build` never finished.
    pub fn interrupted_run(&self) -> String {
        let storage = &self.app.storage;
        let session = self
            .app
            .session_processor
            .session_manager
            .create_session_of_kind(self.temp.path().to_path_buf(), SessionKind::Workflow)
            .expect("run session");
        let run = NewWorkflowRun {
            id: "11112222-dead".to_string(),
            name: "flow".to_string(),
            source: approvals(&["accept"]).to_string(),
            inputs_json: "{}".to_string(),
            blueprints_json: None,
            working_dir: self.temp.path().display().to_string(),
            run_session_id: session.id,
            starter_session_id: Some(SESSION.to_string()),
        };
        storage.insert_workflow_run(&run, "gone", 1).expect("run");
        storage
            .start_workflow_step(
                &run.id,
                "gone",
                "build",
                WorkflowStepStatus::Running,
                true,
                1,
            )
            .expect("step");
        run.id
    }

    /// Refreshes the workflow pane until no read is on its way. Does not wait
    /// for the next one.
    pub async fn finish_reads(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            self.app.refresh_workflow_pane();
            if !self.app.workflow_pane.is_reading() {
                return;
            }
            assert!(Instant::now() < deadline, "the read never landed");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }
}

/// The workflow `flow` with these steps and links.
pub fn flow(steps: Value, links: Value) -> Value {
    json!({
        "version": 1,
        "name": "flow",
        "description": "A test flow",
        "roles": { "builder": { "agent": "general" } },
        "steps": steps,
        "links": links,
    })
}

/// A workflow that only asks for approvals, all at once.
pub fn approvals(steps: &[&str]) -> Value {
    let steps: serde_json::Map<String, Value> = steps
        .iter()
        .map(|id| {
            let step = json!({ "type": "approval", "message": format!("Is {id} fine?") });
            ((*id).to_string(), step)
        })
        .collect();
    flow(Value::Object(steps), json!([]))
}
