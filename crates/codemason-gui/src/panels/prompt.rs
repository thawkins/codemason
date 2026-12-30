//! The prompt editor: an egui `TextEdit` over the App's own input buffer.
//!
//! # One buffer
//!
//! The App's input state (`App::session.input` and `input_cursor`) is the
//! only copy of the prompt. [`prompt_ui`] binds the `TextEdit` to that
//! `String` directly, so whatever the App does to it (a forwarded key, a
//! submit that clears it, an accepted `@` mention, Alt+Enter's newline)
//! shows in the next frame, and whatever the editor does (typing, an IME
//! commit, a paste, a mouse edit) is the App's text at once. Only the cursor
//! is copied, both ways, each frame:
//!
//! - before drawing, a cursor the App moved is pushed into the editor's
//!   state;
//! - after drawing, the editor's cursor is written back, and an edit is
//!   reported with `App::input_edited`, which refreshes the `/` and `@`
//!   completion menus the way typing through `App::handle_key` does.
//!
//! Submission is never done here: Enter is forwarded to `App::handle_key`
//! by the key router ([`crate::keys::is_prompt_app_key`]), which runs the
//! TUI's submit path.
//!
//! # Before routing
//!
//! [`PromptInput::prepare`] runs each frame before the key router:
//!
//! - typing reaches the prompt even when it is not focused: text, an IME
//!   commit, a paste or an editing key (`keys::is_prompt_edit_key`) makes
//!   the prompt take the focus, so the editor applies it once and by
//!   grapheme, never the App's char-based editing (carriage returns are
//!   stripped from a paste, as the TUI does). It takes the focus only when
//!   no other text field has it and no modal is open: another focused text
//!   field keeps its typing ([`Focus::Widget`]);
//! - while an app-core modal locks the prompt
//!   ([`crate::dialogs::locks_prompt`]), the router gets [`Focus::Modal`]
//!   and the App every key; a composition the IME had not committed is
//!   removed from the buffer, since the editor keeps marked text in it while
//!   composing. A dialog's own text field keeps its typing, and a second
//!   composer removes the keys its input method owns;
//! - while the sessions sidebar has the keyboard (`App::sidebar.focused`,
//!   given by `Alt+S` or a click on it), the prompt gives up the focus and
//!   the router gets [`Focus::Modal`], so the sidebar's keys (arrows,
//!   Enter, `m`, the filter's letters) reach the App and none is typed, as
//!   in the TUI;
//! - `?` on an empty prompt goes to the App, which opens the shortcuts
//!   panel, as in the TUI; after text it types;
//! - Up and Down go to the App on the first and last logical line (input
//!   history, as the TUI's `HistoryUp`/`HistoryDown`), and between lines
//!   stay with the editor;
//! - a key the App handles for the prompt that follows an edit in the same
//!   frame (typed text, then Enter) waits for the next frame, so the App
//!   sees the text before the key, in the order the user typed;
//! - a [`craft_ui::ime::Composer`] follows the IME composition and removes
//!   the keys the input method owns (the Enter that confirms a word, the
//!   Backspace that edits marked text) before the router could forward
//!   them to the App. The IME events themselves stay for the `TextEdit`,
//!   which inserts each commit exactly once and moves the cursor by
//!   grapheme.
//!
//! The `@` file browser (`App::file_menu`) and the `/` command completions
//! (`App::slash_menu`) are drawn as a popup at the prompt; their keys are
//! forwarded to the App. The browser opens on the `@` itself, rooted at the
//! project, one folder level at a time, each row leading with a folder, file
//! or search icon, and it takes at most half the field's width. The images
//! staged for the next message
//! (`pending_attachments`, from a paste, `Alt+V` or the file dialog) are
//! drawn as removable thumbnails above the prompt, and a double click on one
//! shows it at full size. A right-click opens
//! the Cut/Copy/Paste context menu ([`crate::dialogs::context_menu`]).
//!
//! # The buttons left of the field
//!
//! Left of the field, first in the row, three dense Material icon buttons: the
//! one nearest the field ([`SCROLL_TO_BOTTOM_LABEL`]) jumps the transcript to
//! its end, so the last line sits at the bottom of the window
//! ([`crate::panels::messages::scroll_to_bottom`]), the one before it
//! ([`COLLAPSE_ALL_LABEL`]) closes every open block
//! ([`crate::panels::messages::collapse_all`]), and the first ([`ATTACH_MENU_LABEL`],
//! a `+`) opens the attach menu (`attach_menu`). All three are drawn whether
//! or not they have anything to act on, so the field never moves, and they sit
//! before the queue counter so none shifts another.
//!
//! The `+` button sits immediately left of the field. Its menu has two entries:
//! **add files or pictures** ([`ADD_FILES_LABEL`]) opens the window's file
//! dialog for any number of files - an image is staged as an image attachment,
//! anything else is named in the prompt as an `@` reference - and **add
//! folder** ([`ADD_FOLDER_LABEL`]) opens the folder dialog and names the chosen
//! folder in the prompt as an `@` reference, which the reference resolver lists
//! when the turn is sent. Both go through [`files::request`], so the shell opens
//! the same native dialogs, and the same app-core actions, as the ribbon's
//! **Insert > Images**.
//!
//! # The Clear button right of the field
//!
//! At the field's right end, last in the same row, a dense assist chip
//! ([`CLEAR_LABEL`]) empties the draft: the buffer is cleared and the cursor
//! moved to its start, so the `/` and `@` menus opened for the text that is gone
//! close with it. The field is laid out the row's width less the chip's slot, so
//! the chip is never pushed out of the row, and the chip is drawn whether or not
//! there is anything to clear, so the field does not move as the draft is typed.
//! It is click-only, so it never shares the prompt's `Enter`.
//!
//! Dependencies: `codemason-app-core` (the App state), `craft-ui` (the IME
//! composer), this crate's Material components and file dialogs, and `egui`.

use codemason_app_core::app::{App, SelectionPane};
use craft_ui::ime::Composer;
use egui::text::{CCursor, CCursorRange};
use egui::{Event, Id};

use codemason_app_core::input_event::{Key, KeyInput};

use crate::dialogs::image_view::ImageRef;
use crate::icons::Icon;
use crate::keys::{Focus, is_key_text, is_prompt_app_key, is_prompt_edit_key, to_key_input};
use crate::material;
use crate::material::chip::{ChipKind, chip_dense, chip_dense_width};
use crate::material::icon_button::{IconButtonKind, icon_button_inline};
use crate::material::list::ROOMY_HEIGHT;
use crate::material::menu::{menu_frame, menu_item};
use crate::palette::Palette;
use crate::panels::messages::{COLLAPSE_ALL_LABEL, SCROLL_TO_BOTTOM_LABEL};
use crate::platform::files::{self, FileIntent};
use crate::window_slot::window_slot;

/// Accessible label of the prompt input.
pub const PROMPT_LABEL: &str = "Prompt";

/// Accessible label of the button that opens the attach menu.
pub const ATTACH_MENU_LABEL: &str = "Add files, pictures or a folder";

/// Accessible label of the menu surface itself: distinct from the button that
/// opens it, so a query for the button finds exactly one node while the menu
/// is open.
pub const ATTACH_MENU_SURFACE_LABEL: &str = "Attach menu";

/// The attach menu's **add files or pictures** entry, and its accessible name.
pub const ADD_FILES_LABEL: &str = "Add files or pictures";

/// The attach menu's **add folder** entry, and its accessible name.
pub const ADD_FOLDER_LABEL: &str = "Add folder";

/// The label of the button right of the field, and its accessible name: it
/// empties the draft.
pub const CLEAR_LABEL: &str = "Clear";

/// Gap between the `+` button and its menu, in points.
const ATTACH_MENU_GAP: f32 = 4.0;

