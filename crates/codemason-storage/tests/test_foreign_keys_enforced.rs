//! The foreign keys of the database are enforced (SQLITE T-13).

use codemason_storage::storage::Storage;
use codemason_types::message::Message;

#[test]
fn test_foreign_keys_enforced_on_file_and_memory() {
    let dir = crate::test_temp_dir().unwrap();
    let file = Storage::open(&dir.path().join("codemason.db")).unwrap();
    for storage in [file, Storage::open_in_memory().unwrap()] {
        let orphan = Message::user_text("unknown", "hello");
        let error = storage.create_message(&orphan).unwrap_err();
        let error = format!("{error:#}");
        assert!(error.contains("FOREIGN KEY constraint failed"), "{error}");
        storage.create_session("unknown", "/work").unwrap();
        storage.create_message(&orphan).unwrap();
    }
}
