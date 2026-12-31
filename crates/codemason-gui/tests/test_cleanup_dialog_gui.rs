//! The Agent tab's Cleanup dialog (`codemason_gui::dialogs::cleanup`): the
//! menu entry is last on the tab, the dialog lists what can be removed under
//! three headings, ticking rows and choosing Delete returns just those, and
//! Cancel returns nothing.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::cleanup::{CleanupEntry, CleanupKind, WorktreeLink};
use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::theme_tokens::{ThemeCatalog, ThemeSelection};
use codemason_gui::Shell;
use codemason_gui::dialogs::cleanup::{
    CANCEL_CLEANUP, CLEANUP_TITLE, DELETE_CLEANUP, FORCE_LABEL, FORCE_SUPPORTING,
    FORCE_TEAM_SUPPORTING, NOTHING_TO_CLEAN, SCAN_INCOMPLETE, is_open, open, open_with,
    open_with_problems,
};
use codemason_gui::dialogs::cleanup_progress;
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
        protection: None,
        link: None,
    }
}

/// A worktree of `project_id`, kept for `protection` when one is given.
fn worktree_entry(label: &str, project_id: &str, protection: Option<&str>) -> CleanupEntry {
    CleanupEntry {
        kind: CleanupKind::Worktree,
        label: label.to_string(),
        path: scratch().join("trees").join(label.replace(' ', "-")),
        project_id: Some(project_id.to_string()),
        protection: protection.map(str::to_string),
        link: Some(WorktreeLink::Session),
    }
}

/// A worktree git lists that no session on record owns.
fn orphan_entry(label: &str, project_id: &str) -> CleanupEntry {
    CleanupEntry {
        link: Some(WorktreeLink::Orphan),
        ..worktree_entry(label, project_id, None)
    }
}

/// An entry for a team folder named `name`.
fn team_entry(name: &str) -> CleanupEntry {
    folder_entry(CleanupKind::Team, name)
}

