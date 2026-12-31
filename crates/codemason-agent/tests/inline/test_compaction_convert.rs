//! External tests for the compaction `convert` module (T-012).
//!
//! These exercise the bidirectional `ChatMessage` <-> `Message` conversion used
//! by the compaction runner and the agent loop's pre-send / emergency-overflow
//! paths. The module is compiled into the crate's module tree via the
//! `#[path]` attribute in `convert.rs` so it can access the crate-private
//! `chat_messages_to_messages` / `messages_to_chat_messages` helpers. It lives
//! under `tests/inline/` so cargo does not also compile it as a standalone
//! integration test.

use codemason_types::llm::{ChatContent, ChatMessage, ContentPart};
use codemason_types::message::{Message, MessagePart, Role, ToolCallState, ToolCallStatus};

use crate::compaction::convert::{chat_messages_to_messages, messages_to_chat_messages};

fn user_text(text: &str) -> ChatMessage {
    ChatMessage {
        role: "user".to_string(),
        content: ChatContent::Text(text.to_string()),
    }
}

fn assistant_text(text: &str) -> ChatMessage {
    ChatMessage {
        role: "assistant".to_string(),
        content: ChatContent::Text(text.to_string()),
    }
}

fn assistant_tool_use(id: &str, name: &str, input: serde_json::Value) -> ChatMessage {
    ChatMessage {
        role: "assistant".to_string(),
        content: ChatContent::Parts(vec![ContentPart::ToolUse {
            id: id.to_string(),
            name: name.to_string(),
            input,
        }]),
    }
}

fn tool_result(id: &str, content: &str) -> ChatMessage {
    ChatMessage {
        role: "user".to_string(),
        content: ChatContent::Parts(vec![ContentPart::ToolResult {
            tool_use_id: id.to_string(),
            content: content.into(),
            is_error: false,
        }]),
    }
}

/// Helper: extract the first text content of a [`Message`], or empty string.
fn first_text(msg: &Message) -> String {
    msg.parts
        .iter()
        .find_map(|p| match p {
            MessagePart::Text { text } => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

#[test]
fn test_text_messages_round_trip_preserves_text() {
    let chat = vec![user_text("hello"), assistant_text("hi there")];
    let messages = chat_messages_to_messages(&chat);
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].role, Role::User);
    assert_eq!(first_text(&messages[0]), "hello");
    assert_eq!(messages[1].role, Role::Assistant);
    assert_eq!(first_text(&messages[1]), "hi there");

    // Back to chat messages - text content survives the round trip.
    let back = messages_to_chat_messages(&messages);
    assert_eq!(back.len(), 2);
    assert_eq!(back[0].role, "user");
    assert_eq!(back[1].role, "assistant");
    let text0 = match &back[0].content {
        ChatContent::Text(t) => t.clone(),
        _ => String::new(),
    };
    let text1 = match &back[1].content {
        ChatContent::Text(t) => t.clone(),
        _ => String::new(),
    };
    assert_eq!(text0, "hello");
    assert_eq!(text1, "hi there");
}

#[test]
fn test_tool_use_and_result_are_paired_into_tool_call_part() {
    // assistant tool use, then user tool result sharing the same id.
    let chat = vec![
        assistant_tool_use("call_1", "Bash", serde_json::json!("ls -la")),
        tool_result("call_1", "file1.txt\nfile2.txt"),
    ];
    let messages = chat_messages_to_messages(&chat);
    // The tool result is paired back into the preceding assistant message's
    // ToolCall part. The user-role chat message carrying the ToolResult still
    // produces a (now empty-parts) user Message, so we get two messages.
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].role, Role::Assistant);
    let tool_part = messages[0].parts.iter().find_map(|p| match p {
        MessagePart::ToolCall { state, .. } => Some(state.clone()),
        _ => None,
    });
    let state = tool_part.expect("expected a ToolCall part");
    assert_eq!(state.status, ToolCallStatus::Completed);
    assert_eq!(state.input, serde_json::json!("ls -la"));
    let output = state
        .output
        .as_ref()
        .and_then(|v| v.as_str().map(std::string::ToString::to_string))
        .unwrap_or_default();
    assert_eq!(output, "file1.txt\nfile2.txt");
}

