//! Tests for question expiry: both kinds, several questions expiring
//! independently, and the attribution of an expiry to the session that asked
//! (spec `userquestion` FR-026, FR-028, FR-031, NFR-005).
//!
//! Every question arrives with its **own** deadline, so the sweep is a sweep and
//! not a front-only step: a question must expire at its own deadline whether or
//! not another question is pending ahead of it, and a question that is not due
//! must not be settled because a neighbour was. The reply depends on what the
//! question can be answered with - an option question settles to its default and
//! is recorded as timed out, a question with no options publishes the dismissal
//! so its waiting `AskUserQuestion` call returns (FR-028).
//!
//! The wall clock is the test clock
//! ([`App::advance_permission_clock_for_tests`]), so a deadline is crossed
//! without sleeping and nothing here depends on how long the machine takes.

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use codemason_agent::event::Event;
use codemason_app_core::app::{
    App, Attention, PendingQuestion, QuestionOutcome, QuestionRequest, SessionView,
};

/// The focused session's id.
const FOCUSED: &str = "session-expiry-focused";

/// The parked (background) session's id.
const PARKED: &str = "session-expiry-parked";

/// The answer published when a question is dismissed.
const DISMISSED: &str = "[User dismissed question]";

/// The App with [`FOCUSED`] focused, its answer clock frozen at now so a
/// deadline can be expressed relative to it and crossed without sleeping.
fn app() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some(FOCUSED.to_string());
    app.advance_permission_clock_for_tests(Duration::ZERO);
    app
}

/// The frozen clock's wall clock in Unix milliseconds, the origin every
/// deadline below is measured from.
fn clock_origin() -> u64 {
    codemason_app_core::text_utils::now_unix_ms()
}

/// A question for `session` with `id`, `options` (free text when empty) and
/// `expire_at_ms`.
fn question(
    session: &str,
    id: &str,
    options: &[&str],
    expire_at_ms: Option<u64>,
) -> PendingQuestion {
    PendingQuestion::new(QuestionRequest {
        id: id.to_string(),
        session_id: session.to_string(),
        question: format!("question {id}?"),
        options: options.iter().map(|o| (*o).to_string()).collect(),
        default_index: (!options.is_empty()).then_some(0),
        expire_at_ms,
        secret: false,
    })
}

/// Park a view for `session` holding `questions`, as the second session does.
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

/// The parked view for [`PARKED`].
fn parked(app: &App) -> &SessionView {
    app.background
        .iter()
        .find(|v| v.session_id.as_deref() == Some(PARKED))
        .expect("the parked view")
}

