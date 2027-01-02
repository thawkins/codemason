//! Tests for the link between the run of a scheduled job and the workflow run
//! it started: how that one stands, what holds the next start back, settling
//! and the approvals that wait.
//!
//! Two processes on one database are played by two [`Storage`] handles on one
//! file under `target/temp/`.

use std::sync::Barrier;

use chrono::{DateTime, TimeDelta, Utc};
use codemason_storage::{
    AppJob, ClaimOutcome, DecideOutcome, Hold, JobSource, NewWorkflowRun, RunOutcome, RunOwner,
    RunStanding, RunTrigger, ScheduledRun, SessionCheckout, SessionKind, SettleRule, Settled,
    Storage, TimerClaim, WaitingStep, WorkflowRunStatus, WorkflowStepStatus,
};

const SCHEDULE: &str = "every 1h";
const NOW: i64 = 1_000_000_000;
const MINUTE: i64 = 60_000;
const GOING: &str = "the previous run is still going";
const WAITS: &str = "the previous run waits for an approval";
const INTERRUPTED: &str = "interrupted: continue it with `cdmn workflow resume 01234567`";
/// A workflow run whose id is longer than what a person types.
const LONG_ID: &str = "0123456789abcdef";

fn at(seconds: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(1_800_000_000 + seconds, 0).unwrap()
}

/// Process `token` at `now_ms`, for which a minute of silence is too long.
fn seen(token: &str, now_ms: i64) -> RunOwner<'_> {
    RunOwner {
        token,
        now_ms,
        stale_before_ms: now_ms - MINUTE,
    }
}

/// A run of job `job` in `/work` that runs a workflow.
fn run(id: &str, source: JobSource, trigger: RunTrigger) -> ScheduledRun {
    let mut run = ScheduledRun::start(
        id.into(),
        source,
        "job".into(),
        "/work".into(),
        trigger,
        "local".into(),
    );
    run.started_at = at(1);
    run.workflow = Some("release".into());
    run
}

/// [`run`] that runs an agent.
fn agent_run(id: &str, source: JobSource, trigger: RunTrigger) -> ScheduledRun {
    ScheduledRun {
        workflow: None,
        ..run(id, source, trigger)
    }
}

fn workflow_run(id: &str) -> NewWorkflowRun {
    NewWorkflowRun {
        id: id.into(),
        name: "release".into(),
        source: "{}".into(),
        inputs_json: "{}".into(),
        blueprints_json: None,
        working_dir: "/work".into(),
        run_session_id: format!("session-{id}"),
        starter_session_id: None,
    }
}

/// Records `job_run` for engine `a` and links the workflow run `id` to it, which
/// runner `w` owns.
fn link(storage: &Storage, job_run: &ScheduledRun, id: &str) {
    let recorded = storage.start_scheduled_run(job_run, seen("a", NOW));
    assert!(recorded.unwrap());
    let linked = storage.insert_job_workflow_run(&workflow_run(id), "w", &job_run.id, "a", NOW);
    assert!(linked.unwrap());
}

/// A database with the config job run `first`, linked to the running `wf`.
fn linked() -> Storage {
    let storage = Storage::open_in_memory().unwrap();
    let first = run("first", JobSource::Config, RunTrigger::Schedule);
    link(&storage, &first, "wf");
    storage
}

/// Runner `w` asks for the approval `step` of `wf`.
fn ask(storage: &Storage, step: &str) -> u32 {
    let waiting = WorkflowStepStatus::Waiting;
    let started = storage.start_workflow_step("wf", "w", step, waiting, false, NOW);
    started.unwrap().unwrap()
}

/// Runner `w` leaves `wf`, which only waits by now.
fn park(storage: &Storage) {
    assert!(storage.park_workflow_run("wf", "w", 0).unwrap());
}

fn answer(storage: &Storage, step: &str, now_ms: i64) {
    let decided = storage.decide_workflow_step("wf", step, None, "approved", "", now_ms);
    assert_eq!(decided.unwrap(), DecideOutcome::Recorded);
}

fn end(storage: &Storage, status: WorkflowRunStatus, reason: Option<&str>, now_ms: i64) {
    let ended = storage.end_workflow_run("wf", "w", status, reason, now_ms);
    assert!(ended.unwrap());
}

fn standing(storage: &Storage, now_ms: i64) -> RunStanding {
    let found = storage.run_standing("wf", seen("b", now_ms));
    found.unwrap().expect("a run")
}

fn holding(storage: &Storage, now_ms: i64) -> Option<Hold> {
    storage
        .holding_run(JobSource::Config, "job", "/work", seen("b", now_ms))
        .unwrap()
}

/// Settles `first` as engine `b`, which knows the job.
fn settle(storage: &Storage, now_ms: i64) -> Settled {
    let rule = SettleRule {
        at: seen("b", now_ms),
        announce: true,
        ended_before_ms: None,
    };
    storage.settle_job_run("first", &rule).unwrap()
}

