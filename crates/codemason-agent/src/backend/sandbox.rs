//! Tool dispatch shared by every sandbox backend (spec `openhands` FR-031,
//! FR-035; spec `k8sspec` section 7.5).
//!
//! A backend implements [`Sandbox`] - provision, then run one `sh -lc` script -
//! and [`execute_in_sandbox`] does the rest: it validates `Bash` commands,
//! translates the file and search tools into scripts, and formats the results.
//! Nothing here assumes a local runtime program.
//!
//! ## Dispatch
//!
//! - `Bash` - the command is validated by the **7-layer host validator**
//!   ([`codemason_tools_core::bash::validate_shell_command`]) before it is executed,
//!   so the sandbox can never be used to bypass the security model (FR-002,
//!   FR-037); it then runs as `sh -lc '<command>'` with the workspace as the
//!   working directory.
//! - `read`, `Write`, `create`, `append_to_file`, `rm`, `make_directory`, `list`,
//!   `Glob`, `Grep` - translated to a sandbox `sh -lc` script (content is
//!   transported base64-encoded so it cannot be mangled by quoting) and confined
//!   to the workspace mount point.
//! - Every other tool - **refused**. A sandbox has no adapter for it and never
//!   falls back to host execution (FR-031).

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use async_trait::async_trait;
use base64::Engine as _;
use serde_json::{Value, json};

use codemason_config::ExecutionBackendKind;

use super::{BackendError, BackendErrorKind, BackendToolCall};
use crate::tool::ToolOutput;

/// Seconds allowed for a single non-shell tool `exec`.
const FILE_EXEC_TIMEOUT_SECS: u64 = 120;

/// Maximum lines a routed `read`/`Grep`/`Glob`/`list` result renders before it is
/// truncated, matching the core tools' output discipline.
const MAX_OUTPUT_LINES: usize = 500;

/// What a command run in a sandbox produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxOutput {
    /// The command's exit status; `None` when it did not exit with one.
    pub exit_code: Option<i32>,
    /// Captured standard output.
    pub stdout: Vec<u8>,
    /// Captured standard error.
    pub stderr: Vec<u8>,
}

/// One command to run in a sandbox.
#[derive(Debug, Clone, Copy)]
pub struct SandboxCommand<'a> {
    /// The `sh -lc` script text.
    pub script: &'a str,
    /// Payload for the script's stdin, when it reads one.
    pub stdin: Option<&'a str>,
    /// How long the backend may wait for the command.
    pub timeout: Duration,
}

/// A place tools run in: a container or a pod, one `sh -lc` script at a time.
#[async_trait]
pub trait Sandbox: Send + Sync {
    /// The backend kind, as named in results and errors.
    fn kind(&self) -> ExecutionBackendKind;

    /// The workspace mount point inside the sandbox.
    fn workspace(&self) -> &str;

    /// Make the sandbox ready for `session_id`, provisioning it on first use.
    /// Returns the container's or the pod's name, which is shown in results.
    ///
    /// # Errors
    ///
    /// Returns a [`BackendError`] when the sandbox cannot be provisioned.
    async fn ensure_ready(&self, session_id: &str) -> Result<String, BackendError>;

    /// Run `command` in the sandbox. A non-zero exit status is an `Ok` result.
    ///
    /// Retrying a command that never started is the implementation's business:
    /// the caller calls this once per step and never repeats it.
    ///
    /// # Errors
    ///
    /// Returns an error when the command could not be run or its result could
    /// not be collected.
    async fn exec(
        &self,
        session_id: &str,
        command: SandboxCommand<'_>,
    ) -> anyhow::Result<SandboxOutput>;
}

/// A call that passed its checks, and what it runs.
enum Checked {
    /// The command of a `Bash` call.
    Bash(String),
    /// The script of a file or search tool.
    Script(ContainerScript),
}

/// Checks `call` without touching the sandbox.
async fn check(sandbox: &dyn Sandbox, call: &BackendToolCall<'_>) -> anyhow::Result<Checked> {
    let tool_name = call.tool.name();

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
            Path::new(sandbox.workspace()),
        )
        .await
        .map_err(|error| {
            anyhow::anyhow!("bash command rejected by the 7-layer validator: {error}")
        })?;
        return Ok(Checked::Bash(command));
    }

    // 2. The file/search subset the sandbox can serve through `exec`.
    if let Some(script) = container_script(
        tool_name,
        &call.input,
        sandbox.workspace(),
        noun(sandbox.kind()),
    )? {
        return Ok(Checked::Script(script));
    }

    // 3. No adapter: refuse. Never run the tool on the host (FR-031).
    tracing::warn!(
        backend = sandbox.kind().as_str(),
        tool = %tool_name,
        "{} backend has no adapter for this tool; refusing (no host fallback)",
        noun(sandbox.kind())
    );
    Err(BackendError::new(
        sandbox.kind(),
        BackendErrorKind::Unavailable,
        format!(
            "the {} execution backend cannot dispatch the '{tool_name}' tool inside \
                 a sandbox; it was not executed on the host (FR-031). Run this tool through the \
                 local backend instead.",
            noun(sandbox.kind())
        ),
    )
    .into())
}

