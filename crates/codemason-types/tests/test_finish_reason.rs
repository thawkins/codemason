//! Coverage for [`FinishReason`]'s three label mappings.
//!
//! `as_str`, the `Display` impl, and `from_label` must agree so the persisted
//! label and the remote relay's inverse mapping cannot drift.

use codemason_types::event::{CutOff, FinishReason};

const LABELS: [(&str, FinishReason); 7] = [
    ("stop", FinishReason::Stop),
    ("tool_use", FinishReason::ToolUse),
    ("length", FinishReason::Length),
    ("context_window", FinishReason::ContextWindow),
    ("content_filter", FinishReason::ContentFilter),
    ("cancelled", FinishReason::Cancelled),
    ("truncation", FinishReason::Truncation),
];

#[test]
fn as_str_matches_every_reason() {
    for (label, reason) in &LABELS {
        assert_eq!(reason.as_str(), *label);
    }
}

#[test]
fn display_matches_as_str() {
    for (label, reason) in &LABELS {
        assert_eq!(reason.to_string(), *label);
    }
}

#[test]
fn from_label_round_trips_every_reason() {
    for (label, reason) in &LABELS {
        assert_eq!(FinishReason::from_label(label), *reason);
    }
}

#[test]
fn from_label_defaults_unknown_to_stop() {
    assert_eq!(FinishReason::from_label(""), FinishReason::Stop);
    assert_eq!(FinishReason::from_label("nonsense"), FinishReason::Stop);
    assert_eq!(FinishReason::from_label("STOP"), FinishReason::Stop);
}

/// Only a reason that says so makes a reply a cut-off one.
#[test]
fn cut_off_names_what_ended_an_incomplete_reply() {
    for (_, reason) in &LABELS {
        let expected = match reason {
            FinishReason::Length | FinishReason::Truncation => Some(CutOff::ReplyLength),
            FinishReason::ContextWindow => Some(CutOff::ContextWindow),
            FinishReason::ContentFilter => Some(CutOff::Blocked),
            FinishReason::Stop | FinishReason::ToolUse | FinishReason::Cancelled => None,
        };
        assert_eq!(reason.cut_off(), expected, "{reason}");
    }
}
