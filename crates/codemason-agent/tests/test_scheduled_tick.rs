//! When the `JobEngine` (`codemason_agent::scheduled`) starts the jobs of the
//! config: its tick, on one or several engines that share a database.
//!
//! The tests call `tick` with times of their own choice. A tick returns after
//! it has recorded the runs it starts, so a missing run needs no waiting.

#[path = "support/scheduled_fixture.rs"]
mod scheduled_fixture;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use codemason_agent::scheduled::{ConfigSource, ListedJob, StartError};
use codemason_agent::session::processor::CachedConfig;
use codemason_agent::storage::Storage;
use codemason_config::{Config, ConfigJob, JobTrigger, ScheduledConfig};
use codemason_storage::{ClaimOutcome, RunOwner, ScheduledTimer, TimerClaim};
use codemason_types::{AppJob, JobSource, RunOutcome, RunTrigger, ScheduledRun};

use scheduled_fixture::{Process, Script, config_with, definition, process, wait_until};

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// The job `id` on `schedule`, whose prompt is its id.
fn job(id: &str, schedule: &str) -> ConfigJob {
    ConfigJob {
        prompt: format!("prompt of {id}"),
        trigger: JobTrigger::Schedule {
            schedule: schedule.to_string(),
        },
        ..definition(id)
    }
}

/// The schedule of a job that is due once, at `at`.
fn once(at: DateTime<Utc>) -> String {
    format!("at {}", at.to_rfc3339())
}

fn hours(count: i64) -> TimeDelta {
    TimeDelta::hours(count)
}

/// A database, and two folders to launch processes in.
struct World {
    storage: Arc<Storage>,
    script: Script,
    a: tempfile::TempDir,
    b: tempfile::TempDir,
    start: DateTime<Utc>,
}

impl World {
    fn new() -> Self {
        Self::with_script(Script::replying())
    }

    fn with_script(script: Script) -> Self {
        Self {
            storage: Arc::new(Storage::open_in_memory().expect("in-memory storage")),
            script,
            a: crate::test_temp_dir().expect("tempdir"),
            b: crate::test_temp_dir().expect("tempdir"),
            start: Utc::now(),
        }
    }

    /// A new process in `folder` that keeps `config`.
    fn fixed(&self, folder: &Path, config: ScheduledConfig) -> Process {
        self.process(folder, ConfigSource::Fixed(config), Config::default())
    }

    /// A new process in `folder` that reads its config again at every tick.
    fn live(&self, folder: &Path, config: ScheduledConfig) -> Process {
        self.process(folder, ConfigSource::Live, process_config(config))
    }

    fn process(&self, folder: &Path, source: ConfigSource, config: Config) -> Process {
        let storage = Arc::clone(&self.storage);
        process(storage, source, folder, Some(&self.script), config)
    }

    /// The runs of job `id`, oldest first.
    fn runs(&self, id: &str) -> Vec<ScheduledRun> {
        let runs = self.storage.list_scheduled_runs(JobSource::Config, id, 100);
        let mut runs = runs.expect("list runs");
        runs.reverse();
        runs
    }

    /// Waits until every run of job `id` has ended, and returns them.
    async fn ended(&self, id: &str) -> Vec<ScheduledRun> {
        wait_until("the runs end", || {
            self.runs(id).iter().all(ScheduledRun::is_terminal)
        })
        .await;
        self.runs(id)
    }

    fn timer(&self, id: &str, folder: &str) -> ScheduledTimer {
        let timer = self.storage.scheduled_timer(id, folder);
        timer.expect("read timer").expect("timer exists")
    }
}

fn process_config(config: ScheduledConfig) -> Config {
    let mut process_config = Config::default();
    process_config.scheduled = Some(config);
    process_config
}

/// Replaces the config of a live process, as an edit of the file does.
fn edit_config(process: &Process, config: ScheduledConfig) {
    *process.processor.cached_config.lock() = Some(CachedConfig {
        config: Arc::new(process_config(config)),
        file_mtimes: Vec::new(),
        env_overrides_present: false,
        load_error: None,
    });
}

