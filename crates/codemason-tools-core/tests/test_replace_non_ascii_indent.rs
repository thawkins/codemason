//! An `old_string` indented with non-ASCII whitespace never panics the edit
//! cascade (deep-refactor audit 2026-12-05, AG3-02). `indent_shift` cut both
//! indentation prefixes at a byte count taken from the other string, so an
//! NBSP (two bytes) against a space (one) sliced inside a character.

use codemason_tools_core::replace::{CascadeMatch, find_replacement_cascade};

const FILE: &str = "fn a() {\n x();\n y();\n}\n";

#[test]
fn test_replace_nbsp_indented_needle_does_not_panic() {
    // A copy-pasted NBSP-indented block that adds a line, against a file
    // indented with spaces: the case that reached the byte slice.
    let result = std::panic::catch_unwind(|| {
        find_replacement_cascade(
            FILE,
            "\u{a0}x();\n\u{a0}y();\n",
            "\u{a0}x();\n\u{a0}z();\n\u{a0}y();\n",
        )
    });
    assert!(result.is_ok(), "the cascade panicked on NBSP indentation");
}

#[test]
fn test_replace_ascii_indent_shift_is_unchanged() {
    // The uniform shift `indent_shift` exists for still applies: a needle
    // quoted with three spaces too many, adding a line.
    let content = "fn a() {\n    x();\n    y();\n}\n";
    match find_replacement_cascade(
        content,
        "       x();\n       y();\n",
        "       x();\n       z();\n       y();\n",
    ) {
        CascadeMatch::Found { new_str, .. } => {
            assert_eq!(new_str, "    x();\n    z();\n    y();\n");
        }
        CascadeMatch::Failed(reason) => panic!("no match: {reason:?}"),
    }
}
