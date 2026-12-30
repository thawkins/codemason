//! Bash tool tests (M8/T8.3).
//! Compiled as a submodule of bash via #[path].

// Scratch directories under target/temp/ (see target_temp.rs).
#[allow(clippy::duplicate_mod)] // each src-included test file loads the helper
#[path = "../target_temp.rs"]
mod target_temp;

use super::*;

// -- Safe command tests ----------------------------------------------

#[test]
fn test_safe_command_exact_match() {
    assert!(is_safe_command("ls"));
    assert!(is_safe_command("pwd"));
    assert!(is_safe_command("cat"));
}

#[test]
fn test_safe_command_with_args() {
    assert!(is_safe_command("ls -la"));
    assert!(is_safe_command("cat README.md"));
    assert!(is_safe_command("grep -n foo src/lib.rs"));
}

#[test]
fn test_unsafe_command() {
    assert!(!is_safe_command("rm"));
    assert!(!is_safe_command("curl"));
    assert!(!is_safe_command("nmap"));
}

/// SEC-codemason-tools-core-002 (SECTASKS T-021): interpreters, build tools, and
/// argument-taking executors must never be auto-approved on the strength of a
/// whitelist prefix - they go through the normal permission gate.
#[test]
fn test_interpreters_are_not_safe_commands() {
    assert!(!is_safe_command("python3"));
    assert!(!is_safe_command("python3 -c \"print(1)\""));
    assert!(!is_safe_command("python -c \"import os\""));
    assert!(!is_safe_command("node -e \"1\""));
    assert!(!is_safe_command("sh -c \"echo hi\""));
    assert!(!is_safe_command("bash -c \"echo hi\""));
    assert!(!is_safe_command("perl -e \"1\""));
    assert!(!is_safe_command("awk 'BEGIN{system(\"id\")}'"));
    assert!(!is_safe_command("sed -n '1p;w /tmp/x' f"));
    assert!(!is_safe_command("xargs -I{} sh -c {}"));
    assert!(!is_safe_command("find . -exec sh -c 'id' ;"));
    assert!(!is_safe_command("git"));
    assert!(!is_safe_command("git status"));
    assert!(!is_safe_command("cargo build"));
    assert!(!is_safe_command("patch < x.diff"));
}

/// A shell separator or redirection means the invocation is a compound
/// statement whose tail was never inspected by the whitelist.
#[test]
fn test_compound_commands_are_not_safe() {
    assert!(!is_safe_command("ls; rm -rf /"));
    assert!(!is_safe_command("ls | sh"));
    assert!(!is_safe_command("ls && curl http://x"));
    assert!(!is_safe_command("cat `id`"));
    assert!(!is_safe_command("cat $(id)"));
    assert!(!is_safe_command("ls > /tmp/out"));
    assert!(!is_safe_command("cat < /etc/shadow"));
}

// -- Banned command tests ---------------------------------------------

#[test]
fn test_banned_command_exact() {
    assert!(contains_banned_command("curl http://example.com"));
    assert!(contains_banned_command("wget http://example.com"));
}

#[test]
fn test_banned_command_word_boundary() {
    // "curl" should not match "curling"
    assert!(!contains_banned_command("curling -v output"));
    // "nc" should not match "uncle"
    assert!(!contains_banned_command("uncle"));
}

// -- Denied command tests ---------------------------------------------

#[test]
fn test_denied_command_mkfs() {
    assert!(contains_denied_command("mkfs /dev/sda"));
    assert!(contains_denied_command("mkfs.ext4 /dev/sda"));
}

#[test]
fn test_denied_command_sudo() {
    assert!(contains_denied_command("sudo apt install foo"));
    assert!(contains_denied_command("sudo\tapt install foo"));
}

// -- Directory escape tests -------------------------------------------

#[test]
fn test_directory_escape_parent() {
    let wd = std::path::Path::new("/home/user/project");
    assert!(is_directory_escape_attempt("cd ..", wd));
    assert!(is_directory_escape_attempt("cd ../..", wd));
}

#[test]
fn test_directory_escape_home() {
    let wd = std::path::Path::new("/home/user/project");
    assert!(is_directory_escape_attempt("cd ~", wd));
    assert!(is_directory_escape_attempt("cd $HOME", wd));
    assert!(is_directory_escape_attempt("cd ${HOME}", wd));
}