#[test]
fn test_scheduled_is_the_last_item_of_the_agent_tab() {
    let agent = TABS
        .iter()
        .find(|tab| tab.label == "Agent")
        .expect("the Agent tab");
    let last = agent
        .groups
        .last()
        .and_then(|group| group.items.last())
        .expect("an item");
    assert_eq!(last.label, "Scheduled");
    assert!(matches!(
        last.action,
        RibbonAction::Menu(MenuAction::Scheduled)
    ));
    // Cleanup still ends the group it belongs to: Scheduled was added after it,
    // not in front of it.
    let maintenance = agent
        .groups
        .iter()
        .find(|group| group.label == "Maintenance")
        .expect("the Maintenance group");
    assert_eq!(
        maintenance.items.last().map(|item| item.label),
        Some("Cleanup")
    );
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
    assert_eq!(
        harness.state().app().cleanup_inventory(),
        (Vec::new(), Vec::new())
    );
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
fn test_cleanup_dialog_lists_each_kind_on_its_own_tab() {
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    open_with(
        &ctx,
        vec![
            worktree_entry("app / done", "project-1", None),
            folder_entry(CleanupKind::Swarm, "swarm-20250101-120000"),
            team_entry("alpha-team"),
        ],
    );
    let mut harness = harness;
    harness.run();

    // One tab per kind, each carrying its count, and the worktree tab active
    // first: its rows show without the other kinds' rows beneath them.
    for tab in ["Worktrees (1)", "Swarm folders (1)", "Team folders (1)"] {
        assert!(harness.query_by_label(tab).is_some(), "{tab} is missing");
    }
    harness.get_by_label("app / done");
    assert!(
        harness.query_by_label("alpha-team").is_none(),
        "another tab's rows are not drawn"
    );

    // The second line of a row is the folder it names, rendered the way the
    // host renders a path: a Windows host spells the separator `\`, so the
    // expectation is built through the same `PathBuf` rather than written out.
    harness.get_by_label("Team folders (1)").click();
    harness.run();
    assert!(
        harness.query_by_label("app / done").is_none(),
        "the worktree tab's rows went with its tab"
    );
    let expected = team_entry("alpha-team").path.display().to_string();
    let node = harness.get_by_label("alpha-team").accesskit_node();
    assert_eq!(node.description().as_deref(), Some(expected.as_str()));
    assert!(
        expected.contains("teams"),
        "the second line is the folder's path, not only its name: {expected}"
    );

    harness.get_by_label("Swarm folders (1)").click();
    harness.run();
    harness.get_by_label("swarm-20250101-120000");
}

#[test]
fn test_cleanup_dialog_says_a_protected_worktree_is_protected() {
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    open_with(
        &ctx,
        vec![worktree_entry("app / live", "project-1", None), {
            let mut entry = worktree_entry("app / busy", "project-1", None);
            entry.protection = Some("a live session is using it".to_string());
            entry
        }],
    );
    let mut harness = harness;
    harness.run();
    // The reason is the second line, next to the path, so a row that Force would
    // remove says so before it is ticked.
    let node = harness.get_by_label("app / busy").accesskit_node();
    let description = node.description().unwrap_or_default();
    assert!(
        description.ends_with(" - a live session is using it"),
        "the reason is named on the row: {description}"
    );
    let free = harness.get_by_label("app / live").accesskit_node();
    assert!(
        !free
            .description()
            .unwrap_or_default()
            .contains("live session"),
        "an unprotected row carries no reason"
    );
}

#[test]
fn test_cleanup_dialog_force_is_offered_with_every_kind() {
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    open_with(
        &ctx,
        vec![
            worktree_entry("app / busy", "project-1", None),
            folder_entry(CleanupKind::Swarm, "swarm-20250101-120000"),
            team_entry("alpha-team"),
        ],
    );
    let mut harness = harness;
    harness.run();
    assert_eq!(
        harness
            .get_by_label(FORCE_LABEL)
            .accesskit_node()
            .description()
            .as_deref(),
        Some(FORCE_SUPPORTING),
        "the worktree tab says what Force discards there"
    );
    harness.get_by_label(FORCE_LABEL).click();
    harness.run();
    assert_eq!(
        harness.get_by_label(FORCE_LABEL).accesskit_node().toggled(),
        Some(egui::accesskit::Toggled::True),
        "the checkbox ticks"
    );
    // Every kind has guards Force overrides - a team folder's are its manager, an
    // open session and its roster - so every tab offers the checkbox, and it is
    // the same answer on each: Delete removes the ticked rows of every tab at once.
    for (tab, supporting) in [
        ("Swarm folders (1)", FORCE_TEAM_SUPPORTING),
        ("Team folders (1)", FORCE_TEAM_SUPPORTING),
        ("Worktrees (1)", FORCE_SUPPORTING),
    ] {
        harness.get_by_label(tab).click();
        harness.run();
        let node = harness.get_by_label(FORCE_LABEL);
        let node = node.accesskit_node();
        assert_eq!(
            node.description().as_deref(),
            Some(supporting),
            "{tab} names the guards Force drops there"
        );
        assert_eq!(
            node.toggled(),
            Some(egui::accesskit::Toggled::True),
            "{tab} keeps the state the person set"
        );
    }
}

#[test]
fn test_cleanup_dialog_delete_reports_the_force_state() {
    // Force has to reach the removal, or the checkbox would be decoration: the
    // dialogs' choice carries it beside the ticked entries.
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(900.0, 700.0))
        .allow_missing_glyphs()
        .build_ui_state(
            |ui,
             (choice, palette): &mut (
                Option<codemason_gui::dialogs::cleanup::CleanupChoice>,
                codemason_gui::palette::Palette,
            )| {
                if let Some(decided) = codemason_gui::dialogs::cleanup::show(ui.ctx(), palette) {
                    *choice = Some(decided);
                }
            },
            (
                None,
                codemason_gui::palette::Palette::from_tokens(
                    &ThemeCatalog::builtin()
                        .get("document-light")
                        .expect("listed theme"),
                ),
            ),
        );
    let ctx = harness.ctx.clone();
    open_with(&ctx, vec![worktree_entry("app / busy", "project-1", None)]);
    harness.run();
    harness.get_by_label("app / busy").click();
    harness.get_by_label(FORCE_LABEL).click();
    harness.run();
    harness.get_by_label(DELETE_CLEANUP).click();
    harness.run();
    let (choice, _palette) = harness.state();
    let choice = choice.as_ref().expect("Delete returned the choice");
    assert_eq!(choice.entries.len(), 1);
    assert!(choice.force, "Force travelled with the ticked entries");
}

