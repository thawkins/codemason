//! The files of the pictures that tools gave go when no message names them any
//! more, and stay as long as one does.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use codemason_agent::StartupTimings;
use codemason_agent::message::{Message, MessagePart, Role, ToolCallState, ToolCallStatus};
use codemason_agent::storage::Storage;
use codemason_app_core::app::{App, StartupSession};
use codemason_app_core::clipboard::sweep_tool_images;
use codemason_tools_core::tool_image::{ToolImage, store_image};
use serde_json::json;

#[path = "support/mod.rs"]
mod support;

const HOUR: Duration = Duration::from_hours(1);

/// A picture of that width in the store, whose file is two days old.
fn old_picture(width: u32) -> ToolImage {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(width, 1)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    let image = store_image(&bytes.into_inner()).unwrap();
    let then = filetime::FileTime::from_system_time(SystemTime::now() - 48 * HOUR);
    filetime::set_file_mtime(&image.path, then).unwrap();
    image
}

/// Stores a session with a tool call that gave `image`.
fn session(storage: &Storage, id: &str, image: &ToolImage) {
    storage.create_session(id, "/tmp/project").unwrap();
    let call = MessagePart::ToolCall {
        tool: "read".to_string(),
        call_id: "call-1".to_string(),
        state: Box::new(ToolCallState {
            status: ToolCallStatus::Completed,
            input: json!({ "path": "a.png" }),
            output: Some(json!({ "content": "Image a.png", "images": [image] })),
            error: None,
            duration_ms: None,
        }),
    };
    let message = Message::new(id, Role::Assistant, vec![call]);
    storage.create_message(&message).unwrap();
}

/// Waits until `path` is gone, for at most five seconds.
async fn gone(path: &Path) -> bool {
    for _ in 0..100 {
        if !path.exists() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

fn delete(app: &mut App, id: &str) {
    app.request_delete_session(id).unwrap();
    app.row_action_confirm_accept();
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // the profile must stay the same
async fn a_deleted_session_loses_its_pictures() {
    let _lock = crate::global_env_lock();
    let mut app = support::make_app();
    let [deleted, kept] = [41, 42].map(old_picture);
    session(&app.storage, "deleted", &deleted);
    session(&app.storage, "kept", &kept);
    delete(&mut app, "deleted");
    assert!(gone(&deleted.path).await);
    assert!(kept.path.exists());
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_copy_of_the_session_keeps_them() {
    let _lock = crate::global_env_lock();
    let app = support::make_app();
    let [shared, other] = [43, 44].map(old_picture);
    session(&app.storage, "first", &shared);
    app.storage.fork_session("first", "copy", "Copy").unwrap();
    app.storage.delete_session("first").unwrap();
    assert_eq!(sweep_tool_images(&app.storage, HOUR).unwrap(), 1);
    assert!(shared.path.exists() && !other.path.exists());
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn the_start_of_the_app_removes_pictures_without_a_message() {
    let _lock = crate::global_env_lock();
    let mut app = support::make_app();
    let [orphan, kept] = [45, 46].map(old_picture);
    session(&app.storage, "kept", &kept);
    app.run_startup(&StartupSession::New, Vec::new(), StartupTimings::new())
        .await;
    assert!(gone(&orphan.path).await);
    assert!(kept.path.exists());
}

#[test]
fn a_message_that_cannot_be_read_stops_the_sweep() {
    let _lock = crate::global_env_lock();
    let storage = Storage::open_in_memory().unwrap();
    storage.create_session("s", "/tmp/project").unwrap();
    let time = "2024-01-01T00:00:00Z";
    storage
        .conn_lock_for_test()
        .unwrap()
        .execute(
            "INSERT INTO messages (id, session_id, role, parts, created_at, updated_at) \
             VALUES ('bad', 's', 'user', 'not json', ?1, ?1)",
            [time],
        )
        .unwrap();
    let picture: PathBuf = old_picture(47).path;
    assert_eq!(sweep_tool_images(&storage, HOUR).unwrap(), 0);
    assert!(picture.exists());
}
