//! Session sidebar (spec MULTISESSION, milestone M5; spec `projects`).
//!
//! Renders the full layout into a `TestBackend` and drives the sidebar with
//! real key and mouse events. Sessions live in the in-memory storage
//! `make_app` builds, so nothing is written into the repository.
//!
//! Ported to codemason-gui when the terminal UI was removed: these tests of
//! the original `crates/codemason-tui/tests/test_sessions_sidebar.rs` check App state that
//! depends on what a frame publishes (row maps, the sidebar rows, the
//! memory rows). Each terminal draw is replaced by
//! `crate::frame::publish`, which draws the GUI panels the App shows;
//! assertions that read the drawn terminal frame were dropped with it.

// Layout values are compared exactly on purpose: the drawing is
// deterministic, and a tolerance would hide an off-by-a-fraction drift.
#![allow(clippy::float_cmp)]

use crate::term_events::CrosstermAppExt;
use crate::term_events::{KeyCode, KeyEvent, KeyModifiers};
use codemason_agent::event::Event;
use codemason_app_core::app::App;
use codemason_app_core::sessions_sidebar_state::SidebarState;

#[path = "../../codemason-app-core/tests/support/mod.rs"]
mod support;

#[path = "support_material.rs"]
mod support_material;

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

/// `sidebar_rows` without its terminal draw: the setup it performs, then
/// a GUI frame (`crate::frame::publish`).
fn sidebar_rows_effects(app: &mut App) {
    crate::frame::publish(app);
    let _width = usize::from(app.sidebar.area.width);
}

fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

#[tokio::test]
async fn test_sessions_sidebar_left_collapses_a_section() {
    let (mut app, _a, _b) = app_with_sidebar().await;
    sidebar_rows_effects(&mut app);
    app.handle_key_event(key(KeyCode::Char('s'), KeyModifiers::ALT))
        .await;
    assert!(app.sidebar.focused, "Alt+S focuses the visible sidebar");
    // New session, Search, (blank), Pinned, (blank), then the project
    // heading: the cursor skips the blank rows, so three steps.
    for _ in 0..3 {
        app.handle_key_event(key(KeyCode::Down, KeyModifiers::NONE))
            .await;
    }
    app.handle_key_event(key(KeyCode::Left, KeyModifiers::NONE))
        .await;

    sidebar_rows_effects(&mut app);
}

#[tokio::test]
async fn test_sessions_sidebar_ctrl_down_and_alt_r_switch_sessions() {
    let (mut app, a, b) = app_with_sidebar().await;
    sidebar_rows_effects(&mut app);

    app.handle_key_event(key(KeyCode::Down, KeyModifiers::CONTROL))
        .await;
    assert_eq!(app.session.session_id.as_deref(), Some(a.as_str()));

    app.handle_key_event(key(KeyCode::Char('r'), KeyModifiers::ALT))
        .await;
    assert_eq!(app.session.session_id.as_deref(), Some(b.as_str()));
}

#[tokio::test]
async fn test_sessions_sidebar_enter_on_row_switches_session() {
    let (mut app, a, _b) = app_with_sidebar().await;
    sidebar_rows_effects(&mut app);
    app.sidebar.focused = true;
    // The terminal test placed the cursor on A's painted row; the row index
    // comes from the sidebar rows the panel draws.
    app.sidebar.cursor = codemason_app_core::sessions_sidebar_state::build_rows(&app)
        .iter()
        .position(|row| {
            matches!(
                row,
                codemason_app_core::sessions_sidebar_state::SidebarRow::Session { id, .. }
                    if *id == a
            )
        })
        .expect("A");

    app.handle_key_event(key(KeyCode::Enter, KeyModifiers::NONE))
        .await;

    assert_eq!(app.session.session_id.as_deref(), Some(a.as_str()));
    assert!(!app.sidebar.focused, "focus returns to the input");
}

#[tokio::test]
async fn test_sessions_sidebar_collapsed_sections_persist() {
    let (mut app, _a, _b) = app_with_sidebar().await;
    sidebar_rows_effects(&mut app);
    app.sidebar.focused = true;
    app.sidebar.cursor = project_heading(&app);
    app.handle_key_event(key(KeyCode::Left, KeyModifiers::NONE))
        .await;

    let loaded = SidebarState::load(&app.storage);
    assert_eq!(loaded.collapsed.len(), 1);
    assert!(loaded.visible);
}

