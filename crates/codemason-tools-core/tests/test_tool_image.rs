//! The store for the pictures of tool results.

use std::collections::HashSet;
use std::io::Cursor;
use std::path::PathBuf;
use std::time::Duration;

use codemason_tools_core::tool_image::{
    self, ToolImage, image_format, images_of, prune, store_image, store_root,
};
use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use serde_json::json;

/// A picture of that size as a file of that format.
fn picture(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
    let plain = RgbImage::from_pixel(width, height, Rgb([200, 30, 30]));
    encoded(plain, format)
}

fn encoded(picture: RgbImage, format: ImageFormat) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(picture)
        .write_to(&mut bytes, format)
        .unwrap();
    bytes.into_inner()
}

/// A picture that no format makes small without loss.
fn noise(width: u32, height: u32) -> RgbImage {
    let mut state = 1u32;
    RgbImage::from_fn(width, height, |_, _| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let [a, b, c, _] = state.to_be_bytes();
        Rgb([a, b, c])
    })
}

/// How many files the store has.
fn stored() -> usize {
    std::fs::read_dir(store_root().unwrap()).map_or(0, Iterator::count)
}

#[test]
fn a_small_picture_is_kept_as_it_is() {
    let _lock = crate::global_env_lock();
    for (format, mime) in [
        (ImageFormat::Png, "image/png"),
        (ImageFormat::Jpeg, "image/jpeg"),
        (ImageFormat::WebP, "image/webp"),
    ] {
        let bytes = picture(80, 60, format);
        let first = store_image(&bytes).unwrap();
        assert_eq!(std::fs::read(&first.path).unwrap(), bytes);
        assert_eq!(first.mime_type, mime);
        assert_eq!((first.width, first.height), (80, 60));
        assert_eq!(first.path.parent(), store_root().as_deref());
        assert_eq!(store_image(&bytes).unwrap(), first, "one file for both");
        assert_eq!(tool_image::note(&first), format!("{mime}, 80x60"));
    }
}

#[test]
fn a_large_picture_is_made_smaller() {
    let _lock = crate::global_env_lock();
    let kept = store_image(&picture(3000, 1500, ImageFormat::Png)).unwrap();
    assert_eq!((kept.width, kept.height), (2000, 1000));
    let read = image::open(&kept.path).unwrap();
    assert_eq!((read.width(), read.height()), (2000, 1000));
}

#[test]
fn a_heavy_picture_becomes_a_jpeg_under_the_limit() {
    let _lock = crate::global_env_lock();
    let bytes = encoded(noise(1400, 1400), ImageFormat::Png);
    assert!(bytes.len() > 2 * 1024 * 1024);
    let kept = store_image(&bytes).unwrap();
    assert_eq!(kept.mime_type, "image/jpeg");
    assert!(std::fs::metadata(&kept.path).unwrap().len() <= 2 * 1024 * 1024);
    assert_eq!(kept.width, kept.height);
}

#[test]
fn a_gif_becomes_a_png() {
    let _lock = crate::global_env_lock();
    let kept = store_image(&picture(20, 10, ImageFormat::Gif)).unwrap();
    assert_eq!(kept.mime_type, "image/png");
    let bytes = std::fs::read(&kept.path).unwrap();
    assert_eq!(image_format(&bytes), Some(ImageFormat::Png));
}

#[test]
fn what_is_no_picture_is_refused() {
    let _lock = crate::global_env_lock();
    let png = picture(300, 300, ImageFormat::Png);
    // The header says 10000 x 10000 pixels; nothing behind it is looked at.
    let mut huge = picture(20, 10, ImageFormat::Gif);
    huge[6..10].copy_from_slice(&[0x10, 0x27, 0x10, 0x27]);
    let mut heavy = png.clone();
    heavy.resize(21 * 1024 * 1024, 0);
    let before = stored();
    for (what, bytes) in [
        ("text", b"hello".to_vec()),
        ("svg", b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec()),
        ("cut", png[..png.len() / 2].to_vec()),
        ("too many pixels", huge),
        ("too many bytes", heavy),
    ] {
        let error = format!("{:#}", store_image(&bytes).unwrap_err());
        assert!(
            !what.starts_with("too many") || error.contains("too large"),
            "{what}: {error}"
        );
    }
    assert_eq!(stored(), before);
}

#[test]
fn a_path_outside_the_store_is_ignored() {
    let _lock = crate::global_env_lock();
    let kept = store_image(&picture(30, 30, ImageFormat::Png)).unwrap();
    let root = store_root().unwrap();
    let elsewhere = root.parent().unwrap().join("secret.png");
    std::fs::write(&elsewhere, b"secret").unwrap();
    let named = |path: PathBuf| ToolImage {
        path,
        ..kept.clone()
    };
    let mut images = vec![
        json!(named(elsewhere.clone())),
        json!(named(root.join("..").join("secret.png"))),
        json!(named(root.join(".."))),
        json!(named(PathBuf::from("secret.png"))),
        json!({ "path": 1 }),
        json!(kept),
    ];
    #[cfg(unix)]
    {
        let link = root.join("link.png");
        std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
        images.push(json!(named(link)));
    }
    let mut odd = json!(kept);
    odd["mime_type"] = json!("text/html");
    images.push(odd);
    assert_eq!(images_of(Some(&json!({ "images": images }))), [kept]);
    assert!(images_of(Some(&json!({ "images": "none" }))).is_empty());
    assert!(images_of(None).is_empty());
}

#[test]
fn only_unnamed_old_files_are_pruned() {
    let _lock = crate::global_env_lock();
    let [named, old, new] = [41, 42, 43].map(|side| {
        store_image(&picture(side, side, ImageFormat::Png))
            .unwrap()
            .path
    });
    let long_ago = filetime::FileTime::from_unix_time(1_000_000, 0);
    for path in [&named, &old] {
        filetime::set_file_mtime(path, long_ago).unwrap();
    }
    let keep = HashSet::from([named.clone()]);
    prune(&keep, Duration::from_secs(3600)).unwrap();
    assert!(named.exists() && new.exists());
    assert!(!old.exists());
}

/// The sweep keeps what the messages of the database name, so both belong to the
/// same profile: that of another one must not lose its pictures.
#[test]
fn the_store_is_beside_the_database() {
    let _lock = crate::global_env_lock();
    let state = codemason_config::user_dirs::global_state_dir().unwrap();
    assert_eq!(store_root().unwrap(), state.join("tool_images"));
}

/// A picture that is given again is new again: the message that names it is not
/// saved yet.
#[test]
fn the_same_picture_again_is_not_old() {
    let _lock = crate::global_env_lock();
    let bytes = picture(71, 3, ImageFormat::Png);
    let first = store_image(&bytes).unwrap();
    let file = std::fs::File::options()
        .write(true)
        .open(&first.path)
        .unwrap();
    let hours = Duration::from_hours(2);
    file.set_modified(std::time::SystemTime::now() - hours)
        .unwrap();
    drop(file);
    store_image(&bytes).unwrap();
    prune(&HashSet::new(), Duration::from_hours(1)).unwrap();
    assert!(first.path.exists());
}
