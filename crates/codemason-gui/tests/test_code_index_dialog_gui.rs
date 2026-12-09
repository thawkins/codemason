//! Tests for the Code Index dialog (`codemason_gui::dialogs::code_index`): the
//! Home tab's `Resources > CodeIndex` opens it, it reports what the index holds
//! and where it lives, it says why it has no figures when there is nothing to
//! report, it colours each value by the state it is in, and Close or Esc
//! dismisses it.

#[path = "support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use codemason_app_core::app::App;
use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::theme_tokens::{ThemeCatalog, ThemeSelection, contrast_ratio};
use codemason_codeindex::CodeIndex;
use codemason_codeindex::types::{CodeIndexConfig, IndexStats};
use codemason_gui::Shell;
use codemason_gui::dialogs::code_index::{
    CLOSE_CODE_INDEX, CODE_INDEX_TITLE, LOCATION_LABEL, Row, State, count, fts_state, fts_warning,
    is_open, report, row_colours,
};
use codemason_gui::icons::Icon;
use codemason_gui::keys::default_keymap;
use codemason_gui::material::list::ListColors;
use codemason_gui::palette::{Palette, TEXT_CONTRAST, rgb, to_rgb};
use codemason_gui::platform::menu::MenuAction;
use codemason_gui::ribbon::{HOME_TAB, RibbonAction, TABS};
use craft_keymap::Platform;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// A path under the workspace's git-ignored `target/temp` scratch tree.
fn scratch(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp")
        .join(name)
}

/// A scratch directory that is a project of its own: a `.git` entry of its own,
/// so `codemason_storage::project_root` stops there rather than walking up to
/// the checkout that contains `target/temp`. Canonical, as the resolved root is.
fn project(name: &str) -> PathBuf {
    let root = scratch(name);
    std::fs::create_dir_all(&root).expect("scratch project");
    std::fs::write(root.join(".git"), "gitdir: elsewhere\n").expect("scratch .git");
    root.canonicalize().expect("canonical scratch project")
}

/// A code index over the scratch tree at `root`, with `file` indexed.
fn indexed(root: &Path, file: &str) -> Arc<CodeIndex> {
    let config = CodeIndexConfig {
        enabled: true,
        project_root: root.to_path_buf(),
        index_dir: root.join(".codemason").join("codeindex"),
        ..CodeIndexConfig::default()
    };
    let index = CodeIndex::open_in_memory(&config).expect("in-memory index");
    index
        .index_file(&root.join(file))
        .expect("index the scratch file");
    Arc::new(index)
}

/// The value of the row named `label` in `rows`.
fn row<'a>(rows: &'a [Row], label: &str) -> &'a str {
    rows.iter().find(|row| row.label == label).map_or_else(
        || panic!("no `{label}` row in {rows:?}"),
        |row| row.value.as_str(),
    )
}

/// The state the row named `label` in `rows` is drawn in.
fn state_of(rows: &[Row], label: &str) -> Option<State> {
    rows.iter()
        .find(|row| row.label == label)
        .map_or_else(|| panic!("no `{label}` row in {rows:?}"), |row| row.state)
}

/// A shell with the Code Index dialog opened from the Home tab's
/// `Resources > CodeIndex`, in theme `theme`.
fn opened(theme: &str, app: App) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = app;
    app.themes = ThemeCatalog::builtin();
    app.theme = ThemeSelection::Named(theme.to_string());
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(64);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    harness.run();
    harness.get_by_label("CodeIndex").click();
    harness.run();
    (runtime, harness)
}

#[test]
fn test_code_index_home_tab_carries_the_resources_group() {
    let home = &TABS[HOME_TAB];
    assert_eq!(home.label, "Home");
    let resources = home
        .groups
        .iter()
        .find(|group| group.label == "Resources")
        .expect("the Home tab has a Resources group");
    assert_eq!(resources.items.len(), 1);
    let item = &resources.items[0];
    assert_eq!(item.label, "CodeIndex");
    assert_eq!(item.icon, Icon::Database);
    assert_eq!(item.action, RibbonAction::Menu(MenuAction::CodeIndex));
}

