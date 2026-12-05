//! The definitions every Auto-fix surface shares (`codemason_agent::autofix`):
//! the attempt kinds, the request label and the mode word.
//!
//! Each of them used to be written once per consumer - the Auto-fix panel, the
//! `autofix_status` tool, `/autofix status` and the session menu - and the four
//! mode words had already drifted apart (`off (/autofix on to turn it on)`
//! against `off`). These pin the one copy, so a word changed here is the word
//! every surface prints.

use codemason_agent::autofix::{AutofixMode, TriggerKind, request_label};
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
    assert!(AutofixMode::On.rank() < AutofixMode::Paused.rank());
    assert!(AutofixMode::Paused.rank() < AutofixMode::Off.rank());
}
