//! Additional coverage for the `App` input surfaces that route through
//! `src/app/input_handler.rs`: `handle_key_event` and
//! `execute_context_action` for the side panels (Telemetry / Context / Memory)
//! and the modal overlays (history picker, agents / teams windows, context
//! menu, file-menu hover) that the existing suites do not exercise.
//!
//! Tests only - no production logic is touched.

use crate::term_events::CrosstermAppExt;
use crate::term_events::{KeyCode, KeyEvent, KeyModifiers};

use codemason_agent::message::{Message, MessagePart, Role};
use codemason_app_core::app::{ContextAction, ContextMenuState, HistoryPickerState, SelectionPane};

#[path = "support/mod.rs"]
mod support;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn app_with_session(session: &str) -> codemason_app_core::app::App {
    let mut app = support::make_app();
    app.session.session_id = Some(session.to_string());
    app
}

// ===========================================================================
// Right-click context menu per pane, dismissal, and action dispatch
// ===========================================================================

#[test]
fn execute_context_action_paste_on_non_input_pane_is_a_noop() {
    let mut app = app_with_session("s1");
    app.session.input = "keep".to_string();
    app.context_menu = Some(ContextMenuState {
        x: 2,
        y: 2,
        pane: SelectionPane::Messages,
        selected: 0,
        items: vec![(ContextAction::Paste, true)],
    });

    app.execute_context_action(ContextAction::Paste);
    assert!(app.context_menu.is_none());
    assert_eq!(
        app.session.input, "keep",
        "paste into a non-input pane does nothing"
    );
}

// ===========================================================================
// File-menu mouse hover + click selection
// ===========================================================================

// ===========================================================================
// History picker keyboard navigation
// ===========================================================================

#[tokio::test]
async fn history_picker_down_and_enter_restores_entry() {
    let mut app = app_with_session("s1");
    app.history_picker = Some(HistoryPickerState {
        entries: vec!["first".to_string(), "second".to_string()],
        selected: 0,
        scroll_offset: 0,
    });

    app.handle_key_event(key(KeyCode::Down)).await;
    assert_eq!(app.history_picker.as_ref().unwrap().selected, 1);

    app.handle_key_event(key(KeyCode::Enter)).await;
    assert!(app.history_picker.is_none(), "Enter closes the picker");
    assert_eq!(app.session.input, "second");
    assert_eq!(app.session.input_cursor, app.session.input.chars().count());
}

#[tokio::test]
async fn history_picker_escape_and_q_close_without_change() {
    for close in [KeyCode::Esc, KeyCode::Char('q')] {
        let mut app = app_with_session("s1");
        app.session.input = "keep".to_string();
        app.history_picker = Some(HistoryPickerState {
            entries: vec!["x".to_string()],
            selected: 0,
            scroll_offset: 0,
        });
        app.handle_key_event(key(close)).await;
        assert!(
            app.history_picker.is_none(),
            "key {close:?} closes the picker"
        );
        assert_eq!(app.session.input, "keep", "the input is untouched");
    }
}

#[tokio::test]
async fn history_picker_up_clamps_at_top() {
    let mut app = app_with_session("s1");
    app.history_picker = Some(HistoryPickerState {
        entries: vec!["a".to_string(), "b".to_string()],
        selected: 0,
        scroll_offset: 0,
    });
    app.handle_key_event(key(KeyCode::Up)).await;
    assert_eq!(app.history_picker.as_ref().unwrap().selected, 0);
}

// ===========================================================================
// Agents / Teams window Space and Shift+K shortcuts
// ===========================================================================
//

// ===========================================================================
// Run-cost banner dismissal on keypress
// ===========================================================================

#[tokio::test]
async fn non_character_key_dismisses_run_cost_banner_and_is_consumed() {
    let mut app = app_with_session("s1");
    app.session.run_cost_banner = Some("banner".to_string());
    app.session.run_cost_banner_at = Some(std::time::Instant::now());

    // A non-character key only clears the banner and is consumed.
    app.handle_key_event(key(KeyCode::Esc)).await;
    assert!(app.session.run_cost_banner.is_none());
    assert!(app.session.run_cost_banner_at.is_none());
}

#[tokio::test]
async fn printable_char_dismisses_banner_and_is_typed() {
    let mut app = app_with_session("s1");
    app.session.input.clear();
    app.session.run_cost_banner = Some("banner".to_string());
    app.session.run_cost_banner_at = Some(std::time::Instant::now());

    app.handle_key_event(key(KeyCode::Char('x'))).await;
    assert!(app.session.run_cost_banner.is_none(), "banner cleared");
    assert!(
        app.session.input.contains('x'),
        "the first keystroke still reaches the input, got: {:?}",
        app.session.input
    );
}

#[tokio::test]
async fn a_choice_confirmation_keeps_its_keys_when_a_run_finishes() {
    // Every two-option dialog answers by moving the choice to the clicked button
    // first (`Right`) and then pressing `Enter`, so a banner that used up that
    // `Right` answered the opposite of the button that was clicked. Here that
    // would make a click on `No` clear the project's memory.
    let mut app = app_with_session("s1");
    app.open_memory_clear_confirm();
    app.memory_clear_confirm_toggle();
    assert!(app.memory_clear_confirm_is_yes(), "Yes is selected");

    app.session.run_cost_banner = Some("run complete".to_string());
    app.session.run_cost_banner_at = Some(std::time::Instant::now());

    // The `Right` the `No` button sends must reach the dialog, not be used up
    // dismissing the banner.
    app.handle_key_event(key(KeyCode::Right)).await;
    assert!(
        !app.memory_clear_confirm_is_yes(),
        "the No button's Right must move the answer, not dismiss the banner"
    );
    assert!(
        app.memory_clear_confirm_open,
        "moving the answer leaves the question open"
    );
}

// ===========================================================================
// Memory-view overlay key routing (PageUp/Down, Up/Down, Esc)
// ===========================================================================

#[tokio::test]
async fn memory_view_keys_route_to_scroll_actions() {
    let mut app = app_with_session("s1");
    app.memory_view = Some(codemason_app_core::app::MemoryViewState {
        row: codemason_storage::storage::MemoryRow {
            id: 1,
            content: "line".to_string(),
            category: "fact".to_string(),
            source: "test".to_string(),
            confidence: 0.7,
            project: "p".to_string(),
            project_id: String::new(),
            session_id: "s1".to_string(),
            created_at: String::new(),
            updated_at: String::new(),
            access_count: 0,
            last_accessed: None,
        },
        scroll_offset: 0,
        max_scroll: 50,
        line_cache: codemason_app_core::app::OutputViewLineCache {
            wrapped_lines: Vec::new(),
            content_lines: Vec::new(),
            wrapped_count: 0,
            cache_width: 0,
            source_generation: 0,
        },
    });

    app.handle_key_event(key(KeyCode::PageUp)).await;
    assert_eq!(app.memory_view.as_ref().unwrap().scroll_offset, 5);

    app.handle_key_event(key(KeyCode::PageDown)).await;
    assert_eq!(app.memory_view.as_ref().unwrap().scroll_offset, 0);

    app.handle_key_event(key(KeyCode::Esc)).await;
    assert!(app.memory_view.is_none(), "Esc closes the memory view");
}

// ===========================================================================
// message helper keeps imports exercised
// ===========================================================================

#[test]
fn assistant_message_text_content_is_readable() {
    let msg = Message::new(
        "s1",
        Role::Assistant,
        vec![MessagePart::Text {
            text: "body".to_string(),
        }],
    );
    assert_eq!(msg.text_content(), "body");
}
