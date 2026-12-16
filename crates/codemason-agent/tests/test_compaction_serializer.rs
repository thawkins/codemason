//! External tests for `tests` from `crates/codemason-agent/src/compaction/serializer.rs`
//!
//! Relocated from the inline `#[cfg(test)]` module.

use codemason_agent::compaction::serializer::*;
use codemason_types::message::{Message, MessagePart, Role, ToolCallState, ToolCallStatus};

fn user_message(text: &str) -> Message {
    Message {
        id: "u1".to_string(),
        session_id: "s1".to_string(),
        role: Role::User,
        parts: vec![MessagePart::Text {
            text: text.to_string(),
        }],
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        edit_seq: 0,
    }
}

fn assistant_text_message(text: &str) -> Message {
    Message {
        id: "a1".to_string(),
        session_id: "s1".to_string(),
        role: Role::Assistant,
        parts: vec![MessagePart::Text {
            text: text.to_string(),
        }],
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        edit_seq: 0,
    }
}

#[test]
fn test_serialize_user() {
    let message = user_message("Hello, world!");
    let result = serialize_message(&message, TOOL_OUTPUT_MAX_CHARS);
    assert_eq!(result, "[User]: Hello, world!");
}

#[test]
fn test_serialize_assistant_text() {
    let message = assistant_text_message("Done.");
    let result = serialize_message(&message, TOOL_OUTPUT_MAX_CHARS);
    assert_eq!(result, "[Assistant]: Done.");
}

#[test]
fn test_serialize_assistant_tool_call_completed() {
    let message = Message {
        id: "a2".to_string(),
        session_id: "s1".to_string(),
        role: Role::Assistant,
        parts: vec![MessagePart::ToolCall {
            tool: "Bash".to_string(),
            call_id: "call_1".to_string(),
            state: Box::new(ToolCallState {
                status: ToolCallStatus::Completed,
                input: serde_json::json!("ls -la"),
                output: Some(serde_json::json!("file1.txt\nfile2.txt")),
                error: None,
                duration_ms: Some(123),
            }),
        }],
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        edit_seq: 0,
    };
    let result = serialize_message(&message, TOOL_OUTPUT_MAX_CHARS);
    assert!(result.contains("[Assistant tool call]: Bash(ls -la)"));
    assert!(result.contains("[Tool result]: file1.txt\nfile2.txt"));
}

#[test]
fn test_serialize_assistant_tool_call_error() {
    let message = Message {
        id: "a3".to_string(),
        session_id: "s1".to_string(),
        role: Role::Assistant,
        parts: vec![MessagePart::ToolCall {
            tool: "Bash".to_string(),
            call_id: "call_2".to_string(),
            state: Box::new(ToolCallState {
                status: ToolCallStatus::Error,
                input: serde_json::json!("bad"),
                output: None,
                error: Some("command not found".to_string()),
                duration_ms: None,
            }),
        }],
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        edit_seq: 0,
    };
    let result = serialize_message(&message, TOOL_OUTPUT_MAX_CHARS);
    assert!(result.contains("[Assistant tool call]: Bash(bad)"));
    assert!(result.contains("[Tool error]: command not found"));
}

#[test]
fn test_serialize_messages_joins_with_blank_line() {
    let messages = vec![user_message("Hi"), assistant_text_message("Hello")];
    let result = serialize_messages(&messages, TOOL_OUTPUT_MAX_CHARS).unwrap();
    assert_eq!(result, "[User]: Hi\n\n[Assistant]: Hello");
}

#[test]
fn test_serialize_messages_empty_returns_none() {
    let messages: Vec<Message> = vec![];
    assert!(serialize_messages(&messages, TOOL_OUTPUT_MAX_CHARS).is_none());
}

#[test]
fn test_serialize_tool_call_truncates_a_large_input_and_error() {
    // A write/edit call carries the whole file body, and an error can be just
    // as long: both are capped like the tool result so one recent call cannot
    // bloat the summary prompt (or overcharge the estimate past the cap).
    let big_input = "x".repeat(200_000);
    let big_error = "e".repeat(200_000);
    let message = Message {
        id: "a4".to_string(),
        session_id: "s1".to_string(),
        role: Role::Assistant,
        parts: vec![MessagePart::ToolCall {
            tool: "Write".to_string(),
            call_id: "call_3".to_string(),
            state: Box::new(ToolCallState {
                status: ToolCallStatus::Error,
                input: serde_json::json!({ "content": big_input }),
                output: None,
                error: Some(big_error),
                duration_ms: None,
            }),
        }],
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        edit_seq: 0,
    };
    let result = serialize_message(&message, TOOL_OUTPUT_MAX_CHARS);
    assert!(
        result.contains("[Assistant tool call]: Write("),
        "{result:.200}"
    );
    assert!(
        result.contains("[truncated]"),
        "the oversized input is marked truncated"
    );
    assert!(
        result.contains("[Tool error]: eee"),
        "the error is still reported: {result:.200}"
    );
    assert_eq!(
        result.matches("[truncated]").count(),
        2,
        "both the input and the error are capped: {result:.200}"
    );
    assert!(
        result.chars().count() < 2 * (TOOL_OUTPUT_MAX_CHARS + 32) + 200,
        "the serialised call stays bounded: {} chars",
        result.chars().count()
    );
}

#[test]
fn test_truncate() {
    assert_eq!(truncate("short", 100), "short");
    let long = "a".repeat(10_000);
    let truncated = truncate(&long, 10);
    assert!(truncated.starts_with("aaaaaaaaaa"));
    assert!(truncated.ends_with("\n[truncated]"));
    assert_eq!(truncated.len(), 10 + "\n[truncated]".len());
}

#[test]
fn test_truncate_is_unicode_safe() {
    // Regression for the coredump at serializer.rs:163: a byte-index cut
    // inside a multi-byte UTF-8 character used to panic. The string below
    // places a 3-byte em dash (U+2014) exactly where a 10-character cut
    // would slice a byte in the middle.
    let text = "123456789−after";
    let truncated = truncate(text, 10);
    assert_eq!(truncated, "123456789−\n[truncated]");

    // A string that is entirely multi-byte should also truncate safely.
    let unicode = "−−−−−−−−−−−−−−−−−−−−";
    assert_eq!(truncate(unicode, 5), "−−−−−\n[truncated]");
}
