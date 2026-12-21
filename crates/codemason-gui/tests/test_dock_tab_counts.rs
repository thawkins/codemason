//! Tests for the counts the left column's dock tab titles carry
//! (`codemason_gui::panels::{context, autofix, tasks, memory}::tab_title`):
//! `Context (42%)`, `Auto-fix (2)`, `Tasks (4)` and `Memory (12)`.
//!
//! The titles are asserted twice: as the strings the pane modules build from
//! an `App`, which pins the arithmetic, and as the labels the drawn dock's tab
//! strip exposes, which pins that the shell actually uses them. Log stays a
//! bare name.
//!
//! Every test drives the whole [`Shell`] frame or a bare `App`; nothing sleeps
//! and nothing is written outside the in-memory store.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::{App, ContextItems, ContextPartitionSnapshot};
use codemason_app_core::context_panel::context_view;
use codemason_gui::Shell;
use codemason_gui::dock_tabs::split_count;
use codemason_gui::keys::default_keymap;
use codemason_gui::panels::autofix::AUTOFIX_LABEL;
use codemason_gui::panels::context::CONTEXT_LABEL;
use codemason_gui::panels::log::LOG_LABEL;
use codemason_gui::panels::memory::MEMORY_LABEL;
use codemason_gui::panels::sessions::SESSIONS_LABEL;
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

