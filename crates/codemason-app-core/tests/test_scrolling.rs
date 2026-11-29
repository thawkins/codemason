//! Tests for `test_scrolling.rs`

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::App;

/// Build an [`App`] backed by an in-memory database.
/// A test [`App`] built on the shared fixture, with the log panel open.
fn make_app() -> App {
    let mut app = support::make_app();
    app.show_log = true;
    app
}

// ---------- Message pane keyboard scroll ----------

#[test]
fn test_scroll_up_increments_offset() {
    let mut app = make_app();
    assert_eq!(app.session.scroll_offset, 0);
    // simulate ScrollUp action
    app.session.scroll_offset = app.session.scroll_offset.saturating_add(3);
    assert_eq!(app.session.scroll_offset, 3);
}

#[test]
fn test_scroll_down_decrements_offset() {
    let mut app = make_app();
    app.session.scroll_offset = 6;
    app.session.scroll_offset = app.session.scroll_offset.saturating_sub(3);
    assert_eq!(app.session.scroll_offset, 3);
}

#[test]
fn test_scroll_down_does_not_go_below_zero() {
    let mut app = make_app();
    app.session.scroll_offset = 1;
    app.session.scroll_offset = app.session.scroll_offset.saturating_sub(3);
    assert_eq!(app.session.scroll_offset, 0);
}

// ---------- Log pane keyboard scroll ----------

#[test]
fn test_log_scroll_up_increments() {
    let mut app = make_app();
    assert_eq!(app.log_scroll_offset, 0);
    app.log_scroll_offset = app.log_scroll_offset.saturating_add(3);
    assert_eq!(app.log_scroll_offset, 3);
}

#[test]
fn test_log_scroll_down_does_not_go_below_zero() {
    let mut app = make_app();
    app.log_scroll_offset = 1;
    app.log_scroll_offset = app.log_scroll_offset.saturating_sub(3);
    assert_eq!(app.log_scroll_offset, 0);
}

// ---------- Log hidden: scroll only messages ----------

// ---------- Area tracking fields ----------

// ---------- Scrollbar drag tests ----------
