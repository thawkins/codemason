//! Tests for the single question answer path (spec `userquestion` FR-004,
//! FR-007, FR-026).
//!
//! Every answer - a chosen option, a typed reply, a dismissal, a timeout or an
//! answer that arrived from another surface - goes through
//! `App::answer_question` / `App::dismiss_question`. The path publishes exactly
//! one `QuestionAnswered`, always carrying the request's own `session_id` and
//! `request_id`, removes the question from its owner's pending list and keeps a
//! settled record there. Answering the same request twice publishes nothing the
//! second time.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::event::Event;
use codemason_app_core::app::{
    App, Attention, PendingQuestion, QuestionOutcome, QuestionRequest, SessionView,
};

/// The focused session's id.
const SESSION: &str = "session-answer-path";

/// The parked (background) session's id.
const PARKED: &str = "session-answer-parked";

/// The App with [`SESSION`] focused and nothing pending.
fn app() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some(SESSION.to_string());
    app
}

/// The agent asks question `id` in `session` with `options` (free text when
/// empty).
async fn ask_in(app: &mut App, session: &str, id: &str, options: &[&str]) {
    app.handle_event(Event::QuestionRequested {
        session_id: session.to_string(),
        request_id: id.to_string(),
        question: format!("question {id}?"),
        options: options.iter().map(ToString::to_string).collect(),
        default_index: if options.is_empty() { None } else { Some(0) },
        secret: false,
    })
    .await;
}

