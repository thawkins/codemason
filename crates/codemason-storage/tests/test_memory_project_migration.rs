//! Regression test for `memories.project_id` and [`SCHEMA_VERSION`].
//!
//! Structured memories used to be scoped by the directory of the session that
//! recorded them. A session with its own git worktree runs in
//! `.../worktrees/<project>-<first 8 of the project id>/<branch>`, a directory
//! that belongs to that one session and disappears with it, so every new session
//! (and every restart) found an empty store while the rows were still in the
//! database. Memories are keyed by the project they belong to now, and the
//! migration has to re-key the rows the earlier release wrote, or an upgrade
//! would silently hide everything already stored.
//!
//! This test starts from the shape version 18 left behind: no `project_id`
//! column, no index over it, and `schema_version = 18`, holding one memory per
//! way a row can be resolved:
//!
//! 1. the session that owned the directory is still on record;
//! 2. the directory is the project's own worktree (a session with no worktree);
//! 3. the directory is a session worktree whose session has been deleted, so
//!    only the `<name>-<id prefix>` layout says which project it was;
//! 4. nothing identifies the directory, so the row keeps its legacy key and
//!    stays visible where it was written.
//!
//! The fixture lives under the git-ignored `target/temp/` tree, so a test run
//! leaves the repository untouched.

use std::path::{Path, PathBuf};

use codemason_storage::{MemoryScope, SCHEMA_VERSION, Storage};

/// The schema version the release that keyed memories by directory wrote.
/// Frozen: it names what that binary left on disk, so it stays 18 however far
/// [`SCHEMA_VERSION`] moves on.
const PRE_PROJECT_ID_VERSION: &str = "18";

/// A database file unique to `name`, under the git-ignored `target/temp/` tree.
fn db_path(name: &str) -> PathBuf {
    // Per-process directory, as the other migration tests use: a fixed shared
    // path lets a concurrent run of this test delete the database and its WAL
    // files from under this one mid-test.
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/memory_project_migration")
        .join(std::process::id().to_string())
        .join(name);
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(&dir).expect("create fixture dir");
    dir.join("codemason.db")
}

/// Rewinds the open database to the shape the version-18 release left behind:
/// no `project_id` column, no index over it, and its `schema_version`.
fn rewind_to_pre_project_id(storage: &Storage) {
    let guard = storage.conn_lock_for_test().expect("lock");
    guard
        .execute_batch(&format!(
            "DROP INDEX IF EXISTS idx_memories_project_id;
             ALTER TABLE memories DROP COLUMN project_id;
             UPDATE settings SET value = '{PRE_PROJECT_ID_VERSION}' \
             WHERE key = 'schema_version';"
        ))
        .expect("rewind to a pre-project_id schema");
}

