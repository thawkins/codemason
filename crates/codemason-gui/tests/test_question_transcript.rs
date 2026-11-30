//! Tests for pending question blocks in the transcript (spec `userquestion`
//! FR-001, FR-013, FR-022).
//!
//! A pending question of the focused session is appended to the transcript
//! after its messages, one entry per question in arrival order, and drawn
//! where it sits in that order. A question that is no longer pending loses
//! its entry, and a question belonging to another session is never drawn in
//! the focused session's transcript. What each entry draws is
//! `test_question_widget`'s and `test_question_settled`'s subject; these tests
//! assert on the entries and their order.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::message::Message;
use codemason_app_core::app::{App, PendingQuestion, QuestionRequest};
use codemason_gui::palette::palette_for;
use codemason_gui::panels::messages::MessagesView;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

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

/// A pending question for the focused session: `id`, its question text and
/// its options (free text when empty).
fn question(id: &str, text: &str, options: &[&str]) -> PendingQuestion {
    PendingQuestion::new(QuestionRequest {
        id: id.to_string(),
        session_id: "s1".to_string(),
        question: text.to_string(),
        options: options.iter().map(|o| (*o).to_string()).collect(),
        default_index: (!options.is_empty()).then_some(0),
        expire_at_ms: None,
        secret: false,
    })
}

#[tokio::test]
async fn test_pending_question_is_appended_after_the_messages() {
    let mut app = support::make_app();
    app.session.messages = vec![
        Message::user_text("s1", "message one"),
        Message::assistant_text("s1", "message two"),
    ];
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut harness = harness(app);
    harness.run();

    assert_eq!(harness.state().view.question_count(), 1);
    assert_eq!(
        harness.state().view.question_request_ids(),
        vec!["q-1".to_string()]
    );
    // The question is a transcript block, not a message: the message heights
    // cover exactly the two messages.
    assert_eq!(harness.state().view.message_heights().len(), 2);
    harness.get_by_label_contains("Which framework?");

    // It is drawn below the last message, after its text.
    let last_message = harness.get_by_label_contains("message two").rect();
    let widget = harness.get_by_label_contains("Which framework?").rect();
    assert!(
        widget.top() >= last_message.bottom(),
        "the widget at {} is not below the last message ending at {}",
        widget.top(),
        last_message.bottom()
    );
}

#[tokio::test]
async fn test_pending_questions_are_drawn_in_arrival_order() {
    let mut app = support::make_app();
    app.session.messages = vec![Message::assistant_text("s1", "message")];
    // Two queued questions: both render, first in arrival order (FR-013,
    // FR-022 - either can be answered, so neither replaces the other).
    app.session.questions = vec![
        question("q-first", "First question?", &["a", "b"]),
        question("q-second", "Second question?", &[]),
    ];
    let mut harness = harness(app);
    harness.run();

    assert_eq!(harness.state().view.question_count(), 2);
    assert_eq!(
        harness.state().view.question_request_ids(),
        vec!["q-first".to_string(), "q-second".to_string()]
    );
    let first = harness.get_by_label_contains("First question?").rect();
    let second = harness.get_by_label_contains("Second question?").rect();
    assert!(
        second.top() >= first.bottom(),
        "the second question at {} is not below the first ending at {}",
        second.top(),
        first.bottom()
    );
}

#[tokio::test]
async fn test_a_settled_question_drops_its_widget_on_the_next_frame() {
    let mut app = support::make_app();
    app.session.messages = vec![Message::assistant_text("s1", "message")];
    app.session
        .questions
        .push(question("q-1", "Still asked?", &["yes", "no"]));
    let mut harness = harness(app);
    harness.run();
    assert_eq!(harness.state().view.question_count(), 1);

    // The question settles elsewhere (answered, dismissed or timed out) and
    // leaves the session's pending list.
    harness.state_mut().app.session.questions.clear();
    harness.run();

    assert_eq!(harness.state().view.question_count(), 0);
    assert_eq!(
        harness.state().view.question_request_ids(),
        Vec::<String>::new()
    );
    assert!(
        harness.query_by_label_contains("Still asked?").is_none(),
        "a settled question's widget must not be drawn"
    );
    // No record was left behind here (the question simply left the list), so
    // nothing about it is drawn and the transcript is intact.
    harness.get_by_label_contains("message");
}

#[tokio::test]
async fn test_another_sessions_question_is_not_drawn_in_the_focused_transcript() {
    let mut app = support::make_app();
    app.session.messages = vec![Message::assistant_text("s1", "focused message")];
    // A background session holds the question; the focused session does not.
    let mut background = codemason_app_core::app::SessionView::new(
        app.session.agent_name.clone(),
        app.session.agent_info.clone(),
        app.session.current_agent_index,
    );
    background.session_id = Some("s2".to_string());
    background
        .questions
        .push(question("q-other", "Other session question?", &["x", "y"]));
    app.background.insert_front(background);

    let mut harness = harness(app);
    harness.run();

    assert_eq!(harness.state().view.question_count(), 0);
    assert!(
        harness
            .query_by_label_contains("Other session question?")
            .is_none(),
        "a question from another session must not be drawn here (FR-025)"
    );
    harness.get_by_label_contains("focused message");
}

#[tokio::test]
async fn test_a_pending_question_makes_the_session_not_empty() {
    let mut app = support::make_app();
    app.session
        .questions
        .push(question("q-1", "Which target?", &["src", "tests"]));

    // The welcome block must not be drawn over the widget (FR-001).
    assert!(!codemason_gui::panels::empty_state::is_empty_session(&app));

    let mut harness = harness(app);
    harness.run();
    assert_eq!(harness.state().view.question_count(), 1);
    harness.get_by_label_contains("Which target?");
}

#[tokio::test]
async fn test_the_question_entry_keeps_its_height_while_it_stays_pending() {
    let mut app = support::make_app();
    app.session.messages = vec![Message::assistant_text("s1", "message")];
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut harness = harness(app);
    harness.run();
    let settled = harness.state().view.question_heights();
    assert_eq!(settled.len(), 1, "one question widget");

    // Another frame with the same question: the measured height is reused,
    // so the widget does not jump while it is on screen.
    harness.run();
    assert_eq!(harness.state().view.question_heights(), settled);
}

#[tokio::test]
async fn test_a_message_evicted_from_the_front_keeps_the_question_widget() {
    let mut app = support::make_app();
    app.session.messages = (0..3)
        .map(|i| Message::assistant_text("s1", format!("message {i}")))
        .collect();
    app.session
        .questions
        .push(question("q-1", "Survives eviction?", &["yes"]));
    let mut harness = harness(app);
    harness.run();
    assert_eq!(harness.state().view.question_count(), 1);

    // The core evicts the oldest message; the pending question is untouched.
    harness.state_mut().app.session.messages.remove(0);
    harness.run();

    assert_eq!(harness.state().view.message_heights().len(), 2);
    assert_eq!(harness.state().view.question_count(), 1);
    harness.get_by_label_contains("Survives eviction?");
}
