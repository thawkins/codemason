//! The price book: what one request cost.
//!
//! Every screen prices a request here, so they cannot disagree. The first
//! source that has a price wins: the charge the provider reported, the user's
//! `prices`, the user's `cost` of the model, the provider's live price list, and
//! the catalog. Without any of them the cost is unknown, never $0.
//!
//! Dependencies: `codemason_config` (the user's prices), `codemason_llm` (live
//! prices), `codemason_types::cost`.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use codemason_config::{Config, PriceEntry};
use codemason_llm::provider::live_prices;
use codemason_types::cost::{CostState, ListPrice};

use super::catalog::{Catalog, current_catalog};

/// Providers without a charge per token: local models and a ChatGPT login.
const NOT_BILLED: &[&str] = &["ollama", "openai_account"];

/// What one request used, merged from all its usage events.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RequestUsage {
    /// The provider that answered.
    pub provider_id: String,
    /// The model that answered.
    pub model_id: String,
    /// Size of the whole prompt, cache reads and writes included.
    pub input_tokens: u64,
    /// Output tokens, thinking included.
    pub output_tokens: u64,
    /// The part of the input that was read from the cache.
    pub cache_read_tokens: u64,
    /// The part of the input that was written to the cache.
    pub cache_write_tokens: u64,
    /// The charge in USD, when the provider reported one.
    pub reported_usd: Option<f64>,
    /// Whether any usage arrived. Without it the token counts mean nothing.
    pub reported: bool,
}

/// The prices that apply during one turn.
#[derive(Debug, Clone)]
pub struct PriceBook {
    entries: Vec<PriceEntry>,
    /// The user's own `cost` settings, by provider and model.
    model_costs: HashMap<String, HashMap<String, ListPrice>>,
    catalog: Arc<Catalog>,
}

impl PriceBook {
    /// Collects the user's prices from `config`, without those that cannot be
    /// charged ([`ListPrice::is_usable`]), and takes the current catalog. A
    /// refresh of the catalog does not change an existing price book.
    #[must_use]
    pub fn new(config: &Config) -> Self {
        let model_costs = config
            .provider
            .iter()
            .map(|(provider_id, provider)| {
                let costs = provider.models.keys().filter_map(|model_id| {
                    let cost = config.user_model_cost(provider_id, model_id)?;
                    let price = ListPrice {
                        input: cost.input,
                        output: cost.output,
                        ..ListPrice::default()
                    };
                    price.is_usable().then(|| (model_id.clone(), price))
                });
                (provider_id.clone(), costs.collect())
            })
            .collect();
        Self {
            entries: config
                .prices
                .iter()
                .filter(|entry| price_of(entry).is_usable())
                .cloned()
                .collect(),
            model_costs,
            catalog: current_catalog(),
        }
    }

    /// Returns what the request that started at `at` cost in USD, and how much is
    /// known about it. The cost is `None` when it is unknown or not billed.
    #[must_use]
    pub fn price(&self, usage: &RequestUsage, at: DateTime<Utc>) -> (Option<f64>, CostState) {
        let list_price = self.list_price(&usage.provider_id, &usage.model_id, at);
        cost_of(usage, list_price.as_ref())
    }

    /// Whether the cost of a request to a model can be known before it is sent:
    /// it has a price now, or the provider does not charge per token.
    #[must_use]
    pub fn covers(&self, provider_id: &str, model_id: &str) -> bool {
        NOT_BILLED.contains(&provider_id)
            || self.list_price(provider_id, model_id, Utc::now()).is_some()
    }

    /// The price of the first source that has one, at the time `at`.
    pub(super) fn list_price(
        &self,
        provider_id: &str,
        model_id: &str,
        at: DateTime<Utc>,
    ) -> Option<ListPrice> {
        self.entry(provider_id, model_id)
            .or_else(|| self.model_costs.get(provider_id)?.get(model_id).cloned())
            .or_else(|| {
                let listed = self.catalog.price(provider_id, model_id, at);
                match live_prices::lookup(provider_id, model_id) {
                    Some(live) => Some(fill(live, listed)),
                    None => listed,
                }
            })
    }

