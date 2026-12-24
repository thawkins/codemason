//! Tests for the per-turn workspace snapshots behind `/undo` and `/redo`.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use codemason_agent::session::turn_snapshot::{SnapshotRepo, expire_in_store};

/// A fresh project directory (with a `.git` marker) and snapshot store under
/// the git-ignored `target/temp/` tree.
fn fixture(name: &str) -> (PathBuf, SnapshotRepo) {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/turn_snapshot")
        .join(name);
    let _ = std::fs::remove_dir_all(&base);
    let project = base.join("project");
    std::fs::create_dir_all(project.join(".git")).expect("project dir");
    let project = project.canonicalize().expect("canonical project dir");
    let repo = SnapshotRepo::in_store(&base.join("store"), &project).expect("snapshot repo");
    (project, repo)
}

fn write(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(path, content).expect("write");
}

fn read(root: &Path, rel: &str) -> Option<String> {
    std::fs::read_to_string(root.join(rel)).ok()
}

#[test]
fn test_snapshot_repo_requires_a_git_work_tree() {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/temp/turn_snapshot");
    let plain = base.join("no_git_here");
    std::fs::create_dir_all(&plain).expect("mkdir");
    // `target/temp` sits inside this repository, so resolve from the filesystem
    // root instead to get a directory with no `.git` above it.
    assert!(SnapshotRepo::in_store(&base.join("store"), Path::new("/")).is_none());
    let nested = SnapshotRepo::in_store(&base.join("store"), &plain).expect("repo above");
    assert!(plain.starts_with(nested.root()));
}

#[tokio::test]
async fn test_restore_reverts_edits_creations_and_deletions() {
    let (project, repo) = fixture("restore");
    write(&project, "kept.txt", "original");
    write(&project, "sub/removed.txt", "will be deleted by the turn");
    repo.record_turn("s1", "m1").await.expect("record");

    // The turn edits one file, creates one and deletes one.
    write(&project, "kept.txt", "edited");
    write(&project, "created.txt", "new");
    std::fs::remove_file(project.join("sub/removed.txt")).expect("rm");

    let tree = repo.turn_tree("s1", "m1").await.expect("turn tree");
    let (after_turn, mut changed) = repo.restore(&tree).await.expect("undo");
    changed.sort();

    assert_eq!(changed, ["created.txt", "kept.txt", "sub/removed.txt"]);
    assert_eq!(read(&project, "kept.txt").as_deref(), Some("original"));
    assert_eq!(read(&project, "created.txt"), None);
    assert_eq!(
        read(&project, "sub/removed.txt").as_deref(),
        Some("will be deleted by the turn")
    );

    // Redo: restoring the replaced state brings the turn's changes back.
    repo.restore(&after_turn).await.expect("redo");
    assert_eq!(read(&project, "kept.txt").as_deref(), Some("edited"));
    assert_eq!(read(&project, "created.txt").as_deref(), Some("new"));
    assert_eq!(read(&project, "sub/removed.txt"), None);
}

#[tokio::test]
async fn test_record_turn_keeps_the_first_snapshot() {
    let (project, repo) = fixture("first_wins");
    write(&project, "a.txt", "before");
    repo.record_turn("s1", "m1").await.expect("record");
    let first = repo.turn_tree("s1", "m1").await.expect("tree");

    write(&project, "a.txt", "after first tool call");
    repo.record_turn("s1", "m1").await.expect("record again");

    assert_eq!(repo.turn_tree("s1", "m1").await, Some(first));
    assert_eq!(repo.turn_tree("s1", "other").await, None);
    assert_eq!(repo.turn_tree("s2", "m1").await, None);
}

#[tokio::test]
async fn test_ignored_files_are_neither_recorded_nor_restored() {
    let (project, repo) = fixture("ignored");
    write(&project, ".gitignore", "build/\n");
    write(&project, "build/out.bin", "v1");
    repo.record_turn("s1", "m1").await.expect("record");

    write(&project, "build/out.bin", "v2");
    let tree = repo.turn_tree("s1", "m1").await.expect("tree");
    let (_, changed) = repo.restore(&tree).await.expect("restore");

    assert!(changed.is_empty(), "{changed:?}");
    assert_eq!(read(&project, "build/out.bin").as_deref(), Some("v2"));
}

