//! Tests for the `tools.lazy_load` config block (spec `metatoolspec` FR-001,
//! FR-015).
//!
//! Covers the defaults (`mode = "off"` and the inert numeric defaults), the
//! omitted-while-default serialisation, the per-field parse and round-trip, the
//! range clamp applied on load, the error a malformed `mode` produces, and the
//! merge rule an overlay follows.

use codemason_config::{CORE_BUNDLE_NAME, Config, LazyLoadMode, ToolsLazyLoadConfig};

/// Parse a whole `Config` from JSON, failing loudly with the parse error.
fn parse(json: &str) -> Config {
    serde_json::from_str(json).unwrap_or_else(|e| panic!("parse {json}: {e}"))
}

#[test]
fn test_lazy_load_default_is_off_and_inert() {
    let lazy = ToolsLazyLoadConfig::default();
    assert_eq!(lazy.mode, LazyLoadMode::Off);
    assert!(lazy.always_load.is_empty(), "the default pins no bundles");
    assert_eq!(lazy.auto_threshold_percent, 10);
    assert_eq!(lazy.search_results, 8);
    assert!(lazy.is_default(), "a default block must report is_default");
    assert_eq!(CORE_BUNDLE_NAME, "core");
}

#[test]
fn test_absent_lazy_load_key_gets_the_off_default() {
    let config = parse("{}");
    assert_eq!(config.tools.lazy_load, ToolsLazyLoadConfig::default());
    assert_eq!(config.tools.lazy_load.mode, LazyLoadMode::Off);
}

#[test]
fn test_serialised_default_config_omits_the_tools_key() {
    let json = serde_json::to_value(Config::default()).expect("serialise config");
    assert!(
        json.get("tools").is_none(),
        "a never-configured build must not write a `tools` key: {json}"
    );
}

#[test]
fn test_empty_lazy_load_block_parses_to_the_default() {
    let config = parse(r#"{"tools": {"lazy_load": {}}}"#);
    assert!(
        config.tools.lazy_load.is_default(),
        "an empty block is the default block"
    );
    assert!(config.tools.is_default());
}

#[test]
fn test_lazy_load_parses_every_field() {
    let config = parse(
        r#"{
            "tools": {
                "lazy_load": {
                    "mode": "on",
                    "always_load": ["git", "core"],
                    "auto_threshold_percent": 25,
                    "search_results": 12
                }
            }
        }"#,
    );
    let lazy = &config.tools.lazy_load;
    assert_eq!(lazy.mode, LazyLoadMode::On);
    assert_eq!(
        lazy.always_load,
        vec!["git".to_string(), "core".to_string()]
    );
    assert_eq!(lazy.auto_threshold_percent, 25);
    assert_eq!(lazy.search_results, 12);
}

