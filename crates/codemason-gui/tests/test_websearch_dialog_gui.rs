//! The `Config > Setup > Websearch` dialog: the entry that opens it, one card
//! per search engine with its switch and its fields, the eye on the API key
//! fields, and the save that writes them into the config file.
//!
//! The dialog is driven through the window where the entry matters (the ribbon
//! tab and its Websearch button) and opened directly with a snapshot where a
//! particular card is under test, so a test never depends on the developer's own
//! `codemason.json`.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::{App, WebsearchSettings};
use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::theme_tokens::{ThemeCatalog, ThemeSelection};
use codemason_config::Config;
use codemason_gui::Shell;
use codemason_gui::dialogs::websearch::{CANCEL, ENABLED, SAVE, TITLE, is_open, open};
use codemason_gui::keys::default_keymap;
use codemason_gui::platform::menu::MenuAction;
use codemason_gui::ribbon::{HOME_TAB, RibbonAction, TABS};
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// A config with a stored key for every keyed engine, and the polite-pool
/// address set.
fn configured() -> Config {
    let mut config = Config::default();
    config.langsearch_api_key = Some("ls-stored".to_string());
    config.tavily_api_key = Some("tvly-SECRETMIDDLE-stored".to_string());
    config.perplexity_api_key = Some("pplx-stored".to_string());
    config.exa_api_key = Some("exa-stored".to_string());
    config.serper_api_key = Some("serper-stored".to_string());
    config.openalex_email = Some("reader@example.com".to_string());
    config
}

/// A running window on the built-in light theme, with the window frame drawn by
/// egui (no native menu) so the ribbon is what a click reaches.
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

/// A running window with the dialog open on `settings`.
fn rig_open(settings: WebsearchSettings) -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let (runtime, mut harness) = rig_configured(|_| {});
    let ctx = harness.ctx.clone();
    open(&ctx, settings);
    harness.run();
    (runtime, harness)
}

/// The card labels, in the order the dialog draws them.
fn card_labels() -> Vec<&'static str> {
    vec![
        "OpenAlex",
        "Wikipedia",
        "LangSearch",
        "Tavily",
        "Perplexity",
        "Exa",
        "Serper",
    ]
}

/// Bring the widget labelled `label` into view and let the frame settle, so a
/// click on a card that starts below the dialog's card list lands on it.
fn scrolled_to(harness: &mut Harness<'static, Shell>, label: &str) {
    harness.get_by_label(label).scroll_to_me();
    harness.run();
}

/// The `index`th card's enable checkbox, clicked, and the frame settled.
fn toggle_switch(harness: &mut Harness<'static, Shell>, index: usize) {
    let first = harness
        .query_all_by_label(ENABLED)
        .nth(index)
        .unwrap_or_else(|| panic!("card {index} has no enable checkbox"));
    first.scroll_to_me();
    harness.run();
    let node = harness
        .query_all_by_label(ENABLED)
        .nth(index)
        .unwrap_or_else(|| panic!("card {index} has no enable checkbox"));
    node.click();
    harness.run();
}

#[test]
fn test_config_tab_sits_after_file_with_websearch_in_a_setup_group() {
    let labels: Vec<&str> = TABS.iter().map(|t| t.label).collect();
    assert_eq!(
        labels.first().copied(),
        Some("File"),
        "File is still the first tab: {labels:?}"
    );
    assert_eq!(
        labels.get(1).copied(),
        Some("Config"),
        "Config follows File: {labels:?}"
    );
    assert_eq!(
        HOME_TAB, 2,
        "Home follows File and Config, so the ribbon still opens on it"
    );

    let config = TABS.get(1).expect("Config tab");
    let group = config.groups.first().expect("a group on the Config tab");
    assert_eq!(group.label, "Setup", "the entry sits in a Setup group");
    let item = group.items.first().expect("an entry in Setup");
    assert_eq!(item.label, "Websearch");
    assert!(
        matches!(item.action, RibbonAction::Menu(MenuAction::Websearch)),
        "the entry opens the Websearch dialog"
    );
}

#[test]
fn test_the_config_tab_opens_the_websearch_dialog() {
    let (_runtime, mut harness) = rig_configured(|_| {});
    assert!(!is_open(&harness.ctx), "the dialog starts closed");

    harness.get_by_label("Config").click();
    harness.run();
    harness.get_by_label("Websearch").click();
    harness.run();

    assert!(is_open(&harness.ctx), "the entry opens the dialog");
    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, TITLE)
            .is_some(),
        "the dialog is titled {TITLE}"
    );
}

