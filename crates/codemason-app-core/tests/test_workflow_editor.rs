//! The workflow editor on the app: opening, saving, asking and running.
//!
//! Files are real ones of an isolated project. A result of background work
//! reaches the app only in a housekeeping pass, so what a test does before
//! [`Fixture::finish`] happens while that work runs.
#![allow(unsafe_code)]
#![cfg(test)]
// The env lock is held across the async test bodies on purpose.
#![allow(clippy::await_holding_lock)]
// The fixture owns the lock guard, so its futures stay on the test thread.
#![allow(clippy::future_not_send)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use codemason_app_core::app::slash_runs_mid_turn;
use codemason_app_core::app::workflow_editor::{Answer, Asked, Next, Question};
use codemason_app_core::diff_view::DiffLineKind;
use codemason_app_core::diff_view::file_diff;
use codemason_app_core::shortcuts::action;
use codemason_app_core::workflow_editor::{Document, Field, Named, Owner, StepKind, Unfinished};
use codemason_workflow::Edit;
use serde_json::{Value, json};

#[path = "workflow_support/mod.rs"]
mod workflow_support;

use workflow_support::slash_support::{all_messages, last_message};
use workflow_support::{Fixture, SESSION, approvals};

impl Fixture {
    fn path(&self, name: &str) -> PathBuf {
        let dir = self.temp.path().join(".codemason/workflows");
        dir.join(format!("{name}.json"))
    }

    fn on_disk(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).expect("file")
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.path(name), text).expect("write");
    }

    /// Runs housekeeping passes until the editor has nothing left to do.
    async fn finish(&mut self) {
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
            if !self.app.workflow_editor_busy() && !looking {
                return;
            }
            assert!(Instant::now() < deadline, "the editor never finished");
        }
    }

    /// Opens the workflow `flow`, which asks for one approval.
    async fn open_flow(&mut self) {
        self.save(&approvals(&["accept"]));
        self.app.edit_workflow("flow".to_string());
        self.finish().await;
        assert_eq!(self.app.workflow_editor.error, None);
        assert_eq!(self.name(), Some("flow"));
    }

    fn document(&mut self) -> &mut Document {
        let document = self.app.workflow_editor.document.as_mut();
        document.expect("a document is open")
    }

    /// The name of the open document.
    fn name(&self) -> Option<&str> {
        let document = self.app.workflow_editor.document.as_ref()?;
        Some(document.file().name.as_str())
    }

    /// Changes the description.
    fn describe(&mut self, text: &str) {
        let edit = Edit::SetDescription(text.to_string());
        self.document().edit(&edit, None).expect("edit");
    }

    fn answer(&mut self, answer: Answer) {
        self.app.answer_workflow_question(answer);
    }

    fn question(&self) -> Option<&Question> {
        self.app.workflow_editor.question.as_ref()
    }

    /// The question on screen, also while its answer is carried out.
    fn asked(&self) -> Asked<'_> {
        self.app.workflow_question().expect("a question")
    }

    /// Opens a workflow with inputs, and asks to start it with a goal.
    async fn ask_to_start_with_goal(&mut self) {
        self.save(&with_inputs());
        self.app.edit_workflow("flow".to_string());
        self.finish().await;
        self.app.run_edited_workflow();
        self.finish().await;
        let Some(Question::Start { inputs, .. }) = &mut self.app.workflow_editor.question else {
            panic!("not asked: {:?}", self.question());
        };
        inputs.insert("goal".to_string(), "ship".to_string());
    }

    /// The goal that was typed for the start.
    fn goal(&self) -> Option<&str> {
        match self.question()? {
            Question::Start { inputs, .. } => inputs.get("goal").map(String::as_str),
            Question::Unsaved(_) | Question::Changed { .. } => None,
        }
    }

    /// Whether the difference on screen leads to the present text.
    fn shows_what_would_be_written(&self) -> bool {
        let Some(Question::Changed { on_disk, diff }) = self.question() else {
            panic!("not asked: {:?}", self.question());
        };
        let document = self.app.workflow_editor.document.as_ref();
        let text = document.expect("a document").text();
        *diff == file_diff(&diff.path, on_disk.as_deref().unwrap_or_default(), text)
    }

    /// What the person is asked to leave the document for.
    fn asks_to_leave_for(&self) -> Option<&Next> {
        match self.question()? {
            Question::Unsaved(next) => Some(next),
            Question::Changed { .. } | Question::Start { .. } => None,
        }
    }

    fn error(&self) -> &str {
        self.app.workflow_editor.error.as_deref().unwrap_or("")
    }

    /// Why Run is unavailable.
    fn cannot_run(&self) -> String {
        let result = self.app.edited_workflow_can_run();
        result.expect_err("Run is unavailable")
    }

    fn run_count(&self) -> usize {
        self.app.storage.workflow_runs(10).expect("runs").len()
    }

    /// Replaces the file `flow` with a folder, so that saving it fails.
    fn block_saving(&self) {
        std::fs::remove_file(self.path("flow")).expect("remove");
        std::fs::create_dir(self.path("flow")).expect("folder");
    }
}

/// The text in `question` that the file holds.
fn changed_text(question: Option<&Question>) -> Option<&str> {
    match question {
        Some(Question::Changed { on_disk, .. }) => on_disk.as_deref(),
        other => panic!("not asked about a changed file: {other:?}"),
    }
}

fn timeout_field() -> Field {
    Field {
        owner: Owner::Step("accept".to_string()),
        name: "Timeout".to_string(),
    }
}

/// `flow` with a required input, an optional one and one with a default.
fn with_inputs() -> Value {
    let mut workflow = approvals(&["accept"]);
    workflow["inputs"] = json!({
        "goal": { "required": true },
        "note": {},
        "tone": { "default": "calm" },
    });
    workflow
}

#[tokio::test]
async fn edit_command_opens_the_file() {
    let mut f = Fixture::new();
    f.save(&approvals(&["accept"]));
    let before = f.on_disk("flow");
    f.run("/workflow edit flow").await;
    assert!(f.app.workflow_editor.raise);
    assert!(f.app.workflow_editor_busy(), "read in the background");
    assert!(f.app.has_pending_work(), "a pass adopts what was read");
    f.finish().await;
    assert_eq!(f.document().text(), before);
    assert!(!f.document().is_unsaved());
    assert_eq!(f.app.edited_workflow_can_run(), Ok(()));

    f.app.save_workflow();
    f.finish().await;
    assert_eq!(f.on_disk("flow"), before, "saved as it was");
}

#[tokio::test]
async fn edit_without_a_name_offers_the_workflows_found() {
    let mut f = Fixture::new();
    f.save(&approvals(&["accept"]));
    f.write("broken", "{ nope");
    f.run("/workflow edit").await;
    f.finish().await;
    let editor = &f.app.workflow_editor;
    assert!(editor.raise && editor.document.is_none());
    let names: Vec<_> = editor.found.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(names, ["flow"]);
    assert_eq!(editor.unreadable.len(), 1, "{:?}", editor.unreadable);

    // The palette does the same, and keeps a document that is open.
    let title = action("workflow.edit").map(|a| a.title);
    assert_eq!(title, Some("Edit Workflow"));
    f.open_flow().await;
    f.describe("mine");
    f.app.workflow_editor.raise = false;
    assert!(f.app.run_action("workflow.edit").await);
    assert!(f.app.workflow_editor.raise);
    assert!(f.question().is_none());
    assert_eq!(f.name(), Some("flow"));
}

