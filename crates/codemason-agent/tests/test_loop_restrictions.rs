//! Integration tests for per-loop tool-set and scope restriction (spec
//! `agentloop`, task T-009 / FR-008, FR-009, FR-021, FR-022):
//!
//! - a call outside the loop's tool set returns a denial observation
//!   (tool out of scope) and is not executed (FR-009),
//! - a write to a read-only-constrained path returns a denial observation
//!   and does not modify the file (FR-021),
//! - a file operation outside the configured scope boundaries returns a
//!   denial observation (FR-022),
//! - in-tool-set, in-scope calls execute normally.
//!
//! The mock provider scripts one named tool call followed by a text-only
//! reply, so the loop exercises exactly one restriction-relevant action per
//! scenario. Denial observations surface as tool errors in the conversation
//! and must not terminate the loop by themselves.

#[path = "support/processor_fixture.rs"]
mod processor_fixture;
#[path = "support/scripted_llm.rs"]
mod scripted_llm;

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use anyhow::Result;
use codemason_agent::agent::AgentInfo;
use codemason_agent::agent::ModelRef;
use codemason_agent::event::Event;
use codemason_agent::event::EventBus;
use codemason_agent::llm::ChatRequest;
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::ProviderRegistry;
use codemason_agent::session::SessionManager;
use codemason_agent::session::loop_state::LoopSpec;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::tool;
use codemason_types::ThinkingConfig;
use codemason_types::ThinkingLevel;
use scripted_llm::{ScriptedProvider, ScriptedReply};

// --- Unit-level restriction tests (LoopSpec::deny_reason) -------------------

/// The working directory the unit-level checks resolve paths against.
fn wd() -> &'static std::path::Path {
    std::path::Path::new("/work")
}

#[test]
fn test_deny_reason_out_of_tool_set_is_tool_out_of_scope() {
    let mut spec = LoopSpec::new("coder", "goal");
    spec.tool_set = vec!["read".to_string(), "Grep".to_string()];
    let reason = spec
        .deny_reason("Bash", &serde_json::json!({"command": "ls -la"}), wd())
        .expect("bash is outside the tool set");
    assert!(reason.contains("tool out of scope"), "reason: {reason}");
    assert!(reason.contains("Bash"), "reason names the tool: {reason}");
    assert!(
        reason.contains("outside the loop's tool set"),
        "reason explains the tool set: {reason}"
    );
}

#[test]
fn test_deny_reason_mandatory_safety_tools_stay_allowed() {
    let mut spec = LoopSpec::new("coder", "goal");
    spec.tool_set = vec!["read".to_string()];
    // FR-008: mandatory safety tools (think, memory) are always allowed even
    // under a restricted tool set.
    assert!(
        spec.deny_reason("think", &serde_json::json!({"thought": "x"}), wd())
            .is_none()
    );
    assert!(
        spec.deny_reason("memory_store", &serde_json::json!({"content": "x"}), wd())
            .is_none()
    );
    // Other tools remain denied.
    assert!(
        spec.deny_reason("list", &serde_json::json!({}), wd())
            .is_some()
    );
}

#[test]
fn test_deny_reason_no_tool_set_allows_every_tool() {
    let spec = LoopSpec::new("coder", "goal");
    assert!(
        spec.deny_reason("Bash", &serde_json::json!({"command": "cargo test"}), wd())
            .is_none()
    );
    assert!(
        spec.deny_reason("Write", &serde_json::json!({"path": "x.md"}), wd())
            .is_none()
    );
}

#[test]
fn test_deny_reason_write_to_read_only_path() {
    let mut spec = LoopSpec::new("coder", "goal");
    spec.read_only = vec!["tests/**".to_string()];
    let reason = spec
        .deny_reason(
            "Write",
            &serde_json::json!({"path": "tests/test_foo.rs", "content": "boom"}),
            wd(),
        )
        .expect("Write to a read-only path is denied");
    assert!(reason.contains("read-only"), "reason: {reason}");
    assert!(
        reason.contains("constraint violation"),
        "reason labels the violation: {reason}"
    );
    // Read-only checks never deny reads.
    assert!(
        spec.deny_reason(
            "read",
            &serde_json::json!({"path": "tests/test_foo.rs"}),
            wd()
        )
        .is_none()
    );
}

#[test]
fn test_deny_reason_edit_legacy_alias_and_multi_edit() {
    let mut spec = LoopSpec::new("coder", "goal");
    spec.read_only = vec!["docs/**".to_string()];
    // Canonical name.
    let canonical = spec.deny_reason(
        "multi_edit",
        &serde_json::json!({"edits": [{"file_path": "docs/guide.md", "old_string": "a", "new_string": "b"}]}), wd()
    );
    assert!(canonical.is_some(), "multi_edit to read-only path denied");
    // Legacy alias registered under a different tool name.
    let legacy = spec.deny_reason(
        "multiedit",
        &serde_json::json!({"edits": [{"path": "docs/guide.md", "old_str": "a", "new_str": "b"}]}),
        wd(),
    );
    assert!(legacy.is_some(), "multiedit to read-only path denied");
}

