//! The open context menu takes its own keys through the real key path
//! (`App::handle_key_event` -> `dispatch_key`): Up/Down move its cursor and
//! Enter runs the highlighted item. Before the fix every key dropped the menu
//! first, so Enter on Quote in reply went to the prompt instead.

use codemason_app_core::app::ContextAction;

use crate::term_events::CrosstermAppExt;
use crate::term_events::{KeyCode, KeyEvent, KeyModifiers};

mod support;

fn press(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

#[tokio::test]
async fn test_context_menu_down_and_enter_run_quote_in_reply() {
    let mut app = support::make_app();
    app.session.input = "about this:".to_string();
    app.open_transcript_context_menu(false, Some("first".to_string()));
    let menu = app.context_menu.clone().expect("menu open");
    let target = menu
        .items
        .iter()
        .position(|(action, _)| *action == ContextAction::QuoteReply)
        .expect("Quote in reply offered");

    while app.context_menu.as_ref().expect("menu stays open").selected != target {
        let before = app.context_menu.as_ref().map(|m| m.selected);
        app.handle_key_event(press(KeyCode::Down)).await;
        let after = app.context_menu.as_ref().map(|m| m.selected);
        assert_ne!(before, after, "Down must move the menu cursor");
    }
    app.handle_key_event(press(KeyCode::Enter)).await;

    assert!(app.context_menu.is_none(), "Enter runs the item and closes");
    assert_eq!(app.session.input, "about this:\n> first\n\n");
}

#[tokio::test]
async fn test_context_menu_other_key_closes_it_and_reaches_the_prompt() {
    let mut app = support::make_app();
    app.open_transcript_context_menu(false, Some("first".to_string()));
    app.handle_key_event(press(KeyCode::Char('x'))).await;
    assert!(app.context_menu.is_none(), "a non-menu key closes the menu");
    assert_eq!(app.session.input, "x", "and is typed as usual");
}
