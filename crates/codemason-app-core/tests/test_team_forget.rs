//! One reset for a team that is closed or removed (deep-refactor audit
//! 2026-12-05, AC-02). Six hand-written copies had drifted: deleting a leader
//! left `swarm_state` naming its team, and `/team delete <name>` left a parked
//! view with the deleted team open.

use codemason_agent::team::{SwarmDecomposition, SwarmState, TeamStore};
use codemason_app_core::agent_rows::{AgentTarget, AgentVerb, perform};
use codemason_app_core::app::App;

#[path = "support/mod.rs"]
mod support;

/// A fresh project directory under `target/temp`, never the repository.
fn project(tag: &str) -> std::path::PathBuf {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/test_team_forget")
        .join(format!("{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".codemason/teams")).expect("project dir");
    dir.canonicalize().expect("project")
}

fn swarm(team: &str) -> SwarmState {
    SwarmState {
        team_name: team.to_string(),
        prompt: "go".to_string(),
        decomposition: SwarmDecomposition { tasks: Vec::new() },
        spawned: true,
        completed: false,
        default_agent_type: None,
    }
}

/// An app working in `dir`, with session A parked behind focused session B.
/// Returns `(app, a)`.
async fn two_sessions(dir: &std::path::Path) -> (App, String) {
    let mut app = support::make_app();
    app.cwd_path = dir.to_path_buf();
    app.session.directory = dir.to_path_buf();
    app.execute_slash_command("/session new").await;
    let a = app
        .background
        .iter()
        .next()
        .and_then(|v| v.session_id.clone())
        .expect("background session A");
    app.cwd_path = dir.to_path_buf();
    (app, a)
}

#[tokio::test]
async fn test_team_forget_deleting_a_leader_clears_its_swarm() {
    let dir = project("leader");
    let mut app = support::make_app();
    app.cwd_path = dir.clone();
    app.session.swarm_state = Some(swarm("alpha"));

    perform(
        &mut app,
        AgentVerb::Delete,
        &AgentTarget::Leader {
            session_id: "lead-1".to_string(),
            team_name: "alpha".to_string(),
        },
    );

    assert!(
        app.session.swarm_state.is_none(),
        "a deleted leader's swarm is no longer active (`/swarm status`, `start_swarm`)"
    );
}

#[tokio::test]
async fn test_team_forget_team_delete_closes_it_in_a_parked_view() {
    let dir = project("delete");
    let store = TeamStore::create("alpha", "lead-1", &dir, true).expect("team");
    let (mut app, a) = two_sessions(&dir).await;
    let index = app.background.position(&a).expect("parked");
    {
        let view = app.background.view_mut_for_test(index);
        view.active_team = Some(store.config.clone());
        view.swarm_state = Some(swarm("alpha"));
    }

    app.execute_slash_command("/team delete alpha --force")
        .await;

    assert_eq!(app.status, "team deleted");
    let view = app
        .background
        .iter()
        .find(|v| v.session_id.as_deref() == Some(a.as_str()))
        .expect("parked");
    assert!(
        view.active_team.is_none(),
        "the parked view no longer shows the deleted team"
    );
    assert!(view.swarm_state.is_none(), "nor its swarm");
}
