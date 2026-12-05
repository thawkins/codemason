//! Single-line text input field with full editing support.
//!
//! Provides cursor movement, keyboard selection, clipboard cut/copy/paste,
//! word navigation, and deletion - mirroring the behaviour of the main
//! message input but in a self-contained, reusable struct.

use crate::input_event::{Key, KeyInput, Modifiers};

/// A single-line text input field.
///
/// Tracks the raw text, a character-index cursor, and an optional keyboard-
/// selection anchor.  All editing operations are character-oriented so that
/// multi-byte UTF-8 content behaves correctly.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct InputField {
    text: String,
    cursor: usize,
    anchor: Option<usize>,
}

/// Hand-written so the field's text never reaches a log or a panic payload.
///
/// [`InputField`] backs the provider setup dialog's API-key step, where `text` is
/// a live provider credential; a derived `Debug` printed it verbatim through any
/// `{:?}` of the enclosing app state (audit high finding). The cursor and the
/// selection anchor still print, so a debug dump stays useful for input-handling
/// bugs, and `text_len` stands in for the content.
impl std::fmt::Debug for InputField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InputField")
            .field("text", &"<redacted>")
            .field("text_len", &self.text.len())
            .field("cursor", &self.cursor)
            .field("anchor", &self.anchor)
            .finish()
    }
}

impl InputField {
    /// Create an empty input field.
    pub fn new() -> Self {
        Self::default()
    }

    /// Create an input field pre-filled with text.  The cursor is placed at
    /// the end.
    pub fn with_text(text: impl Into<String>) -> Self {
        let text = text.into();
        let cursor = text.chars().count();
        Self {
            text,
            cursor,
            anchor: None,
        }
    }

    /// Current text content.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Mutable access to the underlying buffer (use sparingly).
    pub fn text_mut(&mut self) -> &mut String {
        &mut self.text
    }

    /// Current cursor position in characters.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Set the cursor position, clamped to the text length.
    pub fn set_cursor(&mut self, pos: usize) {
        self.cursor = pos.min(self.text.chars().count());
    }

    /// The selection anchor, in characters: where a shift-selection or a mouse
    /// drag started, or `None` when nothing is selected.
    ///
    /// The pair `(anchor, cursor)` is what a GUI text editor reports as its
    /// selection range; [`Self::selection_range`] normalises the two ends.
    #[must_use]
    pub fn selection_anchor(&self) -> Option<usize> {
        self.anchor
    }

    /// Replace the whole text and place the caret, as a GUI text editor does
    /// when the user types, pastes or clicks into it.
    ///
    /// The text is taken as given (no filtering: the caller decides what it
    /// accepts), the caret is clamped to the new character count, and any
    /// selection is cleared because the anchor may point past the new text.
    ///
    /// # Arguments
    ///
    /// * `text` - the field's new contents.
    /// * `cursor` - the caret position, in characters.
    pub fn set_text(&mut self, text: impl Into<String>, cursor: usize) {
        self.text = text.into();
        self.cursor = cursor.min(self.text.chars().count());
        self.anchor = None;
    }

    /// Place the caret and set the selection in one step, reporting both ends
    /// as `(anchor, cursor)` character positions.
    ///
    /// This is how a GUI text editor hands back what its own edit produced: an
    /// egui `TextEdit` reports a `primary` caret and a `secondary` anchor, and
    /// the selection is `anchor..cursor` in either order. Both are clamped to
    /// the text length; `anchor == cursor` leaves nothing selected.
    ///
    /// # Arguments
    ///
    /// * `anchor` - where the selection starts (the secondary end).
    /// * `cursor` - the caret (the primary end).
    pub fn set_selection(&mut self, anchor: usize, cursor: usize) {
        let len = self.text.chars().count();
        self.cursor = cursor.min(len);
        self.anchor = Some(anchor.min(len));
        self.drop_collapsed_anchor();
    }

