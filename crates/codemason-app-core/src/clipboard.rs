//! Shared clipboard helpers for the TUI and GUI.
//!
//! Provides thin wrappers around [`arboard`] for reading/writing text and for
//! saving raw RGBA clipboard image data to a PNG temp file.  All TUI clipboard
//! operations should route through these helpers so behaviour (e.g. the Linux
//! `wait()` threading workaround) lives in a single place.
//!
//! A frontend that owns the system clipboard itself (the GUI writes through
//! its toolkit) calls [`route_copies_to_frontend`] on its UI thread: text
//! writes made there are then kept for it ([`take_frontend_copies`]) instead
//! of going to `arboard`, and reads made there do not touch `arboard` either:
//! they return `None` and leave a paste request for the frontend
//! ([`take_frontend_paste_request`]). On Wayland the window serves its own
//! clipboard selection from that thread, so an `arboard` read there (through
//! XWayland) waits on the thread it blocks and freezes the window.
//!
//! # Clipboard image lifecycle
//!
//! Pasted images are persisted under `<cwd>/target/temp/` as `codemason_paste_*.png`
//! so they stay inside the project tree and are already covered by `.gitignore`.
//! On Unix the files are created with mode `0o600`.  On TUI startup any orphaned
//! `codemason_paste_*.png` files in that directory that are older than
//! [`CLIPBOARD_TEMP_MAX_AGE`] are removed.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
/// Raw RGBA clipboard pixels, as the image paths in this module take them.
pub use arboard::ImageData;
use image::{ExtendedColorType, ImageEncoder};

/// Maximum raw pixel buffer size we accept from the clipboard (50 MB).
const MAX_CLIPBOARD_IMAGE_BYTES: usize = 50 * 1024 * 1024;

/// Maximum dimension (width or height) we accept from the clipboard.
const MAX_CLIPBOARD_IMAGE_DIM: u32 = 16_384;

/// Orphaned clipboard temp files older than this are pruned on TUI startup.
pub const CLIPBOARD_TEMP_MAX_AGE: Duration = Duration::from_hours(24);

/// Read raw image data from the system clipboard.
///
/// Returns `None` if the clipboard is unavailable or does not contain an image.
/// During tests the result may be overridden via
/// `set_clipboard_image_test_override`, so a test never observes whatever
/// image the developer happens to have on their desktop clipboard.
pub fn get_clipboard_image() -> Option<arboard::ImageData<'static>> {
    // `Some(None)` means the override is installed and the clipboard has no
    // image; `None` means no override, so the real clipboard is consulted.
    if let Some(overridden) = CLIPBOARD_IMAGE_OVERRIDE.with(|o| o.borrow().clone()) {
        return overridden.map(|(width, height, bytes)| arboard::ImageData {
            width: width as usize,
            height: height as usize,
            bytes: std::borrow::Cow::Owned(bytes),
        });
    }
    if request_frontend_paste() {
        return None;
    }
    arboard::Clipboard::new()
        .ok()
        .and_then(|mut cb| cb.get_image().ok())
        .map(|img| {
            // Convert borrowed bytes to an owned `Cow` so the returned value
            // owns its data and is not tied to the clipboard object's lifetime.
            arboard::ImageData {
                width: img.width,
                height: img.height,
                bytes: std::borrow::Cow::Owned(img.bytes.into_owned()),
            }
        })
}

use std::cell::{Cell, RefCell};