/// The labels of the tabs the dock actually drew, in strip order.
fn drawn_tabs(rig: &Rig) -> Vec<String> {
    rig.harness
        .query_all_by_role(Role::Tab)
        .map(|n| n.accesskit_node().label().unwrap_or_default())
        .collect()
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
fn test_context_tab_title_matches_the_panel_header() {
    // One figure, three surfaces: the dock tab, the status bar and the panel
    // header all show the provider-reported count when there is one. The
    // partitions estimate 28.0k of 100.0k and so alone would read 28%, which is
    // what the header used to say while the tab said 31%.
    let mut app = support::make_app();
    app.session.selected_model = None;
    app.session.agent_info.model = None;
    app.session.selected_model_ctx_window = Some(100_000);
    app.session.last_input_tokens = 30_700;

    let snapshot = ContextPartitionSnapshot {
        system_prompt_tokens: 10_000,
        tool_catalog_tokens: 5_000,
        tool_metadata_tokens: 500,
        tool_advertised_count: 0,
        tool_deferred_count: 0,
        tool_loaded_count: 0,
        tool_deferred_tokens: 0,
        history_tokens: 12_500,
        history_message_count: 0,
        memory_message_count: 0,
        skills_tokens: 0,
        memory_tokens: 0,
        agents_md_tokens: 0,
        context_window_tokens: Some(100_000),
        last_input_tokens: 30_700,
        items: ContextItems::default(),
    };
    let view = context_view(&snapshot, 0, 0);
    let estimate = snapshot.total_percent().expect("window advertised");
    assert!(
        (estimate - 28.0).abs() < 1e-9,
        "the estimate alone: {estimate}"
    );
    assert_eq!(
        view.usage_text(),
        "31% used  30.7k / 100.0k",
        "the panel header reads the reported count, rounded"
    );
    assert_eq!(
        codemason_gui::panels::context::context_used_percent(&app),
        Some(31),
        "the status bar and the tab read the same figure"
    );
    assert_eq!(
        codemason_gui::panels::context::tab_title(&app),
        format!("{CONTEXT_LABEL} (31%)")
    );
    let sum: u64 = view.rows.iter().map(|row| row.tokens).sum();
    assert_eq!(sum, 30_700, "the rows add up to the reported total");
}

#[test]
fn test_context_tab_title_matches_the_panel_header_from_the_cached_snapshot() {
    // The panel draws the cached snapshot, which can be a turn behind the live
    // count the tab reads. The effective snapshot overlays the live usage, so
    // both surfaces still report the same figure.
    let mut app = support::make_app();
    known_context_usage(&mut app);
    app.session.context_snapshot_cache = Some(ContextPartitionSnapshot {
        system_prompt_tokens: 10_000,
        tool_catalog_tokens: 5_000,
        tool_metadata_tokens: 500,
        tool_advertised_count: 0,
        tool_deferred_count: 0,
        tool_loaded_count: 0,
        tool_deferred_tokens: 0,
        history_tokens: 12_500,
        history_message_count: 0,
        memory_message_count: 0,
        skills_tokens: 0,
        memory_tokens: 0,
        agents_md_tokens: 0,
        context_window_tokens: Some(200_000),
        last_input_tokens: 56_000,
        items: ContextItems::default(),
    });

    let view = context_view(&app.context_effective_snapshot(), 0, 0);
    assert_eq!(
        view.usage_text(),
        "42% used  84.0k / 200.0k",
        "the cached 56.0k is overlaid with the live 84.0k"
    );
    assert_eq!(
        codemason_gui::panels::context::tab_title(&app),
        format!("{CONTEXT_LABEL} (42%)")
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
fn test_autofix_tab_title_counts_the_paused_requests() {
    // A paused request waits on the user, so it is the one the count most
    // needs to show; it used to be left out and a pane holding only paused
    // requests was titled `(0)`.
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    let id = start_session(&runtime, &mut app);
    app.storage
        .set_session_request(&watched_request(&id, 7))
        .expect("bind");
    app.storage
        .set_session_autofix(&id, true)
        .expect("turn Auto-fix on");
    app.storage
        .set_autofix_paused(&id, true)
        .expect("pause Auto-fix");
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
            .create_memory(content, category, "test", 0.9, &project, "", "", &[])
            .expect("store memory");
    }
    app.memory_cache_dirty = true;
    assert_eq!(
        codemason_gui::panels::memory::tab_title(&mut app),
        format!("{MEMORY_LABEL} (2)")
    );
}

/// The title reports the project total, not the length of the panel's list:
/// the panel draws at most `MEMORY_PANEL_LIMIT` (100) rows, so a project with
/// more memories than that must still show its real count. Below the cap the
/// two numbers agree and this test proves nothing.
#[test]
fn test_memory_tab_title_counts_past_the_panel_cap() {
    let mut app = support::make_app();
    let project = app.cwd_path.display().to_string();
    for n in 0..105 {
        app.storage
            .create_memory(
                &format!("fact {n}"),
                "fact",
                "test",
                0.9,
                &project,
                "",
                "",
                &[],
            )
            .expect("store memory");
    }
    app.memory_cache_dirty = true;
    assert_eq!(
        codemason_gui::panels::memory::tab_title(&mut app),
        format!("{MEMORY_LABEL} (105)"),
        "the title is the project total"
    );
    assert_eq!(
        app.memory_cache_entries.len(),
        100,
        "the panel's list stops at MEMORY_PANEL_LIMIT, so the title cannot be \
         reading it"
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
                "",
                &[],
            )
            .expect("store memory");
        app.sidebar.dirty = true;
        app.session.tasks_cache_dirty = true;
        app.memory_cache_dirty = true;
    });

    // All seven left tabs. Sessions carries a count of its own and is the tab
    // the longer titles are most likely to push into the strip's overflow
    // menu, so it is asserted with the rest.
    let labels = drawn_tabs(&rig);
    for expected in [
        format!("{CONTEXT_LABEL} (42%)"),
        format!("{AUTOFIX_LABEL} (1)"),
        format!("{TASKS_LABEL} (1)"),
        format!("{MEMORY_LABEL} (1)"),
    ] {
        assert!(
            labels.contains(&expected),
            "no `{expected}` tab drawn: {labels:?}"
        );
    }
    let sessions_prefix = format!("{SESSIONS_LABEL} (");
    assert!(
        labels.iter().any(|l| l.starts_with(&sessions_prefix)),
        "no `{sessions_prefix}N)` tab drawn: {labels:?}"
    );

    // Log is named only: it carries no count.
    assert!(
        labels.iter().any(|l| l == LOG_LABEL),
        "no `{LOG_LABEL}` tab drawn: {labels:?}"
    );
    assert!(
        !labels
            .iter()
            .any(|l| l.starts_with(&format!("{LOG_LABEL} ("))),
        "the `{LOG_LABEL}` tab has a count: {labels:?}"
    );
}

