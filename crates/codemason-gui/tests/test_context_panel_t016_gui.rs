//! Tests for the Context side panel (spec `contextpanel`).
//!
//! - **T-016**: Machine-executable validation of `specs/contextpanel/TESTPLAN.md`.
//!
//! Each test walks one manual test case (TC-001..TC-007) through the real TUI
//! pipeline: `handle_key_event` for the Alt+C binding and a full-frame
//! `layout::render` on a ratatui `TestBackend`, asserting the results the
//! plan spells out without a human at the terminal. Interactive-only aspects
//! that cannot run headlessly (a live LLM turn, real font/terminal rendering)
//! are called out in the affected test's doc comments.
//!
//! Ported to codemason-gui when the terminal UI was removed: each terminal
//! draw of the original `crates/codemason-tui/tests/test_context_panel_t016.rs`
//! is replaced by a GUI frame (`crate::frame::publish`) that returns the
//! Context pane's text (`crate::frame::context_text`) while the panel is
//! shown. Assertions on terminal geometry (the reserved column, the chat
//! width) have no GUI equivalent: the dock places the pane, and
//! `test_context_panel_t002_gui` checks that the shell shows and hides it.

mod support;

use crate::term_events::CrosstermAppExt;
use std::time::Duration;

use crate::term_events::{KeyCode, KeyEvent, KeyModifiers};
use codemason_agent::message::{Message, MessagePart, Role};
use codemason_app_core::app::App;

/// `draw` without its terminal draw: a GUI frame (`crate::frame::publish`),
/// returning the Context pane's drawn text while the panel is shown (empty
/// otherwise).
fn draw_effects(app: &mut App, _cols: u16, _rows: u16) -> String {
    crate::frame::publish(app);
    if app.show_context_panel {
        crate::frame::context_text(app)
    } else {
        String::new()
    }
}

/// Send the Alt+C key chord TC-001 presses.
async fn press_alt_c(app: &mut App) {
    app.handle_key_event(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::ALT))
        .await;
}

