//! Tests for the clipboard on dialog text fields: the right-click Cut / Copy /
//! Paste / Select all menu every Material text field draws, and the
//! `Ctrl+Shift+V` paste chord outside an egui editor.
//!
//! The dialog tests drive the real window ([`Shell`]) so the key router and
//! dialog pipeline run as they do for a reader: the `Spec create` dialog is an
//! egui overlay, and the `Rename session` field is a bound field of an
//! app-core modal.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::App;
use codemason_app_core::input_field::InputField;
use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::rename_dialog::RenameDialog;
use codemason_gui::Shell;
use codemason_gui::dialogs::rename::NAME_LABEL;
use codemason_gui::dialogs::spec_create::{self, REQUIREMENT_LABEL};
use codemason_gui::keys::default_keymap;
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// A running window whose App was built by `configure`.
fn shell_rig(
    configure: impl FnOnce(&mut App),
) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let app = {
        let _enter = runtime.enter();
        let mut app = support::make_app();
        app.session.session_id = Some("s".to_string());
        configure(&mut app);
        app
    };
    let (_events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let (_logs_tx, logs) = tui_log_channel(64);
    let shell = Shell::new(app)
        .with_keymap(default_keymap(Platform::Linux))
        .with_sources(events, logs, runtime.handle().clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1200.0, 800.0))
        .allow_missing_glyphs()
        .build_ui_state(|ui, shell: &mut Shell| shell.update(ui), shell);
    // A fixed pair of frames: a dialog that animates (the catalogue's loading
    // state) never settles, so the rig never waits for one.
    harness.step();
    harness.step();
    (runtime, harness)
}

