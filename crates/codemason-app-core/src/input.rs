//! Keyboard input handling for the TUI and GUI.
//!
//! Maps frontend-neutral key presses ([`KeyInput`]) to high-level [`InputAction`]s, handling both
//! normal editing mode and the permission dialog intercept.

use crate::input_event::{Key, KeyInput, Modifiers};
use codemason_types::ThinkingLevel;
use codemason_types::caret::CaretEdit;

use crate::app::{
    App, ConfiguredProvider, ContextAction, ModelPickerEntry, PROVIDER_LIST, ProviderSetupStep,
    ProviderSource,
};
use crate::text_utils::is_ollama_family;
use codemason_llm::providers::router_config::Tier;

/// Returns `true` when `key` is one of the always-on global quit keys:
/// `Ctrl+C` (arm quit, or copy when a keyboard selection is active) or
/// `Ctrl+D` (confirm quit).
///
/// The quit keys are handled before any modal interception so they work from
/// every screen. `App::handle_key` intercepts a handful of overlays
/// (the run-cost banner and the history/config-save pickers) *before*
/// delegating to [`handle_key`]; it consults this predicate so a quit key
/// falls through to the normal handler and behaves identically no matter which
/// overlay is active (LOW-6). Keeping the classification in one place means the
/// global handler and the pre-dialog guard cannot drift.
pub fn is_global_quit_key(key: KeyInput) -> bool {
    matches!(key.key, Key::Char('c') | Key::Char('d')) && key.mods.contains(Modifiers::CTRL)
}

/// A high-level action produced by interpreting a key event.
#[derive(Debug)]
pub enum InputAction {
    /// Submit the input buffer as a user message.
    SendMessage(String),
    /// Run a shell command (input started with `!`) and ask the model to
    /// review the output for errors.
    BangCommand(String),
    /// Exit the application.
    Quit,
    /// Confirm guarded keyboard quit (Ctrl+D after Ctrl+C).
    ConfirmQuit,
    /// Scroll the message view upward.
    ScrollUp,
    /// Scroll the message view downward.
    ScrollDown,
    /// Scroll the log panel upward.
    LogScrollUp,
    /// Scroll the log panel downward.
    LogScrollDown,
    /// Scroll active output view upward.
    OutputViewPageUp,
    /// Scroll active output view downward.
    OutputViewPageDown,
    /// Jump active output view to the start.
    OutputViewToStart,
    /// Jump active output view to the end.
    OutputViewToEnd,
    /// Recall the previous entry from input history.
    HistoryUp,
    /// Recall the next entry from input history.
    HistoryDown,
    /// Move the cursor left within the input line.
    MoveCursorLeft,
    /// Move the cursor right within the input line.
    MoveCursorRight,
    /// Move the cursor to the start of the input line.
    MoveCursorHome,
    /// Move the cursor to the end of the input line.
    MoveCursorEnd,
    /// Move the cursor one word left.
    MoveCursorWordLeft,
    /// Move the cursor one word right.
    MoveCursorWordRight,
    /// Delete the character under the cursor.
    Delete,
    /// Delete the previous word.
    DeletePrevWord,
    /// Delete from cursor to end of line.
    DeleteToLineEnd,
    /// Clear entire line.
    ClearLine,
    /// Cycle to the next configured agent.
    SwitchAgent,
    /// Execute a `/`-prefixed command.
    SlashCommand(String),
    /// Cancel the currently running agent (Esc or Ctrl+X while processing).
    CancelAgent,
    /// Confirm a pending forcecleanup modal (Enter -> confirm).
    ConfirmForceCleanup,
    /// Cancel a pending forcecleanup modal (Esc -> cancel).
    CancelForceCleanup,
    /// Accept a pending rollback offer (Enter -> restore the pre-loop
    /// snapshot, FR-020 / T-013).
    ConfirmRollback,
    /// Decline a pending rollback offer (Esc -> keep the loop's changes,
    /// FR-020 / T-013).
    CancelRollback,
    /// Confirm the router save confirmation modal (Enter -> save).
    ConfirmRouterSave,
    /// Cancel the router save confirmation modal (Esc -> cancel).
    CancelRouterSave,
    /// Confirm the `Clear the input queue?` dialog's `Yes` option (spec
    /// `inputqueue` FR-033, FR-036).
    ConfirmQueueClear,
    /// Dismiss the `Clear the input queue?` dialog: the `No` option or `Esc`.
    /// Leaves the queue unchanged (spec `inputqueue` FR-035).
    CancelQueueClear,
    /// Dismiss the single-button notice dialog (`Enter` or `Esc`). It only
    /// reports a message, so there is nothing to confirm.
    DismissNotice,
    /// Confirm the `Merge the request?` dialog's `Merge` option: the Agent
    /// ribbon's **Merge it** press then reads and merges the request it named.
    ConfirmMergeIt,
    /// Dismiss the `Merge the request?` dialog (`Cancel` or `Esc`). Nothing is
    /// sent to the forge.
    CancelMergeIt,
    /// Confirm the `Clear this project's memory?` dialog's `Yes` option
    /// (opened by `/memory clear`).
    ConfirmMemoryClear,
    /// Dismiss the `Clear this project's memory?` dialog: the `No` option or
    /// `Esc`. Leaves memory unchanged.
    CancelMemoryClear,
    /// Confirm the `Prune messages older than N days?` dialog's `Yes` option
    /// (opened by `/db prune`).
    ConfirmDbPrune,
    /// Dismiss the `Prune messages older than N days?` dialog: the `No` option
    /// or `Esc`. Leaves the database unchanged.
    CancelDbPrune,
    /// Confirm the `Delete every compaction summary?` dialog's `Yes` option
    /// (opened by `/compact prune --all`).
    ConfirmCompactPrune,
    /// Dismiss the `Delete every compaction summary?` dialog: the `No` option
    /// or `Esc`. Leaves the stored summaries unchanged.
    CancelCompactPrune,
    /// Confirm the quit confirmation dialog's `Quit` option: the app stops
    /// (`App::is_running` becomes `false`), as `/quit` used to do directly.
    ConfirmQuitApp,
    /// Dismiss the quit confirmation dialog: the `Cancel` option or `Esc`.
    /// Leaves the app running.
    CancelQuitApp,
    /// Cycle focus to the next teammate (Alt+Down).
    FocusNextTeammate,
    /// Cycle focus to the previous teammate (Alt+Up).
    FocusPrevTeammate,
    /// Insert a literal newline at cursor (Shift+Enter - multiline input).
    InsertNewline,
    /// Select all input text (Ctrl+A).
    SelectAll,
    /// Extend keyboard selection one character to the left (Shift+Left).
    SelectCharLeft,
    /// Extend keyboard selection one character to the right (Shift+Right).
    SelectCharRight,
    /// Extend keyboard selection one word to the left (Ctrl+Shift+Left).
    SelectWordLeft,
    /// Extend keyboard selection one word to the right (Ctrl+Shift+Right).
    SelectWordRight,
    /// Copy the active keyboard selection to the clipboard (Ctrl+C when selection active).
    CopyToClipboard,
    /// Cut the active keyboard selection to the clipboard (Ctrl+X).
    CutToClipboard,
    /// Paste text from the clipboard at the cursor (Ctrl+V).
    PasteFromClipboard,
    /// Toggle the log panel visibility (Alt+L).
    ToggleLog,
    /// Toggle the Tasks panel visibility (Alt+I).
    ToggleTasksPanel,
    /// Toggle the Memory side panel visibility (Alt+M).
    ToggleMemory,
    /// Move the Memory panel cursor up.
    MemoryCursorUp,
    /// Move the Memory panel cursor down.
    MemoryCursorDown,
    /// Open the selected memory in a full overlay.
    OpenMemoryView,
    /// Prompt to delete the selected memory (shows confirmation).
    PromptMemoryDelete,
    /// Confirm the pending memory delete (Enter on confirmation dialog).
    ConfirmMemoryDelete,
    /// Cancel the pending memory delete (Esc on confirmation dialog).
    CancelMemoryDelete,
    /// Scroll the memory view overlay upward.
    MemoryViewPageUp,
    /// Scroll the memory view overlay downward.
    MemoryViewPageDown,
    /// Jump the memory view overlay to the start.
    MemoryViewToStart,
    /// Jump the memory view overlay to the end.
    MemoryViewToEnd,
    /// Scroll the memory view overlay up by one line.
    MemoryViewLineUp,
    /// Scroll the memory view overlay down by one line.
    MemoryViewLineDown,
    /// Toggle autopilot mode (Alt+O).
    ToggleAutopilot,
    /// Toggle the Context side panel visibility (Alt+C).
    ToggleContextPanel,
    /// Toggle the Auto-fix side panel visibility (Alt+X).
    ToggleAutofixPanel,
    /// Toggle YOLO mode (Alt+Y).
    ToggleYolo,
    /// Toggle edit-operation logging (Alt+E).
    ToggleEditLog,
    /// Toggle GCF tool-result encoding (Alt+G).
    ToggleGcf,
    /// Open the queue-control menu overlay (Alt+Q) - spec `inputqueue` FR-021.
    OpenQueueMenu,
    /// Scroll the research markdown viewer up.
    ResearchViewPageUp,
    /// Scroll the research markdown viewer down.
    ResearchViewPageDown,
    /// Jump the research markdown viewer to the start.
    ResearchViewToStart,
    /// Jump the research markdown viewer to the end.
    ResearchViewToEnd,
    /// Scroll the research markdown viewer up by one line.
    ResearchViewLineUp,
    /// Scroll the research markdown viewer down by one line.
    ResearchViewLineDown,
}

/// Translate a [`KeyInput`] into an optional [`InputAction`].
///
/// When a permission dialog is active, only `y` / `a` / `n` keys are handled
/// (publishing a permission reply). When the provider setup dialog is active,
/// keys are routed to the dialog. When the slash-command menu is active,
/// arrow keys navigate and Enter selects. Otherwise normal editing and
/// navigation keys are processed.
///
/// # Examples
///
/// ```rust,no_run
/// # use codemason_app_core::input_event::{Key, KeyInput, Modifiers};
/// # use codemason_app_core::app::App;
/// # use codemason_app_core::input::handle_key;
/// # async fn example(app: &mut App) {
/// let key = KeyInput {
///     key: Key::Enter,
///     mods: Modifiers::NONE,
/// };
/// if let Some(action) = handle_key(app, key).await {
///     println!("Action: {action:?}");
/// }
/// # }
/// ```
///
/// Key releases are filtered out by the frontend before conversion to a
/// [`KeyInput`], so every key reaching this function is a press.
pub async fn handle_key(app: &mut App, key: KeyInput) -> Option<InputAction> {
    // The quit confirmation holds the keyboard: every key is an answer to it
    // (or swallowed), including Ctrl+C/Ctrl+D, so a second quit chord cannot
    // re-arm the question the user is already answering.
    if let KeyResult::Done(action) = quit_confirm_key(app, key) {
        return action;
    }
    // Always check for quit commands first, before any modal interception.
    // This ensures Ctrl+C (arm quit) and Ctrl+D (confirm quit) work globally.
    if let KeyResult::Done(action) = global_quit_key(app, key) {
        return action;
    }
    if let KeyResult::Done(action) = priority_confirm_key(app, key) {
        return action;
    }
    if let KeyResult::Done(action) = browse_panel_key(app, key) {
        return action;
    }
    if let KeyResult::Done(action) = queue_overlay_key(app, key).await {
        return action;
    }
    if let KeyResult::Done(action) = dialog_key(app, key).await {
        return action;
    }
    if let KeyResult::Done(action) = permission_key(app, key) {
        return action;
    }
    if let KeyResult::Done(action) = choice_confirm_key(app, key) {
        return action;
    }
    if let KeyResult::Done(action) = pending_decision_key(app, key) {
        return action;
    }
    if let KeyResult::Done(action) = external_editor_key(app, key) {
        return action;
    }
    if let KeyResult::Done(action) = input_menu_key(app, key) {
        return action;
    }
    if let KeyResult::Done(action) = viewer_key(app, key) {
        return action;
    }

    // Session sidebar (spec MULTISESSION M5): its global shortcuts, and every
    // key while it has focus, after all modal dialogs had their chance.
    if crate::sessions_sidebar_state::handle_key(app, key) {
        return None;
    }

    prompt_key(app, key)
}

/// Outcome of offering a key to one state in [`handle_key`]'s precedence
/// chain.
///
/// A state that owns the key returns [`KeyResult::Done`] carrying the action
/// [`handle_key`] must return as-is (`None` when the key is swallowed). A state
/// that is not active returns [`KeyResult::Pass`], so [`handle_key`] offers the
/// key to the next state in order. Helpers that run only once their state is
/// known to be active return the `Option<InputAction>` directly.
enum KeyResult {
    /// The key was consumed; return this action from [`handle_key`].
    Done(Option<InputAction>),
    /// The state is not active; offer the key to the next state.
    Pass,
}

/// Handle the always-on global quit keys (`Ctrl+C` / `Ctrl+D`).
///
/// # Arguments
/// * `app` - application state, read for an active keyboard selection.
/// * `key` - the key press.
///
/// # Returns
/// [`KeyResult::Done`] with `CopyToClipboard`, `Quit` or `ConfirmQuit` for a
/// quit key; [`KeyResult::Pass`] otherwise.
fn global_quit_key(app: &App, key: KeyInput) -> KeyResult {
    if is_global_quit_key(key) {
        if key.key == Key::Char('c') {
            // Copy if a keyboard selection is active; otherwise arm quit.
            if app.session.kb_select_anchor.is_some() {
                return KeyResult::Done(Some(InputAction::CopyToClipboard));
            }
            return KeyResult::Done(Some(InputAction::Quit));
        }
        return KeyResult::Done(Some(InputAction::ConfirmQuit));
    }
    KeyResult::Pass
}

/// Handle the confirmation modals that take precedence over every dialog:
/// memory delete, then router save.
///
/// # Arguments
/// * `app` - application state, read for the pending confirmations.
/// * `key` - the key press.
///
/// # Returns
/// [`KeyResult::Done`] while either confirmation is pending (every other key is
/// swallowed); [`KeyResult::Pass`] otherwise.
fn priority_confirm_key(app: &App, key: KeyInput) -> KeyResult {
    // If a memory delete confirmation modal is active, intercept Enter/Esc
    // before any other dialog so the confirmation always takes precedence.
    if app.pending_memory_delete.is_some() {
        return KeyResult::Done(match key.key {
            Key::Enter => Some(InputAction::ConfirmMemoryDelete),
            Key::Esc => Some(InputAction::CancelMemoryDelete),
            _ => None,
        });
    }

    // If a router save confirmation modal is active, intercept Enter/Esc
    // before any other dialog so the confirmation always takes precedence.
    if app.pending_router_save.is_some() {
        return KeyResult::Done(match key.key {
            Key::Enter => Some(InputAction::ConfirmRouterSave),
            Key::Esc => Some(InputAction::CancelRouterSave),
            _ => None,
        });
    }
    KeyResult::Pass
}

