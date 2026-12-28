//! Tests for the UI operation surface (`codemason_app_core::app::UiCommand`):
//! a menu, ribbon or status chip click runs the backend directly, so it takes
//! effect at once instead of being queued behind a running turn the way a
//! typed `/command` is.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::UiCommand;
use codemason_app_core::input_event::{Key, KeyInput, Modifiers};
use codemason_app_core::status_text;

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
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_ui_command_new_session_asks_for_the_name_then_starts_one() {
    // The permitted roots depend on process-global state (see
    // `support::allow_session_root`).
    let _env = crate::global_env_lock();
    let mut app = support::make_app();
    // The focused project's checkout is the repository the crate lives in,
    // one level above this crate's directory, so it needs permitting.
    let root = app.focused_project_for_test().expect("project").worktree;
    support::allow_session_root(&app, &root);
    let before = app.session.session_id.clone();

    app.run_ui_command(UiCommand::NewSession).await;

    // New session asks for its name first, with a proposal already in the
    // field, instead of typing `/session new` into the prompt.
    let dialog = app.sidebar.new_session.clone().expect("the dialog is open");
    assert!(
        dialog.session_name().is_some(),
        "the name field starts with a proposed name"
    );
    assert_eq!(app.session.input, "", "the prompt is untouched");

    app.handle_key(KeyInput {
        key: Key::Enter,
        mods: Modifiers::NONE,
    })
    .await;

    assert!(
        app.session.session_id.is_some(),
        "a session is open after Enter; status {:?} error {:?}",
        app.status,
        app.sidebar
            .new_session
            .as_ref()
            .and_then(|d| d.error.clone())
    );
    assert_ne!(
        app.session.session_id, before,
        "New session focuses a fresh session"
    );
    assert!(app.sidebar.new_session.is_none(), "the dialog closed");
}

#[tokio::test]
async fn test_ui_command_new_session_is_cancelled_with_esc() {
    let mut app = support::make_app();
    let before = app.session.session_id.clone();

    app.run_ui_command(UiCommand::NewSession).await;
    app.handle_key(KeyInput {
        key: Key::Esc,
        mods: Modifiers::NONE,
    })
    .await;

    assert!(app.sidebar.new_session.is_none(), "the dialog closed");
    assert_eq!(
        app.session.session_id, before,
        "nothing was created after Esc"
    );
}

#[tokio::test]
async fn test_ui_command_autopilot_off_stops_the_run() {
    let mut app = support::make_app();
    app.session.autopilot_enabled = true;

    app.run_ui_command(UiCommand::Autopilot(false)).await;

    assert!(!app.session.autopilot_enabled, "autopilot was turned off");
}

/// The status bar's Auto-fix chip is an assist chip, so its press has to reach
/// the pane that carries the same facts in full.
#[tokio::test]
async fn test_ui_command_autofix_panel_shows_the_pane() {
    let mut app = support::make_app();
    app.set_autofix_panel_shown(false);

    app.run_ui_command(UiCommand::AutofixPanel).await;

    assert!(
        app.show_autofix_panel,
        "the chip's press brings the Auto-fix pane to the front"
    );
}

/// An operation that leaves the status line alone must also leave its expiry
/// state alone. `UiCommand::Template` only asks the frontend to open a dialog,
/// so it is the one arm that changes no status: arming a timer for the status
/// it found would let `poll_status_expiry` overwrite an untimed hint with
/// "ready" a couple of seconds later.
#[tokio::test]
async fn test_ui_command_that_leaves_the_status_alone_does_not_arm_the_timer() {
    const HINT: &str = "Press Ctrl+C first, then Ctrl+D to quit";

    let mut app = support::make_app();
    app.status = HINT.to_string();
    assert!(
        app.status_set_at.is_none(),
        "the hint starts untimed, which is the case under test"
    );

    app.run_ui_command(UiCommand::Template).await;

    assert_eq!(app.status, HINT, "the operation leaves the status alone");
    assert!(
        app.status_set_at.is_none(),
        "an operation that leaves the status alone must not start an expiry timer"
    );
    app.poll_status_expiry();
    assert_eq!(app.status, HINT);
}

/// A UI operation that does set a status still arms the timer, exactly as its
/// typed `/command` does, so the fix above does not stop the "ready" transition.
#[tokio::test]
async fn test_ui_command_that_sets_a_status_still_arms_the_timer() {
    let mut app = support::make_app();
    app.status = "ready".to_string();
    assert!(app.status_set_at.is_none());

    app.run_ui_command(UiCommand::CopyTranscript).await;

    assert_eq!(app.status, status_text::CLIP_NOTHING);
    assert!(
        app.status_set_at.is_some(),
        "an operation that set the status must still arm its expiry"
    );
}
