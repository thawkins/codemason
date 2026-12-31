//! The Cleanup inventory and removal (the Agent tab's Cleanup dialog).
//!
//! Every fixture lives under the git-ignored `target/temp/` tree, one
//! directory per test. Team folders are written into a temporary
//! `XDG_CONFIG_HOME` (the global root) so no test reads the developer's real
//! `~/.config/codemason/teams`.

use std::path::{Path, PathBuf};
use std::process::Command;

use codemason_agent::project::worktree::create_review_worktree;
use codemason_agent::team::{MemberStatus, TeamConfig, TeamMember, TeamSettings, TeamStatus};
use codemason_app_core::app::App;
use codemason_app_core::app::cleanup::{
    CleanupEntry, CleanupKind, SWARM_PREFIX, WorktreeLink, path_is_within,
};
use codemason_app_core::status_text;

#[path = "support/mod.rs"]
mod support;

/// A fresh fixture directory under `target/temp/cleanup`.
fn fixture_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/cleanup")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(&dir).expect("fixture dir");
    // Not `Path::canonicalize`: on Windows it adds the `\\?\` prefix, which
    // `git worktree add` cannot create directories under.
    codemason_agent::project::worktree::comparable_path(&dir)
}

/// `support::make_app()` with its launch directory (`cwd_path` and the launch
/// session's `directory`) pinned to an empty repository under `base`. Both
/// otherwise come from the process cwd, and the scan lists the teams found
/// from each - so on a machine whose checkout has a git-ignored
/// `.codemason/teams` (any developer who has run a swarm, or a worktree nested
/// inside such a checkout), every inventory gained the real folders.
fn isolated_app(base: &Path) -> App {
    let mut app = support::make_app();
    let launch = base.join("launch");
    // Its own (empty) `.codemason` ends the upward search for a project-local
    // teams root here, instead of in whatever checkout encloses `target/`.
    std::fs::create_dir_all(launch.join(".codemason")).expect("launch dir");
    // Its own repository: the scan also lists the teams of each session
    // directory's project, resolved through git, and `target/` is inside this
    // repository (whose worktree may be nested in a developer's main checkout).
    git(&launch, &["init", "--quiet"]);
    app.cwd_path = launch.clone();
    app.session.directory = launch;
    app
}

