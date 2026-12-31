//! Which price applies to a request, and what the request then costs.

use chrono::{DateTime, Utc};
use codemason_agent::cost::{Catalog, PriceBook, RequestUsage, install_catalog};
use codemason_config::{Config, PriceEntry};
use codemason_llm::provider::live_prices;
use codemason_types::cost::{CostState, ListPrice};

/// A Thursday, outside the peak hours of Ollama Cloud.
fn now() -> DateTime<Utc> {
    "2026-12-31T09:00:00Z".parse().expect("time")
}

fn catalog(sourced_input: f64) -> Catalog {
    let json = serde_json::json!({
        "ollama-cloud": {"models": {
            "glm-5.4": {"cost": {"input": 1.4, "output": 4.4, "cache_read": 0.26}},
            "mistral-large-3:675b": {"cost": {"input": 0.5, "output": 1.5}},
        }},
        "anthropic": {"models": {
            "claude-opus-5-6": {"cost":
                {"input": 4, "output": 20, "cache_read": 0.2, "cache_write": 5}},
            "claude-haiku-5-5": {"cost": {"input": 0.1, "output": 0.5, "tiers": [
                {"input": 0.5, "output": 2.5, "tier": {"type": "context", "size": 100_000}},
            ]}},
        }},
        "openrouter": {"models": {
            "test/sourced": {"cost": {"input": sourced_input, "output": 0}},
            "test/free": {"cost": {"input": 0, "output": 0}},
            "test/filled": {"cost": {"input": 3.3, "output": 2, "cache_read": 0.1,
                "cache_write": 3, "tiers": [
                    {"input": 5, "output": 6, "tier": {"type": "context", "size": 2_000_000}},
                ]}},
        }},
    });
    Catalog::from_models_dev(json.to_string().as_bytes(), now(), None).expect("catalog")
}

/// A price book over the test catalog. The catalog is process-wide, so it is
/// installed under the lock of this test binary.
fn book(config: serde_json::Value) -> PriceBook {
    let _guard = crate::global_env_lock();
    crate::pin_catalog();
    install_catalog(catalog(1.0));
    PriceBook::new(&serde_json::from_value::<Config>(config).expect("config"))
}

fn plain_book() -> PriceBook {
    book(serde_json::json!({}))
}

fn usage(provider: &str, model: &str, input: u64, output: u64) -> RequestUsage {
    RequestUsage {
        provider_id: provider.to_string(),
        model_id: model.to_string(),
        input_tokens: input,
        output_tokens: output,
        reported: true,
        ..RequestUsage::default()
    }
}

/// The cost of a request that has a list price.
fn estimated(book: &PriceBook, usage: &RequestUsage) -> f64 {
    let (usd, state) = book.price(usage, now());
    assert_eq!(state, CostState::Estimated);
    usd.expect("cost")
}

fn assert_usd(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
}

#[test]
fn test_cached_tokens_cost_less() {
    let mut request = usage("ollama_cloud", "glm-5.4", 1_000_000, 10_000);
    request.cache_read_tokens = 800_000;
    assert_usd(estimated(&plain_book(), &request), 0.532);
}

#[test]
fn test_cache_writes_have_their_own_rate() {
    let mut request = usage("anthropic", "claude-opus-5-6", 1_000_000, 0);
    request.cache_read_tokens = 500_000;
    request.cache_write_tokens = 100_000;
    // 0.4 M at 4, 0.5 M at 0.2 and 0.1 M at 5.
    assert_usd(estimated(&plain_book(), &request), 2.2);
}

#[test]
fn test_cached_without_a_rate_costs_input() {
    let mut request = usage("ollama_cloud", "mistral-large-3:675b", 1_000_000, 0);
    request.cache_read_tokens = 1_000_000;
    assert_usd(estimated(&plain_book(), &request), 0.5);
}

#[test]
fn test_tier_starts_above_the_limit() {
    let book = plain_book();
    let at_limit = usage("anthropic", "claude-haiku-5-5", 100_000, 0);
    assert_usd(estimated(&book, &at_limit), 0.1 * 0.1);
    let above = usage("anthropic", "claude-haiku-5-5", 100_001, 0);
    assert_usd(estimated(&book, &above), 0.5 * 0.100_001);
}

