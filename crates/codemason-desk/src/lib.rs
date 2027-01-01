//! The part of `cdmn-desk` that needs no desktop, so that tests can reach it.
//!
//! `cdmn-desk` asks the desktop which window it may capture (the person answers
//! in a dialog of the desktop) and gives one picture of it for each request. It is
//! a program of its own because the capture links the PipeWire library: without
//! that library on a computer, `cdmn` would not start.
//!
//! - [`picture`]: from a frame of the desktop to a PNG of the window.
//!
//! The lines on its standard input and output are `codemason_types::desk`. The app
//! must not depend on this crate, or building `cdmn` would need PipeWire too.
//!
//! Dependencies: `image` for the PNG.

#![deny(unsafe_code)]

pub mod input;
pub mod picture;
