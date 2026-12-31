//! Tests for the About dialog (`codemason_gui::dialogs::about`): the Help
//! tab's About opens it, it shows the version, the repository link, the author
//! and the license, the logo follows the theme, Close, Esc or a click outside dismisses it, it
//! fits the smallest window, and app shortcuts do not act behind it.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::theme_tokens::{ThemeCatalog, ThemeSelection};
use codemason_gui::Shell;
use codemason_gui::dialogs::about::{
    ABOUT_TITLE, AUTHOR, AUTHOR_EMAIL, CLOSE_ABOUT, COPYRIGHT, LICENSE_NAME, LICENSE_SUMMARY,
    LICENSE_URL, REPOSITORY_URL, VERSION, is_open, logo_uri,
};
use codemason_gui::keys::default_keymap;
use codemason_gui::ribbon::TABS;
use craft_keymap::Platform;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// A running window in theme `theme`, with the About dialog opened from the
/// Help tab. The runtime is returned so it outlives the harness.
fn opened(theme: &str) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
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
    harness.get_by_label("Help").click();
    harness.run();
    harness.get_by_label("About").click();
    harness.run();
    (runtime, harness)
}

#[test]
fn test_about_help_tab_is_last_and_holds_about() {
    let help = TABS.last().expect("tabs");
    assert_eq!(help.label, "Help");
    let labels: Vec<_> = help
        .groups
        .iter()
        .flat_map(|g| g.items.iter().map(|i| i.label))
        .collect();
    assert_eq!(labels, ["About"]);
}

#[test]
fn test_about_logo_follows_the_theme() {
    assert!(logo_uri(true).contains("dark"));
    assert!(logo_uri(false).contains("light"));
}

#[test]
fn test_about_shows_version_and_repository_link() {
    let (_runtime, harness) = opened("codemason-dark");
    assert!(is_open(&harness.ctx));
    // The dialog node and its headline both carry the title.
    assert!(harness.query_all_by_label(ABOUT_TITLE).next().is_some());
    // A label node and its text run both carry the text.
    let version = format!("Version {VERSION}");
    assert!(harness.query_all_by_label(&version).next().is_some());
    assert!(harness.query_all_by_label(REPOSITORY_URL).next().is_some());
    assert_eq!(REPOSITORY_URL, "https://github.com/thawkins/codemason");
}

#[test]
fn test_about_shows_author_and_license() {
    let (_runtime, harness) = opened("codemason-dark");
    let author = format!("Author: {AUTHOR}");
    for text in [
        author.as_str(),
        AUTHOR_EMAIL,
        LICENSE_NAME,
        COPYRIGHT,
        LICENSE_SUMMARY,
    ] {
        assert!(
            harness.query_all_by_label(text).next().is_some(),
            "{text:?} is not shown"
        );
    }
}

#[test]
fn test_about_author_and_license_match_the_repository() {
    let manifest = include_str!("../../../Cargo.toml");
    assert!(manifest.contains(&format!("authors = [\"{AUTHOR} <{AUTHOR_EMAIL}>\"]")));
    let license = include_str!("../../../LICENSE");
    assert_eq!(license.lines().next(), Some(LICENSE_NAME));
    assert!(license.lines().any(|line| line == COPYRIGHT));
    assert_eq!(
        LICENSE_URL,
        "https://github.com/thawkins/codemason/blob/main/LICENSE"
    );
}

/// The address the links ask to have opened after `label` is clicked.
fn opened_by(harness: &mut Harness<'static, Shell>, label: &str) -> Vec<String> {
    harness
        .get_by_role_and_label(egui::accesskit::Role::Link, label)
        .click();
    harness.step();
    harness
        .output()
        .platform_output
        .commands
        .iter()
        .filter_map(|command| match command {
            egui::OutputCommand::OpenUrl(open) => Some(open.url.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn test_about_links_open_an_email_and_the_license() {
    let (_runtime, mut harness) = opened("codemason-dark");
    let email = format!("mailto:{AUTHOR_EMAIL}");
    assert_eq!(opened_by(&mut harness, AUTHOR_EMAIL), [email]);
    assert_eq!(opened_by(&mut harness, LICENSE_NAME), [LICENSE_URL]);
}

#[test]
fn test_about_close_button_dismisses() {
    let (_runtime, mut harness) = opened("codemason-light");
    harness.get_by_label(CLOSE_ABOUT).click();
    harness.run();
    assert!(!is_open(&harness.ctx));
    assert!(harness.query_all_by_label(ABOUT_TITLE).next().is_none());
}

#[test]
fn test_about_click_outside_dismisses() {
    let (_runtime, mut harness) = opened("codemason-dark");
    let outside = egui::pos2(10.0, 600.0);
    harness.event(egui::Event::PointerMoved(outside));
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos: outside,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run();
    }
    assert!(!is_open(&harness.ctx));
}

/// Press `key` with `modifiers` in `harness`, and run the frames it takes.
fn press(harness: &mut Harness<'static, Shell>, key: egui::Key, modifiers: egui::Modifiers) {
    for pressed in [true, false] {
        harness.event(egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        });
    }
    harness.run();
}

#[test]
fn test_about_esc_dismisses() {
    let (_runtime, mut harness) = opened("codemason-dark");
    press(&mut harness, egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!is_open(&harness.ctx));
}

#[test]
fn test_about_keeps_app_shortcuts_from_the_session_behind() {
    let (_runtime, mut harness) = opened("codemason-dark");
    // The log's panel flag, not `pane_wanted`: the log is a fixed tab of the
    // left column, so its pane is present whenever the sidebar is and the
    // flag is what the chord actually moves.
    let before = harness.state().app().show_log;
    // Alt+L toggles the Log panel when no dialog is up.
    press(&mut harness, egui::Key::L, egui::Modifiers::ALT);
    assert!(is_open(&harness.ctx));
    assert_eq!(harness.state().app().show_log, before);
    // Closed, the same shortcut reaches the App again.
    harness.get_by_label(CLOSE_ABOUT).click();
    harness.run();
    press(&mut harness, egui::Key::L, egui::Modifiers::ALT);
    assert_ne!(harness.state().app().show_log, before);
}

#[test]
fn test_about_fits_the_smallest_window() {
    let (_runtime, mut harness) = opened("codemason-light");
    // The window's minimum size (480 x 320 points).
    harness.set_size(egui::vec2(480.0, 320.0));
    harness.run();
    let window = harness.ctx.content_rect();
    let dialog = harness
        .query_all_by_label(ABOUT_TITLE)
        .find(|n| n.accesskit_node().role() == egui::accesskit::Role::Dialog)
        .expect("the dialog")
        .rect();
    assert!(
        window.contains_rect(dialog),
        "{dialog:?} outside {window:?}"
    );
    // The Close button stays reachable (scrolled into view if need be).
    let close = harness.get_by_label(CLOSE_ABOUT);
    close.scroll_to_me();
    harness.run();
    let close = harness.get_by_label(CLOSE_ABOUT).rect();
    assert!(window.contains_rect(close), "{close:?} outside {window:?}");
}
