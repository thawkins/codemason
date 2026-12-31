//! What the session map says about workflows. The steps of one that runs in a window of
//! its own belong to the session that its window was torn off from, once, whatever
//! session is selected. A run that waits for an approval waits on the map, for its
//! session, until that is decided. A command that runs is work of the session.
#![allow(unsafe_code)]
#![cfg(test)]
// The env lock is held across the async test bodies on purpose.
#![allow(clippy::await_holding_lock)]
// The fixture owns the lock guard, so its futures stay on the test thread.
#![allow(clippy::future_not_send)]

use std::time::{Duration, Instant};

use codemason_agent::event::{Event, FinishReason};
use codemason_app_core::app::App;
use codemason_app_core::app::workflow_editor::Answer;
use codemason_app_core::session_map::{Filters, Snapshot, Waiting, Work};
use codemason_app_core::sessions_sidebar_state::refresh_if_dirty;
use codemason_app_core::workflow_pane::WorkflowPaneAction;
use codemason_storage::{NewWorkflowRun, WorkflowRunRow, WorkflowStepRow, WorkflowStepStatus};
use codemason_workflow::Exit;
use serde_json::json;

use crate::test_session_map::{ALL, edit, fresh, question, run_spec, session};
use crate::test_session_map_events::tick;

#[path = "workflow_support/windows.rs"]
mod windows;
#[path = "workflow_support/mod.rs"]
mod workflow_support;

use windows::within;
use workflow_support::{ASKS, Fixture, SESSION, approvals, flow};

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

    /// Handles events until one tells that the run `run` waits no more.
    async fn hear_that_none_waits(&mut self, run: &str) {
        self.pump("it waits no more", |app| {
            app.session_of_waiting_run(run).is_none()
        })
        .await;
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
                item: None,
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

/// The runs that wait for an approval on `map`, in the order in which it goes to them,
/// each with its session.
fn waiting_runs(map: &Snapshot) -> Vec<(&str, &str)> {
    let runs = map.waiting.iter().filter_map(|wait| match wait {
        Waiting::WorkflowRun { run_id, session_id } => Some((&**run_id, &**session_id)),
        _ => None,
    });
    runs.collect()
}

/// The runs that the card of session `id` says wait.
fn approvals_on_card<'a>(map: &'a Snapshot, id: &str) -> Vec<&'a str> {
    let approvals = session(map, id).approvals.iter();
    approvals.map(|it| it.run_id.as_str()).collect()
}

/// Reads the map as the next update does, and checks that its number is the one that the
/// title has with the map closed.
#[track_caller]
fn updated(app: &mut App) -> Snapshot {
    refresh_if_dirty(app);
    app.count_changed_waits();
    let counted = app.session_map.needs_you();
    app.filter_session_map(ALL, Instant::now());
    let map = app.session_map.snapshot.clone().expect("a map");
    assert_eq!(map.counts.needs_you, map.waiting.len());
    assert_eq!(counted, map.counts.needs_you, "the title says the same");
    Snapshot::clone(&map)
}

/// Stores the run `id` of session `starter` with an approval that waits since `ago`, as
/// another process or an earlier start of the app has left it.
fn stored_run(app: &App, id: &str, starter: Option<&str>, ago: Duration) {
    let run = NewWorkflowRun {
        id: id.to_string(),
        name: "flow".to_string(),
        source: approvals(&["accept"]).to_string(),
        inputs_json: "{}".to_string(),
        blueprints_json: None,
        working_dir: app.cwd_path.display().to_string(),
        run_session_id: format!("{id}-session"),
        starter_session_id: starter.map(ToString::to_string),
    };
    let since = chrono::Utc::now().timestamp_millis() - ago.as_millis() as i64;
    let storage = &app.storage;
    storage
        .insert_workflow_run(&run, "other", since)
        .expect("run");
    let waiting = WorkflowStepStatus::Waiting;
    let step = storage.start_workflow_step(id, "other", "accept", waiting, false, since);
    assert_eq!(step.expect("step"), Some(1));
}

/// The status event of a step in the session `step` of the run in `run-session`, which
/// session [`SESSION`] has started.
fn step_event(step: Option<&str>, status: &str) -> Event {
    Event::WorkflowRunUpdated {
        session_id: SESSION.to_string(),
        run_id: "run".to_string(),
        run_session_id: "run-session".to_string(),
        workflow: "flow".to_string(),
        step_id: step.map(|_| "build".to_string()),
        step_session_id: step.map(ToString::to_string),
        item: None,
        status: status.to_string(),
        message: None,
    }
}