#[test]
fn test_deny_reason_move_source_and_destination_checked() {
    let mut spec = LoopSpec::new("coder", "goal");
    spec.read_only = vec!["tests/**".to_string()];
    let reason = spec
        .deny_reason(
            "move_file",
            &serde_json::json!({"source": "src/a.rs", "destination": "tests/a.rs"}),
            wd(),
        )
        .expect("move INTO a read-only path is denied");
    assert!(
        reason.contains("tests/a.rs"),
        "reason names the target: {reason}"
    );
}

#[test]
fn test_deny_reason_patch_tools_see_payload_targets() {
    let mut spec = LoopSpec::new("coder", "goal");
    spec.read_only = vec!["tests/**".to_string()];

    // apply_patch names its target only inside the patch payload.
    let apply_reason = spec
        .deny_reason(
            "apply_patch",
            &serde_json::json!({
                "patch": "*** Begin Patch\n*** Update File: tests/a.rs\n@@\n-a\n+b\n*** End Patch"
            }),
            wd(),
        )
        .expect("apply_patch to a read-only path is denied");
    assert!(apply_reason.contains("read-only"), "reason: {apply_reason}");
    assert!(
        apply_reason.contains("tests/a.rs"),
        "reason: {apply_reason}"
    );

    // `patch` names its target in the unified diff.
    let patch_reason = spec
        .deny_reason(
            "patch",
            &serde_json::json!({
                "patch": "--- a/tests/x.rs\n+++ b/tests/x.rs\n@@ -1,1 +1,1 @@\n-old\n+new\n"
            }),
            wd(),
        )
        .expect("patch to a read-only path is denied");
    assert!(patch_reason.contains("read-only"), "reason: {patch_reason}");
    assert!(
        patch_reason.contains("tests/x.rs"),
        "reason: {patch_reason}"
    );

    // A scope glob catches them too, and an in-scope target still passes.
    let mut scoped = LoopSpec::new("coder", "goal");
    scoped.scope = vec!["src/**".to_string()];
    let reason = scoped
        .deny_reason(
            "apply_patch",
            &serde_json::json!({
                "patch": "*** Begin Patch\n*** Add File: tests/new.rs\n+x\n*** End Patch"
            }),
            wd(),
        )
        .expect("apply_patch outside the scope is denied");
    assert!(reason.contains("scope violation"), "reason: {reason}");
    assert!(
        scoped
            .deny_reason(
                "apply_patch",
                &serde_json::json!({
                    "patch": "*** Begin Patch\n*** Add File: src/new.rs\n+x\n*** End Patch"
                }),
                wd(),
            )
            .is_none()
    );
}

#[test]
fn test_deny_reason_scope_violation_on_file_operation() {
    let mut spec = LoopSpec::new("coder", "goal");
    spec.scope = vec!["src/**".to_string()];
    let reason = spec
        .deny_reason(
            "Write",
            &serde_json::json!({"path": "target/out.txt", "content": "x"}),
            wd(),
        )
        .expect("Write outside the scope is denied");
    assert!(reason.contains("scope violation"), "reason: {reason}");
    assert!(
        reason.contains("outside the loop's scope"),
        "reason explains the scope: {reason}"
    );
    // In-scope path passes.
    assert!(
        spec.deny_reason("Write", &serde_json::json!({"path": "src/main.rs"}), wd())
            .is_none()
    );
}

#[test]
fn test_deny_reason_scope_applies_to_read_operations_too() {
    let mut spec = LoopSpec::new("coder", "goal");
    spec.scope = vec!["src/**".to_string()];
    // FR-022 restricts loop file *access*, not only writes.
    let reason = spec
        .deny_reason("read", &serde_json::json!({"path": "/etc/passwd"}), wd())
        .expect("out-of-scope read denied");
    assert!(reason.contains("scope violation"), "reason: {reason}");
}

#[test]
fn test_deny_reason_bash_sub_command_write_to_read_only_path() {
    let mut spec = LoopSpec::new("coder", "goal");
    spec.read_only = vec!["tests/**".to_string()];
    let reason = spec
        .deny_reason(
            "Bash",
            &serde_json::json!({"command": "cargo test && rm tests/test_foo.rs"}),
            wd(),
        )
        .expect("bash rm of a read-only path is denied");
    assert!(reason.contains("read-only"), "reason: {reason}");
    // Reading commands are fine.
    assert!(
        spec.deny_reason(
            "Bash",
            &serde_json::json!({"command": "ls tests/ && cargo test"}),
            wd()
        )
        .is_none()
    );
}

#[test]
fn test_deny_reason_bash_out_of_scope_path_token() {
    let mut spec = LoopSpec::new("coder", "goal");
    spec.scope = vec!["src/**".to_string()];
    let reason = spec
        .deny_reason(
            "Bash",
            &serde_json::json!({"command": "cat /etc/hostname"}),
            wd(),
        )
        .expect("Bash touching an out-of-scope path is denied");
    assert!(reason.contains("scope violation"), "reason: {reason}");
}