    /// The user's `prices` entry for a model: one for this provider, else one for
    /// all. If there are several, the last wins.
    fn entry(&self, provider_id: &str, model_id: &str) -> Option<ListPrice> {
        let find = |provider: Option<&str>| {
            self.entries
                .iter()
                .rev()
                .find(|e| e.provider.as_deref() == provider && e.model == model_id)
        };
        find(Some(provider_id)).or_else(|| find(None)).map(price_of)
    }
}

/// The price that an entry of the user's `prices` sets.
fn price_of(entry: &PriceEntry) -> ListPrice {
    ListPrice {
        input: entry.input_per_1m,
        output: entry.output_per_1m,
        cache_read: entry.cache_read_per_1m,
        cache_write: entry.cache_write_per_1m,
        tiers: Vec::new(),
    }
}

/// What `usage` cost in USD at `list_price`, and how much is known about it.
pub(super) fn cost_of(
    usage: &RequestUsage,
    list_price: Option<&ListPrice>,
) -> (Option<f64>, CostState) {
    if NOT_BILLED.contains(&usage.provider_id.as_str()) {
        return (None, CostState::NotBilled);
    }
    let charge = usage.reported_usd.filter(|c| c.is_finite() && *c >= 0.0);
    if let Some(charge) = charge {
        return (Some(charge), CostState::Actual);
    }
    match list_price {
        Some(price) if usage.reported => cost(price, usage),
        _ => (None, CostState::Unknown),
    }
}

/// Adds to a `live` price the cache rates and tiers that it lacks and the
/// catalog's price has: Hugging Face's list has no cache rates, and OpenRouter's
/// no tiers. They belong together only while both have the same base rates; if
/// not, the catalog is out of date for this model and nothing is taken from it.
fn fill(mut live: ListPrice, listed: Option<ListPrice>) -> ListPrice {
    let Some(listed) = listed else { return live };
    if same_rate(live.input, listed.input) && same_rate(live.output, listed.output) {
        live.cache_read = live.cache_read.or(listed.cache_read);
        live.cache_write = live.cache_write.or(listed.cache_write);
        if live.tiers.is_empty() {
            live.tiers = listed.tiers;
        }
    }
    live
}

/// Whether two rates are equal apart from rounding: a live rate can be a price
/// per token times a million, which is not always the exact number.
fn same_rate(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.max(b)
}

/// The cost of `usage` at `price`. The size of its own prompt picks the tier.
fn cost(price: &ListPrice, usage: &RequestUsage) -> (Option<f64>, CostState) {
    let tier = price
        .tiers
        .iter()
        .filter(|tier| usage.input_tokens > tier.above_input_tokens)
        .max_by_key(|tier| tier.above_input_tokens);
    let (input, output, cache_read, cache_write) = match tier {
        Some(t) => (t.input, t.output, t.cache_read, t.cache_write),
        None => (
            price.input,
            price.output,
            price.cache_read,
            price.cache_write,
        ),
    };
    if input == 0.0 && output == 0.0 {
        return (Some(0.0), CostState::Free);
    }
    // Reads and writes are parts of the input. A provider that reports more than
    // the whole must not lead to a negative rest.
    let read = usage.cache_read_tokens.min(usage.input_tokens);
    let written = usage.cache_write_tokens.min(usage.input_tokens - read);
    let fresh = usage.input_tokens - read - written;
    let usd = [
        (fresh, input),
        (read, cache_read.unwrap_or(input)),
        (written, cache_write.unwrap_or(input)),
        (usage.output_tokens, output),
    ]
    .iter()
    .map(|(tokens, rate)| *tokens as f64 * rate)
    .sum::<f64>()
        / 1_000_000.0;
    (Some(usd), CostState::Estimated)
}
