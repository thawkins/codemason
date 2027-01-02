//! The For each step in the workflow editor: adding it, its settings, and what the
//! start question, the dry run and a proposal say of it.
//!
//! Every test runs the whole window of `test_workflow_editor_gui`.

use codemason_app_core::workflow_editor::Selection;
use codemason_gui::panels::workflow_editor::dry_run::AGENT_STARTS;
use codemason_gui::panels::workflow_editor::proposal::effect_lines;
use codemason_gui::panels::workflow_editor::settings::{
    COMMAND, COST, EACH_BY, ITEM_TIMEOUT, ITEMS_AT_ONCE, LIST, MOST_ITEMS, PROMPT,
};
use codemason_gui::panels::workflow_editor::{ADD_FOREACH, DRY_RUN, RUN};
use egui::Key;
use egui::accesskit::Role;
use serde_json::{Value, json};

use crate::test_workflow_editor_gui::{Rig, open_with};

/// `list` leads to `each`, which looks at every item; `after` comes last.
fn flow() -> Value {
    json!({
        "version": 2,
        "name": "flow",
        "inputs": { "files": { "required": true } },
        "roles": { "builder": { "agent": "general", "model": "some/new-model" } },
        "limits": { "cost_usd": 5.0 },
        "steps": {
            "after": { "type": "command", "run": "true" },
            "each": {
                "type": "foreach", "items": "{{steps.list.output}}", "max_items": 40,
                "parallel": 3, "role": "builder", "prompt": "Look at {{item}}",
            },
            "list": { "type": "command", "run": "echo '[1]'" },
        },
        "links": [
            { "from": "list", "on": "done", "to": "each" },
            { "from": "each", "on": "done", "to": "after" },
        ],
    })
}

fn opened_at_each() -> Rig {
    let mut rig = open_with(&flow());
    rig.select_step("each");
    rig
}

#[test]
fn for_each_is_added_from_the_menu_by_keyboard() {
    let mut rig = open_with(&json!({
        "version": 1,
        "name": "flow",
        "steps": { "list": { "type": "command", "run": "ls" } },
        "links": [],
    }));
    rig.tab_to(Role::Button, ADD_FOREACH);
    rig.press(Key::Enter);
    assert_eq!(rig.selected(), &Selection::Step("foreach-1".to_string()));
    assert_eq!(rig.stored("/version"), 2);
    let made = json!({
        "type": "foreach", "items": "", "max_items": 20, "role": "worker", "prompt": "",
    });
    assert_eq!(rig.stored("/steps/foreach-1"), made);
    assert!(rig.says("Link a step to this one"), "there is no list yet");
}

#[test]
fn its_settings_are_edited() {
    let mut rig = opened_at_each();
    rig.fill(MOST_ITEMS, "12");
    rig.fill(ITEMS_AT_ONCE, "");
    rig.fill(PROMPT, "Read {{item}}");
    rig.fill(ITEM_TIMEOUT, "90");
    let made = json!({
        "type": "foreach", "items": "{{steps.list.output}}", "max_items": 12,
        "role": "builder", "prompt": "Read {{item}}", "timeout_secs": 90,
    });
    assert_eq!(rig.stored("/steps/each"), made);
    assert!(rig.says("{{item}} in the prompt"));
    rig.fill(ITEMS_AT_ONCE, "2");
    assert_eq!(rig.stored("/steps/each/parallel"), 2);
    rig.fill(MOST_ITEMS, "501");
    assert_eq!(rig.stored("/steps/each/max_items"), 12, "too many");
    assert!(rig.says("Use a whole number from 1 to 500"));
}

#[test]
fn changing_between_agent_and_command_asks_nothing_and_can_be_undone() {
    let mut rig = opened_at_each();
    let before = rig.document().text().to_string();
    rig.press_on(Role::RadioButton, "Command");
    let made = json!({
        "type": "foreach", "items": "{{steps.list.output}}", "max_items": 40, "parallel": 3,
        "run": "",
    });
    assert_eq!(rig.stored("/steps/each"), made);
    assert!(rig.is_shown(EACH_BY));
    assert!(rig.says("CODEMASON_ITEM"), "how a command gets the item");
    rig.fill(COMMAND, "cat \"$CODEMASON_ITEM\"");
    assert_eq!(rig.stored("/steps/each/run"), "cat \"$CODEMASON_ITEM\"");
    rig.undo();
    rig.undo();
    assert_eq!(rig.document().text(), before);
}

