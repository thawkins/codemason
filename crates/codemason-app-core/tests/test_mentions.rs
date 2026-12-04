//! Tests for `@file#range` mentions in the prompt: the `@` file menu offers
//! files while the path is typed and closes once a `#range` follows, so
//! accepting it cannot replace the mention and drop the range.

mod support;

#[test]
fn test_a_bare_at_opens_the_browser_at_the_project_root() {
    // `@` alone is the state the browser opens in: the project's own top
    // level, so the folders and files that can be referenced are named before
    // a single letter is typed.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/temp");
    std::fs::create_dir_all(&root).expect("mkdir target/temp");
    let dir = tempfile::Builder::new()
        .prefix("mention-browser-root-")
        .tempdir_in(root)
        .expect("tempdir");
    std::fs::create_dir_all(dir.path().join("src")).expect("mkdir src");
    std::fs::write(dir.path().join("src").join("main.rs"), "fn main() {}\n").expect("write");
    std::fs::write(dir.path().join("README.md"), "hi\n").expect("write");

    let mut app = support::make_app();
    app.cwd = dir.path().display().to_string();
    app.cwd_path = dir.path().to_path_buf();

    app.session.input = "@".to_string();
    app.session.input_cursor = 1;
    app.update_file_menu();

    let menu = app
        .file_menu
        .as_ref()
        .expect("a bare `@` opens the browser");
    assert_eq!(
        menu.current_dir, None,
        "the browser's root is the project itself, so a query typed there \
         searches the whole tree"
    );
    let shown: Vec<&str> = menu.matches.iter().map(|e| e.display.as_str()).collect();
    assert!(shown.contains(&"src/"), "the folder is listed: {shown:?}");
    assert!(
        shown.contains(&"README.md"),
        "the file is listed: {shown:?}"
    );
    assert!(
        !shown.contains(&codemason_app_core::app::BACK_TO_FUZZY),
        "the root has nowhere to go back to: {shown:?}"
    );
}

#[test]
fn test_the_browser_shows_one_directory_and_opens_the_chosen_folder() {
    // Typing filters the folder being browsed and Enter opens the highlighted
    // folder, so the browser walks the tree a level at a time; the folder's
    // own contents replace the root's listing.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/temp");
    std::fs::create_dir_all(&root).expect("mkdir target/temp");
    let dir = tempfile::Builder::new()
        .prefix("mention-browser-walk-")
        .tempdir_in(root)
        .expect("tempdir");
    std::fs::create_dir_all(dir.path().join("crates")).expect("mkdir crates");
    std::fs::write(dir.path().join("top.rs"), "fn main() {}\n").expect("write");
    std::fs::write(dir.path().join("crates").join("inner.rs"), "fn main() {}\n").expect("write");

    let mut app = support::make_app();
    app.cwd = dir.path().display().to_string();
    app.cwd_path = dir.path().to_path_buf();

    app.session.input = "@".to_string();
    app.session.input_cursor = 1;
    app.update_file_menu();
    // Only the browsed directory's own entries are listed: a nested file is
    // reachable by opening its folder, not by a bare `@`.
    let shown: Vec<String> = app
        .file_menu
        .as_ref()
        .expect("browser")
        .matches
        .iter()
        .map(|e| e.display.clone())
        .collect();
    assert!(shown.iter().any(|d| d == "crates/"), "{shown:?}");
    assert!(!shown.iter().any(|d| d == "crates/inner.rs"), "{shown:?}");

    // Open the folder.
    let index = app
        .file_menu
        .as_ref()
        .expect("browser")
        .matches
        .iter()
        .position(|e| e.display == "crates/")
        .expect("the folder is a row");
    app.file_menu.as_mut().expect("browser").selected = index;
    assert!(
        !app.accept_file_menu_selection(),
        "opening a folder does not put a path in the prompt"
    );
    let inside = app.file_menu.as_ref().expect("the folder's own listing");
    assert_eq!(
        inside.current_dir.as_deref(),
        Some(std::path::Path::new("crates"))
    );
    let shown: Vec<&str> = inside.matches.iter().map(|e| e.display.as_str()).collect();
    assert!(
        shown.contains(&"crates/inner.rs"),
        "the folder's contents are listed: {shown:?}"
    );
    assert!(
        shown.contains(&codemason_app_core::app::BACK_TO_FUZZY),
        "inside a folder there is a way back to the tree: {shown:?}"
    );

    // Back to the tree: the browser closes its folder and searches again.
    let back = app
        .file_menu
        .as_ref()
        .expect("browser")
        .matches
        .iter()
        .position(|e| e.display == codemason_app_core::app::BACK_TO_FUZZY)
        .expect("the back row is listed");
    app.file_menu.as_mut().expect("browser").selected = back;
    assert!(!app.accept_file_menu_selection());
    let menu = app.file_menu.as_ref().expect("the tree's listing");
    assert_eq!(menu.current_dir, None, "the browser left the folder");
}