/// Narrowest the `+` menu is drawn, in points, so its two entries do not
/// crowd the pointer.
const ATTACH_MENU_MIN_WIDTH: f32 = 220.0;

/// The egui memory slot of the attach menu's open state.
fn attach_menu_id(ctx: &egui::Context) -> Id {
    window_slot(ctx, Id::unique("codemason_prompt_attach_menu"))
}

/// Whether the attach menu is open.
fn attach_menu_open(ctx: &egui::Context) -> bool {
    let slot = attach_menu_id(ctx);
    ctx.data(|d| d.get_temp::<bool>(slot).unwrap_or(false))
}

/// Open or close the attach menu.
fn set_attach_menu_open(ctx: &egui::Context, open: bool) {
    let slot = attach_menu_id(ctx);
    ctx.data_mut(|d| d.insert_temp(slot, open));
}

/// Close the attach menu from an Esc the frame's input carries, and consume
/// that Esc.
///
/// This runs before any widget reads input, so the Esc reaches the menu and
/// nothing else: routing it on would stop a running turn (Esc is stop), and a
/// completion popup that handled the key first would leave the menu open
/// behind it. Other keys are left in place, so typing continues to reach the
/// prompt.
///
/// # Arguments
///
/// * `ctx` - the frame's context, before the widgets read input.
///
/// # Returns
///
/// `true` when the Esc closed the menu, so the caller knows the key was taken.
fn close_attach_menu_on_escape(ctx: &egui::Context) -> bool {
    if !attach_menu_open(ctx) {
        return false;
    }
    let mut escaped = false;
    ctx.input_mut(|input| {
        input.events.retain(|event| {
            let is_escape = matches!(
                event,
                egui::Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    ..
                }
            );
            if is_escape {
                escaped = true;
            }
            !is_escape
        });
    });
    if !escaped {
        return false;
    }
    set_attach_menu_open(ctx, false);
    ctx.request_repaint();
    true
}

/// The most text rows the prompt editor grows to before it scrolls.
const MAX_ROWS: f32 = 8.0;

/// Where the height of the prompt's laid-out text is recorded each frame.
fn text_height_id(ctx: &egui::Context) -> Id {
    prompt_id(ctx).with("text_height")
}

/// The prompt's text editor.
///
/// # Arguments
///
/// * `ui` - the ui to draw in.
/// * `app` - the App whose `session.input` the editor edits.
/// * `id` - the editor's widget id.
/// * `editable` - whether the editor takes input.
/// * `width` - the width the editor may take: the row's width less the room the
///   Clear button at its right end needs.
fn editor(
    ui: &mut egui::Ui,
    app: &mut App,
    id: Id,
    editable: bool,
    width: f32,
) -> egui::text_edit::TextEditOutput {
    egui::TextEdit::multiline(&mut app.session.input)
        .id(id)
        .desired_rows(1)
        .desired_width(width)
        .return_key(None)
        .interactive(editable)
        .hint_text(HINT)
        .show(ui)
}

/// Where the height of the editor's visible area is recorded each frame.
fn visible_height_id(ctx: &egui::Context) -> Id {
    prompt_id(ctx).with("visible_height")
}

/// The height of the prompt editor's visible area on the last frame: the
/// part of the editor that is on screen, which stops growing at the row cap
/// while the editor's own rectangle keeps the full height of its text.
#[doc(hidden)]
#[must_use]
pub fn prompt_visible_height(ctx: &egui::Context) -> Option<f32> {
    let slot = visible_height_id(ctx);
    ctx.data(|data| data.get_temp(slot))
}

/// Accessible label of the `@` mention completion list.
pub const MENTION_LABEL: &str = "Mention completions";

/// Accessible label of the `/` command completion list.
pub const SLASH_LABEL: &str = "Slash commands";

/// Accessible label of the pending-attachments row.
pub const ATTACHMENTS_LABEL: &str = "Attachments";

/// The tallest the pending-attachments strip grows, in points: one
/// thumbnail row plus room for its scrollbar.
const THUMBNAIL_STRIP_HEIGHT: f32 = material::thumbnail::SIZE + crate::metrics::space::SM;

/// Placeholder shown in an empty prompt.
///
/// It must stay one text row wide: the hint wraps in a multiline `TextEdit`,
/// and a wrapped hint would make an empty prompt two rows tall (the prompt
/// grows upwards from the dock's bottom edge).
const HINT: &str = "Ask codemason... @ files, ? shortcuts, / commands";

/// A focus under which every key [`is_prompt_app_key`] can match does, for
/// the conservative frame split in [`app_key_after_edit`].
const ANY_APP_KEY: Focus = Focus::Prompt {
    has_selection: false,
    completion_open: true,
    up_to_app: true,
    down_to_app: true,
    delete_to_app: true,
    question_opens_shortcuts: true,
};

/// Rows of a completion list shown at once on a short window: the popup is
/// eight [`crate::material::list::ROOMY_HEIGHT`] rows tall, or half the room
/// above the prompt when that is taller ([`COMPLETION_MIN_ROOM_FRACTION`]),
/// and a longer list scrolls (the wheel, or the highlight moving out of view)
/// rather than covering the transcript.
pub const COMPLETION_MAX_ROWS: usize = 8;

/// How much of the prompt's width the `@` file browser may take at most: half
/// of it, so the browser never covers more than half the field it belongs to
/// and the draft being written stays readable beside it.
const MENTION_WIDTH_FACTOR: f32 = 0.5;

/// How much of the prompt's width the `/` command table may take: half of it,
/// so the table sits at the prompt's left end instead of covering the draft.
const SLASH_WIDTH_FACTOR: f32 = 0.5;

/// The most of the command table's width its command column takes, so a long
/// plugin trigger cannot squeeze the description column out.
const SLASH_LEAD_FRACTION: f32 = 0.5;

/// Gap between the completion popup's top edge and the top of the window, in
/// points.
const COMPLETION_TOP_GAP: f32 = 8.0;

/// The least share of the room above the prompt (the transcript) a completion
/// list fills when it has rows enough: half of it.
///
/// A popup sized only by [`COMPLETION_MAX_ROWS`] stayed small on a tall window
/// and changed height as the matches changed, so a short glimpse of `/about`
/// alone read as "the other commands are missing".
pub const COMPLETION_MIN_ROOM_FRACTION: f32 = 0.5;

/// Widget id of the prompt input.
///
/// # Arguments
///
/// * `ctx` - the context, in the pass of the window whose prompt is meant.
///   Between frames it is the main window's.
///
/// # Returns
///
/// The id the prompt `TextEdit` of that window uses, to ask whether it has the
/// keyboard.
#[must_use]
pub fn prompt_id(ctx: &egui::Context) -> Id {
    window_slot(ctx, main_prompt_id())
}

/// The [`prompt_id`] of the main window, in the pass of any window.
fn main_prompt_id() -> Id {
    Id::unique("codemason_prompt")
}

/// Whether the prompt of the window being drawn is drawn somewhere else: this is
/// the main window, and the selected session has a window of its own.
pub(crate) fn is_in_own_window(ctx: &egui::Context, app: &App) -> bool {
    let id = app.session.session_id.as_deref();
    ctx.viewport_id() == egui::ViewportId::ROOT && id.is_some_and(|id| app.has_session_window(id))
}

/// The prompt's input handling that must run before the key router.
#[derive(Debug, Default)]
pub struct PromptInput {
    composer: Composer,
    /// Follows the IME composition of a dialog's text field (the question's
    /// answer, the model filter) while a modal has the keyboard.
    field_composer: Composer,
    deferred: Vec<Event>,
}

impl PromptInput {
    /// Whether input of the last frame waits for the next
    /// [`PromptInput::prepare`].
    pub(crate) const fn has_deferred(&self) -> bool {
        !self.deferred.is_empty()
    }

