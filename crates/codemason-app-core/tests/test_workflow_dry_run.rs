//! The dry run of the open workflow: what starts and ends it, what is selected
//! in it, and that nothing else changes meanwhile.
#![allow(unsafe_code)]
#![cfg(test)]
// The env lock is held across the async test bodies on purpose.
#![allow(clippy::await_holding_lock)]
// The fixture owns the lock guard, so its futures stay on the test thread.
#![allow(clippy::future_not_send)]
// `assert!(x.is_empty())` is clearer than `assert_eq!(x, [])` in these tests.
#![allow(clippy::assert_is_empty)]

use std::path::PathBuf;

use codemason_app_core::app::App;
use codemason_app_core::app::workflow_editor::{Answer, Question};
use codemason_app_core::workflow_dry_run::{DryRunView, Shown};
use codemason_app_core::workflow_editor::{
    Document, Edit, Field, Input, Named, Owner, Selection, StepKind, Unfinished,
};
use codemason_workflow::{DryEnd, Exit, Step};
use serde_json::{Value, json};

#[path = "workflow_support/windows.rs"]
mod windows;
#[path = "workflow_support/mod.rs"]
mod workflow_support;

use windows::{describe, name, text, within};
use workflow_support::{Fixture, approvals, flow};

use Exit::{Approved, Confirmed, Contradicted, Done, Failed};

impl Fixture {
    fn path(&self, name: &str) -> PathBuf {
        let dir = self.temp.path().join(".codemason/workflows");
        dir.join(format!("{name}.json"))
    }

    fn on_disk(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).expect("file")
    }

    /// Opens `workflow`, which is named `flow`.
    async fn open_this(&mut self, workflow: &Value) {
        self.save(workflow);
        self.app.edit_workflow("flow".to_string());
        self.finish(None).await;
        assert_eq!(self.app.workflow_editor.error, None);
        assert_eq!(name(&self.app), Some("flow"));
    }

    /// Opens `workflow` and starts its dry run.
    async fn dry_run_of(&mut self, workflow: &Value) {
        self.open_this(workflow).await;
        self.app.start_workflow_dry_run();
        assert_eq!(self.app.workflow_editor.error, None);
        assert!(is_dry(&self.app));
    }
}

/// `build`, a check of it that can repeat it, then `accept`.
fn review_loop() -> Value {
    let mut workflow = flow(
        json!({
            "build": {
                "type": "agent", "role": "builder", "prompt": "Build {{inputs.goal}}",
            },
            "review": {
                "type": "check", "role": "builder",
                "prompt": "Review {{steps.build.output}}",
                "repeat": { "from": "build", "max_attempts": 3 },
            },
            "accept": { "type": "approval", "message": "Fine?" },
        }),
        json!([
            { "from": "build", "on": "done", "to": "review" },
            { "from": "review", "on": "confirmed", "to": "accept" },
        ]),
    );
    workflow["inputs"] = json!({
        "goal": { "required": true },
        "note": {},
        "tone": { "default": "calm" },
    });
    workflow
}

fn document(app: &App) -> &Document {
    let document = app.workflow_editor.document.as_ref();
    document.expect("a document is open")
}

fn is_dry(app: &App) -> bool {
    document(app).dry_run().is_some()
}

fn dry(app: &App) -> &DryRunView {
    document(app).dry_run().expect("a dry run")
}

/// Changes the dry run, and returns what `change` does.
fn change<R>(app: &mut App, change: impl FnOnce(&mut DryRunView) -> R) -> R {
    let mut result = None;
    app.change_workflow_dry_run(|dry| result = Some(change(dry)));
    result.expect("a dry run that can be changed")
}

/// Selects each step and chooses its result.
fn walk(app: &mut App, results: &[(&str, Exit)]) {
    for (step, exit) in results {
        let is_chosen = change(app, |dry| {
            dry.select_step(step);
            dry.choose(*exit)
        });
        assert!(is_chosen, "{step}: {exit:?}");
    }
}

