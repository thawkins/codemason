//! Loops that can be resumed on the session map: paused ones, which are read from
//! storage, and ended ones that did not reach their goal.

use std::sync::Arc;
use std::time::Duration;

use codemason_agent::event::Event;
use codemason_agent::session::loop_state::LoopSpec;
use codemason_app_core::app::App;
use codemason_app_core::session_map::{Filters, LoopEnd, MapLoop, Snapshot, Waiting, Work};
use codemason_storage::{LoopCounts, LoopRunState, RunOwner, SavedLoop};

use crate::test_session_map::{ALL, NONE, app_with, edit, fresh, question, session, shown};
use crate::test_session_map_events::{loop_event, restarted, sql, texts, tick};

const OTHER: &str = "another-process";

fn owner(now_ms: i64) -> RunOwner<'static> {
    RunOwner {
        token: OTHER,
        now_ms,
        stale_before_ms: 0,
    }
}

/// Stores a loop of session `id` that another process runs, alive at `now_ms`.
fn store_running(app: &App, id: &str, now_ms: i64) {
    let mut spec = LoopSpec::new("coder", "all tests pass");
    spec.max_steps = Some(512);
    let run = SavedLoop {
        session_id: id.to_string(),
        spec: serde_json::to_string(&spec).expect("JSON"),
        state: LoopRunState::Running,
        steps: 40,
        tokens: 1,
        goal_checks: 0,
        pause_reason: None,
        last_check: None,
        started_at: 1,
        changed_at: 1,
    };
    assert!(app.storage.begin_loop(&run, owner(now_ms)).expect("stored"));
    let counts = LoopCounts {
        steps: 41,
        tokens: 182_000,
        goal_checks: 1,
    };
    let saved = (app.storage).save_loop_counts(id, OTHER, counts, Some("3 tests still fail"));
    assert!(saved.expect("saved"));
}

/// The same, paused by the user.
fn store_paused(app: &App, id: &str) {
    store_running(app, id, chrono::Utc::now().timestamp_millis());
    let paused = app.storage.pause_loop(id, OTHER, "paused by you");
    assert!(paused.expect("paused"));
}

fn paused_wait(id: &str) -> Waiting {
    Waiting::LoopPaused {
        session_id: id.to_string(),
    }
}

fn card(map: &Snapshot, id: &str) -> MapLoop {
    session(map, id).loop_run.clone().expect("a loop card")
}

#[test]
fn test_can_resume() {
    let ended = |status: &str| {
        Some(LoopEnd {
            status: status.to_string(),
            verification: None,
            reason: None,
        })
    };
    let run = |goal: &str, end, paused: Option<&str>| MapLoop {
        spec: Arc::new(LoopSpec::new("coder", goal)),
        steps: 1,
        tokens: None,
        end,
        paused: paused.map(str::to_string),
        last_check: None,
    };
    assert!(run("goal", None, Some("paused by you")).can_resume());
    for status in ["interrupted", "error", "budget_exhausted"] {
        assert!(run("goal", ended(status), None).can_resume(), "{status}");
        assert!(!run("", ended(status), None).can_resume(), "{status}");
    }
    assert!(!run("goal", ended("completed"), None).can_resume());
    assert!(!run("goal", None, None).can_resume(), "it runs");
    assert!(!run("", None, Some("it cannot be read")).can_resume());
}

#[tokio::test]
async fn test_paused_loop_of_a_closed_session_is_shown() {
    let (temp, app) = app_with(&["idle", "s"]);
    store_paused(&app, "s");
    sql(
        &app,
        "UPDATE session_loops SET changed_at = changed_at - 600",
    );

    let mut app = restarted(&app, temp.path());
    let map = fresh(&mut app, ALL);
    let shown = session(&map, "s");
    assert_eq!(shown.work, Work::LoopPaused);
    let since = shown.since.expect("since when").elapsed();
    let ten_minutes = Duration::from_secs(595)..Duration::from_secs(660);
    assert!(ten_minutes.contains(&since), "{since:?}");
    let run = card(&map, "s");
    assert_eq!(run.spec.goal, "all tests pass");
    assert_eq!((run.steps, run.tokens), (41, Some(182_000)));
    assert_eq!(run.paused.as_deref(), Some("paused by you"));
    assert_eq!(run.last_check.as_deref(), Some("3 tests still fail"));
    assert_eq!(map.waiting, [paused_wait("s")]);
    assert_eq!((map.counts.needs_you, map.counts.idle), (1, 1));

    app.session_map.snapshot = Some(Arc::new(map));
    app.reveal_next_waiting();
    assert_eq!(app.take_reveal_request().as_deref(), Some("s"));
}

