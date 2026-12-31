//! The user's prices: the `prices` list and the `cost` of a configured model.

use codemason_config::Config;

fn config(json: serde_json::Value) -> Config {
    serde_json::from_value(json).expect("config")
}

fn model_cost(input: f64) -> Config {
    config(serde_json::json!({
        "provider": {"x": {"models": {"y": {"cost": {"input": input, "output": 2.0}}}}}
    }))
}

fn user_input(config: &Config) -> Option<f64> {
    config.user_model_cost("x", "y").map(|cost| cost.input)
}

#[test]
fn test_price_entry_without_the_new_fields_loads() {
    let config = config(serde_json::json!({
        "prices": [{"model": "m", "input_per_1m": 1.0, "output_per_1m": 2.0}]
    }));
    let entry = &config.prices[0];
    assert_eq!((entry.input_per_1m, entry.output_per_1m), (1.0, 2.0));
    assert_eq!(entry.provider, None);
    assert_eq!(entry.cache_read_per_1m, None);
    assert_eq!(entry.cache_write_per_1m, None);
}

#[test]
fn test_prices_merge_per_provider_and_model() {
    let base = config(serde_json::json!({"prices": [
        {"model": "m", "input_per_1m": 1.0, "output_per_1m": 1.0},
        {"provider": "a", "model": "m", "input_per_1m": 2.0, "output_per_1m": 2.0},
    ]}));
    let overlay = config(serde_json::json!({"prices": [
        {"provider": "b", "model": "m", "input_per_1m": 3.0, "output_per_1m": 3.0},
        {"provider": "a", "model": "m", "input_per_1m": 4.0, "output_per_1m": 4.0,
         "cache_read_per_1m": 0.4, "cache_write_per_1m": 5.0},
    ]}));
    let merged = Config::merge(base, overlay);
    let prices: Vec<_> = merged
        .prices
        .iter()
        .map(|e| (e.provider.as_deref(), e.input_per_1m, e.cache_read_per_1m))
        .collect();
    assert_eq!(
        prices,
        [
            (None, 1.0, None),
            (Some("a"), 4.0, Some(0.4)),
            (Some("b"), 3.0, None),
        ]
    );
}

#[test]
fn test_user_model_cost_ignores_the_project() {
    assert_eq!(user_input(&model_cost(1.0)), Some(1.0));

    let merged = Config::merge_project(model_cost(1.0), model_cost(9.0));
    assert_eq!(user_input(&merged), Some(1.0));

    let merged = Config::merge_project(Config::default(), model_cost(9.0));
    assert_eq!(user_input(&merged), None);
}

/// `CODEMASON_CONFIG` is the user's own and is merged after the project.
#[test]
fn test_user_model_cost_sees_a_user_layer_after_the_project() {
    let merged = Config::merge_project(model_cost(1.0), model_cost(9.0));
    let merged = Config::merge(merged, model_cost(3.0));
    assert_eq!(user_input(&merged), Some(3.0));
}