/// A reading command that only redirects its output is not a write to the
/// paths it reads: only the redirection target is checked against read-only.
#[test]
fn test_deny_reason_bash_redirected_read_of_read_only_path_allowed() {
    let mut spec = LoopSpec::new("coder", "goal");
    spec.read_only = vec!["tests/**".to_string()];
    for command in [
        "grep foo tests/test_a.rs > /dev/null",
        "cat tests/x.rs 2>/dev/null",
        "grep foo tests/test_a.rs > out.log 2>&1",
    ] {
        assert_eq!(
            spec.deny_reason("Bash", &serde_json::json!({ "command": command }), wd()),
            None,
            "redirected read must be allowed: {command}"
        );
    }
    // Redirecting INTO a read-only path is still a write, even when another
    // redirection (`2>&1`) follows it.
    for command in [
        "echo x > tests/a.rs",
        "echo x >tests/a.rs 2>&1",
        "echo x > tests/a.rs 2>/dev/null",
    ] {
        let reason = spec
            .deny_reason("Bash", &serde_json::json!({ "command": command }), wd())
            .unwrap_or_default();
        assert!(reason.contains("read-only"), "{command}: reason: {reason}");
    }
}

/// Redirection tokens (`2>/dev/null`, `> /dev/null`) are not file operations
/// subject to the scope boundary.
#[test]
fn test_deny_reason_bash_dev_null_redirection_not_scope_violation() {
    let mut spec = LoopSpec::new("coder", "goal");
    spec.scope = vec!["src/**".to_string()];
    for command in [
        "cargo test 2>/dev/null",
        "ls src/ > /dev/null",
        "cargo build &>/dev/null",
    ] {
        assert_eq!(
            spec.deny_reason("Bash", &serde_json::json!({ "command": command }), wd()),
            None,
            "discarding output must not be a scope violation: {command}"
        );
    }
    // A redirection to a real out-of-scope file is still a scope violation.
    let reason = spec
        .deny_reason(
            "Bash",
            &serde_json::json!({"command": "ls 2>/var/log/x"}),
            wd(),
        )
        .unwrap_or_default();
    assert!(reason.contains("scope violation"), "reason: {reason}");
}

/// File-mutating bash commands on bare filenames (no `/`) are checked
/// against read-only globs like the equivalent Write/Edit call.
#[test]
fn test_deny_reason_bash_write_to_bare_read_only_filename() {
    let mut spec = LoopSpec::new("coder", "goal");
    spec.read_only = vec!["Cargo.toml".to_string(), "*.lock".to_string()];
    for command in [
        "rm Cargo.lock",
        "mv Cargo.toml x",
        "sed -i s/a/b/ Cargo.toml",
        "cargo fmt && rm -f 'Cargo.lock'",
    ] {
        let reason = spec
            .deny_reason("Bash", &serde_json::json!({ "command": command }), wd())
            .unwrap_or_default();
        assert!(reason.contains("read-only"), "{command}: reason: {reason}");
    }
    // Reading a bare read-only filename stays allowed.
    assert_eq!(
        spec.deny_reason(
            "Bash",
            &serde_json::json!({"command": "cat Cargo.toml"}),
            wd()
        ),
        None
    );
}

/// A source path keeps its scope check when a redirection is glued to it
/// (`key>/dev/null`) or when a quoted / escaped filename contains a
/// redirection character (`'outside/a>b'`).
#[test]
fn test_deny_reason_bash_scope_keeps_paths_beside_redirections() {
    let mut spec = LoopSpec::new("coder", "goal");
    spec.scope = vec!["src/**".to_string()];
    for command in [
        "cat secrets/key>/dev/null",
        "cat secrets/key 2>/dev/null",
        "cat 'outside/a>b'",
        "cat \"outside/a<b\"",
        "cat outside/a\\>b",
        "cat < outside/in.txt",
        "cat src/a.rs >>outside/log",
    ] {
        let reason = spec
            .deny_reason("Bash", &serde_json::json!({ "command": command }), wd())
            .unwrap_or_default();
        assert!(
            reason.contains("scope violation"),
            "{command}: reason: {reason}"
        );
    }
    for command in ["cat src/a.rs>/dev/null", "cat 'src/a>b' 2>&1 | head"] {
        assert_eq!(
            spec.deny_reason("Bash", &serde_json::json!({ "command": command }), wd()),
            None,
            "in-scope command must be allowed: {command}"
        );
    }
}

/// A write command's operands stay protected when a redirection is glued to
/// them, when they are quoted with redirection characters, and when they
/// start with `-` after the `--` option terminator.
#[test]
fn test_deny_reason_bash_read_only_keeps_operands_beside_redirections() {
    let mut spec = LoopSpec::new("coder", "goal");
    spec.read_only = vec!["tests/**".to_string(), "*.txt".to_string()];
    for command in [
        "rm tests/a.rs>/dev/null",
        "rm 'tests/a<b'",
        "rm tests/a\\>b",
        "rm -f -- -notes.txt",
        "echo x >| tests/a.rs",
        "echo x &>>tests/a.rs",
    ] {
        let reason = spec
            .deny_reason("Bash", &serde_json::json!({ "command": command }), wd())
            .unwrap_or_default();
        assert!(reason.contains("read-only"), "{command}: reason: {reason}");
    }
    // Reading from a read-only file via `<` is not a write.
    assert_eq!(
        spec.deny_reason(
            "Bash",
            &serde_json::json!({"command": "wc -l < tests/a.rs > out.log"}),
            wd()
        ),
        None
    );
}

