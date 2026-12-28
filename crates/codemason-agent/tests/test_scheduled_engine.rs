//! One run of a scheduled job on the `JobEngine`
//! (`codemason_agent::scheduled`): how it is started, watched and finished.
//!
//! The runs are hermetic: in-memory storage and a scripted provider that can
//! hold its reply behind a gate, so a test can act while the agent is busy.

// `std::env::set_var` is unsafe in Rust 2024.
#![allow(unsafe_code)]

#[path = "support/scheduled_fixture.rs"]
mod scheduled_fixture;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use chrono::Utc;
use codemason_agent::llm::LlmFinishReason;
use codemason_agent::scheduled::backend::session_backend_override;
use codemason_agent::scheduled::{ConfigSource, Job, JobEngine, StartError};
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::task::{AgentManager, TaskEntry, TaskStatus};
use codemason_config::{DispatchTarget, ScheduledConfig};
use codemason_storage::{RunOwner, SessionKind};
use codemason_types::{JobSource, RunOutcome, RunTrigger, ScheduledRun};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use scheduled_fixture::{Script, config_with, definition, process, wait_until};

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// An engine on its own storage, and the folder its jobs run in.
struct Fixture {
    engine: Arc<JobEngine>,
    manager: Arc<AgentManager>,
    processor: Arc<SessionProcessor>,
    storage: Arc<Storage>,
    folder: tempfile::TempDir,
}

/// An engine with `config`. Without a `script` there is no provider, so every
/// agent fails.
fn fixture(config: ScheduledConfig, script: Option<&Script>) -> Fixture {
    fixture_in(config, script, "{}")
}

/// [`fixture`] with `process_config` as the JSON config of the process.
fn fixture_in(config: ScheduledConfig, script: Option<&Script>, process_config: &str) -> Fixture {
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let folder = crate::test_temp_dir().expect("tempdir");
    let process = process(
        Arc::clone(&storage),
        ConfigSource::Fixed(config),
        folder.path(),
        script,
        serde_json::from_str(process_config).expect("config JSON"),
    );
    Fixture {
        engine: process.engine,
        manager: process.manager,
        processor: process.processor,
        storage,
        folder,
    }
}

impl Fixture {
    fn path(&self) -> &Path {
        self.folder.path()
    }

    fn run(&self, id: &str) -> ScheduledRun {
        self.storage
            .get_scheduled_run(id)
            .expect("read run")
            .expect("run exists")
    }

    /// Waits until the run has ended and returns it.
    async fn ended(&self, id: &str) -> ScheduledRun {
        wait_until("the run ends", || self.run(id).is_terminal()).await;
        self.run(id)
    }

    /// Lets a second owner end the one open run, as if its heartbeat were old.
    fn interrupt_all(&self) {
        let now_ms = Utc::now().timestamp_millis();
        let taken = self.storage.interrupt_stale_scheduled_runs(RunOwner {
            token: "second-owner",
            now_ms,
            stale_before_ms: now_ms + 60_000,
        });
        assert_eq!(taken.expect("interrupt"), 1);
    }

    /// The task of the only agent there is.
    fn task(&self) -> TaskEntry {
        let mut tasks = self.manager.tasks_now();
        assert_eq!(tasks.len(), 1);
        tasks.remove(0)
    }

    fn output_file(&self, run_id: &str) -> PathBuf {
        let name = format!("{run_id}.md");
        self.path().join("log").join("scheduled").join(name)
    }
}

/// Makes every access to the stored runs fail (`broken`), or work again.
fn break_runs_table(storage: &Storage, broken: bool) {
    let sql = if broken {
        "ALTER TABLE scheduled_runs RENAME TO scheduled_runs_away"
    } else {
        "ALTER TABLE scheduled_runs_away RENAME TO scheduled_runs"
    };
    let conn = storage.conn_lock_for_test().expect("connection");
    conn.execute_batch(sql).expect("rename the table");
}

/// A local endpoint and the notification target that posts to it.
async fn notification_target() -> (TcpListener, DispatchTarget) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    let target = DispatchTarget {
        kind: "webhook".to_string(),
        url: Some(format!("http://{address}/hook")),
        token_env: None,
        target: None,
    };
    (listener, target)
}

// ---------------------------------------------------------------------------
// How a run ends
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_successful_run_is_recorded_with_its_output() {
    let script = Script::replying();
    let f = fixture(config_with(vec![definition("writer")]), Some(&script));

    let started = f.engine.run_manual("writer", f.path()).await.expect("run");
    assert_eq!(started.job_id, "writer");
    assert_eq!(started.trigger, RunTrigger::Manual);
    let run = f.ended(&started.id).await;

    assert_eq!(run.outcome, Some(RunOutcome::Success));
    assert_eq!(run.detail, None);
    assert!(run.session_id.is_some());
    assert!(run.ended_at.is_some());
    let output = PathBuf::from(run.output_ref.expect("output"));
    assert!(output.ends_with(Path::new("log/scheduled").join(format!("{}.md", run.id))));
    assert_eq!(
        std::fs::read_to_string(output).expect("read output"),
        "scheduled work done"
    );
    let stored = f.engine.get_run(&run.id).await.expect("get").expect("run");
    assert_eq!(stored.outcome, Some(RunOutcome::Success));
    assert_eq!(
        f.engine.list_runs("writer", 10).await.expect("list"),
        [stored]
    );
}

#[tokio::test]
async fn a_foreground_run_returns_its_reply() {
    let script = Script::replying();
    let f = fixture(config_with(vec![definition("writer")]), Some(&script));

    let finished = f
        .engine
        .run_by_name_to_end("writer", f.path())
        .await
        .expect("run");

    assert_eq!(finished.reply.as_deref(), Some("scheduled work done"));
    assert_eq!(finished.run.outcome, Some(RunOutcome::Success));
    assert_eq!(f.run(&finished.run.id).outcome, Some(RunOutcome::Success));
    assert!(f.manager.tasks_now().is_empty(), "the task is taken away");
}

