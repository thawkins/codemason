//! Tests for running one workflow step: agents, role checks and commands.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use codemason_agent::Config;
use codemason_agent::event::{Event, EventBus};
use codemason_agent::llm::{ChatRequest, LlmFinishReason};
use codemason_agent::permission::{PermissionAction, PermissionChecker, PermissionDecision};
use codemason_agent::provider::ProviderRegistry;
use codemason_agent::session::SessionManager;
use codemason_agent::storage::Storage;
use codemason_agent::task::{AgentManager, TaskEntry, TaskStatus};
use codemason_agent::tool::{Tool, ToolContext, ToolOutput, create_default_registry};
use codemason_agent::workflow::steps::{
    CommandEnd, CommandItem, PromptMode, StepEnv, StepResult, parse_verdict, run_agent,
    run_command, run_role_check,
};
use codemason_config::permission::{Permission, PermissionRule};
use codemason_storage::{ActivityLog, SessionKind};
use codemason_tools_core::bash::{safe_session_id, state_file_path};
use codemason_types::activity::EventKind;
use codemason_types::message::Role as MessageRole;
use codemason_workflow::{Exit, Role};
use serde_json::json;

#[path = "support/processor_fixture.rs"]
mod processor_fixture;
#[path = "support/scripted_llm.rs"]
mod scripted_llm;
use scripted_llm::{ScriptedProvider, ScriptedReply};

