//! What the hosted sandbox backends share: those whose containers live on
//! another system (spec `k8sspec`).
//!
//! A [`SandboxHost`] is the system the containers live on. It is all that the
//! [`inventory`] and the [`janitor`] know of one. Depends on `sha2` and `hex`.

pub mod inventory;
pub mod janitor;
pub mod lease;

use std::collections::BTreeSet;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use codemason_config::{BackendConfig, ExecutionBackendKind};
use sha2::{Digest as _, Sha256};

use super::SecretResolver;
use super::kubernetes::KubernetesAccess;

/// How far the container of a sandbox is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxState {
    /// It has not run yet.
    Starting,
    /// It runs.
    Running,
    /// It ran and has ended, or only the workspace is left.
    Stopped,
    /// It has never run, for this reason.
    Failed(String),
}

/// One session's sandbox, as its host reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedSandbox {
    /// The name of its objects on the host.
    pub name: String,
    /// The codemason installation that made it; empty when unknown.
    pub installation: String,
    /// The root session it belongs to.
    pub session_id: String,
    /// The configured backend that made it, whose limits apply to it; `None`
    /// when it does not say.
    pub backend_id: Option<String>,
    /// How far its container is.
    pub state: SandboxState,
    /// Whether there is a container to stop. False once only a workspace is
    /// left, and for a machine that is shut down.
    pub has_container: bool,
    /// Whether a workspace was listed. A container that has lost its own only
    /// runs on until the files are gone, so a cleanup removes it, but not before
    /// [`SandboxHost::workspace_exists`] has denied that there is one.
    pub has_workspace: bool,
    /// When the container was made, or without one the workspace. A workspace
    /// can be much older than the container that starts on it.
    pub created: Option<DateTime<Utc>>,
    /// When a cleanup first saw that the session had been deleted. `None` also
    /// for a record that cannot be right, because the workspace is newer.
    pub ended_at: Option<DateTime<Utc>>,
    /// The size of the workspace; `None` when there is none or it is unknown.
    pub workspace_size: Option<String>,
    /// What the host checks again before a change, so that it changes nothing
    /// but what it listed. Only the host can read it.
    pub guard: String,
}

/// What a host has.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostListing {
    /// Every sandbox that can be read, of every installation.
    pub sandboxes: Vec<HostedSandbox>,
    /// The names of those that cannot be read. They are still there, so none of them
    /// may be called gone, and nothing may touch them.
    pub unreadable: BTreeSet<String>,
}

/// A system that sandboxes live on, as the user's login sees it.
///
/// Every change names a [`HostedSandbox`] from [`SandboxHost::list`]. It fails or
/// does nothing when another object has taken the name since.
#[async_trait]
pub trait SandboxHost: Send + Sync {
    /// What to call it, such as "Kubernetes: dev / codemason".
    fn target(&self) -> String;

    /// The permissions that codemason needs there and the user lacks.
    async fn missing_permissions(&self) -> anyhow::Result<Vec<String>>;

    /// Every codemason sandbox, of every installation. One of which any part cannot
    /// be read is only named, in [`HostListing::unreadable`].
    ///
    /// # Errors
    ///
    /// Returns [`LoginRefused`] or [`LoginUnanswered`] when the login failed,
    /// here and below.
    async fn list(&self) -> anyhow::Result<HostListing>;

    /// Whether there is a workspace with the name of `sandbox` that is not being
    /// deleted, whoever made it. It asks for the name, because a list leaves out
    /// what does not say that it is codemason's.
    async fn workspace_exists(&self, sandbox: &HostedSandbox) -> anyhow::Result<bool>;

    /// Ends the container and keeps the workspace.
    async fn stop(&self, sandbox: &HostedSandbox) -> Result<(), ChangeError>;

    /// Removes the container and the workspace. Fails with [`SandboxChanged`]
    /// when the workspace has changed since it was listed, because it may be in
    /// use again.
    async fn delete(&self, sandbox: &HostedSandbox) -> Result<(), ChangeError>;

