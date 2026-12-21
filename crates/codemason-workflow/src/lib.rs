//! Workflow file format, parsing and validation for codemason.
//!
//! This crate is pure: no I/O, no async. It owns the types a workflow file
//! deserializes into ([`model`]) and the checks that decide whether a file is
//! runnable ([`validate`]). Dependencies: `serde`, `serde_json`, `thiserror`.

#![deny(unsafe_code)]

pub mod model;
pub mod validate;

pub use model::{Exit, Input, Limits, Link, ParseError, Repeat, Role, Step, Workflow, is_valid_id};
pub use validate::{Issue, Severity, validate};
