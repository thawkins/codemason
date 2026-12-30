//! Tests of storing and pausing a running `/loop`: it is in the database while
//! it is not over, a pause keeps it there, and only its owner changes it.

#[path = "support/loop_rig.rs"]
mod loop_rig;

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use codemason_agent::event::Event;
use codemason_agent::session::loop_state::LoopSpec;
use codemason_agent::storage::{LoopRunState, SavedLoop};
use loop_rig::{NOT_MET, Reply, Rig, text_at};
use serde_json::json;

fn spec() -> LoopSpec {
    LoopSpec::new("general", "all tests pass")
}

/// The pauses among the events: the reason and the steps.
fn paused(events: &[Event]) -> Vec<(String, u64)> {
    let paused = |event: &Event| match event {
        Event::LoopPaused {
            reason, iterations, ..
        } => Some((reason.clone(), *iterations)),
        _ => None,
    };
    events.iter().filter_map(paused).collect()
}

fn ended(events: &[Event]) -> Vec<String> {
    let ended = |event: &Event| match event {
        Event::LoopTerminated { status, .. } => Some(status.clone()),
        _ => None,
    };
    events.iter().filter_map(ended).collect()
}

fn has_message_end(events: &[Event]) -> bool {
    let is_end = |event: &Event| matches!(event, Event::MessageEnd { .. });
    events.iter().any(is_end)
}

/// Runs a loop and does `act` once `is_time` holds.
async fn run_and<A: Future<Output = ()> + Send>(
    rig: &Rig,
    spec: LoopSpec,
    is_time: impl Fn() -> bool + Send + Sync,
    act: A,
) {
    let act = async {
        while !is_time() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        act.await;
    };
    let both = Box::pin(async { tokio::join!(rig.run(Some(spec)), act) });
    tokio::time::timeout(Duration::from_secs(60), both)
        .await
        .expect("the loop stops");
}

#[tokio::test]
async fn test_loop_is_stored_from_the_start() {
    let replies = [Reply::Tool, Reply::Held("done")];
    let rig = Rig::new(&json!({"max_steps": 25}), &replies, &[]);
    rig.processor.start_loop(&rig.session_id, spec()).await;
    let run = rig.saved().expect("stored before the first request");
    assert_eq!((run.state, run.steps), (LoopRunState::Running, 0));
    let stored: LoopSpec = serde_json::from_str(&run.spec).expect("a spec");
    assert_eq!(stored.goal, "all tests pass");
    assert_eq!(stored.max_steps, Some(25), "with the budget that applies");
    rig.processor.clear_loop(&rig.session_id).await;
    assert_eq!(rig.saved(), None);

    run_and(&rig, spec(), || rig.agent_requests() == 2, async {
        let run = rig.saved().expect("stored");
        assert_eq!((run.steps, run.tokens), (2, 110));
        rig.release();
    })
    .await;
    assert_eq!(rig.saved(), None);
}

#[tokio::test]
async fn test_ended_loop_leaves_no_row() {
    let completed = Rig::new(&json!({}), &[], &[]);
    completed.run(Some(spec())).await;
    let exhausted = Rig::new(&json!({"max_steps": 1}), &[Reply::Tool], &[]);
    exhausted.run(Some(spec())).await;
    let error = Rig::new(&json!({}), &vec![Reply::CutOff; 20], &[]);
    error.run(Some(spec())).await;
    let interrupted = Rig::new(&json!({}), &[Reply::Held("done")], &[]);
    let is_time = || interrupted.agent_requests() == 1;
    run_and(&interrupted, spec(), is_time, async {
        assert!(
            interrupted
                .processor
                .request_loop_interrupt(&interrupted.session_id)
        );
        interrupted.release();
    })
    .await;

    for (mut rig, status) in [
        (completed, "completed"),
        (exhausted, "budget_exhausted"),
        (error, "error"),
        (interrupted, "interrupted"),
    ] {
        assert_eq!(ended(&rig.seen()), [status]);
        assert_eq!(rig.saved(), None, "{status}");
    }
}

/// What every pause leaves: a stored loop, and a session without one.
async fn assert_paused(rig: &mut Rig, reason: &str, steps: u64) {
    let events = rig.seen();
    assert_eq!(paused(&events), [(reason.to_string(), steps)]);
    assert!(ended(&events).is_empty(), "it has not ended");
    assert!(has_message_end(&events), "the turn has");
    assert!(!rig.processor.loop_active(&rig.session_id).await);
    let run = rig.saved().expect("it is stored");
    assert_eq!(run.state, LoopRunState::Paused);
    assert_eq!(run.pause_reason.as_deref(), Some(reason));
    assert_eq!(u64::from(run.steps), steps);
}

