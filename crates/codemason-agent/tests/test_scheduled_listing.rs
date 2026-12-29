//! The jobs of both sources in one list, found, started and looked up by name
//! (`codemason_agent::scheduled`).

#![allow(unsafe_code)]

#[path = "support/scheduled_fixture.rs"]
mod scheduled_fixture;

use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, FixedOffset, TimeDelta, Utc};
use codemason_agent::scheduled::handler::{HandlerRun, JobHandler, RESEARCH_AGENT};
use codemason_agent::scheduled::{
    ConfigSource, Job, ListedJob, NameError, NewAppJob, NewAppWorkflow, StartError, WebhookSecret,
    add_app_job, add_app_workflow, find_job, run_state, set_app_job_enabled,
};
use codemason_agent::storage::Storage;
use codemason_config::{Config, ConfigJob, DispatchTarget, JobTrigger, ScheduledConfig};
use codemason_storage::RunOwner;
use codemason_types::{JobSource, JobWorkflow, RunOutcome, RunStanding, RunTrigger, ScheduledRun};

use scheduled_fixture::{Process, Script, config_with, definition, process, wait_until};

/// The variable the webhook job of the tests names.
const SECRET_ENV: &str = "CODEMASON_TEST_LISTING_SECRET";

/// A database, and two folders: the app jobs belong to `a`, the processes are
/// launched in `b`.
struct World {
    storage: Arc<Storage>,
    script: Script,
    a: tempfile::TempDir,
    b: tempfile::TempDir,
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
        }
    }

    fn process(&self, jobs: Vec<ConfigJob>) -> Process {
        self.process_with(config_with(jobs))
    }

    fn process_with(&self, config: ScheduledConfig) -> Process {
        process(
            Arc::clone(&self.storage),
            ConfigSource::Fixed(config),
            self.b.path(),
            Some(&self.script),
            Config::default(),
        )
    }

    fn add(&self, id: &str, schedule: &str) {
        self.add_as(id, schedule, "general");
    }

    fn add_as(&self, id: &str, schedule: &str, agent: &str) {
        let new = NewAppJob {
            id,
            agent,
            schedule,
            prompt: "do it",
            folder: self.a.path(),
            reset_session: true,
        };
        add_app_job(&self.storage, &new, Utc::now()).expect("add the job");
    }

    fn add_workflow(&self, id: &str, schedule: &str) {
        let new = NewAppWorkflow {
            id,
            schedule,
            folder: self.a.path(),
            workflow: JobWorkflow {
                name: "nightly".to_string(),
                inputs: std::collections::BTreeMap::new(),
            },
        };
        add_app_workflow(&self.storage, &new, Utc::now()).expect("add the job");
    }

    fn pause(&self, id: &str) {
        set_app_job_enabled(&self.storage, id, false, Utc::now()).expect("pause");
    }

    fn list(&self, process: &Process) -> Vec<ListedJob> {
        process.engine.read_jobs(&self.storage).expect("list")
    }

    /// Records a run that started `seconds` ago and is still going, owned by a
    /// process that is alive.
    fn record(&self, id: &str, source: JobSource, job: &str, folder: &Path, seconds: i64) {
        let trigger = RunTrigger::Manual;
        let folder = folder.display().to_string();
        let mut run = ScheduledRun::start(
            id.into(),
            source,
            job.into(),
            folder,
            trigger,
            "local".into(),
        );
        run.started_at = Utc::now() - TimeDelta::seconds(seconds);
        let started = self.storage.start_scheduled_run(&run, other_owner());
        assert!(started.expect("record a run"));
    }

    fn finish(&self, id: &str) {
        let outcome = RunOutcome::Success;
        let ended = self
            .storage
            .finish_scheduled_run(id, OTHER, outcome, None, None);
        assert!(ended.expect("end a run"));
    }

    async fn ended(&self, id: &str) -> ScheduledRun {
        let read = || self.storage.get_scheduled_run(id).expect("read run");
        wait_until("the run ends", || {
            read().is_some_and(|run| run.is_terminal())
        })
        .await;
        read().expect("the run exists")
    }
}

const OTHER: &str = "another-process";

/// A process that stays alive for the next hour.
fn other_owner() -> RunOwner<'static> {
    let now_ms = Utc::now().timestamp_millis();
    RunOwner {
        token: OTHER,
        now_ms: now_ms + 3_600_000,
        stale_before_ms: now_ms,
    }
}

/// The name a folder is stored under; on Windows that is without `\\?\`.
fn stored(folder: &Path) -> String {
    let folder = dunce::canonicalize(folder).expect("canonical");
    folder.display().to_string()
}

fn scheduled(id: &str, schedule: &str) -> ConfigJob {
    ConfigJob {
        trigger: JobTrigger::Schedule {
            schedule: schedule.to_string(),
        },
        ..definition(id)
    }
}

fn hour_east() -> FixedOffset {
    FixedOffset::east_opt(3_600).expect("a valid offset")
}

fn keys(jobs: &[ListedJob]) -> Vec<String> {
    jobs.iter().map(ListedJob::key).collect()
}

fn run_ids(runs: &[ScheduledRun]) -> Vec<&str> {
    runs.iter().map(|run| run.id.as_str()).collect()
}

fn job<'a>(jobs: &'a [ListedJob], name: &str) -> &'a ListedJob {
    find_job(jobs, name).expect("the job is listed")
}

// ---------------------------------------------------------------------------
// The list
// ---------------------------------------------------------------------------