/// Wait for a scheduled background snapshot to be adopted (FR-015 refresh
/// path), mirroring the TUI poll cycle that follows any context change.
async fn drain_snapshot_polling(app: &mut App) {
    for _ in 0..100 {
        app.poll_context_snapshot_refresh();
        if !app.session.context_refresh_inflight {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    app.poll_context_snapshot_refresh();
}

/// Registry-resolved `(provider, model, context_window)` triples, filtered to
/// models that advertise a positive limit (mirrors the T-008 helper).
fn registry_models(app: &App) -> Vec<(String, String, usize)> {
    let mut models = Vec::new();
    for p in app.provider_registry.list() {
        for m in &p.models {
            if m.context_window > 0 {
                models.push((p.id.clone(), m.id.clone(), m.context_window));
            }
        }
    }
    models
}

#[tokio::test]
async fn tc001_alt_c_toggles_panel_open_and_closed() {
    let mut app = support::make_app();
    assert!(!app.show_context_panel, "precondition: panel starts hidden");
    // Toggling the panel leaves the status line alone.
    let before = app.status.clone();

    // Step 1: the first Alt+C opens the panel.
    press_alt_c(&mut app).await;
    assert!(app.show_context_panel, "step 1: panel opens");
    assert_eq!(app.status, before);

    // Step 2: a right-hand panel appears; the chat area shrinks.
    let first = draw_effects(&mut app, 100, 30);
    let titled = first.lines().any(|line| line == "Context");
    assert!(titled, "step 2: panel titled Context");

    drain_snapshot_polling(&mut app).await;

    // Step 3: the second Alt+C closes it; full width returns.
    press_alt_c(&mut app).await;
    assert!(!app.show_context_panel, "step 3: panel closes");
    assert_eq!(app.status, before);
    draw_effects(&mut app, 100, 30);

    // Step 5: the third Alt+C reopens it in the same place (the plan's step 4
    // is only a pause between key presses).
    press_alt_c(&mut app).await;
    assert!(app.show_context_panel, "step 5: panel reopens");
    draw_effects(&mut app, 100, 30);
}

#[tokio::test]
async fn tc002_system_prompt_row_and_model_capacity() {
    // FR-010: with a provider-advertised window, the capacity row renders
    // percentages for every partition.
    let mut app = support::make_app();
    let models = registry_models(&app);
    assert!(!models.is_empty(), "registry advertises at least one model");
    let (prov, model, window) = models[0].clone();
    app.session.selected_model = Some(format!("{prov}/{model}"));
    app.show_context_panel = true;
    drain_snapshot_polling(&mut app).await;
    let text = draw_effects(&mut app, 100, 40);
    let snapshot = app.context_effective_snapshot();
    assert_eq!(
        snapshot.context_window_tokens,
        Some(window),
        "panel resolves the selected model's advertised capacity (FR-010)"
    );
    assert!(text.contains("System prompt"), "capacity row present");
    assert!(snapshot.system_prompt_tokens > 0, "partition is non-zero");
    assert!(
        text.contains('%'),
        "percentages render when window is known"
    );

    // FR-011: when no provider reports a limit, percentages read "unknown"
    // while absolute token counts remain visible. Force all three capacity
    // paths (selected_model, agent_info.model, selected_model_ctx_window
    // fallback) to miss.
    let mut app = support::make_app();
    app.session.agent_info.model = None;
    app.session.selected_model = Some("no-such-provider/no-such-model".to_string());
    app.session.selected_model_ctx_window = None;
    assert!(app.active_context_window_tokens().is_none());
    app.show_context_panel = true;
    drain_snapshot_polling(&mut app).await;
    let text = draw_effects(&mut app, 100, 40);
    assert!(text.contains("unknown"), "FR-011: unknown percentages");
    assert!(
        text.lines()
            .any(|l| l.contains("System prompt") && l.chars().any(|c| c.is_ascii_digit())),
        "FR-011: absolute token counts still shown"
    );
}

#[tokio::test]
async fn tc003_tool_catalog_and_metadata_rows() {
    let mut app = support::make_app();
    app.show_context_panel = true;
    drain_snapshot_polling(&mut app).await;
    let text = draw_effects(&mut app, 100, 40);
    let snapshot = app.context_effective_snapshot();

    assert!(text.contains("Built-in tools"), "catalog row present");
    assert!(text.contains("MCP tools"), "MCP catalog row present");
    assert!(text.contains("Tool metadata"), "metadata row present");
    assert!(
        snapshot.tool_catalog_tokens > 0,
        "default registry exposes many tools (FR-006)"
    );
    // Plan arithmetic: catalog + metadata is at least catalog alone.
    assert!(
        snapshot.tool_catalog_tokens + snapshot.tool_metadata_tokens
            >= snapshot.tool_catalog_tokens
    );
}

#[tokio::test]
async fn tc004_history_updated_after_chat() {
    let mut app = support::make_app();
    app.show_context_panel = true;
    drain_snapshot_polling(&mut app).await;
    draw_effects(&mut app, 100, 40);
    let before_count = app.conversation_message_count();
    let before_tokens = app.conversation_history_token_count();
    assert_eq!(before_count, 0, "precondition: empty history");

    // Steps 2-3: a user message, then the assistant reply. A live LLM turn is
    // not available headlessly, so the turn is injected at the same layer the
    // event handler commits it; FR-013's refresh trigger is issued explicitly.
    app.session.messages.push(Message::new(
        "t016-tc004",
        Role::User,
        vec![MessagePart::Text { text: "hi".into() }],
    ));
    app.session.messages.push(Message::new(
        "t016-tc004",
        Role::Assistant,
        vec![MessagePart::Text {
            text: "y".repeat(500),
        }],
    ));
    app.schedule_context_snapshot_refresh();
    drain_snapshot_polling(&mut app).await;
    let text = draw_effects(&mut app, 100, 40);

    assert!(
        app.conversation_history_token_count() > before_tokens,
        "step 4: history token count grows"
    );
    assert_eq!(
        app.conversation_message_count(),
        before_count + 2,
        "step 4: user + assistant replies raise message count by two"
    );
    let snapshot = app.context_effective_snapshot();
    assert!(snapshot.history_tokens > 0);
    assert!(text.contains("2 messages"), "message count re-read");
}

#[tokio::test]
async fn tc005_total_and_headroom_arithmetic() {
    let mut app = support::make_app();
    let models = registry_models(&app);
    let (prov, model, window) = models[0].clone();
    app.session.selected_model = Some(format!("{prov}/{model}"));
    app.session.messages.push(Message::new(
        "t016-tc005",
        Role::User,
        vec![MessagePart::Text {
            text: "s".repeat(300),
        }],
    ));
    app.show_context_panel = true;
    drain_snapshot_polling(&mut app).await;
    draw_effects(&mut app, 100, 40);
    let snapshot = app.context_effective_snapshot();

    // Step 3: "Total used" equals the sum of the displayed partitions.
    let sum = snapshot.system_prompt_tokens
        + snapshot.tool_catalog_tokens
        + snapshot.tool_metadata_tokens
        + snapshot.history_tokens;
    assert_eq!(snapshot.total_tokens(), sum);

    // Headroom equals capacity minus total used (saturating at zero).
    assert_eq!(
        snapshot.remaining_tokens(),
        Some((window as u64).saturating_sub(sum))
    );

    // Total percentage = total / capacity * 100. The render formats this to
    // whole percents; the underlying snapshot value is exact.
    let expected = (sum as f64 / window as f64) * 100.0;
    let actual = snapshot.total_percent().expect("window advertised");
    assert!((actual - expected).abs() < 1e-9);
}

#[tokio::test]
async fn tc006_panel_content_never_enters_llm_history() {
    // FR-016/TC-006: opening and rendering the panel must not touch the
    // conversation the next request carries. The plan's conversational probe
    // ("what panel do you see") needs a live model, so this walks the
    // structural guarantee instead: no synthetic message, no history mutation.
    let mut app = support::make_app();
    let before_count = app.conversation_message_count();
    let before_tokens = app.conversation_history_token_count();

    app.show_context_panel = true;
    drain_snapshot_polling(&mut app).await;
    draw_effects(&mut app, 100, 40);
    assert_eq!(app.conversation_message_count(), before_count);
    assert_eq!(app.conversation_history_token_count(), before_tokens);

    // Render a second frame over an adopted cache - still no history change.
    draw_effects(&mut app, 100, 40);
    assert_eq!(app.conversation_message_count(), before_count);
    assert_eq!(app.conversation_history_token_count(), before_tokens);
}

#[tokio::test]
async fn tc007_refresh_after_model_switch() {
    let mut app = support::make_app();
    // Pin the working directory to a private, empty directory outside any
    // git repository (so the system temp dir, not target/temp). The measured
    // system prompt includes `git status` of the working directory, and
    // `make_app` takes it from the process cwd - this checkout - where other
    // tests running in parallel create and remove files. A file appearing
    // between the two snapshots below changed the measured partitions and
    // failed the "only the capacity changed" assertion.
    let workspace = tempfile::tempdir().expect("tempdir");
    app.cwd_path = workspace.path().to_path_buf();
    app.cwd = workspace.path().display().to_string();
    let models = registry_models(&app);
    let (p1, m1, w1) = models[0].clone();
    let (p2, m2, w2) = models
        .iter()
        .find(|(_, _, w)| *w != w1)
        .map(|(p, m, w)| (p.clone(), m.clone(), *w))
        .expect("a second model with a different advertised window");

    app.session.messages.push(Message::new(
        "t016-tc007",
        Role::User,
        vec![MessagePart::Text {
            text: "h".repeat(400),
        }],
    ));

    // Step 1: note the capacity for the current model.
    app.session.selected_model = Some(format!("{p1}/{m1}"));
    app.show_context_panel = true;
    drain_snapshot_polling(&mut app).await;
    draw_effects(&mut app, 100, 40);
    let before = app.context_effective_snapshot();
    assert_eq!(before.context_window_tokens, Some(w1), "precondition");

    // Step 2: switch models (the state the model picker commits, followed by
    // FR-013's refresh after the change).
    app.session.selected_model = Some(format!("{p2}/{m2}"));
    app.schedule_context_snapshot_refresh();
    drain_snapshot_polling(&mut app).await;
    draw_effects(&mut app, 100, 40);
    let after = app.context_effective_snapshot();

    // Step 3: capacity reflects the new model; percentages recalculate.
    assert_eq!(after.context_window_tokens, Some(w2));
    assert_ne!(w1, w2);
    assert_eq!(
        before.total_tokens(),
        after.total_tokens(),
        "only the capacity changed, not the measured partitions"
    );
    let before_pct = before.total_percent().expect("window advertised");
    let after_pct = after.total_percent().expect("window advertised");
    assert!(
        (before_pct - after_pct).abs() > 1e-9,
        "percentages recalculate against the new window"
    );
}
