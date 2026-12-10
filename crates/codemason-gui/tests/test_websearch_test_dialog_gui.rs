//! The `Config > Test > Websearch test` dialog: the entry that opens it, the
//! read-only card per search engine, and what a card says about an engine that
//! was probed, one that returned an error, one that has no key and one that is
//! switched off.
//!
//! The cards are seeded through [`open_with_results`], the dialog's own entry
//! point for rows that are already known, so no test makes a network request:
//! the live probe is the call `/websearch test` makes, and `app-core`'s
//! `websearch_probe` tests cover the mapping from its reports to these rows. The
//! ribbon path is covered by `test_ribbon.rs`, whose window has no runtime and so
//! cannot probe at all.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::{App, WebsearchEngineProbe};
use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::theme_tokens::{ThemeCatalog, ThemeSelection};
use codemason_gui::Shell;
use codemason_gui::dialogs::websearch_test::{
    self, CLOSE, ENABLED, NO_KEY, NO_RUNTIME, OFF, SWITCHED_OFF, TITLE,
};
use codemason_gui::keys::default_keymap;
use codemason_gui::platform::menu::MenuAction;
use codemason_gui::ribbon::{RibbonAction, TABS};
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// One row, as `codemason_app_core::app::websearch_probe::rows` builds it.
fn row(
    id: &'static str,
    name: &'static str,
    switched_on: bool,
    available: bool,
    result_count: usize,
    error: &str,
) -> WebsearchEngineProbe {
    WebsearchEngineProbe {
        id,
        name,
        blurb: "An engine the dialog describes.",
        switched_on,
        available,
        result_count,
        error: error.to_string(),
    }
}

/// Rows covering every state a card can be in: probed with several results, one
/// result, no results, an engine that refused, one that is on but keyless, and
/// two that are switched off.
fn probe_rows() -> Vec<WebsearchEngineProbe> {
    vec![
        row("openalex", "OpenAlex", true, true, 5, ""),
        row("wikipedia", "Wikipedia", true, true, 1, ""),
        row("langsearch", "LangSearch", false, false, 0, ""),
        row("tavily", "Tavily", true, false, 0, ""),
        row(
            "perplexity",
            "Perplexity",
            true,
            true,
            0,
            "blocked: HTTP 429",
        ),
        row("exa", "Exa", false, false, 0, ""),
        row("serper", "Serper", true, true, 3, ""),
    ]
}

/// A running window on the built-in light theme, with the window frame drawn by
/// egui (no native menu) so the ribbon is what a click reaches.
///
/// The runtime is handed back with the harness: the window's sources hold a
/// handle to it, so it has to outlive the shell.
fn rig_configured(
    configure: impl FnOnce(&mut App),
) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    app.themes = ThemeCatalog::builtin();
    app.theme = ThemeSelection::Named("codemason-light".to_string());
    configure(&mut app);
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
    (runtime, harness)
}

/// A running window with the dialog open on `rows`.
fn rig_open(rows: Vec<WebsearchEngineProbe>) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let (runtime, mut harness) = rig_configured(|_| {});
    let ctx = harness.ctx.clone();
    websearch_test::open_with_results(&ctx, rows);
    harness.run();
    (runtime, harness)
}

#[test]
fn test_config_tab_has_a_test_group_holding_the_websearch_test_entry() {
    let config = TABS
        .iter()
        .find(|tab| tab.label == "Config")
        .expect("the ribbon has a Config tab");
    let test = config
        .groups
        .iter()
        .find(|group| group.label == "Test")
        .expect("the Config tab has a Test group");
    let item = test
        .items
        .iter()
        .find(|item| item.label == "Websearch test")
        .expect("the Test group holds the Websearch test entry");
    assert_eq!(
        item.action,
        RibbonAction::Menu(MenuAction::WebsearchTest),
        "the entry opens the read-only test dialog, not the settings dialog"
    );
    // The settings entry stays where it was, in its own group, so the two never
    // share an accessible name on one tab.
    let setup = config
        .groups
        .iter()
        .find(|group| group.label == "Setup")
        .expect("the Config tab still has its Setup group");
    assert!(
        setup
            .items
            .iter()
            .any(|item| matches!(item.action, RibbonAction::Menu(MenuAction::Websearch))),
        "the editable settings dialog keeps its own entry"
    );
}

