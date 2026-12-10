//! Integration tests for the `websearch` config block: the per-engine
//! on/off switches behind `Config > Setup > Websearch`.
//!
//! These tests verify:
//! - a config with no `websearch` section runs every engine, as it did before
//!   the section existed, and serialises without the key;
//! - the switch list round-trips, survives an unrelated edit, and is written
//!   sorted and deduplicated so two writes of one switch agree;
//! - [`Config::merge`] lets a file that mentions the section replace the one
//!   below it, and leaves the lower one alone when it does not (the
//!   `/alog off` failure mode: an omitted key deserialising to the default);
//! - [`Config::merge_project`] strips the section, so repository content
//!   cannot decide which engines the user's key is spent on;
//! - [`WebsearchConfig::is_enabled`] answers for a name it has never seen.

use codemason_config::{Config, SEARCH_ENGINES, WebsearchConfig};

/// A config as a fresh install writes it: no `websearch` key at all.
fn default_config() -> Config {
    Config::default()
}

/// The engines a config names as switched off.
fn disabled(config: &Config) -> Vec<String> {
    config.websearch.disabled_engines.clone()
}

#[test]
fn test_websearch_defaults_to_every_engine_running() {
    let config: Config = serde_json::from_str("{}").expect("parse");
    assert_eq!(config.websearch, WebsearchConfig::default());
    assert!(config.websearch.is_default(), "nothing is switched off");
    for engine in SEARCH_ENGINES {
        assert!(
            config.websearch.is_enabled(engine),
            "{engine} must run when the section is absent"
        );
    }
}

#[test]
fn test_websearch_section_is_absent_from_a_default_config() {
    let json = serde_json::to_string(&default_config()).expect("serialise");
    assert!(
        !json.contains("websearch"),
        "a config that switched nothing off must not carry the key: {json}"
    );
}

#[test]
fn test_websearch_section_round_trips() {
    let raw = r#"{"websearch":{"disabled_engines":["tavily","wikipedia"]}}"#;
    let config: Config = serde_json::from_str(raw).expect("parse");
    assert_eq!(disabled(&config), vec!["tavily", "wikipedia"]);
    assert!(!config.websearch.is_enabled("tavily"));
    assert!(!config.websearch.is_enabled("wikipedia"));
    assert!(
        config.websearch.is_enabled("openalex"),
        "an engine the list does not name still runs"
    );

    let json = serde_json::to_string(&config).expect("serialise");
    assert!(
        json.contains(r#""disabled_engines":["tavily","wikipedia"]"#),
        "the switch list must survive a round trip: {json}"
    );
}

#[test]
fn test_set_enabled_writes_a_sorted_deduplicated_list() {
    let mut config = WebsearchConfig::default();
    config.set_enabled("wikipedia", false);
    config.set_enabled("tavily", false);
    config.set_enabled("wikipedia", false);
    assert_eq!(
        config.disabled_engines,
        vec!["tavily", "wikipedia"],
        "a repeated switch must not repeat its name, and the list is sorted"
    );

    config.set_enabled("tavily", true);
    assert_eq!(config.disabled_engines, vec!["wikipedia"]);
    assert!(config.is_enabled("tavily"), "switching back on removes it");

    config.set_enabled("wikipedia", true);
    assert!(
        config.is_default(),
        "switching every engine back on leaves the default section"
    );
}

#[test]
fn test_merge_lets_a_switched_section_win_and_an_absent_one_lose() {
    let mut base = Config::default();
    base.websearch.set_enabled("serper", false);

    // An overlay that never mentions the section must not clear it: its own
    // value is the default, which is what an omitted key deserialises to.
    let quiet: Config = serde_json::from_str(r#"{"theme":"nord"}"#).expect("parse");
    let merged = Config::merge(base.clone(), quiet);
    assert_eq!(
        merged.websearch, base.websearch,
        "a file that never mentions websearch must leave the switches alone"
    );

    let loud: Config =
        serde_json::from_str(r#"{"websearch":{"disabled_engines":["exa"]}}"#).expect("parse");
    let merged = Config::merge(base, loud);
    assert_eq!(
        merged.websearch.disabled_engines,
        vec!["exa"],
        "a file that switches engines off replaces the section below it"
    );
}

#[test]
fn test_project_overlay_cannot_set_the_engine_switches() {
    let base = Config::default();
    let project: Config =
        serde_json::from_str(r#"{"websearch":{"disabled_engines":["wikipedia","openalex"]}}"#)
            .expect("parse");
    let merged = Config::merge_project(base, project);
    assert!(
        merged.websearch.is_default(),
        "repository content must not decide which search engines run: {:?}",
        merged.websearch
    );
}

#[test]
fn test_an_unknown_engine_name_disables_nothing_but_is_kept() {
    let mut config = WebsearchConfig::default();
    config.set_enabled("some_future_engine", false);
    assert!(
        config.is_enabled("tavily"),
        "a name this build does not know must not switch off a known engine"
    );
    assert_eq!(
        config.disabled_engines,
        vec!["some_future_engine"],
        "the name is kept so a newer codemason's switch is not lost"
    );
}
