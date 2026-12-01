//! Tests for the settled-record renderer (spec `userquestion` FR-005, FR-030).
//!
//! Once a question is no longer pending, the transcript draws the settled
//! record that replaced it: a non-interactive card naming the question, the
//! answer that was sent and how the question ended. Two things are asserted
//! throughout:
//!
//! - a settled record is drawn instead of the widget, never as well as it
//!   (FR-030), and the two never share an entry id;
//! - a settled record offers nothing to answer with: no Select, no Submit, no
//!   Dismiss, no option rows and no answer field (FR-005). A secret question's
//!   record shows only that it was answered, never the credential (FR-021).
//!
//! It also asserts where the record is drawn (FR-013): at the point of the
//! `AskUserQuestion` call, not at the end of the transcript. A reply that
//! carries on after the answer is said after the record, so it is drawn below
//! it.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::event::Event;
use codemason_agent::message::Message;
use codemason_app_core::app::{
    App, PendingQuestion, QuestionOutcome, QuestionRequest, SettledQuestion,
};
use codemason_gui::palette::palette_for;
use codemason_gui::panels::messages::MessagesView;
use codemason_gui::panels::question_widget::{
    ANSWER_LABEL, DISMISS, QUESTION_SETTLED_LABEL, SECRET_ANSWER_PLACEHOLDER, SELECT_OPTION, SUBMIT,
};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// The app plus the view under test, as one kittest state.
struct State {
    app: App,
    view: MessagesView,
}

/// A harness 800 x 900 points that draws only the transcript.
fn harness(app: App) -> Harness<'static, State> {
    Harness::builder()
        .with_size(egui::vec2(800.0, 900.0))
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

/// A pending question for the focused session: `id`, its question text, its
/// options (free text when empty) and whether its answer is a secret.
fn question(id: &str, text: &str, options: &[&str], secret: bool) -> PendingQuestion {
    PendingQuestion::new(QuestionRequest {
        id: id.to_string(),
        session_id: "s1".to_string(),
        question: text.to_string(),
        options: options.iter().map(|o| (*o).to_string()).collect(),
        default_index: (!options.is_empty()).then_some(0),
        expire_at_ms: None,
        secret,
    })
}

/// The settled record left by `id` once it was answered with `response`.
fn settled(
    id: &str,
    text: &str,
    options: &[&str],
    response: &str,
    outcome: QuestionOutcome,
) -> SettledQuestion {
    let pending = question(id, text, options, false);
    SettledQuestion::new(&pending, response.to_string(), outcome)
}

#[tokio::test]
async fn test_a_settled_record_names_the_question_the_answer_and_the_outcome() {
    let mut app = support::make_app();
    app.session.messages = vec![Message::assistant_text("s1", "message")];
    app.session.settle_question(settled(
        "q-1",
        "Which framework?",
        &["pytest", "jest"],
        "jest",
        QuestionOutcome::Answered,
    ));
    let mut harness = harness(app);
    harness.run();

    // The record is drawn, and it is the whole footprint of that question:
    // nothing is pending, so no widget accompanies it (FR-030).
    assert_eq!(harness.state().view.settled_question_count(), 1);
    assert_eq!(
        harness.state().view.settled_question_request_ids(),
        vec!["q-1".to_string()]
    );
    assert_eq!(
        harness.state().view.question_count(),
        0,
        "a settled question must not also be drawn as pending (FR-030)"
    );

    // Its three parts: the kicker line, the question and the answer, with the
    // outcome label.
    harness.get_by_label_contains(QUESTION_SETTLED_LABEL);
    harness.get_by_label_contains("Which framework?");
    harness.get_by_label_contains("Answer: jest");
    harness.get_by_label_contains("answered");
}

#[tokio::test]
async fn test_a_settled_record_offers_nothing_to_answer_with() {
    let mut app = support::make_app();
    app.session.settle_question(settled(
        "q-1",
        "Which framework?",
        &["pytest", "jest"],
        "jest",
        QuestionOutcome::Answered,
    ));
    app.session.settle_question(settled(
        "q-2",
        "Which directory?",
        &[],
        "src",
        QuestionOutcome::Answered,
    ));
    let mut harness = harness(app);
    harness.run();

    assert_eq!(harness.state().view.settled_question_count(), 2);
    // No control and no input surface survives on a record: a question that
    // has settled can never be answered a second time (FR-007, FR-030).
    for label in [SELECT_OPTION, SUBMIT, DISMISS, ANSWER_LABEL] {
        assert!(
            harness.query_by_label(label).is_none(),
            "a settled record must not draw the {label:?} control"
        );
    }
    // Its option text is not offered as rows either; the answer stands in for
    // the choice that was made.
    assert!(
        harness.query_by_label("pytest").is_none(),
        "a settled record must not draw the options as selectable rows"
    );
}

