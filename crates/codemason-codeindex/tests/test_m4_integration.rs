#![allow(missing_docs)]

// These tests use the system temp dir on purpose: indexing honours the
// workspace .gitignore, which ignores target/, so a project under
// target/temp would index nothing.

/// Integration tests for Milestone 4: background worker, watcher, and watch session.
use codemason_codeindex::CodeIndex;
use codemason_codeindex::types::{CodeIndexConfig, SearchQuery};
use codemason_codeindex::watcher::{CodeWatcher, WatchEvent};
use codemason_codeindex::worker::{IndexWorker, IndexWorkerHandle, WorkerConfig, WorkerStats};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tempfile::TempDir;

// -- Helpers -----------------------------------------------------------------

/// How long a worker test waits for the index to reach the state it asserts on.
///
/// A loaded CI runner can leave the worker thread unscheduled for seconds at a
/// time (the Windows job took ~578 s for this suite), so a fixed sleep is a
/// race: the assertion fires while the batch is still in flight. Every wait
/// below polls an *observable* outcome instead - a symbol findable in the
/// index, an old file's rows gone - because that is what the test actually
/// needs and it is only reached once the batch's I/O has finished.
///
/// `batches_processed` is deliberately not the signal: it is incremented after
/// the batch's fsyncs (`worker.rs`), so polling it cannot distinguish "the
/// worker has not started" from "the worker is half-way through".
const WORKER_TIMEOUT: Duration = Duration::from_secs(60);

/// How often [`wait_until`] re-checks the index.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The worker's counters, formatted for a timeout panic.
///
/// # Arguments
///
/// * `stats` - the worker's last snapshot.
///
/// # Returns
///
/// One line naming every counter that says why the index is not there yet.
fn stats_report(stats: &WorkerStats) -> String {
    format!(
        "batches_processed={}, files_indexed={}, files_removed={}, is_busy={}, \
         worker_panicked={}, reindex_failures={}",
        stats.batches_processed,
        stats.files_indexed,
        stats.files_removed,
        stats.is_busy,
        stats.worker_panicked,
        stats.reindex_failures,
    )
}

/// [`stats_report`] plus whether the worker thread is still alive.
///
/// # Arguments
///
/// * `handle` - the worker to read.
///
/// # Returns
///
/// The counters and `is_running`.
fn handle_report(handle: &IndexWorkerHandle) -> String {
    format!(
        "{}, is_running={}",
        stats_report(&handle.stats()),
        handle.is_running()
    )
}

