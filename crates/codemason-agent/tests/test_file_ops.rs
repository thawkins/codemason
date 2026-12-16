//! Tests-only coverage for the concurrent/batched file-operation API
//! (`codemason_agent::file_ops`).
//!
//! Exercises [`ConcurrentFileReader::read_paths`] (happy path plus the
//! unreadable-file branch), the [`EditStaging`] dry-run short-circuit, the
//! commit happy path, and the checksum-mismatch conflict branch. No
//! production code is modified; all I/O stays inside a temp directory.

use std::path::PathBuf;

use codemason_agent::file_ops::{ConcurrentFileReader, EditStaging, apply_batch_edits};

fn write(dir: &std::path::Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent");
    }
    std::fs::write(&path, body).expect("write file");
    path
}

#[tokio::test]
async fn concurrent_read_paths_preserves_order_and_reports_lines() {
    let dir = crate::test_temp_dir().expect("tempdir");
    let a = write(dir.path(), "a.txt", "one\ntwo\nthree\n");
    let b = write(dir.path(), "b.txt", "single\n");

    let reader = ConcurrentFileReader::new().with_concurrency(2);
    let results = reader
        .read_paths(vec![a.clone(), b.clone()])
        .await
        .expect("read_paths ok");

    assert_eq!(results.len(), 2);
    assert_eq!(results[0].path, a);
    assert_eq!(results[0].content.as_deref(), Some("one\ntwo\nthree\n"));
    assert_eq!(results[0].lines, Some(3));
    assert!(results[0].err.is_none());
    assert_eq!(results[1].path, b);
    assert_eq!(results[1].lines, Some(1));
}

#[tokio::test]
async fn concurrent_read_paths_records_missing_file_error() {
    let dir = crate::test_temp_dir().expect("tempdir");
    let missing = dir.path().join("does-not-exist.txt");

    let reader = ConcurrentFileReader::new();
    let results = reader
        .read_paths(vec![missing.clone()])
        .await
        .expect("read_paths should not fail the batch");

    assert_eq!(results.len(), 1);
    assert!(results[0].content.is_none());
    assert!(
        results[0].err.is_some(),
        "missing file must record an error"
    );
    assert!(results[0].lines.is_none());
}

#[tokio::test]
async fn staging_dry_run_reports_applied_without_writing() {
    let dir = crate::test_temp_dir().expect("tempdir");
    let path = write(dir.path(), "conf.txt", "original\n");

    let mut staging = EditStaging::new(true);
    staging
        .stage_edit(&path, "rewritten\n".to_string())
        .await
        .expect("stage_edit");
    assert!(staging.validate().is_ok());

    let result = staging.commit_all(4).await.expect("commit_all");
    assert_eq!(result.applied, vec![path.clone()]);
    assert_eq!(result.conflicts.len(), 0);
    assert_eq!(result.errors.len(), 0);
    // Dry run must not have touched the file on disk.
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "original\n");
}

#[tokio::test]
async fn commit_all_writes_staged_content() {
    let dir = crate::test_temp_dir().expect("tempdir");
    let path = write(dir.path(), "live.txt", "before\n");

    let mut staging = EditStaging::new(false);
    staging
        .stage_edit(&path, "after\n".to_string())
        .await
        .expect("stage_edit");

    let result = staging.commit_all(2).await.expect("commit_all");
    assert_eq!(result.applied, vec![path.clone()]);
    assert_eq!(result.conflicts.len(), 0);
    assert_eq!(result.errors.len(), 0);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "after\n");
}

#[tokio::test]
async fn commit_all_detects_checksum_mismatch_conflict() {
    let dir = crate::test_temp_dir().expect("tempdir");
    let path = write(dir.path(), "race.txt", "v1\n");

    let mut staging = EditStaging::new(false);
    staging
        .stage_edit(&path, "v2\n".to_string())
        .await
        .expect("stage_edit");

    // Simulate an external write between staging and commit.
    std::fs::write(&path, "v1-external\n").expect("external write");

    let result = staging.commit_all(2).await.expect("commit_all");
    assert_eq!(result.conflicts.len(), 1, "conflict expected");
    assert_eq!(result.conflicts[0].0, path);
    assert!(result.conflicts[0].1.contains("checksum mismatch"));
    assert_eq!(result.applied.len(), 0);
}

