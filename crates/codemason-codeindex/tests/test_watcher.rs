//! External integration tests for the code-index filesystem watcher.

use codemason_codeindex::watcher::{CodeWatcher, WatchEvent, should_ignore, watch_dirs};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

#[test]
fn test_should_ignore_git() {
    let root = Path::new("/project");
    assert!(should_ignore(root, Path::new("/project/.git/HEAD")));
    assert!(should_ignore(root, Path::new("/project/.git/objects/abc")));
}

#[test]
fn test_should_ignore_target() {
    let root = Path::new("/project");
    assert!(should_ignore(root, Path::new("/project/target/debug/bin")));
}

#[test]
fn test_should_not_ignore_source() {
    let root = Path::new("/project");
    // For files that don't exist on disk, is_dir() returns false,
    // so this should not be ignored.
    assert!(!should_ignore(root, Path::new("/project/src/main.rs")));
}

#[test]
fn test_should_ignore_node_modules() {
    let root = Path::new("/project");
    assert!(should_ignore(
        root,
        Path::new("/project/node_modules/foo/index.js")
    ));
}

#[test]
fn test_watcher_receives_create_event() {
    let dir = crate::test_temp_dir().unwrap();
    let (tx, rx) = mpsc::channel();
    let _watcher = CodeWatcher::new(dir.path(), tx).unwrap();

    // Give the watcher time to start.
    std::thread::sleep(Duration::from_millis(200));

    // Create a file.
    let file_path = dir.path().join("hello.rs");
    fs::write(&file_path, "fn main() {}").unwrap();

    // Wait for events - FS notifications can be slow.
    let mut got_create = false;
    for _ in 0..20 {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(WatchEvent::Created(p)) => {
                if p.to_string_lossy().contains("hello.rs") {
                    got_create = true;
                    break;
                }
            }
            Ok(WatchEvent::Changed(p)) => {
                // Some platforms emit Changed instead of Created.
                if p.to_string_lossy().contains("hello.rs") {
                    got_create = true;
                    break;
                }
            }
            Ok(_) => continue,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => break,
        }
    }
    assert!(got_create, "should receive create event for hello.rs");
}

#[test]
fn test_watcher_filters_git_events() {
    let dir = crate::test_temp_dir().unwrap();
    let git_dir = dir.path().join(".git");
    fs::create_dir_all(&git_dir).unwrap();

    let (tx, rx) = mpsc::channel();
    let _watcher = CodeWatcher::new(dir.path(), tx).unwrap();

    std::thread::sleep(Duration::from_millis(200));

    // Create a file inside .git - should be filtered.
    fs::write(git_dir.join("test"), "data").unwrap();

    // Should not receive any events.
    match rx.recv_timeout(Duration::from_millis(500)) {
        Err(mpsc::RecvTimeoutError::Timeout) => {} // Expected
        Ok(ev) => panic!("should not receive .git event, got: {ev:?}"),
        Err(e) => panic!("unexpected error: {e}"),
    }
}

#[test]
fn test_watcher_receives_delete_event() {
    let dir = crate::test_temp_dir().unwrap();
    let file_path = dir.path().join("delete_me.rs");
    fs::write(&file_path, "fn delete() {}").unwrap();

    let (tx, rx) = mpsc::channel();
    let _watcher = CodeWatcher::new(dir.path(), tx).unwrap();

    std::thread::sleep(Duration::from_millis(200));

    // Delete the file.
    fs::remove_file(&file_path).unwrap();

    let mut got_delete = false;
    for _ in 0..20 {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(WatchEvent::Deleted(p)) => {
                if p.to_string_lossy().contains("delete_me.rs") {
                    got_delete = true;
                    break;
                }
            }
            Ok(_) => continue,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => break,
        }
    }
    assert!(got_delete, "should receive delete event for delete_me.rs");
}

#[test]
fn test_watch_dirs_skips_ignored_directories() {
    let dir = crate::test_temp_dir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::create_dir_all(root.join("src/inner")).unwrap();
    fs::create_dir_all(root.join("target/debug/incremental")).unwrap();
    fs::create_dir_all(root.join(".git/objects")).unwrap();
    fs::create_dir_all(root.join("node_modules/pkg")).unwrap();

    let dirs = watch_dirs(&root);

    assert!(dirs.contains(&root), "the root itself must be watched");
    assert!(dirs.contains(&root.join("src")));
    assert!(dirs.contains(&root.join("src/inner")));

    // Not one directory below an ignored name may be registered: a watch there
    // is what makes `notify` log "unable to remove watch descriptor" for every
    // directory a build deletes.
    for registered in &dirs {
        let rel = registered.strip_prefix(&root).unwrap();
        for ignored in [".git", "target", "node_modules"] {
            assert!(
                !rel.components()
                    .any(|c| c.as_os_str().to_string_lossy() == ignored),
                "{ignored}/ must not be watched, but {} is in the watch set",
                registered.display()
            );
        }
    }
}