/// What a test can vary about the processor its steps run on.
#[derive(Default)]
struct Setup {
    provider: ScriptedProvider,
    /// `Bash` rules, by command name; the last match wins.
    rules: Vec<(&'static str, PermissionAction)>,
    config: serde_json::Value,
    auto_approve: bool,
    /// Leave the provider, and so every model, out.
    no_provider: bool,
    /// Stands in for the real `Bash`.
    bash: Option<Arc<dyn Tool>>,
}

/// A step environment and the folder it works in.
struct Fixture {
    env: StepEnv,
    dir: tempfile::TempDir,
    requests: Arc<Mutex<Vec<ChatRequest>>>,
    command_sessions: Mutex<Vec<String>>,
}

/// `Bash` keeps a state file per session outside the test's folder, and a
/// killed command leaves its script beside it.
impl Drop for Fixture {
    fn drop(&mut self) {
        for session in self.command_sessions.get_mut().unwrap() {
            let state = PathBuf::from(state_file_path(session));
            let name = safe_session_id(session);
            for entry in std::fs::read_dir(state.parent().unwrap()).unwrap() {
                let entry = entry.unwrap();
                if entry.file_name().to_string_lossy().contains(&name) {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
    }
}

impl Setup {
    fn replies(replies: Vec<ScriptedReply>) -> Self {
        Self {
            provider: ScriptedProvider {
                replies: Arc::new(Mutex::new(replies)),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn rules(rules: Vec<(&'static str, PermissionAction)>) -> Self {
        Self {
            rules,
            ..Default::default()
        }
    }

    fn build(self, prompts: PromptMode) -> Fixture {
        let dir = crate::test_temp_dir().unwrap();
        // An agent's prompt includes `git status`, killed after a second. In
        // the checkout around this folder that can leave an `index.lock`
        // behind, so end git's search for a repository here.
        std::fs::write(dir.path().join(".git"), "gitdir: none\n").unwrap();
        let requests = Arc::clone(&self.provider.shared_captured);
        let mut providers = ProviderRegistry::new();
        if !self.no_provider {
            providers.register(Box::new(self.provider));
        }
        let tools = create_default_registry();
        if let Some(bash) = self.bash {
            tools.register(bash);
        }
        let event_bus = Arc::new(EventBus::new(256));
        let sessions = Arc::new(SessionManager::new(
            Arc::new(Storage::open_in_memory().unwrap()),
            Arc::clone(&event_bus),
        ));
        let rules = self
            .rules
            .into_iter()
            .map(|(command, action)| PermissionRule {
                permission: Permission::from("bash:execute"),
                pattern: Some(command.to_string()),
                action,
            })
            .collect();
        let config: Config = if self.config.is_null() {
            Config::default()
        } else {
            serde_json::from_value(self.config).unwrap()
        };
        let mut processor = processor_fixture::processor(
            sessions,
            Arc::new(providers),
            Arc::new(tools),
            Arc::new(parking_lot::RwLock::new(PermissionChecker::new(rules))),
            Arc::clone(&event_bus),
            Some(config),
        );
        processor.stream_config.retry_backoff_secs = 0;
        processor.auto_approve = self.auto_approve;
        let processor = Arc::new(processor);
        let manager = Arc::new(AgentManager::new(event_bus, Arc::clone(&processor), 4, 600));
        assert!(processor.agent_manager.set(manager).is_ok());
        let run = processor
            .session_manager
            .create_session_of_kind(dir.path().to_path_buf(), SessionKind::Workflow)
            .unwrap();
        Fixture {
            env: StepEnv {
                processor,
                working_dir: dir.path().to_path_buf(),
                run_session_id: run.id,
                prompts,
            },
            dir,
            requests,
            command_sessions: Mutex::default(),
        }
    }
}

impl Fixture {
    /// Creates the session of one command step.
    fn command_session(&self) -> String {
        let session = self
            .env
            .processor
            .session_manager
            .create_child_session(
                self.env.working_dir.clone(),
                &self.env.run_session_id,
                SessionKind::Workflow,
            )
            .unwrap()
            .id;
        self.command_sessions.lock().unwrap().push(session.clone());
        session
    }

    /// Runs `command` in a session of its own.
    async fn command(&self, command: &str) -> CommandEnd {
        run_command(&self.env, &self.command_session(), command, None, None).await
    }

    fn marker(&self) -> PathBuf {
        self.dir.path().join("marker")
    }

    /// The text the assistant wrote in `session`.
    fn reply_in(&self, session: &str) -> String {
        self.env
            .processor
            .session_manager
            .storage()
            .get_messages(session)
            .unwrap()
            .iter()
            .filter(|message| message.role == MessageRole::Assistant)
            .map(|message| message.text_content())
            .collect()
    }
}

fn role() -> Role {
    Role {
        agent: "general".to_string(),
        model: Some("ollama/qwen3:latest".to_string()),
    }
}

/// The reason a command did not run to its end.
fn not_run(end: CommandEnd) -> String {
    match end {
        CommandEnd::NotRun { reason } => reason,
        CommandEnd::Exited { code, output } => panic!("it ran: {code}, {output}"),
    }
}

/// The exit code and output of a command that ran to its end.
fn exited(end: CommandEnd) -> (i64, String) {
    match end {
        CommandEnd::Exited { code, output } => (code, output),
        CommandEnd::NotRun { reason } => panic!("it did not run: {reason}"),
    }
}

/// A command that creates the marker file, and needs permission to.
const MARK: &str = "test -d . && touch marker";

#[test]
fn verdict_parsing() {
    let ok = r#"{"verdict":"confirmed","reason":"ok"}"#;
    let confirmed = Some((Exit::Confirmed, "ok".to_string()));
    assert_eq!(parse_verdict(ok), confirmed);
    assert_eq!(parse_verdict(&format!("\n {ok} \n")), confirmed);
    assert_eq!(parse_verdict(&format!("```json\n{ok}\n```")), confirmed);
    assert_eq!(parse_verdict(&format!("```\n{ok}\n```\n")), confirmed);
    for (word, exit) in [
        ("contradicted", Exit::Contradicted),
        ("uncertain", Exit::Uncertain),
    ] {
        let reply = json!({ "verdict": word, "reason": "why" }).to_string();
        assert_eq!(parse_verdict(&reply), Some((exit, "why".to_string())));
    }

    for reply in [
        "looks good".to_string(),
        String::new(),
        "```".to_string(),
        "```json\n```".to_string(),
        r#"{"verdict":"maybe","reason":"ok"}"#.to_string(),
        r#"{"verdict":"Confirmed","reason":"ok"}"#.to_string(),
        // Exits, but not of a check.
        r#"{"verdict":"done","reason":"ok"}"#.to_string(),
        r#"{"verdict":"approved","reason":"ok"}"#.to_string(),
        r#"{"verdict":"confirmed"}"#.to_string(),
        r#"{"verdict":"confirmed","verdict":"contradicted","reason":"ok"}"#.to_string(),
        r#"["confirmed","ok"]"#.to_string(),
        format!("{ok}{ok}"),
        format!("{ok}\n{ok}"),
        format!("Here it is: {ok}"),
        format!("{ok} Hope that helps."),
        format!("```json\n{ok}\n``` Hope that helps."),
        format!("```json\n{ok}"),
    ] {
        assert_eq!(parse_verdict(&reply), None, "{reply:?}");
    }
}

#[tokio::test]
async fn agent_reply_is_done() {
    let f = Setup::replies(vec![ScriptedReply::TextOnly("built it")]).build(PromptMode::Never);
    let mut session = None;

    let result = run_agent(&f.env, &role(), "Build it", None, |id| session = Some(id)).await;

    assert_eq!(
        result,
        StepResult {
            exit: Exit::Done,
            output: "built it".to_string(),
            reason: None,
        }
    );
    let session = session.expect("the session is reported");
    assert_eq!(f.reply_in(&session), "built it");
    let row = f
        .env
        .processor
        .session_manager
        .storage()
        .get_session(&session)
        .unwrap()
        .unwrap();
    assert_eq!(
        row.parent_id.as_deref(),
        Some(f.env.run_session_id.as_str())
    );
}

#[tokio::test]
async fn cut_off_reply_is_failed() {
    let f = Setup::replies(vec![ScriptedReply::EmptyTruncated]).build(PromptMode::Never);

    let result = run_agent(&f.env, &role(), "Build it", None, |_| {}).await;

    assert_eq!(result.exit, Exit::Failed);
    assert!(result.reason.unwrap().contains("cut off"));
}

#[tokio::test]
async fn a_reply_cut_off_by_a_full_window_is_failed() {
    let cut = ScriptedReply::Ends("Partial.", LlmFinishReason::ContextWindow);
    let f = Setup::replies(vec![cut]).build(PromptMode::Never);

    let result = run_agent(&f.env, &role(), "Build it", None, |_| {}).await;

    assert_eq!(result.exit, Exit::Failed);
    assert!(result.reason.unwrap().contains("cut off (context_window)"));
}

#[tokio::test]
async fn cancelled_agent_is_failed() {
    // Cancelled during its first request, it stops before the second.
    let mut setup = Setup::replies(vec![
        ScriptedReply::ToolCallNamed {
            name: "Bash",
            args: json!({ "command": "pwd" }).to_string(),
        },
        ScriptedReply::TextOnly("built it"),
    ]);
    setup.provider.chat_delay = Some(Duration::from_secs(1));
    let (started, mut chat) = tokio::sync::mpsc::unbounded_channel();
    setup.provider.notify_chat = Some(started);
    let f = setup.build(PromptMode::Never);

    let role = role();
    let (result, ()) = tokio::join!(run_agent(&f.env, &role, "Build it", None, |_| {}), async {
        chat.recv().await.unwrap();
        let manager = f.env.processor.agent_manager.get().unwrap();
        manager.cancel_tree(&f.env.run_session_id).await;
    });

    assert_eq!(result.exit, Exit::Failed);
    assert!(result.reason.unwrap().contains("cancelled"));
}

fn tool_call(name: &'static str, args: serde_json::Value) -> ScriptedReply {
    ScriptedReply::ToolCallNamed {
        name,
        args: args.to_string(),
    }
}

#[tokio::test]
async fn agent_stopped_by_its_step_limit_is_failed() {
    let two_steps = json!({ "agent": { "general": { "max_steps": 2 } } });
    let pwd = || tool_call("Bash", json!({ "command": "pwd" }));

    let f = Setup {
        config: two_steps.clone(),
        ..Setup::replies(vec![pwd()])
    }
    .build(PromptMode::Never);
    let result = run_agent(&f.env, &role(), "Build it", None, |_| {}).await;
    assert_eq!(result.exit, Exit::Failed);
    let reason = result.reason.unwrap();
    assert!(reason.contains("limit of 2 steps"), "{reason}");
    assert_eq!(f.requests.lock().unwrap().len(), 2);

    // Finishing in the last step it may take is not reaching the limit.
    let f = Setup {
        config: two_steps,
        ..Setup::replies(vec![
            pwd(),
            tool_call("agent_complete", json!({ "summary": "built it" })),
        ])
    }
    .build(PromptMode::Never);
    let result = run_agent(&f.env, &role(), "Build it", None, |_| {}).await;
    assert_eq!(result.reason, None);
    assert_eq!(result.exit, Exit::Done);
    assert_eq!(result.output, "built it");
    assert_eq!(f.requests.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn agent_timeout_is_failed() {
    let mut setup = Setup::replies(vec![ScriptedReply::TextOnly("too late")]);
    setup.provider.chat_delay = Some(Duration::from_secs(5));
    let f = setup.build(PromptMode::Never);
    let mut session = None;

    let result = run_agent(&f.env, &role(), "Build it", Some(1), |id| {
        session = Some(id);
    })
    .await;

    assert_eq!(result.exit, Exit::Failed);
    assert!(result.reason.unwrap().contains("timed out"));
    assert!(session.is_some(), "a failed step has a session too");
}

#[tokio::test]
async fn role_check_returns_the_verdict() {
    let f = Setup::replies(vec![ScriptedReply::TextOnly(
        r#"{"verdict":"contradicted","reason":"no tests"}"#,
    )])
    .build(PromptMode::Never);

    let result = run_role_check(&f.env, &role(), "Is it done?", None, |_| {}).await;

    assert_eq!(
        result,
        StepResult {
            exit: Exit::Contradicted,
            output: "no tests".to_string(),
            reason: Some("no tests".to_string()),
        }
    );
    let requests = f.requests.lock().unwrap();
    let asked = format!("{:?}", requests[0].messages);
    assert!(asked.contains("Is it done?"), "{asked}");
    assert!(
        asked.contains("Reply with only this JSON object and nothing else:"),
        "{asked}"
    );
}

#[tokio::test]
async fn unparseable_verdict_is_uncertain() {
    let f = Setup::replies(vec![ScriptedReply::TextOnly("looks good")]).build(PromptMode::Never);

    let result = run_role_check(&f.env, &role(), "Is it done?", None, |_| {}).await;

    assert_eq!(result.exit, Exit::Uncertain);
    assert!(result.reason.is_some());
}

const CONFIRMED: &str = r#"{"verdict":"confirmed","reason":"it is there"}"#;

/// A step environment whose model writes `before` and reads a file in one
/// reply, then answers `after`.
fn text_read_text(before: &'static str, after: &'static str) -> Fixture {
    let read = ScriptedReply::TextThenToolCall {
        text: before,
        name: "Read",
        args: json!({ "path": "note.txt" }).to_string(),
    };
    let f = Setup::replies(vec![read, ScriptedReply::TextOnly(after)]).build(PromptMode::Never);
    std::fs::write(f.dir.path().join("note.txt"), "The kettle is blue.\n").unwrap();
    f
}

#[tokio::test]
async fn check_reads_the_text_after_its_last_tool_use() {
    let f = text_read_text("I'll check the file.", CONFIRMED);

    let result = run_role_check(&f.env, &role(), "Is it there?", None, |_| {}).await;

    assert_eq!(result.reason.as_deref(), Some("it is there"));
    assert_eq!(result.exit, Exit::Confirmed);
    assert_eq!(result.output, "it is there");
    let requests = f.requests.lock().unwrap();
    let seen = format!("{:?}", requests.last().unwrap().messages);
    assert!(seen.contains("The kettle is blue."), "{seen}");
}

#[tokio::test]
async fn check_without_a_clean_final_verdict_is_uncertain() {
    for (before, after) in [
        (
            "I'll check the file.",
            r#"Looks wrong to me. {"verdict":"confirmed","reason":"it is there"}"#,
        ),
        (CONFIRMED, "The file does not say that."),
        (CONFIRMED, ""),
    ] {
        let f = text_read_text(before, after);

        let result = run_role_check(&f.env, &role(), "Is it there?", None, |_| {}).await;

        assert_eq!(result.exit, Exit::Uncertain, "{before:?}, then {after:?}");
        assert_eq!(
            result.reason.as_deref(),
            Some("the agent did not reply with a verdict"),
            "{before:?}, then {after:?}"
        );
    }
}

#[tokio::test]
async fn check_ignores_a_verdict_before_its_last_tool_use() {
    let f = text_read_text(
        CONFIRMED,
        r#"{"verdict":"contradicted","reason":"it is not there"}"#,
    );

    let result = run_role_check(&f.env, &role(), "Is it there?", None, |_| {}).await;

    assert_eq!(result.reason.as_deref(), Some("it is not there"));
    assert_eq!(result.exit, Exit::Contradicted);
}

#[tokio::test]
async fn check_prefers_its_completion_summary() {
    let complete = ScriptedReply::TextThenToolCall {
        text: "I'll check the file.",
        name: "agent_complete",
        args: json!({ "summary": CONFIRMED }).to_string(),
    };
    let f = Setup::replies(vec![complete]).build(PromptMode::Never);

    let result = run_role_check(&f.env, &role(), "Is it there?", None, |_| {}).await;

    assert_eq!(result.reason.as_deref(), Some("it is there"));
    assert_eq!(result.exit, Exit::Confirmed);
}

#[tokio::test]
async fn agent_step_keeps_its_whole_reply() {
    // As JSON, the short final text is not taken for narration and nudged.
    let f = text_read_text("I'll check the file.", r#"{"kettle":"blue"}"#);

    let result = run_agent(&f.env, &role(), "Read it", None, |_| {}).await;

    assert_eq!(result.reason, None);
    assert_eq!(result.exit, Exit::Done);
    assert_eq!(result.output, r#"I'll check the file.{"kettle":"blue"}"#);
}

#[tokio::test]
async fn role_check_error_is_uncertain() {
    let f = Setup::replies(vec![ScriptedReply::EmptyTruncated]).build(PromptMode::Never);
    // No such provider: the agent cannot run at all.
    let role = Role {
        model: Some("missing/model".to_string()),
        ..role()
    };

    let result = run_role_check(&f.env, &role, "Is it done?", None, |_| {}).await;

    assert_eq!(result.exit, Exit::Uncertain);
    assert!(result.reason.is_some());
}

#[tokio::test]
async fn finished_tasks_are_released() {
    let f = Setup::replies(vec![ScriptedReply::TextOnly("built it")]).build(PromptMode::Never);
    let manager = f.env.processor.agent_manager.get().unwrap();

    run_agent(&f.env, &role(), "Build it", None, |_| {}).await;
    assert!(manager.tasks_snapshot().await.is_empty());

    // A failed one too.
    let missing = Role {
        model: Some("missing/model".to_string()),
        ..role()
    };
    let result = run_agent(&f.env, &missing, "Build it", None, |_| {}).await;
    assert_eq!(result.exit, Exit::Failed);
    assert!(manager.tasks_snapshot().await.is_empty());
}

/// The one task of the run session.
async fn only_task(f: &Fixture) -> TaskEntry {
    let manager = f.env.processor.agent_manager.get().unwrap();
    let mut tasks = manager.tasks_snapshot().await;
    assert_eq!(tasks.len(), 1, "{tasks:?}");
    tasks.remove(0)
}

/// The events published so far that end a sub-agent.
fn agent_ends(events: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<Event> {
    std::iter::from_fn(|| events.try_recv().ok())
        .filter(|event| {
            matches!(
                event,
                Event::SubagentCancelled { .. }
                    | Event::SubagentComplete { .. }
                    | Event::SubagentKilled { .. }
            )
        })
        .collect()
}

/// The task has ended as `status`, nothing is left to steer it by, and the
/// next drain of the run session releases it.
async fn assert_settled(f: &Fixture, status: TaskStatus) {
    let manager = f.env.processor.agent_manager.get().unwrap();
    let task = only_task(f).await;
    assert_eq!(task.status, status);
    assert!(task.completed_at.is_some());
    assert!(manager.cancel_flag_for_task(&task.id).is_none());
    let session = &task.child_session_id;
    assert!(manager.suspend_flag_for_session(session).is_none());
    assert!(manager.inbox_notify(session).is_none());
    assert!(
        manager
            .drain_completed(&f.env.run_session_id)
            .await
            .is_empty()
    );
    assert!(manager.tasks_snapshot().await.is_empty());
}

#[tokio::test]
async fn dropped_agent_is_cancelled() {
    let mut setup = Setup::replies(vec![ScriptedReply::TextOnly("never sent")]);
    setup.provider.gate = Some(Arc::new(tokio::sync::Semaphore::new(0)));
    let (started, mut chat) = tokio::sync::mpsc::unbounded_channel();
    setup.provider.notify_chat = Some(started);
    let f = setup.build(PromptMode::Never);
    let mut events = f.env.processor.event_bus.subscribe();
    let env = f.env.clone();
    let step =
        tokio::spawn(async move { run_agent(&env, &role(), "Build it", None, |_| {}).await });
    chat.recv().await.unwrap();
    let task = only_task(&f).await;
    assert_eq!(task.status, TaskStatus::Running);
    let manager = f.env.processor.agent_manager.get().unwrap();
    let cancel = manager.cancel_flag_for_task(&task.id).unwrap();

    step.abort();
    assert!(step.await.unwrap_err().is_cancelled());

    assert_settled(&f, TaskStatus::Cancelled).await;
    assert!(cancel.load(std::sync::atomic::Ordering::Relaxed));
    let ends = agent_ends(&mut events);
    assert!(
        matches!(
            ends.as_slice(),
            [Event::SubagentCancelled { session_id, task_id }]
                if *session_id == f.env.run_session_id && *task_id == task.id
        ),
        "{ends:?}"
    );
}

#[tokio::test]
async fn panicked_agent_is_failed() {
    let f = Setup::replies(vec![ScriptedReply::Panic]).build(PromptMode::Never);
    let mut events = f.env.processor.event_bus.subscribe();
    let env = f.env.clone();

    let step =
        tokio::spawn(async move { run_agent(&env, &role(), "Build it", None, |_| {}).await });
    assert!(step.await.unwrap_err().is_panic());

    let task = only_task(&f).await;
    assert_settled(&f, TaskStatus::Failed).await;
    let ends = agent_ends(&mut events);
    assert!(
        matches!(
            ends.as_slice(),
            [Event::SubagentComplete { task_id, success: false, status, .. }]
                if *task_id == task.id && status == "failed"
        ),
        "{ends:?}"
    );
}

/// The caller's own callback runs once the task is registered.
#[tokio::test]
async fn agent_whose_session_callback_panics_is_failed() {
    let f = Setup::default().build(PromptMode::Never);
    let mut events = f.env.processor.event_bus.subscribe();
    let env = f.env.clone();

    let step = tokio::spawn(async move {
        run_agent(&env, &role(), "Build it", None, |_| panic!("callback")).await
    });
    assert!(step.await.unwrap_err().is_panic());

    assert_settled(&f, TaskStatus::Failed).await;
    assert_eq!(agent_ends(&mut events).len(), 1);
    assert!(f.requests.lock().unwrap().is_empty());
}

/// A task that was force-killed has ended, and that was reported, before its
/// caller stops.
#[tokio::test]
async fn agent_dropped_after_a_force_kill_ends_once() {
    let mut setup = Setup::replies(vec![ScriptedReply::TextOnly("never sent")]);
    setup.provider.gate = Some(Arc::new(tokio::sync::Semaphore::new(0)));
    let (started, mut chat) = tokio::sync::mpsc::unbounded_channel();
    setup.provider.notify_chat = Some(started);
    let f = setup.build(PromptMode::Never);
    let env = f.env.clone();
    let step =
        tokio::spawn(async move { run_agent(&env, &role(), "Build it", None, |_| {}).await });
    chat.recv().await.unwrap();
    let mut events = f.env.processor.event_bus.subscribe();
    let manager = f.env.processor.agent_manager.get().unwrap();
    let task = only_task(&f).await;
    manager.kill_task(&task.id).await.unwrap();
    // The kill is forced after ten seconds.
    let ended = async {
        while !only_task(&f).await.status.is_terminal() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), ended)
        .await
        .expect("the kill is forced");

    step.abort();
    assert!(step.await.unwrap_err().is_cancelled());

    assert_settled(&f, TaskStatus::Failed).await;
    let ends = agent_ends(&mut events);
    assert!(
        matches!(
            ends.as_slice(),
            [
                Event::SubagentKilled { force: false, .. },
                Event::SubagentKilled { force: true, .. }
            ]
        ),
        "{ends:?}"
    );
}

/// An agent that ended by itself is reported once, by its own ending.
#[tokio::test]
async fn finished_agent_ends_once() {
    let f = Setup::replies(vec![ScriptedReply::TextOnly("built it")]).build(PromptMode::Never);
    let mut events = f.env.processor.event_bus.subscribe();

    run_agent(&f.env, &role(), "Build it", None, |_| {}).await;
    let ends = agent_ends(&mut events);
    assert!(
        matches!(
            ends.as_slice(),
            [Event::SubagentComplete { success: true, status, .. }] if status == "completed"
        ),
        "{ends:?}"
    );

    let missing = Role {
        model: Some("missing/model".to_string()),
        ..role()
    };
    run_agent(&f.env, &missing, "Build it", None, |_| {}).await;
    let ends = agent_ends(&mut events);
    assert!(
        matches!(
            ends.as_slice(),
            [Event::SubagentComplete { success: false, status, .. }] if status == "failed"
        ),
        "{ends:?}"
    );
}

/// Steps that run at once drain the same run session, and may ask the same
/// thing. Each must still get its own reply and report its own session.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parallel_agents_keep_their_own_results() {
    for _ in 0..5 {
        let words = ["one", "two", "three", "four"];
        let f = Setup::replies(words.into_iter().map(ScriptedReply::TextOnly).collect())
            .build(PromptMode::Never);
        let env = Arc::new(f.env.clone());
        let steps: Vec<_> = words
            .iter()
            .map(|_| {
                let env = Arc::clone(&env);
                tokio::spawn(async move {
                    let mut session = None;
                    let result =
                        run_agent(&env, &role(), "Same prompt", None, |id| session = Some(id))
                            .await;
                    (result, session.unwrap())
                })
            })
            .collect();

        let mut replies = HashSet::new();
        for step in steps {
            let (result, session) = step.await.unwrap();
            assert_eq!(result.exit, Exit::Done, "{:?}", result.reason);
            assert_eq!(f.reply_in(&session), result.output, "its own session");
            replies.insert(result.output);
        }
        assert_eq!(replies, words.map(String::from).into());
    }
}

#[tokio::test]
async fn command_exit_codes() {
    let f = Setup::rules(vec![("exit", PermissionAction::Allow)]).build(PromptMode::Never);

    let (code, output) = exited(f.command("echo hello").await);
    assert_eq!(code, 0);
    assert!(output.contains("hello"), "{output}");
    let (code, _) = exited(f.command("exit 3").await);
    assert_eq!(code, 3);
}

#[tokio::test]
async fn command_timeout_is_not_an_exit() {
    let f = Setup::rules(vec![("sleep", PermissionAction::Allow)]).build(PromptMode::Never);

    let end = run_command(&f.env, &f.command_session(), "sleep 5", Some(1), None).await;

    let reason = not_run(end);
    assert!(reason.contains("timed out after 1 seconds"), "{reason}");
}

#[tokio::test]
async fn command_needing_permission_fails_at_once_when_never() {
    let f = Setup::default().build(PromptMode::Never);
    let mut events = f.env.processor.event_bus.subscribe();

    let end = tokio::time::timeout(Duration::from_secs(5), f.command(MARK))
        .await
        .expect("nobody is asked");

    let reason = not_run(end);
    assert!(reason.contains(MARK), "{reason}");
    assert!(!f.marker().exists());
    assert!(
        !std::iter::from_fn(|| events.try_recv().ok())
            .any(|event| matches!(event, Event::PermissionRequested { .. }))
    );
}

#[tokio::test]
async fn yes_approves_a_command_when_never() {
    let setup = Setup {
        auto_approve: true,
        ..Default::default()
    };
    let f = setup.build(PromptMode::Never);

    assert_eq!(exited(f.command(MARK).await).0, 0);
    assert!(f.marker().exists());
}

#[tokio::test]
async fn command_asks_for_its_own_session() {
    for allowed in [true, false] {
        let f = Setup::default().build(PromptMode::Ask);
        let mut events = f.env.processor.event_bus.subscribe();
        let session = f.command_session();

        let answer = async {
            loop {
                if let Event::PermissionRequested {
                    session_id,
                    request_id,
                    ..
                } = events.recv().await.unwrap()
                {
                    assert_eq!(session_id, session);
                    assert!(!f.marker().exists(), "it waits for the answer");
                    f.env.processor.event_bus.publish(Event::PermissionReplied {
                        session_id,
                        request_id,
                        allowed,
                        decision: if allowed {
                            PermissionDecision::Once
                        } else {
                            PermissionDecision::Deny
                        },
                    });
                }
            }
        };
        let end = tokio::select! {
            end = run_command(&f.env, &session, MARK, None, None) => end,
            () = answer => unreachable!("it answers until the command ends"),
        };

        assert_eq!(matches!(end, CommandEnd::Exited { code: 0, .. }), allowed);
        assert_eq!(f.marker().exists(), allowed);
    }
}

#[tokio::test]
async fn denied_command_is_not_run() {
    use PermissionAction::{Allow, Deny};
    for prompts in [PromptMode::Ask, PromptMode::Never] {
        // Without the deny rule the same command runs, unasked.
        let f = Setup::rules(vec![("*", Allow)]).build(prompts);
        assert_eq!(exited(f.command(MARK).await).0, 0);
        assert!(f.marker().exists());

        let f = Setup::rules(vec![("*", Allow), ("test", Deny)]).build(prompts);
        let end = tokio::time::timeout(Duration::from_secs(5), f.command(MARK))
            .await
            .expect("nobody is asked");
        let reason = not_run(end);
        assert!(reason.contains(MARK), "{reason}");
        assert!(!f.marker().exists());
    }
}

/// A `pre_tool_use` hook can refuse any command of an agent, so it can refuse
/// one of a workflow. Its approval is not used.
#[tokio::test]
async fn hook_can_refuse_a_command_but_not_approve_it() {
    let hook = |command: &str| json!({ "hooks": [{ "trigger": "pre_tool_use", "matcher": "Bash", "command": command }] });

    let f = Setup {
        rules: vec![("*", PermissionAction::Allow)],
        config: hook("echo 'not on Fridays' >&2; exit 2"),
        auto_approve: true,
        ..Default::default()
    }
    .build(PromptMode::Never);
    let reason = not_run(f.command(MARK).await);
    assert!(reason.contains("not on Fridays"), "{reason}");
    assert!(!f.marker().exists());

    let f = Setup {
        config: hook(r#"echo '{"decision":"allow"}'"#),
        ..Default::default()
    }
    .build(PromptMode::Never);
    not_run(f.command(MARK).await);
    assert!(!f.marker().exists());
}

/// A command is judged as a call of the default agent, whose deny rules hold
/// even with `--yes`.
#[tokio::test]
async fn default_agent_deny_rules_refuse_a_command() {
    let deny = |command: &str| {
        json!({ "permission": [
            { "permission": "bash", "pattern": command, "action": "deny" }
        ]})
    };
    let build = |config| {
        Setup {
            config,
            auto_approve: true,
            ..Default::default()
        }
        .build(PromptMode::Never)
    };

    // The rules of another agent do not apply.
    let f = build(json!({ "agent": { "other": deny("test") } }));
    assert_eq!(exited(f.command(MARK).await).0, 0);
    assert!(f.marker().exists());

    for config in [
        json!({ "agent": { "general": deny("test") } }),
        json!({ "default_agent": "other", "agent": { "other": deny("test") } }),
    ] {
        let f = build(config);
        let reason = not_run(f.command(MARK).await);
        assert!(reason.contains("permission rules"), "{reason}");
        assert!(!f.marker().exists());
    }

    // What a hook makes of the command is what is judged.
    let rewrite = json!({ "modified_input": { "command": "touch marker" } });
    let f = build(json!({
        "agent": { "general": deny("touch") },
        "hooks": [{ "trigger": "pre_tool_use", "command": format!("echo '{rewrite}'") }],
    }));
    not_run(f.command("echo harmless").await);
    assert!(!f.marker().exists());
}

/// The rules in the file of the default agent count as well.
#[tokio::test]
async fn a_command_step_obeys_the_file_of_the_default_agent() {
    let f = Setup {
        config: json!({ "default_agent": "careful" }),
        auto_approve: true,
        ..Default::default()
    }
    .build(PromptMode::Never);
    let agents = f.dir.path().join(".codemason/agents");
    std::fs::create_dir_all(&agents).unwrap();
    let rules = json!([{ "permission": "bash", "pattern": "test", "action": "deny" }]);
    let front = json!({ "name": "careful", "description": "of a test", "permissions": rules });
    std::fs::write(
        agents.join("careful.md"),
        format!("---\n{front}\n---\nBe careful.\n"),
    )
    .unwrap();

    let reason = not_run(f.command(MARK).await);

    assert!(reason.contains("'careful'"), "{reason}");
    assert!(!f.marker().exists());
}

#[tokio::test]
async fn refused_command_is_named_as_a_hook_left_it() {
    let rewrite = json!({ "modified_input": { "command": "test -d . && touch other" } });
    let f = Setup {
        config: json!({ "hooks": [
            { "trigger": "pre_tool_use", "command": format!("echo '{rewrite}'") }
        ]}),
        ..Default::default()
    }
    .build(PromptMode::Never);

    let reason = not_run(f.command(MARK).await);

    assert!(reason.contains("touch other"), "{reason}");
    assert!(!reason.contains("marker"), "{reason}");
}

/// Command output reaches later prompts, so a hook that removes something from
/// an agent's `Bash` output must be able to do so here.
#[tokio::test]
async fn hook_can_replace_the_output_of_a_command() {
    let replace = json!({ "modified_output": { "content": "[removed]" } });
    let f = Setup {
        config: json!({ "hooks": [
            { "trigger": "post_tool_use", "command": format!("echo '{replace}'") }
        ]}),
        auto_approve: true,
        ..Default::default()
    }
    .build(PromptMode::Never);
    std::fs::write(f.dir.path().join("private"), "hunter2").unwrap();

    let (code, output) = exited(f.command("cat private; exit 3").await);
    assert_eq!(code, 3, "the exit code is the command's own");
    assert_eq!(output, "[removed]");

    // A timeout quotes the output so far.
    let session = f.command_session();
    let reason =
        not_run(run_command(&f.env, &session, "cat private; sleep 5", Some(2), None).await);
    assert!(reason.contains("[removed]"), "{reason}");
    assert!(!reason.contains("hunter2"), "{reason}");
}

/// Waits up to ten seconds for `done`.
async fn eventually(what: &str, done: impl Fn() -> bool) {
    for _ in 0..200 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{what} did not happen");
}

#[tokio::test]
async fn denied_command_is_logged_and_fires_its_hook() {
    codemason_config::activity_log::set_enabled(true);
    let f = Setup {
        config: json!({ "hooks": [
            { "trigger": "on_permission_denied", "command": "touch told" }
        ]}),
        ..Default::default()
    }
    .build(PromptMode::Never);
    let log = Arc::new(ActivityLog::open_in_memory().unwrap());
    f.env.processor.set_activity_log(Arc::clone(&log));
    f.env.processor.start_activity_writer().await;

    not_run(f.command(MARK).await);

    eventually("the hook", || f.dir.path().join("told").exists()).await;
    eventually("the log entry", || {
        log.list_runs().unwrap().iter().any(|run| {
            log.read_run(run).unwrap().iter().any(|event| {
                matches!(
                    &event.kind,
                    EventKind::PermissionDecision { tool, granted: false, .. } if tool == "Bash"
                )
            })
        })
    })
    .await;
}

/// A `Bash` whose process was killed, which has no exit code.
struct KilledBash;

#[async_trait::async_trait]
impl Tool for KilledBash {
    fn name(&self) -> &'static str {
        "Bash"
    }
    fn description(&self) -> &'static str {
        "Killed"
    }
    fn parameters_schema(&self) -> serde_json::Value {
        json!({})
    }
    fn permission_category(&self) -> &'static str {
        "bash:execute"
    }
    async fn execute(
        &self,
        _input: serde_json::Value,
        _ctx: &ToolContext,
    ) -> anyhow::Result<ToolOutput> {
        Ok(ToolOutput {
            content: "partial".to_string(),
            metadata: Some(json!({ "exit_code": -1 })),
        })
    }
}

#[tokio::test]
async fn killed_command_is_not_an_exit() {
    let f = Setup {
        bash: Some(Arc::new(KilledBash)),
        ..Default::default()
    }
    .build(PromptMode::Never);

    let reason = not_run(f.command("echo hello").await);

    assert!(reason.contains("stopped before it could exit"), "{reason}");
}

/// The same holds for the security analyzer, when it is turned on.
#[tokio::test]
async fn security_analyzer_can_refuse_a_command_but_not_approve_it() {
    let analyzer = json!({ "security_analyzer": {
        "enabled": true,
        "model": { "provider_id": "ollama", "model_id": "qwen3:latest" },
    }});

    let f = Setup {
        rules: vec![("*", PermissionAction::Allow)],
        config: analyzer.clone(),
        ..Setup::replies(vec![ScriptedReply::TextOnly(
            r#"{"verdict":"deny","rationale":"it writes a file"}"#,
        )])
    }
    .build(PromptMode::Never);
    let reason = not_run(f.command(MARK).await);
    assert!(reason.contains("it writes a file"), "{reason}");
    assert!(!f.marker().exists());

    let f = Setup {
        config: analyzer,
        ..Setup::replies(vec![ScriptedReply::TextOnly(
            r#"{"verdict":"allow","rationale":"harmless"}"#,
        )])
    }
    .build(PromptMode::Never);
    not_run(f.command(MARK).await);
    assert!(!f.marker().exists());
}

/// Returns the last path component `pwd` printed; the rest of the path is
/// spelled differently by Git Bash.
async fn folder(f: &Fixture, session: &str) -> String {
    let (code, output) = exited(run_command(&f.env, session, "pwd", None, None).await);
    assert_eq!(code, 0);
    let last = output.lines().last().unwrap().trim();
    last.rsplit(['/', '\\']).next().unwrap().to_string()
}

#[tokio::test]
async fn commands_do_not_share_a_folder_change() {
    let f = Setup::default().build(PromptMode::Never);
    std::fs::create_dir(f.dir.path().join("sub")).unwrap();
    let root = f.dir.path().file_name().unwrap().to_str().unwrap();
    let (a, b) = (f.command_session(), f.command_session());

    exited(run_command(&f.env, &a, "cd sub", None, None).await);
    assert_eq!(folder(&f, &b).await, root);

    // `Bash` starts in the folder saved for the session, so a change saved
    // for one step must be read back by that step alone.
    std::fs::write(state_file_path(&a), "CODEMASON_PWD=sub\n").unwrap();
    assert_eq!(folder(&f, &a).await, "sub");
    assert_eq!(folder(&f, &b).await, root);
}

#[tokio::test]
async fn security_analyzer_without_a_model_refuses_the_command() {
    let f = Setup {
        config: json!({ "security_analyzer": { "enabled": true } }),
        auto_approve: true,
        no_provider: true,
        ..Default::default()
    }
    .build(PromptMode::Never);

    let reason = not_run(f.command(MARK).await);

    assert!(reason.contains("no model"), "{reason}");
    assert!(!f.marker().exists());
}

#[tokio::test]
async fn security_analyzer_says_why_it_asks() {
    let f = Setup {
        config: json!({ "security_analyzer": { "enabled": true } }),
        auto_approve: true,
        ..Setup::replies(vec![ScriptedReply::TextOnly(
            r#"{"verdict":"ask","rationale":"it writes a file"}"#,
        )])
    }
    .build(PromptMode::Never);
    let mut events = f.env.processor.event_bus.subscribe();
    let session = f.command_session();

    exited(run_command(&f.env, &session, MARK, None, None).await);

    assert!(
        std::iter::from_fn(|| events.try_recv().ok()).any(|event| matches!(
            event,
            Event::AgentNotice { session_id, message }
                if session_id == session && message.contains("it writes a file")
        ))
    );
}

fn item(number: u32, text: &str) -> CommandItem {
    CommandItem {
        number,
        text: text.to_string(),
    }
}

#[tokio::test]
async fn a_command_gets_its_item_and_the_number() {
    let f = Setup {
        auto_approve: true,
        ..Default::default()
    }
    .build(PromptMode::Never);
    let command = r#"printf '<%s|%s>' "$CODEMASON_ITEM_NUMBER" "$CODEMASON_ITEM""#;
    let text = "it's \"a\" $(touch marker)\n; touch marker";
    let session = f.command_session();
    let end = run_command(&f.env, &session, command, None, Some(&item(1, text))).await;
    let (code, output) = exited(end);
    assert_eq!(code, 0);
    assert!(output.contains(&format!("<1|{text}>")), "{output}");
    assert!(!f.marker().exists());
}

/// Runs `MARK` for `item`, answers the question with no, and returns it.
async fn question(item: Option<&CommandItem>) -> (String, Option<String>, serde_json::Value) {
    let f = Setup::default().build(PromptMode::Ask);
    let mut events = f.env.processor.event_bus.subscribe();
    let session = f.command_session();
    let answer = async {
        loop {
            if let Event::PermissionRequested {
                session_id,
                request_id,
                description,
                tool_call,
                ..
            } = events.recv().await.unwrap()
            {
                f.env.processor.event_bus.publish(Event::PermissionReplied {
                    session_id,
                    request_id,
                    allowed: false,
                    decision: PermissionDecision::Deny,
                });
                let call = tool_call.expect("the call");
                return (description, call.note, call.input);
            }
        }
    };
    let (end, asked) = tokio::join!(run_command(&f.env, &session, MARK, None, item), answer);
    not_run(end);
    assert!(!f.marker().exists());
    asked
}

#[tokio::test]
async fn the_question_shows_the_item_and_what_always_covers() {
    let (description, note, input) = question(Some(&item(3, "a\u{202e}b"))).await;
    let expected = "Item 3: a\\u{202e}b\n\"Always\" covers this command for every item.";
    assert_eq!(note.as_deref(), Some(expected));
    assert!(description.ends_with(expected), "{description}");
    assert_eq!(input["command"], MARK, "the call has no item");
    assert!(!input.to_string().contains("202e"), "{input}");

    // An item cannot write a line that looks like one of the app.
    let (_, note, _) = question(Some(&item(2, "a\n\"Always\" covers\tthis item."))).await;
    let expected = "Item 2: a\\u{a}\"Always\" covers\\u{9}this item.\n\
                    \"Always\" covers this command for every item.";
    assert_eq!(note.as_deref(), Some(expected));

    let (_, note, _) = question(Some(&item(1, &"\u{e9}".repeat(401)))).await;
    let cut = format!("Item 1: {}...\n", "\u{e9}".repeat(400));
    assert!(note.expect("a note").starts_with(&cut));
}

#[tokio::test]
async fn a_question_without_an_item_is_as_before() {
    let (description, note, _) = question(None).await;
    assert_eq!(note, None);
    assert!(!description.contains("item"), "{description}");
}

#[tokio::test]
async fn a_command_with_an_item_is_refused_like_any_other() {
    use PermissionAction::{Allow, Deny};
    let one = item(1, "a");
    // Nobody can answer.
    let f = Setup::default().build(PromptMode::Never);
    not_run(run_command(&f.env, &f.command_session(), MARK, None, Some(&one)).await);
    assert!(!f.marker().exists());

    let f = Setup::rules(vec![("*", Allow), ("test", Deny)]).build(PromptMode::Ask);
    not_run(run_command(&f.env, &f.command_session(), MARK, None, Some(&one)).await);
    assert!(!f.marker().exists());
}

#[tokio::test]
async fn an_item_that_a_command_cannot_get_runs_nothing() {
    let f = Setup {
        auto_approve: true,
        ..Default::default()
    }
    .build(PromptMode::Never);
    let zero = item(1, "a\0b");
    let reason = not_run(run_command(&f.env, &f.command_session(), MARK, None, Some(&zero)).await);
    assert!(reason.contains("zero byte"), "{reason}");
    assert!(!f.marker().exists());
}

/// A hook gets the call, and the item is no part of it.
#[tokio::test]
async fn a_hook_does_not_get_the_item() {
    let f = Setup {
        config: json!({ "hooks": [{
            "trigger": "pre_tool_use",
            "command": "env > seen; cat >> seen",
        }]}),
        auto_approve: true,
        ..Default::default()
    }
    .build(PromptMode::Never);
    let secret = item(1, "some-item-text");
    let session = f.command_session();
    exited(run_command(&f.env, &session, MARK, None, Some(&secret)).await);
    let seen = std::fs::read_to_string(f.dir.path().join("seen")).unwrap();
    assert!(seen.contains("PATH="), "{seen}");
    assert!(!seen.contains("some-item-text"), "{seen}");
}
