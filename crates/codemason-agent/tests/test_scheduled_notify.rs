//! Tests-only coverage for the notification payloads of scheduled runs and
//! endpoint/token resolution (`codemason_agent::scheduled::notify`).
//!
//! Covers the provider payloads, the token lookup, the endpoint inert-detection,
//! and `dispatch_all`'s no-target and inert-target branches (no network is
//! reached for an inert target).

use codemason_agent::scheduled::notify::{
    DispatchOutcome, dispatch_all, endpoint_for, payload_for, resolve_token, waiting_payload_for,
};
use codemason_config::DispatchTarget;
use codemason_storage::{WaitKind, WaitingStep};
use codemason_types::{JobSource, RunOutcome, RunTrigger, ScheduledRun};

fn target(kind: &str) -> DispatchTarget {
    DispatchTarget {
        kind: kind.to_string(),
        url: None,
        token_env: None,
        target: None,
    }
}

fn finished_run() -> ScheduledRun {
    let mut run = ScheduledRun::start(
        "run-1".to_string(),
        JobSource::Config,
        "auto-1".to_string(),
        "/project".to_string(),
        RunTrigger::Manual,
        "local".to_string(),
    );
    run.outcome = Some(RunOutcome::Success);
    run.ended_at = Some(run.started_at);
    run
}

#[test]
fn dispatch_payloads_are_provider_shaped() {
    let run = finished_run();

    let slack = payload_for(
        &DispatchTarget {
            target: Some("alerts".to_string()),
            ..target("slack")
        },
        &run,
    );
    assert_eq!(slack["channel"], "alerts");
    assert!(slack["text"].as_str().unwrap().contains("auto-1"));
    assert!(slack["text"].as_str().unwrap().contains("success"));

    let github = payload_for(&target("github"), &run);
    assert!(github["title"].as_str().unwrap().contains("auto-1"));
    assert!(github["body"].as_str().unwrap().contains("run-1"));

    let generic = payload_for(&target("webhook"), &run);
    assert_eq!(generic["job_id"], "auto-1");
    assert_eq!(generic["run_id"], "run-1");
    assert_eq!(generic["outcome"], "success");
    assert_eq!(generic["backend"], "local");
}

#[test]
fn resolve_token_reads_only_the_named_env_var() {
    // FR-035: the token is read from the environment at dispatch time.
    let unset = DispatchTarget {
        token_env: Some("CODEMASON_SCHEDULED_TEST_TOKEN_XYZ".to_string()),
        ..target("slack")
    };
    assert!(resolve_token(&unset).is_none());
    // A target naming no var resolves to nothing.
    assert!(resolve_token(&target("slack")).is_none());
}

#[test]
fn payload_for_linear_is_issue_shaped() {
    let mut t = target("linear");
    t.target = Some("TEAM-42".to_string());
    let payload = payload_for(&t, &finished_run());
    assert!(payload["title"].as_str().unwrap().contains("auto-1"));
    assert_eq!(payload["teamId"], "TEAM-42");
    assert!(payload["description"].as_str().unwrap().contains("run-1"));
}

#[test]
fn payload_for_notion_is_database_shaped() {
    let mut t = target("notion");
    t.target = Some("db-abc".to_string());
    let payload = payload_for(&t, &finished_run());
    assert_eq!(payload["parent"]["database_id"], "db-abc");
    assert_eq!(
        payload["properties"]["Name"]["title"][0]["text"]["content"],
        "Scheduled job `auto-1`"
    );
    assert_eq!(
        payload["properties"]["Outcome"]["rich_text"][0]["text"]["content"],
        "success"
    );
}

#[test]
fn payload_for_running_run_uses_running_outcome() {
    // A run with no terminal outcome reports `running`.
    let run = ScheduledRun::start(
        "run-2".to_string(),
        JobSource::Config,
        "auto-2".to_string(),
        "/project".to_string(),
        RunTrigger::Webhook,
        "local".to_string(),
    );
    let payload = payload_for(&target("webhook"), &run);
    assert_eq!(payload["job_id"], "auto-2");
    assert_eq!(payload["outcome"], "running");
    assert_eq!(payload["trigger"], "webhook");
    assert!(payload["ended_at"].is_null());
}

#[test]
fn endpoint_for_returns_trimmed_url_or_none() {
    let mut t = target("webhook");
    assert!(endpoint_for(&t).is_none());
    t.url = Some("   ".to_string());
    assert!(endpoint_for(&t).is_none(), "a blank url is inert");
    t.url = Some("  http://x/y  ".to_string());
    assert_eq!(endpoint_for(&t).as_deref(), Some("http://x/y"));
}

