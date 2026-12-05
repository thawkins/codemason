//! Tests-only coverage for `TeamStore` lifecycle + naming helpers
//! (`codemason_agent::team::store`): slugify, list_teams, load/save (sync +
//! blocking), the `initialize_existing_without_config` recovery path, and the
//! `find_project_teams_dir` walk-up.

#![allow(unsafe_code)] // Rust 2024 `set_var` for the HOME redirect below.

use codemason_agent::team::{
    TeamStore, find_project_teams_dir, global_teams_dir, slugify_team_name,
};

#[test]
fn slugify_team_name_normalises_arbitrary_input() {
    // Trailing punctuation becomes a trailing hyphen (interior symbols become
    // hyphens and are not trimmed).
    assert_eq!(slugify_team_name("My Team!"), "my-team-");
    assert_eq!(slugify_team_name("  padded  "), "padded");
    assert_eq!(slugify_team_name("a_b.c"), "a-b-c");
    // A leading non-alphanumeric is stripped; an all-symbol name falls back.
    assert_eq!(slugify_team_name("---"), "team");
    assert_eq!(slugify_team_name(""), "team");
    // Length is capped at 64 characters.
    assert_eq!(slugify_team_name(&"x".repeat(200)).len(), 64);
}

#[test]
fn find_project_teams_dir_walks_up_to_the_codemason_root() {
    // System temp dir on purpose: this test needs a directory outside any git
    // repository or project, and target/temp is inside the workspace.
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("project");
    let nested = root.join("a").join("b").join("c");
    std::fs::create_dir_all(&nested).expect("nested");
    std::fs::create_dir_all(root.join(".codemason")).expect(".codemason");

    let found = find_project_teams_dir(&nested).expect("found from nested dir");
    assert_eq!(found, root.join(".codemason").join("teams"));

    // A tree without any `.codemason/` yields None.
    let bare = tmp.path().join("bare");
    std::fs::create_dir_all(&bare).expect("bare");
    assert!(find_project_teams_dir(&bare).is_none());
}

#[test]
fn list_teams_includes_project_teams_sorted() {
    let tmp = crate::test_temp_dir().expect("tempdir");
    let workspace = tmp.path().join("ws");
    std::fs::create_dir_all(workspace.join(".codemason")).expect(".codemason");

    TeamStore::create("beta-team", "lead", &workspace, true).expect("create beta");
    TeamStore::create("alpha-team", "lead", &workspace, true).expect("create alpha");

    let teams = TeamStore::list_teams(&workspace);
    let names: Vec<&str> = teams.iter().map(|(n, _, _)| n.as_str()).collect();
    // Project-local teams are present and the list is sorted alphabetically.
    assert!(names.contains(&"alpha-team"));
    assert!(names.contains(&"beta-team"));
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(names, sorted, "list must be sorted");

    // The project-local entries are flagged `true`.
    let alpha = teams
        .iter()
        .find(|(n, _, _)| n == "alpha-team")
        .expect("alpha");
    assert!(alpha.2, "project teams are flagged project-local");
}

#[test]
fn list_teams_checked_reports_an_unreadable_project_root() {
    let tmp = crate::test_temp_dir().expect("tempdir");
    let workspace = tmp.path().join("ws");
    // A *file* where the teams directory belongs: `read_dir` fails with
    // `NotADirectory` rather than the absent-root `NotFound`, so the failure is
    // reported instead of being read as "this project has no teams".
    std::fs::create_dir_all(workspace.join(".codemason")).expect(".codemason");
    std::fs::write(
        workspace.join(".codemason").join("teams"),
        "not a directory",
    )
    .expect("blocking file");

    let err = TeamStore::list_teams_checked(&workspace)
        .expect_err("an unreadable teams root must be reported");
    let text = err.to_string();
    assert!(
        text.contains("teams"),
        "the error must name the root it could not read: {text}"
    );

    // The infallible wrapper keeps its best-effort contract.
    let best_effort = TeamStore::list_teams(&workspace);
    assert_eq!(best_effort, Vec::new());
}

#[test]
fn list_teams_checked_treats_a_missing_root_as_empty() {
    // No `.codemason/` at all: neither root exists, which is not a failure.
    let tmp = crate::test_temp_dir().expect("tempdir");
    let workspace = tmp.path().join("bare");
    std::fs::create_dir_all(&workspace).expect("workspace");

    let teams = TeamStore::list_teams_checked(&workspace).expect("a missing root is not an error");
    assert!(teams.is_empty(), "{teams:?}");
}

