//! "Open in" targets for a session's directory (spec SESSIONMENU FR-06).
//!
//! Resolves the program to start for an editor, the system file manager or
//! a terminal, and starts it detached so the TUI never waits on it.
//! Resolution is a pure function of a [`LaunchEnv`] (OS, environment
//! variables, `PATH`), so it can be tested without touching the machine.
//!
//! - Editor: `$VISUAL`, else `$EDITOR`, opened on `.`. A terminal editor
//!   (vim, nano, helix, `emacs -nw`, ...) would fight the TUI for the
//!   terminal, so it is run inside a new terminal window instead.
//! - File manager: `xdg-open` (Linux), `open` (macOS), `explorer` (Windows).
//! - Terminal: `$TERMINAL`, else the first common terminal found on `PATH`
//!   (Linux); Terminal.app (macOS); `cmd` (Windows).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Where to open a session's directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenTarget {
    /// The user's editor (`$VISUAL` / `$EDITOR`).
    Editor,
    /// The system file manager.
    FileManager,
    /// A new terminal window.
    Terminal,
}

impl OpenTarget {
    /// Menu label.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Editor => "Editor",
            Self::FileManager => "File manager",
            Self::Terminal => "Terminal",
        }
    }
}

/// A resolved program to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    /// Program name or path.
    pub program: String,
    /// Arguments.
    pub args: Vec<String>,
    /// Working directory.
    pub cwd: PathBuf,
}

/// What resolution may look at.
#[derive(Clone, Default)]
pub struct LaunchEnv {
    /// `std::env::consts::OS` value: `linux`, `macos`, `windows`, ...
    pub os: String,
    /// Environment variables.
    pub vars: HashMap<String, String>,
    /// `PATH` directories, searched in order.
    pub path: Vec<PathBuf>,
}

impl std::fmt::Debug for LaunchEnv {
    /// Renders the variable *names* only.
    ///
    /// [`LaunchEnv::current`] holds the whole process environment, so a derived
    /// `Debug` would print every credential the process was started with
    /// (`GITHUB_TOKEN`, provider API keys) into any log line or panic message
    /// that formatted it.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut names: Vec<&str> = self.vars.keys().map(String::as_str).collect();
        names.sort_unstable();
        f.debug_struct("LaunchEnv")
            .field("os", &self.os)
            .field("vars", &names)
            .field("path", &self.path)
            .finish()
    }
}

impl LaunchEnv {
    /// The running process's OS, environment and `PATH`.
    #[must_use]
    pub fn current() -> Self {
        let path = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();
        Self {
            os: std::env::consts::OS.to_string(),
            vars: std::env::vars().collect(),
            path,
        }
    }

    /// A non-empty variable.
    fn var(&self, name: &str) -> Option<&str> {
        self.vars
            .get(name)
            .map(String::as_str)
            .filter(|v| !v.trim().is_empty())
    }

    /// Whether `program` is an executable file in a `PATH` directory.
    fn on_path(&self, program: &str) -> bool {
        self.path.iter().any(|dir| dir.join(program).is_file())
    }
}

/// Editors that draw in the terminal they are started from.
const TERMINAL_EDITORS: &[&str] = &[
    "vi", "vim", "nvim", "nano", "pico", "hx", "helix", "micro", "kak", "joe", "ne", "mg",
];

/// Linux terminals tried in order when neither `$TERMINAL` nor the desktop
/// names one. `x-terminal-emulator` is first because it is Debian/Ubuntu's
/// alternatives symlink, which already points at the user's chosen terminal.
const LINUX_TERMINALS: &[&str] = &[
    "x-terminal-emulator",
    "gnome-terminal",
    "konsole",
    "xfce4-terminal",
    "kitty",
    "alacritty",
    "foot",
    "wezterm",
    "xterm",
];

