//! External tests for `tests` from `crates/codemason-agent/src/cost/mod.rs`
//!
//! Relocated from the inline `#[cfg(test)]` module.

use codemason_agent::cost::{PriceBook, RequestUsage, RunCostSummary};
use codemason_types::cost::{CostDetail, CostState, RequestCost};

/// A request to `model_id` of `provider_id`, at the prices of this test.
fn request(provider_id: &str, model_id: &str, input: u64, output: u64) -> RequestCost {
    let config = serde_json::json!({"prices": [
        {"model": "gpt-4o", "input_per_1m": 2.5, "output_per_1m": 10.0},
        {"model": "gpt-4o-mini", "input_per_1m": 0.15, "output_per_1m": 0.6},
        {"model": "gemini-2.0-flash", "input_per_1m": 0.1, "output_per_1m": 0.4},
        {"model": "custom-model", "input_per_1m": 1.0, "output_per_1m": 4.0},
    ]});
    crate::pin_catalog();
    let book = PriceBook::new(&serde_json::from_value(config).expect("config"));
    let usage = RequestUsage {
        provider_id: provider_id.to_string(),
        model_id: model_id.to_string(),
        input_tokens: input,
        output_tokens: output,
        reported: true,
        ..RequestUsage::default()
    };
    let (cost_usd, state) = book.price(&usage, chrono::Utc::now());
    RequestCost {
        provider_id: usage.provider_id,
        model_id: usage.model_id,
        input_tokens: input,
        output_tokens: output,
        cost_usd,
        state,
        ..RequestCost::default()
    }
}

#[test]
fn test_empty_usage_log_returns_zero_summary() {
    let summary = RunCostSummary::new("run", &[]);
    assert_eq!(summary.total_input_tokens, 0);
    assert_eq!(summary.total_output_tokens, 0);
    // Not -0.0, which would be written as "-0.0000".
    assert_eq!(summary.total_cost_usd.to_bits(), 0.0_f64.to_bits());
    let detail = CostDetail {
        run_id: "run".to_string(),
        state: CostState::NotBilled,
        ..CostDetail::default()
    };
    assert_eq!(summary.detail, detail);
}

#[test]
fn test_known_model_computes_expected_cost() {
    let summary = RunCostSummary::new("run", &[request("openai", "gpt-4o", 1_000_000, 500_000)]);
    assert_eq!(summary.total_input_tokens, 1_000_000);
    assert_eq!(summary.total_output_tokens, 500_000);
    // $2.50 + $5.00
    assert!((summary.total_cost_usd - 7.50).abs() < 0.0001);
}

#[test]
fn test_multiple_records_accumulate() {
    let summary = RunCostSummary::new(
        "run",
        &[
            request("gemini", "gemini-2.0-flash", 2_000_000, 1_000_000),
            request("openai", "gpt-4o-mini", 1_000_000, 1_000_000),
        ],
    );
    assert_eq!(summary.total_input_tokens, 3_000_000);
    assert_eq!(summary.total_output_tokens, 2_000_000);
    // Gemini: 2M * $0.10 + 1M * $0.40 = $0.60
    // OpenAI: 1M * $0.15 + 1M * $0.60 = $0.75
    assert!((summary.total_cost_usd - 1.35).abs() < 0.0001);
    assert_eq!(summary.detail.requests, 2);
    assert_eq!(summary.detail.state, CostState::Estimated);
}

#[test]
fn test_unknown_model_counts_tokens_with_zero_cost() {
    let unknown = request("openai", "unknown-model-xyz", 1_000_000, 1_000_000);
    let summary = RunCostSummary::new("run", std::slice::from_ref(&unknown));
    assert_eq!(summary.total_input_tokens, 1_000_000);
    assert_eq!(summary.total_output_tokens, 1_000_000);
    assert!(summary.total_cost_usd.abs() < f64::EPSILON);
    assert_eq!(summary.detail.state, CostState::Unknown);

    // Beside a request with a price, the sum is a lower limit.
    let known = request("openai", "gpt-4o", 1_000_000, 0);
    let summary = RunCostSummary::new("run", &[unknown, known]);
    assert!((summary.total_cost_usd - 2.5).abs() < 0.0001);
    assert_eq!(summary.detail.state, CostState::Partial);
}

#[test]
fn test_ollama_is_zero_cost() {
    let summary = RunCostSummary::new(
        "run",
        &[request("ollama", "ollama", 10_000_000, 10_000_000)],
    );
    assert_eq!(summary.total_input_tokens, 10_000_000);
    assert_eq!(summary.total_output_tokens, 10_000_000);
    assert!(summary.total_cost_usd.abs() < f64::EPSILON);
    assert_eq!(summary.detail.state, CostState::NotBilled);
}

#[test]
fn test_custom_price_table_overrides_builtin() {
    let summary = RunCostSummary::new(
        "run",
        &[request("openai", "custom-model", 2_000_000, 500_000)],
    );
    assert!((summary.total_cost_usd - 4.0).abs() < 0.0001);
}
