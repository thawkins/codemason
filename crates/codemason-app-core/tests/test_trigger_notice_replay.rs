//! A trigger notice raised while its session is not the open one is stored,
//! and shown when that session is opened (PR #274 review): before, the event
//! handler dropped it, and reopening the session could not recover it.

use codemason_agent::event::Event;
use codemason_agent::message::{MessagePart, Role};

#[path = "support/mod.rs"]
mod support;

/// The text of every notice bubble in the message window.
fn notice_texts(app: &codemason_app_core::app::App) -> Vec<String> {
    app.session
        .messages
        .iter()
        .filter(|m| m.role == Role::Assistant)
        .filter_map(|m| match m.parts.first() {
            Some(MessagePart::Text { text }) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn test_trigger_notice_for_closed_session_shows_on_open() {
    let mut app = support::make_app();
    let dir = std::env::current_dir().expect("cwd");
    let other = app
        .session_processor
        .session_manager
        .create_session(dir)
        .expect("create session");
    app.session.session_id = Some("focused".to_string());

    app.handle_event(Event::AgentNotice {
        session_id: other.id.clone(),
        message: "Trigger t1 fired (x exists): started a background run.".to_string(),
    })
    .await;

    app.load_session(&other.id).expect("load session");
    let shown = notice_texts(&app);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert!(shown[0].contains("Trigger t1 fired"), "{shown:?}");

    // Shown once: opening the session again does not repeat it.
    app.load_session(&other.id).expect("reload session");
    assert_eq!(notice_texts(&app), Vec::<String>::new());
}

/// Only trigger notices are kept: other notices for a closed session (turn
/// progress, compaction) are stale by the time it is opened.
#[tokio::test]
async fn test_other_notice_for_closed_session_is_not_kept() {
    let mut app = support::make_app();
    let dir = std::env::current_dir().expect("cwd");
    let other = app
        .session_processor
        .session_manager
        .create_session(dir)
        .expect("create session");
    app.session.session_id = Some("focused".to_string());

    app.handle_event(Event::AgentNotice {
        session_id: other.id.clone(),
        message: "Still working (30s)".to_string(),
    })
    .await;

    app.load_session(&other.id).expect("load session");
    assert_eq!(notice_texts(&app), Vec::<String>::new());
}
