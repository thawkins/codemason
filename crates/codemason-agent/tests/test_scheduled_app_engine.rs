//! The jobs created in the app on the `JobEngine` (`codemason_agent::scheduled`):
//! when they start, their session, loop state and backend, and pausing them.
//!
//! The tests call `tick` with times of their own choice. A tick returns after
//! it has recorded the runs it starts, so a missing run needs no waiting.

#[path = "support/scheduled_fixture.rs"]
mod scheduled_fixture;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use codemason_agent::event::Event;
use codemason_agent::loop_state::read_inbox;
use codemason_agent::scheduled::{
    AppJobError, ConfigSource, NewAppJob, NewAppWorkflow, StartError, add_app_job,
    add_app_workflow, set_app_job_enabled,
};
use codemason_agent::storage::Storage;
use codemason_agent::task::TaskStatus;
use codemason_config::{Config, ScheduledConfig};
use codemason_storage::{AppJobClaim, ClaimOutcome, RunOwner, SessionCheckout, SessionKind};
use codemason_types::{
    AppJob, JobSource, JobWork, JobWorkflow, RunOutcome, RunTrigger, ScheduledRun,
};

use scheduled_fixture::{Process, Script, config_with, process, wait_until};

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

fn hours(count: i64) -> TimeDelta {
    TimeDelta::hours(count)
}

/// A database, and two folders: the jobs belong to `a`.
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

    /// A new process in `folder` that has no config jobs.
    fn process(&self, folder: &Path) -> Process {
        self.process_with(folder, "{}")
    }

    /// A new process in `folder` with the JSON config `config`.
    fn process_with(&self, folder: &Path, config: &str) -> Process {
        let source = ConfigSource::Fixed(ScheduledConfig::default());
        let config = serde_json::from_str(config).expect("config JSON");
        self.process_from(folder, source, config)
    }

    fn process_from(&self, folder: &Path, source: ConfigSource, config: Config) -> Process {
        let storage = Arc::clone(&self.storage);
        process(storage, source, folder, Some(&self.script), config)
    }

    /// Adds the job `id` of folder `a`.
    fn add(&self, id: &str, schedule: &str) -> AppJob {
        self.add_as(id, schedule, "general", true)
    }

    fn add_as(&self, id: &str, schedule: &str, agent: &str, reset_session: bool) -> AppJob {
        let prompt = format!("prompt of {id}");
        let new = NewAppJob {
            id,
            agent,
            schedule,
            prompt: &prompt,
            folder: self.a.path(),
            reset_session,
        };
        add_app_job(&self.storage, &new, self.start).expect("add the job")
    }

    /// Adds a job that carries loop state.
    fn add_stateful(&self, id: &str) {
        let job = AppJob {
            stateful: true,
            ..AppJob::new(
                id.to_string(),
                "general".to_string(),
                format!("prompt of {id}"),
                stored(self.a.path()),
                "every 1h",
                self.start,
            )
            .expect("schedule")
        };
        assert!(self.storage.insert_app_job(&job).expect("insert"));
    }

    fn job(&self, id: &str) -> AppJob {
        let job = self.storage.app_job(id).expect("read job");
        job.expect("the job exists")
    }

    /// The runs of job `id`, oldest first.
    fn runs(&self, id: &str) -> Vec<ScheduledRun> {
        let runs = self.storage.list_scheduled_runs(JobSource::App, id, 100);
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

    /// Ticks at `hour` hours after the start and waits for the runs of `id`.
    async fn run_at(&self, process: &Process, id: &str, hour: i64) -> Vec<ScheduledRun> {
        process.engine.tick(self.start + hours(hour)).await;
        self.ended(id).await
    }
}

/// The name a folder is stored under; on Windows that is without `\\?\`.
fn stored(folder: &Path) -> String {
    let folder = dunce::canonicalize(folder).expect("canonical");
    folder.display().to_string()
}

fn started_at(runs: &[ScheduledRun]) -> Vec<DateTime<Utc>> {
    runs.iter().map(|run| run.started_at).collect()
}

fn outcomes(runs: &[ScheduledRun]) -> Vec<Option<RunOutcome>> {
    runs.iter().map(|run| run.outcome).collect()
}

fn session_of(run: &ScheduledRun) -> String {
    run.session_id.clone().expect("the run has a session")
}

const SUCCESS: Option<RunOutcome> = Some(RunOutcome::Success);
const ERROR: Option<RunOutcome> = Some(RunOutcome::Error);

// ---------------------------------------------------------------------------
// Adding a job
// ---------------------------------------------------------------------------

#[test]
fn a_job_is_added_trimmed_in_its_canonical_folder() {
    let world = World::new();
    std::fs::create_dir(world.a.path().join("sub")).expect("sub");
    let folder = world.a.path().join("sub").join("..");
    let new = NewAppJob {
        id: " report ",
        agent: " general ",
        schedule: " every 1h ",
        prompt: " do it ",
        folder: &folder,
        reset_session: false,
    };

    let job = add_app_job(&world.storage, &new, world.start).expect("add");

    assert_eq!(world.job("report"), job);
    assert_eq!(
        (
            agent_and_prompt(&job).0,
            &*job.schedule,
            agent_and_prompt(&job).1
        ),
        ("general", "every 1h", "do it")
    );
    assert_eq!(job.directory, stored(world.a.path()));
    assert!(!job.reset_session);
    assert!(job.enabled);
    assert_eq!(job.next_due, world.start + hours(1));
}

