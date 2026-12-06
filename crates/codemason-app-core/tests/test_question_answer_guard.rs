//! Tests for the question answer guard (`QUESTION_ANSWER_DELAY`, each pending
//! question's own `shown_at` stamp) and the single answer path.
//!
//! No surface captures keys for a question any more (spec `userquestion`
//! FR-016, FR-027), so these drive `App::answer_question` /
//! `App::dismiss_question` directly, as every surface does. An answer removes
//! its question at once, so without the guard a fast second activation answers
//! the question that replaced it before the user has seen it. The answer delay
//! belongs to the question, not to the session: each question's typed answer,
//! highlight and first-shown stamp are its own, so a question queued behind
//! another, or the late echo of an answer, must not reset or restart them.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::event::Event;
use codemason_app_core::app::App;
use codemason_app_core::app::QUESTION_ANSWER_DELAY;

/// The session the questions belong to.
const SESSION: &str = "session-question-guard";

/// The agent asks question `id` with `options` (free text when empty).
async fn ask(app: &mut App, id: &str, options: &[&str]) {
    app.handle_event(Event::QuestionRequested {
        session_id: SESSION.to_string(),
        request_id: id.to_string(),
        question: format!("question {id}?"),
        options: options.iter().map(ToString::to_string).collect(),
        default_index: if options.is_empty() { None } else { Some(0) },
        secret: false,
    })
    .await;
}

/// The App's answer to `id` comes back through the bus.
async fn echo(app: &mut App, id: &str) {
    app.handle_event(Event::QuestionAnswered {
        session_id: SESSION.to_string(),
        request_id: id.to_string(),
        response: "echo".to_string(),
        secret: false,
    })
    .await;
}

/// The `(request_id, response)` of the `QuestionAnswered` events published
/// so far.
fn answers(bus: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    while let Ok(event) = bus.try_recv() {
        if let Event::QuestionAnswered {
            request_id,
            response,
            ..
        } = event
        {
            out.push((request_id, response));
        }
    }
    out
}

/// A test App for the guard session, its answer clock frozen.
fn guarded_app() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some(SESSION.to_string());
    app.advance_permission_clock_for_tests(std::time::Duration::ZERO);
    app
}

/// Draw the first pending question's widget, then move the frozen clock past
/// its own answer delay. Nothing sleeps.
fn wait_shown(app: &mut App) {
    if let Some(id) = app.session.questions.first().map(|q| q.id().to_string()) {
        app.note_question_shown(&id);
    }
    app.advance_permission_clock_for_tests(QUESTION_ANSWER_DELAY);
}

#[tokio::test]
async fn test_question_answered_once_and_never_the_next_unread() {
    let mut app = guarded_app();
    let mut bus = app.event_bus.subscribe();
    ask(&mut app, "q-1", &["yes", "no"]).await;
    ask(&mut app, "q-2", &["left", "right"]).await;

    // A second activation for q-1 finds nothing pending the second time, so a
    // repeated click answers exactly once.
    assert!(app.answer_question("q-1", "yes"));
    assert!(
        !app.answer_question("q-1", "yes"),
        "the repeat publishes nothing"
    );
    assert_eq!(
        answers(&mut bus),
        vec![("q-1".to_string(), "yes".to_string())],
        "answered exactly once"
    );
    assert_eq!(
        app.session.questions.first().map(|q| q.id()),
        Some("q-2"),
        "q-1 leaves the list at once; q-2 stays pending"
    );

    // q-1's answer comes back late: it removes nothing and does not touch q-2.
    echo(&mut app, "q-1").await;
    assert_eq!(
        answers(&mut bus),
        [] as [(std::string::String, std::string::String); 0]
    );
    assert_eq!(app.session.questions.len(), 1, "q-2 stays pending");

    wait_shown(&mut app);
    assert!(app.answer_question("q-2", "left"));
    assert_eq!(
        answers(&mut bus),
        vec![("q-2".to_string(), "left".to_string())]
    );
}

#[tokio::test]
async fn test_question_typed_answer_survives_a_queued_question_and_a_late_echo() {
    let mut app = guarded_app();
    let mut bus = app.event_bus.subscribe();
    ask(&mut app, "q-3", &[]).await;
    app.session.questions[0].draft = "ab".to_string();

    // Another question queues behind the one being answered.
    ask(&mut app, "q-4", &[]).await;
    assert_eq!(app.session.questions[0].draft, "ab");

    wait_shown(&mut app);
    assert!(app.answer_question("q-3", "ab"));
    assert_eq!(
        answers(&mut bus),
        vec![("q-3".to_string(), "ab".to_string())]
    );

    // The user starts on q-4 before q-3's answer comes back.
    app.session.questions[0].draft = "c".to_string();
    echo(&mut app, "q-3").await;
    assert_eq!(app.session.questions[0].draft, "c");
    assert_eq!(app.session.questions.first().map(|q| q.id()), Some("q-4"));
}

