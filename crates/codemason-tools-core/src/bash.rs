//! Shell command execution tool.
//!
//! Provides [`BashTool`], which runs shell commands in the agent's working
//! directory with configurable timeouts.
//!
//! On Unix systems the tool uses `bash -c` directly. On Windows it first
//! attempts to locate **Git Bash**; if that is unavailable it falls back to
//! **PowerShell** (`pwsh.exe` / `powershell.exe`). All 7 security layers
//! (safe-command whitelist, banned commands, denied patterns, directory-escape
//! prevention, syntax validation, obfuscation detection, and user allow/deny
//! lists) remain active regardless of the underlying shell.
//!
//! Shell state (current directory and exported environment variables) is
//! persisted across invocations using a per-session state file so that
//! `cd subdir` and `export FOO=bar` survive between tool calls.

use anyhow::{Context, Result, bail};
use codemason_config::bash_lists::BashLists;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use super::{Tool, ToolContext, ToolOutput};
use crate::event::Event;

// -- Helpers -----------------------------------------------------------------

/// Derive a filesystem-safe identifier from a session ID.
///
/// Replaces any character that is not alphanumeric or `-` with `_` so that
/// the result is safe to embed directly in a file path.
pub fn safe_session_id(session_id: &str) -> String {
    session_id
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

// -- Platform detection -----------------------------------------------------

/// Returns `true` when running on Windows.
#[must_use]
pub const fn is_windows() -> bool {
    cfg!(target_os = "windows")
}

// -- Shell type -------------------------------------------------------------

/// The type of shell discovered on the system.
#[derive(Debug, Clone)]
enum ShellType {
    /// Standard `bash` available on Unix systems.
    Bash,
    /// Git Bash on Windows, with the resolved path to `bash.exe`.
    GitBash(PathBuf),
    /// PowerShell (`pwsh.exe` or `powershell.exe`) on Windows.
    PowerShell(PathBuf),
}

impl ShellType {
    /// Returns `true` if this is a POSIX-compatible shell (Bash or Git Bash).
    const fn is_posix(&self) -> bool {
        matches!(self, Self::Bash | Self::GitBash(_))
    }
}

// -- Shell discovery -------------------------------------------------------

/// Well-known installation paths for Git Bash on Windows.
const GIT_BASH_KNOWN_PATHS: &[&str] = &[
    r"C:\Program Files\Git\bin\bash.exe",
    r"C:\Program Files\Git\usr\bin\bash.exe",
    r"C:\Program Files (x86)\Git\bin\bash.exe",
    r"C:\Program Files (x86)\Git\usr\bin\bash.exe",
];

/// Discover the shell to use on this system.
///
/// On Windows the search order is:
/// 1. `GIT_BASH` environment variable (if set, must point to `bash.exe`).
/// 2. Well-known Git for Windows installation directories.
/// 3. Any `bash.exe` found on the system `PATH`.
/// 4. `pwsh.exe` (PowerShell 7+) on `PATH`.
/// 5. `powershell.exe` (Windows PowerShell 5.1) on `PATH`.
///
/// On non-Windows platforms, always returns `ShellType::Bash`.
fn discover_shell() -> ShellType {
    if !is_windows() {
        return ShellType::Bash;
    }

    // 1. Check GIT_BASH env var
    if let Ok(git_bash) = std::env::var("GIT_BASH") {
        let path = PathBuf::from(git_bash);
        if path.exists() {
            tracing::info!(path = %path.display(), "Using Git Bash from GIT_BASH env var");
            return ShellType::GitBash(path);
        }
        tracing::warn!(
            path = %path.display(),
            "GIT_BASH env var set but path does not exist, continuing search"
        );
    }

    // 2. Check well-known paths
    for known in GIT_BASH_KNOWN_PATHS {
        let path = PathBuf::from(known);
        if path.exists() {
            tracing::info!(path = %path.display(), "Found Git Bash at known location");
            return ShellType::GitBash(path);
        }
    }

    // 3. Search PATH for bash.exe
    if let Ok(path) = which::which("bash") {
        tracing::info!(path = %path.display(), "Found bash on PATH");
        return ShellType::GitBash(path);
    }

    // 4. Try pwsh.exe (PowerShell 7+)
    if let Ok(path) = which::which("pwsh") {
        tracing::warn!(path = %path.display(), "Git Bash not found; falling back to PowerShell 7+");
        return ShellType::PowerShell(path);
    }

    // 5. Try powershell.exe (Windows PowerShell 5.1)
    if let Ok(path) = which::which("powershell") {
        tracing::info!(
            path = %path.display(),
            "Git Bash not found; falling back to Windows PowerShell 5.1"
        );
        return ShellType::PowerShell(path);
    }

    // No shell found - return Bash anyway so that execute() can produce a
    // clear error message.
    tracing::error!("No suitable shell found on Windows");
    ShellType::Bash
}

/// Global cache for the discovered shell type. The shell is discovered once
/// per process and reused for all subsequent invocations.
static SHELL_CACHE: OnceLock<ShellType> = OnceLock::new();

/// Return the cached shell type, discovering it on the first call.
fn get_shell() -> &'static ShellType {
    SHELL_CACHE.get_or_init(discover_shell)
}

/// The program that runs a POSIX `-c` script on this system.
///
/// Hooks, verification scripts and `run "!<cmd>"` are written in POSIX shell.
/// On Unix that is `sh`. Windows has no `sh` on the default `PATH`, so a bare
/// `sh` spawn fails there; this returns the Git Bash found by the same
/// discovery the `Bash` tool uses. With no Git Bash it returns `sh`, so the
/// spawn fails with a clear "program not found" error.
#[must_use]
pub fn posix_shell() -> PathBuf {
    match get_shell() {
        ShellType::GitBash(path) => path.clone(),
        ShellType::Bash | ShellType::PowerShell(_) => PathBuf::from("sh"),
    }
}

/// The program that runs a `bash -c` script on this system: the discovered
/// Git Bash on Windows (see [`posix_shell`]), otherwise `bash`.
#[must_use]
pub fn bash_program() -> PathBuf {
    match get_shell() {
        ShellType::GitBash(path) => path.clone(),
        ShellType::Bash | ShellType::PowerShell(_) => PathBuf::from("bash"),
    }
}

// -- Windows state/temp directory helpers -----------------------------------

/// Return the base directory for codemason shell state/temp files on Windows.
///
/// Uses `%LOCALAPPDATA%\codemason\shell\` on Windows and `/tmp` on Unix.
/// Creates the directory (and parents) if it does not exist.
fn windows_state_dir() -> Result<PathBuf> {
    let base = std::env::var("LOCALAPPDATA").map_or_else(
        |_| {
            // Fallback: use HOME/.local/share on Unix, or USERPROFILE on Windows
            dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("/tmp"))
        },
        PathBuf::from,
    );
    let dir = base.join("codemason").join("shell");
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("Failed to create state directory {}", dir.display()))?;
    Ok(dir)
}

/// Per-session scratch directory for the bash wrapper script and state file.
///
/// SEC-codemason-tools-core-004 (SECTASKS T-054): these files used to live directly
/// in the shared, world-writable `/tmp`, written under the process umask
/// (typically 0644). The state file is `export -p` output, i.e. every exported
/// environment variable including provider API keys, and the script file is the
/// session's command line. On a shared host any local user could read them.
///
/// The directory is created 0700 under `target/temp` (the project's sanctioned
/// scratch location) and falls back to a per-uid subdirectory of the system
/// temp directory when no `target` directory can be created.
pub fn bash_scratch_dir() -> PathBuf {
    let base = std::env::current_dir()
        .map(|cwd| cwd.join("target").join("temp"))
        .unwrap_or_else(|_| std::env::temp_dir());
    let dir = base
        .join("codemason-shell")
        .join(safe_session_id("scratch"));
    if create_private_dir(&dir).is_err() {
        // SEC-codemason-tools-core-004 (SECTASKS T-066): the fallback used to be
        // the shared system temp directory itself, so a failed private-dir
        // creation silently put exportable-env state and the command script in
        // a world-readable location. Fall back to a process-private directory
        // with a 0700 mode, and only then to a plain directory.
        let private = std::env::temp_dir().join(format!("codemason-shell-{}", std::process::id()));
        if create_private_dir(&private).is_ok() {
            return private;
        }
        return std::env::temp_dir();
    }
    dir
}

/// Create `dir` (and its parents) with owner-only permissions.
#[cfg(unix)]
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// Create `dir` (and its parents).
#[cfg(not(unix))]
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)
}

/// Restrict `path` to owner-only read/write where the platform supports it.
#[must_use = "the restriction is the point; use this for its side effect"]
pub fn restrict_to_owner(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(metadata) = std::fs::metadata(path) {
            let mut perms = metadata.permissions();
            if perms.mode() & 0o777 != 0o600 {
                perms.set_mode(0o600);
                return std::fs::set_permissions(path, perms).is_ok();
            }
            return true;
        }
        false
    }
    #[cfg(not(unix))]
    {
        let _ = path; // INTENTIONAL: parameter retained for API stability
        true
    }
}

/// Return the path of the persistent state file for the given session.
///
/// On Unix: `<working_dir>/target/temp/codemason-shell/<session>.state` (mode 0600)
/// On Windows: `%LOCALAPPDATA%\codemason\shell\codemason_shell_<session_id>.state`
#[must_use]
pub fn state_file_path(session_id: &str) -> String {
    if is_windows() {
        // On Windows we compute the path dynamically; errors are handled in execute()
        match windows_state_dir() {
            Ok(dir) => dir
                .join(format!(
                    "codemason_shell_{}.state",
                    safe_session_id(session_id)
                ))
                .to_string_lossy()
                .into_owned(),
            Err(_) => bash_scratch_dir()
                .join(format!(
                    "codemason_shell_{}.state",
                    safe_session_id(session_id)
                ))
                .to_string_lossy()
                .into_owned(),
        }
    } else {
        bash_scratch_dir()
            .join(format!(
                "codemason_shell_{}.state",
                safe_session_id(session_id)
            ))
            .to_string_lossy()
            .into_owned()
    }
}

