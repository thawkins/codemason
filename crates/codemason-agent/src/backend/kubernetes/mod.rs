//! The Kubernetes sandbox backend (spec `k8sspec`): one pod, one workspace
//! volume and one secret per session.
//!
//! [`KubernetesBackend`] starts them on a session's first tool call and runs
//! every call of the session, and of its sub-agents, in that pod. Which tools
//! run and how is shared with the other sandboxes in [`super::sandbox`]. No
//! failure ever runs a tool on the host. Depends on `kube`, `k8s-openapi` and
//! `tokio`.

mod api;
mod errors;
#[doc(hidden)]
pub mod fake;
mod manifest;

pub use api::{ClusterApi, ClusterError, check_config, connect, exit_code};
#[doc(hidden)]
pub use api::{client_config, exchange};
pub use manifest::{SandboxSpec, pod, secret, selector, spec_hash, volume};

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use k8s_openapi::api::core::v1::Pod;
use parking_lot::Mutex;
use tokio::time::Instant;

use codemason_config::{BackendConfig, ExecutionBackendKind, KubernetesBackendConfig};

use self::errors::message_text;
use self::manifest::{ENDED_AT_ANNOTATION, HASH_ANNOTATION};
use super::container::{container_image, container_workspace};
use super::hosted::lease::POD_LEASE;
use super::hosted::object_name;
use super::registry::stable_id;
use super::secrets::resolve_secret_names;
use super::{
    BackendError, BackendErrorKind, BackendToolCall, ExecutionBackend, ResolvedSecret, Sandbox,
    SandboxCommand, SandboxOutput, SecretResolver, credential_names, execute_in_sandbox,
};
use crate::storage::Storage;
use crate::tool::ToolOutput;

/// How long the old pod may take to go and the new one to run, together.
const START_LIMIT: Duration = Duration::from_secs(300);

/// How often a pod is looked at while waiting for it.
const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// How long a failed start is repeated to its session without a new attempt.
const FAILURE_REPLAY: Duration = Duration::from_secs(60);

/// How long the image may fail to pull before that is final. A registry can
/// fail for a moment.
const PULL_LIMIT: Duration = Duration::from_secs(30);

/// Makes the client of the cluster, in tests.
type Connector = Box<dyn Fn() -> Result<Arc<dyn ClusterApi>, ClusterError> + Send + Sync>;

/// Why a sandbox did not start.
#[derive(Debug, thiserror::Error)]
enum StartError {
    /// A call to the cluster failed.
    #[error("{0}")]
    Cluster(#[from] ClusterError),
    /// Anything else, such as a pod that does not run.
    #[error("{0}")]
    Other(String),
}

/// What is known of one root session's pod.
#[derive(Default)]
struct Slot {
    /// UID of the pod that was last seen running.
    pod_uid: Option<String>,
    /// When the last start failed, and why.
    failure: Option<(Instant, String)>,
}

/// The `kubernetes` execution backend: runs a session's tools in its own pod.
pub struct KubernetesBackend {
    /// Id of the configured backend, part of every object's name.
    backend_id: String,
    /// The backend's display name, for a missing credential.
    owner: String,
    /// The container image; `None` when none is configured.
    image: Option<String>,
    /// Mount point of the workspace.
    workspace: String,
    /// Names of the credentials to inject.
    credential_names: Vec<String>,
    /// The `kubernetes` block.
    settings: KubernetesBackendConfig,
    /// This codemason installation's id.
    installation: String,
    /// The session database, which tells the root of a sub-agent's session.
    storage: Option<Arc<Storage>>,
    /// Where credential values come from.
    resolver: Arc<dyn SecretResolver>,
    /// Replaces [`connect`] in tests.
    connector: Option<Connector>,
    /// The client, once connected. Held while connecting, so that parallel
    /// calls start one login program.
    client: tokio::sync::Mutex<Option<Arc<dyn ClusterApi>>>,
    /// One slot per root session. A slot stays locked while its pod starts, so
    /// parallel calls start one pod and other sessions do not wait.
    slots: Mutex<HashMap<String, Arc<tokio::sync::Mutex<Slot>>>>,
}

impl KubernetesBackend {
    /// Builds the backend for `descriptor`. Nothing is contacted before the
    /// first tool call.
    ///
    /// `installation` is this codemason installation's id. Without `storage`
    /// every call fails, because a sub-agent's root session is unknown.
    /// Credential values are read from `resolver` when a pod starts.
    #[must_use]
    pub fn new(
        descriptor: &BackendConfig,
        installation: String,
        storage: Option<Arc<Storage>>,
        resolver: Arc<dyn SecretResolver>,
    ) -> Self {
        Self {
            backend_id: stable_id(descriptor, ExecutionBackendKind::Kubernetes),
            owner: descriptor.display_name().to_string(),
            image: container_image(descriptor),
            workspace: container_workspace(descriptor),
            credential_names: credential_names(descriptor),
            settings: descriptor.kubernetes.clone().unwrap_or_default(),
            installation,
            storage,
            resolver,
            connector: None,
            client: tokio::sync::Mutex::default(),
            slots: Mutex::default(),
        }
    }

