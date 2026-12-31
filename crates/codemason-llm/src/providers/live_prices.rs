//! The list prices that providers published in this run of codemason.
//!
//! OpenRouter and Hugging Face put prices in their model lists. Discovery
//! records them here, and costing looks them up. A model that is not here has
//! no known live price, which is not the same as a free one: `ModelInfo::cost`
//! cannot tell the two apart. Dependencies: `codemason_types::cost`.

use std::collections::HashMap;
use std::sync::{LazyLock, PoisonError, RwLock};

use codemason_types::cost::ListPrice;

/// Prices by provider id, then model id.
type Prices = HashMap<String, HashMap<String, ListPrice>>;

static PRICES: LazyLock<RwLock<Prices>> = LazyLock::new(RwLock::default);

/// Remembers `price` as the current list price of a model of a provider.
pub fn record(provider_id: &str, model_id: &str, price: ListPrice) {
    let mut prices = PRICES.write().unwrap_or_else(PoisonError::into_inner);
    prices
        .entry(provider_id.to_string())
        .or_default()
        .insert(model_id.to_string(), price);
}

/// Returns the list price recorded for a model of a provider in this run.
#[must_use]
pub fn lookup(provider_id: &str, model_id: &str) -> Option<ListPrice> {
    let prices = PRICES.read().unwrap_or_else(PoisonError::into_inner);
    prices.get(provider_id)?.get(model_id).cloned()
}
