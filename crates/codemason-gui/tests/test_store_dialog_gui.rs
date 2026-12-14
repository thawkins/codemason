//! Tests for the wide three-pane Plugin Store dialog
//! (`codemason_gui::dialogs::stores`): its size rule, the result rows and
//! the details pane, the per-row Install, the Codex | Claude switcher, the
//! footer's Refresh (with its refreshing and failure notes) and the status
//! states.
//!
//! Each test draws `show_plugin_store` over an App with a filled
//! `PluginStoreBrowser` in an egui_kittest harness, and collects the key
//! presses the dialog queues for `App::handle_key` (`take_keys`), so an
//! install is observed as a routed Enter without installing anything.

use std::sync::Arc;

use codemason_app_core::app::{App, PluginStoreBrowser, StoreCacheKey, StorePane};
use codemason_app_core::input_event::{Key, KeyInput};
use codemason_gui::dialogs::stores::frame::{RAIL_WIDTH, dialog_size};
use codemason_gui::dialogs::stores::snapshot::StoreSnapshot;
use codemason_gui::dialogs::stores::{
    CATEGORIES_LABEL, CLEAR, DETAILS_LABEL, INSTALL, MARKETPLACES_LABEL, PLUGIN_STORE_TITLE,
    REFRESH, REFRESH_FAILED, REFRESHING, RESULTS_LABEL, RETRY, UNINSTALL, show_plugin_store,
};
use codemason_gui::dialogs::take_keys;
use codemason_plugins::{
    FetchLimits, StoreEndpoint, StoreEntry, StoreError, StoreIndex, StoreIndexFetcher, StoreKind,
};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

#[path = "../../codemason-app-core/tests/support/mod.rs"]
mod support;

#[path = "support_material.rs"]
#[allow(dead_code)] // Only its harness builder is used here.
mod support_material;

/// A fetcher that stays busy for longer than any assertion, so a started
/// fetch is still in flight when the test checks for it.
struct StalledFetcher;

impl StoreIndexFetcher for StalledFetcher {
    fn fetch_index(
        &self,
        _kind: StoreKind,
        _endpoint: &StoreEndpoint,
        _limits: &FetchLimits,
    ) -> Result<StoreIndex, StoreError> {
        std::thread::sleep(std::time::Duration::from_secs(2));
        Err(StoreError::Network {
            detail: "stalled".to_string(),
        })
    }
}

/// What the harness drives: the App and the keys the dialog queued.
struct Rig {
    app: App,
    keys: Vec<KeyInput>,
}

/// A store entry `id` with version `version`, marketplace `acme` and `tags`.
fn entry(id: &str, version: &str, tags: &[&str]) -> StoreEntry {
    StoreEntry {
        id: id.to_string(),
        name: id.to_string(),
        version: version.to_string(),
        source: format!("https://example.org/{id}.zip"),
        description: format!("{id} description"),
        dialect: None,
        tags: tags.iter().map(|t| (*t).to_string()).collect(),
        homepage: Some(format!("https://example.org/{id}/home")),
        marketplace: "acme".to_string(),
        category: None,
    }
}

/// An App with the Codex store open over `entries`; fetches stall.
fn app_with(runtime: &tokio::runtime::Runtime, entries: Vec<StoreEntry>) -> App {
    let _enter = runtime.enter();
    let mut app = support::make_app();
    app.set_plugin_store_fetcher(Arc::new(StalledFetcher));
    let mut browser = PluginStoreBrowser::new(StoreKind::Codex, "", false);
    browser.set_entries(entries);
    app.plugin_store = Some(browser);
    app
}

/// Three plain entries.
fn three() -> Vec<StoreEntry> {
    vec![
        entry("alpha", "1.0.0", &[]),
        entry("bravo", "2.0.0", &[]),
        entry("charlie", "3.0.0", &[]),
    ]
}

