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
//! - `Bash` - the command is validated by the **7-layer host validator**
//!   ([`codemason_tools_core::bash::validate_shell_command`]) before it is executed,
//!   so the sandbox can never be used to bypass the security model (FR-002,
//!   FR-037); it then runs as `exec <name> sh -lc '<command>'` with the workspace
//!   as the working directory.
//! - `read`, `Write`, `create`, `append_to_file`, `rm`, `make_directory`, `list`,
//!   `Glob`, `Grep` - translated to a sandbox `exec` script (content is
//!   transported base64-encoded so it cannot be mangled by quoting) and confined
//!   to the workspace mount point.
//! - Every other tool - **refused**. The container backend has no adapter for
//!   it and never falls back to host execution (FR-031).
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
use std::time::{Duration, Instant};

use anyhow::Context as _;
use async_trait::async_trait;
use base64::Engine as _;
use serde_json::{Value, json};

use codemason_config::{BackendConfig, ExecutionBackendKind};

use super::detection::ContainerRuntime;
use super::secrets::{
    MapSecretResolver, ResolvedSecret, SecretResolver, container_env_args, container_env_vars,
    credential_names, resolve_secret_names, secret_names_match,
};
use super::{BackendError, BackendErrorKind, BackendToolCall, ExecutionBackend};

/// Default container-side workspace mount point.
pub const CONTAINER_WORKSPACE: &str = "/projects";

/// `--name` / volume prefix for a session's sandbox.
const SANDBOX_PREFIX: &str = "codemason-sandbox";

/// Seconds allowed for provisioning (image pull + container start).
const PROVISION_TIMEOUT_SECS: u64 = 300;

/// Seconds allowed for a single non-shell tool `exec`.
const FILE_EXEC_TIMEOUT_SECS: u64 = 120;

/// Maximum lines a routed `read`/`Grep`/`Glob`/`list` result renders before it is
/// truncated, matching the core tools' output discipline.
const MAX_OUTPUT_LINES: usize = 500;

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
    /// [`Self::ensure_ready`]. Without it two concurrent first dispatches both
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
        let image = descriptor
            .image
            .as_ref()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let workspace = descriptor
            .workspace
            .as_deref()
            .map(str::trim)
            .filter(|w| w.starts_with('/'))
            .unwrap_or(CONTAINER_WORKSPACE)
            .to_string();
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

    /// Build a provisioning failure; [`Self::ensure_ready`] records it against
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
    async fn ensure_ready(&self, session_id: &str) -> Result<(), BackendError> {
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
        let tool_name = call.tool.name().to_string();

        // 1. `Bash`: validate against the host 7-layer model first (FR-002,
        //    FR-037), then run the command inside the sandbox.
        if tool_name == "Bash" {
            let command = call.input["command"]
                .as_str()
                .context("Missing required 'command' parameter")?
                .to_string();
            // The command runs inside the sandbox with the workspace as its
            // directory, so the validator's directory-escape layer must judge
            // `cd`/`pushd` against that container path, not the host directory
            // the command never touches.
            codemason_tools_core::bash::validate_shell_command(
                &command,
                Path::new(&self.workspace),
            )
            .await
            .map_err(|error| {
                anyhow::anyhow!("bash command rejected by the 7-layer validator: {error}")
            })?;
            self.ensure_ready(&call.ctx.session_id).await?;

            let timeout_secs = call.input["timeout"].as_u64().unwrap_or(120).max(1);
            let script = sandbox_timeout_script(
                &format!("cd {} && {command}", sq(&self.workspace)),
                timeout_secs,
            );
            let started = Instant::now();
            // The in-sandbox watchdog enforces `timeout_secs`; the host deadline
            // is only a backstop for a wedged runtime, so it gets a grace period.
            let output = self
                .exec_in_container(
                    &script,
                    None,
                    Duration::from_secs(timeout_secs.saturating_add(SANDBOX_TIMEOUT_GRACE_SECS)),
                )
                .await
                .with_context(|| {
                    format!(
                        "container '{}' (runtime {}) failed to execute the command",
                        self.container, self.runtime
                    )
                })?;
            let elapsed = started.elapsed();
            if output.status.code() == Some(SANDBOX_TIMEOUT_EXIT)
                && elapsed >= Duration::from_secs(timeout_secs)
            {
                return Err(sandbox_timeout_error(&output, timeout_secs, &command));
            }
            return Ok(self.bash_output(output, elapsed, &command));
        }

        // 2. The file/search subset the sandbox can serve through `exec`.
        if let Some(script) = container_script(&tool_name, &call.input, &self.workspace)? {
            self.ensure_ready(&call.ctx.session_id).await?;
            let output = self
                .exec_in_container(
                    &script.script,
                    script.stdin.as_deref(),
                    Duration::from_secs(FILE_EXEC_TIMEOUT_SECS),
                )
                .await
                .with_context(|| {
                    format!(
                        "container '{}' (runtime {}) failed to execute '{tool_name}'",
                        self.container, self.runtime
                    )
                })?;
            return file_output(output, &tool_name, self.runtime);
        }

        // 3. No adapter: refuse. Never run the tool on the host (FR-031).
        tracing::warn!(
            backend = self.runtime.as_str(),
            tool = %tool_name,
            "container backend has no adapter for this tool; refusing (no host fallback)"
        );
        Err(BackendError::new(
            self.runtime.kind(),
            BackendErrorKind::Unavailable,
            format!(
                "the container execution backend cannot dispatch the '{tool_name}' tool inside \
                 a sandbox; it was not executed on the host (FR-031). Run this tool through the \
                 local backend instead."
            ),
        )
        .into())
    }
}

