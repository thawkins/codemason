//! The cluster calls the Kubernetes backend makes (spec `k8sspec` sections 7.1,
//! 7.5, 8 and 10).
//!
//! [`ClusterApi`] is the whole surface, so tests can replace the cluster with
//! [`super::fake::FakeCluster`]. [`connect`] implements it with the `kube`
//! crate. No [`ClusterError`] text holds a credential: `kube` errors are never
//! passed on as they are, because some quote the kubeconfig, a login program's
//! output or a proxy password. Depends on `kube` and `k8s-openapi`.

use std::convert::Infallible;
use std::fmt::Debug;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use futures::future::try_join_all;
use k8s_openapi::api::authorization::v1::{
    ResourceAttributes, SelfSubjectAccessReview, SelfSubjectAccessReviewSpec,
};
use k8s_openapi::api::core::v1::{Event, PersistentVolumeClaim, Pod, Secret};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::Status;
use kube::api::{
    AttachParams, DeleteParams, GetParams, ListParams, Patch, PatchParams, PostParams,
    Preconditions,
};
use kube::client::Body;
use kube::config::{ExecInteractiveMode, Kubeconfig};
use kube::{Api, Client, Config, Resource};
use serde::de::DeserializeOwned;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

use codemason_config::KubernetesBackendConfig;
use codemason_types::panic_guard;

use super::errors::{
    LOGIN_UNUSABLE, PROXY_UNSUPPORTED, api_error, client_error, config_text, error_answer, is_gone,
    message_text, request_error, start_error, unreadable_answer, without_values,
};
use super::manifest::{CONTAINER, ENDED_AT_ANNOTATION};
use crate::backend::{SandboxCommand, SandboxOutput};
use crate::scheduled::job::expand_home;

/// How long one request may take. `kube` itself waits forever for an answer.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// How long building the client may take. The kubeconfig can name a login
/// program, which may wait for the user to sign in.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(120);

/// Bytes of each output stream that are kept, as for the host's `Bash` tool.
const MAX_CAPTURE_BYTES: usize = 2 * 1024 * 1024;

/// Runs the script in `$1`, then reads what it left of its input. The client
/// cannot receive a result while it waits to send, so a script that ends early,
/// for example because it cannot open the file to write, would otherwise be
/// reported as a timeout.
const WITH_INPUT: &str = r#"sh -c "$1"; rc=$?; cat > /dev/null; exit $rc"#;

/// What the backend needs in its namespace (spec section 8): a resource and
/// the verbs on it.
const PERMISSIONS: [(&str, &[&str]); 5] = [
    ("pods", &["get", "list", "create", "delete"]),
    ("pods/exec", &["get", "create"]),
    (
        "persistentvolumeclaims",
        &["get", "list", "create", "patch", "delete"],
    ),
    ("secrets", &["get", "create"]),
    ("events", &["list"]),
];

/// The one right the backend works without, as
/// [`ClusterApi::missing_permissions`] names it. It only serves to explain a
/// start that failed.
pub const OPTIONAL_PERMISSION: &str = "list events";

/// Why a cluster call failed. No text holds a credential.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ClusterError {
    /// The kubeconfig cannot be used.
    #[error("{0}")]
    Config(String),
    /// No connection to the cluster, or it was lost.
    #[error("cannot reach the cluster: {0}")]
    Unreachable(String),
    /// The login failed, or the cluster does not allow the request.
    #[error("the cluster refused access: {0}")]
    Denied(String),
    /// The cluster answered with another error.
    #[error("the cluster rejected the request: {0}")]
    Rejected(String),
    /// The object is gone or no longer as it was read, so nothing was done.
    #[error("the object has changed since it was read")]
    Changed,
    /// A server error, or an answer that cannot be read. The cluster may have
    /// done what was asked.
    #[error("the cluster gave no clear answer: {0}")]
    Unclear(String),
    /// The cluster turned the request away for now (HTTP 429). It did nothing.
    #[error("the cluster is busy: {0}")]
    Busy(String),
    /// The command never began, so it is safe to start it again.
    #[error("the command was not started: {0}")]
    NotStarted(String),
    /// The command cannot be sent, so it never began, and never will in another
    /// pod either: the script is part of the request's address.
    #[error(
        "the command was not started: it is too long for one request to the cluster (64 KiB, \
         encoded)"
    )]
    TooLong,
    /// The command began, or may have, and its result was lost. It must not be
    /// repeated.
    #[error("the outcome of the command is unknown: {0}")]
    OutcomeUnknown(String),
    /// No result within this many seconds. A command may still be running.
    #[error("no result from the cluster within {0} s")]
    Timeout(u64),
}

