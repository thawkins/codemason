//! Workflows with a window of their own (`app/workflow_windows.rs`): each keeps
//! its own state, and works in the session and folder that it was torn off from,
//! whatever session is selected.
#![allow(unsafe_code)]
#![cfg(test)]
// The env lock is held across the async test bodies on purpose.
#![allow(clippy::await_holding_lock)]
// The fixture owns the lock guard, so its futures stay on the test thread.
#![allow(clippy::future_not_send)]

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use codemason_agent::event::Event;
use codemason_app_core::app::workflow_editor::{Answer, Question};
use codemason_app_core::app::{
    App, WorkflowId, WorkflowTabRequest, remove_workflow_window_for_tests,
    workflow_work_is_done_for_tests,
};
use codemason_app_core::workflow_editor::Selection;
use codemason_app_core::workflow_pane::{WorkflowPaneAction, WorkflowSide};
use codemason_storage::{WorkflowRunRow, WorkflowRunStatus};

#[path = "workflow_support/windows.rs"]
mod windows;
#[path = "workflow_support/mod.rs"]
mod workflow_support;

use windows::{describe, name, text, within};
use workflow_support::{Fixture, SESSION, approvals};

const CLOSED: &str = "The session of this workflow is closed, so nothing was started.";

fn asks_to_start(app: &App) -> bool {
    matches!(app.workflow_editor.question, Some(Question::Start { .. }))
}

