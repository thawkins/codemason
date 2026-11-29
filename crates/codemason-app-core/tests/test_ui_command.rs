//! Tests for the UI operation surface (`codemason_app_core::app::UiCommand`):
//! a menu, ribbon or status chip click runs the backend directly, so it takes
//! effect at once instead of being queued behind a running turn the way a
//! typed `/command` is.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::UiCommand;

#[tokio::test]
async fn test_ui_command_runs_while_a_turn_is_running() {
    // A turn is executing, so the input queue is closed to typed commands
    // (UI-01). A UI operation must still run: nothing arrives from the
    // keyboard, so there is nothing to queue.
    let mut app = support::make_app();
    app.session.is_processing = true;
    let before = app.input_queue_len();

    app.run_ui_command(UiCommand::CopyTranscript).await;

    assert_eq!(
        app.input_queue_len(),
        before,
        "a UI command is never queued"
    );
}

#[tokio::test]
async fn test_ui_command_copy_transcript_does_not_touch_the_prompt() {
    // A click is not a prompt submission, so the draft the user is typing
    // must survive it - which is what `/clip` reached through the parser
    // cleared.
    let mut app = support::make_app();
    app.session.input = "half-typed prompt".to_string();
    app.session.input_cursor = 4;

    app.run_ui_command(UiCommand::CopyTranscript).await;

    assert_eq!(app.session.input, "half-typed prompt");
    assert_eq!(app.session.input_cursor, 4);
}

#[tokio::test]
async fn test_ui_command_new_session_starts_one() {
    let mut app = support::make_app();
    let before = app.session.session_id.clone();

    app.run_ui_command(UiCommand::NewSession).await;

    assert!(
        app.session.session_id.is_some(),
        "a session is open after New session"
    );
    assert_ne!(
        app.session.session_id, before,
        "New session focuses a fresh session"
    );
}

#[tokio::test]
async fn test_ui_command_autopilot_off_stops_the_run() {
    let mut app = support::make_app();
    app.session.autopilot_enabled = true;

    app.run_ui_command(UiCommand::Autopilot(false)).await;

    assert!(!app.session.autopilot_enabled, "autopilot was turned off");
}
