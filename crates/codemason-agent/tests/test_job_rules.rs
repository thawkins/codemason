//! Which rules the workflow run of a scheduled job goes by: the user's and those
//! of the job's folder, never those of the process that runs it.
//!
//! The process works in one folder with rules of its own, the job in another.

// `std::env::set_var` is unsafe in edition 2024.
#![allow(unsafe_code)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use codemason_agent::Config;
use codemason_agent::event::{Event, EventBus};
use codemason_agent::mcp::{McpClient, McpServer, McpStatus, McpToolDef};
use codemason_agent::permission::{PermissionChecker, PermissionDecision};
use codemason_agent::plugin_host::PluginHosts;
use codemason_agent::provider::ProviderRegistry;
use codemason_agent::session::SessionManager;
use codemason_agent::storage::Storage;
use codemason_agent::task::{AgentManager, TaskStatus};
#[cfg(unix)]
use codemason_agent::team::manager::AdoptTeam;
use codemason_agent::team::{
    Mailbox, MailboxMessage, MemberStatus, MessageType, TeamManager, TeamMember, TeamStore,
};
use codemason_agent::tool::create_default_registry;
use codemason_agent::tool::lazy_load::EpochReason;
use codemason_agent::workflow::steps::PromptMode;
use codemason_agent::workflow::{Decided, RunEnd, RunHandle, WorkflowError, WorkflowService};
use codemason_config::{LazyLoadMode, McpServerConfig, tools_lazy_load};
use codemason_storage::{
    JobSource, RunOwner, RunTrigger, ScheduledRun, WorkflowRunStatus, WorkflowStepRow,
    WorkflowStepStatus,
};
use serde_json::{Value, json};
use tokio::sync::broadcast::Receiver;

#[path = "support/processor_fixture.rs"]
mod processor_fixture;
#[path = "support/team_world.rs"]
mod team_world;
#[path = "support/workflow_world.rs"]
mod workflow_world;
use workflow_world::{
    CONFIRMED, ScriptedProvider, ScriptedReply, World, agent, approval, block_on, command,
    eventually, flow, folder, link, scripted, service,
};

/// A command that creates the marker file, and needs permission to.
const MARK: &str = "test -d . && touch marker";
const ENGINE: &str = "engine";
const SECRET: &str = "the text of a file outside the folder";

/// What does the work that the rules decide about.
#[derive(Clone, Copy, Debug)]
enum Worker {
    Command,
    Agent,
    Check,
    SubAgent,
}

const WORKERS: [Worker; 4] = [
    Worker::Command,
    Worker::Agent,
    Worker::Check,
    Worker::SubAgent,
];

