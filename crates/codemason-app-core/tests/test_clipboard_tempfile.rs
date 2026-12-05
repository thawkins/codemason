//! Tests for secure temp file handling, percent-decoding, and clipboard limits.
//!
//! Covers Tasks 3.1, 3.2, and 3.3 from the TUI compliance plan (Milestone 3).

use codemason_app_core::app::{percent_decode_path, save_clipboard_image_to_temp};

// =========================================================================
// percent_decode_path - ASCII
// =========================================================================

#[test]
fn test_percent_decode_no_encoding() {
    let path = percent_decode_path("/home/user/file.txt");
    assert_eq!(path, std::path::PathBuf::from("/home/user/file.txt"));
}

#[test]
fn test_percent_decode_space() {
    let path = percent_decode_path("/home/user/my%20file.txt");
    assert_eq!(path, std::path::PathBuf::from("/home/user/my file.txt"));
}

#[test]
fn test_percent_decode_multiple_encoded() {
    let path = percent_decode_path("/a%20b%2Fc%23d");
    // %20 = space, %2F = /, %23 = #
    assert_eq!(path, std::path::PathBuf::from("/a b/c#d"));
}

#[test]
fn test_percent_decode_hash_and_percent() {
    let path = percent_decode_path("/dir%23name/file%25.txt");
    // %23 = #, %25 = %
    assert_eq!(path, std::path::PathBuf::from("/dir#name/file%.txt"));
}

// =========================================================================
// percent_decode_path - multi-byte UTF-8
// =========================================================================

#[test]
fn test_percent_decode_utf8_accented() {
    // "café" -> c a f %C3%A9
    let path = percent_decode_path("/caf%C3%A9");
    assert_eq!(path, std::path::PathBuf::from("/café"));
}

#[test]
fn test_percent_decode_utf8_cjk() {
    // 中 = U+4E2D = E4 B8 AD in UTF-8
    let path = percent_decode_path("/%E4%B8%AD%E6%96%87");
    assert_eq!(path, std::path::PathBuf::from("/中文"));
}

#[test]
fn test_percent_decode_utf8_emoji() {
    //  = U+1F980 = F0 9F A6 80 in UTF-8
    let path = percent_decode_path("/emoji_%F0%9F%A6%80");
    assert_eq!(path, std::path::PathBuf::from("/emoji_🦀"));
}

// =========================================================================
// percent_decode_path - malformed sequences
// =========================================================================

#[test]
fn test_percent_decode_trailing_percent() {
    // Lone % at the end - pass through as literal
    let path = percent_decode_path("/file%");
    assert_eq!(path, std::path::PathBuf::from("/file%"));
}

#[test]
fn test_percent_decode_percent_single_hex() {
    // %A (only one hex digit) - pass through as literal
    let path = percent_decode_path("/file%A");
    assert_eq!(path, std::path::PathBuf::from("/file%A"));
}

#[test]
fn test_percent_decode_invalid_hex() {
    // %ZZ is not valid hex - pass through as literal
    let path = percent_decode_path("/file%ZZname");
    assert_eq!(path, std::path::PathBuf::from("/file%ZZname"));
}

#[test]
fn test_percent_decode_empty() {
    let path = percent_decode_path("");
    assert_eq!(path, std::path::PathBuf::from(""));
}

#[test]
fn test_percent_decode_only_percent() {
    let path = percent_decode_path("%%%");
    // First % tries to read "%%" as hex -> invalid, passed through literally.
    // Second % has only one char left -> passed through literally.
    // Third % is the last char -> passed through literally.
    assert_eq!(path, std::path::PathBuf::from("%%%"));
}

// =========================================================================
// percent_decode_path - non-UTF-8 on Unix
// =========================================================================

#[cfg(unix)]
#[test]
fn test_percent_decode_non_utf8_bytes() {
    use std::os::unix::ffi::OsStrExt;

    // %FF is not valid UTF-8, but on Unix it should survive as a raw byte.
    let path = percent_decode_path("/file%FF");
    let os_bytes = path.as_os_str().as_bytes();
    assert_eq!(os_bytes, b"/file\xFF");
}

