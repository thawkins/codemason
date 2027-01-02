//! Tests for workflow run records: ownership, attempts, decisions, cancelling
//! and the migration that adds the tables.
//!
//! Two processes on one database are played by two [`Storage`] handles on one
//! file under `target/temp/`.

use std::path::Path;
use std::sync::Barrier;

use codemason_storage::{
    CancelOutcome, DecideOutcome, Heartbeat, NewWorkflowRun, SCHEMA_VERSION, SessionKind, Storage,
    WaitingWorkflowRun, WorkflowRunHead, WorkflowRunRow, WorkflowRunStatus, WorkflowStepRow,
    WorkflowStepStatus,
};

const START: i64 = 1_000;

fn new_run(id: &str) -> NewWorkflowRun {
    NewWorkflowRun {
        id: id.into(),
        name: "release".into(),
        source: r#"{"version":1}"#.into(),
        inputs_json: r#"{"goal":"ship"}"#.into(),
        blueprints_json: None,
        working_dir: "/work".into(),
        run_session_id: "run-session".into(),
        starter_session_id: Some("starter".into()),
    }
}

/// A database holding the live run `r`, owned by `a` since [`START`].
fn live_run() -> Storage {
    let storage = Storage::open_in_memory().unwrap();
    storage
        .insert_workflow_run(&new_run("r"), "a", START)
        .unwrap();
    storage
}

fn start(storage: &Storage, step: &str, status: WorkflowStepStatus) -> u32 {
    storage
        .start_workflow_step("r", "a", step, status, false, START)
        .unwrap()
        .unwrap()
}

fn finish(storage: &Storage, step: &str, attempt: u32) -> bool {
    storage
        .finish_workflow_step("r", "a", step, attempt, "done", "out", None, START + 1)
        .unwrap()
}

fn run(storage: &Storage) -> WorkflowRunRow {
    storage.workflow_run("r").unwrap().unwrap()
}

/// Everything stored about the run, to show that a call changed nothing.
fn stored(storage: &Storage) -> (WorkflowRunRow, Vec<WorkflowStepRow>) {
    (run(storage), storage.workflow_steps("r").unwrap())
}

/// `(step, attempt, status)` of every step.
fn steps(storage: &Storage) -> Vec<(String, u32, WorkflowStepStatus)> {
    storage
        .workflow_steps("r")
        .unwrap()
        .into_iter()
        .map(|s| (s.step, s.attempt, s.status))
        .collect()
}

#[test]
fn run_and_step_records_round_trip() {
    let storage = live_run();
    assert_eq!(
        run(&storage),
        WorkflowRunRow {
            id: "r".into(),
            name: "release".into(),
            source: r#"{"version":1}"#.into(),
            inputs_json: r#"{"goal":"ship"}"#.into(),
            blueprints_json: None,
            working_dir: "/work".into(),
            run_session_id: "run-session".into(),
            starter_session_id: Some("starter".into()),
            status: WorkflowRunStatus::Running,
            reason: None,
            cancel_requested: false,
            owner: Some("a".into()),
            heartbeat_ms: START,
            active_ms: 0,
            agent_starts: 0,
            started_ms: START,
            ended_ms: None,
            from_job: false,
        }
    );
    let attempt = storage
        .start_workflow_step("r", "a", "build", WorkflowStepStatus::Running, true, 1_100)
        .unwrap();
    assert_eq!(attempt, Some(1));
    assert!(
        storage
            .set_workflow_step_session("r", "a", "build", 1, "step-session")
            .unwrap()
    );
    assert!(
        storage
            .finish_workflow_step("r", "a", "build", 1, "failed", "text", Some("why"), 1_200)
            .unwrap()
    );
    assert_eq!(
        storage.workflow_steps("r").unwrap(),
        [WorkflowStepRow {
            run_id: "r".into(),
            step: "build".into(),
            attempt: 1,
            status: WorkflowStepStatus::Finished,
            exit: Some("failed".into()),
            output: Some("text".into()),
            reason: Some("why".into()),
            session_id: Some("step-session".into()),
            finish_order: Some(1),
            started_ms: 1_100,
            ended_ms: Some(1_200),
        }]
    );
    assert_eq!(run(&storage).agent_starts, 1);
    assert_eq!(storage.workflow_run("ghost").unwrap(), None);
}

