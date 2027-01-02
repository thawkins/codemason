//! Tests for the word-processor frame (`codemason_gui::ribbon`,
//! `codemason_gui::page`): every ribbon command is one the window already
//! has, the frame is drawn on every theme, tabs switch and the ribbon
//! collapses, and a ribbon click runs its command.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::UiCommand;
use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::theme_tokens::{ThemeCatalog, ThemeSelection};
use codemason_gui::Shell;
use codemason_gui::dialogs::about::is_open as about_open;
use codemason_gui::dialogs::cleanup::is_open as cleanup_open;
use codemason_gui::dialogs::dirs::is_open as dirs_open;
use codemason_gui::dialogs::review_it::is_open as review_it_open;
use codemason_gui::dialogs::reviews::is_open as reviews_open;
use codemason_gui::dialogs::spec_create::is_open as spec_create_open;
use codemason_gui::dialogs::spec_implement::is_open as spec_implement_open;
use codemason_gui::dialogs::swarm::is_open as swarm_open;
use codemason_gui::dialogs::template::is_open as template_open;
use codemason_gui::dialogs::websearch::is_open as websearch_open;
use codemason_gui::dialogs::websearch_test::is_open as websearch_test_open;
use codemason_gui::dialogs::wrap_it::is_open as wrap_it_open;
use codemason_gui::icons::Icon;
use codemason_gui::keys::default_keymap;
use codemason_gui::platform::menu::MenuAction;
use codemason_gui::ribbon::{HOME_TAB, QUICK_ACCESS, RibbonAction, RibbonItem, TABS};
use craft_keymap::Platform;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// A running window in theme `theme`: its runtime and harness.
struct Rig {
    runtime: tokio::runtime::Runtime,
    harness: Harness<'static, Shell>,
}

/// A shell with attached sources (so commands run) in theme `theme`.
fn rig(theme: &str) -> Rig {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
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
    Rig { runtime, harness }
}

/// Every ribbon and quick access item.
fn items() -> impl Iterator<Item = &'static RibbonItem> {
    TABS.iter()
        .flat_map(|tab| tab.groups.iter())
        .flat_map(|group| group.items.iter())
        .chain(QUICK_ACCESS.iter())
}

#[test]
fn test_ribbon_commands_are_ones_the_window_has() {
    for item in items() {
        match item.action {
            // A ribbon command runs a backend method through
            // `App::run_ui_command`; no item carries `/<command>` text any
            // more, so a click cannot be queued behind a running turn.
            RibbonAction::Menu(MenuAction::Command(command)) => {
                let _ = command;
            }
            RibbonAction::Menu(
                MenuAction::Key(_)
                | MenuAction::About
                | MenuAction::CodeIndex
                | MenuAction::Swarm
                | MenuAction::Cleanup
                | MenuAction::SpecCreate
                | MenuAction::SpecList
                | MenuAction::SpecImplement
                | MenuAction::ResearchCreate
                | MenuAction::ResearchList
                | MenuAction::ResearchCancel
                | MenuAction::Scheduled
                | MenuAction::Websearch
                | MenuAction::Dirs
                | MenuAction::WebsearchTest
                | MenuAction::Reviews,
            )
            | RibbonAction::Files(_) => {}
        }
    }
    assert_eq!(TABS[HOME_TAB].label, "Home");
    for tab in TABS {
        let mut labels: Vec<_> = tab
            .groups
            .iter()
            .flat_map(|g| g.items.iter().map(|i| i.label))
            .collect();
        let count = labels.len();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), count, "{} repeats a label", tab.label);
    }
}

