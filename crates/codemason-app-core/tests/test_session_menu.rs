//! Session context menu (spec SESSIONMENU, milestone M1).
//!
//! Renders the full layout into a `TestBackend`, opens the menu on a sidebar
//! row with keys or the mouse, and checks the painted menu and the actions it
//! dispatches.

use crate::term_events::CrosstermAppExt;
use crate::term_events::{KeyCode, KeyEvent, KeyModifiers};
use codemason_agent::event::{Event, FinishReason};
use codemason_agent::task::{ReportStatus, TaskEntry, TaskStatus};
use codemason_app_core::app::App;
use codemason_app_core::app::SpecImplState;
use codemason_app_core::status_text;
use codemason_storage::SessionKind;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[path = "support/mod.rs"]
mod support;

/// An app with the sidebar on and two sessions: `(app, a, b)`, `b` focused.
async fn app_with_sidebar() -> (App, String, String) {
    let mut app = support::make_app();
    app.sidebar.visible = true;
    app.execute_slash_command("/session list").await;
    let a = app.session.session_id.clone().expect("session A");
    std::thread::sleep(std::time::Duration::from_millis(5));
    app.execute_slash_command("/session new").await;
    let b = app.session.session_id.clone().expect("session B");
    (app, a, b)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// A running task of `agent` in `child`, spawned by `parent`.
fn running_task(id: &str, parent: &str, child: &str) -> TaskEntry {
    TaskEntry {
        id: id.to_string(),
        parent_session_id: parent.to_string(),
        child_session_id: child.to_string(),
        agent_name: "general".to_string(),
        task_prompt: "x".to_string(),
        model: None,
        background: true,
        detached: false,
        status: TaskStatus::Running,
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

/// The last eight characters of `id`, as `short_session_id` shows a session
/// (the tail, so an id keeps its distinguishing characters).
fn short(id: &str) -> String {
    let skip = id.chars().count().saturating_sub(8);
    id.chars().skip(skip).collect()
}

/// The label a delete refusal names session `id` by when it has no title.
fn untitled(id: &str) -> String {
    format!("untitled {}", short(id))
}

/// Write the two-task spec `sample` under `root`, and return the specs root and
/// the runner a `/spec impl` run drives.
async fn sample_spec(
    root: &std::path::Path,
) -> (std::path::PathBuf, codemason_specs::SpecImplRunner) {
    let specs_root = root.join("specs");
    let dir = specs_root.join("sample");
    std::fs::create_dir_all(&dir).expect("create spec dir");
    std::fs::write(
        dir.join("SPEC.md"),
        "---\nstatus: in_progress\n---\n# Sample Spec\n\n## Requirements\n\n\
         FR-001: The system shall always expose the sample behaviour.\n",
    )
    .expect("write SPEC.md");
    std::fs::write(
        dir.join("PLAN.md"),
        "# Plan\n\n## Tasks\n\n\
         | ID | Title | Requirement | Effort | Priority | Dependencies |\n\
         |---|---|---|---|---|---|\n\
         | T-001 | Build the thing | FR-001 | S | Critical | - |\n\
         | T-002 | Test the thing | FR-001 | S | High | T-001 |\n",
    )
    .expect("write PLAN.md");
    let runner = codemason_specs::SpecImplRunner::new(
        "sample",
        specs_root.clone(),
        codemason_specs::ImplOptions::default(),
    )
    .await
    .expect("build runner");
    (specs_root, runner)
}

#[tokio::test]
async fn test_session_menu_fork_refuses_a_running_session() {
    let (mut app, _a, b) = app_with_sidebar().await;
    app.session.is_processing = true;

    app.execute_slash_command("/session fork").await;

    assert_eq!(app.session.session_id.as_deref(), Some(b.as_str()));
    assert_eq!(
        app.status,
        status_text::session_refused(status_text::OTHER_SESSION_BUSY)
    );
    app.session.is_processing = false;
}

#[tokio::test]
async fn test_session_menu_fork_refuses_a_session_with_a_compacting_turn() {
    let (mut app, _a, b) = app_with_sidebar().await;
    app.session.compact_in_progress = true;

    app.execute_slash_command("/session fork").await;

    assert_eq!(app.session.session_id.as_deref(), Some(b.as_str()));
    assert_eq!(
        app.status,
        status_text::session_refused(status_text::OTHER_SESSION_BUSY)
    );
    app.session.compact_in_progress = false;
}

#[tokio::test]
async fn test_session_menu_delete_focused_session_focuses_another() {
    let (mut app, a, b) = app_with_sidebar().await;

    app.execute_slash_command(&format!("/session delete {b}"))
        .await;
    assert!(app.row_action_confirm_open());
    app.handle_key_event(key(KeyCode::Right)).await;
    app.handle_key_event(key(KeyCode::Enter)).await;

    assert!(app.storage.get_session(&b).expect("get").is_none());
    assert_eq!(app.session.session_id.as_deref(), Some(a.as_str()));
}

#[tokio::test]
async fn test_session_menu_delete_refuses_a_running_session() {
    let (mut app, _a, b) = app_with_sidebar().await;
    app.session.is_processing = true;

    app.execute_slash_command(&format!("/session delete {b}"))
        .await;

    assert!(
        !app.row_action_confirm_open(),
        "no dialog for a running session"
    );
    assert_eq!(
        app.status,
        status_text::session_refused(format!(
            "cannot delete {}: {}",
            untitled(&b),
            status_text::DELETE_TURN_BUSY
        ))
    );
    app.session.is_processing = false;
}

/// The refusal is a dialog, not only a status line: the confirmation closes,
/// the row stays and nothing else on the screen moves, so a reason the reader
/// has to go looking for is a delete that "did nothing". It says what is still
/// working and what to do about it.
#[tokio::test]
async fn test_session_menu_delete_refusal_says_why_and_how_in_a_dialog() {
    let (mut app, _a, b) = app_with_sidebar().await;
    app.session.is_processing = true;

    app.execute_slash_command(&format!("/session delete {b}"))
        .await;

    assert!(app.notice_open, "the refusal is shown: {}", app.status);
    assert_eq!(app.notice_title.trim(), "Cannot delete session");
    assert_eq!(
        app.notice_message,
        format!(
            "cannot delete {}: {}",
            untitled(&b),
            status_text::DELETE_TURN_BUSY
        ),
        "the dialog names the session and what is still working"
    );
    assert_eq!(
        app.notice_detail.as_deref(),
        Some(status_text::DELETE_TURN_BUSY_HELP),
        "the dialog says how to get past the refusal"
    );
    app.session.is_processing = false;
}

/// Answering `Yes` can still be refused: the session may have started working
/// between the question and the answer. That refusal is explained in the same
/// dialog, which is what the person who confirmed and saw nothing happen needs.
#[tokio::test]
async fn test_session_menu_delete_answered_yes_is_refused_in_a_dialog_when_it_started_working() {
    let (mut app, _a, b) = app_with_sidebar().await;

    app.execute_slash_command(&format!("/session delete {b}"))
        .await;
    assert!(app.row_action_confirm_open(), "{}", app.status);

    app.session.is_processing = true;

    app.handle_key_event(key(KeyCode::Right)).await;
    app.handle_key_event(key(KeyCode::Enter)).await;

    assert!(!app.row_action_confirm_open(), "the question is answered");
    assert!(app.notice_open, "the refusal is shown: {}", app.status);
    assert_eq!(
        app.notice_message,
        format!(
            "cannot delete {}: {}",
            untitled(&b),
            status_text::DELETE_TURN_BUSY
        )
    );
    assert!(
        app.storage.get_session(&b).expect("get").is_some(),
        "the session is left as it was"
    );
    app.session.is_processing = false;
}

/// The reason names the run and the state it is in. "A sub-agent or teammate
/// of that session is still running" is not true of a run that was parked as
/// suspended long ago, and a refusal nobody can act on reads as nothing having
/// happened.
#[tokio::test]
async fn test_session_menu_delete_refusal_names_a_paused_run_and_how_to_end_it() {
    let (mut app, _a, b) = app_with_sidebar().await;
    let child = format!("{b}-child");
    app.storage
        .create_session_with(&child, "/nonexistent/menu", Some(&b), SessionKind::Subagent)
        .expect("child");
    let mut paused = running_task("t-paused", &b, &child);
    paused.status = codemason_agent::task::TaskStatus::Suspended;
    app.active_tasks.push(paused);

    app.execute_slash_command(&format!("/session delete {b}"))
        .await;

    assert!(!app.row_action_confirm_open(), "no dialog");
    assert!(app.notice_open, "the refusal is shown: {}", app.status);
    assert_eq!(
        app.notice_message,
        format!(
            "cannot delete {}: {}",
            untitled(&b),
            status_text::delete_run_busy("t-paused", "suspended")
        ),
        "the reason names the session, the run and its state"
    );
    assert_eq!(
        app.notice_detail.as_deref(),
        Some(status_text::DELETE_RUN_BUSY_HELP),
        "the dialog says how to end the run"
    );
    assert!(
        app.storage.get_session(&b).expect("get").is_some(),
        "the session stays"
    );
}

/// A sub-session's own turn blocks the delete with no run behind it, and a turn
/// is not a task: `/cancel` and a run's row end tasks, so pointing at them would
/// send the reader somewhere that cannot stop what is holding the delete. The
/// help has to say to open that sub-session and press Esc.
#[tokio::test]
async fn test_session_menu_delete_refusal_names_the_child_turn_and_how_to_stop_it() {
    let (mut app, _a, b) = app_with_sidebar().await;
    let child = format!("{b}-child");
    app.storage
        .create_session_with(&child, "/nonexistent/menu", Some(&b), SessionKind::Subagent)
        .expect("child");
    app.switch_to_session(&child).expect("focus child");
    app.session.is_processing = true;

    app.execute_slash_command(&format!("/session delete {b}"))
        .await;

    assert!(!app.row_action_confirm_open(), "no dialog");
    assert!(app.notice_open, "the refusal is shown: {}", app.status);
    assert_eq!(
        app.notice_message,
        format!(
            "cannot delete {}: {}",
            untitled(&b),
            status_text::delete_child_busy(&short(&child))
        ),
        "the reason names the sub-session whose turn it is"
    );
    assert_eq!(
        app.notice_detail.as_deref(),
        Some(status_text::DELETE_CHILD_TURN_HELP),
        "a turn is stopped by opening the sub-session, not by cancelling a task"
    );
    app.session.is_processing = false;
}

/// The ordinary auto-compaction path sets the compaction flag *and* parks the
/// message behind it. Reporting only the compaction hides the turn that
/// `poll_compaction_result` dispatches the moment the compaction ends, so the
/// queued send is what the reason has to name - and its advice already says
/// that turn has to be stopped too.
#[tokio::test]
async fn test_session_menu_delete_refusal_prefers_the_queued_send_over_the_compaction() {
    let (mut app, _a, b) = app_with_sidebar().await;
    app.session.auto_compact_in_progress = true;
    app.session.pending_send_after_compact = Some(("next".to_string(), Vec::new()));

    app.execute_slash_command(&format!("/session delete {b}"))
        .await;

    assert!(!app.row_action_confirm_open(), "no dialog");
    assert!(app.notice_open, "the refusal is shown: {}", app.status);
    assert_eq!(
        app.notice_message,
        format!(
            "cannot delete {}: {}",
            untitled(&b),
            status_text::DELETE_SEND_QUEUED
        ),
        "the message waiting behind the compaction is what the reason names"
    );
    assert_eq!(
        app.notice_detail.as_deref(),
        Some(status_text::DELETE_SEND_QUEUED_HELP),
        "the advice names the turn the queued message starts"
    );
    app.session.auto_compact_in_progress = false;
    app.session.pending_send_after_compact = None;
}

/// The `Compacting` arm: the session is writing its summarised history back
/// when it finishes, so the delete waits for it.
#[tokio::test]
async fn test_session_menu_delete_refusal_names_the_compaction() {
    let (mut app, _a, b) = app_with_sidebar().await;
    app.session.compact_in_progress = true;

    app.execute_slash_command(&format!("/session delete {b}"))
        .await;

    assert!(!app.row_action_confirm_open(), "no dialog");
    assert!(app.notice_open, "the refusal is shown: {}", app.status);
    assert_eq!(
        app.notice_message,
        format!(
            "cannot delete {}: {}",
            untitled(&b),
            status_text::DELETE_COMPACTING
        ),
        "the reason names the compaction"
    );
    assert_eq!(
        app.notice_detail.as_deref(),
        Some(status_text::DELETE_COMPACTING_HELP),
        "the advice says the history would come back"
    );
    app.session.compact_in_progress = false;
}

/// The `Run` arm: the run executes *in* the session being deleted - it is not
/// parked in a sub-session of it - and its parent is inside the tree, so it is
/// not one of the runs the delete stops by itself. This is the shape a run the
/// session started for itself has, and the one the headline case (a run left
/// `suspended` long ago) takes when it is found here rather than under a child.
#[tokio::test]
async fn test_session_menu_delete_refusal_names_a_run_in_the_session_itself() {
    let (mut app, _a, b) = app_with_sidebar().await;
    let mut parked = running_task("t-parked", &b, &b);
    parked.status = codemason_agent::task::TaskStatus::Suspended;
    app.active_tasks.push(parked);

    app.execute_slash_command(&format!("/session delete {b}"))
        .await;

    assert!(!app.row_action_confirm_open(), "no dialog");
    assert!(app.notice_open, "the refusal is shown: {}", app.status);
    assert_eq!(
        app.notice_message,
        format!(
            "cannot delete {}: {}",
            untitled(&b),
            status_text::delete_run_busy("t-parked", "suspended")
        ),
        "the reason names the run and that it is suspended, not running"
    );
    assert_eq!(
        app.notice_detail.as_deref(),
        Some(status_text::DELETE_RUN_BUSY_HELP),
        "the advice says a paused run has to be ended, not waited for"
    );
    app.active_tasks.clear();
}

/// The `Dispatching` arm: a turn was sent and `MessageStart` has not arrived, so
/// `cancel_flag` is set while `is_processing` is not. The session looks idle and
/// is not, which is exactly the case a vague refusal leaves the reader stuck on.
#[tokio::test]
async fn test_session_menu_delete_refusal_names_a_turn_that_has_not_started() {
    let (mut app, _a, b) = app_with_sidebar().await;
    app.session.cancel_flag = Some(Arc::new(AtomicBool::new(false)));
    assert!(
        !app.session.is_processing,
        "the turn is sent but has not started"
    );

    app.execute_slash_command(&format!("/session delete {b}"))
        .await;

    assert!(!app.row_action_confirm_open(), "no dialog");
    assert!(app.notice_open, "the refusal is shown: {}", app.status);
    assert_eq!(
        app.notice_message,
        format!(
            "cannot delete {}: {}",
            untitled(&b),
            status_text::DELETE_DISPATCHING
        ),
        "the reason says the turn has not started, not that it is running"
    );
    assert_eq!(
        app.notice_detail.as_deref(),
        Some(status_text::DELETE_TURN_BUSY_HELP),
        "the advice is the same as for a running turn: press Esc"
    );
    app.session.cancel_flag = None;
}

#[tokio::test]
async fn test_session_menu_section_slash_commands() {
    let (mut app, a, b) = app_with_sidebar().await;

    app.execute_slash_command("/session section new Alpha")
        .await;
    let placed = app.storage.session_sections().expect("placed");
    let alpha = placed[&b].clone();

    app.execute_slash_command("/session section rename Beta")
        .await;
    assert_eq!(app.storage.list_sections().expect("list")[0].name, "Beta");

    app.execute_slash_command("/session section --none").await;
    assert!(app.storage.session_sections().expect("placed").is_empty());

    app.execute_slash_command("/session section beta").await;
    assert_eq!(app.storage.session_sections().expect("placed")[&b], alpha);

    app.execute_slash_command("/session section nope").await;
    assert_eq!(
        app.status,
        status_text::session_refused(status_text::section_unknown("nope"))
    );

    app.execute_slash_command("/session section delete Beta")
        .await;
    assert_eq!(app.storage.list_sections().expect("list"), Vec::new());
    assert!(app.storage.session_sections().expect("placed").is_empty());
    assert!(
        !app.storage
            .session_sections()
            .expect("placed")
            .contains_key(&a),
        "A was never moved"
    );
}

#[tokio::test]
async fn test_session_menu_reset_asks_first_and_removes_the_transcript() {
    let (mut app, _a, b) = app_with_sidebar().await;
    app.storage
        .create_message(&codemason_agent::message::Message::user_text(&b, "hello"))
        .expect("message");
    assert_eq!(app.storage.get_messages(&b).expect("stored").len(), 1);

    app.execute_slash_command(&format!("/session reset {b}"))
        .await;

    // Nothing is removed until the answer: the dialog opens on `No`.
    assert!(app.row_action_confirm_open(), "Reset asks first");
    assert!(!app.row_action_confirm_is_yes(), "the default is No");
    assert_eq!(
        app.storage.get_messages(&b).expect("stored").len(),
        1,
        "answering nothing removes nothing"
    );

    app.handle_key_event(key(KeyCode::Right)).await;
    assert!(app.row_action_confirm_is_yes());
    app.handle_key_event(key(KeyCode::Enter)).await;

    assert!(!app.row_action_confirm_open(), "the dialog closes");
    assert!(
        app.storage.get_messages(&b).expect("stored").is_empty(),
        "the whole transcript is gone"
    );
    assert!(
        app.storage.get_session(&b).expect("get").is_some(),
        "the session itself stays"
    );
    assert_eq!(app.session.session_id.as_deref(), Some(b.as_str()));
    assert_eq!(app.status, status_text::session_reset(1));
}

#[tokio::test]
async fn test_session_menu_reset_clears_the_open_view() {
    let (mut app, _a, b) = app_with_sidebar().await;
    app.session
        .messages
        .push(codemason_agent::message::Message::user_text(&b, "hello"));
    app.session.unread = true;

    app.execute_slash_command(&format!("/session reset {b}"))
        .await;
    app.handle_key_event(key(KeyCode::Right)).await;
    app.handle_key_event(key(KeyCode::Enter)).await;

    assert!(app.session.messages.is_empty(), "the view is emptied");
    assert!(!app.session.unread, "no unread mark after a reset");
}

/// A halted `/spec impl` run keeps its driver so `/resume` can continue it, which
/// is the one case where a reset is allowed to reach a session that still holds
/// a run. The run must go with the transcript: left in place it would draw its
/// progress card into the transcript the reset has just emptied, and the next
/// ordinary turn's end would advance a run nobody is driving.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_session_reset_stops_the_spec_run_whose_card_it_emptied() {
    let temp = crate::test_temp_dir().expect("tempdir");
    let (specs_root, runner) = sample_spec(temp.path()).await;
    let (mut app, _a, b) = app_with_sidebar().await;
    app.session.spec_impl_state = Some(SpecImplState {
        spec_id: "sample".to_string(),
        specs_root,
        task_ids: vec!["T-001".to_string(), "T-002".to_string()],
        current_rank: 2,
        total: 2,
        runner,
    });
    app.session.spec_anchor = Some("m-0".to_string());
    // Stop halted the turn, and a halted turn is not busy - which is why this
    // reset is not refused.
    app.session.agent_halted = true;

    app.execute_slash_command(&format!("/session reset {b}"))
        .await;
    app.handle_key_event(key(KeyCode::Right)).await;
    app.handle_key_event(key(KeyCode::Enter)).await;

    assert!(app.session.messages.is_empty(), "the view is emptied");
    assert!(
        app.session.spec_impl_state.is_none(),
        "the run goes with the transcript that drew its card"
    );
    assert!(app.session.spec_anchor.is_none(), "and so does its anchor");

    // A later ordinary turn must not advance the run nobody drives.
    app.handle_event(Event::MessageEnd {
        session_id: b.clone(),
        message_id: "m-after-reset".to_string(),
        reason: FinishReason::Stop,
    })
    .await;
    assert_eq!(
        app.status,
        status_text::READY,
        "an abandoned run is not advanced by a later turn: {}",
        app.status
    );
}

/// Reset is refused while any work that writes history is in flight, not only
/// while a turn is visibly processing: a compaction of either kind, a
/// `/compress` run, a dispatched turn that has not started (`cancel_flag` set,
/// `is_processing` not yet), and a send parked behind a compaction all persist
/// into the transcript when they complete.
#[tokio::test]
async fn test_session_menu_reset_refuses_a_busy_session() {
    let (mut app, _a, b) = app_with_sidebar().await;
    app.storage
        .create_message(&codemason_agent::message::Message::user_text(&b, "hello"))
        .expect("message");

    // The flag is shared by every case, so the "dispatched but not started"
    // case has a real cancel flag like the one `dispatch_message` sets.
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let busy: [(
        &str,
        fn(&mut codemason_app_core::app::App, &std::sync::Arc<std::sync::atomic::AtomicBool>),
    ); 6] = [
        ("a turn processing", |app, _| {
            app.session.is_processing = true
        }),
        ("a manual compaction", |app, _| {
            app.session.compact_in_progress = true;
        }),
        ("an auto compaction", |app, _| {
            app.session.auto_compact_in_progress = true;
        }),
        ("a compress run", |app, _| {
            app.session.compress_in_progress = true;
        }),
        ("a dispatched turn that has not started", |app, f| {
            app.session.cancel_flag = Some(f.clone());
        }),
        ("a send parked behind a compaction", |app, _| {
            app.session.pending_send_after_compact = Some(("queued".to_string(), Vec::new()));
        }),
    ];
    for (what, set) in busy {
        set(&mut app, &flag);
        app.execute_slash_command(&format!("/session reset {b}"))
            .await;
        assert!(
            !app.row_action_confirm_open(),
            "no dialog while {what} is in flight"
        );
        assert_eq!(
            app.status,
            status_text::session_refused(status_text::SESSION_RESET_BUSY),
            "the refusal for {what} says what to wait for: {}",
            app.status
        );
        assert_eq!(
            app.storage.get_messages(&b).expect("stored").len(),
            1,
            "nothing is removed while {what} is in flight"
        );
        app.session.is_processing = false;
        app.session.compact_in_progress = false;
        app.session.auto_compact_in_progress = false;
        app.session.compress_in_progress = false;
        app.session.cancel_flag = None;
        app.session.pending_send_after_compact = None;
    }
}

/// A compaction that finishes after the reset would write its summarised
/// history back into the session, so the processor's cached session state - its
/// converted chat messages and the provider-reported token count with its
/// estimate anchor, which sizes the next pre-send compaction check - is cleared
/// with the transcript.
#[tokio::test]
async fn test_session_menu_reset_clears_the_cached_session_state() {
    let (mut app, _a, b) = app_with_sidebar().await;
    app.storage
        .create_message(&codemason_agent::message::Message::user_text(&b, "hello"))
        .expect("message");
    let state = app
        .session_processor
        .session_manager
        .session_state_cache(&b);
    state
        .lock()
        .expect("state")
        .set_reported_input_tokens(40_000, Some(39_000));
    assert_eq!(
        state.lock().expect("state").last_reported_input_tokens(),
        40_000
    );

    app.execute_slash_command(&format!("/session reset {b}"))
        .await;
    app.handle_key_event(key(KeyCode::Right)).await;
    app.handle_key_event(key(KeyCode::Enter)).await;

    assert_eq!(
        state.lock().expect("state").last_reported_input_tokens(),
        0,
        "the deleted history is no longer described by a token count"
    );
}

/// A remote-backed session's conversation lives on the remote server too, and
/// `RemoteBackend::create_session` reuses the conversation registered for this
/// local session id, which a reset does not change. The mapping goes with the
/// transcript so the next turn opens a fresh remote conversation.
#[tokio::test]
async fn test_session_menu_reset_forgets_the_remote_conversation() {
    let (mut app, _a, b) = app_with_sidebar().await;
    codemason_agent::backend::remember_remote_session("remote-a", &b, "remote-session-1");
    codemason_agent::backend::remember_remote_session("remote-b", &b, "remote-session-2");
    assert_eq!(
        codemason_agent::backend::cached_remote_session("remote-a", &b).as_deref(),
        Some("remote-session-1")
    );

    app.execute_slash_command(&format!("/session reset {b}"))
        .await;
    app.handle_key_event(key(KeyCode::Right)).await;
    app.handle_key_event(key(KeyCode::Enter)).await;

    assert_eq!(
        codemason_agent::backend::cached_remote_session("remote-a", &b),
        None,
        "the remote conversation is not continued"
    );
    assert_eq!(
        codemason_agent::backend::cached_remote_session("remote-b", &b),
        None,
        "every backend's mapping goes, not only one"
    );
}

/// A plan whose review finished during an idle turn sits in
/// `plan_approval_pending`, not in `settled_plans`. Left there it would still be
/// drawn after the transcript was cleared, and approving it would restore its
/// text into the emptied session.
#[tokio::test]
async fn test_session_menu_reset_clears_a_pending_plan() {
    let (mut app, _a, b) = app_with_sidebar().await;
    app.session.plan_approval_pending = Some(codemason_app_core::app::PlanApprovalState {
        plan_text: "the old plan".to_string(),
        anchor: None,
    });
    app.session.last_input_tokens = 40_000;

    app.execute_slash_command(&format!("/session reset {b}"))
        .await;
    app.handle_key_event(key(KeyCode::Right)).await;
    app.handle_key_event(key(KeyCode::Enter)).await;

    assert!(
        app.session.plan_approval_pending.is_none(),
        "the deleted plan is not still on offer"
    );
    assert_eq!(
        app.session.last_input_tokens, 0,
        "the context-usage figure described the deleted transcript"
    );
}

#[tokio::test]
async fn test_session_menu_delete_refuses_while_a_sub_agent_runs() {
    let (mut app, a, _b) = app_with_sidebar().await;
    let child = format!("{a}-child");
    app.storage
        .create_session_with(
            &child,
            "/nonexistent/menu",
            Some(&a),
            codemason_storage::SessionKind::Subagent,
        )
        .expect("child");
    app.active_tasks.push(codemason_agent::task::TaskEntry {
        id: "t1".to_string(),
        parent_session_id: a.clone(),
        child_session_id: child,
        agent_name: "explore".to_string(),
        task_prompt: "x".to_string(),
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
    });

    app.execute_slash_command(&format!("/session delete {a}"))
        .await;

    assert!(!app.row_action_confirm_open(), "no dialog");
    assert_eq!(
        app.status,
        status_text::session_refused(format!(
            "cannot delete {}: {}",
            untitled(&a),
            status_text::delete_run_busy("t1", "running")
        )),
        "the refusal names the session and the run that is still there"
    );
    assert!(app.storage.get_session(&a).expect("get").is_some());
}

/// A scheduled run's session can be deleted while its run executes: the run
/// names the session as the one it runs *in* and the scheduler as its parent,
/// so it is the session's own work rather than a sub-agent of it, and deleting
/// the session stops it. Refusing would strand the row - a scheduled run has no
/// Stop control of its own, and its session is not the focused view whose Stop
/// button cancels it.
#[tokio::test]
async fn test_session_menu_delete_stops_a_scheduled_run_and_removes_its_session() {
    let (mut app, _a, _b) = app_with_sidebar().await;
    let run = "test2-run-0001";
    app.storage
        .create_session_with(
            run,
            "/nonexistent/menu",
            None,
            codemason_storage::SessionKind::Scheduled,
        )
        .expect("scheduled session");
    app.active_tasks.push(codemason_agent::task::TaskEntry {
        id: "t2".to_string(),
        // The scheduler started it; `run` is only where it runs.
        parent_session_id: "scheduled-run-1".to_string(),
        child_session_id: run.to_string(),
        agent_name: "general".to_string(),
        task_prompt: "x".to_string(),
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
    });

    app.execute_slash_command(&format!("/session delete {run}"))
        .await;

    assert!(
        app.row_action_confirm_open(),
        "a scheduled run's session is deletable: {}",
        app.status
    );
    app.handle_key_event(key(KeyCode::Right)).await;
    app.handle_key_event(key(KeyCode::Enter)).await;

    assert!(
        app.storage.get_session(run).expect("get").is_none(),
        "the session is gone"
    );
    assert!(
        app.active_tasks
            .iter()
            .any(|t| t.id == "t2" && t.status == codemason_agent::task::TaskStatus::Running),
        "the run is cancelled, not forgotten here: the registry reports when it stops"
    );
}

/// A scheduled session deleted before this window's task mirror has heard of its run
/// is still deleted *and* its run is stopped.
///
/// The mirror is event-driven, and a scheduled run's start event is addressed to the
/// run's parent (`scheduled-<run>`), which this window does not track as a
/// session - so the mirror can be missing the task entirely until the periodic
/// reconciliation, which runs after the delete. The delete reads the live
/// registry as well, which knows the run from the moment it is registered.
#[tokio::test]
async fn test_session_menu_delete_cancels_a_scheduled_run_the_mirror_never_saw() {
    let (mut app, _a, _b) = app_with_sidebar().await;
    let manager = support::attach_runtime(&mut app, 30);
    let run = "test2-run-0002";
    app.storage
        .create_session_with(
            run,
            "/nonexistent/menu",
            None,
            codemason_storage::SessionKind::Scheduled,
        )
        .expect("scheduled session");
    app.active_tasks.clear();
    assert!(
        app.active_tasks.is_empty(),
        "the mirror has not been told about the run"
    );
    let cancel_flag = manager.insert_task_for_test(codemason_agent::task::TaskEntry {
        id: "t3".to_string(),
        parent_session_id: "scheduled-run-1".to_string(),
        child_session_id: run.to_string(),
        agent_name: "general".to_string(),
        task_prompt: "x".to_string(),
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
    });

    app.execute_slash_command(&format!("/session delete {run}"))
        .await;
    assert!(
        app.row_action_confirm_open(),
        "a running scheduled session is deletable: {}",
        app.status
    );
    app.handle_key_event(key(KeyCode::Right)).await;
    app.handle_key_event(key(KeyCode::Enter)).await;

    assert!(
        app.storage.get_session(run).expect("get").is_none(),
        "the session is gone"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !cancel_flag.load(std::sync::atomic::Ordering::Relaxed)
        && std::time::Instant::now() < deadline
    {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(
        cancel_flag.load(std::sync::atomic::Ordering::Relaxed),
        "the run left executing against a deleted session was told to stop"
    );
}

/// A scheduled session that is *open* and processing its scheduled run's turn is
/// still deletable: the run is cancelled and the view closed.
///
/// Opening the session binds the run's turn to the view, so the session reports
/// `is_processing` exactly as it would for a turn the person typed - and both
/// the delete guard and `close_focused_session` used to refuse on that, which
/// made the row undeletable for as long as it was open and its run was going.
#[tokio::test]
async fn test_session_menu_delete_closes_an_opened_scheduled_session_that_is_running() {
    let (mut app, _a, _b) = app_with_sidebar().await;
    let run = "test2-run-0003";
    app.storage
        .create_session_with(
            run,
            "/nonexistent/menu",
            None,
            codemason_storage::SessionKind::Scheduled,
        )
        .expect("scheduled session");
    app.execute_slash_command(&format!("/session switch {run}"))
        .await;
    assert_eq!(
        app.session.session_id.as_deref(),
        Some(run),
        "the scheduled session is the open view: {}",
        app.status
    );
    // What the view reports while its scheduled run's turn is executing.
    app.session.is_processing = true;
    app.active_tasks.push(codemason_agent::task::TaskEntry {
        id: "t4".to_string(),
        parent_session_id: "scheduled-run-1".to_string(),
        child_session_id: run.to_string(),
        agent_name: "general".to_string(),
        task_prompt: "x".to_string(),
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
    });

    app.execute_slash_command(&format!("/session delete {run}"))
        .await;
    assert!(
        app.row_action_confirm_open(),
        "an open scheduled session whose run is going is deletable: {}",
        app.status
    );
    app.handle_key_event(key(KeyCode::Right)).await;
    app.handle_key_event(key(KeyCode::Enter)).await;

    assert!(
        app.storage.get_session(run).expect("get").is_none(),
        "the session is gone"
    );
    assert_ne!(
        app.session.session_id.as_deref(),
        Some(run),
        "the deleted session's view was closed"
    );
}

/// A run executing in a closed session (a scheduled run in its own session) is
/// still busy: resetting would delete the transcript the run writes back.
#[tokio::test]
async fn test_session_menu_reset_refuses_a_run_in_a_closed_session() {
    let (mut app, _a, _b) = app_with_sidebar().await;
    let run = "test2-run-0100";
    app.storage
        .create_session_with(run, "/nonexistent/menu", None, SessionKind::Scheduled)
        .expect("scheduled session");
    app.storage
        .create_message(&codemason_agent::message::Message::user_text(run, "hello"))
        .expect("message");
    app.active_tasks
        .push(running_task("t-reset", "scheduled-run-1", run));

    app.execute_slash_command(&format!("/session reset {run}"))
        .await;

    assert!(
        !app.row_action_confirm_open(),
        "no dialog while the run is in flight"
    );
    assert_eq!(
        app.status,
        status_text::session_refused(status_text::SESSION_RESET_BUSY),
        "the refusal says what to wait for: {}",
        app.status
    );
    assert_eq!(
        app.storage.get_messages(run).expect("stored").len(),
        1,
        "nothing is removed while the run is in flight"
    );
}

/// The registry is the live record for a run this window's mirror never saw:
/// a reset must refuse while it holds a task in the session.
#[tokio::test]
async fn test_session_menu_reset_refuses_a_registry_run_in_a_closed_session() {
    let (mut app, _a, _b) = app_with_sidebar().await;
    let manager = support::attach_runtime(&mut app, 30);
    let run = "test2-run-0101";
    app.storage
        .create_session_with(run, "/nonexistent/menu", None, SessionKind::Scheduled)
        .expect("scheduled session");
    app.active_tasks.clear();
    let _flag = manager.insert_task_for_test(running_task("t-reset-reg", "scheduled-run-1", run));

    app.execute_slash_command(&format!("/session reset {run}"))
        .await;

    assert!(
        !app.row_action_confirm_open(),
        "no dialog while the registry run is in flight"
    );
    assert_eq!(
        app.status,
        status_text::session_refused(status_text::SESSION_RESET_BUSY)
    );
}

/// The started-elsewhere exemption applies only to the run itself: a user
/// turn running in the same session is not exempt.
#[tokio::test]
async fn test_session_menu_delete_refuses_a_user_turn_beside_a_scheduled_run() {
    let (mut app, _a, _b) = app_with_sidebar().await;
    let run = "test2-run-0102";
    app.storage
        .create_session_with(run, "/nonexistent/menu", None, SessionKind::Scheduled)
        .expect("scheduled session");
    app.execute_slash_command(&format!("/session switch {run}"))
        .await;
    assert_eq!(app.session.session_id.as_deref(), Some(run));
    // A turn this window dispatched carries a cancel flag; the exempt scheduled
    // run merely bound to the view does not.
    app.session.is_processing = true;
    app.session.cancel_flag = Some(Arc::new(AtomicBool::new(false)));
    app.active_tasks
        .push(running_task("t4", "scheduled-run-1", run));

    app.execute_slash_command(&format!("/session delete {run}"))
        .await;

    assert!(
        !app.row_action_confirm_open(),
        "the user's own running turn is not exempt from the delete guard"
    );
    assert_eq!(
        app.status,
        status_text::session_refused(format!(
            "cannot delete {}: {}",
            untitled(run),
            status_text::DELETE_TURN_BUSY
        ))
    );
}

/// Deleting a parent closes the focused view of a child in the same tree too,
/// instead of leaving a view naming a session whose rows are gone.
#[tokio::test]
async fn test_session_menu_delete_closes_a_focused_child_view() {
    let (mut app, _a, b) = app_with_sidebar().await;
    let child = format!("{b}-child");
    app.storage
        .create_session_with(&child, "/nonexistent/menu", Some(&b), SessionKind::Subagent)
        .expect("child");
    app.switch_to_session(&child).expect("focus child");
    assert_eq!(app.session.session_id.as_deref(), Some(child.as_str()));

    app.execute_slash_command(&format!("/session delete {b}"))
        .await;
    assert!(app.row_action_confirm_open(), "{}", app.status);
    app.handle_key_event(key(KeyCode::Right)).await;
    app.handle_key_event(key(KeyCode::Enter)).await;

    assert!(app.storage.get_session(&b).expect("get").is_none());
    assert!(app.storage.get_session(&child).expect("get").is_none());
    assert_ne!(
        app.session.session_id.as_deref(),
        Some(child.as_str()),
        "the deleted child's focused view was closed"
    );
}

/// Single-session archive refuses a session with a running sub-agent, the
/// same guard the bulk archive applies.
#[tokio::test]
async fn test_session_menu_archive_refuses_a_session_with_a_running_child() {
    let (mut app, _a, b) = app_with_sidebar().await;
    let child = format!("{b}-child");
    app.storage
        .create_session_with(&child, "/nonexistent/menu", Some(&b), SessionKind::Subagent)
        .expect("child");
    app.active_tasks.push(running_task("t-child", &b, &child));

    app.execute_slash_command("/session archive").await;

    assert_eq!(
        app.status,
        status_text::session_refused(status_text::SESSION_AGENT_BUSY)
    );
    let row = app
        .storage
        .get_session(&b)
        .expect("get")
        .expect("the session stays");
    assert!(row.archived_at.is_none(), "the session stays unarchived");
    assert!(
        app.storage
            .list_archived_sessions()
            .expect("archived")
            .iter()
            .all(|r| r.id != b)
    );
}

/// Archiving the focused session stops a scheduled run started in it on someone
/// else's behalf, as deleting it does, and closes the view.
#[tokio::test]
async fn test_session_menu_archive_stops_a_scheduled_run_in_the_focused_session() {
    let (mut app, _a, _b) = app_with_sidebar().await;
    let manager = support::attach_runtime(&mut app, 30);
    let run = "test2-run-0103";
    app.storage
        .create_session_with(run, "/nonexistent/menu", None, SessionKind::Scheduled)
        .expect("scheduled session");
    app.execute_slash_command(&format!("/session switch {run}"))
        .await;
    assert_eq!(app.session.session_id.as_deref(), Some(run));
    app.session.is_processing = true;
    let cancel_flag = manager.insert_task_for_test(running_task("t-arch", "scheduled-run-1", run));

    app.execute_slash_command("/session archive").await;

    let row = app
        .storage
        .get_session(run)
        .expect("get")
        .expect("the session stays");
    assert!(row.archived_at.is_some(), "archived: {}", app.status);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !cancel_flag.load(Ordering::Relaxed) && std::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(
        cancel_flag.load(Ordering::Relaxed),
        "the scheduled run was told to stop"
    );
    assert_ne!(
        app.session.session_id.as_deref(),
        Some(run),
        "the archived session's view was closed"
    );
}

/// Once the transcript is deleted, a failure clearing the unread mark must not
/// skip the rest of the reset: the view, the processor cache and the remote
/// mapping go with the deleted history.
#[tokio::test]
async fn test_session_menu_reset_finishes_when_the_unread_clear_fails() {
    let (mut app, _a, b) = app_with_sidebar().await;
    app.storage
        .create_message(&codemason_agent::message::Message::user_text(&b, "hello"))
        .expect("message");
    app.session
        .messages
        .push(codemason_agent::message::Message::user_text(&b, "hello"));
    codemason_agent::backend::remember_remote_session("remote-a", &b, "remote-session-1");
    {
        let conn = app.storage.conn_lock_for_test().expect("connection");
        conn.execute_batch(
            "CREATE TRIGGER fail_unread BEFORE UPDATE OF unread ON sessions \
             BEGIN SELECT RAISE(ABORT, 'unread write failed'); END;",
        )
        .expect("failing trigger");
    }

    app.execute_slash_command(&format!("/session reset {b}"))
        .await;
    app.handle_key_event(key(KeyCode::Right)).await;
    app.handle_key_event(key(KeyCode::Enter)).await;

    assert!(
        app.storage.get_messages(&b).expect("stored").is_empty(),
        "the transcript is deleted"
    );
    assert!(
        app.session.messages.is_empty(),
        "the view is cleared even though clearing unread failed: {}",
        app.status
    );
    assert_eq!(
        codemason_agent::backend::cached_remote_session("remote-a", &b),
        None,
        "the remote mapping goes with the deleted history"
    );
}

/// The hosted sandbox of an archived session is removed at once (spec `k8sspec`
/// 7.7), whichever session it is.
#[tokio::test]
async fn test_session_menu_archive_wakes_the_sandbox_janitor() {
    use codemason_agent::backend::hosted::janitor::woken;
    let (mut app, a, b) = app_with_sidebar().await;
    assert!(futures::poll!(std::pin::pin!(woken())).is_pending());

    codemason_app_core::session_menu::open(&mut app, &a, 0);
    codemason_app_core::session_menu::handle_key(
        &mut app,
        crate::term_events::key_input(key(KeyCode::Char('a'))),
    );
    assert!(futures::poll!(std::pin::pin!(woken())).is_ready(), "{a}");

    app.execute_slash_command("/session archive").await;
    assert!(futures::poll!(std::pin::pin!(woken())).is_ready(), "{b}");
    let archived = app.storage.list_archived_sessions().expect("archived");
    assert_eq!(archived.len(), 2);
}