    /// Drop the anchor when it sits on the caret, so a collapsed selection
    /// leaves nothing selected.
    ///
    /// [`Self::selection_range`] tests `anchor != cursor`, but
    /// [`Self::insert_char`] only clears the anchor when that reports a range,
    /// so an anchor left on the caret would be read as a one-character
    /// selection on the next key and delete the character just typed
    /// (`set_selection(1, 1)` on `x`, then `y` and `z`, gave `xz`). Every
    /// setter that places an anchor collapses it here, so the two ends can
    /// never be left equal: a shift-selection that runs into either end of the
    /// text (`select_left` at the start) and a select-all of empty text both
    /// end on the caret too.
    fn drop_collapsed_anchor(&mut self) {
        if self.anchor == Some(self.cursor) {
            self.anchor = None;
        }
    }

    /// Whether the field is empty.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Character count of the text.
    pub fn len_chars(&self) -> usize {
        self.text.chars().count()
    }

    // -- Cursor helpers -----------------------------------------------------

    fn cursor_byte_pos(&self) -> usize {
        if self.cursor == 0 {
            return 0;
        }
        self.text
            .char_indices()
            .nth(self.cursor)
            .map(|(b, _)| b)
            .unwrap_or(self.text.len())
    }

    fn byte_pos_at_char(&self, char_index: usize) -> usize {
        if char_index == 0 {
            return 0;
        }
        self.text
            .char_indices()
            .nth(char_index)
            .map(|(b, _)| b)
            .unwrap_or(self.text.len())
    }

    // -- Basic insertion / deletion ----------------------------------------

    /// Insert a character at the cursor, replacing any active selection.
    pub fn insert_char(&mut self, c: char) {
        if let Some((s, e)) = self.selection_range() {
            self.remove_range(s, e);
            self.anchor = None;
        }
        let pos = self.cursor_byte_pos();
        self.text.insert(pos, c);
        self.cursor += 1;
    }

    /// Insert a string at the cursor, replacing any active selection.
    pub fn insert_str(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        if let Some((start, end)) = self.selection_range() {
            self.remove_range(start, end);
            self.anchor = None;
        }
        let pos = self.cursor_byte_pos();
        let added = s.chars().count();
        self.text.insert_str(pos, s);
        self.cursor += added;
    }

    /// Insert pasted `text` at the cursor, replacing any active selection and
    /// dropping control characters (a pasted newline or tab has no place in a
    /// one-line field).
    pub fn insert_pasted(&mut self, text: &str) {
        let kept: String = text.chars().filter(|c| !c.is_control()).collect();
        self.insert_str(&kept);
    }

    /// The text with surrounding whitespace removed, or `None` when that
    /// leaves nothing.
    #[must_use]
    pub fn trimmed_text(&self) -> Option<String> {
        let text = self.text.trim();
        (!text.is_empty()).then(|| text.to_string())
    }

    /// Delete the character before the cursor.
    pub fn backspace(&mut self) {
        if let Some((s, e)) = self.selection_range() {
            self.remove_range(s, e);
            self.anchor = None;
            return;
        }
        if self.cursor == 0 {
            return;
        }
        let pos = self.byte_pos_at_char(self.cursor - 1);
        self.text.remove(pos);
        self.cursor -= 1;
    }

    /// Delete the character under the cursor.
    pub fn delete(&mut self) {
        if let Some((s, e)) = self.selection_range() {
            self.remove_range(s, e);
            self.anchor = None;
            return;
        }
        if self.cursor >= self.len_chars() {
            return;
        }
        let pos = self.cursor_byte_pos();
        self.text.remove(pos);
    }

    /// Remove a range of characters (by char indices).
    fn remove_range(&mut self, start: usize, end: usize) {
        let start_byte = self.byte_pos_at_char(start);
        let end_byte = self.byte_pos_at_char(end);
        self.text.replace_range(start_byte..end_byte, "");
        self.cursor = start;
    }

    // -- Cursor movement ----------------------------------------------------

    /// Move the cursor one character to the left.
    pub fn move_left(&mut self) {
        self.anchor = None;
        self.cursor = self.cursor.saturating_sub(1);
    }

