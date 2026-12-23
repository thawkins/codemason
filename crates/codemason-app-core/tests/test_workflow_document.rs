//! The open document of the workflow editor: its text, undo, selection and
//! problems. No files are read or written.

use std::path::PathBuf;

use codemason_agent::workflow::{Scope, WorkflowFile};
use codemason_app_core::workflow_editor::{
    Document, Field, Named, Owner, Selection, StepKind, Unfinished,
};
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

/// A field in the settings of step `id`.
fn of_step(id: &str, name: &str) -> Field {
    Field {
        owner: Owner::Step(id.to_string()),
        name: name.to_string(),
    }
}

/// A field in the settings of the workflow.
fn of_workflow(name: &str) -> Field {
    Field {
        owner: Owner::Workflow,
        name: name.to_string(),
    }
}

/// `text`, typed where a number belongs.
fn not_a_number(text: &str) -> Unfinished {
    Unfinished {
        text: text.to_string(),
        why: format!("`{text}` is not a number"),
    }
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
        document
            .edit(&describe(text), Some(&of_workflow("description")))
            .unwrap();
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
    document
        .edit(&describe("d"), Some(&of_workflow("description")))
        .unwrap();
    document
        .edit(&set_run("a", "x"), Some(&of_step("a", "run")))
        .unwrap();
    // The same name in the settings of another step is another field, also when
    // the selection does not change in between.
    document
        .edit(&set_run("b", "y"), Some(&of_step("b", "run")))
        .unwrap();
    document.end_typing();
    document
        .edit(&set_run("b", "z"), Some(&of_step("b", "run")))
        .unwrap();
    // Neither an edit without a field nor an undo is part of the typing.
    document
        .edit(&Edit::DeleteLink(link("a", "b")), None)
        .unwrap();
    document
        .edit(&set_run("b", "zz"), Some(&of_step("b", "run")))
        .unwrap();
    let undone = std::iter::from_fn(|| document.undo().then_some(())).count();
    assert_eq!(undone, 6);

    document.redo();
    document
        .edit(&describe("e"), Some(&of_workflow("description")))
        .unwrap();
    assert!(document.undo());
    assert_eq!(document.workflow().description, "d");
}

#[test]
fn undo_and_redo_end_typing() {
    let description = of_workflow("description");
    let field = Some(&description);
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
    document
        .edit(&set_run("a", "makes"), Some(&of_step("a", "run")))
        .unwrap();
    document
        .edit(&set_run("a", "make"), Some(&of_step("a", "run")))
        .unwrap();
    assert_eq!(document.text(), PLAIN);
    assert!(!document.undo());
    // Typing on is a step again.
    document
        .edit(&set_run("a", "maker"), Some(&of_step("a", "run")))
        .unwrap();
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
        .edit(&describe("one"), Some(&of_workflow("description")))
        .unwrap();
    let saved = document.text().to_string();
    document.mark_saved(saved.clone());
    assert!(!document.is_unsaved());
    // Typing on in the same field: the saved text stays within reach.
    document
        .edit(&describe("one two"), Some(&of_workflow("description")))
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
    assert_eq!(document.saved_text(), Some(PLAIN));
    document.mark_saved(saving.clone());
    assert_eq!(document.saved_text(), Some(saving.as_str()));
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
    assert_eq!(document.saved_text(), None);
    document.mark_saved(document.text().to_string());
    assert!(!document.is_unsaved());
    assert_eq!(document.saved_text(), Some(document.text()));
}

