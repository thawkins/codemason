//! The one-at-a-time lock of desktop steps: one owner at a time, release, and takeover
//! from an owner that is gone.

use codemason_agent::workflow::desktop_lock::{LockError, acquire_with};

use crate::target_temp::test_temp_dir;

#[test]
fn test_desktop_lock_taken_once_writes_the_owner_and_leaves_no_temp_file() {
    let dir = test_temp_dir().expect("temp dir");
    let _lock = acquire_with(dir.path(), 1, |_| true).expect("taken");
    let text = std::fs::read_to_string(dir.path().join("desktop.lock")).expect("lock file");
    assert_eq!(text, "1");
    let names: Vec<String> = std::fs::read_dir(dir.path())
        .expect("list")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["desktop.lock".to_string()]);
}

#[test]
fn test_desktop_lock_concurrent_attempts_in_one_process_never_fail_on_the_temp_file() {
    // Two threads of one process take the lock at the same time. Each attempt
    // needs a temp file of its own: with one temp name per process, a second
    // attempt deletes the first's finished file between its write and its
    // `hard_link`, so the first reports "no such file" instead of taking the
    // lock or being told it is busy.
    let dir = test_temp_dir().expect("temp dir");
    let owner = std::process::id();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let dir = dir.path().to_path_buf();
            let barrier = std::sync::Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                acquire_with(&dir, owner, |_| true)
            })
        })
        .collect();

    let mut taken = 0;
    for handle in handles {
        match handle.join().expect("joined") {
            Ok(lock) => {
                taken += 1;
                lock.release().expect("released");
            }
            Err(LockError::Busy(_)) => {}
            Err(other) => panic!("an attempt failed on its temp file: {other}"),
        }
    }
    assert!(taken >= 1, "at least one attempt takes the lock");
}

#[test]
fn test_desktop_lock_refuses_a_second_owner_while_the_first_is_alive() {
    let dir = test_temp_dir().expect("temp dir");
    let _first = acquire_with(dir.path(), 1, |_| true).expect("taken");
    let err = acquire_with(dir.path(), 2, |_| true).expect_err("busy");
    assert!(matches!(err, LockError::Busy(1)), "{err:?}");
}

#[test]
fn test_desktop_lock_can_be_taken_again_after_release() {
    let dir = test_temp_dir().expect("temp dir");
    let first = acquire_with(dir.path(), 1, |_| true).expect("taken");
    first.release().expect("released");
    let _second = acquire_with(dir.path(), 2, |_| true).expect("taken again");
}

#[test]
fn test_desktop_lock_is_taken_over_from_an_owner_that_is_gone() {
    let dir = test_temp_dir().expect("temp dir");
    let _first = acquire_with(dir.path(), 1, |_| true).expect("taken");
    let _second = acquire_with(dir.path(), 2, |pid| pid != 1).expect("taken over");
    let text = std::fs::read_to_string(dir.path().join("desktop.lock")).expect("lock file");
    assert_eq!(text, "2");
}

#[test]
fn test_desktop_lock_with_no_owner_number_is_taken_over() {
    let dir = test_temp_dir().expect("temp dir");
    std::fs::write(dir.path().join("desktop.lock"), "not a process").expect("write");
    let _lock = acquire_with(dir.path(), 2, |_| true).expect("taken over");
}
