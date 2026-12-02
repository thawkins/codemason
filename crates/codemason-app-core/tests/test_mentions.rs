//! Tests for `@file#range` mentions in the prompt: the `@` file menu offers
//! files while the path is typed and closes once a `#range` follows, so
//! accepting it cannot replace the mention and drop the range.

mod support;

#[test]
fn test_mentions_file_menu_closes_while_a_range_is_typed() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/temp");
    std::fs::create_dir_all(&root).expect("mkdir target/temp");
    let dir = tempfile::Builder::new()
        .prefix("mentions-menu-")
        .tempdir_in(root)
        .expect("tempdir");
    std::fs::write(dir.path().join("alpha.rs"), "fn main() {}\n").expect("write");

    let mut app = support::make_app();
    app.cwd = dir.path().display().to_string();
    app.cwd_path = dir.path().to_path_buf();

    app.session.input = "look @alpha".to_string();
    app.session.input_cursor = app.session.input.chars().count();
    app.update_file_menu();
    assert!(
        app.file_menu
            .as_ref()
            .is_some_and(|m| m.matches.iter().any(|e| e.display == "alpha.rs")),
        "the menu offers the file while the path is typed"
    );

    app.session.input = "look @alpha.rs#2-3".to_string();
    app.session.input_cursor = app.session.input.chars().count();
    app.update_file_menu();
    assert!(app.file_menu.is_none(), "a range closes the menu");
}

#[test]
fn test_attaching_a_file_after_a_word_leaves_a_separator() {
    // `parse_refs` skips an `@` preceded by an alphanumeric character, because
    // that is an email address. A mention glued to the end of a typed word
    // would therefore never resolve - the file would be attached and then
    // silently not sent - so a separator goes in front of it.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/temp");
    std::fs::create_dir_all(&root).expect("mkdir target/temp");
    let dir = tempfile::Builder::new()
        .prefix("attach-separator-")
        .tempdir_in(root)
        .expect("tempdir");
    let file = dir.path().join("report.md");
    std::fs::write(&file, "body\n").expect("write");

    let mut app = support::make_app();
    app.session.input = "Summarise".to_string();
    app.session.input_cursor = app.session.input.chars().count();

    let attached = app.attach_file_path(&file);
    assert!(
        !attached,
        "a text file is mentioned, not staged as an image"
    );

    let text = app.session.input.clone();
    assert!(
        text.starts_with("Summarise @"),
        "the mention is separated from the word before it: {text:?}"
    );
    let refs = codemason_agent::reference::parse::parse_refs(&text);
    assert_eq!(refs.len(), 1, "the mention resolves: {text:?}");
    match &refs[0].kind {
        codemason_agent::reference::parse::FileRef::File(parsed) => assert_eq!(parsed, &file),
        other => panic!("a text file is a file reference, not {other:?}"),
    }
}

#[test]
fn test_attaching_a_file_after_whitespace_adds_no_extra_separator() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/temp");
    std::fs::create_dir_all(&root).expect("mkdir target/temp");
    let dir = tempfile::Builder::new()
        .prefix("attach-noextra-")
        .tempdir_in(root)
        .expect("tempdir");
    let file = dir.path().join("report.md");
    std::fs::write(&file, "body\n").expect("write");

    let mut app = support::make_app();
    app.session.input = "Summarise ".to_string();
    app.session.input_cursor = app.session.input.chars().count();

    app.attach_file_path(&file);

    let text = app.session.input.clone();
    assert!(
        text.starts_with("Summarise @"),
        "one space, the one already there: {text:?}"
    );
    assert!(
        !text.starts_with("Summarise  @"),
        "no doubled separator: {text:?}"
    );
}

#[test]
fn test_attaching_a_folder_names_it_with_a_forward_slash() {
    // `classify_ref` recognises a directory by a trailing `/` on every
    // platform; `MAIN_SEPARATOR` is `\` on Windows, which it never reads as a
    // folder, so Add folder would list nothing there.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/temp");
    std::fs::create_dir_all(&root).expect("mkdir target/temp");
    let dir = tempfile::Builder::new()
        .prefix("attach-folder-")
        .tempdir_in(root)
        .expect("tempdir");
    let folder = dir.path().join("src tree");
    std::fs::create_dir_all(&folder).expect("mkdir folder");

    let mut app = support::make_app();
    assert!(app.attach_folder_path(&folder), "the folder is attached");

    let text = app.session.input.clone();
    let refs = codemason_agent::reference::parse::parse_refs(&text);
    assert_eq!(refs.len(), 1, "one reference: {text:?}");
    match &refs[0].kind {
        codemason_agent::reference::parse::FileRef::Directory(parsed) => {
            assert_eq!(parsed, &folder, "the reference names the folder")
        }
        other => panic!("the folder is a directory reference, not {other:?}"),
    }
}
