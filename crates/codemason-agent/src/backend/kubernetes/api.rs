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
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use chrono::{DateTime, SecondsFormat, Utc};
use futures::future::try_join_all;
use k8s_openapi::api::authorization::v1::{
    ResourceAttributes, SelfSubjectAccessReview, SelfSubjectAccessReviewSpec,
};
use k8s_openapi::api::core::v1::{PersistentVolumeClaim, Pod, Secret};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::Status;
use kube::api::{
    AttachParams, DeleteParams, GetParams, ListParams, Patch, PatchParams, PostParams,
    Preconditions,
};
use kube::client::{AuthError, Body, UpgradeConnectionError};
use kube::config::{ExecInteractiveMode, Kubeconfig, KubeconfigError, LoadDataError};
use kube::core::response::StatusSummary;
use kube::{Api, Client, Config, Resource};
use serde::de::DeserializeOwned;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

use codemason_config::KubernetesBackendConfig;
use codemason_types::sanitize::redact_secrets;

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

/// Characters of a message from the cluster that are passed on. A proxy may
/// answer with a whole page.
const MAX_MESSAGE_CHARS: usize = 1000;

/// Runs the script in `$1`, then reads what it left of its input. The client
/// cannot receive a result while it waits to send, so a script that ends early,
/// for example because it cannot open the file to write, would otherwise be
/// reported as a timeout.
const WITH_INPUT: &str = r#"sh -c "$1"; rc=$?; cat > /dev/null; exit $rc"#;

/// Never names the proxy: its address may hold a password.
const PROXY_UNSUPPORTED: &str = "a proxy is set for the cluster, which is not supported: remove \
     `proxy-url` from the kubeconfig, or start codemason without HTTPS_PROXY and https_proxy";

