//! Tests for scheduled jobs: timers, run records, the claim of a due time and
//! the migration that adds the tables.
//!
//! Two processes on one database are played by two [`Storage`] handles on one
//! file under `target/temp/`.

use std::sync::Barrier;

use chrono::{DateTime, TimeDelta, Utc};
use codemason_storage::{
    ClaimOutcome, JobSource, RunOutcome, RunOwner, RunTrigger, SCHEMA_VERSION, ScheduledRun,
    ScheduledTimer, Storage, TimerClaim,
};

const SCHEDULE: &str = "every 1h";
const NOW: i64 = 1_000_000;
const STALE_BEFORE: i64 = NOW - 60_000;
const SKIPPED: &str = "the previous run is still going";
const INTERRUPTED: &str = "interrupted: the process running it stopped";

fn at(seconds: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(1_800_000_000 + seconds, 0).unwrap()
}

fn owner(token: &str) -> RunOwner<'_> {
    RunOwner {
        token,
        now_ms: NOW,
        stale_before_ms: STALE_BEFORE,
    }
}

/// Owner `token` at a time when a heartbeat written at [`NOW`] is stale.
fn later(token: &str) -> RunOwner<'_> {
    RunOwner {
        token,
        now_ms: NOW + 120_000,
        stale_before_ms: NOW + 60_000,
    }
}

fn run(id: &str, trigger: RunTrigger) -> ScheduledRun {
    let mut run = ScheduledRun::start(
        id.into(),
        JobSource::Config,
        "job".into(),
        "/work".into(),
        trigger,
        "local".into(),
    );
    run.started_at = at(1);
    run
}

fn claim(run: &ScheduledRun, next_due: Option<DateTime<Utc>>) -> TimerClaim<'_> {
    TimerClaim {
        run,
        timer_directory: "",
        schedule: SCHEDULE,
        expected_due: at(0),
        next_due,
    }
}

/// A database whose job timer is due at `at(0)`.
fn with_timer() -> Storage {
    let storage = Storage::open_in_memory().unwrap();
    storage
        .set_scheduled_timer("job", "", SCHEDULE, at(0))
        .unwrap();
    storage
}

fn timer(storage: &Storage) -> ScheduledTimer {
    storage.scheduled_timer("job", "").unwrap().unwrap()
}

fn runs(storage: &Storage) -> Vec<ScheduledRun> {
    storage
        .list_scheduled_runs(JobSource::Config, "job", 100)
        .unwrap()
}

/// Starts run `id` for owner `a`.
fn start(storage: &Storage, id: &str, trigger: RunTrigger) -> bool {
    storage
        .start_scheduled_run(&run(id, trigger), owner("a"))
        .unwrap()
}

fn live(storage: &Storage, who: RunOwner<'_>) -> bool {
    storage
        .has_live_scheduled_run(JobSource::Config, "job", "/work", who)
        .unwrap()
}

#[test]
fn a_due_time_is_claimed_once() {
    let dir = crate::test_temp_dir().unwrap();
    let path = dir.path().join("codemason.db");
    let first = Storage::open(&path).unwrap();
    let second = Storage::open(&path).unwrap();
    first
        .set_scheduled_timer("job", "", SCHEDULE, at(0))
        .unwrap();

    let together = Barrier::new(2);
    let outcomes = std::thread::scope(|scope| {
        let handles = [(&first, "a"), (&second, "b")].map(|(storage, token)| {
            let together = &together;
            scope.spawn(move || {
                let run = run(token, RunTrigger::Schedule);
                together.wait();
                storage
                    .claim_scheduled_timer(&claim(&run, Some(at(3600))), owner(token))
                    .unwrap()
            })
        });
        handles.map(|handle| handle.join().unwrap())
    });

    assert!(outcomes.contains(&ClaimOutcome::Started), "{outcomes:?}");
    assert!(outcomes.contains(&ClaimOutcome::NotClaimed), "{outcomes:?}");
    assert_eq!(runs(&first).len(), 1);
}