/// Poll `done` until it holds, or panic after [`WORKER_TIMEOUT`].
///
/// # Arguments
///
/// * `what` - the state being awaited, named in the panic.
/// * `done` - the observable check; `true` once the index holds `what`.
/// * `report` - the worker diagnostic the panic appends, so a failure says
///   whether the worker never ran, is still busy, or panicked rather than only
///   how long the test waited.
///
/// # Panics
///
/// When `WORKER_TIMEOUT` elapses before `done` reports success.
fn wait_until(what: &str, mut done: impl FnMut() -> bool, report: impl Fn() -> String) {
    let deadline = Instant::now() + WORKER_TIMEOUT;
    while Instant::now() < deadline {
        if done() {
            return;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    panic!(
        "timed out after {WORKER_TIMEOUT:?} waiting for {what} ({})",
        report()
    );
}

fn create_project() -> TempDir {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    fs::create_dir_all(&src).unwrap();

    fs::write(
        src.join("lib.rs"),
        r"
/// Sample function for testing.
pub fn sample_function() -> u32 {
    42
}
",
    )
    .unwrap();

    dir
}

fn make_config(dir: &TempDir) -> CodeIndexConfig {
    CodeIndexConfig {
        enabled: true,
        project_root: dir.path().to_path_buf(),
        ..Default::default()
    }
}

fn open_index(dir: &TempDir) -> CodeIndex {
    let index_dir = dir.path().join(".codemason/codeindex");
    fs::create_dir_all(&index_dir).unwrap();
    let config = CodeIndexConfig {
        enabled: true,
        project_root: dir.path().to_path_buf(),
        index_dir,
        ..Default::default()
    };
    CodeIndex::open(&config).unwrap()
}

// -- Watcher Tests ----------------------------------------------------------

#[test]
fn test_watcher_create_event() {
    let dir = TempDir::new().unwrap();

    // Pre-create the src dir so that creating a file in it is a simpler event.
    let src = dir.path().join("src");
    fs::create_dir_all(&src).unwrap();

    let (tx, rx) = mpsc::channel();
    let _watcher = CodeWatcher::new(dir.path(), tx).unwrap();

    std::thread::sleep(Duration::from_millis(500));

    fs::write(src.join("new.rs"), "fn new_func() {}").unwrap();

    let mut got_event = false;
    for _ in 0..40 {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(WatchEvent::Created(p) | WatchEvent::Changed(p)) => {
                if p.to_string_lossy().contains("new.rs") {
                    got_event = true;
                    break;
                }
            }
            Ok(_) => continue,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => break,
        }
    }
    assert!(got_event, "should receive event for new.rs");
}

#[test]
fn test_watcher_delete_event() {
    let dir = TempDir::new().unwrap();
    let file_path = dir.path().join("del.rs");
    fs::write(&file_path, "fn old() {}").unwrap();

    let (tx, rx) = mpsc::channel();
    let _watcher = CodeWatcher::new(dir.path(), tx).unwrap();
    std::thread::sleep(Duration::from_millis(200));

    fs::remove_file(&file_path).unwrap();

    let mut got_delete = false;
    for _ in 0..30 {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(WatchEvent::Deleted(p)) => {
                if p.to_string_lossy().contains("del.rs") {
                    got_delete = true;
                    break;
                }
            }
            Ok(_) => continue,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => break,
        }
    }
    assert!(got_delete, "should receive delete event for del.rs");
}

#[test]
fn test_watcher_ignores_git_dir() {
    let dir = TempDir::new().unwrap();
    let git_dir = dir.path().join(".git");
    fs::create_dir_all(&git_dir).unwrap();

    let (tx, rx) = mpsc::channel();
    let _watcher = CodeWatcher::new(dir.path(), tx).unwrap();
    std::thread::sleep(Duration::from_millis(200));

    fs::write(git_dir.join("HEAD"), "ref: refs/heads/main").unwrap();

    match rx.recv_timeout(Duration::from_secs(1)) {
        Err(mpsc::RecvTimeoutError::Timeout) => {} // Expected
        Ok(ev) => panic!("should not receive .git events, got: {ev:?}"),
        Err(e) => panic!("unexpected channel error: {e}"),
    }
}

// -- Worker Tests -----------------------------------------------------------

#[test]
fn test_worker_indexes_changed_file() {
    let dir = create_project();
    let index = Arc::new(open_index(&dir));
    let (tx, rx) = mpsc::channel();

    let config = WorkerConfig {
        debounce_ms: 100,
        batch_size: 50,
        max_queue_size: 1000,
    };

    let mut handle = IndexWorker::start(Arc::clone(&index), rx, config);

    // Send a change event for the existing file.
    tx.send(WatchEvent::Changed(PathBuf::from("src/lib.rs")))
        .unwrap();

    // Wait for the batch to land in the index rather than for the worker's
    // counter: the symbol is findable only once `index_files` has returned, so
    // this cannot pass while the batch is still half-way through its I/O.
    wait_until(
        "sample_function to be findable after the worker indexes the file",
        || {
            index
                .search(&SearchQuery::new("sample_function"))
                .is_ok_and(|results| !results.is_empty())
        },
        || handle_report(&handle),
    );

    handle.stop();
}

#[test]
fn test_worker_handles_delete() {
    let dir = create_project();
    let index = Arc::new(open_index(&dir));

    // First, index the file directly.
    {
        let idx = &*index;
        idx.full_reindex().unwrap();
    }

    let (tx, rx) = mpsc::channel();
    let config = WorkerConfig {
        debounce_ms: 100,
        ..Default::default()
    };

    let mut handle = IndexWorker::start(Arc::clone(&index), rx, config);

    // Delete the physical file and send delete event.
    fs::remove_file(dir.path().join("src/lib.rs")).unwrap();
    tx.send(WatchEvent::Deleted(PathBuf::from("src/lib.rs")))
        .unwrap();

    // Wait for the removal to reach the index, not for a fixed sleep: the rows
    // are gone only once `remove_file` has returned on the worker thread.
    wait_until(
        "sample_function to be gone from the index after the worker removes the file",
        || {
            index
                .search(&SearchQuery::new("sample_function"))
                .is_ok_and(|results| results.is_empty())
        },
        || handle_report(&handle),
    );

    handle.stop();
}