#[tokio::test]
async fn a_failed_agent_is_an_error_with_a_reason() {
    let f = fixture(config_with(vec![definition("broken")]), None);

    let finished = f
        .engine
        .run_by_name_to_end("broken", f.path())
        .await
        .expect("run");

    let run = f.run(&finished.run.id);
    assert_eq!(finished.reply, None);
    assert_eq!(run.outcome, Some(RunOutcome::Error));
    assert!(run.detail.is_some_and(|detail| !detail.is_empty()));
    assert!(run.session_id.is_some());
    assert_eq!(run.output_ref, run.session_id);
}

#[tokio::test]
async fn an_unknown_agent_is_an_error() {
    let script = Script::replying();
    let mut job = definition("lost");
    job.agent = Some("no-such-agent".to_string());
    let f = fixture(config_with(vec![job]), Some(&script));

    let finished = f
        .engine
        .run_by_name_to_end("lost", f.path())
        .await
        .expect("run");

    let run = f.run(&finished.run.id);
    assert_eq!(run.outcome, Some(RunOutcome::Error));
    let detail = run.detail.expect("detail");
    assert!(detail.contains("no-such-agent"), "detail: {detail}");
    assert_eq!(run.session_id, None, "no session is made for it");
    assert_eq!(script.requests(), [] as [String; 0]);
}

#[tokio::test]
// The lock keeps the cwd and global config stable for the whole run.
#[allow(clippy::await_holding_lock)]
async fn an_enabled_acp_agent_is_known_by_its_id() {
    let _env = crate::global_env_lock();
    for (enabled, known) in [(true, true), (false, false)] {
        let script = Script::replying();
        let mut job = definition("external");
        job.agent = Some("acp-agent".to_string());
        // The command does not exist, so a turn that reaches it fails.
        let process_config = format!(
            r#"{{"acp":{{"agents":{{"acp-agent":{{"id":"acp-agent",
                "enabled":{enabled},"command":"/nonexistent/acp-agent"}}}}}}}}"#
        );
        let f = fixture_in(config_with(vec![job]), Some(&script), &process_config);
        // The folder's own config does not have the entry; the turn is bound by
        // the config of the process.
        let own = f.path().join(".codemason");
        std::fs::create_dir(&own).expect(".codemason");
        std::fs::write(own.join("codemason.json"), "{}").expect("folder config");

        let finished = f
            .engine
            .run_by_name_to_end("external", f.path())
            .await
            .expect("run");

        let run = finished.run;
        assert_eq!(run.outcome, Some(RunOutcome::Error));
        let detail = run.detail.expect("detail");
        assert_eq!(!detail.contains("there is no agent"), known, "{detail}");
        assert_eq!(run.session_id.is_some(), known);
        assert_eq!(script.requests(), [] as [String; 0], "no local agent runs");
    }
}

#[tokio::test]
async fn a_cut_off_reply_is_an_error() {
    ends_as_cut_off(LlmFinishReason::Length).await;
}

#[tokio::test]
async fn a_reply_cut_off_by_a_full_window_is_an_error() {
    ends_as_cut_off(LlmFinishReason::ContextWindow).await;
}

/// Runs a job whose reply the provider ends with `finish`.
async fn ends_as_cut_off(finish: LlmFinishReason) {
    let script = Script {
        finish,
        ..Script::replying()
    };
    let f = fixture(config_with(vec![definition("long")]), Some(&script));

    let finished = f
        .engine
        .run_by_name_to_end("long", f.path())
        .await
        .expect("run");

    let run = f.run(&finished.run.id);
    assert_eq!(run.outcome, Some(RunOutcome::Error));
    let detail = run.detail.expect("detail");
    assert!(detail.contains("cut off"), "detail: {detail}");
    assert!(!f.output_file(&run.id).exists());
    assert_eq!(finished.reply, None);
}

#[tokio::test]
async fn a_cancelled_agent_is_cancelled() {
    let script = Script::gated_two_steps();
    let f = fixture(config_with(vec![definition("slow")]), Some(&script));
    let started = f.engine.run_manual("slow", f.path()).await.expect("run");
    script.wait_for_requests(1).await;

    f.manager.cancel_agent(&f.task().id).await.expect("cancel");
    script.open_gate();

    let run = f.ended(&started.id).await;
    assert_eq!(run.outcome, Some(RunOutcome::Cancelled));
    assert!(!f.output_file(&run.id).exists());
}

#[tokio::test]
async fn a_missing_folder_is_an_error_and_the_job_stays() {
    let script = Script::replying();
    let mut relative = definition("relative");
    relative.directory = Some(PathBuf::from("src"));
    let f = fixture(
        config_with(vec![definition("gone"), relative]),
        Some(&script),
    );
    let missing = f.path().join("missing");

    let gone = f
        .engine
        .run_by_name_to_end("gone", &missing)
        .await
        .expect("run");
    let relative = f
        .engine
        .run_by_name_to_end("relative", f.path())
        .await
        .expect("run");

    let run = f.run(&gone.run.id);
    assert_eq!(run.outcome, Some(RunOutcome::Error));
    assert_eq!(run.directory, missing.display().to_string());
    assert_eq!(
        run.detail,
        Some(format!("folder `{}` does not exist", missing.display()))
    );
    let run = f.run(&relative.run.id);
    assert_eq!(run.outcome, Some(RunOutcome::Error));
    assert_eq!(
        run.detail.as_deref(),
        Some("folder `src` is not an absolute path")
    );
    assert!(f.engine.definition("gone").is_some());
    assert_eq!(script.requests(), [] as [String; 0]);
}

