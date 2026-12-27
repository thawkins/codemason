//! Session sidebar (spec MULTISESSION, milestone M5; spec `projects`).
//!
//! Renders the full layout into a `TestBackend` and drives the sidebar with
//! real key and mouse events. Sessions live in the in-memory storage
//! `make_app` builds, so nothing is written into the repository.

use crate::term_events::CrosstermAppExt;
use crate::term_events::{KeyCode, KeyEvent, KeyModifiers};
use codemason_app_core::app::App;

#[path = "support/mod.rs"]
mod support;

/// An app with the sidebar on and two sessions: `(app, a, b)`, `b` focused
/// and newer than `a`.
async fn app_with_sidebar() -> (App, String, String) {
    let mut app = support::make_app();
    app.sidebar.visible = true;
    app.execute_slash_command("/session list").await;
    let a = app.session.session_id.clone().expect("session A");
    // Distinct `updated_at` values keep the order deterministic.
    std::thread::sleep(std::time::Duration::from_millis(5));
    app.execute_slash_command("/session new").await;
    let b = app.session.session_id.clone().expect("session B");
    (app, a, b)
}

fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

#[tokio::test]
async fn test_sessions_sidebar_ctrl_n_opens_a_session() {
    let (mut app, _a, _b) = app_with_sidebar().await;
    app.handle_key_event(key(KeyCode::Char('n'), KeyModifiers::CONTROL))
        .await;
    assert_eq!(app.background.len(), 2);
}

#[tokio::test]
async fn test_sessions_sidebar_alt_s_cycles_show_focus_hide() {
    let mut app = support::make_app();
    app.handle_key_event(key(KeyCode::Char('s'), KeyModifiers::ALT))
        .await;
    assert!(app.sidebar.visible && app.sidebar.focused);
    app.handle_key_event(key(KeyCode::Char('s'), KeyModifiers::ALT))
        .await;
    assert!(!app.sidebar.visible && !app.sidebar.focused);
}

#[test]
fn test_sessions_sidebar_relative_age() {
    let now = chrono::DateTime::parse_from_rfc3339("2026-11-12T12:00:00Z")
        .expect("now")
        .with_timezone(&chrono::Utc);
    let age = |t: &str| codemason_app_core::sessions_sidebar_state::relative_age(t, now);
    assert_eq!(age("2026-11-12T11:59:30Z"), "now");
    assert_eq!(age("2026-11-12T11:55:00Z"), "5m");
    assert_eq!(age("2026-11-12T09:00:00Z"), "3h");
    assert_eq!(age("2026-11-08T12:00:00Z"), "4d");
    assert_eq!(age("2026-10-29T12:00:00Z"), "2w");
    assert_eq!(age("not a time"), "");
}

// -- spec `projects`: project headings, branch markers, request counts ------

/// An existing directory under the git-ignored `target/temp/` tree, unique to
/// `name`, so a fixture project is not painted as `(missing)`.
fn fixture_dir(name: &str) -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/sessions_sidebar")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(&dir).expect("fixture dir");
    dir.canonicalize().expect("canonical")
}

