//! The sandboxes in one namespace of a cluster, for the cleanup and the
//! Sandboxes dialog (spec `k8sspec` sections 7.7 and 7.8).
//!
//! A sandbox is a pod and a volume with one name, or one of the two. Depends on
//! `k8s-openapi`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use k8s_openapi::api::core::v1::{PersistentVolumeClaim, Pod};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{ObjectMeta, Time};
use serde::{Deserialize, Serialize};

use codemason_config::{BackendConfig, KubernetesBackendConfig};

use super::api::{ClusterApi, ClusterError, client_config, connect};
use super::manifest::{
    BACKEND_ANNOTATION, ENDED_AT_ANNOTATION, INSTALLATION_LABEL, SESSION_ANNOTATION, selector,
};
use super::start::{Progress, has_run, progress};
use crate::backend::SecretResolver;
use crate::backend::hosted::{
    ChangeError, HostAccess, HostUnreachable, HostedSandbox, Left, LoginRefused, LoginUnanswered,
    SandboxChanged, SandboxHost, SandboxState,
};

/// Finds and reaches clusters for the code all kinds of host share.
pub(in crate::backend) struct KubernetesAccess;

#[async_trait]
impl HostAccess for KubernetesAccess {
    fn place(&self, descriptor: &BackendConfig) -> anyhow::Result<String> {
        let settings = descriptor.kubernetes.clone().unwrap_or_default();
        let config = client_config(&settings).map_err(anyhow::Error::msg)?;
        // Not the context: two contexts can name one cluster.
        Ok(format!("{} {}", config.cluster_url, settings.namespace))
    }

    async fn connect(
        &self,
        descriptor: &BackendConfig,
        _resolver: &dyn SecretResolver,
    ) -> anyhow::Result<Arc<dyn SandboxHost>> {
        let settings = descriptor.kubernetes.clone().unwrap_or_default();
        let read = settings.clone();
        let login_program = tokio::task::spawn_blocking(move || {
            client_config(&read).map(|config| config.auth_info.exec.is_some())
        })
        .await?
        .map_err(anyhow::Error::msg)?;
        let cluster = connect(&settings)
            .await
            .map_err(|error| host_error(error, true))?;
        Ok(Arc::new(KubernetesHost::new(
            cluster,
            &settings,
            login_program,
        )))
    }
}

/// `error` as the errors that all hosts share, where one fits. No answer in time
/// is a matter of the login only with a `login_program`, which may have waited
/// for the user.
fn host_error(error: ClusterError, login_program: bool) -> anyhow::Error {
    match &error {
        ClusterError::Denied(_) => LoginRefused(error.to_string()).into(),
        ClusterError::Timeout(_) if login_program => LoginUnanswered(error.to_string()).into(),
        ClusterError::Changed => SandboxChanged.into(),
        ClusterError::Unreachable(_) | ClusterError::Timeout(_) => {
            HostUnreachable(error.to_string()).into()
        }
        ClusterError::Config(_)
        | ClusterError::Rejected(_)
        | ClusterError::Unclear(_)
        | ClusterError::Busy(_)
        | ClusterError::NotStarted(_)
        | ClusterError::TooLong
        | ClusterError::OutcomeUnknown(_) => error.into(),
    }
}

/// How a request to delete one object that ended in `error` left it.
fn left_by(error: &ClusterError) -> Left {
    match error {
        // Its answer was lost, or says nothing: the cluster may have done it.
        ClusterError::Unreachable(_)
        | ClusterError::Unclear(_)
        | ClusterError::OutcomeUnknown(_)
        | ClusterError::Timeout(_) => Left::Unknown,
        ClusterError::Config(_)
        | ClusterError::Denied(_)
        | ClusterError::Rejected(_)
        | ClusterError::Changed
        | ClusterError::Busy(_)
        | ClusterError::NotStarted(_)
        | ClusterError::TooLong => Left::Unchanged,
    }
}

/// One namespace of a cluster as a [`SandboxHost`].
pub struct KubernetesHost {
    cluster: Arc<dyn ClusterApi>,
    target: String,
    login_program: bool,
}

/// What [`HostedSandbox::guard`] holds: the objects that were listed.
#[derive(Serialize, Deserialize)]
struct Guard {
    /// UID of the pod, unless it is being deleted.
    pod: Option<String>,
    volume: Option<VolumeGuard>,
}

#[derive(Serialize, Deserialize)]
struct VolumeGuard {
    uid: String,
    /// It changes with every change of the volume. The start of a pod removes the
    /// `ended-at` mark, and so keeps a cleanup from deleting the volume.
    version: String,
}

