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
mod host;
mod manifest;
mod start;

pub use api::{
    ClusterApi, ClusterError, OPTIONAL_PERMISSION, PodEvent, check_config, connect, exit_code,
};
#[doc(hidden)]
pub use api::{client_config, exchange};
pub(super) use host::KubernetesAccess;
pub use host::KubernetesHost;
pub use manifest::{SandboxSpec, pod, secret, selector, spec_hash, volume};

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use parking_lot::Mutex;
use tokio::time::Instant;

use codemason_config::{BackendConfig, ExecutionBackendKind, KubernetesBackendConfig};

use self::start::{ANSWER_LIMIT, POLL_INTERVAL, StartError, is_running, start_pod};
use super::container::{container_image, container_workspace};
use super::hosted::lease::POD_LEASE;
use super::hosted::object_name;
use super::registry::stable_id;
use super::secrets::resolve_secret_names;
use super::{
    BackendError, BackendErrorKind, BackendToolCall, ExecutionBackend, ResolvedSecret, Sandbox,
    SandboxCommand, SandboxOutput, SecretResolver, check_call, credential_names,
    execute_in_sandbox,
};
use crate::storage::Storage;
use crate::tool::ToolOutput;

/// How long a failed start is repeated to its session without a new attempt.
const FAILURE_REPLAY: Duration = Duration::from_secs(60);

/// How long a pod seen running is taken to run. It spares the cluster a request
/// for every call of a burst. A pod that was idle has not been seen for longer.
const SEEN_RECENTLY: Duration = Duration::from_secs(5);

/// Makes the client of the cluster, in tests.
type Connector = Box<dyn Fn() -> Result<Arc<dyn ClusterApi>, ClusterError> + Send + Sync>;

/// The client of the cluster, once connected.
type Client = Arc<tokio::sync::Mutex<Option<Arc<dyn ClusterApi>>>>;

/// What is known of one root session's pod.
#[derive(Default)]
struct Slot {
    /// UID of the pod that was last seen running.
    pod_uid: Option<String>,
    /// When it was seen running.
    seen_at: Option<Instant>,
    /// When the last look at it ended, unless the login was refused.
    looked_at: Option<Instant>,
    /// When the last start failed, and why.
    failure: Option<(Instant, String)>,
}

impl Slot {
    /// Records how a start ended.
    fn record(&mut self, started: Result<String, StartError>) -> Result<String, BackendError> {
        match started {
            Ok(uid) => {
                self.pod_uid = Some(uid.clone());
                self.seen_at = Some(Instant::now());
                Ok(uid)
            }
            Err(error) => {
                let reason = error.to_string();
                let failure = start_failure(&reason);
                self.failure = Some((Instant::now(), reason));
                Err(failure)
            }
        }
    }
}

/// What a caller of [`KubernetesBackend::ready_pod`] makes of the pod that was
/// last seen running.
#[derive(Clone, Copy)]
enum Known<'a> {
    /// It is used as it is.
    Trusted,
    /// The cluster is asked whether it still runs.
    Checked,
    /// It is not used if it has this UID: a command did not start in it.
    Except(&'a str),
}

/// All a pod is started from.
struct Prepared {
    cluster: Arc<dyn ClusterApi>,
    spec: SandboxSpec,
    secrets: Vec<ResolvedSecret>,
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
    /// Held while connecting, so that parallel calls start one login program.
    client: Client,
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
            client: Client::default(),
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

    /// The UID of `root`'s running pod, starting it when needed.
    ///
    /// `known` says whether the pod last seen running is good enough. Only a
    /// `Checked` caller holds none of the tool slots that all sessions share, so
    /// only its start waits for a cluster that does not answer.
    ///
    /// The start goes on when this future is dropped, because it must make the
    /// secret of its pod or delete the pod. It holds the slot, so the next call
    /// waits for it.
    async fn ready_pod(&self, root: &str, known: Known<'_>) -> Result<String, BackendError> {
        let arrived = Instant::now();
        let slot = Arc::clone(self.slots.lock().entry(root.to_string()).or_default());
        let mut slot = slot.lock_owned().await;
        if let Some(uid) = slot.pod_uid.clone() {
            let usable = match known {
                Known::Trusted => true,
                Known::Checked => self.still_runs(root, &uid, &mut slot, arrived).await?,
                Known::Except(stale) => uid != stale,
            };
            if usable {
                return Ok(uid);
            }
        }
        if let Some((failed_at, reason)) = &slot.failure
            && failed_at.elapsed() < FAILURE_REPLAY
        {
            return Err(start_failure(reason));
        }
        *slot = Slot::default();
        let Prepared {
            cluster,
            spec,
            secrets,
        } = match self.gather(root).await {
            Ok(prepared) => prepared,
            Err(error) => return slot.record(Err(error)),
        };
        let name = self.object_name(root);
        let client = Arc::clone(&self.client);
        let patience = match known {
            Known::Checked => ANSWER_LIMIT,
            Known::Trusted | Known::Except(_) => Duration::ZERO,
        };
        let start = tokio::spawn(async move {
            let started = start_pod(cluster.as_ref(), &name, &spec, &secrets, patience).await;
            // `kube` never renews a client certificate from a login program,
            // and a token renewal gets less time than a login needs.
            if let Err(
                StartError::Cluster(ClusterError::Denied(_) | ClusterError::Timeout(_))
                | StartError::NoAnswer(ClusterError::Timeout(_)),
            ) = &started
            {
                forget(&client, &cluster).await;
            }
            slot.record(started)
        });
        // The task ends without a result only when it panicked.
        start
            .await
            .unwrap_or_else(|_| Err(start_failure("an internal error ended its start")))
    }