/// A harness of `size` drawing the plugin store over `app`.
///
/// The frames run in the shell's order: `dialogs::prepare` resolves the presses
/// that arrived before this frame's keys against the fields drawn last frame, the
/// router delivers the typing, `dialogs::apply_deferred_caret_presses` resolves
/// the presses that arrived after it, and only then does the dialog draw. So a
/// click puts the caret on the character it hit before the keys that follow it
/// are routed, while typing that precedes a click in the same frame keeps the
/// caret it was typed at.
fn rig(size: egui::Vec2, app: App) -> Harness<'static, Rig> {
    let mut harness = support_material::builder().with_size(size).build_ui_state(
        |ui, rig: &mut Rig| {
            codemason_gui::dialogs::prepare(ui.ctx(), &mut rig.app);
            // The router's stand-in for this dialog's search field: the frame's
            // typing reaches the App's query exactly as `App::handle_key` delivers
            // it (`Key::Char` calls the same `plugin_store_push_char`).
            let typed: String = ui.ctx().input(|input| {
                input
                    .events
                    .iter()
                    .filter_map(|event| match event {
                        egui::Event::Text(text) => Some(text.clone()),
                        _ => None,
                    })
                    .collect()
            });
            for c in typed.chars() {
                rig.app.plugin_store_push_char(c);
            }
            codemason_gui::dialogs::apply_deferred_caret_presses(ui.ctx(), &mut rig.app);
            show_plugin_store(ui.ctx(), &mut rig.app);
            rig.keys.extend(take_keys(ui.ctx()));
        },
        Rig {
            app,
            keys: Vec::new(),
        },
    );
    harness.run();
    harness
}

/// Drop `harness` and stop `runtime` without waiting for the stalled
/// fetch a test started.
fn finish(runtime: tokio::runtime::Runtime, harness: Harness<'static, Rig>) {
    drop(harness);
    runtime.shutdown_background();
}

/// The window the tests draw in unless they say otherwise.
const WIDE: egui::Vec2 = egui::vec2(1400.0, 900.0);

/// The dialog's rect.
fn dialog_rect(harness: &Harness<'static, Rig>) -> egui::Rect {
    harness
        .get_by_role_and_label(Role::Dialog, PLUGIN_STORE_TITLE)
        .rect()
}

/// The result list's rect.
fn list_rect(harness: &Harness<'static, Rig>) -> egui::Rect {
    harness
        .get_by_role_and_label(Role::List, RESULTS_LABEL)
        .rect()
}

/// The in-flight generation of the Codex plugin slot.
fn codex_in_flight(app: &App) -> Option<u64> {
    app.store_cache
        .lock()
        .expect("store cache")
        .plugin(StoreKind::Codex)
        .in_flight
}

#[test]
fn test_store_dialog_plugin_dialog_is_wide() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let harness = rig(WIDE, app_with(&rt, three()));
    let dialog = dialog_rect(&harness);
    assert!(dialog.width() >= 960.0, "dialog {dialog:?}");
    let expected = WIDE.x * 0.85;
    assert!(
        (dialog.width() - expected).abs() < 2.0,
        "dialog width {} is about 85% of {}",
        dialog.width(),
        WIDE.x
    );
    // The rail, the list and the details sit side by side inside it.
    let rail = harness
        .get_by_role_and_label(Role::List, CATEGORIES_LABEL)
        .rect();
    let list = list_rect(&harness);
    let details = harness
        .get_by_role_and_label(Role::Group, DETAILS_LABEL)
        .rect();
    for pane in [rail, list, details] {
        assert!(
            dialog.expand(0.5).contains_rect(pane),
            "{pane:?} in {dialog:?}"
        );
    }
    assert!(rail.right() <= list.left() && list.right() <= details.left());
}

#[test]
fn test_store_dialog_small_window_clamps() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let small = egui::vec2(800.0, 500.0);
    let harness = rig(small, app_with(&rt, three()));
    let dialog = dialog_rect(&harness);
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, small).expand(0.5);
    assert!(
        window.contains_rect(dialog),
        "dialog {dialog:?} in {small:?}"
    );
    // The size rule asks for the whole window; the dialog keeps the usual
    // margin inside it (80 pt: its padding and a gap).
    assert!((dialog.width() - 720.0).abs() < 1.0, "dialog {dialog:?}");
    assert!((dialog.height() - 420.0).abs() < 1.0, "dialog {dialog:?}");
}

