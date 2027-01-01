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
    // As when its process ends without a release: the file stays.
    drop(acquire_with(dir.path(), 1, |_| true).expect("taken"));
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

/// Two that both take the owner for gone must not both get the lock.
#[test]
fn test_desktop_lock_that_is_held_is_not_taken_over_whatever_its_number_says() {
    let dir = test_temp_dir().expect("temp dir");
    let _first = acquire_with(dir.path(), 1, |_| true).expect("taken");
    let err = acquire_with(dir.path(), 2, |_| false).expect_err("busy");
    assert!(matches!(err, LockError::Busy(1)), "{err:?}");
}

/// The number of a process that crashed can belong to another program by now.
#[test]
fn test_desktop_lock_left_behind_is_taken_when_its_number_is_in_use_again() {
    let dir = test_temp_dir().expect("temp dir");
    std::fs::write(dir.path().join("desktop.lock"), "1").expect("write");
    let _lock = acquire_with(dir.path(), 2, |_| true).expect("taken over");
}
