//! Deep coverage for `app::session_ops`, `app::models` and `app::state`.
//!
//! These tests drive the `pub`/`pub(crate)` `App` methods of the three
//! modules through the observable surfaces the TUI actually uses: key events
//! ([`App::handle_key_event`]), slash commands
//! ([`App::execute_slash_command`]), the render path and the
//! main-loop poll methods. Nothing under `src/` is modified.
//!
//! Tests that read or write the working directory or the config tree run
//! inside an isolated tempdir project (`slash_support::enter_project`), so a
//! test run never touches the developer's real `~/.config/codemason/` and never
//! writes into the repository. Env mutation is `unsafe` in edition 2024 and the
//! workspace denies `unsafe_code`, so this target opts back in explicitly; the
//! isolation harness holds the process-global mutex across the async body, so
//! `clippy::await_holding_lock` is allowed too.
#![allow(unsafe_code)]
#![cfg(test)]
#![allow(clippy::await_holding_lock)]

use crate::term_events::CrosstermAppExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::term_events::{KeyCode, KeyEvent, KeyModifiers};

use codemason_agent::event::Event;
use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::message::Message;
use codemason_agent::provider::{ModelInfo, Provider};
use codemason_agent::team::{MemberStatus, TeamConfig, TeamMember};
use codemason_app_core::app::App;
use codemason_app_core::app::{
    ConfiguredProvider, FileMenuEntry, FileMenuState, HOUSEKEEPING_INTERVAL, LogEntry, LogLevel,
    LogLineGroup, PendingQuestion, PlanApprovalState, PlanDecision, PluginStoreBrowser,
    ProviderSetupStep, ProviderSource, QuestionRequest,
};
use codemason_app_core::input_field::InputField;
use codemason_app_core::status_text;
use codemason_codeindex::CodeIndex;
use codemason_codeindex::types::{CodeIndexConfig, ScanConfig};
use codemason_config::{Capabilities, Cost};
use codemason_connectors::{CatalogueBrowser, ConnectorSession, store_and_config};
use codemason_plugins::{StoreEntry, StoreKind};
use codemason_types::cost::{CostPart, CostState, RequestCost};

#[path = "slash_support/mod.rs"]
mod slash_support;
#[path = "support/mod.rs"]
mod support;

use slash_support::{app_with_session, enter_project, last_message};

// ---------------------------------------------------------------------------
// harness helpers
// ---------------------------------------------------------------------------

/// A plain key event with no modifiers.
fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// A key event carrying one modifier.
fn key_mod(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, mods)
}

/// An app in a fresh isolated project, optionally seeded with config JSON.
fn isolated(
    config: &str,
) -> (
    std::sync::MutexGuard<'static, ()>,
    slash_support::EnvGuard,
    tempfile::TempDir,
    App,
) {
    let (guard, env, temp) = enter_project(config);
    let app = app_with_session();
    (guard, env, temp, app)
}