#[tokio::test]
async fn a_run_waits_once_until_all_is_approved() {
    let mut f = Fixture::new();
    let run = f.start_and_park(&approvals(&["accept", "ship"])).await;
    f.pump("both steps wait", |app| {
        let steps = app.storage.workflow_steps(&run).expect("read");
        let is_waiting = |step: &&WorkflowStepRow| step.status == WorkflowStepStatus::Waiting;
        steps.iter().filter(is_waiting).count() == 2
    })
    .await;
    let map = updated(&mut f.app);
    assert_eq!(waiting_runs(&map), [(run.as_str(), SESSION)], "once");
    assert_eq!(map.waiting.len(), 1);
    assert_eq!(session(&map, SESSION).work, Work::NeedsApproval);
    assert_eq!(approvals_on_card(&map, SESSION), [run.as_str()]);

    // It is among those that need the person, and not among the idle ones.
    assert_eq!(map.counts.idle, 0);
    let only = |needs_you| Filters {
        needs_you,
        idle: !needs_you,
        working: false,
        waits_for_autofix: false,
        open_requests: false,
    };
    assert_eq!(fresh(&mut f.app, only(true)).projects.len(), 1);
    assert_eq!(fresh(&mut f.app, only(false)).projects.len(), 0);

    f.run(&format!("/workflow approve {run} accept")).await;
    assert_eq!(waiting_runs(&updated(&mut f.app)).len(), 1, "one is left");
    f.run(&format!("/workflow approve {run} ship")).await;
    f.hear_that_none_waits(&run).await;
    let map = updated(&mut f.app);
    assert_eq!(map.waiting, []);
    assert_ne!(session(&map, SESSION).work, Work::NeedsApproval);
    assert_eq!(approvals_on_card(&map, SESSION), [""; 0]);
}

/// The title says it with the map closed, and without a read by anything else.
#[tokio::test]
async fn a_refused_or_cancelled_run_waits_no_more() {
    for command in ["reject", "cancel"] {
        let mut f = Fixture::new();
        let run = f.start_and_park(&approvals(&["accept"])).await;
        f.app.sidebar.dirty = false;
        tick(&mut f.app).await;
        assert_eq!(f.app.session_map.needs_you(), 1, "{command}");
        f.run(&format!("/workflow {command} {run}")).await;
        f.hear_that_none_waits(&run).await;
        f.app.sidebar.dirty = false;
        tick(&mut f.app).await;
        assert_eq!(f.app.session_map.needs_you(), 0, "{command}");
        assert_eq!(updated(&mut f.app).waiting, [], "{command}");
    }
}

/// A decision made here on a run of another process. No event of it comes, and the map
/// is not read, so the title has to follow by itself.
#[tokio::test]
async fn the_title_follows_a_decision_for_another_process() {
    for in_pane in [false, true] {
        let mut f = Fixture::new();
        let run = f.start_and_park(&approvals(&["accept"])).await;
        let now = chrono::Utc::now().timestamp_millis();
        let claimed = f.app.storage.claim_workflow_run(&run, "other", now, 0);
        assert!(claimed.expect("claim").is_some());
        f.app.sidebar.dirty = false;
        tick(&mut f.app).await;
        assert_eq!(f.app.session_map.needs_you(), 1, "in the pane: {in_pane}");
        if in_pane {
            f.app.open_workflow_pane(Some(run.clone()));
            f.finish_reads().await;
            let accept = WorkflowPaneAction::Approve {
                step: "accept".to_string(),
                attempt: 1,
                note: String::new(),
            };
            f.app.request_workflow_action(accept);
            assert!(f.app.workflow_action_running());
            f.finish(None).await;
        } else {
            f.run(&format!("/workflow approve {run} accept")).await;
        }
        f.app.count_changed_waits();
        assert_eq!(f.app.session_map.needs_you(), 0, "in the pane: {in_pane}");
    }
}

