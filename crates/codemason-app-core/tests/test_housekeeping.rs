//! Tests for `App::housekeeping`, the one background-poll pass both
//! frontends run (the TUI from its event loop, the GUI every frame).
//!
//! The pass must run the gated polls only once `HOUSEKEEPING_INTERVAL` has
//! elapsed, and the ungated tail (memory-count copy, history flush) on every
//! call, exactly as the TUI loop did inline.

use std::sync::Arc;
use std::time::{Duration, Instant};

use codemason_app_core::app::{
    HOUSEKEEPING_INTERVAL, PendingQuestion, QUESTION_COUNTDOWN_TICK, QuestionRequest, SessionView,
};
use codemason_app_core::status_text;

#[path = "support/mod.rs"]
mod support;

/// Move the housekeeping gate back so the next pass is due.
fn make_housekeeping_due(app: &mut codemason_app_core::app::App) {
    app.jobs_last_poll = Instant::now()
        .checked_sub(HOUSEKEEPING_INTERVAL + Duration::from_millis(1))
        .expect("clock");
}

/// Deposit results the gated polls pick up: a failed compaction, a
/// rollback outcome and a websearch engine-test report.
fn deposit_background_results(app: &mut codemason_app_core::app::App) {
    app.session.compact_in_progress = true;
    *app.session.compact_result.lock().expect("compact slot") = Some(Err("boom".to_string()));
    *app.session.rollback_result.lock().expect("rollback slot") = Some(Ok(true));
    app.websearch_test_result
        .lock()
        .expect("websearch slot")
        .push(codemason_app_core::app::WebsearchReport {
            origin_session: None,
            status: "websearch: engine test complete",
            report: "engine ok".to_string(),
        });
}

#[tokio::test]
async fn test_housekeeping_runs_the_gated_polls_when_due() {
    let mut app = support::make_app();
    let processor = Arc::clone(&app.session_processor);
    deposit_background_results(&mut app);
    make_housekeeping_due(&mut app);
    let runs = app.housekeeping_runs;

    app.housekeeping(&processor).await;

    assert_eq!(app.housekeeping_runs, runs + 1);
    assert!(!app.session.compact_in_progress);
    assert!(app.session.compact_result.lock().expect("slot").is_none());
    assert!(app.session.rollback_result.lock().expect("slot").is_none());
    assert!(app.websearch_test_result.lock().expect("slot").is_empty());
    // The websearch poll runs before the compaction poll, whose failure
    // status is the last one written.
    assert_eq!(app.status, status_text::compact_failed("boom"));
}

#[tokio::test]
async fn test_housekeeping_skips_the_gated_polls_until_due() {
    let mut app = support::make_app();
    let processor = Arc::clone(&app.session_processor);
    app.jobs_last_poll = Instant::now();
    deposit_background_results(&mut app);
    let runs = app.housekeeping_runs;

    app.housekeeping(&processor).await;

    assert_eq!(app.housekeeping_runs, runs);
    assert!(app.session.compact_in_progress);
    assert!(app.session.compact_result.lock().expect("slot").is_some());
    assert!(app.session.rollback_result.lock().expect("slot").is_some());
    assert!(!app.websearch_test_result.lock().expect("slot").is_empty());
}

#[tokio::test]
async fn test_housekeeping_runs_the_ungated_tail_every_call() {
    let mut app = support::make_app();
    let processor = Arc::clone(&app.session_processor);
    app.jobs_last_poll = Instant::now();
    // A dirty history with no file configured is cleared by the flush.
    app.history_file_path = None;
    app.history_dirty = true;
    app.history_save_deadline = None;

    app.housekeeping(&processor).await;

    assert!(!app.history_dirty);
}

#[tokio::test]
async fn test_housekeeping_answers_an_expired_background_question() {
    let mut app = support::make_app();
    let processor = Arc::clone(&app.session_processor);
    let mut view = SessionView::new(
        app.session.agent_name.clone(),
        app.session.agent_info.clone(),
        app.session.current_agent_index,
    );
    view.session_id = Some("background-session".to_string());
    view.questions.push(PendingQuestion::new(QuestionRequest {
        id: "q1".to_string(),
        session_id: "background-session".to_string(),
        question: "choose".to_string(),
        options: vec!["first".to_string(), "second".to_string()],
        default_index: Some(0),
        expire_at_ms: Some(1),
        secret: false,
    }));
    app.background.insert_front(view);
    make_housekeeping_due(&mut app);

    app.housekeeping(&processor).await;

    let parked = app.background.iter().next().expect("background view");
    assert!(parked.questions.is_empty());
}

#[test]
fn test_next_timer_due_counts_background_question_deadlines() {
    let mut app = support::make_app();
    assert_eq!(app.next_timer_due(), None);
    let mut view = SessionView::new(
        app.session.agent_name.clone(),
        app.session.agent_info.clone(),
        app.session.current_agent_index,
    );
    view.session_id = Some("background-session".to_string());
    view.questions.push(PendingQuestion::new(QuestionRequest {
        id: "q1".to_string(),
        session_id: "background-session".to_string(),
        question: "choose".to_string(),
        options: vec!["first".to_string()],
        default_index: Some(0),
        expire_at_ms: Some(1),
        secret: false,
    }));
    app.background.insert_front(view);

    assert_eq!(app.next_timer_due(), Some(Duration::ZERO));
}