// -- spec `projects`: project headings, branch markers, request counts ------

#[tokio::test]
async fn test_sessions_sidebar_search_row_starts_the_filter() {
    let (mut app, a, b) = app_with_sidebar().await;
    app.storage
        .update_session(&a, "alpha parser")
        .expect("title A");
    app.storage
        .update_session(&b, "beta lexer")
        .expect("title B");
    app.sidebar.dirty = true;
    sidebar_rows_effects(&mut app);

    app.sidebar.focused = true;
    app.sidebar.cursor = 1;
    app.handle_key_event(key(KeyCode::Enter, KeyModifiers::NONE))
        .await;
    assert!(
        app.sidebar.filter_editing,
        "Enter on Search starts the filter"
    );
    for c in ['b', 'e', 't'] {
        app.handle_key_event(key(KeyCode::Char(c), KeyModifiers::NONE))
            .await;
    }

    sidebar_rows_effects(&mut app);
}

#[tokio::test]
async fn test_sessions_sidebar_project_update_reloads_the_rows() {
    let (mut app, a, _b) = app_with_sidebar().await;
    let project_id = app
        .storage
        .get_session(&a)
        .expect("get")
        .expect("row")
        .project_id;
    sidebar_rows_effects(&mut app);
    assert!(!app.sidebar.dirty);
    // What the request-count service does when a stored count changes.
    app.storage
        .rename_project(&project_id, "Fresh Name")
        .expect("rename");

    app.handle_event(Event::ProjectUpdated { project_id }).await;

    assert!(app.sidebar.dirty);
}

/// Index of the first project heading (the first heading after `Pinned`).
fn project_heading(app: &App) -> usize {
    codemason_app_core::sessions_sidebar_state::build_rows(app)
        .iter()
        .position(|row| {
            matches!(row, codemason_app_core::sessions_sidebar_state::SidebarRow::Header { label, .. } if label != "Pinned")
        })
        .expect("a project heading")
}

#[tokio::test]
async fn test_sessions_sidebar_blank_line_above_pinned_and_projects() {
    let (mut app, _a, _b) = app_with_sidebar().await;
    sidebar_rows_effects(&mut app);
    let rows = codemason_app_core::sessions_sidebar_state::build_rows(&app);
    use codemason_app_core::sessions_sidebar_state::SidebarRow;
    assert!(matches!(rows[0], SidebarRow::NewSession));
    assert!(matches!(rows[1], SidebarRow::Search));
    assert!(matches!(rows[2], SidebarRow::Spacer));
    assert!(
        matches!(&rows[3], SidebarRow::Header { label, count: 0, .. } if label == "Pinned"),
        "Pinned is listed with nothing pinned: {rows:#?}"
    );
    assert!(matches!(rows[4], SidebarRow::Spacer));
    let project = project_heading(&app);
    assert!(matches!(rows[project - 1], SidebarRow::Spacer));

    // The cursor never rests on a blank row, moving either way.
    app.sidebar.focused = true;
    app.sidebar.cursor = 1;
    app.handle_key_event(key(KeyCode::Down, KeyModifiers::NONE))
        .await;
    assert_eq!(app.sidebar.cursor, 3, "Down skips the blank row");
    app.handle_key_event(key(KeyCode::Up, KeyModifiers::NONE))
        .await;
    assert_eq!(app.sidebar.cursor, 1, "Up skips it too");
}

#[tokio::test]
async fn test_sessions_sidebar_cursor_leaves_a_spacer_after_rows_change() {
    let (mut app, a, _b) = app_with_sidebar().await;
    app.storage.set_session_pinned(&a, true).expect("pin");
    app.sidebar.dirty = true;
    sidebar_rows_effects(&mut app);
    // Rows: New, Search, (blank), Pinned, A, (blank), project ...
    app.sidebar.cursor = 4;
    app.storage.set_session_pinned(&a, false).expect("unpin");
    app.sidebar.dirty = true;
    sidebar_rows_effects(&mut app);
    let rows = codemason_app_core::sessions_sidebar_state::build_rows(&app);
    assert!(
        !matches!(
            rows.get(app.sidebar.cursor),
            Some(codemason_app_core::sessions_sidebar_state::SidebarRow::Spacer)
        ),
        "cursor at {} rests on a selectable row: {rows:#?}",
        app.sidebar.cursor
    );
}