fn open(steps: &[(&str, u32)]) -> Settled {
    let announce = steps.iter().map(|(step, attempt)| WaitingStep {
        step: (*step).to_string(),
        attempt: *attempt,
        kind: codemason_types::WaitKind::Approval,
    });
    Settled::Open {
        announce: announce.collect(),
    }
}

fn closed(settled: Settled) -> ScheduledRun {
    match settled {
        Settled::Closed(run) => *run,
        other => panic!("not closed: {other:?}"),
    }
}

/// Every run of the job but `first`: its outcome and detail.
fn others(storage: &Storage) -> Vec<(Option<RunOutcome>, Option<String>)> {
    let runs = storage.list_scheduled_runs(JobSource::Config, "job", 100);
    let mut others = runs.unwrap();
    others.retain(|run| run.id != "first");
    others
        .into_iter()
        .map(|run| (run.outcome, run.detail))
        .collect()
}

#[test]
fn each_row_of_the_standing_table() {
    // A runner that is heard of, and one that is not.
    let storage = linked();
    assert_eq!(standing(&storage, NOW + MINUTE), RunStanding::Running);
    let silent = NOW + MINUTE + 1;
    assert_eq!(standing(&storage, silent), RunStanding::Interrupted);
    // An approval beside a branch that runs does not make the run wait.
    ask(&storage, "accept");
    assert_eq!(standing(&storage, NOW), RunStanding::Running);
    assert_eq!(standing(&storage, silent), RunStanding::Interrupted);

    // Parked: it waits however long that takes.
    park(&storage);
    let days = NOW + 5000 * MINUTE;
    assert_eq!(standing(&storage, days), RunStanding::Waiting);
    // Answered: someone takes it up within a minute.
    answer(&storage, "accept", days);
    assert_eq!(standing(&storage, days), RunStanding::Running);
    let last = days + MINUTE - 1;
    assert_eq!(standing(&storage, last), RunStanding::Running);
    assert_eq!(standing(&storage, last + 1), RunStanding::Interrupted);

    let without_owner = linked();
    assert!(without_owner.release_workflow_run("wf", "w").unwrap());
    assert_eq!(standing(&without_owner, NOW), RunStanding::Interrupted);
    let without_steps = linked();
    park(&without_steps);
    assert_eq!(standing(&without_steps, NOW), RunStanding::Interrupted);

    for (status, outcome) in [
        (WorkflowRunStatus::Completed, RunOutcome::Success),
        (WorkflowRunStatus::Failed, RunOutcome::Error),
        (WorkflowRunStatus::Cancelled, RunOutcome::Cancelled),
    ] {
        let storage = linked();
        end(&storage, status, None, NOW);
        assert_eq!(standing(&storage, days), RunStanding::Ended(outcome));
    }
    let unknown = storage.run_standing("nothing", seen("b", NOW));
    assert_eq!(unknown.unwrap(), None);
}

/// Starts `next` as `trigger` does while `first` is unfinished; whether it runs.
fn start_next(storage: &Storage, next: &ScheduledRun) -> bool {
    let engine = seen("b", NOW);
    if next.trigger != RunTrigger::Schedule {
        return storage.start_scheduled_run(next, engine).unwrap();
    }
    let set = storage.set_scheduled_timer("job", "", SCHEDULE, at(0));
    set.unwrap();
    let claim = TimerClaim {
        run: next,
        timer_directory: "",
        schedule: SCHEDULE,
        expected_due: at(0),
        next_due: Some(at(3600)),
    };
    match storage.claim_scheduled_timer(&claim, engine).unwrap() {
        ClaimOutcome::Started => true,
        ClaimOutcome::Skipped => false,
        ClaimOutcome::NotClaimed => panic!("the timer is due"),
    }
}

#[test]
fn schedule_webhook_and_manual_are_held_while_running_and_while_waiting() {
    for (waits, hold, detail) in [(false, Hold::Running, GOING), (true, Hold::Waiting, WAITS)] {
        for (trigger, is_recorded) in [
            (RunTrigger::Schedule, true),
            (RunTrigger::Webhook, true),
            (RunTrigger::Manual, false),
        ] {
            let storage = linked();
            if waits {
                ask(&storage, "accept");
                park(&storage);
            }
            let case = format!("{trigger}, {hold:?}");
            assert_eq!(holding(&storage, NOW), Some(hold), "{case}");
            let next = run("next", JobSource::Config, trigger);
            assert!(!start_next(&storage, &next), "{case}");
            let skipped = (Some(RunOutcome::Skipped), Some(detail.to_string()));
            let expected = if is_recorded { vec![skipped] } else { vec![] };
            assert_eq!(others(&storage), expected, "{case}");
        }
    }
}

