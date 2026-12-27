//! Tests for `graph::edges::refresh_edges`, the incremental graph update, and
//! `graph::edges::build_edges`, the full build: what they write, when they let
//! go of the store, and what happens when the index changes while they run.

// These tests use the system temp dir on purpose: indexing honours the
// workspace .gitignore, which ignores target/, so a project under
// target/temp would index nothing.

use codemason_codeindex::CodeIndex;
use codemason_codeindex::graph::edges::{
    EdgeChanges, build_edges, derive_and_store, refresh_edges,
};
use codemason_codeindex::store::IndexStore;
use codemason_codeindex::types::{CodeIndexConfig, GraphEdge, ScanConfig};
use std::cell::Cell;
use std::collections::HashSet;
use std::fs;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use tempfile::TempDir;

const TARGET: &str = "src/x/target.rs";

/// The store of a project where one file calls a function of another, and what
/// an update of the called file changes.
fn indexed_project() -> (TempDir, IndexStore, EdgeChanges) {
    let dir = TempDir::new().unwrap();
    fs::create_dir_all(dir.path().join("src/x")).unwrap();
    fs::write(
        dir.path().join(TARGET),
        "pub fn target_fn() {\n    helper_fn();\n}\nfn helper_fn() {}\n",
    )
    .unwrap();
    // The module and the function in it cover the same line.
    fs::write(
        dir.path().join("src/user.rs"),
        "mod outer { fn inner() { target_fn(); } }\nfn caller_fn() {\n    target_fn();\n}\n",
    )
    .unwrap();
    let index_dir = dir.path().join(".codemason/codeindex");
    let config = CodeIndexConfig {
        enabled: true,
        project_root: dir.path().to_path_buf(),
        index_dir: index_dir.clone(),
        scan_config: ScanConfig::default(),
    };
    CodeIndex::open(&config).unwrap().full_reindex().unwrap();

    let store = IndexStore::open(&index_dir.join("index.db")).unwrap();
    let file_id = store.get_file_id(TARGET).unwrap().unwrap();
    let symbols = store.get_file_symbols(file_id).unwrap();
    let changes = EdgeChanges {
        file_ids: [file_id].into(),
        names: symbols.into_iter().map(|sym| sym.name).collect(),
    };
    (dir, store, changes)
}

/// Store the symbols of the target file again, which gives them new IDs and
/// drops their edges, as an index update does.
fn replace_symbols(store: &IndexStore) {
    let file_id = store.get_file_id(TARGET).unwrap().unwrap();
    let symbols = store.get_file_symbols(file_id).unwrap();
    store.upsert_symbols(file_id, &symbols).unwrap();
}

/// Assert that the stored edges are the ones a full build gives.
fn assert_matches_full_build(store: &IndexStore) {
    let edges = || -> HashSet<GraphEdge> {
        let edges = store.query_all_edges_typed().unwrap();
        edges.into_iter().collect()
    };
    let refreshed = edges();
    derive_and_store(store, None).unwrap();
    assert_eq!(refreshed, edges());
    assert!(refreshed.len() >= 3, "{refreshed:?}");
}

#[test]
fn test_refresh_restores_the_edges_of_replaced_symbols() {
    let (_dir, store, changes) = indexed_project();
    replace_symbols(&store);
    refresh_edges(|| &store, &changes).unwrap();
    assert_matches_full_build(&store);
}

#[test]
fn test_refresh_writes_nothing_when_the_edges_are_right() {
    let (_dir, store, changes) = indexed_project();
    let before = store.change_count();
    refresh_edges(|| &store, &changes).unwrap();
    assert_eq!(store.change_count(), before);
}

#[test]
fn test_refresh_lets_go_of_the_store_while_it_works_out_links() {
    let (_dir, store, changes) = indexed_project();
    replace_symbols(&store);
    let store = Mutex::new(store);
    let holds = Cell::new(0);
    let lock = || {
        holds.set(holds.get() + 1);
        store
            .try_lock()
            .expect("the update still holds the store from an earlier step")
    };
    refresh_edges(lock, &changes).unwrap();
    assert_eq!(holds.get(), 3, "load, look up the linked files, store");
    assert_matches_full_build(&store.lock().unwrap());
}

#[test]
fn test_refresh_starts_over_when_the_index_changes_under_it() {
    // The second hold looks up the linked files, the third stores the edges.
    for changed_at in [2, 3] {
        let (_dir, store, changes) = indexed_project();
        let holds = Cell::new(0);
        let lock = || {
            holds.set(holds.get() + 1);
            if holds.get() == changed_at {
                replace_symbols(&store);
            }
            &store
        };
        refresh_edges(lock, &changes).unwrap();
        assert_eq!(holds.get(), 6, "one attempt wasted, one stored");
        assert_matches_full_build(&store);
    }
}

#[test]
fn test_refresh_finishes_when_the_index_keeps_changing() {
    let (_dir, store, changes) = indexed_project();
    let lock = || {
        replace_symbols(&store);
        &store
    };
    refresh_edges(lock, &changes).unwrap();
    assert_matches_full_build(&store);
}

#[test]
fn test_full_build_starts_over_when_the_index_changes_under_it() {
    let (_dir, store, _) = indexed_project();
    let holds = Cell::new(0);
    let lock = || {
        holds.set(holds.get() + 1);
        // The second hold stores the edges.
        if holds.get() == 2 {
            replace_symbols(&store);
        }
        &store
    };
    let (total, done) = (AtomicU32::new(0), AtomicU32::new(0));
    let result = build_edges(lock, None, &total, &done).unwrap();
    assert_eq!(holds.get(), 4, "one attempt wasted, one stored");
    assert_eq!(result.edges_total as u64, store.edge_count().unwrap());
    assert_eq!(
        done.load(Ordering::Relaxed),
        total.load(Ordering::Relaxed),
        "the wasted attempt must not count as progress"
    );
    assert_matches_full_build(&store);
}

#[test]
fn test_full_build_finishes_when_the_index_keeps_changing() {
    let (_dir, store, _) = indexed_project();
    let lock = || {
        replace_symbols(&store);
        &store
    };
    let (total, done) = (AtomicU32::new(0), AtomicU32::new(0));
    build_edges(lock, None, &total, &done).unwrap();
    assert_matches_full_build(&store);
}
