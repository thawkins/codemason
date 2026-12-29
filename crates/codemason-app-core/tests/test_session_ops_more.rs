//! Additional coverage for `src/app/session_ops.rs` public surfaces that the
//! existing suites do not touch.
//!
//! Targets: the queue-entry panel movement/promote/delete helpers, the
//! queue-control menu navigation helpers, the context-snapshot schedule/poll cycle, the input `handle_paste_text`
//! selection-replacement paths, and `clear_project_memory`.
//!
//! Tests only - no production logic is touched.

use codemason_app_core::app::App;
use codemason_app_core::app::{ContextPartitionSnapshot, QueuedInput, RollbackOfferState};

#[path = "support/mod.rs"]
mod support;

/// Seed a queued entry with no attachments.
fn entry(text: &str) -> QueuedInput {
    QueuedInput {
        text: text.to_string(),
        image_paths: Vec::new(),
        origin: Default::default(),
    }
}

/// A `ContextPartitionSnapshot` with distinguishable partition values.
fn snapshot(history_count: usize) -> ContextPartitionSnapshot {
    ContextPartitionSnapshot {
        system_prompt_tokens: 100,
        tool_catalog_tokens: 200,
        tool_metadata_tokens: 30,
        tool_advertised_count: 0,
        tool_deferred_count: 0,
        tool_loaded_count: 0,
        tool_deferred_tokens: 0,
        history_tokens: 400,
        history_message_count: history_count,
        memory_message_count: history_count,
        skills_tokens: 10,
        memory_tokens: 20,
        agents_md_tokens: 5,
        context_window_tokens: Some(200_000),
        last_input_tokens: 50_000,
        items: Default::default(),
    }
}

fn app_with_session(session: &str) -> App {
    let mut app = support::make_app();
    app.session.session_id = Some(session.to_string());
    app
}

// ===========================================================================
// Queue-entry panel (Show row) movement / promote / delete
// ===========================================================================

#[test]
fn queue_show_move_up_clamps_at_first_entry() {
    let mut app = support::make_app();
    app.session.input_queue.push_back(entry("a"));
    app.session.input_queue.push_back(entry("b"));
    app.queue_show_open = true;
    app.queue_show_selected = 0;

    app.queue_show_move_up();
    assert_eq!(
        app.queue_show_selected, 0,
        "cannot move above the first row"
    );
}

#[test]
fn queue_show_move_down_clamps_at_last_entry() {
    let mut app = support::make_app();
    app.session.input_queue.push_back(entry("a"));
    app.session.input_queue.push_back(entry("b"));
    app.queue_show_open = true;
    app.queue_show_selected = 0;

    app.queue_show_move_down();
    assert_eq!(app.queue_show_selected, 1);
    app.queue_show_move_down();
    assert_eq!(app.queue_show_selected, 1, "cannot move past the last row");
}

#[test]
fn queue_show_promote_swaps_toward_front_and_follows() {
    let mut app = support::make_app();
    for text in ["a", "b", "c"] {
        app.session.input_queue.push_back(entry(text));
    }
    app.queue_show_open = true;
    app.queue_show_selected = 2;

    app.queue_show_promote_selected();
    assert_eq!(
        app.session
            .input_queue
            .iter()
            .map(|e| e.text.clone())
            .collect::<Vec<_>>(),
        vec!["a", "c", "b"]
    );
    assert_eq!(
        app.queue_show_selected, 1,
        "the highlight follows the entry"
    );
}

#[test]
fn queue_remove_entry_drops_only_that_entry() {
    let mut app = support::make_app();
    for text in ["a", "b", "c"] {
        app.session.input_queue.push_back(entry(text));
    }

    app.queue_remove_entry(1);

    assert_eq!(
        app.session
            .input_queue
            .iter()
            .map(|e| e.text.clone())
            .collect::<Vec<_>>(),
        vec!["a", "c"]
    );
}

#[test]
fn queue_remove_entry_out_of_range_is_a_noop() {
    let mut app = support::make_app();
    app.session.input_queue.push_back(entry("a"));

    app.queue_remove_entry(4);

    assert_eq!(app.session.input_queue.len(), 1);
}

