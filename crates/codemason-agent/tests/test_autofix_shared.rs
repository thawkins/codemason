//! The definitions every Auto-fix surface shares (`codemason_agent::autofix`):
//! the attempt kinds, the request label and the mode word.
//!
//! Each of them used to be written once per consumer - the Auto-fix panel, the
//! `autofix_status` tool, `/autofix status` and the session menu - and the four
//! mode words had already drifted apart (`off (/autofix on to turn it on)`
//! against `off`). These pin the one copy, so a word changed here is the word
//! every surface prints.

use codemason_agent::autofix::{AutofixMode, TriggerKind, delay_until_due, request_label};
use codemason_agent::project::RemoteKind;

#[test]
fn test_trigger_kind_all_is_every_kind_in_reporting_order() {
    // Dropping a kind here silently stops the panel counting it, the
    // `autofix_status` tool reporting it and `/autofix status` naming it, all
    // at once - which is exactly what one list buys and why it is pinned.
    assert_eq!(
        TriggerKind::all().map(TriggerKind::as_str),
        ["ci", "conflict", "review"]
    );
}

#[test]
fn test_request_label_names_the_forge_spelling() {
    assert_eq!(request_label(Some(RemoteKind::GitHub), 12), "PR #12");
    assert_eq!(request_label(Some(RemoteKind::GitLab), 5), "MR !5");
    assert_eq!(
        request_label(None, 3),
        "request #3",
        "an unknown forge is still a request, not a bare number"
    );
}

#[test]
fn test_autofix_mode_word_is_the_one_every_surface_prints() {
    assert_eq!(AutofixMode::of(true, false).word(), "on");
    assert_eq!(AutofixMode::of(true, true).word(), "paused");
    assert_eq!(AutofixMode::of(false, false).word(), "off");
    assert_eq!(
        AutofixMode::of(false, true).word(),
        "off",
        "off wins over a stale paused flag"
    );
}

#[test]
fn test_autofix_mode_rank_puts_watching_first() {
    // The exact numbers, not just their order: a surface may sort or group by
    // the rank itself, and any monotonic renumbering would keep a relative
    // assertion green while changing what was pinned.
    assert_eq!(
        [
            AutofixMode::On.rank(),
            AutofixMode::Paused.rank(),
            AutofixMode::Off.rank()
        ],
        [0, 1, 2],
        "on, then paused, then off"
    );
}

#[test]
fn test_autofix_delay_until_due_schedules_from_the_start_of_the_tick() {
    use std::time::{Duration, Instant};

    let period = Duration::from_secs(30);
    // A tick that has just begun waits (very nearly) the whole period: the
    // next one is scheduled from when this one *began*.
    let wait = delay_until_due(Instant::now(), period);
    assert!(
        wait <= period && wait > Duration::from_secs(29),
        "a fresh tick waits the period, got {wait:?}"
    );
    // A tick that used five of thirty seconds waits the remaining twenty-five,
    // not another thirty.
    let partway = Instant::now()
        .checked_sub(Duration::from_secs(5))
        .expect("five seconds ago");
    let wait = delay_until_due(partway, period);
    assert!(
        wait <= Duration::from_secs(25) && wait > Duration::from_secs(24),
        "a five-second tick waits what is left of its period, got {wait:?}"
    );
    // A tick that overran the period yields zero rather than a negative sleep:
    // poll again at once.
    let overran = Instant::now()
        .checked_sub(Duration::from_secs(31))
        .expect("thirty-one seconds ago");
    assert_eq!(
        delay_until_due(overran, period),
        Duration::ZERO,
        "an overrun yields zero, never a negative duration"
    );
}
