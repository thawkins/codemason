//! A `/swarm` whose session is parked in the background keeps working in its
//! own project (deep-refactor audit 2026-12-05, AC3-01/AC3-02). The parked
//! session's housekeeping ran with the focused session's `cwd_path`, so its
//! team was looked up (and a new swarm's team created) in the wrong project.

use codemason_agent::team::task::Task;
use codemason_agent::team::{
    MemberStatus, SwarmDecomposition, SwarmState, TaskStatus, TaskStore, TeamMember, TeamStore,
};

#[path = "support/mod.rs"]
mod support;

/// A fresh project directory under `target/temp`, never the repository.
fn project(tag: &str) -> std::path::PathBuf {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/test_swarm_parked_session")
        .join(format!("{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".codemason")).expect("project dir");
    dir
}

#[tokio::test]
async fn test_swarm_parked_session_completes_its_own_team() {
    let mut app = support::make_app();
    // The slash gate creates the first session; `/session new` focuses B.
    app.execute_slash_command("/session new").await;
    let b = app.session.session_id.clone().expect("focused session B");
    let focused_cwd = app.cwd_path.clone();

    let elsewhere = project("completion").canonicalize().expect("project");
    let team = "swarm-parked";
    let store = TeamStore::create(team, "s-lead", &elsewhere, true).expect("team");
    let tasks = TaskStore::open(&store.dir).expect("task store");
    // A task its teammate claimed and was working on when it went idle.
    let mut claimed = Task::new("s1", "Claimed work");
    claimed.status = TaskStatus::InProgress;
    claimed.assigned_to = Some("tm-001".to_string());
    tasks.add_task(claimed).await.expect("task");

    // Session A works in `elsewhere` and runs a swarm there.
    let a = app
        .session_processor
        .session_manager
        .create_session(elsewhere.clone())
        .expect("session in another project");
    app.switch_to_session(&a.id).expect("focus A");
    assert_eq!(app.cwd_path, elsewhere);
    app.session.swarm_state = Some(SwarmState {
        team_name: team.to_string(),
        prompt: "go".to_string(),
        decomposition: SwarmDecomposition { tasks: Vec::new() },
        spawned: true,
        completed: false,
        default_agent_type: None,
    });
    let mut member = TeamMember::new("swarm-s1", "tm-001", "general");
    member.status = MemberStatus::Idle;
    app.session.team_members = vec![member];
    app.session.swarm_completion_last_poll = std::time::Instant::now()
        .checked_sub(std::time::Duration::from_secs(3))
        .expect("instant");

    // Park A behind B, whose project is elsewhere.
    app.switch_to_session(&b).expect("focus B");
    assert_eq!(app.cwd_path, focused_cwd);
    assert_ne!(focused_cwd, elsewhere);

    app.poll_background_sessions().await;
    assert_eq!(
        app.cwd_path, focused_cwd,
        "the focused directory is restored"
    );

    // Every member is idle, so the poll completes the team's open tasks -
    // which it can only do if it found the team in A's own project.
    let mut status = TaskStatus::InProgress;
    for _ in 0..200 {
        status = TaskStore::open(&store.dir)
            .expect("task store")
            .read()
            .expect("tasks")
            .tasks[0]
            .status
            .clone();
        if status == TaskStatus::Completed {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(status, TaskStatus::Completed);
}