#[test]
fn a_job_that_breaks_a_rule_is_refused() {
    let world = World::new();
    world.add("taken", "every 1h");
    let good = NewAppJob {
        id: "job",
        agent: "general",
        schedule: "every 1h",
        prompt: "do it",
        folder: world.b.path(),
        reset_session: true,
    };
    let bad_id = NewAppJob { id: "a/b", ..good };
    let no_agent = NewAppJob { agent: " ", ..good };
    let no_prompt = NewAppJob {
        prompt: " ",
        ..good
    };
    let bad_schedule = NewAppJob {
        schedule: " evry 2m ",
        ..good
    };
    let taken = NewAppJob {
        id: "taken",
        ..good
    };
    for (new, text) in [
        (
            bad_id,
            "`a/b` is not a usable name: use letters, digits, - _ or . (at most 64 characters)"
                .to_string(),
        ),
        (
            no_agent,
            "An agent is required: it is what runs the prompt.".to_string(),
        ),
        (
            no_prompt,
            "A prompt is required: it is what the agent is asked to do.".to_string(),
        ),
        (bad_schedule, "`evry 2m` is not a schedule: ".to_string()),
        (
            taken,
            format!(
                "A scheduled job named `taken` already exists (in {}).",
                stored(world.a.path())
            ),
        ),
    ] {
        let error = add_app_job(&world.storage, &new, world.start).expect_err("refused");
        assert!(error.to_string().starts_with(&text), "{error}");
    }
    assert_eq!(world.storage.list_app_jobs().expect("list").len(), 1);
    assert_eq!(world.job("taken").directory, stored(world.a.path()));
}

// ---------------------------------------------------------------------------
// Each due time once
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn two_engines_start_a_due_app_job_once() {
    let mut world = World::new();
    let database = world.b.path().join("jobs.db");
    let mut open = || {
        world.storage = Arc::new(Storage::open(&database).expect("open"));
        world.process(world.a.path())
    };
    let (first, second) = (open(), open());
    world.add("report", "every 1h");

    // Several due times, because one could be started once by luck.
    let mut due = Vec::new();
    for hour in 1..=8 {
        let now = world.start + hours(hour);
        due.push(now);
        tokio::join!(first.engine.tick(now), second.engine.tick(now));
        let runs = world.ended("report").await;
        assert_eq!(started_at(&runs), due);
    }
    let runs = world.runs("report");
    assert!(runs.iter().all(|run| run.outcome == SUCCESS), "{runs:?}");
}

#[tokio::test]
async fn app_jobs_run_while_config_jobs_are_off() {
    let off = ScheduledConfig {
        enabled: false,
        ..config_with(vec![scheduled_fixture::definition("hook")])
    };
    for source in [ConfigSource::Live, ConfigSource::Fixed(off)] {
        let world = World::new();
        world.add("report", "every 1h");
        // Read live, a config without the block has the service off.
        let process = world.process_from(world.b.path(), source, Config::default());
        assert!(!process.engine.config().is_enabled());

        let runs = world.run_at(&process, "report", 1).await;

        assert_eq!(outcomes(&runs), [SUCCESS]);
        assert_eq!(runs[0].trigger, RunTrigger::Schedule);
        assert_eq!(runs[0].output_ref, runs[0].session_id);
    }
}

#[tokio::test]
async fn a_missed_time_runs_once() {
    let world = World::new();
    world.add("report", "every 1h");
    let process = world.process(world.b.path());

    // Due at 1 h, 2 h and 3 h.
    let now = world.start + hours(3) + TimeDelta::minutes(10);
    process.engine.tick(now).await;
    world.ended("report").await;
    process.engine.tick(now).await;

    assert_eq!(started_at(&world.runs("report")), [now]);
    assert_eq!(world.job("report").next_due, world.start + hours(4));
}

#[tokio::test]
async fn a_suspended_run_skips_the_next_time() {
    let world = World::with_script(Script::gated());
    world.add("report", "every 1h");
    let process = world.process(world.b.path());
    process.engine.tick(world.start + hours(1)).await;
    world.script.wait_for_requests(1).await;
    let task = process.manager.tasks_now().remove(0).id;
    process.manager.suspend_task(&task).await.expect("suspend");
    wait_until("the suspension is stored", || {
        world.runs("report")[0].suspended
    })
    .await;

    process.engine.tick(world.start + hours(2)).await;

    let runs = world.runs("report");
    assert_eq!(outcomes(&runs), [None, Some(RunOutcome::Skipped)]);
    assert_eq!(
        runs[1].detail.as_deref(),
        Some("the previous run is suspended")
    );
    assert_eq!(world.job("report").next_due, world.start + hours(3));
    process.manager.resume_task(&task).await.expect("resume");
    world.script.open_gate();
    assert_eq!(world.ended("report").await[0].outcome, SUCCESS);
}