#[test]
fn test_a_window_without_a_runtime_says_nothing_was_probed() {
    // A window with no runtime cannot spawn the probe: the dialog still opens
    // and says why it has nothing to show, rather than hanging on a probe that
    // was never started. This is the path a harness (and the ribbon test's
    // sourceless window) takes.
    let (_runtime, mut harness) = rig_configured(|_| {});
    let ctx = harness.ctx.clone();
    assert!(!websearch_test::is_open(&ctx), "the dialog starts closed");
    websearch_test::open(&ctx, None);
    harness.run();
    assert!(
        websearch_test::is_open(&ctx),
        "the dialog is up even with nothing to report"
    );
    // The dialog's own accessible name, so a reader (or a screen reader) is
    // told which window this is before its message is read.
    harness.get_by_role_and_label(Role::Dialog, TITLE);
    harness.get_by_label(NO_RUNTIME);
    assert!(
        harness.query_all_by_label("OpenAlex").next().is_none(),
        "a probe that did not run draws no engine card"
    );
}

#[test]
fn test_every_engine_gets_a_card_with_its_switch_and_its_count() {
    let (_runtime, harness) = rig_open(probe_rows());
    for name in [
        "OpenAlex",
        "Wikipedia",
        "LangSearch",
        "Tavily",
        "Perplexity",
        "Exa",
        "Serper",
    ] {
        harness.get_by_label(name);
    }
    // The probed engines carry the count the probe returned.
    harness.get_by_label("Results: 5 results");
    harness.get_by_label("Results: 1 result");
    harness.get_by_label("Results: 3 results");
    // An engine that returned none still carries its count.
    harness.get_by_label("Results: 0 results");
    assert!(
        harness
            .query_all_by_label("Results: 1 results")
            .next()
            .is_none(),
        "a single result reads in the singular"
    );
}

#[test]
fn test_a_card_says_why_an_engine_was_not_probed() {
    let (_runtime, harness) = rig_open(probe_rows());
    assert_eq!(
        harness.query_all_by_label(SWITCHED_OFF).count(),
        2,
        "LangSearch and Exa are switched off, and each says so"
    );
    harness.get_by_label(NO_KEY);
    // The badge is the reader's switch, not the probe's outcome.
    assert_eq!(
        harness.query_all_by_label(OFF).count(),
        2,
        "LangSearch and Exa are the switched-off engines"
    );
    assert_eq!(
        harness.query_all_by_label(ENABLED).count(),
        5,
        "the other five are left on, Tavily's missing key included"
    );
}

#[test]
fn test_a_card_carries_the_error_the_engine_answered_with() {
    let (_runtime, harness) = rig_open(probe_rows());
    harness.get_by_label("blocked: HTTP 429");
}

#[test]
fn test_the_dialog_offers_nothing_to_edit() {
    let (_runtime, harness) = rig_open(probe_rows());
    // The window's own panels are still in the tree behind the modal, so the
    // reading is taken inside the dialog itself.
    let dialog = harness.get_by_role_and_label(Role::Dialog, TITLE);
    assert_eq!(
        dialog.query_all_by_role(Role::TextInput).count(),
        0,
        "the test dialog is read only: it draws no field to type in"
    );
    assert_eq!(
        dialog.query_all_by_role(Role::CheckBox).count(),
        0,
        "an engine's switch is drawn as a badge, not as a control to change"
    );
    assert_eq!(
        dialog.query_all_by_role(Role::Button).count(),
        2,
        "the dialog offers only its headline's close and Close: nothing writes"
    );
}

#[test]
fn test_close_button_dismisses_the_dialog() {
    let (_runtime, mut harness) = rig_open(probe_rows());
    let ctx = harness.ctx.clone();
    // One button is named Close: the action row's. The headline's X is named
    // apart, so the two are told apart here as a screen reader tells them.
    harness.get_by_role_and_label(Role::Button, CLOSE).click();
    harness.run();
    assert!(
        !websearch_test::is_open(&ctx),
        "Close leaves the dialog, so the reader returns to the transcript"
    );
}
