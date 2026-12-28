//! `/spec converge` dispatch, the `verified` convergence warning and the
//! converge offer on a finished run's record (SPECKITGAP Phase 5), driven
//! through the slash command against a real spec in an isolated project.
#![allow(unsafe_code)]
#![cfg(test)]
// The isolation harness holds a process-global mutex across the async test body
// so cwd/env mutations cannot interleave.
#![allow(clippy::await_holding_lock)]

use codemason_app_core::app::{App, SpecOutcome};
use codemason_app_core::message_blocks::TranscriptBlock;
use codemason_app_core::status_text;

#[path = "slash_support/mod.rs"]
mod slash_support;
#[path = "support/mod.rs"]
mod support;

use slash_support::{all_messages, app_with_session, enter_project, last_message};

const PLAN_MD: &str = "# Plan\n\n## Tasks\n\n\
| ID | Title | Requirement | Effort | Priority | Status | Dependencies |\n\
|---|---|---|---|---|---|---|\n\
| T-001 | Build the thing | FR-001 | S | Critical | Completed | - |\n\
| T-004 | Test the thing | FR-001 | S | High | Completed | T-001 |\n";

/// An isolated project holding the sample spec at `status`, with
/// `CONVERGENCE.md` when `log` is given.
fn app_with(
    status: &str,
    log: Option<&str>,
) -> (
    std::sync::MutexGuard<'static, ()>,
    slash_support::EnvGuard,
    tempfile::TempDir,
    App,
) {
    let (guard, env, temp) = enter_project(r#"{ "defaultAgent": "general" }"#);
    let dir = temp.path().join("specs").join("sample");
    std::fs::create_dir_all(&dir).expect("create spec dir");
    let spec_md = format!(
        "---\nstatus: {status}\n---\n# Sample Spec\n\n## Functional Requirements\n\n\
         ### FR-001 - Sample\n\n`The system shall always expose the sample behaviour.`\n"
    );
    std::fs::write(dir.join("SPEC.md"), spec_md).expect("write SPEC.md");
    std::fs::write(dir.join("PLAN.md"), PLAN_MD).expect("write PLAN.md");
    if let Some(log) = log {
        std::fs::write(dir.join("CONVERGENCE.md"), log).expect("write log");
    }
    let app = app_with_session();
    (guard, env, temp, app)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn converge_hands_prompt_to_agent_with_next_task_id() {
    let (_g, _e, temp, mut app) = app_with("implemented", None);
    let plan_before = std::fs::read(temp.path().join("specs/sample/PLAN.md")).unwrap();
    app.execute_slash_command("/spec converge sample").await;
    let text = all_messages(&app);
    assert!(text.contains("tasks from T-005"), "{text}");
    let prompt = last_message(&app);
    assert!(prompt.contains("specs/sample/CONVERGENCE.md"), "{prompt}");
    assert!(prompt.contains("from T-005 upwards"), "{prompt}");
    assert_eq!(app.status, status_text::spec_converging("sample"));
    // The command itself writes nothing: only the agent's verdict does.
    assert_eq!(
        std::fs::read(temp.path().join("specs/sample/PLAN.md")).unwrap(),
        plan_before
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn converge_without_id_is_usage_error() {
    let (_g, _e, _t, mut app) = app_with("implemented", None);
    app.execute_slash_command("/spec converge").await;
    assert_eq!(app.status, status_text::spec_usage("converge"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verified_warns_when_never_converged() {
    let (_g, _e, _t, mut app) = app_with("implemented", None);
    app.execute_slash_command("/spec status sample verified")
        .await;
    let text = last_message(&app);
    assert!(
        text.contains("transitioned from `implemented` to `verified`"),
        "{text}"
    );
    assert!(
        text.contains("never been checked for convergence"),
        "{text}"
    );
    assert!(text.contains("/spec converge sample"), "{text}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verified_warns_on_unmet_requirements() {
    let log = "| 2026-12-14 | Not converged | FR-001 |\n";
    let (_g, _e, _t, mut app) = app_with("implemented", Some(log));
    app.execute_slash_command("/spec status sample verified")
        .await;
    let text = last_message(&app);
    assert!(text.contains("transitioned"), "{text}");
    assert!(text.contains("unmet requirements (FR-001)"), "{text}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verified_is_quiet_when_converged() {
    let log = "| 2026-12-14 | Converged | - |\n";
    let (_g, _e, _t, mut app) = app_with("implemented", Some(log));
    app.execute_slash_command("/spec status sample verified")
        .await;
    let text = last_message(&app);
    assert!(text.contains("transitioned"), "{text}");
    assert!(!text.contains("[warn]"), "{text}");
}

#[test]
fn settled_record_text_offers_converge_only_when_implemented() {
    let block = |outcome| TranscriptBlock::SpecSettled {
        spec_id: "sample".to_string(),
        done: 2,
        total: 2,
        outcome,
    };
    assert!(
        block(SpecOutcome::Implemented)
            .plain_text()
            .contains("next: /spec converge sample")
    );
    assert!(
        !block(SpecOutcome::Stopped("blocked".to_string()))
            .plain_text()
            .contains("converge")
    );
}