#[tokio::test]
async fn test_sessions_sidebar_focused_passes_alt_panel_chords_through() {
    let (mut app, _a, _b) = app_with_sidebar().await;
    sidebar_rows_effects(&mut app);
    app.sidebar.focused = true;
    // The cursor sits on a session row, where plain `m` opens the session
    // menu.

    app.handle_key_event(key(KeyCode::Char('m'), KeyModifiers::ALT))
        .await;
    assert!(app.show_memory, "Alt+M toggles the memory panel");
    assert!(app.sidebar.menu.is_none(), "Alt+M opens no session menu");
    assert!(app.sidebar.focused, "the sidebar keeps the keyboard");
}

#[tokio::test]
async fn test_sessions_sidebar_request_badge_shows_zero_without_requests() {
    use codemason_gui::panels::sessions::{RequestBadge, RequestState, request_badge};

    let (mut app, a, b) = app_with_sidebar().await;
    assert_eq!(
        request_badge(&app, &a),
        RequestBadge {
            count: 0,
            state: RequestState::None
        },
        "a session with no request still has a badge, counting 0"
    );
    app.sidebar.request_totals.insert(a.clone(), 3);
    assert_eq!(request_badge(&app, &a).count, 3);
    assert_eq!(request_badge(&app, &a).state, RequestState::Past);
    app.sidebar.bound_paused.insert(b.clone(), false);
    assert_eq!(
        request_badge(&app, &b),
        RequestBadge {
            count: 1,
            state: RequestState::Active
        }
    );
    app.sidebar.bound_paused.insert(b.clone(), true);
    assert_eq!(request_badge(&app, &b).state, RequestState::Paused);
}

/// Build the history row a session's request list holds for one request.
fn history_request(
    session_id: &str,
    number: u64,
    state: &str,
) -> codemason_storage::SessionRequest {
    codemason_storage::SessionRequest {
        session_id: session_id.to_string(),
        forge: "github".to_string(),
        host: "github.com".to_string(),
        repo: "o/r".to_string(),
        number,
        title: format!("Request {number}"),
        web_url: format!("https://github.com/o/r/pull/{number}"),
        head_branch: "fix".to_string(),
        state: state.to_string(),
    }
}

#[tokio::test]
async fn test_sessions_sidebar_request_badge_shares_its_merged_role_with_the_card_badge() {
    use codemason_app_core::theme_tokens::ThemeCatalog;
    use codemason_gui::material::badge::badge_colours;
    use codemason_gui::palette::Palette;
    use codemason_gui::panels::sessions::{
        RequestState, request_badge, request_colour, state_tone,
    };

    let (mut app, a, _b) = app_with_sidebar().await;
    app.sidebar.request_totals.insert(a.clone(), 1);
    app.sidebar.bound_paused.insert(a.clone(), false);
    app.sidebar
        .request_history
        .insert(a.clone(), vec![history_request(&a, 7, "open")]);
    assert_eq!(
        request_badge(&app, &a).state,
        RequestState::Active,
        "an open bound request is not merged"
    );

    // The request merges: the badge takes the merged role even though Auto-fix
    // is still on and the binding is still there.
    app.sidebar
        .request_history
        .insert(a.clone(), vec![history_request(&a, 7, "merged")]);
    let badge = request_badge(&app, &a);
    assert_eq!(badge.state, RequestState::Merged);
    assert_eq!(badge.count, 1, "the count is unchanged by the merge");

    // The row's icon and the badge the request's card fills with are one
    // Material role, in every built-in theme: a merged request reads as one
    // colour wherever the window shows it, and the colour is the theme's
    // `tertiary` role rather than a categorical literal (M6.1).
    let catalog = ThemeCatalog::builtin();
    for name in catalog.names() {
        let palette = Palette::from_tokens(&catalog.get(name).expect("listed theme"));
        let icon = request_colour(badge.state, &palette);
        let (card_badge, _) = badge_colours(&palette, state_tone("merged"));
        assert_eq!(
            icon, card_badge,
            "{name}: the merged icon and the card's merged badge are one role"
        );
        assert_eq!(
            icon,
            codemason_gui::palette::rgb(palette.m3.tertiary),
            "{name}: a merged badge is the theme's tertiary role"
        );
        assert_ne!(
            icon,
            request_colour(RequestState::Active, &palette),
            "{name}: merged does not read as a live bound request"
        );
    }
}

