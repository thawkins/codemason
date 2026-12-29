//! Which files something else than a `/loop` changed while the loop did not run.
//!
//! Rolling back puts every file of the pre-loop snapshot back, and a loop can be
//! paused for days. So each time a loop stops, the files as it leaves them are
//! recorded ([`LoopFiles::left`]), and compared when it goes on
//! ([`LoopFiles::found`]). The record is in the database, where another process
//! finds it, and says nothing while the loop runs: after a crash it is not known
//! who changed what.
//!
//! Dependencies: [`super::loop_capture`] for reading the files, `sha2`, `serde`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use codemason_storage::snapshot::Snapshot;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::loop_capture::read_for_capture;

/// The digest of each file that is not as in the snapshot; `None` for one that is
/// gone or cannot be captured.
type Changed = BTreeMap<PathBuf, Option<Vec<u8>>>;

/// What is known of the files of a snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LoopFiles {
    /// The snapshot; the record says nothing of another one.
    snapshot_id: String,
    /// The files as the loop left them. `None` while it runs.
    left: Option<Changed>,
    /// The files that something else changed, or can have changed.
    pub(crate) by_others: BTreeSet<PathBuf>,
    /// Whether `by_others` has files of which it is not known who changed them.
    pub(crate) is_uncertain: bool,
}

impl LoopFiles {
    /// The record of a loop that stops now. It reads all files of `snapshot`.
    ///
    /// # Arguments
    ///
    /// * `snapshot` - the files from before the loop.
    /// * `earlier` - the record from when the loop went on last.
    pub(crate) fn left(snapshot: &Snapshot, earlier: Option<Self>) -> Self {
        let earlier = earlier.filter(|record| record.snapshot_id == snapshot.id);
        Self {
            snapshot_id: snapshot.id.clone(),
            left: Some(changed_since(snapshot)),
            ..earlier.unwrap_or_default()
        }
    }

    /// Whether it says how the loop has left the files.
    pub(crate) fn is_left(&self) -> bool {
        self.left.is_some()
    }

    /// The record of a loop that goes on now. It reads all files of `snapshot`.
    ///
    /// # Arguments
    ///
    /// * `snapshot` - the files from before the loop.
    /// * `earlier` - the record from when the loop stopped. Without one, or when
    ///   the loop had not stopped, every changed file counts as one of others.
    pub(crate) fn found(snapshot: &Snapshot, earlier: Option<Self>) -> Self {
        let earlier = earlier.filter(|record| record.snapshot_id == snapshot.id);
        let mut record = earlier.unwrap_or_default();
        record.snapshot_id.clone_from(&snapshot.id);
        let left = record.left.take();
        let changed = changed_since(snapshot);
        // Rolling back keeps a file that is as it was before the loop.
        record.by_others.retain(|path| changed.contains_key(path));
        for (path, digest) in changed {
            match &left {
                Some(left) if left.get(&path) == Some(&digest) => {}
                Some(_) => {
                    record.by_others.insert(path);
                }
                None => {
                    record.is_uncertain = true;
                    record.by_others.insert(path);
                }
            }
        }
        record
    }
}

/// The files that are not as in `snapshot`.
fn changed_since(snapshot: &Snapshot) -> Changed {
    let digest = |(path, stored): (&PathBuf, &Vec<u8>)| {
        let now = read_for_capture(Path::new(path));
        let is_same = now.as_ref() == Some(stored);
        (!is_same).then(|| (path.clone(), now.map(|now| Sha256::digest(now).to_vec())))
    };
    snapshot.files.iter().filter_map(digest).collect()
}

/// Runs `f` on a thread of its own.
///
/// # Arguments
///
/// * `limit` - how long to wait for it.
/// * `f` - what to run; it goes on when it is given up.
///
/// # Returns
///
/// `None` when it takes longer.
pub(crate) fn within<T: Send + 'static>(
    limit: Duration,
    f: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (done, result) = mpsc::channel();
    let run = move || {
        // INTENTIONAL: nobody waits for it any more when it was given up.
        let _ = done.send(f());
    };
    let thread = std::thread::Builder::new().name("loop-files".to_string());
    if let Err(e) = thread.spawn(run) {
        tracing::warn!(error = %e, "no thread to read the files of a loop");
    }
    result.recv_timeout(limit).ok() // no-error-ok: it took too long, or did not run
}

#[cfg(test)]
#[path = "../../tests/inline/loop_files_tests.rs"]
mod tests;
