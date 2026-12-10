//! The shared caret editor behind every key-routed search box: caret movement,
//! insertion and deletion, and the clamping a mouse press relies on.
//!
//! These are the rules the store dialogs' search fields, the connector
//! server-address prompt and the sessions sidebar filter all get from
//! [`TextCaret::apply`], so they are pinned once here rather than once per
//! field.

use codemason_types::caret::{CaretEdit, TextCaret};

/// Apply one edit to `text` at `caret`.
fn edit(text: &mut String, caret: &mut TextCaret, edit: CaretEdit) -> bool {
    caret.apply(text, edit)
}

#[test]
fn test_caret_starts_at_the_end_of_the_text_it_is_given() {
    let caret = TextCaret::at_end("plugins");
    assert_eq!(caret.index(), 7);
    assert_eq!(TextCaret::at_end("").index(), 0);
    // Characters, not bytes: a multi-byte query counts as its characters.
    assert_eq!(TextCaret::at_end("caf\u{e9}").index(), 4);
}

#[test]
fn test_caret_left_and_right_stop_at_either_end() {
    let mut text = String::from("ab");
    let mut caret = TextCaret::at_end(&text);
    assert!(!edit(&mut text, &mut caret, CaretEdit::Left));
    assert_eq!(caret.index(), 1);
    assert!(!edit(&mut text, &mut caret, CaretEdit::Left));
    assert_eq!(caret.index(), 0, "Left at the start stays put");
    assert!(!edit(&mut text, &mut caret, CaretEdit::Right));
    assert_eq!(caret.index(), 1);
    assert!(!edit(&mut text, &mut caret, CaretEdit::Right));
    assert!(!edit(&mut text, &mut caret, CaretEdit::Right));
    assert_eq!(caret.index(), 2, "Right at the end stays put");
    assert_eq!(text, "ab", "moving never changes the text");
}

#[test]
fn test_caret_home_and_end_go_to_either_end() {
    let mut text = String::from("abc");
    let mut caret = TextCaret::at(1);
    assert!(!edit(&mut text, &mut caret, CaretEdit::Home));
    assert_eq!(caret.index(), 0);
    assert!(!edit(&mut text, &mut caret, CaretEdit::End));
    assert_eq!(caret.index(), 3);
}

#[test]
fn test_typing_inserts_at_the_caret_not_at_the_end() {
    let mut text = String::from("plg");
    let mut caret = TextCaret::at(2);
    assert!(edit(&mut text, &mut caret, CaretEdit::Insert('u')));
    assert_eq!(text, "plug");
    assert_eq!(caret.index(), 3, "the caret follows the character typed");
    // A multi-byte character inserts by character, not by byte.
    assert!(edit(&mut text, &mut caret, CaretEdit::Insert('\u{e9}')));
    assert_eq!(text, "plu\u{e9}g");
    assert_eq!(caret.index(), 4);
}

#[test]
fn test_backspace_deletes_before_the_caret_and_delete_after_it() {
    let mut text = String::from("abc");
    let mut caret = TextCaret::at(1);
    assert!(edit(&mut text, &mut caret, CaretEdit::Backspace));
    assert_eq!(text, "bc");
    assert_eq!(caret.index(), 0);
    assert!(
        !edit(&mut text, &mut caret, CaretEdit::Backspace),
        "nothing before the start"
    );
    assert!(edit(&mut text, &mut caret, CaretEdit::Delete));
    assert_eq!(text, "c", "Delete removes the character under the caret");
    assert_eq!(caret.index(), 0);
    assert!(edit(&mut text, &mut caret, CaretEdit::Delete));
    assert_eq!(text, "");
    assert!(
        !edit(&mut text, &mut caret, CaretEdit::Delete),
        "nothing under the caret at the end"
    );
}

