//! Locking tests for the 2026-11-29 audit pass on the input surface
//! (AUD-C-1, AUD-C-2, AUD-C-4).
//!
//! - Draining the input queue at a turn boundary keeps the draft the user is
//!   typing, and does not record the drained entry in history a second time.
//! - Wrapping past either end of the `@` file menu keeps the highlighted row
//!   inside the visible window.
//! - Picking an agent from the `/agent` picker logs the switch like the other
//!   switch paths (AUD-C-3).
//! - On Windows, a path under the working directory is shown relative to it.

use crate::term_events::{KeyCode, KeyEvent, KeyModifiers};

use codemason_app_core::app::{App, FileMenuEntry, FileMenuState};

#[path = "support/mod.rs"]
mod support;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// Build an app with an active session so dispatch can run.
fn app_with_session() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some("test-session".to_string());
    app
}

/// Type `text` and press Enter.
async fn submit(app: &mut App, text: &str) {
    use crate::term_events::CrosstermAppExt;
    app.session.input = text.to_string();
    app.session.input_cursor = app.input_len_chars();
    app.handle_key_event(key(KeyCode::Enter)).await;
}

#[tokio::test]
async fn test_queue_drain_keeps_the_draft_and_records_history_once() {
    let mut app = app_with_session();
    app.session.is_processing = true;
    submit(&mut app, "/status").await;
    submit(&mut app, "/version").await;
    assert_eq!(app.input_queue_len(), 2);
    let history_before = app.input_history.clone();

    // The user keeps typing while the turn runs (FR-002).
    app.session.input = "fix the parser".to_string();
    app.session.input_cursor = 7;

    // The turn ends; both synchronous slash entries drain.
    app.session.is_processing = false;
    app.advance_input_queue().await;

    assert_eq!(app.input_queue_len(), 0, "both queued entries ran");
    assert_eq!(app.session.input, "fix the parser", "the draft survives");
    assert_eq!(app.session.input_cursor, 7, "the cursor survives");
    assert_eq!(
        app.input_history, history_before,
        "entries recorded when queued (FR-003) are not recorded again"
    );
}

/// A file menu of `n` entries with row `selected` highlighted.
fn file_menu(n: usize, selected: usize, scroll_offset: usize) -> FileMenuState {
    FileMenuState {
        matches: (0..n)
            .map(|i| FileMenuEntry {
                display: format!("src/file_{i}.rs"),
                path: std::path::PathBuf::from(format!("src/file_{i}.rs")),
                is_dir: false,
            })
            .collect(),
        selected,
        scroll_offset,
        query: "file".to_string(),
        current_dir: None,
    }
}

#[tokio::test]
async fn test_file_menu_wrap_keeps_the_selection_visible() {
    let mut app = app_with_session();
    app.session.input = "@file".to_string();
    app.session.input_cursor = app.session.input.chars().count();

    // Up from the first row wraps to the last: the window must follow it.
    app.file_menu = Some(file_menu(20, 0, 0));
    let _ = crate::term_events::handle_key(&mut app, key(KeyCode::Up)).await;
    let menu = app.file_menu.as_ref().expect("menu stays open");
    assert_eq!(menu.selected, 19);
    assert_eq!(menu.scroll_offset, 12, "rows 12..20 are drawn");

    // Down from the last row wraps to the first: back to the top.
    let _ = crate::term_events::handle_key(&mut app, key(KeyCode::Down)).await;
    let menu = app.file_menu.as_ref().expect("menu stays open");
    assert_eq!(menu.selected, 0);
    assert_eq!(menu.scroll_offset, 0, "row 0 is drawn");
}

#[tokio::test]
async fn test_agent_picker_logs_the_switch_like_slash_agent() {
    use codemason_app_core::app::ProviderSetupStep;
    let mut app = app_with_session();
    let target = app
        .cycleable_agents
        .iter()
        .position(|a| a.name != app.session.agent_name)
        .expect("a second cycleable agent");
    let name = app.cycleable_agents[target].name.clone();
    let status_before = app.status.clone();
    app.provider_setup = Some(ProviderSetupStep::SelectAgent {
        agents: vec![(name.clone(), String::new(), false)],
        selected: 0,
    });
    let _ = crate::term_events::handle_key(&mut app, key(KeyCode::Enter)).await;

    assert_eq!(app.session.agent_name, name);
    assert_eq!(app.status, status_before);
    assert!(
        app.log_entries
            .iter()
            .any(|e| e.message.starts_with(&format!("Switched to: {name}"))),
        "the picker logs the switch"
    );
}

#[cfg(windows)]
#[test]
fn test_make_relative_path_accepts_windows_separators() {
    use codemason_app_core::message_text::make_relative_path;
    assert_eq!(
        make_relative_path(r"C:\proj\src\a.rs", r"C:\proj"),
        r"src\a.rs"
    );
    assert_eq!(
        make_relative_path("C:/proj/src/a.rs", r"C:\proj"),
        "src/a.rs"
    );
    assert_eq!(
        make_relative_path(r"C:\proj2\a.rs", r"C:\proj"),
        r"C:\proj2\a.rs"
    );
}
