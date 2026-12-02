//! The quit confirmation: `/quit`, `/exit`, `UiCommand::Quit`, Ctrl+D after
//! Ctrl+C and the GUI's close path all arm one dialog
//! ([`App::request_quit`]) instead of stopping the app, and only an explicit
//! `Quit` ends the run loop.
//!
//! The dialog names the sessions it would close ([`App::quit_confirmation_counts`])
//! and opens with `Cancel` selected, so a stray `Enter` quits nothing.

use crate::term_events::{CrosstermAppExt, KeyCode, KeyEvent, KeyModifiers};
use codemason_app_core::app::App;
use codemason_app_core::app::{QUIT_CONFIRM_CANCEL, QUIT_CONFIRM_QUIT, SessionView, UiCommand};

#[path = "support/mod.rs"]
mod support;

/// A key press with no modifiers.
fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// A Ctrl-chord key press.
fn ctrl(char: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(char), KeyModifiers::CONTROL)
}

/// An app with one focused session.
fn app_with_session() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some("test-session".to_string());
    app
}

/// Park a background session on `app` that is `running` or not.
fn park_background(app: &mut App, id: &str, running: bool) {
    let mut view = SessionView::new(
        app.session.agent_name.clone(),
        app.session.agent_info.clone(),
        0,
    );
    view.session_id = Some(id.to_string());
    view.is_processing = running;
    app.background.insert_front(view);
}

// ---------------------------------------------------------------------------
// Every entry point asks
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_slash_quit_arms_the_confirmation_instead_of_quitting() {
    let mut app = app_with_session();
    app.execute_slash_command("/quit").await;

    assert!(app.quit_confirm_open, "/quit must ask first");
    assert!(app.is_running, "nothing stops while the dialog asks");
}

#[tokio::test]
async fn test_slash_exit_arms_the_confirmation_instead_of_quitting() {
    let mut app = app_with_session();
    app.execute_slash_command("/exit").await;

    assert!(app.quit_confirm_open, "/exit must ask first");
    assert!(app.is_running, "nothing stops while the dialog asks");
}

#[tokio::test]
async fn test_ui_command_quit_arms_the_confirmation() {
    let mut app = app_with_session();
    app.run_ui_command(UiCommand::Quit).await;

    assert!(app.quit_confirm_open, "the File tab's Quit must ask first");
    assert!(app.is_running);
}

#[tokio::test]
async fn test_ctrl_c_then_ctrl_d_arms_the_confirmation() {
    let mut app = app_with_session();

    // Ctrl+C arms the guarded sequence, as before.
    app.handle_key_event(ctrl('c')).await;
    assert!(app.quit_armed, "Ctrl+C arms the quit sequence");
    assert!(app.is_running);

    // Ctrl+D on the armed sequence now asks rather than stopping the app.
    app.handle_key_event(ctrl('d')).await;
    assert!(app.quit_confirm_open, "Ctrl+D must ask first");
    assert!(app.is_running, "nothing stops while the dialog asks");
}

// ---------------------------------------------------------------------------
// Cancel keeps everything; Quit stops the app
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_cancel_is_selected_when_the_dialog_opens() {
    let mut app = app_with_session();
    app.request_quit();

    assert_eq!(
        app.quit_confirm_selected, QUIT_CONFIRM_CANCEL,
        "a stray Enter must not quit"
    );
    assert!(!app.quit_confirm_is_quit());
}

#[tokio::test]
async fn test_esc_cancels_and_keeps_the_running_turn() {
    let mut app = app_with_session();
    app.session.is_processing = true;
    app.request_quit();

    app.handle_key_event(key(KeyCode::Esc)).await;

    assert!(!app.quit_confirm_open, "Esc dismisses the dialog");
    assert!(app.is_running, "the app keeps running");
    assert!(app.session.is_processing, "the turn is untouched");
}

#[tokio::test]
async fn test_enter_on_cancel_keeps_the_app_running() {
    let mut app = app_with_session();
    app.request_quit();

    app.handle_key_event(key(KeyCode::Enter)).await;

    assert!(!app.quit_confirm_open);
    assert!(app.is_running, "Enter on Cancel quits nothing");
}

#[tokio::test]
async fn test_right_then_enter_quits() {
    let mut app = app_with_session();
    app.request_quit();

    app.handle_key_event(key(KeyCode::Right)).await;
    assert!(app.quit_confirm_is_quit(), "Right moves to Quit");
    app.handle_key_event(key(KeyCode::Enter)).await;

    assert!(!app.is_running, "Quit stops the app");
    assert!(!app.quit_confirm_open);
}

#[tokio::test]
async fn test_other_keys_are_swallowed_by_the_dialog() {
    let mut app = app_with_session();
    app.request_quit();

    app.handle_key_event(key(KeyCode::Char('x'))).await;

    assert!(
        app.session.input.is_empty(),
        "no character may reach the input buffer behind the dialog"
    );
    assert!(app.quit_confirm_open, "the dialog stays open");
}

#[tokio::test]
async fn test_input_is_locked_while_the_dialog_asks() {
    let mut app = app_with_session();
    app.request_quit();

    assert!(
        app.is_input_locked(),
        "the dialog is a modal overlay like every other confirmation"
    );
}

// ---------------------------------------------------------------------------
// The counts the dialog names
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_counts_name_open_sessions_and_running_turns() {
    let mut app = app_with_session();
    park_background(&mut app, "bg-1", false);
    park_background(&mut app, "bg-2", true);
    app.session.is_processing = true;

    assert_eq!(
        app.quit_confirmation_counts(),
        (3, 2),
        "three open sessions, two of them running a turn"
    );
}

#[tokio::test]
async fn test_a_view_with_no_session_is_not_counted() {
    let app = support::make_app();
    assert!(
        app.session.session_id.is_none(),
        "precondition: no session has started"
    );

    assert_eq!(
        app.quit_confirmation_counts(),
        (0, 0),
        "the dialog must not claim a session that does not exist"
    );
}

#[tokio::test]
async fn test_counts_ignore_a_parked_view_that_never_got_an_id() {
    let mut app = app_with_session();
    // A view parked before its session was created carries no id.
    let idle = SessionView::new(
        app.session.agent_name.clone(),
        app.session.agent_info.clone(),
        0,
    );
    app.background.insert_front(idle);

    assert_eq!(
        app.quit_confirmation_counts(),
        (1, 0),
        "only the focused, created session is counted"
    );
}

// ---------------------------------------------------------------------------
// The selected option index constants
// ---------------------------------------------------------------------------

#[test]
fn test_quit_confirmation_option_indexes() {
    assert_eq!(QUIT_CONFIRM_QUIT, 0);
    assert_eq!(QUIT_CONFIRM_CANCEL, 1);
}