    /// Forget the input of the last frame that waits for the next
    /// [`PromptInput::prepare`].
    pub(crate) fn drop_deferred(&mut self) {
        self.deferred.clear();
    }

    /// Keep what was typed in this frame for the next [`PromptInput::prepare`], as the
    /// prompt cannot take it under the dialog that is still on the screen.
    ///
    /// # Returns
    ///
    /// The focus for the rest of this frame, which is that dialog's.
    pub(crate) fn defer_typed(&mut self, ctx: &egui::Context) -> Focus {
        let typed = ctx.input_mut(crate::keys::take_keyboard_input);
        self.deferred.extend(typed);
        ctx.request_repaint();
        Focus::Modal {
            field_focused: false,
            field_selection: false,
            widget_keys: false,
        }
    }

    /// Drop the word that is being composed, because its next events go elsewhere.
    pub(crate) fn stop_composing(&mut self, ctx: &egui::Context, app: &mut App) {
        if self.composer.is_composing() {
            self.drop_preedit(ctx, app);
        }
    }

    /// [`Self::stop_composing`] for the prompt of the main window, in the pass of
    /// any window. That prompt stays, so the input method is told to stop too.
    pub(crate) fn stop_composing_in_main(&mut self, ctx: &egui::Context, app: &mut App) {
        if self.composer.is_composing() {
            self.drop_preedit_of(ctx, app, main_prompt_id());
            // Without an id egui has no more of them: the text is dropped anyway.
            let _ = ctx.request_ime_reset(egui::ViewportId::ROOT); // INTENTIONAL: not awaited
        }
    }

    /// Prepare this frame's input for the prompt and tell the router where
    /// the keyboard is (see the module docs, "Before routing").
    ///
    /// # Arguments
    ///
    /// * `ctx` - the frame's context, before any widget reads input.
    /// * `app` - the App, for whether the prompt is editable and whether a
    ///   completion menu is open; a composition the IME had not committed when
    ///   a modal locked the prompt is removed from its input buffer.
    ///
    /// # Returns
    ///
    /// The focus to pass to [`crate::keys::KeyRouter::route`]:
    /// [`Focus::Prompt`] while the prompt is focused and editable,
    /// [`Focus::Modal`] while an app-core modal locks it or the sessions
    /// sidebar has the keyboard, `Focus::QuestionWidget` while one of an
    /// inline question widget's controls has the keyboard (FR-023),
    /// [`Focus::Widget`] while another text field, a panel's own control or a
    /// divider between two panes has the keyboard, else [`Focus::Elsewhere`].
    pub fn prepare(&mut self, ctx: &egui::Context, app: &mut App) -> Focus {
        if !self.deferred.is_empty() {
            let deferred = std::mem::take(&mut self.deferred);
            ctx.input_mut(|input| {
                let later = std::mem::replace(&mut input.events, deferred);
                input.events.extend(later);
            });
        }
        let id = prompt_id(ctx);
        let focused_id = ctx.memory(|m| m.focused());
        // An Esc that dismisses the attach menu is the menu's, not the App's:
        // taken here, before the router sees it, it closes the menu without
        // also stopping the running turn. A modal keeps its own Esc.
        if !crate::dialogs::locks_prompt(app) {
            close_attach_menu_on_escape(ctx);
        }
        // A locked prompt (a modal owns the keys) takes no typing; the App
        // gets every key, and a dialog's own text field keeps its typing.
        if crate::dialogs::locks_prompt(app) {
            if self.composer.is_composing() {
                self.drop_preedit(ctx, app);
            }
            // The quit confirmation is app-core's modal and is drawn in place
            // of whatever it covers, so it alone answers while it asks: a
            // field the dialog has hidden keeps neither its typing nor its
            // navigation keys (Left and Right move the dialog's selection, and
            // Tab and Enter reach it too), and a hidden theme editor does not
            // take egui's focus keys either. The field's composer is told
            // nothing is focused, before it can take this frame's events, so
            // an IME composition left running in a field behind the dialog
            // swallows none of the dialog's keys.
            if app.quit_confirm_open {
                self.compose_for_field(ctx, false);
                return Focus::Modal {
                    field_focused: false,
                    field_selection: false,
                    widget_keys: false,
                };
            }
            let field_focused = ctx.text_edit_focused() && focused_id != Some(id);
            self.compose_for_field(ctx, field_focused);
            return Focus::Modal {
                field_focused,
                field_selection: field_focused && focused_has_selection(ctx),
                // The theme editor, the research report viewer (its
                // actions, outline and find bar), the Sandboxes and the `DESK` dialog are
                // driven with egui's own focus keys, so a keyboard reader can
                // reach their controls.
                widget_keys: app.theme_editor.is_some()
                    || app.research_view.is_some()
                    || matches!(
                        crate::dialogs::active(app),
                        Some(
                            crate::dialogs::ActiveDialog::Sandboxes
                                | crate::dialogs::ActiveDialog::Desk
                        )
                    ),
            };
        }
        // The focused sessions sidebar owns the keyboard, as in the TUI,
        // where it takes every key before the input does: the prompt gives
        // up the focus, and the keys reach the App as under a modal, so none
        // is typed and Enter or Space presses no button.
        if app.sidebar.focused && app.sidebar.visible {
            if self.composer.is_composing() {
                self.drop_preedit(ctx, app);
            }
            if focused_id == Some(id) {
                ctx.memory_mut(|m| m.surrender_focus(id));
            }
            return Focus::Modal {
                field_focused: false,
                field_selection: false,
                widget_keys: false,
            };
        }
        // The prompt is in another window: what is typed here goes nowhere. The
        // router keeps text and editing keys from the App for a focused widget, and
        // the shortcuts still reach it.
        if is_in_own_window(ctx, app) {
            self.composer = Composer::new();
            ctx.memory_mut(|m| m.surrender_focus(id));
            self.compose_for_field(ctx, ctx.text_edit_focused());
            return Focus::Widget {
                has_selection: focused_has_selection(ctx),
            };
        }
        let mut focused = focused_id == Some(id);
        // Only another text field keeps the typing; a button focused with
        // Tab does not, so typing still reaches the prompt.
        let other_focused = ctx.text_edit_focused() && focused_id != Some(id);
        let modal_open = ctx.memory(|m| m.top_modal_layer().is_some());
        // A focused control of an inline question or plan widget owns its
        // `Space`: egui presses the focused button on `Space` as well as
        // `Enter` (`FAKE_PRIMARY_CLICKED`), so a `Space` reclaimed here would
        // type a space into the draft and move the focus off the decision
        // button before it could be pressed. Only the spacebar is excluded -
        // an ordinary letter still moves the typing to the prompt, and an IME
        // commit still reaches it, exactly as they do from a focused button.
        // This is read before reclamation, which is the point: reclaiming
        // moves the focus away first.
        let widget_owns_keys = crate::panels::question_widget::holds_keyboard(ctx).is_some()
            || crate::panels::plan_widget::holds_keyboard(ctx)
            || crate::panels::keyboard_owner::holds_keyboard(ctx);
        // Typing takes the focus only from nobody: never from another widget
        // or from under a modal, nor from a pane that keeps what is typed.
        // A focused button or slider keeps its own navigation keys (a slider
        // steps with the arrows); typing still moves to the prompt.
        let navigation = focused_id.is_none();
        if !focused
            && !other_focused
            && !modal_open
            && !crate::panels::keyboard_owner::holds_all_keys(ctx)
            && ctx.input(|i| types_into_prompt(&i.events, navigation, widget_owns_keys))
        {
            ctx.memory_mut(|m| m.request_focus(id));
            focused = true;
        }
        if !focused {
            if self.composer.is_composing() {
                self.composer = Composer::new();
            }
            // A text field that is not the prompt - an inline question
            // widget's answer field, say - owns its own typing, and with it its
            // IME composition: the Enter that confirms a composed word belongs
            // to the input method, so it must not also reach the control that
            // holds the focus. The field composer removes the keys the IME owns
            // for exactly that reason, and it must run here as well as under a
            // modal, or a composition's Enter would answer the question
            // mid-word (spec `userquestion` FR-023, FR-027).
            self.compose_for_field(ctx, other_focused);
            // A focused control of an inline question or plan widget, or of a
            // panel that offers its own actions (the Auto-fix pane's Check now
            // and its request cards), is a widget that owns its own keys, so
            // the router must not forward `Tab`, `Shift+Tab`, `Enter` or
            // `Space` to the App: they move and activate that control, and
            // forwarding them would also cycle agents and send the prompt's
            // draft (spec `userquestion` FR-023, TC-012). Anywhere else in the
            // widget the prompt still takes typed text, as it does from a
            // focused button (see `types_into_prompt` above).
            //
            // So is a divider between two panes. It is not part of
            // `widget_owns_keys`, because it has nothing to press: a `Space`
            // on it still goes to the prompt.
            if other_focused
                || widget_owns_keys
                || crate::panels::keyboard_owner::drag_only_focused(ctx)
            {
                return Focus::Widget {
                    has_selection: focused_has_selection(ctx),
                };
            }
            return Focus::Elsewhere;
        }
        let composer = &mut self.composer;
        let deferred = &mut self.deferred;
        ctx.input_mut(|input| {
            strip_carriage_returns(&mut input.events);
            if let Some(at) = app_key_after_edit(&input.events) {
                *deferred = input.events.split_off(at);
            }
            let processed = composer.process(&input.events, input.time);
            input.events = keep_with_ime_events(&input.events, &processed.events);
        });
        if !self.deferred.is_empty() {
            ctx.request_repaint();
        }
        let has_selection = egui::TextEdit::load_state(ctx, id)
            .and_then(|state| state.cursor.char_range())
            .is_some_and(|range| !range.is_empty());
        let (up_to_app, down_to_app) = history_keys_to_app(app);
        Focus::Prompt {
            has_selection,
            completion_open: completion_open(app),
            up_to_app,
            down_to_app,
            delete_to_app: app.show_memory && app.session.input.is_empty(),
            question_opens_shortcuts: app.shortcuts_panel_enabled && app.session.input.is_empty(),
        }
    }

