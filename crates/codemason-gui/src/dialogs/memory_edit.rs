//! The Memory pane's editor: one memory's content, edited in a Material
//! dialog.
//!
//! The Memory pane's card menu offers `Edit` beside `Delete`, and
//! [`open`] takes the memory the card draws - its [`MemoryIdentity`] (id,
//! creation stamp and project scope), a summary line naming its category and id,
//! and its content as stored. The dialog shows that content in a multi-line
//! outlined area
//! ([`crate::material::text_field::outlined_text_area`]) which wraps and
//! scrolls inside a fixed box, so a long memory stays in a dialog whose buttons
//! remain on screen, and whose text is egui's own editor: a click places the
//! caret, drag and double-click select, and `Ctrl+A` / `Ctrl+C` / `Ctrl+X` /
//! `Ctrl+V` and the arrow keys work.
//!
//! Save writes the draft through
//! [`App::save_memory_content`](codemason_app_core::app::App::save_memory_content),
//! the same storage path the panel's delete uses, which writes only while the
//! row is still the one the pane read: a memory deleted (its id handed to
//! another, possibly another project's) since the dialog opened is reported
//! rather than overwritten. A refusal (a blank memory, a memory that has been
//! replaced, a storage failure) stays in the dialog with its reason rather than
//! closing it. Cancel closes without writing.
//!
//! An edit is not thrown away by a stray click: while the draft differs from
//! what the memory holds, the headline's close ("X"), Esc and a click on the
//! backdrop ask first ([`DISCARD_QUESTION`]) in place of the editor, and only
//! [`DISCARD`] loses the edit - [`KEEP_EDITING`], or Esc or a click outside
//! while the question is up, goes back to editing with the draft intact.
//!
//! Whether it is open, the draft and the question are GUI state (egui memory),
//! not App state: no other frontend draws this dialog. The dialog's buttons act
//! locally rather than sending app-core keys, which is why it is one of the
//! overlays [`crate::dialogs::overlay_open`] reports: while it is up the shell
//! sends no keys to the App, so Esc belongs to the dialog and not to the turn
//! behind it. An app-core modal drawn over it (a permission request can arrive
//! mid-edit) owns the keyboard instead: the editor is not drawn while one is up
//! ([`crate::dialogs::locks_prompt`]), so its area cannot hold focus or take the
//! keys that modal advertises, and the draft waits in the context until the
//! modal closes.
//!
//! Dependencies: `codemason-app-core` (the App and its memory write),
//! `codemason-storage` (the memory's [`MemoryIdentity`]), `egui`, and this
//! crate's Material components and palette.

use codemason_app_core::app::App;
use codemason_storage::storage::MemoryIdentity;
use egui::Id;

use crate::dialogs::{body_height, locks_prompt, material_hint, material_modal_closable};
use crate::material::button::{ButtonKind, button};
use crate::material::dialog::{dialog_actions, dialog_error};
use crate::material::text_field::outlined_text_area;
use crate::metrics::{space, text_size};
use crate::palette::{Palette, palette_for, rgb};

/// Title of the dialog, also its accessible name.
pub const TITLE: &str = "Edit memory";

/// The button that stores the edit.
pub const SAVE: &str = "Save";

/// The button that closes the dialog without storing the edit.
pub const CANCEL: &str = "Cancel";

/// The accessible name (and hover text) of the dialog's close ("X") button.
pub const CLOSE: &str = "Close";

/// Label, and accessible name, of the content area.
pub const CONTENT_LABEL: &str = "Content";

/// The question drawn in place of the editor when closing would lose an edit.
pub const DISCARD_QUESTION: &str = "Discard your changes to this memory?";

/// The button that closes the dialog and loses the edit.
pub const DISCARD: &str = "Discard changes";

/// The button that goes back to editing, keeping the edit.
pub const KEEP_EDITING: &str = "Keep editing";

/// The editing keys the dialog's hint names.
const HINT: &str = "Ctrl+X cut  Ctrl+C copy  Ctrl+V paste";

/// Width of the dialog, in points.
const WIDTH: f32 = 560.0;

/// The share of the window's height the editing area may take.
const AREA_SHARE: f32 = 0.5;

