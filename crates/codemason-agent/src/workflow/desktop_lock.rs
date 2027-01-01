//! The one-at-a-time lock of desktop steps (phase 5, item 5).
//!
//! Only one desktop step may drive the desktop at a time, across every workflow and
//! every CodeMason process. The lock is one of the operating system on a file in a folder
//! the caller chooses. It ends with its process, so a crash does not block desktop steps
//! for good, and no two processes can both take over what a crash left behind. The file
//! holds the process id of its owner, only to name it.
//!
//! Dependencies: `fs2` for the lock, `sysinfo` to say what became of an earlier owner.

use std::fs::{self, File};
use std::io::{self, Read as _, Seek as _, Write as _};
use std::path::{Path, PathBuf};

use fs2::FileExt as _;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use thiserror::Error;

use crate::file_ops::is_lock_contended;

/// The file name of the lock inside the folder it is taken in.
const LOCK_FILE: &str = "desktop.lock";

/// How often the lock is tried while others release it.
const ROUNDS: usize = 10;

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

/// A taken desktop lock. Release it with [`DesktopLock::release`] once the desktop
/// session has been confirmed stopped.
#[derive(Debug)]
pub struct DesktopLock {
    path: PathBuf,
    /// Holds the lock until it is closed.
    _file: File,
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
        acquire_with(dir, owner, process_alive)
    }

    /// Release the lock, so the next desktop step can take it.
    ///
    /// # Errors
    /// [`LockError::Io`] when the lock file cannot be removed. The lock is free all the
    /// same.
    pub fn release(self) -> Result<(), LockError> {
        // Before the file is closed: after that it can be the one of the next owner.
        fs::remove_file(&self.path).map_err(|source| io_error(&self.path, source))
    }
}

/// Take the lock in `dir` for `owner`, asking `alive` whether a process is still running.
///
/// Public so that tests can give the processes; production code uses
/// [`DesktopLock::acquire`].
///
/// # Arguments
/// * `dir` - the folder that holds the lock file.
/// * `owner` - the id of the process that takes the lock.
/// * `alive` - whether the process with this id is still running. It only words the log
///   line about a lock file that was left behind: its number can be in use again.
///
/// # Errors
/// As [`DesktopLock::acquire`].
#[doc(hidden)]
pub fn acquire_with(
    dir: &Path,
    owner: u32,
    alive: impl Fn(u32) -> bool,
) -> Result<DesktopLock, LockError> {
    let path = dir.join(LOCK_FILE);
    // Again when the file was released, and so removed, before it was locked here.
    for _ in 0..ROUNDS {
        let mut options = fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        let opened = options.open(&path);
        let mut file = opened.map_err(|source| io_error(&path, source))?;
        if let Err(error) = file.try_lock_exclusive() {
            if is_lock_contended(&error) {
                return Err(LockError::Busy(read_owner(&mut file).unwrap_or(0)));
            }
            return Err(io_error(&path, error));
        }
        if !is_at(&file, &path) {
            continue;
        }
        if let Some(left_by) = read_owner(&mut file) {
            let in_use = alive(left_by);
            tracing::info!(left_by, in_use, "the lock of desktop steps is taken over");
        }
        write_owner(&mut file, owner).map_err(|source| io_error(&path, source))?;
        return Ok(DesktopLock { path, _file: file });
    }
    Err(LockError::Busy(0))
}

/// Whether `file` is still the one at `path`. A lock on a file that was removed keeps
/// nobody out.
#[cfg(unix)]
fn is_at(file: &File, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let (Ok(ours), Ok(there)) = (file.metadata(), fs::metadata(path)) else {
        return false;
    };
    (ours.dev(), ours.ino()) == (there.dev(), there.ino())
}

/// Desktop steps work on Linux only, so nothing releases the file here.
#[cfg(not(unix))]
fn is_at(_file: &File, path: &Path) -> bool {
    path.exists()
}

/// Write `owner` over what the lock file holds.
fn write_owner(file: &mut File, owner: u32) -> io::Result<()> {
    file.set_len(0)?;
    file.rewind()?;
    file.write_all(owner.to_string().as_bytes())?;
    file.sync_all()
}

/// The process id in the lock file, or `None` when it holds no number.
fn read_owner(file: &mut File) -> Option<u32> {
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?; // no-error-ok: the number only names the owner
    text.trim().parse().ok() // no-error-ok: as above
}

/// Whether a process with this id is running now.
fn process_alive(pid: u32) -> bool {
    let mut system = System::new();
    let pid = Pid::from_u32(pid);
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        false,
        ProcessRefreshKind::nothing(),
    );
    system.process(pid).is_some()
}

/// A lock error for the file at `path`.
fn io_error(path: &Path, source: io::Error) -> LockError {
    LockError::Io {
        path: path.to_path_buf(),
        source,
    }
}
