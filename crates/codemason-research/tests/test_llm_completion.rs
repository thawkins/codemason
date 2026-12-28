//! R-16: the shared LLM completion path.
//!
//! One transient provider error used to turn a whole report into the
//! mechanical fallback, a length-limited answer was used as if complete,
//! every call built a fresh provider client, and reported token usage was
//! dropped. Driven through a scripted [`MockLlm`].

use std::time::Duration;

use codemason_llm::llm::StreamEvent;
use codemason_research::{AnalysisEngine, AnalysisOutcome, LlmAnalysisEngine, SourceBody};
use codemason_types::llm::LlmFinishReason;

#[path = "mock_llm.rs"]
mod mock_llm;
use mock_llm::{MockLlm, Reply};

fn engine(mock: &MockLlm) -> LlmAnalysisEngine {
    LlmAnalysisEngine::new(mock.registry(), "mock", "m")
        .with_retry_backoff(Duration::from_millis(1))
}

#[tokio::test]
async fn test_llm_completion_retries_a_transient_error() {
    let mock = MockLlm::new();
    mock.push(Reply::Fail("HTTP 429 Too Many Requests".to_string()));
    mock.push(Reply::text("answer"));
    let text = engine(&mock).complete_raw("q", None, 100).await.unwrap();
    assert_eq!(text, "answer");
    assert_eq!(mock.state().calls(), 2);
}

#[tokio::test]
async fn test_llm_completion_does_not_retry_a_permanent_error() {
    let mock = MockLlm::new();
    mock.push(Reply::Fail("HTTP 401 invalid api key".to_string()));
    mock.push(Reply::text("never used"));
    let err = engine(&mock)
        .complete_raw("q", None, 100)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("401"), "{err}");
    assert_eq!(mock.state().calls(), 1);
}

#[tokio::test]
async fn test_llm_completion_gives_up_after_three_attempts() {
    let mock = MockLlm::new().with_fallback(Reply::Fail("503 overloaded".to_string()));
    let err = engine(&mock)
        .complete_raw("q", None, 100)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("503"), "{err}");
    assert_eq!(mock.state().calls(), 3);
}

#[tokio::test]
async fn test_llm_completion_reuses_one_client_and_counts_usage() {
    let mock = MockLlm::new().with_usage(120, 30);
    let engine = engine(&mock);
    engine.complete_raw("a", None, 100).await.unwrap();
    engine.clone().complete_raw("b", None, 100).await.unwrap();
    assert_eq!(mock.state().clients_created(), 1, "one client per engine");
    let usage = engine.usage();
    assert_eq!(usage.calls, 2);
    assert_eq!(usage.input_tokens, 240);
    assert_eq!(usage.output_tokens, 60);
}

#[tokio::test]
async fn test_llm_completion_reports_a_truncated_synthesis() {
    let answer = "## Executive Summary\n\nAn executive summary.\n\n## Findings\n\n\
         1. **Headline:** Observation summary\n\n**Observation:** obs [#1].\n\n\
         **Analysis:** a.\n\n\
         **Cross-reference / Dependencies:** No direct dependencies.\n\n\
         **Implication:** i.\n";
    let mock = MockLlm::new();
    mock.push(Reply::Text(answer.to_string(), LlmFinishReason::Length));
    let sources = vec![SourceBody {
        index: 1,
        kind: "web".to_string(),
        title: "Source".to_string(),
        path_or_url: "https://example.com".to_string(),
        relevance: String::new(),
        body: "Body.".to_string(),
        published_at: None,
        author: None,
    }];
    let (_result, outcome) = engine(&mock)
        .analyze_with_outcome("topic", &sources)
        .await
        .unwrap();
    assert_eq!(outcome, AnalysisOutcome::LlmTruncated);
}