/// The points the rest of the dialog needs: its headline, the summary line,
/// the buttons and the hint.
const CHROME: f32 = 210.0;

/// The editing area's height bounds, in points.
const MIN_AREA: f32 = 120.0;
const MAX_AREA: f32 = 420.0;

/// What the dialog holds while it is open.
#[derive(Debug, Clone, PartialEq, Eq)]
struct State {
    /// The memory being edited, as the pane read it: the save writes only while
    /// that row is still there, so an id that has since been reused cannot
    /// redirect the edit onto another memory.
    identity: MemoryIdentity,
    /// The line under the headline naming the memory, e.g. `Fact memory #12`.
    summary: String,
    /// The content the memory holds, which is what [`State::draft`] is
    /// compared against to know whether there is an edit to lose.
    original: String,
    /// The text being edited.
    draft: String,
    /// Whether the body is asking to discard the draft instead of editing it.
    asking: bool,
    /// What the last save refused with, shown above the area.
    error: Option<String>,
}

impl State {
    /// Whether the draft differs from the memory's own content.
    fn is_dirty(&self) -> bool {
        self.draft != self.original
    }
}

/// The egui memory slot of the dialog's state; present while it is open.
fn state_id() -> Id {
    Id::unique("codemason_memory_edit_dialog")
}

/// The egui memory slot set by [`open`] until [`show`] focuses the area.
fn focus_id() -> Id {
    Id::unique("codemason_memory_edit_focus")
}

/// The editor id of the content area of memory `memory`.
///
/// One per memory, not one per dialog: egui keeps a text editor's undo history
/// and cursor under its id, so a shared id would carry the memory just edited
/// into the one opened next.
///
/// # Arguments
///
/// * `memory` - the memory the area edits.
///
/// # Returns
///
/// The area's id, and the base of its scroll area's.
#[must_use]
fn content_id(memory: i64) -> Id {
    Id::unique(("codemason_memory_edit_content", memory))
}

/// Open the editor on one memory.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `identity` - the memory as the pane read it, which the write must still
///   match; its id is also what `content_id` keys the editor by.
/// * `summary` - the line under the headline naming the memory, which the
///   Memory pane composes from the memory's category and id.
/// * `content` - the memory's content as stored: the draft starts as a copy of
///   it, and it is what an edit is compared against.
pub fn open(ctx: &egui::Context, identity: MemoryIdentity, summary: &str, content: &str) {
    ctx.data_mut(|d| {
        d.insert_temp(
            state_id(),
            State {
                identity,
                summary: summary.to_string(),
                original: content.to_string(),
                draft: content.to_string(),
                asking: false,
                error: None,
            },
        );
        d.insert_temp(focus_id(), true);
    });
}

/// Whether the editor is open.
///
/// # Arguments
///
/// * `ctx` - the window's context.
#[must_use]
pub fn is_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<State>(state_id())).is_some()
}

/// Draw the editor while it is open.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `app` - the App the draft is saved through
///   ([`App::save_memory_content`](codemason_app_core::app::App::save_memory_content)),
///   whose memory cache the write marks dirty so the pane's card redraws.
///
/// # Returns
///
/// `true` while the dialog is open (it reports `false` on the frame that
/// closes it).
pub fn show(ctx: &egui::Context, app: &mut App) -> bool {
    let Some(mut state) = ctx.data(|d| d.get_temp::<State>(state_id())) else {
        return false;
    };
    // A modal of the App's own drawn over this one (a permission request can
    // arrive mid-edit) owns the keyboard: it is on top, so it is drawn - and
    // suspends this dialog rather than sharing the frame with it. Nothing of the
    // editor is drawn, so its area holds no focus and cannot take the keys that
    // modal advertises, and the draft stays in the context until the modal
    // closes.
    if locks_prompt(app) {
        return true;
    }
    let palette = palette_for(app, ctx);
    let mut save = false;
    let mut cancel = false;
    let mut discard = false;
    let mut keep_editing = false;
    let (modal, headline_closed) = material_modal_closable(
        ctx,
        &palette,
        "codemason_memory_edit_modal",
        TITLE,
        WIDTH,
        CLOSE,
        |ui| {
            if state.asking {
                ask_to_discard(ui, &palette, &state, &mut discard, &mut keep_editing);
            } else {
                edit(ui, &palette, &mut state, &mut save, &mut cancel);
            }
        },
    );
    // The close the reader did not name: the headline's X, Esc or a click on
    // the backdrop.
    let dismissed = headline_closed || modal.should_close();
    let mut closed = false;
    if state.asking {
        // The question answers Esc and a click outside too: asking is not a
        // way to close, so both go back to editing.
        if discard {
            closed = true;
        } else if keep_editing || dismissed {
            state.asking = false;
        }
    } else if save {
        match app.save_memory_content(&state.identity, &state.draft) {
            Ok(()) => closed = true,
            Err(message) => state.error = Some(message),
        }
    } else if cancel {
        closed = true;
    } else if dismissed {
        // Only an edit at risk is worth a question; an untouched memory
        // closes at once, as Cancel would.
        if state.is_dirty() {
            state.asking = true;
        } else {
            closed = true;
        }
    }
    if closed {
        ctx.data_mut(|d| d.remove::<State>(state_id()));
        return false;
    }
    ctx.data_mut(|d| d.insert_temp(state_id(), state));
    true
}