    /// While a dialog's text field has the keyboard, remove the keys its
    /// input method owns (the Enter that confirms a word, the Backspace that
    /// edits marked text) before the router forwards them to the App; the
    /// IME events stay for the field's `TextEdit`. Otherwise forget any
    /// composition.
    fn compose_for_field(&mut self, ctx: &egui::Context, field_focused: bool) {
        if !field_focused {
            if self.field_composer.is_composing() {
                self.field_composer = Composer::new();
            }
            return;
        }
        let composer = &mut self.field_composer;
        ctx.input_mut(|input| {
            let processed = composer.process(&input.events, input.time);
            input.events = keep_with_ime_events(&input.events, &processed.events);
        });
    }

    /// Remove the IME's uncommitted (marked) text from the App's input
    /// buffer and end the composition.
    ///
    /// egui's `TextEdit` keeps the marked text inside the buffer, selected,
    /// while the IME composes. When a modal locks the prompt mid-composition
    /// the editor stops taking IME events, so that text would stay in
    /// `App::session.input` as if typed. It is removed when the editor's
    /// selection still holds exactly the composer's marked text, and the
    /// editor state is reset so it no longer treats the range as a
    /// composition. The platform IME is turned off with the prompt (it no
    /// longer asks for it), which drops its copy.
    fn drop_preedit(&mut self, ctx: &egui::Context, app: &mut App) {
        self.drop_preedit_of(ctx, app, prompt_id(ctx));
    }

    /// [`Self::drop_preedit`] for the prompt with this `id`.
    fn drop_preedit_of(&mut self, ctx: &egui::Context, app: &mut App, id: Id) {
        let preedit = self.composer.preedit().map(|p| p.text.to_owned());
        let range = egui::TextEdit::load_state(ctx, id).and_then(|state| state.cursor.char_range());
        self.composer = Composer::new();
        let (Some(preedit), Some(range)) = (preedit, range) else {
            return;
        };
        let (a, b) = (range.primary.index.0, range.secondary.index.0);
        let (start, end) = (a.min(b), a.max(b));
        let marked: String = app
            .session
            .input
            .chars()
            .skip(start)
            .take(end - start)
            .collect();
        if marked != preedit {
            return;
        }
        app.session.input = app
            .session
            .input
            .chars()
            .take(start)
            .chain(app.session.input.chars().skip(end))
            .collect();
        let mut state = egui::text_edit::TextEditState::default();
        state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(start))));
        state.store(ctx, id);
        app.input_edited(start);
    }
}

/// Whether the focused text field has a non-empty selection.
pub(crate) fn focused_has_selection(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.focused())
        .and_then(|id| egui::TextEdit::load_state(ctx, id))
        .and_then(|state| state.cursor.char_range())
        .is_some_and(|range| !range.is_empty())
}

/// Whether the frame holds input the prompt editor must apply: text, an IME
/// event, a paste, or an editing key ([`is_prompt_edit_key`]). A `Text`
/// that a Ctrl, Alt or Cmd chord typed belongs to the chord and does not
/// count (the router forwards or drops it).
///
/// When the prompt is unfocused, such input focuses it, so the editor types
/// it once and edits by grapheme; nothing reaches the App's char-based
/// editing, and a character with no key (a dead key, a layout character, an
/// IME commit) is not lost.
///
/// `navigation` says whether the cursor keys (arrows, Home, End) count:
/// not while another widget has the keyboard focus, which keeps them.
///
/// `widget_owns_space` excludes the spacebar for a focused control of an inline
/// question or plan widget. egui presses the focused button on `Space` as well
/// as `Enter`, so counting the spacebar as typing took the focus off that
/// button before egui could see the press, and the draft gained a space
/// instead of the plan getting a decision. A `Space` press is a single
/// [`Key::Char(' ')`] whose `Text` is that same space, so both the press and
/// its text must be skipped - skipping only the press would leave the text
/// behind to type the space anyway. Every other key keeps its ordinary
/// behaviour: a letter still moves the typing to the prompt, as it does from
/// any focused button.
fn types_into_prompt(events: &[Event], navigation: bool, widget_owns_space: bool) -> bool {
    let mut previous: Option<KeyInput> = None;
    for event in events {
        if let Some(key) = to_key_input(event) {
            if is_prompt_edit_key(key) && (navigation || !is_navigation_key(key)) {
                // The bare spacebar belongs to a focused inline-widget control
                // while one holds the keyboard; every other editing key still
                // takes the typing.
                if !(widget_owns_space && is_bare_space(key)) {
                    return true;
                }
                previous = Some(key);
                continue;
            }
            previous = Some(key);
            continue;
        }
        match event {
            Event::Paste(_) | Event::Ime(_) => return true,
            Event::Text(text) => {
                let chord_text = previous.is_some_and(|key| {
                    (key.mods.ctrl || key.mods.alt || key.mods.cmd) && is_key_text(key, text)
                });
                // The text a widget-owned spacebar press typed is that press's,
                // and it belongs to the widget's control rather than the draft.
                let widget_space_text = widget_owns_space
                    && previous.is_some_and(|key| is_bare_space(key) && is_key_text(key, text));
                if !chord_text && !widget_space_text {
                    return true;
                }
            }
            _ => {}
        }
        previous = None;
    }
    false
}

/// Whether `key` is the bare spacebar: the press egui reads as "activate the
/// focused control", and the one an inline widget's button owns.
fn is_bare_space(key: KeyInput) -> bool {
    key.key == Key::Char(' ') && !key.mods.ctrl && !key.mods.alt && !key.mods.cmd
}