#[test]
fn heartbeat_adds_active_time() {
    let storage = live_run();
    storage
        .heartbeat_workflow_run("r", "a", 3_000, 2_000)
        .unwrap();
    assert_eq!(
        storage
            .heartbeat_workflow_run("r", "a", 4_000, 1_000)
            .unwrap(),
        Some(Heartbeat {
            cancel_requested: false,
            active_ms: 3_000
        })
    );
    assert_eq!(run(&storage).heartbeat_ms, 4_000);
}

#[test]
fn a_run_kept_alive_changes_only_its_heartbeat() {
    let storage = live_run();
    let mut expected = stored(&storage);
    storage.keep_workflow_run_alive("r", "a", 4_000).unwrap();
    expected.0.heartbeat_ms = 4_000;
    assert_eq!(stored(&storage), expected);

    // The runner itself was heard of later, or another process has the run now.
    storage.keep_workflow_run_alive("r", "a", 3_000).unwrap();
    storage.keep_workflow_run_alive("r", "b", 5_000).unwrap();
    assert_eq!(stored(&storage), expected);
}

#[test]
fn second_claim_of_a_live_run_is_refused() {
    let storage = live_run();
    let before = stored(&storage);
    // A heartbeat exactly at the limit is not older than it.
    assert_eq!(
        storage.claim_workflow_run("r", "b", 2_000, START).unwrap(),
        None
    );
    assert_eq!(stored(&storage), before);
    assert_eq!(
        storage
            .claim_workflow_run("ghost", "b", 2_000, START)
            .unwrap(),
        None
    );
}

#[test]
fn stale_run_is_claimed_and_the_old_owner_cannot_write() {
    let storage = live_run();
    start(&storage, "wait", WorkflowStepStatus::Waiting);
    assert_eq!(
        storage
            .claim_workflow_run("r", "b", 90_000, START + 1)
            .unwrap(),
        Some(0)
    );
    assert_eq!(run(&storage).owner.as_deref(), Some("b"));
    assert_eq!(run(&storage).heartbeat_ms, 90_000);
    // A running step of the new owner, which the old one must not touch.
    storage
        .start_workflow_step("r", "b", "x", WorkflowStepStatus::Running, true, 90_000)
        .unwrap()
        .unwrap();

    let before = stored(&storage);
    assert_eq!(
        storage.heartbeat_workflow_run("r", "a", 91_000, 5).unwrap(),
        None
    );
    assert_eq!(
        storage
            .start_workflow_step("r", "a", "y", WorkflowStepStatus::Running, true, 91_000)
            .unwrap(),
        None
    );
    assert!(
        !storage
            .set_workflow_step_session("r", "a", "x", 1, "s")
            .unwrap()
    );
    assert!(!finish(&storage, "x", 1));
    assert!(!storage.park_workflow_run("r", "a", 99).unwrap());
    assert!(
        !storage
            .end_workflow_run("r", "a", WorkflowRunStatus::Completed, None, 91_000)
            .unwrap()
    );
    assert_eq!(stored(&storage), before);
}

#[test]
fn claim_marks_running_steps_interrupted_but_keeps_waiting() {
    let storage = live_run();
    let done = start(&storage, "done", WorkflowStepStatus::Running);
    assert!(finish(&storage, "done", done));
    start(&storage, "build", WorkflowStepStatus::Running);
    start(&storage, "accept", WorkflowStepStatus::Waiting);
    assert_eq!(
        storage
            .claim_workflow_run("r", "b", 90_000, START + 1)
            .unwrap(),
        Some(1)
    );
    assert_eq!(
        steps(&storage),
        [
            ("done".into(), 1, WorkflowStepStatus::Finished),
            ("build".into(), 1, WorkflowStepStatus::Interrupted),
            ("accept".into(), 1, WorkflowStepStatus::Waiting),
        ]
    );
}