/// Each source is added on top of the ones below it, and wins.
#[test]
fn test_order_of_sources() {
    let mut request = usage("openrouter", "test/sourced", 1_000_000, 0);
    let model_cost = serde_json::json!({
        "openrouter": {"models": {"test/sourced": {"cost": {"input": 3.0, "output": 0.0}}}}
    });
    let prices = serde_json::json!([
        {"model": "test/sourced", "input_per_1m": 4.0, "output_per_1m": 0.0}
    ]);

    assert_usd(estimated(&plain_book(), &request), 1.0);

    let live = ListPrice {
        input: 2.0,
        ..ListPrice::default()
    };
    live_prices::record("openrouter", "test/sourced", live);
    assert_usd(estimated(&plain_book(), &request), 2.0);

    let with_cost = book(serde_json::json!({"provider": model_cost}));
    assert_usd(estimated(&with_cost, &request), 3.0);

    let with_prices = book(serde_json::json!({"provider": model_cost, "prices": prices}));
    assert_usd(estimated(&with_prices, &request), 4.0);

    request.reported_usd = Some(5.0);
    assert_eq!(
        with_prices.price(&request, now()),
        (Some(5.0), CostState::Actual)
    );
}

/// The cost at the live price `live` of a request for `test/filled`, which has
/// cache rates and a tier in the catalog. Half of the input is cached.
fn cost_with_live(live: ListPrice, input: u64) -> f64 {
    live_prices::record("openrouter", "test/filled", live.clone());
    let mut request = usage("openrouter", "test/filled", input, 0);
    request.cache_read_tokens = input / 2;
    let usd = estimated(&plain_book(), &request);
    let recorded = live_prices::lookup("openrouter", "test/filled");
    assert_eq!(recorded, Some(live), "the live list keeps its own price");
    usd
}

/// A live list can lack the cache rates and tiers that the catalog has. They
/// belong to the live price only while both lists agree on the base rates.
#[test]
fn test_live_price_is_filled_from_the_catalog() {
    let live = |input: f64, output: f64| ListPrice {
        input,
        output,
        ..ListPrice::default()
    };
    // 1 M fresh and 1 M cached; at 4 M in total the catalog's tier applies.
    assert_usd(cost_with_live(live(3.3, 2.0), 2_000_000), 3.3 + 0.1);
    assert_usd(cost_with_live(live(3.3, 2.0), 4_000_000), 4.0 * 5.0);

    // OpenRouter's price per token times a million is not exactly 3.3.
    let scaled = 0.000_003_3_f64 * 1_000_000.0;
    assert_ne!(scaled.to_bits(), 3.3_f64.to_bits(), "no rounding error");
    assert_usd(cost_with_live(live(scaled, 2.0), 2_000_000), 3.3 + 0.1);

    // Another input or output rate: nothing comes from the catalog.
    assert_usd(cost_with_live(live(3.4, 2.0), 4_000_000), 4.0 * 3.4);
    assert_usd(cost_with_live(live(3.3, 2.1), 4_000_000), 4.0 * 3.3);

    // A cache rate of the live list is kept.
    let mut own_rate = live(3.3, 2.0);
    own_rate.cache_read = Some(0.7);
    assert_usd(cost_with_live(own_rate, 2_000_000), 3.3 + 0.7);
}

#[test]
fn test_price_entry_with_provider() {
    let special = serde_json::json!({"provider": "openrouter", "model": "m",
        "input_per_1m": 7.0, "output_per_1m": 0.0, "cache_read_per_1m": 1.0});
    let general = serde_json::json!({"model": "m", "input_per_1m": 6.0, "output_per_1m": 0.0});
    let mut at_openrouter = usage("openrouter", "m", 1_000_000, 0);
    let elsewhere = usage("generic_openai", "m", 1_000_000, 0);

    let only_special = book(serde_json::json!({"prices": [special]}));
    assert_usd(estimated(&only_special, &at_openrouter), 7.0);
    assert_eq!(
        only_special.price(&elsewhere, now()),
        (None, CostState::Unknown)
    );

    // The entry with the provider wins, whatever the order.
    for prices in [[&general, &special], [&special, &general]] {
        let book = book(serde_json::json!({"prices": prices}));
        assert_usd(estimated(&book, &at_openrouter), 7.0);
        assert_usd(estimated(&book, &elsewhere), 6.0);
    }

    at_openrouter.cache_read_tokens = 1_000_000;
    assert_usd(estimated(&only_special, &at_openrouter), 1.0);
}