/// The same six starts with an agent: what holds is its own run, live or
/// suspended, and a webhook always runs.
#[test]
fn an_agent_job_is_held_as_before() {
    for is_suspended in [false, true] {
        for (trigger, runs_beside) in [
            (RunTrigger::Schedule, false),
            (RunTrigger::Webhook, true),
            (RunTrigger::Manual, false),
        ] {
            let storage = Storage::open_in_memory().unwrap();
            let first = agent_run("first", JobSource::Config, RunTrigger::Schedule);
            assert!(storage.start_scheduled_run(&first, seen("a", NOW)).unwrap());
            let beat = storage.heartbeat_scheduled_run("first", "a", NOW, is_suspended);
            assert!(beat.unwrap());
            let case = format!("{trigger}, suspended: {is_suspended}");
            // A suspended run of a config job holds nothing back.
            let hold = (!is_suspended).then_some(Hold::Running);
            assert_eq!(holding(&storage, NOW), hold, "{case}");

            let next = agent_run("next", JobSource::Config, trigger);
            let starts = runs_beside || is_suspended;
            assert_eq!(start_next(&storage, &next), starts, "{case}");
            let skipped = (Some(RunOutcome::Skipped), Some(GOING.to_string()));
            let expected = match (starts, trigger) {
                (true, _) => vec![(None, None)],
                (false, RunTrigger::Schedule) => vec![skipped],
                (false, RunTrigger::Webhook | RunTrigger::Manual) => vec![],
            };
            assert_eq!(others(&storage), expected, "{case}");
        }
    }
}

/// A job that was changed to run an agent while its last run waits.
#[test]
fn a_waiting_workflow_holds_an_agent_but_not_its_webhook() {
    let storage = linked();
    ask(&storage, "accept");
    park(&storage);
    let manual = agent_run("manual", JobSource::Config, RunTrigger::Manual);
    assert!(!start_next(&storage, &manual));
    let webhook = agent_run("webhook", JobSource::Config, RunTrigger::Webhook);
    assert!(start_next(&storage, &webhook));
}

#[test]
fn a_second_webhook_before_the_link_is_held() {
    let storage = Storage::open_in_memory().unwrap();
    let hook = |id: &str| run(id, JobSource::Config, RunTrigger::Webhook);
    let start = |id: &str, now_ms| {
        let started = storage.start_scheduled_run(&hook(id), seen("b", now_ms));
        started.unwrap()
    };
    let first = storage.start_scheduled_run(&hook("first"), seen("a", NOW));
    assert!(first.unwrap());
    assert!(!start("second", NOW));
    let skipped = (Some(RunOutcome::Skipped), Some(GOING.to_string()));
    assert_eq!(others(&storage), [skipped]);
    // Its engine died before there was a workflow run.
    assert!(start("third", NOW + MINUTE + 1));
}

#[test]
fn a_one_time_job_stays_due_behind_a_wait() {
    let storage = linked();
    ask(&storage, "accept");
    park(&storage);
    storage
        .set_scheduled_timer("job", "", "in 1h", at(0))
        .unwrap();
    let claim = |id: &str, now_ms| {
        let next = run(id, JobSource::Config, RunTrigger::Schedule);
        let claim = TimerClaim {
            run: &next,
            timer_directory: "",
            schedule: "in 1h",
            expected_due: at(0),
            next_due: None,
        };
        storage
            .claim_scheduled_timer(&claim, seen("b", now_ms))
            .unwrap()
    };
    for id in ["one", "two", "three"] {
        assert_eq!(claim(id, NOW), ClaimOutcome::Skipped);
    }
    let skipped = (Some(RunOutcome::Skipped), Some(WAITS.to_string()));
    assert_eq!(others(&storage), [skipped]);
    let timer = storage.scheduled_timer("job", "").unwrap().unwrap();
    assert!(!timer.done && timer.next_due == at(0));

    let cancelled = storage.request_workflow_cancel("wf", NOW, NOW - MINUTE);
    cancelled.unwrap();
    assert_eq!(claim("four", NOW), ClaimOutcome::Started);
}

#[test]
fn another_folder_is_held_for_an_app_job_only() {
    for (source, starts) in [(JobSource::App, false), (JobSource::Config, true)] {
        for waits in [false, true] {
            let storage = Storage::open_in_memory().unwrap();
            link(&storage, &run("first", source, RunTrigger::Manual), "wf");
            if waits {
                ask(&storage, "accept");
                park(&storage);
            }
            let mut next = run("next", source, RunTrigger::Manual);
            next.directory = "/elsewhere".into();
            let started = storage.start_scheduled_run(&next, seen("b", NOW));
            assert_eq!(started.unwrap(), starts, "{source}, waits: {waits}");
        }
    }
}

