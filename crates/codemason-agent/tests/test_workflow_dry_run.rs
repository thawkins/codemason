//! A dry run takes the path of the real runner.
//!
//! `DryRun` repeats the start rules of the runner, so these tests are what
//! keeps the two from drifting apart. Each one runs a workflow for real and
//! then gives the real exits, in their finish order, to a dry run. Steps that
//! run at once are held by a file each, so that they finish one at a time.

use std::time::{Duration, Instant};

use codemason_agent::workflow::steps::PromptMode;
use codemason_agent::workflow::{Decided, RunEnd};
use codemason_storage::WorkflowStepStatus;
use codemason_workflow::{DryEnd, DryRun, Exit};
use serde_json::{Value, json};

#[path = "support/workflow_world.rs"]
mod workflow_world;
use workflow_world::*;

/// What the real run does next, and what is waited for before the next act.
#[derive(Clone, Copy)]
enum Act {
    /// Lets the command `held(step)` end.
    Release(&'static str),
    /// Waits for a step that ends by itself.
    Finish(&'static str),
    /// Answers the approval `step`. `beside` is a step that runs meanwhile;
    /// without one the run only waits, and the answer continues it.
    Decide {
        step: &'static str,
        approve: bool,
        beside: Option<&'static str>,
    },
}

/// A step that ended, if any, and the steps that started before the next one
/// ended.
type Group = (Option<(String, Exit)>, Vec<String>);

/// A command step that runs until [`Act::Release`] of `step`.
fn held(step: &str) -> Value {
    command(&HOLD.replace("-f go", &format!("-f go-{step}")))
}

fn agent_check() -> Value {
    json!({ "type": "check", "role": "builder", "prompt": "ok?" })
}

fn command_check(run: &str) -> Value {
    json!({ "type": "check", "run": run })
}

fn repeating(mut check: Value, from: &str, max_attempts: u32) -> Value {
    check["repeat"] = json!({ "from": from, "max_attempts": max_attempts });
    check
}

fn owned(steps: Vec<&str>) -> Vec<String> {
    steps.into_iter().map(str::to_owned).collect()
}

/// Every step the run started, in order.
fn starts(path: &[Group]) -> Vec<&str> {
    path.iter()
        .flat_map(|(_, started)| started.iter().map(String::as_str))
        .collect()
}

/// Runs `workflow` for real and then as a dry run with the same exits, and
/// asserts that both start the same steps after each finished one, count the
/// same agent starts and end the same way.
///
/// `unshown` are the approvals that the real run asks in the very pass that
/// fails it for the agent limit: a dry run ends there and never shows them.
///
/// Returns the path of the real run and the end of the dry run.
async fn agrees(
    w: &World,
    workflow: &Value,
    acts: &[Act],
    unshown: &[&str],
) -> (Vec<Group>, DryEnd) {
    let mut events = w.events();
    let mut handle = Some(w.start(workflow).await);
    let run = handle.as_ref().unwrap().run_id.clone();
    let mut told = Vec::new();
    let mut read = 0;

    for act in acts {
        let step = match *act {
            Act::Finish(step) => step,
            Act::Release(step) => {
                w.reaches(&run, step, WorkflowStepStatus::Running).await;
                w.create(&format!("go-{step}"));
                step
            }
            Act::Decide {
                step,
                approve,
                beside,
            } => {
                w.reaches(&run, step, WorkflowStepStatus::Waiting).await;
                match beside {
                    Some(other) => w.reaches(&run, other, WorkflowStepStatus::Running).await,
                    None => assert_eq!(handle.take().unwrap().wait().await, RunEnd::Waiting),
                }
                let decided = w
                    .service
                    .decide(&run, Some(step), None, approve, "", PromptMode::Never)
                    .await;
                match (beside, decided) {
                    (Some(_), Ok(Decided::Stored)) => {}
                    (None, Ok(Decided::Continued(next))) => handle = Some(next),
                    (_, other) => panic!("`{step}` was not decided as expected: {other:?}"),
                }
                step
            }
        };
        // The next act may only happen once the runner has read this end, or it
        // could read two ends at once.
        let started = Instant::now();
        loop {
            told.extend(updates(&mut events));
            let end = told[read..].iter().position(|(id, status, _)| {
                id.as_deref() == Some(step) && Exit::parse(status).is_some()
            });
            if let Some(end) = end {
                read += end + 1;
                break;
            }
            assert!(started.elapsed() < Duration::from_secs(60), "never: {step}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    let ended = handle.expect("a runner").wait().await;
    told.extend(updates(&mut events));

    let mut real: Vec<Group> = vec![(None, Vec::new())];
    for (step, status, _) in told {
        let Some(step) = step else { continue };
        match Exit::parse(&status) {
            Some(exit) => real.push((Some((step, exit)), Vec::new())),
            None => {
                assert!(status == "running" || status == "waiting", "{status}");
                real.last_mut().unwrap().1.push(step);
            }
        }
    }
    let stored: Vec<(String, Exit)> = w
        .storage
        .finished_workflow_steps(&run, 0)
        .unwrap()
        .into_iter()
        .map(|row| (row.step, Exit::parse(&row.exit.unwrap()).unwrap()))
        .collect();
    let told_ends: Vec<_> = real.iter().filter_map(|group| group.0.clone()).collect();
    assert_eq!(told_ends, stored);

    let name = workflow["name"].as_str().unwrap();
    let mut dry = DryRun::new(w.service.load(name).unwrap().workflow);
    let mut open = owned(dry.open_steps());
    let mut path: Vec<Group> = vec![(None, open.clone())];
    let mut finished = stored.into_iter();
    while dry.end().is_none() {
        let Some((step, exit)) = finished.next() else {
            break;
        };
        dry.choose(&step, exit)
            .unwrap_or_else(|e| panic!("{e}; the path so far: {path:?}"));
        open.retain(|id| *id != step);
        let now = owned(dry.open_steps());
        let new = now
            .iter()
            .filter(|id| !open.contains(id))
            .cloned()
            .collect();
        path.push((Some((step, exit)), new));
        open = now;
    }
    // Steps that the real run still finished after the dry run had ended.
    let mut after: Vec<String> = finished.map(|(step, _)| step).collect();

    let mut shared = real[..path.len()].to_vec();
    if let Some(last) = shared.last_mut() {
        for approval in unshown {
            let asked = last.1.iter().position(|id| id == approval);
            last.1.remove(asked.expect("the real run asked it"));
        }
    }
    assert_eq!(path, shared, "dry run (left) and real run (right)");
    for (end, started) in &real[path.len()..] {
        assert!(started.is_empty(), "{started:?} started after {end:?}");
    }

    let end = dry.end().expect("the dry run goes on after the real run");
    match &end {
        DryEnd::Completed => {
            assert_eq!(ended, RunEnd::Completed);
            assert!(after.is_empty(), "{after:?}");
        }
        DryEnd::Failed {
            step,
            exit,
            running,
        } => {
            let RunEnd::Failed { reason } = &ended else {
                panic!("the real run did not fail: {ended:?}");
            };
            let why = format!("step `{step}` ended as {}", exit.as_str());
            assert!(
                *reason == why || reason.starts_with(&format!("{why}: ")),
                "{reason}"
            );
            let mut running = running.clone();
            running.sort();
            after.sort();
            assert_eq!(running, after);
        }
        DryEnd::AgentLimit { .. } => {
            let reason = "agent limit reached".to_string();
            assert_eq!(ended, RunEnd::Failed { reason });
            assert!(after.is_empty(), "{after:?}");
        }
    }
    assert_eq!(dry.agent_starts(), w.run(&run).agent_starts);
    (path, end)
}

/// The end of a dry run that `step` failed with nothing left running.
fn failed_by(step: &str, exit: Exit) -> DryEnd {
    DryEnd::Failed {
        step: step.to_string(),
        exit,
        running: Vec::new(),
    }
}

#[tokio::test]
async fn straight_path() {
    let w = world(vec![
        ScriptedReply::TextOnly("built it"),
        ScriptedReply::TextOnly(CONFIRMED),
    ]);
    let steps = json!({
        "build": agent(),
        "review": agent_check(),
        "test": command("echo ok"),
        "accept": approval(),
    });
    let links = json!([
        link("build", "done", "review"),
        link("review", "confirmed", "test"),
        link("test", "done", "accept"),
    ]);
    let acts = [Act::Decide {
        step: "accept",
        approve: true,
        beside: None,
    }];

    let (path, end) = agrees(&w, &flow(steps, links), &acts, &[]).await;

    assert_eq!(starts(&path), ["build", "review", "test", "accept"]);
    assert_eq!(end, DryEnd::Completed);
}

#[tokio::test]
async fn both_sides_of_a_branch() {
    for (run, side) in [("echo ok", "yes"), ("exit 3", "no")] {
        let w = world(vec![]);
        let steps = json!({
            "work": command(run),
            "yes": command("echo yes"),
            "no": command("echo no"),
            "report": command("echo report"),
        });
        // `report` also joins the side that was taken with the skipped one.
        let links = json!([
            link("work", "done", "yes"),
            link("work", "failed", "no"),
            link("yes", "done", "report"),
            link("no", "done", "report"),
        ]);

        let (path, end) = agrees(&w, &flow(steps, links), &[], &[]).await;

        assert_eq!(starts(&path), ["work", side, "report"]);
        assert_eq!(end, DryEnd::Completed);
    }
}

#[test]
fn join() {
    block_on(async {
        let w = world(vec![]);
        let steps = json!({ "a": held("a"), "b": held("b"), "both": command("echo ok") });
        let links = json!([link("a", "done", "both"), link("b", "done", "both")]);
        let acts = [Act::Release("b"), Act::Release("a")];

        let (path, end) = agrees(&w, &flow(steps, links), &acts, &[]).await;

        assert_eq!(starts(&path), ["a", "b", "both"]);
        assert_eq!(end, DryEnd::Completed);
    });
}

/// Approvals are asked before and after the places are full and take none.
#[test]
fn parallel_limit() {
    block_on(async {
        let w = world(vec![]);
        let steps = json!({
            "ask": approval(),
            "b": held("b"),
            "c": held("c"),
            "d": held("d"),
            "z": approval(),
        });
        let mut workflow = flow(steps, json!([]));
        workflow["limits"] = json!({ "parallel": 2 });
        let acts = [
            Act::Release("b"),
            Act::Decide {
                step: "z",
                approve: true,
                beside: Some("c"),
            },
            Act::Release("c"),
            Act::Release("d"),
            Act::Decide {
                step: "ask",
                approve: true,
                beside: None,
            },
        ];

        let (path, end) = agrees(&w, &workflow, &acts, &[]).await;

        assert_eq!(starts(&path), ["ask", "b", "c", "z", "d"]);
        assert_eq!(path[0].1, ["ask", "b", "c", "z"], "`d` waits for a place");
        assert_eq!(end, DryEnd::Completed);
    });
}

/// A loop by an agent check and one by a command check.
#[tokio::test]
async fn repeat_that_ends_well() {
    let w = world(vec![
        ScriptedReply::TextOnly("built it"),
        ScriptedReply::TextOnly(CONTRADICTED),
        ScriptedReply::TextOnly("built it again"),
        ScriptedReply::TextOnly(CONFIRMED),
    ]);
    let steps = json!({
        "build": agent(),
        "review": repeating(agent_check(), "build", 3),
        // The first pass leaves `once`, so only the second one makes `ok`.
        "make": command("if test -f once; then touch ok; fi; touch once"),
        "test": repeating(command_check("test -f ok"), "make", 3),
        "after": command("echo ok"),
    });
    let links = json!([
        link("build", "done", "review"),
        link("review", "confirmed", "make"),
        link("make", "done", "test"),
        link("test", "confirmed", "after"),
    ]);

    let (path, end) = agrees(&w, &flow(steps, links), &[], &[]).await;

    assert_eq!(
        starts(&path),
        [
            "build", "review", "build", "review", "make", "test", "make", "test", "after"
        ]
    );
    assert_eq!(end, DryEnd::Completed);
}

#[tokio::test]
async fn repeat_that_runs_out() {
    let w = world(vec![ScriptedReply::TextOnly("built it")]);
    let steps = json!({
        "build": agent(),
        "test": repeating(command_check("exit 1"), "build", 2),
        "after": command("echo ok"),
    });
    let links = json!([
        link("build", "done", "test"),
        link("test", "confirmed", "after"),
    ]);

    let (path, end) = agrees(&w, &flow(steps, links), &[], &[]).await;

    assert_eq!(starts(&path), ["build", "test", "build", "test"]);
    assert_eq!(end, failed_by("test", Exit::Contradicted));
}

#[tokio::test]
async fn rejected_approval() {
    let reject = [Act::Decide {
        step: "ask",
        approve: false,
        beside: None,
    }];
    let steps = json!({ "ask": approval(), "mark": command("echo ok") });

    let w = world(vec![]);
    let links = json!([link("ask", "approved", "mark")]);
    let (path, end) = agrees(&w, &flow(steps.clone(), links), &reject, &[]).await;
    assert_eq!(starts(&path), ["ask"]);
    assert_eq!(end, failed_by("ask", Exit::Rejected));

    // A link handles the rejection.
    let w = world(vec![]);
    let links = json!([link("ask", "rejected", "mark")]);
    let (path, end) = agrees(&w, &flow(steps, links), &reject, &[]).await;
    assert_eq!(starts(&path), ["ask", "mark"]);
    assert_eq!(end, DryEnd::Completed);
}

/// The failed run lets its command finish and starts nothing after it.
#[test]
fn rejected_approval_while_a_command_runs() {
    block_on(async {
        let w = world(vec![]);
        let steps = json!({ "ask": approval(), "work": held("work"), "mark": command("echo ok") });
        let links = json!([link("work", "done", "mark")]);
        let acts = [
            Act::Decide {
                step: "ask",
                approve: false,
                beside: Some("work"),
            },
            Act::Release("work"),
        ];

        let (path, end) = agrees(&w, &flow(steps, links), &acts, &[]).await;

        assert_eq!(starts(&path), ["ask", "work"]);
        let running = vec!["work".to_string()];
        assert_eq!(
            end,
            DryEnd::Failed {
                step: "ask".to_string(),
                exit: Exit::Rejected,
                running,
            }
        );
    });
}

fn refused_at(step: &str) -> DryEnd {
    DryEnd::AgentLimit {
        step: step.to_string(),
    }
}

/// What runs when the limit is reached can finish; nothing starts after it.
#[test]
fn agent_limit() {
    block_on(async {
        let w = world(vec![ScriptedReply::TextOnly("built it")]);
        let steps = json!({
            "first": agent(),
            "second": agent(),
            "work": held("work"),
            "mark": command("echo ok"),
        });
        let links = json!([
            link("first", "done", "second"),
            link("work", "done", "mark"),
        ]);
        let mut workflow = flow(steps, links);
        workflow["limits"] = json!({ "agent_starts": 1 });
        let acts = [Act::Finish("first"), Act::Release("work")];

        let (path, end) = agrees(&w, &workflow, &acts, &[]).await;

        assert_eq!(starts(&path), ["first", "work"]);
        assert_eq!(end, refused_at("second"));
    });
}

/// The limit is found while `parallel` is full, and the approval that comes
/// after the refused agent step is not asked.
#[test]
fn agent_limit_with_every_place_taken() {
    block_on(async {
        let w = world(vec![ScriptedReply::TextOnly("built it")]);
        let steps = json!({
            "first": agent(),
            "a_ask": approval(),
            "x": held("x"),
            "y": held("y"),
            "z_more": agent(),
            "zz_ask": approval(),
            "after": command("echo ok"),
        });
        let mut links: Vec<Value> = ["a_ask", "x", "y", "z_more", "zz_ask"]
            .iter()
            .map(|to| link("first", "done", to))
            .collect();
        links.push(link("x", "done", "after"));
        let mut workflow = flow(steps, Value::Array(links));
        workflow["limits"] = json!({ "agent_starts": 1, "parallel": 2 });
        let acts = [Act::Release("x"), Act::Release("y")];

        let (path, end) = agrees(&w, &workflow, &acts, &[]).await;

        assert_eq!(starts(&path), ["first", "a_ask", "x", "y"]);
        assert_eq!(end, refused_at("z_more"));
    });
}

/// With nothing running the run fails at once, although an approval was just
/// asked.
#[tokio::test]
async fn agent_limit_with_only_an_approval_left() {
    let w = world(vec![ScriptedReply::TextOnly("built it")]);
    let steps = json!({ "first": agent(), "a_ask": approval(), "z_more": agent() });
    let links = json!([
        link("first", "done", "a_ask"),
        link("first", "done", "z_more"),
    ]);
    let mut workflow = flow(steps, links);
    workflow["limits"] = json!({ "agent_starts": 1 });

    let (path, end) = agrees(&w, &workflow, &[], &["a_ask"]).await;

    assert_eq!(starts(&path), ["first"]);
    assert_eq!(end, refused_at("z_more"));
}

/// Agent steps wait for a place and take one, and a queued one is not counted
/// as a start before it starts. A check by an agent finds no start left.
#[test]
fn agents_queue_for_a_place() {
    block_on(async {
        let w = world(vec![ScriptedReply::TextOnly("built it")]);
        let steps = json!({
            "a": held("a"),
            "b": agent(),
            "c": agent(),
            "d": agent_check(),
        });
        let mut workflow = flow(steps, json!([]));
        workflow["limits"] = json!({ "parallel": 1, "agent_starts": 2 });
        // The agents end by themselves, one at a time: there is one place.
        let acts = [Act::Release("a")];

        let (path, end) = agrees(&w, &workflow, &acts, &[]).await;

        let started: Vec<_> = path.iter().map(|(_, started)| started.clone()).collect();
        assert_eq!(started, [vec!["a"], vec!["b"], vec!["c"], vec![]]);
        assert_eq!(end, refused_at("d"));
    });
}
