//! Quitting with several workflows (`app/quit_workflows.rs`): one question names all
//! that have unsaved changes, and nothing is lost that nobody agreed to lose.
#![allow(unsafe_code)]
#![cfg(test)]
// The env lock is held across the async test bodies on purpose.
#![allow(clippy::await_holding_lock)]
// The fixture owns the lock guard, so its futures stay on the test thread.
#![allow(clippy::future_not_send)]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use codemason_app_core::app::workflow_editor::{Answer, Next, Question};
use codemason_app_core::app::{
    App, AppDialog, QuitWorkflowsAnswer, WorkflowClosing, WorkflowId,
    remove_workflow_window_for_tests,
};
use codemason_app_core::diff_view::file_diff;
use codemason_app_core::workflow_editor::{Document, Field, Named, Owner, Unfinished};
use codemason_workflow::Edit;

#[path = "workflow_support/windows.rs"]
mod windows;
#[path = "workflow_support/mod.rs"]
mod workflow_support;

use windows::{describe, named, text, within};
use workflow_support::Fixture;

const NOT_A_FILE: &str = "not a regular file";

fn error(app: &App) -> &str {
    app.workflow_editor.error.as_deref().unwrap_or_default()
}

fn question(app: &App) -> Option<&Question> {
    app.workflow_editor.question.as_ref()
}

fn is_changed_question(app: &App) -> bool {
    matches!(question(app), Some(Question::Changed { .. }))
}

fn is_start_question(app: &App) -> bool {
    matches!(question(app), Some(Question::Start { .. }))
}

/// Whether the main tab, and only that, is asked about its changes before quitting.
fn asks_as_with_one_workflow(app: &App) -> bool {
    app.quit_workflows().is_none()
        && !app.quit_confirm_open
        && matches!(question(app), Some(Question::Unsaved(Next::Quit)))
}

/// Whether nothing of a quit is on screen, and the app goes on.
fn is_quit_over(app: &App) -> bool {
    app.quit_workflows().is_none() && !app.quit_confirm_open && app.is_running
}

fn document(app: &mut App) -> &mut Document {
    app.workflow_editor.document.as_mut().expect("a document")
}

/// Changes the description although a question is open.
fn change_under_question(app: &mut App, text: &str) {
    let edit = Edit::SetDescription(text.to_string());
    document(app).edit(&edit, None).expect("edit");
}

/// Leaves a field unfinished, so that the document cannot be saved.
fn leave_unfinished(app: &mut App) {
    let field = Field {
        owner: Owner::Step("accept".to_string()),
        name: "Timeout".to_string(),
    };
    let unfinished = Unfinished {
        text: "12x".to_string(),
        why: "not a number".to_string(),
    };
    document(app).set_unfinished(&field, Some(unfinished));
}

impl Fixture {
    fn path(&self, name: &str) -> PathBuf {
        let folder = self.temp.path().join(".codemason/workflows");
        folder.join(format!("{name}.json"))
    }

    fn on_disk(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).expect("the file")
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.path(name), text).expect("write");
    }

    /// Replaces the file with a folder, so that saving it fails.
    fn block_saving(&self, name: &str) {
        std::fs::remove_file(self.path(name)).expect("remove");
        std::fs::create_dir(self.path(name)).expect("folder");
    }

    /// Opens the workflow `name`, and gives it a window.
    async fn window_with(&mut self, name: &str) -> WorkflowId {
        self.open(name).await;
        self.app.open_workflow_window()
    }

    /// [`Self::window_with`], changed to say "mine".
    async fn changed_window_with(&mut self, name: &str) -> WorkflowId {
        let id = self.window_with(name).await;
        within(&mut self.app, id, |app| describe(app, "mine"));
        id
    }

    /// Asks in the window `id` whether to start its workflow.
    async fn ask_to_start(&mut self, id: WorkflowId) {
        within(&mut self.app, id, App::run_edited_workflow);
        self.finish(Some(id)).await;
        assert!(within(&mut self.app, id, |app| is_start_question(app)));
    }

    /// The names in the question about all workflows; none without it.
    fn asked_names(&self) -> Vec<&str> {
        let asked = self.app.quit_workflows().into_iter();
        let names = asked.flat_map(|asked| &asked.names);
        names.map(String::as_str).collect()
    }

    fn answer(&mut self, answer: QuitWorkflowsAnswer) {
        self.app.answer_quit_workflows(answer);
    }

    /// Lets everything end, and forgets what wanted to come to the front.
    async fn settle_and_take_requests(&mut self) {
        self.settle().await;
        self.app.take_workflow_tab_request();
        while self.app.take_workflow_window_request().is_some() {}
    }

    /// Runs housekeeping passes until the save in the window `id` is adopted, while
    /// that in the window `slow` never ends: each time it is asked for again.
    async fn pass_until_saved(&mut self, id: WorkflowId, slow: WorkflowId) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while within(&mut self.app, id, |app| app.workflow_editor_busy()) {
            assert!(Instant::now() < deadline, "the save never ended");
            within(&mut self.app, slow, App::save_workflow);
            self.pass().await;
        }
        assert!(within(&mut self.app, slow, |app| app.workflow_editor_busy()));
    }

    /// The windows that ask to come to the front, once.
    fn raised(&mut self) -> Vec<WorkflowId> {
        let next = || self.app.take_workflow_window_request();
        std::iter::from_fn(next).map(|(id, _)| id).collect()
    }
}