#[cfg(unix)]
#[test]
fn test_percent_decode_latin1_sequence() {
    use std::os::unix::ffi::OsStrExt;

    // %E9 alone (not part of a multi-byte UTF-8 sequence) is 0xE9 (Latin-1 'é')
    let path = percent_decode_path("/caf%E9");
    let os_bytes = path.as_os_str().as_bytes();
    assert_eq!(os_bytes, b"/caf\xE9");
}

// =========================================================================
// save_clipboard_image_to_temp - happy path
// =========================================================================

#[test]
fn test_save_clipboard_image_creates_file() {
    // Create a tiny 2×2 RGBA image.
    let pixels: Vec<u8> = vec![
        255, 0, 0, 255, // red
        0, 255, 0, 255, // green
        0, 0, 255, 255, // blue
        255, 255, 0, 255, // yellow
    ];
    let img = arboard::ImageData {
        width: 2,
        height: 2,
        bytes: std::borrow::Cow::Owned(pixels),
    };

    let path = save_clipboard_image_to_temp(&img).expect("should create temp file");
    assert!(path.exists(), "temp file should exist on disk");
    assert_eq!(
        path.extension().and_then(|e| e.to_str()),
        Some("png"),
        "file should have .png extension"
    );

    // Must live under the project's target/temp/ directory.
    let cwd = std::env::current_dir().expect("current dir");
    let expected_parent = cwd.join("target").join("temp");
    assert!(
        path.strip_prefix(&expected_parent).is_ok(),
        "temp file should be under {} (got {})",
        expected_parent.display(),
        path.display()
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = std::fs::metadata(&path).unwrap().permissions();
        assert_eq!(
            perms.mode() & 0o777,
            0o600,
            "clipboard temp file should be readable only by owner"
        );
    }

    // Verify the file starts with a PNG magic number.
    let header = std::fs::read(&path).unwrap();
    assert!(header.len() >= 8);
    assert_eq!(&header[..4], b"\x89PNG");

    // Clean up.
    let _ = std::fs::remove_file(&path);
}

#[test]
fn test_save_clipboard_image_unique_paths() {
    let pixels: Vec<u8> = vec![0u8; 4]; // 1×1 RGBA
    let img = arboard::ImageData {
        width: 1,
        height: 1,
        bytes: std::borrow::Cow::Owned(pixels),
    };

    let path1 = save_clipboard_image_to_temp(&img).unwrap();
    let path2 = save_clipboard_image_to_temp(&img).unwrap();
    assert_ne!(path1, path2, "each call should produce a unique temp file");

    let _ = std::fs::remove_file(&path1);
    let _ = std::fs::remove_file(&path2);
}

// =========================================================================
// save_clipboard_image_to_temp - size limit
// =========================================================================

#[test]
fn test_save_clipboard_image_rejects_oversized_buffer() {
    // 50 MB + 1 byte
    let too_big = vec![0u8; 50 * 1024 * 1024 + 1];
    let img = arboard::ImageData {
        width: 1,
        height: 1,
        bytes: std::borrow::Cow::Owned(too_big),
    };

    let err = save_clipboard_image_to_temp(&img).unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("too large"),
        "error should mention size: {msg}"
    );
}

#[test]
fn test_save_clipboard_image_rejects_oversized_dimensions() {
    // 16385 × 1 exceeds MAX_CLIPBOARD_IMAGE_DIM.
    let pixels = vec![0u8; 16385 * 4];
    let img = arboard::ImageData {
        width: 16385,
        height: 1,
        bytes: std::borrow::Cow::Owned(pixels),
    };

    let err = save_clipboard_image_to_temp(&img).unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("dimensions too large"),
        "error should mention dimensions: {msg}"
    );
}

#[test]
fn test_save_clipboard_image_dimension_mismatch() {
    // 2×2 but only 4 bytes (not 16).
    let pixels = vec![0u8; 4];
    let img = arboard::ImageData {
        width: 2,
        height: 2,
        bytes: std::borrow::Cow::Owned(pixels),
    };

    let err = save_clipboard_image_to_temp(&img).unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("mismatch"),
        "error should mention mismatch: {msg}"
    );
}

// =========================================================================
// prune_clipboard_temp_files
// =========================================================================