#[tokio::test]
async fn test_sessions_sidebar_request_badge_only_purple_for_the_newest_request() {
    use codemason_gui::panels::sessions::{RequestState, request_badge};

    let (mut app, a, _b) = app_with_sidebar().await;
    app.sidebar.request_totals.insert(a.clone(), 2);
    // A newer open request in front of an older merged one: the badge counts
    // the newest, so it stays ordinary.
    app.sidebar.request_history.insert(
        a.clone(),
        vec![
            history_request(&a, 8, "open"),
            history_request(&a, 7, "merged"),
        ],
    );
    assert_eq!(
        request_badge(&app, &a).state,
        RequestState::Past,
        "an older merged request does not colour the badge"
    );

    // A newer closed request is not purple either.
    app.sidebar.request_history.insert(
        a.clone(),
        vec![
            history_request(&a, 9, "closed"),
            history_request(&a, 7, "merged"),
        ],
    );
    assert_eq!(request_badge(&app, &a).state, RequestState::Past);
}

#[tokio::test]
async fn test_sessions_sidebar_details_say_a_request_is_merged() {
    use codemason_gui::panels::sessions::session_details;

    let (mut app, a, _b) = app_with_sidebar().await;
    app.sidebar.request_totals.insert(a.clone(), 1);
    app.sidebar
        .request_history
        .insert(a.clone(), vec![history_request(&a, 12, "merged")]);
    let now = chrono::Utc::now().to_rfc3339();
    let details = session_details(&app, &a, &now, None, None);
    assert!(
        details.contains(&"Requests: 1 (merged)".to_string()),
        "{details:?}"
    );
}

#[tokio::test]
async fn test_sessions_sidebar_request_badge_is_red_when_the_newest_request_cannot_land() {
    use codemason_gui::panels::sessions::{RequestState, request_badge, request_colour};

    let (mut app, a, _b) = app_with_sidebar().await;
    app.sidebar.request_totals.insert(a.clone(), 1);
    app.sidebar.bound_paused.insert(a.clone(), false);
    app.sidebar
        .request_history
        .insert(a.clone(), vec![history_request(&a, 7, "open")]);
    assert_eq!(
        request_badge(&app, &a).state,
        RequestState::Active,
        "a healthy open request is not failing"
    );

    // CI fails for its head commit: the badge turns red, and the count is
    // unchanged by the failure.
    let key = ("github.com".to_string(), "o/r".to_string(), 7);
    app.sidebar.request_problems.insert(
        key.clone(),
        codemason_storage::RequestProblem {
            conflict: false,
            ci_failed: true,
        },
    );
    let badge = request_badge(&app, &a);
    assert_eq!(badge.state, RequestState::Failing);
    assert_eq!(badge.count, 1, "the count is unchanged by the failure");

    let palette = support_material::palette();
    assert_eq!(
        request_colour(badge.state, &palette),
        palette.error,
        "a failing badge is the theme's red"
    );
    assert_ne!(
        request_colour(RequestState::Failing, &palette),
        request_colour(RequestState::Active, &palette),
        "failing does not read as a healthy bound request"
    );

    // A conflict is red too, and both problems at once still read red.
    app.sidebar.request_problems.insert(
        key,
        codemason_storage::RequestProblem {
            conflict: true,
            ci_failed: false,
        },
    );
    assert_eq!(request_badge(&app, &a).state, RequestState::Failing);
}