/// A job of the app that was started from another folder and whose workflow run
/// does not exist yet, because its engine still waits for something.
#[test]
fn an_app_job_is_held_before_the_link_in_any_folder() {
    for (source, held) in [
        (JobSource::App, Some(Hold::Running)),
        (JobSource::Config, None),
    ] {
        let storage = Storage::open_in_memory().unwrap();
        let mut first = run("first", source, RunTrigger::Webhook);
        first.directory = "/elsewhere".into();
        assert!(storage.start_scheduled_run(&first, seen("a", NOW)).unwrap());

        let hold = |now_ms| {
            let found = storage.holding_run(source, "job", "/work", seen("b", now_ms));
            found.unwrap()
        };
        assert_eq!(hold(NOW + MINUTE), held, "{source}");
        // Its engine is gone.
        assert_eq!(hold(NOW + MINUTE + 1), None, "{source}");
        let next = run("next", source, RunTrigger::Manual);
        let started = storage.start_scheduled_run(&next, seen("b", NOW));
        assert_eq!(started.unwrap(), held.is_none(), "{source}");
    }
}

/// Closes `first` because its runner is silent, and lets a person resume `wf`
/// at the time that is returned.
fn resumed() -> (Storage, i64) {
    let storage = linked();
    let late = NOW + 2 * MINUTE;
    let run = closed(settle(&storage, late));
    assert_eq!(run.outcome, Some(RunOutcome::Error));
    assert_eq!(holding(&storage, late), None);
    let claimed = storage.claim_workflow_run("wf", "person", late, late - MINUTE);
    assert!(claimed.unwrap().is_some());
    (storage, late)
}

#[test]
fn a_resumed_run_holds_back_again() {
    let (storage, late) = resumed();
    assert_eq!(holding(&storage, late), Some(Hold::Running));
    let next = run("next", JobSource::Config, RunTrigger::Manual);
    let start = || storage.start_scheduled_run(&next, seen("b", late)).unwrap();
    assert!(!start());
    let done = WorkflowRunStatus::Completed;
    let ended = storage.end_workflow_run("wf", "person", done, None, late);
    assert!(ended.unwrap());
    assert!(start());
}

#[test]
fn pruning_keeps_it() {
    let (storage, late) = resumed();
    for (id, seconds) in [("old", 2), ("new", 3)] {
        let done = ScheduledRun {
            started_at: at(seconds),
            ended_at: Some(at(seconds)),
            outcome: Some(RunOutcome::Success),
            ..agent_run(id, JobSource::Config, RunTrigger::Webhook)
        };
        assert!(storage.start_scheduled_run(&done, seen("b", late)).unwrap());
    }
    let prune = || storage.prune_scheduled_runs(JobSource::Config, "job", 1);
    assert_eq!(prune().unwrap(), 1, "only `old`");
    assert_eq!(holding(&storage, late), Some(Hold::Running));

    let done = WorkflowRunStatus::Completed;
    let ended = storage.end_workflow_run("wf", "person", done, None, late);
    assert!(ended.unwrap());
    assert_eq!(prune().unwrap(), 1);
    assert!(storage.get_scheduled_run("first").unwrap().is_none());
}

#[test]
fn the_link_is_stored_with_the_workflow_run() {
    let storage = linked();
    let first = storage.get_scheduled_run("first").unwrap().unwrap();
    assert_eq!(first.workflow.as_deref(), Some("release"));
    assert_eq!(first.workflow_run_id.as_deref(), Some("wf"));
    assert_eq!(first.session_id.as_deref(), Some("session-wf"));
    assert_eq!(first.standing, None);
    assert!(storage.workflow_run("wf").unwrap().unwrap().from_job);
    let by_hand = storage.insert_workflow_run(&workflow_run("other"), "w", NOW);
    by_hand.unwrap();
    assert!(!storage.workflow_run("other").unwrap().unwrap().from_job);
    assert_eq!(storage.open_job_workflow_runs().unwrap(), [first]);
}

#[test]
fn a_lost_job_run_gets_no_workflow_run() {
    let storage = Storage::open_in_memory().unwrap();
    let first = run("first", JobSource::Config, RunTrigger::Manual);
    let recorded = storage.start_scheduled_run(&first, seen("a", NOW));
    assert!(recorded.unwrap());
    let insert = |owner| {
        let new = workflow_run("wf");
        let linked = storage.insert_job_workflow_run(&new, "w", "first", owner, NOW);
        linked.unwrap()
    };
    assert!(!insert("b"), "another engine's run");
    // Its engine slept, and another one closed the run.
    let later = seen("b", NOW + 2 * MINUTE);
    assert_eq!(storage.interrupt_stale_scheduled_runs(later).unwrap(), 1);
    assert!(!insert("a"));
    assert_eq!(storage.workflow_run("wf").unwrap(), None);
    let stored = storage.get_scheduled_run("first").unwrap().unwrap();
    assert_eq!((stored.workflow_run_id, stored.session_id), (None, None));
}

