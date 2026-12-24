//! The `_state.json` ledger is written atomically (temp file plus rename),
//! never through `fs::write` (deep-refactor SI-09).

#![cfg(unix)]

use std::path::PathBuf;

use codemason_plugins::{STATE_FILE, StoreLedger};

/// A fresh scratch directory under the git-ignored `target/temp`.
fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/plugins-ledger-atomic")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir); // INTENTIONAL: may not exist yet
    std::fs::create_dir_all(&dir).expect("mkdir scratch");
    dir
}

#[test]
fn test_store_ledger_save_replaces_a_symlink_instead_of_writing_through_it() {
    let dir = scratch("symlink");
    let outside = dir.join("outside.json");
    std::fs::write(&outside, b"untouched").expect("seed outside file");
    let store = dir.join("store");
    std::fs::create_dir_all(&store).expect("mkdir store");
    std::os::unix::fs::symlink(&outside, store.join(STATE_FILE)).expect("symlink ledger");

    StoreLedger::default().save(&store).expect("save ledger");

    assert_eq!(std::fs::read(&outside).expect("read outside"), b"untouched");
    let ledger = store.join(STATE_FILE);
    assert!(
        !ledger
            .symlink_metadata()
            .expect("stat")
            .file_type()
            .is_symlink()
    );
    let leftovers: Vec<_> = std::fs::read_dir(&store)
        .expect("read store")
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name != STATE_FILE)
        .collect();
    assert!(
        leftovers.is_empty(),
        "temp files left behind: {leftovers:?}"
    );
}

/// Several plugin hosts update one ledger; no update may overwrite another.
#[test]
fn test_store_ledger_concurrent_updates_lose_nothing() {
    let store = scratch("concurrent");
    std::thread::scope(|scope| {
        for thread in 0..8 {
            let store = &store;
            scope.spawn(move || {
                for _ in 0..25 {
                    StoreLedger::update(store, |ledger| {
                        ledger.state_mut("shared").counters.tool_invocations += 1;
                        ledger.state_mut(&format!("p{thread}")).enabled = true;
                    })
                    .expect("ledger update");
                }
            });
        }
    });

    let ledger = StoreLedger::load(&store);
    assert_eq!(
        ledger
            .state("shared")
            .expect("row")
            .counters
            .tool_invocations,
        200
    );
    assert_eq!(ledger.plugins.values().filter(|s| s.enabled).count(), 8);
}
