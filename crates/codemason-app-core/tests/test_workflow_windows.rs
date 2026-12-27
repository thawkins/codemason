//! Workflows with a window of their own (`app/workflow_windows.rs`): each keeps
//! its own state, and works in the session and folder that it was torn off from,
//! whatever session is selected.
#![allow(unsafe_code)]
#![cfg(test)]
// The env lock is held across the async test bodies on purpose.
#![allow(clippy::await_holding_lock)]
// The fixture owns the lock guard, so its futures stay on the test thread.
#![allow(clippy::future_not_send)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use codemason_app_core::app::workflow_editor::{Answer, Question};
use codemason_app_core::app::{App, WorkflowId};
use codemason_app_core::workflow_editor::Selection;
use codemason_app_core::workflow_pane::{WorkflowPaneAction, WorkflowSide};
use codemason_storage::{WorkflowRunRow, WorkflowRunStatus};
use codemason_workflow::Edit;
use serde_json::Value;

#[path = "workflow_support/mod.rs"]
mod workflow_support;

use workflow_support::{Fixture, SESSION, approvals};

const CLOSED: &str = "The session of this workflow is closed, so nothing was started.";

/// Does `act` with the workflow `id` as the current one.
fn within<R>(app: &mut App, id: WorkflowId, act: impl FnOnce(&mut App) -> R) -> R {
    let entered = app.enter_workflow(id).expect("it has a window");
    let result = act(app);
    app.exit_workflow(entered);
    result
}

/// The name of the open document of the current workflow.
fn name(app: &App) -> Option<&str> {
    let document = app.workflow_editor.document.as_ref()?;
    Some(document.file().name.as_str())
}

/// The text of the open document of the current workflow.
fn text(app: &App) -> &str {
    app.workflow_editor
        .document
        .as_ref()
        .expect("a document")
        .text()
}

/// Changes the description in the current workflow.
fn describe(app: &mut App, text: &str) {
    let edit = Edit::SetDescription(text.to_string());
    assert!(app.change_workflow(|document| document.edit(&edit, None)));
}

fn asks_to_start(app: &App) -> bool {
    matches!(app.workflow_editor.question, Some(Question::Start { .. }))
}

fn named(name: &str) -> Value {
    let mut workflow = approvals(&["accept"]);
    workflow["name"] = name.into();
    workflow
}

impl Fixture {
    /// Runs housekeeping passes with the workflow `window` as the current one, or
    /// that of the main tab, until it has nothing left to do.
    async fn finish(&mut self, window: Option<WorkflowId>) {
        let entered = window.map(|id| self.app.enter_workflow(id).expect("it has a window"));
        let processor = Arc::clone(&self.app.session_processor);
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let runs = self.app.housekeeping_runs;
            while self.app.housekeeping_runs == runs {
                tokio::time::sleep(Duration::from_millis(5)).await;
                self.app.housekeeping(&processor).await;
            }
            let looking = self.app.edited_workflow_can_run();
            let looking = looking.is_err_and(|why| why.contains("Looking up"));
            let is_busy = self.app.workflow_editor_busy()
                || self.app.workflow_action_running()
                || self.app.workflow_pane.is_reading();
            if !looking && !is_busy {
                break;
            }
            assert!(Instant::now() < deadline, "the workflow never finished");
        }
        if let Some(entered) = entered {
            self.app.exit_workflow(entered);
        }
    }

    /// Opens the workflow `name` in the main tab.
    async fn open(&mut self, name: &str) {
        self.save(&named(name));
        self.app.edit_workflow(name.to_string());
        self.finish(None).await;
        assert_eq!(self.app.workflow_editor.error, None);
        assert_eq!(self::name(&self.app), Some(name));
    }

    /// Another project folder, with a workflow `flow` and one that only it has.
    fn other_folder(&self) -> PathBuf {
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
    fn select_new_session_in(&mut self, folder: &Path) -> String {
        let opened = self.app.open_new_session_in(folder.to_path_buf());
        opened.expect("a session");
        self.selected()
    }

    fn selected(&self) -> String {
        self.app.session.session_id.clone().expect("an id")
    }

    /// Presses Run and Start in the window of `id`.
    async fn run_in(&mut self, id: WorkflowId) {
        within(&mut self.app, id, App::run_edited_workflow);
        self.finish(Some(id)).await;
        within(&mut self.app, id, |app| {
            assert_eq!(app.workflow_editor.error, None);
            assert!(asks_to_start(app));
            app.answer_workflow_question(Answer::Start);
        });
        self.finish(Some(id)).await;
    }

    fn run_count(&self) -> usize {
        self.app.storage.workflow_runs(10).expect("runs").len()
    }

    fn stored_run(&self) -> WorkflowRunRow {
        let run = self.app.storage.workflow_run(&self.newest_run());
        run.expect("read").expect("a run")
    }

    /// The session that shows `run` and answers its permission prompts.
    fn viewer_of(&self, run: &WorkflowRunRow) -> Option<&str> {
        let link = self.app.workflow_runs.get(&run.run_session_id)?;
        Some(link.viewer.as_str())
    }

    /// Waits until the only step of `run` waits for its approval.
    async fn wait_for_approval(&self, run: &WorkflowRunRow) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let stored = self.app.storage.workflow_run(&run.id);
            if stored.expect("read").expect("the run").status == WorkflowRunStatus::Waiting {
                return;
            }
            assert!(Instant::now() < deadline, "the run never waited");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// Reads the run that the window of `id` shows, and approves its step there.
    async fn approve_in(&mut self, id: WorkflowId) {
        within(&mut self.app, id, |app| {
            let run = app.workflow_pane.selected_run.clone();
            app.select_workflow_run(run.expect("a run is shown"));
        });
        self.finish(Some(id)).await;
        within(&mut self.app, id, |app| {
            app.request_workflow_action(WorkflowPaneAction::Approve {
                step: "accept".to_string(),
                attempt: 1,
                note: String::new(),
            });
            assert!(app.workflow_action_running(), "it did not start");
        });
    }
}

