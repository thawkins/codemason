//! The transcript card answers its own permission request: only the front request, and
//! only once its answer delay has passed, is answered; a card for any other request
//! does nothing.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::event::Event;
use codemason_agent::permission::PermissionDecision;
use codemason_app_core::app::App;
use codemason_app_core::app::PERMISSION_ANSWER_DELAY;

/// The session the requests belong to.
const SESSION: &str = "session-card";

/// The agent asks for permission `id`, as the event handler sees it.
async fn request(app: &mut App, id: &str) {
    app.handle_event(Event::PermissionRequested {
        session_id: SESSION.to_string(),
        request_id: id.to_string(),
        permission: "bash".to_string(),
        description: "ls".to_string(),
        options: Vec::new(),
        tool_call: None,
        timeout_secs: None,
    })
    .await;
}

/// The ids of the `PermissionReplied` events published so far.
fn replies(bus: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<String> {
    let mut ids = Vec::new();
    while let Ok(event) = bus.try_recv() {
        if let Event::PermissionReplied { request_id, .. } = event {
            ids.push(request_id);
        }
    }
    ids
}

/// A test App for the card session, its answer clock frozen.
fn card_app() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some(SESSION.to_string());
    app.advance_permission_clock_for_tests(std::time::Duration::ZERO);
    app
}

/// Draw the front request and move the frozen clock past its answer delay.
fn wait_shown(app: &mut App) {
    app.note_permission_front();
    app.advance_permission_clock_for_tests(PERMISSION_ANSWER_DELAY);
}

#[tokio::test]
async fn test_permission_card_answers_its_own_front_request() {
    let mut app = card_app();
    let mut bus = app.event_bus.subscribe();
    request(&mut app, "card-1").await;
    wait_shown(&mut app);

    assert!(app.answer_permission_request("card-1", PermissionDecision::Once));
    assert_eq!(replies(&mut bus), vec!["card-1"]);
}

#[tokio::test]
async fn test_permission_card_for_a_request_behind_the_front_one_does_nothing() {
    let mut app = card_app();
    let mut bus = app.event_bus.subscribe();
    request(&mut app, "card-front").await;
    request(&mut app, "card-behind").await;
    wait_shown(&mut app);

    assert!(!app.answer_permission_request("card-behind", PermissionDecision::Deny));
    assert!(
        replies(&mut bus).is_empty(),
        "the front request stays pending"
    );
    assert_eq!(app.session.permission_queue.len(), 2);
}

#[tokio::test]
async fn test_permission_card_before_the_answer_delay_does_nothing() {
    let mut app = card_app();
    let mut bus = app.event_bus.subscribe();
    request(&mut app, "card-early").await;
    app.note_permission_front();

    assert!(!app.answer_permission_request("card-early", PermissionDecision::Always));
    // `assert_eq!`, not `assert!(..is_empty())`: the lint refuses the latter, and
    // an equality check also prints what was published if an early answer leaks.
    assert_eq!(
        replies(&mut bus),
        Vec::<String>::new(),
        "an answer before the delay publishes nothing"
    );
}
