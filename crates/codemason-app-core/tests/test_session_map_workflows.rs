//! What the session map says about the steps of workflows that run in windows of their
//! own: each belongs to the session that its window was torn off from, once, whatever
//! session is selected.
#![allow(unsafe_code)]
#![cfg(test)]
// The env lock is held across the async test bodies on purpose.
#![allow(clippy::await_holding_lock)]
// The fixture owns the lock guard, so its futures stay on the test thread.
#![allow(clippy::future_not_send)]

use codemason_agent::event::Event;
use codemason_app_core::app::App;
use codemason_app_core::app::workflow_editor::Answer;
use codemason_app_core::session_map::{Snapshot, Waiting, Work};
use codemason_storage::WorkflowRunRow;
use serde_json::json;

use crate::test_session_map::{ALL, fresh, session};

#[path = "workflow_support/windows.rs"]
mod windows;
#[path = "workflow_support/mod.rs"]
mod workflow_support;

use windows::within;
use workflow_support::{ASKS, Fixture, SESSION, flow};

/// The permission requests that the view of session `id` holds.
fn requests(app: &App, id: &str) -> usize {
    let mut views = std::iter::once(&app.session).chain(app.background.iter());
    let view = views.find(|view| view.session_id.as_deref() == Some(id));
    view.expect("it is open").permission_queue.len()
}

/// The sessions that wait on `map`.
fn waiting(map: &Snapshot) -> Vec<&str> {
    let mut ids: Vec<&str> = map.waiting.iter().map(Waiting::session_id).collect();
    ids.sort_unstable();
    ids
}

/// Where `ids` are answered.
fn answered_in(app: &App, ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| app.answering_session(id)).collect()
}

impl Fixture {
    /// Runs the command of workflow `name`, which asks for permission, in a window torn off
    /// from the selected session, and waits until that session holds the request.
    async fn ask_in_a_window(&mut self, name: &str) -> WorkflowRunRow {
        let home = self.selected();
        let steps = json!({ "test": { "type": "command", "run": ASKS } });
        let mut workflow = flow(steps, json!([]));
        workflow["name"] = name.into();
        self.save(&workflow);
        self.app.edit_workflow(name.to_string());
        self.finish(None).await;
        let id = self.app.open_workflow_window();
        within(&mut self.app, id, App::run_edited_workflow);
        self.finish(Some(id)).await;
        within(&mut self.app, id, |app| {
            app.answer_workflow_question(Answer::Start);
        });
        self.finish(Some(id)).await;
        self.pump("the command asks", |app| requests(app, &home) == 1)
            .await;
        let run = self.app.storage.workflow_run(&self.newest_run());
        run.expect("read").expect("a run")
    }

    /// Has a step of `run` start the agent `child`, which asks for permission.
    async fn agent_asks(&mut self, run: &WorkflowRunRow, child: &str) {
        let starter = run.starter_session_id.clone().expect("a starter");
        for event in [
            Event::WorkflowRunUpdated {
                session_id: starter,
                run_id: run.id.clone(),
                run_session_id: run.run_session_id.clone(),
                workflow: run.name.clone(),
                step_id: Some("build".to_string()),
                step_session_id: Some(child.to_string()),
                status: "running".to_string(),
                message: None,
            },
            Event::SubagentStart {
                session_id: run.run_session_id.clone(),
                task_id: format!("task-{child}"),
                child_session_id: child.to_string(),
                agent: "general".to_string(),
                task: "build it".to_string(),
                background: false,
                detached: false,
            },
            Event::PermissionRequested {
                session_id: child.to_string(),
                request_id: format!("ask-{child}"),
                permission: "bash".to_string(),
                description: "Bash: echo hi".to_string(),
                options: vec![],
                tool_call: None,
                timeout_secs: None,
            },
        ] {
            self.app.handle_event(event).await;
        }
    }
}

#[tokio::test]
async fn steps_belong_to_the_session_of_their_window() {
    let mut f = Fixture::new();
    let folder = f.app.cwd_path.clone();
    let first = f.ask_in_a_window("one").await;
    let other = f.select_new_session_in(&folder);
    let second = f.ask_in_a_window("two").await;
    let selected = f.select_new_session_in(&folder);
    assert_ne!(first.id, second.id);

    // The commands have no card, so their sessions wait.
    let mut homes = [SESSION, other.as_str()];
    homes.sort_unstable();
    let map = fresh(&mut f.app, ALL);
    for id in homes {
        assert_eq!(session(&map, id).work, Work::NeedsPermission, "{id}");
        assert_eq!(session(&map, id).agents, [], "{id}");
    }
    assert_ne!(session(&map, &selected).work, Work::NeedsPermission);
    assert_eq!(waiting(&map), homes);
    f.app.count_waits();
    assert_eq!(f.app.session_map.needs_you(), 2);
    assert_eq!(answered_in(&f.app, &homes), homes);

    // An agent has one, and waits itself.
    f.agent_asks(&first, "agent-1").await;
    f.agent_asks(&second, "agent-2").await;
    let map = fresh(&mut f.app, ALL);
    let shown: Vec<(&str, &str, Work)> = map
        .projects
        .iter()
        .flat_map(|project| &project.sessions)
        .flat_map(|home| home.agents.iter().map(move |agent| (home, agent)))
        .map(|(home, agent)| {
            let id = agent.session_id.as_deref().expect("a session");
            (home.id.as_str(), id, agent.work)
        })
        .collect();
    assert_eq!(shown.len(), 2, "each once: {shown:?}");
    assert!(shown.contains(&(SESSION, "agent-1", Work::NeedsPermission)));
    assert!(shown.contains(&(&other, "agent-2", Work::NeedsPermission)));
    assert_eq!(map.counts.needs_you, 4);
    let agents = ["agent-1", "agent-2"];
    assert_eq!(answered_in(&f.app, &agents), [SESSION, &other]);
}

#[tokio::test]
async fn the_request_of_an_agent_is_not_that_of_its_session() {
    let mut f = Fixture::new();
    let run = f.ask_in_a_window("one").await;
    f.agent_asks(&run, "agent").await;
    f.app
        .session
        .permission_queue
        .retain(|request| request.session_id == "agent");
    let map = fresh(&mut f.app, ALL);
    assert_eq!(waiting(&map), ["agent"]);
    assert_ne!(session(&map, SESSION).work, Work::NeedsPermission);
}
