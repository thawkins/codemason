//! Tests for the jobs created in the app: the `scheduled_jobs` table, the claim
//! of a due time, the runs it shares with config jobs and the session of a job.
//!
//! Two processes on one database are played by two [`Storage`] handles on one
//! file under `target/temp/`.

use std::sync::Barrier;

use chrono::{DateTime, Utc};
use codemason_storage::{
    AppJob, AppJobClaim, ClaimOutcome, JobSource, RunOutcome, RunOwner, RunTrigger, SCHEMA_VERSION,
    ScheduledRun, SessionCheckout, SessionKind, Storage, TimerClaim,
};
use codemason_types::message::Message;

const NOW: i64 = 1_000_000;
const SKIPPED: &str = "the previous run is still going";
const SUSPENDED: &str = "the previous run is suspended";

fn at(seconds: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(1_800_000_000 + seconds, 0).unwrap()
}

fn owner(token: &str) -> RunOwner<'_> {
    RunOwner {
        token,
        now_ms: NOW,
        stale_before_ms: NOW - 60_000,
    }
}

/// A job `id` in `/work`, due at `at(0)`.
fn job(id: &str, schedule: &str) -> AppJob {
    let mut job = AppJob::new(
        id.into(),
        "general".into(),
        "check the tides".into(),
        "/work".into(),
        schedule,
        at(-7200),
    )
    .unwrap();
    job.next_due = at(0);
    job
}

fn run(id: &str, trigger: RunTrigger) -> ScheduledRun {
    let mut run = ScheduledRun::start(
        id.into(),
        JobSource::App,
        "tides".into(),
        "/work".into(),
        trigger,
        "local".into(),
    );
    run.started_at = at(1);
    run
}

/// A database holding one job `tides`.
fn with_job(schedule: &str) -> Storage {
    let storage = Storage::open_in_memory().unwrap();
    assert!(storage.insert_app_job(&job("tides", schedule)).unwrap());
    storage
}

fn stored(storage: &Storage) -> AppJob {
    storage.app_job("tides").unwrap().unwrap()
}

fn claim_due(
    storage: &Storage,
    run: &ScheduledRun,
    expected_due: DateTime<Utc>,
    next_due: Option<DateTime<Utc>>,
) -> ClaimOutcome {
    let claim = AppJobClaim {
        run,
        expected_due,
        next_due,
    };
    storage.claim_app_job(&claim, owner("a")).unwrap()
}

fn runs(storage: &Storage) -> Vec<ScheduledRun> {
    storage
        .list_scheduled_runs(JobSource::App, "tides", 100)
        .unwrap()
}

/// Records a run of `tides` that is suspended.
fn suspend(storage: &Storage, id: &str, source: JobSource) {
    let mut held = run(id, RunTrigger::Manual);
    held.source = source;
    assert!(storage.start_scheduled_run(&held, owner("a")).unwrap());
    assert!(storage.heartbeat_scheduled_run(id, "a", NOW, true).unwrap());
}

fn finish(storage: &Storage, id: &str) {
    assert!(
        storage
            .finish_scheduled_run(id, "a", RunOutcome::Success, None, None)
            .unwrap()
    );
}

#[test]
fn a_job_round_trips() {
    let storage = Storage::open_in_memory().unwrap();
    let schedules = [
        ("one", "at 5pm"),
        ("from", "from 5pm every 1h"),
        ("every", "every 30m"),
    ];
    for (seconds, (id, schedule)) in (0..).zip(schedules) {
        let mut job = job(id, schedule);
        job.next_due = at(seconds);
        job.session_id = Some(format!("session-{id}"));
        job.enabled = false;
        job.stateful = true;
        job.reset_session = false;
        job.last_fired = Some(at(-60));
        assert!(storage.insert_app_job(&job).unwrap());
        assert_eq!(storage.app_job(id).unwrap(), Some(job));
    }
    let ids: Vec<String> = storage
        .list_app_jobs()
        .unwrap()
        .into_iter()
        .map(|job| job.id)
        .collect();
    assert_eq!(ids, ["one", "from", "every"]);
    let bound = storage.list_app_jobs_of_session("session-from").unwrap();
    assert_eq!(bound.len(), 1);
    assert_eq!(bound[0].id, "from");
}

