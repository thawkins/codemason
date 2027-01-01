//! From a frame of the desktop to a PNG of the window in it.
//!
//! GNOME gives a frame of the size of the screen with the window near its top
//! left corner and nothing around it. The window is found by its opacity: a black
//! window has the same colours as the empty part, and a shadow is not opaque.
//!
//! Dependencies: `image` (PNG), `anyhow`.

use std::io::Cursor;

use anyhow::{Context, Result, ensure};
use image::{ImageFormat, RgbaImage};

/// The least opacity of a pixel that belongs to the window. A shadow stays below.
const WINDOW_ALPHA: u8 = 128;

/// The order of the four bytes of a pixel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// Blue first, with opacity.
    Bgra,
    /// Red first, with opacity.
    Rgba,
    /// Blue first; the fourth byte means nothing.
    Bgrx,
    /// Red first; the fourth byte means nothing.
    Rgbx,
}

/// One frame as the desktop gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Bytes from one row to the next.
    pub stride: usize,
    /// The order of the bytes of a pixel.
    pub order: Order,
    /// The rows, from the top.
    pub bytes: Vec<u8>,
}

/// The picture of the window in `frame`.
///
/// # Arguments
///
/// * `frame` - what the desktop gave.
///
/// # Returns
///
/// A PNG, or `None` when the frame has nothing in it.
///
/// # Errors
///
/// The frame has fewer bytes than its size says, or the PNG cannot be written.
pub fn window_png(frame: &Frame) -> Result<Option<Vec<u8>>> {
    let picture = pixels(frame)?;
    let Some((left, top, width, height)) = window_in(&picture) else {
        return Ok(None);
    };
    let window = image::imageops::crop_imm(&picture, left, top, width, height).to_image();
    let mut png = Cursor::new(Vec::new());
    window
        .write_to(&mut png, ImageFormat::Png)
        .context("the picture cannot be written as a PNG")?;
    Ok(Some(png.into_inner()))
}

/// Where the window is in `frame`: left, top, width and height, in the frame's
/// pixels.
///
/// The frame is the size of the screen on some desktops (see the module docs),
/// so this rectangle - not the frame's own size - is what a point of the window
/// is checked against, and what such a point is moved by.
///
/// # Arguments
///
/// * `frame` - what the desktop gave.
///
/// # Returns
///
/// The window's place, or `None` when the frame has nothing in it.
///
/// # Errors
///
/// The frame has fewer bytes than its size says.
pub fn window_rect(frame: &Frame) -> Result<Option<(u32, u32, u32, u32)>> {
    let picture = pixels(frame)?;
    Ok(window_in(&picture))
}

/// The frame with red first and no space between its rows.
fn pixels(frame: &Frame) -> Result<RgbaImage> {
    let row = (frame.width as usize)
        .checked_mul(4)
        .context("the frame is too wide")?;
    let needed = frame.stride.checked_mul(frame.height as usize);
    ensure!(
        row > 0 && frame.stride >= row && needed.is_some_and(|it| frame.bytes.len() >= it),
        "the desktop gave an incomplete picture"
    );
    let mut bytes = Vec::with_capacity(row * frame.height as usize);
    for line in frame.bytes.chunks_exact(frame.stride) {
        bytes.extend_from_slice(&line[..row]);
    }
    bytes.truncate(row * frame.height as usize);
    for pixel in bytes.as_chunks_mut::<4>().0 {
        if matches!(frame.order, Order::Bgra | Order::Bgrx) {
            pixel.swap(0, 2);
        }
        if matches!(frame.order, Order::Bgrx | Order::Rgbx) {
            pixel[3] = u8::MAX;
        }
    }
    RgbaImage::from_raw(frame.width, frame.height, bytes)
        .context("the desktop gave an incomplete picture")
}

/// Left, top, width and height of the smallest area with every pixel of the window.
fn window_in(picture: &RgbaImage) -> Option<(u32, u32, u32, u32)> {
    let mut area: Option<(u32, u32, u32, u32)> = None;
    for (x, y, pixel) in picture.enumerate_pixels() {
        if pixel.0[3] >= WINDOW_ALPHA {
            let (left, top, right, bottom) = area.unwrap_or((x, y, x, y));
            area = Some((left.min(x), top.min(y), right.max(x), bottom.max(y)));
        }
    }
    area.map(|(left, top, right, bottom)| (left, top, right - left + 1, bottom - top + 1))
}