    /// Asks the cluster whether the pod with `uid` still runs, for a call that
    /// `arrived` then.
    ///
    /// A look that fails says nothing about the pod, which then counts as
    /// running: the command will tell. Only a refused login is an error.
    ///
    /// This also connects when there is no client, which can start a login
    /// program, so that the command need not wait for that.
    async fn still_runs(
        &self,
        root: &str,
        uid: &str,
        slot: &mut Slot,
        arrived: Instant,
    ) -> Result<bool, BackendError> {
        let cluster = self.cluster().await.map_err(|error| not_sent(&error))?;
        let seen = slot.seen_at.is_some_and(|at| at.elapsed() < SEEN_RECENTLY);
        // Calls that waited for this look share it, or each would in turn wait
        // for a cluster that does not answer. A refused look is not shared: the
        // next call logs in again, and then sees the pod.
        let shared = slot.looked_at.is_some_and(|at| at > arrived);
        if seen || shared {
            return Ok(true);
        }
        let name = self.object_name(root);
        let look = cluster.pod(&name).await;
        if !matches!(look, Err(ClusterError::Denied(_))) {
            slot.looked_at = Some(Instant::now());
        }
        match look {
            Ok(pod) => {
                let runs = pod.is_some_and(|pod| {
                    pod.metadata.uid.as_deref() == Some(uid) && is_running(&pod)
                });
                if runs {
                    slot.seen_at = slot.looked_at;
                } else {
                    tracing::info!(pod = %name, "the sandbox pod has ended; starting it again");
                }
                Ok(runs)
            }
            Err(error @ ClusterError::Denied(_)) => {
                forget(&self.client, &cluster).await;
                Err(not_sent(&error))
            }
            Err(
                error @ (ClusterError::Config(_)
                | ClusterError::Unreachable(_)
                | ClusterError::Rejected(_)
                | ClusterError::Changed
                | ClusterError::Unclear(_)
                | ClusterError::Busy(_)
                | ClusterError::NotStarted(_)
                | ClusterError::TooLong
                | ClusterError::OutcomeUnknown(_)
                | ClusterError::Timeout(_)),
            ) => {
                tracing::debug!(pod = %name, %error, "cannot look at the sandbox pod");
                Ok(true)
            }
        }
    }

    /// Resolves what the sandbox of `root` needs. Creates nothing.
    async fn gather(&self, root: &str) -> Result<Prepared, StartError> {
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

        Ok(Prepared {
            cluster: self.cluster().await?,
            spec,
            secrets,
        })
    }

    /// Runs `command` in the pod of `root`, and once more in a pod that is
    /// checked again, or new, when it certainly never began.
    async fn run(&self, root: &str, command: SandboxCommand<'_>) -> anyhow::Result<SandboxOutput> {
        let name = self.object_name(root);
        let uid = self.ready_pod(root, Known::Trusted).await?;
        let mut cluster = self.cluster().await.map_err(|error| not_sent(&error))?;
        let mut result = cluster.exec(&name, command).await;
        if let Err(ClusterError::NotStarted(reason)) = &result {
            tracing::info!(pod = %name, %reason, "command not started; checking the pod");
            // For a moment the cluster still calls a pod running that has ended.
            tokio::time::sleep(POLL_INTERVAL).await;
            // This keeps a pod that still runs: after a short loss of the
            // connection, deleting it would end the other commands in it.
            self.ready_pod(root, Known::Except(&uid)).await?;
            cluster = self.cluster().await.map_err(|error| not_sent(&error))?;
            result = cluster.exec(&name, command).await;
        }
        if matches!(
            result,
            Err(ClusterError::Timeout(_) | ClusterError::Denied(_))
        ) {
            // The login may have taken the time, and a new client gives it more;
            // or a proxy refused it, and a new client reads its address again.
            forget(&self.client, &cluster).await;
        }
        result.map_err(|error| run_failure(&error).into())
    }
}

#[async_trait]
impl ExecutionBackend for KubernetesBackend {
    fn kind(&self) -> ExecutionBackendKind {
        ExecutionBackendKind::Kubernetes
    }

    /// Starts the pod of the session, which can take minutes, also when the last
    /// one has ended: it ends itself when it was idle.
    async fn prepare(&self, call: &BackendToolCall<'_>) -> anyhow::Result<()> {
        check_call(self, call).await?;
        let root = self.root_session(&call.ctx.session_id).await?;
        self.ready_pod(&root, Known::Checked).await?;
        Ok(())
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
        self.ready_pod(&root, Known::Trusted).await?;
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

/// Makes the next call connect again, unless another one already did.
async fn forget(client: &Client, cluster: &Arc<dyn ClusterApi>) {
    let mut client = client.lock().await;
    if client.as_ref().is_some_and(|c| Arc::ptr_eq(c, cluster)) {
        *client = None;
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

/// The error of a call that failed before its command was sent.
fn not_sent(error: &ClusterError) -> BackendError {
    protocol_error(error.to_string())
}

/// The error of a command that was sent and gave no result.
fn run_failure(error: &ClusterError) -> BackendError {
    protocol_error(match error {
        ClusterError::OutcomeUnknown(_) | ClusterError::Timeout(_) | ClusterError::Unclear(_) => {
            format!("{error}. The command may have run, so it was not repeated.")
        }
        ClusterError::Config(_)
        | ClusterError::Unreachable(_)
        | ClusterError::Denied(_)
        | ClusterError::Rejected(_)
        | ClusterError::Changed
        | ClusterError::Busy(_)
        | ClusterError::NotStarted(_)
        | ClusterError::TooLong => error.to_string(),
    })
}

fn protocol_error(message: String) -> BackendError {
    BackendError::new(
        ExecutionBackendKind::Kubernetes,
        BackendErrorKind::Protocol,
        message,
    )
}