#[tokio::test]
async fn quitting_names_every_unsaved_workflow_once() {
    let mut f = Fixture::new();
    let first = f.changed_window_with("first").await;
    f.window_with("clean").await;
    f.changed_window_with("last").await;
    f.open("tab").await;
    describe(&mut f.app, "mine");

    f.app.request_quit();
    assert_eq!(f.asked_names(), ["tab", "first", "last"]);
    assert!(!f.app.quit_workflows().expect("it asks").is_saving);
    assert!(!f.app.quit_confirm_open);
    assert!(f.app.workflow_question().is_none(), "one question");
    let dialogs: Vec<_> = f.app.open_dialogs().collect();
    assert_eq!(dialogs, [AppDialog::QuitWorkflows]);
    assert!(f.app.is_input_locked());
    assert!(!f.app.change_workflow(|_| Ok(())), "it is blocked");

    // Asked for again, also in a window, and also when that takes a while.
    within(&mut f.app, first, App::request_quit);
    f.settle().await;
    assert_eq!(f.asked_names(), ["tab", "first", "last"]);

    f.answer(QuitWorkflowsAnswer::Cancel);
    f.settle().await;
    assert!(is_quit_over(&f.app));
    assert!(text(&f.app).contains("mine"));
    assert!(f.app.workflow_question().is_none());
    assert!(!f.on_disk("tab").contains("mine"));
}

#[tokio::test]
async fn an_unsaved_window_alone_is_named() {
    let mut f = Fixture::new();
    let id = f.changed_window_with("flow").await;
    f.app.request_quit();
    assert_eq!(f.asked_names(), ["flow"]);

    // Its window is closed all the same, and the only question is that of today.
    assert_eq!(f.app.close_workflow_window(id), WorkflowClosing::BackInMain);
    assert!(asks_as_with_one_workflow(&f.app));
}

/// Windows without changes do not matter, wherever quitting is asked for.
#[tokio::test]
async fn an_unsaved_main_tab_alone_is_asked_about_as_ever() {
    let mut f = Fixture::new();
    let id = f.window_with("flow").await;
    f.ask_to_start(id).await;
    f.open("tab").await;
    describe(&mut f.app, "mine");
    for is_in_window in [false, true] {
        if is_in_window {
            within(&mut f.app, id, App::request_quit);
        } else {
            f.app.request_quit();
        }
        assert!(asks_as_with_one_workflow(&f.app));
        assert!(within(&mut f.app, id, |app| is_start_question(app)));
        f.app.answer_workflow_question(Answer::Discard);
        assert!(f.app.quit_confirm_open);
        assert!(within(&mut f.app, id, |app| question(app).is_none()));
        f.app.quit_confirm_cancel();
        assert!(within(&mut f.app, id, |app| is_start_question(app)));
    }

    // The window has changes by now.
    f.app.request_quit();
    within(&mut f.app, id, |app| {
        app.answer_workflow_question(Answer::Cancel);
        describe(app, "mine");
    });
    f.app.answer_workflow_question(Answer::Discard);
    assert_eq!(f.asked_names(), ["tab", "flow"]);
    f.answer(QuitWorkflowsAnswer::Cancel);
    assert!(f.app.workflow_question().is_none());

    // The same, but quitting is asked for again instead.
    within(&mut f.app, id, |app| assert!(document(app).undo()));
    f.app.request_quit();
    assert!(asks_as_with_one_workflow(&f.app));
    within(&mut f.app, id, |app| describe(app, "mine"));
    f.app.request_quit();
    assert_eq!(f.asked_names(), ["tab", "flow"]);
    f.answer(QuitWorkflowsAnswer::Cancel);
    assert!(
        f.app.workflow_question().is_none(),
        "that was the same quit"
    );
}

