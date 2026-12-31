//! Which workflow runs this process is advancing.
//!
//! Storage judges a runner by its heartbeat. After the computer slept, or while the
//! database did not answer, that is old although the runner lives. The process that
//! has the runner knows better, and keeps the run alive in storage before it judges
//! or starts anything ([`LiveRuns::keep_alive`]).
//!
//! Depends on `codemason-storage` for the heartbeat.

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::Mutex;

use crate::storage::Storage;

/// The runs that this process owns, by their owner token.
#[derive(Debug, Clone, Default)]
// reason: crate-internal by design; `pub` here trips the CI dead-code gate
// (-D unreachable_pub), so keep pub(crate) and silence the opposing lint.
#[allow(clippy::redundant_pub_crate)]
pub(crate) struct LiveRuns(Arc<Mutex<HashMap<String, String>>>);

impl LiveRuns {
    /// Counts the run `run_id` as alive while the owner `token` has it, until the
    /// returned guard is dropped.
    pub(super) fn begin(&self, run_id: &str, token: &str) -> LiveRun {
        let (run_id, token) = (run_id.to_string(), token.to_string());
        self.0.lock().insert(token.clone(), run_id);
        LiveRun {
            runs: self.clone(),
            token,
        }
    }

    /// Records in `storage` that these runs are alive at `now_ms`. A run that
    /// another process has taken over by now is left alone.
    ///
    /// # Errors
    ///
    /// Returns an error if the update fails.
    pub(crate) fn keep_alive(&self, storage: &Storage, now_ms: i64) -> anyhow::Result<()> {
        // Not locked while the database works.
        let runs = self.0.lock().clone();
        for (token, run_id) in runs {
            storage.keep_workflow_run_alive(&run_id, &token, now_ms)?;
        }
        Ok(())
    }
}

/// Keeps a run in [`LiveRuns`]. Whoever advances the run holds it, so it goes with
/// the runner however that ends, by a panic too.
#[derive(Debug)]
#[must_use = "dropping it ends the mark"]
pub(super) struct LiveRun {
    runs: LiveRuns,
    token: String,
}

impl Drop for LiveRun {
    fn drop(&mut self) {
        self.runs.0.lock().remove(&self.token);
    }
}