#[test]
fn upgrading_keys_existing_memories_to_their_project() {
    let path = db_path("upgrade");
    let project_id;
    let live_worktree;
    let dead_worktree;
    let (
        via_session,
        via_worktree_root,
        via_dead_worktree,
        via_subdirectory,
        via_basename,
        team_bucket,
        unclassified,
        sibling_checkout,
    );

    {
        let storage = Storage::open(&path).expect("create fixture database");
        let project = storage.ensure_project("/work/repo").expect("project");
        project_id = project.id.clone();
        let short: String = project_id.chars().take(8).collect();

        // A session in its own worktree of the project: `sessions.worktree` is
        // the evidence the migration resolves rule 1 from.
        live_worktree = format!("/work/worktrees/repo-{short}/live_branch");
        storage
            .create_session("s-live", &live_worktree)
            .expect("session");
        {
            let conn = storage.conn_lock_for_test().expect("lock");
            conn.execute(
                "UPDATE sessions SET project_id = ?1, worktree = ?2 WHERE id = 's-live'",
                rusqlite::params![project_id, live_worktree],
            )
            .expect("bind the session to its project");
        }

        // A worktree whose session row is gone, so only the layout identifies it.
        dead_worktree = format!("/work/worktrees/repo-{short}/dead_branch");

        via_session = storage
            .create_memory(
                "one",
                "fact",
                "test",
                0.8,
                &live_worktree,
                "",
                "s-live",
                &[],
            )
            .expect("create");
        via_worktree_root = storage
            .create_memory("two", "fact", "test", 0.8, "/work/repo", "", "s-live", &[])
            .expect("create");
        via_dead_worktree = storage
            .create_memory(
                "three",
                "fact",
                "test",
                0.8,
                &dead_worktree,
                "",
                "s-gone",
                &[],
            )
            .expect("create");
        unclassified = storage
            .create_memory(
                "four",
                "fact",
                "test",
                0.8,
                "/somewhere/else/notes",
                "",
                "s-old",
                &[],
            )
            .expect("create");

        // A row written from a subdirectory of the checkout by a session that is
        // gone: only the nearest project root identifies it.
        via_subdirectory = storage
            .create_memory(
                "five",
                "fact",
                "test",
                0.8,
                "/work/repo/src",
                "",
                "s-gone",
                &[],
            )
            .expect("create");

        // A row an older release keyed by the basename of its session's
        // worktree, which is what the directory key was before full paths. Its
        // recorded session identifies the project.
        via_basename = storage
            .create_memory("six", "fact", "test", 0.8, "live_branch", "", "s-live", &[])
            .expect("create");

        // A team's bucket, written by `team_memory_write`, is keyed in the team
        // namespace: a project called `repo` must never claim it.
        team_bucket = storage
            .create_memory(
                "seven",
                "workflow",
                "team_memory_write",
                0.7,
                "repo",
                "",
                "s-gone",
                &[],
            )
            .expect("create");

        // `/work/repo2` is a different checkout, not a subdirectory of
        // `/work/repo`: the prefix match is judged on whole path components.
        sibling_checkout = storage
            .create_memory(
                "eight",
                "fact",
                "test",
                0.8,
                "/work/repo2/src",
                "",
                "s-gone",
                &[],
            )
            .expect("create");

        rewind_to_pre_project_id(&storage);
    }

    // Reopening runs the migration against the rewound shape.
    let storage = Storage::open(&path).expect("reopen");
    let read = |id: i64| {
        storage
            .get_memory(id)
            .expect("read")
            .expect("row")
            .project_id
    };

    assert_eq!(
        read(via_session),
        project_id,
        "the row is re-keyed from the session that owned its directory"
    );
    assert_eq!(
        read(via_worktree_root),
        project_id,
        "a row written in the project's own worktree is re-keyed from the projects table"
    );
    assert_eq!(
        read(via_dead_worktree),
        project_id,
        "a deleted session's worktree row is re-keyed from the <name>-<id prefix> layout"
    );
    assert_eq!(
        read(via_subdirectory),
        project_id,
        "a row written from a subdirectory is re-keyed from the nearest project root"
    );
    assert_eq!(
        read(via_basename),
        project_id,
        "a basename an older release wrote is re-keyed from the session that wrote it"
    );
    assert_eq!(
        read(team_bucket),
        "team:repo",
        "a team bucket is keyed in the team namespace, not as the project called `repo`"
    );
    assert_eq!(
        read(unclassified),
        "",
        "a row nothing identifies keeps its legacy directory key"
    );
    assert_eq!(
        read(sibling_checkout),
        "",
        "a path that only shares a prefix with a project root is a different checkout"
    );

    // And the re-keyed rows are what the project's scope now finds: a session
    // working in the project's own worktree sees the rows the worktree sessions
    // wrote.
    let project_scope = storage.memory_scope(Path::new("/work/repo"));
    assert_eq!(project_scope.project_id, project_id);
    assert_eq!(
        storage
            .count_memories_in_scope(&project_scope)
            .expect("count"),
        5,
        "every row of the project is visible from the project itself"
    );
    assert!(
        storage
            .list_memories_in_scope(&project_scope, 10)
            .expect("list")
            .iter()
            .all(|row| row.project_id == project_id),
        "the unclassified row, the sibling checkout and the team's bucket stay out of \
         the project's scope"
    );

    // A session in a worktree resolves through its own row, which is what a
    // fresh session after a restart carries.
    let session_scope = storage.memory_scope_for_session("s-live", Path::new(&live_worktree));
    assert_eq!(session_scope.project_id, project_id);
    assert_eq!(
        storage
            .count_memories_in_scope(&session_scope)
            .expect("count"),
        5
    );
}