#[tokio::test]
async fn save_all_saves_each_and_then_asks_to_quit() {
    let mut f = Fixture::new();
    f.changed_window_with("first").await;
    f.changed_window_with("flow").await;
    let session = f.selected();
    let other = f.other_folder();
    f.select_new_session_in(&other);
    f.app.edit_workflow("flow".to_string());
    f.finish(None).await;
    describe(&mut f.app, "theirs");
    assert_ne!(f.selected(), session);

    f.app.request_quit();
    assert_eq!(f.asked_names(), ["flow", "first", "flow"]);
    f.answer(QuitWorkflowsAnswer::SaveAll);
    // It takes no answer, and there is no second set of saves.
    f.app.request_quit();
    f.answer(QuitWorkflowsAnswer::Cancel);
    f.answer(QuitWorkflowsAnswer::DiscardAll);
    f.answer(QuitWorkflowsAnswer::SaveAll);
    assert!(f.app.quit_workflows().expect("until it is done").is_saving);
    assert!(!f.app.quit_confirm_open);
    f.settle().await;
    assert!(f.app.quit_workflows().is_none());
    assert!(f.app.quit_confirm_open);
    assert!(f.on_disk("first").contains("mine"));
    assert!(f.on_disk("flow").contains("mine"));
    let theirs = other.join(".codemason/workflows/flow.json");
    let theirs = std::fs::read_to_string(theirs).expect("theirs");
    assert!(theirs.contains("theirs"), "{theirs}");
    f.app.quit_confirm_accept();
    assert!(!f.app.is_running);
}

/// What was not there for the answer is asked about, not saved or lost.
#[tokio::test]
async fn an_answer_counts_only_for_what_was_named() {
    for answer in [
        QuitWorkflowsAnswer::SaveAll,
        QuitWorkflowsAnswer::DiscardAll,
    ] {
        let mut f = Fixture::new();
        f.changed_window_with("first").await;
        let id = f.window_with("later").await;
        f.app.request_quit();
        assert_eq!(f.asked_names(), ["first"]);
        within(&mut f.app, id, |app| change_under_question(app, "mine"));
        f.answer(answer);
        f.settle().await;
        assert!(!f.app.quit_confirm_open);
        assert!(f.asked_names().contains(&"later"));
        assert!(!f.on_disk("later").contains("mine"));
    }
}

#[tokio::test]
async fn a_failed_save_stops_the_quit_and_shows_its_window() {
    for how in ["fails", "has changed", "is unfinished"] {
        let mut f = Fixture::new();
        let saved = f.changed_window_with("saved").await;
        let failing = f.changed_window_with("failing").await;
        f.open("tab").await;
        describe(&mut f.app, "mine");
        f.settle_and_take_requests().await;
        match how {
            "fails" => f.block_saving("failing"),
            "has changed" => f.write("failing", "theirs"),
            _ => within(&mut f.app, failing, leave_unfinished),
        }
        f.app.request_quit();
        f.answer(QuitWorkflowsAnswer::SaveAll);
        assert!(f.app.quit_workflows().expect("the others").is_saving);
        f.settle().await;

        assert!(is_quit_over(&f.app), "{how}");
        assert_eq!(f.raised(), [failing], "{how}");
        assert_eq!(f.app.take_workflow_tab_request(), None, "{how}");
        assert!(f.on_disk("tab").contains("mine"), "{how}");
        assert!(f.on_disk("saved").contains("mine"), "{how}");
        within(&mut f.app, saved, |app| {
            assert!(!app.workflow_editor.has_unsaved_changes(), "{how}");
        });
        within(&mut f.app, failing, |app| {
            assert!(text(app).contains("mine"), "{how}");
            assert!(app.workflow_editor.has_unsaved_changes(), "{how}");
            match how {
                "fails" => assert!(error(app).contains(NOT_A_FILE), "{}", error(app)),
                "has changed" => assert!(is_changed_question(app)),
                _ => assert!(error(app).contains("not a number"), "{}", error(app)),
            }
        });
        // Quitting was given up.
        if how == "has changed" {
            within(&mut f.app, failing, |app| {
                app.answer_workflow_question(Answer::Overwrite);
            });
            f.settle().await;
            assert!(f.on_disk("failing").contains("mine"));
        }
        assert!(is_quit_over(&f.app), "{how}");
    }
}

/// Without a save that runs, nothing has to be waited for.
#[tokio::test]
async fn a_save_that_cannot_start_stops_the_quit_at_once() {
    let mut f = Fixture::new();
    let id = f.window_with("flow").await;
    f.settle_and_take_requests().await;
    within(&mut f.app, id, leave_unfinished);
    f.app.request_quit();
    f.answer(QuitWorkflowsAnswer::SaveAll);
    assert!(is_quit_over(&f.app));
    assert_eq!(f.raised(), [id]);
}

