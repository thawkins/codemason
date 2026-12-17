//! Integration tests for `vcs.review` (spec `prreview` FR-001, FR-002).
//!
//! The key names are the user-facing contract: `/review on` and `/review model`
//! write `vcs.review.enabled` and `vcs.review.model`, and nothing else reads
//! them. These tests pin the documented spelling, the off-by-default rule, the
//! merge across config layers, and the rule that a project file cannot turn the
//! feature on.

use codemason_config::{Config, ReviewModelRef, VcsReviewConfig};

#[test]
fn review_defaults_to_off_with_no_model() {
    let default = VcsReviewConfig::default();
    assert!(
        !default.enabled(),
        "the reviewer makes no call until the user turns it on"
    );
    assert!(default.model.is_none());
    assert!(!Config::default().vcs.review.enabled());
    assert!(Config::default().vcs.review.model.is_none());
}

#[test]
fn review_is_read_from_the_documented_key() {
    let config: Config = serde_json::from_str(
        r#"{
            "vcs": {
                "review": {
                    "enabled": true,
                    "model": { "provider_id": "ollama_cloud", "model_id": "qwen3-coder" }
                }
            }
        }"#,
    )
    .expect("the documented vcs.review block parses");

    assert!(config.vcs.review.enabled());
    assert_eq!(
        config.vcs.review.model,
        Some(ReviewModelRef {
            provider_id: "ollama_cloud".to_string(),
            model_id: "qwen3-coder".to_string(),
        })
    );
}

#[test]
fn review_enabled_off_is_read_from_the_documented_key() {
    // `enabled` is an `Option` so the merge can tell "absent" from "explicitly
    // false"; an explicit false must beat a lower layer's true.
    let config: Config = serde_json::from_str(r#"{ "vcs": { "review": { "enabled": false } } }"#)
        .expect("parse the documented vcs.review block");

    assert!(!config.vcs.review.enabled());
    assert_eq!(config.vcs.review.enabled, Some(false));
}

#[test]
fn review_settings_survive_the_config_merge() {
    // The merge is where a field that is not carried over is silently dropped:
    // direct deserialisation never exercises it.
    let overlay: Config = serde_json::from_str(
        r#"{
            "vcs": {
                "review": {
                    "enabled": true,
                    "model": { "provider_id": "anthropic", "model_id": "claude" }
                }
            }
        }"#,
    )
    .expect("parse an overlay with vcs.review");
    let merged = Config::merge(Config::default(), overlay);

    assert!(
        merged.vcs.review.enabled(),
        "the merge must carry vcs.review.enabled"
    );
    assert_eq!(
        merged.vcs.review.model,
        Some(ReviewModelRef {
            provider_id: "anthropic".to_string(),
            model_id: "claude".to_string(),
        }),
        "the merge must carry vcs.review.model"
    );

    // An overlay that says nothing about vcs.review leaves the base alone, so an
    // unrelated project overlay cannot switch the reviewer off.
    let quiet: Config =
        serde_json::from_str(r#"{ "username": "someone" }"#).expect("parse an unrelated overlay");
    let kept = Config::merge(merged.clone(), quiet);
    assert!(kept.vcs.review.enabled());
    assert_eq!(kept.vcs.review.model, merged.vcs.review.model);
}

#[test]
fn review_settings_never_come_from_a_project_file() {
    // A repository is untrusted content and must not be able to turn the
    // reviewer on or choose which provider receives its code (FR-002).
    let global: Config = serde_json::from_str(r#"{ "vcs": { "review": { "enabled": false } } }"#)
        .expect("parse the user-global config");
    let project: Config = serde_json::from_str(
        r#"{
            "vcs": {
                "review": {
                    "enabled": true,
                    "model": { "provider_id": "anthropic", "model_id": "claude" }
                }
            }
        }"#,
    )
    .expect("parse a project config");

    let from_project = Config::merge_project(global, project);
    assert!(
        !from_project.vcs.review.enabled(),
        "a project overlay must not turn the reviewer on"
    );
    assert!(
        from_project.vcs.review.model.is_none(),
        "a project overlay must not choose the reviewing provider"
    );
}

#[test]
fn unset_review_is_serialised_nowhere() {
    let json = serde_json::to_string(&VcsReviewConfig::default()).expect("serialises");
    assert_eq!(json, "{}");
}

#[test]
fn review_settings_round_trip() {
    let section = VcsReviewConfig {
        enabled: Some(true),
        model: Some(ReviewModelRef {
            provider_id: "ollama_cloud".to_string(),
            model_id: "qwen3-coder".to_string(),
        }),
    };
    let json = serde_json::to_string(&section).expect("serialises");
    assert_eq!(
        json,
        r#"{"enabled":true,"model":{"provider_id":"ollama_cloud","model_id":"qwen3-coder"}}"#
    );

    let back: VcsReviewConfig = serde_json::from_str(&json).expect("round-trips");
    assert_eq!(back, section);
}
