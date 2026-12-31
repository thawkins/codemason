//! How much waits for the user, which the title of the session map says also while
//! nothing draws the map: kept up to date by the housekeeping, equal to the map's own
//! count, and without a read of storage.

use std::sync::Arc;
use std::time::Instant;

use codemason_agent::task::TaskStatus;
use codemason_agent::team::MemberStatus;
use codemason_app_core::app::{App, PlanApprovalState};
use codemason_app_core::sessions_sidebar_state::refresh_if_dirty;
use codemason_storage::{NewWorkflowRun, WorkflowStepStatus};

use crate::test_session_map::{
    ALL, add_team, app_with, bind, edit, finished, fresh, permission, question, run_spec, task,
    watch,
};
use crate::test_session_map_events::{loop_event, start_loop, tick};

#[path = "support/mod.rs"]
mod support;

/// Housekeeping whose polls ran a moment ago and are not due.
async fn tick_early(app: &mut App) {
    let processor = Arc::clone(&app.session_processor);
    app.jobs_last_poll = Instant::now();
    app.housekeeping(&processor).await;
}

/// What the title says, which has to be `wanted` and what a map says that is read now.
#[track_caller]
fn assert_waits(app: &mut App, wanted: usize, case: &str) {
    assert_eq!(app.session_map.needs_you(), wanted, "{case}");
    let map = fresh(app, ALL);
    assert_eq!(map.counts.needs_you, wanted, "{case}: on the map");
    assert_eq!(app.session_map.needs_you(), wanted, "{case}: after it");
}

/// An app whose map was never opened, with sessions `a` and `b` in the sidebar.
fn listed_app() -> (tempfile::TempDir, App) {
    let (temp, mut app) = app_with(&["a", "b"]);
    edit(&mut app, "a", |_| {});
    edit(&mut app, "b", |_| {});
    refresh_if_dirty(&mut app);
    (temp, app)
}

#[tokio::test]
async fn every_kind_of_wait_is_counted_as_on_the_map() {
    let plan = || PlanApprovalState {
        plan_text: "the plan".to_string(),
        anchor: None,
    };
    let (_temp, mut app) = listed_app();
    tick(&mut app).await;
    assert_waits(&mut app, 0, "nothing");

    edit(&mut app, "a", |view| {
        view.permission_queue.push_back(permission("a"));
    });
    tick(&mut app).await;
    assert_waits(&mut app, 1, "a permission");
    edit(&mut app, "a", |view| {
        view.permission_queue.clear();
        view.questions.push(question("a"));
        view.questions.push(question("a"));
    });
    tick(&mut app).await;
    assert_waits(&mut app, 1, "two questions of one session");
    edit(&mut app, "b", |view| {
        view.plan_approval_pending = Some(plan());
    });
    tick(&mut app).await;
    assert_waits(&mut app, 2, "and a plan");
    edit(&mut app, "a", |view| view.questions.clear());
    edit(&mut app, "b", |view| view.plan_approval_pending = None);
    tick(&mut app).await;
    assert_waits(&mut app, 0, "all answered");
}

#[tokio::test]
async fn agents_that_ask_are_counted_as_on_the_map() {
    let (_temp, mut app) = listed_app();
    let (_, mates) = add_team(&mut app, "a", &[("rev", MemberStatus::Working)]);
    let mate = mates[0].clone().expect("teammate session");
    app.active_tasks
        .push(task("b", "sub", "explore", TaskStatus::Running));
    app.sidebar.dirty = true;
    refresh_if_dirty(&mut app);
    edit(&mut app, "a", |view| view.questions.push(question(&mate)));
    edit(&mut app, "b", |view| {
        view.permission_queue.push_back(permission("sub"));
        view.questions.push(question("b"));
    });
    tick(&mut app).await;
    assert_waits(&mut app, 3, "a teammate, a sub-agent and a session");
}

/// An agent is found below its session in more than one way.
#[tokio::test]
async fn an_agent_at_any_depth_is_counted_as_on_the_map() {
    let (_temp, mut app) = listed_app();
    let (leader, mates) = add_team(&mut app, "a", &[("rev", MemberStatus::Working)]);
    let mate = mates[0].clone().expect("teammate session");
    app.sidebar.dirty = true;
    refresh_if_dirty(&mut app);
    for (parent, child) in [
        (leader.as_str(), "of-leader"),
        (mate.as_str(), "of-mate"),
        ("b", "sub"),
        ("sub", "sub-sub"),
        ("done", "of-done"),
        ("gone", "of-gone"),
    ] {
        let agent = task(parent, child, "explore", TaskStatus::Running);
        app.active_tasks.push(agent);
    }
    let done = finished("b", "done", "explore", TaskStatus::Completed);
    app.agents_history.push_front(done);
    // One that finished and is not in the history any more.
    app.subagent_parents
        .insert("gone".to_string(), "b".to_string());
    let askers = ["of-leader", "of-mate", "sub-sub", "of-done", "of-gone"];
    for asker in askers.into_iter().chain([leader.as_str()]) {
        edit(&mut app, "a", |view| view.questions = vec![question(asker)]);
        tick(&mut app).await;
        assert_waits(&mut app, 1, asker);
    }
    // The leader is gone, and its team is still listed, as after a restart.
    app.active_tasks.clear();
    app.subagent_parents.clear();
    edit(&mut app, "a", |view| view.questions = vec![question(&mate)]);
    tick(&mut app).await;
    assert_waits(&mut app, 1, "of a leader that crashed");
}

