//! How cost states combine and how a cost is written.

use codemason_types::cost::CostState::*;
use codemason_types::cost::{CostPurpose, CostState, ListPrice, combine_states, format_cost};

#[test]
fn test_combine_states() {
    assert_eq!(combine_states([]), Unknown);
    assert_eq!(combine_states([Actual, Actual]), Actual);
    assert_eq!(combine_states([Actual, Free]), Actual);
    assert_eq!(combine_states([Free, Free]), Free);
    assert_eq!(combine_states([Actual, Estimated]), Estimated);
    assert_eq!(combine_states([Estimated, Unknown]), Partial);
    assert_eq!(combine_states([Partial, Actual]), Partial);
    assert_eq!(combine_states([Unknown, Unknown]), Unknown);
    // "at least $0.0000" would show an unknown cost as $0.
    assert_eq!(combine_states([Free, Unknown]), Unknown);
    assert_eq!(combine_states([NotBilled, Estimated]), Estimated);
    assert_eq!(combine_states([NotBilled, Unknown]), Unknown);
    assert_eq!(combine_states([NotBilled]), NotBilled);
}

#[test]
fn test_format_cost() {
    assert_eq!(format_cost(Actual, 0.0123, 4).as_deref(), Some("$0.0123"));
    assert_eq!(
        format_cost(Estimated, 0.0123, 4).as_deref(),
        Some("~$0.0123")
    );
    assert_eq!(
        format_cost(Partial, 0.0123, 4).as_deref(),
        Some("at least $0.0123")
    );
    assert_eq!(
        format_cost(Unknown, 0.0, 4).as_deref(),
        Some("cost unknown")
    );
    assert_eq!(format_cost(Free, 0.0, 4).as_deref(), Some("free"));
    assert_eq!(format_cost(NotBilled, 0.0, 4), None);
    assert_eq!(format_cost(Estimated, 1.236, 2).as_deref(), Some("~$1.24"));
}

#[test]
fn test_format_cost_never_shows_a_real_or_unknown_cost_as_zero() {
    assert_eq!(
        format_cost(Estimated, 0.000_01, 4).as_deref(),
        Some("~<$0.0001")
    );
    assert_eq!(format_cost(Actual, 0.001, 2).as_deref(), Some("<$0.01"));
    assert_eq!(
        format_cost(Partial, 0.0, 4).as_deref(),
        Some("cost unknown")
    );
}

#[test]
fn test_cost_serde_names_and_defaults() {
    assert_eq!(CostState::default(), Estimated);
    assert_eq!(
        serde_json::to_string(&NotBilled).expect("state"),
        "\"not_billed\""
    );
    assert_eq!(
        serde_json::to_string(&CostPurpose::GoalCheck).expect("purpose"),
        "\"goal_check\""
    );
    let price: ListPrice = serde_json::from_str(r#"{"input":1.0,"output":2.0}"#).expect("price");
    assert_eq!(price.cache_read, None);
    assert_eq!(price.tiers, []);
}