#[test]
fn a_home_relative_folder_is_expanded() {
    let _env = crate::global_env_lock();
    let home = crate::test_temp_dir().expect("tempdir");
    let site = home.path().join("site");
    std::fs::create_dir(&site).expect("site");
    let mut def = definition("site");
    def.directory = Some(PathBuf::from("~/site"));
    let previous = std::env::var_os("HOME");
    // SAFETY: the binary-wide env lock is held for the whole mutation.
    unsafe { std::env::set_var("HOME", home.path()) };

    let job = Job::from_config(&def, Path::new("/elsewhere"));

    // SAFETY: as above.
    match previous {
        Some(value) => unsafe { std::env::set_var("HOME", value) },
        None => unsafe { std::env::remove_var("HOME") },
    }
    assert_eq!(
        job.directory,
        dunce::canonicalize(&site).expect("canonical")
    );
}

#[tokio::test]
async fn a_failed_output_write_leaves_no_output_reference() {
    // A file where the output folder should be.
    let folder = crate::test_temp_dir().expect("tempdir");
    let blocker = folder.path().join("blocker");
    std::fs::write(&blocker, "x").expect("blocker");
    let mut config = config_with(vec![definition("writer")]);
    config.output_dir = Some(blocker);
    let f = fixture(config, Some(&Script::replying()));

    let finished = f
        .engine
        .run_by_name_to_end("writer", f.path())
        .await
        .expect("run");

    let run = f.run(&finished.run.id);
    assert_eq!(run.outcome, Some(RunOutcome::Success));
    assert_eq!(run.output_ref, None);
}

#[tokio::test]
async fn a_foreground_run_gives_up_on_a_broken_database() {
    let script = Script::gated();
    let f = fixture(config_with(vec![definition("job")]), Some(&script));
    let foreground = {
        let (engine, folder) = (Arc::clone(&f.engine), f.path().to_path_buf());
        tokio::spawn(async move { engine.run_by_name_to_end("job", &folder).await })
    };
    script.wait_for_requests(1).await;
    break_runs_table(&f.storage, true);
    script.open_gate();

    let ended = tokio::time::timeout(Duration::from_secs(10), foreground).await;
    let ended = ended.expect("it does not wait for ever").expect("join");
    let Err(StartError::Storage(error)) = ended else {
        panic!("expected Storage, got {ended:?}");
    };
    assert!(format!("{error:#}").contains("scheduled_runs"), "{error:#}");
}

#[tokio::test]
async fn a_background_run_waits_for_the_database() {
    let script = Script::gated();
    let f = fixture(config_with(vec![definition("job")]), Some(&script));
    let started = f.engine.run_manual("job", f.path()).await.expect("run");
    script.wait_for_requests(1).await;
    break_runs_table(&f.storage, true);
    script.open_gate();

    // Longer than a foreground run waits.
    tokio::time::sleep(Duration::from_millis(1000)).await;
    break_runs_table(&f.storage, false);

    let run = f.ended(&started.id).await;
    assert_eq!(run.outcome, Some(RunOutcome::Success));
}

// ---------------------------------------------------------------------------
// What may start
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_second_manual_run_is_refused() {
    let script = Script::gated();
    let f = fixture(config_with(vec![definition("slow")]), Some(&script));
    let first = f.engine.run_manual("slow", f.path()).await.expect("run");

    let refused = f.engine.run_manual("slow", f.path()).await;
    let Err(error @ StartError::AlreadyRunning(_)) = refused else {
        panic!("expected AlreadyRunning, got {refused:?}");
    };
    assert_eq!(error.to_string(), "`slow` is already running");
    let webhook = f
        .engine
        .run_webhook("slow", f.path(), "go")
        .await
        .expect("a webhook always starts");
    assert_eq!(webhook.trigger, RunTrigger::Webhook);

    script.open_gate();
    for id in [&first.id, &webhook.id] {
        assert_eq!(f.ended(id).await.outcome, Some(RunOutcome::Success));
    }
}

#[tokio::test]
async fn a_disabled_service_and_an_unknown_id_are_refused() {
    let mut off = definition("off");
    off.enabled = false;
    let f = fixture(config_with(vec![off.clone(), definition("on")]), None);
    for id in ["nope", "off"] {
        let refused = f.engine.run_manual(id, f.path()).await;
        let Err(error @ StartError::UnknownJob(_)) = refused else {
            panic!("expected UnknownJob, got {refused:?}");
        };
        assert_eq!(error.to_string(), format!("no enabled job `{id}`"));
        assert!(f.engine.definition(id).is_none());
    }

    let mut config = config_with(vec![definition("on")]);
    config.enabled = false;
    let f = fixture(config, None);
    let refused = f.engine.run_webhook("on", f.path(), "").await;
    let Err(error @ StartError::Disabled) = refused else {
        panic!("expected Disabled, got {refused:?}");
    };
    assert_eq!(error.to_string(), "scheduled jobs are switched off");
    assert_eq!(
        f.engine.list_runs("on", 10).await.expect("list"),
        [] as [ScheduledRun; 0]
    );
}

#[tokio::test]
async fn an_engine_answers_from_its_config() {
    let mut off = definition("off");
    off.enabled = false;
    let mut config = config_with(vec![definition("on-issue"), off]);
    config.run_history_cap = 3;
    let f = fixture(config, None);

    let config = f.engine.config();
    assert!(config.is_enabled());
    assert_eq!(config.jobs.len(), 2);
    assert_eq!(config.run_history_cap, 3);
    let found = f.engine.definition("on-issue").map(|def| def.id);
    assert_eq!(found.as_deref(), Some("on-issue"));
    let jobs = f.engine.jobs().await.expect("jobs");
    assert_eq!(jobs.len(), 2, "a switched-off job is listed");
    assert!(jobs.iter().all(|job| !job.running));
    let missing = f.engine.get_run("no-such-run").await.expect("get");
    assert_eq!(missing, None);
}