/// Something the cluster reported about a pod.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PodEvent {
    /// Whether it is a problem, not a normal step.
    pub warning: bool,
    /// The kind of event, such as `FailedAttachVolume`.
    pub reason: String,
    /// The details, as the cluster wrote them. They may hold anything.
    pub message: String,
    /// When it happened last.
    pub last_seen: Option<DateTime<Utc>>,
}

impl From<Event> for PodEvent {
    fn from(event: Event) -> Self {
        // Which times are set depends on the part of the cluster that wrote it.
        let repeated = event.series.and_then(|series| series.last_observed_time);
        let times = [
            repeated.map(|time| time.0),
            event.event_time.map(|time| time.0),
            event.last_timestamp.map(|time| time.0),
        ];
        let last_seen = times.into_iter().flatten().max();
        Self {
            warning: event.type_.as_deref() == Some("Warning"),
            reason: event.reason.unwrap_or_default(),
            message: event.message.unwrap_or_default(),
            last_seen: last_seen
                .and_then(|time| DateTime::from_timestamp_millis(time.as_millisecond())),
        }
    }
}

/// The cluster calls the Kubernetes backend needs, all in one namespace.
#[async_trait]
pub trait ClusterApi: Send + Sync {
    /// The permissions of spec section 8 that the user lacks, each as verb and
    /// resource, such as `create pods/exec`.
    async fn missing_permissions(&self) -> Result<Vec<String>, ClusterError>;

    /// The pod called `name`, or `None` when there is none.
    async fn pod(&self, name: &str) -> Result<Option<Pod>, ClusterError>;

    /// The pods whose labels match `selector`.
    async fn pods(&self, selector: &str) -> Result<Vec<Pod>, ClusterError>;

    /// Creates `pod` and returns it as stored, with its UID.
    async fn create_pod(&self, pod: &Pod) -> Result<Pod, ClusterError>;

    /// Deletes the pod called `name` if its UID is `uid`. Succeeds when that
    /// pod is already gone, also when another one has taken its name.
    async fn delete_pod(&self, name: &str, uid: &str) -> Result<(), ClusterError>;

    /// The events about the pod called `pod` whose UID is `uid`, in no order.
    async fn pod_events(&self, pod: &str, uid: &str) -> Result<Vec<PodEvent>, ClusterError>;

    /// The volume claim called `name`, or `None` when the cluster says that there is
    /// none. An answer that may come from something in between is an error.
    async fn volume(&self, name: &str) -> Result<Option<PersistentVolumeClaim>, ClusterError>;

    /// The volume claims whose labels match `selector`.
    async fn volumes(&self, selector: &str) -> Result<Vec<PersistentVolumeClaim>, ClusterError>;

    /// Creates `volume`.
    async fn create_volume(&self, volume: &PersistentVolumeClaim) -> Result<(), ClusterError>;

    /// Sets the time the session of the volume called `name` ended, or removes
    /// it. Fails when its UID is not `uid`, and with [`ClusterError::Changed`]
    /// when it is gone or a `version` is given and is not its resource version.
    async fn set_ended_at(
        &self,
        name: &str,
        uid: &str,
        version: Option<&str>,
        at: Option<DateTime<Utc>>,
    ) -> Result<(), ClusterError>;

    /// Deletes a volume claim, under the rules of [`ClusterApi::delete_pod`].
    /// Fails with [`ClusterError::Changed`] when a `version` is given and is not
    /// its resource version.
    async fn delete_volume(
        &self,
        name: &str,
        uid: &str,
        version: Option<&str>,
    ) -> Result<(), ClusterError>;

    /// The secret called `name`, or `None` when there is none.
    async fn secret(&self, name: &str) -> Result<Option<Secret>, ClusterError>;

    /// Creates `secret`.
    async fn create_secret(&self, secret: &Secret) -> Result<(), ClusterError>;

