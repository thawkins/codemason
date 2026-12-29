//! Keyboard event handling for the GUI.
use std::sync::atomic::Ordering;

use crate::input_event::{Key, KeyInput, Modifiers};

use codemason_agent::event::Event;

use crate::app::HandleOutcome;
use crate::input::{self, InputAction};

// Prompt optimization templates

/// Number of lines moved per `Shift+Up`/`Shift+Down` or page-scroll key
/// in the message window and the side panels. A single named step keeps
/// every scroll surface moving by the same amount (LOW-4).
const SCROLL_STEP_LINES: u16 = 3;

// State types from app/state.rs
use crate::app::state::{App, LogLevel, ProviderSetupStep, SelectionPane};

// Helpers
use crate::app::helpers::short_session_id;

/// Dense rows of the Auto-fix pane that `AutofixPanelView::text_lines` does
/// not count: the `Last poll` strip's spacing and the **Check now** button.
const AUTOFIX_CHROME_ROWS: usize = 4;

// Re-export status types from theme

/// Default autopilot wall-clock limit applied by the `Alt+O` toggle.
///
/// The key toggle is a one-keystroke action with no way to pass flags, so it
/// applies a bounded limit: an unbounded autopilot started by a stray `Alt+O`
/// would keep sending continuation turns until the agent called
/// `task_complete`. `/autopilot on` without flags still starts an unbounded
/// run for users who deliberately want one.
fn alt_o_default_autopilot_time_limit() -> u64 {
    5000
}

impl App {
    /// Opens the `/theme` picker on the current theme.
    pub fn open_theme_picker(&mut self) {
        let entries: Vec<String> = std::iter::once("system")
            .chain(self.themes.names())
            .map(str::to_string)
            .collect();
        let current = self.theme.display_name();
        let selected = entries.iter().position(|e| e == current).unwrap_or(0);
        self.theme_picker = Some(crate::app::state::ThemePickerState {
            entries,
            selected,
            original: self.theme.clone(),
        });
    }

    /// Moves the `/theme` picker's highlight to `index` and previews that
    /// theme in the window. An index past the list is ignored.
    pub fn theme_picker_select(&mut self, index: usize) {
        let Some(picker) = self.theme_picker.as_mut() else {
            return;
        };
        let Some(entry) = picker.entries.get(index) else {
            return;
        };
        // Row 0 is `system`; every other row is a catalog name, taken as is
        // so a user theme called `dark` is not read as the `dark` alias.
        let selection = if index == 0 {
            crate::theme_tokens::ThemeSelection::System
        } else {
            crate::theme_tokens::ThemeSelection::Named(entry.clone())
        };
        picker.selected = index;
        self.theme = selection;
    }

    /// Switches the window to `selection` and saves it as the startup theme
    /// (the `theme` config key), so a restart keeps it.
    ///
    /// The switch always applies; a save failure is logged and shown in the
    /// status line, and a later switch that saves clears that warning again.
    pub(crate) fn commit_theme(&mut self, selection: crate::theme_tokens::ThemeSelection) {
        self.theme = selection;
        let name = self.theme.display_name().to_string();
        match crate::theme_tokens::persist(&name) {
            Ok(()) => self.clear_resolved_status(crate::status_text::THEME_NOT_SAVED),
            Err(err) => {
                tracing::warn!(theme = %name, error = %err, "failed to save the theme");
                self.status = crate::status_text::theme_not_saved(&name, &err);
            }
        }
    }

