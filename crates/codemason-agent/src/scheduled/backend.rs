//! The execution backend of the agent of a scheduled run (FR-033).
//!
//! The backend is installed as a per-session override, which the session
//! processor reads for every step. So a container or remote run is routed there
//! and a relay failure never silently re-runs it on the host (FR-031). The
//! override has to stay until the run's agent has really ended.
//!
//! It covers that one session. The sub-agents of a run have sessions of their own
//! and can outlive it, so the backend is stored with the session of the run
//! (`stored_label`): every session below it inherits it when it is created.
//!
//! Depends on `codemason-config`, `codemason-storage` and `parking_lot`.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::Context as _;
use codemason_config::{BackendConfig, Config, ExecutionBackendKind, JOB_BACKEND_PREFIX};
use parking_lot::Mutex;

/// Process-wide map of `session id -> selected execution backend` for
/// scheduled runs (FR-033).
///
/// Held process-globally rather than on [`SessionProcessor`] so a backend
/// override reaches the turn without threading a new field through every
/// constructor site. Entries are inserted before a run's first turn and removed
/// when the run completes, so the map stays bounded by the number of in-flight
/// runs.
static BACKEND_OVERRIDES: Mutex<Option<HashMap<String, BackendConfig>>> = Mutex::new(None);

/// Install `descriptor` as the selected execution backend for `session_id`
/// (FR-033).
pub fn register_session_backend(session_id: &str, descriptor: BackendConfig) {
    let mut guard = BACKEND_OVERRIDES.lock();
    guard
        .get_or_insert_with(HashMap::new)
        .insert(session_id.to_string(), descriptor);
}

/// Remove a previously installed backend override for `session_id`.
pub fn clear_session_backend(session_id: &str) {
    let mut guard = BACKEND_OVERRIDES.lock();
    if let Some(map) = guard.as_mut() {
        map.remove(session_id);
    }
}

/// The backend override installed for `session_id`, if any (FR-033).
#[must_use]
pub fn session_backend_override(session_id: &str) -> Option<BackendConfig> {
    BACKEND_OVERRIDES
        .lock()
        .as_ref()
        .and_then(|map| map.get(session_id).cloned())
}

/// Return `config` with the session's backend override applied (FR-033).
///
/// A run with no override returns the original `Arc` unchanged (the common
/// path); a run with an override returns a modified clone that names the
/// selected backend, so the per-turn backend resolution routes tools there.
#[must_use]
pub fn apply_session_backend_override(config: &Arc<Config>, session_id: &str) -> Arc<Config> {
    let Some(descriptor) = session_backend_override(session_id) else {
        return Arc::clone(config);
    };
    with_backend(config, descriptor)
}

/// `cfg` with session `session_id`'s execution backend applied: what a turn of
/// the session runs with, and what a view of its system prompt must read.
///
/// A scheduled run's override (FR-033) wins, so its confinement
/// cannot be loosened by a project setting. Otherwise a session with a
/// stored backend (`sessions.execution_backend`) runs on that: the kind or
/// `backends` entry its project was set to, or the backend a job handed down
/// to its sub-agents. With neither, `cfg` is returned as it is.
///
/// Reads `storage`, so async callers run it on a blocking thread.
///
/// # Errors
///
/// Returns an error when the stored backend cannot be read, when its entry
/// is not in `backends` any more, or when that of a sandboxed job is not a
/// sandbox any more. The global backend may be the host, so using it instead
/// could take the session out of its sandbox (FR-031).
pub fn session_config(
    cfg: &Arc<Config>,
    storage: &crate::storage::Storage,
    session_id: &str,
) -> anyhow::Result<Arc<Config>> {
    if session_backend_override(session_id).is_some() {
        return Ok(apply_session_backend_override(cfg, session_id));
    }
    let stored = storage
        .session_backend(session_id)
        .context("the execution backend of the session could not be read")?;
    with_stored_backend(cfg, stored)
}

/// `cfg` as a session created in `directory` now would use it: with the backend
/// of the project there. See [`session_config`] for a session that exists.
///
/// # Errors
///
/// Returns an error when the backend of the project cannot be read or is not
/// usable any more.
pub fn new_session_config(
    cfg: &Arc<Config>,
    storage: &crate::storage::Storage,
    directory: &str,
) -> anyhow::Result<Arc<Config>> {
    let stored = storage
        .new_session_backend(directory)
        .context("the execution backend of the project could not be read")?;
    with_stored_backend(cfg, stored)
}