/// A session whose last turn failed is shown whatever else it is, and says so.
#[tokio::test]
async fn a_failed_session_is_shown_while_a_run_of_it_waits() {
    let mut f = Fixture::new();
    let none = Filters {
        working: false,
        needs_you: false,
        waits_for_autofix: false,
        open_requests: false,
        idle: false,
    };
    stored_run(&f.app, "run", Some(SESSION), Duration::from_secs(60));
    f.app.sidebar.dirty = true;
    assert_eq!(fresh(&mut f.app, none).projects.len(), 0);
    for event in [
        Event::MessageStart {
            session_id: SESSION.to_string(),
            message_id: "m".to_string(),
        },
        Event::TurnFailed {
            session_id: SESSION.to_string(),
            message_id: "m".to_string(),
        },
        Event::MessageEnd {
            session_id: SESSION.to_string(),
            message_id: "m".to_string(),
            reason: FinishReason::Stop,
        },
    ] {
        f.app.handle_event(event).await;
    }
    let map = fresh(&mut f.app, none);
    assert_eq!(map.projects.len(), 1, "it is shown");
    let card = session(&map, SESSION);
    assert_eq!(card.work, Work::NeedsApproval);
    assert!(card.turn_failed);
}

/// Every wait of one session is reached, the longest first.
#[tokio::test]
async fn each_wait_of_a_session_is_reached() {
    let mut f = Fixture::new();
    let hour = Duration::from_secs(3600);
    stored_run(&f.app, "new-run", Some(SESSION), hour);
    stored_run(&f.app, "old-run", Some(SESSION), 2 * hour);
    f.app.session.questions.push(question(SESSION));
    f.app.sidebar.dirty = true;
    let map = updated(&mut f.app);
    assert_eq!(map.waiting.len(), 3);
    assert_eq!(approvals_on_card(&map, SESSION), ["old-run", "new-run"]);
    assert_eq!(session(&map, SESSION).work, Work::NeedsAnswer);

    for round in 0..2 {
        for run in ["old-run", "new-run"] {
            f.app.reveal_next_waiting();
            let asked = f.app.take_run_reveal_request();
            assert_eq!(asked.as_deref(), Some(run), "{round}");
            assert_eq!(f.app.take_reveal_request(), None, "{round}");
        }
        f.app.reveal_next_waiting();
        assert_eq!(f.app.take_run_reveal_request(), None, "{round}");
        let session = f.app.take_reveal_request();
        assert_eq!(session.as_deref(), Some(SESSION), "{round}");
    }
    // An update does not make another wait of the same one.
    f.app.reveal_next_waiting();
    assert!(f.app.take_run_reveal_request().is_some());
    updated(&mut f.app);
    f.app.reveal_next_waiting();
    let asked = f.app.take_run_reveal_request();
    assert_eq!(asked.as_deref(), Some("new-run"));
}

#[tokio::test]
async fn the_last_one_asked_for_counts() {
    let mut f = Fixture::new();
    f.app.request_run_reveal("run");
    f.app.request_reveal("a");
    assert_eq!(f.app.take_run_reveal_request(), None);
    assert_eq!(f.app.take_reveal_request().as_deref(), Some("a"));
    f.app.request_reveal("a");
    f.app.request_run_reveal("run");
    assert_eq!(f.app.take_reveal_request(), None);
    assert_eq!(f.app.take_run_reveal_request().as_deref(), Some("run"));
    assert_eq!(f.app.take_run_reveal_request(), None, "once");
}

/// No event tells of a run that waited before the app was started.
#[tokio::test]
async fn a_run_from_before_the_start_waits_since_then() {
    let mut f = Fixture::new();
    let folder = f.app.cwd_path.display().to_string();
    f.app
        .storage
        .create_session("stored", &folder)
        .expect("session");
    stored_run(&f.app, "run", Some("stored"), Duration::from_secs(3600));
    f.app.sidebar.dirty = true;
    let map = updated(&mut f.app);
    assert_eq!(waiting_runs(&map), [("run", "stored")]);
    let card = session(&map, "stored");
    assert_eq!(card.work, Work::NeedsApproval);
    for since in [card.since.expect("known"), card.approvals[0].since] {
        let minutes = since.elapsed().as_secs() / 60;
        assert!((59..=61).contains(&minutes), "{minutes}");
    }
    assert_eq!(
        f.app.session_of_waiting_run("run").as_deref(),
        Some("stored")
    );
}