#[tokio::test]
async fn a_webhook_run_is_recorded_before_its_agent_ends() {
    let script = Script::gated();
    let mut job = definition("on-issue");
    job.backend = Some("local".to_string());
    let f = fixture(config_with(vec![job]), Some(&script));

    let payload = r#"{"issue":"42"}"#;
    let started = f.engine.run_webhook("on-issue", f.path(), payload).await;
    let started = started.expect("run");

    let stored = f.run(&started.id);
    for run in [&started, &stored] {
        assert_eq!(run.job_id, "on-issue");
        assert_eq!(run.trigger, RunTrigger::Webhook);
        assert_eq!(run.backend, "local");
        assert!(!run.is_terminal());
    }
    script.open_gate();
    f.ended(&started.id).await;
}

#[tokio::test]
async fn a_start_ends_the_run_of_a_dead_owner() {
    let script = Script::replying();
    let f = fixture(config_with(vec![definition("job")]), Some(&script));
    let folder = Job::from_config(&definition("job"), f.path()).directory;
    let dead = ScheduledRun::start(
        "dead-run".to_string(),
        JobSource::Config,
        "job".to_string(),
        folder.display().to_string(),
        RunTrigger::Manual,
        "local".to_string(),
    );
    let owner = RunOwner {
        token: "dead-owner",
        now_ms: Utc::now().timestamp_millis() - 10_000,
        stale_before_ms: 0,
    };
    assert!(f.storage.start_scheduled_run(&dead, owner).expect("seed"));

    f.engine
        .run_by_name_to_end("job", f.path())
        .await
        .expect("run");

    let run = f.run("dead-run");
    assert_eq!(run.outcome, Some(RunOutcome::Error));
    assert!(
        run.detail
            .is_some_and(|detail| detail.contains("interrupted"))
    );
}

#[tokio::test]
async fn a_suspended_run_does_not_hold_the_job() {
    let script = Script::gated();
    let f = fixture(config_with(vec![definition("slow")]), Some(&script));
    let first = f.engine.run_manual("slow", f.path()).await.expect("run");
    script.wait_for_requests(1).await;
    let task = f.task().id;

    f.manager.suspend_task(&task).await.expect("suspend");
    wait_until("the suspension is stored", || f.run(&first.id).suspended).await;
    let second = f.engine.run_manual("slow", f.path()).await.expect("run");

    f.manager.resume_task(&task).await.expect("resume");
    script.open_gate();
    for id in [&first.id, &second.id] {
        assert_eq!(f.ended(id).await.outcome, Some(RunOutcome::Success));
    }
}

// ---------------------------------------------------------------------------
// Ownership, backend and notifications
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_run_that_was_taken_over_changes_nothing() {
    // An agent with a step to go notices the cancel. One that is on its last
    // step still ends with a full reply, which must not be used either.
    take_over(Script::gated_two_steps(), TaskStatus::Cancelled).await;
    take_over(Script::gated(), TaskStatus::Completed).await;
}

/// Lets a second owner end a run while its agent waits in `script`'s gate, and
/// checks that the agent then ends as `status` and the run stays as it was.
async fn take_over(script: Script, status: TaskStatus) {
    let (listener, target) = notification_target().await;
    let mut job = definition("slow");
    job.dispatch = vec![target];
    let f = fixture(config_with(vec![job]), Some(&script));
    let foreground = {
        let (engine, folder) = (Arc::clone(&f.engine), f.path().to_path_buf());
        tokio::spawn(async move { engine.run_by_name_to_end("slow", &folder).await })
    };
    script.wait_for_requests(1).await;
    let task = f.task();
    let run_id = f.engine.list_runs("slow", 1).await.expect("list")[0]
        .id
        .clone();

    f.interrupt_all();
    let after_takeover = f.run(&run_id);
    let cancel = f.manager.cancel_flag_for_task(&task.id).expect("flag");
    wait_until("the agent is cancelled", || cancel.load(Ordering::Relaxed)).await;
    assert!(
        session_backend_override(&task.child_session_id).is_some(),
        "the agent is still busy"
    );
    script.open_gate();
    let finished = foreground.await.expect("join").expect("run");

    let ended = f.manager.recently_finished();
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].status, status);
    assert!(
        after_takeover
            .detail
            .as_ref()
            .is_some_and(|detail| detail.contains("interrupted"))
    );
    assert_eq!(f.run(&run_id), after_takeover);
    assert_eq!(finished.run, after_takeover);
    assert_eq!(finished.reply, None);
    assert!(!f.output_file(&run_id).exists());
    assert!(session_backend_override(&task.child_session_id).is_none());
    let call = tokio::time::timeout(Duration::from_millis(100), listener.accept()).await;
    assert!(call.is_err(), "no notification is sent");
}

#[cfg(unix)]
#[tokio::test]
async fn a_run_lost_while_its_output_is_written_leaves_no_file() {
    // The output file is a pipe: writing a reply larger than its buffer waits
    // until the test reads, and so the run can be taken over in the middle.
    let script = Script {
        reply: "x".repeat(1 << 20),
        ..Script::gated()
    };
    let f = fixture(config_with(vec![definition("big")]), Some(&script));
    let started = f.engine.run_manual("big", f.path()).await.expect("run");
    let output = f.output_file(&started.id);
    std::fs::create_dir_all(output.parent().expect("parent")).expect("output folder");
    let made = std::process::Command::new("mkfifo").arg(&output).status();
    assert!(made.expect("mkfifo").success());
    script.open_gate();
    // Opening the pipe succeeds once the run has opened it for writing.
    let mut pipe = tokio::time::timeout(Duration::from_secs(10), tokio::fs::File::open(&output))
        .await
        .expect("the output is written")
        .expect("open pipe");

    f.interrupt_all();
    let after_takeover = f.run(&started.id);
    let mut written = Vec::new();
    pipe.read_to_end(&mut written).await.expect("read pipe");

    assert_eq!(written.len(), script.reply.len());
    wait_until("the file is deleted", || !output.exists()).await;
    assert_eq!(f.run(&started.id), after_takeover);
}

