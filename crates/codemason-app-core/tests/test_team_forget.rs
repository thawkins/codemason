//! One reset for a team that is closed or removed (deep-refactor audit
//! 2026-12-05, AC-02). Six hand-written copies had drifted: deleting a leader
//! left `swarm_state` naming its team, and `/team delete <name>` left a parked
//! view with the deleted team open.

use codemason_agent::team::{SwarmDecomposition, SwarmState, TeamStore};
use codemason_app_core::agent_rows::{AgentTarget, AgentVerb, perform};
use codemason_app_core::app::App;
use codemason_app_core::status_text;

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
    app.session.directory = dir.clone();
    // A leader session working in `dir`, which leads `alpha` there.
    let lead = app
        .session_processor
        .session_manager
        .create_session(dir.clone())
        .expect("leader session")
        .id;
    TeamStore::create("alpha", &lead, &dir, true).expect("team");
    app.session.swarm_state = Some(swarm("alpha"));

    perform(
        &mut app,
        AgentVerb::Delete,
        &AgentTarget::Leader {
            session_id: lead,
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

    assert_eq!(app.status, status_text::TEAM_DELETED);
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

#[tokio::test]
async fn test_team_forget_team_delete_leaves_another_projects_team_alone() {
    // The #184 review: the reset matched by name only, so deleting one
    // project's `alpha` closed a parked session's `alpha` in another project.
    let here = project("here");
    let there = project("there");
    TeamStore::create("alpha", "lead-here", &here, true).expect("team here");
    let theirs = TeamStore::create("alpha", "lead-there", &there, true).expect("team there");
    let mut app = support::make_app();
    app.cwd_path = here.clone();
    app.session.directory = here.clone();
    app.execute_slash_command("/session list").await;
    let focused = app.session.session_id.clone().expect("focused");
    let parked = app
        .session_processor
        .session_manager
        .create_session(there.clone())
        .expect("session there")
        .id;
    app.switch_to_session(&parked).expect("focus there");
    app.session.active_team = Some(theirs.config.clone());
    app.session.swarm_state = Some(swarm("alpha"));
    app.switch_to_session(&focused).expect("focus here");
    assert_eq!(app.cwd_path, here);

    app.execute_slash_command("/team delete alpha --force")
        .await;

    assert_eq!(app.status, status_text::TEAM_DELETED);
    let view = app
        .background
        .iter()
        .find(|v| v.session_id.as_deref() == Some(parked.as_str()))
        .expect("parked");
    assert!(
        view.active_team.is_some(),
        "the other project's team stays open"
    );
    assert!(view.swarm_state.is_some(), "and its swarm");
    assert!(theirs.dir.is_dir(), "and its folder");
}

#[tokio::test]
async fn test_team_forget_clears_focus_by_its_own_team() {
    // The #184 review: the focus is keyed by its own team, which need not be
    // the active one.
    let dir = project("focus");
    let alpha = TeamStore::create("alpha", "lead-1", &dir, true).expect("alpha");
    TeamStore::create("beta", "lead-1", &dir, true).expect("beta");
    let mut app = support::make_app();
    app.cwd_path = dir.clone();
    app.session.directory = dir.clone();
    app.execute_slash_command("/session list").await;
    app.session.active_team = Some(alpha.config.clone());
    app.session.focused_teammate = Some(("beta".to_string(), "tm-1".to_string()));

    // Removing the active team leaves another team's focused teammate...
    app.execute_slash_command("/team delete alpha --force")
        .await;
    assert!(app.session.active_team.is_none(), "alpha was removed");
    assert_eq!(
        app.session.focused_teammate,
        Some(("beta".to_string(), "tm-1".to_string()))
    );
    // ...and removing the focused teammate's team clears it, though that
    // team is not the active one.
    app.execute_slash_command("/team delete beta --force").await;
    assert_eq!(app.session.focused_teammate, None);
}
