//! Which sessions work in this process at the moment.
//!
//! Something works for a session while a [`Working`] guard with its id is alive:
//! a turn of any kind, a single tool call, or a workflow run. A sandbox must not
//! be taken away under it, so the Sandboxes panel asks here first. An open session
//! asks too, about the turn that a client of the web API runs in it. Turns in
//! another codemason process are not seen. Depends on the session database only
//! to find the session that a sub-agent belongs to.

use std::collections::{BTreeMap, BTreeSet};

use parking_lot::Mutex;

use crate::storage::Storage;

/// How many guards there are of each session.
static WORKING: Mutex<BTreeMap<String, usize>> = Mutex::new(BTreeMap::new());

/// Marks a session as working until it is dropped.
#[derive(Debug)]
#[must_use = "dropping it ends the mark"]
pub struct Working {
    session_id: String,
}

impl Working {
    /// Marks `session_id`, which may be a sub-agent's.
    pub fn begin(session_id: &str) -> Self {
        let session_id = session_id.to_string();
        *WORKING.lock().entry(session_id.clone()).or_default() += 1;
        Self { session_id }
    }
}

impl Drop for Working {
    fn drop(&mut self) {
        let mut working = WORKING.lock();
        if let Some(count) = working.get_mut(&self.session_id) {
            *count -= 1;
            if *count == 0 {
                working.remove(&self.session_id);
            }
        }
    }
}

/// Whether something works for `session_id` now, as in [`working_sessions`].
#[must_use]
pub fn is_working(session_id: &str) -> bool {
    WORKING.lock().contains_key(session_id)
}

/// The ids of the sessions that work now, in order.
#[must_use]
pub fn working_sessions() -> Vec<String> {
    WORKING.lock().keys().cloned().collect()
}

/// The top-level sessions of those that work now, which are the ones sandboxes
/// belong to. Reads the session database, so call it where blocking is allowed.
///
/// # Errors
///
/// Returns an error when the session database cannot be read. Nothing is known to
/// be idle then.
pub fn working_roots(storage: &Storage) -> anyhow::Result<BTreeSet<String>> {
    working_sessions()
        .iter()
        .map(|id| storage.root_session_id(id))
        .collect()
}
