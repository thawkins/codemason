//! A parked session's events and polls leave the focused view alone and act on
//! the parked session's own project (deep-refactor audit 2026-12-05, car E:
//! AC3-03..AC3-06, AC2-02, AC2-03). `App` handles a parked session's work by
//! swapping it into `self.session`, and the app-level fields that mean "the
//! focused view" (the status timer, the `/` menu, the Teams popup, `cwd_path`)
//! used to follow the swap.

use codemason_agent::event::{Event, FinishReason};
use codemason_agent::team::TeamStore;
use codemason_app_core::app::{App, FileMenuState, QueuedInput, SessionView, SlashMenuState};

#[path = "support/mod.rs"]
mod support;

/// A fresh project directory under `target/temp`, never the repository.
fn project(tag: &str) -> std::path::PathBuf {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/test_parked_session_state")
        .join(format!("{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".codemason")).expect("project dir");
    dir.canonicalize().expect("project")
}

/// An app with session A (working in `dir`) parked behind focused session B.
/// Returns `(app, a)`.
async fn parked_in(dir: &std::path::Path) -> (App, String) {
    let mut app = support::make_app();
    // The slash gate creates the first session; `/session new` focuses B.
    app.execute_slash_command("/session new").await;
    let b = app.session.session_id.clone().expect("focused session B");
    let a = app
        .session_processor
        .session_manager
        .create_session(dir.to_path_buf())
        .expect("session in another project")
        .id;
    app.switch_to_session(&a).expect("focus A");
    app.switch_to_session(&b).expect("focus B");
    assert_ne!(app.cwd_path, dir, "B works in another project");
    (app, a)
}

/// The background view with id `id`.
fn background<'a>(app: &'a App, id: &str) -> &'a SessionView {
    app.background
        .iter()
        .find(|v| v.session_id.as_deref() == Some(id))
        .expect("session is in the background")
}

/// The mutable background view with id `id`.
fn background_mut<'a>(app: &'a mut App, id: &str) -> &'a mut SessionView {
    let index = app
        .background
        .position(id)
        .expect("session is in the background");
    app.background.view_mut_for_test(index)
}

fn open_slash_menu(app: &mut App) {
    app.slash_menu = Some(SlashMenuState {
        matches: Vec::new(),
        selected: 0,
        filter: "he".to_string(),
    });
}

#[tokio::test]
async fn test_parked_session_state_team_create_loads_its_own_team() {
    let elsewhere = project("team-create");
    let (mut app, a) = parked_in(&elsewhere).await;
    let team = "parked-team";
    TeamStore::create(team, "s-lead", &elsewhere, true).expect("team");
    let focused_cwd = app.cwd_path.clone();
    app.show_teams = false;

    app.handle_event(Event::ToolResult {
        session_id: a.clone(),
        call_id: "c1".to_string(),
        tool: "team_create".to_string(),
        content: "ok".to_string(),
        content_line_count: 1,
        metadata: Some(serde_json::json!({ "team_name": team })),
        success: true,
    })
    .await;

    assert_eq!(
        background(&app, &a)
            .active_team
            .as_ref()
            .map(|t| t.name.as_str()),
        Some(team),
        "the team is loaded from the parked session's project (AC3-03)"
    );
    assert!(
        !app.show_teams,
        "the focused view's Teams popup stays closed (AC3-06)"
    );
    assert_eq!(
        app.cwd_path, focused_cwd,
        "the focused directory is restored"
    );
}

#[tokio::test]
async fn test_parked_session_state_status_timer_survives_a_parked_turn_end() {
    let elsewhere = project("status");
    let (mut app, a) = parked_in(&elsewhere).await;
    background_mut(&mut app, &a).is_processing = true;
    let set_at = std::time::Instant::now();
    app.status = "copied".to_string();
    app.status_set_at = Some(set_at);
    app.status_snapshot = "copied".to_string();

    // A's turn ends while it is parked; the handler clears the status timer.
    app.handle_event(Event::MessageEnd {
        session_id: a.clone(),
        message_id: "m1".to_string(),
        reason: FinishReason::Stop,
    })
    .await;

    assert!(!background(&app, &a).is_processing, "A's turn ended");
    assert_eq!(app.status, "copied");
    assert_eq!(
        app.status_set_at,
        Some(set_at),
        "the focused status still expires to ready (AC3-05)"
    );
    assert_eq!(app.status_snapshot, "copied");
}