    /// Runs `command` in the sandbox container of `pod`. A non-zero exit
    /// status is an `Ok` result.
    ///
    /// # Errors
    ///
    /// [`ClusterError::NotStarted`] and [`ClusterError::TooLong`] only when the
    /// command certainly never began. Nor did it after [`ClusterError::Denied`],
    /// but there it must not be sent again: a proxy refused the login. After
    /// [`ClusterError::OutcomeUnknown`] and [`ClusterError::Timeout`] it may have
    /// run, or may still be running.
    async fn exec(
        &self,
        pod: &str,
        command: SandboxCommand<'_>,
    ) -> Result<SandboxOutput, ClusterError>;
}

/// Checks that the kubeconfig can be read and has the configured context.
/// Reads files only: it makes no connection and starts no login program.
///
/// # Errors
///
/// Returns a message naming the missing field, or the file and context, or
/// saying that the proxy is of a kind that is not supported.
pub fn check_config(cluster: &KubernetesBackendConfig) -> Result<(), String> {
    client_config(cluster).map(drop)
}

/// The client configuration for `cluster`. Never print it: it holds the login.
///
/// The kubeconfig's own current context is not used, so `kubectl config
/// use-context` cannot move sandboxes to another cluster.
///
/// # Errors
///
/// See [`check_config`].
#[doc(hidden)]
pub fn client_config(cluster: &KubernetesBackendConfig) -> Result<Config, String> {
    cluster.validate()?;
    let files = kubeconfig_files(cluster)?;
    let mut merged = Kubeconfig::default();
    for file in &files {
        merged = Kubeconfig::read_from(file)
            .and_then(|next| merged.merge(next))
            .map_err(|error| format!("kubeconfig {}: {}", file.display(), config_text(&error)))?;
    }
    merged.current_context = Some(cluster.context.clone());
    let mut config = Config::try_from(merged).map_err(|error| {
        let files: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
        format!(
            "context `{}` in kubeconfig {}: {}",
            cluster.context,
            files.join(", "),
            config_text(&error)
        )
    })?;
    // `kube` took it from the kubeconfig or the environment, unless `NO_PROXY`
    // names the cluster. It would also take an `https` proxy, but trust only the
    // cluster's own authority for it, and name the proxy when that fails.
    if config
        .proxy_url
        .as_ref()
        .is_some_and(|proxy| proxy.scheme_str() != Some("http"))
    {
        return Err(PROXY_UNSUPPORTED.to_string());
    }
    // `kube` repeats a request after some errors. That could run a command
    // twice, and creating an object twice reports a false conflict.
    config.default_retry = false;
    if let Some(login) = &mut config.auth_info.exec {
        // Otherwise the login program shares codemason's own terminal.
        login.interactive_mode = Some(ExecInteractiveMode::Never);
    }
    Ok(config)
}

/// The files the configuration is read from: the configured one, else those in
/// `$KUBECONFIG`, else `~/.kube/config`.
fn kubeconfig_files(cluster: &KubernetesBackendConfig) -> Result<Vec<PathBuf>, String> {
    if let Some(file) = &cluster.kubeconfig {
        return Ok(vec![expand_home(Path::new(file))]);
    }
    let listed: Vec<PathBuf> = std::env::var_os("KUBECONFIG")
        .map(|value| std::env::split_paths(&value).collect())
        .unwrap_or_default();
    let listed: Vec<PathBuf> = listed
        .into_iter()
        .filter(|file| !file.as_os_str().is_empty())
        .collect();
    if !listed.is_empty() {
        return Ok(listed);
    }
    let home = codemason_config::user_dirs::home_dir()
        .ok_or("no `kubeconfig` set and no home folder to look in")?;
    Ok(vec![home.join(".kube").join("config")])
}