#[test]
fn test_ribbon_items_carry_a_one_sentence_tooltip() {
    // Only the band's entries draw their tooltip; the title strip's
    // quick-access buttons keep `icon_button`'s label hover.
    let band = TABS
        .iter()
        .flat_map(|tab| tab.groups.iter())
        .flat_map(|group| group.items.iter());
    for item in band {
        let tip = item.tooltip;
        assert!(!tip.is_empty(), "{} has no tooltip", item.label);
        assert!(
            !tip.contains('\n'),
            "{} tooltip spans lines: {tip}",
            item.label
        );
        assert!(
            tip.ends_with('.'),
            "{} tooltip is not a sentence: {tip}",
            item.label
        );
        assert!(
            tip.chars().next().is_some_and(char::is_uppercase),
            "{} tooltip does not start with a capital: {tip}",
            item.label
        );
        let body = &tip[..tip.len() - 1];
        assert!(
            !body.contains(". "),
            "{} tooltip holds more than one sentence: {tip}",
            item.label
        );
        assert_ne!(tip, item.label, "{} tooltip repeats its label", item.label);
    }
}

#[test]
fn test_ribbon_entry_shows_its_tooltip_once_the_pointer_rests() {
    // The tooltip waits for `rested_for_tooltip`'s delay, as the sessions
    // pane's row cards and egui's own tooltips do: crossing an entry flashes
    // nothing, and resting on it shows the tooltip and schedules the frame
    // that draws it.
    let mut rig = rig("codemason-dark");
    let compact = TABS[HOME_TAB]
        .groups
        .iter()
        .flat_map(|g| g.items.iter())
        .find(|i| i.label == "Compact")
        .expect("Compact entry");
    assert!(
        rig.harness.query_by_label(compact.tooltip).is_none(),
        "the tooltip showed before the pointer arrived"
    );
    {
        let node = rig.harness.get_by_label("Compact");
        node.hover();
    }
    // The frame the pointer arrives on and the one after it: the pointer is
    // still travelling and the delay has not run, so nothing is drawn.
    for _ in 0..2 {
        rig.harness.step();
        assert!(
            rig.harness.query_by_label(compact.tooltip).is_none(),
            "a tooltip shown before the pointer rested"
        );
    }
    rig.harness.run_steps(8);
    assert!(
        rig.harness.query_by_label(compact.tooltip).is_some(),
        "resting on Compact did not show its tooltip: {}",
        compact.tooltip
    );
}

#[test]
fn test_ribbon_drawn_on_every_theme() {
    for theme in [
        "codemason-light",
        "codemason-dark",
        "document-light",
        "nord",
    ] {
        let rig = rig(theme);
        rig.harness.get_by_label("Home");
        rig.harness.get_by_label("Compact");
    }
}

#[test]
fn test_ribbon_tabs_switch_and_the_ribbon_collapses() {
    let mut rig = rig("document-light");
    assert!(rig.harness.query_by_label("Theme").is_none());
    rig.harness.get_by_label("View").click();
    rig.harness.run();
    rig.harness.get_by_label("Theme");
    rig.harness.get_by_label("Collapse the ribbon").click();
    rig.harness.run();
    assert!(rig.harness.query_by_label("Theme").is_none());
    rig.harness.get_by_label("Expand the ribbon");
    // A tab click opens a collapsed ribbon on that tab.
    rig.harness.get_by_label("Review").click();
    rig.harness.run();
    rig.harness.get_by_label("Stats");
}

#[test]
fn test_ribbon_view_tab_does_not_duplicate_the_left_column_tabs() {
    // Every left-column panel is its own dock tab, so the ribbon offers no
    // panel toggles: the tabs and their chords are the one place a panel is
    // opened (the ribbon's View tab keeps only Theme).
    let view = TABS
        .iter()
        .find(|tab| tab.label == "View")
        .expect("View tab");
    let labels: Vec<&str> = view
        .groups
        .iter()
        .flat_map(|group| group.items.iter().map(|item| item.label))
        .collect();
    assert_eq!(labels, vec!["Theme"]);
    let mut rig = rig("document-light");
    rig.harness.get_by_label("View").click();
    rig.harness.run();
    for panel in ["Log", "Profile", "Tasks", "Memory", "Auto-fix"] {
        assert!(
            rig.harness
                .query_by_role_and_label(egui::accesskit::Role::Button, panel)
                .is_none(),
            "the View tab still carries a {panel} toggle"
        );
    }
}