#[tokio::test]
async fn edit_works_during_a_turn() {
    for line in ["/workflow edit", "/workflow EDIT flow", "/workflow new a"] {
        assert!(slash_runs_mid_turn(line), "{line}");
    }
    assert!(!slash_runs_mid_turn("/workflow editor"));

    let mut f = Fixture::new();
    f.save(&approvals(&["accept"]));
    f.app.session.is_processing = true;
    let command = "/workflow edit flow".to_string();
    f.app.run_or_queue_slash_command(command).await;
    assert!(f.app.session.input_queue.is_empty(), "it must not wait");
    f.finish().await;
    assert_eq!(f.name(), Some("flow"));
}

#[tokio::test]
async fn new_command_writes_nothing_until_saved() {
    let mut f = Fixture::new();
    let help = f.run("/workflow help").await;
    for command in ["`/workflow edit [name]`", "`/workflow new <name>`"] {
        assert!(help.contains(command), "{help}");
    }
    assert!(f.run("/workflow new").await.contains("Usage"));
    f.run("/workflow new fresh").await;
    f.finish().await;
    assert_eq!(f.name(), Some("fresh"));
    assert!(f.document().is_unsaved());
    assert!(!f.path("fresh").exists());

    f.app.save_workflow();
    f.finish().await;
    assert_eq!(f.error(), "");
    let text = f.document().text().to_string();
    assert_eq!(f.on_disk("fresh"), text);
    assert!(!f.document().is_unsaved());

    // The name is used now.
    f.app.new_workflow("fresh".to_string());
    f.finish().await;
    assert!(f.error().contains("already exists"), "{}", f.error());
    assert_eq!(f.name(), None);
    assert_eq!(f.on_disk("fresh"), text);
}

#[tokio::test]
async fn opening_another_asks_about_unsaved_changes() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.write("other", r#"{"version":1,"name":"other","steps":{}}"#);
    f.describe("mine");
    let mine = f.document().text().to_string();
    let before = f.on_disk("flow");
    let other = Next::Open("other".to_string());

    f.app.edit_workflow("other".to_string());
    assert_eq!(f.asks_to_leave_for(), Some(&other));
    f.answer(Answer::Overwrite);
    assert_eq!(f.asks_to_leave_for(), Some(&other), "not offered");
    f.answer(Answer::Cancel);
    f.finish().await;
    assert_eq!(f.document().text(), mine);
    assert!(f.question().is_none());

    f.app.edit_workflow("other".to_string());
    f.answer(Answer::Discard);
    f.finish().await;
    assert_eq!(f.name(), Some("other"));
    assert_eq!(f.on_disk("flow"), before);

    f.app.edit_workflow("flow".to_string());
    f.finish().await;
    f.describe("mine");
    f.app.close_workflow_editor();
    assert_eq!(f.asks_to_leave_for(), Some(&Next::Close));
    f.answer(Answer::Save);
    f.finish().await;
    assert_eq!(f.name(), None, "the file is closed");
    assert_eq!(f.on_disk("flow"), mine);
}

#[tokio::test]
async fn failed_save_does_not_go_on() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.describe("mine");
    f.block_saving();
    f.app.close_workflow_editor();
    f.answer(Answer::Save);
    f.finish().await;
    assert!(f.error().contains("not a regular file"), "{}", f.error());
    assert_eq!(f.name(), Some("flow"), "it stays open");
    assert!(f.document().is_unsaved());
    assert_eq!(f.asks_to_leave_for(), Some(&Next::Close));
    f.answer(Answer::Cancel);

    // What did not happen then does not happen after a later save either.
    std::fs::remove_dir(f.path("flow")).expect("remove");
    f.app.save_workflow();
    f.finish().await;
    f.answer(Answer::Overwrite);
    f.finish().await;
    assert!(!f.document().is_unsaved());
    assert_eq!(f.name(), Some("flow"), "it stays open");
}

#[tokio::test]
async fn typing_during_a_save_stays_unsaved() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.describe("first");
    let first = f.document().text().to_string();
    f.app.save_workflow();
    f.describe("second");
    let second = f.document().text().to_string();
    // It would close, but not over what was typed.
    f.app.close_workflow_editor();
    f.finish().await;
    assert_eq!(f.on_disk("flow"), first);
    assert_eq!(f.document().text(), second);
    assert_eq!(f.document().saved_text(), Some(first.as_str()));
    assert!(f.document().is_unsaved());
    assert_eq!(f.asks_to_leave_for(), Some(&Next::Close));
}

#[tokio::test]
async fn typing_on_in_a_field_can_be_undone_to_the_saved_text() {
    let mut f = Fixture::new();
    f.open_flow().await;
    let field = Field {
        owner: Owner::Workflow,
        name: "Description".to_string(),
    };
    let type_in = |f: &mut Fixture, text: &str| {
        let edit = Edit::SetDescription(text.to_string());
        f.document().edit(&edit, Some(&field)).expect("edit");
    };
    type_in(&mut f, "one");
    let saved = f.document().text().to_string();
    f.app.save_workflow();
    type_in(&mut f, "one two");
    f.finish().await;
    assert!(f.document().undo());
    assert_eq!(f.document().text(), saved);
}

#[tokio::test]
async fn unfinished_field_refuses_saving() {
    let mut f = Fixture::new();
    f.open_flow().await;
    let before = f.on_disk("flow");
    f.describe("mine");
    let unfinished = Unfinished {
        text: "12x".to_string(),
        why: "not a number".to_string(),
    };
    f.document()
        .set_unfinished(&timeout_field(), Some(unfinished));
    f.app.save_workflow();
    assert!(!f.app.workflow_editor_busy());
    assert_eq!(
        f.error(),
        "Step `accept`: finish `Timeout` first: not a number"
    );
    assert!(f.cannot_run().contains("Timeout"));

    // Nor does it go on to what the save was for.
    f.app.close_workflow_editor();
    f.answer(Answer::Save);
    f.finish().await;
    assert!(f.error().contains("Timeout"), "{}", f.error());
    assert!(f.document().unfinished().is_some());
    assert_eq!(f.on_disk("flow"), before);
    assert_eq!(f.asks_to_leave_for(), Some(&Next::Close));
    f.answer(Answer::Cancel);

    f.document().set_unfinished(&timeout_field(), None);
    f.app.save_workflow();
    f.finish().await;
    assert_eq!(f.error(), "");
    assert!(!f.document().is_unsaved());
    assert_eq!(f.name(), Some("flow"), "closing was given up");
}

#[tokio::test]
async fn changed_file_asks_with_its_difference() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.describe("mine");
    let mine = f.document().text().to_string();
    f.write("flow", "theirs\n");
    f.app.close_workflow_editor();
    f.answer(Answer::Save);
    f.finish().await;
    assert_eq!(changed_text(f.question()), Some("theirs\n"));
    let Some(Question::Changed { diff, .. }) = f.question() else {
        unreachable!("checked above");
    };
    let lines: Vec<_> = diff.hunks.iter().flat_map(|h| &h.lines).collect();
    assert_eq!(lines[0].kind, DiffLineKind::Removed);
    assert_eq!(lines[0].text, "theirs");
    assert_eq!(lines[1].kind, DiffLineKind::Added);
    assert_eq!(f.on_disk("flow"), "theirs\n");

    // Changed again meanwhile: the newer text is shown first.
    f.write("flow", "newer\n");
    f.answer(Answer::Overwrite);
    f.finish().await;
    assert_eq!(changed_text(f.question()), Some("newer\n"));
    assert_eq!(f.on_disk("flow"), "newer\n");

    f.answer(Answer::Overwrite);
    f.finish().await;
    assert_eq!(f.on_disk("flow"), mine);
    assert_eq!(f.name(), None, "saved, so it closes as asked");
}