#[tokio::test]
async fn test_question_highlight_survives_a_queued_question() {
    let mut app = guarded_app();
    let mut bus = app.event_bus.subscribe();
    ask(&mut app, "q-5", &["x", "y", "z"]).await;
    app.session.questions[0].selected_index = 1;

    ask(&mut app, "q-6", &["only"]).await;
    assert_eq!(
        app.session.questions[0].selected_index, 1,
        "the first question keeps its own highlight"
    );
    assert_eq!(
        app.session.questions[1].selected_index, 0,
        "the question behind it starts on its own default"
    );

    // A permission request arriving meanwhile leaves the highlight alone too.
    app.handle_event(Event::PermissionRequested {
        session_id: SESSION.to_string(),
        request_id: "perm-1".to_string(),
        permission: "bash".to_string(),
        description: "ls".to_string(),
        options: Vec::new(),
        tool_call: None,
        timeout_secs: None,
    })
    .await;
    assert_eq!(app.session.questions[0].selected_index, 1);

    wait_shown(&mut app);
    let response = app.session.questions[0].clamped_selection().map(|index| {
        app.session.questions[0]
            .request
            .options
            .get(index)
            .cloned()
            .unwrap_or_default()
    });
    assert_eq!(response.as_deref(), Some("y"));
    assert!(app.answer_question("q-5", response.unwrap_or_default()));
    assert_eq!(
        answers(&mut bus),
        vec![("q-5".to_string(), "y".to_string())]
    );
}

#[tokio::test]
async fn test_question_answer_delay_belongs_to_each_question() {
    let mut app = guarded_app();
    ask(&mut app, "q-7", &["one", "two"]).await;
    ask(&mut app, "q-8", &["three", "four"]).await;

    // Drawing q-7 starts q-7's delay only; q-8 has not been drawn, so its own
    // delay has not started either.
    assert!(
        !app.note_question_shown("q-7"),
        "q-7's delay has only just started"
    );
    app.advance_permission_clock_for_tests(QUESTION_ANSWER_DELAY);

    // A second draw reports q-7 answerable and does not re-stamp it.
    assert!(app.note_question_shown("q-7"));
    assert!(
        !app.note_question_shown("q-8"),
        "q-8's delay starts now, not when q-7 becomes answerable"
    );
    app.advance_permission_clock_for_tests(QUESTION_ANSWER_DELAY);
    assert!(app.note_question_shown("q-8"));
}

#[tokio::test]
async fn test_bulk_show_stamp_reports_each_questions_own_answerability() {
    let mut app = guarded_app();
    ask(&mut app, "q-20", &["one", "two"]).await;
    ask(&mut app, "q-21", &["three", "four"]).await;

    // Nothing is answerable on the frame the widgets first appear, and the
    // answers come back in the list's own order.
    assert_eq!(app.note_questions_shown(), vec![false, false]);
    app.advance_permission_clock_for_tests(QUESTION_ANSWER_DELAY);
    assert_eq!(
        app.note_questions_shown(),
        vec![true, true],
        "both questions waited out their own delay"
    );

    // A question asked after the first are answerable starts its own delay:
    // the bulk stamp reports it unanswerable while the others stay ready.
    ask(&mut app, "q-22", &["five", "six"]).await;
    assert_eq!(app.note_questions_shown(), vec![true, true, false]);
}

#[tokio::test]
async fn test_bulk_show_stamp_is_empty_with_no_pending_question() {
    let mut app = guarded_app();
    assert_eq!(
        app.note_questions_shown(),
        Vec::<bool>::new(),
        "no pending question reports no answerability"
    );
}

#[tokio::test]
async fn test_bulk_show_stamp_never_stamps_a_background_session() {
    use codemason_app_core::app::{PendingQuestion, QuestionRequest, SessionView};

    let mut app = guarded_app();
    // A parked session holds a question; the focused session holds none. The
    // bulk stamp covers the focused session only, so the off-screen question's
    // delay must not start while nobody is drawing it (FR-018, FR-031).
    let mut parked = SessionView::new(
        app.session.agent_name.clone(),
        app.session.agent_info.clone(),
        app.session.current_agent_index,
    );
    parked.session_id = Some("session-guard-parked".to_string());
    parked.questions.push(PendingQuestion::new(QuestionRequest {
        id: "q-24".to_string(),
        session_id: "session-guard-parked".to_string(),
        question: "there?".to_string(),
        options: vec!["a".to_string()],
        default_index: Some(0),
        expire_at_ms: None,
        secret: false,
    }));
    app.background.insert_front(parked);

    assert!(app.note_questions_shown().is_empty(), "nothing is drawn");
    let parked = app.background.iter().next().expect("parked view");
    assert!(
        parked.questions[0].shown_at.is_none(),
        "an off-screen question's delay waits until its session is focused"
    );
}

