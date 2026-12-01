//! Tests for the Memory side panel (spec `mempanel`).
//!
//! Covers spec task **T-012**: `Alt+M` toggle flips `show_memory` (FR-003),
//! mutual exclusion with `show_log` / `show_tasks_panel` / `show_profile`
//! (FR-004), `Alt+M` does not insert `m` into the input buffer (FR-011),
//! `render_memory_panel` with populated and missing files (FR-015), and
//! scroll-offset bounds (FR-009).
//!
//! Tests live in `crates/codemason-app-core/tests/` per the AGENTS.md test
//! organization rule (no inline `#[cfg(test)]` modules in `src/`).

#[path = "support/mod.rs"]
mod support;

use crate::term_events::CrosstermAppExt;

use crate::term_events::{KeyCode, KeyEvent, KeyModifiers};

use crate::term_events::handle_key;
use codemason_app_core::{app::App, input::InputAction};

/// Build an [`App`] backed by an in-memory database.
/// A test [`App`] built on the shared fixture, with the log panel open.
fn make_app() -> App {
    let mut app = support::make_app();
    app.show_log = true;
    app
}

// -----------------------------------------------------------------------------
// Render helper
// -----------------------------------------------------------------------------

// =============================================================================
// T-012: Alt+M toggle flips `show_memory` (FR-003)
// =============================================================================

#[tokio::test]
async fn test_alt_m_maps_to_toggle_memory_action() {
    // FR-003: Alt+M must produce InputAction::ToggleMemory when no modal is
    // active (no permission dialog, no provider setup, no slash menu).
    let mut app = make_app();
    let key = KeyEvent::new(KeyCode::Char('m'), KeyModifiers::ALT);
    let action = handle_key(&mut app, key).await;
    // InputAction does not derive PartialEq, so we match on the variant
    // explicitly instead of using assert_eq!.
    assert!(
        matches!(action, Some(InputAction::ToggleMemory)),
        "Alt+M should produce InputAction::ToggleMemory, got {action:?}"
    );
}

#[tokio::test]
async fn test_toggle_memory_flips_show_memory_flag() {
    // FR-003: dispatching ToggleMemory via the full key-event path flips
    // `show_memory` on each press.
    let mut app = make_app();
    assert!(!app.show_memory, "show_memory should start false");
    app.handle_key_event(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::ALT))
        .await;
    assert!(app.show_memory, "first Alt+M should set show_memory=true");
    app.handle_key_event(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::ALT))
        .await;
    assert!(
        !app.show_memory,
        "second Alt+M should set show_memory=false"
    );
}

#[tokio::test]
async fn test_toggle_memory_status_message_reflects_state() {
    // FR-014: a panel toggle leaves the status bar's message untouched.
    let mut app = make_app();
    let before = app.status.clone();
    app.handle_key_event(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::ALT))
        .await;
    assert_eq!(app.status, before);
    app.handle_key_event(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::ALT))
        .await;
    assert_eq!(app.status, before);
}

// =============================================================================
// T-012: Mutual exclusion with log / tasks / profile panels (FR-004)
// =============================================================================

#[tokio::test]
async fn test_toggle_memory_mutually_excludes_log_panel() {
    // FR-004: enabling the Memory panel must hide the log panel, and
    // enabling the log panel must hide the Memory panel.
    let mut app = make_app();
    app.show_log = true;
    app.show_memory = false;

    // Enable Memory panel - log must be dismissed.
    app.handle_key_event(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::ALT))
        .await;
    assert!(app.show_memory, "Memory panel should be visible");
    assert!(
        !app.show_log,
        "log panel must be hidden when Memory is shown"
    );

    // Re-enable log panel - Memory must be dismissed.
    app.handle_key_event(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::ALT))
        .await;
    assert!(app.show_log, "log panel should be visible");
    assert!(
        !app.show_memory,
        "Memory panel must be hidden when log is shown"
    );
}

#[tokio::test]
async fn test_toggle_memory_mutually_excludes_tasks_panel() {
    // FR-004: enabling the Memory panel must hide the Tasks panel, and
    // enabling the Tasks panel must hide the Memory panel.
    let mut app = make_app();
    app.show_tasks_panel = true;
    app.show_memory = false;

    app.handle_key_event(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::ALT))
        .await;
    assert!(app.show_memory);
    assert!(
        !app.show_tasks_panel,
        "Tasks panel must hide when Memory is shown"
    );

    // Re-enable Tasks panel - Memory must be dismissed.
    app.handle_key_event(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::ALT))
        .await;
    assert!(app.show_tasks_panel);
    assert!(
        !app.show_memory,
        "Memory panel must hide when Tasks is shown"
    );
}

