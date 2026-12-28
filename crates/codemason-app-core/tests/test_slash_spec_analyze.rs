//! `/spec analyze` dispatch and the `/spec impl` analysis warning
//! (SPECKITGAP Phase 3), driven through the slash command against a real
//! spec in an isolated project.
#![allow(unsafe_code)]
#![cfg(test)]
// The isolation harness holds a process-global mutex across the async test body
// so cwd/env mutations cannot interleave.
#![allow(clippy::await_holding_lock)]

use codemason_app_core::app::App;
use codemason_app_core::status_text;

#[path = "slash_support/mod.rs"]
mod slash_support;
#[path = "support/mod.rs"]
mod support;

use slash_support::{all_messages, app_with_session, enter_project, last_message};

const SPEC_MD: &str = "---\nstatus: draft\n---\n# Sample Spec\n\n\
## Functional Requirements\n\n\
### FR-001 - Sample\n\n\
`The system shall always expose the sample behaviour.`\n";

const PLAN_OK: &str = "# Plan\n\n## Tasks\n\n\
| ID | Title | Requirement | Effort | Priority | Status | Dependencies |\n\
|---|---|---|---|---|---|---|\n\
| T-001 | Build the thing | FR-001 | S | Critical | Pending | - |\n";

const PLAN_BAD_REF: &str = "# Plan\n\n## Tasks\n\n\
| ID | Title | Requirement | Effort | Priority | Status | Dependencies |\n\
|---|---|---|---|---|---|---|\n\
| T-001 | Build the thing | FR-001 | S | Critical | Pending | - |\n\
| T-002 | Ghost | FR-009 | S | Low | Pending | - |\n";

fn app_with_plan(
    plan_md: &str,
) -> (
    std::sync::MutexGuard<'static, ()>,
    slash_support::EnvGuard,
    tempfile::TempDir,
    App,
) {
    let (guard, env, temp) = enter_project(r#"{ "defaultAgent": "general" }"#);
    let dir = temp.path().join("specs").join("sample");
    std::fs::create_dir_all(&dir).expect("create spec dir");
    std::fs::write(dir.join("SPEC.md"), SPEC_MD).expect("write SPEC.md");
    std::fs::write(dir.join("PLAN.md"), plan_md).expect("write PLAN.md");
    let app = app_with_session();
    (guard, env, temp, app)
}

/// Every file under `specs/` with its bytes, to prove a command wrote nothing.
fn snapshot(root: &std::path::Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![root.join("specs")];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("read dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let bytes = std::fs::read(&path).expect("read file");
                out.push((path, bytes));
            }
        }
    }
    out.sort();
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn analyze_clean_spec_reports_no_issues() {
    let (_g, _e, _t, mut app) = app_with_plan(PLAN_OK);
    app.execute_slash_command("/spec analyze sample").await;
    let text = last_message(&app);
    assert!(text.contains("No issues found"), "{text}");
    assert_eq!(app.status, status_text::spec_analysed("sample", 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn analyze_reports_unknown_requirement_and_writes_nothing() {
    let (_g, _e, temp, mut app) = app_with_plan(PLAN_BAD_REF);
    let before = snapshot(temp.path());
    app.execute_slash_command("/spec analyze sample").await;
    let text = last_message(&app);
    assert!(text.contains("1 critical"), "{text}");
    assert!(text.contains("FR-009"), "{text}");
    assert_eq!(snapshot(temp.path()), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn analyze_without_id_is_usage_error() {
    let (_g, _e, _t, mut app) = app_with_plan(PLAN_OK);
    app.execute_slash_command("/spec analyze").await;
    assert_eq!(app.status, status_text::spec_usage("analyze"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn impl_warns_on_critical_findings() {
    let (_g, _e, _t, mut app) = app_with_plan(PLAN_BAD_REF);
    app.execute_slash_command("/spec impl sample --dry-run")
        .await;
    let text = all_messages(&app);
    assert!(text.contains("1 critical"), "{text}");
    assert!(text.contains("/spec analyze sample"), "{text}");
    // The warning is its own paragraph, not run into the dry-run summary.
    assert!(text.contains("This does not stop the run.\n\n"), "{text}");
    assert_eq!(app.status, status_text::spec_dry_run_complete("sample"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn impl_does_not_warn_on_clean_spec() {
    let (_g, _e, _t, mut app) = app_with_plan(PLAN_OK);
    app.execute_slash_command("/spec impl sample --dry-run")
        .await;
    assert!(!all_messages(&app).contains("critical"));
}
