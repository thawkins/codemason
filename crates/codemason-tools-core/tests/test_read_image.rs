//! `read` gives a picture as a picture.

use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

use codemason_tools_core::read::ReadTool;
use codemason_tools_core::tool_image::images_of;
use codemason_tools_core::{Tool, ToolContext, ToolOutput};
use codemason_types::event::EventBus;
use image::{DynamicImage, ImageFormat, RgbImage};
use serde_json::json;

fn picture(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(RgbImage::new(width, height))
        .write_to(&mut bytes, format)
        .unwrap();
    bytes.into_inner()
}

/// A folder of the test's own, below `target/temp`.
fn folder() -> tempfile::TempDir {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/temp");
    std::fs::create_dir_all(&root).unwrap();
    tempfile::tempdir_in(root.canonicalize().unwrap()).unwrap()
}

async fn read(folder: &Path, path: &str) -> anyhow::Result<ToolOutput> {
    let ctx = ToolContext {
        session_id: "test".to_string(),
        working_dir: folder.to_path_buf(),
        event_bus: Arc::new(EventBus::new(16)),
        read_timestamps: Arc::default(),
        canonical_cache: Arc::new(codemason_tools_core::CanonicalPathCache::new()),
        allowed_roots: vec![folder.to_path_buf()],
    };
    ReadTool.execute(json!({ "path": path }), &ctx).await
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // the data folder must stay the same
async fn each_type_gives_a_picture() {
    let _lock = crate::global_env_lock();
    let folder = folder();
    for (name, format, mime) in [
        ("a.png", ImageFormat::Png, "image/png"),
        ("a.jpg", ImageFormat::Jpeg, "image/jpeg"),
        ("a.webp", ImageFormat::WebP, "image/webp"),
        ("a.gif", ImageFormat::Gif, "image/png"),
    ] {
        std::fs::write(folder.path().join(name), picture(40, 30, format)).unwrap();
        let output = read(folder.path(), name).await.unwrap();
        let images = images_of(output.metadata.as_ref());
        assert_eq!(images.len(), 1, "{name}");
        assert_eq!(images[0].mime_type, mime);
        assert_eq!((images[0].width, images[0].height), (40, 30));
        assert_eq!(output.content, format!("Image {name}: {mime}, 40x30"));
    }
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn the_bytes_decide_not_the_name() {
    let _lock = crate::global_env_lock();
    let folder = folder();
    let png = picture(8, 8, ImageFormat::Png);
    std::fs::write(folder.path().join("picture.txt"), png).unwrap();
    std::fs::write(folder.path().join("text.png"), "just words").unwrap();
    let output = read(folder.path(), "picture.txt").await.unwrap();
    assert_eq!(images_of(output.metadata.as_ref()).len(), 1);
    let output = read(folder.path(), "text.png").await.unwrap();
    assert!(output.content.contains("just words"));
    assert!(images_of(output.metadata.as_ref()).is_empty());
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_broken_picture_is_an_error() {
    let _lock = crate::global_env_lock();
    let folder = folder();
    let png = picture(300, 300, ImageFormat::Png);
    std::fs::write(folder.path().join("cut.png"), &png[..png.len() / 2]).unwrap();
    let error = read(folder.path(), "cut.png").await.err().unwrap();
    assert!(format!("{error:#}").contains("cut.png"), "{error:#}");
    assert!(format!("{error:#}").contains("picture"), "{error:#}");
}

#[tokio::test]
async fn outside_the_allowed_folders_is_refused() {
    let folder = folder();
    let inside = folder.path().join("inside");
    std::fs::create_dir(&inside).unwrap();
    let png = picture(8, 8, ImageFormat::Png);
    std::fs::write(folder.path().join("secret.png"), png).unwrap();
    assert!(read(&inside, "../secret.png").await.is_err());
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_later_change_keeps_the_picture() {
    let _lock = crate::global_env_lock();
    let folder = folder();
    let file = folder.path().join("a.png");
    let png = picture(8, 8, ImageFormat::Png);
    std::fs::write(&file, &png).unwrap();
    let output = read(folder.path(), "a.png").await.unwrap();
    std::fs::write(&file, "gone").unwrap();
    let stored = &images_of(output.metadata.as_ref())[0].path;
    assert_eq!(std::fs::read(stored).unwrap(), png);
}
