//! Filesystem event watcher for real-time code index updates.
//!
//! `CodeWatcher` monitors a project directory for file changes using the
//! `notify` crate and emits structured `WatchEvent`s via a channel.
//!
//! Watches are registered only on directories that can produce index events
//! ([`watch_dirs`]). `notify`'s recursive mode walks the whole tree and the
//! event filter is applied only once an event arrives, so a recursive watch on
//! the project root also registered a kernel watch on `target/` and `.git/`:
//! on this repository that is 14,000 of 40,000 directories, and each one a
//! build deletes then makes `notify`'s `inotify_rm_watch` fail with `EINVAL`
//! and log "unable to remove watch descriptor from inotify" once. One
//! non-recursive watch per included directory keeps the ignored tree out of
//! the kernel entirely; a directory created later is registered when its own
//! create event arrives.
//!
//! Dependencies: `notify` (filesystem events), `anyhow` (error context),
//! `tracing` (diagnostics).
//!
//! [`watch_dirs`]: crate::watcher::watch_dirs

use anyhow::{Context, Result, anyhow};
use notify::{EventKind, RecursiveMode, Watcher};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;
use tracing::{debug, trace, warn};

/// Directories that should never trigger index events.
const IGNORED_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    "__pycache__",
    ".codemason",
    ".venv",
    "venv",
    "dist",
    "build",
    ".tox",
    ".mypy_cache",
    ".pytest_cache",
];

/// A structured filesystem event for the code index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchEvent {
    /// A file was created.
    Created(PathBuf),
    /// A file's content changed.
    Changed(PathBuf),
    /// A file was deleted.
    Deleted(PathBuf),
    /// A file was renamed/moved.
    Renamed {
        /// Original path.
        from: PathBuf,
        /// New path.
        to: PathBuf,
    },
}

/// A control message for the thread that owns the filesystem watcher.
///
/// The watcher lives on its own thread because a directory created after
/// startup has to be registered while a change event is being delivered, and
/// dropping a `notify` watcher from inside its own callback would join the very
/// thread that is running the callback.
enum WatchCtl {
    /// Register a watch on a directory created after startup.
    AddDir(PathBuf),
    /// Stop the watcher and end the thread.
    Shutdown,
}

/// Watches a project directory and sends [`WatchEvent`]s on a channel.
pub struct CodeWatcher {
    /// Sends [`WatchCtl`] messages to the thread that owns the watcher.
    ctl: Sender<WatchCtl>,
    /// The thread that owns the watcher; joined on drop.
    thread: Option<JoinHandle<()>>,
    /// The canonical root path being watched.
    root: PathBuf,
}

impl CodeWatcher {
    /// Start watching `root` and every included directory under it. Events are
    /// sent to `tx`.
    ///
    /// Registers one watch per directory that is not ignored, so events from
    /// `.git/`, `target/` and the other `IGNORED_DIRS` never reach the kernel
    /// watcher at all. Events from ignored paths are additionally dropped by
    /// [`should_ignore`] when they arrive, as are non-source files.
    ///
    /// # Errors
    ///
    /// Returns an error if `root` cannot be canonicalized, if the watcher
    /// thread cannot be spawned, or if no directory under `root` can be
    /// watched.
    pub fn new(root: &Path, tx: mpsc::Sender<WatchEvent>) -> Result<Self> {
        let root = root
            .canonicalize()
            .with_context(|| format!("cannot canonicalize root: {}", root.display()))?;
        let dirs = watch_dirs(&root);

        let (ctl, ctl_rx) = mpsc::channel();
        let (started, started_rx) = mpsc::channel::<Result<(), String>>();
        let thread_ctl = ctl.clone();
        let thread_root = root.clone();
        let thread = std::thread::Builder::new()
            .name("codeindex-watcher".into())
            .spawn(move || run_watcher(thread_root, dirs, tx, thread_ctl, ctl_rx, started))
            .context("cannot spawn file watcher thread")?;

        match started_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                ctl,
                thread: Some(thread),
                root,
            }),
            Ok(Err(error)) => {
                let _ = ctl.send(WatchCtl::Shutdown); // no-error-ok: thread already stopping
                if thread.join().is_err() {
                    warn!("file watcher thread panicked while stopping");
                }
                Err(anyhow!(error))
            }
            Err(_) => {
                if thread.join().is_err() {
                    warn!("file watcher thread panicked before it started");
                }
                Err(anyhow!("file watcher thread exited before it started"))
            }
        }
    }

    /// The canonical root path being watched.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl Drop for CodeWatcher {
    fn drop(&mut self) {
        // A refused send means the thread stopped on its own; joining it below
        // still collects the outcome.
        if self.ctl.send(WatchCtl::Shutdown).is_err() {
            trace!("file watcher thread already stopped");
        }
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            warn!("file watcher thread panicked");
        }
    }
}