/// The place must come from the claim's own transaction. Read after it, it
/// would include what finished in between.
#[test]
fn claim_returns_the_last_finish_order_of_its_run() {
    let storage = live_run();
    storage
        .insert_workflow_run(&new_run("other"), "a", START)
        .unwrap();
    for _ in 0..3 {
        let attempt = storage
            .start_workflow_step("other", "a", "x", WorkflowStepStatus::Running, false, START)
            .unwrap()
            .unwrap();
        assert!(
            storage
                .finish_workflow_step("other", "a", "x", attempt, "done", "", None, START)
                .unwrap()
        );
    }
    for _ in 0..2 {
        let build = start(&storage, "build", WorkflowStepStatus::Running);
        assert!(finish(&storage, "build", build));
    }
    start(&storage, "accept", WorkflowStepStatus::Waiting);

    let claimed = storage.claim_workflow_run("r", "b", 90_000, START + 1);

    assert_eq!(claimed.unwrap(), Some(2));
    storage
        .decide_workflow_step("r", "accept", None, "approved", "", START)
        .unwrap();
    let news = storage.finished_workflow_steps("r", 2).unwrap();
    assert_eq!(news.len(), 1);
    assert_eq!(news[0].step, "accept");
}

#[test]
fn released_run_can_be_claimed_at_once_and_its_owner_cannot_write() {
    let storage = live_run();
    let build = start(&storage, "build", WorkflowStepStatus::Running);
    start(&storage, "accept", WorkflowStepStatus::Waiting);

    assert!(storage.release_workflow_run("r", "a").unwrap());

    assert_eq!(run(&storage).owner, None);
    assert_eq!(run(&storage).status, WorkflowRunStatus::Running);
    assert_eq!(
        steps(&storage),
        [
            ("build".into(), 1, WorkflowStepStatus::Interrupted),
            ("accept".into(), 1, WorkflowStepStatus::Waiting),
        ]
    );
    let released = stored(&storage);
    assert!(!finish(&storage, "build", build));
    let ended = storage.end_workflow_run("r", "a", WorkflowRunStatus::Completed, None, START);
    assert!(!ended.unwrap());
    assert_eq!(stored(&storage), released);
    // No heartbeat is old enough here: only the missing owner allows it.
    let claimed = storage.claim_workflow_run("r", "b", START, i64::MIN);
    assert_eq!(claimed.unwrap(), Some(0));
}

#[test]
fn only_the_owner_releases_a_run() {
    let storage = live_run();
    start(&storage, "build", WorkflowStepStatus::Running);
    let live = stored(&storage);
    assert!(!storage.release_workflow_run("r", "b").unwrap());
    assert_eq!(stored(&storage), live);

    let ended = storage.end_workflow_run("r", "a", WorkflowRunStatus::Failed, None, START);
    assert!(ended.unwrap());
    let ended = stored(&storage);
    assert!(!storage.release_workflow_run("r", "a").unwrap());
    assert_eq!(stored(&storage), ended);
}

#[test]
fn attempts_only_increase() {
    let storage = live_run();
    assert_eq!(start(&storage, "build", WorkflowStepStatus::Running), 1);
    assert!(finish(&storage, "build", 1));
    assert_eq!(start(&storage, "build", WorkflowStepStatus::Running), 2);
    // Another step counts for itself.
    assert_eq!(start(&storage, "test", WorkflowStepStatus::Running), 1);
    // An interrupted attempt is kept and still counts.
    assert_eq!(
        storage
            .claim_workflow_run("r", "b", 90_000, START + 1)
            .unwrap(),
        Some(1)
    );
    assert_eq!(
        storage
            .start_workflow_step(
                "r",
                "b",
                "build",
                WorkflowStepStatus::Running,
                false,
                90_000
            )
            .unwrap(),
        Some(3)
    );
    assert_eq!(
        run(&storage).agent_starts,
        0,
        "only agent steps count as agent starts"
    );
}

