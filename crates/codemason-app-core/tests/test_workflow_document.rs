//! The open document of the workflow editor: its text, undo, selection and
//! problems. No files are read or written.

use std::path::PathBuf;

use codemason_agent::workflow::{Scope, WorkflowFile};
use codemason_app_core::workflow_editor::{Document, Selection, StepKind};
use codemason_workflow::{
    COLUMN, Edit, EditError, Exit, Issue, Link, ROW, Role, Severity, Step, Workflow, new_text,
};

/// Two linked commands without positions, written in an unusual way.
const PLAIN: &str = r#"{ "name": "flow", "version": 1,
  "steps": { "b": {"type":"command", "run":"make test"},
             "a": {"run":"make", "type":"command"} },
  "links": [ {"from":"a","on":"done","to":"b"} ] }
"#;

fn file() -> WorkflowFile {
    WorkflowFile {
        name: "flow".to_string(),
        path: PathBuf::from("/project/.codemason/workflows/flow.json"),
        scope: Scope::Project,
    }
}

fn agents() -> Vec<String> {
    vec!["general".to_string()]
}

fn open(text: &str) -> Document {
    Document::open(file(), text.to_string(), agents()).expect("test workflow parses")
}

fn describe(text: &str) -> Edit {
    Edit::SetDescription(text.to_string())
}

fn command(run: &str) -> Step {
    Step::Command {
        run: run.to_string(),
        timeout_secs: None,
    }
}

fn set_run(id: &str, run: &str) -> Edit {
    Edit::SetStep {
        id: id.to_string(),
        step: command(run),
    }
}

fn delete(id: &str) -> Edit {
    Edit::DeleteStep { id: id.to_string() }
}

fn rename(from: &str, to: &str) -> Edit {
    Edit::RenameStep {
        from: from.to_string(),
        to: to.to_string(),
    }
}

fn step(id: &str) -> Selection {
    Selection::Step(id.to_string())
}

fn link(from: &str, to: &str) -> Link {
    Link {
        from: from.to_string(),
        on: Exit::Done,
        to: to.to_string(),
    }
}

fn errors(document: &Document) -> Vec<&Issue> {
    let issues = document.issues().iter();
    issues.filter(|i| i.severity == Severity::Error).collect()
}

/// The text, and all that is worked out from it, belong together.
fn assert_consistent(document: &Document) {
    let fresh = open(document.text());
    assert_eq!(document.workflow(), fresh.workflow());
    assert_eq!(document.graph(), fresh.graph());
    assert_eq!(document.issues(), fresh.issues());
}

#[test]
fn undo_restores_the_exact_text() {
    let mut document = open(PLAIN);
    let mut texts = vec![document.text().to_string()];
    let edits = [
        describe("d"),
        rename("a", "first"),
        Edit::MoveSteps([("b".to_string(), [5.0, 6.0])].into()),
        delete("b"),
    ];
    for edit in &edits {
        document.edit(edit, None).unwrap();
        assert_consistent(&document);
        texts.push(document.text().to_string());
    }
    for text in texts.iter().rev().skip(1) {
        assert!(document.undo());
        assert_eq!(document.text(), text);
        assert_consistent(&document);
    }
    assert!(!document.undo());
    assert_eq!(document.text(), PLAIN);
    for text in &texts[1..] {
        assert!(document.redo());
        assert_eq!(document.text(), text);
        assert_consistent(&document);
    }
    assert!(!document.redo());
}

#[test]
fn undo_keeps_the_latest_200_steps() {
    let mut document = open(PLAIN);
    for n in 0..=200 {
        document.edit(&describe(&format!("d{n}")), None).unwrap();
    }
    let undone = std::iter::from_fn(|| document.undo().then_some(())).count();
    assert_eq!(undone, 200);
    assert_eq!(document.workflow().description, "d0");
}

#[test]
fn typing_in_one_field_is_one_step() {
    let mut document = open(PLAIN);
    for text in ["h", "hi", "hi!"] {
        document.edit(&describe(text), Some("description")).unwrap();
    }
    assert!(document.undo());
    assert_eq!(document.text(), PLAIN);
    assert!(!document.undo());
    assert!(document.redo());
    assert_eq!(document.workflow().description, "hi!");
}