/// The terminal each desktop environment ships with, in preference order,
/// matched against an upper-cased `$XDG_CURRENT_DESKTOP` entry.
///
/// This is the fix for "the wrong terminal opens": a fixed list guesses, while
/// the desktop actually running the TUI knows which emulator the user lives in.
/// GNOME lists `ptyxis` before `kgx`/`gnome-terminal` because GNOME 45+ ships
/// Ptyxis; KDE's `$XDG_CURRENT_DESKTOP` is `KDE`, and `$XDG_SESSION_DESKTOP`
/// may instead be `plasma`.
const DESKTOP_TERMINALS: &[(&str, &[&str])] = &[
    (
        "GNOME",
        &["ptyxis", "kgx", "gnome-terminal", "x-terminal-emulator"],
    ),
    ("KDE", &["konsole", "x-terminal-emulator"]),
    ("PLASMA", &["konsole", "x-terminal-emulator"]),
    ("XFCE", &["xfce4-terminal", "x-terminal-emulator"]),
    ("MATE", &["mate-terminal", "x-terminal-emulator"]),
    ("CINNAMON", &["gnome-terminal", "x-terminal-emulator"]),
    ("LXDE", &["lxterminal", "x-terminal-emulator"]),
    ("LXQT", &["qterminal", "x-terminal-emulator"]),
    (
        "BUDGIE",
        &["tilix", "gnome-terminal", "x-terminal-emulator"],
    ),
    ("I3", &["i3-sensible-terminal", "x-terminal-emulator"]),
    ("SWAY", &["foot", "x-terminal-emulator"]),
    ("HYPRLAND", &["foot", "x-terminal-emulator"]),
    ("COSMIC", &["cosmic-term", "x-terminal-emulator"]),
];

/// `xdg-terminal-exec`, the cross-desktop launcher from the XDG terminal
/// specification that current Debian/Ubuntu/Fedora ship. When present it is
/// the most correct answer on Linux because it consults the user's own
/// configuration, so it is preferred over any list of guesses.
const XDG_TERMINAL_EXEC: &str = "xdg-terminal-exec";

/// The editor command line (`$VISUAL`, else `$EDITOR`), split on whitespace.
fn editor_words(env: &LaunchEnv) -> Option<Vec<String>> {
    let line = env.var("VISUAL").or_else(|| env.var("EDITOR"))?;
    let words: Vec<String> = line.split_whitespace().map(str::to_string).collect();
    (!words.is_empty()).then_some(words)
}

/// Whether the editor command line runs inside a terminal.
fn is_terminal_editor(words: &[String]) -> bool {
    let name = Path::new(&words[0])
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let emacs_tty = name == "emacs"
        && words
            .iter()
            .any(|w| w == "-nw" || w == "--no-window-system");
    TERMINAL_EDITORS.contains(&name.as_str()) || emacs_tty
}

/// The terminal emulator that `$XDG_CURRENT_DESKTOP` (or
/// `$XDG_SESSION_DESKTOP`) says this machine runs, if it is on `PATH`.
///
/// `$XDG_CURRENT_DESKTOP` is a colon-separated list such as `ubuntu:GNOME`, so
/// each entry is matched separately, upper-cased.
///
/// # Returns
///
/// The first installed candidate of the matching desktop, else `None`.
fn desktop_terminal(env: &LaunchEnv) -> Option<String> {
    let desktop = env
        .var("XDG_CURRENT_DESKTOP")
        .or_else(|| env.var("XDG_SESSION_DESKTOP"))?;
    for entry in desktop.split(':') {
        let entry = entry.trim().to_uppercase();
        if entry.is_empty() {
            continue;
        }
        // `KDE` and its session name `plasma` are the same desktop.
        let key = if entry == "PLASMA" { "KDE" } else { &entry };
        let Some((_, candidates)) = DESKTOP_TERMINALS.iter().find(|(name, _)| *name == key) else {
            continue;
        };
        if let Some(found) = candidates.iter().find(|t| env.on_path(t)) {
            return Some((*found).to_string());
        }
    }
    None
}