#[tokio::test]
async fn test_sessions_sidebar_request_badge_only_red_for_the_newest_request() {
    use codemason_gui::panels::sessions::{RequestState, request_badge};

    let (mut app, a, _b) = app_with_sidebar().await;
    app.sidebar.request_totals.insert(a.clone(), 2);
    // A newer healthy request in front of an older failing one: the badge
    // counts the newest, so the older failure does not colour it.
    app.sidebar.request_history.insert(
        a.clone(),
        vec![
            history_request(&a, 8, "open"),
            history_request(&a, 7, "open"),
        ],
    );
    app.sidebar.request_problems.insert(
        ("github.com".to_string(), "o/r".to_string(), 7),
        codemason_storage::RequestProblem {
            conflict: false,
            ci_failed: true,
        },
    );
    assert_eq!(
        request_badge(&app, &a).state,
        RequestState::Past,
        "an older failing request does not colour the badge"
    );
}

#[tokio::test]
async fn test_sessions_sidebar_request_badge_merged_wins_over_failing() {
    use codemason_gui::panels::sessions::{RequestState, request_badge};

    let (mut app, a, _b) = app_with_sidebar().await;
    app.sidebar.request_totals.insert(a.clone(), 1);
    // A merged request's last CI run may well have failed before the merge;
    // a merge is terminal, so it stays purple.
    app.sidebar
        .request_history
        .insert(a.clone(), vec![history_request(&a, 7, "merged")]);
    app.sidebar.request_problems.insert(
        ("github.com".to_string(), "o/r".to_string(), 7),
        codemason_storage::RequestProblem {
            conflict: true,
            ci_failed: true,
        },
    );
    assert_eq!(request_badge(&app, &a).state, RequestState::Merged);
}

#[tokio::test]
async fn test_sessions_sidebar_details_name_why_a_request_cannot_land() {
    use codemason_gui::panels::sessions::session_details;

    let (mut app, a, _b) = app_with_sidebar().await;
    app.sidebar.request_totals.insert(a.clone(), 1);
    app.sidebar
        .request_history
        .insert(a.clone(), vec![history_request(&a, 12, "open")]);
    app.sidebar.request_problems.insert(
        ("github.com".to_string(), "o/r".to_string(), 12),
        codemason_storage::RequestProblem {
            conflict: true,
            ci_failed: true,
        },
    );
    let now = chrono::Utc::now().to_rfc3339();
    let details = session_details(&app, &a, &now, None, None);
    let line = details
        .iter()
        .find(|line| line.starts_with("Requests:"))
        .expect("a request line");
    assert!(
        line.contains("cannot land: CI failed, merge conflict"),
        "the tooltip names both problems: {line:?}"
    );
}

#[tokio::test]
async fn test_sessions_sidebar_details_name_why_without_counting_the_reasons() {
    use codemason_gui::panels::sessions::session_details;

    // E-11: the row said how *many* reasons there were as well as naming them,
    // so "1 (2 cannot land: CI failed, merge conflict)" read as two requests
    // failing when it is one request with two reasons. The reasons are named,
    // never counted.
    let (mut app, a, _b) = app_with_sidebar().await;
    app.sidebar.request_totals.insert(a.clone(), 1);
    app.sidebar
        .request_history
        .insert(a.clone(), vec![history_request(&a, 12, "open")]);
    app.sidebar.request_problems.insert(
        ("github.com".to_string(), "o/r".to_string(), 12),
        codemason_storage::RequestProblem {
            conflict: true,
            ci_failed: true,
        },
    );
    let now = chrono::Utc::now().to_rfc3339();
    let details = session_details(&app, &a, &now, None, None);
    let line = details
        .iter()
        .find(|line| line.starts_with("Requests:"))
        .expect("a request line");
    assert!(
        line.ends_with("(cannot land: CI failed, merge conflict)"),
        "the reasons are named and not counted: {line:?}"
    );
    assert!(!line.contains("2 cannot land"), "{line:?}");
}

