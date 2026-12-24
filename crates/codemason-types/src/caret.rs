//! The caret of a one-line text value the App edits, and the edits it makes.
//!
//! Several search boxes are not egui `TextEdit`s: their text lives in
//! app-core (a store browser's query, a connector's server address, the
//! sessions sidebar's filter) and the key router edits it, so that typing reaches
//! the same field from the GUI, from `cdmn run` and from a test. Those values
//! were plain `String`s appended to at the end, which left `Left`/`Right`/`Home`/
//! `End`/`Delete` with nothing to move: the caret was always after the last
//! character.
//!
//! [`TextCaret`] is the missing half - a position in characters - and
//! [`CaretEdit`] names what a key press asks of the text, so every such field
//! shares one implementation of the editing rules instead of re-deriving them
//! (and the two crates that own those values can both use it).
//!
//! The text itself stays with its owner: the caret is a position, and [`CaretEdit`]
//! is applied to `&mut String` so a field never has two copies of its text.
//!
//! Dependencies: none (no crate outside this one).
//!
//! [`CaretEdit`]: crate::caret::CaretEdit
//! [`TextCaret`]: crate::caret::TextCaret

/// A caret position in a one-line text value, in characters from the start.
///
/// The position is kept within the text it is applied to ([`Self::apply`] and
/// [`Self::set`] clamp it), so a caller can hold one across edits that shorten
/// the text without checking it itself. A position equal to the character count
/// is the end of the text, where typing appends.
///
/// # Examples
///
/// ```
/// use codemason_types::caret::{CaretEdit, TextCaret};
///
/// let mut text = String::from("plug");
/// let mut caret = TextCaret::at_end(&text);
/// caret.apply(&mut text, CaretEdit::Left);
/// caret.apply(&mut text, CaretEdit::Backspace);
/// assert_eq!(text, "plg", "the character before the caret went");
/// assert_eq!(caret.index(), 2);
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct TextCaret {
    /// Position in characters from the start of the text.
    index: usize,
}

impl TextCaret {
    /// A caret at `index` characters from the start.
    ///
    /// The position is clamped to the text the first time it is used
    /// ([`Self::apply`] or [`Self::set`]), because the text it belongs to is not
    /// known here.
    ///
    /// # Arguments
    ///
    /// * `index` - the position, in characters.
    ///
    /// # Returns
    ///
    /// The caret.
    #[must_use]
    pub fn at(index: usize) -> Self {
        Self { index }
    }

    /// A caret just after the last character of `text`: where a field's caret
    /// sits when its value is set or appended to, as typing at the end reads.
    ///
    /// # Arguments
    ///
    /// * `text` - the text the caret belongs to.
    ///
    /// # Returns
    ///
    /// The caret at the end of `text`.
    #[must_use]
    pub fn at_end(text: &str) -> Self {
        Self {
            index: text.chars().count(),
        }
    }

    /// The position, in characters from the start of the text.
    #[must_use]
    pub fn index(&self) -> usize {
        self.index
    }

    /// Move the caret to `index`, clamped to the characters `text` holds.
    ///
    /// This is how a mouse press moves the caret: the field reports the
    /// character it landed on and its owner places the caret there.
    ///
    /// # Arguments
    ///
    /// * `index` - the wanted position, in characters.
    /// * `text` - the text the caret belongs to.
    pub fn set(&mut self, index: usize, text: &str) {
        self.index = index.min(char_count(text));
    }