#[tokio::test]
async fn test_parked_session_state_queued_slash_command_waits_for_focus() {
    let elsewhere = project("slash-queue");
    let (mut app, a) = parked_in(&elsewhere).await;
    {
        let view = background_mut(&mut app, &a);
        view.is_processing = true;
        view.input_queue.push_back(QueuedInput {
            text: "/status".to_string(),
            image_paths: Vec::new(),
            origin: Default::default(),
        });
    }
    open_slash_menu(&mut app);

    app.handle_event(Event::MessageEnd {
        session_id: a.clone(),
        message_id: "m1".to_string(),
        reason: FinishReason::Stop,
    })
    .await;

    assert_eq!(
        background(&app, &a).input_queue.len(),
        1,
        "a parked session's slash command stays queued (AC3-04)"
    );
    assert!(
        app.slash_menu.is_some(),
        "the focused view's `/` menu stays open (AC3-04)"
    );

    // Once A is focused, the next housekeeping pass runs the command - but
    // not while a compaction holds the boundary, and the wait survives it.
    app.switch_to_session(&a).expect("focus A");
    app.session.compact_in_progress = true;
    app.resume_queue_after_focus().await;
    assert_eq!(app.session.input_queue.len(), 1, "compaction holds it");
    assert!(
        app.session.queue_awaits_focus,
        "a pass that could not dispatch keeps the command waiting"
    );
    app.session.compact_in_progress = false;
    app.resume_queue_after_focus().await;
    assert!(
        app.session.input_queue.is_empty(),
        "the command ran once its session was focused"
    );
    assert!(!app.session.queue_awaits_focus);
}

#[tokio::test]
async fn test_parked_session_state_file_menu_survives_a_parked_event() {
    let elsewhere = project("file-menu");
    let (mut app, a) = parked_in(&elsewhere).await;
    background_mut(&mut app, &a).is_processing = true;
    background_mut(&mut app, &a)
        .input_queue
        .push_back(QueuedInput {
            text: "look at @README.md".to_string(),
            image_paths: Vec::new(),
            origin: Default::default(),
        });
    app.file_menu = Some(FileMenuState {
        matches: Vec::new(),
        selected: 0,
        scroll_offset: 0,
        query: "src".to_string(),
        current_dir: None,
    });

    // A's turn ends and its queued message is dispatched while parked.
    app.handle_event(Event::MessageEnd {
        session_id: a.clone(),
        message_id: "m1".to_string(),
        reason: FinishReason::Stop,
    })
    .await;

    assert!(
        background(&app, &a).input_queue.is_empty(),
        "the queued message was dispatched"
    );
    assert!(
        app.file_menu.is_some(),
        "the focused view's `@` menu stays open (AC2-02)"
    );
}

#[tokio::test]
async fn test_parked_session_state_sub_agent_answer_from_elsewhere_settles() {
    let mut app = support::make_app();
    app.execute_slash_command("/session list").await;
    app.handle_event(Event::QuestionRequested {
        session_id: "sub-agent-1".to_string(),
        request_id: "q-sub".to_string(),
        question: "continue?".to_string(),
        options: vec!["yes".to_string(), "no".to_string()],
        default_index: None,
        secret: false,
    })
    .await;
    assert_eq!(app.session.questions.len(), 1, "the question is shown");

    // Another surface answers it.
    app.handle_event(Event::QuestionAnswered {
        session_id: "sub-agent-1".to_string(),
        request_id: "q-sub".to_string(),
        response: "yes".to_string(),
        secret: false,
    })
    .await;

    assert!(
        app.session.questions.is_empty(),
        "the answered question no longer waits for the timeout sweep (AC2-03)"
    );
}