#[test]
fn test_unpaired_tool_result_becomes_inline_text() {
    // A tool result with no preceding matching ToolUse id is rendered as an
    // inline text part so it is not silently dropped (FR-014).
    let chat = vec![tool_result("orphan_1", "leftover output")];
    let messages = chat_messages_to_messages(&chat);
    assert_eq!(messages.len(), 1);
    // The orphan result is carried as a user text message.
    assert_eq!(messages[0].role, Role::User);
    assert!(first_text(&messages[0]).contains("orphan_1"));
    assert!(first_text(&messages[0]).contains("leftover output"));
}

#[test]
fn test_messages_to_chat_messages_emits_tool_result_followup() {
    // Build an assistant Message carrying a completed ToolCall; converting it
    // back to chat messages must emit the assistant ToolUse part and a
    // following user ToolResult message so the provider sees the pair.
    let msg = Message {
        id: "m1".to_string(),
        session_id: "s1".to_string(),
        role: Role::Assistant,
        parts: vec![MessagePart::ToolCall {
            tool: "Bash".to_string(),
            call_id: "call_9".to_string(),
            state: Box::new(ToolCallState {
                status: ToolCallStatus::Completed,
                input: serde_json::json!("pwd"),
                output: Some(serde_json::json!("/home/user")),
                error: None,
                duration_ms: None,
            }),
        }],
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        edit_seq: 0,
    };
    let chat = messages_to_chat_messages(&[msg]);
    // Assistant ToolUse message + user ToolResult follow-up.
    assert_eq!(chat.len(), 2);
    assert_eq!(chat[0].role, "assistant");
    assert_eq!(chat[1].role, "user");
    let has_tool_use = matches!(&chat[0].content, ChatContent::Parts(parts) if parts
        .iter()
        .any(|p| matches!(p, ContentPart::ToolUse { id, .. } if id == "call_9")));
    assert!(has_tool_use, "assistant message must carry the ToolUse");
    let has_tool_result = matches!(&chat[1].content, ChatContent::Parts(parts) if parts
        .iter()
        .any(|p| matches!(p, ContentPart::ToolResult { tool_use_id, content, .. } if tool_use_id == "call_9" && &**content == "/home/user")));
    assert!(
        has_tool_result,
        "follow-up user message must carry the ToolResult"
    );
}

#[test]
fn test_tool_call_in_a_non_assistant_message_keeps_its_tool_result() {
    // The compaction Message recorded a ToolCall under a non-assistant role;
    // its ToolResult must still be emitted as a follow-up so the pair is not
    // silently dropped.
    let msg = Message {
        id: "m1".to_string(),
        session_id: "s1".to_string(),
        role: Role::User,
        parts: vec![MessagePart::ToolCall {
            tool: "Bash".to_string(),
            call_id: "call_9".to_string(),
            state: Box::new(ToolCallState {
                status: ToolCallStatus::Completed,
                input: serde_json::json!({"command": "pwd"}),
                output: Some(serde_json::json!("/home/user")),
                error: None,
                duration_ms: None,
            }),
        }],
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        edit_seq: 0,
    };
    let chat = messages_to_chat_messages(&[msg]);
    assert_eq!(chat.len(), 2, "tool result follow-up missing: {chat:?}");
    let has_tool_result = matches!(&chat[1].content, ChatContent::Parts(parts) if parts
        .iter()
        .any(|p| matches!(p, ContentPart::ToolResult { tool_use_id, .. } if tool_use_id == "call_9")));
    assert!(has_tool_result, "follow-up must carry the ToolResult");
}