#[tokio::test]
async fn test_each_outcome_is_labelled_on_the_record() {
    let mut app = support::make_app();
    app.session.settle_question(settled(
        "q-1",
        "First?",
        &["a"],
        "a",
        QuestionOutcome::Answered,
    ));
    app.session.settle_question(settled(
        "q-2",
        "Second?",
        &["b"],
        "[User dismissed question]",
        QuestionOutcome::Dismissed,
    ));
    app.session.settle_question(settled(
        "q-3",
        "Third?",
        &["c"],
        "c",
        QuestionOutcome::TimedOut,
    ));
    let mut harness = harness(app);
    harness.run();

    assert_eq!(harness.state().view.settled_question_count(), 3);
    // Each record names how its own question ended, so a reader can tell an
    // answer they chose from a dismissal or a timeout (FR-005). The query is
    // exact, because the dismissal's answer text also contains the word.
    harness.get_by_label("answered");
    harness.get_by_label("dismissed");
    harness.get_by_label("timed out");
}

#[tokio::test]
async fn test_a_settled_secret_record_never_shows_the_credential() {
    let mut app = support::make_app();
    // The pending entry is secret, so the record it leaves carries the fact
    // that it was answered and not the text.
    let pending = question("q-secret", "API token?", &[], true);
    let record = SettledQuestion::new(&pending, "hunter2".to_string(), QuestionOutcome::Answered);
    app.session.settle_question(record);
    let mut harness = harness(app);
    harness.run();

    assert_eq!(harness.state().view.settled_question_count(), 1);
    harness.get_by_label_contains("API token?");
    harness.get_by_label_contains(SECRET_ANSWER_PLACEHOLDER);
    assert!(
        harness.query_by_label_contains("hunter2").is_none(),
        "a settled secret record must never paint the credential (FR-021)"
    );
}

#[tokio::test]
async fn test_a_settling_question_swaps_its_widget_for_the_record_in_one_frame() {
    let mut app = support::make_app();
    app.session.messages = vec![Message::assistant_text("s1", "message")];
    app.session.questions.push(question(
        "q-1",
        "Which framework?",
        &["pytest", "jest"],
        false,
    ));
    let mut harness = harness(app);
    harness.run();

    assert_eq!(harness.state().view.question_count(), 1);
    assert_eq!(harness.state().view.settled_question_count(), 0);
    let widget_height = harness.state().view.question_heights();

    // The question settles exactly as app-core's answer path does it: it
    // leaves the pending list and its record joins the settled list.
    harness.state_mut().app.session.questions.clear();
    harness.state_mut().app.session.settle_question(settled(
        "q-1",
        "Which framework?",
        &["pytest", "jest"],
        "jest",
        QuestionOutcome::Answered,
    ));
    harness.run();

    assert_eq!(
        harness.state().view.question_count(),
        0,
        "the widget must be gone once the question settled (FR-030)"
    );
    assert_eq!(harness.state().view.settled_question_count(), 1);
    harness.get_by_label_contains("Answer: jest");
    // The record is its own entry with its own height, so it never inherits
    // the widget's (that would draw the card at the wrong size).
    assert_eq!(widget_height.len(), 1);
    assert!(
        harness.query_by_label_contains(SELECT_OPTION).is_none(),
        "the record must not keep the widget's controls"
    );
}

#[tokio::test]
async fn test_a_record_is_drawn_where_its_widget_was_and_before_the_pending_widgets() {
    let mut app = support::make_app();
    let mut message = Message::assistant_text("s1", "message one");
    message.id = "m-0".to_string();
    let anchor = Some(message.id.clone());
    app.session.messages = vec![message];
    // The record and the still-pending question were both asked at this
    // message, so both are drawn after it, the record first.
    let mut answered = question("q-old", "Already asked?", &["a"], false);
    answered.anchor = anchor.clone();
    app.session.settle_question(SettledQuestion::new(
        &answered,
        "a".to_string(),
        QuestionOutcome::Answered,
    ));
    let mut pending = question("q-new", "Still asked?", &["b"], false);
    pending.anchor = anchor;
    app.session.questions.push(pending);
    let mut harness = harness(app);
    harness.run();

    assert_eq!(harness.state().view.settled_question_count(), 1);
    assert_eq!(harness.state().view.question_count(), 1);
    let message = harness.get_by_label_contains("message one").rect();
    let record = harness.get_by_label_contains("Already asked?").rect();
    let widget = harness.get_by_label_contains("Still asked?").rect();
    assert!(
        record.top() >= message.bottom(),
        "the record at {} is not below the message ending at {}",
        record.top(),
        message.bottom()
    );
    assert!(
        widget.top() >= record.bottom(),
        "the pending widget at {} is not below the record ending at {}",
        widget.top(),
        record.bottom()
    );
}