/// Every end that leaves the answer incomplete counts, not only the limit of
/// its own length.
#[tokio::test]
async fn test_llm_completion_knows_every_cut_off_answer() {
    for (reason, truncated) in [
        (LlmFinishReason::Length, true),
        (LlmFinishReason::ContextWindow, true),
        (LlmFinishReason::Truncation, true),
        (LlmFinishReason::ContentFilter, true),
        (LlmFinishReason::Stop, false),
    ] {
        let mock = MockLlm::new();
        mock.push(Reply::Text("partial".to_string(), reason.clone()));
        let completion = engine(&mock).complete_raw_detailed("q", None, 100).await;
        let completion = completion.unwrap();
        assert_eq!(completion.text, "partial");
        assert_eq!(completion.truncated, truncated, "{reason}");
    }
}

/// Anthropic reports usage after its length stop and then sends a plain
/// finish; neither may be lost.
#[tokio::test]
async fn test_llm_completion_reads_usage_and_length_after_finish() {
    let mock = MockLlm::new();
    mock.push(Reply::Events(vec![
        StreamEvent::TextDelta {
            text: "partial".to_string(),
        },
        StreamEvent::Finish {
            reason: LlmFinishReason::Length,
        },
        StreamEvent::Usage {
            input_tokens: 70,
            output_tokens: 9,
        },
        StreamEvent::Finish {
            reason: LlmFinishReason::Stop,
        },
    ]));
    let engine = engine(&mock);
    let completion = engine.complete_raw_detailed("q", None, 100).await.unwrap();
    assert_eq!(completion.text, "partial");
    assert!(
        completion.truncated,
        "the length stop survives the later finish"
    );
    assert_eq!(engine.usage().input_tokens, 70);
    assert_eq!(engine.usage().output_tokens, 9);
}

/// The callers of the plain form (page summary, title, concepts, deck) have a
/// fallback, and no use for a part of an answer.
#[tokio::test]
async fn test_llm_completion_refuses_a_cut_off_answer_in_its_plain_form() {
    let mock = MockLlm::new().with_fallback(Reply::Text(
        "A title cut".to_string(),
        LlmFinishReason::Length,
    ));
    let engine = engine(&mock);
    let error = engine.complete_raw("q", None, 100).await.unwrap_err();
    assert!(error.to_string().contains("cut off"), "{error}");
    assert!(engine.summarize_title("summary", "topic").await.is_err());
    let page = engine.summarize_page("https://a.example", "body", 50).await;
    assert!(page.is_err(), "{page:?}");
    assert_eq!(mock.state().calls(), 3, "it is not asked again");
}

/// A cut off list still parses when the cut comes after its end.
#[tokio::test]
async fn test_llm_completion_plans_without_a_cut_off_answer() {
    use codemason_research::planner::{LlmPlanner, Planner};
    use codemason_research::{LlmQueryDecomposer, QueryDecomposer};

    for (reason, used) in [
        (LlmFinishReason::Stop, true),
        (LlmFinishReason::Length, false),
    ] {
        let mock = MockLlm::new();
        let reply = |text: &str| mock.push(Reply::Text(text.to_string(), reason.clone()));
        reply(r#"[{"question":"Scripted question?","priority":5}]"#);
        let plan = LlmPlanner::new(mock.registry(), "mock", "m")
            .plan("Rust async runtimes")
            .await
            .unwrap();
        let mut asked = plan.sub_questions.iter();
        let found = asked.any(|q| q.question == "Scripted question?");
        assert_eq!(found, used, "{reason}");

        reply(r#"{"queries":["scripted query"]}"#);
        let queries = LlmQueryDecomposer::new(mock.registry(), "mock", "m")
            .decompose("Rust async runtimes")
            .await
            .unwrap();
        assert_eq!(queries == ["scripted query"], used, "{queries:?}");
    }
}

#[tokio::test]
async fn test_llm_completion_takes_no_subject_from_a_cut_off_answer() {
    for (reason, used) in [
        (LlmFinishReason::Stop, true),
        (LlmFinishReason::Length, false),
    ] {
        let mock = MockLlm::new();
        let text = r#"{"topic": "tokio", "title": "Tokio Runtime"}"#;
        mock.push(Reply::Text(text.to_string(), reason.clone()));
        let subject = engine(&mock).summarize_subject("tokio is a runtime").await;
        assert_eq!(subject.is_some(), used, "{reason}");
    }
}