/// Runs git in `dir`, asserting success, and returns its trimmed stdout.
fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// Waits for a branch session's worktree, which is created on a background
/// task, until `done` holds.
async fn settle(app: &mut App, done: impl Fn(&App) -> bool) {
    for _ in 0..1000 {
        app.poll_pending_project_sessions();
        if done(app) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!(
        "the background session did not finish; status: {}",
        app.status
    );
}

/// An app with a git repository registered as project `name` and its worktree
/// root under the fixture directory.
fn app_with_project(name: &str) -> (App, PathBuf) {
    let base = fixture_dir(name);
    let repo = base.join(name);
    std::fs::create_dir_all(&repo).expect("repo dir");
    git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(repo.join("README.md"), "fixture\n").expect("write");
    git(&repo, &["add", "README.md"]);
    git(&repo, &["commit", "--quiet", "-m", "initial"]);
    let mut app = isolated_app(&base);
    // The fixture is outside the launch directory; permit it as a
    // `dirs.allowed_roots` entry would.
    support::allow_session_root(&app, &base);
    app.worktree_root = Some(base.join("trees"));
    app.project_manager_for_test()
        .resolve_for_dir(&repo)
        .expect("project");
    (app, base)
}

/// The entry labels of `kind`, in list order.
fn labels_of(entries: &[CleanupEntry], kind: CleanupKind) -> Vec<String> {
    entries
        .iter()
        .filter(|entry| entry.kind == kind)
        .map(|entry| entry.label.clone())
        .collect()
}

/// A team folder named `name` with `members` in `dir`.
fn write_team(dir: &Path, name: &str, statuses: &[MemberStatus]) {
    let team_dir = dir.join(name);
    std::fs::create_dir_all(team_dir.join("mailbox")).expect("mailbox");
    let members: Vec<TeamMember> = statuses
        .iter()
        .enumerate()
        .map(|(index, status)| TeamMember {
            status: *status,
            ..TeamMember::new(
                format!("member-{index}"),
                format!("tm-{index:03}"),
                "general",
            )
        })
        .collect();
    let config = TeamConfig {
        schema_version: 1,
        name: name.to_string(),
        lead_session_id: "lead-session".to_string(),
        created_at: chrono::Utc::now(),
        updated_at: None,
        status: TeamStatus::Active,
        members,
        settings: TeamSettings::default(),
        workflow_run: None,
    };
    std::fs::write(
        team_dir.join("config.json"),
        serde_json::to_string_pretty(&config).expect("serialise"),
    )
    .expect("write config");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_lists_an_archived_sessions_worktree_and_removes_it() {
    let _lock = crate::global_env_lock();
    let (mut app, _base) = app_with_project("worktree");
    app.execute_slash_command("/session list").await;
    let before = app.session.session_id.clone();
    app.execute_slash_command("/session new --project worktree --branch cleanup-me")
        .await;
    settle(&mut app, |app| app.session.session_id != before).await;
    let worktree = app.session.directory.clone();
    assert!(worktree.is_dir(), "the branch session has a worktree");

    // A live session owns it: it is not offered.
    assert!(
        labels_of(&app.cleanup_entries(), CleanupKind::Worktree).is_empty(),
        "a live session's worktree must not be offered"
    );

    // Archiving leaves it on disk and makes it unused.
    app.execute_slash_command("/session archive").await;
    let entries = app.cleanup_entries();
    let worktrees = labels_of(&entries, CleanupKind::Worktree);
    assert_eq!(worktrees.len(), 1, "{entries:?}");
    assert!(worktrees[0].starts_with("worktree / "), "{worktrees:?}");

    let report = app.cleanup_selected(&entries).await;
    assert_eq!(report.removed.len(), 1, "{report:?}");
    assert!(report.skipped.is_empty(), "{report:?}");
    assert!(!worktree.exists(), "the worktree was removed");
    assert!(
        app.cleanup_entries().is_empty(),
        "nothing is left to clean up"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_skips_a_worktree_with_uncommitted_changes() {
    let _lock = crate::global_env_lock();
    let (mut app, _base) = app_with_project("dirty");
    app.execute_slash_command("/session list").await;
    let before = app.session.session_id.clone();
    app.execute_slash_command("/session new --project dirty --branch dirty-one")
        .await;
    settle(&mut app, |app| app.session.session_id != before).await;
    let worktree = app.session.directory.clone();
    app.execute_slash_command("/session archive").await;

    // An untracked file makes the worktree dirty, so `git worktree remove`
    // must not be forced through it.
    std::fs::write(worktree.join("stray.txt"), "work in progress\n").expect("write");

    let entries = app.cleanup_entries();
    let report = app.cleanup_selected(&entries).await;
    assert!(report.removed.is_empty(), "{report:?}");
    assert_eq!(report.skipped.len(), 1, "{report:?}");
    assert!(
        report.skipped[0].contains("uncommitted changes"),
        "{report:?}"
    );
    assert!(worktree.exists(), "the dirty worktree was kept");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_lists_swarm_and_team_folders_by_name() {
    let _lock = crate::global_env_lock();
    let base = fixture_dir("teams");
    let _global = support::GlobalConfigGuard::install(&base, "{}");
    let app = isolated_app(&base);

    write_team(
        &base.join(".config").join("codemason").join("teams"),
        "alpha-team",
        &[],
    );
    write_team(
        &base.join(".config").join("codemason").join("teams"),
        &format!("{SWARM_PREFIX}20250101-120000"),
        &[],
    );

    let entries = app.cleanup_entries();
    assert_eq!(
        labels_of(&entries, CleanupKind::Team),
        ["alpha-team"],
        "{entries:?}"
    );
    assert_eq!(
        labels_of(&entries, CleanupKind::Swarm),
        [format!("{SWARM_PREFIX}20250101-120000")],
        "{entries:?}"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_removes_a_quiet_team_folder_and_keeps_a_busy_one() {
    let _lock = crate::global_env_lock();
    let base = fixture_dir("team_removal");
    let _global = support::GlobalConfigGuard::install(&base, "{}");
    let mut app = isolated_app(&base);
    let teams = base.join(".config").join("codemason").join("teams");
    write_team(&teams, "quiet-team", &[MemberStatus::Stopped]);
    write_team(&teams, "busy-team", &[MemberStatus::Working]);

    let entries = app.cleanup_entries();
    assert_eq!(
        labels_of(&entries, CleanupKind::Team),
        ["busy-team", "quiet-team"],
        "the scan offers both, so a finished roster is never hidden"
    );

    let report = app.cleanup_selected(&entries).await;
    assert_eq!(report.removed, ["quiet-team"], "{report:?}");
    assert_eq!(report.skipped.len(), 1, "{report:?}");
    assert!(
        report.skipped[0].starts_with("busy-team: teammate(s) still live"),
        "{report:?}"
    );
    assert!(!teams.join("quiet-team").exists(), "the quiet team is gone");
    assert!(teams.join("busy-team").is_dir(), "the busy team is kept");
    assert_eq!(
        app.cleanup_entries()
            .iter()
            .filter(|entry| entry.kind == CleanupKind::Team)
            .count(),
        1
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_run_removes_one_entry_per_step() {
    let _lock = crate::global_env_lock();
    let base = fixture_dir("cleanup_run");
    let _global = support::GlobalConfigGuard::install(&base, "{}");
    let mut app = isolated_app(&base);
    let teams = base.join(".config").join("codemason").join("teams");
    write_team(&teams, "quiet-team", &[MemberStatus::Stopped]);
    write_team(&teams, "busy-team", &[MemberStatus::Working]);

    let entries = app.cleanup_entries();
    let mut run = app.cleanup_run(&entries, false);
    assert_eq!(run.total(), 2, "the pass holds every ticked entry");
    assert_eq!(run.done(), 0, "and has looked at none of them yet");
    assert_eq!(
        run.next_label(),
        Some("busy-team"),
        "the scan's order is the pass's order"
    );
    assert!(!run.is_finished());

    app.cleanup_run_step(&mut run).await;
    assert_eq!(run.done(), 1, "one entry per step");
    assert_eq!(run.next_label(), Some("quiet-team"));
    assert!(
        teams.join("busy-team").is_dir(),
        "the busy team was kept, and is still on disk"
    );
    assert!(
        teams.join("quiet-team").is_dir(),
        "nothing after the first entry has run yet"
    );

    app.cleanup_run_step(&mut run).await;
    assert!(run.is_finished());
    assert_eq!(run.next_label(), None);
    assert!(!teams.join("quiet-team").exists(), "the quiet team is gone");
    // A finished pass is left alone, so a caller may step once per frame without
    // asking whether there is work left.
    app.cleanup_run_step(&mut run).await;
    assert_eq!(run.done(), 2);

    let report = run.into_report();
    assert_eq!(report.removed, ["quiet-team"], "{report:?}");
    assert_eq!(report.summary(), "Removed 1 of 2 item(s).");
}

#[tokio::test]
async fn test_cleanup_report_names_every_removed_and_kept_item() {
    let report = codemason_app_core::app::cleanup::CleanupReport {
        removed: vec!["app / done".to_string()],
        skipped: vec!["busy-team: teammate(s) still live: alpha [working]".to_string()],
    };
    let text = report.render();
    assert!(text.starts_with("Removed 1 of 2 item(s)."), "{text}");
    assert!(text.contains("- removed `app / done`"), "{text}");
    assert!(text.contains("- kept `busy-team:"), "{text}");
}

#[test]
fn test_cleanup_sections_are_the_three_kinds() {
    assert_eq!(CleanupKind::Worktree.section(), "Worktrees");
    assert_eq!(CleanupKind::Swarm.section(), "Swarm folders");
    assert_eq!(CleanupKind::Team.section(), "Team folders");
}

/// A swarm folder in `base`'s project-local `.codemason/teams`, for the
/// project-local half of the scan.
fn project_team(base: &Path, app: &mut App, name: &str) {
    let teams = base.join(".codemason").join("teams");
    write_team(&teams, name, &[MemberStatus::Stopped]);
    app.cwd_path = base.to_path_buf();
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_reads_the_project_local_team_root() {
    let _lock = crate::global_env_lock();
    let base = fixture_dir("project_teams");
    let _global = support::GlobalConfigGuard::install(&base, "{}");
    let mut app = isolated_app(&base);
    project_team(&base, &mut app, "local-team");
    // `find_project_teams_dir` needs the `.codemason/` beside the directory.
    let entries = app.cleanup_entries();
    assert_eq!(
        labels_of(&entries, CleanupKind::Team),
        ["local-team"],
        "{entries:?}"
    );
    let report = app.cleanup_selected(&entries).await;
    assert_eq!(report.removed, ["local-team"], "{report:?}");
    assert!(
        !base
            .join(".codemason")
            .join("teams")
            .join("local-team")
            .exists()
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_leaves_a_team_a_live_manager_drives() {
    let _lock = crate::global_env_lock();
    let base = fixture_dir("live_team");
    let _global = support::GlobalConfigGuard::install(&base, "{}");
    let app = isolated_app(&base);
    let teams = base.join(".config").join("codemason").join("teams");
    write_team(&teams, "driven-team", &[MemberStatus::Stopped]);
    let team_dir = teams.join("driven-team");

    // A manager for the team, as a running team's binding would be: its
    // `team_dir` is what the scan treats as in use.
    let manager = std::sync::Arc::new(codemason_agent::team::TeamManager::new(
        "driven-team",
        "lead-session",
        team_dir.clone(),
        app.session_processor.clone(),
        app.event_bus.clone(),
    ));
    assert!(
        app.session_processor.team_managers.bind(manager).is_ok(),
        "the manager is bound"
    );

    let entries = app.cleanup_entries();
    assert!(
        labels_of(&entries, CleanupKind::Team).is_empty(),
        "a driven team must not be offered: {entries:?}"
    );
    assert!(team_dir.is_dir());
}

#[test]
fn test_cleanup_path_is_within_compares_components_not_characters() {
    // `/a/bc` merely shares a prefix with `/a/b`; a string test would call it a
    // descendant and hide a worktree nothing is using.
    assert!(!path_is_within(Path::new("/a/bc"), Path::new("/a/b")));
    assert!(path_is_within(Path::new("/a/b"), Path::new("/a/b")));
    assert!(path_is_within(Path::new("/a/b/src"), Path::new("/a/b")));
    assert!(path_is_within(
        Path::new("/a/b/src/deep"),
        Path::new("/a/b")
    ));
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_keeps_a_worktree_an_open_view_sits_inside() {
    let _lock = crate::global_env_lock();
    let (mut app, _base) = app_with_project("descendant");
    app.execute_slash_command("/session list").await;
    let before = app.session.session_id.clone();
    app.execute_slash_command("/session new --project descendant --branch nested-view")
        .await;
    settle(&mut app, |app| app.session.session_id != before).await;
    let worktree = app.session.directory.clone();
    app.execute_slash_command("/session archive").await;

    // The row still names the worktree, but the view has changed directory to a
    // subdirectory of it: the checkout is in use and must not be offered.
    app.session.directory = worktree.join("src");
    assert!(
        labels_of(&app.cleanup_entries(), CleanupKind::Worktree).is_empty(),
        "a worktree with an open view inside it must not be offered"
    );

    // Restoring the view to the worktree's own root does not offer it either.
    app.session.directory = worktree.clone();
    assert!(
        labels_of(&app.cleanup_entries(), CleanupKind::Worktree).is_empty(),
        "a worktree the view sits in must not be offered"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_keeps_a_worktree_listed_before_the_view_moved_into_it() {
    let _lock = crate::global_env_lock();
    let (mut app, _base) = app_with_project("stale_entry");
    app.execute_slash_command("/session list").await;
    let before = app.session.session_id.clone();
    app.execute_slash_command("/session new --project stale_entry --branch stale-me")
        .await;
    settle(&mut app, |app| app.session.session_id != before).await;
    let worktree = app.session.directory.clone();
    app.execute_slash_command("/session archive").await;

    // The dialog holds this list; the app then moves a view into the worktree.
    let entries = app.cleanup_entries();
    assert_eq!(labels_of(&entries, CleanupKind::Worktree).len(), 1);
    app.session.directory = worktree.join("src");

    let report = app.cleanup_selected(&entries).await;
    assert!(report.removed.is_empty(), "{report:?}");
    assert_eq!(report.skipped.len(), 1, "{report:?}");
    assert!(
        report.skipped[0].contains("an open session is working in it"),
        "{report:?}"
    );
    assert!(worktree.is_dir(), "the worktree was kept");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_keeps_a_worktree_a_live_session_took_back() {
    let _lock = crate::global_env_lock();
    let (mut app, _base) = app_with_project("revived");
    app.execute_slash_command("/session list").await;
    let before = app.session.session_id.clone();
    app.execute_slash_command("/session new --project revived --branch revived-branch")
        .await;
    settle(&mut app, |app| app.session.session_id != before).await;
    let branch_session = app.session.session_id.clone();
    let worktree = app.session.directory.clone();
    app.execute_slash_command("/session archive").await;

    let entries = app.cleanup_entries();
    assert_eq!(labels_of(&entries, CleanupKind::Worktree).len(), 1);

    // Unarchiving its owner takes the worktree back out of the unused set, which
    // the removal must notice rather than remove a live checkout.
    app.execute_slash_command("/session list").await;
    let id = branch_session.expect("the branch session has an id");
    app.execute_slash_command(&format!("/session unarchive {id}"))
        .await;

    let report = app.cleanup_selected(&entries).await;
    assert!(report.removed.is_empty(), "{report:?}");
    assert_eq!(report.skipped.len(), 1, "{report:?}");
    assert!(report.skipped[0].contains("no longer unused"), "{report:?}");
    assert!(worktree.is_dir(), "the worktree was kept");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_keeps_a_team_an_open_view_acquired_after_the_scan() {
    let _lock = crate::global_env_lock();
    let base = fixture_dir("open_team_after_scan");
    let _global = support::GlobalConfigGuard::install(&base, "{}");
    let mut app = isolated_app(&base);
    let teams = base.join(".config").join("codemason").join("teams");
    write_team(&teams, "adopted-team", &[MemberStatus::Stopped]);

    let entries = app.cleanup_entries();
    assert_eq!(labels_of(&entries, CleanupKind::Team), ["adopted-team"]);

    // The view takes the team between the scan and the Delete.
    app.session.active_team = Some(
        codemason_agent::team::TeamStore::load(&teams.join("adopted-team"))
            .expect("load")
            .config,
    );

    let report = app.cleanup_selected(&entries).await;
    assert!(report.removed.is_empty(), "{report:?}");
    assert_eq!(report.skipped.len(), 1, "{report:?}");
    assert!(
        report.skipped[0].contains("an open session has this team active"),
        "{report:?}"
    );
    assert!(teams.join("adopted-team").is_dir(), "the team was kept");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_keeps_a_team_whose_roster_went_live_after_the_scan() {
    let _lock = crate::global_env_lock();
    let base = fixture_dir("roster_after_scan");
    let _global = support::GlobalConfigGuard::install(&base, "{}");
    let mut app = isolated_app(&base);
    let teams = base.join(".config").join("codemason").join("teams");
    write_team(&teams, "waking-team", &[MemberStatus::Stopped]);

    let entries = app.cleanup_entries();
    assert_eq!(labels_of(&entries, CleanupKind::Team), ["waking-team"]);

    // A teammate starts working after the scan but before the Delete. The
    // re-check runs under the config lock, so it sees this write.
    let mut store =
        codemason_agent::team::TeamStore::load(&teams.join("waking-team")).expect("load");
    store.config.members[0].status = MemberStatus::Working;
    store.save().expect("save");

    let report = app.cleanup_selected(&entries).await;
    assert!(report.removed.is_empty(), "{report:?}");
    assert_eq!(report.skipped.len(), 1, "{report:?}");
    assert!(
        report.skipped[0].contains("teammate(s) still live"),
        "{report:?}"
    );
    assert!(teams.join("waking-team").is_dir(), "the team was kept");
}

/// The entry labelled `label`.
fn entry_named(entries: &[CleanupEntry], label: &str) -> CleanupEntry {
    entries
        .iter()
        .find(|entry| entry.label == label)
        .cloned()
        .unwrap_or_else(|| panic!("no entry `{label}` in {entries:?}"))
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_force_removes_a_team_whose_roster_is_still_live() {
    let _lock = crate::global_env_lock();
    let base = fixture_dir("forced_roster");
    let _global = support::GlobalConfigGuard::install(&base, "{}");
    let mut app = isolated_app(&base);
    let teams = base.join(".config").join("codemason").join("teams");
    write_team(&teams, "busy-team", &[MemberStatus::Working]);

    // The dialog's inventory lists a busy team with the reason it would be kept,
    // so the row says what Force is about to discard.
    let (entries, _problems) = app.cleanup_inventory();
    let entry = entry_named(&entries, "busy-team");
    let reason = entry.protection.clone().unwrap_or_default();
    assert!(
        reason.contains("teammate(s) still live") && reason.contains("member-0"),
        "the row names the live teammate: {reason}"
    );

    // Without force the roster guard keeps it, which is what the row promised.
    let report = app.cleanup_selected(std::slice::from_ref(&entry)).await;
    assert!(report.removed.is_empty(), "{report:?}");
    assert!(
        report.skipped[0].contains("teammate(s) still live"),
        "{report:?}"
    );
    assert!(teams.join("busy-team").is_dir(), "the team was kept");

    let report = app.cleanup_selected_with(&[entry], true).await;
    assert_eq!(report.removed, ["busy-team"], "{report:?}");
    assert!(
        !teams.join("busy-team").exists(),
        "force removed the team the roster guard held"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_force_removes_a_team_a_live_manager_drives() {
    let _lock = crate::global_env_lock();
    let base = fixture_dir("forced_driven");
    let _global = support::GlobalConfigGuard::install(&base, "{}");
    let mut app = isolated_app(&base);
    let teams = base.join(".config").join("codemason").join("teams");
    write_team(&teams, "driven-team", &[MemberStatus::Stopped]);
    let team_dir = teams.join("driven-team");
    let manager = std::sync::Arc::new(codemason_agent::team::TeamManager::new(
        "driven-team",
        "lead-session",
        team_dir.clone(),
        app.session_processor.clone(),
        app.event_bus.clone(),
    ));
    assert!(
        app.session_processor.team_managers.bind(manager).is_ok(),
        "the manager is bound"
    );

    // A driven folder is listed with the manager as its reason, rather than left
    // out of the dialog entirely: it is what Force exists for.
    let (entries, _problems) = app.cleanup_inventory();
    let entry = entry_named(&entries, "driven-team");
    assert_eq!(
        entry.protection.as_deref(),
        Some("a live team manager still drives it")
    );

    let report = app.cleanup_selected(std::slice::from_ref(&entry)).await;
    assert!(report.removed.is_empty(), "{report:?}");
    assert!(
        report.skipped[0].contains("a live team manager still drives it"),
        "{report:?}"
    );
    assert!(team_dir.is_dir(), "the team was kept");

    let report = app.cleanup_selected_with(&[entry], true).await;
    assert_eq!(report.removed, ["driven-team"], "{report:?}");
    assert!(!team_dir.exists(), "force removed the driven folder");
    assert!(
        app.session_processor.team_managers.all().is_empty(),
        "the manager is unbound, so nothing keeps pointing at a folder that is gone"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_force_removes_a_team_an_open_session_holds() {
    let _lock = crate::global_env_lock();
    let base = fixture_dir("forced_open_team");
    let _global = support::GlobalConfigGuard::install(&base, "{}");
    let mut app = isolated_app(&base);
    let teams = base.join(".config").join("codemason").join("teams");
    write_team(&teams, "held-team", &[MemberStatus::Stopped]);
    app.session.active_team = Some(codemason_agent::team::TeamConfig::new("held-team", "s1"));

    let (entries, _problems) = app.cleanup_inventory();
    let entry = entry_named(&entries, "held-team");
    assert_eq!(
        entry.protection.as_deref(),
        Some("an open session has this team active")
    );

    let report = app.cleanup_selected(std::slice::from_ref(&entry)).await;
    assert!(report.removed.is_empty(), "{report:?}");
    assert!(
        report.skipped[0].contains("an open session has this team active"),
        "{report:?}"
    );

    let report = app.cleanup_selected_with(&[entry], true).await;
    assert_eq!(report.removed, ["held-team"], "{report:?}");
    assert!(!teams.join("held-team").exists(), "force removed it");
    assert!(
        app.session.active_team.is_none(),
        "the view was reset rather than left pointing at a folder that is gone"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_forced_removal_leaves_a_same_named_team_elsewhere_alone() {
    let _lock = crate::global_env_lock();
    let base = fixture_dir("forced_same_name");
    let _global = support::GlobalConfigGuard::install(&base, "{}");
    let mut app = isolated_app(&base);
    // Two projects, each with a team called `alpha`: a team name is unique per
    // project, not per machine, so the dialog acts on one folder and the other
    // project's `alpha` is a different team.
    let mine = base.join("project-a").join("teams");
    let theirs = base.join("project-b").join("teams");
    write_team(&mine, "alpha", &[MemberStatus::Working]);
    write_team(&theirs, "alpha", &[MemberStatus::Working]);
    let gone = mine.join("alpha");
    let kept = theirs.join("alpha");
    let manager = std::sync::Arc::new(codemason_agent::team::TeamManager::new(
        "alpha",
        "their-leader",
        kept.clone(),
        app.session_processor.clone(),
        app.event_bus.clone(),
    ));
    assert!(
        app.session_processor.team_managers.bind(manager).is_ok(),
        "the other project's manager is bound"
    );

    let entry = CleanupEntry {
        kind: CleanupKind::Team,
        label: "alpha".to_string(),
        path: gone.clone(),
        project_id: None,
        protection: None,
        link: None,
    };
    let report = app
        .cleanup_selected_with(std::slice::from_ref(&entry), true)
        .await;
    assert_eq!(report.removed, ["alpha"], "{report:?}");
    assert!(!gone.exists(), "the selected folder was removed");
    assert!(kept.is_dir(), "the other project's folder is untouched");
    assert!(
        app.session_processor.team_managers.get("alpha").is_some(),
        "the other project's manager is still bound: removing one folder must \
         not stop a same-named team's manager"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_finds_teams_in_the_main_checkout_of_a_branch_worktree() {
    let _lock = crate::global_env_lock();
    let (mut app, base) = app_with_project("main_checkout");
    app.execute_slash_command("/session list").await;
    let before = app.session.session_id.clone();
    app.execute_slash_command("/session new --project main_checkout --branch off-main")
        .await;
    settle(&mut app, |app| app.session.session_id != before).await;
    // The branch session moved `cwd_path` onto its own worktree, which has no
    // `.codemason/` above it; the project's teams live in the main checkout.
    assert_ne!(app.cwd_path, base.join("main_checkout"));
    write_team(
        &base.join("main_checkout").join(".codemason").join("teams"),
        "main-team",
        &[MemberStatus::Stopped],
    );

    assert_eq!(
        labels_of(&app.cleanup_entries(), CleanupKind::Team),
        ["main-team"],
        "the main checkout's teams are discovered from a branch worktree"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_keeps_the_revived_owner_of_one_of_two_worktrees() {
    let _lock = crate::global_env_lock();
    let (mut app, _base) = app_with_project("two_worktrees");
    app.execute_slash_command("/session list").await;
    let before = app.session.session_id.clone();
    app.execute_slash_command("/session new --project two_worktrees --branch first-tree")
        .await;
    settle(&mut app, |app| app.session.session_id != before).await;
    let first = app.session.directory.clone();
    // Archive each branch session before creating the next, so both worktrees are
    // left on disk with only archived owners and one project owns two entries.
    app.execute_slash_command("/session archive").await;

    let second_before = app.session.session_id.clone();
    app.execute_slash_command("/session new --project two_worktrees --branch second-tree")
        .await;
    settle(&mut app, |app| app.session.session_id != second_before).await;
    let second_session = app.session.session_id.clone();
    let second = app.session.directory.clone();
    app.execute_slash_command("/session archive").await;

    // Both worktrees of one project are offered, so the pass reaches the second
    // entry with the project already resolved.
    let entries = app.cleanup_entries();
    assert_eq!(
        labels_of(&entries, CleanupKind::Worktree).len(),
        2,
        "{entries:?}"
    );

    // One owner comes back while the dialog is still open. Its checkout must be
    // kept with the reason and the other one removed, with the pass reaching the
    // second entry of the same project after the first has gone.
    //
    // This covers the two-entry ordering, not the per-entry refresh on its own: a
    // cached inventory gathered after this unarchive would give the same answer,
    // so distinguishing the two would need a change injected part-way through the
    // loop, which the removal gives no hook for.
    app.execute_slash_command("/session list").await;
    let id = second_session.expect("the second branch session has an id");
    app.execute_slash_command(&format!("/session unarchive {id}"))
        .await;

    let report = app.cleanup_selected(&entries).await;
    assert_eq!(report.removed.len(), 1, "{report:?}");
    assert_eq!(report.skipped.len(), 1, "{report:?}");
    assert!(
        report.skipped[0].contains("no longer unused"),
        "the revived owner's worktree must be kept: {report:?}"
    );
    assert!(!first.is_dir(), "the first worktree was removed");
    assert!(
        second.is_dir(),
        "the worktree whose owner came back must survive"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_scan_reports_an_unreadable_team_root() {
    let _lock = crate::global_env_lock();
    let base = fixture_dir("unreadable_team_root");
    let _global = support::GlobalConfigGuard::install(&base, "{}");
    let mut app = isolated_app(&base);
    // A file where the project-local teams directory belongs: the root exists
    // and cannot be listed, so the scan must say so instead of drawing a clean
    // tree.
    app.cwd_path = base.clone();
    std::fs::create_dir_all(base.join(".codemason")).expect(".codemason");
    std::fs::write(base.join(".codemason").join("teams"), "not a directory")
        .expect("blocking file");

    let (entries, problems) = app.cleanup_scan();
    assert!(
        entries.is_empty(),
        "nothing can be offered from an unreadable root: {entries:?}"
    );
    assert_eq!(
        problems.len(),
        1,
        "the failure must be reported: {problems:?}"
    );
    assert!(
        problems[0].contains("could not be read"),
        "the problem names what failed: {problems:?}"
    );
    assert!(
        problems[0].contains("teams"),
        "the problem names the root: {problems:?}"
    );
}

/// The project id `app_with_project(name)` registered.
fn project_id(app: &App, base: &Path, name: &str) -> String {
    app.project_manager_for_test()
        .resolve_for_dir(&base.join(name))
        .expect("project")
        .id
}

/// The worktree rows of an inventory, cloned so a test removes only those.
///
/// A test never passes the whole inventory to a removal: the branch worktree the
/// fixture creates is nested inside this repository, so the upward search for a
/// project-local `.codemason` from the session's directory reaches the
/// checkout's own team folders, and a test must not delete those.
fn worktree_entries(entries: &[CleanupEntry]) -> Vec<CleanupEntry> {
    entries
        .iter()
        .filter(|entry| entry.kind == CleanupKind::Worktree)
        .cloned()
        .collect()
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_inventory_offers_a_live_worktree_as_protected() {
    let _lock = crate::global_env_lock();
    let (mut app, _base) = app_with_project("inventory_live");
    app.execute_slash_command("/session list").await;
    let before = app.session.session_id.clone();
    app.execute_slash_command("/session new --project inventory_live --branch live-one")
        .await;
    settle(&mut app, |app| app.session.session_id != before).await;
    let worktree = app.session.directory.clone();

    // The conservative inventory still leaves it out; the dialog's does not, and
    // says why it is protected.
    assert!(
        labels_of(&app.cleanup_entries(), CleanupKind::Worktree).is_empty(),
        "a live session's worktree is not in the unused set"
    );
    let (entries, problems) = app.cleanup_inventory();
    assert!(problems.is_empty(), "{problems:?}");
    let worktrees = worktree_entries(&entries);
    assert_eq!(worktrees.len(), 1, "{entries:?}");
    assert_eq!(
        worktrees[0].protection.as_deref(),
        Some("a live session is using it"),
        "{entries:?}"
    );
    assert!(worktrees[0].label.starts_with("inventory_live / "));

    // An unforced Delete keeps it and says why.
    let report = app.cleanup_selected(&worktrees).await;
    assert!(report.removed.is_empty(), "{report:?}");
    assert_eq!(report.skipped.len(), 1, "{report:?}");
    assert!(report.skipped[0].contains("no longer unused"), "{report:?}");
    assert!(worktree.is_dir(), "the live worktree was kept");

    // Force removes it anyway: the checkbox is the override.
    let report = app.cleanup_selected_with(&worktrees, true).await;
    assert_eq!(report.removed.len(), 1, "{report:?}");
    assert!(report.skipped.is_empty(), "{report:?}");
    assert!(!worktree.exists(), "the forced removal took the worktree");

    // Removing the checkout releases the code index codemason opened inside it.
    // Windows cannot delete a file another handle holds open, and the index
    // keeps its SQLite database in `<worktree>/.codemason/codeindex`, so a
    // removal that left it open was refused by git there; and no registration
    // may be left pointing at a checkout that is gone.
    assert!(
        app.code_index.is_none(),
        "the removed checkout's code index was released"
    );
    assert!(
        app.session_processor.code_index_for(&worktree).is_none(),
        "no code index is registered for the removed checkout"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_inventory_marks_a_dirty_worktree_and_force_removes_it() {
    let _lock = crate::global_env_lock();
    let (mut app, _base) = app_with_project("inventory_dirty");
    app.execute_slash_command("/session list").await;
    let before = app.session.session_id.clone();
    app.execute_slash_command("/session new --project inventory_dirty --branch dirty-one")
        .await;
    settle(&mut app, |app| app.session.session_id != before).await;
    let worktree = app.session.directory.clone();
    app.execute_slash_command("/session archive").await;
    std::fs::write(worktree.join("stray.txt"), "work in progress\n").expect("write");

    let (entries, _problems) = app.cleanup_inventory();
    let worktrees = worktree_entries(&entries);
    assert_eq!(worktrees.len(), 1, "{entries:?}");
    assert_eq!(
        worktrees[0].protection.as_deref(),
        Some("has uncommitted changes"),
        "a dirty worktree is listed with the reason it is kept: {entries:?}"
    );

    // Unforced, `git worktree remove` refuses the dirty checkout.
    let report = app.cleanup_selected(&worktrees).await;
    assert!(report.removed.is_empty(), "{report:?}");
    assert!(
        report.skipped[0].contains("uncommitted changes"),
        "{report:?}"
    );
    assert!(worktree.is_dir(), "the dirty worktree was kept");

    // Forced, the work in it is discarded.
    let report = app.cleanup_selected_with(&worktrees, true).await;
    assert_eq!(report.removed.len(), 1, "{report:?}");
    assert!(!worktree.exists(), "the forced removal took the worktree");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_force_still_refuses_a_directory_that_is_no_session_worktree() {
    // Force drops the ownership and cleanliness guards, never the question of
    // whether the path is one of this project's session worktrees at all: the
    // checkbox must not become a way to delete an arbitrary directory.
    let _lock = crate::global_env_lock();
    let (app, base) = app_with_project("inventory_foreign");
    let stray = base.join("not-a-worktree");
    std::fs::create_dir_all(&stray).expect("stray dir");
    let entry = CleanupEntry {
        kind: CleanupKind::Worktree,
        label: "inventory_foreign / stray".to_string(),
        path: stray.clone(),
        project_id: Some(project_id(&app, &base, "inventory_foreign")),
        protection: None,
        link: None,
    };

    let mut app = app;
    let report = app.cleanup_selected_with(&[entry], true).await;
    assert!(report.removed.is_empty(), "{report:?}");
    assert_eq!(report.skipped.len(), 1, "{report:?}");
    assert!(
        report.skipped[0].contains("no longer a session worktree of this project"),
        "{report:?}"
    );
    assert!(
        stray.is_dir(),
        "a directory no session owns was not touched"
    );
}

/// A branch's name when git lists it, `""` when it does not.
///
/// `git branch` marks the branch checked out in the current worktree with `*`
/// and one checked out in another worktree with `+`, so the marker is trimmed
/// before the comparison.
fn branch_listing(repo: &Path, branch: &str) -> String {
    git(repo, &["branch", "--list", branch])
        .trim_start_matches(['*', '+', ' '])
        .trim()
        .to_string()
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_inventory_lists_a_leftover_review_worktree() {
    // spec `prreview` FR-013, FR-034: a review worktree a finished or crashed
    // review left behind is listed as an orphan the dialog can clear, rather
    // than hidden from the inventory for ever.
    let _lock = crate::global_env_lock();
    let (mut app, base) = app_with_project("review_tree_leftover");
    let repo = base.join("review_tree_leftover");
    let head = git(&repo, &["rev-parse", "HEAD"]);
    let project = app
        .project_manager_for_test()
        .resolve_for_dir(&repo)
        .expect("project");
    let root = base.join("trees");
    let review_tree = create_review_worktree(&project, 7, &head, &root).expect("review worktree");

    let (entries, problems) = app.cleanup_inventory();
    assert!(problems.is_empty(), "{problems:?}");
    let worktrees = worktree_entries(&entries);
    assert_eq!(
        worktrees.len(),
        1,
        "a leftover review worktree is offered: {entries:?}"
    );
    assert_eq!(worktrees[0].link, Some(WorktreeLink::Orphan), "{entries:?}");
    assert_eq!(worktrees[0].protection, None, "{entries:?}");

    let report = app.cleanup_selected(&worktrees).await;
    assert_eq!(report.removed.len(), 1, "{report:?}");
    assert!(
        !review_tree.exists(),
        "the leftover review worktree is gone"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_protects_a_review_worktree_a_live_review_holds() {
    // A running review holds its worktree: the inventory says why it is kept and
    // neither an unforced nor a forced pass removes it under the review.
    let _lock = crate::global_env_lock();
    let (mut app, base) = app_with_project("review_tree_live");
    let repo = base.join("review_tree_live");
    let head = git(&repo, &["rev-parse", "HEAD"]);
    let project = app
        .project_manager_for_test()
        .resolve_for_dir(&repo)
        .expect("project");
    let root = base.join("trees");
    let review_tree = create_review_worktree(&project, 7, &head, &root).expect("review worktree");
    app.storage
        .claim_pr_review(
            "github.com",
            "acme/app",
            7,
            &head,
            "anthropic/claude",
            codemason_storage::PrReviewClaimMode::Automatic,
        )
        .expect("claim")
        .expect("claimed");

    let (entries, problems) = app.cleanup_inventory();
    assert!(problems.is_empty(), "{problems:?}");
    let worktrees = worktree_entries(&entries);
    assert_eq!(worktrees.len(), 1, "{entries:?}");
    assert_eq!(
        worktrees[0].protection.as_deref(),
        Some("a live review is using it"),
        "{entries:?}"
    );

    let report = app.cleanup_selected_with(&worktrees, true).await;
    assert!(report.removed.is_empty(), "{report:?}");
    assert!(
        report
            .skipped
            .iter()
            .any(|line| line.contains("a live review is using it")),
        "{report:?}"
    );
    assert!(review_tree.is_dir(), "the review worktree is still on disk");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_releases_a_review_worktree_whose_owner_is_gone() {
    // spec `prreview` FR-013, FR-017, FR-034: a `running` row whose owning
    // process is gone is abandoned at once (a crash or a kill leaves it behind),
    // so it no longer protects the review worktree the dead review left: the
    // dialog lists the tree and even a forced pass removes it, instead of
    // holding it for the rest of the 60-minute abandonment window.
    let _lock = crate::global_env_lock();
    let (mut app, base) = app_with_project("review_tree_dead_owner");
    let repo = base.join("review_tree_dead_owner");
    let head = git(&repo, &["rev-parse", "HEAD"]);
    let project = app
        .project_manager_for_test()
        .resolve_for_dir(&repo)
        .expect("project");
    let root = base.join("trees");
    let review_tree = create_review_worktree(&project, 7, &head, &root).expect("review worktree");
    let claim = app
        .storage
        .claim_pr_review(
            "github.com",
            "acme/app",
            7,
            &head,
            "anthropic/claude",
            codemason_storage::PrReviewClaimMode::Automatic,
        )
        .expect("claim")
        .expect("claimed");
    // The owner identity of this process with its start time replaced by 1970:
    // a pid reused by a later process, which is what the dead review's row
    // says to the process that reads it now.
    let (prefix, _) = claim
        .owner
        .rsplit_once(':')
        .expect("the owner identity has a start time");
    app.storage
        .set_pr_review_owner_for_test(
            "github.com",
            "acme/app",
            7,
            &claim.started_at,
            &format!("{prefix}:1"),
        )
        .expect("rewrite the owner to a dead process");

    let (entries, problems) = app.cleanup_inventory();
    assert!(problems.is_empty(), "{problems:?}");
    let worktrees = worktree_entries(&entries);
    assert_eq!(worktrees.len(), 1, "{entries:?}");
    assert_eq!(
        worktrees[0].protection, None,
        "an abandoned review no longer holds its worktree: {entries:?}"
    );
    let report = app.cleanup_selected_with(&worktrees, true).await;
    assert_eq!(report.removed.len(), 1, "{report:?}");
    assert!(
        !review_tree.exists(),
        "the abandoned review's worktree is removed"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_inventory_lists_a_worktree_no_session_owns() {
    // A checkout git knows that no session row mentions - the case a dialog built
    // from the session table alone can never show. Nothing owns it, so it is not
    // protected, and it is drawn as the row that is safe to clear.
    let _lock = crate::global_env_lock();
    let (mut app, base) = app_with_project("orphan");
    let repo = base.join("orphan");
    let worktree = base.join("trees").join("zombie");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "--quiet",
            worktree.to_str().expect("utf-8 path"),
            "-b",
            "zombie-branch",
        ],
    );

    let (entries, problems) = app.cleanup_inventory();
    assert!(problems.is_empty(), "{problems:?}");
    let worktrees = worktree_entries(&entries);
    assert_eq!(worktrees.len(), 1, "{entries:?}");
    assert_eq!(worktrees[0].link, Some(WorktreeLink::Orphan), "{entries:?}");
    assert_eq!(worktrees[0].protection, None, "{entries:?}");
    assert!(
        worktrees[0].label.ends_with("zombie-branch"),
        "the row is labelled by the branch git reports: {:?}",
        worktrees[0].label
    );

    // Unforced: an orphan nothing uses needs no Force.
    let report = app.cleanup_selected(&worktrees).await;
    assert_eq!(report.removed.len(), 1, "{report:?}");
    assert!(report.skipped.is_empty(), "{report:?}");
    assert!(!worktree.exists(), "the checkout nothing owned is gone");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_cleanup_force_still_refuses_an_orphan_a_session_took_back() {
    // Force drops the live-session and uncommitted-changes guards, never the
    // ownership question: a checkout a session owns is not an orphan, whichever
    // box the dialog had ticked.
    let _lock = crate::global_env_lock();
    let (mut app, base) = app_with_project("orphan_claimed");
    app.execute_slash_command("/session list").await;
    let before = app.session.session_id.clone();
    app.execute_slash_command("/session new --project orphan_claimed --branch claimed")
        .await;
    settle(&mut app, |app| app.session.session_id != before).await;
    let worktree = app.session.directory.clone();

    // The row was drawn as an orphan; a session then claims the checkout.
    let entry = CleanupEntry {
        kind: CleanupKind::Worktree,
        label: "orphan_claimed / claimed".to_string(),
        path: worktree.clone(),
        project_id: Some(project_id(&app, &base, "orphan_claimed")),
        protection: None,
        link: Some(WorktreeLink::Orphan),
    };

    let report = app.cleanup_selected_with(&[entry], true).await;
    assert!(report.removed.is_empty(), "{report:?}");
    assert_eq!(report.skipped.len(), 1, "{report:?}");
    assert!(report.skipped[0].contains("not an orphan"), "{report:?}");
    assert!(worktree.is_dir(), "a session's checkout was kept");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_delete_session_offers_its_worktree_and_branch() {
    let _lock = crate::global_env_lock();
    let (mut app, base) = app_with_project("delete_tree");
    app.execute_slash_command("/session list").await;
    let before = app.session.session_id.clone();
    app.execute_slash_command("/session new --project delete_tree --branch gone-branch")
        .await;
    settle(&mut app, |app| app.session.session_id != before).await;
    let worktree = app.session.directory.clone();
    let id = app
        .session
        .session_id
        .clone()
        .expect("the branch session has an id");

    // The confirmation is armed with the checkout it can also remove, named
    // branch and all, and the choice starts off.
    app.request_delete_session(&id).expect("confirmation");
    let offered = app
        .row_action_worktree()
        .cloned()
        .expect("the dialog offers the worktree");
    assert_eq!(offered.path, worktree);
    assert_eq!(offered.branch.as_deref(), Some("gone-branch"));
    assert!(
        !app.row_action_confirm_worktree(),
        "the choice starts unticked"
    );

    app.row_action_confirm_toggle_worktree();
    assert!(app.row_action_confirm_worktree());
    app.row_action_confirm_accept();

    assert!(
        app.storage.session_checkout(&id).expect("read").is_none(),
        "the session is gone"
    );
    assert!(!worktree.exists(), "the checkout went with the session");
    assert!(
        branch_listing(&base.join("delete_tree"), "gone-branch").is_empty(),
        "the branch went too"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_delete_session_leaves_its_worktree_unless_chosen() {
    let _lock = crate::global_env_lock();
    let (mut app, base) = app_with_project("delete_tree_kept");
    app.execute_slash_command("/session list").await;
    let before = app.session.session_id.clone();
    app.execute_slash_command("/session new --project delete_tree_kept --branch kept-branch")
        .await;
    settle(&mut app, |app| app.session.session_id != before).await;
    let worktree = app.session.directory.clone();
    let id = app
        .session
        .session_id
        .clone()
        .expect("the branch session has an id");

    app.request_delete_session(&id).expect("confirmation");
    app.row_action_confirm_accept();

    assert!(
        app.storage.session_checkout(&id).expect("read").is_none(),
        "the session is gone"
    );
    assert!(worktree.is_dir(), "the checkout stays on disk");
    assert_eq!(
        branch_listing(&base.join("delete_tree_kept"), "kept-branch"),
        "kept-branch",
        "its branch stays too"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // current-thread runtime; the lock pins the roots
async fn test_delete_session_with_a_dirty_worktree_keeps_it_and_says_so() {
    // The choice removes the checkout, it does not discard work: a dirty checkout
    // stays, the delete the person answered Yes to still happens, and the status
    // line says what was kept.
    let _lock = crate::global_env_lock();
    let (mut app, _base) = app_with_project("delete_tree_dirty");
    app.execute_slash_command("/session list").await;
    let before = app.session.session_id.clone();
    app.execute_slash_command("/session new --project delete_tree_dirty --branch dirty-gone")
        .await;
    settle(&mut app, |app| app.session.session_id != before).await;
    let worktree = app.session.directory.clone();
    let id = app
        .session
        .session_id
        .clone()
        .expect("the branch session has an id");
    std::fs::write(worktree.join("stray.txt"), "work in progress\n").expect("write");

    app.request_delete_session(&id).expect("confirmation");
    app.row_action_confirm_toggle_worktree();
    app.row_action_confirm_accept();

    assert!(
        app.storage.session_checkout(&id).expect("read").is_none(),
        "the session is gone"
    );
    assert!(worktree.is_dir(), "the dirty checkout was kept");
    assert_eq!(
        app.status,
        status_text::session_worktree_kept(
            &worktree,
            codemason_agent::project::worktree::UNCOMMITTED_CHANGES
        ),
        "the status line says what was kept: {}",
        app.status
    );
}
