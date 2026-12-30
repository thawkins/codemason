//! Deep coverage for `src/app/event_handler.rs`, `src/app/swarm.rs` and
//! `src/app/research.rs` branches the existing suites do not reach.
//!
//! The event-handler arms are driven through the PUBLIC
//! `App::handle_event` / `App::handle_key_event` / `App::handle_mouse_event`
//! entry points; the swarm and research dispatch arms through the PUBLIC
//! `App::execute_slash_command`. Nothing in `src/` is modified.
//!
//! Filesystem-touching tests run inside an isolated tempdir project (cwd +
//! `XDG_CONFIG_HOME` redirected by [`slash_support::enter_project`]) so a run
//! leaves the repository byte-identical. Env mutation is `unsafe` in edition
//! 2024 and the workspace denies `unsafe_code`, so this target opts back in
//! explicitly; the isolation harness holds a process-global mutex across the
//! async body, so `clippy::await_holding_lock` is also allowed here.
//!
//! Tests only - no production logic is touched.
#![allow(unsafe_code)]
#![cfg(test)]
#![allow(clippy::await_holding_lock)]

use crate::term_events::CrosstermAppExt;
use std::time::Duration;

use crate::term_events::{KeyCode, KeyEvent, KeyModifiers};

use codemason_agent::event::{Event, FinishReason};
use codemason_agent::mcp::{McpServer, McpStatus};
use codemason_agent::message::{Message, MessagePart, Role};
use codemason_agent::team::{Mailbox, MemberStatus, SwarmState, TeamConfig, TeamMember, TeamStore};
use codemason_app_core::app::App;
use codemason_app_core::app::{ProviderSetupStep, SpecImplState, SpecOutcome};
use codemason_app_core::status::StatusCategory;
use codemason_app_core::status_text;

#[path = "slash_support/mod.rs"]
mod slash_support;
#[path = "support/mod.rs"]
mod support;

use slash_support::{app_with_session, enter_project, last_message};

/// An app with a live session, no filesystem isolation.
fn new_app(session: &str) -> App {
    let mut app = support::make_app();
    app.session.session_id = Some(session.to_string());
    app
}