#[test]
fn an_id_is_taken_across_folders() {
    let storage = with_job("every 1h");
    let mut other = job("tides", "every 2h");
    other.directory = "/other".into();
    assert!(!storage.insert_app_job(&other).unwrap());
    assert_eq!(stored(&storage), job("tides", "every 1h"));
}

#[test]
fn a_due_job_is_claimed_once() {
    let dir = crate::test_temp_dir().unwrap();
    let path = dir.path().join("codemason.db");
    let first = Storage::open(&path).unwrap();
    let second = Storage::open(&path).unwrap();
    assert!(first.insert_app_job(&job("tides", "every 1h")).unwrap());

    let together = Barrier::new(2);
    let outcomes = std::thread::scope(|scope| {
        let handles = [(&first, "a"), (&second, "b")].map(|(storage, token)| {
            let together = &together;
            scope.spawn(move || {
                let run = run(token, RunTrigger::Schedule);
                let claim = AppJobClaim {
                    run: &run,
                    expected_due: at(0),
                    next_due: Some(at(3600)),
                };
                together.wait();
                storage.claim_app_job(&claim, owner(token)).unwrap()
            })
        });
        handles.map(|handle| handle.join().unwrap())
    });

    assert!(outcomes.contains(&ClaimOutcome::Started), "{outcomes:?}");
    assert!(outcomes.contains(&ClaimOutcome::NotClaimed), "{outcomes:?}");
    assert_eq!(runs(&first).len(), 1);
    assert_eq!(stored(&first).next_due, at(3600));
    assert_eq!(stored(&first).last_fired, Some(at(1)));
}

#[test]
fn a_claimed_one_shot_is_disabled() {
    let storage = with_job("at 5pm");
    let run = run("r1", RunTrigger::Schedule);
    assert_eq!(
        claim_due(&storage, &run, at(0), None),
        ClaimOutcome::Started
    );
    let job = stored(&storage);
    assert!(!job.enabled);
    assert_eq!(job.last_fired, Some(at(1)));
    assert_eq!(job.next_due, at(0));
}

#[test]
fn a_paused_or_deleted_job_is_not_claimed() {
    let storage = with_job("every 1h");
    let run = run("r1", RunTrigger::Schedule);
    assert!(storage.set_app_job_enabled("tides", false, None).unwrap());
    assert_eq!(stored(&storage).next_due, at(0));
    assert_eq!(
        claim_due(&storage, &run, at(0), Some(at(3600))),
        ClaimOutcome::NotClaimed
    );
    assert!(storage.delete_app_job("tides").unwrap());
    assert!(!storage.delete_app_job("tides").unwrap());
    assert_eq!(
        claim_due(&storage, &run, at(0), Some(at(3600))),
        ClaimOutcome::NotClaimed
    );
    assert_eq!(runs(&storage), []);
}

#[test]
fn a_live_run_skips_the_schedule() {
    let storage = with_job("every 1h");
    assert!(
        storage
            .start_scheduled_run(&run("held", RunTrigger::Manual), owner("a"))
            .unwrap()
    );
    let due = run("r1", RunTrigger::Schedule);
    assert_eq!(
        claim_due(&storage, &due, at(0), Some(at(3600))),
        ClaimOutcome::Skipped
    );
    let skipped = storage.get_scheduled_run("r1").unwrap().unwrap();
    assert_eq!(skipped.outcome, Some(RunOutcome::Skipped));
    assert_eq!(skipped.detail.as_deref(), Some(SKIPPED));
    assert_eq!(stored(&storage).next_due, at(3600));
    assert_eq!(stored(&storage).last_fired, None);
}

#[test]
fn a_suspended_run_skips_the_schedule() {
    let storage = with_job("every 1h");
    suspend(&storage, "held", JobSource::App);
    let due = run("r1", RunTrigger::Schedule);
    assert_eq!(
        claim_due(&storage, &due, at(0), Some(at(3600))),
        ClaimOutcome::Skipped
    );
    let skipped = storage.get_scheduled_run("r1").unwrap().unwrap();
    assert_eq!(skipped.detail.as_deref(), Some(SUSPENDED));

    // The same for a config job: a suspended run does not hold its schedule.
    suspend(&storage, "config-held", JobSource::Config);
    storage
        .set_scheduled_timer("tides", "", "every 1h", at(0))
        .unwrap();
    let mut due = run("config-due", RunTrigger::Schedule);
    due.source = JobSource::Config;
    let claim = TimerClaim {
        run: &due,
        timer_directory: "",
        schedule: "every 1h",
        expected_due: at(0),
        next_due: Some(at(3600)),
    };
    assert_eq!(
        storage.claim_scheduled_timer(&claim, owner("a")).unwrap(),
        ClaimOutcome::Started
    );
}