#[test]
fn test_messages_to_chat_messages_tool_use_input_is_always_an_object() {
    // A refused call whose arguments could not be decoded records `null`;
    // Anthropic rejects a tool_use whose input is not an object.
    for recorded in [serde_json::Value::Null, serde_json::json!("pwd")] {
        let msg = Message {
            id: "m1".to_string(),
            session_id: "s1".to_string(),
            role: Role::Assistant,
            parts: vec![MessagePart::ToolCall {
                tool: "Bash".to_string(),
                call_id: "call_n".to_string(),
                state: Box::new(ToolCallState {
                    status: ToolCallStatus::Error,
                    input: recorded.clone(),
                    output: None,
                    error: Some("refused".to_string()),
                    duration_ms: None,
                }),
            }],
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
            edit_seq: 0,
        };
        let chat = messages_to_chat_messages(&[msg]);
        let input = match &chat[0].content {
            ChatContent::Parts(parts) => parts.iter().find_map(|p| match p {
                ContentPart::ToolUse { input, .. } => Some(input.clone()),
                _ => None,
            }),
            ChatContent::Text(_) => None,
        };
        let input = input.expect("assistant message must carry the ToolUse");
        assert!(
            input.is_object(),
            "tool_use input recorded as {recorded} must reach the provider as an object, got {input}"
        );
    }
}

#[test]
fn test_compaction_role_maps_to_assistant_chat_role() {
    // A compaction Message must be emitted as an `assistant` chat message so
    // providers that do not understand a custom role still receive the summary.
    let msg = Message {
        id: "c1".to_string(),
        session_id: "s1".to_string(),
        role: Role::Compaction,
        parts: vec![MessagePart::Text {
            text: "## Objective\n- ship it".to_string(),
        }],
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        edit_seq: 0,
    };
    let chat = messages_to_chat_messages(&[msg]);
    assert_eq!(chat.len(), 1);
    assert_eq!(chat[0].role, "assistant");
    let text = match &chat[0].content {
        ChatContent::Text(t) => t.clone(),
        _ => String::new(),
    };
    assert_eq!(text, "## Objective\n- ship it");
}

#[test]
fn test_empty_input_yields_empty_output() {
    assert!(chat_messages_to_messages(&[]).is_empty());
    assert!(messages_to_chat_messages(&[]).is_empty());
}

// --- PERF-037: O(n) tool pairing --------------------------------------------

/// PERF-037: 200 tool-use/result pairs must all pair correctly in one pass.
/// The previous O(n^2) backward scan produced identical output; this pins the
/// pairing behaviour for a large batch.
#[test]
fn test_many_tool_calls_pair_in_one_pass() {
    let mut chat: Vec<ChatMessage> = Vec::new();
    for i in 0..200 {
        chat.push(assistant_tool_use(
            &format!("call-{i}"),
            "read",
            serde_json::json!({"path": format!("file-{i}.rs")}),
        ));
        chat.push(ChatMessage {
            role: "user".to_string(),
            content: ChatContent::Parts(vec![ContentPart::ToolResult {
                tool_use_id: format!("call-{i}"),
                content: format!("contents of file {i}").into(),
                is_error: false,
            }]),
        });
    }

    let messages = chat_messages_to_messages(&chat);
    // One assistant message per pair (the user result messages contribute no
    // standalone message: each result pairs into the preceding assistant part).
    let tool_calls: Vec<_> = messages
        .iter()
        .flat_map(|m| m.parts.iter())
        .filter_map(|p| match p {
            MessagePart::ToolCall { call_id, state, .. } => {
                Some((call_id.clone(), state.output.clone()))
            }
            _ => None,
        })
        .collect();

    assert_eq!(tool_calls.len(), 200);
    for (i, (call_id, output)) in tool_calls.iter().enumerate() {
        assert_eq!(call_id, &format!("call-{i}"));
        assert_eq!(
            output.as_ref().and_then(|v| v.as_str()),
            Some(format!("contents of file {i}").as_str())
        );
    }
}

/// A `data:` URI the round trip must hand back out unchanged.
const DATA_URI: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUg==";