/// An app inside a fresh isolated tempdir project with a live session.
#[allow(clippy::type_complexity)]
fn isolated_app() -> (
    std::sync::MutexGuard<'static, ()>,
    slash_support::EnvGuard,
    tempfile::TempDir,
    App,
) {
    let (guard, env, temp) = enter_project(r#"{ "defaultAgent": "general" }"#);
    let app = app_with_session();
    (guard, env, temp, app)
}

/// Concatenated text of every text part in the message window.
fn joined_text(app: &App) -> String {
    app.session
        .messages
        .iter()
        .flat_map(|m| m.parts.iter())
        .filter_map(|p| match p {
            MessagePart::Text { text } => Some(text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// True when any log-panel entry contains `needle`.
fn logged(app: &App, needle: &str) -> bool {
    app.log_entries.iter().any(|e| e.message.contains(needle))
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn alt_key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::ALT)
}

fn member(name: &str, agent_id: &str) -> TeamMember {
    TeamMember::new(name, agent_id, "general")
}

fn mcp_server(id: &str, status: McpStatus) -> McpServer {
    McpServer {
        id: id.to_string(),
        config: codemason_agent::McpServerConfig::default(),
        status,
        tools: Vec::new(),
    }
}

// ===========================================================================
// MessageEnd - reverse-create chaining, plan delegation, autopilot
// ===========================================================================

#[tokio::test]
async fn message_end_cancelled_consumes_pending_reverse_create_folder() {
    let mut app = new_app("s1");
    app.session.pending_reverse_create = Some("newspec".to_string());
    app.session.pending_reverse_create_folder = Some("/tmp/scaffold".to_string());

    app.handle_event(Event::MessageEnd {
        session_id: "s1".to_string(),
        message_id: "m-cancel".to_string(),
        reason: FinishReason::Cancelled,
    })
    .await;

    assert_eq!(app.session.pending_reverse_create, None);
    assert_eq!(app.session.pending_reverse_create_folder, None);
    assert!(app.session.agent_halted, "a cancelled turn halts the agent");
    assert!(
        !joined_text(&app).contains("Generating specification"),
        "a cancelled turn must not chain into /spec create"
    );
}

/// Part of a prompt is no prompt for `/spec create`.
#[tokio::test]
async fn message_end_of_a_cut_off_reply_does_not_chain_into_spec_create() {
    for reason in [
        FinishReason::ContextWindow,
        FinishReason::Length,
        FinishReason::ContentFilter,
    ] {
        let mut app = new_app("s1");
        app.session.pending_reverse_create = Some("newspec".to_string());
        app.handle_event(Event::TextDelta {
            session_id: "s1".to_string(),
            text: "Build a widget".to_string(),
        })
        .await;

        app.handle_event(Event::MessageEnd {
            session_id: "s1".to_string(),
            message_id: "m-cut".to_string(),
            reason: reason.clone(),
        })
        .await;

        assert_eq!(app.session.pending_reverse_create, None);
        let text = joined_text(&app);
        assert!(text.contains("Build a widget"), "{reason}: it is kept");
        assert!(!text.contains("Generating specification"), "{reason}");
        assert!(
            text.contains("cut off") && text.contains("`/spec create newspec` was not run"),
            "{reason}: {text}"
        );
    }
}

#[tokio::test]
async fn message_end_reverse_create_with_folder_chains_into_spec_create() {
    let mut app = new_app("s1");
    app.session.pending_reverse_create = Some("newspec".to_string());
    app.session.pending_reverse_create_folder = Some("/tmp/scaffold".to_string());
    app.handle_event(Event::TextDelta {
        session_id: "s1".to_string(),
        text: "Build a widget service.".to_string(),
    })
    .await;

    app.handle_event(Event::MessageEnd {
        session_id: "s1".to_string(),
        message_id: "m-stop".to_string(),
        reason: FinishReason::Stop,
    })
    .await;

    assert_eq!(app.session.pending_reverse_create, None);
    assert_eq!(app.session.pending_reverse_create_folder, None);
    let text = joined_text(&app);
    assert!(
        text.contains("Generating specification"),
        "the chained /spec create should render its create message: {text}"
    );
}

#[tokio::test]
async fn message_end_pending_plan_task_delegates_to_the_plan_agent() {
    let mut app = new_app("s1");
    app.session.pending_plan_task =
        Some(("Plan the migration".to_string(), "src/db.rs".to_string()));

    app.handle_event(Event::MessageEnd {
        session_id: "s1".to_string(),
        message_id: "m-plan".to_string(),
        reason: FinishReason::Stop,
    })
    .await;

    assert_eq!(app.session.agent_name, "plan");
    assert_eq!(app.session.pending_plan_task, None);
    let text = joined_text(&app);
    assert!(text.contains("Context:"), "the context is appended: {text}");
    assert_eq!(
        app.session.agent_stack.len(),
        1,
        "the previous agent is stacked"
    );
}

#[tokio::test]
async fn plan_delegation_runs_with_the_read_only_limit() {
    let mut app = new_app("s1");
    app.execute_plan_delegation("s1", "Plan it".to_string(), String::new());
    assert_eq!(
        app.session.agent_info.tool_limit,
        codemason_agent::agent::ToolLimit::ReadOnly
    );
}

#[tokio::test]
async fn message_end_plan_delegation_without_plan_agent_logs_an_error() {
    let mut app = new_app("s1");
    app.cycleable_agents.retain(|a| a.name != "plan");
    app.session.pending_plan_task = Some(("Plan it".to_string(), String::new()));

    app.handle_event(Event::MessageEnd {
        session_id: "s1".to_string(),
        message_id: "m-plan-missing".to_string(),
        reason: FinishReason::Stop,
    })
    .await;

    assert!(logged(&app, "plan agent not found"), "logs the miss");
    assert_eq!(
        app.session.agent_stack.len(),
        0,
        "the pushed agent is popped"
    );
    assert_eq!(app.session.pending_plan_task, None);
}

#[tokio::test]
async fn message_end_autopilot_schedules_a_continuation() {
    let mut app = new_app("s1");
    app.session.autopilot_enabled = true;
    app.session.last_task_completed_at = None;
    app.session.autopilot_time_limit_secs = None;

    app.handle_event(Event::MessageEnd {
        session_id: "s1".to_string(),
        message_id: "m-auto".to_string(),
        reason: FinishReason::Stop,
    })
    .await;

    assert!(app.session.autopilot_pending_continue.is_some());
    assert_eq!(app.status, status_text::AUTOPILOT);
}

/// The next turn could end the same way, without end.
#[tokio::test]
async fn message_end_autopilot_stops_when_the_window_is_full() {
    let mut app = new_app("s1");
    app.session.autopilot_enabled = true;
    app.session.last_task_completed_at = None;
    app.session.autopilot_time_limit_secs = None;

    app.handle_event(Event::MessageEnd {
        session_id: "s1".to_string(),
        message_id: "m-auto-full".to_string(),
        reason: FinishReason::ContextWindow,
    })
    .await;

    assert!(!app.session.autopilot_enabled);
    assert_eq!(app.session.autopilot_pending_continue, None);
    let text = joined_text(&app);
    assert!(text.contains("Autopilot stopped"), "{text}");
    assert!(text.contains("context window is full"), "{text}");
    assert_eq!(app.status, status_text::AUTOPILOT_WINDOW_FULL);
}

#[tokio::test]
async fn message_end_autopilot_time_limit_stops_the_run() {
    let mut app = new_app("s1");
    app.session.autopilot_enabled = true;
    app.session.last_task_completed_at = None;
    app.session.autopilot_time_limit_secs = Some(0);
    app.session.autopilot_started_at = Some(
        std::time::Instant::now()
            .checked_sub(Duration::from_secs(5))
            .unwrap_or_else(std::time::Instant::now),
    );

    app.handle_event(Event::MessageEnd {
        session_id: "s1".to_string(),
        message_id: "m-auto-limit".to_string(),
        reason: FinishReason::Stop,
    })
    .await;

    assert!(!app.session.autopilot_enabled);
    assert_eq!(app.session.autopilot_started_at, None);
    assert_eq!(app.session.autopilot_pending_continue, None);
    assert_eq!(app.status, status_text::AUTOPILOT_TIME_LIMIT);
    assert!(joined_text(&app).contains("Autopilot stopped"));
}

// ===========================================================================
// Event arms the other suites leave untouched
// ===========================================================================

#[tokio::test]
async fn hook_warning_truncates_a_long_stderr_and_arms_expiry() {
    let mut app = new_app("s1");
    let long = "e".repeat(120);
    app.handle_event(Event::HookWarning {
        session_id: "s1".to_string(),
        hook_command: "lint.sh".to_string(),
        tool: "Write".to_string(),
        stderr: long.clone(),
    })
    .await;
    assert_eq!(
        app.status,
        status_text::hook_warning("Write", &format!("{}...", &long[..80])),
        "stderr over 80 chars is truncated"
    );
    assert!(app.status_set_at.is_some(), "the toast arms status expiry");

    let mut short = new_app("s1");
    short
        .handle_event(Event::HookWarning {
            session_id: "s1".to_string(),
            hook_command: "lint.sh".to_string(),
            tool: "read".to_string(),
            stderr: "short".to_string(),
        })
        .await;
    assert_eq!(short.status, status_text::hook_warning("read", "short"));
}

#[tokio::test]
async fn tool_result_flagged_sets_a_warn_status_and_error_log() {
    let mut app = new_app("s1");
    app.handle_event(Event::ToolResultFlagged {
        session_id: "s1".to_string(),
        tool: "Bash".to_string(),
        hook_command: "guard.sh".to_string(),
        reason: "secret detected".to_string(),
    })
    .await;
    assert_eq!(app.status, status_text::tool_flagged("Bash"));
    assert!(logged(
        &app,
        "[flag] tool Bash flagged by guard.sh: secret detected"
    ));
}

#[tokio::test]
async fn quota_update_records_the_percentage() {
    let mut app = new_app("s1");
    app.handle_event(Event::QuotaUpdate {
        session_id: "s1".to_string(),
        percent: 55.5,
    })
    .await;
    assert_eq!(app.quota_percent, Some(55.5));
    assert!(logged(&app, "quota: 55.5% used"));
}

#[tokio::test]
async fn router_classification_short_prompt_notes_the_requested_tier() {
    let mut app = new_app("s1");
    app.handle_event(Event::RouterClassification {
        session_id: "s1".to_string(),
        tier: "standard".to_string(),
        requested_tier: Some("simple".to_string()),
        model: "anthropic/claude".to_string(),
        composite_score: 0.25,
        prompt: "short prompt".to_string(),
        dimensions: vec![("length".to_string(), 0.5), ("depth".to_string(), 0.75)],
    })
    .await;
    assert_eq!(app.session.router_current_tier.as_deref(), Some("standard"));
    assert_eq!(
        app.session.router_current_model.as_deref(),
        Some("anthropic/claude")
    );
    let entry = app
        .log_entries
        .iter()
        .find(|e| e.message.starts_with("Router: bucket=standard"))
        .map(|e| e.message.clone())
        .unwrap_or_default();
    assert!(entry.contains("length=0.50, depth=0.75"), "dims: {entry}");
    assert!(entry.contains("(requested simple)"), "fallback: {entry}");
    assert!(entry.contains("prompt=\"short prompt\""), "prompt: {entry}");
}

#[tokio::test]
async fn provider_loading_finished_advances_the_setup_dialog() {
    let mut app = new_app("s1");
    app.provider_setup = Some(ProviderSetupStep::LoadingModels {
        provider_id: "ollama".to_string(),
        provider_name: "Ollama".to_string(),
    });

    app.handle_event(Event::ProviderLoadingFinished {
        provider_id: "ollama".to_string(),
        provider_name: "Ollama".to_string(),
        models: Vec::new(),
        error: None,
    })
    .await;

    assert!(app.model_loading_state.is_none());
    match app.provider_setup.as_ref() {
        Some(ProviderSetupStep::SelectModel { provider_id, .. }) => {
            assert_eq!(provider_id, "ollama");
        }
        other => panic!("expected SelectModel, got {other:?}"),
    }
    assert!(logged(&app, "Ollama model discovery finished (0 models)"));
}

#[tokio::test]
async fn model_download_finished_without_error_logs_the_success() {
    let mut app = new_app("s1");
    app.handle_event(Event::ModelDownloadStarted {
        provider_id: "ollama".to_string(),
        model_id: "llama3".to_string(),
        session_id: "s1".to_string(),
    })
    .await;
    assert!(app.model_download_state.is_some());

    app.handle_event(Event::ModelDownloadFinished {
        provider_id: "ollama".to_string(),
        model_id: "llama3".to_string(),
        session_id: "s1".to_string(),
        error: None,
    })
    .await;
    assert!(app.model_download_state.is_none());
    assert!(logged(&app, "Download finished for ollama/llama3"));
}

#[tokio::test]
async fn service_start_error_for_another_session_skips_the_chat_panel() {
    let mut app = new_app("s1");
    app.handle_event(Event::ServiceStartError {
        session_id: "other-session".to_string(),
        service: "ollama serve".to_string(),
        command_path: "/usr/bin/ollama".to_string(),
        stdout: "out".to_string(),
        stderr: "err".to_string(),
        error: "timed out".to_string(),
    })
    .await;
    assert!(
        !joined_text(&app).contains("failed to start"),
        "another session's failure stays out of this chat panel"
    );
    assert!(logged(&app, "ollama serve failed to start"));
    assert!(
        !app.status.contains(status_text::SERVICE_NOT_STARTED),
        "status: {}",
        app.status
    );
}

#[tokio::test]
async fn mcp_status_changed_updates_a_registered_server() {
    let mut app = new_app("s1");
    app.mcp_servers = vec![mcp_server("filesystem", McpStatus::Disabled)];

    app.handle_event(Event::McpStatusChanged {
        server_id: "filesystem".to_string(),
        status: "connected".to_string(),
    })
    .await;

    assert_eq!(app.mcp_servers[0].status, McpStatus::Connected);
    assert_eq!(
        app.mcp_status_map.get("filesystem"),
        Some(&McpStatus::Connected)
    );
}

#[tokio::test]
async fn mcp_server_enabled_changed_toggles_the_registered_server() {
    let mut app = new_app("s1");
    app.mcp_servers = vec![mcp_server("filesystem", McpStatus::Disabled)];

    app.handle_event(Event::McpServerEnabledChanged {
        server_id: "filesystem".to_string(),
        enabled: true,
    })
    .await;
    assert_eq!(app.mcp_enabled_map.get("filesystem"), Some(&true));
    assert_eq!(app.mcp_servers[0].status, McpStatus::Connected);

    app.handle_event(Event::McpServerEnabledChanged {
        server_id: "filesystem".to_string(),
        enabled: false,
    })
    .await;
    assert_eq!(app.mcp_enabled_map.get("filesystem"), Some(&false));
    assert_eq!(app.mcp_servers[0].status, McpStatus::Disabled);
}

#[tokio::test]
async fn permission_requested_duplicate_and_other_session_are_ignored() {
    let mut app = new_app("s1");
    for _ in 0..2 {
        app.handle_event(Event::PermissionRequested {
            session_id: "s1".to_string(),
            request_id: "p1".to_string(),
            permission: "file:write".to_string(),
            description: "write a file".to_string(),
            options: vec!["once".to_string()],
            tool_call: None,
            timeout_secs: None,
        })
        .await;
    }
    assert_eq!(
        app.session.permission_queue.len(),
        1,
        "the duplicate is dropped"
    );

    app.handle_event(Event::PermissionRequested {
        session_id: "other".to_string(),
        request_id: "p2".to_string(),
        permission: "file:write".to_string(),
        description: "other session".to_string(),
        options: Vec::new(),
        tool_call: None,
        timeout_secs: None,
    })
    .await;
    assert_eq!(
        app.session.permission_queue.len(),
        1,
        "another session is ignored"
    );
}

#[tokio::test]
async fn question_requested_clamps_an_out_of_range_default_index() {
    let mut app = new_app("s1");
    app.handle_event(Event::QuestionRequested {
        secret: false,
        session_id: "s1".to_string(),
        request_id: "q1".to_string(),
        question: "Pick one".to_string(),
        options: vec!["a".to_string(), "b".to_string()],
        default_index: Some(99),
    })
    .await;
    assert_eq!(app.session.questions.len(), 1);
    assert_eq!(
        app.session.questions[0].selected_index, 1,
        "clamped to the last option"
    );

    // A duplicate request id is dropped.
    app.handle_event(Event::QuestionRequested {
        secret: false,
        session_id: "s1".to_string(),
        request_id: "q1".to_string(),
        question: "Pick one".to_string(),
        options: vec!["a".to_string()],
        default_index: None,
    })
    .await;
    assert_eq!(app.session.questions.len(), 1);
}

#[tokio::test]
async fn shell_cwd_changed_and_user_input_update_state() {
    let mut app = new_app("s1");
    app.handle_event(Event::ShellCwdChanged {
        session_id: "s1".to_string(),
        cwd: "/tmp/elsewhere".to_string(),
    })
    .await;
    assert_eq!(app.session.shell_cwd.as_deref(), Some("/tmp/elsewhere"));

    app.status = "idle".to_string();
    app.handle_event(Event::UserInput {
        session_id: "s1".to_string(),
        request_id: "u1".to_string(),
        response: "typed".to_string(),
    })
    .await;
    assert_eq!(
        app.status,
        StatusCategory::Working.format(status_text::PROCESSING)
    );
}

#[tokio::test]
async fn memory_recalled_forgotten_and_searched_mark_the_cache_dirty() {
    let mut app = new_app("s1");
    app.memory_cache_dirty = false;
    app.handle_event(Event::MemoryRecalled {
        session_id: "s1".to_string(),
        query: "rust".to_string(),
        result_count: 1,
    })
    .await;
    assert!(app.memory_cache_dirty);

    app.memory_cache_dirty = false;
    app.handle_event(Event::MemoryForgotten {
        session_id: "s1".to_string(),
        count: 2,
    })
    .await;
    assert!(app.memory_cache_dirty);

    app.memory_cache_dirty = false;
    app.handle_event(Event::MemorySearched {
        session_id: "s1".to_string(),
        query: "rust".to_string(),
        result_count: 0,
        mode: "fts".to_string(),
    })
    .await;
    assert!(app.memory_cache_dirty);
}

#[tokio::test]
async fn open_research_view_populates_the_viewer() {
    let mut app = new_app("s1");
    app.handle_event(Event::OpenResearchView {
        name: "viewable".to_string(),
        path: std::path::PathBuf::from("/tmp/research/viewable/RESEARCH.md"),
        markdown: "# Body".to_string(),
    })
    .await;
    let view = app.research_view.as_ref().expect("viewer is open");
    assert_eq!(view.name, "viewable");
    assert_eq!(view.markdown, "# Body");
    assert_eq!(app.status, status_text::research_viewing("viewable"));
}

#[tokio::test]
async fn reasoning_delta_appends_to_an_existing_reasoning_part() {
    let mut app = new_app("s1");
    app.session.messages.push(Message::new(
        "s1",
        Role::Assistant,
        vec![MessagePart::Reasoning {
            text: "first".to_string(),
            signature: None,
        }],
    ));

    app.handle_event(Event::ReasoningDelta {
        session_id: "s1".to_string(),
        text: " second".to_string(),
    })
    .await;

    assert_eq!(
        app.session.messages.len(),
        1,
        "the existing message is reused"
    );
    match app.session.messages[0].parts.last() {
        Some(MessagePart::Reasoning { text, .. }) => assert_eq!(text, "first second"),
        other => panic!("expected a reasoning part, got {other:?}"),
    }
    assert!(
        app.session.stream_in_bytes > 0,
        "the delta is accounted for"
    );
}

#[tokio::test]
async fn reasoning_delta_starts_a_new_message_after_a_user_turn() {
    let mut app = new_app("s1");
    app.session
        .messages
        .push(Message::user_text("s1", "explain the design"));

    app.handle_event(Event::ReasoningDelta {
        session_id: "s1".to_string(),
        text: "thinking".to_string(),
    })
    .await;

    assert_eq!(
        app.session.messages.len(),
        2,
        "a fresh assistant message is pushed"
    );
    assert_eq!(app.session.messages[1].role, Role::Assistant);
    match app.session.messages[1].parts.first() {
        Some(MessagePart::Reasoning { text, .. }) => assert_eq!(text, "thinking"),
        other => panic!("expected a leading reasoning part, got {other:?}"),
    }
}

// ===========================================================================
// /spec impl sequential driver - advance_spec_impl + dispatch_spec_impl_task
// ===========================================================================

/// A `SPEC.md` in the given lifecycle state.
fn spec_md(status: &str) -> String {
    format!(
        "---\nstatus: {status}\n---\n# Sample Spec\n\n## Requirements\n\n\
         FR-001: The system shall always expose the sample behaviour.\n"
    )
}

/// A six-column `PLAN.md` (no Status column, so every task starts `pending`).
const PLAN_MD: &str = "# Plan\n\n## Tasks\n\n\
| ID | Title | Requirement | Effort | Priority | Dependencies |\n\
|---|---|---|---|---|---|\n\
| T-001 | Build the thing | FR-001 | S | Critical | - |\n\
| T-002 | Test the thing | FR-001 | S | High | T-001 |\n";

/// A seven-column `PLAN.md` whose first task is blocked.
const PLAN_MD_BLOCKED: &str = "# Plan\n\n## Tasks\n\n\
| ID | Title | Requirement | Effort | Priority | Status | Dependencies |\n\
|---|---|---|---|---|---|---|\n\
| T-001 | Build the thing | FR-001 | S | Critical | blocked | - |\n\
| T-002 | Test the thing | FR-001 | S | High | pending | T-001 |\n";

/// Write a spec pair under `root` and return the specs root.
fn write_spec(root: &std::path::Path, status: &str, plan: &str) -> std::path::PathBuf {
    let specs_root = root.join("specs");
    let dir = specs_root.join("sample");
    std::fs::create_dir_all(&dir).expect("create spec dir");
    std::fs::write(dir.join("SPEC.md"), spec_md(status)).expect("write SPEC.md");
    std::fs::write(dir.join("PLAN.md"), plan).expect("write PLAN.md");
    specs_root
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn advance_spec_impl_auto_completes_and_dispatches_the_next_task() {
    let temp = crate::test_temp_dir().expect("tempdir");
    let specs_root = write_spec(temp.path(), "in_progress", PLAN_MD);
    let runner = codemason_specs::SpecImplRunner::new(
        "sample",
        specs_root.clone(),
        codemason_specs::ImplOptions::default(),
    )
    .await
    .expect("build runner");

    let mut app = new_app("s1");
    app.session.spec_impl_state = Some(SpecImplState {
        spec_id: "sample".to_string(),
        specs_root: specs_root.clone(),
        task_ids: vec!["T-001".to_string(), "T-002".to_string()],
        current_rank: 1,
        total: 2,
        runner,
    });

    app.handle_event(Event::MessageEnd {
        session_id: "s1".to_string(),
        message_id: "m-spec".to_string(),
        reason: FinishReason::Stop,
    })
    .await;

    assert_eq!(app.status, status_text::spec_implementing("sample", 2, 2));
    assert!(app.session.is_processing, "the next task is dispatched");
    assert_eq!(
        app.session.spec_impl_state.as_ref().map(|s| s.current_rank),
        Some(2),
        "the rank advances"
    );
    // The advance is a log line, not a message: the run's progress card in the
    // transcript already reports it, and a message per task made a five-task run
    // five assistant messages that each restated the last.
    assert!(
        !joined_text(&app).contains("Task **T-001** completed"),
        "the advance must not add a transcript message: {}",
        joined_text(&app)
    );
    assert!(
        logged(&app, "task T-001 completed (1/2), next T-002"),
        "the advance is reported in the log instead"
    );
    let text = joined_text(&app);
    assert!(
        text.contains("auto-marked task T-001 as completed")
            || logged(&app, "auto-marked task T-001 as completed"),
        "the task is auto-completed"
    );
    let plan =
        std::fs::read_to_string(specs_root.join("sample").join("PLAN.md")).expect("read PLAN.md");
    assert!(plan.contains("T-001"), "plan rewritten: {plan}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn advance_spec_impl_finishes_the_run_and_transitions_the_spec() {
    let temp = crate::test_temp_dir().expect("tempdir");
    let specs_root = write_spec(temp.path(), "in_progress", PLAN_MD);
    let runner = codemason_specs::SpecImplRunner::new(
        "sample",
        specs_root.clone(),
        codemason_specs::ImplOptions::default(),
    )
    .await
    .expect("build runner");

    let mut app = new_app("s1");
    app.session.spec_impl_state = Some(SpecImplState {
        spec_id: "sample".to_string(),
        specs_root: specs_root.clone(),
        task_ids: vec!["T-001".to_string(), "T-002".to_string()],
        current_rank: 2,
        total: 2,
        runner,
    });

    app.handle_event(Event::MessageEnd {
        session_id: "s1".to_string(),
        message_id: "m-spec-done".to_string(),
        reason: FinishReason::Stop,
    })
    .await;

    assert!(app.session.spec_impl_state.is_none(), "the run stops");
    assert_eq!(app.status, status_text::spec_implemented("sample"));
    // The run leaves one settled record, in place of the progress card, rather
    // than a closing message restating it.
    let settled = app
        .session
        .spec_settled
        .as_ref()
        .expect("a settled record for the finished run");
    assert_eq!(settled.spec_id, "sample");
    assert_eq!((settled.done, settled.total), (2, 2));
    assert_eq!(settled.outcome, SpecOutcome::Implemented);
    assert!(
        !joined_text(&app).contains("All 2 tasks completed"),
        "the record replaces the closing message: {}",
        joined_text(&app)
    );
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn advance_spec_impl_reports_a_failed_implemented_write() {
    use std::os::unix::fs::PermissionsExt;
    let temp = crate::test_temp_dir().expect("tempdir");
    let specs_root = write_spec(temp.path(), "in_progress", PLAN_MD);
    let runner = codemason_specs::SpecImplRunner::new(
        "sample",
        specs_root.clone(),
        codemason_specs::ImplOptions::default(),
    )
    .await
    .expect("build runner");

    // Both tasks already done, so the only write left is the status
    // transition; then make the spec directory read-only so it fails.
    let spec_dir = specs_root.join("sample");
    std::fs::write(
        spec_dir.join("PLAN.md"),
        PLAN_MD
            .replace(
                "| Priority | Dependencies |",
                "| Priority | Status | Dependencies |",
            )
            .replace("|---|---|---|---|---|---|", "|---|---|---|---|---|---|---|")
            .replace("| Critical | - |", "| Critical | completed | - |")
            .replace("| High | T-001 |", "| High | completed | T-001 |"),
    )
    .expect("write completed PLAN.md");
    std::fs::set_permissions(&spec_dir, std::fs::Permissions::from_mode(0o555)).expect("chmod");
    if std::fs::write(spec_dir.join(".probe"), "x").is_ok() {
        // Running with privileges that ignore directory permissions.
        std::fs::set_permissions(&spec_dir, std::fs::Permissions::from_mode(0o755)).ok();
        return;
    }

    let mut app = new_app("s1");
    app.session.spec_impl_state = Some(SpecImplState {
        spec_id: "sample".to_string(),
        specs_root: specs_root.clone(),
        task_ids: vec!["T-001".to_string(), "T-002".to_string()],
        current_rank: 2,
        total: 2,
        runner,
    });
    app.handle_event(Event::MessageEnd {
        session_id: "s1".to_string(),
        message_id: "m-spec-fail".to_string(),
        reason: FinishReason::Stop,
    })
    .await;
    std::fs::set_permissions(&spec_dir, std::fs::Permissions::from_mode(0o755)).ok();

    assert_eq!(app.status, status_text::spec_status_update_failed("sample"));
    // The failure is carried by the settled record, so the transcript does not
    // claim the status was set.
    let settled = app
        .session
        .spec_settled
        .as_ref()
        .expect("a settled record for the finished run");
    assert!(
        matches!(settled.outcome, SpecOutcome::Stopped(_)),
        "a failed write is a stopped outcome, got {:?}",
        settled.outcome
    );
    assert!(
        settled
            .outcome
            .label()
            .contains("could not be set to `implemented`"),
        "the record names the failure: {}",
        settled.outcome.label()
    );
    let text = joined_text(&app);
    assert!(!text.contains("Spec status set to `implemented`"), "{text}");
    let spec_md = std::fs::read_to_string(spec_dir.join("SPEC.md")).expect("read SPEC.md");
    assert!(spec_md.contains("status: in_progress"), "{spec_md}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn advance_spec_impl_with_an_invalid_spec_id_stops_the_run() {
    let temp = crate::test_temp_dir().expect("tempdir");
    let specs_root = write_spec(temp.path(), "in_progress", PLAN_MD);
    let runner = codemason_specs::SpecImplRunner::new(
        "sample",
        specs_root.clone(),
        codemason_specs::ImplOptions::default(),
    )
    .await
    .expect("build runner");

    let mut app = new_app("s1");
    app.session.spec_impl_state = Some(SpecImplState {
        spec_id: "Bad Name".to_string(),
        specs_root,
        task_ids: vec!["T-001".to_string()],
        current_rank: 1,
        total: 1,
        runner,
    });

    app.handle_event(Event::MessageEnd {
        session_id: "s1".to_string(),
        message_id: "m-spec-invalid".to_string(),
        reason: FinishReason::Stop,
    })
    .await;

    assert!(app.session.spec_impl_state.is_none());
    assert!(joined_text(&app).contains("[warn] Invalid spec ID `Bad Name`"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn advance_spec_impl_with_a_blocked_task_stops_the_run() {
    let temp = crate::test_temp_dir().expect("tempdir");
    let specs_root = write_spec(temp.path(), "in_progress", PLAN_MD_BLOCKED);
    let runner = codemason_specs::SpecImplRunner::new(
        "sample",
        specs_root.clone(),
        codemason_specs::ImplOptions::default(),
    )
    .await
    .expect("build runner");

    let mut app = new_app("s1");
    app.session.spec_impl_state = Some(SpecImplState {
        spec_id: "sample".to_string(),
        specs_root,
        task_ids: vec!["T-001".to_string(), "T-002".to_string()],
        current_rank: 1,
        total: 2,
        runner,
    });

    app.handle_event(Event::MessageEnd {
        session_id: "s1".to_string(),
        message_id: "m-spec-blocked".to_string(),
        reason: FinishReason::Stop,
    })
    .await;

    assert!(app.session.spec_impl_state.is_none());
    assert!(!app.session.is_processing);
    // The run stops with a settled record naming what stopped it, not a
    // message restating the run.
    let settled = app
        .session
        .spec_settled
        .as_ref()
        .expect("a settled record for the stopped run");
    assert!(
        matches!(settled.outcome, SpecOutcome::Stopped(_)),
        "got {:?}",
        settled.outcome
    );
    let note = settled.outcome.label();
    assert!(note.contains("T-001"), "the record names the task: {note}");
    assert!(note.contains("blocked"), "the record says why: {note}");
    assert!(
        note.contains("/spec impl sample"),
        "the record says how to resume: {note}"
    );
    assert_eq!((settled.done, settled.total), (0, 2));
    assert!(
        !joined_text(&app).contains("[stop] Task **T-001**"),
        "the record replaces the stop message"
    );
}

// ===========================================================================
// Teammate focus cycling / messaging (keyboard driven)
// ===========================================================================

#[tokio::test]
async fn alt_down_and_alt_up_cycle_teammate_focus() {
    let mut app = new_app("s1");
    app.session.team_members = vec![member("swarm-s1", "tm-001"), member("swarm-s2", "tm-002")];
    app.session.active_team = Some(TeamConfig::new("team-a", "s1"));

    app.handle_key_event(alt_key(KeyCode::Down)).await;
    assert_eq!(
        app.session
            .focused_teammate
            .as_ref()
            .map(|(_, id)| id.as_str()),
        Some("tm-001")
    );
    assert_eq!(app.status, status_text::team_focused("swarm-s1"));

    app.handle_key_event(alt_key(KeyCode::Down)).await;
    assert_eq!(
        app.session
            .focused_teammate
            .as_ref()
            .map(|(_, id)| id.as_str()),
        Some("tm-002")
    );

    // Forward from the last member clears the focus.
    app.handle_key_event(alt_key(KeyCode::Down)).await;
    assert_eq!(app.session.focused_teammate, None);
    assert!(app.output_view.is_none());
    assert_eq!(app.status, status_text::TEAM_FOCUS_CLEARED);

    // Backward from "no focus" lands on the last member.
    app.handle_key_event(alt_key(KeyCode::Up)).await;
    assert_eq!(
        app.session
            .focused_teammate
            .as_ref()
            .map(|(_, id)| id.as_str()),
        Some("tm-002")
    );

    app.handle_key_event(alt_key(KeyCode::Up)).await;
    assert_eq!(
        app.session
            .focused_teammate
            .as_ref()
            .map(|(_, id)| id.as_str()),
        Some("tm-001")
    );

    // Backward from the first member clears the focus again.
    app.handle_key_event(alt_key(KeyCode::Up)).await;
    assert_eq!(app.session.focused_teammate, None);
}

#[tokio::test]
async fn alt_down_without_members_clears_the_focus() {
    let mut app = new_app("s1");
    app.session.team_members.clear();
    app.session.focused_teammate = Some((String::new(), "tm-999".to_string()));

    app.handle_key_event(alt_key(KeyCode::Down)).await;
    assert_eq!(app.session.focused_teammate, None);
}

#[tokio::test]
async fn team_focus_by_name_resolves_ambiguity_and_misses() {
    let mut app = new_app("s1");
    app.session.active_team = Some(TeamConfig::new("team-a", "s1"));
    app.session.team_members = vec![member("swarm-s1", "tm-001"), member("swarm-s2", "tm-002")];

    app.execute_slash_command("/team focus swarm-s1").await;
    assert_eq!(
        app.session
            .focused_teammate
            .as_ref()
            .map(|(_, id)| id.as_str()),
        Some("tm-001")
    );
    assert!(joined_text(&app).contains("Focused on **swarm-s1**"));

    app.execute_slash_command("/team focus swarm").await;
    assert_eq!(
        app.status,
        status_text::team_focus_failed(&status_text::ambiguous_teammate(&["swarm-s1", "swarm-s2"]))
    );

    app.execute_slash_command("/team focus nope").await;
    assert_eq!(
        app.status,
        status_text::team_focus_failed(&status_text::no_teammate_matching("nope"))
    );
    assert!(joined_text(&app).contains("Available teammates"));
}

#[tokio::test]
async fn enter_with_a_focused_teammate_still_addresses_the_lead_session() {
    let (_g, _e, temp, mut app) = isolated_app();
    TeamStore::create("team-a", "s1", temp.path(), true).expect("create team");

    app.session.active_team = Some(TeamConfig::new("team-a", "s1"));
    app.session.team_members = vec![member("swarm-s1", "tm-001")];
    app.session.focused_teammate = Some((String::new(), "tm-001".to_string()));
    app.session.input = "please review the diff".to_string();
    app.session.input_cursor = app.session.input.chars().count();

    app.handle_key_event(key(KeyCode::Enter)).await;

    // FR-058 (amended): teammate focus no longer redirects the input box, so
    // Enter takes the ordinary send path - which refuses here because this
    // fixture configures no provider. Nothing reaches the teammate's mailbox.
    assert_eq!(
        app.status,
        status_text::NO_PROVIDER,
        "Enter must address the lead session, got: {}",
        app.status
    );
    assert_ne!(app.status, status_text::message_sent("swarm-s1"));
    let store = TeamStore::load_by_name("team-a", temp.path()).expect("load team");
    let mail = Mailbox::open(&store.dir, "tm-001")
        .and_then(|mb| mb.read_all())
        .expect("read mailbox");
    assert!(
        mail.is_empty(),
        "the input box must not write to a teammate's mailbox, got {} message(s)",
        mail.len()
    );
}

#[tokio::test]
async fn focused_message_without_a_team_or_member_reports_the_reason() {
    // Neither an absent team nor a stale focus id changes the destination: both
    // take the lead-session path and refuse for the ordinary reason.
    let mut app = new_app("s1");
    crate::without_host_providers(&mut app);
    app.session.active_team = None;
    app.session.team_members = vec![member("swarm-s1", "tm-001")];
    app.session.focused_teammate = Some((String::new(), "tm-001".to_string()));
    app.session.input = "hello".to_string();
    app.session.input_cursor = 5;
    app.handle_key_event(key(KeyCode::Enter)).await;
    assert_eq!(app.status, status_text::NO_PROVIDER);

    let mut app = new_app("s1");
    crate::without_host_providers(&mut app);
    app.session.active_team = Some(TeamConfig::new("team-a", "s1"));
    app.session.team_members = vec![member("swarm-s1", "tm-001")];
    app.session.focused_teammate = Some((String::new(), "tm-404".to_string()));
    app.session.input = "hello".to_string();
    app.session.input_cursor = 5;
    app.handle_key_event(key(KeyCode::Enter)).await;
    assert_eq!(app.status, status_text::NO_PROVIDER);
}

#[tokio::test]
async fn focused_message_for_a_missing_team_store_reports_the_load_failure() {
    // A focused teammate whose team directory is gone no longer produces a
    // mailbox-load failure from Enter: the input box never opens a mailbox.
    let (_g, _e, _temp, mut app) = isolated_app();
    app.session.active_team = Some(TeamConfig::new("ghost-team", "s1"));
    app.session.team_members = vec![member("swarm-s1", "tm-001")];
    app.session.focused_teammate = Some((String::new(), "tm-001".to_string()));
    app.session.input = "hello".to_string();
    app.session.input_cursor = 5;

    app.handle_key_event(key(KeyCode::Enter)).await;

    assert!(
        !app.status.starts_with(status_text::TEAM_LOAD_FAILED),
        "Enter must not touch a team store, got: {}",
        app.status
    );
    assert_eq!(app.status, status_text::NO_PROVIDER);
}

// ===========================================================================
// /swarm - status + cancel variants with a real task store
// ===========================================================================

#[tokio::test]
async fn swarm_status_with_a_store_reports_cancelled_tasks() {
    use codemason_agent::team::{SwarmDecomposition, SwarmSubtask, TaskStore, task::Task};

    let (_g, _e, temp, mut app) = isolated_app();
    let store = TeamStore::create("swarm-store", "s1", temp.path(), true).expect("create team");
    let ts = TaskStore::open(&store.dir).expect("task store");
    let mut cancelled = Task::new("s1", "Cancelled task");
    cancelled.status = codemason_agent::team::TaskStatus::Cancelled;
    ts.add_task(cancelled).await.expect("add task");

    app.session.swarm_state = Some(SwarmState {
        team_name: "swarm-store".to_string(),
        prompt: "go".to_string(),
        decomposition: SwarmDecomposition {
            tasks: vec![SwarmSubtask {
                id: "s1".to_string(),
                title: "Cancelled task".to_string(),
                description: "d".to_string(),
                depends_on: Vec::new(),
                agent_type: None,
                model: None,
            }],
        },
        spawned: true,
        completed: false,
        default_agent_type: None,
    });
    app.session.team_members = vec![TeamMember {
        status: MemberStatus::Idle,
        ..member("swarm-s1", "tm-001")
    }];

    app.execute_slash_command("/swarm status").await;
    let text = last_message(&app);
    assert!(text.contains("Cancelled task"), "got: {text}");
    assert!(text.contains("[err]"), "got: {text}");
    assert!(text.contains("0/1"), "got: {text}");
    assert!(text.contains("idle"), "member status rendered: {text}");
}

#[tokio::test]
async fn swarm_cancel_after_completion_clears_the_state() {
    let (_g, _e, temp, mut app) = isolated_app();
    TeamStore::create("swarm-done", "s1", temp.path(), true).expect("create team");
    app.session.swarm_state = Some(SwarmState {
        team_name: "swarm-done".to_string(),
        prompt: "go".to_string(),
        decomposition: codemason_agent::team::SwarmDecomposition { tasks: Vec::new() },
        spawned: true,
        completed: true,
        default_agent_type: Some("general".to_string()),
    });

    app.execute_slash_command("/swarm cancel").await;
    assert!(app.session.swarm_state.is_none());
    assert_eq!(app.status, status_text::SWARM_CANCELLED);
}

// ===========================================================================
// /research dispatch shapes
// ===========================================================================

#[tokio::test]
async fn research_help_renders_the_usage_block() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.execute_slash_command("/research help").await;
    assert_eq!(app.status, status_text::RESEARCH_HELP);
    assert!(last_message(&app).to_lowercase().contains("research"));
}

#[tokio::test]
async fn research_bare_and_unknown_subcommands_report_errors() {
    let (_g, _e, _t, mut app) = isolated_app();

    // A bare `/research` shows the help rather than an empty-verb error.
    app.execute_slash_command("/research").await;
    assert!(
        last_message(&app).contains("Available `/research` commands"),
        "got: {}",
        last_message(&app)
    );

    app.execute_slash_command("/research status").await;
    assert!(
        last_message(&app).contains("unknown subcommand `status`"),
        "got: {}",
        last_message(&app)
    );
}

#[tokio::test]
async fn research_create_with_every_run_flag_seeds_progress() {
    let (_g, _e, _t, mut app) = isolated_app();
    let status_before = app.status.clone();
    app.execute_slash_command(
        "/research create flagged a concrete 2024 rust async runtime comparison \
         --max-concepts 3 --max-findings 4 --papers --no-oa --url-cloak --depth deep",
    )
    .await;
    assert!(
        app.research_progress.iter().any(|p| p.name == "flagged"),
        "a progress tracker is seeded"
    );
    assert_eq!(
        app.status, status_before,
        "the run's card reports it, never the status line"
    );
}

#[tokio::test]
async fn research_create_with_a_bad_integer_flag_is_rejected() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.execute_slash_command("/research create bad topic --max-concepts xyz")
        .await;
    let text = last_message(&app);
    assert!(
        text.contains("invalid value for `--max-concepts xyz`"),
        "got: {text}"
    );
    assert!(text.contains("expected an integer"), "got: {text}");
}

#[tokio::test]
async fn research_create_with_a_bad_age_span_is_rejected() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.execute_slash_command("/research create fresh topic --age 30w")
        .await;
    let text = last_message(&app);
    assert!(
        text.contains("invalid value for `--age 30w`"),
        "got: {text}"
    );
    assert!(text.contains("unknown unit `w`"), "got: {text}");
}

#[tokio::test]
async fn research_create_without_a_name_reports_the_missing_name() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.execute_slash_command("/research create --depth deep")
        .await;
    assert!(
        last_message(&app).contains("`create` requires a research item name"),
        "got: {}",
        last_message(&app)
    );
}

#[tokio::test]
async fn research_delete_without_confirmation_is_refused() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.execute_slash_command("/research delete topic-a").await;
    let text = last_message(&app);
    assert!(text.contains("Not deleted"), "got: {text}");
    assert!(
        text.contains("/research delete topic-a --yes"),
        "got: {text}"
    );
    assert!(text.contains("--yes"), "got: {text}");
}

#[tokio::test]
async fn research_continue_and_show_and_archive_reach_their_arms() {
    let (_g, _e, _t, mut app) = isolated_app();

    app.execute_slash_command("/research continue topic-a --message go-deeper")
        .await;
    assert!(
        last_message(&app).contains("with follow-up: go-deeper"),
        "got: {}",
        last_message(&app)
    );

    app.execute_slash_command("/research show topic-a").await;
    assert_eq!(app.status, status_text::research_showing("topic-a"));

    app.execute_slash_command("/research archive topic-a").await;
    assert_eq!(app.status, status_text::research_archiving("topic-a"));

    app.execute_slash_command("/research list --all").await;
    assert_eq!(app.status, status_text::research_listing(true));
}

/// Wait for the first matching event on `rx`, giving the spawned task a bounded
/// window to reach it.
async fn wait_for_notice(
    rx: &mut tokio::sync::broadcast::Receiver<Event>,
    needle: &str,
) -> Option<String> {
    for _ in 0..100 {
        match tokio::time::timeout(Duration::from_millis(100), rx.recv()).await {
            Ok(Ok(Event::AgentNotice { message, .. })) if message.contains(needle) => {
                return Some(message);
            }
            Ok(Ok(_)) | Ok(Err(_)) => {}
            Err(_) => continue,
        }
    }
    None
}

#[tokio::test]
async fn research_clarify_question_dismissal_cancels_the_run() {
    let (_g, _e, _t, mut app) = isolated_app();
    let bus = app.event_bus.clone();
    let mut rx = app.event_bus.clone().subscribe();

    app.execute_slash_command("/research create clarified rust --clarify")
        .await;

    // The clarification prompt arrives as a `QuestionRequested`; dismiss it so
    // the retry never reaches the network.
    let mut asked = false;
    for _ in 0..100 {
        match tokio::time::timeout(Duration::from_millis(100), rx.recv()).await {
            Ok(Ok(Event::QuestionRequested {
                secret: false,
                session_id,
                request_id,
                ..
            })) => {
                bus.publish(Event::QuestionAnswered {
                    session_id,
                    request_id,
                    response: "[User dismissed question]".to_string(),
                    secret: false,
                });
                asked = true;
                break;
            }
            Ok(Ok(_)) | Ok(Err(_)) => {}
            Err(_) => continue,
        }
    }
    assert!(asked, "the clarification question is asked");

    let notice = wait_for_notice(&mut rx, "clarification cancelled").await;
    assert!(
        notice.is_some(),
        "a dismissed clarification cancels the run"
    );
}

#[tokio::test]
async fn research_cluster_with_a_model_spawns_the_extraction_and_reports_failure() {
    let (_g, _e, temp, mut app) = isolated_app();
    let sources = temp.path().join("research").join("kilo").join("sources");
    std::fs::create_dir_all(&sources).expect("create sources dir");
    std::fs::write(sources.join("web-01.md"), "body text").expect("write source");

    app.session.selected_model = Some("gemini/gemini-2.0-flash".to_string());
    app.session.selected_model_ctx_window = Some(1_048_576);
    let mut rx = app.event_bus.clone().subscribe();

    let status_before = app.status.clone();
    app.execute_slash_command("/research cluster kilo").await;
    assert!(
        app.research_progress.iter().any(|p| p.name == "kilo"),
        "the cluster run seeds its progress card"
    );
    assert_eq!(
        app.status, status_before,
        "the run's card reports it, never the status line"
    );

    // The failure arrives as the run's terminal progress report.
    let notice = wait_for_notice(&mut rx, "kilo failed:").await;
    assert!(
        notice.is_some(),
        "the extraction reports its failure to the session"
    );
}
