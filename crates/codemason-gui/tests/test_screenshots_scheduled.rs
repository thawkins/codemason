//! Pictures of the Scheduled dialog, for a person to review. See
//! `screenshots.rs` for how they are made and where they go. Every job and
//! folder is made up.

#[path = "support/mod.rs"]
mod support;

use chrono::{TimeDelta, Utc};
use codemason_agent::storage::RunOwner;
use codemason_app_core::app::App;
use codemason_gui::dialogs::scheduled::{HISTORY, NEW_JOB, RUN_NOW, open, show};
use codemason_types::{AppJob, JobSource, RunOutcome, RunTrigger, ScheduledRun};
use egui::Vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::screenshots::{SMALLEST, Theme, picture};

/// A large window, in points.
const LARGE: Vec2 = Vec2::new(1280.0, 800.0);

const CONFIG: &str = r#"{ "scheduled": { "jobs": [
    {
        "id": "issue-triage",
        "agent": "plan",
        "prompt": "Read the new issue and suggest a label and a person: {{payload}}",
        "trigger": { "kind": "webhook" },
        "backend": "docker",
        "directory": "/home/ada/parcels",
        "webhook_secret_env": "PARCELS_WEBHOOK_SECRET_THAT_IS_NOT_SET",
        "dispatch": [{ "kind": "slack", "target": "alerts" }]
    },
    {
        "id": "weekly-report",
        "prompt": "Write the weekly report",
        "directory": "/home/ada/depot",
        "trigger": { "kind": "schedule", "schedule": "every 7d" },
        "enabled": false
    }
] } }"#;

/// Fills `app` with three jobs of the app, two of the config, and their runs.
fn fill(app: &App) {
    let mut config: codemason_config::Config = serde_json::from_str(CONFIG).expect("valid");
    if let Some(scheduled) = config.scheduled.as_mut() {
        scheduled.file = Some("/home/ada/.config/codemason/codemason.json".into());
    }
    *app.session_processor.cached_config.lock() =
        Some(codemason_agent::session::processor::CachedConfig {
            config: std::sync::Arc::new(config),
            file_mtimes: Vec::new(),
            env_overrides_present: false,
            load_error: None,
        });
    let prompt = "Run all tests. When one fails, find the change that broke it, write down what \
                  you found and open an issue with the steps to repeat it.";
    for (id, schedule, prompt) in [
        (
            "nightly-tests",
            "from 2026-01-05T02:00:00Z every 1d",
            prompt,
        ),
        (
            "dependency-check",
            "every 14d",
            "Look for outdated packages",
        ),
        (
            "release-notes",
            "at 2035-01-05T02:00:00Z",
            "Write the release notes",
        ),
    ] {
        let job = AppJob::new(
            id.to_string(),
            "general".to_string(),
            prompt.to_string(),
            "/home/ada/parcels".to_string(),
            schedule,
            Utc::now(),
        );
        let stored = app.storage.insert_app_job(&job.expect("a valid schedule"));
        assert!(stored.expect("insert"));
    }
    let owner = RunOwner {
        token: "pictures",
        now_ms: Utc::now().timestamp_millis(),
        stale_before_ms: 0,
    };
    let (success, error) = (RunOutcome::Success, RunOutcome::Error);
    let refused = "the container could not be started: the image `parcels-dev` was not found on \
                   this computer";
    for (minutes, trigger, outcome, detail) in [
        (65, RunTrigger::Manual, Some(success), None),
        (190, RunTrigger::Webhook, Some(error), Some(refused)),
        (
            400,
            RunTrigger::Schedule,
            Some(RunOutcome::Skipped),
            Some("an earlier run is still going"),
        ),
        (1500, RunTrigger::Webhook, Some(RunOutcome::Cancelled), None),
        (2900, RunTrigger::Webhook, Some(success), None),
        (4400, RunTrigger::Webhook, Some(success), None),
        (5900, RunTrigger::Webhook, Some(success), None),
        (7400, RunTrigger::Webhook, Some(success), None),
        (8900, RunTrigger::Webhook, Some(success), None),
        (2, RunTrigger::Webhook, None, None),
    ] {
        let run = ScheduledRun {
            started_at: Utc::now() - TimeDelta::minutes(minutes),
            ended_at: outcome.map(|_| Utc::now()),
            outcome,
            detail: detail.map(str::to_string),
            ..ScheduledRun::start(
                format!("run-{minutes}"),
                JobSource::Config,
                "issue-triage".to_string(),
                "/home/ada/parcels".to_string(),
                trigger,
                "docker".to_string(),
            )
        };
        let stored = app.storage.start_scheduled_run(&run, owner);
        assert!(stored.expect("record a run"));
    }
}

/// Draws the dialog at both sizes in both themes, after `steps`.
fn pictures(name: &str, filled: bool, steps: impl Fn(&mut Harness<'static>)) {
    for (size, suffix) in [(LARGE, ""), (SMALLEST, "-small")] {
        for theme in Theme::ALL {
            let runtime = tokio::runtime::Runtime::new().expect("runtime");
            let _enter = runtime.enter();
            let app = support::make_app();
            if filled {
                fill(&app);
            }
            let mut opened = false;
            let draw = move |ui: &mut egui::Ui, palette: &codemason_gui::palette::Palette| {
                if !opened {
                    open(ui.ctx(), &app);
                    opened = true;
                }
                let _request = show(ui.ctx(), &app, palette);
            };
            let path = picture(
                5,
                &format!("scheduled-{name}{suffix}"),
                size,
                theme,
                draw,
                |h| {
                    h.run_steps(4);
                    steps(h);
                },
            );
            assert!(path.is_file(), "{}", path.display());
        }
    }
}

/// Clicks button `index` of those with the name `label`.
fn press(harness: &mut Harness<'static>, label: &str, index: usize) {
    harness
        .get_all_by_label(label)
        .nth(index)
        .expect("the button")
        .click_accesskit();
    harness.run_steps(4);
}

/// Scrolls until button `index` of those with the name `label` is in sight.
fn scroll_to(harness: &mut Harness<'static>, label: &str, index: usize) {
    harness
        .get_all_by_label(label)
        .nth(index)
        .expect("the button")
        .scroll_to_me();
    harness.run_steps(20);
}

#[test]
fn test_picture_scheduled_cards() {
    pictures("app-card", true, |_| {});
    pictures("app-card-once", true, |harness| {
        scroll_to(harness, RUN_NOW, 2)
    });
    pictures("config-card", true, |harness| {
        scroll_to(harness, RUN_NOW, 3)
    });
    pictures("config-card-off", true, |harness| {
        scroll_to(harness, RUN_NOW, 4)
    });
    pictures("empty", false, |_| {});
}

#[test]
fn test_picture_scheduled_history() {
    pictures("history", true, |harness| press(harness, HISTORY, 3));
    pictures("history-empty", true, |harness| press(harness, HISTORY, 0));
}

#[test]
fn test_picture_scheduled_questions() {
    pictures("run-now", true, |harness| press(harness, RUN_NOW, 3));
    pictures("new", true, |harness| press(harness, NEW_JOB, 0));
}