/// Builds a client for `cluster`. This runs the login program the kubeconfig
/// may name, but does not contact the cluster.
///
/// # Errors
///
/// [`ClusterError::Config`] when the kubeconfig cannot be used,
/// [`ClusterError::Denied`] when the login fails, and
/// [`ClusterError::Timeout`] when it takes too long.
pub async fn connect(
    cluster: &KubernetesBackendConfig,
) -> Result<Arc<dyn ClusterApi>, ClusterError> {
    let settings = cluster.clone();
    // Reads files and waits for the login program without yielding.
    let build = tokio::task::spawn_blocking(move || {
        let config = client_config(&settings).map_err(ClusterError::Config)?;
        // It panics on a token that is no valid header.
        let built = panic_guard::run(AssertUnwindSafe(|| Client::try_from(config)));
        built
            .map_err(|_| ClusterError::Config(LOGIN_UNUSABLE.to_string()))?
            .map_err(|error| client_error(&error))
    });
    let client = tokio::time::timeout(LOGIN_TIMEOUT, build)
        .await
        .map_err(|_| ClusterError::Timeout(LOGIN_TIMEOUT.as_secs()))?
        .map_err(|_| ClusterError::Config("the cluster client could not be built".to_string()))??;
    Ok(Arc::new(KubeCluster {
        client,
        namespace: cluster.namespace.clone(),
    }))
}

/// The exit code `status` reports for a finished command, or `None` when it
/// reports something else.
#[must_use]
pub fn exit_code(status: &Status) -> Option<i32> {
    if status.status.as_deref() == Some("Success") {
        return Some(0);
    }
    if status.reason.as_deref() != Some("NonZeroExitCode") {
        return None;
    }
    let causes = status.details.as_ref()?.causes.as_ref()?;
    causes
        .iter()
        .find(|cause| cause.reason.as_deref() == Some("ExitCode"))?
        .message
        .as_ref()?
        .parse()
        .ok()
}

