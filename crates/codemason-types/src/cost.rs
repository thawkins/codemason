//! What a request or a turn cost: the types every screen shares, how the
//! states of several requests combine, and how a cost is written.
//!
//! Prices are USD per 1,000,000 tokens. Input is the whole prompt; cache reads
//! and writes are parts of it. Dependencies: `serde`.

use serde::{Deserialize, Serialize};

/// How much is known about a cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostState {
    /// The provider reported the charge.
    Actual,
    /// Priced from a price list.
    #[default]
    Estimated,
    /// Some requests have no price, so the amount is a lower limit.
    Partial,
    /// No price is known.
    Unknown,
    /// The price list says the model is free.
    Free,
    /// A local model or a subscription login: there is no charge per token.
    NotBilled,
}

/// What a request was made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostPurpose {
    /// A step of the conversation.
    #[default]
    Chat,
    /// A summary that shortens the conversation.
    Compaction,
    /// The check whether the goal is reached.
    GoalCheck,
    /// The security check of a proposed tool call.
    SecurityCheck,
}

/// The list price of a model, in USD per 1,000,000 tokens.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ListPrice {
    /// Input tokens.
    pub input: f64,
    /// Output tokens, thinking included.
    pub output: f64,
    /// Input tokens read from the cache; `None` means the input rate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<f64>,
    /// Input tokens written to the cache; `None` means the input rate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write: Option<f64>,
    /// Other rates for large prompts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tiers: Vec<PriceTier>,
}

/// The rates of a request whose whole prompt is larger than a limit.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PriceTier {
    /// The tier applies when the prompt has more tokens than this.
    pub above_input_tokens: u64,
    /// Input tokens.
    pub input: f64,
    /// Output tokens, thinking included.
    pub output: f64,
    /// Input tokens read from the cache; `None` means the tier's input rate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<f64>,
    /// Input tokens written to the cache; `None` means the tier's input rate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write: Option<f64>,
}

/// What one request used and cost.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RequestCost {
    /// The provider that answered.
    pub provider_id: String,
    /// The model that answered.
    pub model_id: String,
    /// What the request was made for.
    pub purpose: CostPurpose,
    /// Size of the whole prompt.
    pub input_tokens: u64,
    /// Output tokens, thinking included.
    pub output_tokens: u64,
    /// The part of the input that was read from the cache.
    pub cache_read_tokens: u64,
    /// The part of the input that was written to the cache.
    pub cache_write_tokens: u64,
    /// The cost, or `None` when it is not known or not billed.
    pub cost_usd: Option<f64>,
    /// How much is known about the cost.
    pub state: CostState,
}

/// Returns the state of a sum of costs that have the given `states`.
///
/// `NotBilled` parts do not count unless there is nothing else. A mix of free
/// and unknown parts is `Unknown`: "at least $0" would show an unknown cost as
/// nothing. Without any part the cost is `Unknown`.
#[must_use]
pub fn combine_states(states: impl IntoIterator<Item = CostState>) -> CostState {
    let (mut actual, mut estimated, mut partial) = (false, false, false);
    let (mut unknown, mut free, mut not_billed) = (false, false, false);
    for state in states {
        match state {
            CostState::Actual => actual = true,
            CostState::Estimated => estimated = true,
            CostState::Partial => partial = true,
            CostState::Unknown => unknown = true,
            CostState::Free => free = true,
            CostState::NotBilled => not_billed = true,
        }
    }
    if partial || (unknown && (actual || estimated)) {
        CostState::Partial
    } else if unknown {
        CostState::Unknown
    } else if estimated {
        CostState::Estimated
    } else if actual {
        CostState::Actual
    } else if free {
        CostState::Free
    } else if not_billed {
        CostState::NotBilled
    } else {
        CostState::Unknown
    }
}

/// Writes a cost of `usd` dollars for the user, with `decimals` decimals.
///
/// Returns `None` for `NotBilled`, where only tokens are shown. A cost above
/// zero that rounds to zero is written as less than the smallest amount, and a
/// partial cost of zero as unknown, so neither reads as $0.
#[must_use]
pub fn format_cost(state: CostState, usd: f64, decimals: usize) -> Option<String> {
    let prefix = match state {
        CostState::Actual => "",
        CostState::Estimated => "~",
        CostState::Partial if usd > 0.0 => "at least ",
        CostState::Partial | CostState::Unknown => return Some("cost unknown".to_string()),
        CostState::Free => return Some("free".to_string()),
        CostState::NotBilled => return None,
    };
    let amount = format!("{usd:.decimals$}");
    let rounds_to_zero = usd > 0.0 && !amount.contains(|c| matches!(c, '1'..='9'));
    if rounds_to_zero {
        let smallest = 0.1_f64.powf(decimals as f64);
        return Some(format!("{prefix}<${smallest:.decimals$}"));
    }
    Some(format!("{prefix}${amount}"))
}
