//! Container execution backend: run tools inside a `podman`/`docker` sandbox
//! (spec `openhands` T-002; FR-001, FR-002, FR-009, FR-020, FR-026, FR-031, FR-035).
//!
//! [`ContainerBackend`] answers the "where" half of a tool invocation: instead of
//! running the tool on the host it provisions a container, mounts a workspace, and
//! dispatches the invocation into it with `<runtime> exec`.
//!
//! ## Session lifecycle (FR-009, FR-020)
//!
//! On the first dispatch the backend starts **one long-lived container** for the
//! session:
//!
//! ```text
//! <runtime> run -d --name codemason-sandbox-<hash> \
//!            -v codemason-sandbox-vol-<hash>:/projects -w /projects \
//!            <image> sleep infinity
//! ```
//!
//! The image is expected to provide a minimal POSIX shell userland (`sh`, `sed`,
//! `grep`, `find`, `base64`, and `setsid` for the `Bash` timeout watchdog); the
//! container command is `sleep infinity` so the sandbox stays up for the whole
//! session and each tool call is one cheap `exec`. The container is created
//! before the first tool call is dispatched, so the project is "made available
//! to it" (FR-009) as a workspace that survives the session.
//!
//! ## Workspace isolation (FR-020, FR-035)
//!
//! The workspace is a **container-named volume**, never the host working
//! directory. A tool invocation inside the container therefore cannot read or
//! write a host path: `cat HOST_MARKER.txt` finds nothing and a `touch` inside the
//! sandbox does not appear on the host (test plan TC-003). The container has no
//! host bind mount at all, which is the strongest form of FR-035 ("shall not
//! expose the host working directory"). The `workspace` field of a
//! [`BackendConfig`] names the **container-side** mount point when it is an
//! absolute path; a relative value such as `"."` keeps the default `/projects`.
//! Mapping a host worktree into the sandbox (acceptance 2's volume mapping) is a
//! later, explicitly-opted step handled by T-006, which owns credential injection
//! and workspace persistence across container replacement (FR-010, FR-023).
//!
//! ## Dispatch
//!
//! [`ContainerBackend`] is a [`Sandbox`]: which tools run, how each becomes a
//! script and how results read is shared with the other sandbox backends in
//! [`super::sandbox`].
//!
//! ## Fail without fallback (FR-031, FR-026)
//!
//! Provisioning failures - missing runtime, missing image, a pull/start error -
//! fail the turn and surface the provisioning error ([`BackendErrorKind::Provision`]).
//! The backend never runs the tool on the host instead.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context as _;
use async_trait::async_trait;

use codemason_config::{BackendConfig, Config, ExecutionBackendKind};

use super::detection::ContainerRuntime;
use super::sandbox::{Sandbox, SandboxCommand, SandboxOutput, execute_in_sandbox};
use super::secrets::{
    MapSecretResolver, ResolvedSecret, SecretResolver, container_env_args, container_env_vars,
    credential_names, resolve_secret_names, secret_names_match,
};
use super::{BackendError, BackendErrorKind, BackendToolCall, ExecutionBackend};

pub use super::sandbox::{ContainerScript, container_script_for_test};

/// Default container-side workspace mount point.
pub const CONTAINER_WORKSPACE: &str = "/projects";

/// `--name` / volume prefix for a session's sandbox.
const SANDBOX_PREFIX: &str = "codemason-sandbox";

/// Seconds allowed for provisioning (image pull + container start).
const PROVISION_TIMEOUT_SECS: u64 = 300;

/// Provisioning state of the sandbox, shared by every session using it.
#[derive(Default)]
struct ProvisionState {
    /// The container is up and every `exec` targets it.
    ready: bool,
    /// Provisioning failures keyed by the session that hit them. Each message
    /// is replayed on every later dispatch in that session so the failure is
    /// stable there and the tool is never run on the host (FR-031). The backend
    /// is cached process-wide, so a dispatch from any other session retries
    /// provisioning instead of inheriting a possibly transient failure until
    /// restart. Failures are kept per session (not in one slot) so another
    /// session's retry - whether it succeeds or fails - cannot replace or clear
    /// this session's sticky error.
    failures: HashMap<String, String>,
}

