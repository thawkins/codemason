//! Pictures of the dialog that asks before a project is deleted, for a person
//! to review. See `screenshots.rs` for how they are made and where they go.
//! Every name is made up.

#[path = "support/mod.rs"]
mod support;

use std::sync::Arc;

use codemason_app_core::app::{JobToDelete, ProjectContents, RowAction, SessionToDelete};
use codemason_app_core::theme_tokens::{ThemeCatalog, ThemeSelection};
use codemason_gui::dialogs::confirm::show_row_action;

use crate::screenshots::{NORMAL, SMALLEST, Theme, picture};

fn session(name: &str, below: usize) -> SessionToDelete {
    SessionToDelete {
        id: name.to_string(),
        name: name.to_string(),
        below: vec![String::new(); below],
        workspace_days: None,
    }
}

fn job(id: &str, schedule: &str, is_paused: bool) -> JobToDelete {
    JobToDelete {
        id: id.to_string(),
        schedule: schedule.to_string(),
        is_paused,
        created_at: Default::default(),
    }
}

#[test]
fn test_picture_delete_project() {
    let mut contents = ProjectContents {
        active: vec![
            session("Rate limit the parcel API", 3),
            session(
                "Write the release notes for the spring version of the depot app",
                0,
            ),
            session("untitled 5f0c91ab", 0),
        ],
        archived: vec![
            session("Move the depot tables", 1),
            session("Try the new map", 0),
        ],
        config_runs: vec![session("untitled 77d2e0c4", 0)],
        other: Vec::new(),
        jobs: vec![
            job("nightly-tests", "every 1d", false),
            job("dependency-check", "every 7d", true),
        ],
        kept: [
            "the run history in /automation runs",
            "the run history in /cron log",
            "the worktrees of its sessions",
        ]
        .into(),
        left_days: [].into(),
    };
    let on_host = Arc::new(contents.clone());
    for it in &mut contents.active[..2] {
        it.workspace_days = Some(7);
    }
    contents.left_days = [7].into();
    let on_kubernetes = Arc::new(contents);
    for (contents, size, theme, suffix) in [
        (&on_host, NORMAL, Theme::Dark, ""),
        (&on_host, NORMAL, Theme::Light, ""),
        (&on_host, SMALLEST, Theme::Dark, "-small"),
        (&on_kubernetes, NORMAL, Theme::Dark, "-kubernetes"),
        (&on_kubernetes, SMALLEST, Theme::Dark, "-kubernetes-small"),
    ] {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let _enter = runtime.enter();
        let mut app = support::make_app();
        let name = match theme {
            Theme::Light => "document-light",
            Theme::Dark => "document-dark",
        };
        app.themes = ThemeCatalog::builtin();
        app.theme = ThemeSelection::Named(name.to_string());
        app.open_row_action(RowAction::DeleteProject {
            project_id: "p".to_string(),
            name: "parcels".to_string(),
            contents: Arc::clone(contents),
            asks_sessions: false,
            round: 0,
        });
        let name = format!("delete-project{suffix}");
        let draw = move |ui: &mut egui::Ui, _: &codemason_gui::palette::Palette| {
            show_row_action(ui.ctx(), &mut app);
        };
        let path = picture(20, &name, size, theme, draw, |harness| {
            harness.run_steps(4);
        });
        assert!(path.is_file(), "{}", path.display());
    }
}