/// A write nested in a command substitution, a process substitution, a
/// subshell or a compound-command keyword is still a write: the shell runs it
/// before (or as part of) the visible command.
#[test]
fn test_deny_reason_bash_read_only_sees_nested_commands() {
    let mut spec = LoopSpec::new("coder", "goal");
    spec.read_only = vec!["tests/**".to_string()];
    for command in [
        "echo $(rm tests/a.rs)",
        "echo \"$(rm tests/a.rs)\"",
        "echo `rm tests/a.rs`",
        "echo \"`rm tests/a.rs`\"",
        "echo $(cat x; rm tests/a.rs)",
        "echo $(echo $(rm tests/a.rs))",
        "diff <(rm tests/a.rs) b",
        "(rm tests/a.rs)",
        "{ rm tests/a.rs; }",
        "if true; then rm tests/a.rs; fi",
        "for f in x; do rm tests/a.rs; done",
        "! rm tests/a.rs",
    ] {
        let reason = spec
            .deny_reason("Bash", &serde_json::json!({ "command": command }), wd())
            .unwrap_or_default();
        assert!(reason.contains("read-only"), "{command}: reason: {reason}");
    }
    // Quoted text is not executed.
    for command in ["echo '$(rm tests/a.rs)'", "echo \"\\$(rm tests/a.rs)\""] {
        assert_eq!(
            spec.deny_reason("Bash", &serde_json::json!({ "command": command }), wd()),
            None,
            "{command}"
        );
    }
}

/// The scope check sees paths read inside a command substitution.
#[test]
fn test_deny_reason_bash_scope_sees_nested_commands() {
    let mut spec = LoopSpec::new("coder", "goal");
    spec.scope = vec!["src/**".to_string()];
    for command in [
        "cat \"src/$(cat secrets/key)\"",
        "cat src/`cat secrets/key`",
        "cat src/$(cat secrets/key)",
    ] {
        let reason = spec
            .deny_reason("Bash", &serde_json::json!({ "command": command }), wd())
            .unwrap_or_default();
        assert!(reason.contains("scope"), "{command}: reason: {reason}");
    }
    assert_eq!(
        spec.deny_reason(
            "Bash",
            &serde_json::json!({"command": "echo $(cat src/a.rs)"}),
            wd()
        ),
        None
    );
}

// --- Integration: the permission layer denies and observes ------------------

type MakeProcessorResult = (
    SessionProcessor,
    std::path::PathBuf,
    Arc<Mutex<Vec<ChatRequest>>>,
);

/// Build a processor whose provider replays `replies`.
fn make_processor(
    event_bus: Arc<EventBus>,
    replies: Vec<ScriptedReply>,
) -> Result<MakeProcessorResult> {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let mut provider_registry = ProviderRegistry::new();
    provider_registry.register(Box::new(ScriptedProvider {
        replies: Arc::new(Mutex::new(replies)),
        shared_captured: Arc::clone(&captured),
        thinking_config: Some(ThinkingConfig::new(ThinkingLevel::Auto)),
        ..Default::default()
    }));

    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let session_manager = Arc::new(SessionManager::new(storage, event_bus.clone()));
    let processor = processor_fixture::processor(
        session_manager,
        Arc::new(provider_registry),
        Arc::new(tool::create_default_registry()),
        Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![]))),
        event_bus,
        Some(serde_json::from_str(r#"{"loop":{"judge":false}}"#).expect("valid config JSON")),
    );
    let tmp = crate::test_temp_dir().expect("tempdir");
    Ok((processor, tmp.path().to_path_buf(), captured))
}

/// Drain every `LoopTerminated` event from the bus.
fn drain_terminated(rx: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<Event> {
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if matches!(event, Event::LoopTerminated { .. }) {
            events.push(event);
        }
    }
    events
}

fn make_agent() -> AgentInfo {
    let mut agent = AgentInfo::new("general", "General");
    agent.model = Some(ModelRef {
        provider_id: "ollama".to_string(),
        model_id: "qwen3:latest".to_string(),
    });
    agent
}

/// Collect the denial/error text of every tool-call part in the saved reply.
fn tool_result_texts(reply: &codemason_agent::message::Message) -> Vec<String> {
    reply
        .parts
        .iter()
        .filter_map(|part| match part {
            codemason_agent::message::MessagePart::ToolCall { state, .. } => state.error.clone(),
            _ => None,
        })
        .collect()
}