    /// Records when the session ended, or removes that record. Does nothing when
    /// there is no workspace. Fails with [`SandboxChanged`] when the workspace has
    /// changed since it was listed.
    async fn set_ended_at(
        &self,
        sandbox: &HostedSandbox,
        at: Option<DateTime<Utc>>,
    ) -> anyhow::Result<()>;
}

/// How a stop or delete that failed left the sandbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Left {
    /// As it was.
    #[error("nothing was changed")]
    Unchanged,
    /// Without its workspace, whose files are lost.
    #[error("its workspace is deleted, but its container may still be there")]
    Container,
    /// Nobody can tell: the request was sent and has no clear answer.
    #[error("it is not known whether that was done")]
    Unknown,
}

/// A stop or delete that failed.
#[derive(Debug)]
pub struct ChangeError {
    /// What it did all the same.
    pub left: Left,
    /// Why it failed. It can be one of the errors below.
    pub cause: anyhow::Error,
}

impl ChangeError {
    /// A failure that changed nothing for certain.
    #[must_use]
    pub fn unchanged(cause: impl Into<anyhow::Error>) -> Self {
        Self {
            left: Left::Unchanged,
            cause: cause.into(),
        }
    }

    /// The cause, which also says how the sandbox was left if it was changed.
    #[must_use]
    pub fn into_error(self) -> anyhow::Error {
        match self.left {
            Left::Unchanged => self.cause,
            left @ (Left::Container | Left::Unknown) => self.cause.context(left),
        }
    }
}

/// The host refused the login or a permission. The cleanup does not try again
/// soon, because each attempt may open a browser.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct LoginRefused(pub String);

/// No answer in time where a login may have waited for the user. The host may
/// also just be slow, so the cleanup takes only two in a row for a failed login.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct LoginUnanswered(pub String);

/// The host cannot be reached or gave no answer, and no login can be to blame.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct HostUnreachable(pub String);

/// The sandbox is gone or in use again, so nothing was done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("it has changed since it was listed")]
pub struct SandboxChanged;

/// How one kind of host is found and reached.
#[async_trait]
pub(in crate::backend) trait HostAccess: Sync {
    /// A text that is the same for two descriptors with the same sandboxes. Reads
    /// files only.
    fn place(&self, descriptor: &BackendConfig) -> anyhow::Result<String>;

    /// Logs in.
    async fn connect(
        &self,
        descriptor: &BackendConfig,
        resolver: &dyn SecretResolver,
    ) -> anyhow::Result<Arc<dyn SandboxHost>>;
}

/// The hosts there are; `None` for a backend that has none.
fn host_access(descriptor: &BackendConfig) -> Option<&'static dyn HostAccess> {
    host_of(descriptor.kind_parsed()?)
}

fn host_of(kind: ExecutionBackendKind) -> Option<&'static dyn HostAccess> {
    match kind {
        ExecutionBackendKind::Local
        | ExecutionBackendKind::Docker
        | ExecutionBackendKind::Podman
        | ExecutionBackendKind::Remote => None,
        ExecutionBackendKind::Kubernetes => Some(&KubernetesAccess),
    }
}

/// The kinds of backend whose sandboxes live on another system.
#[must_use]
pub fn hosted_kinds() -> Vec<ExecutionBackendKind> {
    [
        ExecutionBackendKind::Local,
        ExecutionBackendKind::Docker,
        ExecutionBackendKind::Podman,
        ExecutionBackendKind::Remote,
        ExecutionBackendKind::Kubernetes,
    ]
    .into_iter()
    .filter(|kind| host_of(*kind).is_some())
    .collect()
}

/// Connects to the system that the sandboxes of `descriptor` live on. This can
/// start a login program. `resolver` gives the credentials the login names.
///
/// # Errors
///
/// Returns [`LoginRefused`] or [`LoginUnanswered`] when the login failed, and
/// another error when `descriptor` has no such system or cannot be used.
pub async fn connect_host(
    descriptor: &BackendConfig,
    resolver: &dyn SecretResolver,
) -> anyhow::Result<Arc<dyn SandboxHost>> {
    let Some(access) = host_access(descriptor) else {
        anyhow::bail!("backend `{}` has no hosted sandboxes", descriptor.id);
    };
    access.connect(descriptor, resolver).await
}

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
