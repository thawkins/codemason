//! Running a Team step: when it is done, what is stored of the team and what the
//! limits of the run count.

use codemason_agent::workflow::RunEnd;
use codemason_agent::workflow::team_step::TeamPart;
use codemason_storage::{WorkflowPartRow, WorkflowPartStatus, WorkflowStepRow};
use serde_json::{Value, json};

#[path = "support/team_world.rs"]
mod team_world;
#[path = "support/workflow_world.rs"]
mod workflow_world;
use team_world::{SUMMARY, Script, call, member, team_world};
use workflow_world::{HOLD, ScriptedReply, World, agent, block_on, eventually, flow, link};

/// Writes the blueprint `pair` to the project folder.
fn blueprint(w: &World, tasks: &Value, spawns: &Value) {
    let dir = w.path(".codemason/blueprints/teams/pair");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("task-seed.json"), tasks.to_string()).unwrap();
    std::fs::write(dir.join("spawn-prompts.json"), spawns.to_string()).unwrap();
}

/// A workflow whose step `team` runs the blueprint `pair`.
fn workflow(limits: &Value) -> Value {
    let team = json!({
        "type": "team", "blueprint": "pair", "context": "Look at the parser.",
        "model": "ollama/qwen3:latest",
    });
    let mut workflow = flow(json!({ "team": team }), json!([]));
    workflow["version"] = json!(2);
    workflow["limits"] = limits.clone();
    workflow
}

fn wait() -> ScriptedReply {
    call("team_wait", &json!({}))
}

/// The name of the team of the first attempt.
fn team_of(run: &str) -> String {
    let short: String = run.chars().filter(|c| *c != '-').take(8).collect();
    format!("wf-{short}-1-1-team")
}

fn parts(w: &World, run: &str) -> Vec<WorkflowPartRow> {
    w.storage.workflow_part_results(run, "team", 1).unwrap()
}

fn part(row: &WorkflowPartRow) -> TeamPart {
    serde_json::from_str(&row.item).unwrap()
}

/// Runs the workflow and returns how it ended, with its step.
async fn run(w: &World, limits: &Value) -> (String, RunEnd, WorkflowStepRow) {
    let handle = w.start(&workflow(limits)).await;
    let run = handle.run_id.clone();
    let end = handle.wait().await;
    let step = w.attempts(&run, "team").pop().expect("the step has begun");
    (run, end, step)
}

/// Runs a team with `tasks` whose step fails, and returns why.
async fn fails(tasks: &Value, spawns: &Value, script: Script) -> String {
    let w = team_world(&json!({}), script, 4);
    blueprint(&w, tasks, spawns);
    let (run, end, step) = run(&w, &json!({})).await;
    assert_eq!(step.exit.as_deref(), Some("failed"), "{:?}", step.reason);
    let reason = step.reason.unwrap();
    let expected = format!("step `team` ended as failed: {reason}");
    assert_eq!(end, RunEnd::Failed { reason: expected });
    gone(&w, &run);
    reason
}

/// Nothing is left of the team of `run`.
fn gone(w: &World, run: &str) {
    let left = std::fs::read_dir(w.path(".codemason/teams"));
    let left: Vec<_> = left.into_iter().flatten().flatten().collect();
    assert!(left.is_empty(), "{left:?}");
    assert!(w.processor.team_managers.get(&team_of(run)).is_none());
}

/// Completes the task that the caller works on.
fn completes(task: &str, result: &str) -> ScriptedReply {
    call(
        "team_task_complete",
        &json!({ "team_name": "", "task_id": task, "result": result }),
    )
}

const ONE: &str = "task-001";

fn one_task() -> Value {
    json!([{ "title": "Read it", "description": "All of it." }])
}

