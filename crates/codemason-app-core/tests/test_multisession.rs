//! Multi-session core (spec MULTISESSION, milestone M3).
//!
//! Covers opening, switching and closing sessions, routing bus events to the
//! session that owns them, and the attention state a background session
//! reports. Every session lives in the in-memory storage `make_app` builds,
//! so nothing is written into the repository.

use codemason_agent::event::{Event, FinishReason};
use codemason_app_core::app::App;
use codemason_app_core::app::Attention;
use codemason_app_core::status_text;

#[path = "support/mod.rs"]
mod support;

/// An app with two real sessions: `(app, a, b)` where `b` is focused and
/// `a` is parked in the background.
async fn app_with_two_sessions() -> (App, String, String) {
    let mut app = support::make_app();
    // The slash gate creates session A; `/session new` then creates B.
    app.execute_slash_command("/session new").await;
    let b = app.session.session_id.clone().expect("focused session B");
    let a = app
        .background
        .iter()
        .next()
        .and_then(|v| v.session_id.clone())
        .expect("background session A");
    (app, a, b)
}

/// The background view with id `id`.
fn background<'a>(app: &'a App, id: &str) -> &'a codemason_app_core::app::SessionView {
    app.background
        .iter()
        .find(|v| v.session_id.as_deref() == Some(id))
        .expect("session is in the background")
}