/// Route a key to whichever browse panel owns the keyboard: the plugin store,
/// the connector server-address prompt, the connector catalogue, then the
/// `/backend` switcher.
///
/// # Arguments
/// * `app` - application state; the open panel is mutated.
/// * `key` - the key press.
///
/// # Returns
/// `KeyResult::Done(None)` while any of these panels is open (every key is
/// consumed); [`KeyResult::Pass`] otherwise.
fn browse_panel_key(app: &mut App, key: KeyInput) -> KeyResult {
    // While the plugin-store browse panel is open it owns the keyboard. The
    // panel has three focusable panes (spec `pluginstores` FR-052): the left column
    // is split vertically into the category navigator (top) and the marketplace
    // navigator (bottom), with the result list to their right. `Tab`/`BackTab` cycle
    // forward/backward through `Results` -> `Categories` -> `Marketplaces` -> `Results`;
    // `Up`/`Down` move the focused pane's cursor and, for either navigator, apply the
    // highlighted filter immediately (FR-007, FR-008, FR-017, FR-052); `ENTER` over a
    // navigator applies the highlighted filter and focuses the result list without
    // installing anything, while `ENTER` over the result list keeps the existing
    // install behaviour (FR-010, FR-024); every other key is a text-field edit on the
    // search query - a printable character types where the caret sits, `Backspace`
    // removes one and leaves the panel open when the query is already empty, and `Esc`
    // drains the query then dismisses the panel (FR-007, FR-009, FR-017, FR-024).
    // Nothing here mutates the message input buffer or the input queue, and the field
    // stays locked. Placed before the queue modals so the panel has priority while it
    // is open.
    if app.plugin_store.is_some() {
        plugin_store_key(app, key);
        return KeyResult::Done(None);
    }

    // While the connector-catalogue browse panel (`/connectors claude`) is open
    // it owns the keyboard exactly as the plugin-store panel does. The panel has
    // three focusable panes: the category navigator (top of the left column), the
    // marketplace navigator (bottom of the left column), and the result list.
    // `Tab`/`BackTab` cycle focus through them; `Up`/`Down` move the focused
    // pane's cursor and, for either navigator, apply the highlighted filter
    // immediately; `ENTER` over a navigator applies its filter and returns focus
    // to the result list without installing anything, while `ENTER` over the
    // result list keeps the install behaviour; every other key is a text-field
    // edit on the search query - a printable character types where the caret
    // sits, `Backspace` removes one and leaves the panel open when the query is
    // already empty, and `Esc` drains the query then dismisses the panel. Nothing
    // here mutates the message input buffer or the input queue, and the field
    // stays locked.
    // While the connector catalogue's server-address prompt is open it owns the
    // keyboard: characters edit the address, Enter installs with it, Esc
    // cancels; every other key is swallowed.
    if app.connector_url_prompt_open() {
        connector_url_prompt_key(app, key);
        return KeyResult::Done(None);
    }
    if app.connector_store.is_some() {
        connector_store_key(app, key);
        return KeyResult::Done(None);
    }

    // While the `/backend` switcher panel (spec `openhands` FR-008) is open it
    // owns the keyboard: `Up`/`Down` move the block cursor, `Enter` switches the
    // active backend to the highlighted row, `s` opens the Sandboxes panel in its
    // place, and `Esc` dismisses the panel. Every other key is swallowed and the
    // input field stays locked.
    if app.backend_panel.is_some() {
        match key.key {
            Key::Up => app.backend_panel_move_up(),
            Key::Down => app.backend_panel_move_down(),
            Key::Enter => app.backend_panel_activate_selected(),
            Key::Char('s') => {
                app.close_backend_panel();
                app.open_sandbox_panel();
            }
            Key::Esc => app.close_backend_panel(),
            _ => {}
        }
        return KeyResult::Done(None);
    }

    // The dialog of the `DESK` switch: `Esc` closes it, and its own controls take the
    // other keys.
    if app.is_desk_open() {
        if key.key == Key::Esc {
            app.close_desk();
        }
        return KeyResult::Done(None);
    }

    // The Sandboxes panel: `Esc` withdraws the question before a deletion, then
    // closes the panel. The dialog's own controls take the other keys.
    if let Some(panel) = app.sandbox_panel.as_mut() {
        if key.key == Key::Esc {
            if panel.confirm_delete {
                panel.confirm_delete = false;
            } else {
                app.close_sandbox_panel();
            }
        }
        return KeyResult::Done(None);
    }
    KeyResult::Pass
}

/// The edit a key makes on a one-line text field the App edits, if it makes
/// one.
///
/// The search fields that live in app-core (the store panels' queries, the
/// connector server-address prompt, the sessions sidebar filter) are edited by
/// this router rather than by an `egui::TextEdit`, so the caret keys have to be
/// named here once for all of them: `Left`/`Right` move a character,
/// `Ctrl+Left`/`Ctrl+Right` a word, `Home`/`End` to an end, `Delete` removes the
/// character under the caret and `Ctrl+Backspace` the word before it. A
/// printable character, `Backspace` and `Ctrl+U`/`Ctrl+K` are edits too.
///
/// # Arguments
///
/// * `key` - the key pressed.
/// * `mods` - the modifiers held during the press.
///
/// # Returns
///
/// The edit to apply, or `None` when the key is not a text-field edit (it
/// belongs to the caller: `Enter`, `Esc`, `Tab`, the arrows that move a list).
pub(crate) fn caret_edit_of(key: Key, mods: Modifiers) -> Option<CaretEdit> {
    let ctrl = mods.contains(Modifiers::CTRL);
    let alt = mods.contains(Modifiers::ALT);
    // Alt and Cmd chords are window commands, never text: Alt+letter toggles a
    // panel and Cmd+letter is a menu shortcut.
    if alt || mods.contains(Modifiers::CMD) {
        return None;
    }
    match key {
        Key::Char(c) if !ctrl => Some(CaretEdit::Insert(c)),
        Key::Char('u') if ctrl => Some(CaretEdit::Clear),
        Key::Char('k') if ctrl => Some(CaretEdit::DeleteToEnd),
        Key::Char(_) => None,
        Key::Left if ctrl => Some(CaretEdit::WordLeft),
        Key::Right if ctrl => Some(CaretEdit::WordRight),
        Key::Left => Some(CaretEdit::Left),
        Key::Right => Some(CaretEdit::Right),
        Key::Home => Some(CaretEdit::Home),
        Key::End => Some(CaretEdit::End),
        Key::Backspace if ctrl => Some(CaretEdit::DeleteWordLeft),
        Key::Backspace => Some(CaretEdit::Backspace),
        Key::Delete => Some(CaretEdit::Delete),
        Key::Up
        | Key::Down
        | Key::Enter
        | Key::Esc
        | Key::Tab
        | Key::BackTab
        | Key::PageUp
        | Key::PageDown
        | Key::F(_)
        | Key::Other => None,
    }
}

/// Apply a key to the open plugin-store browse panel.
///
/// `Tab`/`BackTab` move focus, `Up`/`Down` move the focused pane, `ENTER`
/// applies or installs, `Esc` drains the query then closes, and everything else
/// edits the search query as a text field - `c` is a letter here, and
/// `Backspace` on an empty query does nothing.
///
/// # Arguments
/// * `app` - application state with `plugin_store` open; the panel is mutated.
/// * `key` - the key press. Unbound keys are swallowed.
fn plugin_store_key(app: &mut App, key: KeyInput) {
    match key.key {
        Key::Tab => app.plugin_store_focus_next(),
        Key::BackTab => app.plugin_store_focus_prev(),
        Key::Up => {
            if app.plugin_store_nav_focused() {
                app.plugin_store_category_move_up();
            } else if app.plugin_store_marketplace_focused() {
                app.plugin_store_marketplace_move_up();
            } else {
                app.plugin_store_move_up();
            }
        }
        Key::Down => {
            if app.plugin_store_nav_focused() {
                app.plugin_store_category_move_down();
            } else if app.plugin_store_marketplace_focused() {
                app.plugin_store_marketplace_move_down();
            } else {
                app.plugin_store_move_down();
            }
        }
        Key::Enter => {
            if app.plugin_store_nav_focused() {
                app.plugin_store_category_confirm();
            } else if app.plugin_store_marketplace_focused() {
                app.plugin_store_marketplace_confirm();
            } else {
                app.plugin_store_install_selected();
            }
        }
        // `Esc` is the dismiss key, which drains the query from its end so
        // repeated presses close the panel however the caret was left
        // (`plugin_store_esc_or_close`).
        Key::Esc => {
            app.plugin_store_esc_or_close();
        }
        // Everything else is a text-field edit on the search query: a printable
        // character types where the caret sits (so `c` is a letter here, not a
        // "clear the navigator" command), `Backspace` removes one and the caret
        // keys move it. The keys are swallowed like every other key here, so a
        // `Left` moves the query's caret instead of the prompt's. A `Backspace`
        // on an empty query edits nothing and leaves the panel open: only `Esc`
        // closes it.
        other => {
            if let Some(edit) = caret_edit_of(other, key.mods) {
                app.plugin_store_edit_query(edit);
            }
        }
    }
}

/// Apply a key to the open connector-catalogue server-address prompt.
///
/// # Arguments
/// * `app` - application state with the address prompt open; it is mutated.
/// * `key` - the key press. Unbound keys are swallowed.
fn connector_url_prompt_key(app: &mut App, key: KeyInput) {
    match key.key {
        Key::Enter => app.connector_url_prompt_submit(),
        Key::Esc => app.connector_url_prompt_cancel(),
        Key::Char(c) if !key.mods.contains(Modifiers::CTRL) => {
            app.connector_url_prompt_insert(&c.to_string());
        }
        // The address is a text field: the caret keys and the editing chords
        // belong to it, and are swallowed like every other key here.
        other => {
            if let Some(edit) = caret_edit_of(other, key.mods) {
                app.connector_url_prompt_edit(edit);
            }
        }
    }
}

/// Apply a key to the open connector-catalogue browse panel.
///
/// `Tab`/`BackTab` move focus, `Up`/`Down` move the focused pane, `ENTER`
/// applies or installs, `Esc` drains the query then closes, and everything else
/// edits the search query as a text field - `c` is a letter here, and
/// `Backspace` on an empty query does nothing.
///
/// # Arguments
/// * `app` - application state with `connector_store` open; it is mutated.
/// * `key` - the key press. Unbound keys are swallowed.
fn connector_store_key(app: &mut App, key: KeyInput) {
    match key.key {
        Key::Tab => app.connector_catalogue_focus_next(),
        Key::BackTab => app.connector_catalogue_focus_prev(),
        Key::Up => {
            if app.connector_catalogue_nav_focused() {
                app.connector_catalogue_category_move_up();
            } else if app.connector_catalogue_marketplace_focused() {
                app.connector_catalogue_marketplace_move_up();
            } else {
                app.connector_catalogue_move_up();
            }
        }
        Key::Down => {
            if app.connector_catalogue_nav_focused() {
                app.connector_catalogue_category_move_down();
            } else if app.connector_catalogue_marketplace_focused() {
                app.connector_catalogue_marketplace_move_down();
            } else {
                app.connector_catalogue_move_down();
            }
        }
        Key::Enter => {
            if app.connector_catalogue_nav_focused() {
                app.connector_catalogue_category_confirm();
            } else if app.connector_catalogue_marketplace_focused() {
                app.connector_catalogue_marketplace_confirm();
            } else {
                app.connector_catalogue_install_selected();
            }
        }
        // `Esc` is the dismiss key, which drains the query from its end so
        // repeated presses close the panel however the caret was left
        // (`connector_catalogue_esc_or_close`).
        Key::Esc => {
            app.connector_catalogue_esc_or_close();
        }
        // Everything else is a text-field edit on the search query: a printable
        // character types where the caret sits (so `c` is a letter here, not a
        // "clear the navigator" command), `Backspace` removes one and the caret
        // keys move it. The keys are swallowed like every other key here, so a
        // `Left` moves the query's caret instead of the prompt's. A `Backspace`
        // on an empty query edits nothing and leaves the panel open: only `Esc`
        // closes it.
        other => {
            if let Some(edit) = caret_edit_of(other, key.mods) {
                app.connector_catalogue_edit_query(edit);
            }
        }
    }
}

/// Route a key to the queue-entry panel or the queue-control menu overlay.
///
/// # Arguments
/// * `app` - application state; the open overlay (and, for its actions, the
///   queue) is mutated.
/// * `key` - the key press.
///
/// # Returns
/// `KeyResult::Done(None)` while either overlay is open (every key is
/// swallowed); [`KeyResult::Pass`] otherwise.
async fn queue_overlay_key(app: &mut App, key: KeyInput) -> KeyResult {
    // While the queue-entry panel (ALT-Q `Show` row) is open it swallows every
    // keystroke so none of them can mutate the editable input buffer: `Up`/`Down`
    // move the highlight, `Enter` moves the highlighted entry one step toward the
    // front, `Del` removes it, and `Esc` is the only key that dismisses the panel.
    // Every change repaints on the next frame; the input buffer, staged
    // attachments, the running turn, and (apart from `Enter`/`Del`) the queue are
    // left untouched.
    if app.queue_show_open {
        match key.key {
            Key::Up => app.queue_show_move_up(),
            Key::Down => app.queue_show_move_down(),
            Key::Enter => app.queue_show_promote_selected(),
            Key::Delete => app.queue_show_delete_selected(),
            Key::Esc => app.queue_show_close(),
            _ => {}
        }
        return KeyResult::Done(None);
    }

    // While the queue-control menu overlay (ALT-Q) is open it swallows every
    // keystroke so none of them can mutate the editable input buffer (FR-031).
    // `Up`/`Down` move the highlight (skipping the non-selectable empty-queue
    // `Next` row, FR-023), `Enter` activates the highlighted row, and `Esc`
    // dismisses the menu taking no action (FR-032): the input buffer, staged
    // attachments, the queue, and the running turn are all left untouched, and
    // the closure is painted on the next frame (NFR-008).
    if app.queue_menu_open {
        match key.key {
            Key::Up => app.queue_menu_move_up(),
            Key::Down => app.queue_menu_move_down(),
            Key::Enter => app.queue_menu_activate_selected().await,
            Key::Esc => {
                app.close_queue_menu();
            }
            _ => {}
        }
        return KeyResult::Done(None);
    }
    KeyResult::Pass
}

/// Route a key to the first open dialog that takes every key: the context
/// menu, the shortcuts panel, provider setup, MCP discover, `/plugins list`,
/// then `/loop` setup.
///
/// # Arguments
/// * `app` - application state; the open dialog is mutated.
/// * `key` - the key press.
///
/// # Returns
/// `KeyResult::Done(None)` while any of these dialogs is open;
/// [`KeyResult::Pass`] otherwise.
async fn dialog_key(app: &mut App, key: KeyInput) -> KeyResult {
    // If context menu is active, route all keys there.
    if app.context_menu.is_some() {
        handle_context_menu_key(app, key);
        return KeyResult::Done(None);
    }

    // If shortcuts panel is active, only Esc or '?' dismiss it.
    if app.show_shortcuts {
        if key.key == Key::Esc || key.key == Key::Char('?') {
            app.show_shortcuts = false;
        }
        return KeyResult::Done(None);
    }

    // If provider setup dialog is active, route all keys there.
    if app.provider_setup.is_some() {
        handle_provider_setup_key(app, key);
        return KeyResult::Done(None);
    }

    // If the MCP management dialog is active, route all keys there (spec
    // `mcpmanage` FR-004).
    if app.mcp_manager.is_some() {
        crate::app::mcp_servers::handle_mcp_servers_key(app, key).await;
        return KeyResult::Done(None);
    }

    // If MCP discover dialog is active, route all keys there
    if app.mcp_discover.is_some() {
        handle_mcp_discover_key(app, key).await;
        return KeyResult::Done(None);
    }

    // If the `/plugins list` dialog is active, route all keys there (FR-009).
    if app.plugins_list.is_some() {
        handle_plugins_list_key(app, key).await;
        return KeyResult::Done(None);
    }

    // If the /loop setup dialog is active, route all keys there (T-014).
    if app.loop_setup.is_some() {
        crate::app::handle_loop_setup_key(app, key);
        return KeyResult::Done(None);
    }
    KeyResult::Pass
}

/// Route a key to the permission dialog when a permission request is queued.
///
/// # Arguments
/// * `app` - application state; the front permission request may be answered.
/// * `key` - the key press: `y`, `a` or `n`.
///
/// # Returns
/// `KeyResult::Done(None)` while a request is queued (every key is consumed);
/// [`KeyResult::Pass`] otherwise.
fn permission_key(app: &mut App, key: KeyInput) -> KeyResult {
    // If permission dialog is active, intercept keys
    if app.session.permission_queue.is_empty() || app.is_shown_in_own_window() {
        return KeyResult::Pass;
    }
    // Standard permission dialog: y/a/n only. An answer counts only once
    // the front request has been drawn for the answer delay, so a double
    // press cannot grant the next request unread; the answered request
    // leaves the queue at once (see `App::answer_front_permission`).
    let (decision, verb) = match key.key {
        Key::Char('y') => (
            codemason_agent::permission::PermissionDecision::Once,
            "grant",
        ),
        Key::Char('a') => (
            codemason_agent::permission::PermissionDecision::Always,
            "grant (always)",
        ),
        Key::Char('n') => (
            codemason_agent::permission::PermissionDecision::Deny,
            "deny",
        ),
        _ => return KeyResult::Done(None),
    };
    if app.permission_answerable() {
        app.answer_front_permission(decision, verb);
    }
    KeyResult::Done(None)
}

/// Route a key to the quit confirmation dialog.
///
/// The dialog is one `Option`-less flag with a two-option cursor (`Quit`,
/// `Cancel`): `Left`/`Right` (and `Tab`/`BackTab`) toggle it, `Enter` acts on
/// the cursor, `Esc` cancels. Every other key is swallowed, because the modal
/// asks the question that ends the app.
///
/// # Arguments
/// * `app` - application state; the dialog's cursor may be toggled.
/// * `key` - the key press.
///
/// # Returns
/// [`KeyResult::Done`] while the dialog is open (every other key is swallowed);
/// [`KeyResult::Pass`] otherwise.
fn quit_confirm_key(app: &mut App, key: KeyInput) -> KeyResult {
    if !app.quit_confirm_open {
        return KeyResult::Pass;
    }
    KeyResult::Done(match key.key {
        Key::Left | Key::Right | Key::Tab | Key::BackTab => {
            app.quit_confirm_toggle();
            None
        }
        Key::Enter => Some(if app.quit_confirm_is_quit() {
            InputAction::ConfirmQuitApp
        } else {
            InputAction::CancelQuitApp
        }),
        Key::Esc => Some(InputAction::CancelQuitApp),
        _ => None,
    })
}