#[test]
fn load_and_save_round_trip_and_missing_dir_errors() {
    let tmp = crate::test_temp_dir().expect("tempdir");
    let workspace = tmp.path().join("ws");
    std::fs::create_dir_all(workspace.join(".codemason")).expect(".codemason");

    let mut store = TeamStore::create("round-trip", "lead", &workspace, true).expect("create");
    store
        .add_member(codemason_agent::team::TeamMember::new(
            "alice", "tm-001", "general",
        ))
        .expect("add member");

    let reloaded = TeamStore::load(&store.dir).expect("load");
    assert_eq!(reloaded.config.name, "round-trip");
    assert_eq!(reloaded.config.lead_session_id, "lead");
    assert_eq!(reloaded.config.members.len(), 1);

    // Loading a directory without a config.json fails.
    let empty = tmp.path().join("empty-team");
    std::fs::create_dir_all(&empty).expect("empty dir");
    assert!(TeamStore::load(&empty).is_err());
}

#[test]
fn load_by_name_resolves_a_project_team() {
    let tmp = crate::test_temp_dir().expect("tempdir");
    let workspace = tmp.path().join("ws");
    std::fs::create_dir_all(workspace.join(".codemason")).expect(".codemason");
    TeamStore::create("named-team", "lead", &workspace, true).expect("create");

    let loaded = TeamStore::load_by_name("named-team", &workspace).expect("load by name");
    assert_eq!(loaded.config.name, "named-team");

    assert!(
        TeamStore::load_by_name("ghost", &workspace).is_err(),
        "unknown name must error"
    );
}

#[test]
fn initialize_existing_without_config_recovers_a_partially_created_team() {
    let tmp = crate::test_temp_dir().expect("tempdir");
    let workspace = tmp.path().join("ws");
    let teams_dir = workspace.join(".codemason").join("teams");
    std::fs::create_dir_all(teams_dir.join("partial-team")).expect("partial dir");

    let store = TeamStore::initialize_existing_without_config("partial-team", "lead", &workspace)
        .expect("initialise");
    assert_eq!(store.config.name, "partial-team");
    assert!(store.dir.join("config.json").exists());
    assert!(store.dir.join("mailbox").is_dir());

    // Running it again fails because config.json now exists.
    assert!(
        TeamStore::initialize_existing_without_config("partial-team", "lead", &workspace).is_err()
    );
}

#[test]
fn next_agent_id_increments_from_existing_members() {
    let tmp = crate::test_temp_dir().expect("tempdir");
    let workspace = tmp.path().join("ws");
    std::fs::create_dir_all(workspace.join(".codemason")).expect(".codemason");
    let mut store = TeamStore::create("id-team", "lead", &workspace, true).expect("create");

    assert_eq!(store.config.next_agent_id(), "tm-001");
    store
        .add_member(codemason_agent::team::TeamMember::new(
            "a", "tm-003", "general",
        ))
        .expect("add");
    assert_eq!(store.config.next_agent_id(), "tm-004", "max numeric id + 1");
}

#[test]
fn global_teams_dir_is_under_the_config_home() {
    // Read-only: just assert the resolver returns a path ending in `teams`.
    if let Some(dir) = global_teams_dir() {
        assert_eq!(dir.file_name().and_then(|n| n.to_str()), Some("teams"));
    }
}

#[tokio::test]
async fn blocking_store_wrappers_round_trip() {
    let tmp = crate::test_temp_dir().expect("tempdir");
    let workspace = tmp.path().join("ws");
    std::fs::create_dir_all(workspace.join(".codemason")).expect(".codemason");
    let store = TeamStore::create("blocking-team", "lead", &workspace, true).expect("create");
    let dir = store.dir.clone();

    let loaded = TeamStore::load_blocking(dir.clone())
        .await
        .expect("load blocking");
    assert_eq!(loaded.config.name, "blocking-team");

    let by_name = TeamStore::load_by_name_blocking("blocking-team".to_string(), workspace.clone())
        .await
        .expect("load by name blocking");
    by_name.save_blocking().await.expect("save blocking");
}

#[test]
fn find_project_teams_dir_stops_below_the_home_folder() {
    // `~/.codemason` is the legacy global dir, never a project marker.
    let _env = crate::global_env_lock();
    let tmp = crate::test_temp_dir().expect("tempdir");
    let home = tmp.path().join("home");
    let project = home.join("project").join("src");
    std::fs::create_dir_all(&project).expect("project");
    std::fs::create_dir_all(home.join(".codemason")).expect("home .codemason");
    let previous = std::env::var_os("HOME");
    // SAFETY: the binary-wide env lock is held for the whole mutation.
    unsafe { std::env::set_var("HOME", &home) };

    let without_own = find_project_teams_dir(&project);
    std::fs::create_dir_all(home.join("project").join(".codemason")).expect(".codemason");
    let with_own = find_project_teams_dir(&project);

    // SAFETY: as above.
    match previous {
        Some(value) => unsafe { std::env::set_var("HOME", value) },
        None => unsafe { std::env::remove_var("HOME") },
    }
    assert_eq!(without_own, None, "home's .codemason is not the project's");
    assert_eq!(
        with_own,
        Some(home.join("project").join(".codemason").join("teams")),
        "a project's own .codemason below home is still found"
    );
}
