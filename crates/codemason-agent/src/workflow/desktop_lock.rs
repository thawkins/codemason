//! The one-at-a-time lock of desktop steps (phase 5, item 5).
//!
//! Only one desktop step may drive the desktop at a time, across every workflow and
//! every CodeMason process. The lock is a file in a folder the caller chooses. It holds
//! the process id of its owner and is created by hard-linking a fully written temp
//! file, so a reader never sees it half written. A lock whose owner process is gone is
//! taken over, so a crash does not block desktop steps for good.
//!
//! Dependencies: `sysinfo` for the liveness check of the owner process.

use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use thiserror::Error;

/// The file name of the lock inside the folder it is taken in.
const LOCK_FILE: &str = "desktop.lock";

/// A number no other acquisition in this process uses.
///
/// The temp file a link is published from must be this process's own: two workflows
/// in one process take the lock with the same owner id, so a name built from the id
/// alone would let one acquisition remove and rewrite the file another has just filled
/// and is about to link, publishing a half-written lock that a third contender then
/// reads as ownerless.
static NEXT: AtomicU64 = AtomicU64::new(0);

/// A value unique to this acquisition within this process.
fn stamp() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|it| it.as_nanos() as u64)
        .unwrap_or(0);
    // The counter is what makes two acquisitions in the same nanosecond differ.
    nanos ^ (NEXT.fetch_add(1, Ordering::Relaxed) << 32)
}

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
    /// [`LockError::Io`] when the lock file cannot be removed. It then stays taken until
    /// its owner exits.
    pub fn release(self) -> Result<(), LockError> {
        fs::remove_file(&self.path).map_err(|source| io_error(&self.path, source))
    }
}

/// Take the lock in `dir` for `owner`, asking `alive` whether a process is still running.
///
/// Public so that tests can decide which owners are alive; production code uses
/// [`DesktopLock::acquire`].
///
/// # Arguments
/// * `dir` - the folder that holds the lock file.
/// * `owner` - the id of the process that takes the lock.
/// * `alive` - whether the process with this id is still running.
///
/// # Errors
/// As [`DesktopLock::acquire`].
#[doc(hidden)]
pub fn acquire_with(
    dir: &Path,
    owner: u32,
    alive: impl Fn(u32) -> bool,
) -> Result<DesktopLock, LockError> {
    let lock = dir.join(LOCK_FILE);
    let stamp = stamp();
    let temp = dir.join(format!("{LOCK_FILE}.{owner}.{stamp}.tmp"));
    write_temp(&temp, owner).map_err(|source| io_error(&temp, source))?;
    // Two rounds: the second follows a stale lock that the first removed.
    for _ in 0..2 {
        match fs::hard_link(&temp, &lock) {
            Ok(()) => {
                // Holding the name is not the same as holding the lock: a takeover can
                // have moved the file between the link and this read, and then the name
                // belongs to somebody else. Only the process whose id is in the file
                // holds it.
                let held = read_owner(&lock).ok().flatten() == Some(owner);
                remove_temp(&temp);
                if held {
                    return Ok(DesktopLock { path: lock });
                }
                return Err(LockError::Busy(0));
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => {
                remove_temp(&temp);
                return Err(io_error(&lock, e));
            }
        }
        let holder = match read_owner(&lock) {
            Ok(holder) => holder,
            // Released between the two steps: try again.
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => {
                remove_temp(&temp);
                return Err(io_error(&lock, e));
            }
        };
        match holder {
            Some(pid) if alive(pid) => {
                remove_temp(&temp);
                return Err(LockError::Busy(pid));
            }
            // The owner is gone, or the file holds no process id: take it over.
            _ => {
                // Removing the lock by name is not safe. Two contenders can read the
                // same dead owner; the first removes the file and takes the lock, and
                // the second then removes the lock that was just created and takes it
                // too, so two desktop steps drive the desktop at once. Renaming is
                // atomic and only one contender can move a given file, so the loser
                // finds it gone and simply tries again. What was moved is then checked
                // to be the stale lock that was judged dead; a fresh one caught in its
                // place is put back and left to its owner.
                let aside = dir.join(format!("{LOCK_FILE}.{owner}.{stamp}.stale"));
                match fs::rename(&lock, &aside) {
                    Ok(()) => {
                        let moved = read_owner(&aside).ok().flatten();
                        if moved == holder {
                            remove_temp(&aside);
                        } else {
                            let _ = fs::hard_link(&aside, &lock);
                            remove_temp(&aside);
                            remove_temp(&temp);
                            return Err(LockError::Busy(moved.unwrap_or(0)));
                        }
                    }
                    // Another contender moved it first; try the link again.
                    Err(e) if e.kind() == ErrorKind::NotFound => {}
                    Err(e) => {
                        remove_temp(&temp);
                        return Err(io_error(&lock, e));
                    }
                }
            }
        }
    }
    remove_temp(&temp);
    Err(LockError::Busy(0))
}

/// Write `owner` to `temp`, which replaces any earlier temp file of this process.
fn write_temp(temp: &Path, owner: u32) -> io::Result<()> {
    let _ = fs::remove_file(temp);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(temp)?;
    file.write_all(owner.to_string().as_bytes())?;
    file.sync_all()
}

/// Remove a temp file; a file that is already gone is fine.
fn remove_temp(temp: &Path) {
    let _ = fs::remove_file(temp);
}

/// The process id in the lock file at `lock`, or `None` when it holds no number.
fn read_owner(lock: &Path) -> io::Result<Option<u32>> {
    let text = fs::read_to_string(lock)?;
    Ok(text.trim().parse().ok())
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