#[test]
fn test_ribbon_band_scrolls_when_the_window_is_too_narrow() {
    let mut rig = rig("document-light");
    let width = 520.0;
    rig.harness.set_size(egui::vec2(width, 900.0));
    rig.harness.run();
    let compact = rig.harness.get_by_label("Compact").rect();
    assert!(compact.right() > width, "Compact fits already: {compact:?}");
    // A plain mouse wheel over the band scrolls it sideways.
    rig.harness
        .hover_at(egui::pos2(width / 2.0, compact.center().y));
    rig.harness.run();
    for _ in 0..10 {
        rig.harness.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -100.0),
            modifiers: egui::Modifiers::NONE,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
        });
        rig.harness.run();
    }
    let compact = rig.harness.get_by_label("Compact").rect();
    assert!(
        compact.right() <= width && compact.left() >= 0.0,
        "Compact is still out of view: {compact:?}"
    );
}

/// A fresh, empty scratch directory under the git-ignored `target/temp`.
fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/test_ribbon")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

#[test]
fn test_ribbon_state_file_round_trips_and_defaults() {
    use codemason_gui::ribbon::{RibbonState, load_ribbon, save_ribbon};

    let dir = scratch("round_trip");
    let path = dir.join("gui-ribbon.json");
    // Missing or invalid: expanded, on Home.
    assert_eq!(load_ribbon(&path), RibbonState::default());
    std::fs::write(&path, "not json").expect("write");
    assert_eq!(load_ribbon(&path), RibbonState::default());
    let collapsed = RibbonState {
        collapsed: true,
        ..RibbonState::default()
    };
    save_ribbon(&path, &collapsed).expect("save");
    assert_eq!(load_ribbon(&path), collapsed);
}

#[test]
fn test_ribbon_collapse_is_saved_and_restored() {
    let path = scratch("shell").join("gui-ribbon.json");
    let build = |path: &std::path::Path| {
        let shell = Shell::new(support::make_app()).with_ribbon_file(path.to_path_buf());
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1400.0, 900.0))
            .allow_missing_glyphs()
            .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
        harness.run();
        harness
    };
    let mut first = build(&path);
    first.get_by_label("Collapse the ribbon").click();
    first.run();
    assert!(path.exists(), "collapsing saves the state");
    drop(first);
    // A new window starts collapsed.
    let second = build(&path);
    second.get_by_label("Expand the ribbon");
    assert!(second.query_by_label("Compact").is_none());
}

#[test]
fn test_ribbon_title_strip_shows_the_session_name() {
    let mut rig = rig("codemason-light");
    {
        let runtime = &rig.runtime;
        let app = rig.harness.state_mut().app_mut();
        runtime.block_on(app.execute_slash_command("/session new"));
        runtime.block_on(app.execute_slash_command("/name Release prep"));
    }
    rig.harness.run();
    rig.harness.get_by_label("codemason - Release prep");
}

#[test]
fn test_ribbon_agent_tab_has_provider_and_resume() {
    let agent = TABS
        .iter()
        .find(|tab| tab.label == "Agent")
        .expect("Agent tab");
    let labels = |group: &str| -> Vec<&str> {
        agent
            .groups
            .iter()
            .find(|g| g.label == group)
            .expect("group")
            .items
            .iter()
            .map(|i| i.label)
            .collect()
    };
    let setup = labels("Setup");
    let provider = setup.iter().position(|l| *l == "Provider");
    let model = setup.iter().position(|l| *l == "Model");
    assert!(provider.is_some() && provider < model, "{setup:?}");
    // Wrap it, Review it, Check it then Merge it come after Resume: the five are
    // the tail of the Run group. Review it sits directly after Wrap it, the check
    // directly after the review, and the merge last.
    let run = labels("Run");
    assert_eq!(
        run[run.len() - 5..],
        ["Resume", "Wrap it", "Review it", "Check it", "Merge it"],
        "{run:?}"
    );
    let last = QUICK_ACCESS.last().expect("quick access");
    assert_eq!(last.label, "Resume");
    assert_eq!(
        last.action,
        RibbonAction::Menu(MenuAction::Command(UiCommand::Resume))
    );
}

