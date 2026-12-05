//! Scratch directories for tests, under the workspace's git-ignored
//! `target/temp/` instead of the system temp directory (`/tmp`).
//!
//! Keeping test scratch space inside `target/` means a test run never writes
//! outside the workspace, and `cargo clean` removes anything a killed test
//! leaves behind. See AGENTS.md ("Temporary Files" and "Test Layout").
//!
//! Dependencies: `tempfile` (dev-dependency).

#![allow(dead_code)]

use std::path::PathBuf;

/// Return the workspace `target/temp/` directory, creating it if needed.
///
/// The path is resolved from `CARGO_MANIFEST_DIR`, so it is correct whatever
/// the test's working directory is.
///
/// # Panics
///
/// Panics if the directory cannot be created; a test cannot run without it.
pub fn test_temp_root() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/temp");
    std::fs::create_dir_all(&root).expect("create target/temp");
    root
}

/// Create a fresh, uniquely named directory under `target/temp/`.
///
/// A drop-in replacement for `tempfile::TempDir::new()` and
/// `tempfile::tempdir()`: the directory is deleted when the returned
/// `TempDir` is dropped.
///
/// # Errors
///
/// Returns the I/O error if `target/temp/` or the new directory cannot be
/// created.
pub fn test_temp_dir() -> std::io::Result<tempfile::TempDir> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/temp");
    std::fs::create_dir_all(&root)?;
    tempfile::TempDir::new_in(root)
}
