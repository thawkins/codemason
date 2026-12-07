//! Integration tests for `vcs.autofix.wake_on_green`, the setting that turns
//! the watcher's "ready to merge" notice into a wake-up.
//!
//! The key name is the whole user-facing contract: the setting is global, has
//! no dialog and no slash command, so a typo here would silently leave the
//! feature off with nothing to report it. These tests parse the documented
//! spelling, pin the default, and pin the opt-out, because a default-on switch
//! is only honest if turning it off actually works.

use codemason_config::{Config, VcsAutofixConfig};

#[test]
fn wake_on_green_defaults_to_on() {
    // A finished request that says nothing is the case Auto-fix exists to fix,
    // so the wake is on when the key is absent - which is the same case as a
    // config file that never mentions it. Auto-merge still overrides it at the
    // watcher, so a merge-armed session is never woken to report a request that
    // is about to land.
    assert!(
        VcsAutofixConfig::default().wake_on_green(),
        "a green request wakes its session unless it is turned off"
    );
    assert!(Config::default().vcs.autofix.wake_on_green());
}

#[test]
fn wake_on_green_is_read_from_the_documented_key() {
    let config: Config = serde_json::from_str(
        r#"{
            "vcs": {
                "autofix": {
                    "poll_secs": 60,
                    "max_attempts": 3,
                    "default_on": true,
                    "wake_on_green": true
                }
            }
        }"#,
    )
    .expect("the documented vcs.autofix block parses");

    assert!(config.vcs.autofix.wake_on_green());
    assert_eq!(
        config.vcs.autofix.poll_secs(),
        60,
        "the setting does not disturb its neighbours"
    );
    assert!(config.vcs.autofix.default_on());
}

#[test]
fn wake_on_green_off_is_read_from_the_documented_key() {
    // The opt-out: a session that only wants the one-line notice, without
    // spending a model turn on every request that lands.
    let config: Config = serde_json::from_str(
        r#"{
            "vcs": {
                "autofix": {
                    "wake_on_green": false
                }
            }
        }"#,
    )
    .expect("the documented vcs.autofix block parses");

    assert!(
        !config.vcs.autofix.wake_on_green(),
        "an explicit false must beat the default"
    );
}

#[test]
fn wake_on_green_unset_is_serialised_nowhere() {
    // An unset field is skipped, so a config file that never mentions it is not
    // rewritten with it on the next save. The default then applies, and the
    // default is on.
    let json = serde_json::to_string(&VcsAutofixConfig::default()).expect("serialises");
    assert_eq!(json, "{}");
}

#[test]
fn wake_on_green_off_survives_a_save() {
    // The other half of the previous test: an explicit off is written, or the
    // opt-out would be silently dropped by the next config save and the wake
    // would come back on.
    let off = VcsAutofixConfig {
        wake_on_green: Some(false),
        ..VcsAutofixConfig::default()
    };
    let json = serde_json::to_string(&off).expect("serialises");
    assert_eq!(json, r#"{"wake_on_green":false}"#);

    let back: VcsAutofixConfig = serde_json::from_str(&json).expect("round-trips");
    assert!(!back.wake_on_green(), "the opt-out survives the round trip");
}
