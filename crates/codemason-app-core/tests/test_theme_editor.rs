//! Theme editor tests: opening, editing with a live preview, cancelling,
//! saving to the right file, save failures and resetting a built-in theme.

use codemason_app_core::app::App;
use codemason_app_core::input_event::{Key, KeyInput, Modifiers};
use codemason_app_core::status_text;
use codemason_app_core::theme_tokens::{
    Rgb, ThemeCatalog, ThemeSelection, save_theme, set_user_themes_dir_override,
};

mod support;

/// Points the user themes directory at a scratch directory under
/// `target/temp` while alive, holding the binary-wide env lock.
struct ScratchThemes {
    dir: tempfile::TempDir,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl ScratchThemes {
    fn scrub_themes() -> Self {
        let lock = crate::global_env_lock();
        let dir = crate::scratch_tempdir("theme-editor-");
        set_user_themes_dir_override(Some(dir.path().join("themes")));
        Self { dir, _lock: lock }
    }

    fn themes(&self) -> std::path::PathBuf {
        self.dir.path().join("themes")
    }
}

impl Drop for ScratchThemes {
    fn drop(&mut self) {
        set_user_themes_dir_override(None);
    }
}

/// An App on the built-in catalog, showing `nord`, whose cwd is the scratch
/// directory so no project theme directory is read.
fn make_app(scratch: &ScratchThemes) -> App {
    let mut app = support::make_app();
    app.themes = ThemeCatalog::builtin();
    app.theme = ThemeSelection::Named("nord".to_string());
    app.cwd_path = scratch.dir.path().to_path_buf();
    app
}

const RED: Rgb = Rgb(200, 10, 10);

#[test]
fn test_theme_editor_open_ignores_system_and_unknown() {
    let scratch = ScratchThemes::scrub_themes();
    let mut app = make_app(&scratch);
    app.open_theme_editor("system");
    assert!(app.theme_editor.is_none());
    app.open_theme_editor("no-such-theme");
    assert!(app.theme_editor.is_none());
    app.open_theme_editor("nord");
    let editor = app.theme_editor.as_ref().expect("editor open");
    assert_eq!(editor.name, "nord");
    assert!(editor.builtin);
    assert_eq!(editor.draft, *editor.original);
}

#[test]
fn test_theme_editor_set_colour_updates_draft_and_preview() {
    let scratch = ScratchThemes::scrub_themes();
    let mut app = make_app(&scratch);
    app.open_theme_editor("codemason-light");
    app.set_theme_colour("accent", RED);
    let editor = app.theme_editor.as_ref().expect("editor open");
    assert_eq!(editor.draft.accent, RED);
    // The window previews the theme being edited, not the selected one.
    let shown = app.active_theme_tokens(true);
    assert_eq!(shown.name, "codemason-light");
    assert_eq!(shown.accent, RED);
    // The catalog is untouched until the edit is saved.
    assert_ne!(
        app.themes.get("codemason-light").expect("theme").accent,
        RED
    );
}

#[test]
fn test_theme_editor_contrast_warnings_follow_the_draft() {
    let scratch = ScratchThemes::scrub_themes();
    let mut app = make_app(&scratch);
    app.open_theme_editor("codemason-light");
    assert_eq!(
        app.theme_editor.as_ref().expect("open").warnings,
        Vec::<String>::new()
    );
    let background = app.theme_editor.as_ref().expect("open").draft.bg.base;
    app.set_theme_colour("text.base", background);
    let warnings = &app.theme_editor.as_ref().expect("open").warnings;
    assert!(
        warnings.iter().any(|w| w.contains("text.base")),
        "{warnings:?}"
    );
}

#[test]
fn test_theme_editor_invalid_key_leaves_draft() {
    let scratch = ScratchThemes::scrub_themes();
    let mut app = make_app(&scratch);
    app.open_theme_editor("nord");
    let before = app.theme_editor.as_ref().expect("open").draft.clone();
    app.set_theme_colour("text.nope", RED);
    assert_eq!(app.theme_editor.as_ref().expect("open").draft, before);
}

#[test]
fn test_theme_editor_cancel_restores() {
    let scratch = ScratchThemes::scrub_themes();
    let mut app = make_app(&scratch);
    app.open_theme_editor("nord");
    app.set_theme_colour("accent", RED);
    app.cancel_theme_edit();
    assert!(app.theme_editor.is_none());
    assert_ne!(app.themes.get("nord").expect("nord").accent, RED);
    assert!(!scratch.themes().join("nord.json").exists());
}

#[test]
fn test_theme_editor_save_writes_and_reloads() {
    let scratch = ScratchThemes::scrub_themes();
    let mut app = make_app(&scratch);
    app.open_theme_editor("nord");
    app.set_theme_colour("accent", RED);
    app.save_theme_edit();
    assert!(app.theme_editor.is_none());
    let file = scratch.themes().join("nord.json");
    assert!(file.is_file(), "the themes directory is created");
    assert_eq!(app.themes.get("nord").expect("nord").accent, RED);
    assert_eq!(app.themes.source("nord"), Some(file.as_path()));

    let mut fresh = ThemeCatalog::builtin();
    fresh.load_dir(&scratch.themes());
    assert_eq!(fresh.get("nord").expect("nord").accent, RED);
}

#[test]
fn test_theme_editor_save_goes_back_to_the_source_file() {
    let scratch = ScratchThemes::scrub_themes();
    let mut app = make_app(&scratch);
    let project = scratch.dir.path().join("project-themes");
    let mut theme = (*app.themes.get("nord").expect("nord")).clone();
    theme.name = "mine".to_string();
    let source = project.join("my-file.json");
    save_theme(&theme, &source).expect("save");
    app.themes.load_dir(&project);

    app.open_theme_editor("mine");
    assert!(!app.theme_editor.as_ref().expect("open").builtin);
    app.set_theme_colour("accent", RED);
    app.save_theme_edit();

    let mut reread = ThemeCatalog::builtin();
    reread.load_dir(&project);
    assert_eq!(reread.get("mine").expect("mine").accent, RED);
    assert!(!scratch.themes().join("mine.json").exists());
}

#[test]
fn test_theme_editor_save_failure_keeps_editor() {
    let scratch = ScratchThemes::scrub_themes();
    let mut app = make_app(&scratch);
    // The themes directory path is taken by a file, so the save must fail.
    std::fs::write(scratch.themes(), "not a directory").expect("write");
    app.open_theme_editor("nord");
    app.set_theme_colour("accent", RED);
    app.save_theme_edit();
    let editor = app.theme_editor.as_ref().expect("editor stays open");
    assert_eq!(editor.draft.accent, RED);
    assert!(
        app.status.starts_with(status_text::THEME_EDIT_NOT_SAVED),
        "{}",
        app.status
    );
    assert_ne!(app.themes.get("nord").expect("nord").accent, RED);
}

#[test]
fn test_theme_editor_reset_restores_builtin_and_deletes_file() {
    let scratch = ScratchThemes::scrub_themes();
    let mut app = make_app(&scratch);
    app.open_theme_editor("nord");
    app.set_theme_colour("accent", RED);
    app.save_theme_edit();
    let file = scratch.themes().join("nord.json");
    assert!(file.is_file());

    app.open_theme_editor("nord");
    let status_before = app.status.clone();
    app.reset_theme_to_default();
    assert!(app.theme_editor.is_none());
    assert!(!file.exists());
    assert_eq!(
        app.status, status_before,
        "a successful reset announces nothing"
    );
    assert_eq!(
        *app.themes.get("nord").expect("nord"),
        *ThemeCatalog::builtin().get("nord").expect("nord")
    );
    assert!(app.themes.source("nord").is_none());
}

#[test]
fn test_theme_editor_reset_ignores_user_theme() {
    let scratch = ScratchThemes::scrub_themes();
    let mut app = make_app(&scratch);
    let mut theme = (*app.themes.get("nord").expect("nord")).clone();
    theme.name = "mine".to_string();
    let source = scratch.themes().join("mine.json");
    save_theme(&theme, &source).expect("save");
    app.themes.load_dir(&scratch.themes());

    app.open_theme_editor("mine");
    app.reset_theme_to_default();
    assert!(source.is_file(), "a user theme has no default to reset to");
    assert!(app.theme_editor.is_some());
}

#[tokio::test]
async fn test_theme_editor_esc_cancels() {
    let scratch = ScratchThemes::scrub_themes();
    let mut app = make_app(&scratch);
    app.open_theme_picker();
    app.open_theme_editor("nord");
    let _ = app
        .handle_key(KeyInput {
            key: Key::Esc,
            mods: Modifiers::default(),
        })
        .await;
    assert!(app.theme_editor.is_none());
    assert!(app.theme_picker.is_some(), "Esc closes only the editor");
}

#[test]
fn test_theme_editor_close_returns_preview_to_selection() {
    let scratch = ScratchThemes::scrub_themes();
    let mut app = make_app(&scratch);
    app.open_theme_editor("codemason-light");
    assert_eq!(app.active_theme_tokens(true).name, "codemason-light");
    app.cancel_theme_edit();
    assert_eq!(app.active_theme_tokens(true).name, "nord");
}

#[test]
fn test_theme_editor_reset_reports_a_remaining_override() {
    let scratch = ScratchThemes::scrub_themes();
    let mut app = make_app(&scratch);
    // Two user files define `nord`; resetting deletes the one in use and
    // the other still replaces the built-in theme.
    let mut theme = (*app.themes.get("nord").expect("nord")).clone();
    theme.accent = RED;
    save_theme(&theme, &scratch.themes().join("a-nord.json")).expect("save");
    save_theme(&theme, &scratch.themes().join("b-nord.json")).expect("save");
    app.themes.load_dir(&scratch.themes());

    app.open_theme_editor("nord");
    app.reset_theme_to_default();
    assert!(!scratch.themes().join("b-nord.json").exists());
    assert_eq!(
        app.status,
        status_text::theme_still_replaced("nord", &scratch.themes().join("a-nord.json"))
    );

    // The user removes the other file and presses reset again: nothing
    // replaces the theme now, so the warning above is cleared rather than
    // left naming a file that no longer exists.
    std::fs::remove_file(scratch.themes().join("a-nord.json")).expect("remove");
    app.open_theme_editor("nord");
    app.reset_theme_to_default();
    assert_eq!(
        app.status,
        status_text::READY,
        "a reset with nothing left to report clears the earlier one: {}",
        app.status
    );
}

#[tokio::test]
async fn test_theme_editor_esc_with_unsaved_edits_asks_first() {
    let scratch = ScratchThemes::scrub_themes();
    let mut app = make_app(&scratch);
    app.open_theme_editor("nord");
    app.set_theme_colour("accent", RED);
    let esc = KeyInput {
        key: Key::Esc,
        mods: Modifiers::default(),
    };
    let _ = app.handle_key(esc).await;
    let editor = app.theme_editor.as_ref().expect("first Esc keeps the edit");
    assert_eq!(editor.draft.accent, RED);
    assert_eq!(app.status, status_text::THEME_EDIT_UNSAVED);
    let _ = app.handle_key(esc).await;
    assert!(app.theme_editor.is_none(), "second Esc discards");
}

#[test]
fn test_theme_editor_locks_the_input_without_the_picker() {
    let scratch = ScratchThemes::scrub_themes();
    let mut app = make_app(&scratch);
    assert!(app.theme_picker.is_none());
    app.open_theme_editor("nord");
    assert!(app.is_input_locked(), "the editor is a modal on its own");
    app.cancel_theme_edit();
    assert!(!app.is_input_locked());
}

/// Asserts that resetting `nord` leaves a project's copy in place and reports
/// why.
///
/// A plain project theme file is the `false` arm; a project symlink into the
/// user's folder is the `#[cfg(unix)]` caller's `true` arm, which also proves
/// resetting never follows a link out of the project tree.
fn assert_reset_refused_for_project_theme(scratch: &ScratchThemes, symlink: bool) {
    let mut app = make_app(scratch);
    let mut theme = (*app.themes.get("nord").expect("nord")).clone();
    theme.accent = RED;
    let user_copy = scratch.themes().join("nord.json");
    save_theme(&theme, &user_copy).expect("save");
    let project = scratch.dir.path().join(".codemason").join("themes");
    std::fs::create_dir_all(&project).expect("project dir");
    let source = project.join("nord.json");
    if symlink {
        #[cfg(unix)]
        std::os::unix::fs::symlink(&user_copy, &source).expect("symlink");
    } else {
        save_theme(&theme, &source).expect("save");
    }
    app.themes.load_dir(&project);
    assert_eq!(app.themes.source("nord"), Some(source.as_path()));

    app.open_theme_editor("nord");
    app.reset_theme_to_default();
    assert!(
        source.symlink_metadata().is_ok(),
        "a project theme file is never deleted"
    );
    assert!(user_copy.is_file());
    assert!(app.theme_editor.is_some());
    assert!(
        app.status.starts_with(status_text::THEME_EDIT_NOT_RESET),
        "{}",
        app.status
    );
}

#[test]
fn test_theme_editor_reset_never_deletes_a_project_theme_file() {
    let scratch = ScratchThemes::scrub_themes();
    assert_reset_refused_for_project_theme(&scratch, false);
}

#[cfg(unix)]
#[test]
fn test_theme_editor_reset_keeps_a_project_symlink_into_the_user_dir() {
    let scratch = ScratchThemes::scrub_themes();
    assert_reset_refused_for_project_theme(&scratch, true);
}

// ---------------------------------------------------------------------------
// A failed save's warning is cleared by the retry that saves
// ---------------------------------------------------------------------------

/// A `[warn]` line never expires (see `App::arm_status_expiry`), so the save
/// that finally succeeds must clear the warning the failed attempt left - the
/// edit is on disk, and the line would otherwise describe it as unsaved for
/// the rest of the window's life.
#[test]
fn test_theme_editor_successful_save_clears_the_save_warning() {
    let scratch = ScratchThemes::scrub_themes();
    let mut app = make_app(&scratch);
    // The themes directory path is taken by a file, so the save must fail.
    std::fs::write(scratch.themes(), "not a directory").expect("write");
    app.open_theme_editor("nord");
    app.set_theme_colour("accent", RED);
    app.save_theme_edit();
    assert!(
        app.status.starts_with(status_text::THEME_EDIT_NOT_SAVED),
        "{}",
        app.status
    );

    // The destination becomes usable again and the same edit is saved.
    std::fs::remove_file(scratch.themes()).expect("clear the obstruction");
    app.save_theme_edit();
    assert!(app.theme_editor.is_none(), "the retry closes the editor");
    assert!(scratch.themes().join("nord.json").is_file());
    assert_eq!(
        app.status,
        status_text::READY,
        "the saved retry clears the warning the failed one set: {}",
        app.status
    );
}

/// A save that succeeds clears only the warning it owns: a status line that
/// some other action wrote in the meantime is left as it is.
#[test]
fn test_theme_editor_successful_save_leaves_an_unrelated_status_alone() {
    let scratch = ScratchThemes::scrub_themes();
    let mut app = make_app(&scratch);
    std::fs::write(scratch.themes(), "not a directory").expect("write");
    app.open_theme_editor("nord");
    app.set_theme_colour("accent", RED);
    app.save_theme_edit();
    assert!(
        app.status.starts_with(status_text::THEME_EDIT_NOT_SAVED),
        "{}",
        app.status
    );

    std::fs::remove_file(scratch.themes()).expect("clear the obstruction");
    app.status = "codeindex: indexing".to_string();
    app.save_theme_edit();
    assert_eq!(
        app.status, "codeindex: indexing",
        "a save clears only its own warning: {}",
        app.status
    );
}

/// The Esc prompt that asks for a second press describes an editor that is
/// about to close, so closing it - by that second Esc - clears the prompt.
#[tokio::test]
async fn test_theme_editor_esc_prompt_is_cleared_by_the_close() {
    let scratch = ScratchThemes::scrub_themes();
    let mut app = make_app(&scratch);
    app.open_theme_editor("nord");
    app.set_theme_colour("accent", RED);
    let esc = KeyInput {
        key: Key::Esc,
        mods: Modifiers::default(),
    };
    let _ = app.handle_key(esc).await;
    assert_eq!(app.status, status_text::THEME_EDIT_UNSAVED);
    let _ = app.handle_key(esc).await;
    assert!(app.theme_editor.is_none());
    assert_eq!(
        app.status,
        status_text::READY,
        "the prompt goes with the editor it describes: {}",
        app.status
    );
}

/// The Esc prompt is also cleared by the save that keeps the edit, because
/// the state it warned about - unsaved edits - no longer holds.
#[test]
fn test_theme_editor_save_clears_the_esc_prompt() {
    let scratch = ScratchThemes::scrub_themes();
    let mut app = make_app(&scratch);
    app.open_theme_editor("nord");
    app.set_theme_colour("accent", RED);
    app.escape_theme_edit();
    assert_eq!(app.status, status_text::THEME_EDIT_UNSAVED);
    app.save_theme_edit();
    assert!(app.theme_editor.is_none());
    assert_eq!(
        app.status,
        status_text::READY,
        "the saved edit clears the unsaved-edits prompt: {}",
        app.status
    );
}

/// A reset that could not delete the user's copy leaves a `[warn]` behind;
/// the retry, once the file can be deleted, clears it - the built-in theme is
/// back, so nothing the warning says is true any more.
#[cfg(unix)]
#[test]
fn test_theme_editor_successful_reset_clears_the_reset_warning() {
    use std::os::unix::fs::PermissionsExt;

    if !crate::permission_bits_enforced() {
        return;
    }
    let scratch = ScratchThemes::scrub_themes();
    let mut app = make_app(&scratch);
    let mut theme = (*app.themes.get("nord").expect("nord")).clone();
    theme.accent = RED;
    let user_copy = scratch.themes().join("nord.json");
    save_theme(&theme, &user_copy).expect("save");
    app.themes.load_dir(&scratch.themes());
    assert_eq!(app.themes.source("nord"), Some(user_copy.as_path()));

    // The themes directory is read-only, so the delete fails and the warning
    // says why.
    std::fs::set_permissions(scratch.themes(), std::fs::Permissions::from_mode(0o555))
        .expect("make the themes directory read-only");
    app.open_theme_editor("nord");
    app.reset_theme_to_default();
    assert!(
        app.status.starts_with(status_text::THEME_EDIT_NOT_RESET),
        "{}",
        app.status
    );
    assert!(
        app.theme_editor.is_some(),
        "the refused reset keeps the editor"
    );

    // The retry, once the file can be deleted, resets and clears the warning.
    std::fs::set_permissions(scratch.themes(), std::fs::Permissions::from_mode(0o755))
        .expect("restore the themes directory");
    app.reset_theme_to_default();
    assert!(app.theme_editor.is_none());
    assert!(!user_copy.exists());
    assert_eq!(
        app.status,
        status_text::READY,
        "the reset that succeeded clears the warning the failed one set: {}",
        app.status
    );
}
/// A reset refused because a *project* file replaces the theme is judged
/// against the catalog the editor was opened on, so the retry after the user
/// removes that file must re-read the catalog rather than refuse again from a
/// stale snapshot - its `[warn]` never expires, so a stale refusal would stay
/// on screen for good.
#[test]
fn test_theme_editor_reset_retry_rereads_the_catalog_after_a_project_file_goes() {
    let scratch = ScratchThemes::scrub_themes();
    let mut app = make_app(&scratch);
    let mut theme = (*app.themes.get("nord").expect("nord")).clone();
    theme.accent = RED;
    let project = scratch.dir.path().join(".codemason").join("themes");
    std::fs::create_dir_all(&project).expect("project dir");
    let source = project.join("nord.json");
    save_theme(&theme, &source).expect("save");
    app.themes.load_dir(&project);
    assert_eq!(app.themes.source("nord"), Some(source.as_path()));

    app.open_theme_editor("nord");
    app.reset_theme_to_default();
    assert!(
        app.status.starts_with(status_text::THEME_EDIT_NOT_RESET),
        "{}",
        app.status
    );
    assert!(
        app.theme_editor.is_some(),
        "the refused reset keeps the editor"
    );

    // The user removes the project file the refusal named; the catalog the
    // editor cached still names it.
    std::fs::remove_file(&source).expect("remove the project theme");

    app.reset_theme_to_default();
    assert!(
        app.theme_editor.is_none(),
        "the reset now has nothing to refuse"
    );
    assert_eq!(
        app.status,
        status_text::READY,
        "the retry that succeeded clears the stale refusal: {}",
        app.status
    );
}