/// Whether `key` only moves the cursor: an arrow, Home or End.
const fn is_navigation_key(key: KeyInput) -> bool {
    matches!(
        key.key,
        Key::Left | Key::Right | Key::Up | Key::Down | Key::Home | Key::End
    )
}

/// Whether Up and Down go to the App, as `(up, down)`: the TUI's
/// `HistoryUp` browses history from the first logical line and
/// `HistoryDown` from the last (otherwise they move between lines), both
/// browse while a history entry is shown, and the Memory panel takes them
/// whenever it is visible.
fn history_keys_to_app(app: &App) -> (bool, bool) {
    if app.session.history_index.is_some() || app.show_memory {
        return (true, true);
    }
    (
        app.cursor_on_first_logical_line(),
        app.cursor_on_last_logical_line(),
    )
}

/// Whether the App has an `@` mention or `/` command menu open.
fn completion_open(app: &App) -> bool {
    app.file_menu.is_some() || app.slash_menu.is_some()
}

/// Whether a menu of the prompt is open. They open above it.
pub(crate) fn has_menu(ctx: &egui::Context, app: &App) -> bool {
    completion_open(app) || attach_menu_open(ctx)
}

/// Remove `\r` from pasted text, as the TUI's paste does.
fn strip_carriage_returns(events: &mut [Event]) {
    for event in events {
        if let Event::Paste(text) = event
            && text.contains('\r')
        {
            text.retain(|c| c != '\r');
        }
    }
}

/// The index of the first key press the App handles for the prompt
/// ([`is_prompt_app_key`]) that follows an editing event in the same frame.
///
/// The router forwards that key before any widget runs, so the App would see
/// it before the text typed ahead of it; it waits for the next frame
/// instead. Every completion-menu key counts, since a menu can open from the
/// text typed ahead of it.
fn app_key_after_edit(events: &[Event]) -> Option<usize> {
    crate::keys::press_after_edit(events, |key| is_prompt_app_key(key, ANY_APP_KEY))
}

/// `events` without the ones the composer used, keeping the IME events.
///
/// `kept` is the composer's output: `events` in order, minus the IME events
/// and the keys, text and clipboard events the input method owns. The IME
/// events go back in for the `TextEdit`, which applies the composition.
fn keep_with_ime_events(events: &[Event], kept: &[Event]) -> Vec<Event> {
    let mut kept = kept.iter().peekable();
    events
        .iter()
        .filter(|event| {
            if kept.peek() == Some(event) {
                kept.next();
                true
            } else {
                matches!(event, Event::Ime(_))
            }
        })
        .cloned()
        .collect()
}

/// The editor state to put back while a right-click on the prompt is in
/// progress, from its press to its release, so the click leaves the
/// selection as it was.
///
/// # Arguments
///
/// * `ctx` - the frame's context.
/// * `before_press` - the editor's state from before this frame's right
///   press, if the right button was pressed this frame.
/// * `over_prompt` - whether the pointer is over the prompt.
///
/// # Returns
///
/// The state to restore this frame, if any.
fn keep_selection_through_right_click(
    ctx: &egui::Context,
    before_press: Option<egui::text_edit::TextEditState>,
    over_prompt: bool,
) -> Option<egui::text_edit::TextEditState> {
    let slot = window_slot(ctx, Id::unique("codemason_prompt_right_press"));
    if let Some(state) = before_press
        && over_prompt
    {
        ctx.data_mut(|d| d.insert_temp(slot, state));
    }
    let saved = ctx.data(|d| d.get_temp::<egui::text_edit::TextEditState>(slot))?;
    if !ctx.input(|i| i.pointer.button_down(egui::PointerButton::Secondary)) {
        // Released (this frame or earlier): restore once more, then forget.
        ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(slot));
    }
    Some(saved)
}

/// Draw the prompt editor over the App's input buffer, with the `@` mention
/// completions above it while the App has them open.
///
/// # Arguments
///
/// * `ui` - the ui to draw into.
/// * `app` - the App whose `session.input` the editor edits.
pub fn prompt_ui(ui: &mut egui::Ui, app: &mut App) {
    let id = prompt_id(ui.ctx());
    push_app_cursor(ui.ctx(), id, app.session.input_cursor);
    // The prompt's own context menu locks it (app-core takes every key),
    // but the editor stays interactive under it: egui drops the focus of a
    // non-interactive editor and paints a selection only while focused, so
    // the selection the menu acts on would vanish the moment the menu opens.
    let own_menu_open = app
        .context_menu
        .as_ref()
        .is_some_and(|menu| menu.pane == SelectionPane::Input);
    let editable = !crate::dialogs::locks_prompt(app)
        || own_menu_open
        || crate::dialogs::workflow_editor::has_just_come_up(ui.ctx(), app);
    let queued = app.session.input_queue.len();
    // egui's editor moves its cursor on any button press and drag, so a
    // right-click would drop the selection the context menu's Cut and Copy
    // act on: keep the editor's state from before the right press.
    let before_right_press = ui
        .input(|i| i.pointer.button_pressed(egui::PointerButton::Secondary))
        .then(|| egui::TextEdit::load_state(ui.ctx(), id))
        .flatten();
    attachments_row(ui, app);
    // The editor starts one row tall and grows with its text. Once the text
    // is taller than `MAX_ROWS` (or than the pane has room for) the editor
    // stops growing and scrolls. The text height is last frame's, so the
    // switch happens one frame after the text crosses the limit.
    let row_height = ui.text_style_height(&egui::TextStyle::Body);
    let max_height = (row_height * MAX_ROWS)
        .min(ui.available_height())
        .max(row_height);
    let text_height_slot = text_height_id(ui.ctx());
    let text_height: f32 = ui
        .ctx()
        .data(|data| data.get_temp(text_height_slot))
        .unwrap_or_default();
    let scrolls = text_height > max_height;
    let palette = crate::palette::palette_for(app, ui.ctx());
    // The room the Clear button at the field's right end takes: the field is
    // laid out the row's width less it, so the button is never pushed out of
    // the row.
    let clear_room =
        chip_dense_width(ui, ChipKind::Assist, None, CLEAR_LABEL) + ui.spacing().item_spacing.x;
    // The `+` button reports whether it was pressed; the menu is drawn after
    // the row, over it, anchored to the button.
    let mut attach_button: Option<egui::Response> = None;
    let mut controls = |ui: &mut egui::Ui| {
        attach_button = Some(prompt_controls(ui, &palette));
    };
    let counter = |ui: &mut egui::Ui| {
        if queued > 0 {
            // The TUI's queue counter before the prompt, e.g. "03>".
            ui.label(format!("{queued:02}>"));
        }
    };
    // Whether the Clear button at the field's right end was pressed. It is
    // acted on once the editor's own state has been carried back (see below),
    // so the cursor of the draft it clears cannot overwrite the new one.
    let mut clear_clicked = false;
    // `visible` is the part of the editor on screen: its own rectangle, or
    // the scroll area's viewport once it scrolls (the editor's rectangle then
    // extends above and below it).
    let (output, visible) = if scrolls {
        // A plain `horizontal` row is one text row tall; this row is given
        // the whole height budget for the scroll area to fill.
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), max_height),
            egui::Layout::left_to_right(egui::Align::TOP),
            |ui| {
                controls(ui);
                counter(ui);
                let room = (ui.available_width() - clear_room).max(0.0);
                let scrolled = egui::ScrollArea::vertical()
                    .id_salt("prompt_scroll")
                    .max_height(max_height)
                    .max_width(room)
                    .auto_shrink(false)
                    .show(ui, |ui| editor(ui, app, id, editable, room));
                clear_clicked = clear_button(ui, &palette);
                (scrolled.inner, scrolled.inner_rect)
            },
        )
        .inner
    } else {
        let output = ui
            .horizontal(|ui| {
                controls(ui);
                counter(ui);
                let room = (ui.available_width() - clear_room).max(0.0);
                let output = editor(ui, app, id, editable, room);
                clear_clicked = clear_button(ui, &palette);
                output
            })
            .inner;
        let rect = output.response.response.rect;
        (output, rect)
    };
    let visible_height = visible.height();
    let visible_height_slot = visible_height_id(ui.ctx());
    ui.ctx().data_mut(|data| {
        data.insert_temp(text_height_slot, output.galley.size().y);
        data.insert_temp(visible_height_slot, visible_height);
    });
    // No visible label: the hint text names the field on screen, and the
    // accessible name is set on the editor itself.
    ui.ctx()
        .accesskit_node_builder(output.response.response.id, |node| {
            node.set_label(PROMPT_LABEL);
        });
    apply_editor_output(ui, app, id, &output, before_right_press, editable);
    if clear_clicked && editable {
        app.session.input.clear();
        // Moves the cursor to the start and closes the `/` and `@` menus opened
        // for the draft that is gone. It runs after the editor's cursor was
        // carried back, so that cursor cannot put the old position back, and
        // the repaint shows the empty field at once.
        app.input_edited(0);
        ui.ctx().request_repaint();
    }
    if editable {
        completion_popup(ui, app, visible);
    }
    // The `+` menu is drawn last so it lies over the field it belongs to.
    if attach_menu_open(ui.ctx())
        && let Some(button) = attach_button.as_ref()
    {
        attach_menu(ui, app, button.rect, &palette);
    } else if attach_menu_open(ui.ctx()) {
        // The button was not drawn this frame (another pane took the prompt's
        // place); close the menu rather than leave it floating with no anchor.
        set_attach_menu_open(ui.ctx(), false);
    }
}