#[tokio::test]
async fn deleted_file_can_be_created_again_but_not_loaded() {
    let mut f = Fixture::new();
    f.open_flow().await;
    let text = f.document().text().to_string();
    std::fs::remove_file(f.path("flow")).expect("remove");
    // Without a change of its own, too.
    f.app.save_workflow();
    f.finish().await;
    assert_eq!(changed_text(f.question()), None);

    f.answer(Answer::LoadFromDisk);
    assert_eq!(changed_text(f.question()), None, "still asked");
    assert!(f.error().contains("deleted"), "{}", f.error());

    f.answer(Answer::Overwrite);
    f.finish().await;
    assert_eq!(f.error(), "");
    assert_eq!(f.on_disk("flow"), text);
}

#[tokio::test]
async fn file_that_is_not_text_is_not_overwritten() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.describe("mine");
    std::fs::write(f.path("flow"), b"\xff").expect("write");
    f.app.save_workflow();
    f.finish().await;
    assert_eq!(changed_text(f.question()), Some("\u{fffd}"));
    f.answer(Answer::Overwrite);
    f.finish().await;
    assert!(f.error().contains("not valid UTF-8"), "{}", f.error());
    assert!(f.document().is_unsaved());
    assert_eq!(std::fs::read(f.path("flow")).expect("file"), b"\xff");
}

#[tokio::test]
async fn load_from_disk_can_be_undone() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.describe("mine");
    let mine = f.document().text().to_string();

    f.write("flow", "{ broken");
    f.app.save_workflow();
    f.finish().await;
    f.answer(Answer::LoadFromDisk);
    assert_eq!(changed_text(f.question()), Some("{ broken"), "still asked");
    assert!(f.error().contains(&flow_in_project()), "{}", f.error());
    assert_eq!(f.document().text(), mine);
    f.answer(Answer::Cancel);

    let theirs = approvals(&["accept", "release"]).to_string();
    f.write("flow", &theirs);
    f.app.close_workflow_editor();
    f.answer(Answer::Save);
    f.finish().await;
    f.answer(Answer::LoadFromDisk);
    f.finish().await;
    assert_eq!(f.document().text(), theirs, "nothing was saved: it stays");
    assert!(!f.document().is_unsaved());
    assert!(f.document().undo());
    assert_eq!(f.document().text(), mine);
    assert_eq!(f.on_disk("flow"), theirs);
}

#[tokio::test]
async fn quit_asks_first() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.describe("mine");
    let mine = f.document().text().to_string();
    f.app.workflow_editor.raise = false;
    f.app.request_quit();
    assert_eq!(f.asks_to_leave_for(), Some(&Next::Quit));
    assert!(f.app.workflow_editor.raise, "the question must be seen");
    assert!(!f.app.quit_confirm_open);
    f.answer(Answer::Cancel);
    f.finish().await;
    assert!(!f.app.quit_confirm_open);

    f.app.request_quit();
    f.answer(Answer::Save);
    assert!(!f.app.quit_confirm_open, "not before it is written");
    f.finish().await;
    assert_eq!(f.on_disk("flow"), mine);
    assert!(f.app.quit_confirm_open && f.app.is_running);
    f.app.quit_confirm_cancel();

    // Nothing to ask about.
    f.app.request_quit();
    assert!(f.question().is_none());
    assert!(f.app.quit_confirm_open);
    f.app.quit_confirm_accept();
    assert!(!f.app.is_running);
}

#[tokio::test]
async fn saving_uses_the_name_that_is_being_typed() {
    let mut f = Fixture::new();
    f.open_flow().await;
    let accept = Named::Step("accept".to_string());
    f.document().type_name(accept, "agree".to_string());
    f.app.save_workflow();
    f.finish().await;
    assert_eq!(f.error(), "");
    assert!(f.on_disk("flow").contains("agree"));
    assert!(!f.document().is_unsaved());

    let agree = Named::Step("agree".to_string());
    f.document().type_name(agree.clone(), "No good".to_string());
    f.app.save_workflow();
    f.finish().await;
    assert!(f.error().contains("finish `Id` first"), "{}", f.error());

    // One that is typed after `Discard` was chosen is asked about again.
    f.document().type_name(agree.clone(), "one".to_string());
    f.app.request_quit();
    f.answer(Answer::Discard);
    assert!(f.app.quit_confirm_open);
    f.document().type_name(agree, "two".to_string());
    f.app.quit_confirm_accept();
    assert!(f.app.is_running);
    assert_eq!(f.asks_to_leave_for(), Some(&Next::Quit));
}

/// The reason is the file, not the name, so it is gone once that is repaired.
#[tokio::test]
async fn a_rename_that_saving_refuses_is_explained_until_it_is_repaired() {
    let mut f = Fixture::new();
    f.open_flow().await;
    let twice = r#""layout":{"accept":[0,0],"accept":[9,9]},"version":1"#;
    let text = f.on_disk("flow").replace(r#""version":1"#, twice);
    assert!(text.contains("layout"), "{text}");
    f.document().replace_text(text.clone()).expect("a workflow");
    let accept = Named::Step("accept".to_string());
    f.document().type_name(accept.clone(), "agree".to_string());
    f.app.save_workflow();
    assert!(!f.app.workflow_editor_busy());
    let why = "The file lists the position of `accept` twice. `Arrange` repairs it.";
    assert_eq!(f.app.workflow_editor.refused.as_deref(), Some(why));
    assert_eq!(f.error(), "");
    assert_eq!(f.document().typed_name(), Some((&accept, "agree")));

    assert!(f.app.change_workflow(|d| d.edit(&Edit::Arrange, None)));
    assert_eq!(f.app.workflow_editor.refused, None);
    f.app.save_workflow();
    f.finish().await;
    assert_eq!((f.error(), &f.app.workflow_editor.refused), ("", &None));
    assert!(f.on_disk("flow").contains("agree"));
}

#[tokio::test]
async fn a_save_that_waits_uses_only_the_name_of_when_it_was_asked_for() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.describe("mine");
    f.app.save_workflow();
    let accept = Named::Step("accept".to_string());
    f.document().type_name(accept, "agree".to_string());
    f.app.save_workflow();
    assert_eq!(f.document().typed_name(), None, "finished when asked");
    let agree = Named::Step("agree".to_string());
    f.document().type_name(agree.clone(), "agr".to_string());
    f.finish().await;
    assert!(f.on_disk("flow").contains("\"agree\""));
    assert_eq!(f.document().typed_name(), Some((&agree, "agr")));
    assert!(f.document().is_unsaved());

    // Nor does what follows a save use it: it asks first.
    let same = agree.name().to_string();
    f.document().type_name(agree.clone(), same.clone());
    f.describe("more");
    f.app.save_workflow();
    f.app.close_workflow_editor();
    f.document().type_name(agree.clone(), "agr".to_string());
    f.finish().await;
    assert_eq!(f.document().typed_name(), Some((&agree, "agr")));
    assert!(f.asks_to_leave_for().is_some());
    f.answer(Answer::Cancel);

    // To overwrite is to ask for a save.
    f.write("flow", "{}");
    f.document().type_name(agree.clone(), same);
    f.describe("again");
    f.app.save_workflow();
    f.document().type_name(agree, "last".to_string());
    f.finish().await;
    f.answer(Answer::Overwrite);
    f.finish().await;
    assert!(f.on_disk("flow").contains("\"last\""));
}

