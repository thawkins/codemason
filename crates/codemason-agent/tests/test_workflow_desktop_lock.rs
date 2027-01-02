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

/// A handle released after its lock was taken over must leave the lock that replaced it.
/// Removing it by name would let a third process take the name while the new owner is
/// still driving the desktop.
#[test]
fn test_desktop_lock_release_after_takeover_leaves_the_new_owner() {
    let dir = test_temp_dir().expect("temp dir");
    let first = acquire_with(dir.path(), 1, |_| true).expect("taken");
    // The first owner is gone, so the second takes the lock over.
    let _second = acquire_with(dir.path(), 2, |pid| pid != 1).expect("taken over");
    first.release().expect("released");
    let text = std::fs::read_to_string(dir.path().join("desktop.lock")).expect("lock file");
    assert_eq!(text, "2", "the new owner's lock is left alone");
}

/// A release must not move a replacement lock while a takeover holds the guard.
#[test]
fn test_desktop_lock_release_during_takeover_guard_preserves_replacement() {
    let dir = test_temp_dir().expect("temp dir");
    let first = acquire_with(dir.path(), 1, |_| true).expect("taken");
    let _second = acquire_with(dir.path(), 2, |pid| pid != 1).expect("taken over");
    let guard = dir.path().join("desktop.lock.takeover");
    std::fs::write(&guard, "").expect("guard");
    assert!(matches!(first.release(), Err(LockError::Busy(2))));
    let err = acquire_with(dir.path(), 3, |_| true).expect_err("guard prevents acquisition");
    assert!(matches!(err, LockError::Busy(2)), "{err:?}");
    let text = std::fs::read_to_string(dir.path().join("desktop.lock")).expect("lock file");
    assert_eq!(text, "2", "the replacement remains while the guard is held");
    std::fs::remove_file(&guard).expect("remove guard");
    first.release().expect("obsolete handle released");
    let text = std::fs::read_to_string(dir.path().join("desktop.lock")).expect("lock file");
    assert_eq!(
        text, "2",
        "the obsolete handle leaves the replacement alone"
    );
    let err = acquire_with(dir.path(), 3, |_| true).expect_err("replacement is still live");
    assert!(matches!(err, LockError::Busy(2)), "{err:?}");
}

/// Two contenders that both read the same dead owner must not both take the lock.
///
/// Removing the stale file by name let the second contender delete the lock the first
/// had just created and take it too, so two desktop steps drove the desktop at once.
/// Only one may win, however the two interleave, and the other is told who holds it.
#[test]
fn test_desktop_lock_two_contenders_never_both_take_a_stale_lock() {
    let root = test_temp_dir().expect("temp dir");
    for round in 0..40 {
        let dir = root.path().join(format!("round-{round}"));
        std::fs::create_dir_all(&dir).expect("round dir");
        std::fs::write(dir.join("desktop.lock"), "9").expect("stale lock");
        let gate = std::sync::Arc::new(std::sync::Barrier::new(2));
        let taken = std::thread::scope(|scope| {
            let handles = [1u32, 2].map(|owner| {
                let gate = std::sync::Arc::clone(&gate);
                let dir = dir.clone();
                scope.spawn(move || {
                    // Both read the same dead owner before either takes over.
                    gate.wait();
                    acquire_with(&dir, owner, |pid| pid != 9).is_ok()
                })
            });
            handles
                .into_iter()
                .map(|handle| handle.join().expect("joined"))
                .filter(|took| *took)
                .count()
        });
        assert_eq!(taken, 1, "round {round}: {taken} owners");
    }
}