#[tokio::test]
async fn every_failed_save_is_shown_also_that_of_the_main_tab() {
    let mut f = Fixture::new();
    let first = f.changed_window_with("first").await;
    let second = f.changed_window_with("second").await;
    f.open("tab").await;
    describe(&mut f.app, "mine");
    f.settle_and_take_requests().await;
    f.block_saving("first");
    f.write("second", "theirs");
    f.block_saving("tab");
    f.app.request_quit();
    f.answer(QuitWorkflowsAnswer::SaveAll);
    f.settle().await;
    assert!(is_quit_over(&f.app));
    assert!(f.app.take_workflow_tab_request().is_some());
    assert!(error(&f.app).contains(NOT_A_FILE), "{}", error(&f.app));
    assert_eq!(f.raised(), [first, second]);
    within(&mut f.app, first, |app| {
        assert!(error(app).contains(NOT_A_FILE), "{}", error(app));
    });
    assert!(within(&mut f.app, second, |app| is_changed_question(app)));
}

#[tokio::test]
async fn discard_all_is_asked_again_after_an_edit() {
    let mut f = Fixture::new();
    let id = f.changed_window_with("flow").await;
    f.open("tab").await;
    describe(&mut f.app, "mine");
    f.app.request_quit();
    f.answer(QuitWorkflowsAnswer::DiscardAll);
    assert!(f.app.quit_confirm_open);
    assert!(f.app.quit_workflows().is_none());
    within(&mut f.app, id, |app| {
        change_under_question(app, "later");
    });
    f.app.quit_confirm_accept();
    assert!(f.app.is_running && !f.app.quit_confirm_open);
    assert_eq!(f.asked_names(), ["tab", "flow"]);

    f.answer(QuitWorkflowsAnswer::DiscardAll);
    change_under_question(&mut f.app, "later");
    f.app.quit_confirm_accept();
    assert!(f.app.is_running);
    assert_eq!(f.asked_names(), ["tab", "flow"]);

    // What was agreed to counts for one quit.
    f.answer(QuitWorkflowsAnswer::DiscardAll);
    f.app.quit_confirm_cancel();
    assert!(text(&f.app).contains("later"));
    let mine = within(&mut f.app, id, |app| text(app).to_string());
    within(&mut f.app, id, |app| while document(app).undo() {});
    f.app.request_quit();
    assert!(asks_as_with_one_workflow(&f.app));
    within(&mut f.app, id, |app| {
        while document(app).redo() {}
        assert_eq!(text(app), mine);
    });
    f.app.answer_workflow_question(Answer::Discard);
    assert_eq!(f.asked_names(), ["tab", "flow"]);
    f.answer(QuitWorkflowsAnswer::DiscardAll);
    f.app.quit_confirm_accept();
    assert!(!f.app.is_running);
    assert!(!f.on_disk("tab").contains("later"));
}

/// Whatever has come between the question and the answer.
#[tokio::test]
async fn accepting_checks_every_workflow_again() {
    let mut f = Fixture::new();
    let id = f.window_with("flow").await;
    f.app.request_quit();
    assert!(f.app.quit_confirm_open);
    f.open("tab").await;
    change_under_question(&mut f.app, "mine");
    let torn_off = f.app.open_workflow_window();
    f.app.quit_confirm_accept();
    assert!(f.app.is_running);
    assert_eq!(f.asked_names(), ["tab"]);
    f.answer(QuitWorkflowsAnswer::DiscardAll);
    assert!(f.app.quit_confirm_open);

    within(&mut f.app, id, |app| {
        change_under_question(app, "mine");
        app.save_workflow();
        assert!(app.workflow_editor_busy());
    });
    f.app.quit_confirm_accept();
    assert!(f.app.is_running && !f.app.quit_confirm_open);
    f.settle().await;
    assert!(f.on_disk("flow").contains("mine"));
    assert_eq!(f.asked_names(), ["tab"]);
    f.answer(QuitWorkflowsAnswer::DiscardAll);
    within(&mut f.app, torn_off, |app| {
        assert!(text(app).contains("mine"));
    });
    f.app.quit_confirm_accept();
    assert!(!f.app.is_running);
}

#[tokio::test]
async fn quitting_waits_for_a_run_that_is_being_started_in_a_window() {
    for fails in [false, true] {
        let mut f = Fixture::new();
        let id = f.window_with("flow").await;
        f.ask_to_start(id).await;
        f.settle_and_take_requests().await;
        within(&mut f.app, id, |app| {
            app.answer_workflow_question(Answer::Start);
        });
        // The start reads the file only once this test waits.
        if fails {
            f.block_saving("flow");
        }
        f.app.request_quit();
        f.app.request_quit();
        assert!(!f.app.quit_confirm_open);
        assert!(f.app.quit_workflows().is_none(), "nothing to ask about");
        f.settle().await;
        assert!(f.app.quit_workflows().is_none());
        assert_eq!(f.app.quit_confirm_open, !fails);
        let runs = f.app.storage.workflow_runs(9).expect("runs").len();
        assert_eq!(runs, usize::from(!fails));
        if fails {
            assert_eq!(f.raised(), [id]);
            within(&mut f.app, id, |app| {
                assert!(error(app).contains(NOT_A_FILE), "{}", error(app));
                assert!(is_start_question(app));
            });
        }
    }
}