#[test]
fn another_field_starts_a_new_step() {
    let mut document = open(PLAIN);
    document.edit(&describe("d"), Some("description")).unwrap();
    document.edit(&set_run("a", "x"), Some("run")).unwrap();
    // The same name in the settings of another step is another field.
    document.select(step("b"));
    document.edit(&set_run("b", "y"), Some("run")).unwrap();
    document.end_typing();
    document.edit(&set_run("b", "z"), Some("run")).unwrap();
    // Neither an edit without a field nor an undo is part of the typing.
    document
        .edit(&Edit::DeleteLink(link("a", "b")), None)
        .unwrap();
    document.edit(&set_run("b", "zz"), Some("run")).unwrap();
    let undone = std::iter::from_fn(|| document.undo().then_some(())).count();
    assert_eq!(undone, 6);

    document.redo();
    document.edit(&describe("e"), Some("description")).unwrap();
    assert!(document.undo());
    assert_eq!(document.workflow().description, "d");
}

#[test]
fn undo_and_redo_end_typing() {
    let field = Some("description");
    let mut document = open(PLAIN);
    document.edit(&describe("one"), field).unwrap();
    document.undo();
    document.edit(&describe("two"), field).unwrap();
    assert!(document.undo(), "typing on after an undo is a new step");
    assert_eq!(document.text(), PLAIN);
    document.redo();
    document.edit(&describe("three"), field).unwrap();
    document.undo();
    assert_eq!(document.workflow().description, "two");
}

#[test]
fn typing_that_ends_where_it_began_leaves_no_step() {
    let mut document = open(PLAIN);
    document.edit(&set_run("a", "makes"), Some("run")).unwrap();
    document.edit(&set_run("a", "make"), Some("run")).unwrap();
    assert_eq!(document.text(), PLAIN);
    assert!(!document.undo());
    // Typing on is a step again.
    document.edit(&set_run("a", "maker"), Some("run")).unwrap();
    assert!(document.undo());
    assert_eq!(document.text(), PLAIN);
}

#[test]
fn edit_after_undo_clears_redo() {
    let mut document = open(PLAIN);
    document.edit(&describe("one"), None).unwrap();
    document.undo();
    // An edit that changes nothing is not a step.
    document.edit(&describe(""), None).unwrap();
    assert!(document.redo());
    document.undo();
    document.edit(&describe("two"), None).unwrap();
    assert!(!document.redo());
    assert_eq!(document.workflow().description, "two");
}

#[test]
fn undo_goes_back_past_a_save() {
    let mut document = open(PLAIN);
    document
        .edit(&describe("one"), Some("description"))
        .unwrap();
    let saved = document.text().to_string();
    document.mark_saved(saved.clone());
    assert!(!document.is_unsaved());
    // Typing on in the same field: the saved text stays within reach.
    document
        .edit(&describe("one two"), Some("description"))
        .unwrap();
    assert!(document.is_unsaved());
    assert!(document.undo());
    assert_eq!(document.text(), saved);
    assert!(!document.is_unsaved());
    assert!(document.undo());
    assert_eq!(document.text(), PLAIN);
    assert!(document.is_unsaved());
}

#[test]
fn undoing_to_the_saved_text_is_not_unsaved() {
    let mut document = open(PLAIN);
    assert!(!document.is_unsaved());
    document.edit(&describe("d"), None).unwrap();
    assert!(document.is_unsaved());
    document.undo();
    assert!(!document.is_unsaved());
}

#[test]
fn what_was_typed_during_a_save_is_unsaved() {
    let mut document = open(PLAIN);
    document.edit(&describe("one"), None).unwrap();
    let saving = document.text().to_string();
    document.edit(&describe("two"), None).unwrap();
    document.mark_saved(saving);
    assert_eq!(document.workflow().description, "two");
    assert!(document.is_unsaved());
    document.undo();
    assert!(!document.is_unsaved());
}

