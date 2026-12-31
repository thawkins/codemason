//! What the form for a scheduled job says of a For each step and a cost limit.

#![allow(unsafe_code)]
// The lock of the environment is held across the async test bodies on purpose.
#![allow(clippy::await_holding_lock)]
// The fixture owns the lock guard, so its futures stay on the test thread.
#![allow(clippy::future_not_send)]

#[path = "workflow_support/mod.rs"]
mod workflow_support;

use std::time::{Duration, Instant};

use serde_json::json;

use workflow_support::Fixture;

#[tokio::test]
async fn the_job_form_shows_a_foreach_step_and_the_cost_limit() {
    let mut fixture = Fixture::new();
    let mut workflow = json!({
        "version": 2,
        "name": "nightly",
        "inputs": { "list": { "required": true } },
        "roles": { "builder": { "agent": "general" } },
        "limits": { "cost_usd": 5.0 },
        "steps": { "each": {
            "type": "foreach", "items": "{{inputs.list}}", "max_items": 40, "parallel": 3,
            "role": "builder", "prompt": "{{item}}",
        } },
        "links": [],
    });
    for by in ["agent \"general\"", "command: cargo test"] {
        fixture.save(&workflow);
        fixture.app.read_workflow_choices();
        let deadline = Instant::now() + Duration::from_secs(30);
        let choices = loop {
            if let Some(read) = fixture.app.workflow_choices() {
                break read.to_vec();
            }
            assert!(Instant::now() < deadline, "the workflows are never read");
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        let choice = choices.iter().find(|c| c.name == "nightly").unwrap();
        assert_eq!(choice.problem, None);
        assert_eq!(
            choice.runs[0],
            format!("each: up to 40 times, 3 at once: {by}")
        );
        assert!(
            choice.runs[1].starts_with("cost limit: $5.00, "),
            "{:?}",
            choice.runs
        );
        assert_eq!(choice.runs.len(), 2);
        let each = workflow["steps"]["each"].as_object_mut().unwrap();
        each.remove("role");
        each.remove("prompt");
        each.insert("run".into(), json!("cargo test"));
    }
}
