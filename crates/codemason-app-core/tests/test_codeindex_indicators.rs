//! Tests for the codeindex busy indicators on the status bar (line 2,
//! top-right) and the background codeindex task result poller.
//!
//! Covers:
//! - `BUSY:cdx-idx` renders when `code_index_busy` is latched (FTS indexing in
//!   progress).
//! - `BUSY:cdx-graph` renders when `code_index_graph_busy` is latched
//!   (semantic graph being built) and does NOT render when idle.
//! - Both indicators appear on the second status-bar line.
//! - `poll_codeindex_bg_result` drains the off-thread completion payload,
//!   clears the spawned latches, and sets the carried status text.
//! - The graph-busy latch self-clears when no index is attached.

#[path = "support/mod.rs"]
mod support;

use std::sync::Arc;

use codemason_app_core::app::App;
use codemason_app_core::status_text;
use codemason_codeindex::CodeIndex;
use codemason_codeindex::types::CodeIndexConfig;

/// Open an in-memory CodeIndex and attach it to the app, mirroring how the
/// real app attaches the index after `/codeindex on`.
fn attach_in_memory_index(app: &mut App) -> Arc<CodeIndex> {
    let dir = crate::test_temp_dir().expect("temp dir");
    let config = CodeIndexConfig {
        enabled: true,
        project_root: dir.path().to_path_buf(),
        index_dir: dir.path().join(".codemason/codeindex"),
        scan_config: codemason_codeindex::types::ScanConfig::default(),
    };
    let idx = Arc::new(CodeIndex::open_in_memory(&config).expect("in-memory code index"));
    app.code_index = Some(idx.clone());
    idx
}

/// Age out the refresh throttle so the refresh body actually runs.
fn age_refresh_throttle(app: &mut App) {
    app.code_index_stats_last_refresh = std::time::Instant::now()
        .checked_sub(std::time::Duration::from_secs(10))
        .unwrap_or(std::time::Instant::now());
}

/// Build an App mirroring the make_app() pattern used by the other TUI tests.
/// A test [`App`] built on the shared fixture, with the log panel open.
fn make_app() -> App {
    let mut app = support::make_app();
    app.show_log = true;
    app
}

#[test]
fn test_poll_codeindex_bg_result_noop_when_empty() {
    let mut app = make_app();
    app.status = "ready".to_string();
    app.poll_codeindex_bg_result();
    assert_eq!(
        app.status,
        status_text::READY,
        "idle poll must not touch the status"
    );
}

#[test]
fn test_graph_busy_latch_clears_when_no_index_attached() {
    let mut app = make_app();
    app.code_index_graph_busy = true;
    // Age out the refresh throttle so the refresh body actually runs.
    app.code_index_stats_last_refresh = std::time::Instant::now()
        .checked_sub(std::time::Duration::from_secs(10))
        .unwrap_or(std::time::Instant::now());

    // No real CodeIndex handle is attached, so refresh takes the `else`
    // branch, which must clear the graph-busy latch too.
    app.refresh_code_index_stats_for_test();
    assert!(
        !app.code_index_graph_busy,
        "graph-busy latch must clear when no code index is attached"
    );
}

#[test]
fn test_graph_build_holding_store_lock_does_not_latch_idx_indicator() {
    let mut app = make_app();
    let idx = attach_in_memory_index(&mut app);
    age_refresh_throttle(&mut app);

    // Simulate the graph phase of a reindex (or a standalone graph build):
    // the graph build holds the store mutex for its entire duration, so
    // try_status() returns None while graph_busy is set.
    let store_guard = idx.try_lock_store_for_test().expect("store lock");
    idx.set_graph_busy_for_test(true);

    app.refresh_code_index_stats_for_test();

    drop(store_guard);
    assert!(
        app.code_index_graph_busy,
        "graph-busy latch must be set while the graph build runs"
    );
    assert!(
        !app.code_index_busy,
        "idx indicator must NOT latch while only the graph build holds the \
         store lock (false-positive made both indicators vanish together)"
    );
}

