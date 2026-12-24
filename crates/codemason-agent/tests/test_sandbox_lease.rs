//! The idle-timeout scripts, run with a real `sh` (spec `k8sspec` section 7.6).

use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use codemason_agent::backend::hosted::lease::POD_LEASE;

const SECOND: Duration = Duration::from_secs(1);

/// A lease directory of this test's own, not yet created.
fn lease_dir(test: &str) -> String {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/sandbox_lease")
        .join(format!("{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir.to_str().expect("utf-8 path").to_string()
}

fn sh(script: &str) -> Command {
    let mut command = Command::new("sh");
    command.arg("-c").arg(script);
    command
}

fn spawn_watch(dir: &str) -> Child {
    sh(&POD_LEASE.watch_in(dir, SECOND, SECOND))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("sh")
}

#[test]
fn the_pod_watches_its_own_directory() {
    let script = POD_LEASE.watch(Duration::from_secs(3600));
    assert!(script.contains("/tmp/.codemason-lease"));
    assert!(script.contains("$(date +%s) + 3600"));
    assert!(script.contains("sleep 30 & wait $!"));
    assert!(script.contains("|| exit 0"));
}

#[test]
fn the_lease_ends_an_idle_sandbox() {
    let mut watch = spawn_watch(&lease_dir("idle"));
    let started = Instant::now();
    let status = loop {
        if let Some(status) = watch.try_wait().expect("wait") {
            break status;
        }
        if started.elapsed() > Duration::from_secs(5) {
            let _ = watch.kill();
            panic!("the watch script did not end an idle sandbox");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(status.code(), Some(0));
}

#[test]
fn a_short_call_does_not_shorten_a_long_lease() {
    let dir = lease_dir("long");
    for hold in [60, 1] {
        let status = sh(&POD_LEASE.hold_in(&dir, "true", Duration::from_secs(hold)))
            .status()
            .expect("sh");
        assert!(status.success());
    }
    let mut watch = spawn_watch(&dir);
    std::thread::sleep(Duration::from_secs(4));
    let ended = watch.try_wait().expect("wait");
    let _ = watch.kill();
    let _ = watch.wait();
    assert!(ended.is_none(), "the long lease was lost: {ended:?}");
}

/// A call can arrive while the watch script looks at the old leases. Here the
/// removal of the expired lease makes a new one, which that look has missed.
#[test]
fn a_lease_made_during_the_check_is_seen() {
    let dir = lease_dir("late");
    let watch = POD_LEASE.watch_in(&dir, SECOND, SECOND);
    let script = format!("rm() {{ : > '{dir}/9999999999'; command rm \"$@\"; }}\n{watch}");
    let mut watch = sh(&script).stdin(Stdio::null()).spawn().expect("sh");
    std::thread::sleep(Duration::from_secs(4));
    let ended = watch.try_wait().expect("wait");
    let _ = watch.kill();
    let _ = watch.wait();
    assert!(ended.is_none(), "the new lease was missed: {ended:?}");
}

#[test]
fn a_leased_script_keeps_its_exit_code() {
    let status = sh(&POD_LEASE.hold_in(&lease_dir("exit"), "exit 7", SECOND))
        .status()
        .expect("sh");
    assert_eq!(status.code(), Some(7));
}

#[test]
fn a_leased_script_receives_all_of_stdin() {
    let input = "first line\n  $HOME `x` '\"\\\nlast without newline";
    let mut child = sh(&POD_LEASE.hold_in(&lease_dir("stdin"), "cat", SECOND))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("sh");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("write");
    let output = child.wait_with_output().expect("output");
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), input);
}
