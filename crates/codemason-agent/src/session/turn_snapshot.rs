//! Per-turn workspace snapshots for `/undo` and `/redo`.
//!
//! Before a turn's first tool call, the processor records the state of the
//! session's git work tree as a tree object in a private "shadow" git
//! repository, one per project, kept outside the project under the snapshot
//! store. `/undo` restores the work tree to that tree; `/redo` restores the
//! tree captured just before the undo.
//!
//! The shadow repository shares nothing with the project's own `.git`: it has
//! its own object database and index (`GIT_DIR`) and uses the project only as
//! its work tree (`GIT_WORK_TREE`), so the project's history, index and stash
//! are never touched. It honours the project's `.gitignore`, so ignored build
//! output is neither recorded nor restored.
//!
//! Snapshots are off until [`enable`] names the store; the binary does that at
//! startup. A directory that is not inside a git work tree is never recorded,
//! which keeps a session started in a home directory from snapshotting it.
//!
//! Nothing else ever removes a snapshot, so [`expire_older_than`] drops the ones
//! past an age limit at startup. A snapshot's age is the modification time of
//! its ref file: a tree object carries no date.
//!
//! Depends on the `git` executable and on `tokio` for the subprocesses.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, OnceLock};
use std::time::{Duration, SystemTime};

use anyhow::{Context as _, Result, bail};

/// How long one git invocation may run before it is killed.
const GIT_TIMEOUT: Duration = Duration::from_mins(2);

/// Process-wide snapshot store root; unset means snapshots are disabled.
static STORE_ROOT: OnceLock<PathBuf> = OnceLock::new();

/// One async mutex per shadow repository directory.
///
/// Every session in a project shares one shadow `GIT_DIR` and its single
/// index file, but `git add` + `git write-tree` and `git read-tree --reset -u`
/// are multi-step sequences over that index. Without a lock two concurrent
/// turns lose each other's snapshot to `index.lock` contention, and a restore
/// can land between another turn's `add` and `write-tree` so its snapshot
/// records the restored tree instead of the real pre-turn state. The mutex is
/// per `git_dir`, so sessions in different projects do not serialize.
fn repo_lock(git_dir: &Path) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<StdMutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> =
        OnceLock::new();
    let locks = LOCKS.get_or_init(|| StdMutex::new(HashMap::new()));
    let mut guard = locks
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Arc::clone(
        guard
            .entry(git_dir.to_path_buf())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
    )
}

/// Turns per-turn snapshots on, storing shadow repositories under `store_root`.
///
/// The first call wins; later calls are ignored.
pub fn enable(store_root: PathBuf) {
    // INTENTIONAL: a second call keeps the first store.
    let _ = STORE_ROOT.set(store_root);
}

/// The root of the git work tree containing `working_dir`, if any.
///
/// This is the directory a snapshot covers and a restore rewrites, whether or
/// not snapshots are enabled.
#[must_use]
pub fn work_tree_root(working_dir: &Path) -> Option<PathBuf> {
    working_dir
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .map(Path::to_path_buf)
}

/// One project's shadow repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotRepo {
    /// The project's git work-tree root.
    root: PathBuf,
    /// The shadow repository directory (`GIT_DIR`).
    git_dir: PathBuf,
}

impl SnapshotRepo {
    /// The shadow repository for the git work tree containing `working_dir`,
    /// under the store named by [`enable`].
    ///
    /// `None` when snapshots are disabled or `working_dir` is not inside a git
    /// work tree.
    #[must_use]
    pub fn for_working_dir(working_dir: &Path) -> Option<Self> {
        Self::in_store(STORE_ROOT.get()?, working_dir)
    }