/// Route a key to the notice dialog or to one of the two-option `Yes`/`No`
/// confirmation dialogs: queue clear, memory clear, DB prune, then compaction
/// prune.
///
/// # Arguments
/// * `app` - application state; a dialog's `Yes`/`No` cursor may be toggled.
/// * `key` - the key press.
///
/// # Returns
/// [`KeyResult::Done`] with the dialog's action while one is open (every other
/// key is swallowed); [`KeyResult::Pass`] otherwise.
fn choice_confirm_key(app: &mut App, key: KeyInput) -> KeyResult {
    // The single-button notice dialog has nothing to decide: `Enter` and `Esc`
    // both close it, and every other key is swallowed so it cannot mutate the
    // editable input buffer behind the modal. Intercepted before the confirm
    // dialogs so a notice raised over one is not reachable through it.
    if app.notice_open {
        return KeyResult::Done(match key.key {
            Key::Enter | Key::Esc => Some(InputAction::DismissNotice),
            _ => None,
        });
    }

    // If the `Clear the input queue?` confirmation dialog (opened by the
    // queue-control menu's `Clear` row) is active, intercept keys before any
    // other dialog. It reuses the shared modal key-dispatch machinery
    // (NFR-010): `Left`/`Right` (and `Tab`/`BackTab`) move between `Yes` and
    // `No`, `Enter` selects, `Esc` dismisses. Every other key is swallowed so
    // it cannot mutate the editable input buffer (FR-035, FR-037).
    if app.queue_clear_confirm_open {
        return KeyResult::Done(match key.key {
            Key::Left | Key::Right | Key::Tab | Key::BackTab => {
                app.queue_clear_confirm_toggle();
                None
            }
            Key::Enter => Some(if app.queue_clear_confirm_is_yes() {
                InputAction::ConfirmQueueClear
            } else {
                InputAction::CancelQueueClear
            }),
            Key::Esc => Some(InputAction::CancelQueueClear),
            _ => None,
        });
    }

    // If the `Clear this project's memory?` confirmation dialog (opened by
    // `/memory clear`) is active, intercept keys before any other dialog.
    // `Left`/`Right` (and `Tab`/`BackTab`) move between `Yes` and `No`, `Enter`
    // selects, `Esc` dismisses. Every other key is swallowed so it cannot mutate
    // the editable input buffer.
    if app.memory_clear_confirm_open {
        return KeyResult::Done(match key.key {
            Key::Left | Key::Right | Key::Tab | Key::BackTab => {
                app.memory_clear_confirm_toggle();
                None
            }
            Key::Enter => Some(if app.memory_clear_confirm_is_yes() {
                InputAction::ConfirmMemoryClear
            } else {
                InputAction::CancelMemoryClear
            }),
            Key::Esc => Some(InputAction::CancelMemoryClear),
            _ => None,
        });
    }

    // If the `Prune messages older than N days?` confirmation dialog (opened by
    // `/db prune`) is active, intercept keys before any other dialog. Same
    // two-option shape as the memory dialog above.
    if app.db_prune_confirm_open {
        return KeyResult::Done(match key.key {
            Key::Left | Key::Right | Key::Tab | Key::BackTab => {
                app.db_prune_confirm_toggle();
                None
            }
            Key::Enter => Some(if app.db_prune_confirm_is_yes() {
                InputAction::ConfirmDbPrune
            } else {
                InputAction::CancelDbPrune
            }),
            Key::Esc => Some(InputAction::CancelDbPrune),
            _ => None,
        });
    }

    // If the `Delete every compaction summary?` confirmation dialog (opened by
    // `/compact prune --all`) is active, intercept keys before any other
    // dialog. Same two-option shape as the dialogs above.
    if app.compact_prune_confirm_open {
        return KeyResult::Done(match key.key {
            Key::Left | Key::Right | Key::Tab | Key::BackTab => {
                app.compact_prune_confirm_toggle();
                None
            }
            Key::Enter => Some(if app.compact_prune_confirm_is_yes() {
                InputAction::ConfirmCompactPrune
            } else {
                InputAction::CancelCompactPrune
            }),
            Key::Esc => Some(InputAction::CancelCompactPrune),
            _ => None,
        });
    }

    // If the `Merge the request?` confirmation (opened by the Agent ribbon's
    // **Merge it** entry) is active, intercept keys before any other dialog.
    // Same two-option shape as the dialogs above: `Left`/`Right` (and
    // `Tab`/`BackTab`) move between `Merge` and `Cancel`, `Enter` selects, `Esc`
    // dismisses, and every other key is swallowed so it cannot reach the input
    // buffer behind a question about a merge.
    if app.merge_it_confirm_open() {
        return KeyResult::Done(match key.key {
            Key::Left | Key::Right | Key::Tab | Key::BackTab => {
                app.merge_it_confirm_toggle();
                None
            }
            Key::Enter => Some(if app.merge_it_confirm_is_yes() {
                InputAction::ConfirmMergeIt
            } else {
                InputAction::CancelMergeIt
            }),
            Key::Esc => Some(InputAction::CancelMergeIt),
            _ => None,
        });
    }
    KeyResult::Pass
}

/// Route a key to a pending decision: router save, force cleanup, rollback,
/// then plan approval.
///
/// # Arguments
/// * `app` - application state, read for the pending decisions.
/// * `key` - the key press.
///
/// # Returns
/// [`KeyResult::Done`] with the decision's action while one is pending (every
/// other key is swallowed); [`KeyResult::Pass`] otherwise.
fn pending_decision_key(app: &mut App, key: KeyInput) -> KeyResult {
    // If a router save confirmation modal is active, intercept Enter/Esc
    if app.pending_router_save.is_some() {
        return KeyResult::Done(match key.key {
            Key::Enter => Some(InputAction::ConfirmRouterSave),
            Key::Esc => Some(InputAction::CancelRouterSave),
            _ => None,
        });
    }

    // The questions of the session are answered in its own window, if it has one.
    if app.is_shown_in_own_window() {
        return KeyResult::Pass;
    }

    // If a forcecleanup confirmation modal is active, intercept Enter/Esc
    if app.session.pending_forcecleanup.is_some() {
        return KeyResult::Done(match key.key {
            Key::Enter => Some(InputAction::ConfirmForceCleanup),
            Key::Esc => Some(InputAction::CancelForceCleanup),
            _ => None,
        });
    }

    // If a rollback offer is pending after a terminated loop, intercept
    // Enter/Esc (FR-020, T-013): Enter rolls the workspace back to the
    // pre-loop snapshot, Esc keeps the changes. All other keys are consumed
    // so stray typing does not leak into the input box mid-decision. The
    // question whether to overwrite has two answers to move between.
    if let Some(offer) = app.session.pending_rollback.as_mut() {
        return KeyResult::Done(match key.key {
            Key::Left | Key::Right | Key::Tab | Key::BackTab => {
                offer.overwrite = offer.overwrite.map(|selected| !selected);
                None
            }
            Key::Enter => Some(InputAction::ConfirmRollback),
            Key::Esc => Some(InputAction::CancelRollback),
            _ => None,
        });
    }

    KeyResult::Pass
}

/// Lock the prompt while it is out in an external editor (`/editor`).
///
/// # Arguments
/// * `app` - application state, read for the editor and turn state.
/// * `key` - the key press.
///
/// # Returns
/// [`KeyResult::Done`] while the editor is open: `CancelAgent` for `Esc` during
/// a stoppable turn, `None` for any other key. [`KeyResult::Pass`] otherwise.
fn external_editor_key(app: &App, key: KeyInput) -> KeyResult {
    // While the prompt is out in an external editor (`/editor`) nothing may
    // edit or submit it: the editor's result replaces it. Esc still stops a
    // running agent; the confirmation dialogs above keep their keys.
    if app.is_prompt_in_editor() {
        return KeyResult::Done(
            (key.key == Key::Esc && app.session.is_processing && app.esc_stops_turn)
                .then_some(InputAction::CancelAgent),
        );
    }
    KeyResult::Pass
}

/// Route a key to the slash-command menu or the file menu when one is open.
///
/// # Arguments
/// * `app` - application state; the open menu and the input buffer are mutated.
/// * `key` - the key press.
///
/// # Returns
/// [`KeyResult::Done`] with the menu's action while a menu is open;
/// [`KeyResult::Pass`] otherwise.
fn input_menu_key(app: &mut App, key: KeyInput) -> KeyResult {
    // If slash menu is active, intercept navigation keys
    if app.slash_menu.is_some() {
        return KeyResult::Done(slash_menu_key(app, key));
    }

    // If file menu is active, intercept navigation keys while still allowing
    // normal in-line editing and cursor motion.
    if app.file_menu.is_some() {
        return KeyResult::Done(file_menu_key(app, key));
    }
    KeyResult::Pass
}

/// Handle a key while the slash-command menu is open.
///
/// # Arguments
/// * `app` - application state with `slash_menu` open; the menu selection and
///   the input buffer are mutated.
/// * `key` - the key press: `Up`/`Down` move the selection, `Tab` and `Enter`
///   complete the highlighted command into the prompt, `Esc` closes the menu,
///   and characters and `Backspace` edit the input.
///
/// # Returns
/// `SlashCommand` for an `Enter` that the typed text already spells out;
/// `None` for every other key.
fn slash_menu_key(app: &mut App, key: KeyInput) -> Option<InputAction> {
    match key.key {
        Key::Up => {
            if let Some(ref mut menu) = app.slash_menu {
                if !menu.matches.is_empty() {
                    menu.selected = if menu.selected == 0 {
                        menu.matches.len() - 1
                    } else {
                        menu.selected - 1
                    };
                }
            }
            None
        }
        Key::Down => {
            if let Some(ref mut menu) = app.slash_menu {
                if !menu.matches.is_empty() {
                    menu.selected = (menu.selected + 1) % menu.matches.len();
                }
            }
            None
        }
        Key::Enter => {
            // Enter completes the *highlighted* command into the prompt
            // (`/<trigger> `, cursor after the space) so arguments can follow,
            // and runs the typed text only when that highlight is the very
            // command the text spells out. Two cases follow from that one
            // rule: a half-typed `/he` never runs whatever happened to be
            // highlighted, and a highlight the user moved off the command
            // they typed - `/clear` with the selection on `/memory`, whose
            // description also contains "clear" - is what Enter completes
            // instead of running the typed one. Arguments are not considered:
            // typing a space closes this menu, so `Enter` reaches the submit
            // path with them.
            let typed = app.session.input.trim_end().to_string();
            let typed_command = typed.split_whitespace().next().unwrap_or_default();
            let (runs_typed, has_entry, filter) = {
                let menu = app.slash_menu.as_ref()?;
                let highlighted = menu
                    .matches
                    .get(menu.selected)
                    .map(|entry| format!("/{}", entry.trigger));
                (
                    highlighted.as_deref() == Some(typed_command),
                    menu.selected < menu.matches.len(),
                    menu.filter.clone(),
                )
            };
            if runs_typed {
                // Slash commands are queueable like plain messages (FR-017
                // amendment): a `SlashCommand` action is emitted while the
                // agent executes and the submit handler enqueues it. No busy
                // refusal.
                return Some(InputAction::SlashCommand(typed));
            }
            if has_entry {
                app.accept_slash_menu_selection();
                return None;
            }
            // No entry to complete: run what was typed.
            Some(InputAction::SlashCommand(filter))
        }
        Key::Tab => {
            app.accept_slash_menu_selection();
            None
        }
        Key::Esc => {
            app.slash_menu = None;
            app.set_cursor_char_index_clamped(app.input_len_chars());
            None
        }
        // As in `prompt_key`, an unbound chord types nothing.
        Key::Char(c) if key.mods.types_text() => {
            app.insert_char_at_cursor(c);
            None
        }
        Key::Backspace => {
            app.delete_prev_char();
            None
        }
        _ => None,
    }
}

/// Rows of the `@` file-completion menu that are visible at once.
const FILE_MENU_VISIBLE_ROWS: usize = 8;

/// Move the file menu's scroll window so the selected row is visible.
///
/// Up and Down wrap between the first and last rows, so the window has to
/// follow in both directions: a wrap from row 0 to the last row (or back)
/// otherwise leaves the highlight outside the drawn rows.
fn scroll_file_menu_to_selection(menu: &mut crate::app::FileMenuState) {
    if menu.selected < menu.scroll_offset {
        menu.scroll_offset = menu.selected;
    } else if menu.selected >= menu.scroll_offset + FILE_MENU_VISIBLE_ROWS {
        menu.scroll_offset = menu.selected + 1 - FILE_MENU_VISIBLE_ROWS;
    }
}

/// Handle a key while the file menu is open.
///
/// # Arguments
/// * `app` - application state with `file_menu` open; the menu selection and
///   the input buffer are mutated.
/// * `key` - the key press: `Up`/`Down` move the selection, `Tab`/`Enter`
///   accept it, `Esc` closes the menu, `Ctrl+\` toggles hidden files, and the
///   editing and cursor-motion keys keep working on the input.
///
/// # Returns
/// The cursor-motion or editing action for those keys; `None` otherwise.
fn file_menu_key(app: &mut App, key: KeyInput) -> Option<InputAction> {
    match key.key {
        Key::Up => {
            if let Some(ref mut menu) = app.file_menu
                && !menu.matches.is_empty()
            {
                menu.selected = if menu.selected == 0 {
                    menu.matches.len() - 1
                } else {
                    menu.selected - 1
                };
                scroll_file_menu_to_selection(menu);
            }
            None
        }
        Key::Down => {
            if let Some(ref mut menu) = app.file_menu
                && !menu.matches.is_empty()
            {
                menu.selected = (menu.selected + 1) % menu.matches.len();
                scroll_file_menu_to_selection(menu);
            }
            None
        }
        Key::Tab => {
            // If the menu is showing a directory, Tab navigates into it;
            // if it is a file, insert it and close the menu.
            let _ = app.accept_file_menu_selection(); // INTENTIONAL: acceptance flag, not a fallible error
            None
        }
        Key::Enter => {
            // Accept selection only. Sending is a separate Enter after menu closes.
            let _ = app.accept_file_menu_selection(); // INTENTIONAL: acceptance flag, not a fallible error
            None
        }
        Key::Esc => {
            app.file_menu = None;
            None
        }
        Key::Char('\\') if key.mods.contains(Modifiers::CTRL) => {
            app.file_menu_show_hidden = !app.file_menu_show_hidden;
            app.refresh_input_menus();
            None
        }
        Key::Char('a') if key.mods.contains(Modifiers::CTRL) => Some(InputAction::MoveCursorHome),
        Key::Char('e') if key.mods.contains(Modifiers::CTRL) => Some(InputAction::MoveCursorEnd),
        Key::Char('b') if key.mods.contains(Modifiers::CTRL) => Some(InputAction::MoveCursorLeft),
        Key::Char('f') if key.mods.contains(Modifiers::CTRL) => Some(InputAction::MoveCursorRight),
        Key::Char('w') if key.mods.contains(Modifiers::CTRL) => Some(InputAction::DeletePrevWord),
        Key::Char('k') if key.mods.contains(Modifiers::CTRL) => Some(InputAction::DeleteToLineEnd),
        Key::Char('u') if key.mods.contains(Modifiers::CTRL) => Some(InputAction::ClearLine),
        Key::Left if key.mods.contains(Modifiers::CTRL) => Some(InputAction::MoveCursorWordLeft),
        Key::Right if key.mods.contains(Modifiers::CTRL) => Some(InputAction::MoveCursorWordRight),
        Key::Home if key.mods.contains(Modifiers::CTRL) => Some(InputAction::MoveCursorHome),
        Key::End if key.mods.contains(Modifiers::CTRL) => Some(InputAction::MoveCursorEnd),
        Key::Left => Some(InputAction::MoveCursorLeft),
        Key::Right => Some(InputAction::MoveCursorRight),
        Key::Home => Some(InputAction::MoveCursorHome),
        Key::End => Some(InputAction::MoveCursorEnd),
        Key::Delete => Some(InputAction::Delete),
        // As in `prompt_key`, an unbound chord types nothing.
        Key::Char(c) if key.mods.types_text() => {
            app.insert_char_at_cursor(c);
            None
        }
        Key::Backspace => {
            app.delete_prev_char();
            None
        }
        _ => None,
    }
}