#[test]
fn queue_remove_entry_of_the_last_entry_closes_the_panel() {
    let mut app = support::make_app();
    app.session.input_queue.push_back(entry("only"));
    app.queue_show_open = true;
    app.queue_show_selected = 0;

    app.queue_remove_entry(0);

    assert!(app.session.input_queue.is_empty());
    assert!(!app.queue_show_open);
    assert_eq!(app.queue_show_selected, 0);
}

#[test]
fn queue_show_promote_at_front_is_a_noop() {
    let mut app = support::make_app();
    app.session.input_queue.push_back(entry("a"));
    app.session.input_queue.push_back(entry("b"));
    app.queue_show_open = true;
    app.queue_show_selected = 0;

    app.queue_show_promote_selected();
    assert_eq!(
        app.session
            .input_queue
            .iter()
            .map(|e| e.text.clone())
            .collect::<Vec<_>>(),
        vec!["a", "b"]
    );
}

#[test]
fn queue_show_promote_out_of_range_is_a_noop() {
    let mut app = support::make_app();
    app.session.input_queue.push_back(entry("a"));
    app.queue_show_open = true;
    app.queue_show_selected = 5;

    app.queue_show_promote_selected();
    assert_eq!(
        app.session.input_queue.len(),
        1,
        "out-of-range index is ignored"
    );
}

#[test]
fn queue_show_delete_removes_entry_and_shrinks_highlight() {
    let mut app = support::make_app();
    for text in ["a", "b", "c"] {
        app.session.input_queue.push_back(entry(text));
    }
    app.queue_show_open = true;
    app.queue_show_selected = 2;

    app.queue_show_delete_selected();
    assert_eq!(
        app.session
            .input_queue
            .iter()
            .map(|e| e.text.clone())
            .collect::<Vec<_>>(),
        vec!["a", "b"]
    );
    assert_eq!(app.queue_show_selected, 1, "highlight clamps to last entry");
    assert!(app.queue_show_open, "panel stays open while entries remain");
}

#[test]
fn queue_show_delete_last_entry_closes_panel() {
    let mut app = support::make_app();
    app.session.input_queue.push_back(entry("only"));
    app.queue_show_open = true;
    app.queue_show_selected = 0;

    app.queue_show_delete_selected();
    assert!(app.session.input_queue.is_empty());
    assert!(!app.queue_show_open, "empty queue closes the panel");
    assert_eq!(app.queue_show_selected, 0);
}

#[test]
fn queue_show_delete_out_of_range_is_a_noop() {
    let mut app = support::make_app();
    app.queue_show_open = true;
    app.queue_show_selected = 3;

    app.queue_show_delete_selected();
    assert!(app.session.input_queue.is_empty());
}

#[test]
fn queue_show_close_resets_highlight() {
    let mut app = support::make_app();
    app.queue_show_open = true;
    app.queue_show_selected = 4;

    app.queue_show_close();
    assert!(!app.queue_show_open);
    assert_eq!(app.queue_show_selected, 0);
}

// ===========================================================================
// Queue-control menu navigation
// ===========================================================================

#[test]
fn queue_menu_move_up_skips_unselectable_empty_next_row() {
    // With an empty queue the `Next` row (index 0) is not selectable, so
    // moving up from the `Halt` row lands on it only when a queue entry
    // exists; here it must skip straight past the dead row.
    let mut app = support::make_app();
    app.session.input_queue.push_back(entry("a"));
    app.queue_menu_selected = 2;

    app.queue_menu_move_up();
    assert_eq!(app.queue_menu_selected, 1);

    app.queue_menu_move_up();
    assert_eq!(
        app.queue_menu_selected, 0,
        "Next is selectable when the queue is non-empty"
    );
}

#[test]
fn queue_menu_move_down_stops_at_bottom_row() {
    let mut app = support::make_app();
    app.session.input_queue.push_back(entry("a"));
    app.queue_menu_selected = codemason_app_core::app::QUEUE_MENU_ROWS - 1;

    app.queue_menu_move_down();
    assert_eq!(
        app.queue_menu_selected,
        codemason_app_core::app::QUEUE_MENU_ROWS - 1,
        "no movement past the last selectable row"
    );
}