#[test]
fn settling_closes_once() {
    for (status, outcome, reason) in [
        (WorkflowRunStatus::Completed, RunOutcome::Success, None),
        (
            WorkflowRunStatus::Failed,
            RunOutcome::Error,
            Some("step `test` failed"),
        ),
        (
            WorkflowRunStatus::Cancelled,
            RunOutcome::Cancelled,
            Some("cancelled by a person"),
        ),
    ] {
        let dir = crate::test_temp_dir().unwrap();
        let path = dir.path().join("codemason.db");
        let first = Storage::open(&path).unwrap();
        let second = Storage::open(&path).unwrap();
        let job_run = run("first", JobSource::Config, RunTrigger::Schedule);
        link(&first, &job_run, "wf");
        assert_eq!(settle(&first, NOW), open(&[]));
        end(&first, status, reason, NOW + 5);

        let together = Barrier::new(2);
        let results = std::thread::scope(|scope| {
            let handles = [&first, &second].map(|storage| {
                let together = &together;
                scope.spawn(move || {
                    together.wait();
                    settle(storage, NOW + 10)
                })
            });
            handles.map(|handle| handle.join().unwrap())
        });
        let unchanged = results.iter().filter(|it| **it == Settled::Unchanged);
        assert_eq!(unchanged.count(), 1, "{results:?}");
        let it = results.into_iter().find(|it| *it != Settled::Unchanged);
        let it = closed(it.unwrap());
        assert_eq!(it.outcome, Some(outcome));
        assert_eq!(it.detail.as_deref(), reason);
        assert_eq!(it.ended_at, DateTime::from_timestamp_millis(NOW + 5));
        assert_eq!(first.get_scheduled_run("first").unwrap(), Some(it));
        assert_eq!(first.open_job_workflow_runs().unwrap(), []);
    }
}

#[test]
fn closing_an_interrupted_run_takes_it_from_its_owner() {
    let storage = Storage::open_in_memory().unwrap();
    let first = run("first", JobSource::Config, RunTrigger::Schedule);
    link(&storage, &first, LONG_ID);
    let running = WorkflowStepStatus::Running;
    let step = storage.start_workflow_step(LONG_ID, "w", "build", running, true, NOW);
    assert_eq!(step.unwrap(), Some(1));
    let late = NOW + 2 * MINUTE;

    let it = closed(settle(&storage, late));

    assert_eq!(it.outcome, Some(RunOutcome::Error));
    assert_eq!(it.detail.as_deref(), Some(INTERRUPTED));
    assert_eq!(it.ended_at, DateTime::from_timestamp_millis(late));
    let steps = storage.workflow_steps(LONG_ID).unwrap();
    assert_eq!(steps[0].status, WorkflowStepStatus::Interrupted);
    // The computer slept: the old runner wakes and finds its run lost.
    let beat = storage.heartbeat_workflow_run(LONG_ID, "w", late, 0);
    assert_eq!(beat.unwrap(), None);
    // It can be resumed at once.
    let claimed = storage.claim_workflow_run(LONG_ID, "person", late, late - MINUTE);
    assert!(claimed.unwrap().is_some());
}

/// Whoever starts the next run takes the folder over, so a runner that only
/// slept must not go on beside it. What another job or folder left stays.
#[test]
fn a_start_takes_the_interrupted_run_of_its_job_and_folder() {
    let triggers = [
        RunTrigger::Schedule,
        RunTrigger::Webhook,
        RunTrigger::Manual,
    ];
    for (source, job, folder, is_taken) in [
        (JobSource::Config, "job", "/work", true),
        (JobSource::Config, "JOB", "/work", true),
        (JobSource::Config, "job", "/other", false),
        (JobSource::Config, "job2", "/work", false),
        (JobSource::App, "job", "/work", true),
        (JobSource::App, "job", "/other", true),
        (JobSource::App, "JOB", "/work", false),
    ] {
        for trigger in triggers {
            let case = format!("{source:?} {job} {folder} {trigger}");
            let storage = Storage::open_in_memory().unwrap();
            let old = ScheduledRun {
                job_id: job.into(),
                directory: folder.into(),
                ..run("first", source, RunTrigger::Webhook)
            };
            link(&storage, &old, "wf");
            let running = WorkflowStepStatus::Running;
            let step = storage.start_workflow_step("wf", "w", "build", running, true, NOW);
            assert_eq!(step.unwrap(), Some(1));
            let aged = "UPDATE workflow_runs SET heartbeat_ms = heartbeat_ms - 120000";
            storage
                .conn_lock_for_test()
                .unwrap()
                .execute_batch(aged)
                .unwrap();

            assert!(
                start_next(&storage, &run("next", source, trigger)),
                "{case}"
            );

            let steps = storage.workflow_steps("wf").unwrap();
            let is_interrupted = steps[0].status == WorkflowStepStatus::Interrupted;
            assert_eq!(is_interrupted, is_taken, "{case}");
            assert_eq!(standing(&storage, NOW), RunStanding::Interrupted, "{case}");
            let stored = storage.get_scheduled_run("first").unwrap().unwrap();
            assert_eq!(stored.ended_at, None, "{case}: settling closes it");
            let beat = storage.heartbeat_workflow_run("wf", "w", NOW, 0).unwrap();
            assert_eq!(beat.is_none(), is_taken, "{case}");
        }
    }
}