#[tokio::test]
async fn tearing_off_leaves_an_empty_workflow() {
    let mut f = Fixture::new();
    f.open("flow").await;
    let before = text(&f.app).to_string();
    describe(&mut f.app, "mine");
    let mine = text(&f.app).to_string();
    let step = Selection::Step("accept".to_string());
    f.app.change_workflow(|document| {
        document.select(step.clone());
        Ok(())
    });
    f.app.workflow_pane.select_step(Some("accept".to_string()));
    f.app.workflow_side = WorkflowSide::Run;
    f.app.close_workflow_editor();
    let asked = f.app.workflow_question().expect("a question").number;
    let session = f.selected();
    let tab = f.app.workflow_id();

    let id = f.app.open_workflow_window();
    assert_eq!(id, tab, "the id moves along");
    assert_eq!(f.app.workflow_windows(), [id]);
    assert_ne!(f.app.workflow_id(), id);
    assert_eq!(name(&f.app), None);
    assert!(f.app.workflow_question().is_none());
    assert_eq!(f.app.workflow_pane.selected_step(), None);
    assert_eq!(f.app.workflow_side, WorkflowSide::Edit);

    within(&mut f.app, id, |app| {
        assert_eq!(app.workflow_id(), id);
        assert_eq!(app.session.session_id.as_ref(), Some(&session));
        assert_eq!(text(app), mine);
        assert_eq!(app.workflow_side, WorkflowSide::Run);
        assert_eq!(app.workflow_pane.selected_step(), Some("accept"));
        let question = app.workflow_question().expect("the question");
        assert!(matches!(question.question, Question::Unsaved(_)));
        assert_eq!(question.number, asked);
        app.answer_workflow_question(Answer::Cancel);
        let document = app.workflow_editor.document.as_mut().expect("a document");
        assert_eq!(document.selection(), &step);
        assert!(document.undo());
        assert_eq!(text(app), before);
    });
    assert_eq!(name(&f.app), None, "the main tab's is back");
    assert_ne!(f.app.workflow_id(), id);
}