#[tokio::test]
async fn both_sources_are_listed_with_their_folder() {
    let world = World::new();
    world.add("later", "every 2h");
    world.add("tides", "every 1h");
    let process = world.process(vec![scheduled("nightly", "every 1d"), definition("hook")]);

    let jobs = process.engine.jobs().await.expect("jobs");

    // The next due first, then the config's own order.
    assert_eq!(
        keys(&jobs),
        ["app:tides", "app:later", "config:nightly", "config:hook"]
    );
    let (app, config) = (&jobs[0], &jobs[2]);
    assert_eq!((app.source(), app.id()), (JobSource::App, "tides"));
    assert_eq!(app.directory, stored(world.a.path()));
    let due = world.storage.app_job("tides").expect("read").expect("job");
    assert_eq!(app.upcoming(), Some(due.next_due));
    assert_eq!(
        (config.source(), config.id()),
        (JobSource::Config, "nightly")
    );
    assert_eq!(config.directory, stored(world.b.path()));
    assert_eq!(config.upcoming(), None, "no engine has made its timer yet");
    process.engine.tick(Utc::now()).await;
    assert!(job(&world.list(&process), "nightly").upcoming().is_some());
}

#[tokio::test]
async fn schedules_are_shown_in_words() {
    let world = World::new();
    world.add("once", "at 2035-01-02T08:00:00Z");
    let process = world.process(vec![
        scheduled("dated", "from 2035-01-02T08:00:00Z every 60m"),
        scheduled("clock", "at 5pm"),
        scheduled("daily", "from 5pm every 1d"),
        scheduled("broken", "now and then"),
    ]);
    let shown = |id: &str| job(&world.list(&process), id).starts_on(hour_east());

    assert_eq!(shown("once"), "at 2035-01-02T09:00:00+01:00");
    assert_eq!(shown("dated"), "every 1h from 2035-01-02T09:00:00+01:00");
    assert_eq!(shown("broken"), "now and then");
    // A clock time is shown as typed, also once its timer has a time: that is
    // the next run, which moves, and the lists show it apart.
    assert_eq!(shown("clock"), "at 5pm");
    let due: DateTime<Utc> = "2035-03-04T16:00:00Z".parse().expect("a time");
    let set = world
        .storage
        .set_scheduled_timer("clock", "", "at 5pm", due);
    set.expect("set the timer");
    assert_eq!(shown("clock"), "at 5pm");
    let folder = job(&world.list(&process), "daily").directory.clone();
    let set = world
        .storage
        .set_scheduled_timer("daily", &folder, "from 5pm every 1d", due);
    set.expect("set the timer");
    let daily = job(&world.list(&process), "daily").clone();
    assert_eq!(daily.next_due, Some(due));
    assert_eq!(daily.starts_on(hour_east()), "from 5pm every 1d");
}

#[tokio::test]
async fn a_repeated_id_is_warned_about() {
    let world = World::new();
    let first = scheduled("hook", "every 1h");
    let process = world.process(vec![first, scheduled("HOOK", "every 2h")]);
    let jobs = world.list(&process);
    assert_eq!(jobs[0].warnings(), [""; 0]);
    let warning = "an earlier job has the same id: only that one runs";
    assert_eq!(jobs[1].warnings(), [warning]);
}

/// Sets a variable of the environment, and puts the old value back at the end.
struct EnvVar(&'static str, Option<std::ffi::OsString>);

impl EnvVar {
    /// The caller holds the lock of the environment for as long as this lives.
    fn set(name: &'static str, value: &Path) -> Self {
        let old = std::env::var_os(name);
        // SAFETY: the caller holds the lock.
        unsafe { std::env::set_var(name, value) };
        Self(name, old)
    }

    /// As [`Self::set`], for a variable that is to be unset.
    fn unset(name: &'static str) -> Self {
        let old = std::env::var_os(name);
        // SAFETY: the caller holds the lock.
        unsafe { std::env::remove_var(name) };
        Self(name, old)
    }
}

/// Makes a folder the current one, and goes back at the end.
struct Cwd(std::path::PathBuf);

impl Cwd {
    /// The caller holds the lock of the environment for as long as this lives.
    fn set(folder: &Path) -> Self {
        let old = std::env::current_dir().expect("current folder");
        std::env::set_current_dir(folder).expect("folder");
        Self(old)
    }
}

impl Drop for Cwd {
    fn drop(&mut self) {
        // env-isolation: the test that made this holds the lock.
        let back = std::env::set_current_dir(&self.0);
        back.expect("folder");
    }
}

/// A config with one webhook job named `id`.
fn one_job_config(id: &str) -> String {
    format!(
        r#"{{ "scheduled": {{ "jobs": [
            {{ "id": "{id}", "prompt": "x", "trigger": {{ "kind": "webhook" }} }}
        ] }} }}"#
    )
}

/// Writes text of `good`'s length to `file`, which then keeps that length and
/// the time it has now.
fn stamped_file<'a>(file: &'a Path, good: &'a str) -> impl Fn(&str) + 'a {
    std::fs::write(file, "{".repeat(good.len())).expect("config");
    let written = std::fs::metadata(file).and_then(|meta| meta.modified());
    let written = written.expect("time of the config");
    move |text: &str| {
        assert_eq!(text.len(), good.len(), "the length stays");
        std::fs::write(file, text).expect("config");
        let opened = std::fs::File::options().write(true).open(file);
        let kept = opened.and_then(|opened| opened.set_modified(written));
        kept.expect("time of the config");
    }
}