/// Draw the buttons left of the field: scroll to bottom, collapse all, and
/// the attach menu's `+`, which toggles the menu.
///
/// # Returns
///
/// The `+` button's response, which the menu is anchored to.
fn prompt_controls(ui: &mut egui::Ui, palette: &Palette) -> egui::Response {
    // Left of the field and first in the row, so they never move when the
    // queue counter appears, and their row stays one text row tall.
    if icon_button_inline(
        ui,
        &palette,
        IconButtonKind::Standard,
        Icon::ArrowDownward,
        SCROLL_TO_BOTTOM_LABEL,
        None,
    )
    .clicked()
    {
        crate::panels::messages::scroll_to_bottom(ui.ctx());
    }
    if icon_button_inline(
        ui,
        &palette,
        IconButtonKind::Standard,
        Icon::UnfoldLess,
        COLLAPSE_ALL_LABEL,
        None,
    )
    .clicked()
    {
        crate::panels::messages::collapse_all(ui.ctx());
    }
    // Immediately left of the field, last in the row: the attach menu.
    // It is drawn whether or not the prompt is editable, so the field
    // never shifts, but it opens no menu while a dialog owns the window.
    let button = icon_button_inline(
        ui,
        &palette,
        IconButtonKind::Standard,
        Icon::Add,
        ATTACH_MENU_LABEL,
        attach_menu_open(ui.ctx()).then_some(true),
    );
    if button.clicked() {
        let open = !attach_menu_open(ui.ctx());
        set_attach_menu_open(ui.ctx(), open);
    }
    button
}

/// Draw the Clear button at the right end of the field's row.
///
/// The button is drawn whether or not there is anything to clear, so the field
/// keeps its width as the draft is typed.
///
/// # Arguments
///
/// * `ui` - the row's ui.
/// * `palette` - the colours.
///
/// # Returns
///
/// `true` when it was pressed; the caller empties the draft.
fn clear_button(ui: &mut egui::Ui, palette: &Palette) -> bool {
    // A dense chip is click-only, so it never shares the prompt's Enter: a
    // focused button would send the draft it is about to clear.
    chip_dense(ui, palette, ChipKind::Assist, None, CLEAR_LABEL).clicked()
}

/// Carry this frame's editor `output` back to the App: the caret, an edit,
/// and a right-click that opens the input's context menu. A right press
/// keeps the selection from `before_right_press`.
fn apply_editor_output(
    ui: &egui::Ui,
    app: &mut App,
    id: Id,
    output: &egui::text_edit::TextEditOutput,
    before_right_press: Option<egui::text_edit::TextEditState>,
    editable: bool,
) {
    // `output.cursor_range` is filled only by the keyboard-event path; a mouse
    // click moves the caret in `state.cursor` instead, so read that.
    let mut cursor = output
        .state
        .cursor
        .char_range()
        .map(|range| range.primary.index.0);
    if let Some(state) = keep_selection_through_right_click(
        ui.ctx(),
        before_right_press,
        output.response.response.contains_pointer(),
    ) {
        cursor = state.cursor.char_range().map(|range| range.primary.index.0);
        state.store(ui.ctx(), id);
    }
    if output.response.response.changed() {
        app.input_edited(cursor.unwrap_or(app.session.input_cursor));
    } else if let Some(cursor) = cursor {
        app.session.input_cursor = cursor;
    }
    if editable && output.response.response.secondary_clicked() {
        // A right-click opens app-core's Cut/Copy/Paste menu over the
        // input; its items act on this editor's selection.
        let has_selection = egui::TextEdit::load_state(ui.ctx(), id)
            .and_then(|state| state.cursor.char_range())
            .is_some_and(|range| !range.is_empty());
        crate::dialogs::context_menu::open(ui.ctx(), app, SelectionPane::Input, has_selection);
    }
}

/// The `+` button's menu, drawn above the button at `anchor`.
///
/// It holds the two entries the prompt offers for adding material to the next
/// message: **add files or pictures** opens the window's file dialog and
/// attaches what is chosen (an image as an image part, anything else as an `@`
/// reference), and **add folder** opens the folder dialog and names the folder
/// in the prompt. Both run through [`files::request`], so the shell opens the
/// same native dialogs the ribbon's **Insert > Images** does.
///
/// A click outside the menu, or Esc, closes it without choosing anything. The
/// Esc is consumed in [`close_attach_menu_on_escape`] before the key router
/// sees it, so dismissing the menu never stops the running turn. The prompt
/// keeps its own keyboard while the menu is open, so typing continues to reach
/// it.
///
/// # Arguments
///
/// * `ui` - the ui the prompt was drawn in (the menu is drawn in a foreground
///   `Area`, so it is not clipped by the pane).
/// * `app` - the App, whose current session gets what is chosen.
/// * `anchor` - the `+` button's rectangle; the menu's bottom-left sits at its
///   top-left, so it opens upwards from the dock's bottom edge.
/// * `palette` - the colours.
fn attach_menu(ui: &mut egui::Ui, app: &App, anchor: egui::Rect, palette: &Palette) {
    let ctx = ui.ctx().clone();
    // Above the button: the prompt sits on the dock's bottom edge, so a menu
    // below it would open off screen.
    let at = egui::pos2(anchor.left(), anchor.top() - ATTACH_MENU_GAP);
    let mut chosen: Option<FileIntent> = None;
    let area = egui::Area::new(attach_menu_id(&ctx).with("surface"))
        .order(egui::Order::Foreground)
        .fixed_pos(at)
        .pivot(egui::Align2::LEFT_BOTTOM)
        .show(&ctx, |ui| {
            menu_frame(palette).show(ui, |ui| {
                ui.set_min_width(ATTACH_MENU_MIN_WIDTH);
                ui.spacing_mut().item_spacing.y = 0.0;
                let inner = ui.vertical(|ui| {
                    if menu_item(ui, palette, Some(Icon::Image), ADD_FILES_LABEL, None).clicked() {
                        chosen = Some(FileIntent::AttachFiles);
                    }
                    if menu_item(ui, palette, Some(Icon::NewFolder), ADD_FOLDER_LABEL, None)
                        .clicked()
                    {
                        chosen = Some(FileIntent::AttachFolder);
                    }
                });
                inner.response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Menu, true, ATTACH_MENU_SURFACE_LABEL)
                });
            });
        });
    let mut close = chosen.is_some();
    if let Some(intent) = chosen {
        files::request(&ctx, app, intent);
    } else {
        // A press anywhere outside the menu closes it. Esc is taken earlier,
        // in `prepare`, so it cannot also stop the running turn.
        let outside = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|pos| !area.response.rect.contains(pos) && !anchor.contains(pos))
        });
        close = outside;
    }
    if close {
        set_attach_menu_open(&ctx, false);
        ctx.request_repaint();
    }
}