/// The name a folder is stored under; on Windows that is without `\\?\`.
fn stored(folder: &Path) -> String {
    let folder = dunce::canonicalize(folder).expect("canonical");
    folder.display().to_string()
}

fn started_at(runs: &[ScheduledRun]) -> Vec<DateTime<Utc>> {
    runs.iter().map(|run| run.started_at).collect()
}

async fn status(process: &Process, id: &str) -> ListedJob {
    let jobs = process.engine.jobs().await.expect("jobs");
    let found = jobs.into_iter().find(|job| job.id() == id);
    found.expect("the job is listed")
}

/// Collects the warnings logged in the thread it is set for.
#[derive(Clone, Default)]
struct Warnings(Arc<Mutex<Vec<u8>>>);

impl Write for Warnings {
    fn write(&mut self, text: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("log").write(text)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Warnings {
    fn collect(&self) -> tracing::subscriber::DefaultGuard {
        let log = self.clone();
        tracing::subscriber::set_default(
            tracing_subscriber::fmt()
                .with_max_level(tracing::Level::WARN)
                .with_ansi(false)
                .with_writer(move || log.clone())
                .finish(),
        )
    }

    /// How many lines contain `text`.
    fn count(&self, text: &str) -> usize {
        let log = String::from_utf8(self.0.lock().expect("log").clone()).expect("UTF-8");
        log.lines().filter(|line| line.contains(text)).count()
    }
}

// ---------------------------------------------------------------------------
// Each due time once
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn two_engines_start_a_due_job_once() {
    let mut world = World::new();
    let database = world.b.path().join("jobs.db");
    let config = config_with(vec![job("report", "every 1h")]);
    let mut open = || {
        world.storage = Arc::new(Storage::open(&database).expect("open"));
        world.fixed(world.a.path(), config.clone())
    };
    let (first, second) = (open(), open());
    first.engine.tick(world.start).await;
    second.engine.tick(world.start).await;

    // Several due times, because one could be started once by luck.
    let mut due = Vec::new();
    for hour in 1..=8 {
        due.push(world.start + hours(hour));
        let now = world.start + hours(hour);
        tokio::join!(first.engine.tick(now), second.engine.tick(now));
        let runs = world.ended("report").await;
        assert_eq!(started_at(&runs), due);
    }
    let runs = world.runs("report");
    assert!(
        runs.iter()
            .all(|run| run.outcome == Some(RunOutcome::Success)),
        "{runs:?}"
    );
}

#[tokio::test]
async fn a_repeating_job_keeps_its_time_across_a_restart() {
    let world = World::new();
    let config = config_with(vec![job("daily", "every 24h")]);
    let before = world.fixed(world.a.path(), config.clone());
    before.engine.tick(world.start).await;

    let after = world.fixed(world.a.path(), config);
    after.engine.tick(world.start + hours(23)).await;
    assert_eq!(world.runs("daily"), []);
    let due = world.start + hours(24);
    assert_eq!(status(&after, "daily").await.next_due, Some(due));
    after.engine.tick(due).await;

    let runs = world.ended("daily").await;
    assert_eq!(started_at(&runs), [due]);
    assert_eq!(runs[0].trigger, RunTrigger::Schedule);
    assert_eq!(runs[0].outcome, Some(RunOutcome::Success));
}

#[tokio::test]
async fn a_missed_time_runs_once() {
    let world = World::new();
    let config = config_with(vec![job("report", "every 1h")]);
    let before = world.fixed(world.a.path(), config.clone());
    before.engine.tick(world.start).await;

    // Due at 1 h, 2 h, 3 h and 4 h.
    let now = world.start + hours(4) + TimeDelta::minutes(10);
    let after = world.fixed(world.a.path(), config);
    after.engine.tick(now).await;
    assert_eq!(world.ended("report").await.len(), 1);
    after.engine.tick(now).await;

    assert_eq!(started_at(&world.runs("report")), [now]);
    assert_eq!(
        status(&after, "report").await.next_due,
        Some(world.start + hours(5))
    );
}

#[tokio::test]
async fn a_scheduled_run_with_an_unknown_backend_starts_no_agent() {
    let world = World::new();
    let mut confined = job("confined", "at 2020-01-01T00:00:00Z");
    confined.backend = Some("dokcer".to_string());
    let process = world.fixed(world.a.path(), config_with(vec![confined]));

    process.engine.tick(world.start).await;

    let runs = world.ended("confined").await;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].outcome, Some(RunOutcome::Error));
    let detail = runs[0].detail.as_deref().unwrap_or_default();
    assert!(detail.contains("`dokcer`"), "{detail}");
    assert!(world.script.requests().is_empty(), "an agent started");
}