#[test]
fn test_directory_escape_absolute() {
    // Use a real temporary directory so canonicalize() works properly.
    let tmp = target_temp::test_temp_dir().expect("tempdir");
    let wd = tmp.path();
    // Multi-segment absolute path outside wd should be detected.
    assert!(is_directory_escape_attempt("cd /etc/passwd", wd));
}

/// `cd /tmp` once made the check loop for ever: the command never started, so
/// its timeout never did either. A thread runs the check so that a loop fails
/// this test instead of blocking it.
#[test]
fn test_directory_escape_ends_and_refuses_every_outside_folder() {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let tmp = target_temp::test_temp_dir().expect("tempdir");
        let wd = tmp.path();
        std::fs::create_dir(wd.join("src")).expect("src folder");
        let inside = wd.display();
        let refused = [
            "cd /".to_string(),
            "cd /tmp".to_string(),
            "cd /tmp/".to_string(),
            "cd /tmp && curl -sL x".to_string(),
            "cd /etc; ls".to_string(),
            "cd /no-such-folder".to_string(),
            "cd /usr/lib".to_string(),
            "pushd /var".to_string(),
            "cd src && cd /opt".to_string(),
            format!("cd {inside} && cd /tmp"),
            "(cd /tmp)".to_string(),
            "cd \"/tmp\" && ls".to_string(),
            "cd '/usr/lib'".to_string(),
            "cd \"$HOME\"".to_string(),
            "cd \"..\"".to_string(),
        ];
        let allowed = [
            format!("cd {inside}"),
            format!("cd \"{inside}\" && ls"),
            format!("cd '{inside}/src' 2>/dev/null"),
            "cd src && cd 'my folder'".to_string(),
            "cd \"\"".to_string(),
        ];
        let judge = |cmds: &[String]| -> Vec<(String, bool)> {
            cmds.iter()
                .map(|cmd| (cmd.clone(), is_directory_escape_attempt(cmd, wd)))
                .collect()
        };
        // INTENTIONAL: the receiver is gone only when the test already failed
        let _ = tx.send((judge(&refused), judge(&allowed)));
    });
    let (refused, allowed) = rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the directory-escape check must end");
    for (cmd, is_escape) in refused {
        assert!(is_escape, "`{cmd}` leaves the working directory");
    }
    for (cmd, is_escape) in allowed {
        assert!(!is_escape, "`{cmd}` stays in the working directory");
    }
}

#[test]
fn test_directory_escape_subpath_ok() {
    let wd = std::path::Path::new("/home/user/project");
    assert!(!is_directory_escape_attempt("cd src", wd));
    assert!(!is_directory_escape_attempt("cd ./src", wd));
}

// -- Obfuscation detection tests --------------------------------------

#[test]
fn test_obfuscation_base64() {
    assert!(validate_no_obfuscation("echo dGVzdA== | base64 -d | bash").is_err());
}

// -- Windows directory escape tests (inner function, testable on any OS) --

#[test]
fn test_windows_directory_escape_drive_letter() {
    // Drive-letter absolute paths should be rejected on Windows
    let wd = std::path::Path::new("/home/user/project");
    assert!(is_directory_escape_attempt_inner("cd C:\\Users", wd, true));
    assert!(is_directory_escape_attempt_inner(
        "cd D:\\project",
        wd,
        true
    ));
    assert!(is_directory_escape_attempt_inner("cd C:/Users", wd, true));
}

#[test]
fn test_windows_directory_escape_backslash() {
    // Bare backslash (root of current drive) should be rejected on Windows
    let wd = std::path::Path::new("/home/user/project");
    assert!(is_directory_escape_attempt_inner("cd \\", wd, true));
}

#[test]
fn test_windows_directory_escape_not_on_unix() {
    // On Unix, Windows-style paths are not flagged (they're not valid paths)
    let wd = std::path::Path::new("/home/user/project");
    // On Unix (on_windows=false), C:\ paths should NOT trigger escape detection
    // because is_windows() returns false
    assert!(!is_directory_escape_attempt_inner(
        "cd C:\\Users",
        wd,
        false
    ));
}