    /// Serves a key while the `/theme` picker is open: Up/Down (or k/j) move
    /// the highlight and preview the theme, Enter keeps it, `e` opens the
    /// editor on the highlighted theme, Esc or `q` restores the theme the
    /// picker opened on.
    ///
    /// `e` is the keyboard path to the per-row edit button the picker draws:
    /// without it that action is pointer-only, and the picker is the only
    /// place the editor is reached from. The `system` row has no colours of
    /// its own, so it opens nothing - exactly as it draws no button.
    pub(crate) fn handle_theme_picker_key(&mut self, key: KeyInput) {
        use crate::input_event::Key;
        let Some(picker) = self.theme_picker.as_ref() else {
            return;
        };
        let selected = picker.selected;
        let highlighted = picker.entries.get(selected).cloned();
        match key.key {
            Key::Esc | Key::Char('q') => {
                if let Some(picker) = self.theme_picker.take() {
                    self.theme = picker.original;
                }
            }
            Key::Up | Key::Char('k') if selected > 0 => self.theme_picker_select(selected - 1),
            Key::Down | Key::Char('j') => self.theme_picker_select(selected + 1),
            Key::Enter => {
                self.theme_picker = None;
                self.commit_theme(self.theme.clone());
            }
            Key::Char('e') => {
                // Row 0 is `system`, which has no colours to edit.
                if selected > 0
                    && let Some(name) = highlighted.as_deref()
                {
                    self.open_theme_editor(name);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn handle_history_picker_key(&mut self, key: KeyInput) {
        use crate::input_event::Key;
        let picker = match self.history_picker.as_mut() {
            Some(p) => p,
            None => return,
        };
        match key.key {
            Key::Esc | Key::Char('q') => {
                self.history_picker = None;
            }
            Key::Up | Key::Char('k') if picker.selected > 0 => {
                picker.selected -= 1;
                if picker.selected < picker.scroll_offset {
                    picker.scroll_offset = picker.selected;
                }
            }
            Key::Down | Key::Char('j') if picker.selected + 1 < picker.entries.len() => {
                picker.selected += 1;
            }
            Key::Enter => {
                // A highlight past the end (an empty list) chooses nothing
                // and only closes the picker.
                let chosen = picker.entries.get(picker.selected).cloned();
                self.history_picker = None;
                if let Some(chosen) = chosen {
                    self.session.input = chosen;
                    self.set_cursor_char_index_clamped(self.input_len_chars());
                }
            }
            Key::Char('c') => {
                // Copy the highlighted entry to the clipboard without closing
                // the picker, so several entries can be copied in one session.
                // With no entry highlighted there is nothing to copy.
                if let Some(chosen) = picker.entries.get(picker.selected).cloned() {
                    crate::clipboard::set_clipboard_text(&chosen);
                    self.status = crate::status_text::HISTORY_COPIED.to_string();
                }
            }
            _ => {}
        }
    }

    /// Dispatch keyboard navigation for the `/config list` save-picker overlay.
    ///
    /// Mirrors the history picker: Up/Down (or k/j) move the selection,
    /// Enter restores the highlighted backup over the global `codemason.json`,
    /// and Esc/q close the picker without taking any action.
    pub fn handle_config_save_picker_key(&mut self, key: KeyInput) {
        use crate::input_event::Key;

        let picker = match self.config_save_picker.as_mut() {
            Some(p) => p,
            None => return,
        };

        match key.key {
            Key::Esc | Key::Char('q') => {
                self.config_save_picker = None;
                self.status = crate::status_text::CONFIG_LIST_CANCELLED.to_string();
            }
            Key::Up | Key::Char('k') if picker.selected > 0 => {
                picker.selected -= 1;
                if picker.selected < picker.scroll_offset {
                    picker.scroll_offset = picker.selected;
                }
            }
            Key::Down | Key::Char('j') if picker.selected + 1 < picker.entries.len() => {
                picker.selected += 1;
            }
            Key::Enter => {
                // A highlight past the end (an empty list) restores nothing
                // and only closes the picker.
                let Some(backup) = picker.entries.get(picker.selected).cloned() else {
                    self.config_save_picker = None;
                    self.status = crate::status_text::CONFIG_LIST_CANCELLED.to_string();
                    return;
                };
                let config_dir = picker.config_dir.clone();
                self.config_save_picker = None;

                match codemason_config::Config::restore_global_config(Some(&config_dir), &backup) {
                    Ok(target) => {
                        // The restore rewrites the global config out of band (a
                        // direct file write, not a `Config::save`), so the M-025
                        // on-disk load cache must be dropped before the flags are
                        // re-read; otherwise the stale cached config is served and
                        // the runtime flags keep their pre-restore values (the
                        // status bar would keep showing YOLO on after restoring a
                        // `yolo: false` backup).
                        codemason_config::Config::invalidate_load_cache();
                        if let Ok(reloaded) = codemason_config::Config::load_for(&self.cwd_path) {
                            codemason_config::sync_runtime_flags(&reloaded);
                        }
                        self.session_processor.invalidate_config_cache();
                        let name = backup
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("<unknown>");
                        self.append_assistant_text(&format!(
                            "From: /config list\n[ok] **Restored configuration from `{name}`**\n\n\
                             Active config file updated:\n  `{}`",
                            target.display()
                        ));
                        self.push_log_no_agent(
                            LogLevel::Info,
                            format!(
                                "config list: restored {} -> {}",
                                backup.display(),
                                target.display()
                            ),
                        );
                        self.status = crate::status_text::CONFIG_RESTORED.to_string();
                    }
                    Err(e) => {
                        let name = backup
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("<unknown>");
                        self.append_assistant_text(&format!(
                            "From: /config list\n[x] **Failed to restore `{name}`:**\n  {e}"
                        ));
                        self.push_log_no_agent(
                            LogLevel::Error,
                            format!("config list: restore failed: {e}"),
                        );
                        self.status = "config: restore error".to_string();
                    }
                }
            }
            _ => {}
        }
    }

    /// Halt the running agent turn (Esc / Ctrl+X): set the
    /// turn cancel flag and raise the goal-driven loop interrupt (FR-016).
    /// A no-op when no turn is running (`cancel_flag` unset).
    pub(crate) fn halt_running_agent(&mut self) {
        if let Some(ref flag) = self.session.cancel_flag {
            flag.store(true, Ordering::Relaxed);
            // T-011 (FR-016): an active goal-driven loop stops at
            // the next inter-stage safe point with status
            // `interrupted` instead of dying silently.
            if let Some(ref sid) = self.session.session_id
                && self.session_processor.request_loop_interrupt(sid)
            {
                self.status =
                    "loop: interrupt requested - stopping after the current stage...".to_string();
            } else {
                self.status = crate::status_text::HALTING.to_string();
            }
            self.push_log_no_agent(
                LogLevel::Warn,
                "User pressed Esc or Ctrl+X - halting agent".to_string(),
            );
        }
    }

    /// Toggle YOLO mode, persist the new state and report it.
    ///
    /// This is the one path every UI toggle shares (`Alt+Y`, `/yolo`, and the
    /// status bar's [`yolo_toggle`](crate::app::App::toggle_yolo) button), so
    /// the status line, the log entry and the persisted value cannot diverge
    /// between them.
    ///
    /// # Returns
    ///
    /// The new state, or `None` when it could not be persisted (the runtime
    /// flag is then left as it was and the failure is reported).
    pub fn toggle_yolo(&mut self) -> Option<bool> {
        match codemason_config::yolo::toggle_persist() {
            Ok(enabled) => {
                self.status = crate::status_text::yolo_mode(enabled);
                self.push_log_no_agent(
                    if enabled {
                        LogLevel::Warn
                    } else {
                        LogLevel::Info
                    },
                    crate::status_text::yolo_mode(enabled),
                );
                Some(enabled)
            }
            Err(e) => {
                self.status = format!("[!] failed to persist YOLO mode: {e}");
                self.push_log_no_agent(LogLevel::Error, format!("YOLO persist failed: {e}"));
                None
            }
        }
    }

    /// Dispatch a key press to the active UI region and report the outcome.
    ///
    /// # Arguments
    /// * `input` - the key press (frontends filter out releases first).
    ///
    /// # Returns
    /// [`HandleOutcome::Quit`] when the key stopped the app
    /// (`is_running` is now `false`), otherwise [`HandleOutcome::Consumed`].
    pub async fn handle_key(&mut self, input: KeyInput) -> HandleOutcome {
        self.dispatch_key(input).await;
        if self.is_running {
            HandleOutcome::Consumed
        } else {
            HandleOutcome::Quit
        }
    }

    /// Dispatch a key event to the active UI region (history picker, agent /
    /// teams dialog, slash menu, context menu, or the main input editor).
    /// Asserts UI invariants and logs the transition for diagnostics.
    ///
    /// The routing order is the precedence order: the first region that
    /// consumes the key wins and nothing after it sees the key.
    async fn dispatch_key(&mut self, key: KeyInput) {
        let before_input = self.session.input.clone();
        let before_cursor = self.session.input_cursor;
        // The quit confirmation owns the keyboard outright: it asks a question
        // that ends the app, so no context menu, cost banner, overlay or input
        // editor may take a key from it. `input::handle_key` serves it first
        // for every other caller; this is the one that would otherwise let an
        // open overlay answer first.
        if self.quit_confirm_open {
            if let Some(action) = input::handle_key(self, key).await {
                // The dialog's arms either quit or dismiss it, so whatever
                // route the action returns still ends this dispatch: the
                // trailing invariant check and transition log run below, and
                // no overlay or input editor sees the key.
                let _route = self.apply_input_action(action).await;
            }
            self.assert_input_cursor_invariant();
            self.debug_log_input_transition("key-quit-confirm", &before_input, before_cursor);
            return;
        }
        // Any key drops a text selection. An open context menu takes its
        // own keys - Up/Down move its cursor, Enter runs the item, Esc closes
        // it (the GUI closes the menu by sending Esc, so that Esc never falls
        // through to halting a running turn); any other key closes the menu
        // and is handled as usual.
        self.text_selection = None;
        if self.context_menu.is_some() {
            if matches!(key.key, Key::Up | Key::Down | Key::Enter | Key::Esc) {
                input::handle_context_menu_key(self, key);
                return;
            }
            self.context_menu = None;
        }
        if self.dismiss_run_cost_banner_for_key(key) == KeyRoute::Handled {
            return;
        }
        if let Some(label) = self.route_overlay_key(key).await {
            self.assert_input_cursor_invariant();
            self.debug_log_input_transition(label, &before_input, before_cursor);
            return;
        }
        if let Some(action) = input::handle_key(self, key).await
            && self.apply_input_action(action).await == KeyRoute::Handled
        {
            return;
        }
        self.assert_input_cursor_invariant();
        self.debug_log_input_transition("key", &before_input, before_cursor);
    }
}

/// Whether a key-dispatch step ended the dispatch.
///
/// `Handled` means the caller must return at once (skipping every later
/// step, including the trailing invariant check and transition log);
/// `NotHandled` means dispatch continues with the next step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyRoute {
    /// The step ended the dispatch; return immediately.
    Handled,
    /// Continue with the next dispatch step.
    NotHandled,
}

impl App {
    /// Dismiss the transient run-cost banner, if one is showing.
    ///
    /// # Arguments
    /// * `key` - the key press being dispatched.
    ///
    /// # Returns
    /// [`KeyRoute::Handled`] when the key was consumed solely to clear the
    /// banner, otherwise [`KeyRoute::NotHandled`] (no banner, or the key
    /// must still reach normal processing).
    fn dismiss_run_cost_banner_for_key(&mut self, key: KeyInput) -> KeyRoute {
        // Dismiss the transient run-cost banner on any keypress (FR-012).
        // Non-character keys (Esc, arrows, Enter, modifier-only, etc.) are
        // consumed solely to clear the banner.  A plain printable character,
        // however, is the user starting to type their next message - we clear
        // the banner but let the character fall through to normal input
        // processing so the first keystroke is not lost.
        if self.session.run_cost_banner.take().is_some() {
            self.session.run_cost_banner_at = None;
            let is_plain_char = matches!(key.key, Key::Char(_))
                && !key.mods.contains(Modifiers::CTRL)
                && !key.mods.contains(Modifiers::ALT);
            // Every key while a two-option confirmation is open falls through
            // to normal processing instead of being consumed by the banner: a
            // confirmation dialog must never appear dead mid-run, and its
            // answer must never be swallowed by the banner's dismissal.
            //
            // Each of these dialogs answers by moving the choice to the clicked
            // button first and then pressing `Enter`: with the confirming option
            // selected, its `Cancel`/`No` button sends `Right` then `Enter`. A
            // banner that used up that `Right` left the confirming option
            // selected, so the `Enter` behind it answered the opposite of the
            // button that was clicked - a click on `No` that cleared the
            // project's memory. Naming the dialogs here once, rather than adding
            // one to the list whenever a new dialog is written, is what keeps
            // the next one from being exposed.
            let is_choice_confirm = self.row_action_confirm_open()
                || self.merge_it_confirm_open()
                || self.db_prune_confirm_open
                || self.compact_prune_confirm_open
                || self.memory_clear_confirm_open
                || self.queue_clear_confirm_open;
            // The `Rename session` dialog is the same case: it owns the
            // keyboard and answers `Enter` (save) and `Esc` (cancel), and a
            // run finishing while it is open must not turn its first answer
            // into a banner dismissal.
            let is_rename = self.sidebar.rename.is_some();
            // The quit confirmation answers `Enter` (quit) and `Esc` (cancel);
            // a banner dismissal must never eat the answer that decides
            // whether the app exits.
            let is_quit = self.quit_confirm_open;
            // The provider setup flow (the provider list and the model picker
            // the Reviews dialog opens, the router panels, ...) is driven by
            // `Enter` and `Esc`, which its buttons send through the App: a
            // banner must not turn the answer into a dismissal, or the picker
            // appears dead and the choice is lost when it is closed.
            let is_provider_setup = self.provider_setup.is_some();
            // The always-on quit keys (Ctrl+C/Ctrl+D) also fall through, so
            // quitting works identically while the cost banner is showing
            // (LOW-6).
            if !is_plain_char
                && !is_choice_confirm
                && !is_rename
                && !is_quit
                && !is_provider_setup
                && !input::is_global_quit_key(key)
            {
                return KeyRoute::Handled;
            }
        }
        KeyRoute::NotHandled
    }

    /// Offer the key to the open overlays, modals and windows in precedence
    /// order: config-save picker, command palette, theme editor, theme
    /// picker, history picker, row-action confirmation, Agents window, Teams
    /// window.
    ///
    /// # Arguments
    /// * `key` - the key press being dispatched.
    ///
    /// # Returns
    /// The transition-log label of the overlay that consumed the key, or
    /// `None` when no overlay took it and it must reach the input editor.
    async fn route_overlay_key(&mut self, key: KeyInput) -> Option<&'static str> {
        // Config-save picker intercepts all keys while it is open - except the
        // global quit keys, which must keep working from every screen (LOW-6).
        if self.config_save_picker.is_some() && !input::is_global_quit_key(key) {
            self.handle_config_save_picker_key(key);
            return Some("key-config-save-picker");
        }
        // The command palette takes its keys while it is open, except the
        // global quit keys; typing goes to its search field.
        if self.palette.is_some() && !input::is_global_quit_key(key) {
            self.handle_palette_key(key).await;
            return Some("key-palette");
        }
        // The theme editor sits on top of the theme picker and takes every
        // key while it is open: Esc cancels the edit (asking once when there
        // are unsaved edits), the rest is swallowed
        // (its fields are typed into by the frontend). The global quit keys
        // still work.
        if self.theme_editor.is_some() && !input::is_global_quit_key(key) {
            if key.key == Key::Esc {
                self.escape_theme_edit();
            }
            return Some("key-theme-editor");
        }
        // The theme picker intercepts all keys while it is open, except the
        // global quit keys.
        if self.theme_picker.is_some() && !input::is_global_quit_key(key) {
            self.handle_theme_picker_key(key);
            return Some("key-theme-picker");
        }
        // History picker intercepts all keys while it is open - except the
        // global quit keys, which must keep working from every screen (LOW-6).
        if self.history_picker.is_some() && !input::is_global_quit_key(key) {
            self.handle_history_picker_key(key);
            return Some("key-history-picker");
        }
        // Destructive row-action confirmation dialog (spec `agentui` T-009):
        // while it is open it owns the keyboard, before the Agents/Teams arms
        // so no `Space`/`Shift+K` can perform or repeat the destructive action
        // behind it, and before the input buffer so no keystroke leaks
        // (FR-036, FR-037, FR-040, FR-069). `Left`/`Right`/`Tab`/`BackTab`
        // move between `Yes` and `No`, `Enter` selects, `Esc` dismisses;
        // everything else is swallowed so nothing reaches the input buffer.
        if self.row_action_confirm_open() {
            self.route_row_action_confirm_key(key);
            return Some("key-row-action-confirm");
        }
        None
    }

    /// Answer the destructive row-action confirmation dialog with `key`.
    ///
    /// # Arguments
    /// * `key` - the key press being dispatched.
    fn route_row_action_confirm_key(&mut self, key: KeyInput) {
        match key.key {
            Key::Left | Key::Right | Key::Tab | Key::BackTab => {
                self.row_action_confirm_toggle();
            }
            Key::Enter => {
                if self.row_action_confirm_is_yes() {
                    self.row_action_confirm_accept();
                } else {
                    self.row_action_confirm_cancel();
                }
            }
            Key::Esc => self.row_action_confirm_cancel(),
            // The worktree choice is a checkbox beside the two options, not a
            // third one, so it keeps a key of its own and Left/Right still only
            // move between Yes and No.
            Key::Char('w') | Key::Char('W') => self.row_action_confirm_toggle_worktree(),
            _ => {}
        }
    }

    /// Apply one input-editor action produced by [`input::handle_key`].
    ///
    /// # Arguments
    /// * `action` - the action the input editor mapped the key to.
    ///
    /// # Returns
    /// [`KeyRoute::Handled`] when the action ended the dispatch early (the
    /// trailing invariant check and transition log are skipped), otherwise
    /// [`KeyRoute::NotHandled`].
    async fn apply_input_action(&mut self, action: InputAction) -> KeyRoute {
        let action = match self.ask_for_panel(action) {
            Ok(()) => return KeyRoute::NotHandled,
            Err(action) => action,
        };
        match action {
            InputAction::BangCommand(text) => return self.submit_bang_command(text),
            InputAction::SendMessage(text) => return self.submit_message(text),
            InputAction::Quit => {
                self.quit_armed = true;
                self.status = crate::status_text::QUIT_ARMED.to_string();
            }
            InputAction::ConfirmQuit => {
                if self.quit_armed {
                    // Ctrl+C then Ctrl+D is a request to quit like any other:
                    // it asks before it stops the app.
                    self.request_quit();
                } else {
                    self.status = crate::status_text::QUIT_NEEDS_CTRL_C.to_string();
                }
            }
            InputAction::ScrollUp => {
                self.session.scroll_offset =
                    self.session.scroll_offset.saturating_add(SCROLL_STEP_LINES);
            }
            InputAction::ScrollDown => {
                self.session.scroll_offset =
                    self.session.scroll_offset.saturating_sub(SCROLL_STEP_LINES);
            }
            InputAction::LogScrollUp => self.scroll_side_panel_up(),
            InputAction::LogScrollDown => self.scroll_side_panel_down(),
            InputAction::ToggleLog => self.toggle_log_panel_from_key(),
            InputAction::ToggleYolo => {
                // The same path the status bar's YOLO toggle and `/yolo` use.
                self.toggle_yolo();
            }
            InputAction::ToggleTasksPanel => self.toggle_tasks_panel_from_key(),
            // Alt+M toggles the Memory side panel (FR-003). Implements
            // mutual exclusion with the log / profile / TODO panels
            // (FR-004): when the Memory panel becomes visible the other
            // side panels are dismissed so only one occupies the side
            // column. On hide, any active Memory-pane text selection or
            // context menu is cleared (FR-005). A status-bar message is
            // set describing the new state (FR-014).
            InputAction::ToggleMemory => self.toggle_memory_panel_from_key(),
            InputAction::MemoryCursorUp => self.move_memory_cursor(-1),
            InputAction::MemoryCursorDown => self.move_memory_cursor(1),
            InputAction::OpenMemoryView => self.open_memory_view_from_cursor(),
            InputAction::PromptMemoryDelete => self.prompt_memory_delete_from_cursor(),
            InputAction::ConfirmMemoryDelete => self.confirm_memory_delete(),
            InputAction::CancelMemoryDelete => {
                self.pending_memory_delete = None;
                self.status = crate::status_text::MEMORY_DELETE_CANCELLED.to_string();
            }
            InputAction::MemoryViewPageUp => self.scroll_memory_view_by(5),
            InputAction::MemoryViewPageDown => self.scroll_memory_view_by(-5),
            InputAction::MemoryViewToStart => self.jump_memory_view_start(),
            InputAction::MemoryViewToEnd => self.jump_memory_view_end(),
            InputAction::MemoryViewLineUp => self.scroll_memory_view_by(1),
            InputAction::MemoryViewLineDown => self.scroll_memory_view_by(-1),
            InputAction::ToggleAutopilot => self.toggle_autopilot_from_key(),
            InputAction::ToggleContextPanel => {
                // Toggle the Context panel (Alt+C). The Context pane is a
                // pinned tab beside the sessions sidebar, so it leaves the
                // side panels alone (it turns the Auto-fix tab off).
                let shown = self.toggle_shows(self.show_context_panel);
                self.set_context_panel_shown(shown);
            }
            InputAction::ToggleAutofixPanel => {
                // Toggle the Auto-fix panel (Alt+X). Like the Context pane it
                // is a pinned tab beside the sessions sidebar, so it leaves
                // the side panels alone (it turns the Context tab off).
                let shown = self.toggle_shows(self.show_autofix_panel);
                self.set_autofix_panel_shown(shown);
            }
            InputAction::ToggleEditLog => self.toggle_edit_log_from_key(),
            InputAction::ToggleGcf => self.toggle_gcf_from_key(),
            // Alt+Q opens the queue-control menu overlay (spec `inputqueue`
            // FR-021). Opening it only flips the menu flag and resets the
            // selection; the input buffer, staged attachments, and running
            // turn are left untouched (FR-022) and the change is painted on
            // the next frame (NFR-008/NFR-009).
            InputAction::OpenQueueMenu => {
                self.queue_menu_open = true;
                self.queue_menu_selected = 0;
            }
            InputAction::OutputViewPageUp => self.scroll_output_view_by(5),
            InputAction::OutputViewPageDown => self.scroll_output_view_by(-5),
            InputAction::OutputViewToStart => self.jump_output_view_start(),
            InputAction::OutputViewToEnd => self.jump_output_view_end(),
            InputAction::ResearchViewPageUp => self.scroll_research_view_by(5),
            InputAction::ResearchViewPageDown => self.scroll_research_view_by(-5),
            InputAction::ResearchViewToStart => self.jump_research_view_start(),
            InputAction::ResearchViewToEnd => self.jump_research_view_end(),
            InputAction::ResearchViewLineUp => self.scroll_research_view_by(1),
            InputAction::ResearchViewLineDown => self.scroll_research_view_by(-1),
            InputAction::HistoryUp => return self.history_up_from_key(),
            InputAction::HistoryDown => return self.history_down_from_key(),
            InputAction::MoveCursorLeft => {
                // Standard: if selection active, jump to left boundary and clear.
                if let Some((start, _)) = self.kb_selection_char_range() {
                    self.session.kb_select_anchor = None;
                    self.set_cursor_char_index_clamped(start);
                } else {
                    self.cursor_move_left();
                }
            }
            InputAction::MoveCursorRight => {
                // Standard: if selection active, jump to right boundary and clear.
                if let Some((_, end)) = self.kb_selection_char_range() {
                    self.session.kb_select_anchor = None;
                    self.set_cursor_char_index_clamped(end);
                } else {
                    self.cursor_move_right();
                }
            }
            InputAction::MoveCursorWordLeft => {
                self.clear_kb_selection();
                self.cursor_move_word_left();
            }
            InputAction::MoveCursorWordRight => {
                self.clear_kb_selection();
                self.cursor_move_word_right();
            }
            InputAction::MoveCursorHome => {
                self.clear_kb_selection();
                self.cursor_move_home();
            }
            InputAction::MoveCursorEnd => {
                self.clear_kb_selection();
                self.cursor_move_end();
            }
            InputAction::Delete => {
                if let Some((start, end)) = self.kb_selection_char_range() {
                    self.remove_input_char_range(start, end);
                    self.session.kb_select_anchor = None;
                } else {
                    self.delete_next_char();
                }
            }
            InputAction::DeletePrevWord => {
                self.clear_kb_selection();
                self.delete_prev_word();
            }
            InputAction::DeleteToLineEnd => {
                self.clear_kb_selection();
                self.delete_to_end_of_line();
            }
            InputAction::SelectAll => {
                self.session.kb_select_anchor = Some(0);
                self.cursor_move_end();
            }
            InputAction::SelectCharLeft => {
                if self.session.kb_select_anchor.is_none() {
                    self.session.kb_select_anchor = Some(self.session.input_cursor);
                }
                self.cursor_move_left();
            }
            InputAction::SelectCharRight => {
                if self.session.kb_select_anchor.is_none() {
                    self.session.kb_select_anchor = Some(self.session.input_cursor);
                }
                self.cursor_move_right();
            }
            InputAction::SelectWordLeft => {
                if self.session.kb_select_anchor.is_none() {
                    self.session.kb_select_anchor = Some(self.session.input_cursor);
                }
                self.cursor_move_word_left();
            }
            InputAction::SelectWordRight => {
                if self.session.kb_select_anchor.is_none() {
                    self.session.kb_select_anchor = Some(self.session.input_cursor);
                }
                self.cursor_move_word_right();
            }
            InputAction::InsertNewline => {
                self.insert_char_at_cursor('\n');
            }
            InputAction::ClearLine => {
                self.session.input.clear();
                self.session.input_cursor = 0;
                self.session.kb_select_anchor = None;
            }
            InputAction::CopyToClipboard => self.copy_kb_selection(),
            InputAction::CutToClipboard => self.cut_kb_selection(),
            InputAction::PasteFromClipboard => self.paste_text_from_clipboard(),
            InputAction::SwitchAgent => self.switch_agent_from_key(),
            InputAction::SlashCommand(cmd) => self.submit_slash_command(cmd).await,
            InputAction::CancelAgent => {
                // govdoc T-014/FR-019: when a govcreate run is live,
                // Esc cancels it at the next stage boundary instead of
                // hitting the (absent) agent turn.
                if self.govcreate_run_active() {
                    self.poll_govcreate_cancel();
                }
                self.halt_running_agent();
            }
            InputAction::ConfirmForceCleanup => {
                if self.session.pending_forcecleanup.is_some() {
                    // Clear pending modal state and invoke forcecleanup with confirm arg.
                    self.session.pending_forcecleanup = None;
                    self.execute_slash_command("/team forcecleanup confirm")
                        .await;
                }
            }
            InputAction::CancelForceCleanup => {
                if self.session.pending_forcecleanup.is_some() {
                    self.session.pending_forcecleanup = None;
                    self.append_assistant_text(
                        "From: /team forcecleanup\nForce-cleanup cancelled.",
                    );
                    self.push_log_no_agent(
                        LogLevel::Info,
                        crate::status_text::FORCECLEANUP_CANCELLED.to_string(),
                    );
                    self.status = crate::status_text::FORCECLEANUP_CANCELLED.to_string();
                }
            }
            InputAction::ConfirmRollback => self.confirm_pending_rollback(),
            InputAction::CancelRollback => self.cancel_pending_rollback(),
            // `Clear the input queue?` confirmation dialog (spec `inputqueue`
            // T-021/T-022, FR-033/FR-034/FR-036). Opened by
            // `queue_menu_select_clear`; the entries are removed only here,
            // on an explicit `Yes` (FR-036/FR-037).
            InputAction::ConfirmQueueClear => {
                if self.queue_clear_confirm_open {
                    self.queue_clear_confirm_open = false;
                    self.queue_clear_confirm_selected = crate::app::QUEUE_CLEAR_CONFIRM_NO;
                    // FR-036: `Yes` drains every entry and refreshes the
                    // counter.
                    self.clear_input_queue();
                }
            }
            InputAction::CancelQueueClear => {
                if self.queue_clear_confirm_open {
                    self.queue_clear_confirm_open = false;
                    self.queue_clear_confirm_selected = crate::app::QUEUE_CLEAR_CONFIRM_NO;
                    // FR-035: dismissing with `No`/`Esc` leaves the queue
                    // unchanged; only the dialog state is reset.
                }
            }
            // The single-button notice dialog only reports a message; both
            // `Enter` and `Esc` close it and nothing else changes.
            InputAction::DismissNotice => {
                if self.notice_open {
                    self.dismiss_notice();
                }
            }
            // `Merge the request?` confirmation (opened by the Agent ribbon's
            // **Merge it** entry). Nothing is sent to the forge until this arm
            // runs, and it merges the request the dialog named.
            InputAction::ConfirmMergeIt => {
                if self.merge_it_confirm_open() {
                    self.merge_it_confirm_accept();
                }
            }
            InputAction::CancelMergeIt => {
                // Dismissing with `Cancel`/`Esc` merges nothing; only the dialog
                // state is reset.
                self.merge_it_confirm_cancel();
            }
            // `Clear this project's memory?` confirmation dialog (opened by
            // `/memory clear`). Memory is removed only here, on an explicit
            // `Yes`.
            InputAction::ConfirmMemoryClear => {
                if self.memory_clear_confirm_open {
                    self.close_memory_clear_confirm();
                    self.clear_project_memory();
                }
            }
            InputAction::CancelMemoryClear => {
                if self.memory_clear_confirm_open {
                    // Dismissing with `No`/`Esc` leaves memory unchanged.
                    self.close_memory_clear_confirm();
                }
            }
            // `Prune messages older than N days?` confirmation dialog
            // (opened by `/db prune`). Messages are deleted only here, on
            // an explicit `Yes`. The armed window must be captured BEFORE
            // `close_db_prune_confirm()` clears it, otherwise
            // `run_confirmed_db_prune()` has nothing to apply and
            // silently does nothing.
            InputAction::ConfirmDbPrune => {
                if self.db_prune_confirm_open && self.db_prune_confirm_is_yes() {
                    self.run_confirmed_db_prune();
                    self.close_db_prune_confirm();
                } else if self.db_prune_confirm_open {
                    // `No` is the default selection: treat it as a cancel
                    // rather than deleting on a dialog the user did not
                    // explicitly accept.
                    self.close_db_prune_confirm();
                }
            }
            InputAction::CancelDbPrune => {
                if self.db_prune_confirm_open {
                    // Dismissing with `No`/`Esc` leaves the database
                    // unchanged; only the dialog state is reset.
                    self.close_db_prune_confirm();
                }
            }
            // `Delete every compaction summary?` confirmation dialog
            // (opened by `/compact prune --all`). Summaries are deleted
            // only here, on an explicit `Yes`.
            InputAction::ConfirmCompactPrune => {
                if self.compact_prune_confirm_open && self.compact_prune_confirm_is_yes() {
                    self.close_compact_prune_confirm();
                    self.run_compaction_prune(0, true);
                } else if self.compact_prune_confirm_open {
                    // `No` is the default selection: treat it as a cancel
                    // rather than deleting on a dialog the user did not
                    // explicitly accept.
                    self.close_compact_prune_confirm();
                }
            }
            InputAction::CancelCompactPrune => {
                if self.compact_prune_confirm_open {
                    // Dismissing with `No`/`Esc` leaves the stored
                    // summaries unchanged; only the dialog state is reset.
                    self.close_compact_prune_confirm();
                }
            }
            InputAction::ConfirmRouterSave => self.confirm_pending_router_save(),
            InputAction::CancelRouterSave => self.cancel_pending_router_save(),
            // The quit confirmation: only an explicit `Quit` stops the app.
            InputAction::ConfirmQuitApp => {
                if self.quit_confirm_open {
                    self.quit_confirm_accept();
                }
            }
            InputAction::CancelQuitApp => {
                if self.quit_confirm_open {
                    // `Cancel` or `Esc` keeps the window, the sessions and
                    // every running turn exactly as they were.
                    self.quit_confirm_cancel();
                }
            }
            InputAction::FocusNextTeammate => self.cycle_focused_teammate(true),
            InputAction::FocusPrevTeammate => self.cycle_focused_teammate(false),
        }
        KeyRoute::NotHandled
    }

    /// Toggle a panel for the window of a session that asked for it, as its key
    /// does in the main window.
    pub(super) async fn run_panel_toggle(&mut self, toggle: InputAction) {
        let _route = self.apply_input_action(toggle).await;
    }

    /// Run a submitted `!` bang command, creating the session first when
    /// none exists yet.
    ///
    /// # Arguments
    /// * `text` - the submitted command text.
    ///
    /// # Returns
    /// [`KeyRoute::Handled`] when session creation failed (the error is in
    /// the status line), otherwise [`KeyRoute::NotHandled`].
    fn submit_bang_command(&mut self, text: String) -> KeyRoute {
        // Create session if needed, then run the command.
        if self.session.session_id.is_none() {
            let dir = self.cwd_path.clone();
            match self.session_processor.session_manager.create_session(dir) {
                Ok(session) => {
                    self.session.session_id = Some(session.id.clone());
                    // A fresh session starts with an empty queue (NFR-005).
                    self.clear_input_queue();
                    let short_sid = short_session_id(&session.id);
                    self.sid_to_display_name
                        .insert(short_sid, self.session.agent_name.clone());
                }
                Err(e) => {
                    self.status = crate::status_text::agent_error(&e);
                    return KeyRoute::Handled;
                }
            }
        }
        self.dispatch_bang_command(text);
        KeyRoute::NotHandled
    }

    /// Send a submitted message: to a running sub-agent, onto the input
    /// queue while a turn is running, behind an auto-compaction, or
    /// straight to the primary agent.
    ///
    /// # Arguments
    /// * `text` - the submitted message text.
    ///
    /// # Returns
    /// [`KeyRoute::Handled`] for every path that originally returned early
    /// (sub-agent delivery, missing provider/model, queued, session-create
    /// failure, compaction), otherwise [`KeyRoute::NotHandled`] after a
    /// direct send.
    fn submit_message(&mut self, text: String) -> KeyRoute {
        // FR-058 (amended): teammate focus in the Teams pane does
        // not redirect the input box. Enter addresses the focused
        // session: opening a leader or teammate row in the Sessions
        // pane makes that agent the target (below), and
        // `/team message <name> <text>` reaches a teammate from
        // anywhere.
        // A running sub-agent takes the message into its current
        // run, so it is neither queued nor held for compaction; a
        // team leader or teammate gets it as a direct user turn.
        if self.session.session_id.as_deref().is_some_and(|id| {
            self.active_subagent_task(id).is_some() || self.is_team_agent_session(id)
        }) {
            let image_paths = std::mem::take(&mut self.session.pending_attachments);
            self.dispatch_user_message(text, image_paths);
            return KeyRoute::Handled;
        }
        // Block sending if no provider/model is configured
        if self.configured_provider.is_none() {
            self.status = crate::status_text::NO_PROVIDER.to_string();
            return KeyRoute::Handled;
        }
        if self.session.selected_model.is_none() {
            self.status = crate::status_text::NO_MODEL_FOR_PROMPT.to_string();
            return KeyRoute::Handled;
        }
        // FR-002/FR-005/FR-012: while the primary agent is
        // executing the input field stays live; a plain message is
        // accepted and queued instead of being rejected.
        // FR-016: never queue a compaction-pending send or overlap
        // a running turn.
        if self.is_input_blocked() {
            let image_paths: Vec<std::path::PathBuf> =
                std::mem::take(&mut self.session.pending_attachments);
            if let Err(rejected) = self.enqueue_input(text, image_paths) {
                // FR-004: the queue is at capacity. The submission
                // is rejected, but the typed text and staged
                // attachments must not be lost.
                self.session.input = rejected.text;
                self.session.input_cursor = self.input_len_chars();
                self.session.pending_attachments = rejected.image_paths;
            }
            return KeyRoute::Handled;
        }
        // Create session if needed
        if self.session.session_id.is_none() {
            let dir = self.cwd_path.clone();
            match self.session_processor.session_manager.create_session(dir) {
                Ok(session) => {
                    self.session.session_id = Some(session.id.clone());
                    // A fresh session starts with an empty queue (NFR-005).
                    self.clear_input_queue();
                    // Map the primary session's short_sid to the current agent name
                    let short_sid = short_session_id(&session.id);
                    self.sid_to_display_name
                        .insert(short_sid, self.session.agent_name.clone());
                }
                Err(e) => {
                    self.status = crate::status_text::agent_error(&e);
                    return KeyRoute::Handled;
                }
            }
        }

        // What waits for the prompt of a failed compaction goes on after this.
        self.session.queue_awaits_prompt = false;

        // Take image attachments once; either queue for auto-compaction
        // or send immediately.
        let image_paths: Vec<std::path::PathBuf> =
            std::mem::take(&mut self.session.pending_attachments);
        if self.should_auto_compact_before_send() {
            self.session.pending_send_after_compact = Some((text, image_paths));
            // The message has left the input, as for a direct send; a failure
            // puts it back there.
            self.session.input.clear();
            self.session.input_cursor = 0;
            self.session.history_index = None;
            self.file_menu = None;
            if !self.start_compaction(true) {
                // If compaction could not start, fall back to direct send.
                if let Some((queued_text, queued_images)) =
                    self.session.pending_send_after_compact.take()
                {
                    self.dispatch_user_message(queued_text, queued_images);
                }
            }
            return KeyRoute::Handled;
        }
        self.dispatch_user_message(text, image_paths);
        KeyRoute::NotHandled
    }

    /// Scroll the visible side panel up by one step (`LogScrollUp`).
    ///
    /// A flagged Context or Auto-fix tab is in front of the side panels, so it
    /// is the one scrolled. Their offsets, and the Tasks panel's, count rows
    /// from the top, so "up" lowers them (the Log's counts lines from the bottom).
    fn scroll_side_panel_up(&mut self) {
        if self.show_context_panel {
            self.context_scroll_offset =
                self.context_scroll_offset.saturating_sub(SCROLL_STEP_LINES);
        } else if self.show_autofix_panel {
            self.autofix_scroll_offset =
                self.autofix_scroll_offset.saturating_sub(SCROLL_STEP_LINES);
        } else if self.show_log {
            self.log_scroll_offset = self.log_scroll_offset.saturating_add(SCROLL_STEP_LINES);
        } else if self.show_tasks_panel {
            self.tasks_scroll_offset = self.tasks_scroll_offset.saturating_sub(SCROLL_STEP_LINES);
        } else if self.show_memory {
            // Memory panel shares the LogScrollUp / LogScrollDown
            // key bindings with the other side panels (FR-009).
            self.memory_scroll_offset = self.memory_scroll_offset.saturating_add(SCROLL_STEP_LINES);
        }
    }

    /// Scroll the visible side panel down by one step (`LogScrollDown`); see
    /// [`App::scroll_side_panel_up`] for the order and the direction.
    fn scroll_side_panel_down(&mut self) {
        if self.show_context_panel {
            self.context_scroll_offset =
                self.context_scroll_offset.saturating_add(SCROLL_STEP_LINES);
        } else if self.show_autofix_panel {
            // Bounded by how far the pane can really scroll, which is the GUI's
            // measurement of its own content and scroll area
            // (`App::autofix_scroll_max`), so a press that reaches the bottom
            // stops there rather than walking an estimate for several presses
            // while the view does not move (E-10).
            //
            // Before any frame has drawn the pane there is no such measurement,
            // and an estimate is all there is: `text_lines` gives each request
            // two rows (its link and its supporting line) plus its wake-up lines
            // under its section heading, below the header strips, and has one
            // line for each of those plus the attempt counts, so it is never
            // shorter than the drawn content.
            let last = self.autofix_scroll_max.unwrap_or_else(|| {
                u16::try_from(
                    self.autofix_panel.text_lines(chrono::Utc::now()).len() + AUTOFIX_CHROME_ROWS,
                )
                .unwrap_or(u16::MAX)
            });
            self.autofix_scroll_offset = self
                .autofix_scroll_offset
                .saturating_add(SCROLL_STEP_LINES)
                .min(last);
        } else if self.show_log {
            self.log_scroll_offset = self.log_scroll_offset.saturating_sub(SCROLL_STEP_LINES);
        } else if self.show_tasks_panel {
            self.tasks_scroll_offset = self.tasks_scroll_offset.saturating_add(SCROLL_STEP_LINES);
        } else if self.show_memory {
            self.memory_scroll_offset = self.memory_scroll_offset.saturating_sub(SCROLL_STEP_LINES);
        }
    }

    /// Toggle the log side panel (`ToggleLog`), dismissing the other side
    /// panels on show and clearing Log-pane selection state on hide.
    fn toggle_log_panel_from_key(&mut self) {
        self.show_log = self.toggle_shows(self.show_log);
        if self.show_log {
            // Entering log mode: dismiss the other side panels so
            // only one occupies the side column (FR-012).
            self.show_tasks_panel = false;
            self.show_memory = false;
            self.dismiss_pinned_panels();
            self.spool_log_window_history();
        } else {
            if self
                .text_selection
                .as_ref()
                .is_some_and(|s| s.pane == SelectionPane::Log)
            {
                self.text_selection = None;
            }
            if self
                .context_menu
                .as_ref()
                .is_some_and(|m| m.pane == SelectionPane::Log)
            {
                self.context_menu = None;
            }
        }
    }

    /// Toggle the TASKS side panel (`ToggleTasksPanel`, Alt+I).
    fn toggle_tasks_panel_from_key(&mut self) {
        // Toggle the TASKS side panel visibility (Alt+I). Implements
        // FR-002 (toggle) and FR-003 (mutual exclusion of side
        // panels - only one of log/tasks is visible at a time,
        // matching the `/log` slash command in app/slash.rs). On hide, any active Tasks-pane text
        // selection or context menu is cleared.
        self.show_tasks_panel = self.toggle_shows(self.show_tasks_panel);
        if self.show_tasks_panel {
            // Entering TASKS mode: dismiss the other side panels so
            // only one occupies the side column (FR-012/SPEC
            // mutual-exclusion policy). Force a cache refresh on the
            // next render so the panel is always up-to-date when
            // first shown.
            self.session.tasks_cache_dirty = true;
            self.show_log = false;
            self.show_memory = false;
            self.dismiss_pinned_panels();
        } else {
            // Leaving TODO mode: clear Todo-pane selection state.
            if self
                .text_selection
                .as_ref()
                .is_some_and(|s| s.pane == SelectionPane::Tasks)
            {
                self.text_selection = None;
            }
            if self
                .context_menu
                .as_ref()
                .is_some_and(|m| m.pane == SelectionPane::Tasks)
            {
                self.context_menu = None;
            }
        }
    }

    /// Toggle the Memory side panel (`ToggleMemory`, Alt+M).
    fn toggle_memory_panel_from_key(&mut self) {
        self.show_memory = self.toggle_shows(self.show_memory);
        if self.show_memory {
            // Entering Memory mode: dismiss the other side panels
            // so only one occupies the side column (FR-004).
            self.show_log = false;
            self.show_tasks_panel = false;
            self.dismiss_pinned_panels();
            // Reset cursor to the first memory whenever the panel is opened.
            self.memory_cursor = 0;
            self.memory_scroll_offset = 0;
        } else {
            if self
                .text_selection
                .as_ref()
                .is_some_and(|s| s.pane == SelectionPane::Memory)
            {
                self.text_selection = None;
            }
            if self
                .context_menu
                .as_ref()
                .is_some_and(|m| m.pane == SelectionPane::Memory)
            {
                self.context_menu = None;
            }
        }
    }

    /// Toggle autopilot mode from the `Alt+O` key (`ToggleAutopilot`).
    fn toggle_autopilot_from_key(&mut self) {
        // Toggle autopilot mode (Alt+O) - the same state machine as
        // `/autopilot on|off`. Enabling applies a default time limit so
        // the run cannot spin forever; `/autopilot on` (no flags) leaves
        // the limit disabled for a fully unbounded run.
        if self.session.autopilot_enabled {
            self.stop_autopilot();
            self.append_assistant_text(
                "From: Alt+O\n **Autopilot OFF** - returning to interactive mode.",
            );
            self.push_log_no_agent(LogLevel::Info, "autopilot disabled".to_string());
        } else {
            self.start_autopilot(None, Some(alt_o_default_autopilot_time_limit()));
            self.append_assistant_text(&format!(
                "From: Alt+O\n **Autopilot ON** - agent will run autonomously. \
                 Time limit: {}s.\nCall `task_complete` to signal completion, or \
                 press Alt+O again to stop.",
                alt_o_default_autopilot_time_limit()
            ));
            self.push_log_no_agent(LogLevel::Info, "autopilot enabled".to_string());
        }
    }

    /// Toggle and persist the edit log (`ToggleEditLog`), reporting the new
    /// state or the persist failure.
    fn toggle_edit_log_from_key(&mut self) {
        match codemason_config::edit_log::toggle_persist() {
            Ok(enabled) => {
                self.status = crate::status_text::edit_log(enabled);
                self.push_log_no_agent(LogLevel::Info, crate::status_text::edit_log(enabled));
            }
            Err(e) => {
                self.status = format!("[!] failed to persist edit log state: {e}");
                self.push_log_no_agent(LogLevel::Error, format!("Edit log persist failed: {e}"));
            }
        }
    }

    /// Toggle and persist GCF tool-result encoding (`ToggleGcf`, Alt+G).
    fn toggle_gcf_from_key(&mut self) {
        // Alt+G: toggle GCF tool-result encoding and persist the
        // new state (same semantics as Alt+Y / Alt+E and `/gcf
        // on|off`). The status-bar indicator reads the runtime
        // flag directly, so it reflects the toggle immediately.
        match codemason_config::gcf::toggle_persist() {
            Ok(enabled) => {
                self.status = crate::status_text::gcf_encoding(enabled);
                self.push_log_no_agent(LogLevel::Info, crate::status_text::gcf_encoding(enabled));
            }
            Err(e) => {
                self.status = format!("[!] failed to persist GCF state: {e}");
                self.push_log_no_agent(LogLevel::Error, format!("GCF persist failed: {e}"));
            }
        }
    }

    /// Recall the previous input-history entry (`HistoryUp`), or move up one
    /// logical line inside a multiline input.
    ///
    /// # Returns
    /// [`KeyRoute::Handled`] when the key moved the cursor within the input
    /// or the history is empty (the original early returns), otherwise
    /// [`KeyRoute::NotHandled`].
    fn history_up_from_key(&mut self) -> KeyRoute {
        // Within a multiline input, Up moves to the previous logical line.
        // Only navigate history when already on the first logical line.
        if self.session.history_index.is_none() && !self.cursor_on_first_logical_line() {
            self.cursor_move_up_logical_line();
            return KeyRoute::Handled;
        }
        if self.input_history.is_empty() {
            return KeyRoute::Handled;
        }
        match self.session.history_index {
            None => {
                self.session.history_draft = self.session.input.clone();
                let idx = self.input_history.len() - 1;
                self.session.history_index = Some(idx);
                self.session.input = self.input_history[idx].clone();
            }
            Some(idx) if idx > 0 => {
                let idx = idx - 1;
                self.session.history_index = Some(idx);
                self.session.input = self.input_history[idx].clone();
            }
            _ => {}
        }
        self.session.input_cursor = self.input_len_chars();
        KeyRoute::NotHandled
    }

    /// Recall the next input-history entry or the saved draft
    /// (`HistoryDown`), or move down one logical line inside a multiline
    /// input.
    ///
    /// # Returns
    /// [`KeyRoute::Handled`] when the key moved the cursor within the input
    /// (the original early return), otherwise [`KeyRoute::NotHandled`].
    fn history_down_from_key(&mut self) -> KeyRoute {
        // Within a multiline input (while not browsing history), Down moves
        // to the next logical line before navigating history.
        if self.session.history_index.is_none() && !self.cursor_on_last_logical_line() {
            self.cursor_move_down_logical_line();
            return KeyRoute::Handled;
        }
        match self.session.history_index {
            Some(idx) if idx + 1 < self.input_history.len() => {
                let idx = idx + 1;
                self.session.history_index = Some(idx);
                self.session.input = self.input_history[idx].clone();
                self.session.input_cursor = self.input_len_chars();
            }
            Some(_) => {
                self.session.history_index = None;
                self.session.input = self.session.history_draft.clone();
                self.session.history_draft.clear();
                self.session.input_cursor = self.input_len_chars();
            }
            None => {}
        }
        KeyRoute::NotHandled
    }

    /// Cycle to the next cycleable agent (`SwitchAgent`) and publish the
    /// switch on the event bus.
    fn switch_agent_from_key(&mut self) {
        if self.cycleable_agents.len() > 1 {
            let next = (self.session.current_agent_index + 1) % self.cycleable_agents.len();
            self.switch_to_agent_index(next);
        }
    }

    /// Make `cycleable_agents[idx]` the session's agent, log the switch and
    /// publish [`Event::AgentSwitched`]. The one switch path shared by Tab,
    /// `/agent <name>` and the `/agent` picker, so all three update the log
    /// labels and the server's `agent_switched` stream alike.
    pub(crate) fn switch_to_agent_index(&mut self, idx: usize) {
        let Some(agent) = self.cycleable_agents.get(idx).cloned() else {
            return;
        };
        let prev = self.session.agent_name.clone();
        self.session.current_agent_index = idx;
        self.session.agent_info = agent;
        self.session.agent_name = self.session.agent_info.name.clone();
        self.push_log_no_agent(
            LogLevel::Info,
            format!(
                "Switched to: {} ({})",
                self.session.agent_name, self.session.agent_info.description
            ),
        );
        if let Some(ref sid) = self.session.session_id {
            self.event_bus.publish(Event::AgentSwitched {
                session_id: sid.clone(),
                from: prev,
                to: self.session.agent_name.clone(),
            });
        }
    }

    /// Run a submitted slash command now, or queue it while a turn is
    /// running.
    ///
    /// # Arguments
    /// * `cmd` - the submitted slash-command text.
    async fn submit_slash_command(&mut self, cmd: String) {
        if let Some(rejected) = self.run_or_queue_slash_command(cmd).await {
            // FR-004: the queue is at capacity. The submission is
            // rejected, but the typed command must not be lost.
            self.session.input = rejected;
            self.session.input_cursor = self.input_len_chars();
        }
    }

    /// Run a slash command now, or queue it while a turn is running. Every
    /// way of issuing a command (typed, palette, menu, ribbon, status chip)
    /// goes through here, so they all follow one rule (UI-01).
    ///
    /// FR-017 (amended)/FR-005: while the primary agent is executing, a
    /// command is queued like a plain message and runs at the next turn
    /// boundary, except the [`super::slash_runs_mid_turn`] commands, which
    /// end, leave or act on the running turn and so run at once.
    ///
    /// # Arguments
    /// * `cmd` - the slash-command text, leading `/` included.
    ///
    /// # Returns
    /// The command text when the queue was full and it was not queued (the
    /// status line says so); `None` when it ran or was queued.
    pub async fn run_or_queue_slash_command(&mut self, cmd: String) -> Option<String> {
        if self.is_input_blocked() && !super::slash_runs_mid_turn(&cmd) {
            return self.enqueue_input(cmd, Vec::new()).err().map(|r| r.text);
        }
        self.execute_slash_command(&cmd).await;
        None
    }

    /// Accept the pending post-loop rollback offer (`ConfirmRollback`) and
    /// restore the workspace in the background.
    ///
    /// When it would also undo changes from while the loop was paused, the first
    /// `Enter` only asks once more, with `Cancel` selected; that goes back.
    fn confirm_pending_rollback(&mut self) {
        if let Some(offer) = self.session.pending_rollback.as_mut()
            && !offer.changed_while_paused.is_empty()
            && offer.overwrite != Some(true)
        {
            offer.overwrite = match offer.overwrite {
                None => Some(false),
                Some(_) => None,
            };
            return;
        }
        if let Some(mut offer) = self.session.pending_rollback.take() {
            // FR-020 / T-013: restore the workspace from the
            // pre-loop capture. The processor drops the capture
            // on success and keeps it on restore failure so a
            // retry is possible.
            let sid = offer.session_id.clone();
            let processor = self.session_processor.clone();
            let results = self.session.rollback_result.clone();
            let asks = self.session.rollback_asks.clone();
            self.status = "rolling back to pre-loop snapshot...".to_string();
            self.push_log_no_agent(
                LogLevel::Info,
                format!(
                    "rollback accepted * restoring {}",
                    crate::app::helpers::plural(offer.files.len() as u64, "file")
                ),
            );
            tokio::spawn(async move {
                // The offer can have been open for days: ask about what has
                // changed since then, and was not in the question.
                match processor.changed_since_loop_end(&sid).await {
                    Ok(changed) => {
                        let is_new = |path| !offer.changed_while_paused.contains(path);
                        if changed.iter().any(is_new) {
                            offer.changed_while_paused = changed;
                            offer.overwrite = Some(false);
                            if let Ok(mut guard) = asks.lock() {
                                *guard = Some(offer);
                            }
                            return;
                        }
                    }
                    Err(e) => {
                        tracing::error!(session_id = %sid, error = %e, "nothing was rolled back");
                        if let Ok(mut guard) = results.lock() {
                            *guard = Some(Err(e.to_string()));
                        }
                        return;
                    }
                }
                // The task only logs; the outcome is deposited in
                // `rollback_result` for `poll_rollback_result` so
                // the UI status cannot stay stuck at "rolling
                // back..." and a failed restore is visible in the
                // message window.
                match processor.rollback_loop(&sid).await {
                    Ok(outcome) => {
                        tracing::info!(
                            session_id = %sid,
                            "rollback finished (FR-020), restored={}",
                            outcome
                        );
                        if let Ok(mut guard) = results.lock() {
                            *guard = Some(Ok(outcome));
                        }
                    }
                    Err(e) => {
                        tracing::error!(
                            session_id = %sid,
                            error = %e,
                            "rollback failed; the capture is kept for retry"
                        );
                        if let Ok(mut guard) = results.lock() {
                            *guard = Some(Err(e.to_string()));
                        }
                    }
                }
            });
        }
    }

    /// Decline the pending post-loop rollback offer (`CancelRollback`),
    /// keeping every change the loop made.
    ///
    /// In the second question it goes back to the first one.
    fn cancel_pending_rollback(&mut self) {
        if let Some(offer) = self.session.pending_rollback.as_mut()
            && offer.overwrite.take().is_some()
        {
            return;
        }
        if let Some(offer) = self.session.pending_rollback.take() {
            // FR-020 / T-013: declining keeps every change the
            // loop made; the pending capture is dropped so no
            // later rollback can resurrect it.
            let processor = self.session_processor.clone();
            tokio::spawn(async move {
                processor.clear_loop_capture(&offer.session_id).await;
            });
            self.append_assistant_text(
                "Rollback declined - all changes made by the loop are kept.",
            );
            self.push_log_no_agent(
                LogLevel::Info,
                "rollback declined; changes kept".to_string(),
            );
            self.status = crate::status_text::ROLLBACK_DECLINED.to_string();
        }
    }

    /// Save the pending router-cluster draft (`ConfirmRouterSave`) and make
    /// the Model Router active, or report the save error.
    fn confirm_pending_router_save(&mut self) {
        if let Some(draft) = self.pending_router_save.take() {
            match self.save_router_config(&draft) {
                Ok(()) => {
                    self.select_router_as_active();
                    self.router_enabled = true;
                    self.status = "[ok] Router cluster saved - Model Router active".to_string();
                    self.provider_setup = None;
                }
                Err(e) => {
                    self.status = crate::status_text::agent_error(&e);
                    self.push_log_no_agent(LogLevel::Error, e.clone());
                    if let Some(ProviderSetupStep::SetupRouter { error, .. }) =
                        self.provider_setup.as_mut()
                    {
                        *error = Some(e);
                    }
                }
            }
        }
    }

    /// Drop the pending router-cluster draft (`CancelRouterSave`).
    pub(super) fn cancel_pending_router_save(&mut self) {
        if self.pending_router_save.take().is_some() {
            self.status = crate::status_text::ROUTER_SAVE_CANCELLED.to_string();
        }
    }
}

impl App {
    /// Move the Memory panel cursor by `delta` rows, clamped to the list.
    pub(crate) fn move_memory_cursor(&mut self, delta: i16) {
        let count = self.memory_row_count;
        if count == 0 {
            self.memory_cursor = 0;
            return;
        }
        let new_cursor = if delta < 0 {
            self.memory_cursor.saturating_sub((-delta) as usize)
        } else {
            (self.memory_cursor + delta as usize).min(count - 1)
        };
        self.memory_cursor = new_cursor;
    }

    /// Open the memory currently under the Alt+M cursor in the full-memory
    /// overlay view.
    pub(crate) fn open_memory_view_from_cursor(&mut self) {
        let count = self.memory_row_count;
        if count == 0 {
            self.status = "no memory selected".to_string();
            return;
        }
        let idx = self.memory_cursor.min(count - 1);
        let Some(row) = self.memory_cache_entries.get(idx).cloned() else {
            self.status = "memory not found".to_string();
            return;
        };
        self.memory_view = Some(crate::app::MemoryViewState {
            row,
            scroll_offset: 0,
            max_scroll: 0,
            line_cache: crate::app::OutputViewLineCache {
                wrapped_lines: Vec::new(),
                content_lines: Vec::new(),
                wrapped_count: 0,
                cache_width: 0,
                source_generation: 0,
            },
        });
    }

    /// Show the delete-confirmation dialog for the memory under the cursor.
    pub(crate) fn prompt_memory_delete_from_cursor(&mut self) {
        let count = self.memory_row_count;
        if count == 0 {
            self.status = "no memory selected".to_string();
            return;
        }
        let idx = self.memory_cursor.min(count - 1);
        let Some(row) = self.memory_cache_entries.get(idx) else {
            self.status = "memory not found".to_string();
            return;
        };
        let preview = codemason_types::strutil::truncate_bytes(&row.content, 60);
        self.pending_memory_delete = Some(crate::app::PendingMemoryDelete {
            id: row.id,
            preview,
        });
    }

    /// Confirm and execute a pending memory deletion.
    pub(crate) fn confirm_memory_delete(&mut self) {
        let Some(pending) = self.pending_memory_delete.take() else {
            return;
        };
        match self.storage.delete_memory(pending.id) {
            Ok(true) => {
                self.memory_cache_dirty = true;
                // Clamp cursor so it remains valid after refresh.
                if self.memory_row_count > 0 {
                    self.memory_cursor = self.memory_cursor.min(self.memory_row_count - 1);
                } else {
                    self.memory_cursor = 0;
                }
                self.status = crate::status_text::memory_deleted(pending.id);
                self.push_log_no_agent(
                    LogLevel::Info,
                    format!("memory #{} deleted from panel", pending.id),
                );
            }
            Ok(false) => {
                self.status = crate::status_text::memory_not_found(pending.id);
            }
            Err(e) => {
                self.status = format!("failed to delete memory #{}: {e}", pending.id);
                self.push_log_no_agent(LogLevel::Error, format!("memory delete failed: {e}"));
            }
        }
    }
}