/// Checks whether [`execute_in_sandbox`] would run `call`, without touching the
/// sandbox, so that nothing is provisioned for a call that is refused anyway.
///
/// # Errors
///
/// Returns the refusal [`execute_in_sandbox`] would return.
pub async fn check_call(sandbox: &dyn Sandbox, call: &BackendToolCall<'_>) -> anyhow::Result<()> {
    check(sandbox, call).await.map(drop)
}

/// Run `call` in `sandbox`.
///
/// A command the validator denies and a tool with no sandbox adapter are refused
/// before the sandbox is provisioned or touched.
///
/// # Errors
///
/// Returns a [`BackendError`] when the sandbox cannot be provisioned or has no
/// adapter for the tool, and an ordinary error when the input is invalid, the
/// command is rejected or times out, or a file tool fails.
pub async fn execute_in_sandbox(
    sandbox: &dyn Sandbox,
    call: BackendToolCall<'_>,
) -> anyhow::Result<ToolOutput> {
    let tool_name = call.tool.name().to_string();
    match check(sandbox, &call).await? {
        Checked::Bash(command) => {
            let name = sandbox.ensure_ready(&call.ctx.session_id).await?;

            let timeout_secs = call.input["timeout"].as_u64().unwrap_or(120).max(1);
            let exports: String = codemason_tools_core::bash::command_env()
                .iter()
                .map(|(name, value)| format!("export {name}={} && ", sq(value)))
                .collect();
            let script = sandbox_timeout_script(
                &format!("cd {} && {exports}{command}", sq(sandbox.workspace())),
                timeout_secs,
            );
            let started = Instant::now();
            // The in-sandbox watchdog enforces `timeout_secs`; the host deadline
            // is only a backstop for a wedged runtime, so it gets a grace period.
            let output = sandbox
                .exec(
                    &call.ctx.session_id,
                    SandboxCommand {
                        script: &script,
                        stdin: None,
                        timeout: Duration::from_secs(
                            timeout_secs.saturating_add(SANDBOX_TIMEOUT_GRACE_SECS),
                        ),
                    },
                )
                .await
                .map_err(|error| exec_failure(sandbox.kind(), &name, "the command", error))?;
            let elapsed = started.elapsed();
            if output.exit_code == Some(SANDBOX_TIMEOUT_EXIT)
                && elapsed >= Duration::from_secs(timeout_secs)
            {
                return Err(sandbox_timeout_error(&output, timeout_secs, &command));
            }
            Ok(bash_output(
                sandbox.kind(),
                &name,
                &output,
                elapsed,
                &command,
            ))
        }
        Checked::Script(script) => {
            let name = sandbox.ensure_ready(&call.ctx.session_id).await?;
            let output = sandbox
                .exec(
                    &call.ctx.session_id,
                    SandboxCommand {
                        script: &script.script,
                        stdin: script.stdin.as_deref(),
                        timeout: Duration::from_secs(FILE_EXEC_TIMEOUT_SECS),
                    },
                )
                .await
                .map_err(|error| {
                    exec_failure(sandbox.kind(), &name, &format!("'{tool_name}'"), error)
                })?;
            file_output(output, &tool_name, sandbox.kind())
        }
    }
}

/// What messages call a sandbox of `kind`.
const fn noun(kind: ExecutionBackendKind) -> &'static str {
    match kind {
        ExecutionBackendKind::Kubernetes => "pod",
        ExecutionBackendKind::Local
        | ExecutionBackendKind::Docker
        | ExecutionBackendKind::Podman
        | ExecutionBackendKind::Remote => "container",
    }
}

/// Says that `what` could not be run in the sandbox called `name`.
fn exec_failure(
    kind: ExecutionBackendKind,
    name: &str,
    what: &str,
    error: anyhow::Error,
) -> anyhow::Error {
    let noun = noun(kind);
    let text = match kind {
        // The model is shown only this text, and it must learn from the cause
        // whether the command may have run.
        ExecutionBackendKind::Kubernetes => {
            format!("{noun} '{name}' failed to execute {what}: {error}")
        }
        ExecutionBackendKind::Local
        | ExecutionBackendKind::Docker
        | ExecutionBackendKind::Podman
        | ExecutionBackendKind::Remote => {
            format!("{noun} '{name}' (runtime {kind}) failed to execute {what}")
        }
    };
    error.context(text)
}