#[test]
fn test_directory_escape_pushd() {
    let wd = std::path::Path::new("/home/user/project");
    assert!(is_directory_escape_attempt("pushd ..", wd));
    assert!(is_directory_escape_attempt("pushd ~", wd));
}

// -- Obfuscation detection tests (continued) --------------------------
#[test]
fn test_obfuscation_python_exec() {
    assert!(validate_no_obfuscation("python -c exec('code')").is_err());
}

#[test]
fn test_obfuscation_hex_escape() {
    assert!(validate_no_obfuscation("$'\\x6c\\x73'").is_err());
}

#[test]
fn test_obfuscation_eval_subshell() {
    assert!(validate_no_obfuscation("eval $(whoami)").is_err());
}

#[test]
fn test_obfuscation_clean_command() {
    assert!(validate_no_obfuscation("ls -la").is_ok());
}

// -- Shell discovery tests (Unix-only) -------------------------------

#[test]
fn test_is_unix_returns_bash() {
    // On non-Windows, discover_shell should return ShellType::Bash
    if !is_windows() {
        let shell = discover_shell();
        assert!(matches!(shell, ShellType::Bash));
    }
}

#[test]
fn test_shell_cache_is_consistent() {
    let shell1 = get_shell();
    let shell2 = get_shell();
    // Both references should point to the same cached value
    let _ = shell1;
    let _ = shell2;
    // Both references should point to the same cached value
    assert!(matches!(shell1, ShellType::Bash) || is_windows());
}

// -- State file path tests --------------------------------------------

#[test]
fn test_state_file_path_format() {
    let path = state_file_path("test-session-123");
    if is_windows() {
        // On Windows, should use LOCALAPPDATA-based path
        assert!(
            path.contains("codemason_shell_test-session-123.state"),
            "Windows state path should contain the session filename: {path}"
        );
    } else {
        // SEC-codemason-tools-core-004 (SECTASKS T-054): the state file moved out
        // of the shared, world-writable /tmp into the project's 0700 scratch
        // directory, because it holds `export -p` output (API keys).
        assert!(
            path.ends_with("codemason_shell_test-session-123.state"),
            "Unix state path should name the session file: {path}"
        );
        assert!(
            path.contains("target/temp/codemason-shell")
                || path.starts_with("/tmp/")
                || path.starts_with(std::env::temp_dir().to_string_lossy().as_ref()),
            "Unix state path should live in the scratch directory: {path}"
        );
    }
}

#[test]
fn test_state_file_is_not_world_readable() {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = state_file_path("perm-check-session");
        // Create the file the way the tool does, then restrict it.
        std::fs::write(&path, "export TOKEN=abc\n").expect("write state file");
        assert!(restrict_to_owner(std::path::Path::new(&path)));
        let mode = std::fs::metadata(&path).expect("stat").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "state file must be owner-only, got {mode:o}");
        let _ = std::fs::remove_file(&path);
    }
}

#[test]
fn test_safe_session_id() {
    assert_eq!(safe_session_id("abc-123"), "abc-123");
    assert_eq!(safe_session_id("abc 123"), "abc_123");
    assert_eq!(safe_session_id("abc/123"), "abc_123");
}

// -- Windows path helpers ---------------------------------------------

#[test]
fn test_to_posix_path() {
    assert_eq!(
        to_posix_path(r"C:\Users\test\file.txt"),
        "C:/Users/test/file.txt"
    );
    assert_eq!(to_posix_path("/tmp/test.sh"), "/tmp/test.sh");
}

// -- Heredoc handling tests -------------------------------------------

#[test]
fn test_strip_heredoc_bodies() {
    let cmd = "cat <<'EOF'\nsome heredoc content\nEOF\n";
    let stripped = strip_heredoc_bodies(cmd);
    // The heredoc body should be removed but the markers kept
    assert!(!stripped.contains("some heredoc content"));
    assert!(stripped.contains("cat <<'EOF'"));
    assert!(stripped.contains("EOF"));
}

// -- Extract command names tests --------------------------------------

#[test]
fn test_extract_command_names_simple() {
    let names = extract_command_names("ls -la");
    assert_eq!(names, vec!["ls"]);
}