#[test]
fn a_skipped_one_shot_stays_due() {
    let storage = with_job("at 5pm");
    assert!(
        storage
            .start_scheduled_run(&run("held", RunTrigger::Manual), owner("a"))
            .unwrap()
    );
    for id in ["r1", "r2"] {
        let due = run(id, RunTrigger::Schedule);
        assert_eq!(
            claim_due(&storage, &due, at(0), None),
            ClaimOutcome::Skipped
        );
    }
    let skipped = runs(&storage)
        .into_iter()
        .filter(|run| run.outcome == Some(RunOutcome::Skipped))
        .count();
    assert_eq!(skipped, 1);
    assert!(stored(&storage).enabled);
    assert_eq!(stored(&storage).next_due, at(0));

    finish(&storage, "held");
    let due = run("r3", RunTrigger::Schedule);
    assert_eq!(
        claim_due(&storage, &due, at(0), None),
        ClaimOutcome::Started
    );
}

#[test]
fn a_manual_run_is_refused_while_one_is_live_or_suspended() {
    let manual = |storage: &Storage| {
        let mut again = run("again", RunTrigger::Manual);
        again.directory = "/other".into();
        storage.start_scheduled_run(&again, owner("a")).unwrap()
    };
    let is_live = |storage: &Storage| {
        storage
            .has_live_scheduled_run(JobSource::App, "tides", "/other", owner("a"))
            .unwrap()
    };

    let storage = with_job("every 1h");
    assert!(
        storage
            .start_scheduled_run(&run("held", RunTrigger::Manual), owner("a"))
            .unwrap()
    );
    assert!(!manual(&storage));
    assert!(is_live(&storage));

    let storage = with_job("every 1h");
    suspend(&storage, "held", JobSource::App);
    assert!(!manual(&storage));
    assert!(is_live(&storage));
    finish(&storage, "held");
    assert!(!is_live(&storage));
    assert!(manual(&storage));
}

#[test]
fn a_run_in_another_folder_holds_the_job() {
    let storage = with_job("every 1h");
    let mut held = run("held", RunTrigger::Manual);
    held.directory = "/other".into();
    assert!(storage.start_scheduled_run(&held, owner("a")).unwrap());
    let due = run("r1", RunTrigger::Schedule);
    assert_eq!(
        claim_due(&storage, &due, at(0), Some(at(3600))),
        ClaimOutcome::Skipped
    );
}

#[test]
fn only_a_paused_job_is_passed() {
    let storage = with_job("every 1h");
    assert!(!storage.pass_app_job("tides", at(0), at(3600)).unwrap());
    assert!(storage.set_app_job_enabled("tides", false, None).unwrap());
    assert!(!storage.pass_app_job("tides", at(1), at(3600)).unwrap());
    assert!(storage.pass_app_job("tides", at(0), at(3600)).unwrap());
    assert_eq!(stored(&storage).next_due, at(3600));
    assert!(
        storage
            .set_app_job_enabled("tides", true, Some(at(7200)))
            .unwrap()
    );
    assert!(stored(&storage).enabled);
    assert_eq!(stored(&storage).next_due, at(7200));
    assert!(!storage.set_app_job_enabled("none", true, None).unwrap());
}

#[test]
fn the_runs_of_a_source_are_listed_newest_first() {
    let storage = Storage::open_in_memory().unwrap();
    let rows = [
        ("old", JobSource::App, "tides", 1),
        ("config", JobSource::Config, "tides", 2),
        ("new", JobSource::App, "moon", 3),
    ];
    for (id, source, job_id, seconds) in rows {
        let mut run = run(id, RunTrigger::Webhook);
        run.source = source;
        run.job_id = job_id.into();
        run.started_at = at(seconds);
        assert!(storage.start_scheduled_run(&run, owner("a")).unwrap());
    }
    let ids = |limit| -> Vec<String> {
        storage
            .list_recent_runs(Some(JobSource::App), limit)
            .unwrap()
            .into_iter()
            .map(|run| run.id)
            .collect()
    };
    assert_eq!(ids(10), ["new", "old"]);
    assert_eq!(ids(1), ["new"]);
}

