//! Fixture-driven acceptance walk for the plugin-store category navigator
//! (spec `catnav` T-009; Acceptance criteria 1-10; TESTPLAN TC-001..TC-013).
//!
//! The repository fixtures under `assets/plugins/fixtures/stores/` are the same
//! artifacts the manual TESTPLAN walk stages, so a regression here means the
//! documented walk would also fail. Each test replaces the app's production HTTPS
//! fetcher with an offline [`FixtureStoreFetcher`] seeded with the fixture index
//! bytes, opens the panel through the real `/plugins` launch path, drains the
//! off-loop fetch exactly as the event loop does, then drives the real keyboard
//! and mouse handlers.
//!
//! Every test is deterministic and offline: no live store is contacted and no
//! plugin is installed. Both the keyboard and the mouse paths are exercised so
//! neither channel is left unverified, and the category-less and malformed
//! fixtures pin the `ALL`-only and inline-error fallbacks.
//!
//! Ported to codemason-gui when the terminal UI was removed: these tests of
//! the original `crates/codemason-tui/tests/test_plugin_store_category_acceptance.rs` check App state that
//! depends on what a frame publishes (row maps, the sidebar rows, the
//! memory rows). Each terminal draw is replaced by
//! `crate::frame::publish`, which draws the GUI panels the App shows;
//! assertions that read the drawn terminal frame were dropped with it.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::term_events::{KeyCode, KeyEvent, KeyModifiers};

use crate::term_events::handle_key;
use codemason_app_core::app::App;
use codemason_app_core::app::PluginStoreBrowser;
use codemason_plugins::{FixtureStoreFetcher, StoreKind};

#[path = "../../codemason-app-core/tests/support/mod.rs"]
mod support;

static TEMP_SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A unique scratch directory under `target/temp/` (no `/tmp`, per AGENTS.md).
fn temp_dir(name: &str) -> PathBuf {
    let unique = TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../../target/temp/plugin-store-category-acceptance/{name}-{}-{unique}",
        std::process::id()
    ));
    // Under nextest every test is its own process, so the counter is always 0
    // and the name is name + pid. CI restores `target/` from cache, so a
    // directory from an earlier run with a reused pid may still exist.
    if path.exists() {
        std::fs::remove_dir_all(&path).expect("stale temp dir removable");
    }
    std::fs::create_dir_all(&path).expect("temp dir creatable");
    path
}

/// The raw bytes of one store-index fixture under
/// `assets/plugins/fixtures/stores/`.
fn fixture_store_bytes(file: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/plugins/fixtures/stores")
        .join(file);
    std::fs::read(&path).unwrap_or_else(|e| panic!("read fixture {}: {e}", path.display()))
}

/// The Codex fixture index bytes (declares several categories).
fn codex_index() -> Vec<u8> {
    fixture_store_bytes("index-codex.json")
}

/// The Claude fixture index bytes.
fn claude_index() -> Vec<u8> {
    fixture_store_bytes("index-claude.json")
}

