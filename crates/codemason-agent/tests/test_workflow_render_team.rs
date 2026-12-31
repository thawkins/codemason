//! Tests for what a person and an agent read about a Team step: before the start,
//! in the status of a run, and in the format for the drafting tools.

use std::collections::BTreeMap;
use std::sync::Arc;

use codemason_agent::team::blueprint::Blueprint;
use codemason_agent::workflow::desk::FORMAT;
use codemason_agent::workflow::discovery::LoadedWorkflow;
use codemason_agent::workflow::render::{status, steps_of};
use codemason_agent::workflow::team_step::TeamPart;
use codemason_agent::workflow::{DisplayStatus, RunReport};
use codemason_storage::{
    TreeCost, WorkflowPartRow, WorkflowPartStatus, WorkflowRunRow, WorkflowRunStatus,
    WorkflowStepRow, WorkflowStepStatus,
};
use codemason_workflow::{Severity, Workflow, validate};
use serde_json::{Value, json};

fn workflow() -> Workflow {
    let team = json!({
        "type": "team", "blueprint": "pair", "context": "Look at the parser.",
        "model": "provider/model",
    });
    let file = json!({
        "version": 2, "name": "flow", "steps": { "team": team }, "links": [],
    });
    serde_json::from_value(file).unwrap()
}

fn blueprint(found_in: &str, spawns: Vec<Value>) -> Blueprint {
    Blueprint {
        name: "pair".into(),
        found_in: found_in.into(),
        readme: None,
        tasks: Vec::new(),
        spawns,
    }
}

fn spawn(name: &str, agent: &str, tool: &str) -> Value {
    json!({ "tool": tool, "args": {
        "teammate_name": name, "agent_type": agent, "prompt": "Look.",
    }})
}

fn loaded(blueprint: Blueprint) -> LoadedWorkflow {
    LoadedWorkflow {
        workflow: Arc::new(workflow()),
        source: String::new(),
        warnings: Vec::new(),
        blueprints: BTreeMap::from([("pair".to_string(), blueprint)]),
    }
}

fn part(
    step: &str,
    item: &TeamPart,
    status: WorkflowPartStatus,
    exit: Option<&str>,
) -> WorkflowPartRow {
    WorkflowPartRow {
        run_id: "run-1".into(),
        step: step.into(),
        attempt: 1,
        number: 1,
        item: serde_json::to_string(item).unwrap(),
        status,
        exit: exit.map(Into::into),
        reason: None,
        session_id: None,
        started_ms: None,
        ended_ms: None,
        output: None,
    }
}

fn task(id: &str, title: &str) -> TeamPart {
    TeamPart::Task {
        id: id.into(),
        title: title.into(),
        assigned_to: None,
    }
}

fn report(status: DisplayStatus, parts: Vec<WorkflowPartRow>, source: String) -> RunReport {
    RunReport {
        run: WorkflowRunRow {
            id: "run-1".into(),
            run_session_id: "session-1".into(),
            name: "flow".into(),
            source,
            inputs_json: "{}".into(),
            blueprints_json: Some("{}".into()),
            working_dir: "work".into(),
            starter_session_id: None,
            status: WorkflowRunStatus::Running,
            reason: None,
            owner: None,
            heartbeat_ms: 0,
            active_ms: 0,
            agent_starts: 0,
            cancel_requested: false,
            started_ms: 0,
            ended_ms: None,
            from_job: false,
        },
        status,
        steps: vec![WorkflowStepRow {
            run_id: "run-1".into(),
            step: "team".into(),
            attempt: 1,
            status: WorkflowStepStatus::Running,
            exit: None,
            output: None,
            reason: None,
            session_id: None,
            finish_order: None,
            started_ms: 0,
            ended_ms: None,
        }],
        waiting: Vec::new(),
        cost: TreeCost::default(),
        parts,
    }
}

fn source() -> String {
    serde_json::to_string(&workflow()).unwrap()
}

