//! The items of a For each step in the pane of a run: their count on the card, the
//! list with what became of each, the selected one with its session, and the cost of
//! the run.
//!
//! The pane is drawn alone, as in the second half of `test_workflow_panel_gui`.

use codemason_agent::workflow::DisplayStatus;
use codemason_app_core::app::App;
use codemason_app_core::workflow_pane::{ItemKey, RunView};
use codemason_gui::panels::workflow::OPEN_SESSION;
use codemason_storage::{TreeCost, WorkflowPartRow, WorkflowPartStatus, WorkflowStepStatus};
use egui::Key;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::json;

use crate::test_workflow_panel_gui::{WIDE, attempt, painted, pane, show, view};

const ITEMS: &str = "Items of each";

fn part(attempt: u32, number: u32, item: &str, exit: Option<&str>) -> WorkflowPartRow {
    WorkflowPartRow {
        run_id: "run".to_string(),
        step: "each".to_string(),
        attempt,
        number,
        item: json!(item).to_string(),
        status: match exit {
            Some(_) => WorkflowPartStatus::Finished,
            None => WorkflowPartStatus::Pending,
        },
        exit: exit.map(str::to_string),
        output: None,
        reason: None,
        session_id: None,
        started_ms: None,
        ended_ms: None,
    }
}

/// A run whose step `each` has these attempts and items.
fn run_of(attempts: u32, parts: Vec<WorkflowPartRow>, cost: TreeCost) -> RunView {
    let source = json!({
        "version": 2,
        "name": "flow",
        "inputs": { "files": { "required": true } },
        "steps": { "each": {
            "type": "foreach", "items": "{{inputs.files}}", "max_items": 500, "run": "true",
        } },
        "links": [],
    });
    let steps = (1..=attempts).map(|number| {
        let (status, exit) = if number < attempts {
            (WorkflowStepStatus::Finished, Some("failed"))
        } else {
            (WorkflowStepStatus::Running, None)
        };
        attempt("each", number, status, exit)
    });
    let status = DisplayStatus::Running;
    let mut report = view(&source.to_string(), status, steps.collect(), true).report;
    report.parts = parts;
    report.cost = cost;
    RunView::new(report, true)
}

/// Three of eight are done, one has failed and one runs.
fn eight() -> Vec<WorkflowPartRow> {
    let mut parts: Vec<_> = (1..=8)
        .map(|number| {
            let exit = match number {
                2 => Some("failed"),
                1 | 3 | 4 => Some("done"),
                _ => None,
            };
            part(1, number, &format!("docs/{number}.md"), exit)
        })
        .collect();
    parts[1].reason = Some("exit code 7".to_string());
    parts[4].status = WorkflowPartStatus::Running;
    parts
}

fn shown(run: RunView) -> Harness<'static, App> {
    pane(WIDE, |app| show(app, run, "each"))
}

/// The rows of the list `label`, by their names.
fn rows(harness: &Harness<'_, App>, label: &str) -> Vec<String> {
    let list = harness
        .get_by_role_and_label(Role::ListBox, label)
        .rect()
        .expand(1.0);
    let options = harness.query_all_by_role(Role::ListBoxOption);
    options
        .filter(|row| list.contains(row.rect().center()))
        .filter_map(|row| row.accesskit_node().label())
        .collect()
}

fn picked(harness: &Harness<'_, App>) -> Option<(u32, u32)> {
    let item = harness.state().workflow_pane.selected_item();
    item.map(|item| (item.attempt, item.number))
}

/// Presses Tab until the node has the keyboard.
fn tab_to(harness: &mut Harness<'_, App>, role: Role, label: &str) {
    for _ in 0..40 {
        let mut nodes = harness.query_all_by_role_and_label(role, label);
        if nodes.any(|node| node.is_focused()) {
            return;
        }
        drop(nodes);
        harness.key_press(Key::Tab);
        harness.run_steps(2);
    }
    panic!("Tab never reaches {label}");
}

#[test]
fn the_card_shows_3_of_8_1_failed() {
    let harness = shown(run_of(1, eight(), TreeCost::default()));
    let name = "each, 3 of 8, 1 failed, running";
    let card = harness.get_by_role_and_label(Role::Button, name).rect();
    let texts = painted(&harness);
    let count = texts.iter().find(|(text, _)| text == "3 of 8, 1 failed");
    let (_, rect) = count.expect("all of the count is painted");
    assert!(card.contains_rect(*rect), "{rect} in {card}");
}

#[test]
fn the_step_lists_its_items_with_state_and_reason() {
    let harness = shown(run_of(1, eight(), TreeCost::default()));
    let wanted = [
        "1 docs/1.md, done",
        "2 docs/2.md: exit code 7, failed",
        "3 docs/3.md, done",
        "4 docs/4.md, done",
        "5 docs/5.md, running",
        "6 docs/6.md, not started",
        "7 docs/7.md, not started",
        "8 docs/8.md, not started",
    ];
    assert_eq!(rows(&harness, ITEMS), wanted);
}