#[test]
fn test_ribbon_agent_tab_has_addons_group() {
    let agent = TABS
        .iter()
        .find(|tab| tab.label == "Agent")
        .expect("Agent tab");
    let addons = agent
        .groups
        .iter()
        .find(|g| g.label == "Addons")
        .expect("Addons group");
    let items: Vec<(&str, Icon, RibbonAction)> = addons
        .items
        .iter()
        .map(|i| (i.label, i.icon, i.action))
        .collect();
    assert_eq!(
        items,
        [
            (
                "Plugins",
                Icon::Plugins,
                RibbonAction::Menu(MenuAction::Command(UiCommand::Plugins))
            ),
            (
                "Connectors",
                Icon::Connectors,
                RibbonAction::Menu(MenuAction::Command(UiCommand::Connectors))
            ),
            // The entry opens the MCP management dialog, which inspects,
            // enables, disables, removes and adds servers (spec `mcpmanage`
            // FR-001); `/mcp discover` is still reachable from the dialog's
            // Discover tab and as a slash command.
            (
                "MCP Servers",
                Icon::Mcp,
                RibbonAction::Menu(MenuAction::Command(UiCommand::McpServers))
            ),
        ]
    );
}

#[test]
fn test_ribbon_command_keeps_the_unsent_draft() {
    let mut rig = rig("document-light");
    {
        let app = rig.harness.state_mut().app_mut();
        app.session.input = "half-typed prompt".to_string();
        app.session.input_cursor = 4;
    }
    // The quick access Resume: with nothing halted it only reports so, and a
    // toolbar click is not a prompt submission, so the draft stays.
    rig.harness.get_by_label("Resume").click();
    rig.harness.run();
    let app = rig.harness.state().app();
    assert_eq!(app.session.input, "half-typed prompt");
    assert_eq!(app.session.input_cursor, 4);
}

/// A running window with no sources attached, on its first frame.
///
/// A Shell without sources is the state a window has before its runtime is
/// wired: the ribbon is drawn and clickable, but no command can run. Every
/// dialog entry must still open, because opening one only sets egui memory.
fn rig_without_sources() -> Harness<'static, Shell> {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        app.themes = ThemeCatalog::builtin();
        app.theme = ThemeSelection::Named("document-light".to_string());
        app
    };
    let shell = Shell::new(app).with_keymap(default_keymap(Platform::Linux));
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    harness.run();
    harness
}

/// Click the ribbon entry labelled `entry`, reached through `tab`.
fn click_ribbon_entry(harness: &mut Harness<'static, Shell>, tab: &str, entry: &str) {
    harness.get_by_label(tab).click();
    harness.run();
    harness.get_by_label(entry).click();
    harness.run();
}

#[test]
fn test_every_ribbon_dialog_entry_opens_without_sources() {
    // Each entry a click opens a dialog for, with the tab it sits on and the
    // module's own `is_open`.
    let dialogs: [(&str, &str, fn(&egui::Context) -> bool); 12] = [
        ("Config", "Websearch", websearch_open),
        ("Config", "Dirs", dirs_open),
        ("Config", "Websearch test", websearch_test_open),
        ("Help", "About", about_open),
        ("Agent", "Swarm", swarm_open),
        ("Agent", "Wrap it", wrap_it_open),
        ("Agent", "Review it", review_it_open),
        ("Agent", "Reviews", reviews_open),
        ("Agent", "Cleanup", cleanup_open),
        ("Insert", "Template", template_open),
        ("Spec", "Create", spec_create_open),
        ("Spec", "Implement", spec_implement_open),
    ];
    for (tab, entry, is_open) in dialogs {
        let mut harness = rig_without_sources();
        let ctx = harness.ctx.clone();
        assert!(
            !is_open(&ctx),
            "{entry} starts closed, so opening it is what the assertion sees"
        );
        click_ribbon_entry(&mut harness, tab, entry);
        assert!(
            is_open(&ctx),
            "{tab} > {entry} opens its dialog with no sources attached"
        );
    }
}