#[tokio::test]
async fn a_one_shot_runs_once_across_restarts_and_folders() {
    let world = World::new();
    let due = world.start + hours(1);
    let mut elsewhere = job("elsewhere", &once(due));
    elsewhere.directory = Some(world.b.path().to_path_buf());
    // Its time passed while no process was open.
    let missed = job("missed", &once(world.start - hours(48)));
    let config = config_with(vec![job("launch", &once(due)), elsewhere, missed]);

    let first = world.fixed(world.a.path(), config.clone());
    first.engine.tick(world.start).await;
    assert_eq!(world.runs("launch"), []);
    assert_eq!(status(&first, "launch").await.next_due, Some(due));
    assert_eq!(world.ended("missed").await.len(), 1);
    first.engine.tick(due).await;
    for id in ["launch", "elsewhere"] {
        assert_eq!(world.ended(id).await.len(), 1, "{id}");
    }

    for folder in [world.a.path(), world.b.path()] {
        let next = world.fixed(folder, config.clone());
        next.engine.tick(due + hours(1)).await;
        next.engine.tick(due + hours(2)).await;
        assert_eq!(status(&next, "launch").await.next_due, None);
    }
    for (id, folder) in [
        ("launch", world.a.path()),
        ("elsewhere", world.b.path()),
        ("missed", world.a.path()),
    ] {
        let runs = world.ended(id).await;
        assert_eq!(runs.len(), 1, "{id}");
        assert_eq!(runs[0].directory, stored(folder), "{id}");
        assert!(world.timer(id, "").done, "{id}");
    }
}

#[tokio::test]
async fn history_is_pruned_after_a_skipped_run() {
    let world = World::with_script(Script::gated());
    let mut config = config_with(vec![job("report", "every 1h")]);
    config.run_history_cap = 3;
    let process = world.fixed(world.a.path(), config);
    process.engine.tick(world.start).await;
    let manual = process.engine.run_manual("report", world.a.path()).await;
    let manual = manual.expect("run");

    // The manual run goes on all the time.
    for hour in 1..=6 {
        process.engine.tick(Utc::now() + hours(hour)).await;
    }

    let runs = world.runs("report");
    assert_eq!(
        runs.len(),
        4,
        "the live run and three skipped ones: {runs:?}"
    );
    assert!(runs.iter().any(|run| run.id == manual.id));
    world.script.open_gate();
    world.ended("report").await;
}

#[tokio::test]
async fn a_one_shot_waits_for_the_live_run() {
    let world = World::with_script(Script::gated());
    let due = world.start + hours(1);
    let config = config_with(vec![job("launch", &once(due))]);
    let process = world.fixed(world.a.path(), config);
    let manual = process.engine.run_manual("launch", world.a.path()).await;
    let manual = manual.expect("run");

    process.engine.tick(due).await;
    process.engine.tick(due + TimeDelta::minutes(1)).await;
    let runs = world.runs("launch");
    assert_eq!(runs.len(), 2, "one skipped row: {runs:?}");
    assert_eq!(runs[1].outcome, Some(RunOutcome::Skipped));
    assert_eq!(runs[1].started_at, due);

    world.script.open_gate();
    world.ended("launch").await;
    let now = due + TimeDelta::minutes(2);
    process.engine.tick(now).await;
    let runs = world.ended("launch").await;
    assert_eq!(runs.len(), 3);
    assert_eq!(runs[0].id, manual.id);
    assert_eq!(runs[2].started_at, now);
    assert_eq!(runs[2].outcome, Some(RunOutcome::Success));
}

