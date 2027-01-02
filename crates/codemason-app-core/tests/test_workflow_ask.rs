//! Where the app shows that a form of a workflow waits for a person.

#![allow(unsafe_code)]
// The lock of the environment is held across the async test bodies on purpose.
#![allow(clippy::await_holding_lock)]
// The fixture owns the lock guard, so its futures stay on the test thread.
#![allow(clippy::future_not_send)]

#[path = "workflow_support/mod.rs"]
mod workflow_support;

use std::time::Instant;

use codemason_agent::tool::command_catalog::COMMAND_CATALOG;
use codemason_agent::workflow::{Decided, PromptMode, Reply, WorkflowService};
use codemason_app_core::agent_rows::{awaits_user, tip};
use codemason_app_core::app::job_notice::JobNotice;
use codemason_app_core::app::{App, SLASH_COMMANDS};
use codemason_app_core::session_map::MapApproval;
use codemason_app_core::sessions_sidebar_state::{SidebarRow, build_rows, refresh_if_dirty};
use codemason_app_core::workflow_pane::{FormKey, RunView, WorkflowPaneAction, WorkflowSide};
use codemason_storage::{NewWorkflowRun, WorkflowStepStatus};
use codemason_types::WaitKind;
use serde_json::{Value, json};

use workflow_support::slash_support::{all_messages, app_with_session};
use workflow_support::{Fixture, SESSION, approvals, flow};

/// A workflow that only asks for a version.
fn form() -> Value {
    let step = json!({
        "type": "ask",
        "message": "Which release?",
        "fields": [{ "name": "version", "type": "text", "required": true }],
    });
    let mut workflow = flow(json!({ "details": step }), json!([]));
    workflow["version"] = json!(5);
    workflow
}

/// The row of [`SESSION`], which the sidebar has just read.
fn row(app: &mut App) -> SidebarRow {
    app.sidebar.dirty = true;
    refresh_if_dirty(app);
    let mut rows = build_rows(app).into_iter();
    let row = rows.find(|row| matches!(row, SidebarRow::Session { id, .. } if id == SESSION));
    row.expect("a row")
}

fn is_marked(app: &mut App) -> bool {
    let row = row(app);
    let says_so = tip(app, &row).is_some_and(|tip| tip.state == "waiting for you");
    let is_marked = awaits_user(app, &row);
    assert_eq!(says_so, is_marked, "the tooltip agrees");
    is_marked
}

/// What the card of [`SESSION`] on the map says its runs wait for.
fn on_map(app: &mut App) -> Vec<WaitKind> {
    app.read_session_map(Instant::now());
    let map = app.session_map.snapshot.clone().expect("a map");
    let sessions = map.projects.iter().flat_map(|project| &project.sessions);
    let of_session = sessions.filter(|session| session.id == SESSION);
    let waits = of_session.flat_map(|session| session.approvals.clone());
    waits.map(|it: MapApproval| it.kind).collect()
}

async fn answer(f: &Fixture, run: &str) {
    let folder = f.temp.path().to_path_buf();
    let processor = std::sync::Arc::clone(&f.app.session_processor);
    let typed = [("version".to_string(), "1.0".to_string())];
    let service = WorkflowService::new(processor, folder);
    let reply = Reply::Answers(typed.into());
    let answered = service.answer(run, None, None, reply, PromptMode::Never);
    let Ok(Decided::Continued(handle)) = answered.await else {
        panic!("not continued");
    };
    handle.wait().await;
}

#[tokio::test]
async fn the_row_of_a_session_is_marked_while_a_form_waits() {
    let mut f = Fixture::new();
    assert!(!is_marked(&mut f.app));
    let run = f.start_and_park(&form()).await;
    assert!(is_marked(&mut f.app));

    // The mark goes with the answer.
    answer(&f, &run).await;
    assert!(!is_marked(&mut f.app));
}

#[tokio::test]
async fn the_row_of_a_session_is_marked_while_an_approval_waits() {
    let mut f = Fixture::new();
    let run = f.start_and_park(&approvals(&["accept"])).await;
    assert!(is_marked(&mut f.app));
    f.run(&format!("/workflow approve {run}")).await;
    f.pump("the run ends", |app| {
        all_messages(app).contains("**completed**")
    })
    .await;
    assert!(!is_marked(&mut f.app));
}

/// Stores the run `run` of `starter` whose form waits, as an earlier start of the app
/// or a job has left it.
fn stored(app: &App, starter: Option<&str>) {
    let run = NewWorkflowRun {
        id: "run".to_string(),
        name: "flow".to_string(),
        source: form().to_string(),
        inputs_json: "{}".to_string(),
        blueprints_json: None,
        working_dir: app.cwd_path.display().to_string(),
        run_session_id: "run-session".to_string(),
        starter_session_id: starter.map(ToString::to_string),
    };
    let storage = &app.storage;
    storage.insert_workflow_run(&run, "other", 1).expect("run");
    let waiting = WorkflowStepStatus::Waiting;
    let step = storage.start_workflow_step("run", "other", "details", waiting, false, 1);
    assert_eq!(step.expect("step"), Some(1));
}

