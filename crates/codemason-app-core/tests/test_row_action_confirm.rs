//! Tests for the row-action confirmation dialog (spec `agentui` T-009).
//!
//! Covers the modal itself - `open_row_action` arming it with `No` selected
//! (FR-069), the keyboard answer path (`Enter` selects the highlighted
//! option, `Esc` dismisses, every other key is swallowed so nothing reaches
//! the input buffer) and the verb each action's confirming button carries.
//! The Sessions pane's agent-row actions that open it are covered in
//! `test_agent_row_actions.rs`.

#[path = "support/mod.rs"]
mod support;

use crate::term_events::CrosstermAppExt;
use crate::term_events::{KeyCode, KeyEvent, KeyModifiers};

use codemason_agent::task::{ReportStatus, TaskEntry, TaskStatus};
use codemason_app_core::agent_rows::{AgentTarget, AgentVerb};
use codemason_app_core::app::App;
use codemason_app_core::app::RowAction;
use support::make_app;

/// The lead session id every case uses.
const LEAD_SESSION: &str = "lead-session-0001";

fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

/// A live sub-agent task.
fn task(id: &str, agent: &str, status: TaskStatus) -> TaskEntry {
    TaskEntry {
        id: id.to_string(),
        parent_session_id: LEAD_SESSION.to_string(),
        child_session_id: format!("{id}-session"),
        agent_name: agent.to_string(),
        task_prompt: "prompt".to_string(),
        model: None,
        background: true,
        detached: false,
        status,
        result: None,
        error: None,
        created_at: chrono::Utc::now(),
        completed_at: None,
        reported: false,
        waiter_count: 0,
        output_file: None,
        report_status: ReportStatus::default(),
        time_bound_secs: None,
    }
}

/// An app with one running sub-agent.
fn app_with_task() -> App {
    let mut app = make_app();
    app.session.session_id = Some(LEAD_SESSION.to_string());
    app.session.agent_name = "general".to_string();
    app.active_tasks
        .push(task("a1b2c3d4", "explore", TaskStatus::Running));
    app
}

/// The Sessions pane's Pause / Run / Delete of sub-agent `a1b2c3d4`.
fn agent_action(verb: AgentVerb) -> RowAction {
    RowAction::Agent {
        verb,
        target: AgentTarget::SubAgent {
            task_id: "a1b2c3d4".to_string(),
            session_id: "a1b2c3d4-session".to_string(),
        },
        name: "explore".to_string(),
        members: 0,
    }
}

// ---------------------------------------------------------------------------
// Arming and defaults
// ---------------------------------------------------------------------------

/// `open_row_action` arms the dialog with `No` selected and demands a redraw
/// (FR-069, NFR-005); the dialog alone dispatches nothing.
#[tokio::test]
async fn open_row_action_arms_the_dialog_with_no_selected() {
    let mut app = make_app();

    app.open_row_action(agent_action(AgentVerb::Delete));

    assert!(
        app.row_action_confirm_open(),
        "the dialog must be armed by open_row_action"
    );
    assert!(
        !app.row_action_confirm_is_yes(),
        "No must be the default selection (FR-069)"
    );
}

// ---------------------------------------------------------------------------
// Keyboard answering (FR-069, NFR-005)
// ---------------------------------------------------------------------------

/// `Enter` on the default `No` dismisses the dialog and dispatches nothing.
#[tokio::test]
async fn enter_on_the_default_no_dismisses_without_dispatching() {
    let mut app = app_with_task();
    app.open_row_action(agent_action(AgentVerb::Delete));

    app.handle_key_event(key(KeyCode::Enter, KeyModifiers::NONE))
        .await;

    assert!(
        !app.row_action_confirm_open(),
        "Enter on the default No closes the dialog"
    );
    assert!(
        app.active_tasks
            .iter()
            .any(|t| t.id == "a1b2c3d4" && t.status == TaskStatus::Running),
        "No must leave the task untouched (FR-069)"
    );
}

/// Toggle then `Enter` accepts: the dialog closes and the pending action is
/// dispatched.
#[tokio::test]
async fn enter_after_toggling_accepts_the_pending_action() {
    let mut app = app_with_task();
    app.open_row_action(agent_action(AgentVerb::Delete));

    // Left toggles No -> Yes (the queue-clear dialog's horizontal-move rule).
    app.handle_key_event(key(KeyCode::Left, KeyModifiers::NONE))
        .await;
    assert!(
        app.row_action_confirm_is_yes(),
        "Left moves the selection to Yes"
    );
    assert!(
        app.row_action_confirm_open(),
        "toggling keeps the dialog open"
    );

    app.handle_key_event(key(KeyCode::Enter, KeyModifiers::NONE))
        .await;
    assert!(!app.row_action_confirm_open(), "Yes closes the dialog");
}

/// `Esc` dismisses the dialog and dispatches nothing.
#[tokio::test]
async fn esc_dismisses_the_dialog() {
    let mut app = app_with_task();
    app.open_row_action(agent_action(AgentVerb::Pause));

    app.handle_key_event(key(KeyCode::Esc, KeyModifiers::NONE))
        .await;

    assert!(!app.row_action_confirm_open(), "Esc closes the dialog");
}

/// While the dialog is open every other key is swallowed: nothing reaches the
/// input buffer and the dialog stays armed.
#[tokio::test]
async fn other_keys_are_swallowed_while_the_dialog_is_open() {
    let mut app = app_with_task();
    app.session.input = "hello".to_string();
    app.session.input_cursor = 5;
    app.open_row_action(agent_action(AgentVerb::Delete));

    app.handle_key_event(key(KeyCode::Char('q'), KeyModifiers::NONE))
        .await;
    app.handle_key_event(key(KeyCode::Char(' '), KeyModifiers::NONE))
        .await;
    app.handle_key_event(key(KeyCode::Char('k'), KeyModifiers::SHIFT))
        .await;

    assert!(
        app.row_action_confirm_open(),
        "an unrelated key must not dismiss the dialog"
    );
    assert_eq!(
        app.session.input, "hello",
        "modal keys must not leak into the input buffer (FR-055 style gate)"
    );
}

/// The confirming button names the action's own verb, and the outcome hint
/// names that same verb, so the dialog's destructive click is never a generic
/// `Yes`.
#[test]
fn every_row_action_confirms_with_its_own_verb() {
    let shell = |running| RowAction::Agent {
        verb: AgentVerb::Delete,
        target: AgentTarget::Shell {
            task_id: "bg-1".to_string(),
            running,
        },
        name: "shell: sleep 30".to_string(),
        members: 0,
    };
    let actions = [
        (agent_action(AgentVerb::Pause), "Pause"),
        (agent_action(AgentVerb::Run), "Run"),
        (agent_action(AgentVerb::Delete), "Delete"),
        (shell(true), "Kill"),
        (shell(false), "Remove"),
        (
            RowAction::DeleteSession {
                session_id: "session-1".to_string(),
                title: "a session".to_string(),
                children: 0,
                worktree: None,
            },
            "Delete",
        ),
        (
            RowAction::ResetSession {
                session_id: "session-1".to_string(),
                title: "a session".to_string(),
                messages: 12,
            },
            "Reset",
        ),
    ];
    for (action, verb) in actions {
        assert_eq!(action.confirm_label(), verb, "{action:?}");
        let hint = codemason_app_core::app::row_action_outcome_hint(&action);
        assert!(
            hint.contains(verb),
            "{action:?}: the outcome hint {hint:?} does not name {verb:?}"
        );
        assert!(
            !hint.contains("Yes"),
            "{action:?}: the outcome hint {hint:?} still says Yes"
        );
    }
}