/// Route a key to the research, memory or output viewer when one is open.
///
/// # Arguments
/// * `app` - application state; `Esc` closes the open viewer.
/// * `key` - the key press.
///
/// # Returns
/// [`KeyResult::Done`] with the viewer's scroll action while a viewer is open
/// (every other key is swallowed); [`KeyResult::Pass`] otherwise.
fn viewer_key(app: &mut App, key: KeyInput) -> KeyResult {
    // Research markdown viewer: intercept scroll/close keys, and the find
    // bar's (R-40): Ctrl+F opens it, Enter goes to the next match, Esc
    // closes the bar before the viewer.
    if let Some(view) = app.research_view.as_mut() {
        match key.key {
            Key::Char('f') if key.mods.contains(Modifiers::CTRL) => {
                view.find.open = true;
                view.find.focus = true;
                return KeyResult::Done(None);
            }
            Key::Enter if view.find.open => {
                view.find.next = true;
                return KeyResult::Done(None);
            }
            Key::Esc if view.find.open => {
                view.find = crate::app::ResearchViewFind::default();
                return KeyResult::Done(None);
            }
            _ => {}
        }
        return KeyResult::Done(match key.key {
            Key::PageUp if key.mods.contains(Modifiers::CTRL) => {
                Some(InputAction::ResearchViewToStart)
            }
            Key::PageDown if key.mods.contains(Modifiers::CTRL) => {
                Some(InputAction::ResearchViewToEnd)
            }
            Key::PageUp => Some(InputAction::ResearchViewPageUp),
            Key::PageDown => Some(InputAction::ResearchViewPageDown),
            Key::Up => Some(InputAction::ResearchViewLineUp),
            Key::Down => Some(InputAction::ResearchViewLineDown),
            Key::Esc => {
                app.research_view = None;
                None
            }
            _ => None,
        });
    }

    if app.memory_view.is_some() {
        return KeyResult::Done(match key.key {
            Key::PageUp if key.mods.contains(Modifiers::CTRL) => {
                Some(InputAction::MemoryViewToStart)
            }
            Key::PageDown if key.mods.contains(Modifiers::CTRL) => {
                Some(InputAction::MemoryViewToEnd)
            }
            Key::PageUp => Some(InputAction::MemoryViewPageUp),
            Key::PageDown => Some(InputAction::MemoryViewPageDown),
            Key::Up => Some(InputAction::MemoryViewLineUp),
            Key::Down => Some(InputAction::MemoryViewLineDown),
            Key::Esc => {
                app.memory_view = None;
                None
            }
            _ => None,
        });
    }

    if app.output_view.is_some() {
        return KeyResult::Done(match key.key {
            Key::PageUp if key.mods.contains(Modifiers::CTRL) => {
                Some(InputAction::OutputViewToStart)
            }
            Key::PageDown if key.mods.contains(Modifiers::CTRL) => {
                Some(InputAction::OutputViewToEnd)
            }
            Key::PageUp => Some(InputAction::OutputViewPageUp),
            Key::PageDown => Some(InputAction::OutputViewPageDown),
            // Alt+Down/Up cycle teammate focus even while output view is open
            Key::Down if key.mods.contains(Modifiers::ALT) => Some(InputAction::FocusNextTeammate),
            Key::Up if key.mods.contains(Modifiers::ALT) => Some(InputAction::FocusPrevTeammate),
            Key::Esc => {
                app.close_output_view();
                None
            }
            _ => None,
        });
    }
    KeyResult::Pass
}

/// Handle a key in normal prompt mode, once no menu, dialog or panel owns it:
/// editing, submission, cursor motion, scrolling and the Alt toggles.
///
/// Kept as one `match` because its arms rely on their order (guarded arms
/// before the plain ones) and splitting it would force extra wildcard arms.
///
/// # Arguments
/// * `app` - application state; the input buffer, keyboard selection, status
///   and shortcuts panel may be mutated.
/// * `key` - the key press.
///
/// # Returns
/// The [`InputAction`] bound to the key, or `None` when it is handled inline
/// or unbound.
fn prompt_key(app: &mut App, key: KeyInput) -> Option<InputAction> {
    match key.key {
        Key::Enter if key.mods.contains(Modifiers::SHIFT) || key.mods.contains(Modifiers::ALT) => {
            // Shift+Enter (Kitty protocol) or Alt+Enter (universal fallback):
            // insert a literal newline without sending the message.
            app.clear_kb_selection();
            app.insert_char_at_cursor('\n');
            None
        }
        Key::Enter if app.show_memory && app.session.input.is_empty() => {
            // With the Memory side panel visible and an empty prompt, Enter
            // opens the selected memory. When the prompt has text, Enter
            // falls through to the normal send path so the memory panel
            // does not intercept message submission.
            Some(InputAction::OpenMemoryView)
        }
        Key::Enter => {
            let text = app.session.input.clone();
            if text.is_empty() {
                return None;
            }
            // FR-002/FR-012: a plain message is accepted while the primary
            // agent is executing; the submit path queues it instead of
            // rejecting it. FR-017 (amended): slash commands are queued the
            // same way; only bang commands keep their existing busy behaviour
            // while a turn is running. FR-058 (amended): teammate focus no
            // longer redirects the input box, so a focused teammate is not a
            // reason to refuse a send.
            let is_bang = text.starts_with('!');
            if is_bang && app.is_input_blocked() {
                app.status = crate::status_text::BUSY.to_string();
                return None;
            }
            if text.starts_with('/') {
                return Some(InputAction::SlashCommand(text));
            }
            if text.starts_with('!') {
                return Some(InputAction::BangCommand(text));
            }
            Some(InputAction::SendMessage(text))
        }
        Key::Char('x') if key.mods.contains(Modifiers::CTRL) => {
            if app.session.is_processing {
                Some(InputAction::CancelAgent)
            } else {
                Some(InputAction::CutToClipboard)
            }
        }
        Key::Char('v')
            if key.mods.contains(Modifiers::CTRL) && !key.mods.contains(Modifiers::ALT) =>
        {
            Some(InputAction::PasteFromClipboard)
        }
        Key::Char('v') if key.mods.contains(Modifiers::ALT) => {
            // Alt+V: paste image from clipboard as a staged attachment.
            app.paste_image_from_clipboard();
            None
        }
        Key::Char('?') if app.session.input.is_empty() && app.shortcuts_panel_enabled => {
            // Show keybindings help panel when '?' is typed on an empty input.
            app.show_shortcuts = true;
            None
        }
        Key::Char('a') if key.mods.contains(Modifiers::CTRL) => Some(InputAction::SelectAll),
        Key::Char('e') if key.mods.contains(Modifiers::CTRL) => Some(InputAction::MoveCursorEnd),
        Key::Char('b') if key.mods.contains(Modifiers::CTRL) => Some(InputAction::MoveCursorLeft),
        Key::Char('f') if key.mods.contains(Modifiers::CTRL) => Some(InputAction::MoveCursorRight),
        Key::Char('w') if key.mods.contains(Modifiers::CTRL) => Some(InputAction::DeletePrevWord),
        Key::Char('k') if key.mods.contains(Modifiers::CTRL) => Some(InputAction::DeleteToLineEnd),
        Key::Char('u') if key.mods.contains(Modifiers::CTRL) => Some(InputAction::ClearLine),
        Key::Char('l') if key.mods.contains(Modifiers::ALT) => Some(InputAction::ToggleLog),
        // Alt+I toggles the TODO panel (placed before generic char-insert
        // handling so the `i` is never inserted into the input buffer - NFR-002).
        Key::Char('i') if key.mods.contains(Modifiers::ALT) => Some(InputAction::ToggleTasksPanel),
        // Alt+M toggles the Memory side panel (placed before generic char-insert
        // handling so the `m` is never inserted into the input buffer - NFR-002,
        // FR-011).
        Key::Char('m') if key.mods.contains(Modifiers::ALT) => Some(InputAction::ToggleMemory),
        // Memory panel cursor navigation: when the panel is visible, Up/Down
        // move the block cursor through memories instead of navigating input
        // history (FR-016).
        Key::Up if app.show_memory => Some(InputAction::MemoryCursorUp),
        Key::Down if app.show_memory => Some(InputAction::MemoryCursorDown),
        // Open / delete the selected memory when the Memory panel is focused.
        // Alt+O toggles autopilot mode (placed before generic char-insert handling
        // so the `o` is never inserted into the input buffer - NFR-002).
        Key::Char('o') if key.mods.contains(Modifiers::ALT) => Some(InputAction::ToggleAutopilot),
        Key::Char('c') if key.mods.contains(Modifiers::ALT) => {
            Some(InputAction::ToggleContextPanel)
        }
        // Alt+X toggles the Auto-fix panel. Alt+X's old stop-agent shortcut is
        // gone (Esc stops a running agent), so the chord is free.
        Key::Char('x') if key.mods.contains(Modifiers::ALT) => {
            Some(InputAction::ToggleAutofixPanel)
        }
        Key::Char('y') if key.mods.contains(Modifiers::ALT) => Some(InputAction::ToggleYolo),
        // Alt+E toggles edit-operation logging.
        Key::Char('e') if key.mods.contains(Modifiers::ALT) => Some(InputAction::ToggleEditLog),
        // Alt+G toggles GCF tool-result encoding (placed before generic
        // char-insert handling so the `g` is never inserted into the input
        // buffer - NFR-002).
        Key::Char('g') if key.mods.contains(Modifiers::ALT) => Some(InputAction::ToggleGcf),
        // Alt+Q opens the queue-control menu overlay (spec `inputqueue` FR-021).
        // Placed before the generic char-insert arm so the `q` is never typed
        // into the input buffer (FR-022, FR-031). ALT was otherwise unbound for
        // `q`, so no other key behaviour changes (NFR-009).
        Key::Char('q') if key.mods.contains(Modifiers::ALT) => Some(InputAction::OpenQueueMenu),
        // An Alt+character, Ctrl+character or Cmd+character the arms above do
        // not bind (e.g. Alt+Z, Ctrl+Z) is ignored, never typed into the input
        // buffer (NFR-002). Ctrl+Alt is left alone, since some terminals report
        // AltGr characters that way.
        Key::Char(_) if !key.mods.types_text() => None,
        Key::Char(c) => {
            if app.is_input_locked() {
                app.status = crate::status_text::BUSY.to_string();
                return None;
            }
            // Typing a character replaces the active keyboard selection.
            if let Some((start, end)) = app.kb_selection_char_range() {
                app.remove_input_char_range(start, end);
                app.session.kb_select_anchor = None;
            }
            app.insert_char_at_cursor(c);
            None
        }
        Key::Backspace => {
            // Backspace deletes the selection when one is active.
            if let Some((start, end)) = app.kb_selection_char_range() {
                app.remove_input_char_range(start, end);
                app.session.kb_select_anchor = None;
            } else {
                app.delete_prev_char();
            }
            None
        }
        Key::Delete => {
            // Delete removes the active selection, otherwise the character
            // under the cursor (forward delete).  When the Memory panel is
            // focused and the prompt is empty, Delete prompts to delete the
            // selected memory instead.
            if app.show_memory && app.session.input.is_empty() {
                Some(InputAction::PromptMemoryDelete)
            } else if let Some((start, end)) = app.kb_selection_char_range() {
                app.remove_input_char_range(start, end);
                app.session.kb_select_anchor = None;
                None
            } else {
                app.delete_next_char();
                None
            }
        }
        Key::Left if key.mods.contains(Modifiers::CTRL) && key.mods.contains(Modifiers::SHIFT) => {
            Some(InputAction::SelectWordLeft)
        }
        Key::Right if key.mods.contains(Modifiers::CTRL) && key.mods.contains(Modifiers::SHIFT) => {
            Some(InputAction::SelectWordRight)
        }
        Key::Left if key.mods.contains(Modifiers::CTRL) => Some(InputAction::MoveCursorWordLeft),
        Key::Right if key.mods.contains(Modifiers::CTRL) => Some(InputAction::MoveCursorWordRight),
        Key::Home if key.mods.contains(Modifiers::CTRL) => Some(InputAction::MoveCursorHome),
        Key::End if key.mods.contains(Modifiers::CTRL) => Some(InputAction::MoveCursorEnd),
        Key::Left if key.mods.contains(Modifiers::SHIFT) => Some(InputAction::SelectCharLeft),
        Key::Right if key.mods.contains(Modifiers::SHIFT) => Some(InputAction::SelectCharRight),
        Key::Left => Some(InputAction::MoveCursorLeft),
        Key::Right => Some(InputAction::MoveCursorRight),
        Key::Home => Some(InputAction::MoveCursorHome),
        Key::End => Some(InputAction::MoveCursorEnd),
        Key::Up if key.mods.contains(Modifiers::SHIFT) => Some(InputAction::ScrollUp),
        Key::Down if key.mods.contains(Modifiers::SHIFT) => Some(InputAction::ScrollDown),
        Key::Down if key.mods.contains(Modifiers::ALT) => Some(InputAction::FocusNextTeammate),
        Key::Up if key.mods.contains(Modifiers::ALT) => Some(InputAction::FocusPrevTeammate),
        Key::Up => Some(InputAction::HistoryUp),
        Key::Down => Some(InputAction::HistoryDown),
        Key::PageUp if key.mods.contains(Modifiers::CTRL) => Some(InputAction::LogScrollUp),
        Key::PageDown if key.mods.contains(Modifiers::CTRL) => Some(InputAction::LogScrollDown),
        Key::PageUp => Some(InputAction::ScrollUp),
        Key::PageDown => Some(InputAction::ScrollDown),
        Key::Tab | Key::BackTab => Some(InputAction::SwitchAgent),
        Key::Esc if app.session.is_processing && app.esc_stops_turn => {
            Some(InputAction::CancelAgent)
        }
        _ => None,
    }
}

impl App {
    /// Whether [`App::handle_key`] would change the prompt or its attachments
    /// for `key`, when nothing else has the keyboard.
    ///
    /// A frontend asks this for a pane that has the keyboard to itself, so that
    /// the draft is not changed unseen. It says what `prompt_key` does; a test
    /// presses every key to keep the two in step.
    ///
    /// # Arguments
    /// * `key` - the key press.
    ///
    /// # Returns
    /// `true` for a key that types, deletes, cuts, pastes, attaches, sends or
    /// brings back an earlier message. Moving the caret changes nothing.
    #[must_use]
    pub fn key_edits_prompt(&self, key: KeyInput) -> bool {
        let Modifiers {
            ctrl, alt, shift, ..
        } = key.mods;
        match key.key {
            Key::Enter | Key::Backspace | Key::Delete => true,
            // The history of messages.
            Key::Up | Key::Down => !ctrl && !alt && !shift,
            // An image becomes an attachment, a text is pasted.
            Key::Char('v') if ctrl || alt => true,
            // It cancels a running turn, and cuts without one.
            Key::Char('x') if ctrl => !self.session.is_processing,
            // Selecting, moving, copying, quitting and a new session, which has
            // a prompt of its own.
            Key::Char('a' | 'b' | 'c' | 'd' | 'e' | 'f' | 'n') if ctrl => false,
            // Deleting a word, to the end of the line, or the line.
            Key::Char('w' | 'k' | 'u') if ctrl => true,
            Key::Char(_) => key.mods.types_text(),
            Key::Esc
            | Key::Tab
            | Key::BackTab
            | Key::Left
            | Key::Right
            | Key::Home
            | Key::End
            | Key::PageUp
            | Key::PageDown
            | Key::F(_)
            | Key::Other => false,
        }
    }

    /// [`App::key_edits_prompt`] for the action `id` of the catalog.
    ///
    /// # Arguments
    /// * `id` - the action's id, e.g. `attach.image`.
    ///
    /// # Returns
    /// `true` when the action changes the prompt or its attachments.
    #[must_use]
    pub fn action_edits_prompt(&self, id: &str) -> bool {
        // The frontend runs this one, without a key.
        id == "prompt.editor"
            || crate::shortcuts::action(id)
                .and_then(|action| action.key)
                .is_some_and(|key| self.key_edits_prompt(key))
    }
}

