//! `/spec checklist` dispatch and the checklist gate on `/spec impl`
//! (SPECKITGAP Phase 4), driven through the slash command against a real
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

const PLAN_MD: &str = "# Plan\n\n## Tasks\n\n\
| ID | Title | Requirement | Effort | Priority | Status | Dependencies |\n\
|---|---|---|---|---|---|---|\n\
| T-001 | Build the thing | FR-001 | S | Critical | Pending | - |\n";

const BLOCKING: &str = "- [x] CHK001 Done item\n- [ ] CHK002 Is the timeout quantified?\n";

/// An isolated project with the sample spec, optional `checklists/<name>`
/// files, and `config` as its `codemason.json`.
fn app_with(
    config: &str,
    lists: &[(&str, &str)],
) -> (
    std::sync::MutexGuard<'static, ()>,
    slash_support::EnvGuard,
    tempfile::TempDir,
    App,
) {
    let (guard, env, temp) = enter_project(config);
    let dir = temp.path().join("specs").join("sample");
    std::fs::create_dir_all(dir.join("checklists")).expect("create spec dir");
    std::fs::write(dir.join("SPEC.md"), SPEC_MD).expect("write SPEC.md");
    std::fs::write(dir.join("PLAN.md"), PLAN_MD).expect("write PLAN.md");
    if lists.is_empty() {
        std::fs::remove_dir(dir.join("checklists")).expect("remove empty checklists");
    }
    for (name, body) in lists {
        std::fs::write(dir.join("checklists").join(name), body).expect("write checklist");
    }
    let app = app_with_session();
    (guard, env, temp, app)
}

const CFG: &str = r#"{ "defaultAgent": "general" }"#;
const CFG_SEED: &str = r#"{ "defaultAgent": "general", "sdd": { "quality_checklists": true } }"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn impl_refuses_while_an_item_is_unticked() {
    let (_g, _e, _t, mut app) = app_with(CFG, &[("security.md", BLOCKING)]);
    app.execute_slash_command("/spec impl sample").await;
    let text = last_message(&app);
    assert!(text.contains("1 unticked checklist item(s)"), "{text}");
    assert!(
        text.contains("checklists/security.md:2 CHK002 Is the timeout quantified?"),
        "{text}"
    );
    assert!(text.contains("--ignore-checklists"), "{text}");
    assert_eq!(
        app.status,
        status_text::spec_waits_for_checklists("sample", 1)
    );
    assert!(
        !app.session.is_processing,
        "no implementation turn may start"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn impl_runs_when_every_item_is_ticked() {
    let (_g, _e, _t, mut app) = app_with(CFG, &[("security.md", "- [x] CHK001 Done\n")]);
    app.execute_slash_command("/spec impl sample --dry-run")
        .await;
    assert!(
        !all_messages(&app).contains("checklist"),
        "{}",
        all_messages(&app)
    );
    assert_eq!(app.status, status_text::spec_dry_run_complete("sample"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn impl_dry_run_warns_but_completes() {
    let (_g, _e, _t, mut app) = app_with(CFG, &[("security.md", BLOCKING)]);
    app.execute_slash_command("/spec impl sample --dry-run")
        .await;
    let text = all_messages(&app);
    assert!(text.contains("a real run will wait for them"), "{text}");
    assert_eq!(app.status, status_text::spec_dry_run_complete("sample"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn impl_ignore_checklists_starts_anyway() {
    let (_g, _e, _t, mut app) = app_with(CFG, &[("security.md", BLOCKING)]);
    app.execute_slash_command("/spec impl sample --ignore-checklists")
        .await;
    let text = all_messages(&app);
    assert!(
        text.contains("starting anyway (--ignore-checklists)"),
        "{text}"
    );
    assert_ne!(
        app.status,
        status_text::spec_waits_for_checklists("sample", 1)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quality_checklists_flag_seeds_requirements_checklist() {
    let (_g, _e, temp, mut app) = app_with(CFG_SEED, &[]);
    let seeded = temp.path().join("specs/sample/checklists/requirements.md");

    // A dry run never writes.
    app.execute_slash_command("/spec impl sample --dry-run")
        .await;
    assert!(!seeded.exists());

    app.execute_slash_command("/spec impl sample").await;
    let body = std::fs::read_to_string(&seeded).expect("seeded checklist");
    assert!(body.contains("Sample Spec"), "{body}");
    assert_eq!(
        app.status,
        status_text::spec_waits_for_checklists("sample", 5)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_the_flag_nothing_is_seeded() {
    let (_g, _e, temp, mut app) = app_with(CFG, &[]);
    app.execute_slash_command("/spec impl sample --dry-run")
        .await;
    assert!(!temp.path().join("specs/sample/checklists").exists());
    assert_eq!(app.status, status_text::spec_dry_run_complete("sample"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn checklist_command_hands_prompt_to_agent() {
    let (_g, _e, _t, mut app) = app_with(CFG, &[]);
    app.execute_slash_command("/spec checklist sample Security & Auth")
        .await;
    let text = all_messages(&app);
    assert!(
        text.contains("Writing `specs/sample/checklists/security-auth.md`"),
        "{text}"
    );
    // The last message is the prompt handed to the agent.
    assert!(
        last_message(&app).contains("Do NOT tick"),
        "{}",
        last_message(&app)
    );
    assert_eq!(app.status, status_text::spec_writing_checklist("sample"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn checklist_command_extends_existing_file() {
    let (_g, _e, _t, mut app) = app_with(CFG, &[("requirements.md", BLOCKING)]);
    app.execute_slash_command("/spec checklist sample").await;
    assert!(
        all_messages(&app).contains("Extending `specs/sample/checklists/requirements.md`"),
        "{}",
        all_messages(&app)
    );
    let prompt = last_message(&app);
    assert!(
        prompt.contains("CHK002 Is the timeout quantified?"),
        "{prompt}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn checklist_command_rejects_unusable_focus_and_missing_id() {
    let (_g, _e, _t, mut app) = app_with(CFG, &[]);
    app.execute_slash_command("/spec checklist sample !!!")
        .await;
    assert_eq!(app.status, status_text::SPEC_CHECKLIST_NO_NAME);
    app.execute_slash_command("/spec checklist").await;
    assert_eq!(app.status, status_text::spec_usage("checklist"));
}