#[test]
fn a_step_starts_only_as_running_or_waiting() {
    let storage = live_run();
    for status in [
        WorkflowStepStatus::Finished,
        WorkflowStepStatus::Interrupted,
        WorkflowStepStatus::Cancelled,
    ] {
        assert!(
            storage
                .start_workflow_step("r", "a", "x", status, true, START)
                .is_err(),
            "{status:?}"
        );
    }
    assert_eq!(storage.workflow_steps("r").unwrap(), []);
}

#[test]
fn a_step_with_a_waiting_attempt_cannot_start_again() {
    let storage = live_run();
    start(&storage, "accept", WorkflowStepStatus::Waiting);
    let before = stored(&storage);
    for status in [WorkflowStepStatus::Waiting, WorkflowStepStatus::Running] {
        let again = storage.start_workflow_step("r", "a", "accept", status, true, START);
        assert!(
            again.unwrap_err().to_string().contains("accept"),
            "{status:?}"
        );
    }
    assert_eq!(stored(&storage), before);
    // Once decided, a later round may ask again.
    storage
        .decide_workflow_step("r", "accept", None, "rejected", "", 1_500)
        .unwrap();
    assert_eq!(start(&storage, "accept", WorkflowStepStatus::Waiting), 2);
}

#[test]
fn finished_steps_are_read_in_finish_order() {
    let storage = live_run();
    for step in ["a", "b", "c"] {
        start(&storage, step, WorkflowStepStatus::Running);
    }
    for step in ["c", "a"] {
        assert!(finish(&storage, step, 1));
    }
    // A step finishes once: the first result and its place are kept.
    assert!(!finish(&storage, "c", 1));
    let read = |after| -> Vec<(String, Option<i64>)> {
        storage
            .finished_workflow_steps("r", after)
            .unwrap()
            .into_iter()
            .map(|s| (s.step, s.finish_order))
            .collect()
    };
    assert_eq!(read(0), [("c".into(), Some(1)), ("a".into(), Some(2))]);
    assert_eq!(read(1), [("a".into(), Some(2))]);
    assert_eq!(read(2), []);
}

#[test]
fn decision_before_parking_blocks_the_park() {
    let storage = live_run();
    start(&storage, "build", WorkflowStepStatus::Running);
    assert!(finish(&storage, "build", 1));
    start(&storage, "accept", WorkflowStepStatus::Waiting);
    assert_eq!(
        storage
            .decide_workflow_step("r", "accept", None, "approved", "ok", 1_500)
            .unwrap(),
        DecideOutcome::Recorded
    );
    // The runner has only seen `build`.
    assert!(!storage.park_workflow_run("r", "a", 1).unwrap());
    assert_eq!(run(&storage).status, WorkflowRunStatus::Running);
    assert_eq!(run(&storage).owner.as_deref(), Some("a"));
    let news = storage.finished_workflow_steps("r", 1).unwrap();
    assert_eq!(news.len(), 1);
    assert_eq!(news[0].exit.as_deref(), Some("approved"));
    assert_eq!(news[0].output.as_deref(), Some("ok"));
    assert_eq!(news[0].ended_ms, Some(1_500));
    // Having seen the decision, it may park.
    assert!(storage.park_workflow_run("r", "a", 2).unwrap());
}

#[test]
fn decision_after_parking_is_claimable_once() {
    let dir = crate::test_temp_dir().unwrap();
    let path = dir.path().join("codemason.db");
    let storage = Storage::open(&path).unwrap();
    storage
        .insert_workflow_run(&new_run("r"), "a", START)
        .unwrap();
    start(&storage, "accept", WorkflowStepStatus::Waiting);
    assert!(storage.park_workflow_run("r", "a", 0).unwrap());
    assert_eq!(run(&storage).status, WorkflowRunStatus::Waiting);
    assert_eq!(run(&storage).owner, None);
    assert_eq!(
        storage
            .decide_workflow_step("r", "accept", None, "approved", "", 1_500)
            .unwrap(),
        DecideOutcome::Recorded
    );

    // Two processes try to continue the run at the same moment.
    let barrier = Barrier::new(2);
    let claim = |owner: &str| {
        let other = Storage::open(&path).unwrap();
        barrier.wait();
        other
            .claim_workflow_run("r", owner, 2_000, 0)
            .unwrap()
            .is_some()
    };
    let (b, c) = std::thread::scope(|scope| {
        let b = scope.spawn(|| claim("b"));
        let c = scope.spawn(|| claim("c"));
        (b.join().unwrap(), c.join().unwrap())
    });
    assert!(b != c, "exactly one claim succeeds: b={b} c={c}");
    let owner = if b { "b" } else { "c" };
    assert_eq!(run(&storage).owner.as_deref(), Some(owner));
    assert_eq!(run(&storage).status, WorkflowRunStatus::Running);
}