#[tokio::test]
async fn test_set_and_forget_turn_tree() {
    let (project, repo) = fixture("set_forget");
    write(&project, "a.txt", "one");
    let one = repo.track().await.expect("track");
    write(&project, "a.txt", "two");
    repo.record_turn("s1", "m1").await.expect("record");

    repo.set_turn_tree("s1", "m1", &one).await.expect("set");
    assert_eq!(repo.turn_tree("s1", "m1").await, Some(one));

    repo.forget_turn("s1", "m1").await.expect("forget");
    assert_eq!(repo.turn_tree("s1", "m1").await, None);
}

#[tokio::test]
async fn test_turn_tree_does_not_create_the_store() {
    let (_project, repo) = fixture("lazy");
    assert_eq!(repo.turn_tree("s1", "m1").await, None);
    let store = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/turn_snapshot/lazy/store");
    assert!(
        !store.exists(),
        "a lookup must not create the shadow repository"
    );
}

/// Two sessions in one project share a shadow repository and its index.
/// Concurrent `record_turn` calls must serialize so neither loses its snapshot
/// to `index.lock` contention or records the other's tree.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn test_concurrent_record_turns_all_succeed() {
    let (project, repo) = fixture("concurrent");
    write(&project, "a.txt", "before");
    let mut tasks = Vec::new();
    for i in 0..6 {
        let repo = repo.clone();
        let session = format!("s{i}");
        tasks.push(tokio::spawn(async move {
            repo.record_turn(&session, "m1").await.map(|()| session)
        }));
    }
    for task in tasks {
        let session = task.await.expect("join").expect("record_turn must succeed");
        assert!(
            repo.turn_tree(&session, "m1").await.is_some(),
            "every concurrent turn keeps its snapshot"
        );
    }
}

const DAY: Duration = Duration::from_hours(24);

/// The store root and shadow repository directory behind [`fixture`].
fn store_of(name: &str) -> (PathBuf, PathBuf) {
    let store = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/turn_snapshot")
        .join(name)
        .join("store");
    let git_dir = std::fs::read_dir(&store)
        .expect("store")
        .next()
        .expect("one shadow repository")
        .expect("entry")
        .path();
    (store, git_dir)
}

/// Makes every file under `path` look `age` old.
fn backdate(path: &Path, age: Duration) {
    if path.is_dir() {
        for entry in std::fs::read_dir(path).expect("read_dir") {
            backdate(&entry.expect("entry").path(), age);
        }
        return;
    }
    // Git writes its objects read-only, which `set_modified` cannot open.
    let mut permissions = std::fs::metadata(path).expect("metadata").permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    std::fs::set_permissions(path, permissions).expect("make writable");
    std::fs::File::options()
        .write(true)
        .open(path)
        .expect("open")
        .set_modified(SystemTime::now() - age)
        .expect("set mtime");
}

/// Whether the shadow repository at `git_dir` still holds object `id`.
fn has_object(git_dir: &Path, id: &str) -> bool {
    std::process::Command::new("git")
        .arg("--git-dir")
        .arg(git_dir)
        .args(["cat-file", "-e", id])
        .stderr(std::process::Stdio::null())
        .status()
        .expect("git")
        .success()
}

/// An expired turn loses its ref and its objects; a recent turn in the same
/// project can still be restored, also after a second pass.
#[tokio::test]
async fn test_expiry_drops_old_turns_and_keeps_recent_ones() {
    let (project, repo) = fixture("expiry");
    write(&project, "a.txt", "old state");
    repo.record_turn("s1", "old").await.expect("record");
    let old_tree = repo.turn_tree("s1", "old").await.expect("old tree");
    let (store, git_dir) = store_of("expiry");
    backdate(&git_dir, DAY * 20);
    write(&project, "a.txt", "recent state");
    repo.record_turn("s1", "recent").await.expect("record");
    assert!(has_object(&git_dir, &old_tree));

    let report = expire_in_store(&store, DAY * 14).await.expect("expire");

    assert_eq!((report.turns, report.stores, report.failed), (1, 0, 0));
    assert_eq!(repo.turn_tree("s1", "old").await, None);
    assert!(
        !has_object(&git_dir, &old_tree),
        "the expired snapshot must be freed, not only forgotten"
    );

    // The pass must not hide the age of the turns it keeps.
    let again = expire_in_store(&store, DAY * 14).await.expect("expire");
    assert_eq!((again.turns, again.stores, again.failed), (0, 0, 0));
    backdate(&git_dir.join("refs"), DAY * 13);
    let still = expire_in_store(&store, DAY * 14).await.expect("expire");
    assert_eq!(still.turns, 0);

    write(&project, "a.txt", "changed by the turn");
    let tree = repo.turn_tree("s1", "recent").await.expect("recent tree");
    repo.restore(&tree).await.expect("restore");
    assert_eq!(read(&project, "a.txt").as_deref(), Some("recent state"));
    backdate(&git_dir.join("refs"), DAY * 15);
    let last = expire_in_store(&store, DAY * 14).await.expect("expire");
    assert_eq!(last.turns, 1, "a kept turn expires once it is old enough");
}