#[test]
fn dispatch_target_kind_lower_normalises() {
    let mut t = target("  SLACK ");
    assert_eq!(t.kind_lower(), "slack");
    t.kind = "GitHub".to_string();
    assert_eq!(t.kind_lower(), "github");
}

#[tokio::test]
async fn dispatch_all_with_no_targets_is_empty() {
    let outcomes = dispatch_all(&[], &finished_run()).await;
    assert_eq!(outcomes, [] as [DispatchOutcome; 0]);
}

#[tokio::test]
async fn dispatch_all_reports_a_target_with_no_url_as_inert() {
    // A target with no url is inert without any network call.
    let outcomes = dispatch_all(&[target("webhook")], &finished_run()).await;
    assert_eq!(outcomes.len(), 1);
    match &outcomes[0] {
        DispatchOutcome::Inert { kind, reason } => {
            assert_eq!(kind, "webhook");
            assert!(reason.contains("no `url`"), "reason: {reason}");
        }
        other => panic!("expected Inert, got {other:?}"),
    }
    assert!(!outcomes[0].is_delivered());
}

#[tokio::test]
async fn a_failed_notification_does_not_name_the_url() {
    // A chat webhook carries its secret in the path. Nothing listens on
    // port 1, and the system never hands it out to another test.
    let mut t = target("slack");
    t.url = Some("http://127.0.0.1:1/services/secret-part".to_string());

    let outcomes = dispatch_all(&[t], &finished_run()).await;

    let [DispatchOutcome::Failed { error, .. }] = outcomes.as_slice() else {
        panic!("expected Failed, got {outcomes:?}");
    };
    assert!(error.starts_with("request failed"), "error: {error}");
    assert!(!error.contains("secret-part"), "error: {error}");
}

#[test]
fn a_waiting_run_is_told_in_the_shape_of_each_target() {
    let run = ScheduledRun {
        outcome: None,
        ended_at: None,
        workflow: Some("release".to_string()),
        workflow_run_id: Some("0123456789abcdef".to_string()),
        ..finished_run()
    };
    let waiting = WaitingStep {
        step: "accept".to_string(),
        attempt: 2,
        kind: WaitKind::Approval,
    };
    let to = |kind: &str| DispatchTarget {
        target: Some("T-1".to_string()),
        ..target(kind)
    };
    let payload = |kind: &str| waiting_payload_for(&to(kind), &run, &waiting, false);
    let summary = "Scheduled job `auto-1` waits for approval: workflow `release`, step \
                   `accept`, run 01234567. To approve: `cdmn workflow approve 01234567`";
    let title = "Scheduled job `auto-1` waits for approval";

    let slack = payload("slack");
    assert_eq!(slack["channel"], "T-1");
    assert_eq!(slack["text"], summary);
    let github = payload("github");
    assert_eq!(github["title"], title);
    assert_eq!(github["body"], summary);
    let linear = payload("linear");
    assert_eq!(linear["title"], title);
    assert_eq!(linear["description"], summary);
    assert_eq!(linear["teamId"], "T-1");
    // A database refuses properties it does not have, so these are the ones of
    // the message at the end. The rest is the text of the page.
    let notion = payload("notion");
    assert_eq!(notion["parent"]["database_id"], "T-1");
    let ended = payload_for(&to("notion"), &run);
    let names = |payload: &serde_json::Value| {
        let properties = payload["properties"].as_object().expect("properties");
        properties.keys().cloned().collect::<Vec<_>>()
    };
    assert_eq!(names(&notion), names(&ended));
    let outcome = &notion["properties"]["Outcome"]["rich_text"][0]["text"]["content"];
    assert_eq!(outcome, "waiting for approval");
    let page = &notion["children"][0]["paragraph"]["rich_text"][0]["text"]["content"];
    assert_eq!(page, summary);
    for kind in ["webhook", "other"] {
        let generic = payload(kind);
        assert_eq!(generic["job_id"], "auto-1");
        assert_eq!(generic["run_id"], "run-1");
        assert_eq!(generic["outcome"], "waiting for approval");
        assert_eq!(generic["workflow"], "release");
        assert_eq!(generic["workflow_run"], "01234567");
        assert_eq!(generic["step"], "accept");
        assert_eq!(generic["command"], "cdmn workflow approve 01234567");
    }

    // Several wait, so the command says which one it means.
    for kind in ["slack", "github", "linear", "notion", "webhook"] {
        let payload = waiting_payload_for(&to(kind), &run, &waiting, true).to_string();
        let command = "cdmn workflow approve 01234567 accept";
        assert!(payload.contains(command), "{kind}: {payload}");
    }
}