/// Handle key events inside the provider setup dialog.
///
/// Every list-bearing setup selector (provider, model, router model, Azure
/// resource, thinking level, agent, router panes) scrolls through this one
/// code path.
pub(crate) fn handle_provider_setup_key(app: &mut App, key: KeyInput) {
    // Escape always closes non-router setup dialogs. Router dialogs handle Esc
    // internally so that the model picker can cancel back to the cluster panel
    // without discarding the whole flow.
    if key.key == Key::Esc
        && !matches!(
            app.provider_setup,
            Some(
                ProviderSetupStep::SetupRouter { .. }
                    | ProviderSetupStep::SelectRouterModel { .. }
                    | ProviderSetupStep::ClearCredentialConfirm { .. }
            )
        )
    {
        // Cancelling while the OpenAI device flow is starting or waiting
        // stops its background poll (FR-003, FR-011).
        if let Some(cancel) = app.openai_account_device_flow.as_ref() {
            cancel.cancel();
        }
        app.provider_setup = None;
        app.clear_review_model_pick();
        return;
    }

    let Some(step) = app.provider_setup.take() else {
        return;
    };

    match step {
        ProviderSetupStep::SelectProvider {
            selected,
            force_key_entry,
        } => on_select_provider(app, key, selected, force_key_entry),
        ProviderSetupStep::ClearCredentialConfirm {
            provider_id,
            provider_name,
            selected,
            force_key_entry,
        } => on_clear_credential_confirm(
            app,
            key,
            provider_id,
            provider_name,
            selected,
            force_key_entry,
        ),
        ProviderSetupStep::EnterKey {
            provider_id,
            provider_name,
            key_field,
            endpoint_field,
            active_field,
            ..
        } => on_enter_key(
            app,
            key,
            provider_id,
            provider_name,
            key_field,
            endpoint_field,
            active_field,
        ),
        ProviderSetupStep::DeviceFlowPending {
            flow,
            user_code,
            verification_uri,
            error,
        } => on_device_flow_pending(app, key, flow, user_code, verification_uri, error),
        ProviderSetupStep::OfferCodexImport { path, error } => {
            on_offer_codex_import(app, key, path, error)
        }
        ProviderSetupStep::SelectModel {
            provider_id,
            provider_name,
            models,
            selected,
        } => on_select_model(app, key, provider_id, provider_name, models, selected),
        ProviderSetupStep::SelectAzureResource {
            entries,
            selected,
            error,
        } => on_select_azure_resource(app, key, entries, selected, error),
        ProviderSetupStep::SelectThinkingLevel {
            provider_id,
            provider_name,
            model,
            selected,
        } => on_select_thinking_level(app, key, provider_id, provider_name, model, selected),
        ProviderSetupStep::Done { .. } => {
            // Any key closes the done screen
            app.close_provider_done();
        }
        ProviderSetupStep::SelectAgent { agents, selected } => {
            on_select_agent(app, key, agents, selected)
        }
        ProviderSetupStep::SelectConfiguredProvider {
            providers,
            selected,
        } => on_select_configured_provider(app, key, providers, selected),
        ProviderSetupStep::ShowProviderConfig {
            providers,
            selected,
        } => on_show_provider_config(app, key, providers, selected),

        ProviderSetupStep::ResetProvider { selected } => on_reset_provider(app, key, selected),

        // -- GitLab setup (multi-field form) ------------------------------
        ProviderSetupStep::GitLabSetup {
            url,
            token,
            active_field,
            error,
        } => on_gitlab_setup(
            app,
            key,
            GitlabFields {
                url,
                token,
                active_field,
                error,
            },
        ),

        ProviderSetupStep::GitLabValidating {
            instance_url,
            token,
        } => on_gitlab_validating(app, key, instance_url, token),

        ProviderSetupStep::LoadingModels { .. } => {
            // Loading state is read-only; any key besides Esc just keeps it alive.
            if key.key == Key::Esc {
                // Cancelling while the OpenAI device flow is starting or
                // waiting stops its background poll (FR-003, FR-011).
                if let Some(cancel) = app.openai_account_device_flow.as_ref() {
                    cancel.cancel();
                }
                app.provider_setup = None;
                app.model_loading_state = None;
            } else {
                app.provider_setup = Some(step);
            }
        }
        ProviderSetupStep::SetupRouter { .. } => {
            app.provider_setup = Some(step);
            handle_router_setup_key(app, key);
        }
        ProviderSetupStep::SelectRouterModel { .. } => {
            app.provider_setup = Some(step);
            handle_router_model_picker_key(app, key);
        }
    }
}

/// Handle a key while the provider setup dialog shows the provider picker.
fn on_select_provider(app: &mut App, key: KeyInput, selected: usize, force_key_entry: bool) {
    match key.key {
        Key::Up => {
            let new = if selected == 0 {
                PROVIDER_LIST.len() - 1
            } else {
                selected - 1
            };
            app.provider_setup = Some(ProviderSetupStep::SelectProvider {
                selected: new,
                force_key_entry,
            });
        }
        Key::Down => {
            let new = (selected + 1) % PROVIDER_LIST.len();
            app.provider_setup = Some(ProviderSetupStep::SelectProvider {
                selected: new,
                force_key_entry,
            });
        }
        // The keyboard path to the highlighted row's Clear button. A provider
        // with no stored credential has nothing to clear, and the question is
        // not asked about one: `ask_clear_provider_credential` leaves the list
        // as it was.
        Key::Char('c') => {
            app.provider_setup = Some(ProviderSetupStep::SelectProvider {
                selected,
                force_key_entry,
            });
            app.ask_clear_provider_credential(selected);
        }
        Key::Enter => {
            let (pid, pname) = PROVIDER_LIST[selected];
            // If the provider is already configured and the dialog was opened
            // via `/model` (force_key_entry == false), skip straight to the
            // model picker. When opened via `/provider` (force_key_entry ==
            // true) the API-key prompt is always shown so the user can edit
            // the key.
            //
            // The Model Router is an exception: it is a virtual provider with
            // no API key of its own, so selecting it always opens the cluster
            // setup UI regardless of force_key_entry.
            //
            // Azure Resource is also an exception: it has no API key, only a
            // resource-file picker, so it always opens that picker.
            let already_configured = App::get_configured_providers(&app.storage)
                .iter()
                .any(|p| p.id == pid);
            if already_configured && !force_key_entry {
                if pid == "azure_resource" {
                    app.refresh_provider();
                    let provider =
                        codemason_agent::provider::azure_resource::AzureResourceProvider::new();
                    let entries = provider.entries();
                    if entries.is_empty() {
                        app.provider_setup = Some(ProviderSetupStep::SelectAzureResource {
                            entries: Vec::new(),
                            selected: 0,
                            error: Some(
                                "No Azure resources found. Check azureresources.json.".to_string(),
                            ),
                        });
                    } else {
                        // Try to restore last selection
                        let mut selected = 0usize;
                        if let Ok(Some(last)) =
                            app.storage.get_setting("azure_resource_last_selection")
                        {
                            if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&last) {
                                if let Some(last_id) = parsed.get("id").and_then(|v| v.as_str()) {
                                    if let Some(idx) = entries.iter().position(|e| e.id == last_id)
                                    {
                                        selected = idx;
                                    } else {
                                        let _ = app  // INTENTIONAL: fallible wiring/persistence call; the in-memory state is authoritative
                                                .storage
                                                .delete_setting("azure_resource_last_selection");
                                    }
                                }
                            }
                        }
                        app.provider_setup = Some(ProviderSetupStep::SelectAzureResource {
                            entries,
                            selected,
                            error: None,
                        });
                    }
                    return;
                }
                if pid == "router" {
                    if app.finish_review_model_pick("router", "router") {
                        return;
                    }
                    let providers = App::get_configured_providers_for_router(&app.storage);
                    if providers.is_empty() {
                        app.status = crate::status_text::NO_CONCRETE_PROVIDERS.to_string();
                        app.push_log_no_agent(
                            crate::app::LogLevel::Warn,
                            "provider router: no concrete providers configured".to_string(),
                        );
                        app.provider_setup = Some(ProviderSetupStep::SelectProvider {
                            selected,
                            force_key_entry,
                        });
                    } else {
                        app.provider_setup = Some(app.seeded_router_setup_step(providers));
                    }
                    return;
                }
                app.refresh_provider();
                app.provider_setup = Some(ProviderSetupStep::LoadingModels {
                    provider_id: pid.to_string(),
                    provider_name: pname.to_string(),
                });
                app.start_model_discovery(pid.to_string(), pname.to_string());
            } else if pid == "ollama" {
                // Ollama doesn't require a key - store empty and mark configured
                let _ = app.storage.set_provider_auth(pid, ""); // INTENTIONAL: best-effort persistence; the in-memory state is authoritative
                let _ = app // INTENTIONAL: fallible wiring/persistence call; the in-memory state is authoritative
                    .storage
                    .delete_setting(&format!("provider_{pid}_disabled"));
                app.refresh_provider();
                app.provider_setup = Some(ProviderSetupStep::LoadingModels {
                    provider_id: pid.to_string(),
                    provider_name: pname.to_string(),
                });
                app.start_model_discovery(pid.to_string(), pname.to_string());
            } else if pid == "openai_account" {
                // FR-013: a stored credential skips the device-authorization
                // flow and goes straight to live model discovery; otherwise
                // FR-002 starts the device-authorization flow.
                if openai_account_has_stored_credential(app) {
                    let _ = app // INTENTIONAL: fallible wiring/persistence call; the in-memory state is authoritative
                        .storage
                        .delete_setting("provider_openai_account_disabled");
                    app.refresh_provider();
                    app.provider_setup = Some(ProviderSetupStep::LoadingModels {
                        provider_id: pid.to_string(),
                        provider_name: pname.to_string(),
                    });
                    app.start_model_discovery(pid.to_string(), pname.to_string());
                } else if let Some(path) = openai_account_codex_import_path() {
                    app.provider_setup =
                        Some(ProviderSetupStep::OfferCodexImport { path, error: None });
                } else {
                    start_openai_account_device_flow_setup(app);
                }
            } else if pid == "copilot" {
                // Copilot: try auto-discover and verify token exchange
                let storage = app.storage.clone();
                let db_lookup = || {
                    storage
                        .get_provider_auth("copilot")
                        .ok()
                        .flatten()
                        .filter(|k| !k.is_empty())
                };
                let token = codemason_agent::provider::copilot::resolve_copilot_github_token(Some(
                    &db_lookup,
                ));
                if let Some(ref tk) = token {
                    // Token exchange is a network call - run it in a
                    // background task so the UI thread never blocks
                    // (FR-002, FR-004).  Show the loading spinner while we
                    // wait for `CopilotTokenExchangeResult`.
                    if let Ok(handle) = tokio::runtime::Handle::try_current() {
                        app.provider_setup = Some(ProviderSetupStep::LoadingModels {
                            provider_id: pid.to_string(),
                            provider_name: pname.to_string(),
                        });
                        app.model_loading_state = Some(crate::app::ModelLoadingState {
                            provider_id: pid.to_string(),
                            provider_name: pname.to_string(),
                            started_at: std::time::Instant::now(),
                        });
                        let event_bus = app.event_bus.clone();
                        let tk_clone = tk.clone();
                        handle.spawn(async move {
                            let result = codemason_agent::provider::copilot::resolve_copilot_auth(
                                &tk_clone, None,
                            )
                            .await;
                            let (success, api_base, error) = match result {
                                Ok(auth) => {
                                    if !auth.base_url.contains("models.inference.ai.azure.com") {
                                        (true, Some(auth.base_url), None)
                                    } else {
                                        // Azure-hosted Copilot endpoint - treat as
                                        // needing device flow for proper setup.
                                        (false, None, None)
                                    }
                                }
                                Err(e) => (false, None, Some(format!("{e:#}"))),
                            };
                            event_bus.publish(
                                codemason_agent::event::Event::CopilotTokenExchangeResult {
                                    success,
                                    api_base,
                                    error,
                                },
                            );
                        });
                        return;
                    }
                }
                // No token or no runtime - start device flow
                start_copilot_device_flow_setup(app);
            } else if pid == "azure_resource" {
                // Azure Resource: load entries from azureresources.json
                let provider =
                    codemason_agent::provider::azure_resource::AzureResourceProvider::new();
                let entries = provider.entries();
                if entries.is_empty() {
                    app.provider_setup = Some(ProviderSetupStep::SelectAzureResource {
                        entries: Vec::new(),
                        selected: 0,
                        error: Some(
                            "No Azure resources found. Check azureresources.json.".to_string(),
                        ),
                    });
                } else {
                    // Try to restore last selection
                    let mut selected = 0usize;
                    if let Ok(Some(last)) = app.storage.get_setting("azure_resource_last_selection")
                    {
                        if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&last) {
                            if let Some(last_id) = parsed.get("id").and_then(|v| v.as_str()) {
                                if let Some(idx) = entries.iter().position(|e| e.id == last_id) {
                                    selected = idx;
                                } else {
                                    let _ = app // INTENTIONAL: fallible wiring/persistence call; the in-memory state is authoritative
                                        .storage
                                        .delete_setting("azure_resource_last_selection");
                                }
                            }
                        }
                    }
                    app.provider_setup = Some(ProviderSetupStep::SelectAzureResource {
                        entries,
                        selected,
                        error: None,
                    });
                }
            } else if pid == "router" {
                if app.finish_review_model_pick("router", "router") {
                    return;
                }
                // The Model Router is a virtual provider with no API key of
                // its own. Selecting it from the provider picker opens the
                // router cluster setup panel, mirroring `/provider router`.
                let providers = App::get_configured_providers_for_router(&app.storage);
                if providers.is_empty() {
                    app.status = crate::status_text::NO_CONCRETE_PROVIDERS.to_string();
                    app.push_log_no_agent(
                        crate::app::LogLevel::Warn,
                        "provider router: no concrete providers configured".to_string(),
                    );
                    // Keep the picker open so the user can choose a concrete
                    // provider to configure first.
                    app.provider_setup = Some(ProviderSetupStep::SelectProvider {
                        selected,
                        force_key_entry,
                    });
                } else {
                    app.provider_setup = Some(app.seeded_router_setup_step(providers));
                }
            } else {
                // Pre-fill the key field with the existing stored key (if
                // any) so the user can edit it rather than re-entering
                // from scratch.
                let existing_key = app.provider_api_key(pid).unwrap_or_default();
                app.provider_setup = Some(ProviderSetupStep::EnterKey {
                    provider_id: pid.to_string(),
                    provider_name: pname.to_string(),
                    key_field: crate::input_field::InputField::with_text(existing_key),
                    endpoint_field: if pid == "generic_openai" {
                        crate::input_field::InputField::with_text(
                            app.storage
                                .get_setting("generic_openai_api_base")
                                .ok()
                                .flatten()
                                .unwrap_or_default(),
                        )
                    } else if pid == "azure_foundry" {
                        crate::input_field::InputField::with_text(
                            app.storage
                                .get_setting("azure_foundry_api_base")
                                .ok()
                                .flatten()
                                .unwrap_or_default(),
                        )
                    } else {
                        crate::input_field::InputField::new()
                    },
                    active_field: 0,
                    error: None,
                });
            }
        }
        _ => {
            app.provider_setup = Some(ProviderSetupStep::SelectProvider {
                selected,
                force_key_entry,
            });
        }
    }
}

/// Handle a key while the provider setup dialog asks before clearing a
/// provider's stored credential.
///
/// Enter clears the credential; Esc leaves it alone. Both return to the
/// provider list the question was asked from, so the reader can go on to
/// another provider without reopening the flow.
fn on_clear_credential_confirm(
    app: &mut App,
    key: KeyInput,
    provider_id: String,
    provider_name: String,
    selected: usize,
    force_key_entry: bool,
) {
    match key.key {
        Key::Enter => {
            // The clear is best-effort, so its outcome is read back before it
            // is announced: the list this returns to recomputes its
            // stored-credential markers from storage, and a credential that
            // survived the delete must not be reported as cleared (FUNC-027).
            app.status = if app.clear_provider_credential(&provider_id) {
                crate::status_text::credential_cleared(&provider_name)
            } else {
                crate::status_text::credential_not_cleared(&provider_name)
            };
            app.provider_setup = Some(ProviderSetupStep::SelectProvider {
                selected,
                force_key_entry,
            });
        }
        Key::Esc => {
            app.provider_setup = Some(ProviderSetupStep::SelectProvider {
                selected,
                force_key_entry,
            });
        }
        _ => {
            app.provider_setup = Some(ProviderSetupStep::ClearCredentialConfirm {
                provider_id,
                provider_name,
                selected,
                force_key_entry,
            });
        }
    }
}

