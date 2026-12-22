//! Inline tests for `crash_dump.rs` - compiled inside the module tree
//! via the `#[path]` delegation left in the source file
//! (ANTIPAT M2 inline-test migration; no behaviour change).

use super::*;

#[test]
fn record_round_trips_and_reports_running() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_record(
        &dir.path().join("state"),
        &dir.path().join("cwd"),
        "running",
    )
    .expect("write");

    let path = record_path(&dir.path().join("state"), &dir.path().join("cwd"));
    let content = std::fs::read_to_string(&path).expect("read");
    let record: CrashRecord = serde_json::from_str(&content).expect("parse");
    assert_eq!(record.pid, std::process::id());
    assert_eq!(record.status, "running");
    assert!(record.is_unclean());
    assert_ne!(record.core_dump_hint, "");
}

#[test]
fn clean_exit_is_not_reported_as_unclean() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_record(
        &dir.path().join("state"),
        &dir.path().join("cwd"),
        "clean exit",
    )
    .expect("write");

    assert!(
        previous_unclean_exit(&dir.path().join("state"), &dir.path().join("cwd"))
            .expect("scan")
            .is_none()
    );
}

#[test]
fn live_pid_is_not_reported_as_unclean() {
    let dir = tempfile::tempdir().expect("tempdir");
    // The record names this very process, which is obviously still alive.
    write_record(
        &dir.path().join("state"),
        &dir.path().join("cwd"),
        "running",
    )
    .expect("write");

    assert!(
        previous_unclean_exit(&dir.path().join("state"), &dir.path().join("cwd"))
            .expect("scan")
            .is_none()
    );
}

#[test]
fn missing_marker_reports_nothing() {
    let dir = tempfile::tempdir().expect("tempdir");
    assert!(
        previous_unclean_exit(&dir.path().join("state"), &dir.path().join("cwd"))
            .expect("scan")
            .is_none()
    );
}

#[test]
fn marker_is_written_under_the_state_dir_not_the_project() {
    // The marker used to live in `<project>/log/panics/`, so every start
    // created that folder in the user's project even when nothing panicked.
    let dir = tempfile::tempdir().expect("tempdir");
    let state = dir.path().join("state");
    let cwd = dir.path().join("cwd");
    std::fs::create_dir_all(&cwd).expect("cwd");
    let path = write_record(&state, &cwd, "running").expect("write");
    assert!(
        path.starts_with(state.join("logs").join("panics")),
        "{}",
        path.display()
    );
    assert!(
        !cwd.join("log").exists(),
        "the marker created a folder in the project"
    );
}

#[test]
fn each_project_has_its_own_marker() {
    // Two projects started from the same user account must not overwrite
    // (and so hide) each other's unclean exit.
    let dir = tempfile::tempdir().expect("tempdir");
    let state = dir.path().join("state");
    let a = record_path(&state, &dir.path().join("a"));
    let b = record_path(&state, &dir.path().join("b"));
    assert_ne!(a, b);
    assert_eq!(
        a,
        record_path(&state, &dir.path().join("a")),
        "the path must be stable"
    );
}

#[test]
fn exited_pid_is_not_alive() {
    // A child that has already exited and been reaped: its pid names no live
    // process (pid reuse inside this window is not a realistic concern).
    let mut child = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .arg("--list")
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("spawn child");
    let pid = child.id();
    child.wait().expect("child exits");
    assert!(!process_alive(pid), "an exited pid must not read as alive");
}

#[test]
fn own_pid_is_alive() {
    assert!(process_alive(std::process::id()));
}
