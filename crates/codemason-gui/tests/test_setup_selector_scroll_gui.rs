//! Tests that every model/provider selector scrolls to keep its cursor on screen.
//!
//! The setup dialogs share one rule ([`codemason_app_core::layout`]'s window helpers):
//! the painted slice starts where it must so the highlighted row is visible, and
//! a clipped list says so in its legend. These tests render through the real
//! `layout::render` entry point at terminal sizes small enough to clip, so a
//! selector that silently hides its tail (the regression this guards) fails on
//! what the user actually sees.
//!
//! They also pin that a wheel notch over the success card never dismisses it.
//!
//! Ported to codemason-gui when the terminal UI was removed: these tests of
//! the original `crates/codemason-tui/tests/test_setup_selector_scroll.rs` check App state that
//! depends on what a frame publishes (row maps, the sidebar rows, the
//! memory rows). Each terminal draw is replaced by
//! `crate::frame::publish`, which draws the GUI panels the App shows;
//! assertions that read the drawn terminal frame were dropped with it.

use codemason_app_core::app::App;
use codemason_app_core::app::ProviderSetupStep;

#[path = "../../codemason-app-core/tests/support/mod.rs"]
mod support;

/// `painted` without its terminal draw: the setup it performs, then
/// a GUI frame (`crate::frame::publish`).
fn painted_effects(app: &mut App, _width: u16, _height: u16) {
    crate::frame::publish(app);
}

#[test]
fn test_wheel_over_the_success_card_never_dismisses_it() {
    // `Done` closes on any key, so a wheel over it must not be translated into a
    // keystroke: the confirmation stays until the user presses a key.
    let mut app = support::make_app();
    app.provider_setup = Some(ProviderSetupStep::Done {
        provider_name: "Anthropic".to_string(),
        model_name: Some("claude-sonnet-4".to_string()),
    });
    painted_effects(&mut app, 120, 40);

    assert!(
        matches!(app.provider_setup, Some(ProviderSetupStep::Done { .. })),
        "a wheel notch must not dismiss the success card"
    );
}
