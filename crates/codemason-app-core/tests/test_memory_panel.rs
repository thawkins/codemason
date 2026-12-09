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
use codemason_storage::storage::MemoryIdentity;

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

// =============================================================================
// The Memory pane's editor: `App::save_memory_content`
// =============================================================================

/// Store one `fact` memory for the app's project and return its id.
fn seed_memory(app: &App, content: &str) -> i64 {
    let project = app.cwd_path.to_string_lossy().to_string();
    let project_id = app.storage.memory_scope(&app.cwd_path).project_id;
    app.storage
        .create_memory(content, "fact", "test", 0.9, &project, &project_id, "", &[])
        .expect("seed memory")
}

/// The memory `id` as the Memory pane reads it when it opens the editor.
fn identity(app: &App, id: i64) -> MemoryIdentity {
    let row = app
        .storage
        .get_memory(id)
        .expect("read the memory")
        .expect("the memory is still there");
    MemoryIdentity::of(&row)
}

#[tokio::test]
async fn test_save_memory_content_rewrites_the_memory_and_refreshes_the_panel() {
    // The editor's write is the storage layer's, so what the agent recalls
    // next is the edited text; the panel re-reads its rows rather than showing
    // the memory it had cached.
    let mut app = make_app();
    let id = seed_memory(&app, "uses nextest for tests");
    app.refresh_memory_cache();
    assert_eq!(app.memory_row_count, 1);
    let opened = identity(&app, id);

    app.save_memory_content(
        &opened,
        "uses nextest for every crate\nand never `cargo test`",
    )
    .expect("the edit is stored");

    let stored = app
        .storage
        .get_memory(id)
        .expect("read the memory")
        .expect("the memory is still there");
    assert_eq!(
        stored.content, "uses nextest for every crate\nand never `cargo test`",
        "the edit is stored as typed, its line break included"
    );
    assert!(app.memory_cache_dirty, "the panel re-reads its rows");
    app.refresh_memory_cache();
    assert_eq!(
        app.memory_cache_entries[0].content, "uses nextest for every crate\nand never `cargo test`",
        "the panel shows the edited memory"
    );
    assert!(
        app.status.contains("updated"),
        "the status line names the write: {}",
        app.status
    );
}

#[tokio::test]
async fn test_save_memory_content_refuses_a_blank_memory() {
    // The content is what the agent recalls, so an empty one is refused here
    // rather than stored: the caller shows the reason and keeps the memory.
    let mut app = make_app();
    let id = seed_memory(&app, "uses nextest for tests");
    let opened = identity(&app, id);
    app.memory_cache_dirty = false;

    let error = app
        .save_memory_content(&opened, "  \n\t ")
        .expect_err("a blank memory is refused");

    assert!(
        error.contains("content"),
        "the refusal says what is wrong: {error}"
    );
    let stored = app
        .storage
        .get_memory(id)
        .expect("read the memory")
        .expect("the memory is still there");
    assert_eq!(
        stored.content, "uses nextest for tests",
        "a refused write leaves the memory alone"
    );
    assert!(
        !app.memory_cache_dirty,
        "a refused write does not make the panel re-read"
    );
}

#[tokio::test]
async fn test_save_memory_content_reports_a_memory_that_is_gone() {
    // A memory forgotten elsewhere (a tool call, another turn) while the
    // editor is open: the save reports it rather than claiming the write.
    let mut app = make_app();
    let id = seed_memory(&app, "uses nextest for tests");
    let opened = identity(&app, id);
    app.storage.delete_memory(id).expect("forget the memory");

    let error = app
        .save_memory_content(&opened, "uses nextest for every crate")
        .expect_err("a missing memory cannot be written");

    assert!(
        error.contains(&format!("#{id}")),
        "the refusal names the memory: {error}"
    );
}

#[tokio::test]
async fn test_save_memory_content_does_not_write_a_reused_id() {
    // `memories.id` is a plain INTEGER PRIMARY KEY, so a memory created after the
    // highest-id one is deleted takes that id - here in a different project. The
    // editor holds the row it opened, not only the number, so the edit must
    // report that its memory is gone rather than write the replacement.
    let mut app = make_app();
    let id = seed_memory(&app, "uses nextest for tests");
    let opened = identity(&app, id);
    app.storage.delete_memory(id).expect("forget the memory");
    let replacement = app
        .storage
        .create_memory(
            "another project's memory",
            "fact",
            "test",
            0.9,
            "/elsewhere",
            "another-project",
            "",
            &[],
        )
        .expect("seed the replacement");
    assert_eq!(
        replacement, id,
        "SQLite hands the deleted row's id to the next insert"
    );
    app.memory_cache_dirty = false;

    let error = app
        .save_memory_content(&opened, "uses nextest for every crate")
        .expect_err("a reused id is not the memory the editor read");

    assert!(
        error.contains(&format!("#{id}")),
        "the refusal names the memory: {error}"
    );
    assert_eq!(
        app.storage
            .get_memory(replacement)
            .expect("read the replacement")
            .expect("the replacement is still there")
            .content,
        "another project's memory",
        "the edit did not reach the memory that inherited the id"
    );
    assert!(
        !app.memory_cache_dirty,
        "a refused write does not make the panel re-read"
    );
}