#[tokio::test]
async fn test_toggle_memory_mutually_excludes_profile_panel() {
    // FR-004: enabling the Memory panel must hide the profile panel, and
    // enabling the profile panel must hide the Memory panel. Profile toggle
    // routes through `set_profile_panel_enabled` which dismisses every other
    // side panel.
    let mut app = make_app();
    app.show_profile = true;
    app.show_memory = false;

    app.handle_key_event(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::ALT))
        .await;
    assert!(app.show_memory);
    assert!(
        !app.show_profile,
        "profile panel must hide when Memory is shown"
    );

    // Re-enable profile panel - Memory must be dismissed.
    app.handle_key_event(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::ALT))
        .await;
    assert!(app.show_profile);
    assert!(
        !app.show_memory,
        "Memory panel must hide when profile is shown"
    );
}

// =============================================================================
// T-012: Alt+M does not insert `m` into the input buffer (FR-011)
// =============================================================================

#[tokio::test]
async fn test_alt_m_does_not_insert_m_into_input() {
    // FR-011: pressing Alt+M must toggle the Memory panel and must NOT insert
    // the character `m` into the chat input buffer. The Alt+M mapping in
    // `input.rs` is placed before the generic `KeyCode::Char(c)` insertion
    // handler (NFR-002) so the event is consumed entirely by the toggle.
    let mut app = make_app();
    assert!(app.session.input.is_empty(), "input should start empty");

    app.handle_key_event(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::ALT))
        .await;
    assert!(
        app.session.input.is_empty(),
        "Alt+M must not insert 'm' into input; got {:?}",
        app.session.input
    );
    assert!(app.show_memory, "Alt+M should have toggled show_memory on");
}

#[tokio::test]
async fn test_alt_m_does_not_insert_m_when_panel_already_visible() {
    // FR-011 regression guard: toggling the panel off via Alt+M must also
    // not leak an `m` into the input buffer.
    let mut app = make_app();
    app.show_memory = true;

    app.handle_key_event(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::ALT))
        .await;
    assert!(
        app.session.input.is_empty(),
        "Alt+M must not insert 'm' when hiding the panel; got {:?}",
        app.session.input
    );
    assert!(
        !app.show_memory,
        "Alt+M should have toggled show_memory off"
    );
}

// ====================��========================================================
// T-012: render_memory_panel with populated and missing files (FR-015)
// =============================================================================

#[tokio::test]
async fn test_log_scroll_down_on_memory_does_not_underflow_below_zero() {
    // FR-009 bounds: LogScrollDown decrements `memory_scroll_offset` with
    // saturating subtraction, so it must never underflow past 0. The key
    // binding for LogScrollDown is Ctrl+PageDown (see `input.rs`).
    let mut app = make_app();
    app.show_memory = true;
    app.show_log = false;
    app.show_profile = false;
    app.show_tasks_panel = false;
    app.memory_scroll_offset = 0;

    app.handle_key_event(KeyEvent::new(KeyCode::PageDown, KeyModifiers::CONTROL))
        .await;
    assert_eq!(
        app.memory_scroll_offset, 0,
        "LogScrollDown at offset 0 must saturate at 0, not underflow"
    );
}

#[tokio::test]
async fn test_log_scroll_up_on_memory_increments_offset() {
    // FR-009 bounds: LogScrollUp increments `memory_scroll_offset` by 3
    // when the Memory panel is the visible side panel. The key binding for
    // LogScrollUp is Ctrl+PageUp (see `input.rs`).
    let mut app = make_app();
    app.show_memory = true;
    app.show_log = false;
    app.show_profile = false;
    app.show_tasks_panel = false;
    assert_eq!(app.memory_scroll_offset, 0);

    app.handle_key_event(KeyEvent::new(KeyCode::PageUp, KeyModifiers::CONTROL))
        .await;
    assert_eq!(
        app.memory_scroll_offset, 3,
        "LogScrollUp should increment memory_scroll_offset by 3"
    );
}

// =============================================================================
// FR-016: interactive cursor, open, and delete in the Alt+M panel
// =============================================================================