fn step(id: &str) -> Shown {
    Shown::Step(id.to_string())
}

fn goal(app: &App) -> Option<String> {
    document(app).dry_run_inputs().remove("goal")
}

fn edit(app: &mut App, edit: &Edit) {
    assert!(app.change_workflow(|document| document.edit(edit, None)));
}

fn error(app: &App) -> &str {
    app.workflow_editor.error.as_deref().unwrap_or("")
}

#[tokio::test]
async fn starts_with_unsaved_changes() {
    let mut f = Fixture::new();
    f.open_this(&approvals(&["accept"])).await;
    assert!(
        f.app
            .change_workflow(|document| document.add_step(StepKind::Approval))
    );
    let before = document(&f.app);
    let why = before.can_run().expect_err("not saved");
    assert_eq!(why, "Save the changes first");
    assert_eq!(before.can_dry_run(), Ok(()));
    let selection = before.selection().clone();

    f.app.workflow_editor.error = Some("of before".to_string());
    f.app.start_workflow_dry_run();
    assert_eq!(error(&f.app), "of before");
    assert!(dry(&f.app).workflow().steps.contains_key("approval-1"));
    assert_eq!(dry(&f.app).run().open_steps(), ["accept", "approval-1"]);
    assert_eq!(dry(&f.app).shown(), Some(&step("accept")));
    assert_eq!(document(&f.app).selection(), &selection);
}

#[tokio::test]
async fn refused_with_an_error_or_an_unfinished_field() {
    let mut f = Fixture::new();
    f.app.start_workflow_dry_run();
    assert!(f.app.workflow_editor.document.is_none(), "nothing is open");

    f.open_this(&approvals(&["accept"])).await;
    let field = Field {
        owner: Owner::Step("accept".to_string()),
        name: "Timeout".to_string(),
    };
    let bad = Unfinished {
        text: "12x".to_string(),
        why: "not a number".to_string(),
    };
    f.app.change_workflow(|document| {
        document.set_unfinished(&field, Some(bad));
        Ok(())
    });
    let assert_refused = |app: &mut App, what: &str| {
        let why = document(app).can_run().expect_err("it cannot run");
        assert!(why.contains(what), "{why}");
        assert_eq!(document(app).can_dry_run(), Err(why.clone()));
        app.start_workflow_dry_run();
        assert_eq!(error(app), why);
        assert!(!is_dry(app));
    };
    assert_refused(&mut f.app, "finish `Timeout` first");

    f.app.change_workflow(|document| {
        document.set_unfinished(&field, None);
        Ok(())
    });
    let message = "{{inputs.gone}}".to_string();
    let broken = Edit::SetStep {
        id: "accept".to_string(),
        step: Step::Approval { message },
    };
    edit(&mut f.app, &broken);
    assert_refused(&mut f.app, "Fix `accept` first");
}

#[tokio::test]
async fn a_typed_name_is_used_first() {
    let mut f = Fixture::new();
    f.open_this(&approvals(&["accept", "release"])).await;
    let type_id = |app: &mut App, to: &str| {
        let named = Named::Step("accept".to_string());
        app.change_workflow(|document| {
            document.type_name(named, to.to_string());
            Ok(())
        });
    };
    type_id(&mut f.app, "release");
    f.app.start_workflow_dry_run();
    assert!(!is_dry(&f.app), "the name is taken");
    assert!(error(&f.app).contains("finish `Id` first"));

    type_id(&mut f.app, "agree");
    f.app.start_workflow_dry_run();
    assert_eq!(error(&f.app), "");
    assert_eq!(dry(&f.app).run().open_steps(), ["agree", "release"]);
    assert!(document(&f.app).workflow().steps.contains_key("agree"));
}

