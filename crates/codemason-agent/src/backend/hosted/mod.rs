//! What the hosted sandbox backends share: those whose containers live on
//! another system (spec `k8sspec`).
//!
//! Depends on `sha2` and `hex`.

pub mod lease;

use sha2::{Digest as _, Sha256};

/// The name of every object belonging to one session's sandbox: `cdmn-` and
/// the first 20 hex digits of SHA-256 over the three ids (spec 7.2).
///
/// `installation` is this codemason installation's id, `backend_id` the
/// configured backend and `session_id` the root session.
#[must_use]
pub fn object_name(installation: &str, backend_id: &str, session_id: &str) -> String {
    let mut hasher = Sha256::new();
    for part in [installation, backend_id, session_id] {
        hasher.update(part.as_bytes());
        // Ends each part, so text cannot move from one id into the next.
        hasher.update([0]);
    }
    let mut digits = hex::encode(hasher.finalize());
    digits.truncate(20);
    format!("cdmn-{digits}")
}
