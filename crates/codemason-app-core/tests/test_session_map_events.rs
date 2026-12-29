//! What the session map keeps of the past (`docs/superpowers/specs/
//! 2026-12-26-session-map-design.md`): the events, and the ends of `/loop` and
//! `/spec impl` runs, which wait until they are acknowledged.
//!
//! Sessions live in in-memory storage; specs are written under the git-ignored
//! `target/temp/` tree only.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use codemason_agent::event::{Event, FinishReason, RequestIdentity};
use codemason_agent::session::loop_state::{LoopSpec, StopCondition};
use codemason_app_core::app::{App, SpecOutcome};
use codemason_app_core::message_blocks::SpecTaskState;
use codemason_app_core::session_map::{
    MapEvent, MapEvents, MapLoop, MapSpec, Outcome, SpecRunState, Waiting, Work, snapshot,
};
use codemason_storage::{RequestKey, RunEnd, RunKind};

use crate::test_session_map::{
    ALL, app_with, bind, edit, fresh, question, run_spec, session, turn_ends, turn_fails,
    turn_starts, watch,
};

#[path = "support/mod.rs"]
mod support;

/// Kind, text and outcome of every event, newest first.
pub fn events(app: &App) -> Vec<(String, String, Outcome)> {
    let events = app.session_map.events.iter();
    events
        .map(|e| (e.kind.clone(), e.text.clone(), e.outcome))
        .collect()
}

/// The texts of the events, newest first.
pub fn texts(app: &App) -> Vec<String> {
    events(app).into_iter().map(|(_, text, _)| text).collect()
}

/// The request that [`bind`] stores under `number`.
fn key(number: u64) -> RequestKey {
    ("github.com".to_string(), "acme/app".to_string(), number)
}

/// Publishes a trigger of `kind` about request `number` to session `id`.
async fn trigger(app: &mut App, id: &str, number: u64, kind: &str, summary: &str, prompt: &str) {
    let (host, repo, number) = key(number);
    app.handle_event(Event::AutofixTrigger {
        session_id: id.to_string(),
        kind: kind.to_string(),
        summary: summary.to_string(),
        prompt: prompt.to_string(),
        request: RequestIdentity {
            forge: "github".to_string(),
            host,
            repo,
            number,
        },
    })
    .await;
}

/// An app whose session `s`, open in the background, has Auto-fix on for
/// request 1.
fn watched_app() -> (tempfile::TempDir, App) {
    let (temp, mut app) = app_with(&["s"]);
    let request = bind(&app, "s", 1, "topic");
    watch(&app, &request, "{}");
    edit(&mut app, "s", |_| {});
    (temp, app)
}

/// Starts a loop in session `id` with `goal`.
pub async fn start_loop(app: &App, id: &str, goal: &str) {
    let spec = LoopSpec::new("coder", goal);
    app.session_processor.start_loop(id, spec).await;
}

/// Runs the housekeeping pass that polls, as it runs with the map closed.
pub async fn tick(app: &mut App) {
    let processor = Arc::clone(&app.session_processor);
    app.jobs_last_poll = Instant::now()
        .checked_sub(Duration::from_secs(5))
        .expect("the machine has been up for 5 seconds");
    app.housekeeping(&processor).await;
}

/// Ends the running loop of session `id` as the processor does and hands the
/// app the event.
async fn end_loop(
    app: &mut App,
    id: &str,
    condition: StopCondition,
    verification: Option<&str>,
    reason: Option<&str>,
) {
    let mut bus = app.event_bus.subscribe();
    let text = |t: Option<&str>| t.map(str::to_string);
    app.session_processor
        .terminate_loop(id, condition, text(verification), text(reason))
        .await
        .expect("a running loop");
    loop {
        let event = bus.try_recv().expect("the end is published");
        if matches!(event, Event::LoopTerminated { .. }) {
            app.handle_event(event).await;
            return;
        }
    }
}

/// The event of a loop that the app never saw running.
pub async fn loop_event(app: &mut App, id: &str, status: &str, steps: u64, reason: Option<&str>) {
    app.handle_event(Event::LoopTerminated {
        session_id: id.to_string(),
        status: status.to_string(),
        iterations: steps,
        verification: None,
        reason: reason.map(str::to_string),
    })
    .await;
}