#[tokio::test]
async fn two_windows_and_the_tab_keep_their_own_state() {
    let mut f = Fixture::new();
    f.open("one").await;
    let one = f.app.open_workflow_window();
    f.open("two").await;
    let two = f.app.open_workflow_window();
    f.open("three").await;
    let tab = f.app.workflow_id();
    assert!(one != two && two != tab && one != tab);
    assert_eq!(f.app.workflow_windows(), [one, two]);

    within(&mut f.app, one, |app| {
        assert_eq!(app.workflow_windows(), [one, two], "the order stays");
        assert_eq!(name(app), Some("one"));
        describe(app, "changed");
        app.workflow_side = WorkflowSide::Run;
    });
    within(&mut f.app, two, |app| {
        assert_eq!(name(app), Some("two"));
        assert!(!app.workflow_editor.has_unsaved_changes());
        assert_eq!(app.workflow_side, WorkflowSide::Edit);
        app.close_workflow_editor();
    });
    assert_eq!(name(&f.app), Some("three"));
    assert!(!f.app.workflow_editor.has_unsaved_changes());
    within(&mut f.app, one, |app| {
        assert!(text(app).contains("changed"));
        assert_eq!(app.workflow_side, WorkflowSide::Run);
    });
    within(&mut f.app, two, |app| assert_eq!(name(app), None));

    // It is the main tab's that gets a window, also while another is current.
    within(&mut f.app, one, |app| {
        assert_eq!(app.open_workflow_window(), tab);
        assert_eq!(app.workflow_windows(), [one, two, tab]);
        assert_eq!(name(app), Some("one"));
    });
    assert_eq!(name(&f.app), None);
    assert!(![one, two, tab].contains(&f.app.workflow_id()));
    within(&mut f.app, tab, |app| assert_eq!(name(app), Some("three")));
}

#[tokio::test]
async fn an_entered_workflow_cannot_be_entered_twice() {
    let mut f = Fixture::new();
    f.open("one").await;
    let one = f.app.open_workflow_window();
    f.open("two").await;
    let two = f.app.open_workflow_window();
    let tab = f.app.workflow_id();
    assert!(f.app.enter_workflow(tab).is_none(), "it has no window");

    let entered = f.app.enter_workflow(one).expect("enter");
    for id in [one, two, tab] {
        assert!(f.app.enter_workflow(id).is_none(), "{id:?}");
        assert_eq!(name(&f.app), Some("one"), "nothing is done");
    }
    f.app.exit_workflow(entered);
    assert_eq!(f.app.workflow_id(), tab);
    within(&mut f.app, two, |app| assert_eq!(name(app), Some("two")));
}

#[tokio::test]
async fn a_run_starts_in_the_session_and_folder_of_its_window() {
    let mut f = Fixture::new();
    f.app.sidebar.visible = false;
    f.open("flow").await;
    let folder = f.app.cwd_path.clone();
    let id = f.app.open_workflow_window();
    let other = f.other_folder();
    let selected = f.select_new_session_in(&other);

    within(&mut f.app, id, |app| {
        assert_eq!(app.edited_workflow_can_run(), Ok(()), "nothing is reset");
    });
    f.run_in(id).await;
    let run = f.stored_run();
    assert_eq!(Path::new(&run.working_dir), folder);
    assert_eq!(run.starter_session_id.as_deref(), Some(SESSION));
    assert_eq!(f.viewer_of(&run), Some(SESSION));
    assert_eq!(f.selected(), selected, "the selection stays");
    assert_eq!(f.app.cwd_path, other);
    assert_eq!(f.app.workflow_pane.selected_run, None, "the tab shows none");

    // The view of the run is one of that folder too, and is kept.
    within(&mut f.app, id, |app| {
        let shown = app.workflow_pane.run.as_ref().expect("the run is shown");
        assert!(shown.own_folder);
        let due = app.next_periodic_due().expect("the next read");
        assert!(due > Instant::now() + Duration::from_secs(1), "not at once");
    });
}

#[tokio::test]
async fn an_action_continues_the_run_in_the_session_of_its_window() {
    let mut f = Fixture::new();
    f.open("flow").await;
    let id = f.app.open_workflow_window();
    f.run_in(id).await;
    let run = f.stored_run();
    f.wait_for_approval(&run).await;
    // So that only the action can link it to a session.
    f.app.workflow_runs.clear();
    let other = f.other_folder();
    f.select_new_session_in(&other);

    f.approve_in(id).await;
    f.finish(Some(id)).await;
    within(&mut f.app, id, |app| {
        assert_eq!(app.workflow_pane.action_error, None);
    });
    assert_eq!(f.viewer_of(&run), Some(SESSION));
}