#[tokio::test]
async fn apply_batch_edits_round_trips_multiple_files() {
    let dir = crate::test_temp_dir().expect("tempdir");
    let a = write(dir.path(), "x.txt", "old-x\n");
    let b = write(dir.path(), "y.txt", "old-y\n");

    let result = apply_batch_edits(
        dir.path(),
        vec![
            (a.clone(), "new-x\n".to_string()),
            (b.clone(), "new-y\n".to_string()),
        ],
        2,
        false,
    )
    .await
    .expect("apply_batch_edits");

    assert_eq!(result.applied.len(), 2);
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "new-x\n");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "new-y\n");
}

#[tokio::test]
async fn apply_batch_edits_dry_run_keeps_disk_unchanged() {
    let dir = crate::test_temp_dir().expect("tempdir");
    let a = write(dir.path(), "z.txt", "keep\n");

    let result = apply_batch_edits(
        dir.path(),
        vec![(a.clone(), "change\n".to_string())],
        1,
        true,
    )
    .await
    .expect("dry run");

    assert_eq!(result.applied.len(), 1);
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "keep\n");
}

/// Two files that share a stem (`foo.rs`, `foo.toml`) must not share a backup
/// path: when a later conflict forces a rollback, each file has to get its own
/// original content back.
#[tokio::test]
async fn commit_all_rollback_restores_files_sharing_a_stem() {
    let dir = crate::test_temp_dir().expect("tempdir");
    let rs = write(dir.path(), "foo.rs", "rs-original\n");
    let toml = write(dir.path(), "foo.toml", "toml-original\n");
    let race = write(dir.path(), "race.txt", "v1\n");

    let mut staging = EditStaging::new(false);
    for (p, body) in [(&rs, "rs-new\n"), (&toml, "toml-new\n"), (&race, "v2\n")] {
        staging
            .stage_edit(p, body.to_string())
            .await
            .expect("stage_edit");
    }
    // External write makes the third edit conflict, which triggers rollback.
    std::fs::write(&race, "v1-external\n").expect("external write");

    let result = staging.commit_all(1).await.expect("commit_all");
    assert_eq!(result.conflicts.len(), 1, "conflict expected");
    assert!(result.applied.is_empty(), "rollback clears applied");
    assert_eq!(std::fs::read_to_string(&rs).unwrap(), "rs-original\n");
    assert_eq!(std::fs::read_to_string(&toml).unwrap(), "toml-original\n");
}

/// Make `dir` read-only (`0o555`) or writable again (`0o755`).
#[cfg(unix)]
fn set_readonly(dir: &std::path::Path, readonly: bool) {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = if readonly { 0o555 } else { 0o755 };
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).expect("set permissions");
}

/// A backup that cannot be written is a per-file error like any other: the
/// batch reports it and rolls back the files already written, instead of
/// returning `Err` and leaving those files half-applied.
#[cfg(unix)]
#[tokio::test]
async fn commit_all_rolls_back_when_a_backup_write_fails() {
    let dir = crate::test_temp_dir().expect("tempdir");
    let a = write(dir.path(), "a.txt", "a-original\n");
    let b = write(dir.path(), "locked/b.txt", "b-original\n");
    // Backup names are unique, so a blocker file cannot be planted at b's
    // backup path; a read-only parent directory makes the backup create fail.
    let locked = dir.path().join("locked");
    set_readonly(&locked, true);

    let mut staging = EditStaging::new(false);
    staging
        .stage_edit(&a, "a-new\n".to_string())
        .await
        .expect("stage a");
    staging
        .stage_edit(&b, "b-new\n".to_string())
        .await
        .expect("stage b");

    let result = staging
        .commit_all(1)
        .await
        .expect("backup failure must be reported per file, not as Err");
    set_readonly(&locked, false);
    assert_eq!(result.errors.len(), 1, "one error for b");
    assert_eq!(result.errors[0].0, b);
    assert!(result.applied.is_empty(), "rollback clears applied");
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "a-original\n");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "b-original\n");
}

