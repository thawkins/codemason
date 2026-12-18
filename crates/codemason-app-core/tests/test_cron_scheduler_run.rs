//! A due scheduled run opens a session of its own (spec `agentchron` T-010).
//!
//! The scheduler is the only path that fires a run without the user pressing
//! **Run now**, so it is the one that has to be proved end to end: a repeating
//! event that has come due must reach `spawn_in_session`, which means the
//! `cron` session exists afterwards, titled with the event id and with no
//! parent (so the Sessions pane lists it).

//! Env mutation is `unsafe` in edition 2024 and the workspace denies
//! `unsafe_code`, so this target opts back in for the isolation harness; that
//! harness holds a process-global mutex across the async body, so
//! `clippy::await_holding_lock` is allowed too.
#![allow(unsafe_code)]
#![cfg(test)]
#![allow(clippy::await_holding_lock)]

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use codemason_types::{CronEvent, CronSchedule};

mod slash_support;
mod support;

/// Fire a repeating event that is already due and wait for its session.
///
/// The wait is on the session row rather than on the event's `next_due`: the
/// session is created before the run is launched, so its presence is the
/// scheduler having reached the spawn at all, which is exactly what "the
/// schedule does not start" fails to do.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_cron_scheduler_fire_opens_a_cron_session() {
    let (_guard, _env, temp) = slash_support::enter_project(r#"{ "defaultAgent": "general" }"#);
    let mut app = slash_support::app_with_session();
    // The run needs an `AgentManager` to launch into; without one the spawn
    // fails and the session is deleted again, which is a different failure
    // from the scheduler never firing.
    support::attach_leader_runtime(&mut app);

    let storage = Arc::clone(&app.storage);
    let due = Utc::now() - chrono::Duration::seconds(60);
    storage
        .insert_cron_event(&CronEvent::new(
            "nightly-report".to_string(),
            "general".to_string(),
            "write the report".to_string(),
            CronSchedule::repeat_from(due, 3600),
            "every 1h".to_string(),
            due,
        ))
        .expect("insert the due event");

    let handle = codemason_app_core::app::cron::start_cron_scheduler(
        Arc::clone(&storage),
        Arc::clone(&app.session_processor),
        app.cwd_path.clone(),
    );

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut ids = HashSet::new();
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
        ids = storage.cron_session_ids().expect("read the cron sessions");
        if !ids.is_empty() {
            break;
        }
    }
    handle.stop();

    assert!(
        !ids.is_empty(),
        "a due scheduled run must open a cron session"
    );
    let id = ids.into_iter().next().expect("one cron session");
    let row = storage
        .get_session(&id)
        .expect("read the session")
        .expect("the session row");
    assert_eq!(
        row.title, "nightly-report",
        "the run is titled with the event id"
    );
    assert!(
        row.parent_id.is_none(),
        "a scheduled run is nobody's child, so the Sessions pane lists it"
    );
    drop(temp);
}

/// A repeating event fires again on its next interval, without the user
/// pressing **Run now**.
///
/// This is the other half of the same contract: the loop must come back once
/// the run it started is no longer running (FR-012). The event repeats every
/// second and the scheduler ticks every 50 ms; the run is bounded at five
/// seconds so "no longer running" always arrives inside the wait, whichever
/// way the fixture's unregistered model ends.
///
/// A fire is a `success` line in the execution log, not a `last_fired` change:
/// a cycle the guard skips writes `skipped` and advances `last_fired` too, so
/// counting runs started is what this asserts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_cron_scheduler_fires_a_repeating_event_again() {
    let (_guard, _env, temp) = slash_support::enter_project(r#"{ "defaultAgent": "general" }"#);
    let mut app = slash_support::app_with_session();
    support::attach_runtime(&mut app, 5);

    let storage = Arc::clone(&app.storage);
    let due = Utc::now() - chrono::Duration::seconds(1);
    storage
        .insert_cron_event(&CronEvent::new(
            "tick-tock".to_string(),
            "general".to_string(),
            "count a second".to_string(),
            CronSchedule::repeat_from(due, 1),
            "every 1s".to_string(),
            due,
        ))
        .expect("insert the due event");

    let handle = codemason_app_core::app::cron::start_cron_scheduler_every(
        Arc::clone(&storage),
        Arc::clone(&app.session_processor),
        app.cwd_path.clone(),
        Duration::from_millis(50),
    );

    let deadline = Instant::now() + Duration::from_secs(30);
    let mut fired = 0;
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
        fired = codemason_tools_core::cron_log::read_cron_log(&app.cwd_path, Some("tick-tock"))
            .iter()
            .filter(|entry| entry.outcome == "success")
            .count();
        if fired > 1 {
            break;
        }
    }
    handle.stop();

    assert!(
        fired > 1,
        "a repeating schedule must start a run on every interval, not only once \
         (saw {fired} run(s))"
    );
    // One session, restarted: the schedule's runs are one job, so they are one
    // row the user opens, not a row per run.
    let ids = storage.cron_session_ids().expect("read the cron sessions");
    assert_eq!(
        ids.len(),
        1,
        "a repeating schedule restarts its own session instead of opening one \
         per run, got {ids:?}"
    );
    // The schedule stays live: an event left disabled, or one whose next_due
    // stops coming round, is what a person has to press Run now for.
    let row = storage
        .get_cron_event("tick-tock")
        .expect("read the event")
        .expect("the event row");
    assert!(row.enabled, "a repeating event stays enabled after firing");
    let next_due = chrono::DateTime::parse_from_rfc3339(&row.next_due).expect("next_due is a time");
    let last_fired =
        chrono::DateTime::parse_from_rfc3339(&row.last_fired.expect("the event fired"))
            .expect("last_fired is a time");
    assert!(
        next_due > last_fired,
        "the next run comes after the one that just fired, got {} after {}",
        row.next_due,
        last_fired
    );
    drop(temp);
}

