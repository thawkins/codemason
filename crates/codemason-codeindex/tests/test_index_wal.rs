//! The write-ahead log of the index database: it does not stay as large as the
//! largest build made it, and it is emptied on request.

use std::path::{Path, PathBuf};

use codemason_codeindex::CodeIndex;
use codemason_codeindex::store::IndexStore;
use codemason_codeindex::types::{CodeIndexConfig, ScanConfig};
use tempfile::TempDir;

/// An index of a project with one function. The system temp dir is used on
/// purpose: a project under target/temp is git-ignored and would index nothing.
fn indexed_project() -> (TempDir, CodeIndex, PathBuf) {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("lib.rs"), "pub fn target_fn() {}\n").unwrap();
    let index_dir = dir.path().join(".codemason/codeindex");
    let index = CodeIndex::open(&CodeIndexConfig {
        enabled: true,
        project_root: dir.path().to_path_buf(),
        index_dir: index_dir.clone(),
        scan_config: ScanConfig::default(),
    })
    .unwrap();
    index.full_reindex().unwrap();
    (dir, index, index_dir.join("index.db"))
}

/// The size of the log file of the database `db`, in bytes.
fn log_size(db: &Path) -> u64 {
    std::fs::metadata(db.with_extension("db-wal"))
        .unwrap()
        .len()
}

#[test]
fn test_index_log_shrinks_after_a_large_write() {
    const LIMIT: u64 = 32 * 1024 * 1024;
    let (_dir, index, db) = indexed_project();
    drop(index);
    let store = IndexStore::open(&db).unwrap();
    let file_id = store.get_file_id("lib.rs").unwrap().unwrap();
    let small = store.get_file_symbols(file_id).unwrap();
    let mut large = small[0].clone();
    large.doc_comment = Some("x".repeat(1024 * 1024));

    store.upsert_symbols(file_id, &vec![large; 40]).unwrap();
    assert!(log_size(&db) > LIMIT, "the write is larger than the limit");
    store.upsert_symbols(file_id, &small).unwrap();

    assert!(log_size(&db) <= LIMIT, "{}", log_size(&db));
}

#[test]
fn test_index_log_is_emptied_on_request() {
    let (_dir, index, db) = indexed_project();
    assert!(log_size(&db) > 0);
    assert!(index.try_checkpoint_wal().unwrap());
    assert_eq!(log_size(&db), 0);
}

#[test]
fn test_index_log_request_does_not_wait_for_a_busy_store() {
    let (_dir, index, db) = indexed_project();
    let held = index.try_lock_store_for_test().unwrap();
    assert!(!index.try_checkpoint_wal().unwrap());
    drop(held);
    assert!(log_size(&db) > 0);
}
