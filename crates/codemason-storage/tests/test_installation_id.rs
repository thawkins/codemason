//! The id of a codemason installation, which marks what it creates on other
//! systems (spec `k8sspec` section 7.2). It must never change, or codemason no
//! longer knows its own sandboxes.

use std::sync::{Arc, Barrier};

use codemason_storage::storage::Storage;

#[test]
fn the_installation_id_is_kept() {
    let dir = crate::test_temp_dir().expect("scratch dir");
    let file = dir.path().join("codemason.db");
    let first = Storage::open(&file)
        .expect("open")
        .installation_id()
        .expect("id");
    // Also a valid Kubernetes label value: at most 63 letters and digits.
    assert_eq!(first.len(), 12, "{first}");
    assert!(
        first
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
        "{first}"
    );
    let reopened = Storage::open(&file).expect("reopen");
    assert_eq!(reopened.installation_id().expect("id"), first);
    assert_eq!(reopened.installation_id().expect("id"), first);

    let other = Storage::open_in_memory().expect("open");
    assert_ne!(other.installation_id().expect("id"), first);
}

/// Every thread has its own connections, as a process has.
#[test]
fn racing_handles_agree_on_one_id() {
    let dir = crate::test_temp_dir().expect("scratch dir");
    let file = dir.path().join("codemason.db");
    Storage::open(&file).expect("create the database");
    let barrier = Arc::new(Barrier::new(8));
    let racers: Vec<_> = (0..8)
        .map(|_| {
            let (barrier, file) = (Arc::clone(&barrier), file.clone());
            std::thread::spawn(move || {
                let storage = Storage::open(&file).expect("open");
                barrier.wait();
                storage.installation_id().expect("id")
            })
        })
        .collect();
    let mut ids = Vec::new();
    for racer in racers {
        ids.push(racer.join().expect("thread"));
    }
    ids.dedup();
    assert_eq!(ids.len(), 1, "{ids:?}");
}
