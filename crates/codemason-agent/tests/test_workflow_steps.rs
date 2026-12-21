//! Tests for running one workflow step: agents, role checks and commands.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use codemason_agent::Config;
use codemason_agent::event::{Event, EventBus};
use codemason_agent::llm::ChatRequest;
use codemason_agent::permission::{PermissionAction, PermissionChecker, PermissionDecision};
use codemason_agent::provider::ProviderRegistry;
use codemason_agent::session::SessionManager;
use codemason_agent::storage::Storage;
use codemason_agent::task::AgentManager;
use codemason_agent::tool::create_default_registry;
use codemason_agent::workflow::steps::{
    CommandEnd, PromptMode, StepEnv, StepResult, parse_verdict, run_agent, run_command,
    run_role_check,
};
use codemason_config::permission::{Permission, PermissionRule};
use codemason_storage::SessionKind;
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
}

/// A step environment and the folder it works in.
struct Fixture {
    env: StepEnv,
    dir: tempfile::TempDir,
    requests: Arc<Mutex<Vec<ChatRequest>>>,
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
        providers.register(Box::new(self.provider));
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
            Arc::new(create_default_registry()),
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
        }
    }
}

impl Fixture {
    /// Creates the session of one command step.
    fn command_session(&self) -> String {
        self.env
            .processor
            .session_manager
            .create_child_session(
                self.env.working_dir.clone(),
                &self.env.run_session_id,
                SessionKind::Workflow,
            )
            .unwrap()
            .id
    }

    /// Runs `command` in a session of its own.
    async fn command(&self, command: &str) -> CommandEnd {
        run_command(&self.env, &self.command_session(), command, None).await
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

    let end = run_command(&f.env, &f.command_session(), "sleep 5", Some(1)).await;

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
            end = run_command(&f.env, &session, MARK, None) => end,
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
    let (code, output) = exited(run_command(&f.env, session, "pwd", None).await);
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

    exited(run_command(&f.env, &a, "cd sub", None).await);
    assert_eq!(folder(&f, &b).await, root);

    // `Bash` starts in the folder saved for the session, so a change saved
    // for one step must be read back by that step alone.
    let saved = codemason_tools_core::bash::state_file_path(&a);
    std::fs::write(&saved, "CODEMASON_PWD=sub\n").unwrap();
    assert_eq!(folder(&f, &a).await, "sub");
    assert_eq!(folder(&f, &b).await, root);

    for session in [a, b] {
        let state = codemason_tools_core::bash::state_file_path(&session);
        std::fs::remove_file(state).unwrap();
    }
}