#[test]
fn test_an_unreadable_config_leaves_nothing_to_edit_or_save() {
    // The file a save would rewrite cannot be read. Falling back to the compiled
    // defaults would show every engine on with no keys, and saving one checkbox
    // from that would overwrite the credentials the file still holds.
    let config = support::scratch_config_target();
    let (_runtime, mut harness) = rig_configured(|_| {});
    // Written after the window exists: the snapshot is read when the entry is
    // pressed, which is what a reader who broke the file and retried would see.
    std::fs::write(config.path(), "{\"tavily_api_key\": ").expect("seed a broken config");

    harness.get_by_label("Config").click();
    harness.run();
    harness.get_by_label("Websearch").click();
    harness.run();

    assert!(
        is_open(&harness.ctx),
        "the dialog opens, so the reason can be read"
    );
    assert_eq!(
        harness.query_all_by_label(ENABLED).count(),
        0,
        "no engine can be edited when the file holding its switch could not be read"
    );
    assert!(
        harness.get_by_label(SAVE).accesskit_node().is_disabled(),
        "Save is refused: there is no snapshot it could write"
    );
    assert!(
        harness.query_by_label_contains("cannot read").is_some(),
        "the dialog names the file it could not read"
    );
    assert_eq!(
        std::fs::read_to_string(config.path()).expect("read the config"),
        "{\"tavily_api_key\": ",
        "nothing was written over the unreadable file"
    );
}

#[test]
fn test_every_engine_has_a_card_with_a_switch() {
    let (_runtime, harness) = rig_open(WebsearchSettings::from_config(&Config::default()));
    for name in card_labels() {
        assert!(
            harness.query_all_by_label(name).count() >= 1,
            "{name}'s card is listed"
        );
    }
    assert_eq!(
        harness.query_all_by_label(ENABLED).count(),
        card_labels().len(),
        "each card carries its own enable checkbox"
    );
}

#[test]
fn test_a_card_shows_the_key_already_stored_and_the_eye_opens_it() {
    let (_runtime, mut harness) = rig_open(WebsearchSettings::from_config(&configured()));

    // Masked: a password input reports no value at all, so the key is not on
    // screen.
    assert!(
        harness
            .query_by_role_and_label(Role::PasswordInput, "Tavily API key")
            .is_some(),
        "the key field opens masked"
    );

    // The eye opens it, and the field then reads as the key the file holds.
    scrolled_to(&mut harness, "Show Tavily API key");
    harness.get_by_label("Show Tavily API key").click();
    harness.run();
    let shown = harness
        .get_by_role_and_label(Role::TextInput, "Tavily API key")
        .accesskit_node()
        .value()
        .unwrap_or_default();
    assert_eq!(
        shown, "tvly-SECRETMIDDLE-stored",
        "the dialog shows the value already in the config file"
    );

    // And masks it again.
    scrolled_to(&mut harness, "Hide Tavily API key");
    harness.get_by_label("Hide Tavily API key").click();
    harness.run();
    assert!(
        harness
            .query_by_role_and_label(Role::PasswordInput, "Tavily API key")
            .is_some(),
        "the eye masks the key again"
    );
}

#[test]
fn test_the_openalex_card_carries_the_polite_pool_address() {
    let (_runtime, harness) = rig_open(WebsearchSettings::from_config(&configured()));
    let email = harness
        .get_by_role_and_label(Role::TextInput, "OpenAlex polite-pool email")
        .accesskit_node()
        .value()
        .unwrap_or_default();
    assert_eq!(
        email, "reader@example.com",
        "the stored polite-pool address is shown"
    );
    assert!(
        harness
            .query_by_role_and_label(Role::PasswordInput, "OpenAlex API key")
            .is_none(),
        "OpenAlex needs no key, so its card carries no key field"
    );
}

#[test]
fn test_a_switched_off_engine_reads_as_off() {
    let mut config = Config::default();
    config.websearch.set_enabled("wikipedia", false);
    let (_runtime, harness) = rig_open(WebsearchSettings::from_config(&config));
    let toggled: Vec<Option<bool>> = harness
        .query_all_by_label(ENABLED)
        .map(|node| {
            node.accesskit_node()
                .toggled()
                .map(|t| t == egui::accesskit::Toggled::True)
        })
        .collect();
    assert_eq!(
        toggled,
        vec![
            Some(true),
            Some(false),
            Some(true),
            Some(true),
            Some(true),
            Some(true),
            Some(true)
        ],
        "Wikipedia's box is clear and the rest are ticked, in card order"
    );
}