/// Neither an archived session nor a run from the command line has a card.
#[tokio::test]
async fn a_run_without_a_card_is_counted_and_reached() {
    let mut f = Fixture::new();
    let folder = f.app.cwd_path.display().to_string();
    let storage = &f.app.storage;
    storage
        .create_session("archived", &folder)
        .expect("session");
    storage.archive_session("archived").expect("archive");
    let hour = Duration::from_secs(3600);
    stored_run(&f.app, "one", Some("archived"), 2 * hour);
    stored_run(&f.app, "two", None, hour);
    f.app.sidebar.dirty = true;
    let map = updated(&mut f.app);
    let mut cards = map.projects.iter().flat_map(|project| &project.sessions);
    assert!(cards.all(|card| card.approvals.is_empty()), "{map:?}");
    assert_eq!(
        waiting_runs(&map),
        [("one", "archived"), ("two", "two-session")]
    );
    for run in ["one", "two"] {
        f.app.reveal_next_waiting();
        assert_eq!(f.app.take_run_reveal_request().as_deref(), Some(run));
    }
    let to_select = ["one", "two", "gone"].map(|run| f.app.session_of_waiting_run(run));
    assert_eq!(to_select, [Some("archived".to_string()), None, None]);
}

#[tokio::test]
async fn a_decision_of_another_process_shows_with_the_next_update() {
    let mut f = Fixture::new();
    stored_run(&f.app, "run", Some(SESSION), Duration::ZERO);
    let read = |app: &mut App| {
        app.sidebar.dirty = false;
        app.read_session_map(Instant::now());
        app.session_map.needs_you()
    };
    assert_eq!(read(&mut f.app), 1);
    let storage = &f.app.storage;
    storage
        .decide_workflow_step("run", "accept", None, "approved", "", 0)
        .expect("decide");
    assert_eq!(read(&mut f.app), 0);
}

/// The run belongs to the session of its window, whatever is selected.
#[tokio::test]
async fn the_run_of_a_window_waits_for_its_session() {
    let mut f = Fixture::new();
    let folder = f.app.cwd_path.clone();
    f.open("release").await;
    let id = f.app.open_workflow_window();
    within(&mut f.app, id, App::run_edited_workflow);
    f.finish(Some(id)).await;
    within(&mut f.app, id, |app| {
        app.answer_workflow_question(Answer::Start);
    });
    f.finish(Some(id)).await;
    let run = f.newest_run();
    f.pump("it waits", |app| app.session_of_waiting_run(&run).is_some())
        .await;
    let selected = f.select_new_session_in(&folder);
    let map = updated(&mut f.app);
    assert_eq!(waiting_runs(&map), [(run.as_str(), SESSION)]);
    assert_eq!(approvals_on_card(&map, &selected), [""; 0]);

    // The window that has the run open is called, not the tab.
    f.finish(Some(id)).await;
    assert!(f.app.call_window_with_run(&run));
    assert!(!f.app.is_workflow_tab_wanted());
    let (called, request) = f.app.take_workflow_window_request().expect("a request");
    assert_eq!((called, request.gets_keyboard), (id, true));
    assert!(!f.app.call_window_with_run("another"));
}

/// A dry run starts nothing: the step that it stands at neither waits for the person nor
/// works, alone and beside a run that does wait.
#[tokio::test]
async fn a_dry_run_is_neither_a_wait_nor_work() {
    let steps = json!({
        "build": { "type": "agent", "role": "builder", "prompt": "Build it" },
        "accept": { "type": "approval", "message": "Fine?" },
    });
    let links = json!([{ "from": "build", "on": "done", "to": "accept" }]);
    let workflow = flow(steps, links);
    for has_run in [false, true] {
        let mut f = Fixture::new();
        let real: &[&str] = if has_run { &["real"] } else { &[] };
        for id in real {
            stored_run(&f.app, id, Some(SESSION), Duration::ZERO);
        }
        f.save(&workflow);
        f.app.edit_workflow("flow".to_string());
        f.finish(None).await;
        f.app.start_workflow_dry_run();
        for step in ["build", "accept"] {
            let document = f.app.workflow_editor.document.as_ref().expect("open");
            let dry_run = document.dry_run().expect("a dry run");
            assert_eq!(dry_run.run().open_steps(), [step]);
            let map = updated(&mut f.app);
            assert_eq!(map.waiting.len(), real.len(), "{step}");
            assert_eq!(approvals_on_card(&map, SESSION), real, "{step}");
            assert_eq!(map.counts.working, 0, "{step}");
            let work = if has_run {
                Work::NeedsApproval
            } else {
                Work::Idle
            };
            assert_eq!(session(&map, SESSION).work, work, "{step}");
            f.app.change_workflow_dry_run(|dry_run| {
                dry_run.choose(Exit::Done);
            });
        }
    }
}

