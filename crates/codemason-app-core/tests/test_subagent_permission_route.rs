//! A sub-agent's permission prompt reaches the session that spawned it
//! (deep-refactor audit 2026-12-05, AC2-04, owner decision D-01).
//!
//! A sub-agent runs in its own child session, so its `PermissionRequested`
//! carries the child's id. The app used to queue only requests for the
//! focused session's own id, so the prompt was dropped and the sub-agent was
//! denied when it timed out. These cases pin the routing: the request is
//! queued in the nearest open ancestor session, keeps the child's id (so the
//! reply reaches the sub-agent), and names the sub-agent in its description.

use codemason_agent::event::Event;
use codemason_agent::task::TaskEntry;
use codemason_app_core::app::App;

#[path = "support/mod.rs"]
mod support;

/// A running sub-agent task: `agent` in session `child`, spawned by `parent`.
fn task(child: &str, parent: &str, agent: &str) -> TaskEntry {
    TaskEntry {
        id: format!("task-{child}"),
        parent_session_id: parent.to_string(),
        child_session_id: child.to_string(),
        agent_name: agent.to_string(),
        task_prompt: "look around".to_string(),
        model: None,
        background: true,
        detached: false,
        status: codemason_agent::task::TaskStatus::Running,
        result: None,
        error: None,
        created_at: chrono::Utc::now(),
        completed_at: None,
        reported: false,
        waiter_count: 0,
        output_file: None,
        report_status: codemason_agent::task::ReportStatus::default(),
        time_bound_secs: None,
    }
}

/// A permission request from session `session`.
fn request(session: &str, id: &str) -> Event {
    Event::PermissionRequested {
        session_id: session.to_string(),
        request_id: id.to_string(),
        permission: "file:read".to_string(),
        description: "read: /etc/hosts".to_string(),
        options: vec![],
        tool_call: None,
        timeout_secs: None,
    }
}

/// An app focused on session `s1`.
fn focused_app() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some("s1".to_string());
    app
}

#[tokio::test]
async fn test_subagent_permission_reaches_the_focused_parent() {
    let mut app = focused_app();
    app.active_tasks.push(task("c1", "s1", "explore"));

    app.handle_event(request("c1", "p1")).await;

    let queued = app
        .session
        .permission_queue
        .front()
        .expect("the sub-agent's request is queued in its parent's dialog");
    assert_eq!(queued.id, "p1");
    assert_eq!(
        queued.session_id, "c1",
        "the request keeps the sub-agent's session, so the reply reaches it"
    );
    assert!(
        queued.patterns[0].contains("explore"),
        "the dialog names the sub-agent asking: {:?}",
        queued.patterns
    );
}

#[tokio::test]
async fn test_nested_subagent_permission_reaches_the_nearest_open_session() {
    let mut app = focused_app();
    app.active_tasks.push(task("c1", "s1", "general"));
    app.active_tasks.push(task("g1", "c1", "explore"));

    app.handle_event(request("g1", "p2")).await;

    let queued = app
        .session
        .permission_queue
        .front()
        .expect("a grandchild's request is queued in the focused ancestor");
    assert_eq!(queued.session_id, "g1");
}

#[tokio::test]
async fn test_permission_for_an_unrelated_session_is_still_ignored() {
    let mut app = focused_app();
    app.active_tasks.push(task("c1", "s1", "explore"));

    app.handle_event(request("stranger", "p3")).await;

    assert!(app.session.permission_queue.is_empty());
}

#[tokio::test]
async fn test_subagent_permission_of_a_background_session_queues_there() {
    let mut app = support::make_app();
    // The slash gate creates session A; `/session new` then focuses B.
    app.execute_slash_command("/session new").await;
    let a = app
        .background
        .iter()
        .next()
        .and_then(|v| v.session_id.clone())
        .expect("background session A");
    app.active_tasks.push(task("c1", &a, "explore"));

    app.handle_event(request("c1", "p4")).await;

    let view = app
        .background
        .iter()
        .find(|v| v.session_id.as_deref() == Some(a.as_str()))
        .expect("A is in the background");
    assert_eq!(
        view.permission_queue.len(),
        1,
        "queued in A, shown on switch"
    );
    assert!(
        app.session.permission_queue.is_empty(),
        "no dialog opens over the focused session"
    );
}

/// The reply a sub-agent's request gets from another surface carries the
/// child's id.
fn reply(session: &str, id: &str) -> Event {
    Event::PermissionReplied {
        session_id: session.to_string(),
        request_id: id.to_string(),
        allowed: true,
        decision: codemason_agent::permission::PermissionDecision::Once,
    }
}

/// A reply from another surface settles the sub-agent's request queued in the
/// focused parent, so its dialog closes instead of lingering.
#[tokio::test]
async fn test_subagent_permission_reply_settles_the_parent_queue() {
    let mut app = focused_app();
    app.active_tasks.push(task("c1", "s1", "explore"));
    app.handle_event(request("c1", "p5")).await;
    assert_eq!(app.session.permission_queue.len(), 1);

    app.handle_event(reply("c1", "p5")).await;

    assert!(
        app.session.permission_queue.is_empty(),
        "the reply carrying the child's id removes the queued request"
    );
}

/// The same reply settles a request queued in a background parent.
#[tokio::test]
async fn test_subagent_permission_reply_settles_a_background_queue() {
    let mut app = support::make_app();
    app.execute_slash_command("/session new").await;
    let a = app
        .background
        .iter()
        .next()
        .and_then(|v| v.session_id.clone())
        .expect("background session A");
    app.active_tasks.push(task("c1", &a, "explore"));
    app.handle_event(request("c1", "p6")).await;

    app.handle_event(reply("c1", "p6")).await;

    let view = app
        .background
        .iter()
        .find(|v| v.session_id.as_deref() == Some(a.as_str()))
        .expect("A is in the background");
    assert!(view.permission_queue.is_empty());
}

/// A running grandchild whose own parent has finished (its task left
/// `active_tasks`) still reaches the open grandparent, through the links
/// `subagent_parents` keeps.
#[tokio::test]
async fn test_subagent_permission_passes_a_finished_intermediate_parent() {
    let mut app = focused_app();
    app.subagent_parents
        .insert("c1".to_string(), "s1".to_string());
    app.subagent_parents
        .insert("g1".to_string(), "c1".to_string());
    app.active_tasks.push(task("g1", "c1", "explore"));

    app.handle_event(request("g1", "p7")).await;

    assert_eq!(
        app.session
            .permission_queue
            .front()
            .map(|r| r.session_id.as_str()),
        Some("g1")
    );
}
