//! The one-at-a-time lock of desktop steps (phase 5, item 5).
//!
//! Only one desktop step may drive the desktop at a time, across every workflow and
//! every CodeMason process. The lock is an exclusive OS lock on a file in a folder the
//! caller chooses: the kernel releases it when the owning process ends, so a crash
//! cannot block desktop steps for good, and no process has to decide whether another
//! one is still alive. The file also holds the owner's process id, which is what a
//! refused caller is told.
//!
//! The lock is deliberately not a "create the file if it is absent" scheme: deciding
//! that an existing file's owner is gone and then unlinking it lets two contenders
//! both remove and both acquire, and the same process would share one temporary file
//! with itself. An OS lock has neither hazard - it is held by an open file description
//! rather than by a path's existence, and it is dropped when the process is.
//!
//! Dependencies: `fs2` for the exclusive file lock, the same primitive
//! `mcp::npx_cache` uses for its repair lock.

use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use fs2::FileExt as _;
use thiserror::Error;

/// The file name of the lock inside the folder it is taken in.
const LOCK_FILE: &str = "desktop.lock";

/// Why the lock cannot be taken.
#[derive(Debug, Error)]
pub enum LockError {
    /// Another live process holds the lock. `0` when the owner cannot be read.
    #[error("a desktop step is already running (process {0})")]
    Busy(u32),
    /// The lock file or its folder cannot be read or written.
    #[error("cannot use the desktop lock in {path}: {source}")]
    Io {
        /// The lock's folder.
        path: PathBuf,
        /// What went wrong.
        #[source]
        source: io::Error,
    },
}

/// A taken desktop lock. The OS lock is released when this value is dropped, which a
/// desktop step does through [`DesktopLock::release`] once its session has stopped.
#[derive(Debug)]
pub struct DesktopLock {
    path: PathBuf,
    /// Holds the OS lock: it lives exactly as long as the lock is taken.
    file: fs::File,
}

impl DesktopLock {
    /// Take the lock in `dir` for the process `owner`.
    ///
    /// # Arguments
    /// * `dir` - the folder that holds the lock file; it must exist.
    /// * `owner` - the id of the process that takes the lock.
    ///
    /// # Errors
    /// [`LockError::Busy`] when another live process holds it, and
    /// [`LockError::Io`] when the folder cannot be used.
    pub fn acquire(dir: &Path, owner: u32) -> Result<Self, LockError> {
        let path = dir.join(LOCK_FILE);
        let mut file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|source| io_error(&path, source))?;
        match file.try_lock_exclusive() {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                // The owner's id is a convenience for the message, never a decision:
                // the lock itself is the OS's to release, so a file that holds no
                // number is still as taken as its lock says.
                let holder = fs::read_to_string(&path)
                    .ok()
                    .and_then(|text| text.trim().parse().ok());
                return Err(LockError::Busy(holder.unwrap_or(0)));
            }
            Err(e) => return Err(io_error(&path, e)),
        }
        // The owner is written only once the lock is ours, so no reader ever sees a
        // number that belongs to nobody.
        file.set_len(0).map_err(|source| io_error(&path, source))?;
        file.write_all(owner.to_string().as_bytes())
            .map_err(|source| io_error(&path, source))?;
        file.sync_all().map_err(|source| io_error(&path, source))?;
        Ok(Self { path, file })
    }

    /// Release the lock, so the next desktop step can take it.
    ///
    /// # Errors
    /// [`LockError::Io`] when the lock file cannot be removed. The lock is released
    /// either way: it goes with this value's file handle, not with the path.
    pub fn release(self) -> Result<(), LockError> {
        let removed = fs::remove_file(&self.path).map_err(|source| io_error(&self.path, source));
        // `self.file` drops here, which is what actually releases the lock.
        drop(self.file);
        removed
    }
}

/// A lock error for the file at `path`.
fn io_error(path: &Path, source: io::Error) -> LockError {
    LockError::Io {
        path: path.to_path_buf(),
        source,
    }
}
