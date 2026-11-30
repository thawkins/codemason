//! Tests that the question answer path never panics and never indexes
//! unchecked data (spec `userquestion` NFR-004).
//!
//! NFR-004 has two clauses and both are asserted here against the real model
//! rather than by scanning the source:
//!
//! 1. an **unknown `request_id`** is a no-op - answering, dismissing or
//!    settling one publishes nothing and records nothing;
//! 2. an **out-of-range option index** is a no-op rather than a panic - a
//!    selection or a named default past the end of the option list is clamped
//!    into range, and a question whose list is empty answers nothing at all.
//!
//! The index arithmetic on this path is `PendingQuestion::clamped_selection`,
//! which reads `options.len() - 1`; a selection of `usize::MAX` against a short
//! list is what would overflow or index out of bounds if the clamp were ever
//! replaced with a plain `options[selected]`, so it is pinned directly.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::event::Event;
use codemason_app_core::app::{
    App, PendingQuestion, QuestionOutcome, QuestionRequest, SessionView,
};

/// The focused session's id.
const SESSION: &str = "session-question-no-panic";

/// The parked (background) session's id.
const PARKED: &str = "session-question-no-panic-parked";

/// The answer published when a question is dismissed.
const DISMISSED: &str = "[User dismissed question]";

/// The App with [`SESSION`] focused and nothing pending.
fn app() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some(SESSION.to_string());
    app
}

