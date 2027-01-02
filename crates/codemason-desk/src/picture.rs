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

/// The picture of a window, and where the window begins in the frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowPicture {
    /// The PNG, which has only the window.
    pub png: Vec<u8>,
    /// What to add to a point of the picture for the same point of the frame, across
    /// and down. The desktop wants the points of a click in the frame.
    pub origin: (u32, u32),
    /// The window's size: the points of the picture that exist, which a point of a
    /// click has to be one of.
    pub size: (u32, u32),
}

/// The picture of the window in `frame`. [`window_picture`] also says where it begins.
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
/// As [`window_picture`].
pub fn window_png(frame: &Frame) -> Result<Option<Vec<u8>>> {
    Ok(window_picture(frame)?.map(|it| it.png))
}

/// The picture of the window in `frame`, with its place.
///
/// # Arguments
///
/// * `frame` - what the desktop gave.
///
/// # Returns
///
/// The picture, or `None` when the frame has nothing in it.
///
/// # Errors
///
/// The frame has fewer bytes than its size says, or the PNG cannot be written.
pub fn window_picture(frame: &Frame) -> Result<Option<WindowPicture>> {
    let picture = pixels(frame)?;
    let Some((left, top, width, height)) = window_in(&picture) else {
        return Ok(None);
    };
    let window = image::imageops::crop_imm(&picture, left, top, width, height).to_image();
    let mut png = Cursor::new(Vec::new());
    window
        .write_to(&mut png, ImageFormat::Png)
        .context("the picture cannot be written as a PNG")?;
    Ok(Some(WindowPicture {
        png: png.into_inner(),
        origin: (left, top),
        size: (width, height),
    }))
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