#[test]
fn decision_and_finish_at_once_get_distinct_finish_orders() {
    const ROUNDS: i64 = 20;
    let dir = crate::test_temp_dir().unwrap();
    let path = dir.path().join("codemason.db");
    let runner = Storage::open(&path).unwrap();
    let person = Storage::open(&path).unwrap();
    runner
        .insert_workflow_run(&new_run("r"), "a", START)
        .unwrap();
    for _ in 0..ROUNDS {
        let build = start(&runner, "build", WorkflowStepStatus::Running);
        start(&runner, "accept", WorkflowStepStatus::Waiting);
        // A person decides at the moment the runner records a result.
        let barrier = Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                barrier.wait();
                assert!(finish(&runner, "build", build));
            });
            scope.spawn(|| {
                barrier.wait();
                assert_eq!(
                    person
                        .decide_workflow_step("r", "accept", None, "approved", "", 1_500)
                        .unwrap(),
                    DecideOutcome::Recorded
                );
            });
        });
    }
    let orders: Vec<Option<i64>> = runner
        .finished_workflow_steps("r", 0)
        .unwrap()
        .into_iter()
        .map(|s| s.finish_order)
        .collect();
    let expected: Vec<Option<i64>> = (1..=2 * ROUNDS).map(Some).collect();
    assert_eq!(orders, expected);
}

#[test]
fn decision_on_an_attempt_reaches_only_that_one() {
    let storage = live_run();
    let decide = |attempt, exit| {
        storage
            .decide_workflow_step("r", "accept", attempt, exit, "", 1_500)
            .unwrap()
    };
    assert_eq!(start(&storage, "accept", WorkflowStepStatus::Waiting), 1);
    assert_eq!(decide(Some(1), "rejected"), DecideOutcome::Recorded);
    assert_eq!(start(&storage, "accept", WorkflowStepStatus::Waiting), 2);

    let before = stored(&storage);
    for other in [1, 3] {
        assert_eq!(decide(Some(other), "approved"), DecideOutcome::NotWaiting);
        assert_eq!(stored(&storage), before);
    }
    // Without an attempt, the one that waits.
    assert_eq!(decide(None, "approved"), DecideOutcome::Recorded);
}

#[test]
fn second_decision_is_not_waiting() {
    let storage = live_run();
    start(&storage, "accept", WorkflowStepStatus::Waiting);
    start(&storage, "build", WorkflowStepStatus::Running);
    let decide = |step, exit, note| {
        storage
            .decide_workflow_step("r", step, None, exit, note, 1_500)
            .unwrap()
    };
    assert_eq!(
        decide("accept", "approved", "first"),
        DecideOutcome::Recorded
    );
    let before = stored(&storage);
    assert_eq!(
        decide("accept", "rejected", "second"),
        DecideOutcome::NotWaiting
    );
    assert_eq!(
        decide("build", "approved", ""),
        DecideOutcome::NotWaiting,
        "a running step takes no decision"
    );
    assert_eq!(decide("ghost", "approved", ""), DecideOutcome::NotWaiting);
    assert_eq!(stored(&storage), before);
    assert_eq!(before.1[0].output.as_deref(), Some("first"));
}