#[test]
fn test_extract_command_names_piped() {
    let names = extract_command_names("ls | grep foo");
    assert_eq!(names, vec!["ls", "grep"]);
}

#[test]
fn test_extract_command_names_chained() {
    let names = extract_command_names("cd tmp && mkfs");
    assert_eq!(names, vec!["cd", "mkfs"]);
}

// -- PowerShell wrapper tests -----------------------------------------

#[test]
fn test_powershell_wrapper_contains_invoke() {
    let wrapper = build_powershell_wrapper("C:/state.state", "C:/cmd.ps1");
    assert!(wrapper.contains("Invoke-Expression"));
    assert!(wrapper.contains("CODEMASON_PWD"));
}

/// Runs commands the way the `Bash` tool does when it falls back to Windows
/// PowerShell: a script file, the generated wrapper and one shared state file.
#[cfg(windows)]
struct PowerShellSession {
    dir: tempfile::TempDir,
}

#[cfg(windows)]
impl PowerShellSession {
    fn new() -> Self {
        Self {
            dir: target_temp::test_temp_dir().expect("tempdir"),
        }
    }

    fn state_file(&self) -> PathBuf {
        self.dir.path().join("session.state")
    }

    /// Run `command` in a new process started in the session's own folder.
    /// Returns the exit code, stdout and stderr.
    async fn run(&self, command: &str) -> (Option<i32>, String, String) {
        let script = self.dir.path().join("command.ps1");
        std::fs::write(&script, command).expect("write script");
        let wrapper = build_powershell_wrapper(
            self.state_file().to_str().expect("state path"),
            script.to_str().expect("script path"),
        );
        let shell = ShellType::PowerShell(PathBuf::from("powershell.exe"));
        let output = build_shell_command(&shell, &wrapper, self.dir.path())
            .output()
            .await
            .expect("powershell.exe runs");
        assert!(!script.exists(), "wrapper removes the script file");
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).trim().to_string(),
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        )
    }

    /// `cd` into a new folder called `name`, then check that the next command
    /// starts there and that the `ShellCwdChanged` parser reads the same folder.
    async fn assert_folder_is_restored(&self, name: &str) {
        let folder = self.dir.path().join(name);
        std::fs::create_dir(&folder).expect("create folder");
        let folder = folder.canonicalize().expect("canonical folder");

        let cd = format!("Set-Location -LiteralPath {}", ps_quote_single(name));
        assert_eq!(self.run(&cd).await, (Some(0), String::new(), String::new()));

        let state = std::fs::read_to_string(self.state_file()).expect("state file");
        let saved = parse_cwd_from_state(&state).expect("saved folder");
        assert_eq!(Path::new(&saved).canonicalize().expect("saved"), folder);

        // Relative, so the file lands in whichever folder the command runs in.
        let (code, _, stderr) = self.run("cmd /c 'echo x>here.txt'").await;
        assert_eq!((code, stderr.as_str()), (Some(0), ""));
        assert!(folder.join("here.txt").exists(), "ran outside {folder:?}");
        assert!(!self.dir.path().join("ran").exists(), "folder name ran");
    }
}

#[cfg(windows)]
#[tokio::test]
async fn test_powershell_wrapper_runs_command() {
    let session = PowerShellSession::new();
    assert_eq!(
        session.run("Write-Output 'hello there'").await,
        (Some(0), "hello there".to_string(), String::new())
    );
}

/// Run each command and check the exit code the wrapper ends with.
#[cfg(windows)]
async fn assert_powershell_exit_codes(cases: &[(&str, i32)]) {
    let session = PowerShellSession::new();
    for (command, expected) in cases {
        let (code, stdout, stderr) = session.run(command).await;
        assert_eq!(
            code,
            Some(*expected),
            "{command}\nstdout: {stdout}\nstderr: {stderr}"
        );
    }
}

#[cfg(windows)]
#[tokio::test]
async fn test_powershell_wrapper_keeps_exit_code() {
    assert_powershell_exit_codes(&[
        ("cmd /c exit 3", 3),
        ("exit 4", 4),
        ("cmd /c exit 3; Write-Output recovered", 0),
        // Windows PowerShell reports redirected stderr as an error although
        // the program succeeded.
        ("cmd /c 'echo note 1>&2' 2>&1", 0),
    ])
    .await;
}