#[test]
fn test_prune_clipboard_temp_files_removes_old_files() {
    use codemason_app_core::clipboard::prune_clipboard_temp_files_in;
    use std::io::Write;
    use std::time::{Duration, SystemTime};

    let dir = crate::test_temp_dir().unwrap().keep();
    let path = dir.join("codemason_paste_prune_old.png");
    {
        let mut f = std::fs::File::create(&path).unwrap();
        f.write_all(b"fake").unwrap();
    }

    // Set modification time far in the past so the file is considered orphaned.
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1);
    filetime::set_file_mtime(&path, filetime::FileTime::from_system_time(old)).unwrap();

    let removed = prune_clipboard_temp_files_in(&dir, Duration::from_mins(1)).unwrap();
    assert!(!path.exists(), "orphaned file should be removed");
    assert_eq!(removed, 1, "pruner should report one removed file");
}

#[test]
fn test_prune_clipboard_temp_files_keeps_recent_files() {
    use codemason_app_core::clipboard::prune_clipboard_temp_files_in;
    use std::io::Write;
    use std::time::Duration;

    let dir = crate::test_temp_dir().unwrap().keep();
    let path = dir.join("codemason_paste_keep_recent.png");
    {
        let mut f = std::fs::File::create(&path).unwrap();
        f.write_all(b"fake").unwrap();
    }

    let removed = prune_clipboard_temp_files_in(&dir, Duration::from_hours(1)).unwrap();
    assert!(path.exists(), "recent file should be kept");
    assert_eq!(removed, 0, "pruner should not remove recent files");

    let _ = std::fs::remove_file(&path);
}

// =========================================================================
// is_image_path
// =========================================================================

#[test]
fn test_is_image_path_recognized_extensions() {
    use codemason_app_core::app::is_image_path;
    use std::path::Path;

    for ext in &["png", "jpg", "jpeg", "gif", "webp", "bmp", "tiff", "tif"] {
        let name = format!("image.{ext}");
        let p = Path::new(&name);
        assert!(is_image_path(p), "{ext} should be recognized");
    }
}

#[test]
fn test_is_image_path_case_insensitive() {
    use codemason_app_core::app::is_image_path;
    use std::path::Path;

    assert!(is_image_path(Path::new("photo.PNG")));
    assert!(is_image_path(Path::new("photo.Jpg")));
}

#[test]
fn test_is_image_path_rejects_non_image() {
    use codemason_app_core::app::is_image_path;
    use std::path::Path;

    assert!(!is_image_path(Path::new("readme.md")));
    assert!(!is_image_path(Path::new("script.rs")));
    assert!(!is_image_path(Path::new("noext")));
}

// =========================================================================
// image_mime_type
// =========================================================================

#[test]
fn test_image_mime_type_matches_the_file_it_names() {
    use codemason_app_core::app::image_mime_type;
    use std::path::Path;

    // Every format `is_image_path` accepts has its own type: the provider is
    // told this, and a wrong answer makes it decode the payload as another
    // format and reject the image.
    for (name, expected) in [
        ("shot.png", "image/png"),
        ("shot.jpg", "image/jpeg"),
        ("shot.jpeg", "image/jpeg"),
        ("shot.gif", "image/gif"),
        ("shot.webp", "image/webp"),
        ("shot.bmp", "image/bmp"),
        ("shot.tiff", "image/tiff"),
        ("shot.tif", "image/tiff"),
        ("shot.svg", "image/svg+xml"),
    ] {
        assert_eq!(
            image_mime_type(Path::new(name)),
            expected,
            "{name} must be labelled {expected}"
        );
    }
}

#[test]
fn test_image_mime_type_is_case_insensitive() {
    use codemason_app_core::app::image_mime_type;
    use std::path::Path;

    assert_eq!(image_mime_type(Path::new("PHOTO.PNG")), "image/png");
    assert_eq!(image_mime_type(Path::new("photo.JpEg")), "image/jpeg");
    assert_eq!(image_mime_type(Path::new("photo.WEBP")), "image/webp");
}

#[test]
fn test_image_mime_type_of_an_extensionless_paste_is_png() {
    use codemason_app_core::app::image_mime_type;
    use std::path::Path;

    // A pasted clipboard image and a rasterised SVG are both written as PNG,
    // and neither is required to carry an extension.
    assert_eq!(
        image_mime_type(Path::new("codemason_paste_abc")),
        "image/png"
    );
}

