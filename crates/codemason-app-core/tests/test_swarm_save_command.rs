//! `/swarm save <name>`: the active swarm opens in the workflow editor as an unsaved
//! draft, and nothing is written or replaced.

#![allow(unsafe_code)]
#![allow(clippy::await_holding_lock)]
#![allow(clippy::future_not_send)]

use codemason_agent::message::MessagePart;
use codemason_agent::team::{SwarmDecomposition, SwarmState, SwarmSubtask};

#[path = "workflow_support/mod.rs"]
mod workflow_support;

use workflow_support::Fixture;

fn subtask(id: &str, deps: &[&str]) -> SwarmSubtask {
    SwarmSubtask {
        id: id.to_string(),
        title: format!("Task {id}"),
        description: format!("Do work for {id}"),
        depends_on: deps.iter().map(|s| (*s).to_string()).collect(),
        // An agent type the app has, as a swarm's decomposition names them.
        agent_type: Some("general".to_string()),
        model: None,
    }
}

fn swarm_of(tasks: Vec<SwarmSubtask>) -> SwarmState {
    SwarmState {
        team_name: "swarm-save".to_string(),
        prompt: "review the change".to_string(),
        decomposition: SwarmDecomposition { tasks },
        spawned: true,
        completed: true,
        default_agent_type: None,
    }
}

/// The text of every assistant message, joined.
fn replies(fx: &Fixture) -> String {
    fx.app
        .session
        .messages
        .iter()
        .flat_map(|m| m.parts.iter())
        .filter_map(|p| match p {
            MessagePart::Text { text } => Some(text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The name of the workflow open in the editor, if any.
fn open_name(fx: &Fixture) -> Option<String> {
    fx.app
        .workflow_editor
        .document
        .as_ref()
        .map(|d| d.file().name.clone())
}

#[tokio::test]
async fn test_swarm_save_opens_the_swarm_as_an_unsaved_draft() {
    let mut fx = Fixture::new();
    fx.app.session.swarm_state = Some(swarm_of(vec![subtask("s1", &[]), subtask("s2", &["s1"])]));

    fx.app.execute_slash_command("/swarm save demo").await;

    assert_eq!(open_name(&fx).as_deref(), Some("demo"), "{}", replies(&fx));
    assert!(fx.app.workflow_editor.has_unsaved_changes());
    let path = fx.temp.path().join(".codemason/workflows/demo.json");
    assert!(!path.exists(), "nothing is written until the person saves");
}

#[tokio::test]
async fn test_swarm_save_says_what_the_workflow_leaves_out() {
    let mut fx = Fixture::new();
    fx.app.session.swarm_state = Some(swarm_of(vec![subtask("s1", &[])]));

    fx.app.execute_slash_command("/swarm save demo").await;

    let text = replies(&fx);
    assert!(text.contains("Not kept"), "{text}");
    assert!(text.contains("final summary"), "{text}");
}

#[tokio::test]
async fn test_swarm_save_refuses_a_name_that_is_a_workflow() {
    let mut fx = Fixture::new();
    let mut existing = workflow_support::flow(
        serde_json::json!({ "only": { "type": "command", "run": "true" } }),
        serde_json::json!([]),
    );
    // The fixture names every flow `flow`; this one must be `demo`, the name saved below.
    existing["name"] = serde_json::json!("demo");
    fx.save(&existing);
    fx.app.session.swarm_state = Some(swarm_of(vec![subtask("s1", &[])]));

    fx.app.execute_slash_command("/swarm save demo").await;

    assert_eq!(open_name(&fx), None, "{}", replies(&fx));
    assert!(replies(&fx).contains("Not saved"), "{}", replies(&fx));
}

#[tokio::test]
async fn test_swarm_save_refuses_an_agent_type_the_app_does_not_have() {
    let mut fx = Fixture::new();
    let mut task = subtask("s1", &[]);
    task.agent_type = Some("no-such-agent".to_string());
    fx.app.session.swarm_state = Some(swarm_of(vec![task]));

    fx.app.execute_slash_command("/swarm save demo").await;

    assert_eq!(open_name(&fx), None, "{}", replies(&fx));
    assert!(replies(&fx).contains("no-such-agent"), "{}", replies(&fx));
}

#[tokio::test]
async fn test_swarm_save_refuses_while_another_workflow_is_open() {
    let mut fx = Fixture::new();
    fx.app.session.swarm_state = Some(swarm_of(vec![subtask("s1", &[])]));
    fx.app.execute_slash_command("/swarm save first").await;
    assert_eq!(open_name(&fx).as_deref(), Some("first"));

    fx.app.execute_slash_command("/swarm save second").await;

    assert_eq!(open_name(&fx).as_deref(), Some("first"));
    assert!(
        replies(&fx).contains("Close the open workflow first"),
        "{}",
        replies(&fx)
    );
}

#[tokio::test]
async fn test_swarm_save_with_no_swarm_says_so() {
    let mut fx = Fixture::new();

    fx.app.execute_slash_command("/swarm save demo").await;

    assert_eq!(open_name(&fx), None);
    assert!(
        replies(&fx).contains("No active swarm to save"),
        "{}",
        replies(&fx)
    );
}

#[tokio::test]
async fn test_swarm_save_without_a_name_shows_the_usage() {
    let mut fx = Fixture::new();
    fx.app.session.swarm_state = Some(swarm_of(vec![subtask("s1", &[])]));

    fx.app.execute_slash_command("/swarm save").await;

    assert_eq!(open_name(&fx), None);
    assert!(
        replies(&fx).contains("Usage: `/swarm save <name>`"),
        "{}",
        replies(&fx)
    );
}