#[test]
fn the_start_text_shows_the_blueprint_where_it_was_found_and_each_teammate() {
    let text = steps_of(&loaded(blueprint(
        "/work/.codemason/blueprints/teams/pair",
        vec![spawn("al", "general", "team_spawn")],
    )));
    assert!(text.contains("team of blueprint `pair`"), "{text}");
    assert!(
        text.contains("/work/.codemason/blueprints/teams/pair"),
        "{text}"
    );
    assert!(
        text.contains("`al`") && text.contains("`general`"),
        "{text}"
    );
}

#[test]
fn it_names_other_tools_and_says_they_need_an_allow_rule() {
    let spawns = vec![
        spawn("al", "general", "team_spawn"),
        spawn("bo", "general", "Bash"),
    ];
    let text = steps_of(&loaded(blueprint("/work/pair", spawns)));
    assert!(text.contains("`Bash`"), "{text}");
    assert!(text.contains("allow rule"), "{text}");
}

#[test]
fn text_of_a_blueprint_with_control_characters_is_shown_safely() {
    let text = steps_of(&loaded(blueprint("/work/\u{1b}[31mpair", Vec::new())));
    assert!(!text.contains('\u{1b}'), "{text:?}");
}

#[test]
fn status_shows_2_of_4_tasks_done_and_what_failed_or_runs() {
    let parts = vec![
        part(
            "team",
            &TeamPart::Leader {
                agent: "team-leader".into(),
            },
            WorkflowPartStatus::Running,
            None,
        ),
        part(
            "team",
            &task("1", "parse"),
            WorkflowPartStatus::Finished,
            Some("done"),
        ),
        part(
            "team",
            &task("2", "test"),
            WorkflowPartStatus::Finished,
            Some("done"),
        ),
        part(
            "team",
            &task("3", "lint"),
            WorkflowPartStatus::Finished,
            Some("failed"),
        ),
        part(
            "team",
            &task("4", "docs"),
            WorkflowPartStatus::Running,
            None,
        ),
    ];
    let text = status(
        &report(DisplayStatus::Running, parts, source()),
        "/workflow",
    );
    assert!(
        text.contains("2 of 4 tasks done, 1 failed, 1 running"),
        "{text}"
    );
    assert!(!text.contains("items"), "{text}");
}

#[test]
fn a_resume_says_that_the_team_begins_again() {
    let parts = vec![part(
        "team",
        &task("1", "parse"),
        WorkflowPartStatus::Running,
        None,
    )];
    let mut interrupted = report(DisplayStatus::Interrupted, parts, source());
    interrupted.steps[0].status = WorkflowStepStatus::Running;
    let text = status(&interrupted, "/workflow");
    assert!(text.contains("team begins again"), "{text}");
}

#[test]
fn the_format_for_agents_describes_team() {
    for part in ["`team`", "`blueprint`", "`context`"] {
        assert!(FORMAT.contains(part), "{part} is missing");
    }
}

#[test]
fn an_agent_can_propose_a_team_step() {
    let issues = validate(&workflow());
    let errors: Vec<_> = issues
        .iter()
        .filter(|it| it.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
}

/// A team with no tasks counts its teammates, and the text says so.
#[test]
fn status_counts_teammates_when_there_are_no_tasks() {
    let mate = |id: &str| TeamPart::Teammate {
        id: id.into(),
        name: id.into(),
        agent: "general".into(),
        state: "idle".into(),
    };
    let parts = vec![
        part(
            "team",
            &TeamPart::Leader {
                agent: "team-leader".into(),
            },
            WorkflowPartStatus::Running,
            None,
        ),
        part(
            "team",
            &mate("al"),
            WorkflowPartStatus::Finished,
            Some("done"),
        ),
        part("team", &mate("bo"), WorkflowPartStatus::Running, None),
    ];
    let text = status(
        &report(DisplayStatus::Running, parts, source()),
        "/workflow",
    );
    assert!(text.contains("1 of 2 teammates done"), "{text}");
    assert!(!text.contains("tasks done"), "{text}");
}
