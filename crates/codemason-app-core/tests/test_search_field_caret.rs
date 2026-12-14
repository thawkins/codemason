//! The search fields whose text lives in app-core and is edited by the key
//! router: the plugin-store and connector-catalogue queries, the connector
//! server-address prompt and the sessions sidebar filter.
//!
//! Each of them used to be a plain `String` that only ever grew at its end and
//! shrank from it, so `Left`/`Right`/`Home`/`End`/`Delete` did nothing and a
//! mouse press could not place the caret. These tests pin the caret keys and the
//! press placement for every one of them, so a regression in any of the fields
//! (or in the shared `caret_edit_of` translation they all go through) fails
//! here.

use crate::term_events::handle_key;
use crate::term_events::{KeyCode, KeyEvent, KeyModifiers};
use codemason_app_core::app::App;
use codemason_connectors::CategoryFilter;
use codemason_plugins::{StoreEntry, StoreKind};

#[path = "support/mod.rs"]
mod support;

/// A plain key press with no modifiers.
fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// A key press with `mods` held.
fn chord(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, mods)
}

/// One store entry, so the query has something to filter.
fn entry(id: &str) -> StoreEntry {
    StoreEntry {
        id: id.to_string(),
        name: id.to_string(),
        version: "1.0.0".to_string(),
        source: format!("https://example.org/{id}.zip"),
        description: format!("{id} description"),
        dialect: None,
        tags: Vec::new(),
        homepage: None,
        marketplace: String::new(),
        category: None,
    }
}

/// An app with the plugin store open over two entries.
fn plugin_store() -> App {
    let mut app = support::make_app();
    app.open_plugin_store(StoreKind::Codex, "", false);
    app.plugin_store
        .as_mut()
        .expect("panel open")
        .set_entries(vec![entry("alpha"), entry("bravo")]);
    app
}

/// The plugin store's query and caret.
fn plugin_query(app: &App) -> (String, usize) {
    let browser = app.plugin_store.as_ref().expect("panel open");
    (browser.query.clone(), browser.query_caret().index())
}

/// Type `text` into the open panel, one character per press.
async fn type_into(app: &mut App, text: &str) {
    for c in text.chars() {
        handle_key(app, key(KeyCode::Char(c))).await;
    }
}

#[tokio::test]
async fn test_plugin_store_left_and_right_move_the_query_caret() {
    let mut app = plugin_store();
    type_into(&mut app, "ab").await;
    assert_eq!(plugin_query(&app), ("ab".to_string(), 2));

    handle_key(&mut app, key(KeyCode::Left)).await;
    assert_eq!(
        plugin_query(&app).1,
        1,
        "Left moves the caret, not the text"
    );
    handle_key(&mut app, key(KeyCode::Left)).await;
    handle_key(&mut app, key(KeyCode::Left)).await;
    assert_eq!(
        plugin_query(&app),
        ("ab".to_string(), 0),
        "Left at the start stays put and changes nothing"
    );

    handle_key(&mut app, key(KeyCode::Right)).await;
    assert_eq!(plugin_query(&app).1, 1);
    // Typing goes where the caret is, not at the end: the bug this fixes.
    handle_key(&mut app, key(KeyCode::Char('X'))).await;
    assert_eq!(plugin_query(&app), ("aXb".to_string(), 2));
}

#[tokio::test]
async fn test_plugin_store_home_end_and_delete_edit_around_the_caret() {
    let mut app = plugin_store();
    // Typed with the text the caret test edits; `c` is an ordinary character here
    // (the panel's filters are reset with the dialog's Clear button, not a key).
    type_into(&mut app, "abd").await;

    handle_key(&mut app, key(KeyCode::Home)).await;
    assert_eq!(plugin_query(&app), ("abd".to_string(), 0));
    handle_key(&mut app, key(KeyCode::Delete)).await;
    assert_eq!(
        plugin_query(&app),
        ("bd".to_string(), 0),
        "Delete removes the character under the caret"
    );
    handle_key(&mut app, key(KeyCode::End)).await;
    assert_eq!(plugin_query(&app), ("bd".to_string(), 2));
    handle_key(&mut app, key(KeyCode::Backspace)).await;
    assert_eq!(plugin_query(&app), ("b".to_string(), 1));
}

