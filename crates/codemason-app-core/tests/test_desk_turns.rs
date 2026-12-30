//! Which turns let a session look at the shared windows: those the app starts.

use std::sync::Arc;
use std::time::Duration;

use codemason_agent::desk::desk;
use codemason_agent::event::{Event, RequestIdentity};
use codemason_app_core::app::{App, ConfiguredProvider, ProviderSource, start_headless_autofix};

use crate::term_events::{CrosstermAppExt as _, KeyCode, KeyEvent, KeyModifiers};

#[path = "support/mod.rs"]
mod support;

/// Waits until `session` may look, or may not, as `wanted`.
async fn wait_for(app: &App, session: &str, wanted: bool) -> bool {
    for _ in 0..500 {
        if desk().may_look(session, &app.storage) == wanted {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    false
}

#[tokio::test]
async fn what_the_person_sends_lets_the_session_look() {
    let mut app = support::make_app();
    let session = app
        .session_processor
        .session_manager
        .create_session(app.cwd_path.clone())
        .unwrap();
    app.session.session_id = Some(session.id.clone());
    assert!(!desk().may_look(&session.id, &app.storage));
    app.configured_provider = Some(ConfiguredProvider {
        id: "ollama".to_string(),
        name: "Ollama".to_string(),
        source: ProviderSource::EnvVar,
    });
    app.session.selected_model = Some("ollama/none".to_string());
    app.session.input = "hello".to_string();
    app.session.input_cursor = 5;
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
        .await;
    assert!(wait_for(&app, &session.id, true).await);
}

#[tokio::test]
async fn a_turn_of_autofix_takes_it_away() {
    let app = support::make_app();
    app.storage
        .create_session("desk-fix", "/nonexistent/desk")
        .unwrap();
    app.storage
        .set_session_request(&codemason_storage::SessionRequest {
            session_id: "desk-fix".into(),
            forge: "github".into(),
            host: "github.com".into(),
            repo: "acme/app".into(),
            number: 12,
            title: "Add menu".into(),
            web_url: "https://github.com/acme/app/pull/12".into(),
            head_branch: "menu".into(),
            state: "open".into(),
        })
        .unwrap();
    app.storage.set_session_autofix("desk-fix", true).unwrap();
    desk().watch("desk-fix");
    assert!(desk().may_look("desk-fix", &app.storage));

    let handles = start_headless_autofix(
        Arc::clone(&app.storage),
        Arc::clone(&app.event_bus),
        &codemason_config::Config::default(),
        &app.session_processor,
    );
    let consumer = handles.unwrap();
    let consumer = consumer.spawn_consumer(Arc::clone(&app.session_processor));
    app.event_bus.publish(Event::AutofixTrigger {
        session_id: "desk-fix".into(),
        kind: "ci".into(),
        summary: "CI failed".into(),
        prompt: "Fix it.".into(),
        request: RequestIdentity {
            forge: "github".into(),
            host: "github.com".into(),
            repo: "acme/app".into(),
            number: 12,
        },
    });
    assert!(wait_for(&app, "desk-fix", false).await);
    drop(consumer);
}