    /// Move the cursor one character to the right.
    pub fn move_right(&mut self) {
        self.anchor = None;
        self.cursor = (self.cursor + 1).min(self.len_chars());
    }

    /// Move the cursor to the start of the text.
    pub fn move_home(&mut self) {
        self.anchor = None;
        self.cursor = 0;
    }

    /// Move the cursor to the end of the text.
    pub fn move_end(&mut self) {
        self.anchor = None;
        self.cursor = self.len_chars();
    }

    /// Move the cursor to the start of the previous word.
    ///
    /// Clears the selection anchor, so a word-wise move never leaves a
    /// selection behind; `Ctrl+Shift+Left` therefore moves by a word without
    /// selecting one.
    pub fn move_word_left(&mut self) {
        self.anchor = None;
        if self.cursor == 0 {
            return;
        }
        let chars: Vec<char> = self.text.chars().collect();
        let mut i = self.cursor.min(chars.len());
        while i > 0 && chars.get(i - 1).map_or(false, |c| c.is_whitespace()) {
            i -= 1;
        }
        while i > 0 && chars.get(i - 1).map_or(false, |c| !c.is_whitespace()) {
            i -= 1;
        }
        self.cursor = i;
    }

    /// Move the cursor to the start of the next word.
    ///
    /// Clears the selection anchor, as [`Self::move_word_left`] does.
    pub fn move_word_right(&mut self) {
        self.anchor = None;
        let chars: Vec<char> = self.text.chars().collect();
        let len = chars.len();
        let mut i = self.cursor;
        while i < len && chars.get(i).map_or(false, |c| !c.is_whitespace()) {
            i += 1;
        }
        while i < len && chars.get(i).map_or(false, |c| c.is_whitespace()) {
            i += 1;
        }
        self.cursor = i;
    }

    // -- Selection ---------------------------------------------------------

    /// Start or extend a selection one character to the left.
    pub fn select_left(&mut self) {
        if self.anchor.is_none() {
            self.anchor = Some(self.cursor);
        }
        self.cursor = self.cursor.saturating_sub(1);
        self.drop_collapsed_anchor();
    }

    /// Start or extend a selection one character to the right.
    pub fn select_right(&mut self) {
        if self.anchor.is_none() {
            self.anchor = Some(self.cursor);
        }
        self.cursor = (self.cursor + 1).min(self.len_chars());
        self.drop_collapsed_anchor();
    }

