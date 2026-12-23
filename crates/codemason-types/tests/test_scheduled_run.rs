//! Coverage for the scheduled-run records (`JobSource`, `RunTrigger`,
//! `RunOutcome`, `ScheduledRun`).
//!
//! These types live in `codemason-types` and are consumed by `codemason-storage`;
//! the label round-trips must not drift or a corrupt row could read as a
//! success.

use codemason_types::{JobSource, RunOutcome, RunTrigger, ScheduledRun};

fn start(id: &str, trigger: RunTrigger, backend: &str) -> ScheduledRun {
    ScheduledRun::start(
        id.to_string(),
        JobSource::Config,
        "job-7".to_string(),
        "/work".to_string(),
        trigger,
        backend.to_string(),
    )
}

#[test]
fn trigger_as_str_display_and_from_label_agree() {
    for (trigger, label) in [
        (RunTrigger::Webhook, "webhook"),
        (RunTrigger::Schedule, "schedule"),
        (RunTrigger::Manual, "manual"),
    ] {
        assert_eq!(trigger.as_str(), label);
        assert_eq!(trigger.to_string(), label);
        assert_eq!(RunTrigger::from_label(label), trigger);
    }
}

#[test]
fn trigger_from_label_defaults_to_manual_for_unknown_values() {
    assert_eq!(RunTrigger::from_label("nonsense"), RunTrigger::Manual);
    assert_eq!(RunTrigger::from_label(""), RunTrigger::Manual);
    assert_eq!(RunTrigger::from_label("WEBHOOK"), RunTrigger::Manual);
}

#[test]
fn trigger_serializes_snake_case() {
    assert_eq!(
        serde_json::to_string(&RunTrigger::Webhook).expect("serialize"),
        "\"webhook\""
    );
    let back: RunTrigger = serde_json::from_str("\"schedule\"").expect("deserialize");
    assert_eq!(back, RunTrigger::Schedule);
}

#[test]
fn source_labels_agree_and_unknown_reads_as_config() {
    for (source, label) in [(JobSource::App, "app"), (JobSource::Config, "config")] {
        assert_eq!(source.as_str(), label);
        assert_eq!(source.to_string(), label);
        assert_eq!(JobSource::from_label(label), source);
        assert_eq!(
            serde_json::to_string(&source).expect("serialize"),
            format!("\"{label}\"")
        );
    }
    assert_eq!(JobSource::from_label("APP"), JobSource::Config);
    assert_eq!(JobSource::from_label(""), JobSource::Config);
}

#[test]
fn outcome_as_str_display_and_from_label_agree() {
    for (outcome, label) in [
        (RunOutcome::Success, "success"),
        (RunOutcome::Error, "error"),
        (RunOutcome::Cancelled, "cancelled"),
    ] {
        assert_eq!(outcome.as_str(), label);
        assert_eq!(outcome.to_string(), label);
        assert_eq!(RunOutcome::from_label(label), outcome);
    }
}

#[test]
fn outcome_skipped_round_trips() {
    assert_eq!(RunOutcome::Skipped.as_str(), "skipped");
    assert_eq!(RunOutcome::Skipped.to_string(), "skipped");
    assert_eq!(RunOutcome::from_label("skipped"), RunOutcome::Skipped);
    assert_eq!(
        serde_json::to_string(&RunOutcome::Skipped).expect("serialize"),
        "\"skipped\""
    );
}

#[test]
fn outcome_from_label_defaults_to_error_so_a_corrupt_row_never_reads_as_success() {
    assert_eq!(RunOutcome::from_label("garbage"), RunOutcome::Error);
    assert_eq!(RunOutcome::from_label(""), RunOutcome::Error);
    assert_eq!(RunOutcome::from_label("SUCCESS"), RunOutcome::Error);
}

#[test]
fn run_start_is_not_terminal_and_has_no_outcome() {
    let run = start("run-1", RunTrigger::Webhook, "local");
    assert_eq!(run.id, "run-1");
    assert_eq!(run.source, JobSource::Config);
    assert_eq!(run.job_id, "job-7");
    assert_eq!(run.directory, "/work");
    assert_eq!(run.trigger, RunTrigger::Webhook);
    assert_eq!(run.backend, "local");
    assert!(run.ended_at.is_none());
    assert!(run.outcome.is_none());
    assert!(run.output_ref.is_none());
    assert!(run.session_id.is_none());
    assert!(run.detail.is_none());
    assert!(!run.suspended);
    assert!(!run.is_terminal());
}

#[test]
fn a_run_with_an_end_time_is_terminal() {
    let mut run = start("run-2", RunTrigger::Schedule, "podman");
    run.ended_at = Some(chrono::Utc::now());
    run.outcome = Some(RunOutcome::Success);
    run.output_ref = Some("child-session".to_string());
    assert!(run.is_terminal());
}

#[test]
fn scheduled_run_roundtrips_through_serde() {
    let run = start("run-3", RunTrigger::Manual, "remote");
    let json = serde_json::to_string(&run).expect("serialize");
    let back: ScheduledRun = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(run, back);
}