/// Draw the header line, the draft's errors, the content area and the editing
/// buttons, and report which of them was pressed.
///
/// # Arguments
///
/// * `ui` - the dialog's body.
/// * `palette` - the colours.
/// * `state` - the dialog's state, whose draft the area edits.
/// * `save` - set when the Save button was pressed.
/// * `cancel` - set when the Cancel button was pressed.
fn edit(
    ui: &mut egui::Ui,
    palette: &Palette,
    state: &mut State,
    save: &mut bool,
    cancel: &mut bool,
) {
    material_hint(ui, palette, &state.summary);
    ui.add_space(space::MD);
    if let Some(error) = state.error.as_deref() {
        dialog_error(ui, palette, error);
    }
    let height = body_height(ui.ctx(), AREA_SHARE, CHROME).clamp(MIN_AREA, MAX_AREA);
    let area = outlined_text_area(
        ui,
        palette,
        content_id(state.identity.id),
        CONTENT_LABEL,
        &mut state.draft,
        height,
        None,
        false,
    );
    // The area is what the dialog is for, so it starts with the keyboard.
    if ui
        .ctx()
        .data_mut(|d| d.remove_temp::<bool>(focus_id()))
        .is_some()
    {
        area.request_focus();
    }
    if area.changed() {
        // A refusal belonged to the text that was refused: once the reader
        // edits again it is about a draft that no longer exists.
        state.error = None;
    }
    ui.add_space(space::LG);
    // Nothing to store while the draft is the memory's own text, so Save says
    // so rather than writing it back unchanged.
    let ready = state.is_dirty();
    dialog_actions(ui, |ui| {
        *save = ui
            .add_enabled_ui(ready, |ui| {
                button(ui, palette, ButtonKind::Filled, None, SAVE)
            })
            .inner
            .clicked();
        *cancel = button(ui, palette, ButtonKind::Text, None, CANCEL).clicked();
    });
    ui.add_space(space::MD);
    material_hint(ui, palette, HINT);
}

/// Draw the question that stands in for the editor while an edit is at risk,
/// and report which answer was chosen.
///
/// # Arguments
///
/// * `ui` - the dialog's body.
/// * `palette` - the colours.
/// * `state` - the dialog's state, read for the memory's summary.
/// * `discard` - set when the reader chose to lose the edit.
/// * `keep_editing` - set when the reader chose to go back to editing.
fn ask_to_discard(
    ui: &mut egui::Ui,
    palette: &Palette,
    state: &State,
    discard: &mut bool,
    keep_editing: &mut bool,
) {
    material_hint(ui, palette, &state.summary);
    ui.add_space(space::MD);
    ui.label(
        egui::RichText::new(DISCARD_QUESTION)
            .size(text_size::BODY)
            .color(rgb(palette.m3.on_surface)),
    );
    ui.add_space(space::LG);
    dialog_actions(ui, |ui| {
        *discard = button(ui, palette, ButtonKind::Filled, None, DISCARD).clicked()
            && !crate::dialogs::is_multiple_click(ui.ctx());
        *keep_editing = button(ui, palette, ButtonKind::Text, None, KEEP_EDITING).clicked();
    });
}
