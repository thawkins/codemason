//! What becomes of the team of a Team step when its run is stopped, lost, resumed
//! or deleted.

use std::time::Duration;

use codemason_agent::team::TeamStore;
use codemason_agent::workflow::team_step::TeamPart;
use codemason_agent::workflow::{DisplayStatus, RunEnd, RunHandle};
use codemason_storage::{WorkflowPartStatus, WorkflowStepStatus};
use serde_json::{Value, json};

#[path = "support/team_world.rs"]
mod team_world;
#[path = "support/workflow_world.rs"]
mod workflow_world;
use codemason_agent::team::MemberStatus;
use team_world::{
    Script, blueprint, call, gone, member, parts, team_of, team_world, wait, workflow,
};
use workflow_world::{HOLD, ScriptedReply, World, block_on, command, eventually, link};

/// The leader and a teammate of a run whose teammate is in a command that writes
/// `finished` when it is not stopped.
async fn working(change: impl FnOnce(&mut Value)) -> (World, RunHandle) {
    let (w, handle) = working_with(vec![wait(), wait()], change).await;
    // The leader too: it waits for the teammate.
    w.asked(2).await;
    (w, handle)
}

/// [`working`], with the replies of the leader given.
async fn working_with(
    leader: Vec<ScriptedReply>,
    change: impl FnOnce(&mut Value),
) -> (World, RunHandle) {
    let work = format!("touch started; {HOLD}; touch finished");
    let script = Script {
        leader,
        teammates: vec![("al", vec![call("Bash", &json!({ "command": work }))])],
        ..Default::default()
    };
    let allow = json!({ "permission": "bash:execute", "pattern": "**", "action": "allow" });
    let w = team_world(&json!({ "permission": [allow] }), script, 4);
    blueprint(&w, &json!([]), &json!([member("al", None)]));
    let mut workflow = workflow(&json!({}));
    change(&mut workflow);
    let handle = w.start(&workflow).await;
    eventually("the teammate works", || w.path("started").exists()).await;
    (w, handle)
}

/// The team of `run` is gone and its teammate does nothing more.
async fn is_stopped(w: &World, run: &str) {
    gone(w, run);
    teammate_stopped(w, run).await;
}

/// The teammate of `run` does nothing more, and no part of the run is open.
async fn teammate_stopped(w: &World, run: &str) {
    let asked = w.request_count();
    w.create("go");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!w.path("finished").exists(), "the teammate went on");
    assert_eq!(w.request_count(), asked);
    let open = |status| {
        matches!(
            status,
            WorkflowPartStatus::Running | WorkflowPartStatus::Pending
        )
    };
    let parts = parts(w, run);
    assert!(
        parts.len() > 1 && !parts.iter().any(|part| open(part.status)),
        "{parts:?}"
    );
}

#[test]
fn a_cancel_stops_the_leader_and_every_teammate_and_removes_the_team() {
    block_on(async {
        let (w, handle) = working(|_| {}).await;
        let run = handle.run_id.clone();
        let asked = std::time::Instant::now();
        w.service.cancel(&run).await.unwrap();
        assert_eq!(handle.wait().await, RunEnd::Cancelled);
        // A step that does not stop by itself is aborted after ten seconds.
        assert!(
            asked.elapsed() < Duration::from_secs(9),
            "the leader went on waiting"
        );
        is_stopped(&w, &run).await;
        let step = w.attempts(&run, "team").pop().unwrap();
        assert_eq!(step.status, WorkflowStepStatus::Cancelled);
    });
}

#[test]
fn the_time_limit_of_the_step_stops_the_team() {
    block_on(async {
        let limit = |flow: &mut Value| flow["steps"]["team"]["timeout_secs"] = json!(3);
        let (w, handle) = working(limit).await;
        let run = handle.run_id.clone();
        let end = handle.wait().await;
        assert!(matches!(end, RunEnd::Failed { .. }), "{end:?}");
        is_stopped(&w, &run).await;
        let reason = w.attempts(&run, "team").pop().unwrap().reason.unwrap();
        assert!(reason.contains("timed out"), "{reason}");
    });
}

