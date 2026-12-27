//! The unused space of the index database: a full reindex gives it back to the
//! disk when it is most of a large file.

use std::path::Path;

use codemason_codeindex::CodeIndex;
use codemason_codeindex::store::IndexStore;
use codemason_codeindex::types::{CodeIndexConfig, ScanConfig, Symbol};
use tempfile::TempDir;

const MIB: usize = 1024 * 1024;

/// Opens the index of the project in `dir`.
fn open_index(dir: &TempDir) -> CodeIndex {
    CodeIndex::open(&CodeIndexConfig {
        enabled: true,
        project_root: dir.path().to_path_buf(),
        index_dir: dir.path().join(".codemason/codeindex"),
        scan_config: ScanConfig::default(),
    })
    .unwrap()
}

/// A project with one function whose index once held `written` MiB of symbols
/// and holds `kept` MiB now. The system temp dir is used on purpose: a project
/// under target/temp is git-ignored and would index nothing.
fn project_that_held(written: usize, kept: usize) -> (TempDir, std::path::PathBuf) {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("lib.rs"), "pub fn target_fn() {}\n").unwrap();
    let index = open_index(&dir);
    index.full_reindex().unwrap();
    drop(index);
    let db = dir.path().join(".codemason/codeindex/index.db");
    let store = IndexStore::open(&db).unwrap();
    let (file_id, small) = symbols_of_lib(&store);
    let mut large = small[0].clone();
    large.doc_comment = Some("x".repeat(MIB));
    store
        .upsert_symbols(file_id, &vec![large.clone(); written])
        .unwrap();
    let now = if kept == 0 { small } else { vec![large; kept] };
    store.upsert_symbols(file_id, &now).unwrap();
    store.checkpoint_wal().unwrap();
    drop(store);
    assert!(size_mib(&db) >= written, "the file keeps its size");
    (dir, db)
}

fn symbols_of_lib(store: &IndexStore) -> (i64, Vec<Symbol>) {
    let file_id = store.get_file_id("lib.rs").unwrap().unwrap();
    (file_id, store.get_file_symbols(file_id).unwrap())
}

fn size_mib(db: &Path) -> usize {
    usize::try_from(std::fs::metadata(db).unwrap().len()).unwrap() / MIB
}

#[test]
fn test_full_reindex_gives_back_unused_space() {
    let (dir, db) = project_that_held(80, 0);
    let before = symbols_of_lib(&IndexStore::open(&db).unwrap()).1;

    let index = open_index(&dir);
    index.full_reindex().unwrap();

    assert_eq!(size_mib(&db), 0);
    let log = std::fs::metadata(db.with_extension("db-wal")).unwrap();
    assert!(log.len() < MIB as u64, "{}", log.len());
    drop(index);
    let after = symbols_of_lib(&IndexStore::open(&db).unwrap()).1;
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].id, before[0].id, "edges refer to symbols by id");
    assert_eq!(after[0].name, "target_fn");
}

#[test]
fn test_little_unused_space_is_kept() {
    let (_dir, db) = project_that_held(40, 0);
    assert!(!IndexStore::open(&db).unwrap().reclaim_free_space().unwrap());
    assert!(size_mib(&db) >= 40);
}

#[test]
fn test_a_file_that_is_mostly_used_is_kept() {
    let (_dir, db) = project_that_held(150, 80);
    assert!(!IndexStore::open(&db).unwrap().reclaim_free_space().unwrap());
    assert!(size_mib(&db) >= 150);
}

/// Another codemason that reads the index does not stop the reindex. The file
/// shrinks at the first checkpoint after it is done.
#[test]
fn test_space_is_given_back_after_a_reader_is_done() {
    let (_dir, db) = project_that_held(80, 0);
    let reader = IndexStore::open(&db).unwrap();
    reader.begin_transaction().unwrap();
    symbols_of_lib(&reader);
    let store = IndexStore::open(&db).unwrap();

    assert!(store.reclaim_free_space().unwrap());

    assert!(size_mib(&db) >= 80, "the reader still uses the old pages");
    reader.commit_transaction().unwrap();
    store.checkpoint_wal().unwrap();
    assert_eq!(size_mib(&db), 0);
}