#[test]
fn a_claim_moves_a_repeating_timer_on() {
    let storage = with_timer();
    let run = run("r1", RunTrigger::Schedule);
    assert_eq!(
        storage
            .claim_scheduled_timer(&claim(&run, Some(at(3600))), owner("a"))
            .unwrap(),
        ClaimOutcome::Started
    );
    let timer = timer(&storage);
    assert_eq!(timer.next_due, at(3600));
    assert!(!timer.done);
    assert_eq!(timer.last_fired, Some(at(1)));
    assert_eq!(runs(&storage), vec![run]);
}

#[test]
fn a_claimed_one_shot_is_done() {
    let storage = with_timer();
    let first = run("r1", RunTrigger::Schedule);
    assert_eq!(
        storage
            .claim_scheduled_timer(&claim(&first, None), owner("a"))
            .unwrap(),
        ClaimOutcome::Started
    );
    assert!(timer(&storage).done);
    let second = run("r2", RunTrigger::Schedule);
    assert_eq!(
        storage
            .claim_scheduled_timer(&claim(&second, None), owner("a"))
            .unwrap(),
        ClaimOutcome::NotClaimed
    );
    assert_eq!(runs(&storage).len(), 1);
}

#[test]
fn a_claim_with_another_due_time_or_schedule_changes_nothing() {
    let storage = with_timer();
    let run = run("r1", RunTrigger::Schedule);
    let mut wrong_due = claim(&run, Some(at(3600)));
    wrong_due.expected_due = at(5);
    let mut wrong_schedule = claim(&run, Some(at(3600)));
    wrong_schedule.schedule = "every 2h";
    for claim in [wrong_due, wrong_schedule] {
        assert_eq!(
            storage.claim_scheduled_timer(&claim, owner("a")).unwrap(),
            ClaimOutcome::NotClaimed
        );
    }
    assert_eq!(timer(&storage).next_due, at(0));
    assert_eq!(runs(&storage), Vec::new());
}

#[test]
fn a_live_run_skips_the_schedule() {
    let storage = with_timer();
    assert!(start(&storage, "r1", RunTrigger::Manual));
    let mut second = run("r2", RunTrigger::Schedule);
    second.started_at = at(2);
    assert_eq!(
        storage
            .claim_scheduled_timer(&claim(&second, Some(at(3600))), owner("b"))
            .unwrap(),
        ClaimOutcome::Skipped
    );
    let newest = &runs(&storage)[0];
    assert_eq!(newest.id, "r2");
    assert_eq!(newest.outcome, Some(RunOutcome::Skipped));
    assert_eq!(newest.detail.as_deref(), Some(SKIPPED));
    assert!(newest.is_terminal());
    assert_eq!(timer(&storage).next_due, at(3600));
}

#[test]
fn a_skipped_one_shot_stays_due_and_is_recorded_once() {
    let storage = with_timer();
    assert!(start(&storage, "r1", RunTrigger::Manual));
    for id in ["r2", "r3"] {
        let skipped = run(id, RunTrigger::Schedule);
        assert_eq!(
            storage
                .claim_scheduled_timer(&claim(&skipped, None), owner("a"))
                .unwrap(),
            ClaimOutcome::Skipped
        );
    }
    let skipped = runs(&storage)
        .into_iter()
        .filter(|r| r.outcome == Some(RunOutcome::Skipped))
        .count();
    assert_eq!(skipped, 1);
    assert!(!timer(&storage).done);

    assert!(
        storage
            .finish_scheduled_run("r1", "a", RunOutcome::Success, None, None)
            .unwrap()
    );
    let last = run("r4", RunTrigger::Schedule);
    assert_eq!(
        storage
            .claim_scheduled_timer(&claim(&last, None), owner("a"))
            .unwrap(),
        ClaimOutcome::Started
    );
    assert!(timer(&storage).done);
}

/// Claims the due time as `b` with a repeating timer.
fn claim_as_b(storage: &Storage) -> ClaimOutcome {
    let next = run("next", RunTrigger::Schedule);
    storage
        .claim_scheduled_timer(&claim(&next, Some(at(3600))), owner("b"))
        .unwrap()
}

