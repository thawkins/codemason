//! The one-at-a-time lock of desktop steps: one owner at a time, release, and a lock
//! file left behind by a process that is gone.

use codemason_agent::workflow::desktop_lock::{DesktopLock, LockError};

use crate::target_temp::test_temp_dir;

#[test]
fn test_desktop_lock_taken_once_writes_the_owner_and_leaves_one_file() {
    let dir = test_temp_dir().expect("temp dir");
    let _lock = DesktopLock::acquire(dir.path(), 1).expect("taken");
    let text = std::fs::read_to_string(dir.path().join("desktop.lock")).expect("lock file");
    assert_eq!(text, "1");
    let names: Vec<String> = std::fs::read_dir(dir.path())
        .expect("list")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["desktop.lock".to_string()]);
}

#[test]
fn test_desktop_lock_refuses_a_second_owner_while_the_first_holds_it() {
    let dir = test_temp_dir().expect("temp dir");
    let _first = DesktopLock::acquire(dir.path(), 1).expect("taken");
    let err = DesktopLock::acquire(dir.path(), 2).expect_err("busy");
    // The refused caller is told whose lock it is, from the file the holder wrote.
    assert!(matches!(err, LockError::Busy(1)), "{err:?}");
}

#[test]
fn test_desktop_lock_can_be_taken_again_after_release() {
    let dir = test_temp_dir().expect("temp dir");
    let first = DesktopLock::acquire(dir.path(), 1).expect("taken");
    first.release().expect("released");
    let _second = DesktopLock::acquire(dir.path(), 2).expect("taken again");
}

#[test]
fn test_desktop_lock_is_free_again_when_its_owner_ends() {
    // A process that died without releasing leaves the file and no lock: the kernel
    // released it with the process, so the next step takes it without unlinking
    // anything - which is what makes takeover impossible to race.
    let dir = test_temp_dir().expect("temp dir");
    std::fs::write(dir.path().join("desktop.lock"), "999999").expect("write");
    let _lock = DesktopLock::acquire(dir.path(), 2).expect("taken over");
    let text = std::fs::read_to_string(dir.path().join("desktop.lock")).expect("lock file");
    assert_eq!(text, "2", "the new owner is written over the dead one");
}

#[test]
fn test_desktop_lock_with_no_owner_number_is_taken_when_nobody_holds_it() {
    let dir = test_temp_dir().expect("temp dir");
    std::fs::write(dir.path().join("desktop.lock"), "not a process").expect("write");
    let _lock = DesktopLock::acquire(dir.path(), 2).expect("taken over");
}