thread_local! {
    /// Thread-local test override for the system clipboard image.
    ///
    /// `Some(None)` pins the clipboard as holding no image; `Some(Some(..))`
    /// supplies one. Both keep a test off the developer's real clipboard, whose
    /// contents are not reproducible - a headless CI box has none, a desktop
    /// often does, so a test asserting "no image" passed on CI and failed on a
    /// workstation that had just taken a screenshot.
    static CLIPBOARD_IMAGE_OVERRIDE: RefCell<Option<Option<(u32, u32, Vec<u8>)>>> =
        const { RefCell::new(None) };
    /// Thread-local test override for the system clipboard text.
    ///
    /// When set, [`get_clipboard_text`] returns this value on the same thread instead
    /// of touching the real clipboard. This lets headless CI tests exercise paste
    /// paths without a display server, and avoids cross-thread contamination when
    /// tests run in parallel.
    static CLIPBOARD_TEXT_OVERRIDE: RefCell<Option<String>> = const { RefCell::new(None) };
    /// Text writes kept for a frontend that owns the clipboard (see
    /// [`route_copies_to_frontend`]); `None` while writes go to `arboard`.
    static FRONTEND_COPIES: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
    /// Whether a clipboard read on this thread asked the frontend to paste
    /// (see [`take_frontend_paste_request`]).
    static FRONTEND_PASTE: Cell<bool> = const { Cell::new(false) };
    /// Test override for the directory pasted images are saved in (see
    /// [`set_paste_dir_override`]).
    static PASTE_DIR_OVERRIDE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

/// Save this thread's pasted clipboard images in `dir` instead of the
/// project `target/temp/` (tests point it at the workspace scratch tree);
/// `None` restores the default.
///
/// # Arguments
///
/// * `dir` - the directory, which must exist.
#[doc(hidden)]
pub fn set_paste_dir_override(dir: Option<PathBuf>) {
    PASTE_DIR_OVERRIDE.with(|d| *d.borrow_mut() = dir);
}

/// Keep this thread's clipboard text writes for the frontend instead of
/// writing them with `arboard`, or (with `false`) write them again.
///
/// The GUI turns this on for its UI thread, which runs every `App` action,
/// and forwards what [`take_frontend_copies`] returns to its toolkit's
/// clipboard, so copies work wherever the toolkit's clipboard does
/// (including Wayland, where a background `arboard` writer cannot own the
/// selection for the window).
///
/// # Arguments
///
/// * `on` - whether [`set_clipboard_text`] keeps the text for the frontend.
pub fn route_copies_to_frontend(on: bool) {
    FRONTEND_COPIES.with(|c| {
        let mut copies = c.borrow_mut();
        match (on, copies.is_some()) {
            (true, false) => *copies = Some(Vec::new()),
            (false, _) => {
                *copies = None;
                FRONTEND_PASTE.with(|p| p.set(false));
            }
            (true, true) => {}
        }
    });
}

/// The text writes kept for the frontend since the last call, oldest
/// first (empty unless [`route_copies_to_frontend`] is on for this thread).
///
/// # Returns
///
/// The copied texts, in the order they were written.
pub fn take_frontend_copies() -> Vec<String> {
    FRONTEND_COPIES.with(|c| {
        c.borrow_mut()
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    })
}

/// Read plain text from the system clipboard.
///
/// Returns `None` if the clipboard is unavailable or does not contain text.
/// During tests the result may be overridden via [`set_clipboard_text_test_override`].
/// While [`route_copies_to_frontend`] is on for the calling thread it returns
/// `None` and leaves a paste request for the frontend instead.
pub fn get_clipboard_text() -> Option<String> {
    let override_text = CLIPBOARD_TEXT_OVERRIDE.with(|o| o.borrow().clone());
    if let Some(text) = override_text {
        return Some(text);
    }
    if request_frontend_paste() {
        return None;
    }
    arboard::Clipboard::new()
        .ok()
        .and_then(|mut cb| cb.get_text().ok())
}

/// Whether the frontend owns this thread's clipboard
/// ([`route_copies_to_frontend`]): reads here must not use `arboard`, and
/// what the clipboard holds is unknown until the frontend pastes it.
///
/// # Returns
///
/// `true` while copies on this thread are routed to the frontend.
pub fn frontend_owns_clipboard() -> bool {
    FRONTEND_COPIES.with(|c| c.borrow().is_some())
}

/// Whether the clipboard may hold text to paste, for enabling a Paste
/// item. A test override answers first; a frontend-owned clipboard is not
/// read (that would request a paste) and counts as may-hold; otherwise the
/// clipboard is read.
///
/// # Returns
///
/// `false` only when the clipboard is known to hold no text.
pub fn clipboard_may_hold_text() -> bool {
    if let Some(text) = CLIPBOARD_TEXT_OVERRIDE.with(|o| o.borrow().clone()) {
        return !text.is_empty();
    }
    frontend_owns_clipboard() || get_clipboard_text().is_some_and(|s| !s.is_empty())
}

/// Leave a paste request for the frontend when it owns this thread's
/// clipboard ([`route_copies_to_frontend`]).
///
/// # Returns
///
/// `true` when the request was left, so the caller must not read `arboard`.
pub fn request_frontend_paste() -> bool {
    let routed = frontend_owns_clipboard();
    if routed {
        FRONTEND_PASTE.with(|p| p.set(true));
    }
    routed
}

/// Whether a clipboard read on this thread asked the frontend to paste since
/// the last call. The frontend answers by pasting through its own clipboard
/// (the GUI sends egui's `RequestPaste`), which delivers the text as a paste
/// event.
///
/// # Returns
///
/// `true` once per request; `false` when none is pending.
pub fn take_frontend_paste_request() -> bool {
    FRONTEND_PASTE.with(Cell::take)
}

/// Set (or clear) the thread-local test override for the system clipboard.
///
/// Use `Some(...)` to have [`get_clipboard_text`] return that value, or `None`
/// to remove the override. Prefer [`ClipboardTestOverrideGuard`] for automatic
/// cleanup.
#[doc(hidden)]
pub fn set_clipboard_text_test_override(text: Option<String>) {
    CLIPBOARD_TEXT_OVERRIDE.with(|o| *o.borrow_mut() = text);
}

/// Guard that installs a thread-local clipboard override and clears it when
/// dropped.
///
/// Use this in tests so the override is removed even if the test panics.
#[doc(hidden)]
pub struct ClipboardTestOverrideGuard;

impl ClipboardTestOverrideGuard {
    /// Install `text` as the clipboard text override for the current thread, and
    /// pin the clipboard as holding **no** image.
    ///
    /// Pinning the image is what makes the guard hermetic: a clipboard holding
    /// only text still answered the image query from the developer's real
    /// desktop, so a test asserting "no image data found" failed on a machine
    /// whose clipboard happened to hold a picture. Use
    /// [`with_image`](Self::with_image) to supply one instead.
    pub fn new(text: impl Into<String>) -> Self {
        set_clipboard_text_test_override(Some(text.into()));
        CLIPBOARD_IMAGE_OVERRIDE.with(|o| *o.borrow_mut() = Some(None));
        Self
    }

    /// Install `text` and a `width` x `height` opaque RGBA image as the thread's
    /// clipboard contents, leaving the real clipboard untouched.
    pub fn with_image(text: impl Into<String>, width: u32, height: u32) -> Self {
        set_clipboard_text_test_override(Some(text.into()));
        let bytes = vec![0x80u8; (width as usize) * (height as usize) * 4];
        CLIPBOARD_IMAGE_OVERRIDE.with(|o| *o.borrow_mut() = Some(Some((width, height, bytes))));
        Self
    }
}

impl Drop for ClipboardTestOverrideGuard {
    fn drop(&mut self) {
        set_clipboard_text_test_override(None);
        CLIPBOARD_IMAGE_OVERRIDE.with(|o| *o.borrow_mut() = None);
    }
}

/// Synchronous, deterministic version of [`get_clipboard_text`] used by tests.
///
/// Uses a process-wide singleton clipboard so that writes and reads are
/// serialized and the underlying X11 selection stays alive.
#[doc(hidden)]
pub fn get_clipboard_text_sync() -> Option<String> {
    with_sync_clipboard(|cb| Ok(cb.get_text().ok()))
        .ok()
        .flatten()
}

/// Write plain text to the system clipboard without blocking the caller.
///
/// On Linux, arboard's `set().wait()` blocks until another application takes
/// ownership of the clipboard, so the write is performed on a background
/// thread.  Errors are silently ignored because clipboard writes are best-
/// effort UI conveniences. While [`route_copies_to_frontend`] is on for the
/// calling thread, the text is kept for the frontend instead.
pub fn set_clipboard_text(text: &str) {
    let kept = FRONTEND_COPIES.with(|c| {
        c.borrow_mut()
            .as_mut()
            .map(|copies| copies.push(text.to_owned()))
            .is_some()
    });
    if kept {
        return;
    }
    let text = text.to_owned();
    std::thread::spawn(move || {
        let _ = set_clipboard_text_sync(&text); // INTENTIONAL: clipboard write is inherently best-effort
    });
}

/// Synchronous variant of [`set_clipboard_text`] used by tests.
///
/// Uses a process-wide singleton clipboard so that writes and reads are
/// serialized and the underlying X11 selection stays alive.  It is not
/// intended for normal TUI use because, on Linux, the clipboard content may
/// disappear when the process exits.
#[doc(hidden)]
pub fn set_clipboard_text_sync(text: &str) -> anyhow::Result<()> {
    with_sync_clipboard(|cb| {
        #[cfg(target_os = "linux")]
        {
            cb.set().text(text.to_string())?;
        }
        #[cfg(not(target_os = "linux"))]
        {
            cb.set_text(text.to_string())?;
        }
        Ok(())
    })
}

/// Run `f` against the test-only singleton clipboard.
fn with_sync_clipboard<F, R>(f: F) -> anyhow::Result<R>
where
    F: FnOnce(&mut arboard::Clipboard) -> anyhow::Result<R>,
{
    use std::sync::{Mutex, OnceLock};

    static CLIPBOARD: OnceLock<Mutex<Option<arboard::Clipboard>>> = OnceLock::new();

    let lock = CLIPBOARD.get_or_init(|| Mutex::new(None));
    let mut guard = match lock.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };

    if guard.is_none() {
        *guard = Some(arboard::Clipboard::new()?);
    }

    let cb = guard.as_mut().expect("clipboard was just initialised");
    f(cb)
}

