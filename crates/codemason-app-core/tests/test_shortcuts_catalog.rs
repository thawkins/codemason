//! Tests for the action catalog (`codemason_app_core::shortcuts`) and
//! `App::run_action`.

use codemason_app_core::app::App;
use codemason_app_core::clipboard::ClipboardTestOverrideGuard;
use codemason_app_core::input_event::{Key, KeyInput, Modifiers};
use codemason_app_core::shortcuts::{action, action_catalog};

mod support;

#[test]
fn test_action_catalog_lookup() {
    assert!(action_catalog().len() > 10);
    let new = action("session.new").expect("session.new");
    assert_eq!(new.default_key, Some("Ctrl+N"));
    assert!(new.key.is_some());
    assert!(action("no.such").is_none());
    // Every action without a terminal key press is one app-core or the
    // frontend runs; help.shortcuts is app-core's.
    let help = action("help.shortcuts").expect("help.shortcuts");
    assert_eq!(help.key, None);
}

#[tokio::test]
async fn test_run_action_shows_the_shortcuts_panel() {
    let mut app = support::make_app();
    app.show_shortcuts = false;
    assert!(app.run_action("help.shortcuts").await);
    assert!(app.show_shortcuts);
    assert!(app.run_action("palette.show").await);
    assert!(app.palette.is_some());
    assert!(!app.run_action("no.such").await);
}

#[tokio::test]
async fn test_run_action_opens_pickers() {
    let mut app = support::make_app();
    use codemason_app_core::palette::PaletteScope;
    assert!(app.run_action("picker.agent").await);
    assert_eq!(
        app.palette.as_ref().map(|p| p.scope),
        Some(PaletteScope::Agent)
    );
    assert!(app.run_action("picker.session").await);
    assert_eq!(
        app.palette.as_ref().map(|p| p.scope),
        Some(PaletteScope::Session)
    );
    app.palette = None;
    assert!(app.run_action("picker.model").await);
    assert!(app.provider_setup.is_some(), "the model or provider picker");
}

#[test]
fn test_leader_settings_from_config() {
    use codemason_app_core::shortcuts::{DEFAULT_LEADER, LeaderSettings};
    let mut config = codemason_config::Config::default();
    assert_eq!(
        LeaderSettings::from_config(&config).key.as_deref(),
        Some(DEFAULT_LEADER)
    );
    config.leader = Some("none".to_string());
    config.leader_timeout_ms = Some(500);
    let settings = LeaderSettings::from_config(&config);
    assert_eq!(settings.key, None);
    assert_eq!(settings.timeout_ms, 500);
    // Leader keys come from the catalog.
    assert_eq!(
        codemason_app_core::shortcuts::action("picker.model").and_then(|a| a.leader_key),
        Some('m')
    );
}

/// An App with a draft that has a selection, an attachment and a history.
fn app_with_draft() -> App {
    let mut app = support::make_app();
    app.session.input = "one two three".to_string();
    app.session.input_cursor = 8;
    app.session.kb_select_anchor = Some(4);
    app.input_history = vec!["an earlier message".to_string()];
    app
}

