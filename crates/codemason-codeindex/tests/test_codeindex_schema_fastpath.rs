//! Opening a current index skips the schema statements (SQLITE T-09).

use codemason_codeindex::store::IndexStore;
use rusqlite::Connection;

fn has_index(db: &Connection) -> bool {
    let sql = "SELECT COUNT(*) FROM sqlite_master WHERE name = 'idx_edges_kind'";
    db.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap() == 1
}

/// The statements would bring a dropped index back, so it shows whether they ran.
#[test]
fn test_codeindex_schema_runs_only_for_another_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.db");
    let version = IndexStore::open(&path).unwrap().schema_version().unwrap();
    let db = Connection::open(&path).unwrap();
    assert!(has_index(&db));

    db.execute_batch("DROP INDEX idx_edges_kind").unwrap();
    IndexStore::open(&path).unwrap();
    assert!(!has_index(&db), "a current index is left alone");

    for old in [version - 1, 1] {
        db.execute_batch("DROP INDEX IF EXISTS idx_edges_kind")
            .unwrap();
        db.execute("UPDATE schema_version SET version = ?1", [old])
            .unwrap();
        let store = IndexStore::open(&path).unwrap();
        assert!(has_index(&db), "version {old} is brought up to date");
        assert_eq!(store.schema_version().unwrap(), version);
    }
}

/// A start that ended between the tables and the version is finished.
#[test]
fn test_codeindex_schema_without_a_version_is_finished() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.db");
    let version = IndexStore::open(&path).unwrap().schema_version().unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute_batch("DROP INDEX idx_edges_kind; DELETE FROM schema_version")
        .unwrap();
    let store = IndexStore::open(&path).unwrap();
    assert!(has_index(&db));
    assert_eq!(store.schema_version().unwrap(), version);
}