    /// Select all text.
    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.cursor = self.len_chars();
        self.drop_collapsed_anchor();
    }

    /// Clear any active selection without moving the cursor.
    pub fn clear_selection(&mut self) {
        self.anchor = None;
    }

    /// Return the selected character range `(start, end)` if one is active.
    pub fn selection_range(&self) -> Option<(usize, usize)> {
        let anchor = self.anchor?;
        let cursor = self.cursor;
        if anchor == cursor {
            return None;
        }
        let start = anchor.min(cursor);
        let end = anchor.max(cursor);
        Some((start, end))
    }

    /// Return the selected text, if any.
    pub fn selected_text(&self) -> Option<String> {
        let (s, e) = self.selection_range()?;
        Some(self.text.chars().skip(s).take(e - s).collect())
    }

    // -- Clipboard operations ----------------------------------------------

    /// Copy the current selection to the system clipboard.
    pub fn copy_selection(&self) {
        if let Some(txt) = self.selected_text() {
            crate::clipboard::set_clipboard_text(&txt);
        }
    }

    /// Cut the current selection to the system clipboard.
    pub fn cut_selection(&mut self) {
        if let Some((s, e)) = self.selection_range() {
            let txt: String = self.text.chars().skip(s).take(e - s).collect();
            crate::clipboard::set_clipboard_text(&txt);
            self.remove_range(s, e);
            self.anchor = None;
        }
    }

    /// Paste text from the system clipboard at the cursor, replacing the
    /// selection if one is active.
    pub fn paste_text_from_clipboard(&mut self) {
        if let Some(text) = crate::clipboard::get_clipboard_text() {
            let clean: String = text.chars().filter(|&c| c != '\r').collect();
            self.insert_str(&clean);
        }
    }

    /// Backwards-compatible alias for [`Self::paste_text_from_clipboard`].
    pub fn paste_clipboard(&mut self) {
        self.paste_text_from_clipboard();
    }

    // -- Key event handler -----------------------------------------------

    /// Process a [`KeyInput`] and return `true` if the event was consumed.
    ///
    /// Supports:
    /// - Typing characters (replacing selection)
    /// - Backspace / Delete
    /// - Left / Right / Home / End
    /// - Ctrl+Left/Right (word)
    /// - Shift+Left/Right (selection)
    /// - Ctrl+Shift+Left/Right (word selection)
    /// - Ctrl+A (select all)
    /// - Ctrl+C (copy)
    /// - Ctrl+X (cut)
    /// - Ctrl+V / Shift+Ctrl+V (paste)
    /// - Ctrl+W (delete previous word)
    /// - Ctrl+K (delete to end)
    /// - Ctrl+U (clear)
    pub fn handle_key(&mut self, key: KeyInput) -> bool {
        use Key::{Backspace, Char, Delete, End, Home, Left, Right};

        match key.key {
            Char('a') if key.mods == Modifiers::CTRL => {
                self.select_all();
                true
            }
            Char('c') if key.mods == Modifiers::CTRL => {
                self.copy_selection();
                true
            }
            Char('x') if key.mods == Modifiers::CTRL => {
                self.cut_selection();
                true
            }
            Char('v')
                if key.mods == Modifiers::CTRL
                    || key.mods == (Modifiers::CTRL | Modifiers::SHIFT) =>
            {
                self.paste_clipboard();
                true
            }
            Char('w') if key.mods == Modifiers::CTRL => {
                self.delete_prev_word();
                true
            }
            Char('k') if key.mods == Modifiers::CTRL => {
                self.delete_to_end();
                true
            }
            Char('u') if key.mods == Modifiers::CTRL => {
                self.text.clear();
                self.cursor = 0;
                self.anchor = None;
                true
            }
            Char(c) if key.mods.is_empty() || key.mods == Modifiers::SHIFT => {
                self.insert_char(c);
                true
            }
            Backspace => {
                self.backspace();
                true
            }
            Delete => {
                self.delete();
                true
            }
            Left if key.mods == (Modifiers::CTRL | Modifiers::SHIFT) => {
                // `move_word_left` clears the anchor itself, so this moves by a
                // word without selecting one (the shift is not a selection
                // modifier for a word-wise move in this field).
                self.move_word_left();
                true
            }
            Right if key.mods == (Modifiers::CTRL | Modifiers::SHIFT) => {
                self.move_word_right();
                true
            }
            Left if key.mods == Modifiers::SHIFT => {
                self.select_left();
                true
            }
            Right if key.mods == Modifiers::SHIFT => {
                self.select_right();
                true
            }
            Left if key.mods == Modifiers::CTRL => {
                self.move_word_left();
                true
            }
            Right if key.mods == Modifiers::CTRL => {
                self.move_word_right();
                true
            }
            Left => {
                self.move_left();
                true
            }
            Right => {
                self.move_right();
                true
            }
            Home if key.mods == Modifiers::CTRL => {
                self.move_home();
                true
            }
            End if key.mods == Modifiers::CTRL => {
                self.move_end();
                true
            }
            Home => {
                self.move_home();
                true
            }
            End => {
                self.move_end();
                true
            }
            _ => false,
        }
    }

    // -- Extra helpers -----------------------------------------------------

    /// Delete the word immediately before the cursor.
    pub fn delete_prev_word(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let end = self.cursor;
        self.move_word_left();
        let start = self.cursor;
        self.remove_range(start, end);
        self.anchor = None;
    }

    /// Delete from cursor to end of text.
    pub fn delete_to_end(&mut self) {
        self.remove_range(self.cursor, self.len_chars());
        self.anchor = None;
    }
}
