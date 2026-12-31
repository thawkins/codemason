//! The script that ends a `Bash` command at its timeout, run by real shells on
//! this computer in place of a container.
//!
//! It starts the command and a watchdog side by side, so what it does must not
//! depend on which of the two the system runs first.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use codemason_agent::backend::{
    BackendError, BackendToolCall, Sandbox, SandboxCommand, SandboxOutput, execute_in_sandbox,
};
use codemason_agent::tool::ToolOutput;
use codemason_config::ExecutionBackendKind;
use serde_json::json;

use crate::test_sandbox_dispatch::{NamedTool, ctx};

/// Runs the scripts of a container with `shell`, after `prelude`.
struct HostShell {
    shell: &'static [&'static str],
    prelude: String,
    workspace: String,
}

impl HostShell {
    fn new(shell: &'static [&'static str], prelude: String, dir: &Path) -> Self {
        Self {
            shell,
            prelude,
            workspace: dir.display().to_string(),
        }
    }

    async fn bash(&self, command: &str, timeout: u64) -> anyhow::Result<ToolOutput> {
        let (tool, ctx) = (NamedTool::new("Bash"), ctx());
        let input = json!({"command": command, "timeout": timeout});
        let call = BackendToolCall {
            tool: &tool,
            input,
            ctx: &ctx,
        };
        execute_in_sandbox(self, call).await
    }
}

#[async_trait]
impl Sandbox for HostShell {
    fn kind(&self) -> ExecutionBackendKind {
        ExecutionBackendKind::Podman
    }

    fn workspace(&self) -> &str {
        &self.workspace
    }

    async fn ensure_ready(&self, _session_id: &str) -> Result<String, BackendError> {
        Ok("host".to_string())
    }

    async fn exec(
        &self,
        _session_id: &str,
        command: SandboxCommand<'_>,
    ) -> anyhow::Result<SandboxOutput> {
        let child = tokio::process::Command::new(self.shell[0])
            .args(&self.shell[1..])
            .arg("-c")
            .arg(format!("{}{}", self.prelude, command.script))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        // Like the runtimes, this waits until nothing holds the output open.
        let output = tokio::time::timeout(command.timeout, child.wait_with_output()).await??;
        Ok(SandboxOutput {
            exit_code: output.status.code(),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }
}

fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|file| file.is_file())
}

/// The shells an image may have as `sh`.
const KNOWN_SHELLS: [&[&str]; 4] = [&["sh"], &["bash"], &["dash"], &["busybox", "sh"]];

/// Those of [`KNOWN_SHELLS`] that this computer has.
fn shells() -> Vec<&'static [&'static str]> {
    let found = KNOWN_SHELLS
        .into_iter()
        .filter(|shell| on_path(shell[0]).is_some());
    found.collect()
}

/// Whether a `sleep` of `seconds` runs, which only the test's own script starts.
fn sleeps(seconds: u64) -> bool {
    let wanted = format!("sleep\0{seconds}\0");
    let processes = std::fs::read_dir("/proc").expect("proc").flatten();
    processes
        .filter_map(|process| std::fs::read(process.path().join("cmdline")).ok())
        .any(|line| line.ends_with(wanted.as_bytes()))
}