/// A user config, a `--config` file and variables that belong to one test.
struct User {
    dir: tempfile::TempDir,
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    yolo: bool,
    lazy: LazyLoadMode,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl User {
    fn new(config: &Value) -> Self {
        let lock = crate::global_env_lock();
        let dir = crate::test_temp_dir().unwrap();
        std::fs::create_dir_all(dir.path().join("codemason")).unwrap();
        std::fs::write(
            dir.path().join("codemason/codemason.json"),
            config.to_string(),
        )
        .unwrap();
        let names = [
            "XDG_CONFIG_HOME",
            "CODEMASON_CONFIG",
            "CODEMASON_CONFIG_CONTENT",
        ];
        let saved = names.map(|name| (name, std::env::var_os(name))).into();
        // SAFETY: changes the process environment under the crate-wide lock,
        // which this value holds until it has restored it.
        unsafe {
            std::env::set_var("XDG_CONFIG_HOME", dir.path());
            std::env::remove_var("CODEMASON_CONFIG");
            std::env::remove_var("CODEMASON_CONFIG_CONTENT");
        }
        Self {
            dir,
            saved,
            yolo: codemason_config::yolo::is_enabled(),
            lazy: tools_lazy_load::mode(),
            _lock: lock,
        }
    }
}

impl Drop for User {
    fn drop(&mut self) {
        Config::set_config_write_target(None);
        codemason_config::yolo::set_enabled(self.yolo);
        tools_lazy_load::set_mode(self.lazy);
        codemason_config::bash_lists::sync_from_config(&Config::default());
        codemason_config::dir_lists::sync_from_config(&Config::default());
        // SAFETY: as in `new`; the lock is released after this.
        unsafe {
            for (name, value) in &self.saved {
                match value {
                    Some(value) => std::env::set_var(name, value),
                    None => std::env::remove_var(name),
                }
            }
        }
    }
}

/// `action` for `what`, whatever it is about.
fn rule(what: &str, action: &str) -> Value {
    json!({ "permission": what, "pattern": "**", "action": action })
}

fn rules(rules: &[Value]) -> Value {
    json!({ "permission": rules })
}

/// The config of a launch folder that allows everything these tests do.
fn allows_all() -> Value {
    rules(&[rule("bash:execute", "allow"), rule("file:read", "allow")])
}

/// A process in a folder of its own that goes by `launch`, and asks a person who
/// refuses everything.
fn process(launch: &Value, replies: Vec<ScriptedReply>) -> World {
    process_of(launch, scripted(replies))
}

/// [`process`] with a model that is `provider`.
fn process_of(launch: &Value, provider: ScriptedProvider) -> World {
    let dir = folder();
    let requests = Arc::clone(&provider.shared_captured);
    let mut providers = ProviderRegistry::new();
    providers.register(Box::new(provider));
    let event_bus = Arc::new(EventBus::new(4096));
    let storage = Arc::new(Storage::open_in_memory().unwrap());
    let sessions = SessionManager::new(Arc::clone(&storage), Arc::clone(&event_bus));
    let config: Config = serde_json::from_value(launch.clone()).unwrap();
    let checker = PermissionChecker::new(config.permission.clone());
    let mut processor = processor_fixture::processor(
        Arc::new(sessions),
        Arc::new(providers),
        Arc::new(create_default_registry()),
        Arc::new(parking_lot::RwLock::new(checker)),
        Arc::clone(&event_bus),
        Some(config),
    );
    processor.stream_config.retry_backoff_secs = 0;
    processor.plugin_hosts = PluginHosts::new(Default::default());
    let processor = Arc::new(processor);
    let manager = AgentManager::new(event_bus, Arc::clone(&processor), 4, 600);
    assert!(processor.agent_manager.set(Arc::new(manager)).is_ok());
    World {
        service: service(&processor, dir.path()),
        processor,
        storage,
        dir,
        requests,
    }
}

/// Refuses every permission prompt from now on.
fn refuse_prompts(w: &World) {
    let bus = Arc::clone(&w.processor.event_bus);
    let mut events = bus.subscribe();
    tokio::spawn(async move {
        while let Ok(event) = events.recv().await {
            if let Event::PermissionRequested {
                session_id,
                request_id,
                ..
            } = event
            {
                bus.publish(Event::PermissionReplied {
                    session_id,
                    request_id,
                    allowed: false,
                    decision: PermissionDecision::Deny,
                });
            }
        }
    });
}

/// The job's folder, with `config` as its own unless that is null.
fn job_folder(config: &Value) -> Arc<tempfile::TempDir> {
    let dir = folder();
    if !config.is_null() {
        write_config(dir.path(), &config.to_string());
    }
    dir
}

fn write_config(folder: &Path, text: &str) -> PathBuf {
    let file = folder.join(".codemason").join("codemason.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, text).unwrap();
    file
}

/// Records a run of the job, as its engine does.
fn record_job_run(w: &World, folder: &Path) -> String {
    let mut run = ScheduledRun::start(
        uuid::Uuid::new_v4().to_string(),
        JobSource::App,
        "job".into(),
        folder.display().to_string(),
        RunTrigger::Manual,
        "local".into(),
    );
    run.workflow = Some("flow".into());
    let now_ms = chrono::Utc::now().timestamp_millis();
    let owner = RunOwner {
        token: ENGINE,
        now_ms,
        stale_before_ms: now_ms - 60_000,
    };
    assert!(w.storage.start_scheduled_run(&run, owner).unwrap());
    run.id
}

fn load(workflow: &Value, folder: &Path) -> codemason_agent::workflow::LoadedWorkflow {
    let dir = folder.join(".codemason").join("workflows");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("flow.json"), workflow.to_string()).unwrap();
    // The tests break the config of the folder or leave agents out of it, which
    // must show in the run and not here.
    let mut config = Config::default();
    for name in ["here", "launch"] {
        config.agent.insert(name.into(), Default::default());
    }
    codemason_agent::workflow::load_workflow("flow", folder, &config).unwrap()
}

/// Starts `workflow` as a job of `folder`.
async fn start_job(w: &World, folder: &Path, workflow: &Value) -> RunHandle {
    let loaded = load(workflow, folder);
    let job_run = record_job_run(w, folder);
    service(&w.processor, folder)
        .start_for_job(&loaded, Default::default(), &job_run, ENGINE)
        .await
        .unwrap()
        .expect("the engine owns the run")
}

/// Waits until the run has completed or failed.
async fn finishes(handle: RunHandle) {
    let end = handle.wait().await;
    let ended = matches!(end, RunEnd::Completed | RunEnd::Failed { .. });
    assert!(ended, "{end:?}");
}

fn call(name: &'static str, args: &Value) -> ScriptedReply {
    ScriptedReply::ToolCallNamed {
        name,
        args: args.to_string(),
    }
}

/// The replies of a model that makes `worker` do `call`.
fn replies(worker: Worker, call_: ScriptedReply) -> Vec<ScriptedReply> {
    let sub = json!({ "agent": "general", "task": "go", "model": "ollama/qwen3:latest" });
    match worker {
        Worker::Command => Vec::new(),
        Worker::Agent => vec![call_, ScriptedReply::TextOnly("done")],
        Worker::Check => vec![call_, ScriptedReply::TextOnly(CONFIRMED)],
        Worker::SubAgent => vec![
            call("new_agent", &sub),
            call_,
            ScriptedReply::TextOnly("done"),
        ],
    }
}

/// A workflow of the one step `it`, which `worker` does.
fn one_step(worker: Worker, run: &str) -> Value {
    let step = match worker {
        Worker::Command => command(run),
        Worker::Agent | Worker::SubAgent => agent(),
        Worker::Check => json!({ "type": "check", "role": "builder", "prompt": "ok?" }),
    };
    flow(json!({ "it": step }), json!([]))
}

/// Has `worker` create the marker as a job's run in `folder`.
///
/// Returns whether it did, and the step.
async fn marks(w: &World, folder: &Path, worker: Worker) -> (bool, WorkflowStepRow) {
    refuse_prompts(w);
    let handle = start_job(w, folder, &one_step(worker, MARK)).await;
    let run = handle.run_id.clone();
    finishes(handle).await;
    if !matches!(worker, Worker::Command) {
        // Otherwise a missing marker would say nothing about the rules.
        let asked = w.request_count();
        assert!(asked > 1, "{worker:?} asked the model {asked} times");
    }
    let step = w.attempts(&run, "it").pop().unwrap();
    (folder.join("marker").exists(), step)
}

/// A process that goes by `launch`, whose model lets `worker` run [`MARK`].
fn marking(launch: &Value, worker: Worker) -> World {
    process(
        launch,
        replies(worker, call("Bash", &json!({ "command": MARK }))),
    )
}

fn prompts(events: &mut Receiver<Event>) -> usize {
    std::iter::from_fn(|| events.try_recv().ok())
        .filter(|event| matches!(event, Event::PermissionRequested { .. }))
        .count()
}

/// A session that was deleted may have been one of a job, whose rules are not those
/// of the process.
#[test]
fn a_session_that_is_gone_gets_no_rules_of_the_process() {
    let _user = User::new(&json!({}));
    let w = process(&allows_all(), Vec::new());
    let sessions = &w.processor.session_manager;
    let session = sessions.create_session(w.dir.path().to_path_buf()).unwrap();
    block_on(async {
        let rules = w.processor.job_rules(&session.id).await;
        assert!(rules.unwrap().is_none(), "no job started it");

        sessions.delete_session(&session.id).unwrap();

        let refused = w.processor.job_rules(&session.id).await.unwrap_err();
        assert!(refused.to_string().contains("does not exist"), "{refused}");
    });
}

#[test]
fn the_deny_rule_of_its_folder_holds() {
    let _user = User::new(&allows_all());
    block_on(async {
        for worker in WORKERS {
            let w = marking(&allows_all(), worker);
            let free = job_folder(&Value::Null);
            let (marked, step) = marks(&w, free.path(), worker).await;
            assert!(marked, "without a deny rule {worker:?} works: {step:?}");

            let w = marking(&allows_all(), worker);
            let denied = job_folder(&rules(&[rule("bash:execute", "deny")]));
            let (marked, step) = marks(&w, denied.path(), worker).await;
            assert!(!marked, "{worker:?}: {step:?}");
        }
    });
}

#[test]
fn the_allow_rule_of_the_launch_folder_does_not_count() {
    let _user = User::new(&json!({}));
    block_on(async {
        let w = marking(&allows_all(), Worker::Command);
        let (marked, step) = marks(&w, job_folder(&json!({})).path(), Worker::Command).await;
        assert!(!marked, "{step:?}");
        assert_eq!(step.exit.as_deref(), Some("failed"));

        // An agent of a step may write without a rule, but not read elsewhere.
        for worker in [Worker::Agent, Worker::Check, Worker::SubAgent] {
            let outside = folder();
            let file = outside.path().join("file.txt");
            std::fs::write(&file, SECRET).unwrap();
            let read = call("Read", &json!({ "path": file.display().to_string() }));
            let w = process(&allows_all(), replies(worker, read));
            let mut events = w.events();
            marks(&w, job_folder(&json!({})).path(), worker).await;
            assert_eq!(prompts(&mut events), 1, "{worker:?} has no rule for it");
            let seen = (0..w.request_count()).any(|i| w.request(i).contains(SECRET));
            assert!(!seen, "{worker:?} read the file");
        }
    });
}

/// Whoever makes such a job is told so: only a command step needs a rule that
/// allows it (`it_never_asks`), an agent is held back by one that denies
/// (`the_deny_rule_of_its_folder_holds`).
#[test]
fn an_agent_runs_a_command_without_a_rule() {
    let _user = User::new(&json!({}));
    block_on(async {
        for worker in [Worker::Agent, Worker::Check, Worker::SubAgent] {
            let w = marking(&json!({}), worker);
            let mut events = w.events();
            let (marked, step) = marks(&w, job_folder(&json!({})).path(), worker).await;
            assert!(marked, "{worker:?}: {step:?}");
            assert_eq!(prompts(&mut events), 0, "{worker:?}");
        }
    });
}

#[test]
fn a_folder_without_config_has_the_rules_of_the_user() {
    let _user = User::new(&rules(&[rule("bash:execute", "deny")]));
    block_on(async {
        for worker in WORKERS {
            let w = marking(&allows_all(), worker);
            let job = job_folder(&Value::Null);
            let (marked, step) = marks(&w, job.path(), worker).await;
            assert!(!marked, "{worker:?}: {step:?}");
            assert!(!job.path().join(".codemason/codemason.json").exists());
        }
    });
}

#[test]
fn the_agent_rules_of_the_launch_folder_do_not_count() {
    let _user = User::new(&allows_all());
    let mut launch = allows_all();
    launch["agent"] = json!({
        "general": { "permission": [rule("bash:execute", "deny")] },
    });
    block_on(async {
        for worker in [Worker::Agent, Worker::Check, Worker::SubAgent] {
            let w = marking(&launch, worker);
            let job = job_folder(&Value::Null);
            let (marked, step) = marks(&w, job.path(), worker).await;
            assert!(marked, "{worker:?}: {step:?}");
        }
    });
}

#[test]
fn an_always_answer_does_not_count() {
    let _user = User::new(&json!({}));
    block_on(async {
        let w = marking(&json!({}), Worker::Command);
        let checker = Arc::clone(&w.processor.permission_checker);
        checker.write().record_always("bash:execute", "test");
        checker.write().record_always("bash:execute", "touch");
        let (marked, step) = marks(&w, job_folder(&json!({})).path(), Worker::Command).await;
        assert!(!marked, "{step:?}");

        // It does for a run that a person started.
        let handle = w.start(&one_step(Worker::Command, MARK)).await;
        finishes(handle).await;
        assert!(w.path("marker").exists());
    });
}

#[test]
fn a_config_file_from_the_command_line_does_not_count() {
    let user = User::new(&json!({
        "permission": [rule("bash:execute", "allow")],
        "bash": { "denylist": ["marker-no"] },
        "dirs": { "denylist": ["**/private/**"] },
    }));
    // What `--config` leaves in force in the process.
    let explicit = json!({
        "permission": allows_all()["permission"],
        "bash": { "allowlist": ["curl"] },
        "dirs": { "allowlist": ["**"] },
    });
    let file = user.dir.path().join("explicit.json");
    std::fs::write(&file, explicit.to_string()).unwrap();
    Config::set_config_write_target(Some(file));
    let in_force: Config = serde_json::from_value(explicit.clone()).unwrap();
    codemason_config::bash_lists::sync_from_config(&in_force);
    codemason_config::dir_lists::sync_from_config(&in_force);
    block_on(async {
        let job = job_folder(&json!({}));
        // `curl` is banned unless a list allows it, and only the file does.
        for denied in ["touch marker-no", "curl --version && touch marker"] {
            let w = process(&explicit, Vec::new());
            let step = one_step(Worker::Command, denied);
            let handle = start_job(&w, job.path(), &step).await;
            let run = handle.run_id.clone();
            handle.wait().await;
            let step = w.attempts(&run, "it").pop().unwrap();
            assert_eq!(step.exit.as_deref(), Some("failed"), "{denied}: {step:?}");

            let bash = call("Bash", &json!({ "command": denied }));
            let w = process(&explicit, replies(Worker::Agent, bash));
            finishes(start_job(&w, job.path(), &one_step(Worker::Agent, "")).await).await;
            assert!(w.request_count() > 1, "{denied}: the agent got no answer");
        }
        assert!(!job.path().join("marker-no").exists());
        assert!(!job.path().join("marker").exists());

        // The folders too: that list decides before any rule.
        let private = job.path().join("private");
        std::fs::create_dir_all(&private).unwrap();
        std::fs::write(private.join("file.txt"), SECRET).unwrap();
        let path = private.join("file.txt").display().to_string();
        let read = call("Read", &json!({ "path": path }));
        let w = process(&explicit, replies(Worker::Agent, read));
        marks(&w, job.path(), Worker::Agent).await;
        assert!((0..w.request_count()).all(|i| !w.request(i).contains(SECRET)));
    });
}

#[test]
fn a_sub_agent_that_outlives_its_run_keeps_the_rules() {
    let _user = User::new(&allows_all());
    block_on(async {
        let bash = || call("Bash", &json!({ "command": MARK }));
        let done = || ScriptedReply::TextOnly("done");
        let w = process(
            &allows_all(),
            vec![done(), bash(), done(), done(), bash(), done()],
        );
        let job = job_folder(&rules(&[rule("bash:execute", "deny")]));
        let handle = start_job(&w, job.path(), &one_step(Worker::Agent, "")).await;
        let run = handle.run_id.clone();
        finishes(handle).await;
        assert!(w.run(&run).status.is_final());

        let above = w.attempts(&run, "it").pop().unwrap().session_id.unwrap();
        let manager = w.processor.agent_manager.get().unwrap();
        let model = Some("ollama/qwen3:latest");
        for detached in [false, true] {
            let before = w.request_count();
            let spawned = if detached {
                manager
                    .spawn_detached(&above, "general", "go", model, job.path(), None)
                    .await
            } else {
                manager
                    .spawn_background(&above, "general", "go", model, job.path(), None)
                    .await
            };
            let id = spawned.unwrap().id;
            while let Some(task) = manager.get_task(&id).await
                && task.status == TaskStatus::Running
            {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            let refused = |i| w.request(i).contains("Permission denied");
            assert!((before..w.request_count()).any(refused), "{detached}");
        }
        assert!(!job.path().join("marker").exists());
    });
}

#[test]
fn a_broken_config_in_the_folder_fails_the_step() {
    let _user = User::new(&allows_all());
    block_on(async {
        for worker in [Worker::Command, Worker::Agent, Worker::Check] {
            let w = marking(&allows_all(), worker);
            let job = job_folder(&Value::Null);
            let file = write_config(job.path(), "{ not json");
            let handle = start_job(&w, job.path(), &one_step(worker, MARK)).await;
            let run = handle.run_id.clone();
            finishes(handle).await;
            let step = w.attempts(&run, "it").pop().unwrap();
            assert_eq!(step.status, WorkflowStepStatus::Finished);
            let reason = step.reason.unwrap();
            let file = file.display().to_string();
            assert!(reason.contains(&file), "{worker:?}: {reason}");
            assert_eq!(w.request_count(), 0);
            assert!(!job.path().join("marker").exists());

            // Nor does anything else in that session go on.
            let manager = w.processor.agent_manager.get().unwrap();
            let above = &w.run(&run).run_session_id;
            let model = Some("ollama/qwen3:latest");
            let spawned = manager
                .spawn_background(above, "general", "go", model, job.path(), None)
                .await;
            assert!(format!("{:#}", spawned.unwrap_err()).contains(&file));
            let turn = w.processor.process_message(
                above,
                "go",
                &codemason_agent::agent::builtin_agents()[0],
                Arc::default(),
            );
            assert!(format!("{:#}", turn.await.unwrap_err()).contains(&file));
            assert_eq!(w.request_count(), 0);
        }
    });
}

#[test]
fn agents_of_its_folder_are_found() {
    let _user = User::new(&json!({}));
    let named = |name: &str| {
        let about = json!({ "prompt": format!("I am {name}."), "mode": "subagent" });
        json!({ "agent": { name: about } })
    };
    block_on(async {
        for (name, found) in [("here", true), ("launch", false)] {
            let w = process(&named("launch"), Vec::new());
            let job = job_folder(&named("here"));
            let mut workflow = one_step(Worker::Agent, "");
            workflow["roles"]["builder"]["agent"] = json!(name);
            let handle = start_job(&w, job.path(), &workflow).await;
            let run = handle.run_id.clone();
            handle.wait().await;
            let step = w.attempts(&run, "it").pop().unwrap();
            let exit = if found { "done" } else { "failed" };
            assert_eq!(step.exit.as_deref(), Some(exit), "{name}: {step:?}");
            assert_eq!(w.request_count() > 0, found);
            if found {
                let request = format!("{:?}", w.requests.lock().unwrap()[0]);
                assert!(request.contains("I am here."), "{request}");
            }
        }
    });
}

#[test]
fn it_never_asks() {
    let _user = User::new(&json!({}));
    block_on(async {
        let w = process(&json!({}), Vec::new());
        let mut events = w.events();
        let job = job_folder(&json!({}));
        let jobs = service(&w.processor, job.path());
        let last = |run: &str| w.attempts(run, "it").pop().unwrap();

        let handle = start_job(&w, job.path(), &one_step(Worker::Command, MARK)).await;
        let run = handle.run_id.clone();
        handle.wait().await;
        assert_eq!(last(&run).exit.as_deref(), Some("failed"));

        let steps = json!({ "ask": approval(), "it": command(MARK) });
        let gated = flow(steps, json!([link("ask", "approved", "it")]));
        let waits = async |workflow: &Value| {
            let handle = start_job(&w, job.path(), workflow).await;
            let run = handle.run_id.clone();
            assert_eq!(handle.wait().await, RunEnd::Waiting);
            run
        };
        let run = waits(&gated).await;
        let decided = jobs
            .decide(&run, Some("ask"), None, true, "", PromptMode::Ask)
            .await;
        let Decided::Continued(handle) = decided.unwrap() else {
            panic!("this process continues it");
        };
        handle.wait().await;
        assert_eq!(last(&run).exit.as_deref(), Some("failed"));

        // Answered while its runner was gone, so it needs a resume.
        let run = waits(&gated).await;
        w.take_over(&run, "gone", 0);
        let decided = jobs
            .decide(&run, Some("ask"), None, true, "", PromptMode::Ask)
            .await;
        assert!(matches!(decided.unwrap(), Decided::NeedsResume));
        let handle = jobs.resume(&run, PromptMode::Ask).await.unwrap();
        handle.wait().await;
        assert_eq!(last(&run).exit.as_deref(), Some("failed"));

        assert_eq!(prompts(&mut events), 0);
        assert!(!job.path().join("marker").exists());
    });
}

#[test]
fn yolo_runs_the_command() {
    let _user = User::new(&json!({}));
    codemason_config::yolo::set_enabled(true);
    block_on(async {
        let w = marking(&json!({}), Worker::Command);
        let (marked, step) = marks(&w, job_folder(&json!({})).path(), Worker::Command).await;
        assert!(marked, "{step:?}");
    });
}

#[test]
fn only_a_service_for_jobs_continues_it_from_another_folder() {
    let _user = User::new(&json!({}));
    block_on(async {
        let w = process(&json!({}), Vec::new());
        let waiting = flow(json!({ "ask": approval() }), json!([]));
        let job = job_folder(&json!({}));
        let handle = start_job(&w, job.path(), &waiting).await;
        let run = handle.run_id.clone();
        assert_eq!(handle.wait().await, RunEnd::Waiting);
        let other = job_folder(&json!({}));
        let by_hand = service(&w.processor, other.path())
            .start(
                &load(&waiting, other.path()),
                Default::default(),
                None,
                PromptMode::Never,
            )
            .await
            .unwrap();
        let hand = by_hand.run_id.clone();
        assert_eq!(by_hand.wait().await, RunEnd::Waiting);

        let yes = async |service: &WorkflowService, run: &str| {
            service
                .decide(run, None, None, true, "", PromptMode::Never)
                .await
        };
        let refused = |decided| matches!(decided, Err(WorkflowError::Refused(_)));
        assert!(!w.service.may_continue(&w.run(&run)));
        assert!(refused(yes(&w.service, &run).await));

        let jobs = service(&w.processor, w.dir.path()).with_job_runs_of_any_folder();
        assert!(!jobs.may_continue(&w.run(&hand)));
        assert!(refused(yes(&jobs, &hand).await));
        assert!(jobs.may_continue(&w.run(&run)));
        let Decided::Continued(handle) = yes(&jobs, &run).await.unwrap() else {
            panic!("this process continues it");
        };
        handle.wait().await;
        assert_eq!(w.run(&run).status, WorkflowRunStatus::Completed);
    });
}

#[test]
fn a_lost_job_run_starts_nothing() {
    let _user = User::new(&json!({}));
    block_on(async {
        let w = process(&json!({}), Vec::new());
        let job = job_folder(&json!({}));
        let loaded = load(&one_step(Worker::Command, MARK), job.path());
        let job_run = record_job_run(&w, job.path());
        let started = service(&w.processor, job.path())
            .start_for_job(&loaded, Default::default(), &job_run, "another engine")
            .await;
        assert!(started.unwrap().is_none());
        assert_eq!(w.storage.workflow_runs(9).unwrap(), []);
        let conn = w.storage.conn_lock_for_test().unwrap();
        let sessions = conn.query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0));
        assert_eq!(sessions, Ok(0), "its session is removed");
    });
}