#[test]
fn test_code_index_report_without_an_index_says_where_it_would_live_and_how() {
    // A session can run in a subdirectory of its checkout, and the index is
    // opened at the checkout's root, so that is the location the dialog reports.
    let root = project("codeindex-dialog-off");
    let session = root.join("src");
    std::fs::create_dir_all(&session).expect("scratch session dir");
    let mut app = support::make_app();
    app.cwd_path = session;
    app.code_index = None;
    app.code_index_enabled = false;
    let report = report(&app);
    assert_eq!(row(&report.rows, "Status"), "Not active");
    // Off on purpose is idle, not an alert: no state colour at all.
    assert_eq!(state_of(&report.rows, "Status"), None);
    assert_eq!(row(&report.rows, "Enabled"), "No");
    assert_eq!(
        report.location,
        root.join(".codemason")
            .join("codeindex")
            .display()
            .to_string()
    );
    let hint = report.hint.expect("a hint");
    assert!(hint.contains("/codeindex on"), "{hint}");
}

#[test]
fn test_code_index_report_says_an_enabled_index_has_not_opened_yet() {
    let mut app = support::make_app();
    app.code_index = None;
    app.code_index_enabled = true;
    let report = report(&app);
    assert_eq!(row(&report.rows, "Status"), "Not active");
    // Enabled and never opened is a step waiting to be taken, not a healthy
    // index and not an idle one, so it is coloured as an alert.
    assert_eq!(state_of(&report.rows, "Status"), Some(State::Attention));
    assert_eq!(row(&report.rows, "Enabled"), "Yes");
    let hint = report.hint.expect("a hint");
    assert!(hint.contains("not open"), "{hint}");
    // An enabled index can stay unopened - a new non-launch project, or an open
    // that failed - and reopening the dialog does not retry it, so the hint
    // names the command that opens or retries it.
    assert!(hint.contains("/codeindex on"), "{hint}");
}

#[test]
fn test_code_index_report_counts_an_indexed_file() {
    let root = scratch("codeindex-dialog-indexed");
    std::fs::create_dir_all(&root).expect("scratch root");
    std::fs::write(
        root.join("thing.rs"),
        "pub fn thing() -> u32 { 42 }\nstruct Thing;\n",
    )
    .expect("scratch source");
    let index = indexed(&root, "thing.rs");
    let mut app = support::make_app();
    app.cwd_path = root.clone();
    app.code_index = Some(index);
    app.code_index_enabled = true;
    let report = report(&app);
    assert_eq!(row(&report.rows, "Status"), "Active");
    assert_eq!(state_of(&report.rows, "Status"), Some(State::Ready));
    assert_eq!(row(&report.rows, "Enabled"), "Yes");
    assert_eq!(row(&report.rows, "Files indexed"), "1");
    // A figure has no state: only a value that says how the index is doing is
    // coloured.
    assert_eq!(state_of(&report.rows, "Files indexed"), None);
    assert_eq!(state_of(&report.rows, "Index size"), None);
    assert!(
        row(&report.rows, "Symbols").parse::<u64>().unwrap_or(0) > 0,
        "{:?}",
        report.rows
    );
    assert!(row(&report.rows, "Index size").ends_with(" B"));
    assert_eq!(row(&report.rows, "Languages"), "rust (1)");
    // No graph build ran, so the row names the command that builds one and
    // asks for it in the alert colour.
    assert_eq!(
        row(&report.rows, "Graph"),
        "Not built - run /codeindex graph build"
    );
    assert_eq!(state_of(&report.rows, "Graph"), Some(State::Attention));
    // The location is the index's own project root, not the launch cwd.
    assert_eq!(
        report.location,
        root.join(".codemason")
            .join("codeindex")
            .display()
            .to_string()
    );
    // A healthy full-text index and no hint about it go together: the figure is
    // left plain.
    assert_eq!(report.hint, None);
    assert_eq!(state_of(&report.rows, "Full-text documents"), None);
}

