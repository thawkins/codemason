//! The sandboxes on a host, joined with the sessions they belong to (spec
//! `k8sspec` sections 7.7 and 7.8).
//!
//! Depends on the session database.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use chrono::{DateTime, Utc};
use codemason_config::{BackendConfig, Config};
use codemason_storage::storage::SessionPresence;

use super::{ChangeError, HostListing, HostedSandbox, Left, SandboxHost, host_access};
use crate::backend::registry::stable_id;
use crate::storage::Storage;

/// What the session of a sandbox is to this installation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxUse {
    /// The session is open.
    Open,
    /// The session is archived and can be restored.
    Archived,
    /// The session was deleted here.
    Ended {
        /// When the workspace may be deleted; `None` for never, because the
        /// backend that made it is not configured.
        delete_after: Option<DateTime<Utc>>,
    },
    /// This database never had the session, for example because it was copied or
    /// restored from a backup. Only a person may change the sandbox.
    Unknown,
    /// Another codemason installation made it. It is only shown.
    OtherInstallation,
}

/// A sandbox and what it is used for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxRow {
    /// The sandbox.
    pub sandbox: HostedSandbox,
    /// What it is used for.
    pub usage: SandboxUse,
}

/// The sandboxes on a host with their uses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inventory {
    /// Every sandbox that can be read, of every installation.
    pub rows: Vec<SandboxRow>,
    /// The names of those that cannot: see [`HostListing::unreadable`].
    pub unreadable: BTreeSet<String>,
}

/// What a configured backend says about the cleanup of its sandboxes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CleanupLimits {
    /// How long a workspace is kept after its session ended.
    pub keep: Duration,
    /// How long a container may take to run at all.
    pub idle: Duration,
}

/// A configured backend whose sandboxes live on another system.
#[derive(Clone)]
pub struct HostedBackend {
    /// The id that its sandboxes carry.
    pub id: String,
    /// Its entry in the config.
    pub descriptor: BackendConfig,
    /// Whether it is the backend that `config` selects.
    pub selected: bool,
}

/// The hosted backends of `config`: its entries, and the selected backend when
/// that is written out instead of naming one.
#[must_use]
pub fn hosted_backends(config: &Config) -> Vec<HostedBackend> {
    let selected = config.effective_backend_config();
    let is_selected = |entry: &BackendConfig| selected.is_some_and(|one| std::ptr::eq(one, entry));
    let written_out = selected.filter(|_| !config.backends.iter().any(is_selected));
    config
        .backends
        .iter()
        .chain(written_out)
        .filter(|descriptor| host_access(descriptor).is_some())
        .filter_map(|descriptor| {
            Some(HostedBackend {
                id: stable_id(descriptor, descriptor.kind_parsed()?),
                descriptor: descriptor.clone(),
                selected: is_selected(descriptor),
            })
        })
        .collect()
}

/// The limits of `backends` by their ids.
///
/// Nothing keeps two entries from having one id. Which of them made a sandbox
/// cannot be told then, so the longer limits hold.
#[must_use]
pub fn cleanup_limits(backends: &[HostedBackend]) -> HashMap<String, CleanupLimits> {
    let mut all = HashMap::<String, CleanupLimits>::new();
    for backend in backends {
        let limits = backend.descriptor.sandbox_limits().cloned();
        let limits = limits.unwrap_or_default();
        let (keep, idle) = (limits.keep_workspace(), limits.idle_timeout());
        all.entry(backend.id.clone())
            .and_modify(|known| {
                known.keep = known.keep.max(keep);
                known.idle = known.idle.max(idle);
            })
            .or_insert(CleanupLimits { keep, idle });
    }
    all
}

/// Whose sandboxes are looked after, and for how long.
#[derive(Clone, Copy)]
pub struct Owner<'a> {
    /// The database that tells which sessions exist.
    pub storage: &'a Arc<Storage>,
    /// The installation id of that database.
    pub installation: &'a str,
    /// The limits of every configured backend, by its id. They hold for the
    /// sandboxes that name it, on whichever host those are.
    pub limits: &'a HashMap<String, CleanupLimits>,
}

impl Owner<'_> {
    /// The limits for `sandbox`; `None` when its backend is not configured or it
    /// names none. A cleanup leaves it alone then.
    pub(super) fn limits_of(&self, sandbox: &HostedSandbox) -> Option<CleanupLimits> {
        self.limits.get(sandbox.backend_id.as_ref()?).copied()
    }
}

/// Every sandbox on `host`, of every installation, with its use at `now`.
///
/// # Errors
///
/// Returns an error when the host or the session database cannot be read.
pub async fn list_sandboxes(
    host: &dyn SandboxHost,
    owner: &Owner<'_>,
    now: DateTime<Utc>,
) -> anyhow::Result<Inventory> {
    // Before the sessions: a session is stored before it gets a sandbox, so
    // that none made in between shows as unknown.
    let HostListing {
        sandboxes,
        unreadable,
    } = host.list().await?;
    let ids = sandboxes
        .iter()
        .filter(|sandbox| sandbox.installation == owner.installation)
        .map(|sandbox| sandbox.session_id.clone())
        .collect();
    let sessions = session_presence(owner.storage, ids).await?;
    let rows = sandboxes
        .into_iter()
        .map(|sandbox| {
            let usage = if sandbox.installation == owner.installation {
                match presence_of(&sessions, &sandbox)? {
                    SessionPresence::Open => SandboxUse::Open,
                    SessionPresence::Archived => SandboxUse::Archived,
                    SessionPresence::Deleted => SandboxUse::Ended {
                        delete_after: owner
                            .limits_of(&sandbox)
                            .map(|limits| later(sandbox.ended_at.unwrap_or(now), limits.keep)),
                    },
                    SessionPresence::Unknown => SandboxUse::Unknown,
                }
            } else {
                SandboxUse::OtherInstallation
            };
            Ok(SandboxRow { sandbox, usage })
        })
        .collect::<anyhow::Result<_>>()?;
    Ok(Inventory { rows, unreadable })
}