#[test]
fn a_workflow_started_by_hand_keeps_its_rules() {
    let _user = User::new(&rules(&[rule("bash:execute", "deny")]));
    block_on(async {
        for worker in WORKERS {
            let w = marking(&allows_all(), worker);
            refuse_prompts(&w);
            // The launch folder, so nothing says whose rules these are but the run.
            let handle = w.start(&one_step(worker, MARK)).await;
            let run = handle.run_id.clone();
            finishes(handle).await;
            let session = w.run(&run).run_session_id;
            assert!(w.processor.job_rules(&session).await.unwrap().is_none());
            assert!(w.path("marker").exists(), "{worker:?}: {:?}", w.steps(&run));
        }
    });
}

#[test]
fn a_teammate_of_its_agent_is_the_one_of_its_folder() {
    let _user = User::new(&json!({}));
    let about = |text: &str| json!({ "agent": { "general": { "prompt": text } } });
    block_on(async {
        let w = process(&about("I am of the launch folder."), Vec::new());
        let job = job_folder(&about("I am of the job."));
        let handle = start_job(&w, job.path(), &one_step(Worker::Agent, "")).await;
        let run = handle.run_id.clone();
        handle.wait().await;
        let before = w.request_count();
        let lead = w.run(&run).run_session_id;

        let store = TeamStore::create("job-team", &lead, job.path(), true).unwrap();
        let team_dir = store.dir.clone();
        drop(store);
        let manager = TeamManager::into_arc(TeamManager::new(
            "job-team",
            &lead,
            team_dir,
            Arc::clone(&w.processor),
            Arc::clone(&w.processor.event_bus),
        ));
        let model = codemason_agent::agent::ModelRef {
            provider_id: "ollama".into(),
            model_id: "qwen3:latest".into(),
        };
        let spawn = async |name: &str| {
            manager
                .spawn_teammate_internal(name, "general", "go", Some(&model), None, job.path())
                .await
        };
        spawn("al").await.unwrap();
        eventually("the teammate asks the model", || w.request_count() > before).await;
        let request = format!("{:?}", w.requests.lock().unwrap()[before]);
        assert!(request.contains("I am of the job."), "{request}");

        let file = write_config(job.path(), "{ not json");
        let error = format!("{:#}", spawn("bo").await.unwrap_err());
        assert!(error.contains(&file.display().to_string()), "{error}");
    });
}