    /// The shadow repository for the git work tree containing `working_dir`,
    /// under an explicit `store_root`.
    ///
    /// `None` when `working_dir` is not inside a git work tree.
    #[must_use]
    pub fn in_store(store_root: &Path, working_dir: &Path) -> Option<Self> {
        let root = work_tree_root(working_dir)?;
        // FNV-1a over the root path: a stable directory name per project.
        let hash = root
            .to_string_lossy()
            .bytes()
            .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
            });
        Some(Self {
            root,
            git_dir: store_root.join(format!("{hash:016x}")),
        })
    }

    /// The project root this repository snapshots.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Serializes multi-step index operations on this shadow repository.
    async fn lock(&self) -> tokio::sync::OwnedMutexGuard<()> {
        repo_lock(&self.git_dir).lock_owned().await
    }

    /// Runs `git <args>` against the shadow repository and returns its stdout.
    async fn git(&self, args: &[&str]) -> Result<String> {
        let child = tokio::process::Command::new("git")
            .args(["-c", "core.autocrlf=false", "-c", "core.quotepath=false"])
            .args(args)
            .env("GIT_DIR", &self.git_dir)
            .env("GIT_WORK_TREE", &self.root)
            .env_remove("GIT_INDEX_FILE")
            // Expiry reads a snapshot's age from its loose ref file.
            .env("GIT_DEFAULT_REF_FORMAT", "files")
            .current_dir(&self.root)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("could not run git")?;
        // Dropping the timed-out future drops the child; `kill_on_drop` kills it.
        let output = tokio::time::timeout(GIT_TIMEOUT, child.wait_with_output())
            .await
            .with_context(|| format!("git {} timed out", args.join(" ")))??;
        if !output.status.success() {
            bail!(
                "git {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    /// Records the work tree's current state and returns its tree id.
    ///
    /// Creates the shadow repository on first use.
    ///
    /// # Errors
    ///
    /// Returns an error when git is missing, fails or times out.
    pub async fn track(&self) -> Result<String> {
        let _guard = self.lock().await;
        self.track_unlocked().await
    }

    /// [`Self::track`] with the caller already holding [`Self::lock`].
    async fn track_unlocked(&self) -> Result<String> {
        if !self.git_dir.join("HEAD").exists() {
            tokio::fs::create_dir_all(&self.git_dir)
                .await
                .context("could not create the snapshot store")?;
            self.git(&["init", "--quiet"]).await?;
        }
        self.git(&["add", "--all", "."]).await?;
        self.git(&["write-tree"]).await
    }

    /// Records the pre-turn state for the turn opened by `message_id`, unless
    /// that turn already has one.
    ///
    /// # Errors
    ///
    /// Returns an error when git is missing, fails or times out.
    pub async fn record_turn(&self, session_id: &str, message_id: &str) -> Result<()> {
        let _guard = self.lock().await;
        if self.turn_tree(session_id, message_id).await.is_some() {
            return Ok(());
        }
        let tree = self.track_unlocked().await?;
        self.git(&["update-ref", &turn_ref(session_id, message_id), &tree])
            .await?;
        Ok(())
    }

    /// The tree recorded for the turn opened by `message_id`, if any.
    pub async fn turn_tree(&self, session_id: &str, message_id: &str) -> Option<String> {
        if !self.git_dir.join("HEAD").exists() {
            return None;
        }
        self.git(&[
            "rev-parse",
            "--verify",
            "--quiet",
            &turn_ref(session_id, message_id),
        ])
        .await
        .ok()
        .filter(|tree| !tree.is_empty())
    }

    /// Restores the work tree to `tree`.
    ///
    /// Returns the tree id of the state being replaced (so the caller can
    /// restore it again) and the paths that differ, relative to the root.
    /// Files absent from `tree` are deleted; ignored files are left alone.
    ///
    /// # Errors
    ///
    /// Returns an error when git is missing, fails or times out.
    pub async fn restore(&self, tree: &str) -> Result<(String, Vec<String>)> {
        let _guard = self.lock().await;
        let current = self.track_unlocked().await?;
        let changed = self
            .git(&["diff-tree", "-r", "--name-only", &current, tree])
            .await?
            .lines()
            .map(str::to_string)
            .collect();
        self.git(&["read-tree", "--reset", "-u", tree]).await?;
        Ok((current, changed))
    }

    /// Sets the recorded tree of the turn opened by `message_id` to `tree`.
    ///
    /// # Errors
    ///
    /// Returns an error when git is missing, fails or times out.
    pub async fn set_turn_tree(
        &self,
        session_id: &str,
        message_id: &str,
        tree: &str,
    ) -> Result<()> {
        self.git(&["update-ref", &turn_ref(session_id, message_id), tree])
            .await
            .map(drop)
    }

    /// Drops the recorded tree of the turn opened by `message_id`.
    ///
    /// # Errors
    ///
    /// Returns an error when git is missing, fails or times out.
    pub async fn forget_turn(&self, session_id: &str, message_id: &str) -> Result<()> {
        self.git(&["update-ref", "-d", &turn_ref(session_id, message_id)])
            .await
            .map(drop)
    }
}

/// Suffix of a shadow repository that is being removed.
const EXPIRED_SUFFIX: &str = ".expired";

/// What one expiry pass removed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExpiryReport {
    /// Turn snapshots dropped.
    pub turns: usize,
    /// Shadow repositories removed because no turn was left in them.
    pub stores: usize,
    /// Shadow repositories that could not be processed; each is logged.
    pub failed: usize,
}

/// Drops every turn snapshot older than `max_age` from the store named by
/// [`enable`], in every project, and frees its disk space.
///
/// Does nothing when snapshots are disabled.
///
/// # Errors
///
/// Returns an error when the store cannot be listed. A failure in one shadow
/// repository is logged and counted in [`ExpiryReport::failed`] instead.
pub async fn expire_older_than(max_age: Duration) -> Result<ExpiryReport> {
    match STORE_ROOT.get() {
        Some(store_root) => expire_in_store(store_root, max_age).await,
        None => Ok(ExpiryReport::default()),
    }
}

/// [`expire_older_than`] for an explicit `store_root`.
///
/// # Errors
///
/// As for [`expire_older_than`].
pub async fn expire_in_store(store_root: &Path, max_age: Duration) -> Result<ExpiryReport> {
    let mut report = ExpiryReport::default();
    let mut entries = match tokio::fs::read_dir(store_root).await {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(report),
        Err(e) => return Err(e).context("could not list the snapshot store"),
    };
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name().to_string_lossy().into_owned();
        let result = if is_store_name(&name) {
            expire_repo(entry.path(), max_age, &mut report).await
        } else if name.strip_suffix(EXPIRED_SUFFIX).is_some_and(is_store_name) {
            // An earlier removal was interrupted.
            tokio::fs::remove_dir_all(entry.path())
                .await
                .context("could not finish removing an expired snapshot store")
        } else {
            continue;
        };
        if let Err(e) = result {
            report.failed += 1;
            tracing::warn!(store = %name, error = %format!("{e:#}"), "snapshot expiry failed");
        }
    }
    Ok(report)
}