impl ContainerBackend {
    /// Format a `Bash` result the way the host `Bash` tool does.
    fn bash_output(
        &self,
        output: std::process::Output,
        elapsed: Duration,
        command: &str,
    ) -> crate::tool::ToolOutput {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let exit_code = output.status.code().unwrap_or(-1);
        let elapsed_ms = elapsed.as_millis() as u64;

        let mut content = String::new();
        if !stdout.is_empty() {
            content.push_str(&stdout);
        }
        if !stderr.is_empty() {
            if !content.is_empty() {
                content.push('\n');
            }
            content.push_str("[stderr]\n");
            content.push_str(&stderr);
        }
        if content.is_empty() {
            content = "(no output)".to_string();
        }
        let content = codemason_types::sanitize::redact_secrets(&content);
        let content =
            codemason_tools_core::truncate::truncate_content(&content, MAX_OUTPUT_LINES.max(40));
        let line_count = content.lines().count();
        let exit_desc = output
            .status
            .code()
            .map_or_else(|| "unknown".to_string(), |c| c.to_string());

        crate::tool::ToolOutput {
            content: format!(
                "Exit code: {exit_desc}\nDuration: {elapsed_ms}ms\nBackend: {} sandbox '{}'\n\n{content}",
                self.runtime, self.container
            ),
            metadata: Some(json!({
                "exit_code": exit_code,
                "duration_ms": elapsed_ms,
                "line_count": line_count,
                "backend": self.runtime.as_str(),
                "container": self.container,
                "command": codemason_types::sanitize::redact_secrets(command),
            })),
        }
    }
}

/// Exit status the sandbox watchdog script reports when it killed the command
/// (the same value GNU `timeout` uses).
const SANDBOX_TIMEOUT_EXIT: i32 = 124;

/// Extra seconds the host-side `exec` deadline allows beyond the `Bash`
/// timeout, so the in-sandbox watchdog fires first.
const SANDBOX_TIMEOUT_GRACE_SECS: u64 = 10;