/// The file cannot take any name then, so the reason is not one of the field.
#[tokio::test]
async fn a_name_that_the_file_refuses_starts_nothing() {
    let mut f = Fixture::new();
    let text = approvals(&["accept"]).to_string();
    let twice = r#"{"layout":{"accept":[0,0],"accept":[1,1]},"#;
    std::fs::write(f.path("flow"), text.replacen('{', twice, 1)).expect("write");
    f.app.edit_workflow("flow".to_string());
    f.finish(None).await;
    f.app.change_workflow(|document| {
        let named = Named::Step("accept".to_string());
        document.type_name(named, "agree".to_string());
        Ok(())
    });
    f.app.start_workflow_dry_run();
    assert!(!is_dry(&f.app));
    let refused = f.app.workflow_editor.refused.as_deref().unwrap_or("");
    assert!(refused.contains("`Arrange` repairs it"), "{refused}");
}

#[tokio::test]
async fn nothing_can_be_edited_meanwhile() {
    let mut f = Fixture::new();
    f.open_this(&approvals(&["accept"])).await;
    let before = text(&f.app).to_string();
    describe(&mut f.app, "mine");
    let mine = text(&f.app).to_string();
    f.app.start_workflow_dry_run();

    let app = &mut f.app;
    assert!(!app.change_workflow(|document| document.add_step(StepKind::Command)));
    assert!(!app.change_workflow(|document| {
        document.undo();
        Ok(())
    }));
    assert!(!app.change_workflow(|document| {
        document.select(Selection::Step("accept".to_string()));
        Ok(())
    }));
    assert_eq!(text(app), mine);
    assert_eq!(document(app).selection(), &Selection::Workflow);

    // Starting again keeps the one that is open.
    walk(app, &[("accept", Approved)]);
    app.start_workflow_dry_run();
    assert_eq!(dry(app).run().choices().len(), 1);

    app.close_workflow_dry_run();
    assert!(!is_dry(app));
    assert_eq!(text(app), mine);
    assert!(app.change_workflow(|document| {
        assert!(document.undo());
        Ok(())
    }));
    assert_eq!(text(app), before);
}

#[tokio::test]
async fn choosing_selects_the_next_open_step() {
    let mut f = Fixture::new();
    f.dry_run_of(&review_loop()).await;
    let app = &mut f.app;
    assert_eq!(dry(app).shown(), Some(&step("build")));
    assert!(!change(app, |dry| dry.choose(Approved)), "not its exit");
    assert_eq!(dry(app).shown(), Some(&step("build")));
    assert!(change(app, |dry| dry.choose(Done)));
    assert_eq!(dry(app).shown_step(), Some("review"));

    // What has no buttons takes no result.
    for shown in [Shown::Choice(0), step("accept")] {
        change(app, |dry| dry.select(shown.clone()));
        assert_eq!(dry(app).shown(), Some(&shown));
        assert!(!change(app, |dry| dry.choose(Approved)));
        assert!(!change(app, |dry| dry.choose(Done)));
        assert_eq!(dry(app).shown(), Some(&shown));
    }
    assert_eq!(dry(app).run().choices().len(), 1);

    walk(app, &[("review", Confirmed), ("accept", Approved)]);
    assert_eq!(dry(app).run().end(), Some(DryEnd::Completed));
    assert_eq!(dry(app).shown(), None);
    assert_eq!(dry(app).shown_step(), None);
    assert!(!change(app, |dry| dry.choose(Done)));
    change(app, |dry| dry.select_step("review"));
    assert_eq!(dry(app).shown(), Some(&Shown::Choice(1)));

    change(app, DryRunView::restart);
    assert_eq!(dry(app).run().choices(), []);
    assert_eq!(dry(app).shown(), Some(&step("build")));
}

#[tokio::test]
async fn of_two_open_steps_the_first_is_selected() {
    let mut f = Fixture::new();
    f.dry_run_of(&approvals(&["a", "b", "c"])).await;
    let app = &mut f.app;
    assert_eq!(dry(app).path(), [step("a"), step("b"), step("c")]);
    walk(app, &[("b", Approved)]);
    assert_eq!(dry(app).shown(), Some(&step("a")));
    walk(app, &[("a", Approved)]);
    assert_eq!(dry(app).shown(), Some(&step("c")));
}