/// The value of the `ended-at` annotation for `at`.
pub(super) fn ended_at_value(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// A request about a secret.
enum SecretCall<'a> {
    /// Reads the secret with this name.
    Get(&'a str),
    /// Creates the secret encoded here.
    Create(Vec<u8>),
}

/// [`ClusterApi`] on a real cluster.
struct KubeCluster {
    client: Client,
    namespace: String,
}

impl KubeCluster {
    fn api<K>(&self) -> Api<K>
    where
        K: Resource<DynamicType = (), Scope = k8s_openapi::NamespaceResourceScope>,
    {
        Api::namespaced(self.client.clone(), &self.namespace)
    }

    async fn list<K>(&self, selector: &str) -> Result<Vec<K>, ClusterError>
    where
        K: Resource<DynamicType = (), Scope = k8s_openapi::NamespaceResourceScope>
            + Clone
            + DeserializeOwned
            + Debug,
    {
        let params = ListParams::default().labels(selector);
        let list = request(self.api::<K>().list(&params)).await?;
        // What is missing would be taken for gone.
        if list.metadata.continue_.is_some_and(|more| !more.is_empty()) {
            let problem = "its list is not complete".to_string();
            return Err(ClusterError::Unclear(problem));
        }
        Ok(list.items)
    }

    /// The object called `name`, or `None` when the cluster says that there is none.
    /// `kube`'s own `get_opt` takes every 404 for that.
    async fn read<K>(&self, name: &str) -> Result<Option<K>, ClusterError>
    where
        K: Resource<DynamicType = (), Scope = k8s_openapi::NamespaceResourceScope>
            + Clone
            + DeserializeOwned
            + Debug,
    {
        match limited(self.api::<K>().get(name)).await? {
            Ok(found) => Ok(Some(found)),
            Err(kube::Error::Api(status)) if is_gone(&status) => Ok(None),
            Err(error) => Err(request_error(&error)),
        }
    }

    async fn delete<K>(
        &self,
        name: &str,
        uid: &str,
        version: Option<&str>,
    ) -> Result<(), ClusterError>
    where
        K: Resource<DynamicType = (), Scope = k8s_openapi::NamespaceResourceScope>
            + Clone
            + DeserializeOwned
            + Debug,
    {
        let api = self.api::<K>();
        let params = DeleteParams::default().preconditions(Preconditions {
            uid: Some(uid.to_string()),
            resource_version: version.map(str::to_string),
        });
        match limited(api.delete(name, &params)).await? {
            Ok(_) => Ok(()),
            Err(kube::Error::Api(status)) if is_gone(&status) => Ok(()),
            Err(kube::Error::Api(status)) if status.code == 409 => {
                // Most likely another object has the name now. Look, because a
                // conflict can have other causes.
                let current = self.read::<K>(name).await?;
                let current = current.filter(|now| now.meta().uid.as_deref() == Some(uid));
                match current {
                    None => Ok(()),
                    Some(now)
                        if version.is_some()
                            && now.meta().resource_version.as_deref() != version =>
                    {
                        Err(ClusterError::Changed)
                    }
                    Some(_) => Err(api_error(&status)),
                }
            }
            Err(error) => Err(request_error(&error)),
        }
    }

    async fn allowed(&self, resource: &str, verb: &str) -> Result<bool, ClusterError> {
        let (resource, subresource) = match resource.split_once('/') {
            Some((resource, subresource)) => (resource, Some(subresource)),
            None => (resource, None),
        };
        let review = SelfSubjectAccessReview {
            spec: SelfSubjectAccessReviewSpec {
                resource_attributes: Some(ResourceAttributes {
                    namespace: Some(self.namespace.clone()),
                    resource: Some(resource.to_string()),
                    subresource: subresource.map(str::to_string),
                    verb: Some(verb.to_string()),
                    ..ResourceAttributes::default()
                }),
                ..SelfSubjectAccessReviewSpec::default()
            },
            ..SelfSubjectAccessReview::default()
        };
        let api = Api::<SelfSubjectAccessReview>::all(self.client.clone());
        let review = request(api.create(&PostParams::default(), &review)).await?;
        Ok(review.status.is_some_and(|status| status.allowed))
    }

    /// Sends a request about a secret and returns the HTTP code and body of the
    /// answer. `kube`'s own calls log the body of an error, and of an answer
    /// they cannot parse; these bodies can hold credential values.
    async fn secret_call(&self, call: SecretCall<'_>) -> Result<(u16, Vec<u8>), ClusterError> {
        let requests = kube::core::Request::new(Secret::url_path(&(), Some(&self.namespace)));
        let built = match call {
            SecretCall::Get(name) => requests.get(name, &GetParams::default()),
            SecretCall::Create(body) => requests.create(&PostParams::default(), body),
        };
        request(async {
            let sent = built.map_err(kube::Error::BuildRequest)?.map(Body::from);
            let answer = self.client.send(sent).await?;
            let code = answer.status().as_u16();
            let body = answer.into_body().collect_bytes().await?;
            Ok((code, body.to_vec()))
        })
        .await
    }

    /// [`ClusterApi::exec`] without its time limit.
    async fn run(
        &self,
        pod: &str,
        script: &str,
        stdin: Option<&str>,
    ) -> Result<SandboxOutput, ClusterError> {
        let params = AttachParams::default()
            .container(CONTAINER)
            .stdin(stdin.is_some());
        let command = match stdin {
            Some(_) => vec!["sh", "-lc", WITH_INPUT, "sh", script],
            None => vec!["sh", "-lc", script],
        };
        let mut process = self
            .api::<Pod>()
            .exec(pod, command, &params)
            .await
            .map_err(|error| start_error(&error))?;
        let input = process.stdin().zip(stdin);
        let (Some(stdout), Some(stderr), Some(status)) =
            (process.stdout(), process.stderr(), process.take_status())
        else {
            return Err(ClusterError::OutcomeUnknown(
                "the cluster gave no output streams".to_string(),
            ));
        };
        exchange(input, stdout, stderr, status).await
    }
}

#[async_trait]
impl ClusterApi for KubeCluster {
    async fn missing_permissions(&self) -> Result<Vec<String>, ClusterError> {
        let needed: Vec<(&str, &str)> = PERMISSIONS
            .iter()
            .flat_map(|(resource, verbs)| verbs.iter().map(move |verb| (*resource, *verb)))
            .collect();
        // The first one goes alone, so that a proxy that refuses the login gets
        // it once and not with every review.
        let mut reviews = needed.iter().map(|(res, verb)| self.allowed(res, verb));
        let first = try_join_all(reviews.by_ref().take(1)).await?;
        let rest = try_join_all(reviews).await?;
        Ok(needed
            .iter()
            .zip(first.into_iter().chain(rest))
            .filter(|(_, allowed)| !allowed)
            .map(|((resource, verb), _)| format!("{verb} {resource}"))
            .collect())
    }

    async fn pod(&self, name: &str) -> Result<Option<Pod>, ClusterError> {
        let found = self.read::<Pod>(name).await?;
        if found.as_ref().is_some_and(|pod| pod.metadata.uid.is_none()) {
            return Err(unreadable_answer());
        }
        Ok(found)
    }

    async fn pods(&self, selector: &str) -> Result<Vec<Pod>, ClusterError> {
        self.list(selector).await
    }

    async fn create_pod(&self, pod: &Pod) -> Result<Pod, ClusterError> {
        let made: Pod = request(self.api().create(&PostParams::default(), pod)).await?;
        // Any JSON object reads as a pod, also one from a gateway.
        if made.metadata.uid.is_none() {
            return Err(unreadable_answer());
        }
        Ok(made)
    }

    async fn delete_pod(&self, name: &str, uid: &str) -> Result<(), ClusterError> {
        self.delete::<Pod>(name, uid, None).await
    }

    async fn pod_events(&self, pod: &str, uid: &str) -> Result<Vec<PodEvent>, ClusterError> {
        let fields = format!("involvedObject.name={pod},involvedObject.uid={uid}");
        let params = ListParams::default().fields(&fields);
        let events = request(self.api::<Event>().list(&params)).await?;
        Ok(events.items.into_iter().map(PodEvent::from).collect())
    }

    async fn volume(&self, name: &str) -> Result<Option<PersistentVolumeClaim>, ClusterError> {
        self.read(name).await
    }

    async fn volumes(&self, selector: &str) -> Result<Vec<PersistentVolumeClaim>, ClusterError> {
        self.list(selector).await
    }

    async fn create_volume(&self, volume: &PersistentVolumeClaim) -> Result<(), ClusterError> {
        request(self.api().create(&PostParams::default(), volume))
            .await
            .map(drop)
    }

    async fn set_ended_at(
        &self,
        name: &str,
        uid: &str,
        version: Option<&str>,
        at: Option<DateTime<Utc>>,
    ) -> Result<(), ClusterError> {
        // In a merge patch `null` removes the key. The cluster refuses a patch
        // whose UID or resource version is not that of the object.
        let mut metadata = serde_json::json!({
            "uid": uid,
            "annotations": {ENDED_AT_ANNOTATION: at.map(ended_at_value)},
        });
        if let Some(version) = version {
            metadata["resourceVersion"] = version.into();
        }
        let patch = serde_json::json!({"metadata": metadata});
        let api = self.api::<PersistentVolumeClaim>();
        match limited(api.patch(name, &PatchParams::default(), &Patch::Merge(patch))).await? {
            Ok(_) => Ok(()),
            Err(kube::Error::Api(status)) if is_gone(&status) || status.code == 409 => {
                Err(ClusterError::Changed)
            }
            Err(error) => Err(request_error(&error)),
        }
    }

    async fn delete_volume(
        &self,
        name: &str,
        uid: &str,
        version: Option<&str>,
    ) -> Result<(), ClusterError> {
        self.delete::<PersistentVolumeClaim>(name, uid, version)
            .await
    }

    async fn secret(&self, name: &str) -> Result<Option<Secret>, ClusterError> {
        let (code, body) = self.secret_call(SecretCall::Get(name)).await?;
        if (200..=299).contains(&code) {
            return serde_json::from_slice(&body)
                .map(Some)
                .map_err(|_| unreadable_answer());
        }
        let status = error_answer(code, &body);
        if is_gone(&status) {
            return Ok(None);
        }
        Err(api_error(&status))
    }

    async fn create_secret(&self, secret: &Secret) -> Result<(), ClusterError> {
        let body = serde_json::to_vec(secret)
            .map_err(|_| ClusterError::Rejected("the secret cannot be encoded".to_string()))?;
        let (code, body) = self.secret_call(SecretCall::Create(body)).await?;
        if (200..=299).contains(&code) {
            return Ok(());
        }
        let mut status = error_answer(code, &body);
        status.message = without_values(&status.message, secret);
        Err(api_error(&status))
    }

    async fn exec(
        &self,
        pod: &str,
        command: SandboxCommand<'_>,
    ) -> Result<SandboxOutput, ClusterError> {
        // The limit spans the request, the input and the output. Dropping the
        // future on expiry closes the connection.
        let run = self.run(pod, command.script, command.stdin);
        tokio::time::timeout(command.timeout, run)
            .await
            .unwrap_or(Err(ClusterError::Timeout(command.timeout.as_secs())))
    }
}

/// Feeds a started command its input, collects its output, and reads its
/// result from `status`, which yields `None` when the connection was lost.
///
/// # Errors
///
/// [`ClusterError::OutcomeUnknown`] without a result, or
/// [`ClusterError::NotStarted`] when the result says so.
#[doc(hidden)]
pub async fn exchange(
    stdin: Option<(impl AsyncWrite + Unpin, &str)>,
    stdout: impl AsyncRead + Unpin,
    stderr: impl AsyncRead + Unpin,
    status: impl Future<Output = Option<Status>>,
) -> Result<SandboxOutput, ClusterError> {
    let feed = async {
        if let Some((mut writer, text)) = stdin {
            if let Err(error) = writer.write_all(text.as_bytes()).await {
                tracing::debug!(%error, "the sandbox closed stdin before the payload was written");
            }
            // Dropping the writer would not send end-of-file.
            if let Err(error) = writer.shutdown().await {
                tracing::debug!(%error, "the sandbox stdin was already closed");
            }
        }
        std::future::pending::<Infallible>().await
    };
    // Both outputs must be read at once and to the end, or their small buffers
    // fill and stop the connection. Their end also ends the input: writing to
    // a command that has exited would wait forever.
    let (stdout, stderr) = tokio::select! {
        output = async { tokio::join!(capture(stdout), capture(stderr)) } => output,
        never = feed => match never {},
    };
    let Some(status) = status.await else {
        return Err(ClusterError::OutcomeUnknown(
            "the connection was lost while it ran".to_string(),
        ));
    };
    match exit_code(&status) {
        Some(code) => Ok(SandboxOutput {
            exit_code: Some(code),
            stdout,
            stderr,
        }),
        None => Err(result_error(&status)),
    }
}

/// The failure a command's result reports when it is no exit code. The command
/// may have run, unless the text proves that it did not.
fn result_error(status: &Status) -> ClusterError {
    // The status repeats the cause behind a general "Internal error occurred".
    let cause = status
        .details
        .as_ref()
        .and_then(|details| details.causes.as_ref()?.first()?.message.as_deref());
    let message = cause.or(status.message.as_deref()).unwrap_or_default();
    let text = message_text(message, status.reason.as_deref().unwrap_or_default(), 0);
    // The node refused the connection the command would have used: the
    // container does not exist yet, or has ended.
    let refused = message.starts_with("unable to upgrade connection: ");
    // The container runtime could not start `sh`. The start is compared too, so
    // that only the node's own words count.
    let no_process = message
        .starts_with("Internal error occurred: error executing command in container: ")
        && message.contains("exec failed: unable to start container process: ");
    if refused || no_process {
        ClusterError::NotStarted(text)
    } else {
        ClusterError::OutcomeUnknown(text)
    }
}

/// Reads `reader` to its end and keeps the first [`MAX_CAPTURE_BYTES`], saying
/// how much is missing. A broken stream counts as its end; the missing result
/// then tells the caller.
async fn capture(mut reader: impl AsyncRead + Unpin) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut omitted = 0;
    let mut chunk = vec![0; 8192];
    while let Ok(read @ 1..) = reader.read(&mut chunk).await {
        let keep = read.min(MAX_CAPTURE_BYTES - kept.len());
        kept.extend_from_slice(&chunk[..keep]);
        omitted += read - keep;
    }
    if omitted > 0 {
        kept.extend_from_slice(format!("\n... ({omitted} bytes omitted) ...\n").as_bytes());
    }
    kept
}

/// Awaits a cluster call for at most [`REQUEST_TIMEOUT`].
async fn limited<T>(
    call: impl Future<Output = kube::Result<T>>,
) -> Result<kube::Result<T>, ClusterError> {
    tokio::time::timeout(REQUEST_TIMEOUT, call)
        .await
        .map_err(|_| ClusterError::Timeout(REQUEST_TIMEOUT.as_secs()))
}

/// [`limited`], with every failure as a [`ClusterError`].
async fn request<T>(call: impl Future<Output = kube::Result<T>>) -> Result<T, ClusterError> {
    limited(call).await?.map_err(|error| request_error(&error))
}