/// The terminal program and the arguments that make it run a command.
///
/// Candidates are tried in the order that reflects what this machine runs:
/// `$TERMINAL`, then `$TERMCMD`, then `xdg-terminal-exec` (which consults the
/// user's own configuration), then the desktop's own emulator, then
/// `$TERM_PROGRAM` (the terminal the TUI itself runs in), then a static
/// fallback list.
///
/// # Returns
///
/// `(program, exec_args)`: the command to run is appended after
/// `exec_args`. `None` when no terminal is known.
fn terminal(env: &LaunchEnv) -> Option<(String, Vec<String>)> {
    let program = terminal_program(env)?;
    let name = Path::new(&program)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let exec: &[&str] = match name.as_str() {
        // `x-terminal-emulator` is a symlink to a real emulator, so its
        // separator cannot be derived from its name; `-e` is what Debian's
        // update-alternatives entry and gnome-terminal both accept.
        // `xdg-terminal-exec` takes the command directly.
        "xdg-terminal-exec" => &[],
        "ptyxis" | "kgx" | "gnome-terminal" => &["--"],
        "kitty" | "foot" => &[],
        "wezterm" => &["start", "--"],
        _ => &["-e"],
    };
    Some((program, exec.iter().map(|s| (*s).to_string()).collect()))
}

/// The terminal program to start, in the order that reflects what this machine
/// actually runs (see [`terminal`]).
///
/// # Returns
///
/// The program name, or `None` when this machine has no terminal `codemason` can
/// start.
fn terminal_program(env: &LaunchEnv) -> Option<String> {
    if let Some(explicit) = env.var("TERMINAL").or_else(|| env.var("TERMCMD")) {
        return Some(explicit.to_string());
    }
    if env.os != "linux" {
        return None;
    }
    if env.on_path(XDG_TERMINAL_EXEC) {
        return Some(XDG_TERMINAL_EXEC.to_string());
    }
    if let Some(found) = desktop_terminal(env) {
        return Some(found);
    }
    if let Some(inside) = env.var("TERM_PROGRAM").filter(|p| env.on_path(p)) {
        return Some(inside.to_string());
    }
    LINUX_TERMINALS
        .iter()
        .find(|t| env.on_path(t))
        .map(|t| (*t).to_string())
}

/// Resolves what to start to open `dir` in `target`.
///
/// # Arguments
///
/// * `target` - editor, file manager or terminal.
/// * `dir` - the session's directory; also the working directory.
/// * `env` - OS, environment and `PATH` to resolve against.
///
/// # Returns
///
/// The program to start, or `None` when this machine has no such target
/// (no editor variable, no terminal found, an unsupported OS).
#[must_use]
pub fn launch_spec(target: OpenTarget, dir: &Path, env: &LaunchEnv) -> Option<LaunchSpec> {
    launch_spec_with_banner(target, dir, None, env)
}

/// Shell-quote `word` for a POSIX shell (single quotes, embedded quotes
/// closed and escaped as `'\''`).
fn shell_quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// The startup comment a terminal opened on a session shows: a bash comment
/// naming the project root and branch for an isolated session worktree, or
/// just the branch when the folder is the project root.
///
/// # Arguments
///
/// * `is_worktree` - whether the folder is an isolated session worktree.
/// * `project_root` - the project's root checkout, when known.
/// * `branch` - the branch the folder is checked out at.
#[must_use]
pub fn terminal_banner_text(is_worktree: bool, project_root: Option<&str>, branch: &str) -> String {
    match (is_worktree, project_root) {
        (true, Some(root)) => {
            format!("# This is an isolated worktree for the project {root} on the branch: {branch}")
        }
        _ => format!("# On branch: {branch}"),
    }
}