/// Return the project `target/temp/` directory, creating it if necessary.
///
/// Falls back to the OS temp directory if the project directory cannot be
/// created (for example, when running outside a writable project tree).
pub fn project_temp_dir() -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let dir = cwd.join("target").join("temp");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        tracing::warn!(path=%dir.display(), error=%e, "failed to create project temp dir; falling back to OS temp");
        return std::env::temp_dir();
    }
    dir
}

/// Delete orphaned `codemason_paste_*.png` files in the project temp directory that
/// are older than `max_age`.
///
/// Returns the number of files removed.  Errors for individual files are logged
/// and do not abort the scan.
pub fn prune_clipboard_temp_files(max_age: Duration) -> std::io::Result<usize> {
    prune_clipboard_temp_files_in(&project_temp_dir(), max_age)
}

/// Delete orphaned `codemason_paste_*.png` files in `dir` that are older than
/// `max_age`.
///
/// This is the testable implementation; [`prune_clipboard_temp_files`] uses the
/// project `target/temp/` directory.
///
/// Every pasted image is kept, however old, while a stored message still refers
/// to it (`Storage::referenced_attachment_paths`): the message carries the
/// file's path and nothing else, so deleting the file under it turns a
/// screenshot the user attached into a picture the model can no longer see when
/// that session is resumed.
pub fn prune_clipboard_temp_files_in(
    dir: &std::path::Path,
    max_age: Duration,
) -> std::io::Result<usize> {
    prune_clipboard_temp_files_in_keeping(dir, max_age, &[])
}

