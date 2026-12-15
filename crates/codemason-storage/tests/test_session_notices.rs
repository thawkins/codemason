//! Tests for stored session notices: display-only messages kept for a
//! session that was not open when they were raised (trigger fires).
//!
//! Fixtures live under the git-ignored `target/temp/` tree.

use std::path::{Path, PathBuf};

use codemason_storage::Storage;

/// A database file unique to `name`, under the git-ignored `target/temp/` tree.
fn db_path(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/session_notices")
        .join(std::process::id().to_string())
        .join(name);
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(&dir).expect("create fixture dir");
    dir.join("codemason.db")
}

#[test]
fn test_session_notices_taken_once_in_order() {
    let storage = Storage::open(&db_path("order")).expect("open");
    storage.add_session_notice("s1", "first").expect("add");
    storage.add_session_notice("s1", "second").expect("add");
    storage.add_session_notice("s2", "other").expect("add");

    assert_eq!(
        storage.take_session_notices("s1").expect("take"),
        vec!["first".to_string(), "second".to_string()]
    );
    assert_eq!(
        storage.take_session_notices("s1").expect("take"),
        Vec::<String>::new()
    );
    assert_eq!(
        storage.take_session_notices("s2").expect("take"),
        vec!["other".to_string()]
    );
}

#[test]
fn test_session_notices_keep_only_the_newest() {
    let storage = Storage::open(&db_path("cap")).expect("open");
    let cap = codemason_storage::SESSION_NOTICES_MAX;
    for n in 0..cap + 5 {
        storage
            .add_session_notice("s1", &format!("notice {n}"))
            .expect("add");
    }
    let kept = storage.take_session_notices("s1").expect("take");
    assert_eq!(kept.len(), cap);
    assert_eq!(kept.first().map(String::as_str), Some("notice 5"));
    assert_eq!(
        kept.last().map(String::as_str),
        Some(format!("notice {}", cap + 4).as_str())
    );
}

#[test]
fn test_session_notices_removed_with_their_session() {
    let storage = Storage::open(&db_path("delete")).expect("open");
    storage.create_session("s1", "/").expect("create session");
    storage.add_session_notice("s1", "kept").expect("add");
    storage.delete_session("s1").expect("delete");
    assert_eq!(
        storage.take_session_notices("s1").expect("take"),
        Vec::<String>::new()
    );
}

#[test]
fn test_session_notices_created_on_a_version_22_database() {
    let path = db_path("upgrade");
    {
        let storage = Storage::open(&path).expect("open");
        let guard = storage.conn_lock_for_test().expect("lock");
        guard
            .execute_batch(
                "DROP TABLE session_notices;
                 UPDATE settings SET value = '22' WHERE key = 'schema_version';",
            )
            .expect("rewind to a pre-session_notices schema");
    }
    let storage = Storage::open(&path).expect("reopen");
    storage
        .add_session_notice("s1", "after upgrade")
        .expect("the table exists after the upgrade");
}