/// Panics at the first two heartbeats that are logged in the thread it is set
/// for: a panic in the run code, and another one while it recovers. Counts the
/// heartbeats.
#[derive(Clone, Default)]
struct PanicAtHeartbeat(Arc<AtomicUsize>);

impl tracing::Subscriber for PanicAtHeartbeat {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        struct Message(String);
        impl tracing::field::Visit for Message {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" {
                    self.0 = format!("{value:?}");
                }
            }
        }
        let mut message = Message(String::new());
        event.record(&mut message);
        if message.0 == "scheduled run: heartbeat" {
            let earlier = self.0.fetch_add(1, Ordering::Relaxed);
            assert!(earlier >= 2, "panic in the run code");
        }
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[tokio::test]
async fn a_panic_in_the_run_code_waits_for_the_agent() {
    for lost in [false, true] {
        let script = Script::gated_two_steps();
        let f = fixture(config_with(vec![definition("slow")]), Some(&script));
        let started = f.engine.run_manual("slow", f.path()).await.expect("run");
        script.wait_for_requests(1).await;
        let beats = PanicAtHeartbeat::default();
        let subscriber = tracing::subscriber::set_default(beats.clone());
        wait_until("the watch goes on after the panics", || {
            beats.0.load(Ordering::Relaxed) > 2
        })
        .await;
        drop(subscriber);
        let task = f.task();
        let session = task.child_session_id;

        // Longer than the 400 ms after which a silent run is stale.
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert!(session_backend_override(&session).is_some());
        assert!(!f.run(&started.id).is_terminal());
        let cancel = f.manager.cancel_flag_for_task(&task.id).expect("flag");
        assert!(cancel.load(Ordering::Relaxed), "the agent is cancelled");
        let now_ms = Utc::now().timestamp_millis();
        let stale = f.storage.interrupt_stale_scheduled_runs(RunOwner {
            token: "second-owner",
            now_ms,
            stale_before_ms: now_ms - 400,
        });
        assert_eq!(stale.expect("interrupt"), 0, "the heartbeat goes on");
        if lost {
            f.interrupt_all();
        }
        let before = f.run(&started.id);
        script.open_gate();
        wait_until("the setting is removed", || {
            session_backend_override(&session).is_none()
        })
        .await;

        assert!(
            f.manager.suspend_flag_for_session(&session).is_none(),
            "the agent has ended"
        );
        let run = f.ended(&started.id).await;
        if lost {
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert_eq!(f.run(&started.id), before);
        } else {
            assert_eq!(run.outcome, Some(RunOutcome::Error));
            assert_eq!(run.detail.as_deref(), Some("the run stopped unexpectedly"));
            assert_eq!(run.output_ref, run.session_id);
        }
        assert_eq!(f.manager.tasks_now().len(), 0);
    }
}

#[tokio::test]
async fn a_finished_run_notifies_its_targets() {
    let script = Script::replying();
    let (listener, target) = notification_target().await;
    let mut job = definition("loud");
    job.dispatch = vec![target];
    let f = fixture(config_with(vec![job]), Some(&script));

    let started = f.engine.run_manual("loud", f.path()).await.expect("run");
    let accepted = tokio::time::timeout(Duration::from_secs(10), listener.accept()).await;
    let (mut socket, _) = accepted.expect("a notification is sent").expect("accept");
    let mut request = String::new();
    while !request.ends_with('}') {
        let mut buffer = [0; 1024];
        let read = socket.read(&mut buffer).await.expect("read");
        assert_ne!(read, 0, "request ended early: {request}");
        request.push_str(&String::from_utf8_lossy(&buffer[..read]));
    }
    socket
        .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n")
        .await
        .expect("answer");

    let (_, body) = request.split_once("\r\n\r\n").expect("body");
    let body: serde_json::Value = serde_json::from_str(body).expect("JSON");
    assert_eq!(body["job_id"], "loud");
    assert_eq!(body["run_id"], started.id);
    assert_eq!(body["outcome"], "success");
    assert!(!body["ended_at"].is_null());
}

#[tokio::test]
async fn the_backend_setting_outlives_a_killed_agent() {
    let script = Script::gated_two_steps();
    let mut job = definition("slow");
    job.backend = Some("local".to_string());
    let f = fixture(config_with(vec![job]), Some(&script));
    let started = f.engine.run_manual("slow", f.path()).await.expect("run");
    script.wait_for_requests(1).await;
    let task = f.task();
    let session = task.child_session_id.clone();

    // What the escalation of `kill_task` does after 10 s to an agent that does
    // not stop: the task reads as failed while the agent is still busy.
    f.manager.kill_task(&task.id).await.expect("kill");
    f.manager.insert_task_for_test(TaskEntry {
        status: TaskStatus::Failed,
        ..task
    });
    // Many polls and several heartbeats.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let backend = session_backend_override(&session).expect("the backend stays");
    assert_eq!(backend.kind, "local");
    assert!(!f.run(&started.id).is_terminal());

    script.open_gate();
    f.ended(&started.id).await;
    assert!(session_backend_override(&session).is_none());
}