#[tokio::test]
async fn quitting_waits_for_the_saves_of_all_workflows() {
    for how in ["succeed", "one fails", "typed meanwhile"] {
        let mut f = Fixture::new();
        let id = f.changed_window_with("flow").await;
        f.open("tab").await;
        describe(&mut f.app, "mine");
        f.settle_and_take_requests().await;
        // It waits for the main tab first, and then for the window too.
        f.app.save_workflow();
        f.app.request_quit();
        within(&mut f.app, id, App::save_workflow);
        f.app.request_quit();
        if how == "one fails" {
            f.block_saving("flow");
        }
        if how == "typed meanwhile" {
            within(&mut f.app, id, |app| describe(app, "more"));
        }
        assert!(is_quit_over(&f.app), "{how}: nothing is asked yet");
        f.settle().await;
        assert_eq!(f.app.quit_confirm_open, how == "succeed", "{how}");
        assert!(f.on_disk("tab").contains("mine"), "{how}");
        match how {
            "succeed" => assert!(f.on_disk("flow").contains("mine")),
            "one fails" => {
                assert!(f.app.quit_workflows().is_none());
                assert_eq!(f.raised(), [id]);
                within(&mut f.app, id, |app| {
                    assert!(error(app).contains(NOT_A_FILE), "{}", error(app));
                });
            }
            _ => assert_eq!(f.asked_names(), ["flow"]),
        }
    }
}

/// The app does not end before the work of a window that is gone.
#[tokio::test]
async fn accepting_waits_for_the_save_of_a_closed_window() {
    for fails in [false, true] {
        let mut f = Fixture::new();
        let id = f.changed_window_with("flow").await;
        within(&mut f.app, id, App::save_workflow);
        remove_workflow_window_for_tests(&mut f.app, id);
        if fails {
            f.block_saving("flow");
        }
        f.app.request_quit();
        f.app.quit_confirm_accept();
        assert!(f.app.is_running);
        assert!(!f.app.quit_confirm_open);
        f.settle().await;
        assert!(f.app.is_running);
        assert!(f.app.quit_confirm_open, "it asks again");
        f.app.quit_confirm_accept();
        assert!(!f.app.is_running);
        assert_eq!(f.path("flow").is_file(), !fails);
        if !fails {
            assert!(f.on_disk("flow").contains("mine"));
        }
    }
}

#[tokio::test]
async fn cancelling_the_quit_brings_every_question_back() {
    for is_at_confirmation in [false, true] {
        let mut f = Fixture::new();
        let changed = f.changed_window_with("changed").await;
        let leaving = f.changed_window_with("leaving").await;
        let starting = f.window_with("starting").await;
        f.open("tab").await;
        f.write("changed", "theirs");
        within(&mut f.app, changed, App::save_workflow);
        f.finish(Some(changed)).await;
        f.block_saving("leaving");
        within(&mut f.app, leaving, |app| {
            app.close_workflow_editor();
            app.answer_workflow_question(Answer::Save);
        });
        f.finish(Some(leaving)).await;
        f.ask_to_start(starting).await;
        f.app.run_edited_workflow();
        f.finish(None).await;
        assert!(is_start_question(&f.app));

        f.app.request_quit();
        assert_eq!(f.asked_names(), ["changed", "leaving"]);
        assert!(f.app.workflow_question().is_none());
        if is_at_confirmation {
            f.answer(QuitWorkflowsAnswer::DiscardAll);
            assert!(f.app.quit_confirm_open);
            f.settle().await;
            assert!(f.app.quit_confirm_open, "no question stops it");
            f.app.quit_confirm_cancel();
        } else {
            f.answer(QuitWorkflowsAnswer::Cancel);
        }
        f.settle().await;
        assert!(is_quit_over(&f.app));
        assert!(is_start_question(&f.app));
        assert!(within(&mut f.app, changed, |app| is_changed_question(app)));
        assert!(within(&mut f.app, starting, |app| is_start_question(app)));
        within(&mut f.app, leaving, |app| {
            assert!(matches!(
                question(app),
                Some(Question::Unsaved(Next::Close))
            ));
            assert!(error(app).contains(NOT_A_FILE), "{}", error(app));
        });
    }
}

