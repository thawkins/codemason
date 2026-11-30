//! Tests for resolving a question's default from the word "recommended" (spec
//! `userquestion` FR-024).
//!
//! The tool call may name an explicit default, but it often does not. When it
//! names none and an option's text contains "recommended", that option is the
//! question's default: the row the widget seeds its selection with, the option
//! a timeout answers with, and the option a settled timed-out record names.
//! These tests hold the app-core half of that: a request arriving with
//! `default_index: None` and an option saying "recommended" resolves to it, and
//! the resolution stays one value across the seeded selection, the block the
//! widget draws and the timeout answer.

#[path = "support/mod.rs"]
mod support;

use codemason_agent::event::Event;
use codemason_app_core::app::{App, QuestionOutcome, QuestionRequest};
use codemason_app_core::message_blocks::TranscriptBlock;

/// The focused session's id.
const SESSION: &str = "session-recommended";

/// The App with [`SESSION`] focused and nothing pending.
fn app() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some(SESSION.to_string());
    app
}

/// The agent asks question `id` with `options` and no explicit default, so the
/// "recommended" rule decides.
async fn ask_unnamed(app: &mut App, id: &str, options: &[&str]) {
    app.handle_event(Event::QuestionRequested {
        session_id: SESSION.to_string(),
        request_id: id.to_string(),
        question: format!("question {id}?"),
        options: options.iter().map(ToString::to_string).collect(),
        default_index: None,
        secret: false,
    })
    .await;
}

/// A request with `options`, `default_index` and no deadline.
fn request(options: &[&str], default_index: Option<usize>) -> QuestionRequest {
    QuestionRequest {
        id: "q-1".to_string(),
        session_id: SESSION.to_string(),
        question: "which framework?".to_string(),
        options: options.iter().map(|o| (*o).to_string()).collect(),
        default_index,
        expire_at_ms: None,
        secret: false,
    }
}

#[test]
fn test_resolved_default_is_the_recommended_option() {
    let req = request(&["pytest", "jest (recommended)", "junit"], None);
    assert_eq!(
        req.resolved_default_index(),
        1,
        "no named default, so the recommended option wins"
    );
}

#[test]
fn test_resolved_default_ignores_the_case_of_the_word() {
    let req = request(&["pytest", "JEST (Recommended)"], None);
    assert_eq!(req.resolved_default_index(), 1);
}

#[test]
fn test_a_named_default_beats_the_recommended_option() {
    let req = request(&["pytest", "jest (recommended)", "junit"], Some(2));
    assert_eq!(req.resolved_default_index(), 2, "the named row is honoured");
}

#[test]
fn test_no_recommended_option_falls_back_to_the_first() {
    let req = request(&["pytest", "jest"], None);
    assert_eq!(req.resolved_default_index(), 0);
}

#[tokio::test]
async fn test_an_arriving_question_with_no_named_default_seeds_the_recommended_option() {
    let mut app = app();
    ask_unnamed(&mut app, "q-1", &["pytest", "jest (recommended)", "junit"]).await;

    let pending = app
        .session
        .questions
        .first()
        .expect("the question is pending");
    assert_eq!(
        pending.selected_index, 1,
        "the widget starts on the recommended option, not the first one"
    );
}

#[tokio::test]
async fn test_the_block_drawn_for_an_arriving_question_marks_the_recommended_option() {
    let mut app = app();
    ask_unnamed(&mut app, "q-1", &["pytest", "jest (recommended)", "junit"]).await;

    let pending = app
        .session
        .questions
        .first()
        .expect("the question is pending");
    let block = TranscriptBlock::question(&pending.request);
    let TranscriptBlock::Question {
        options,
        default_index,
        ..
    } = &block
    else {
        panic!("expected a pending question block, got {block:?}");
    };
    let marked = default_index.and_then(|index| options.get(index));
    assert_eq!(
        marked.map(String::as_str),
        Some("jest (recommended)"),
        "the (default) marker lands on the recommended option"
    );
}

#[tokio::test]
async fn test_a_timeout_answers_with_the_recommended_option() {
    let mut app = app();
    // A request built directly, so it carries a deadline in the past and the
    // sweep settles it at once.
    app.session
        .questions
        .push(codemason_app_core::app::PendingQuestion::new(
            QuestionRequest {
                expire_at_ms: Some(1_000),
                ..request(&["pytest", "jest (recommended)", "junit"], None)
            },
        ));

    app.poll_question_expiry();

    let record = app
        .session
        .settled_questions
        .last()
        .expect("the timed-out question is recorded");
    assert_eq!(record.outcome, QuestionOutcome::TimedOut);
    assert_eq!(
        record.response, "jest (recommended)",
        "a timeout answers the same default the widget marks"
    );
}

#[tokio::test]
async fn test_a_question_with_no_options_has_no_default_to_mark() {
    let mut app = app();
    ask_unnamed(&mut app, "q-1", &[]).await;

    let pending = app
        .session
        .questions
        .first()
        .expect("the question is pending");
    let block = TranscriptBlock::question(&pending.request);
    let TranscriptBlock::Question { default_index, .. } = &block else {
        panic!("expected a pending question block, got {block:?}");
    };
    assert_eq!(
        *default_index, None,
        "a free-text question has no option to mark"
    );
}