/// Handle a key while the provider setup dialog shows the API-key / endpoint entry form.
fn on_enter_key(
    app: &mut App,
    key: KeyInput,
    provider_id: String,
    provider_name: String,
    mut key_field: crate::input_field::InputField,
    mut endpoint_field: crate::input_field::InputField,
    mut active_field: u8,
) {
    match key.key {
        Key::Enter => {
            let trimmed = key_field.text().trim().to_string();
            if trimmed.is_empty() {
                app.provider_setup = Some(ProviderSetupStep::EnterKey {
                    provider_id,
                    provider_name,
                    key_field,
                    endpoint_field,
                    active_field,
                    error: Some("API key cannot be empty.".to_string()),
                });
            } else if provider_id == "copilot"
                && codemason_agent::provider::copilot::is_pat_token(&trimmed)
            {
                app.provider_setup = Some(ProviderSetupStep::EnterKey {
                          provider_id,
                          provider_name,
                          key_field,
                          endpoint_field,
                          active_field,
                          error: Some(
                              "PATs (github_pat_/ghp_) are not supported by                                the Copilot API. Run: gh auth refresh -s copilot"
                                  .to_string(),
                          ),
                      });
            } else {
                // FUNC-027: a failed credential write must be surfaced, not
                // silently dropped while the dialog advances as if the key
                // had been saved.
                if let Err(e) = app.storage.set_provider_auth(&provider_id, &trimmed) {
                    app.provider_setup = Some(ProviderSetupStep::EnterKey {
                        provider_id,
                        provider_name,
                        key_field,
                        endpoint_field,
                        active_field,
                        error: Some(format!(
                            "Failed to save API key: {e}. Check the credential store and retry."
                        )),
                    });
                    return;
                }
                if provider_id == "generic_openai" || provider_id == "azure_foundry" {
                    let endpoint = endpoint_field.text().trim();
                    let endpoint_result = if endpoint.is_empty() {
                        app.storage
                            .delete_setting(&format!("{provider_id}_api_base"))
                    } else {
                        app.storage
                            .set_setting(&format!("{provider_id}_api_base"), endpoint)
                    };
                    if let Err(e) = endpoint_result {
                        app.provider_setup = Some(ProviderSetupStep::EnterKey {
                            provider_id,
                            provider_name,
                            key_field,
                            endpoint_field,
                            active_field,
                            error: Some(format!(
                                "Failed to save endpoint: {e}. Check the credential store and retry."
                            )),
                        });
                        return;
                    }
                }
                let _ = app // INTENTIONAL: fallible wiring/persistence call; the in-memory state is authoritative
                    .storage
                    .delete_setting(&format!("provider_{provider_id}_disabled"));
                app.refresh_provider();
                app.provider_setup = Some(ProviderSetupStep::LoadingModels {
                    provider_id: provider_id.clone(),
                    provider_name: provider_name.clone(),
                });
                app.start_model_discovery(provider_id, provider_name);
            }
        }
        Key::Tab if provider_id == "generic_openai" || provider_id == "azure_foundry" => {
            active_field = if active_field == 0 { 1 } else { 0 };
            app.provider_setup = Some(ProviderSetupStep::EnterKey {
                provider_id,
                provider_name,
                key_field,
                endpoint_field,
                active_field,
                error: None,
            });
        }
        _ => {
            let is_endpoint = provider_id == "generic_openai" || provider_id == "azure_foundry";
            let target = if is_endpoint && active_field == 1 {
                &mut endpoint_field
            } else {
                &mut key_field
            };
            let consumed = target.handle_key(key);
            if !consumed
                && matches!(key.key, Key::Char('v') | Key::Char('V'))
                && key.mods.contains(Modifiers::CTRL)
                && !key.mods.contains(Modifiers::ALT)
            {
                target.paste_text_from_clipboard();
            }
            app.provider_setup = Some(ProviderSetupStep::EnterKey {
                provider_id,
                provider_name,
                key_field,
                endpoint_field,
                active_field,
                error: None,
            });
        }
    }
}

/// Handle a key while the provider setup dialog offers the Codex CLI sign-in
/// (FR-012).
fn on_offer_codex_import(app: &mut App, key: KeyInput, path: String, error: Option<String>) {
    match key.key {
        Key::Enter => import_openai_account_from_codex(app, &path),
        Key::Char('d') => start_openai_account_device_flow_setup(app),
        _ => {
            app.provider_setup = Some(ProviderSetupStep::OfferCodexImport { path, error });
        }
    }
}

/// Handle a key while the provider setup dialog shows the pending device-flow sign-in.
fn on_device_flow_pending(
    app: &mut App,
    key: KeyInput,
    flow: crate::app::DeviceFlowKind,
    user_code: String,
    verification_uri: String,
    error: Option<String>,
) {
    match key.key {
        Key::Esc => {
            if flow == crate::app::DeviceFlowKind::OpenAiAccount
                && let Some(cancel) = app.openai_account_device_flow.as_ref()
            {
                cancel.cancel();
            }
            app.provider_setup = None;
        }
        Key::Char('c') if !user_code.is_empty() => {
            crate::clipboard::set_clipboard_text(&user_code);
            app.status = crate::status_text::DEVICE_CODE_COPIED.to_string();
            app.provider_setup = Some(ProviderSetupStep::DeviceFlowPending {
                flow,
                user_code,
                verification_uri,
                error,
            });
        }
        _ => {
            // Keep showing the device flow pending UI - polling happens
            // in a background task and completes via the appropriate
            // device-flow completion event.
            app.provider_setup = Some(ProviderSetupStep::DeviceFlowPending {
                flow,
                user_code,
                verification_uri,
                error,
            });
        }
    }
}

/// Handle a key while the provider setup dialog shows the model picker.
fn on_select_model(
    app: &mut App,
    key: KeyInput,
    provider_id: String,
    provider_name: String,
    models: Vec<ModelPickerEntry>,
    selected: usize,
) {
    match key.key {
        Key::Char('f') if key.mods.contains(Modifiers::CTRL) => {
            // Toggle the highlighted model as a favourite and re-sort, keeping
            // the highlight on the same model.
            let mut models = models;
            let mut selected = selected;
            if let Some(entry) = models.get(selected).cloned() {
                let favorite = app.toggle_favorite_model(&entry.provider_id, &entry.id);
                app.sort_favorites_first(&mut models);
                selected = models
                    .iter()
                    .position(|m| m.provider_id == entry.provider_id && m.id == entry.id)
                    .unwrap_or(0);
                app.status = if favorite {
                    format!("favourite: {}", entry.name)
                } else {
                    format!("not a favourite: {}", entry.name)
                };
            }
            app.provider_setup = Some(ProviderSetupStep::SelectModel {
                provider_id,
                provider_name,
                models,
                selected,
            });
        }
        Key::Up => {
            let new = if models.is_empty() {
                0
            } else if selected == 0 {
                models.len() - 1
            } else {
                selected - 1
            };
            app.provider_setup = Some(ProviderSetupStep::SelectModel {
                provider_id,
                provider_name,
                models,
                selected: new,
            });
        }
        Key::Down => {
            let new = if models.is_empty() {
                0
            } else {
                (selected + 1) % models.len()
            };
            app.provider_setup = Some(ProviderSetupStep::SelectModel {
                provider_id,
                provider_name,
                models,
                selected: new,
            });
        }
        Key::Enter => {
            if let Some(entry) = models.get(selected).cloned() {
                if app.finish_review_model_pick(&provider_id, &entry.id) {
                    return;
                }
                // Ollama-family providers are boolean thinkers, but model
                // detection of reasoning support is unreliable. Always
                // show the reasoning selector so the user can override it.
                let force_selector =
                    is_ollama_family(&provider_id) || !entry.thinking_levels.is_empty();
                if force_selector {
                    let default_level = App::default_thinking_level_for_entry(&entry);
                    let thinking_levels =
                        if entry.thinking_levels.is_empty() && is_ollama_family(&provider_id) {
                            codemason_llm::providers::thinking::full_reasoning_levels()
                        } else {
                            entry.thinking_levels.clone()
                        };
                    let selected_level = thinking_levels
                        .iter()
                        .position(|level| *level == default_level)
                        .unwrap_or(0);
                    app.provider_setup = Some(ProviderSetupStep::SelectThinkingLevel {
                        provider_id,
                        provider_name,
                        model: ModelPickerEntry {
                            thinking_levels,
                            ..entry
                        },
                        selected: selected_level,
                    });
                } else {
                    let model_name = app.finalize_model_selection(
                        provider_id,
                        provider_name.clone(),
                        &entry,
                        ThinkingLevel::Off,
                    );
                    app.provider_setup = Some(ProviderSetupStep::Done {
                        provider_name,
                        model_name: Some(model_name),
                    });
                }
            } else if app.review_model_pick {
                app.provider_setup = Some(ProviderSetupStep::SelectModel {
                    provider_id,
                    provider_name,
                    models,
                    selected,
                });
            } else {
                app.provider_setup = Some(ProviderSetupStep::Done {
                    provider_name,
                    model_name: None,
                });
            }
        }
        _ => {
            app.provider_setup = Some(ProviderSetupStep::SelectModel {
                provider_id,
                provider_name,
                models,
                selected,
            });
        }
    }
}

/// Handle a key while the provider setup dialog shows the Azure resource picker.
fn on_select_azure_resource(
    app: &mut App,
    key: KeyInput,
    entries: Vec<codemason_agent::provider::azure_resource::AzureResourceEntry>,
    selected: usize,
    error: Option<String>,
) {
    match key.key {
        Key::Up => {
            let new = if selected == 0 {
                entries.len().saturating_sub(1)
            } else {
                selected - 1
            };
            app.provider_setup = Some(ProviderSetupStep::SelectAzureResource {
                entries,
                selected: new,
                error,
            });
        }
        Key::Down => {
            let new = if entries.is_empty() {
                0
            } else {
                (selected + 1) % entries.len()
            };
            app.provider_setup = Some(ProviderSetupStep::SelectAzureResource {
                entries,
                selected: new,
                error,
            });
        }
        Key::Enter => {
            if let Some(entry) = entries.get(selected) {
                if app.finish_review_model_pick("azure_resource", &entry.id) {
                    return;
                }
                // Persist selection (include api_type for re-hydration)
                let payload = serde_json::json!({
                    "id": entry.id,
                    "endpoint": entry.endpoint,
                    "api_key": entry.api_key,
                    "api_key_env": entry.api_key_env,
                    "api_type": entry.api_type,
                });
                // FUNC-027: persist the Azure Resource selection explicitly
                // and surface a storage failure instead of silently dropping
                // it while advancing to Done as if the choice was saved.
                let mut persist_err: Option<anyhow::Error> = None;
                for (key, value) in [
                    ("azure_resource_last_selection", payload.to_string()),
                    ("preferred_provider", "azure_resource".to_string()),
                    ("azure_resource_api_base", entry.endpoint.clone()),
                    ("selected_model", format!("azure_resource/{}", entry.id)),
                    (
                        "selected_model_ctx_window",
                        entry.context_window.unwrap_or(128_000).to_string(),
                    ),
                ] {
                    if let Err(e) = app.storage.set_setting(key, &value) {
                        tracing::warn!(key, error = %e, "failed to persist azure_resource selection");
                        persist_err = Some(e);
                    }
                }
                if let Some(e) = persist_err {
                    app.provider_setup = Some(ProviderSetupStep::SelectAzureResource {
                        entries,
                        selected,
                        error: Some(format!(
                            "Failed to save selection: {e}. Check the credential store and retry."
                        )),
                    });
                    return;
                }
                app.session.selected_model = Some(format!("azure_resource/{}", entry.id));
                app.session.selected_model_ctx_window =
                    Some(entry.context_window.unwrap_or(128_000));
                app.configured_provider = Some(ConfiguredProvider {
                    id: "azure_resource".to_string(),
                    name: "Azure Resource (File)".to_string(),
                    source: ProviderSource::Database,
                });
                app.provider_setup = Some(ProviderSetupStep::Done {
                    provider_name: "Azure Resource (File)".to_string(),
                    model_name: Some(entry.name.clone()),
                });
            }
        }
        _ => {
            app.provider_setup = Some(ProviderSetupStep::SelectAzureResource {
                entries,
                selected,
                error,
            });
        }
    }
}

/// Handle a key while the provider setup dialog shows the thinking-level picker.
fn on_select_thinking_level(
    app: &mut App,
    key: KeyInput,
    provider_id: String,
    provider_name: String,
    model: ModelPickerEntry,
    selected: usize,
) {
    match key.key {
        Key::Up => {
            let new = if selected == 0 {
                model.thinking_levels.len().saturating_sub(1)
            } else {
                selected - 1
            };
            app.provider_setup = Some(ProviderSetupStep::SelectThinkingLevel {
                provider_id,
                provider_name,
                model,
                selected: new,
            });
        }
        Key::Down => {
            let new = if model.thinking_levels.is_empty() {
                0
            } else {
                (selected + 1) % model.thinking_levels.len()
            };
            app.provider_setup = Some(ProviderSetupStep::SelectThinkingLevel {
                provider_id,
                provider_name,
                model,
                selected: new,
            });
        }
        Key::Enter => {
            if app.finish_review_model_pick(&provider_id, &model.id) {
                return;
            }
            let level = model
                .thinking_levels
                .get(selected)
                .copied()
                .unwrap_or(ThinkingLevel::Off);
            let model_name =
                app.finalize_model_selection(provider_id, provider_name.clone(), &model, level);
            app.provider_setup = Some(ProviderSetupStep::Done {
                provider_name,
                model_name: Some(model_name),
            });
        }
        _ => {
            app.provider_setup = Some(ProviderSetupStep::SelectThinkingLevel {
                provider_id,
                provider_name,
                model,
                selected,
            });
        }
    }
}

/// Handle a key while the provider setup dialog shows the agent picker.
fn on_select_agent(
    app: &mut App,
    key: KeyInput,
    agents: Vec<(String, String, bool)>,
    selected: usize,
) {
    match key.key {
        Key::Up => {
            let new = if agents.is_empty() {
                0
            } else if selected == 0 {
                agents.len() - 1
            } else {
                selected - 1
            };
            app.provider_setup = Some(ProviderSetupStep::SelectAgent {
                agents,
                selected: new,
            });
        }
        Key::Down => {
            let new = if agents.is_empty() {
                0
            } else {
                (selected + 1) % agents.len()
            };
            app.provider_setup = Some(ProviderSetupStep::SelectAgent {
                agents,
                selected: new,
            });
        }
        Key::Enter => {
            if let Some((name, _desc, _is_custom)) = agents.get(selected) {
                if let Some(idx) = app.cycleable_agents.iter().position(|a| a.name == *name) {
                    app.switch_to_agent_index(idx);
                }
            }
            app.provider_setup = None;
        }
        _ => {
            app.provider_setup = Some(ProviderSetupStep::SelectAgent { agents, selected });
        }
    }
}

/// Handle a key while the provider setup dialog shows the configured-provider picker.
fn on_select_configured_provider(
    app: &mut App,
    key: KeyInput,
    providers: Vec<ConfiguredProvider>,
    selected: usize,
) {
    match key.key {
        Key::Up => {
            let new = if selected == 0 {
                providers.len().saturating_sub(1)
            } else {
                selected - 1
            };
            app.provider_setup = Some(ProviderSetupStep::SelectConfiguredProvider {
                providers,
                selected: new,
            });
        }
        Key::Down => {
            let new = if providers.is_empty() {
                0
            } else {
                (selected + 1) % providers.len()
            };
            app.provider_setup = Some(ProviderSetupStep::SelectConfiguredProvider {
                providers,
                selected: new,
            });
        }
        Key::Enter => {
            if let Some(prov) = providers.get(selected).cloned() {
                let prov_id = prov.id.clone();
                let prov_name = prov.name.clone();
                // FR-003/FR-004: try persisted model restore, fallback to picker.
                if app
                    .try_restore_provider_model(&prov_id, &prov_name)
                    .is_some()
                {
                    // Model was restored - show the Done confirmation.
                    app.provider_setup = Some(ProviderSetupStep::Done {
                        provider_name: prov_name,
                        model_name: app
                            .session
                            .selected_model
                            .as_ref()
                            .and_then(|m| crate::app::model_part_from_selected_model(m))
                            .map(String::from),
                    });
                } else {
                    app.provider_setup = Some(ProviderSetupStep::LoadingModels {
                        provider_id: prov_id.clone(),
                        provider_name: prov_name.clone(),
                    });
                    app.start_model_discovery(prov_id, prov_name);
                }
            } else {
                app.provider_setup = None;
            }
        }
        _ => {
            app.provider_setup = Some(ProviderSetupStep::SelectConfiguredProvider {
                providers,
                selected,
            });
        }
    }
}