#[test]
fn a_new_document_is_unsaved_until_its_first_save() {
    let mut document = Document::create(file(), agents());
    assert_eq!(document.text(), new_text("flow"));
    assert_consistent(&document);
    assert_eq!(document.file(), &file());
    assert_eq!(document.selection(), &Selection::Workflow);
    assert!(document.is_unsaved());
    document.mark_saved(document.text().to_string());
    assert!(!document.is_unsaved());
}

#[test]
fn replacing_the_text_is_one_step() {
    let mut document = open(PLAIN);
    document
        .edit(&describe("mine"), Some("description"))
        .unwrap();
    let mine = document.text().to_string();
    document.set_unfinished("minutes", Some("not a number".to_string()));
    document.select(step("a"));

    assert!(
        document
            .replace_text("{ \"version\": 1".to_string())
            .is_err()
    );
    assert_eq!(document.text(), mine);
    assert_eq!(document.selection(), &step("a"));
    assert!(document.unfinished().is_some());

    let theirs = new_text("flow");
    document.replace_text(theirs.clone()).unwrap();
    document.mark_saved(theirs.clone());
    assert_eq!(document.text(), theirs);
    assert_consistent(&document);
    assert_eq!(document.selection(), &Selection::Workflow);
    assert_eq!(document.unfinished(), None);
    assert!(!document.is_unsaved());
    assert!(document.undo());
    assert_eq!(document.text(), mine);
    assert!(document.is_unsaved());
}

#[test]
fn refused_edit_changes_nothing() {
    let mut document = open(PLAIN);
    document.edit(&describe("d"), None).unwrap();
    document.undo();
    document.select(step("a"));
    document.set_unfinished("timeout", Some("not a number".to_string()));

    let refused = document.edit(&rename("a", "b"), Some("id"));
    assert!(matches!(refused, Err(EditError::Taken(id)) if id == "b"));
    assert!(document.move_step("ghost", [0.0, 0.0]).is_err());
    assert!(document.move_step("a", [f64::NAN, 0.0]).is_err());

    assert_eq!(document.text(), PLAIN);
    assert_consistent(&document);
    assert_eq!(document.selection(), &step("a"));
    assert_eq!(document.unfinished(), Some(("timeout", "not a number")));
    assert!(document.redo(), "a refused edit does not clear redo");
}

#[test]
fn a_position_listed_twice_is_explained() {
    let twice = PLAIN.replace(
        "\"links\"",
        "\"layout\": {\"a\":[0,0], \"a\":[1,1], \"b\":[0,300]},\n  \"links\"",
    );
    let mut document = open(&twice);
    let refused = document.move_step("a", [9.0, 9.0]).unwrap_err();
    assert_eq!(
        document.explain(&refused),
        "The file lists the position of `a` twice. `Arrange` repairs it."
    );
    document.edit(&Edit::Arrange, None).unwrap();
    document.move_step("a", [9.0, 9.0]).unwrap();
    assert_eq!(document.workflow().layout["a"], [9.0, 9.0]);

    let other = document.edit(&rename("a", "b"), None).unwrap_err();
    assert_eq!(document.explain(&other), "`b` is already used");
}

#[test]
fn first_agent_step_brings_a_role() {
    for kind in [StepKind::Agent, StepKind::Check] {
        let mut document = Document::create(file(), agents());
        document.add_step(kind).unwrap();
        let worker = Role {
            agent: "general".to_string(),
            model: None,
        };
        assert_eq!(
            document.workflow().roles,
            [("worker".to_string(), worker)].into()
        );
        // The role came in the same edit.
        assert!(document.undo());
        assert_eq!(document.text(), new_text("flow"));
    }

    let with_roles = PLAIN.replace(
        "\"links\"",
        r#""roles": {"m": {"agent":"general"}, "z": {"agent":"general"}}, "links""#,
    );
    let mut document = open(&with_roles);
    document.add_step(StepKind::Agent).unwrap();
    assert_eq!(document.workflow().roles.len(), 2);
    assert_eq!(
        document.workflow().steps["agent-1"],
        Step::Agent {
            role: "m".to_string(),
            prompt: String::new(),
            timeout_secs: None,
        }
    );
}