#[tokio::test]
async fn discard_then_not_quitting_keeps_the_changes() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.describe("mine");
    let mine = f.document().text().to_string();
    f.app.request_quit();
    f.answer(Answer::Discard);
    assert!(f.app.quit_confirm_open);
    f.app.quit_confirm_cancel();
    f.finish().await;
    assert_eq!(f.document().text(), mine);
    assert!(f.document().is_unsaved());
    f.app.request_quit();
    assert_eq!(f.asks_to_leave_for(), Some(&Next::Quit), "asked again");
}

#[tokio::test]
async fn quit_waits_for_a_running_save() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.describe("mine");
    f.app.save_workflow();
    f.app.request_quit();
    assert!(!f.app.quit_confirm_open);
    assert!(f.question().is_none());
    f.finish().await;
    assert!(f.app.quit_confirm_open);

    // A save can also start while the confirmation is open.
    f.app.save_workflow();
    f.app.quit_confirm_accept();
    assert!(f.app.is_running);
    f.finish().await;
    assert!(f.app.quit_confirm_open);
    f.app.quit_confirm_cancel();

    f.describe("more");
    f.block_saving();
    f.app.save_workflow();
    f.app.request_quit();
    f.finish().await;
    assert!(!f.app.quit_confirm_open, "a failed save stops it");
    assert!(f.error().contains("not a regular file"), "{}", f.error());
    assert!(f.document().is_unsaved());
}

#[tokio::test]
async fn stale_result_does_not_change_the_present_document() {
    let mut f = Fixture::new();
    f.save(&approvals(&["accept"]));
    f.app.edit_workflow("flow".to_string());
    f.app.new_workflow("fresh".to_string());
    f.finish().await;
    f.finish().await;
    assert_eq!(f.name(), Some("fresh"));

    // Closed while a file is read.
    f.app.close_workflow_editor();
    f.answer(Answer::Discard);
    f.app.edit_workflow("flow".to_string());
    f.app.close_workflow_editor();
    f.finish().await;
    f.finish().await;
    assert_eq!(f.name(), None, "the file is closed");

    // Edited, or left with a question, while a run is prepared.
    f.open_flow().await;
    f.app.run_edited_workflow();
    f.describe("mine");
    f.finish().await;
    assert!(f.question().is_none());
    assert!(f.document().undo());
    f.app.run_edited_workflow();
    f.describe("mine");
    f.app.close_workflow_editor();
    f.finish().await;
    assert_eq!(f.asks_to_leave_for(), Some(&Next::Close));
}

#[tokio::test]
async fn save_counts_for_its_document_before_another_opens() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.describe("mine");
    let mine = f.document().text().to_string();
    f.app.save_workflow();
    f.app.new_workflow("fresh".to_string());
    assert_eq!(f.name(), Some("flow"), "it waits for the save");
    f.finish().await;
    f.finish().await;
    assert_eq!(f.on_disk("flow"), mine);
    assert_eq!(f.name(), Some("fresh"));
    assert_eq!(f.document().saved_text(), None);
}

#[tokio::test]
async fn run_asks_before_anything_starts() {
    let mut f = Fixture::new();
    f.save(&with_inputs());
    f.app.edit_workflow("flow".to_string());
    f.finish().await;
    f.describe("mine");
    f.app.run_edited_workflow();
    assert_eq!(f.error(), "Save the changes first");
    f.app.save_workflow();
    f.finish().await;

    f.app.run_edited_workflow();
    f.finish().await;
    let Some(Question::Start { loaded, inputs, .. }) = f.question() else {
        panic!("not asked: {:?} {}", f.question(), f.error());
    };
    assert_eq!(loaded.workflow.steps.len(), 1);
    let given: Vec<_> = inputs
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    assert_eq!(given, [("tone", "calm")]);
    assert_eq!(f.run_count(), 0);

    // A missing input keeps the question open, also when its field is empty.
    for goal in [None, Some("")] {
        if let Some(Question::Start { inputs, .. }) = &mut f.app.workflow_editor.question {
            inputs.extend(goal.map(|goal| ("goal".to_string(), goal.to_string())));
        }
        f.answer(Answer::Start);
        assert_eq!(f.error(), "missing required input: goal");
        assert!(matches!(f.question(), Some(Question::Start { .. })));
    }
    f.answer(Answer::Cancel);
    f.finish().await;
    assert_eq!(f.run_count(), 0);
}

#[tokio::test]
async fn run_starts_the_text_on_screen_and_shows_the_run() {
    let mut f = Fixture::new();
    f.save(&with_inputs());
    f.app.edit_workflow("flow".to_string());
    f.finish().await;
    let text = f.document().text().to_string();
    f.app.run_edited_workflow();
    f.finish().await;
    if let Some(Question::Start { inputs, .. }) = &mut f.app.workflow_editor.question {
        inputs.insert("goal".to_string(), "ship".to_string());
    }
    f.answer(Answer::Start);
    assert!(f.cannot_run().contains("being started"));
    f.finish().await;
    assert_eq!(f.error(), "");
    assert_eq!(f.run_count(), 1);
    let id = f.newest_run();
    let run = f.app.storage.workflow_run(&id).expect("read").expect("run");
    assert_eq!(run.source, text);
    assert_eq!(run.starter_session_id.as_deref(), Some(SESSION));
    let inputs: Value = serde_json::from_str(&run.inputs_json).expect("inputs");
    assert_eq!(
        inputs,
        json!({ "goal": "ship", "note": "", "tone": "calm" })
    );
    assert!(f.app.workflow_pane.shown);
    assert_eq!(f.app.workflow_pane.selected_run.as_deref(), Some(&*id));
    assert!(f.app.workflow_runs.contains_key(&run.run_session_id));
    f.pump("the run waits", |app| {
        all_messages(app).contains("**waiting**")
    })
    .await;
    assert_eq!(f.name(), Some("flow"), "the editor stays open");
}

#[tokio::test]
async fn run_that_ends_while_it_is_started_leaves_no_link() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.app.run_edited_workflow();
    f.finish().await;
    f.answer(Answer::Start);
    // The app sees the run's events before the start is adopted.
    f.pump("the run waits", |app| {
        all_messages(app).contains("**waiting**")
    })
    .await;
    let id = f.newest_run();
    f.run(&format!("/workflow cancel {id}")).await;
    f.pump("the run ends", |app| {
        all_messages(app).contains("**cancelled**")
    })
    .await;
    f.finish().await;
    assert!(f.app.workflow_runs.is_empty());
    assert!(f.app.workflow_pane.shown);
}