#[test]
fn the_list_offers_the_steps_before_it_and_the_inputs() {
    let mut rig = opened_at_each();
    assert_eq!(rig.chosen(LIST), "Output of list");
    rig.go_to(Role::ComboBox, LIST);
    rig.press(Key::Enter);
    let (options, _) = rig.menu();
    assert_eq!(options, ["Input files", "Output of list"], "not `after`");
    rig.press(Key::Escape);
    rig.choose(LIST, "Input files");
    assert_eq!(rig.stored("/steps/each/items"), "{{inputs.files}}");

    // What the file has instead stays in sight.
    let mut flow = flow();
    flow["steps"]["each"]["items"] = json!("{{steps.gone.output}}");
    drop(rig);
    let mut rig = open_with(&flow);
    rig.select_step("each");
    assert_eq!(rig.chosen(LIST), "{{steps.gone.output}} (not found)");
}

#[test]
fn the_cost_limit_can_be_set_and_cleared() {
    let mut flow = flow();
    flow["limits"] = json!({});
    let mut rig = open_with(&flow);
    rig.select(Selection::Workflow);
    assert_eq!(rig.text_in(COST), "");
    rig.fill(COST, "2.5");
    assert_eq!(rig.stored("/limits/cost_usd"), 2.5);
    assert!(rig.says("a run can end above"));
    for bad in ["0", "-1", "NaN", "inf", "much"] {
        rig.fill(COST, bad);
        assert_eq!(rig.stored("/limits/cost_usd"), 2.5, "{bad}");
        assert!(rig.says("Use a number that is more than 0"), "{bad}");
    }
    rig.fill(COST, "");
    assert_eq!(rig.stored("/limits/cost_usd"), Value::Null);
}

/// Each key is stored, and the field shows what the file holds then.
#[test]
fn a_cost_can_be_typed_key_by_key() {
    let mut rig = open_with(&flow());
    rig.select(Selection::Workflow);
    for (typed, cost) in [
        ("1.5", 1.5),
        ("10.05", 10.05),
        ("2.50", 2.5),
        ("0.25", 0.25),
    ] {
        rig.fill(COST, "");
        for key in typed.chars() {
            rig.type_text(&key.to_string());
        }
        assert_eq!(rig.stored("/limits/cost_usd"), cost, "{typed}");
    }
}

#[test]
fn the_start_dialog_shows_what_will_run_and_models_without_a_price() {
    let mut rig = open_with(&flow());
    rig.click(RUN);
    rig.settle();
    assert!(rig.app().workflow_question().is_some());
    assert!(rig.says("up to 40 times, 3 at once"));
    assert!(rig.says("Cost limit: $5.00."));
    assert!(rig.says("no known price: `new-model`"));
}

#[test]
fn the_dry_run_offers_done_and_failed_and_says_up_to_40() {
    let mut rig = open_with(&flow());
    rig.click(DRY_RUN);
    assert!(rig.is_shown(&format!("{AGENT_STARTS}: 0 of 50")));
    rig.click("done");
    assert!(rig.is_shown(&format!("{AGENT_STARTS}: up to 40 of 50")));
    assert!(rig.says("up to 40 times, 3 at once"));
    assert!(rig.has_button("done") && rig.has_button("failed"));
    rig.click("failed");
    assert!(rig.is_shown(&format!("{AGENT_STARTS}: up to 40 of 50")));
}

#[test]
fn a_proposal_shows_all_facts_of_the_step() {
    let mut rig = open_with(&flow());
    rig.propose(&json!([
        { "op": "add_step", "id": "more", "step": {
            "type": "foreach", "items": "{{inputs.files}}", "max_items": 9,
            "run": "cat \"$CODEMASON_ITEM\"", "timeout_secs": 30,
        } },
        { "op": "set_step", "id": "each", "step": {
            "type": "foreach", "items": "{{inputs.files}}", "max_items": 500, "parallel": 2,
            "role": "builder", "prompt": "Delete {{item}}",
        } },
        { "op": "set_limits", "limits": { "cost_usd": 100.0 } },
    ]));
    let items = rig.proposal().proposal.items().iter();
    let lines: Vec<_> = items.flat_map(effect_lines).collect();
    let shown: Vec<_> = lines
        .iter()
        .map(|line| {
            let texts = (line.before.as_deref(), line.after.as_deref());
            (line.sign, line.text.as_str(), texts)
        })
        .collect();
    let none = (None, None);
    let wanted = [
        (
            '+',
            "step more: foreach, list {{inputs.files}}, at most 9 items, at once 1, timeout 30 s, command",
            (None, Some("cat \"$CODEMASON_ITEM\"")),
        ),
        (
            '~',
            "step each: list {{inputs.files}} (was: {{steps.list.output}})",
            none,
        ),
        ('~', "step each: at most 500 items (was: 40 items)", none),
        ('~', "step each: at once 2 (was: 3)", none),
        (
            '~',
            "step each: prompt",
            (Some("Look at {{item}}"), Some("Delete {{item}}")),
        ),
        ('~', "limit: most cost in US dollars 100 (was: 5)", none),
    ];
    assert_eq!(shown, wanted);
    for (_, text, _) in wanted {
        assert!(rig.says(text), "{text}");
    }
    assert!(rig.says("Delete {{item}}"));
}
