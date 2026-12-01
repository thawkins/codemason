//! Tests for the counts the left column's dock tab titles carry
//! (`codemason_gui::panels::{context, autofix, tasks, memory}::tab_title`):
//! `Context (42%)`, `Auto-fix (2)`, `Tasks (4)` and `Memory (12)`.
//!
//! The titles are asserted twice: as the strings the pane modules build from
//! an `App`, which pins the arithmetic, and as the labels the drawn dock's tab
//! strip exposes, which pins that the shell actually uses them. Log and
//! Profile stay bare names.
//!
//! Every test drives the whole [`Shell`] frame or a bare `App`; nothing sleeps
//! and nothing is written outside the in-memory store.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::App;
use codemason_gui::Shell;
use codemason_gui::keys::default_keymap;
use codemason_gui::panels::autofix::AUTOFIX_LABEL;
use codemason_gui::panels::context::CONTEXT_LABEL;
use codemason_gui::panels::log::LOG_LABEL;
use codemason_gui::panels::memory::MEMORY_LABEL;
use codemason_gui::panels::profile::PROFILE_LABEL;
use codemason_gui::panels::tasks::TASKS_LABEL;
use codemason_storage::SessionRequest;
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// A running window: the runtime the App's async work needs, and the harness
/// over the shell.
struct Rig {
    _runtime: tokio::runtime::Runtime,
    harness: Harness<'static, Shell>,
}

/// A shell over an App `configure` prepared, with sources attached.
fn rig(configure: impl FnOnce(&tokio::runtime::Runtime, &mut App)) -> Rig {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    configure(&runtime, &mut app);
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = codemason_app_core::log_channel::tui_log_channel(64);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    // The core draws glyphs (status icons, box drawing) that egui's bundled
    // fonts lack; these tests are about the tab titles, so they may draw as
    // tofu.
    let harness = Harness::builder()
        .with_size(egui::vec2(1600.0, 900.0))
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    let mut rig = Rig {
        _runtime: runtime,
        harness,
    };
    rig.harness.run();
    rig
}

/// Start a stored session so the App has a primary session id.
fn start_session(runtime: &tokio::runtime::Runtime, app: &mut App) -> String {
    runtime.block_on(app.execute_slash_command("/session list"));
    app.session.session_id.clone().expect("session")
}

/// Whether a tab with `label` is drawn.
fn tab(rig: &Rig, label: &str) -> bool {
    rig.harness
        .query_by_role_and_label(Role::Tab, label)
        .is_some()
}

/// Give the App a known context window and a last request that used 42% of it.
fn known_context_usage(app: &mut App) {
    // The provider registry has no entry for a made-up model, so the window
    // falls back to the cached one recorded when a model was selected.
    app.session.selected_model = None;
    app.session.agent_info.model = None;
    app.session.selected_model_ctx_window = Some(200_000);
    app.session.last_input_tokens = 84_000;
}

/// A bound, open pull request with Auto-fix on for `session_id`.
fn watched_request(session_id: &str, number: u64) -> SessionRequest {
    SessionRequest {
        session_id: session_id.to_string(),
        forge: "github".to_string(),
        host: "github.com".to_string(),
        repo: "acme/app".to_string(),
        number,
        title: format!("Fix {number}"),
        web_url: format!("https://github.com/acme/app/pull/{number}"),
        head_branch: format!("fix/{number}"),
        state: "open".to_string(),
    }
}

#[test]
fn test_context_tab_title_shows_the_percent_used() {
    let mut app = support::make_app();
    known_context_usage(&mut app);
    assert_eq!(
        codemason_gui::panels::context::tab_title(&app),
        format!("{CONTEXT_LABEL} (42%)")
    );
}

#[test]
fn test_context_tab_title_is_bare_without_a_known_window() {
    let mut app = support::make_app();
    app.session.selected_model = None;
    app.session.agent_info.model = None;
    app.session.selected_model_ctx_window = None;
    app.session.last_input_tokens = 84_000;
    assert_eq!(
        codemason_gui::panels::context::tab_title(&app),
        CONTEXT_LABEL,
        "no advertised window means no percentage to show"
    );
}