#[tokio::test]
async fn test_pause_while_the_model_answers() {
    let mut rig = Rig::new(&json!({}), &[Reply::Tool, Reply::Held("done")], &[]);
    run_and(&rig, spec(), || rig.agent_requests() == 2, async {
        let paused = rig
            .processor
            .request_loop_pause(&rig.session_id, "paused by you");
        assert!(paused);
        rig.release();
    })
    .await;
    assert_paused(&mut rig, "paused by you", 2).await;
    let pause = rig.processor.request_loop_pause(&rig.session_id, "again");
    assert!(!pause, "no loop runs");
}

#[tokio::test]
async fn test_pause_while_a_tool_runs() {
    let call = Reply::Call("Bash", json!({"command": "touch started; sleep 1"}));
    let mut rig = Rig::new(&json!({}), &[call], &[]);
    let mut unattended = spec();
    unattended.checkpoints = false;
    let started = rig.dir.path().join("started");
    run_and(&rig, unattended, || started.exists(), async {
        assert!(
            rig.processor
                .request_loop_pause(&rig.session_id, "paused by you")
        );
    })
    .await;
    assert_eq!(rig.agent_requests(), 1);
    assert_paused(&mut rig, "paused by you", 1).await;
}

#[tokio::test]
async fn test_pause_then_interrupt_ends() {
    let mut rig = Rig::new(&json!({}), &[Reply::Held("done")], &[]);
    run_and(&rig, spec(), || rig.agent_requests() == 1, async {
        assert!(
            rig.processor
                .request_loop_pause(&rig.session_id, "paused by you")
        );
        assert!(rig.processor.request_loop_interrupt(&rig.session_id));
        rig.release();
    })
    .await;
    let events = rig.seen();
    assert_eq!(ended(&events), ["interrupted"]);
    assert_eq!(paused(&events), []);
    assert_eq!(rig.saved(), None);
}

#[tokio::test]
async fn test_unmet_checks_pause() {
    let settings = json!({"max_goal_checks": 2});
    let mut rig = Rig::new(&settings, &[], &[Some(NOT_MET), Some(NOT_MET)]);
    rig.run(Some(spec())).await;
    let reason = "the goal was not met in 2 checks; the last one said: 3 tests still fail.";
    assert_paused(&mut rig, reason, 2).await;
    let run = rig.saved().expect("stored");
    assert_eq!(run.last_check.as_deref(), Some("3 tests still fail."));
}

#[tokio::test]
async fn test_unusable_check_pauses() {
    let mut rig = Rig::new(&json!({}), &[], &[Some("it is met"), Some("really")]);
    rig.run(Some(spec())).await;
    let reason = "the goal could not be checked: the answer has no JSON";
    assert_paused(&mut rig, reason, 1).await;
}

/// The limits and the goal of a paused loop do not apply to ordinary turns.
#[tokio::test]
async fn test_paused_session_is_a_normal_one() {
    let write = Reply::Call("Write", json!({"path": "free.txt", "content": "x"}));
    let settings = json!({"max_goal_checks": 1});
    let rig = Rig::new(&settings, &[Reply::Text("done"), write], &[Some(NOT_MET)]);
    let mut limited = spec();
    limited.scope = vec!["docs/**".to_string()];
    rig.run(Some(limited)).await;
    rig.send("write a file").await;
    assert!(rig.dir.path().join("free.txt").exists());

    let requests = rig.script.agent_requests.lock().expect("lock");
    let prompt = |index: usize| {
        let request = &requests[index];
        let system = request.system.as_deref().unwrap_or_default().to_string();
        system + &text_at(request, 0)
    };
    assert!(prompt(0).contains("## Goal Loop"));
    assert!(!prompt(1).contains("## Goal Loop"));
    assert_eq!(rig.check_requests(), 1);
}

/// After a sleep another process may have paused it and gone on with it.
#[tokio::test]
async fn test_lost_loop_stops_without_writing() {
    let mut rig = Rig::new(
        &json!({}),
        &[Reply::Held("not done"), Reply::Tool],
        &[Some(NOT_MET)],
    );
    let row = std::sync::OnceLock::<SavedLoop>::new();
    run_and(&rig, spec(), || rig.agent_requests() == 1, async {
        let storage = Arc::clone(rig.processor.session_manager.storage());
        let owner = |now_ms| codemason_agent::storage::RunOwner {
            token: "another",
            now_ms,
            stale_before_ms: now_ms,
        };
        let gone = storage.pause_abandoned_loops(i64::MAX, "stopped unexpectedly");
        assert_eq!(gone.expect("pause"), 1);
        let claimed = storage.claim_paused_loop(&rig.session_id, owner(i64::MAX));
        let claimed = claimed.expect("claim").expect("a paused loop");
        row.set(claimed).expect("once");
        rig.release();
    })
    .await;
    assert_eq!(rig.agent_requests(), 1, "it takes no other step");
    let events = rig.seen();
    assert!(ended(&events).is_empty(), "its end is not known here");
    assert_eq!(paused(&events).len(), 1);
    assert!(paused(&events)[0].0.contains("another codemason process"));
    assert!(has_message_end(&events));
    assert!(!rig.processor.loop_active(&rig.session_id).await);
    let row = row.into_inner().expect("it was claimed");
    assert_eq!(rig.saved(), Some(row), "the row is the other's");
}