#[test]
fn a_live_webhook_run_does_not_hold_the_schedule() {
    let storage = with_timer();
    assert!(start(&storage, "r1", RunTrigger::Webhook));
    assert_eq!(claim_as_b(&storage), ClaimOutcome::Started);
}

#[test]
fn a_suspended_run_does_not_hold_the_schedule() {
    let storage = with_timer();
    assert!(start(&storage, "r1", RunTrigger::Schedule));
    assert!(
        storage
            .heartbeat_scheduled_run("r1", "a", NOW, true)
            .unwrap()
    );
    assert!(storage.get_scheduled_run("r1").unwrap().unwrap().suspended);
    assert_eq!(claim_as_b(&storage), ClaimOutcome::Started);
}

#[test]
fn a_stale_run_of_another_owner_is_not_live() {
    let storage = with_timer();
    assert!(start(&storage, "r1", RunTrigger::Schedule));
    assert!(live(&storage, owner("b")));
    assert!(!live(&storage, later("b")));
}

#[test]
fn runs_in_another_folder_do_not_overlap() {
    let storage = with_timer();
    let mut elsewhere = run("r1", RunTrigger::Manual);
    elsewhere.directory = "/other".into();
    assert!(storage.start_scheduled_run(&elsewhere, owner("a")).unwrap());
    assert_eq!(claim_as_b(&storage), ClaimOutcome::Started);
}

#[test]
fn a_manual_run_is_refused_while_one_is_live() {
    let storage = with_timer();
    assert!(start(&storage, "r1", RunTrigger::Schedule));
    assert!(!start(&storage, "r2", RunTrigger::Manual));
    assert_eq!(runs(&storage).len(), 1);
    assert!(start(&storage, "r3", RunTrigger::Webhook));
    assert_eq!(runs(&storage).len(), 2);
}

#[test]
fn only_a_changed_schedule_resets_the_timer() {
    let storage = with_timer();
    assert!(
        storage
            .pass_scheduled_timer("job", "", at(0), None)
            .unwrap()
    );
    storage
        .set_scheduled_timer("job", "", SCHEDULE, at(10))
        .unwrap();
    assert_eq!(timer(&storage).next_due, at(0));
    assert!(timer(&storage).done);

    storage
        .set_scheduled_timer("job", "", "every 2h", at(20))
        .unwrap();
    let timer = timer(&storage);
    assert_eq!(timer.schedule, "every 2h");
    assert_eq!(timer.next_due, at(20));
    assert!(!timer.done);
}

#[test]
fn passing_a_due_time_needs_the_expected_one() {
    let storage = with_timer();
    assert!(
        !storage
            .pass_scheduled_timer("job", "", at(5), Some(at(3600)))
            .unwrap()
    );
    assert!(
        storage
            .pass_scheduled_timer("job", "", at(0), Some(at(3600)))
            .unwrap()
    );
    assert_eq!(timer(&storage).next_due, at(3600));
    assert!(!timer(&storage).done);
    assert_eq!(runs(&storage), Vec::new());
}

#[test]
fn a_run_records_its_session_and_result_once() {
    let storage = with_timer();
    assert!(start(&storage, "r1", RunTrigger::Manual));
    assert!(
        !storage
            .set_scheduled_run_session("r1", "b", "other")
            .unwrap()
    );
    assert!(
        storage
            .set_scheduled_run_session("r1", "a", "session")
            .unwrap()
    );
    assert!(
        storage
            .finish_scheduled_run("r1", "a", RunOutcome::Success, Some("ok"), Some("out.md"))
            .unwrap()
    );
    let done = storage.get_scheduled_run("r1").unwrap().unwrap();
    assert_eq!(done.session_id.as_deref(), Some("session"));
    assert_eq!(done.outcome, Some(RunOutcome::Success));
    assert_eq!(done.detail.as_deref(), Some("ok"));
    assert_eq!(done.output_ref.as_deref(), Some("out.md"));
    assert!(done.is_terminal());
    assert!(
        !storage
            .finish_scheduled_run("r1", "a", RunOutcome::Error, None, None)
            .unwrap()
    );
    assert_eq!(storage.get_scheduled_run("r1").unwrap(), Some(done));
}