#[tokio::test]
async fn the_mark_is_there_after_a_restart() {
    let mut f = Fixture::with_app(|| {
        let app = app_with_session();
        stored(&app, Some(SESSION));
        app
    });
    assert!(is_marked(&mut f.app));
}

#[tokio::test]
async fn a_run_of_a_job_marks_no_row() {
    let mut f = Fixture::new();
    stored(&f.app, None);
    assert!(!is_marked(&mut f.app));
}

#[tokio::test]
async fn the_map_the_tab_and_the_transcript_ask_for_an_answer() {
    let mut f = Fixture::new();
    let run = f.start_and_park(&form()).await;
    f.app.note_workflow_tab_front(false);
    assert_eq!(f.app.workflow_tab_notice(), Some("answer needed"));
    assert_eq!(on_map(&mut f.app), [WaitKind::Answer]);
    let shown = all_messages(&f.app);
    let command = format!("/workflow answer {} details", &run[..8]);
    assert!(shown.contains(&command), "{shown}");
    assert!(!shown.contains("/workflow approve"), "{shown}");
}

#[test]
fn the_notice_of_a_job_asks_for_an_answer() {
    let notice = JobNotice {
        job: "nightly".to_string(),
        workflow: "flow".to_string(),
        run_id: "run".to_string(),
        step: "details".to_string(),
        attempt: 1,
        folder: "/work".to_string(),
        kind: WaitKind::Answer,
    };
    let line = "Job `nightly` waits for an answer: step `details` in /work";
    assert_eq!(notice.message(), line);
}

#[tokio::test]
async fn answer_shows_the_form_in_the_tab() {
    let mut f = Fixture::new();
    let mut workflow = form();
    workflow["steps"]["accept"] = json!({ "type": "approval", "message": "Fine?" });
    let run = f.start_and_park(&workflow).await;
    let reply = f
        .run(&format!("/workflow answer {} details", &run[..8]))
        .await;
    assert!(reply.contains("Workflow tab shows run"), "{reply}");
    f.finish_reads().await;
    let pane = &f.app.workflow_pane;
    assert!(pane.shown);
    assert_eq!(pane.selected_step(), Some("details"));
    assert_eq!(pane.selected_run.as_deref(), Some(&*run));

    // Without a step it is the form, though the approval comes first.
    f.app.workflow_pane.select_step(Some("accept".to_string()));
    f.run(&format!("/workflow answer {run}")).await;
    f.finish_reads().await;
    assert_eq!(f.app.workflow_pane.selected_step(), Some("details"));

    let reply = f.run(&format!("/workflow answer {run} accept")).await;
    assert!(reply.contains("no such form waits"), "{reply}");
    let reply = f.run("/workflow answer").await;
    assert!(
        reply.contains("Usage: `/workflow answer <run> [step]`"),
        "{reply}"
    );
}

#[tokio::test]
async fn decline_declines() {
    let mut f = Fixture::new();
    let run = f.start_and_park(&form()).await;
    let reply = f.run(&format!("/workflow decline {run}")).await;
    assert!(reply.contains("Declined `details`"), "{reply}");
    let steps = f.app.storage.workflow_steps(&run).expect("steps");
    assert_eq!(steps[0].exit.as_deref(), Some("declined"));
}

#[tokio::test]
async fn approve_of_a_form_names_answer() {
    let mut f = Fixture::new();
    let run = f.start_and_park(&form()).await;
    for verb in ["approve", "reject"] {
        let reply = f.run(&format!("/workflow {verb} {run}")).await;
        assert!(reply.contains("use `answer` or `decline`"), "{reply}");
    }
    let steps = f.app.storage.workflow_steps(&run).expect("steps");
    assert_eq!(steps[0].exit, None);
}

/// Shows `run` in the Workflow tab, and types `text` as the version.
async fn type_version(f: &mut Fixture, run: &str, text: &str) -> FormKey {
    f.app.open_workflow_pane(Some(run.to_string()));
    f.finish_reads().await;
    let view = f.app.workflow_pane.run.as_ref().expect("a run");
    let step = view.steps.iter().find(|step| step.id == "details");
    let step = step.expect("the form");
    assert_eq!(step.fields[0].name, "version");
    let key = FormKey {
        run: view.report.run.run_session_id.clone(),
        step: "details".to_string(),
        attempt: step.attempts.last().expect("an attempt").attempt,
    };
    let typed = [("version".to_string(), text.to_string())];
    f.app.workflow_forms.insert(key.clone(), typed.into());
    key
}