#[test]
fn test_code_index_report_names_a_reindex_the_status_probe_answered_through() {
    // `full_reindex` parses each chunk without holding the store lock and
    // yields between chunks, so the status probe answers all the way through
    // one: the running reindex still has to be named, not reported as `Active`.
    let root = scratch("codeindex-dialog-reindexing");
    std::fs::create_dir_all(&root).expect("scratch root");
    std::fs::write(root.join("thing.rs"), "pub fn thing() -> u32 { 42 }\n")
        .expect("scratch source");
    let index = indexed(&root, "thing.rs");
    index.set_reindex_progress_for_test(3, 10);
    let mut app = support::make_app();
    app.cwd_path = root.clone();
    app.code_index = Some(index);
    app.code_index_enabled = true;
    let report = report(&app);
    assert_eq!(row(&report.rows, "Status"), "Reindexing (3 of 10 files)");
    // Work underway is the progress colour, not the ready one and not an alert.
    assert_eq!(state_of(&report.rows, "Status"), Some(State::Working));
    // The figures came back, so this is not the busy fallback.
    assert!(
        report.rows.iter().any(|row| row.label == "Files indexed"),
        "{:?}",
        report.rows
    );
}

#[test]
fn test_code_index_report_reads_the_graph_row_from_the_status_probe() {
    // The graph row is drawn from the status the report already read, not from
    // a second graph query: that one aggregates its totals with a dozen COUNTs
    // on every call, and the dialog is drawn on every frame.
    let root = scratch("codeindex-dialog-graph");
    std::fs::create_dir_all(root.join("src")).expect("scratch root");
    std::fs::write(
        root.join("src/main.rs"),
        "fn caller() {\n    callee();\n}\n\nfn callee() {\n    println!(\"hi\");\n}\n",
    )
    .expect("scratch source");
    let index = indexed(&root, "src/main.rs");
    let build = index.build_graph().expect("build the graph");
    assert!(build.edges_total > 0, "the fixture must produce edges");
    let expected = index.graph_status().expect("the graph's own totals");
    let mut app = support::make_app();
    app.cwd_path = root.clone();
    app.code_index = Some(index);
    app.code_index_enabled = true;
    let report = report(&app);
    assert_eq!(
        row(&report.rows, "Graph"),
        format!(
            "{} edges, {} nodes, {} communities",
            count(expected.total_edges),
            count(expected.nodes),
            count(expected.communities)
        )
    );
    // A built graph is ready, and no build is running behind it.
    assert_eq!(state_of(&report.rows, "Graph"), Some(State::Ready));
}

#[test]
fn test_code_index_count_separates_thousands() {
    assert_eq!(count(0), "0");
    assert_eq!(count(999), "999");
    assert_eq!(count(1_000), "1,000");
    assert_eq!(count(1_234_567), "1,234,567");
    assert_eq!(count(u64::MAX), "18,446,744,073,709,551,615");
}

#[test]
fn test_code_index_report_warns_when_the_full_text_index_is_empty() {
    let empty = IndexStats {
        total_symbols: 1200,
        fts_doc_count: 0,
        ..IndexStats::default()
    };
    let warning = fts_warning(&empty).expect("a warning");
    assert!(warning.contains("/codeindex rebuild"), "{warning}");

    let stale = IndexStats {
        total_symbols: 1200,
        fts_doc_count: 100,
        ..IndexStats::default()
    };
    let warning = fts_warning(&stale).expect("a warning");
    assert!(
        warning.contains("100 documents for 1,200 symbols"),
        "{warning}"
    );

    let in_step = IndexStats {
        total_symbols: 1200,
        fts_doc_count: 1200,
        ..IndexStats::default()
    };
    assert_eq!(fts_warning(&in_step), None);
    // An index of nothing has nothing to be out of step with.
    assert_eq!(fts_warning(&IndexStats::default()), None);
}