/// Whether `name` is a directory name [`SnapshotRepo::in_store`] produces.
fn is_store_name(name: &str) -> bool {
    name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Expires the old turns of one shadow repository, then either removes it (no
/// turn left, not used within `max_age`) or has git free the dropped objects.
async fn expire_repo(git_dir: PathBuf, max_age: Duration, report: &mut ExpiryReport) -> Result<()> {
    // The directory name is a one-way hash, so the project is unknown here. No
    // command below touches the work tree; git only needs an existing one.
    let repo = SnapshotRepo {
        root: git_dir.clone(),
        git_dir,
    };
    let mut dropped = 0;
    for (session, message) in expired_turns(&repo.git_dir, max_age).await? {
        repo.forget_turn(&session, &message).await?;
        dropped += 1;
        report.turns += 1;
    }

    // Asking git, not the ref directory, also counts refs it has packed.
    let turns_left = !repo
        .git(&["for-each-ref", "--count=1", "refs/codemason"])
        .await?
        .is_empty();
    // An undo writes the index, and the state it replaced is held for `/redo`
    // without a ref, so a recently written index keeps the repository.
    let index = repo.git_dir.join("index");
    if !turns_left && is_older_than(&index, max_age).await? {
        let _guard = repo.lock().await;
        // Renamed first: a removal cut short must not leave a repository that
        // looks usable but has lost objects.
        let doomed = repo.git_dir.with_extension(&EXPIRED_SUFFIX[1..]);
        tokio::fs::rename(&repo.git_dir, &doomed)
            .await
            .context("could not set aside an expired snapshot store")?;
        tokio::fs::remove_dir_all(&doomed)
            .await
            .context("could not remove an expired snapshot store")?;
        report.stores += 1;
    } else if dropped > 0 {
        // `gc.packRefs` stays off because packing loses the ref files' times.
        // Unreferenced objects written within `max_age` are kept: another turn
        // may be about to name them, or `/redo` may need them.
        let prune = format!("--prune={}.seconds.ago", max_age.as_secs());
        repo.git(&["-c", "gc.packRefs=false", "gc", "--quiet", &prune])
            .await?;
    }
    Ok(())
}

/// The `(session, message)` ref components of the turns older than `max_age`.
async fn expired_turns(git_dir: &Path, max_age: Duration) -> Result<Vec<(String, String)>> {
    let mut expired = Vec::new();
    let mut sessions = match tokio::fs::read_dir(git_dir.join("refs/codemason")).await {
        Ok(sessions) => sessions,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(expired),
        Err(e) => return Err(e).context("could not list the recorded turns"),
    };
    while let Some(session) = sessions.next_entry().await? {
        let mut turns = tokio::fs::read_dir(session.path()).await?;
        while let Some(turn) = turns.next_entry().await? {
            let message = turn.file_name().to_string_lossy().into_owned();
            // `<ref>.lock` is git's own, and never a ref: an id has no dot.
            if !message.contains('.') && is_older_than(&turn.path(), max_age).await? {
                let session = session.file_name().to_string_lossy().into_owned();
                expired.push((session, message));
            }
        }
    }
    Ok(expired)
}

/// Whether `path` was last modified more than `max_age` ago.
///
/// A missing file counts as old, a time in the future as new.
async fn is_older_than(path: &Path, max_age: Duration) -> Result<bool> {
    match tokio::fs::metadata(path).await {
        Ok(meta) => Ok(SystemTime::now()
            .duration_since(meta.modified()?)
            .is_ok_and(|age| age > max_age)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e).context("could not read a snapshot's age"),
    }
}

/// The ref that keeps a turn's pre-state tree alive.
fn turn_ref(session_id: &str, message_id: &str) -> String {
    let clean = |id: &str| -> String {
        id.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    };
    format!("refs/codemason/{}/{}", clean(session_id), clean(message_id))
}
