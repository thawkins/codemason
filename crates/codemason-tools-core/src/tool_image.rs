//! The store for the pictures of tool results.
//!
//! A tool hands the bytes of a picture to [`store_image`] and puts the returned
//! [`ToolImage`] under `images` in the metadata of its result. The conversation
//! keeps that entry, not the bytes. [`images_of`] reads the entries back and drops
//! each that names a file outside the store: metadata can also come from a hook or
//! a plugin, and could otherwise have any file of the user sent to the provider.
//!
//! The limits fit every provider: five pictures of `MAX_FILE_BYTES` stay under
//! the 20 MB that Gemini takes in one request, and a GIF, which Gemini does not
//! list, is stored as a PNG of its first frame.
//!
//! Dependencies: `image` (decode, shrink, encode), `sha2` and `hex` (file names),
//! `codemason-config` (the data folder).

use std::collections::HashSet;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, ensure};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Rgb, RgbImage};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// How many pictures one result can have.
pub const MAX_IMAGES_PER_RESULT: usize = 5;

/// The largest picture that is looked at, in bytes.
pub const MAX_INPUT_BYTES: usize = 20 * 1024 * 1024;

/// The largest picture that is looked at, in pixels.
const MAX_INPUT_PIXELS: u64 = 64_000_000;

/// The longest side of a stored picture, in pixels.
const MAX_SIDE: u32 = 2000;

/// The size of a stored picture, at most.
const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;

/// The quality of a picture that had to become a JPEG.
const JPEG_QUALITY: u8 = 85;

/// A picture in the store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolImage {
    /// The file, directly inside [`store_root`].
    pub path: PathBuf,
    /// The type of the file, e.g. `image/png`.
    pub mime_type: String,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// The type that `bytes` begin like, if it is one that the store takes.
///
/// # Arguments
///
/// * `bytes` - the start of a file; 16 bytes are enough.
#[must_use]
pub fn image_format(bytes: &[u8]) -> Option<ImageFormat> {
    image::guess_format(bytes).ok().filter(|format| {
        matches!(
            format,
            ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP
        )
    })
}

/// The folder of the store, or `None` when the user has no such folder.
///
/// It is beside the database, whose messages name the pictures to keep: with a
/// second profile, [`prune`] must not find the pictures of the first.
#[must_use]
pub fn store_root() -> Option<PathBuf> {
    codemason_config::user_dirs::global_state_dir().map(|dir| dir.join("tool_images"))
}

/// Checks a picture, makes it smaller if it has to be, and stores it.
///
/// Blocking: call it from `spawn_blocking`.
///
/// # Errors
///
/// Returns an error when `bytes` are no whole picture of a type that the store
/// takes, when it is over a limit, or when it cannot be written.
pub fn store_image(bytes: &[u8]) -> Result<ToolImage> {
    ensure!(
        bytes.len() <= MAX_INPUT_BYTES,
        "the picture is too large: {} bytes",
        bytes.len()
    );
    let format = image_format(bytes).context("not a PNG, JPEG, GIF or WebP picture")?;
    let mut decoder = ImageReader::with_format(Cursor::new(bytes), format)
        .into_decoder()
        .context("the picture cannot be read")?;
    let (width, height) = decoder.dimensions();
    ensure!(
        u64::from(width) * u64::from(height) <= MAX_INPUT_PIXELS,
        "the picture is too large: {width}x{height} pixels"
    );
    let orientation = decoder
        .orientation()
        .context("the picture cannot be read")?;
    // Decoded even if it is kept as it is: a cut file would fail at the provider,
    // and with it each later request of the conversation.
    let mut picture = DynamicImage::from_decoder(decoder).context("the picture cannot be read")?;

    let fits = bytes.len() <= MAX_FILE_BYTES && width.max(height) <= MAX_SIDE;
    if fits && format != ImageFormat::Gif {
        return save(bytes, format, width, height);
    }
    picture.apply_orientation(orientation);
    if picture.width().max(picture.height()) > MAX_SIDE {
        picture = picture.resize(MAX_SIDE, MAX_SIDE, FilterType::Triangle);
    }
    let mut png = Cursor::new(Vec::new());
    picture.write_to(&mut png, ImageFormat::Png)?;
    if png.get_ref().len() <= MAX_FILE_BYTES {
        let (width, height) = (picture.width(), picture.height());
        return save(png.get_ref(), ImageFormat::Png, width, height);
    }
    let mut picture = on_white(&picture);
    loop {
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, JPEG_QUALITY).encode_image(&picture)?;
        let (width, height) = picture.dimensions();
        if jpeg.len() <= MAX_FILE_BYTES {
            return save(&jpeg, ImageFormat::Jpeg, width, height);
        }
        let smaller = |side: u32| (side / 4 * 3).max(1);
        picture = image::imageops::resize(
            &picture,
            smaller(width),
            smaller(height),
            FilterType::Triangle,
        );
    }
}

