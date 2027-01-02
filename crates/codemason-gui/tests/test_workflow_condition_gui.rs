//! The condition in the workflow editor and in the view of a run: adding it, its
//! settings, and what the cards, the start question, the dry run and a proposal say.
//!
//! The tests of the editor run the whole window of `test_workflow_editor_gui`, those
//! of a run the pane of `test_workflow_panel_gui`.

use codemason_agent::workflow::DisplayStatus;
use codemason_app_core::workflow_editor::Selection;
use codemason_gui::panels::workflow_editor::proposal::effect_lines;
use codemason_gui::panels::workflow_editor::settings::{
    ADD_LINK, COMPARE, COMPARISON, FIELD, LINK_EXIT, VALUE, WITH, WITH_KIND, WITH_KINDS,
};
use codemason_gui::panels::workflow_editor::{ADD_CONDITION, DRY_RUN, RUN};
use codemason_storage::WorkflowStepStatus;
use egui::Key;
use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;
use serde_json::{Value, json};

use crate::test_workflow_editor_gui::{Rig, open_with};
use crate::test_workflow_panel_gui::{WIDE, attempt, painted, pane, show, view};

/// `test` leads to the condition `enough`, which leads to `good` or `bad`.
fn flow() -> Value {
    json!({
        "version": 4,
        "name": "flow",
        "inputs": { "level": { "default": "80" } },
        "steps": {
            "bad": { "type": "command", "run": "echo b" },
            "enough": {
                "type": "condition", "value": "{{steps.test.output}}",
                "field": "coverage.lines", "compare": "at_least", "with": 80,
            },
            "good": { "type": "command", "run": "echo g" },
            "test": { "type": "command", "run": "echo 75" },
        },
        "links": [
            { "from": "test", "on": "done", "to": "enough" },
            { "from": "enough", "on": "yes", "to": "good" },
            { "from": "enough", "on": "no", "to": "bad" },
        ],
    })
}

const WORDS: &str = "coverage.lines is at least 80";

fn opened_at_enough() -> Rig {
    let mut rig = open_with(&flow());
    rig.select_step("enough");
    rig
}

fn one_command() -> Value {
    json!({
        "version": 1,
        "name": "flow",
        "inputs": { "level": { "default": "80" } },
        "steps": { "test": { "type": "command", "run": "ls" } },
        "links": [],
    })
}

#[test]
fn a_condition_is_added_and_filled_in_by_keyboard() {
    let mut rig = open_with(&one_command());
    rig.tab_to(Role::Button, ADD_CONDITION);
    rig.press(Key::Enter);
    let step = Selection::Step("condition-1".to_string());
    assert_eq!(rig.selected(), &step);
    assert_eq!(rig.stored("/version"), 4);
    rig.choose(VALUE, "Input level");
    rig.tab_to(Role::TextInput, FIELD);
    rig.type_text("a.b");
    rig.choose(COMPARE, "is at least");
    rig.fill(WITH, "80");
    let made = json!({
        "type": "condition", "value": "{{inputs.level}}", "field": "a.b",
        "compare": "at_least", "with": 80,
    });
    assert_eq!(rig.stored("/steps/condition-1"), made);
    rig.fill(FIELD, "");
    assert_eq!(rig.stored("/steps/condition-1/field"), Value::Null);
}

#[test]
fn a_condition_is_added_and_filled_in_by_mouse() {
    let mut rig = open_with(&one_command());
    rig.click(ADD_CONDITION);
    for (label, option) in [(VALUE, "Input level"), (COMPARE, "contains")] {
        let field = rig.node_rect(Role::ComboBox, label).center();
        rig.press_at(field);
        let option = rig.node_rect(Role::MenuItem, option).center();
        rig.press_at(option);
    }
    let made = json!({
        "type": "condition", "value": "{{inputs.level}}", "compare": "contains", "with": "",
    });
    assert_eq!(rig.stored("/steps/condition-1"), made);
}

#[test]
fn its_value_offers_the_steps_before_it_and_the_inputs() {
    let mut rig = opened_at_enough();
    assert_eq!(rig.chosen(VALUE), "Output of test");
    rig.go_to(Role::ComboBox, VALUE);
    rig.press(Key::Enter);
    let (options, _) = rig.menu();
    assert_eq!(options, ["Input level", "Output of test"]);
    rig.press(Key::Escape);
    drop(rig);
    let mut rig = open_with(&json!({
        "version": 4, "name": "flow", "links": [],
        "steps": { "c": { "type": "condition", "value": "", "compare": "is", "with": "x" } },
    }));
    rig.select_step("c");
    assert!(rig.says("Link a step to this one"));
}

