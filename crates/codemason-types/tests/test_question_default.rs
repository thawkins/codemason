//! Tests for the shared default-option rule of an `AskUserQuestion` request
//! (spec `userquestion` FR-024).
//!
//! The rule is one implementation so the option the widget marks `(default)`,
//! the option the countdown names, the option the widget seeds its selection
//! with and the option a timeout answers with cannot disagree. These tests pin
//! the resolution order: an explicit index, then an option saying
//! `recommended`, then the first option.

use codemason_types::question::{
    RECOMMENDED_OPTION_WORD, clamp_option_index, recommended_option_index,
    resolve_default_option_index,
};

/// `options` as owned strings, the shape the resolver takes.
fn options(texts: &[&str]) -> Vec<String> {
    texts.iter().map(|text| (*text).to_string()).collect()
}

#[test]
fn test_recommended_word_is_the_literal_the_rule_documents() {
    assert_eq!(RECOMMENDED_OPTION_WORD, "recommended");
}

#[test]
fn test_recommended_option_index_finds_the_first_option_that_says_so() {
    assert_eq!(
        recommended_option_index(&options(&["pytest", "jest (recommended)", "junit"])),
        Some(1)
    );
    // The first one wins when several say it.
    assert_eq!(
        recommended_option_index(&options(&["a recommended", "b recommended"])),
        Some(0)
    );
}

#[test]
fn test_recommended_option_index_ignores_case_and_position_in_the_text() {
    assert_eq!(
        recommended_option_index(&options(&["pytest", "JEST (Recommended)"])),
        Some(1),
        "matching is case-insensitive"
    );
    assert_eq!(
        recommended_option_index(&options(&["pytest", "Recommended: clippy"])),
        Some(1),
        "the word may lead the option"
    );
}

#[test]
fn test_recommended_option_index_is_none_without_the_word() {
    assert_eq!(
        recommended_option_index(&options(&["pytest", "jest"])),
        None
    );
    assert_eq!(recommended_option_index(&[]), None);
}

#[test]
fn test_an_explicit_index_wins_over_a_recommended_option() {
    assert_eq!(
        resolve_default_option_index(&options(&["pytest", "jest (recommended)"]), Some(0)),
        Some(0),
        "a named default is honoured, not replaced by the recommended row"
    );
}

#[test]
fn test_an_out_of_range_index_is_clamped_rather_than_dropped() {
    // An explicit index still resolves to a row; the recommended option must
    // not take over just because the named index was out of range.
    assert_eq!(
        resolve_default_option_index(&options(&["a", "b (recommended)", "c"]), Some(99)),
        Some(2)
    );
}

#[test]
fn test_no_named_default_falls_back_to_the_recommended_option() {
    assert_eq!(
        resolve_default_option_index(&options(&["pytest", "jest (recommended)", "junit"]), None),
        Some(1)
    );
}

#[test]
fn test_no_named_default_and_no_recommended_option_is_the_first_option() {
    assert_eq!(
        resolve_default_option_index(&options(&["pytest", "jest"]), None),
        Some(0)
    );
}

#[test]
fn test_a_question_with_no_options_has_no_default() {
    assert_eq!(resolve_default_option_index(&[], None), None);
    assert_eq!(resolve_default_option_index(&[], Some(2)), None);
}

#[test]
fn test_clamp_option_index_keeps_an_index_inside_the_list() {
    assert_eq!(clamp_option_index(3, Some(1)), 1);
    assert_eq!(clamp_option_index(3, Some(9)), 2);
    assert_eq!(clamp_option_index(3, None), 0);
    assert_eq!(clamp_option_index(0, Some(5)), 0);
}

/// An option that says it is *not* recommended must not become the default
/// (deep-refactor audit 2026-12-05, AG3-11, owner decision D-03): the word
/// counts only as a whole word that no negation precedes.
#[test]
fn test_recommended_option_index_skips_a_negated_recommendation() {
    for negated in [
        "rm -rf (not recommended)",
        "Never recommended: force push",
        "non-recommended mirror",
        "NOT RECOMMENDED",
    ] {
        assert_eq!(
            recommended_option_index(&options(&[negated, "keep"])),
            None,
            "{negated:?} is not a recommendation"
        );
    }
    assert_eq!(
        recommended_option_index(&options(&["a (not recommended)", "b (recommended)"])),
        Some(1),
        "the negated option is passed over for the real recommendation"
    );
}

/// The word counts only on its own, not inside a longer word.
#[test]
fn test_recommended_option_index_needs_the_whole_word() {
    assert_eq!(
        recommended_option_index(&options(&["unrecommended", "recommendedly"])),
        None
    );
    // Lowercasing `İ` yields `i` plus a combining dot, which is not
    // alphanumeric; a word boundary must not appear where the text has none.
    assert_eq!(
        recommended_option_index(&options(&["\u{130}recommended"])),
        None,
        "one word that ends in `recommended` is not the word itself"
    );
}
