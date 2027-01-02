//! Tests for running a condition step.
//!
//! As in the tests of the runner, a command is held open by a file that the test
//! creates, and tests wait for a stored state, not for a time.

use std::sync::Arc;
use std::time::Duration;

use codemason_agent::storage::Storage;
use codemason_agent::workflow::{RunEnd, Timing, WorkflowService};
use codemason_storage::WorkflowStepStatus;
use serde_json::{Value, json};

#[path = "support/workflow_world.rs"]
mod workflow_world;
use workflow_world::*;

fn condition(value: &str, compare: &str, with: Value) -> Value {
    json!({ "type": "condition", "value": value, "compare": compare, "with": with })
}

/// Whether the output of `test` is at least 80.
fn enough() -> Value {
    condition("{{steps.test.output}}", "at_least", json!(80))
}

/// A workflow that can have conditions, with the input `x`, which is `a parser`.
fn flow4(steps: Value, links: Value) -> Value {
    let mut workflow = flow(steps, links);
    workflow["version"] = json!(4);
    workflow["inputs"] = json!({ "x": { "required": true } });
    workflow
}

/// `test`, then the condition `c`, which leads to `good`, `bad` or nothing.
fn two_ways(test: Value, on: &str, c: Value) -> Value {
    flow4(
        json!({ "test": test, "c": c, "good": command("echo g"), "bad": command("echo b") }),
        json!([
            link("test", on, "c"),
            link("c", "yes", "good"),
            link("c", "no", "bad"),
        ]),
    )
}

/// The exit and the reason of the last attempt of `step`.
fn answer(w: &World, run: &str, step: &str) -> (String, String) {
    let attempts = w.attempts(run, step);
    let last = attempts.last().expect("an attempt");
    assert_eq!(last.output, last.reason, "the output is the reason");
    (
        last.exit.clone().expect("an exit"),
        last.reason.clone().expect("a reason"),
    )
}

fn ran(w: &World, run: &str, step: &str) -> bool {
    !w.attempts(run, step).is_empty()
}

fn pair(exit: &str, reason: &str) -> (String, String) {
    (exit.to_string(), reason.to_string())
}

#[tokio::test]
async fn a_number_from_a_command_chooses_the_path() {
    for (number, exit, reason) in [
        ("85", "yes", "85 is at least 80"),
        ("75", "no", "75 is not at least 80"),
    ] {
        let w = world(vec![]);
        let test = command(&format!("echo {number}; echo careful >&2"));
        let handle = w.start(&two_ways(test, "done", enough())).await;
        let run = handle.run_id.clone();
        assert_eq!(handle.wait().await, RunEnd::Completed);
        assert_eq!(answer(&w, &run, "c"), pair(exit, reason));
        assert_eq!(ran(&w, &run, "good"), exit == "yes");
        assert_eq!(ran(&w, &run, "bad"), exit == "no");
    }
}

/// The `Bash` tool leaves out the middle of a long output, and says so in its own
/// words.
#[tokio::test]
async fn a_word_that_was_cut_out_of_a_long_output_is_uncertain() {
    let w = world(vec![]);
    let test = command("seq 1 9000; echo blocker; seq 1 9000");
    let has = condition("{{steps.test.output}}", "contains", json!("blocker"));
    let handle = w.start(&two_ways(test, "done", has)).await;
    let run = handle.run_id.clone();
    assert!(matches!(handle.wait().await, RunEnd::Failed { .. }));
    let (exit, reason) = answer(&w, &run, "c");
    assert_eq!(exit, "uncertain", "{reason}");
    assert!(reason.contains("too long"), "{reason}");
}