/// FR-009: with `tool_set: ["read"]`, a scripted `Bash` call is denied with a
/// "tool out of scope" observation, never executed, and the loop continues to
/// the text-only reply which completes the run normally.
#[tokio::test]
async fn test_out_of_tool_set_call_returns_denial_observation() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(64));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, captured) = make_processor(
        event_bus.clone(),
        vec![
            ScriptedReply::ToolCallNamed {
                name: "Bash",
                args: r#"{"command": "echo pwned > pwned.txt"}"#.to_string(),
            },
            ScriptedReply::TextOnly("gave up"),
        ],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let mut spec = LoopSpec::new("general", "run a shell command");
    spec.tool_set = vec!["read".to_string()];
    processor.start_loop(&session.id, spec).await;

    let reply = processor
        .process_message(
            &session.id,
            "go",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("process_message should finalise cleanly");

    // Exactly two requests: denial observation appended, loop continued, then
    // the text-only reply ended the run (completed).
    assert_eq!(
        captured.lock().expect("captured lock").len(),
        2,
        "the denial observation must be appended and the loop must continue"
    );

    // The denial observation reached the model context / the tool part.
    let texts = tool_result_texts(&reply);
    assert!(
        texts.iter().any(|t| t.contains("tool out of scope")),
        "expected a tool-out-of-scope denial observation, got: {texts:?}"
    );

    // The denied tool never executed.
    assert!(
        !session.directory.join("pwned.txt").exists(),
        "the denied bash call must not execute"
    );

    // The loop terminated normally on the following text-only reply.
    let terminated = drain_terminated(&mut rx);
    assert_eq!(terminated.len(), 1, "loop terminated exactly once");
    let Event::LoopTerminated { status, .. } = terminated.into_iter().next().expect("one event")
    else {
        unreachable!("filtered to LoopTerminated");
    };
    assert_eq!(status, "completed");
    Ok(())
}

/// FR-021: with `read_only: ["tests/**"]`, a scripted `Write` to a protected
/// path returns a read-only constraint observation and does not modify the
/// file. The loop continues and completes on the following text-only reply.
#[tokio::test]
async fn test_write_to_read_only_path_denied_with_observation() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(64));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, captured) = make_processor(
        event_bus.clone(),
        vec![
            ScriptedReply::ToolCallNamed {
                name: "Write",
                args: r#"{"path": "tests/protected.rs", "content": "boom"}"#.to_string(),
            },
            ScriptedReply::TextOnly("done instead"),
        ],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir.clone())
        .expect("session created");
    // The protected file pre-exists with known content.
    std::fs::create_dir_all(working_dir.join("tests")).expect("mkdir tests");
    std::fs::write(working_dir.join("tests/protected.rs"), "original").expect("seed file");

    let mut spec = LoopSpec::new("general", "fix the failing test");
    spec.read_only = vec!["tests/**".to_string()];
    processor.start_loop(&session.id, spec).await;

    let reply = processor
        .process_message(
            &session.id,
            "go",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("process_message should finalise cleanly");

    assert_eq!(
        captured.lock().expect("captured lock").len(),
        2,
        "denial observation appended, then the loop continued to completion"
    );

    let texts = tool_result_texts(&reply);
    assert!(
        texts.iter().any(|t| t.contains("read-only")),
        "expected a read-only constraint observation, got: {texts:?}"
    );

    // The protected file is untouched.
    assert_eq!(
        std::fs::read_to_string(working_dir.join("tests/protected.rs")).expect("reread"),
        "original",
        "FR-021: the read-only file must not be modified"
    );

    let terminated = drain_terminated(&mut rx);
    assert_eq!(terminated.len(), 1, "loop terminated exactly once");
    let Event::LoopTerminated { status, .. } = terminated.into_iter().next().expect("one event")
    else {
        unreachable!("filtered to LoopTerminated");
    };
    assert_eq!(status, "completed");
    Ok(())
}

/// FR-022: with `scope: ["src/**"]`, a scripted `read` outside the scope
/// returns a scope-violation observation. The loop continues and completes.
#[tokio::test]
async fn test_out_of_scope_file_operation_denied_with_observation() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(64));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, captured) = make_processor(
        event_bus.clone(),
        vec![
            ScriptedReply::ToolCallNamed {
                name: "read",
                args: r#"{"path": "/etc/hostname"}"#.to_string(),
            },
            ScriptedReply::TextOnly("understood"),
        ],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let mut spec = LoopSpec::new("general", "inspect the source");
    spec.scope = vec!["src/**".to_string()];
    processor.start_loop(&session.id, spec).await;

    let reply = processor
        .process_message(
            &session.id,
            "go",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("process_message should finalise cleanly");

    assert_eq!(
        captured.lock().expect("captured lock").len(),
        2,
        "denial observation appended, then the loop continued to completion"
    );

    let texts = tool_result_texts(&reply);
    assert!(
        texts
            .iter()
            .any(|t| t.contains("scope violation") && t.contains("outside the loop's scope")),
        "expected a scope-violation observation, got: {texts:?}"
    );

    let terminated = drain_terminated(&mut rx);
    assert_eq!(terminated.len(), 1, "loop terminated exactly once");
    let Event::LoopTerminated { status, .. } = terminated.into_iter().next().expect("one event")
    else {
        unreachable!("filtered to LoopTerminated");
    };
    assert_eq!(status, "completed");
    Ok(())
}

/// FR-008: with `tool_set: ["read"]`, the wire tool definitions offered to
/// the loop are restricted to the set plus the mandatory safety tools -
/// `Bash` is not among them while `think` (always allowed) is.
#[tokio::test]
async fn test_tool_set_restricts_loop_tool_surface() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(64));
    let (processor, working_dir, captured) =
        make_processor(event_bus.clone(), vec![ScriptedReply::TextOnly("ack")])?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let mut spec = LoopSpec::new("general", "list the source files");
    spec.tool_set = vec!["read".to_string()];
    processor.start_loop(&session.id, spec).await;

    let mut agent = make_agent();
    agent.mode = codemason_agent::agent::AgentMode::Subagent;
    processor
        .process_message(&session.id, "go", &agent, Arc::new(AtomicBool::new(false)))
        .await
        .expect("process_message should finalise cleanly");

    let requests = captured.lock().expect("captured lock");
    let first = requests.first().expect("at least one request");
    let names: Vec<&str> = first.tools.iter().map(|tool| tool.name.as_str()).collect();
    assert!(
        !names.contains(&"Bash"),
        "the loop's tool surface must exclude out-of-set tools, got: {names:?}"
    );
    assert!(
        names.contains(&"read"),
        "the configured tool set is included, got: {names:?}"
    );
    assert!(
        names.contains(&"think"),
        "mandatory safety tools stay available (FR-008), got: {names:?}"
    );
    Ok(())
}