#[test]
fn test_code_index_full_text_row_is_red_when_empty_and_yellow_when_behind() {
    // Code search cannot work at all on an empty index: that is a failure, and
    // it is drawn as one.
    let empty = IndexStats {
        total_symbols: 1200,
        fts_doc_count: 0,
        ..IndexStats::default()
    };
    assert_eq!(fts_state(&empty), Some(State::Broken));
    // Behind by half or more, search works but finds too little: an alert, not a
    // failure.
    let stale = IndexStats {
        total_symbols: 1200,
        fts_doc_count: 100,
        ..IndexStats::default()
    };
    assert_eq!(fts_state(&stale), Some(State::Attention));
    // Exactly half is in step, as the warning's own threshold has it.
    let half = IndexStats {
        total_symbols: 1200,
        fts_doc_count: 600,
        ..IndexStats::default()
    };
    assert_eq!(fts_state(&half), None);
    // Nothing indexed yet is nothing to colour.
    assert_eq!(fts_state(&IndexStats::default()), None);
}

#[test]
fn test_code_index_state_colours_are_the_window_state_roles() {
    // The vocabulary the whole window uses: green ready, orange working, yellow
    // wanting attention, red broken. A theme that drew any of these in another
    // role's colour would make the dialog read wrongly.
    for name in ThemeCatalog::builtin().names() {
        let tokens = ThemeCatalog::builtin().get(name).expect("listed theme");
        let palette = Palette::from_tokens(&tokens);
        assert_eq!(State::Ready.colour(&palette), palette.success, "{name}");
        assert_eq!(State::Working.colour(&palette), palette.progress, "{name}");
        assert_eq!(State::Attention.colour(&palette), palette.warning, "{name}");
        assert_eq!(State::Broken.colour(&palette), palette.error, "{name}");
    }
}

#[test]
fn test_code_index_dialog_shows_the_report() {
    // A test that asserts on a cwd-derived path pins the cwd rather than
    // inheriting the process's.
    let project = project("codeindex-dialog-window");
    let mut app = support::make_app();
    app.cwd_path = project.clone();
    let (_runtime, harness) = opened("codemason-dark", app);
    assert!(is_open(&harness.ctx));
    // The dialog node and its headline both carry the title.
    assert!(
        harness
            .query_all_by_label(CODE_INDEX_TITLE)
            .next()
            .is_some()
    );
    // A row states its value as its accessible description: the caption is
    // the row's name and the value the second line assistive technology reads.
    // The status bar carries a "Status" label of its own, so the row is the
    // list item among every node with that text.
    let row = harness
        .query_all_by_label("Status")
        .find(|node| node.accesskit_node().role() == egui::Role::ListItem)
        .expect("the report's status row");
    assert_eq!(
        row.accesskit_node().description().as_deref(),
        Some("Not active")
    );
    // The location's caption and the path under it.
    assert!(harness.query_all_by_label(LOCATION_LABEL).next().is_some());
    let location = project.join(".codemason").join("codeindex");
    let location = location.display().to_string();
    assert!(
        harness.query_all_by_label(&location).next().is_some(),
        "the dialog shows {location}"
    );
}

#[test]
fn test_code_index_close_button_dismisses() {
    let (_runtime, mut harness) = opened("codemason-light", support::make_app());
    harness.get_by_label(CLOSE_CODE_INDEX).click();
    harness.run();
    assert!(!is_open(&harness.ctx));
    assert!(
        harness
            .query_all_by_label(CODE_INDEX_TITLE)
            .next()
            .is_none()
    );
}

