//! Regression tests for non-ASCII editing in the GitLab setup dialog (AG-01).
//!
//! The dialog's carets (then `url_cursor` / `token_cursor`) are char indices (the paste path
//! in `app/models.rs` treats them so), but the key handler used them as byte
//! indices: typing a two-byte char then `a` panicked in `String::insert`. These tests drive
//! the real `handle_key` dispatch.

mod support;

use crate::term_events::handle_key;
use crate::term_events::{KeyCode, KeyEvent, KeyModifiers};
use codemason_app_core::app::{App, ProviderSetupStep};
use codemason_app_core::input_field::InputField;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn gitlab_setup(active: u8) -> ProviderSetupStep {
    ProviderSetupStep::GitLabSetup {
        url: InputField::new(),
        token: InputField::new(),
        active_field: active,
        error: None,
    }
}

/// A `GitLabSetup` step whose active field holds `text`, the caret at `caret`,
/// and the selection `selection` - an anchor and a caret, which a right-to-left
/// drag leaves in descending order.
fn gitlab_setup_selecting(
    active: u8,
    text: &str,
    caret: usize,
    selection: Option<(usize, usize)>,
) -> ProviderSetupStep {
    let mut field = InputField::new();
    field.set_text(text, caret);
    if let Some((anchor, caret)) = selection {
        field.set_selection(anchor, caret);
    }
    match active {
        0 => ProviderSetupStep::GitLabSetup {
            url: field,
            token: InputField::new(),
            active_field: 0,
            error: None,
        },
        _ => ProviderSetupStep::GitLabSetup {
            url: InputField::new(),
            token: field,
            active_field: 1,
            error: None,
        },
    }
}

/// Return `(input, cursor)` of the active field.
fn field(app: &App) -> (String, usize) {
    match app.provider_setup.as_ref().expect("setup") {
        ProviderSetupStep::GitLabSetup {
            url,
            token,
            active_field,
            ..
        } => {
            if *active_field == 0 {
                (url.text().to_string(), url.cursor())
            } else {
                (token.text().to_string(), token.cursor())
            }
        }
        other => panic!("expected GitLabSetup, got {other:?}"),
    }
}

async fn press(app: &mut App, code: KeyCode) {
    assert!(handle_key(app, key(code)).await.is_none());
}

async fn edit_non_ascii(active: u8) {
    let mut app = support::make_app();
    app.provider_setup = Some(gitlab_setup(active));
    press(&mut app, KeyCode::Char('\u{e9}')).await;
    press(&mut app, KeyCode::Char('a')).await;
    assert_eq!(field(&app), ("\u{e9}a".to_string(), 2));
    press(&mut app, KeyCode::Left).await;
    press(&mut app, KeyCode::Char('\u{fc}')).await;
    assert_eq!(field(&app), ("\u{e9}\u{fc}a".to_string(), 2));
    press(&mut app, KeyCode::Backspace).await;
    assert_eq!(field(&app), ("\u{e9}a".to_string(), 1));
    press(&mut app, KeyCode::End).await;
    assert_eq!(field(&app), ("\u{e9}a".to_string(), 2));
    press(&mut app, KeyCode::Right).await;
    assert_eq!(
        field(&app),
        ("\u{e9}a".to_string(), 2),
        "Right stops at end"
    );
    press(&mut app, KeyCode::Backspace).await;
    press(&mut app, KeyCode::Backspace).await;
    assert_eq!(field(&app), (String::new(), 0));
}

#[tokio::test]
async fn test_gitlab_setup_url_field_edits_non_ascii_by_char() {
    // Boxed: the App's future is large (clippy::large_futures).
    Box::pin(edit_non_ascii(0)).await;
}

#[tokio::test]
async fn test_gitlab_setup_token_field_edits_non_ascii_by_char() {
    Box::pin(edit_non_ascii(1)).await;
}