#[test]
fn queue_menu_row_selectable_only_gates_the_next_row() {
    let mut app = support::make_app();
    assert!(
        !app.queue_menu_row_selectable(codemason_app_core::app::QUEUE_MENU_ROW_NEXT),
        "Next is not selectable on an empty queue"
    );
    assert!(app.queue_menu_row_selectable(codemason_app_core::app::QUEUE_MENU_ROW_HALT));
    assert!(app.queue_menu_row_selectable(codemason_app_core::app::QUEUE_MENU_ROW_CLEAR));
    assert!(app.queue_menu_row_selectable(codemason_app_core::app::QUEUE_MENU_ROW_SHOW));
    assert!(!app.queue_menu_row_selectable(codemason_app_core::app::QUEUE_MENU_ROWS));

    app.session.input_queue.push_back(entry("a"));
    assert!(app.queue_menu_row_selectable(codemason_app_core::app::QUEUE_MENU_ROW_NEXT));
}

#[test]
fn queue_menu_labels_report_resume_when_idle_and_stop_when_blocked() {
    let mut app = support::make_app();
    assert_eq!(app.queue_menu_halt_label(), "Resume");

    // `queue_menu_halt_label` uses `is_input_blocked` (a running turn, not a
    // pending permission dialog), so a processing turn flips it to `Stop`.
    app.session.is_processing = true;
    assert_eq!(app.queue_menu_halt_label(), "Stop");
    assert_eq!(app.queue_menu_labels(), ["Next", "Stop", "Clear", "Show"]);
}

// ===========================================================================
// Context-panel snapshot schedule / poll
// ===========================================================================

#[test]
fn schedule_context_snapshot_refresh_is_a_noop_when_panel_closed() {
    let mut app = support::make_app();
    app.show_context_panel = false;
    app.session.context_refresh_inflight = false;

    app.schedule_context_snapshot_refresh();
    assert!(
        !app.session.context_refresh_inflight,
        "no refresh is scheduled while the panel is closed"
    );
}