/// The pending ids of a view, in arrival order.
fn pending_ids(view: &SessionView) -> Vec<&str> {
    view.questions.iter().map(PendingQuestion::id).collect()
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

#[test]
fn test_each_pending_question_expires_at_its_own_deadline() {
    // Three questions asked together, two of them answered with different
    // kinds: an option question, a free-text one, and one whose deadline is ten
    // minutes out. Nothing else may settle them early or hold them back
    // (FR-031).
    let origin = clock_origin();
    let mut app = app();
    let mut bus = app.event_bus.subscribe();
    app.session.questions.push(question(
        FOCUSED,
        "q-options",
        &["pytest", "jest"],
        Some(origin + 30_000),
    ));
    app.session
        .questions
        .push(question(FOCUSED, "q-free-text", &[], Some(origin + 45_000)));
    app.session.questions.push(question(
        FOCUSED,
        "q-later",
        &["only"],
        Some(origin + 600_000),
    ));

    // Half a minute: the option question is due, the other two are not.
    app.advance_permission_clock_for_tests(Duration::from_millis(30_500));
    app.poll_question_expiry();

    assert_eq!(
        answers(&mut bus),
        vec![(
            FOCUSED.to_string(),
            "q-options".to_string(),
            "pytest".to_string()
        )],
        "only the question whose own deadline passed settles"
    );
    assert_eq!(
        pending_ids(&app.session),
        vec!["q-free-text", "q-later"],
        "the questions behind it keep their own deadlines"
    );

    // Fifteen seconds later the free-text one is due: it has no default to
    // answer with, so the sweep publishes the dismissal rather than dropping it
    // (FR-028).
    app.advance_permission_clock_for_tests(Duration::from_millis(15_500));
    app.poll_question_expiry();

    assert_eq!(
        answers(&mut bus),
        vec![(
            FOCUSED.to_string(),
            "q-free-text".to_string(),
            DISMISSED.to_string()
        )],
        "a free-text expiry unsettles the waiting caller instead of hanging it"
    );
    assert_eq!(
        pending_ids(&app.session),
        vec!["q-later"],
        "the question with a far deadline is still pending"
    );
    assert_eq!(
        app.session.settled_question("q-options").map(|r| r.outcome),
        Some(QuestionOutcome::TimedOut),
        "an option expiry answers its default and is recorded as timed out"
    );
    assert_eq!(
        app.session
            .settled_question("q-free-text")
            .map(|r| r.outcome),
        Some(QuestionOutcome::Dismissed),
        "an optionless expiry is recorded as a dismissal, not an answer"
    );

    // Ten minutes: the last one is swept too, so nothing is left arming a timer
    // for ever.
    app.advance_permission_clock_for_tests(Duration::from_secs(560));
    app.poll_question_expiry();

    assert_eq!(
        answers(&mut bus),
        vec![(
            FOCUSED.to_string(),
            "q-later".to_string(),
            "only".to_string()
        )],
        "the last question settles at its own deadline"
    );
    assert!(
        app.session.questions.is_empty(),
        "no question outlives its deadline"
    );
    assert_eq!(
        app.session.attention(),
        Attention::Idle,
        "an expired question no longer waits on the user"
    );
}

#[test]
fn test_a_due_question_behind_one_that_is_not_due_still_expires() {
    // The front question is nowhere near its deadline; the second one is past
    // its own. A front-only sweep would leave the second waiting for ever, and
    // would settle it late - on the front's deadline - if it ever settled at all
    // (FR-031).
    let origin = clock_origin();
    let mut app = app();
    let mut bus = app.event_bus.subscribe();
    app.session.questions.push(question(
        FOCUSED,
        "q-front",
        &["a", "b"],
        Some(origin + 600_000),
    ));
    app.session.questions.push(question(
        FOCUSED,
        "q-behind",
        &["c", "d"],
        Some(origin + 5_000),
    ));
    let behind_deadline = app.session.questions[1].request.expire_at_ms;

    app.advance_permission_clock_for_tests(Duration::from_millis(6_000));
    app.poll_question_expiry();

    assert_eq!(
        answers(&mut bus),
        vec![(FOCUSED.to_string(), "q-behind".to_string(), "c".to_string())],
        "the due question settles even though the one ahead of it is not due"
    );
    assert_eq!(
        pending_ids(&app.session),
        vec!["q-front"],
        "the question that is not due stays pending"
    );
    assert_eq!(
        app.session.questions[0].request.expire_at_ms,
        Some(origin + 600_000),
        "settling a neighbour never rewrites a pending question's deadline"
    );
    assert_eq!(
        app.session.settled_question("q-behind").map(|r| r.outcome),
        Some(QuestionOutcome::TimedOut)
    );
    assert!(
        behind_deadline.is_some(),
        "the settled question really carried a deadline of its own"
    );
}

#[test]
fn test_a_settled_question_never_pushes_a_neighbours_deadline_out() {
    // Answering one question must leave the other pending with its own deadline
    // intact, so it still expires exactly when it was timed to: a shared stamp
    // would restart the clock on every settlement (FR-003, FR-031).
    let origin = clock_origin();
    let mut app = app();
    app.session.questions.push(question(
        FOCUSED,
        "q-1",
        &["a", "b"],
        Some(origin + 600_000),
    ));
    app.session
        .questions
        .push(question(FOCUSED, "q-2", &["c", "d"], Some(origin + 20_000)));

    assert!(app.answer_question("q-1", "a"));
    assert_eq!(
        app.session.questions[0].request.expire_at_ms,
        Some(origin + 20_000),
        "the surviving question keeps the deadline it arrived with"
    );

    let mut bus = app.event_bus.subscribe();
    app.advance_permission_clock_for_tests(Duration::from_millis(20_500));
    app.poll_question_expiry();

    assert_eq!(
        answers(&mut bus),
        vec![(FOCUSED.to_string(), "q-2".to_string(), "c".to_string())],
        "it expires on its own deadline, not on a fresh one"
    );
    assert!(app.session.questions.is_empty());
}

#[test]
fn test_next_timer_due_reads_the_nearest_deadline_across_pending_questions() {
    // The front question's deadline is a minute and a half out, the second
    // one's is half a minute out: the wake must be armed for the nearest, or the
    // second question settles late (FR-031). Both are parked, so no countdown
    // tick shortens the answer to a second.
    let origin = clock_origin();
    let mut app = app();
    park(
        &mut app,
        PARKED,
        vec![
            question(PARKED, "q-front", &["a"], Some(origin + 90_000)),
            question(PARKED, "q-behind", &["b"], Some(origin + 30_000)),
        ],
    );

    let due = app
        .next_timer_due()
        .expect("a pending deadline arms the timer");

    assert!(
        due <= Duration::from_secs(30),
        "the nearest deadline is the one that arms the wake, got {due:?}"
    );
    assert!(
        due > Duration::from_secs(29),
        "and it is that deadline, not an already-elapsed one, got {due:?}"
    );
}

#[tokio::test]
async fn test_a_sessions_sweep_never_settles_another_sessions_question() {
    // Two sessions, one due question each: the focused sweep settles only the
    // focused session's question, and the parked session's question settles on
    // its own pass - published with **its** session id, never the focused one
    // (FR-026).
    let mut app = app();
    let mut bus = app.event_bus.subscribe();
    // Both deadlines are already past, so neither sweep has to wait.
    app.session
        .questions
        .push(question(FOCUSED, "q-focused", &["local"], Some(1)));
    park(
        &mut app,
        PARKED,
        vec![question(PARKED, "q-parked", &[], Some(1))],
    );
    assert_eq!(
        app.background.waiting_count(),
        1,
        "the parked session owes an answer too, so the checks below are not vacuous"
    );

    app.poll_question_expiry();

    assert_eq!(
        answers(&mut bus),
        vec![(
            FOCUSED.to_string(),
            "q-focused".to_string(),
            "local".to_string()
        )],
        "the focused sweep answers the focused session's question only"
    );
    assert_eq!(
        pending_ids(parked(&app)),
        vec!["q-parked"],
        "the parked session's question is untouched by another session's sweep"
    );
    assert!(
        parked(&app).settled_questions.is_empty(),
        "and no record is written into the session that was not swept"
    );

    // The background pass is what settles a parked session's questions.
    app.poll_background_sessions().await;

    assert_eq!(
        answers(&mut bus),
        vec![(
            PARKED.to_string(),
            "q-parked".to_string(),
            DISMISSED.to_string()
        )],
        "a parked expiry is published for the session that asked (FR-026), and a \
         free-text one carries the dismissal (FR-028)"
    );
    assert!(
        parked(&app).questions.is_empty(),
        "it left the parked session's pending list"
    );
    assert_eq!(
        parked(&app).settled_question("q-parked").map(|r| r.outcome),
        Some(QuestionOutcome::Dismissed),
        "its record stays in the session that kept it"
    );
    assert!(
        app.session.settled_question("q-parked").is_none(),
        "the focused session never keeps another session's expired record"
    );
    assert_eq!(
        app.background.waiting_count(),
        0,
        "the parked session no longer waits on the user"
    );
}

#[tokio::test]
async fn test_a_background_expiry_leaves_a_pending_question_in_another_session() {
    // A parked session's expiry must not reach into the focused session and
    // settle a question that is not due yet: the sweep is per session, and each
    // session's questions keep their own deadlines (FR-025, FR-031).
    let origin = clock_origin();
    let mut app = app();
    let mut bus = app.event_bus.subscribe();
    app.session.questions.push(question(
        FOCUSED,
        "q-focused",
        &["local"],
        Some(origin + 600_000),
    ));
    park(
        &mut app,
        PARKED,
        vec![question(PARKED, "q-parked", &["remote"], Some(1))],
    );

    app.poll_background_sessions().await;

    assert_eq!(
        answers(&mut bus),
        vec![(
            PARKED.to_string(),
            "q-parked".to_string(),
            "remote".to_string()
        )],
        "the parked question expires with the parked session's id"
    );
    assert_eq!(
        pending_ids(&app.session),
        vec!["q-focused"],
        "the focused session's question is still pending"
    );
    assert_eq!(
        app.session.attention(),
        Attention::Waiting,
        "the focused session still owes an answer"
    );
    assert!(
        app.session.settled_questions.is_empty(),
        "no expiry is recorded in a session it did not belong to"
    );
}

#[tokio::test]
async fn test_two_sessions_questions_expire_independently_and_are_attributed() {
    // Both sessions hold two questions each, asked in the same order. The
    // focused session's second question is due while its first is not; the
    // parked session's first is due while its second is not. Sweeping both tells
    // the four apart by id and by session (FR-026, FR-031).
    let origin = clock_origin();
    let mut app = app();
    app.session.questions.push(question(
        FOCUSED,
        "a-first",
        &["a1"],
        Some(origin + 600_000),
    ));
    app.session.questions.push(question(
        FOCUSED,
        "a-second",
        &["a2"],
        Some(origin + 10_000),
    ));
    park(
        &mut app,
        PARKED,
        vec![
            question(PARKED, "b-first", &["b1"], Some(origin + 10_000)),
            question(PARKED, "b-second", &["b2"], Some(origin + 600_000)),
        ],
    );
    let mut bus = app.event_bus.subscribe();

    app.advance_permission_clock_for_tests(Duration::from_secs(11));
    app.poll_question_expiry();
    app.poll_background_sessions().await;

    assert_eq!(
        answers(&mut bus),
        vec![
            (
                FOCUSED.to_string(),
                "a-second".to_string(),
                "a2".to_string()
            ),
            (PARKED.to_string(), "b-first".to_string(), "b1".to_string()),
        ],
        "each expiry is published once, for its own request and its own session"
    );
    assert_eq!(
        pending_ids(&app.session),
        vec!["a-first"],
        "the focused session keeps only the question that is not due"
    );
    assert_eq!(
        pending_ids(parked(&app)),
        vec!["b-second"],
        "the parked session keeps only its own not-yet-due question"
    );
    assert_eq!(
        app.session.settled_questions.len(),
        1,
        "the focused session keeps exactly its own record"
    );
    assert_eq!(
        parked(&app).settled_questions.len(),
        1,
        "the parked session keeps exactly its own"
    );
    assert_eq!(
        app.background.waiting_count(),
        1,
        "the parked session still owes an answer for its remaining question"
    );
}