/// A fully successful commit must not leave `.codemason_backup` files in the
/// user's tree.
#[tokio::test]
async fn commit_all_success_removes_backups() {
    let dir = crate::test_temp_dir().expect("tempdir");
    let a = write(dir.path(), "a.txt", "a-original\n");

    let result = apply_batch_edits(
        dir.path(),
        vec![(a.clone(), "a-new\n".to_string())],
        1,
        false,
    )
    .await
    .expect("apply_batch_edits");
    assert_eq!(result.applied, vec![a.clone()]);
    assert!(
        !dir.path().join("a.txt.codemason_backup").exists(),
        "backup left behind after a successful commit"
    );
}

/// Rollback must only use a backup written by this commit. A stale backup
/// from an earlier run must not be renamed over a file that had no backup
/// this time (it did not exist at commit time, so rollback removes it).
#[tokio::test]
async fn commit_all_rollback_ignores_stale_backup() {
    let dir = crate::test_temp_dir().expect("tempdir");
    let gone = write(dir.path(), "gone.txt", "staged\n");
    let race = write(dir.path(), "race.txt", "v1\n");

    let mut staging = EditStaging::new(false);
    staging
        .stage_edit(&gone, "gone-new\n".to_string())
        .await
        .expect("stage gone");
    staging
        .stage_edit(&race, "v2\n".to_string())
        .await
        .expect("stage race");
    // gone.txt disappears before commit, and a stale backup from an earlier
    // run sits next to it; race.txt conflicts, forcing a rollback.
    std::fs::remove_file(&gone).expect("remove gone");
    std::fs::write(dir.path().join("gone.txt.codemason_backup"), "stale\n").expect("stale");
    std::fs::write(&race, "v1-external\n").expect("external write");

    let result = staging.commit_all(1).await.expect("commit_all");
    assert_eq!(
        result.conflicts.len(),
        2,
        "a deleted staged file and a changed one are both conflicts: {:?}",
        result.conflicts
    );
    assert!(
        result
            .conflicts
            .iter()
            .any(|(p, m)| *p == gone && m.contains("file removed since staging")),
        "the deletion is reported as a conflict: {:?}",
        result.conflicts
    );
    assert!(
        !gone.exists(),
        "rollback restored a stale backup: {:?}",
        std::fs::read_to_string(&gone).ok()
    );
}

/// Every `*.codemason_backup*` file directly under `dir`.
fn backup_files(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .expect("read_dir")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".codemason_backup"))
        .collect()
}

/// Editing `a.txt` must not overwrite or delete a user's own
/// `a.txt.codemason_backup`, and staging both paths in one batch must apply
/// both edits: the backup for `a.txt` used to be written over the second
/// target (making its checksum check fail) and rollback then renamed it away.
#[tokio::test]
async fn commit_all_backup_does_not_clobber_a_staged_backup_named_file() {
    let dir = crate::test_temp_dir().expect("tempdir");
    let a = write(dir.path(), "a.txt", "a-original\n");
    let user_backup = write(dir.path(), "a.txt.codemason_backup", "user-data\n");

    let result = apply_batch_edits(
        dir.path(),
        vec![
            (a.clone(), "a-new\n".to_string()),
            (user_backup.clone(), "user-new\n".to_string()),
        ],
        1,
        false,
    )
    .await
    .expect("apply_batch_edits");
    assert!(
        result.conflicts.is_empty(),
        "conflicts: {:?}",
        result.conflicts
    );
    assert_eq!(result.applied.len(), 2, "both edits applied");
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "a-new\n");
    assert_eq!(std::fs::read_to_string(&user_backup).unwrap(), "user-new\n");
}