#[tokio::test]
async fn the_path_holds_a_step_once_per_attempt() {
    let mut f = Fixture::new();
    f.dry_run_of(&review_loop()).await;
    let app = &mut f.app;
    walk(app, &[("build", Done), ("review", Contradicted)]);
    let path = dry(app).path();
    assert_eq!(path, [Shown::Choice(0), Shown::Choice(1), step("build")]);
    let steps = path.into_iter().map(|row| {
        change(app, |dry| {
            dry.select(row);
            dry.shown_step().map(str::to_string)
        })
    });
    let steps: Vec<_> = steps.flatten().collect();
    assert_eq!(steps, ["build", "review", "build"]);

    // The first `build` has its result, although `build` is open again.
    change(app, |dry| dry.select(Shown::Choice(0)));
    assert!(!change(app, |dry| dry.choose(Failed)));
    change(app, |dry| dry.select_step("build"));
    assert_eq!(dry(app).shown(), Some(&step("build")), "the open one");
    change(app, |dry| dry.select_step("review"));
    assert_eq!(dry(app).shown(), Some(&Shown::Choice(1)));
    change(app, |dry| dry.select_step("accept"));
    assert_eq!(dry(app).shown(), Some(&step("accept")), "it has not run");

    walk(app, &[("build", Done), ("review", Contradicted)]);
    change(app, |dry| dry.select_step("review"));
    assert_eq!(dry(app).shown(), Some(&Shown::Choice(3)), "the last one");
}

#[tokio::test]
async fn what_does_not_exist_is_not_selected() {
    let mut f = Fixture::new();
    f.dry_run_of(&review_loop()).await;
    let app = &mut f.app;
    change(app, |dry| {
        dry.select_step("gone");
        dry.select(step("gone"));
        dry.select(Shown::Choice(0));
    });
    assert_eq!(dry(app).shown(), Some(&step("build")));
}

#[tokio::test]
async fn back_goes_to_the_step_that_was_chosen_for() {
    let mut f = Fixture::new();
    f.dry_run_of(&approvals(&["a", "b"])).await;
    let app = &mut f.app;
    assert!(!change(app, DryRunView::back), "nothing to take back");
    assert_eq!(dry(app).shown(), Some(&step("a")));

    walk(app, &[("b", Approved), ("a", Approved)]);
    assert_eq!(dry(app).shown(), None, "the end");
    assert!(change(app, DryRunView::back));
    assert_eq!(dry(app).shown(), Some(&step("a")));
    assert!(change(app, DryRunView::back));
    assert_eq!(dry(app).shown(), Some(&step("b")), "not the first one");
    assert_eq!(dry(app).run().open_steps(), ["a", "b"]);
    assert!(!change(app, DryRunView::back));
}

#[tokio::test]
async fn inputs_outlive_an_edit() {
    let mut f = Fixture::new();
    f.dry_run_of(&review_loop()).await;
    let before = text(&f.app).to_string();
    let app = &mut f.app;
    assert_eq!(goal(app), None);
    app.set_dry_run_input("goal", "ship".to_string());
    app.set_dry_run_input("tone", "loud".to_string());
    app.set_dry_run_input("gone", "x".to_string());
    let inputs = document(app).dry_run_inputs();
    let inputs: Vec<_> = inputs.iter().map(|(k, v)| (&**k, &**v)).collect();
    assert_eq!(inputs, [("goal", "ship"), ("tone", "loud")]);
    app.close_workflow_dry_run();
    assert_eq!(text(app), before, "they are not in the file");
    assert!(!document(app).is_unsaved() && !document(app).can_undo());

    // A real run does not get them.
    app.run_edited_workflow();
    f.finish(None).await;
    let Some(Question::Start { inputs, .. }) = &f.app.workflow_editor.question else {
        panic!("not asked: {:?}", f.app.workflow_editor.question);
    };
    assert_eq!(inputs.get("goal"), None);
    assert_eq!(inputs.get("tone").map(String::as_str), Some("calm"));
    let app = &mut f.app;
    app.answer_workflow_question(Answer::Cancel);

    describe(app, "mine");
    app.start_workflow_dry_run();
    assert_eq!(goal(app).as_deref(), Some("ship"));
    app.close_workflow_dry_run();
}

