//! The pictures of tool results in a turn.

// `std::env::set_var` is unsafe in edition 2024.
#![allow(unsafe_code)]

use std::io::Cursor;

use codemason_agent::compaction::{estimate_history_message_tokens, estimate_message_tokens};
use codemason_agent::llm::{ChatContent, ChatMessage, ChatRequest, ContentPart};
use codemason_agent::message::{
    ImageData, Message, MessagePart, Role, ToolCallState, ToolCallStatus,
};
use codemason_agent::session::history::history_to_chat_messages;
use codemason_tools_core::tool_image::{ToolImage, store_image};
use serde_json::{Value, json};

#[path = "support/agent_turn.rs"]
mod agent_turn;
use agent_turn::Project;

/// Puts a PNG of that size into the project.
fn add_picture(project: &Project, name: &str, width: u32, height: u32) {
    std::fs::write(project.path().join(name), png(width, height)).unwrap();
}

fn read(path: &str) -> (&'static str, Value) {
    ("read", json!({ "path": path }))
}

#[cfg(unix)] // the hook is a shell command
#[tokio::test]
async fn a_hook_that_replaces_the_result_removes_the_picture() {
    let mut project = Project::new();
    project.auto_approve = true;
    add_picture(&project, "a.png", 80, 60);
    let (calls, _) = project.turn("general", &[read("a.png")]).await;
    assert!(calls[0].output.contains("\"images\""), "{calls:?}");

    project.config = json!({ "hooks": [{
        "trigger": "post_tool_use",
        "command": r#"echo '{"modified_output":{"content":"hidden"}}'"#
    }] });
    let (calls, _) = project.turn("general", &[read("a.png")]).await;
    assert_eq!(calls[0].output, r#"{"content":"hidden"}"#);
}

#[tokio::test]
async fn a_deny_rule_of_read_holds_for_a_picture() {
    let mut project = Project::with_careful(json!([
        { "permission": "read", "pattern": "secrets/**", "action": "deny" }
    ]));
    project.auto_approve = true;
    std::fs::create_dir(project.path().join("secrets")).unwrap();
    add_picture(&project, "secrets/a.png", 80, 60);
    add_picture(&project, "b.png", 80, 60);
    let calls = [read("secrets/a.png"), read("b.png")];
    let (calls, _) = project.turn("careful", &calls).await;
    assert!(!calls[0].done, "{calls:?}");
    assert!(calls[1].done, "{calls:?}");
}

/// A PNG of that size.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(width, height)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

/// The widths of the pictures in `messages`, in order.
fn widths(messages: &[ChatMessage]) -> Vec<u32> {
    use base64::Engine as _;
    let parts = messages.iter().flat_map(|message| match &message.content {
        ChatContent::Parts(parts) => parts.as_slice(),
        ChatContent::Text(_) => &[],
    });
    parts
        .filter_map(|part| match part {
            ContentPart::ImageUrl { url } => {
                let data = url.strip_prefix("data:image/png;base64,").unwrap();
                let bytes = base64::engine::general_purpose::STANDARD.decode(data);
                Some(image::load_from_memory(&bytes.unwrap()).unwrap().width())
            }
            _ => None,
        })
        .collect()
}

/// All texts beside the results of tools.
fn texts_beside_results(request: &ChatRequest) -> String {
    let messages = request.messages.iter().filter(|m| m.has_tool_result());
    let parts = messages.flat_map(|message| match &message.content {
        ChatContent::Parts(parts) => parts.as_slice(),
        ChatContent::Text(_) => &[],
    });
    parts
        .filter_map(|part| match part {
            ContentPart::Text { text } => Some(format!("{text}\n")),
            _ => None,
        })
        .collect()
}

/// A project with pictures of the widths 1 to 7, whose agent `general` sees.
fn gallery() -> Project {
    let mut project = Project::new();
    project.auto_approve = true;
    project.models = vec![("general", "sees"), ("build", "blind")];
    for (name, side) in ["1", "2", "3", "4", "5", "6", "7"].into_iter().zip(1..) {
        add_picture(&project, name, side, side);
    }
    project
}

#[tokio::test]
async fn the_next_request_has_the_picture() {
    let (_, requests) = gallery().turn("general", &[read("3")]).await;
    assert_eq!(widths(&requests[0].messages), [0u32; 0]);
    assert_eq!(widths(&requests[1].messages), [3]);
    let last = requests[1].messages.last().unwrap();
    let ChatContent::Parts(parts) = &last.content else {
        panic!("{last:?}");
    };
    assert!(matches!(parts[0], ContentPart::ToolResult { .. }));
    let texts = texts_beside_results(&requests[1]);
    assert!(texts.contains("read") && texts.contains("image/png, 3x3"));
}

#[tokio::test]
async fn the_next_turn_still_has_it() {
    let project = gallery();
    let calls = [read("3"), read("4")];
    let turns = project
        .turns(&[("general", &calls), ("general", &[])])
        .await;
    assert_eq!(widths(&turns[1].1[0].messages), [3, 4]);
}

#[tokio::test]
async fn a_model_without_vision_gets_text() {
    let (calls, requests) = gallery().turn("build", &[read("3")]).await;
    assert!(calls[0].done);
    assert_eq!(widths(&requests[1].messages), [0u32; 0]);
    let texts = texts_beside_results(&requests[1]);
    assert!(texts.contains("takes no pictures"), "{texts}");
}

#[tokio::test]
async fn a_change_of_model_decides_again() {
    let calls = [read("3")];
    let turns = gallery()
        .turns(&[("build", &calls), ("general", &[]), ("build", &[])])
        .await;
    assert_eq!(widths(&turns[0].1[1].messages), [0u32; 0]);
    assert_eq!(widths(&turns[1].1[0].messages), [3]);
    assert_eq!(widths(&turns[2].1[0].messages), [0u32; 0]);
}

#[tokio::test]
async fn an_unknown_model_gets_the_picture() {
    let mut project = gallery();
    project.models = vec![("general", "nobody-knows")];
    let (_, requests) = project.turn("general", &[read("3")]).await;
    assert_eq!(widths(&requests[1].messages), [3]);
}

#[tokio::test]
async fn only_the_newest_five_are_sent() {
    let calls = ["1", "2", "3", "4", "5", "6", "7"].map(read);
    let turns = gallery()
        .turns(&[("general", &calls), ("general", &[])])
        .await;
    for request in [turns[0].1.last().unwrap(), &turns[1].1[0]] {
        assert_eq!(widths(&request.messages), [3, 4, 5, 6, 7]);
        let texts = texts_beside_results(request);
        assert_eq!(texts.matches("not sent again").count(), 2, "{texts}");
    }
}

/// The history of a session: the user attached a picture, then a tool gave one
/// of each width.
fn history(images: &[ToolImage]) -> Vec<Message> {
    let folder = crate::test_temp_dir().unwrap().keep();
    let attached = folder.join("attached.png");
    std::fs::write(&attached, png(99, 1)).unwrap();
    let user = MessagePart::Image(Box::new(ImageData {
        mime_type: "image/png".to_string(),
        path: attached,
    }));
    let calls = images.iter().map(|image| MessagePart::ToolCall {
        tool: "shot".to_string(),
        call_id: format!("call-{}", image.width),
        state: Box::new(ToolCallState {
            status: ToolCallStatus::Completed,
            input: json!({}),
            output: Some(json!({ "content": "taken", "images": [image] })),
            error: None,
            duration_ms: None,
        }),
    });
    vec![
        Message::new("s", Role::User, vec![user]),
        Message::new("s", Role::Assistant, calls.collect()),
    ]
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // the data folder must stay the same
async fn an_attached_image_is_not_counted() {
    let _lock = crate::global_env_lock();
    let images: Vec<_> = (1..=6)
        .map(|side| store_image(&png(side, side)).unwrap())
        .collect();
    let messages = history_to_chat_messages(&history(&images)).await;
    assert_eq!(widths(&messages), [99, 2, 3, 4, 5, 6]);
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_missing_file_does_not_stop_the_turn() {
    let _lock = crate::global_env_lock();
    let images = [21, 22].map(|side| store_image(&png(side, side)).unwrap());
    std::fs::remove_file(&images[0].path).unwrap();
    let messages = history_to_chat_messages(&history(&images)).await;
    assert_eq!(widths(&messages), [99, 22]);
    assert!(format!("{messages:?}").contains("is gone"));
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_picture_counts_as_a_picture_in_the_estimate() {
    let _lock = crate::global_env_lock();
    let images = [31, 32].map(|side| store_image(&png(side, side)).unwrap());
    let history = history(&images);
    let messages = history_to_chat_messages(&history).await;
    let sent: usize = messages[1..].iter().map(estimate_message_tokens).sum();
    assert_eq!(estimate_history_message_tokens(&history[1]), sent);
    assert!(sent > 2000);
}

#[tokio::test]
async fn a_refused_picture_is_left_out_and_the_turn_goes_on() {
    let mut project = gallery();
    project.models = vec![("general", "refuses")];
    let calls = [read("3")];
    let turns = project
        .turns(&[("general", &calls), ("general", &[])])
        .await;
    for (_, requests) in &turns {
        let [.., refused, repeated] = requests.as_slice() else {
            panic!("{} requests", requests.len());
        };
        assert_eq!(widths(&refused.messages), [3]);
        assert_eq!(widths(&repeated.messages), [0u32; 0]);
        assert!(texts_beside_results(repeated).contains("takes no pictures"));
    }
}

#[tokio::test]
async fn the_config_of_the_user_decides_first() {
    for (model, sees) in [("blind", true), ("sees", false), ("nobody-knows", false)] {
        let mut project = gallery();
        project.models = vec![("general", model)];
        project.config = json!({ "provider": { "ollama": { "models": {
            model: { "capabilities": { "vision": sees } }
        } } } });
        let (_, requests) = project.turn("general", &[read("3")]).await;
        assert_eq!(!widths(&requests[1].messages).is_empty(), sees, "{model}");
    }
}