/// Move the editor's cursor to the App's when the App moved it.
fn push_app_cursor(ctx: &egui::Context, id: Id, cursor: usize) {
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    if state.cursor.char_range().map(|range| range.primary.index.0) != Some(cursor) {
        state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(cursor))));
        state.store(ctx, id);
    }
}

/// The App's open completion menu, `@` mentions or `/` commands, in a
/// popup above the prompt at `anchor`. A click accepts an entry as Tab does.
fn completion_popup(ui: &egui::Ui, app: &mut App, anchor: egui::Rect) {
    let palette = crate::palette::palette_for(app, ui.ctx());
    let clicked = if let Some(menu) = app.file_menu.as_ref() {
        let rows: Vec<(&str, &str)> = menu
            .matches
            .iter()
            .map(|m| (m.display.as_str(), ""))
            .collect();
        // A browser row leads with what the entry is, so a folder and a file
        // read apart at a glance.
        let icons: Vec<Icon> = menu
            .matches
            .iter()
            .map(|m| {
                if m.display == codemason_app_core::app::BACK_TO_FUZZY {
                    Icon::Search
                } else if m.is_dir {
                    Icon::FolderOpen
                } else {
                    Icon::Read
                }
            })
            .collect();
        let shown = CompletionList {
            label: MENTION_LABEL,
            rows: &rows,
            icons: &icons,
            selected: menu.selected,
            empty: "No matching files",
            shape: CompletionShape::Mentions,
        };
        shown.show(ui, anchor, &palette)
    } else if let Some(menu) = app.slash_menu.as_ref() {
        let rows: Vec<(&str, &str)> = menu
            .matches
            .iter()
            .map(|m| (m.trigger.as_str(), m.description.as_str()))
            .collect();
        let shown = CompletionList {
            label: SLASH_LABEL,
            rows: &rows,
            icons: &[],
            selected: menu.selected,
            empty: "No matching commands",
            shape: CompletionShape::Commands,
        };
        shown.show(ui, anchor, &palette)
    } else {
        // The popup is gone: a reopened popup is a fresh listing, so the scroll
        // marker goes with it. Otherwise reopening the same menu kept its last
        // wheel position and the highlighted top row could be off screen.
        let slot = completion_scrolled_to(ui.ctx());
        ui.ctx().data_mut(|d| d.remove::<CompletionMarker>(slot));
        None
    };
    let Some(i) = clicked else {
        return;
    };
    if let Some(menu) = app.file_menu.as_mut() {
        menu.selected = i;
        let _ = app.accept_file_menu_selection(); // INTENTIONAL: acceptance flag, not a fallible error
    } else if let Some(menu) = app.slash_menu.as_mut() {
        menu.selected = i;
        let _ = app.accept_slash_menu_selection(); // INTENTIONAL: acceptance flag, not a fallible error
    }
    let id = prompt_id(ui.ctx());
    ui.memory_mut(|m| m.request_focus(id));
    ui.ctx().request_repaint();
}

/// How a completion list draws its rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CompletionShape {
    /// `@` mentions: the project browser, one path per row, each with a
    /// folder, file or search icon, [`MENTION_WIDTH_FACTOR`] of the prompt's
    /// width.
    Mentions,
    /// `/` commands: a two-column table of trigger and description,
    /// [`SLASH_WIDTH_FACTOR`] of the prompt's width.
    Commands,
}

/// One completion list as drawn: its rows, the highlighted one, the first row
/// in view and how the rows are laid out.
struct CompletionList<'a> {
    label: &'static str,
    /// Each row: the lead text (a file name, a command's trigger) and, for a
    /// [`CompletionShape::Commands`] table, its description. A mention's
    /// second column is empty.
    rows: &'a [(&'a str, &'a str)],
    /// The lead icon of each row, one per row, for a shape that shows them. A
    /// [`CompletionShape::Commands`] table draws none.
    icons: &'a [Icon],
    selected: usize,
    empty: &'static str,
    shape: CompletionShape,
}

/// Where the drawn completion popup's own scroll state lives, so the popup
/// follows the highlight only when what it is showing changed.
fn completion_scrolled_to(ctx: &egui::Context) -> Id {
    window_slot(ctx, Id::unique("codemason_completion_scrolled_to"))
}

/// What the popup last scrolled for: the highlighted row, under the identity
/// of the rows it was highlighted in.
///
/// The index alone is not enough. Filtering to a different set of rows, opening
/// another folder, or reopening the popup all leave the highlight at the same
/// index, so a marker that compared only the index kept a wheel position from a
/// listing that was no longer on screen - and the selected row, back at 0, was
/// left above the visible rows of a list the user had only just opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CompletionMarker {
    /// The drawn rows, hashed: the same rows in the same order are the same
    /// listing, and any other rows are not.
    listing: u64,
    /// The highlighted row.
    selected: usize,
}

/// The identity of a completion list's rows, for [`CompletionMarker`].
///
/// # Arguments
///
/// * `rows` - the rows as drawn, lead text and detail.
///
/// # Returns
///
/// A hash of the row count and every row's text.
fn listing_hash(rows: &[(&str, &str)]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    rows.len().hash(&mut hasher);
    for (lead, detail) in rows {
        lead.hash(&mut hasher);
        detail.hash(&mut hasher);
    }
    hasher.finish()
}

