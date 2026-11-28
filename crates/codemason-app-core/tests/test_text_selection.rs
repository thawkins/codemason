//! Tests for `test_text_selection.rs`

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::App;
use codemason_app_core::app::{SelectionPane, TextSelection};

/// A test [`App`] built on the shared fixture, with the log panel open.
fn make_app() -> App {
    let mut app = support::make_app();
    app.show_log = true;
    app
}

// ---------- Selection creation ----------

// ---------- Selection dragging ----------

#[test]
fn test_output_view_can_load_messages_for_non_current_session() {
    let mut app = make_app();
    app.session.session_id = Some("lead-s1".to_string());
    app.storage
        .create_session("child-s1", "/tmp")
        .expect("create child session");
    app.storage
        .create_message(&codemason_agent::message::Message::user_text(
            "child-s1",
            "hello from child",
        ))
        .expect("create message");

    let msgs = app
        .storage
        .get_messages("child-s1")
        .expect("read child messages");
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].text_content(), "hello from child");
}

// ---------- Selection normalization ----------

#[test]
fn test_selection_normalized_forward() {
    let sel = TextSelection {
        pane: SelectionPane::Messages,
        anchor: (5, 3),
        endpoint: (10, 5),
    };
    let ((sc, sr), (ec, er)) = sel.normalized();
    assert_eq!((sc, sr), (5, 3));
    assert_eq!((ec, er), (10, 5));
}

#[test]
fn test_selection_normalized_backward() {
    let sel = TextSelection {
        pane: SelectionPane::Messages,
        anchor: (10, 5),
        endpoint: (5, 3),
    };
    let ((sc, sr), (ec, er)) = sel.normalized();
    assert_eq!((sc, sr), (5, 3));
    assert_eq!((ec, er), (10, 5));
}

#[test]
fn test_selection_normalized_same_row() {
    let sel = TextSelection {
        pane: SelectionPane::Messages,
        anchor: (20, 5),
        endpoint: (5, 5),
    };
    let ((sc, sr), (ec, er)) = sel.normalized();
    assert_eq!((sc, sr), (5, 5));
    assert_eq!((ec, er), (20, 5));
}

// ---------- Regression: Alt+I dismisses log panel, stale selection panics ----------