/// An agent can ask before it is known as one, and its question stays the same.
#[tokio::test]
async fn an_agent_counts_once_it_is_listed() {
    let (_temp, mut app) = listed_app();
    edit(&mut app, "a", |view| view.questions.push(question("sub")));
    tick(&mut app).await;
    assert_waits(&mut app, 0, "nobody knows it");
    let agent = task("a", "sub", "explore", TaskStatus::Running);
    app.active_tasks.push(agent);
    tick(&mut app).await;
    assert_waits(&mut app, 1, "it runs");
    app.active_tasks.clear();
    tick(&mut app).await;
    assert_waits(&mut app, 0, "it is gone");
}

/// An agent that ends goes from the end of the running ones to the start of the
/// finished ones, so all agents one after the other are the same as before.
#[tokio::test]
async fn an_agent_that_ends_with_its_request_queued_waits_no_more() {
    let (_temp, mut app) = listed_app();
    for child in ["first", "newest"] {
        let agent = task("a", child, "explore", TaskStatus::Running);
        app.active_tasks.push(agent);
    }
    edit(&mut app, "a", |view| {
        view.permission_queue.push_back(permission("newest"));
    });
    tick(&mut app).await;
    assert_waits(&mut app, 1, "it asks");
    app.active_tasks.pop();
    let done = finished("a", "newest", "explore", TaskStatus::Completed);
    app.agents_history.push_front(done);
    tick(&mut app).await;
    assert_waits(&mut app, 0, "it has ended");
}

#[tokio::test]
async fn runs_that_wait_are_counted_as_on_the_map() {
    let (temp, mut app) = listed_app();
    loop_event(&mut app, "a", "goal_reached", 3, None).await;
    tick(&mut app).await;
    assert_waits(&mut app, 1, "an ended loop");

    run_spec(&mut app, "b", temp.path(), false).await;
    tick(&mut app).await;
    assert_waits(&mut app, 1, "a spec run that works");
    edit(&mut app, "b", |view| {
        view.is_processing = false;
        view.agent_halted = true;
    });
    tick(&mut app).await;
    assert_waits(&mut app, 2, "a halted one");
    edit(&mut app, "b", |view| view.questions.push(question("b")));
    tick(&mut app).await;
    assert_waits(&mut app, 2, "a halted one that asks waits once");

    app.acknowledge_loop("a");
    tick(&mut app).await;
    assert_waits(&mut app, 1, "the loop is acknowledged");
}

#[tokio::test]
async fn a_paused_request_is_counted_as_on_the_map() {
    let (_temp, mut app) = listed_app();
    for id in ["a", "b"] {
        let bound = bind(&app, id, 1, "feat/one");
        watch(&app, &bound, "{}");
        app.storage.set_autofix_paused(id, true).expect("pause");
    }
    app.sidebar.dirty = true;
    refresh_if_dirty(&mut app);
    tick(&mut app).await;
    assert_waits(&mut app, 1, "one request of two sessions");
}

/// A session can ask before the sidebar lists it, and nothing may happen after that.
#[tokio::test]
async fn a_session_counts_as_soon_as_it_is_listed() {
    let (_temp, mut app) = listed_app();
    app.storage.create_session("c", "/work/app").expect("new");
    edit(&mut app, "c", |view| view.questions.push(question("c")));
    tick(&mut app).await;
    app.sidebar.dirty = true;
    refresh_if_dirty(&mut app);
    assert_waits(&mut app, 1, "without another pass");
}

/// What is listed can change without a question that comes or goes.
#[tokio::test]
async fn every_pass_counts_anew() {
    let (_temp, mut app) = listed_app();
    edit(&mut app, "a", |view| view.questions.push(question("a")));
    tick(&mut app).await;
    assert_eq!(app.session_map.needs_you(), 1);
    let project = app.sidebar.groups[0].project_id.clone();
    app.sidebar.hidden.insert(project);
    tick(&mut app).await;
    assert_eq!(app.session_map.needs_you(), 0, "its project is hidden");
}