#[tokio::test]
async fn the_backend_setting_is_removed_on_every_way_out() {
    let jobs = || config_with(vec![definition("job")]);
    let panicking = Script {
        panics: true,
        ..Script::replying()
    };
    for (script, outcome) in [
        (Some(Script::replying()), RunOutcome::Success),
        (None, RunOutcome::Error),
        (Some(panicking), RunOutcome::Error),
    ] {
        let f = fixture(jobs(), script.as_ref());
        let finished = f
            .engine
            .run_by_name_to_end("job", f.path())
            .await
            .expect("run");
        assert_eq!(finished.run.outcome, Some(outcome));
        let session = finished.run.session_id.expect("session");
        assert!(session_backend_override(&session).is_none());
    }

    let script = Script::gated_two_steps();
    let f = fixture(jobs(), Some(&script));
    let started = f.engine.run_manual("job", f.path()).await.expect("run");
    script.wait_for_requests(1).await;
    let task = f.task();
    assert!(session_backend_override(&task.child_session_id).is_some());
    f.manager.cancel_agent(&task.id).await.expect("cancel");
    script.open_gate();
    let run = f.ended(&started.id).await;
    assert_eq!(run.outcome, Some(RunOutcome::Cancelled));
    assert!(session_backend_override(&task.child_session_id).is_none());
}

/// A job `confined` with `backend` whose agent calls `Bash` to create the
/// returned file. The file exists only if a tool ran on the host.
fn confined(backend: &str, process_config: &str) -> (Fixture, tempfile::TempDir, PathBuf) {
    let dir = crate::test_temp_dir().expect("tempdir");
    let marker = dir.path().join("ran-on-host");
    let script = Script::calling_bash(format!("touch '{}'", marker.display()));
    let mut job = definition("confined");
    job.backend = Some(backend.to_string());
    let f = fixture_in(config_with(vec![job]), Some(&script), process_config);
    (f, dir, marker)
}

#[tokio::test]
async fn a_local_run_uses_its_tools_on_the_host() {
    // The control for the next test: the scripted `Bash` call does run.
    let (f, _dir, marker) = confined("local", "{}");

    let finished = f.engine.run_by_name_to_end("confined", f.path()).await;

    let run = finished.expect("run").run;
    assert_eq!(run.outcome, Some(RunOutcome::Success), "{:?}", run.detail);
    assert!(marker.exists());
}

#[tokio::test]
async fn a_backend_id_routes_the_run_to_that_entry() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    // The first `remote` entry is a decoy: the id must win over the order.
    let config = serde_json::json!({
        "backends": [
            { "id": "other", "kind": "remote", "url": "http://127.0.0.1:1", "api_key": "k" },
            { "id": "studio", "kind": "remote", "url": url, "api_key": "k" }
        ]
    });
    let (f, _dir, marker) = confined("studio", &config.to_string());

    let relayed = async {
        let connection = tokio::time::timeout(Duration::from_secs(20), listener.accept()).await;
        assert!(
            matches!(connection, Ok(Ok(_))),
            "the run never contacted `studio`"
        );
        // Closing the server fails the relay, which must not fall back to the host.
        drop(connection);
        drop(listener);
    };
    let (finished, ()) = tokio::join!(f.engine.run_by_name_to_end("confined", f.path()), relayed);

    assert_eq!(finished.expect("run").run.outcome, Some(RunOutcome::Error));
    assert!(!marker.exists(), "a tool ran on the host");
}

/// Starts a sub-agent of the ended run `run` and waits until it has ended.
/// Its model calls `Bash` as the one of the run does ([`confined`]).
async fn sub_agent(f: &Fixture, run: &ScheduledRun, agent: &str) -> TaskEntry {
    let parent = run.session_id.as_deref().expect("session");
    let spawned = f
        .manager
        .spawn_background(parent, agent, "help", None, f.path(), None)
        .await;
    let id = spawned.expect("spawn").id;
    for _ in 0..1000 {
        let task = f.manager.get_task(&id).await.expect("task");
        if matches!(task.status, TaskStatus::Completed | TaskStatus::Failed) {
            return task;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the sub-agent did not end");
}

/// The config of a process whose `backends` has the unreachable `studio`.
const STUDIO: &str = r#"{ "backends": [
    { "id": "first", "kind": "docker" },
    { "id": "studio", "kind": "remote", "url": "http://127.0.0.1:1", "api_key": "k" }
], "acp": { "agents": { "acp-agent": {
    "id": "acp-agent", "enabled": true, "command": "/nonexistent/acp-agent" } } } }"#;

#[tokio::test]
async fn a_sub_agent_works_in_the_backend_of_the_job() {
    // `studio` cannot be reached, so whatever works in it fails. The run has
    // ended here, so this holds for a sub-agent that outlives it too.
    let (f, _dir, marker) = confined("studio", STUDIO);
    let run = f.engine.run_by_name_to_end("confined", f.path()).await;
    let run = run.expect("run").run;

    let task = sub_agent(&f, &run, "general").await;

    assert_eq!(task.status, TaskStatus::Failed);
    assert!(!marker.exists(), "a tool of the sub-agent ran on the host");
    // The session of the sub-agent hands the backend on to its own children.
    let stored = f.storage.session_backend(&task.child_session_id);
    assert_eq!(stored.expect("read").as_deref(), Some("job:studio"));
}