/// What is typed about a run is lost only when another one is shown.
#[tokio::test]
async fn going_to_the_shown_run_keeps_the_note() {
    let mut f = Fixture::new();
    stored_run(&f.app, "one", Some(SESSION), Duration::ZERO);
    stored_run(&f.app, "two", Some(SESSION), Duration::ZERO);
    f.app.go_to_workflow_run("one");
    f.app.workflow_pane.note = "fine".to_string();
    assert!(f.app.take_workflow_tab_request().is_some());
    f.app.go_to_workflow_run("one");
    assert_eq!(f.app.workflow_pane.note, "fine");
    let request = f.app.take_workflow_tab_request().expect("a request");
    assert!(request.gets_keyboard);
    f.app.go_to_workflow_run("two");
    assert_eq!(f.app.workflow_pane.selected_run.as_deref(), Some("two"));
    assert_eq!(f.app.workflow_pane.note, "");
}

/// A session that works can have a run that waits, and both are said.
#[tokio::test]
async fn a_session_that_works_can_wait_too() {
    let mut f = Fixture::new();
    stored_run(&f.app, "run", Some(SESSION), Duration::ZERO);
    f.app.session.is_processing = true;
    f.app.sidebar.dirty = true;
    let map = updated(&mut f.app);
    assert_eq!(session(&map, SESSION).work, Work::Working);
    assert_eq!(approvals_on_card(&map, SESSION), ["run"]);
    assert_eq!((map.counts.working, map.counts.needs_you), (1, 1));
}

/// The agent `child` of session `above` has ended well.
fn completed(above: &str, task_id: &str, child: &str) -> Event {
    Event::SubagentComplete {
        session_id: above.to_string(),
        task_id: task_id.to_string(),
        child_session_id: child.to_string(),
        summary: "done".to_string(),
        success: true,
        duration_ms: 1,
        finish_reason: "stop".to_string(),
        status: "completed".to_string(),
        output_file: None,
    }
}

/// The agents of items have cards below the session of the run while they run; of those
/// that have ended the three newest stay.
#[tokio::test]
async fn running_items_have_cards_on_the_session_map() {
    let mut f = Fixture::new();
    let run = f.ask_in_a_window("one").await;
    let item_event = |number: u32, status: &str| Event::WorkflowRunUpdated {
        session_id: SESSION.to_string(),
        run_id: run.id.clone(),
        run_session_id: run.run_session_id.clone(),
        workflow: "flow".to_string(),
        step_id: Some("each".to_string()),
        step_session_id: Some(format!("item-{number}")),
        item: Some(number),
        status: status.to_string(),
        message: None,
    };
    for number in 1..=6 {
        f.app.handle_event(item_event(number, "running")).await;
        let start = Event::SubagentStart {
            session_id: run.run_session_id.clone(),
            task_id: format!("task-{number}"),
            child_session_id: format!("item-{number}"),
            agent: "general".to_string(),
            task: format!("look at item {number}"),
            background: false,
            detached: false,
        };
        f.app.handle_event(start).await;
    }
    let cards = |app: &mut App, work: Work| -> Vec<String> {
        let map = updated(app);
        let agents = session(&map, SESSION).agents.iter();
        let agents = agents.filter(|agent| agent.work == work);
        let mut ids: Vec<_> = agents
            .filter_map(|agent| agent.session_id.clone())
            .collect();
        ids.sort_unstable();
        ids
    };
    let all: Vec<String> = (1..=6).map(|number| format!("item-{number}")).collect();
    assert_eq!(cards(&mut f.app, Work::Working), all);

    for number in 1..=5 {
        let (task_id, child) = (format!("task-{number}"), format!("item-{number}"));
        let end = completed(&run.run_session_id, &task_id, &child);
        f.app.handle_event(end).await;
        f.app.handle_event(item_event(number, "done")).await;
    }
    assert_eq!(cards(&mut f.app, Work::Working), ["item-6"]);
    let newest = ["item-3", "item-4", "item-5"];
    assert_eq!(cards(&mut f.app, Work::Done), newest);

    // An agent that one of them started is there once, also when both have ended.
    let (task_id, child) = ("task-deep".to_string(), "deep".to_string());
    let start = Event::SubagentStart {
        session_id: "item-6".to_string(),
        task_id: task_id.clone(),
        child_session_id: child.clone(),
        agent: "general".to_string(),
        task: "look closer".to_string(),
        background: false,
        detached: false,
    };
    f.app.handle_event(start).await;
    assert_eq!(cards(&mut f.app, Work::Working), ["deep", "item-6"]);
    for (above, task_id, child) in [
        ("item-6".to_string(), task_id, child),
        (
            run.run_session_id.clone(),
            "task-6".to_string(),
            "item-6".to_string(),
        ),
    ] {
        f.app
            .handle_event(completed(&above, &task_id, &child))
            .await;
    }
    f.app.handle_event(item_event(6, "done")).await;
    assert_eq!(cards(&mut f.app, Work::Done), ["deep", "item-5", "item-6"]);
}

