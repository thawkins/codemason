//! UI-01 (owner decision O-04): every way of issuing a slash command follows
//! one rule while a turn runs. `/quit`, `/exit`, `/cancel` and, since spec
//! `driftwatch` FR-022, `/drift off` run at once, and so does
//! `/workflow cancel` and `/workflow view`; every other command is
//! queued for the next turn boundary. `test_drift_command.rs` covers what
//! `/drift off` does mid-turn.

use codemason_app_core::app::{App, slash_runs_mid_turn};

#[path = "support/mod.rs"]
mod support;

/// An app whose focused session is executing a turn.
fn app_mid_turn() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some("test-session".to_string());
    app.session.is_processing = true;
    app
}

#[test]
fn test_slash_runs_mid_turn_names_only_the_commands_that_cannot_wait() {
    for line in [
        "/quit",
        "/exit",
        "/cancel",
        "/cancel abc",
        "  /quit",
        "cancel",
        "/drift off",
        "/drift   OFF ",
        "drift off",
        "/workflow cancel",
        "/workflow  CANCEL 1a2b",
        "/workflow view",
        "/workflow  VIEW 1a2b",
    ] {
        assert!(slash_runs_mid_turn(line), "{line} must run mid-turn");
    }
    for line in [
        "/help",
        "/model",
        "/queue next",
        "/quitter",
        "",
        "/drift",
        "/drift on",
        "/drift label ok",
        "/drift label off",
        "/drift offline",
        "/drifter off",
        "/codeindex off",
        "off",
        "/workflow",
        "/workflow run cancel",
        "/workflow approve 1a2b",
        "/workflow resume 1a2b",
        "/workflow cancelled",
        "/workflow viewer",
        "/workflow run view",
    ] {
        assert!(!slash_runs_mid_turn(line), "{line} must queue mid-turn");
    }
}

#[tokio::test]
async fn test_run_or_queue_slash_command_queues_an_ordinary_command_mid_turn() {
    let mut app = app_mid_turn();
    let rejected = app.run_or_queue_slash_command("/help".to_string()).await;
    assert!(rejected.is_none());
    assert_eq!(app.session.input_queue.len(), 1);
    assert_eq!(
        app.session.input_queue.front().map(|e| e.text.as_str()),
        Some("/help")
    );
}

#[tokio::test]
async fn test_run_or_queue_slash_command_runs_quit_at_once_mid_turn() {
    let mut app = app_mid_turn();
    assert!(app.is_running);
    let rejected = app.run_or_queue_slash_command("/quit".to_string()).await;
    assert!(rejected.is_none());
    assert!(
        app.session.input_queue.is_empty(),
        "/quit must not be queued"
    );
    assert!(
        app.quit_confirm_open,
        "/quit must ask during the turn, not queue behind it"
    );
    assert!(app.is_running, "nothing stops while the dialog asks");
}

#[tokio::test]
async fn test_run_or_queue_slash_command_runs_cancel_at_once_mid_turn() {
    let mut app = app_mid_turn();
    let _ = app.run_or_queue_slash_command("/cancel".to_string()).await;
    assert!(
        app.session.input_queue.is_empty(),
        "/cancel must not be queued"
    );
}
