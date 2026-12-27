//! Tests for the **Wrap it** confirmation (`codemason_gui::dialogs::wrap_it`):
//! the Agent tab's Wrap it asks before it runs, Cancel and Esc close it running
//! nothing, and the answer runs the command the ribbon entry names.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::status_text;
use codemason_gui::Shell;
use codemason_gui::dialogs::wrap_it::{CANCEL_WRAP_IT, CONFIRM_WRAP_IT, WRAP_IT_TITLE, is_open};
use codemason_gui::keys::default_keymap;
use craft_keymap::Platform;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// A running window with the confirmation opened from the Agent tab's Wrap it.
/// The runtime is returned so it outlives the harness.
fn opened() -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(64);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    harness.run();
    harness.get_by_label("Agent").click();
    harness.run();
    harness.get_by_label("Wrap it").click();
    harness.run();
    (runtime, harness)
}

#[test]
fn test_wrap_it_ribbon_asks_before_it_runs() {
    let (_runtime, harness) = opened();
    assert!(
        is_open(&harness.ctx),
        "the ribbon ran Wrap it without asking"
    );
    assert!(
        harness.query_all_by_label(WRAP_IT_TITLE).next().is_some(),
        "the confirmation is not on screen"
    );
    // Nothing has been asked of the session yet.
    let app = harness.state().app();
    assert_eq!(app.session.input, "");
}

#[test]
fn test_wrap_it_cancel_closes_and_runs_nothing() {
    let (_runtime, mut harness) = opened();
    let before = harness.state().app().status.clone();
    harness.get_by_label(CANCEL_WRAP_IT).click();
    harness.run();
    assert!(!is_open(&harness.ctx), "Cancel left the dialog open");
    let app = harness.state().app();
    assert_eq!(app.status, before, "Cancel ran the command");
    assert_eq!(app.session.input, "");
}

#[test]
fn test_wrap_it_esc_closes_and_runs_nothing() {
    let (_runtime, mut harness) = opened();
    let before = harness.state().app().status.clone();
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(!is_open(&harness.ctx), "Esc left the dialog open");
    let app = harness.state().app();
    assert_eq!(app.status, before, "Esc ran the command");
}

#[test]
fn test_wrap_it_confirmed_runs_the_command() {
    let (_runtime, mut harness) = opened();
    harness.get_by_label(CONFIRM_WRAP_IT).click();
    harness.run();
    assert!(
        !is_open(&harness.ctx),
        "the confirmation stayed open after it was answered"
    );
    // The test App has no focused session, which is the command's own guard: it
    // runs and says so, which is how this test tells "ran" from "did nothing".
    let app = harness.state().app();
    assert_eq!(
        app.status,
        status_text::NO_ACTIVE_SESSION,
        "the confirmed command did not run"
    );
}

#[test]
fn test_wrap_it_enter_confirms() {
    let (_runtime, mut harness) = opened();
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(!is_open(&harness.ctx), "Enter left the dialog open");
    let app = harness.state().app();
    assert_eq!(
        app.status,
        status_text::NO_ACTIVE_SESSION,
        "Enter did not run the command"
    );
}

#[test]
fn test_wrap_it_confirmation_holds_the_keys_while_it_asks() {
    // `overlay_open` is what the key router and the native-menu gate read, so
    // the question keeps Enter, Esc and every other press to itself instead of
    // sending the prompt or stopping a turn.
    let (_runtime, harness) = opened();
    assert!(
        codemason_gui::dialogs::overlay_open(&harness.ctx),
        "the confirmation does not hold the keyboard"
    );
}

#[test]
fn test_wrap_it_enter_answers_a_focused_cancel() {
    // egui answers a keyboard-focused button on Enter without consuming the key,
    // so Enter on a focused Cancel arrives as both a click on Cancel and a press
    // of the key. Cancel is what the person chose, so it must win: giving the
    // global Enter check precedence would commit, push and open a request from a
    // press that cancelled.
    let (_runtime, mut harness) = opened();
    let before = harness.state().app().status.clone();
    harness.get_by_label(CANCEL_WRAP_IT).focus();
    harness.run();
    assert!(
        harness.get_by_label(CANCEL_WRAP_IT).is_focused(),
        "Cancel did not take the keyboard, so this test proves nothing"
    );
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(
        !is_open(&harness.ctx),
        "Enter on Cancel left the dialog open"
    );
    let app = harness.state().app();
    assert_eq!(
        app.status, before,
        "Enter on a focused Cancel ran the command"
    );
}

#[test]
fn test_wrap_it_enter_over_a_permission_dialog_runs_nothing() {
    // A running session raises its permission dialog over the confirmation: the
    // shell draws `dialogs::show` after this dialog, so that one is in front and
    // owns Enter. Answering its question must not also start a commit and a
    // push, which is what a bare "was Enter pressed" check did.
    let (_runtime, mut harness) = opened();
    harness
        .state_mut()
        .app_mut()
        .session
        .permission_queue
        .push_back(codemason_config::permission::PermissionRequest {
            id: "perm-wrap-it".to_owned(),
            session_id: "session-wrap-it".to_owned(),
            permission: "bash".to_owned(),
            patterns: vec!["cargo nextest run".to_owned()],
            metadata: serde_json::json!({}),
            tool_call_id: None,
        });
    // Two passes: the confirmation asks egui who was in front last frame, and
    // the permission dialog was raised after it in the first.
    harness.run();
    harness.run();
    assert!(
        harness
            .query_all_by_label(codemason_gui::dialogs::permission::PERMISSION_TITLE)
            .next()
            .is_some(),
        "the permission dialog is not the one in front, so this test proves nothing"
    );
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(
        is_open(&harness.ctx),
        "Enter meant for the permission dialog started Wrap it"
    );
}
