//! R-12: the synthesis prompt fits the model's context window.
//!
//! Without a configured chunk threshold every source went into one prompt,
//! so a large run overflowed the context window. The engine now derives a
//! character budget from the model's context window (the cluster default
//! when the model is unknown), splits the sources into chunks that fit it,
//! and sends the chunks concurrently.

use std::time::Duration;

use codemason_research::{
    AnalysisEngine, DEFAULT_CONTEXT_WINDOW_TOKENS, LlmAnalysisEngine, SourceBody,
    estimate_max_payload_bytes,
};

#[path = "mock_llm.rs"]
mod mock_llm;
use mock_llm::MockLlm;

fn source(index: usize) -> SourceBody {
    SourceBody {
        index,
        kind: "web".to_string(),
        title: format!("Source {index}"),
        path_or_url: format!("https://example.com/{index}"),
        relevance: "High".to_string(),
        body: format!("Evidence about async runtimes number {index}. ").repeat(250),
        published_at: None,
        author: None,
    }
}

#[tokio::test]
async fn test_synthesis_budget_chunks_a_large_run_to_fit_the_context() {
    let mock = MockLlm::new().with_delay(Duration::from_millis(200));
    let engine = LlmAnalysisEngine::new(mock.registry(), "mock", "unknown-model");
    let sources: Vec<SourceBody> = (1..=200).map(source).collect();

    engine
        .analyze_with_outcome("Rust async runtimes", &sources)
        .await
        .expect("synthesis succeeds");

    // The prompt plus the 8192-token answer must fit the default window.
    let limit = estimate_max_payload_bytes(DEFAULT_CONTEXT_WINDOW_TOKENS) - 8192 * 4;
    let prompts = mock.state().prompts();
    assert!(
        prompts.len() >= 2,
        "200 large sources need more than one call"
    );
    for prompt in &prompts {
        assert!(
            prompt.len() <= limit,
            "a prompt of {} chars exceeds the {limit}-char budget",
            prompt.len()
        );
    }
    // Every source is still cited somewhere.
    for index in [1, 100, 200] {
        let header = format!("Source [#{index}]");
        assert!(
            prompts.iter().any(|p| p.contains(&header)),
            "source {index} reached no prompt"
        );
    }
    assert!(
        mock.state().peak_in_flight() >= 2,
        "the chunks are sent concurrently"
    );
}