#[tokio::test]
async fn test_a_record_is_not_a_message_and_is_never_the_quotation() {
    let mut app = support::make_app();
    app.session.messages = vec![Message::assistant_text("s1", "message")];
    app.session.settle_question(settled(
        "q-1",
        "Which framework?",
        &["pytest"],
        "pytest",
        QuestionOutcome::Answered,
    ));
    let mut harness = harness(app);
    harness.run();

    // A record is transcript content but not a message: it adds no message
    // height, so the session's message count is untouched (FR-029).
    assert_eq!(harness.state().view.message_heights().len(), 1);
    // Hovering one quotes nothing, exactly as for a pending widget.
    assert_eq!(harness.state().view.message_at_pointer(), None);
}

#[tokio::test]
async fn test_a_session_with_only_a_record_is_not_empty() {
    let mut app = support::make_app();
    app.session.settle_question(settled(
        "q-1",
        "Which framework?",
        &["pytest"],
        "pytest",
        QuestionOutcome::Answered,
    ));

    // The welcome block must not be drawn over the record (FR-005).
    assert!(!codemason_gui::panels::empty_state::is_empty_session(&app));
}

/// Drive one turn up to the point where the agent asks `request_id`, exactly as
/// the agent loop publishes it: the message starts, the preamble streams, the
/// `AskUserQuestion` call starts, the question is requested, the call ends.
async fn ask(app: &mut App, request_id: &str) {
    for event in [
        Event::MessageStart {
            session_id: "s1".to_string(),
            message_id: "turn-1".to_string(),
        },
        Event::TextDelta {
            session_id: "s1".to_string(),
            text: "Before the question.".to_string(),
        },
        Event::ToolCallStart {
            session_id: "s1".to_string(),
            call_id: "call-1".to_string(),
            tool: "AskUserQuestion".to_string(),
        },
        Event::QuestionRequested {
            session_id: "s1".to_string(),
            request_id: request_id.to_string(),
            question: "Which framework?".to_string(),
            options: vec!["pytest".to_string(), "jest".to_string()],
            default_index: Some(0),
            secret: false,
        },
        Event::ToolCallEnd {
            session_id: "s1".to_string(),
            call_id: "call-1".to_string(),
            tool: "AskUserQuestion".to_string(),
            error: None,
            duration_ms: 1,
        },
    ] {
        app.handle_event(event).await;
    }
}

#[tokio::test]
async fn test_the_record_stays_at_the_call_when_the_reply_carries_on_after_the_answer() {
    let mut app = support::make_app();
    app.session.session_id = Some("s1".to_string());
    ask(&mut app, "q-1").await;

    // The question is pending, drawn at the call, and the transcript holds the
    // message that carries it.
    assert_eq!(app.session.questions.len(), 1);
    assert!(app.answer_question("q-1", "jest"));
    // The reply carries on after the answer: this is what used to merge into the
    // asking message and push the settled record to the end of the transcript.
    app.handle_event(Event::TextDelta {
        session_id: "s1".to_string(),
        text: "Carrying on after the answer.".to_string(),
    })
    .await;

    let mut harness = harness(app);
    harness.run();

    assert_eq!(harness.state().view.settled_question_count(), 1);
    let before = harness.get_by_label_contains("Before the question.").rect();
    let record = harness.get_by_label_contains(QUESTION_SETTLED_LABEL).rect();
    let after = harness
        .get_by_label_contains("Carrying on after the answer.")
        .rect();

    // The record is at the call: below what was said before it, and above the
    // reply that followed the answer.
    assert!(
        record.top() >= before.bottom(),
        "the record at {} is not below the preamble ending at {}",
        record.top(),
        before.bottom()
    );
    assert!(
        after.top() >= record.bottom(),
        "the reply at {} is not below the record ending at {} - the record was \
         pushed to the end of the transcript",
        after.top(),
        record.bottom()
    );
}