    /// Apply `edit` to `text` at the caret, and move the caret to where the
    /// edit leaves it.
    ///
    /// # Arguments
    ///
    /// * `text` - the field's text, edited in place.
    /// * `edit` - what the key press asks for.
    ///
    /// # Returns
    ///
    /// `true` when the text changed (so the caller re-filters, or knows there is
    /// something to redraw), `false` for a move that only placed the caret.
    pub fn apply(&mut self, text: &mut String, edit: CaretEdit) -> bool {
        self.set(self.index, text);
        match edit {
            CaretEdit::Left => {
                self.index = self.index.saturating_sub(1);
                false
            }
            CaretEdit::Right => {
                self.index = (self.index + 1).min(char_count(text));
                false
            }
            CaretEdit::WordLeft => {
                self.index = word_start(text, self.index);
                false
            }
            CaretEdit::WordRight => {
                self.index = word_end(text, self.index);
                false
            }
            CaretEdit::Home => {
                self.index = 0;
                false
            }
            CaretEdit::End => {
                self.index = char_count(text);
                false
            }
            CaretEdit::Insert(c) => {
                let at = byte_pos(text, self.index);
                text.insert(at, c);
                self.index += 1;
                true
            }
            CaretEdit::InsertText(ref pasted) => {
                let kept: String = pasted.chars().filter(|c| !c.is_control()).collect();
                if kept.is_empty() {
                    return false;
                }
                let at = byte_pos(text, self.index);
                text.insert_str(at, &kept);
                self.index += kept.chars().count();
                true
            }
            CaretEdit::Backspace => {
                if self.index == 0 {
                    return false;
                }
                let at = byte_pos(text, self.index - 1);
                text.remove(at);
                self.index -= 1;
                true
            }
            CaretEdit::Delete => {
                if self.index >= char_count(text) {
                    return false;
                }
                let at = byte_pos(text, self.index);
                text.remove(at);
                true
            }
            CaretEdit::DeleteWordLeft => {
                let start = word_start(text, self.index);
                if start == self.index {
                    return false;
                }
                let from = byte_pos(text, start);
                let to = byte_pos(text, self.index);
                text.replace_range(from..to, "");
                self.index = start;
                true
            }
            CaretEdit::DeleteToEnd => {
                if self.index >= char_count(text) {
                    return false;
                }
                let from = byte_pos(text, self.index);
                text.truncate(from);
                true
            }
            CaretEdit::Clear => {
                if text.is_empty() {
                    return false;
                }
                text.clear();
                self.index = 0;
                true
            }
        }
    }
}

/// What a key press asks of a one-line text value the App edits.
///
/// One name per key, so the router, the field and its tests agree on the
/// editing rules in one place rather than each spelling them out. The variant
/// names are the keys: `Left`/`Right` move one character, `WordLeft`/`WordRight`
/// one word (Ctrl+Left/Ctrl+Right), `Home`/`End` to either end, `Delete` removes
/// the character under the caret, `DeleteWordLeft` the word before it
/// (Ctrl+Backspace) and `DeleteToEnd` the rest of the line (Ctrl+K).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaretEdit {
    /// One character left.
    Left,
    /// One character right.
    Right,
    /// One word left.
    WordLeft,
    /// One word right.
    WordRight,
    /// The start of the text.
    Home,
    /// The end of the text.
    End,
    /// Type `c` at the caret.
    Insert(char),
    /// Insert `text` at the caret, dropping control characters (a pasted
    /// newline has no place in a one-line field).
    InsertText(String),
    /// Remove the character before the caret.
    Backspace,
    /// Remove the character under the caret.
    Delete,
    /// Remove the word before the caret.
    DeleteWordLeft,
    /// Remove everything from the caret to the end.
    DeleteToEnd,
    /// Remove everything.
    Clear,
}

/// How many characters `text` holds.
fn char_count(text: &str) -> usize {
    text.chars().count()
}

/// The byte offset of character `index` in `text`, clamped to its length.
fn byte_pos(text: &str, index: usize) -> usize {
    if index == 0 {
        return 0;
    }
    text.char_indices()
        .nth(index)
        .map_or(text.len(), |(at, _)| at)
}

/// The character index where the word before `index` starts: the caret moves
/// back over any run of whitespace and then over the word itself, so a word
/// boundary is where `Ctrl+Left` lands.
fn word_start(text: &str, index: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut at = index.min(chars.len());
    while at > 0 && chars.get(at - 1).is_some_and(|c| c.is_whitespace()) {
        at -= 1;
    }
    while at > 0 && chars.get(at - 1).is_some_and(|c| !c.is_whitespace()) {
        at -= 1;
    }
    at
}

/// The character index where the word after `index` starts: forward over the
/// word the caret is in and then over the whitespace that follows it.
fn word_end(text: &str, index: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let mut at = index.min(len);
    while at < len && chars.get(at).is_some_and(|c| !c.is_whitespace()) {
        at += 1;
    }
    while at < len && chars.get(at).is_some_and(|c| c.is_whitespace()) {
        at += 1;
    }
    at
}
