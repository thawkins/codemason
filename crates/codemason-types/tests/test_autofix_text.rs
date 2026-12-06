//! The one wording table for Auto-fix trigger kinds.
//!
//! The panel, the stored problem labels and the wake-up prompt all read
//! [`codemason_types::autofix_text`]; these tests pin the mapping so a new
//! kind cannot be added to one surface and forgotten on another.

use codemason_types::autofix_text;

#[test]
fn test_autofix_text_known_kinds_map_to_the_shared_table() {
    assert_eq!(
        autofix_text::kind_reason(autofix_text::CI_KEY),
        autofix_text::CI_LABEL
    );
    assert_eq!(
        autofix_text::kind_reason(autofix_text::CONFLICT_KEY),
        autofix_text::CONFLICT_LABEL
    );
    assert_eq!(
        autofix_text::kind_reason(autofix_text::REVIEW_KEY),
        autofix_text::REVIEW_LABEL
    );
}

#[test]
fn test_autofix_text_unknown_kind_is_returned_unchanged() {
    assert_eq!(autofix_text::kind_reason("checksum"), "checksum");
}

#[test]
fn test_autofix_text_review_label_names_discussion_notes_too() {
    // The drift this table removes: one surface said "new review comments"
    // while another said "new review comments or discussion notes".
    assert_eq!(
        autofix_text::REVIEW_LABEL,
        "new review comments or discussion notes"
    );
    assert_eq!(
        autofix_text::REVIEW_HEADLINE,
        "there are new review comments or discussion notes"
    );
}