/// The `podman`/`docker` execution backend (FR-001).
pub struct ContainerBackend {
    /// The runtime this sandbox is built on.
    runtime: ContainerRuntime,
    /// The runtime binary, resolved on `PATH` at construction; `None` when it is
    /// absent, in which case provisioning fails with a clear error.
    runtime_path: Option<PathBuf>,
    /// The container image; `None` when the descriptor did not supply one.
    image: Option<String>,
    /// Container-side workspace mount point (default [`CONTAINER_WORKSPACE`]).
    workspace: String,
    /// The named volume backing the workspace.
    volume: String,
    /// This sandbox's container name.
    container: String,
    /// The descriptor's display name, for credential-miss messages (FR-010).
    owner: String,
    /// Credential names the descriptor declared. Their values are resolved from
    /// [`Self::resolver`] at spawn time, never stored in the descriptor
    /// (FR-010).
    credential_names: Vec<String>,
    /// The credential store the spawn resolves [`Self::credential_names`] from.
    /// Defaults to an empty store, so a backend built without the session's
    /// resolver fails to provision when it names a credential (FR-010).
    resolver: Arc<dyn SecretResolver>,
    /// Provisioning state.
    state: Mutex<ProvisionState>,
    /// Held across the whole check / `rm -f` / `run` sequence of
    /// [`Self::ensure_container`]. Without it two concurrent first dispatches both
    /// saw `Unprovisioned` and both provisioned: one call's `rm -f` removed the
    /// container the other had just started, or its `run` hit the name clash
    /// and recorded a sticky failure.
    provision_lock: tokio::sync::Mutex<()>,
}

impl ContainerBackend {
    /// Build a container adapter from a backend descriptor.
    ///
    /// The runtime defaults to [`ContainerRuntime::default`] (`podman`, FR-026)
    /// when the descriptor names no container kind. The container and volume names
    /// are derived from `(runtime, image, workspace, credential names, host
    /// working dir)` so a restarted process reuses the same sandbox instead of
    /// leaking a new one on every launch, while a changed credential set gets a
    /// freshly-provisioned container (FR-010, FR-023).
    #[must_use]
    pub fn from_descriptor(descriptor: &BackendConfig, host_working_dir: &Path) -> Self {
        let runtime = descriptor
            .kind_parsed()
            .and_then(ContainerRuntime::from_kind)
            .unwrap_or_default();
        let image = container_image(descriptor);
        let workspace = container_workspace(descriptor);
        let credential_names = credential_names(descriptor);
        let (container, volume) = sandbox_names(
            runtime,
            &descriptor.id,
            image.as_deref(),
            &workspace,
            &credential_names,
            host_working_dir,
        );
        let runtime_path = which(runtime.binary());
        Self {
            runtime,
            runtime_path,
            image,
            workspace,
            volume,
            container,
            owner: descriptor.display_name().to_string(),
            credential_names,
            resolver: Arc::new(MapSecretResolver::default()),
            state: Mutex::new(ProvisionState::default()),
            provision_lock: tokio::sync::Mutex::new(()),
        }
    }

    /// Point the sandbox at a specific runtime binary instead of the one found
    /// on `PATH` at construction. Test seam: lets a test drive provisioning
    /// with a scripted runtime.
    #[doc(hidden)]
    #[must_use]
    pub fn with_runtime_path(mut self, path: PathBuf) -> Self {
        self.runtime_path = Some(path);
        self
    }

    /// Supply the credential store the sandbox resolves its credentials from at
    /// spawn time (FR-010).
    ///
    /// The session wires this to the encrypted SQLite store
    /// ([`StorageSecretResolver`](super::secrets::StorageSecretResolver)); a test
    /// supplies an in-memory [`MapSecretResolver`]. Building the backend without
    /// this leaves an empty store, so a descriptor that names a credential fails
    /// to provision rather than starting a sandbox without it.
    #[must_use]
    pub fn with_secret_resolver(mut self, resolver: Arc<dyn SecretResolver>) -> Self {
        self.resolver = resolver;
        self
    }