#[test]
fn a_lost_run_accepts_no_writes() {
    let storage = with_timer();
    assert!(start(&storage, "r1", RunTrigger::Schedule));
    assert!(
        storage
            .heartbeat_scheduled_run("r1", "a", NOW, true)
            .unwrap()
    );
    assert_eq!(
        storage.interrupt_stale_scheduled_runs(later("b")).unwrap(),
        1
    );
    assert!(
        !storage
            .heartbeat_scheduled_run("r1", "a", NOW, false)
            .unwrap()
    );
    assert!(
        !storage
            .set_scheduled_run_session("r1", "a", "session")
            .unwrap()
    );
    assert!(
        !storage
            .finish_scheduled_run("r1", "a", RunOutcome::Success, None, None)
            .unwrap()
    );
    let lost = storage.get_scheduled_run("r1").unwrap().unwrap();
    assert_eq!(lost.outcome, Some(RunOutcome::Error));
    assert_eq!(lost.detail.as_deref(), Some(INTERRUPTED));
    assert_eq!(lost.session_id, None);
}

#[test]
fn an_owner_never_interrupts_its_own_run() {
    let storage = with_timer();
    assert!(start(&storage, "r1", RunTrigger::Schedule));
    assert_eq!(
        storage.interrupt_stale_scheduled_runs(later("a")).unwrap(),
        0
    );
    assert!(live(&storage, later("a")));
}

#[test]
fn pruning_keeps_running_runs() {
    let storage = with_timer();
    assert!(start(&storage, "running", RunTrigger::Webhook));
    // Half a second apart: the stored text of a whole second has no fraction
    // and must still sort before the ones that have it.
    for (id, millis) in [("old", 0), ("new", 500)] {
        let mut ended = run(id, RunTrigger::Webhook);
        ended.started_at = at(2) + TimeDelta::milliseconds(millis);
        assert!(storage.start_scheduled_run(&ended, owner("a")).unwrap());
        assert!(
            storage
                .finish_scheduled_run(id, "a", RunOutcome::Success, None, None)
                .unwrap()
        );
    }
    assert_eq!(
        storage
            .prune_scheduled_runs(JobSource::Config, "job", 1)
            .unwrap(),
        1
    );
    let left: Vec<String> = runs(&storage).into_iter().map(|r| r.id).collect();
    assert_eq!(left, ["new", "running"]);
}

#[test]
fn version_28_database_gains_the_tables() {
    let dir = crate::test_temp_dir().unwrap();
    let path = dir.path().join("codemason.db");
    {
        let storage = Storage::open(&path).unwrap();
        let guard = storage.conn_lock_for_test().unwrap();
        guard
            .execute_batch(
                "DROP TABLE scheduled_timers;
                 DROP TABLE scheduled_runs;
                 UPDATE settings SET value = '28' WHERE key = 'schema_version';",
            )
            .unwrap();
    }
    let storage = Storage::open(&path).unwrap();
    assert_eq!(
        storage.get_setting("schema_version").unwrap(),
        Some(SCHEMA_VERSION.to_string())
    );
    storage
        .set_scheduled_timer("job", "", SCHEDULE, at(0))
        .unwrap();
    assert!(start(&storage, "r1", RunTrigger::Manual));
}

#[test]
fn the_newest_runs_are_listed_of_one_source_or_of_both() {
    let storage = Storage::open_in_memory().unwrap();
    for (id, source, seconds) in [
        ("old", JobSource::App, 1),
        ("config", JobSource::Config, 2),
        ("new", JobSource::App, 3),
    ] {
        let mut run = run(id, RunTrigger::Webhook);
        run.source = source;
        run.started_at = at(seconds);
        assert!(storage.start_scheduled_run(&run, owner("a")).unwrap());
    }
    let ids = |source, limit| -> Vec<String> {
        let runs = storage.list_recent_runs(source, limit).unwrap();
        runs.into_iter().map(|run| run.id).collect()
    };
    assert_eq!(ids(None, 10), ["new", "config", "old"]);
    assert_eq!(ids(None, 2), ["new", "config"]);
    assert_eq!(ids(Some(JobSource::App), 10), ["new", "old"]);
    assert_eq!(ids(Some(JobSource::Config), 10), ["config"]);
}