#[test]
fn a_team_that_did_all_is_done_and_its_output_is_the_summary() {
    block_on(async {
        let script = Script {
            leader: vec![wait()],
            teammates: vec![("al", vec![completes(ONE, "three faults")])],
        };
        let w = team_world(&json!({}), script, 4);
        blueprint(
            &w,
            &one_task(),
            &json!([member("al", Some(ONE)), member("bo", None)]),
        );
        let (run, end, step) = run(&w, &json!({})).await;
        assert_eq!(end, RunEnd::Completed, "{:?}", step.reason);
        assert_eq!(step.exit.as_deref(), Some("done"));
        assert_eq!(step.output.as_deref(), Some(SUMMARY));

        let rows = parts(&w, &run);
        let leader = &rows[0];
        assert_eq!(
            part(leader),
            TeamPart::Leader {
                agent: "team-leader".into()
            }
        );
        assert_eq!(leader.session_id, step.session_id);
        let of = |wanted: &str| {
            let row = rows.iter().find(|row| match part(row) {
                TeamPart::Leader { .. } => false,
                TeamPart::Teammate { name, .. } => name == wanted,
                TeamPart::Task { title, .. } => title == wanted,
            });
            row.unwrap_or_else(|| panic!("no part {wanted}"))
        };
        for name in ["al", "bo", "Read it"] {
            assert_eq!(of(name).status, WorkflowPartStatus::Finished, "{name}");
            assert_eq!(of(name).exit.as_deref(), Some("done"), "{name}");
        }
        assert!(of("al").session_id.is_some());
        let TeamPart::Teammate { id, .. } = part(of("al")) else {
            unreachable!()
        };
        let TeamPart::Task { assigned_to, .. } = part(of("Read it")) else {
            unreachable!()
        };
        assert_eq!(assigned_to, Some(id));
        // Its result outlives the task list.
        assert_eq!(of("Read it").output.as_deref(), Some("three faults"));
        gone(&w, &run);
    });
}

#[test]
fn a_cancelled_task_fails_the_step() {
    block_on(async {
        let cancel = json!({ "team_name": "", "task_id": ONE });
        let script = Script {
            leader: vec![wait(), call("team_task_cancel", &cancel), wait()],
            ..Default::default()
        };
        let reason = fails(&one_task(), &json!([member("al", Some(ONE))]), script).await;
        assert_eq!(
            reason,
            "task 1 \"Read it\" is not completed: it was cancelled"
        );
    });
}

#[test]
fn a_task_that_was_given_up_fails_the_step() {
    block_on(async {
        let idle = json!({ "team_name": "", "gave_up_reason": "no access" });
        let script = Script {
            leader: vec![wait()],
            teammates: vec![("al", vec![call("team_idle", &idle)])],
        };
        let reason = fails(&one_task(), &json!([member("al", Some(ONE))]), script).await;
        assert_eq!(
            reason,
            "task 1 \"Read it\" is not completed: Gave up: no access"
        );
    });
}

#[test]
fn an_open_task_fails_the_step_although_the_leader_says_that_all_is_done() {
    block_on(async {
        let script = Script {
            leader: vec![wait()],
            ..Default::default()
        };
        let reason = fails(&one_task(), &json!([member("al", Some(ONE))]), script).await;
        assert_eq!(reason, "task 1 \"Read it\" is not completed");
    });
}

#[test]
fn a_teammate_that_did_not_start_fails_the_step() {
    block_on(async {
        let deny = json!({ "permission": "team:manage", "pattern": "**", "action": "deny" });
        let w = team_world(&json!({ "permission": [deny] }), Script::default(), 4);
        blueprint(&w, &json!([]), &json!([member("al", None)]));
        let (run, _, step) = run(&w, &json!({})).await;
        assert_eq!(step.exit.as_deref(), Some("failed"));
        let reason = step.reason.unwrap();
        assert!(
            reason.contains("teammate \"al\" of the blueprint did not start"),
            "{reason}"
        );
        assert_eq!(w.request_count(), 0);
        gone(&w, &run);
    });
}

#[test]
fn a_failed_teammate_fails_the_step() {
    block_on(async {
        let script = Script {
            leader: vec![wait()],
            teammates: vec![("al", vec![ScriptedReply::Refused])],
        };
        let spawns = json!([member("bo", None), member("al", None)]);
        let reason = fails(&json!([]), &spawns, script).await;
        assert!(reason.starts_with("teammate \"al\" failed"), "{reason}");
    });
}

#[test]
fn a_teammate_that_still_works_fails_the_step() {
    block_on(async {
        let hold = call("Bash", &json!({ "command": HOLD }));
        let script = Script {
            teammates: vec![("al", vec![hold])],
            ..Default::default()
        };
        let reason = fails(&json!([]), &json!([member("al", None)]), script).await;
        assert_eq!(reason, "teammate \"al\" was still working");
    });
}