    /// The runtime binary this sandbox uses.
    #[must_use]
    pub const fn runtime(&self) -> ContainerRuntime {
        self.runtime
    }

    /// The container-side workspace mount point.
    #[must_use]
    pub fn workspace(&self) -> &str {
        &self.workspace
    }

    /// The sandbox container name.
    #[must_use]
    pub fn container_name(&self) -> &str {
        &self.container
    }

    /// The named volume backing the sandbox workspace.
    #[must_use]
    pub fn volume_name(&self) -> &str {
        &self.volume
    }

    /// The credential names the descriptor declared (FR-010).
    #[must_use]
    pub fn credential_names(&self) -> &[String] {
        &self.credential_names
    }

    /// The container `-e NAME=VALUE` arguments the next spawn would inject, with
    /// each value redacted (FR-010, FR-035).
    ///
    /// Read-only introspection for a diagnostic surface; it never returns a
    /// secret value, so it is safe to render.
    #[must_use]
    pub fn injected_env_summary(&self) -> Vec<String> {
        self.credential_names
            .iter()
            .map(|name| format!("{name}=[REDACTED]"))
            .collect()
    }

    /// Build a provisioning failure; [`Self::ensure_container`] records it against
    /// the dispatching session.
    fn fail(&self, message: String) -> BackendError {
        BackendError::new(self.runtime.kind(), BackendErrorKind::Provision, message)
    }

    /// Ensure the sandbox container is up, provisioning it on first use.
    ///
    /// # Errors
    ///
    /// Returns a [`BackendErrorKind::Provision`] failure when the runtime is
    /// missing, no image is configured, or the container cannot be started. The
    /// error is sticky for `session_id`: a later dispatch in that session
    /// replays it rather than retrying or falling back to host execution
    /// (FR-031); another session retries.
    async fn ensure_container(&self, session_id: &str) -> Result<(), BackendError> {
        if let Some(settled) = self.settled_state(session_id) {
            return settled;
        }
        let _provisioning = self.provision_lock.lock().await;
        // A concurrent dispatch may have provisioned (or failed) the sandbox
        // while this one waited for the lock.
        if let Some(settled) = self.settled_state(session_id) {
            return settled;
        }
        let result = self.provision().await;
        if let Err(error) = &result
            && let Ok(mut guard) = self.state.lock()
        {
            guard
                .failures
                .insert(session_id.to_string(), error.message().to_string());
        }
        result
    }

    /// The outcome of an earlier provisioning as seen by `session_id`, or
    /// `None` when it should (re)provision: unprovisioned, or a failure that
    /// only other sessions hit. The session's own failure is checked before
    /// shared readiness so it stays sticky after another session provisions.
    fn settled_state(&self, session_id: &str) -> Option<Result<(), BackendError>> {
        let guard = self.state.lock().ok()?;
        if let Some(message) = guard.failures.get(session_id) {
            return Some(Err(BackendError::new(
                self.runtime.kind(),
                BackendErrorKind::Provision,
                message.clone(),
            )));
        }
        guard.ready.then_some(Ok(()))
    }