/// Nothing is left of what they were about.
#[tokio::test]
async fn questions_about_changes_do_not_come_back_once_these_are_saved() {
    let mut f = Fixture::new();
    let changed = f.changed_window_with("changed").await;
    let leaving = f.changed_window_with("leaving").await;
    let before = f.on_disk("changed");
    f.write("changed", "theirs");
    within(&mut f.app, changed, App::save_workflow);
    f.finish(Some(changed)).await;
    f.write("changed", &before);
    within(&mut f.app, leaving, App::close_workflow_editor);
    f.app.request_quit();
    f.answer(QuitWorkflowsAnswer::SaveAll);
    f.settle().await;
    assert!(f.app.quit_confirm_open);
    f.app.quit_confirm_cancel();
    for id in [changed, leaving] {
        assert!(within(&mut f.app, id, |app| question(app).is_none()));
    }
    assert!(f.on_disk("changed").contains("mine"));
    assert!(f.on_disk("leaving").contains("mine"));
}

#[tokio::test]
async fn a_question_of_a_window_stops_the_quit() {
    let mut f = Fixture::new();
    let id = f.window_with("flow").await;
    f.open("tab").await;
    f.app.run_edited_workflow();
    f.finish(None).await;
    f.settle_and_take_requests().await;
    assert!(is_start_question(&f.app));
    f.app.request_quit();
    assert!(f.app.quit_confirm_open);
    assert!(f.app.workflow_question().is_none());

    f.write("flow", "theirs");
    within(&mut f.app, id, App::save_workflow);
    f.settle().await;
    assert!(is_quit_over(&f.app));
    assert_eq!(f.raised(), [id]);
    assert!(within(&mut f.app, id, |app| is_changed_question(app)));
    assert!(is_start_question(&f.app), "it is back");
}

/// Closing asks about the window, so it takes the place of quitting.
#[tokio::test]
async fn closing_a_window_ends_the_question_about_all() {
    let mut f = Fixture::new();
    let id = f.changed_window_with("flow").await;
    f.open("tab").await;
    f.app.request_quit();
    assert_eq!(f.asked_names(), ["flow"]);
    assert_eq!(f.app.close_workflow_window(id), WorkflowClosing::Asks);
    assert!(is_quit_over(&f.app));
    within(&mut f.app, id, |app| {
        app.answer_workflow_question(Answer::Discard);
    });
    assert_eq!(f.app.workflow_windows(), []);
    f.app.request_quit();
    assert!(f.app.quit_confirm_open);
}

/// It would ask something else, or replace the document, under the question.
#[tokio::test]
async fn what_is_being_opened_in_a_window_is_dropped() {
    let mut f = Fixture::new();
    f.changed_window_with("flow").await;
    f.save(&named("third"));
    let id = f.window_with("other").await;
    within(&mut f.app, id, |app| {
        app.edit_workflow("third".to_string());
        assert!(app.workflow_editor_busy());
    });
    f.app.request_quit();
    f.settle().await;
    assert_eq!(f.asked_names(), ["flow"]);
    f.answer(QuitWorkflowsAnswer::Cancel);
    within(&mut f.app, id, |app| {
        assert_eq!(windows::name(app), Some("other"));
        assert!(error(app).contains("Asking to quit"), "{}", error(app));
    });
}

/// It goes on there, with what was to follow it, and nothing follows without it.
#[tokio::test]
async fn a_question_survives_the_closing_of_its_window_while_quitting() {
    for is_at_confirmation in [false, true] {
        for answer in [Answer::Cancel, Answer::Overwrite] {
            let mut f = Fixture::new();
            let id = f.changed_window_with("flow").await;
            f.changed_window_with("other").await;
            let before = f.on_disk("flow");
            f.write("flow", "theirs");
            within(&mut f.app, id, |app| {
                app.close_workflow_editor();
                app.answer_workflow_question(Answer::Save);
            });
            f.finish(Some(id)).await;
            assert!(within(&mut f.app, id, |app| is_changed_question(app)));

            f.app.request_quit();
            assert_eq!(f.asked_names(), ["flow", "other"]);
            if is_at_confirmation {
                f.answer(QuitWorkflowsAnswer::DiscardAll);
                assert!(f.app.quit_confirm_open);
            }
            let closing = f.app.close_workflow_window(id);
            assert_eq!(closing, WorkflowClosing::BackInMain);
            if is_at_confirmation {
                f.app.quit_confirm_cancel();
            } else {
                f.answer(QuitWorkflowsAnswer::Cancel);
            }
            assert!(is_changed_question(&f.app), "it is back");
            f.app.answer_workflow_question(answer);
            f.settle().await;
            if answer == Answer::Cancel {
                f.write("flow", &before);
                f.app.save_workflow();
                f.settle().await;
                assert_eq!(windows::name(&f.app), Some("flow"), "it stays open");
            } else {
                assert_eq!(windows::name(&f.app), None, "closing was asked for");
            }
            assert!(f.on_disk("flow").contains("mine"));
        }
    }
}