#[test]
fn a_leader_without_a_complete_reply_fails_the_step() {
    block_on(async {
        let script = Script {
            leader: vec![wait(), ScriptedReply::Refused],
            ..Default::default()
        };
        let reason = fails(&json!([]), &json!([member("al", None)]), script).await;
        assert!(reason.contains("bad request"), "{reason}");
    });
}

#[test]
fn a_blueprint_without_tasks_is_judged_by_its_agents() {
    block_on(async {
        let script = Script {
            leader: vec![wait()],
            ..Default::default()
        };
        let w = team_world(&json!({}), script, 4);
        blueprint(&w, &json!([]), &json!([member("al", None)]));
        let (_, end, step) = run(&w, &json!({})).await;
        assert_eq!(end, RunEnd::Completed, "{:?}", step.reason);

        let reason = fails(&json!([]), &json!([]), Script::default()).await;
        assert_eq!(reason, "no teammate started");
    });
}

/// The numbers, names and statuses of the parts, without the leader's.
fn seen(w: &World, run: &str) -> Vec<(u32, String, WorkflowPartStatus)> {
    let rows = parts(w, run).into_iter().skip(1);
    rows.map(|row| {
        let name = match part(&row) {
            TeamPart::Leader { agent } => agent,
            TeamPart::Teammate { name, .. } => name,
            TeamPart::Task { title, .. } => title,
        };
        (row.number, name, row.status)
    })
    .collect()
}

#[test]
fn the_parts_follow_the_team_while_it_works() {
    block_on(async {
        use WorkflowPartStatus::{Finished, Running};
        let hold = call("Bash", &json!({ "command": HOLD }));
        let more = json!({
            "team_name": "", "teammate_name": "cy", "agent_type": "general", "prompt": "ROLE cy",
        });
        let script = Script {
            leader: vec![call("team_spawn", &more), wait()],
            teammates: vec![("al", vec![hold, completes(ONE, "")])],
        };
        let w = team_world(&json!({}), script, 4);
        blueprint(&w, &one_task(), &json!([member("al", Some(ONE))]));
        let handle = w.start(&workflow(&json!({}))).await;
        let run = handle.run_id.clone();
        // A teammate that is added later becomes a part and changes no number.
        let state = |name: &str| {
            let seen = seen(&w, &run);
            seen.into_iter()
                .find(|(_, of, _)| of == name)
                .map(|(_, _, s)| s)
        };
        eventually("al works and cy is a part", || {
            state("al") == Some(Running)
                && state("Read it") == Some(Running)
                && state("cy").is_some()
        })
        .await;
        let before = seen(&w, &run);
        let link = parts(&w, &run);
        assert!(
            link.iter()
                .any(|row| row.number > 1 && row.session_id.is_some())
        );
        w.create("go");
        assert_eq!(handle.wait().await, RunEnd::Completed);
        let after = seen(&w, &run);
        let places = |parts: &[(u32, String, WorkflowPartStatus)]| -> Vec<(u32, String)> {
            parts
                .iter()
                .map(|(n, name, _)| (*n, name.clone()))
                .collect()
        };
        assert_eq!(places(&before), places(&after));
        assert!(
            after.iter().all(|(_, _, status)| *status == Finished),
            "{after:?}"
        );
    });
}

#[test]
fn the_leader_and_teammates_count_as_agent_starts() {
    block_on(async {
        let script = || Script {
            leader: vec![wait()],
            ..Default::default()
        };
        let spawns = json!([member("al", None), member("bo", None)]);
        let w = team_world(&json!({}), script(), 4);
        blueprint(&w, &json!([]), &spawns);
        let (run_, end, _) = run(&w, &json!({ "agent_starts": 3 })).await;
        assert_eq!(end, RunEnd::Completed);
        assert_eq!(w.run(&run_).agent_starts, 3);

        // The next step finds none left.
        let w = team_world(&json!({}), script(), 4);
        blueprint(&w, &json!([]), &spawns);
        let mut workflow = workflow(&json!({ "agent_starts": 3 }));
        workflow["steps"]["next"] = agent();
        workflow["links"] = json!([link("team", "done", "next")]);
        let handle = w.start(&workflow).await;
        let run = handle.run_id.clone();
        assert_eq!(handle.wait().await, limit("agent limit reached"));
        assert!(w.attempts(&run, "next").is_empty());
    });
}

