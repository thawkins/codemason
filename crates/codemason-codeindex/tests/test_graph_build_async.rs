//! Tests for the threaded graph-build path and the graph-busy indicator
//! state (spec graphCI, v1.0.80 status-bar indicator work).
//!
//! Covers:
//! - `CodeIndex::build_graph` clears the `graph_busy` flag on completion.
//! - `CodeIndex::spawn_graph_build` runs the build on a dedicated thread and
//!   is observable via the lock-free `graph_busy` atomic while the store lock
//!   is held by the caller.
//! - The double-spawn guard refuses a second `spawn_graph_build` while one is
//!   running.
//! - An index update for one file leaves the graph a full build would give.
//! - `graph_build_progress` returns to `(0, 0)` when idle.

// These tests use the system temp dir on purpose: indexing honours the
// workspace .gitignore, which ignores target/, so a project under
// target/temp would index nothing.

use codemason_codeindex::CodeIndex;
use codemason_codeindex::store::IndexStore;
use codemason_codeindex::types::CodeIndexConfig;
use std::fs;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tempfile::TempDir;

fn make_config(dir: &TempDir) -> CodeIndexConfig {
    CodeIndexConfig {
        enabled: true,
        project_root: dir.path().to_path_buf(),
        index_dir: dir.path().join(".codemason/codeindex"),
        scan_config: codemason_codeindex::types::ScanConfig::default(),
    }
}

/// Write a small Rust file with two functions where one calls the other, so
/// the graph build has real work to do.
fn write_rust_file(dir: &TempDir) {
    let src_dir = dir.path().join("src");
    fs::create_dir_all(&src_dir).unwrap();
    fs::write(
        src_dir.join("main.rs"),
        r#"fn caller() {
    callee();
}

fn callee() {
    println!("hello");
}
"#,
    )
    .unwrap();
}

/// Write `files` Rust files of `functions_per_file` chained functions each, so
/// the graph derivation has thousands of references to resolve.
///
/// A chained call is the cheapest way to produce references: it costs one
/// function's worth of parsing but adds a full entry to `derive_ref_edges`,
/// which is the CPU-heavy part of the derivation. Tests that must *observe*
/// the build while it runs need that part to last far longer than a thread
/// scheduling gap, which a two-function file does not - deriving a handful of
/// refs takes microseconds, and a sampler then misses the entire build.
fn write_ref_heavy_files(dir: &TempDir, files: usize, functions_per_file: usize) {
    let src_dir = dir.path().join("src");
    fs::create_dir_all(&src_dir).unwrap();
    for f in 0..files {
        let mut body = String::with_capacity(functions_per_file * 32);
        for i in 0..functions_per_file {
            if i + 1 < functions_per_file {
                body.push_str(&format!("fn f{i}() {{\n    f{}();\n}}\n\n", i + 1));
            } else {
                body.push_str(&format!("fn f{i}() {{}}\n"));
            }
        }
        fs::write(src_dir.join(format!("r{f}.rs")), body).unwrap();
    }
}

#[test]
fn test_graph_busy_clears_after_build() {
    let dir = TempDir::new().unwrap();
    write_rust_file(&dir);
    let idx = CodeIndex::open(&make_config(&dir)).unwrap();
    idx.full_reindex().unwrap();

    assert!(!idx.graph_busy(), "graph must be idle before the build");
    idx.build_graph().unwrap();
    assert!(
        !idx.graph_busy(),
        "graph_busy must clear after build_graph returns"
    );
    assert_eq!(
        idx.graph_build_progress(),
        (0, 0),
        "progress counters must be reset when idle"
    );
}

#[test]
fn test_graph_busy_clears_after_failed_build() {
    let dir = TempDir::new().unwrap();
    // No files indexed - the build itself succeeds with zero edges, but the
    // flag must still clear. Use a store poisoned by holding the guard... not
    // possible via public API; instead assert on the empty-index path.
    let idx = CodeIndex::open(&make_config(&dir)).unwrap();

    idx.build_graph().unwrap();
    assert!(!idx.graph_busy());
    assert_eq!(idx.graph_build_progress(), (0, 0));
}

#[test]
fn test_spawn_graph_build_runs_on_separate_thread() {
    let dir = TempDir::new().unwrap();
    write_rust_file(&dir);
    let idx = Arc::new(CodeIndex::open(&make_config(&dir)).unwrap());
    idx.full_reindex().unwrap();

    let handle = CodeIndex::spawn_graph_build(Arc::clone(&idx))
        .expect("spawn_graph_build should succeed when idle");
    handle.join().expect("graph build thread must not panic");

    assert!(
        !idx.graph_busy(),
        "graph_busy must be clear after the spawned build finishes"
    );
    let edges = idx.graph_edge_count().unwrap();
    assert!(edges > 0, "spawned build must have derived real edges");
}