#[test]
fn replacing_the_text_is_one_step() {
    let mut document = open(PLAIN);
    document
        .edit(&describe("mine"), Some(&of_workflow("description")))
        .unwrap();
    let mine = document.text().to_string();
    document.set_unfinished(&of_workflow("minutes"), Some(not_a_number("x")));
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
    let timeout = of_step("a", "timeout");
    document.set_unfinished(&timeout, Some(not_a_number("12x")));

    let refused = document.edit(&rename("a", "b"), Some(&of_step("a", "id")));
    assert!(matches!(refused, Err(EditError::Taken(id)) if id == "b"));
    assert!(document.move_step("ghost", [0.0, 0.0]).is_err());
    assert!(document.move_step("a", [f64::NAN, 0.0]).is_err());

    assert_eq!(document.text(), PLAIN);
    assert_consistent(&document);
    assert_eq!(document.selection(), &step("a"));
    assert_eq!(
        document.unfinished(),
        Some((&timeout, &not_a_number("12x")))
    );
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
fn a_held_key_moves_a_step_in_one_undo_step() {
    let mut document = open(PLAIN);
    let start = document.graph().positions["a"];
    let right = [20.0, 0.0];
    for is_repeat in [false, true, true, true] {
        document.nudge_step("a", right, is_repeat).unwrap();
    }
    let held = document.graph().positions["a"];
    assert_eq!(held, [start[0] + 80.0, start[1]]);
    // A fresh press is a step of its own, also in the other direction.
    document.nudge_step("a", [-20.0, 0.0], false).unwrap();
    document.nudge_step("a", [-20.0, 0.0], true).unwrap();
    assert!(document.undo());
    assert_eq!(document.graph().positions["a"], held);
    // Going on to hold a key after an undo does not change what it undid.
    document.nudge_step("a", right, true).unwrap();
    assert!(document.undo());
    assert_eq!(document.graph().positions["a"], held);
    assert!(document.undo());
    assert_eq!(document.text(), PLAIN);
    assert!(!document.can_undo());

    document.nudge_step("ghost", right, false).unwrap();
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
    let timeout = of_step("a", "timeout");
    document.set_unfinished(&timeout, Some(not_a_number("12x")));
    // The App refuses a save while this names a field.
    assert_eq!(
        document.unfinished(),
        Some((&timeout, &not_a_number("12x")))
    );
    assert!(document.is_unsaved(), "it would be lost without a question");
    assert_eq!(
        document.can_run().unwrap_err(),
        "Step `a`: finish `timeout` first: `12x` is not a number"
    );

    document.set_unfinished(&timeout, None);
    assert_eq!(document.unfinished(), None);
    assert!(!document.is_unsaved());
    assert_eq!(document.can_run(), Ok(()));

    document.set_unfinished(&of_workflow("minutes"), Some(not_a_number("9y")));
    assert_eq!(
        document.can_run().unwrap_err(),
        "Finish `minutes` first: `9y` is not a number"
    );
}

#[test]
fn undo_and_redo_drop_unfinished_fields() {
    let mut document = open(PLAIN);
    let timeout = of_step("a", "timeout");
    document.set_unfinished(&timeout, Some(not_a_number("12x")));
    assert!(!document.undo());
    assert!(document.unfinished().is_some(), "the text did not change");

    document.edit(&describe("d"), None).unwrap();
    assert!(
        document.unfinished().is_some(),
        "an edit elsewhere keeps it"
    );
    document.undo();
    assert_eq!(document.unfinished(), None);
    document.set_unfinished(&timeout, Some(not_a_number("12x")));
    document.redo();
    assert_eq!(document.unfinished(), None);
}

/// `timeout` unfinished on both steps, and on the workflow.
fn unfinished_everywhere() -> (Document, [Field; 3]) {
    let mut document = open(PLAIN);
    let fields = [
        of_workflow("timeout"),
        of_step("a", "timeout"),
        of_step("b", "timeout"),
    ];
    // What is selected does not matter: a field can report after that changed.
    document.select(step("b"));
    for (field, text) in fields.iter().zip(["7z", "12x", "9y"]) {
        document.set_unfinished(field, Some(not_a_number(text)));
    }
    (document, fields)
}

#[test]
fn the_same_field_can_be_unfinished_on_two_steps() {
    // Correcting one leaves the others, with the text as typed.
    let (mut document, [whole, a, b]) = unfinished_everywhere();
    document.set_unfinished(&b, None);
    assert_eq!(document.unfinished_in(&b), None);
    assert_eq!(document.unfinished_in(&a), Some(&not_a_number("12x")));
    assert_eq!(document.unfinished_in(&whole), Some(&not_a_number("7z")));
    document.set_unfinished(&whole, None);
    assert_eq!(document.unfinished(), Some((&a, &not_a_number("12x"))));

    // Deleting one drops only its own.
    let (mut document, [whole, a, b]) = unfinished_everywhere();
    document.set_unfinished(&whole, None);
    document.edit(&delete("a"), None).unwrap();
    assert_eq!(document.unfinished_in(&a), None);
    assert_eq!(document.unfinished(), Some((&b, &not_a_number("9y"))));
    // The field of the deleted step reports once more as it goes.
    document.set_unfinished(&a, Some(not_a_number("12x")));
    assert_eq!(document.unfinished_in(&a), None);
    document.edit(&delete("b"), None).unwrap();
    assert_eq!(document.unfinished(), None);

    // Renaming one moves only its own.
    let (mut document, [whole, a, b]) = unfinished_everywhere();
    document.edit(&rename("a", "first"), None).unwrap();
    assert_eq!(document.unfinished_in(&a), None);
    let first = of_step("first", "timeout");
    assert_eq!(document.unfinished_in(&first), Some(&not_a_number("12x")));
    assert_eq!(document.unfinished_in(&b), Some(&not_a_number("9y")));
    assert_eq!(document.unfinished_in(&whole), Some(&not_a_number("7z")));
}

#[test]
fn typing_a_step_id_is_one_step() {
    let mut document = open(PLAIN);
    for (from, to) in [("a", "ab"), ("ab", "abc")] {
        let field = of_step(from, "id");
        document.edit(&rename(from, to), Some(&field)).unwrap();
    }
    assert!(document.workflow().steps.contains_key("abc"));
    assert!(document.undo());
    assert_eq!(document.text(), PLAIN);
    assert!(!document.undo());
}

/// A workflow with an input and two roles, which its steps use.
const NAMES: &str = r#"{ "version": 1, "name": "flow",
  "inputs": { "goal": { "required": true } },
  "roles": { "coder": { "agent": "general" }, "tester": { "agent": "general" } },
  "steps": { "make": { "type": "agent", "role": "coder", "prompt": "Do {{inputs.goal}}" } } }
