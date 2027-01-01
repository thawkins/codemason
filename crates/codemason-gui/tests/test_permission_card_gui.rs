//! Tests for a permission request's card in the transcript.
//!
//! A request of the focused session is anchored to the message the transcript
//! last held when it arrived (app-core stamps the anchor in its metadata), so
//! its card is drawn directly after that message rather than at the end of the
//! reply it is answered in. The card is not a message: it never enters
//! `message_heights`, and it leaves the transcript the moment its request is
//! answered. What the card draws and how an answer reaches app-core are
//! `test_permission_block`'s and `answer_permission_request`'s subject; these
//! tests assert that the card appears at all and where it appears.

// Layout values are compared exactly on purpose: the drawing is deterministic,
// and a tolerance would hide an off-by-a-fraction drift.
#![allow(clippy::float_cmp)]

#[path = "support/mod.rs"]
mod support;

use codemason_agent::message::Message;
use codemason_agent::permission::PermissionRequest;
use codemason_app_core::app::App;
use codemason_gui::palette::palette_for;
use codemason_gui::panels::messages::MessagesView;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use std::time::Duration;

/// The app plus the view under test, as one kittest state.
struct State {
    app: App,
    view: MessagesView,
}

/// A harness 800 x 600 points that draws only the transcript.
fn harness(app: App) -> Harness<'static, State> {
    Harness::builder()
        .with_size(egui::vec2(800.0, 600.0))
        .with_max_steps(64)
        .build_ui_state(
            |ui, state: &mut State| {
                let palette = palette_for(&state.app, ui.ctx());
                state.view.show(ui, &mut state.app, &palette);
            },
            State {
                app,
                view: MessagesView::default(),
            },
        )
}

/// The messages this file builds, with stable ids the anchors can name.
fn messages(prefix: &str, texts: &[&str]) -> Vec<Message> {
    texts
        .iter()
        .enumerate()
        .map(|(i, text)| {
            let mut msg = Message::assistant_text("s1", *text);
            msg.id = format!("{prefix}-{i}");
            msg
        })
        .collect()
}

/// A permission request of the focused session, anchored after the message
/// `anchor`; `None` leaves it without one, which draws it at the top.
fn request_at(id: &str, permission: &str, detail: &str, anchor: Option<&str>) -> PermissionRequest {
    PermissionRequest {
        id: id.to_string(),
        session_id: "s1".to_string(),
        permission: permission.to_string(),
        patterns: vec![detail.to_string()],
        metadata: match anchor {
            Some(anchor) => serde_json::json!({ "anchor": anchor }),
            None => serde_json::json!({}),
        },
        tool_call_id: None,
    }
}

#[tokio::test]
async fn test_a_permission_card_is_drawn_after_the_message_it_arrived_after() {
    let mut app = support::make_app();
    app.session.messages = messages("m", &["message one", "message two", "message three"]);
    app.session
        .permission_queue
        .push_back(request_at("p-1", "bash", "cargo test", Some("m-0")));
    let mut harness = harness(app);
    harness.run();

    assert_eq!(
        harness.state().view.permission_count(),
        1,
        "a queued request is drawn as one card"
    );
    // The card is a transcript block, not a message.
    assert_eq!(harness.state().view.message_heights().len(), 3);

    let asked_in = harness.get_by_label_contains("message one").rect();
    let card = harness.get_by_label_contains("Permission required").rect();
    let after = harness.get_by_label_contains("message two").rect();
    assert!(
        card.top() >= asked_in.bottom(),
        "the card at {} is not below the message it arrived after, ending at {}",
        card.top(),
        asked_in.bottom()
    );
    assert!(
        after.top() >= card.bottom(),
        "message two at {} is not below the card ending at {} - the card is not \
         anchored where the request was asked",
        after.top(),
        card.bottom()
    );
}

#[tokio::test]
async fn test_only_the_front_permission_card_can_be_answered() {
    // Two requests are queued: both are drawn, because both were asked here, but
    // app-core answers only the front one. A card behind it must say so by being
    // disabled rather than by accepting a click that does nothing.
    let mut app = support::make_app();
    app.session.messages = messages("m", &["message one"]);
    app.session.permission_queue.push_back(request_at(
        "p-front",
        "bash",
        "cargo test",
        Some("m-0"),
    ));
    app.session.permission_queue.push_back(request_at(
        "p-behind",
        "bash",
        "cargo build",
        Some("m-0"),
    ));
    let mut harness = harness(app);
    harness.run();

    assert_eq!(harness.state().view.permission_count(), 2);
    assert_eq!(
        harness.state().view.permission_answerable_flags(),
        vec![false, false],
        "neither card answers before the front one's delay has passed"
    );

    // Past the delay the front request may be answered, and only it.
    harness
        .state_mut()
        .app
        .advance_permission_clock_for_tests(Duration::from_secs(1));
    harness.run();
    assert_eq!(
        harness.state().view.permission_answerable_flags(),
        vec![true, false],
        "the card behind the front request waits its turn"
    );
}

#[tokio::test]
async fn test_an_answered_permission_request_loses_its_card() {
    let mut app = support::make_app();
    app.session.messages = messages("m", &["message one"]);
    app.session
        .permission_queue
        .push_back(request_at("p-1", "bash", "cargo test", Some("m-0")));
    let mut harness = harness(app);
    harness.run();
    assert_eq!(harness.state().view.permission_count(), 1);

    // The request is answered elsewhere or withdrawn: the queue no longer holds
    // it, so the next frame draws no card for it.
    harness.state_mut().app.session.permission_queue.clear();
    harness.run();
    assert_eq!(
        harness.state().view.permission_count(),
        0,
        "a request that is no longer pending has no card"
    );
}

#[tokio::test]
async fn test_a_permission_request_without_an_anchor_is_drawn_at_the_top() {
    let mut app = support::make_app();
    app.session.messages = messages("m", &["message one", "message two"]);
    app.session
        .permission_queue
        .push_back(request_at("p-1", "bash", "cargo test", None));
    let mut harness = harness(app);
    harness.run();

    assert_eq!(harness.state().view.permission_count(), 1);
    let card = harness.get_by_label_contains("Permission required").rect();
    let first = harness.get_by_label_contains("message one").rect();
    assert!(
        card.bottom() <= first.top(),
        "a card with no anchor is drawn above the transcript, not after it"
    );
}