#[test]
fn test_store_dialog_keeps_a_usable_list_at_the_minimum_window() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    // The smallest window the GUI opens (window::MIN_SIZE).
    let small = egui::vec2(640.0, 420.0);
    let harness = rig(small, app_with(&rt, three()));
    let dialog = dialog_rect(&harness);
    let rail = harness
        .get_by_role_and_label(Role::List, CATEGORIES_LABEL)
        .rect();
    let list = list_rect(&harness);
    // The rail and the details pane are capped to a share of a narrow body,
    // so the result list keeps width instead of collapsing between them.
    assert!(
        list.width() >= 120.0,
        "at {small:?} the result list collapses to {} points: {list:?}",
        list.width()
    );
    assert!(
        rail.right() <= list.left(),
        "the rail {rail:?} overlaps the list {list:?}"
    );
    assert!(
        list.right() <= dialog.max.x + 1.0,
        "the list {list:?} runs past the dialog {dialog:?}"
    );
    finish(rt, harness);
}

#[test]
fn test_store_dialog_size_rule() {
    assert_eq!(
        dialog_size(egui::vec2(800.0, 500.0)),
        egui::vec2(800.0, 500.0)
    );
    assert_eq!(
        dialog_size(egui::vec2(1000.0, 700.0)),
        egui::vec2(960.0, 600.0)
    );
    assert_eq!(
        dialog_size(egui::vec2(2000.0, 1000.0)),
        egui::vec2(1700.0, 850.0)
    );
}

#[test]
fn test_store_dialog_row_shows_version_and_marketplace() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let mut entries = three();
    entries.push(entry("delta", "", &[]));
    let app = app_with(&rt, entries);
    let snap = StoreSnapshot::plugin(app.plugin_store.as_ref().expect("open"));
    assert_eq!(snap.rows[1].subtitle, "2.0.0 - acme");
    assert_eq!(snap.rows[3].subtitle, "acme", "a blank version is left out");
    let harness = rig(WIDE, app);
    let list = list_rect(&harness);
    assert!(
        harness
            .get_all_by_label("2.0.0 - acme")
            .any(|node| list.contains_rect(node.rect())),
        "row two shows its version and marketplace"
    );
}

#[test]
fn test_store_dialog_details_show_homepage_and_source() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let harness = rig(WIDE, app_with(&rt, three()));
    harness.get_by_role_and_label(Role::Button, "https://example.org/alpha/home");
    harness.get_by_label("https://example.org/alpha.zip");
    // The highlighted row is the selected list item for screen readers.
    let selected = |name: &str| {
        harness
            .get_by_role_and_label(Role::ListItem, name)
            .accesskit_node()
            .is_selected()
    };
    assert_eq!(selected("alpha"), Some(true));
    assert_ne!(selected("bravo"), Some(true));
}

#[test]
fn test_store_dialog_row_install_installs_that_row() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let mut harness = rig(WIDE, app_with(&rt, three()));
    let list = list_rect(&harness);
    let mut installs: Vec<egui::Rect> = harness
        .get_all_by_role_and_label(Role::Button, INSTALL)
        .map(|node| node.rect())
        .filter(|rect| list.contains(rect.center()))
        .collect();
    installs.sort_by(|a, b| a.top().total_cmp(&b.top()));
    assert_eq!(installs.len(), 3, "one Install per row");
    let target = installs[2].center();
    harness
        .get_all_by_role_and_label(Role::Button, INSTALL)
        .find(|node| node.rect().center() == target)
        .expect("row two's Install")
        .click();
    harness.run();
    let browser = harness.state().app.plugin_store.as_ref().expect("open");
    assert_eq!(browser.cursor, 2);
    assert_eq!(browser.focus, StorePane::Results);
    assert!(
        harness.state().keys.iter().any(|k| k.key == Key::Enter),
        "an Enter was routed: {:?}",
        harness.state().keys
    );
}