/// Handle a key while the provider setup dialog shows the provider configuration view.
fn on_show_provider_config(
    app: &mut App,
    key: KeyInput,
    providers: Vec<ConfiguredProvider>,
    selected: usize,
) {
    match key.key {
        Key::Up => {
            let new = if selected == 0 {
                providers.len().saturating_sub(1)
            } else {
                selected - 1
            };
            app.provider_setup = Some(ProviderSetupStep::ShowProviderConfig {
                providers,
                selected: new,
            });
        }
        Key::Down => {
            let new = if providers.is_empty() {
                0
            } else {
                (selected + 1) % providers.len()
            };
            app.provider_setup = Some(ProviderSetupStep::ShowProviderConfig {
                providers,
                selected: new,
            });
        }
        Key::Enter => {
            if let Some(prov) = providers.get(selected).cloned() {
                let report = if prov.id == "router" {
                    app.router_config_report(&app.provider_registry.clone())
                } else {
                    app.provider_config_report(&prov)
                };
                app.append_assistant_text(&report);
                app.status = crate::status_text::provider_shown(&prov.name);
            }
            app.provider_setup = None;
        }
        _ => {
            app.provider_setup = Some(ProviderSetupStep::ShowProviderConfig {
                providers,
                selected,
            });
        }
    }
}

/// Handle a key while the provider setup dialog shows the provider reset confirmation.
fn on_reset_provider(app: &mut App, key: KeyInput, selected: usize) {
    match key.key {
        Key::Up => {
            let new = if selected == 0 {
                PROVIDER_LIST.len() - 1
            } else {
                selected - 1
            };
            app.provider_setup = Some(ProviderSetupStep::ResetProvider { selected: new });
        }
        Key::Down => {
            let new = (selected + 1) % PROVIDER_LIST.len();
            app.provider_setup = Some(ProviderSetupStep::ResetProvider { selected: new });
        }
        Key::Enter => {
            let (pid, pname) = PROVIDER_LIST[selected];
            app.status = if app.clear_provider_credential(pid) {
                crate::status_text::provider_reset(pname)
            } else {
                format!("[err] Could not clear the stored credentials for {pname}")
            };
            app.provider_setup = None;
        }
        _ => {
            app.provider_setup = Some(ProviderSetupStep::ResetProvider { selected });
        }
    }
}

/// The GitLab setup form's state, moved in and out of
/// [`ProviderSetupStep::GitLabSetup`] on every key.
struct GitlabFields {
    url: crate::input_field::InputField,
    token: crate::input_field::InputField,
    active_field: u8,
    error: Option<String>,
}

impl GitlabFields {
    /// The step this state describes.
    fn into_step(self) -> ProviderSetupStep {
        ProviderSetupStep::GitLabSetup {
            url: self.url,
            token: self.token,
            active_field: self.active_field,
            error: self.error,
        }
    }

    /// The field being typed into: `true` for the token, `false` for the URL.
    fn on_token(&self) -> bool {
        self.active_field == 1
    }

    /// The active field.
    fn active_mut(&mut self) -> &mut crate::input_field::InputField {
        if self.on_token() {
            &mut self.token
        } else {
            &mut self.url
        }
    }
}

/// Handle a key while the provider setup dialog shows the GitLab setup form.
///
/// The form takes a narrower set of keys than [`crate::input_field::InputField::handle_key`]:
/// Ctrl+A, typing, Backspace, Delete, Left, Right, Home and End, each with
/// its `InputField` primitive. A Left, Right, Home or End clears the
/// selection and moves from the caret, whatever modifier is held.
fn on_gitlab_setup(app: &mut App, key: KeyInput, mut fields: GitlabFields) {
    match key.key {
        Key::Tab | Key::BackTab => {
            fields.active_field = if fields.on_token() { 0 } else { 1 };
            fields.error = fields.error.take();
        }
        Key::Enter => {
            let url = fields.url.text().trim().to_string();
            let tok = fields.token.text().trim().to_string();
            if url.is_empty() || tok.is_empty() {
                fields.error = Some("Both URL and token are required.".to_string());
                app.provider_setup = Some(fields.into_step());
                return;
            }
            app.provider_setup = Some(ProviderSetupStep::GitLabValidating {
                instance_url: url.clone(),
                token: tok.clone(),
            });
            start_gitlab_validation(app, url, tok);
            return;
        }
        Key::Char('a') if key.mods == Modifiers::CTRL => fields.active_mut().select_all(),
        Key::Char(c) if !key.mods.contains(Modifiers::CTRL) => {
            fields.active_mut().insert_char(c);
            fields.error = None;
        }
        Key::Backspace => {
            fields.active_mut().backspace();
            fields.error = None;
        }
        Key::Delete => {
            fields.active_mut().delete();
            fields.error = None;
        }
        Key::Left => fields.active_mut().move_left(),
        Key::Right => fields.active_mut().move_right(),
        Key::Home => fields.active_mut().move_home(),
        Key::End => fields.active_mut().move_end(),
        _ => {}
    }
    app.provider_setup = Some(fields.into_step());
}

/// Handle a key while the provider setup dialog shows the GitLab credential validation step.
fn on_gitlab_validating(app: &mut App, key: KeyInput, instance_url: String, token: String) {
    // Esc cancels and returns to the form
    if key.key == Key::Esc {
        app.provider_setup = Some(ProviderSetupStep::gitlab_setup(
            instance_url,
            token,
            Some("Validation cancelled.".to_string()),
        ));
    } else {
        app.provider_setup = Some(ProviderSetupStep::GitLabValidating {
            instance_url,
            token,
        });
    }
}

/// Whether a non-empty OpenAI account credential document is stored.
fn openai_account_has_stored_credential(app: &App) -> bool {
    match app.storage.get_provider_auth("openai_account") {
        Ok(Some(document)) => !document.trim().is_empty(),
        Ok(None) => false,
        Err(error) => {
            tracing::debug!(
                error = %error,
                "could not read the stored openai_account credential"
            );
            false
        }
    }
}

/// The Codex CLI auth file path when it holds an importable ChatGPT sign-in
/// (FR-012).
fn openai_account_codex_import_path() -> Option<String> {
    let path = codemason_agent::provider::openai_account::codex_cli_auth_path()?;
    match codemason_agent::provider::openai_account::read_codex_cli_credential(&path) {
        Ok(Some(_)) => Some(path.display().to_string()),
        Ok(None) => None,
        Err(error) => {
            tracing::debug!(
                error = %error,
                "could not inspect the Codex CLI credential at {}",
                path.display()
            );
            None
        }
    }
}

/// Copy the Codex CLI ChatGPT sign-in into `provider_auth` without modifying
/// the Codex file (FR-012), then open model discovery for the provider.
fn import_openai_account_from_codex(app: &mut App, path: &str) {
    let show_failure = |app: &mut App, message: String| {
        app.status = format!("[warn] {message}");
        app.push_log_no_agent(crate::app::LogLevel::Warn, message.clone());
        app.provider_setup = Some(ProviderSetupStep::OfferCodexImport {
            path: path.to_string(),
            error: Some(message),
        });
    };
    let credential = match codemason_agent::provider::openai_account::read_codex_cli_credential(
        std::path::Path::new(path),
    ) {
        Ok(Some(credential)) => credential,
        Ok(None) => {
            show_failure(
                app,
                "The Codex CLI sign-in is no longer available; choose another sign-in method."
                    .to_string(),
            );
            return;
        }
        Err(error) => {
            show_failure(
                app,
                format!("Could not read the Codex CLI sign-in: {error}"),
            );
            return;
        }
    };
    let document = match credential.to_json() {
        Ok(document) => document,
        Err(error) => {
            show_failure(
                app,
                format!("Could not prepare the Codex CLI sign-in for storage: {error}"),
            );
            return;
        }
    };
    if let Err(error) = app.storage.set_provider_auth("openai_account", &document) {
        show_failure(
            app,
            format!("Failed to save the OpenAI account credential: {error}"),
        );
        return;
    }
    if let Err(error) = app
        .storage
        .delete_setting("provider_openai_account_disabled")
    {
        tracing::warn!(
            provider = "openai_account",
            error = %error,
            "failed to clear the openai_account disabled flag after Codex import"
        );
    }
    app.refresh_provider();
    app.attach_provider_storage();
    app.status = "[ok] OpenAI account credential imported from Codex CLI".to_string();
    app.push_log_no_agent(
        crate::app::LogLevel::Info,
        "OpenAI account credential imported from Codex CLI".to_string(),
    );
    tracing::info!(
        provider = "openai_account",
        outcome = "imported",
        "OpenAI account credential imported from Codex CLI"
    );
    app.provider_setup = Some(ProviderSetupStep::LoadingModels {
        provider_id: "openai_account".to_string(),
        provider_name: "OpenAI Account (ChatGPT)".to_string(),
    });
    app.start_model_discovery(
        "openai_account".to_string(),
        "OpenAI Account (ChatGPT)".to_string(),
    );
}

/// Starts the OpenAI account device-authorization flow (FR-002, FR-003,
/// FR-004, FR-006) and spawns the background task that polls and exchanges.
///
/// The start call and the polling loop run off the UI thread. The task
/// publishes [`Event::OpenAiDeviceFlowStartResult`] once the user code is
/// available (so the dialog can show it) and [`Event::OpenAiDeviceFlowComplete`]
/// when the credential is issued or the flow fails; it never writes storage.
pub(crate) fn start_openai_account_device_flow_setup(app: &mut App) {
    let handle = match tokio::runtime::Handle::try_current() {
        Ok(handle) => handle,
        Err(_) => {
            app.status =
                "[warn] Async runtime not available for OpenAI account sign-in".to_string();
            app.provider_setup = None;
            app.push_log_no_agent(
                crate::app::LogLevel::Warn,
                "OpenAI account sign-in failed: no async runtime".to_string(),
            );
            return;
        }
    };

    let cancel = codemason_agent::provider::openai_account::DeviceFlowCancel::new();
    static OPENAI_DEVICE_FLOW_SEQ: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(1);
    let flow_id = OPENAI_DEVICE_FLOW_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    app.openai_account_device_flow = Some(cancel.clone());
    app.openai_account_device_flow_id = Some(flow_id);
    app.provider_setup = Some(ProviderSetupStep::LoadingModels {
        provider_id: "openai_account".to_string(),
        provider_name: "OpenAI Account (ChatGPT)".to_string(),
    });
    app.model_loading_state = Some(crate::app::ModelLoadingState {
        provider_id: "openai_account".to_string(),
        provider_name: "OpenAI Account (ChatGPT)".to_string(),
        started_at: std::time::Instant::now(),
    });

    let event_bus = app.event_bus.clone();
    handle.spawn(async move {
        let client = codemason_agent::provider::openai_account::OpenAiAccountDeviceClient::new();
        let start = match client.start_device_authorization().await {
            Ok(start) => start,
            Err(error) => {
                event_bus.publish(codemason_agent::event::Event::OpenAiDeviceFlowStartResult {
                    flow_id,
                    user_code: None,
                    verification_uri: None,
                    device_auth_id: None,
                    interval: None,
                    expires_in: None,
                    error: Some(format!("{error:#}")),
                });
                return;
            }
        };
        event_bus.publish(codemason_agent::event::Event::OpenAiDeviceFlowStartResult {
            flow_id,
            user_code: Some(start.user_code.clone()),
            verification_uri: Some(start.approval_url().to_string()),
            device_auth_id: Some(start.device_auth_id.clone()),
            interval: Some(start.interval.as_secs()),
            expires_in: Some(start.expires_in.as_secs()),
            error: None,
        });
        let outcome = client.run_device_authorization(&start, &cancel).await;
        let event = match outcome {
            Ok(credential) => match credential.to_json() {
                Ok(document) => codemason_agent::event::Event::OpenAiDeviceFlowComplete {
                    flow_id,
                    credential: Some(document),
                    error: None,
                },
                Err(error) => codemason_agent::event::Event::OpenAiDeviceFlowComplete {
                    flow_id,
                    credential: None,
                    error: Some(format!("{error:#}")),
                },
            },
            Err(error) => codemason_agent::event::Event::OpenAiDeviceFlowComplete {
                flow_id,
                credential: None,
                error: Some(format!("{error:#}")),
            },
        };
        event_bus.publish(event);
    });
}

/// Starts the Copilot device flow and spawns a background polling task.
///
/// The device-flow start (a network call to `github.com/login/device/code`)
/// is itself offloaded to a background task so the UI thread never blocks
/// (FR-002, FR-004).  When the start completes the background task publishes
/// [`Event::CopilotDeviceFlowStartResult`]; the event handler then sets the
/// `DeviceFlowPending` dialog and spawns the polling task.  On failure the
/// event handler reverts to the key-entry form with an error.
pub(crate) fn start_copilot_device_flow_setup(app: &mut App) {
    let handle = match tokio::runtime::Handle::try_current() {
        Ok(h) => h,
        Err(_) => {
            app.provider_setup = Some(ProviderSetupStep::EnterKey {
                provider_id: "copilot".to_string(),
                provider_name: "GitHub Copilot".to_string(),
                key_field: crate::input_field::InputField::new(),
                endpoint_field: crate::input_field::InputField::new(),
                active_field: 0,
                error: Some("Async runtime not available for device flow.".to_string()),
            });
            return;
        }
    };

    // Show the loading spinner while the device-flow start runs in the
    // background.
    app.provider_setup = Some(ProviderSetupStep::LoadingModels {
        provider_id: "copilot".to_string(),
        provider_name: "GitHub Copilot".to_string(),
    });
    app.model_loading_state = Some(crate::app::ModelLoadingState {
        provider_id: "copilot".to_string(),
        provider_name: "GitHub Copilot".to_string(),
        started_at: std::time::Instant::now(),
    });

    let event_bus = app.event_bus.clone();
    handle.spawn(async move {
        match codemason_agent::provider::copilot::start_copilot_device_flow().await {
            Ok(flow) => {
                event_bus.publish(
                    codemason_agent::event::Event::CopilotDeviceFlowStartResult {
                        user_code: Some(flow.user_code),
                        verification_uri: Some(flow.verification_uri),
                        device_code: Some(flow.device_code),
                        interval: Some(flow.interval),
                        error: None,
                    },
                );
            }
            Err(e) => {
                event_bus.publish(
                    codemason_agent::event::Event::CopilotDeviceFlowStartResult {
                        user_code: None,
                        verification_uri: None,
                        device_code: None,
                        interval: None,
                        error: Some(format!("{e:#}")),
                    },
                );
            }
        }
    });
}

/// Spawns an async task to validate a GitLab PAT and save credentials on success.
///
/// On completion the task publishes an `AgentError` event with the result,
/// and clears `provider_setup` (or reverts to the form with an error).
fn start_gitlab_validation(app: &mut App, instance_url: String, token: String) {
    let event_bus = app.event_bus.clone();
    let sid = app.session.session_id.clone().unwrap_or_default();
    let storage = app.storage.clone();

    let handle = match tokio::runtime::Handle::try_current() {
        Ok(h) => h,
        Err(_) => {
            app.provider_setup = Some(ProviderSetupStep::gitlab_setup(
                instance_url,
                token,
                Some("No async runtime available.".to_string()),
            ));
            return;
        }
    };

    handle.spawn(async move {
        match codemason_agent::gitlab::auth::validate_token(&instance_url, &token).await {
            Ok(username) => {
                // Save token (encrypted) and config to database
                let cfg = codemason_agent::gitlab::auth::GitLabConfig {
                    instance_url: instance_url.clone(),
                    username: username.clone(),
                };
                let mut errors = Vec::new();
                if let Err(e) = codemason_agent::gitlab::auth::save_token(storage.as_ref(), &token)
                {
                    errors.push(format!("token save: {e}"));
                }
                if let Err(e) = codemason_agent::gitlab::auth::save_config(storage.as_ref(), &cfg) {
                    errors.push(format!("config save: {e}"));
                }
                if errors.is_empty() {
                    event_bus.publish(codemason_agent::event::Event::AgentError {
                        session_id: sid,
                        error: format!(
                            "[ok] GitLab configured successfully!\n\n\
                             **Instance**: {instance_url}\n\
                             **Username**: {username}\n\
                             **Token**: saved (encrypted)"
                        ),
                    });
                } else {
                    event_bus.publish(codemason_agent::event::Event::AgentError {
                        session_id: sid,
                        error: format!(
                            "[warn] GitLab authenticated as {username} but failed to save: {}",
                            errors.join(", ")
                        ),
                    });
                }
                // Signal the TUI to close the dialog
                event_bus.publish(codemason_agent::event::Event::GitLabSetupComplete {
                    success: errors.is_empty(),
                    error: if errors.is_empty() {
                        None
                    } else {
                        Some(errors.join(", "))
                    },
                });
            }
            Err(e) => {
                event_bus.publish(codemason_agent::event::Event::GitLabSetupComplete {
                    success: false,
                    error: Some(format!("{e}")),
                });
            }
        }
    });
}

