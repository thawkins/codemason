//! Tests for the two question blocks of the transcript block model (spec
//! `userquestion` FR-002, FR-005).
//!
//! A pending question is a `TranscriptBlock::Question` carrying the request
//! id, the question, its options, the resolved default, the deadline and the
//! secret flag; a question that has settled is a
//! `TranscriptBlock::QuestionSettled` naming what was asked, the answer that
//! was sent and the outcome. Neither is ever folded into an activity group, so
//! no verbosity can hide the one block the user has to act on.

use codemason_app_core::activity::{ActivityGroup, group_activity};
use codemason_app_core::app::{PendingQuestion, QuestionOutcome, QuestionRequest, SettledQuestion};
use codemason_app_core::message_blocks::TranscriptBlock;
use codemason_app_core::styled::StyledLine;
use codemason_app_core::transcript_prefs::Verbosity;

/// A request with `id`, `options`, `default_index` and `secret`.
fn request(
    id: &str,
    options: &[&str],
    default_index: Option<usize>,
    secret: bool,
) -> QuestionRequest {
    QuestionRequest {
        id: id.to_string(),
        session_id: "session-blocks".to_string(),
        question: format!("question {id}?"),
        options: options.iter().map(|o| (*o).to_string()).collect(),
        default_index,
        expire_at_ms: Some(1_700_000_000_000),
        secret,
    }
}

#[test]
fn test_question_block_carries_request_id_options_and_resolved_default() {
    let block = TranscriptBlock::question(&request("q-1", &["pytest", "jest"], Some(1), false));
    assert_eq!(
        block,
        TranscriptBlock::Question {
            request_id: "q-1".to_string(),
            question: "question q-1?".to_string(),
            options: vec!["pytest".to_string(), "jest".to_string()],
            default_index: Some(1),
            expire_at_ms: Some(1_700_000_000_000),
            secret: false,
        }
    );
}

#[test]
fn test_question_block_resolves_an_out_of_range_default_and_omits_it_without_options() {
    let clamped = TranscriptBlock::question(&request("q-2", &["pytest", "jest"], Some(9), false));
    let TranscriptBlock::Question { default_index, .. } = &clamped else {
        panic!("expected a pending question block, got {clamped:?}");
    };
    assert_eq!(*default_index, Some(1), "the default must be clamped");

    let free_text = TranscriptBlock::question(&request("q-3", &[], Some(2), false));
    assert_eq!(
        free_text,
        TranscriptBlock::Question {
            request_id: "q-3".to_string(),
            question: "question q-3?".to_string(),
            options: Vec::new(),
            default_index: None,
            expire_at_ms: Some(1_700_000_000_000),
            secret: false,
        }
    );
}

#[test]
fn test_question_block_sanitises_its_text_and_options() {
    let mut req = request("q-4", &["pytest"], None, false);
    req.question = "\x1b]0;evil\x07which framework?".to_string();
    req.options = vec!["\x1b[2Jpytest".to_string()];
    let block = TranscriptBlock::question(&req);
    let TranscriptBlock::Question {
        question, options, ..
    } = &block
    else {
        panic!("expected a pending question block, got {block:?}");
    };
    assert_eq!(question, "which framework?");
    assert_eq!(options, &["pytest".to_string()]);
}

#[test]
fn test_question_block_plain_text_is_the_question_then_its_options() {
    let block = TranscriptBlock::question(&request("q-5", &["pytest", "jest"], Some(1), false));
    assert_eq!(block.plain_text(), "question q-5?\n  pytest\n  jest");
    let free_text = TranscriptBlock::question(&request("q-6", &[], None, false));
    assert_eq!(free_text.plain_text(), "question q-6?");
}

#[test]
fn test_settled_question_block_names_the_answer_and_outcome() {
    let pending = PendingQuestion::new(request("q-7", &["pytest", "jest"], Some(1), false));
    let record = SettledQuestion::new(&pending, "jest".to_string(), QuestionOutcome::Answered);
    let block = TranscriptBlock::question_settled(&record);
    assert_eq!(
        block,
        TranscriptBlock::QuestionSettled {
            request_id: "q-7".to_string(),
            question: "question q-7?".to_string(),
            response: "jest".to_string(),
            outcome: QuestionOutcome::Answered,
            secret: false,
        }
    );
    assert_eq!(
        block.plain_text(),
        "question q-7?\nAnswer: jest\nanswered",
        "the settled record's text names the answer and the outcome"
    );
}

#[test]
fn test_settled_question_block_never_carries_a_secret_answer() {
    let pending = PendingQuestion::new(request("q-8", &[], None, true));
    let record = SettledQuestion::new(&pending, "hunter2".to_string(), QuestionOutcome::Answered);
    let block = TranscriptBlock::question_settled(&record);
    let TranscriptBlock::QuestionSettled {
        response, secret, ..
    } = &block
    else {
        panic!("expected a settled question block, got {block:?}");
    };
    assert!(secret);
    assert_eq!(response, "", "a password must not reach the transcript");
    assert_eq!(
        block.plain_text(),
        "question q-8?\nAnswer: (secret answer, not shown)\nanswered"
    );
}

#[test]
fn test_settled_question_block_labels_each_outcome() {
    let pending = PendingQuestion::new(request("q-9", &["pytest"], None, false));
    let expected = [
        (QuestionOutcome::Answered, "answered"),
        (QuestionOutcome::Dismissed, "dismissed"),
        (QuestionOutcome::TimedOut, "timed out"),
    ];
    for (outcome, label) in expected {
        let record = SettledQuestion::new(&pending, "pytest".to_string(), outcome);
        let block = TranscriptBlock::question_settled(&record);
        assert!(
            block.plain_text().ends_with(label),
            "the record's text must end with {label:?}, got {:?}",
            block.plain_text()
        );
    }
}

#[test]
fn test_a_question_block_is_never_folded_into_an_activity_group() {
    let blocks = vec![
        TranscriptBlock::Markdown("looking".to_string()),
        TranscriptBlock::question(&request("q-10", &["pytest"], None, false)),
        TranscriptBlock::Thinking(vec![StyledLine::plain("hmm")]),
    ];
    for verbosity in [Verbosity::Low, Verbosity::Medium, Verbosity::High] {
        let grouped = group_activity(blocks.clone(), verbosity);
        assert!(
            grouped
                .iter()
                .any(|b| matches!(b, TranscriptBlock::Question { .. })),
            "{verbosity:?} must leave a pending question as its own block"
        );
        for block in &grouped {
            if let TranscriptBlock::Activity(group) = block {
                assert!(
                    !group
                        .items
                        .iter()
                        .any(|i| matches!(i, TranscriptBlock::Question { .. })),
                    "{verbosity:?} must not fold a question into a group"
                );
            }
        }
    }
}

#[test]
fn test_an_activity_group_counts_no_question_as_activity() {
    // A group built directly (a renderer's own construction) still reports no
    // activity from a question, so a label never claims work that did not
    // happen.
    let group = ActivityGroup::new(vec![
        TranscriptBlock::question(&request("q-11", &["pytest"], None, false)),
        TranscriptBlock::question_settled(&SettledQuestion::new(
            &PendingQuestion::new(request("q-12", &["jest"], None, false)),
            "jest".to_string(),
            QuestionOutcome::Answered,
        )),
    ]);
    assert_eq!(group.summary.label(), "");
}