/// A pending question in `session` with `id`, `options` and the given
/// `selected_index`, bypassing [`PendingQuestion::new`] so a test can plant an
/// out-of-range selection the constructor would have clamped.
fn pending(
    session: &str,
    id: &str,
    options: &[&str],
    selected_index: usize,
    expire_at_ms: Option<u64>,
) -> PendingQuestion {
    PendingQuestion {
        request: QuestionRequest {
            id: id.to_string(),
            session_id: session.to_string(),
            question: format!("question {id}?"),
            options: options.iter().map(|o| (*o).to_string()).collect(),
            default_index: (!options.is_empty()).then_some(0),
            expire_at_ms,
            secret: false,
        },
        draft: String::new(),
        selected_index,
        shown_at: None,
        anchor: None,
    }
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
async fn test_an_unknown_request_id_is_a_no_op_on_every_answer_entry_point() {
    let mut app = app();
    let mut bus = app.event_bus.subscribe();
    // One real question, so the no-ops are not explained by an empty app.
    app.session
        .questions
        .push(pending(SESSION, "q-1", &["yes"], 0, None));

    assert!(!app.answer_question("never-asked", "yes"));
    assert!(!app.dismiss_question("never-asked"));
    assert!(!app.settle_externally_answered_question("never-asked", "yes"));

    assert_eq!(answers(&mut bus), Vec::new(), "nothing is published");
    assert!(
        app.session.settled_question("never-asked").is_none(),
        "no settled record is invented for a request that never existed"
    );
    assert_eq!(
        app.session.questions.first().map(|q| q.id()),
        Some("q-1"),
        "the real question is untouched"
    );
}

#[tokio::test]
async fn test_a_selection_past_the_end_of_the_option_list_is_clamped() {
    // `usize::MAX` is the value that would overflow `len() - 1` and index out of
    // bounds if the clamp were a plain index.
    let question = pending(
        SESSION,
        "q-1",
        &["alpha", "beta", "gamma"],
        usize::MAX,
        None,
    );

    assert_eq!(
        question.clamped_selection(),
        Some(2),
        "an out-of-range selection resolves to the last option, never out of bounds"
    );
}

#[test]
fn test_a_question_with_no_options_has_no_selection_to_index() {
    let question = pending(SESSION, "q-free", &[], usize::MAX, None);

    assert_eq!(
        question.clamped_selection(),
        None,
        "an empty option list is never indexed at all"
    );
}

#[tokio::test]
async fn test_the_expiry_sweep_settles_an_out_of_range_selection_with_the_last_option() {
    let mut app = app();
    let mut bus = app.event_bus.subscribe();
    app.session.questions.push(pending(
        SESSION,
        "q-1",
        &["alpha", "beta", "gamma"],
        usize::MAX,
        // Already past, so the sweep is due without sleeping.
        Some(1),
    ));

    app.poll_question_expiry();

    assert_eq!(
        answers(&mut bus),
        vec![(SESSION.to_string(), "q-1".to_string(), "gamma".to_string())],
        "the sweep answers the clamped last option instead of indexing past the end"
    );
    assert_eq!(
        app.session.settled_question("q-1").map(|r| r.outcome),
        Some(QuestionOutcome::TimedOut)
    );
}

#[tokio::test]
async fn test_the_expiry_sweep_dismisses_a_question_with_no_options() {
    let mut app = app();
    let mut bus = app.event_bus.subscribe();
    app.session
        .questions
        .push(pending(SESSION, "q-free", &[], 0, Some(1)));

    app.poll_question_expiry();

    assert_eq!(
        answers(&mut bus),
        vec![(
            SESSION.to_string(),
            "q-free".to_string(),
            DISMISSED.to_string()
        )],
        "a list with nothing in it defaults to the dismissal marker, not an index"
    );
}

#[tokio::test]
async fn test_an_out_of_range_named_default_is_clamped_at_creation() {
    // The tool publishes whatever index the call named; the request resolves it
    // into range so nothing downstream has to index defensively.
    let question = PendingQuestion::new(QuestionRequest {
        id: "q-1".to_string(),
        session_id: SESSION.to_string(),
        question: "question q-1?".to_string(),
        options: vec!["alpha".to_string(), "beta".to_string()],
        default_index: Some(99),
        expire_at_ms: Some(1),
        secret: false,
    });

    assert_eq!(
        question.selected_index, 1,
        "a named default past the end resolves to the last option"
    );
    assert_eq!(question.clamped_selection(), Some(1));

    let optionless = PendingQuestion::new(QuestionRequest {
        id: "q-2".to_string(),
        session_id: SESSION.to_string(),
        question: "question q-2?".to_string(),
        options: Vec::new(),
        default_index: Some(99),
        expire_at_ms: None,
        secret: false,
    });
    assert_eq!(
        optionless.clamped_selection(),
        None,
        "a named default on a question with no options has nothing to select"
    );
}

#[tokio::test]
async fn test_an_out_of_range_selection_in_a_background_session_is_clamped_too() {
    let mut app = app();
    let mut bus = app.event_bus.subscribe();
    let mut view = SessionView::new(
        app.session.agent_name.clone(),
        app.session.agent_info.clone(),
        app.session.current_agent_index,
    );
    view.session_id = Some(PARKED.to_string());
    view.questions.push(pending(
        PARKED,
        "q-parked",
        &["one", "two"],
        usize::MAX,
        None,
    ));
    app.background.insert_front(view);

    // The parked question is answered from its own session's list, so the
    // clamp is read there and the answer keeps the request's own ids (FR-026).
    let index = app
        .background
        .iter()
        .flat_map(|view| view.questions.iter())
        .find(|q| q.id() == "q-parked")
        .and_then(PendingQuestion::clamped_selection);
    let response = index
        .and_then(|index| {
            app.background
                .iter()
                .flat_map(|view| view.questions.iter())
                .find(|q| q.id() == "q-parked")
                .and_then(|q| q.request.options.get(index))
                .cloned()
        })
        .unwrap_or_default();
    assert_eq!(response, "two");

    assert!(app.answer_question("q-parked", response));
    assert_eq!(
        answers(&mut bus),
        vec![(
            PARKED.to_string(),
            "q-parked".to_string(),
            "two".to_string()
        )],
        "the clamped option answers, published for the request's own session"
    );
}

#[tokio::test]
async fn test_answering_a_settled_question_again_is_a_no_op() {
    let mut app = app();
    let mut bus = app.event_bus.subscribe();
    app.session
        .questions
        .push(pending(SESSION, "q-1", &["yes", "no"], 0, None));

    assert!(app.answer_question("q-1", "yes"));
    // A second click, the countdown and a late echo all find nothing pending;
    // none of them may index the record that replaced the question.
    assert!(!app.answer_question("q-1", "yes"));
    assert!(!app.dismiss_question("q-1"));
    assert!(!app.settle_externally_answered_question("q-1", "yes"));

    assert_eq!(
        answers(&mut bus),
        vec![(SESSION.to_string(), "q-1".to_string(), "yes".to_string())],
        "exactly one answer is published"
    );
    assert_eq!(
        app.session.settled_questions.len(),
        1,
        "the one settled record is not duplicated"
    );
}

#[tokio::test]
async fn test_a_question_with_empty_text_and_no_options_settles_without_indexing() {
    let mut app = app();
    let mut bus = app.event_bus.subscribe();
    app.session
        .questions
        .push(pending(SESSION, "q-empty", &[], 0, Some(1)));
    // An empty question, an empty draft and an empty option list are all legal
    // inputs; none of them is a place an index can be read from.
    app.session.questions[0].request.question = String::new();

    app.poll_question_expiry();

    assert_eq!(
        answers(&mut bus),
        vec![(
            SESSION.to_string(),
            "q-empty".to_string(),
            DISMISSED.to_string()
        )]
    );
    let record = app
        .session
        .settled_question("q-empty")
        .expect("settled record");
    assert_eq!(record.question, "", "the record carries the empty text");
    assert_eq!(record.response, DISMISSED);
}