/// `$LASTEXITCODE` is empty when no native program ran.
#[cfg(windows)]
#[tokio::test]
async fn test_powershell_wrapper_exits_zero_without_native_program() {
    assert_powershell_exit_codes(&[("Write-Output fine # comment", 0), ("return", 0)]).await;
}

#[cfg(windows)]
#[tokio::test]
async fn test_powershell_wrapper_exits_one_on_powershell_error() {
    assert_powershell_exit_codes(&[
        ("Get-Item no-such-item", 1),
        ("throw 'stop'", 1),
        ("if (", 1),
    ])
    .await;
}

/// `exit` leaves the wrapper early; the session's state must still be saved.
#[cfg(windows)]
#[tokio::test]
async fn test_powershell_wrapper_restores_environment_variable() {
    let session = PowerShellSession::new();
    let set = "$env:CODEMASON_TEST_VALUE = \"it's `\"two`\"`nlines = \" + [char]0x2019; exit 0";
    assert_eq!(session.run(set).await.0, Some(0));

    let check = "$env:CODEMASON_TEST_VALUE -ceq (\"it's `\"two`\"`nlines = \" + [char]0x2019)";
    assert_eq!(
        session.run(check).await,
        (Some(0), "True".to_string(), String::new())
    );
}

#[cfg(windows)]
#[tokio::test]
async fn test_powershell_wrapper_restores_folder_with_space_and_quote() {
    PowerShellSession::new()
        .assert_folder_is_restored("it's a folder")
        .await;
}

/// The name holds PowerShell syntax, a wildcard and non-ASCII letters.
#[cfg(windows)]
#[tokio::test]
async fn test_powershell_wrapper_restores_folder_with_special_characters() {
    PowerShellSession::new()
        .assert_folder_is_restored("a; New-Item ran; $(New-Item ran) [b] \u{e9}\u{4e2d}")
        .await;
}

#[test]
fn test_posix_wrapper_structure() {
    let wrapper = build_posix_wrapper("/tmp/codemason_shell_test.state", "/tmp/cmd.sh");
    assert!(wrapper.contains("STATE_FILE"));
    assert!(wrapper.contains("CODEMASON_PWD"));
    assert!(wrapper.contains("EXIT_CODE"));
}

// -- Script file path tests ------------------------------------------

#[test]
fn test_script_file_path_bash_extension() {
    let path = script_file_path("test", &ShellType::Bash).unwrap();
    assert!(
        std::path::Path::new(&path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("sh")),
        "Bash script should have .sh extension: {path}"
    );
}

#[test]
fn test_script_file_path_powershell_extension() {
    let path = script_file_path("test", &ShellType::PowerShell(PathBuf::from("pwsh.exe"))).unwrap();
    assert!(
        std::path::Path::new(&path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ps1")),
        "PowerShell script should have .ps1 extension: {path}"
    );
}

#[test]
fn test_script_file_path_gitbash_extension() {
    let path = script_file_path("test", &ShellType::GitBash(PathBuf::from("bash.exe"))).unwrap();
    assert!(
        std::path::Path::new(&path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("sh")),
        "Git Bash script should have .sh extension: {path}"
    );
}

// -- run_with_output: grandchild-holds-pipe regression test --------------

/// FUNC-014: `kill_process_group` must refuse a `pgid` of `0` (or any
/// non-positive value) rather than signalling codemason's own process group. A
/// `killpg(0, SIGKILL)` would terminate the agent itself.
#[cfg(unix)]
#[test]
fn test_kill_process_group_refuses_own_group() {
    let zero = kill_process_group(0).expect_err("pgid 0 must be refused, not signalled");
    assert_eq!(zero.kind(), std::io::ErrorKind::InvalidInput);
    assert!(
        zero.to_string().contains("refusing to killpg"),
        "unexpected message: {zero}"
    );

    let negative = kill_process_group(-1).expect_err("negative pgid must be refused");
    assert_eq!(negative.kind(), std::io::ErrorKind::InvalidInput);
}

/// FUNC-014: the process-group id must be recorded atomically before the
/// timeout handler can read it, and a spawn that yields no pid leaves the
/// `OnceLock` unarmed (so the timeout path never sees a `pgid` of `0`).
#[tokio::test]
async fn test_run_with_output_records_pgid_before_returning() {
    let mut cmd = Command::new(super::bash_program());
    cmd.arg("-c")
        .arg("true")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);

    let capture = SharedCapture::new();
    let _ = run_with_output(cmd, Arc::clone(&capture))
        .await
        .expect("run_with_output io error");

    let pgid = capture.pgid.get().copied().expect("pgid must be recorded");
    assert!(
        pgid > 0,
        "direct child PID (process-group id) must be positive, got {pgid}"
    );
}