/// The id of a config job is the same in any letter case.
#[test]
fn a_timer_is_found_in_any_letter_case() {
    let storage = with_timer();
    let once = run("once", RunTrigger::Schedule);
    let claimed = storage.claim_scheduled_timer(&claim(&once, None), owner("a"));
    assert_eq!(claimed.unwrap(), ClaimOutcome::Started);

    storage
        .set_scheduled_timer("JOB", "", SCHEDULE, at(0))
        .unwrap();

    let renamed = storage.scheduled_timer("JOB", "").unwrap().unwrap();
    assert!(renamed.done, "it has run already");
    assert_eq!(renamed, timer(&storage));
    storage
        .set_scheduled_timer("JOB", "", "every 2h", at(9))
        .unwrap();
    assert_eq!(timer(&storage).next_due, at(9), "another schedule counts");
    let passed = storage.pass_scheduled_timer("Job", "", at(9), Some(at(10)));
    assert!(passed.unwrap());
}

/// Versions that minded the letter case stored a timer for each.
#[test]
fn several_timers_of_one_job_become_one() {
    let storage = Storage::open_in_memory().unwrap();
    let count = |storage: &Storage| -> i64 {
        let conn = storage.conn_lock_for_test().unwrap();
        conn.query_row("SELECT COUNT(*) FROM scheduled_timers", [], |row| {
            row.get(0)
        })
        .unwrap()
    };
    {
        let conn = storage.conn_lock_for_test().unwrap();
        for (id, due, done) in [("Job", at(5), 1), ("job", at(0), 0), ("jOB", at(9), 0)] {
            conn.execute(
                "INSERT INTO scheduled_timers (id, directory, schedule, next_due, done) \
                 VALUES (?1, '', ?2, ?3, ?4)",
                (id, SCHEDULE, due.to_rfc3339(), done),
            )
            .unwrap();
        }
    }
    storage
        .set_scheduled_timer("other", "", SCHEDULE, at(1))
        .unwrap();
    assert_eq!(count(&storage), 4);

    storage
        .set_scheduled_timer("Job", "", SCHEDULE, at(20))
        .unwrap();

    assert_eq!(count(&storage), 2);
    let kept = timer(&storage);
    assert_eq!(
        (kept.id.as_str(), kept.next_due, kept.done),
        ("Job", at(5), true)
    );
}

#[test]
fn a_config_run_holds_and_prunes_in_any_letter_case() {
    let storage = Storage::open_in_memory().unwrap();
    assert!(start(&storage, "lower", RunTrigger::Manual));
    let upper = ScheduledRun {
        job_id: "JOB".into(),
        ..run("upper", RunTrigger::Manual)
    };
    let of_app = ScheduledRun {
        source: JobSource::App,
        ..run("app", RunTrigger::Manual)
    };
    let of_app_upper = ScheduledRun {
        job_id: "JOB".into(),
        ..ScheduledRun {
            id: "app-upper".into(),
            ..of_app.clone()
        }
    };
    let begin = |run| storage.start_scheduled_run(run, owner("a")).unwrap();
    assert!(!begin(&upper), "it is the same job");
    assert!(begin(&of_app) && begin(&of_app_upper), "app ids are exact");

    let finish = |id| storage.finish_scheduled_run(id, "a", RunOutcome::Success, None, None);
    assert!(finish("lower").unwrap());
    assert!(begin(&upper));
    assert!(finish("upper").unwrap());
    let pruned = storage.prune_scheduled_runs(JobSource::Config, "Job", 1);
    assert_eq!(pruned.unwrap(), 1);
}
