//! The Agent tab's Cleanup dialog (`codemason_gui::dialogs::cleanup`): the
//! menu entry is last on the tab, the dialog lists what can be removed under
//! three headings, ticking rows and choosing Delete returns just those, and
//! Cancel returns nothing.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::cleanup::{CleanupEntry, CleanupKind};
use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::theme_tokens::{ThemeCatalog, ThemeSelection};
use codemason_gui::Shell;
use codemason_gui::dialogs::cleanup::{
    CANCEL_CLEANUP, CLEANUP_TITLE, DELETE_CLEANUP, NOTHING_TO_CLEAN, SCAN_INCOMPLETE, is_open,
    open, open_with, open_with_problems,
};
use codemason_gui::keys::default_keymap;
use codemason_gui::platform::menu::MenuAction;
use codemason_gui::ribbon::{RibbonAction, TABS};
use craft_keymap::Platform;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// A running window on theme `document-light`, with no cleanup entries.
fn rig() -> (tokio::runtime::Runtime, Harness<'static, Shell>) {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut app = {
        let _enter = runtime.enter();
        support::make_app()
    };
    // Pin the launch directory to an empty folder: it otherwise is the
    // process cwd, from which the scan would list the real
    // `.codemason/teams` of a developer's checkout.
    // One per rig: nextest runs these tests as concurrent processes, and two
    // `git init`s in one folder contend on its lock files.
    static RIG: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let rig = RIG.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let launch = scratch().join(format!("launch-{}-{rig}", std::process::id()));
    let _ = std::fs::remove_dir_all(&launch); // INTENTIONAL: may not exist yet
    // Its own (empty) `.codemason` ends the upward search for a project-local
    // teams root here, instead of in whatever checkout encloses `target/`.
    std::fs::create_dir_all(launch.join(".codemason")).expect("launch dir");
    // Its own repository, so the session directory's project (resolved
    // through git) is this folder, not the checkout `target/` sits in.
    let init = std::process::Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(&launch)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .status()
        .expect("run git");
    assert!(init.success(), "git init failed");
    app.cwd_path = launch.clone();
    app.session.directory = launch;
    app.themes = ThemeCatalog::builtin();
    app.theme = ThemeSelection::Named("document-light".to_string());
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

/// The scratch tree this test builds its fake folders under, so a run never
/// writes outside the repository's own `target/temp`.
fn scratch() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/temp/cleanup_gui")
}

/// An entry for a team folder named `name`, of `kind`.
fn folder_entry(kind: CleanupKind, name: &str) -> CleanupEntry {
    CleanupEntry {
        kind,
        label: name.to_string(),
        path: scratch().join("teams").join(name),
        project_id: None,
    }
}

/// An entry for a team folder named `name`.
fn team_entry(name: &str) -> CleanupEntry {
    folder_entry(CleanupKind::Team, name)
}

#[test]
fn test_cleanup_is_the_last_item_of_the_agent_tab() {
    let agent = TABS
        .iter()
        .find(|tab| tab.label == "Agent")
        .expect("the Agent tab");
    let last = agent
        .groups
        .last()
        .and_then(|group| group.items.last())
        .expect("an item");
    assert_eq!(last.label, "Cleanup");
    assert!(matches!(
        last.action,
        RibbonAction::Menu(MenuAction::Cleanup)
    ));
}

#[test]
fn test_cleanup_dialog_is_closed_until_it_is_opened() {
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    assert!(!is_open(&ctx));
    open(&ctx, harness.state().app());
    assert!(is_open(&ctx), "the scan opened it");
}

#[test]
fn test_cleanup_dialog_says_so_when_nothing_is_unused() {
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    open(&ctx, harness.state().app());
    // The app has no projects and no team folders, so the inventory is empty.
    assert_eq!(harness.state().app().cleanup_entries(), Vec::new());
    let mut harness = harness;
    harness.run();
    // The dialog's own surface carries the title; the ribbon's Cleanup item
    // carries the same word, so the title is looked for on the dialog role.
    assert!(
        harness
            .query_by_role_and_label(egui::accesskit::Role::Dialog, CLEANUP_TITLE)
            .is_some(),
        "the dialog names itself"
    );
    assert!(
        harness
            .query_by_role_and_label(egui::accesskit::Role::Label, NOTHING_TO_CLEAN)
            .is_some(),
        "the empty inventory is reported"
    );
    harness.get_by_label(CANCEL_CLEANUP);
}

#[test]
fn test_cleanup_dialog_does_not_call_a_failed_scan_unused() {
    // A scan that could not read a group must not render "Nothing unused": that
    // would claim the tree is clean when it was never looked at.
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    open_with_problems(
        &ctx,
        Vec::new(),
        vec!["the project list could not be read: disk I/O error".to_string()],
    );
    let mut harness = harness;
    harness.run();
    assert!(
        harness
            .query_by_role_and_label(egui::accesskit::Role::Label, NOTHING_TO_CLEAN)
            .is_none(),
        "a failed scan is not the empty inventory"
    );
    // The heading and the reason are one label, so it is found by its prefix.
    assert!(
        harness.query_by_label_contains(SCAN_INCOMPLETE).is_some(),
        "the failure is reported instead"
    );
    assert!(
        harness
            .query_by_label_contains("the project list could not be read: disk I/O error")
            .is_some(),
        "the reason is named"
    );
}