/// What was logged.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Log {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().expect("log")).into_owned()
    }
}

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("log").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Fixture {
    /// Tells the app that the whole run `run` has this `status`, in the name of a
    /// session that is not open.
    async fn report(&mut self, run: &WorkflowRunRow, status: &str) {
        self.report_step(run, None, status).await;
    }

    /// [`Self::report`] about this `step`, or without one about the whole run.
    async fn report_step(&mut self, run: &WorkflowRunRow, step: Option<&str>, status: &str) {
        let event = Event::WorkflowRunUpdated {
            session_id: "not-open".to_string(),
            run_id: run.id.clone(),
            run_session_id: run.run_session_id.clone(),
            workflow: run.name.clone(),
            step_id: step.map(str::to_string),
            step_session_id: None,
            item: None,
            status: status.to_string(),
            message: None,
        };
        self.app.handle_event(event).await;
    }

    /// A window whose workflow has a run that waits for an approval, which nothing
    /// links to a session, while a session in another folder is selected.
    async fn window_with_unlinked_run(&mut self) -> (WorkflowId, WorkflowRunRow) {
        self.app.sidebar.visible = false;
        self.open("flow").await;
        let id = self.app.open_workflow_window();
        self.run_in(id).await;
        let run = self.stored_run();
        self.wait_for_approval(&run).await;
        self.app.workflow_runs.clear();
        let other = self.other_folder();
        self.select_new_session_in(&other);
        (id, run)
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

    /// Reads the run that the window of `id` shows once more.
    async fn read_in(&mut self, id: WorkflowId) {
        within(&mut self.app, id, |app| app.workflow_pane.read_at = None);
        self.finish(Some(id)).await;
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

    f.approve_in(id).await;
    f.finish(Some(id)).await;
    within(&mut f.app, id, |app| {
        assert_eq!(app.workflow_pane.action_error, None);
    });
    // It is followed, and does not ask in another session.
    assert_eq!(f.viewer_of(&run), Some(""));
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

/// The window need not be drawn or used for that.
#[tokio::test]
async fn a_pass_notes_the_session_of_an_idle_window() {
    let mut f = Fixture::new();
    f.app.session.session_id = None;
    f.open("flow").await;
    let id = f.app.open_workflow_window();
    assert!(f.app.ensure_session());
    let home = f.selected();
    f.pass().await;

    f.app.close_focused_session().expect("close");
    f.app.switch_to_session(&home).expect("open it again");
    f.run_in(id).await;
    assert_eq!(f.stored_run().starter_session_id, Some(home));
}

#[tokio::test]
async fn a_save_in_a_window_is_adopted_while_the_main_tab_is_current() {
    let mut f = Fixture::new();
    f.open("flow").await;
    let id = f.app.open_workflow_window();
    within(&mut f.app, id, |app| {
        describe(app, "mine");
        app.save_workflow();
        assert!(app.workflow_editor_busy());
    });
    assert!(f.app.has_pending_work(), "a pass has to adopt it");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !workflow_work_is_done_for_tests(&f.app) {
        assert!(Instant::now() < deadline, "the save never ended");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    f.finish(Some(id)).await;
    within(&mut f.app, id, |app| {
        assert_eq!(app.workflow_editor.error, None);
        assert!(!app.workflow_editor.has_unsaved_changes());
    });
    assert_eq!(name(&f.app), None);
    let file = f.temp.path().join(".codemason/workflows/flow.json");
    let on_disk = std::fs::read_to_string(file).expect("the file");
    assert!(on_disk.contains("mine"), "{on_disk}");
}

#[tokio::test]
async fn a_window_wakes_the_app_only_for_work_and_a_shown_run() {
    let mut f = Fixture::new();
    f.app.sidebar.visible = false;
    f.open("flow").await;
    let id = f.app.open_workflow_window();
    // As the frontend does in each frame. Else it would bring the editor back.
    f.app.take_workflow_window_request();
    f.settle().await;
    assert_eq!(f.app.next_periodic_due(), None, "an editor reads nothing");

    // Its other side is on screen at once, without anyone saying so.
    within(&mut f.app, id, |app| app.workflow_side = WorkflowSide::Run);
    assert!(f.app.has_pending_work(), "it has to be read");
    f.settle().await;
    let (read_at, looked) = within(&mut f.app, id, |app| {
        (app.workflow_pane.read_at, app.workflow_pane.has_looked())
    });
    assert!(looked);
    let next = read_at.expect("a read") + Duration::from_secs(3);
    assert_eq!(f.app.next_periodic_due(), Some(next));

    within(&mut f.app, id, |app| app.workflow_side = WorkflowSide::Edit);
    f.settle().await;
    assert_eq!(f.app.next_periodic_due(), None, "it is covered");
}

#[tokio::test]
async fn an_event_refreshes_every_window_that_shows_the_run() {
    let mut f = Fixture::new();
    f.open("flow").await;
    let one = f.app.open_workflow_window();
    f.run_in(one).await;
    let run = f.stored_run();
    f.app.open_workflow_pane(Some(run.id.clone()));
    let two = f.app.open_workflow_window();
    for id in [one, two] {
        f.finish(Some(id)).await;
    }

    // So that the next read is due only in 3 seconds.
    let before = Instant::now();
    for id in [one, two] {
        within(&mut f.app, id, |app| {
            assert!(app.workflow_pane.run.is_some());
            app.workflow_pane.read_at = Some(before);
        });
    }
    f.report(&run, "running").await;
    f.pass().await;
    for id in [one, two] {
        let read_at = within(&mut f.app, id, |app| app.workflow_pane.read_at);
        assert!(read_at > Some(before), "{id:?} is read again");
    }
}

#[tokio::test]
async fn an_action_of_a_window_that_was_closed_still_links_its_run() {
    let mut f = Fixture::new();
    let (id, run) = f.window_with_unlinked_run().await;
    f.approve_in(id).await;
    remove_workflow_window_for_tests(&mut f.app, id);
    assert_eq!(f.app.workflow_windows(), []);
    assert!(f.app.has_pending_work(), "the action has to be adopted");
    assert_eq!(f.app.next_periodic_due(), None, "nothing is shown");

    // The run can report before that.
    f.report(&run, "running").await;
    assert_eq!(f.viewer_of(&run), Some(SESSION));
    f.app.workflow_runs.clear();

    f.settle().await;
    assert_eq!(f.viewer_of(&run), Some(SESSION));
    assert_eq!(f.app.next_periodic_due(), None);
    assert_eq!(f.app.workflow_pane.selected_run, None, "the tab shows none");
}

#[tokio::test]
async fn a_start_and_a_save_of_a_window_that_was_closed_are_finished() {
    let mut f = Fixture::new();
    f.app.sidebar.visible = false;
    f.open("flow").await;
    let id = f.app.open_workflow_window();
    within(&mut f.app, id, App::run_edited_workflow);
    f.finish(Some(id)).await;
    within(&mut f.app, id, |app| {
        app.answer_workflow_question(Answer::Start);
        // It is done after the start.
        describe(app, "mine");
        app.save_workflow();
    });
    remove_workflow_window_for_tests(&mut f.app, id);
    f.settle().await;

    let run = f.stored_run();
    assert_eq!(f.viewer_of(&run), Some(SESSION));
    let file = f.temp.path().join(".codemason/workflows/flow.json");
    let on_disk = std::fs::read_to_string(file).expect("the file");
    assert!(on_disk.contains("mine"), "{on_disk}");
    assert_eq!(f.app.next_periodic_due(), None, "nothing is shown");
    assert_eq!(f.app.take_workflow_tab_request(), None);
}

#[tokio::test]
async fn a_run_that_ended_before_its_action_is_adopted_is_not_linked() {
    for is_closed in [false, true] {
        let mut f = Fixture::new();
        let (id, run) = f.window_with_unlinked_run().await;
        f.approve_in(id).await;
        if is_closed {
            remove_workflow_window_for_tests(&mut f.app, id);
        }
        f.report(&run, "completed").await;
        f.settle().await;
        assert_eq!(f.viewer_of(&run), None, "closed: {is_closed}");
    }
}

#[tokio::test]
async fn the_title_names_the_workflow_and_its_state() {
    let mut f = Fixture::new();
    let empty = f.app.open_workflow_window();
    assert_eq!(f.app.workflow_window_title(empty), "codemason - Workflow");

    f.open("flow").await;
    let id = f.app.open_workflow_window();
    f.run_in(id).await;
    let run = f.newest_run();
    f.open("mine").await;
    let id = f.app.open_workflow_window();
    let title = |f: &Fixture| f.app.workflow_window_title(id);
    assert_eq!(title(&f), "codemason - mine");
    within(&mut f.app, id, |app| describe(app, "changed"));
    assert_eq!(title(&f), "codemason - mine*");
    within(&mut f.app, id, |app| {
        app.close_workflow_editor();
        let entered = app.workflow_window_title(id);
        assert_eq!(entered, "codemason - mine* (answer needed)");
    });
    assert_eq!(title(&f), "codemason - mine* (answer needed)");
    within(&mut f.app, id, |app| {
        app.answer_workflow_question(Answer::Cancel);
        app.open_workflow_pane(Some(run));
    });
    f.finish(Some(id)).await;
    // The app is told that the run waits for nobody, whatever was read of it.
    let run = f.stored_run();
    f.report_step(&run, Some("accept"), "completed").await;
    let title = f.app.workflow_window_title(id);
    assert_eq!(title, "codemason - flow", "the side that is shown");
}

/// A window can be covered or minimized, and the tab says nothing about its run.
#[tokio::test]
async fn a_run_that_waits_in_a_window_is_told_in_its_title() {
    let mut f = Fixture::new();
    f.open("flow").await;
    let id = f.app.open_workflow_window();
    f.run_in(id).await;
    let run = f.stored_run();
    f.wait_for_approval(&run).await;
    // What the app was told last is that it does not wait, whatever was read of it.
    f.report_step(&run, Some("accept"), "completed").await;
    assert_eq!(f.app.workflow_window_title(id), "codemason - flow");
    while f.app.take_workflow_window_request().is_some() {}

    f.report_step(&run, Some("accept"), "waiting").await;
    let waits = "codemason - flow (answer needed)";
    assert_eq!(f.app.workflow_window_title(id), waits);
    let by_itself = WorkflowTabRequest {
        gets_keyboard: false,
    };
    let request = f.app.take_workflow_window_request();
    assert_eq!(request, Some((id, by_itself)));
    assert_eq!(f.app.take_workflow_tab_request(), None);
    // Told again, or of another step: the window has called already.
    for step in ["accept", "ship"] {
        f.report_step(&run, Some(step), "waiting").await;
        assert_eq!(f.app.take_workflow_window_request(), None, "{step}");
    }
    f.report_step(&run, Some("ship"), "completed").await;

    // Something is asked there as well: it is said once.
    within(&mut f.app, id, |app| {
        describe(app, "changed");
        app.close_workflow_editor();
        app.workflow_side = WorkflowSide::Run;
    });
    assert_eq!(f.app.workflow_window_title(id), waits);
    within(&mut f.app, id, |app| {
        app.answer_workflow_question(Answer::Cancel);
        app.workflow_side = WorkflowSide::Edit;
    });
    assert_eq!(f.app.workflow_window_title(id), "codemason - flow*");
    while f.app.take_workflow_window_request().is_some() {}
    within(&mut f.app, id, |app| app.workflow_side = WorkflowSide::Run);

    f.report_step(&run, Some("accept"), "completed").await;
    assert_eq!(f.app.workflow_window_title(id), "codemason - flow");
}

/// No event tells of a run that waited before the app was started, nor of a decision
/// that is made in another process.
#[tokio::test]
async fn the_title_follows_what_was_read_of_a_run() {
    let mut f = Fixture::new();
    f.open("flow").await;
    let id = f.app.open_workflow_window();
    f.run_in(id).await;
    let run = f.stored_run();
    f.wait_for_approval(&run).await;
    // The fixture hands no published event to the app.
    f.read_in(id).await;
    let waits = "codemason - flow (answer needed)";
    assert_eq!(f.app.workflow_window_title(id), waits);

    f.report_step(&run, Some("accept"), "waiting").await;
    f.approve_in(id).await;
    let is_waiting = |f: &Fixture| f.stored_run().status == WorkflowRunStatus::Waiting;
    let deadline = Instant::now() + Duration::from_secs(30);
    while is_waiting(&f) {
        assert!(Instant::now() < deadline, "the run goes on");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    f.read_in(id).await;
    assert_eq!(f.app.workflow_window_title(id), "codemason - flow");
}

/// It does not show that run, so the tab says that it waits.
#[tokio::test]
async fn a_window_on_its_edit_side_does_not_call_for_its_run() {
    let mut f = Fixture::new();
    f.open("flow").await;
    let id = f.app.open_workflow_window();
    f.run_in(id).await;
    let run = f.stored_run();
    f.wait_for_approval(&run).await;
    while f.app.take_workflow_window_request().is_some() {}
    within(&mut f.app, id, |app| app.workflow_side = WorkflowSide::Edit);
    f.finish(Some(id)).await;
    f.report_step(&run, Some("accept"), "waiting").await;
    assert_eq!(f.app.workflow_window_title(id), "codemason - flow");
    assert_eq!(f.app.take_workflow_window_request(), None);
    assert_eq!(f.app.workflow_tab_notice(), Some("approval waiting"));
}

#[tokio::test]
async fn the_title_of_a_run_that_is_not_read_yet_comes_from_the_list() {
    let mut f = Fixture::new();
    let run = f.start_and_park(&approvals(&["accept"])).await;
    let id = f.app.open_workflow_window();
    f.finish(Some(id)).await;
    let mut title_of = |run: &str| {
        within(&mut f.app, id, |app| {
            app.workflow_side = WorkflowSide::Run;
            app.select_workflow_run(run.to_string());
            assert!(app.workflow_pane.run.is_none(), "it is not read yet");
        });
        f.app.workflow_window_title(id)
    };
    assert_eq!(title_of(&run), "codemason - flow");
    assert_eq!(title_of("not-listed"), "codemason - Workflow");
}

/// What was typed since the save would be asked about, if anybody could see it.
#[tokio::test]
async fn closing_a_closed_window_after_its_save_does_not_stop_a_quit() {
    let mut f = Fixture::new();
    f.open("flow").await;
    let id = f.app.open_workflow_window();
    within(&mut f.app, id, |app| {
        describe(app, "mine");
        app.save_workflow();
        describe(app, "more");
        app.close_workflow_editor();
    });
    remove_workflow_window_for_tests(&mut f.app, id);
    f.app.request_quit();
    f.settle().await;
    assert!(f.app.quit_confirm_open, "it still asks");
}

/// Nobody can see the question, so it would only make the quit vanish.
#[tokio::test]
async fn a_question_of_a_closed_window_is_logged_and_does_not_stop_a_quit() {
    let mut f = Fixture::new();
    f.open("flow").await;
    let id = f.app.open_workflow_window();
    let file = f.temp.path().join(".codemason/workflows/flow.json");
    std::fs::write(&file, "their secret").expect("write");
    within(&mut f.app, id, |app| {
        describe(app, "mine");
        app.save_workflow();
        app.close_workflow_editor();
    });
    remove_workflow_window_for_tests(&mut f.app, id);
    f.app.request_quit();
    assert!(f.app.quit_confirm_open);

    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .finish();
    let guard = tracing::subscriber::set_default(subscriber);
    f.settle().await;
    drop(guard);
    assert!(f.app.quit_confirm_open, "it still asks");
    let log = log.text();
    assert!(log.contains("the file has changed on disk"), "{log}");
    assert!(log.contains("flow.json"), "{log}");
    assert!(!log.contains("secret"), "{log}");
}

#[tokio::test]
async fn an_approval_shown_in_a_window_is_not_announced_in_the_tab() {
    let mut f = Fixture::new();
    let run = f.start_and_park(&approvals(&["accept"])).await;
    f.app.open_workflow_pane(Some(run));
    let id = f.app.open_workflow_window();
    f.finish(Some(id)).await;
    assert_eq!(f.app.workflow_tab_notice(), None);

    f.app.take_workflow_window_request();
    within(&mut f.app, id, |app| app.workflow_side = WorkflowSide::Edit);
    f.finish(Some(id)).await;
    assert_eq!(f.app.workflow_tab_notice(), Some("approval waiting"));
}

#[tokio::test]
async fn a_started_run_opens_in_the_window_of_its_editor() {
    let mut f = Fixture::new();
    f.open("flow").await;
    f.app.take_workflow_tab_request();
    let id = f.app.open_workflow_window();
    f.run_in(id).await;
    let run = f.newest_run();
    within(&mut f.app, id, |app| {
        assert_eq!(app.workflow_side, WorkflowSide::Run);
        assert_eq!(app.workflow_pane.selected_run, Some(run));
    });
    assert_eq!(f.app.workflow_side, WorkflowSide::Edit);
    assert_eq!(f.app.workflow_pane.selected_run, None);

    assert_eq!(f.app.take_workflow_tab_request(), None);
    let by_itself = WorkflowTabRequest {
        gets_keyboard: false,
    };
    let request = f.app.take_workflow_window_request();
    assert_eq!(request, Some((id, by_itself)));
    assert_eq!(f.app.take_workflow_window_request(), None, "once");

    // One that a person makes, and one of the main tab.
    let asked = WorkflowTabRequest {
        gets_keyboard: true,
    };
    within(&mut f.app, id, App::open_workflow_editor);
    f.app.open_workflow_editor();
    let request = f.app.take_workflow_window_request();
    assert_eq!(request, Some((id, asked)));
    assert_eq!(f.app.take_workflow_window_request(), None);
    assert_eq!(f.app.take_workflow_tab_request(), Some(asked));
    within(&mut f.app, id, |app| {
        assert_eq!(app.workflow_side, WorkflowSide::Edit);
    });
}

#[tokio::test]
async fn a_hidden_main_tab_reads_nothing() {
    let mut f = Fixture::new();
    f.open("flow").await;
    let id = f.app.open_workflow_window();
    f.run_in(id).await;
    let run = f.stored_run();
    f.app.workflow_side = WorkflowSide::Run;
    f.app.note_workflow_tab_front(false);
    f.report(&run, "running").await;
    f.pass().await;
    f.pass().await;
    assert!(f.app.workflow_pane.read_at.is_none());
    assert!(!f.app.workflow_pane.is_reading());
}