#[test]
fn test_typing_after_a_bare_at_searches_the_whole_tree() {
    // The root is not a folder being browsed: a query typed there fuzzy-matches
    // the project index, so a file two folders down is still found.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/temp");
    std::fs::create_dir_all(&root).expect("mkdir target/temp");
    let dir = tempfile::Builder::new()
        .prefix("mention-browser-search-")
        .tempdir_in(root)
        .expect("tempdir");
    std::fs::create_dir_all(dir.path().join("deep").join("nested")).expect("mkdir");
    std::fs::write(
        dir.path().join("deep").join("nested").join("buried.rs"),
        "fn main() {}\n",
    )
    .expect("write");

    let mut app = support::make_app();
    app.cwd = dir.path().display().to_string();
    app.cwd_path = dir.path().to_path_buf();

    // Open the browser first, then type: that is the order the user types in.
    app.session.input = "@".to_string();
    app.session.input_cursor = 1;
    app.update_file_menu();
    assert!(app.file_menu.is_some());

    app.session.input = "@buried".to_string();
    app.session.input_cursor = "@buried".chars().count();
    app.update_file_menu();
    let shown: Vec<&str> = app
        .file_menu
        .as_ref()
        .expect("the search finds the file")
        .matches
        .iter()
        .map(|e| e.display.as_str())
        .collect();
    assert!(
        shown.contains(&"deep/nested/buried.rs"),
        "a query at the root searches the whole tree: {shown:?}"
    );

    // The row is spelled with `/` on every OS. The project index keeps native
    // separators (the resolver joins it onto the working directory), so on
    // Windows this row used to read `deep\nested\buried.rs` while the browser's
    // own rows read `deep/nested/...`, and the mention written back into the
    // prompt carried the backslashes with it.
    let chosen = app
        .file_menu
        .as_ref()
        .expect("browser")
        .matches
        .iter()
        .position(|e| e.display == "deep/nested/buried.rs")
        .expect("the row is listed as a `/` path");
    app.file_menu.as_mut().expect("browser").selected = chosen;
    assert!(
        app.accept_file_menu_selection(),
        "choosing the file writes the mention"
    );
    assert_eq!(
        app.session.input, "@deep/nested/buried.rs",
        "the mention is spelled with `/`, matching the row"
    );
}

#[test]
fn test_backspace_to_a_bare_at_returns_to_the_browser() {
    // Clearing the query with Backspace goes back to the browser at the folder
    // it was showing, rather than leaving no menu at all.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/temp");
    std::fs::create_dir_all(&root).expect("mkdir target/temp");
    let dir = tempfile::Builder::new()
        .prefix("mention-browser-backspace-")
        .tempdir_in(root)
        .expect("tempdir");
    std::fs::write(dir.path().join("alpha.rs"), "fn main() {}\n").expect("write");

    let mut app = support::make_app();
    app.cwd = dir.path().display().to_string();
    app.cwd_path = dir.path().to_path_buf();

    app.session.input = "@alp".to_string();
    app.session.input_cursor = "@alp".chars().count();
    app.update_file_menu();
    assert!(app.file_menu.is_some());

    app.session.input = "@".to_string();
    app.session.input_cursor = 1;
    app.update_file_menu();
    let menu = app.file_menu.as_ref().expect("the browser is back");
    assert_eq!(menu.current_dir, None);
    assert!(
        menu.matches.iter().any(|e| e.display == "alpha.rs"),
        "the browser lists the project again"
    );
}