/// Restriction denials are observations, not terminations: the tracker
/// survives a denied call and the loop's stop condition still fires on the
/// following text-only response (no extra LoopTerminated, no budget loss).
#[tokio::test]
async fn test_denial_observation_does_not_terminate_loop() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(64));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, captured) = make_processor(
        event_bus.clone(),
        vec![
            ScriptedReply::ToolCallNamed {
                name: "Write",
                args: r#"{"path": "tests/locked.rs", "content": "x"}"#.to_string(),
            },
            ScriptedReply::ToolCallNamed {
                name: "Write",
                args: r#"{"path": "tests/locked.rs", "content": "y"}"#.to_string(),
            },
            ScriptedReply::TextOnly("done"),
        ],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let mut spec = LoopSpec::new("general", "make the test pass");
    spec.read_only = vec!["tests/**".to_string()];
    processor.start_loop(&session.id, spec).await;

    processor
        .process_message(
            &session.id,
            "go",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("process_message should finalise cleanly");

    // Three requests: two denied observations, then the text-only completion.
    assert_eq!(
        captured.lock().expect("captured lock").len(),
        3,
        "denials are observations; the loop keeps iterating until the goal"
    );

    let terminated = drain_terminated(&mut rx);
    assert_eq!(terminated.len(), 1, "terminated exactly once");
    let Event::LoopTerminated {
        status, iterations, ..
    } = terminated.into_iter().next().expect("one event")
    else {
        unreachable!("filtered to LoopTerminated");
    };
    assert_eq!(status, "completed");
    assert_eq!(iterations, 3, "every iteration counted");
    Ok(())
}

/// FR-008 in the other direction: with no tool-set configured the loop's
/// requests offer the full registry (loop restrictions stay out of the way).
#[tokio::test]
async fn test_no_tool_set_offers_full_tool_surface() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(64));
    let (processor, working_dir, captured) =
        make_processor(event_bus.clone(), vec![ScriptedReply::TextOnly("ack")])?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    processor
        .start_loop(&session.id, LoopSpec::new("general", "explore"))
        .await;

    let mut agent = make_agent();
    agent.mode = codemason_agent::agent::AgentMode::Subagent;
    processor
        .process_message(&session.id, "go", &agent, Arc::new(AtomicBool::new(false)))
        .await
        .expect("process_message should finalise cleanly");

    let requests = captured.lock().expect("captured lock");
    let first = requests.first().expect("at least one request");
    let names: Vec<&str> = first.tools.iter().map(|tool| tool.name.as_str()).collect();
    assert!(
        names.contains(&"Bash"),
        "without a tool set every tool is offered, got: {names:?}"
    );
    Ok(())
}

/// Denials must apply even under auto-approve (FR-024): the loop restriction
/// is structural, not a prompt decision.
#[tokio::test]
async fn test_denial_applies_under_auto_approve() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(64));
    let (mut processor, working_dir, _captured) = make_processor(
        event_bus.clone(),
        vec![
            ScriptedReply::ToolCallNamed {
                name: "Write",
                args: r#"{"path": "tests/blocked.rs", "content": "x"}"#.to_string(),
            },
            ScriptedReply::TextOnly("done"),
        ],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir.clone())
        .expect("session created");
    std::fs::create_dir_all(working_dir.join("tests")).expect("mkdir tests");

    let mut spec = LoopSpec::new("general", "write the test");
    spec.read_only = vec!["tests/**".to_string()];
    processor.start_loop(&session.id, spec).await;

    // Auto-approve mode: the permission layer would allow everything.
    processor.auto_approve = true;

    let reply = processor
        .process_message(
            &session.id,
            "go",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("process_message should finalise cleanly");

    let texts = tool_result_texts(&reply);
    assert!(
        texts.iter().any(|t| t.contains("read-only")),
        "the denial must apply in auto-approve mode (FR-024), got: {texts:?}"
    );
    assert!(
        !working_dir.join("tests/blocked.rs").exists(),
        "the denied write must not execute even under auto-approve"
    );
    Ok(())
}

// --- Path spelling and the default scope (FR-021, FR-022) ------------------

/// A write tool call to `path`.
fn write_to(path: &str) -> serde_json::Value {
    serde_json::json!({"file_path": path, "content": "x"})
}