/// The tab titles painted in a window `width` points wide with the left column
/// shown, with whether craft-ui cut each.
fn painted_titles(width: f32) -> Vec<(String, bool)> {
    let mut rig = rig(|_, app| {
        app.sidebar.visible = true;
        known_context_usage(app);
    });
    rig.harness.set_size(egui::vec2(width, 900.0));
    rig.harness.run();
    let strip = rig
        .harness
        .get_by_role_and_label(Role::Tab, LOG_LABEL)
        .rect();
    rig.harness
        .output()
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text)
                if strip
                    .y_range()
                    .contains(text.galley.rect.center().y + text.pos.y) =>
            {
                Some((text.galley.job.text.clone(), text.galley.elided))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn test_dock_split_count_separates_a_name_from_its_count() {
    assert_eq!(split_count("Context (42%)"), ("Context", "(42%)"));
    assert_eq!(split_count("Sessions (12)"), ("Sessions", "(12)"));
    assert_eq!(split_count("Log"), ("Log", ""));
}

#[test]
fn test_dock_paints_every_tab_name_and_count_in_a_normal_window() {
    // The titles used to be cut to `Sess...`, `Cont...`, `Auto...` in this
    // window, which hid the counts as well.
    let painted = painted_titles(1400.0);
    for title in [
        "Context\n(42%)",
        "Auto-fix\n(0)",
        "Log\n ",
        "Tasks\n(0)",
        "Memory\n(0)",
    ] {
        assert!(
            painted.contains(&(title.to_string(), false)),
            "{title:?} is not painted whole: {painted:?}"
        );
    }
}

#[test]
fn test_dock_paints_the_titles_on_one_line_when_they_fit() {
    let painted = painted_titles(2400.0);
    for title in ["Context (42%)", "Auto-fix (0)", LOG_LABEL, "Tasks (0)"] {
        assert!(
            painted.contains(&(title.to_string(), false)),
            "{title:?} is not painted whole: {painted:?}"
        );
    }
}

#[test]
fn test_dock_keeps_the_titles_on_one_line_when_the_names_do_not_fit() {
    // craft-ui cuts a title to one line, so a two-line tab beside it would set
    // its name higher than its neighbours'.
    let painted = painted_titles(900.0);
    assert!(
        painted.iter().any(|(_, cut)| *cut),
        "nothing was cut, so the test proves nothing: {painted:?}"
    );
    assert!(
        painted.iter().all(|(text, _)| !text.contains('\n')),
        "{painted:?}"
    );
}

#[test]
fn test_dock_centres_each_count_under_its_name() {
    let mut rig = rig(|_, app| {
        app.sidebar.visible = true;
        known_context_usage(app);
    });
    rig.harness.set_size(egui::vec2(1400.0, 900.0));
    rig.harness.run();
    let mut checked = 0;
    for clipped in &rig.harness.output().shapes {
        let egui::Shape::Text(text) = &clipped.shape else {
            continue;
        };
        if !text.galley.job.text.contains("\n(") {
            continue;
        }
        let [name, count] = &text.galley.rows[..] else {
            panic!("not two lines: {:?}", text.galley.job.text);
        };
        // The painted glyphs, because a row's own rectangle starts at the
        // galley's edge whatever the count's indent.
        let middle = |row: &egui::epaint::text::PlacedRow| {
            let first = row.glyphs.first().expect("a glyph").pos.x;
            let last = row.glyphs.last().expect("a glyph").max_x();
            row.pos.x + f32::midpoint(first, last)
        };
        let off = (middle(name) - middle(count)).abs();
        assert!(off <= 1.0, "{:?} is {off} off", text.galley.job.text);
        checked += 1;
    }
    assert_eq!(checked, 5, "every counted tab has its count under its name");
}