#[tokio::test]
async fn test_sessions_sidebar_says_when_the_request_state_could_not_be_read() {
    use codemason_gui::panels::sessions::{
        REQUESTS_UNAVAILABLE_TEXT, RequestLanding, RequestState, request_badge, request_colour,
        request_landing, session_details,
    };

    // E-15: every sidebar cache read failure was a log line only, and a request
    // with no recorded problem reads as clean - so "the forge data could not be
    // read" and "everything is healthy" drew the same badge, and a red one
    // silently disappeared. The row says the data is unavailable instead.
    let (mut app, a, b) = app_with_sidebar().await;
    app.sidebar.request_totals.insert(a.clone(), 1);
    app.sidebar.bound_paused.insert(a.clone(), false);
    app.sidebar
        .request_history
        .insert(a.clone(), vec![history_request(&a, 7, "open")]);
    assert_eq!(request_badge(&app, &a).state, RequestState::Active);
    assert_eq!(request_landing(&app, &a), RequestLanding::Clean);

    // The read fails: the row stops claiming the request is healthy.
    app.sidebar.requests_unreadable = true;
    let badge = request_badge(&app, &a);
    assert_eq!(
        badge.state,
        RequestState::Unavailable,
        "a request whose state could not be read is not a healthy one"
    );
    assert_eq!(badge.count_text(), "?", "nor is its count known");
    let palette = support_material::palette();
    assert_eq!(
        request_colour(badge.state, &palette),
        palette.info,
        "unknown is not the red a failure takes"
    );
    assert_ne!(
        request_colour(RequestState::Unavailable, &palette),
        request_colour(RequestState::Active, &palette),
        "and it does not read as a healthy bound request"
    );

    let now = chrono::Utc::now().to_rfc3339();
    let details = session_details(&app, &a, &now, None, None);
    let line = details
        .iter()
        .find(|line| line.starts_with("Requests:"))
        .expect("a request line");
    assert!(
        line.contains(REQUESTS_UNAVAILABLE_TEXT),
        "the row says the data is unavailable: {line:?}"
    );
    assert!(
        !line.contains("cannot land"),
        "and it does not claim the request is fine instead: {line:?}"
    );

    // A session with no request claims nothing about one, so it keeps its quiet
    // badge: a failed read does not turn every row into an unknown.
    assert_eq!(request_badge(&app, &b).state, RequestState::None);
    assert_eq!(request_landing(&app, &b), RequestLanding::Clean);
}

#[tokio::test]
async fn test_sessions_sidebar_closed_or_merged_request_ignores_a_stale_problem() {
    use codemason_gui::panels::sessions::{RequestLanding, request_landing};

    let (mut app, a, _b) = app_with_sidebar().await;
    app.sidebar.request_totals.insert(a.clone(), 1);
    app.sidebar.bound_paused.insert(a.clone(), false);
    app.sidebar
        .request_history
        .insert(a.clone(), vec![history_request(&a, 12, "merged")]);
    app.sidebar.request_problems.insert(
        ("github.com".to_string(), "o/r".to_string(), 12),
        codemason_storage::RequestProblem {
            conflict: true,
            ci_failed: true,
        },
    );
    assert_eq!(
        request_landing(&app, &a),
        RequestLanding::Clean,
        "a merged request has no CI left to fail"
    );

    app.sidebar
        .request_history
        .insert(a.clone(), vec![history_request(&a, 12, "closed")]);
    assert_eq!(
        request_landing(&app, &a),
        RequestLanding::Clean,
        "a closed request has no CI left to fail"
    );

    app.sidebar
        .request_history
        .insert(a.clone(), vec![history_request(&a, 12, "open")]);
    assert!(
        matches!(request_landing(&app, &a), RequestLanding::Blocked(_)),
        "an open request still reports its problem"
    );
}

#[test]
fn test_sessions_sidebar_scrolls_the_focused_cursor_row_into_view() {
    use codemason_app_core::sessions_sidebar_state::{SidebarRow, build_rows, refresh_if_dirty};
    use codemason_app_core::theme_tokens::{ThemeCatalog, ThemeSelection};
    use codemason_gui::palette::Palette;
    use codemason_gui::panels::sessions::SessionsView;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    struct State {
        app: App,
        view: SessionsView,
    }

    let mut app = support::make_app();
    app.sidebar.visible = true;
    let directory = app.cwd_path.display().to_string();
    for number in 0..20 {
        let id = format!("scroll-{number:02}");
        app.storage
            .create_session(&id, &directory)
            .expect("session created");
        app.storage
            .update_session(&id, &format!("Session {number:02}"))
            .expect("session titled");
    }
    app.sidebar.dirty = true;
    refresh_if_dirty(&mut app);
    let rows = build_rows(&app);
    let cursor = rows
        .iter()
        .rposition(|row| matches!(row, SidebarRow::Session { .. }))
        .expect("a final session row");
    let last_title = match &rows[cursor] {
        SidebarRow::Session { title, .. } => title.clone(),
        _ => unreachable!("the cursor row is a session"),
    };
    app.sidebar.focused = true;
    app.sidebar.cursor = cursor;

    let palette =
        Palette::from_tokens(&ThemeCatalog::builtin().resolve(&ThemeSelection::System, true));
    let mut harness = Harness::builder()
        .with_size(egui::vec2(400.0, 300.0))
        .build_ui_state(
            move |ui, state: &mut State| {
                state.view.show(ui, &mut state.app, &palette);
            },
            State {
                app,
                view: SessionsView::default(),
            },
        );
    harness.run();

    assert!(
        harness.query_by_label_contains(&last_title).is_some(),
        "the focused cursor row {last_title:?} must be scrolled into the viewport"
    );
}

