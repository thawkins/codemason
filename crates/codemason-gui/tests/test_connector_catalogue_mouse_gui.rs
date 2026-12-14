//! Focus tests for the connector-catalogue navigators (`/connectors claude`).
//!
//! The mouse-routing tests this file was named for went with the terminal
//! mouse layer; what remains drives the keyboard: `Tab` cycles the focus
//! through the three panes and `c` clears the focused navigator's filter.
//! Everything runs on an in-memory catalogue and contacts no endpoint.
//!
//! Ported to codemason-gui when the terminal UI was removed: these tests of
//! the original `crates/codemason-tui/tests/test_connector_catalogue_mouse.rs` check App state that
//! depends on what a frame publishes (row maps, the sidebar rows, the
//! memory rows). Each terminal draw is replaced by
//! `crate::frame::publish`, which draws the GUI panels the App shows;
//! assertions that read the drawn terminal frame were dropped with it.

use crate::term_events::{KeyCode, KeyEvent, KeyModifiers};

use codemason_app_core::app::App;
use codemason_connectors::{
    CatalogueBrowser, ConnectorAuthShape, ConnectorDescriptor, ConnectorId, ConnectorServer,
};

#[path = "../../codemason-app-core/tests/support/mod.rs"]
mod support;

fn server() -> ConnectorServer {
    ConnectorServer {
        id: "main".to_string(),
        transport: "stdio".to_string(),
        command: Some("echo".to_string()),
        args: Vec::new(),
        env: Default::default(),
        url: None,
        headers: Default::default(),
        url_pattern: None,
    }
}

/// A catalogue descriptor with `id` and `category`.
fn descriptor(id: &str, category: &str) -> ConnectorDescriptor {
    ConnectorDescriptor {
        id: ConnectorId::new(id).expect("valid id"),
        name: id.to_string(),
        description: format!("{id} description"),
        category: category.to_string(),
        tags: Vec::new(),
        source: format!("https://example.org/{id}.json"),
        marketplace: String::new(),
        provenance: Default::default(),
        auth: ConnectorAuthShape::None,
        auth_scope: Vec::new(),
        credential: None,
        servers: vec![server()],
        unsupported: Vec::new(),
    }
}

/// A key event with no modifiers.
fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::empty())
}

/// `render` without its terminal draw: the setup it performs, then
/// a GUI frame (`crate::frame::publish`).
fn render_effects(app: &mut App, _width: u16, _height: u16) {
    crate::frame::publish(app);
}

// -- The marketplace navigator: focus ------------------------------------------

/// A catalogue descriptor attributed to a marketplace.
fn attributed(id: &str, marketplace: &str) -> ConnectorDescriptor {
    let mut entry = descriptor(id, "developer");
    entry.marketplace = marketplace.to_string();
    entry
}

/// A catalogue of three entries attributed to two marketplaces, so the
/// marketplace navigator has rows `ALL` (0), `acme` (1), `official` (2).
fn open_with_marketplaces() -> App {
    let mut app = support::make_app();
    // Fill the browser directly: opening the real catalogue would start a live
    // fetch thread on an empty cache.
    let browser = app.connector_store.insert(CatalogueBrowser::new("", false));
    browser.set_entries(
        vec![
            attributed("community-one", "acme"),
            attributed("community-two", "acme"),
            attributed("official-one", "official"),
        ],
        0,
    );
    app
}

#[tokio::test]
async fn tab_cycles_focus_through_the_three_panes() {
    // `Tab` walks Results -> Categories -> Marketplaces -> Results and `BackTab`
    // walks it back, exactly as the plugin-store panel does.
    let mut app = open_with_marketplaces();
    render_effects(&mut app, 130, 30);

    assert!(!app.connector_catalogue_nav_focused());
    crate::term_events::handle_key(&mut app, key(KeyCode::Tab)).await;
    assert!(app.connector_catalogue_nav_focused(), "Tab -> Categories");
    crate::term_events::handle_key(&mut app, key(KeyCode::Tab)).await;
    assert!(
        app.connector_catalogue_marketplace_focused(),
        "Tab -> Marketplaces"
    );
    crate::term_events::handle_key(&mut app, key(KeyCode::Tab)).await;
    assert!(
        !app.connector_catalogue_nav_focused() && !app.connector_catalogue_marketplace_focused(),
        "Tab -> Results"
    );
    crate::term_events::handle_key(&mut app, key(KeyCode::BackTab)).await;
    assert!(
        app.connector_catalogue_marketplace_focused(),
        "BackTab -> Marketplaces"
    );
}

#[tokio::test]
async fn the_clear_button_actions_reset_both_navigators_and_the_query() {
    // The dialog's Clear button, right of the search field, resets the search
    // query and both navigator filters to `ALL`. Nothing on the keyboard does:
    // `c` is a search-field character, and `Backspace` on an empty query does
    // nothing. What the button runs is what this asserts.
    let mut app = open_with_marketplaces();
    render_effects(&mut app, 130, 30);
    // Apply both filters directly so the assertions isolate the clear actions.
    {
        let browser = app.connector_store.as_mut().expect("panel open");
        assert!(browser.category_select_row(2)); // `acme` is not a category; use `developer`
        assert!(browser.marketplace_select_row(1)); // acme
    }
    app.connector_catalogue_push_char('g');
    // Focus the marketplace pane: the clear does not depend on which pane holds
    // focus now that it is a button rather than a key.
    app.connector_catalogue_focus_next();
    app.connector_catalogue_focus_next();
    assert!(app.connector_catalogue_marketplace_focused());

    app.connector_catalogue_clear_search();
    app.connector_catalogue_clear_category();
    app.connector_catalogue_clear_marketplace();

    let browser = app.connector_store.as_ref().expect("the panel stays open");
    assert_eq!(browser.active_marketplace(), "ALL", "marketplace cleared");
    assert_eq!(browser.active_category(), "ALL", "category cleared");
    assert!(browser.query.is_empty(), "search cleared");
}
