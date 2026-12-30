//! What `cdmn-desk` and the codemason app share.
//!
//! `cdmn-desk` asks the desktop which window it may capture (the person answers
//! in a dialog of the desktop) and gives one picture of it for each request. It is
//! a program of its own because the capture links the PipeWire library: without
//! that library on a computer, `cdmn` would not start.
//!
//! - [`protocol`]: the lines on its standard input and output.
//! - [`picture`]: from a frame of the desktop to a PNG of the window.
//!
//! Dependencies: `serde` for the lines, `image` for the PNG.

#![deny(unsafe_code)]

pub mod picture;
pub mod protocol;