impl KubernetesHost {
    /// The sandboxes `cluster` holds in the namespace of `settings`.
    /// `login_program` says whether its login runs a program.
    #[must_use]
    pub fn new(
        cluster: Arc<dyn ClusterApi>,
        settings: &KubernetesBackendConfig,
        login_program: bool,
    ) -> Self {
        Self {
            cluster,
            target: format!("Kubernetes: {} / {}", settings.context, settings.namespace),
            login_program,
        }
    }

    fn checked<T>(&self, result: Result<T, ClusterError>) -> anyhow::Result<T> {
        result.map_err(|error| host_error(error, self.login_program))
    }

    fn change_error(&self, error: ClusterError) -> ChangeError {
        ChangeError {
            left: left_by(&error),
            cause: host_error(error, self.login_program),
        }
    }

    async fn delete_pod(&self, name: &str, guard: &Guard) -> Result<(), ChangeError> {
        match &guard.pod {
            Some(uid) => {
                let deleted = self.cluster.delete_pod(name, uid).await;
                deleted.map_err(|error| self.change_error(error))
            }
            None => Ok(()),
        }
    }
}

#[async_trait]
impl SandboxHost for KubernetesHost {
    fn target(&self) -> String {
        self.target.clone()
    }

    async fn missing_permissions(&self) -> anyhow::Result<Vec<String>> {
        self.checked(self.cluster.missing_permissions().await)
    }

    async fn list(&self) -> anyhow::Result<Vec<HostedSandbox>> {
        let all = selector(None);
        // One after the other, so that a refused login is sent once.
        let pods = self.checked(self.cluster.pods(&all).await)?;
        let volumes = self.checked(self.cluster.volumes(&all).await)?;
        joined(pods, volumes)
    }

    async fn workspace_exists(&self, sandbox: &HostedSandbox) -> anyhow::Result<bool> {
        let volume = self.checked(self.cluster.volume(&sandbox.name).await)?;
        Ok(volume.is_some_and(|volume| volume.metadata.deletion_timestamp.is_none()))
    }

    async fn stop(&self, sandbox: &HostedSandbox) -> Result<(), ChangeError> {
        let guard = serde_json::from_str(&sandbox.guard).map_err(ChangeError::unchanged)?;
        self.delete_pod(&sandbox.name, &guard).await
    }

    async fn delete(&self, sandbox: &HostedSandbox) -> Result<(), ChangeError> {
        let guard: Guard = serde_json::from_str(&sandbox.guard).map_err(ChangeError::unchanged)?;
        // The volume first: if it was taken into use again, its pod must stay
        // too. The cluster keeps a volume until its pod is gone.
        let Some(VolumeGuard { uid, version }) = &guard.volume else {
            return self.delete_pod(&sandbox.name, &guard).await;
        };
        self.cluster
            .delete_volume(&sandbox.name, uid, Some(version))
            .await
            .map_err(|error| self.change_error(error))?;
        // From here on the files are lost, whatever becomes of the pod.
        let deleted = self.delete_pod(&sandbox.name, &guard).await;
        deleted.map_err(|error| ChangeError {
            left: Left::Container,
            ..error
        })
    }

    async fn set_ended_at(
        &self,
        sandbox: &HostedSandbox,
        at: Option<DateTime<Utc>>,
    ) -> anyhow::Result<()> {
        let guard: Guard = serde_json::from_str(&sandbox.guard)?;
        let Some(VolumeGuard { uid, version }) = &guard.volume else {
            return Ok(());
        };
        let marked = self
            .cluster
            .set_ended_at(&sandbox.name, uid, Some(version), at)
            .await;
        self.checked(marked)
    }
}

/// What a pod and a volume of one sandbox share.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    name: String,
    installation: String,
    session: String,
    /// `None` when the object does not say.
    backend: Option<String>,
}

/// Whose sandbox an object is; `None` when it does not say.
fn key(metadata: &ObjectMeta) -> Option<Key> {
    let name = metadata.name.clone()?;
    let value = |map: &Option<BTreeMap<String, String>>, key: &str| map.as_ref()?.get(key).cloned();
    let id = |key| value(&metadata.annotations, key).filter(|id| !id.trim().is_empty());
    let session = id(SESSION_ANNOTATION)?;
    let installation = value(&metadata.labels, INSTALLATION_LABEL).unwrap_or_default();
    Some(Key {
        name,
        installation,
        session,
        backend: id(BACKEND_ANNOTATION),
    })
}