#[test]
fn changing_compare_keeps_with_valid_in_one_undo_step() {
    let mut rig = opened_at_enough();
    let before = rig.document().text().to_string();
    rig.choose(COMPARE, "contains");
    assert_eq!(rig.stored("/steps/enough/with"), "80");
    assert!(!rig.is_shown(WITH_KIND), "it can only be a text");
    rig.undo();
    assert_eq!(rig.document().text(), before);

    rig.choose(COMPARE, "is");
    assert_eq!(rig.stored("/steps/enough/with"), 80);
    rig.press_on(Role::RadioButton, WITH_KINDS[0]);
    rig.fill(WITH, "open");
    assert_eq!(rig.stored("/steps/enough/with"), "open");
    rig.choose(COMPARE, "is more than");
    assert_eq!(rig.stored("/steps/enough/with"), 0, "no number to keep");
    assert!(!rig.is_shown(WITH_KIND), "it can only be a number");
}

#[test]
fn a_number_that_is_none_is_refused_in_the_field() {
    let mut rig = opened_at_enough();
    for bad in ["", "8o", "80%", "1,5", "1.", "18446744073709551616"] {
        rig.fill(WITH, bad);
        assert_eq!(rig.stored("/steps/enough/with"), 80, "{bad}");
        assert_eq!(rig.text_in(WITH), bad);
        assert!(rig.says("Use a number such as 80 or 0.5"), "{bad}");
    }
    // What was typed goes over into the text.
    rig.choose(COMPARE, "is");
    rig.fill(WITH, "8o");
    rig.press_on(Role::RadioButton, WITH_KINDS[0]);
    assert_eq!(rig.stored("/steps/enough/with"), "8o");
    assert!(!rig.says("Use a number"));
}

/// A half typed number that the field would show in another way.
#[test]
fn a_number_in_another_form_says_how_to_write_it() {
    let mut rig = opened_at_enough();
    for (typed, shown) in [("1.50", "1.5"), ("80.0", "80")] {
        rig.fill(WITH, typed);
        assert_eq!(rig.text_in(WITH), typed);
        assert!(rig.says(&format!("Write this number as {shown}")));
    }
}

/// What was typed is not dropped unseen, with the last number that could be stored in
/// its place.
#[test]
fn changing_compare_keeps_what_was_typed() {
    let mut rig = opened_at_enough();
    rig.fill(WITH, "1,200");
    for compare in ["is less than", "is"] {
        rig.choose(COMPARE, compare);
        assert_eq!(rig.text_in(WITH), "1,200", "{compare}");
        assert!(rig.document().unfinished().is_some(), "{compare}");
    }
    rig.choose(COMPARE, "contains");
    assert_eq!(rig.stored("/steps/enough/with"), "1,200");
    assert!(rig.document().unfinished().is_none());
}

#[test]
fn a_text_says_that_case_counts() {
    let mut rig = opened_at_enough();
    assert!(!rig.says("Upper and lower case differ"));
    rig.choose(COMPARE, "contains");
    assert!(rig.says("Upper and lower case differ"));
}

/// Each key is stored, and what the file holds then is shown again.
#[test]
fn a_decimal_can_be_typed_key_by_key() {
    let mut rig = opened_at_enough();
    for number in ["0.005", "10.505", "-1.5", "100"] {
        rig.fill(WITH, "");
        for key in number.chars() {
            rig.type_text(&key.to_string());
        }
        assert_eq!(rig.text_in(WITH), number);
        let stored = rig.stored("/steps/enough/with");
        assert_eq!(stored.to_string(), number);
    }
}

#[test]
fn its_three_exits_can_be_linked() {
    let mut flow = flow();
    flow["links"] = json!([{ "from": "test", "on": "done", "to": "enough" }]);
    let mut rig = open_with(&flow);
    rig.select_step("enough");
    for exit in ["yes", "no", "uncertain"] {
        rig.choose(LINK_EXIT, exit);
        rig.press_on(Role::Button, ADD_LINK);
    }
    let links = rig.stored("/links");
    let links = links.as_array().expect("links").iter();
    let from_it = links.filter(|link| link["from"] == "enough");
    let exits: Vec<_> = from_it.map(|link| link["on"].clone()).collect();
    assert_eq!(exits.len(), 3, "{exits:?}");
    for exit in ["yes", "no", "uncertain"] {
        assert!(exits.contains(&json!(exit)), "{exits:?}");
    }
}