/// A fire restarts the session the schedule already has, from an empty history.
///
/// The run that comes round every hour is the same job: a session per fire litters
/// the Sessions pane with a row per run, and carrying the previous run's
/// transcript into the next one pays for that history in every request. So the
/// session is kept - same id, same title - and its history is deleted before the
/// run is spawned.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_cron_scheduler_restarts_its_session_from_an_empty_history() {
    use codemason_agent::message::Message;

    let (_guard, _env, temp) = slash_support::enter_project(r#"{ "defaultAgent": "general" }"#);
    let mut app = slash_support::app_with_session();
    support::attach_runtime(&mut app, 5);
    let storage = Arc::clone(&app.storage);

    // The session an earlier fire opened, titled with the event id, holding the
    // transcript that run left behind.
    let session = "nightly-report-run-0001";
    storage
        .create_session_with(
            session,
            &temp.path().display().to_string(),
            None,
            codemason_storage::SessionKind::Cron,
        )
        .expect("the schedule's session");
    storage
        .update_session(session, "nightly-report")
        .expect("title the session with the event id");
    let seeded = Message::user_text(session, "the report that was already written");
    let seeded_id = seeded.id.clone();
    storage
        .create_message(&seeded)
        .expect("seed the previous run's history");
    assert_eq!(
        storage.get_messages(session).expect("stored").len(),
        1,
        "the seeded history is there to be cleared"
    );

    let due = Utc::now() - chrono::Duration::seconds(60);
    storage
        .insert_cron_event(&CronEvent::new(
            "nightly-report".to_string(),
            "general".to_string(),
            "write the report".to_string(),
            CronSchedule::repeat_from(due, 3600),
            "every 1h".to_string(),
            due,
        ))
        .expect("insert the due event");

    let handle = codemason_app_core::app::cron::start_cron_scheduler(
        Arc::clone(&storage),
        Arc::clone(&app.session_processor),
        app.cwd_path.clone(),
    );

    // Nothing removes that message except a fire restarting this session, so its
    // disappearance is the scheduler having reused the row rather than opened one.
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut remaining = Vec::new();
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
        remaining = storage.get_messages(session).expect("read the history");
        if !remaining.iter().any(|message| message.id == seeded_id) {
            break;
        }
    }
    handle.stop();

    assert!(
        !remaining.iter().any(|message| message.id == seeded_id),
        "the previous run's transcript must be cleared before the run restarts \
         (saw {} message(s) still there)",
        remaining.len()
    );
    // The same row, not a second one: a new session per fire is the behaviour
    // this replaces.
    let ids = storage.cron_session_ids().expect("read the cron sessions");
    assert_eq!(
        ids,
        HashSet::from([session.to_string()]),
        "the fire must restart the event's session, not open another"
    );
    let row = storage
        .get_session(session)
        .expect("read the session")
        .expect("the session row");
    assert_eq!(
        row.title, "nightly-report",
        "the restarted session keeps the event id as its title"
    );
    drop(temp);
}