impl Drop for EnvVar {
    fn drop(&mut self) {
        // SAFETY: the test that made this holds the lock.
        match self.1.take() {
            Some(old) => unsafe { std::env::set_var(self.0, old) },
            None => unsafe { std::env::remove_var(self.0) },
        }
    }
}

/// The cache of the config does not work while a variable names a file.
#[test]
fn a_config_named_by_a_variable_is_read_once_until_it_changes() {
    let _env = crate::global_env_lock();
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    let world = World::new();
    // A user config, so that none is made in the folder of the tests.
    let user = world.a.path().join("codemason");
    std::fs::create_dir(&user).expect("config folder");
    std::fs::write(user.join("codemason.json"), "{}").expect("config");
    let _user = EnvVar::set("XDG_CONFIG_HOME", world.a.path());
    // An app job whose folder has no config of its own, so this one counts.
    world.add("tides", "every 1h");
    let file = world.b.path().join("named.json");
    std::fs::write(&file, "{ broken").expect("config");
    let _named = EnvVar::set("CODEMASON_CONFIG", &file);
    let process = process(
        Arc::clone(&world.storage),
        ConfigSource::Live,
        world.b.path(),
        None,
        Config::default(),
    );
    // The fixture pins its config there.
    process.processor.invalidate_config_cache();
    let (log, _logging) = Log::start();
    let loads = || log.count("config load failed");
    // What the dialog reads each second while a history is open.
    let beat = || {
        let jobs = world.list(&process);
        let place = process.engine.config_file();
        let runs = process
            .engine
            .read_runs(&world.storage, Some("config:hook"), 10);
        runs.expect("runs");
        (keys(&jobs), place)
    };

    assert_eq!(beat().0, ["app:tides"]);
    assert_eq!(beat().0, ["app:tides"]);
    assert_eq!(loads(), 1);

    let jobs = r#"{ "scheduled": { "jobs": [
        { "id": "hook", "prompt": "x", "trigger": { "kind": "webhook" } }
    ] } }"#;
    std::fs::write(&file, jobs).expect("config");
    let both = vec!["app:tides".to_string(), "config:hook".to_string()];
    // As the config names it: Windows takes the `..` out of the path.
    let place = std::path::absolute(&file).expect("absolute");
    let read = (both, Some(place));
    assert_eq!(beat(), read, "an edit shows at once");

    std::fs::write(&file, "{ broken again").expect("config");
    beat();
    beat();
    assert_eq!(loads(), 2);
}

/// A `chmod` or an error that passes changes neither the time nor the length of
/// a file.
#[test]
fn a_failed_load_of_the_named_config_is_tried_again_after_a_while() {
    let _env = crate::global_env_lock();
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    let world = World::new();
    // A user config, so that none is made in the folder of the tests.
    let user = world.a.path().join("codemason");
    std::fs::create_dir(&user).expect("config folder");
    std::fs::write(user.join("codemason.json"), "{}").expect("config");
    let _user = EnvVar::set("XDG_CONFIG_HOME", world.a.path());

    let file = world.b.path().join("named.json");
    let good = one_job_config("hook");
    let rewrite = stamped_file(&file, &good);
    let _named = EnvVar::set("CODEMASON_CONFIG", &file);
    let process = process(
        Arc::clone(&world.storage),
        ConfigSource::Live,
        world.b.path(),
        None,
        Config::default(),
    );
    // The fixture pins its config there.
    process.processor.invalidate_config_cache();
    let listed = || keys(&world.list(&process));

    assert!(listed().is_empty(), "the load fails");
    rewrite(&good);
    runtime.block_on(wait_until("the config is read again", || {
        listed() == ["config:hook"]
    }));

    // A load that worked is not made again while the file looks the same.
    rewrite(&one_job_config("more"));
    let since = std::time::Instant::now();
    // Twice the time that the engine of the fixture keeps a folder's backend.
    let longer = std::time::Duration::from_secs(6);
    runtime.block_on(wait_until("the time to try again is over twice", || {
        assert_eq!(listed(), ["config:hook"]);
        since.elapsed() > longer
    }));
}

/// The cache of the configs keeps a failed load while the times of the files
/// stay.
#[test]
fn a_failed_load_of_the_cached_config_is_tried_again_after_a_while() {
    let _env = crate::global_env_lock();
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    let world = World::new();
    let _unnamed = EnvVar::unset("CODEMASON_CONFIG");
    let _no_content = EnvVar::unset("CODEMASON_CONFIG_CONTENT");
    let _home = EnvVar::set("HOME", world.a.path());
    let _user = EnvVar::set("XDG_CONFIG_HOME", world.a.path());
    let _cwd = Cwd::set(world.b.path());
    let user = world.a.path().join("codemason");
    std::fs::create_dir(&user).expect("config folder");
    let file = user.join("codemason.json");
    let good = one_job_config("hook");
    let rewrite = stamped_file(&file, &good);
    let process = process(
        Arc::clone(&world.storage),
        ConfigSource::Live,
        world.b.path(),
        None,
        Config::default(),
    );
    // The fixture pins its config there.
    process.processor.invalidate_config_cache();
    let (log, _logging) = Log::start();
    let loads = || log.count("config load failed");
    let listed = || keys(&world.list(&process));

    assert!(listed().is_empty(), "the load fails");
    rewrite(&good);
    assert!(listed().is_empty(), "the fallback is kept for a while");
    assert_eq!(loads(), 1);
    runtime.block_on(wait_until("the config is read again", || {
        listed() == ["config:hook"]
    }));

    // A load that worked is not made again while the file looks the same.
    rewrite(&one_job_config("more"));
    let since = std::time::Instant::now();
    // Twice the time that the engine of the fixture keeps a folder's backend.
    let longer = std::time::Duration::from_secs(6);
    runtime.block_on(wait_until("the time to try again is over twice", || {
        assert_eq!(listed(), ["config:hook"]);
        since.elapsed() > longer
    }));
}