#[tokio::test]
async fn an_action_goes_on_when_its_session_is_closed() {
    let mut f = Fixture::new();
    f.open("flow").await;
    let id = f.app.open_workflow_window();
    f.run_in(id).await;
    let run = f.stored_run();
    f.wait_for_approval(&run).await;
    f.app.workflow_runs.clear();
    f.app.close_focused_session().expect("close");
    let selected = f.selected();

    f.approve_in(id).await;
    f.finish(Some(id)).await;
    within(&mut f.app, id, |app| {
        assert_eq!(app.workflow_pane.action_error, None);
    });
    let viewer = f.viewer_of(&run).expect("the run is followed");
    assert_ne!(viewer, selected, "it does not ask in another session");
}

#[tokio::test]
async fn a_run_does_not_start_when_its_session_is_closed() {
    let mut f = Fixture::new();
    f.open("flow").await;
    let id = f.app.open_workflow_window();
    f.app.close_focused_session().expect("close");
    assert_ne!(f.selected(), SESSION);

    // Editing and saving go on.
    within(&mut f.app, id, |app| {
        describe(app, "mine");
        app.save_workflow();
    });
    f.finish(Some(id)).await;
    within(&mut f.app, id, |app| {
        assert!(!app.workflow_editor.has_unsaved_changes());
        app.run_edited_workflow();
    });
    f.finish(Some(id)).await;
    within(&mut f.app, id, |app| {
        app.answer_workflow_question(Answer::Start);
        assert_eq!(app.workflow_editor.error.as_deref(), Some(CLOSED));
        assert!(asks_to_start(app), "the question stays");
    });
    f.finish(Some(id)).await;
    assert_eq!(f.run_count(), 0);

    // It can start once the session is open again.
    f.app.switch_to_session(SESSION).expect("open it again");
    within(&mut f.app, id, |app| {
        app.answer_workflow_question(Answer::Start);
    });
    f.finish(Some(id)).await;
    assert_eq!(f.stored_run().starter_session_id.as_deref(), Some(SESSION));
}

#[tokio::test]
async fn a_window_from_a_session_that_is_stored_later_starts_its_run_there() {
    for is_stored_first in [true, false] {
        let mut f = Fixture::new();
        f.app.session.session_id = None;
        f.open("flow").await;
        let id = f.app.open_workflow_window();
        let home = is_stored_first.then(|| {
            assert!(f.app.ensure_session());
            let home = f.selected();
            let other = f.other_folder();
            f.select_new_session_in(&other);
            home
        });
        f.run_in(id).await;
        let run = f.stored_run();
        // Else the start has stored it, and it is still selected.
        let home = home.unwrap_or_else(|| f.selected());
        assert_eq!(run.starter_session_id.as_ref(), Some(&home));
        assert_eq!(f.viewer_of(&run), Some(home.as_str()));
    }
}

/// Opened again it has another view, so by then its id has to be known.
#[tokio::test]
async fn a_session_that_was_stored_later_is_found_when_it_is_opened_again() {
    let mut f = Fixture::new();
    f.app.session.session_id = None;
    f.open("flow").await;
    let id = f.app.open_workflow_window();
    assert!(f.app.ensure_session());
    let home = f.selected();
    within(&mut f.app, id, |_| ());

    f.app.close_focused_session().expect("close");
    f.app.switch_to_session(&home).expect("open it again");
    f.run_in(id).await;
    assert_eq!(f.stored_run().starter_session_id, Some(home));
}

#[tokio::test]
async fn a_typed_command_acts_for_the_session_it_is_typed_in() {
    let mut f = Fixture::new();
    f.open("flow").await;
    let id = f.app.open_workflow_window();
    let other = f.other_folder();
    f.select_new_session_in(&other);

    let entered = f.app.enter_workflow(id).expect("enter");
    let listed = f.run("/workflow list").await;
    assert!(listed.contains("theirs"), "{listed}");
    let started = f.run("/workflow run theirs").await;
    f.app.exit_workflow(entered);
    assert!(started.contains("Started run"), "{started}");
    let run = f.stored_run();
    assert_eq!(Path::new(&run.working_dir), other);
    assert_eq!(run.starter_session_id, Some(f.selected()));
}