#[tokio::test]
async fn a_stopped_owner_is_closed_and_not_repeated() {
    let world = World::new();
    let folder = stored(world.a.path());
    let due = world.start;
    let next = due + hours(1);
    let timer = world
        .storage
        .set_scheduled_timer("report", &folder, "every 1h", due);
    timer.expect("timer");
    let dead = ScheduledRun {
        started_at: due,
        ..ScheduledRun::start(
            "dead-run".to_string(),
            JobSource::Config,
            "report".to_string(),
            folder.clone(),
            RunTrigger::Schedule,
            "local".to_string(),
        )
    };
    let claimed = world.storage.claim_scheduled_timer(
        &TimerClaim {
            run: &dead,
            timer_directory: &folder,
            schedule: "every 1h",
            expected_due: due,
            next_due: Some(next),
        },
        RunOwner {
            token: "dead-owner",
            now_ms: Utc::now().timestamp_millis() - 10_000,
            stale_before_ms: 0,
        },
    );
    assert_eq!(claimed.expect("claim"), ClaimOutcome::Started);

    let process = world.fixed(world.a.path(), config_with(vec![job("report", "every 1h")]));
    process.engine.tick(due + TimeDelta::minutes(1)).await;

    let runs = world.runs("report");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].outcome, Some(RunOutcome::Error));
    let detail = runs[0].detail.as_deref().unwrap_or_default();
    assert!(detail.contains("interrupted"), "detail: {detail}");
    process.engine.tick(next).await;
    assert_eq!(started_at(&world.ended("report").await), [due, next]);
}

// ---------------------------------------------------------------------------
// Folders
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_repeating_job_has_a_timer_per_launch_folder() {
    let world = World::new();
    let config = config_with(vec![job("report", "every 1h")]);
    let processes = [world.a.path(), world.b.path()].map(|f| world.fixed(f, config.clone()));
    for now in [world.start, world.start + hours(1)] {
        for process in &processes {
            process.engine.tick(now).await;
        }
    }

    let runs = world.ended("report").await;
    let folders: Vec<_> = runs.iter().map(|run| run.directory.clone()).collect();
    assert_eq!(folders, [stored(world.a.path()), stored(world.b.path())]);
}

#[tokio::test]
async fn a_job_with_a_directory_runs_there_once() {
    let world = World::new();
    let own = crate::test_temp_dir().expect("tempdir");
    let mut report = job("report", "every 1h");
    report.directory = Some(own.path().to_path_buf());
    let config = config_with(vec![report]);
    let processes = [world.a.path(), world.b.path()].map(|f| world.fixed(f, config.clone()));
    for now in [world.start, world.start + hours(1)] {
        for process in &processes {
            process.engine.tick(now).await;
        }
    }

    let runs = world.ended("report").await;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].directory, stored(own.path()));
    let output = PathBuf::from(runs[0].output_ref.as_deref().expect("output"));
    assert!(output.starts_with(stored(own.path())));
}

// ---------------------------------------------------------------------------
// What the config says
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_paused_job_moves_on_without_a_run() {
    let on = |world: &World| {
        vec![
            job("report", "every 1h"),
            job("launch", &once(world.start + hours(1))),
        ]
    };
    for service_off in [false, true] {
        let world = World::new();
        let mut paused = config_with(on(&world));
        if service_off {
            paused.enabled = false;
        } else {
            for def in &mut paused.jobs {
                def.enabled = false;
            }
        }
        let process = world.live(world.a.path(), paused);
        process.engine.tick(world.start).await;
        process.engine.tick(world.start + hours(1)).await;

        edit_config(&process, config_with(on(&world)));
        process
            .engine
            .tick(world.start + TimeDelta::minutes(90))
            .await;
        assert_eq!(world.runs("report"), []);
        process.engine.tick(world.start + hours(2)).await;

        let runs = world.ended("report").await;
        assert_eq!(started_at(&runs), [world.start + hours(2)]);
        assert_eq!(world.runs("launch"), []);
        assert!(world.timer("launch", "").done, "its only time has passed");
    }
}