/// The window can sleep after the last event, so that no later pass would notice it.
#[tokio::test]
async fn a_change_between_two_passes_is_counted() {
    let (_temp, mut app) = listed_app();
    tick(&mut app).await;
    edit(&mut app, "a", |view| view.questions.push(question("a")));
    tick_early(&mut app).await;
    assert_waits(&mut app, 1, "it asks");
    // As many questions as before, but of two sessions.
    edit(&mut app, "a", |view| view.questions.push(question("a")));
    tick_early(&mut app).await;
    edit(&mut app, "a", |view| drop(view.questions.pop()));
    edit(&mut app, "b", |view| view.questions.push(question("b")));
    tick_early(&mut app).await;
    assert_waits(&mut app, 2, "another one asks");
}

#[tokio::test]
async fn counting_reads_no_storage() {
    let (_temp, mut app) = listed_app();
    edit(&mut app, "a", |view| view.questions.push(question("a")));
    // Storage has changed, and the sidebar has not read it.
    app.storage.create_session("c", "/work/app").expect("new");
    edit(&mut app, "c", |view| view.questions.push(question("c")));
    app.sidebar.dirty = true;
    app.sidebar.teams_dirty = true;
    tick(&mut app).await;
    assert_eq!(app.session_map.needs_you(), 1, "of the sessions listed");
    assert!(app.sidebar.dirty && app.sidebar.teams_dirty, "left alone");
    assert!(app.session_map.snapshot.is_none(), "the map is not read");
}

/// Stores the run `id` of session `starter` with an approval that waits.
fn waiting_run(app: &App, id: &str, starter: &str) {
    let run = NewWorkflowRun {
        id: id.to_string(),
        name: "flow".to_string(),
        source: "{}".to_string(),
        inputs_json: "{}".to_string(),
        blueprints_json: None,
        working_dir: "/work/app".to_string(),
        run_session_id: format!("{id}-session"),
        starter_session_id: Some(starter.to_string()),
    };
    let storage = &app.storage;
    storage.insert_workflow_run(&run, "a", 1).expect("run");
    let waiting = WorkflowStepStatus::Waiting;
    let step = storage.start_workflow_step(id, "a", "accept", waiting, false, 1);
    step.expect("step");
}

/// What a housekeeping pass pays for the number. By hand, in a release build:
/// `cargo nextest run --release -p codemason-app-core --run-ignored only -E
/// 'test(the_count_of_a_hundred)' --success-output immediate`
#[tokio::test]
#[ignore = "a time, which is only meaningful in a release build"]
async fn the_count_of_a_hundred_sessions() {
    let ids: Vec<String> = (0..100).map(|n| format!("s{n}")).collect();
    let names: Vec<&str> = ids.iter().map(String::as_str).collect();
    let (_temp, mut app) = app_with(&names);
    for (n, id) in ids.iter().enumerate() {
        bind(&app, id, n as u64 + 1, &format!("feat/{n}"));
        for sub in 0..2 {
            let child = format!("{id}-{sub}");
            app.active_tasks
                .push(task(id, &child, "explore", TaskStatus::Running));
        }
    }
    for id in &ids[..10] {
        start_loop(&app, id, "goal").await;
    }
    refresh_if_dirty(&mut app);
    let agents: Vec<String> = ids.iter().map(|id| format!("{id}-0")).collect();
    for (asking, askers, runs, what) in [
        (0, &ids, 0, "sessions"),
        (1, &ids, 0, "sessions"),
        (20, &ids, 0, "sessions"),
        (1, &agents, 0, "agents"),
        (20, &agents, 0, "agents"),
        (20, &ids, 20, "sessions and 20 runs"),
    ] {
        for (n, id) in ids.iter().take(runs).enumerate() {
            waiting_run(&app, &format!("run-{n}"), id);
        }
        app.sidebar.dirty = true;
        refresh_if_dirty(&mut app);
        for (n, id) in ids.iter().take(20).enumerate() {
            let asks = (n < asking).then(|| question(&askers[n]));
            edit(&mut app, id, |view| {
                view.questions = asks.into_iter().collect()
            });
        }
        for (pass, count) in [
            ("a change", App::count_waits as fn(&mut App)),
            ("no change", App::count_changed_waits),
        ] {
            let mut times: Vec<_> = (0..200)
                .map(|_| {
                    let start = Instant::now();
                    count(&mut app);
                    start.elapsed()
                })
                .collect();
            times.sort_unstable();
            assert_eq!(app.session_map.needs_you(), asking + runs);
            println!(
                "{asking} {what} waiting, {pass}: median {:?}, 95% below {:?}, worst {:?}",
                times[100], times[190], times[199]
            );
        }
    }
}
