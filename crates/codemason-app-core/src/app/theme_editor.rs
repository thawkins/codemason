//! The theme editor: edit a theme's colours with a live preview, then save
//! the edit as a theme file or reset a built-in theme to its default.
//!
//! The editor's state is [`ThemeEditorState`](crate::app::ThemeEditorState)
//! on the App; frontends draw it and call these methods. Saving writes the
//! theme back to the file it was loaded from, or, for a built-in theme, to
//! [`user_themes_dir`](crate::theme_tokens::user_themes_dir), where a file of
//! the same name replaces the built-in theme at the next start.
//!
//! Dependencies: [`crate::theme_tokens`] (theme files and the catalog).

use std::sync::Arc;

use crate::app::{App, ThemeEditorState};
use crate::theme_tokens::{Rgb, ThemeTokens, save_theme, theme_file_name, user_themes_dir};

/// The status line when the edited theme could not be written.
///
/// A `[warn]` line never expires, so the save that finally succeeds clears
/// this exact message again ([`App::clear_resolved_status`]).
const EDIT_NOT_SAVED: &str = "[warn] theme not saved: ";

/// The status line when a built-in theme could not be reset.
///
/// Cleared by the reset that finally succeeds, like [`EDIT_NOT_SAVED`].
const EDIT_NOT_RESET: &str = "[warn] theme not reset: ";

/// The status line when the reset deleted the file but another one still
/// replaces the theme.
///
/// Cleared by the reset that finally leaves nothing replacing it - the user
/// removes the second file and presses reset again - like [`EDIT_NOT_RESET`].
const EDIT_STILL_REPLACED: &str = "[warn] theme reset: ";

/// The status line asking for a second Esc to discard unsaved edits.
///
/// Not a warning, but it describes an editor that is now open with edits, so
/// the save that closes the editor clears it as well.
const EDIT_UNSAVED: &str = "unsaved theme edits: press Esc again to discard them";

impl App {
    /// Opens the theme editor on the catalog theme called `name`.
    ///
    /// Does nothing for `system` or a name the catalog does not have.
    pub fn open_theme_editor(&mut self, name: &str) {
        let Some(theme) = self.themes.get(name) else {
            return;
        };
        self.theme_editor = Some(ThemeEditorState {
            name: theme.name.clone(),
            draft: (*theme).clone(),
            warnings: theme.contrast_failures(),
            builtin: self.themes.is_builtin(&theme.name),
            discard_armed: false,
            original: theme,
        });
    }

    /// Sets the colour at `key` (see [`ThemeTokens::colours`]) in the edited
    /// theme and recomputes its contrast warnings. An unknown key changes
    /// nothing.
    pub fn set_theme_colour(&mut self, key: &str, value: Rgb) {
        let Some(editor) = self.theme_editor.as_mut() else {
            return;
        };
        if editor.draft.set_colour(key, value) {
            editor.warnings = editor.draft.contrast_failures();
            editor.discard_armed = false;
        }
    }

    /// Closes the theme editor, dropping the edit.
    pub fn cancel_theme_edit(&mut self) {
        self.theme_editor = None;
    }

    /// Serves Esc in the theme editor: closes it when nothing was edited;
    /// with unsaved edits the first Esc only warns in the status line and the
    /// next one discards them. (Esc also reaches the editor when the user
    /// only meant to leave a hex field or close the colour picker.)
    ///
    /// Closing the editor clears the prompt the previous Esc set, and a save
    /// does too (see [`Self::save_theme_edit`]).
    pub fn escape_theme_edit(&mut self) {
        let Some(editor) = self.theme_editor.as_mut() else {
            return;
        };
        if editor.draft == *editor.original || editor.discard_armed {
            self.cancel_theme_edit();
            self.clear_resolved_status(EDIT_UNSAVED);
        } else {
            editor.discard_armed = true;
            self.status = EDIT_UNSAVED.to_string();
        }
    }