#[test]
fn every_kind_of_step_can_be_added() {
    let mut document = Document::create(file(), agents());
    let kinds = [
        (StepKind::Agent, "agent-1"),
        (StepKind::Command, "command-1"),
        (StepKind::Check, "check-1"),
        (StepKind::Approval, "approval-1"),
        (StepKind::Command, "command-2"),
    ];
    for (kind, id) in kinds {
        document.add_step(kind).unwrap();
        assert_eq!(document.selection(), &step(id));
        assert_eq!(
            document.workflow().steps[id].kind(),
            id.split_once('-').unwrap().0
        );
        assert_consistent(&document);
    }
    assert!(errors(&document).is_empty(), "{:?}", document.issues());
    assert!(document.workflow().layout.is_empty());
}

#[test]
fn new_step_does_not_take_an_id_that_something_still_names() {
    let text = r#"{"version":1,"name":"flow","steps":{
        "ask":{"type":"approval","message":"{{bad}} {{steps.command-1.output}}"},
        "check":{"type":"check","run":"x","repeat":{"from":"command-2","max_attempts":2}}},
        "links":[{"from":"command-3","on":"done","to":"ask"}]}"#;
    let mut document = open(text);
    document.add_step(StepKind::Command).unwrap();
    assert_eq!(document.selection(), &step("command-4"));
}

#[test]
fn new_step_avoids_other_cards() {
    // `b` has no stored position, but its card is on the canvas all the same.
    let text = PLAIN.replace(
        "\"links\"",
        "\"layout\": {\"a\":[-300.5, -400.5]},\n  \"links\"",
    );
    let mut document = open(&text);
    for _ in 0..4 {
        document.add_step(StepKind::Command).unwrap();
    }
    let positions = &document.graph().positions;
    assert_eq!(positions.len(), 6);
    assert_eq!(positions["a"], [-300.5, -400.5]);
    let all: Vec<_> = positions.values().collect();
    for (n, one) in all.iter().enumerate() {
        for other in &all[n + 1..] {
            assert!(
                (one[0] - other[0]).abs() >= COLUMN || (one[1] - other[1]).abs() >= ROW,
                "{positions:?}"
            );
        }
    }
    let stored = &document.workflow().layout;
    assert_eq!(stored.len(), 5, "{stored:?}");
    assert_eq!(stored["command-1"], positions["command-1"]);
}

#[test]
fn first_move_pins_every_step() {
    let mut document = open(PLAIN);
    let before = document.graph().positions.clone();
    document.move_step("a", [10.4, -20.6]).unwrap();
    assert_eq!(document.graph().positions["a"], [10.0, -21.0]);
    assert_eq!(document.graph().positions["b"], before["b"]);
    assert_eq!(document.workflow().layout, document.graph().positions);
    assert!(document.undo());
    assert_eq!(document.text(), PLAIN);
}

#[test]
fn a_later_move_leaves_other_positions_as_written() {
    let text = PLAIN.replace(
        "\"links\"",
        "\"layout\": {\"a\":[1.5, 2.50], \"b\":[300, 0]},\n  \"links\"",
    );
    let mut document = open(&text);
    document.move_step("b", [310.0, 0.0]).unwrap();
    assert_eq!(document.text(), text.replace("[300, 0]", "[310, 0]"));
}

#[test]
fn renaming_the_selected_step_keeps_it_selected() {
    let mut document = open(PLAIN);
    document.select(step("a"));
    document.edit(&rename("a", "first"), None).unwrap();
    assert_eq!(document.selection(), &step("first"));
    document.edit(&rename("b", "second"), None).unwrap();
    assert_eq!(document.selection(), &step("first"));

    let selected = link("first", "second");
    document.select(Selection::Link(selected.clone()));
    document.edit(&rename("second", "last"), None).unwrap();
    assert_eq!(
        document.selection(),
        &Selection::Link(link("first", "last"))
    );
}

#[test]
fn nothing_that_does_not_exist_is_selected() {
    let mut document = open(PLAIN);
    document.select(step("ghost"));
    assert_eq!(document.selection(), &Selection::Workflow);

    document.select(Selection::Link(link("a", "b")));
    document.edit(&delete("b"), None).unwrap();
    assert_eq!(document.selection(), &Selection::Workflow);

    document.add_step(StepKind::Command).unwrap();
    assert_eq!(document.selection(), &step("command-1"));
    document.undo();
    assert_eq!(document.selection(), &Selection::Workflow);
}

