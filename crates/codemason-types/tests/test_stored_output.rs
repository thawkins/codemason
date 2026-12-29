//! Tests for the size limit of stored tool results (SQLITE T-02).

use std::borrow::Cow;

use codemason_types::message::{MessagePart, ToolCallState, ToolCallStatus};
use codemason_types::stored_output::{STORED_TEXT_MAX_BYTES, original_chars, parts_for_storage};
use serde_json::{Value, json};

fn call(tool: &str, output: Value, error: Option<String>) -> MessagePart {
    MessagePart::ToolCall {
        tool: tool.to_string(),
        call_id: "c1".to_string(),
        state: Box::new(ToolCallState {
            status: ToolCallStatus::Completed,
            input: json!({ "content": "i".repeat(100_000) }),
            output: Some(output),
            error,
            duration_ms: Some(1),
        }),
    }
}

fn state(part: &MessagePart) -> &ToolCallState {
    match part {
        MessagePart::ToolCall { state, .. } => state,
        other => panic!("not a tool call: {other:?}"),
    }
}

#[test]
fn test_stored_output_keeps_start_and_end_of_each_long_text() {
    let long = format!("{}{}", "a".repeat(100_000), "z".repeat(100_000));
    let output = json!({ "content": long, "lines": 7, "items": [{ "text": long }] });
    let parts = [call("Bash", output, Some(long.clone()))];
    let stored = parts_for_storage(&parts);
    let stored = state(&stored[0]);
    let output = stored.output.as_ref().unwrap();
    assert_eq!(output["lines"], 7);
    let texts = [
        output["content"].as_str().unwrap(),
        output["items"][0]["text"].as_str().unwrap(),
        stored.error.as_deref().unwrap(),
    ];
    for text in texts {
        assert!(text.len() <= STORED_TEXT_MAX_BYTES, "{}", text.len());
        assert!(text.starts_with(&"a".repeat(40_000)));
        assert!(text.ends_with(&"z".repeat(16_000)));
        assert!(text.contains("[... 135600 chars not stored ...]"));
        assert_eq!(original_chars(text), 200_000);
    }
    // The input of the call is what the model wrote.
    assert_eq!(stored.input, state(&parts[0]).input);
}

#[test]
fn test_stored_output_is_cut_only_once() {
    for unit in ["a", "\u{e9}", "\u{65e5}", "\u{1f600}"] {
        // One more byte in front moves the cuts into the characters.
        for front in ["", "x", "xy", "xyz"] {
            let text = format!("{front}{}", unit.repeat(90_000));
            let chars = text.chars().count();
            let parts = [call("Bash", json!(text), None)];
            let once = parts_for_storage(&parts).into_owned();
            let stored = state(&once[0]).output.as_ref().unwrap();
            assert_eq!(original_chars(stored.as_str().unwrap()), chars, "{unit}");
            let twice = parts_for_storage(&once);
            assert!(matches!(twice, Cow::Borrowed(_)), "{unit}");
        }
    }
}

#[test]
fn test_stored_output_leaves_the_rest_whole() {
    let long = "a".repeat(200_000);
    let parts = [
        MessagePart::Text { text: long.clone() },
        MessagePart::Reasoning {
            text: long.clone(),
            signature: Some("s".to_string()),
        },
        // Up to the limit, and the reports of sub-agents.
        call("Bash", json!("a".repeat(STORED_TEXT_MAX_BYTES)), None),
        call("wait_agents", json!({ "content": long }), None),
        call("list_agents", json!({ "content": long }), None),
    ];
    assert!(matches!(parts_for_storage(&parts), Cow::Borrowed(_)));
}

#[test]
fn test_stored_output_counts_a_printed_note_as_text() {
    let note = "\n\n[... 5 chars not stored ...]\n\n";
    for text in [note.to_string(), format!("{}{note}", "a".repeat(70_000))] {
        assert_eq!(original_chars(&text), text.len());
    }
}