/// Return a temporary script file path appropriate for the current shell type.
///
/// On Unix: `/tmp/codemason_cmd_<session_id>_<timestamp>.sh`
/// On Windows Git Bash: `%LOCALAPPDATA%\codemason\shell\codemason_cmd_<session_id>_<timestamp>.sh`
/// On Windows PowerShell: `%LOCALAPPDATA%\codemason\shell\codemason_cmd_<session_id>_<timestamp>.ps1`
fn script_file_path(session_id: &str, shell: &ShellType) -> Result<String> {
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros();

    let ext = match shell {
        ShellType::Bash | ShellType::GitBash(_) => "sh",
        ShellType::PowerShell(_) => "ps1",
    };

    let name = format!(
        "codemason_cmd_{}_{}.{}",
        safe_session_id(session_id),
        timestamp,
        ext
    );

    if is_windows() {
        let dir = windows_state_dir()?;
        Ok(dir.join(name).to_string_lossy().into_owned())
    } else {
        // SEC-codemason-tools-core-004 (SECTASKS T-054): never write the session's
        // command line into the shared world-writable temp directory.
        Ok(bash_scratch_dir().join(name).to_string_lossy().into_owned())
    }
}

/// Convert a Windows backslash path to forward slashes for Git Bash.
///
/// Git Bash can handle `C:/Users/...` but backslashes in wrapper scripts
/// are interpreted as escape characters by bash.
fn to_posix_path(path: &str) -> String {
    path.replace('\\', "/")
}

/// Escape a string for safe embedding in a POSIX single-quoted string literal.
///
/// The result can be placed between single quotes in a shell script without
/// allowing metacharacters or quote injection to alter the surrounding syntax.
pub fn sh_quote_single(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Escape a string for safe embedding in a PowerShell single-quoted string literal.
///
/// In PowerShell single-quoted strings, the only special character is the
/// single quote itself, which must be doubled to escape it.
pub fn ps_quote_single(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

// -- State parsing ----------------------------------------------------------

/// How [`build_posix_wrapper`] writes a single quote inside the single-quoted
/// folder it saves: end the string, add a double-quoted `'`, start a new string.
///
/// Not the `'\''` of [`sh_quote_single`]: the wrapper substitutes this text with
/// `${var//pattern/text}`, and bash versions differ on a backslash in `text`.
const QUOTE_IN_SAVED_FOLDER: &str = r#"'"'"'"#;

/// Parse the current working directory from a state file's contents.
///
/// The state file may contain lines written by `export -p` (e.g.
/// `declare -x PWD="/some/dir"`) **and** an explicit trailing line in the
/// form `CODEMASON_PWD='/some/dir'` which we prefer because it is unambiguous.
/// The folder is quoted as [`build_posix_wrapper`] writes it; an unquoted line is
/// read as it stands.
fn parse_cwd_from_state(state: &str) -> Option<String> {
    // Prefer the explicit marker we append after every command. It ends the
    // file, and a folder name may hold a newline, so read to the end of the file
    // rather than to the end of the line.
    if let Some((_, value)) = state.rsplit_once("\nCODEMASON_PWD='")
        && let Some(value) = value.strip_suffix("'\n")
    {
        return Some(value.replace(QUOTE_IN_SAVED_FOLDER, "'"));
    }
    for line in state.lines().rev() {
        if let Some(val) = line.strip_prefix("CODEMASON_PWD=") {
            let v = val.trim_matches('"').trim_matches('\'');
            if !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

// -- BashTool struct --------------------------------------------------------

/// Executes shell commands and returns combined stdout/stderr output.
///
/// On Unix, uses `bash -c`. On Windows, uses Git Bash (preferred) or
/// PowerShell as a fallback. Output is truncated to ~30 KB to avoid
/// overwhelming the agent context. Commands that exceed the configured
/// timeout (default 120 s) are terminated.
pub struct BashTool;

const DEFAULT_TIMEOUT_SECS: u64 = 120;

/// How long to keep draining stdout/stderr after the direct child has exited.
///
/// A command such as `cargo test --workspace` spawns test binaries that
/// inherit the pipe write-ends. When the direct child exits but a grandchild
/// still holds a pipe open, EOF never arrives. We wait this long for the
/// readers to flush any tail output that was still in flight, then return
/// whatever was captured rather than hanging forever.
const POST_EXIT_DRAIN_TIMEOUT_SECS: u64 = 5;

/// How long the layer-4 syntax check (`bash -n`) may take before the command is
/// refused as unparsable.
///
/// The check spawns the shell to parse the command and nothing else, so the
/// parse itself finishes in milliseconds: this budget is really a *spawn*
/// budget. One second was too tight. A cold `bash.exe` start on a loaded
/// Windows runner (`Defender` scanning freshly built binaries, one process per
/// test, 16+ running at once) exceeded it, and a valid `echo canonical` was
/// refused with `Bash syntax check timed out` instead of running. Ten seconds
/// leaves that headroom while still bounding a genuinely hung parser, and stays
/// far below the 120 s a command itself may take. A timeout still refuses the
/// command: the layer fails closed rather than let an unchecked command through.
pub const SYNTAX_CHECK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Upper bound on how many leading bytes of stdout/stderr are buffered in
/// memory per stream while a command runs.
///
/// A long-running command such as `cargo test --workspace` can emit a huge
/// volume of output. Buffering it all unboundedly drives memory pressure and
/// can trigger the OOM killer (`systemd-oomd`), which kills the very process we
/// are waiting on. Each stream keeps its first `MAX_CAPTURE_BYTES` (the head)
/// plus a rolling window of its last [`TAIL_CAPTURE_BYTES`] (the tail); bytes
/// between the two are discarded while the reader keeps draining the pipe (so
/// the child never blocks on a full pipe), and the newlines in them are
/// counted. [`truncate_output`] then shows ~15 KB of the head and ~15 KB of the
/// true tail, adding the discarded lines to its omitted-lines count.
const MAX_CAPTURE_BYTES: usize = 2 * 1024 * 1024;

/// Size of the rolling tail window kept per stream once the head is full.
///
/// Must exceed the 15 000-byte tail [`truncate_output`] shows, so the shown
/// tail always comes from real end-of-stream bytes.
const TAIL_CAPTURE_BYTES: usize = 64 * 1024;

// Safe commands: only these exact prefixes are auto-approved without user prompting.
// The check is prefix-based: a command is safe if it equals the entry exactly OR starts
// with the entry followed by a space (so "ls" matches "ls -la", "git" matches "git status", etc.).
const SAFE_COMMANDS: &[&str] = &[
    // --- File management ---
    "ls", "cd", "pwd", "mkdir", "touch", "cp", "mv",
    // NOTE: "rm" is intentionally excluded - prefix matching cannot distinguish
    // safe "rm file.txt" from destructive "rm -rf /". DENIED_PATTERNS blocks the
    // destructive variants; individual rm calls go through normal permission flow.
    // --- File reading & search ---
    "cat", "head", "tail", "grep", "egrep", "fgrep", "rg", // ripgrep
    "wc", "which", "tree", "diff", "file",
    // --- Text formatting (read-only, no argument-driven execution) ---
    "echo", "printf", "sort", "uniq", "cut", "tr", "date",
];

// Banned commands: these are never allowed (unless YOLO mode enabled).
// High-risk tools that could exfiltrate data or connect to external systems.
const BANNED_COMMANDS: &[&str] = &[
    "curl",
    "wget",
    "nc",
    "netcat",
    "telnet",
    "axel",
    "aria2c",
    "lynx",
    "w3m",
    // Attack and exploitation tools
    "nmap",
    "masscan",
    "nikto",
    "sqlmap",
    "hydra",
    "john",
    "hashcat",
    "aircrack",
    "metasploit",
    "msfconsole",
    "msfvenom",
    "burpsuite",
    "ettercap",
    "arpspoof",
    // tcpdump and wireshark are blocked by default but can be enabled via YOLO mode
    "tcpdump",
    "wireshark",
];

// Denied patterns that require word-boundary matching (bare command names).
// These are checked with the same boundary logic as BANNED_COMMANDS to avoid
// false positives (e.g., "mkfs" should not match "wmkfs").
const DENIED_COMMANDS: &[&str] = &[
    // Disk / partition destruction
    "mkfs",
    "wipefs",
    // Kernel modifications
    "insmod",
    // User/group manipulation
    "useradd",
    "usermod",
    "groupadd",
    // System configuration
    "visudo",
    // Boot/firmware
    "grub-install",
    "efibootmgr",
];

// Denied patterns that represent command invocations with specific arguments.
// These should be checked against extracted command tokens, not as arbitrary substrings,
// to avoid false positives (e.g., "sudo " should not match "visudo ").
const DENIED_COMMAND_PATTERNS: &[&str] = &[
    // Privilege escalation commands
    "sudo ",
    "sudo\t",
    "su -",
    "su root",
    "doas ",
    // User/group manipulation
    "passwd ",
    // System configuration
    "crontab -",
];

// Denied patterns that use substring matching (composite patterns, arguments, paths).
// These remain as simple substring checks because they match specific dangerous
// command structures, not just command names.
const DENIED_PATTERNS: &[&str] = &[
    // Destructive filesystem operations
    "rm -rf /",
    "rm -r -f /",
    "rm -fr /",
    "rm -Rf /",
    "rmdir /",
    // Disk operations
    "dd if=",
    "shred /dev",
    // Device writes
    "> /dev/sd",
    "> /dev/nvme",
    "> /dev/vd",
    // Fork bomb
    ":(){ :|:&};:",
    // Privilege escalation
    "chmod -R 777 /",
    "chown -R",
    // Network exfiltration of sensitive files
    "curl.*etc/shadow",
    "wget.*etc/shadow",
    // History / credential file theft
    ".bash_history",
    ".ssh/id_",
    // Kernel modifications
    "modprobe -r",
    "sysctl -w",
    // Destructive git operations
    "git push --force",
    "git push -f ",
    "git push origin --delete",
    // More destructive patterns
    "rm -rf ~",
    "rm -rf $HOME",
    "rm -rf .",
    "chmod 000 /",
    "chmod -R 000",
    // Data exfiltration via pipes
    "> /dev/tcp",
    "bash -i >&",
    "/dev/tcp/",
    "/dev/udp/",
    "systemctl disable",
    "systemctl mask",
    "chattr +i",
];

/// Check if command is in the safe whitelist (exact match or with allowed args).
///
/// SEC-codemason-tools-core-002 (SECTASKS T-021): the whitelist is limited to
/// genuinely read-only commands and never auto-approves an interpreter,
/// build tool, or argument-taking executor. Any command containing a shell
/// separator (`;`, `|`, `&`, a backtick, `$(`) is never considered safe,
/// because the whitelist only inspects the first token and the separator
/// would let a payload follow a whitelisted prefix. Interpreter invocations
/// (`python3`, `node`, `sh`, `awk`, `sed`, ...) are deliberately absent and
/// therefore always go through the normal permission gate.
#[must_use]
pub fn is_safe_command(cmd: &str) -> bool {
    let trimmed = cmd.trim();
    // A separator, command substitution, or process substitution means the
    // command is a compound statement, not a single whitelisted invocation.
    if trimmed.contains(';')
        || trimmed.contains('|')
        || trimmed.contains('&')
        || trimmed.contains('`')
        || trimmed.contains("$(")
        || trimmed.contains('\n')
        || trimmed.contains('>')
        || trimmed.contains('<')
    {
        return false;
    }
    SAFE_COMMANDS.iter().any(|safe| {
        trimmed == *safe
            || trimmed
                .strip_prefix(safe)
                .is_some_and(|rest| rest.starts_with(' '))
    })
}

/// Returns the built-in safe commands allowlist.
///
/// These commands are auto-approved without user prompting (Layer 1).
#[must_use]
pub fn get_safe_commands() -> Vec<&'static str> {
    SAFE_COMMANDS.to_vec()
}

/// Returns the built-in banned commands, denied commands, denied command patterns, and denied patterns.
///
/// Used by the TUI to display the complete security policy in `/bash show`.
/// Returns: (`banned_commands`, `denied_commands`, `denied_command_patterns`, `denied_patterns`)
#[must_use]
pub fn get_builtin_lists() -> (
    Vec<&'static str>,
    Vec<&'static str>,
    Vec<&'static str>,
    Vec<&'static str>,
) {
    (
        BANNED_COMMANDS.to_vec(),
        DENIED_COMMANDS.to_vec(),
        DENIED_COMMAND_PATTERNS.to_vec(),
        DENIED_PATTERNS.to_vec(),
    )
}

/// Extract the bare heredoc delimiter from a line that contains `<<`.
///
/// Handles `<<EOF`, `<< EOF`, `<<'EOF'`, `<<"EOF"`, and `<<-EOF` variants.
/// Returns `None` if no heredoc marker is found.
fn extract_heredoc_delimiter(line: &str) -> Option<String> {
    let pos = line.find("<<")?;
    // <<- is allowed (strip leading tabs from body); skip the optional '-'
    let rest = line[pos + 2..].trim_start_matches('-').trim_start();
    let delimiter = if let Some(inner) = rest.strip_prefix('\'') {
        inner.split('\'').next()?.to_string()
    } else if let Some(inner) = rest.strip_prefix('"') {
        inner.split('"').next()?.to_string()
    } else {
        let end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | ')'))
            .unwrap_or(rest.len());
        rest[..end].to_string()
    };
    if delimiter.is_empty() {
        None
    } else {
        Some(delimiter)
    }
}

/// Return a copy of `cmd` with heredoc bodies removed.
///
/// The line containing the `<<` marker and the closing delimiter line are
/// kept so that the structural shell command is still present for subsequent
/// checks; only the body lines (the literal data) are dropped.  This
/// prevents heredoc content (e.g. Rust string literals containing `\nc\n`)
/// from producing false positives in the banned-command scan.
fn strip_heredoc_bodies(cmd: &str) -> String {
    let mut result = String::with_capacity(cmd.len());
    let mut iter = cmd.split('\n');
    'outer: while let Some(line) = iter.next() {
        if let Some(delimiter) = extract_heredoc_delimiter(line) {
            result.push_str(line);
            result.push('\n');
            // Skip body lines until the closing delimiter.
            for body_line in iter.by_ref() {
                if body_line.trim_end() == delimiter {
                    result.push_str(body_line);
                    result.push('\n');
                    continue 'outer;
                }
                // body content intentionally omitted
            }
        } else {
            result.push_str(line);
            result.push('\n');
        }
    }
    result
}

/// Extract command names from a shell command string.
///
/// Splits on shell operators (|, ;, &&, ||, &, newline) and extracts the first
/// token after each operator (or at the start). Returns a list of command names.
///
/// Examples:
/// - `"mkfs /dev/sda"` -> `["mkfs"]`
/// - `"ls | grep foo"` -> `["ls", "grep"]`
/// - `"cd tmp && mkfs"` -> `["cd", "mkfs"]`
fn extract_command_names(cmd: &str) -> Vec<String> {
    let mut commands = Vec::new();
    let mut current = String::new();
    let mut in_command = true;
    let mut chars = cmd.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            '|' | ';' | '&' | '\n' => {
                // Shell operator - extract command before it
                if in_command && !current.is_empty() {
                    commands.push(current.trim().to_string());
                }
                current.clear();
                in_command = true;
            }
            ' ' | '\t' => {
                // Whitespace - end of command name
                if in_command && !current.is_empty() {
                    commands.push(current.trim().to_string());
                    current.clear();
                    in_command = false;
                }
            }
            '\'' => {
                // Single-quoted string - skip until closing quote
                for qc in chars.by_ref() {
                    if qc == '\'' {
                        break;
                    }
                }
                in_command = false;
            }
            '"' => {
                // Double-quoted string - skip until closing quote (handle escapes)
                while let Some(qc) = chars.next() {
                    if qc == '\\' {
                        chars.next(); // skip escaped char
                    } else if qc == '"' {
                        break;
                    }
                }
                in_command = false;
            }
            _ => {
                if in_command {
                    current.push(c);
                }
            }
        }
    }

    // Add final command if present
    if in_command && !current.is_empty() {
        commands.push(current.trim().to_string());
    }

    commands
}