    /// Uses `cluster` instead of the configured one.
    #[doc(hidden)]
    #[must_use]
    pub fn with_cluster(self, cluster: Arc<dyn ClusterApi>) -> Self {
        self.with_connector(move || Ok(Arc::clone(&cluster)))
    }

    /// Calls `connector` whenever the backend would connect to the cluster.
    #[doc(hidden)]
    #[must_use]
    pub fn with_connector(
        mut self,
        connector: impl Fn() -> Result<Arc<dyn ClusterApi>, ClusterError> + Send + Sync + 'static,
    ) -> Self {
        self.connector = Some(Box::new(connector));
        self
    }

    /// The name of the objects of `root`'s sandbox.
    fn object_name(&self, root: &str) -> String {
        object_name(&self.installation, &self.backend_id, root)
    }

    /// The session at the top of `session_id`'s parents, whose pod it uses.
    async fn root_session(&self, session_id: &str) -> Result<String, BackendError> {
        let Some(storage) = self.storage.clone() else {
            return Err(start_failure("there is no session database"));
        };
        let id = session_id.to_string();
        tokio::task::spawn_blocking(move || storage.root_session_id(&id))
            .await
            .map_err(anyhow::Error::from)
            .flatten()
            .map_err(|error| start_failure(&format!("the session database failed: {error}")))
    }

    /// The client of the cluster, connecting when there is none.
    async fn cluster(&self) -> Result<Arc<dyn ClusterApi>, ClusterError> {
        let mut client = self.client.lock().await;
        if let Some(cluster) = &*client {
            return Ok(Arc::clone(cluster));
        }
        let cluster = match &self.connector {
            Some(connector) => connector()?,
            None => connect(&self.settings).await?,
        };
        *client = Some(Arc::clone(&cluster));
        Ok(cluster)
    }

    /// Makes the next call connect again, unless another one already did.
    async fn forget(&self, cluster: &Arc<dyn ClusterApi>) {
        let mut client = self.client.lock().await;
        if client.as_ref().is_some_and(|c| Arc::ptr_eq(c, cluster)) {
            *client = None;
        }
    }

    /// The UID of `root`'s running pod, starting it when needed.
    ///
    /// A pod seen running is trusted without asking the cluster, except when it
    /// is `stale`: the UID of a pod that did not start a command.
    async fn ready_pod(&self, root: &str, stale: Option<&str>) -> Result<String, BackendError> {
        let slot = Arc::clone(self.slots.lock().entry(root.to_string()).or_default());
        let mut slot = slot.lock().await;
        if let Some(uid) = &slot.pod_uid
            && stale != Some(uid.as_str())
        {
            return Ok(uid.clone());
        }
        if let Some((failed_at, reason)) = &slot.failure
            && failed_at.elapsed() < FAILURE_REPLAY
        {
            return Err(start_failure(reason));
        }
        *slot = Slot::default();
        match self.start(root).await {
            Ok(uid) => {
                slot.pod_uid = Some(uid.clone());
                Ok(uid)
            }
            Err(error) => {
                let reason = error.to_string();
                let failure = start_failure(&reason);
                slot.failure = Some((Instant::now(), reason));
                Err(failure)
            }
        }
    }