/// A successful commit removes only the backups it created: a pre-existing,
/// unstaged `a.txt.codemason_backup` belongs to the user and must survive.
#[tokio::test]
async fn commit_all_success_keeps_an_unrelated_backup_named_file() {
    let dir = crate::test_temp_dir().expect("tempdir");
    let a = write(dir.path(), "a.txt", "a-original\n");
    let user_backup = write(dir.path(), "a.txt.codemason_backup", "user-data\n");

    let result = apply_batch_edits(
        dir.path(),
        vec![(a.clone(), "a-new\n".to_string())],
        1,
        false,
    )
    .await
    .expect("apply_batch_edits");
    assert_eq!(result.applied, vec![a.clone()]);
    assert_eq!(
        std::fs::read_to_string(&user_backup).ok().as_deref(),
        Some("user-data\n"),
        "user's file was overwritten or deleted"
    );
    assert_eq!(
        backup_files(dir.path()),
        vec!["a.txt.codemason_backup".to_string()],
        "only the user's file remains; no commit backup leaked"
    );
}

/// A concurrency limit of 0 is clamped to 1 instead of waiting forever on a
/// zero-permit semaphore.
#[tokio::test]
async fn apply_batch_edits_zero_concurrency_does_not_hang() {
    let dir = crate::test_temp_dir().expect("tempdir");
    let a = write(dir.path(), "a.txt", "old\n");

    let result = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        apply_batch_edits(dir.path(), vec![(a.clone(), "new\n".to_string())], 0, false),
    )
    .await
    .expect("apply_batch_edits hung with concurrency 0")
    .expect("apply_batch_edits");
    assert_eq!(result.applied, vec![a.clone()]);
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "new\n");
}

/// A dry run previews the same checksum check as the real commit: a file that
/// changed after staging is reported as a conflict, not as applied.
#[tokio::test]
async fn dry_run_reports_a_checksum_conflict() {
    let dir = crate::test_temp_dir().expect("tempdir");
    let path = write(dir.path(), "race.txt", "v1\n");

    let mut staging = EditStaging::new(true);
    staging
        .stage_edit(&path, "v2\n".to_string())
        .await
        .expect("stage_edit");
    std::fs::write(&path, "v1-external\n").expect("external write");

    let result = staging.commit_all(2).await.expect("commit_all");
    assert!(
        result.applied.is_empty(),
        "a conflicting edit is not reported as applicable: {:?}",
        result.applied
    );
    assert_eq!(result.conflicts.len(), 1, "{:?}", result.conflicts);
    assert!(result.conflicts[0].1.contains("checksum mismatch"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "v1-external\n");
}

/// A file deleted after staging is a conflict, not a brand-new file to write
/// back from the proposed content.
#[tokio::test]
async fn commit_all_conflicts_when_a_staged_file_was_deleted() {
    let dir = crate::test_temp_dir().expect("tempdir");
    let path = write(dir.path(), "gone.txt", "original\n");

    let mut staging = EditStaging::new(false);
    staging
        .stage_edit(&path, "new\n".to_string())
        .await
        .expect("stage_edit");
    std::fs::remove_file(&path).expect("delete staged file");

    let result = staging.commit_all(2).await.expect("commit_all");
    assert!(result.applied.is_empty(), "{:?}", result.applied);
    assert_eq!(result.conflicts.len(), 1, "{:?}", result.conflicts);
    assert!(
        result.conflicts[0].1.contains("file removed since staging"),
        "{:?}",
        result.conflicts
    );
    assert!(
        !path.exists(),
        "a deleted staged file must not be silently recreated"
    );
}

/// Staging the same path twice in one batch is refused: two tasks for one path
/// race, one edit silently wins and both are reported applied.
#[tokio::test]
async fn stage_edit_rejects_a_path_staged_twice() {
    let dir = crate::test_temp_dir().expect("tempdir");
    let path = write(dir.path(), "twice.txt", "original\n");

    let mut staging = EditStaging::new(false);
    staging
        .stage_edit(&path, "one\n".to_string())
        .await
        .expect("first stage");
    let second = staging.stage_edit(&path, "two\n".to_string()).await;
    assert!(
        second.is_err(),
        "a second edit for the same path must be refused"
    );
    assert!(
        second.unwrap_err().to_string().contains("already staged"),
        "the error names the duplicate"
    );

    // The first edit is the one staged and the only one applied.
    let result = staging.commit_all(2).await.expect("commit_all");
    assert_eq!(result.applied, vec![path.clone()]);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\n");
}

/// A commit keeps the target's permissions: a private 0600 file must not land
/// world-readable through the temp-file rename.
#[cfg(unix)]
#[tokio::test]
async fn commit_all_preserves_the_file_mode() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = crate::test_temp_dir().expect("tempdir");
    let path = write(dir.path(), "secret.json", "{\"k\":1}\n");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("chmod");

    let result = apply_batch_edits(
        dir.path(),
        vec![(path.clone(), "{\"k\":2}\n".to_string())],
        1,
        false,
    )
    .await
    .expect("apply_batch_edits");
    assert_eq!(result.applied, vec![path.clone()]);
    let mode = std::fs::metadata(&path).expect("meta").permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "the committed file kept its 0600 mode");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"k\":2}\n");
}

