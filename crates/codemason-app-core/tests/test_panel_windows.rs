//! Panels that a frontend shows in windows of their own.
//!
//! Such a panel has no `show_*` flag set, so `App` is told about it through
//! `App::note_panels_in_windows` and must keep it as fresh as a shown one.

use codemason_app_core::app::autofix::AUTOFIX_PANEL_REFRESH;
use codemason_app_core::app::{App, LogLevel, PanelsInWindows};
use codemason_app_core::input_event::{Key, KeyInput, Modifiers};
use codemason_app_core::shortcuts::action;

#[path = "support/mod.rs"]
mod support;

const CONTEXT: PanelsInWindows = PanelsInWindows {
    context: true,
    autofix: false,
    log: false,
};
const AUTOFIX: PanelsInWindows = PanelsInWindows {
    context: false,
    autofix: true,
    log: false,
};
const LOG: PanelsInWindows = PanelsInWindows {
    context: false,
    autofix: false,
    log: true,
};

#[tokio::test]
async fn context_in_a_window_is_refreshed() {
    let mut app = support::make_app();
    assert!(!app.show_context_panel);

    app.note_panels_in_windows(CONTEXT);
    assert!(app.session.context_refresh_inflight);
    assert!(!app.show_context_panel, "the flag stays as it was");

    // Noting it again, as every frame does, starts no second refresh: with the
    // latch cleared by hand, a second start would set it again.
    app.session.context_refresh_inflight = false;
    app.note_panels_in_windows(CONTEXT);
    assert!(!app.session.context_refresh_inflight);

    // A later event still refreshes the panel.
    app.schedule_context_snapshot_refresh();
    assert!(app.session.context_refresh_inflight);
}

#[tokio::test]
async fn context_without_a_window_is_not_refreshed() {
    let mut app = support::make_app();
    app.note_panels_in_windows(PanelsInWindows::default());
    app.schedule_context_snapshot_refresh();
    assert!(!app.session.context_refresh_inflight);
}

/// Make the last Auto-fix read `AUTOFIX_PANEL_REFRESH` old, then run the pass.
fn pass_after_the_fast_interval(app: &mut App) {
    app.autofix_panel_read_at = Some(
        std::time::Instant::now()
            .checked_sub(AUTOFIX_PANEL_REFRESH)
            .expect("the clock is past the interval"),
    );
    app.refresh_autofix_panel();
}

#[test]
fn autofix_in_a_window_is_read_at_the_fast_rate() {
    let mut app = support::make_app();

    app.note_panels_in_windows(AUTOFIX);
    support::wait_for_autofix_panel_read(&mut app);
    pass_after_the_fast_interval(&mut app);
    assert!(app.autofix_panel_reading());
    support::wait_for_autofix_panel_read(&mut app);

    app.note_panels_in_windows(PanelsInWindows::default());
    pass_after_the_fast_interval(&mut app);
    assert!(!app.autofix_panel_reading());
}

#[test]
fn autofix_that_gets_a_window_is_read_at_once() {
    let mut app = support::make_app();
    app.autofix_panel_read_at = Some(std::time::Instant::now());

    app.note_panels_in_windows(AUTOFIX);
    assert!(app.autofix_panel_reading());
    assert!(!app.show_autofix_panel, "the flag stays as it was");
    support::wait_for_autofix_panel_read(&mut app);
}

/// An `App` with one log entry and a spool file of its own.
fn app_with_a_log_entry(spool: &std::path::Path) -> App {
    let mut app = support::make_app();
    app.log_window_path = Some(spool.to_path_buf());
    app.push_log(LogLevel::Info, "before the window".to_string(), None);
    app
}

/// How many spool lines hold `text`.
fn spooled(spool: &std::path::Path, text: &str) -> usize {
    std::fs::read_to_string(spool)
        .unwrap_or_default()
        .lines()
        .filter(|line| line.contains(text))
        .count()
}

#[test]
fn log_in_a_window_is_spooled() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let spool = dir.path().join("log.log");
    let mut app = app_with_a_log_entry(&spool);
    assert_eq!(spooled(&spool, "before the window"), 0);

    app.note_panels_in_windows(LOG);
    app.note_panels_in_windows(LOG);
    app.push_log(LogLevel::Info, "in the window".to_string(), None);
    assert_eq!(spooled(&spool, "before the window"), 1);
    assert_eq!(spooled(&spool, "in the window"), 1);
    assert!(!app.show_log, "the flag stays as it was");

    app.note_panels_in_windows(PanelsInWindows::default());
    app.push_log(LogLevel::Info, "after the window".to_string(), None);
    assert_eq!(spooled(&spool, "after the window"), 0);
}