#[test]
fn every_field_has_a_name_for_a_screen_reader() {
    let mut rig = opened_at_enough();
    for (role, name) in [
        (Role::ComboBox, VALUE),
        (Role::TextInput, FIELD),
        (Role::ComboBox, COMPARE),
        (Role::TextInput, WITH),
    ] {
        rig.node_rect(role, name);
    }
    rig.choose(COMPARE, "is");
    assert!(rig.is_shown(WITH_KIND));
    for kind in WITH_KINDS {
        rig.node_rect(Role::RadioButton, kind);
    }
}

#[test]
fn the_dry_run_offers_yes_no_and_uncertain() {
    let mut rig = open_with(&flow());
    rig.click(DRY_RUN);
    rig.click("done");
    assert!(rig.is_shown(COMPARISON));
    assert!(rig.says(WORDS));
    for exit in ["yes", "no", "uncertain"] {
        assert!(rig.has_button(exit), "{exit}");
    }
    rig.click("no");
    assert!(rig.says("echo b"), "goes on to `bad`");
}

#[test]
fn the_start_dialog_and_a_proposal_show_the_comparison() {
    let mut rig = open_with(&flow());
    rig.click(RUN);
    rig.settle();
    assert!(rig.app().workflow_question().is_some());
    assert!(rig.says(&format!("goes on by whether {WORDS}")));
    drop(rig);

    let mut rig = open_with(&flow());
    rig.propose(&json!([{ "op": "set_step", "id": "enough", "step": {
        "type": "condition", "value": "{{inputs.level}}", "compare": "is", "with": "open",
    } }]));
    let items = rig.proposal().proposal.items().iter();
    let lines: Vec<_> = items.flat_map(effect_lines).map(|line| line.text).collect();
    let has = |part: &str| lines.iter().any(|line| line.contains(part));
    assert!(has("value {{inputs.level}}"), "{lines:?}");
    assert!(has("compare is"), "{lines:?}");
    assert!(has("with the text"), "{lines:?}");
}

/// Its card and its row in the list name what it compares, in place of the type.
#[test]
fn the_card_shows_the_comparison() {
    let rig = open_with(&flow());
    let name = format!("enough, {WORDS}, ready");
    rig.node_rect(Role::Button, &name);
    rig.node_rect(Role::ListBoxOption, &name);
}

#[test]
fn a_long_comparison_stays_inside_its_card() {
    let mut flow = flow();
    flow["steps"]["enough"]["field"] = json!("a-rather-long-name.".repeat(8) + "x");
    let run = view(&flow.to_string(), DisplayStatus::Running, Vec::new(), true);
    let harness = pane(WIDE, |app| show(app, run, "good"));
    let card = harness.get_by(|node| {
        let is_it = |label: String| label.starts_with("enough, a-rather-long-name");
        node.role() == Role::Button && node.label().is_some_and(is_it)
    });
    let card = card.rect();
    let drawn = painted(&harness);
    let inside: Vec<_> = drawn
        .iter()
        .filter(|(text, rect)| text.starts_with("a-rather") && card.contains(rect.left_top()))
        .collect();
    assert_eq!(inside.len(), 1, "{drawn:?}");
    assert!(card.contains_rect(inside[0].1), "{card:?} {inside:?}");
}

#[test]
fn the_live_view_shows_the_comparison_and_the_reason() {
    for (exit, reason) in [
        ("yes", "85 is at least 80"),
        ("no", "75 is not at least 80"),
        ("uncertain", "there is no field `coverage.lines`"),
    ] {
        let mut decided = attempt("enough", 1, WorkflowStepStatus::Finished, Some(exit));
        decided.output = Some(reason.to_string());
        decided.reason = Some(reason.to_string());
        let steps = vec![decided];
        let run = view(&flow().to_string(), DisplayStatus::Running, steps, true);
        let harness = pane(WIDE, |app| show(app, run, "enough"));
        let card = format!("enough, {WORDS}, {exit}");
        harness.get_by_role_and_label(Role::Button, &card);
        harness.get_by_label(&format!("condition, {exit}"));
        harness.get_by_label(WORDS);
        assert!(harness.query_all_by_label_contains(reason).next().is_some());
    }
}

/// The picture of a condition in the editor, for the manual. Made with the
/// `screenshots` feature; see `screenshots.rs`.
#[cfg(feature = "screenshots")]
#[test]
fn test_picture_condition_step() {
    let mut rig = opened_at_enough();
    rig.choose(COMPARE, "is");
    rig.harness.event(egui::Event::PointerGone);
    rig.harness.run_steps(20);
    let image = rig.harness.render().expect("the window is rendered");
    let folder = crate::test_temp_root().join("screenshots/workflows");
    std::fs::create_dir_all(&folder).expect("folder");
    image
        .save(folder.join("condition-step.png"))
        .expect("the picture is written");
}