    /// Saves the edited theme and closes the editor.
    ///
    /// The theme goes back to the file it was loaded from; a built-in theme
    /// no file replaces goes to the user themes directory. On failure the
    /// editor stays open with the edit, and the status line says why - and a
    /// retry that then succeeds clears that warning, because it would
    /// otherwise stay on screen for good.
    pub fn save_theme_edit(&mut self) {
        let Some(editor) = self.theme_editor.as_ref() else {
            return;
        };
        let name = editor.name.clone();
        let target = self
            .themes
            .source(&name)
            .map(std::path::Path::to_path_buf)
            .or_else(|| user_themes_dir().map(|dir| dir.join(theme_file_name(&name))));
        let Some(target) = target else {
            self.status = format!("{EDIT_NOT_SAVED}no config directory");
            return;
        };
        let draft = editor.draft.clone();
        match save_theme(&draft, &target) {
            Ok(()) => {
                self.themes.insert_from(draft, target);
                self.theme_editor = None;
                // Both the failed attempt's warning and the Esc prompt name a
                // state that no longer holds: the edit is on disk.
                self.clear_resolved_status(EDIT_NOT_SAVED);
                self.clear_resolved_status(EDIT_UNSAVED);
            }
            Err(err) => {
                tracing::warn!(theme = %name, error = %err, "failed to save the theme");
                self.status = format!("{EDIT_NOT_SAVED}{err}");
            }
        }
    }

    /// Resets the edited built-in theme to its default: deletes the file that
    /// replaces it, reloads the catalog and closes the editor.
    ///
    /// Does nothing for a theme that is not built in. Only a file in the user
    /// themes directory is deleted: a theme replaced from anywhere else (a
    /// project's `.codemason/themes/`) is not reset, and the editor stays
    /// open. A file that cannot be deleted leaves the editor open too, and
    /// the status line says why. When another file still replaces the theme
    /// after the reload, the status line names it; when nothing does, a
    /// warning left by an earlier failed reset (or by the Esc prompt) is
    /// cleared, because the theme is now the built-in one they described.
    ///
    /// The catalog is re-read before the reset is judged, because every
    /// refusal below is a statement about what replaces the theme *now*. A
    /// snapshot taken when the editor opened would keep refusing a project
    /// file the user has since removed, and its `[warn]` - which never
    /// expires - could not be cleared by any retry.
    pub fn reset_theme_to_default(&mut self) {
        let Some(editor) = self.theme_editor.as_ref() else {
            return;
        };
        if !editor.builtin {
            return;
        }
        let name = editor.name.clone();
        let (themes, _, _) = Self::load_themes(&self.cwd_path);
        self.themes = themes;
        if let Some(path) = self.themes.source(&name).map(std::path::Path::to_path_buf) {
            if !theme_file_is_in_user_dir(&path) {
                self.status = format!(
                    "{EDIT_NOT_RESET}{name} comes from {}, outside your themes folder",
                    path.display()
                );
                return;
            }
            if let Err(err) = std::fs::remove_file(&path)
                && err.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(theme = %name, error = %err, "failed to reset the theme");
                self.status = format!("{EDIT_NOT_RESET}{err}");
                return;
            }
        }
        // Re-read after the delete: the catalog still maps `name` to the file
        // that was just removed.
        let (themes, _, _) = Self::load_themes(&self.cwd_path);
        self.themes = themes;
        self.theme_editor = None;
        // A reset that reached here deleted the file and reloaded, so the
        // warning an earlier failed reset (or the Esc prompt) left names a
        // state that no longer holds. So does one left by an earlier reset
        // whose *own* file is now the one this call deleted.
        self.clear_resolved_status(EDIT_NOT_RESET);
        self.clear_resolved_status(EDIT_UNSAVED);
        if let Some(other) = self.themes.source(&name) {
            self.status = format!(
                "{EDIT_STILL_REPLACED}{name}, but it is still replaced by {}",
                other.display()
            );
        } else {
            self.clear_resolved_status(EDIT_STILL_REPLACED);
        }
    }

    /// The theme the window draws with: the theme being edited while the
    /// editor is open, otherwise the selected theme.
    ///
    /// `system_dark` is whether the operating system asks for a dark theme.
    #[must_use]
    pub fn active_theme_tokens(&self, system_dark: bool) -> Arc<ThemeTokens> {
        match self.theme_editor.as_ref() {
            Some(editor) => Arc::new(editor.draft.clone()),
            None => self.themes.resolve(&self.theme, system_dark),
        }
    }
}

/// Whether `path` is a theme file in the user's own themes directory, so
/// resetting may delete it.
///
/// Only the user's own copy is deleted: a project's theme file is part of the
/// repository, not an edit to undo. The directory the entry itself sits in is
/// checked, not where it points, so a project symlink into the user's folder is
/// not removed; a parent that cannot be resolved is not trusted.
fn theme_file_is_in_user_dir(path: &std::path::Path) -> bool {
    user_themes_dir()
        .and_then(|dir| std::fs::canonicalize(dir).ok())
        .zip(path.parent().and_then(|p| std::fs::canonicalize(p).ok()))
        .is_some_and(|(dir, parent)| parent.starts_with(dir))
}