/// A pending question in the focused session arms the countdown tick even when
/// its own deadline is far away (spec `userquestion` FR-019).
///
/// The widget paints the seconds left before the question settles, so an idle
/// window must wake at least once a second to repaint it; sleeping until the
/// far-off deadline would leave the number frozen. This also holds for a
/// question with no deadline at all, which otherwise arms no timer.
#[test]
fn test_next_timer_due_ticks_while_a_focused_question_is_pending() {
    let mut app = support::make_app();
    let far_future = codemason_app_core::text_utils::now_unix_ms() + 120_000;
    app.session
        .questions
        .push(PendingQuestion::new(QuestionRequest {
            id: "q-countdown".to_string(),
            session_id: "s1".to_string(),
            question: "choose".to_string(),
            options: vec!["first".to_string()],
            default_index: Some(0),
            expire_at_ms: Some(far_future),
            secret: false,
        }));

    assert_eq!(
        app.next_timer_due(),
        Some(QUESTION_COUNTDOWN_TICK),
        "the countdown repaints once a second instead of sleeping to the deadline"
    );

    // A pending question with no deadline still needs a repaint, and before
    // T-008 it armed no timer at all.
    app.session.questions[0].request.expire_at_ms = None;
    assert_eq!(
        app.next_timer_due(),
        Some(QUESTION_COUNTDOWN_TICK),
        "an untimed pending question still arms the countdown tick"
    );
}

/// The countdown tick is a ceiling, never a floor: a deadline closer than one
/// second still wakes at the deadline, so the question settles on time.
#[test]
fn test_next_timer_due_prefers_a_deadline_closer_than_the_tick() {
    let mut app = support::make_app();
    app.session
        .questions
        .push(PendingQuestion::new(QuestionRequest {
            id: "q-soon".to_string(),
            session_id: "s1".to_string(),
            question: "choose".to_string(),
            options: vec!["first".to_string()],
            default_index: Some(0),
            // A deadline already past: zero time is left, not a second.
            expire_at_ms: Some(1),
            secret: false,
        }));

    assert_eq!(
        app.next_timer_due(),
        Some(Duration::ZERO),
        "a due question wakes now, not a tick from now"
    );
}

/// A background session's question costs no countdown wake while it is
/// off-screen (NFR-001), but its own deadline still arms the timer so the
/// housekeeping pass settles it on time.
#[test]
fn test_next_timer_due_does_not_tick_for_an_unfocused_question() {
    let mut app = support::make_app();
    let mut view = SessionView::new(
        app.session.agent_name.clone(),
        app.session.agent_info.clone(),
        app.session.current_agent_index,
    );
    view.session_id = Some("background-countdown".to_string());
    view.questions.push(PendingQuestion::new(QuestionRequest {
        id: "q-parked".to_string(),
        session_id: "background-countdown".to_string(),
        question: "choose".to_string(),
        options: vec!["first".to_string()],
        default_index: Some(0),
        expire_at_ms: Some(codemason_app_core::text_utils::now_unix_ms() + 120_000),
        secret: false,
    }));
    app.background.insert_front(view);

    // Nothing is drawn for it, so no per-second repaint is armed: the next due
    // is its own deadline, far in the future, not the tick.
    let due = app
        .next_timer_due()
        .expect("the parked question's deadline is armed");
    assert!(
        due > QUESTION_COUNTDOWN_TICK,
        "a background question arms no countdown tick, got {due:?}"
    );
}

/// One deadline rule for every question kind (spec `userquestion` FR-019,
/// FR-031): option questions, free-text questions and the masked askpass
/// prompt all arrive timed, so none can block its caller forever.
#[tokio::test]
async fn test_every_question_kind_arrives_with_a_deadline() {
    // An option question and a free-text question.
    for (id, options) in [
        ("q-options", vec!["a".to_string(), "b".to_string()]),
        ("q-free-text", Vec::new()),
    ] {
        let mut app = support::make_app();
        app.session.session_id = Some("s-deadline".to_string());
        app.handle_event(codemason_agent::event::Event::QuestionRequested {
            session_id: "s-deadline".to_string(),
            request_id: id.to_string(),
            question: "pick".to_string(),
            options,
            default_index: None,
            secret: false,
        })
        .await;

        let question = app.session.questions.first().expect("question pending");
        assert!(
            question.request.expire_at_ms.is_some(),
            "{id} must arrive with a deadline"
        );
    }

    // The masked askpass prompt: same rule, though its own helper also has a
    // backstop timeout of its own.
    let mut app = support::make_app();
    app.session.session_id = Some("s-askpass".to_string());
    app.handle_event(codemason_agent::event::Event::QuestionRequested {
        session_id: "s-askpass".to_string(),
        request_id: "askpass-abc".to_string(),
        question: "[sudo] password:".to_string(),
        options: Vec::new(),
        default_index: None,
        secret: true,
    })
    .await;

    let question = app.session.questions.first().expect("askpass pending");
    assert!(question.request.secret, "it is still masked");
    assert!(
        question.request.expire_at_ms.is_some(),
        "the askpass question is timed like any other"
    );
}
