//! External tests for `tests` from `crates/codemason-agent/src/session/cache.rs`
//!
//! Relocated from the inline `#[cfg(test)]` module.

use codemason_agent::compaction::anchored_request_tokens;
use codemason_agent::session::cache::*;
use codemason_config::CompactionConfig;

#[test]
fn test_session_state_persists_last_reported_input_tokens() {
    let mut state = SessionState::new("test-session");
    assert_eq!(state.last_reported_input_tokens(), 0);
    state.set_reported_input_tokens(12345, None);
    assert_eq!(state.last_reported_input_tokens(), 12345);
    state.clear();
    assert_eq!(state.last_reported_input_tokens(), 0);
}

/// The reported count and the local estimate of the request it describes are
/// stored as a pair, so the next turn measures growth since that request
/// instead of re-using the raw estimate (which charges every tool definition).
#[test]
fn test_session_state_persists_the_reported_anchor_estimate() {
    let mut state = SessionState::new("test-session");
    assert_eq!(state.reported_anchor_estimate(), None);
    state.set_reported_input_tokens(40_000, Some(55_000));
    assert_eq!(state.last_reported_input_tokens(), 40_000);
    assert_eq!(state.reported_anchor_estimate(), Some(55_000));
    state.clear();
    assert_eq!(state.reported_anchor_estimate(), None);

    // The count-only write clears the anchor: it describes no known request.
    state.set_reported_input_tokens(40_000, None);
    assert_eq!(state.reported_anchor_estimate(), None);
}

/// A compaction replaces the history, so the count a provider reported for the
/// *old* history stops describing anything. Clearing both halves of the pair is
/// what leaves the local estimate to decide until the provider reports a real
/// count for the compacted history.
///
/// Keeping the count alone (with no anchor) would freeze the effective size at
/// that figure - `anchored_request_tokens` returns an unreported-anchor count
/// verbatim - so the history could grow back to the threshold without ever
/// triggering compaction again.
#[test]
fn test_session_state_clears_the_reported_pair_after_compaction() {
    let mut state = SessionState::new("test-session");
    state.set_reported_input_tokens(120_000, Some(130_000));
    assert_eq!(state.last_reported_input_tokens(), 120_000);

    state.clear_reported_input_tokens();

    assert_eq!(
        state.last_reported_input_tokens(),
        0,
        "the count described the pre-compaction history and must be dropped"
    );
    assert_eq!(state.reported_anchor_estimate(), None);
    assert_eq!(
        anchored_request_tokens(
            state.last_reported_input_tokens(),
            state.reported_anchor_estimate(),
            55_000,
        ),
        55_000,
        "with nothing reported the local estimate decides again"
    );
}

/// After a compaction the next request goes out as it is; its size, as the
/// provider counts it, is where the wait for growth starts.
#[test]
fn test_session_state_holds_a_compaction_that_cannot_help() {
    let config = CompactionConfig::default();
    let mut state = SessionState::new("test-session");
    state.note_request(200_000, 50_000);
    assert!(!state.holds_compaction(&config, 200_000, 90_000));

    state.set_reported_input_tokens(90_000, None);
    state.note_compaction(35_000);
    assert_eq!(state.last_reported_input_tokens(), 0);
    assert!(
        state.holds_compaction(&config, 200_000, 190_000),
        "not sent"
    );
    state.note_request(200_000, 50_000);
    state.note_request(200_000, 50_000);
    assert!(state.holds_compaction(&config, 200_000, 125_000));
    assert!(!state.holds_compaction(&config, 200_000, 125_001));

    state.set_reported_input_tokens(100_000, None);
    state.set_reported_input_tokens(110_000, None);
    assert!(state.holds_compaction(&config, 200_000, 140_000));
    assert!(!state.holds_compaction(&config, 200_000, 140_001));

    // Another model, or a new history: nothing is known to stay over the limit.
    assert!(!state.holds_compaction(&config, 180_000, 100_000));
    state.clear();
    assert!(!state.holds_compaction(&config, 200_000, 100_000));
}

/// The prompt that follows a compaction is not a part of what that one left.
#[test]
fn test_session_state_measures_a_compaction_without_the_next_prompt() {
    let config = CompactionConfig::default();
    // The size that the provider reports for a request of 82,000 tokens by the
    // local estimate, 15,000 of them new, and the size up to which it holds.
    for (reported, held) in [(82_000, None), (95_000, Some(120_000))] {
        let mut state = SessionState::new("test-session");
        state.note_compaction(17_000);
        state.note_request(200_000, 50_000);
        state.set_reported_input_tokens(reported, Some(82_000));
        let holds = |size| state.holds_compaction(&config, 200_000, size);
        assert_eq!(holds(80_001), held.is_some(), "{reported}");
        if let Some(size) = held {
            assert!(holds(size) && !holds(size + 1), "{reported}");
        }
    }
}

/// Another summary would be cut off, too, until there is more to leave out.
#[test]
fn test_session_state_holds_after_a_summary_that_was_cut_off() {
    let config = CompactionConfig::default();
    let mut state = SessionState::new("test-session");
    state.note_request(200_000, 50_000);
    state.set_reported_input_tokens(100_000, Some(100_000));
    state.note_cut_off_compaction(200_000, 100_000);
    state.note_request(200_000, 50_000);
    state.set_reported_input_tokens(104_000, Some(104_000));
    assert!(state.holds_compaction(&config, 200_000, 140_000));
    assert!(!state.holds_compaction(&config, 200_000, 140_001));
    assert!(!state.holds_compaction(&config, 180_000, 100_000));
}

#[test]
fn test_session_state_assumes_the_fixed_part_only_until_it_is_measured() {
    let mut state = SessionState::new("test-session");
    state.assume_fixed_tokens(60_000);
    assert_eq!(state.fixed_tokens(), 60_000);
    state.note_request(200_000, 50_000);
    state.assume_fixed_tokens(60_000);
    assert_eq!(state.fixed_tokens(), 50_000);
}

/// The wait after a summary that was cut off ends before the window is full.
#[test]
fn test_session_state_tries_a_cut_off_summary_again_before_the_window_is_full() {
    let config = CompactionConfig::default();
    let mut state = SessionState::new("test-session");
    state.note_request(200_000, 50_000);
    state.note_cut_off_compaction(200_000, 182_000);
    assert!(state.holds_compaction(&config, 200_000, 196_000));
    assert!(!state.holds_compaction(&config, 200_000, 196_001));

    // A compaction that ran and left as much is no use before it has grown.
    state.note_compaction(132_000);
    state.note_request(200_000, 50_000);
    assert!(state.holds_compaction(&config, 200_000, 199_000));
}