#[test]
fn a_scope_admits_only_its_own_rows() {
    let storage = Storage::open_in_memory().expect("storage");
    let alpha = storage.ensure_project("/work/alpha").expect("project");
    let beta = storage.ensure_project("/work/beta").expect("project");

    // A team's bucket whose team happens to be called `alpha`, so its `project`
    // column reads exactly like a legacy directory key.
    let team = storage
        .create_memory(
            "t",
            "workflow",
            "team_memory_write",
            0.7,
            "alpha",
            "team:alpha",
            "",
            &[],
        )
        .expect("team row");
    // A row an earlier release keyed by the directory of its session.
    let legacy = storage
        .create_memory("l", "fact", "test", 0.8, "/work/alpha", "", "", &[])
        .expect("legacy row");
    // A row with neither key: nothing on record says whose it is.
    let orphan = storage
        .create_memory("o", "fact", "test", 0.8, "", "", "", &[])
        .expect("orphan row");
    let beta_row = storage
        .create_memory("b", "fact", "test", 0.8, "/work/beta", "", "", &[])
        .expect("beta row");
    storage
        .create_memory("k", "fact", "test", 0.8, "/work/beta", &beta.id, "", &[])
        .expect("beta row");

    let scoped = |scope: &MemoryScope| -> Vec<i64> {
        let mut ids: Vec<i64> = storage
            .list_memories_in_scope(scope, 50)
            .expect("list")
            .into_iter()
            .map(|row| row.id)
            .collect();
        ids.sort_unstable();
        ids
    };

    // A project's own scope: its keyed and legacy rows, and nothing else.
    let alpha_scope = storage.memory_scope(Path::new("/work/alpha"));
    assert_eq!(alpha_scope.project_id, alpha.id);
    assert_eq!(scoped(&alpha_scope), vec![legacy]);

    // The fallback a resolution error leaves behind - no project id, the
    // directory alone - reaches the legacy row and no keyed one. The team's
    // bucket is named `alpha` too, and must not be handed over.
    let unresolved = MemoryScope {
        project_id: String::new(),
        directory: PathBuf::from("/work/alpha"),
    };
    assert_eq!(scoped(&unresolved), vec![legacy]);

    // A scope with no key of any kind matches nothing rather than everything.
    let empty = MemoryScope::default();
    assert_eq!(
        scoped(&empty),
        Vec::<i64>::new(),
        "a scopeless scope must not match every row"
    );

    // Clearing a scope takes only what that scope is: the orphan and the team's
    // bucket survive a clear of beta, and so does alpha's row.
    let beta_scope = storage.memory_scope(Path::new("/work/beta"));
    assert_eq!(
        storage.clear_memories_in_scope(&beta_scope).expect("clear"),
        2
    );
    assert!(storage.get_memory(team).expect("read").is_some());
    assert!(storage.get_memory(legacy).expect("read").is_some());
    assert!(storage.get_memory(orphan).expect("read").is_some());
    assert!(storage.get_memory(beta_row).expect("read").is_none());
}

#[test]
fn the_recorded_schema_version_is_current_after_the_migration() {
    let storage = Storage::open(&db_path("version")).expect("open");
    let recorded = storage
        .get_setting("schema_version")
        .expect("read schema_version")
        .expect("recorded");
    assert_eq!(recorded, SCHEMA_VERSION.to_string());
}
