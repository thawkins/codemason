//! Tests for running the items of a For each step.
//!
//! As in the tests of the runner, a command is held open by a file that the test
//! creates, and tests wait for a stored state, not for a time.

use std::sync::Arc;

use codemason_agent::event::Event;
use codemason_agent::storage::Storage;
use codemason_agent::workflow::RunEnd;
use codemason_storage::{
    WorkflowPartRow, WorkflowPartStatus, WorkflowRunStatus, WorkflowStepStatus,
};
use serde_json::{Value, json};

#[path = "support/workflow_world.rs"]
mod workflow_world;
use workflow_world::*;

/// An item is held open until the test creates `go-<number>`. It also ends when the
/// folder of the test is removed.
const HOLD_ITEM: &str = "while test -f .git && ! test -f go-$CODEMASON_ITEM_NUMBER; \
     do sleep 0.1; done; echo $CODEMASON_ITEM >> order";

/// A command step whose output is `list`.
fn prints(list: &Value) -> Value {
    command(&format!("printf '%s' '{list}'"))
}

/// A For each step over the output of the step `list`, with `more` fields.
fn each(more: Value) -> Value {
    let mut step = json!({
        "type": "foreach",
        "items": "{{steps.list.output}}",
        "max_items": 5,
    });
    for (name, value) in more.as_object().unwrap() {
        step[name] = value.clone();
    }
    step
}

fn agent_each(more: Value) -> Value {
    let mut step = each(json!({ "role": "builder", "prompt": "Look at {{item}}" }));
    for (name, value) in more.as_object().unwrap() {
        step[name] = value.clone();
    }
    step
}

/// The workflow that runs `list` and then `each`.
fn two(list: Value, each: Value) -> Value {
    let steps = json!({ "list": list, "each": each });
    let mut workflow = flow(steps, json!([link("list", "done", "each")]));
    workflow["version"] = json!(2);
    workflow
}

fn parts(w: &World, run: &str) -> Vec<WorkflowPartRow> {
    w.storage.workflow_parts(run).unwrap()
}

/// Number, status and exit of each item.
fn states(w: &World, run: &str) -> Vec<(u32, WorkflowPartStatus, Option<String>)> {
    let parts = parts(w, run).into_iter();
    parts.map(|p| (p.number, p.status, p.exit)).collect()
}

async fn item_reaches(w: &World, run: &str, number: u32, status: WorkflowPartStatus) {
    eventually(&format!("item {number} is {}", status.as_str()), || {
        let parts = parts(w, run);
        let part = parts.iter().rfind(|part| part.number == number);
        part.is_some_and(|part| part.status == status)
    })
    .await;
}

/// The output of the last attempt of `each`, read as JSON.
fn output(w: &World, run: &str) -> Value {
    let attempts = w.attempts(run, "each");
    let output = attempts.last().and_then(|row| row.output.as_deref());
    serde_json::from_str(output.expect("an output")).expect("JSON")
}

/// The reason of the last attempt of `each`, which must have failed.
fn failure(w: &World, run: &str) -> String {
    let attempts = w.attempts(run, "each");
    let last = attempts.last().expect("an attempt");
    assert_eq!(last.exit.as_deref(), Some("failed"));
    last.reason.clone().expect("a reason")
}