/// Has the teammate of a Team step create the marker as a job's run in `folder`, in
/// a process that allows everything. Returns whether it did, and the questions asked.
async fn teammate_marks(folder: &Path) -> (bool, usize) {
    let script = team_world::Script {
        leader: vec![team_world::wait()],
        teammates: vec![("al", vec![call("Bash", &json!({ "command": MARK }))])],
        ..Default::default()
    };
    let w = process_of(&allows_all(), script.provider());
    let mut events = w.events();
    team_world::blueprint_in(folder, &json!([]), &json!([team_world::member("al", None)]));
    let handle = start_job(&w, folder, &team_world::workflow(&json!({}))).await;
    let run = handle.run_id.clone();
    finishes(handle).await;
    let step = w.attempts(&run, "team").pop().unwrap();
    assert_eq!(step.exit.as_deref(), Some("done"), "{:?}", step.reason);
    // The leader and the teammate, twice each: the call was made.
    assert!(w.request_count() >= 4, "{}", w.request_count());
    (folder.join("marker").exists(), prompts(&mut events))
}

#[test]
fn a_teammate_of_a_team_step_goes_by_the_rules_of_its_folder() {
    let _user = User::new(&json!({}));
    block_on(async {
        let free = job_folder(&allows_all());
        assert_eq!(teammate_marks(free.path()).await, (true, 0));
        let denied = job_folder(&rules(&[rule("bash:execute", "deny")]));
        assert_eq!(teammate_marks(denied.path()).await, (false, 0));
    });
}

