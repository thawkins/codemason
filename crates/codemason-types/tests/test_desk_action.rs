//! The action a model may ask of a captured window: what may be typed, which keys may be
//! pressed and how far a scroll may go, and how the request reads on the wire.

use codemason_types::desk::{Action, Ask, KEYS, MAX_SCROLL, MAX_TEXT, Request};

#[test]
fn test_desk_action_text_must_be_present_and_short() {
    assert!(
        Action::Type {
            text: String::new()
        }
        .check()
        .is_err()
    );
    assert!(Action::Type { text: "hi".into() }.check().is_ok());
    let long = "a".repeat(MAX_TEXT + 1);
    assert!(Action::Type { text: long }.check().is_err());
    let exact = "a".repeat(MAX_TEXT);
    assert!(Action::Type { text: exact }.check().is_ok());
}

#[test]
fn test_desk_action_text_may_not_hold_a_control_character() {
    let err = Action::Type {
        text: "a\nb".into(),
    }
    .check()
    .expect_err("refused");
    assert!(err.contains("control"), "{err}");
    assert!(
        Action::Type {
            text: "a\tb".into()
        }
        .check()
        .is_err()
    );
}

#[test]
fn test_desk_action_only_the_listed_keys_may_be_pressed() {
    assert!(
        Action::Key {
            name: "Return".into()
        }
        .check()
        .is_ok()
    );
    for key in KEYS {
        assert!(
            Action::Key {
                name: (*key).into()
            }
            .check()
            .is_ok(),
            "{key}"
        );
    }
    let err = Action::Key {
        name: "Super_L".into(),
    }
    .check()
    .expect_err("refused");
    assert!(err.contains("Super_L"), "{err}");
}

#[test]
fn test_desk_action_scroll_is_a_nonzero_step_within_the_limit() {
    assert!(Action::Scroll { notches: 0 }.check().is_err());
    assert!(Action::Scroll { notches: 1 }.check().is_ok());
    assert!(
        Action::Scroll {
            notches: -MAX_SCROLL
        }
        .check()
        .is_ok()
    );
    assert!(
        Action::Scroll {
            notches: MAX_SCROLL + 1
        }
        .check()
        .is_err()
    );
    assert!(
        Action::Scroll {
            notches: -(MAX_SCROLL + 1)
        }
        .check()
        .is_err()
    );
}

#[test]
fn test_desk_action_a_click_is_checked_by_the_window_not_here() {
    assert!(Action::Click { x: 0, y: 0 }.check().is_ok());
}

#[test]
fn test_desk_action_request_reads_from_the_wire() {
    let line = r#"{"id":7,"do":"act","window":3,"action":{"what":"click","x":10,"y":20}}"#;
    let ask: Ask = serde_json::from_str(line).expect("parsed");
    assert_eq!(ask.id, 7);
    assert_eq!(
        ask.request,
        Request::Act {
            window: 3,
            action: Action::Click { x: 10, y: 20 },
        }
    );
}

/// The distance of `i32::MIN` from zero does not fit an `i32`.
#[test]
fn test_desk_action_the_lowest_scroll_is_refused() {
    let lowest = Action::Scroll { notches: i32::MIN };
    assert!(lowest.check().is_err());
}

fn at(action: Action) -> Action {
    let action = Box::new(action);
    Action::At { x: 3, y: 4, action }
}

/// Only what goes to the focus or the pointer is aimed, and it has the same limits.
#[test]
fn test_desk_action_an_aimed_action_is_checked_as_its_own() {
    assert!(at(Action::Type { text: "hi".into() }).check().is_ok());
    assert!(at(Action::Type { text: "a\n".into() }).check().is_err());
    assert!(at(Action::Key { name: "F1".into() }).check().is_err());
    assert!(at(Action::Click { x: 1, y: 1 }).check().is_err());
    assert!(at(at(Action::Scroll { notches: 1 })).check().is_err());
}

#[test]
fn test_desk_action_text_keys_and_scrolls_are_not_aimed_by_themselves() {
    let scroll = Action::Scroll { notches: 1 };
    assert!(!scroll.is_aimed());
    assert!(!Action::Key { name: "Tab".into() }.is_aimed());
    assert!(!Action::Type { text: "hi".into() }.is_aimed());
    assert!(at(scroll).is_aimed());
    assert!(Action::Click { x: 1, y: 1 }.is_aimed());
}
