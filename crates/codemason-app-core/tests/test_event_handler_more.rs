//! Additional `App::handle_event` coverage for the event-handler arms the
//! existing `test_widgets_and_events_extra.rs` suite does not exercise:
//! permission/question replies, agent-switch/restore requests, task
//! completion, the sub-agent suspend/resume/kill/cancel lifecycle, background
//! task updates, team P2P messages and cleanup, memory cache invalidation,
//! model-download failure, the GitHub/GitLab device-flow outcomes, the
//! no-op/unknown variants, and the MCP initialization sentinel.
//!
//! Tests only - no production logic is touched.

use codemason_agent::event::{Event, FinishReason};
use codemason_agent::message::{MessagePart, Role};
use codemason_agent::permission::PermissionDecision;
use codemason_agent::task::TaskEntry;
use codemason_agent::team::{MemberStatus, TeamConfig, TeamMember};
use codemason_app_core::app::App;
use codemason_app_core::app::PlanApprovalState;
use codemason_app_core::status_text;

#[path = "support/mod.rs"]
mod support;

fn app_with_session(session: &str) -> App {
    let mut app = support::make_app();
    app.session.session_id = Some(session.to_string());
    app
}

fn joined_text(app: &App) -> String {
    app.session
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

fn task_entry(id: &str, child: &str) -> TaskEntry {
    TaskEntry {
        id: id.to_string(),
        parent_session_id: "s1".to_string(),
        child_session_id: child.to_string(),
        agent_name: "explore".to_string(),
        task_prompt: "do work".to_string(),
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

// ===========================================================================
// Permission / question replies
// ===========================================================================

#[tokio::test]
async fn permission_replied_removes_request_and_restores_working_status() {
    let mut app = app_with_session("s1");
    app.handle_event(Event::PermissionRequested {
        session_id: "s1".to_string(),
        request_id: "req-1".to_string(),
        permission: "file:write".to_string(),
        description: "write a file".to_string(),
        options: Vec::new(),
        tool_call: None,
        timeout_secs: None,
    })
    .await;
    assert_eq!(app.session.permission_queue.len(), 1);

    app.handle_event(Event::PermissionReplied {
        session_id: "s1".to_string(),
        request_id: "req-1".to_string(),
        allowed: true,
        decision: PermissionDecision::Once,
    })
    .await;
    assert!(
        app.session.permission_queue.is_empty(),
        "the answered request is removed"
    );
    assert!(
        app.status.contains(status_text::PROCESSING),
        "an empty permission queue restores the working status, got: {}",
        app.status
    );
}

#[tokio::test]
async fn duplicate_permission_request_is_deduplicated() {
    let mut app = app_with_session("s1");
    for _ in 0..2 {
        app.handle_event(Event::PermissionRequested {
            session_id: "s1".to_string(),
            request_id: "dup".to_string(),
            permission: "bash".to_string(),
            description: "run".to_string(),
            options: Vec::new(),
            tool_call: None,
            timeout_secs: None,
        })
        .await;
    }
    assert_eq!(
        app.session.permission_queue.len(),
        1,
        "the duplicate is ignored"
    );
}

#[tokio::test]
async fn question_answered_removes_request() {
    let mut app = app_with_session("s1");
    app.handle_event(Event::QuestionRequested {
        secret: false,
        session_id: "s1".to_string(),
        request_id: "q-1".to_string(),
        question: "pick one".to_string(),
        options: vec!["a".to_string(), "b".to_string()],
        default_index: Some(1),
    })
    .await;
    assert_eq!(app.session.questions.len(), 1);
    assert_eq!(
        app.session.questions[0].selected_index, 1,
        "the default index pre-selects"
    );

    app.handle_event(Event::QuestionAnswered {
        session_id: "s1".to_string(),
        request_id: "q-1".to_string(),
        response: "b".to_string(),
        secret: false,
    })
    .await;
    assert!(app.session.questions.is_empty());
}

#[tokio::test]
async fn question_requested_from_non_current_session_still_pends() {
    // Questions from any session are recorded (a sub-agent may need input), and
    // the retired `question_queue` is gone (spec `userquestion` FR-001), so the
    // assertion is on the per-request list. A question for another session is
    // attributed to that session's own list by its `session_id`, which is what
    // makes per-session confinement (FR-013) testable at all.
    let mut app = app_with_session("s1");
    app.handle_event(Event::QuestionRequested {
        secret: false,
        session_id: "child-9".to_string(),
        request_id: "q-x".to_string(),
        question: "child question".to_string(),
        options: Vec::new(),
        default_index: None,
    })
    .await;
    assert_eq!(app.session.questions.len(), 1);
    assert_eq!(
        app.session.questions[0].request.session_id, "child-9",
        "the request keeps the session that asked it, not the focused one"
    );
}

// ===========================================================================
// Agent switch / restore requests
// ===========================================================================

#[tokio::test]
async fn agent_switch_requested_records_pending_plan_task() {
    let mut app = app_with_session("s1");
    app.handle_event(Event::AgentSwitchRequested {
        session_id: "s1".to_string(),
        to: "plan".to_string(),
        task: "plan the work".to_string(),
        context: "extra context".to_string(),
    })
    .await;
    let (task, context) = app
        .session
        .pending_plan_task
        .clone()
        .expect("pending plan task set");
    assert_eq!(task, "plan the work");
    assert_eq!(context, "extra context");
}

#[tokio::test]
async fn agent_restore_requested_opens_plan_approval_widget() {
    let mut app = app_with_session("s1");
    app.handle_event(Event::AgentRestoreRequested {
        session_id: "s1".to_string(),
        summary: "the plan summary".to_string(),
    })
    .await;
    let pending = app
        .session
        .plan_approval_pending
        .as_ref()
        .expect("plan approval widget opened");
    assert_eq!(pending.plan_text, "the plan summary");
    // The widget is anchored after the last message of the transcript, which
    // is the assistant message carrying the plan; a turn that carried on would
    // grow past it, so the message is closed here.
    assert_eq!(
        pending.anchor,
        app.session.messages.last().map(|m| m.id.clone())
    );
    assert!(
        app.session.force_new_message,
        "the turn is closed at the plan"
    );
}

// ===========================================================================
// Task completion + autopilot
// ===========================================================================

#[tokio::test]
async fn task_completed_stops_autopilot_and_renders_summary() {
    let mut app = app_with_session("s1");
    app.session.autopilot_enabled = true;
    app.session.autopilot_started_at = Some(std::time::Instant::now());
    app.handle_event(Event::TaskCompleted {
        session_id: "s1".to_string(),
        summary: "all done".to_string(),
    })
    .await;
    assert!(
        !app.session.autopilot_enabled,
        "autopilot stops on task completion"
    );
    assert!(app.session.last_task_completed_at.is_some());
    let text = joined_text(&app);
    assert!(text.contains("Task Complete"), "got: {text}");
}

/// A sub-agent's `agent_complete` must not stop the primary's autopilot run.
///
/// `agent_complete` publishes `TaskCompleted` carrying the *calling* session's
/// id. A sub-agent calls it at the end of every run (it is mandatory there), so
/// the handler must scope the arm to the primary session: if it matched a child
/// session the primary's autopilot would be cancelled by whatever sub-agent
/// happened to finish first.
#[tokio::test]
async fn subagent_completion_leaves_primary_autopilot_running() {
    let mut app = app_with_session("primary");
    app.session.autopilot_enabled = true;
    app.session.autopilot_started_at = Some(std::time::Instant::now());
    app.session.autopilot_time_limit_secs = Some(5000);
    app.active_tasks.push(task_entry("t1", "child-1"));

    // The child session completes with its own `agent_complete`.
    app.handle_event(Event::TaskCompleted {
        session_id: "child-1".to_string(),
        summary: "sub-agent finished".to_string(),
    })
    .await;

    assert!(
        app.session.autopilot_enabled,
        "a sub-agent's agent_complete must not stop the primary's autopilot"
    );
    assert!(
        app.session.autopilot_started_at.is_some(),
        "the primary's autopilot start stamp must survive"
    );
    assert_eq!(
        app.session.autopilot_time_limit_secs,
        Some(5000),
        "the primary's autopilot time limit must survive"
    );
    assert!(
        app.session.autopilot_pending_continue.is_none(),
        "a sub-agent completion must not schedule a primary continuation"
    );
    let text = joined_text(&app);
    assert!(
        !text.contains("Task Complete"),
        "a sub-agent's summary must not be rendered as the primary's task completion:\n{text}"
    );
}

/// A descendant's `agent_complete` is routine: it logs against the child's
/// own output view and leaves every primary-run field untouched.
///
/// `agent_complete` is mandatory for every child run, so a teammate or
/// sub-agent finishing must never read as the primary's task completion.
#[tokio::test]
async fn subagent_completion_logs_against_its_own_session_only() {
    let mut app = app_with_session("primary");
    app.session.autopilot_enabled = true;
    app.session.autopilot_started_at = Some(std::time::Instant::now());
    app.session.autopilot_time_limit_secs = Some(5000);
    app.active_tasks.push(task_entry("t1", "child-1"));

    app.handle_event(Event::TaskCompleted {
        session_id: "child-1".to_string(),
        summary: "wrote the report".to_string(),
    })
    .await;

    // The primary's completion clock is untouched, so the running turn's
    // continuation logic still sees "not completed".
    assert!(
        app.session.last_task_completed_at.is_none(),
        "a child completion must not mark the PRIMARY task complete"
    );
    assert_eq!(
        app.status,
        status_text::READY,
        "a child completion must not overwrite the primary's status"
    );
    // The summary is attributed to the child, not to the primary transcript.
    assert!(
        !joined_text(&app).contains("Task Complete"),
        "no primary Task Complete banner is rendered for a child"
    );
    assert!(
        app.log_entries.iter().any(|e| {
            e.session_id.as_deref() == Some("child-1") && e.message.contains("wrote the report")
        }),
        "the completion is logged against the child session for its output view: {:?}",
        app.log_entries
            .iter()
            .map(|e| &e.message)
            .collect::<Vec<_>>()
    );
}

/// The `MessageEnd` that ends an autopilot turn must not schedule a
/// continuation when the same drain already delivered the primary's
/// `TaskCompleted`.
///
/// The two events are published back-to-back by the agent loop (`agent_complete`
/// publishes `TaskCompleted` from the tool, then the loop breaks and publishes
/// `MessageEnd`). Both land in the same `event_rx` drain, so whichever arrives
/// second must observe the first: the continuation is suppressed by
/// `last_task_completed_at`, and autopilot stays off. If the drain order is
/// reversed in a future publish sequence, autopilot must still end.
#[tokio::test]
async fn primary_completion_and_message_end_in_one_drain_stop_autopilot() {
    // TaskCompleted first, then MessageEnd - the production publish order.
    let mut app = app_with_session("s1");
    app.session.autopilot_enabled = true;
    app.session.autopilot_started_at = Some(std::time::Instant::now());
    app.session.autopilot_time_limit_secs = Some(5000);

    app.handle_event(Event::TaskCompleted {
        session_id: "s1".to_string(),
        summary: "all done".to_string(),
    })
    .await;
    app.handle_event(Event::MessageEnd {
        session_id: "s1".to_string(),
        message_id: "m1".to_string(),
        reason: FinishReason::Stop,
    })
    .await;

    assert!(
        !app.session.autopilot_enabled,
        "autopilot stays off after the primary's agent_complete"
    );
    assert!(
        app.session.autopilot_pending_continue.is_none(),
        "no continuation is scheduled once the primary completed"
    );

    // Reversed order must also end the run.
    let mut app = app_with_session("s1");
    app.session.autopilot_enabled = true;
    app.session.autopilot_started_at = Some(std::time::Instant::now());
    app.session.autopilot_time_limit_secs = Some(5000);

    app.handle_event(Event::MessageEnd {
        session_id: "s1".to_string(),
        message_id: "m2".to_string(),
        reason: FinishReason::Stop,
    })
    .await;
    app.handle_event(Event::TaskCompleted {
        session_id: "s1".to_string(),
        summary: "all done".to_string(),
    })
    .await;

    assert!(
        !app.session.autopilot_enabled,
        "autopilot ends whichever order the two events arrive in"
    );
    assert!(
        app.session.autopilot_pending_continue.is_none(),
        "the completion clears any continuation scheduled by MessageEnd"
    );
}

/// A `MessageStart` arriving after the primary's `agent_complete` must not
/// resurrect autopilot.
///
/// `MessageStart` clears `last_task_completed_at` because it marks the start of
/// a fresh user turn. The agent loop keeps publishing lifecycle events after
/// `TaskCompleted` (the `MessageEnd` that closes the turn, then any
/// `AgentNotice`/`SessionUpdated`), so the completion latch is not necessarily
/// the last thing the TUI sees. `poll_autopilot_continue` runs on the following
/// loop wake: with the latch cleared and a continuation still pending, it would
/// dispatch another turn and autopilot would never exit.
///
/// The latch must therefore only be cleared by a turn the user actually
/// started - the guard is `autopilot_enabled`, which is false after
/// `agent_complete` because the completion arm already switched it off.
#[tokio::test]
async fn message_start_after_agent_complete_keeps_autopilot_off() {
    let mut app = app_with_session("s1");
    app.session.autopilot_enabled = true;
    app.session.autopilot_started_at = Some(std::time::Instant::now());
    app.session.autopilot_time_limit_secs = Some(5000);

    // Production order: the tool publishes TaskCompleted, the loop then
    // publishes MessageEnd, and the autopilot continuation for this turn was
    // already scheduled by the MessageEnd handler...
    app.handle_event(Event::TaskCompleted {
        session_id: "s1".to_string(),
        summary: "all done".to_string(),
    })
    .await;
    assert!(
        !app.session.autopilot_enabled,
        "agent_complete exits autopilot"
    );
    assert!(app.session.autopilot_pending_continue.is_none());

    // ...but a stale continuation can still be in flight from an earlier
    // wake, and a late MessageStart must not clear the latch.
    app.session.autopilot_pending_continue = Some("Continue working on the task.".to_string());
    app.handle_event(Event::MessageStart {
        session_id: "s1".to_string(),
        message_id: "m-next".to_string(),
    })
    .await;

    assert!(
        app.session.last_task_completed_at.is_some(),
        "a MessageStart that arrives after agent_complete must not clear the \
         completion latch"
    );

    // The next loop wake must settle autopilot off rather than dispatch.
    codemason_app_core::app::poll_autopilot_continue_for_tests(&mut app);
    assert!(
        !app.session.autopilot_enabled,
        "autopilot must stay off after the primary's agent_complete"
    );
    assert!(
        app.session.autopilot_pending_continue.is_none(),
        "no continuation may survive the completion"
    );
}

// ===========================================================================
// Sub-agent lifecycle (suspend / resume / kill / cancel)
// ===========================================================================

#[tokio::test]
async fn subagent_suspend_resume_toggle_status() {
    let mut app = app_with_session("s1");
    app.active_tasks.push(task_entry("t1", "child-1"));

    app.handle_event(Event::SubagentSuspended {
        session_id: "s1".to_string(),
        task_id: "t1".to_string(),
        child_session_id: "child-1".to_string(),
    })
    .await;
    assert_eq!(
        app.active_tasks[0].status,
        codemason_agent::task::TaskStatus::Suspended
    );

    app.handle_event(Event::SubagentResumed {
        session_id: "s1".to_string(),
        task_id: "t1".to_string(),
        child_session_id: "child-1".to_string(),
    })
    .await;
    assert_eq!(
        app.active_tasks[0].status,
        codemason_agent::task::TaskStatus::Running
    );
}

#[tokio::test]
async fn subagent_killed_force_removes_task() {
    let mut app = app_with_session("s1");
    app.active_tasks.push(task_entry("t1", "child-1"));
    app.handle_event(Event::SubagentKilled {
        session_id: "s1".to_string(),
        task_id: "t1".to_string(),
        child_session_id: "child-1".to_string(),
        force: true,
    })
    .await;
    assert!(app.active_tasks.is_empty());
    assert!(
        app.log_entries
            .iter()
            .any(|e| e.message.contains("Force-killed")),
        "force-kill is logged"
    );
}

#[tokio::test]
async fn subagent_cancelled_without_matching_task_still_logs() {
    let mut app = app_with_session("s1");
    app.handle_event(Event::SubagentCancelled {
        session_id: "s1".to_string(),
        task_id: "ghost".to_string(),
    })
    .await;
    assert!(
        app.log_entries
            .iter()
            .any(|e| e.message.contains("cancelled")),
        "the cancel is logged even without a matching task"
    );
}

// ===========================================================================
// Background task updates
// ===========================================================================

#[tokio::test]
async fn background_task_updated_marks_completed_at_for_terminal_states() {
    let mut app = app_with_session("s1");
    app.handle_event(Event::BackgroundTaskSpawned {
        session_id: "s1".to_string(),
        task_id: "bg-1".to_string(),
        command: "sleep 1".to_string(),
    })
    .await;
    assert_eq!(app.bg_tasks.len(), 1);

    app.handle_event(Event::BackgroundTaskUpdated {
        session_id: "s1".to_string(),
        task_id: "bg-1".to_string(),
        status: "failed".to_string(),
        progress: None,
    })
    .await;
    assert_eq!(app.bg_tasks[0].status, "failed");
    assert!(app.bg_tasks[0].completed_at.is_some());
}

// ===========================================================================
// Team: P2P message, cleanup, teammate suspended/resumed (no-op arms)
// ===========================================================================

#[tokio::test]
async fn teammate_p2p_message_updates_send_and_receive_counts() {
    let mut app = app_with_session("s1");
    app.handle_event(Event::TeammateP2PMessage {
        session_id: "s1".to_string(),
        team_name: "alpha".to_string(),
        from: "tm-001".to_string(),
        to: "tm-002".to_string(),
        message_type: "message".to_string(),
        preview: "hi".to_string(),
    })
    .await;
    assert_eq!(
        app.session
            .team_message_counts
            .get(&("alpha".to_string(), "tm-001".to_string()))
            .copied(),
        Some((1, 0))
    );
    assert_eq!(
        app.session
            .team_message_counts
            .get(&("alpha".to_string(), "tm-002".to_string()))
            .copied(),
        Some((0, 1))
    );
}

#[tokio::test]
async fn team_cleaned_up_clears_members_and_swarm_state() {
    let mut app = app_with_session("s1");
    app.session.active_team = Some(TeamConfig::new("alpha", "s1"));
    app.session
        .team_members
        .push(TeamMember::new("writer", "tm-001", "general"));
    app.show_teams = true;
    app.session.focused_teammate = Some(("alpha".to_string(), "tm-001".to_string()));
    app.session.swarm_state = Some(codemason_agent::team::SwarmState {
        team_name: "alpha".to_string(),
        prompt: "x".to_string(),
        decomposition: codemason_agent::team::SwarmDecomposition { tasks: vec![] },
        spawned: true,
        completed: false,
        default_agent_type: None,
    });

    app.handle_event(Event::TeamCleanedUp {
        session_id: "s1".to_string(),
        team_name: "alpha".to_string(),
    })
    .await;
    assert!(app.session.active_team.is_none());
    assert!(app.session.team_members.is_empty());
    assert!(!app.show_teams);
    assert!(app.session.focused_teammate.is_none());
    assert!(
        app.session.swarm_state.is_none(),
        "the swarm backed by this team is cleared"
    );
}

#[tokio::test]
async fn teammate_idle_and_failed_update_member_status() {
    let mut app = app_with_session("s1");
    app.session
        .team_members
        .push(TeamMember::new("writer", "tm-001", "general"));

    app.handle_event(Event::TeammateIdle {
        session_id: "s1".to_string(),
        team_name: "alpha".to_string(),
        agent_id: "tm-001".to_string(),
    })
    .await;
    assert_eq!(app.session.team_members[0].status, MemberStatus::Idle);

    app.handle_event(Event::TeammateFailed {
        session_id: "s1".to_string(),
        team_name: "alpha".to_string(),
        agent_id: "tm-001".to_string(),
        error: "boom".to_string(),
    })
    .await;
    assert_eq!(app.session.team_members[0].status, MemberStatus::Failed);
    assert_eq!(
        app.session.team_members[0].last_spawn_error.as_deref(),
        Some("boom")
    );
}

#[tokio::test]
async fn team_task_claimed_and_completed_update_member_task_id() {
    let mut app = app_with_session("s1");
    app.session
        .team_members
        .push(TeamMember::new("writer", "tm-001", "general"));

    app.handle_event(Event::TeamTaskClaimed {
        session_id: "s1".to_string(),
        team_name: "alpha".to_string(),
        agent_id: "tm-001".to_string(),
        task_id: "task-7".to_string(),
    })
    .await;
    assert_eq!(app.session.team_members[0].status, MemberStatus::Working);
    assert_eq!(
        app.session.team_members[0].current_task_id.as_deref(),
        Some("task-7")
    );

    app.handle_event(Event::TeamTaskCompleted {
        session_id: "s1".to_string(),
        team_name: "alpha".to_string(),
        agent_id: "tm-001".to_string(),
        task_id: "task-7".to_string(),
    })
    .await;
    assert!(app.session.team_members[0].current_task_id.is_none());
}

#[tokio::test]
async fn teammate_suspended_and_resumed_update_the_member_row() {
    // T-014 (spec `agentui`): the two variants gained explicit arms - the
    // runtime publishes them from the FR-040 suspend/resume dispatch and
    // `/team suspend`, so the row must follow instead of relying on the
    // next render-time store hydration.
    let mut app = app_with_session("s1");
    app.session
        .team_members
        .push(TeamMember::new("writer", "tm-001", "general"));
    assert_eq!(app.session.team_members[0].status, MemberStatus::Spawning);

    app.handle_event(Event::TeammateSuspended {
        session_id: "s1".to_string(),
        team_name: "alpha".to_string(),
        agent_id: "tm-001".to_string(),
    })
    .await;
    assert_eq!(app.session.team_members[0].status, MemberStatus::Suspended);

    app.handle_event(Event::TeammateResumed {
        session_id: "s1".to_string(),
        team_name: "alpha".to_string(),
        agent_id: "tm-001".to_string(),
    })
    .await;
    assert_eq!(app.session.team_members[0].status, MemberStatus::Idle);
}

// ===========================================================================
// Structured-memory cache invalidation
// ===========================================================================

#[tokio::test]
async fn memory_recalled_forgotten_searched_mark_cache_dirty() {
    let mut app = app_with_session("s1");
    app.memory_cache_dirty = false;

    app.handle_event(Event::MemoryRecalled {
        session_id: "s1".to_string(),
        query: "rust".to_string(),
        result_count: 3,
    })
    .await;
    assert!(app.memory_cache_dirty);

    app.memory_cache_dirty = false;
    app.handle_event(Event::MemoryForgotten {
        session_id: "s1".to_string(),
        count: 2,
    })
    .await;
    assert!(app.memory_cache_dirty);

    app.memory_cache_dirty = false;
    app.handle_event(Event::MemorySearched {
        session_id: "s1".to_string(),
        query: "async".to_string(),
        result_count: 1,
        mode: "semantic".to_string(),
    })
    .await;
    assert!(app.memory_cache_dirty);
}

#[tokio::test]
async fn conversation_and_session_searched_are_accepted_noops() {
    let mut app = app_with_session("s1");
    let status_before = app.status.clone();
    app.handle_event(Event::ConversationSearched {
        session_id: "s1".to_string(),
        query: "stats".to_string(),
        result_count: 5,
        mode: "stats".to_string(),
    })
    .await;
    app.handle_event(Event::SessionSearched {
        session_id: "s1".to_string(),
        query: "build".to_string(),
        result_count: 2,
        mode: "keyword".to_string(),
    })
    .await;
    assert_eq!(app.status, status_before);
}

// ===========================================================================
// Model download failure + MCP + provider-setup advance
// ===========================================================================

#[tokio::test]
async fn model_download_finished_error_surfaces_status_and_message() {
    let mut app = app_with_session("s1");
    app.handle_event(Event::ModelDownloadStarted {
        provider_id: "ollama".to_string(),
        model_id: "llama3".to_string(),
        session_id: "s1".to_string(),
    })
    .await;
    app.handle_event(Event::ModelDownloadFinished {
        provider_id: "ollama".to_string(),
        model_id: "llama3".to_string(),
        session_id: "s1".to_string(),
        error: Some("disk full".to_string()),
    })
    .await;
    assert!(app.model_download_state.is_none());
    assert_eq!(app.status, status_text::download_failed("llama3"));
    let text = joined_text(&app);
    assert!(text.contains("Model download failed"), "got: {text}");
}

#[tokio::test]
async fn mcp_status_changed_empty_initialized_runs_the_settle_path() {
    // The empty-id `initialized` sentinel triggers the one-shot reconciliation
    // (`try_register_mcp_tools` + `report_mcp_startup`) rather than a per-server
    // status update.
    let mut app = app_with_session("s1");
    app.handle_event(Event::McpStatusChanged {
        server_id: String::new(),
        status: "initialized".to_string(),
    })
    .await;
    assert!(
        app.mcp_status_map.is_empty(),
        "no per-server entry is recorded"
    );
}

#[tokio::test]
async fn mcp_server_enabled_changed_updates_enabled_map() {
    let mut app = app_with_session("s1");
    app.handle_event(Event::McpServerEnabledChanged {
        server_id: "filesystem".to_string(),
        enabled: false,
    })
    .await;
    assert_eq!(app.mcp_enabled_map.get("filesystem").copied(), Some(false));
}

#[tokio::test]
async fn provider_loading_finished_with_models_advances_no_dialog_when_absent() {
    let mut app = app_with_session("s1");
    app.provider_setup = None;
    app.handle_event(Event::ProviderLoadingStarted {
        provider_id: "ollama".to_string(),
        provider_name: "Ollama".to_string(),
    })
    .await;
    assert!(app.model_loading_state.is_some());

    app.handle_event(Event::ProviderLoadingFinished {
        provider_id: "ollama".to_string(),
        provider_name: "Ollama".to_string(),
        models: Vec::new(),
        error: Some("connection refused".to_string()),
    })
    .await;
    assert!(app.model_loading_state.is_none());
    assert_eq!(app.status, status_text::discovery_failed("Ollama"));
}

// ===========================================================================
// GitHub / GitLab device-flow outcomes
// ===========================================================================

/// The login `/github login` records when it starts in session `origin`.
fn github_login(origin: &str) -> codemason_app_core::app::GithubLogin {
    codemason_app_core::app::GithubLogin {
        origin_session: Some(origin.to_string()),
        user_code: "ABCD-1234".to_string(),
        verification_uri: "https://example.invalid/device".to_string(),
        expires_at: std::time::Instant::now() + std::time::Duration::from_mins(15),
    }
}

#[tokio::test]
async fn github_device_flow_success_sets_status() {
    let mut app = app_with_session("s1");
    app.github_login = Some(github_login("s1"));
    app.handle_event(Event::GithubDeviceFlowComplete {
        success: true,
        error: None,
    })
    .await;
    assert_eq!(app.status, status_text::GITHUB_AUTHENTICATED);
    assert!(joined_text(&app).contains("GitHub authentication successful"));
}

#[tokio::test]
async fn github_device_flow_failure_reports_error() {
    let mut app = app_with_session("s1");
    app.github_login = Some(github_login("s1"));
    app.handle_event(Event::GithubDeviceFlowComplete {
        success: false,
        error: Some("bad code".to_string()),
    })
    .await;
    assert_eq!(app.status, status_text::GITHUB_LOGIN_FAILED);
    assert!(joined_text(&app).contains("bad code"));
}

#[tokio::test]
async fn gitlab_setup_success_and_failure_paths() {
    let mut app = app_with_session("s1");
    app.handle_event(Event::GitLabSetupComplete {
        success: true,
        error: None,
    })
    .await;
    assert!(app.provider_setup.is_none());
    assert!(
        app.log_entries.iter().any(|e| e.message.contains("GitLab")),
        "success is logged"
    );

    // A failure reverts the setup dialog to the form-bearing state.
    app.handle_event(Event::GitLabSetupComplete {
        success: false,
        error: Some("token rejected".to_string()),
    })
    .await;
    assert!(
        app.provider_setup.is_some(),
        "failure reverts the setup form"
    );
}

// ===========================================================================
// Session aborted + memory-candidate extracted (catch-all arms)
// ===========================================================================

#[tokio::test]
async fn session_aborted_and_memory_candidate_are_accepted_noops() {
    let mut app = app_with_session("s1");
    let status_before = app.status.clone();
    app.handle_event(Event::SessionAborted {
        session_id: "s1".to_string(),
        reason: "user_requested".to_string(),
    })
    .await;
    app.handle_event(Event::MemoryCandidateExtracted {
        session_id: "s1".to_string(),
        content: "a fact".to_string(),
        category: "fact".to_string(),
        tags: vec!["t".to_string()],
        confidence: 0.9,
        source: "auto".to_string(),
        reason: "pattern".to_string(),
    })
    .await;
    app.handle_event(Event::SessionUpdated {
        session_id: "s1".to_string(),
    })
    .await;
    assert_eq!(app.status, status_before);
}

// ===========================================================================
// ToolCallBatch - atomic fallback rebuilds tool-call parts
// ===========================================================================

#[tokio::test]
async fn tool_call_batch_creates_and_finalises_tool_parts() {
    let mut app = app_with_session("s1");
    app.handle_event(Event::ToolCallBatch {
        session_id: "s1".to_string(),
        step: 1,
        calls: vec![codemason_types::event::ToolCallBatchEntry {
            call_id: "c1".to_string(),
            tool: "read".to_string(),
            args: "{\"file_path\":\"a.rs\"}".to_string(),
            error: None,
            duration_ms: 12,
            content: "file body".to_string(),
            content_line_count: 1,
            metadata: None,
            success: true,
        }],
    })
    .await;
    assert!(
        app.log_entries
            .iter()
            .any(|e| e.message.contains("tool call: read")),
        "the dropped-start fallback logs the tool call"
    );
    // The batch created the tool-call part and applied its args/status. The
    // batch arm updates the part in place via `update_tool_call_status` and
    // `update_tool_call_input`; it does not emit the per-result log line (that
    // is the per-call `ToolResult` arm's job).
    let mut saw_completed = false;
    let mut saw_input = false;
    for part in app.session.messages.iter().flat_map(|m| m.parts.iter()) {
        if let MessagePart::ToolCall { call_id, state, .. } = part
            && call_id == "c1"
        {
            saw_completed |= state.status == codemason_agent::message::ToolCallStatus::Completed;
            saw_input |= !state.input.is_null();
        }
    }
    assert!(saw_input, "the batch args are applied to the part");
    assert!(saw_completed, "the batch marks the part completed");
}

// ===========================================================================
// ToolCallEnd error branch
// ===========================================================================

#[tokio::test]
async fn tool_call_end_with_error_logs_failure() {
    let mut app = app_with_session("s1");
    app.handle_event(Event::ToolCallStart {
        session_id: "s1".to_string(),
        call_id: "err-call".to_string(),
        tool: "Bash".to_string(),
    })
    .await;
    app.handle_event(Event::ToolCallEnd {
        session_id: "s1".to_string(),
        call_id: "err-call".to_string(),
        tool: "Bash".to_string(),
        error: Some("exit code 1".to_string()),
        duration_ms: 5,
    })
    .await;
    assert!(
        app.log_entries
            .iter()
            .any(|e| e.message.contains("failed: exit code 1")),
        "the failure is logged"
    );
}

// ===========================================================================
// LoopChangeSummary with an empty file list still arms rollback
// ===========================================================================

#[tokio::test]
async fn plan_approval_state_is_publicly_constructible() {
    let state = PlanApprovalState {
        plan_text: "p".to_string(),
        anchor: Some("m1".to_string()),
    };
    assert_eq!(state.anchor.as_deref(), Some("m1"));
}

// ===========================================================================
// Agent notice research-progress routing with a per-URL event (log suppressed)
// ===========================================================================

#[tokio::test]
async fn agent_notice_per_url_web_event_is_not_logged_but_updates_status() {
    let mut app = app_with_session("s1");
    // Sentinel-prefixed progress event.
    let cluster = codemason_app_core::research_progress::encode_cluster_progress_event(
        "run-x",
        "topic",
        codemason_research::session::SessionPhase::Setup,
        "started",
        "reading sources...",
    );
    app.handle_event(Event::AgentNotice {
        session_id: "s1".to_string(),
        message: cluster,
    })
    .await;
    assert!(
        app.research_progress.iter().any(|p| p.name == "run-x"),
        "the progress tracker is created on first event"
    );
}

// ===========================================================================
// TeamCleanup path: swarm state cleared through the team store
// ===========================================================================

#[tokio::test]
async fn teammate_spawned_adds_member_and_reveals_teams_panel() {
    // The handler adds the member in-memory before any disk reconciliation,
    // so this needs no process-cwd change.
    let mut app = app_with_session("s1");
    app.handle_event(Event::TeammateSpawned {
        session_id: "s1".to_string(),
        team_name: "alpha".to_string(),
        teammate_name: "writer".to_string(),
        agent_id: "tm-001".to_string(),
    })
    .await;

    assert!(
        app.show_teams,
        "spawning a teammate reveals the teams panel"
    );
    assert!(
        app.session
            .team_members
            .iter()
            .any(|m| m.agent_id == "tm-001")
    );
    assert!(
        app.session
            .team_message_counts
            .contains_key(&("alpha".to_string(), "tm-001".to_string()))
    );
}

#[tokio::test]
async fn loop_change_summary_rejects_rollback_when_no_files() {
    // Empty file list still arms the rollback offer; the offer itself is the
    // important state. Confirm the status line points at the decision.
    let mut app = app_with_session("s1");
    app.handle_event(Event::LoopChangeSummary {
        session_id: "s1".to_string(),
        status: "completed".to_string(),
        iterations: 1,
        files_modified: 0,
        files_created: 0,
        files_deleted: 0,
        diffstat: "+0 -0".to_string(),
        files: Vec::new(),
        note: None,
        changed_while_paused: Vec::new(),
    })
    .await;
    assert!(app.session.pending_rollback.is_some());
    assert_eq!(app.status, status_text::LOOP_ROLLBACK_OFFER);
}

#[tokio::test]
async fn message_end_cancelled_retains_input_queue() {
    let mut app = app_with_session("s1");
    app.session
        .input_queue
        .push_back(codemason_app_core::app::QueuedInput {
            text: "queued".to_string(),
            image_paths: Vec::new(),
            origin: Default::default(),
        });
    app.session.is_processing = true;

    app.handle_event(Event::MessageEnd {
        session_id: "s1".to_string(),
        message_id: "m".to_string(),
        reason: FinishReason::Cancelled,
    })
    .await;
    // A cancelled turn retains the queue (FR-018).
    assert_eq!(app.input_queue_len(), 1);
}

// ===========================================================================
// Small helper: role assertion keeps MessagePart imported
// ===========================================================================

#[tokio::test]
async fn text_delta_appends_to_assistant_message() {
    let mut app = app_with_session("s1");
    app.handle_event(Event::MessageStart {
        session_id: "s1".to_string(),
        message_id: "m1".to_string(),
    })
    .await;
    app.handle_event(Event::TextDelta {
        session_id: "s1".to_string(),
        text: "streamed".to_string(),
    })
    .await;
    assert!(
        app.session
            .messages
            .iter()
            .any(|m| m.role == Role::Assistant && m.text_content().contains("streamed"))
    );
}

/// One provider's model-list result must not clear another provider's
/// loading spinner (UI-04).
#[tokio::test]
async fn provider_loading_finished_for_another_provider_keeps_the_spinner() {
    let mut app = app_with_session("s1");
    app.handle_event(Event::ProviderLoadingStarted {
        provider_id: "ollama".to_string(),
        provider_name: "Ollama".to_string(),
    })
    .await;

    app.handle_event(Event::ProviderLoadingFinished {
        provider_id: "openrouter".to_string(),
        provider_name: "OpenRouter".to_string(),
        models: vec![],
        error: None,
    })
    .await;
    assert_eq!(
        app.model_loading_state
            .as_ref()
            .map(|s| s.provider_id.as_str()),
        Some("ollama"),
        "a different provider's result leaves the spinner up"
    );

    app.handle_event(Event::ProviderLoadingFinished {
        provider_id: "ollama".to_string(),
        provider_name: "Ollama".to_string(),
        models: vec![],
        error: None,
    })
    .await;
    assert!(
        app.model_loading_state.is_none(),
        "its own result clears it"
    );
}

// ===========================================================================
// Report blocks: finished query results own their message
// ===========================================================================

/// The texts of the session's messages, in order.
fn message_texts(app: &App) -> Vec<String> {
    app.session
        .messages
        .iter()
        .map(|m| m.text_content())
        .collect()
}

#[tokio::test]
async fn report_block_opens_and_closes_its_own_message() {
    // A query's result is complete when it is published, so it must not be
    // appended to the text that happened to be streaming while it was built,
    // and the text that follows it must not be appended to it either.
    let mut app = app_with_session("s1");
    app.handle_event(Event::TextDelta {
        session_id: "s1".to_string(),
        text: "streamed text".to_string(),
    })
    .await;
    app.handle_event(Event::ReportBlock {
        session_id: "s1".to_string(),
        text: "From: /research list\n\nNAME  TITLE".to_string(),
    })
    .await;
    assert!(
        app.session.force_new_message,
        "the report leaves a break behind it"
    );
    app.handle_event(Event::TextDelta {
        session_id: "s1".to_string(),
        text: "more streaming".to_string(),
    })
    .await;

    let texts = message_texts(&app);
    assert_eq!(
        texts,
        vec![
            "streamed text".to_string(),
            "From: /research list\n\nNAME  TITLE".to_string(),
            "more streaming".to_string(),
        ],
        "the report owns its message"
    );
}

#[tokio::test]
async fn two_report_blocks_do_not_run_on() {
    // Both were requested before either arrived, so neither may append to the
    // other: each activation's table is a message of its own.
    let mut app = app_with_session("s1");
    for verb in ["list", "show"] {
        app.handle_event(Event::ReportBlock {
            session_id: "s1".to_string(),
            text: format!("From: /research {verb}\n\nbody"),
        })
        .await;
    }

    let texts = message_texts(&app);
    assert_eq!(
        texts,
        vec![
            "From: /research list\n\nbody".to_string(),
            "From: /research show\n\nbody".to_string(),
        ]
    );
}

#[tokio::test]
async fn a_report_for_another_session_is_not_drawn() {
    // The report carries the session it belongs to, so a background session's
    // table never lands in the focused session's transcript.
    let mut app = app_with_session("s1");
    app.handle_event(Event::ReportBlock {
        session_id: "s2".to_string(),
        text: "From: /research list\n\nbody".to_string(),
    })
    .await;
    assert_eq!(message_texts(&app), Vec::<String>::new());
}

#[tokio::test]
async fn a_busy_refusal_keeps_the_break_a_running_turn_needs() {
    // The refusal card is added while the turn is still running. Unless the
    // break is kept after it, the turn's next delta is appended into the card.
    let mut app = app_with_session("s1");
    app.session.is_processing = true;
    let mut create = codemason_app_core::app::research_menu::ResearchCreate::default();
    create.name = "rust-async".to_string();
    create.topic = "Rust async patterns".to_string();

    app.research_create_from_menu(&create);

    // The refusal is a research card of its own, ended as failed.
    let refusal = message_texts(&app).pop().expect("a refusal message");
    assert!(
        refusal.starts_with("[research] Research Progress - `rust-async`"),
        "{refusal}"
    );
    assert!(refusal.contains("still executing"), "{refusal}");
    assert!(
        app.research_progress
            .iter()
            .any(|p| p.name == "rust-async" && !p.is_running()),
        "the refusal card is ended"
    );
    assert!(
        app.session.force_new_message,
        "the refusal must not be continued by the running turn"
    );

    let before = app.session.messages.len();
    app.handle_event(Event::TextDelta {
        session_id: "s1".to_string(),
        text: "the turn carries on".to_string(),
    })
    .await;
    assert_eq!(
        app.session.messages.len(),
        before + 1,
        "the turn's text opens its own message"
    );
}

/// A history-reset event empties the open view of the session it names, and only
/// that session's.
///
/// A scheduled run restarts its session on the scheduler's thread, off the UI, so
/// the app cannot be handed the reset directly: the reset travels as an event and
/// is published before the new turn's events, so the turn draws into the emptied
/// transcript rather than onto the one that was deleted underneath it.
#[tokio::test]
async fn session_history_reset_empties_the_named_open_view() {
    let mut app = app_with_session("s1");
    app.handle_event(Event::TextDelta {
        session_id: "s1".to_string(),
        text: "the run before this one".to_string(),
    })
    .await;
    assert!(
        !app.session.messages.is_empty(),
        "the view holds the history that is about to be cleared"
    );
    app.session.unread = true;

    // A reset of another session leaves this view alone.
    app.handle_event(Event::SessionHistoryReset {
        session_id: "elsewhere".to_string(),
    })
    .await;
    assert!(
        !app.session.messages.is_empty(),
        "another session's reset must not empty this transcript"
    );

    app.handle_event(Event::SessionHistoryReset {
        session_id: "s1".to_string(),
    })
    .await;
    assert!(
        app.session.messages.is_empty(),
        "the view drops the history the reset deleted"
    );
    assert!(!app.session.unread, "the reset clears the attention mark");
    assert!(
        !app.session.force_new_message,
        "the next turn starts a message of its own"
    );

    // And the turn that follows draws into the empty transcript.
    app.handle_event(Event::TextDelta {
        session_id: "s1".to_string(),
        text: "this run".to_string(),
    })
    .await;
    assert_eq!(
        joined_text(&app),
        "this run",
        "the new turn's text is the whole transcript"
    );
}