/// As `an_agent_runs_a_command_without_a_rule` has it for any agent.
#[test]
fn a_teammate_of_a_team_step_asks_nothing() {
    let _user = User::new(&json!({}));
    block_on(async {
        let asks = job_folder(&rules(&[rule("bash:execute", "ask")]));
        assert_eq!(teammate_marks(asks.path()).await, (true, 0));
    });
}

#[test]
fn a_sandbox_gets_ready_by_its_lists() {
    let user = User::new(&json!({}));
    let cluster = json!({
        "permission": allows_all()["permission"],
        "execution_backend": "far",
        "backends": [{
            "id": "far",
            "name": "far",
            "kind": "kubernetes",
            "image": "alpine",
            "kubernetes": {
                "context": "none",
                "namespace": "none",
                "kubeconfig": user.dir.path().join("missing").display().to_string(),
            },
        }],
    });
    std::fs::write(
        user.dir.path().join("codemason/codemason.json"),
        cluster.to_string(),
    )
    .unwrap();
    let lists = json!({ "bash": { "allowlist": ["curl"], "denylist": ["marker-no"] } });
    codemason_config::bash_lists::sync_from_config(&serde_json::from_value(lists).unwrap());
    block_on(async {
        // Whether the command reaches the cluster, which does not exist.
        for (run, reaches) in [("touch marker-no", true), ("curl --version", false)] {
            let w = process(&json!({}), Vec::new());
            let job = job_folder(&json!({}));
            let handle = start_job(&w, job.path(), &one_step(Worker::Command, run)).await;
            let id = handle.run_id.clone();
            handle.wait().await;
            let reason = w.attempts(&id, "it").pop().unwrap().reason.unwrap();
            let refused = reason.contains("rejected by the 7-layer validator");
            assert_eq!(!refused, reaches, "{run}: {reason}");
        }
    });
}

