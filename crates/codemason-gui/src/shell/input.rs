//! The keys of a frame: which of them go to the App and when, and what the
//! dialogs' buttons send.
//!
//! Dependencies: `egui`, `codemason-app-core` for the App's key handling,
//! [`crate::keys`] for the router and [`crate::dialogs`].

use codemason_app_core::input_event::Key;
use codemason_app_core::sessions_sidebar_state;

use super::Shell;
use crate::dialogs::which_key::WHICH_KEY_DELAY;
use crate::dialogs::{self, Front};
use crate::dock::PaneId;
use crate::keys::Focus;
use crate::palette::Palette;
use crate::platform::clipboard;

/// The window whose keys are sent to the App.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KeysFrom {
    /// The main one, with the prompt of the selected session.
    Main,
    /// The main one, while a pane has the keyboard to itself or the prompt is in
    /// another window: no key may change the prompt.
    MainWithoutPrompt,
    /// The window of a panel, which has no prompt.
    PanelWindow,
    /// The window of the session list, which gets the keys as in the main window.
    SessionList,
    /// The window of a session, which is entered.
    SessionWindow,
}

impl Shell {
    /// Forget the input that earlier frames held back, for a dialog that it was
    /// not meant for. Nothing is held back under a dialog, so all of it was sent
    /// before the dialog was on the screen: it must not answer it, nor go
    /// anywhere else later.
    pub(super) fn drop_waiting_input(&mut self, ctx: &egui::Context) {
        self.waiting_for_tab.clear();
        self.prompt.drop_deferred();
        crate::panels::workflow_editor::drop_waiting_input(ctx);
    }

    /// Forget all input of this frame of the main window, and what earlier ones held
    /// back, as it was meant for the session that was shown before. Call it before
    /// anything reads the input.
    pub(super) fn drop_frame_input(&mut self, ctx: &egui::Context) {
        self.waiting_for_tab.clear();
        self.prompt.drop_deferred();
        crate::panels::workflow_editor::drop_waiting_input(ctx);
        // The menu of the transcript is about that session too.
        if matches!(
            crate::dock_tabs::open_menu(ctx),
            Some((PaneId::Messages, _))
        ) {
            crate::dock_tabs::set_menu(ctx, None);
        }
        drop_typed_and_clicked(ctx);
    }

    /// Give each frame only what was typed up to a key of the tabs (`Alt+1`,
    /// `Alt+2`), that key alone, or what follows it, when the tab that the person
    /// went to has the keyboard. What is left waits for the next frame.
    pub(super) fn split_at_tab_key(&mut self, ctx: &egui::Context) {
        let mut kept = std::mem::take(&mut self.waiting_for_tab);
        if !kept.is_empty()
            && (self.prompt.has_deferred()
                || crate::panels::workflow_editor::has_waiting_input(ctx))
        {
            // What came before the key is not done yet, nor is perhaps the key.
            kept.extend(ctx.input_mut(crate::keys::take_keyboard_input));
            self.waiting_for_tab = kept;
            ctx.request_repaint();
            return;
        }
        // egui moves the focus for a Tab when a frame begins.
        let moves = kept.iter().rev().find_map(|event| match event {
            egui::Event::Key {
                key: egui::Key::Tab,
                pressed: true,
                modifiers,
                ..
            } if modifiers.shift_only() => Some(egui::FocusDirection::Previous),
            egui::Event::Key {
                key: egui::Key::Tab,
                pressed: true,
                modifiers,
                ..
            } if modifiers.is_none() => Some(egui::FocusDirection::Next),
            _ => None,
        });
        if let Some(direction) = moves {
            ctx.memory_mut(|m| m.move_focus(direction));
        }
        ctx.input_mut(|input| drop(input.events.splice(0..0, kept)));
        // The keys go nowhere under a dialog.
        if dialogs::is_in_front(ctx, &self.app) {
            return;
        }
        let focus = if ctx.text_edit_focused() {
            Focus::Widget {
                has_selection: false,
            }
        } else {
            Focus::Elsewhere
        };
        self.waiting_for_tab = ctx.input_mut(|input| {
            self.keys.split_after(
                input,
                focus,
                &["view.transcript", "view.workflow", "view.session_map"],
            )
        });
        if !self.waiting_for_tab.is_empty() {
            ctx.request_repaint();
        }
    }