#[tokio::test]
async fn test_loop_runs_when_it_cannot_be_stored() {
    let mut rig = Rig::new(&json!({}), &[Reply::Tool], &[]);
    let refuse = "CREATE TRIGGER refuse BEFORE INSERT ON session_loops \
                  BEGIN SELECT RAISE(ABORT, 'the disk is full'); END;";
    let storage = Arc::clone(rig.processor.session_manager.storage());
    {
        let conn = storage.conn_lock_for_test().expect("lock");
        conn.execute_batch(refuse).expect("a trigger");
    }
    rig.run(Some(spec())).await;
    assert_eq!(rig.agent_requests(), 2);
    let events = rig.seen();
    assert_eq!(ended(&events), ["completed"]);
    let is_told = |event: &&Event| {
        matches!(event, Event::AgentNotice { message, .. }
            if message.contains("will not survive a restart"))
    };
    assert_eq!(events.iter().filter(is_told).count(), 1);
}

/// What is not stored could not be resumed as a paused loop, but as an ended one.
#[tokio::test]
async fn test_pause_of_a_loop_that_is_not_stored_ends_it() {
    let mut rig = Rig::new(&json!({}), &[Reply::Held("done")], &[]);
    let storage = Arc::clone(rig.processor.session_manager.storage());
    {
        let conn = storage.conn_lock_for_test().expect("lock");
        conn.execute_batch("DROP TABLE session_loops")
            .expect("no table");
    }
    run_and(&rig, spec(), || rig.agent_requests() == 1, async {
        assert!(
            rig.processor
                .request_loop_pause(&rig.session_id, "paused by you")
        );
        rig.release();
    })
    .await;
    let events = rig.seen();
    assert_eq!(ended(&events), ["interrupted"]);
    assert_eq!(paused(&events), []);
}

/// Makes every `what` of a stored loop fail.
fn refuse(rig: &Rig, what: &str) {
    let storage = rig.processor.session_manager.storage();
    let conn = storage.conn_lock_for_test().expect("lock");
    conn.execute_batch(&format!(
        "CREATE TRIGGER refuse BEFORE {what} ON session_loops \
         BEGIN SELECT RAISE(ABORT, 'the disk is full'); END;"
    ))
    .expect("a trigger");
}

/// A loop that reached its goal must not come back as a paused one.
#[tokio::test]
async fn test_end_that_cannot_be_stored_is_tried_again() {
    let mut rig = Rig::new(&json!({}), &[Reply::Tool], &[]);
    refuse(&rig, "DELETE");
    rig.run(Some(spec())).await;
    assert_eq!(ended(&rig.seen()), ["completed"]);
    assert!(rig.saved().is_some(), "it could not be removed");
    {
        let storage = rig.processor.session_manager.storage();
        let conn = storage.conn_lock_for_test().expect("lock");
        conn.execute_batch("DROP TRIGGER refuse").expect("dropped");
    }
    let gone = async {
        while rig.saved().is_some() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let gone = tokio::time::timeout(Duration::from_secs(20), gone).await;
    gone.expect("it is removed later");
}

/// The window looks for abandoned loops every 10 seconds. That may not write, and so
/// wait for another writer, while there is none.
#[tokio::test]
async fn test_looking_for_abandoned_loops_does_not_write() {
    let rig = Rig::new(&json!({}), &[Reply::Held("done")], &[]);
    run_and(&rig, spec(), || rig.agent_requests() == 1, async {
        refuse(&rig, "UPDATE");
        let paused = rig.processor.pause_abandoned_loops();
        assert_eq!(paused.expect("nothing is written"), 0);
        rig.release();
    })
    .await;
}

/// Another process's owner at `now_ms`.
fn another(now_ms: i64) -> codemason_agent::storage::RunOwner<'static> {
    codemason_agent::storage::RunOwner {
        token: "another",
        now_ms,
        stale_before_ms: 0,
    }
}