#[test]
fn ending_a_run_cancels_leftover_steps_and_is_final() {
    let storage = live_run();
    start(&storage, "done", WorkflowStepStatus::Running);
    assert!(finish(&storage, "done", 1));
    start(&storage, "build", WorkflowStepStatus::Running);
    start(&storage, "accept", WorkflowStepStatus::Waiting);
    for status in [WorkflowRunStatus::Running, WorkflowRunStatus::Waiting] {
        assert!(
            storage
                .end_workflow_run("r", "a", status, None, 5_000)
                .is_err(),
            "{status:?} does not end a run"
        );
    }
    assert!(
        storage
            .end_workflow_run("r", "a", WorkflowRunStatus::Failed, Some("why"), 5_000)
            .unwrap()
    );
    let ended = run(&storage);
    assert_eq!(ended.status, WorkflowRunStatus::Failed);
    assert_eq!(ended.reason.as_deref(), Some("why"));
    assert_eq!(ended.ended_ms, Some(5_000));
    assert_eq!(
        steps(&storage),
        [
            ("done".into(), 1, WorkflowStepStatus::Finished),
            ("build".into(), 1, WorkflowStepStatus::Cancelled),
            ("accept".into(), 1, WorkflowStepStatus::Cancelled),
        ]
    );

    let before = stored(&storage);
    assert_eq!(
        storage
            .decide_workflow_step("r", "accept", None, "approved", "", 6_000)
            .unwrap(),
        DecideOutcome::RunEnded
    );
    assert_eq!(
        storage
            .claim_workflow_run("r", "b", 90_000, 80_000)
            .unwrap(),
        None
    );
    assert!(
        !storage
            .end_workflow_run("r", "a", WorkflowRunStatus::Completed, None, 6_000)
            .unwrap()
    );
    assert_eq!(stored(&storage), before);
}

#[test]
fn cancel_live_parked_and_ended_runs() {
    // Live: only flagged, and the owner sees it and cannot park.
    let storage = live_run();
    start(&storage, "accept", WorkflowStepStatus::Waiting);
    assert_eq!(
        storage.request_workflow_cancel("r", 2_000, START).unwrap(),
        CancelOutcome::Requested
    );
    assert_eq!(run(&storage).status, WorkflowRunStatus::Running);
    assert!(!storage.park_workflow_run("r", "a", 0).unwrap());
    let beat = storage.heartbeat_workflow_run("r", "a", 2_000, 0).unwrap();
    assert!(beat.unwrap().cancel_requested);

    // Stale: ended at once, and the old owner cannot write.
    assert_eq!(
        storage
            .request_workflow_cancel("r", 90_000, 30_000)
            .unwrap(),
        CancelOutcome::Cancelled
    );
    assert_eq!(run(&storage).ended_ms, Some(90_000));
    assert_eq!(
        storage.heartbeat_workflow_run("r", "a", 91_000, 0).unwrap(),
        None
    );

    // Parked: ended at once, however recent its heartbeat.
    let storage = live_run();
    start(&storage, "accept", WorkflowStepStatus::Waiting);
    assert!(storage.park_workflow_run("r", "a", 0).unwrap());
    assert_eq!(
        storage.request_workflow_cancel("r", 2_000, 0).unwrap(),
        CancelOutcome::Cancelled
    );
    assert_eq!(run(&storage).status, WorkflowRunStatus::Cancelled);
    assert_eq!(
        steps(&storage),
        [("accept".into(), 1, WorkflowStepStatus::Cancelled)]
    );

    // Ended: nothing changes.
    let before = stored(&storage);
    assert_eq!(
        storage.request_workflow_cancel("r", 3_000, 0).unwrap(),
        CancelOutcome::AlreadyEnded
    );
    assert_eq!(stored(&storage), before);
}

#[test]
fn decide_and_cancel_report_a_missing_run() {
    let storage = live_run();
    let decided = storage.decide_workflow_step("ghost", "accept", None, "approved", "", START);
    assert!(decided.unwrap_err().to_string().contains("ghost"));
    let cancelled = storage.request_workflow_cancel("ghost", START, 0);
    assert!(cancelled.unwrap_err().to_string().contains("ghost"));
}