#[tokio::test]
async fn a_value_follows_its_input_and_goes_with_it() {
    let mut f = Fixture::new();
    f.dry_run_of(&review_loop()).await;
    let app = &mut f.app;
    app.set_dry_run_input("goal", "ship".to_string());
    app.close_workflow_dry_run();

    let rename = Edit::RenameInput {
        from: "goal".to_string(),
        to: "aim".to_string(),
    };
    edit(app, &rename);
    let inputs = document(app).dry_run_inputs();
    assert_eq!(inputs.get("aim").map(String::as_str), Some("ship"));
    app.change_workflow(|document| {
        assert!(document.undo());
        Ok(())
    });
    assert_eq!(goal(app).as_deref(), Some("ship"));

    let name = "goal".to_string();
    edit(app, &Edit::DeleteInput { name: name.clone() });
    assert_eq!(goal(app), None);
    let input = Input {
        required: true,
        default: None,
    };
    edit(app, &Edit::SetInput { name, input });
    assert_eq!(goal(app), None, "another input of the same name");
}

#[tokio::test]
async fn questions_come_first() {
    let mut f = Fixture::new();
    f.open_this(&review_loop()).await;
    describe(&mut f.app, "mine");
    let mine = text(&f.app).to_string();
    f.app.start_workflow_dry_run();
    walk(&mut f.app, &[("build", Done)]);
    let path = dry(&f.app).path();

    f.app.request_quit();
    let question = &f.app.workflow_editor.question;
    assert!(matches!(question, Some(Question::Unsaved(_))));
    let app = &mut f.app;
    app.change_workflow_dry_run(|_| panic!("a question is open"));
    app.set_dry_run_input("goal", "x".to_string());
    app.close_workflow_dry_run();
    assert_eq!(dry(app).path(), path);
    assert_eq!(goal(app), None);
    app.answer_workflow_question(Answer::Cancel);
    assert_eq!(dry(app).path(), path, "as it was");

    app.request_quit();
    app.answer_workflow_question(Answer::Save);
    f.finish(None).await;
    assert_eq!(f.on_disk("flow"), mine);
    assert!(f.app.quit_confirm_open);
    f.app.quit_confirm_cancel();
    assert_eq!(dry(&f.app).path(), path);
}

#[tokio::test]
async fn a_question_keeps_a_dry_run_from_starting() {
    let mut f = Fixture::new();
    f.open_this(&approvals(&["a"])).await;
    describe(&mut f.app, "mine");
    f.app.close_workflow_editor();
    assert!(f.app.workflow_question().is_some());
    f.app.start_workflow_dry_run();
    assert!(!is_dry(&f.app));
    assert_eq!(error(&f.app), "");
}

#[tokio::test]
async fn loading_from_disk_ends_it() {
    let mut f = Fixture::new();
    f.open_this(&approvals(&["a", "b"])).await;
    describe(&mut f.app, "mine");
    f.app.start_workflow_dry_run();
    let theirs = approvals(&["other"]).to_string();
    std::fs::write(f.path("flow"), &theirs).expect("write");
    f.app.request_quit();
    f.app.answer_workflow_question(Answer::Save);
    f.finish(None).await;
    let question = &f.app.workflow_editor.question;
    assert!(matches!(question, Some(Question::Changed { .. })));
    assert!(is_dry(&f.app), "not before it is answered");
    f.app.answer_workflow_question(Answer::LoadFromDisk);
    assert_eq!(text(&f.app), theirs);
    assert!(!is_dry(&f.app));
}

