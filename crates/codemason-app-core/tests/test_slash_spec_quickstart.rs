//! `/spec tasks` keeps a model-written `quickstart.md` (SPECKITGAP Phase 6,
//! G7) and still refreshes its own mechanical one.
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

use slash_support::{app_with_session, enter_project};

const SPEC_MD: &str = "---\nstatus: draft\n---\n# Sample Spec\n\n\
## Functional Requirements\n\n\
### FR-001 - Sample\n\n\
`The system shall always expose the sample behaviour.`\n";

const PLAN_MD: &str = "# Plan\n\n## Tasks\n\n\
| ID | Title | Requirement | Effort | Priority | Status | Dependencies |\n\
|---|---|---|---|---|---|---|\n\
| T-001 | Build the thing | FR-001 | S | Critical | Pending | - |\n";

fn app_with_quickstart(
    quickstart: Option<&str>,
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
    std::fs::write(dir.join("PLAN.md"), PLAN_MD).expect("write PLAN.md");
    if let Some(q) = quickstart {
        std::fs::write(dir.join("quickstart.md"), q).expect("write quickstart");
    }
    let app = app_with_session();
    (guard, env, temp, app)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tasks_keeps_model_written_quickstart() {
    let model = "# Quickstart\n\n1. Run `cargo run -- sample`; expect `ok`.\n";
    let (_g, _e, temp, mut app) = app_with_quickstart(Some(model));
    app.execute_slash_command("/spec tasks sample").await;
    let kept = std::fs::read_to_string(temp.path().join("specs/sample/quickstart.md")).unwrap();
    assert_eq!(kept, model);
    assert_eq!(
        app.status,
        status_text::spec_tasks_written_quickstart_kept("sample", 1)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tasks_writes_fallback_quickstart_when_missing() {
    let (_g, _e, temp, mut app) = app_with_quickstart(None);
    app.execute_slash_command("/spec tasks sample").await;
    let written = std::fs::read_to_string(temp.path().join("specs/sample/quickstart.md")).unwrap();
    assert!(codemason_specs::SpecCommand::is_generated_quickstart(
        &written
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tasks_refreshes_its_own_quickstart() {
    let old = codemason_specs::SpecCommand::build_quickstart_md("sample", "Old", SPEC_MD)
        .unwrap()
        .replace("**Spec:** Old", "**Spec:** Stale title");
    let (_g, _e, temp, mut app) = app_with_quickstart(Some(&old));
    app.execute_slash_command("/spec tasks sample").await;
    let written = std::fs::read_to_string(temp.path().join("specs/sample/quickstart.md")).unwrap();
    assert!(!written.contains("Stale title"), "{written}");
}
