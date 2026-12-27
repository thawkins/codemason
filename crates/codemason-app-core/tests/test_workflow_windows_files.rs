//! Workflows with a window of their own: a file is open for editing once, and what
//! becomes of a workflow when its window is closed.
#![allow(unsafe_code)]
#![cfg(test)]
// The env lock is held across the async test bodies on purpose.
#![allow(clippy::await_holding_lock)]
// The fixture owns the lock guard, so its futures stay on the test thread.
#![allow(clippy::future_not_send)]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use codemason_app_core::app::workflow_editor::{Answer, Next, Question};
use codemason_app_core::app::{App, WorkflowClosing, WorkflowId, WorkflowTabRequest};
use codemason_app_core::workflow_pane::{WorkflowPaneAction, WorkflowSide};

#[path = "workflow_support/windows.rs"]
mod windows;
#[path = "workflow_support/mod.rs"]
mod workflow_support;

use windows::{describe, name, named, text, within};
use workflow_support::{Fixture, SESSION, approvals};

/// The request of something that a person has just asked for.
const ASKED: WorkflowTabRequest = WorkflowTabRequest {
    gets_keyboard: true,
};

fn has_changes(app: &App) -> bool {
    app.workflow_editor.has_unsaved_changes()
}

/// What the unsaved changes are asked about for.
fn asks_to_leave_for(app: &App) -> Option<&Next> {
    match app.workflow_editor.question.as_ref()? {
        Question::Unsaved(next) => Some(next),
        Question::Changed { .. } | Question::Start { .. } => None,
    }
}

impl Fixture {
    fn path(&self, name: &str) -> PathBuf {
        let folder = self.temp.path().join(".codemason/workflows");
        folder.join(format!("{name}.json"))
    }

    fn on_disk(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).expect("the file")
    }

    /// Opens the workflow `name`, and gives it a window.
    async fn window_with(&mut self, name: &str) -> WorkflowId {
        self.open(name).await;
        self.app.open_workflow_window()
    }

    /// A window with `flow`, which is changed to say "mine", and a main tab that is
    /// not empty.
    async fn changed_window_beside_a_full_tab(&mut self) -> WorkflowId {
        let id = self.window_with("flow").await;
        within(&mut self.app, id, |app| describe(app, "mine"));
        self.open("other").await;
        id
    }

    /// Forgets what has asked to come to the front until now.
    fn take_requests(&mut self) {
        self.app.take_workflow_tab_request();
        while self.app.take_workflow_window_request().is_some() {}
    }

    /// Asserts that only the window `id` has asked to come to the front.
    fn assert_only_asks(&mut self, id: WorkflowId) {
        let request = self.app.take_workflow_window_request();
        assert_eq!(request, Some((id, ASKED)));
        assert_eq!(self.app.take_workflow_window_request(), None);
        assert_eq!(self.app.take_workflow_tab_request(), None);
    }

    /// Runs housekeeping passes until the window `id` is gone.
    async fn wait_until_closed(&mut self, id: WorkflowId) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while self.app.workflow_windows().contains(&id) {
            assert!(Instant::now() < deadline, "the window never closed");
            self.pass().await;
        }
    }
}

#[tokio::test]
async fn a_file_that_is_open_elsewhere_is_shown_there() {
    let mut f = Fixture::new();
    let id = f.window_with("flow").await;
    within(&mut f.app, id, |app| describe(app, "theirs"));
    f.open("other").await;
    describe(&mut f.app, "mine");
    let mine = text(&f.app).to_string();
    f.settle().await;
    f.take_requests();

    let reply = f.run("/workflow edit flow").await;
    assert!(reply.contains("the window that has it"), "{reply}");
    assert!(f.app.workflow_question().is_none(), "nothing is asked");
    f.finish(None).await;
    f.assert_only_asks(id);
    assert!(f.app.workflow_question().is_none());
    assert_eq!(f.app.workflow_editor.error, None);
    assert_eq!((name(&f.app), text(&f.app)), (Some("other"), &*mine));
    assert!(has_changes(&f.app));
    within(&mut f.app, id, |app| {
        assert!(text(app).contains("theirs"), "it is not read again");
    });

    // The main tab has it, and the window that asks has a question open.
    let asked = within(&mut f.app, id, |app| {
        app.close_workflow_editor();
        app.take_workflow_tab_request();
        app.edit_workflow("other".to_string());
        app.workflow_question().expect("a question").number
    });
    f.finish(Some(id)).await;
    assert_eq!(f.app.take_workflow_tab_request(), Some(ASKED));
    assert_eq!(f.app.take_workflow_window_request(), None);
    within(&mut f.app, id, |app| {
        assert_eq!(asks_to_leave_for(app), Some(&Next::Close));
        assert_eq!(app.workflow_question().expect("it").number, asked);
        assert_eq!(name(app), Some("flow"));
    });

    // One that nobody has is asked about first, as always.
    f.save(&named("third"));
    f.app.edit_workflow("third".to_string());
    f.finish(None).await;
    let third = Next::Open("third".to_string());
    assert_eq!(asks_to_leave_for(&f.app), Some(&third));
    assert_eq!(f.app.take_workflow_tab_request(), Some(ASKED));
    f.app.answer_workflow_question(Answer::Discard);
    f.finish(None).await;
    assert_eq!(name(&f.app), Some("third"));
}