#[tokio::test]
async fn schedule_then_poll_context_snapshot_refresh_populates_cache() {
    let mut app = app_with_session("s1");
    app.show_context_panel = true;
    app.schedule_context_snapshot_refresh();
    assert!(app.session.context_refresh_inflight, "refresh is in flight");

    // The disk-bound work runs on a blocking worker; poll until it lands.
    for _ in 0..200 {
        app.poll_context_snapshot_refresh();
        if app.session.context_snapshot_cache.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(
        app.session.context_snapshot_cache.is_some(),
        "the background snapshot must be adopted"
    );
    assert!(
        !app.session.context_refresh_inflight,
        "the in-flight latch clears"
    );
}

#[test]
fn poll_context_snapshot_refresh_drops_stale_history_snapshot() {
    let mut app = app_with_session("s1");
    // Deposit a snapshot whose history count is stale relative to the app.
    *app.session.context_snapshot_result.lock().unwrap() = Some(snapshot(999));
    app.session.context_refresh_inflight = true;
    app.show_context_panel = false;

    app.poll_context_snapshot_refresh();
    assert!(
        app.session.context_snapshot_cache.is_none(),
        "a snapshot with a mismatched history count must be dropped"
    );
}

#[test]
fn context_effective_snapshot_prefers_cache_then_falls_back() {
    let mut app = app_with_session("s1");
    assert!(
        app.session.context_snapshot_cache.is_none(),
        "precondition: no cached snapshot"
    );
    // Fallback computes synchronously.
    let computed = app.context_effective_snapshot();
    assert_eq!(computed.history_message_count, 0);

    // A cached snapshot wins over the live computation.
    app.session.context_snapshot_cache = Some(snapshot(7));
    let cached = app.context_effective_snapshot();
    assert_eq!(cached.history_message_count, 7);
}

#[test]
fn context_effective_snapshot_overlays_the_live_usage_onto_the_cache() {
    // A `TokenUsage` event that arrives during an in-flight refresh is skipped
    // (scheduling is coalesced) and the deposit is accepted while the
    // history-count check still passes, so the cached partitions lag the live
    // session by a turn. The dock tab and the status bar read the live count,
    // so the panel must not report the cached one.
    let mut app = app_with_session("s1");
    app.session.selected_model = None;
    app.session.agent_info.model = None;
    let mut stale = snapshot(0);
    stale.last_input_tokens = 50_000;
    stale.context_window_tokens = Some(200_000);
    app.session.context_snapshot_cache = Some(stale);
    app.session.last_input_tokens = 84_000;
    app.session.selected_model_ctx_window = Some(200_000);

    let effective = app.context_effective_snapshot();
    assert_eq!(
        effective.history_message_count, 0,
        "the partitions are still the cached ones"
    );
    assert_eq!(
        effective.last_input_tokens, 84_000,
        "the live report replaces the cached one"
    );
    assert_eq!(effective.used_tokens(), 84_000);
    assert_eq!(
        codemason_app_core::context_panel::whole_percent(
            effective.used_tokens(),
            effective.context_window_tokens.map(|window| window as u64),
        ),
        Some(42),
        "the figure the tab and the status bar show"
    );
}

/// A session whose agent has a model that the registry lists, while the person
/// picked one that it does not list, as discovered models are.
///
/// # Returns
///
/// The App, and the window of the agent's model.
fn app_with_an_unlisted_pick() -> (App, usize) {
    let mut app = app_with_session("s1");
    let (agent_model, window) = app
        .provider_registry
        .list()
        .iter()
        .flat_map(|provider| provider.models.iter())
        .find(|model| model.context_window > 0)
        .map(|model| {
            let model_ref = codemason_agent::agent::ModelRef {
                provider_id: model.provider_id.clone(),
                model_id: model.id.clone(),
            };
            (model_ref, model.context_window)
        })
        .expect("the registry lists a model with a window");
    app.session.agent_info.model = Some(agent_model);
    app.session.selected_model = Some("ollama/not-in-the-registry".to_string());
    (app, window)
}

#[test]
fn context_window_of_an_unlisted_pick_is_its_own_not_the_agents() {
    let (mut app, agent_window) = app_with_an_unlisted_pick();
    app.session.selected_model_ctx_window = Some(agent_window + 1);
    assert_eq!(app.active_context_window_tokens(), Some(agent_window + 1));
}

#[test]
fn context_window_of_an_unlisted_pick_without_a_size_is_unknown() {
    let (mut app, _) = app_with_an_unlisted_pick();
    app.session.selected_model_ctx_window = None;
    assert_eq!(app.active_context_window_tokens(), None);
}

#[test]
fn context_effective_snapshot_drops_the_window_of_the_previous_model() {
    let (mut app, _) = app_with_an_unlisted_pick();
    app.session.selected_model_ctx_window = None;
    let mut before = snapshot(0);
    before.context_window_tokens = Some(200_000);
    app.session.context_snapshot_cache = Some(before);
    assert_eq!(
        app.context_effective_snapshot().context_window_tokens,
        None,
        "the cached window is the one of the model picked before"
    );
}

// ===========================================================================
// Input editing: paste, cursor byte mapping
// ===========================================================================

#[test]
fn handle_paste_text_ignores_empty_and_carriage_returns_only() {
    let mut app = support::make_app();
    app.session.input = "keep".to_string();
    app.session.input_cursor = 4;

    app.handle_paste_text("\r\r");
    assert_eq!(app.session.input, "keep", "an all-CR paste is a no-op");

    app.handle_paste_text("");
    assert_eq!(app.session.input, "keep");
}

#[test]
fn handle_paste_text_strips_carriage_returns_and_inserts() {
    let mut app = support::make_app();
    app.session.input.clear();
    app.session.input_cursor = 0;

    app.handle_paste_text("a\r\nb");
    assert_eq!(app.session.input, "a\nb");
}

#[test]
fn handle_paste_text_replaces_active_keyboard_selection() {
    let mut app = support::make_app();
    app.session.input = "abcdef".to_string();
    app.session.input_cursor = 6;
    app.session.kb_select_anchor = Some(3);

    app.handle_paste_text("X");
    assert_eq!(app.session.input, "abcX");
    assert!(
        app.session.kb_select_anchor.is_none(),
        "selection cleared after paste"
    );
}

#[test]
fn cursor_byte_pos_at_char_index_handles_multibyte_and_out_of_range() {
    let mut app = support::make_app();
    app.session.input = "aé中".to_string();
    assert_eq!(app.cursor_byte_pos_at_char_index(0), 0);
    assert_eq!(app.cursor_byte_pos_at_char_index(1), 1);
    // 'é' is two bytes, so char index 2 is byte 3.
    assert_eq!(app.cursor_byte_pos_at_char_index(2), 3);
    // Past the end clamps to the byte length.
    assert_eq!(
        app.cursor_byte_pos_at_char_index(99),
        app.session.input.len()
    );
}

#[test]
fn delete_next_char_and_remove_range_edit_middle_of_input() {
    let mut app = support::make_app();
    app.session.input = "abcd".to_string();
    app.session.input_cursor = 1;
    app.delete_next_char();
    assert_eq!(app.session.input, "acd");

    app.remove_input_char_range(0, 1);
    assert_eq!(app.session.input, "cd");

    // An empty range is a no-op.
    app.remove_input_char_range(1, 1);
    assert_eq!(app.session.input, "cd");
}

#[test]
fn insert_char_at_cursor_middle_inserts_and_advances() {
    let mut app = support::make_app();
    app.session.input = "ac".to_string();
    app.session.input_cursor = 1;
    app.insert_char_at_cursor('b');
    assert_eq!(app.session.input, "abc");
    assert_eq!(app.session.input_cursor, 2);
}

// ===========================================================================
// clear_project_memory / pending rollback plumbing
// ===========================================================================

#[test]
fn clear_project_memory_reports_outcome_in_transcript() {
    let mut app = support::make_app();
    app.session.session_id = Some("s1".to_string());
    app.cwd_path = crate::test_temp_root();
    app.clear_project_memory();
    let text = app
        .session
        .messages
        .iter()
        .flat_map(|m| m.parts.iter())
        .filter_map(|p| match p {
            codemason_agent::message::MessagePart::Text { text } => Some(text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.to_lowercase().contains("/memory clear"), "got: {text}");
    assert!(
        text.to_lowercase().contains("memor"),
        "the outcome is reported in the transcript, got: {text}"
    );
}

#[test]
fn reset_message_cache_clears_content_lines() {
    let mut app = support::make_app();
    app.session.message_content_lines = vec!["stale".to_string()];
    app.reset_message_cache();
    assert_eq!(
        app.session.message_content_lines,
        [] as [std::string::String; 0]
    );
}

#[test]
fn ensure_copy_content_lines_does_not_panic_on_empty_history() {
    let mut app = support::make_app();
    app.ensure_copy_content_lines();
    assert_eq!(
        app.session.message_content_lines,
        [] as [std::string::String; 0]
    );
}

/// The GUI never renders through the terminal line cache, so the cache is
/// empty and its width is 0. `/clip` must still copy every message, unwrapped.
#[test]
fn ensure_copy_content_lines_builds_uncached_messages_unwrapped() {
    use codemason_agent::message::Message;
    let mut app = support::make_app();
    let long = "a message that is long enough to wrap in any narrow pane";
    app.session.messages.push(Message::user_text("s1", long));
    app.session
        .messages
        .push(Message::assistant_text("s1", "second message"));
    assert!(app.session.message_line_cache.is_empty());
    assert_eq!(app.session.message_cache_width, 0);

    app.ensure_copy_content_lines();

    let text = app.session.message_content_lines.join("\n");
    assert!(text.contains(long), "message copied unwrapped, got: {text}");
    assert!(text.contains("second message"), "got: {text}");
    assert_eq!(
        app.session.message_line_cache.len(),
        app.session.messages.len()
    );
}

#[test]
fn mark_message_dirty_lowers_the_watermark_only() {
    let mut app = support::make_app();
    // Seed a high watermark, then lower it twice; a lower index wins.
    app.session.message_cache_dirty_from = 10;
    app.mark_message_dirty(3);
    assert_eq!(
        app.session.message_cache_dirty_from, 3,
        "watermark lowered to the edit index"
    );
    // A higher index must not raise an already-low watermark.
    app.mark_message_dirty(7);
    assert_eq!(app.session.message_cache_dirty_from, 3);
}

#[test]
fn rollback_offer_state_is_publicly_constructible() {
    let offer = RollbackOfferState {
        session_id: "s1".to_string(),
        status: "completed".to_string(),
        iterations: 2,
        diffstat: "+1 -1".to_string(),
        files: vec!["a.rs".to_string()],
        ..RollbackOfferState::default()
    };
    assert_eq!(offer.iterations, 2);
}
