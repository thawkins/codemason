//! The workflow pane for a Team step: what a resume does to the team, and what
//! the person sees of it. The pane helpers are those of `test_workflow_panel_gui`.

use codemason_agent::workflow::DisplayStatus;
use codemason_storage::WorkflowStepStatus;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::test_workflow_panel_gui::{WIDE, attempt, pane, show, view};

/// A run with one Team step, `crew`.
fn team_source() -> String {
    json!({
        "version": 2,
        "name": "flow",
        "steps": {
            "crew": { "type": "team", "blueprint": "pair", "context": "Look." },
        },
        "links": [],
    })
    .to_string()
}

/// A resume of an interrupted team says that the team begins again.
#[test]
fn resume_says_that_the_team_begins_again() {
    let steps = vec![attempt("crew", 1, WorkflowStepStatus::Interrupted, None)];
    let run = view(&team_source(), DisplayStatus::Interrupted, steps, true);
    let harness = pane(WIDE, |app| show(app, run, "crew"));
    harness.get_by_label_contains("the team begins again");
}