    /// Route this frame's key presses to `App::handle_key`.
    ///
    /// Runs before any widget reads input, so a press that runs a keymap
    /// command is gone before the prompt sees it. While the prompt has the
    /// keyboard (`focus`), text it types stays with it (see
    /// [`KeyRouter::route`]). Without attached sources there is no runtime
    /// to drive the async handler, so the presses are left to the widgets.
    pub(super) fn route_keys(&mut self, ctx: &egui::Context, focus: Focus) {
        if self.sources.is_none() {
            return;
        }
        // No key may change a draft that the person does not look at: when a pane
        // has the keyboard to itself, and when the prompt is in another window. A
        // dialog and the session list still get all keys. The focus does not tell
        // who does: it is `Modal` during a compaction too, which has no dialog, so
        // that the keys would go on to the prompt. The menu and the list of the
        // queue take the keys, but `active` does not name them.
        let has_prompt = !crate::panels::prompt::is_in_own_window(ctx, &self.app);
        // A permission request awaiting an answer takes the keys as its dialog did:
        // its card answers y, a and n, and no key types into the draft meanwhile.
        let is_taken = dialogs::active(&self.app).is_some()
            || dialogs::asks_permission(&self.app)
            || self.app.queue_menu_open
            || self.app.queue_show_open
            || (self.app.sidebar.focused && self.app.sidebar.visible);
        let keeps_draft =
            !is_taken && (!has_prompt || crate::panels::keyboard_owner::holds_all_keys(ctx));
        let from = if keeps_draft {
            KeysFrom::MainWithoutPrompt
        } else {
            KeysFrom::Main
        };
        let esc_stops_turn = has_prompt && self.esc_stops_turn(ctx, focus);
        for action in self.send_keys(ctx, focus, from, esc_stops_turn) {
            self.run_action(ctx, &action);
        }
        // An action a palette row handed to the frontend.
        while let Some(action) = self.app.take_frontend_action() {
            self.run_action(ctx, &action);
        }
    }

    /// Prepare the prompt of the window being drawn for this frame's input, before
    /// its keys are routed. The shell has the prompt and the keys of that window,
    /// and the App has its session.
    ///
    /// # Returns
    ///
    /// Where the keyboard of the window is.
    pub(super) fn prepare_prompt(&mut self, ctx: &egui::Context) -> Focus {
        // Any key closes this dialog, and text is meant for the prompt behind it. The
        // text waits for a frame, so that a question which comes up now is seen first:
        // what waits is dropped for a dialog. Without attached sources no key acts.
        if self.sources.is_some()
            && dialogs::provider::closes_on_any_key(&self.app)
            && ctx.input(|i| crate::keys::starts_with_text(&i.events))
        {
            self.app.close_provider_done();
            // The session list would take the text for its own keys.
            sessions_sidebar_state::unfocus(&mut self.app);
            return self.prompt.defer_typed(ctx);
        }
        // An image pasted with Ctrl+V/Cmd+V is staged as Alt+V stages one.
        clipboard::attach_pasted_images(ctx, &mut self.app);
        self.queue_dropped_files(ctx);
        // Ctrl+Shift+V pastes wherever Ctrl+V does, as the focused editor's
        // `Event::Paste`.
        clipboard::request_paste_for_shift_chord(ctx);
        self.prompt.prepare(ctx, &mut self.app)
    }