#[test]
fn test_word_moves_land_on_word_boundaries() {
    let text = String::from("git hub copilot");
    let mut caret = TextCaret::at_end(&text);
    let mut buf = text.clone();
    assert!(!edit(&mut buf, &mut caret, CaretEdit::WordLeft));
    assert_eq!(caret.index(), 8);
    assert!(!edit(&mut buf, &mut caret, CaretEdit::WordLeft));
    assert_eq!(caret.index(), 4);
    assert!(!edit(&mut buf, &mut caret, CaretEdit::WordLeft));
    assert_eq!(caret.index(), 0);
    assert!(!edit(&mut buf, &mut caret, CaretEdit::WordLeft));
    assert_eq!(caret.index(), 0, "WordLeft at the start stays put");
    assert!(!edit(&mut buf, &mut caret, CaretEdit::WordRight));
    assert_eq!(caret.index(), 4);
    assert!(!edit(&mut buf, &mut caret, CaretEdit::WordRight));
    assert_eq!(caret.index(), 8);
    assert!(!edit(&mut buf, &mut caret, CaretEdit::WordRight));
    assert_eq!(caret.index(), 15);
    assert!(!edit(&mut buf, &mut caret, CaretEdit::WordRight));
    assert_eq!(caret.index(), 15, "WordRight at the end stays put");
    assert_eq!(buf, text, "moving never changes the text");
}

#[test]
fn test_delete_word_left_removes_the_previous_word() {
    let mut text = String::from("git hub");
    let mut caret = TextCaret::at_end(&text);
    assert!(edit(&mut text, &mut caret, CaretEdit::DeleteWordLeft));
    assert_eq!(text, "git ");
    assert_eq!(caret.index(), 4);
    assert!(edit(&mut text, &mut caret, CaretEdit::DeleteWordLeft));
    assert_eq!(text, "", "the trailing space goes with the word");
    assert_eq!(caret.index(), 0);
    assert!(!edit(&mut text, &mut caret, CaretEdit::DeleteWordLeft));
}

#[test]
fn test_delete_to_end_and_clear() {
    let mut text = String::from("weather");
    let mut caret = TextCaret::at(3);
    assert!(edit(&mut text, &mut caret, CaretEdit::DeleteToEnd));
    assert_eq!(text, "wea");
    assert_eq!(caret.index(), 3);
    assert!(!edit(&mut text, &mut caret, CaretEdit::DeleteToEnd));
    assert!(edit(&mut text, &mut caret, CaretEdit::Clear));
    assert_eq!(text, "");
    assert_eq!(caret.index(), 0);
    assert!(!edit(&mut text, &mut caret, CaretEdit::Clear));
}

#[test]
fn test_pasted_text_inserts_at_the_caret_and_drops_control_characters() {
    let mut text = String::from("ab");
    let mut caret = TextCaret::at(1);
    assert!(edit(
        &mut text,
        &mut caret,
        CaretEdit::InsertText("1\n2\r".to_string())
    ));
    assert_eq!(text, "a12b", "a newline has no place in a one-line field");
    assert_eq!(caret.index(), 3);
    assert!(
        !edit(&mut text, &mut caret, CaretEdit::InsertText(String::new())),
        "an empty paste changes nothing"
    );
}

#[test]
fn test_caret_set_clamps_to_the_text_it_is_given() {
    // What a mouse press relies on: a position past the text parks at its end,
    // never out of bounds.
    let mut caret = TextCaret::at(99);
    caret.set(99, "abc");
    assert_eq!(caret.index(), 3);
    caret.set(1, "abc");
    assert_eq!(caret.index(), 1);
    caret.set(2, "");
    assert_eq!(caret.index(), 0);
}

#[test]
fn test_caret_clamps_itself_before_editing_shorter_text() {
    // A caret held across a shorter value (a search cleared under it) edits the
    // end rather than panicking on an out-of-range byte offset.
    let mut text = String::from("ab");
    let mut caret = TextCaret::at_end(&text);
    text.clear();
    assert!(!edit(&mut text, &mut caret, CaretEdit::Delete));
    assert!(edit(&mut text, &mut caret, CaretEdit::Insert('x')));
    assert_eq!(text, "x");
}

#[test]
fn test_edits_report_whether_the_text_changed() {
    // The caller re-filters only when the text changed, so a move must say it
    // did not.
    let mut text = String::from("ab");
    let mut caret = TextCaret::at(0);
    for movement in [
        CaretEdit::Left,
        CaretEdit::Right,
        CaretEdit::Home,
        CaretEdit::End,
        CaretEdit::WordLeft,
        CaretEdit::WordRight,
    ] {
        assert!(
            !edit(&mut text, &mut caret, movement.clone()),
            "{movement:?} moved the caret, so it changed nothing"
        );
    }
    assert!(edit(&mut text, &mut caret, CaretEdit::Insert('c')));
    assert!(edit(&mut text, &mut caret, CaretEdit::Backspace));
}
