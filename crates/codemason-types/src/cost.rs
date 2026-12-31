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

impl CostState {
    /// The stored spelling, which is also the serde one.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Actual => "actual",
            Self::Estimated => "estimated",
            Self::Partial => "partial",
            Self::Unknown => "unknown",
            Self::Free => "free",
            Self::NotBilled => "not_billed",
        }
    }

    /// Parses a stored spelling; `None` when it is not one of ours.
    #[must_use]
    pub fn parse(stored: &str) -> Option<Self> {
        match stored {
            "actual" => Some(Self::Actual),
            "estimated" => Some(Self::Estimated),
            "partial" => Some(Self::Partial),
            "unknown" => Some(Self::Unknown),
            "free" => Some(Self::Free),
            "not_billed" => Some(Self::NotBilled),
            _ => None,
        }
    }

    /// The state of a turn that was recorded without one, from its cost `usd`.
    ///
    /// Such a turn counted a model without a price as $0, so zero means that
    /// the cost is not known.
    #[must_use]
    pub fn of_unlabelled_cost(usd: f64) -> Self {
        if usd > 0.0 {
            Self::Estimated
        } else {
            Self::Unknown
        }
    }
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

impl CostPurpose {
    /// The stored spelling, which is also the serde one.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Compaction => "compaction",
            Self::GoalCheck => "goal_check",
            Self::SecurityCheck => "security_check",
        }
    }

    /// Parses a stored spelling; `None` when it is not one of ours.
    #[must_use]
    pub fn parse(stored: &str) -> Option<Self> {
        match stored {
            "chat" => Some(Self::Chat),
            "compaction" => Some(Self::Compaction),
            "goal_check" => Some(Self::GoalCheck),
            "security_check" => Some(Self::SecurityCheck),
            _ => None,
        }
    }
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

impl ListPrice {
    /// Whether every rate can be charged: a finite number that is not negative.
    /// A price with a wrong part would give a wrong cost, so it is no price.
    #[must_use]
    pub fn is_usable(&self) -> bool {
        let usable = |rates: [Option<f64>; 4]| {
            let mut rates = rates.into_iter().flatten();
            rates.all(|rate| rate.is_finite() && rate >= 0.0)
        };
        let base = [
            Some(self.input),
            Some(self.output),
            self.cache_read,
            self.cache_write,
        ];
        let tier = |t: &PriceTier| [Some(t.input), Some(t.output), t.cache_read, t.cache_write];
        usable(base) && self.tiers.iter().all(|t| usable(tier(t)))
    }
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

/// What a turn records about its cost besides the tokens and the amount.
///
/// The default says "estimated": it stands for a turn recorded without a state,
/// whose cost came from a price list. That holds only for a cost above zero, so
/// code that reads such a turn takes the state from
/// [`CostState::of_unlabelled_cost`], which calls a cost of zero unknown.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CostDetail {
    /// The turn: the id of its stored row.
    pub run_id: String,
    /// How much is known about the cost.
    pub state: CostState,
    /// Number of requests; 0 for a turn stored before they were counted.
    pub requests: u64,
    /// The part of the input that was read from the cache.
    pub cache_read_tokens: u64,
    /// The part of the input that was written to the cache.
    pub cache_write_tokens: u64,
}

/// What the requests with the same provider, model and purpose used and cost.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct CostPart {
    /// The provider that answered; empty for a turn stored without parts.
    pub provider_id: String,
    /// The model that answered.
    pub model_id: String,
    /// What the requests were made for.
    pub purpose: CostPurpose,
    /// Number of requests; 0 when they were not counted.
    pub requests: u64,
    /// Size of the whole prompts.
    pub input_tokens: u64,
    /// Output tokens, thinking included.
    pub output_tokens: u64,
    /// The part of the input that was read from the cache.
    pub cache_read_tokens: u64,
    /// The part of the input that was written to the cache.
    pub cache_write_tokens: u64,
    /// The sum of the costs that are known; read it together with `state`.
    pub cost_usd: f64,
    /// How much is known about the cost.
    pub state: CostState,
}

/// Sums `requests` by provider, model and purpose, in the order in which each
/// of these first appears.
#[must_use]
pub fn group_parts(requests: &[RequestCost]) -> Vec<CostPart> {
    let mut parts: Vec<CostPart> = Vec::new();
    for request in requests {
        let same = |part: &CostPart| {
            part.provider_id == request.provider_id
                && part.model_id == request.model_id
                && part.purpose == request.purpose
        };
        let index = parts.iter().position(same).unwrap_or_else(|| {
            parts.push(CostPart {
                provider_id: request.provider_id.clone(),
                model_id: request.model_id.clone(),
                purpose: request.purpose,
                state: request.state,
                ..CostPart::default()
            });
            parts.len() - 1
        });
        let part = &mut parts[index];
        part.requests += 1;
        part.input_tokens += request.input_tokens;
        part.output_tokens += request.output_tokens;
        part.cache_read_tokens += request.cache_read_tokens;
        part.cache_write_tokens += request.cache_write_tokens;
        part.cost_usd += request.cost_usd.unwrap_or(0.0);
        part.state = combine_states([part.state, request.state]);
    }
    parts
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
    let (below, amount) = rounded(usd, decimals);
    Some(format!("{prefix}{below}${amount}"))
}

/// Writes `usd` dollars like [`format_cost`] does, without the currency and
/// without how much is known: for a column that says those itself.
#[must_use]
pub fn format_amount(usd: f64, decimals: usize) -> String {
    let (below, amount) = rounded(usd, decimals);
    format!("{below}{amount}")
}

/// Rounds `usd` to `decimals` decimals. An amount above zero that rounds to zero
/// is `<` and the smallest amount.
fn rounded(usd: f64, decimals: usize) -> (&'static str, String) {
    let amount = format!("{usd:.decimals$}");
    if usd > 0.0 && !amount.contains(|c| matches!(c, '1'..='9')) {
        let smallest = 0.1_f64.powf(decimals as f64);
        return ("<", format!("{smallest:.decimals$}"));
    }
    ("", amount)
}
