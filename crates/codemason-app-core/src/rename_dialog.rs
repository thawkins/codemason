//! `Rename session` dialog, opened from the sidebar's session menu
//! (`Rename`) and the `F2` key.
//!
//! One text field holding the session's current title, selected so typing
//! replaces it; `Enter` saves the name through
//! [`App::rename_session_by_id`] and `Esc` cancels. The dialog replaces the
//! `/session rename <title>` line the menu and `F2` used to type into the
//! prompt: that line landed in the prompt of whichever session was focused -
//! or waited in the input queue behind a running turn - and had to be sent as
//! a command before anything was renamed. Here the answer is passed to
//! storage as a value, so nothing is parsed from command text and nothing is
//! queued.

use crate::app::App;
use crate::input_event::{Key, KeyInput};
use crate::input_field::InputField;

/// The open `Rename session` dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenameDialog {
    /// The session being renamed.
    pub session_id: String,
    /// The title the session has now, for the dialog's title.
    pub current: String,
    /// The name being typed.
    pub name: InputField,
    /// Why the last attempt failed, shown inside the dialog.
    pub error: Option<String>,
}

impl RenameDialog {
    /// The title to give the session: the field's text, trimmed, or `None`
    /// when it is blank.
    #[must_use]
    pub fn session_name(&self) -> Option<String> {
        let name = self.name.text().trim();
        (!name.is_empty()).then(|| name.to_string())
    }

    /// Puts the caret where a click on the name field landed, in characters
    /// from the start of the title, and drops the selection the dialog opened
    /// with, so typing lands at the click instead of replacing the title.
    ///
    /// # Arguments
    ///
    /// * `index` - the character the click landed on.
    pub fn set_caret(&mut self, index: usize) {
        self.name.set_cursor(index);
        self.name.clear_selection();
    }
}

/// Opens the dialog for session `session_id` with its stored title in the
/// field, selected so that typing replaces it.
///
/// The session must still exist: a row that has gone (deleted from another
/// window, or removed while the menu was open) is refused by name rather than
/// opening a field over an untitled session that could never be saved.
///
/// # Errors
///
/// Returns a message when the session cannot be read or does not exist.
pub fn open(app: &mut App, session_id: &str) -> Result<(), String> {
    let current = app
        .storage
        .get_session(session_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "that session no longer exists".to_string())?
        .title;
    let mut name = InputField::with_text(current.clone());
    // Select the title so typing replaces it. A blank field is left alone:
    // `select_all` on empty text leaves an anchor at 0 that the field does not
    // clear until a character follows a selection, which would make the second
    // character typed overwrite the first.
    if !name.is_empty() {
        name.select_all();
    }
    app.sidebar.rename = Some(RenameDialog {
        session_id: session_id.to_string(),
        current,
        name,
        error: None,
    });
    // The dialog has the keyboard now, so the sidebar gives it up: typing
    // names the session rather than moving the sidebar's cursor.
    app.sidebar.focused = false;
    Ok(())
}

/// Saves the typed name and closes the dialog, or keeps it open with the
/// reason it could not be saved.
fn confirm(app: &mut App) {
    let Some(dialog) = app.sidebar.rename.clone() else {
        return;
    };
    let Some(name) = dialog.session_name() else {
        fail(app, "the title cannot be blank".to_string());
        return;
    };
    match app.rename_session_by_id(&dialog.session_id, &name) {
        Ok(()) => {
            app.sidebar.rename = None;
            app.sidebar.dirty = true;
        }
        Err(message) => fail(app, message),
    }
}

/// Shows `message` in the dialog, which stays open.
fn fail(app: &mut App, message: String) {
    if let Some(dialog) = app.sidebar.rename.as_mut() {
        dialog.error = Some(message);
    }
}

/// Handles a key while the dialog is open: `Esc` cancels, `Enter` saves,
/// every other key edits the name.
///
/// # Returns
///
/// `true` when the dialog is open (it consumes every key), `false` otherwise.
pub fn handle_key(app: &mut App, key: KeyInput) -> bool {
    let Some(dialog) = app.sidebar.rename.as_mut() else {
        return false;
    };
    match key.key {
        Key::Esc => app.sidebar.rename = None,
        Key::Enter => confirm(app),
        _ => {
            dialog.name.handle_key(key);
            // `Ctrl+A` reaches `select_all`, which anchors on empty text; the
            // field only clears that anchor once a character follows it, so a
            // name cleared then filled would lose its first character (`ab`
            // inserted over the anchor leaves `b`). Drop the anchor here, in
            // the dialog, rather than changing `InputField` for its other
            // users.
            if dialog.name.is_empty() {
                dialog.name.clear_selection();
            }
            dialog.error = None;
        }
    }
    true
}

/// Puts pasted `text` in the name field.
///
/// # Returns
///
/// `true` when the dialog is open (the paste is its own), `false` otherwise.
pub fn handle_paste(app: &mut App, text: &str) -> bool {
    let Some(dialog) = app.sidebar.rename.as_mut() else {
        return false;
    };
    for c in text.chars().filter(|c| !c.is_control()) {
        dialog.name.insert_char(c);
    }
    dialog.error = None;
    true
}