#[test]
fn the_time_limit_of_the_run_stops_the_team() {
    block_on(async {
        let limit = |flow: &mut Value| flow["limits"] = json!({ "minutes": 1 });
        let (w, handle) = working(limit).await;
        let run = handle.run_id.clone();
        let used_up = "UPDATE workflow_runs SET active_ms = 60000";
        let changed = w.storage.conn_lock_for_test().unwrap().execute(used_up, []);
        assert_eq!(changed.unwrap(), 1);
        let reason = "time limit reached".to_string();
        assert_eq!(handle.wait().await, RunEnd::Failed { reason });
        is_stopped(&w, &run).await;
    });
}

#[test]
fn closing_the_app_stops_the_team() {
    block_on(async {
        let (w, handle) = working(|_| {}).await;
        let run = handle.run_id.clone();
        assert!(w.service.interrupt(&handle).await.unwrap());
        assert_eq!(handle.wait().await, RunEnd::LostOwnership);
        is_stopped(&w, &run).await;
        assert_eq!(w.status(&run).await, DisplayStatus::Interrupted);
    });
}

#[test]
fn a_lost_run_stops_its_team_and_stores_nothing() {
    block_on(async {
        let (w, handle) = working(|_| {}).await;
        let run = handle.run_id.clone();
        w.take_over(&run, "other", chrono::Utc::now().timestamp_millis());
        let stored = parts(&w, &run);
        assert_eq!(handle.wait().await, RunEnd::LostOwnership);
        gone(&w, &run);
        assert_eq!(parts(&w, &run), stored);
        assert_eq!(w.attempts(&run, "team")[0].exit, None);
        is_stopped(&w, &run).await;
    });
}

/// A team that a process left when it was killed: of `run`, or of a person.
fn left(w: &World, name: &str, run: Option<&str>) {
    let store = TeamStore::create(name, "lead", w.dir.path(), true).unwrap();
    let owner = run.map(str::to_string);
    TeamStore::update(&store.dir, |config| {
        config.workflow_run = owner;
        Ok(())
    })
    .unwrap();
}

