//! The `Config > Setup > Dirs` dialog: the entry that opens it, the roots it
//! lists, and adding a folder from the native picker.
//!
//! The dialog is driven through the window where the entry matters (the ribbon
//! tab and its Dirs button) and opened directly with a roots snapshot where a
//! particular list is under test, so a test never depends on the developer's own
//! `codemason.json`.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::DirsSettings;
use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::theme_tokens::{ThemeCatalog, ThemeSelection};
use codemason_config::dir_lists;
use codemason_gui::Shell;
use codemason_gui::dialogs::dirs::{ADD_FOLDER, EMPTY, REMOVE, TEST, TITLE, is_open, open};
use codemason_gui::keys::default_keymap;
use codemason_gui::platform::menu::MenuAction;
use codemason_gui::ribbon::{RibbonAction, TABS};
use craft_dialogs::{Answer, Kind, Request};
use craft_keymap::Platform;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// A running window on the built-in light theme, with the window frame drawn by
/// egui (no native menu) so the ribbon is what a click reaches.
fn rig() -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    app.themes = ThemeCatalog::builtin();
    app.theme = ThemeSelection::Named("codemason-light".to_string());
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

/// Click the ribbon's Config tab, then its Dirs entry.
fn open_dirs_via_ribbon(harness: &mut Harness<'static, Shell>) {
    harness.get_by_label("Config").click();
    harness.run();
    harness.get_by_label("Dirs").click();
    harness.run();
}

#[test]
fn test_config_tab_setup_group_lists_websearch_then_dirs() {
    let config = TABS
        .iter()
        .find(|tab| tab.label == "Config")
        .expect("the Config tab");
    let group = config.groups.first().expect("a group on the Config tab");
    assert_eq!(group.label, "Setup", "both entries sit in the Setup group");
    let labels: Vec<&str> = group.items.iter().map(|item| item.label).collect();
    assert_eq!(
        labels,
        vec!["Websearch", "Dirs"],
        "Dirs follows Websearch in Config > Setup"
    );
    assert!(
        matches!(group.items[1].action, RibbonAction::Menu(MenuAction::Dirs)),
        "the Dirs entry opens the Dirs dialog"
    );
}

#[test]
fn test_the_config_tab_opens_the_dirs_dialog() {
    let (_runtime, mut harness) = rig();
    assert!(!is_open(&harness.ctx), "the dialog starts closed");

    open_dirs_via_ribbon(&mut harness);

    assert!(is_open(&harness.ctx), "the entry opens the dialog");
    assert!(
        harness
            .query_by_role_and_label(Role::Dialog, TITLE)
            .is_some(),
        "the dialog is titled {TITLE}"
    );
}

#[test]
fn test_the_dialog_lists_every_existing_root() {
    let _global =
        support::scratch_global_config(r#"{"dirs":{"allowed_roots":["/srv/alpha","/srv/beta"]}}"#);
    dir_lists::load_from_config();
    let (_runtime, mut harness) = rig();

    open_dirs_via_ribbon(&mut harness);

    for root in ["/srv/alpha", "/srv/beta"] {
        assert!(
            harness.query_all_by_label(root).count() >= 1,
            "the configured root {root} is listed"
        );
    }
    assert!(
        harness.query_by_label(EMPTY).is_none(),
        "the empty-state line is not drawn beside real roots"
    );
}

#[test]
fn test_the_dialog_says_when_no_root_is_configured() {
    let _global = support::scratch_global_config("{}");
    dir_lists::load_from_config();
    let (_runtime, mut harness) = rig();

    open_dirs_via_ribbon(&mut harness);

    assert!(
        harness.query_by_label(EMPTY).is_some(),
        "an empty list says only the launch directory is allowed"
    );
}

#[test]
fn test_adding_a_folder_writes_the_root_and_lists_it_at_once() {
    let global = support::scratch_global_config(r#"{"username":"alice"}"#);
    dir_lists::load_from_config();
    let scratch = support::Scratch::new();
    let folder = scratch.dir().join("trusted-root");
    std::fs::create_dir_all(&folder).expect("create the folder");
    let folder_text = folder.display().to_string();

    let (_runtime, mut harness) = rig();
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::<Request>::new()));
    let recorded = std::rc::Rc::clone(&seen);
    let picked = folder.clone();
    harness
        .state_mut()
        .set_file_dialog_override(Some(Box::new(move |request: &Request| {
            recorded.borrow_mut().push(request.clone());
            Answer::Paths(vec![picked.clone()])
        })));

    open_dirs_via_ribbon(&mut harness);
    harness.get_by_label(ADD_FOLDER).click();
    harness.run();

    let requests = seen.borrow();
    assert_eq!(requests.len(), 1, "one folder dialog was asked");
    let Request::File(dialog) = &requests[0] else {
        panic!("a file dialog was asked: {:?}", requests[0]);
    };
    assert_eq!(dialog.kind, Kind::Folder, "the picker chooses a folder");
    drop(requests);

    // The picked folder is saved into the user-global config without losing a
    // key the dialog does not own.
    let written: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(global.path()).expect("read the user config"),
    )
    .expect("parse the user config");
    assert_eq!(
        written["dirs"]["allowed_roots"],
        serde_json::json!([folder_text]),
        "the folder is written under dirs.allowed_roots: {written}"
    );
    assert_eq!(
        written["username"], "alice",
        "the keys the dialog does not own are kept: {written}"
    );

    // The dialog lists the new root at once, without reopening.
    assert!(is_open(&harness.ctx), "the dialog stays open");
    assert!(
        harness.query_all_by_label(&folder_text).count() >= 1,
        "the added root is listed at once"
    );
    assert_eq!(
        dir_lists::get_allowed_roots(),
        vec![folder_text],
        "the runtime directory lists report the new root at once"
    );
}