#[test]
fn test_store_dialog_installed_row_uninstall_removes_it_directly() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let mut app = app_with(&rt, three());
    if let Some(browser) = app.plugin_store.as_mut() {
        browser.set_installed(std::iter::once("bravo".to_string()).collect());
    }
    let mut harness = rig(WIDE, app);
    let list = list_rect(&harness);
    let in_list = |label: &str, harness: &Harness<'static, Rig>| -> usize {
        harness
            .get_all_by_role_and_label(Role::Button, label)
            .filter(|node| list.contains(node.rect().center()))
            .count()
    };
    assert_eq!(in_list(INSTALL, &harness), 2, "Install on the two others");
    assert_eq!(in_list(UNINSTALL, &harness), 1, "Uninstall on bravo");
    harness
        .get_all_by_role_and_label(Role::Button, UNINSTALL)
        .find(|node| list.contains(node.rect().center()))
        .expect("bravo's Uninstall")
        .click();
    harness.run();
    let browser = harness.state().app.plugin_store.as_ref().expect("open");
    assert_eq!(browser.cursor, 1);
    // The removal ran the backend directly. The dialogs have no slash-command
    // queue (removed in car Z2), so no `/<command>` line can wait behind a
    // running turn.
    assert!(harness.state().keys.is_empty(), "no Enter was routed");
    // The backend ran: the footer holds a settled outcome, not the
    // "uninstalling..." marker the queued path left behind. (This store's
    // entries are synthetic, so the removal itself is refused; the real
    // end-to-end removal is `codemason_app_core`'s `test_store_uninstall`.)
    assert_ne!(
        browser.last_install.as_deref(),
        Some("uninstalling bravo..."),
        "the click drove the removal instead of queueing it"
    );
    // The details pane follows the highlight onto the installed row.
    assert_eq!(
        harness
            .get_all_by_role_and_label(Role::Button, UNINSTALL)
            .count(),
        2,
        "the row's and the details pane's Uninstall"
    );
    finish(rt, harness);
}

#[test]
fn test_store_dialog_draws_only_rows_in_view_and_follows_the_highlight() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let entries: Vec<StoreEntry> = (0..200)
        .map(|i| entry(&format!("plugin-{i:03}"), "1.0.0", &[]))
        .collect();
    let mut harness = rig(WIDE, app_with(&rt, entries));
    let list = list_rect(&harness);
    let drawn = harness
        .get_all_by_role_and_label(Role::Button, INSTALL)
        .filter(|node| list.intersects(node.rect()))
        .count();
    assert!(drawn < 30, "only the rows in view are drawn, got {drawn}");
    if let Some(browser) = harness.state_mut().app.plugin_store.as_mut() {
        browser.cursor = 150;
    }
    harness.run();
    let rows: Vec<egui::Rect> = harness
        .query_all_by_label("plugin-150")
        .map(|node| node.rect())
        .collect();
    assert!(
        rows.iter().any(|row| list.contains(row.center())),
        "the highlighted row is scrolled into view: {rows:?} in {list:?}"
    );
    finish(rt, harness);
}

#[test]
fn test_store_dialog_rail_splits_in_half_and_scrolls_each_section() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let entries: Vec<StoreEntry> = (0..60)
        .map(|i| StoreEntry {
            category: Some(format!("cat-{i:02}")),
            ..entry(&format!("plugin-{i:02}"), "1.0.0", &[])
        })
        .collect();
    let harness = rig(WIDE, app_with(&rt, entries));
    let categories = harness
        .get_by_role_and_label(Role::List, CATEGORIES_LABEL)
        .rect();
    let marketplaces = harness
        .get_by_role_and_label(Role::List, MARKETPLACES_LABEL)
        .rect();
    assert!(
        (categories.width() - RAIL_WIDTH).abs() < 1.0,
        "rail width {} is {RAIL_WIDTH}",
        categories.width()
    );
    assert!(
        (marketplaces.min.y - categories.max.y).abs() < 1.0,
        "marketplaces {marketplaces:?} start where categories {categories:?} end"
    );
    assert!(
        (marketplaces.height() - categories.height()).abs() < 1.0,
        "marketplaces take half the rail: {marketplaces:?} vs {categories:?}"
    );
    // Sixty categories overflow their half; the last is scrolled out of
    // view rather than pushing the marketplaces down.
    let first = harness.get_by_label("cat-00 (1)").rect();
    assert!(
        categories.contains(first.center()),
        "{first:?} in {categories:?}"
    );
    let last = harness.query_by_label("cat-59 (1)").map(|node| node.rect());
    assert!(
        last.is_none_or(|rect| !categories.contains(rect.center())),
        "the last category {last:?} scrolls inside {categories:?}"
    );
    finish(rt, harness);
}

#[test]
fn test_store_dialog_switcher_changes_kind() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let mut harness = rig(WIDE, app_with(&rt, three()));
    {
        let _enter = rt.enter();
        harness
            .get_by_role_and_label(Role::RadioButton, "Claude")
            .click();
        // The Claude store loads, and its progress bar keeps repainting.
        harness.run_steps(2);
    }
    let kind = harness.state().app.plugin_store.as_ref().map(|b| b.kind);
    assert_eq!(kind, Some(StoreKind::Claude));
    finish(rt, harness);
}

