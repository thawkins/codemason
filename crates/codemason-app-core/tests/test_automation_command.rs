//! `/automation` TUI surface tests (spec `openhands` T-016; FR-013, FR-018).
//!
//! Covers the three TUI obligations: the command lists the configured
//! automations with their trigger and backend, it lists an automation's durable
//! run history, and it reports a disabled service. Persistence tests redirect
//! cwd + `XDG_CONFIG_HOME` into a tempdir so a run never touches the developer's
//! real config.
#![allow(unsafe_code)]
// The test serialiser (`test_lock`) is intentionally held across the async
// `#[tokio::test]` bodies so cwd/env mutations cannot interleave.
#![allow(clippy::await_holding_lock)]
#![cfg(test)]

use std::sync::MutexGuard;

use chrono::{TimeDelta, Utc};
use codemason_agent::storage::RunOwner;
use codemason_app_core::app::App;
use codemason_types::{JobSource, RunOutcome, RunTrigger, ScheduledRun};

#[path = "support/mod.rs"]
mod support;

/// The cwd/env mutations below are process-global; one mutex serialises every
/// test in this binary against them.
/// The process-wide cwd/env lock (see `tests/all.rs`).
fn test_lock() -> MutexGuard<'static, ()> {
    crate::global_env_lock()
}