/// Ends the container of `row` and keeps its workspace.
///
/// # Errors
///
/// Returns an error for a sandbox of another installation, and when the host
/// fails.
pub async fn stop_sandbox(host: &dyn SandboxHost, row: &SandboxRow) -> Result<(), ChangeError> {
    refuse_others(row)?;
    host.stop(&row.sandbox).await
}

/// Removes the container of `row`, for which no workspace was listed.
///
/// # Errors
///
/// Returns an error, and removes nothing, for a sandbox of another installation
/// and unless the host denies that there is a workspace; also when the host fails.
pub async fn remove_lone_container(
    host: &dyn SandboxHost,
    row: &SandboxRow,
) -> Result<(), ChangeError> {
    refuse_others(row)?;
    refuse_workspace(host, &row.sandbox).await?;
    host.stop(&row.sandbox).await
}

/// Fails unless the workspace of `sandbox` is surely gone.
async fn refuse_workspace(
    host: &dyn SandboxHost,
    sandbox: &HostedSandbox,
) -> Result<(), ChangeError> {
    let cause = match host.workspace_exists(sandbox).await {
        Ok(false) => return Ok(()),
        Ok(true) => anyhow::anyhow!(
            "a workspace of this name is still there, but codemason cannot read it as its own; \
             nothing was removed"
        ),
        Err(error) => error.context("cannot tell whether its workspace is gone"),
    };
    Err(ChangeError::unchanged(cause))
}

/// Removes the container and the workspace of `row`.
///
/// # Errors
///
/// Returns an error for a sandbox of another installation, when the workspace
/// has changed since it was listed, and when the host fails. The workspace can be
/// deleted all the same: see [`ChangeError::left`].
pub async fn delete_sandbox(host: &dyn SandboxHost, row: &SandboxRow) -> Result<(), ChangeError> {
    refuse_others(row)?;
    let sandbox = &row.sandbox;
    if !sandbox.has_workspace {
        refuse_workspace(host, sandbox).await?;
    }
    let deleted = host.delete(sandbox).await;
    let container_left = matches!(&deleted, Err(error) if error.left == Left::Container);
    if deleted.is_ok() || container_left {
        tracing::info!(
            sandbox = %sandbox.name,
            session_id = %sandbox.session_id,
            host = %host.target(),
            container_left,
            "deleted a sandbox"
        );
    }
    deleted
}

fn refuse_others(row: &SandboxRow) -> Result<(), ChangeError> {
    match row.usage {
        SandboxUse::Open
        | SandboxUse::Archived
        | SandboxUse::Ended { .. }
        | SandboxUse::Unknown => Ok(()),
        SandboxUse::OtherInstallation => Err(ChangeError::unchanged(anyhow::anyhow!(
            "sandbox `{}` belongs to another codemason installation",
            row.sandbox.name
        ))),
    }
}

/// Whether the session of `row` is still what it was when `row` was listed. Ask
/// right before a change, because changing others may have taken a while.
///
/// # Errors
///
/// Returns an error when the session database cannot be read.
pub async fn still_used_as_listed(
    storage: &Arc<Storage>,
    row: &SandboxRow,
) -> anyhow::Result<bool> {
    let id = row.sandbox.session_id.clone();
    let sessions = session_presence(storage, vec![id]).await?;
    Ok(match presence_of(&sessions, &row.sandbox)? {
        SessionPresence::Open => row.usage == SandboxUse::Open,
        SessionPresence::Archived => row.usage == SandboxUse::Archived,
        SessionPresence::Deleted => matches!(row.usage, SandboxUse::Ended { .. }),
        SessionPresence::Unknown => row.usage == SandboxUse::Unknown,
    })
}

/// What is stored of the sessions `ids` at this moment.
async fn session_presence(
    storage: &Arc<Storage>,
    ids: Vec<String>,
) -> anyhow::Result<HashMap<String, SessionPresence>> {
    let storage = Arc::clone(storage);
    tokio::task::spawn_blocking(move || storage.session_presence(&ids))
        .await
        .map_err(anyhow::Error::from)
        .flatten()
        .context("cannot read the session database")
}

/// The session of `sandbox` in `sessions`. No answer is an error, never a
/// session that was deleted.
fn presence_of(
    sessions: &HashMap<String, SessionPresence>,
    sandbox: &HostedSandbox,
) -> anyhow::Result<SessionPresence> {
    sessions
        .get(&sandbox.session_id)
        .copied()
        .with_context(|| format!("no answer about session `{}`", sandbox.session_id))
}

/// `wait` after `at`, or the last date there is.
pub(super) fn later(at: DateTime<Utc>, wait: Duration) -> DateTime<Utc> {
    chrono::Duration::from_std(wait)
        .ok()
        .and_then(|wait| at.checked_add_signed(wait))
        .unwrap_or(DateTime::<Utc>::MAX_UTC)
}
