//! The sandboxes on a host, joined with the sessions they belong to (spec
//! `k8sspec` sections 7.7 and 7.8).
//!
//! Depends on the session database.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use chrono::{DateTime, Utc};
use codemason_storage::storage::SessionPresence;

use super::{HostedSandbox, SandboxHost};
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

/// What a configured backend says about the cleanup of its sandboxes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CleanupLimits {
    /// How long a workspace is kept after its session ended.
    pub keep: Duration,
    /// How long a container may take to run at all.
    pub idle: Duration,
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
) -> anyhow::Result<Vec<SandboxRow>> {
    // Before the sessions: a session is stored before it gets a sandbox, so
    // that none made in between shows as unknown.
    let sandboxes = host.list().await?;
    let ids = sandboxes
        .iter()
        .filter(|sandbox| sandbox.installation == owner.installation)
        .map(|sandbox| sandbox.session_id.clone())
        .collect();
    let sessions = session_presence(owner.storage, ids).await?;
    sandboxes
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
        .collect()
}

/// Ends the container of `row` and keeps its workspace.
///
/// # Errors
///
/// Returns an error for a sandbox of another installation, and when the host
/// fails.
pub async fn stop_sandbox(host: &dyn SandboxHost, row: &SandboxRow) -> anyhow::Result<()> {
    refuse_others(row)?;
    host.stop(&row.sandbox).await
}

/// Removes the container and the workspace of `row`.
///
/// # Errors
///
/// Returns an error for a sandbox of another installation, when the workspace
/// has changed since it was listed, and when the host fails.
pub async fn delete_sandbox(host: &dyn SandboxHost, row: &SandboxRow) -> anyhow::Result<()> {
    refuse_others(row)?;
    let sandbox = &row.sandbox;
    host.delete(sandbox).await?;
    tracing::info!(
        sandbox = %sandbox.name,
        session_id = %sandbox.session_id,
        host = %host.target(),
        "deleted a sandbox and its workspace"
    );
    Ok(())
}

fn refuse_others(row: &SandboxRow) -> anyhow::Result<()> {
    match row.usage {
        SandboxUse::Open
        | SandboxUse::Archived
        | SandboxUse::Ended { .. }
        | SandboxUse::Unknown => Ok(()),
        SandboxUse::OtherInstallation => anyhow::bail!(
            "sandbox `{}` belongs to another codemason installation",
            row.sandbox.name
        ),
    }
}

/// What is stored of the sessions `ids` at this moment.
pub(super) async fn session_presence(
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
pub(super) fn presence_of(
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