#[test]
fn the_last_start_is_of_that_job_and_not_a_skipped_one() {
    let storage = with_job("every 1h");
    let last = |source| storage.last_scheduled_start(source, "tides").expect("read");
    assert_eq!(last(JobSource::App), None);
    for (id, seconds, directory, outcome) in [
        ("newest", 200, "/elsewhere", RunOutcome::Success),
        ("older", 100, "/work", RunOutcome::Error),
        ("skipped", 300, "/work", RunOutcome::Skipped),
    ] {
        let run = ScheduledRun {
            started_at: at(seconds),
            ended_at: Some(at(seconds)),
            outcome: Some(outcome),
            directory: directory.to_string(),
            ..run(id, RunTrigger::Schedule)
        };
        let recorded = storage.start_scheduled_run(&run, owner("a"));
        assert!(recorded.expect("record a run"));
    }
    assert_eq!(last(JobSource::App), Some(at(200)));
    assert_eq!(last(JobSource::Config), None, "another job of that id");
}

#[test]
fn an_archived_session_is_not_the_jobs_session() {
    let storage = with_job("every 1h");
    assert_eq!(storage.open_app_job_session("tides").unwrap(), None);
    for id in ["first", "second"] {
        storage
            .create_session_with(id, "/work", None, SessionKind::Scheduled)
            .unwrap();
    }
    assert!(storage.set_app_job_session("tides", "first").unwrap());
    assert_eq!(
        storage.open_app_job_session("tides").unwrap().as_deref(),
        Some("first")
    );
    storage.archive_session("first").unwrap();
    assert_eq!(storage.open_app_job_session("tides").unwrap(), None);
    assert!(storage.set_app_job_session("tides", "second").unwrap());
    storage.delete_session("second").unwrap();
    assert_eq!(storage.open_app_job_session("tides").unwrap(), None);
    assert!(!storage.set_app_job_session("none", "first").unwrap());
}

#[test]
fn reset_session_is_stored() {
    let storage = with_job("every 1h");
    let before = job("tides", "every 1h");
    assert!(storage.set_app_job_reset_session("tides", false).unwrap());
    assert!(!stored(&storage).reset_session);
    // Nothing else of the job changes, its prompt included.
    let continuing = AppJob {
        reset_session: false,
        ..before.clone()
    };
    assert_eq!(stored(&storage), continuing);
    assert!(storage.set_app_job_reset_session("tides", true).unwrap());
    assert_eq!(stored(&storage), before);
    assert!(!storage.set_app_job_reset_session("none", false).unwrap());
}

/// A database where owner `a` has the live run `r1` of `tides`, whose session
/// `job` holds one message and is unread.
fn with_run_in_session() -> Storage {
    let storage = with_job("every 1h");
    storage
        .create_session_with("job", "/tmp/project", None, SessionKind::Scheduled)
        .unwrap();
    storage
        .create_message(&Message::user_text("job", "low tide at noon"))
        .unwrap();
    storage.set_session_unread("job", true).unwrap();
    let started = storage.start_scheduled_run(&run("r1", RunTrigger::Manual), owner("a"));
    assert!(started.unwrap());
    storage
}

/// The heartbeat of `r1`, the number of messages in `job`, and whether it is unread.
fn state_of_session(storage: &Storage) -> (i64, usize, bool) {
    let heartbeat = storage
        .conn_lock_for_test()
        .unwrap()
        .query_row(
            "SELECT heartbeat_ms FROM scheduled_runs WHERE id = 'r1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    (
        heartbeat,
        storage.get_messages("job").unwrap().len(),
        storage.unread_session_ids().unwrap().contains("job"),
    )
}

#[test]
fn the_owner_of_a_run_restarts_its_session() {
    let storage = with_run_in_session();
    let restarted = storage.restart_scheduled_run_session("r1", "a", NOW + 5, "job");
    assert!(restarted.unwrap());
    assert_eq!(state_of_session(&storage), (NOW + 5, 0, false));
}

