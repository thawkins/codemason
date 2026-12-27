//! What the test files about workflows with windows share. Include it as `windows`,
//! beside `workflow_support`.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use codemason_app_core::app::{App, WorkflowId};
use codemason_workflow::Edit;
use serde_json::Value;

use super::workflow_support::{Fixture, approvals};

/// Does `act` with the workflow `id` as the current one.
pub fn within<R>(app: &mut App, id: WorkflowId, act: impl FnOnce(&mut App) -> R) -> R {
    let entered = app.enter_workflow(id).expect("it has a window");
    let result = act(app);
    app.exit_workflow(entered);
    result
}

/// The name of the open document of the current workflow.
pub fn name(app: &App) -> Option<&str> {
    let document = app.workflow_editor.document.as_ref()?;
    Some(document.file().name.as_str())
}

/// The text of the open document of the current workflow.
pub fn text(app: &App) -> &str {
    app.workflow_editor
        .document
        .as_ref()
        .expect("a document")
        .text()
}

/// Changes the description in the current workflow.
pub fn describe(app: &mut App, text: &str) {
    let edit = Edit::SetDescription(text.to_string());
    assert!(app.change_workflow(|document| document.edit(&edit, None)));
}

/// A workflow of this name with one approval.
pub fn named(name: &str) -> Value {
    let mut workflow = approvals(&["accept"]);
    workflow["name"] = name.into();
    workflow
}

impl Fixture {
    /// Runs housekeeping passes, with the workflow of the main tab as the current
    /// one, until that of `window`, or of the main tab, has nothing left to do.
    pub async fn finish(&mut self, window: Option<WorkflowId>) {
        let is_finished = |app: &mut App| {
            let looking = app.edited_workflow_can_run();
            let looking = looking.is_err_and(|why| why.contains("Looking up"));
            let is_busy = app.workflow_editor_busy()
                || app.workflow_action_running()
                || app.workflow_pane.is_reading();
            !looking && !is_busy
        };
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            self.pass().await;
            let is_done = match window {
                Some(id) => within(&mut self.app, id, is_finished),
                None => is_finished(&mut self.app),
            };
            if is_done {
                return;
            }
            assert!(Instant::now() < deadline, "the workflow never finished");
        }
    }

    /// Runs housekeeping passes until nothing is left to do for any workflow.
    pub async fn settle(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            self.pass().await;
            if !self.app.has_pending_work() {
                return;
            }
            assert!(Instant::now() < deadline, "the app never got idle");
        }
    }

    /// Runs one housekeeping pass.
    pub async fn pass(&mut self) {
        let processor = Arc::clone(&self.app.session_processor);
        let runs = self.app.housekeeping_runs;
        while self.app.housekeeping_runs == runs {
            tokio::time::sleep(Duration::from_millis(5)).await;
            self.app.housekeeping(&processor).await;
        }
    }

    /// Opens the workflow `name` in the main tab.
    pub async fn open(&mut self, name: &str) {
        self.save(&named(name));
        self.app.edit_workflow(name.to_string());
        self.finish(None).await;
        assert_eq!(self.app.workflow_editor.error, None);
        assert_eq!(self::name(&self.app), Some(name));
    }

    /// Another project folder, with a workflow `flow` and one that only it has.
    pub fn other_folder(&self) -> PathBuf {
        let other = self.temp.path().join("other");
        let workflows = other.join(".codemason/workflows");
        std::fs::create_dir_all(&workflows).expect("workflows");
        std::fs::create_dir_all(other.join(".git")).expect(".git");
        for name in ["flow", "theirs"] {
            let file = workflows.join(format!("{name}.json"));
            std::fs::write(file, named(name).to_string()).expect("workflow");
        }
        other
    }

    /// Selects a new session in `folder`, and returns its id.
    pub fn select_new_session_in(&mut self, folder: &Path) -> String {
        let opened = self.app.open_new_session_in(folder.to_path_buf());
        opened.expect("a session");
        self.selected()
    }

    /// The id of the selected session.
    pub fn selected(&self) -> String {
        self.app.session.session_id.clone().expect("an id")
    }
}
