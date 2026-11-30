//! Tests for per-session confinement of a question and its settled record
//! (spec `userquestion` FR-013, FR-017, FR-025, FR-026, NFR-005).
//!
//! Every question belongs to the session that asked it. Answering one session's
//! question must leave every other session's question pending and must keep the
//! settled record in the session that was asked, and a refused repeat must never
//! fall through to another session's question - which is what makes "one answer
//! per request" (FR-007) and "never the focused session's id" (FR-026) hold at
//! the same time.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::event::Event;
use codemason_app_core::app::{
    App, Attention, PendingQuestion, QuestionOutcome, QuestionRequest, SessionView,
};

/// The focused session's id.
const FOCUSED: &str = "session-confinement-focused";

/// The parked (background) session's id.
const PARKED: &str = "session-confinement-parked";

/// The App with [`FOCUSED`] focused and nothing pending.
fn app() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some(FOCUSED.to_string());
    app
}

/// A pending question for `session` with `id` and `options` (free text when
/// empty).
fn pending(session: &str, id: &str, options: &[&str]) -> PendingQuestion {
    PendingQuestion::new(QuestionRequest {
        id: id.to_string(),
        session_id: session.to_string(),
        question: format!("question {id}?"),
        options: options.iter().map(|o| (*o).to_string()).collect(),
        default_index: (!options.is_empty()).then_some(0),
        expire_at_ms: None,
        secret: false,
    })
}

/// Park a view for `session` holding `question` as the most recent background
/// session.
fn park(app: &mut App, session: &str, question: PendingQuestion) {
    let mut view = SessionView::new(
        app.session.agent_name.clone(),
        app.session.agent_info.clone(),
        app.session.current_agent_index,
    );
    view.session_id = Some(session.to_string());
    view.questions.push(question);
    app.background.insert_front(view);
}

/// The parked view for [`PARKED`].
fn parked(app: &App) -> &SessionView {
    app.background
        .iter()
        .find(|v| v.session_id.as_deref() == Some(PARKED))
        .expect("the parked view")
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

#[tokio::test]
async fn test_each_session_answers_only_its_own_request() {
    let mut app = app();
    app.session
        .questions
        .push(pending(FOCUSED, "q-focused", &["yes", "no"]));
    park(&mut app, PARKED, pending(PARKED, "q-parked", &["a", "b"]));
    let mut bus = app.event_bus.subscribe();
    assert_eq!(
        app.background.waiting_count(),
        1,
        "the parked session is waiting too, so the checks below are not vacuous"
    );

    // The parked session's question is answered first: its own id is published,
    // and the focused session's question is untouched (FR-025, FR-026).
    assert!(app.answer_question("q-parked", "b"));
    assert_eq!(
        answers(&mut bus),
        vec![(PARKED.to_string(), "q-parked".to_string(), "b".to_string())]
    );
    assert_eq!(
        app.session
            .questions
            .iter()
            .map(|q| q.id())
            .collect::<Vec<_>>(),
        vec!["q-focused"],
        "the focused session's question stays pending"
    );
    assert!(
        app.session.settled_questions.is_empty(),
        "no record is written into the session that was not asked"
    );
    assert_eq!(
        parked(&app).settled_question("q-parked").map(|r| r.outcome),
        Some(QuestionOutcome::Answered),
        "its record stays in the session that kept it"
    );
    assert_eq!(
        app.session.attention(),
        Attention::Waiting,
        "the focused session still owes an answer"
    );
    assert_eq!(
        app.background.waiting_count(),
        0,
        "the parked session no longer does"
    );

    // Then the focused one: its own ids, and the parked session is unaffected.
    assert!(app.answer_question("q-focused", "yes"));
    assert_eq!(
        answers(&mut bus),
        vec![(
            FOCUSED.to_string(),
            "q-focused".to_string(),
            "yes".to_string()
        )]
    );
    assert!(app.session.questions.is_empty());
    assert_eq!(app.session.settled_questions.len(), 1);
    assert!(parked(&app).questions.is_empty());
    assert_eq!(
        parked(&app).settled_questions.len(),
        1,
        "the parked session keeps exactly its own record"
    );
}

#[tokio::test]
async fn test_a_repeated_answer_never_settles_another_sessions_question() {
    // Two sessions, one question each. Answering the parked one twice must
    // publish once and must never fall through to the focused session's
    // question, which a shared "front" slot would have done (FR-007, FR-031).
    let mut app = app();
    app.session
        .questions
        .push(pending(FOCUSED, "q-focused", &["yes"]));
    park(&mut app, PARKED, pending(PARKED, "q-parked", &["a"]));
    let mut bus = app.event_bus.subscribe();

    assert!(app.answer_question("q-parked", "a"));
    assert!(
        !app.answer_question("q-parked", "a"),
        "the repeat finds nothing pending with that id"
    );
    assert!(
        !app.dismiss_question("q-parked"),
        "nor does a dismissal for the settled request"
    );

    assert_eq!(
        answers(&mut bus),
        vec![(PARKED.to_string(), "q-parked".to_string(), "a".to_string())],
        "exactly one answer, for the request it named"
    );
    assert_eq!(
        app.session
            .questions
            .iter()
            .map(|q| q.id())
            .collect::<Vec<_>>(),
        vec!["q-focused"],
        "the focused session's question is still pending"
    );
    assert!(parked(&app).questions.is_empty());
}

#[tokio::test]
async fn test_a_settled_record_is_kept_only_by_the_session_that_was_asked() {
    let mut app = app();
    park(&mut app, PARKED, pending(PARKED, "q-parked", &["a"]));

    assert!(app.answer_question("q-parked", "a"));

    assert!(
        app.session.settled_question("q-parked").is_none(),
        "the focused session never keeps another session's record"
    );
    assert!(
        !app.session
            .settled_questions
            .iter()
            .any(|r| r.request_id == "q-parked"),
        "nor does it appear in the focused session's list"
    );
    assert_eq!(
        parked(&app)
            .settled_question("q-parked")
            .map(|r| r.question.as_str()),
        Some("question q-parked?"),
        "the record names the question it settled"
    );
}