#[test]
fn a_shown_log_that_gets_a_window_is_not_spooled_twice() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let spool = dir.path().join("log.log");
    let mut app = support::make_app();
    app.log_window_path = Some(spool.clone());
    app.show_log = true;
    app.push_log(LogLevel::Info, "already there".to_string(), None);

    app.note_panels_in_windows(LOG);
    assert_eq!(spooled(&spool, "already there"), 1);
}

#[test]
fn a_log_hidden_before_its_window_is_noted_is_not_spooled_twice() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let spool = dir.path().join("log.log");
    let mut app = support::make_app();
    app.log_window_path = Some(spool.clone());
    app.show_log = true;
    app.push_log(LogLevel::Info, "already there".to_string(), None);

    app.show_log = false;
    app.push_log(LogLevel::Info, "in between".to_string(), None);
    app.note_panels_in_windows(LOG);
    assert_eq!(spooled(&spool, "already there"), 1);
    assert_eq!(spooled(&spool, "in between"), 1);
}

#[tokio::test]
async fn the_shortcut_of_a_log_in_a_window_does_not_spool_it_again() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let spool = dir.path().join("log.log");
    let mut app = app_with_a_log_entry(&spool);
    app.note_panels_in_windows(LOG);

    let alt_l = KeyInput {
        key: Key::Char('l'),
        mods: Modifiers::ALT,
    };
    app.handle_key(alt_l).await;
    assert!(app.show_log);
    assert_eq!(spooled(&spool, "before the window"), 1);
}

#[tokio::test]
async fn the_command_of_a_log_in_a_window_does_not_spool_it_again() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let spool = dir.path().join("log.log");
    let mut app = app_with_a_log_entry(&spool);
    app.note_panels_in_windows(LOG);

    app.execute_slash_command("/log").await;
    assert!(app.show_log);
    assert_eq!(spooled(&spool, "before the window"), 1);
}

#[test]
fn a_trimmed_log_is_spooled_without_a_gap() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let spool = dir.path().join("log.log");
    let mut app = app_with_a_log_entry(&spool);
    app.note_panels_in_windows(LOG);
    app.note_panels_in_windows(PanelsInWindows::default());

    // More than the log keeps, so that what was spooled is dropped from it.
    for index in 0..1_200 {
        app.push_log(LogLevel::Info, format!("closed {index}."), None);
    }
    app.note_panels_in_windows(LOG);
    assert_eq!(spooled(&spool, "before the window"), 1);
    assert_eq!(spooled(&spool, "closed "), app.log_entries.len());
    assert_eq!(spooled(&spool, "closed 1199."), 1);
}

#[test]
fn every_panel_has_a_window_action() {
    for (id, title) in [
        ("window.workflow", "Move Workflow to Own Window"),
        ("window.diff", "Move Diff to Own Window"),
        ("window.sessions", "Move Sessions to Own Window"),
        ("window.context", "Move Context to Own Window"),
        ("window.autofix", "Move Auto-fix to Own Window"),
        ("window.log", "Move Log to Own Window"),
        ("window.tasks", "Move Tasks to Own Window"),
        ("window.memory", "Move Memory to Own Window"),
        ("window.session_map", "Move Session Map to Own Window"),
        ("view.session_map", "Show Session Map"),
        ("window.bring_back", "Bring All Tabs Back"),
    ] {
        let spec = action(id).unwrap_or_else(|| panic!("no action {id}"));
        assert_eq!(spec.title, title);
        assert_eq!(spec.default_key, None, "{id}");
        assert_eq!(spec.mac_key, None, "{id}");
        assert_eq!(spec.key, None, "{id}");
        assert_eq!(spec.leader_key, None, "{id}");
    }
}

#[test]
fn the_transcript_has_a_window_action() {
    let spec = action("window.transcript").expect("the action");
    assert_eq!(spec.title, "Move Transcript to Own Window");
    let keys = [spec.default_key, spec.mac_key];
    assert_eq!(keys, [None, None]);
    assert_eq!(spec.key, None);
    assert_eq!(spec.leader_key, None);
}