#[test]
fn runs_are_listed_newest_first() {
    let storage = Storage::open_in_memory().unwrap();
    for (id, at) in [("old", 1), ("new", 3), ("mid", 2)] {
        storage.insert_workflow_run(&new_run(id), "a", at).unwrap();
    }
    let ids = |limit| -> Vec<String> {
        let runs = storage.workflow_runs(limit).unwrap();
        runs.into_iter().map(|r| r.id).collect()
    };
    assert_eq!(ids(10), ["new", "mid", "old"]);
    assert_eq!(ids(2), ["new", "mid"]);
}

#[test]
fn run_heads_filter_by_folder_and_count() {
    let storage = Storage::open_in_memory().unwrap();
    for (id, folder, started) in [("a1", "a", 1), ("b1", "b", 2), ("a2", "a", 3)] {
        let run = NewWorkflowRun {
            working_dir: folder.into(),
            ..new_run(id)
        };
        storage.insert_workflow_run(&run, "o", started).unwrap();
    }
    let ids = |folder, limit| {
        storage
            .workflow_run_heads(folder, limit)
            .unwrap()
            .into_iter()
            .map(|head| head.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(Some("a"), 1), ["a2"]);
    assert_eq!(ids(Some("a"), 5), ["a2", "a1"]);
    assert_eq!(ids(None, 2), ["a2", "b1"]);

    // Only an approval that still waits counts.
    for (run, status) in [
        ("a1", WorkflowStepStatus::Waiting),
        ("b1", WorkflowStepStatus::Running),
        ("a2", WorkflowStepStatus::Waiting),
    ] {
        storage
            .start_workflow_step(run, "o", "ask", status, false, START)
            .unwrap()
            .unwrap();
    }
    storage
        .decide_workflow_step("a2", "ask", None, "approved", "", START)
        .unwrap();

    let heads = storage.workflow_run_heads(None, 3).unwrap();
    let waiting: Vec<_> = heads.iter().map(|head| head.has_waiting_step).collect();
    assert_eq!(waiting, [false, false, true]);
    assert_eq!(
        heads[2],
        WorkflowRunHead {
            id: "a1".into(),
            name: "release".into(),
            working_dir: "a".into(),
            status: WorkflowRunStatus::Running,
            owner: Some("o".into()),
            heartbeat_ms: 1,
            started_ms: 1,
            has_waiting_step: true,
        }
    );
}

/// A run waits once, since the first of its approvals that is open, until all are
/// decided or it has ended.
#[test]
fn runs_that_wait_for_an_approval_are_listed_once() {
    let storage = Storage::open_in_memory().unwrap();
    let wait = |run: &str, step: &str, at| {
        let waiting = WorkflowStepStatus::Waiting;
        let started = storage.start_workflow_step(run, "a", step, waiting, false, at);
        assert_eq!(started.unwrap(), Some(1));
    };
    for id in ["late", "early", "works", "ends"] {
        let mut run = new_run(id);
        run.run_session_id = format!("{id}-session");
        run.starter_session_id = (id != "late").then(|| "starter".to_string());
        storage.insert_workflow_run(&run, "a", START).unwrap();
    }
    wait("late", "accept", START + 30);
    wait("early", "accept", START + 10);
    wait("early", "ship", START + 20);
    wait("ends", "accept", START + 5);
    let running = WorkflowStepStatus::Running;
    let started = storage.start_workflow_step("works", "a", "build", running, true, START);
    assert_eq!(started.unwrap(), Some(1));
    let cancelled = storage.request_workflow_cancel("ends", START + 40, START + 40);
    assert_eq!(cancelled.unwrap(), CancelOutcome::Cancelled);

    let entry = |id: &str, starter: Option<&str>, since| WaitingWorkflowRun {
        id: id.into(),
        run_session_id: format!("{id}-session"),
        starter_session_id: starter.map(Into::into),
        waiting_since_ms: since,
        kind: codemason_types::WaitKind::Approval,
    };
    let early = entry("early", Some("starter"), START + 10);
    let late = entry("late", None, START + 30);
    assert_eq!(storage.waiting_workflow_runs().unwrap(), [early, late]);

    // A parked run waits too.
    assert!(storage.park_workflow_run("late", "a", 0).unwrap());
    let decide = |run, step| {
        let decided = storage.decide_workflow_step(run, step, None, "approved", "", START + 50);
        assert_eq!(decided.unwrap(), DecideOutcome::Recorded);
    };
    decide("early", "accept");
    let late = entry("late", None, START + 30);
    let early = entry("early", Some("starter"), START + 20);
    assert_eq!(storage.waiting_workflow_runs().unwrap(), [early, late]);
    decide("early", "ship");
    decide("late", "accept");
    assert_eq!(storage.waiting_workflow_runs().unwrap(), []);
}

#[test]
fn prefix_treats_percent_and_underscore_literally() {
    let storage = Storage::open_in_memory().unwrap();
    for id in ["ab1", "a_2", "a%3", "Ab4"] {
        storage
            .insert_workflow_run(&new_run(id), "a", START)
            .unwrap();
    }
    let ids = |prefix| -> Vec<String> {
        let runs = storage.workflow_runs_by_prefix(prefix).unwrap();
        runs.into_iter().map(|r| r.id).collect()
    };
    assert_eq!(ids("a_"), ["a_2"]);
    assert_eq!(ids("a%"), ["a%3"]);
    assert_eq!(ids("ab"), ["ab1"], "case matters");
    assert_eq!(ids("%"), [""; 0]);
}

/// Rewinds the database to what the release before workflow runs left behind.
fn rewind_to_version_27(path: &Path) {
    let storage = Storage::open(path).unwrap();
    let guard = storage.conn_lock_for_test().unwrap();
    guard
        .execute_batch(
            "DROP TABLE workflow_steps;
             DROP TABLE workflow_runs;
             UPDATE settings SET value = '27' WHERE key = 'schema_version';",
        )
        .unwrap();
}

#[test]
fn version_27_database_migrates() {
    let dir = crate::test_temp_dir().unwrap();
    let path = dir.path().join("codemason.db");
    Storage::open(&path)
        .unwrap()
        .create_session("s", "/work")
        .unwrap();
    rewind_to_version_27(&path);

    let storage = Storage::open(&path).unwrap();
    assert!(storage.get_session("s").unwrap().is_some());
    let version = storage.get_setting("schema_version").unwrap();
    assert_eq!(version, Some(SCHEMA_VERSION.to_string()));
    storage
        .insert_workflow_run(&new_run("r"), "a", START)
        .unwrap();
    assert_eq!(start(&storage, "build", WorkflowStepStatus::Running), 1);
}

#[test]
fn workflow_sessions_are_not_listed() {
    let storage = Storage::open_in_memory().unwrap();
    storage.create_session("mine", "/work").unwrap();
    storage
        .create_session_with("run", "/work", None, SessionKind::Workflow)
        .unwrap();
    assert_eq!(
        storage.session_kind("run").unwrap(),
        Some(SessionKind::Workflow)
    );
    let listed = storage.list_sessions().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, "mine");
    let grouped: Vec<String> = storage
        .list_sessions_grouped()
        .unwrap()
        .into_iter()
        .flat_map(|p| p.sessions)
        .map(|s| s.id)
        .collect();
    assert_eq!(grouped, ["mine"]);
}

#[test]
fn a_workflow_session_does_not_block_archiving_its_project() {
    let storage = Storage::open_in_memory().unwrap();
    // A run from the command line, a step of it, and an agent the step started.
    for (id, parent, kind) in [
        ("run", None, SessionKind::Workflow),
        ("step", Some("run"), SessionKind::Subagent),
        ("helper", Some("step"), SessionKind::Subagent),
    ] {
        storage
            .create_session_with(id, "/work", parent, kind)
            .unwrap();
    }
    storage.create_session("mine", "/work").unwrap();
    let project = storage.get_project_by_worktree("/work").unwrap().unwrap();
    let refused = storage.archive_project(&project.id).unwrap_err();
    assert!(
        refused.to_string().contains("1 live session"),
        "only the visible session counts: {refused}"
    );
    storage.archive_session("mine").unwrap();
    storage.archive_project(&project.id).unwrap();
    assert_eq!(storage.list_projects().unwrap(), []);
}