/// Concatenated text of every message in a view.
fn transcript(view: &codemason_app_core::app::SessionView) -> String {
    view.messages
        .iter()
        .map(|m| m.text_content())
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn test_multisession_new_session_parks_the_previous_one() {
    let (app, a, b) = app_with_two_sessions().await;
    assert_ne!(a, b, "the new session must have its own id");
    assert_eq!(app.background.len(), 1);
}

#[tokio::test]
async fn test_multisession_text_for_background_session_lands_in_its_transcript() {
    let (mut app, a, _b) = app_with_two_sessions().await;
    let focused_before = transcript(&app.session);

    app.handle_event(Event::TextDelta {
        session_id: a.clone(),
        text: "hello from A".to_string(),
    })
    .await;

    assert!(
        transcript(background(&app, &a)).contains("hello from A"),
        "A's text must land in A's transcript"
    );
    assert_eq!(
        transcript(&app.session),
        focused_before,
        "the focused session must not see A's text"
    );
}

#[tokio::test]
async fn test_multisession_background_permission_queues_without_dialog() {
    let (mut app, a, _b) = app_with_two_sessions().await;

    app.handle_event(Event::PermissionRequested {
        session_id: a.clone(),
        request_id: "p1".to_string(),
        permission: "file:write".to_string(),
        description: "write a file".to_string(),
        options: vec!["once".to_string()],
        tool_call: None,
        timeout_secs: None,
    })
    .await;

    assert_eq!(background(&app, &a).permission_queue.len(), 1);
    assert_eq!(background(&app, &a).attention(), Attention::Waiting);
    assert!(
        app.session.permission_queue.is_empty(),
        "no permission dialog may open over the focused session"
    );
    assert_eq!(app.background.waiting_count(), 1);
}

#[tokio::test]
async fn test_multisession_background_event_keeps_focused_status() {
    let (mut app, a, _b) = app_with_two_sessions().await;
    app.status = "focused status".to_string();

    app.handle_event(Event::TextDelta {
        session_id: a,
        text: "background chatter".to_string(),
    })
    .await;

    assert_eq!(app.status, "focused status");
}

#[tokio::test]
async fn test_multisession_finished_background_run_is_unread_until_focused() {
    let mut app = support::make_app();
    app.execute_slash_command("/session list").await;
    let a = app.session.session_id.clone().expect("session A");
    app.session.is_processing = true;
    app.execute_slash_command("/session new").await;

    app.handle_event(Event::MessageEnd {
        session_id: a.clone(),
        message_id: "m1".to_string(),
        reason: FinishReason::Stop,
    })
    .await;

    assert!(!background(&app, &a).is_processing, "A's run must end");
    assert_eq!(background(&app, &a).attention(), Attention::Unread);

    app.switch_to_session(&a).expect("switch to A");
    assert_eq!(app.session.session_id.as_deref(), Some(a.as_str()));
    assert_eq!(app.session.attention(), Attention::Idle);
}

#[tokio::test]
async fn test_multisession_switch_by_id_suffix_swaps_focus() {
    let (mut app, a, b) = app_with_two_sessions().await;
    let suffix = &a[a.len() - 8..];

    app.execute_slash_command(&format!("/session switch {suffix}"))
        .await;

    assert_eq!(app.session.session_id.as_deref(), Some(a.as_str()));
    assert_eq!(app.background.position(&b), Some(0));
    assert_eq!(app.background.len(), 1);
}

#[tokio::test]
async fn test_multisession_close_focuses_most_recent_session() {
    let (mut app, a, _b) = app_with_two_sessions().await;

    app.execute_slash_command("/session close").await;

    assert_eq!(app.session.session_id.as_deref(), Some(a.as_str()));
    assert!(app.background.is_empty());
}

#[tokio::test]
async fn test_multisession_close_refuses_while_running() {
    let (mut app, _a, b) = app_with_two_sessions().await;
    app.session.is_processing = true;

    assert!(app.close_focused_session().is_err());
    assert_eq!(app.session.session_id.as_deref(), Some(b.as_str()));
}

#[tokio::test]
async fn test_multisession_loading_stored_session_keeps_other_step_state() {
    let (mut app, a, b) = app_with_two_sessions().await;
    // Close B (it stays in storage) so focusing it again loads it from there.
    app.execute_slash_command("/session close").await;
    app.last_step_per_session.insert(a.clone(), 7);

    app.switch_to_session(&b).expect("load B from storage");

    assert_eq!(app.session.session_id.as_deref(), Some(b.as_str()));
    assert_eq!(
        app.last_step_per_session.get(&a),
        Some(&7),
        "loading B must not clear A's step bookkeeping"
    );
}

#[tokio::test]
async fn test_multisession_session_in_other_directory_moves_the_working_directory() {
    let (mut app, _a, b) = app_with_two_sessions().await;
    let home = app.cwd_path.clone();
    let elsewhere = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .canonicalize()
        .expect("crate src");
    let other = app
        .session_processor
        .session_manager
        .create_session(elsewhere.clone())
        .expect("create session in another directory");

    app.switch_to_session(&other.id)
        .expect("a session in another directory opens");
    assert_eq!(
        app.cwd_path, elsewhere,
        "the TUI works in that session's directory"
    );
    assert_eq!(app.session.directory, elsewhere);

    app.switch_to_session(&b).expect("back to B");
    assert_eq!(app.cwd_path, home, "switching back restores B's directory");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the cwd
async fn test_multisession_new_session_in_a_permitted_path() {
    // The permitted roots start from the process cwd, which other tests in
    // this binary swap under the same lock.
    let _cwd = crate::global_env_lock();
    let (mut app, _a, _b) = app_with_two_sessions().await;
    let sub = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .canonicalize()
        .expect("crate src");

    app.execute_slash_command(&format!("/session new {}", sub.display()))
        .await;

    let id = app.session.session_id.clone().expect("new session");
    assert_eq!(app.cwd_path, sub);
    let row = app.storage.get_session(&id).expect("get").expect("row");
    assert_eq!(std::path::PathBuf::from(row.directory), sub);
    assert_eq!(app.background.len(), 2);
}

#[tokio::test]
async fn test_multisession_new_session_outside_permitted_roots_is_refused() {
    let (mut app, _a, b) = app_with_two_sessions().await;

    app.execute_slash_command("/session new /").await;
    assert!(
        app.status.contains(status_text::OUTSIDE_FOLDERS),
        "{}",
        app.status
    );

    app.execute_slash_command("/session new ./no-such-directory-here")
        .await;
    assert!(
        app.status.starts_with(&status_text::session_refused("")),
        "{}",
        app.status
    );
    assert_eq!(app.session.session_id.as_deref(), Some(b.as_str()));
}

/// Drops every open view, as a restart would, keeping the same storage.
fn simulate_restart(app: &mut App) {
    let current = &app.session;
    app.session = codemason_app_core::app::SessionView::new(
        current.agent_name.clone(),
        current.agent_info.clone(),
        current.current_agent_index,
    );
    app.background = codemason_app_core::app::SessionRegistry::default();
}

#[tokio::test]
async fn test_multisession_restart_restores_open_sessions_in_order() {
    let (mut app, a, b) = app_with_two_sessions().await;
    simulate_restart(&mut app);

    assert_eq!(app.restore_open_sessions(), 2);

    assert_eq!(app.session.session_id.as_deref(), Some(b.as_str()));
    assert_eq!(app.background.position(&a), Some(0));
}

#[tokio::test]
async fn test_multisession_restart_skips_archived_sessions() {
    let (mut app, a, b) = app_with_two_sessions().await;
    app.storage.archive_session(&a).expect("archive A");
    simulate_restart(&mut app);

    assert_eq!(app.restore_open_sessions(), 1);
    assert_eq!(app.session.session_id.as_deref(), Some(b.as_str()));
    assert!(app.background.is_empty());
}

#[tokio::test]
async fn test_multisession_restart_skips_subagent_sessions() {
    let (mut app, a, b) = app_with_two_sessions().await;
    let sub = app
        .session_processor
        .session_manager
        .create_child_session(
            app.cwd_path.clone(),
            &b,
            codemason_storage::SessionKind::Subagent,
        )
        .expect("subagent session")
        .id;
    let saved = serde_json::to_string(&[sub.as_str(), b.as_str(), a.as_str()]).expect("json");
    app.storage
        .set_setting("tui.sessions.open", &saved)
        .expect("save open list");
    simulate_restart(&mut app);

    assert_eq!(app.restore_open_sessions(), 2);
    assert_eq!(app.session.session_id.as_deref(), Some(b.as_str()));
    assert_eq!(app.background.position(&a), Some(0));
    assert!(
        app.background
            .iter()
            .all(|v| v.session_id.as_deref() != Some(sub.as_str())),
        "a sub-agent session must not be reopened as a top-level view"
    );
}

#[tokio::test]
async fn test_multisession_restore_without_saved_list_reopens_nothing() {
    let mut app = support::make_app();
    assert_eq!(app.restore_open_sessions(), 0);
}

#[tokio::test]
async fn test_multisession_rename_and_pin_focused_session() {
    let (mut app, _a, b) = app_with_two_sessions().await;

    app.execute_slash_command("/session rename Fix the parser")
        .await;
    app.execute_slash_command("/session pin").await;

    let row = app.storage.get_session(&b).expect("get").expect("row");
    assert_eq!(row.title, "Fix the parser");
    assert!(app.storage.pinned_session_ids().expect("ids").contains(&b));

    app.execute_slash_command("/session pin").await;
    assert!(!app.storage.pinned_session_ids().expect("ids").contains(&b));
}

#[tokio::test]
async fn test_multisession_archive_then_unarchive_by_suffix() {
    let (mut app, a, b) = app_with_two_sessions().await;

    app.execute_slash_command("/session archive").await;

    assert_eq!(app.session.session_id.as_deref(), Some(a.as_str()));
    assert!(
        app.storage
            .list_sessions()
            .expect("list")
            .iter()
            .all(|row| row.id != b),
        "an archived session is no longer listed"
    );

    let suffix = &b[b.len() - 8..];
    app.execute_slash_command(&format!("/session unarchive {suffix}"))
        .await;
    assert!(
        app.storage
            .list_sessions()
            .expect("list")
            .iter()
            .any(|row| row.id == b),
        "unarchive lists the session again"
    );
}

#[tokio::test]
async fn test_multisession_list_all_groups_by_project() {
    let (mut app, _a, _b) = app_with_two_sessions().await;
    let project = codemason_storage::project_root(&app.cwd_path.display().to_string());
    let name = codemason_storage::default_project_name(&project);
    let project = format!("{name} - `{project}`");

    app.execute_slash_command("/session list --all").await;

    let last = app
        .session
        .messages
        .last()
        .map(|m| m.text_content())
        .unwrap_or_default();
    assert!(
        last.contains(&format!("### {project}")),
        "expected a heading for {project}, got: {last}"
    );
}

#[test]
fn test_multisession_title_from_prompt() {
    use codemason_app_core::app::title_from_prompt;
    assert_eq!(
        title_from_prompt("  Fix   the parser\nmore detail"),
        Some("Fix the parser".to_string())
    );
    assert_eq!(title_from_prompt("\n  \n"), None);
    let long = "word ".repeat(30);
    let title = title_from_prompt(&long).expect("title");
    assert!(title.ends_with("..."), "{title}");
    assert!(title.chars().count() <= 60, "{title}");
    assert!(!title.contains("wo..."), "cut at a word boundary: {title}");
    let one_word = "x".repeat(80);
    assert_eq!(
        title_from_prompt(&one_word).map(|t| t.chars().count()),
        Some(60)
    );
}

/// A user message for `session_id` with `text`.
fn user_message(session_id: &str, text: &str) -> codemason_agent::message::Message {
    codemason_agent::message::Message::new(
        session_id,
        codemason_agent::message::Role::User,
        vec![codemason_agent::message::MessagePart::Text {
            text: text.to_string(),
        }],
    )
}

fn reply_end(session_id: &str) -> Event {
    Event::MessageEnd {
        session_id: session_id.to_string(),
        message_id: "m1".to_string(),
        reason: FinishReason::Stop,
    }
}

#[tokio::test]
async fn test_multisession_first_reply_titles_focused_and_background_sessions() {
    let (mut app, a, b) = app_with_two_sessions().await;
    app.session
        .messages
        .push(user_message(&b, "Refactor the config loader"));
    app.background
        .view_mut_for_test(0)
        .messages
        .push(user_message(&a, "Add a sidebar"));

    app.handle_event(reply_end(&b)).await;
    app.handle_event(reply_end(&a)).await;

    let title = |id: &str| {
        app.storage
            .get_session(id)
            .expect("get")
            .expect("row")
            .title
    };
    assert_eq!(title(&b), "Refactor the config loader");
    assert_eq!(title(&a), "Add a sidebar");
}

#[tokio::test]
async fn test_multisession_auto_title_keeps_a_user_title() {
    let (mut app, _a, b) = app_with_two_sessions().await;
    app.execute_slash_command("/session rename Mine").await;
    app.session
        .messages
        .push(user_message(&b, "Something else"));

    app.handle_event(reply_end(&b)).await;

    let row = app.storage.get_session(&b).expect("get").expect("row");
    assert_eq!(row.title, "Mine");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the env
async fn test_multisession_background_attention_fires_notification_hook() {
    // The injected config is only honoured while no `CODEMASON_CONFIG*`
    // override is set, and other tests in this binary set those under the
    // same lock.
    let _env = crate::global_env_lock();
    let out = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/multisession_notify");
    let _ = std::fs::remove_dir_all(&out); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(&out).expect("out dir");
    let log = out.join("hook.log");

    let (mut app, a, _b) = app_with_two_sessions().await;
    let mut config = codemason_config::Config::default();
    config.hooks = vec![serde_json::json!({
        "trigger": "on_notification",
        "command": format!(
            "printf '%s|%s|%s\\n' \"$CODEMASON_NOTIFICATION_KIND\" \"$CODEMASON_SESSION_ID\" \
             \"$CODEMASON_NOTIFICATION_MESSAGE\" >> '{}'",
            log.display()
        ),
    })];
    *app.session_processor.cached_config.lock() =
        Some(codemason_agent::session::processor::CachedConfig {
            config: std::sync::Arc::new(config),
            file_mtimes: Vec::new(),
            env_overrides_present: false,
            load_error: None,
        });

    app.handle_event(Event::PermissionRequested {
        session_id: a.clone(),
        request_id: "p1".to_string(),
        permission: "file:write".to_string(),
        description: "write".to_string(),
        options: vec!["once".to_string()],
        tool_call: None,
        timeout_secs: None,
    })
    .await;

    let mut written = String::new();
    for _ in 0..100 {
        written = std::fs::read_to_string(&log).unwrap_or_default();
        if !written.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let short = &a[a.len() - 8..];
    assert_eq!(
        written,
        format!("waiting|{a}|session {short} needs you\n"),
        "hook output"
    );
}

#[tokio::test]
async fn test_multisession_scaffold_output_lands_in_the_session_that_started_it() {
    let (mut app, a, _b) = app_with_two_sessions().await;
    // `/new` was started in A, which is now in the background.
    app.newproj_origin_session = Some(a.clone());
    app.newproj_progress_slug = Some("Scaffolding `demo`...".to_string());
    app.newproj_progress
        .lock()
        .expect("progress")
        .push("[1/2] wrote Cargo.toml".to_string());
    *app.newproj_result.lock().expect("result") =
        Some(Ok(("Scaffolded demo".to_string(), String::new())));
    let focused_before = transcript(&app.session);

    app.poll_newproj_result();

    let in_a = transcript(background(&app, &a));
    assert!(
        in_a.contains("wrote Cargo.toml"),
        "progress panel in A: {in_a}"
    );
    assert!(in_a.contains("Scaffolded demo"), "summary in A: {in_a}");
    assert_eq!(transcript(&app.session), focused_before, "nothing in B");
    assert!(
        app.newproj_progress_text.is_none(),
        "panel text dropped once final"
    );

    // A later poll in B must not recreate the panel there.
    app.poll_newproj_result();
    assert_eq!(transcript(&app.session), focused_before);
}

#[tokio::test]
async fn test_multisession_bench_output_lands_in_the_session_that_started_it() {
    let (mut app, a, _b) = app_with_two_sessions().await;
    app.bench_origin_session = Some(a.clone());
    *app.bench_result.lock().expect("result") = Some(Err("runner crashed".to_string()));
    let focused_before = transcript(&app.session);

    app.poll_pending_bench();

    assert!(transcript(background(&app, &a)).contains("runner crashed"));
    assert_eq!(transcript(&app.session), focused_before);
    assert!(app.bench_origin_session.is_none());
}

#[tokio::test]
async fn test_multisession_new_session_prints_startup_block_but_children_do_not() {
    let (app, a, b) = app_with_two_sessions().await;

    // The startup block goes to the log; a new session's transcript starts
    // empty so the frontend can show its empty state.
    let created = transcript(&app.session);
    assert!(
        created.is_empty(),
        "a new session's transcript carries no banner: {created}"
    );
    let logged = app
        .log_entries
        .iter()
        .filter(|entry| entry.message.starts_with("Session created: "))
        .count();
    assert_eq!(logged, 1, "the created session logs its startup notice");
    assert!(
        !transcript(background(&app, &a)).contains("Session created"),
        "the earlier session's transcript is untouched"
    );

    // A sub-agent session is created by the agent, not the TUI: no banner.
    let child = app
        .session_processor
        .session_manager
        .create_child_session(
            app.cwd_path.clone(),
            &b,
            codemason_storage::SessionKind::Subagent,
        )
        .expect("child session");
    assert!(
        app.storage
            .get_messages(&child.id)
            .expect("messages")
            .is_empty(),
        "sub-agent sessions get no startup block"
    );
}

#[tokio::test]
async fn test_startup_notice_is_logged_against_its_own_session() {
    let (mut app, a, b) = app_with_two_sessions().await;
    assert_eq!(app.session.session_id.as_deref(), Some(b.as_str()));

    // Session A's discovery finishes after the user moved to session B.
    app.startup_notices
        .lock()
        .expect("notices")
        .push((a.clone(), "Instruction File Discovery for A".to_string()));
    app.poll_startup_notices();

    let entry = app
        .log_entries
        .iter()
        .find(|entry| entry.message == "Instruction File Discovery for A")
        .expect("the notice is logged");
    assert_eq!(entry.session_id.as_deref(), Some(a.as_str()));
    assert!(app.startup_notices.lock().expect("notices").is_empty());
}

/// UI-03: two `/websearch` runs that finish between polls are both shown, each
/// in the session that ran it, with the status line naming the kind of run.
#[tokio::test]
async fn test_multisession_websearch_reports_land_in_their_own_sessions() {
    let (mut app, a, b) = app_with_two_sessions().await;
    {
        let mut queue = app.websearch_test_result.lock().expect("queue");
        queue.push(codemason_app_core::app::WebsearchReport {
            origin_session: Some(a.clone()),
            status: status_text::WEBSEARCH_TESTED,
            report: "engine table for A".to_string(),
        });
        queue.push(codemason_app_core::app::WebsearchReport {
            origin_session: Some(b.clone()),
            status: status_text::WEBSEARCH_SEARCHED,
            report: "search hits for B".to_string(),
        });
    }

    app.poll_websearch_test_result();

    let in_a = transcript(background(&app, &a));
    let in_b = transcript(&app.session);
    assert!(
        in_a.contains("engine table for A"),
        "A's report in A: {in_a}"
    );
    assert!(
        !in_a.contains("search hits for B"),
        "B's report not in A: {in_a}"
    );
    assert!(
        in_b.contains("search hits for B"),
        "B's report in B: {in_b}"
    );
    assert!(
        !in_b.contains("engine table for A"),
        "A's report not in B: {in_b}"
    );
    assert_eq!(app.status, status_text::WEBSEARCH_SEARCHED);
    assert!(app.websearch_test_result.lock().expect("queue").is_empty());
}

// ---------------------------------------------------------------------------
// A focus change recomputes the progress line for the session it opens
// ---------------------------------------------------------------------------

/// The progress line describes *one* session's turn. Carrying `running: shell`
/// over to an idle session would claim that session is running a turn it is
/// not, so the focus change recomputes it from the session now in focus.
#[tokio::test]
async fn test_multisession_focus_change_recomputes_the_progress_line() {
    let (mut app, a, b) = app_with_two_sessions().await;
    app.session.is_processing = true;
    app.status = "running: shell".to_string();

    app.switch_to_session(&a)
        .expect("switch to the idle session A");
    assert_eq!(
        app.status,
        status_text::READY,
        "an idle session does not inherit the running one's progress line: {}",
        app.status
    );

    // Back to B, which is still running: the line says so again.
    app.switch_to_session(&b)
        .expect("switch back to the running session B");
    assert_eq!(
        app.status,
        codemason_app_core::status::StatusCategory::Working.format(status_text::PROCESSING),
        "the running session's turn is shown again: {}",
        app.status
    );
}

/// A halted session's line is a progress line too, so a focus change reports
/// the halt of the session it opens.
#[tokio::test]
async fn test_multisession_focus_change_shows_the_halted_line() {
    let (mut app, a, b) = app_with_two_sessions().await;
    app.session.agent_halted = true;
    app.status = "ready".to_string();

    app.switch_to_session(&a).expect("switch to A");
    assert_eq!(
        app.status,
        status_text::READY,
        "A is neither running nor halted"
    );

    app.switch_to_session(&b)
        .expect("switch back to the halted session");
    assert_eq!(
        app.status,
        status_text::HALTED,
        "the halted session's line is shown: {}",
        app.status
    );
}

/// A command's notice is not a progress line, so a focus change leaves it
/// alone: it belongs to an action, not to the session's turn.
#[tokio::test]
async fn test_multisession_focus_change_leaves_a_notice_alone() {
    let (mut app, a, b) = app_with_two_sessions().await;

    app.status = "codeindex: indexing".to_string();
    app.switch_to_session(&a).expect("switch to A");
    assert_eq!(app.status, "codeindex: indexing");

    app.status = status_text::BACKEND_NOT_SAVED.to_string();
    app.switch_to_session(&b).expect("switch back to B");
    assert_eq!(
        app.status,
        status_text::BACKEND_NOT_SAVED,
        "a warning is never cleared by a focus change: {}",
        app.status
    );
}