#[test]
fn a_team_of_that_name_in_another_folder_is_not_its_team() {
    let _user = User::new(&rules(&[rule("team:manage", "allow")]));
    block_on(async {
        for taken in [false, true] {
            let spawn = json!({
                "team_name": "review",
                "teammate_name": "al",
                "agent_type": "general",
                "prompt": "go",
            });
            let w = process(
                &json!({}),
                vec![call("team_spawn", &spawn), ScriptedReply::TextOnly("done")],
            );
            refuse_prompts(&w);
            let job = job_folder(&json!({}));
            let handle = start_job(&w, job.path(), &one_step(Worker::Command, "true")).await;
            let run = handle.run_id.clone();
            handle.wait().await;
            let lead = w.run(&run).run_session_id;
            // Without it the team would go to a folder above.
            std::fs::create_dir_all(w.path(".codemason")).unwrap();
            let of_job = TeamStore::create("review", &lead, job.path(), true).unwrap();

            let sessions = &w.processor.session_manager;
            let other = sessions.create_session(w.dir.path().to_path_buf()).unwrap();
            let of_other = TeamStore::create("review", &other.id, w.dir.path(), true).unwrap();
            if taken {
                let manager = TeamManager::into_arc(TeamManager::new(
                    "review",
                    &other.id,
                    of_other.dir.clone(),
                    Arc::clone(&w.processor),
                    Arc::clone(&w.processor.event_bus),
                ));
                assert!(w.processor.team_managers.bind(manager).is_ok());
            }

            let agents = codemason_agent::agent::builtin_agents();
            let leader = agents.iter().find(|known| known.name == "team-leader");
            let mut leader = codemason_agent::agent::AgentInfo::clone(leader.unwrap());
            leader.model = Some(codemason_agent::agent::ModelRef {
                provider_id: "ollama".into(),
                model_id: "qwen3:latest".into(),
            });
            let turn = w
                .processor
                .process_message(&lead, "go", &leader, Arc::default());
            turn.await.unwrap();
            let members = |dir: &Path| TeamStore::load(dir).unwrap().config.members.len();
            assert_eq!(members(&of_other.dir), 0, "{taken}");
            assert_eq!(members(&of_job.dir), usize::from(!taken), "{taken}");
            if taken {
                let answer = w.request(1);
                assert!(answer.contains("another team named 'review'"), "{answer}");
                let bound = w.processor.team_managers.get("review").unwrap();
                assert_eq!(bound.lead_session_id, other.id, "it is left alone");
            }
        }
    });
}

/// A manager that `lead` has for the team in `dir`.
fn manager_of(w: &World, lead: &str, dir: &Path) -> Arc<TeamManager> {
    TeamManager::into_arc(TeamManager::new(
        "review",
        lead,
        dir.to_path_buf(),
        Arc::clone(&w.processor),
        Arc::clone(&w.processor.event_bus),
    ))
}

/// The model that the scripted provider answers for.
fn scripted_model() -> codemason_agent::agent::ModelRef {
    codemason_agent::agent::ModelRef {
        provider_id: "ollama".into(),
        model_id: "qwen3:latest".into(),
    }
}

/// The session of a job's run that has ended, to lead a team.
async fn lead_of_job(w: &World, folder: &Path) -> String {
    let handle = start_job(w, folder, &one_step(Worker::Command, "true")).await;
    let run = handle.run_id.clone();
    handle.wait().await;
    w.run(&run).run_session_id
}

#[test]
fn a_team_that_is_created_again_has_a_runtime_of_its_own() {
    let allow = rules(&[rule("team:manage", "allow")]);
    let _user = User::new(&allow);
    block_on(async {
        let cleanup = json!({ "team_name": "review" });
        let create = json!({ "blueprint": "none", "name": "review", "context": "it" });
        let spawn = json!({
            "team_name": "review",
            "teammate_name": "al",
            "agent_type": "general",
            "prompt": "go",
        });
        let w = process(
            &allow,
            vec![
                call("team_cleanup", &cleanup),
                ScriptedReply::TextOnly("done"),
                call("team_create", &create),
                call("team_spawn", &spawn),
                ScriptedReply::TextOnly("done"),
            ],
        );
        refuse_prompts(&w);
        let job = job_folder(&json!({}));
        let sessions = &w.processor.session_manager;
        let chat = sessions.create_session(job.path().to_path_buf()).unwrap();
        let first = TeamStore::create("review", &chat.id, job.path(), true).unwrap();
        let manager = manager_of(&w, &chat.id, &first.dir);
        assert!(w.processor.team_managers.bind(manager).is_ok());

        let turn = async |session: &str, agent: &str| {
            let agents = codemason_agent::agent::builtin_agents();
            let agent = agents.iter().find(|known| known.name == agent).unwrap();
            let mut agent = codemason_agent::agent::AgentInfo::clone(agent);
            agent.model = Some(scripted_model());
            let turn = w
                .processor
                .process_message(session, "go", &agent, Arc::default());
            turn.await.unwrap();
        };
        turn(&chat.id, "general").await;
        assert!(!first.dir.exists(), "the chat has ended its team");

        let lead = lead_of_job(&w, job.path()).await;
        turn(&lead, "team-leader").await;
        let second = TeamStore::load(&first.dir).unwrap();
        assert_eq!(second.config.lead_session_id, lead);
        let member = second.config.member_by_name("al").expect("a teammate");
        let session = member.session_id.as_deref().expect("its session");
        let session = sessions.get_session(session).unwrap().unwrap();
        assert_eq!(session.parent_id.as_deref(), Some(lead.as_str()));
    });
}

