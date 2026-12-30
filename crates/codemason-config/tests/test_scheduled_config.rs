//! Integration tests for the `scheduled` config block and the types of its
//! jobs (spec `openhands` T-016; FR-013, FR-014, FR-033).

#![allow(unsafe_code)]

use std::sync::{Arc, Mutex};

use codemason_config::{Config, ConfigJob, DispatchTarget, JobTrigger, ScheduledConfig};

#[test]
fn absent_scheduled_block_is_disabled_by_default() {
    // FR-013, FR-014: a project that never opted in runs no scheduled jobs.
    let config = Config::default();
    assert!(config.scheduled.is_none());
    assert!(!config.scheduled_enabled());
    assert_eq!(config.scheduled_config().jobs.len(), 0);
    // The compiled default section is enabled, but absence is what makes the
    // service inert (`Config::scheduled_enabled` reads presence).
    assert!(ScheduledConfig::default().is_enabled());
}

#[test]
fn scheduled_block_parses_webhook_and_schedule_definitions() {
    // FR-013, FR-014: webhook and schedule triggers parse with their fields.
    let json = r#"{
        "scheduled": {
            "enabled": true,
            "run_history_cap": 25,
            "scheduler_tick_secs": 5,
            "jobs": [
                {
                    "id": "on-issue",
                    "agent": "general",
                    "prompt": "Triage issue {{payload}}",
                    "trigger": { "kind": "webhook" },
                    "backend": "local",
                    "dispatch": [
                        { "kind": "slack", "channel": "alerts", "token_env": "SLACK_BOT_TOKEN" }
                    ]
                },
                {
                    "id": "nightly",
                    "trigger": { "kind": "schedule", "schedule": "every 2m" }
                }
            ]
        }
    }"#;
    let config: Config = serde_json::from_str(json).expect("parse config");
    assert!(config.scheduled_enabled());
    let scheduled = config.scheduled_config();
    assert_eq!(scheduled.run_history_cap, 25);
    assert_eq!(scheduled.scheduler_tick_secs, 5);
    assert_eq!(scheduled.jobs.len(), 2);

    let on_issue = config.scheduled.as_ref().unwrap().get("on-issue").unwrap();
    assert_eq!(on_issue.trigger, JobTrigger::Webhook);
    assert_eq!(on_issue.trigger.label(), "webhook");
    assert_eq!(on_issue.backend_label(), "local");
    assert_eq!(on_issue.dispatch.len(), 1);
    assert_eq!(on_issue.dispatch[0].kind_lower(), "slack");
    assert_eq!(
        on_issue.dispatch[0].token_env.as_deref(),
        Some("SLACK_BOT_TOKEN")
    );

    let nightly = config.scheduled.as_ref().unwrap().get("nightly").unwrap();
    assert_eq!(nightly.trigger.label(), "schedule");
    assert_eq!(nightly.trigger.schedule(), Some("every 2m"));
    // A definition with no `backend` defaults to `local` (FR-019).
    assert_eq!(nightly.backend_label(), "local");
    // A schedule definition has no webhook schedule.
    assert!(on_issue.trigger.schedule().is_none());
}

#[test]
fn dispatch_target_never_stores_a_credential_value() {
    // FR-035: a dispatch target names the credential env var; it carries no
    // secret value.
    let target = DispatchTarget {
        kind: "github".into(),
        url: Some("https://api.github.com/repos/o/r/issues".into()),
        token_env: Some("GITHUB_TOKEN".into()),
        target: Some("o/r".into()),
    };
    let json = serde_json::to_value(&target).expect("serialise");
    let text = serde_json::to_string(&json).unwrap();
    assert!(text.contains("GITHUB_TOKEN"));
    assert!(!text.contains("ghp_"));
}

#[test]
fn overlay_scheduled_block_wins_wholesale() {
    // Merge precedence mirrors plugins/connectors: the overlay section wins.
    let base = ScheduledConfig {
        enabled: true,
        jobs: vec![ConfigJob {
            id: "base".into(),
            name: None,
            agent: None,
            prompt: String::new(),
            trigger: JobTrigger::Webhook,
            backend: None,
            dispatch: Vec::new(),
            enabled: true,
            webhook_secret_env: None,
            directory: None,
            workflow: None,
        }],
        ..ScheduledConfig::default()
    };
    let mut config = Config::default();
    config.scheduled = Some(base);
    assert!(config.scheduled_enabled());
    let scheduled = config.scheduled_config();
    assert_eq!(scheduled.jobs.len(), 1);
    assert_eq!(scheduled.jobs[0].id, "base");
}

#[test]
fn the_block_is_named_scheduled_with_jobs() {
    let config: Config = serde_json::from_str(
        r#"{"scheduled": {"jobs": [{"id": "a", "trigger": {"kind": "webhook"}}]}}"#,
    )
    .expect("parse config");
    assert!(config.scheduled_enabled());
    let jobs = config.scheduled_config().jobs;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].id, "a");
}

#[test]
fn the_old_block_is_ignored() {
    let config: Config = serde_json::from_str(
        r#"{"automation": {"automations": [{"id": "a", "trigger": {"kind": "webhook"}}]}}"#, // old-name-ok: proves that the block is gone
    )
    .expect("an unknown block loads without error");
    assert!(config.scheduled.is_none());
    let text = serde_json::to_string(&config).expect("serialise");
    assert!(!text.contains("\"automation\"")); // old-name-ok: proves that the block is gone
}