/// [`prune_clipboard_temp_files_in`] with the paths a caller knows are still
/// referenced, so a test (or a frontend holding its own history) can protect
/// them without a database.
///
/// # Arguments
///
/// * `dir` - the directory to sweep.
/// * `max_age` - how old an unreferenced paste must be to be removed.
/// * `keep` - paths never removed, however old.
pub fn prune_clipboard_temp_files_in_keeping(
    dir: &std::path::Path,
    max_age: Duration,
    keep: &[std::path::PathBuf],
) -> std::io::Result<usize> {
    let mut removed = 0usize;
    let now = std::time::SystemTime::now();

    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => {
            tracing::debug!(path=%dir.display(), error=%e, "cannot read clipboard temp dir");
            return Ok(0);
        }
    };

    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with("codemason_paste_")
            || !name_str.to_ascii_lowercase().ends_with(".png")
        {
            continue;
        }
        let path = entry.path();
        if keep.iter().any(|kept| kept == &path) {
            continue;
        }
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(e) => {
                tracing::warn!(path=%entry.path().display(), error=%e, "cannot stat clipboard temp file");
                continue;
            }
        };
        let modified = match meta.modified() {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!(path=%entry.path().display(), error=%e, "cannot read modification time");
                continue;
            }
        };
        let age = now.duration_since(modified).unwrap_or(Duration::ZERO);
        if age < max_age {
            continue;
        }
        if let Err(e) = std::fs::remove_file(entry.path()) {
            tracing::warn!(path=%entry.path().display(), error=%e, "failed to remove orphaned clipboard temp file");
        } else {
            removed += 1;
            tracing::debug!(path=%entry.path().display(), age=?age, "removed orphaned clipboard temp file");
        }
    }

    Ok(removed)
}