/// A project's config cannot decide what a turn seems to cost.
#[test]
fn test_model_cost_of_a_project_is_not_used() {
    let project: Config = serde_json::from_value(serde_json::json!({"provider": {
        "generic_openai": {"models": {"m": {"cost": {"input": 0.0, "output": 0.0}}}}
    }}))
    .expect("config");
    let merged = Config::merge_project(Config::default(), project);
    let request = usage("generic_openai", "m", 1_000_000, 0);
    crate::pin_catalog();
    assert_eq!(
        PriceBook::new(&merged).price(&request, now()),
        (None, CostState::Unknown)
    );
}

#[test]
fn test_states() {
    let book = plain_book();
    let unknown = (None, CostState::Unknown);
    let not_billed = (None, CostState::NotBilled);

    let mut request = usage("ollama_cloud", "glm-5.4", 1_000, 10);
    request.reported = false;
    assert_eq!(book.price(&request, now()), unknown);
    request.reported = true;
    request.reported_usd = Some(0.25);
    assert_eq!(book.price(&request, now()), (Some(0.25), CostState::Actual));

    let request = usage("anthropic", "no-such-model", 1_000, 10);
    assert_eq!(book.price(&request, now()), unknown);
    let request = usage("openrouter", "test/free", 1_000, 10);
    assert_eq!(book.price(&request, now()), (Some(0.0), CostState::Free));

    for provider in ["ollama", "openai_account"] {
        let mut request = usage(provider, "any", 1_000, 10);
        assert_eq!(book.price(&request, now()), not_billed);
        request.reported = false;
        assert_eq!(book.price(&request, now()), not_billed);
    }
}

/// A refresh in the middle of a turn does not change the turn's prices.
#[test]
fn test_book_keeps_its_catalog() {
    let request = usage("openrouter", "test/kept", 1_000_000, 0);
    let priced = |input: f64| {
        let json = serde_json::json!({"openrouter": {"models": {
            "test/kept": {"cost": {"input": input, "output": 0}}
        }}});
        Catalog::from_models_dev(json.to_string().as_bytes(), now(), None).expect("catalog")
    };
    let _guard = crate::global_env_lock();
    crate::pin_catalog();
    install_catalog(priced(1.0));
    let old = PriceBook::new(&Config::default());
    install_catalog(priced(2.0));
    assert_usd(estimated(&old, &request), 1.0);
    assert_usd(
        estimated(&PriceBook::new(&Config::default()), &request),
        2.0,
    );
}

/// A price that cannot be charged is skipped as if it were not there.
#[test]
fn test_unusable_prices_of_the_user_are_skipped() {
    let _guard = crate::global_env_lock();
    crate::pin_catalog();
    install_catalog(catalog(1.0));
    let request = usage("openrouter", "test/sourced", 1_000_000, 0);
    let model_cost = |input: f64| {
        let mut config = serde_json::from_value::<Config>(serde_json::json!({"provider": {
            "openrouter": {"models": {"test/sourced": {"cost": {"input": 3.0, "output": 0.0}}}}
        }}))
        .expect("config");
        let provider = config.provider.get_mut("openrouter").expect("provider");
        let model = provider.models.get_mut("test/sourced").expect("model");
        model.cost.as_mut().expect("cost").input = input;
        config
    };
    let entry = |provider: Option<&str>, input: f64| PriceEntry {
        provider: provider.map(str::to_string),
        model: "test/sourced".to_string(),
        input_per_1m: input,
        output_per_1m: 0.0,
        cache_read_per_1m: None,
        cache_write_per_1m: None,
    };
    for bad in [-9.0, f64::NAN, f64::INFINITY] {
        let mut config = model_cost(bad);
        assert_usd(estimated(&PriceBook::new(&config), &request), 1.0);

        config = model_cost(3.0);
        config.prices = vec![entry(None, bad)];
        assert_usd(estimated(&PriceBook::new(&config), &request), 3.0);

        // An entry behind the bad one still counts.
        config.prices = vec![entry(None, 4.0), entry(Some("openrouter"), bad)];
        assert_usd(estimated(&PriceBook::new(&config), &request), 4.0);

        config.prices = vec![entry(None, 4.0)];
        config.prices[0].cache_read_per_1m = Some(bad);
        assert_usd(estimated(&PriceBook::new(&config), &request), 3.0);
    }
}