/// A run created to keep its session's history keeps it across a fire.
///
/// The option is the stored choice, so the same scheduler path has to leave the
/// transcript alone for an event that asked to keep it: a job that builds on its
/// own earlier findings is what the other setting exists for, and it is worth
/// nothing if the next fire deletes what the last one wrote.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_cron_scheduler_keeps_the_history_of_a_run_that_asked_for_it() {
    use codemason_agent::message::Message;

    let (_guard, _env, temp) = slash_support::enter_project(r#"{ "defaultAgent": "general" }"#);
    let mut app = slash_support::app_with_session();
    support::attach_runtime(&mut app, 5);
    let storage = Arc::clone(&app.storage);

    // The session an earlier fire opened, with the finding that run recorded.
    let session = "digest-run-0001";
    storage
        .create_session_with(
            session,
            &temp.path().display().to_string(),
            None,
            codemason_storage::SessionKind::Cron,
        )
        .expect("the schedule's session");
    storage
        .update_session(session, "digest")
        .expect("title the session with the event id");
    let seeded = Message::user_text(session, "the finding the last run recorded");
    let seeded_id = seeded.id.clone();
    storage
        .create_message(&seeded)
        .expect("seed the previous run's history");

    let due = Utc::now() - chrono::Duration::seconds(60);
    let mut event = CronEvent::new(
        "digest".to_string(),
        "general".to_string(),
        "add to the digest".to_string(),
        CronSchedule::repeat_from(due, 3600),
        "every 1h".to_string(),
        due,
    );
    event.reset_session = false;
    storage
        .insert_cron_event(&event)
        .expect("insert the due event");

    let handle = codemason_app_core::app::cron::start_cron_scheduler(
        Arc::clone(&storage),
        Arc::clone(&app.session_processor),
        app.cwd_path.clone(),
    );

    // A fire is a `success` line in the execution log; waiting for one is how the
    // test knows the scheduler reached the spawn rather than never running.
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut fired = 0;
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
        fired = codemason_tools_core::cron_log::read_cron_log(&app.cwd_path, Some("digest"))
            .iter()
            .filter(|entry| entry.outcome == "success")
            .count();
        if fired > 0 {
            break;
        }
    }
    handle.stop();

    assert_eq!(fired, 1, "the due run must have started");
    let remaining = storage.get_messages(session).expect("read the history");
    assert!(
        remaining.iter().any(|message| message.id == seeded_id),
        "a run set to keep its session must not delete the history it continues \
         (saw {} message(s))",
        remaining.len()
    );
    let ids = storage.cron_session_ids().expect("read the cron sessions");
    assert_eq!(
        ids,
        HashSet::from([session.to_string()]),
        "the run continues the event's own session"
    );
    drop(temp);
}

/// **Run now** refuses to restart a session a run is still executing in.
///
/// The restart deletes the session's history, and a run that is executing is
/// writing it - wiping it would leave that run's own transcript torn in half. The
/// schedule's own tick never gets here (FR-012 skips the cycle while the previous
/// run executes), so this is the manual path's guard, and it says why rather than
/// quietly doing nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_cron_run_now_refuses_to_restart_a_session_a_run_is_writing() {
    use codemason_agent::message::Message;
    use codemason_agent::task::{ReportStatus, TaskEntry, TaskStatus};

    let (_guard, _env, temp) = slash_support::enter_project(r#"{ "defaultAgent": "general" }"#);
    let mut app = slash_support::app_with_session();
    support::attach_runtime(&mut app, 5);
    let storage = Arc::clone(&app.storage);

    // The schedule's session, holding the history the run is writing right now.
    let session = "nightly-report-run-0002";
    storage
        .create_session_with(
            session,
            &temp.path().display().to_string(),
            None,
            codemason_storage::SessionKind::Cron,
        )
        .expect("the schedule's session");
    storage
        .update_session(session, "nightly-report")
        .expect("title the session with the event id");
    storage
        .create_message(&Message::user_text(session, "the report being written"))
        .expect("seed the running history");

    let due = Utc::now() + chrono::Duration::seconds(3600);
    storage
        .insert_cron_event(&CronEvent::new(
            "nightly-report".to_string(),
            "general".to_string(),
            "write the report".to_string(),
            CronSchedule::repeat_from(due, 3600),
            "every 1h".to_string(),
            due,
        ))
        .expect("insert the event");

    let manager = app
        .session_processor
        .agent_manager
        .get()
        .expect("a runtime")
        .clone();
    let _flag = manager.insert_task_for_test(TaskEntry {
        id: "nightly-report-run-task".to_string(),
        parent_session_id: "cron-scheduler".to_string(),
        child_session_id: session.to_string(),
        agent_name: "general".to_string(),
        task_prompt: "write the report".to_string(),
        model: None,
        background: true,
        detached: false,
        status: TaskStatus::Running,
        result: None,
        error: None,
        created_at: Utc::now(),
        completed_at: None,
        reported: false,
        waiter_count: 0,
        output_file: None,
        report_status: ReportStatus::default(),
        time_bound_secs: None,
    });

    let error = app
        .cron_run_now("nightly-report")
        .await
        .expect_err("a run is executing in the session, so it must not restart it");
    assert!(
        error.contains("still executing"),
        "the refusal names the reason, got: {error}"
    );
    assert_eq!(
        storage.get_messages(session).expect("stored").len(),
        1,
        "the history a running run is writing is left alone"
    );
    drop(temp);
}