/// The team gets another lead right after a manager looked whose it is. The manager
/// was not refused, so it is that of the old lead, not of a team it never had.
#[cfg(unix)]
#[test]
fn the_lead_of_a_team_is_read_once() {
    let _user = User::new(&json!({}));
    let w = process(&json!({}), Vec::new());
    let folder = job_folder(&json!({}));
    let team = TeamStore::create("review", "old", folder.path(), true).unwrap();
    let config = team.dir.join("config.json");
    let of_old = std::fs::read_to_string(&config).unwrap();
    let next = team.dir.join("next.json");
    std::fs::write(&next, of_old.replace("\"old\"", "\"new\"")).unwrap();
    // The first reader gets the config from a pipe. By then another file is there.
    std::fs::remove_file(&config).unwrap();
    let made = std::process::Command::new("mkfifo").arg(&config).status();
    assert!(made.unwrap().success());
    let path = config.clone();
    let writer = std::thread::spawn(move || {
        let mut pipe = std::fs::File::create(&path).unwrap();
        std::fs::rename(&next, &path).unwrap();
        std::io::Write::write_all(&mut pipe, of_old.as_bytes()).unwrap();
    });

    let manager = TeamManager::try_new(
        "review",
        "old",
        team.dir.clone(),
        Arc::clone(&w.processor),
        Arc::clone(&w.processor.event_bus),
        AdoptTeam::Refuse,
    );
    writer.join().unwrap();
    let manager = manager.expect("the team was its own");
    let now = TeamStore::load(&team.dir).unwrap();
    assert_eq!(now.config.lead_session_id, "new");
    assert!(!manager.team_is_live(), "it is the team of another lead");
}

#[test]
fn the_old_runtime_of_a_team_adds_nobody_to_the_new_one() {
    let _user = User::new(&json!({}));
    block_on(async {
        let w = process(&json!({}), Vec::new());
        let job = job_folder(&json!({}));
        let sessions = &w.processor.session_manager;
        let chat = sessions.create_session(job.path().to_path_buf()).unwrap();
        let first = TeamStore::create("review", &chat.id, job.path(), true).unwrap();
        let old = manager_of(&w, &chat.id, &first.dir);
        std::fs::remove_dir_all(&first.dir).unwrap();
        let lead = lead_of_job(&w, job.path()).await;
        TeamStore::create("review", &lead, job.path(), true).unwrap();

        let model = scripted_model();
        let spawned = old
            .spawn_teammate_internal("al", "general", "go", Some(&model), None, job.path())
            .await;
        let error = spawned.unwrap_err().to_string();
        assert!(error.contains("another session"), "{error}");
        let team = TeamStore::load(&first.dir).unwrap();
        assert!(team.config.members.is_empty());
    });
}

#[test]
fn an_old_teammate_does_no_work_of_the_new_team() {
    let _user = User::new(&json!({}));
    block_on(async {
        // The team is replaced while the teammate waits, or during its turn.
        for in_turn in [false, true] {
            let wait = "touch marker; while test ! -e go; do sleep 0.1; done";
            let mut replies = vec![ScriptedReply::TextOnly("done")];
            if in_turn {
                replies.insert(0, call("bash", &json!({ "command": wait })));
            }
            let w = process(&json!({}), replies);
            let job = job_folder(&json!({}));
            let sessions = &w.processor.session_manager;
            let chat = sessions.create_session(job.path().to_path_buf()).unwrap();
            let first = TeamStore::create("review", &chat.id, job.path(), true).unwrap();
            let dir = first.dir.clone();
            let old = manager_of(&w, &chat.id, &dir);
            let model = scripted_model();
            let id = old
                .spawn_teammate_internal("al", "general", "go", Some(&model), None, job.path())
                .await
                .unwrap();
            let status = || {
                let team = TeamStore::load(&dir).unwrap();
                team.config.member_by_id(&id).unwrap().status
            };
            if in_turn {
                let started = || job.path().join("marker").exists();
                eventually("its turn runs", started).await;
            } else {
                eventually("the teammate waits", || status() == MemberStatus::Idle).await;
            }

            std::fs::remove_dir_all(&dir).unwrap();
            let mut second = TeamStore::create("review", "lead-of-job", job.path(), true).unwrap();
            let mut member = TeamMember::new("al", &id, "general");
            member.status = MemberStatus::Working;
            member.session_id = Some("of-job".into());
            second.add_member(member).unwrap();
            let before = w.request_count();
            if in_turn {
                std::fs::write(job.path().join("go"), "").unwrap();
            } else {
                let mail = MailboxMessage::new("lead", &id, MessageType::Message, "work")
                    .with_sender_session("lead-of-job");
                Mailbox::open(&dir, &id).unwrap().push(mail).unwrap();
            }
            eventually("it ends", || !old.has_live_agent_loop(&id)).await;
            if !in_turn {
                assert_eq!(w.request_count(), before);
            }
            assert_eq!(status(), MemberStatus::Working, "{in_turn}");
        }
    });
}

/// A server that is started with `arg`.
fn mcp_server(arg: &str) -> Value {
    json!({ "command": "server", "args": [arg] })
}

/// Connects the process to servers that each offer the tool `look`.
async fn connect(w: &World, servers: &[(&str, Value)]) {
    let mut client = McpClient::new();
    for (id, config) in servers {
        let config: McpServerConfig = serde_json::from_value(config.clone()).unwrap();
        client.push_server_for_tests(McpServer {
            id: (*id).into(),
            config,
            status: McpStatus::Connected,
            tools: vec![McpToolDef {
                name: "look".into(),
                description: "Looks".into(),
                parameters: json!({ "type": "object", "properties": {} }),
            }],
        });
    }
    let client = Arc::new(tokio::sync::RwLock::new(client));
    w.processor.set_mcp_client(client).await;
}