    /// Resolves what the sandbox of `root` needs, then starts it.
    async fn start(&self, root: &str) -> Result<String, StartError> {
        let image = self.image.clone().ok_or_else(|| {
            StartError::Other("the backend has no `image` configured".to_string())
        })?;
        let spec = SandboxSpec {
            installation: self.installation.clone(),
            backend_id: self.backend_id.clone(),
            session_id: root.to_string(),
            image,
            workspace: self.workspace.clone(),
            credential_names: self.credential_names.clone(),
            cluster: self.settings.clone(),
        };
        let (names, owner) = (self.credential_names.clone(), self.owner.clone());
        let resolver = Arc::clone(&self.resolver);
        let secrets = tokio::task::spawn_blocking(move || {
            resolve_secret_names(&names, &owner, resolver.as_ref())
        })
        .await
        .map_err(anyhow::Error::from)
        .flatten()
        .map_err(|error| StartError::Other(error.to_string()))?;

        let cluster = self.cluster().await?;
        let name = self.object_name(root);
        let started = start_pod(cluster.as_ref(), &name, &spec, &secrets).await;
        // `kube` never renews a client certificate from a login program, and a
        // token renewal gets less time than a login needs.
        if let Err(StartError::Cluster(ClusterError::Denied(_) | ClusterError::Timeout(_))) =
            &started
        {
            self.forget(&cluster).await;
        }
        started
    }

    /// Runs `command` in the pod of `root`, and once more in a pod that is
    /// checked again, or new, when it certainly never began.
    async fn run(&self, root: &str, command: SandboxCommand<'_>) -> anyhow::Result<SandboxOutput> {
        let name = self.object_name(root);
        let uid = self.ready_pod(root, None).await?;
        let cluster = self.cluster().await.map_err(|error| run_failure(&error))?;
        let mut result = cluster.exec(&name, command).await;
        if let Err(ClusterError::NotStarted(reason)) = &result {
            tracing::info!(pod = %name, %reason, "command not started; checking the pod");
            // This keeps a pod that still runs: after a short loss of the
            // connection, deleting it would end the other commands in it.
            self.ready_pod(root, Some(&uid)).await?;
            let cluster = self.cluster().await.map_err(|error| run_failure(&error))?;
            result = cluster.exec(&name, command).await;
        }
        result.map_err(|error| run_failure(&error).into())
    }
}

#[async_trait]
impl ExecutionBackend for KubernetesBackend {
    fn kind(&self) -> ExecutionBackendKind {
        ExecutionBackendKind::Kubernetes
    }

    async fn execute_tool(&self, call: BackendToolCall<'_>) -> anyhow::Result<ToolOutput> {
        execute_in_sandbox(self, call).await
    }
}

#[async_trait]
impl Sandbox for KubernetesBackend {
    fn kind(&self) -> ExecutionBackendKind {
        ExecutionBackendKind::Kubernetes
    }

    fn workspace(&self) -> &str {
        &self.workspace
    }

    async fn ensure_ready(&self, session_id: &str) -> Result<String, BackendError> {
        let root = self.root_session(session_id).await?;
        self.ready_pod(&root, None).await?;
        Ok(self.object_name(&root))
    }