#[tokio::test]
async fn a_running_job_is_shown_as_a_start_by_hand_sees_it() {
    let world = World::new();
    world.add("tides", "every 1h");
    let process = world.process(vec![definition("hook")]);
    // Another folder than that of either job.
    let elsewhere = world.a.path().join("elsewhere");
    world.record("app", JobSource::App, "tides", &elsewhere, 1);
    world.record("config", JobSource::Config, "hook", &elsewhere, 1);

    let jobs = world.list(&process);
    assert!(
        job(&jobs, "tides").running,
        "an app job runs in one session"
    );
    assert!(!job(&jobs, "hook").running, "a config job runs per folder");

    let now_ms = other_owner().now_ms;
    let suspended = world
        .storage
        .heartbeat_scheduled_run("app", OTHER, now_ms, true);
    assert!(suspended.expect("suspend"));
    assert!(job(&world.list(&process), "tides").running);
    let refused = process.engine.run_by_name("tides", world.b.path()).await;
    assert!(
        matches!(refused, Err(StartError::AlreadyRunning(_))),
        "{refused:?}"
    );

    world.finish("app");
    assert!(!job(&world.list(&process), "tides").running);
}

/// Restores [`SECRET_ENV`], also when the test fails.
struct NoSecret;

impl Drop for NoSecret {
    fn drop(&mut self) {
        // SAFETY: the test that made this holds the lock of the environment.
        unsafe { std::env::remove_var(SECRET_ENV) };
    }
}

#[test]
fn a_webhook_job_shows_its_address_and_a_missing_secret() {
    let _env = crate::global_env_lock();
    let _unset = NoSecret;
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    let world = World::new();
    let named = ConfigJob {
        webhook_secret_env: Some(SECRET_ENV.to_string()),
        ..definition("hook")
    };
    let process = world.process(vec![
        definition("bare"),
        named,
        scheduled("timed", "every 1h"),
        definition("runs"),
    ]);
    let not_set = format!("the webhook secret `{SECRET_ENV}` is not set here");
    let unnamed =
        "no webhook secret: every request is refused until `webhook_secret_env` names a variable";

    // SAFETY: the lock is held.
    unsafe { std::env::remove_var(SECRET_ENV) };
    let jobs = world.list(&process);
    let bare = job(&jobs, "bare");
    assert_eq!(bare.webhook_secret, Some(WebhookSecret::NotNamed));
    assert_eq!(bare.warnings(), [unnamed]);
    let missing = Some(WebhookSecret::Missing(SECRET_ENV.to_string()));
    assert_eq!(job(&jobs, "hook").webhook_secret, missing);
    assert_eq!(job(&jobs, "hook").warnings(), [not_set.as_str()]);
    assert_eq!(job(&jobs, "timed").webhook_secret, None);
    assert_eq!(job(&jobs, "timed").warnings(), [""; 0]);
    assert_eq!(
        job(&jobs, "runs").warnings(),
        [
            unnamed,
            "the id `runs` cannot be reached over HTTP: choose another"
        ]
    );

    // SAFETY: the lock is held.
    unsafe { std::env::set_var(SECRET_ENV, "") };
    assert_eq!(job(&world.list(&process), "hook").webhook_secret, missing);

    // SAFETY: the lock is held.
    unsafe { std::env::set_var(SECRET_ENV, "s3cret-value") };
    let jobs = world.list(&process);
    let hook = job(&jobs, "hook");
    let set = Some(WebhookSecret::Set(SECRET_ENV.to_string()));
    assert_eq!(hook.webhook_secret, set);
    assert_eq!(hook.warnings(), [""; 0]);
    let address = hook.starts_on(hour_east());
    assert_eq!(address, "Runs on webhook /scheduled/hook/webhook");
    assert!(!format!("{hook:?}").contains("s3cret-value"));
}

#[tokio::test]
async fn backend_and_notifications_are_shown() {
    let world = World::new();
    world.add("tides", "every 1h");
    world.add_as("moon", "every 1h", RESEARCH_AGENT);
    let project = world.storage.project_for_directory(&stored(world.a.path()));
    let project = project.expect("project").id;
    let set = world.storage.set_project_backend(&project, Some("podman"));
    set.expect("set the backend of the project");
    let target = DispatchTarget {
        kind: "slack".to_string(),
        url: None,
        token_env: None,
        target: None,
    };
    let boxed = ConfigJob {
        backend: Some("docker".to_string()),
        dispatch: vec![target],
        ..definition("boxed")
    };
    let process = world.process(vec![boxed, definition("plain")]);

    let jobs = world.list(&process);

    let shown = |id: &str| {
        let job = job(&jobs, id);
        (job.shown_backend(), job.notifications())
    };
    assert_eq!(shown("boxed"), (Some("docker"), vec!["slack"]));
    assert_eq!(shown("plain"), (None, vec![]));
    assert_eq!(shown("tides"), (Some("podman"), vec![]));
    assert_eq!(shown("moon"), (None, vec![]), "a handler works here");
}