/// A parked view for [`PARKED`] holding question `id`.
fn parked_view_with_question(app: &App, id: &str, options: &[&str]) -> SessionView {
    let mut view = SessionView::new(
        app.session.agent_name.clone(),
        app.session.agent_info.clone(),
        app.session.current_agent_index,
    );
    view.session_id = Some(PARKED.to_string());
    view.questions.push(PendingQuestion::new(QuestionRequest {
        id: id.to_string(),
        session_id: PARKED.to_string(),
        question: format!("question {id}?"),
        options: options.iter().map(ToString::to_string).collect(),
        default_index: if options.is_empty() { None } else { Some(0) },
        expire_at_ms: None,
        secret: false,
    }));
    view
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
async fn test_answer_question_publishes_the_requests_own_ids_and_records_it() {
    let mut app = app();
    let mut bus = app.event_bus.subscribe();
    ask_in(&mut app, SESSION, "q-1", &["yes", "no"]).await;
    assert_eq!(app.session.attention(), Attention::Waiting);

    assert!(
        app.answer_question("q-1", "yes"),
        "the answer was published"
    );

    assert_eq!(
        answers(&mut bus),
        vec![(SESSION.to_string(), "q-1".to_string(), "yes".to_string())],
        "one answer, with the request's own session and request id"
    );
    assert!(app.session.questions.is_empty(), "it is no longer pending");
    let record = app.session.settled_question("q-1").expect("settled record");
    assert_eq!(record.response, "yes");
    assert_eq!(record.outcome, QuestionOutcome::Answered);
    assert_eq!(record.question, "question q-1?");
    assert_eq!(
        app.session.attention(),
        Attention::Idle,
        "a settled question is not waiting on the user"
    );
}

#[tokio::test]
async fn test_answering_the_same_request_twice_publishes_once() {
    let mut app = app();
    let mut bus = app.event_bus.subscribe();
    ask_in(&mut app, SESSION, "q-1", &["yes", "no"]).await;

    assert!(app.answer_question("q-1", "yes"));
    assert!(
        !app.answer_question("q-1", "no"),
        "a second activation finds nothing pending"
    );

    assert_eq!(
        answers(&mut bus),
        vec![(SESSION.to_string(), "q-1".to_string(), "yes".to_string())],
        "the first answer stands and nothing else is published (FR-007)"
    );
    assert_eq!(
        app.session.settled_questions.len(),
        1,
        "and no duplicate settled record is kept"
    );
    assert_eq!(
        app.session
            .settled_question("q-1")
            .map(|r| r.response.as_str()),
        Some("yes")
    );
}

#[tokio::test]
async fn test_dismiss_question_publishes_the_marker_and_records_a_dismissal() {
    let mut app = app();
    let mut bus = app.event_bus.subscribe();
    ask_in(&mut app, SESSION, "q-1", &[]).await;

    assert!(app.dismiss_question("q-1"));

    assert_eq!(
        answers(&mut bus),
        vec![(
            SESSION.to_string(),
            "q-1".to_string(),
            "[User dismissed question]".to_string()
        )],
        "the dismissal marker is what the waiting caller recognises"
    );
    let record = app.session.settled_question("q-1").expect("settled record");
    assert_eq!(record.outcome, QuestionOutcome::Dismissed);
    assert_eq!(record.outcome.label(), "dismissed");
    assert!(app.session.questions.is_empty());
}

#[tokio::test]
async fn test_a_secret_answer_is_published_masked_and_never_recorded() {
    let mut app = app();
    let mut bus = app.event_bus.subscribe();
    // The askpass prompt: a free-text question whose answer is a credential.
    app.handle_event(Event::QuestionRequested {
        session_id: SESSION.to_string(),
        request_id: "askpass-1".to_string(),
        question: "A command is requesting sudo credentials.".to_string(),
        options: Vec::new(),
        default_index: None,
        secret: true,
    })
    .await;
    assert!(app.session.questions[0].request.secret);

    assert!(app.answer_question("askpass-1", "hunter2"));

    // The waiting caller needs the password, so the published answer is the
    // text and the event is flagged secret so a reader masks it (FR-021).
    let mut published = Vec::new();
    while let Ok(event) = bus.try_recv() {
        if let Event::QuestionAnswered {
            request_id,
            response,
            secret,
            ..
        } = event
        {
            published.push((request_id, response, secret));
        }
    }
    assert_eq!(
        published,
        vec![("askpass-1".to_string(), "hunter2".to_string(), true)],
        "one answer, carrying the credential the caller waits for"
    );

    // The transcript does not: the settled record keeps no text at all, and
    // says only that the question was answered (FR-021).
    let record = app
        .session
        .settled_question("askpass-1")
        .expect("settled record");
    assert!(record.secret, "the record knows it was a credential");
    assert_eq!(
        record.response, "",
        "a password must never reach the transcript"
    );
    assert_eq!(record.outcome, QuestionOutcome::Answered);
    assert!(
        !format!("{record:?}").contains("hunter2"),
        "nor any other record field: {record:?}"
    );
}

#[tokio::test]
async fn test_answer_unknown_request_publishes_nothing() {
    let mut app = app();
    let mut bus = app.event_bus.subscribe();

    assert!(!app.answer_question("never-asked", "yes"));
    assert!(!app.dismiss_question("never-asked"));

    assert!(answers(&mut bus).is_empty(), "no answer for no question");
    assert_eq!(app.session.settled_questions.len(), 0);
}

#[tokio::test]
async fn test_answer_for_a_parked_session_uses_its_own_session_id() {
    let mut app = app();
    let mut bus = app.event_bus.subscribe();
    app.background
        .insert_front(parked_view_with_question(&app, "q-parked", &["yes", "no"]));

    assert!(app.answer_question("q-parked", "no"));

    assert_eq!(
        answers(&mut bus),
        vec![(PARKED.to_string(), "q-parked".to_string(), "no".to_string())],
        "never the focused session's id (FR-026)"
    );
    assert!(
        app.session.settled_questions.is_empty(),
        "the record belongs to the session that was asked"
    );
    let parked = app.background.iter().next().expect("parked view");
    assert!(parked.questions.is_empty(), "it left the parked list");
    assert_eq!(
        parked.settled_question("q-parked").map(|r| r.outcome),
        Some(QuestionOutcome::Answered)
    );
}

#[tokio::test]
async fn test_external_answer_settles_without_publishing_a_second_one() {
    let mut app = app();
    ask_in(&mut app, SESSION, "q-1", &["yes", "no"]).await;
    let mut bus = app.event_bus.subscribe();

    // The answer arrives from another surface (FR-012).
    app.handle_event(Event::QuestionAnswered {
        session_id: SESSION.to_string(),
        request_id: "q-1".to_string(),
        response: "no".to_string(),
        secret: false,
    })
    .await;

    assert!(
        answers(&mut bus).is_empty(),
        "the answer is already on the bus; this window publishes no second one"
    );
    assert!(app.session.questions.is_empty(), "it is no longer pending");
    let record = app.session.settled_question("q-1").expect("settled record");
    assert_eq!(record.response, "no");
    assert_eq!(record.outcome, QuestionOutcome::Answered);
}

#[tokio::test]
async fn test_expired_question_settles_through_the_same_path() {
    let mut app = app();
    let mut bus = app.event_bus.subscribe();
    app.session
        .questions
        .push(PendingQuestion::new(QuestionRequest {
            id: "q-1".to_string(),
            session_id: SESSION.to_string(),
            question: "question q-1?".to_string(),
            options: vec!["first".to_string(), "second".to_string()],
            default_index: Some(1),
            // Already past, so the sweep is due without sleeping.
            expire_at_ms: Some(1),
            secret: false,
        }));

    app.poll_question_expiry();

    assert_eq!(
        answers(&mut bus),
        vec![(SESSION.to_string(), "q-1".to_string(), "second".to_string())],
        "the default option is published once, with the request's own ids"
    );
    let record = app.session.settled_question("q-1").expect("settled record");
    assert_eq!(
        record.outcome,
        QuestionOutcome::TimedOut,
        "the sweep records the outcome the record shows"
    );
}

#[tokio::test]
async fn test_expired_optionless_question_publishes_a_dismissal() {
    let mut app = app();
    let mut bus = app.event_bus.subscribe();
    // A free-text question has no default option to fall back on, so the sweep
    // must publish the dismissal rather than drop it (FR-028).
    app.session
        .questions
        .push(PendingQuestion::new(QuestionRequest {
            id: "q-free".to_string(),
            session_id: SESSION.to_string(),
            question: "what release name?".to_string(),
            options: Vec::new(),
            default_index: None,
            // Already past, so the sweep is due without sleeping.
            expire_at_ms: Some(1),
            secret: false,
        }));

    app.poll_question_expiry();

    assert_eq!(
        answers(&mut bus),
        vec![(
            SESSION.to_string(),
            "q-free".to_string(),
            "[User dismissed question]".to_string()
        )],
        "the waiting tool returns instead of blocking forever (FR-028)"
    );
    assert!(
        app.session.questions.is_empty(),
        "it is no longer pending, so nothing is orphaned"
    );
    let record = app
        .session
        .settled_question("q-free")
        .expect("settled record");
    assert_eq!(
        record.outcome,
        QuestionOutcome::Dismissed,
        "an optionless expiry is recorded as a dismissal, not a timeout answer"
    );
    assert!(
        app.log_entries
            .iter()
            .any(|e| e.message.contains("question timed out; dismissed")),
        "the log says what the expiry did"
    );
}

#[tokio::test]
async fn test_sweep_expires_every_due_question_in_one_pass() {
    let mut app = app();
    let mut bus = app.event_bus.subscribe();
    // Two due questions (one with options, one without) and one whose deadline
    // is in the future: the sweep settles both due questions in one pass and
    // leaves the third pending (FR-031).
    app.session
        .questions
        .push(PendingQuestion::new(QuestionRequest {
            id: "q-first".to_string(),
            session_id: SESSION.to_string(),
            question: "first?".to_string(),
            options: vec!["alpha".to_string(), "beta".to_string()],
            default_index: Some(0),
            expire_at_ms: Some(1),
            secret: false,
        }));
    app.session
        .questions
        .push(PendingQuestion::new(QuestionRequest {
            id: "q-second".to_string(),
            session_id: SESSION.to_string(),
            question: "second?".to_string(),
            options: Vec::new(),
            default_index: None,
            expire_at_ms: Some(2),
            secret: false,
        }));
    app.session
        .questions
        .push(PendingQuestion::new(QuestionRequest {
            id: "q-later".to_string(),
            session_id: SESSION.to_string(),
            question: "later?".to_string(),
            options: vec!["gamma".to_string()],
            default_index: Some(0),
            expire_at_ms: Some(u64::MAX),
            secret: false,
        }));

    app.poll_question_expiry();

    assert_eq!(
        answers(&mut bus),
        vec![
            (
                SESSION.to_string(),
                "q-first".to_string(),
                "alpha".to_string()
            ),
            (
                SESSION.to_string(),
                "q-second".to_string(),
                "[User dismissed question]".to_string()
            ),
        ],
        "both due questions settle, ahead of any other, in arrival order"
    );
    assert_eq!(
        app.session.questions.len(),
        1,
        "only the question whose deadline is in the future stays pending"
    );
    assert_eq!(app.session.questions[0].id(), "q-later");
    assert_eq!(
        app.session.settled_question("q-first").map(|r| r.outcome),
        Some(QuestionOutcome::TimedOut)
    );
    assert_eq!(
        app.session.settled_question("q-second").map(|r| r.outcome),
        Some(QuestionOutcome::Dismissed)
    );
}

#[tokio::test]
async fn test_answering_one_question_leaves_the_next_pending() {
    let mut app = app();
    let mut bus = app.event_bus.subscribe();
    ask_in(&mut app, SESSION, "q-1", &["a", "b"]).await;
    ask_in(&mut app, SESSION, "q-2", &["c", "d"]).await;

    assert!(app.answer_question("q-1", "a"));

    assert_eq!(
        app.session.questions.first().map(|q| q.id()),
        Some("q-2"),
        "only the answered question leaves the list"
    );
    assert_eq!(
        answers(&mut bus),
        vec![(SESSION.to_string(), "q-1".to_string(), "a".to_string())],
        "q-2 is not answered by answering q-1"
    );
    assert_eq!(app.session.attention(), Attention::Waiting);
}

#[tokio::test]
async fn test_an_arriving_question_is_anchored_to_the_message_it_was_asked_in() {
    use codemason_agent::message::Message;

    let mut app = app();
    let mut first = Message::assistant_text(SESSION, "before the question");
    first.id = "m-before".to_string();
    let mut last = Message::assistant_text(SESSION, "the call's message");
    last.id = "m-anchored".to_string();
    app.session.messages = vec![first, last];

    ask_in(&mut app, SESSION, "q-1", &["yes", "no"]).await;

    // The widget is drawn where the call was made (FR-013), so the settled
    // record that replaces it keeps the same anchor instead of being drawn at
    // the end of the transcript once the reply carries on.
    assert_eq!(
        app.session.questions.first().and_then(|q| q.anchor.clone()),
        Some("m-anchored".to_string()),
        "an arriving question is anchored after the asking message"
    );
    assert!(app.answer_question("q-1", "yes"));
    assert_eq!(
        app.session
            .settled_question("q-1")
            .and_then(|r| r.anchor.clone()),
        Some("m-anchored".to_string()),
        "the settled record keeps the widget's anchor"
    );
}

#[tokio::test]
async fn test_a_question_in_a_parked_session_is_anchored_to_that_sessions_transcript() {
    use codemason_agent::message::Message;

    let mut app = app();
    let mut view = parked_view_with_question(&app, "seed", &["x"]);
    let mut message = Message::assistant_text(PARKED, "the parked call's message");
    message.id = "m-parked".to_string();
    view.messages = vec![message];
    app.background.insert_front(view);

    ask_in(&mut app, PARKED, "q-1", &["yes", "no"]).await;

    // The focused transcript's messages are not the parking session's, so the
    // anchor must come from the session that asked - not from the focused one.
    let asked = app
        .background
        .iter()
        .find(|v| v.session_id.as_deref() == Some(PARKED))
        .and_then(|v| v.questions.iter().find(|q| q.id() == "q-1"))
        .and_then(|q| q.anchor.clone());
    assert_eq!(
        asked,
        Some("m-parked".to_string()),
        "a parked session's question is anchored in its own transcript"
    );
}

#[tokio::test]
async fn test_a_question_asked_in_an_empty_transcript_has_no_anchor() {
    let mut app = app();
    assert!(app.session.messages.is_empty());

    ask_in(&mut app, SESSION, "q-1", &["yes", "no"]).await;

    assert_eq!(
        app.session.questions.first().and_then(|q| q.anchor.clone()),
        None,
        "nothing was said before the question, so there is nothing to anchor it to"
    );
}