#[tokio::test]
async fn a_sub_agent_of_a_local_job_works_on_the_host_too() {
    // Whatever the general setting is, and also when the job names an entry.
    for (setting, backend) in [("local", "local"), ("studio", "local"), ("studio", "here")] {
        let config = STUDIO
            .replacen('{', &format!(r#"{{ "execution_backend": "{setting}","#), 1)
            .replacen('[', r#"[ { "id": "here", "kind": "local" },"#, 1);
        let (f, _dir, marker) = confined(backend, &config);
        let run = f.engine.run_by_name_to_end("confined", f.path()).await;
        let run = run.expect("run").run;
        assert_eq!(run.outcome, Some(RunOutcome::Success), "{:?}", run.detail);
        std::fs::remove_file(&marker).expect("the run itself works on the host");

        let task = sub_agent(&f, &run, "general").await;

        assert_eq!(task.status, TaskStatus::Completed, "{:?}", task.error);
        assert!(marker.exists(), "{setting}, {backend}");
        // The session of the sub-agent hands the backend on to its own children.
        let stored = f.storage.session_backend(&task.child_session_id);
        assert_eq!(stored.expect("read").as_deref(), Some("job:local"));
    }
}

#[tokio::test]
async fn a_sub_agent_fails_when_the_backend_of_the_job_is_gone() {
    // The config is edited while the sub-agents go on: the entry is removed, or
    // is this computer now.
    for edited in [
        "{}",
        r#"{ "backends": [{ "id": "studio", "kind": "local" }] }"#,
    ] {
        let (f, _dir, marker) = confined("studio", STUDIO);
        let run = f.engine.run_by_name_to_end("confined", f.path()).await;
        let run = run.expect("run").run;
        let mut cached = f.processor.cached_config.lock().take().expect("config");
        cached.config = Arc::new(serde_json::from_str(edited).expect("config JSON"));
        *f.processor.cached_config.lock() = Some(cached);

        let task = sub_agent(&f, &run, "general").await;

        let error = task.error.unwrap_or_default();
        assert!(error.contains("`studio`"), "{error}");
        assert!(!marker.exists(), "a tool of the sub-agent ran on the host");
    }
}

#[tokio::test]
async fn a_sub_agent_of_a_deleted_session_is_refused() {
    // The backend of the job was stored with the session that is gone.
    let (f, _dir, marker) = confined("studio", STUDIO);
    let run = f.engine.run_by_name_to_end("confined", f.path()).await;
    let session = run.expect("run").run.session_id.expect("session");
    f.storage.delete_session(&session).expect("delete");

    let spawned = f
        .manager
        .spawn_background(&session, "general", "help", None, f.path(), None)
        .await;
    if let Ok(task) = &spawned {
        // Let it end, so that the marker shows what it did.
        for _ in 0..1000 {
            let now = f.manager.get_task(&task.id).await.expect("task").status;
            if matches!(now, TaskStatus::Completed | TaskStatus::Failed) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    assert!(!marker.exists(), "a tool of the sub-agent ran on the host");
    let error = spawned.expect_err("refused").to_string();
    assert!(error.contains(&session), "{error}");
    let left = f.storage.list_child_sessions(&session).expect("children");
    assert!(left.is_empty(), "the refused child is not kept");
}

#[tokio::test]
async fn a_sub_agent_works_in_the_same_entry_as_the_job() {
    // The general setting is another entry of the same kind.
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let config = serde_json::json!({
        "execution_backend": "general",
        "backends": [
            { "id": "remote", "kind": "remote", "url": url, "api_key": "k" },
            { "id": "general", "kind": "remote", "url": "http://127.0.0.1:1", "api_key": "k" }
        ]
    });
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let server = tokio::spawn(async move {
        while let Ok(connection) = listener.accept().await {
            counter.fetch_add(1, Ordering::SeqCst);
            drop(connection);
        }
    });
    let (f, _dir, _marker) = confined("remote", &config.to_string());
    let run = f.engine.run_by_name_to_end("confined", f.path()).await;
    let run = run.expect("run").run;
    let of_the_run = calls.load(Ordering::SeqCst);
    assert!(of_the_run > 0, "the run contacts its backend");

    sub_agent(&f, &run, "general").await;

    server.abort();
    assert!(calls.load(Ordering::SeqCst) > of_the_run, "another backend");
}

#[tokio::test]
async fn a_local_job_may_use_an_acp_agent_in_a_project_with_a_backend() {
    let mut def = definition("external");
    def.agent = Some("acp-agent".to_string());
    let script = Script::replying();
    let f = fixture_in(config_with(vec![def]), Some(&script), STUDIO);
    let run = f.engine.run_by_name_to_end("external", f.path()).await;
    let session = run.expect("run").run.session_id.expect("session");
    let session = f.storage.get_session(&session).expect("read");
    let project = session.expect("session").project_id;
    let set = f.storage.set_project_backend(&project, Some("docker"));
    set.expect("set the backend of the project");

    let run = f.engine.run_by_name_to_end("external", f.path()).await;
    let run = run.expect("run").run;
    let id = run.session_id.as_deref().expect("session");
    let stored = f.storage.session_backend(id).expect("read");
    assert_eq!(stored.as_deref(), Some("job:local"), "not of the project");
    let task = sub_agent(&f, &run, "acp-agent").await;

    // Both get as far as starting the program, which does not exist.
    let of_the_sub_agent = task.error.as_deref().map(str::to_string);
    for error in [run.detail, of_the_sub_agent] {
        let error = error.unwrap_or_default();
        assert!(error.contains("/nonexistent/acp-agent"), "{error}");
    }
}

#[tokio::test]
async fn an_acp_sub_agent_of_a_confined_job_is_refused() {
    for (backend, refused) in [("studio", true), ("local", false)] {
        let (f, _dir, _marker) = confined(backend, STUDIO);
        let run = f.engine.run_by_name_to_end("confined", f.path()).await;
        let run = run.expect("run").run;

        let task = sub_agent(&f, &run, "acp-agent").await;

        let error = task.error.unwrap_or_default();
        assert_eq!(error.contains("external ACP agent"), refused, "{error}");
    }
}

#[tokio::test]
async fn an_unusable_backend_fails_the_run_instead_of_using_the_host() {
    let backends = r#"{ "backends": [{ "id": "broken", "kind": "dockerr" }] }"#;
    for backend in ["podmann", "broken", ""] {
        let script = Script::replying();
        let mut job = definition("job");
        job.backend = Some(backend.to_string());
        let f = fixture_in(config_with(vec![job]), Some(&script), backends);

        let finished = f
            .engine
            .run_by_name_to_end("job", f.path())
            .await
            .expect("run");

        assert_eq!(finished.run.outcome, Some(RunOutcome::Error), "{backend}");
        let detail = finished.run.detail.unwrap_or_default();
        assert!(detail.contains(&format!("backend `{backend}`")), "{detail}");
        assert!(script.requests().is_empty(), "{backend}: no agent started");
    }
}

#[tokio::test]
async fn runs_take_no_slot_of_the_background_agent_limit() {
    let script = Script::gated();
    let ids: Vec<String> = (0..5).map(|n| format!("job-{n}")).collect();
    let jobs = ids.iter().map(|id| definition(id)).collect();
    let f = fixture(config_with(jobs), Some(&script));
    assert_eq!(f.manager.max_background(), 4);
    let mut runs = Vec::new();
    for id in &ids {
        runs.push(f.engine.run_manual(id, f.path()).await.expect("run"));
    }
    script.wait_for_requests(ids.len()).await;
    assert_eq!(f.manager.limit_report().await.occupancy, 0);

    // A sub-agent that a run starts has the session of the run as its parent.
    let session = f.run(&runs[0].id).session_id.expect("session");
    let limit = f.manager.max_background();
    for _ in 0..limit {
        f.manager
            .spawn_background(&session, "general", "help", None, f.path(), None)
            .await
            .expect("a free slot");
    }
    assert_eq!(f.manager.running_background_count().await, limit);
    let refused = f
        .manager
        .spawn_background(&session, "general", "help", None, f.path(), None)
        .await;
    assert!(refused.is_err(), "sub-agents of a run are limited");

    script.open_gate();
    for run in &runs {
        assert_eq!(f.ended(&run.id).await.outcome, Some(RunOutcome::Success));
    }
}

/// A turn of an ACP agent is relayed to a program on this computer, whatever
/// the backend of the session.
#[tokio::test]
// The lock keeps the cwd and global config stable for the whole run.
#[allow(clippy::await_holding_lock)]
async fn an_acp_agent_runs_only_on_the_host() {
    let _env = crate::global_env_lock();
    // `by-option` is an agent of the job's folder that is bound to the ACP agent.
    let folder_config = r#"{"agent":{"by-option":{"options":{"acp":"acp-agent"}}}}"#;
    let process_config = r#"{"acp":{"agents":{"acp-agent":{"id":"acp-agent",
        "enabled":true,"command":"/nonexistent/acp-agent"}}}}"#;
    for (agent, backend, refused) in [
        ("acp-agent", "docker", true),
        ("by-option", "docker", true),
        ("by-option", "remote", true),
        ("acp-agent", "local", false),
        ("by-option", "local", false),
    ] {
        let script = Script::replying();
        let mut job = definition("external");
        job.agent = Some(agent.to_string());
        job.backend = Some(backend.to_string());
        let f = fixture_in(config_with(vec![job]), Some(&script), process_config);
        let own = f.path().join(".codemason");
        std::fs::create_dir(&own).expect(".codemason");
        std::fs::write(own.join("codemason.json"), folder_config).expect("folder config");

        let finished = f.engine.run_by_name_to_end("external", f.path()).await;

        let run = finished.expect("run").run;
        assert_eq!(run.outcome, Some(RunOutcome::Error), "{agent} {backend}");
        let detail = run.detail.expect("detail");
        assert_eq!(
            detail.contains("external ACP agent"),
            refused,
            "{agent}: {detail}"
        );
        assert_eq!(detail.contains(backend), refused, "{agent}: {detail}");
        assert_eq!(run.session_id.is_none(), refused, "{agent} {backend}");
        assert_eq!(script.requests(), [] as [String; 0], "no local agent runs");
    }
}

// ---------------------------------------------------------------------------
// Session, prompt and history
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_run_uses_a_session_that_is_not_listed() {
    let script = Script::replying();
    let f = fixture(config_with(vec![definition("job")]), Some(&script));

    let finished = f
        .engine
        .run_by_name_to_end("job", f.path())
        .await
        .expect("run");

    let session = finished.run.session_id.expect("session");
    assert_eq!(
        f.storage.session_kind(&session).expect("kind"),
        Some(SessionKind::ScheduledRun)
    );
    let listed = f.storage.list_sessions_grouped().expect("list");
    assert!(
        listed
            .iter()
            .flat_map(|project| &project.sessions)
            .all(|row| row.id != session)
    );
}

#[tokio::test]
async fn the_payload_reaches_the_prompt() {
    let script = Script::replying();
    let f = fixture(config_with(vec![definition("job")]), Some(&script));

    let started = f
        .engine
        .run_webhook("job", f.path(), "go")
        .await
        .expect("run");
    f.ended(&started.id).await;

    let requests = script.requests();
    assert!(requests[0].contains("run go"), "request: {}", requests[0]);
}

#[tokio::test]
async fn history_is_pruned_to_the_cap() {
    let script = Script::replying();
    let mut config = config_with(vec![definition("job")]);
    config.run_history_cap = 3;
    let f = fixture(config, Some(&script));

    let mut ids = Vec::new();
    for _ in 0..5 {
        let finished = f
            .engine
            .run_by_name_to_end("job", f.path())
            .await
            .expect("run");
        ids.insert(0, finished.run.id);
    }

    let kept = f.engine.list_runs("job", 10).await.expect("list");
    let kept: Vec<_> = kept.into_iter().map(|run| run.id).collect();
    assert_eq!(kept, ids[..3]);
}