#[tokio::test]
async fn a_switched_off_job_has_no_upcoming_time() {
    let world = World::new();
    let due = world.start + hours(1);
    let jobs = vec![job("report", "every 1h"), job("launch", &once(due))];
    let on = config_with(jobs);
    let mut job_off = on.clone();
    for def in &mut job_off.jobs {
        def.enabled = false;
    }
    let mut service_off = on.clone();
    service_off.enabled = false;
    let process = world.live(world.a.path(), on);
    process.engine.tick(world.start).await;
    for id in ["report", "launch"] {
        assert_eq!(status(&process, id).await.upcoming(), Some(due), "{id}");
    }

    for off in [job_off, service_off] {
        edit_config(&process, off);
        for id in ["report", "launch"] {
            let status = status(&process, id).await;
            assert_eq!(status.next_due, Some(due), "{id}: where its timer stands");
            assert_eq!(status.upcoming(), None, "{id}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the lock keeps the database busy
async fn a_tick_without_jobs_leaves_the_database_alone() {
    let world = World::new();
    let absent = world.process(world.a.path(), ConfigSource::Live, Config::default());
    let empty = world.live(world.a.path(), config_with(Vec::new()));

    let busy = world.storage.conn_lock_for_test().expect("connection");
    for (name, process) in [("no block", absent), ("no jobs", empty)] {
        let tick = process.engine.tick(world.start);
        let ticked = tokio::time::timeout(Duration::from_secs(2), tick).await;
        assert!(ticked.is_ok(), "{name}: the tick waits for the database");
    }
    drop(busy);
}

#[tokio::test]
async fn an_absent_block_refuses_a_manual_start() {
    let world = World::new();
    let process = world.process(world.a.path(), ConfigSource::Live, Config::default());
    let refused = process.engine.run_manual("report", world.a.path()).await;
    assert!(matches!(refused, Err(StartError::Disabled)), "{refused:?}");

    // The app reads its config live, so a block that is added switches it on.
    edit_config(&process, config_with(vec![job("report", "every 1h")]));
    let started = process.engine.run_manual("report", world.a.path()).await;
    started.expect("run");
    assert_eq!(world.ended("report").await.len(), 1);
}

/// Two processes in one folder that differ only in the switch of the jobs.
struct OffAndOn {
    off: Process,
    on: Process,
}

impl OffAndOn {
    fn new(world: &World, jobs: Vec<ConfigJob>) -> Self {
        let on = config_with(jobs);
        let off = ScheduledConfig {
            enabled: false,
            ..on.clone()
        };
        Self {
            off: world.fixed(world.a.path(), off),
            on: world.fixed(world.a.path(), on),
        }
    }

    /// Ticks both, the one that has the jobs switched off first.
    async fn tick(&self, now: DateTime<Utc>) {
        self.off.engine.tick(now).await;
        self.on.engine.tick(now).await;
    }
}

/// The times of `count` ticks, 30 s apart, from `first` on.
fn ticks(first: DateTime<Utc>, count: i32) -> impl Iterator<Item = DateTime<Utc>> {
    (0..count).map(move |tick| first + TimeDelta::seconds(30) * tick)
}

#[tokio::test]
async fn a_paused_engine_leaves_a_repeating_job_to_an_active_one() {
    let world = World::new();
    let both = OffAndOn::new(&world, vec![job("report", "every 1h")]);
    both.tick(world.start).await;

    let due = [1, 2].map(|hour| world.start + hours(hour));
    for first in due {
        for now in ticks(first, 5) {
            both.tick(now).await;
            world.ended("report").await;
        }
    }

    assert_eq!(started_at(&world.runs("report")), due);
}

#[tokio::test]
async fn a_paused_engine_leaves_a_one_shot_to_an_active_one() {
    let world = World::new();
    let due = world.start + hours(1);
    let both = OffAndOn::new(&world, vec![job("launch", &once(due))]);
    both.tick(world.start).await;

    for now in ticks(due, 5) {
        both.tick(now).await;
    }

    assert_eq!(started_at(&world.ended("launch").await), [due]);
}

#[tokio::test]
async fn a_paused_engine_leaves_a_waiting_one_shot_alone() {
    let world = World::with_script(Script::gated());
    let due = world.start + hours(1);
    let both = OffAndOn::new(&world, vec![job("launch", &once(due))]);
    let manual = both.on.engine.run_manual("launch", world.a.path()).await;
    manual.expect("run");

    // The live run lasts for 5 min, much longer than the grace.
    for now in ticks(due, 10) {
        both.tick(now).await;
    }
    world.script.open_gate();
    world.ended("launch").await;
    let now = due + TimeDelta::minutes(5);
    both.tick(now).await;

    let runs = world.ended("launch").await;
    assert_eq!(runs.len(), 3, "manual, skipped, scheduled: {runs:?}");
    assert_eq!(runs[2].started_at, now);
    assert_eq!(runs[2].outcome, Some(RunOutcome::Success));
}

#[tokio::test]
async fn a_paused_engine_leaves_an_old_due_time_to_an_active_one() {
    let world = World::new();
    let old = world.start - hours(5);
    let folder = stored(world.a.path());
    let launch = once(old);
    for (id, folder, schedule) in [
        ("report", folder.as_str(), "every 24h"),
        ("launch", "", launch.as_str()),
    ] {
        let timer = world.storage.set_scheduled_timer(id, folder, schedule, old);
        timer.expect("timer");
    }
    let jobs = vec![job("report", "every 24h"), job("launch", &launch)];
    let both = OffAndOn::new(&world, jobs);

    for now in ticks(world.start, 5) {
        both.tick(now).await;
    }

    for id in ["report", "launch"] {
        assert_eq!(started_at(&world.ended(id).await), [world.start], "{id}");
    }
}

#[tokio::test]
async fn a_paused_repeating_job_moves_on_after_the_grace() {
    let world = World::new();
    let due = world.start + hours(1);
    let config = ScheduledConfig {
        enabled: false,
        ..config_with(vec![job("report", "every 1h"), job("launch", &once(due))])
    };
    let folder = stored(world.a.path());
    let paused = world.fixed(world.a.path(), config);
    paused.engine.tick(world.start).await;

    // Enough ticks, but not enough time.
    for seconds in [0, 10, 20, 30, 59] {
        paused.engine.tick(due + TimeDelta::seconds(seconds)).await;
        assert_eq!(world.timer("report", &folder).next_due, due, "{seconds} s");
    }
    paused.engine.tick(due + TimeDelta::seconds(60)).await;
    let second = due + hours(1);
    assert_eq!(world.timer("report", &folder).next_due, second);

    // Enough time, but not enough ticks.
    for seconds in [0, 90] {
        let now = second + TimeDelta::seconds(seconds);
        paused.engine.tick(now).await;
        let next_due = world.timer("report", &folder).next_due;
        assert_eq!(next_due, second, "{seconds} s");
    }
    paused.engine.tick(second + TimeDelta::seconds(91)).await;
    assert_eq!(world.timer("report", &folder).next_due, second + hours(1));

    let launch = world.timer("launch", "");
    assert!(!launch.done, "a one-shot is left as it is");
    assert_eq!(launch.next_due, due);
    for id in ["report", "launch"] {
        assert_eq!(world.runs(id), [], "{id}");
    }
}

#[tokio::test]
async fn a_config_change_applies_at_the_next_tick() {
    let world = World::new();
    let process = world.live(world.a.path(), config_with(Vec::new()));
    process.engine.tick(world.start).await;

    let new = job("new", &once(world.start));
    edit_config(&process, config_with(vec![new, job("report", "every 5h")]));
    process.engine.tick(world.start + hours(1)).await;
    assert_eq!(world.ended("new").await.len(), 1);

    // There and back: the first schedule counts from when it came back.
    edit_config(&process, config_with(vec![job("report", "every 1h")]));
    process.engine.tick(world.start + hours(2)).await;
    process.engine.tick(world.start + hours(3)).await;
    assert_eq!(world.ended("report").await.len(), 1);
    edit_config(&process, config_with(vec![job("report", "every 5h")]));
    process.engine.tick(world.start + hours(4)).await;
    assert_eq!(world.runs("report").len(), 1);
    assert_eq!(
        status(&process, "report").await.next_due,
        Some(world.start + hours(9))
    );
}

#[tokio::test]
async fn an_old_server_config_does_not_reset_the_timer() {
    let world = World::new();
    let mut old = job("report", "every 24h");
    old.prompt = "old prompt".to_string();
    let server = world.fixed(world.a.path(), config_with(vec![old]));
    let app = world.fixed(world.a.path(), config_with(vec![job("report", "every 1h")]));
    let warnings = Warnings::default();
    let logged = warnings.collect();

    for half_hours in 0..=6 {
        let now = world.start + TimeDelta::minutes(30 * half_hours);
        server.engine.tick(now).await;
        app.engine.tick(now).await;
        world.ended("report").await;
    }
    drop(logged);

    let due = [1, 2, 3].map(|hour| world.start + hours(hour));
    assert_eq!(started_at(&world.runs("report")), due);
    let timer = world.timer("report", &stored(world.a.path()));
    assert_eq!(timer.schedule, "every 1h");
    let requests = world.script.requests();
    assert!(requests.iter().all(|text| !text.contains("old prompt")));
    assert_eq!(warnings.count("every 24h"), 1);
    assert_eq!(status(&server, "report").await.next_due, None);
    assert_eq!(
        status(&app, "report").await.next_due,
        Some(world.start + hours(4))
    );
}

#[tokio::test]
async fn a_repeated_id_uses_the_first_job() {
    let world = World::new();
    let config = config_with(vec![
        job("nightly", "every 1h"),
        job("Nightly", "every 1h"),
        // The first job of this id has no schedule, and still counts.
        definition("hook"),
        job("HOOK", "every 1h"),
    ]);
    let process = world.fixed(world.a.path(), config);
    let warnings = Warnings::default();
    let logged = warnings.collect();

    for hour in 0..=2 {
        process.engine.tick(world.start + hours(hour)).await;
        world.ended("nightly").await;
    }
    drop(logged);

    assert_eq!(world.runs("nightly").len(), 2);
    for id in ["Nightly", "hook", "HOOK"] {
        assert_eq!(world.runs(id), [], "{id}");
    }
    let requests = world.script.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests.iter().all(|r| r.contains("prompt of nightly")));
    assert_eq!(warnings.count("Nightly"), 1);
    assert_eq!(warnings.count("HOOK"), 1);
    assert_eq!(status(&process, "Nightly").await.next_due, None);
}

#[tokio::test]
async fn an_invalid_schedule_does_not_stop_other_jobs() {
    let world = World::new();
    let config = config_with(vec![job("typo", "evry 2m"), job("report", "every 1h")]);
    let process = world.fixed(world.a.path(), config);
    let warnings = Warnings::default();
    let logged = warnings.collect();

    for hour in 0..=2 {
        process.engine.tick(world.start + hours(hour)).await;
        world.ended("report").await;
    }
    drop(logged);

    assert_eq!(world.runs("typo"), []);
    assert_eq!(world.runs("report").len(), 2);
    assert_eq!(status(&process, "typo").await.next_due, None);
    assert_eq!(warnings.count("evry 2m"), 1);
}

#[tokio::test]
async fn a_job_is_running_during_a_scheduled_or_manual_run() {
    let world = World::with_script(Script::gated());
    let config = config_with(vec![job("report", "every 1h"), definition("hook")]);
    let process = world.fixed(world.a.path(), config);
    let folder = world.a.path();
    process.engine.tick(world.start).await;
    let webhook = process.engine.run_webhook("hook", folder, "").await;
    webhook.expect("run");
    assert!(!status(&process, "report").await.running);
    assert!(!status(&process, "hook").await.running);

    process.engine.tick(world.start + hours(1)).await;
    let manual = process.engine.run_manual("hook", folder).await;
    manual.expect("run");

    for id in ["report", "hook"] {
        let status = status(&process, id).await;
        assert!(status.running, "{id}");
        assert_eq!(status.directory, stored(folder));
    }
    world.script.open_gate();
    for id in ["report", "hook"] {
        world.ended(id).await;
        assert!(!status(&process, id).await.running, "{id}");
    }
}

// ---------------------------------------------------------------------------
// The loop
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_loop_stops_with_its_handle() {
    let world = World::new();
    let due_job = |id: &str| {
        let mut config = config_with(vec![job(id, &once(world.start))]);
        config.scheduler_tick_secs = 1;
        config
    };
    let process = world.live(world.a.path(), due_job("first"));

    let handle = process.engine.start();
    wait_until("the loop ticks at once", || !world.runs("first").is_empty()).await;
    edit_config(&process, due_job("second"));
    wait_until("the loop goes on", || !world.runs("second").is_empty()).await;
    handle.stop();
    edit_config(&process, due_job("third"));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(world.runs("third"), [], "stopped by `stop`");

    let handle = process.engine.start();
    wait_until("it starts again", || !world.runs("third").is_empty()).await;
    drop(handle);
    edit_config(&process, due_job("fourth"));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(world.runs("fourth"), [], "stopped by dropping the handle");
}

#[tokio::test]
async fn a_stop_during_a_tick_starts_no_further_job() {
    let world = World::new();
    let config = config_with(vec![job("launch", &once(world.start))]);
    let process = world.fixed(world.a.path(), config);

    // The stop comes after the tick has turned to the job.
    let stopped = || {
        let timer = world.storage.scheduled_timer("launch", "");
        timer.expect("read timer").is_some()
    };
    process.engine.tick_until(world.start, stopped).await;

    assert_eq!(world.runs("launch"), []);
    assert!(
        !world.timer("launch", "").done,
        "the due time is still open"
    );
}

/// The id of a config job is the same in any letter case.
#[tokio::test]
async fn a_one_shot_does_not_run_again_in_another_letter_case() {
    let world = World::new();
    let schedule = once(world.start);
    let before = world.live(world.a.path(), config_with(vec![job("Launch", &schedule)]));
    before.engine.tick(world.start).await;
    assert_eq!(world.ended("Launch").await.len(), 1);
    let renamed = config_with(vec![job("launch", &schedule)]);

    edit_config(&before, renamed.clone());
    before.engine.tick(world.start + hours(1)).await;
    let after = world.fixed(world.a.path(), renamed);
    after.engine.tick(world.start + hours(2)).await;

    assert_eq!(world.runs("launch"), []);
    assert_eq!(status(&after, "launch").await.next_due, None);
}

#[tokio::test]
async fn a_live_run_holds_the_job_in_another_letter_case() {
    let world = World::with_script(Script::gated());
    let before = world.fixed(world.a.path(), config_with(vec![job("Report", "every 1h")]));
    before.engine.tick(world.start).await;
    let manual = before.engine.run_manual("Report", world.a.path()).await;
    manual.expect("run");

    let after = world.fixed(world.a.path(), config_with(vec![job("report", "every 1h")]));
    after.engine.tick(world.start + hours(1)).await;

    let runs = world.runs("report");
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(runs[0].outcome, Some(RunOutcome::Skipped));
    world.script.open_gate();
    world.ended("Report").await;
}

/// A stored job that cannot be read is told once, and the others still run.
#[tokio::test]
async fn a_damaged_app_job_does_not_stop_the_others() {
    let world = World::new();
    for id in ["broken", "tides"] {
        let mut stored = AppJob::new(
            id.to_string(),
            "general".to_string(),
            "do it".to_string(),
            stored(world.a.path()),
            "every 1h",
            world.start,
        )
        .expect("job");
        stored.next_due = world.start;
        assert!(world.storage.insert_app_job(&stored).expect("insert"));
    }
    world
        .storage
        .conn_lock_for_test()
        .expect("connection")
        .execute_batch("UPDATE scheduled_jobs SET created_at = '?' WHERE id = 'broken'")
        .expect("damage the row");
    let process = world.fixed(world.a.path(), config_with(Vec::new()));
    let warnings = Warnings::default();
    let _collecting = warnings.collect();

    process.engine.tick(world.start).await;
    process.engine.tick(world.start).await;

    let runs = world
        .storage
        .list_scheduled_runs(JobSource::App, "tides", 10);
    assert_eq!(runs.expect("runs").len(), 1);
    assert_eq!(warnings.count("`broken` cannot be read"), 1);
    let listed = process.engine.jobs().await.expect("the list");
    let ids: Vec<_> = listed.iter().map(ListedJob::id).collect();
    assert_eq!(ids, ["tides"]);
}