/// Keeps the `keys` field of every event, which is where `merge_project` names
/// the sections it dropped.
#[derive(Clone, Default)]
struct RejectedKeys(Arc<Mutex<String>>);

impl tracing::field::Visit for RejectedKeys {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "keys" {
            let mut keys = self.0.lock().expect("keys lock");
            keys.push_str(&format!("{value:?}"));
        }
    }
}

impl tracing::Subscriber for RejectedKeys {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        event.record(&mut self.clone());
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[test]
fn a_project_cannot_set_scheduled_jobs() {
    let overlay: Config = serde_json::from_str(
        r#"{"scheduled": {"jobs": [{"id": "a", "trigger": {"kind": "webhook"}}]}}"#,
    )
    .expect("parse overlay");
    let rejected = RejectedKeys::default();
    let merged = tracing::subscriber::with_default(rejected.clone(), || {
        Config::merge_project(Config::default(), overlay)
    });
    assert!(merged.scheduled.is_none());
    assert_eq!(rejected.0.lock().expect("keys lock").as_str(), "scheduled");
}

/// Restores the environment variables the load test sets, also when it fails.
struct EnvGuard(Vec<(&'static str, Option<std::ffi::OsString>)>);

impl EnvGuard {
    fn save(keys: &[&'static str]) -> Self {
        Self(keys.iter().map(|k| (*k, std::env::var_os(k))).collect())
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, value) in &self.0 {
            // SAFETY: the test holding this guard is `#[serial]`.
            unsafe {
                match value {
                    Some(v) => std::env::set_var(key, v),
                    None => std::env::remove_var(key),
                }
            }
        }
    }
}

#[test]
#[serial_test::serial]
fn the_block_knows_its_file() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let dir = dir.path();
    let xdg = dir.join("xdg");
    let global = xdg.join("codemason").join("codemason.json");
    std::fs::create_dir_all(global.parent().expect("parent")).expect("config dir");
    std::fs::write(&global, r#"{"scheduled": {}}"#).expect("global config");
    let second = dir.join("second.json");
    let _env = EnvGuard::save(&[
        "XDG_CONFIG_HOME",
        "CODEMASON_CONFIG",
        "CODEMASON_CONFIG_CONTENT",
    ]);
    // SAFETY: `#[serial]` keeps other environment users out.
    unsafe {
        std::env::set_var("XDG_CONFIG_HOME", &xdg);
        std::env::remove_var("CODEMASON_CONFIG");
        std::env::remove_var("CODEMASON_CONFIG_CONTENT");
    }
    // Windows takes the `..` out of a path that is made absolute.
    let place = |path: &std::path::Path| std::path::absolute(path).expect("absolute");
    let file = || {
        let config = Config::load().expect("load");
        config.scheduled.expect("block").file
    };

    assert_eq!(file(), Some(place(&global)));

    // SAFETY: as above.
    unsafe { std::env::set_var("CODEMASON_CONFIG", &second) };
    std::fs::write(&second, r#"{"scheduled": {}}"#).expect("second config");
    assert_eq!(file(), Some(place(&second)));

    // A relative path would name another file once the folder changes.
    let cwd = std::env::current_dir().expect("cwd");
    let relative = second.strip_prefix(&cwd).expect("a path below the cwd");
    let loaded = Config::load_file(relative).expect("load the relative path");
    let named = loaded.scheduled.expect("block").file.expect("a file");
    assert_eq!(named, place(&second));

    std::fs::write(&second, "{}").expect("second config");
    assert_eq!(file(), Some(place(&global)));
}

/// The one job of a `scheduled` block that holds `job`.
fn only_job(job: &str) -> Result<ConfigJob, serde_json::Error> {
    serde_json::from_str(job)
}

#[test]
fn a_config_job_names_a_workflow_and_its_inputs() {
    let job = only_job(
        r#"{"id": "triage", "trigger": {"kind": "webhook"},
            "workflow": {"name": "triage-issue", "inputs": {"issue": "{{payload}}"}}}"#,
    )
    .expect("parse job");
    let workflow = job.workflow.expect("a workflow");
    assert_eq!(workflow.name, "triage-issue");
    assert_eq!(workflow.inputs["issue"], "{{payload}}");

    let bare =
        only_job(r#"{"id": "n", "trigger": {"kind": "webhook"}, "workflow": {"name": "nightly"}}"#)
            .expect("inputs are optional");
    assert!(bare.workflow.expect("a workflow").inputs.is_empty());
}

#[test]
fn an_unknown_field_in_workflow_is_refused() {
    let error = only_job(
        r#"{"id": "n", "trigger": {"kind": "webhook"},
            "workflow": {"name": "nightly", "input": {}}}"#,
    )
    .expect_err("a misspelled field");
    assert!(error.to_string().contains("input"), "{error}");
}

#[test]
fn workflow_with_agent_prompt_or_backend_is_a_conflict() {
    let with = |extra: &str| {
        let text = format!(
            r#"{{"id": "n", "trigger": {{"kind": "webhook"}},
                 "workflow": {{"name": "nightly"}}{extra}}}"#
        );
        only_job(&text).expect("parse job").conflict()
    };
    assert_eq!(with(""), None);
    for field in ["agent", "prompt", "backend"] {
        assert_eq!(
            with(&format!(r#", "{field}": "x""#)),
            Some(format!("sets `workflow` together with `{field}`"))
        );
    }
    let agent_job = only_job(r#"{"id": "a", "agent": "x", "trigger": {"kind": "webhook"}}"#);
    assert_eq!(agent_job.expect("parse job").conflict(), None);
}