#[tokio::test]
async fn leaving_ends_it() {
    let mut f = Fixture::new();
    f.save(&windows::named("other"));
    f.dry_run_of(&approvals(&["a", "b"])).await;
    walk(&mut f.app, &[("a", Approved)]);
    f.app.close_workflow_editor();
    assert!(f.app.workflow_question().is_none());
    assert_eq!(name(&f.app), None);

    f.dry_run_of(&approvals(&["a", "b"])).await;
    assert_eq!(dry(&f.app).run().choices(), []);
    f.app.edit_workflow("other".to_string());
    assert!(f.app.workflow_question().is_none());
    f.finish(None).await;
    assert_eq!(name(&f.app), Some("other"));
    assert!(!is_dry(&f.app));
}

#[tokio::test]
async fn nothing_is_written() {
    let mut f = Fixture::new();
    f.open_this(&review_loop()).await;
    // Only an unsaved text can be told from one that was written.
    describe(&mut f.app, "mine");
    assert!(document(&f.app).is_unsaved());
    let file = f.on_disk("flow");
    let sessions = |f: &Fixture| f.app.storage.list_sessions().expect("sessions").len();
    let before = sessions(&f);
    f.app.start_workflow_dry_run();
    f.app.set_dry_run_input("goal", "ship".to_string());
    let results = [("build", Done), ("review", Confirmed), ("accept", Approved)];
    walk(&mut f.app, &results);
    assert_eq!(dry(&f.app).run().end(), Some(DryEnd::Completed));
    f.settle().await;
    assert_eq!(f.on_disk("flow"), file);
    assert!(f.app.storage.workflow_runs(10).expect("runs").is_empty());
    assert_eq!(sessions(&f), before);
}

#[tokio::test]
async fn each_workflow_has_its_own() {
    let mut f = Fixture::new();
    f.dry_run_of(&approvals(&["a", "b"])).await;
    walk(&mut f.app, &[("a", Approved)]);
    let id = f.app.open_workflow_window();
    f.open("two").await;
    assert!(!is_dry(&f.app));
    f.app.start_workflow_dry_run();
    assert_eq!(dry(&f.app).path(), [step("accept")]);

    within(&mut f.app, id, |app| {
        assert_eq!(dry(app).path(), [Shown::Choice(0), step("b")]);
        app.close_workflow_dry_run();
        assert!(!is_dry(app));
    });
    assert!(is_dry(&f.app));
}

#[tokio::test]
async fn a_save_meanwhile_keeps_the_path() {
    let mut f = Fixture::new();
    f.open_this(&approvals(&["a", "b", "c"])).await;
    describe(&mut f.app, "mine");
    let mine = text(&f.app).to_string();
    assert_ne!(f.on_disk("flow"), mine);
    f.app.start_workflow_dry_run();
    walk(&mut f.app, &[("a", Approved)]);
    change(&mut f.app, |dry| dry.select(Shown::Choice(0)));
    let path = dry(&f.app).path();

    f.app.save_workflow();
    f.finish(None).await;
    assert_eq!(error(&f.app), "");
    assert_eq!(f.on_disk("flow"), mine);
    assert_eq!(dry(&f.app).path(), path);
    assert_eq!(dry(&f.app).shown(), Some(&Shown::Choice(0)));
}