/// `picture` without transparency, which a JPEG cannot hold.
fn on_white(picture: &DynamicImage) -> RgbImage {
    let picture = picture.to_rgba8();
    RgbImage::from_fn(picture.width(), picture.height(), |x, y| {
        let [r, g, b, alpha] = picture.get_pixel(x, y).0;
        Rgb([r, g, b].map(|part| {
            let (part, alpha) = (u32::from(part), u32::from(alpha));
            u8::try_from((part * alpha + 255 * (255 - alpha)) / 255).unwrap_or(u8::MAX)
        }))
    })
}

/// Writes a checked picture into the store, named by its content.
fn save(bytes: &[u8], format: ImageFormat, width: u32, height: u32) -> Result<ToolImage> {
    let root = store_root().context("there is no folder for the picture")?;
    let extension = format.extensions_str().first().copied().unwrap_or("img");
    let name = format!("{}.{extension}", hex::encode(Sha256::digest(bytes)));
    let path = root.join(name);
    make_folder(&root).with_context(|| format!("cannot make {}", root.display()))?;
    // Written again if it is there: that also makes it young for `prune`.
    write_whole(&root, &path, bytes).with_context(|| format!("cannot write {}", path.display()))?;
    Ok(ToolImage {
        path,
        mime_type: format.to_mime_type().to_string(),
        width,
        height,
    })
}

/// Makes the folder of the store, for the user alone.
fn make_folder(root: &Path) -> std::io::Result<()> {
    let mut folder = std::fs::DirBuilder::new();
    folder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
    folder.create(root)
}

/// Writes `path` in one step, so that nobody reads half of it.
fn write_whole(root: &Path, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let number = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let part = root.join(format!("{}-{number}.part", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options
        .open(&part)
        .and_then(|mut file| std::io::Write::write_all(&mut file, bytes))
        .and_then(|()| std::fs::rename(&part, path));
    if written.is_err()
        && let Err(error) = std::fs::remove_file(&part)
    {
        tracing::debug!(path = %part.display(), %error, "a part of a picture stays");
    }
    written
}

/// The pictures that the metadata of a result names, without any that is not a
/// file of the store. One whose file is gone is still returned.
///
/// # Arguments
///
/// * `metadata` - the metadata of a tool's result, or its recorded output.
#[must_use]
pub fn images_of(metadata: Option<&Value>) -> Vec<ToolImage> {
    let entries = metadata
        .and_then(|metadata| metadata.get("images"))
        .and_then(Value::as_array);
    // Asked for each result of a conversation, of which few have pictures.
    let Some(entries) = entries else {
        return Vec::new();
    };
    let Some(root) = store_root() else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|entry| ToolImage::deserialize(entry).ok())
        .filter(|image| {
            let inside = image.path.parent() == Some(root.as_path())
                && image.path.file_name().is_some()
                && !std::fs::symlink_metadata(&image.path).is_ok_and(|file| !file.is_file())
                && ["image/png", "image/jpeg", "image/webp"].contains(&image.mime_type.as_str());
            if !inside {
                tracing::warn!("a tool result names a picture that is not in the store");
            }
            inside
        })
        .take(MAX_IMAGES_PER_RESULT)
        .collect()
}

/// What a text says in place of a picture, e.g. `image/png, 800x600`.
#[must_use]
pub fn note(image: &ToolImage) -> String {
    format!("{}, {}x{}", image.mime_type, image.width, image.height)
}

/// Removes the files of the store that are not in `keep` and at least `min_age` old.
///
/// The age protects a picture whose message is not saved yet.
///
/// # Returns
///
/// How many files were removed.
///
/// # Errors
///
/// Returns an error when the folder cannot be read; a missing one is no error.
pub fn prune<S: std::hash::BuildHasher>(
    keep: &HashSet<PathBuf, S>,
    min_age: Duration,
) -> std::io::Result<usize> {
    let Some(root) = store_root() else {
        return Ok(0);
    };
    let entries = match std::fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    let now = SystemTime::now();
    let mut removed = 0;
    for path in entries.flatten().map(|entry| entry.path()) {
        let modified = std::fs::symlink_metadata(&path).and_then(|file| file.modified());
        let old =
            modified.is_ok_and(|then| now.duration_since(then).is_ok_and(|age| age >= min_age));
        if keep.contains(&path) || !old {
            continue;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => removed += 1,
            Err(error) => tracing::warn!(path = %path.display(), %error, "a picture stays"),
        }
    }
    Ok(removed)
}
