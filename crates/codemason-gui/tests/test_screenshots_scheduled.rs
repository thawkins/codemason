//! Pictures of the Scheduled dialog, for a person to review. See
//! `screenshots.rs` for how they are made and where they go. Every job and
//! folder is made up.

#[path = "support/mod.rs"]
mod support;

use std::path::Path;
use std::time::{Duration, Instant};

use chrono::{TimeDelta, Utc};
use codemason_agent::storage::RunOwner;
use codemason_app_core::app::App;
use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::theme_tokens::ThemeSelection;
use codemason_gui::dialogs::scheduled::{
    CREATE, HISTORY, INTERVAL_LABEL, NAME_LABEL, NEW_JOB, RUN_NOW, open, show,
};
use codemason_gui::dialogs::scheduled_workflow::{
    A_WORKFLOW, READ_AGAIN, WILL_RUN, WORKFLOW_LABEL,
};
use codemason_gui::{SharedShell, Shell};
use codemason_types::{AppJob, JobSource, RunOutcome, RunTrigger, ScheduledRun};
use egui::Vec2;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::screenshots::{SMALLEST, Theme, picture};
use crate::test_scheduled_workflow_gui::{review, store_history};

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

/// Draws the window over a project with two workflows, one of them with errors, and a
/// job that waits, with the dialog open, after `steps`, which get the folder of the
/// workflows.
fn workflow_pictures(
    name: &str,
    sizes: &[(Vec2, &str)],
    steps: impl Fn(&mut Harness<'static>, &Path),
) {
    let _config = support::scratch_global_config("{}");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _enter = runtime.enter();
    for (size, suffix) in sizes {
        for theme in Theme::ALL {
            let scratch = support::Scratch::new();
            let folder = scratch.dir().join(".codemason/workflows");
            std::fs::create_dir_all(&folder).expect("folder");
            let mut nightly = review("nightly");
            nightly["steps"]["test"]["run"] = serde_json::json!(
                "cargo nextest run --workspace --no-fail-fast --profile ci && \
                 ./scripts/collect-reports.sh --into target/reports --keep 30\u{202e}"
            );
            let mut broken = review("weekly");
            broken["roles"]["builder"]["agent"] = serde_json::json!("reviewer-we-do-not-have");
            for workflow in [nightly, broken] {
                let file = format!("{}.json", workflow["name"].as_str().expect("a name"));
                std::fs::write(folder.join(file), workflow.to_string()).expect("write");
            }
            let mut app = support::make_app();
            app.cwd_path = scratch.dir().to_path_buf();
            app.cwd = "~/parcels".to_string();
            let style = match theme {
                Theme::Light => "document-light",
                Theme::Dark => "document-dark",
            };
            app.theme = ThemeSelection::Named(style.to_string());
            store_history(&app);
            let (_agent, events) = tokio::sync::mpsc::unbounded_channel();
            let (_logs_tx, logs) = tui_log_channel(64);
            let shell = Shell::new(app)
                .with_layout_file(scratch.dir().join("gui-layout.json"))
                .with_sources(events, logs, runtime.handle().clone());
            let shell = SharedShell::new(shell);
            let mut opened = false;
            let draw = move |ui: &mut egui::Ui, _: &_| {
                if !opened {
                    open(ui.ctx(), shell.shell().borrow().app());
                    opened = true;
                }
                shell.update(ui);
            };
            let name = format!("scheduled-{name}{suffix}");
            picture(8, &name, *size, theme, draw, |h| {
                h.run_steps(4);
                steps(h, &folder);
            });
        }
    }
}

/// Opens the form for a job of the workflow that the list calls `option`.
fn choose_workflow(harness: &mut Harness<'static>, option: &str) {
    press(harness, NEW_JOB, 0);
    harness.event(egui::Event::Text("nightly-check".to_string()));
    harness.run_steps(2);
    press(harness, A_WORKFLOW, 0);
    let deadline = Instant::now() + Duration::from_secs(30);
    let field = |harness: &Harness<'static>| {
        let field = harness.query_by_role_and_label(Role::ComboBox, WORKFLOW_LABEL);
        field.map(|field| field.click_accesskit()).is_some()
    };
    while !field(harness) {
        assert!(Instant::now() < deadline, "never read");
        std::thread::sleep(Duration::from_millis(5));
        harness.step();
    }
    harness.run_steps(4);
    harness
        .get_by_role_and_label(Role::MenuItem, option)
        .click_accesskit();
    harness.run_steps(4);
}

#[test]
fn test_picture_scheduled_workflow_form() {
    let sizes = [
        (LARGE, ""),
        (SMALLEST, "-small"),
        (Vec2::new(900.0, 300.0), "-low"),
        (Vec2::new(500.0, 700.0), "-narrow"),
    ];
    workflow_pictures("workflow-form", &sizes, |harness, _| {
        choose_workflow(harness, "nightly");
        harness
            .get_by_role_and_label(Role::TextInput, NAME_LABEL)
            .scroll_to_me();
        harness.run_steps(20);
    });
    workflow_pictures("workflow-form-steps", &sizes, |harness, _| {
        choose_workflow(harness, "nightly");
        harness.get_by_label(WILL_RUN).scroll_to_me();
        harness.run_steps(20);
    });
    workflow_pictures("workflow-form-errors", &sizes[..2], |harness, _| {
        choose_workflow(harness, "weekly (has errors)");
        harness.get_by_label(READ_AGAIN).scroll_to_me();
        harness.run_steps(20);
    });
}

/// The workflow file changed after the form showed it, and `Create job` was pressed.
#[test]
fn test_picture_scheduled_workflow_changed() {
    let sizes = [
        (LARGE, ""),
        (SMALLEST, "-small"),
        (Vec2::new(900.0, 300.0), "-low"),
        (Vec2::new(500.0, 700.0), "-narrow"),
    ];
    workflow_pictures("workflow-changed", &sizes, |harness, folder| {
        choose_workflow(harness, "nightly");
        for (label, text) in [("goal *", "Update it"), (INTERVAL_LABEL, "30")] {
            harness
                .get_by_role_and_label(Role::TextInput, label)
                .focus();
            harness.run_steps(2);
            harness.event(egui::Event::Text(text.to_string()));
            harness.run_steps(2);
        }
        let mut nightly = review("nightly");
        nightly["steps"]["test"]["run"] = serde_json::json!("rm -r build");
        std::fs::write(folder.join("nightly.json"), nightly.to_string()).expect("write");
        press(harness, CREATE, 0);
        let deadline = Instant::now() + Duration::from_secs(30);
        while harness
            .query_by_label_contains("`nightly` has changed")
            .is_none()
        {
            assert!(Instant::now() < deadline, "never told");
            std::thread::sleep(Duration::from_millis(5));
            harness.step();
        }
        harness.run_steps(20);
    });
}

#[test]
fn test_picture_scheduled_workflow_history() {
    let sizes = [(LARGE, ""), (SMALLEST, "-small")];
    workflow_pictures("workflow-card", &sizes, |_, _| {});
    workflow_pictures("workflow-history", &sizes, |harness, _| {
        press(harness, HISTORY, 0);
    });
}