/// Whether a `sleep` of `seconds` is left. One that was killed can still be there
/// for a moment.
async fn stays(seconds: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while sleeps(seconds) {
        if Instant::now() > deadline {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

/// The command ends while its watchdog is at each step of its own start.
///
/// `setsid` first on `PATH` delays the watchdog's process group, and `kill`
/// waits before or after each signal, so that the group forms, or its `sleep`
/// starts, between two of them.
#[tokio::test]
async fn a_command_that_ends_at_once_never_waits_for_the_watchdog() {
    let setsid = on_path("setsid").expect("setsid is installed");
    let steps = [
        ("no group yet", "1", "0", "0"),
        ("the group forms between two signals", "0.3", "0", "0.6"),
        ("the watchdog has just started", "0", "0.4", "0"),
        ("no delay", "0", "0", "0"),
    ];
    for (nth, shell) in shells().into_iter().enumerate() {
        for (step, (name, group, before, after)) in steps.into_iter().enumerate() {
            let scratch = crate::test_temp_dir().expect("scratch");
            let shim = scratch.path().join("setsid");
            let text = format!(
                "#!/bin/sh\ncase \"$3\" in *'kill -KILL'*) sleep {group} ;; esac\n\
                 exec {} \"$@\"\n",
                setsid.display()
            );
            std::fs::write(&shim, text).expect("write shim");
            let executable = std::os::unix::fs::PermissionsExt::from_mode(0o755);
            std::fs::set_permissions(&shim, executable).expect("chmod shim");
            let prelude = format!(
                "PATH={}:$PATH; kill() {{ sleep {before}; command kill \"$@\"; sent=$?; \
                 sleep {after}; return $sent; }}; ",
                scratch.path().display()
            );
            let sandbox = HostShell::new(shell, prelude, scratch.path());
            // Seconds no other test sleeps, to find what is left behind.
            let limit = 7100 + 10 * nth as u64 + step as u64;
            let run = sandbox.bash("echo done; exit 3", limit);
            let output = tokio::time::timeout(Duration::from_secs(10), run)
                .await
                .unwrap_or_else(|_| panic!("{shell:?}, {name}: waited for the watchdog"))
                .expect("a result");
            assert!(output.content.contains("done"), "{}", output.content);
            assert_eq!(output.metadata.expect("metadata")["exit_code"], 3);
            // The shim ends after its own delay.
            tokio::time::sleep(Duration::from_millis(1200)).await;
            assert!(!sleeps(limit), "{shell:?}, {name}: the watchdog was left");
        }
    }
}

/// A shell holds `TERM` back while it starts a process, and a process has none of
/// the signals that wait for its parent. So the watchdog can start its `sleep`
/// after every `TERM` has been sent, and die only then.
///
/// `setsid` first on `PATH` runs a watchdog that does this each time.
#[tokio::test]
async fn a_sleep_that_the_watchdog_starts_late_is_ended_too() {
    let setsid = on_path("setsid").expect("setsid is installed");
    for (nth, shell) in shells().into_iter().enumerate() {
        // Seconds no other test sleeps, to find what is left behind.
        let limit = 7060 + nth as u64;
        let scratch = crate::test_temp_dir().expect("scratch");
        let shim = scratch.path().join("setsid");
        let late =
            format!("trap : TERM; (trap \"\" TERM; sleep 0.5); sleep {limit} & kill -KILL $$");
        let setsid = setsid.display();
        let text = format!(
            "#!/bin/sh\ncase \"$3\" in *'kill -KILL'*) exec {setsid} sh -c '{late}' ;; esac\n\
             exec {setsid} \"$@\"\n"
        );
        std::fs::write(&shim, text).expect("write shim");
        let executable = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&shim, executable).expect("chmod shim");
        let prelude = format!("PATH={}:$PATH; ", scratch.path().display());
        let sandbox = HostShell::new(shell, prelude, scratch.path());
        // Long enough for the watchdog to hold `TERM` back.
        let run = sandbox.bash("sleep 0.2; exit 3", limit);
        let output = tokio::time::timeout(Duration::from_secs(10), run).await;
        let output = output.expect("no wait").expect("a result");
        assert_eq!(output.metadata.expect("metadata")["exit_code"], 3);
        assert!(!stays(limit).await, "{shell:?}: the watchdog was left");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn many_short_commands_never_wait_for_the_watchdog() {
    const LIMIT: u64 = 7090;
    let scratch = crate::test_temp_dir().expect("scratch");
    for shell in shells() {
        let sandbox = HostShell::new(shell, String::new(), scratch.path());
        let batches = (0..16).map(|_| async {
            for _ in 0..20 {
                sandbox.bash("true", LIMIT).await.expect("a result");
            }
        });
        let all = futures::future::join_all(batches);
        let ended = tokio::time::timeout(Duration::from_secs(25), all).await;
        assert!(ended.is_ok(), "{shell:?}: a command waited");
    }
    assert!(!stays(LIMIT).await, "a watchdog was left");
}

/// `dash`, the `sh` of Debian, reports a job that a signal ended. The watchdog is
/// no part of the command, so its output must not show that.
///
/// Only `dash` shows the fault, so a CI run without it would prove nothing.
#[tokio::test]
async fn the_watchdog_leaves_no_trace_in_the_output() {
    let missing: Vec<_> = KNOWN_SHELLS
        .into_iter()
        .filter(|shell| on_path(shell[0]).is_none())
        .collect();
    eprintln!("not tested, not on this computer: {missing:?}");
    if std::env::var_os("CI").is_some() {
        assert!(on_path("dash").is_some(), "CI must have `dash`");
    }
    let scratch = crate::test_temp_dir().expect("scratch");
    for shell in shells() {
        let sandbox = HostShell::new(shell, String::new(), scratch.path());
        for command in ["echo out", "echo err >&2"] {
            let output = sandbox.bash(command, 60).await.expect("a result");
            let (text, wanted) = (output.content, without_watchdog(shell, command));
            assert!(text.trim_end().ends_with(&wanted), "{shell:?}: {text}");
        }
    }
}

/// The end of the result of `command` when nothing watches it. It holds what the
/// login profile of this computer prints, which is no fault of the watchdog: on
/// Ubuntu that calls `run-parts` with an option that BusyBox does not know.
fn without_watchdog(shell: &[&str], command: &str) -> String {
    let output = std::process::Command::new(shell[0])
        .args(&shell[1..])
        .args(["-c", &format!("sh -lc '{command}'")])
        .stdin(Stdio::null())
        .output()
        .expect("run the command");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut end = String::from("\n\n");
    end.push_str(stdout.trim_end());
    if !stderr.is_empty() {
        if !stdout.is_empty() {
            end.push_str("\n\n");
        }
        end.push_str("[stderr]\n");
        end.push_str(stderr.trim_end());
    }
    end
}

/// What the timeout promises: all of the command is killed, and only that
/// counts as a timeout.
#[tokio::test]
async fn the_timeout_kills_all_of_a_command() {
    let scratch = crate::test_temp_dir().expect("scratch");
    for shell in shells() {
        let sandbox = HostShell::new(shell, String::new(), scratch.path());
        for (command, seconds) in [
            ("echo part; sleep 7081", 7081),
            ("echo part; trap '' TERM; sleep 7082; sleep 7082", 7082),
            ("echo part; sleep 7083 | cat", 7083),
            ("echo part; sleep 7084 & wait", 7084),
        ] {
            let started = Instant::now();
            let error = sandbox.bash(command, 1).await.expect_err(command);
            let text = format!("{error:#}");
            assert!(
                text.contains("timed out") && text.contains("part"),
                "{text}"
            );
            assert!(started.elapsed() < Duration::from_secs(5), "{command}");
            assert!(!sleeps(seconds), "{shell:?}: {command} survived");
        }
        // The command's own 124, before the limit, is no timeout.
        let output = sandbox.bash("exit 124", 60).await.expect("a result");
        assert_eq!(output.metadata.expect("metadata")["exit_code"], 124);
    }
}

/// Without `setsid` nothing can run, and the call says so at once.
#[tokio::test]
async fn an_image_without_setsid_fails_at_once() {
    let scratch = crate::test_temp_dir().expect("scratch");
    for shell in shells() {
        let missing = "setsid() { return 127; }; ".to_string();
        let sandbox = HostShell::new(shell, missing, scratch.path());
        let run = sandbox.bash("true", 7070);
        let output = tokio::time::timeout(Duration::from_secs(5), run).await;
        let output = output.expect("no wait").expect("a result");
        assert_eq!(output.metadata.expect("metadata")["exit_code"], 127);
    }
}

/// An item of a For each step can hold anything, and nothing in it may run.
#[tokio::test]
async fn a_command_in_a_container_gets_values_as_they_are() {
    let item = "it's \"a\" $(touch x) `touch x`\n; touch x";
    for shell in shells() {
        let dir = crate::test_temp_dir().expect("tempdir");
        let sandbox = HostShell::new(shell, String::new(), dir.path());
        let env = vec![
            ("TEST_ITEM".to_string(), item.to_string()),
            ("TEST_NUMBER".to_string(), "3".to_string()),
        ];
        let command = r#"printf '<%s|%s>' "$TEST_NUMBER" "$TEST_ITEM""#;
        let run = sandbox.bash(command, 20);
        let output = codemason_tools_core::bash::with_command_env(env, run).await;
        let output = output.expect("it runs").content;
        assert!(
            output.contains(&format!("<3|{item}>")),
            "{shell:?}: {output}"
        );
        assert!(!dir.path().join("x").exists(), "{shell:?}");
    }
}