#[test]
fn a_run_that_lost_its_token_deletes_nothing() {
    let storage = with_run_in_session();
    let restart = |token| {
        storage
            .restart_scheduled_run_session("r1", token, NOW + 5, "job")
            .unwrap()
    };
    assert!(!restart("b"), "another engine owns it");
    assert_eq!(state_of_session(&storage), (NOW, 1, true));
    storage
        .finish_scheduled_run("r1", "a", RunOutcome::Error, None, None)
        .unwrap();
    assert!(!restart("a"), "it has ended");
    assert_eq!(state_of_session(&storage), (NOW, 1, true));
}

#[test]
fn a_session_is_restarted_as_a_whole_or_not_at_all() {
    let storage = with_run_in_session();
    storage
        .conn_lock_for_test()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER keep_messages BEFORE DELETE ON messages \
             BEGIN SELECT RAISE(ABORT, 'messages are kept'); END",
        )
        .unwrap();
    let failed = storage.restart_scheduled_run_session("r1", "a", NOW + 5, "job");
    assert!(failed.is_err());
    assert_eq!(state_of_session(&storage), (NOW, 1, true));
}

#[test]
fn a_scheduled_session_is_listed() {
    let storage = Storage::open_in_memory().unwrap();
    storage
        .create_session_with("job", "/tmp/project", None, SessionKind::Scheduled)
        .unwrap();
    assert_eq!(
        storage.session_kind("job").unwrap(),
        Some(SessionKind::Scheduled)
    );
    let listed: Vec<String> = storage
        .list_sessions_grouped()
        .unwrap()
        .into_iter()
        .flat_map(|group| group.sessions)
        .map(|session| session.id)
        .collect();
    assert_eq!(listed, ["job"]);
    assert!(storage.scheduled_session_ids().unwrap().contains("job"));
    storage.archive_session("job").unwrap();
    assert!(storage.scheduled_session_ids().unwrap().is_empty());
}

#[test]
fn a_version_30_database_gets_the_table() {
    let dir = crate::test_temp_dir().unwrap();
    let path = dir.path().join("codemason.db");
    {
        let storage = Storage::open(&path).unwrap();
        let guard = storage.conn_lock_for_test().unwrap();
        guard
            .execute_batch(
                "DROP TABLE scheduled_jobs;
                 UPDATE settings SET value = '30' WHERE key = 'schema_version';",
            )
            .unwrap();
    }
    let storage = Storage::open(&path).unwrap();
    assert_eq!(
        storage.get_setting("schema_version").unwrap(),
        Some(SCHEMA_VERSION.to_string())
    );
    assert!(storage.insert_app_job(&job("tides", "every 1h")).unwrap());
}

#[test]
fn an_unknown_or_deleted_job_is_none() {
    let storage = with_job("every 1h");
    assert_eq!(storage.app_job("does-not-exist").unwrap(), None);
    assert!(storage.delete_app_job("tides").unwrap());
    assert_eq!(storage.app_job("tides").unwrap(), None);
}

#[test]
fn jobs_are_listed_by_due_time_with_every_field() {
    let storage = Storage::open_in_memory().unwrap();
    let mut late = job("a-late", "every 1h");
    late.next_due = at(300);
    let mut early = job("c-early", "at 5pm");
    early.next_due = at(100);
    let mut middle = job("b-middle", "from 5pm every 1mo");
    middle.next_due = at(200);
    middle.work = codemason_types::JobWork::Agent {
        agent: "coder".into(),
        prompt: "check the tides".into(),
    };
    middle.reset_session = false;
    for job in [&late, &early, &middle] {
        assert!(storage.insert_app_job(job).unwrap());
    }
    assert_eq!(storage.list_app_jobs().unwrap(), [early, middle, late]);
}

#[test]
fn a_prompt_is_stored_unchanged() {
    let storage = Storage::open_in_memory().unwrap();
    let special = "Run \"tests\" with\nnewlines\tand tabs \u{2014} caf\u{e9} na\u{ef}ve";
    for (id, prompt) in [
        ("special", special.to_string()),
        ("long", "x".repeat(10_240)),
    ] {
        let mut job = job(id, "every 1h");
        job.work = codemason_types::JobWork::Agent {
            agent: "general".into(),
            prompt,
        };
        assert!(storage.insert_app_job(&job).unwrap());
        assert_eq!(storage.app_job(id).unwrap(), Some(job));
    }
}