/// Format a `Bash` result the way the host `Bash` tool does.
fn bash_output(
    kind: ExecutionBackendKind,
    name: &str,
    output: &SandboxOutput,
    elapsed: Duration,
    command: &str,
) -> ToolOutput {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let exit_code = output.exit_code.unwrap_or(-1);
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
        .exit_code
        .map_or_else(|| "unknown".to_string(), |c| c.to_string());

    ToolOutput {
        content: format!(
            "Exit code: {exit_desc}\nDuration: {elapsed_ms}ms\nBackend: {} sandbox '{}'\n\n{content}",
            kind, name
        ),
        metadata: Some(json!({
            "exit_code": exit_code,
            "duration_ms": elapsed_ms,
            "line_count": line_count,
            "backend": kind.as_str(),
            "container": name,
            "command": codemason_types::sanitize::redact_secrets(command),
        })),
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
///
/// A short command can end while the watchdog is at any step of its own start, so
/// `TERM` goes to the watchdog itself, which it reaches with or without a process
/// group. What is left then is its `sleep`, and that can begin after the signal: a
/// shell holds `TERM` back while it starts a process, and the new process has none
/// of the signals that wait for its parent. So the group is ended only once `wait`
/// has seen the watchdog die, when nothing can join it any more. The group is there
/// as long as its `sleep` is; without one, the signal finds nothing.
///
/// The watchdog holds none of the output streams, whose end the runtimes wait for.
/// `dash` reports the job that a signal ended while it waits, which would look like
/// an error of the command.
fn sandbox_timeout_script(inner: &str, timeout_secs: u64) -> String {
    format!(
        "setsid sh -lc {inner} & c=$!; \
         setsid sh -c \"sleep {timeout_secs}; trap '' TERM; kill -KILL -$c\" >/dev/null 2>&1 & w=$!; \
         wait $c; rc=$?; \
         kill -TERM $w 2>/dev/null; wait $w 2>/dev/null; \
         if [ $? -eq 0 ]; then exit {SANDBOX_TIMEOUT_EXIT}; fi; \
         kill -KILL -$w 2>/dev/null; exit $rc",
        inner = sq(inner)
    )
}

/// The `Bash` timeout failure, worded like the host `Bash` tool's so both
/// backends report a timeout the same way, with the partial output kept.
fn sandbox_timeout_error(
    output: &SandboxOutput,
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
    container_script(tool, input, workspace, "container")
}

/// Translate a core file/search tool into a sandbox `sh -lc` script.
///
/// Returns `Ok(None)` when the tool is not routable through the sandbox, in which
/// case the caller refuses it. Every path is confined to `workspace`, so a routed
/// tool cannot read or write a host path (FR-020, FR-035). `noun` is what
/// messages call the sandbox.
fn container_script(
    tool: &str,
    input: &Value,
    workspace: &str,
    noun: &str,
) -> anyhow::Result<Option<ContainerScript>> {
    let mut stdin: Option<String> = None;
    let script = match tool {
        "read" => {
            let path = container_path(noun, workspace, required_str(input, "path")?)?;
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
            let path = container_path(noun, workspace, required_str(input, "path")?)?;
            let content = required_str(input, "content")?;
            stdin = Some(base64_std(content.as_bytes()));
            format!(
                "f={path}; mkdir -p \"$(dirname \"$f\")\"; base64 -d > \"$f\" && echo \"wrote $f\"",
                path = sq(&path),
            )
        }
        "append_to_file" => {
            let path = container_path(noun, workspace, required_str(input, "path")?)?;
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
            let path = container_path(noun, workspace, raw)?;
            format!(
                "f={path}; if [ -d \"$f\" ] && [ ! -L \"$f\" ]; then echo \"Error: $f is a directory\"; exit 1; fi; rm -f \"$f\" && echo \"removed $f\"",
                path = sq(&path),
            )
        }
        "make_directory" => {
            let path = container_path(noun, workspace, required_str(input, "path")?)?;
            format!(
                "mkdir -p {path} && echo \"created {path}\"",
                path = sq(&path)
            )
        }
        "list" => {
            let raw = input["path"].as_str().unwrap_or(".");
            let path = container_path(noun, workspace, raw)?;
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
                Some(raw) => container_path(noun, workspace, raw)?,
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
                Some(raw) => container_path(noun, workspace, raw)?,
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
fn container_path(noun: &str, workspace: &str, raw: &str) -> anyhow::Result<String> {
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
            "path '{trimmed}' escapes the {noun} workspace '{workspace}' via '..' (FR-035)"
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
            "path '{trimmed}' is outside the {noun} workspace '{workspace}'; {noun} file \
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
pub(crate) fn sq(value: &str) -> String {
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
    output: SandboxOutput,
    tool: &str,
    kind: ExecutionBackendKind,
) -> anyhow::Result<ToolOutput> {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let exit_code = output.exit_code.unwrap_or(-1);
    let body = if stdout.trim().is_empty() {
        stderr.trim().to_string()
    } else {
        stdout.trim_end().to_string()
    };
    let body = codemason_types::sanitize::redact_secrets(&body);
    let body = codemason_tools_core::truncate::truncate_content(&body, MAX_OUTPUT_LINES);
    let line_count = body.lines().count();

    if output.exit_code != Some(0) {
        anyhow::bail!(
            "{} '{kind}' sandbox '{tool}' failed (exit {exit_code}): {body}",
            noun(kind)
        );
    }
    Ok(ToolOutput {
        content: if body.is_empty() {
            "(no output)".to_string()
        } else {
            body
        },
        metadata: Some(json!({
            "exit_code": exit_code,
            "line_count": line_count,
            "backend": kind.as_str(),
            "tool": tool,
        })),
    })
}
