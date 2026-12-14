//! Coverage for the HTML tag stripper in [`codemason_types::html`].
//!
//! Pins the exact output of `strip_tags` that the research and masterfetch
//! extraction paths rely on.

use codemason_types::html::strip_tags;

#[test]
fn strip_tags_inserts_a_space_at_each_tag_boundary() {
    assert_eq!(strip_tags("foo<b>bar</b>"), "foo bar ");
    assert_eq!(strip_tags("<p>Hi</p>"), " Hi ");
}

#[test]
fn strip_tags_preserves_text_when_no_tags_present() {
    assert_eq!(strip_tags("plain text"), "plain text");
    assert_eq!(strip_tags(""), "");
}

#[test]
fn strip_tags_ignores_content_inside_the_tag() {
    assert_eq!(strip_tags("<a href=\"x\">link</a>"), " link ");
    // A lone `<` with no closing `>` swallows the remainder.
    assert_eq!(strip_tags("a<b c"), "a ");
}