/// What the backend needs in its namespace (spec section 8): a resource and
/// the verbs on it.
const PERMISSIONS: [(&str, &[&str]); 4] = [
    ("pods", &["get", "list", "create", "delete"]),
    ("pods/exec", &["get", "create"]),
    (
        "persistentvolumeclaims",
        &["get", "list", "create", "patch", "delete"],
    ),
    ("secrets", &["get", "create"]),
];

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
    /// The command never began, so it is safe to start it again.
    #[error("the command was not started: {0}")]
    NotStarted(String),
    /// The command began, or may have, and its result was lost. It must not be
    /// repeated.
    #[error("the outcome of the command is unknown: {0}")]
    OutcomeUnknown(String),
    /// No result within this many seconds. A command may still be running.
    #[error("no result from the cluster within {0} s")]
    Timeout(u64),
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

    /// The volume claim called `name`, or `None` when there is none.
    async fn volume(&self, name: &str) -> Result<Option<PersistentVolumeClaim>, ClusterError>;

    /// The volume claims whose labels match `selector`.
    async fn volumes(&self, selector: &str) -> Result<Vec<PersistentVolumeClaim>, ClusterError>;

    /// Creates `volume`.
    async fn create_volume(&self, volume: &PersistentVolumeClaim) -> Result<(), ClusterError>;

    /// Sets the time the session of `volume` ended, or removes it.
    async fn set_ended_at(
        &self,
        volume: &str,
        at: Option<DateTime<Utc>>,
    ) -> Result<(), ClusterError>;

    /// Deletes a volume claim, under the rules of [`ClusterApi::delete_pod`].
    async fn delete_volume(&self, name: &str, uid: &str) -> Result<(), ClusterError>;

    /// The secret called `name`, or `None` when there is none.
    async fn secret(&self, name: &str) -> Result<Option<Secret>, ClusterError>;

    /// Creates `secret`.
    async fn create_secret(&self, secret: &Secret) -> Result<(), ClusterError>;

    /// Runs `command` in the sandbox container of `pod`. A non-zero exit
    /// status is an `Ok` result.
    ///
    /// # Errors
    ///
    /// [`ClusterError::NotStarted`] only when the command certainly never
    /// began. After [`ClusterError::OutcomeUnknown`] and
    /// [`ClusterError::Timeout`] it may have run, or may still be running.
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
/// saying that a proxy is set, which is not supported.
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
    // `kube` took it from the kubeconfig or the environment.
    if config.proxy_url.is_some() {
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
        Client::try_from(config).map_err(|error| client_error(&error))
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
        Ok(request(self.api::<K>().list(&params)).await?.items)
    }

    async fn delete<K>(&self, name: &str, uid: &str) -> Result<(), ClusterError>
    where
        K: Resource<DynamicType = (), Scope = k8s_openapi::NamespaceResourceScope>
            + Clone
            + DeserializeOwned
            + Debug,
    {
        let api = self.api::<K>();
        let params = DeleteParams::default().preconditions(Preconditions {
            uid: Some(uid.to_string()),
            ..Preconditions::default()
        });
        match limited(api.delete(name, &params)).await? {
            Ok(_) => Ok(()),
            Err(kube::Error::Api(status)) if status.code == 404 => Ok(()),
            Err(kube::Error::Api(status)) if status.code == 409 => {
                // Most likely another object has the name now. Look, because a
                // conflict can have other causes.
                let current = request(api.get_opt(name)).await?;
                if current.is_some_and(|object| object.meta().uid.as_deref() == Some(uid)) {
                    return Err(api_error(&status));
                }
                Ok(())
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
        let reviews = needed.iter().map(|(res, verb)| self.allowed(res, verb));
        let allowed = try_join_all(reviews).await?;
        Ok(needed
            .iter()
            .zip(allowed)
            .filter(|(_, allowed)| !allowed)
            .map(|((resource, verb), _)| format!("{verb} {resource}"))
            .collect())
    }

    async fn pod(&self, name: &str) -> Result<Option<Pod>, ClusterError> {
        request(self.api().get_opt(name)).await
    }

    async fn pods(&self, selector: &str) -> Result<Vec<Pod>, ClusterError> {
        self.list(selector).await
    }

    async fn create_pod(&self, pod: &Pod) -> Result<Pod, ClusterError> {
        request(self.api().create(&PostParams::default(), pod)).await
    }

    async fn delete_pod(&self, name: &str, uid: &str) -> Result<(), ClusterError> {
        self.delete::<Pod>(name, uid).await
    }

    async fn volume(&self, name: &str) -> Result<Option<PersistentVolumeClaim>, ClusterError> {
        request(self.api().get_opt(name)).await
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
        volume: &str,
        at: Option<DateTime<Utc>>,
    ) -> Result<(), ClusterError> {
        // In a merge patch `null` removes the key.
        let patch = serde_json::json!({
            "metadata": {"annotations": {ENDED_AT_ANNOTATION: at.map(ended_at_value)}},
        });
        let api = self.api::<PersistentVolumeClaim>();
        request(api.patch(volume, &PatchParams::default(), &Patch::Merge(patch)))
            .await
            .map(drop)
    }

    async fn delete_volume(&self, name: &str, uid: &str) -> Result<(), ClusterError> {
        self.delete::<PersistentVolumeClaim>(name, uid).await
    }

    async fn secret(&self, name: &str) -> Result<Option<Secret>, ClusterError> {
        let (code, body) = self.secret_call(SecretCall::Get(name)).await?;
        match code {
            200..=299 => serde_json::from_slice(&body)
                .map(Some)
                .map_err(|_| unreadable_answer()),
            404 => Ok(None),
            _ => Err(api_error(&error_answer(code, &body))),
        }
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

/// The failure of a request other than starting a command.
fn request_error(error: &kube::Error) -> ClusterError {
    if let Some(login) = find::<AuthError>(error) {
        return ClusterError::Denied(login_text(login));
    }
    match error {
        kube::Error::Api(status) => api_error(status),
        kube::Error::Service(_) | kube::Error::HyperError(_) => {
            ClusterError::Unreachable(connection_text(error))
        }
        kube::Error::BuildRequest(_) => {
            ClusterError::Rejected("the request is not valid".to_string())
        }
        // Parse errors quote the answer.
        _ => unreadable_answer(),
    }
}

fn unreadable_answer() -> ClusterError {
    ClusterError::Rejected("its answer could not be read".to_string())
}

/// The error in `body`, answered with HTTP `code`.
fn error_answer(code: u16, body: &[u8]) -> kube::core::Status {
    let mut status = serde_json::from_slice(body).unwrap_or_else(|_| {
        // Not from the cluster itself, but from something in between.
        kube::core::Status::failure(&String::from_utf8_lossy(body), "")
    });
    status.code = code;
    status
}

/// An error answer from the cluster.
fn api_error(status: &kube::core::Status) -> ClusterError {
    let text = message_text(&status.message, &status.reason, status.code);
    match status.code {
        401 | 403 => ClusterError::Denied(text),
        _ => ClusterError::Rejected(text),
    }
}

/// The failure to start a command. It is [`ClusterError::NotStarted`] only when
/// the request was never sent or the cluster itself refused it.
fn start_error(error: &kube::Error) -> ClusterError {
    if let Some(login) = find::<AuthError>(error) {
        return ClusterError::NotStarted(login_text(login));
    }
    match error {
        kube::Error::Api(status) => {
            let text = message_text(&status.message, &status.reason, status.code);
            // `kube` also makes a status from the answer of a gateway, which
            // may have lost the cluster's own after the command began.
            // Other JSON parses as a status too, but does not say "Failure".
            let is_status = status.status == Some(StatusSummary::Failure);
            let from_cluster = is_status && status.reason != "Failed to parse error data";
            match status.code {
                502 | 504 => ClusterError::OutcomeUnknown(text),
                400..=499 if is_status => ClusterError::NotStarted(text),
                _ if from_cluster => ClusterError::NotStarted(text),
                _ => ClusterError::OutcomeUnknown(text),
            }
        }
        kube::Error::UpgradeConnection(UpgradeConnectionError::ProtocolSwitch(code)) => {
            ClusterError::NotStarted(format!("the server does not run commands (HTTP {code})"))
        }
        // The script is part of the address, whose length is limited.
        kube::Error::BuildRequest(_) => ClusterError::NotStarted(
            "it is too long for one request to the cluster (64 KiB, encoded)".to_string(),
        ),
        kube::Error::Service(_) => {
            let text = connection_text(error);
            // How `hyper` words a failure to connect; its type is not public
            // through `kube`. Other wording only makes the answer cautious.
            if text.starts_with("client error (Connect)") {
                ClusterError::NotStarted(text)
            } else {
                ClusterError::OutcomeUnknown(text)
            }
        }
        _ => ClusterError::OutcomeUnknown("the connection was lost as it started".to_string()),
    }
}

/// The failure to build a client.
fn client_error(error: &kube::Error) -> ClusterError {
    if let Some(login) = find::<AuthError>(error) {
        return ClusterError::Denied(login_text(login));
    }
    ClusterError::Config(match error {
        kube::Error::InferKubeconfig(error) => config_text(error),
        // These errors quote the file's contents.
        kube::Error::RustlsTls(_) => {
            "a certificate or key in the kubeconfig cannot be used".to_string()
        }
        _ => "the kubeconfig cannot be used".to_string(),
    })
}

/// What `error` says about the kubeconfig, without quoting its contents.
fn config_text(error: &KubeconfigError) -> String {
    match error {
        KubeconfigError::ReadConfig(error, _) => error.to_string(),
        KubeconfigError::LoadContext(_) => "there is no such context".to_string(),
        KubeconfigError::LoadClusterOfContext(name) => format!("there is no cluster `{name}`"),
        KubeconfigError::MissingClusterUrl => "its cluster has no `server`".to_string(),
        KubeconfigError::ParseClusterUrl(_) => "its `server` is not a valid URL".to_string(),
        KubeconfigError::ParseProxyUrl(_) => PROXY_UNSUPPORTED.to_string(),
        KubeconfigError::KindMismatch | KubeconfigError::ApiVersionMismatch => error.to_string(),
        KubeconfigError::LoadCertificateAuthority(error)
        | KubeconfigError::LoadClientCertificate(error)
        | KubeconfigError::LoadClientKey(error) => match error {
            LoadDataError::ReadFile(error, file) => format!("{}: {error}", file.display()),
            LoadDataError::DecodeBase64(_) | LoadDataError::NoBase64DataOrFile => {
                "a certificate or key is missing or not valid base64".to_string()
            }
        },
        KubeconfigError::ParseCertificates(_) => {
            "the certificate authority is not valid PEM".to_string()
        }
        // Parse errors quote the line.
        _ => "it is not a valid kubeconfig".to_string(),
    }
}

/// What `error` says about the login, without what a login program printed.
fn login_text(error: &AuthError) -> String {
    match error {
        AuthError::AuthExecRun { cmd, out } => format!(
            "the login program `{cmd}` failed ({}); run it in a terminal to see why",
            out.status
        ),
        AuthError::AuthExecStart(error) => format!("the login program did not start: {error}"),
        AuthError::ReadTokenFile(error, file) => format!("{}: {error}", file.display()),
        AuthError::AuthExecParse(_) | AuthError::ExecPluginFailed => {
            "the login program printed no valid credential".to_string()
        }
        _ => "the login in the kubeconfig cannot be used".to_string(),
    }
}

/// A failed connection with its causes, such as "connection refused".
fn connection_text(error: &kube::Error) -> String {
    let causes: Vec<String> = causes(error).map(ToString::to_string).collect();
    causes.join(": ")
}

/// The errors that led to `error`, the nearest first.
fn causes(error: &kube::Error) -> impl Iterator<Item = &(dyn std::error::Error + 'static)> {
    std::iter::successors(std::error::Error::source(error), |cause| cause.source())
}

/// The first cause of `error` that is an `E`.
fn find<E: std::error::Error + 'static>(error: &kube::Error) -> Option<&E> {
    causes(error).find_map(|cause| cause.downcast_ref::<E>())
}

/// The most telling part of an error answer, short and without credentials.
fn message_text(message: &str, reason: &str, code: u16) -> String {
    let text = match (message.trim(), reason) {
        ("", "") => format!("HTTP {code}"),
        ("", reason) => reason.to_string(),
        (message, _) => message.to_string(),
    };
    redact_secrets(&text)
        .chars()
        .take(MAX_MESSAGE_CHARS)
        .collect()
}

/// `message` without the values of `secret`, plain or as they were sent.
fn without_values(message: &str, secret: &Secret) -> String {
    let mut message = message.to_string();
    for value in secret.data.iter().flat_map(|data| data.values()) {
        if value.0.is_empty() {
            continue;
        }
        let sent = base64::engine::general_purpose::STANDARD.encode(&value.0);
        message = message.replace(&sent, "[REDACTED]");
        if let Ok(plain) = std::str::from_utf8(&value.0) {
            message = message.replace(plain, "[REDACTED]");
        }
    }
    message
}