#[test]
fn test_code_index_esc_dismisses() {
    let (_runtime, mut harness) = opened("codemason-dark", support::make_app());
    harness.event(egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    harness.run();
    assert!(!is_open(&harness.ctx));
}

#[test]
fn test_code_index_row_colours_reach_the_small_text_contrast_floor() {
    // The value is 11-point text on the dialog's own `surface_container_high`
    // fill, so every state a row can be in has to reach the small text floor in
    // every theme, not only in the themes whose roles happen to be bright.
    for name in ThemeCatalog::builtin().names() {
        let tokens = ThemeCatalog::builtin().get(name).expect("listed");
        let palette = Palette::from_tokens(&tokens);
        let surface = rgb(palette.m3.surface_container_high);
        for state in [
            State::Ready,
            State::Working,
            State::Attention,
            State::Broken,
        ] {
            let drawn = row_colours(&palette, Some(state)).variant;
            let ratio = contrast_ratio(to_rgb(drawn), to_rgb(surface));
            assert!(ratio >= TEXT_CONTRAST, "{name} {state:?}: {ratio:.2}");
        }
    }
}

#[test]
fn test_code_index_row_colour_lifts_a_role_too_dim_for_text() {
    // nord's error is a dot colour: on the dialog surface it reaches 2.85:1, so
    // a row that drew the role itself would be hard to read. The row draws a
    // lifted version of it instead, and a row with no state keeps the ordinary
    // supporting role.
    let tokens = ThemeCatalog::builtin().get("nord").expect("nord");
    let palette = Palette::from_tokens(&tokens);
    let surface = rgb(palette.m3.surface_container_high);
    assert!(contrast_ratio(to_rgb(palette.error), to_rgb(surface)) < TEXT_CONTRAST);
    let drawn = row_colours(&palette, Some(State::Broken)).variant;
    assert_ne!(drawn, palette.error);
    assert!(contrast_ratio(to_rgb(drawn), to_rgb(surface)) >= TEXT_CONTRAST);
    assert_eq!(
        row_colours(&palette, None).variant,
        ListColors::normal(&palette).variant
    );
}

#[test]
fn test_code_index_headline_stays_put_while_its_body_scrolls() {
    // Only the body of this dialog scrolls. The headline used to be drawn inside
    // the body's scroller, so reading the bottom of a tall report in a short
    // window carried the dialog's only close button out of view with it, and
    // closing meant scrolling back to the top first.
    let root = project("codeindex-dialog-scroll");
    std::fs::write(
        root.join("thing.rs"),
        "pub fn thing() -> u32 { 42 }\nstruct Thing;\n",
    )
    .expect("scratch source");
    let mut app = support::make_app();
    app.cwd_path = root.clone();
    app.code_index = Some(indexed(&root, "thing.rs"));
    app.code_index_enabled = true;
    let first_row = report(&app).rows[0].label.clone();

    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    app.themes = ThemeCatalog::builtin();
    app.theme = ThemeSelection::Named("document-light".to_string());
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(64);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    // Short enough that the report cannot fit, so its body has to scroll.
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1400.0, 460.0))
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    harness.run();
    harness.get_by_label("CodeIndex").click();
    harness.run();

    let dialog = harness
        .query_all_by_label(CODE_INDEX_TITLE)
        .find(|node| node.accesskit_node().role() == egui::Role::Dialog)
        .expect("the dialog")
        .rect();
    let close_before = harness.get_by_label(CLOSE_CODE_INDEX).rect();
    let first_before = harness
        .query_all_by_label(&first_row)
        .find(|node| node.accesskit_node().role() == egui::Role::ListItem)
        .expect("the report's first row")
        .rect();

    // Scroll the body a few pages down.
    harness.hover_at(dialog.center());
    harness.run_steps(3);
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Page,
        delta: egui::vec2(0.0, -3.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    // The scroll area animates towards its new offset, so run the frames it
    // asks for rather than waiting for a still one.
    harness.run_steps(30);

    let first_after = harness
        .query_all_by_label(&first_row)
        .find(|node| node.accesskit_node().role() == egui::Role::ListItem)
        .map(|node| node.rect());
    assert_ne!(
        first_after,
        Some(first_before),
        "the body did not scroll, so this test would prove nothing"
    );

    // The close button did not move, and is still in the dialog's top.
    let close_after = harness.get_by_label(CLOSE_CODE_INDEX).rect();
    assert!(
        (close_after.top() - close_before.top()).abs() < 0.5,
        "the X scrolled with the body: {close_before:?} -> {close_after:?}"
    );
    assert!(close_after.top() >= dialog.top());
    assert!(
        close_after.bottom() <= dialog.center().y,
        "the X belongs in the dialog's headline: {close_after:?} in {dialog:?}"
    );
}
