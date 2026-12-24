//! Tests for the `storage.retention` configuration block: defaults, JSON
//! parsing, and validation.

#![forbid(unsafe_code)]

use codemason_config::retention::{
    DEFAULT_ACTIVITY_DAYS, DEFAULT_MESSAGE_DAYS, DEFAULT_SNAPSHOT_DAYS, RetentionConfig,
    StorageConfig,
};

/// The default config leaves retention off, so the startup prune never runs
/// unless the operator opts in.
#[test]
fn retention_defaults_to_disabled_with_fourteen_days() {
    let cfg = RetentionConfig::default();
    assert!(!cfg.enabled, "retention must be opt-in");
    assert_eq!(cfg.message_days, DEFAULT_MESSAGE_DAYS);
    assert_eq!(cfg.message_days, 14);
    assert!(cfg.is_default());
}

/// A config block parsed from JSON enables retention and sets the window.
#[test]
fn retention_parses_from_the_storage_section() {
    let cfg: StorageConfig =
        serde_json::from_str(r#"{ "retention": { "enabled": true, "message_days": 14 } }"#)
            .expect("parse");
    assert!(cfg.retention.enabled);
    assert_eq!(cfg.retention.message_days, 14);
    assert!(!cfg.is_default());
}

/// A `storage` section naming only `enabled` keeps the 14-day default.
#[test]
fn retention_section_defaults_the_window() {
    let cfg: StorageConfig =
        serde_json::from_str(r#"{ "retention": { "enabled": true } }"#).expect("parse");
    assert!(cfg.retention.enabled);
    assert_eq!(cfg.retention.message_days, 14);
}

/// A zero-day window is rejected by validation rather than emptying the store.
#[test]
fn retention_rejects_a_zero_day_window() {
    let cfg = RetentionConfig {
        enabled: true,
        message_days: 0,
        ..RetentionConfig::default()
    };
    let problems = cfg.validate();
    assert_eq!(problems.len(), 1);
    assert!(problems[0].contains("message_days"));
}

/// A one-day window validates cleanly.
#[test]
fn retention_accepts_a_positive_window() {
    let cfg = RetentionConfig {
        enabled: true,
        message_days: 1,
        ..RetentionConfig::default()
    };
    assert_eq!(cfg.validate(), Vec::<String>::new());
}

/// A config file with no `storage` section keeps retention disabled and omits
/// the key on the way back out, so an untouched config stays untouched.
#[test]
fn absent_storage_section_is_disabled_and_not_serialised() {
    let cfg: codemason_config::config::Config =
        serde_json::from_str("{}").expect("parse empty config");
    assert!(!cfg.storage.retention.enabled);
    let back = serde_json::to_value(&cfg).expect("serialise");
    assert!(
        back.get("storage").is_none(),
        "the storage key must be omitted at its default state"
    );
}

/// Activity runs are kept 30 days by default once retention is on (FR-016).
#[test]
fn retention_activity_days_defaults_to_thirty() {
    let cfg = RetentionConfig::default();
    assert_eq!(cfg.activity_days, DEFAULT_ACTIVITY_DAYS);
    assert_eq!(cfg.activity_days, 30);
    let parsed: StorageConfig =
        serde_json::from_str(r#"{ "retention": { "enabled": true } }"#).expect("parse");
    assert_eq!(parsed.retention.activity_days, 30);
}

/// `activity_days` parses, and a non-default value is not the default state.
#[test]
fn retention_activity_days_parses_and_counts_as_non_default() {
    let cfg: StorageConfig =
        serde_json::from_str(r#"{ "retention": { "activity_days": 7 } }"#).expect("parse");
    assert_eq!(cfg.retention.activity_days, 7);
    assert!(!cfg.is_default());
}

/// With retention off, activity runs are never expired, whatever the window.
#[test]
fn retention_activity_window_is_none_while_disabled() {
    let cfg = RetentionConfig {
        activity_days: 7,
        ..RetentionConfig::default()
    };
    assert_eq!(cfg.activity_window(), None);
}

/// With retention on, the window is `activity_days` days.
#[test]
fn retention_activity_window_is_the_configured_days_when_enabled() {
    let cfg = RetentionConfig {
        enabled: true,
        activity_days: 7,
        ..RetentionConfig::default()
    };
    assert_eq!(cfg.activity_window(), Some(chrono::Duration::days(7)));
}

/// A zero-day activity window would expire every run on every start.
#[test]
fn retention_rejects_a_zero_day_activity_window() {
    let cfg = RetentionConfig {
        enabled: true,
        activity_days: 0,
        ..RetentionConfig::default()
    };
    let problems = cfg.validate();
    assert_eq!(problems.len(), 1);
    assert!(problems[0].contains("activity_days"));
}

/// Nothing validates the retention block at load, so the window itself must
/// refuse a zero-day value rather than expire every run on start.
#[test]
fn retention_activity_window_is_none_for_a_zero_day_window() {
    let cfg = RetentionConfig {
        enabled: true,
        activity_days: 0,
        ..RetentionConfig::default()
    };
    assert_eq!(cfg.activity_window(), None);
}

/// With retention off, startup never prunes messages.
#[test]
fn retention_message_window_is_none_while_disabled() {
    assert_eq!(RetentionConfig::default().message_window(), None);
}

/// With retention on, the window is `message_days` days.
#[test]
fn retention_message_window_is_the_configured_days_when_enabled() {
    let cfg = RetentionConfig {
        enabled: true,
        message_days: 3,
        ..RetentionConfig::default()
    };
    assert_eq!(cfg.message_window(), Some(chrono::Duration::days(3)));
}

/// Nothing validates the retention block at load, so the window itself must
/// refuse a zero-day value rather than delete every message on start.
#[test]
fn retention_message_window_is_none_for_a_zero_day_window() {
    let cfg = RetentionConfig {
        enabled: true,
        message_days: 0,
        ..RetentionConfig::default()
    };
    assert_eq!(cfg.message_window(), None);
}

/// `/undo` snapshots expire after 14 days without opting in to message expiry.
#[test]
fn retention_snapshot_window_applies_while_retention_is_disabled() {
    let cfg = RetentionConfig::default();
    assert!(!cfg.enabled);
    assert_eq!(cfg.snapshot_days, DEFAULT_SNAPSHOT_DAYS);
    let day = std::time::Duration::from_hours(24);
    assert_eq!(cfg.snapshot_window(), Some(day * 14));
}

/// `snapshot_days: 0` keeps snapshots forever and is a valid, saved setting.
#[test]
fn retention_snapshot_days_zero_keeps_snapshots_forever() {
    let cfg: StorageConfig =
        serde_json::from_str(r#"{ "retention": { "snapshot_days": 0 } }"#).expect("parse");
    assert_eq!(cfg.retention.snapshot_window(), None);
    assert_eq!(cfg.retention.validate(), Vec::<String>::new());
    assert!(!cfg.is_default());
}