#[tokio::test]
async fn run_refuses_a_file_changed_after_the_question() {
    let mut f = Fixture::new();
    f.open_flow().await;
    let text = f.document().text().to_string();
    let theirs = approvals(&["accept", "release"]).to_string();

    // Before the question already.
    f.write("flow", &theirs);
    f.app.run_edited_workflow();
    f.finish().await;
    assert_eq!(changed_text(f.question()), Some(theirs.as_str()));
    f.answer(Answer::Cancel);

    f.write("flow", &text);
    f.app.run_edited_workflow();
    f.finish().await;
    f.write("flow", &theirs);
    f.answer(Answer::Start);
    f.finish().await;
    assert_eq!(changed_text(f.question()), Some(theirs.as_str()));
    assert_eq!(f.run_count(), 0);
    f.answer(Answer::Cancel);

    std::fs::remove_file(f.path("flow")).expect("remove");
    f.app.run_edited_workflow();
    f.finish().await;
    assert_eq!(changed_text(f.question()), None);
    assert_eq!(f.run_count(), 0);
}

#[tokio::test]
async fn run_is_unavailable_from_another_folder() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.app.run_edited_workflow();
    f.finish().await;

    // Another project, with a workflow of the same name.
    let other = f.temp.path().join("other");
    std::fs::create_dir_all(other.join(".codemason/workflows")).expect("folder");
    std::fs::copy(
        f.path("flow"),
        other.join(".codemason/workflows").join("flow.json"),
    )
    .expect("copy");
    f.app.session.directory.clone_from(&other);
    f.answer(Answer::Start);
    assert!(f.error().contains("Another folder"), "{}", f.error());
    assert!(matches!(f.question(), Some(Question::Start { .. })));
    f.answer(Answer::Cancel);
    assert!(f.app.has_pending_work(), "it has to be looked up again");
    f.finish().await;
    let why = f.cannot_run();
    assert!(why.contains("instead of"), "{why}");
    f.app.run_edited_workflow();
    assert_eq!(f.error(), why);
    assert_eq!(f.run_count(), 0);

    // It stays open and saves to its own file.
    f.describe("mine");
    let mine = f.document().text().to_string();
    f.app.save_workflow();
    f.finish().await;
    assert_eq!(f.on_disk("flow"), mine);
    let theirs = std::fs::read_to_string(other.join(".codemason/workflows/flow.json"));
    assert_ne!(theirs.expect("file"), mine);
    f.cannot_run();

    f.app.session.directory = f.app.cwd_path.clone();
    f.finish().await;
    assert_eq!(f.app.edited_workflow_can_run(), Ok(()));
}

/// The file is gone or different, so the text on screen is the only copy.
#[tokio::test]
async fn text_that_is_no_longer_on_disk_is_not_lost_unasked() {
    let mut f = Fixture::new();
    f.open_flow().await;
    let text = f.document().text().to_string();
    std::fs::remove_file(f.path("flow")).expect("remove");
    f.app.save_workflow();
    f.finish().await;
    assert_eq!(changed_text(f.question()), None);
    assert!(!f.document().is_unsaved());
    assert!(f.app.workflow_editor.has_unsaved_changes(), "for the mark");

    // Straight from the open question.
    f.app.close_workflow_editor();
    assert_eq!(f.asks_to_leave_for(), Some(&Next::Close));
    f.answer(Answer::Cancel);
    for next in [Next::Close, Next::Quit, Next::New("fresh".to_string())] {
        match &next {
            Next::Close => f.app.close_workflow_editor(),
            Next::Quit => f.app.request_quit(),
            Next::New(name) | Next::Open(name) => f.app.new_workflow(name.clone()),
            Next::CloseWindow => unreachable!("not in the list"),
        }
        assert_eq!(f.asks_to_leave_for(), Some(&next));
        assert!(!f.app.quit_confirm_open);
        f.answer(Answer::Cancel);
    }

    // `Save` is a way out, and then nothing is left to ask.
    f.app.close_workflow_editor();
    f.answer(Answer::Save);
    f.finish().await;
    f.answer(Answer::Overwrite);
    f.finish().await;
    assert_eq!(f.on_disk("flow"), text);
    assert_eq!(f.name(), None);
}

#[tokio::test]
async fn failed_overwrite_still_asks_before_closing() {
    let mut f = Fixture::new();
    f.open_flow().await;
    std::fs::write(f.path("flow"), b"\xff").expect("write");
    f.app.save_workflow();
    f.finish().await;
    f.answer(Answer::Overwrite);
    f.finish().await;
    assert!(f.error().contains("not valid UTF-8"), "{}", f.error());
    f.app.close_workflow_editor();
    assert_eq!(f.asks_to_leave_for(), Some(&Next::Close));
}

#[tokio::test]
async fn failed_save_without_edits_asks_before_closing() {
    let mut f = Fixture::new();
    f.open_flow().await;
    let text = f.document().text().to_string();
    f.block_saving();
    f.app.save_workflow();
    f.finish().await;
    assert!(f.error().contains("not a regular file"), "{}", f.error());
    f.app.close_workflow_editor();
    assert_eq!(f.asks_to_leave_for(), Some(&Next::Close));
    f.answer(Answer::Cancel);

    // Once a save succeeds there is nothing to ask.
    std::fs::remove_dir(f.path("flow")).expect("remove");
    f.write("flow", &text);
    f.app.save_workflow();
    f.finish().await;
    assert_eq!(f.error(), "");
    f.app.close_workflow_editor();
    assert_eq!(f.name(), None);
}

/// Such a save never starts, but the field itself counts as unsaved.
#[tokio::test]
async fn save_refused_for_an_unfinished_field_asks_before_closing() {
    let mut f = Fixture::new();
    f.open_flow().await;
    let unfinished = Unfinished {
        text: "12x".to_string(),
        why: "not a number".to_string(),
    };
    f.document()
        .set_unfinished(&timeout_field(), Some(unfinished));
    f.app.save_workflow();
    assert!(f.error().contains("Timeout"), "{}", f.error());
    f.app.close_workflow_editor();
    assert_eq!(f.asks_to_leave_for(), Some(&Next::Close));
}

#[tokio::test]
async fn file_that_is_as_expected_again_is_not_asked_about() {
    let mut f = Fixture::new();
    f.open_flow().await;
    let text = f.document().text().to_string();
    let theirs = approvals(&["accept", "release"]).to_string();

    // Found changed by Run, then restored: it can run again.
    f.write("flow", &theirs);
    f.app.run_edited_workflow();
    f.finish().await;
    f.answer(Answer::Cancel);
    f.write("flow", &text);
    f.app.run_edited_workflow();
    f.finish().await;
    assert!(matches!(f.question(), Some(Question::Start { .. })));
    f.answer(Answer::Cancel);
    f.app.request_quit();
    assert!(f.app.quit_confirm_open);
    f.app.quit_confirm_cancel();

    f.write("flow", &theirs);
    f.app.save_workflow();
    f.finish().await;
    f.answer(Answer::LoadFromDisk);
    f.app.close_workflow_editor();
    assert_eq!(f.name(), None);
}

#[tokio::test]
async fn save_during_a_save_is_done_after_it() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.describe("first");
    f.app.save_workflow();
    f.describe("second");
    let second = f.document().text().to_string();
    f.app.save_workflow();
    f.app.close_workflow_editor();
    f.finish().await;
    assert_eq!(f.on_disk("flow"), second);
    assert_eq!(f.name(), None, "then it closes, with nothing to ask");

    // It says why when it cannot be done then.
    f.app.edit_workflow("flow".to_string());
    f.finish().await;
    f.app.save_workflow();
    f.app.save_workflow();
    let unfinished = Unfinished {
        text: "12x".to_string(),
        why: "not a number".to_string(),
    };
    f.document()
        .set_unfinished(&timeout_field(), Some(unfinished));
    f.finish().await;
    assert!(f.error().contains("Timeout"), "{}", f.error());
}