impl CompletionList<'_> {
    /// Draw the list in a popup above `anchor`.
    ///
    /// The popup is a Material menu surface ([`menu_frame`]) of roomy list
    /// options ([`dense_icon_option`], [`ROOMY_HEIGHT`] each): the
    /// highlighted row is the selected option.
    ///
    /// Every row is drawn inside one scrolling area, so the wheel and the
    /// scrollbar scroll the whole list; the area is at least half the room
    /// between the prompt's top and the top of the window (or
    /// [`COMPLETION_MAX_ROWS`] rows, if taller) unless its rows fit in less,
    /// never more than that room, and it scrolls to keep the
    /// highlighted row in view when the highlight moves (Up/Down).
    ///
    /// The width follows the shape ([`CompletionShape`]): either is at most
    /// half the prompt's width ([`MENTION_WIDTH_FACTOR`],
    /// [`SLASH_WIDTH_FACTOR`]), clamped to the window so it never runs past
    /// either edge.
    ///
    /// # Arguments
    ///
    /// * `ui` - the ui the popup is anchored to; the popup floats over the
    ///   window.
    /// * `anchor` - the prompt's visible rectangle, which the popup sits above.
    /// * `palette` - the colours.
    ///
    /// # Returns
    ///
    /// The index of a clicked row, if any.
    fn show(&self, ui: &egui::Ui, anchor: egui::Rect, palette: &Palette) -> Option<usize> {
        let mut clicked = None;
        let ctx = ui.ctx();
        let window = ctx.content_rect();
        let width = self.pref_width(anchor, window);
        // The popup stops at the room above the prompt. Within it the list is
        // at least half that room ([`COMPLETION_MIN_ROOM_FRACTION`]) or
        // [`COMPLETION_MAX_ROWS`] rows, whichever is taller, and shrinks only
        // when its rows fit in less.
        let room = (anchor.top() - window.top() - COMPLETION_TOP_GAP).max(ROOMY_HEIGHT);
        let content = ROOMY_HEIGHT * self.rows.len().max(1) as f32;
        let target =
            (ROOMY_HEIGHT * COMPLETION_MAX_ROWS as f32).max(room * COMPLETION_MIN_ROOM_FRACTION);
        let max_height = content.min(target).min(room);
        // Scroll for the highlight only when it moved, or when the rows it is
        // highlighted in changed: a fresh listing puts the highlight back at
        // the top, and the wheel position of the listing that is no longer
        // drawn must not leave that row off screen.
        let marker = CompletionMarker {
            listing: listing_hash(self.rows),
            selected: self.selected,
        };
        let slot = completion_scrolled_to(ctx);
        let scrolled_to = ctx.data_mut(|d| {
            let last = d.get_temp::<CompletionMarker>(slot);
            d.insert_temp(slot, marker);
            last != Some(marker)
        });
        // The rows scroll under an id made from this one.
        let popup = window_slot(ctx, Id::unique("codemason_completion_popup"));
        egui::Area::new(popup)
            .order(egui::Order::Foreground)
            .fixed_pos(anchor.left_top())
            .pivot(egui::Align2::LEFT_BOTTOM)
            .show(ctx, |ui| {
                ui.set_width(width);
                menu_frame(palette).show(ui, |ui| {
                    let list = ui.vertical(|ui| {
                        // A command table shows its trigger with the leading
                        // slash; a mention list shows the path as it is.
                        let leads: Vec<String> = match self.shape {
                            CompletionShape::Mentions => Vec::new(),
                            CompletionShape::Commands => self
                                .rows
                                .iter()
                                .map(|(lead, _)| format!("/{lead}"))
                                .collect(),
                        };
                        // A table's command column is one width for every row,
                        // the widest trigger the list holds (capped so a long
                        // plugin command leaves the description room), so the
                        // descriptions line up down the table.
                        let lead_width = match self.shape {
                            CompletionShape::Mentions => 0.0,
                            CompletionShape::Commands => material::list::table_lead_width(
                                ui,
                                &leads.iter().map(String::as_str).collect::<Vec<_>>(),
                                width * SLASH_LEAD_FRACTION,
                            ),
                        };
                        // Only the rows in view are laid out: a directory of
                        // thousands of entries would otherwise build a widget
                        // and an accessibility node for every one of them each
                        // frame, for at most [`COMPLETION_MAX_ROWS`] rows on
                        // screen.
                        let mut row = |ui: &mut egui::Ui, i: usize| {
                            let (lead, detail) = self.rows[i];
                            let selected = i == self.selected;
                            let shown = match self.shape {
                                CompletionShape::Mentions => material::list::dense_icon_option(
                                    ui,
                                    palette,
                                    0.0,
                                    self.icons.get(i).copied(),
                                    lead,
                                    selected,
                                    ROOMY_HEIGHT,
                                ),
                                CompletionShape::Commands => material::list::dense_table_option(
                                    ui,
                                    palette,
                                    material::list::TABLE_INDENT,
                                    &material::list::TableOption {
                                        lead: leads.get(i).map_or(lead, String::as_str),
                                        detail,
                                        lead_width,
                                        selected,
                                        height: ROOMY_HEIGHT,
                                    },
                                ),
                            };
                            if shown.clicked() {
                                clicked = Some(i);
                            }
                        };
                        if self.rows.is_empty() {
                            crate::dialogs::material_hint(ui, palette, self.empty);
                        } else {
                            // The rows sit flush, as table rows do, so a row
                            // and its gap are exactly [`ROOMY_HEIGHT`] - which
                            // is what `show_rows` assumes when it decides which
                            // rows are in view.
                            ui.spacing_mut().item_spacing.y = 0.0;
                            let mut area = egui::ScrollArea::vertical()
                                .id_salt(self.label)
                                .min_scrolled_height(max_height)
                                .max_height(max_height)
                                .auto_shrink([false, false]);
                            // The highlight moved, or the rows changed under it:
                            // scroll it back into view in one step. A requested
                            // rect would be animated over several frames, and
                            // the offset is exactly computable here because every
                            // row is one `ROOMY_HEIGHT`.
                            if scrolled_to {
                                let view = max_height / ROOMY_HEIGHT;
                                let top = (self.selected as f32)
                                    .min((self.rows.len() as f32 - view).max(0.0));
                                area = area.vertical_scroll_offset((top * ROOMY_HEIGHT).max(0.0));
                            }
                            area.show_rows(ui, ROOMY_HEIGHT, self.rows.len(), |ui, range| {
                                for i in range {
                                    row(ui, i);
                                }
                            });
                        }
                    });
                    list.response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::ListBox, true, self.label)
                    });
                });
            });
        clicked
    }

    /// The popup's width in points for this shape, clamped to the window.
    ///
    /// Both shapes take at most half the prompt's width, so the popup covers
    /// no more than half the field it belongs to and the draft stays readable
    /// beside it.
    ///
    /// # Arguments
    ///
    /// * `anchor` - the prompt's visible rectangle.
    /// * `window` - the window's content rectangle.
    ///
    /// # Returns
    ///
    /// The width the popup is drawn at.
    fn pref_width(&self, anchor: egui::Rect, window: egui::Rect) -> f32 {
        // Both shapes take at most half the prompt's width, so neither covers
        // the draft, and neither runs past the window's own edges.
        let factor = match self.shape {
            CompletionShape::Mentions => MENTION_WIDTH_FACTOR,
            CompletionShape::Commands => SLASH_WIDTH_FACTOR,
        };
        (anchor.width() * factor).min(window.width())
    }
}

/// The images staged for the next message (a paste, `Alt+V`, or the file
/// dialog), as thumbnails above the prompt, each with a close mark that
/// drops it again.
///
/// The strip is one scrolling row, so many attachments stay above the prompt
/// instead of pushing the editor off the pane.
///
/// A double click on a thumbnail, or Enter while it has the focus, shows that
/// image at full size in the same view a transcript image opens
/// ([`crate::dialogs::image_view`]).
///
/// A close mark's click and a picture's enlarge request are collected while
/// the strip is drawn and applied after the row, so the list is never mutated
/// under its own iteration.
fn attachments_row(ui: &mut egui::Ui, app: &mut App) {
    if app.session.pending_attachments.is_empty() {
        return;
    }
    let palette = crate::palette::palette_for(app, ui.ctx());
    let mut removed = None;
    let mut enlarged = None;
    egui::ScrollArea::horizontal()
        .id_salt("prompt_attachments")
        .max_height(THUMBNAIL_STRIP_HEIGHT)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                for (index, path) in app.session.pending_attachments.iter().enumerate() {
                    let name = attachment_name(path);
                    let shown = material::thumbnail::thumbnail(
                        ui,
                        &palette,
                        &crate::image_load::file_uri(path),
                        &name,
                        material::thumbnail::SIZE,
                    );
                    if shown.close.clicked() {
                        removed = Some(index);
                    }
                    if shown.enlarge {
                        enlarged = Some(path.clone());
                    }
                }
            })
            .response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::List, true, ATTACHMENTS_LABEL));
        });
    // A gap between the thumbnails and the editor below them.
    ui.add_space(crate::metrics::space::SM);
    if let Some(index) = removed {
        app.remove_pending_attachment(index);
    }
    if let Some(path) = enlarged {
        crate::dialogs::image_view::open(ui.ctx(), ImageRef::file(&path));
    }
}

/// An attachment's display name: its file name, or its whole path when it
/// has none.
fn attachment_name(path: &std::path::Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}
