//! The `Rename session` dialog (`codemason_app_core::rename_dialog`).
//!
//! The session row's menu `Rename` and the sidebar's `F2` both ask for the
//! name here and save it through `App::rename_session_by_id`, rather than
//! typing `/session rename ...` into the prompt.

use codemason_app_core::app::App;
use codemason_app_core::input_event::{Key, KeyInput, Modifiers};
use codemason_app_core::rename_dialog;
use codemason_app_core::session_menu::{MenuAction, MenuTarget};

#[path = "support/mod.rs"]
mod support;

/// A key press of `key` with no modifiers.
fn key(key: Key) -> KeyInput {
    KeyInput {
        key,
        mods: Modifiers::NONE,
    }
}

/// Handles a key press through the App's own router, as a frontend does.
async fn press(app: &mut App, key: KeyInput) {
    app.handle_key(key).await;
}

/// An app with the sidebar on and two sessions: `(app, a, b)`, `b` focused.
async fn app_with_sidebar() -> (App, String, String) {
    let mut app = support::make_app();
    app.sidebar.visible = true;
    app.execute_slash_command("/session list").await;
    let a = app.session.session_id.clone().expect("session A");
    std::thread::sleep(std::time::Duration::from_millis(5));
    app.execute_slash_command("/session new").await;
    let b = app.session.session_id.clone().expect("session B");
    (app, a, b)
}

/// Puts the sidebar's cursor on session `id`'s row.
fn put_cursor_on(app: &mut App, id: &str) {
    codemason_app_core::sessions_sidebar_state::refresh_if_dirty(app);
    let index = codemason_app_core::sessions_sidebar_state::build_rows(app)
        .iter()
        .position(|row| {
            matches!(
                row,
                codemason_app_core::sessions_sidebar_state::SidebarRow::Session { id: sid, .. }
                    if sid == id
            )
        })
        .expect("session row");
    app.sidebar.focused = true;
    app.sidebar.cursor = index;
}

#[tokio::test]
async fn test_rename_dialog_saves_the_typed_name() {
    let (mut app, _a, b) = app_with_sidebar().await;
    app.storage.update_session(&b, "Old name").expect("title");

    rename_dialog::open(&mut app, &b).expect("open");
    assert_eq!(
        app.sidebar.rename.as_ref().map(|d| d.name.text()),
        Some("Old name"),
        "the field starts on the current title"
    );
    // The title is selected, so typing replaces it.
    for c in "Fix the parser".chars() {
        press(&mut app, key(Key::Char(c))).await;
    }
    press(&mut app, key(Key::Enter)).await;

    assert!(app.sidebar.rename.is_none(), "the dialog closed");
    let row = app.storage.get_session(&b).expect("get").expect("row");
    assert_eq!(row.title, "Fix the parser");
    assert!(app.sidebar.dirty, "the sidebar re-reads the title");
}

#[tokio::test]
async fn test_rename_dialog_cancel_changes_nothing() {
    let (mut app, _a, b) = app_with_sidebar().await;
    app.storage.update_session(&b, "Keep me").expect("title");

    rename_dialog::open(&mut app, &b).expect("open");
    for c in "other".chars() {
        press(&mut app, key(Key::Char(c))).await;
    }
    press(&mut app, key(Key::Esc)).await;

    assert!(app.sidebar.rename.is_none(), "the dialog closed");
    let row = app.storage.get_session(&b).expect("get").expect("row");
    assert_eq!(row.title, "Keep me");
}

#[tokio::test]
async fn test_rename_dialog_refuses_a_blank_name_and_stays_open() {
    let (mut app, _a, b) = app_with_sidebar().await;
    app.storage.update_session(&b, "Named").expect("title");

    rename_dialog::open(&mut app, &b).expect("open");
    // Select-all is already in place: one Backspace clears the field.
    press(&mut app, key(Key::Backspace)).await;
    press(&mut app, key(Key::Enter)).await;

    let dialog = app.sidebar.rename.as_ref().expect("still open");
    assert!(
        dialog.error.is_some(),
        "the dialog says why it did not save"
    );
    let row = app.storage.get_session(&b).expect("get").expect("row");
    assert_eq!(row.title, "Named", "the title is unchanged");
}

#[tokio::test]
async fn test_rename_dialog_typing_does_not_reach_the_prompt() {
    let (mut app, _a, b) = app_with_sidebar().await;
    app.session.input = "a draft prompt".to_string();

    rename_dialog::open(&mut app, &b).expect("open");
    for c in "xyz".chars() {
        press(&mut app, key(Key::Char(c))).await;
    }

    assert_eq!(
        app.session.input, "a draft prompt",
        "the prompt is untouched"
    );
    let dialog = app.sidebar.rename.as_ref().expect("still open");
    assert!(
        dialog.name.text().ends_with("xyz"),
        "{}",
        dialog.name.text()
    );
}

#[tokio::test]
async fn test_rename_dialog_paste_fills_the_field() {
    let (mut app, _a, b) = app_with_sidebar().await;
    app.session.input = "a draft prompt".to_string();

    rename_dialog::open(&mut app, &b).expect("open");
    app.handle_paste_text("pasted name");

    let dialog = app.sidebar.rename.as_ref().expect("still open");
    assert!(dialog.name.text().contains("pasted name"));
    assert_eq!(
        app.session.input, "a draft prompt",
        "the prompt is untouched"
    );
}

#[tokio::test]
async fn test_session_menu_rename_opens_the_dialog_not_a_prefill() {
    let (mut app, a, _b) = app_with_sidebar().await;
    app.storage.update_session(&a, "Before").expect("title");
    put_cursor_on(&mut app, &a);
    press(&mut app, key(Key::Char('m'))).await;
    let menu = app.sidebar.menu.as_ref().expect("menu open");
    assert_eq!(menu.target, MenuTarget::Session(a.clone()));
    assert!(
        menu.items.iter().any(|i| i.action == MenuAction::Rename),
        "the menu offers Rename"
    );
    press(&mut app, key(Key::Char('r'))).await;

    assert!(app.sidebar.menu.is_none(), "the menu closed");
    assert_eq!(app.session.input, "", "nothing is typed into the prompt");
    let dialog = app.sidebar.rename.as_ref().expect("the dialog is open");
    assert_eq!(dialog.session_id, a);
    assert_eq!(dialog.name.text(), "Before");
}

#[tokio::test]
async fn test_sidebar_f2_opens_the_dialog() {
    let (mut app, a, _b) = app_with_sidebar().await;
    app.storage.update_session(&a, "Before").expect("title");
    put_cursor_on(&mut app, &a);

    press(&mut app, key(Key::F(2))).await;

    assert!(app.sidebar.rename.is_some(), "the dialog is open");
    assert_eq!(app.session.input, "", "nothing is typed into the prompt");
    assert!(!app.sidebar.focused, "focus leaves the sidebar");
}