/// The loop card of session `id` after a fresh read.
fn loop_card(app: &mut App, id: &str) -> Option<MapLoop> {
    session(&fresh(app, ALL), id).loop_run.clone()
}

/// The spec card of session `id` after a fresh read.
fn spec_card(app: &mut App, id: &str) -> Option<MapSpec> {
    session(&fresh(app, ALL), id).spec_run.clone()
}

fn loop_wait(id: &str) -> Waiting {
    Waiting::LoopEnd {
        session_id: id.to_string(),
    }
}

fn spec_wait(id: &str) -> Waiting {
    Waiting::SpecRun {
        session_id: id.to_string(),
    }
}

/// A second app on the database of `app`, in directory `dir`.
pub fn restarted(app: &App, dir: &Path) -> App {
    let mut next = support::make_app_with_storage(Arc::clone(&app.storage));
    next.cwd_path = dir.to_path_buf();
    next.cwd = dir.display().to_string();
    next.session.session_id = None;
    next
}

/// Runs `sql` on the app's database.
pub fn sql(app: &App, sql: &str) {
    let conn = app.storage.conn_lock_for_test().expect("connection");
    conn.execute_batch(sql).expect("sql");
}

/// Ends the turn that works on the current task of session `id`.
async fn task_ends(app: &mut App, id: &str) {
    turn_ends(app, id, FinishReason::Stop).await;
}

/// Blocks the second task of the spec below `root`, so that its run stops.
fn block_task_two(root: &Path) {
    let plan = root.join("specs/sample/PLAN.md");
    let text = std::fs::read_to_string(&plan).expect("PLAN.md");
    let blocked = text.replace(
        "| T-002 | [P] Build the renderer | FR-001 | S | High | pending |",
        "| T-002 | [P] Build the renderer | FR-001 | S | High | blocked |",
    );
    assert_ne!(blocked, text, "the row is there");
    std::fs::write(plan, blocked).expect("PLAN.md");
}

