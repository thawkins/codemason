//! An app in an isolated project that runs real workflows, shared by the test
//! files about workflows.
//!
//! Including files opt in with `#![allow(unsafe_code)]`, as `slash_support`
//! asks.

#![allow(dead_code)]

use codemason_agent::event::Event;
use codemason_app_core::app::App;
use serde_json::{Value, json};
use tokio::sync::broadcast::Receiver;

#[path = "../slash_support/mod.rs"]
pub mod slash_support;
#[path = "../support/mod.rs"]
pub mod support;

use slash_support::{EnvGuard, app_with_session, enter_project, last_message};

/// The session [`app_with_session`] opens.
pub const SESSION: &str = "slash-support";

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
