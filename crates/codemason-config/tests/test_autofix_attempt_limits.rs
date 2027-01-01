//! Integration tests for the Auto-fix attempt caps under `vcs.autofix`:
//! `max_attempts` (per kind per head commit, default 3) and
//! `max_total_attempts` (per request across all its commits, default 25).
//!
//! The total cap is the one that stops an agent which pushes on every wake-up,
//! so its default decides how long a request is watched before Auto-fix asks
//! for help. It is pinned here because nothing in the GUI or the slash commands
//! shows it: a changed default would otherwise only surface as a request that
//! paused earlier or later than documented.

use codemason_config::{Config, VcsAutofixConfig};

#[test]
fn the_attempt_caps_default_to_three_per_commit_and_twenty_five_per_request() {
    let defaults = VcsAutofixConfig::default();

    assert_eq!(
        defaults.max_attempts(),
        3,
        "one kind may wake a session three times at one commit"
    );
    assert_eq!(
        defaults.max_total_attempts(),
        25,
        "a request is watched for 25 wake-ups across all its commits"
    );
    assert_eq!(
        Config::default().vcs.autofix.max_total_attempts(),
        25,
        "an absent key takes the documented default through the whole config"
    );
}

#[test]
fn an_explicit_total_cap_beats_the_default() {
    let config: VcsAutofixConfig =
        serde_json::from_str(r#"{ "max_total_attempts": 40 }"#).expect("the documented key parses");

    assert_eq!(config.max_total_attempts(), 40);
    assert_eq!(
        config.max_attempts(),
        3,
        "the setting does not disturb its neighbour"
    );
}

#[test]
fn a_total_cap_below_one_is_raised_to_one() {
    // Zero would pause the request before it was ever woken, which reads as
    // Auto-fix being broken rather than as a limit the user chose.
    let config: VcsAutofixConfig =
        serde_json::from_str(r#"{ "max_total_attempts": 0 }"#).expect("the documented key parses");

    assert_eq!(config.max_total_attempts(), 1);
}

#[test]
fn an_overlay_total_cap_survives_the_config_merge() {
    let overlay: Config =
        serde_json::from_str(r#"{ "vcs": { "autofix": { "max_total_attempts": 40 } } }"#)
            .expect("parse an overlay with a total cap");
    let merged = Config::merge(Config::default(), overlay);

    assert_eq!(
        merged.vcs.autofix.max_total_attempts(),
        40,
        "the merge must carry the overlay's cap, not re-default it"
    );
}