/// Delete the old pasted images in the project temp directory that no stored
/// message refers to, keeping every one that a message still needs.
///
/// The startup sweep uses this rather than [`prune_clipboard_temp_files`], so an
/// attachment from an older session survives and can be shown, and resent, when
/// that session is resumed. A storage read that fails sweeps nothing and says
/// so: the pruner cannot tell a referenced paste from an orphan without the
/// list, and one malformed message row would otherwise take every old pasted
/// image with it - a message whose scan failed is exactly the one whose
/// attachment cannot be recovered once the file is gone.
///
/// # Arguments
///
/// * `storage` - the store whose messages name the attachments to keep.
/// * `max_age` - how old an unreferenced paste must be to be removed.
///
/// # Returns
///
/// The number of files removed: zero, with a warning logged, when the reference
/// scan fails.
pub fn prune_unreferenced_clipboard_temp_files(
    storage: &codemason_agent::storage::Storage,
    max_age: Duration,
) -> std::io::Result<usize> {
    let keep = match storage.referenced_attachment_paths() {
        Ok(paths) => paths,
        Err(e) => {
            tracing::warn!(
                error = %e,
                "cannot read stored attachments; leaving pasted images alone this run"
            );
            return Ok(0);
        }
    };
    prune_clipboard_temp_files_in_keeping(&paste_dir(), max_age, &keep)
}

/// Deletes the pictures of tool results that no stored message names and that
/// are at least `min_age` old.
///
/// Nothing is deleted when a message cannot be read: it could name one.
/// Blocking: it reads all messages.
///
/// # Arguments
///
/// * `storage` - the store whose messages name the pictures to keep.
/// * `min_age` - protects a picture whose message is not stored yet.
///
/// # Returns
///
/// The number of files removed.
///
/// # Errors
///
/// Returns an error when the folder of the pictures cannot be read.
pub fn sweep_tool_images(
    storage: &codemason_agent::storage::Storage,
    min_age: Duration,
) -> std::io::Result<usize> {
    match storage.referenced_attachment_paths() {
        Ok(paths) => codemason_tools_core::tool_image::prune(
            &paths.into_iter().collect::<std::collections::HashSet<_>>(),
            min_age,
        ),
        Err(error) => {
            tracing::warn!(%error, "cannot read the stored messages; the pictures of tools stay");
            Ok(0)
        }
    }
}

