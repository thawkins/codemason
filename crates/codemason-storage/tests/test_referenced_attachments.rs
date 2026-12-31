//! Coverage for `Storage::referenced_attachment_paths`, the query the pasted
//! image pruner uses so it never deletes a picture a stored message names.
//!
//! A stored message keeps only the image's *path*: the file lives in a scratch
//! directory that is swept by age, so deleting one under a message leaves that
//! session unable to show, or resend, the picture. The scan must therefore
//! report every image part, across every session, and must fail rather than
//! skip a row it cannot read.

use codemason_storage::storage::Storage;
use codemason_types::message::{ImageData, Message, MessagePart, Role};

fn storage() -> Storage {
    let s = Storage::open_in_memory().expect("storage");
    s.create_session("sess-1", "/tmp/project").expect("session");
    s.create_session("sess-2", "/tmp/other").expect("session");
    s
}

fn image_message(session: &str, path: &str) -> Message {
    Message::new(
        session,
        Role::User,
        vec![
            MessagePart::Text {
                text: "see attached".to_string(),
            },
            MessagePart::Image(Box::new(ImageData {
                mime_type: "image/png".to_string(),
                path: std::path::PathBuf::from(path),
            })),
        ],
    )
}

#[test]
fn reports_the_image_path_of_a_stored_message() {
    let storage = storage();
    storage
        .create_message(&image_message("sess-1", "/tmp/target/temp/paste_a.png"))
        .expect("create");

    let paths = storage.referenced_attachment_paths().expect("scan");
    assert_eq!(
        paths,
        vec![std::path::PathBuf::from("/tmp/target/temp/paste_a.png")],
        "the attachment the message names is reported"
    );
}

#[test]
fn reports_attachments_across_every_session() {
    let storage = storage();
    storage
        .create_message(&image_message("sess-1", "/tmp/one.png"))
        .expect("create");
    storage
        .create_message(&image_message("sess-2", "/tmp/two.png"))
        .expect("create");

    let mut paths = storage.referenced_attachment_paths().expect("scan");
    paths.sort();
    assert_eq!(
        paths,
        vec![
            std::path::PathBuf::from("/tmp/one.png"),
            std::path::PathBuf::from("/tmp/two.png"),
        ],
        "an attachment from any session is protected"
    );
}

#[test]
fn reports_every_attachment_of_one_message() {
    let storage = storage();
    let message = Message::new(
        "sess-1",
        Role::User,
        vec![
            MessagePart::Image(Box::new(ImageData {
                mime_type: "image/png".to_string(),
                path: std::path::PathBuf::from("/tmp/a.png"),
            })),
            MessagePart::Image(Box::new(ImageData {
                mime_type: "image/jpeg".to_string(),
                path: std::path::PathBuf::from("/tmp/b.jpg"),
            })),
        ],
    );
    storage.create_message(&message).expect("create");

    let mut paths = storage.referenced_attachment_paths().expect("scan");
    paths.sort();
    assert_eq!(
        paths,
        vec![
            std::path::PathBuf::from("/tmp/a.png"),
            std::path::PathBuf::from("/tmp/b.jpg"),
        ]
    );
}

#[test]
fn ignores_messages_with_no_image() {
    let storage = storage();
    storage
        .create_message(&Message::user_text("sess-1", "no pictures here"))
        .expect("create");

    assert_eq!(
        storage.referenced_attachment_paths().expect("scan"),
        [] as [std::path::PathBuf; 0],
        "a text-only history names no attachment"
    );
}

#[test]
fn is_empty_with_no_messages_at_all() {
    let storage = storage();
    assert_eq!(
        storage.referenced_attachment_paths().expect("scan"),
        [] as [std::path::PathBuf; 0]
    );
}

#[test]
fn the_pictures_of_a_tool_call_are_named() {
    use codemason_types::message::{ToolCallState, ToolCallStatus};
    let storage = storage();
    let call = |output: serde_json::Value| MessagePart::ToolCall {
        tool: "read".to_string(),
        call_id: "call-1".to_string(),
        state: Box::new(ToolCallState {
            status: ToolCallStatus::Completed,
            input: serde_json::json!({}),
            output: Some(output),
            error: None,
            duration_ms: None,
        }),
    };
    let calls = vec![
        call(serde_json::json!({ "images": [{ "path": "/s/a.png" }, { "path": "/s/b.png" }] })),
        call(serde_json::json!({ "images": "none" })),
        call(serde_json::json!("text")),
    ];
    storage
        .create_message(&Message::new("sess-1", Role::Assistant, calls))
        .unwrap();
    let paths = storage.referenced_attachment_paths().unwrap();
    assert_eq!(
        paths,
        ["/s/a.png", "/s/b.png"].map(std::path::PathBuf::from)
    );
}

/// The messages are read in parts, so that others can read between them.
#[test]
fn many_messages_are_all_read() {
    let storage = storage();
    let expected: Vec<_> = (0..450).map(|n| format!("/tmp/{n}.png")).collect();
    for path in &expected {
        storage
            .create_message(&image_message("sess-1", path))
            .unwrap();
    }
    let paths = storage.referenced_attachment_paths().unwrap();
    assert!(paths.iter().eq(expected.iter().map(std::path::Path::new)));
}