/// Own, start and then drive the filesystem watcher.
///
/// Runs on its own thread: creates the `notify` watcher, registers `dirs`,
/// reports the outcome on `started`, then serves [`WatchCtl`] messages until
/// `Shutdown`. Returning drops `watcher`, which stops `notify`'s event thread.
fn run_watcher(
    root: PathBuf,
    dirs: Vec<PathBuf>,
    tx: Sender<WatchEvent>,
    ctl: Sender<WatchCtl>,
    ctl_rx: Receiver<WatchCtl>,
    started: Sender<Result<(), String>>,
) {
    let event_root = root.clone();
    let mut watcher = match notify::recommended_watcher(move |res: Result<notify::Event, _>| {
        match res {
            Ok(event) => {
                // A non-recursive watch does not pick up directories created
                // inside it, so the create event is the only chance to
                // register one. This runs before `map_event`, which drops
                // directory events.
                for dir in created_directories(&event_root, &event) {
                    if ctl.send(WatchCtl::AddDir(dir)).is_err() {
                        return;
                    }
                }
                for ev in map_event(&event_root, event) {
                    if tx.send(ev).is_err() {
                        trace!("watcher channel closed");
                        return;
                    }
                }
            }
            Err(e) => {
                warn!("watch error: {e}");
            }
        }
    }) {
        Ok(watcher) => watcher,
        Err(e) => {
            report_start(&started, Err(e.to_string()));
            return;
        }
    };

    let mut watched = 0usize;
    for dir in &dirs {
        match watcher.watch(dir, RecursiveMode::NonRecursive) {
            Ok(()) => watched += 1,
            // A directory that vanished between the walk and the watch, or one
            // the process may not read, must not stop the rest of the tree from
            // being watched.
            Err(e) => debug!("cannot watch {}: {e}", dir.display()),
        }
    }
    if watched == 0 {
        report_start(
            &started,
            Err(format!(
                "cannot watch any directory under {}",
                root.display()
            )),
        );
        return;
    }
    report_start(&started, Ok(()));
    debug!(
        "watching {} of {} directories under {}",
        watched,
        dirs.len(),
        root.display()
    );

    for message in ctl_rx {
        match message {
            WatchCtl::AddDir(dir) => {
                if let Err(e) = watcher.watch(&dir, RecursiveMode::NonRecursive) {
                    debug!("cannot watch new directory {}: {e}", dir.display());
                }
            }
            WatchCtl::Shutdown => break,
        }
    }
}

/// Report the watcher's startup outcome, ignoring a caller that stopped
/// waiting (it has already returned an error of its own).
fn report_start(started: &Sender<Result<(), String>>, outcome: Result<(), String>) {
    if started.send(outcome).is_err() {
        trace!("watcher startup report dropped");
    }
}

