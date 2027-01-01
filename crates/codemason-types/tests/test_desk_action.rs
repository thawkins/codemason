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

/// A request arrives from the wire, so the number is whatever it says. `i32::MIN` has
/// no positive counterpart: taking its absolute value panics with overflow checks and
/// returns a negative number without them, which would pass for a small scroll.
#[test]
fn an_extreme_scroll_is_refused() {
    for notches in [i32::MIN, i32::MAX] {
        let err = Action::Scroll { notches }
            .check()
            .expect_err("an extreme scroll is refused");
        assert!(err.contains("scroll"), "{err}");
    }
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