#[test]
fn unfinished_field_blocks_save_and_run_by_name() {
    let mut document = open(PLAIN);
    assert_eq!(document.can_run(), Ok(()));
    document.set_unfinished("timeout", Some("`12x` is not a number".to_string()));
    // The App refuses a save while this names a field.
    assert_eq!(
        document.unfinished(),
        Some(("timeout", "`12x` is not a number"))
    );
    assert!(document.is_unsaved(), "it would be lost without a question");
    let why = document.can_run().unwrap_err();
    assert!(why.contains("timeout"), "{why}");
    assert!(why.contains("`12x` is not a number"), "{why}");

    document.set_unfinished("timeout", None);
    assert_eq!(document.unfinished(), None);
    assert!(!document.is_unsaved());
    assert_eq!(document.can_run(), Ok(()));
}

#[test]
fn undo_and_redo_drop_unfinished_fields() {
    let mut document = open(PLAIN);
    let unfinished = Some("not a number".to_string());
    document.set_unfinished("timeout", unfinished.clone());
    assert!(!document.undo());
    assert!(document.unfinished().is_some(), "the text did not change");

    document.edit(&describe("d"), None).unwrap();
    assert!(
        document.unfinished().is_some(),
        "an edit elsewhere keeps it"
    );
    document.undo();
    assert_eq!(document.unfinished(), None);
    document.set_unfinished("timeout", unfinished);
    document.redo();
    assert_eq!(document.unfinished(), None);
}

#[test]
fn unfinished_field_goes_with_its_step() {
    let mut document = open(PLAIN);
    document.select(step("a"));
    document.set_unfinished("timeout", Some("not a number".to_string()));
    document.select(step("b"));
    document.set_unfinished("timeout", Some("still not a number".to_string()));
    document.edit(&rename("a", "first"), None).unwrap();
    document.edit(&delete("b"), None).unwrap();
    assert_eq!(
        document.unfinished(),
        Some(("timeout", "still not a number"))
    );
    document.edit(&delete("first"), None).unwrap();
    assert_eq!(document.unfinished(), None);
}

#[test]
fn run_needs_saved_text_without_errors_but_allows_warnings() {
    let mut document = open(PLAIN);
    // An empty command is a warning.
    document.edit(&set_run("a", ""), None).unwrap();
    let why = document.can_run().unwrap_err();
    assert!(why.contains("Save"), "{why}");
    document.mark_saved(document.text().to_string());
    assert_eq!(document.issues().len(), 1, "{:?}", document.issues());
    assert_eq!(document.can_run(), Ok(()));

    document.edit(&set_run("b", "{{inputs.x}}"), None).unwrap();
    document.mark_saved(document.text().to_string());
    let why = document.can_run().unwrap_err();
    assert!(why.contains("`b`"), "{why}");
    assert!(why.contains(&errors(&document)[0].message), "{why}");
}

#[test]
fn an_unknown_agent_is_a_problem() {
    let text = PLAIN.replace(
        "\"links\"",
        r#""roles": {"r": {"agent":"custom:mine"}}, "links""#,
    );
    let document = open(&text);
    assert_eq!(errors(&document).len(), 1);
    assert!(document.can_run().is_err());
    let names = vec!["general".to_string(), "mine".to_string()];
    let document = Document::open(file(), text, names).unwrap();
    assert!(document.issues().is_empty(), "{:?}", document.issues());
}

#[test]
fn wrong_name_is_a_problem_that_set_name_fixes() {
    let mut document = open(&PLAIN.replace("\"flow\"", "\"copied\""));
    let found = errors(&document);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].step, None);
    assert!(found[0].message.contains("copied"), "{found:?}");
    let name = document.file().name.clone();
    document.edit(&Edit::SetName(name), None).unwrap();
    assert!(document.issues().is_empty(), "{:?}", document.issues());
    assert_eq!(document.text(), PLAIN);
}

#[test]
fn a_file_that_does_not_parse_does_not_open() {
    assert!(Workflow::parse("{").is_err());
    assert!(Document::open(file(), "{".to_string(), agents()).is_err());
}