"#;

#[test]
fn a_typed_name_is_used_only_when_it_is_finished() {
    let named = [
        (Named::Step("make".to_string()), "\"build\": {"),
        (Named::Input("goal".to_string()), "{{inputs.build}}"),
        (Named::Role("coder".to_string()), "\"role\": \"build\""),
    ];
    for (named, expected) in named {
        let mut document = open(NAMES);
        assert_eq!(document.finish_name().unwrap(), None);
        for text in ["buil", "build"] {
            document.type_name(named.clone(), text.to_string());
            assert_eq!(document.typed_name(), Some((&named, text)));
        }
        assert_eq!(document.text(), NAMES);
        assert!(document.is_unsaved(), "it would be lost without a question");
        let used = document.finish_name().unwrap();
        assert_eq!(used, Some(named.renamed("build")));
        assert!(document.text().contains(expected), "{}", document.text());
        assert_eq!(document.typed_name(), None);
        assert!(document.undo());
        assert_eq!(document.text(), NAMES, "one step");
        assert!(!document.can_undo());

        // To undo while typing drops only what was typed.
        document.edit(&describe("d"), None).unwrap();
        document.type_name(named.clone(), "x".to_string());
        assert!(document.undo());
        assert_eq!(document.typed_name(), None);
        assert_eq!(document.workflow().description, "d");

        // The present name is nothing new.
        document.type_name(named.clone(), "x".to_string());
        document.type_name(named.clone(), named.name().to_string());
        assert_eq!(document.typed_name(), None);
    }
}