/// `App::key_edits_prompt` says what the keys really do: every key is pressed.
#[tokio::test]
async fn test_key_edits_prompt_matches_what_each_key_does() {
    let _config = crate::scratch_config_target();
    let _clipboard = ClipboardTestOverrideGuard::with_image("pasted", 2, 2);
    let named = [
        Key::Enter,
        Key::Esc,
        Key::Tab,
        Key::BackTab,
        Key::Backspace,
        Key::Delete,
        Key::Up,
        Key::Down,
        Key::Left,
        Key::Right,
        Key::Home,
        Key::End,
        Key::PageUp,
        Key::PageDown,
        Key::F(1),
        Key::F(2),
        Key::Other,
    ];
    let typed = ('a'..='z').chain(['?', '/', '1', ' ']).map(Key::Char);
    let keys: Vec<Key> = named.into_iter().chain(typed).collect();
    let mut wrong = Vec::new();
    for key in keys {
        for bits in 0..8 {
            let mods = Modifiers {
                ctrl: bits & 1 != 0,
                alt: bits & 2 != 0,
                shift: bits & 4 != 0,
                cmd: false,
            };
            let press = KeyInput { key, mods };
            let mut app = app_with_draft();
            if key == Key::Enter {
                // A command calls no model.
                app.session.input = "/help".to_string();
                app.session.input_cursor = 5;
            }
            if key == Key::Down {
                // It goes back to the draft from the history.
                let mods = Modifiers::NONE;
                app.handle_key(KeyInput { key: Key::Up, mods }).await;
            }
            let before = app.session.input.clone();
            let says = app.key_edits_prompt(press);
            app.handle_key(press).await;
            // Ctrl+N opens a session with a prompt of its own.
            let is_new_session = key == Key::Char('n') && mods.ctrl;
            let is_edited = !is_new_session
                && (app.session.input != before || !app.session.pending_attachments.is_empty());
            // Two modifiers at once can say too much, but never too little.
            let may_say_more = [mods.ctrl, mods.alt, mods.shift]
                .into_iter()
                .filter(|held| *held)
                .count()
                > 1;
            if is_edited != says && !(says && may_say_more) {
                wrong.push(format!("{press:?}: edits {is_edited}, says {says}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A character with Ctrl held types nothing when it is bound to nothing. With
/// Alt as well it is how some terminals report AltGr, which does type.
#[tokio::test]
async fn test_ctrl_and_a_character_types_only_as_altgr() {
    let _config = crate::scratch_config_target();
    let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
    let letters = ('a'..='z').map(|c| (c, Modifiers::CTRL));
    let capitals = ('A'..='Z').map(|c| (c, ctrl_shift));
    let others = ['1', '/', ' ', '\u{fc}'].map(|c| (c, Modifiers::CTRL));
    let mut typed = Vec::new();
    for (c, mods) in letters.chain(capitals).chain(others) {
        // It pastes what the clipboard holds.
        if c == 'v' {
            continue;
        }
        let mut app = support::make_app();
        let key = Key::Char(c);
        app.handle_key(KeyInput { key, mods }).await;
        if !app.session.input.is_empty() {
            typed.push(c);
        }
    }
    assert!(typed.is_empty(), "{typed:?}");

    let mut app = support::make_app();
    let mods = Modifiers::CTRL | Modifiers::ALT;
    for c in ['@', '\u{20ac}', 'z'] {
        let key = Key::Char(c);
        app.handle_key(KeyInput { key, mods }).await;
    }
    assert_eq!(app.session.input, "@\u{20ac}z");
}

/// The completion menus edit the draft themselves, by the same rule.
#[tokio::test]
async fn test_ctrl_or_alt_and_a_character_types_nothing_in_a_completion_menu() {
    let _config = crate::scratch_config_target();
    let alt_gr = Modifiers::CTRL | Modifiers::ALT;
    for menu in ["/", "@"] {
        let mut typed = Vec::new();
        for mods in [Modifiers::CTRL, Modifiers::ALT, Modifiers::CMD, alt_gr] {
            let mut app = support::make_app();
            let mut draft = String::new();
            for c in menu.chars() {
                let mods = Modifiers::NONE;
                let key = Key::Char(c);
                app.handle_key(KeyInput { key, mods }).await;
                draft.push(c);
            }
            assert_eq!(app.slash_menu.is_some(), menu == "/");
            assert_eq!(app.file_menu.is_some(), menu == "@");
            for c in ['z', '1', '\u{fc}'] {
                let key = Key::Char(c);
                app.handle_key(KeyInput { key, mods }).await;
            }
            typed.push(app.session.input.replacen(&draft, "", 1));
        }
        assert_eq!(typed, ["", "", "", "z1\u{fc}"], "{menu}");
    }
}

/// macOS reports Cmd as a modifier of its own. A character with it is a command,
/// bound or not, and never text.
#[tokio::test]
async fn test_cmd_and_a_character_types_nothing() {
    let _config = crate::scratch_config_target();
    let mut wrong = Vec::new();
    for shift in [Modifiers::NONE, Modifiers::SHIFT, Modifiers::ALT] {
        let mods = Modifiers::CMD | shift;
        for c in ('a'..='z').chain(['1', '/', ' ', '\u{fc}']) {
            // Alt+V attaches an image, with Cmd as well.
            if c == 'v' && mods.alt {
                continue;
            }
            let key = KeyInput {
                key: Key::Char(c),
                mods,
            };
            let mut app = support::make_app();
            let says = app.key_edits_prompt(key);
            app.handle_key(key).await;
            if says || !app.session.input.is_empty() {
                wrong.push((c, mods, says, app.session.input.clone()));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn test_cancelling_a_turn_does_not_edit_the_prompt() {
    let mut app = app_with_draft();
    let cut = KeyInput {
        key: Key::Char('x'),
        mods: Modifiers::CTRL,
    };
    assert!(app.key_edits_prompt(cut));
    app.session.is_processing = true;
    assert!(!app.key_edits_prompt(cut), "it cancels the turn");
}

#[test]
fn test_actions_that_edit_the_prompt() {
    let app = app_with_draft();
    let edit: Vec<&str> = action_catalog()
        .iter()
        .map(|action| action.id)
        .filter(|id| app.action_edits_prompt(id))
        .collect();
    assert_eq!(edit, ["attach.image", "prompt.editor"]);
    assert!(!app.action_edits_prompt("no.such"));
}