/// The text copied to the window's clipboard in the last frame.
fn copied(harness: &Harness<'static, Shell>) -> Vec<String> {
    harness
        .output()
        .platform_output
        .commands
        .iter()
        .filter_map(|command| match command {
            egui::OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// How many paste requests the window made in the last frame.
fn paste_requests(harness: &Harness<'static, Shell>) -> usize {
    harness
        .output()
        .viewport_output
        .values()
        .flat_map(|output| output.commands.iter())
        .filter(|command| matches!(command, egui::ViewportCommand::RequestPaste))
        .count()
}

/// Type `text` into the Spec create dialog's requirement field and select its
/// last `selected` characters with Shift+Left.
fn requirement_selected(harness: &mut Harness<'static, Shell>, text: &str, selected: usize) {
    spec_create::open(&harness.ctx);
    harness.run();
    harness.get_by_label(REQUIREMENT_LABEL).click();
    harness.run();
    harness.get_by_label(REQUIREMENT_LABEL).type_text(text);
    harness.run();
    for _ in 0..selected {
        harness.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::ArrowLeft);
    }
    harness.run();
}

/// The requirement field's text, as it shows it.
fn requirement(harness: &Harness<'static, Shell>) -> Option<String> {
    harness.get_by_label(REQUIREMENT_LABEL).value()
}

#[test]
fn test_spec_create_field_menu_copies_the_selection() {
    let (_runtime, mut harness) = shell_rig(|_| {});
    requirement_selected(&mut harness, "alpha beta", 4);
    assert_eq!(requirement(&harness).as_deref(), Some("alpha beta"));

    harness.get_by_label(REQUIREMENT_LABEL).click_secondary();
    harness.run();
    for label in ["Cut", "Copy", "Paste", "Select all"] {
        assert!(
            harness
                .query_all_by_role_and_label(Role::MenuItem, label)
                .next()
                .is_some(),
            "the field's menu shows {label}"
        );
    }
    harness
        .get_by_role_and_label(Role::MenuItem, "Copy")
        .click();
    harness.step();
    assert_eq!(copied(&harness), ["beta"]);
    harness.run();
    assert_eq!(
        requirement(&harness).as_deref(),
        Some("alpha beta"),
        "Copy leaves the field's text"
    );
}

#[test]
fn test_spec_create_field_menu_select_all_then_copy_takes_everything() {
    let (_runtime, mut harness) = shell_rig(|_| {});
    requirement_selected(&mut harness, "alpha beta", 0);

    harness.get_by_label(REQUIREMENT_LABEL).click_secondary();
    harness.run();
    harness
        .get_by_role_and_label(Role::MenuItem, "Select all")
        .click();
    harness.run();
    harness.get_by_label(REQUIREMENT_LABEL).click_secondary();
    harness.run();
    harness
        .get_by_role_and_label(Role::MenuItem, "Copy")
        .click();
    harness.step();
    assert_eq!(copied(&harness), ["alpha beta"]);
}

#[test]
fn test_spec_create_field_menu_cuts_the_selection() {
    let (_runtime, mut harness) = shell_rig(|_| {});
    requirement_selected(&mut harness, "alpha beta", 4);

    harness.get_by_label(REQUIREMENT_LABEL).click_secondary();
    harness.run();
    harness.get_by_role_and_label(Role::MenuItem, "Cut").click();
    harness.step();
    assert_eq!(copied(&harness), ["beta"]);
    harness.run();
    assert_eq!(
        requirement(&harness).as_deref(),
        Some("alpha "),
        "Cut removes the selected text"
    );
}

#[test]
fn test_spec_create_field_menu_paste_requests_a_paste() {
    let (_runtime, mut harness) = shell_rig(|_| {});
    requirement_selected(&mut harness, "base", 0);

    harness.get_by_label(REQUIREMENT_LABEL).click_secondary();
    harness.run();
    harness
        .get_by_role_and_label(Role::MenuItem, "Paste")
        .click();
    harness.step();
    assert_eq!(paste_requests(&harness), 1, "Paste asks for the clipboard");
    harness.run();

    // The window's answer to that request: the clipboard's text as a paste.
    harness
        .input_mut()
        .events
        .push(egui::Event::Paste(" tail".to_string()));
    harness.run();
    assert_eq!(requirement(&harness).as_deref(), Some("base tail"));
}

#[test]
fn test_ctrl_shift_v_requests_a_paste_in_a_dialog_field() {
    let (_runtime, mut harness) = shell_rig(|_| {});
    requirement_selected(&mut harness, "base", 0);

    let mods = egui::Modifiers::CTRL | egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    harness.input_mut().events.push(egui::Event::Key {
        key: egui::Key::V,
        physical_key: Some(egui::Key::V),
        pressed: true,
        repeat: false,
        modifiers: mods,
    });
    harness.step();
    assert_eq!(
        paste_requests(&harness),
        1,
        "Ctrl+Shift+V asks for the clipboard's text"
    );
    assert_eq!(
        requirement(&harness).as_deref(),
        Some("base"),
        "the chord typed nothing into the field"
    );
    harness.run();

    harness
        .input_mut()
        .events
        .push(egui::Event::Paste(" more".to_string()));
    harness.run();
    assert_eq!(requirement(&harness).as_deref(), Some("base more"));
}

#[test]
fn test_rename_bound_field_menu_cuts_the_selection() {
    let (_runtime, mut harness) = shell_rig(|app| {
        app.sidebar.rename = Some(RenameDialog {
            session_id: "s".to_string(),
            current: "Old title".to_string(),
            name: InputField::with_text("Old title"),
            error: None,
        });
    });
    harness.get_by_label(NAME_LABEL).click();
    harness.run();
    harness.key_press_modifiers(
        egui::Modifiers::CTRL | egui::Modifiers::COMMAND,
        egui::Key::A,
    );
    harness.run();

    // A right-click keeps the selection the menu acts on.
    harness.get_by_label(NAME_LABEL).click_secondary();
    harness.run();
    harness.get_by_role_and_label(Role::MenuItem, "Cut").click();
    harness.step();
    assert_eq!(copied(&harness), ["Old title"]);
    harness.run();
    assert_eq!(
        harness.get_by_label(NAME_LABEL).value().as_deref(),
        Some(""),
        "the edited bound field is cleared"
    );
    let text = harness
        .state()
        .app()
        .sidebar
        .rename
        .as_ref()
        .map(|dialog| dialog.name.text().to_string());
    assert_eq!(text.as_deref(), Some(""), "the App's copy took the cut");
}

#[test]
fn test_provider_dialog_field_menu_pastes_into_the_clicked_field() {
    use codemason_app_core::app::ProviderSetupStep;

    let (_runtime, mut harness) = shell_rig(|app| {
        app.provider_setup = Some(ProviderSetupStep::EnterKey {
            provider_id: "generic_openai".to_string(),
            provider_name: "Generic".to_string(),
            key_field: InputField::with_text("sk-old"),
            endpoint_field: InputField::new(),
            active_field: 0,
            error: None,
        });
    });
    harness.run();
    // Right-clicking the inactive endpoint field makes it the active field, so
    // the menu's Paste lands there rather than in the key field.
    harness
        .get_by_label("Endpoint URL (optional)")
        .click_secondary();
    harness.run();
    let active = match harness.state().app().provider_setup.as_ref() {
        Some(ProviderSetupStep::EnterKey { active_field, .. }) => Some(*active_field),
        _ => None,
    };
    assert_eq!(active, Some(1), "the right-clicked field is active");
    harness
        .get_by_role_and_label(Role::MenuItem, "Paste")
        .click();
    harness.step();
    assert_eq!(paste_requests(&harness), 1, "Paste asks for the clipboard");
    harness.run();

    harness
        .input_mut()
        .events
        .push(egui::Event::Paste("https://api.example.test".to_string()));
    harness.run();
    let Some(ProviderSetupStep::EnterKey {
        key_field,
        endpoint_field,
        ..
    }) = harness.state().app().provider_setup.as_ref()
    else {
        panic!("still entering the key");
    };
    assert_eq!(endpoint_field.text(), "https://api.example.test");
    assert_eq!(key_field.text(), "sk-old", "the key field is untouched");
}

/// The connector catalogue's search query, as the browser holds it.
fn store_query(harness: &Harness<'static, Shell>) -> Option<String> {
    harness
        .state()
        .app()
        .connector_store
        .as_ref()
        .map(|browser| browser.query.clone())
}

#[test]
fn test_connector_store_search_field_takes_paste_and_its_menu() {
    let search_label = codemason_gui::dialogs::stores::connector::LOOK.search_placeholder;
    let (_runtime, mut harness) = shell_rig(|app| {
        app.connector_store = Some(codemason_connectors::CatalogueBrowser::new("", false));
    });
    // The catalogue panel keeps repainting while it shows its loading state, so
    // the test drives a fixed number of frames instead of waiting to settle.
    let steps = |harness: &mut Harness<'static, Shell>, count: usize| {
        for _ in 0..count {
            harness.step();
        }
    };
    steps(&mut harness, 4);

    // Ctrl+V arrives as the paste event alone, and the painted search field
    // takes it as the characters it carries.
    harness
        .input_mut()
        .events
        .push(egui::Event::Paste("git".to_string()));
    steps(&mut harness, 4);
    assert_eq!(store_query(&harness).as_deref(), Some("git"));

    harness.get_by_label(search_label).click_secondary();
    steps(&mut harness, 4);
    for item in ["Cut", "Copy"] {
        assert!(
            harness
                .get_by_role_and_label(Role::MenuItem, item)
                .accesskit_node()
                .is_disabled(),
            "{item} needs a selection the search field has none of"
        );
    }
    harness
        .get_by_role_and_label(Role::MenuItem, "Paste")
        .click();
    harness.step();
    assert_eq!(
        paste_requests(&harness),
        1,
        "menu Paste asks for the clipboard"
    );
    steps(&mut harness, 2);

    harness
        .input_mut()
        .events
        .push(egui::Event::Paste("hub".to_string()));
    steps(&mut harness, 4);
    assert_eq!(store_query(&harness).as_deref(), Some("github"));
}