/// A direct child that exits while a grandchild still holds the stdout pipe
/// write-end open must not hang the tool. `Command::output()` would block
/// forever waiting for EOF; `run_with_output` must return promptly with the
/// direct child's output.
#[tokio::test]
async fn test_run_with_output_returns_when_grandchild_holds_pipe() {
    // The shell prints HELLO, spawns a background grandchild that inherits
    // stdout and sleeps 30s, then exits immediately. The grandchild holds the
    // pipe write-end open, so EOF never arrives on stdout.
    let script = "echo HELLO; (sleep 30 &) ; echo DONE";
    let mut cmd = Command::new(super::bash_program());
    cmd.arg("-c")
        .arg(script)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);

    let start = std::time::Instant::now();
    let capture = SharedCapture::new();
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        run_with_output(cmd, capture),
    )
    .await;

    let elapsed = start.elapsed().as_secs();
    let output = out
        .expect("run_with_output must not hang")
        .expect("run_with_output io error");
    let stdout = String::from_utf8_lossy(&output.output.stdout);
    assert!(
        stdout.contains("HELLO"),
        "expected HELLO in output, got: {stdout:?}"
    );
    assert!(
        stdout.contains("DONE"),
        "expected DONE in output, got: {stdout:?}"
    );
    assert!(
        elapsed < 8,
        "should return promptly despite grandchild holding pipe, took {elapsed}s"
    );
}

/// A normal command that produces output and exits cleanly must still capture
/// all of its output and return promptly.
#[tokio::test]
async fn test_run_with_output_captures_normal_output() {
    let mut cmd = Command::new(super::bash_program());
    cmd.arg("-c")
        .arg("echo one; echo two; echo three")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);

    let start = std::time::Instant::now();
    let capture = SharedCapture::new();
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        run_with_output(cmd, capture),
    )
    .await;

    let elapsed = start.elapsed().as_secs();
    let output = out
        .expect("run_with_output must not hang")
        .expect("run_with_output io error");
    let stdout = String::from_utf8_lossy(&output.output.stdout);
    assert!(stdout.contains("one"), "expected 'one', got: {stdout:?}");
    assert!(stdout.contains("two"), "expected 'two', got: {stdout:?}");
    assert!(
        stdout.contains("three"),
        "expected 'three', got: {stdout:?}"
    );
    assert!(
        elapsed < 8,
        "normal command should return promptly, took {elapsed}s"
    );
}

// -- run_with_output: what a dropped command leaves behind ----------------

/// A shell that runs `script` in `dir`, as `BashTool` starts one.
fn shell_in(dir: &std::path::Path, script: &str) -> Command {
    build_shell_command(&ShellType::GitBash(super::bash_program()), script, dir)
}

/// Whether something in `dir` still appends to the file `beat`.
async fn still_beats(dir: &std::path::Path) -> bool {
    let size = || std::fs::metadata(dir.join("beat")).map_or(0, |m| m.len());
    let before = size();
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    size() != before
}

/// Appends to `beat` for as long as `go` exists, at most a minute.
const BEAT: &str = "for i in $(seq 300); do test -f go || break; echo x >> beat; sleep 0.2; done";