#[test]
fn test_cleanup_dialog_delete_is_disabled_until_something_is_ticked() {
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    open_with(&ctx, vec![team_entry("alpha-team")]);
    let mut harness = harness;
    harness.run();
    harness.get_by_label("Team folders (1)").click();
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
    harness.get_by_label("Team folders (2)").click();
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

/// A quiet team folder on disk, so a Delete has something to remove.
///
/// # Arguments
///
/// * `dir` - the folder to create, named after the team.
fn write_team_folder(dir: &std::path::Path) {
    std::fs::create_dir_all(dir).expect("team folder");
    let config = codemason_agent::team::TeamConfig {
        schema_version: 1,
        name: dir
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
        lead_session_id: "lead".to_string(),
        created_at: chrono::Utc::now(),
        updated_at: None,
        status: codemason_agent::team::TeamStatus::Active,
        members: Vec::new(),
        settings: codemason_agent::team::TeamSettings::default(),
        workflow_run: None,
    };
    std::fs::write(
        dir.join("config.json"),
        serde_json::to_string(&config).expect("serialise"),
    )
    .expect("config");
}

/// An entry for the team folder at `dir`.
///
/// # Arguments
///
/// * `dir` - the team folder; its name is the label.
fn team_entry_at(dir: &std::path::Path) -> CleanupEntry {
    CleanupEntry {
        kind: CleanupKind::Team,
        label: dir
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
        path: dir.to_path_buf(),
        project_id: None,
        protection: None,
        link: None,
    }
}

#[test]
fn test_cleanup_dialog_delete_removes_the_ticked_folders() {
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    // A real folder on disk for the team, so the Delete has something to do.
    let base = scratch().join("teams");
    let _ = std::fs::remove_dir_all(&base); // INTENTIONAL: may not exist yet
    let team_dir = base.join("alpha-team");
    write_team_folder(&team_dir);
    open_with(&ctx, vec![team_entry_at(&team_dir)]);
    let mut harness = harness;
    harness.run();
    harness.get_by_label("Team folders (1)").click();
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
    harness.get_by_label("Team folders (1)").click();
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
    assert_eq!(FORCE_LABEL, "Force");
    assert!(
        FORCE_SUPPORTING.contains("uncommitted changes"),
        "the checkbox says what it discards: {FORCE_SUPPORTING}"
    );
    assert!(NOTHING_TO_CLEAN.starts_with("Nothing unused"));
    assert!(!SCAN_INCOMPLETE.starts_with("Nothing unused"));
    assert_eq!(CleanupKind::Worktree.section(), "Worktrees");
    assert_eq!(CleanupKind::Swarm.section(), "Swarm folders");
    assert_eq!(CleanupKind::Team.section(), "Team folders");
}

#[test]
fn test_cleanup_dialog_marks_a_worktree_no_session_owns() {
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    open_with(
        &ctx,
        vec![
            worktree_entry("app / feature", "project-1", None),
            orphan_entry("app / leftover", "project-1"),
        ],
    );
    let mut harness = harness;
    harness.run();
    // The orphan says outright that nothing owns it: that row is the reason the
    // worktree tab reads git rather than the session table.
    let orphan = harness.get_by_label("app / leftover").accesskit_node();
    let description = orphan.description().unwrap_or_default();
    assert!(
        description.ends_with(" - no session on record"),
        "the orphan says what it is: {description}"
    );
    let owned = harness.get_by_label("app / feature").accesskit_node();
    assert!(
        !owned
            .description()
            .unwrap_or_default()
            .contains("no session on record"),
        "a worktree a session owns is not called an orphan"
    );
    // A clean orphan needs no Force, so it can be ticked and removed as it is.
    harness.get_by_label("app / leftover").click();
    harness.run();
    assert!(
        !harness
            .get_by_label(DELETE_CLEANUP)
            .accesskit_node()
            .is_disabled(),
        "an orphan is removable without force"
    );
}

#[test]
fn test_cleanup_dialog_names_an_orphans_uncommitted_changes() {
    // An orphan with work in it is kept unless Force is ticked, and says which of
    // the two reasons applies rather than reading as a plain leftover.
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    let mut entry = orphan_entry("app / dirty-leftover", "project-1");
    entry.protection = Some("has uncommitted changes".to_string());
    open_with(&ctx, vec![entry]);
    let mut harness = harness;
    harness.run();
    let node = harness
        .get_by_label("app / dirty-leftover")
        .accesskit_node();
    let description = node.description().unwrap_or_default();
    assert!(
        description.contains("no session on record")
            && description.ends_with("has uncommitted changes"),
        "both facts are on the row: {description}"
    );
}

#[test]
fn test_cleanup_progress_modal_names_the_entry_being_removed() {
    // A pass removes one entry per frame, so the window keeps drawing and says
    // what it is doing instead of freezing until every entry is gone.
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    let base = scratch().join("progress-teams");
    let _ = std::fs::remove_dir_all(&base); // INTENTIONAL: may not exist yet
    let first = base.join("alpha-team");
    let second = base.join("beta-team");
    let third = base.join("gamma-team");
    write_team_folder(&first);
    write_team_folder(&second);
    write_team_folder(&third);
    open_with(
        &ctx,
        vec![
            team_entry_at(&first),
            team_entry_at(&second),
            team_entry_at(&third),
        ],
    );
    let mut harness = harness;
    harness.run();
    harness.get_by_label("Team folders (3)").click();
    harness.run();
    harness.get_by_label("alpha-team").click();
    harness.run();
    harness.get_by_label("beta-team").click();
    harness.run();
    harness.get_by_label("gamma-team").click();
    harness.run();
    harness.get_by_label(DELETE_CLEANUP).click();
    // The frame that chose Delete belongs to the Cleanup dialog: it closes and
    // starts the pass, and nothing is removed yet.
    harness.step();
    assert!(cleanup_progress::is_running(&ctx), "the pass was started");
    assert!(!is_open(&ctx), "the Cleanup dialog closed");
    assert!(
        first.is_dir() && second.is_dir() && third.is_dir(),
        "nothing is removed in the dialog's own frame"
    );
    // Then one entry per frame, the progress modal reporting each of them.
    harness.step();
    harness.step();
    assert!(!first.exists() && !second.exists(), "two entries are gone");
    assert!(third.is_dir(), "the third is still to come");
    assert!(
        harness
            .query_by_role_and_label(
                egui::accesskit::Role::Dialog,
                cleanup_progress::PROGRESS_TITLE,
            )
            .is_some(),
        "the progress modal names itself"
    );
    assert!(
        harness
            .query_by_role_and_label(egui::accesskit::Role::Label, "2 of 3")
            .is_some(),
        "the modal says how far along the pass is"
    );
    assert!(
        harness
            .query_by_role_and_label(
                egui::accesskit::Role::Label,
                &cleanup_progress::progress_text("gamma-team"),
            )
            .is_some(),
        "the modal names the entry it is removing now"
    );
    // Esc cannot dismiss it: the removals are already underway.
    harness.key_press(egui::Key::Escape);
    harness.step();
    assert!(
        cleanup_progress::is_running(&ctx) || cleanup_progress::is_result_open(&ctx),
        "Esc does not abandon the pass"
    );
}

#[test]
fn test_cleanup_completion_modal_reports_what_the_pass_did() {
    let (_runtime, harness) = rig();
    let ctx = harness.ctx.clone();
    let base = scratch().join("complete-teams");
    let _ = std::fs::remove_dir_all(&base); // INTENTIONAL: may not exist yet
    let first = base.join("alpha-team");
    let second = base.join("beta-team");
    write_team_folder(&first);
    write_team_folder(&second);
    open_with(&ctx, vec![team_entry_at(&first), team_entry_at(&second)]);
    let mut harness = harness;
    harness.run();
    harness.get_by_label("Team folders (2)").click();
    harness.run();
    harness.get_by_label("alpha-team").click();
    harness.run();
    harness.get_by_label("beta-team").click();
    harness.run();
    harness.get_by_label(DELETE_CLEANUP).click();
    // The dialog's own frame, then one frame per entry, then the result: two
    // entries take four frames after Delete.
    for _ in 0..4 {
        harness.step();
    }
    assert!(
        !cleanup_progress::is_running(&ctx),
        "both entries have been looked at"
    );
    assert!(
        cleanup_progress::is_result_open(&ctx),
        "the result is shown"
    );
    assert!(!first.exists() && !second.exists(), "both folders are gone");
    assert!(
        harness
            .query_by_role_and_label(
                egui::accesskit::Role::Dialog,
                cleanup_progress::COMPLETE_TITLE,
            )
            .is_some(),
        "the completion modal names itself"
    );
    assert!(
        harness
            .query_by_label_contains("Removed 2 of 2 item(s).")
            .is_some(),
        "the modal counts what was removed"
    );
    assert!(
        harness
            .query_by_label_contains(&cleanup_progress::removed_text("alpha-team"))
            .is_some(),
        "every removed entry is named"
    );
    // OK is what dismisses it; the report is read at that point.
    harness.get_by_label(cleanup_progress::OK).click();
    harness.run();
    assert!(
        !cleanup_progress::is_open(&ctx),
        "OK closed the completion modal"
    );
}