/// The person can be typing elsewhere when something comes up by itself.
#[tokio::test]
async fn only_a_question_that_was_just_asked_for_gets_the_keyboard() {
    let mut f = Fixture::new();
    let id = f.changed_window_with("flow").await;
    f.open("tab").await;
    describe(&mut f.app, "mine");
    f.settle_and_take_requests().await;
    within(&mut f.app, id, App::save_workflow);
    f.app.request_quit();
    assert_eq!(f.app.take_workflow_tab_request(), None, "it waits");
    f.settle().await;
    assert!(asks_as_with_one_workflow(&f.app));
    let request = f.app.take_workflow_tab_request().expect("deferred");
    assert!(!request.gets_keyboard);
    f.app.answer_workflow_question(Answer::Cancel);

    f.app.request_quit();
    assert!(asks_as_with_one_workflow(&f.app));
    let request = f.app.take_workflow_tab_request().expect("direct");
    assert!(request.gets_keyboard);
    f.app.answer_workflow_question(Answer::Cancel);

    within(&mut f.app, id, |app| describe(app, "more"));
    f.block_saving("flow");
    f.app.request_quit();
    f.answer(QuitWorkflowsAnswer::SaveAll);
    f.settle().await;
    let (raised, request) = f.app.take_workflow_window_request().expect("failed");
    assert_eq!(raised, id);
    assert!(request.gets_keyboard, "the person has just chosen to save");
}

/// The person looks at one after the other.
#[tokio::test]
async fn only_the_first_of_several_failed_saves_gets_the_keyboard() {
    for is_main_first in [false, true] {
        let mut f = Fixture::new();
        let first = f.changed_window_with("first").await;
        let second = f.changed_window_with("second").await;
        f.open("tab").await;
        describe(&mut f.app, "mine");
        f.settle_and_take_requests().await;
        f.block_saving("first");
        f.write("second", "theirs");
        if is_main_first {
            f.block_saving("tab");
        }
        f.app.request_quit();
        f.answer(QuitWorkflowsAnswer::SaveAll);
        f.settle().await;
        assert!(is_quit_over(&f.app));
        let main = f.app.take_workflow_tab_request();
        let main = main.map(|request| request.gets_keyboard);
        assert_eq!(main, is_main_first.then_some(true));
        let mut windows = Vec::new();
        while let Some((id, request)) = f.app.take_workflow_window_request() {
            windows.push((id, request.gets_keyboard));
        }
        assert_eq!(windows, [(first, !is_main_first), (second, false)]);
    }
}

/// What fails while the quit waits comes up by itself: the person can be typing.
#[tokio::test]
async fn a_failure_while_the_quit_waits_does_not_get_the_keyboard() {
    let mut f = Fixture::new();
    let id = f.changed_window_with("flow").await;
    f.settle_and_take_requests().await;
    f.block_saving("flow");
    within(&mut f.app, id, App::save_workflow);
    f.app.request_quit();
    assert!(f.app.is_quit_waiting());
    f.settle().await;
    assert!(is_quit_over(&f.app));
    let (raised, request) = f.app.take_workflow_window_request().expect("failed");
    assert_eq!(raised, id);
    assert!(!request.gets_keyboard);
}

/// The save says nothing about the run, which the person believes to be started.
#[tokio::test]
async fn a_save_does_not_make_up_for_a_run_that_did_not_start() {
    let mut f = Fixture::new();
    let agents = f.temp.path().join(".codemason/agents");
    std::fs::create_dir_all(&agents).expect("folder");
    let agent = agents.join("helper.md");
    let text = "---\nname: helper\ndescription: Helps\n---\nHelp.\n";
    std::fs::write(&agent, text).expect("agent");
    let mut flow = named("flow");
    flow["roles"]["builder"]["agent"] = "helper".into();
    f.save(&flow);
    f.app.edit_workflow("flow".to_string());
    f.finish(None).await;
    let id = f.app.open_workflow_window();
    f.ask_to_start(id).await;
    f.settle_and_take_requests().await;
    // The start is refused, and nothing is wrong with the file.
    std::fs::remove_file(&agent).expect("remove");
    within(&mut f.app, id, |app| {
        app.answer_workflow_question(Answer::Start);
        describe(app, "mine");
        app.save_workflow();
    });
    f.app.request_quit();
    assert!(f.app.is_quit_waiting());
    f.settle().await;
    assert!(f.on_disk("flow").contains("mine"), "it is saved");
    assert_eq!(f.app.storage.workflow_runs(9).expect("runs").len(), 0);
    assert!(is_quit_over(&f.app), "the person has to see it");
    assert_eq!(f.raised(), [id]);
    within(&mut f.app, id, |app| {
        assert!(error(app).contains("helper"), "{}", error(app));
        assert!(is_start_question(app));
    });
}