/// Check if command contains a denied command name with word-boundary matching.
///
/// Unlike `contains_banned_command()` which scans the entire command text,
/// this extracts actual command names (first token after shell operators)
/// and checks only those. This prevents false positives from command names
/// appearing in arguments or strings.
fn contains_denied_command(cmd: &str) -> bool {
    let cmd_stripped = strip_heredoc_bodies(cmd);
    let command_names = extract_command_names(&cmd_stripped);

    for cmd_name in command_names {
        let cmd_lower = cmd_name.to_lowercase();

        // Check denied command names (bare commands like "mkfs", "insmod")
        for denied in DENIED_COMMANDS {
            // Check if the command name exactly matches the denied command
            // or if it starts with the denied command followed by a non-alphanumeric
            // character (e.g., "mkfs.ext4" matches "mkfs")
            if cmd_lower == *denied {
                return true;
            }
            if let Some(rest) = cmd_lower.strip_prefix(denied)
                && let Some(first_char) = rest.chars().next()
                && !first_char.is_alphanumeric()
                && first_char != '_'
                && first_char != '-'
            {
                return true;
            }
        }

        // Check denied command patterns (commands with specific args like "sudo ", "su -")
        for pattern in DENIED_COMMAND_PATTERNS {
            // For patterns with trailing space, match command name with space
            // For patterns with arg (e.g., "su -"), match the full pattern
            if pattern.ends_with(' ') {
                let pattern_cmd = pattern.trim_end();
                if cmd_lower == pattern_cmd {
                    return true;
                }
            } else {
                // Pattern includes argument (e.g., "su -", "crontab -")
                // Reconstruct the command with potential arguments from original command
                if cmd_stripped.to_lowercase().contains(pattern) {
                    // Additional check: ensure it's a command invocation, not in a string
                    // This is a simplified check - full parsing would be complex
                    return true;
                }
            }
        }
    }

    false
}

/// Remove unquoted backslash escapes so `c\url` normalises to `curl` (SEC-029).
///
/// A shell strips backslashes before executing, so the literal substring scan in
/// [`contains_banned_command`] can be defeated by `c\url -s http://evil/x`. This
/// decodes a backslash before a non-special character (leaving the argument
/// separators themselves) so the denied/banned scan sees the effective command.
fn strip_unquoted_backslash_escapes(cmd: &str) -> String {
    let mut out = String::with_capacity(cmd.len());
    let mut chars = cmd.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(&next) = chars.peek()
            && next.is_ascii_alphanumeric()
        {
            // `\u` -> `u` (bash removes the backslash).
            out.push(next);
            chars.next();
        } else {
            out.push(c);
        }
    }
    out
}

/// Check if command uses a banned tool (e.g., curl, wget).
fn contains_banned_command(cmd: &str) -> bool {
    // Strip heredoc bodies first so that literal data inside a heredoc
    // (e.g. Rust string escapes like `\nc\n`) cannot trigger false positives.
    let cmd_stripped = strip_heredoc_bodies(cmd);
    // SEC-029: decode backslash escapes before scanning, so `c\url` cannot evade
    // the denylist (which bash would execute as `curl`).
    let cmd_stripped = strip_unquoted_backslash_escapes(&cmd_stripped);
    let cmd_lower = cmd_stripped.trim().to_lowercase();
    let bytes = cmd_lower.as_bytes();
    let clen = bytes.len();

    BANNED_COMMANDS.iter().any(|banned| {
        let banned_bytes = banned.as_bytes();
        let blen = banned_bytes.len();
        if clen < blen {
            return false;
        }
        // Require word boundaries: banned name must not be part of a longer identifier.
        // Characters that delimit command tokens: whitespace, |, ;, &, (, ), `, ', "
        let is_boundary = |b: u8| !b.is_ascii_alphanumeric() && b != b'_' && b != b'-';
        for i in 0..=(clen - blen) {
            if &bytes[i..i + blen] == banned_bytes {
                let before_ok = i == 0 || is_boundary(bytes[i - 1]);
                let after_ok = i + blen == clen || is_boundary(bytes[i + blen]);
                if before_ok && after_ok {
                    return true;
                }
            }
        }
        false
    })
}

/// Check if command tries to escape the working directory.
///
/// Rejects `cd`/`pushd` with `..`, `/`, `~`, `$HOME`, `${HOME}`, and on
/// Windows also rejects absolute paths like `C:\` or `\`.
fn is_directory_escape_attempt(cmd: &str, working_dir: &std::path::Path) -> bool {
    is_directory_escape_attempt_inner(cmd, working_dir, is_windows())
}

