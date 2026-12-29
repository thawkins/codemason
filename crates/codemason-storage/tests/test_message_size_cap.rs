//! Every way to write a message keeps to the size limit (SQLITE T-02).

use codemason_storage::storage::Storage;
use codemason_types::message::{Message, MessagePart, Role, ToolCallState, ToolCallStatus};
use codemason_types::stored_output::STORED_TEXT_MAX_BYTES;
use serde_json::json;

fn message() -> Message {
    let mut message = Message::user_text("s", "");
    message.role = Role::Assistant;
    message.parts = vec![
        MessagePart::Text {
            text: "needle".to_string(),
        },
        MessagePart::ToolCall {
            tool: "Read".to_string(),
            call_id: "c1".to_string(),
            state: Box::new(ToolCallState {
                status: ToolCallStatus::Completed,
                input: json!({}),
                output: Some(json!({ "content": "a".repeat(5_000_000) })),
                error: None,
                duration_ms: None,
            }),
        },
    ];
    message
}

fn assert_cut(storage: &Storage, how: &str) {
    let messages = storage.get_messages("s").unwrap();
    let MessagePart::ToolCall { state, .. } = &messages[0].parts[1] else {
        panic!("{how}: not a tool call");
    };
    let content = state.output.as_ref().unwrap()["content"].as_str().unwrap();
    assert!(content.len() <= STORED_TEXT_MAX_BYTES, "{how}");
    assert!(content.contains("chars not stored"), "{how}");
    assert_eq!(messages[0].text_content(), "needle", "{how}");
}

#[test]
fn test_message_size_cap_holds_for_every_write() {
    let writes: [(&str, fn(&Storage)); 5] = [
        ("create", |s| s.create_message(&message()).unwrap()),
        ("create several", |s| {
            s.create_messages(&[message()]).unwrap();
        }),
        ("replace", |s| {
            s.replace_messages("s", &[message()]).unwrap();
        }),
        ("update", |s| {
            let mut message = message();
            let parts = std::mem::take(&mut message.parts);
            s.create_message(&message).unwrap();
            message.parts = parts;
            s.update_message(&message).unwrap();
        }),
        ("interim update", |s| {
            let mut message = message();
            let parts = std::mem::take(&mut message.parts);
            s.create_message(&message).unwrap();
            message.parts = parts;
            s.update_message_parts_skip_fts(&message).unwrap();
        }),
    ];
    for (how, write) in writes {
        let storage = Storage::open_in_memory().unwrap();
        storage.create_session("s", "/work").unwrap();
        write(&storage);
        assert_cut(&storage, how);
    }
}