#[tokio::test]
async fn a_field_of_an_agents_reply_chooses_the_path() {
    let reply = "```json\n{\"kind\":{\"name\":\"bug\"}}\n```";
    let w = world(vec![ScriptedReply::TextOnly(reply)]);
    let mut kind = condition("{{steps.test.output}}", "is", json!("bug"));
    kind["field"] = json!("kind.name");
    let handle = w.start(&two_ways(agent(), "done", kind)).await;
    let run = handle.run_id.clone();
    assert_eq!(handle.wait().await, RunEnd::Completed);
    assert_eq!(answer(&w, &run, "c"), pair("yes", r#""bug" is "bug""#));
    assert!(ran(&w, &run, "good"));
}

#[test]
fn a_command_that_timed_out_is_uncertain_and_fails_the_run() {
    block_on(async {
        let w = world(vec![]);
        let mut test = command(HOLD);
        test["timeout_secs"] = json!(1);
        let not = condition("{{steps.test.output}}", "is_not", json!("x"));
        let handle = w.start(&two_ways(test, "failed", not)).await;
        let run = handle.run_id.clone();
        assert!(matches!(handle.wait().await, RunEnd::Failed { .. }));
        let (exit, reason) = answer(&w, &run, "c");
        assert_eq!(exit, "uncertain");
        assert!(reason.contains("no exit code"), "{reason}");
        assert!(!ran(&w, &run, "good") && !ran(&w, &run, "bad"));
    });
}

#[tokio::test]
async fn a_linked_uncertain_goes_on() {
    let w = world(vec![]);
    let mut workflow = two_ways(command("echo none"), "done", enough());
    workflow["steps"]["ask"] = command("echo a");
    let links = workflow["links"].as_array_mut().unwrap();
    links.push(link("c", "uncertain", "ask"));
    let handle = w.start(&workflow).await;
    let run = handle.run_id.clone();
    assert_eq!(handle.wait().await, RunEnd::Completed);
    let expected = pair("uncertain", r#""none" is not a number"#);
    assert_eq!(answer(&w, &run, "c"), expected);
    assert!(ran(&w, &run, "ask"));
}

#[tokio::test]
async fn a_step_that_did_not_run_is_uncertain() {
    let w = world(vec![]);
    // `fix` is skipped, as `test` does not fail.
    let workflow = flow4(
        json!({
            "test": command("echo ok"),
            "fix": command("echo fixed"),
            "c": condition("{{steps.fix.output}}", "is_not", json!("fixed")),
        }),
        json!([
            link("test", "failed", "fix"),
            link("test", "done", "c"),
            link("fix", "done", "c"),
        ]),
    );
    let handle = w.start(&workflow).await;
    let run = handle.run_id.clone();
    assert!(matches!(handle.wait().await, RunEnd::Failed { .. }));
    let expected = pair("uncertain", "the step `fix` did not run");
    assert_eq!(answer(&w, &run, "c"), expected);
}

/// The workflow in which `a`, `b` and `c` follow each other, beside `long`.
fn row_beside(long: Value) -> Value {
    let parser = || condition("{{inputs.x}}", "contains", json!("parser"));
    let mut workflow = flow4(
        json!({
            "a": parser(), "b": parser(), "c": parser(), "after": command("echo x"),
            "long": long,
        }),
        json!([
            link("a", "yes", "b"),
            link("b", "yes", "c"),
            link("c", "yes", "after")
        ]),
    );
    workflow["limits"] = json!({ "parallel": 1 });
    workflow
}

#[test]
fn a_row_of_conditions_waits_for_no_place_and_no_tick() {
    block_on(async {
        let mut w = world(vec![]);
        // So long that the test would fail if an answer waited for it.
        let timing = Timing {
            tick: Duration::from_secs(600),
            stale_after: Duration::from_secs(3600),
        };
        let folder = w.dir.path().to_path_buf();
        w.service = WorkflowService::new(Arc::clone(&w.processor), folder).with_timing(timing);
        let handle = w.start(&row_beside(command(HOLD))).await;
        let run = handle.run_id.clone();
        w.reaches(&run, "c", WorkflowStepStatus::Finished).await;
        let long = w.attempts(&run, "long");
        assert_eq!(long[0].status, WorkflowStepStatus::Running);
        assert!(!ran(&w, &run, "after"), "a command needs a place");
        w.create("go");
        assert_eq!(handle.wait().await, RunEnd::Completed);
        assert!(ran(&w, &run, "after"));
    });
}

#[tokio::test]
async fn it_starts_no_session_and_no_agent() {
    let w = world(vec![]);
    let mut events = w.events();
    let handle = w.start(&row_beside(command("echo x"))).await;
    let run = handle.run_id.clone();
    assert_eq!(handle.wait().await, RunEnd::Completed);
    assert_eq!(w.request_count(), 0);
    for step in ["a", "b", "c"] {
        let attempts = w.attempts(&run, step);
        assert_eq!(attempts.len(), 1);
        assert_eq!(attempts[0].session_id, None);
    }
    let mut of_a = updates(&mut events);
    of_a.retain(|(step, ..)| step.as_deref() == Some("a"));
    let reason = r#""a parser" contains "parser""#.to_string();
    let step = || Some("a".to_string());
    assert_eq!(
        of_a,
        [
            (step(), "running".into(), None),
            (step(), "yes".into(), Some(reason)),
        ]
    );
}

#[tokio::test]
async fn used_up_agent_starts_do_not_stop_it() {
    let w = world(vec![ScriptedReply::TextOnly("90")]);
    let mut workflow = two_ways(agent(), "done", enough());
    workflow["limits"] = json!({ "agent_starts": 1 });
    let handle = w.start(&workflow).await;
    let run = handle.run_id.clone();
    assert_eq!(handle.wait().await, RunEnd::Completed);
    assert!(ran(&w, &run, "good"));
}

#[tokio::test]
async fn a_later_prompt_reads_the_reason() {
    let w = world(vec![ScriptedReply::TextOnly("fine")]);
    let mut workflow = two_ways(command("echo 75"), "done", enough());
    workflow["steps"]["bad"] = agent();
    workflow["steps"]["bad"]["prompt"] = json!("Why: {{steps.c.output}}");
    let handle = w.start(&workflow).await;
    assert_eq!(handle.wait().await, RunEnd::Completed);
    assert!(w.request(0).contains("75 is not at least 80"));
}

/// Starts a run that holds at `good`, lets it be lost there, and returns its id.
async fn lost_at_good(w: &World) -> String {
    let mut workflow = two_ways(command("echo 85"), "done", enough());
    workflow["steps"]["good"] = command(HOLD);
    let handle = w.start(&workflow).await;
    let run = handle.run_id.clone();
    w.reaches(&run, "good", WorkflowStepStatus::Running).await;
    w.take_over(&run, "dead", 0);
    assert_eq!(handle.wait().await, RunEnd::LostOwnership);
    w.create("go");
    run
}

#[test]
fn a_resumed_run_keeps_the_answer() {
    block_on(async {
        let w = world(vec![]);
        let run = lost_at_good(&w).await;
        let handle = w.resume(&run).await.unwrap();
        assert_eq!(handle.wait().await, RunEnd::Completed);
        assert_eq!(w.attempts(&run, "c").len(), 1);
    });
}

#[test]
fn a_condition_left_running_is_decided_by_a_resume() {
    block_on(async {
        let dir = folder();
        let storage = Arc::new(Storage::open(&dir.path().join("runs.db")).unwrap());
        let w = open(dir, scripted(vec![]), storage, 4);
        let run = lost_at_good(&w).await;
        // As if the app had ended between the start and the answer.
        w.sql("DELETE FROM workflow_steps WHERE step = 'good'");
        w.sql(
            "UPDATE workflow_steps SET status = 'interrupted', exit = NULL, output = NULL, \
             reason = NULL, finish_order = NULL WHERE step = 'c'",
        );
        let handle = w.resume(&run).await.unwrap();
        assert_eq!(handle.wait().await, RunEnd::Completed);
        assert_eq!(w.attempts(&run, "c").len(), 2);
        assert_eq!(answer(&w, &run, "c"), pair("yes", "85 is at least 80"));
        assert!(ran(&w, &run, "good"));
    });
}

#[test]
fn a_lost_run_stores_no_answer() {
    block_on(async {
        let w = world(vec![]);
        let test = command(&format!("{HOLD}; echo 85"));
        let handle = w.start(&two_ways(test, "done", enough())).await;
        let run = handle.run_id.clone();
        w.reaches(&run, "test", WorkflowStepStatus::Running).await;
        w.take_over(&run, "other", chrono::Utc::now().timestamp_millis());
        w.create("go");
        assert_eq!(handle.wait().await, RunEnd::LostOwnership);
        assert!(!ran(&w, &run, "c"));
    });
}
