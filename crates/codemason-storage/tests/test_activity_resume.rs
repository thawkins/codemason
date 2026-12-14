//! Appends to an interrupted run are rejected (maka spec FR-006, FR-010);
//! active and completed runs accept them.

#![forbid(unsafe_code)]

use codemason_storage::activity_log::{ActivityLog, AppendError};
use codemason_types::activity::{EventKind, RunStatus, TerminationReason};
use codemason_types::id::RunId;

#[test]
fn interrupted_run_rejects_new_appends() {
    // FR-006: while interrupted, new events cannot be appended.
    let log = ActivityLog::open_in_memory().expect("open");
    let run = RunId::from("run-1");
    log.record_model_message(&run, "user", "hi", None)
        .expect("msg");
    log.record_termination(&run, TerminationReason::Interrupted)
        .expect("interrupt");

    // Append is rejected.
    let err = log
        .record_model_message(&run, "assistant", "hello", None)
        .unwrap_err();
    assert!(
        matches!(err, AppendError::RunInterrupted { ref run_id } if *run_id == run),
        "expected RunInterrupted, got {err:?}"
    );
    // The run is still resumable.
    assert_eq!(log.run_status(&run).unwrap(), RunStatus::Interrupted);
}

#[test]
fn interrupted_run_rejects_raw_append() {
    let log = ActivityLog::open_in_memory().expect("open");
    let run = RunId::from("run-1");
    log.record_termination(&run, TerminationReason::Interrupted)
        .expect("interrupt");

    let event = codemason_types::activity::ActivityEvent::new(
        run.clone(),
        1,
        EventKind::Lifecycle { event: "x".into() },
    );
    let err = log.append(&event).unwrap_err();
    assert!(matches!(err, AppendError::RunInterrupted { .. }));
}

#[test]
fn active_run_allows_appends() {
    // A run that is NOT interrupted accepts appends normally.
    let log = ActivityLog::open_in_memory().expect("open");
    let run = RunId::from("run-1");
    log.record_model_message(&run, "user", "hi", None)
        .expect("msg");
    // No termination -> Active -> appends allowed.
    log.record_model_message(&run, "assistant", "hello", None)
        .expect("msg2");
    assert_eq!(log.run_status(&run).unwrap(), RunStatus::Active);
}

#[test]
fn completed_run_allows_appends() {
    // A completed run is NOT interrupted, so appends are allowed (the store
    // doesn't block completed runs - only interrupted ones per FR-006).
    let log = ActivityLog::open_in_memory().expect("open");
    let run = RunId::from("run-1");
    log.record_termination(&run, TerminationReason::Completed)
        .expect("term");
    // Append after completion is allowed (not interrupted).
    log.record_model_message(&run, "user", "more", None)
        .expect("msg");
    assert_eq!(log.count(&run).unwrap(), 2);
}
