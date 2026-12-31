//! The Workflow tab on the app: what brings it to the front with which side,
//! what a covered side reads, which run is active, and what its title says.
#![allow(unsafe_code)]
#![cfg(test)]
// The env lock is held across the async test bodies on purpose.
#![allow(clippy::await_holding_lock)]
// The fixture owns the lock guard, so its futures stay on the test thread.
#![allow(clippy::future_not_send)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use codemason_app_core::app::workflow_editor::Answer;
use codemason_app_core::app::{App, TranscriptRequest};
use codemason_app_core::workflow_pane::WorkflowSide;
use codemason_storage::{NewWorkflowRun, WorkflowRunStatus};

use serde_json::json;

#[path = "workflow_support/mod.rs"]
mod workflow_support;

use workflow_support::slash_support::all_messages;
use workflow_support::{Fixture, approvals};

impl Fixture {
    /// Does what a frontend does in each frame, with the tab in front or not.
    ///
    /// Returns whether the tab was asked for, and then whether it gets the
    /// keyboard.
    fn frame(&mut self, is_front: bool) -> Option<bool> {
        let request = self.app.take_workflow_tab_request();
        self.app
            .note_workflow_tab_front(is_front || request.is_some());
        request.map(|request| request.gets_keyboard)
    }

    /// Runs housekeeping passes until the editor is done.
    async fn finish_editor(&mut self) {
        let processor = Arc::clone(&self.app.session_processor);
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let runs = self.app.housekeeping_runs;
            while self.app.housekeeping_runs == runs {
                tokio::time::sleep(Duration::from_millis(5)).await;
                self.app.housekeeping(&processor).await;
            }
            if !self.app.workflow_editor_busy() {
                return;
            }
            assert!(Instant::now() < deadline, "the editor never finished");
        }
    }

    /// Stores a run of this folder. It is live until [`Self::end_run`].
    fn store_run(&self, id: &str, started: i64) {
        let run = NewWorkflowRun {
            id: id.to_string(),
            name: "flow".to_string(),
            source: approvals(&["accept"]).to_string(),
            inputs_json: "{}".to_string(),
            blueprints_json: None,
            working_dir: self.app.cwd_path.display().to_string(),
            run_session_id: format!("session-{id}"),
            starter_session_id: None,
        };
        let storage = &self.app.storage;
        storage
            .insert_workflow_run(&run, "other", i64::MAX / 2 + started)
            .expect("run");
    }

    fn end_run(&self, id: &str) {
        let storage = &self.app.storage;
        let ended = WorkflowRunStatus::Completed;
        let done = storage.end_workflow_run(id, "other", ended, None, 9);
        assert!(done.expect("finish"));
    }

    /// Reads the shown run again.
    async fn read_again(&mut self) {
        self.app.workflow_pane.read_at = None;
        self.finish_reads().await;
    }
}

/// The run that is shown, and its status.
fn shown_run(app: &App) -> Option<(&str, &str)> {
    let report = &app.workflow_pane.run.as_ref()?.report;
    Some((&report.run.id, report.status.as_str()))
}

#[tokio::test]
async fn commands_ask_for_their_side() {
    let mut f = Fixture::new();
    f.save(&approvals(&["accept"]));
    assert_eq!(f.app.workflow_side, WorkflowSide::Edit);
    assert_eq!(f.frame(false), None, "nobody has asked");

    let run = ["/workflow view", "/workflow run flow"];
    let edit = [
        "/workflow edit",
        "/workflow edit flow",
        "/workflow new fresh",
    ];
    for _ in 0..2 {
        for (commands, side) in [(&run[..], WorkflowSide::Run), (&edit, WorkflowSide::Edit)] {
            for command in commands {
                f.run(command).await;
                assert_eq!(f.frame(false), Some(true), "{command}");
                assert_eq!(f.app.workflow_side, side, "{command}");
                assert_eq!(f.frame(true), None, "{command} asks once");
            }
        }
    }
    for (action, side) in [
        ("workflow.view", WorkflowSide::Run),
        ("workflow.edit", WorkflowSide::Edit),
    ] {
        assert!(f.app.run_action(action).await);
        assert_eq!(f.frame(false), Some(true), "{action}");
        assert_eq!(f.app.workflow_side, side, "{action}");
    }

    // Of two requests in one frame the last one counts.
    f.app.open_workflow_editor();
    f.run("/workflow view").await;
    f.frame(false);
    assert_eq!(f.app.workflow_side, WorkflowSide::Run);
    f.run("/workflow view").await;
    f.app.open_workflow_editor();
    f.frame(false);
    assert_eq!(f.app.workflow_side, WorkflowSide::Edit);
}