#[test]
fn test_lazy_load_parses_auto_mode() {
    let config = parse(r#"{"tools": {"lazy_load": {"mode": "auto"}}}"#);
    assert_eq!(config.tools.lazy_load.mode, LazyLoadMode::Auto);
    assert!(
        !config.tools.lazy_load.is_default(),
        "a non-off mode is not the default"
    );
}

#[test]
fn test_lazy_load_round_trips_through_serialisation() {
    let json = r#"{"tools":{"lazy_load":{"mode":"auto","always_load":["git"],"auto_threshold_percent":25,"search_results":12}}}"#;
    let config = parse(json);
    let written = serde_json::to_value(&config).expect("serialise");
    let reread: Config = serde_json::from_value(written).expect("reparse");
    assert_eq!(reread.tools.lazy_load, config.tools.lazy_load);
}

#[test]
fn test_lazy_load_serialises_only_the_fields_that_were_set() {
    let config = parse(r#"{"tools": {"lazy_load": {"mode": "on"}}}"#);
    let json = serde_json::to_value(&config).expect("serialise");
    let block = json
        .get("tools")
        .and_then(|tools| tools.get("lazy_load"))
        .expect("the lazy_load block is written because the mode is set");
    assert_eq!(
        block.get("mode").and_then(serde_json::Value::as_str),
        Some("on")
    );
    for key in ["always_load", "auto_threshold_percent", "search_results"] {
        assert!(
            block.get(key).is_none(),
            "a defaulted field must not be written: {key} -> {block}"
        );
    }
}

#[test]
fn test_lazy_load_clamps_the_numeric_fields_on_load() {
    let high = parse(
        r#"{"tools": {"lazy_load": {"auto_threshold_percent": 250, "search_results": 999}}}"#,
    );
    assert_eq!(high.tools.lazy_load.auto_threshold_percent, 100);
    assert_eq!(high.tools.lazy_load.search_results, 20);

    let low =
        parse(r#"{"tools": {"lazy_load": {"auto_threshold_percent": -5, "search_results": 0}}}"#);
    assert_eq!(low.tools.lazy_load.auto_threshold_percent, 0);
    assert_eq!(low.tools.lazy_load.search_results, 1);
}

#[test]
fn test_lazy_load_drops_empty_and_duplicate_pinned_bundles() {
    let config =
        parse(r#"{"tools": {"lazy_load": {"always_load": [" git ", "", "git", "core"]}}}"#);
    assert_eq!(
        config.tools.lazy_load.always_load,
        vec!["git".to_string(), "core".to_string()],
        "pinned bundles are trimmed, deduplicated and keep their order"
    );
}

#[test]
fn test_lazy_load_malformed_mode_names_the_config_key() {
    let error =
        serde_json::from_str::<Config>(r#"{"tools": {"lazy_load": {"mode": "sometimes"}}}"#)
            .expect_err("an unknown mode must not parse");
    let message = error.to_string();
    assert!(
        message.contains("tools.lazy_load.mode"),
        "the error must name the key the reader wrote: {message}"
    );
    assert!(
        message.contains("sometimes"),
        "the error must name the offending value: {message}"
    );
}

#[test]
fn test_lazy_load_merge_lets_a_set_overlay_field_win() {
    let base = parse(
        r#"{"tools": {"lazy_load": {"mode": "on", "always_load": ["git"], "auto_threshold_percent": 5}}}"#,
    );
    let overlay = parse(
        r#"{"tools": {"lazy_load": {"mode": "auto", "always_load": ["pdf"], "search_results": 12}}}"#,
    );
    let merged = Config::merge(base, overlay).tools.lazy_load;
    assert_eq!(merged.mode, LazyLoadMode::Auto, "the overlay's mode wins");
    assert_eq!(
        merged.always_load,
        vec!["pdf".to_string()],
        "a non-empty overlay list replaces the inherited pins"
    );
    assert_eq!(
        merged.auto_threshold_percent, 5,
        "a field the overlay leaves at its default keeps the inherited value"
    );
    assert_eq!(merged.search_results, 12);
}

#[test]
fn test_lazy_load_merge_keeps_an_inherited_mode_when_the_overlay_is_default() {
    let base = parse(r#"{"tools": {"lazy_load": {"mode": "on", "always_load": ["git"]}}}"#);
    let overlay = parse(r#"{"tools": {"wire_trace": true}}"#);
    let merged = Config::merge(base, overlay).tools.lazy_load;
    assert_eq!(
        merged.mode,
        LazyLoadMode::On,
        "a layer that never mentions lazy_load must not switch the mode off"
    );
    assert_eq!(merged.always_load, vec!["git".to_string()]);
}

#[test]
fn test_lazy_load_section_does_not_mark_the_tools_family_configured_otherwise() {
    // A config with only `tools.lazy_load.mode` set must still serialise the
    // `tools` key (the block is not the default), but `tools.lazy_load` alone
    // must not read as the *section* being unspecified.
    let config = parse(r#"{"tools": {"lazy_load": {"mode": "on"}}}"#);
    assert!(!config.tools.is_default());
}