/// A read-only target is refused rather than replaced by the rename, which
/// only checks the directory.
#[cfg(unix)]
#[tokio::test]
async fn commit_all_refuses_a_read_only_target() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = crate::test_temp_dir().expect("tempdir");
    let path = write(dir.path(), "readonly.txt", "original\n");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).expect("chmod");

    let result = apply_batch_edits(
        dir.path(),
        vec![(path.clone(), "new\n".to_string())],
        1,
        false,
    )
    .await
    .expect("apply_batch_edits");

    // Make the file removable again before any assertion can fail.
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644));
    assert!(result.applied.is_empty(), "{:?}", result.applied);
    assert_eq!(result.errors.len(), 1, "{:?}", result.errors.len());
    assert!(
        result.errors[0].1.to_string().contains("read-only"),
        "{}",
        result.errors[0].1
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "original\n");
}

/// Rollback restores the original content's permissions as well as its bytes:
/// a rollback of a 0600 file must not leave it 0644.
#[cfg(unix)]
#[tokio::test]
async fn commit_all_rollback_preserves_the_file_mode() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = crate::test_temp_dir().expect("tempdir");
    let secret = write(dir.path(), "secret.txt", "secret-original\n");
    let race = write(dir.path(), "race.txt", "v1\n");
    std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).expect("chmod");

    let mut staging = EditStaging::new(false);
    staging
        .stage_edit(&secret, "secret-new\n".to_string())
        .await
        .expect("stage secret");
    staging
        .stage_edit(&race, "v2\n".to_string())
        .await
        .expect("stage race");
    std::fs::write(&race, "v1-external\n").expect("external write");

    let result = staging.commit_all(1).await.expect("commit_all");
    assert_eq!(result.conflicts.len(), 1, "{:?}", result.conflicts);
    assert!(result.applied.is_empty(), "{:?}", result.applied);
    assert_eq!(
        std::fs::read_to_string(&secret).unwrap(),
        "secret-original\n"
    );
    let mode = std::fs::metadata(&secret)
        .expect("meta")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(
        mode, 0o600,
        "rollback restored the content but not the mode"
    );
}

/// A staged symlink is edited through to its target: the link stays a link and
/// the target file gets the new content.
#[cfg(unix)]
#[tokio::test]
async fn commit_all_writes_through_a_symlinked_path() {
    use std::os::unix::fs::symlink;

    let dir = crate::test_temp_dir().expect("tempdir");
    let target = write(dir.path(), "generated/real.txt", "original\n");
    let link = dir.path().join("link.txt");
    symlink(&target, &link).expect("symlink");

    let result = apply_batch_edits(
        dir.path(),
        vec![(link.clone(), "new\n".to_string())],
        1,
        false,
    )
    .await
    .expect("apply_batch_edits");
    assert_eq!(result.applied, vec![link.clone()]);
    assert!(
        std::fs::symlink_metadata(&link)
            .expect("meta")
            .file_type()
            .is_symlink(),
        "the symlink was replaced by a regular file"
    );
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "new\n",
        "the symlink's target holds the edit"
    );
}

