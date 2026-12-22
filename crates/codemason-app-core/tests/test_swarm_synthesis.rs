//! The `/swarm` synthesis step belongs to the swarm's team leader: when
//! every task is done the frontend reports the tally only, and makes no
//! synthesis LLM call of its own.
//!
//! Every file is written under the workspace `target/temp/`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use codemason_agent::message::MessagePart;
use codemason_agent::team::task::Task;
use codemason_agent::team::{
    MemberStatus, SwarmDecomposition, SwarmState, SwarmSubtask, TaskStatus, TaskStore, TeamMember,
    TeamStore,
};
use codemason_app_core::app::App;

#[path = "support/mod.rs"]
mod support;

const TEAM: &str = "swarm-synthesis";

/// A fresh scratch project (with a `.codemason/` directory) under the
/// workspace `target/temp/`.
fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/tui-swarm-synthesis")
        .join(format!("{name}-{}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).expect("clear scratch dir");
    }
    std::fs::create_dir_all(dir.join(".codemason")).expect("create scratch project");
    dir.canonicalize().expect("canonical scratch dir")
}

/// Whether any chat message holds text containing `needle`.
fn chat_contains(app: &App, needle: &str) -> bool {
    app.session.messages.iter().any(|m| {
        m.parts
            .iter()
            .any(|p| matches!(p, MessagePart::Text { text } if text.contains(needle)))
    })
}

/// A swarm whose one task is completed with a result and whose teammate is
/// idle, so the next completion pass finalises it.
async fn finished_swarm(dir: &Path) -> App {
    let store = TeamStore::create(TEAM, "lead-session", dir, true).expect("create team");
    let mut task = Task::new("s1", "Title s1");
    task.status = TaskStatus::Completed;
    task.assigned_to = Some("tm-001".to_string());
    task.result = Some("s1 result".to_string());
    TaskStore::open(&store.dir)
        .expect("task store")
        .add_task(task)
        .await
        .expect("seed task");

    let mut app = support::make_app();
    app.session.session_id = Some("lead-session".to_string());
    app.cwd_path = dir.to_path_buf();
    app.session.directory = dir.to_path_buf();
    app.session.active_team = Some(store.config.clone());
    let mut member = TeamMember::new("swarm-s1", "tm-001", "general");
    member.status = MemberStatus::Idle;
    app.session.team_members = vec![member];
    app.session.swarm_state = Some(SwarmState {
        team_name: TEAM.to_string(),
        prompt: "Harden auth".to_string(),
        decomposition: SwarmDecomposition {
            tasks: vec![SwarmSubtask {
                id: "s1".to_string(),
                title: "Title s1".to_string(),
                description: String::new(),
                depends_on: Vec::new(),
                agent_type: None,
                model: None,
            }],
        },
        spawned: true,
        completed: false,
        default_agent_type: None,
    });
    app.session.swarm_completion_last_poll = Instant::now()
        .checked_sub(Duration::from_secs(3))
        .expect("clock");
    app
}

/// Run completion passes until the swarm is finalised. The first pass hands
/// the leftover-task auto-completion to the runtime; a later pass, once that
/// job has ended, reads the tally and finalises.
async fn finalise(app: &mut App) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !app
        .session
        .swarm_state
        .as_ref()
        .is_some_and(|s| s.completed)
    {
        assert!(Instant::now() < deadline, "swarm never finalised");
        app.session.swarm_completion_last_poll = Instant::now()
            .checked_sub(Duration::from_secs(3))
            .expect("clock");
        app.poll_swarm_completion().await;
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// A finished swarm reports its tally and hands the combined answer to the
/// team leader: no synthesis call, no "Swarm Result" from the frontend.
#[tokio::test]
async fn test_swarm_completion_leaves_synthesis_to_the_leader() {
    let dir = scratch("leader-synthesis");
    let mut app = finished_swarm(&dir).await;
    app.session.selected_model = Some("no-such-provider/model".to_string());
    finalise(&mut app).await;
    assert!(chat_contains(&app, "Swarm Complete: swarm-synthesis"));
    assert!(chat_contains(&app, "The team leader combines the results"));
    app.poll_pending_swarm().await;
    assert!(!chat_contains(&app, "Swarm Result"));
    assert!(!chat_contains(&app, "Synthesis Failed"));
    assert!(
        TeamStore::load_by_name(TEAM, &dir).is_ok(),
        "the frontend does not clean the swarm team up; its leader does"
    );
    std::fs::remove_dir_all(&dir).expect("clean scratch dir");
}

/// Finalise a swarm whose tasks are `(task status, status of its teammate)`;
/// returns the app and each task's final status.
async fn finalise_with(name: &str, rows: &[(TaskStatus, MemberStatus)]) -> (App, Vec<TaskStatus>) {
    let dir = scratch(name);
    let mut app = finished_swarm(&dir).await;
    let team_dir = TeamStore::load_by_name(TEAM, &dir).expect("team").dir;
    let store = TaskStore::open(&team_dir).expect("task store");
    store
        .write_through(|list| {
            list.tasks.clear();
            for (index, (status, _)) in rows.iter().enumerate() {
                let mut task = Task::new(format!("s{index}"), format!("Title s{index}"));
                task.status = *status;
                task.assigned_to = Some(format!("tm-00{index}"));
                list.tasks.push(task);
            }
        })
        .expect("seed tasks");
    app.session.team_members = rows
        .iter()
        .enumerate()
        .map(|(index, (_, status))| {
            let mut member = TeamMember::new(
                format!("swarm-s{index}"),
                format!("tm-00{index}"),
                "general",
            );
            member.status = *status;
            member
        })
        .collect();
    finalise(&mut app).await;
    let tasks = store.read().expect("read tasks").tasks;
    std::fs::remove_dir_all(&dir).expect("clean scratch dir");
    (app, tasks.iter().map(|t| t.status).collect())
}

/// A teammate that failed did not finish its task: the end of the swarm leaves
/// that task open and counts it as failed. Idle and stopped teammates' tasks
/// are completed as before.
#[tokio::test]
async fn test_swarm_completion_does_not_complete_a_failed_members_task() {
    let (app, statuses) = Box::pin(finalise_with(
        "failed-member",
        &[
            (TaskStatus::InProgress, MemberStatus::Failed),
            (TaskStatus::InProgress, MemberStatus::Idle),
            (TaskStatus::InProgress, MemberStatus::Stopped),
        ],
    ))
    .await;
    assert_eq!(
        statuses,
        [
            TaskStatus::InProgress,
            TaskStatus::Completed,
            TaskStatus::Completed
        ]
    );
    assert!(chat_contains(&app, "(2 completed, 1 failed/cancelled)"));
}

/// Each task is counted once: a failed teammate whose task was already
/// cancelled or completed adds nothing.
#[tokio::test]
async fn test_swarm_completion_counts_a_failed_members_closed_task_once() {
    let (app, _) = Box::pin(finalise_with(
        "failed-closed",
        &[
            (TaskStatus::InProgress, MemberStatus::Failed),
            (TaskStatus::Cancelled, MemberStatus::Failed),
            (TaskStatus::Completed, MemberStatus::Failed),
        ],
    ))
    .await;
    assert!(chat_contains(&app, "(1 completed, 2 failed/cancelled)"));
}