#[tokio::test]
async fn a_draft_stays_when_another_step_run_or_tab_is_shown() {
    let mut f = Fixture::new();
    let first = f.start_and_park(&form()).await;
    let key = type_version(&mut f, &first, "1.0").await;
    f.run("/workflow run flow").await;
    let second = f.newest_run();
    assert_ne!(first, second);

    f.app.open_workflow_pane(Some(second));
    f.finish_reads().await;
    f.app.note_workflow_tab_front(false);
    f.app.open_workflow_pane(Some(first));
    f.finish_reads().await;
    assert_eq!(f.app.workflow_forms[&key]["version"], "1.0");
}

#[tokio::test]
async fn a_draft_stays_when_its_window_closes() {
    let mut f = Fixture::new();
    let run = f.start_and_park(&form()).await;
    let key = type_version(&mut f, &run, "1.0").await;
    let window = f.app.open_workflow_window();
    let _ = f.app.close_workflow_window(window);
    assert_eq!(f.app.workflow_forms[&key]["version"], "1.0");
}

#[tokio::test]
async fn a_draft_goes_with_the_answer_and_with_the_run() {
    let mut f = Fixture::new();
    let run = f.start_and_park(&form()).await;
    type_version(&mut f, &run, "1.0").await;
    // As from the command line: no event tells this app.
    answer(&f, &run).await;
    f.app.workflow_pane.read_at = None;
    f.finish_reads().await;
    assert!(f.app.workflow_forms.is_empty(), "answered");

    let run = f.start_and_park(&form()).await;
    type_version(&mut f, &run, "1.0").await;
    // Another run is shown when it ends.
    f.app.open_workflow_pane(None);
    f.run(&format!("/workflow cancel {run}")).await;
    f.app.open_workflow_pane(Some(run));
    f.finish_reads().await;
    assert!(f.app.workflow_forms.is_empty(), "cancelled");
}

#[tokio::test]
async fn a_half_filled_form_keeps_its_place_in_the_tab() {
    let mut f = Fixture::new();
    let run = f.start_and_park(&form()).await;
    let key = type_version(&mut f, &run, "1.0").await;
    // It counts also where the run on screen alone would not.
    f.app.open_workflow_editor();
    f.app.take_workflow_tab_request();
    assert_eq!(f.app.workflow_side, WorkflowSide::Edit);
    assert!(!f.app.main_workflow_is_empty());
    f.app.workflow_forms.remove(&key);
    assert!(f.app.main_workflow_is_empty());
}

#[tokio::test]
async fn the_newest_attempt_is_the_one_that_is_answered() {
    let mut f = Fixture::new();
    let run = f.start_and_park(&form()).await;
    f.app.open_workflow_pane(Some(run));
    f.finish_reads().await;
    let pane = &mut f.app.workflow_pane;
    let mut report = pane.run.as_ref().expect("a run").report.clone();
    let mut again = report.steps[0].clone();
    report.steps[0].status = WorkflowStepStatus::Finished;
    report.steps[0].exit = Some("declined".to_string());
    again.attempt = 2;
    report.steps.push(again);
    let view = RunView::new(report, true);
    let action = |attempt| WorkflowPaneAction::Decline {
        step: "details".to_string(),
        attempt,
    };
    assert!(view.allows(&action(2)));
    let step = view.steps.iter().find(|step| step.id == "details");
    let newest = step.and_then(|step| step.attempts.last());
    assert_eq!(newest.expect("an attempt").attempt, 2);
}

#[tokio::test]
async fn a_form_takes_no_decision_and_an_approval_no_answer() {
    let mut f = Fixture::new();
    let mut workflow = form();
    workflow["steps"]["accept"] = json!({ "type": "approval", "message": "Fine?" });
    let run = f.start_and_park(&workflow).await;
    f.app.open_workflow_pane(Some(run));
    f.finish_reads().await;
    let view = f.app.workflow_pane.run.as_ref().expect("a run");
    for (step, is_form) in [("details", true), ("accept", false)] {
        let (step, attempt) = (step.to_string(), 1);
        let decline = WorkflowPaneAction::Decline {
            step: step.clone(),
            attempt,
        };
        let note = String::new();
        let reject = WorkflowPaneAction::Reject {
            step,
            attempt,
            note,
        };
        assert_eq!(
            (view.allows(&decline), view.allows(&reject)),
            (is_form, !is_form)
        );
    }
}

/// A person who types `/workflow ` finds the two words.
#[tokio::test]
async fn the_commands_of_a_form_are_offered() {
    let f = Fixture::new();
    let offered = f.app.get_command_suggestions("workflow");
    let entry = COMMAND_CATALOG.iter().find(|it| it.trigger == "workflow");
    let entry = entry.expect("the command");
    let listed = SLASH_COMMANDS.iter().find(|it| it.trigger == "workflow");
    let listed = listed.expect("the command").description;
    for word in ["answer", "decline"] {
        assert!(offered.iter().any(|it| it == word), "{word}: {offered:?}");
        assert!(entry.subcommands.contains(&word), "{word}");
        for text in [entry.description, listed] {
            assert!(text.contains(word), "{word}: {text}");
        }
    }
}