#[test]
fn a_claim_and_a_pause_leave_the_other_fields() {
    let storage = with_job("every 1h");
    let mut expected = stored(&storage);
    let run = run("r1", RunTrigger::Schedule);
    assert_eq!(
        claim_due(&storage, &run, at(0), Some(at(3600))),
        ClaimOutcome::Started
    );
    expected.next_due = at(3600);
    expected.last_fired = Some(at(1));
    assert_eq!(stored(&storage), expected);

    for enabled in [false, true] {
        assert!(storage.set_app_job_enabled("tides", enabled, None).unwrap());
        expected.enabled = enabled;
        assert_eq!(stored(&storage), expected);
    }
}

#[test]
fn a_renamed_session_stays_with_its_job() {
    let storage = Storage::open_in_memory().unwrap();
    for id in ["nightly", "digest"] {
        assert!(storage.insert_app_job(&job(id, "every 1h")).unwrap());
    }
    storage
        .create_session_with("run", "/work", None, SessionKind::Scheduled)
        .unwrap();
    storage.update_session("run", "nightly").unwrap();
    assert!(storage.set_app_job_session("nightly", "run").unwrap());

    // Named after the other job now.
    storage.update_session("run", "digest").unwrap();
    let session_of = |id| storage.open_app_job_session(id).unwrap();
    assert_eq!(session_of("nightly").as_deref(), Some("run"));
    assert_eq!(session_of("digest"), None);
}

// ---------------------------------------------------------------------------
// The jobs of a project
// ---------------------------------------------------------------------------

fn job_in(storage: &Storage, id: &str, directory: &str, session: Option<&str>) {
    let mut job = job(id, "every 1h");
    job.directory = directory.into();
    job.session_id = session.map(Into::into);
    assert!(storage.insert_app_job(&job).unwrap());
}

fn jobs_of(storage: &Storage, project: &str) -> Vec<String> {
    let jobs = storage.list_app_jobs_of_project(project).unwrap();
    jobs.into_iter().map(|job| job.id).collect()
}

#[test]
fn the_jobs_of_a_project_are_those_of_its_sessions_and_folders() {
    let storage = Storage::open_in_memory().unwrap();
    let app = storage.ensure_project("/a/app").unwrap().id;
    let other = storage.ensure_project("/a/app2").unwrap().id;
    let checkout = SessionCheckout {
        worktree: Some("/trees/feature".into()),
        ..SessionCheckout::default()
    };
    storage
        .create_session_in_project("branch", &app, "/trees/feature", &checkout)
        .unwrap();
    job_in(&storage, "folder", "/a/app", None);
    job_in(&storage, "lost-session", "/a/app", Some("not-there"));
    job_in(&storage, "prefix", "/a/app2", None);
    job_in(&storage, "session", "/a/app2", Some("branch"));
    job_in(&storage, "unknown", "/a", None);
    job_in(&storage, "worktree", "/trees/feature", None);
    storage.set_app_job_enabled("folder", false, None).unwrap();

    let ids = ["folder", "lost-session", "session", "worktree"];
    assert_eq!(jobs_of(&storage, &app), ids);
    assert_eq!(jobs_of(&storage, &other), ["prefix"]);
}

#[test]
fn listing_the_jobs_of_a_project_changes_no_project() {
    let storage = Storage::open_in_memory().unwrap();
    let gone = storage.ensure_project("/a/gone").unwrap().id;
    storage.archive_project(&gone).unwrap();
    job_in(&storage, "gone", "/a/gone", None);
    job_in(&storage, "new", "/a/new", None);

    assert_eq!(jobs_of(&storage, &gone), ["gone"]);

    assert_eq!(storage.list_projects().unwrap(), []);
    assert!(storage.get_project_by_worktree("/a/new").unwrap().is_none());
}

