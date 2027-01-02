//! A condition in the app: adding one, what its card says, and the form for a
//! scheduled job.

#![allow(unsafe_code)]
// The lock of the environment is held across the async test bodies on purpose.
#![allow(clippy::await_holding_lock)]
// The fixture owns the lock guard, so its futures stay on the test thread.
#![allow(clippy::future_not_send)]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use codemason_agent::workflow::{Scope, WorkflowFile};
use codemason_app_core::workflow_editor::{Document, Severity, StepKind};
use codemason_app_core::workflow_pane::card_kind;
use codemason_workflow::Step;
use serde_json::{Value, json};

#[path = "workflow_support/mod.rs"]
mod workflow_support;

use workflow_support::Fixture;

fn step(value: Value) -> Step {
    serde_json::from_value(value).expect("a step")
}

fn coverage() -> Value {
    json!({
        "type": "condition", "value": "{{inputs.report}}", "field": "coverage.lines",
        "compare": "at_least", "with": 80,
    })
}

/// `workflow`, open in the editor.
fn open(workflow: &Value) -> Document {
    let file = WorkflowFile {
        name: "flow".to_string(),
        path: PathBuf::from("/project/.codemason/workflows/flow.json"),
        scope: Scope::Project,
    };
    let agents = vec!["general".to_string()];
    Document::open(file, workflow.to_string(), agents).expect("it parses")
}

#[test]
fn a_new_condition_says_what_is_missing() {
    let mut document = open(&json!({
        "version": 1, "name": "flow", "links": [],
        "steps": { "list": { "type": "command", "run": "ls" } },
    }));
    document.add_step(StepKind::Condition).expect("added");
    let file: Value = serde_json::from_str(document.text()).expect("json");
    assert_eq!(file["version"], 4);
    let made = json!({ "type": "condition", "value": "", "compare": "is", "with": "" });
    assert_eq!(file["steps"]["condition-1"], made);
    let mut issues = document.issues().iter();
    assert!(issues.any(|issue| {
        issue.step.as_deref() == Some("condition-1") && issue.severity == Severity::Error
    }));
}

/// A new step of that name would be read by the condition.
#[test]
fn a_new_step_does_not_take_a_name_that_a_condition_reads() {
    let mut document = open(&json!({
        "version": 4, "name": "flow", "links": [],
        "steps": { "c": {
            "type": "condition", "value": "{{steps.command-1.output}}",
            "compare": "is", "with": "x",
        } },
    }));
    document.add_step(StepKind::Command).expect("added");
    assert!(document.workflow().steps.contains_key("command-2"));
}

#[test]
fn its_card_says_what_it_compares() {
    assert_eq!(
        card_kind(&step(coverage())),
        "coverage.lines is at least 80"
    );
    let new = json!({ "type": "condition", "value": "", "compare": "is", "with": "" });
    assert_eq!(card_kind(&step(new)), "condition");
    let other = json!({ "type": "command", "run": "ls" });
    assert_eq!(card_kind(&step(other)), "command");
}

#[test]
fn a_hidden_sign_in_a_condition_is_written_out_on_its_card() {
    let mut turned = coverage();
    turned["field"] = json!("a\u{202e}b");
    assert!(!card_kind(&step(turned)).contains('\u{202e}'));
}

#[tokio::test]
async fn the_job_form_says_what_is_compared() {
    let mut f = Fixture::new();
    f.save(&json!({
        "version": 4, "name": "nightly", "links": [],
        "inputs": { "report": { "required": true } },
        "steps": { "enough": coverage() },
    }));
    f.app.read_workflow_choices();
    let deadline = Instant::now() + Duration::from_secs(30);
    let choices = loop {
        if let Some(read) = f.app.workflow_choices() {
            break read.to_vec();
        }
        assert!(Instant::now() < deadline, "the workflows are never read");
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let choice = choices.iter().find(|c| c.name == "nightly").expect("it");
    assert_eq!(choice.problem, None);
    assert_eq!(
        choice.runs,
        ["enough: goes on by whether coverage.lines is at least 80"]
    );
}