/// The two halves of a sandbox.
#[derive(Default)]
struct Parts {
    pod: Option<(String, Pod)>,
    volume: Option<(VolumeGuard, PersistentVolumeClaim)>,
    ended_at: Option<DateTime<Utc>>,
}

/// The sandboxes that `pods` and `volumes` make up. An object that is being
/// deleted counts as gone. One that cannot be read, or names no session, takes
/// whatever has its name out of the list, so that nothing touches it.
fn joined(
    pods: Vec<Pod>,
    volumes: Vec<PersistentVolumeClaim>,
) -> anyhow::Result<Vec<HostedSandbox>> {
    let mut found = BTreeMap::<Key, Parts>::new();
    let mut unreadable = BTreeSet::<String>::new();
    for pod in pods {
        if pod.metadata.deletion_timestamp.is_some() {
            continue;
        }
        match (key(&pod.metadata), pod.metadata.uid.clone()) {
            (Some(key), Some(uid)) => found.entry(key).or_default().pod = Some((uid, pod)),
            (None, _) | (_, None) => unreadable.extend(pod.metadata.name),
        }
    }
    for volume in volumes {
        if volume.metadata.deletion_timestamp.is_some() {
            continue;
        }
        let annotations = volume.metadata.annotations.as_ref();
        let mark = annotations.and_then(|all| all.get(ENDED_AT_ANNOTATION));
        let ended_at = mark.map(|at| at.parse::<DateTime<Utc>>()).transpose();
        // One from before the volume was made comes from a clock that was
        // behind, and does not tell when the session ended.
        let made = volume.metadata.creation_timestamp.as_ref();
        let ended_at = ended_at.map(|mark| {
            mark.filter(|at| made.is_none_or(|made| at.timestamp() >= made.0.as_second()))
        });
        let ids = (
            volume.metadata.uid.clone(),
            volume.metadata.resource_version.clone(),
        );
        match (key(&volume.metadata), ids, ended_at) {
            (Some(key), (Some(uid), Some(version)), Ok(ended_at)) => {
                let parts = found.entry(key).or_default();
                parts.volume = Some((VolumeGuard { uid, version }, volume));
                parts.ended_at = ended_at;
            }
            (Some(_) | None, _, Ok(_) | Err(_)) => unreadable.extend(volume.metadata.name),
        }
    }
    for name in &unreadable {
        tracing::warn!(object = %name, "cannot be read as a sandbox; left alone");
    }
    found.retain(|key, _| !unreadable.contains(&key.name));
    found
        .into_iter()
        .map(|(key, parts)| sandbox(key, parts))
        .collect()
}

fn sandbox(key: Key, parts: Parts) -> anyhow::Result<HostedSandbox> {
    let (pod_uid, pod) = parts.pod.unzip();
    let (volume_guard, volume) = parts.volume.unzip();
    // The pod's own age tells whether it is still starting.
    let metadata = match (&pod, &volume) {
        (Some(pod), _) => Some(&pod.metadata),
        (None, volume) => volume.as_ref().map(|volume| &volume.metadata),
    };
    let created = metadata
        .and_then(|metadata| metadata.creation_timestamp.as_ref())
        .and_then(utc);
    let workspace_size = volume
        .as_ref()
        .and_then(|volume| volume.spec.as_ref()?.resources.as_ref()?.requests.as_ref())
        .and_then(|requests| requests.get("storage"))
        .map(|size| size.0.clone());
    Ok(HostedSandbox {
        name: key.name,
        installation: key.installation,
        session_id: key.session,
        backend_id: key.backend,
        state: pod.as_ref().map_or(SandboxState::Stopped, state),
        has_container: pod.is_some(),
        has_workspace: volume.is_some(),
        created,
        ended_at: parts.ended_at,
        workspace_size,
        guard: serde_json::to_string(&Guard {
            pod: pod_uid,
            volume: volume_guard,
        })?,
    })
}

fn state(pod: &Pod) -> SandboxState {
    match progress(pod) {
        Progress::Running => SandboxState::Running,
        Progress::Waiting(_) => SandboxState::Starting,
        Progress::PullFailing(reason) => SandboxState::Failed(reason),
        Progress::Failed(_) if has_run(pod) => SandboxState::Stopped,
        Progress::Failed(reason) => SandboxState::Failed(reason),
    }
}

fn utc(time: &Time) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp_millis(time.0.as_millisecond())
}