    /// List the keys that can follow the leader, once it has waited for a moment
    /// in the window being drawn.
    pub(super) fn show_leader_keys(&self, ctx: &egui::Context, palette: &Palette) {
        let now = ctx.input(|i| i.time);
        let Some(waited) = self.keys.leader_waited(now) else {
            return;
        };
        if waited >= WHICH_KEY_DELAY {
            dialogs::which_key::show(ctx, palette, &self.keys.leader_entries());
        }
        // Wake to show the popup, and to end the wait at its timeout.
        let next = if waited < WHICH_KEY_DELAY {
            WHICH_KEY_DELAY - waited
        } else {
            (self.keys.leader_timeout() - waited).max(0.0) + 0.01
        };
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(next));
    }

    /// Whether Esc stops a running turn: only when it was typed into the prompt of
    /// the window being drawn. egui drops the focus on Esc before the prompt is
    /// prepared, so an Esc typed there arrives with the prompt focused last frame.
    pub(super) fn esc_stops_turn(&self, ctx: &egui::Context, focus: Focus) -> bool {
        let prompt = crate::panels::prompt::prompt_id(ctx);
        matches!(focus, Focus::Prompt { .. }) || ctx.memory(|m| m.had_focus_last_frame(prompt))
    }

    /// Route the key presses of the window being drawn to `App::handle_key`.
    /// Without attached sources they are left to the widgets.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the frame's context, in the pass of that window.
    /// * `focus` - where its keyboard is.
    /// * `from` - what that window is. Only one with a prompt lets a key change it.
    /// * `esc_stops_turn` - whether Esc stops a running turn.
    ///
    /// # Returns
    ///
    /// The actions without a terminal key press that are to run now.
    pub(super) fn send_keys(
        &mut self,
        ctx: &egui::Context,
        focus: Focus,
        from: KeysFrom,
        esc_stops_turn: bool,
    ) -> Vec<String> {
        let Some(sources) = self.sources.as_ref() else {
            return Vec::new();
        };
        self.keys
            .set_label_selection(crate::label_selection::has_selection(ctx));
        let keys = ctx.input_mut(|input| self.keys.route(input, focus));
        // egui chose where Tab or an arrow moves its focus when the frame
        // began, before the router took the press for the App; with the
        // press gone, its focus move is cancelled too (Tab that accepts a
        // completion stays in the prompt, a key the focused sidebar takes
        // moves no widget focus).
        let moves_focus = ctx.input(|input| input.events.iter().any(is_focus_move));
        if !moves_focus {
            ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
        }
        self.app.esc_stops_turn = esc_stops_turn;
        let keeps_draft = matches!(from, KeysFrom::MainWithoutPrompt | KeysFrom::PanelWindow);
        let front = Front::of(ctx, &self.app);
        for key in keys {
            // One of the keys before has uncovered a question, which nobody has seen.
            let now = Front::of(ctx, &self.app);
            if now != front && now.is_some_and(|it| it.is_question()) {
                break;
            }
            match from {
                KeysFrom::Main | KeysFrom::MainWithoutPrompt | KeysFrom::SessionWindow => {}
                KeysFrom::SessionList => {
                    // A key before has given the keyboard away: to the prompt of the
                    // session it has opened, or to a dialog.
                    if !self.list_has_keys() {
                        break;
                    }
                }
                KeysFrom::PanelWindow => {
                    // The dialogs are in the main window, and get their keys there.
                    if dialogs::is_in_front(ctx, &self.app) {
                        break;
                    }
                    // So is the menu of the prompt, which Esc would close.
                    let has_menu = self.app.slash_menu.is_some() || self.app.file_menu.is_some();
                    if has_menu && key.key == Key::Esc {
                        continue;
                    }
                }
            }
            if dialogs::confirm::is_unseen_quit_move(ctx, &self.app, key) {
                continue;
            }
            if !(keeps_draft && self.app.key_edits_prompt(key)) {
                sources.runtime.block_on(self.app.handle_key(key));
            }
        }
        // A modal dialog (or a locked prompt) keeps the keyboard: a keyless
        // action such as the palette must not open over it. Keyed actions
        // went through `App::handle_key`, which applies the same guards.
        let mut actions = self.keys.take_actions();
        if dialogs::active(&self.app).is_some() || self.app.is_input_locked() {
            actions.clear();
        }
        actions.retain(|action| !(keeps_draft && self.app.action_edits_prompt(action)));
        actions
    }

    /// Run the key presses the dialogs' buttons sent this frame through
    /// `App::handle_key`, as typed keys, and repaint to show the result.
    /// Without attached sources there is no runtime, so they are dropped.
    pub(super) fn run_dialog_keys(&mut self, ctx: &egui::Context) {
        let keys = dialogs::take_keys(ctx);
        let requests = dialogs::take_requests(ctx);
        let Some(sources) = self.sources.as_ref() else {
            return;
        };
        if keys.is_empty() && requests.is_empty() {
            return;
        }
        // A dialog sends Esc to close itself, never to stop the turn.
        self.app.esc_stops_turn = false;
        for key in keys {
            sources.runtime.block_on(self.app.handle_key(key));
        }
        // A request names an App method, so it runs with the data it was given
        // rather than as command text.
        for request in requests {
            match request {
                dialogs::DialogRequest::UninstallConnector(id) => {
                    sources
                        .runtime
                        .block_on(self.app.connector_catalogue_uninstall(&id));
                }
            }
        }
        ctx.request_repaint();
    }
}