#[test]
fn test_removing_a_root_takes_it_out_of_the_config_and_the_list() {
    let global =
        support::scratch_global_config(r#"{"dirs":{"allowed_roots":["/srv/alpha","/srv/beta"]}}"#);
    dir_lists::load_from_config();
    let (_runtime, mut harness) = rig();

    open_dirs_via_ribbon(&mut harness);
    assert!(
        harness.query_all_by_label(REMOVE).count() == 2,
        "every root carries its own Remove button"
    );
    harness
        .query_all_by_label(REMOVE)
        .next()
        .expect("a Remove button")
        .click();
    harness.run();

    let written: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(global.path()).expect("read the user config"),
    )
    .expect("parse the user config");
    assert_eq!(
        written["dirs"]["allowed_roots"],
        serde_json::json!(["/srv/beta"]),
        "the removed root is gone from the user config: {written}"
    );
    assert_eq!(
        dir_lists::get_allowed_roots(),
        vec!["/srv/beta"],
        "the runtime directory lists drop the root at once"
    );
    assert!(
        harness.query_by_label("/srv/alpha").is_none(),
        "the dialog drops the removed root at once"
    );
    assert!(
        harness.query_by_label("/srv/beta").is_some(),
        "the other root stays listed"
    );
}

#[test]
fn test_testing_a_root_reports_ok_and_a_denylist_block() {
    let _global = support::scratch_global_config("{}");
    dir_lists::load_from_config();
    let scratch = support::Scratch::new();
    std::fs::create_dir_all(scratch.dir()).expect("folder exists");
    // The first root exists so Test can pass; the second is a folder the
    // built-in denylist blocks and that exists on this OS.
    let (blocked, pattern) = if cfg!(windows) {
        ("C:/Windows", "C:/Windows/**")
    } else {
        ("/etc", "/etc/**")
    };
    let ok_root = scratch.dir().display().to_string();
    let (_runtime, mut harness) = rig();
    // Seed the dialog directly with a root that exists and one blocked by the
    // built-in denylist.
    let ctx = harness.ctx.clone();
    open(
        &ctx,
        DirsSettings {
            allowed_roots: vec![ok_root.clone(), blocked.to_string()],
        },
    );
    harness.run();

    // Test both rows: the first passes, the second is blocked.
    assert!(
        harness.query_all_by_label(TEST).count() == 2,
        "every root carries its own Test button"
    );
    harness
        .query_all_by_label(TEST)
        .next()
        .expect("Test")
        .click();
    harness.run();
    assert!(
        harness
            .query_by_label_contains("OK: this folder and typical files directly in it")
            .is_some(),
        "an unblocked folder reports OK"
    );
    harness
        .query_all_by_label(TEST)
        .nth(1)
        .expect("Test")
        .click();
    harness.run();
    assert!(
        harness.query_by_label_contains(pattern).is_some(),
        "a blocked folder names the denylist pattern {pattern}"
    );
}

#[test]
fn test_an_opened_dialog_draws_the_roots_it_was_given() {
    let (_runtime, mut harness) = rig();
    let ctx = harness.ctx.clone();
    open(
        &ctx,
        DirsSettings {
            allowed_roots: vec!["/srv/given".to_string()],
        },
    );
    harness.run();
    assert!(
        harness.query_all_by_label("/srv/given").count() >= 1,
        "the dialog draws the snapshot it was opened on"
    );
    // The snapshot passed in is what the dialog lists, not the ambient config.
    assert!(
        harness.query_by_label(EMPTY).is_none(),
        "one root is listed, so the empty state is not drawn"
    );
}

/// A long path wraps beside its buttons and does not run under them, and a
/// short one is level with them.
#[test]
fn test_a_long_root_stays_clear_of_its_buttons() {
    let (_runtime, mut harness) = rig();
    let long = format!("/srv/{}/end", "a-long-folder-name/".repeat(8));
    let ctx = harness.ctx.clone();
    for (root, wraps) in [(long.as_str(), true), ("/srv/short", false)] {
        let allowed_roots = vec![root.to_string()];
        open(&ctx, DirsSettings { allowed_roots });
        harness.run();
        let path = harness.get_by_label(root).rect();
        let button = harness.get_by_label(TEST).rect();
        assert!(path.right() <= button.left(), "{path:?} {button:?}");
        assert_eq!(path.height() > button.height(), wraps, "{path:?}");
        if !wraps {
            let off = path.center().y - button.center().y;
            assert!(off.abs() <= 1.0, "{path:?} {button:?}");
        }
    }
}

/// The dialog names the file that it saves to, which is the `--config` file
/// when there is one.
#[test]
fn test_the_dialog_names_the_file_it_saves_to() {
    let config = support::scratch_config_target();
    let file = config.path().display().to_string();
    let (_runtime, mut harness) = rig();
    let ctx = harness.ctx.clone();
    let allowed_roots = vec!["/srv/elsewhere".to_string()];
    open(&ctx, DirsSettings { allowed_roots });
    harness.run();
    let saved = format!("saved in the --config file {file} under");
    assert!(harness.query_by_label_contains(&saved).is_some());

    harness.get_by_label(REMOVE).click();
    harness.run();
    let missing = format!("is not set in the --config file {file}");
    assert!(harness.query_by_label_contains(&missing).is_some());

    codemason_config::Config::set_config_write_target(None);
    harness.run();
    let saved = "saved in the user-global codemason.json under";
    assert!(harness.query_by_label_contains(saved).is_some());
}