#[test]
fn test_worker_dedup_events() {
    let dir = create_project();
    let index = Arc::new(open_index(&dir));
    let (tx, rx) = mpsc::channel();

    let config = WorkerConfig {
        debounce_ms: 200,
        batch_size: 50,
        max_queue_size: 1000,
    };

    let mut handle = IndexWorker::start(Arc::clone(&index), rx, config);

    // Send multiple events for the same file - should be deduped.
    for _ in 0..5 {
        tx.send(WatchEvent::Changed(PathBuf::from("src/lib.rs")))
            .unwrap();
    }

    // Wait until the queue has actually been drained and indexed, so the count
    // below is read after the work, not during it. Without that lower bound an
    // undeduped queue could pass this test simply by not having run yet.
    wait_until(
        "the queued events to be drained and indexed",
        || {
            index
                .search(&SearchQuery::new("sample_function"))
                .is_ok_and(|results| !results.is_empty())
                && handle.stats().batches_processed >= 1
        },
        || handle_report(&handle),
    );

    let stats = handle.stats();
    // Deduped to 1 file, so files_indexed should be 1 (not 5).
    assert!(
        stats.files_indexed <= 2, // Allow some slack for timing.
        "expected deduped indexing, got {} files indexed ({})",
        stats.files_indexed,
        stats_report(&stats),
    );
    handle.stop();
}

#[test]
fn test_worker_stop_is_graceful() {
    let dir = create_project();
    let index = Arc::new(open_index(&dir));
    let (_tx, rx) = mpsc::channel();

    let mut handle = IndexWorker::start(index, rx, WorkerConfig::default());
    assert!(!handle.is_stopped());

    handle.stop();
    assert!(handle.is_stopped());
}

#[test]
fn test_worker_manual_full_reindex() {
    let dir = create_project();
    let index = Arc::new(open_index(&dir));
    let (_tx, rx) = mpsc::channel();

    let config = WorkerConfig {
        debounce_ms: 100,
        ..Default::default()
    };

    let mut handle = IndexWorker::start(Arc::clone(&index), rx, config);

    // Request a full reindex.
    handle.queue_full_reindex();

    // Wait for the reindex to reach the index itself. `batches_processed` alone
    // is a weaker signal than this (it is incremented at the end of the batch),
    // and what the assertions below need is indexed files.
    wait_until(
        "the manual full reindex to index files",
        || index.status().is_ok_and(|s| s.files_indexed > 0),
        || handle_report(&handle),
    );

    // Verify the index has data.
    let st = index.status().unwrap();
    assert!(st.files_indexed > 0, "should have indexed files");

    handle.stop();
}

// -- Watch Session Tests ----------------------------------------------------

#[test]
fn test_watch_session_start_stop() {
    let dir = create_project();
    let index = Arc::new(open_index(&dir));

    let config = WorkerConfig {
        debounce_ms: 100,
        ..Default::default()
    };

    let mut session = codemason_codeindex::start_watching(Arc::clone(&index), config).unwrap();
    assert!(!session.is_stopped());

    // The initial reindex runs in a background thread; wait for it to reach the
    // index rather than for a fixed number of sleep intervals.
    wait_until(
        "the initial reindex on watch start to index files",
        || index.status().is_ok_and(|s| s.files_indexed > 0),
        || stats_report(&session.stats()),
    );

    session.stop();
    assert!(session.is_stopped());
}