#[test]
fn each_approval_is_announced_once() {
    let storage = linked();
    ask(&storage, "accept");
    ask(&storage, "deploy");
    assert_eq!(settle(&storage, NOW), open(&[("accept", 1), ("deploy", 1)]));
    assert_eq!(settle(&storage, NOW), open(&[]));
    // One is answered and asked again; the other still waits.
    answer(&storage, "accept", NOW);
    assert_eq!(settle(&storage, NOW), open(&[]));
    assert_eq!(ask(&storage, "accept"), 2);
    assert_eq!(settle(&storage, NOW), open(&[("accept", 2)]));
    assert_eq!(settle(&storage, NOW), open(&[]));
}

#[test]
fn without_announce_nothing_is_marked() {
    let storage = linked();
    ask(&storage, "accept");
    park(&storage);
    let rule = SettleRule {
        at: seen("b", NOW),
        announce: false,
        ended_before_ms: None,
    };
    let settled = storage.settle_job_run("first", &rule).unwrap();
    assert_eq!(settled, open(&[]));
    assert_eq!(settle(&storage, NOW), open(&[("accept", 1)]));
}

/// A process without the job leaves the end to the others for a while.
#[test]
fn a_run_that_ended_lately_can_be_left_open() {
    let left = |storage: &Storage, now_ms, ended_before_ms| {
        let rule = SettleRule {
            at: seen("b", now_ms),
            announce: false,
            ended_before_ms: Some(ended_before_ms),
        };
        storage.settle_job_run("first", &rule).unwrap() == open(&[])
    };
    let late = NOW + 100 * MINUTE;

    let ended = linked();
    end(&ended, WorkflowRunStatus::Completed, None, NOW + 7);
    assert!(left(&ended, late, NOW + 6));
    assert!(!left(&ended, late, NOW + 7));

    let silent = linked();
    assert!(left(&silent, late, NOW - 1));
    let beat = silent.heartbeat_workflow_run("wf", "w", late, 0);
    assert!(beat.unwrap().is_some(), "it was not taken from its owner");
    assert!(!left(&silent, late + 2 * MINUTE, late));

    // The last word on a parked run was the answer.
    let answered = linked();
    ask(&answered, "accept");
    park(&answered);
    answer(&answered, "accept", late);
    assert!(left(&answered, late + 2 * MINUTE, late - 1));
    assert!(!left(&answered, late + 2 * MINUTE, late));
}

/// Nobody else needs to be left a run that the engine started itself and that
/// nobody runs any more.
#[test]
fn an_interrupted_run_is_left_open_for_others_only() {
    let storage = linked();
    let now = NOW + 2 * MINUTE;
    let settle_as = |token: &str| {
        let rule = SettleRule {
            at: seen(token, now),
            announce: false,
            ended_before_ms: Some(NOW - 1),
        };
        storage.settle_job_run("first", &rule).unwrap()
    };
    assert_eq!(settle_as("b"), open(&[]));
    let run = closed(settle_as("a"));
    assert_eq!(run.outcome, Some(RunOutcome::Error));
}

#[test]
fn a_run_without_a_link_is_not_settled() {
    let storage = Storage::open_in_memory().unwrap();
    let first = run("first", JobSource::Config, RunTrigger::Manual);
    let recorded = storage.start_scheduled_run(&first, seen("a", NOW));
    assert!(recorded.unwrap());
    assert_eq!(settle(&storage, NOW + 2 * MINUTE), Settled::Unchanged);
    assert_eq!(storage.open_job_workflow_runs().unwrap(), []);
}

#[test]
fn the_stale_rule_leaves_a_linked_run_alone() {
    let storage = linked();
    ask(&storage, "accept");
    park(&storage);
    let mut unlinked = run("unlinked", JobSource::Config, RunTrigger::Manual);
    unlinked.directory = "/elsewhere".into();
    let recorded = storage.start_scheduled_run(&unlinked, seen("a", NOW));
    assert!(recorded.unwrap());

    let later = seen("b", NOW + 100 * MINUTE);
    assert_eq!(storage.interrupt_stale_scheduled_runs(later).unwrap(), 1);

    let is_open = |id| {
        let run = storage.get_scheduled_run(id).unwrap().unwrap();
        run.ended_at.is_none()
    };
    assert!(is_open("first"));
    assert!(!is_open("unlinked"), "its process died before the link");
}