/// The tools of servers and plugins in the `index`th request to the model.
fn offered(w: &World, index: usize) -> Vec<String> {
    let requests = w.requests.lock().unwrap();
    let names = requests[index].tools.iter().map(|tool| tool.name.clone());
    names
        .filter(|name| name.starts_with("mcp_") || name.starts_with("plugin_"))
        .collect()
}

/// The user's servers, and those of the process with one more, one that is
/// started in another way, and one that the user has switched off.
fn servers() -> (Value, [(&'static str, Value); 4]) {
    let mut off = mcp_server("a");
    off["disabled"] = json!(true);
    let own = json!({
        "permission": allows_all()["permission"],
        "mcp": { "mine": mcp_server("a"), "changed": mcp_server("a"), "off": off },
    });
    let running = [
        ("mine", mcp_server("a")),
        ("changed", mcp_server("b")),
        ("off", mcp_server("a")),
        ("foreign", mcp_server("a")),
    ];
    (own, running)
}

#[test]
fn it_gets_no_tools_of_servers_that_only_the_process_has() {
    let (own, running) = servers();
    let _user = User::new(&own);
    tools_lazy_load::set_mode(LazyLoadMode::Off);
    block_on(async {
        for worker in [Worker::Agent, Worker::Check, Worker::SubAgent] {
            for (tool, there) in [
                ("mcp_mine_look", true),
                ("mcp_changed_look", false),
                ("mcp_off_look", false),
                ("mcp_foreign_look", false),
            ] {
                let w = process(&json!({}), replies(worker, call(tool, &json!({}))));
                connect(&w, &running).await;
                let job = job_folder(&json!({}));
                finishes(start_job(&w, job.path(), &one_step(worker, "")).await).await;
                assert!(w.request_count() > 1);
                for i in 0..w.request_count() {
                    assert_eq!(offered(&w, i), ["mcp_mine_look"], "{worker:?}");
                }
                // The servers do not run, so a call that gets to one fails there.
                let called = (0..w.request_count()).any(|i| w.request(i).contains("not connected"));
                assert_eq!(called, there, "{worker:?} {tool}");
            }
        }

        // A run that a person started has them all.
        let w = process(&json!({}), vec![ScriptedReply::TextOnly("done")]);
        connect(&w, &running).await;
        finishes(w.start(&one_step(Worker::Agent, "")).await).await;
        assert_eq!(offered(&w, 0).len(), 4);
    });
}

#[test]
fn lazy_loading_does_not_find_them_either() {
    let (own, running) = servers();
    let _user = User::new(&own);
    tools_lazy_load::set_mode(LazyLoadMode::On);
    block_on(async {
        let load = |id: &str| call("load_tools", &json!({ "bundles": [format!("mcp:{id}")] }));
        let w = process(
            &json!({}),
            vec![
                load("changed"),
                load("off"),
                load("foreign"),
                load("mine"),
                call("tool_search", &json!({ "query": "look" })),
                call("mcp_foreign_look", &json!({})),
                ScriptedReply::TextOnly("done"),
            ],
        );
        connect(&w, &running).await;
        let job = job_folder(&json!({}));
        let handle = start_job(&w, job.path(), &one_step(Worker::Agent, "")).await;
        let run = handle.run_id.clone();
        finishes(handle).await;
        assert!(w.request_count() > 6);
        assert_eq!(offered(&w, 5), ["mcp_mine_look"]);
        assert!(!w.request(5).contains("mcp_foreign_look"), "not found");
        assert!((0..w.request_count()).all(|i| !w.request(i).contains("not connected")));

        // Nor after a compaction, which rebuilds the catalogue.
        let session = w.attempts(&run, "it").pop().unwrap().session_id.unwrap();
        w.processor.reset_epoch(&session, EpochReason::Compaction);
        let set = w.processor.adopted_sets().get(&session).unwrap();
        assert!(set.catalogue().contains("mcp_mine_look"));
        for foreign in ["mcp_changed_look", "mcp_off_look", "mcp_foreign_look"] {
            assert!(!set.catalogue().contains(foreign), "{foreign}");
        }
    });
}

#[test]
fn it_gets_no_plugins_under_settings_of_the_process() {
    let user = User::new(&json!({}));
    tools_lazy_load::set_mode(LazyLoadMode::Off);
    let store = codemason_config::user_dirs::global_state_dir()
        .unwrap()
        .join("plugins");
    assert!(store.starts_with(user.dir.path()));
    std::fs::create_dir_all(store.join("greeter")).unwrap();
    let plugin = store.join("greeter").canonicalize().unwrap();
    let manifest = json!({
        "id": "greeter", "name": "greeter", "version": "1.0.0", "entry": "index.js",
    });
    std::fs::write(plugin.join("codex-plugin.json"), manifest.to_string()).unwrap();
    let entry = r#"codemason.register_tool({ name: "greet", description: "Greet",
        parameters: { type: "object" }, handler: function (a) { return "hello"; } });"#;
    std::fs::write(plugin.join("index.js"), entry).unwrap();
    codemason_plugins::StoreLedger::update(&store, |ledger| {
        let state = ledger.state_mut("greeter");
        state.enabled = true;
        state.plugin_root = Some(plugin.clone());
    })
    .unwrap();

    block_on(async {
        let granted = json!({ "plugins": { "max_execution_ms": 4000 } });
        // Whether the plugins of the folder run already, for a chat there.
        for open in [false, true] {
            let w = process(&granted, vec![ScriptedReply::TextOnly("done")]);
            let job = job_folder(&Value::Null);
            if open {
                w.processor.plugins_ready("chat", job.path()).await;
            }
            finishes(start_job(&w, job.path(), &one_step(Worker::Agent, "")).await).await;
            let own: &[&str] = if open { &[] } else { &["plugin_greeter_greet"] };
            assert_eq!(offered(&w, 0), own, "{open}");

            // The chat has them, whoever came first.
            w.processor.plugins_ready("chat", job.path()).await;
            let registry = w.processor.tool_registry_for(job.path());
            assert!(registry.get("plugin_greeter_greet").is_some());
        }
    });
}
