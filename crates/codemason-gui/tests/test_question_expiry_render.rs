//! Tests for what an expiry draws, in the transcript of the session that asked
//! (spec `userquestion` FR-026, FR-028, FR-031, NFR-005).
//!
//! A question that expired is no longer pending, so its widget must be gone and
//! its settled record drawn in its place - with the outcome the sweep recorded,
//! `timed out` for an option question that answered its default and `dismissed`
//! for a free-text one that published the dismissal (FR-028). Two questions that
//! expire independently produce two records, and an expired question belonging
//! to another session is drawn nowhere here (FR-025, FR-026).
//!
//! The sweep itself is app-core's (`App::poll_question_expiry` /
//! `poll_background_sessions`); these tests run the real one against a deadline
//! already in the past, so nothing sleeps and no clock is faked.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::{
    App, PendingQuestion, QuestionOutcome, QuestionRequest, SessionView,
};
use codemason_gui::palette::palette_for;
use codemason_gui::panels::messages::MessagesView;
use codemason_gui::panels::question_widget::{DISMISS, QUESTION_SETTLED_LABEL, SELECT_OPTION};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// The focused session's id.
const FOCUSED: &str = "session-expiry-draw-focused";

/// The parked (background) session's id.
const PARKED: &str = "session-expiry-draw-parked";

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

/// An App whose focused session is [`FOCUSED`] with nothing pending.
fn app() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some(FOCUSED.to_string());
    app
}

/// A question for `session`: `id`, its text, its options (free text when empty)
/// and its deadline.
fn question(
    session: &str,
    id: &str,
    text: &str,
    options: &[&str],
    expire_at_ms: Option<u64>,
) -> PendingQuestion {
    PendingQuestion::new(QuestionRequest {
        id: id.to_string(),
        session_id: session.to_string(),
        question: text.to_string(),
        options: options.iter().map(|o| (*o).to_string()).collect(),
        default_index: (!options.is_empty()).then_some(0),
        expire_at_ms,
        secret: false,
    })
}

/// A view for `session` holding `questions`, parked as the most recently focused
/// background session.
fn park(app: &mut App, session: &str, questions: Vec<PendingQuestion>) {
    let mut view = SessionView::new(
        app.session.agent_name.clone(),
        app.session.agent_info.clone(),
        app.session.current_agent_index,
    );
    view.session_id = Some(session.to_string());
    view.questions = questions;
    app.background.insert_front(view);
}

#[tokio::test]
async fn test_an_expiry_draws_the_settled_record_and_never_the_widget() {
    // An option question and a free-text one, both already past their deadline
    // when the frame runs. One sweep settles both, each to its own kind of
    // reply (FR-028, FR-031).
    let mut app = app();
    app.session.questions.push(question(
        FOCUSED,
        "q-options",
        "Which framework?",
        &["pytest", "jest"],
        Some(1),
    ));
    app.session.questions.push(question(
        FOCUSED,
        "q-free-text",
        "What release name?",
        &[],
        Some(2),
    ));
    app.poll_question_expiry();
    assert!(
        app.session.questions.is_empty(),
        "both questions expired, so the render checks below are not vacuous"
    );
    let mut harness = harness(app);
    harness.run();

    // Neither is drawn as pending any more, and neither offers a control.
    assert_eq!(harness.state().view.question_count(), 0);
    assert!(harness.query_by_label(SELECT_OPTION).is_none());
    assert!(harness.query_by_label(DISMISS).is_none());

    // Both records are drawn, in the order the questions settled.
    assert_eq!(harness.state().view.settled_question_count(), 2);
    assert_eq!(
        harness.state().view.settled_question_request_ids(),
        vec!["q-options".to_string(), "q-free-text".to_string()]
    );
    // One kicker line per record, so the reader can tell the two apart.
    assert_eq!(
        harness
            .query_all_by_label_contains(QUESTION_SETTLED_LABEL)
            .count(),
        2,
        "each expired question has its own settled record"
    );
    harness.get_by_label_contains("Which framework?");
    harness.get_by_label_contains("What release name?");

    // Each names its own answer and its own outcome: the option question
    // defaulted, the free-text one was dismissed.
    harness.get_by_label_contains("Answer: pytest");
    harness.get_by_label_contains("[User dismissed question]");
    harness.get_by_label("timed out");
    harness.get_by_label("dismissed");

    // The record replaced the widget in the entry list too, so nothing draws it
    // as pending on a later frame (FR-030).
    assert!(
        !harness
            .state()
            .view
            .question_request_ids()
            .contains(&"q-options".to_string()),
        "it is no longer a pending entry"
    );
}

#[tokio::test]
async fn test_two_questions_expiring_independently_leave_two_records() {
    // The first question's deadline has passed, the second's has not. One sweep
    // settles the first only, and the frame draws one record beside one widget
    // (FR-031).
    let now = codemason_app_core::text_utils::now_unix_ms();
    let mut app = app();
    app.session.questions.push(question(
        FOCUSED,
        "q-due",
        "Already due?",
        &["first", "second"],
        Some(1),
    ));
    app.session.questions.push(question(
        FOCUSED,
        "q-later",
        "Not due yet?",
        &["third", "fourth"],
        Some(now + 600_000),
    ));
    app.poll_question_expiry();

    let mut harness = harness(app);
    harness.run();

    assert_eq!(
        harness.state().view.question_request_ids(),
        vec!["q-later"],
        "the question that is not due keeps its widget"
    );
    assert_eq!(
        harness.state().view.settled_question_request_ids(),
        vec!["q-due"],
        "the due question is drawn from its record"
    );
    harness.get_by_label_contains("Already due?");
    harness.get_by_label_contains("Not due yet?");
    harness.get_by_label_contains("Answer: first");

    // The surviving question is still answerable: it kept its own state, so an
    // expiry beside it disables and removes nothing.
    harness.get_by_label(SELECT_OPTION);
    harness.get_by_label(DISMISS);
}

#[tokio::test]
async fn test_a_parked_sessions_expired_question_is_drawn_nowhere_here() {
    // The parked session's question is due; the focused session's is not. The
    // background pass settles the parked one, and this transcript draws neither
    // its widget nor its record: an expiry belongs to the session that asked it
    // (FR-025, FR-026).
    let now = codemason_app_core::text_utils::now_unix_ms();
    let mut app = app();
    app.session.questions.push(question(
        FOCUSED,
        "q-focused",
        "Focused question?",
        &["a"],
        Some(now + 600_000),
    ));
    park(
        &mut app,
        PARKED,
        vec![question(
            PARKED,
            "q-parked",
            "Parked question?",
            &[],
            Some(1),
        )],
    );

    app.poll_background_sessions().await;

    let parked = app
        .background
        .iter()
        .find(|v| v.session_id.as_deref() == Some(PARKED))
        .expect("the parked view");
    assert!(
        parked.questions.is_empty(),
        "the parked question expired, so the render checks below are not vacuous"
    );
    assert_eq!(
        parked.settled_question("q-parked").map(|r| r.outcome),
        Some(QuestionOutcome::Dismissed),
        "and its record stayed with the session that asked"
    );

    let mut harness = harness(app);
    harness.run();

    assert_eq!(
        harness.state().view.question_request_ids(),
        vec!["q-focused"],
        "only the focused session's question is drawn"
    );
    assert_eq!(
        harness.state().view.settled_question_count(),
        0,
        "another session's expired record is never drawn here"
    );
    assert!(
        harness
            .query_by_label_contains("Parked question?")
            .is_none(),
        "and the question never appears either"
    );
}