/// The approval outlives the run of the job that asked it.
#[test]
fn waiting_approvals_are_read_through_the_link() {
    let storage = linked();
    ask(&storage, "accept");
    let by_hand = storage.insert_workflow_run(&workflow_run("other"), "w", NOW);
    by_hand.unwrap();
    let waiting = WorkflowStepStatus::Waiting;
    let step = storage.start_workflow_step("other", "w", "mine", waiting, false, NOW);
    step.unwrap();
    let approvals = || storage.waiting_job_approvals().unwrap();
    let open = approvals();
    closed(settle(&storage, NOW + 2 * MINUTE));

    assert_eq!(approvals(), open, "also of a closed run");
    let [it] = open.as_slice() else {
        panic!("{open:?}");
    };
    assert_eq!((it.source, it.job_id.as_str()), (JobSource::Config, "job"));
    assert_eq!(
        (it.workflow.as_str(), it.workflow_run.as_str()),
        ("release", "wf")
    );
    assert_eq!(it.folder, "/work");
    assert_eq!((it.step.step.as_str(), it.step.attempt), ("accept", 1));
    answer(&storage, "accept", NOW);
    assert_eq!(approvals(), []);
}

#[test]
fn the_folder_is_found_from_any_session_below_the_run() {
    let storage = linked();
    let by_hand = storage.insert_workflow_run(&workflow_run("other"), "w", NOW);
    by_hand.unwrap();
    for (id, parent, kind) in [
        ("session-wf", None, SessionKind::Workflow),
        ("step", Some("session-wf"), SessionKind::Subagent),
        ("below", Some("step"), SessionKind::Subagent),
        ("session-other", None, SessionKind::Workflow),
        ("plain", None, SessionKind::Interactive),
    ] {
        storage
            .create_session_with(id, "/project", parent, kind)
            .unwrap();
    }
    for (session, folder) in [
        ("session-wf", Some("/work")),
        ("below", Some("/work")),
        ("session-other", None),
        ("plain", None),
        ("nothing", None),
    ] {
        let found = storage.job_folder_of_session(session).unwrap();
        assert_eq!(found.as_deref(), folder, "{session}");
    }
}

#[test]
fn the_folder_is_found_however_deep_the_session_is() {
    let storage = linked();
    storage
        .create_session_with("session-wf", "/project", None, SessionKind::Workflow)
        .unwrap();
    let mut above = "session-wf".to_string();
    for depth in 0..100 {
        let id = format!("s{depth}");
        storage
            .create_session_with(&id, "/project", Some(&above), SessionKind::Subagent)
            .unwrap();
        above = id;
    }
    let found = storage.job_folder_of_session(&above).unwrap();
    assert_eq!(found.as_deref(), Some("/work"));
}

#[test]
fn a_project_with_a_waiting_run_is_busy() {
    for source in [JobSource::App, JobSource::Config] {
        let storage = Storage::open_in_memory().unwrap();
        let project = storage.ensure_project("/work").unwrap().id;
        let other = storage.ensure_project("/other").unwrap().id;
        let none = SessionCheckout::default();
        let made = storage.create_session_in_project("session-wf", &project, "/work", &none);
        made.unwrap();
        let (id, agent) = ("job".to_string(), "general".to_string());
        let job = AppJob::new(id, agent, "p".into(), "/work".into(), SCHEDULE, at(0));
        assert!(storage.insert_app_job(&job.unwrap()).unwrap());
        link(&storage, &run("first", source, RunTrigger::Schedule), "wf");
        ask(&storage, "accept");
        park(&storage);

        // The app's job is known by its id, that of the config by the session.
        let (ids, sessions) = match source {
            JobSource::App => (vec!["job".to_string()], vec![]),
            JobSource::Config => {
                let sessions = storage.job_workflow_sessions_of_project(&project);
                (vec!["job".to_string()], sessions.unwrap())
            }
        };
        let of_other = storage.job_workflow_sessions_of_project(&other).unwrap();
        assert_eq!(of_other, [""; 0]);
        let busy = Some((source, "job".to_string()));
        let check = |now_ms| {
            let at = seen("b", now_ms);
            let running = storage.running_job(&ids, &sessions, at).unwrap();
            let kept = storage.delete_idle_app_jobs(&ids, &sessions, at).unwrap();
            assert_eq!(running, kept);
            running
        };
        let days = NOW + 5000 * MINUTE;
        assert_eq!(check(days), busy, "{source}");
        // Also when the run of the job was closed, as an older version does.
        let ended = storage.finish_scheduled_run("first", "a", RunOutcome::Error, None, None);
        assert!(ended.unwrap());
        assert_eq!(check(days), busy, "{source}, closed");
        assert_eq!(storage.list_app_jobs().unwrap().len(), 1);

        // Nobody took it up after the answer: it is no longer unfinished.
        answer(&storage, "accept", days);
        assert_eq!(check(days), busy, "{source}, answered");
        let gone = days + TimeDelta::minutes(1).num_milliseconds();
        assert_eq!(check(gone), None, "{source}, interrupted");
        assert_eq!(storage.list_app_jobs().unwrap().len(), 0);
    }
}