#[tokio::test]
async fn the_last_run_of_any_start_is_shown() {
    let world = World::new();
    world.add("tides", "every 1h");
    let process = world.process(vec![definition("hook"), definition("HOOK")]);
    let last = |name: &str| job(&world.list(&process), name).last_run;
    assert_eq!((last("app:tides"), last("hook")), (None, None));

    let folder = world.a.path();
    world.record("app", JobSource::App, "tides", folder, 60);
    world.record("config", JobSource::Config, "hook", folder, 30);
    let started = |id: &str| {
        let run = world.storage.get_scheduled_run(id).expect("read");
        Some(run.expect("the run").started_at)
    };
    assert_eq!(last("tides"), started("app"));
    assert_eq!(last("hook"), started("config"));
    let jobs = world.list(&process);
    assert_eq!(jobs[2].last_run, None, "the second `hook` never runs");

    // A skipped run did not start.
    let skipped = ScheduledRun {
        outcome: Some(RunOutcome::Skipped),
        ended_at: Some(Utc::now()),
        ..ScheduledRun::start(
            "skipped".into(),
            JobSource::Config,
            "hook".into(),
            "/work".into(),
            RunTrigger::Webhook,
            "local".into(),
        )
    };
    let recorded = world.storage.start_scheduled_run(&skipped, other_owner());
    assert!(recorded.expect("record a run"));
    assert_eq!(last("hook"), started("config"));
}

/// What is logged while it is the subscriber of a thread.
#[derive(Clone, Default)]
struct Log(Arc<std::sync::Mutex<Vec<u8>>>);

impl Log {
    /// Collects what this thread logs while the guard lives.
    fn start() -> (Self, tracing::subscriber::DefaultGuard) {
        let log = Self::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        (log, tracing::subscriber::set_default(subscriber))
    }

    /// How often `text` was logged.
    fn count(&self, text: &str) -> usize {
        let logged = self.0.lock().expect("log");
        String::from_utf8_lossy(&logged).matches(text).count()
    }
}

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("log").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The dialog reads the list every second, and a config that cannot be read is
/// not in the cache of configs.
#[tokio::test]
async fn a_broken_folder_config_is_not_read_for_every_list() {
    let world = World::new();
    world.add("tides", "every 1h");
    world.add("moon", "every 1h");
    let own = world.a.path().join(".codemason");
    std::fs::create_dir(&own).expect("config folder");
    std::fs::write(own.join("codemason.json"), "{ broken").expect("config");
    let process = world.process(vec![]);
    let (log, _logging) = Log::start();
    let loads = || log.count("config load failed");

    world.list(&process);
    assert_eq!(loads(), 1);
    world.pause("tides");
    assert_eq!(job(&world.list(&process), "tides").state(), "paused");
    assert_eq!(loads(), 1, "the second list knows the backend");

    wait_until("the folder is looked at again", || {
        world.list(&process);
        loads() == 2
    })
    .await;
    let warnings = || log.count("WARN");
    assert_eq!(warnings(), 1, "the same error is news only once");

    std::fs::write(own.join("codemason.json"), "[ broken").expect("config");
    wait_until("the other error is a warning", || {
        world.list(&process);
        warnings() == 2
    })
    .await;
}

#[tokio::test]
async fn a_job_that_is_off_says_so() {
    let world = World::new();
    world.add("on", "every 1h");
    world.add("resting", "every 1h");
    world.pause("resting");
    let off = ConfigJob {
        enabled: false,
        ..definition("off")
    };
    let mut config = config_with(vec![off, definition("hook")]);
    let states = |config: &ScheduledConfig| -> Vec<(String, &'static str)> {
        let process = world.process_with(config.clone());
        let jobs = world.list(&process);
        assert_eq!(job(&jobs, "resting").upcoming(), None);
        ["on", "resting", "off", "hook"]
            .iter()
            .map(|id| (id.to_string(), job(&jobs, id).state()))
            .collect()
    };
    let expected = |hook: &'static str| {
        [
            ("on", "on"),
            ("resting", "paused"),
            ("off", "Off in config"),
            ("hook", hook),
        ]
        .map(|(id, state)| (id.to_string(), state))
    };

    assert_eq!(states(&config), expected("on"));
    config.enabled = false;
    assert_eq!(states(&config), expected("Off in config"));
}

// ---------------------------------------------------------------------------
// By name
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_shared_id_needs_its_prefix() {
    let world = World::new();
    world.add("nightly", "every 1h");
    world.add("Moon", "every 1h");
    let off = ConfigJob {
        enabled: false,
        ..definition("off")
    };
    let process = world.process(vec![
        definition("Nightly"),
        definition("a:b"),
        definition("app:tides"),
        off,
        definition("off"),
    ]);
    let jobs = world.list(&process);
    let found = |name: &str| find_job(&jobs, name).map(ListedJob::key);

    let shared = found("nightly").expect_err("two jobs have the id");
    assert!(matches!(&shared, NameError::Shared(name) if name == "nightly"));
    assert_eq!(
        shared.to_string(),
        "two jobs are named `nightly`: use `app:nightly` or `config:nightly`"
    );
    assert_eq!(found("app:nightly").expect("app"), "app:nightly");
    assert_eq!(found("config:nightly").expect("config"), "config:Nightly");
    assert_eq!(found("NIGHTLY").expect("config"), "config:Nightly");
    assert_eq!(found("a:b").expect("config"), "config:a:b");
    assert_eq!(found("app:tides").expect("config"), "config:app:tides");
    // Of two config jobs with one id the first counts, as for the engine.
    assert_eq!(job(&jobs, "off").state(), "Off in config");
    let unknown = found("moon").expect_err("app ids mind the case");
    assert_eq!(unknown.to_string(), "no scheduled job `moon`");
    assert!(matches!(found("app:off"), Err(NameError::Unknown(_))));
    for listed in &jobs {
        assert_eq!(found(&listed.key()).expect("by its key"), listed.key());
    }
}