#[test]
fn redo_is_not_available_while_a_name_is_typed() {
    let make = Named::Step("make".to_string());
    let coder = Named::Role("coder".to_string());
    for named in [make, coder] {
        // Also one that was refused: it still differs from the present name.
        for (typed, is_finished) in [("build", false), ("No good", true)] {
            let mut document = open(NAMES);
            document.edit(&describe("d"), None).unwrap();
            document.undo();
            assert!(document.can_redo());
            document.type_name(named.clone(), typed.to_string());
            if is_finished {
                document.finish_name().unwrap();
            }
            let left = |document: &Document| {
                let typed = document.typed_name().map(|(_, text)| text.to_string());
                let refused = document.unfinished_in(&named.field());
                typed.or_else(|| refused.map(|it| it.text.clone()))
            };
            assert!(!document.can_redo(), "{typed}");
            assert!(!document.redo(), "{typed}");
            assert_eq!(left(&document).as_deref(), Some(typed));
            // With the present name back there is nothing to lose.
            document.type_name(named.clone(), named.name().to_string());
            assert!(document.can_redo());
            assert!(document.redo());
            assert_eq!(document.workflow().description, "d");
        }
    }
}

#[test]
fn undo_and_redo_of_a_rename_keep_the_selection() {
    let mut document = open(NAMES);
    let (make, build) = (
        Named::Step("make".to_string()),
        Named::Step("build".to_string()),
    );
    document.select(step("make"));
    document.type_name(make.clone(), "build".to_string());
    document.finish_name().unwrap();
    document.edit(&describe("d"), None).unwrap();
    assert_eq!(document.take_renames(), [(make.clone(), build.clone())]);
    for _ in 0..2 {
        assert!(document.undo() && document.undo());
        assert_eq!(document.selection(), &step("make"));
        assert_eq!(document.take_renames(), [(build.clone(), make.clone())]);
        assert!(document.redo() && document.redo());
        assert_eq!(document.selection(), &step("build"));
        assert_eq!(document.take_renames(), [(make.clone(), build.clone())]);
    }

    // Several names in one step count as one.
    let mut document = open(PLAIN);
    document.select(step("a"));
    for (from, to) in [("a", "ab"), ("ab", "abc")] {
        let field = of_step(from, "id");
        document.edit(&rename(from, to), Some(&field)).unwrap();
    }
    document.undo();
    assert_eq!(document.selection(), &step("a"));
    document.redo();
    assert_eq!(document.selection(), &step("abc"));
}

#[test]
fn a_new_step_leaves_the_typed_name_free() {
    let mut document = open(NAMES);
    document.type_name(Named::Step("make".to_string()), "command-1".to_string());
    document.add_step(StepKind::Command).unwrap();
    let used = document.finish_name().unwrap();
    assert_eq!(used, Some(Named::Step("command-1".to_string())));
}

#[test]
fn a_name_that_cannot_be_used_stays_in_its_field() {
    let coder = Named::Role("coder".to_string());
    for (text, why) in [
        ("", "it cannot be empty"),
        (
            "Big One",
            "`Big One` must be lowercase letters, digits, - or _",
        ),
        ("tester", "`tester` is already used"),
    ] {
        let mut document = open(NAMES);
        document.type_name(coder.clone(), text.to_string());
        assert_eq!(document.finish_name().unwrap(), None);
        assert_eq!(document.text(), NAMES);
        let left = document.unfinished_in(&coder.field()).expect("unfinished");
        assert_eq!((left.text.as_str(), left.why.as_str()), (text, why));
        assert_eq!(
            document.can_save().unwrap_err(),
            format!("Finish `Name of role coder` first: {why}")
        );
        // Typing on takes the place of the old text.
        document.type_name(coder.clone(), "build".to_string());
        assert_eq!(document.unfinished(), None);
        assert!(document.finish_name().unwrap().is_some());
        assert!(document.can_save().is_ok());
    }
}