#[tokio::test]
async fn test_plugin_store_ctrl_chords_move_by_a_word() {
    let mut app = plugin_store();
    type_into(&mut app, "git hub").await;
    handle_key(&mut app, chord(KeyCode::Left, KeyModifiers::CONTROL)).await;
    assert_eq!(plugin_query(&app).1, 4, "Ctrl+Left lands on the word start");
    handle_key(&mut app, chord(KeyCode::Backspace, KeyModifiers::CONTROL)).await;
    assert_eq!(
        plugin_query(&app),
        ("hub".to_string(), 0),
        "Ctrl+Backspace removes the word before the caret"
    );
}

#[tokio::test]
async fn test_plugin_store_backspace_at_the_start_of_a_query_keeps_the_panel_open() {
    // Only an empty query dismisses the panel: with text left there is nothing
    // to remove at the caret, and closing would lose the search.
    let mut app = plugin_store();
    type_into(&mut app, "ab").await;
    handle_key(&mut app, key(KeyCode::Home)).await;

    handle_key(&mut app, key(KeyCode::Backspace)).await;

    assert!(
        app.plugin_store.is_some(),
        "the panel stays open with a non-empty query"
    );
    assert_eq!(plugin_query(&app), ("ab".to_string(), 0));
}

#[tokio::test]
async fn test_plugin_store_esc_drains_the_query_from_its_end_whatever_the_caret() {
    // `Esc` is the dismiss key, not an editing one: once the caret could move, a
    // caret parked at the start made every `Esc` a no-op and the panel could not
    // be closed at all. It drains from the end instead.
    let mut app = plugin_store();
    type_into(&mut app, "ab").await;
    handle_key(&mut app, key(KeyCode::Home)).await;

    handle_key(&mut app, key(KeyCode::Esc)).await;
    assert_eq!(
        plugin_query(&app),
        ("a".to_string(), 1),
        "Esc removes the query's last character, not the one at the caret"
    );
    assert!(
        app.plugin_store.is_some(),
        "the panel stays open while the query still has text"
    );

    handle_key(&mut app, key(KeyCode::Esc)).await;
    assert_eq!(plugin_query(&app), (String::new(), 0));

    handle_key(&mut app, key(KeyCode::Esc)).await;
    assert!(
        app.plugin_store.is_none(),
        "an empty query dismisses the panel, so repeated presses close it"
    );
}

#[tokio::test]
async fn test_connector_catalogue_esc_drains_the_query_from_its_end_whatever_the_caret() {
    let mut app = support::make_app();
    app.open_connector_catalogue("", CategoryFilter::all(), false);
    type_into(&mut app, "go").await;
    handle_key(&mut app, key(KeyCode::Home)).await;

    handle_key(&mut app, key(KeyCode::Esc)).await;
    let browser = app.connector_store.as_ref().expect("panel open");
    assert_eq!(browser.query, "g", "Esc drains the query from its end");
    assert_eq!(browser.query_caret().index(), 1);

    handle_key(&mut app, key(KeyCode::Esc)).await;
    assert!(
        app.connector_store
            .as_ref()
            .is_some_and(|browser| browser.query.is_empty())
    );
    handle_key(&mut app, key(KeyCode::Esc)).await;
    assert!(
        app.connector_store.is_none(),
        "an empty query dismisses the panel"
    );
}

