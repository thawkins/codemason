//! Integration tests for `vcs.autofix.wake_on_green`, the setting that turns
//! the watcher's "ready to merge" notice into a wake-up.
//!
//! The key name is the whole user-facing contract: the setting is global, has
//! no dialog and no slash command, so a typo here would silently leave the
//! feature off with nothing to report it. These tests parse the documented
//! spelling and pin the default.

use codemason_config::{Config, VcsAutofixConfig};

#[test]
fn wake_on_green_defaults_to_off() {
    assert!(
        !VcsAutofixConfig::default().wake_on_green(),
        "a green wake spends a model turn, so it is opt-in"
    );
    assert!(!Config::default().vcs.autofix.wake_on_green());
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
fn wake_on_green_off_is_serialised_nowhere_by_default() {
    // An unset field is skipped, so a config file that never mentions it is not
    // rewritten with it on the next save.
    let json = serde_json::to_string(&VcsAutofixConfig::default()).expect("serialises");
    assert_eq!(json, "{}");
}