#[test]
fn test_save_is_enabled_only_once_something_changed() {
    let (_runtime, mut harness) = rig_open(WebsearchSettings::from_config(&Config::default()));
    assert!(
        harness.get_by_label(SAVE).accesskit_node().is_disabled(),
        "an untouched snapshot has nothing to save"
    );

    // The second card is Wikipedia's.
    toggle_switch(&mut harness, 1);
    assert!(
        !harness.get_by_label(SAVE).accesskit_node().is_disabled(),
        "flipping a switch gives the dialog something to save"
    );
}

#[test]
fn test_cancel_closes_without_writing() {
    // The write target is a process-global; the guard holds the lock for the
    // whole test and restores the previous target on drop.
    let config = support::scratch_config_target();
    std::fs::write(config.path(), r#"{"username":"alice"}"#).expect("seed the config file");

    let mut settings = WebsearchSettings::from_config(&Config::default());
    for engine in &mut settings.engines {
        if engine.id == "tavily" {
            engine.api_key = "tvly-typed".to_string();
        }
    }
    let (_runtime, mut harness) = rig_open(settings);

    harness.get_by_label(CANCEL).click();
    harness.run();
    assert!(!is_open(&harness.ctx), "Cancel closes the dialog");
    let written: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(config.path()).expect("the seeded file is still there"),
    )
    .expect("parse the config file");
    assert!(
        written.get("tavily_api_key").is_none(),
        "Cancel writes nothing: {written}"
    );
}

#[test]
fn test_save_writes_the_switch_and_the_key() {
    let config = support::scratch_config_target();
    std::fs::write(config.path(), r#"{"username":"alice","theme":"nord"}"#)
        .expect("seed the config file");

    let (_runtime, mut harness) = rig_open(WebsearchSettings::from_config(&Config::default()));

    // Turn Wikipedia off, and type a key into Tavily's field; both go through
    // the dialog's own controls, so the save writes what the reader chose.
    toggle_switch(&mut harness, 1);
    scrolled_to(&mut harness, "Tavily API key");
    harness
        .get_by_role_and_label(Role::PasswordInput, "Tavily API key")
        .click();
    harness.run();
    harness
        .get_by_role_and_label(Role::PasswordInput, "Tavily API key")
        .type_text("tvly-typed");
    harness.run();

    harness.get_by_label(SAVE).click();
    harness.run();
    assert!(!is_open(&harness.ctx), "Save closes the dialog");

    let written: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(config.path()).expect("read the saved config"),
    )
    .expect("parse the saved config");
    assert_eq!(
        written["tavily_api_key"], "tvly-typed",
        "the key typed into the dialog is stored: {written}"
    );
    assert_eq!(
        written["websearch"]["disabled_engines"],
        serde_json::json!(["wikipedia"]),
        "the switch turned off is stored: {written}"
    );
    assert_eq!(written["username"], "alice", "unrelated keys survive");
    assert_eq!(written["theme"], "nord", "unrelated keys survive");
}

#[test]
fn test_a_save_that_cannot_write_stays_open_with_its_reason() {
    // The write target is a process-global; the guard holds the lock, and this
    // test then points the target at a path whose parent is a regular file, so
    // the save cannot create the directory. env-isolation: the guard from
    // scratch_config_target() holds the binary-wide global_env_lock.
    let _guard = support::scratch_config_target();
    let blocker = codemason_app_core::app::workspace_scratch_dir().join("websearch-blocker");
    std::fs::write(&blocker, b"not a directory").expect("write the blocking file");
    codemason_config::Config::set_config_write_target(Some(blocker.join("codemason.json")));

    let (_runtime, mut harness) = rig_open(WebsearchSettings::from_config(&Config::default()));
    // Give the dialog something to save, so the write is attempted.
    toggle_switch(&mut harness, 0);

    harness.get_by_label(SAVE).click();
    harness.run();
    assert!(
        is_open(&harness.ctx),
        "a refused save keeps the dialog open so the edits are not lost"
    );
    assert!(
        harness
            .query_by_label_contains(&format!("create {}", blocker.display()))
            .is_some(),
        "the refusal names the path it could not write"
    );
}

/// The dialog names the file that it saves to: the `--config` file, if there is one.
#[test]
fn test_the_dialog_names_the_file_it_saves_to() {
    let config = support::scratch_config_target();
    let file = config.path().display().to_string();
    let (_runtime, mut harness) = rig_open(WebsearchSettings::from_config(&configured()));
    let saved = format!("stored in the --config file {file}.");
    assert!(harness.query_by_label_contains(&saved).is_some());

    codemason_config::Config::set_config_write_target(None);
    harness.run();
    let saved = "stored in the user-global codemason.json.";
    assert!(harness.query_by_label_contains(saved).is_some());
}