#[test]
fn test_image_data_uri_survives_a_compaction_round_trip() {
    // The pre-send and emergency compactions both convert the conversation to
    // chat messages and back. `chat_messages_to_messages` keeps an image's URL
    // in `ImageData::path`, so reading that as a file on the way out would fail
    // (there is no such file) and drop the image the provider had already
    // accepted - the attachment would vanish from the very next request.
    let chat = vec![ChatMessage {
        role: "user".to_string(),
        content: ChatContent::Parts(vec![ContentPart::ImageUrl {
            url: DATA_URI.to_string(),
        }]),
    }];

    let messages = chat_messages_to_messages(&chat);
    assert_eq!(messages.len(), 1, "one message");

    let chat_again = messages_to_chat_messages(&messages);
    let urls: Vec<&str> = chat_again
        .iter()
        .flat_map(|m| match &m.content {
            ChatContent::Parts(parts) => parts
                .iter()
                .filter_map(|p| match p {
                    ContentPart::ImageUrl { url } => Some(url.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            ChatContent::Text(_) => Vec::new(),
        })
        .collect();
    assert_eq!(
        urls,
        vec![DATA_URI],
        "the data URI is passed through, not read as a path"
    );
}

#[test]
fn test_image_http_url_survives_a_compaction_round_trip() {
    let url = "https://example.com/shot.png";
    let chat = vec![ChatMessage {
        role: "user".to_string(),
        content: ChatContent::Parts(vec![ContentPart::ImageUrl {
            url: url.to_string(),
        }]),
    }];

    let messages = chat_messages_to_messages(&chat);
    let chat_again = messages_to_chat_messages(&messages);
    let carried = chat_again.iter().any(|m| match &m.content {
        ChatContent::Parts(parts) => parts
            .iter()
            .any(|p| matches!(p, ContentPart::ImageUrl { url: u } if u == url)),
        ChatContent::Text(_) => false,
    });
    assert!(carried, "an https image URL is passed through unchanged");
}

#[test]
fn test_an_image_file_that_cannot_be_read_is_dropped() {
    // A path that names no file still yields no image part: the turn goes out
    // with its text rather than with a filename where the picture belonged.
    let msg = Message {
        id: "m1".to_string(),
        session_id: "s1".to_string(),
        role: Role::User,
        parts: vec![
            MessagePart::Text {
                text: "see attached".to_string(),
            },
            MessagePart::Image(Box::new(codemason_types::message::ImageData {
                mime_type: "image/png".to_string(),
                path: std::path::PathBuf::from("/nonexistent/codemason/missing.png"),
            })),
        ],
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        edit_seq: 0,
    };
    let chat = messages_to_chat_messages(&[msg]);
    let has_image = chat.iter().any(|m| match &m.content {
        ChatContent::Parts(parts) => parts
            .iter()
            .any(|p| matches!(p, ContentPart::ImageUrl { .. })),
        ChatContent::Text(_) => false,
    });
    assert!(
        !has_image,
        "an unreadable image is dropped, not sent as a path"
    );
}

/// A picture of a tool is not sent any more after a compaction. A picture left
/// without its result would look like one that the user attached.
#[test]
fn a_compaction_names_the_picture() {
    let result = |id: &str| ContentPart::ToolResult {
        tool_use_id: id.to_string(),
        content: "Image a.png: image/png, 80x60".into(),
        is_error: false,
    };
    let chat = vec![
        ChatMessage {
            role: "assistant".to_string(),
            content: ChatContent::Parts(vec![ContentPart::ToolUse {
                id: "call_1".to_string(),
                name: "read".to_string(),
                input: serde_json::json!({ "path": "a.png" }),
            }]),
        },
        ChatMessage {
            role: "user".to_string(),
            content: ChatContent::Parts(vec![
                result("call_1"),
                ContentPart::Text {
                    text: "Picture from `read` (call_1): image/png, 80x60".to_string(),
                },
                ContentPart::ImageUrl {
                    url: "data:image/png;base64,PIXELS".to_string(),
                },
                ContentPart::Text {
                    text: "[read hook guidance]\ntake care".to_string(),
                },
            ]),
        },
    ];
    let messages = chat_messages_to_messages(&chat);
    let MessagePart::ToolCall { state, .. } = &messages[0].parts[0] else {
        panic!("{messages:?}");
    };
    let output = state.output.as_ref().unwrap().as_str().unwrap();
    assert!(output.starts_with("Image a.png: image/png, 80x60"));
    assert!(output.contains("no longer sent"), "{output}");
    assert_eq!(messages[1].parts.len(), 1, "the guidance: {messages:?}");
    let back = format!("{:?}", messages_to_chat_messages(&messages));
    assert!(back.contains("take care") && !back.contains("PIXELS"));
}