#[tokio::test]
async fn a_command_that_runs_is_work_of_the_session() {
    let mut f = Fixture::new();
    let work = |app: &mut App| session(&updated(app), SESSION).work;
    f.app.handle_event(step_event(None, "running")).await;
    assert_eq!(work(&mut f.app), Work::Idle, "no step runs");
    let step = Some("command");
    f.app.handle_event(step_event(step, "running")).await;
    let map = updated(&mut f.app);
    assert_eq!(session(&map, SESSION).work, Work::Working);
    assert!(session(&map, SESSION).since.is_some());
    assert_eq!((map.counts.working, map.counts.idle), (1, 0));
    f.app.handle_event(step_event(step, "done")).await;
    assert_eq!(work(&mut f.app), Work::Idle);

    // An agent has a card, which says so.
    f.app.handle_event(step_event(step, "running")).await;
    let agent = Event::SubagentStart {
        session_id: "run-session".to_string(),
        task_id: "task".to_string(),
        child_session_id: "command".to_string(),
        agent: "general".to_string(),
        task: "build it".to_string(),
        background: false,
        detached: false,
    };
    f.app.handle_event(agent).await;
    assert_eq!(work(&mut f.app), Work::Idle);

    // The time goes on when the session is no longer open.
    let step = Some("another command");
    f.app.handle_event(step_event(step, "running")).await;
    let since = session(&updated(&mut f.app), SESSION).since;
    assert!(since.is_some());
    let folder = f.app.cwd_path.clone();
    f.select_new_session_in(&folder);
    let at = f.app.background.position(SESSION).expect("open");
    f.app.background.remove(at);
    let map = updated(&mut f.app);
    assert_eq!(session(&map, SESSION).work, Work::Working);
    assert_eq!(session(&map, SESSION).since, since);
}

/// The answer to a command lets that go on, and not the spec run of the same session.
#[tokio::test]
async fn a_paused_spec_run_waits_beside_the_request_of_a_command() {
    let mut f = Fixture::new();
    let folder = f.app.cwd_path.clone();
    f.ask_in_a_window("one").await;
    f.select_new_session_in(&folder);
    let root = f.temp.path().to_path_buf();
    run_spec(&mut f.app, SESSION, &root, false).await;
    edit(&mut f.app, SESSION, |view| {
        view.is_processing = false;
        view.agent_halted = true;
    });
    let map = updated(&mut f.app);
    assert_eq!(session(&map, SESSION).work, Work::NeedsPermission);
    let session_id = SESSION.to_string();
    assert!(map.waiting.contains(&Waiting::SpecRun { session_id }));
    assert_eq!(map.waiting.len(), 2, "{:?}", map.waiting);

    // A question of its own is answered in the run, so that waits once.
    edit(&mut f.app, SESSION, |view| {
        view.questions.push(question(SESSION))
    });
    assert_eq!(updated(&mut f.app).waiting.len(), 1);
}

/// Whether a request is that of a command decides for whom it waits.
#[tokio::test]
async fn a_step_that_comes_or_goes_is_counted_without_a_pass() {
    let mut f = Fixture::new();
    f.ask_in_a_window("one").await;
    refresh_if_dirty(&mut f.app);
    f.app.count_changed_waits();
    assert_eq!(f.app.session_map.needs_you(), 1);
    let steps = std::mem::take(&mut f.app.workflow_steps);
    f.app.count_changed_waits();
    assert_eq!(f.app.session_map.needs_you(), 0, "nobody knows whose it is");
    f.app.workflow_steps = steps;
    f.app.count_changed_waits();
    assert_eq!(f.app.session_map.needs_you(), 1);
}