#[tokio::test]
async fn test_idle_session_with_a_loop_passes_every_filter() {
    let ids = ["closed", "budget", "done", "error", "idle", "open", "stop"];
    let (_temp, mut app) = app_with(&ids);
    store_paused(&app, "closed");
    store_paused(&app, "open");
    edit(&mut app, "open", |_| {});
    for (id, status) in [
        ("stop", "interrupted"),
        ("error", "error"),
        ("budget", "budget_exhausted"),
        ("done", "completed"),
    ] {
        let spec = LoopSpec::new("coder", "goal");
        app.session_processor.start_loop(id, spec).await;
        tick(&mut app).await;
        app.session_processor.active_loops.write().await.remove(id);
        sql(
            &app,
            &format!("DELETE FROM session_loops WHERE session_id = '{id}'"),
        );
        loop_event(&mut app, id, status, 1, None).await;
    }
    let map = fresh(&mut app, NONE);
    assert_eq!(shown(&map), ["budget", "closed", "error", "open", "stop"]);

    for id in ["stop", "error", "budget"] {
        app.acknowledge_loop(id);
    }
    assert_eq!(shown(&fresh(&mut app, NONE)), ["closed", "open"]);
}

/// The answer to the question is what the session waits for first.
#[tokio::test]
async fn test_paused_loop_is_one_wait() {
    let (_temp, mut app) = app_with(&["s"]);
    store_paused(&app, "s");
    edit(&mut app, "s", |view| view.questions.push(question("s")));
    let map = fresh(&mut app, ALL);
    assert_eq!(session(&map, "s").work, Work::NeedsAnswer);
    let asks = Waiting::Session {
        id: "s".to_string(),
    };
    assert_eq!(map.waiting, [asks]);

    edit(&mut app, "s", |view| view.questions.clear());
    let only_waiting = Filters {
        needs_you: true,
        ..NONE
    };
    let map = fresh(&mut app, only_waiting);
    assert_eq!(map.waiting, [paused_wait("s")]);
    assert_eq!(session(&map, "s").work, Work::LoopPaused);
}

#[tokio::test]
async fn test_abandoned_loop_shows_as_paused() {
    let (_temp, mut app) = app_with(&["alive", "gone", "own"]);
    let now = chrono::Utc::now().timestamp_millis();
    store_running(&app, "alive", now);
    store_running(&app, "gone", now - 120_000);
    // This process was asleep for as long, with its loop.
    let spec = LoopSpec::new("coder", "goal");
    app.session_processor.start_loop("own", spec).await;
    sql(
        &app,
        &format!(
            "UPDATE session_loops SET heartbeat_ms = {} WHERE session_id = 'own'",
            now - 120_000
        ),
    );
    let map = fresh(&mut app, ALL);
    let paused = card(&map, "gone").paused;
    assert_eq!(paused.as_deref(), Some("codemason stopped unexpectedly"));
    assert_eq!(map.waiting, [paused_wait("gone")]);
    assert_eq!(card(&map, "own").paused, None);
    assert_eq!(session(&map, "alive").loop_run, None);
}

/// The title counts with the map closed.
#[tokio::test]
async fn test_count_changes_with_a_paused_loop() {
    let (_temp, mut app) = app_with(&["s"]);
    fresh(&mut app, ALL);
    assert_eq!(app.session_map.needs_you(), 0);

    store_paused(&app, "s");
    app.handle_event(Event::LoopPaused {
        session_id: "s".to_string(),
        reason: "paused by you".to_string(),
        iterations: 41,
    })
    .await;
    app.count_changed_waits();
    assert_eq!(app.session_map.needs_you(), 1);

    let now = chrono::Utc::now().timestamp_millis();
    let claimed = app.storage.claim_paused_loop("s", owner(now));
    assert!(claimed.expect("claimed").is_some());
    app.handle_event(Event::LoopResumed {
        session_id: "s".to_string(),
        iterations: 41,
    })
    .await;
    app.count_changed_waits();
    assert_eq!(app.session_map.needs_you(), 0);
    assert_eq!(texts(&app), ["Loop resumed", "Loop paused: paused by you"]);
}

#[tokio::test]
async fn test_stopping_a_paused_loop_keeps_its_card() {
    let (_temp, mut app) = app_with(&["s"]);
    store_paused(&app, "s");
    fresh(&mut app, ALL);
    let mut bus = app.event_bus.subscribe();
    let stopped = app.session_processor.stop_paused_loop("s").await;
    assert!(stopped.expect("stopped"));
    while let Ok(event) = bus.try_recv() {
        app.handle_event(event).await;
    }
    let map = fresh(&mut app, ALL);
    let run = card(&map, "s");
    let end = run.end.as_ref().expect("it has ended");
    assert_eq!(end.status, "interrupted");
    assert_eq!(run.paused, None);
    assert_eq!(run.spec.goal, "all tests pass");
    assert_eq!(run.spec.max_steps, Some(512));
    assert_eq!((run.steps, run.tokens), (41, Some(182_000)));
    assert_eq!(run.last_check.as_deref(), Some("3 tests still fail"));
    assert!(run.can_resume());
    assert_eq!(session(&map, "s").work, Work::LoopEnded);
}

/// Another process paused one: nothing here says so but the database.
#[tokio::test]
async fn test_paused_loops_are_read_again() {
    let (_temp, mut app) = app_with(&["s"]);
    fresh(&mut app, ALL);
    store_paused(&app, "s");
    tick(&mut app).await;
    assert_eq!(app.session_map.needs_you(), 0, "not due yet");
    app.session_map.expire_paused_loops_for_tests();
    tick(&mut app).await;
    assert_eq!(app.session_map.needs_you(), 1);
}