/// The directories to register a watch on, under a canonicalized `root`.
///
/// This is `root` followed by every descendant directory that is not ignored
/// by name (`ignored_by_name`). Symlinked directories are not entered: the
/// event filter refuses paths that are links (SEC-001), and a link out of the
/// tree must not be watched or read through.
#[must_use]
pub fn watch_dirs(root: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![root.to_path_buf()];
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) => {
                trace!("cannot list {}: {e}", dir.display());
                continue;
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            // `DirEntry::file_type` does not follow a symlink.
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if !is_dir || ignored_by_name(root, &path) {
                continue;
            }
            dirs.push(path.clone());
            pending.push(path);
        }
    }
    dirs
}

/// Directories named by a create or rename event that need a watch of their
/// own.
fn created_directories(root: &Path, event: &notify::Event) -> Vec<PathBuf> {
    let relevant = matches!(
        &event.kind,
        EventKind::Create(_) | EventKind::Modify(notify::event::ModifyKind::Name(_))
    );
    if !relevant {
        return Vec::new();
    }
    event
        .paths
        .iter()
        .filter(|path| is_real_dir(path) && !ignored_by_name(root, path))
        .cloned()
        .collect()
}

/// Check that `path` is a directory, without following a symlink.
fn is_real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_dir())
        .unwrap_or(false)
}

/// Convert a raw `notify::Event` into zero or more `WatchEvent`s.
fn map_event(root: &Path, event: notify::Event) -> Vec<WatchEvent> {
    let paths: Vec<PathBuf> = event
        .paths
        .into_iter()
        .filter(|p| !should_ignore(root, p))
        .collect();

    if paths.is_empty() {
        return Vec::new();
    }

    match event.kind {
        EventKind::Create(_) => paths
            .into_iter()
            .map(|p| relativize(root, p, WatchEvent::Created))
            .collect(),
        EventKind::Modify(_) => paths
            .into_iter()
            .map(|p| relativize(root, p, WatchEvent::Changed))
            .collect(),
        EventKind::Remove(_) => paths
            .into_iter()
            .map(|p| relativize(root, p, WatchEvent::Deleted))
            .collect(),
        _ => Vec::new(),
    }
}

/// Convert an absolute path into a relative `WatchEvent`.
fn relativize(root: &Path, abs_path: PathBuf, ctor: fn(PathBuf) -> WatchEvent) -> WatchEvent {
    let rel = abs_path
        .strip_prefix(root)
        .unwrap_or(&abs_path)
        .to_path_buf();
    ctor(rel)
}

/// Check if a path falls inside an ignored directory.
pub fn should_ignore(root: &Path, path: &Path) -> bool {
    // SEC-codemason-codeindex-001 (SECTASKS T-010): `notify`'s inotify backend
    // registers recursive watches with `follow_links(true)`, so an event for a
    // symlinked directory arrives with a `root/<link>/...` path that passes
    // `strip_prefix` and is then read through the link. Refuse any path whose
    // own metadata says it is a symlink, and any path that resolves outside
    // the watched root.
    if std::fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
    {
        return true;
    }
    let root_canonical = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    if let Ok(real) = path.canonicalize()
        && !real.starts_with(&root_canonical)
    {
        return true;
    }

    if ignored_by_name(root, path) {
        return true;
    }

    // Ignore directories themselves (we only want files).
    path.is_dir()
}

/// Check whether any component of `path` below `root` names an ignored
/// directory (`target`, `.git`, ...).
///
/// [`should_ignore`] applies this to events and [`watch_dirs`] applies it to
/// directories before any watch is registered. Keeping the rule in one place is
/// what stops the watch set and the event filter from drifting apart.
fn ignored_by_name(root: &Path, path: &Path) -> bool {
    let rel = path.strip_prefix(root).unwrap_or(path);
    rel.components().any(|component| match component {
        Component::Normal(name) => name
            .to_str()
            .is_some_and(|name| IGNORED_DIRS.contains(&name)),
        _ => false,
    })
}