#[test]
fn test_store_dialog_refresh_button_starts_fetch() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let mut harness = rig(WIDE, app_with(&rt, three()));
    assert_eq!(codex_in_flight(&harness.state().app), None);
    {
        let _enter = rt.enter();
        harness.get_by_role_and_label(Role::Button, REFRESH).click();
        harness.run();
    }
    assert!(codex_in_flight(&harness.state().app).is_some());
    finish(rt, harness);
}

#[test]
fn test_store_dialog_long_row_does_not_overflow() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let mut long = entry("longest", "1.0.0", &["t1", "t2", "t3", "t4", "t5", "t6"]);
    long.description = "word ".repeat(60);
    let harness = rig(WIDE, app_with(&rt, vec![long]));
    let list = list_rect(&harness);
    let row = harness
        .get_by_role_and_label(Role::ListItem, "longest")
        .rect();
    assert!(
        row.width() <= list.width() + 0.5,
        "row {row:?} in list {list:?}"
    );
    let in_row = |label: &str| {
        harness
            .query_all_by_label(label)
            .any(|node| row.intersects(node.rect()))
    };
    for tag in ["t1", "t2", "t3"] {
        assert!(in_row(tag), "{tag} is drawn in the row");
    }
    for tag in ["t4", "t5", "t6"] {
        assert!(!in_row(tag), "{tag} is not drawn in the row");
    }
}

#[test]
fn test_store_dialog_no_matches_disables_install() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let mut app = app_with(&rt, three());
    if let Some(browser) = app.plugin_store.as_mut() {
        browser.set_query("zzz".to_string());
    }
    let harness = rig(WIDE, app);
    harness.get_by_label("No matches");
    assert!(
        harness
            .get_by_role_and_label(Role::Button, INSTALL)
            .accesskit_node()
            .is_disabled()
    );
}

#[test]
fn test_store_dialog_failed_state_has_retry() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let mut app = app_with(&rt, Vec::new());
    if let Some(browser) = app.plugin_store.as_mut() {
        browser.set_failed("network down".to_string());
    }
    let mut harness = rig(WIDE, app);
    harness.get_by_label("network down");
    {
        let _enter = rt.enter();
        harness.get_by_role_and_label(Role::Button, RETRY).click();
        harness.run();
    }
    assert!(codex_in_flight(&harness.state().app).is_some());
    finish(rt, harness);
}

/// An App whose Codex cache slot holds `entries` and whose Codex store is
/// opened from that cache (no fetch starts: the slot is `Ready`).
fn cached_app(runtime: &tokio::runtime::Runtime, entries: Vec<StoreEntry>) -> App {
    let _enter = runtime.enter();
    let mut app = support::make_app();
    app.set_plugin_store_fetcher(Arc::new(StalledFetcher));
    {
        let mut cache = app.store_cache.lock().expect("store cache");
        let generation = cache.begin(StoreCacheKey::Plugins(StoreKind::Codex));
        cache.fill_plugins(
            StoreKind::Codex,
            generation,
            entries,
            0,
            Vec::new(),
            Vec::new(),
        );
    }
    app.open_plugin_store(StoreKind::Codex, "", false);
    app
}

#[test]
fn test_store_dialog_retry_shows_loading_while_in_flight() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let mut app = {
        let _enter = rt.enter();
        support::make_app()
    };
    app.set_plugin_store_fetcher(Arc::new(StalledFetcher));
    {
        let key = StoreCacheKey::Plugins(StoreKind::Codex);
        let mut cache = app.store_cache.lock().expect("store cache");
        let generation = cache.begin(key);
        cache.fail(key, generation, "network down".to_string());
    }
    // Opened outside the runtime, the retry-on-open cannot start, so the
    // failure shows.
    app.open_plugin_store(StoreKind::Codex, "", false);
    let mut harness = rig(WIDE, app);
    harness.get_by_label("network down");
    {
        let _enter = rt.enter();
        harness.get_by_role_and_label(Role::Button, RETRY).click();
        // The loading state's progress bar keeps repainting, so step rather
        // than wait for the UI to settle.
        harness.run_steps(2);
    }
    assert!(codex_in_flight(&harness.state().app).is_some());
    harness.get_by_label("Loading the store index...");
    assert!(harness.query_by_label("network down").is_none());
    finish(rt, harness);
}