#[test]
fn test_graph_busy_observable_while_store_lock_held() {
    // build_graph sets graph_busy BEFORE acquiring the store mutex, so a UI
    // thread that holds the store lock can still observe the busy flag while
    // the build waits. This is the property the TUI status-bar indicator
    // relies on.
    let dir = TempDir::new().unwrap();
    write_rust_file(&dir);
    let idx = Arc::new(CodeIndex::open(&make_config(&dir)).unwrap());
    idx.full_reindex().unwrap();

    // Hold the store lock from the test thread.
    let store_guard = idx.try_lock_store_for_test().expect("store must lock");

    let idx_for_thread = Arc::clone(&idx);
    let handle = std::thread::spawn(move || idx_for_thread.build_graph());

    // Poll (bounded) until the build thread sets graph_busy while blocked on
    // the store lock.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut observed_busy = false;
    while Instant::now() < deadline {
        if idx.graph_busy() {
            observed_busy = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        observed_busy,
        "graph_busy must be set while the build waits for the store lock"
    );

    // Release the lock so the build can finish.
    drop(store_guard);
    let result = handle.join().expect("build thread must not panic");
    assert!(result.is_ok());
    assert!(!idx.graph_busy(), "graph_busy must clear once done");
}

#[test]
fn test_spawn_graph_build_refuses_when_busy() {
    // While the store lock is held by the test the spawned build blocks on
    // the store mutex with graph_busy set; a second spawn must be refused.
    let dir = TempDir::new().unwrap();
    write_rust_file(&dir);
    let idx = Arc::new(CodeIndex::open(&make_config(&dir)).unwrap());
    idx.full_reindex().unwrap();

    let store_guard = idx.try_lock_store_for_test().expect("store must lock");

    let idx_for_thread = Arc::clone(&idx);
    let handle = std::thread::spawn(move || idx_for_thread.build_graph());

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && !idx.graph_busy() {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(idx.graph_busy(), "build thread must be waiting on the lock");

    let second = CodeIndex::spawn_graph_build(Arc::clone(&idx));
    assert!(
        second.is_err(),
        "spawn_graph_build must refuse while a build is running"
    );

    drop(store_guard);
    handle.join().expect("build thread must not panic").unwrap();
    assert!(!idx.graph_busy());

    // Once idle, spawning works again.
    assert!(CodeIndex::spawn_graph_build(Arc::clone(&idx)).is_ok());
}

// -- FR-026: phased graph build keeps the store lock free during derivation --

#[test]
fn test_search_available_during_long_graph_derivation() {
    // While a graph build's CPU-heavy derivation phase runs, the store mutex
    // must be FREE: another thread must be able to take the store lock (and
    // run a symbols query) without waiting for the build to finish. Before
    // the phased build this deadlocked-until-timeout because build_graph held
    // the store guard for the whole derivation.
    let dir = TempDir::new().unwrap();
    // Four files, 1000 chained functions each: enough references that the
    // lock-free derivation lasts milliseconds rather than microseconds, so the
    // window this test observes cannot be skipped by a scheduling gap. With a
    // single two-function file this test used to flake - the whole build could
    // finish between two observations, and the assertion below then failed
    // with a message blaming the lock rather than the sampler.
    let files = 4;
    write_ref_heavy_files(&dir, files, 1000);
    let idx = Arc::new(CodeIndex::open(&make_config(&dir)).unwrap());
    idx.full_reindex().unwrap();

    // The real assertion: while a full build_graph runs on another thread,
    // the store lock must be acquirable quickly, repeatedly, at any point
    // during the build (i.e. the build does not hold it for its duration).
    let idx_for_build = Arc::clone(&idx);
    let build_handle = std::thread::spawn(move || idx_for_build.build_graph());

    // Hammer the store lock while the build runs, without sleeping between
    // attempts: a sleeping sampler samples a handful of times at best, and a
    // 2 ms sleep routinely outlasted the entire build, so `acquired` could
    // stay at 0 for reasons that had nothing to do with the lock.
    //
    // Sample only inside the derivation phase. `graph_total` is set once the
    // phase-1 snapshot has been released and is reset after the build, and
    // `graph_done` reaches `graph_total` when derivation is over and the
    // phase-3 persist begins - so `0 < total && done < total` is exactly the
    // space between the two lock windows. Sampling whenever the build is
    // merely unfinished would also catch the microseconds before phase 1
    // takes the lock, where the lock is of course free; that would let the
    // test pass without proving anything.
    let mut samples = 0_u32;
    let mut acquired = 0_u32;
    while !build_handle.is_finished() {
        let (done, total) = idx.graph_build_progress();
        if total > 0 && done < total {
            samples += 1;
            if idx.try_lock_store_for_test().is_some() {
                acquired += 1;
            }
        }
    }
    build_handle.join().expect("build must not panic").unwrap();

    // A sampler that never ran cannot vouch for anything, so say so plainly
    // instead of reporting it as a lock failure.
    assert!(
        samples > 0,
        "the derivation phase was never observed, so this test proved nothing"
    );
    assert!(
        acquired > 0,
        "store lock must be acquirable during the graph build's derivation \
         ({samples} samples taken inside the derivation of {files} files, none \
         acquired the lock)"
    );
}

#[test]
fn test_graph_progress_counters_reset_after_direct_build() {
    // build_graph sets graph_done/graph_total for live progress and must
    // return them to (0, 0) when idle - matching the full_reindex phase and
    // the pre-phased direct-build behaviour.
    let dir = TempDir::new().unwrap();
    write_rust_file(&dir);
    let idx = CodeIndex::open(&make_config(&dir)).unwrap();
    idx.full_reindex().unwrap();

    idx.build_graph().unwrap();
    assert!(!idx.graph_busy());
    assert_eq!(idx.graph_build_progress(), (0, 0));

    idx.build_graph_for_language("rust").unwrap();
    assert!(!idx.graph_busy());
    assert_eq!(idx.graph_build_progress(), (0, 0));
}

/// Every edge of the graph as readable, order-independent text.
fn edge_set(dir: &TempDir) -> Vec<String> {
    let db = dir.path().join(".codemason/codeindex/index.db");
    let store = IndexStore::open(&db).unwrap();
    let files: std::collections::HashMap<i64, String> =
        store.list_files_with_ids().unwrap().into_iter().collect();
    let symbols = store.query_symbols(&Default::default()).unwrap();
    let show = |id: i64| {
        let s = symbols.iter().find(|s| s.id == id).unwrap();
        format!("{}:{}:{}", files[&s.file_id], s.kind, s.name)
    };
    let mut edges: Vec<String> = store
        .query_all_edges_typed()
        .unwrap()
        .iter()
        .map(|e| {
            format!(
                "{} -{}/{}-> {}",
                show(e.source_sym),
                e.kind,
                e.confidence,
                show(e.target_sym)
            )
        })
        .collect();
    edges.sort();
    edges
}

/// Saving, adding or removing one file must leave the graph a full build would
/// give, including the edges from files that did not change.
#[test]
fn test_file_updates_match_a_full_graph_build() {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    fs::create_dir_all(src.join("x")).unwrap();
    let target = "pub struct Target;\npub trait Paint {}\npub fn target_fn() {}\n";
    fs::write(src.join("x/a.rs"), target).unwrap();
    fs::write(
        src.join("b.rs"),
        "use crate::x::a::target_fn;\n\
         struct Own;\n\
         impl Paint for Own {}\n\
         fn caller_fn() {\n    let _t = Target {};\n    target_fn();\n}\n",
    )
    .unwrap();
    let index = CodeIndex::open(&make_config(&dir)).unwrap();
    index.full_reindex().unwrap();
    let built = edge_set(&dir);
    for link in [
        "src/b.rs:function:caller_fn -calls/INFERRED-> src/x/a.rs:function:target_fn",
        "src/b.rs:function:caller_fn -imports/INFERRED-> src/x/a.rs:function:target_fn",
        "src/b.rs:function:caller_fn -references/INFERRED-> src/x/a.rs:struct:Target",
        "src/b.rs:impl:Paint for Own -implements/INFERRED-> src/x/a.rs:trait:Paint",
    ] {
        assert!(built.iter().any(|e| e == link), "no {link} in {built:#?}");
    }

    let check = |step: &str| {
        let updated = edge_set(&dir);
        index.build_graph().unwrap();
        assert_eq!(updated, edge_set(&dir), "after {step}");
        updated
    };

    // An edit that keeps the definitions keeps every link into them.
    fs::write(src.join("x/a.rs"), format!("// edited\n{target}")).unwrap();
    index
        .index_file(std::path::Path::new("src/x/a.rs"))
        .unwrap();
    assert_eq!(check("an edit"), built);

    // A second definition, equally near, makes the name unclear.
    fs::create_dir_all(src.join("y")).unwrap();
    fs::write(src.join("y/c.rs"), "pub fn target_fn() {}\n").unwrap();
    index
        .index_file(std::path::Path::new("src/y/c.rs"))
        .unwrap();
    let unclear = check("a second definition");
    assert!(
        !unclear.iter().any(|e| e.contains("-calls/")),
        "{unclear:?}"
    );

    // Removing it makes the name clear again.
    fs::remove_file(src.join("y/c.rs")).unwrap();
    index
        .remove_file(std::path::Path::new("src/y/c.rs"))
        .unwrap();
    assert_eq!(check("a removal"), built);

    // The same holds for a batch, which updates the graph once.
    let paths: Vec<_> = ["src/y/c.rs", "src/z/d.rs"]
        .map(std::path::Path::new)
        .into();
    for path in &paths {
        let file = dir.path().join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "pub fn target_fn() {}\npub fn other_fn() {}\n").unwrap();
    }
    fs::write(src.join("x/a.rs"), format!("// again\n{target}")).unwrap();
    let mut changed = paths.clone();
    changed.push(std::path::Path::new("src/x/a.rs"));
    index.index_files(&changed).unwrap();
    assert_ne!(check("a batch"), built);
    assert_eq!(index.remove_files(&paths), 2);
    assert_eq!(check("a batch removal"), built);
}