/// `cfg` with the `stored` backend of a session, if it has one.
fn with_stored_backend(cfg: &Arc<Config>, stored: Option<String>) -> anyhow::Result<Arc<Config>> {
    let Some(label) = stored else {
        return Ok(Arc::clone(cfg));
    };
    if let Some(backend) = codemason_config::job_backend(&label) {
        return config_below_job(cfg, backend);
    }
    cfg.with_backend(&label).map(Arc::new).with_context(|| {
        format!(
            "this session runs tools on the backend `{label}`, which is not a usable \
             `backends` entry any more; restore the entry or choose another with /backend"
        )
    })
}

/// `config` with `descriptor` as its execution backend.
fn with_backend(config: &Config, descriptor: BackendConfig) -> Arc<Config> {
    let mut config = config.clone();
    config.execution_backend = Some(codemason_config::ExecutionBackend::Config(descriptor));
    Arc::new(config)
}

/// What to store with the session of a run whose job has `backend`, resolved to
/// `descriptor`, so that its sub-agents work there too (see [`job_backend`]).
///
/// An entry of kind `local` is stored as `local` and not by its id. So a stored
/// id always means a sandbox, also when its entry is edited later.
///
/// [`job_backend`]: codemason_config::job_backend
pub(crate) fn stored_label(backend: &str, descriptor: &BackendConfig) -> String {
    let label = match descriptor.kind_parsed() {
        Some(ExecutionBackendKind::Local) => ExecutionBackendKind::Local.as_str(),
        Some(_) | None => backend,
    };
    format!("{JOB_BACKEND_PREFIX}{label}")
}

/// `config` for a sub-agent of a job with the stored `backend`.
///
/// # Errors
///
/// Returns an error when the job was sandboxed and the config has changed since,
/// so that `backend` is not a sandbox any more.
pub(crate) fn config_below_job(config: &Config, backend: &str) -> anyhow::Result<Arc<Config>> {
    let descriptor = backend_descriptor(config, backend)?;
    let was_local = ExecutionBackendKind::from_label(backend) == Some(ExecutionBackendKind::Local);
    if !was_local && descriptor.kind_parsed() == Some(ExecutionBackendKind::Local) {
        anyhow::bail!("backend `{backend}` of the job is this computer now, not a sandbox");
    }
    Ok(with_backend(config, descriptor))
}

/// The `backend` of a job selects no usable execution backend.
#[derive(Debug, thiserror::Error)]
#[error(
    "backend `{0}` is not local, docker, podman, remote, kubernetes or the id of a usable \
     `backends` entry"
)]
pub struct UnknownBackend(String);

/// Resolve the descriptor for a job's backend from the main config (FR-033).
///
/// A kind or the id of a `backends` entry selects the entry `execution_backend`
/// would select ([`Config::backend_entry`]), so a `remote` run gets the URL/key
/// and a container run gets its image/workspace. A kind without an entry gives a
/// descriptor that names only the kind. A docker, podman or remote run then
/// fails to provision rather than falling back to the host (FR-031).
///
/// # Errors
///
/// Returns [`UnknownBackend`] when the label is neither a kind nor the id of an
/// entry with a known kind. Such a descriptor must never reach the session: a
/// config with it resolves to `local`, the host (FR-019).
pub fn backend_descriptor(config: &Config, label: &str) -> Result<BackendConfig, UnknownBackend> {
    let descriptor = config
        .backend_entry(label)
        .cloned()
        .unwrap_or_else(|| BackendConfig {
            id: label.to_string(),
            kind: label.to_string(),
            ..BackendConfig::default()
        });
    if descriptor.kind_parsed().is_none() {
        return Err(UnknownBackend(label.to_string()));
    }
    Ok(descriptor)
}

/// A session's backend override, removed when dropped.
///
/// A guard rather than a trailing call, so an aborted or panicked run cannot
/// leak the override for the process lifetime.
pub(crate) struct SessionBackendGuard {
    session_id: String,
}

impl SessionBackendGuard {
    /// Installs `descriptor` as the backend of `session_id`.
    pub(crate) fn install(session_id: &str, descriptor: BackendConfig) -> Self {
        register_session_backend(session_id, descriptor);
        Self {
            session_id: session_id.to_string(),
        }
    }
}

impl Drop for SessionBackendGuard {
    fn drop(&mut self) {
        clear_session_backend(&self.session_id);
    }
}