#[tokio::test]
async fn test_plugin_store_a_press_places_the_query_caret() {
    let mut app = plugin_store();
    // `c`, like every other printable character, is typed into the field.
    type_into(&mut app, "abce").await;

    // What the dialog's search field reports for a click on the third character.
    app.plugin_store_set_query_caret(2);

    assert_eq!(plugin_query(&app).1, 2);
    // Out of range presses park at the end rather than out of bounds.
    app.plugin_store_set_query_caret(99);
    assert_eq!(plugin_query(&app).1, 4);
    // Typing lands at the placed caret and re-filters from it.
    app.plugin_store_set_query_caret(1);
    handle_key(&mut app, key(KeyCode::Char('l'))).await;
    assert_eq!(plugin_query(&app), ("albce".to_string(), 2));
    assert_eq!(
        app.plugin_store
            .as_ref()
            .expect("panel open")
            .filtered
            .len(),
        0,
        "the edited query is the one the filter reads"
    );
}

#[tokio::test]
async fn test_connector_catalogue_search_field_edits_at_its_caret() {
    let mut app = support::make_app();
    app.open_connector_catalogue("", CategoryFilter::all(), false);
    type_into(&mut app, "ab").await;

    handle_key(&mut app, key(KeyCode::Left)).await;
    handle_key(&mut app, key(KeyCode::Char('X'))).await;

    let browser = app.connector_store.as_ref().expect("panel open");
    assert_eq!(browser.query, "aXb");
    assert_eq!(browser.query_caret().index(), 2);

    // A press places the caret here too.
    app.connector_catalogue_set_query_caret(0);
    handle_key(&mut app, key(KeyCode::Delete)).await;
    let browser = app.connector_store.as_ref().expect("panel open");
    assert_eq!(browser.query, "Xb", "Delete removes under the caret");
}

#[tokio::test]
async fn test_connector_server_address_prompt_edits_at_its_caret() {
    let mut app = support::make_app();
    app.open_connector_catalogue("", CategoryFilter::all(), false);
    // A tenant-hosted connector's prompt, opened directly: the address field is
    // the same one an install fills.
    if let Some(browser) = app.connector_store.as_mut() {
        browser.server_url_prompt = Some(codemason_connectors::ServerUrlPrompt {
            id: "glean".to_string(),
            name: "Glean".to_string(),
            pattern: "https://*.example.com".to_string(),
            value: String::new(),
            value_caret: codemason_types::caret::TextCaret::default(),
            error: None,
        });
    }
    type_into(&mut app, "https").await;

    handle_key(&mut app, key(KeyCode::Left)).await;
    handle_key(&mut app, key(KeyCode::Char('X'))).await;
    let prompt = app
        .connector_store
        .as_ref()
        .and_then(|browser| browser.server_url_prompt.as_ref())
        .expect("prompt open");
    assert_eq!(prompt.value, "httpXs");
    assert_eq!(prompt.value_caret.index(), 5);

    // A press on the field places the caret, and Delete removes under it.
    app.connector_url_prompt_set_caret(0);
    handle_key(&mut app, key(KeyCode::Delete)).await;
    let prompt = app
        .connector_store
        .as_ref()
        .and_then(|browser| browser.server_url_prompt.as_ref())
        .expect("prompt open");
    assert_eq!(prompt.value, "ttpXs");
}

#[tokio::test]
async fn test_sessions_sidebar_filter_edits_at_its_caret() {
    let mut app = support::make_app();
    app.sidebar.visible = true;
    app.sidebar.focused = true;
    // `/` starts a new filter (its keys reach the sidebar with focus).
    handle_key(&mut app, key(KeyCode::Char('/'))).await;
    assert!(app.sidebar.filter_editing, "the filter is being typed into");
    type_into(&mut app, "ab").await;

    handle_key(&mut app, key(KeyCode::Left)).await;
    handle_key(&mut app, key(KeyCode::Char('X'))).await;

    assert_eq!(app.sidebar.filter, "aXb");
    assert_eq!(app.sidebar.filter_caret.index(), 2);

    handle_key(&mut app, key(KeyCode::Home)).await;
    handle_key(&mut app, key(KeyCode::Delete)).await;
    assert_eq!(app.sidebar.filter, "Xb");
    assert_eq!(app.sidebar.filter_caret.index(), 0);
}
