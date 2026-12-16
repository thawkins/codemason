//! Tests for the per-session settled-record list (spec `userquestion` FR-005,
//! FR-030).
//!
//! A question that stops being pending is replaced by a settled record naming
//! what was asked, the answer that was sent and how it ended, kept in
//! `SessionView::settled_questions` so the transcript can draw it. The list is
//! capped, oldest first out, and a request that is no longer pending must be
//! findable there rather than drawn as a widget.

use codemason_app_core::app::{
    Attention, PendingQuestion, PlanApprovalState, QuestionOutcome, QuestionRequest,
    SETTLED_QUESTIONS_MAX, SessionView, SettledQuestion,
};

/// A pending question with `id`, `options` and `secret`.
fn pending(id: &str, options: &[&str], secret: bool) -> PendingQuestion {
    PendingQuestion::new(QuestionRequest {
        id: id.to_string(),
        session_id: "session-settled".to_string(),
        question: format!("question {id}?"),
        options: options.iter().map(ToString::to_string).collect(),
        default_index: if options.is_empty() { None } else { Some(0) },
        expire_at_ms: None,
        secret,
    })
}

/// A view for one session, with nothing pending and nothing settled.
fn view() -> SessionView {
    let mut view = SessionView::new(
        "general".to_string(),
        codemason_agent::agent::AgentInfo::default(),
        0,
    );
    view.session_id = Some("session-settled".to_string());
    view
}

#[test]
fn test_settled_questions_starts_empty() {
    let view = view();
    assert_eq!(view.settled_questions.len(), 0);
    assert!(view.settled_question("q-1").is_none());
}

#[test]
fn test_settle_question_records_question_answer_and_outcome() {
    let mut view = view();
    let question = pending("q-1", &["pytest", "jest"], false);

    view.settle_question(SettledQuestion::new(
        &question,
        "pytest".to_string(),
        QuestionOutcome::Answered,
    ));

    assert_eq!(view.settled_questions.len(), 1);
    let record = view.settled_question("q-1").expect("record for q-1");
    assert_eq!(record.request_id, "q-1");
    assert_eq!(record.question, "question q-1?");
    assert_eq!(record.response, "pytest");
    assert_eq!(record.outcome, QuestionOutcome::Answered);
    assert_eq!(record.outcome.label(), "answered");
    assert!(!record.secret);
}

#[test]
fn test_settled_records_read_in_the_order_questions_settled() {
    let mut view = view();
    for (id, response, outcome) in [
        ("q-1", "pytest", QuestionOutcome::Answered),
        (
            "q-2",
            "[User dismissed question]",
            QuestionOutcome::Dismissed,
        ),
        ("q-3", "jest", QuestionOutcome::TimedOut),
    ] {
        let question = pending(id, &["pytest", "jest"], false);
        view.settle_question(SettledQuestion::new(
            &question,
            response.to_string(),
            outcome,
        ));
    }

    let ids: Vec<&str> = view
        .settled_questions
        .iter()
        .map(|r| r.request_id.as_str())
        .collect();
    assert_eq!(ids, ["q-1", "q-2", "q-3"]);
    assert_eq!(
        view.settled_question("q-2").map(|r| r.outcome),
        Some(QuestionOutcome::Dismissed)
    );
}

#[test]
fn test_settled_records_are_capped_dropping_the_oldest() {
    let mut view = view();
    let total = SETTLED_QUESTIONS_MAX + 5;
    for index in 0..total {
        let id = format!("q-{index}");
        let question = pending(&id, &["only"], false);
        view.settle_question(SettledQuestion::new(
            &question,
            "only".to_string(),
            QuestionOutcome::Answered,
        ));
    }

    assert_eq!(view.settled_questions.len(), SETTLED_QUESTIONS_MAX);
    assert_eq!(
        view.settled_questions
            .first()
            .map(|r| r.request_id.as_str()),
        Some("q-5"),
        "the five oldest records are dropped"
    );
    assert_eq!(
        view.settled_questions.last().map(|r| r.request_id.as_str()),
        Some(format!("q-{}", total - 1).as_str()),
        "the newest record is kept"
    );
    assert!(view.settled_question("q-0").is_none());
    assert!(
        view.settled_question(&format!("q-{}", total - 1)).is_some(),
        "the newest request still resolves to its record"
    );
}

#[test]
fn test_settling_the_same_request_twice_keeps_one_record() {
    let mut view = view();
    let question = pending("q-1", &["pytest", "jest"], false);

    view.settle_question(SettledQuestion::new(
        &question,
        "pytest".to_string(),
        QuestionOutcome::Answered,
    ));
    // A late echo of the same answer resolves the same request again.
    view.settle_question(SettledQuestion::new(
        &question,
        "jest".to_string(),
        QuestionOutcome::Answered,
    ));

    assert_eq!(view.settled_questions.len(), 1, "no duplicate card");
    assert_eq!(
        view.settled_question("q-1").map(|r| r.response.as_str()),
        Some("pytest"),
        "the first record stands"
    );
}

#[test]
fn test_secret_question_records_no_answer_text() {
    let mut view = view();
    let question = pending("askpass", &[], true);

    view.settle_question(SettledQuestion::new(
        &question,
        "hunter2".to_string(),
        QuestionOutcome::Answered,
    ));

    let record = view.settled_question("askpass").expect("record");
    assert!(record.secret);
    assert_eq!(
        record.response, "",
        "a credential's text never reaches the transcript"
    );
    assert_eq!(record.outcome, QuestionOutcome::Answered);
}

#[test]
fn test_outcome_labels() {
    assert_eq!(QuestionOutcome::Answered.label(), "answered");
    assert_eq!(QuestionOutcome::Dismissed.label(), "dismissed");
    assert_eq!(QuestionOutcome::TimedOut.label(), "timed out");
}

#[test]
fn test_settled_question_is_not_pending() {
    let mut view = view();
    let question = pending("q-1", &["pytest"], false);
    view.questions.push(question.clone());
    view.questions.retain(|q| q.id() != "q-1");
    view.settle_question(SettledQuestion::new(
        &question,
        "pytest".to_string(),
        QuestionOutcome::Answered,
    ));

    assert!(
        view.settled_question("q-1").is_some(),
        "a settled request resolves to its record"
    );
    assert!(
        !view.questions.iter().any(|q| q.id() == "q-1"),
        "and is no longer pending (FR-030)"
    );
}

#[test]
fn test_attention_ignores_settled_records() {
    let mut view = view();
    let question = pending("q-1", &["pytest"], false);
    view.settle_question(SettledQuestion::new(
        &question,
        "pytest".to_string(),
        QuestionOutcome::Answered,
    ));

    assert_eq!(
        view.attention(),
        codemason_app_core::app::Attention::Idle,
        "a settled record is not a pending attention request"
    );
}

#[test]
fn test_attention_plan_pending_is_waiting() {
    let mut view = view();
    assert!(!view.is_processing);
    view.plan_approval_pending = Some(PlanApprovalState {
        plan_text: "the plan".to_string(),
        anchor: None,
    });

    assert_eq!(
        view.attention(),
        Attention::Waiting,
        "a plan awaiting review blocks the session like a question"
    );
}

#[test]
fn test_attention_running_while_processing() {
    let mut view = view();
    view.is_processing = true;

    assert_eq!(view.attention(), Attention::Running);
}

#[test]
fn test_attention_error_beats_unread() {
    let mut view = view();
    view.errored = true;
    view.unread = true;

    assert_eq!(
        view.attention(),
        Attention::Error,
        "a failed background run reads Error, not Unread"
    );
}