/// Until its workflow run exists, only the folder tells which project the run of
/// a config job works in.
#[test]
fn a_project_with_a_starting_workflow_is_busy() {
    let storage = Storage::open_in_memory().unwrap();
    let project = storage.ensure_project("/work").unwrap().id;
    let other = storage.ensure_project("/other").unwrap().id;
    let (id, agent) = ("tides".to_string(), "general".to_string());
    let job = AppJob::new(id, agent, "p".into(), "/work".into(), SCHEDULE, at(0));
    assert!(storage.insert_app_job(&job.unwrap()).unwrap());
    let ids = ["tides".to_string()];
    let start = |run| assert!(storage.start_scheduled_run(&run, seen("a", NOW)).unwrap());
    let busy = |project: &str, now_ms| {
        let running = storage.running_project_job(project, &ids, &[], seen("b", now_ms));
        running.unwrap()
    };

    // The run of an agent is found by its session, as before.
    start(ScheduledRun {
        job_id: "sweep".into(),
        ..agent_run("agent", JobSource::Config, RunTrigger::Schedule)
    });
    assert_eq!(busy(&project, NOW), None);

    start(run("first", JobSource::Config, RunTrigger::Schedule));
    let found = Some((JobSource::Config, "job".to_string(), Hold::Running));
    assert_eq!(busy(&project, NOW), found);
    assert_eq!(busy(&other, NOW), None);
    assert_eq!(busy(&project, NOW + 2 * MINUTE), None, "its engine is gone");
    let delete = || storage.delete_idle_project_jobs(&project, &ids, &[], seen("b", NOW));
    assert_eq!(delete().unwrap(), found);
    assert_eq!(storage.list_app_jobs().unwrap().len(), 1);

    let ended = storage.finish_scheduled_run("first", "a", RunOutcome::Error, None, None);
    assert!(ended.unwrap());
    assert_eq!(delete().unwrap(), None);
    assert_eq!(storage.list_app_jobs().unwrap().len(), 0);
}

/// The caller names no session: they are read together with the runs.
#[test]
fn a_project_is_told_that_a_run_waits() {
    let storage = linked();
    let project = storage.ensure_project("/work").unwrap().id;
    let other = storage.ensure_project("/other").unwrap().id;
    let none = SessionCheckout::default();
    let made = storage.create_session_in_project("session-wf", &project, "/work", &none);
    made.unwrap();
    let busy = |project: &str| {
        let at = seen("b", NOW);
        let running = storage.running_project_job(project, &[], &[], at).unwrap();
        let kept = storage.delete_idle_project_jobs(project, &[], &[], at);
        assert_eq!(running, kept.unwrap());
        running.map(|(source, id, hold)| (source, id == "job", hold))
    };
    assert_eq!(
        busy(&project),
        Some((JobSource::Config, true, Hold::Running))
    );
    ask(&storage, "accept");
    park(&storage);
    assert_eq!(
        busy(&project),
        Some((JobSource::Config, true, Hold::Waiting))
    );
    assert_eq!(busy(&other), None);
}

/// The reason of a workflow run can quote a command or what a server said.
#[test]
fn a_reason_is_stored_without_secrets() {
    let storage = linked();
    let reason = "step `it` ended as failed: Authorization: Bearer abcdefghijklmnopqrstuvwxyz";
    end(&storage, WorkflowRunStatus::Failed, Some(reason), NOW);
    let run = closed(settle(&storage, NOW));
    let redacted = "step `it` ended as failed: Authorization: [REDACTED]";
    assert_eq!(run.detail.as_deref(), Some(redacted));
    let stored = storage.get_scheduled_run("first").unwrap().unwrap();
    assert_eq!(stored.detail.as_deref(), Some(redacted));
}

/// Its engine failed after the link and starts no runner.
#[test]
fn a_run_without_a_runner_is_released_by_its_engine_only() {
    let storage = linked();
    let running = WorkflowStepStatus::Running;
    let step = storage.start_workflow_step("wf", "w", "it", running, false, NOW);
    step.unwrap();
    let release = |owner| storage.release_job_workflow_run("first", owner).unwrap();
    assert_eq!(release("b"), None, "another engine");
    assert_eq!(standing(&storage, NOW), RunStanding::Running);

    assert_eq!(release("a").as_deref(), Some("wf"));
    assert_eq!(standing(&storage, NOW), RunStanding::Interrupted);
    assert_eq!(holding(&storage, NOW), None);
    let steps = storage.workflow_steps("wf").unwrap();
    assert_eq!(steps[0].status, WorkflowStepStatus::Interrupted);

    let unlinked = run("second", JobSource::Config, RunTrigger::Manual);
    assert!(
        storage
            .start_scheduled_run(&unlinked, seen("a", NOW))
            .unwrap()
    );
    let released = storage.release_job_workflow_run("second", "a");
    assert_eq!(released.unwrap(), None);
}