#[test]
fn test_watch_session_picks_up_new_file() {
    let dir = create_project();
    let index = Arc::new(open_index(&dir));

    let config = WorkerConfig {
        debounce_ms: 100,
        ..Default::default()
    };

    let mut session = codemason_codeindex::start_watching(Arc::clone(&index), config).unwrap();

    // Wait for the initial reindex first, so the file created below is a
    // genuine incremental event rather than one the full scan happens to catch.
    wait_until(
        "the initial reindex on watch start to index files",
        || index.status().is_ok_and(|s| s.files_indexed > 0),
        || stats_report(&session.stats()),
    );

    // Create a new file in the watched directory.
    fs::write(
        dir.path().join("src/new_file.rs"),
        "pub fn brand_new() -> i32 { 99 }",
    )
    .unwrap();

    // The watcher must deliver the event and the worker must index the file:
    // that is the end-to-end claim this test exists to make, so it is asserted
    // rather than accepted as "no crash". A fixed sleep cannot make it - the
    // symbol only becomes findable once the worker's batch has finished - and
    // an `if !results.is_empty()` guard would let a dead watcher pass.
    wait_until(
        "the watcher and worker to index a newly created file",
        || {
            index
                .search(&SearchQuery::new("brand_new"))
                .is_ok_and(|results| results.iter().any(|r| r.symbol_name.contains("brand_new")))
        },
        || stats_report(&session.stats()),
    );

    session.stop();
}

// -- Tree Cache Tests -------------------------------------------------------

#[test]
fn test_tree_cache_populated_on_index() {
    let dir = create_project();
    let config = make_config(&dir);
    let idx = CodeIndex::open_in_memory(&config).unwrap();

    idx.index_file(std::path::Path::new("src/lib.rs")).unwrap();

    // The index should have search results now.
    let results = idx.search(&SearchQuery::new("sample_function")).unwrap();
    assert!(
        !results.is_empty(),
        "should find sample_function after indexing"
    );
}

#[test]
fn test_remove_file_clears_cache() {
    let dir = create_project();
    let config = make_config(&dir);
    let idx = CodeIndex::open_in_memory(&config).unwrap();

    idx.index_file(std::path::Path::new("src/lib.rs")).unwrap();
    idx.remove_file(std::path::Path::new("src/lib.rs")).unwrap();

    let results = idx.search(&SearchQuery::new("sample_function")).unwrap();
    assert!(
        results.is_empty(),
        "should not find sample_function after removal"
    );
}

// -- Event Batch Tests ------------------------------------------------------

#[test]
fn test_rename_event_via_worker() {
    let dir = create_project();
    let index = Arc::new(open_index(&dir));

    // First index the original file.
    {
        let idx = &*index;
        idx.full_reindex().unwrap();
    }

    // "Rename" by creating a new file and deleting the old one.
    fs::write(
        dir.path().join("src/renamed.rs"),
        r"pub fn sample_function() -> u32 { 42 }",
    )
    .unwrap();

    let (tx, rx) = mpsc::channel();
    let config = WorkerConfig {
        debounce_ms: 100,
        ..Default::default()
    };

    let mut handle = IndexWorker::start(Arc::clone(&index), rx, config);

    tx.send(WatchEvent::Renamed {
        from: PathBuf::from("src/lib.rs"),
        to: PathBuf::from("src/renamed.rs"),
    })
    .unwrap();

    // Wait for both halves of the rename to be visible in the index: the new
    // path's symbol findable, and the old path's rows gone. Polling the
    // worker's `batches_processed` counter is not equivalent - it is
    // incremented only after every fsync of the batch (`index_files`, the store
    // upsert and `set_file_deps`, the FTS commit, and the rename's `remove_file`
    // on the from-side), so a runner that stalls in the middle of that I/O
    // leaves the counter at 0 with the batch genuinely in flight, which is how
    // this test failed on the Windows job.
    wait_until(
        "the rename to be visible in the index (src/renamed.rs indexed, src/lib.rs gone)",
        || {
            let renamed = index
                .search(&SearchQuery::new("sample_function"))
                .is_ok_and(|results| {
                    results
                        .iter()
                        .any(|r| r.file_path.replace('\\', "/") == "src/renamed.rs")
                });
            let old_gone = index
                .search(&SearchQuery::new("sample_function"))
                .is_ok_and(|results| {
                    !results
                        .iter()
                        .any(|r| r.file_path.replace('\\', "/") == "src/lib.rs")
                });
            renamed && old_gone
        },
        || handle_report(&handle),
    );

    handle.stop();
}
