//! Project template overrides (`specs/.templates/<name>.md`, SPECKITGAP
//! Phase 6 G8) reaching the generation prompts and `/spec constitution`.
#![allow(unsafe_code)]
#![cfg(test)]
// The isolation harness holds a process-global mutex across the async test body
// so cwd/env mutations cannot interleave.
#![allow(clippy::await_holding_lock)]

use codemason_app_core::app::App;

#[path = "slash_support/mod.rs"]
mod slash_support;
#[path = "support/mod.rs"]
mod support;

use slash_support::{app_with_session, enter_project, last_message};

/// An isolated project with `specs/.templates/<name>.md` for each pair.
fn app_with_templates(
    templates: &[(&str, &str)],
) -> (
    std::sync::MutexGuard<'static, ()>,
    slash_support::EnvGuard,
    tempfile::TempDir,
    App,
) {
    let (guard, env, temp) = enter_project(r#"{ "defaultAgent": "general" }"#);
    let dir = temp.path().join("specs").join(".templates");
    std::fs::create_dir_all(&dir).expect("create templates dir");
    for (name, body) in templates {
        std::fs::write(dir.join(format!("{name}.md")), body).expect("write template");
    }
    let app = app_with_session();
    (guard, env, temp, app)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn specify_prompt_carries_spec_template() {
    let (_g, _e, _t, mut app) = app_with_templates(&[("spec", "## Risks And Mitigations\n")]);
    app.execute_slash_command("/spec specify notes Sync notes between devices")
        .await;
    let prompt = last_message(&app);
    assert!(
        prompt.contains("Project template for `specs/notes/SPEC.md`"),
        "{prompt}"
    );
    assert!(prompt.contains("## Risks And Mitigations"), "{prompt}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_prompt_carries_only_existing_templates() {
    let (_g, _e, _t, mut app) = app_with_templates(&[("testplan", "## Smoke Tests\n")]);
    app.execute_slash_command("/spec create notes Sync notes between devices")
        .await;
    let prompt = last_message(&app);
    assert!(prompt.contains("specs/notes/TESTPLAN.md`.**"), "{prompt}");
    assert!(prompt.contains("## Smoke Tests"), "{prompt}");
    assert!(
        !prompt.contains("Project template for `specs/notes/SPEC.md`"),
        "{prompt}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_templates_leaves_prompt_unchanged() {
    let (_g, _e, _t, mut app) = app_with_templates(&[]);
    app.execute_slash_command("/spec specify notes Sync notes between devices")
        .await;
    assert!(!last_message(&app).contains("Project template"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn constitution_override_replaces_default_articles() {
    let body = "# Constitution\n\n## Article 1: Offline-First\n\nWork without a network.\n";
    let (_g, _e, temp, mut app) = app_with_templates(&[("constitution", body)]);
    app.execute_slash_command("/spec constitution").await;
    let written = std::fs::read_to_string(temp.path().join("specs/CONSTITUTION.md")).unwrap();
    assert_eq!(written, body);
}