#[test]
fn test_image_mime_type_never_labels_a_webp_as_jpeg() {
    use codemason_app_core::app::image_mime_type;
    use std::path::Path;

    // The regression this guards: everything that was not PNG or GIF used to
    // be labelled `image/jpeg`, so a WebP, BMP or TIFF attachment was decoded
    // as JPEG by the provider and refused.
    for name in ["a.webp", "a.bmp", "a.tiff", "a.tif"] {
        assert_ne!(
            image_mime_type(Path::new(name)),
            "image/jpeg",
            "{name} must not be labelled JPEG"
        );
    }
}

// =========================================================================
// prune ... keeping referenced attachments
// =========================================================================

#[test]
fn test_prune_keeps_a_pasted_image_a_message_still_refers_to() {
    use codemason_app_core::clipboard::prune_clipboard_temp_files_in_keeping;
    use std::io::Write;
    use std::time::{Duration, SystemTime};

    let dir = crate::test_temp_dir().unwrap().keep();
    let kept = dir.join("codemason_paste_kept.png");
    let orphan = dir.join("codemason_paste_orphan.png");
    for path in [&kept, &orphan] {
        let mut f = std::fs::File::create(path).unwrap();
        f.write_all(b"fake").unwrap();
    }
    // Both are old enough to be swept.
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1);
    for path in [&kept, &orphan] {
        filetime::set_file_mtime(path, filetime::FileTime::from_system_time(old)).unwrap();
    }

    let keep = vec![kept.clone()];
    let removed =
        prune_clipboard_temp_files_in_keeping(&dir, Duration::from_mins(1), &keep).unwrap();

    assert_eq!(removed, 1, "only the unreferenced paste is removed");
    assert!(
        kept.exists(),
        "an attachment a stored message names is kept, however old"
    );
    assert!(!orphan.exists(), "an unreferenced old paste is removed");
}

#[test]
fn test_prune_leaves_pasted_images_alone_when_the_reference_scan_fails() {
    use codemason_app_core::clipboard::prune_unreferenced_clipboard_temp_files;
    use std::io::Write;
    use std::time::{Duration, SystemTime};

    // A row whose `parts` JSON cannot be parsed makes the scan fail. The
    // pruner cannot then tell a referenced paste from an orphan, and the one
    // message it could not read is exactly the one whose image is lost for
    // good if its file goes - so nothing is swept this run.
    let storage = codemason_agent::storage::Storage::open_in_memory().expect("storage");
    storage
        .create_session("sess-1", "/tmp/project")
        .expect("session");
    {
        let conn = storage.conn_lock_for_test().expect("conn");
        conn.execute(
            "INSERT INTO messages (id, session_id, role, parts, created_at, updated_at) \
             VALUES ('m-bad', 'sess-1', 'user', 'not json', '2024-01-01T00:00:00Z', \
             '2024-01-01T00:00:00Z')",
            [],
        )
        .expect("insert malformed row");
    }
    assert!(
        storage.referenced_attachment_paths().is_err(),
        "the malformed row must make the scan fail"
    );

    // The pruner sweeps the pasted-image directory, so an old paste there is
    // what it would delete; the override points at this test's own scratch
    // directory so no other test's files are in range.
    let dir = crate::test_temp_dir().unwrap().keep();
    codemason_app_core::clipboard::set_paste_dir_override(Some(dir.clone()));
    let paste = dir.join(format!(
        "codemason_paste_scanfail_{}.png",
        std::process::id()
    ));
    let mut f = std::fs::File::create(&paste).expect("create paste");
    f.write_all(b"fake png").expect("write");
    drop(f);
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1);
    filetime::set_file_mtime(&paste, filetime::FileTime::from_system_time(old)).expect("set mtime");

    let removed =
        prune_unreferenced_clipboard_temp_files(&storage, Duration::from_mins(1)).expect("sweep");
    assert_eq!(removed, 0, "a failed scan removes nothing");
    assert!(
        paste.exists(),
        "the old paste survives the failed scan; deleting it would lose an image"
    );
    let _ = std::fs::remove_file(&paste);
    codemason_app_core::clipboard::set_paste_dir_override(None);
}
