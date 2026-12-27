//! App jobs that a `JobHandler` runs instead of an agent
//! (`codemason_agent::scheduled::handler`): when the engine prepares and polls
//! its work, what it records, and what happens to a run it has lost.

#[path = "support/scheduled_fixture.rs"]
mod scheduled_fixture;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, TimeDelta, Utc};
use codemason_agent::scheduled::handler::{HandlerRun, JobHandler, RESEARCH_AGENT};
use codemason_agent::scheduled::{ConfigSource, Job, NewAppJob, StartError, add_app_job};
use codemason_agent::storage::Storage;
use codemason_config::{AutomationConfig, Config};
use codemason_storage::RunOwner;
use codemason_types::{AppJob, JobSource, RunOutcome, ScheduledRun};
use tokio::sync::Semaphore;

use scheduled_fixture::{Process, Script, process, wait_until};

/// What the work of a [`Gated`] handler does once its gate opens.
#[derive(Clone)]
enum Work {
    Succeed(&'static str),
    Fail(&'static str),
    Panic,
}

/// A handler whose runs wait for a gate.
struct Gated {
    gate: Arc<Semaphore>,
    work: Mutex<Work>,
    /// Makes `prepare` fail with this reason.
    refusal: Mutex<Option<&'static str>>,
    /// The runs that have been polled.
    polled: Arc<AtomicUsize>,
    /// The prepared futures that are gone, finished or not.
    dropped: Arc<AtomicUsize>,
}

struct CountDrop(Arc<AtomicUsize>);

impl Drop for CountDrop {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

impl Gated {
    fn new(work: Work) -> Arc<Self> {
        Arc::new(Self {
            gate: Arc::new(Semaphore::new(0)),
            work: Mutex::new(work),
            refusal: Mutex::new(None),
            polled: Arc::default(),
            dropped: Arc::default(),
        })
    }

    fn open(&self) {
        self.gate.add_permits(1000);
    }

    fn dropped(&self) -> usize {
        self.dropped.load(Ordering::SeqCst)
    }
}

impl JobHandler for Gated {
    fn agent(&self) -> &str {
        RESEARCH_AGENT
    }

    fn prepare(&self, _job: &Job) -> Result<HandlerRun, String> {
        if let Some(reason) = *self.refusal.lock().expect("refusal") {
            return Err(reason.to_string());
        }
        let (gate, polled) = (Arc::clone(&self.gate), Arc::clone(&self.polled));
        let work = self.work.lock().expect("work").clone();
        let held = CountDrop(Arc::clone(&self.dropped));
        Ok(Box::pin(async move {
            let _held = held;
            polled.fetch_add(1, Ordering::SeqCst);
            let _permit = gate.acquire().await.expect("gate");
            match work {
                Work::Succeed(detail) => Ok(Some(detail.to_string())),
                Work::Fail(reason) => Err(reason.to_string()),
                Work::Panic => panic!("the handler panics"),
            }
        }))
    }
}

struct World {
    storage: Arc<Storage>,
    script: Script,
    folder: tempfile::TempDir,
    start: DateTime<Utc>,
}

impl World {
    /// A database with the hourly research job `tides`.
    fn new() -> Self {
        let world = Self {
            storage: Arc::new(Storage::open_in_memory().expect("in-memory storage")),
            script: Script::replying(),
            folder: crate::test_temp_dir().expect("tempdir"),
            start: Utc::now(),
        };
        let new = NewAppJob {
            id: "tides",
            agent: RESEARCH_AGENT,
            schedule: "every 1h",
            prompt: "/research update tides",
            folder: world.folder.path(),
            reset_session: true,
        };
        add_app_job(&world.storage, &new, world.start).expect("add the job");
        world
    }

    /// A new process whose engine has no handler.
    fn process(&self) -> Process {
        process(
            Arc::clone(&self.storage),
            ConfigSource::Fixed(AutomationConfig::default()),
            self.folder.path(),
            Some(&self.script),
            Config::default(),
        )
    }

    fn process_with(&self, handler: &Arc<Gated>) -> Process {
        let process = self.process();
        process
            .engine
            .register(Arc::clone(handler) as Arc<dyn JobHandler>);
        process
    }

    fn hour(&self, hour: i64) -> DateTime<Utc> {
        self.start + TimeDelta::hours(hour)
    }

    fn job(&self) -> AppJob {
        let job = self.storage.app_job("tides").expect("read job");
        job.expect("the job exists")
    }

    /// The runs of the job, oldest first.
    fn runs(&self) -> Vec<ScheduledRun> {
        let runs = self
            .storage
            .list_scheduled_runs(JobSource::App, "tides", 100);
        let mut runs = runs.expect("list runs");
        runs.reverse();
        runs
    }

    async fn ended(&self) -> Vec<ScheduledRun> {
        wait_until("the runs end", || {
            self.runs().iter().all(ScheduledRun::is_terminal)
        })
        .await;
        self.runs()
    }
}

fn outcome_and_detail(run: &ScheduledRun) -> (Option<RunOutcome>, Option<&str>) {
    (run.outcome, run.detail.as_deref())
}

const SUCCESS: Option<RunOutcome> = Some(RunOutcome::Success);
const ERROR: Option<RunOutcome> = Some(RunOutcome::Error);

#[tokio::test]
async fn a_handler_runs_its_job_instead_of_an_agent() {
    let world = World::new();
    let handler = Gated::new(Work::Succeed("found with key=sk-ant-REDACTED"));
    handler.open();
    let process = world.process_with(&handler);

    process.engine.tick(world.hour(1)).await;
    let runs = world.ended().await;

    assert_eq!(runs.len(), 1);
    let run = &runs[0];
    assert_eq!(run.outcome, SUCCESS);
    let detail = run.detail.as_deref().expect("a detail");
    assert!(detail.starts_with("found with "), "{detail}");
    assert!(!detail.contains("abcdefghij"), "{detail}");
    assert_eq!(run.backend, "local");
    assert_eq!((&run.session_id, &run.output_ref), (&None, &None));
    assert_eq!(world.job().session_id, None);
    assert_eq!(world.script.requests(), [""; 0]);
}

#[tokio::test]
async fn an_engine_without_the_handler_leaves_the_job() {
    let world = World::new();
    let due = world.job().next_due;
    let without = world.process();

    without.engine.tick(world.hour(1)).await;
    let manual = without.engine.run_app_job("tides").await;

    assert!(
        matches!(&manual, Err(StartError::Refused(reason))
            if reason == "`tides` is a research update, which this process cannot run"),
        "{manual:?}"
    );
    assert!(world.runs().is_empty(), "{:?}", world.runs());
    assert_eq!(world.job().next_due, due);
    let handler = Gated::new(Work::Succeed("done"));
    handler.open();
    let with = world.process_with(&handler);
    with.engine.tick(world.hour(1)).await;
    let runs = world.ended().await;
    assert_eq!(outcome_and_detail(&runs[0]), (SUCCESS, Some("done")));
}

#[tokio::test]
async fn a_refused_manual_start_records_nothing() {
    let world = World::new();
    let handler = Gated::new(Work::Succeed("done"));
    *handler.refusal.lock().expect("refusal") = Some("the item is busy");
    let process = world.process_with(&handler);

    let refused = process.engine.run_app_job("tides").await;

    assert!(
        matches!(&refused, Err(StartError::Refused(reason)) if reason == "the item is busy"),
        "{refused:?}"
    );
    assert!(world.runs().is_empty(), "{:?}", world.runs());

    // Refused as already running: what was prepared for it is let go.
    *handler.refusal.lock().expect("refusal") = None;
    process.engine.run_app_job("tides").await.expect("run");
    let second = process.engine.run_app_job("tides").await;
    assert!(
        matches!(second, Err(StartError::AlreadyRunning(_))),
        "{second:?}"
    );
    assert_eq!(handler.dropped(), 1);
    handler.open();
    assert_eq!(world.ended().await.len(), 1);
}

#[tokio::test]
async fn a_busy_item_fails_the_scheduled_run() {
    let world = World::new();
    let handler = Gated::new(Work::Succeed("done"));
    *handler.refusal.lock().expect("refusal") = Some("the item is busy");
    let process = world.process_with(&handler);

    process.engine.tick(world.hour(1)).await;
    let runs = world.ended().await;

    assert_eq!(runs.len(), 1);
    assert_eq!(
        outcome_and_detail(&runs[0]),
        (ERROR, Some("the item is busy"))
    );
    assert_eq!(world.job().next_due, world.hour(2));
}

#[tokio::test]
async fn a_failing_or_panicking_handler_is_an_error() {
    let world = World::new();
    let handler = Gated::new(Work::Fail("no report"));
    handler.open();
    let process = world.process_with(&handler);

    for (hour, work) in [
        (1, Work::Fail("no report")),
        (2, Work::Panic),
        (3, Work::Succeed("done")),
    ] {
        *handler.work.lock().expect("work") = work;
        process.engine.tick(world.hour(hour)).await;
        world.ended().await;
    }

    let runs = world.runs();
    let told: Vec<_> = runs.iter().map(outcome_and_detail).collect();
    assert_eq!(
        told,
        [
            (ERROR, Some("no report")),
            (ERROR, Some("the run stopped unexpectedly")),
            (SUCCESS, Some("done")),
        ]
    );
}

#[tokio::test]
async fn a_lost_handler_run_is_dropped() {
    let world = World::new();
    let handler = Gated::new(Work::Succeed("done"));
    let process = world.process_with(&handler);
    process.engine.tick(world.hour(1)).await;
    wait_until("the work starts", || {
        handler.polled.load(Ordering::SeqCst) == 1
    })
    .await;

    let now_ms = Utc::now().timestamp_millis();
    let other = RunOwner {
        token: "other",
        now_ms,
        stale_before_ms: now_ms + 60_000,
    };
    world
        .storage
        .interrupt_stale_scheduled_runs(other)
        .expect("interrupt");

    // The gate stays shut: only dropping the work ends it.
    wait_until("the work is dropped", || handler.dropped() == 1).await;
    let runs = world.ended().await;
    assert_eq!(runs[0].outcome, ERROR);
    let detail = runs[0].detail.as_deref().unwrap_or_default();
    assert!(detail.starts_with("interrupted"), "{detail}");
}