    /// Start (or reuse) the sandbox container. Callers hold
    /// [`Self::provision_lock`].
    async fn provision(&self) -> Result<(), BackendError> {
        let Some(bin) = self.runtime_path.clone() else {
            return Err(self.fail(format!(
                "container runtime '{}' was not found on PATH; the {} backend cannot \
                 provision a sandbox (install {} or select the local backend). \
                 No fallback to host execution is performed (FR-031, FR-026).",
                self.runtime, self.runtime, self.runtime
            )));
        };
        let Some(image) = self.image.clone() else {
            return Err(self.fail(format!(
                "the {} backend has no container image configured; set `image` on the \
                 backend descriptor. No fallback to host execution is performed (FR-031).",
                self.runtime
            )));
        };

        // Reuse a sandbox this process (or a previous one) already left running
        // for this descriptor: the workspace persists across container replacement
        // (FR-023), and a concurrent session in the same project must not have its
        // sandbox torn out from under it.
        //
        // The reuse is gated on the running container already carrying every
        // credential the descriptor names, so a container provisioned without a
        // credential is never reused for a session that needs it (FR-010).
        if self.container_running(&bin).await && self.container_has_credentials(&bin).await {
            if let Ok(mut guard) = self.state.lock() {
                guard.ready = true;
            }
            return Ok(());
        }

        // Resolve the credentials now, at spawn time, and inject them as
        // container environment variables (FR-010). A missing credential fails
        // the provision rather than starting a sandbox without it - and before
        // any removal, so a failed provision cannot destroy a running sandbox.
        let secrets = self.resolve_env()?;
        // The values travel through the runtime child's own environment, not
        // through its argv, so a plaintext secret never appears in `ps` or
        // `/proc/<pid>/cmdline`; only the credential *name* is on the command
        // line (`-e NAME`, which the runtime reads from its environment).
        let env_args = container_env_args(&secrets);
        let env_vars = container_env_vars(&secrets);

        // Remove a stale stopped container with the same name (best effort - a
        // missing container is expected and not an error).
        // INTENTIONAL: best-effort removal of a stale stopped container.
        let _ = Self::run(
            &bin,
            &["rm", "-f", &self.container],
            Duration::from_secs(30),
        )
        .await;

        let mount = format!("{}:{}", self.volume, self.workspace);
        let mut run_args: Vec<&str> = vec![
            "run",
            "-d",
            "--name",
            self.container.as_str(),
            "-v",
            mount.as_str(),
            "-w",
            self.workspace.as_str(),
        ];
        run_args.extend(env_args.iter().map(String::as_str));
        run_args.extend([image.as_str(), "sleep", "infinity"]);

        let started = Self::run_with(
            &bin,
            &run_args,
            None,
            &env_vars,
            Duration::from_secs(PROVISION_TIMEOUT_SECS),
        )
        .await;
        match started {
            Ok(output) if output.status.success() => {
                if let Ok(mut guard) = self.state.lock() {
                    guard.ready = true;
                }
                tracing::info!(
                    runtime = self.runtime.as_str(),
                    container = %self.container,
                    image = %image,
                    credentials = self.credential_names.len(),
                    "container sandbox provisioned"
                );
                Ok(())
            }
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let stdout = String::from_utf8_lossy(&output.stdout);
                let detail = if stderr.trim().is_empty() {
                    stdout.trim().to_string()
                } else {
                    stderr.trim().to_string()
                };
                // The runtime may echo the environment back on a failure; route it
                // through the redactor so an injected secret cannot leak (FR-035).
                let detail = codemason_types::sanitize::redact_secrets(&detail);
                Err(self.fail(format!(
                    "failed to start the {} sandbox container from image '{image}': {detail}. \
                     The tool was not executed on the host (FR-031).",
                    self.runtime
                )))
            }
            Err(error) => Err(self.fail(format!(
                "failed to invoke the {} runtime while provisioning a sandbox from \
                 '{image}': {error}. The tool was not executed on the host (FR-031).",
                self.runtime
            ))),
        }
    }

    /// Resolve the descriptor's credentials from the encrypted store (FR-010).
    ///
    /// Resolution happens here, at spawn time, so a value never travels through
    /// the descriptor or the workspace. A miss is a
    /// [`BackendErrorKind::Provision`] failure so the sandbox is not started
    /// without a required credential. Each resolved value is registered with the
    /// shared redaction registry by [`resolve_secret_names`].
    fn resolve_env(&self) -> Result<Vec<ResolvedSecret>, BackendError> {
        self.resolved_secrets()
            .map_err(|error| self.fail(error.to_string()))
    }

    /// Resolve this sandbox's descriptor credentials from the encrypted store at
    /// spawn time (FR-010). A miss is an error so the container is never started
    /// without a required credential.
    fn resolved_secrets(&self) -> anyhow::Result<Vec<ResolvedSecret>> {
        resolve_secret_names(&self.credential_names, &self.owner, self.resolver.as_ref())
    }

    /// Whether this sandbox's running container already carries every credential
    /// the descriptor names (FR-010, FR-023).
    ///
    /// A container started by an older build - or by a session that had not yet
    /// been wired to the credential store - is replaced rather than reused when a
    /// credential it should carry is missing or its value has changed, so secret
    /// rotation takes effect at the next spawn.
    async fn container_has_credentials(&self, bin: &Path) -> bool {
        if self.credential_names.is_empty() {
            return true;
        }
        let Ok(secrets) = self.resolved_secrets() else {
            // A credential cannot be resolved now; do not reuse a container whose
            // environment may be stale (FR-010).
            return false;
        };
        let inspect = Self::run(
            bin,
            &[
                "container",
                "inspect",
                "-f",
                "{{range .Config.Env}}{{println .}}{{end}}",
                self.container.as_str(),
            ],
            Duration::from_secs(30),
        )
        .await;
        let Ok(output) = inspect else {
            return false;
        };
        if !output.status.success() {
            return false;
        }
        let env = String::from_utf8_lossy(&output.stdout);
        secret_names_match(&env, &secrets)
    }

    /// Whether this sandbox's container is already running.
    ///
    /// Used to reuse a sandbox left by a previous process (or a concurrent session)
    /// instead of removing and recreating it, so the workspace survives container
    /// replacement (FR-023).
    async fn container_running(&self, bin: &Path) -> bool {
        Self::run(
            bin,
            &[
                "container",
                "inspect",
                "-f",
                "{{.State.Running}}",
                self.container.as_str(),
            ],
            Duration::from_secs(30),
        )
        .await
        .is_ok_and(|output| {
            output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == "true"
        })
    }

    /// Run one `<runtime> exec <container> ...` command.
    ///
    /// `stdin` carries a routed file-write payload (base64) so the content is
    /// not embedded in the `exec` argument list, which Linux caps at 128 KiB
    /// (`MAX_ARG_STRLEN`).
    async fn exec_in_container(
        &self,
        script: &str,
        stdin: Option<&str>,
        timeout: Duration,
    ) -> anyhow::Result<std::process::Output> {
        let bin = self
            .runtime_path
            .as_ref()
            .context("container runtime binary is not available")?;
        let args = ["exec", self.container.as_str(), "sh", "-lc", script];
        Self::run_with(bin, &args, stdin, &[], timeout).await
    }

    /// Spawn `bin args...` and capture its output, bounded by `timeout`.
    async fn run(
        bin: &Path,
        args: &[&str],
        timeout: Duration,
    ) -> anyhow::Result<std::process::Output> {
        Self::run_with(bin, args, None, &[], timeout).await
    }

    /// Spawn `bin args...`, optionally writing `stdin` to it and adding `env`
    /// to its environment, and capture its output bounded by `timeout`.
    ///
    /// `kill_on_drop` plus the `timeout` race means a hung runtime (a stalled image
    /// pull, a wedged `exec`) is killed with the future rather than leaking a
    /// process for the rest of the session.
    async fn run_with(
        bin: &Path,
        args: &[&str],
        stdin: Option<&str>,
        env: &[(String, String)],
        timeout: Duration,
    ) -> anyhow::Result<std::process::Output> {
        use tokio::io::AsyncWriteExt as _;

        let mut command = tokio::process::Command::new(bin);
        command
            .args(args)
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for (name, value) in env {
            command.env(name, value);
        }
        codemason_tools_core::bash::shield_from_ctrl_c(command.as_std_mut());
        let mut child = command
            .spawn()
            .with_context(|| format!("failed to spawn container runtime '{}'", bin.display()))?;
        if let Some(input) = stdin {
            if let Some(mut pipe) = child.stdin.take() {
                if let Err(error) = pipe.write_all(input.as_bytes()).await {
                    tracing::debug!(%error, "container runtime closed stdin before the payload was written");
                }
                // Dropping the pipe closes it, so the child sees EOF.
                drop(pipe);
            }
        }
        match tokio::time::timeout(timeout, child.wait_with_output()).await {
            Ok(result) => result.with_context(|| {
                format!(
                    "container runtime '{}' did not produce a result",
                    bin.display()
                )
            }),
            Err(_) => anyhow::bail!(
                "container runtime '{}' timed out after {}s",
                bin.display(),
                timeout.as_secs()
            ),
        }
    }
}

