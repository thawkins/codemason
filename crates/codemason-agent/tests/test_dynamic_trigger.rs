//! Integration tests for dynamic trigger requests (spec `piegap` FR-002):
//! parsing a request into condition and action, the trigger configuration,
//! and per-edge envelopes.

use std::time::Duration;

use codemason_agent::trigger::dynamic::parse_trigger_request;
use codemason_agent::trigger::runtime::TriggerRuntime;
use codemason_config::TriggerConfig;

// -- Parsing tests ----------------------------------------��-----------------

#[test]
fn test_parse_when_comma() {
    let parsed = parse_trigger_request("when build.done exists, run cargo test").unwrap();
    assert_eq!(parsed.condition, "build.done exists");
    assert_eq!(parsed.action, "run cargo test");
}

#[test]
fn test_parse_if_comma() {
    let parsed = parse_trigger_request("if tests pass, deploy to staging").unwrap();
    assert_eq!(parsed.condition, "tests pass");
    assert_eq!(parsed.action, "deploy to staging");
}

#[test]
fn test_parse_then_delimiter() {
    let parsed = parse_trigger_request("when file exists then run tests").unwrap();
    assert_eq!(parsed.condition, "file exists");
    assert_eq!(parsed.action, "run tests");
}

#[test]
fn test_parse_arrow_delimiter() {
    let parsed = parse_trigger_request("file exists -> run tests").unwrap();
    assert_eq!(parsed.condition, "file exists");
    assert_eq!(parsed.action, "run tests");
}

#[test]
fn test_parse_no_delimiter_fails() {
    assert!(parse_trigger_request("just a condition").is_err());
}

#[test]
fn test_parse_empty_condition_fails() {
    assert!(parse_trigger_request("when , do something").is_err());
}

#[test]
fn test_parse_empty_action_fails() {
    assert!(parse_trigger_request("when something, ").is_err());
}

// -- Configuration tests ----------------------------------------------------

#[test]
fn test_config_poll_interval() {
    let config = TriggerConfig {
        enabled: true,
        poll_interval_secs: 60,
        max_rules: 32,
    };
    assert_eq!(config.poll_interval(), Duration::from_mins(1));
}

#[test]
fn test_config_default_poll_interval() {
    let config = TriggerConfig::default();
    assert_eq!(config.poll_interval(), Duration::from_secs(30));
}

#[test]
fn test_config_disabled() {
    let config = TriggerConfig {
        enabled: false,
        poll_interval_secs: 30,
        max_rules: 32,
    };
    assert!(!config.is_enabled());
}

#[test]
fn test_config_is_empty_at_defaults() {
    let config = TriggerConfig::default();
    assert!(config.is_empty());
}

#[test]
fn test_config_not_empty_when_customized() {
    let config = TriggerConfig {
        enabled: false,
        poll_interval_secs: 30,
        max_rules: 32,
    };
    assert!(!config.is_empty());
}

#[test]
fn test_dynamic_trigger_then_split_survives_case_folding_that_changes_length() {
    // U+212A KELVIN SIGN lowercases to a 1-byte `k`, so an offset found in the
    // lowercased text used to slice the original mid-character and panic.
    let parsed = codemason_agent::trigger::dynamic::parse_trigger_request(
        "when \u{212A} rises then run cargo test",
    )
    .expect("parses");
    assert_eq!(parsed.condition, "\u{212A} rises");
    assert_eq!(parsed.action, "run cargo test");
}

/// Each false-to-true edge of one rule is a distinct envelope, so dedup and
/// cycle suppression never cap a repeating rule; resubmitting one edge is
/// still deduplicated.
#[test]
fn test_edge_envelopes_are_never_capped() {
    let runtime = TriggerRuntime::default();
    let rule = codemason_types::trigger::TriggerRule::new("x.done exists", "run it");
    for seq in 0..5 {
        assert!(
            runtime
                .process(codemason_agent::trigger::dynamic::edge_envelope(&rule, seq))
                .is_some(),
            "edge {seq} fires"
        );
    }
    assert!(
        runtime
            .process(codemason_agent::trigger::dynamic::edge_envelope(&rule, 4))
            .is_none(),
        "the same edge submitted twice is deduplicated"
    );
}

/// The leading keyword is matched without regard to case, like the
/// condition itself; "When" must not become part of the path.
#[test]
fn test_parse_capitalised_keyword() {
    let parsed = parse_trigger_request("When build.done exists, run tests").expect("parses");
    assert_eq!(parsed.condition, "build.done exists");
    let parsed = parse_trigger_request("IF build.done exists then run tests").expect("parses");
    assert_eq!(parsed.condition, "build.done exists");
}

/// A zero (or tiny) poll interval would spin the poller; it has a floor.
#[test]
fn test_config_poll_interval_has_a_floor() {
    let config = TriggerConfig {
        enabled: true,
        poll_interval_secs: 0,
        max_rules: 32,
    };
    assert_eq!(config.poll_interval(), Duration::from_secs(5));
}