#[tokio::test]
async fn a_job_of_either_source_runs_by_name() {
    let world = World::with_script(Script::gated());
    world.add("tides", "every 1h");
    world.pause("tides");
    let off = ConfigJob {
        enabled: false,
        ..definition("off")
    };
    let process = world.process(vec![definition("hook"), off]);
    let folder = crate::test_temp_dir().expect("tempdir");
    let start = |name: &'static str| process.engine.run_by_name(name, folder.path());

    let app = start("tides").await.expect("a paused job runs");
    let config = start("HOOK").await.expect("run");

    assert_eq!((app.source, &*app.job_id), (JobSource::App, "tides"));
    assert_eq!(app.directory, stored(world.a.path()));
    assert_eq!(
        (config.source, &*config.job_id),
        (JobSource::Config, "hook")
    );
    assert_eq!(config.directory, stored(folder.path()));
    for name in ["tides", "hook"] {
        let second = start(name).await;
        assert!(
            matches!(second, Err(StartError::AlreadyRunning(_))),
            "{second:?}"
        );
    }
    let refused = start("off").await.expect_err("it is off");
    assert!(matches!(refused, StartError::Refused(_)), "{refused:?}");
    assert_eq!(refused.to_string(), "`off` is off in the config");
    let unknown = start("nope").await.expect_err("there is none");
    assert!(
        matches!(&unknown, StartError::Name(NameError::Unknown(name)) if name == "nope"),
        "{unknown:?}"
    );
    let runs = process.engine.runs(None, 10).await.expect("runs");
    assert_eq!(runs.len(), 2, "a refused start leaves no run");
    world.script.open_gate();
    world.ended(&app.id).await;
    world.ended(&config.id).await;

    let mut block_off = config_with(vec![definition("hook")]);
    block_off.enabled = false;
    let process = world.process_with(block_off);
    let refused = process.engine.run_by_name("hook", folder.path()).await;
    let refused = refused.expect_err("the block is off");
    assert_eq!(refused.to_string(), "`hook` is off in the config");
}

/// A name that means a damaged app job never starts or shows a config job.
#[tokio::test]
async fn a_damaged_app_job_keeps_its_name() {
    let world = World::new();
    for id in ["nightly", "tides"] {
        world.add(id, "every 1h");
    }
    world
        .storage
        .conn_lock_for_test()
        .expect("connection")
        .execute_batch("UPDATE scheduled_jobs SET next_due = 'never'")
        .expect("damage the rows");
    let process = world.process(vec![definition("nightly"), definition("app:tides")]);
    for (id, source, job, seconds) in [
        ("app", JobSource::App, "nightly", 30),
        ("config", JobSource::Config, "nightly", 20),
        ("app-tides", JobSource::App, "tides", 10),
        ("config-tides", JobSource::Config, "app:tides", 5),
    ] {
        world.record(id, source, job, world.a.path(), seconds);
        world.finish(id);
    }
    let start = |name: &'static str| process.engine.run_by_name(name, world.b.path());
    let read = |name: &str| {
        let runs = process.engine.read_runs(&world.storage, Some(name), 10);
        runs.map(|runs| run_ids(&runs).join(" "))
    };

    let shared = |e| matches!(e, StartError::Name(NameError::Shared(name)) if name == "nightly");
    assert!(shared(start("nightly").await.expect_err("two have the id")));
    assert!(shared(read("nightly").expect_err("two have the id")));
    for name in ["app:nightly", "app:tides"] {
        let refused = start(name).await.expect_err("it cannot be read");
        assert!(
            matches!(&refused, StartError::Name(NameError::Unknown(of)) if of == name),
            "{refused:?}"
        );
    }
    assert_eq!(read("app:nightly").expect("runs"), "app");
    assert_eq!(read("app:tides").expect("runs"), "app-tides");
    assert_eq!(read("config:nightly").expect("runs"), "config");
    let run = start("config:nightly").await.expect("run");
    assert_eq!((run.source, &*run.job_id), (JobSource::Config, "nightly"));
    let run = start("config:app:tides").await.expect("run");
    assert_eq!((run.source, &*run.job_id), (JobSource::Config, "app:tides"));
}

/// A handler whose work succeeds at once.
struct Instant;

impl JobHandler for Instant {
    fn agent(&self) -> &str {
        RESEARCH_AGENT
    }

    fn prepare(&self, _job: &Job) -> Result<HandlerRun, String> {
        Ok(Box::pin(async { Ok(Some("three sources".to_string())) }))
    }
}

#[tokio::test]
async fn a_run_by_name_can_be_waited_for() {
    let world = World::new();
    world.add("tides", "every 1h");
    world.add_as("moon", "every 1h", RESEARCH_AGENT);
    let process = world.process(vec![definition("hook")]);
    process.engine.register(Arc::new(Instant));

    for (name, reply) in [
        ("tides", Some("scheduled work done")),
        ("hook", Some("scheduled work done")),
        ("moon", None),
    ] {
        let waited = process.engine.run_by_name_to_end(name, world.b.path());
        let finished = waited.await.expect("run");
        assert_eq!(finished.run.outcome, Some(RunOutcome::Success), "{name}");
        assert_eq!(finished.reply.as_deref(), reply, "{name}");
        let stored = world.storage.get_scheduled_run(&finished.run.id);
        let stored = stored.expect("read run").expect("the run exists");
        assert!(stored.is_terminal(), "{name}");
    }
}