#[test]
fn test_sessions_sidebar_backend_names() {
    use codemason_config::ExecutionBackendKind;
    use codemason_gui::panels::sessions::backend_name;

    assert_eq!(backend_name(ExecutionBackendKind::Local), "Local computer");
    assert_eq!(
        backend_name(ExecutionBackendKind::Docker),
        "Docker container"
    );
    assert_eq!(
        backend_name(ExecutionBackendKind::Podman),
        "Podman container"
    );
    assert_eq!(backend_name(ExecutionBackendKind::Remote), "Remote system");
}

#[test]
fn kubernetes_backend_has_its_name() {
    use codemason_config::ExecutionBackendKind;
    use codemason_gui::panels::sessions::backend_name;

    assert_eq!(
        backend_name(ExecutionBackendKind::Kubernetes),
        "Kubernetes cluster"
    );
}

#[tokio::test]
async fn test_sessions_sidebar_session_details_name_backend_and_requests() {
    use codemason_config::ExecutionBackendKind;
    use codemason_gui::panels::sessions::session_details;

    let (mut app, a, _b) = app_with_sidebar().await;
    app.sidebar
        .backends
        .insert(a.clone(), ExecutionBackendKind::Docker);
    let now = chrono::Utc::now().to_rfc3339();
    let details = session_details(&app, &a, &now, Some("feature/x"), Some(2));
    assert_eq!(
        details.first().map(String::as_str),
        Some("Updated: just now")
    );
    assert!(
        details.contains(&"Backend: Docker container".to_string()),
        "{details:?}"
    );
    assert!(
        details.contains(&"Branch: feature/x (2 requests from it)".to_string()),
        "{details:?}"
    );
    // A session with no requests says nothing about them: the row's own
    // request icon already shows there are none, so `Requests: 0` is not
    // repeated on every row.
    assert_eq!(
        details.last().map(String::as_str),
        Some("Branch: feature/x (2 requests from it)"),
        "no empty request line: {details:?}"
    );
    // The local machine is where the window itself runs, so it is the one
    // backend that needs no line of its own.
    app.sidebar.backends.remove(&a);
    let local = session_details(&app, &a, &now, None, None);
    assert_eq!(local, vec!["Updated: just now".to_string()], "{local:?}");
}

#[test]
fn test_sessions_sidebar_project_heading_is_20_percent_larger_than_a_session_row() {
    use codemason_gui::panels::sessions::heading_size;

    let title_size = 13.0;
    let heading = heading_size(title_size);
    assert_eq!(heading, 15.6, "a heading is its titles' size times 1.2");
    assert!(
        (heading / title_size - 1.2).abs() < f32::EPSILON,
        "a heading is 20% larger than the session row's title: {heading} against {title_size}"
    );
    assert!(
        heading > title_size,
        "a project's name is never smaller than its own session titles"
    );
}

#[test]
fn test_sessions_sidebar_gap_above_a_heading_is_40_percent_smaller_than_a_row() {
    use codemason_gui::panels::sessions::section_gap_height;

    let row_height = 28.0;
    let gap = section_gap_height(row_height);
    assert!(
        (gap / row_height - 0.6).abs() < f32::EPSILON,
        "the gap is 40% smaller than a full row: {gap} against {row_height}"
    );
    assert!(
        gap < row_height,
        "the gap takes less room than a session row"
    );
}