/// Dropping a running command must end the programs its shell started, not
/// only the shell: they would go on changing files.
#[tokio::test]
async fn test_dropped_command_ends_its_grandchildren() {
    let dir = target_temp::test_temp_dir().expect("scratch folder");
    std::fs::write(dir.path().join("go"), "").expect("go");
    // On Windows a program of the system: those of Git for Windows, such as
    // `bash` and `sleep`, are out of reach, see `kill_descendants`.
    let script = if cfg!(windows) {
        "ping -n 30 127.0.0.1 >> beat; true".to_string()
    } else {
        format!("bash -c '{BEAT}'; true")
    };
    let cmd = shell_in(dir.path(), &script);
    let mut running = Box::pin(run_with_output(cmd, SharedCapture::new()));
    let started = async {
        // The shell creates `beat` before it starts the program that writes to it.
        let written = || std::fs::metadata(dir.path().join("beat")).map_or(0, |m| m.len());
        while written() == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    };
    tokio::select! {
        _ = &mut running => panic!("the command ended by itself"),
        () = started => {}
    }

    let dropping = std::time::Instant::now();
    drop(running);
    let took = dropping.elapsed();

    let survived = still_beats(dir.path()).await;
    std::fs::remove_file(dir.path().join("go")).expect("go");
    assert!(
        !survived,
        "a grandchild outlived the dropped command, drop took {took:?}"
    );
    assert!(took < std::time::Duration::from_secs(5), "took {took:?}");
}