/// [`sweep_tool_images`] on a thread of its own, for pictures older than a day.
pub(crate) fn sweep_tool_images_in_background(
    storage: &std::sync::Arc<codemason_agent::storage::Storage>,
) {
    let storage = std::sync::Arc::clone(storage);
    let sweep = move || match sweep_tool_images(&storage, TOOL_IMAGE_MIN_AGE) {
        Ok(removed) => tracing::debug!(removed, "swept the pictures of tools"),
        Err(error) => tracing::warn!(%error, "cannot sweep the pictures of tools"),
    };
    let thread = std::thread::Builder::new().name("tool-image-sweep".to_string());
    if let Err(error) = thread.spawn(sweep) {
        tracing::warn!(%error, "cannot start the sweep of the pictures of tools");
    }
}

/// How old a picture of a tool must be before a sweep may delete it. Its message is
/// stored when the step ends, and a step can wait for hours for another tool.
const TOOL_IMAGE_MIN_AGE: Duration = Duration::from_hours(24);

/// The directory pasted images are saved in: the test override when one is set
/// (see [`set_paste_dir_override`]), else the project `target/temp/`.
///
/// # Returns
///
/// The directory, which the caller may not assume exists.
fn paste_dir() -> PathBuf {
    PASTE_DIR_OVERRIDE
        .with(|d| d.borrow().clone())
        .unwrap_or_else(project_temp_dir)
}

/// The longest side, in pixels, an SVG attachment is rasterised to.
pub const SVG_ATTACHMENT_MAX_SIDE: u32 = 2048;

/// Rasterise the SVG file at `svg` to a PNG temp file, for an attachment:
/// providers take raster images only. The image keeps its shape; it is drawn
/// at twice its own size (sharper on a model's screen-sized input) unless
/// that would pass [`SVG_ATTACHMENT_MAX_SIDE`], which caps it.
///
/// The PNG is saved where pasted images are (`target/temp/`) as
/// `codemason_svg_<hash>.png`, named by the SVG's content. The pruning of
/// old pasted images (`codemason_paste_*`) leaves it alone, so a session
/// that attached it can show and resend it later; attaching the same SVG
/// again reuses the file instead of adding another.
///
/// # Errors
///
/// Returns an error when the file cannot be read, is not valid SVG, has no
/// size, or the PNG cannot be written.
pub fn svg_to_png_temp(svg: &std::path::Path) -> Result<PathBuf> {
    use resvg::{tiny_skia, usvg};
    let data = std::fs::read(svg)?;
    let temp_dir = PASTE_DIR_OVERRIDE
        .with(|d| d.borrow().clone())
        .unwrap_or_else(project_temp_dir);
    let target = temp_dir.join(format!("codemason_svg_{:016x}.png", svg_key(&data)));
    if target.is_file() {
        return Ok(target);
    }
    let mut options = usvg::Options {
        resources_dir: svg.parent().map(std::path::Path::to_path_buf),
        ..usvg::Options::default()
    };
    options.fontdb_mut().load_system_fonts();
    let tree = usvg::Tree::from_data(&data, &options)
        .map_err(|e| anyhow::anyhow!("not a valid SVG: {e}"))?;
    let size = tree.size();
    let longest = size.width().max(size.height());
    if longest <= 0.0 {
        anyhow::bail!("the SVG has no size");
    }
    let scale = (SVG_ATTACHMENT_MAX_SIDE as f32 / longest).min(2.0);
    let width = (size.width() * scale).round().max(1.0) as u32;
    let height = (size.height() * scale).round().max(1.0) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| anyhow::anyhow!("cannot draw a {width}x{height} image"))?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    // tiny-skia keeps premultiplied alpha; PNG wants it straight.
    let rgba: Vec<u8> = pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    let image = image::RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| anyhow::anyhow!("rasterised SVG has the wrong size"))?;
    // Written beside the target and renamed into place, so a reader never
    // sees a half-written PNG; the writer is flushed (and the error
    // reported) before that.
    let tmp_file = tempfile::Builder::new()
        .prefix("codemason_svg_")
        .suffix(".tmp")
        .tempfile_in(&temp_dir)
        .map_err(|e| anyhow::anyhow!("failed to create temp file: {e}"))?;
    {
        let mut writer = std::io::BufWriter::new(tmp_file.as_file());
        image
            .write_to(&mut writer, image::ImageFormat::Png)
            .map_err(|e| anyhow::anyhow!("failed to write PNG: {e}"))?;
        std::io::Write::flush(&mut writer)
            .map_err(|e| anyhow::anyhow!("failed to write PNG: {e}"))?;
    }
    tmp_file
        .persist(&target)
        .map_err(|e| anyhow::anyhow!("failed to save PNG: {e}"))?;
    Ok(target)
}