/// A project whose turns have all expired loses its whole shadow repository,
/// and the next turn there starts a new one.
#[tokio::test]
async fn test_expiry_removes_a_store_with_no_turns_left() {
    let (project, repo) = fixture("expiry_store");
    write(&project, "a.txt", "one");
    repo.record_turn("s1", "m1").await.expect("record");
    let (store, git_dir) = store_of("expiry_store");
    backdate(&git_dir, DAY * 20);
    // Neither is a shadow repository, so neither may be touched.
    write(&store, "notes/keep.txt", "not a snapshot");
    // Left behind by a removal that was interrupted.
    write(&store, "0123456789abcdef.expired/HEAD", "leftover");

    let report = expire_in_store(&store, DAY * 14).await.expect("expire");

    assert_eq!((report.turns, report.stores, report.failed), (1, 1, 0));
    assert!(!git_dir.exists());
    assert!(!store.join("0123456789abcdef.expired").exists());
    assert!(store.join("notes/keep.txt").exists());
    assert_eq!(read(&project, "a.txt").as_deref(), Some("one"));

    repo.record_turn("s1", "m2").await.expect("record again");
    assert!(repo.turn_tree("s1", "m2").await.is_some());
}

/// `/redo` holds a tree no ref names, so a store used inside the window stays
/// even when its last turn expires, and the state to redo stays in it.
#[tokio::test]
async fn test_expiry_keeps_the_state_a_recent_undo_replaced() {
    let (project, repo) = fixture("expiry_redo");
    write(&project, "a.txt", "before");
    repo.record_turn("s1", "m1").await.expect("record");
    let (store, git_dir) = store_of("expiry_redo");
    backdate(&git_dir, DAY * 20);
    write(&project, "a.txt", "after");
    let tree = repo.turn_tree("s1", "m1").await.expect("tree");
    let (redo, _) = repo.restore(&tree).await.expect("undo");

    let report = expire_in_store(&store, DAY * 14).await.expect("expire");

    assert_eq!((report.turns, report.stores, report.failed), (1, 0, 0));
    repo.restore(&redo).await.expect("redo");
    assert_eq!(read(&project, "a.txt").as_deref(), Some("after"));
}

/// One damaged shadow repository does not stop the others from expiring.
#[tokio::test]
async fn test_expiry_continues_past_a_damaged_store() {
    let (project, repo) = fixture("expiry_damaged");
    write(&project, "a.txt", "one");
    repo.record_turn("s1", "m1").await.expect("record");
    let (store, git_dir) = store_of("expiry_damaged");
    backdate(&git_dir, DAY * 20);
    write(&store, "0000000000000000/refs/codemason/s1/m1", "not a ref");
    backdate(&store.join("0000000000000000"), DAY * 20);

    let report = expire_in_store(&store, DAY * 14).await.expect("expire");

    assert_eq!((report.turns, report.stores, report.failed), (1, 1, 1));
}

/// A computer that never recorded a turn has no store to expire.
#[tokio::test]
async fn test_expiry_without_a_store_does_nothing() {
    let (_project, _repo) = fixture("expiry_missing");
    let store = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/turn_snapshot/expiry_missing/store");
    let report = expire_in_store(&store, DAY * 14).await.expect("expire");
    assert_eq!((report.turns, report.stores, report.failed), (0, 0, 0));
    assert!(!store.exists());
}