#[test]
fn test_deny_reason_read_only_holds_for_every_spelling_of_a_path() {
    let mut spec = LoopSpec::new("coder", "goal");
    spec.read_only = vec!["tests/**".to_string()];
    for path in [
        "tests/a.rs",
        "./tests/a.rs",
        "/work/tests/a.rs",
        "src/../tests/a.rs",
        "/work/src/../tests/a.rs",
    ] {
        let reason = spec
            .deny_reason("Write", &write_to(path), wd())
            .unwrap_or_else(|| panic!("write to {path} must be denied"));
        assert!(reason.contains("read-only"), "{path}: {reason}");
    }
}

#[test]
fn test_deny_reason_bash_write_read_only_holds_for_absolute_path() {
    let mut spec = LoopSpec::new("coder", "goal");
    spec.read_only = vec!["tests/**".to_string()];
    let reason = spec
        .deny_reason(
            "Bash",
            &serde_json::json!({"command": "rm /work/tests/a.rs"}),
            wd(),
        )
        .expect("rm of a read-only file by absolute path must be denied");
    assert!(reason.contains("read-only"), "reason: {reason}");
}

#[test]
fn test_deny_reason_scope_accepts_absolute_path_inside_scope() {
    let mut spec = LoopSpec::new("coder", "goal");
    spec.scope = vec!["src/**".to_string()];
    assert_eq!(
        spec.deny_reason(
            "read",
            &serde_json::json!({"path": "/work/src/main.rs"}),
            wd()
        ),
        None
    );
    assert!(
        spec.deny_reason(
            "read",
            &serde_json::json!({"path": "src/../docs/a.md"}),
            wd()
        )
        .is_some(),
        "`..` cannot climb out of the scope"
    );
}

#[test]
fn test_deny_reason_default_scope_is_the_working_directory() {
    let spec = LoopSpec::new("coder", "goal");
    for path in ["/etc/passwd", "../other/a.rs", "/work/../other/a.rs"] {
        let reason = spec
            .deny_reason("Write", &write_to(path), wd())
            .unwrap_or_else(|| panic!("write to {path} must be denied"));
        assert!(reason.contains("scope violation"), "{path}: {reason}");
    }
    assert!(
        spec.deny_reason("read", &serde_json::json!({"path": "/etc/hosts"}), wd())
            .is_some(),
        "file tools cannot read outside the working directory either"
    );
    for path in ["src/a.rs", "./src/a.rs", "/work/src/a.rs"] {
        assert_eq!(
            spec.deny_reason("Write", &write_to(path), wd()),
            None,
            "{path}"
        );
    }
}

#[test]
fn test_deny_reason_default_scope_bash_limits_writes_only() {
    let spec = LoopSpec::new("coder", "goal");
    let bash =
        |command: &str| spec.deny_reason("Bash", &serde_json::json!({ "command": command }), wd());
    // Reading or running something outside the project is not a write.
    assert_eq!(bash("cat /etc/hosts"), None);
    assert_eq!(bash("/usr/bin/env python3 x.py 2>/dev/null"), None);
    // Writing outside it is denied.
    for command in ["touch /etc/x", "echo hi > ../x", "cp a.rs /tmp/b.rs"] {
        let reason = bash(command).unwrap_or_else(|| panic!("{command} must be denied"));
        assert!(reason.contains("scope violation"), "{command}: {reason}");
    }
    assert_eq!(bash("touch src/new.rs"), None);
}

// --- Bare relative bash writes, dd `of=`, bg spawns and `any` tool set --------

/// With a configured scope, a bash write to a bare relative target (no `/`)
/// is checked like any other write: `echo pwn > out.txt` and `rm notes.md`
/// must not bypass the scope globs.
#[test]
fn test_deny_reason_bash_scope_denies_bare_relative_write_targets() {
    let mut spec = LoopSpec::new("coder", "goal");
    spec.scope = vec!["src/**".to_string()];
    let bash =
        |command: &str| spec.deny_reason("Bash", &serde_json::json!({ "command": command }), wd());

    for command in ["echo pwn > out.txt", "rm notes.md", "touch build"] {
        let reason = bash(command).unwrap_or_else(|| panic!("{command} must be denied"));
        assert!(reason.contains("scope violation"), "{command}: {reason}");
    }
    for command in [
        "echo ok > src/out.txt",
        "rm src/notes.md",
        "touch src/new.rs",
    ] {
        assert_eq!(
            bash(command),
            None,
            "in-scope write must be allowed: {command}"
        );
    }
}

/// `dd`'s `of=` operand names the written file; the literal `of=tests/a.rs`
/// must resolve as `tests/a.rs` so a read-only target is protected.
#[test]
fn test_deny_reason_dd_of_operand_is_checked_as_a_path() {
    let mut spec = LoopSpec::new("coder", "goal");
    spec.read_only = vec!["tests/**".to_string()];
    let reason = spec
        .deny_reason(
            "Bash",
            &serde_json::json!({
                "command": "dd if=/dev/zero of=tests/a.rs bs=1 count=1"
            }),
            wd(),
        )
        .expect("dd writing a read-only target must be denied");
    assert!(reason.contains("read-only"), "reason: {reason}");
    assert_eq!(
        spec.deny_reason(
            "Bash",
            &serde_json::json!({
                "command": "dd if=/dev/zero of=src/a.rs bs=1 count=1"
            }),
            wd()
        ),
        None,
        "dd writing an unprotected target stays allowed"
    );
}

