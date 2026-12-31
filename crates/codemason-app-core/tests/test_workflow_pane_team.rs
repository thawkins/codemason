//! The view of a Team step in a run: its leader, teammates and tasks are the items
//! of the step, and the card says how many tasks are done.

use codemason_agent::workflow::team_step::TeamPart;
use codemason_agent::workflow::{DisplayStatus, RunReport};
use codemason_app_core::workflow_pane::RunView;
use codemason_storage::{
    WorkflowPartRow, WorkflowPartStatus, WorkflowRunRow, WorkflowRunStatus, WorkflowStepRow,
    WorkflowStepStatus,
};

const TEAM: &str = r#"{
    "version": 2, "name": "flow",
    "steps": { "crew": { "type": "team", "blueprint": "pair", "context": "Look." } },
    "links": []
}"#;

/// A run of [`TEAM`] whose step `crew` is running, with these parts.
fn report(parts: Vec<(TeamPart, WorkflowPartStatus, Option<&str>)>) -> RunReport {
    let run = WorkflowRunRow {
        id: "run".to_string(),
        name: "flow".to_string(),
        source: TEAM.to_string(),
        inputs_json: "{}".to_string(),
        blueprints_json: None,
        working_dir: "/project".to_string(),
        run_session_id: "run-session".to_string(),
        starter_session_id: None,
        status: WorkflowRunStatus::Running,
        reason: None,
        cancel_requested: false,
        owner: None,
        heartbeat_ms: 1,
        active_ms: 0,
        agent_starts: 0,
        started_ms: 1,
        ended_ms: None,
        from_job: false,
    };
    let step = WorkflowStepRow {
        run_id: "run".to_string(),
        step: "crew".to_string(),
        attempt: 1,
        status: WorkflowStepStatus::Running,
        exit: None,
        output: None,
        reason: None,
        session_id: None,
        finish_order: None,
        started_ms: 1,
        ended_ms: None,
    };
    let parts = parts
        .into_iter()
        .enumerate()
        .map(|(index, (part, status, exit))| WorkflowPartRow {
            run_id: "run".to_string(),
            step: "crew".to_string(),
            attempt: 1,
            number: index as u32 + 1,
            item: serde_json::to_string(&part).expect("a part"),
            status,
            exit: exit.map(Into::into),
            reason: None,
            session_id: None,
            started_ms: None,
            ended_ms: None,
            output: None,
        })
        .collect();
    RunReport {
        cost: Default::default(),
        parts,
        run,
        status: DisplayStatus::Running,
        steps: vec![step],
        waiting: Vec::new(),
    }
}

fn leader() -> TeamPart {
    TeamPart::Leader {
        agent: "general".into(),
    }
}

fn teammate(name: &str) -> TeamPart {
    TeamPart::Teammate {
        id: format!("m-{name}"),
        name: name.into(),
        agent: "general".into(),
        state: "idle".into(),
    }
}

fn task(id: &str, title: &str) -> TeamPart {
    TeamPart::Task {
        id: id.into(),
        title: title.into(),
        assigned_to: None,
    }
}

/// The titles of the items of the step `crew`, attempt 1.
fn titles(view: &RunView) -> Vec<String> {
    let step = view
        .steps
        .iter()
        .find(|step| step.id == "crew")
        .expect("crew");
    step.items_of(1)
        .iter()
        .map(|item| item.title.clone())
        .collect()
}

#[test]
fn the_step_lists_leader_teammates_and_tasks() {
    let view = RunView::new(
        report(vec![
            (leader(), WorkflowPartStatus::Running, None),
            (teammate("al"), WorkflowPartStatus::Running, None),
            (
                task("t1", "Write the parser"),
                WorkflowPartStatus::Running,
                None,
            ),
        ]),
        true,
    );
    let titles = titles(&view);
    assert!(
        titles.iter().any(|t| t.contains("leader, agent general")),
        "{titles:?}"
    );
    assert!(
        titles
            .iter()
            .any(|t| t.contains("teammate al, agent general")),
        "{titles:?}"
    );
    assert!(
        titles
            .iter()
            .any(|t| t.contains("task t1 Write the parser")),
        "{titles:?}"
    );
}

#[test]
fn the_card_shows_2_of_4_tasks_done() {
    let finished = |title| (task("t", title), WorkflowPartStatus::Finished, Some("done"));
    let view = RunView::new(
        report(vec![
            finished("a"),
            finished("b"),
            (task("c", "c"), WorkflowPartStatus::Running, None),
            (task("d", "d"), WorkflowPartStatus::Pending, None),
        ]),
        true,
    );
    let step = view
        .steps
        .iter()
        .find(|step| step.id == "crew")
        .expect("crew");
    assert_eq!(step.progress.as_deref(), Some("2 of 4"));
}