/// The no-double-fire guard's own question, status by status (FR-012).
///
/// The guard may hold the cycle only while the previous run is *executing*. A
/// `Suspended` run is parked - nothing ends or resumes it on its own - so
/// counting it as executing stops the schedule for good while `next_due` keeps
/// advancing, which reads as a schedule that never fires again. Every status is
/// named here so a new one cannot be classified by accident.
#[test]
fn test_still_executing_names_the_runs_that_hold_the_cycle() {
    use codemason_agent::task::TaskStatus;

    let cases = [
        (TaskStatus::Running, true),
        (TaskStatus::Terminating, true),
        (TaskStatus::Suspended, false),
        (TaskStatus::Completed, false),
        (TaskStatus::Failed, false),
        (TaskStatus::Cancelled, false),
        (TaskStatus::TimedOut, false),
    ];
    for (status, expected) in cases {
        assert_eq!(
            codemason_app_core::app::cron::still_executing(&status),
            expected,
            "{status:?} must {} the cycle",
            if expected { "hold" } else { "release" }
        );
    }
}

/// **Run now** on a schedule whose session is already running a turn is
/// refused, even when the schedule keeps its session.
///
/// The free/busy check used to sit inside the optional reset, so a
/// `--keep-session` event had none at all and two fires could each decide the
/// session was free and then start a turn in it, interleaving transcript writes
/// and overwriting its suspension flag. The reservation is taken before the
/// decision and held across the launch, so the second fire is refused wherever
/// the first one is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_cron_run_now_is_refused_while_the_schedule_is_running() {
    let (_guard, _env, temp) = slash_support::enter_project(r#"{ "defaultAgent": "general" }"#);
    let mut app = slash_support::app_with_session();
    let manager = support::attach_runtime(&mut app, 5);

    let storage = Arc::clone(&app.storage);
    let mut event = CronEvent::new(
        "hourly".to_string(),
        "general".to_string(),
        "count the hour".to_string(),
        CronSchedule::repeat_now(3600),
        "every 1h".to_string(),
        Utc::now(),
    );
    // Keep-session: the fire resets nothing, so the session's reservation is the
    // only thing that can refuse a second turn in it.
    event.reset_session = false;
    storage.insert_cron_event(&event).expect("insert the event");
    storage
        .create_session_with(
            "hourly-run",
            "/nonexistent/cron",
            None,
            codemason_storage::SessionKind::Cron,
        )
        .expect("the schedule's session");
    storage
        .set_cron_event_session("hourly", "hourly-run")
        .expect("bind the session to the event");

    // A run is going in it: the reservation is exactly what `spawn_in_session`
    // holds for the length of a fire.
    let running = manager
        .reserve_session("hourly-run")
        .expect("the session is free");

    match app.cron_run_now("hourly").await {
        Ok(line) => panic!("a second turn started in a running session: {line}"),
        Err(message) => assert!(
            message.contains("already going"),
            "the refusal names the run: {message}"
        ),
    }
    assert!(
        storage
            .get_session("hourly-run")
            .expect("read the session")
            .is_some(),
        "the schedule keeps the session it could not start a run in"
    );

    // Only the reservation refused it: once the run is over, the same call
    // starts one.
    drop(running);
    let started = app.cron_run_now("hourly").await;
    assert!(
        started.is_ok(),
        "the schedule runs again once the session is free: {:?}",
        started.err()
    );
    drop(temp);
}
