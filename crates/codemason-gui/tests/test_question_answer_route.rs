//! Tests for `BlockAction::Answer` / `BlockAction::Dismiss` and their routing
//! through `MessagesView::apply_actions` (spec `userquestion` FR-008, FR-009,
//! FR-011).
//!
//! The widget only reports what the reader asked for; the transcript view
//! publishes it on the same frame through app-core's single answer path. These
//! tests assert on what that routing does to the app: exactly one
//! `QuestionAnswered` for the request the widget belonged to, the question gone
//! from its pending list, and its settled record drawn in its place on the very
//! next frame - never a second answer for a request that already settled.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::event::Event;
use codemason_app_core::app::{
    App, Attention, PendingQuestion, QuestionOutcome, QuestionRequest, SessionView,
};
use codemason_gui::palette::palette_for;
use codemason_gui::panels::messages::MessagesView;
use codemason_gui::panels::question_widget::{ANSWER_LABEL, DISMISS, SELECT_OPTION, SUBMIT};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// The focused session's id.
const SESSION: &str = "session-route";

/// A parked (background) session's id.
const PARKED: &str = "session-route-parked";

/// The app plus the view under test, as one kittest state.
struct State {
    app: App,
    view: MessagesView,
}

/// A harness 800 x 900 points that draws the transcript and, as the shell
/// does, applies its actions afterwards.
fn harness(app: App) -> Harness<'static, State> {
    Harness::builder()
        .with_size(egui::vec2(800.0, 900.0))
        .with_max_steps(64)
        .build_ui_state(
            |ui, state: &mut State| {
                let palette = palette_for(&state.app, ui.ctx());
                state.view.show(ui, &mut state.app, &palette);
                state.view.apply_actions(ui.ctx(), &mut state.app);
            },
            State {
                app,
                view: MessagesView::default(),
            },
        )
}

/// A pending question for `session`: `id`, its question text and its options
/// (free text when empty).
fn question_in(session: &str, id: &str, text: &str, options: &[&str]) -> PendingQuestion {
    PendingQuestion::new(QuestionRequest {
        id: id.to_string(),
        session_id: session.to_string(),
        question: text.to_string(),
        options: options.iter().map(|o| (*o).to_string()).collect(),
        default_index: (!options.is_empty()).then_some(0),
        expire_at_ms: None,
        secret: false,
    })
}

/// A pending question for the focused session.
fn question(id: &str, text: &str, options: &[&str]) -> PendingQuestion {
    question_in(SESSION, id, text, options)
}

/// An app whose focused session is [`SESSION`] with nothing pending.
fn app() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some(SESSION.to_string());
    app
}

/// Every `(session_id, request_id, response)` published so far.
fn answers(bus: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    while let Ok(event) = bus.try_recv() {
        if let Event::QuestionAnswered {
            session_id,
            request_id,
            response,
            ..
        } = event
        {
            out.push((session_id, request_id, response));
        }
    }
    out
}

/// Let the pending questions' answer delay elapse so their controls can answer
/// them (spec `userquestion` FR-018), then draw another frame.
///
/// The first frame stamps each question as drawn; the next one reads that stamp
/// against the advanced clock. Nothing sleeps.
fn wait_answerable(harness: &mut Harness<'static, State>) {
    harness.run();
    support::let_answer_delay_elapse(&mut harness.state_mut().app);
    harness.run();
}

#[tokio::test]
async fn test_select_publishes_the_answer_and_settles_the_widget_in_the_same_frame() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut bus = app.event_bus.subscribe();
    let mut harness = harness(app);
    wait_answerable(&mut harness);
    assert_eq!(harness.state().view.question_count(), 1);

    // Click the second option, then its own Select (FR-009).
    harness
        .get_by_role_and_label(Role::ListItem, "jest")
        .click();
    harness.run();
    assert!(
        answers(&mut bus).is_empty(),
        "selecting a row answers nothing on its own"
    );
    harness.get_by_label(SELECT_OPTION).click();
    harness.run();

    let state = harness.state();
    assert_eq!(
        answers(&mut bus),
        vec![(SESSION.to_string(), "q-1".to_string(), "jest".to_string())],
        "one answer, for the request the widget belonged to (FR-026)"
    );
    assert!(
        state.app.session.questions.is_empty(),
        "the question is no longer pending"
    );
    let record = state
        .app
        .session
        .settled_question("q-1")
        .expect("settled record");
    assert_eq!(record.response, "jest");
    assert_eq!(record.outcome, QuestionOutcome::Answered);
    assert_eq!(
        state.app.session.attention(),
        Attention::Idle,
        "an answered question no longer waits on the user"
    );
    // Settling swaps the widget for its record on the following frame, so the
    // reader sees what was sent (FR-030).
    harness.run();
    assert_eq!(harness.state().view.question_count(), 0);
    assert_eq!(
        harness.state().view.settled_question_request_ids(),
        vec!["q-1".to_string()]
    );
    harness.get_by_label_contains("Answer: jest");
}

#[tokio::test]
async fn test_submit_publishes_the_typed_answer_for_a_free_text_question() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "What name?", &[]));
    let mut bus = app.event_bus.subscribe();
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    let field = harness.get_by_label(ANSWER_LABEL);
    field.focus();
    field.type_text("  route-demo  ");
    harness.run();
    harness.get_by_label(SUBMIT).click();
    harness.run();

    assert_eq!(
        answers(&mut bus),
        vec![(
            SESSION.to_string(),
            "q-1".to_string(),
            "route-demo".to_string()
        )],
        "the trimmed draft is the answer (FR-009)"
    );
    assert!(harness.state().app.session.questions.is_empty());
}