#[test]
fn test_store_dialog_refresh_shows_refreshing_note() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let mut harness = rig(WIDE, cached_app(&rt, three()));
    assert!(harness.query_by_label(REFRESHING).is_none());
    {
        let _enter = rt.enter();
        harness.get_by_role_and_label(Role::Button, REFRESH).click();
        harness.run();
    }
    harness.get_by_label(REFRESHING);
    harness.get_by_role_and_label(Role::ListItem, "alpha");
    finish(rt, harness);
}

#[test]
fn test_store_dialog_failed_refresh_keeps_entries_and_reports_once() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let app = cached_app(&rt, three());
    {
        let key = StoreCacheKey::Plugins(StoreKind::Codex);
        let mut cache = app.store_cache.lock().expect("store cache");
        let generation = cache.begin(key);
        cache.fail(key, generation, "offline".to_string());
    }
    let mut harness = rig(WIDE, app);
    harness.state_mut().app.poll_store_cache();
    harness.run();
    harness.state_mut().app.poll_store_cache();
    harness.run();

    harness.get_by_label(&format!("{REFRESH_FAILED}: offline"));
    harness.get_by_role_and_label(Role::ListItem, "alpha");
    let posted = harness
        .state()
        .app
        .log_entries
        .iter()
        .filter(|e| {
            e.message
                .contains("refreshing the codex plugin store failed")
        })
        .count();
    assert_eq!(
        posted, 1,
        "the failure is posted to the message window once"
    );
    finish(rt, harness);
}

/// Click at `pos`: a press frame, then a release frame, as a real pointer sends.
fn click_at(harness: &mut Harness<'static, Rig>, pos: egui::Pos2) {
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();
    }
    harness.run();
}

/// A point a few points into `rect`'s text: past the field's own left padding,
/// so the press lands on a character rather than before the first one.
fn over_text(rect: egui::Rect, into_text: f32) -> egui::Pos2 {
    egui::pos2(
        rect.left() + 16.0 + into_text,
        rect.top() + rect.height() / 2.0,
    )
}

/// A primary press at `pos`, for a frame that also carries typing: a real click
/// sends its release in the next frame ([`click_at`]).
fn press_at(pos: egui::Pos2) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    }
}

/// The plugin store's search field, by its accessible name (its placeholder).
fn search_label() -> &'static str {
    codemason_gui::dialogs::stores::plugin::LOOK.search_placeholder
}

/// A press on the search field puts the query's caret on the character it
/// landed on.
///
/// The field is not an `egui::TextEdit` - app-core holds the query and edits it
/// from the key router, so the same keys work headless - which is why it has to
/// report the character a press hit and have the App move its caret there. Before
/// that, a press did nothing and the caret stayed after the last character.
#[test]
fn test_store_dialog_search_field_click_puts_the_caret_on_the_clicked_character() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let mut app = app_with(&rt, three());
    app.plugin_store
        .as_mut()
        .expect("panel open")
        .set_query("alp".to_string());
    let mut harness = rig(WIDE, app);

    let field = harness.get_by_label(search_label()).rect();
    click_at(&mut harness, over_text(field, 8.0));

    let caret = harness
        .state()
        .app
        .plugin_store
        .as_ref()
        .expect("panel open")
        .query_caret()
        .index();
    assert!(
        caret > 0 && caret < 3,
        "the caret moved into the query instead of staying at its end: {caret}"
    );

    // A press past the last character parks the caret at the end of the query.
    click_at(&mut harness, over_text(field, 200.0));
    let caret = harness
        .state()
        .app
        .plugin_store
        .as_ref()
        .expect("panel open")
        .query_caret()
        .index();
    assert_eq!(caret, 3, "a press past the text puts the caret at its end");
    finish(rt, harness);
}

