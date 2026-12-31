//! The user's prices: the `prices` list, the `cost` of a configured model and
//! the switch of the daily refresh.

// Rust 2024 makes `std::env::set_var`/`remove_var` unsafe; this is the one
// sanctioned test use (AGENTS-LANGUAGE.md, Core Code Rules).
#![allow(unsafe_code)]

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

#[test]
fn test_price_refresh_is_on_by_default() {
    assert!(config(serde_json::json!({})).price_refresh);
    assert!(Config::default().price_refresh);
}

#[test]
fn test_a_project_cannot_change_price_refresh() {
    for user in [true, false] {
        for project in [true, false] {
            let merged = Config::merge_project(
                config(serde_json::json!({"price_refresh": user})),
                config(serde_json::json!({"price_refresh": project})),
            );
            assert_eq!(merged.price_refresh, user, "project: {project}");
        }
    }
    // A later layer of the user's own can switch it off.
    let off = config(serde_json::json!({"price_refresh": false}));
    assert!(!Config::merge(Config::default(), off).price_refresh);
}

/// Restores `XDG_CONFIG_HOME`, and the switch, when dropped.
struct Restore(Option<std::ffi::OsString>);

impl Drop for Restore {
    fn drop(&mut self) {
        // SAFETY: the test is `#[serial]`, as every one here that sets a variable.
        match &self.0 {
            Some(value) => unsafe { std::env::set_var("XDG_CONFIG_HOME", value) },
            None => unsafe { std::env::remove_var("XDG_CONFIG_HOME") },
        }
        codemason_config::price_refresh::set_enabled(true);
    }
}

#[test]
#[serial_test::serial]
fn test_price_refresh_is_saved_in_the_users_config() {
    use codemason_config::price_refresh;

    let _restore = Restore(std::env::var_os("XDG_CONFIG_HOME"));
    let dir = crate::test_temp_dir().expect("temp dir");
    // SAFETY: as in `Restore`.
    unsafe { std::env::set_var("XDG_CONFIG_HOME", dir.path()) };
    let file = dir.path().join("codemason/codemason.json");
    std::fs::create_dir_all(dir.path().join("codemason")).expect("config dir");
    std::fs::write(&file, r#"{"username": "kept"}"#).expect("write");

    price_refresh::persist_price_refresh(false).expect("persist");
    assert!(!price_refresh::is_enabled());
    let saved: Config =
        serde_json::from_slice(&std::fs::read(&file).expect("read")).expect("config");
    assert!(!saved.price_refresh);
    assert_eq!(saved.username.as_deref(), Some("kept"));

    price_refresh::set_enabled(true);
    codemason_config::sync_runtime_flags(&saved);
    assert!(!price_refresh::is_enabled());
}

/// Whatever switches it on, the refresh hears of it.
#[test]
#[serial_test::serial]
fn test_every_way_to_switch_the_refresh_on_is_reported() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use codemason_config::price_refresh;

    static CALLS: AtomicUsize = AtomicUsize::new(0);
    let _restore = Restore(std::env::var_os("XDG_CONFIG_HOME"));
    let dir = crate::test_temp_dir().expect("temp dir");
    // SAFETY: as in `Restore`.
    unsafe { std::env::set_var("XDG_CONFIG_HOME", dir.path()) };
    price_refresh::set_enabled(true);
    price_refresh::on_switched_on(|| {
        CALLS.fetch_add(1, Ordering::SeqCst);
    });
    price_refresh::set_enabled(true);
    assert_eq!(CALLS.load(Ordering::SeqCst), 0, "it was on");

    let ways: [fn(); 5] = [
        || price_refresh::set_enabled(true),
        || price_refresh::sync_from_config_value(true),
        || codemason_config::sync_runtime_flags(&Config::default()),
        || price_refresh::persist_price_refresh(true).expect("persist"),
        || assert!(price_refresh::toggle_persist().expect("persist")),
    ];
    for (index, switch_on) in ways.into_iter().enumerate() {
        price_refresh::set_enabled(false);
        assert_eq!(CALLS.load(Ordering::SeqCst), index);
        switch_on();
        assert_eq!(CALLS.load(Ordering::SeqCst), index + 1);
    }
}
