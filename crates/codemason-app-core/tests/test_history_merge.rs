//! UI-02: two windows sharing one history file keep each other's entries.
//!
//! A save that finds the file changed by another window since this window
//! last read or wrote it appends this window's new entries to the file
//! instead of overwriting it; later saves keep appending.

use codemason_app_core::app::{App, add_to_history_for_tests};

#[path = "support/mod.rs"]
mod support;

fn read(path: &std::path::Path) -> String {
    std::fs::read_to_string(path).expect("history file")
}

fn window(path: &std::path::Path) -> App {
    let mut app = support::make_app();
    app.set_history_file(path.to_path_buf());
    app.load_history().expect("load");
    app
}

#[test]
fn test_history_save_keeps_another_windows_entries() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let file = dir.path().join("history.txt");
    std::fs::write(&file, "old").expect("seed");

    let mut a = window(&file);
    let mut b = window(&file);
    add_to_history_for_tests(&mut a, "from-a");
    add_to_history_for_tests(&mut b, "from-b");

    a.save_history().expect("save a");
    assert_eq!(read(&file), "old\nfrom-a");
    b.save_history().expect("save b");
    assert_eq!(
        read(&file),
        "old\nfrom-a\nfrom-b",
        "b must not drop a's entry"
    );

    // After merging once, b keeps appending rather than writing its own view.
    add_to_history_for_tests(&mut b, "again");
    b.save_history().expect("save b again");
    assert_eq!(read(&file), "old\nfrom-a\nfrom-b\nagain");

    // a's next save merges too, since b changed the file.
    add_to_history_for_tests(&mut a, "a-two");
    a.save_history().expect("save a again");
    assert_eq!(read(&file), "old\nfrom-a\nfrom-b\nagain\na-two");
}

#[test]
fn test_history_save_without_another_window_writes_its_own_view() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let file = dir.path().join("history.txt");
    std::fs::write(&file, "old").expect("seed");

    let mut a = window(&file);
    add_to_history_for_tests(&mut a, "one");
    a.save_history().expect("save");
    add_to_history_for_tests(&mut a, "two");
    a.save_history().expect("save");
    assert_eq!(read(&file), "old\none\ntwo");
}