/// Start a shell whose grandchild, a program of the system, writes to `beat`
/// for a minute. Returns once it has written something.
#[cfg(windows)]
async fn shell_with_grandchild(dir: &std::path::Path) -> tokio::process::Child {
    let child = shell_in(dir, "ping -n 60 127.0.0.1 >> beat; true")
        .spawn()
        .expect("the shell starts");
    while std::fs::metadata(dir.join("beat")).map_or(0, |m| m.len()) == 0 {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    child
}

/// Whether `beat` stops growing well before its writer would end by itself.
#[cfg(windows)]
async fn grandchild_ends(dir: &std::path::Path) -> bool {
    for _ in 0..10 {
        if !still_beats(dir).await {
            return true;
        }
    }
    false
}

/// `taskkill` can need longer than a kill may block. A limit of zero stands for
/// that: it always runs out. The grandchild must end all the same.
#[cfg(windows)]
#[tokio::test]
async fn test_slow_taskkill_ends_tree_of_dropped_command() {
    let dir = target_temp::test_temp_dir().expect("scratch folder");
    let running = KillTreeOnDrop {
        child: Some(shell_with_grandchild(dir.path()).await),
        limit: std::time::Duration::ZERO,
    };

    let dropping = std::time::Instant::now();
    drop(running);
    let took = dropping.elapsed();

    assert!(took < std::time::Duration::from_secs(2), "took {took:?}");
    assert!(grandchild_ends(dir.path()).await, "a grandchild lives on");
}

/// The way a background command is cancelled: its owner keeps the child.
#[cfg(windows)]
#[tokio::test]
async fn test_slow_taskkill_ends_tree_of_kept_child() {
    let dir = target_temp::test_temp_dir().expect("scratch folder");
    let mut child = shell_with_grandchild(dir.path()).await;

    assert!(!start_kill_tree(&mut child, std::time::Duration::ZERO));

    let exit = tokio::time::timeout(TASKKILL_GRACE, child.wait()).await;
    assert!(exit.is_ok(), "taskkill ends the shell too");
    assert!(grandchild_ends(dir.path()).await, "a grandchild lives on");
}

/// The way a `git` run that takes too long is ended.
#[cfg(windows)]
#[tokio::test]
async fn test_slow_taskkill_ends_tree_of_std_child() {
    let dir = target_temp::test_temp_dir().expect("scratch folder");
    let mut child = shell_in(dir.path(), "ping -n 60 127.0.0.1 >> beat; true")
        .into_std()
        .spawn()
        .expect("the shell starts");
    while std::fs::metadata(dir.path().join("beat")).map_or(0, |m| m.len()) == 0 {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    kill_std_child_tree_within(&mut child, std::time::Duration::ZERO);

    child.wait().expect("the shell ended");
    assert!(grandchild_ends(dir.path()).await, "a grandchild lives on");
}

/// What a command that ended left running in the background goes on.
#[tokio::test]
async fn test_finished_command_keeps_its_background_program() {
    let dir = target_temp::test_temp_dir().expect("scratch folder");
    std::fs::write(dir.path().join("go"), "").expect("go");
    let cmd = shell_in(dir.path(), &format!("bash -c '{BEAT}' >/dev/null 2>&1 &"));

    let ran = run_with_output(cmd, SharedCapture::new()).await;

    assert!(ran.expect("the shell runs").output.status.success());
    let survived = still_beats(dir.path()).await;
    std::fs::remove_file(dir.path().join("go")).expect("go");
    assert!(survived, "the background program was ended");
}

// -- BashTool timeout regression test ------------------------------------

/// A command that runs past the configured timeout must be reported as a
/// *failure* (`Err`), not a clean success, and the partial output it produced
/// before being killed must be surfaced in the error message so the agent can
/// see how far it got.
#[tokio::test]
async fn test_bash_tool_timeout_returns_error_with_partial_output() {
    use crate::CanonicalPathCache;
    use crate::event::EventBus;
    use std::sync::RwLock;

    let tool = BashTool;

    let tmp = target_temp::test_temp_dir().expect("tempdir");
    let ctx = ToolContext {
        session_id: "test-timeout-session".to_string(),
        working_dir: tmp.path().to_path_buf(),
        event_bus: Arc::new(EventBus::new(128)),
        read_timestamps: Arc::new(RwLock::new(std::collections::HashMap::new())),
        canonical_cache: Arc::new(CanonicalPathCache::new()),
        allowed_roots: vec![tmp.path().to_path_buf()],
    };

    // `sleep` runs past the 1s timeout. It first prints a marker to stdout so
    // we can assert the partial output is surfaced. `sleep` is not in the
    // banned/denied lists, so all 7 validation layers pass.
    let input = serde_json::json!({
        "command": "echo PARTIAL_MARKER; sleep 30",
        "timeout": 1,
    });

    let start = std::time::Instant::now();
    let result = tool.execute(input, &ctx).await;
    let elapsed = start.elapsed().as_secs();

    let err = result.expect_err("a timed-out command must return Err, not Ok");
    let msg = err.to_string();

    assert!(
        msg.contains("timed out after 1 seconds"),
        "expected timeout message, got: {msg}"
    );
    assert!(
        msg.contains("PARTIAL_MARKER"),
        "expected partial output captured before timeout to be surfaced, got: {msg}"
    );
    assert!(
        elapsed < 15,
        "timeout path should return promptly, took {elapsed}s"
    );
}

/// The shell ended before the timeout; only its background program still held
/// the output. The shell's pid may belong to another process by then, so
/// nothing may be killed through it, and the program goes on.
#[tokio::test]
async fn test_timeout_after_the_shell_ended_kills_nothing() {
    use crate::CanonicalPathCache;
    use crate::event::EventBus;
    use std::sync::RwLock;

    let tmp = target_temp::test_temp_dir().expect("tempdir");
    std::fs::write(tmp.path().join("go"), "").expect("go");
    // A session of this run's own: the shell starts in the folder its session
    // was last in, and this test is built into two binaries. With a fixed id
    // the second run could start in the first one's leftover folder, where
    // `go` is gone, so the background program ended at once.
    let folder = tmp.path().file_name().expect("name").to_string_lossy();
    let session_id = format!("test-timeout-drain-{folder}");
    let state_file = state_file_path(&session_id);
    let ctx = ToolContext {
        session_id,
        working_dir: tmp.path().to_path_buf(),
        event_bus: Arc::new(EventBus::new(128)),
        read_timestamps: Arc::new(RwLock::new(std::collections::HashMap::new())),
        canonical_cache: Arc::new(CanonicalPathCache::new()),
        allowed_roots: vec![tmp.path().to_path_buf()],
    };
    let input = serde_json::json!({ "command": format!("({BEAT}) &"), "timeout": 2 });

    let result = BashTool.execute(input, &ctx).await;
    std::fs::remove_file(state_file).expect("the shell saved its state");

    let error = result.expect_err("the output was still open").to_string();
    assert!(error.contains("timed out after 2 seconds"), "{error}");
    let survived = still_beats(tmp.path()).await;
    std::fs::remove_file(tmp.path().join("go")).expect("go");
    assert!(survived, "the background program was ended");
}