fn order(w: &World) -> String {
    let text = std::fs::read_to_string(w.path("order")).unwrap_or_default();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[tokio::test]
async fn every_item_runs_in_order_and_the_output_is_a_list() {
    let w = world(vec![]);
    let run_item = each(json!({ "run": "echo \"$CODEMASON_ITEM\" >> order; echo ok" }));
    let list = prints(&json!(["a", 2, { "x": true }]));
    let handle = w.start(&two(list, run_item)).await;
    let run = handle.run_id.clone();
    assert_eq!(handle.wait().await, RunEnd::Completed);

    assert_eq!(order(&w), r#"a 2 {"x":true}"#);
    let output = output(&w, &run);
    let items: Vec<&Value> = output
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["item"])
        .collect();
    assert_eq!(items, [&json!("a"), &json!(2), &json!({ "x": true })]);
    for result in output.as_array().unwrap() {
        assert_eq!(result["exit"], "done");
        assert!(result["output"].as_str().unwrap().contains("ok"));
    }
    // Every item has a session of its own below the run's.
    let run_session = w.run(&run).run_session_id;
    let mut sessions: Vec<String> = parts(&w, &run)
        .into_iter()
        .map(|part| part.session_id.expect("a session"))
        .collect();
    for id in &sessions {
        let session = w.storage.get_session(id).unwrap().unwrap();
        assert_eq!(session.parent_id.as_deref(), Some(run_session.as_str()));
    }
    sessions.sort();
    sessions.dedup();
    assert_eq!(sessions.len(), 3);
    assert_eq!(w.attempts(&run, "each")[0].session_id, None);
}

#[tokio::test]
async fn a_list_from_an_agent_and_from_an_input() {
    let w = world(vec![
        ScriptedReply::TextOnly("```json\n[\"first\", \"second\"]\n```"),
        ScriptedReply::TextOnly("one"),
        ScriptedReply::TextOnly("two"),
    ]);
    let handle = w.start(&two(agent(), agent_each(json!({})))).await;
    let run = handle.run_id.clone();
    assert_eq!(handle.wait().await, RunEnd::Completed);
    assert!(
        w.request(1).contains("Look at <workflow-item"),
        "{}",
        w.request(1)
    );
    assert!(w.request(1).contains("first") && !w.request(1).contains("second"));
    assert!(w.request(2).contains("second"));
    assert_eq!(output(&w, &run)[1]["output"], "two");
    assert_eq!(w.run(&run).agent_starts, 3);

    // `World::start` gives every input the value `a parser`, which is no list.
    let mut workflow = flow(json!({ "each": each(json!({ "run": "true" })) }), json!([]));
    workflow["version"] = json!(2);
    workflow["inputs"] = json!({ "files": {} });
    workflow["steps"]["each"]["items"] = json!("{{inputs.files}}");
    let handle = w.start(&workflow).await;
    let run = handle.run_id.clone();
    handle.wait().await;
    assert!(failure(&w, &run).starts_with("the list is not a JSON array"));

    w.save(&workflow);
    let loaded = w.service.load("flow").unwrap();
    let inputs = [("files".to_string(), r#"["x"]"#.to_string())].into();
    let mode = codemason_agent::workflow::PromptMode::Never;
    let handle = w.service.start(&loaded, inputs, None, mode).await.unwrap();
    let run = handle.run_id.clone();
    assert_eq!(handle.wait().await, RunEnd::Completed);
    assert_eq!(output(&w, &run)[0]["item"], "x");
}

#[tokio::test]
async fn a_bad_list_fails_the_step_and_runs_nothing() {
    let w = world(vec![]);
    for (list, reason) in [
        (
            json!([1, 2, 3, 4, 5, 6]),
            "the list has 6 items, max_items is 5",
        ),
        (json!([1, null]), "item 2 of the list is null"),
        (json!({ "a": 1 }), "the list is not a JSON array"),
    ] {
        let run_item = each(json!({ "run": "touch marker" }));
        let handle = w.start(&two(prints(&list), run_item)).await;
        let run = handle.run_id.clone();
        assert!(matches!(handle.wait().await, RunEnd::Failed { .. }));
        let why = failure(&w, &run);
        assert!(why.starts_with(reason), "{why}");
        assert_eq!(parts(&w, &run), []);
    }
    assert!(!w.path("marker").exists());
}

/// The shell hides what looks like a secret, and some file names do: an item for a file
/// that does not exist would do harm.
#[tokio::test]
async fn a_list_with_a_hidden_part_runs_nothing() {
    let w = world(vec![]);
    let list = json!(["a.md", "docs/task_list_for_the_next_release.md"]);
    let run_item = each(json!({ "run": "touch marker" }));
    let handle = w.start(&two(prints(&list), run_item)).await;
    let run = handle.run_id.clone();
    assert!(matches!(handle.wait().await, RunEnd::Failed { .. }));
    let why = failure(&w, &run);
    assert!(
        why.starts_with("the list has a part that was hidden"),
        "{why}"
    );
    assert_eq!(parts(&w, &run), []);
    assert!(!w.path("marker").exists());
}

#[tokio::test]
async fn an_empty_list_is_done() {
    let w = world(vec![]);
    let run_item = each(json!({ "run": "touch marker" }));
    let handle = w.start(&two(prints(&json!([])), run_item)).await;
    let run = handle.run_id.clone();
    assert_eq!(handle.wait().await, RunEnd::Completed);
    assert_eq!(output(&w, &run), json!([]));
    assert!(!w.path("marker").exists());
}

#[tokio::test]
async fn one_failed_item_of_three_does_not_stop_the_others() {
    let w = world(vec![]);
    let run_item = each(json!({ "run": "test \"$CODEMASON_ITEM\" != b" }));
    let handle = w
        .start(&two(prints(&json!(["a", "b", "c"])), run_item))
        .await;
    let run = handle.run_id.clone();
    assert!(matches!(handle.wait().await, RunEnd::Failed { .. }));
    let exits: Vec<_> = states(&w, &run).into_iter().filter_map(|s| s.2).collect();
    assert_eq!(exits, ["done", "failed", "done"]);
    assert_eq!(
        failure(&w, &run),
        "1 of 3 items failed; item 2: exit code 1"
    );
    assert_eq!(output(&w, &run)[1]["exit"], "failed");
}

#[tokio::test]
async fn an_item_that_cannot_be_a_variable_fails_alone() {
    let w = world(vec![ScriptedReply::TextOnly(r#"["a", "b\u0000c", "d"]"#)]);
    let handle = w.start(&two(agent(), each(json!({ "run": "true" })))).await;
    let run = handle.run_id.clone();
    handle.wait().await;
    let exits: Vec<_> = states(&w, &run).into_iter().filter_map(|s| s.2).collect();
    assert_eq!(exits, ["done", "failed", "done"]);
    assert!(failure(&w, &run).contains("zero byte"));
}

/// Of the limits of the step and of the run the smaller one holds, and another step
/// takes a place too.
#[test]
fn the_limits_of_the_step_and_of_the_run_are_kept() {
    block_on(async {
        for (of_step, of_run, beside, most) in [(2, 8, false, 2), (3, 2, false, 2), (3, 2, true, 1)]
        {
            let w = world(vec![]);
            let run_item = each(json!({ "run": HOLD_ITEM, "parallel": of_step }));
            let mut workflow = two(prints(&json!(["a", "b", "c"])), run_item);
            workflow["limits"] = json!({ "parallel": of_run });
            if beside {
                workflow["steps"]["beside"] = command(HOLD);
            }
            let handle = w.start(&workflow).await;
            let run = handle.run_id.clone();
            item_reaches(&w, &run, most, WorkflowPartStatus::Running).await;
            w.beats(&run, 3).await;
            let running = |s: &(u32, WorkflowPartStatus, _)| s.1 == WorkflowPartStatus::Running;
            let count = states(&w, &run).iter().filter(|s| running(s)).count();
            assert_eq!(count, most as usize, "{of_step} {of_run} {beside}");

            // A free place is taken by the next item.
            w.create("go-1");
            item_reaches(&w, &run, most + 1, WorkflowPartStatus::Running).await;
            for go in ["go", "go-2", "go-3"] {
                w.create(go);
            }
            assert_eq!(handle.wait().await, RunEnd::Completed);
        }
    });
}

#[tokio::test]
async fn the_agent_limit_in_the_middle_of_a_list() {
    let w = world(vec![
        ScriptedReply::TextOnly("one"),
        ScriptedReply::TextOnly("two"),
    ]);
    let mut workflow = two(prints(&json!(["a", "b", "c"])), agent_each(json!({})));
    workflow["limits"] = json!({ "agent_starts": 2 });
    let handle = w.start(&workflow).await;
    let run = handle.run_id.clone();
    let reason = "agent limit reached".to_string();
    assert_eq!(handle.wait().await, RunEnd::Failed { reason });
    use WorkflowPartStatus::{Cancelled, Finished};
    let done = Some("done".to_string());
    assert_eq!(
        states(&w, &run),
        [
            (1, Finished, done.clone()),
            (2, Finished, done),
            (3, Cancelled, None)
        ]
    );
    assert_eq!(w.request_count(), 2);
}

#[test]
fn a_resume_runs_only_the_unfinished_items() {
    block_on(async {
        let w = world(vec![]);
        // The second item fails, the third is held open.
        let command = format!(
            "test $CODEMASON_ITEM_NUMBER = 2 && {{ echo b >> order; exit 1; }}; {HOLD_ITEM}"
        );
        let run_item = each(json!({ "run": command }));
        let handle = w
            .start(&two(prints(&json!(["a", "b", "c", "d"])), run_item))
            .await;
        let run = handle.run_id.clone();
        w.create("go-1");
        item_reaches(&w, &run, 3, WorkflowPartStatus::Running).await;
        w.take_over(&run, "dead", 0);
        assert_eq!(handle.wait().await, RunEnd::LostOwnership);
        assert_eq!(order(&w), "a b");

        w.create("go-3");
        w.create("go-4");
        let handle = w.resume(&run).await.unwrap();
        assert!(matches!(handle.wait().await, RunEnd::Failed { .. }));
        assert_eq!(order(&w), "a b c d", "finished items do not run again");
        let attempts: Vec<u32> = parts(&w, &run).iter().map(|part| part.attempt).collect();
        assert_eq!(attempts, [2, 2, 2, 2]);
        assert_eq!(
            failure(&w, &run),
            "1 of 4 items failed; item 2: exit code 1"
        );
        assert_eq!(output(&w, &run).as_array().unwrap().len(), 4);
        assert_eq!(w.attempts(&run, "list").len(), 1);
    });
}

#[tokio::test]
async fn a_repeat_reads_a_new_list() {
    let w = world(vec![]);
    let mut workflow = two(
        command("if test -f again; then echo '[\"c\"]'; else echo '[\"a\", \"b\"]'; fi"),
        each(json!({ "run": "echo $CODEMASON_ITEM >> order" })),
    );
    workflow["steps"]["check"] = json!({
        "type": "check",
        "run": "test -f again || { touch again; exit 1; }",
        "repeat": { "from": "list", "max_attempts": 2 },
    });
    workflow["links"] = json!([link("list", "done", "each"), link("each", "done", "check")]);
    let handle = w.start(&workflow).await;
    let run = handle.run_id.clone();
    assert_eq!(handle.wait().await, RunEnd::Completed);
    assert_eq!(order(&w), "a b c");
    let of: Vec<_> = parts(&w, &run)
        .iter()
        .map(|p| (p.attempt, p.number))
        .collect();
    assert_eq!(of, [(1, 1), (1, 2), (2, 1)], "the earlier items are kept");
}

#[test]
fn a_cancel_stops_items_and_starts_none() {
    block_on(async {
        let w = world(vec![]);
        let run_item = each(json!({ "run": HOLD_ITEM }));
        let handle = w.start(&two(prints(&json!(["a", "b"])), run_item)).await;
        let run = handle.run_id.clone();
        item_reaches(&w, &run, 1, WorkflowPartStatus::Running).await;
        w.service.cancel(&run).await.unwrap();
        assert_eq!(handle.wait().await, RunEnd::Cancelled);
        let cancelled = WorkflowPartStatus::Cancelled;
        assert_eq!(
            states(&w, &run),
            [(1, cancelled, None), (2, cancelled, None)]
        );
        assert_eq!(w.run(&run).status, WorkflowRunStatus::Cancelled);
        assert_eq!(order(&w), "");
    });
}

#[test]
fn a_lost_run_stores_no_late_result() {
    block_on(async {
        let w = world(vec![]);
        let run_item = each(json!({ "run": HOLD_ITEM }));
        let handle = w.start(&two(prints(&json!(["a", "b"])), run_item)).await;
        let run = handle.run_id.clone();
        item_reaches(&w, &run, 1, WorkflowPartStatus::Running).await;
        w.take_over(&run, "other", chrono::Utc::now().timestamp_millis());
        w.create("go-1");
        assert_eq!(handle.wait().await, RunEnd::LostOwnership);
        use WorkflowPartStatus::{Interrupted, Pending};
        assert_eq!(
            states(&w, &run),
            [(1, Interrupted, None), (2, Pending, None)]
        );
    });
}

#[test]
fn an_approval_beside_the_step_can_be_decided_meanwhile() {
    block_on(async {
        let w = world(vec![]);
        let run_item = each(json!({ "run": HOLD_ITEM }));
        let mut workflow = two(prints(&json!(["a"])), run_item);
        workflow["steps"]["ask"] = approval();
        workflow["steps"]["mark"] = command("touch marker");
        workflow["links"] = json!([
            link("list", "done", "each"),
            link("ask", "approved", "mark")
        ]);
        let handle = w.start(&workflow).await;
        let run = handle.run_id.clone();
        item_reaches(&w, &run, 1, WorkflowPartStatus::Running).await;
        w.approve(&run, None).await.unwrap();
        w.reaches(&run, "mark", WorkflowStepStatus::Finished).await;
        assert!(w.path("marker").exists());
        w.create("go-1");
        assert_eq!(handle.wait().await, RunEnd::Completed);
    });
}

/// A frontend must be able to tell the end of an item from the end of its step.
#[tokio::test]
async fn the_events_of_an_item_name_it_and_its_session() {
    let w = world(vec![]);
    let mut events = w.events();
    let handle = w
        .start(&two(prints(&json!(["a"])), each(json!({ "run": "true" }))))
        .await;
    let run = handle.run_id.clone();
    assert_eq!(handle.wait().await, RunEnd::Completed);
    let mut of_step = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let Event::WorkflowRunUpdated {
            step_id: Some(step),
            step_session_id,
            item,
            status,
            ..
        } = event
            && step == "each"
        {
            of_step.push((item, step_session_id, status));
        }
    }
    let session = parts(&w, &run)[0].session_id.clone();
    let event =
        |item, session: &Option<String>, status: &str| (item, session.clone(), status.to_string());
    assert_eq!(
        of_step,
        [
            event(None, &None, "running"),
            event(Some(1), &None, "running"),
            event(Some(1), &session, "running"),
            event(Some(1), &session, "done"),
            event(None, &None, "done"),
        ]
    );
}

/// The app was closed between the end of the last item and the end of the step.
#[test]
fn a_resume_with_every_item_finished_only_stores_the_result() {
    block_on(async {
        let dir = folder();
        let storage = Arc::new(Storage::open(&dir.path().join("runs.db")).unwrap());
        let w = open(dir, scripted(vec![]), storage, 4);
        let run_item = each(json!({ "run": HOLD_ITEM }));
        let handle = w.start(&two(prints(&json!(["a"])), run_item)).await;
        let run = handle.run_id.clone();
        item_reaches(&w, &run, 1, WorkflowPartStatus::Running).await;
        w.take_over(&run, "dead", 0);
        assert_eq!(handle.wait().await, RunEnd::LostOwnership);
        w.sql("UPDATE workflow_step_parts SET status = 'finished', exit = 'done', output = 'x'");
        let handle = w.resume(&run).await.unwrap();
        assert_eq!(handle.wait().await, RunEnd::Completed);
        assert_eq!(
            output(&w, &run),
            json!([{ "item": "a", "exit": "done", "output": "x" }])
        );
        assert_eq!(order(&w), "");
    });
}