/// Stores a loop of the session that another process runs since `now_ms`.
fn store_of_another(rig: &Rig, now_ms: i64) -> SavedLoop {
    let run = SavedLoop {
        session_id: rig.session_id.clone(),
        spec: serde_json::to_string(&spec()).expect("JSON"),
        state: LoopRunState::Running,
        steps: 7,
        tokens: 110,
        goal_checks: 0,
        pause_reason: None,
        last_check: None,
        started_at: now_ms / 1000,
        changed_at: now_ms / 1000,
    };
    let storage = rig.processor.session_manager.storage();
    assert!(storage.begin_loop(&run, another(now_ms)).expect("stored"));
    rig.saved().expect("stored")
}

/// Two would write to the same files.
#[tokio::test]
async fn test_new_loop_is_refused_beside_one_of_another_process() {
    let rig = Rig::new(&json!({}), &[], &[]);
    let row = store_of_another(&rig, chrono::Utc::now().timestamp_millis());
    let storage = rig.processor.session_manager.storage();
    let files = storage.set_loop_files(&rig.session_id, "its files");
    files.expect("recorded");
    assert!(!rig.processor.start_loop(&rig.session_id, spec()).await);
    assert!(!rig.processor.loop_active(&rig.session_id).await);
    assert_eq!(rig.saved(), Some(row));
    let files = storage.loop_files(&rig.session_id).expect("read");
    assert_eq!(files.as_deref(), Some("its files"));
}

const SECOND: i64 = 1000;
const HOUR: i64 = 3600 * SECOND;

/// The computer sleeps for an hour. Then the loops of the other processes were
/// silent too, and each reports within 10 seconds.
#[tokio::test]
async fn test_waking_up_pauses_no_loop_that_runs_elsewhere() {
    let rig = Rig::new(&json!({}), &[], &[]);
    let start = chrono::Utc::now().timestamp_millis();
    store_of_another(&rig, start);
    let look = |at| rig.processor.pause_abandoned_loops_at(start + at);
    for at in [0, 10 * SECOND, HOUR, HOUR + 2 * SECOND] {
        assert_eq!(look(at).expect("a look"), 0, "{at}");
    }
    let storage = rig.processor.session_manager.storage();
    let beat = storage.beat_loop(&rig.session_id, another(start + HOUR + 9 * SECOND));
    assert!(beat.expect("a beat"));
    for at in [10, 20, 30, 60] {
        assert_eq!(look(HOUR + at * SECOND).expect("a look"), 0, "{at}");
    }
    assert_eq!(rig.saved().expect("stored").state, LoopRunState::Running);
}

/// One that does not report after the sleep has lost its process.
#[tokio::test]
async fn test_waking_up_pauses_a_loop_that_stays_silent() {
    let rig = Rig::new(&json!({}), &[], &[]);
    let start = chrono::Utc::now().timestamp_millis();
    store_of_another(&rig, start);
    let look = |at| rig.processor.pause_abandoned_loops_at(start + at);
    let looks = [0, HOUR, HOUR + 10 * SECOND, HOUR + 20 * SECOND];
    let paused = looks.map(|at| look(at).expect("a look"));
    assert_eq!(paused, [0, 0, 0, 1]);
}

/// The app was started again after a crash: no need to wait.
#[tokio::test]
async fn test_first_look_pauses_a_silent_loop() {
    let rig = Rig::new(&json!({}), &[], &[]);
    let start = chrono::Utc::now().timestamp_millis();
    store_of_another(&rig, start);
    let paused = rig.processor.pause_abandoned_loops_at(start + HOUR);
    assert_eq!(paused.expect("a look"), 1);
}

/// An idle window looks rarely, which must not hide a crash for good.
#[tokio::test]
async fn test_rare_looks_pause_a_silent_loop() {
    let rig = Rig::new(&json!({}), &[], &[]);
    let start = chrono::Utc::now().timestamp_millis();
    store_of_another(&rig, start);
    let look = |at| rig.processor.pause_abandoned_loops_at(start + at);
    let paused = [0, HOUR, 2 * HOUR].map(|at| look(at).expect("a look"));
    assert_eq!(paused, [0, 0, 1]);
}

/// Each time the other process reports once before the computer sleeps again.
#[tokio::test]
async fn test_short_wakes_pause_no_loop_that_runs_elsewhere() {
    let rig = Rig::new(&json!({}), &[], &[]);
    let start = chrono::Utc::now().timestamp_millis();
    store_of_another(&rig, start);
    let storage = rig.processor.session_manager.storage();
    for wake in 0..4 {
        let at = start + wake * HOUR;
        let look = rig.processor.pause_abandoned_loops_at(at);
        assert_eq!(look.expect("a look"), 0, "wake {wake}");
        let beat = storage.beat_loop(&rig.session_id, another(at + 9 * SECOND));
        assert!(beat.expect("a beat"));
    }
}
