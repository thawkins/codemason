//! `Storage::update_session` on a session that does not exist.
//!
//! The `UPDATE` used to drop its affected-row count on the floor, so renaming
//! a session that had already been deleted reported success. A caller that
//! closes a dialog on `Ok` then closed it as if the rename had landed, and a
//! caller that reports "renamed" said so about nothing.

use codemason_storage::storage::Storage;

#[test]
fn test_update_session_refuses_a_missing_session() {
    let storage = Storage::open_in_memory().expect("storage");
    let error = storage
        .update_session("never-existed", "Any name")
        .expect_err("a missing session cannot be renamed");
    assert!(
        error.to_string().contains("never-existed"),
        "the error names the session that was not found: {error}"
    );
}

#[test]
fn test_update_session_refuses_a_deleted_session() {
    let storage = Storage::open_in_memory().expect("storage");
    storage.create_session("s1", "/tmp/proj").expect("create");
    storage.delete_session("s1").expect("delete");

    assert!(
        storage.update_session("s1", "Too late").is_err(),
        "a deleted session cannot be renamed"
    );
}

#[test]
fn test_update_session_still_renames_an_existing_session() {
    let storage = Storage::open_in_memory().expect("storage");
    storage.create_session("s1", "/tmp/proj").expect("create");

    storage.update_session("s1", "Renamed").expect("title");
    let session = storage.get_session("s1").expect("get").expect("row");
    assert_eq!(session.title, "Renamed");
}