#[test]
fn test_a_bare_at_after_a_word_is_still_an_email_shaped_skip() {
    // `word@` is email-shaped, so it is not a mention: the browser must not
    // open for it, exactly as before.
    let mut app = support::make_app();
    app.session.input = "user@".to_string();
    app.session.input_cursor = "user@".chars().count();
    app.update_file_menu();
    assert!(
        app.file_menu.is_none(),
        "a `@` preceded by an alphanumeric is an email address, not a mention"
    );
}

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
fn test_an_empty_project_still_opens_the_browser_with_its_empty_state() {
    // An empty project - or one holding only hidden entries - has no rows to
    // list, but the browser must still open: it draws its empty state, and
    // `Ctrl+\` (which only acts while the picker is open) can reveal the hidden
    // files it is not showing. Closing here made a bare `@` open nothing, which
    // read as the picker being broken rather than the project being empty.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/temp");
    std::fs::create_dir_all(&root).expect("mkdir target/temp");
    let dir = tempfile::Builder::new()
        .prefix("mention-browser-empty-")
        .tempdir_in(root)
        .expect("tempdir");
    std::fs::write(dir.path().join(".hidden"), "hidden\n").expect("write hidden file");

    let mut app = support::make_app();
    app.cwd = dir.path().display().to_string();
    app.cwd_path = dir.path().to_path_buf();

    app.session.input = "@".to_string();
    app.session.input_cursor = 1;
    app.update_file_menu();

    let menu = app
        .file_menu
        .as_ref()
        .expect("the browser opens even with nothing visible to list");
    assert!(
        menu.matches.is_empty(),
        "the hidden file is not listed: {:?}",
        menu.matches.iter().map(|e| &e.display).collect::<Vec<_>>()
    );
    assert_eq!(menu.current_dir, None, "it is still the project root");

    // The hidden file becomes reachable through the picker's own toggle.
    app.file_menu_show_hidden = true;
    app.update_file_menu();
    let shown: Vec<&str> = app
        .file_menu
        .as_ref()
        .expect("still open")
        .matches
        .iter()
        .map(|e| e.display.as_str())
        .collect();
    assert!(
        shown.contains(&".hidden"),
        "the hidden file is revealed: {shown:?}"
    );
}

#[test]
fn test_a_vanished_folder_closes_the_browser_instead_of_listing_nothing() {
    // The other side of the rule above: a folder the browser was showing that
    // no longer exists has nothing to browse and no empty state worth drawing,
    // so the picker closes rather than presenting a root listing it is not
    // actually at.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/temp");
    std::fs::create_dir_all(&root).expect("mkdir target/temp");
    let dir = tempfile::Builder::new()
        .prefix("mention-browser-vanished-")
        .tempdir_in(root)
        .expect("tempdir");

    let mut app = support::make_app();
    app.cwd = dir.path().display().to_string();
    app.cwd_path = dir.path().to_path_buf();
    // A folder this browser believes it is inside, that does not exist.
    app.session.input = "@".to_string();
    app.session.input_cursor = 1;
    app.file_menu = Some(codemason_app_core::app::FileMenuState {
        matches: Vec::new(),
        selected: 0,
        scroll_offset: 0,
        query: String::new(),
        current_dir: Some(std::path::PathBuf::from("gone")),
    });
    app.update_file_menu();
    assert!(
        app.file_menu.is_none(),
        "a folder that is gone closes the picker"
    );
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