/// Wrap `inner` so the sandbox itself kills it after `timeout_secs`.
///
/// Killing the host-side `exec` client does not signal the process inside the
/// container, so the timeout has to be enforced in there. Busybox `timeout`
/// only signals its direct child (a `cmd; sleep` or a pipeline would survive),
/// so the command runs in its own session via `setsid` and a watchdog kills
/// that whole process group. The script exits [`SANDBOX_TIMEOUT_EXIT`] when
/// the watchdog fired, otherwise with the command's own status.
///
/// Whether the watchdog fired is read from its exit status, not from whether
/// it can still be signalled. The command's death can wake `wait $c` before
/// the watchdog shell that killed it has exited, and the old "can I still
/// kill it" test then took a watchdog that had already fired for one still
/// sleeping and returned the command's 137. Now the watchdog ignores `TERM`
/// before it kills the command, and the script cancels it with `TERM`. A
/// watchdog cancelled mid-sleep dies on the signal (nonzero). One that fired
/// exits with its `kill`'s status: 0 when it killed the command, nonzero
/// when the command had already exited.
fn sandbox_timeout_script(inner: &str, timeout_secs: u64) -> String {
    format!(
        "setsid sh -lc {inner} & c=$!; \
         setsid sh -c \"sleep {timeout_secs}; trap '' TERM; kill -KILL -$c\" 2>/dev/null & w=$!; \
         wait $c; rc=$?; \
         kill -TERM -$w 2>/dev/null; wait $w; \
         if [ $? -eq 0 ]; then exit {SANDBOX_TIMEOUT_EXIT}; fi; exit $rc",
        inner = sq(inner)
    )
}

/// The `Bash` timeout failure, worded like the host `Bash` tool's so both
/// backends report a timeout the same way, with the partial output kept.
fn sandbox_timeout_error(
    output: &std::process::Output,
    timeout_secs: u64,
    command: &str,
) -> anyhow::Error {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut partial = stdout.into_owned();
    if !stderr.is_empty() {
        if !partial.is_empty() {
            partial.push('\n');
        }
        partial.push_str("[stderr]\n");
        partial.push_str(&stderr);
    }
    let partial = codemason_types::sanitize::redact_secrets(&partial);
    let partial =
        codemason_tools_core::truncate::truncate_content(&partial, MAX_OUTPUT_LINES.max(40));
    let partial_note = if partial.is_empty() {
        " No output was captured before the timeout.".to_string()
    } else {
        format!("\nPartial output captured before timeout:\n{partial}")
    };
    anyhow::anyhow!(
        "Command timed out after {timeout_secs} seconds inside the sandbox and was killed. \
         The command did not complete within the timeout; investigate the reason it \
         stalled. Command: {}{partial_note}",
        codemason_types::sanitize::redact_secrets(command)
    )
}

/// A routed tool's sandbox `sh -lc` script plus the optional stdin payload it
/// consumes.
///
/// File content travels on stdin (base64-encoded) rather than inside the `exec`
/// argument list: Linux caps a single argument at 128 KiB (`MAX_ARG_STRLEN`), so
/// an embedded payload failed with `Argument list too long` above ~96 KiB of
/// content.
pub struct ContainerScript {
    /// The `sh -lc` script text.
    pub script: String,
    /// Base64 payload fed to the script's stdin, when it reads one.
    pub stdin: Option<String>,
}

/// Build the sandbox script a routed tool would run, for tests.
///
/// `#[doc(hidden)]` seam so the integration tests can assert the exact script
/// text (quoting, line ranges, glob predicates) and stdin payload without a
/// container runtime.
#[doc(hidden)]
#[must_use]
pub fn container_script_for_test(
    tool: &str,
    input: &Value,
    workspace: &str,
) -> anyhow::Result<Option<ContainerScript>> {
    container_script(tool, input, workspace)
}