#[tokio::test]
async fn another_error_stays_when_it_starts() {
    let mut f = Fixture::new();
    f.open_this(&approvals(&["accept"])).await;
    let app = &mut f.app;
    app.workflow_editor.error = Some("The disk is full".to_string());
    app.start_workflow_dry_run();
    assert!(is_dry(app));
    assert_eq!(error(app), "The disk is full");
    app.close_workflow_dry_run();

    // Why an earlier one was refused is over.
    let field = Field {
        owner: Owner::Step("accept".to_string()),
        name: "Timeout".to_string(),
    };
    let set = |app: &mut App, unfinished| {
        app.change_workflow(|document| {
            document.set_unfinished(&field, unfinished);
            Ok(())
        });
    };
    let bad = Unfinished {
        text: "12x".to_string(),
        why: "not a number".to_string(),
    };
    set(app, Some(bad));
    app.start_workflow_dry_run();
    assert!(!is_dry(app));
    assert!(error(app).contains("`Timeout`"), "{}", error(app));
    set(app, None);
    app.start_workflow_dry_run();
    assert!(is_dry(app));
    assert_eq!(error(app), "");
}

#[tokio::test]
async fn no_run_is_prepared_meanwhile() {
    let mut f = Fixture::new();
    f.dry_run_of(&approvals(&["a"])).await;
    f.app.workflow_editor.error = Some("The disk is full".to_string());
    f.app.run_edited_workflow();
    assert!(!f.app.workflow_editor_busy());
    f.finish(None).await;
    assert!(f.app.workflow_editor.question.is_none());
    assert!(is_dry(&f.app));
    assert_eq!(error(&f.app), "The disk is full");

    f.app.close_workflow_dry_run();
    f.app.run_edited_workflow();
    f.finish(None).await;
    let question = &f.app.workflow_editor.question;
    assert!(matches!(question, Some(Question::Start { .. })));
}

/// The question whether to run would come up over the dry run.
#[tokio::test]
async fn does_not_start_while_a_run_is_prepared() {
    let mut f = Fixture::new();
    f.open_this(&approvals(&["a"])).await;
    assert_eq!(f.app.edited_workflow_can_dry_run(), Ok(()));
    f.app.run_edited_workflow();
    let why = f.app.edited_workflow_can_dry_run().expect_err("it loads");
    f.app.start_workflow_dry_run();
    assert!(!is_dry(&f.app));
    assert_eq!(error(&f.app), why);

    f.finish(None).await;
    let question = &f.app.workflow_editor.question;
    assert!(matches!(question, Some(Question::Start { .. })));
    assert_eq!(error(&f.app), "", "that is over");
    f.app.answer_workflow_question(Answer::Cancel);
    f.app.start_workflow_dry_run();
    assert!(is_dry(&f.app));
}

/// The results in the run that the selection shows.
fn shown_results(app: &App) -> Vec<(&str, Exit)> {
    let choices = dry(app).shown_run().choices().iter();
    choices.map(|it| (it.step.as_str(), it.exit)).collect()
}

#[tokio::test]
async fn an_earlier_choice_shows_the_run_of_then() {
    let mut f = Fixture::new();
    f.dry_run_of(&review_loop()).await;
    let app = &mut f.app;
    let results = [("build", Done), ("review", Contradicted), ("build", Done)];
    walk(app, &results);
    assert_eq!(shown_results(app), results);
    for (index, _) in results.iter().enumerate() {
        change(app, |dry| dry.select(Shown::Choice(index)));
        assert_eq!(shown_results(app), results[..index]);
        assert_eq!(dry(app).run().choices().len(), 3, "the path is whole");
    }
    // What does not exist changes nothing.
    change(app, |dry| dry.select(Shown::Choice(9)));
    assert_eq!(shown_results(app), results[..2]);
    change(app, |dry| dry.select(step("build")));
    assert_eq!(shown_results(app), results);

    change(app, |dry| dry.select(Shown::Choice(0)));
    assert!(change(app, DryRunView::back));
    assert_eq!(shown_results(app), results[..2]);

    change(app, |dry| dry.select(Shown::Choice(1)));
    walk(app, &[("build", Failed)]);
    let other = [("build", Done), ("review", Contradicted), ("build", Failed)];
    assert_eq!(shown_results(app), other, "after a new choice");

    change(app, |dry| dry.select(Shown::Choice(1)));
    change(app, DryRunView::restart);
    assert_eq!(shown_results(app), []);
}