/// The default isolated project: one agent, no provider overrides.
fn isolated_app() -> (
    std::sync::MutexGuard<'static, ()>,
    slash_support::EnvGuard,
    tempfile::TempDir,
    App,
) {
    isolated(r#"{ "defaultAgent": "general" }"#)
}

/// Mark the app as fully configured so the send path passes its guards.
fn configure_provider(app: &mut App, provider: &str, model: &str) {
    app.configured_provider = Some(ConfiguredProvider {
        id: provider.to_string(),
        name: provider.to_string(),
        source: ProviderSource::Database,
    });
    app.session.selected_model = Some(model.to_string());
}

/// Type `text` into the prompt and press Enter.
async fn type_and_enter(app: &mut App, text: &str) {
    app.session.input = text.to_string();
    app.session.input_cursor = app.input_len_chars();
    app.handle_key_event(key(KeyCode::Enter)).await;
}

/// A log entry with the given sequence number.
fn log_entry(seq: u64) -> LogEntry {
    LogEntry {
        timestamp: chrono::Utc::now(),
        level: LogLevel::Info,
        message: format!("entry {seq}"),
        session_id: None,
        agent_id: None,
        seq,
    }
}

/// An empty (stale) log line cache group.
fn log_group() -> LogLineGroup {
    LogLineGroup {
        lines: Vec::new(),
        wrapped_lines: Vec::new(),
        content_lines: Vec::new(),
        wrapped_count: 0,
        version: 0,
    }
}

/// A plugin-store entry with the given id and install source.
fn store_entry(id: &str, source: &str) -> StoreEntry {
    StoreEntry {
        id: id.to_string(),
        name: id.to_string(),
        version: "1.0.0".to_string(),
        source: source.to_string(),
        description: "test entry".to_string(),
        dialect: None,
        tags: Vec::new(),
        homepage: None,
        marketplace: String::new(),
        category: None,
    }
}

/// Attach an in-memory code index rooted at `root`.
fn attach_index(app: &mut App, root: &std::path::Path) -> Arc<CodeIndex> {
    let config = CodeIndexConfig {
        enabled: true,
        project_root: root.to_path_buf(),
        index_dir: root.join(".codemason/codeindex"),
        scan_config: ScanConfig::default(),
    };
    let idx = Arc::new(CodeIndex::open_in_memory(&config).expect("in-memory code index"));
    app.code_index = Some(idx.clone());
    idx
}

/// Poll `poll` until it reports progress, at most ~2s.
async fn wait_until(mut poll: impl FnMut()) {
    for _ in 0..200 {
        poll();
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Close the provider-setup `Done` screen with any key, which is the only
/// surface that reaches `check_provider_health`.
async fn close_done_step(app: &mut App) {
    app.provider_setup = Some(ProviderSetupStep::Done {
        provider_name: "test".to_string(),
        model_name: None,
    });
    app.handle_key_event(key(KeyCode::Enter)).await;
}

// ===========================================================================
// session_ops.rs - dispatch paths
// ===========================================================================

#[tokio::test]
async fn bang_command_via_enter_renders_and_dispatches() {
    let (_g, _e, _t, mut app) = isolated_app();

    type_and_enter(&mut app, "!echo hi").await;

    assert_eq!(app.session.last_prompt, "!echo hi");
    assert_eq!(app.session.input, "");
    assert_eq!(app.session.input_cursor, 0);
    let text = last_message(&app);
    assert_eq!(text, "$ echo hi");
    assert!(
        app.log_entries
            .iter()
            .any(|e| e.message.contains("bang command: echo hi")),
        "the bang command is logged"
    );
}

#[tokio::test]
async fn bang_command_with_empty_command_warns() {
    let (_g, _e, _t, mut app) = isolated_app();

    type_and_enter(&mut app, "!   ").await;

    assert_eq!(app.status, status_text::EMPTY_SHELL_COMMAND);
    assert_eq!(
        app.session.messages.len(),
        0,
        "nothing is rendered for an empty bang"
    );
}

#[tokio::test]
async fn bang_command_while_busy_is_refused() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.session.is_processing = true;

    type_and_enter(&mut app, "!echo hi").await;

    assert_eq!(app.status, status_text::BUSY);
    assert_eq!(app.session.messages.len(), 0);
}

#[tokio::test]
async fn user_message_dispatch_sets_state_and_logs() {
    let (_g, _e, _t, mut app) = isolated_app();
    configure_provider(&mut app, "ollama", "ollama/qwen3:latest");

    type_and_enter(&mut app, "hello world").await;

    assert_eq!(app.session.last_prompt, "hello world");
    assert_eq!(
        app.session.selected_model.as_deref(),
        Some("ollama/qwen3:latest")
    );
    let text = last_message(&app);
    assert_eq!(text, "hello world");
    assert!(
        app.log_entries.iter().any(|e| e
            .message
            .contains("prompt sent [ollama/qwen3:latest]: hello world")),
        "the prompt tag records the selected model: {:?}",
        app.log_entries
            .iter()
            .map(|e| e.message.clone())
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn user_message_with_attachment_renders_attach_prefix() {
    let (_g, _e, temp, mut app) = isolated_app();
    configure_provider(&mut app, "ollama", "ollama/qwen3:latest");
    let png = temp.path().join("shot.png");
    std::fs::write(&png, b"png").expect("write image");
    app.session.pending_attachments.push(png);

    type_and_enter(&mut app, "see attached").await;

    let text = last_message(&app);
    assert_eq!(text, "[attach shot.png] see attached");
    assert_eq!(app.session.pending_attachments.len(), 0);
}

#[tokio::test]
async fn user_message_resolves_reference_tokens() {
    let (_g, _e, temp, mut app) = isolated_app();
    configure_provider(&mut app, "ollama", "ollama/qwen3:latest");
    std::fs::write(temp.path().join("notes.txt"), "body").expect("write file");

    type_and_enter(&mut app, "read @notes.txt").await;

    assert!(
        app.log_entries
            .iter()
            .any(|e| e.message.contains("resolving refs:") && e.message.contains("notes.txt")),
        "reference tokens are logged: {:?}",
        app.log_entries
            .iter()
            .map(|e| e.message.clone())
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn send_without_provider_reports_guard() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.configured_provider = None;

    type_and_enter(&mut app, "hello").await;

    assert_eq!(app.status, status_text::NO_PROVIDER);
}

#[tokio::test]
async fn send_without_model_reports_guard() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.configured_provider = Some(ConfiguredProvider {
        id: "ollama".to_string(),
        name: "Ollama".to_string(),
        source: ProviderSource::Database,
    });
    app.session.selected_model = None;

    type_and_enter(&mut app, "hello").await;

    assert_eq!(app.status, status_text::NO_MODEL_FOR_PROMPT);
}

#[tokio::test]
async fn auto_compact_threshold_defers_the_send() {
    let (_g, _e, _t, mut app) = isolated_app();
    configure_provider(&mut app, "ollama", "ollama/qwen3:latest");
    app.session
        .messages
        .push(Message::user_text("slash-support", "earlier turn"));
    app.session.selected_model_ctx_window = Some(1_000);
    app.session.last_input_tokens = 10_000;

    type_and_enter(&mut app, "next turn").await;

    assert!(
        app.session.pending_send_after_compact.is_some(),
        "the send is deferred behind compaction"
    );
    assert_eq!(app.status, status_text::COMPACTING_BEFORE_SEND);
}

/// Usage below the configured threshold must not compact - whatever the local
/// estimator says. The old turn-start check compared its own estimate (which
/// charges the whole tool catalog) against the threshold, so a session that had
/// barely filled the window summarised itself on every turn.
#[tokio::test]
async fn auto_compact_not_triggered_below_the_threshold() {
    let (_g, _e, _t, mut app) = isolated_app();
    configure_provider(&mut app, "ollama", "ollama/qwen3:latest");
    app.session
        .messages
        .push(Message::user_text("slash-support", "earlier turn"));
    // A 200k window with 40k reported usage: 20%, under the 40% default.
    app.session.selected_model_ctx_window = Some(200_000);
    app.session.last_input_tokens = 40_000;

    type_and_enter(&mut app, "next turn").await;

    assert!(
        app.session.pending_send_after_compact.is_none(),
        "20% usage must be sent without compacting"
    );
}

/// A compaction that left the request over the limit is not repeated before
/// the next prompt, but once the request has grown by a fifth of the window.
#[tokio::test]
async fn auto_compact_waits_when_the_last_one_could_not_help() {
    for (reported, deferred) in [(119_000, false), (131_000, true)] {
        let (_g, _e, _t, mut app) = isolated_app();
        configure_provider(&mut app, "ollama", "ollama/qwen3:latest");
        app.session
            .messages
            .push(Message::user_text("slash-support", "earlier turn"));
        app.session.selected_model_ctx_window = Some(200_000);
        app.session.last_input_tokens = reported;
        let id = app.session.session_id.clone().expect("session");
        let state = app
            .session_processor
            .session_manager
            .session_state_cache(&id);
        {
            let mut state = state.lock().expect("state");
            state.note_compaction(40_000);
            state.note_request(200_000, 50_000);
            state.set_reported_input_tokens(90_000, None);
        }

        type_and_enter(&mut app, "next turn").await;

        assert_eq!(
            app.session.pending_send_after_compact.is_some(),
            deferred,
            "{reported} tokens, 90,000 after the last compaction"
        );
    }
}

/// `compaction.auto: false` disables the automatic pre-send path entirely; the
/// GUI check ignored the flag before this.
#[tokio::test]
async fn auto_compact_respects_the_auto_flag() {
    let (_g, _e, _t, mut app) =
        isolated(r#"{ "defaultAgent": "general", "compaction": { "auto": false } }"#);
    configure_provider(&mut app, "ollama", "ollama/qwen3:latest");
    app.session
        .messages
        .push(Message::user_text("slash-support", "earlier turn"));
    // 10k of a 1k window is 1000% - far over any trigger.
    app.session.selected_model_ctx_window = Some(1_000);
    app.session.last_input_tokens = 10_000;

    type_and_enter(&mut app, "next turn").await;

    assert!(
        app.session.pending_send_after_compact.is_none(),
        "compaction.auto: false must disable the automatic pre-send path"
    );
}

/// The whole way of a prompt whose automatic compaction cannot start: it is
/// back in the input once, whatever order the result and the events come in.
#[tokio::test]
async fn a_prompt_comes_back_once_when_its_compaction_has_no_client() {
    let (_g, _e, _t, mut app) = isolated(r#"{ "defaultAgent": "general" }"#);
    configure_provider(&mut app, "nosuch", "nosuch/model");
    let id = app.session.session_id.clone().expect("a session");
    app.session
        .messages
        .push(Message::user_text(&id, "earlier turn"));
    app.session.selected_model_ctx_window = Some(1_000);
    app.session.last_input_tokens = 10_000;
    let mut events = app.event_bus.subscribe();

    type_and_enter(&mut app, "next turn").await;
    assert!(app.session.compact_in_progress, "{}", app.status);
    assert_eq!(app.session.input, "", "the prompt was sent");
    // A task that waits for the compaction reads its events, in their order.
    let mut seen = Vec::new();
    while !matches!(
        seen.last(),
        Some(codemason_agent::event::Event::MessageEnd { .. })
    ) {
        let event = tokio::time::timeout(std::time::Duration::from_secs(20), events.recv())
            .await
            .expect("the compaction reports its error")
            .expect("event");
        seen.push(event);
    }
    for event in seen {
        app.handle_event(event).await;
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while app.session.compact_in_progress {
        assert!(std::time::Instant::now() < deadline, "a result arrives");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        app.poll_compaction_result();
    }

    assert_eq!(app.session.input, "next turn");
    assert!(
        app.status.contains(status_text::PROMPT_RETURNED),
        "{}",
        app.status
    );
}

/// A model whose summaries are always longer than their limit, and whose other
/// replies are whole.
#[derive(Clone, Default)]
struct WordyModel {
    summaries: Arc<AtomicUsize>,
    replies: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl LlmClient for WordyModel {
    async fn chat(
        &self,
        request: ChatRequest,
    ) -> anyhow::Result<std::pin::Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        let (calls, reason) = if request.tools.is_empty() {
            (&self.summaries, LlmFinishReason::Length)
        } else {
            (&self.replies, LlmFinishReason::Stop)
        };
        calls.fetch_add(1, Ordering::SeqCst);
        let size = codemason_agent::compaction::estimate_chat_request_tokens(&request);
        Ok(Box::pin(futures::stream::iter([
            StreamEvent::TextDelta {
                text: "words".to_string(),
            },
            StreamEvent::Usage {
                input_tokens: size as u64,
                output_tokens: 5,
            },
            StreamEvent::Finish { reason },
        ])))
    }
}

#[async_trait::async_trait]
impl Provider for WordyModel {
    fn id(&self) -> &'static str {
        "router"
    }
    fn name(&self) -> &'static str {
        "Wordy"
    }
    fn default_models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo {
            id: "wordy".to_string(),
            provider_id: "router".to_string(),
            name: "Wordy".to_string(),
            cost: Cost {
                input: 0.0,
                output: 0.0,
            },
            capabilities: Capabilities {
                vision: false,
                tool_use: true,
                thinking_levels: vec![],
                reasoning: false,
                streaming: true,
            },
            context_window: 200_000,
            max_output: Some(8_192),
            request_multiplier: None,
            thinking_config: None,
            max_context_window: None,
        }]
    }
    fn as_any_static(&self) -> &(dyn std::any::Any + 'static) {
        self
    }
    async fn create_client(
        &self,
        _api_key: &str,
        _base_url: Option<&str>,
        _options: &std::collections::HashMap<String, serde_json::Value>,
    ) -> anyhow::Result<Box<dyn LlmClient>> {
        Ok(Box::new(self.clone()))
    }
}

/// Handles the events of the session up to the end of its turn.
async fn finish_turn(app: &mut App, events: &mut tokio::sync::broadcast::Receiver<Event>) {
    loop {
        let event = tokio::time::timeout(Duration::from_secs(60), events.recv())
            .await
            .expect("the turn ends")
            .expect("event");
        let ended = matches!(event, Event::MessageEnd { .. });
        app.handle_event(event).await;
        if ended {
            return;
        }
    }
}

/// Another try would end the same way, so only the first prompt is handed back
/// and the ones after it cost no summary.
#[tokio::test]
async fn prompts_go_out_after_a_summary_that_was_cut_off() {
    let (_g, _e, _t) = enter_project(r#"{ "defaultAgent": "general" }"#);
    let model = WordyModel::default();
    let mut app = support::make_app_with_provider(Box::new(model.clone()));
    configure_provider(&mut app, "router", "router/wordy");
    let sessions = Arc::clone(&app.session_processor.session_manager);
    let id = sessions
        .create_session(app.cwd_path.clone())
        .expect("session")
        .id
        .clone();
    app.session.session_id = Some(id.clone());
    for turn in 0..50 {
        let text = format!("{turn:04} {}", "x".repeat(3_995));
        let message = Message::user_text(&id, &text);
        sessions.storage().create_message(&message).expect("seed");
        app.session.messages.push(message);
    }
    app.session.selected_model_ctx_window = Some(200_000);
    app.session.last_input_tokens = 100_000;
    let summaries = || model.summaries.load(Ordering::SeqCst);
    let replies = || model.replies.load(Ordering::SeqCst);

    type_and_enter(&mut app, "first").await;
    assert!(app.session.compact_in_progress, "{}", app.status);
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while app.session.compact_in_progress {
        assert!(std::time::Instant::now() < deadline, "a result arrives");
        tokio::time::sleep(Duration::from_millis(10)).await;
        app.poll_compaction_result();
    }
    assert_eq!(app.session.input, "first", "handed back");
    assert_eq!((summaries(), replies()), (2, 0), "asked twice, not sent");

    for (sent, prompt) in ["first", "second"].into_iter().enumerate() {
        let mut events = app.event_bus.subscribe();
        type_and_enter(&mut app, prompt).await;
        assert!(!app.session.compact_in_progress, "{prompt}: {}", app.status);
        assert_eq!(
            app.session.input, "",
            "{prompt} goes straight out: {}",
            app.status
        );
        finish_turn(&mut app, &mut events).await;
        // The first key that is typed closes the cost of the turn.
        app.handle_key_event(key(KeyCode::Left)).await;
        assert!(app.session.last_input_tokens > 80_000, "over the limit");
        assert_eq!((summaries(), replies()), (2, sent + 1), "{prompt}");
    }
}

/// An unreadable config must not become `Config::default()` (whose default
/// `compaction.auto` is true) and start a compaction on the next send.
#[tokio::test]
async fn auto_compact_does_not_start_when_config_is_unreadable() {
    let (_g, _e, temp, mut app) =
        isolated(r#"{ "defaultAgent": "general", "compaction": { "auto": false } }"#);
    configure_provider(&mut app, "ollama", "ollama/qwen3:latest");
    app.session
        .messages
        .push(Message::user_text("slash-support", "earlier turn"));
    app.session.selected_model_ctx_window = Some(1_000);
    app.session.last_input_tokens = 10_000;
    std::fs::write(
        temp.path().join(".codemason").join("codemason.json"),
        "{ not json",
    )
    .expect("break project config");
    codemason_config::Config::invalidate_load_cache();

    type_and_enter(&mut app, "next turn").await;

    assert!(
        app.session.pending_send_after_compact.is_none() && !app.session.compact_in_progress,
        "an unreadable config must not start auto-compaction: {}",
        app.status
    );
}

#[tokio::test]
async fn resume_continuation_via_slash_command() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.session.agent_halted = true;

    app.execute_slash_command("/resume").await;

    assert!(!app.session.agent_halted, "the halted flag is cleared");
    let text = last_message(&app);
    assert!(text.contains("previously interrupted"), "msg: {text}");
    assert!(
        app.log_entries
            .iter()
            .any(|e| e.message.contains("Resuming halted agent")),
        "resume is logged"
    );
}

#[tokio::test]
async fn resume_without_halt_reports_nothing_to_resume() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.session.agent_halted = false;

    app.execute_slash_command("/resume").await;

    assert_eq!(app.status, status_text::NOTHING_TO_RESUME);
}

#[tokio::test]
async fn ensure_session_creates_one_for_a_slash_command() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.session.session_id = None;

    app.execute_slash_command("/cost").await;

    assert!(
        app.session.session_id.is_some(),
        "a session is created on demand"
    );
    assert_ne!(app.sid_to_display_name.len(), 0);
}

#[tokio::test]
async fn load_session_restores_messages_and_cwd() {
    let (_g, _e, temp, mut app) = isolated_app();
    let dir = temp.path().join("work");
    std::fs::create_dir_all(&dir).expect("work dir");
    let session = app
        .session_processor
        .session_manager
        .create_session(dir.clone())
        .expect("create session");
    app.storage
        .create_message(&Message::user_text(&session.id, "restored"))
        .expect("seed message");

    let status_before = app.status.clone();
    app.load_session(&session.id).expect("load session");

    assert_eq!(app.session.session_id.as_deref(), Some(session.id.as_str()));
    assert_eq!(app.session.messages.len(), 1);
    assert_eq!(app.session.messages[0].text_content(), "restored");
    assert_eq!(
        app.status, status_before,
        "resuming a session announces nothing in the status line"
    );
    assert_eq!(app.cwd_path, dir, "the session working directory wins");
}

#[tokio::test]
async fn load_session_with_unknown_id_returns_error() {
    let (_g, _e, _t, mut app) = isolated_app();

    let err = app.load_session("does-not-exist").expect_err("must fail");

    assert!(err.to_string().contains("Session not found"), "err: {err}");
    assert!(
        app.session.session_id.is_some(),
        "the previous session is untouched"
    );
}

#[tokio::test]
async fn load_session_rebuilds_tool_step_map_from_tool_calls() {
    let (_g, _e, temp, mut app) = isolated_app();
    let session = app
        .session_processor
        .session_manager
        .create_session(temp.path().to_path_buf())
        .expect("create session");
    let mut state = codemason_agent::message::ToolCallState {
        status: codemason_agent::message::ToolCallStatus::Completed,
        input: serde_json::json!({}),
        output: None,
        error: None,
        duration_ms: None,
    };
    state.status = codemason_agent::message::ToolCallStatus::Error;
    let msg = Message::new(
        &session.id,
        codemason_agent::message::Role::Assistant,
        vec![codemason_agent::message::MessagePart::ToolCall {
            tool: "read".to_string(),
            call_id: "call-1".to_string(),
            state: Box::new(state),
        }],
    );
    app.storage.create_message(&msg).expect("seed tool call");

    app.load_session(&session.id).expect("load session");

    assert_eq!(app.tool_step_map.len(), 1);
    assert!(
        app.log_entries
            .iter()
            .any(|e| e.message.contains("[1.1] read [x] (restored)")),
        "the restored tool step is logged with its error icon"
    );
}

// ===========================================================================
// session_ops.rs - code index background tasks
// ===========================================================================

#[tokio::test]
async fn codeindex_graph_build_spawns_and_polls() {
    let (_g, _e, temp, mut app) = isolated_app();
    attach_index(&mut app, temp.path());

    app.execute_slash_command("/codeindex graph build").await;
    assert_eq!(app.status, status_text::CODEINDEX_BUILDING_GRAPH);
    assert!(app.code_index_graph_spawned);

    wait_until(|| app.poll_codeindex_bg_result()).await;
    assert!(!app.code_index_graph_spawned, "the latch clears on poll");
}

#[tokio::test]
async fn codeindex_graph_build_for_language_spawns() {
    let (_g, _e, temp, mut app) = isolated_app();
    attach_index(&mut app, temp.path());

    app.execute_slash_command("/codeindex graph lang rust")
        .await;

    assert_eq!(
        app.status,
        status_text::codeindex_building_graph_for("rust")
    );
    assert!(app.code_index_graph_spawned);
    wait_until(|| app.poll_codeindex_bg_result()).await;
    assert!(!app.code_index_graph_spawned);
}

#[tokio::test]
async fn codeindex_graph_build_refuses_a_second_build() {
    let (_g, _e, temp, mut app) = isolated_app();
    attach_index(&mut app, temp.path());
    app.code_index_graph_spawned = true;

    app.execute_slash_command("/codeindex graph build").await;

    assert_eq!(app.status, status_text::CODEINDEX_GRAPH_FAILED);
    let text = last_message(&app);
    assert!(text.contains("already running"), "msg: {text}");
}

#[tokio::test]
async fn codeindex_graph_build_without_index_is_refused() {
    let (_g, _e, _t, mut app) = isolated_app();

    app.execute_slash_command("/codeindex graph build").await;

    assert_eq!(app.status, status_text::CODEINDEX_NOT_ACTIVE);
}

#[tokio::test]
async fn codeindex_reindex_spawns_and_polls() {
    let (_g, _e, temp, mut app) = isolated_app();
    attach_index(&mut app, temp.path());

    app.execute_slash_command("/codeindex reindex").await;
    assert_eq!(app.status, status_text::CODEINDEX_REINDEXING);
    assert!(app.code_index_reindex_spawned);

    wait_until(|| app.poll_codeindex_bg_result()).await;
    assert!(!app.code_index_reindex_spawned);
}

#[tokio::test]
async fn codeindex_reindex_refuses_a_second_run() {
    let (_g, _e, temp, mut app) = isolated_app();
    attach_index(&mut app, temp.path());
    app.code_index_reindex_spawned = true;

    app.execute_slash_command("/codeindex reindex").await;

    assert_eq!(app.status, status_text::CODEINDEX_REINDEX_FAILED);
    assert!(last_message(&app).contains("already running"));
}

#[tokio::test]
async fn codeindex_graph_build_refuses_while_a_reindex_runs() {
    let (_g, _e, temp, mut app) = isolated_app();
    attach_index(&mut app, temp.path());
    app.code_index_reindex_spawned = true;

    app.execute_slash_command("/codeindex graph build").await;

    assert_eq!(app.status, status_text::CODEINDEX_GRAPH_FAILED);
    assert!(last_message(&app).contains("already running"));
    assert!(
        !app.code_index_graph_spawned,
        "the refused graph build takes no latch"
    );
}

#[tokio::test]
async fn codeindex_reindex_refuses_while_a_graph_build_runs() {
    let (_g, _e, temp, mut app) = isolated_app();
    attach_index(&mut app, temp.path());
    app.code_index_graph_spawned = true;

    app.execute_slash_command("/codeindex reindex").await;

    assert_eq!(app.status, status_text::CODEINDEX_REINDEX_FAILED);
    assert!(last_message(&app).contains("already running"));
    assert!(
        !app.code_index_reindex_spawned,
        "the refused reindex takes no latch"
    );
}

// ===========================================================================
// session_ops.rs - plugin store / connector catalogue install paths
// ===========================================================================

#[tokio::test]
async fn plugin_store_install_runs_off_loop_and_reports_failure() {
    let (_g, _e, _t, mut app) = isolated_app();
    let mut browser = PluginStoreBrowser::new(StoreKind::Codex, "", false);
    browser.set_entries(vec![store_entry("ghost", "no-such-plugin-source")]);
    app.plugin_store = Some(browser);

    app.plugin_store_install_selected();
    assert_eq!(
        app.plugin_store
            .as_ref()
            .and_then(|b| b.last_install.clone()),
        Some("installing ghost...".to_string()),
        "the panel records the in-flight install before the worker starts"
    );

    wait_until(|| app.poll_plugin_store_install_result()).await;

    let notice = app
        .plugin_store
        .as_ref()
        .and_then(|b| b.last_install.clone())
        .unwrap_or_default();
    assert!(notice.starts_with("install failed:"), "notice: {notice:?}");
    assert!(last_message(&app).contains("[err]"));
}

#[tokio::test]
async fn connector_catalogue_install_selected_records_in_flight_notice() {
    let (_g, _e, _t, mut app) = isolated_app();
    let mut browser = CatalogueBrowser::new("", false);
    browser.set_entries(
        vec![codemason_connectors::ConnectorDescriptor {
            id: codemason_connectors::ConnectorId::new("ghost").expect("valid id"),
            name: "ghost".to_string(),
            description: "ghost connector".to_string(),
            category: "developer".to_string(),
            tags: Vec::new(),
            source: "https://example.org/ghost.json".to_string(),
            marketplace: String::new(),
            provenance: Default::default(),
            auth: codemason_connectors::ConnectorAuthShape::None,
            auth_scope: Vec::new(),
            credential: None,
            servers: vec![codemason_connectors::ConnectorServer {
                id: "main".to_string(),
                transport: "stdio".to_string(),
                command: Some("echo".to_string()),
                args: Vec::new(),
                env: Default::default(),
                url: None,
                headers: Default::default(),
                url_pattern: None,
            }],
            unsupported: Vec::new(),
        }],
        0,
    );
    app.connector_store = Some(browser);

    app.connector_catalogue_install_selected();

    // The install itself contacts the live catalogue; only the state transition
    // the panel records before spawning the worker is asserted here.
    assert_eq!(
        app.connector_store
            .as_ref()
            .and_then(|b| b.last_install.clone()),
        Some("installing ghost...".to_string())
    );
}

#[tokio::test]
async fn connector_catalogue_install_refuses_already_installed() {
    let (_g, _e, _t, mut app) = isolated_app();
    let mut browser = CatalogueBrowser::new("", false);
    browser.set_installed(std::iter::once("ghost".to_string()).collect());
    browser.set_entries(Vec::new(), 0);
    app.connector_store = Some(browser);

    app.connector_catalogue_install_selected();

    assert_eq!(
        app.connector_store
            .as_ref()
            .and_then(|b| b.last_install.clone()),
        Some("no result highlighted".to_string())
    );
}

#[tokio::test]
async fn refresh_connector_catalogue_installed_without_panel_is_noop() {
    let (_g, _e, _t, mut app) = isolated_app();

    app.refresh_connector_catalogue_installed();

    assert!(app.connector_store.is_none());
}

// ===========================================================================
// session_ops.rs - editor / cursor / clipboard helpers
// ===========================================================================

#[tokio::test]
async fn cursor_moves_by_word_and_logical_line() {
    let mut app = support::make_app();
    app.session.input = "alpha beta\ngamma delta".to_string();
    app.session.input_cursor = 0;

    app.handle_key_event(key_mod(KeyCode::Right, KeyModifiers::CONTROL))
        .await;
    assert_eq!(
        app.session.input_cursor, 6,
        "Ctrl+Right lands after the first word"
    );

    app.handle_key_event(key_mod(KeyCode::Right, KeyModifiers::CONTROL))
        .await;
    assert_eq!(
        app.session.input_cursor, 11,
        "the second hop crosses the newline"
    );

    app.handle_key_event(key(KeyCode::Up)).await;
    assert_eq!(
        app.session.input_cursor, 0,
        "Up keeps column zero on the first line"
    );

    app.handle_key_event(key(KeyCode::Down)).await;
    assert_eq!(
        app.session.input_cursor, 11,
        "Down returns to line two, column zero"
    );
}

#[tokio::test]
async fn cursor_up_and_down_clamp_to_shorter_lines() {
    let mut app = support::make_app();
    app.session.input = "short\na much longer line".to_string();
    app.session.input_cursor = app.input_len_chars();

    // Up from the end of the long line lands at the end of the short one.
    app.handle_key_event(key(KeyCode::Up)).await;
    assert_eq!(app.session.input_cursor, 5);

    // Down from the end of the short line keeps the same column.
    app.handle_key_event(key(KeyCode::Down)).await;
    assert_eq!(app.session.input_cursor, 11);
}

#[tokio::test]
async fn cut_kb_selection_removes_the_selected_span() {
    let mut app = support::make_app();
    app.session.input = "hello world".to_string();
    app.session.input_cursor = 0;

    // Shift+Right selects one char at a time; select "hello".
    for _ in 0..5 {
        app.handle_key_event(key_mod(KeyCode::Right, KeyModifiers::SHIFT))
            .await;
    }
    app.handle_key_event(key_mod(KeyCode::Char('x'), KeyModifiers::CONTROL))
        .await;

    assert_eq!(app.session.input, " world");
    assert_eq!(app.session.kb_select_anchor, None);
}

/// In the GUI the window owns the clipboard: Alt+V asks it to paste (an image
/// arrives as a pasted image and is attached then) instead of reading the
/// clipboard here and logging a missing image before that paste arrives.
#[tokio::test]
async fn paste_image_from_frontend_clipboard_requests_paste_without_notice() {
    let mut app = support::make_app();
    codemason_app_core::clipboard::route_copies_to_frontend(true);

    app.handle_key_event(key_mod(KeyCode::Char('v'), KeyModifiers::ALT))
        .await;

    let requested = codemason_app_core::clipboard::take_frontend_paste_request();
    codemason_app_core::clipboard::route_copies_to_frontend(false);
    assert!(requested, "Alt+V asks the frontend to paste");
    assert!(
        !app.log_entries
            .iter()
            .any(|e| e.message.contains("No image data found in clipboard")),
        "no missing-image notice before the paste arrives"
    );
}

#[tokio::test]
async fn paste_image_from_clipboard_without_image_logs_notice() {
    // The guard pins the image query to "no image" as well as the text, so the
    // test never reads the developer's real clipboard: on a desktop that had
    // just taken a screenshot the paste attached that PNG and this failed.
    let _guard = codemason_app_core::clipboard::ClipboardTestOverrideGuard::new("just plain text");
    let mut app = support::make_app();

    app.handle_key_event(key_mod(KeyCode::Char('v'), KeyModifiers::ALT))
        .await;

    assert_eq!(app.session.pending_attachments.len(), 0);
    assert!(
        app.log_entries
            .iter()
            .any(|e| e.message.contains("No image data found in clipboard")),
        "the notice is logged: {:?}",
        app.log_entries
            .iter()
            .map(|e| e.message.clone())
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn paste_outside_scope_image_attaches_with_a_warning() {
    let (_g, _e, _temp, mut app) = isolated_app();
    // A path under the tempdir project is inside cwd, so use a second tempdir
    // (outside both the cwd and $HOME) to trigger the scope warning.
    let outside = crate::test_temp_dir().expect("outside dir");
    let png = outside.path().join("shot.png");
    std::fs::write(&png, b"png").expect("write image");
    let _guard = codemason_app_core::clipboard::ClipboardTestOverrideGuard::new(
        png.to_string_lossy().to_string(),
    );

    app.handle_key_event(key_mod(KeyCode::Char('v'), KeyModifiers::ALT))
        .await;

    assert_eq!(app.session.pending_attachments, vec![png.clone()]);
    assert!(
        app.log_entries
            .iter()
            .any(|e| e.message.contains("outside the working directory and home")),
        "the scope warning is logged: {:?}",
        app.log_entries
            .iter()
            .map(|e| e.message.clone())
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn paste_image_inside_the_project_in_another_spelling_has_no_warning() {
    let (_g, _e, temp, mut app) = isolated_app();
    app.cwd_path = temp.path().to_path_buf();
    std::fs::write(temp.path().join("shot.png"), b"png").expect("write image");
    let png = temp
        .path()
        .canonicalize()
        .expect("canonical")
        .join("shot.png");
    assert!(!png.starts_with(&app.cwd_path), "the spelling differs");
    let _guard = codemason_app_core::clipboard::ClipboardTestOverrideGuard::new(
        png.to_string_lossy().to_string(),
    );

    app.handle_key_event(key_mod(KeyCode::Char('v'), KeyModifiers::ALT))
        .await;

    assert_eq!(app.session.pending_attachments, vec![png]);
    let logged = |text: &str| app.log_entries.iter().any(|e| e.message.contains(text));
    assert!(!logged("outside the working directory and home"));
}

#[tokio::test]
async fn spool_log_window_history_writes_the_visible_log() {
    let (_g, _e, temp, mut app) = isolated_app();
    let spool = temp.path().join("logwindow.log");
    app.log_window_path = Some(spool.clone());
    app.log_entries.push(log_entry(1));

    // Alt+L toggles the log panel on, which spools the full history.
    app.handle_key_event(key_mod(KeyCode::Char('l'), KeyModifiers::ALT))
        .await;

    assert!(app.show_log);
    let body = std::fs::read_to_string(&spool).expect("spool written");
    assert!(body.contains("entry 1"), "body: {body}");
}

#[tokio::test]
async fn log_window_spool_redacts_secrets() {
    let (_g, _e, temp, mut app) = isolated_app();
    let spool = temp.path().join("logwindow.log");
    app.log_window_path = Some(spool.clone());
    let secret = "sk-abcdefghijklmnopqrstuvwx123456";
    let mut entry = log_entry(1);
    entry.message = format!("prompt sent: {secret}");
    app.log_entries.push(entry);

    // Alt+L toggles the log panel on, spooling the full history.
    app.handle_key_event(key_mod(KeyCode::Char('l'), KeyModifiers::ALT))
        .await;
    // A new entry while the panel is open appends to the spool.
    app.push_log(LogLevel::Info, format!("bang command: {secret}"), None);

    let body = std::fs::read_to_string(&spool).expect("spool written");
    assert!(
        !body.contains(secret),
        "secret leaked into the spool: {body}"
    );
    assert!(
        body.matches("[REDACTED]").count() >= 2,
        "both spool writers redact the entry: {body}"
    );
}

#[tokio::test]
async fn log_entries_are_trimmed_to_the_cap() {
    let (_g, _e, _t, mut app) = isolated_app();
    for seq in 0..1_200 {
        app.log_entries.push(log_entry(seq));
        app.log_line_cache.push(log_group());
    }

    // Any command pushes a log entry, which runs the FIFO trim.
    app.execute_slash_command("/cost").await;

    assert_eq!(app.log_entries.len(), 1_000);
    assert_eq!(app.log_line_cache.len(), 1_000);
}

#[test]
fn accept_file_menu_selection_handles_every_shape() {
    let mut app = support::make_app();

    // No menu at all.
    assert!(!app.accept_file_menu_selection());

    // An empty match list is refused.
    app.file_menu = Some(FileMenuState {
        matches: Vec::new(),
        selected: 0,
        scroll_offset: 0,
        query: String::new(),
        current_dir: None,
    });
    assert!(!app.accept_file_menu_selection());

    // The `<back to fuzzy>` row re-derives the fuzzy list and returns false.
    app.file_menu = Some(FileMenuState {
        matches: vec![FileMenuEntry {
            display: "<back to fuzzy>".to_string(),
            path: std::path::PathBuf::new(),
            is_dir: true,
        }],
        selected: 0,
        scroll_offset: 0,
        query: String::new(),
        current_dir: Some(std::path::PathBuf::from(".")),
    });
    assert!(!app.accept_file_menu_selection());

    // A file row with no active mention span just closes the menu.
    app.file_menu = Some(FileMenuState {
        matches: vec![FileMenuEntry {
            display: "notes.txt".to_string(),
            path: std::path::PathBuf::from("notes.txt"),
            is_dir: false,
        }],
        selected: 0,
        scroll_offset: 0,
        query: String::new(),
        current_dir: None,
    });
    app.session.input.clear();
    assert!(!app.accept_file_menu_selection());
    assert!(app.file_menu.is_none());
}

#[test]
fn accept_file_menu_selection_inserts_the_mention() {
    let mut app = support::make_app();
    app.session.input = "@not".to_string();
    app.session.input_cursor = app.input_len_chars();
    app.file_menu = Some(FileMenuState {
        matches: vec![FileMenuEntry {
            display: "notes.txt".to_string(),
            path: std::path::PathBuf::from("notes.txt"),
            is_dir: false,
        }],
        selected: 0,
        scroll_offset: 0,
        query: "not".to_string(),
        current_dir: None,
    });

    assert!(app.accept_file_menu_selection());
    assert_eq!(app.session.input, "@notes.txt");
    assert_eq!(app.session.input_cursor, app.input_len_chars());
    assert!(app.file_menu.is_none());
}

#[test]
fn accept_file_menu_selection_quotes_a_path_with_spaces() {
    let mut app = support::make_app();
    app.session.input = "@not".to_string();
    app.session.input_cursor = app.input_len_chars();
    app.file_menu = Some(FileMenuState {
        matches: vec![FileMenuEntry {
            display: "notes/weekly report.md".to_string(),
            path: std::path::PathBuf::from("notes/weekly report.md"),
            is_dir: false,
        }],
        selected: 0,
        scroll_offset: 0,
        query: "not".to_string(),
        current_dir: None,
    });

    assert!(app.accept_file_menu_selection());
    assert_eq!(app.session.input, r#"@"notes/weekly report.md""#);
    let refs = codemason_agent::reference::parse::parse_refs(&app.session.input);
    assert_eq!(refs.len(), 1, "the whole path is one reference");
    assert_eq!(refs[0].raw, "notes/weekly report.md");
}

#[test]
fn accept_file_menu_selection_navigates_into_a_directory() {
    let (_g, _e, temp, mut app) = isolated_app();
    std::fs::create_dir_all(temp.path().join("src")).expect("src dir");
    std::fs::write(temp.path().join("src").join("main.rs"), "fn main() {}").expect("file");
    app.file_menu = Some(FileMenuState {
        matches: vec![FileMenuEntry {
            display: "src/".to_string(),
            path: std::path::PathBuf::from("src"),
            is_dir: true,
        }],
        selected: 0,
        scroll_offset: 0,
        query: String::new(),
        current_dir: None,
    });

    assert!(!app.accept_file_menu_selection());

    let menu = app.file_menu.as_ref().expect("directory menu");
    assert_eq!(
        menu.current_dir.as_deref(),
        Some(std::path::Path::new("src"))
    );
    assert_eq!(menu.matches[0].display, "<back to fuzzy>");
    assert!(
        menu.matches.iter().any(|m| m.display == "src/main.rs"),
        "the directory contents are listed: {:?}",
        menu.matches
            .iter()
            .map(|m| m.display.clone())
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn plan_approval_restores_the_previous_agent() {
    let (_g, _e, _t, mut app) = isolated_app();
    let previous = app.session.agent_info.clone();
    app.session.agent_stack.push(previous);
    app.session.plan_approval_pending = Some(PlanApprovalState {
        plan_text: "1. do the thing".to_string(),
        anchor: None,
    });

    // The decision travels through app-core's single resolution path, which is
    // what the inline transcript widget calls.
    assert!(app.resolve_plan_pending(PlanDecision::Approve));

    assert!(app.session.plan_approval_pending.is_none());
    let all = slash_support::all_messages(&app);
    assert!(all.contains("Plan summary"), "messages: {all}");
    assert!(all.contains("1. do the thing"), "messages: {all}");
    assert!(app.session.force_new_message);
    assert_eq!(
        app.session.settled_plans.last().map(|p| p.decision),
        Some(PlanDecision::Approve),
        "the decision is recorded"
    );
}

#[tokio::test]
async fn plan_approval_with_empty_stack_logs_an_error() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.session.plan_approval_pending = Some(PlanApprovalState {
        plan_text: "1. orphan plan".to_string(),
        anchor: None,
    });

    assert!(app.resolve_plan_pending(PlanDecision::Approve));

    // Only the prose half ("agent stack is empty") is asserted here. The tool
    // name half of the same log line was migrated to `ExitPlanMode` by the
    // FR-023 rename, so this case is unaffected by that spelling change.
    assert!(
        app.log_entries
            .iter()
            .any(|e| e.message.contains("agent stack is empty")),
        "the empty stack is logged"
    );
}

// ===========================================================================
// Resolving a plan obeys the session's busy gate
// ===========================================================================

/// A follow-up submitted while the card was pending leaves a turn running, and
/// resolving then starts a second turn over the first. The plan stays pending,
/// so the decision is still the reader's to repeat once the session is free.
#[tokio::test]
async fn plan_resolution_is_refused_while_a_turn_is_processing() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.session.session_id = Some("s1".to_string());
    app.session.agent_stack.push(app.session.agent_info.clone());
    app.session.plan_approval_pending = Some(PlanApprovalState {
        plan_text: "1. do the thing".to_string(),
        anchor: None,
    });
    // A turn is executing.
    app.session.is_processing = true;

    for decision in [
        PlanDecision::Implement,
        PlanDecision::ImplementWithSwarm,
        PlanDecision::Approve,
        PlanDecision::Reject,
    ] {
        assert!(
            !app.resolve_plan_pending(decision),
            "{decision:?} must not resolve while a turn is processing"
        );
        assert!(
            app.session.plan_approval_pending.is_some(),
            "{decision:?} must leave the plan pending, not consume it"
        );
        assert!(
            app.session.settled_plans.is_empty(),
            "{decision:?} must record nothing while it is refused"
        );
    }

    // The turn ends, and the same decision now resolves.
    app.session.is_processing = false;
    assert!(app.resolve_plan_pending(PlanDecision::Approve));
    assert!(app.session.plan_approval_pending.is_none());
}

/// `dispatch_message` sets `cancel_flag` at once, while `is_processing` only
/// moves on `MessageStart`. Between the two, `is_input_blocked` is false and
/// the session is still busy: resolving then would overwrite the running
/// turn's cancellation flag, so a later stop would cancel the wrong work.
#[tokio::test]
async fn plan_resolution_is_refused_while_a_dispatched_turn_has_a_cancel_flag() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.session.session_id = Some("s1".to_string());
    app.session.agent_stack.push(app.session.agent_info.clone());
    app.session.plan_approval_pending = Some(PlanApprovalState {
        plan_text: "1. do the thing".to_string(),
        anchor: None,
    });
    // Dispatched but not yet started: the flag is set, `is_processing` is not,
    // so the busy gate's other inputs are all quiet. That is exactly the window
    // reading only `is_input_blocked` left open.
    assert!(
        !app.session.is_processing,
        "precondition: not processing yet"
    );
    assert!(
        !app.session.compact_in_progress
            && !app.session.auto_compact_in_progress
            && app.session.pending_send_after_compact.is_none(),
        "precondition: nothing else has the session busy"
    );
    let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    app.session.cancel_flag = Some(Arc::clone(&flag));

    assert!(
        !app.resolve_plan_pending(PlanDecision::Reject),
        "a plan must not resolve over a dispatched turn's cancel flag"
    );
    assert!(
        app.session.plan_approval_pending.is_some(),
        "the plan stays pending"
    );
    assert!(
        !flag.load(std::sync::atomic::Ordering::Acquire),
        "the running turn's cancel flag is untouched"
    );

    // The turn settles (as `MessageEnd` clears it) and the decision resolves.
    app.session.cancel_flag = None;
    assert!(app.resolve_plan_pending(PlanDecision::Reject));
}

/// Reject sends the plan agent back to work; the plan it then makes is carried
/// out by the agent from before `/plan`, not by the plan agent, which only reads.
#[tokio::test]
async fn a_plan_accepted_after_a_reject_goes_to_the_agent_from_before() {
    // After `/plan` in a chat with `general`, and after `/agent plan`.
    for from in ["general", "plan"] {
        let (_g, _e, _t, mut app) = isolated_app();
        app.session.session_id = Some("s1".to_string());
        let agent = app.cycleable_agents.iter().find(|a| a.name == from);
        app.session.agent_info = agent.expect("the agent").clone();
        app.session.agent_name = from.to_string();
        if from == "general" {
            app.execute_plan_delegation("s1", "Plan it".to_string(), String::new());
        }
        for decision in [PlanDecision::Reject, PlanDecision::Approve] {
            app.session.cancel_flag = None;
            app.session.plan_approval_pending = Some(PlanApprovalState {
                plan_text: "1. do the thing".to_string(),
                anchor: None,
            });
            assert!(app.resolve_plan_pending(decision));
        }
        assert_eq!(app.session.agent_name, "general", "from {from}");
        assert_eq!(app.session.agent_info.name, "general", "from {from}");
        assert!(app.session.agent_stack.is_empty(), "from {from}");
    }
}

/// A swarm's decomposition is one one-shot call that never sees the session
/// transcript, so "the plan above" would name content the model is not sent.
/// The goal carries the plan text itself.
#[tokio::test]
async fn plan_swarm_is_given_the_plan_text_itself() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.session.session_id = Some("s1".to_string());
    app.session.agent_stack.push(app.session.agent_info.clone());
    // `start_swarm` needs a model, or it refuses before recording the goal.
    configure_provider(&mut app, "test", "test/model");
    app.session.plan_approval_pending = Some(PlanApprovalState {
        plan_text: "1. Add a parser\n2. Add tests".to_string(),
        anchor: None,
    });

    // The registry has no such provider, so the decomposition call fails later;
    // the goal is recorded before that, which is what this asserts.
    let _ = app.resolve_plan_pending(PlanDecision::ImplementWithSwarm);

    let goal = app
        .session
        .swarm_state
        .as_ref()
        .map(|s| s.prompt.clone())
        .expect("the swarm recorded its goal");
    assert!(
        goal.contains("1. Add a parser"),
        "the goal must carry the plan's own text, got: {goal}"
    );
    assert!(
        goal.contains("2. Add tests"),
        "the goal must carry all of the plan, got: {goal}"
    );
    assert!(
        !goal.contains("the plan above"),
        "the goal must not point at a transcript the swarm cannot read, got: {goal}"
    );
}

// ===========================================================================
// models.rs - reports and model resolution
// ===========================================================================

#[tokio::test]
async fn provider_config_report_renders_config_and_models() {
    let config = r#"
    {
      "defaultAgent": "general",
      "provider": {
        "gemini": {
          "env": ["GEMINI_API_KEY", "GOOGLE_API_KEY"],
          "api": { "base_url": "https://example.invalid", "headers": { "X-Test": "1" } },
          "models": { "gemini-2.5-pro-preview-05-06": { "name": "Custom Pro" } },
          "options": { "region": "eu" }
        }
      }
    }
    "#;
    let (_g, _e, temp, mut app) = isolated(r#"{ "defaultAgent": "general" }"#);
    // A project config has its privileged provider `api` block stripped, so the
    // endpoint/headers must come from the user-global file the loader reads.
    let global = temp.path().join(".config").join("codemason");
    std::fs::create_dir_all(&global).expect("global config dir");
    std::fs::write(global.join("codemason.json"), config).expect("write global config");
    codemason_config::Config::invalidate_load_cache();
    app.storage
        .set_provider_auth("gemini", "test-key")
        .expect("store auth");

    app.execute_slash_command("/provider show").await;
    assert!(matches!(
        app.provider_setup,
        Some(ProviderSetupStep::ShowProviderConfig { .. })
    ));

    let enter = app.handle_key_event(key(KeyCode::Enter));
    futures::executor::block_on(enter);

    let text = last_message(&app);
    assert!(text.contains("From: /provider show"), "text: {text}");
    assert!(
        text.contains("Database (stored credential)"),
        "text: {text}"
    );
    assert!(text.contains("GEMINI_API_KEY"), "text: {text}");
    assert!(text.contains("API base URL"), "text: {text}");
    assert!(text.contains("X-Test"), "text: {text}");
    assert!(text.contains("Custom Pro"), "text: {text}");
    assert!(text.contains("region"), "text: {text}");
    assert!(text.contains("Available Models"), "text: {text}");
}

#[tokio::test]
async fn provider_config_report_without_config_section_notes_it() {
    let (_g, _e, _t, mut app) = isolated_app();
    let _ = ProviderSource::EnvVar;
    app.storage
        .set_provider_auth("openai", "test-key")
        .expect("store auth");
    // `/provider show` -> Enter renders the report for the first provider.
    app.execute_slash_command("/provider show").await;
    app.handle_key_event(key(KeyCode::Enter)).await;

    let text = last_message(&app);
    assert!(
        text.contains("Database (stored credential)"),
        "text: {text}"
    );
    assert!(
        text.contains("No custom configuration in codemason.json"),
        "text: {text}"
    );
    assert!(
        text.contains("No models available for this provider"),
        "text: {text}"
    );
}

#[tokio::test]
async fn provider_show_lists_the_router_when_a_cluster_is_saved() {
    let config = r#"
    {
      "defaultAgent": "general",
      "provider": {
        "gemini": { "env": ["GEMINI_API_KEY"] },
        "router": {
          "enabled": true,
          "tiers": {
            "SIMPLE": { "models": [ { "provider": "gemini", "model": "gemini-2.5-flash-preview-05-20" } ] }
          }
        }
      }
    }
    "#;
    let (_g, _e, temp, mut app) = isolated(r#"{ "defaultAgent": "general" }"#);
    // `load_raw_router_config` walks the App's `config_paths` (the project
    // config), reading the raw JSON directly, so the router block must live in
    // the project file rather than the user-global one.
    std::fs::create_dir_all(temp.path().join(".codemason")).expect("create .codemason");
    std::fs::write(temp.path().join(".codemason/codemason.json"), config)
        .expect("write project config");
    codemason_config::Config::invalidate_load_cache();
    app.storage
        .set_provider_auth("gemini", "test-key")
        .expect("store auth");

    app.execute_slash_command("/provider show").await;

    let providers = match app.provider_setup.as_ref().expect("setup") {
        ProviderSetupStep::ShowProviderConfig { providers, .. } => providers.clone(),
        other => panic!("expected ShowProviderConfig, got {other:?}"),
    };
    assert!(
        providers.iter().any(|p| p.id == "router"),
        "the saved cluster is listed: {:?}",
        providers.iter().map(|p| p.id.clone()).collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn provider_show_skips_the_router_for_invalid_json() {
    let (_g, _e, temp, mut app) = isolated_app();
    app.storage
        .set_provider_auth("gemini", "test-key")
        .expect("store auth");
    let path = temp.path().join("broken.json");
    std::fs::write(&path, "{ not json").expect("write broken config");
    app.config_paths = vec![path];

    app.execute_slash_command("/provider show").await;

    let providers = match app.provider_setup.as_ref().expect("setup") {
        ProviderSetupStep::ShowProviderConfig { providers, .. } => providers.clone(),
        other => panic!("expected ShowProviderConfig, got {other:?}"),
    };
    assert!(providers.iter().all(|p| p.id != "router"));
}

#[tokio::test]
async fn cost_summary_groups_by_provider_and_uses_known_costs() {
    let (_g, _e, _t, mut app) = isolated_app();
    app.storage
        .create_session("costed", "/tmp/cost")
        .expect("create_session");
    app.session.session_id = Some("costed".to_string());
    let part = |provider: &str, model: &str, input_tokens, output_tokens, state| CostPart {
        provider_id: provider.to_string(),
        model_id: model.to_string(),
        requests: 1,
        input_tokens,
        output_tokens,
        state,
        ..CostPart::default()
    };
    let parts = [
        CostPart {
            cost_usd: 0.0016,
            ..part(
                "gemini",
                "gemini-2.5-flash-preview-05-20",
                1_000,
                500,
                CostState::Estimated,
            )
        },
        part("other", "unknown-model", 100, 100, CostState::Unknown),
    ];
    app.storage
        .create_cost_parts("costed", &parts)
        .expect("create_cost_parts");

    app.execute_slash_command("/cost").await;

    assert_eq!(app.status, status_text::COST_SUMMARY);
    let text = last_message(&app);
    assert!(text.contains("Samples: 2"), "text: {text}");
    assert!(text.contains("By provider:"), "text: {text}");
    assert!(text.contains("gemini:"), "text: {text}");
}

#[tokio::test]
async fn cost_summary_without_a_session_reports_unknown_duration() {
    let (_g, _e, _t, mut app) = isolated_app();
    // Pointing the app at a session the store does not hold makes the duration
    // lookup report "unknown". Its running turn has a request to report on.
    app.session.session_id = Some("no-such-session".to_string());
    app.handle_event(Event::RequestCosted {
        session_id: "no-such-session".to_string(),
        run_id: "run".to_string(),
        cost: RequestCost {
            provider_id: "gemini".to_string(),
            model_id: "gemini-2.5-pro-preview-05-06".to_string(),
            input_tokens: 10,
            output_tokens: 10,
            ..RequestCost::default()
        },
    })
    .await;
    app.execute_slash_command("/cost").await;
    let text = last_message(&app);
    assert!(text.contains("Session duration: unknown"), "text: {text}");
}

#[tokio::test]
async fn model_show_renders_resolved_metadata_and_thinking() {
    let (_g, _e, _t, mut app) = isolated_app();
    configure_provider(&mut app, "gemini", "gemini/gemini-2.5-pro-preview-05-06");
    app.session.selected_model_ctx_window = Some(1_048_576);

    app.execute_slash_command("/model show").await;

    assert_eq!(app.status, status_text::ACTIVE_MODEL_METADATA);
    let text = last_message(&app);
    assert!(text.contains("## Capabilities"), "text: {text}");
    assert!(text.contains("Context window"), "text: {text}");
    assert!(text.contains("## Cost"), "text: {text}");
    assert!(text.contains("## Thinking"), "text: {text}");
}

#[tokio::test]
async fn model_show_falls_back_when_metadata_is_unresolvable() {
    let (_g, _e, _t, mut app) = isolated_app();
    configure_provider(&mut app, "gemini", "gemini/not-a-real-model");
    app.session.selected_model_ctx_window = Some(8_192);

    app.execute_slash_command("/model show").await;

    let text = last_message(&app);
    assert!(
        text.contains("Metadata could not be resolved"),
        "text: {text}"
    );
    assert!(text.contains("Cached context window"), "text: {text}");
    assert!(text.contains("8192"), "text: {text}");
}

#[tokio::test]
async fn tools_list_renders_every_tool_and_its_source() {
    let (_g, _e, _t, mut app) = isolated_app();

    app.execute_slash_command("/tools list").await;

    let text = last_message(&app);
    assert!(text.contains("Tools ("), "text: {text}");
    assert!(
        !text.contains("Tool Family Visibility"),
        "the visibility table is gone: {text}"
    );
    assert!(text.contains("internal"), "text: {text}");
    assert!(
        text.contains("codeindex_search"),
        "a family tool is listed like any other: {text}"
    );
}

#[test]
fn backfill_model_ctx_window_fills_from_the_registry() {
    let mut app = support::make_app();
    app.session.selected_model = Some("gemini/gemini-2.5-pro-preview-05-06".to_string());
    app.session.selected_model_ctx_window = None;

    app.backfill_model_ctx_window();

    assert_eq!(app.session.selected_model_ctx_window, Some(1_048_576));
}

#[test]
fn backfill_model_ctx_window_ignores_unparsable_and_unknown_models() {
    let mut app = support::make_app();

    // No model at all.
    app.session.selected_model = None;
    app.backfill_model_ctx_window();
    assert_eq!(app.session.selected_model_ctx_window, None);

    // No provider separator.
    app.session.selected_model = Some("bare-model".to_string());
    app.backfill_model_ctx_window();
    assert_eq!(app.session.selected_model_ctx_window, None);

    // A model the registry does not advertise.
    app.session.selected_model = Some("gemini/not-a-model".to_string());
    app.backfill_model_ctx_window();
    assert_eq!(app.session.selected_model_ctx_window, None);
}

#[test]
fn try_restore_provider_model_restores_and_prunes() {
    let mut app = support::make_app();
    app.storage
        .set_setting("provider_gemini_last_model", "gemini-2.5-pro-preview-05-06")
        .expect("seed setting");

    let entry = app
        .try_restore_provider_model("gemini", "Google Gemini")
        .expect("model restored");
    assert_eq!(entry.id, "gemini-2.5-pro-preview-05-06");
    assert_eq!(
        app.session.selected_model.as_deref(),
        Some("gemini/gemini-2.5-pro-preview-05-06")
    );
    assert_eq!(
        app.configured_provider.as_ref().map(|p| p.id.as_str()),
        Some("gemini")
    );

    // A stale persisted model is pruned and reported.
    app.storage
        .set_setting("provider_gemini_last_model", "retired-model")
        .expect("seed stale setting");
    assert!(
        app.try_restore_provider_model("gemini", "Google Gemini")
            .is_none()
    );
    assert_eq!(app.status, status_text::model_unavailable("retired-model"));
    assert_eq!(
        app.storage
            .get_setting("provider_gemini_last_model")
            .expect("read setting"),
        None
    );

    // No persisted model at all.
    assert!(
        app.try_restore_provider_model("gemini", "Google Gemini")
            .is_none()
    );
}

#[tokio::test]
async fn model_discovery_finished_event_caches_models() {
    let (_g, _e, _t, mut app) = isolated_app();
    let discovery = codemason_llm::providers::gemini::gemini_default_models("gemini");
    let models: Vec<serde_json::Value> = discovery
        .iter()
        .map(|m| serde_json::to_value(m).expect("serialize model"))
        .collect();

    app.handle_event(Event::ProviderLoadingFinished {
        provider_id: "gemini".to_string(),
        provider_name: "Google Gemini".to_string(),
        models,
        error: None,
    })
    .await;

    assert!(app.model_loading_state.is_none());
    let cached = app
        .storage
        .get_discovered_models("gemini")
        .expect("read cache")
        .unwrap_or_default();
    assert!(
        cached.contains("gemini-2.5-pro-preview-05-06"),
        "cached: {cached}"
    );
}

#[test]
fn paste_text_into_provider_setup_covers_every_field_shape() {
    let mut app = support::make_app();

    // No dialog open: nothing happens.
    app.paste_text_into_provider_setup("ignored");
    assert!(app.provider_setup.is_none());

    // EnterKey: active field 0 is the key, field 1 the endpoint.
    app.provider_setup = Some(ProviderSetupStep::EnterKey {
        provider_id: "anthropic".to_string(),
        provider_name: "Anthropic".to_string(),
        key_field: InputField::new(),
        endpoint_field: InputField::new(),
        active_field: 0,
        error: None,
    });
    app.paste_text_into_provider_setup("sk-key\r\n");
    match app.provider_setup.as_ref().expect("dialog") {
        ProviderSetupStep::EnterKey { key_field, .. } => assert_eq!(key_field.text(), "sk-key\n"),
        other => panic!("expected EnterKey, got {other:?}"),
    }
    app.paste_text_into_provider_setup("");

    // GitLabSetup: URL field then token field.
    app.provider_setup = Some(ProviderSetupStep::GitLabSetup {
        url: InputField::new(),
        token: InputField::new(),
        active_field: 0,
        error: None,
    });
    app.paste_text_into_provider_setup("https://gitlab.example");
    app.paste_text_into_provider_setup("glpat-token");
    match app.provider_setup.as_ref().expect("dialog") {
        ProviderSetupStep::GitLabSetup { url, token, .. } => {
            assert_eq!(url.text(), "https://gitlab.exampleglpat-token");
            assert_eq!(url.cursor(), url.text().chars().count());
            assert_eq!(token.text(), "");
            assert_eq!(token.cursor(), 0);
        }
        other => panic!("expected GitLabSetup, got {other:?}"),
    }
    if let Some(ProviderSetupStep::GitLabSetup { active_field, .. }) = app.provider_setup.as_mut() {
        *active_field = 1;
    }
    app.paste_text_into_provider_setup("glpat-token");
    match app.provider_setup.as_ref().expect("dialog") {
        ProviderSetupStep::GitLabSetup { token, .. } => {
            assert_eq!(token.text(), "glpat-token")
        }
        other => panic!("expected GitLabSetup, got {other:?}"),
    }
}

#[tokio::test]
async fn provider_health_check_marks_unknown_then_available() {
    let (_g, _e, _t, mut app) = isolated_app();

    // No configured provider: the latch stays "unknown" (0).
    app.configured_provider = None;
    close_done_step(&mut app).await;
    assert_eq!(
        app.session
            .provider_health
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );

    // An API-key provider is trusted present, so the check reports "up" (1).
    configure_provider(&mut app, "openai", "openai/gpt-4o");
    close_done_step(&mut app).await;
    for _ in 0..50 {
        if app
            .session
            .provider_health
            .load(std::sync::atomic::Ordering::Relaxed)
            != 0
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        app.session
            .provider_health
            .load(std::sync::atomic::Ordering::Relaxed),
        1
    );
}

// ===========================================================================
// state.rs - MCP enable, connector status, polls and housekeeping
// ===========================================================================

#[tokio::test]
async fn set_mcp_server_enabled_rejects_an_unknown_server() {
    let (_g, _e, _t, mut app) = isolated_app();

    let report = app.set_mcp_server_enabled("nope", true).await;

    assert!(report.contains("[err]"), "report: {report}");
    assert!(
        report.contains("not a known MCP server"),
        "report: {report}"
    );
}

#[tokio::test]
async fn set_mcp_server_enabled_without_live_client_persists_the_choice() {
    let (_g, _e, temp, mut app) = isolated(
        r#"{ "defaultAgent": "general", "mcp": { "echo": { "type": "stdio", "command": "echo" } } }"#,
    );
    // The project config strips the privileged `mcp` block, so seed the global
    // config file the loader actually reads.
    let global = temp.path().join(".config").join("codemason");
    std::fs::create_dir_all(&global).expect("global config dir");
    std::fs::write(
        global.join("codemason.json"),
        r#"{ "mcp": { "echo": { "type": "stdio", "command": "echo" } } }"#,
    )
    .expect("write global config");
    codemason_config::Config::invalidate_load_cache();

    let report = app.set_mcp_server_enabled("echo", false).await;

    assert!(report.contains("[ok]"), "report: {report}");
    assert!(report.contains("is now disabled"), "report: {report}");
    let ledger = codemason_agent::mcp::McpEnableLedger::load();
    assert!(!ledger.is_enabled("echo"));
    assert_eq!(app.mcp_enabled_map.get("echo").copied(), Some(false));
}

#[tokio::test]
async fn connector_status_refresh_without_a_live_session_is_a_noop() {
    let (_g, _e, _t, mut app) = isolated_app();

    app.execute_slash_command("/connectors disable ghost").await;

    assert!(
        app.session_processor
            .connector_statuses::<Vec<codemason_connectors::ConnectorStatus>>()
            .await
            .is_none(),
        "no live session means nothing is published"
    );
}

#[tokio::test]
async fn connector_status_refresh_publishes_from_the_live_session() {
    let (_g, _e, _t, mut app) = isolated_app();
    let (dirs, config) = store_and_config(&app.cwd_path);
    app.session_processor
        .set_connector_session(Arc::new(tokio::sync::Mutex::new(ConnectorSession::new(
            dirs,
            config,
            Vec::new(),
        ))))
        .await;

    app.execute_slash_command("/connectors disable ghost").await;

    let published = app
        .session_processor
        .connector_statuses::<Vec<codemason_connectors::ConnectorStatus>>()
        .await
        .expect("statuses published");
    assert_eq!(published.len(), 0, "an empty store publishes an empty set");
}

/// The Sessions pane's agent rows show elapsed time only in their hover
/// tooltips, and the GUI animates an active row's indicator itself, so a
/// live row in the shown pane no longer keeps the safety redraw running.
#[test]
fn needs_periodic_redraw_ignores_live_sessions_pane_rows() {
    use codemason_agent::task::{ReportStatus, TaskEntry, TaskStatus};

    let mut app = support::make_app();
    assert!(!app.needs_periodic_redraw());

    // A running agent task in the shown Sessions pane.
    app.sidebar.visible = true;
    app.active_tasks.push(TaskEntry {
        id: "t1".to_string(),
        parent_session_id: "s1".to_string(),
        child_session_id: "c1".to_string(),
        agent_name: "explore".to_string(),
        task_prompt: "x".to_string(),
        model: None,
        background: true,
        detached: false,
        status: TaskStatus::Running,
        result: None,
        error: None,
        created_at: chrono::Utc::now(),
        completed_at: None,
        reported: false,
        waiter_count: 0,
        output_file: None,
        report_status: ReportStatus::default(),
        time_bound_secs: None,
    });
    assert!(!app.needs_periodic_redraw(), "a running sub-agent row");

    // A running background shell task.
    app.bg_tasks.push(codemason_app_core::app::BgTaskView {
        id: "b1".to_string(),
        session_id: "s1".to_string(),
        command: "sleep 1".to_string(),
        status: "running".to_string(),
        created_at: chrono::Utc::now(),
        completed_at: None,
        exit_code: None,
    });
    assert!(!app.needs_periodic_redraw(), "a running shell task row");

    // A working teammate.
    app.session.active_team = Some(TeamConfig::new("alpha", "s1"));
    let mut member = TeamMember::new("writer", "tm-001", "general");
    member.status = MemberStatus::Working;
    app.session.team_members.push(member);
    assert!(!app.needs_periodic_redraw(), "a working teammate row");
}

#[test]
fn housekeeping_due_at_tracks_the_poll_interval() {
    let mut app = support::make_app();
    app.jobs_last_poll = std::time::Instant::now();

    let due = app.housekeeping_due_at();

    assert_eq!(due, app.jobs_last_poll + HOUSEKEEPING_INTERVAL);
    assert!(due > app.jobs_last_poll);
}

#[test]
fn poll_active_tasks_reconcile_uses_the_lag_counter() {
    let mut app = support::make_app();
    app.seen_event_lag = 0;
    app.tui_event_lag
        .store(7, std::sync::atomic::Ordering::Relaxed);

    app.poll_active_tasks_reconcile();

    assert_eq!(app.seen_event_lag, 7, "the lag counter is adopted");
    assert!(!app.active_tasks_reconcile_inflight, "no manager to query");

    // A landed snapshot clears the in-flight latch.
    {
        let mut guard = app
            .active_tasks_reconcile_result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = Some(Vec::new());
    }
    app.active_tasks_reconcile_inflight = true;
    app.poll_active_tasks_reconcile();
    assert!(!app.active_tasks_reconcile_inflight);
}

#[test]
fn poll_active_tasks_reconcile_skips_while_in_flight() {
    let mut app = support::make_app();
    app.active_tasks_reconcile_inflight = true;
    app.seen_event_lag = 3;
    app.tui_event_lag
        .store(9, std::sync::atomic::Ordering::Relaxed);

    app.poll_active_tasks_reconcile();

    assert_eq!(
        app.seen_event_lag, 3,
        "an in-flight fetch suppresses a new one"
    );
}

#[test]
fn poll_question_expiry_falls_back_to_the_first_option() {
    let mut app = support::make_app();
    app.session
        .questions
        .push(PendingQuestion::new(QuestionRequest {
            id: "q1".to_string(),
            session_id: "s1".to_string(),
            question: "choose".to_string(),
            options: vec!["first".to_string(), "second".to_string()],
            default_index: None,
            expire_at_ms: Some(1),
            secret: false,
        }));
    app.session.questions[0].draft = "half typed".to_string();

    app.poll_question_expiry();

    assert_eq!(app.session.questions.len(), 0);
    assert!(
        app.log_entries.iter().any(|e| e
            .message
            .contains("question timed out; defaulting to: first")),
        "the fallback answer is logged"
    );
}

#[test]
fn refresh_plugin_store_installed_is_a_noop_without_a_panel() {
    let mut app = support::make_app();

    app.refresh_plugin_store_installed();

    assert!(app.plugin_store.is_none());
}

#[tokio::test]
async fn connector_url_prompt_submit_with_a_matching_address_starts_the_install() {
    // Isolated: the install worker this starts resolves its store and catalogue
    // from the temporary project, never the real configuration.
    let (_g, _e, _t, mut app) = isolated_app();
    let mut browser = CatalogueBrowser::new("", false);
    browser.set_entries(
        vec![codemason_connectors::ConnectorDescriptor {
            id: codemason_connectors::ConnectorId::new("tenant").expect("valid id"),
            name: "Tenant".to_string(),
            description: "tenant-hosted connector".to_string(),
            category: "developer".to_string(),
            tags: Vec::new(),
            source: "https://example.org/tenant.json".to_string(),
            marketplace: String::new(),
            provenance: Default::default(),
            auth: codemason_connectors::ConnectorAuthShape::Oauth,
            auth_scope: Vec::new(),
            credential: None,
            servers: vec![codemason_connectors::ConnectorServer {
                id: "main".to_string(),
                transport: "http".to_string(),
                command: None,
                args: Vec::new(),
                env: Default::default(),
                url: None,
                headers: Default::default(),
                url_pattern: Some("^https://[^/]+\\.tenant\\.test/mcp".to_string()),
            }],
            unsupported: Vec::new(),
        }],
        0,
    );
    app.connector_store = Some(browser);

    app.connector_catalogue_install_selected();
    app.connector_url_prompt_insert("https://acme.tenant.test/mcp\n");
    assert_eq!(
        app.connector_store
            .as_ref()
            .and_then(|b| b.server_url_prompt.as_ref())
            .map(|p| p.value.clone()),
        Some("https://acme.tenant.test/mcp".to_string()),
        "a pasted line break is dropped"
    );
    app.connector_url_prompt_submit();

    let browser = app.connector_store.as_ref().expect("panel open");
    assert!(browser.server_url_prompt.is_none());
    assert_eq!(
        browser.last_install.as_deref(),
        Some("installing tenant...")
    );
}