/// A right-to-left drag leaves the anchor *above* the caret, so the stored pair
/// is in descending order. Typing over it must replace exactly the selected
/// characters - it used to hand `String::replace_range` a reversed range, which
/// panics.
#[tokio::test]
async fn test_gitlab_setup_typing_over_a_reversed_selection_replaces_it() {
    for active in [0, 1] {
        let mut app = support::make_app();
        // `hello` with `ell` selected backwards: anchor 4 (the second `l`),
        // caret 1 (the `e`).
        app.provider_setup = Some(gitlab_setup_selecting(active, "hello", 1, Some((4, 1))));
        press(&mut app, KeyCode::Char('x')).await;
        assert_eq!(
            field(&app),
            ("hxo".to_string(), 2),
            "field {active}: the reversed selection was replaced, not reversed to a panic"
        );
    }
}

/// The forward selection must still work, so ordering the ends fixed one
/// direction without breaking the other.
#[tokio::test]
async fn test_gitlab_setup_typing_over_a_forward_selection_replaces_it() {
    for active in [0, 1] {
        let mut app = support::make_app();
        app.provider_setup = Some(gitlab_setup_selecting(active, "hello", 4, Some((1, 4))));
        press(&mut app, KeyCode::Char('x')).await;
        assert_eq!(
            field(&app),
            ("hxo".to_string(), 2),
            "field {active}: the forward selection was replaced"
        );
    }
}

/// `Backspace` and `Delete` remove a selection before the character beside it,
/// and go through the same ordering.
#[tokio::test]
async fn test_gitlab_setup_delete_keys_remove_a_reversed_selection() {
    for code in [KeyCode::Backspace, KeyCode::Delete] {
        let mut app = support::make_app();
        app.provider_setup = Some(gitlab_setup_selecting(0, "hello", 1, Some((4, 1))));
        press(&mut app, code).await;
        assert_eq!(
            field(&app),
            ("ho".to_string(), 1),
            "{code:?}: the reversed selection was removed and nothing else"
        );
    }
}

/// The dialog's paste path repeats the same ordering
/// (`App::paste_text_into_provider_setup`), so a paste over a reversed selection
/// replaces it rather than panicking.
#[tokio::test]
async fn test_gitlab_setup_paste_over_a_reversed_selection_replaces_it() {
    for active in [0, 1] {
        let mut app = support::make_app();
        app.provider_setup = Some(gitlab_setup_selecting(active, "hello", 1, Some((4, 1))));
        app.paste_text_into_provider_setup("xyz");
        assert_eq!(
            field(&app),
            ("hxyzo".to_string(), 4),
            "field {active}: the paste replaced the reversed selection"
        );
    }
}

/// A paste that is empty once its carriage returns are stripped still replaces
/// the selection with nothing, as it did before the fields were `InputField`s
/// (`InputField::insert_str` alone does nothing for empty text).
#[tokio::test]
async fn test_gitlab_setup_empty_paste_removes_the_selection() {
    for active in [0, 1] {
        let mut app = support::make_app();
        app.provider_setup = Some(gitlab_setup_selecting(active, "hello", 1, Some((4, 1))));
        app.paste_text_into_provider_setup("\r");
        assert_eq!(
            field(&app),
            ("ho".to_string(), 1),
            "field {active}: the empty paste removed the selection"
        );
    }
}

/// A click moves the caret and drops the selection, so the next keystroke
/// inserts at the click instead of replacing the stale range (deep-refactor
/// audit 2026-12-05, AC-01: Ctrl+A, click, type replaced the whole field).
async fn click_then_type(active: u8) {
    let mut app = support::make_app();
    app.provider_setup = Some(gitlab_setup_selecting(active, "abcdef", 6, Some((0, 6))));
    app.provider_setup_set_caret(active, 2);
    press(&mut app, KeyCode::Char('x')).await;
    assert_eq!(field(&app), ("abxcdef".to_string(), 3));
}

#[tokio::test]
async fn test_gitlab_setup_url_click_drops_the_selection() {
    Box::pin(click_then_type(0)).await;
}

#[tokio::test]
async fn test_gitlab_setup_token_click_drops_the_selection() {
    Box::pin(click_then_type(1)).await;
}