// ---------------------------------------------------------------------------
// The history
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_history_covers_both_sources() {
    let world = World::new();
    world.add("tides", "every 1h");
    world.add("both", "every 1h");
    let process = world.process(vec![definition("hook"), definition("both")]);
    let folder = world.a.path();
    for (id, source, job, seconds) in [
        ("1", JobSource::App, "tides", 50),
        ("2", JobSource::Config, "hook", 40),
        ("3", JobSource::App, "tides", 30),
        ("4", JobSource::App, "both", 20),
        ("5", JobSource::Config, "both", 10),
    ] {
        world.record(id, source, job, folder, seconds);
        world.finish(id);
    }
    let read = |name: Option<&str>, limit| {
        let runs = process.engine.read_runs(&world.storage, name, limit);
        runs.expect("runs")
    };

    assert_eq!(run_ids(&read(None, 10)), ["5", "4", "3", "2", "1"]);
    assert_eq!(run_ids(&read(None, 2)), ["5", "4"]);
    assert_eq!(run_ids(&read(Some("tides"), 10)), ["3", "1"]);
    assert_eq!(run_ids(&read(Some("HOOK"), 10)), ["2"]);
    assert_eq!(run_ids(&read(Some("app:both"), 10)), ["4"]);
    assert_eq!(run_ids(&read(Some("config:both"), 10)), ["5"]);
    assert_eq!(run_ids(&read(Some("nope"), 10)), [""; 0]);
    let shared = process.engine.runs(Some("both"), 10).await;
    assert!(
        matches!(shared, Err(StartError::Name(NameError::Shared(_)))),
        "{shared:?}"
    );
}

#[tokio::test]
async fn the_history_of_a_deleted_job_stays_readable() {
    let world = World::new();
    world.add("tides", "every 1h");
    let process = world.process(Vec::new());
    world.record("app", JobSource::App, "tides", world.a.path(), 20);
    // Of a job that has left the config.
    world.record("config", JobSource::Config, "tides", world.a.path(), 10);
    let read = async |name: &str, limit| {
        let runs = process.engine.runs(Some(name), limit).await;
        run_ids(&runs.expect("runs")).join(" ")
    };
    assert_eq!(read("tides", 10).await, "app", "the job that exists");

    assert!(world.storage.delete_app_job("tides").expect("delete"));

    assert_eq!(read("tides", 10).await, "config app");
    assert_eq!(read("tides", 1).await, "config");
    assert_eq!(read("app:tides", 10).await, "app");
    assert_eq!(read("config:tides", 10).await, "config");
}

#[test]
fn run_state_tells_suspended_from_running() {
    let mut run = ScheduledRun::start(
        "run".into(),
        JobSource::App,
        "tides".into(),
        "/work".into(),
        RunTrigger::Manual,
        "local".into(),
    );
    assert_eq!(run_state(&run), "running");
    run.suspended = true;
    assert_eq!(run_state(&run), "suspended");
    // One that was interrupted keeps the mark.
    run.ended_at = Some(Utc::now());
    for (outcome, state) in [
        (RunOutcome::Success, "success"),
        (RunOutcome::Error, "error"),
        (RunOutcome::Cancelled, "cancelled"),
        (RunOutcome::Skipped, "skipped"),
    ] {
        run.outcome = Some(outcome);
        assert_eq!(run_state(&run), state);
    }
}

/// How the workflow run stands goes before how the run of the job was closed.
#[test]
fn run_state_follows_the_workflow_run() {
    use RunOutcome::{Cancelled, Error, Success};
    let run = ScheduledRun::start(
        "run".into(),
        JobSource::App,
        "tides".into(),
        "/work".into(),
        RunTrigger::Manual,
        "local".into(),
    );
    for (standing, outcome, state) in [
        (RunStanding::Waiting, None, "waiting for approval"),
        (RunStanding::Running, None, "running"),
        (RunStanding::Interrupted, None, "interrupted"),
        (RunStanding::Ended(Cancelled), None, "cancelled"),
        // Closed after an interruption, and resumed or not.
        (RunStanding::Interrupted, Some(Error), "error"),
        (RunStanding::Running, Some(Error), "running"),
        (RunStanding::Waiting, Some(Error), "waiting for approval"),
        (RunStanding::Ended(Success), Some(Error), "success"),
    ] {
        let run = ScheduledRun {
            standing: Some(standing),
            outcome,
            ..run.clone()
        };
        assert_eq!(run_state(&run), state, "{standing:?}, {outcome:?}");
    }
}