/// A background shell spawn (`bg` with `action: spawn`) runs its command
/// outside the loop's bash check unless it is classified as a shell tool too.
#[test]
fn test_deny_reason_bg_spawn_obeys_loop_constraints() {
    let mut spec = LoopSpec::new("coder", "goal");
    spec.read_only = vec!["tests/**".to_string()];
    let reason = spec
        .deny_reason(
            "bg",
            &serde_json::json!({"action": "spawn", "command": "rm tests/a.rs"}),
            wd(),
        )
        .expect("a bg spawn writing a read-only path must be denied");
    assert!(reason.contains("read-only"), "reason: {reason}");

    let mut scoped = LoopSpec::new("coder", "goal");
    scoped.scope = vec!["src/**".to_string()];
    let reason = scoped
        .deny_reason(
            "bg",
            &serde_json::json!({"action": "spawn", "command": "echo hi > out.txt"}),
            wd(),
        )
        .expect("a bg spawn writing outside the scope must be denied");
    assert!(reason.contains("scope violation"), "reason: {reason}");
    // Non-spawn bg actions run no command.
    assert_eq!(
        scoped.deny_reason("bg", &serde_json::json!({"action": "list"}), wd()),
        None
    );
    // The Bash alias is a shell tool too.
    let reason = spec
        .deny_reason(
            "run_code",
            &serde_json::json!({"command": "rm tests/a.rs"}),
            wd(),
        )
        .expect("run_code writing a read-only path must be denied");
    assert!(reason.contains("read-only"), "reason: {reason}");
}

/// `--tools any` names every tool, so it must neither deny tool calls as out
/// of scope nor advertise an empty tool surface.
#[test]
fn test_deny_reason_any_tool_set_allows_every_tool() {
    for entry in ["any", "Any", "ANY"] {
        let mut spec = LoopSpec::new("coder", "goal");
        spec.tool_set = vec![entry.to_string()];
        assert_eq!(
            spec.deny_reason("Bash", &serde_json::json!({"command": "ls"}), wd()),
            None,
            "{entry}: a tool call must not be out of scope"
        );
    }
}

/// A goal loop with `tool_set: ["any"]` must offer the full tool surface on
/// the wire, not just the pseudo entry (which matches no tool name).
#[tokio::test]
async fn test_tool_set_any_offers_every_tool() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(64));
    let (processor, working_dir, captured) =
        make_processor(event_bus.clone(), vec![ScriptedReply::TextOnly("ack")])?;
    let session = processor
        .session_manager
        .create_session(working_dir)
        .expect("session created");

    let mut spec = LoopSpec::new("general", "do anything");
    spec.tool_set = vec!["any".to_string()];
    processor.start_loop(&session.id, spec).await;

    let mut agent = make_agent();
    agent.mode = codemason_agent::agent::AgentMode::Subagent;
    processor
        .process_message(&session.id, "go", &agent, Arc::new(AtomicBool::new(false)))
        .await
        .expect("process_message should finalise cleanly");

    let requests = captured.lock().expect("captured lock");
    let first = requests.first().expect("at least one request");
    let names: Vec<&str> = first.tools.iter().map(|tool| tool.name.as_str()).collect();
    assert!(
        names.contains(&"Bash"),
        "`any` must offer every tool, got: {names:?}"
    );
    assert!(
        names.contains(&"read"),
        "`any` must offer every tool, got: {names:?}"
    );
    Ok(())
}

/// A workspace symlink is resolved for loop path checks: writing through
/// `src/helper -> ../tests/golden.rs` targets a read-only (and out-of-scope)
/// file and must be denied even though the spelling looks like `src/helper`.
#[cfg(unix)]
#[test]
fn test_deny_reason_follows_symlinks_for_read_only_and_scope() {
    let dir = crate::test_temp_dir().expect("dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("tests")).expect("tests dir");
    std::fs::write(root.join("tests/golden.rs"), "golden").expect("golden file");
    std::fs::create_dir_all(root.join("src")).expect("src dir");
    std::os::unix::fs::symlink("../tests/golden.rs", root.join("src/helper"))
        .expect("workspace symlink");

    let mut spec = LoopSpec::new("coder", "goal");
    spec.read_only = vec!["tests/**".to_string()];
    let reason = spec
        .deny_reason(
            "Write",
            &serde_json::json!({"path": "src/helper", "content": "boom"}),
            root,
        )
        .expect("a symlink into a read-only file is denied");
    assert!(reason.contains("read-only"), "reason: {reason}");

    let mut scoped = LoopSpec::new("coder", "goal");
    scoped.scope = vec!["src/**".to_string()];
    let scope_reason = scoped
        .deny_reason(
            "Write",
            &serde_json::json!({"path": "src/helper", "content": "boom"}),
            root,
        )
        .expect("writing through the link escapes the src/** scope");
    assert!(
        scope_reason.contains("scope violation"),
        "the resolved target (tests/golden.rs) is outside src/**: {scope_reason}"
    );
}
