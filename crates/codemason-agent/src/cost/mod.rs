//! What requests and turns cost.
//!
//! [`TurnMeter`] records every request of a turn, [`PriceBook`] prices each of
//! them from the first source that has a price, and [`RunCostSummary`] adds up a
//! turn. A cost without a price is unknown; it is never counted as $0.
//! [`start`] keeps the list prices up to date in the background, and
//! [`ollama_account`] reads what is left on an Ollama Cloud account.
//!
//! Dependencies: `codemason_config` (the user's prices), `codemason_llm` (the
//! client trait, live prices), `codemason_types::cost` (the shared types),
//! `reqwest` (the refresh, the account).

use codemason_types::cost::{CostDetail, CostState, RequestCost, combine_states};

mod catalog;
mod meter;
pub mod ollama_account;
mod price;
mod refresh;

pub use catalog::{
    Catalog, CatalogError, catalog_file, current_catalog, forget_catalog, install_catalog,
};
pub use meter::TurnMeter;
pub use price::{PriceBook, RequestUsage};
pub use refresh::{
    Attempts, RefreshError, RefreshOutcome, RefreshSource, last_refresh_failed, next_delay,
    refresh_once, start,
};

/// What a completed agent run used and cost: the numbers of
/// `Event::RunCostSummary`.
#[derive(Debug, Clone, PartialEq)]
pub struct RunCostSummary {
    /// Total input/prompt tokens across all requests.
    pub total_input_tokens: u64,
    /// Total output/completion tokens across all requests.
    pub total_output_tokens: u64,
    /// The part of the cost that is known, in USD; read it with `detail.state`.
    pub total_cost_usd: f64,
    /// The state of the cost, the number of requests and the cached tokens.
    pub detail: CostDetail,
}

impl RunCostSummary {
    /// Adds up the `requests` of the run `run_id`.
    ///
    /// A run that sent nothing is not billed: as unknown it would make every sum
    /// that it is part of a lower limit.
    #[must_use]
    pub fn new(run_id: &str, requests: &[RequestCost]) -> Self {
        let sum = |tokens: fn(&RequestCost) -> u64| requests.iter().map(tokens).sum();
        let state = if requests.is_empty() {
            CostState::NotBilled
        } else {
            combine_states(requests.iter().map(|request| request.state))
        };
        Self {
            total_input_tokens: sum(|request| request.input_tokens),
            total_output_tokens: sum(|request| request.output_tokens),
            // Not `sum()`, which is -0.0 for nothing.
            total_cost_usd: requests
                .iter()
                .filter_map(|request| request.cost_usd)
                .fold(0.0, |total, cost| total + cost),
            detail: CostDetail {
                run_id: run_id.to_string(),
                state,
                requests: requests.len() as u64,
                cache_read_tokens: sum(|request| request.cache_read_tokens),
                cache_write_tokens: sum(|request| request.cache_write_tokens),
            },
        }
    }
}