#[tokio::test]
async fn a_deleted_config_job_is_found_in_any_letter_case() {
    let world = World::new();
    let process = world.process(Vec::new());
    for (id, source, job, seconds) in [
        ("1", JobSource::Config, "Nightly", 30),
        ("2", JobSource::Config, "nightly", 20),
        ("3", JobSource::App, "Nightly", 10),
        ("4", JobSource::Config, "\u{c9}t\u{e9}", 8),
        ("5", JobSource::Config, "\u{e9}t\u{e9}", 6),
    ] {
        world.record(id, source, job, world.a.path(), seconds);
        world.finish(id);
    }
    let read = |name: &str| {
        let runs = process.engine.read_runs(&world.storage, Some(name), 10);
        run_ids(&runs.expect("runs")).join(" ")
    };

    // The ids of config jobs ignore case, those of app jobs do not.
    assert_eq!(read("NIGHTLY"), "2 1");
    assert_eq!(read("config:NIGHTLY"), "2 1");
    assert_eq!(read("Nightly"), "3 2 1");
    assert_eq!(read("app:nightly"), "");
    // Only ASCII letters: these are two jobs.
    assert_eq!(read("\u{c9}T\u{e9}"), "4");
    assert_eq!(read("\u{e9}T\u{e9}"), "5");
}

/// A config id is the same job in any letter case, so changing the case in the
/// config keeps the older runs. The ids of app jobs stay exact.
#[tokio::test]
async fn a_config_id_in_another_letter_case_keeps_its_history() {
    let world = World::new();
    world.add("tides", "every 1h");
    // Written `Nightly` when the runs below were made.
    let process = world.process(vec![definition("nightly")]);
    for (id, source, job, seconds) in [
        ("old", JobSource::Config, "Nightly", 30),
        ("app", JobSource::App, "TIDES", 20),
    ] {
        world.record(id, source, job, world.a.path(), seconds);
        world.finish(id);
    }
    let read = |name: &str| {
        let runs = process.engine.read_runs(&world.storage, Some(name), 10);
        run_ids(&runs.expect("runs")).join(" ")
    };
    assert_eq!(read("nightly"), "old");
    assert_eq!(read("config:NIGHTLY"), "old");
    assert_eq!(read("tides"), "");

    let jobs = world.list(&process);
    let run = world.storage.get_scheduled_run("old").expect("read");
    let started = run.expect("the run").started_at;
    assert_eq!(job(&jobs, "nightly").last_run, Some(started));
    assert_eq!(job(&jobs, "tides").last_run, None);
}

/// A config job `id` that runs the workflow `nightly`.
fn runs_workflow(id: &str) -> ConfigJob {
    ConfigJob {
        prompt: String::new(),
        workflow: Some(JobWorkflow {
            name: "nightly".to_string(),
            inputs: std::collections::BTreeMap::new(),
        }),
        ..definition(id)
    }
}

#[tokio::test]
async fn lists_say_why_a_conflicting_job_never_runs() {
    let world = World::new();
    let conflicting = ConfigJob {
        agent: Some("general".to_string()),
        trigger: JobTrigger::Schedule {
            schedule: "every 1h".to_string(),
        },
        ..runs_workflow("both")
    };
    let conflict = conflicting.conflict().expect("a conflict");
    let process = world.process(vec![conflicting, scheduled("nightly", "every 1d")]);
    process.engine.tick(Utc::now()).await;

    let jobs = world.list(&process);

    let warns = |name: &str| {
        job(&jobs, name)
            .warnings()
            .iter()
            .any(|w| w.contains(&conflict))
    };
    assert!(warns("both"));
    assert!(!warns("nightly"));
    assert_eq!(job(&jobs, "both").upcoming(), None, "it never runs");
}

#[tokio::test]
async fn an_older_version_cannot_run_it() {
    let world = World::new();
    world.add_workflow("tides", "every 1h");

    let guard = world.storage.conn_lock_for_test().expect("lock");
    let (agent, prompt): (String, String) = guard
        .query_row("SELECT agent, prompt FROM scheduled_jobs", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .expect("the row");
    drop(guard);

    // All that an older version reads.
    assert_eq!((&*agent, &*prompt), ("workflow:nightly", ""));
    let folder = world.a.path();
    assert!(!codemason_agent::agent::agent_exists(
        &agent,
        &Config::default(),
        folder
    ));
}

#[tokio::test]
async fn a_workflow_job_is_refused_at_every_start() {
    let world = World::new();
    world.add_workflow("tides", "every 1h");
    let timed = ConfigJob {
        trigger: JobTrigger::Schedule {
            schedule: "every 1h".to_string(),
        },
        ..runs_workflow("timed")
    };
    let both = ConfigJob {
        backend: Some("local".to_string()),
        ..runs_workflow("both")
    };
    let conflict = both.conflict().expect("a conflict");
    let process = world.process(vec![runs_workflow("hook"), timed, both]);
    let engine = &process.engine;
    let folder = world.b.path();

    for name in ["app:tides", "config:hook", "config:timed", "config:both"] {
        let refused = engine.run_by_name(name, folder).await;
        assert!(
            matches!(&refused, Err(StartError::Refused(why)) if why.contains("workflow")),
            "{name}: {refused:?}"
        );
    }
    for id in ["hook", "both"] {
        let refused = engine.run_webhook(id, folder, "{}").await;
        assert!(
            matches!(&refused, Err(StartError::Refused(why)) if why.contains("workflow")),
            "{id}: {refused:?}"
        );
    }
    let said = engine.run_by_name("config:both", folder).await;
    let said = said.expect_err("refused").to_string();
    assert!(said.contains(&conflict), "{said}");

    let start = Utc::now();
    for hour in [0, 2, 4] {
        engine.tick(start + TimeDelta::hours(hour)).await;
    }

    let runs = world.storage.list_recent_runs(None, 10).expect("runs");
    assert!(runs.is_empty(), "{runs:?}");
    assert_eq!(world.script.requests(), Vec::<String>::new());
}
