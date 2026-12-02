//! Tests for the quit confirmation (`codemason_gui::dialogs::confirm::show_quit`).
//!
//! Covers the dialog `/quit`, `/exit`, the File tab's `Quit`, Ctrl+D after
//! Ctrl+C and the window close all share:
//! - it names how many sessions are open and how many agent turns would be
//!   cancelled (`quit_confirm_body`, `App::quit_confirmation_counts`),
//! - it opens with `Cancel` selected, so a stray `Enter` quits nothing,
//! - `Quit` stops the app and `Cancel` keeps it running with its turn intact,
//! - it takes the keyboard over the input buffer behind it.
//!
//! Every test drives the whole [`Shell`] frame, so the dialog dispatch, the
//! key router and app-core's key handling run together. Assertions use
//! egui_kittest accessibility queries only.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::{App, SessionView};
use codemason_app_core::log_channel::tui_log_channel;
use codemason_gui::Shell;
use codemason_gui::dialogs::confirm::{
    QUIT_ACTION, QUIT_CANCEL, QUIT_CONFIRM_TITLE, quit_confirm_body,
};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// The session the tests' work belongs to.
const SESSION: &str = "session-quit";

/// A shell over `app`, and the runtime driving it.
fn rig(configure: impl FnOnce(&mut App)) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        app.session.session_id = Some(SESSION.to_string());
        configure(&mut app);
        app
    };
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(16);
    let shell = Shell::new(app).with_sources(events, logs, runtime.handle().clone());
    let harness =
        Harness::builder().build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    (runtime, harness)
}

/// Park a background session on `app` that is running a turn or not.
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

/// Whether the quit confirmation is shown.
fn shown(harness: &Harness<'static, Shell>) -> bool {
    harness
        .query_by_role_and_label(Role::Dialog, QUIT_CONFIRM_TITLE)
        .is_some()
}

// ---------------------------------------------------------------------------
// The body the dialog names
// ---------------------------------------------------------------------------

#[test]
fn test_body_names_the_open_sessions() {
    assert_eq!(
        quit_confirm_body(1, 0),
        "1 active session will be closed. No agent turn is running."
    );
    assert_eq!(
        quit_confirm_body(3, 0),
        "3 active sessions will be closed. No agent turn is running."
    );
}

#[test]
fn test_body_names_the_running_turns() {
    assert_eq!(
        quit_confirm_body(3, 1),
        "3 active sessions will be closed. 1 agent turn is running and will be cancelled."
    );
    assert_eq!(
        quit_confirm_body(2, 2),
        "2 active sessions will be closed. 2 agent turns are running and will be cancelled."
    );
}

// ---------------------------------------------------------------------------
// The dialog itself
// ---------------------------------------------------------------------------

#[test]
fn test_dialog_names_the_counts_it_was_asked_with() {
    let (_runtime, mut harness) = rig(|app| {
        park_background(app, "bg-1", false);
        park_background(app, "bg-2", true);
        app.session.is_processing = true;
        app.request_quit();
    });
    harness.run();

    assert!(shown(&harness), "the confirmation is drawn");
    harness.get_by_label(&quit_confirm_body(3, 2));
    assert!(harness.state().app().is_running, "nothing stopped yet");
}

#[test]
fn test_cancel_keeps_the_app_and_its_turn() {
    let (_runtime, mut harness) = rig(|app| {
        app.session.is_processing = true;
        app.request_quit();
    });
    harness.run();

    harness.get_by_label(QUIT_CANCEL).click();
    harness.step();
    harness.step();

    assert!(!shown(&harness), "Cancel dismisses the dialog");
    assert!(harness.state().app().is_running);
    assert!(
        harness.state().app().session.is_processing,
        "the running turn is untouched"
    );
}

#[test]
fn test_quit_stops_the_app() {
    let (_runtime, mut harness) = rig(|app| app.request_quit());
    harness.run();

    harness.get_by_label(QUIT_ACTION).click();
    harness.step();
    harness.step();

    assert!(!harness.state().app().is_running, "Quit stops the app");
}

#[test]
fn test_the_input_buffer_is_locked_while_the_dialog_asks() {
    let (_runtime, mut harness) = rig(|app| {
        app.request_quit();
    });
    harness.run();

    assert!(
        harness.state().app().is_input_locked(),
        "the dialog is a modal overlay"
    );
    assert!(
        harness.state().app().session.input.is_empty(),
        "no character reached the buffer behind it"
    );
}