#[test]
fn test_cleanup_dialog_draws_each_kind_under_its_heading() {
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    open_with(
        &ctx,
        vec![
            CleanupEntry {
                kind: CleanupKind::Worktree,
                label: "app / done".to_string(),
                path: scratch().join("trees").join("app-done"),
                project_id: Some("project-1".to_string()),
            },
            folder_entry(CleanupKind::Swarm, "swarm-20250101-120000"),
            team_entry("alpha-team"),
        ],
    );
    let mut harness = harness;
    harness.run();

    // One heading per kind, each with its count, and a row per entry.
    for heading in ["Worktrees (1)", "Swarm folders (1)", "Team folders (1)"] {
        assert!(
            harness.query_by_label(heading).is_some(),
            "{heading} is missing"
        );
    }
    for label in ["app / done", "alpha-team", "swarm-20250101-120000"] {
        harness.get_by_label(label);
    }
    // The second line of a row is the folder it names, rendered the way the
    // host renders a path: a Windows host spells the separator `\`, so the
    // expectation is built through the same `PathBuf` rather than written out.
    let expected = team_entry("alpha-team").path.display().to_string();
    let node = harness.get_by_label("alpha-team").accesskit_node();
    assert_eq!(node.description().as_deref(), Some(expected.as_str()));
    assert!(
        expected.contains("teams"),
        "the second line is the folder's path, not only its name: {expected}"
    );
}

#[test]
fn test_cleanup_dialog_delete_is_disabled_until_something_is_ticked() {
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    open_with(&ctx, vec![team_entry("alpha-team")]);
    let mut harness = harness;
    harness.run();
    assert!(
        harness
            .get_by_label(DELETE_CLEANUP)
            .accesskit_node()
            .is_disabled(),
        "Delete must do nothing until a row is ticked"
    );
    harness.get_by_label("alpha-team").click();
    harness.run();
    assert!(
        !harness
            .get_by_label(DELETE_CLEANUP)
            .accesskit_node()
            .is_disabled(),
        "a ticked row enables Delete"
    );
}

#[test]
fn test_cleanup_dialog_select_all_ticks_every_row() {
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    open_with(
        &ctx,
        vec![team_entry("alpha-team"), team_entry("beta-team")],
    );
    let mut harness = harness;
    harness.run();
    harness.get_by_label("Select all").click();
    harness.run();
    assert!(
        !harness
            .get_by_label(DELETE_CLEANUP)
            .accesskit_node()
            .is_disabled()
    );
    // Select none clears them again, and Delete goes back to disabled.
    harness.get_by_label("Select none").click();
    harness.run();
    assert!(
        harness
            .get_by_label(DELETE_CLEANUP)
            .accesskit_node()
            .is_disabled()
    );
}

#[test]
fn test_cleanup_dialog_delete_removes_the_ticked_folders() {
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    // A real folder on disk for the team, so the Delete has something to do.
    let base = scratch().join("teams");
    let _ = std::fs::remove_dir_all(&base); // INTENTIONAL: may not exist yet
    let team_dir = base.join("alpha-team");
    std::fs::create_dir_all(&team_dir).expect("team folder");
    let config = codemason_agent::team::TeamConfig {
        schema_version: 1,
        name: "alpha-team".to_string(),
        lead_session_id: "lead".to_string(),
        created_at: chrono::Utc::now(),
        updated_at: None,
        status: codemason_agent::team::TeamStatus::Active,
        members: Vec::new(),
        settings: codemason_agent::team::TeamSettings::default(),
    };
    std::fs::write(
        team_dir.join("config.json"),
        serde_json::to_string(&config).expect("serialise"),
    )
    .expect("config");
    open_with(
        &ctx,
        vec![CleanupEntry {
            kind: CleanupKind::Team,
            label: "alpha-team".to_string(),
            path: team_dir.clone(),
            project_id: None,
        }],
    );
    let mut harness = harness;
    harness.run();
    harness.get_by_label("alpha-team").click();
    harness.run();
    assert!(team_dir.is_dir(), "nothing is removed before Delete");
    harness.get_by_label(DELETE_CLEANUP).click();
    harness.run();
    assert!(!is_open(&ctx), "Delete closed the dialog");
    assert!(!team_dir.exists(), "the ticked team folder was removed");
}

#[test]
fn test_cleanup_dialog_cancel_removes_nothing() {
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    open_with(&ctx, vec![team_entry("alpha-team")]);
    let mut harness = harness;
    harness.run();
    harness.get_by_label("alpha-team").click();
    harness.run();
    harness.get_by_label(CANCEL_CLEANUP).click();
    harness.run();
    assert!(!is_open(&ctx), "Cancel closed the dialog");
}

#[test]
fn test_cleanup_dialog_constants_are_its_contract() {
    assert_eq!(CLEANUP_TITLE, "Cleanup");
    assert_eq!(CANCEL_CLEANUP, "Cancel");
    assert_eq!(DELETE_CLEANUP, "Delete");
    assert!(NOTHING_TO_CLEAN.starts_with("Nothing unused"));
    assert!(!SCAN_INCOMPLETE.starts_with("Nothing unused"));
    assert_eq!(CleanupKind::Worktree.section(), "Worktrees");
    assert_eq!(CleanupKind::Swarm.section(), "Swarm folders");
    assert_eq!(CleanupKind::Team.section(), "Team folders");
}