#[tokio::test]
async fn a_manual_run_leaves_the_schedule_alone() {
    let world = World::with_script(Script::gated());
    world.add("report", "every 1h");
    set_app_job_enabled(&world.storage, "report", false, world.start).expect("pause");
    let before = world.job("report");
    let process = world.process(world.b.path());

    let started = process.engine.run_app_job("report").await.expect("run");
    assert_eq!(started.trigger, RunTrigger::Manual);
    let second = process.engine.run_app_job("report").await;
    assert!(
        matches!(second, Err(StartError::AlreadyRunning(_))),
        "{second:?}"
    );
    let unknown = process.engine.run_app_job("nope").await;
    assert!(
        matches!(unknown, Err(StartError::UnknownJob(_))),
        "{unknown:?}"
    );
    world.script.open_gate();

    assert_eq!(outcomes(&world.ended("report").await), [SUCCESS]);
    let after = world.job("report");
    assert!(after.session_id.is_some());
    assert_eq!(
        AppJob {
            session_id: None,
            ..after
        },
        before
    );
}

#[tokio::test]
async fn a_stopped_owner_is_closed_and_not_repeated() {
    let world = World::new();
    let job = world.add("report", "every 1h");
    let due = job.next_due;
    let next = due + hours(1);
    let dead = ScheduledRun {
        started_at: due,
        ..ScheduledRun::start(
            "dead-run".to_string(),
            JobSource::App,
            "report".to_string(),
            job.directory,
            RunTrigger::Schedule,
            "local".to_string(),
        )
    };
    let claimed = world.storage.claim_app_job(
        &AppJobClaim {
            run: &dead,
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

    let process = world.process(world.b.path());
    process.engine.tick(due + TimeDelta::minutes(1)).await;

    let runs = world.runs("report");
    assert_eq!(outcomes(&runs), [ERROR]);
    let detail = runs[0].detail.as_deref().unwrap_or_default();
    assert!(detail.starts_with("interrupted"), "detail: {detail}");
    process.engine.tick(next).await;
    assert_eq!(started_at(&world.ended("report").await), [due, next]);
}

#[tokio::test]
async fn a_stop_during_a_tick_starts_no_further_app_job() {
    let world = World::new();
    let due = world.add("report", "every 1h").next_due;
    let process = world.process(world.b.path());
    let asked = std::sync::atomic::AtomicUsize::new(0);

    // The stop comes after the tick has turned to the job.
    let stopped = || asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed) > 0;
    process.engine.tick_until(due, stopped).await;

    assert_eq!(world.runs("report"), []);
    assert_eq!(world.job("report").next_due, due, "it is still open");
}

#[tokio::test]
async fn history_is_pruned_to_the_cap() {
    let world = World::new();
    world.add("report", "every 1h");
    let mut config = config_with(Vec::new());
    config.run_history_cap = 3;
    let source = ConfigSource::Fixed(config);
    let process = world.process_from(world.b.path(), source, Config::default());

    for hour in 1..=5 {
        world.run_at(&process, "report", hour).await;
    }

    let kept = [3, 4, 5].map(|hour| world.start + hours(hour));
    wait_until("the history is pruned", || world.runs("report").len() == 3).await;
    assert_eq!(started_at(&world.runs("report")), kept);
}

#[tokio::test]
async fn history_is_pruned_after_a_skipped_run() {
    let world = World::with_script(Script::gated());
    world.add("report", "every 1h");
    let mut config = config_with(Vec::new());
    config.run_history_cap = 3;
    let source = ConfigSource::Fixed(config);
    let process = world.process_from(world.b.path(), source, Config::default());

    // The first run goes on all the time.
    for hour in 1..=6 {
        process.engine.tick(world.start + hours(hour)).await;
    }

    let kept = [1, 4, 5, 6].map(|hour| world.start + hours(hour));
    assert_eq!(started_at(&world.runs("report")), kept);
    world.script.open_gate();
    world.ended("report").await;
}

#[tokio::test]
async fn an_unreadable_schedule_does_not_stop_other_jobs() {
    let world = World::new();
    let typo = AppJob {
        id: "typo".to_string(),
        schedule: "evry 1h".to_string(),
        next_due: world.start,
        ..world.add("report", "every 1h")
    };
    assert!(world.storage.insert_app_job(&typo).expect("insert"));
    let process = world.process(world.b.path());

    let runs = world.run_at(&process, "report", 1).await;

    assert_eq!(outcomes(&runs), [SUCCESS]);
    assert_eq!(world.runs("typo"), []);
    assert_eq!(world.job("typo"), typo);
}

// ---------------------------------------------------------------------------
// Pausing
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_paused_job_moves_on_and_does_not_start_when_resumed() {
    let world = World::new();
    world.add("ticked", "every 1h");
    let process = world.process(world.b.path());
    let switch = |id: &str, on: bool, now| {
        let job = set_app_job_enabled(&world.storage, id, on, now).expect("switch");
        assert_eq!(job, world.job(id));
        assert_eq!(job.enabled, on);
        job
    };
    switch("ticked", false, world.start);

    // A tick moves the time on without waiting.
    let now = world.start + TimeDelta::minutes(90);
    process.engine.tick(now).await;
    assert_eq!(world.job("ticked").next_due, world.start + hours(2));

    // Without a tick, resuming does.
    world.add("unticked", "every 1h");
    switch("unticked", false, world.start);
    let resumed = switch("unticked", true, now);
    assert_eq!(resumed.next_due, world.start + hours(2));
    switch("ticked", true, now);
    process.engine.tick(now).await;

    for id in ["ticked", "unticked"] {
        assert_eq!(world.runs(id), [], "{id}");
    }
    process.engine.tick(world.start + hours(2)).await;
    for id in ["ticked", "unticked"] {
        assert_eq!(world.ended(id).await.len(), 1, "{id}");
    }
}

#[tokio::test]
async fn a_finished_one_shot_cannot_be_resumed() {
    let world = World::new();
    let due = world.start + hours(1);
    world.add("launch", &format!("at {}", due.to_rfc3339()));
    let process = world.process(world.b.path());
    assert_eq!(world.run_at(&process, "launch", 1).await.len(), 1);
    assert!(!world.job("launch").enabled);

    let now = due + hours(1);
    let refused = set_app_job_enabled(&world.storage, "launch", true, now);

    let error = refused.expect_err("refused");
    assert!(matches!(error, AppJobError::TimePassed(_)), "{error:?}");
    assert_eq!(
        error.to_string(),
        "The time of `launch` has passed. Add it again with a new time."
    );
    assert!(!world.job("launch").enabled);
    process.engine.tick(now).await;
    assert_eq!(world.runs("launch").len(), 1);
    let unknown = set_app_job_enabled(&world.storage, "nope", true, now);
    assert_eq!(
        unknown.expect_err("unknown").to_string(),
        "No scheduled job is named `nope`."
    );
}

#[tokio::test]
async fn a_waiting_one_shot_can_be_enabled_again() {
    // It is due, but a live run holds it back; it has not run yet.
    let world = World::with_script(Script::gated());
    let due = world.start + hours(1);
    world.add("launch", &format!("at {}", due.to_rfc3339()));
    let process = world.process(world.b.path());
    process.engine.run_app_job("launch").await.expect("run");
    process.engine.tick(due).await;
    assert_eq!(world.runs("launch")[1].outcome, Some(RunOutcome::Skipped));

    set_app_job_enabled(&world.storage, "launch", true, due + hours(1)).expect("it is on");

    world.script.open_gate();
    world.ended("launch").await;
    let runs = world.run_at(&process, "launch", 2).await;
    assert_eq!(
        outcomes(&runs),
        [SUCCESS, Some(RunOutcome::Skipped), SUCCESS]
    );
}

// ---------------------------------------------------------------------------
// Project, agent and backend
// ---------------------------------------------------------------------------

#[tokio::test]
// The lock keeps the cwd and global config stable for the whole run.
#[allow(clippy::await_holding_lock)]
async fn an_app_job_runs_in_its_own_project() {
    let _env = crate::global_env_lock();
    let world = World::new();
    let own = world.a.path().join(".codemason");
    std::fs::create_dir(&own).expect(".codemason");
    let config = r#"{"agent":{"reporter":{"model":"ollama/folder-model"}}}"#;
    std::fs::write(own.join("codemason.json"), config).expect("folder config");
    world.add_as("report", "every 1h", "reporter", true);
    let process = world.process(world.b.path());

    let runs = world.run_at(&process, "report", 1).await;

    assert_eq!(outcomes(&runs), [SUCCESS], "{:?}", runs[0].detail);
    assert_eq!(runs[0].directory, stored(world.a.path()));
    let models = world.script.models.lock().expect("models").clone();
    assert_eq!(models, ["folder-model"]);
    let session = world.storage.get_session(&session_of(&runs[0]));
    let session = session.expect("read").expect("session");
    assert_eq!(session.directory, stored(world.a.path()));
}

#[tokio::test]
async fn a_missing_folder_is_an_error_and_the_job_stays() {
    let world = World::new();
    let missing = world.a.path().join("missing");
    let new = NewAppJob {
        id: "report",
        agent: "general",
        schedule: "every 1h",
        prompt: "do it",
        folder: &missing,
        reset_session: true,
    };
    add_app_job(&world.storage, &new, world.start).expect("add");
    let process = world.process(world.b.path());

    let runs = world.run_at(&process, "report", 1).await;

    assert_eq!(outcomes(&runs), [ERROR]);
    assert_eq!(
        runs[0].detail,
        Some(format!("folder `{}` does not exist", missing.display()))
    );
    assert!(world.job("report").enabled);
    let projects = world.storage.list_projects().expect("projects");
    assert_eq!(projects.len(), 0, "{projects:?}");
}

#[tokio::test]
async fn an_unknown_agent_is_an_error() {
    let world = World::new();
    world.add_as("report", "every 1h", "no-such-agent", true);
    let process = world.process(world.b.path());

    let runs = world.run_at(&process, "report", 1).await;

    assert_eq!(outcomes(&runs), [ERROR]);
    let detail = runs[0].detail.as_deref().unwrap_or_default();
    assert!(detail.contains("`no-such-agent`"), "{detail}");
    assert_eq!(world.script.requests(), [] as [String; 0]);
}

/// The config of a process that has the container entry `box`.
const BOX: &str = r#"{ "backends": [ { "id": "box", "kind": "docker" } ] }"#;

#[tokio::test]
async fn a_job_follows_its_projects_backend() {
    let world = World::new();
    world.add("report", "every 1h");
    let process = world.process_with(world.b.path(), BOX);
    let first = world.run_at(&process, "report", 1).await.remove(0);
    let session = session_of(&first);
    assert_eq!(first.backend, "local");
    let backend = || world.storage.session_backend(&session).expect("read");
    assert_eq!(backend(), None);
    let row = world.storage.get_session(&session).expect("read");
    let project = row.expect("session").project_id;

    for (setting, label, hour) in [(Some("box"), "box", 2), (None, "local", 3)] {
        let set = world.storage.set_project_backend(&project, setting);
        set.expect("set the backend of the project");
        let runs = world.run_at(&process, "report", hour).await;
        let run = runs.last().expect("run");
        assert_eq!(run.backend, label);
        assert_eq!(backend().as_deref(), setting);
    }
}

#[tokio::test]
async fn a_backend_chosen_after_the_start_of_a_run_counts() {
    let world = World::new();
    world.add("report", "every 1h");
    let project = world.storage.project_for_directory(&stored(world.a.path()));
    let project = project.expect("project").id;
    let process = world.process_with(world.b.path(), BOX);
    execute(
        &world,
        "CREATE TRIGGER chosen AFTER INSERT ON scheduled_runs \
         BEGIN UPDATE projects SET execution_backend = 'box'; END",
    );

    // The first run opens the session, the second one uses it again.
    for hour in 1..=2 {
        let reset = world.storage.set_project_backend(&project, None);
        reset.expect("back to the general setting");
        let runs = world.run_at(&process, "report", hour).await;
        let session = session_of(runs.last().expect("run"));
        let backend = world.storage.session_backend(&session).expect("read");
        assert_eq!(backend.as_deref(), Some("box"), "run {hour}");
    }
}

#[tokio::test]
async fn a_run_that_does_not_start_relists_no_project() {
    let world = World::new();
    let due = world.add("report", "every 1h").next_due;
    let project = world.storage.project_for_directory(&stored(world.a.path()));
    let project = project.expect("project").id;
    world.storage.archive_project(&project).expect("archive");
    let live = ScheduledRun::start(
        "live".to_string(),
        JobSource::App,
        "report".to_string(),
        stored(world.a.path()),
        RunTrigger::Manual,
        "local".to_string(),
    );
    let now_ms = Utc::now().timestamp_millis();
    let other = RunOwner {
        token: "second-owner",
        now_ms,
        stale_before_ms: now_ms,
    };
    let started = world.storage.start_scheduled_run(&live, other);
    assert!(started.expect("start"));
    let process = world.process(world.b.path());

    let refused = process.engine.run_app_job("report").await;
    process.engine.tick(due).await;

    assert!(
        matches!(refused, Err(StartError::AlreadyRunning(_))),
        "{refused:?}"
    );
    let runs = world.runs("report");
    assert_eq!(runs.len(), 2);
    assert!(
        runs.iter()
            .any(|run| run.outcome == Some(RunOutcome::Skipped))
    );
    let row = world.storage.get_project(&project).expect("read");
    assert!(row.expect("project").archived_at.is_some());
}

#[tokio::test]
async fn a_job_in_a_session_worktree_follows_the_project_that_owns_it() {
    // The checkout has no project record of its own. Read as "no setting",
    // that would take the run out of the project's sandbox.
    let world = World::new();
    std::fs::write(world.a.path().join(".git"), "gitdir: elsewhere").expect(".git");
    let project = world.storage.ensure_project("/work/app").expect("project");
    let set = world.storage.set_project_backend(&project.id, Some("box"));
    set.expect("set the backend of the project");
    // The form `create_session_worktree` records: on Windows it has the
    // `\\?\` prefix, unlike the folder of a job.
    let worktree = world.a.path().canonicalize().expect("canonical");
    let checkout = SessionCheckout {
        worktree: Some(worktree.display().to_string()),
        ..SessionCheckout::default()
    };
    world
        .storage
        .create_session_in_project("owner", &project.id, "/work/app", &checkout)
        .expect("session");
    world.add("report", "every 1h");
    let process = world.process_with(world.b.path(), BOX);

    let runs = world.run_at(&process, "report", 1).await;

    assert_eq!(runs[0].backend, "box");
    let backend = world.storage.session_backend(&session_of(&runs[0]));
    assert_eq!(backend.expect("read").as_deref(), Some("box"));
}

// ---------------------------------------------------------------------------
// The session
// ---------------------------------------------------------------------------

#[tokio::test]
async fn every_run_uses_the_same_session() {
    let world = World::new();
    world.add("report", "every 1h");
    let process = world.process(world.b.path());

    world.run_at(&process, "report", 1).await;
    let runs = world.run_at(&process, "report", 2).await;

    assert_eq!(outcomes(&runs), [SUCCESS, SUCCESS]);
    let session = session_of(&runs[0]);
    assert_eq!(session_of(&runs[1]), session);
    assert_eq!(
        world.job("report").session_id.as_deref(),
        Some(session.as_str())
    );
    let kind = world.storage.session_kind(&session).expect("kind");
    assert_eq!(kind, Some(SessionKind::Scheduled));
    let listed = world.storage.list_sessions_grouped().expect("list");
    let listed: Vec<_> = listed.iter().flat_map(|group| &group.sessions).collect();
    assert_eq!(listed.len(), 1);
    assert_eq!((&*listed[0].id, &*listed[0].title), (&*session, "report"));
}

#[tokio::test]
async fn a_restarting_job_starts_empty() {
    let world = World::new();
    world.add("report", "every 1h");
    let process = world.process(world.b.path());
    let first = world.run_at(&process, "report", 1).await;
    let session = session_of(&first[0]);
    world
        .storage
        .set_session_unread(&session, true)
        .expect("unread");
    // The prompt of both runs is the same; this tells the first one apart.
    execute(&world, "UPDATE scheduled_jobs SET prompt = 'second prompt'");
    let mut events = process.processor.event_bus.subscribe();

    let runs = world.run_at(&process, "report", 2).await;

    assert_eq!(outcomes(&runs), [SUCCESS, SUCCESS]);
    let requests = world.script.requests();
    assert!(requests[0].contains("prompt of report"));
    assert!(requests[1].contains("second prompt"));
    assert!(!requests[1].contains("prompt of report"), "{}", requests[1]);
    assert!(
        !requests[1].contains("scheduled work done"),
        "{}",
        requests[1]
    );
    let unread = world.storage.unread_session_ids().expect("unread");
    assert!(!unread.contains(&session));
    let mut of_the_run = Vec::new();
    while let Ok(event) = events.try_recv() {
        let starts = matches!(&event, Event::SubagentStart { child_session_id, .. }
            if *child_session_id == session);
        if starts || event.session_id() == Some(session.as_str()) {
            of_the_run.push(event);
        }
    }
    assert!(of_the_run.len() > 1, "{of_the_run:?}");
    assert!(
        matches!(of_the_run[0], Event::SessionHistoryReset { .. }),
        "{of_the_run:?}"
    );
}

#[tokio::test]
async fn a_continuing_job_keeps_its_history() {
    let world = World::new();
    world.add_as("report", "every 1h", "general", false);
    let process = world.process(world.b.path());

    world.run_at(&process, "report", 1).await;
    let runs = world.run_at(&process, "report", 2).await;

    assert_eq!(outcomes(&runs), [SUCCESS, SUCCESS]);
    let requests = world.script.requests();
    assert!(
        requests[1].contains("scheduled work done"),
        "{}",
        requests[1]
    );
}

#[tokio::test]
async fn a_failed_reset_starts_no_agent() {
    let world = World::new();
    world.add("report", "every 1h");
    let process = world.process(world.b.path());
    world.run_at(&process, "report", 1).await;
    execute(
        &world,
        "CREATE TRIGGER keep_messages BEFORE DELETE ON messages \
         BEGIN SELECT RAISE(ABORT, 'messages are kept'); END",
    );

    let runs = world.run_at(&process, "report", 2).await;

    assert_eq!(outcomes(&runs), [SUCCESS, ERROR]);
    let detail = runs[1].detail.as_deref().unwrap_or_default();
    assert!(detail.contains("messages are kept"), "{detail}");
    assert_eq!(world.script.requests().len(), 1);
    // The session is free again.
    let session = session_of(&runs[1]);
    drop(process.manager.reserve_session(&session).expect("free"));
}

#[tokio::test]
async fn a_busy_session_is_not_reset() {
    let world = World::new();
    world.add("report", "every 1h");
    let process = world.process(world.b.path());
    let first = world.run_at(&process, "report", 1).await;
    let session = session_of(&first[0]);
    let before = world.storage.get_messages(&session).expect("read").len();
    assert!(before > 0);
    let _busy = process.manager.reserve_session(&session).expect("reserve");

    let runs = world.run_at(&process, "report", 2).await;

    assert_eq!(outcomes(&runs), [SUCCESS, ERROR]);
    let detail = runs[1].detail.as_deref().unwrap_or_default();
    assert!(detail.contains("already going"), "{detail}");
    let after = world.storage.get_messages(&session).expect("read").len();
    assert_eq!(after, before);
    assert_eq!(world.script.requests().len(), 1);
}

/// Runs `sql` on the database of `world`.
fn execute(world: &World, sql: &str) {
    let conn = world.storage.conn_lock_for_test().expect("connection");
    conn.execute_batch(sql).expect("execute");
}

/// Lets another engine take over every run right after `change` to its row.
fn take_over_after(world: &World, change: &str) {
    let sql = format!(
        "CREATE TRIGGER taken_over AFTER {change} ON scheduled_runs BEGIN \
         UPDATE scheduled_runs SET owner = 'second-owner', ended_at = started_at, \
         outcome = 'error' WHERE id = NEW.id; END"
    );
    execute(world, &sql);
}

#[tokio::test]
async fn a_run_lost_before_the_reset_leaves_the_messages() {
    let world = World::new();
    world.add("report", "every 1h");
    let process = world.process(world.b.path());
    let first = world.run_at(&process, "report", 1).await;
    let session = session_of(&first[0]);
    let before = world.storage.get_messages(&session).expect("read").len();
    assert!(before > 0);

    take_over_after(&world, "UPDATE OF session_id");
    let runs = world.run_at(&process, "report", 2).await;
    // Time to do what must not be done.
    tokio::time::sleep(Duration::from_millis(200)).await;

    assert_eq!(runs[1].session_id, Some(session.clone()));
    let after = world.storage.get_messages(&session).expect("read").len();
    assert_eq!(after, before);
    assert_eq!(world.script.requests().len(), 1);
}

#[tokio::test]
async fn a_run_lost_before_it_has_a_session_leaves_none() {
    let world = World::new();
    world.add("report", "every 1h");
    let process = world.process(world.b.path());
    let mut events = process.processor.event_bus.subscribe();

    take_over_after(&world, "INSERT");
    process.engine.tick(world.start + hours(1)).await;
    let created = tokio::time::timeout(Duration::from_secs(10), events.recv()).await;
    let created = created.expect("a session is created").expect("event");
    assert!(
        matches!(created, Event::SessionCreated { .. }),
        "{created:?}"
    );
    wait_until("it is deleted again", || {
        let ids = world.storage.scheduled_session_ids();
        ids.expect("list").is_empty()
    })
    .await;

    assert_eq!(world.job("report").session_id, None);
    assert_eq!(world.script.requests(), [] as [String; 0]);
}

#[tokio::test]
async fn a_deleted_or_archived_session_is_replaced() {
    let world = World::new();
    world.add("report", "every 1h");
    let process = world.process(world.b.path());
    let sessions = &process.processor.session_manager;
    let mut used = Vec::new();
    for hour in 1..=3 {
        let runs = world.run_at(&process, "report", hour).await;
        let run = runs.last().expect("run");
        assert_eq!(run.outcome, SUCCESS, "{:?}", run.detail);
        let session = session_of(run);
        assert!(!used.contains(&session), "a new session");
        assert_eq!(world.job("report").session_id.as_ref(), Some(&session));
        if hour == 1 {
            sessions.delete_session(&session).expect("delete");
        } else {
            world.storage.archive_session(&session).expect("archive");
        }
        used.push(session);
    }
}

#[tokio::test]
async fn a_job_deleted_during_its_run_stays_deleted() {
    let world = World::with_script(Script::gated());
    world.add("report", "every 1h");
    let process = world.process(world.b.path());
    process.engine.tick(world.start + hours(1)).await;
    world.script.wait_for_requests(1).await;

    assert!(world.storage.delete_app_job("report").expect("delete"));
    world.script.open_gate();

    assert_eq!(outcomes(&world.ended("report").await), [SUCCESS]);
    assert_eq!(world.storage.app_job("report").expect("read"), None);
}

// ---------------------------------------------------------------------------
// Loop state, and a lost run
// ---------------------------------------------------------------------------

const NOTES: &str = "<loop-state>seen 41 items</loop-state> <inbox>one is new</inbox>";

#[tokio::test]
async fn a_stateful_job_carries_its_notes() {
    let world = World::with_script(Script {
        reply: NOTES.to_string(),
        ..Script::replying()
    });
    world.add_stateful("watch");
    let process = world.process(world.b.path());

    world.run_at(&process, "watch", 1).await;
    let runs = world.run_at(&process, "watch", 2).await;

    assert_eq!(outcomes(&runs), [SUCCESS, SUCCESS]);
    // The session is restarted, so the notes can only come from the file.
    let requests = world.script.requests();
    assert!(!requests[0].contains("seen 41 items"));
    assert!(requests[1].contains("seen 41 items"), "{}", requests[1]);
    assert!(requests[1].contains("prompt of watch"), "{}", requests[1]);
    let state = world.a.path().join("loop-state").join("watch.txt");
    let state = std::fs::read_to_string(state).expect("loop state");
    assert_eq!(state, "seen 41 items");
    let inbox = read_inbox(world.a.path()).expect("inbox");
    assert_eq!(inbox.len(), 2);
    assert_eq!(inbox[0].source_event_id, "watch");
    assert_eq!(inbox[0].content, "one is new");
    let elsewhere = std::fs::read_dir(world.b.path()).expect("read folder");
    assert_eq!(elsewhere.count(), 0, "nothing in the launch folder");
}

#[tokio::test]
async fn unusable_loop_state_does_not_stop_a_run() {
    let world = World::with_script(Script {
        reply: NOTES.to_string(),
        ..Script::replying()
    });
    world.add_stateful("watch");
    // A folder can be neither read nor written as the state file.
    let state = world.a.path().join("loop-state").join("watch.txt");
    std::fs::create_dir_all(&state).expect("blocker");
    let process = world.process(world.b.path());

    let runs = world.run_at(&process, "watch", 1).await;

    assert_eq!(outcomes(&runs), [SUCCESS]);
    assert_eq!(read_inbox(world.a.path()).expect("inbox").len(), 1);
}

#[tokio::test]
async fn a_run_that_was_taken_over_saves_nothing() {
    // An agent with a step to go notices the cancel. One that is on its last
    // step still ends with a full reply, which must not be used either.
    for (script, status) in [
        (Script::gated_two_steps(), TaskStatus::Cancelled),
        (Script::gated(), TaskStatus::Completed),
    ] {
        let world = World::with_script(Script {
            reply: NOTES.to_string(),
            ..script
        });
        world.add_stateful("watch");
        let process = world.process(world.b.path());
        process.engine.tick(world.start + hours(1)).await;
        world.script.wait_for_requests(1).await;
        let task = process.manager.tasks_now().remove(0);

        let now_ms = Utc::now().timestamp_millis();
        let taken = world.storage.interrupt_stale_scheduled_runs(RunOwner {
            token: "second-owner",
            now_ms,
            stale_before_ms: now_ms + 60_000,
        });
        assert_eq!(taken.expect("interrupt"), 1);
        let after_takeover = world.runs("watch");
        let cancel = process.manager.cancel_flag_for_task(&task.id);
        let cancel = cancel.expect("flag");
        wait_until("the agent is cancelled", || {
            cancel.load(std::sync::atomic::Ordering::Relaxed)
        })
        .await;
        world.script.open_gate();
        wait_until("the task is taken away", || {
            process.manager.tasks_now().is_empty()
        })
        .await;
        // Time to save what must not be saved.
        tokio::time::sleep(Duration::from_millis(200)).await;

        let ended = process.manager.recently_finished();
        assert_eq!(ended.len(), 1);
        assert_eq!(ended[0].status, status);
        assert_eq!(world.runs("watch"), after_takeover);
        assert!(!world.a.path().join("loop-state").exists());
        assert!(read_inbox(world.a.path()).expect("inbox").is_empty());
    }
}

/// The agent and prompt of the stored agent job `job`.
fn agent_and_prompt(job: &codemason_types::AppJob) -> (&str, &str) {
    match &job.work {
        codemason_types::JobWork::Agent { agent, prompt } => (agent, prompt),
        codemason_types::JobWork::Workflow(_) => panic!("a workflow job"),
    }
}

#[tokio::test]
async fn a_workflow_job_is_added_by_the_rules_of_every_job() {
    let world = World::new();
    let add = |id: &str, workflow: &str, schedule: &str| {
        let new = NewAppWorkflow {
            id,
            schedule,
            folder: world.a.path(),
            workflow: JobWorkflow {
                name: workflow.to_string(),
                inputs: [("issue".to_string(), " 7 ".to_string())].into(),
            },
        };
        add_app_workflow(&world.storage, &new, world.start)
    };
    let refused = |id: &str, workflow: &str, schedule: &str| {
        let refused = add(id, workflow, schedule).expect_err("refused");
        assert_eq!(world.storage.list_app_jobs().expect("jobs"), []);
        refused
    };
    let no_workflow = refused("tides", " \t", "every 1h");
    assert!(
        matches!(no_workflow, AppJobError::NoWorkflow),
        "{no_workflow:?}"
    );
    let bad_id = refused("a b", "flow", "every 1h");
    assert!(
        matches!(&bad_id, AppJobError::BadId(id) if id == "a b"),
        "{bad_id:?}"
    );
    let bad_schedule = refused("tides", "flow", " sometimes ");
    assert!(
        matches!(&bad_schedule, AppJobError::BadSchedule { text, .. } if text == "sometimes"),
        "{bad_schedule:?}"
    );

    let job = add(" tides ", " flow ", " every 1h ").expect("add the job");
    assert_eq!((&*job.id, &*job.schedule), ("tides", "every 1h"));
    let JobWork::Workflow(workflow) = &job.work else {
        panic!("{job:?}");
    };
    assert_eq!(workflow.name, "flow");
    assert_eq!(workflow.inputs["issue"], " 7 ", "a value is kept as given");
    assert_eq!(world.storage.list_app_jobs().expect("jobs"), [job]);

    let taken = add("tides", "other", "every 1h").expect_err("taken");
    assert!(
        matches!(&taken, AppJobError::Taken { id, .. } if id == "tides"),
        "{taken:?}"
    );
    assert_eq!(world.storage.list_app_jobs().expect("jobs").len(), 1);
}
