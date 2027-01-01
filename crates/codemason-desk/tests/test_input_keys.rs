//! The keysyms that an action presses: every key the protocol allows has one, and a
//! character is typed as its code point.

use codemason_desk::input::{keysym_of_char, keysym_of_key};
use codemason_types::desk::KEYS;

#[test]
fn test_input_every_allowed_key_has_a_keysym() {
    for key in KEYS {
        assert!(keysym_of_key(key).is_some(), "{key} has no keysym");
    }
}

#[test]
fn test_input_a_key_outside_the_allow_list_has_no_keysym() {
    assert_eq!(keysym_of_key("Super_L"), None);
}

#[test]
fn test_input_latin1_characters_are_their_code_point() {
    assert_eq!(keysym_of_char('a'), 0x61);
    assert_eq!(keysym_of_char('é'), 0xe9);
}

#[test]
fn test_input_other_characters_use_the_unicode_form() {
    assert_eq!(keysym_of_char('€'), 0x0100_0000 | 0x20ac);
}