/// The name key of an SVG's PNG: a hash of its bytes and of the
/// rasterisation settings, so a change to either makes a new file.
fn svg_key(data: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    data.hash(&mut hasher);
    SVG_ATTACHMENT_MAX_SIDE.hash(&mut hasher);
    hasher.finish()
}

/// Encode `arboard::ImageData` (raw RGBA pixels) as a PNG saved to a
/// securely-created temp file under `target/temp/`.
///
/// Returns the path of the written file.  The file is persisted (not
/// auto-deleted) so the caller can attach it to a message.
///
/// # Errors
///
/// Returns an error if:
/// - The image exceeds the maximum allowed size or dimensions
/// - The image dimensions don't match the pixel buffer size
/// - The temporary file cannot be created or written
pub fn clipboard_image_to_temp(img_data: &ImageData<'_>) -> Result<PathBuf> {
    let buf_len = img_data.bytes.len();
    if buf_len > MAX_CLIPBOARD_IMAGE_BYTES {
        anyhow::bail!(
            "clipboard image too large ({:.1} MB, limit {:.0} MB)",
            buf_len as f64 / (1024.0 * 1024.0),
            MAX_CLIPBOARD_IMAGE_BYTES as f64 / (1024.0 * 1024.0),
        );
    }

    let width = img_data.width as u32;
    let height = img_data.height as u32;
    if width > MAX_CLIPBOARD_IMAGE_DIM || height > MAX_CLIPBOARD_IMAGE_DIM {
        anyhow::bail!(
            "clipboard image dimensions too large ({width}x{height}, max {MAX_CLIPBOARD_IMAGE_DIM}x{MAX_CLIPBOARD_IMAGE_DIM})"
        );
    }

    // Encode directly from the borrowed pixel buffer to avoid a `to_vec()` copy.
    // We must still validate that the buffer size matches the declared dimensions
    // before handing it to the PNG encoder.
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| anyhow::anyhow!("clipboard image dimensions overflow"))?;
    if buf_len != expected {
        anyhow::bail!("clipboard image dimensions mismatch pixel buffer");
    }

    let temp_dir = PASTE_DIR_OVERRIDE
        .with(|d| d.borrow().clone())
        .unwrap_or_else(project_temp_dir);
    let tmp_file = tempfile::Builder::new()
        .prefix("codemason_paste_")
        .suffix(".png")
        .tempfile_in(&temp_dir)
        .map_err(|e| anyhow::anyhow!("failed to create secure temp file: {e}"))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = tmp_file.as_file().metadata()?;
        let mut perms = meta.permissions();
        perms.set_mode(0o600);
        std::fs::set_permissions(tmp_file.path(), perms)?;
    }

    let mut file = tmp_file.as_file();
    let encoder = image::codecs::png::PngEncoder::new(&mut file);
    encoder
        .write_image(&img_data.bytes, width, height, ExtendedColorType::Rgba8)
        .map_err(|e| anyhow::anyhow!("failed to encode clipboard image: {e}"))?;

    // Prevent auto-deletion - the caller owns the file lifecycle.
    let path = tmp_file
        .into_temp_path()
        .keep()
        .map_err(|_| anyhow::anyhow!("failed to persist temp image file"))?;

    Ok(path)
}