/// Handle key events when the MCP discover dialog is active.
///
/// `Up`/`Down` (or `k`/`j`) move the block cursor, `Space` toggles the
/// highlighted server's enabled state, and `Esc` dismisses the dialog. The list
/// scroll is re-clamped to keep the cursor visible at the next render.
async fn handle_mcp_discover_key(app: &mut App, key: KeyInput) {
    match key.key {
        // Dismiss on Escape
        Key::Esc => {
            app.mcp_discover = None;
        }

        // Move the block cursor up.
        Key::Up | Key::Char('k') => {
            if let Some(state) = app.mcp_discover.as_mut() {
                state.selected = state.selected.saturating_sub(1);
            }
        }

        // Move the block cursor down.
        Key::Down | Key::Char('j') => {
            if let Some(state) = app.mcp_discover.as_mut() {
                let last = state.servers.len().saturating_sub(1);
                if state.selected < last {
                    state.selected += 1;
                }
            }
        }

        Key::Home => {
            if let Some(state) = app.mcp_discover.as_mut() {
                state.selected = 0;
            }
        }

        Key::End => {
            if let Some(state) = app.mcp_discover.as_mut() {
                state.selected = state.servers.len().saturating_sub(1);
            }
        }

        // Toggle the highlighted server's enabled state.
        Key::Char(' ') => {
            let Some(srv) = app
                .mcp_discover
                .as_ref()
                .and_then(|s| s.servers.get(s.selected).cloned())
            else {
                return;
            };
            let row_enabled = app
                .mcp_discover
                .as_ref()
                .and_then(|s| s.enabled.get(s.selected).copied())
                .unwrap_or(false);
            let (feedback, enabled) = app.toggle_discovered_mcp_server(&srv, row_enabled).await;
            if let Some(state) = app.mcp_discover.as_mut() {
                state.feedback = Some(feedback);
                if let Some(row) = state.enabled.get_mut(state.selected) {
                    *row = enabled;
                }
            }
        }

        _ => {}
    }
}

/// Handle key events when the `/plugins list` dialog is active (spec `plugins`
/// FR-009).
///
/// `Up`/`Down` (or `k`/`j`) move the block cursor, `Home`/`End` jump to the first
/// or last row, `Space` toggles the highlighted plugin's enabled state (mirroring
/// the `/mcp discover` dialog), and `Esc` dismisses the dialog. The list scroll is
/// re-clamped to keep the cursor visible at the next render. `Space` on a
/// non-plugin body line (a capability block or the notice row) is a no-op: only
/// the leading table rows carry a plugin id.
async fn handle_plugins_list_key(app: &mut App, key: KeyInput) {
    match key.key {
        // Dismiss on Escape
        Key::Esc => {
            app.plugins_list = None;
        }

        // Move the block cursor up.
        Key::Up | Key::Char('k') => {
            if let Some(state) = app.plugins_list.as_mut() {
                state.selected = state.selected.saturating_sub(1);
            }
        }

        // Move the block cursor down.
        Key::Down | Key::Char('j') => {
            if let Some(state) = app.plugins_list.as_mut() {
                let last = state.view.body.len().saturating_sub(1);
                if state.selected < last {
                    state.selected += 1;
                }
            }
        }

        Key::Home => {
            if let Some(state) = app.plugins_list.as_mut() {
                state.selected = 0;
            }
        }

        Key::End => {
            if let Some(state) = app.plugins_list.as_mut() {
                state.selected = state.view.body.len().saturating_sub(1);
            }
        }

        // Toggle the highlighted plugin's enabled state. The plugin table rows are
        // the first `view.rows.len()` body lines, so a cursor on a trailing
        // capability block has no row to toggle and is ignored.
        Key::Char(' ') => {
            let Some((plugin_id, currently_enabled)) = app.plugins_list.as_ref().and_then(|s| {
                s.view
                    .rows
                    .get(s.selected)
                    .map(|row| (row.id.clone(), row.enabled))
            }) else {
                return;
            };
            let feedback = crate::app::toggle_plugin_enabled(app, &plugin_id, currently_enabled);
            // `toggle_plugin_enabled` rebuilds the panel; set the feedback line on
            // the fresh state so the next render shows the outcome.
            if let Some(state) = app.plugins_list.as_mut() {
                state.feedback = Some(feedback);
            }
        }

        _ => {}
    }
}

/// Handle key input when the right-click context menu is open.
///
/// Up/Down navigate items; Enter activates the highlighted item; Esc closes
/// without acting; any other key is ignored. `App::dispatch_key` sends only
/// those four keys here and closes the menu on any other key.
pub(crate) fn handle_context_menu_key(app: &mut App, key: KeyInput) {
    match key.key {
        Key::Esc => {
            app.context_menu = None;
        }

        Key::Up => {
            if let Some(ref mut menu) = app.context_menu {
                // Skip disabled items going upward.
                let count = menu.items.len();
                let mut idx = menu.selected;
                for _ in 0..count {
                    idx = (idx + count - 1) % count;
                    if menu.items[idx].1 {
                        menu.selected = idx;
                        break;
                    }
                }
            }
        }

        Key::Down => {
            if let Some(ref mut menu) = app.context_menu {
                let count = menu.items.len();
                let mut idx = menu.selected;
                for _ in 0..count {
                    idx = (idx + 1) % count;
                    if menu.items[idx].1 {
                        menu.selected = idx;
                        break;
                    }
                }
            }
        }

        Key::Enter => {
            if let Some(menu) = app.context_menu.clone() {
                let (action, enabled): (ContextAction, bool) = menu.items[menu.selected];
                if enabled {
                    app.execute_context_action(action);
                } else {
                    app.context_menu = None;
                }
            }
        }

        _ => {}
    }
}

/// Handle keyboard input inside the router cluster setup panel.
/// Navigation is entirely keyboard-driven: Tab switches between the provider
/// list (left) and the tier bucket columns (right). Space toggles a provider in
/// or out of the cluster palette. Enter opens the model picker for the selected
/// provider and assigns the chosen model to the active bucket. Ctrl+S saves the
/// cluster to `codemason.json`, preserving existing classifier weights/boundaries.
fn handle_router_setup_key(app: &mut App, key: KeyInput) {
    let Some(ProviderSetupStep::SetupRouter {
        providers,
        mut selected_provider_ids,
        mut selected_provider_index,
        mut draft_config,
        mut active_bucket,
        mut active_bucket_index,
        mut left_pane_focused,
        error: _,
    }) = app.provider_setup.take()
    else {
        return;
    };

    let mut error: Option<String> = None;

    match key.key {
        Key::Esc => {
            app.provider_setup = None;
            app.clear_review_model_pick();
            return;
        }
        Key::Tab => {
            left_pane_focused = !left_pane_focused;
            active_bucket_index = 0;
        }
        Key::Left if !left_pane_focused => {
            let tiers = Tier::all();
            let idx = tiers.iter().position(|t| *t == active_bucket).unwrap_or(0);
            active_bucket = *tiers
                .get((idx + tiers.len() - 1) % tiers.len())
                .unwrap_or(&Tier::Simple);
            active_bucket_index = 0;
        }
        Key::Right if !left_pane_focused => {
            let idx = Tier::all()
                .iter()
                .position(|t| *t == active_bucket)
                .unwrap_or(0);
            active_bucket = *Tier::all().get(idx + 1).unwrap_or(&Tier::Simple);
            active_bucket_index = 0;
        }
        Key::Up if key.mods.contains(Modifiers::CTRL) && !left_pane_focused => {
            if let Some(tier_config) = draft_config.tiers.get_mut(&active_bucket.to_string()) {
                if active_bucket_index > 0 && active_bucket_index < tier_config.models.len() {
                    tier_config
                        .models
                        .swap(active_bucket_index, active_bucket_index - 1);
                    active_bucket_index -= 1;
                }
            }
        }
        Key::Down if key.mods.contains(Modifiers::CTRL) && !left_pane_focused => {
            if let Some(tier_config) = draft_config.tiers.get_mut(&active_bucket.to_string()) {
                if active_bucket_index + 1 < tier_config.models.len() {
                    tier_config
                        .models
                        .swap(active_bucket_index, active_bucket_index + 1);
                    active_bucket_index += 1;
                }
            }
        }
        Key::Up => {
            if left_pane_focused {
                if providers.is_empty() {
                    selected_provider_index = 0;
                } else {
                    selected_provider_index = if selected_provider_index == 0 {
                        providers.len() - 1
                    } else {
                        selected_provider_index - 1
                    };
                }
            } else {
                let models = draft_config
                    .tiers
                    .get(&active_bucket.to_string())
                    .map(|t| t.models.len())
                    .unwrap_or(0);
                if models == 0 {
                    active_bucket_index = 0;
                } else {
                    active_bucket_index = if active_bucket_index == 0 {
                        models - 1
                    } else {
                        active_bucket_index - 1
                    };
                }
            }
        }
        Key::Down => {
            if left_pane_focused {
                if providers.is_empty() {
                    selected_provider_index = 0;
                } else {
                    selected_provider_index = (selected_provider_index + 1) % providers.len();
                }
            } else {
                let models = draft_config
                    .tiers
                    .get(&active_bucket.to_string())
                    .map(|t| t.models.len())
                    .unwrap_or(0);
                if models == 0 {
                    active_bucket_index = 0;
                } else {
                    active_bucket_index = (active_bucket_index + 1) % models;
                }
            }
        }
        Key::Char(' ') if left_pane_focused => {
            if let Some(provider) = providers.get(selected_provider_index) {
                let id = provider.id.clone();
                if selected_provider_ids.contains(&id) {
                    selected_provider_ids.retain(|x| x != &id);
                    // Remove any existing assignments for this provider from
                    // every tier so the cluster stays consistent.
                    for tier_config in draft_config.tiers.values_mut() {
                        tier_config.models.retain(|entry| entry.provider_id != id);
                    }
                } else {
                    selected_provider_ids.push(id);
                }
            }
        }
        Key::Enter => {
            let provider = if left_pane_focused {
                providers.get(selected_provider_index).cloned()
            } else {
                providers
                    .get(selected_provider_index)
                    .filter(|p| selected_provider_ids.contains(&p.id))
                    .cloned()
            };
            if let Some(provider) = provider {
                if !selected_provider_ids.contains(&provider.id) {
                    error = Some("Select provider with Space first".to_string());
                } else {
                    let models = app.models_for_provider(&provider.id);
                    if models.is_empty() {
                        error = Some(format!("No models available for {}", provider.name));
                    } else {
                        app.router_draft_providers = providers.clone();
                        app.router_draft_selected_ids = selected_provider_ids.clone();
                        app.router_draft_config = Some(draft_config.clone());
                        app.provider_setup = Some(ProviderSetupStep::SelectRouterModel {
                            provider_id: provider.id,
                            provider_name: provider.name,
                            models,
                            selected: 0,
                            target_tier: active_bucket,
                        });
                        return;
                    }
                }
            }
        }
        Key::Char('s') if key.mods.contains(Modifiers::CTRL) => {
            let has_any = draft_config.tiers.values().any(|tc| !tc.models.is_empty());
            if !has_any {
                error = Some("At least one tier must contain a model".to_string());
            } else {
                app.pending_router_save = Some(draft_config.clone());
                app.provider_setup = Some(ProviderSetupStep::SetupRouter {
                    providers,
                    selected_provider_ids,
                    selected_provider_index,
                    draft_config,
                    active_bucket,
                    active_bucket_index,
                    left_pane_focused,
                    error,
                });
                return;
            }
        }
        Key::Delete if !left_pane_focused => {
            if let Some(tier_config) = draft_config.tiers.get_mut(&active_bucket.to_string()) {
                if active_bucket_index < tier_config.models.len() {
                    tier_config.models.remove(active_bucket_index);
                    if active_bucket_index >= tier_config.models.len() && active_bucket_index > 0 {
                        active_bucket_index -= 1;
                    }
                }
            }
        }
        _ => {}
    }

    app.provider_setup = Some(ProviderSetupStep::SetupRouter {
        providers,
        selected_provider_ids,
        selected_provider_index,
        draft_config,
        active_bucket,
        active_bucket_index,
        left_pane_focused,
        error,
    });
}

/// Handle keyboard input inside the router model picker sub-dialog.
/// Esc cancels and returns to the router setup panel without assigning a model.
/// Up/Down navigate the model list. Enter assigns the selected model to the
/// target tier and returns to the bucket pane.
fn handle_router_model_picker_key(app: &mut App, key: KeyInput) {
    let Some(ProviderSetupStep::SelectRouterModel {
        provider_id,
        provider_name,
        models,
        selected,
        target_tier,
    }) = app.provider_setup.take()
    else {
        return;
    };

    match key.key {
        Key::Esc => {
            // Restore the stashed router setup state, returning focus to the
            // provider palette.
            let draft_config = app.router_draft_config.take().unwrap_or_default();
            app.provider_setup = Some(ProviderSetupStep::SetupRouter {
                providers: app.router_draft_providers.clone(),
                selected_provider_ids: app.router_draft_selected_ids.clone(),
                selected_provider_index: app
                    .router_draft_providers
                    .iter()
                    .position(|p| p.id == provider_id)
                    .unwrap_or(0),
                draft_config,
                active_bucket: target_tier,
                active_bucket_index: 0,
                left_pane_focused: true,
                error: None,
            });
            app.router_draft_providers.clear();
            app.router_draft_selected_ids.clear();
        }
        Key::Up => {
            let new = if models.is_empty() {
                0
            } else if selected == 0 {
                models.len() - 1
            } else {
                selected - 1
            };
            app.provider_setup = Some(ProviderSetupStep::SelectRouterModel {
                provider_id,
                provider_name,
                models,
                selected: new,
                target_tier,
            });
        }
        Key::Down => {
            let new = if models.is_empty() {
                0
            } else {
                (selected + 1) % models.len()
            };
            app.provider_setup = Some(ProviderSetupStep::SelectRouterModel {
                provider_id,
                provider_name,
                models,
                selected: new,
                target_tier,
            });
        }
        Key::Enter => {
            if let Some(model) = models.get(selected).cloned() {
                let mut draft_config = app.router_draft_config.take().unwrap_or_default();
                let tier_key = target_tier.to_string();
                let tier_config = draft_config.tiers.entry(tier_key).or_default();
                // Prevent recursive routing: the router must never route to itself.
                if provider_id == "router" {
                    app.provider_setup = Some(ProviderSetupStep::SetupRouter {
                        providers: app.router_draft_providers.clone(),
                        selected_provider_ids: app.router_draft_selected_ids.clone(),
                        selected_provider_index: app
                            .router_draft_providers
                            .iter()
                            .position(|p| p.id == provider_id)
                            .unwrap_or(0),
                        draft_config,
                        active_bucket: target_tier,
                        active_bucket_index: 0,
                        left_pane_focused: true,
                        error: Some("The router cannot route to itself".to_string()),
                    });
                    app.router_draft_providers.clear();
                    app.router_draft_selected_ids.clear();
                    return;
                }

                // Avoid duplicate exact provider/model pairs in the same tier.
                let already_present = tier_config
                    .models
                    .iter()
                    .any(|entry| entry.provider_id == provider_id && entry.model == model.id);
                if !already_present {
                    tier_config
                        .models
                        .push(codemason_llm::providers::router_config::TierEntry {
                            provider_id: provider_id.clone(),
                            model: model.id.clone(),
                        });
                }
                let new_bucket_index = tier_config.models.len().saturating_sub(1);
                app.provider_setup = Some(ProviderSetupStep::SetupRouter {
                    providers: app.router_draft_providers.clone(),
                    selected_provider_ids: app.router_draft_selected_ids.clone(),
                    selected_provider_index: app
                        .router_draft_providers
                        .iter()
                        .position(|p| p.id == provider_id)
                        .unwrap_or(0),
                    draft_config,
                    active_bucket: target_tier,
                    active_bucket_index: new_bucket_index,
                    left_pane_focused: false,
                    error: None,
                });
                app.router_draft_providers.clear();
                app.router_draft_selected_ids.clear();
            } else {
                app.provider_setup = Some(ProviderSetupStep::SelectRouterModel {
                    provider_id,
                    provider_name,
                    models,
                    selected,
                    target_tier,
                });
            }
        }
        _ => {
            app.provider_setup = Some(ProviderSetupStep::SelectRouterModel {
                provider_id,
                provider_name,
                models,
                selected,
                target_tier,
            });
        }
    }
}