#[tokio::test]
async fn a_run_started_in_the_editor_shows_its_side_and_leaves_the_keyboard() {
    let mut f = Fixture::new();
    f.save(&approvals(&["accept"]));
    f.app.edit_workflow("flow".to_string());
    f.finish_editor().await;
    f.finish_editor().await;
    f.app.run_edited_workflow();
    f.finish_editor().await;
    f.frame(true);
    f.app.answer_workflow_question(Answer::Start);
    f.finish_editor().await;
    assert_eq!(f.frame(true), Some(false), "it was not asked for just now");
    assert_eq!(f.app.workflow_side, WorkflowSide::Run);
}

#[tokio::test]
async fn an_error_does_not_bring_the_tab_to_the_front() {
    let mut f = Fixture::new();
    f.save(&approvals(&["accept"]));
    f.app.edit_workflow("flow".to_string());
    f.finish_editor().await;
    f.frame(true);
    // Nothing is known about the folder of a run, so Run is refused.
    std::fs::remove_file(f.temp.path().join(".codemason/workflows/flow.json")).expect("remove");
    f.app.open_workflow_editor();
    f.finish_editor().await;
    f.finish_editor().await;
    f.frame(true);
    f.app.run_edited_workflow();
    assert!(f.app.workflow_editor.error.is_some());
    assert_eq!(f.frame(false), None);
    assert_eq!(f.app.workflow_tab_notice(), Some("error"));
    f.frame(true);
    assert_eq!(f.app.workflow_tab_notice(), None, "it is on screen");
}

#[tokio::test]
async fn a_covered_side_reads_nothing() {
    let mut f = Fixture::new();
    f.app.sidebar.visible = false;
    f.save(&approvals(&["accept"]));
    f.store_run("run", 1);
    f.frame(false);
    assert!(!f.app.workflow_editor_busy() && !f.app.workflow_pane.is_reading());
    assert!(!f.app.has_pending_work());
    assert_eq!(f.app.next_periodic_due(), None);

    // The start screen offers the workflows once it can be seen.
    f.frame(true);
    assert!(f.app.workflow_editor_busy());
    f.finish_editor().await;
    assert_eq!(f.app.workflow_editor.found.len(), 1);
    assert!(!f.app.workflow_pane.is_reading(), "the other side");
    f.frame(true);
    assert!(!f.app.workflow_editor_busy(), "it is read once");

    // It can be used while it is read again.
    f.frame(false);
    f.save(&json!({ "version": 1, "name": "later", "steps": {} }));
    f.frame(true);
    assert!(f.app.workflow_editor_busy() && !f.app.workflow_editor_reading());
    f.finish_editor().await;
    assert_eq!(f.app.workflow_editor.found.len(), 2);

    f.app.workflow_side = WorkflowSide::Run;
    f.frame(true);
    assert!(f.app.workflow_pane.is_reading(), "without another pass");
    f.finish_reads().await;
    assert!(f.app.next_periodic_due().is_some());
    f.frame(false);
    assert_eq!(f.app.next_periodic_due(), None);
}

#[tokio::test]
async fn closing_the_file_leads_to_the_start_screen() {
    let mut f = Fixture::new();
    f.save(&approvals(&["accept"]));
    f.app.edit_workflow("flow".to_string());
    f.finish_editor().await;
    f.frame(true);
    f.app.close_workflow_editor();
    assert_eq!(f.frame(true), None, "the tab stays where it is");
    assert!(f.app.workflow_editor.document.is_none());
    f.finish_editor().await;
    assert_eq!(f.app.workflow_editor.found.len(), 1);
}

#[tokio::test]
async fn only_a_run_in_progress_is_active_unasked() {
    let mut f = Fixture::new();
    f.store_run("ended", 1);
    f.end_run("ended");
    f.app.workflow_side = WorkflowSide::Run;
    f.frame(true);
    assert!(!f.app.workflow_pane.has_looked());
    f.finish_reads().await;
    assert_eq!(shown_run(&f.app), None, "an ended run is not active");
    assert!(f.app.workflow_pane.has_looked());
    assert_eq!(f.app.workflow_pane.runs.len(), 1, "it can be chosen");
    f.read_again().await;
    assert!(f.app.workflow_pane.has_looked());

    // Behind a newer run that has ended.
    f.store_run("live", 2);
    f.store_run("newest", 3);
    f.end_run("newest");
    f.read_again().await;
    assert_eq!(shown_run(&f.app), Some(("live", "running")));
    f.end_run("live");
    f.read_again().await;
    assert_eq!(shown_run(&f.app), Some(("live", "completed")), "it stays");

    f.app.select_workflow_run("ended".to_string());
    f.finish_reads().await;
    assert_eq!(shown_run(&f.app), Some(("ended", "completed")));
    f.run("/workflow view").await;
    f.finish_reads().await;
    assert_eq!(shown_run(&f.app), Some(("newest", "completed")));
}