/// Whether `event` is a press egui moves its keyboard focus on: Tab,
/// Shift+Tab or an arrow key.
fn is_focus_move(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::Key {
            key: egui::Key::Tab
                | egui::Key::ArrowUp
                | egui::Key::ArrowDown
                | egui::Key::ArrowLeft
                | egui::Key::ArrowRight,
            pressed: true,
            ..
        }
    )
}

/// Forget what was typed, clicked and dropped in this frame of the window being drawn,
/// and the item that was chosen in its context menu in the last one.
pub(super) fn drop_typed_and_clicked(ctx: &egui::Context) {
    dialogs::context_menu::drop_pending(ctx);
    ctx.input_mut(|input| {
        drop(crate::keys::take_keyboard_input(input));
        input.raw.dropped_files.clear();
        input.events.retain(|event| {
            !matches!(
                event,
                egui::Event::PointerButton { .. }
                    | egui::Event::Touch { .. }
                    | egui::Event::AccessKitActionRequest(_)
            )
        });
    });
    drop_pointer_buttons(ctx);
}

/// Make the clicks and drags of this frame, and a button that is still held, act on
/// nothing.
///
/// When a frame begins, egui looks up the widget under the pointer among those of
/// the frame before, so removing the events is too late. But a widget only reports a
/// click if the pointer has one. This gives egui a pointer in the same place that
/// has pressed nothing and lets go now: a release without a press is no click, and
/// whatever follows a held button ends with it. When the person lets go of the
/// button later, that is no click either.
fn drop_pointer_buttons(ctx: &egui::Context) {
    let is_used = ctx.input(|i| i.pointer.any_down() || i.pointer.any_released());
    if !is_used {
        return;
    }
    crate::dock_tabs::end_drag(ctx);
    // The widget that egui has seen dragged or dropped hears nothing of it.
    ctx.set_dragged_id(egui::Id::unique("codemason_dropped_drag"));
    ctx.stop_dragging();
    let options = ctx.options(|o| o.input_options);
    ctx.input_mut(|input| {
        let pos = input.pointer.interact_pos().unwrap_or_default();
        let mut events = vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: input.modifiers,
            },
        ];
        if !input.pointer.has_pointer() {
            events.push(egui::Event::PointerGone);
        }
        let raw = egui::RawInput {
            time: Some(input.time),
            events,
            ..egui::RawInput::default()
        };
        let pixels_per_point = input.pixels_per_point();
        let fresh = egui::InputState::default().begin_pass(raw, false, pixels_per_point, options);
        input.pointer = fresh.pointer;
    });
}