    async fn exec(
        &self,
        session_id: &str,
        command: SandboxCommand<'_>,
    ) -> anyhow::Result<SandboxOutput> {
        let root = self.root_session(session_id).await?;
        let idle = self.settings.limits.idle_timeout();
        let script = POD_LEASE.hold(command.script, command.timeout.saturating_add(idle));
        let command = SandboxCommand {
            script: &script,
            ..command
        };
        self.run(&root, command).await
    }
}

/// The error of a call whose sandbox did not start.
fn start_failure(reason: &str) -> BackendError {
    BackendError::new(
        ExecutionBackendKind::Kubernetes,
        BackendErrorKind::Provision,
        format!("the sandbox did not start: {reason}. The tool was not executed on the host."),
    )
}

/// The error of a command that gave no result.
fn run_failure(error: &ClusterError) -> BackendError {
    let message = match error {
        ClusterError::OutcomeUnknown(_) | ClusterError::Timeout(_) => {
            format!("{error}. The command may have run, so it was not repeated.")
        }
        ClusterError::Config(_)
        | ClusterError::Unreachable(_)
        | ClusterError::Denied(_)
        | ClusterError::Rejected(_)
        | ClusterError::NotStarted(_)
        | ClusterError::TooLong => error.to_string(),
    };
    BackendError::new(
        ExecutionBackendKind::Kubernetes,
        BackendErrorKind::Protocol,
        message,
    )
}

/// Brings up the objects called `name` (spec 7.4, steps 3 to 6) and returns the
/// UID of the running pod.
async fn start_pod(
    cluster: &dyn ClusterApi,
    name: &str,
    spec: &SandboxSpec,
    secrets: &[ResolvedSecret],
) -> Result<String, StartError> {
    let deadline = Instant::now() + START_LIMIT;
    // Its storage may not be made before a pod uses it, so nothing waits here.
    match cluster.volume(name).await? {
        None => cluster.create_volume(&volume(spec)).await?,
        Some(claim) if claim.metadata.deletion_timestamp.is_some() => {
            let reason = "its old workspace is still being deleted";
            return Err(StartError::Other(reason.to_string()));
        }
        Some(claim) => {
            let annotations = claim.metadata.annotations.unwrap_or_default();
            if annotations.contains_key(ENDED_AT_ANNOTATION) {
                cluster.set_ended_at(name, None).await?;
            }
        }
    }

    let wanted = pod(spec);
    if let Some(old) = cluster.pod(name).await? {
        let uid = uid_of(&old)?;
        if is_running(&old, &wanted) && has_values(cluster, name, spec, secrets).await? {
            return Ok(uid);
        }
        cluster.delete_pod(name, &uid).await?;
    }
    wait_until_gone(cluster, name, !secrets.is_empty(), deadline).await?;

    let uid = uid_of(&cluster.create_pod(&wanted).await?)?;
    if !secrets.is_empty()
        && let Err(error) = cluster.create_secret(&secret(spec, &uid, secrets)).await
    {
        if let Err(left) = cluster.delete_pod(name, &uid).await {
            tracing::warn!(pod = %name, error = %left, "a pod without its secret was not deleted");
        }
        return Err(error.into());
    }
    wait_until_running(cluster, name, &uid, deadline).await?;
    tracing::info!(pod = %name, credentials = secrets.len(), "sandbox pod started");
    Ok(uid)
}

fn uid_of(pod: &Pod) -> Result<String, StartError> {
    let uid = pod.metadata.uid.clone();
    uid.ok_or_else(|| StartError::Other("the cluster returned a pod without a UID".to_string()))
}

/// Whether `pod` runs, is not being deleted, and was made like `wanted`.
fn is_running(pod: &Pod, wanted: &Pod) -> bool {
    let hash = |pod: &Pod| {
        let annotations = pod.metadata.annotations.as_ref()?;
        annotations.get(HASH_ANNOTATION).cloned()
    };
    pod.metadata.deletion_timestamp.is_none()
        && matches!(progress(pod), Progress::Running)
        && hash(pod) == hash(wanted)
}

/// Whether the pod was started with the values in `secrets`.
async fn has_values(
    cluster: &dyn ClusterApi,
    name: &str,
    spec: &SandboxSpec,
    secrets: &[ResolvedSecret],
) -> Result<bool, StartError> {
    if secrets.is_empty() {
        return Ok(true);
    }
    let wanted = secret(spec, "", secrets).data;
    let found = cluster.secret(name).await?;
    Ok(found.is_some_and(|found| found.data == wanted))
}

/// Waits until no pod is called `name`, and no secret when one is needed: the
/// cluster removes it some time after the pod that owns it.
async fn wait_until_gone(
    cluster: &dyn ClusterApi,
    name: &str,
    with_secret: bool,
    deadline: Instant,
) -> Result<(), StartError> {
    loop {
        let left = if cluster.pod(name).await?.is_some() {
            "pod"
        } else if with_secret && cluster.secret(name).await?.is_some() {
            "secret"
        } else {
            return Ok(());
        };
        if Instant::now() >= deadline {
            let limit = START_LIMIT.as_secs();
            let reason = format!("the old {left} was not removed within {limit} s");
            return Err(StartError::Other(reason));
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Waits until the pod with `uid` runs. Fails at once when it never will.
async fn wait_until_running(
    cluster: &dyn ClusterApi,
    name: &str,
    uid: &str,
    deadline: Instant,
) -> Result<(), StartError> {
    let mut pull_failing = None;
    loop {
        let pod = cluster.pod(name).await?;
        let Some(pod) = pod.filter(|pod| pod.metadata.uid.as_deref() == Some(uid)) else {
            return Err(StartError::Other("its pod was deleted".to_string()));
        };
        let reason = match progress(&pod) {
            Progress::Running => return Ok(()),
            Progress::Failed(reason) => return Err(StartError::Other(reason)),
            Progress::PullFailing(reason) => {
                let since = *pull_failing.get_or_insert_with(Instant::now);
                if since.elapsed() >= PULL_LIMIT {
                    return Err(StartError::Other(reason));
                }
                reason
            }
            Progress::Waiting(reason) => {
                pull_failing = None;
                reason
            }
        };
        if Instant::now() >= deadline {
            let limit = START_LIMIT.as_secs();
            let reason = format!("its pod did not run within {limit} s: {reason}");
            return Err(StartError::Other(reason));
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// How far a pod is, with the cluster's reason where it does not run.
enum Progress {
    /// Its container was started.
    Running,
    /// It will never run.
    Failed(String),
    /// Its image cannot be pulled at the moment.
    PullFailing(String),
    /// It may still run.
    Waiting(String),
}

/// Reads the status of `pod`.
fn progress(pod: &Pod) -> Progress {
    let status = pod.status.clone().unwrap_or_default();
    let states = status.container_statuses.unwrap_or_default();
    let state = states
        .into_iter()
        .next()
        .and_then(|container| container.state);
    let state = state.unwrap_or_default();
    match status.phase.as_deref() {
        Some("Running") => return Progress::Running,
        Some("Succeeded" | "Failed") => {
            let (reason, message) = match state.terminated {
                Some(end) => (end.reason, end.message),
                None => (status.reason, status.message),
            };
            return Progress::Failed(format!("its pod ended: {}", reason_text(reason, message)));
        }
        _ => {}
    }
    if let Some(waiting) = state.waiting {
        let reason = waiting.reason.clone().unwrap_or_default();
        let text = reason_text(waiting.reason, waiting.message);
        return match reason.as_str() {
            "InvalidImageName" | "CreateContainerError" => Progress::Failed(text),
            "ErrImagePull" | "ImagePullBackOff" => Progress::PullFailing(text),
            // Also `CreateContainerConfigError`: the secret comes after the pod.
            _ => Progress::Waiting(text),
        };
    }
    let conditions = status.conditions.unwrap_or_default();
    let unmet = conditions
        .into_iter()
        .find(|condition| condition.type_ == "PodScheduled" && condition.status == "False");
    Progress::Waiting(match unmet {
        Some(condition) => reason_text(condition.reason, condition.message),
        None => "no reason given".to_string(),
    })
}

/// The cluster's own `reason` and `message`, short and without credentials.
fn reason_text(reason: Option<String>, message: Option<String>) -> String {
    let parts = [reason, message].into_iter().flatten();
    let parts: Vec<String> = parts.filter(|part| !part.is_empty()).collect();
    if parts.is_empty() {
        return "no reason given".to_string();
    }
    message_text(&parts.join(": "), "", 0)
}