#[test]
fn test_idx_indicator_clears_when_graph_phase_starts() {
    let mut app = make_app();
    let idx = attach_in_memory_index(&mut app);
    age_refresh_throttle(&mut app);

    // End of the indexing phase: the idx latch is set (from a previous
    // poll), then the reindex counters complete and the graph phase begins.
    app.code_index_busy = true;
    idx.set_graph_progress_for_test(5, 5); // done == total -> reindex not active
    let store_guard = idx.try_lock_store_for_test().expect("store lock");
    idx.set_graph_busy_for_test(true);

    app.refresh_code_index_stats_for_test();

    drop(store_guard);
    assert!(
        !app.code_index_busy,
        "idx indicator must clear as soon as the graph phase starts, not when \
         the whole pipeline finishes"
    );
    assert!(
        app.code_index_graph_busy,
        "graph indicator must be latched during the graph phase"
    );
}

#[test]
fn test_graph_phase_end_clears_only_graph_indicator() {
    let mut app = make_app();
    let idx = attach_in_memory_index(&mut app);
    age_refresh_throttle(&mut app);

    // Graph phase running with a stale idx latch from before the fix.
    app.code_index_busy = true;
    app.code_index_graph_busy = true;
    let store_guard = idx.try_lock_store_for_test().expect("store lock");
    idx.set_graph_busy_for_test(true);
    app.refresh_code_index_stats_for_test();
    drop(store_guard);
    assert!(!app.code_index_busy);
    assert!(app.code_index_graph_busy);

    // Graph build completes: the lock frees and graph_busy clears. Only the
    // graph indicator must clear; the idx latch must stay off.
    idx.set_graph_busy_for_test(false);
    age_refresh_throttle(&mut app);
    app.refresh_code_index_stats_for_test();
    assert!(
        !app.code_index_graph_busy,
        "graph-busy latch must clear when the graph build finishes"
    );
    assert!(
        !app.code_index_busy,
        "idx indicator must stay clear after the graph phase ends"
    );
}

/// The transcript as the message window shows it: app-core's styled lines for
/// every message (what the GUI's Messages pane draws), joined as text.
fn transcript_lines(app: &App) -> String {
    codemason_app_core::message_lines::messages_to_lines(
        &app.session.messages,
        &app.tool_step_map,
        &app.sid_to_display_name,
        &app.cwd,
    )
    .iter()
    .map(codemason_app_core::styled::StyledLine::text)
    .collect::<Vec<_>>()
    .join("\n")
}

#[test]
fn test_poll_codeindex_bg_result_drains_completion() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.code_index_origin_session = app.session.session_id.clone();
    app.code_index_graph_spawned = true;
    app.status = "[wait] codeindex: building graph…".to_string();

    let payload = Ok((
        "\u{2705} Graph built: 42 edges (30 EXTRACTED, 12 INFERRED) in 100ms.".to_string(),
        status_text::codeindex_graph_built(42),
    ));
    {
        let mut guard = app.code_index_bg_result.lock().unwrap();
        *guard = Some(payload);
    }

    app.poll_codeindex_bg_result();

    assert_eq!(app.status, status_text::codeindex_graph_built(42));
    assert!(
        !app.code_index_graph_spawned,
        "spawned latch must clear once the result is drained"
    );
    // The message window shows the transcript lines app-core renders (the GUI
    // draws `message_lines::messages_to_lines` over the session's messages).
    let window = transcript_lines(&app);
    assert!(
        window.contains("Graph built: 42 edges"),
        "message window must show the completion message; got: {window}"
    );
}

#[test]
fn test_poll_codeindex_bg_result_reports_error() {
    let mut app = make_app();
    app.session.session_id = Some("test-session".to_string());
    app.code_index_origin_session = app.session.session_id.clone();
    app.code_index_reindex_spawned = true;
    {
        let mut guard = app.code_index_bg_result.lock().unwrap();
        *guard = Some(Err("Re-index failed: disk on fire".to_string()));
    }

    app.poll_codeindex_bg_result();

    assert!(!app.code_index_reindex_spawned);
    assert_eq!(
        app.status,
        status_text::CODEINDEX_TASK_FAILED,
        "status must surface the failure; got: {}",
        app.status
    );
    // The message window shows the transcript lines app-core renders (the GUI
    // draws `message_lines::messages_to_lines` over the session's messages).
    let window = transcript_lines(&app);
    assert!(
        window.contains("Re-index failed"),
        "message window must show the error; got: {window}"
    );
}