/// Inner implementation that accepts an explicit `on_windows` flag for testing.
fn is_directory_escape_attempt_inner(
    cmd: &str,
    working_dir: &std::path::Path,
    on_windows: bool,
) -> bool {
    let canonical_wd = working_dir
        .canonicalize()
        .unwrap_or_else(|_| working_dir.to_path_buf());

    for token in &["cd ", "pushd "] {
        // Find each occurrence of the token in the command. The iterator always
        // moves on: this runs before the command's timeout starts, so a loop
        // that stood still here would hang the agent for ever.
        for (abs_pos, _) in cmd.match_indices(token) {
            // Only treat it as a cd if it's at the start or after a shell separator
            let before = if abs_pos == 0 {
                b';'
            } else {
                cmd.as_bytes()[abs_pos - 1]
            };
            let is_after_separator = matches!(before, b';' | b'&' | b'|' | b'(' | b'\n' | b' ');
            if abs_pos == 0 || is_after_separator {
                let arg_start = abs_pos + token.len();
                // Extract the argument (up to next whitespace or ; & | )
                let arg = cmd[arg_start..]
                    .split([';', '&', '|', ')', '\n'])
                    .next()
                    .unwrap_or("")
                    .trim();
                // A quoted folder is judged by what is inside the quotes.
                let arg = match arg.chars().next() {
                    Some(quote @ ('"' | '\'')) => arg[1..].split(quote).next().unwrap_or(""),
                    _ => arg,
                };

                if arg.starts_with("..") {
                    return true;
                }
                if arg.starts_with('~') || arg.starts_with("$HOME") || arg.starts_with("${HOME}") {
                    return true;
                }
                if arg.starts_with('/') {
                    // Allow if the absolute path resolves to the working directory or a subdirectory
                    let target = std::path::Path::new(arg);
                    let canonical_target = target
                        .canonicalize()
                        .unwrap_or_else(|_| target.to_path_buf());
                    if !canonical_target.starts_with(&canonical_wd) {
                        return true;
                    }
                }

                // Windows-specific: reject absolute Windows paths and bare backslash
                if on_windows {
                    // Match drive-letter paths: C:\, D:\, etc.
                    let arg_bytes = arg.as_bytes();
                    if arg_bytes.len() >= 2
                        && arg_bytes[0].is_ascii_alphabetic()
                        && arg_bytes[1] == b':'
                    {
                        // This is a Windows absolute path like C:\Users - reject it
                        return true;
                    }
                    // Match bare backslash: \ (root of current drive)
                    if arg.starts_with('\\') {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// Pre-check command syntax without executing.
///
/// On Unix, uses `bash -n -c`. On Windows with Git Bash, uses the discovered
/// Git Bash executable with `-n -c`. On Windows with PowerShell, this check
/// is skipped entirely because PowerShell has its own runtime parser.
///
/// Returns error if syntax is invalid or the shell program cannot be found.
async fn validate_bash_syntax(cmd: &str) -> Result<()> {
    let shell = get_shell();

    // Skip syntax validation when using PowerShell (PowerShell has its own
    // parser and `-n` is a POSIX-shell-only concept).
    if !shell.is_posix() {
        return Ok(());
    }

    // Use the actual discovered shell program for syntax checking rather than
    // a hardcoded "sh" which may not exist on Windows (or may be a different
    // shell like dash on some Linux systems).
    let (program, args): (&OsStr, Vec<&OsStr>) = match shell {
        ShellType::Bash => (
            OsStr::new("bash"),
            vec![OsStr::new("-n"), OsStr::new("-c"), OsStr::new(cmd)],
        ),
        ShellType::GitBash(path) => (
            path.as_os_str(),
            vec![OsStr::new("-n"), OsStr::new("-c"), OsStr::new(cmd)],
        ),
        // FUNC-043: the caller already returned for non-POSIX shells above;
        // validate with `bash` rather than panicking if that ever changes.
        ShellType::PowerShell(_) => (
            OsStr::new("bash"),
            vec![OsStr::new("-n"), OsStr::new("-c"), OsStr::new(cmd)],
        ),
    };

    let mut check = Command::new(program);
    check
        .args(&args)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    shield_from_ctrl_c(check.as_std_mut());
    let result = tokio::time::timeout(SYNTAX_CHECK_TIMEOUT, check.output()).await;

    match result {
        Ok(Ok(output)) => {
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                bail!("Bash syntax error: {stderr}");
            }
            Ok(())
        }
        Ok(Err(e)) => bail!("Failed to check bash syntax: {e}"),
        Err(_) => bail!("Bash syntax check timed out"),
    }
}

// -- Wrapper script generation ----------------------------------------------

/// Build the wrapper script for a POSIX-compatible shell (Bash or Git Bash).
///
/// The wrapper:
/// 1. Sources the state file (restoring env vars and `CODEMASON_PWD`).
/// 2. Runs the user command by sourcing the temporary script file.
/// 3. Saves exported variables via `export -p`.
/// 4. Appends `CODEMASON_PWD='<cwd>'` as an unambiguous marker. The next command
///    sources this line, so the folder is quoted: unquoted, a space cut the path
///    short and the rest of the name ran as a command.
/// 5. Cleans up the temporary script file.
///
/// Steps 1 to 4 share one subshell: a child `bash` would take the command's `cd`
/// and `export` with it when it ends. The command may end that subshell itself
/// (`exit`, `set -e`), so an `EXIT` trap saves as well. Only a command that both
/// sets its own `EXIT` trap and ends the subshell keeps the earlier state.
/// The wrapper's names start with `CODEMASON_` because the command sees them.
pub fn build_posix_wrapper(state_file: &str, script_file: &str) -> String {
    // Use forward slashes even on Windows (Git Bash understands them)
    let state_file_posix = if is_windows() {
        to_posix_path(state_file)
    } else {
        state_file.to_string()
    };
    let script_file_posix = if is_windows() {
        to_posix_path(script_file)
    } else {
        script_file.to_string()
    };

    // Inside the wrapper's double quotes, so its own `"` are escaped.
    let quote = QUOTE_IN_SAVED_FOLDER.replace('"', "\\\"");

    // Escape the file paths so malicious characters in session IDs or temp
    // directories cannot break out of the generated wrapper script.
    let state_quoted = sh_quote_single(&state_file_posix);
    let script_quoted = sh_quote_single(&script_file_posix);

    format!(
        "CODEMASON_STATE_FILE={state_quoted}\n\
         CODEMASON_SCRIPT_FILE={script_quoted}\n\
         (\n\
         codemason_save_state() {{\n\
         set +eux\n\
         [ -z \"$CODEMASON_SAVED\" ] || return 0\n\
         CODEMASON_SAVED=1\n\
         export -p >| \"$CODEMASON_STATE_FILE\" || true\n\
         CODEMASON_DIR=\"$(pwd; printf x)\"\n\
         CODEMASON_DIR=\"${{CODEMASON_DIR%?x}}\"\n\
         CODEMASON_QUOTE=\"{quote}\"\n\
         CODEMASON_DIR=${{CODEMASON_DIR//\\'/$CODEMASON_QUOTE}}\n\
         printf \"CODEMASON_PWD='%s'\\n\" \"$CODEMASON_DIR\" >> \"$CODEMASON_STATE_FILE\"\n\
         }}\n\
         CODEMASON_SAVED=\n\
         trap '{{ codemason_save_state; }} 2>/dev/null' EXIT\n\
         if [ -f \"$CODEMASON_STATE_FILE\" ]; then\n\
         . \"$CODEMASON_STATE_FILE\" 2>/dev/null\n\
         cd \"${{CODEMASON_PWD:-}}\" 2>/dev/null || true\n\
         fi\n\
         . \"$CODEMASON_SCRIPT_FILE\"\n\
         {{ CODEMASON_EXIT_CODE=$?; codemason_save_state; }} 2>/dev/null\n\
         exit $CODEMASON_EXIT_CODE\n\
         )\n\
         CODEMASON_EXIT_CODE=$?\n\
         rm -f \"$CODEMASON_SCRIPT_FILE\"\n\
         exit $CODEMASON_EXIT_CODE\n"
    )
}

/// Build the wrapper script for PowerShell.
///
/// The wrapper:
/// 1. Reads the state file if it exists, restoring environment variables and
///    the saved directory.
/// 2. Executes the user command via `Invoke-Expression`.
/// 3. Saves all environment variables to the state file, one
///    `<base64 value> <name>` line each.
/// 4. Appends `CODEMASON_PWD=<cwd>`, the line `parse_cwd_from_state` reads.
/// 5. Cleans up the temporary script file.
/// 6. Exits with the user command's exit code.
///
/// The state file is read as data, never run: PowerShell does not dot-source a
/// `.state` file, the default execution policy blocks script files, and a folder
/// name such as `a; b` would run as a command. Values are base64 because they may
/// hold newlines. .NET reads and writes the file because Windows PowerShell's
/// own cmdlets do not default to UTF-8, which the parser needs.
///
/// The wrapper holds no double quotes, so passing it as a `-Command` argument
/// needs no escaping.
pub fn build_powershell_wrapper(state_file: &str, script_file: &str) -> String {
    // Escape the file paths so malicious characters in session IDs or temp
    // directories cannot break out of the generated wrapper script.
    let state_quoted = ps_quote_single(state_file);
    let script_quoted = ps_quote_single(script_file);

    // - `exit` in the user command ends the wrapper with that code once `finally`
    //   has run, so `finally` must not call `exit` itself.
    // - `$LASTEXITCODE` is empty when no native program ran, so the success of the
    //   last statement (`$?`) decides first. `Invoke-Expression` hides `$?`, hence
    //   the line added to the user command. It is skipped by `return` (a success)
    //   and by a syntax error (`$UserOk` stays empty, a failure).
    format!(
        "$ErrorActionPreference = 'Continue'\n\
         $StateFile = {state_quoted}\n\
         if (Test-Path -LiteralPath $StateFile) {{\n\
           foreach ($Line in [IO.File]::ReadAllLines($StateFile)) {{\n\
             if ($Line.StartsWith('CODEMASON_PWD=')) {{\n\
               Set-Location -LiteralPath $Line.Substring(14) -ErrorAction SilentlyContinue\n\
             }} else {{\n\
               try {{\n\
                 $Value, $Name = $Line -split ' ', 2\n\
                 $Value = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($Value))\n\
                 [Environment]::SetEnvironmentVariable($Name, $Value)\n\
               }} catch {{ }}\n\
             }}\n\
           }}\n\
         }}\n\
         $UserCmd = Get-Content -Raw {script_quoted} -Encoding UTF8\n\
         $UserOk = $null\n\
         $global:LASTEXITCODE = $null\n\
         try {{\n\
           Invoke-Expression ($UserCmd + [Environment]::NewLine + '$UserOk = $?')\n\
           if ($null -eq $UserOk) {{ $UserOk = $true }}\n\
         }} finally {{\n\
           $StateLines = @(Get-ChildItem Env: | ForEach-Object {{\n\
             [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($_.Value)) + ' ' + $_.Key\n\
           }})\n\
           $StateLines += 'CODEMASON_PWD=' + (Get-Location -PSProvider FileSystem).ProviderPath\n\
           [IO.File]::WriteAllLines($StateFile, [string[]]$StateLines)\n\
           Remove-Item -Force {script_quoted} -ErrorAction SilentlyContinue\n\
         }}\n\
         if ($UserOk) {{ exit 0 }}\n\
         if ($null -eq $LASTEXITCODE) {{ exit 1 }}\n\
         exit $LASTEXITCODE\n"
    )
}

tokio::task_local! {
    /// The lists that [`with_bash_lists`] puts in place of those of the process.
    static OWN_BASH_LISTS: Arc<BashLists>;
}

/// Run `fut` with `lists` in place of the bash allowlist and denylist of the
/// process, for a session that has rules of its own. `None` changes nothing.
///
/// The scope covers `fut` itself, not tasks it spawns with `tokio::spawn`.
pub async fn with_bash_lists<F: Future>(lists: Option<Arc<BashLists>>, fut: F) -> F::Output {
    match lists {
        Some(lists) => OWN_BASH_LISTS.scope(lists, fut).await,
        None => fut.await,
    }
}

tokio::task_local! {
    /// The values of [`with_command_env`].
    static COMMAND_ENV: Vec<(String, String)>;
}

/// Run `fut` so that every command which the `Bash` tool starts in it gets the
/// variables `env`. They are not part of the command and nothing expands them, so
/// they can hold untrusted text.
///
/// The scope covers `fut` itself, not tasks it spawns with `tokio::spawn`.
pub async fn with_command_env<F: Future>(env: Vec<(String, String)>, fut: F) -> F::Output {
    COMMAND_ENV.scope(env, fut).await
}

/// The variables of the [`with_command_env`] around the caller, for a backend that
/// starts commands itself.
#[must_use]
pub fn command_env() -> Vec<(String, String)> {
    COMMAND_ENV.try_with(Clone::clone).unwrap_or_default()
}

/// Whether the user allows the banned command `command`.
fn is_allowlisted(command: &str) -> bool {
    OWN_BASH_LISTS
        .try_with(|lists| lists.allows(command))
        .unwrap_or_else(|_| codemason_config::bash_lists::is_allowlisted(command))
}

/// The deny pattern of the user that `command` matches, if any.
fn matches_denylist(command: &str) -> Option<String> {
    OWN_BASH_LISTS
        .try_with(|lists| lists.denied_by(command))
        .unwrap_or_else(|_| codemason_config::bash_lists::matches_denylist(command))
}

/// Validate a shell command against all seven security layers.
///
/// This is the single canonical implementation of the ordered security checks
/// (safe-command log, banned tools, directory escape, denied command names,
/// denied patterns, user denylist, obfuscation, syntax). The syntax check runs
/// last because it is the only one that starts a process (`bash -n`, capped at
/// [`SYNTAX_CHECK_TIMEOUT`]): run earlier, a slow spawn on a loaded machine
/// rejected a dangerous command as "syntax check timed out" instead of naming
/// the layer that catches it. It is called once by
/// [`BashTool::execute`] before executing and by [`spawn_background_shell`]
/// before spawning a long-running process, so the two paths cannot drift
/// (ANTIPAT F-13).
pub async fn validate_shell_command(command: &str, working_dir: &std::path::Path) -> Result<()> {
    let shell = get_shell();

    if is_windows() && matches!(shell, ShellType::Bash) {
        bail!(
            "No suitable shell found on Windows. \
             Please install Git for Windows or PowerShell 7+."
        );
    }

    if is_safe_command(command) {
        tracing::debug!("Safe bash command auto-approved");
    }

    // SEC-codemason-tools-core-002 (SECTASKS T-021): banned-command check runs
    // before any whitelist-derived decision (deny-first ordering).
    if contains_banned_command(command) {
        if codemason_config::yolo::is_enabled() {
            tracing::warn!("YOLO mode: allowing banned command tool");
        } else if is_allowlisted(command) {
            // A bypass of the ban list must never be quieter than the YOLO
            // notices on the same code path.
            tracing::warn!("Banned command allowed by user allowlist");
        } else {
            bail!(
                "Command rejected: uses banned external tool (curl, wget, nc, telnet, axel, aria2c, lynx, w3m). \
                 These tools could exfiltrate data or connect to external systems."
            );
        }
    }

    if is_directory_escape_attempt(command, working_dir) {
        bail!(
            "Command rejected: attempts to escape working directory {}. \
             Use only relative paths (cd ./subdir, cd subdir).",
            working_dir.display()
        );
    }

    if contains_denied_command(command) {
        if codemason_config::yolo::is_enabled() {
            tracing::warn!("YOLO mode: allowing denied command name");
        } else {
            bail!(
                "Command rejected: uses dangerous command (mkfs, insmod, useradd, etc.). \
                 These commands could cause irreversible damage to the system."
            );
        }
    }

    for pattern in DENIED_PATTERNS {
        if command.contains(pattern) {
            if codemason_config::yolo::is_enabled() {
                tracing::warn!(pattern, "YOLO mode: allowing denied pattern");
            } else {
                bail!(
                    "Command rejected: contains dangerous pattern '{pattern}'. This pattern could cause irreversible damage to the system."
                );
            }
        }
    }

    if !codemason_config::yolo::is_enabled()
        && let Some(pattern) = matches_denylist(command)
    {
        bail!(
            "Command rejected: matches user-defined deny pattern '{pattern}'. \
             Use `/bash remove deny \"{pattern}\"` to remove this restriction."
        );
    }

    if !codemason_config::yolo::is_enabled() {
        validate_no_obfuscation(command)?;
    }

    validate_bash_syntax(command).await?;

    Ok(())
}

/// Build the argv + wrapper-script invocation for a shell, configured with the
/// working directory, null stdin, and piped stdout/stderr. Callers then add the
/// env vars / timeout / output as appropriate.
///
/// `wrapper` is the shell script that carries the user command plus any
/// persistent-shell bookkeeping. For Git Bash and PowerShell this is a
/// `.sh`/`.ps1` file written earlier; for native Bash it is also a script.
fn build_shell_command(shell: &ShellType, wrapper: &str, working_dir: &std::path::Path) -> Command {
    let mut cmd = match shell {
        ShellType::PowerShell(path) => {
            let mut cmd = Command::new(path);
            cmd.arg("-NoLogo")
                .arg("-NoProfile")
                .arg("-NonInteractive")
                .arg("-Command")
                .arg(wrapper);
            cmd
        }
        // Native Bash and Git Bash share the same invocation (argv
        // `-c <wrapper>`); they differ only in the program to execute.
        shell @ (ShellType::Bash | ShellType::GitBash(_)) => {
            let program: &std::ffi::OsStr = match shell {
                ShellType::Bash => "bash".as_ref(),
                ShellType::GitBash(path) => path.as_os_str(),
                // FUNC-043: PowerShell is handled by the outer match arm;
                // fall back to bash rather than panicking if that ever changes.
                ShellType::PowerShell(_) => "bash".as_ref(),
            };
            let mut cmd = Command::new(program);
            cmd.arg("-c").arg(wrapper);
            cmd
        }
    };
    cmd.current_dir(working_dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    // Run the direct child in its own process group so that a timeout can
    // SIGKILL the entire group (`killpg`). Without this, `kill_on_drop` only
    // terminates the direct `bash`, leaving orphaned grandchildren (e.g. a
    // deadlocked `cargo test` binary that holds a mutex) alive and still
    // consuming CPU / holding locks after the timeout fires.
    #[cfg(unix)]
    cmd.process_group(0);
    shield_from_ctrl_c(cmd.as_std_mut());
    cmd
}

/// Whether this process handles Ctrl+C, see [`handle_ctrl_c_here`].
static CTRL_C_IS_HANDLED: AtomicBool = AtomicBool::new(false);

/// Keep Ctrl+C from the commands that start from now on, for a process that
/// handles it and stops them itself.
///
/// A terminal sends Ctrl+C to all its programs, so a command could end before
/// this process has seen it, and look like one that failed. In a process that
/// does not handle Ctrl+C the commands must get it: nothing else ends them.
pub fn handle_ctrl_c_here() {
    CTRL_C_IS_HANDLED.store(true, Ordering::Relaxed);
}

/// Keep Ctrl+C from the program that `cmd` starts, and from what that starts,
/// if this process handles it (see [`handle_ctrl_c_here`]).
///
/// # Arguments
///
/// * `cmd` - a command that is not started yet.
pub fn shield_from_ctrl_c(cmd: &mut std::process::Command) {
    if !CTRL_C_IS_HANDLED.load(Ordering::Relaxed) {
        return;
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(cmd, 0);
    #[cfg(windows)]
    {
        // Such a group ignores Ctrl+C.
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
        std::os::windows::process::CommandExt::creation_flags(cmd, CREATE_NEW_PROCESS_GROUP);
    }
}

/// SIGKILL every process in the process group whose leader is `pgid`.
///
/// The direct child is spawned in its own process group (see
/// [`build_shell_command`]). When a foreground command times out, killing the
/// whole group guarantees that orphaned grandchildren - most importantly a
/// deadlocked `cargo test --workspace` binary that inherited the pipe
/// write-ends and is stuck holding a mutex - are terminated too, not just the
/// direct `bash`. Returns an error if the group no longer exists (it may
/// already have exited by the time the timeout fires).
///
/// A `pgid` of `0` or a negative value is treated as "not armed": `killpg(0,
/// SIGKILL)` signals codemason's *own* process group, which would kill the agent
/// (FUNC-014). Both are refused without sending a signal.
#[cfg(unix)]
#[allow(unsafe_code)] // approved: killpg has no safe std alternative (see AGENTS-LANGUAGE.md)
fn kill_process_group(pgid: i32) -> std::io::Result<()> {
    if pgid <= 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("refusing to killpg with pgid {pgid} (own process group)"),
        ));
    }
    // SAFETY: libc::killpg takes a plain C int and has no pointer arguments; no
    // invariants are required of the caller beyond a valid process-group id,
    // which the guard above enforces.
    let ret = unsafe { libc::killpg(pgid, libc::SIGKILL) };
    if ret == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Start killing a shell child and every process it started.
///
/// The child is spawned in its own process group ([`build_shell_command`]), so
/// on Unix the whole group is signalled: killing only the direct `bash` leaves
/// a `npm run dev` or `sleep & wait` grandchild running, holding its port and
/// the output pipes. Windows has no process groups, and Git for Windows'
/// `bash.exe` is itself a launcher for the real shell, so `taskkill /T` ends
/// the tree. Best effort: the caller still awaits the child's exit.
///
/// Returns `true` when the direct child was killed as well. `false` means that
/// `taskkill` needs longer than `limit`: it goes on, and ends the direct child
/// itself. The caller must then keep the child (dropping it kills it), because
/// without it `taskkill` no longer finds the rest of the tree. It should kill
/// the child after [`TASKKILL_GRACE`] in case `taskkill` failed.
// reason: crate-visible in the lib; flagged only when bash.rs is re-included
// into the test crate via #[path], where the enclosing module is private.
#[allow(clippy::redundant_pub_crate)]
pub(crate) fn start_kill_tree(
    child: &mut tokio::process::Child,
    limit: std::time::Duration,
) -> bool {
    if let Some(pid) = child.id()
        && !kill_descendants(pid, limit)
    {
        return false;
    }
    // INTENTIONAL: the child may already have exited
    let _ = child.start_kill();
    true
}

/// Kill a blocking (`std`) child and every process it started.
///
/// The synchronous twin of `start_kill_tree`, for callers that spawn with
/// [`std::process::Command`]. On Unix the child must have been spawned as the
/// leader of its own process group (`CommandExt::process_group(0)`); otherwise
/// only the direct child is killed. Best effort: the caller still waits for
/// the child. If `taskkill` is slow on Windows, this blocks until it has ended
/// the child, for at most `TASKKILL_GRACE` longer.
///
/// # Arguments
///
/// * `child` - the running child to kill, with its descendants.
pub fn kill_std_child_tree(child: &mut std::process::Child) {
    kill_std_child_tree_within(child, TASKKILL_TIMEOUT);
}

/// [`kill_std_child_tree`] with the time `taskkill` gets as a parameter.
fn kill_std_child_tree_within(child: &mut std::process::Child, limit: std::time::Duration) {
    if !kill_descendants(child.id(), limit) {
        wait_for_taskkill(|| child.try_wait());
    }
    // INTENTIONAL: the child may already have exited
    let _ = child.kill();
}

/// The longest a kill blocks its caller while `taskkill` runs.
// reason: see `start_kill_tree`
#[allow(clippy::redundant_pub_crate)]
pub(crate) const TASKKILL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// How long a `taskkill` that passed [`TASKKILL_TIMEOUT`] gets to end the direct
/// child before that child is killed without it.
// reason: see `start_kill_tree`
#[allow(clippy::redundant_pub_crate)]
pub(crate) const TASKKILL_GRACE: std::time::Duration = std::time::Duration::from_secs(30);

/// Block until `try_wait` reports the direct child's exit, for at most
/// [`TASKKILL_GRACE`].
fn wait_for_taskkill(
    mut try_wait: impl FnMut() -> std::io::Result<Option<std::process::ExitStatus>>,
) {
    let deadline = Instant::now() + TASKKILL_GRACE;
    while matches!(try_wait(), Ok(None)) && Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Signal the process tree rooted at `pid`: its process group on Unix, its
/// whole tree through `taskkill /T` on Windows. Best effort, and blocks for at
/// most `limit`.
///
/// Returns `false` when `taskkill` was still running then. It finds the tree
/// through `pid`, so that process must be left to it.
///
/// On Windows it does not reach the programs that come with Git for Windows
/// (`sleep`, a nested `bash`) and what they started: such a program replaces
/// the process that started it, so the tree has a gap there. Other programs
/// (`cargo`, `node`, `python`) are found.
fn kill_descendants(pid: u32, limit: std::time::Duration) -> bool {
    #[cfg(unix)]
    {
        let _ = limit; // INTENTIONAL: a signal needs no waiting
        if let Ok(pgid) = i32::try_from(pid) {
            // INTENTIONAL: the group may already have exited
            let _ = kill_process_group(pgid);
        }
    }
    #[cfg(windows)]
    {
        // INTENTIONAL: best effort; the caller's direct kill still runs
        let started = std::process::Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        let deadline = Instant::now() + limit;
        if let Ok(mut taskkill) = started {
            while matches!(taskkill.try_wait(), Ok(None)) {
                if Instant::now() >= deadline {
                    return false;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    }
    true
}

/// Describe a process exit status for the tool result.
///
/// Returns the numeric exit code for a normal exit, or a human-readable
/// description for an abnormal termination (e.g. killed by a signal such as
/// SIGKILL from the OOM killer). This ensures the tool always reports *why* a
/// command ended, whether it completed normally or was terminated.
fn describe_exit_status(status: &std::process::ExitStatus) -> String {
    if let Some(code) = status.code() {
        return code.to_string();
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return format!("killed by signal {sig}");
        }
    }
    "abnormal termination".to_string()
}

/// Truncate very long command output, keeping the first 15k + last 15k chars
/// (CC1-T7). Returns the input unchanged when it fits within the budget.
///
/// `dropped_lines` is the number of lines the capture discarded between each
/// stream's head and tail (see [`SharedCapture::dropped_lines`]); those lines
/// always fall inside the omitted middle and are added to its count.
fn truncate_output(content: String, dropped_lines: usize) -> String {
    const FIRST_CHARS: usize = 15_000;
    const LAST_CHARS: usize = 15_000;
    const MAX_OUTPUT: usize = FIRST_CHARS + LAST_CHARS + 1000; // allow for separator

    if content.len() <= MAX_OUTPUT {
        return content;
    }

    // Find valid UTF-8 char boundaries near the target split points.
    let first_end = {
        let mut i = FIRST_CHARS.min(content.len());
        while i > 0 && !content.is_char_boundary(i) {
            i -= 1;
        }
        i
    };
    let first_part = &content[..first_end];
    let last_start = if content.len() - first_end > LAST_CHARS {
        let mut j = content.len() - LAST_CHARS;
        while j < content.len() && !content.is_char_boundary(j) {
            j += 1;
        }
        j
    } else {
        content.len()
    };
    let last_part = &content[last_start..];

    let omitted_lines = content[first_end..last_start].lines().count() + dropped_lines;
    format!(
        "{}\n\n... ({} lines omitted) ...\n\n{}",
        first_part, omitted_lines, last_part
    )
}

/// Run a foreground command to completion, capturing bounded stdout/stderr.
///
/// `tokio::process::Command::output()` waits for EOF on both stdout and stderr
/// pipes in addition to child exit. A long-running command such as
/// `cargo test --workspace` spawns test binaries that inherit those pipe
/// write-ends; when the direct child exits but a grandchild still holds a pipe
/// open, EOF never arrives and `output()` blocks forever even though the
/// command has finished.
///
/// This helper instead:
/// 1. Spawns the child and takes its stdout/stderr.
/// 2. Drains both pipes concurrently into bounded buffers for the whole run, so
///    heavy output is captured incrementally rather than discarded.
/// 3. Waits for the *direct child* to exit via [`tokio::process::Child::wait`],
///    which does not wait for pipe EOF.
/// 4. Gives the readers a short bounded window to flush any tail output that
///    was still in flight, then returns whatever was captured. If a grandchild
///    still holds a pipe open, the window expires and we return partial output
///    rather than hanging.
///
/// Dropping the future before the command ended kills its whole process tree
/// (see [`KillTreeOnDrop`]).
///
/// Captured stdout/stderr are written into `capture` so that a timeout handler
/// can still read back whatever partial output the command produced *before* it
/// was cancelled (see the `tokio::select!` in `BashTool::execute`).
async fn run_with_output(mut cmd: Command, capture: Arc<SharedCapture>) -> Result<RanOutput> {
    let mut running = KillTreeOnDrop {
        child: None,
        limit: TASKKILL_TIMEOUT,
    };
    let child = running.child.insert(cmd.spawn()?);
    let child_pid = child.id();
    running_commands().extend(child_pid);
    // Record the process-group id in the shared capture (not a thread-local:
    // tokio may resume this future and the timeout handler on different
    // worker threads, so the value must cross threads).
    if let Some(pid) = child_pid {
        let _ = capture.pgid.set(pid); // INTENTIONAL: OnceLock set race is benign
    }
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let mut tasks = Vec::new();
    if let Some(mut s) = stdout {
        let cap = Arc::clone(&capture);
        tasks.push(tokio::spawn(async move {
            let mut chunk = [0u8; 8192];
            loop {
                match s.read(&mut chunk).await {
                    Ok(0) => break, // EOF
                    Ok(n) => SharedCapture::append(&cap.stdout, &chunk[..n]),
                    Err(_) => break,
                }
            }
        }));
    }
    if let Some(mut s) = stderr {
        let cap = Arc::clone(&capture);
        tasks.push(tokio::spawn(async move {
            let mut chunk = [0u8; 8192];
            loop {
                match s.read(&mut chunk).await {
                    Ok(0) => break, // EOF
                    Ok(n) => SharedCapture::append(&cap.stderr, &chunk[..n]),
                    Err(_) => break,
                }
            }
        }));
    }

    let status = wait_and_forget(child).await?;

    // Bounded drain window: give the readers a moment to flush any output that
    // was still in flight when the child exited. If a grandchild inherited the
    // pipe write-end, EOF never arrives and the window simply expires.
    let _ = tokio::time::timeout(
        // INTENTIONAL: bounded drain window; expiry is the expected outcome
        std::time::Duration::from_secs(POST_EXIT_DRAIN_TIMEOUT_SECS),
        async {
            for t in &mut tasks {
                let _ = t.await; // INTENTIONAL: reader task is drained, not checked
            }
        },
    )
    .await;

    // If the readers are still blocked (a grandchild holds a pipe open), stop
    // them so they do not leak as background tasks.
    for t in tasks {
        t.abort();
    }

    Ok(RanOutput {
        output: std::process::Output {
            status,
            stdout: capture.stdout_str().into_bytes(),
            stderr: capture.stderr_str().into_bytes(),
        },
    })
}

/// A shell child whose whole process tree is killed when this is dropped
/// before the child was waited for: the command timed out or was cancelled, or
/// the process is exiting.
///
/// Once the child was waited for this does nothing. Its pid, which can belong
/// to another process by then, is gone from the handle, and what the command
/// left running in the background goes on.
///
/// When `taskkill` needs longer than `limit`, a thread keeps the child until it
/// is gone: the child is spawned with `kill_on_drop`, so dropping it here would
/// hide the rest of the tree from `taskkill`.
struct KillTreeOnDrop {
    child: Option<tokio::process::Child>,
    limit: std::time::Duration,
}

impl Drop for KillTreeOnDrop {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take()
            && let Some(pid) = child.id()
        {
            let is_killed = start_kill_tree(&mut child, self.limit);
            running_commands().remove(&pid);
            if !is_killed {
                // INTENTIONAL: without a thread the child is dropped, and so killed
                let _ = std::thread::Builder::new()
                    .name("taskkill-wait".to_string())
                    .spawn(move || wait_for_taskkill(|| child.try_wait()));
            }
        }
    }
}

/// The pids of the foreground commands that were not waited for yet, for
/// [`kill_running_commands`]. A pid in here cannot belong to another process.
fn running_commands() -> MutexGuard<'static, BTreeSet<u32>> {
    static RUNNING: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Wait for `child` and take it out of [`running_commands`] under one lock: its
/// pid is free once it was waited for.
async fn wait_and_forget(
    child: &mut tokio::process::Child,
) -> std::io::Result<std::process::ExitStatus> {
    let pid = child.id();
    std::future::poll_fn(|cx| {
        let mut running = running_commands();
        let status = std::pin::pin!(child.wait()).poll(cx);
        if let (true, Some(pid)) = (status.is_ready(), pid) {
            running.remove(&pid);
        }
        status
    })
    .await
}

/// Kill the foreground commands of this process and every program they
/// started, for a process that is about to exit without unwinding: nothing is
/// dropped then, which is what kills them otherwise. Best effort.
///
/// # Arguments
///
/// * `limit` - how long this may block. Only Windows needs time, and its
///   `taskkill` goes on after this process has exited.
pub fn kill_running_commands(limit: std::time::Duration) {
    let deadline = Instant::now() + limit;
    for pid in running_commands().iter() {
        kill_descendants(*pid, deadline.saturating_duration_since(Instant::now()));
    }
}

/// The result of a foreground command execution: the captured output.
struct RanOutput {
    output: std::process::Output,
}

/// Result of a foreground command run raced against a timeout.
///
/// `output` carries the captured (possibly empty) output and exit status;
/// `partial_stdout`/`partial_stderr` hold whatever was captured before a
/// timeout cancelled the command, and `timed_out` distinguishes a real
/// completion from a timeout so the caller can report it as a failure.
struct PartialOutput {
    output: std::process::Output,
    partial_stdout: String,
    partial_stderr: String,
    /// Lines the capture discarded between head and tail (see
    /// [`SharedCapture::dropped_lines`]), passed to [`truncate_output`].
    dropped_lines: usize,
    timed_out: bool,
}

/// Shared state between `run_with_output` and its timeout handler.
///
/// Held behind an [`Arc`] so that, if the running command is cancelled by a
/// timeout, the buffers and process-group id remain accessible and the partial
/// output captured so far can be surfaced in the timeout error instead of being
/// lost.
#[derive(Default)]
struct SharedCapture {
    stdout: Arc<Mutex<StreamCapture>>,
    stderr: Arc<Mutex<StreamCapture>>,
    /// Process-group id (== direct child PID) recorded by `run_with_output`
    /// after spawn, for the log of the timeout handler. Never kill through it:
    /// the child may have been waited for, see [`KillTreeOnDrop`].
    /// A `OnceLock` shared via `Arc` is required because tokio may poll the
    /// writer and the timeout handler on different worker threads.
    pgid: std::sync::OnceLock<u32>,
}

impl SharedCapture {
    /// Create an empty capture with fresh buffers.
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Append `chunk` to the stream capture `buf` (see [`StreamCapture::push`]).
    fn append(buf: &Mutex<StreamCapture>, chunk: &[u8]) {
        Self::lock(buf).push(chunk);
    }

    /// Snapshot the captured stdout (head followed by tail) as lossy UTF-8.
    fn stdout_str(&self) -> String {
        Self::lock(&self.stdout).to_lossy_string()
    }

    /// Snapshot the captured stderr (head followed by tail) as lossy UTF-8.
    fn stderr_str(&self) -> String {
        Self::lock(&self.stderr).to_lossy_string()
    }

    /// Total lines discarded between head and tail across both streams.
    fn dropped_lines(&self) -> usize {
        Self::lock(&self.stdout).dropped_lines + Self::lock(&self.stderr).dropped_lines
    }

    /// Lock a stream buffer, recovering from poisoning.
    fn lock(buf: &Mutex<StreamCapture>) -> std::sync::MutexGuard<'_, StreamCapture> {
        buf.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Bounded capture of one output stream: a fixed head plus a rolling tail.
///
/// The first [`MAX_CAPTURE_BYTES`] go to `head`; later bytes go to `tail`,
/// which keeps only the last [`TAIL_CAPTURE_BYTES`]. Bytes evicted from the
/// tail are discarded, and the newlines among them are counted in
/// `dropped_lines` so the rendered omitted-lines count covers the whole stream.
#[derive(Default)]
struct StreamCapture {
    head: Vec<u8>,
    tail: std::collections::VecDeque<u8>,
    dropped_lines: usize,
}

impl StreamCapture {
    /// Append `chunk`, filling the head first and then the rolling tail.
    fn push(&mut self, chunk: &[u8]) {
        let room = MAX_CAPTURE_BYTES.saturating_sub(self.head.len());
        let (to_head, rest) = chunk.split_at(chunk.len().min(room));
        self.head.extend_from_slice(to_head);
        self.tail.extend(rest);
        let excess = self.tail.len().saturating_sub(TAIL_CAPTURE_BYTES);
        if excess > 0 {
            self.dropped_lines += self.tail.drain(..excess).filter(|&b| b == b'\n').count();
        }
    }

    /// Render head followed by tail as lossy UTF-8.
    fn to_lossy_string(&self) -> String {
        let mut bytes = Vec::with_capacity(self.head.len() + self.tail.len());
        bytes.extend_from_slice(&self.head);
        bytes.extend(&self.tail);
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

/// Spawn a long-running shell command for background execution.
///
/// The returned [`tokio::process::Child`] has stdin closed, stdout/stderr
/// piped, and `kill_on_drop(true)` so dropping the handle terminates the
/// process. The command is validated through [`validate_shell_command`] before
/// spawning.
pub async fn spawn_background_shell(
    command: &str,
    working_dir: &std::path::Path,
) -> Result<tokio::process::Child> {
    validate_shell_command(command, working_dir).await?;
    let _permit = crate::resource::acquire_process_permit().await?;
    let shell = get_shell();
    let mut cmd = build_shell_command(shell, command, working_dir);
    Ok(cmd.spawn()?)
}

#[async_trait::async_trait]
impl Tool for BashTool {
    fn name(&self) -> &'static str {
        "Bash"
    }

    /// Returns a human-readable description of what the tool does.
    fn description(&self) -> &'static str {
        "Execute a shell command and return its stdout and stderr. The first \
         command runs in the agent's working directory. `cd` and `export` carry \
         over to later commands, so do not repeat a `cd`; `bash_reset` returns \
         to the working directory. Required parameter: `command` \
         (string). Optional: `timeout` in seconds (integer, default 120). The \
         command is validated by a 7-layer security model: safe-command \
         whitelist, banned-command checks, denied patterns, directory-escape \
         prevention, syntax validation, obfuscation detection, and user \
         allowlist/denylist. Long-running or interactive commands may need a \
         higher timeout. NOT for reading or editing files: use `read` to view a \
         file and `Edit`/`multi_edit`/`Write` to change one. `cat`, `head`, \
         `sed -i`, `sed -n`, `awk`, `perl -pi`, `tee` and `>` redirection are \
         not substitutes - they skip the read cache, the stale-file guard, the \
         snapshot, and the diff."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "command": {
                    "type": "string",
                    "description": "REQUIRED. Shell command to execute."
                },
                "timeout": {
                    "type": "integer",
                    "description": "Timeout in seconds (default: 120)"
                }
            },
            "required": ["command"],
            "additionalProperties": false
        })
    }

    /// `bash:execute`, not the tool's own name (FR-028).
    ///
    /// `Bash` reports the family `bash:execute`, which is permission vocabulary
    /// and unchanged by the rename: a `"permission": "bash"` rule written before
    /// it keeps governing this tool. The family looks like a missed migration
    /// and is the requirement.
    fn permission_category(&self) -> &'static str {
        "bash:execute"
    }

    /// Executes a shell command.
    ///
    /// On Unix, uses `bash -c`. On Windows, uses Git Bash (preferred) or
    /// PowerShell as a fallback. All 7 security layers are enforced
    /// regardless of the underlying shell.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The `command` parameter is missing or invalid
    /// - The command contains a dangerous pattern (e.g., `rm -rf /`, `mkfs`, `dd if=`)
    /// - No suitable shell is found on Windows
    /// - The command fails to execute (command not found, permission denied, etc.)
    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let command = input["command"]
            .as_str()
            .context("Missing required 'command' parameter")?;
        let timeout_secs = input["timeout"].as_u64().unwrap_or(DEFAULT_TIMEOUT_SECS);

        // -- Determine shell ---------------------------------------------
        let shell = get_shell();

        tracing::info!(
            command = %crate::sanitize::redact_secrets(command),
            working_dir = %ctx.working_dir.display(),
            shell = ?shell,
            "Executing bash command"
        );

        // -- Security checks (all 7 layers, shell-agnostic) ---------------
        //
        // ANTIPAT F-13: the ordered security checks live in exactly one place,
        // `validate_shell_command`, shared with the background-spawn path so
        // the two copies cannot drift. It also performs the "no suitable shell
        // on Windows" guard and the safe-command log.
        validate_shell_command(command, &ctx.working_dir).await?;

        // Acquire a process-spawn permit to bound concurrency.
        let _permit = crate::resource::acquire_process_permit().await?;

        // -- Persistent shell state ---------------------------------------
        let state_file = state_file_path(&ctx.session_id);
        let script_file = script_file_path(&ctx.session_id, shell)?;

        // Write the user command to the temporary script file.
        std::fs::write(&script_file, command)
            .context("Failed to write command to temporary script file")?;
        // SEC-codemason-tools-core-004 (SECTASKS T-054): the state file holds
        // `export -p` output (API keys), so both scratch files are owner-only.
        if !restrict_to_owner(Path::new(&script_file)) {
            tracing::warn!("failed to restrict bash script scratch file to owner");
        }

        // Build the appropriate wrapper script for the detected shell.
        let wrapper = match shell {
            ShellType::Bash | ShellType::GitBash(_) => {
                build_posix_wrapper(&state_file, &script_file)
            }
            ShellType::PowerShell(_) => build_powershell_wrapper(&state_file, &script_file),
        };

        // -- sudo askpass broker ------------------------------------------
        // On POSIX systems, install an askpass helper so that any `sudo`
        // invocation inside the command (including in child scripts) routes
        // its password prompt through codemason's question dialog instead of
        // hanging on the controlling tty. See `askpass` module docs.
        let mut broker = crate::askpass::AskPassBroker::start(&ctx.session_id);
        let start = Instant::now();
        // The select! below converts a timeout into a `PartialOutput` with
        // `timed_out: true`, so the outer `Err` variant is unreachable: it is
        // only a genuine spawn/io failure from `run_with_output`.
        let result: Result<Result<PartialOutput, anyhow::Error>, std::convert::Infallible> =
            match shell {
                ShellType::Bash | ShellType::GitBash(_) | ShellType::PowerShell(_) => {
                    // Build the wrapper invocation. For the foreground tool the
                    // wrapper script carries the user command + persistent-shell
                    // bookkeeping; askpass env vars are added below.
                    let mut cmd = build_shell_command(shell, &wrapper, &ctx.working_dir);
                    cmd.envs(command_env());
                    // `build_shell_command` detaches stdin from the tty so nothing
                    // can block on it; sudo is handled via SUDO_ASKPASS instead.
                    // `run_with_output` ends the whole process tree when it is
                    // dropped before the command ended (the timeout below, or a
                    // cancelled caller), so no grandchild such as a deadlocked
                    // `cargo test` binary goes on. `kill_on_drop(true)` alone
                    // would end only the direct `bash`.
                    if let Some(ref mut b) = broker {
                        for (k, v) in b.env_vars() {
                            cmd.env(k, v);
                        }
                        b.spawn_watcher(ctx.session_id.clone(), Arc::clone(&ctx.event_bus));
                    }
                    let capture = SharedCapture::new();
                    let mut cmd = Box::pin(run_with_output(cmd, Arc::clone(&capture)));
                    // Race the command against the timeout. On timeout we retain
                    // `capture` so the partial stdout/stderr the command produced
                    // before cancellation can be surfaced in the error message.
                    let timed_out: Result<
                        Result<PartialOutput, anyhow::Error>,
                        std::convert::Infallible,
                    > = tokio::select! {
                        // Carry the inner result (real completion or command
                        // error) through untouched, wrapping the output into a
                        // `PartialOutput` with empty partial buffers and
                        // `timed_out: false` (the timeout arm below assembles
                        // the partial-output variant instead of an outer Err).
                        r = &mut cmd => Ok(r.map(|o| PartialOutput {
                            output: o.output,
                            partial_stdout: String::new(),
                            partial_stderr: String::new(),
                            dropped_lines: capture.dropped_lines(),
                            timed_out: false,
                        })),
                        // Infallible: the sleep arm only marks the timeout; the
                        // partial output is assembled below from `capture`.
                        _ = tokio::time::sleep(std::time::Duration::from_secs(timeout_secs)) => {
                            Ok(Ok(PartialOutput {
                                output: std::process::Output {
                                    status: std::process::ExitStatus::default(),
                                    stdout: Vec::new(),
                                    stderr: Vec::new(),
                                },
                                partial_stdout: capture.stdout_str(),
                                partial_stderr: capture.stderr_str(),
                                dropped_lines: capture.dropped_lines(),
                                timed_out: true,
                            }))
                        }
                    };

                    // -- Timeout cleanup --------------------------------------
                    // Dropping the command kills its process tree, unless the
                    // shell had already ended. A timeout in the drain window
                    // after the shell exited therefore leaves a grandchild that
                    // holds the pipe running, on purpose: signalling the stored
                    // pgid once the shell was reaped could hit a reused pid.
                    drop(cmd);
                    if matches!(&timed_out, Ok(Ok(o)) if o.timed_out) {
                        tracing::warn!(pgid = capture.pgid.get(), "command timed out");
                    }

                    timed_out
                }
            };
        // Tear down the askpass broker (cancels the watcher, removes temp
        // files) once the command has finished.
        if let Some(b) = broker {
            b.stop();
        }

        let elapsed_ms = start.elapsed().as_millis() as u64;

        // After execution, read the saved cwd and publish ShellCwdChanged.
        // The state file is `export -p` output (SEC-codemason-tools-core-004 /
        // SECTASKS T-054), so restrict it before anything can read it.
        if !restrict_to_owner(Path::new(&state_file)) {
            tracing::warn!("failed to restrict bash state file to owner");
        }
        if let Ok(state_content) = std::fs::read_to_string(&state_file)
            && let Some(cwd) = parse_cwd_from_state(&state_content)
        {
            ctx.event_bus.publish(Event::ShellCwdChanged {
                session_id: ctx.session_id.clone(),
                cwd,
            });
        }

        match result {
            Ok(Ok(output)) if output.timed_out => {
                // The command exceeded the timeout and its whole process group
                // was killed (see the `kill_process_group` cleanup above). This
                // is reported as a *failure*, not a successful completion, so
                // the agent loop records `ToolCallStatus::Error` and the LLM is
                // prompted to investigate why the command stalled (e.g. a
                // `cargo test --workspace` binary deadlocked holding a mutex)
                // rather than treating a hung run as a clean success.
                let redacted = crate::sanitize::redact_secrets(command);
                // Surface whatever partial output the command produced before
                // it was killed, so the agent can see how far it got.
                let mut partial = String::new();
                if !output.partial_stdout.is_empty() {
                    partial.push_str(&output.partial_stdout);
                }
                if !output.partial_stderr.is_empty() {
                    if !partial.is_empty() {
                        partial.push('\n');
                    }
                    partial.push_str("[stderr]\n");
                    partial.push_str(&output.partial_stderr);
                }
                let partial = truncate_output(partial, output.dropped_lines);
                // SEC-codemason-tools-core-005 (SECTASKS T-042): the partial
                // buffer is raw command output - a command that prints a
                // credential and then stalls (`gh auth token; sleep 600`) would
                // otherwise embed it in the tool result, which is persisted to
                // SQLite and forwarded to the provider. Redact before it leaves.
                let partial = crate::sanitize::redact_secrets(&partial);
                let partial_note = if partial.is_empty() {
                    " No output was captured before the timeout.".to_string()
                } else {
                    format!("\nPartial output captured before timeout:\n{partial}")
                };
                Err(anyhow::anyhow!(
                    "Command timed out after {timeout_secs} seconds and was killed. \
                     The command did not complete within the timeout; investigate the \
                     reason it stalled. Command: {redacted}{partial_note}"
                ))
            }
            Ok(Ok(output)) => {
                let stdout = String::from_utf8_lossy(&output.output.stdout);
                let stderr = String::from_utf8_lossy(&output.output.stderr);
                let exit_code = output.output.status.code().unwrap_or(-1);
                let exit_desc = describe_exit_status(&output.output.status);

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

                let content = truncate_output(content, output.dropped_lines);
                // SEC-codemason-tools-core-005 (SECTASKS T-042): redact secrets
                // from the normal completion path too - the content is captured
                // into the session store and re-sent to the model.
                let content = crate::sanitize::redact_secrets(&content).to_string();
                let line_count = content.lines().count();
                Ok(ToolOutput {
                    content: format!(
                        "Exit code: {exit_desc}\nDuration: {elapsed_ms}ms\n\n{content}"
                    ),
                    metadata: Some(json!({
                        "exit_code": exit_code,
                        "exit_status": exit_desc,
                        "duration_ms": elapsed_ms,
                        "line_count": line_count,
                    })),
                })
            }
            Ok(Err(e)) => Err(anyhow::anyhow!(
                "Failed to execute command: {e}. Check that the command exists and is accessible."
            )),
        }
    }
}

/// Rejects commands that attempt to bypass the denylist via encoding,
/// eval, or dynamic variable expansion tricks.
fn validate_no_obfuscation(command: &str) -> Result<()> {
    // base64 decode piped into shell
    if command.contains("base64") && (command.contains("| bash") || command.contains("| sh")) {
        bail!("Command rejected: base64-decode-to-shell pattern detected.");
    }

    // Python/perl one-liners executing encoded payloads
    if (command.contains("python") || command.contains("perl"))
        && (command.contains("exec(") || command.contains("eval("))
    {
        bail!("Command rejected: dynamic eval/exec in scripting language.");
    }

    // $'\xNN' hex escape sequences used to build commands
    if command.contains("$'\\x") {
        bail!("Command rejected: hex escape sequence obfuscation detected.");
    }

    // Prevent `eval` with variable expansion that could hide intent
    if command.contains("eval ") && command.contains("$(") {
        bail!("Command rejected: eval with command substitution detected.");
    }

    Ok(())
}

// -- Tests -----------------------------------------------------------------

#[cfg(test)]
#[path = "../tests/inline/bash.rs"]
mod bash_tests;