/// An app whose session `s` had a spec run that stopped at `T-002`.
async fn stopped_app() -> (tempfile::TempDir, App) {
    let (temp, mut app) = app_with(&["s"]);
    run_spec(&mut app, "s", temp.path(), false).await;
    block_task_two(temp.path());
    task_ends(&mut app, "s").await;
    (temp, app)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_kind_becomes_an_event() {
    for (kind, summary, prompt, text, outcome) in [
        ("ci", "PR #1: ..", "fix it", "CI failed", Outcome::Woken),
        (
            "conflict",
            "PR #1: ..",
            "fix it",
            "merge conflict",
            Outcome::Woken,
        ),
        (
            "review",
            "PR #1: ..",
            "fix it",
            "new review comments or discussion notes",
            Outcome::Woken,
        ),
        (
            "ready",
            "PR #1 is ready",
            "",
            "ready to merge",
            Outcome::Notice,
        ),
        (
            "ready",
            "PR #1 is ready",
            "wrap up",
            "ready to merge",
            Outcome::Woken,
        ),
        (
            "paused",
            "PR #1 auto-fix paused",
            "",
            "Auto-fix paused",
            Outcome::Notice,
        ),
        (
            "closed",
            "PR #1 merged; auto-fix stopped",
            "",
            "merged",
            Outcome::Notice,
        ),
        (
            "closed",
            "PR #1 closed; auto-fix stopped",
            "",
            "closed",
            Outcome::Notice,
        ),
        (
            "merged",
            "PR #1 merged by auto-merge",
            "",
            "merged",
            Outcome::Notice,
        ),
        (
            "automerge_failed",
            "PR #1 auto-merge failed: no",
            "",
            "Auto-merge failed",
            Outcome::Notice,
        ),
        (
            "merge_queued",
            "PR #1 added to the merge queue",
            "",
            "PR #1 added to the merge queue",
            Outcome::Notice,
        ),
    ] {
        let (_temp, mut app) = watched_app();
        trigger(&mut app, "s", 1, kind, summary, prompt).await;
        let expected = (kind.to_string(), text.to_string(), outcome);
        assert_eq!(events(&app), [expected], "{summary}");
        let event = app.session_map.events.iter().next().expect("event");
        assert_eq!(event.session_id, "s");
        assert_eq!(event.request, Some(key(1)));
    }
}

#[tokio::test]
async fn a_busy_session_is_queued() {
    let (_temp, mut app) = watched_app();
    edit(&mut app, "s", |view| view.is_processing = true);
    trigger(&mut app, "s", 1, "ci", "PR #1", "fix it").await;
    let expected = ("ci".to_string(), "CI failed".to_string(), Outcome::Queued);
    assert_eq!(events(&app), [expected]);
}

#[tokio::test]
async fn a_full_queue_is_not_delivered() {
    let (_temp, mut app) = watched_app();
    app.input_queue_capacity = 0;
    edit(&mut app, "s", |view| view.is_processing = true);
    trigger(&mut app, "s", 1, "ci", "PR #1", "fix it").await;
    let outcomes: Vec<Outcome> = events(&app).into_iter().map(|e| e.2).collect();
    assert_eq!(outcomes, [Outcome::NotDelivered]);
}

#[tokio::test]
async fn a_session_that_cannot_be_opened_is_not_delivered() {
    let (_temp, mut app) = app_with(&["s"]);
    let request = bind(&app, "s", 1, "topic");
    watch(&app, &request, "{}");
    // The binding is there and the session is not: it was just deleted.
    sql(
        &app,
        "PRAGMA foreign_keys = OFF; DELETE FROM sessions WHERE id = 's';",
    );
    trigger(&mut app, "s", 1, "ci", "PR #1", "fix it").await;
    let outcomes: Vec<Outcome> = events(&app).into_iter().map(|e| e.2).collect();
    assert_eq!(outcomes, [Outcome::NotDelivered]);
}

#[tokio::test]
async fn a_stale_trigger_is_no_event() {
    let (_temp, mut app) = watched_app();
    trigger(&mut app, "s", 2, "ci", "PR #2", "fix it").await;
    assert_eq!(events(&app), [], "bound to another request");
    app.storage.set_session_autofix("s", false).expect("off");
    trigger(&mut app, "s", 1, "ci", "PR #1", "fix it").await;
    assert_eq!(events(&app), [], "Auto-fix is off");

    app.storage.set_session_autofix("s", true).expect("on");
    trigger(&mut app, "s", 1, "ci", "PR #1", "fix it").await;
    assert_eq!(texts(&app), ["CI failed"]);
}

#[tokio::test]
async fn each_end_of_a_loop_is_an_event() {
    for focused in [true, false] {
        for (status, steps, reason, text) in [
            (
                "completed",
                12,
                None,
                "Loop reached its goal after 12 steps",
            ),
            ("completed", 1, None, "Loop reached its goal after 1 step"),
            ("budget_exhausted", 64, None, "Loop used up its budget"),
            (
                "interrupted",
                3,
                Some("interrupted by user (Esc)"),
                "Loop stopped: interrupted by user (Esc)",
            ),
            ("error", 3, Some("no answer"), "Loop failed: no answer"),
        ] {
            let (_temp, mut app) = app_with(&["s"]);
            edit(&mut app, "s", |_| {});
            if focused {
                app.switch_to_session("s").expect("open it");
            }
            loop_event(&mut app, "s", status, steps, reason).await;
            let expected = ("loop".to_string(), text.to_string(), Outcome::Notice);
            assert_eq!(events(&app), [expected], "focused: {focused}");
            let event = app.session_map.events.iter().next().expect("event");
            assert_eq!((event.session_id.as_str(), &event.request), ("s", &None));
        }
    }
}

#[tokio::test]
async fn an_ended_loop_waits_until_acknowledged() {
    for (condition, status) in [
        (StopCondition::GoalAchieved, "completed"),
        (StopCondition::BudgetExhausted, "budget_exhausted"),
        (StopCondition::HumanIntervention, "interrupted"),
        (StopCondition::UnrecoverableError, "error"),
    ] {
        let (_temp, mut app) = app_with(&["s"]);
        edit(&mut app, "s", |_| {});
        start_loop(&app, "s", "all tests pass").await;
        {
            let mut trackers = app.session_processor.active_loops.write().await;
            trackers.get_mut("s").expect("tracker").record_tokens(20, 5);
        }
        // The map is closed all the while.
        tick(&mut app).await;
        // One more look, after the processor dropped the loop and before the
        // app takes the event.
        let mut bus = app.event_bus.subscribe();
        app.session_processor
            .terminate_loop("s", condition, Some("ok".into()), Some("why".into()))
            .await
            .expect("a running loop");
        tick(&mut app).await;
        while let Ok(event) = bus.try_recv() {
            if matches!(event, Event::LoopTerminated { .. }) {
                app.handle_event(event).await;
            }
        }

        let check = |app: &mut App, case: &str| {
            let map = fresh(app, ALL);
            let card = session(&map, "s");
            let run = card.loop_run.as_ref().expect("completion card");
            assert_eq!(run.spec.goal, "all tests pass", "{case}");
            assert_eq!((run.steps, run.tokens), (0, Some(25)), "{case}");
            let end = run.end.as_ref().expect("ended");
            assert_eq!(end.status, status, "{case}");
            assert_eq!(end.verification.as_deref(), Some("ok"), "{case}");
            assert_eq!(end.reason.as_deref(), Some("why"), "{case}");
            assert_eq!(card.work, Work::LoopEnded, "{case}");
            assert!(card.since.is_some(), "{case}");
            assert_eq!(map.waiting, [loop_wait("s")], "{case}");
            assert_eq!(map.counts.needs_you, 1, "{case}");
        };
        check(&mut app, "ended");
        app.switch_to_session("s").expect("open it");
        check(&mut app, "opened");
        turn_starts(&mut app, "s").await;
        let map = fresh(&mut app, ALL);
        assert_eq!(session(&map, "s").work, Work::Working);
        assert_eq!(map.waiting, [loop_wait("s")]);
        turn_ends(&mut app, "s", FinishReason::Stop).await;
        check(&mut app, "after a turn");
        turn_fails(&mut app, "s").await;
        check(&mut app, "after a failed turn");

        app.acknowledge_loop("s");
        let map = snapshot(&mut app, ALL);
        assert_eq!(session(&map, "s").loop_run, None);
        assert_eq!(map.waiting, []);
        assert_eq!(app.storage.run_ends().expect("ends"), []);
        assert_eq!(loop_card(&mut app, "s"), None, "also after a fresh read");
    }
}

#[tokio::test]
async fn a_new_loop_replaces_the_ended_one() {
    let (_temp, mut app) = app_with(&["s"]);
    start_loop(&app, "s", "first").await;
    tick(&mut app).await;
    end_loop(&mut app, "s", StopCondition::GoalAchieved, None, None).await;
    assert!(loop_card(&mut app, "s").expect("card").end.is_some());

    start_loop(&app, "s", "second").await;
    // With the map closed.
    tick(&mut app).await;
    assert_eq!(app.storage.run_ends().expect("ends"), []);
    let run = loop_card(&mut app, "s").expect("card");
    assert_eq!((run.spec.goal.as_str(), &run.end), ("second", &None));

    end_loop(&mut app, "s", StopCondition::BudgetExhausted, None, None).await;
    let run = loop_card(&mut app, "s").expect("card");
    assert_eq!(run.spec.goal, "second");
    assert_eq!(run.end.expect("ended").status, "budget_exhausted");
    assert_eq!(app.storage.run_ends().expect("ends").len(), 1);
}

#[tokio::test]
async fn a_loop_never_seen_still_gets_a_card() {
    let (_temp, mut app) = app_with(&["s"]);
    loop_event(&mut app, "s", "completed", 4, None).await;
    let run = loop_card(&mut app, "s").expect("card");
    assert_eq!((run.spec.goal.as_str(), run.steps), ("", 4));
    assert_eq!(run.end.expect("ended").status, "completed");
}

/// A loop can end before a housekeeping pass has seen it run.
#[tokio::test]
async fn the_card_of_a_quick_loop_has_its_goal() {
    let (_temp, mut app) = app_with(&["s"]);
    app.switch_to_session("s").expect("open it");
    app.configured_provider = Some(codemason_app_core::app::ConfiguredProvider {
        id: "ollama".to_string(),
        name: "Ollama".to_string(),
        source: codemason_app_core::app::ProviderSource::AutoDiscovered,
    });
    app.session.selected_model = Some("ollama/none".to_string());
    app.execute_slash_command("/loop general all links resolve")
        .await;
    loop_event(&mut app, "s", "completed", 1, None).await;
    let run = loop_card(&mut app, "s").expect("card");
    assert_eq!(run.spec.goal, "all links resolve");
    assert_eq!(run.spec.agent, "general");
    assert_eq!(run.steps, 1);
    let config = app.session_processor.load_config_cached();
    assert_eq!(run.spec.max_steps, Some(config.r#loop.max_steps));
    assert_eq!(run.tokens, None, "nobody has read them");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ended_runs_survive_a_restart() {
    let (temp, mut app) = Box::pin(stopped_app()).await;
    app.storage.create_session("l", "/work/app").expect("l");
    start_loop(&app, "l", "all tests pass").await;
    tick(&mut app).await;
    end_loop(&mut app, "l", StopCondition::GoalAchieved, Some("ok"), None).await;
    let before = (loop_card(&mut app, "l"), spec_card(&mut app, "s"));
    assert!(before.0.is_some() && before.1.is_some());
    // They ended a minute apart, a while ago.
    sql(
        &app,
        "UPDATE session_run_ends SET ended_at = ended_at - 60 WHERE kind = 'loop'; \
         UPDATE session_run_ends SET ended_at = ended_at - 120 WHERE kind = 'spec';",
    );

    let mut second = restarted(&app, temp.path());
    let map = fresh(&mut second, ALL);
    assert_eq!(session(&map, "l").loop_run, before.0);
    assert_eq!(session(&map, "s").spec_run, before.1);
    assert_eq!(map.waiting, [spec_wait("s"), loop_wait("l")]);
    for (id, work, ago) in [("l", Work::LoopEnded, 60), ("s", Work::SpecEnded, 120)] {
        let card = session(&map, id);
        assert_eq!(card.work, work);
        let since = card.since.expect("since").elapsed().as_secs();
        assert!((ago..ago + 30).contains(&since), "{id}: {since}");
    }
    let since = session(&map, "l").since;
    let again = fresh(&mut second, ALL);
    assert_eq!(session(&again, "l").since, since, "it does not move");
    assert_eq!(events(&second), [], "events are not kept");
    second.acknowledge_loop("l");
    second.acknowledge_spec("s");

    let mut third = restarted(&second, temp.path());
    let map = fresh(&mut third, ALL);
    assert_eq!(session(&map, "l").loop_run, None);
    assert_eq!(session(&map, "s").spec_run, None);
    assert_eq!(map.waiting, []);
    // Another process has acknowledged them.
    assert_eq!(fresh(&mut app, ALL).waiting, []);
}

#[tokio::test]
async fn a_broken_stored_end_is_skipped() {
    let (_temp, mut app) = app_with(&["a", "b", "c", "ok"]);
    loop_event(&mut app, "ok", "completed", 4, None).await;
    let running = MapLoop {
        spec: Arc::new(LoopSpec::new("coder", "goal")),
        steps: 1,
        tokens: Some(0),
        end: None,
        paused: None,
        last_check: None,
    };
    for (id, kind, data) in [
        ("a", RunKind::Loop, "{".to_string()),
        ("b", RunKind::Spec, "{}".to_string()),
        (
            "c",
            RunKind::Loop,
            serde_json::to_string(&running).expect("json"),
        ),
    ] {
        app.storage
            .set_run_end(&RunEnd {
                session_id: id.to_string(),
                kind,
                data,
                ended_at: 1,
            })
            .expect("row");
    }
    let map = fresh(&mut app, ALL);
    assert_eq!(map.waiting, [loop_wait("ok")]);
    for id in ["a", "b", "c"] {
        let card = session(&map, id);
        assert_eq!((&card.loop_run, &card.spec_run), (&None, &None), "{id}");
    }
}

#[tokio::test]
async fn an_end_that_cannot_be_stored_is_shown() {
    let (_temp, mut app) = app_with(&["s"]);
    sql(
        &app,
        "CREATE TRIGGER no_ends BEFORE INSERT ON session_run_ends \
         BEGIN SELECT RAISE(ABORT, 'no space'); END;",
    );
    loop_event(&mut app, "s", "completed", 4, None).await;
    assert_eq!(app.storage.run_ends().expect("ends"), []);
    assert_eq!(fresh(&mut app, ALL).waiting, [loop_wait("s")]);
    app.acknowledge_loop("s");
    assert_eq!(fresh(&mut app, ALL).waiting, []);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn coverage_of_an_ended_spec_is_the_commands_report() {
    let (temp, mut app) = Box::pin(stopped_app()).await;
    app.switch_to_session("s").expect("open it");
    app.cwd_path = temp.path().to_path_buf();
    app.execute_slash_command("/spec coverage sample").await;
    let shown = app.session.messages.last().expect("report").text_content();
    let (_, report) = shown
        .split_once("From: /spec coverage\n\n")
        .expect("the command's report");
    assert!(report.contains("FR-001"), "{report}");
    assert_eq!(app.spec_coverage_report("s").as_deref(), Ok(report));

    let elsewhere = crate::test_temp_dir().expect("scratch dir");
    app.cwd_path = elsewhere.path().to_path_buf();
    assert_eq!(app.spec_coverage_report("s").as_deref(), Ok(report));
    let messages = app.session.messages.len();
    let mut next = restarted(&app, elsewhere.path());
    assert!(spec_card(&mut next, "s").is_some());
    assert_eq!(next.spec_coverage_report("s").as_deref(), Ok(report));
    assert_eq!(app.session.messages.len(), messages, "nothing is written");
    assert!(spec_card(&mut app, "s").is_some(), "the card stays");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn coverage_of_a_deleted_spec_is_an_error() {
    let (temp, app) = Box::pin(stopped_app()).await;
    std::fs::remove_dir_all(temp.path().join("specs")).expect("delete the spec");
    let error = app.spec_coverage_report("s").expect_err("no spec");
    assert!(error.contains("sample"), "{error}");
    let error = app.spec_coverage_report("other").expect_err("no run");
    assert!(error.contains("no ended spec run"), "{error}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_acknowledgement_keeps_the_card() {
    let (_temp, mut app) = Box::pin(stopped_app()).await;
    loop_event(&mut app, "s", "completed", 4, None).await;
    sql(
        &app,
        "CREATE TRIGGER no_acks BEFORE DELETE ON session_run_ends \
         BEGIN SELECT RAISE(ABORT, 'disk is full'); END;",
    );
    for acknowledge in [App::acknowledge_loop, App::acknowledge_spec] {
        app.status.clear();
        acknowledge(&mut app, "s");
        assert!(app.status.contains("disk is full"), "{}", app.status);
        let map = snapshot(&mut app, ALL);
        assert_eq!(map.waiting, [spec_wait("s"), loop_wait("s")]);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_advance_of_a_spec_is_an_event() {
    let (temp, mut app) = app_with(&["s"]);
    run_spec(&mut app, "s", temp.path(), true).await;
    task_ends(&mut app, "s").await;
    let expected = (
        "spec".to_string(),
        "T-001, T-002 done (2 of 3)".to_string(),
        Outcome::Notice,
    );
    assert_eq!(events(&app), [expected], "one for a parallel group");
    assert_eq!(fresh(&mut app, ALL).waiting, [], "it goes on");
    task_ends(&mut app, "s").await;
    assert_eq!(
        texts(&app),
        [
            "Spec finished",
            "T-003 done (3 of 3)",
            "T-001, T-002 done (2 of 3)"
        ]
    );
    let nrs: Vec<u64> = app.session_map.events.iter().map(|e| e.nr).collect();
    assert_eq!(nrs, [3, 2, 1]);
}

/// How the run of `s` is made to end in
/// [`every_way_a_spec_run_ends_is_an_event`].
#[derive(Debug, Clone, Copy)]
enum SpecEnd {
    InvalidId,
    Unreadable,
    Blocked,
    FailedWrite,
    NoTaskAtRank,
    Finished,
    LeftAlone,
    FailedStatus,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_way_a_spec_run_ends_is_an_event() {
    use SpecTaskState::{Current, Done, Pending};
    let two = [Done, Current, Pending];
    for (end, newest, count, states) in [
        (SpecEnd::InvalidId, "Spec stopped: ", 1, two),
        (SpecEnd::Unreadable, "Spec stopped: ", 1, two),
        (
            SpecEnd::Blocked,
            "Spec stopped: task `T-002` is blocked",
            1,
            two,
        ),
        (SpecEnd::FailedWrite, "Spec stopped: ", 1, two),
        (SpecEnd::NoTaskAtRank, "Spec stopped: ", 2, [Done; 3]),
        (SpecEnd::Finished, "Spec finished", 2, [Done; 3]),
        (SpecEnd::LeftAlone, "Spec finished", 2, [Done; 3]),
        (
            SpecEnd::FailedStatus,
            "Spec stopped: every task",
            2,
            [Done; 3],
        ),
    ] {
        let (temp, mut app) = app_with(&["s"]);
        let specs_root = run_spec(&mut app, "s", temp.path(), false).await;
        let dir = specs_root.join("sample");
        let last_task = |app: &mut App, total: usize| {
            edit(app, "s", |view| {
                let run = view.spec_impl_state.as_mut().expect("run");
                run.current_rank = 3;
                run.total = total;
            });
        };
        match end {
            SpecEnd::InvalidId => edit(&mut app, "s", |view| {
                let run = view.spec_impl_state.as_mut().expect("run");
                run.spec_id = "Bad Name".to_string();
            }),
            SpecEnd::Unreadable => std::fs::remove_dir_all(&dir).expect("remove"),
            SpecEnd::Blocked => block_task_two(temp.path()),
            // Without its row the task cannot be marked as completed.
            SpecEnd::FailedWrite => std::fs::remove_file(dir.join("PLAN.md")).expect("remove"),
            SpecEnd::NoTaskAtRank => last_task(&mut app, 4),
            SpecEnd::Finished => last_task(&mut app, 3),
            SpecEnd::LeftAlone => {
                last_task(&mut app, 3);
                let text = std::fs::read_to_string(dir.join("SPEC.md")).expect("SPEC.md");
                let draft = text.replace("status: in_progress", "status: draft");
                std::fs::write(dir.join("SPEC.md"), draft).expect("SPEC.md");
            }
            SpecEnd::FailedStatus => {
                last_task(&mut app, 3);
                let text = std::fs::read_to_string(dir.join("PLAN.md")).expect("PLAN.md");
                let done = text.replace("| pending |", "| completed |");
                std::fs::write(dir.join("PLAN.md"), done).expect("PLAN.md");
                // A folder in place of a file that every write replaces.
                std::fs::create_dir_all(dir.join("REVIEW.md/in-the-way")).expect("REVIEW.md");
            }
        }
        task_ends(&mut app, "s").await;

        let texts = texts(&app);
        assert_eq!(texts.len(), count, "{end:?}: {texts:?}");
        assert!(texts[0].starts_with(newest), "{end:?}: {texts:?}");
        assert!(
            app.background
                .iter()
                .all(|view| view.spec_impl_state.is_none()),
            "{end:?}"
        );
        let run = spec_card(&mut app, "s").expect("completion card");
        assert_eq!(run.specs_root, specs_root);
        let rows: Vec<_> = run.tasks.iter().map(|t| t.state).collect();
        assert_eq!(rows, states, "{end:?}");
        match (end, &run.state) {
            (SpecEnd::Finished, state) => {
                assert_eq!(*state, SpecRunState::Finished(SpecOutcome::Implemented));
            }
            (SpecEnd::LeftAlone, SpecRunState::Finished(SpecOutcome::LeftAs(why))) => {
                assert!(why.contains("draft"), "{why}");
            }
            (_, SpecRunState::Stopped(why)) => {
                assert_eq!(texts[0], format!("Spec stopped: {why}"), "{end:?}");
            }
            (_, state) => panic!("{end:?}: {state:?}"),
        }

        // What the transcript says: a message, or a settled card in its place.
        let cause = texts[0]
            .rsplit_once("read: ")
            .or(texts[0].rsplit_once("completed: "));
        let cause = cause.map_or("", |(_, cause)| cause);
        let message = match end {
            SpecEnd::InvalidId => Some("Invalid spec ID `Bad Name` - run stopped.".to_string()),
            SpecEnd::Unreadable => Some(format!(
                "Failed to read spec `sample` after task 2: {cause}"
            )),
            SpecEnd::FailedWrite => {
                Some(format!("Failed to auto-complete task **T-002**: {cause}"))
            }
            SpecEnd::NoTaskAtRank => Some("No task at rank 4 - run stopped.".to_string()),
            SpecEnd::Blocked | SpecEnd::Finished | SpecEnd::LeftAlone | SpecEnd::FailedStatus => {
                None
            }
        };
        let view = app.background.iter().next().expect("the session is open");
        assert_eq!(view.spec_settled.is_some(), message.is_none(), "{end:?}");
        let written: Vec<String> = view.messages.iter().map(|m| m.text_content()).collect();
        let expected = message.map(|text| format!("From: /spec impl\n\n[warn] {text}"));
        assert_eq!(written, Vec::from_iter(expected), "{end:?}");
        if matches!(end, SpecEnd::Unreadable | SpecEnd::FailedWrite) {
            assert!(!cause.is_empty(), "{end:?}: the message names the cause");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ended_spec_run_waits() {
    let (_temp, mut app) = Box::pin(stopped_app()).await;
    let map = fresh(&mut app, ALL);
    assert_eq!(session(&map, "s").work, Work::SpecEnded);
    assert_eq!(map.waiting, [spec_wait("s")]);
    assert_eq!(map.counts.needs_you, 1);
    // An answer does not acknowledge the end, so both wait.
    edit(&mut app, "s", |view| view.questions.push(question("s")));
    let map = fresh(&mut app, ALL);
    assert_eq!(session(&map, "s").work, Work::NeedsAnswer);
    let asks = Waiting::Session {
        id: "s".to_string(),
    };
    assert_eq!(map.waiting, [spec_wait("s"), asks]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ended_spec_run_stays_until_acknowledged() {
    for finished in [false, true] {
        let (temp, mut app) = app_with(&["s"]);
        run_spec(&mut app, "s", temp.path(), false).await;
        if !finished {
            block_task_two(temp.path());
        }
        task_ends(&mut app, "s").await;
        if finished {
            task_ends(&mut app, "s").await;
        }
        let check = |app: &mut App, case: &str| {
            let map = fresh(app, ALL);
            let card = session(&map, "s");
            let run = card.spec_run.as_ref().expect("completion card");
            let is_finished = match run.state {
                SpecRunState::Finished(_) => true,
                SpecRunState::Stopped(_) => false,
                SpecRunState::Running | SpecRunState::Paused => panic!("{case}: {run:?}"),
            };
            assert_eq!(is_finished, finished, "{case}");
            assert_eq!(card.work, Work::SpecEnded, "{case}");
            assert_eq!(map.waiting, [spec_wait("s")], "{case}");
        };
        check(&mut app, "ended");
        app.switch_to_session("s").expect("open it");
        check(&mut app, "opened");
        turn_starts(&mut app, "s").await;
        assert_eq!(fresh(&mut app, ALL).waiting, [spec_wait("s")]);
        turn_ends(&mut app, "s", FinishReason::Stop).await;
        check(&mut app, "after a turn");

        app.acknowledge_spec("s");
        let map = snapshot(&mut app, ALL);
        assert_eq!(session(&map, "s").spec_run, None);
        assert_eq!(map.waiting, []);
        assert_eq!(spec_card(&mut app, "s"), None, "also after a fresh read");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_spec_run_replaces_the_ended_one() {
    let (temp, mut app) = Box::pin(stopped_app()).await;
    assert!(spec_card(&mut app, "s").is_some());
    run_spec(&mut app, "s", temp.path(), false).await;
    // With the map closed.
    tick(&mut app).await;
    assert_eq!(app.storage.run_ends().expect("ends"), []);
    let map = fresh(&mut app, ALL);
    let run = session(&map, "s").spec_run.as_ref().expect("run card");
    assert_eq!(run.state, SpecRunState::Running);
    assert_eq!(map.waiting, []);
}

#[test]
fn the_newest_is_first_and_fifty_are_kept() {
    let mut events = MapEvents::default();
    for n in 1..=60 {
        events.push(MapEvent {
            nr: 0,
            at: Instant::now(),
            session_id: "s".to_string(),
            request: None,
            kind: "loop".to_string(),
            text: format!("event {n}"),
            outcome: Outcome::Notice,
        });
    }
    let kept: Vec<(u64, String)> = events.iter().map(|e| (e.nr, e.text.clone())).collect();
    let expected: Vec<(u64, String)> = (11..=60).rev().map(|n| (n, format!("event {n}"))).collect();
    assert_eq!(kept, expected);
}