#[tokio::test]
async fn save_during_a_start_is_done_after_it() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.app.run_edited_workflow();
    f.finish().await;
    f.answer(Answer::Start);
    f.describe("mine");
    let mine = f.document().text().to_string();
    f.app.save_workflow();
    f.finish().await;
    assert_eq!(f.run_count(), 1);
    assert_eq!(f.on_disk("flow"), mine);
    assert!(!f.document().is_unsaved());
}

#[tokio::test]
async fn run_during_a_save_keeps_what_waits() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.describe("mine");
    f.app.save_workflow();
    f.app.request_quit();
    f.app.run_edited_workflow();
    assert!(f.error().contains("being saved"), "{}", f.error());
    f.finish().await;
    assert!(f.app.quit_confirm_open);
    assert_eq!(f.error(), "", "that is over");
}

#[tokio::test]
async fn run_survives_showing_the_editor_again() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.app.run_edited_workflow();
    f.app.open_workflow_editor();
    f.finish().await;
    assert!(matches!(f.question(), Some(Question::Start { .. })));
    f.app.open_workflow_editor();
    f.answer(Answer::Start);
    f.finish().await;
    assert_eq!(f.error(), "");
    assert_eq!(f.run_count(), 1);
}

#[tokio::test]
async fn dropped_run_says_why() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.app.run_edited_workflow();
    f.describe("mine");
    f.finish().await;
    assert_eq!(f.error(), "Save the changes first");
    f.app.save_workflow();
    f.finish().await;

    f.app.run_edited_workflow();
    f.app.save_workflow();
    f.finish().await;
    assert!(f.question().is_none());
    assert!(f.error().contains("Press Run again"), "{}", f.error());

    f.app.run_edited_workflow();
    let other = f.temp.path().join("other");
    std::fs::create_dir_all(&other).expect("folder");
    f.app.session.directory = other;
    f.finish().await;
    assert!(f.question().is_none());
    assert!(f.error().contains("Another folder"), "{}", f.error());
}

#[tokio::test]
async fn run_without_a_session_makes_one() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.app.session.session_id = None;
    f.app.run_edited_workflow();
    f.finish().await;
    f.answer(Answer::Start);
    f.finish().await;
    let id = f.newest_run();
    let run = f.app.storage.workflow_run(&id).expect("read").expect("run");
    let session = f.app.session.session_id.clone();
    assert!(session.is_some());
    assert_eq!(run.starter_session_id, session);
    let link = f.app.workflow_runs.get(&run.run_session_id);
    assert_eq!(link.map(|link| link.viewer.clone()), session);
}

#[tokio::test]
async fn run_is_refused_when_no_session_can_be_made() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.app.session.session_id = None;
    f.app.run_edited_workflow();
    f.finish().await;
    let refuse = "CREATE TRIGGER no_sessions BEFORE INSERT ON sessions \
                  BEGIN SELECT RAISE(ABORT, 'full'); END;";
    let storage = Arc::clone(f.app.session_processor.session_manager.storage());
    let connection = storage.conn_lock_for_test().expect("connection");
    connection.execute_batch(refuse).expect("trigger");
    drop(connection);
    f.answer(Answer::Start);
    assert!(f.error().contains("No session"), "{}", f.error());
    assert!(!f.app.workflow_editor_busy());
    assert_eq!(f.run_count(), 0);
}

#[tokio::test]
async fn failed_start_drops_what_waits() {
    let mut f = Fixture::new();
    f.open_flow().await;
    let text = f.document().text().to_string();
    for refused in [true, false] {
        f.app.run_edited_workflow();
        f.finish().await;
        f.answer(Answer::Start);
        // The start reads the file only once this test waits.
        if refused {
            f.block_saving();
        } else {
            f.write("flow", "theirs");
        }
        f.app.request_quit();
        f.finish().await;
        assert!(!f.app.quit_confirm_open);
        assert_eq!(f.run_count(), 0);
        if refused {
            assert!(f.error().contains("not a regular file"), "{}", f.error());
            std::fs::remove_dir(f.path("flow")).expect("remove");
            f.write("flow", &text);
        } else {
            assert_eq!(changed_text(f.question()), Some("theirs"));
        }
    }
    f.answer(Answer::Overwrite);
    f.finish().await;
    assert_eq!(f.on_disk("flow"), text);
    assert!(!f.app.quit_confirm_open, "quitting was given up");
}

#[tokio::test]
async fn quit_confirmation_asks_again_about_newer_changes() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.app.request_quit();
    f.describe("mine");
    f.app.quit_confirm_accept();
    assert!(f.app.is_running);
    assert!(!f.app.quit_confirm_open);
    assert_eq!(f.asks_to_leave_for(), Some(&Next::Quit));

    // `Discard` counts for what was there then, unfinished fields included.
    f.answer(Answer::Discard);
    let unfinished = Unfinished {
        text: "12x".to_string(),
        why: "not a number".to_string(),
    };
    f.document()
        .set_unfinished(&timeout_field(), Some(unfinished));
    f.app.quit_confirm_accept();
    assert!(f.app.is_running);
    assert_eq!(f.asks_to_leave_for(), Some(&Next::Quit));

    f.answer(Answer::Discard);
    f.app.quit_confirm_accept();
    assert!(!f.app.is_running);
}

#[tokio::test]
async fn no_editor_question_opens_under_the_quit_question() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.app.run_edited_workflow();
    f.app.request_quit();
    f.finish().await;
    assert!(f.app.quit_confirm_open);
    assert!(f.question().is_none());
    assert!(f.error().contains("quit"), "{}", f.error());
    f.app.quit_confirm_cancel();

    f.app.run_edited_workflow();
    f.finish().await;
    assert!(matches!(f.question(), Some(Question::Start { .. })));
    f.app.request_quit();
    assert!(f.app.quit_confirm_open);
    assert!(f.question().is_none());

    // A question that comes up all the same stops the quit.
    f.write("flow", "theirs");
    f.app.save_workflow();
    f.finish().await;
    assert_eq!(changed_text(f.question()), Some("theirs"));
    assert!(!f.app.quit_confirm_open);

    // A workflow that was being opened: the start screen is there instead.
    f.app.close_workflow_editor();
    f.answer(Answer::Discard);
    f.write("flow", &approvals(&["accept"]).to_string());
    f.app.edit_workflow("flow".to_string());
    f.app.request_quit();
    f.finish().await;
    assert_eq!(f.name(), None);
    assert_eq!(f.app.workflow_editor.found.len(), 1);
}

#[tokio::test]
async fn session_switch_and_close_keep_the_document() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.describe("mine");
    let mine = f.document().text().to_string();
    let folder = f.app.cwd_path.clone();
    let sessions = Arc::clone(&f.app.session_processor.session_manager);
    let other = sessions.create_session(folder).expect("session");
    f.app.switch_to_session(&other.id).expect("switch");
    f.finish().await;
    assert_eq!(f.document().text(), mine);

    f.run("/session close").await;
    f.finish().await;
    assert_ne!(f.app.session.session_id.as_deref(), Some(&*other.id));
    assert_eq!(f.document().text(), mine);
    assert!(f.document().is_unsaved());
}