/// Translate a core file/search tool into a sandbox `sh -lc` script.
///
/// Returns `Ok(None)` when the tool is not routable through the sandbox, in which
/// case the caller refuses it. Every path is confined to `workspace`, so a routed
/// tool cannot read or write a host path (FR-020, FR-035).
fn container_script(
    tool: &str,
    input: &Value,
    workspace: &str,
) -> anyhow::Result<Option<ContainerScript>> {
    let mut stdin: Option<String> = None;
    let script = match tool {
        "read" => {
            let path = container_path(workspace, required_str(input, "path")?)?;
            let start = input["start_line"].as_u64();
            let num = input["num_lines"].as_u64();
            let end = input["end_line"].as_u64();
            if start == Some(0) || end == Some(0) || num == Some(0) {
                anyhow::bail!("Invalid line range: start_line/end_line/num_lines must be >= 1");
            }
            let first = start.unwrap_or(1);
            let last = match (end, num) {
                (Some(e), _) => e.to_string(),
                (None, Some(n)) => first.saturating_add(n).saturating_sub(1).to_string(),
                (None, None) => "$".to_string(),
            };
            let range = format!("{first},{last}p");
            format!(
                "f={path}; if [ ! -e \"$f\" ]; then echo \"Error: no such file: $f\"; exit 1; fi; \
                 if [ -d \"$f\" ]; then echo \"Error: $f is a directory\"; exit 1; fi; \
                 total=$(wc -l < \"$f\"); echo \"File: $f (lines {first}-{last} of $total)\"; \
                 sed -n {range} \"$f\"",
                path = sq(&path),
                range = sq(&range),
            )
        }
        "create" | "Write" => {
            let path = container_path(workspace, required_str(input, "path")?)?;
            let content = required_str(input, "content")?;
            stdin = Some(base64_std(content.as_bytes()));
            format!(
                "f={path}; mkdir -p \"$(dirname \"$f\")\"; base64 -d > \"$f\" && echo \"wrote $f\"",
                path = sq(&path),
            )
        }
        "append_to_file" => {
            let path = container_path(workspace, required_str(input, "path")?)?;
            let content = required_str(input, "content")?;
            stdin = Some(base64_std(content.as_bytes()));
            format!(
                "f={path}; mkdir -p \"$(dirname \"$f\")\"; base64 -d >> \"$f\" && echo \"appended to $f\"",
                path = sq(&path),
            )
        }
        "rm" => {
            let raw = required_str(input, "path")?;
            if raw.contains('*') || raw.contains('?') {
                anyhow::bail!("'rm' does not accept wildcards; provide a single file path");
            }
            let path = container_path(workspace, raw)?;
            format!(
                "f={path}; if [ -d \"$f\" ] && [ ! -L \"$f\" ]; then echo \"Error: $f is a directory\"; exit 1; fi; rm -f \"$f\" && echo \"removed $f\"",
                path = sq(&path),
            )
        }
        "make_directory" => {
            let path = container_path(workspace, required_str(input, "path")?)?;
            format!(
                "mkdir -p {path} && echo \"created {path}\"",
                path = sq(&path)
            )
        }
        "list" => {
            let raw = input["path"].as_str().unwrap_or(".");
            let path = container_path(workspace, raw)?;
            let depth = input["depth"].as_u64().unwrap_or(2).clamp(1, 10);
            format!(
                "if [ ! -d {path} ]; then echo \"Error: not a directory: {path}\"; exit 1; fi; \
                 echo \"Listing: {path}\"; find {path} -maxdepth {depth} -mindepth 1 -print | sort",
                path = sq(&path),
            )
        }
        "Glob" => {
            let pattern = required_str(input, "pattern")?;
            let base = match input["path"].as_str() {
                Some(raw) => container_path(workspace, raw)?,
                None => workspace.to_string(),
            };
            let (predicate, argument) = glob_predicate(pattern, &base);
            format!(
                "if [ ! -d {base} ]; then echo \"Error: not a directory: {base}\"; exit 1; fi; \
                 find {base} -type f {predicate} {argument} | sort | head -n {cap}",
                base = sq(&base),
                predicate = predicate,
                argument = sq(&argument),
                cap = MAX_OUTPUT_LINES,
            )
        }
        "Grep" => {
            let pattern = required_str(input, "pattern")?;
            let base = match input["path"].as_str() {
                Some(raw) => container_path(workspace, raw)?,
                None => workspace.to_string(),
            };
            let mut flags = String::from("-rIn");
            if input["case_insensitive"].as_bool().unwrap_or(false) {
                flags.push('i');
            }
            let mut extras = String::new();
            if let Some(include) = input["include"].as_str() {
                extras.push_str(&format!(" --include={}", sq(include)));
            }
            if let Some(exclude) = input["exclude"].as_str() {
                extras.push_str(&format!(" --exclude={}", sq(exclude)));
            }
            format!(
                "grep {flags}{extras} -e {pattern} {base} 2>/dev/null | head -n {cap}; true",
                pattern = sq(&pattern),
                base = sq(&base),
                cap = MAX_OUTPUT_LINES,
            )
        }
        _ => return Ok(None),
    };
    Ok(Some(ContainerScript { script, stdin }))
}