#[test]
#[cfg(unix)]
fn test_watch_dirs_does_not_enter_a_symlinked_directory() {
    let dir = crate::test_temp_dir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let outside = crate::test_temp_dir().unwrap();
    fs::create_dir_all(outside.path().join("vendor_src")).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("linked")).unwrap();

    let dirs = watch_dirs(&root);

    assert!(dirs.contains(&root.join("src")));
    assert!(
        !dirs.contains(&root.join("linked")),
        "a symlinked directory must not be watched: {dirs:?}"
    );
    assert!(
        !dirs.iter().any(|d| d.starts_with(root.join("linked"))),
        "nothing below a symlinked directory may be watched: {dirs:?}"
    );
}

/// Falsified by removing the `created_directories` loop in `run_watcher`: with
/// non-recursive watches the new directory is never registered, so its file
/// never produces an event.
#[test]
fn test_watcher_watches_a_directory_created_after_start() {
    let dir = crate::test_temp_dir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::create_dir_all(root.join("src")).unwrap();

    let (tx, rx) = mpsc::channel();
    let _watcher = CodeWatcher::new(&root, tx).unwrap();
    std::thread::sleep(Duration::from_millis(200));

    // A module directory created after the watcher started is not in the
    // initial watch set, so only its create event can register it.
    let module = root.join("src/newmod");
    fs::create_dir(&module).unwrap();

    // Retry so a write that lands before the new watch is registered does not
    // fail the test.
    let file = module.join("mod.rs");
    // The event path is relative to `root` and joined with the platform's
    // separator, so it is matched by component: a text match against
    // "src/newmod/mod.rs" never succeeds on Windows, where the same path is
    // `src\newmod\mod.rs`.
    let module_file = Path::new("src").join("newmod").join("mod.rs");
    let mut got_event = false;
    for _ in 0..40 {
        fs::write(&file, "// new module").unwrap();
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(WatchEvent::Created(p) | WatchEvent::Changed(p)) => {
                if p.ends_with(&module_file) {
                    got_event = true;
                    break;
                }
            }
            Ok(_) => continue,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => break,
        }
    }
    assert!(got_event, "a directory created after start must be watched");
}

/// Counts the `notify` log records that report an unremovable watch
/// descriptor, so a test can assert the ignored tree produces none.
struct UnremovableWatchLog(Arc<AtomicUsize>);

impl log::Log for UnremovableWatchLog {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record<'_>) {
        if record
            .args()
            .to_string()
            .starts_with("unable to remove watch descriptor")
        {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn flush(&self) {}
}

/// Install the counter as the process logger.
///
/// Returns `None` when another logger already owns the process (only possible
/// under a single-process runner; `cargo nextest` gives each test its own
/// process), because then this test cannot observe the records.
fn install_unremovable_watch_counter() -> Option<Arc<AtomicUsize>> {
    let counter = Arc::new(AtomicUsize::new(0));
    let logger = Box::leak(Box::new(UnremovableWatchLog(Arc::clone(&counter))));
    log::set_logger(logger).ok()?;
    log::set_max_level(log::LevelFilter::Info);
    Some(counter)
}

/// Falsified by watching the root recursively again (`watch_dirs` returning
/// just the root): `notify` then holds a watch on `target/`, and deleting it
/// logs "unable to remove watch descriptor from inotify" once per directory.
#[test]
fn test_watcher_logs_no_unremovable_watch_for_an_ignored_directory() {
    let Some(counter) = install_unremovable_watch_counter() else {
        return;
    };

    let dir = crate::test_temp_dir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("target/debug/incremental")).unwrap();

    let (tx, _rx) = mpsc::channel();
    let _watcher = CodeWatcher::new(&root, tx).unwrap();
    std::thread::sleep(Duration::from_millis(200));

    // Deleting a watched directory makes the kernel drop the watch itself, and
    // `notify`'s own removal then fails with EINVAL. Nothing under `target/` is
    // watched, so the ignored tree must produce no record at all.
    fs::remove_dir_all(root.join("target")).unwrap();
    std::thread::sleep(Duration::from_millis(500));

    assert_eq!(
        counter.load(Ordering::Relaxed),
        0,
        "deleting a directory under target/ must not touch the kernel watcher"
    );
}