#[tokio::test]
async fn test_dismiss_publishes_the_marker_and_records_a_dismissal() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut bus = app.event_bus.subscribe();
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    harness.get_by_label(DISMISS).click();
    harness.run();

    let state = harness.state();
    assert_eq!(
        answers(&mut bus),
        vec![(
            SESSION.to_string(),
            "q-1".to_string(),
            "[User dismissed question]".to_string()
        )],
        "the dismissal marker is what the waiting caller recognises (FR-011)"
    );
    assert!(state.app.session.questions.is_empty());
    assert_eq!(
        state.app.session.settled_question("q-1").map(|r| r.outcome),
        Some(QuestionOutcome::Dismissed)
    );
    harness.run();
    // The outcome badge, queried exactly: the dismissal's answer text also
    // contains the word.
    harness.get_by_label("dismissed");
}

#[tokio::test]
async fn test_answering_twice_publishes_one_answer() {
    let mut app = app();
    app.session
        .questions
        .push(question("q-1", "Which framework?", &["pytest", "jest"]));
    let mut bus = app.event_bus.subscribe();
    let mut harness = harness(app);
    wait_answerable(&mut harness);

    harness.get_by_label(SELECT_OPTION).click();
    harness.run();
    let first = answers(&mut bus);
    assert_eq!(
        first,
        vec![(SESSION.to_string(), "q-1".to_string(), "pytest".to_string())]
    );

    // The widget is gone after the settlement; a stale activation of the same
    // request (a duplicate action) finds nothing pending and publishes nothing
    // (FR-007).
    assert!(
        !harness.state_mut().app.answer_question("q-1", "pytest"),
        "a second answer is declined"
    );
    assert!(
        answers(&mut bus).is_empty(),
        "the first answer stands and nothing else is published"
    );
    assert_eq!(harness.state().app.session.settled_questions.len(), 1);
}

#[tokio::test]
async fn test_answering_one_question_leaves_the_other_pending() {
    let mut app = app();
    app.session.questions = vec![
        question("q-1", "First question?", &["one", "two"]),
        question("q-2", "Second question?", &["three", "four"]),
    ];
    let mut bus = app.event_bus.subscribe();
    let mut harness = harness(app);
    wait_answerable(&mut harness);
    assert_eq!(harness.state().view.question_count(), 2);

    // The *second* widget is answered, so the answer is attributed to that
    // widget's own request and never to whichever question happens to be first
    // in the session's list (FR-026).
    let selects: Vec<_> = harness.query_all_by_label(SELECT_OPTION).collect();
    assert_eq!(selects.len(), 2);
    selects[1].click();
    harness.run();

    let state = harness.state();
    assert_eq!(
        answers(&mut bus),
        vec![(SESSION.to_string(), "q-2".to_string(), "three".to_string())]
    );
    assert_eq!(
        state
            .app
            .session
            .questions
            .iter()
            .map(|q| q.id().to_string())
            .collect::<Vec<_>>(),
        vec!["q-1".to_string()],
        "only the answered question left the list"
    );
    harness.run();
    assert_eq!(harness.state().view.question_count(), 1);
    harness.get_by_label_contains("First question?");

    // The question still pending keeps answering for its own request.
    harness.get_by_label(SELECT_OPTION).click();
    harness.run();
    assert_eq!(
        answers(&mut bus),
        vec![(SESSION.to_string(), "q-1".to_string(), "one".to_string())],
        "each answer names its own request"
    );
    assert!(harness.state().app.session.questions.is_empty());
}

#[tokio::test]
async fn test_a_background_question_answered_from_its_own_session_keeps_its_ids() {
    // A parked session's view holds a pending question; the focused session
    // holds one too. The widget action names its request, so the answer is
    // published for the asking session and the parked view keeps the record
    // (FR-026). The transcript draws only the focused session's question, so
    // this asserts the routing itself.
    let mut app = app();
    app.session
        .questions
        .push(question("q-focus", "Here?", &["a"]));
    let mut parked = SessionView::new(
        app.session.agent_name.clone(),
        app.session.agent_info.clone(),
        app.session.current_agent_index,
    );
    parked.session_id = Some(PARKED.to_string());
    parked
        .questions
        .push(question_in(PARKED, "q-parked", "There?", &["b"]));
    app.background.insert_front(parked);
    let mut bus = app.event_bus.subscribe();
    let mut harness = harness(app);
    wait_answerable(&mut harness);
    assert_eq!(
        harness.state().view.question_request_ids(),
        vec!["q-focus".to_string()]
    );

    harness.get_by_label(SELECT_OPTION).click();
    harness.run();

    assert_eq!(
        answers(&mut bus),
        vec![(SESSION.to_string(), "q-focus".to_string(), "a".to_string())],
        "the widget's own request decides the session, not the parked list"
    );
    let state = harness.state();
    let parked = state.app.background.iter().next().expect("parked view");
    assert_eq!(
        parked.questions.iter().map(|q| q.id()).collect::<Vec<_>>(),
        vec!["q-parked"],
        "another session's question is untouched"
    );
    assert_eq!(
        parked.settled_questions.len(),
        0,
        "no record is written into a session that was not asked"
    );
}