#[test]
fn test_context_tab_title_is_bare_before_the_first_request() {
    let mut app = support::make_app();
    known_context_usage(&mut app);
    app.session.last_input_tokens = 0;
    assert_eq!(
        codemason_gui::panels::context::tab_title(&app),
        CONTEXT_LABEL,
        "nothing has been sent yet, so nothing is used yet"
    );
}

#[test]
fn test_autofix_tab_title_counts_the_watched_requests() {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    let id = start_session(&runtime, &mut app);
    // A binding is not watched until Auto-fix is on for it.
    app.storage
        .set_session_request(&watched_request(&id, 7))
        .expect("bind");
    app.sidebar.dirty = true;
    assert_eq!(
        codemason_gui::panels::autofix::tab_title(&mut app),
        format!("{AUTOFIX_LABEL} (0)"),
        "Auto-fix off is not watched"
    );

    app.storage
        .set_session_autofix(&id, true)
        .expect("turn Auto-fix on");
    app.sidebar.dirty = true;
    assert_eq!(
        codemason_gui::panels::autofix::tab_title(&mut app),
        format!("{AUTOFIX_LABEL} (1)")
    );
}

#[test]
fn test_tasks_tab_title_counts_the_tasks() {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    let id = start_session(&runtime, &mut app);
    assert_eq!(
        codemason_gui::panels::tasks::tab_title(&mut app),
        format!("{TASKS_LABEL} (0)")
    );

    for (task, status) in [
        ("t-1", "pending"),
        ("t-2", "in_progress"),
        ("t-3", "completed"),
    ] {
        app.storage
            .create_task_simple(task, &id, "Write the parser", status, "")
            .expect("create task");
    }
    app.session.tasks_cache_dirty = true;
    assert_eq!(
        codemason_gui::panels::tasks::tab_title(&mut app),
        format!("{TASKS_LABEL} (3)")
    );
}

#[test]
fn test_memory_tab_title_counts_the_memories() {
    let mut app = support::make_app();
    assert_eq!(
        codemason_gui::panels::memory::tab_title(&mut app),
        format!("{MEMORY_LABEL} (0)")
    );

    let project = app.cwd_path.display().to_string();
    for (content, category) in [("prefers tabs", "preference"), ("uses nextest", "fact")] {
        app.storage
            .create_memory(content, category, "test", 0.9, &project, "", &[])
            .expect("store memory");
    }
    app.memory_cache_dirty = true;
    assert_eq!(
        codemason_gui::panels::memory::tab_title(&mut app),
        format!("{MEMORY_LABEL} (2)")
    );
}

#[test]
fn test_dock_draws_the_counted_tab_titles() {
    let rig = rig(|rt, app| {
        known_context_usage(app);
        let id = start_session(rt, app);
        app.storage
            .set_session_request(&watched_request(&id, 7))
            .expect("bind");
        app.storage
            .set_session_autofix(&id, true)
            .expect("turn Auto-fix on");
        app.storage
            .create_task_simple("t-1", &id, "Write the parser", "pending", "")
            .expect("create task");
        app.storage
            .create_memory(
                "prefers tabs",
                "preference",
                "test",
                0.9,
                &app.cwd_path.display().to_string(),
                "",
                &[],
            )
            .expect("store memory");
        app.sidebar.dirty = true;
        app.session.tasks_cache_dirty = true;
        app.memory_cache_dirty = true;
    });

    assert!(tab(&rig, &format!("{CONTEXT_LABEL} (42%)")));
    assert!(tab(&rig, &format!("{AUTOFIX_LABEL} (1)")));
    assert!(tab(&rig, &format!("{TASKS_LABEL} (1)")));
    let labels: Vec<String> = rig
        .harness
        .query_all_by_role(Role::Tab)
        .map(|n| n.accesskit_node().label().unwrap_or_default())
        .collect();
    assert!(
        tab(&rig, &format!("{MEMORY_LABEL} (1)")),
        "tabs drawn: {labels:?}"
    );

    // Log and Profile are named only: they carry no count.
    assert!(tab(&rig, LOG_LABEL));
    assert!(tab(&rig, PROFILE_LABEL));
    assert!(
        rig.harness
            .query_by_label_contains(&format!("{LOG_LABEL} ("))
            .is_none(),
        "the log tab has no count"
    );
    assert!(
        rig.harness
            .query_by_label_contains(&format!("{PROFILE_LABEL} ("))
            .is_none(),
        "the profile tab has no count"
    );
}