/// The end of the path of `flow`, with the separators of this system.
fn flow_in_project() -> String {
    let path: PathBuf = [".codemason", "workflows", "flow.json"].iter().collect();
    path.display().to_string()
}

#[tokio::test]
async fn broken_file_shows_its_error() {
    let mut f = Fixture::new();
    f.write("flow", "PASSWORD=hunter2");
    f.run("/workflow edit flow").await;
    f.finish().await;
    assert_eq!(f.name(), None);
    assert!(f.app.workflow_editor.raise, "the error must be seen");
    assert!(f.error().contains(&flow_in_project()), "{}", f.error());
    assert!(f.error().contains("invalid workflow file"), "{}", f.error());
    assert!(!f.error().contains("hunter2"), "{}", f.error());
    assert!(!last_message(&f.app).contains("hunter2"));

    f.app.edit_workflow("nope".to_string());
    f.finish().await;
    assert!(f.error().contains("no workflow named `nope`"));
}

/// Opening, saving and starting are for people: no tool the model can call is
/// about workflows.
#[test]
fn no_agent_tool_names_the_editor() {
    let tools = codemason_agent::tool::create_default_registry();
    let definitions = tools.definitions();
    assert!(
        definitions
            .iter()
            .any(|tool| tool.name.eq_ignore_ascii_case("bash"))
    );
    for tool in definitions.iter() {
        let text = format!("{} {}", tool.name, tool.description).to_lowercase();
        assert!(!text.contains("workflow editor"), "{}", tool.name);
        assert!(!tool.name.to_lowercase().contains("workflow"));
    }
}

#[tokio::test]
async fn refused_change_is_explained_until_the_next_one() {
    let mut f = Fixture::new();
    f.open_flow().await;
    let gone = Edit::DeleteStep {
        id: "gone".to_string(),
    };
    assert!(!f.app.change_workflow(|d| d.edit(&gone, None)));
    let why = f.app.workflow_editor.refused.clone().expect("a reason");
    assert!(why.contains("`gone`"), "{why}");
    assert_eq!(f.error(), "", "no request has failed");

    assert!(f.app.change_workflow(|d| d.add_step(StepKind::Command)));
    assert_eq!(f.app.workflow_editor.refused, None);
    assert!(f.document().can_undo() && !f.document().can_redo());
    f.document().undo();
    assert!(!f.document().can_undo() && f.document().can_redo());
}

#[tokio::test]
async fn a_question_stays_open_when_what_was_chosen_fails() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.describe("mine");
    let mine = f.document().text().to_string();
    f.block_saving();
    f.app.close_workflow_editor();
    let first = f.asked().number;
    f.answer(Answer::Save);
    assert!(f.asked().is_busy, "it stays while the save runs");
    f.answer(Answer::Discard);
    assert!(f.app.workflow_editor_busy(), "one answer at a time");
    // The window is closed meanwhile.
    f.app.request_quit();
    f.finish().await;
    assert_eq!(f.asks_to_leave_for(), Some(&Next::Quit), "the latest");
    assert!(f.error().contains("not a regular file"), "{}", f.error());
    assert!(!f.asked().is_busy);
    assert_ne!(f.asked().number, first, "it is asked again");

    // A changed file is another question, and what is to follow waits for it.
    std::fs::remove_dir(f.path("flow")).expect("remove");
    std::fs::write(f.path("flow"), "theirs").expect("write");
    f.answer(Answer::Save);
    f.finish().await;
    assert_eq!(changed_text(f.question()), Some("theirs"));
    assert_eq!(f.error(), "", "that is over");
    f.block_saving();
    f.answer(Answer::Overwrite);
    f.finish().await;
    assert_eq!(changed_text(f.question()), Some("theirs"));
    assert!(f.error().contains("not a regular file"), "{}", f.error());
    std::fs::remove_dir(f.path("flow")).expect("remove");
    f.write("flow", "theirs");
    f.answer(Answer::Overwrite);
    f.finish().await;
    assert_eq!(f.on_disk("flow"), mine);
    assert!(f.question().is_none() && f.app.workflow_question().is_none());
    assert!(f.app.quit_confirm_open);
}

/// A frontend tells by the number whether it has drawn a question or a document.
#[tokio::test]
async fn numbers_do_not_come_again_after_closing_and_opening() {
    let mut f = Fixture::new();
    let (mut asked, mut opened) = (Vec::new(), Vec::new());
    for _ in 0..3 {
        // The second time over the document of before.
        for _ in 0..2 {
            f.open_flow().await;
            opened.push(f.app.workflow_editor.document_number());
        }
        f.describe("mine");
        f.app.close_workflow_editor();
        asked.push(f.asked().number);
        f.answer(Answer::Discard);
        assert!(f.app.workflow_editor.document.is_none());
    }
    assert_eq!(asked, [1, 2, 3]);
    assert_eq!(opened, [1, 2, 3, 4, 5, 6]);
}

#[tokio::test]
async fn a_start_that_fails_keeps_what_was_typed_for_it() {
    let mut f = Fixture::new();
    f.save(&with_inputs());
    f.app.edit_workflow("flow".to_string());
    f.finish().await;
    f.app.run_edited_workflow();
    f.finish().await;
    if let Some(Question::Start { inputs, .. }) = &mut f.app.workflow_editor.question {
        inputs.insert("goal".to_string(), "ship".to_string());
    }
    f.answer(Answer::Start);
    assert!(f.asked().is_busy);
    f.block_saving();
    f.finish().await;
    assert!(f.error().contains("not a regular file"), "{}", f.error());
    let Some(Question::Start { inputs, .. }) = f.question() else {
        panic!("not asked: {:?}", f.question());
    };
    assert_eq!(inputs.get("goal").map(String::as_str), Some("ship"));
    assert_eq!(f.run_count(), 0);
}

/// Every reason why it does not start is said where it was asked.
#[tokio::test]
async fn a_start_that_is_refused_stays_open_with_its_inputs() {
    for is_edited in [true, false] {
        let mut f = Fixture::new();
        f.ask_to_start_with_goal().await;
        let folder = f.app.session.directory.clone();
        if is_edited {
            f.describe("mine");
        } else {
            f.app.session.directory = f.temp.path().join("other");
        }
        f.answer(Answer::Start);
        let why = if is_edited {
            "The workflow has changed"
        } else {
            "Another folder"
        };
        assert!(f.error().contains(why), "{}", f.error());
        assert_eq!(f.goal(), Some("ship"));
        assert_eq!(f.run_count(), 0);

        // It can start once that is over.
        f.app.session.directory = folder;
        if is_edited {
            assert!(f.document().undo());
        }
        f.finish().await;
        f.answer(Answer::Start);
        f.finish().await;
        assert_eq!((f.error(), f.run_count()), ("", 1));
    }
}

