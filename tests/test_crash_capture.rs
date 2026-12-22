//! Crash-dump integration tests.
//!
//! Exercises the crash-marker failure-capture path directly. `crash_dump` lives in the
//! binary crate, so this test re-imports its source with `#[path]` and supplies
//! the `chrono`/`serde`/`serde_json`/`libc` it depends on — none of which are
//! re-declared here because they come from the workspace-level build graph.
//!
//! A stack overflow aborts the process by design, so it cannot be asserted
//! in-process; exercise that path with `cargo run` and inspect the marker plus
//! `coredumpctl list` afterwards.

// The crash marker left behind by an abort must be detectable, and a clean
// exit must not be. `crash_dump` lives in the binary crate, so its source is
// pulled in here; the surrounding test target already depends on `chrono`,
// `serde`, `serde_json`, and `libc` through the binary.
#[path = "../src/crash_dump.rs"]
mod crash_dump;
use crash_dump::CrashRecord;

#[test]
fn crash_marker_records_and_reports_unclean_exit() {
    let dir = tempfile::tempdir().expect("tempdir");
    let state = dir.path().join("state");
    let cwd = dir.path().join("cwd");
    let path = crash_dump::write_record(&state, &cwd, "running").expect("write");
    assert!(path.starts_with(state.join("logs").join("panics")));

    // A pid that cannot exist on this kernel (max pid + 1) simulates the
    // process having died without unwinding.
    let mut record: CrashRecord =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("parse");
    record.pid = 4_194_304;
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&record).expect("serialise"),
    )
    .expect("rewrite");

    let found = crash_dump::previous_unclean_exit(&state, &cwd)
        .expect("scan")
        .expect("unclean exit expected");
    assert!(found.is_unclean());
    assert!(found.core_dump_hint.contains("core"));
}

// The GUI's quit safety net ends the process with `process::exit` and stamps
// the marker `forced exit` first: a deliberate exit, not a crash to report.
#[test]
fn crash_marker_forced_exit_is_not_reported_as_unclean() {
    let dir = tempfile::tempdir().expect("tempdir");
    let state = dir.path().join("state");
    let cwd = dir.path().join("cwd");
    crash_dump::write_record(&state, &cwd, "running").expect("write running");
    crash_dump::write_record(&state, &cwd, "forced exit").expect("write forced");
    let found = crash_dump::previous_unclean_exit(&state, &cwd).expect("scan");
    assert!(
        found.is_none(),
        "forced exit must not be reported as a crash"
    );
}