/// As [`launch_spec`], and for a terminal `banner` (already a bash comment,
/// starting with `#`) is printed by the shell at startup before the interactive
/// login shell takes over. Linux and Windows terminals accept the startup
/// command; Terminal.app on macOS cannot be given one through `open`, so there
/// the banner is not shown.
///
/// # Arguments
///
/// * `target` - editor, file manager or terminal.
/// * `dir` - the session's directory; also the working directory.
/// * `banner` - the bash comment line to print on startup, when any.
/// * `env` - OS, environment and `PATH` to resolve against.
#[must_use]
pub fn launch_spec_with_banner(
    target: OpenTarget,
    dir: &Path,
    banner: Option<&str>,
    env: &LaunchEnv,
) -> Option<LaunchSpec> {
    let spec = |program: String, args: Vec<String>| LaunchSpec {
        program,
        args,
        cwd: dir.to_path_buf(),
    };
    let dir_text = dir.display().to_string();
    match (target, env.os.as_str()) {
        (OpenTarget::FileManager, "macos") => Some(spec("open".into(), vec![dir_text])),
        (OpenTarget::FileManager, "windows") => Some(spec("explorer".into(), vec![dir_text])),
        (OpenTarget::FileManager, _) => Some(spec("xdg-open".into(), vec![dir_text])),
        (OpenTarget::Terminal, "macos") => Some(spec(
            "open".into(),
            vec!["-a".into(), "Terminal".into(), dir_text],
        )),
        (OpenTarget::Terminal, "windows") => {
            let mut args = vec!["/c".into(), "start".into(), "cmd".into()];
            if let Some(banner) = banner {
                // cmd parses `& | < > ^` (and `%` expands) inside the echo text:
                // escape them so a branch or path name cannot end the echo and
                // run a command.
                let mut safe = String::with_capacity(banner.len());
                for c in banner.chars() {
                    if matches!(c, '&' | '|' | '<' | '>' | '^' | '%') {
                        safe.push('^');
                    }
                    safe.push(c);
                }
                args.extend(["/k".into(), format!("echo {safe}")]);
            }
            Some(spec("cmd".into(), args))
        }
        // The terminal's own `cwd` is not the session's directory: several
        // emulators (gnome-terminal, wezterm) are clients of a server process
        // that keeps its own working directory, and `spawn` detaches the
        // child. The directory is therefore named explicitly by starting a
        // login shell there, after the terminal's exec separator.
        (OpenTarget::Terminal, _) => terminal(env).map(|(program, mut args)| {
            let shell = env.var("SHELL").unwrap_or("/bin/sh").to_string();
            if let Some(banner) = banner {
                // Print the bash comment from a plain `-c` shell (no `-l`: the
                // login profile must run once, in the interactive shell the pty
                // is handed to), then exec the interactive login shell so the
                // terminal stays usable.
                args.extend([
                    shell.clone(),
                    "-c".to_string(),
                    format!(
                        "printf '%s\\n' {}; exec {} -l",
                        shell_quote(banner),
                        shell_quote(&shell)
                    ),
                ]);
            } else {
                args.extend([shell, "-l".to_string()]);
            }
            spec(program, args)
        }),
        (OpenTarget::Editor, os) => {
            let mut words = editor_words(env)?;
            words.push(".".into());
            if !is_terminal_editor(&words) {
                let program = words.remove(0);
                return Some(spec(program, words));
            }
            match os {
                "windows" => {
                    let mut args = vec!["/c".into(), "start".into(), "cmd".into(), "/k".into()];
                    args.extend(words);
                    Some(spec("cmd".into(), args))
                }
                "macos" => None,
                _ => {
                    let (program, mut args) = terminal(env)?;
                    args.extend(words);
                    Some(spec(program, args))
                }
            }
        }
    }
}

/// The program that opens `url` in the default browser on `env.os`
/// (SESSIONMENU T4.4, `Open PR` / `Open MR`).
///
/// # Returns
///
/// `None` unless `url` is an `http://` or `https://` URL, so a stored value
/// can never start anything but a browser.
#[must_use]
pub fn url_spec(url: &str, env: &LaunchEnv) -> Option<LaunchSpec> {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return None;
    }
    let program = match env.os.as_str() {
        "macos" => "open",
        "windows" => "explorer",
        _ => "xdg-open",
    };
    Some(LaunchSpec {
        program: program.to_string(),
        args: vec![url.to_string()],
        cwd: std::env::temp_dir(),
    })
}

/// Starts `spec` detached: no stdin/stdout/stderr, never waited on by the
/// caller (a background thread reaps it).
///
/// # Errors
///
/// Returns a message when the program cannot be started.
pub fn spawn(spec: &LaunchSpec) -> Result<(), String> {
    let mut child = Command::new(&spec.program)
        .args(&spec.args)
        .current_dir(&spec.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not start {}: {e}", spec.program))?;
    std::thread::spawn(move || {
        if let Err(e) = child.wait() {
            tracing::debug!(error = %e, "open-in child wait failed");
        }
    });
    Ok(())
}
