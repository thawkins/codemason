//! Saving a swarm as a workflow: each subtask becomes an agent step, its agent type
//! and model its role, and each dependency a `done` link whose output the step reads.

use codemason_agent::team::swarm::{SwarmDecomposition, SwarmSubtask};
use codemason_agent::workflow::swarm_save::{SaveError, workflow_of_swarm};
use codemason_workflow::{Exit, Link, Severity, Step, Workflow, validate};

fn subtask(id: &str, deps: &[&str]) -> SwarmSubtask {
    SwarmSubtask {
        id: id.into(),
        title: format!("title {id}"),
        description: format!("do {id}"),
        depends_on: deps.iter().map(|d| d.to_string()).collect(),
        agent_type: Some("reviewer".into()),
        model: Some("openai/gpt-x".into()),
    }
}

fn swarm(tasks: Vec<SwarmSubtask>) -> SwarmDecomposition {
    SwarmDecomposition { tasks }
}

#[test]
fn test_swarm_save_independent_subtasks_become_parallel_agent_steps() {
    let of = swarm(vec![subtask("s1", &[]), subtask("s2", &[])]);
    let w = workflow_of_swarm("review", "review it", &of).expect("saved");
    assert!(w.links.is_empty(), "{:?}", w.links);
    assert!(matches!(w.steps.get("s1"), Some(Step::Agent { role, .. }) if role == "s1"));
    let role = &w.roles["s1"];
    assert_eq!(role.agent, "reviewer");
    assert_eq!(role.model.as_deref(), Some("openai/gpt-x"));
}

#[test]
fn test_swarm_save_a_dependency_becomes_a_done_link_and_its_output_reaches_the_step() {
    let of = swarm(vec![subtask("s1", &[]), subtask("s2", &["s1"])]);
    let w = workflow_of_swarm("flow", "p", &of).expect("saved");
    let link = Link {
        from: "s1".into(),
        on: Exit::Done,
        to: "s2".into(),
    };
    assert_eq!(w.links, vec![link]);
    let Some(Step::Agent { prompt, .. }) = w.steps.get("s2") else {
        panic!("s2 is an agent step");
    };
    assert!(prompt.contains("{{steps.s1.output}}"), "{prompt}");
}

#[test]
fn test_swarm_save_refuses_an_empty_swarm() {
    let err = workflow_of_swarm("flow", "p", &swarm(vec![])).unwrap_err();
    assert_eq!(err, SaveError::Empty);
}

#[test]
fn test_swarm_save_refuses_a_dependency_on_no_subtask() {
    let of = swarm(vec![subtask("s1", &["nope"])]);
    let err = workflow_of_swarm("flow", "p", &of).unwrap_err();
    assert!(err.to_string().contains("nope"), "{err}");
}

#[test]
fn test_swarm_save_refuses_two_subtasks_with_one_id() {
    let of = swarm(vec![subtask("s1", &[]), subtask("s1", &[])]);
    let err = workflow_of_swarm("flow", "p", &of).unwrap_err();
    assert_eq!(err, SaveError::Duplicate("s1".into()));
}

#[test]
fn test_swarm_save_the_result_validates_and_reads_back() {
    let of = swarm(vec![subtask("s1", &[]), subtask("s2", &["s1"])]);
    let w = workflow_of_swarm("flow", "p", &of).expect("saved");
    let errors: Vec<_> = validate(&w)
        .into_iter()
        .filter(|issue| issue.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    let text = serde_json::to_string_pretty(&w).expect("json");
    Workflow::parse(&text).expect("the saved text reads back");
}
