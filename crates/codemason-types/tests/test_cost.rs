//! How cost states combine and how a cost is written.

use codemason_types::cost::CostState::*;
use codemason_types::cost::{
    CostPurpose, CostState, ListPrice, PriceTier, RequestCost, combine_states, format_cost,
    group_parts,
};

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

#[test]
fn test_stored_names_are_the_serde_names() {
    for state in [Actual, Estimated, Partial, Unknown, Free, NotBilled] {
        assert_eq!(
            serde_json::to_value(state).expect("state"),
            state.as_str(),
            "{state:?}"
        );
        assert_eq!(CostState::parse(state.as_str()), Some(state));
    }
    for purpose in [
        CostPurpose::Chat,
        CostPurpose::Compaction,
        CostPurpose::GoalCheck,
        CostPurpose::SecurityCheck,
    ] {
        assert_eq!(
            serde_json::to_value(purpose).expect("purpose"),
            purpose.as_str(),
            "{purpose:?}"
        );
        assert_eq!(CostPurpose::parse(purpose.as_str()), Some(purpose));
    }
    assert_eq!(CostState::parse("later"), None);
    assert_eq!(CostPurpose::parse("later"), None);
}

#[test]
fn test_group_parts_by_provider_model_and_purpose() {
    let request = |provider: &str, model: &str, purpose, cost_usd, state| RequestCost {
        provider_id: provider.to_string(),
        model_id: model.to_string(),
        purpose,
        input_tokens: 100,
        output_tokens: 10,
        cache_read_tokens: 50,
        cache_write_tokens: 5,
        cost_usd,
        state,
    };
    let parts = group_parts(&[
        request("p", "m", CostPurpose::Chat, Some(0.5), Estimated),
        request("p", "m", CostPurpose::Compaction, Some(0.25), Actual),
        request("p", "m", CostPurpose::Chat, None, Unknown),
        request("q", "m", CostPurpose::Chat, None, Unknown),
        request("p", "n", CostPurpose::Chat, None, NotBilled),
        request("p", "m", CostPurpose::Chat, Some(0.25), Estimated),
    ]);
    let read: Vec<_> = parts
        .iter()
        .map(|p| {
            let key = (p.provider_id.as_str(), p.model_id.as_str(), p.purpose);
            (key, p.requests, p.cost_usd, p.state)
        })
        .collect();
    assert_eq!(
        read,
        [
            (("p", "m", CostPurpose::Chat), 3, 0.75, Partial),
            (("p", "m", CostPurpose::Compaction), 1, 0.25, Actual),
            (("q", "m", CostPurpose::Chat), 1, 0.0, Unknown),
            (("p", "n", CostPurpose::Chat), 1, 0.0, NotBilled),
        ]
    );
    let first = &parts[0];
    assert_eq!((first.input_tokens, first.output_tokens), (300, 30));
    assert_eq!(
        (first.cache_read_tokens, first.cache_write_tokens),
        (150, 15)
    );
    assert_eq!(group_parts(&[]), []);
}

#[test]
fn test_a_price_with_a_bad_rate_is_not_usable() {
    let good = ListPrice {
        input: 1.0,
        cache_read: Some(0.0),
        tiers: vec![PriceTier::default()],
        ..ListPrice::default()
    };
    assert!(good.is_usable());
    for bad in [-1.0, f64::NAN, f64::INFINITY] {
        let changes: [fn(&mut ListPrice, f64); 5] = [
            |price, bad| price.input = bad,
            |price, bad| price.output = bad,
            |price, bad| price.cache_read = Some(bad),
            |price, bad| price.cache_write = Some(bad),
            |price, bad| price.tiers[0].cache_write = Some(bad),
        ];
        for change in changes {
            let mut price = good.clone();
            change(&mut price, bad);
            assert!(!price.is_usable(), "{price:?}");
        }
    }
}
