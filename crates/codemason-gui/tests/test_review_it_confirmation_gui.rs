//! Tests for the **Review it** confirmation (`codemason_gui::dialogs::review_it`):
//! the Agent tab's Review it asks before it runs, Cancel and Esc close it running
//! nothing, and the answer runs the command the ribbon entry names.
//!
//! Confirming Review it saves `vcs.review.enabled` to the user-global config
//! when reviews are off, so every test here points `XDG_CONFIG_HOME` at a
//! scratch directory and holds the binary-wide env lock. Env mutation is
//! `unsafe` in edition 2024; this target opts back in explicitly.
#![allow(unsafe_code)]

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::status_text;
use codemason_gui::Shell;
use codemason_gui::dialogs::review_it::{
    CANCEL_REVIEW_IT, CONFIRM_REVIEW_IT, REVIEW_IT_TITLE, is_open,
};
use codemason_gui::keys::default_keymap;
use craft_keymap::Platform;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// The binary-wide env lock and a scratch `XDG_CONFIG_HOME`, held for as long as
/// the test lives: a confirmed Review it saves `vcs.review.enabled` to the
/// user-global config, which must never reach the developer's own file.
struct IsolatedConfig {
    _lock: std::sync::MutexGuard<'static, ()>,
    prev_xdg: Option<std::ffi::OsString>,
    _temp: tempfile::TempDir,
}

impl IsolatedConfig {
    fn install() -> Self {
        let lock = crate::global_env_lock();
        let temp = crate::scratch_tempdir("review-it-config");
        let prev_xdg = std::env::var_os("XDG_CONFIG_HOME");
        let config_home = temp.path().join(".config");
        std::fs::create_dir_all(&config_home).expect("config home");
        // env-isolation: the binary-wide env lock is held for this guard's lifetime.
        unsafe { std::env::set_var("XDG_CONFIG_HOME", &config_home) };
        codemason_config::Config::invalidate_load_cache();
        Self {
            _lock: lock,
            prev_xdg,
            _temp: temp,
        }
    }
}

impl Drop for IsolatedConfig {
    fn drop(&mut self) {
        // env-isolation: restores the value under the same lock the guard holds.
        match &self.prev_xdg {
            Some(v) => unsafe { std::env::set_var("XDG_CONFIG_HOME", v) },
            None => unsafe { std::env::remove_var("XDG_CONFIG_HOME") },
        }
        codemason_config::Config::invalidate_load_cache();
    }
}

/// A running window with the confirmation opened from the Agent tab's Review it.
/// The runtime is returned so it outlives the harness, and the config isolation
/// so it outlives the test.
fn opened() -> (
    IsolatedConfig,
    tokio::runtime::Runtime,
    Harness<'static, Shell>,
) {
    let isolated = IsolatedConfig::install();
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
    harness.get_by_label("Review it").click();
    harness.run();
    (isolated, runtime, harness)
}

#[test]
fn test_review_it_ribbon_asks_before_it_runs() {
    let (_isolated, _runtime, harness) = opened();
    assert!(
        is_open(&harness.ctx),
        "the ribbon ran Review it without asking"
    );
    assert!(
        harness.query_all_by_label(REVIEW_IT_TITLE).next().is_some(),
        "the confirmation is not on screen"
    );
    let app = harness.state().app();
    assert!(
        !app.status.starts_with(status_text::REVIEW_PREFIX),
        "Review it ran before it was confirmed: {}",
        app.status
    );
}

#[test]
fn test_review_it_cancel_closes_and_runs_nothing() {
    let (_isolated, _runtime, mut harness) = opened();
    let before = harness.state().app().status.clone();
    harness.get_by_label(CANCEL_REVIEW_IT).click();
    harness.run();
    assert!(!is_open(&harness.ctx), "Cancel left the dialog open");
    let app = harness.state().app();
    assert_eq!(app.status, before, "Cancel ran the command");
}

#[test]
fn test_review_it_esc_closes_and_runs_nothing() {
    let (_isolated, _runtime, mut harness) = opened();
    let before = harness.state().app().status.clone();
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(!is_open(&harness.ctx), "Esc left the dialog open");
    let app = harness.state().app();
    assert_eq!(app.status, before, "Esc ran the command");
}

#[test]
fn test_review_it_confirmed_runs_the_command() {
    let (_isolated, _runtime, mut harness) = opened();
    harness.get_by_label(CONFIRM_REVIEW_IT).click();
    harness.run();
    assert!(
        !is_open(&harness.ctx),
        "the confirmation stayed open after it was answered"
    );
    // The command turns reviews on (into the isolated config) and then runs
    // `/review` with no argument: the test App has no focused session, so the
    // review request is refused and the status line becomes `review: request`,
    // which is how this test tells "ran" from "did nothing".
    let app = harness.state().app();
    assert_eq!(
        app.status,
        status_text::review("request"),
        "the confirmed command did not run"
    );
}

#[test]
fn test_review_it_enter_confirms() {
    let (_isolated, _runtime, mut harness) = opened();
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(!is_open(&harness.ctx), "Enter left the dialog open");
    let app = harness.state().app();
    assert_eq!(
        app.status,
        status_text::review("request"),
        "Enter did not run the command"
    );
}

#[test]
fn test_review_it_confirmation_holds_the_keys_while_it_asks() {
    let (_isolated, _runtime, harness) = opened();
    assert!(
        codemason_gui::dialogs::overlay_open(&harness.ctx),
        "the confirmation does not hold the keyboard"
    );
}

#[test]
fn test_review_it_enter_answers_a_focused_cancel() {
    // egui answers a keyboard-focused button on Enter without consuming the key,
    // so Enter on a focused Cancel arrives as both a click on Cancel and a press
    // of the key. Cancel is what the person chose, so it must win.
    let (_isolated, _runtime, mut harness) = opened();
    let before = harness.state().app().status.clone();
    harness.get_by_label(CANCEL_REVIEW_IT).focus();
    harness.run();
    assert!(
        harness.get_by_label(CANCEL_REVIEW_IT).is_focused(),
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
fn test_review_it_enter_over_a_permission_dialog_runs_nothing() {
    // A running session raises its permission dialog over the confirmation: the
    // shell draws `dialogs::show` after it, so that one is in front and owns
    // Enter. Answering its question must not also start a review.
    let (_isolated, _runtime, mut harness) = opened();
    harness
        .state_mut()
        .app_mut()
        .session
        .permission_queue
        .push_back(codemason_config::permission::PermissionRequest {
            id: "perm-review-it".to_owned(),
            session_id: "session-review-it".to_owned(),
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
        "Enter meant for the permission dialog started Review it"
    );
}