#[test]
fn deleting_a_role_or_an_input_drops_its_unfinished_name() {
    let (coder, goal) = ("coder".to_string(), "goal".to_string());
    for (named, delete, rename) in [
        (
            Named::Role(coder.clone()),
            Edit::DeleteRole {
                name: coder.clone(),
            },
            Edit::RenameRole {
                from: coder,
                to: "other".to_string(),
            },
        ),
        (
            Named::Input(goal.clone()),
            Edit::DeleteInput { name: goal.clone() },
            Edit::RenameInput {
                from: goal,
                to: "other".to_string(),
            },
        ),
    ] {
        for edit in [delete.clone(), rename] {
            let mut document = open(NAMES);
            let minutes = of_workflow("Minutes");
            document.set_unfinished(&minutes, Some(not_a_number("9y")));
            document.type_name(named.clone(), "No good".to_string());
            document.finish_name().unwrap();
            assert!(document.unfinished_in(&named.field()).is_some());
            document.edit(&edit, None).unwrap();
            assert_eq!(document.unfinished_in(&named.field()), None);
            assert!(document.unfinished_in(&minutes).is_some(), "it is there");
        }
        // Nor is a name used for something that is gone.
        let mut document = open(NAMES);
        document.type_name(named.clone(), "other".to_string());
        document.edit(&delete, None).unwrap();
        assert_eq!(document.typed_name(), None);
    }
}

/// One press undoes one thing that a person did.
#[test]
fn undo_drops_a_refused_name_before_it_goes_back_a_step() {
    let make = Named::Step("make".to_string());
    let coder = Named::Role("coder".to_string());
    let mut document = open(NAMES);
    let refuse = |document: &mut Document, named: &Named| {
        document.type_name(named.clone(), "No good".to_string());
        assert_eq!(document.finish_name().unwrap(), None);
    };
    refuse(&mut document, &make);
    assert!(document.can_undo(), "there is no step, but the name");
    assert!(document.undo());
    assert_eq!(document.unfinished(), None);
    assert!(!document.can_undo());

    document.edit(&describe("d"), None).unwrap();
    let minutes = of_workflow("Minutes");
    document.set_unfinished(&minutes, Some(not_a_number("9y")));
    refuse(&mut document, &make);
    refuse(&mut document, &coder);
    document.select(step("make"));
    document.type_name(coder.clone(), "cod".to_string());
    refuse(&mut document, &coder);
    // The one in sight first, and nothing but the name.
    assert!(document.undo());
    assert_eq!(document.unfinished_in(&make.field()), None);
    assert!(document.unfinished_in(&coder.field()).is_some());
    assert!(document.undo());
    assert_eq!(document.unfinished_in(&coder.field()), None);
    assert!(document.unfinished_in(&minutes).is_some());
    assert_eq!(document.workflow().description, "d");
    assert!(document.undo());
    assert_eq!(document.text(), NAMES);
}

#[test]
fn a_rename_refused_for_the_file_gives_the_old_name_back() {
    let twice = PLAIN.replace(
        "\"links\"",
        "\"layout\": {\"a\":[0,0], \"a\":[1,1]},\n  \"links\"",
    );
    let mut document = open(&twice);
    let named = Named::Step("a".to_string());
    document.type_name(named.clone(), "first".to_string());
    let refused = document.finish_name().unwrap_err();
    assert!(document.explain(&refused).contains("`Arrange` repairs it"));
    // `Arrange` would not take back a reason that stays in the field.
    assert_eq!((document.typed_name(), document.unfinished()), (None, None));
    document.edit(&Edit::Arrange, None).unwrap();
    document.type_name(named, "first".to_string());
    assert!(document.finish_name().unwrap().is_some());
}

#[test]
fn coming_back_to_a_field_starts_a_new_step() {
    let mut document = open(PLAIN);
    let run = of_step("a", "run");
    document.select(step("a"));
    document.edit(&set_run("a", "x"), Some(&run)).unwrap();
    document.select(step("b"));
    document.select(step("a"));
    document.edit(&set_run("a", "xy"), Some(&run)).unwrap();
    assert!(document.undo());
    assert_eq!(document.workflow().steps["a"], command("x"));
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