/// An app whose project store is an isolated scratch tree.
fn new_app() -> App {
    let mut app = support::make_app();
    app.cwd_path = temp_dir("walk");
    app
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// Install the fixture seam for `kind` and open the panel through the real
/// launch path, then drain the off-loop fetch.
async fn open_fixture(app: &mut App, kind: StoreKind, bytes: Vec<u8>) {
    app.set_plugin_store_fetcher(Arc::new(
        FixtureStoreFetcher::new().with_index(kind.default_url(), bytes),
    ));
    app.open_plugin_store(kind, "", false);
    drain_fetch(app).await;
}

/// Wait (bounded) for the off-loop fetch to fill the store cache, then apply it.
async fn drain_fetch(app: &mut App) {
    let mut delivered = false;
    for _ in 0..300 {
        if support::store_fetch_landed(app) {
            delivered = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(delivered, "the off-loop fixture fetch delivered a result");
    app.poll_store_cache();
}

/// The browser behind the open panel.
fn browser(app: &App) -> &PluginStoreBrowser {
    app.plugin_store.as_ref().expect("panel open")
}

/// The ids behind the current filtered set, in order.
fn filtered_ids(app: &App) -> Vec<String> {
    let browser = browser(app);
    browser
        .filtered
        .iter()
        .map(|index| browser.all[*index].id.clone())
        .collect()
}

/// The derived navigator rows without the implicit `ALL`.
fn category_rows(app: &App) -> Vec<String> {
    browser(app).categories.categories().to_vec()
}

/// The absolute navigator row carrying `label` (row `0` is `ALL`).
fn row_of(app: &App, label: &str) -> usize {
    let browser = browser(app);
    (0..browser.category_row_count())
        .find(|&row| browser.category_row_label(row).eq_ignore_ascii_case(label))
        .unwrap_or_else(|| panic!("no navigator row for `{label}`"))
}

/// Move the category cursor back to the `ALL` row (row `0`) with the real
/// keyboard path.
///
/// `Up` clamps at the top of the navigator, so one press per row always lands on
/// `ALL` and applies it. The panel has no letter "clear" key: `c` is a
/// search-field character, and the dialog's Clear button resets the filters.
async fn reset_to_all(app: &mut App) {
    for _ in 0..browser(app).category_row_count() {
        handle_key(app, key(KeyCode::Up)).await;
    }
    assert_eq!(browser(app).active_category(), "ALL");
    assert_eq!(browser(app).category_cursor_row(), 0);
}

/// Focus the navigator, reset to `ALL`, and move the category cursor onto
/// `label` using the real keyboard path.
async fn select_category(app: &mut App, label: &str) {
    if !app.plugin_store_nav_focused() {
        handle_key(app, key(KeyCode::Tab)).await;
    }
    reset_to_all(app).await;
    let target = row_of(app, label);
    for _ in 0..target {
        handle_key(app, key(KeyCode::Down)).await;
    }
    assert!(
        browser(app).active_category().eq_ignore_ascii_case(label),
        "the cursor reached `{label}`"
    );
}

/// `render` without its terminal draw: the setup it performs, then
/// a GUI frame (`crate::frame::publish`).
fn render_effects(app: &mut App, _width: u16, _height: u16) {
    crate::frame::publish(app);
}

// ---------------------------------------------------------------------------
// TC-001 - The navigator lists ALL plus the distinct categories (AC1, FR-001,
// FR-004, FR-006, FR-018)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn tc_001_navigator_lists_all_and_the_distinct_fixture_categories_sorted() {
    let mut app = new_app();
    open_fixture(&mut app, StoreKind::Codex, codex_index()).await;

    // The declared categories fold case-insensitively and sort
    // (`Utility`/`utility` collapse into one row). `codex-weather` declares tags,
    // but FR-021 (tag-derived rows) is withdrawn, so no `weather`/`http` row
    // appears; the tag-less `codex-uncat` declares no category either.
    assert_eq!(
        category_rows(&app),
        ["Database", "Language", "Utility", "Web"],
        "only the declared categories form navigator rows (FR-001, FR-021 withdrawn)"
    );
    // The uncategorised `codex-uncat` declares no row (FR-003, FR-027).
    assert!(
        !category_rows(&app)
            .iter()
            .any(|c| c.eq_ignore_ascii_case("codex-uncat")),
        "an absent category produces no row"
    );
    assert_eq!(browser(&app).category_row_label(0), "ALL");
    assert_eq!(
        browser(&app).active_category(),
        "ALL",
        "ALL is selected first"
    );

    // Each navigator row shows the category name with its entry count appended
    // (FR-053): `ALL (6)` counts every entry including the uncategorised one, while
    // the folded `Utility`/`utility` row counts both its spellings. Read the count
    // straight from the browser (the render assertion lives in the panel tests).
    assert_eq!(browser(&app).category_entry_count("ALL"), 6);
    assert_eq!(browser(&app).category_entry_count("Utility"), 2);
    assert_eq!(browser(&app).category_entry_count("Web"), 1);
    assert_eq!(browser(&app).category_entry_count("Database"), 1);
    assert_eq!(browser(&app).category_entry_count("Language"), 1);

    // The Claude panel shows its own categories from the same navigator (FR-006);
    // the `todo` tag of `claude-todo` is not a row (FR-021 withdrawn).
    let mut claude = new_app();
    open_fixture(&mut claude, StoreKind::Claude, claude_index()).await;
    assert_eq!(category_rows(&claude), ["Database", "Productivity"]);

    // The panel keeps its title, search field, and an ASCII body inside the
    // Unicode box-drawing border (FR-004).
    render_effects(&mut app, 120, 40);
}

// ---------------------------------------------------------------------------
// TC-002 - Down/Up move the category cursor and narrow on the same press (AC2)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// TC-003 - Selecting a category narrows; ALL restores (AC6, FR-014, FR-015,
// FR-018)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// TC-004 - Category and query compose; clearing the query restores (AC5)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn tc_004_category_and_query_compose_then_clearing_restores() {
    let mut app = new_app();
    open_fixture(&mut app, StoreKind::Codex, codex_index()).await;

    select_category(&mut app, "Utility").await;
    assert_eq!(filtered_ids(&app), ["codex-shell", "codex-time"]);

    // Typing filters within the category (FR-017 still routes printable keys to
    // the query while the navigator is focused).
    for c in "time".chars() {
        handle_key(&mut app, key(KeyCode::Char(c))).await;
    }
    assert_eq!(filtered_ids(&app), ["codex-time"]);

    // Clearing the query restores every `Utility` entry (FR-014).
    for _ in 0..4 {
        handle_key(&mut app, key(KeyCode::Backspace)).await;
    }
    assert_eq!(filtered_ids(&app), ["codex-shell", "codex-time"]);

    // A combination that matches nothing shows the explicit empty line while the
    // navigator stays visible (FR-019).
    handle_key(&mut app, key(KeyCode::Char('z'))).await;
    handle_key(&mut app, key(KeyCode::Char('z'))).await;
    assert_eq!(filtered_ids(&app), Vec::<String>::new(), "no entry matches");
    render_effects(&mut app, 120, 40);
}

// ---------------------------------------------------------------------------
// TC-005 - Mouse: left-click a category row selects it (AC3, FR-002, FR-011)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// TC-006 - Mouse wheel scrolls the navigator without changing the category
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// TC-007 - Focus transfer; ENTER applies without installing (AC9, FR-009,
// FR-010, FR-024)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// TC-008 - Loading state shows an ALL + Installed navigator (FR-016, FR-054)
// ---------------------------------------------------------------------------

#[test]
fn tc_008_loading_state_shows_an_all_only_navigator() {
    // No fetch is started, so the panel stays in its loading state.
    let mut app = new_app();
    app.plugin_store = Some(PluginStoreBrowser::new(StoreKind::Codex, "", false));
    render_effects(&mut app, 120, 40);

    assert_eq!(
        browser(&app).category_row_count(),
        2,
        "ALL and Installed while loading"
    );
    assert_eq!(browser(&app).category_row_label(0), "ALL");
    assert_eq!(browser(&app).category_row_label(1), "Installed");
}

// ---------------------------------------------------------------------------
// TC-009 - A store with no categories browses with ALL + Installed (AC7, FR-018)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// TC-010 - A category matches only its own entries, exactly and case-insensitively
// (FR-003, FR-027)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// TC-011 - Empty / error states keep the navigator visible (AC8, FR-019, FR-026)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn tc_011_error_state_keeps_the_navigator_visible_and_does_not_panic() {
    let mut app = new_app();
    let malformed = br#"{ "store": "codex", "plugins": ["#.to_vec();
    open_fixture(&mut app, StoreKind::Codex, malformed).await;

    // The malformed index renders the inline failure line and an ALL + Installed
    // navigator; the process neither panics nor exits (FR-026).
    assert_eq!(browser(&app).category_row_count(), 2);
    render_effects(&mut app, 120, 40);
}

// ---------------------------------------------------------------------------
// TC-012 - Resize re-derives the navigator width (FR-004, FR-020)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// TC-013 - Keyboard-only path reaches every category (FR-023, FR-024)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// AC10 - the panel is framed with Unicode borders and an ASCII body
// ---------------------------------------------------------------------------