#[tokio::test]
async fn the_title_says_that_an_answer_is_needed() {
    let mut f = Fixture::new();
    assert_eq!(f.app.workflow_tab_notice(), None);
    let id = f.start_and_park(&approvals(&["accept"])).await;
    f.frame(false);
    assert_eq!(f.app.workflow_tab_notice(), Some("approval waiting"));

    // Not while it is on screen, and again for another run.
    f.app.open_workflow_pane(Some(id.clone()));
    f.frame(true);
    f.finish_reads().await;
    assert!(shown_run(&f.app).is_some());
    assert_eq!(f.app.workflow_tab_notice(), None, "it is on screen");
    f.frame(false);
    assert_eq!(f.app.workflow_tab_notice(), Some("approval waiting"));
    // An old one, so that the run below is the newest.
    f.store_run("another", 1 - i64::MAX / 2);
    f.app.open_workflow_pane(Some("another".to_string()));
    f.frame(true);
    f.finish_reads().await;
    assert_eq!(shown_run(&f.app).map(|run| run.0), Some("another"));
    assert_eq!(f.app.workflow_tab_notice(), Some("approval waiting"));
    f.frame(false);
    f.run(&format!("/workflow approve {id}")).await;
    f.pump("the run ends", |app| {
        all_messages(app).contains("**completed**")
    })
    .await;
    assert_eq!(f.app.workflow_tab_notice(), None);

    // A run that is stopped waits for nothing.
    f.run("/workflow run flow").await;
    let id = f.newest_run();
    f.pump("the run waits", |app| {
        app.workflow_tab_notice() == Some("approval waiting")
    })
    .await;
    f.run(&format!("/workflow cancel {id}")).await;
    f.pump("the run ends", |app| {
        all_messages(app).contains("**cancelled**")
    })
    .await;
    assert_eq!(f.app.workflow_tab_notice(), None);

    f.app.new_workflow("fresh".to_string());
    f.finish_editor().await;
    f.app.edit_workflow("flow".to_string());
    assert!(f.app.workflow_editor.question.is_some());
    f.frame(true);
    assert_eq!(f.app.workflow_tab_notice(), None, "it is on screen");
    f.frame(false);
    assert_eq!(f.app.workflow_tab_notice(), Some("answer needed"));
}

/// What a person leaves who opens a session that is there at once.
const JUST_ASKED: Option<TranscriptRequest> = Some(TranscriptRequest {
    gets_keyboard: true,
});

#[tokio::test]
async fn opening_a_session_asks_for_the_transcript() {
    let mut f = Fixture::new();
    let first = f.app.session.session_id.clone().expect("a session");
    assert!(f.app.take_transcript_request().is_none());

    f.app.open_new_session().expect("a new session");
    assert_eq!(f.app.take_transcript_request(), JUST_ASKED, "a new session");
    assert!(f.app.take_transcript_request().is_none(), "once");
    f.app.switch_to_session(&first).expect("an open session");
    assert_eq!(
        f.app.take_transcript_request(),
        JUST_ASKED,
        "an open session"
    );
    f.app.switch_to_session(&first).expect("the same session");
    assert_eq!(
        f.app.take_transcript_request(),
        JUST_ASKED,
        "the session that is shown"
    );
    assert!(f.app.switch_to_session("missing").is_err());
    assert!(f.app.take_transcript_request().is_none(), "a failure");

    for command in ["/session new", "/session fork"] {
        f.run(command).await;
        assert_eq!(f.app.take_transcript_request(), JUST_ASKED, "{command}");
    }
    for command in ["/session list", "/help", "/session switch missing"] {
        f.run(command).await;
        assert!(f.app.take_transcript_request().is_none(), "{command}");
    }

    // What the app opens by itself.
    f.app.persist_open_sessions();
    assert!(f.app.restore_open_sessions() > 0);
    assert!(f.app.take_transcript_request().is_none(), "at start");
}