#[tokio::test]
async fn nothing_is_discarded_for_a_file_that_was_opened_elsewhere_meanwhile() {
    let mut f = Fixture::new();
    let id = f.window_with("flow").await;
    f.save(&named("third"));
    f.open("other").await;
    describe(&mut f.app, "mine");
    let mine = text(&f.app).to_string();
    f.app.edit_workflow("third".to_string());
    f.finish(None).await;
    assert!(asks_to_leave_for(&f.app).is_some());
    within(&mut f.app, id, |app| app.edit_workflow("third".to_string()));
    f.finish(Some(id)).await;
    within(&mut f.app, id, |app| assert_eq!(name(app), Some("third")));

    f.app.answer_workflow_question(Answer::Discard);
    f.finish(None).await;
    assert_eq!((name(&f.app), text(&f.app)), (Some("other"), &*mine));

    // That was for another file: what comes next asks again.
    f.save(&named("fourth"));
    f.app.edit_workflow("fourth".to_string());
    f.finish(None).await;
    assert!(asks_to_leave_for(&f.app).is_some());
    assert_eq!(text(&f.app), mine);
}

/// What was typed while the file was read is not lost either.
#[tokio::test]
async fn what_changes_while_another_file_is_opened_is_kept() {
    let mut f = Fixture::new();
    f.window_with("flow").await;
    f.save(&named("third"));
    f.open("other").await;
    f.app.edit_workflow("third".to_string());
    describe(&mut f.app, "mine");
    f.finish(None).await;
    assert!(asks_to_leave_for(&f.app).is_some());
    assert_eq!(name(&f.app), Some("other"));
    f.app.answer_workflow_question(Answer::Cancel);

    // A save comes first, and the file is opened after it.
    let mine = text(&f.app).to_string();
    f.app.edit_workflow("third".to_string());
    f.app.save_workflow();
    f.finish(None).await;
    assert_eq!(f.on_disk("other"), mine);
    assert_eq!(name(&f.app), Some("third"));

    // A name that leads to nothing closes nothing.
    f.app.edit_workflow("missing".to_string());
    f.finish(None).await;
    let error = f.app.workflow_editor.error.as_deref().unwrap_or_default();
    assert!(error.contains("missing"), "{error}");
    assert_eq!(name(&f.app), Some("third"));
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_to_an_open_file_is_the_same_file() {
    let mut f = Fixture::new();
    let id = f.window_with("flow").await;
    std::os::unix::fs::symlink("flow.json", f.path("alias")).expect("link");
    f.settle().await;
    f.take_requests();
    f.app.edit_workflow("alias".to_string());
    f.finish(None).await;
    f.assert_only_asks(id);
    assert_eq!(name(&f.app), None);
}

#[tokio::test]
async fn two_opened_at_once_end_in_one() {
    let mut f = Fixture::new();
    f.save(&named("flow"));
    let empty = f.app.open_workflow_window();
    let full = f.window_with("other").await;
    f.settle().await;
    f.take_requests();
    f.app.edit_workflow("flow".to_string());
    for id in [empty, full] {
        within(&mut f.app, id, |app| app.edit_workflow("flow".to_string()));
    }
    f.settle().await;

    let main = f.app.workflow_id();
    let mut names = Vec::new();
    for id in [empty, full] {
        names.push(within(&mut f.app, id, |app| {
            (app.workflow_id(), name(app).map(str::to_string))
        }));
    }
    names.push((main, name(&f.app).map(str::to_string)));
    let has_it = |it: &&(WorkflowId, Option<String>)| it.1.as_deref() == Some("flow");
    assert_eq!(names.iter().filter(has_it).count(), 1, "{names:?}");
    let has_other = |it: &(WorkflowId, Option<String>)| it.1.as_deref() == Some("other");
    // Whichever was first: the other file is open if its window was not.
    assert_eq!(names.iter().any(has_other), !has_it(&&names[1]));
}

#[tokio::test]
async fn a_new_name_that_is_open_elsewhere_is_shown_there() {
    let mut f = Fixture::new();
    f.app.new_workflow("fresh".to_string());
    f.finish(None).await;
    assert_eq!(name(&f.app), Some("fresh"));
    let id = f.app.open_workflow_window();
    f.settle().await;
    f.take_requests();
    let not_changed = |f: &Fixture| {
        assert_eq!(f.app.workflow_editor.error, None);
        assert_eq!(name(&f.app), None);
    };
    // It is nowhere on disk yet.
    f.app.new_workflow("fresh".to_string());
    f.finish(None).await;
    f.assert_only_asks(id);
    not_changed(&f);
    f.app.edit_workflow("fresh".to_string());
    f.finish(None).await;
    f.assert_only_asks(id);
    not_changed(&f);

    // The name is used once it is.
    within(&mut f.app, id, App::save_workflow);
    f.finish(Some(id)).await;
    assert!(f.path("fresh").exists());
    f.settle().await;
    f.take_requests();
    f.app.new_workflow("fresh".to_string());
    f.finish(None).await;
    f.assert_only_asks(id);
    not_changed(&f);

    // A file that is broken or deleted is still the one that is open.
    std::fs::write(f.path("fresh"), "broken").expect("write");
    f.app.edit_workflow("fresh".to_string());
    f.finish(None).await;
    f.assert_only_asks(id);
    std::fs::remove_file(f.path("fresh")).expect("remove");
    f.app.edit_workflow("fresh".to_string());
    f.finish(None).await;
    f.assert_only_asks(id);
    not_changed(&f);
}

#[tokio::test]
async fn view_goes_to_the_window_that_has_the_run() {
    let mut f = Fixture::new();
    let run = f.start_and_park(&approvals(&["accept"])).await;
    let id = f.app.open_workflow_window();
    f.finish(Some(id)).await;
    f.take_requests();

    let view = format!("/workflow view {run}");
    f.run(&view).await;
    f.assert_only_asks(id);
    assert_eq!(f.app.workflow_pane.selected_run, None, "the tab shows none");

    // Without a run it is the main tab.
    f.run("/workflow view").await;
    assert_eq!(f.app.take_workflow_window_request(), None);
    assert_eq!(f.app.take_workflow_tab_request(), Some(ASKED));

    // A window that shows its editor is left alone.
    within(&mut f.app, id, |app| app.workflow_side = WorkflowSide::Edit);
    f.run(&view).await;
    assert_eq!(f.app.take_workflow_window_request(), None);
    assert_eq!(f.app.take_workflow_tab_request(), Some(ASKED));
    assert_eq!(f.app.workflow_pane.selected_run, Some(run));
}

#[tokio::test]
async fn a_closed_window_gives_its_workflow_back() {
    let mut f = Fixture::new();
    f.open("flow").await;
    let before = text(&f.app).to_string();
    let id = f.app.open_workflow_window();
    within(&mut f.app, id, |app| describe(app, "mine"));
    let dropped = f.app.workflow_id();

    let closing = f.app.close_workflow_window(id);
    assert_eq!(closing, WorkflowClosing::BackInMain);
    assert_eq!(f.app.workflow_windows(), []);
    assert_eq!(f.app.workflow_id(), id);
    assert!(f.app.workflow_question().is_none());
    assert!(text(&f.app).contains("mine"));
    let document = f.app.workflow_editor.document.as_mut().expect("it");
    assert!(document.undo());
    assert_eq!(text(&f.app), before);

    assert_eq!(f.app.open_workflow_window(), id);
    assert!(![id, dropped].contains(&f.app.workflow_id()), "a new id");
}

#[tokio::test]
async fn only_a_run_that_a_person_opened_fills_the_main_tab() {
    let mut f = Fixture::new();
    f.app.sidebar.visible = false;
    let run = f.start_and_park(&approvals(&["accept"])).await;
    let id = f.app.open_workflow_window();
    // The tab finds the run in progress by itself.
    f.app.workflow_side = WorkflowSide::Run;
    f.app.note_workflow_tab_front(true);
    f.finish(None).await;
    assert_eq!(f.app.workflow_pane.selected_run.as_ref(), Some(&run));
    let closing = f.app.close_workflow_window(id);
    assert_eq!(closing, WorkflowClosing::BackInMain);
    assert_eq!(f.app.workflow_side, WorkflowSide::Run);

    let id = f.app.open_workflow_window();
    f.app.open_workflow_pane(Some(run));
    let main = f.app.workflow_id();
    let closing = f.app.close_workflow_window(id);
    assert_eq!(closing, WorkflowClosing::Closed);
    assert_eq!(f.app.workflow_id(), main);
}

/// Nobody looks at it any more, and it can be shown again at any time.
#[tokio::test]
async fn a_run_behind_the_edit_side_does_not_fill_the_main_tab() {
    let mut f = Fixture::new();
    let run = f.start_and_park(&approvals(&["accept"])).await;
    let id = f.window_with("other").await;
    let before = within(&mut f.app, id, |app| text(app).to_string());
    within(&mut f.app, id, |app| describe(app, "mine"));
    f.app.open_workflow_pane(Some(run));
    f.app.workflow_side = WorkflowSide::Run;
    f.take_requests();
    f.finish(None).await;
    assert!(!f.app.main_workflow_is_empty(), "the run is on screen");

    f.app.workflow_side = WorkflowSide::Edit;
    let closing = f.app.close_workflow_window(id);
    assert_eq!(closing, WorkflowClosing::BackInMain);
    assert_eq!(name(&f.app), Some("other"));
    assert!(text(&f.app).contains("mine"));
    let document = f.app.workflow_editor.document.as_mut().expect("it");
    assert!(document.undo());
    assert_eq!(text(&f.app), before);
}

/// Also when the tab has found the run by itself, and whichever side it shows.
#[tokio::test]
async fn a_typed_note_in_the_main_tab_is_not_replaced() {
    for side in [WorkflowSide::Run, WorkflowSide::Edit] {
        let mut f = Fixture::new();
        f.start_and_park(&approvals(&["accept"])).await;
        let id = f.window_with("other").await;
        f.take_requests();
        f.app.workflow_side = WorkflowSide::Run;
        f.app.note_workflow_tab_front(true);
        f.finish(None).await;
        assert!(f.app.workflow_pane.run.is_some());
        assert!(f.app.main_workflow_is_empty(), "nobody has opened it");
        f.app.workflow_pane.note = "looks good".to_string();
        f.app.workflow_side = side;
        let main = f.app.workflow_id();

        let closing = f.app.close_workflow_window(id);
        assert_eq!(closing, WorkflowClosing::Closed, "{side:?}");
        assert_eq!(f.app.workflow_id(), main, "{side:?}");
        assert_eq!(f.app.workflow_pane.note, "looks good", "{side:?}");
    }
}

/// Also when the window has found the run by itself.
#[tokio::test]
async fn a_typed_note_in_a_window_comes_back_with_it() {
    let mut f = Fixture::new();
    let run = f.start_and_park(&approvals(&["accept"])).await;
    // The start has opened the run in the first one.
    f.app.open_workflow_window();
    let id = f.app.open_workflow_window();
    f.finish(Some(id)).await;
    within(&mut f.app, id, |app| app.workflow_side = WorkflowSide::Run);
    f.finish(Some(id)).await;
    within(&mut f.app, id, |app| {
        assert_eq!(app.workflow_pane.selected_run.as_ref(), Some(&run));
        app.workflow_pane.note = "looks good".to_string();
    });

    let closing = f.app.close_workflow_window(id);
    assert_eq!(closing, WorkflowClosing::BackInMain);
    assert_eq!(f.app.workflow_pane.note, "looks good");
    assert_eq!(f.app.workflow_pane.selected_step(), Some("accept"));
}

#[tokio::test]
async fn a_window_with_nothing_open_is_just_closed() {
    let mut f = Fixture::new();
    let id = f.app.open_workflow_window();
    let main = f.app.workflow_id();
    let closing = f.app.close_workflow_window(id);
    assert_eq!(closing, WorkflowClosing::Closed);
    assert_eq!(f.app.workflow_id(), main);
    assert_eq!(f.app.workflow_windows(), []);
}

/// It follows the selected session there, but its work is still what it was.
#[tokio::test]
async fn work_goes_on_when_the_workflow_comes_back_in_another_folder() {
    let mut f = Fixture::new();
    let id = f.window_with("flow").await;
    let other = f.other_folder();
    f.select_new_session_in(&other);
    within(&mut f.app, id, |app| {
        describe(app, "mine");
        app.save_workflow();
    });
    let closing = f.app.close_workflow_window(id);
    assert_eq!(closing, WorkflowClosing::BackInMain);
    f.app.note_workflow_tab_front(true);
    f.finish(None).await;
    assert!(!has_changes(&f.app));
    assert!(f.on_disk("flow").contains("mine"));
    let theirs = other.join(".codemason/workflows/flow.json");
    let theirs = std::fs::read_to_string(theirs).expect("theirs");
    assert_eq!(theirs, named("flow").to_string());
    let why = f.app.edited_workflow_can_run().expect_err("another file");
    assert!(why.contains("instead of"), "{why}");
}

/// What it offers is opened from the folder of the selected session.
#[tokio::test]
async fn the_start_screen_that_comes_back_lists_the_selected_folder() {
    let mut f = Fixture::new();
    f.start_and_park(&approvals(&["accept"])).await;
    let id = f.app.open_workflow_window();
    f.take_requests();
    within(&mut f.app, id, |app| app.workflow_side = WorkflowSide::Edit);
    f.settle().await;
    let names = |app: &mut App| {
        let found = app.workflow_editor.found.iter();
        found.map(|it| it.name.clone()).collect::<Vec<_>>()
    };
    assert_eq!(within(&mut f.app, id, names), ["flow"]);

    let other = f.other_folder();
    f.select_new_session_in(&other);
    let closing = f.app.close_workflow_window(id);
    assert_eq!(closing, WorkflowClosing::BackInMain);
    assert_eq!(names(&mut f.app), [""; 0]);
    f.app.note_workflow_tab_front(true);
    f.finish(None).await;
    assert_eq!(names(&mut f.app), ["flow", "theirs"]);
}

/// A name leads to another file in the folder of the selected session.
#[tokio::test]
async fn a_file_that_the_window_was_to_open_is_not_opened_in_the_main_tab() {
    let open = Next::Open("third".to_string());
    let new = Next::New("fresh".to_string());
    for (next, how) in [
        (&open, "asks"),
        (&new, "asks"),
        (&open, "saves first"),
        (&new, "saves first"),
        (&open, "saves as answer"),
        (&open, "reads"),
        (&new, "reads"),
        (&open, "reads after discard"),
    ] {
        let what = format!("{next:?} {how}");
        let mut f = Fixture::new();
        f.save(&named("third"));
        let id = f.window_with("flow").await;
        let other = f.other_folder();
        let theirs = other.join(".codemason/workflows/third.json");
        std::fs::write(theirs, named("third").to_string()).expect("write");
        f.select_new_session_in(&other);

        let ask = |app: &mut App| match next {
            Next::Open(name) => app.edit_workflow(name.clone()),
            Next::New(name) => app.new_workflow(name.clone()),
            Next::Close | Next::CloseWindow | Next::Quit => unreachable!("not in the list"),
        };
        within(&mut f.app, id, |app| {
            describe(app, "mine");
            if how == "saves first" {
                app.save_workflow();
            }
            ask(app);
        });
        let answer = match how {
            "asks" => Some(None),
            "saves as answer" => Some(Some(Answer::Save)),
            "reads after discard" => Some(Some(Answer::Discard)),
            _ => None,
        };
        if let Some(answer) = answer {
            f.finish(Some(id)).await;
            within(&mut f.app, id, |app| {
                assert_eq!(asks_to_leave_for(app), Some(next), "{what}");
                if let Some(answer) = answer {
                    app.answer_workflow_question(answer);
                    assert!(app.workflow_editor_busy(), "{what}");
                }
            });
        }

        let closing = f.app.close_workflow_window(id);
        assert_eq!(closing, WorkflowClosing::BackInMain, "{what}");
        assert!(f.app.workflow_question().is_none(), "{what}");
        f.app.answer_workflow_question(Answer::Discard);
        f.settle().await;
        assert!(f.app.workflow_question().is_none(), "{what}");
        assert_eq!(f.app.workflow_editor.error, None, "{what}");
        assert_eq!(name(&f.app), Some("flow"), "{what}");
        assert!(text(&f.app).contains("mine"), "{what}");
        let is_saved = how.starts_with("saves");
        assert_eq!(has_changes(&f.app), !is_saved, "{what}");
        assert_eq!(f.on_disk("flow").contains("mine"), is_saved, "{what}");
        let document = f.app.workflow_editor.document.as_mut().expect("it");
        assert!(document.undo(), "{what}");
    }
}

#[tokio::test]
async fn quitting_is_still_asked_about_in_the_main_tab() {
    let mut f = Fixture::new();
    let id = f.window_with("flow").await;
    within(&mut f.app, id, |app| {
        describe(app, "mine");
        app.request_quit();
    });
    let closing = f.app.close_workflow_window(id);
    assert_eq!(closing, WorkflowClosing::BackInMain);
    assert_eq!(asks_to_leave_for(&f.app), Some(&Next::Quit));
    f.app.answer_workflow_question(Answer::Discard);
    assert!(f.app.quit_confirm_open);
}

/// It would start in the session that is selected, not in that of the window.
#[tokio::test]
async fn a_run_that_was_not_started_yet_is_not_started_in_the_main_tab() {
    for (how, is_other_folder) in [
        ("asks", false),
        ("asks", true),
        ("loads", false),
        ("is set aside", false),
        ("fails", false),
    ] {
        let mut f = Fixture::new();
        let id = f.window_with("flow").await;
        let folder = f.temp.path().to_path_buf();
        let selected = if is_other_folder {
            f.other_folder()
        } else {
            folder
        };
        assert_ne!(f.select_new_session_in(&selected), SESSION);
        within(&mut f.app, id, App::run_edited_workflow);
        if how != "loads" {
            f.finish(Some(id)).await;
            within(&mut f.app, id, |app| {
                let question = app.workflow_editor.question.as_ref();
                assert!(matches!(question, Some(Question::Start { .. })), "{how}");
            });
        }
        if how == "is set aside" {
            within(&mut f.app, id, App::request_quit);
            assert!(f.app.quit_confirm_open);
        }
        if how == "fails" {
            std::fs::remove_file(f.path("flow")).expect("remove");
            std::fs::create_dir(f.path("flow")).expect("folder");
            within(&mut f.app, id, |app| {
                app.answer_workflow_question(Answer::Start);
                assert!(app.workflow_editor_busy());
            });
        }

        let closing = f.app.close_workflow_window(id);
        assert_eq!(closing, WorkflowClosing::BackInMain, "{how}");
        if how == "is set aside" {
            f.app.quit_confirm_cancel();
        }
        f.app.answer_workflow_question(Answer::Start);
        f.settle().await;
        assert!(f.app.workflow_question().is_none(), "{how}");
        assert_eq!(
            f.app.workflow_editor.error.is_some(),
            how == "fails",
            "{how}"
        );
        assert_eq!(f.app.storage.workflow_runs(1).expect("runs").len(), 0);
        assert_eq!(name(&f.app), Some("flow"), "{how}");
    }
}

/// What it asks is about the file, wherever that is.
#[tokio::test]
async fn a_question_about_a_changed_file_comes_back_with_it() {
    for answer in [Answer::Overwrite, Answer::LoadFromDisk] {
        let mut f = Fixture::new();
        let id = f.window_with("flow").await;
        let other = f.other_folder();
        f.select_new_session_in(&other);
        let mut changed = named("flow");
        changed["description"] = "changed".into();
        f.save(&changed);
        within(&mut f.app, id, |app| {
            describe(app, "mine");
            app.save_workflow();
        });
        f.finish(Some(id)).await;
        let closing = f.app.close_workflow_window(id);
        assert_eq!(closing, WorkflowClosing::BackInMain);
        let question = f.app.workflow_editor.question.as_ref();
        assert!(matches!(question, Some(Question::Changed { .. })));
        f.app.answer_workflow_question(answer);
        f.settle().await;
        let expected = if answer == Answer::Overwrite {
            "mine"
        } else {
            "changed"
        };
        assert!(text(&f.app).contains(expected), "{answer:?}");
        assert_eq!(f.on_disk("flow"), text(&f.app), "{answer:?}");
        let theirs = other.join(".codemason/workflows/flow.json");
        let theirs = std::fs::read_to_string(theirs).expect("theirs");
        assert_eq!(theirs, named("flow").to_string(), "{answer:?}");
    }
}

/// The file that was asked for would be forgotten.
#[tokio::test]
async fn no_run_starts_while_another_file_is_opened() {
    const OPENING: &str = "Another workflow is being opened";
    let mut f = Fixture::new();
    f.window_with("flow").await;
    f.save(&named("third"));
    f.open("other").await;
    f.app.edit_workflow("third".to_string());
    f.app.run_edited_workflow();
    assert_eq!(f.app.workflow_editor.error.as_deref(), Some(OPENING));
    f.finish(None).await;
    assert_eq!(name(&f.app), Some("third"));
    assert_eq!(f.app.workflow_editor.error, None);

    // The question about a run is open, and another window has the file.
    f.app.run_edited_workflow();
    f.finish(None).await;
    f.app.edit_workflow("flow".to_string());
    f.app.answer_workflow_question(Answer::Start);
    assert_eq!(f.app.workflow_editor.error.as_deref(), Some(OPENING));
    f.finish(None).await;
    assert_eq!(f.app.workflow_editor.error, None, "that is over");
    let question = f.app.workflow_editor.question.as_ref();
    assert!(matches!(question, Some(Question::Start { .. })));
    f.app.answer_workflow_question(Answer::Start);
    f.finish(None).await;
    assert_eq!(f.app.storage.workflow_runs(9).expect("runs").len(), 1);
}

/// Nothing is opened any more, but why a save failed still counts.
#[tokio::test]
async fn the_main_tab_does_not_say_that_a_dropped_file_is_being_opened() {
    for save_fails in [false, true] {
        let mut f = Fixture::new();
        f.save(&named("third"));
        let id = f.window_with("flow").await;
        if save_fails {
            std::fs::remove_file(f.path("flow")).expect("remove");
            std::fs::create_dir(f.path("flow")).expect("folder");
            within(&mut f.app, id, App::save_workflow);
            f.finish(Some(id)).await;
        }
        within(&mut f.app, id, |app| {
            app.edit_workflow("third".to_string());
            if !save_fails {
                app.run_edited_workflow();
            }
            let error = app.workflow_editor.error.as_deref().unwrap_or_default();
            assert_eq!(error == "Another workflow is being opened", !save_fails);
        });
        let closing = f.app.close_workflow_window(id);
        assert_eq!(closing, WorkflowClosing::BackInMain);
        f.settle().await;
        assert_eq!(name(&f.app), Some("flow"));
        let error = f.app.workflow_editor.error.as_deref();
        if save_fails {
            assert!(error.is_some_and(|why| why.contains("not a regular file")));
        } else {
            assert_eq!(error, None);
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_new_file_in_a_linked_folder_is_the_same_file() {
    let mut f = Fixture::new();
    let folder = f.app.cwd_path.clone();
    let link = f.temp.path().join("link");
    std::os::unix::fs::symlink(&folder, &link).expect("link");
    for (first, second) in [(&folder, &link), (&link, &folder)] {
        f.app.session.directory.clone_from(first);
        f.app.new_workflow("fresh".to_string());
        f.finish(None).await;
        let path = |app: &App| {
            let document = app.workflow_editor.document.as_ref().expect("it");
            document.file().path.clone()
        };
        assert!(path(&f.app).starts_with(first));
        let id = f.app.open_workflow_window();
        f.settle().await;
        f.take_requests();
        f.app.session.directory.clone_from(second);
        f.app.new_workflow("fresh".to_string());
        f.finish(None).await;
        f.assert_only_asks(id);
        assert_eq!(name(&f.app), None);
        within(&mut f.app, id, |app| {
            app.close_workflow_editor();
            app.answer_workflow_question(Answer::Discard);
        });
        assert_eq!(f.app.close_workflow_window(id), WorkflowClosing::Closed);
    }
}

#[tokio::test]
async fn with_a_full_main_tab_closing_asks_about_changes() {
    for answer in [Answer::Cancel, Answer::Discard, Answer::Save] {
        let mut f = Fixture::new();
        let id = f.changed_window_beside_a_full_tab().await;
        let before = f.on_disk("flow");
        f.settle().await;
        f.take_requests();
        let closing = f.app.close_workflow_window(id);
        assert_eq!(closing, WorkflowClosing::Asks);
        f.assert_only_asks(id);
        assert!(f.app.workflow_question().is_none(), "not in the tab");
        within(&mut f.app, id, |app| {
            assert_eq!(asks_to_leave_for(app), Some(&Next::CloseWindow));
            app.answer_workflow_question(answer);
        });
        if answer == Answer::Cancel {
            within(&mut f.app, id, |app| {
                assert!(text(app).contains("mine"));
                app.save_workflow();
            });
            f.settle().await;
            assert_eq!(
                f.app.workflow_windows(),
                [id],
                "a later save closes nothing"
            );
            assert!(f.on_disk("flow").contains("mine"));
            // Nothing is left to ask.
            let closing = f.app.close_workflow_window(id);
            assert_eq!(closing, WorkflowClosing::Closed);
        } else if answer == Answer::Discard {
            assert_eq!(f.app.workflow_windows(), [], "at once");
            f.settle().await;
            assert_eq!(f.on_disk("flow"), before);
        } else {
            assert_eq!(f.app.workflow_windows(), [id], "until it is saved");
            f.wait_until_closed(id).await;
            assert!(f.on_disk("flow").contains("mine"));
        }
        assert_eq!(f.app.workflow_windows(), []);
        assert_eq!(name(&f.app), Some("other"), "{answer:?}");
    }
}

/// The question was about a window that is gone.
#[tokio::test]
async fn a_workflow_that_comes_back_is_not_asked_about_its_window() {
    for is_saving in [false, true] {
        let mut f = Fixture::new();
        let id = f.changed_window_beside_a_full_tab().await;
        let closing = f.app.close_workflow_window(id);
        assert_eq!(closing, WorkflowClosing::Asks);
        if is_saving {
            within(&mut f.app, id, |app| {
                app.answer_workflow_question(Answer::Save);
            });
        }
        f.app.close_workflow_editor();
        let closing = f.app.close_workflow_window(id);
        assert_eq!(closing, WorkflowClosing::BackInMain);
        assert!(f.app.workflow_question().is_none());
        f.settle().await;
        assert_eq!(name(&f.app), Some("flow"), "it stays open");
        assert_eq!(has_changes(&f.app), !is_saving);
    }
}

#[tokio::test]
async fn closing_waits_for_a_running_save() {
    let mut f = Fixture::new();
    let id = f.changed_window_beside_a_full_tab().await;
    within(&mut f.app, id, App::save_workflow);
    let closing = f.app.close_workflow_window(id);
    assert_eq!(closing, WorkflowClosing::Asks);
    assert_eq!(f.app.workflow_windows(), [id]);
    within(&mut f.app, id, |app| {
        assert!(app.workflow_editor_busy());
        assert!(app.workflow_question().is_none(), "nothing to ask");
    });
    f.wait_until_closed(id).await;
    assert!(f.on_disk("flow").contains("mine"));
    assert_eq!(name(&f.app), Some("other"));
}

#[tokio::test]
async fn closing_waits_for_a_start_but_not_for_an_action() {
    let mut f = Fixture::new();
    let id = f.window_with("flow").await;
    f.open("other").await;
    within(&mut f.app, id, App::run_edited_workflow);
    f.finish(Some(id)).await;
    within(&mut f.app, id, |app| {
        app.answer_workflow_question(Answer::Start);
    });
    let closing = f.app.close_workflow_window(id);
    assert_eq!(closing, WorkflowClosing::Asks);
    f.wait_until_closed(id).await;
    let runs = f.app.storage.workflow_runs(1).expect("runs");
    let session = runs.first().expect("a run").run_session_id.clone();
    let viewer = |f: &Fixture| Some(f.app.workflow_runs.get(&session)?.viewer.clone());
    assert_eq!(viewer(&f).as_deref(), Some(SESSION), "it asks there");

    f.pump("the run waits", |app| {
        workflow_support::slash_support::all_messages(app).contains("**waiting**")
    })
    .await;
    let main = f.app.workflow_id();
    let run = f.newest_run();
    f.app.open_workflow_pane(Some(run));
    f.finish(None).await;
    assert_eq!(f.app.open_workflow_window(), main);
    f.open("third").await;
    f.app.workflow_runs.clear();
    within(&mut f.app, main, |app| {
        app.request_workflow_action(WorkflowPaneAction::Approve {
            step: "accept".to_string(),
            attempt: 1,
            note: String::new(),
        });
        assert!(app.workflow_action_running());
    });
    let closing = f.app.close_workflow_window(main);
    assert_eq!(closing, WorkflowClosing::Closed);
    f.settle().await;
    assert_eq!(viewer(&f).as_deref(), Some(SESSION), "it is followed");
}

#[tokio::test]
async fn a_failed_save_keeps_the_window() {
    let mut f = Fixture::new();
    let id = f.changed_window_beside_a_full_tab().await;
    // Something that cannot be replaced has the name.
    let file = f.on_disk("flow");
    std::fs::remove_file(f.path("flow")).expect("remove");
    std::fs::create_dir(f.path("flow")).expect("folder");
    within(&mut f.app, id, App::save_workflow);
    let closing = f.app.close_workflow_window(id);
    assert_eq!(closing, WorkflowClosing::Asks);
    f.settle().await;
    within(&mut f.app, id, |app| {
        let error = app.workflow_editor.error.as_deref().unwrap_or_default();
        assert!(error.contains("not a regular file"), "{error}");
        assert!(text(app).contains("mine") && has_changes(app));
    });
    std::fs::remove_dir(f.path("flow")).expect("remove");

    // It has changed on disk: the question comes up in the window, and closing
    // goes on only after `Overwrite`.
    std::fs::write(f.path("flow"), "theirs").expect("write");
    within(&mut f.app, id, App::save_workflow);
    let closing = f.app.close_workflow_window(id);
    assert_eq!(closing, WorkflowClosing::Asks);
    f.settle().await;
    let asks_about_file = |app: &mut App| {
        let question = app.workflow_editor.question.as_ref();
        assert!(matches!(question, Some(Question::Changed { .. })));
    };
    within(&mut f.app, id, |app| {
        asks_about_file(app);
        app.answer_workflow_question(Answer::Cancel);
    });
    std::fs::write(f.path("flow"), &file).expect("write");
    within(&mut f.app, id, App::save_workflow);
    f.settle().await;
    assert_eq!(f.app.workflow_windows(), [id], "closing was given up");
    assert!(f.on_disk("flow").contains("mine"));

    std::fs::write(f.path("flow"), "theirs").expect("write");
    within(&mut f.app, id, |app| {
        describe(app, "again");
        app.save_workflow();
    });
    let closing = f.app.close_workflow_window(id);
    assert_eq!(closing, WorkflowClosing::Asks);
    f.settle().await;
    within(&mut f.app, id, |app| {
        asks_about_file(app);
        app.answer_workflow_question(Answer::Overwrite);
    });
    f.wait_until_closed(id).await;
    assert!(f.on_disk("flow").contains("again"));
}