/// Saving uses a name that is being typed, also when it is then refused.
#[tokio::test]
async fn a_question_that_comes_back_shows_what_would_be_written() {
    let mut f = Fixture::new();
    let id = f.changed_window_with("flow").await;
    f.write("flow", "theirs");
    within(&mut f.app, id, App::save_workflow);
    f.finish(Some(id)).await;
    f.app.request_quit();
    within(&mut f.app, id, |app| {
        leave_unfinished(app);
        let accept = Named::Step("accept".to_string());
        document(app).type_name(accept, "agree".to_string());
    });
    f.answer(QuitWorkflowsAnswer::SaveAll);
    assert!(is_quit_over(&f.app));
    within(&mut f.app, id, |app| {
        assert!(text(app).contains("agree"));
        let Some(Question::Changed { on_disk, diff }) = question(app) else {
            panic!("not asked: {:?}", question(app));
        };
        let old = on_disk.as_deref().expect("a file");
        assert_eq!(*diff, file_diff(&diff.path, old, text(app)));
    });
}

/// Also when the question that is cancelled is not the one that was answered so.
#[tokio::test]
async fn cancelling_a_second_question_forgets_what_was_agreed_to() {
    let mut f = Fixture::new();
    let id = f.changed_window_with("flow").await;
    let later = f.window_with("later").await;
    f.open("tab").await;
    f.app.request_quit();
    assert_eq!(f.asked_names(), ["flow"]);
    within(&mut f.app, later, |app| change_under_question(app, "mine"));
    f.answer(QuitWorkflowsAnswer::DiscardAll);
    assert_eq!(f.asked_names(), ["flow", "later"]);
    f.answer(QuitWorkflowsAnswer::Cancel);

    // Only the main tab is asked about, until the window has the same text again.
    for window in [id, later] {
        within(&mut f.app, window, |app| assert!(document(app).undo()));
    }
    describe(&mut f.app, "mine");
    f.app.request_quit();
    assert!(asks_as_with_one_workflow(&f.app));
    within(&mut f.app, id, |app| assert!(document(app).redo()));
    f.app.answer_workflow_question(Answer::Discard);
    assert!(!f.app.quit_confirm_open);
    assert_eq!(f.asked_names(), ["tab", "flow"]);
}

#[tokio::test]
async fn a_failed_save_that_was_made_good_does_not_stop_the_quit() {
    let mut f = Fixture::new();
    let failing = f.changed_window_with("failing").await;
    let slow = f.changed_window_with("slow").await;
    let before = f.on_disk("failing");
    f.block_saving("failing");
    for id in [failing, slow] {
        within(&mut f.app, id, App::save_workflow);
    }
    f.app.request_quit();
    f.pass_until_saved(failing, slow).await;
    within(&mut f.app, failing, |app| {
        assert!(error(app).contains(NOT_A_FILE), "{}", error(app));
    });
    std::fs::remove_dir(f.path("failing")).expect("remove");
    f.write("failing", &before);
    within(&mut f.app, failing, App::save_workflow);
    f.pass_until_saved(failing, slow).await;
    assert!(is_quit_over(&f.app), "it still waits");
    f.app.take_workflow_window_request();
    f.settle().await;
    assert!(f.on_disk("failing").contains("mine"));
    assert!(f.app.quit_confirm_open);
}

/// A frontend tells a new question from the one that it has drawn, and can say that a
/// quit waits.
#[tokio::test]
async fn each_question_has_a_number_and_a_wait_is_told() {
    let mut f = Fixture::new();
    let id = f.changed_window_with("flow").await;
    assert!(!f.app.is_quit_waiting());
    let number = |f: &Fixture| f.app.quit_workflows().expect("it asks").number;
    f.app.request_quit();
    let first = number(&f);
    assert!(!f.app.is_quit_waiting(), "the question says what is wanted");
    f.answer(QuitWorkflowsAnswer::Cancel);
    f.app.request_quit();
    let second = number(&f);
    assert_ne!(first, second);
    f.answer(QuitWorkflowsAnswer::SaveAll);
    assert_eq!(number(&f), second, "it is the same one while it saves");
    f.settle().await;
    f.app.quit_confirm_cancel();

    within(&mut f.app, id, |app| describe(app, "more"));
    within(&mut f.app, id, App::save_workflow);
    f.app.request_quit();
    assert!(f.app.is_quit_waiting());
    f.settle().await;
    assert!(f.app.quit_confirm_open);
    assert!(!f.app.is_quit_waiting());
}