/// Map an absolute or relative path to its container-side location, confined to
/// `workspace`.
///
/// Absolute paths must already sit inside the workspace mount, and `..`
/// components are rejected outright - on absolute *and* relative paths alike.
/// The check is purely lexical: it runs on the host without touching the
/// container filesystem, so it can never be defeated by a symlink the sandbox
/// creates later (the sandbox itself is disposable). Rejecting `..` before the
/// absolute-path prefix test is what stops `/workspace/../../etc/passwd` from
/// passing a naive `starts_with(workspace)` check (SEC-041).
fn container_path(workspace: &str, raw: &str) -> anyhow::Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        anyhow::bail!("path must not be empty");
    }
    let path = Path::new(trimmed);
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        anyhow::bail!(
            "path '{trimmed}' escapes the container workspace '{workspace}' via '..' (FR-035)"
        );
    }
    // An in-container path is POSIX: `/etc/passwd` is absolute there even
    // though a Windows host `Path::is_absolute()` says it is not.
    if trimmed.starts_with('/') {
        let workspace_prefix = format!("{workspace}/");
        if trimmed == workspace || trimmed.starts_with(&workspace_prefix) {
            return Ok(trimmed.to_string());
        }
        anyhow::bail!(
            "path '{trimmed}' is outside the container workspace '{workspace}'; container file \
             tools are confined to the mounted workspace (FR-035)"
        );
    }
    let normalised = path.to_string_lossy().trim_start_matches("./").to_string();
    Ok(format!("{workspace}/{normalised}"))
}

/// Translate a glob pattern into a `find` predicate (`-name`/`-path` and argument).
///
/// Shell globs cannot express `**`; the pattern is approximated from its most
/// specific segment - the text after the last `**/`, or the whole pattern when it
/// has none. A remaining `/` selects `-path` (which matches `/` with `*`), a bare
/// final segment selects `-name`.
fn glob_predicate(pattern: &str, base: &str) -> (&'static str, String) {
    let tail = match pattern.rfind("**/") {
        Some(index) => &pattern[index + 3..],
        None => pattern,
    };
    if tail.contains('/') {
        ("-path", format!("{base}/{tail}"))
    } else {
        ("-name", tail.to_string())
    }
}

/// The tool's required string parameter.
fn required_str<'a>(input: &'a Value, key: &str) -> anyhow::Result<&'a str> {
    input[key]
        .as_str()
        .with_context(|| format!("Missing required '{key}' parameter"))
}

/// POSIX single-quote a string so it survives `sh -lc`.
fn sq(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// Standard base64 (no line wrapping) for transporting file content.
fn base64_std(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Package a routed file/search tool result.
fn file_output(
    output: std::process::Output,
    tool: &str,
    runtime: ContainerRuntime,
) -> anyhow::Result<crate::tool::ToolOutput> {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let exit_code = output.status.code().unwrap_or(-1);
    let body = if stdout.trim().is_empty() {
        stderr.trim().to_string()
    } else {
        stdout.trim_end().to_string()
    };
    let body = codemason_types::sanitize::redact_secrets(&body);
    let body = codemason_tools_core::truncate::truncate_content(&body, MAX_OUTPUT_LINES);
    let line_count = body.lines().count();

    if !output.status.success() {
        anyhow::bail!("container '{runtime}' sandbox '{tool}' failed (exit {exit_code}): {body}");
    }
    Ok(crate::tool::ToolOutput {
        content: if body.is_empty() {
            "(no output)".to_string()
        } else {
            body
        },
        metadata: Some(json!({
            "exit_code": exit_code,
            "line_count": line_count,
            "backend": runtime.as_str(),
            "tool": tool,
        })),
    })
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