#[tokio::test]
async fn test_question_arrival_does_not_start_the_answer_delay() {
    let mut app = guarded_app();
    ask(&mut app, "q-9", &["a", "b"]).await;
    // Time passes with the widget undrawn (another dialog above it, a
    // background session): the delay must not run.
    app.advance_permission_clock_for_tests(QUESTION_ANSWER_DELAY * 4);
    assert!(
        !app.note_question_shown("q-9"),
        "the delay starts on the first draw, never on arrival"
    );
    assert_eq!(
        app.session.questions.len(),
        1,
        "an undrawn question is still pending"
    );
}

#[test]
fn test_pending_question_first_shown_stamp_wins_and_guard_is_its_own() {
    use codemason_app_core::app::{PendingQuestion, QuestionRequest};

    let mut question = PendingQuestion::new(QuestionRequest {
        id: "q-10".to_string(),
        session_id: SESSION.to_string(),
        question: "pick".to_string(),
        options: vec!["x".to_string(), "y".to_string()],
        default_index: Some(0),
        expire_at_ms: None,
        secret: false,
    });
    let start = std::time::Instant::now();
    assert!(
        !question.answerable_at(start),
        "an undrawn question is not answerable"
    );

    question.mark_shown(start);
    // Redrawing later does not push the delay out: the first stamp wins.
    question.mark_shown(start + QUESTION_ANSWER_DELAY * 3);
    assert!(question.answerable_at(start + QUESTION_ANSWER_DELAY));
    assert!(!question.answerable_at(start + QUESTION_ANSWER_DELAY / 2));
}

// ===========================================================================
// A question is never an input lock (FR-016, NFR-003)
// ===========================================================================

/// A pending question never reports the prompt locked (spec `userquestion`
/// NFR-003): `is_input_locked` is computed without reference to the pending
/// list, so the widget cannot claim the keyboard. A permission request still
/// locks it, which is what keeps the predicate honest rather than hardwired
/// to `false`.
#[tokio::test]
async fn test_pending_question_is_not_an_input_lock() {
    let mut app = support::make_app();
    app.session.session_id = Some(SESSION.to_string());
    assert!(!app.is_input_locked(), "nothing is pending");

    ask(&mut app, "q-lock", &["a", "b"]).await;
    assert_eq!(app.session.questions.len(), 1, "the question is pending");
    assert!(
        !app.is_input_locked(),
        "a pending question must not lock the prompt"
    );

    // The waiting caller is still visible: the sidebar row flags it.
    assert_eq!(
        app.session.attention(),
        codemason_app_core::app::Attention::Waiting,
        "the signal is the sidebar's attention flag, not the input lock"
    );

    assert!(app.answer_question("q-lock", "a"));
    assert!(!app.is_input_locked(), "settling it changes nothing either");
}

/// Asking a question does not take the status line (spec `userquestion`
/// FR-016): a question is not an overlay and does not own the window, so the
/// status keeps reporting what the session is really doing. Before T-007 it
/// was overwritten with `awaiting question`.
#[tokio::test]
async fn test_question_request_leaves_the_status_line_alone() {
    let mut app = support::make_app();
    app.session.session_id = Some(SESSION.to_string());
    let before = app.status.clone();

    ask(&mut app, "q-status", &["a", "b"]).await;

    assert_eq!(
        app.session.questions.len(),
        1,
        "the question did arrive, so the check below is not vacuous"
    );
    assert_eq!(
        app.status, before,
        "asking a question must not rewrite the status line"
    );
    assert!(
        !app.status.contains("awaiting question"),
        "the retired status text never appears: {}",
        app.status
    );
}

/// Settling a question does not force the status back onto `processing`
/// either: with no question term left to undo, claiming the session is
/// working would be a lie for a turn that is not running.
#[tokio::test]
async fn test_settling_a_question_does_not_claim_a_working_status() {
    let mut app = support::make_app();
    app.session.session_id = Some(SESSION.to_string());
    ask(&mut app, "q-settle-status", &["a", "b"]).await;
    let before = app.status.clone();

    assert!(app.answer_question("q-settle-status", "a"));

    assert!(
        app.session.questions.is_empty(),
        "the question settled, so the check below is not vacuous"
    );
    assert_eq!(
        app.status, before,
        "settling a question leaves the status line as it was"
    );
}