#[async_trait]
impl ExecutionBackend for ContainerBackend {
    fn kind(&self) -> ExecutionBackendKind {
        self.runtime.kind()
    }

    async fn execute_tool(
        &self,
        call: BackendToolCall<'_>,
    ) -> anyhow::Result<crate::tool::ToolOutput> {
        execute_in_sandbox(self, call).await
    }
}

#[async_trait]
impl Sandbox for ContainerBackend {
    fn kind(&self) -> ExecutionBackendKind {
        self.runtime.kind()
    }

    fn workspace(&self) -> &str {
        &self.workspace
    }

    async fn ensure_ready(&self, session_id: &str) -> Result<String, BackendError> {
        self.ensure_container(session_id).await?;
        Ok(self.container.clone())
    }

    async fn exec(
        &self,
        _session_id: &str,
        command: SandboxCommand<'_>,
    ) -> anyhow::Result<SandboxOutput> {
        let output = self
            .exec_in_container(command.script, command.stdin, command.timeout)
            .await?;
        Ok(SandboxOutput {
            exit_code: output.status.code(),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }
}

/// The container image `descriptor` names, if any.
pub(super) fn container_image(descriptor: &BackendConfig) -> Option<String> {
    descriptor
        .image
        .as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// The container-side workspace mount point of `descriptor`.
pub(super) fn container_workspace(descriptor: &BackendConfig) -> String {
    descriptor
        .workspace
        .as_deref()
        .map(str::trim)
        .filter(|w| w.starts_with('/'))
        .unwrap_or(CONTAINER_WORKSPACE)
        .to_string()
}

/// The folder tools work in when `config` runs them in a sandbox on this
/// computer or a cluster; `None` when they run on the host or on a remote server.
#[must_use]
pub fn sandbox_workspace(config: &Config) -> Option<String> {
    match config.effective_execution_backend() {
        ExecutionBackendKind::Docker
        | ExecutionBackendKind::Podman
        | ExecutionBackendKind::Kubernetes => Some(
            config
                .effective_backend_config()
                .map_or_else(|| CONTAINER_WORKSPACE.to_string(), container_workspace),
        ),
        ExecutionBackendKind::Local | ExecutionBackendKind::Remote => None,
    }
}

/// Derive the sandbox container and volume names for a descriptor.
///
/// The **volume** name is deterministic from `(runtime, descriptor id, image,
/// workspace, host working dir)` - the *project* identity - so the conversation's
/// workspace survives replacement of the container (FR-023): recreating the
/// container always re-mounts the same named volume.
///
/// The **container** name additionally folds in the descriptor's credential
/// *names*, so changing the credential set provisions a fresh container with the
/// new environment instead of reusing one whose environment is stale - while
/// still mounting the same persisted volume (FR-010, FR-023).
fn sandbox_names(
    runtime: ContainerRuntime,
    descriptor_id: &str,
    image: Option<&str>,
    workspace: &str,
    credentials: &[String],
    host_working_dir: &Path,
) -> (String, String) {
    use std::hash::{Hash, Hasher};

    let mut project = std::collections::hash_map::DefaultHasher::new();
    runtime.as_str().hash(&mut project);
    descriptor_id.hash(&mut project);
    image.unwrap_or("<none>").hash(&mut project);
    workspace.hash(&mut project);
    host_working_dir.hash(&mut project);
    let volume_digest = format!("{:016x}", project.finish());

    let mut container = std::collections::hash_map::DefaultHasher::new();
    volume_digest.hash(&mut container);
    credentials.hash(&mut container);
    let container_digest = format!("{:016x}", container.finish());

    (
        format!("{SANDBOX_PREFIX}-{container_digest}"),
        format!("{SANDBOX_PREFIX}-vol-{volume_digest}"),
    )
}

/// Resolve `name` on `PATH`, returning the absolute path to the binary
/// (`PATHEXT` suffixes included on Windows, see
/// [`super::detection::find_on_path`]).
fn which(name: &str) -> Option<PathBuf> {
    super::detection::find_on_path(name)
}