#[test]
fn an_item_opens_its_session() {
    for by_keyboard in [false, true] {
        let mut parts = eight();
        // There is no such session, so that the App says which one was asked for.
        parts[1].session_id = Some("session-of-2".to_string());
        let mut harness = shown(run_of(1, parts, TreeCost::default()));
        let open = format!("{OPEN_SESSION} of item 2");
        assert!(harness.query_by_label(&open).is_none());
        if by_keyboard {
            tab_to(&mut harness, Role::ListBox, ITEMS);
            for _ in 0..2 {
                harness.key_press(Key::ArrowDown);
                harness.run_steps(2);
            }
            assert_eq!(picked(&harness), Some((1, 2)));
            tab_to(&mut harness, Role::Button, &open);
            harness.key_press(Key::Enter);
        } else {
            let row = "2 docs/2.md: exit code 7, failed";
            harness
                .get_by_role_and_label(Role::ListBoxOption, row)
                .click();
            harness.run_steps(3);
            assert_eq!(picked(&harness), Some((1, 2)));
            harness.get_by_role_and_label(Role::Button, &open).click();
        }
        harness.run_steps(3);
        let error = harness.state().workflow_pane.action_error.as_deref();
        let error = error.expect("it was asked for");
        assert!(error.contains("session-of-2"), "{error}");
    }
}

#[test]
fn an_item_is_shown_as_it_is() {
    let mut parts = eight();
    let item = json!({ "path": "a\nb", "*x*": 1 }).to_string();
    parts[1].item.clone_from(&item);
    let mut harness = shown(run_of(1, parts, TreeCost::default()));
    let key = ItemKey {
        step: "each".to_string(),
        attempt: 1,
        number: 2,
    };
    harness.state_mut().workflow_pane.select_item(Some(key));
    harness.run_steps(3);
    harness.get_by_label("Item 2, failed");
    harness.get_by_label(&item);
    harness.get_by_label("exit code 7");
    assert_eq!(harness.query_all_by_role(Role::Link).count(), 0);
}

#[test]
fn five_hundred_items_draw_only_the_rows_in_view() {
    let parts = (1..=500).map(|n| part(1, n, "same", Some("done")));
    let mut harness = shown(run_of(1, parts.collect(), TreeCost::default()));
    let first = rows(&harness, ITEMS);
    assert_eq!(first[0], "1 same, done");
    let drawn = |harness: &Harness<'_, App>| {
        let rows = harness.query_all_by_role(Role::ListBoxOption);
        rows.count() - 1
    };
    assert!((8..=10).contains(&drawn(&harness)), "{}", drawn(&harness));

    // The last one comes into view when the keyboard goes there.
    tab_to(&mut harness, Role::ListBox, ITEMS);
    harness.key_press(Key::End);
    harness.run_steps(10);
    assert_eq!(picked(&harness), Some((1, 500)));
    let last = rows(&harness, ITEMS);
    assert_eq!(last.last().map(String::as_str), Some("500 same, done"));
    assert!((8..=10).contains(&drawn(&harness)), "{}", drawn(&harness));
}

#[test]
fn an_earlier_attempt_shows_its_own_items() {
    let parts = vec![
        part(1, 1, "old", Some("failed")),
        part(2, 1, "new", Some("done")),
        part(2, 2, "newer", None),
    ];
    let mut harness = shown(run_of(2, parts, TreeCost::default()));
    harness.get_by_role_and_label(Role::Button, "each, 1 of 2, running");
    assert_eq!(
        rows(&harness, ITEMS),
        ["1 new, done", "2 newer, not started"]
    );
    harness.get_by_label("Attempt 1: failed").click();
    harness.run_steps(3);
    assert_eq!(rows(&harness, "Items of attempt 1"), ["1 old, failed"]);
    harness
        .get_by_role_and_label(Role::ListBoxOption, "1 old, failed")
        .click();
    harness.run_steps(3);
    assert_eq!(picked(&harness), Some((1, 1)));
    let new = harness.get_by_role_and_label(Role::ListBoxOption, "1 new, done");
    assert_eq!(new.accesskit_node().is_selected(), Some(false));
}

#[test]
fn the_run_shows_its_cost() {
    let cost = |usd, unpriced: &[&str]| TreeCost {
        usd,
        unpriced: unpriced.iter().map(ToString::to_string).collect(),
    };
    let harness = shown(run_of(1, eight(), cost(1.234, &[])));
    harness.get_by_label("Cost: $1.23");
    let harness = shown(run_of(1, eight(), cost(1.0, &["new-model"])));
    harness.get_by_label("Cost: at least $1.00; no price for new-model");
    let harness = shown(run_of(1, eight(), TreeCost::default()));
    assert!(harness.query_by_label_contains("Cost").is_none());
}