/// Typing that precedes a press in the same frame keeps the place it was typed
/// at; the press moves the caret afterwards.
///
/// The shell routes a frame's keys in one batch, before the dialog draws, so a
/// press applied up front put the caret where the pointer landed *before* the
/// character typed ahead of it was inserted. `ab` with the caret at its end, a
/// typed `X` and a click before the `a` therefore came out as `Xab`; the typing
/// belongs at the end, and only the caret goes to the click.
#[test]
fn test_store_dialog_search_typing_before_a_click_keeps_the_character_where_it_was_typed() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let mut app = app_with(&rt, three());
    app.plugin_store
        .as_mut()
        .expect("panel open")
        .set_query("ab".to_string());
    let mut harness = rig(WIDE, app);
    let field = harness.get_by_label(search_label()).rect();

    harness
        .input_mut()
        .events
        .push(egui::Event::Text("X".to_string()));
    harness
        .input_mut()
        .events
        .push(press_at(over_text(field, 0.0)));
    harness.step();

    let browser = harness
        .state()
        .app
        .plugin_store
        .as_ref()
        .expect("panel open");
    assert_eq!(
        browser.query, "abX",
        "the character typed before the click stays where it was typed"
    );
    let caret = browser.query_caret().index();
    assert!(
        caret < 3,
        "the click still moves the caret into the query: {caret}"
    );
    finish(rt, harness);
}

/// A press followed by typing in the same frame sends the character to the caret
/// the press placed.
///
/// This is the other half of the same rule: a press that arrives *before* the
/// frame's keys must move the caret first, or the typing lands where the caret
/// was before the click.
#[test]
fn test_store_dialog_search_click_before_typing_inserts_the_character_at_the_click() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let mut app = app_with(&rt, three());
    app.plugin_store
        .as_mut()
        .expect("panel open")
        .set_query("ab".to_string());
    let mut harness = rig(WIDE, app);
    let field = harness.get_by_label(search_label()).rect();

    harness
        .input_mut()
        .events
        .push(press_at(over_text(field, 8.0)));
    harness.step();
    let caret = harness
        .state()
        .app
        .plugin_store
        .as_ref()
        .expect("panel open")
        .query_caret()
        .index();
    assert!(
        (1..3).contains(&caret),
        "the press placed the caret: {caret}"
    );

    harness
        .input_mut()
        .events
        .push(egui::Event::Text("X".to_string()));
    harness.step();

    let browser = harness
        .state()
        .app
        .plugin_store
        .as_ref()
        .expect("panel open");
    // `ab` with the character inserted where the click put the caret.
    let expected = format!("{}X{}", &"ab"[..caret], &"ab"[caret..]);
    assert_eq!(
        browser.query, expected,
        "the character lands at the caret the click placed"
    );
    assert_ne!(
        browser.query, "abX",
        "not where the caret was before the click"
    );
    finish(rt, harness);
}

/// Three entries with categories, so both navigators have a row beyond `ALL`.
fn categorised() -> Vec<StoreEntry> {
    let mut entries = three();
    for (index, entry) in entries.iter_mut().enumerate() {
        entry.category = Some(if index == 0 { "Utility" } else { "Web" }.to_string());
    }
    entries
}

/// The Clear button at the field's right end puts the panel back to what it
/// showed on open: the search query and both navigator filters go to `ALL`.
///
/// It is the panel's clear affordance - no key clears a filter, so `c` types into
/// the search field - and it is drawn whether or not there is anything to clear, so
/// the field keeps its width as the query is typed.
#[test]
fn test_store_dialog_clear_button_resets_the_query_and_both_filters() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let mut app = app_with(&rt, categorised());
    {
        let browser = app.plugin_store.as_mut().expect("panel open");
        browser.set_query("alp".to_string());
        assert!(browser.category_select_row(1), "the `Utility` row");
        assert!(browser.marketplace_select_row(1), "the `acme` row");
    }
    let mut harness = rig(WIDE, app);
    let clear = harness.get_by_label(CLEAR).rect();
    assert!(
        clear.width() > 0.0 && clear.height() > 0.0,
        "the Clear button is drawn right of the search field"
    );

    click_at(&mut harness, clear.center());

    let browser = harness
        .state()
        .app
        .plugin_store
        .as_ref()
        .expect("the panel stays open");
    assert!(browser.query.is_empty(), "the search query is cleared");
    assert_eq!(browser.active_category(), "ALL", "the category is cleared");
    assert_eq!(
        browser.active_marketplace(),
        "ALL",
        "the marketplace is cleared"
    );
    finish(rt, harness);
}