fn teams(w: &World) -> Vec<String> {
    let dirs = std::fs::read_dir(w.path(".codemason/teams")).unwrap();
    let names = dirs.map(|dir| dir.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<_> = names.collect();
    names.sort();
    names
}

/// An interrupted run that left a team, beside two teams that are not its own.
async fn interrupted() -> (World, String) {
    let (w, handle) = working(|_| {}).await;
    let run = handle.run_id.clone();
    assert!(w.service.interrupt(&handle).await.unwrap());
    handle.wait().await;
    left(&w, "wf-left", Some(&run));
    left(&w, "wf-of-another-run", Some("another"));
    left(&w, "of-a-person", None);
    (w, run)
}

const OTHERS: [&str; 2] = ["of-a-person", "wf-of-another-run"];

#[test]
fn a_resume_removes_the_old_team_and_starts_a_new_one() {
    block_on(async {
        let (w, run) = interrupted().await;
        // The run keeps the teammates that the person saw at its start.
        blueprint(&w, &json!([]), &json!([member("zed", None)]));
        let mut events = w.events();
        let handle = w.resume(&run).await.unwrap();
        assert_eq!(handle.wait().await, RunEnd::Completed);
        assert_eq!(teams(&w), OTHERS);
        let removed =
            std::iter::from_fn(|| events.try_recv().ok()).filter_map(|event| match event {
                codemason_agent::event::Event::TeamCleanedUp { team_name, .. } => Some(team_name),
                _ => None,
            });
        let new = team_world::team_of(&run).replace("-1-1-", "-1-2-");
        assert_eq!(removed.collect::<Vec<_>>(), ["wf-left".to_string(), new]);
        let parts = w.storage.workflow_part_results(&run, "team", 2).unwrap();
        let names =
            parts
                .iter()
                .filter_map(|part| match serde_json::from_str(&part.item).unwrap() {
                    TeamPart::Teammate { name, .. } => Some(name),
                    TeamPart::Leader { .. } | TeamPart::Task { .. } => None,
                });
        assert_eq!(names.collect::<Vec<_>>(), ["al"]);
    });
}

#[test]
fn cancelling_an_interrupted_run_removes_its_team() {
    block_on(async {
        let (w, run) = interrupted().await;
        w.service.cancel(&run).await.unwrap();
        assert_eq!(teams(&w), OTHERS);
    });
}

#[test]
fn deleting_the_session_of_an_interrupted_run_removes_its_team() {
    block_on(async {
        let (w, run) = interrupted().await;
        let session = w.run(&run).run_session_id;
        w.processor
            .session_manager
            .delete_session(&session)
            .unwrap();
        assert_eq!(teams(&w), OTHERS);
    });
}

#[test]
fn a_repeat_starts_a_new_team() {
    block_on(async {
        let script = Script {
            leader: vec![wait(), team_world::done(), wait()],
            ..Default::default()
        };
        let w = team_world(&json!({}), script, 4);
        blueprint(&w, &json!([]), &json!([member("al", None)]));
        let mut workflow = workflow(&json!({}));
        workflow["steps"]["check"] = json!({
            "type": "check",
            "run": "test -f second || { touch second; false; }",
            "repeat": { "from": "team", "max_attempts": 2 },
        });
        workflow["links"] = json!([link("team", "done", "check")]);
        let handle = w.start(&workflow).await;
        let run = handle.run_id.clone();
        assert_eq!(handle.wait().await, RunEnd::Completed);
        let sessions: Vec<_> = (w.attempts(&run, "team").into_iter())
            .map(|step| step.session_id.unwrap())
            .collect();
        assert_eq!(sessions.len(), 2);
        assert_ne!(sessions[0], sessions[1]);
        assert_eq!(teams(&w), Vec::<String>::new());
    });
}

/// A step beside the team cannot be left waiting by it.
#[test]
fn a_step_beside_the_team_is_stopped_with_it() {
    block_on(async {
        let beside = |flow: &mut Value| flow["steps"]["beside"] = command(HOLD);
        let (w, handle) = working(beside).await;
        let run = handle.run_id.clone();
        w.service.cancel(&run).await.unwrap();
        assert_eq!(handle.wait().await, RunEnd::Cancelled);
        // `beside` is the first step by name, so the team has another name.
        assert_eq!(teams(&w), Vec::<String>::new());
    });
}

/// The folder of the team that the step of `w` made, if it is still there.
fn team_dir(w: &World) -> Option<std::path::PathBuf> {
    std::fs::read_dir(w.path(".codemason/teams"))
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .next()
}

/// A teammate that the leader has told to stop, while it is still in a command, is
/// stopped with its run: the command does not finish once the run is cancelled.
#[test]
fn a_teammate_told_to_stop_while_working_is_stopped_with_the_run() {
    block_on(async {
        let shutdown = call(
            "team_shutdown_teammate",
            &json!({ "team_name": "", "teammate": "al" }),
        );
        let (w, handle) = working_with(vec![shutdown, wait(), wait()], |_| {}).await;
        let run = handle.run_id.clone();
        let dir = team_dir(&w).expect("the team is there");
        eventually("the teammate is told to stop", || {
            TeamStore::load(&dir).is_ok_and(|store| {
                store
                    .config
                    .members
                    .iter()
                    .any(|m| m.status == MemberStatus::ShuttingDown)
            })
        })
        .await;
        w.service.cancel(&run).await.unwrap();
        assert_eq!(handle.wait().await, RunEnd::Cancelled);
        is_stopped(&w, &run).await;
    });
}

/// A team whose `config.json` cannot be read still has its teammate stopped and its
/// manager unbound when the run is cancelled.
#[test]
fn a_team_whose_config_cannot_be_read_still_stops_its_teammate() {
    block_on(async {
        let (w, handle) = working(|_| {}).await;
        let run = handle.run_id.clone();
        let dir = team_dir(&w).expect("the team is there");
        std::fs::write(dir.join("config.json"), "{ not json").expect("damage the config");
        w.service.cancel(&run).await.unwrap();
        assert_eq!(handle.wait().await, RunEnd::Cancelled);
        teammate_stopped(&w, &run).await;
        assert!(
            w.processor.team_managers.get(&team_of(&run)).is_none(),
            "the manager of the team is still bound"
        );
    });
}