/// The person can go on where they were.
#[tokio::test]
async fn cancelling_the_quit_brings_the_start_question_back() {
    let mut f = Fixture::new();
    f.ask_to_start_with_goal().await;
    let first = f.asked().number;
    f.app.request_quit();
    assert!(f.app.quit_confirm_open);
    assert!(f.app.workflow_question().is_none());
    // Asking again does not lose it.
    f.app.request_quit();
    f.app.quit_confirm_cancel();
    assert_eq!(f.goal(), Some("ship"));
    assert_ne!(f.asked().number, first, "it takes no press of before");
    assert_eq!(f.run_count(), 0);

    // What changed meanwhile is found, as for every start.
    f.app.request_quit();
    let theirs = approvals(&["accept", "release"]).to_string();
    f.write("flow", &theirs);
    f.app.quit_confirm_cancel();
    f.answer(Answer::Start);
    f.finish().await;
    assert_eq!(changed_text(f.question()), Some(theirs.as_str()));
    assert_eq!(f.run_count(), 0);

    // It does not come back after something else was asked.
    drop(f);
    let mut f = Fixture::new();
    f.ask_to_start_with_goal().await;
    f.app.request_quit();
    f.write("flow", "theirs");
    f.app.save_workflow();
    f.finish().await;
    assert_eq!(changed_text(f.question()), Some("theirs"));
    f.answer(Answer::Cancel);
    f.app.quit_confirm_cancel();
    assert!(f.app.workflow_question().is_none());
    drop(f);

    // Also not when quitting asked it.
    let mut f = Fixture::new();
    f.ask_to_start_with_goal().await;
    f.app.request_quit();
    f.describe("mine");
    f.app.quit_confirm_accept();
    assert_eq!(f.asks_to_leave_for(), Some(&Next::Quit));
    f.answer(Answer::Cancel);
    assert!(f.document().undo());
    f.app.request_quit();
    assert!(f.app.quit_confirm_open);
    f.app.quit_confirm_cancel();
    assert!(f.app.workflow_question().is_none());
}

/// `Overwrite` uses a typed name before it finds the field that stops it.
#[tokio::test]
async fn the_difference_is_always_to_what_would_be_written() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.write("flow", "theirs");
    f.app.save_workflow();
    // The person goes on during the save.
    f.describe("typed later");
    let accept = Named::Step("accept".to_string());
    f.document().type_name(accept, "agree".to_string());
    let bad = Unfinished {
        text: "12x".to_string(),
        why: "not a number".to_string(),
    };
    f.document().set_unfinished(&timeout_field(), Some(bad));
    f.finish().await;
    assert!(f.shows_what_would_be_written());
    let typed = "Step `accept`, `Id`: agree";
    assert!(f.document().left_out().contains(&typed.to_string()));

    f.answer(Answer::Overwrite);
    assert!(f.error().contains("Timeout"), "{}", f.error());
    assert!(f.document().workflow().steps.contains_key("agree"));
    assert!(f.shows_what_would_be_written());
    assert_eq!(f.document().left_out().len(), 1, "the name is in it now");
    assert_eq!(f.on_disk("flow"), "theirs");
}

#[tokio::test]
async fn loading_from_disk_ends_what_was_refused() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.describe("mine");
    let theirs = approvals(&["accept", "release"]).to_string();
    f.write("flow", &theirs);
    f.app.save_workflow();
    let gone = Edit::DeleteStep {
        id: "gone".to_string(),
    };
    f.app.change_workflow(|document| document.edit(&gone, None));
    assert!(f.app.workflow_editor.refused.is_some());
    f.finish().await;
    f.answer(Answer::LoadFromDisk);
    assert_eq!(f.document().text(), theirs);
    assert_eq!(f.app.workflow_editor.refused, None);
}

/// An error of before would be read as the reason of the question.
#[tokio::test]
async fn a_new_question_has_no_old_error() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.describe("mine");
    f.app.run_edited_workflow();
    assert_eq!(f.error(), "Save the changes first");
    f.app.close_workflow_editor();
    assert!(f.question().is_some());
    assert_eq!(f.error(), "");
}

#[tokio::test]
async fn a_question_locks_the_prompt() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.describe("mine");
    assert!(!f.app.is_input_locked());
    f.app.close_workflow_editor();
    assert!(f.app.is_input_locked());
    f.answer(Answer::Save);
    assert!(f.app.is_input_locked(), "the question is still there");
    f.finish().await;
    assert!(!f.app.is_input_locked());
}

/// The text that is compared does not have it, so a person has to be told.
#[tokio::test]
async fn loading_from_disk_does_not_drop_a_typed_name_unseen() {
    let mut f = Fixture::new();
    f.open_flow().await;
    let theirs = approvals(&["accept", "release"]).to_string();
    f.write("flow", &theirs);
    f.describe("mine");
    f.app.save_workflow();
    let accept = Named::Step("accept".to_string());
    f.document().type_name(accept, "agree".to_string());
    let bad = Unfinished {
        text: "12x".to_string(),
        why: "not a number".to_string(),
    };
    f.document().set_unfinished(&timeout_field(), Some(bad));
    f.finish().await;
    assert_eq!(changed_text(f.question()), Some(theirs.as_str()));
    let left_out = f.document().left_out();
    assert_eq!(
        left_out,
        [
            "Step `accept`, `Id`: agree",
            "Step `accept`, `Timeout`: 12x"
        ]
    );

    f.answer(Answer::LoadFromDisk);
    assert_eq!(f.document().text(), theirs);
    assert_eq!(f.document().left_out(), [""; 0]);
    assert!(f.document().undo());
    assert!(f.document().workflow().steps.contains_key("agree"));
}

#[tokio::test]
async fn nothing_changes_while_a_question_is_open() {
    let mut f = Fixture::new();
    f.open_flow().await;
    f.describe("changed");
    let before = f.document().text().to_string();
    f.app.close_workflow_editor();
    assert!(f.question().is_some());
    assert!(!f.app.change_workflow(|d| d.add_step(StepKind::Command)));
    f.answer(Answer::Cancel);
    f.app.quit_confirm_open = true;
    assert!(!f.app.change_workflow(|d| d.add_step(StepKind::Command)));
    f.app.quit_confirm_open = false;
    assert_eq!(f.document().text(), before);
    assert!(f.app.change_workflow(|d| d.add_step(StepKind::Command)));
}

/// A Team step is added empty, and the file becomes version 2 with it.
#[tokio::test]
async fn a_team_step_is_added_as_a_version_2_file() {
    let mut f = Fixture::new();
    f.open_flow().await;
    assert!(f.app.change_workflow(|d| d.add_step(StepKind::Team)));
    let file: Value = serde_json::from_str(f.document().text()).expect("json");
    assert_eq!(file["version"], 2);
    let teams: Vec<&Value> = file["steps"]
        .as_object()
        .expect("steps")
        .values()
        .filter(|step| step["type"] == "team")
        .collect();
    assert_eq!(teams.len(), 1, "{file}");
    assert_eq!(teams[0]["blueprint"], "");
    assert_eq!(teams[0]["context"], "");
}

/// A desktop step is added empty but with a time limit, and the file becomes version 3.
#[tokio::test]
async fn a_desktop_step_is_added_as_a_version_3_file() {
    let mut f = Fixture::new();
    f.open_flow().await;
    assert!(f.app.change_workflow(|d| d.add_step(StepKind::Desktop)));
    let file: Value = serde_json::from_str(f.document().text()).expect("json");
    assert_eq!(file["version"], 3);
    let steps = file["steps"].as_object().expect("steps");
    let mut steps = steps.values().filter(|step| step["type"] == "desktop");
    let step = steps.next().expect("a desktop step");
    assert_eq!(steps.count(), 0, "{file}");
    assert_eq!(step["goal"], "");
    assert_eq!(step["app"], "");
    assert_eq!(step["timeout_secs"], 300);
}