/// Another writer holding the target locked turns the commit into a conflict:
/// the checksum check and swap hold the exclusive lock throughout.
#[tokio::test]
async fn commit_all_conflicts_when_the_target_is_locked_by_a_writer() {
    use fs2::FileExt as _;

    let dir = crate::test_temp_dir().expect("tempdir");
    let path = write(dir.path(), "locked.txt", "original\n");

    let mut staging = EditStaging::new(false);
    staging
        .stage_edit(&path, "new\n".to_string())
        .await
        .expect("stage_edit");

    let holder = std::fs::File::open(&path).expect("open");
    holder.try_lock_exclusive().expect("lock the target");

    let result = staging.commit_all(1).await.expect("commit_all");
    holder.unlock().expect("unlock");
    assert!(result.applied.is_empty(), "{:?}", result.applied);
    assert_eq!(result.conflicts.len(), 1, "{:?}", result.conflicts);
    assert!(
        result.conflicts[0].1.contains("locked by another writer"),
        "{:?}",
        result.conflicts
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "original\n");
}

/// A batch edit whose path climbs out of the workspace root with `..` is
/// refused before anything is staged or written.
#[tokio::test]
async fn apply_batch_edits_refuses_a_dotdot_escape() {
    let dir = crate::test_temp_dir().expect("tempdir");
    let inside = write(dir.path(), "inside.txt", "original\n");
    let outside = dir.path().parent().expect("parent").join("outside.txt");
    std::fs::write(&outside, "outside-original\n").expect("write outside");

    let err = match apply_batch_edits(
        inside.parent().expect("root"),
        vec![(PathBuf::from("../outside.txt"), "escaped\n".to_string())],
        1,
        false,
    )
    .await
    {
        Ok(_) => panic!("an escaping path must be refused"),
        Err(e) => e,
    };
    assert!(
        err.to_string().contains("outside the workspace root"),
        "{err}"
    );
    assert_eq!(
        std::fs::read_to_string(&outside).unwrap(),
        "outside-original\n"
    );
}

/// A symlinked parent directory that points outside the workspace root cannot
/// be used to write outside it.
#[cfg(unix)]
#[tokio::test]
async fn apply_batch_edits_refuses_a_symlinked_parent_escape() {
    use std::os::unix::fs::symlink;

    let dir = crate::test_temp_dir().expect("tempdir");
    let root = dir.path().join("root");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(&root).expect("root");
    std::fs::create_dir_all(&outside).expect("outside");
    let target = outside.join("secret.txt");
    std::fs::write(&target, "secret-original\n").expect("write secret");
    symlink(&outside, root.join("link")).expect("symlink");

    let err = match apply_batch_edits(
        &root,
        vec![(PathBuf::from("link/secret.txt"), "escaped\n".to_string())],
        1,
        false,
    )
    .await
    {
        Ok(_) => panic!("a symlinked parent outside the root must be refused"),
        Err(e) => e,
    };
    assert!(
        err.to_string().contains("outside the workspace root"),
        "{err}"
    );
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "secret-original\n"
    );
}

/// A leaf symlink whose target lies outside the workspace root is refused too.
#[cfg(unix)]
#[tokio::test]
async fn apply_batch_edits_refuses_a_leaf_symlink_outside_the_root() {
    use std::os::unix::fs::symlink;

    let dir = crate::test_temp_dir().expect("tempdir");
    let root = dir.path().join("root");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(&root).expect("root");
    std::fs::create_dir_all(&outside).expect("outside");
    let target = outside.join("secret.txt");
    std::fs::write(&target, "secret-original\n").expect("write secret");
    let link = root.join("link.txt");
    symlink(&target, &link).expect("symlink");

    let err = match apply_batch_edits(
        &root,
        vec![(link.clone(), "escaped\n".to_string())],
        1,
        false,
    )
    .await
    {
        Ok(_) => panic!("a leaf symlink outside the root must be refused"),
        Err(e) => e,
    };
    assert!(
        err.to_string().contains("outside the workspace root"),
        "{err}"
    );
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "secret-original\n"
    );
}