fn limit(reason: &str) -> RunEnd {
    RunEnd::Failed {
        reason: reason.to_string(),
    }
}

#[test]
fn a_blueprint_with_more_teammates_than_starts_are_left_starts_nothing() {
    block_on(async {
        let w = team_world(&json!({}), Script::default(), 4);
        blueprint(
            &w,
            &json!([]),
            &json!([member("al", None), member("bo", None)]),
        );
        // The step before takes one of the three that the team needs.
        let mut workflow = workflow(&json!({ "agent_starts": 3 }));
        workflow["steps"]["first"] = agent();
        workflow["links"] = json!([link("first", "done", "team")]);
        let handle = w.start(&workflow).await;
        let run = handle.run_id.clone();
        assert_eq!(handle.wait().await, limit("agent limit reached"));
        assert_eq!(w.request_count(), 1);
        assert_eq!(w.run(&run).agent_starts, 1);
        assert!(w.attempts(&run, "team").is_empty());
    });
}

/// A leader that asks for one more teammate.
fn asks_for_one_more() -> Script {
    let more = json!({
        "team_name": "", "teammate_name": "cy", "agent_type": "general", "prompt": "ROLE cy",
    });
    Script {
        leader: vec![wait(), call("team_spawn", &more), wait()],
        ..Default::default()
    }
}

#[test]
fn a_teammate_added_at_the_limit_does_not_start() {
    block_on(async {
        let w = team_world(&json!({}), asks_for_one_more(), 4);
        blueprint(&w, &json!([]), &json!([member("al", None)]));
        let (run, end, _) = run(&w, &json!({ "agent_starts": 2 })).await;
        assert_eq!(end, limit("agent limit reached"));
        assert_eq!(w.run(&run).agent_starts, 2);
        assert_eq!(seen(&w, &run).len(), 1, "only al");
        gone(&w, &run);
    });
}

#[test]
fn at_the_cost_limit_no_teammate_is_added() {
    block_on(async {
        let w = team_world(&priced(), asks_for_one_more(), 4);
        blueprint(&w, &json!([]), &json!([member("al", None)]));
        let (run, end, _) = run(&w, &json!({ "cost_usd": 1.0 })).await;
        assert_eq!(end, limit("cost limit reached"));
        assert_eq!(seen(&w, &run).len(), 1, "only al");
    });
}

#[test]
fn a_team_with_one_shared_place_finishes() {
    block_on(async {
        let script = Script {
            leader: vec![wait()],
            ..Default::default()
        };
        let w = team_world(&json!({}), script, 1);
        blueprint(
            &w,
            &json!([]),
            &json!([member("al", None), member("bo", None)]),
        );
        let (_, end, step) = run(&w, &json!({ "parallel": 1 })).await;
        assert_eq!(end, RunEnd::Completed, "{:?}", step.reason);
    });
}

/// A blueprint of the user can be used in a folder that has no `.codemason`.
#[test]
fn a_project_without_a_folder_of_its_own_can_run_a_team() {
    block_on(async {
        let script = Script {
            leader: vec![wait()],
            ..Default::default()
        };
        let w = team_world(&json!({}), script, 4);
        blueprint(&w, &json!([]), &json!([member("al", None)]));
        w.save(&workflow(&json!({})));
        let loaded = w.service.load("flow").unwrap();
        std::fs::remove_dir_all(w.path(".codemason")).unwrap();
        let prompts = codemason_agent::workflow::steps::PromptMode::Never;
        let start = w.service.start(&loaded, Default::default(), None, prompts);
        let handle = start.await.unwrap();
        assert_eq!(handle.wait().await, RunEnd::Completed);
    });
}

/// Prices of 15 dollars for an answer of the model that the workflow uses.
fn priced() -> Value {
    let million = 1_000_000.0;
    json!({ "prices": [
        { "model": "qwen3:latest", "input_per_1m": million, "output_per_1m": million },
    ]})
}

/// The editor and the check of a blueprint count with it.
#[test]
fn nine_agents_is_what_a_new_team_allows() {
    let most = codemason_agent::team::TeamSettings::default().max_teammates;
    assert_eq!(codemason_workflow::MAX_TEAM_AGENTS as usize, most + 1);
}