/// Index of the heading row for project `id` in the sidebar's row list.
fn heading_index(app: &mut App, id: &str) -> usize {
    codemason_app_core::sessions_sidebar_state::refresh_if_dirty(app);
    codemason_app_core::sessions_sidebar_state::build_rows(app)
        .iter()
        .position(
            |row| matches!(row, codemason_app_core::sessions_sidebar_state::SidebarRow::Header { key, .. } if key == id),
        )
        .expect("project heading")
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_sessions_sidebar_n_on_a_heading_opens_a_session_in_that_project() {
    // The permitted roots depend on process-global state (see
    // `support::allow_session_root`).
    let _env = crate::global_env_lock();
    let (mut app, _a, b) = app_with_sidebar().await;
    let dir = fixture_dir("n_on_heading").join("other");
    std::fs::create_dir_all(&dir).expect("dir");
    support::allow_session_root(&app, &dir);
    let project = app
        .storage
        .ensure_project(&dir.display().to_string())
        .expect("project");
    app.sidebar.dirty = true;
    app.sidebar.cursor = heading_index(&mut app, &project.id);
    app.sidebar.focused = true;

    app.handle_key_event(key(KeyCode::Char('n'), KeyModifiers::NONE))
        .await;

    // `n` asks for the session's name first; Enter starts it.
    let dialog = app.sidebar.new_session.clone().expect("the dialog is open");
    assert_eq!(dialog.project_id, project.id);
    assert!(dialog.branch.is_none(), "no worktree without a branch");
    let name = dialog.session_name().expect("a proposed name");
    app.handle_key_event(key(KeyCode::Enter, KeyModifiers::NONE))
        .await;

    let id = app.session.session_id.clone().expect("focused session");
    assert_ne!(id, b, "a new session is focused");
    let row = app.storage.get_session(&id).expect("get").expect("row");
    assert_eq!(row.title, name, "the typed name is the session's title");
    assert_eq!(row.project_id, project.id);
    assert_eq!(std::path::PathBuf::from(row.directory), dir);
    assert_eq!(app.cwd_path, dir, "the TUI works in the project");
    assert!(app.sidebar.new_session.is_none(), "the dialog is closed");
    assert!(!app.sidebar.focused, "focus returns to the input");
}

#[tokio::test]
async fn test_sessions_sidebar_b_on_a_heading_opens_the_new_session_dialog() {
    let (mut app, a, _b) = app_with_sidebar().await;
    let project_id = app
        .storage
        .get_session(&a)
        .expect("get")
        .expect("row")
        .project_id;
    app.sidebar.cursor = heading_index(&mut app, &project_id);
    app.sidebar.focused = true;

    app.storage
        .rename_project(&project_id, "My Shop")
        .expect("rename");
    app.sidebar.dirty = true;

    app.handle_key_event(key(KeyCode::Char('b'), KeyModifiers::NONE))
        .await;

    let dialog = app.sidebar.new_session.clone().expect("the dialog is open");
    assert_eq!(dialog.project_id, project_id);
    assert_eq!(dialog.project_name, "My Shop");
    // The dialog starts on the branch the session gets its own worktree at,
    // never replacing anything the prompt holds. The name and the branch are
    // separate fields that both start on it.
    let branch = dialog.branch_name().expect("a branch, not the worktree");
    assert_eq!(dialog.session_name().as_deref(), Some(branch.as_str()));
    let (left, right) = branch.split_once('_').expect("adjective_surname");
    assert!(
        !left.is_empty()
            && !right.is_empty()
            && branch.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
        "{branch}"
    );
    assert_eq!(app.session.input, "", "nothing is typed into the prompt");
    assert!(!app.sidebar.focused, "focus leaves the sidebar");
}

#[tokio::test]
async fn test_sessions_sidebar_b_holds_the_project_id_when_the_name_is_shared() {
    let (mut app, a, _b) = app_with_sidebar().await;
    let project_id = app
        .storage
        .get_session(&a)
        .expect("get")
        .expect("row")
        .project_id;
    let other = fixture_dir("shared_name").join("twin");
    std::fs::create_dir_all(&other).expect("dir");
    let twin = app
        .storage
        .ensure_project(&other.display().to_string())
        .expect("project");
    for id in [&project_id, &twin.id] {
        app.storage.rename_project(id, "Twin").expect("rename");
    }
    app.sidebar.dirty = true;
    app.sidebar.cursor = heading_index(&mut app, &project_id);
    app.sidebar.focused = true;

    app.handle_key_event(key(KeyCode::Char('b'), KeyModifiers::NONE))
        .await;

    // The dialog names the project by id, so a shared name cannot start the
    // session under the other project of that name.
    let dialog = app.sidebar.new_session.clone().expect("the dialog is open");
    assert_eq!(dialog.project_id, project_id);
    assert_eq!(dialog.project_name, "Twin");
}

#[test]
fn test_sessions_sidebar_random_branch_names_are_adjective_surname() {
    let names: std::collections::HashSet<String> = (0..200)
        .map(|_| codemason_app_core::branch_names::random_branch_name())
        .collect();
    assert!(names.len() > 100, "names vary: {}", names.len());
    assert!(!names.contains("boring_wozniak"));
    for name in &names {
        assert_eq!(name.matches('_').count(), 1, "{name}");
        assert!(
            name.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
            "{name}"
        );
    }
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_sessions_sidebar_n_on_a_heading_outside_permitted_roots_is_refused() {
    let _env = crate::global_env_lock();
    let (mut app, _a, b) = app_with_sidebar().await;
    let dir = fixture_dir("n_outside_roots").join("other");
    std::fs::create_dir_all(&dir).expect("dir");
    // Pin the permitted roots: the user-global config may allow this
    // checkout's own tree, which holds the fixture.
    let elsewhere = fixture_dir("n_outside_roots_allowed");
    support::allow_session_root(&app, &elsewhere);
    let project = app
        .storage
        .ensure_project(&dir.display().to_string())
        .expect("project");
    app.sidebar.dirty = true;
    app.sidebar.cursor = heading_index(&mut app, &project.id);
    app.sidebar.focused = true;

    app.handle_key_event(key(KeyCode::Char('n'), KeyModifiers::NONE))
        .await;
    app.handle_key_event(key(KeyCode::Enter, KeyModifiers::NONE))
        .await;

    // The refusal is shown inside the dialog, which stays open so the name
    // can be changed or the dialog cancelled.
    let dialog = app
        .sidebar
        .new_session
        .as_ref()
        .expect("the dialog stays open");
    assert!(
        dialog
            .error
            .as_deref()
            .is_some_and(|e| e.contains("outside")),
        "error: {:?}",
        dialog.error
    );
    assert_eq!(app.session.session_id.as_deref(), Some(b.as_str()));
    assert!(
        app.storage
            .list_project_sessions(&project.id, false)
            .expect("list")
            .is_empty(),
        "no session was created in the project"
    );
}

#[tokio::test]
async fn test_sessions_sidebar_pinned_stays_while_filtering() {
    let (mut app, a, _b) = app_with_sidebar().await;
    app.storage
        .update_session(&a, "alpha parser")
        .expect("title");
    app.sidebar.dirty = true;
    app.sidebar.filter = "alpha".to_string();
    let rows = codemason_app_core::sessions_sidebar_state::build_rows(&app);
    assert!(
        rows.iter().any(|r| matches!(
            r,
            codemason_app_core::sessions_sidebar_state::SidebarRow::Header { label, count: 0, .. } if label == "Pinned"
        )),
        "the drop target stays while filtering: {rows:#?}"
    );
}

#[test]
fn test_sessions_sidebar_branch_name_skips_taken_names() {
    let taken: std::collections::HashSet<String> = (0..200)
        .map(|_| codemason_app_core::branch_names::random_branch_name())
        .collect();
    for _ in 0..50 {
        let name = codemason_app_core::branch_names::unused_branch_name(|n| taken.contains(n));
        assert!(!taken.contains(&name), "{name} is taken");
    }
}

#[tokio::test]
async fn test_sessions_sidebar_current_title_follows_name() {
    use codemason_app_core::sessions_sidebar_state::{current_title, refresh_if_dirty};

    let (mut app, _a, b) = app_with_sidebar().await;
    refresh_if_dirty(&mut app);
    let tail: String = b
        .chars()
        .rev()
        .take(8)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    assert_eq!(current_title(&mut app), Some(format!("untitled {tail}")));
    // `/name` marks the cache for reload, so the new name is listed.
    app.execute_slash_command("/name Release prep").await;
    refresh_if_dirty(&mut app);
    assert_eq!(current_title(&mut app).as_deref(), Some("Release prep"));
    app.execute_slash_command("/name").await;
    refresh_if_dirty(&mut app);
    assert_eq!(current_title(&mut app), Some(format!("untitled {tail}")));
}

#[tokio::test]
async fn test_sessions_sidebar_current_title_of_a_session_the_sidebar_hides() {
    use codemason_app_core::sessions_sidebar_state::{current_title, refresh_if_dirty};

    let (mut app, _a, b) = app_with_sidebar().await;
    app.execute_slash_command("/name Archived work").await;
    // Archived sessions are not listed, as when one is resumed at startup.
    app.storage.archive_session(&b).expect("archive");
    app.sidebar.dirty = true;
    refresh_if_dirty(&mut app);
    assert!(
        app.sidebar
            .groups
            .iter()
            .all(|group| group.sessions.iter().all(|session| session.id != b)),
        "the sidebar hides the archived session"
    );
    assert_eq!(current_title(&mut app).as_deref(), Some("Archived work"));
    // A rename is read again after the next refresh.
    app.execute_slash_command("/name Renamed").await;
    refresh_if_dirty(&mut app);
    assert_eq!(current_title(&mut app).as_deref(), Some("Renamed"));
}

#[tokio::test]
async fn test_sessions_sidebar_backend_of_uses_own_then_global() {
    use codemason_app_core::sessions_sidebar_state::{backend_of, refresh_if_dirty};
    use codemason_config::ExecutionBackendKind;

    let (mut app, a, b) = app_with_sidebar().await;
    app.storage
        .set_session_backend(&a, Some("podman"))
        .expect("set backend");
    app.sidebar.dirty = true;
    refresh_if_dirty(&mut app);
    assert_eq!(backend_of(&app, &a), ExecutionBackendKind::Podman);
    // A session without its own follows the global one.
    app.sidebar.default_backend = ExecutionBackendKind::Remote;
    assert_eq!(backend_of(&app, &b), ExecutionBackendKind::Remote);
}

/// A running sub-agent task spawned by `parent`, whose child session `child`
/// is stored as a `subagent` session.
fn running_subagent(app: &App, parent: &str, child: &str) -> codemason_agent::task::TaskEntry {
    let dir = app.cwd_path.to_string_lossy().to_string();
    app.storage
        .create_session_with(
            child,
            &dir,
            Some(parent),
            codemason_storage::SessionKind::Subagent,
        )
        .expect("store the child session");
    codemason_agent::task::TaskEntry {
        id: format!("task-{child}"),
        parent_session_id: parent.to_string(),
        child_session_id: child.to_string(),
        agent_name: "explore".to_string(),
        task_prompt: "map the code\nsecond line".to_string(),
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

#[tokio::test]
async fn test_sessions_sidebar_caches_a_paused_binding_apart_from_a_watched_one() {
    use codemason_app_core::sessions_sidebar_state::refresh_if_dirty;

    // E-14: the sidebar cached only the requests the watcher *polls*, so a
    // paused binding - Auto-fix on, waiting on the user - was in neither cache
    // and the row card drew no Auto-fix icon at all. Paused bindings get their
    // own set, from the same read, so the card can say "on, but waiting".
    let (mut app, a, _b) = app_with_sidebar().await;
    let request = codemason_storage::SessionRequest {
        session_id: a.clone(),
        forge: "github".to_string(),
        host: "github.com".to_string(),
        repo: "o/r".to_string(),
        number: 7,
        title: "Request 7".to_string(),
        web_url: "https://github.com/o/r/pull/7".to_string(),
        head_branch: "fix".to_string(),
        state: "open".to_string(),
    };
    app.storage.set_session_request(&request).expect("bind");
    app.storage.set_session_autofix(&a, true).expect("on");
    let key = ("github.com".to_string(), "o/r".to_string(), 7);
    app.sidebar.dirty = true;
    refresh_if_dirty(&mut app);
    assert!(app.sidebar.watched_requests.contains(&key));
    assert!(!app.sidebar.paused_requests.contains(&key));

    app.storage.set_autofix_paused(&a, true).expect("pause");
    app.sidebar.dirty = true;
    refresh_if_dirty(&mut app);
    assert!(
        !app.sidebar.watched_requests.contains(&key),
        "a paused binding is not polled"
    );
    assert!(
        app.sidebar.paused_requests.contains(&key),
        "but it is still something Auto-fix is doing with the request"
    );

    // Turning Auto-fix off is not a pause: the card says nothing about it.
    app.storage.set_session_autofix(&a, false).expect("off");
    app.sidebar.dirty = true;
    refresh_if_dirty(&mut app);
    assert!(!app.sidebar.paused_requests.contains(&key));
    assert!(!app.sidebar.watched_requests.contains(&key));
}

#[tokio::test]
async fn test_sessions_sidebar_notes_a_request_state_it_could_not_read() {
    use codemason_app_core::sessions_sidebar_state::refresh_if_dirty;

    // E-15: a read that was never made is not a clean bill. The row drew the
    // cached state, and a request with no recorded problem reads as healthy, so
    // a failed read and a healthy request looked identical. The sidebar records
    // that the request state could not be read, and a later good read clears it.
    let (mut app, a, _b) = app_with_sidebar().await;
    let request = codemason_storage::SessionRequest {
        session_id: a.clone(),
        forge: "github".to_string(),
        host: "github.com".to_string(),
        repo: "o/r".to_string(),
        number: 7,
        title: "Request 7".to_string(),
        web_url: "https://github.com/o/r/pull/7".to_string(),
        head_branch: "fix".to_string(),
        state: "open".to_string(),
    };
    app.storage.set_session_request(&request).expect("bind");
    app.sidebar.dirty = true;
    refresh_if_dirty(&mut app);
    assert!(
        !app.sidebar.requests_unreadable,
        "a read that worked is not a failed one"
    );
    assert_eq!(app.sidebar.request_totals.get(&a), Some(&1));

    // A table that is there one moment and gone the next is how a half-migrated
    // or damaged database reads: the query fails, it does not return nothing.
    {
        let conn = app.storage.conn_lock_for_test().expect("connection");
        conn.execute_batch(
            "ALTER TABLE session_request_history RENAME TO session_request_history_gone",
        )
        .expect("hide the request history");
    }
    app.sidebar.dirty = true;
    refresh_if_dirty(&mut app);
    assert!(
        app.sidebar.requests_unreadable,
        "the row must not read a failed read as a healthy request"
    );

    {
        let conn = app.storage.conn_lock_for_test().expect("connection");
        conn.execute_batch(
            "ALTER TABLE session_request_history_gone RENAME TO session_request_history",
        )
        .expect("restore the request history");
    }
    app.sidebar.dirty = true;
    refresh_if_dirty(&mut app);
    assert!(
        !app.sidebar.requests_unreadable,
        "a read that works again states facts again"
    );
}

#[tokio::test]
async fn test_sessions_sidebar_nests_running_subagents_under_their_parent() {
    use codemason_app_core::sessions_sidebar_state::{SidebarRow, build_rows};
    let (mut app, a, _b) = app_with_sidebar().await;
    codemason_app_core::sessions_sidebar_state::refresh_if_dirty(&mut app);
    let child = running_subagent(&app, &a, "child-1");
    let grandchild = running_subagent(&app, "child-1", "child-2");
    app.active_tasks.push(child);
    app.active_tasks.push(grandchild);

    let rows = build_rows(&app);
    let parent_at = rows
        .iter()
        .position(|r| matches!(r, SidebarRow::Session { id, .. } if *id == a))
        .expect("parent row");
    match (&rows[parent_at + 1], &rows[parent_at + 2]) {
        (
            SidebarRow::SubAgent {
                id: c,
                depth: 1,
                agent,
                task,
                ..
            },
            SidebarRow::SubAgent {
                id: g, depth: 2, ..
            },
        ) => {
            assert_eq!(c, "child-1");
            assert_eq!(g, "child-2");
            assert_eq!(agent, "explore");
            assert_eq!(task, "map the code");
        }
        other => panic!("sub-agents not nested under their parent: {other:?}"),
    }

    // Finished tasks leave the tree.
    app.active_tasks.clear();
    assert!(
        !build_rows(&app)
            .iter()
            .any(|r| matches!(r, SidebarRow::SubAgent { .. }))
    );
}

#[tokio::test]
async fn test_sessions_sidebar_subagent_row_focuses_its_session() {
    use codemason_app_core::sessions_sidebar_state::{SidebarRow, build_rows, click_row};
    let (mut app, a, _b) = app_with_sidebar().await;
    codemason_app_core::sessions_sidebar_state::refresh_if_dirty(&mut app);
    let task = running_subagent(&app, &a, "child-1");
    app.active_tasks.push(task);

    let index = build_rows(&app)
        .iter()
        .position(|r| matches!(r, SidebarRow::SubAgent { .. }))
        .expect("sub-agent row");
    click_row(&mut app, index, false);
    assert_eq!(app.session.session_id.as_deref(), Some("child-1"));

    // Once its task has ended, moving away closes the sub-agent's view
    // instead of parking it.
    app.active_tasks.clear();
    app.switch_to_session(&a).expect("back to the parent");
    assert!(app.background.position("child-1").is_none());
}

#[tokio::test]
async fn test_sessions_sidebar_running_grandchild_outlives_its_finished_parent() {
    use codemason_app_core::sessions_sidebar_state::{SidebarRow, build_rows};
    let (mut app, a, _b) = app_with_sidebar().await;
    codemason_app_core::sessions_sidebar_state::refresh_if_dirty(&mut app);
    let grandchild = running_subagent(&app, "child-1", "child-2");
    let _child = running_subagent(&app, &a, "child-1");
    // The child's task has finished; only the grandchild still runs.
    app.subagent_parents
        .insert("child-1".to_string(), a.clone());
    app.subagent_parents
        .insert("child-2".to_string(), "child-1".to_string());
    app.active_tasks.push(grandchild);

    let rows = build_rows(&app);
    let parent_at = rows
        .iter()
        .position(|r| matches!(r, SidebarRow::Session { id, .. } if *id == a))
        .expect("parent row");
    assert!(
        matches!(&rows[parent_at + 1], SidebarRow::SubAgent { id, depth: 1, .. } if id == "child-2"),
        "the grandchild is not listed under the root session: {rows:?}"
    );
}

/// A session a scheduled job started carries the flag its row draws the clock
/// from, so a scheduled run is told apart from a session the user made; a
/// session the user made carries it clear.
#[tokio::test]
async fn test_sessions_sidebar_flags_a_scheduled_runs_session() {
    use codemason_app_core::sessions_sidebar_state::{SidebarRow, build_rows};
    let (mut app, a, _b) = app_with_sidebar().await;
    let run = "job-run-0001";
    app.storage
        .create_session_with(
            run,
            "/nonexistent/sidebar",
            None,
            codemason_storage::SessionKind::Scheduled,
        )
        .expect("the session of a job");
    codemason_app_core::sessions_sidebar_state::refresh_if_dirty(&mut app);

    let rows = build_rows(&app);
    let flag = |id: &str| {
        rows.iter().find_map(|row| match row {
            SidebarRow::Session {
                id: row_id,
                scheduled,
                ..
            } if row_id == id => Some(*scheduled),
            _ => None,
        })
    };
    assert_eq!(
        flag(run),
        Some(true),
        "a scheduled run's session is marked for its clock"
    );
    assert_eq!(
        flag(&a),
        Some(false),
        "a session the user made is not marked"
    );
}

/// Header keys of the sidebar as currently cached (caller refreshes first).
fn header_keys(app: &App) -> Vec<String> {
    codemason_app_core::sessions_sidebar_state::build_rows(app)
        .into_iter()
        .filter_map(|row| match row {
            codemason_app_core::sessions_sidebar_state::SidebarRow::Header { key, .. } => Some(key),
            _ => None,
        })
        .collect()
}

/// The launch project's leading position and hidden exemption come from the
/// directory codemason was launched in, not the focused session's directory.
#[tokio::test]
async fn test_sessions_sidebar_launch_project_does_not_follow_focus() {
    let mut app = support::make_app();
    app.sidebar.visible = true;
    let a_dir = fixture_dir("launch_order_a");
    std::fs::create_dir_all(a_dir.join(".git")).expect("git marker a");
    let b_dir = fixture_dir("launch_order_b");
    std::fs::create_dir_all(b_dir.join(".git")).expect("git marker b");
    let a_dir = a_dir.canonicalize().expect("canonical a");
    let b_dir = b_dir.canonicalize().expect("canonical b");

    let sa = app
        .session_processor
        .session_manager
        .create_session(a_dir.clone())
        .expect("session a")
        .id;
    let sb = app
        .session_processor
        .session_manager
        .create_session(b_dir.clone())
        .expect("session b")
        .id;
    let pa = app
        .storage
        .get_session(&sa)
        .expect("get a")
        .expect("row a")
        .project_id;
    let pb = app
        .storage
        .get_session(&sb)
        .expect("get b")
        .expect("row b")
        .project_id;
    assert_ne!(pa, pb, "two project directories make two projects");

    // Load the groups once (the refresh derives its own hidden set), then
    // launch in A, focus B, and mark both projects hidden by hand.
    app.launch_root = a_dir.display().to_string();
    app.cwd_path = b_dir.clone();
    app.sidebar.dirty = true;
    codemason_app_core::sessions_sidebar_state::refresh_if_dirty(&mut app);
    app.sidebar.hidden.insert(pa.clone());
    app.sidebar.hidden.insert(pb.clone());
    let hidden_headers = header_keys(&app);
    assert!(
        hidden_headers.contains(&pa),
        "the launch project stays listed while hidden: {hidden_headers:?}"
    );
    assert!(
        !hidden_headers.contains(&pb),
        "a hidden non-launch project stays hidden: {hidden_headers:?}"
    );

    app.sidebar.hidden.clear();
    let ordered = header_keys(&app);
    let ia = ordered.iter().position(|k| k == &pa).expect("a heading");
    let ib = ordered.iter().position(|k| k == &pb).expect("b heading");
    assert!(
        ia < ib,
        "the launch project still leads although focus moved to B: {ordered:?}"
    );
}