/// Restores cwd and config env vars on drop.
struct EnvGuard {
    keys: Vec<(&'static str, Option<String>)>,
    cwd: std::path::PathBuf,
}

impl EnvGuard {
    fn new() -> Self {
        Self {
            keys: vec![
                ("XDG_CONFIG_HOME", std::env::var("XDG_CONFIG_HOME").ok()),
                ("CODEMASON_CONFIG", std::env::var("CODEMASON_CONFIG").ok()),
                (
                    "CODEMASON_CONFIG_CONTENT",
                    std::env::var("CODEMASON_CONFIG_CONTENT").ok(),
                ),
            ],
            cwd: std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (k, v) in &self.keys {
            match v {
                Some(val) => unsafe { std::env::set_var(k, val) },
                None => unsafe { std::env::remove_var(k) },
            }
        }
        std::env::set_current_dir(&self.cwd).ok();
    }
}

/// Enter an isolated tempdir project whose user-global config holds `config`.
fn enter_project(
    config: &str,
) -> (
    std::sync::MutexGuard<'static, ()>,
    EnvGuard,
    tempfile::TempDir,
) {
    let guard = test_lock();
    let env_guard = EnvGuard::new();
    let temp = crate::test_temp_dir().expect("tempdir");
    unsafe { std::env::set_var("XDG_CONFIG_HOME", temp.path().join(".config")) };
    unsafe { std::env::remove_var("CODEMASON_CONFIG") };
    unsafe { std::env::remove_var("CODEMASON_CONFIG_CONTENT") };
    std::env::set_current_dir(temp.path()).expect("set cwd");

    std::fs::create_dir_all(temp.path().join(".codemason")).expect("create .codemason");
    // Privileged sections are honoured only in the user-global config, which
    // XDG_CONFIG_HOME above points into the tempdir.
    let global_dir = temp.path().join(".config").join("codemason");
    std::fs::create_dir_all(&global_dir).expect("create global config dir");
    std::fs::write(global_dir.join("codemason.json"), config).expect("write global config");
    (guard, env_guard, temp)
}

/// The text of the most recent message in the message window.
fn last_message(app: &App) -> String {
    app.session
        .messages
        .last()
        .map(codemason_types::message::Message::text_content)
        .unwrap_or_default()
}

/// Who owns the runs of [`seed_run`].
const OWNER: &str = "another-process";

/// Records the live run `seed-run` of `job`, as another process would, in the
/// folder of the test.
fn seed_run(app: &App, job: &str, trigger: RunTrigger) {
    let folder = dunce::canonicalize(&app.cwd_path).expect("canonical");
    let run = ScheduledRun::start(
        "seed-run".to_string(),
        JobSource::Config,
        job.to_string(),
        folder.display().to_string(),
        trigger,
        "local".to_string(),
    );
    let owner = RunOwner {
        token: OWNER,
        now_ms: Utc::now().timestamp_millis(),
        stale_before_ms: 0,
    };
    let started = app.storage.start_scheduled_run(&run, owner);
    assert!(started.expect("seed run"));
}

const AUTOMATION_PROJECT: &str = r#"
{
  "defaultAgent": "general",
  "automation": {
    "enabled": true,
    "automations": [
      {
        "id": "on-issue",
        "agent": "general",
        "prompt": "Triage issue {{payload}}",
        "trigger": { "kind": "webhook" },
        "backend": "local"
      },
      {
        "id": "nightly",
        "trigger": { "kind": "schedule", "schedule": "every 2m" }
      }
    ]
  }
}
"#;

#[tokio::test]
async fn list_shows_configured_automations_with_trigger_and_backend() {
    let (_guard, _env, _temp) = enter_project(AUTOMATION_PROJECT);
    let mut app = support::make_app();
    app.session.session_id = Some("automation-test".to_string());

    app.execute_slash_command("/automation").await;

    let text = last_message(&app);
    assert!(text.contains("From: /automation"), "header: {text}");
    assert!(
        text.contains("on-issue"),
        "webhook automation listed: {text}"
    );
    assert!(
        text.contains("nightly"),
        "schedule automation listed: {text}"
    );
    assert!(text.contains("webhook"), "trigger shown: {text}");
    assert!(text.contains("schedule"), "trigger shown: {text}");
    assert!(text.contains("local"), "backend shown: {text}");
    assert_eq!(app.status, "automation: 2");
}

#[tokio::test]
async fn runs_reports_empty_history() {
    let (_guard, _env, _temp) = enter_project(AUTOMATION_PROJECT);
    let mut app = support::make_app();
    app.session.session_id = Some("automation-test".to_string());

    app.execute_slash_command("/automation runs on-issue").await;

    let text = last_message(&app);
    assert!(
        text.contains("No run history"),
        "empty history reported: {text}"
    );
    assert_eq!(app.status, "automation: 0 runs");
}

#[tokio::test]
async fn runs_lists_persisted_history() {
    let (_guard, _env, _temp) = enter_project(AUTOMATION_PROJECT);
    let mut app = support::make_app();
    app.session.session_id = Some("automation-test".to_string());

    // Seed a durable run record directly, then read it back through the command.
    seed_run(&app, "on-issue", RunTrigger::Webhook);
    let detail = Some("cut off | at\nthe limit");
    let ended =
        app.storage
            .finish_scheduled_run("seed-run", OWNER, RunOutcome::Error, detail, None);
    assert!(ended.expect("finish run"));

    app.execute_slash_command("/automation runs on-issue").await;

    let text = last_message(&app);
    assert!(text.contains("seed-run"), "run id listed: {text}");
    assert!(text.contains("error"), "outcome listed: {text}");
    assert!(text.contains("local"), "backend listed: {text}");
    assert!(
        text.contains("| cut off \\| at the limit |"),
        "the reason stays in its cell: {text}"
    );
    assert_eq!(app.status, "automation: 1 run(s)");
}

#[tokio::test]
async fn run_refuses_a_job_that_is_running() {
    let (_guard, _env, _temp) = enter_project(AUTOMATION_PROJECT);
    let mut app = support::make_app();
    app.session.session_id = Some("automation-test".to_string());
    seed_run(&app, "on-issue", RunTrigger::Manual);

    app.execute_slash_command("/automation run on-issue").await;

    let text = last_message(&app);
    assert!(text.contains("already running"), "refusal: {text}");
    assert_eq!(app.status, "automation: already running");
    let runs = app
        .storage
        .list_scheduled_runs(JobSource::Config, "on-issue", 10);
    assert_eq!(runs.expect("list").len(), 1, "nothing started");
}

#[tokio::test]
async fn run_starts_a_job_in_the_focused_project() {
    let (_guard, _env, temp) = enter_project(AUTOMATION_PROJECT);
    let focused = temp.path().join("focused");
    std::fs::create_dir(&focused).expect("project folder");
    let mut app = support::make_app();
    app.session.session_id = Some("automation-test".to_string());
    app.cwd_path = focused.clone();

    app.execute_slash_command("/automation run on-issue").await;

    assert_eq!(app.status, "automation: run on-issue");
    let runs = app
        .storage
        .list_scheduled_runs(JobSource::Config, "on-issue", 10);
    let runs = runs.expect("list");
    assert_eq!(runs.len(), 1);
    assert!(last_message(&app).contains(&runs[0].id));
    let focused = dunce::canonicalize(&focused).expect("canonical");
    assert_eq!(std::path::Path::new(&runs[0].directory), focused);
}

#[tokio::test]
async fn list_shows_the_stored_due_time() {
    let (_guard, _env, temp) = enter_project(AUTOMATION_PROJECT);
    let mut app = support::make_app();
    app.session.session_id = Some("automation-test".to_string());
    let due = Utc::now() + TimeDelta::days(3);
    let folder = dunce::canonicalize(temp.path()).expect("canonical");
    let stored =
        app.storage
            .set_scheduled_timer("nightly", &folder.display().to_string(), "every 2m", due);
    stored.expect("seed the timer");
    let shown = due.format("%Y-%m-%dT%H:%M:%S").to_string();

    app.execute_slash_command("/automation").await;
    let text = last_message(&app);
    assert!(text.contains(&shown), "{shown} is shown: {text}");

    // Switched off, it does not run next.
    let off = AUTOMATION_PROJECT.replacen("\"enabled\": true", "\"enabled\": false", 1);
    let global = temp.path().join(".config/codemason/codemason.json");
    std::fs::write(global, off).expect("write global config");
    *app.session_processor.cached_config.lock() = None;
    app.execute_slash_command("/automation").await;
    let text = last_message(&app);
    assert!(text.contains("service off"), "{text}");
    assert!(!text.contains(&shown), "no next time: {text}");
}

#[tokio::test]
async fn run_reports_a_disabled_service() {
    let (_guard, _env, _temp) = enter_project(
        r#"{ "defaultAgent": "general", "automation": { "enabled": false, "automations": [] } }"#,
    );
    let mut app = support::make_app();
    app.session.session_id = Some("automation-test".to_string());

    app.execute_slash_command("/automation run on-issue").await;

    let text = last_message(&app);
    assert!(text.contains("disabled"), "disabled reported: {text}");
    assert_eq!(app.status, "automation: disabled");
}

#[tokio::test]
async fn unknown_automation_run_is_refused() {
    let (_guard, _env, _temp) = enter_project(AUTOMATION_PROJECT);
    let mut app = support::make_app();
    app.session.session_id = Some("automation-test".to_string());

    app.execute_slash_command("/automation run nosuch").await;

    let text = last_message(&app);
    assert!(text.contains("No enabled automation"), "refusal: {text}");
    assert_eq!(app.status, "automation: unknown");
}

#[tokio::test]
async fn help_lists_the_subcommands() {
    let (_guard, _env, _temp) = enter_project(AUTOMATION_PROJECT);
    let mut app = support::make_app();
    app.session.session_id = Some("automation-test".to_string());

    app.execute_slash_command("/automation help").await;

    let text = last_message(&app);
    for needle in ["From: /automation help", "runs", "run", "help"] {
        assert!(text.contains(needle), "help must mention {needle}: {text}");
    }
    assert_eq!(app.status, "automation: help");
}