/// The run of a config job is found by the session it works in.
#[test]
fn a_job_that_runs_in_a_session_keeps_the_jobs() {
    let storage = with_job("every 1h");
    let ids = ["tides".to_string()];
    let sessions = ["work".to_string(), "idle".to_string()];
    let mut of_config = run("config", RunTrigger::Schedule);
    of_config.source = JobSource::Config;
    of_config.job_id = "sweep".to_string();
    assert!(storage.start_scheduled_run(&of_config, owner("a")).unwrap());
    let running = |sessions: &[String]| storage.running_job(&ids, sessions, owner("b")).unwrap();
    assert_eq!(running(&sessions), None, "it has no session yet");
    let bound = storage.set_scheduled_run_session("config", "a", "work");
    assert!(bound.unwrap());

    let sweep = Some((JobSource::Config, "sweep".to_string()));
    assert_eq!(running(&sessions), sweep);
    assert_eq!(running(&sessions[1..]), None);
    let delete = || {
        storage
            .delete_idle_app_jobs(&ids, &sessions, owner("b"))
            .unwrap()
    };
    assert_eq!(delete(), sweep);
    assert_eq!(storage.list_app_jobs().unwrap().len(), 1);

    let ended = storage.finish_scheduled_run("config", "a", RunOutcome::Success, None, None);
    assert!(ended.unwrap());
    assert_eq!(delete(), None);
    assert_eq!(storage.list_app_jobs().unwrap().len(), 0);
}

#[test]
fn jobs_are_deleted_together_or_not_at_all() {
    let storage = with_job("every 1h");
    for id in ["idle", "kept"] {
        job_in(&storage, id, "/work", None);
    }
    let ids = ["idle".to_string(), "tides".to_string()];
    let delete = |seen_by| storage.delete_idle_app_jobs(&ids, &[], seen_by).unwrap();
    // A config job of the same name does not count.
    let mut of_config = run("config", RunTrigger::Manual);
    of_config.source = JobSource::Config;
    assert!(storage.start_scheduled_run(&of_config, owner("a")).unwrap());
    assert_eq!(storage.running_job(&ids, &[], owner("b")).unwrap(), None);
    let live = run("live", RunTrigger::Schedule);
    assert!(storage.start_scheduled_run(&live, owner("a")).unwrap());

    let running = Some((JobSource::App, "tides".to_string()));
    assert_eq!(storage.running_job(&ids, &[], owner("b")).unwrap(), running);
    assert_eq!(delete(owner("b")), running);
    assert_eq!(storage.list_app_jobs().unwrap().len(), 3);

    let later = RunOwner {
        stale_before_ms: NOW + 1,
        ..owner("b")
    };
    assert_eq!(storage.running_job(&ids, &[], later).unwrap(), None);
    // Its own runs are alive however old their heartbeat is.
    let own = RunOwner {
        token: "a",
        ..later
    };
    assert_eq!(storage.running_job(&ids, &[], own).unwrap(), running);
    assert!(
        storage
            .heartbeat_scheduled_run("live", "a", NOW, true)
            .unwrap()
    );
    assert_eq!(delete(owner("b")), None);
    let left: Vec<_> = storage.list_app_jobs().unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].id, "kept");
    assert_eq!(runs(&storage).len(), 1, "the history stays");
}

#[test]
fn a_damaged_job_does_not_hide_the_others() {
    let storage = with_job("every 1h");
    for id in ["broken", "moon"] {
        assert!(storage.insert_app_job(&job(id, "every 1h")).unwrap());
    }
    storage
        .conn_lock_for_test()
        .unwrap()
        .execute_batch("UPDATE scheduled_jobs SET next_due = 'never' WHERE id = 'broken'")
        .unwrap();

    let (jobs, damaged) = storage.list_readable_app_jobs().unwrap();

    let ids: Vec<_> = jobs.iter().map(|job| job.id.as_str()).collect();
    assert_eq!(ids, ["moon", "tides"]);
    assert_eq!(damaged.len(), 1);
    assert_eq!(damaged[0].id, "broken");
    assert_ne!(damaged[0].reason, "");
}

#[test]
fn a_workflow_job_is_stored_and_read_back() {
    let inputs = [
        ("goal", "say \"hello\"\nthen 'bye'"),
        ("place", "K\u{f6}ln \u{65e5}\u{672c}"),
    ];
    let workflow = codemason_types::JobWorkflow {
        name: "nightly".to_string(),
        inputs: inputs
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .into(),
    };
    let added = AppJob::for_workflow(
        "tides".into(),
        workflow.clone(),
        "/work".into(),
        "every 1h",
        at(-7200),
    )
    .unwrap();
    let storage = Storage::open_in_memory().unwrap();
    assert!(storage.insert_app_job(&added).unwrap());

    let job = stored(&storage);
    assert_eq!(job, added);
    assert_eq!(job.work, codemason_types::JobWork::Workflow(workflow));
    assert_eq!(job.agent(), None);
    assert!(!job.stateful);
    assert_eq!(job.session_id, None);
}
