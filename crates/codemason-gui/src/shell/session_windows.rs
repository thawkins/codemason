//! The sessions in windows of their own: how a session gets one and gives it back,
//! and how it is drawn.
//!
//! A window shows what the main one shows of the selected session, from the top:
//! the title strip, the transcript, the prompt with its queue, and a status line.
//! For that its session is entered ([`Shell::in_session`]): the App has it as the
//! current one meanwhile, and the shell has the window's prompt, keys and
//! transcript in the place of its own. So the same code draws both.
//!
//! The App knows which sessions have a window. The list of the shell
//! ([`crate::panel_windows`]) holds their frames, and follows it.
//!
//! What all windows have in common is in `super::windows`.
//!
//! Dependencies: `egui`, `codemason-app-core` for the sessions, and the panels of
//! [`crate::panels`].

use codemason_app_core::app::App;
use codemason_app_core::sessions_sidebar_state;
use craft_window::policy::Frame;
use egui::{Event, Pos2};

use super::Shell;
use super::dock_view::messages_body;
use super::input::{KeysFrom, drop_typed_and_clicked};
use super::windows::{is_typed, waiting_note};
use crate::dialogs::{self, Front, context_menu, research_review};
use crate::keys::{KeyRouter, take_keyboard_input};
use crate::material::button::{ButtonKind, button};
use crate::metrics::{space, text_size};
use crate::page::{FIELD_MAX_SHARE, PageStyle, field_height, page_ui};
use crate::palette::{Palette, rgb};
use crate::panel_windows::{
    BRING_BACK, OWN_WINDOW_NOTE, SHOW_WINDOW, WindowKey, forget_old_focus, viewport_id,
};
use crate::panels::messages::{self, MessagesView};
use crate::panels::prompt::{PromptInput, is_in_own_window, prompt_id, prompt_ui};
use crate::panels::queue::queue_ui;
use crate::panels::status_bar::session_status_ui;
use crate::ribbon::window_strip_ui;
use crate::title_bar;

/// The height of the prompt until it is drawn for the first time, in points. The
/// pass is done again with the right one before anything is painted.
const FIRST_PROMPT_HEIGHT: f32 = 100.0;

/// What the window of a session has beside the App.
#[derive(Debug)]
pub(super) struct SessionWindow {
    prompt: PromptInput,
    keys: KeyRouter,
    messages: MessagesView,
    /// Whether its prompt has got the keyboard, which it gets when it opens.
    had_focus: bool,
    /// What it has shown in front of the transcript in its last frame.
    drawn_front: Option<Front>,
}

impl SessionWindow {
    fn new(keys: KeyRouter) -> Self {
        Self {
            prompt: PromptInput::default(),
            keys,
            messages: MessagesView::default(),
            had_focus: false,
            drawn_front: None,
        }
    }

    /// Exchange what the window has with what the shell has in its place.
    fn swap(&mut self, shell: &mut Shell) {
        std::mem::swap(&mut self.prompt, &mut shell.prompt);
        std::mem::swap(&mut self.keys, &mut shell.keys);
        std::mem::swap(&mut self.messages, &mut shell.messages);
    }
}

/// What a person chose beside the note that a session is in its own window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NoteChoice {
    /// Raise the window, or open it if only the App has it.
    Show,
    /// Close the window.
    BringBack,
}

impl Shell {
    /// Show the open session `id` in a window of its own, or raise the window it
    /// has. Which session is selected does not change.
    ///
    /// The status line says so when the session is not open.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the context of the main window.
    /// * `id` - the full id of the session.
    /// * `pointer` - where the pointer let go of its tab, in the main window's
    ///   points, if it was dragged off.
    pub fn tear_off_session(&mut self, ctx: &egui::Context, id: &str, pointer: Option<Pos2>) {
        let key = WindowKey::Session(id.to_string());
        if !self.windows.contains(&key) {
            if self.app.session.session_id.as_deref() == Some(id) {
                // The rest of the word would be typed in the window.
                self.prompt.stop_composing(ctx, &mut self.app);
            }
            if let Err(err) = self.app.open_session_window(id) {
                self.app.status = format!("error: {err}");
                return;
            }
            let window = SessionWindow::new(self.keys.clone());
            self.session_windows.insert(id.to_string(), window);
        }
        self.windows.open(ctx, &key, pointer);
        ctx.request_repaint();
    }

    /// Show the selected session in a window of its own, or raise the window it
    /// has. One that is not stored yet is stored first, as a window needs its id.
    /// If that fails, no window opens, the status line says why, and the draft
    /// stays where it is.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the context of the main window.
    /// * `pointer` - as for [`Self::tear_off_session`].
    pub fn tear_off_transcript(&mut self, ctx: &egui::Context, pointer: Option<Pos2>) {
        if !self.app.ensure_session() {
            return;
        }
        if let Some(id) = self.app.session.session_id.clone() {
            self.tear_off_session(ctx, &id, pointer);
        }
    }

    /// Close the window of a session. The session stays open with its draft,
    /// attachments and queue, and which one is selected does not change. Nothing
    /// happens for a session without a window.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the context of the main window.
    /// * `id` - the full id of the session.
    pub fn bring_session_back(&mut self, ctx: &egui::Context, id: &str) {
        self.windows.remove(&WindowKey::Session(id.to_string()));
        self.session_windows.remove(id);
        research_review::forget_window(ctx, viewport_id(WindowKey::Session(id.to_string())));
        self.app.close_session_window(id);
        ctx.request_repaint();
    }

    /// Forget the windows of the sessions that were closed, deleted or archived.
    pub(super) fn drop_gone_session_windows(&mut self, ctx: &egui::Context) {
        let open = self.app.session_windows();
        for key in self.windows.keys() {
            if matches!(&key, WindowKey::Session(id) if !open.contains(id)) {
                self.windows.remove(&key);
                research_review::forget_window(ctx, viewport_id(&key));
            }
        }
        self.session_windows.retain(|id, _| open.contains(id));
    }

    /// Do `act` for the window of the session `id`: the App has that session as
    /// the current one, and the shell has the window's prompt, keys and transcript.
    /// A closure, so that nothing can return before all of it is put back.
    ///
    /// # Returns
    ///
    /// What `act` returned, or `None`, with nothing done, when the session has no
    /// window any more.
    fn in_session<R>(&mut self, id: &str, act: impl FnOnce(&mut Self) -> R) -> Option<R> {
        let entered = self.app.enter_session(id)?;
        let window = self.session_windows.remove(id);
        let mut window = window.unwrap_or_else(|| SessionWindow::new(self.keys.clone()));
        window.swap(self);
        let result = act(self);
        window.swap(self);
        self.session_windows.insert(id.to_string(), window);
        self.app.leave_session(entered);
        Some(result)
    }

    /// Draw the window of the session `id`, and do what was typed there.
    pub(super) fn session_window_ui(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        title: &str,
        palette: &Palette,
    ) {
        let ctx = ui.ctx().clone();
        forget_old_focus(&ctx);
        if let Some(window) = self.session_windows.get_mut(id)
            && !std::mem::replace(&mut window.had_focus, true)
        {
            let prompt = prompt_id(&ctx);
            ctx.memory_mut(|m| m.request_focus(prompt));
        }
        self.settle_dialog_home(&ctx);
        let key = WindowKey::Session(id.to_string());
        let is_blocked = self.waits_for_dialog(&ctx, Some(&key));
        // Its title is that of another session, so before this one is entered.
        let waiting = is_blocked.then(|| self.waiting_text(&ctx));
        let has_input = ctx.input(|i| {
            let mut events = i.events.iter();
            !i.raw.dropped_files.is_empty()
                || events.any(|it| {
                    is_typed(it) || matches!(it, Event::PointerButton { pressed: true, .. })
                })
        });
        if has_input && !is_blocked {
            // As a press outside the session list does in the main window. The list
            // and its menu would get the keys otherwise.
            sessions_sidebar_state::unfocus(&mut self.app);
            self.app.sidebar.menu = None;
        }
        let before = self.shown_in_main();
        let window = self.session_windows.get(id);
        let drawn = window.and_then(|window| window.drawn_front.clone());
        let had_dialog = dialogs::blocks_other_windows(&ctx, &self.app);
        let selected = self.app.session.session_id.clone();
        let drawn = self.in_session(id, |shell| {
            shell.entered_session_ui(ui, title, palette, waiting.as_deref(), drawn)
        });
        if let Some(window) = self.session_windows.get_mut(id) {
            window.drawn_front = drawn.flatten();
        }
        // A folder that was trusted here can have a new session, which is selected. What
        // is typed in the main window until its next frame was for the one before.
        self.drops_input |= self.app.session.session_id != selected;
        // What this pass has opened is in this window, as is seen here.
        drop(self.app.take_dialog_opener());
        if !had_dialog && dialogs::blocks_other_windows(&ctx, &self.app) {
            self.open_dialog_home(&ctx, &key);
        }
        self.raise_main_for_new_panels(&ctx, before);
        self.run_main_requests(&ctx);
        // The system resizes a window with an inset title bar itself.
        if matches!(self.frame, Frame::Integrated(_)) {
            title_bar::resize_edges(&ctx);
        }
    }

    /// Draw the window of the current session, which is entered. With `waiting`, it
    /// only says that a dialog is open in another window. `drawn` is what was in
    /// front in the last frame.
    ///
    /// # Returns
    ///
    /// What is in front in this one.
    fn entered_session_ui(
        &mut self,
        ui: &mut egui::Ui,
        title: &str,
        palette: &Palette,
        waiting: Option<&str>,
        drawn: Option<Front>,
    ) -> Option<Front> {
        let ctx = ui.ctx().clone();
        let is_blocked = waiting.is_some();
        if is_blocked {
            self.prompt.drop_deferred();
            self.prompt.stop_composing(&ctx, &mut self.app);
            ctx.input_mut(|input| drop(take_keyboard_input(input)));
        } else {
            let front = Front::of(&ctx, &self.app);
            if front.is_some() && front != drawn {
                // It was typed and clicked for what was on the screen before.
                self.prompt.drop_deferred();
                drop_typed_and_clicked(&ctx);
            }
            self.route_session_keys(&ctx);
        }
        if title_bar::app_drawn(&self.frame) {
            egui::Panel::top("title_strip").show(ui, |ui| {
                window_strip_ui(ui, palette, title, &self.frame);
            });
        }
        let area = ui.available_rect_before_wrap();
        dialogs::banner::set_content_top(&ctx, area.top());
        if is_blocked {
            ui.disable();
        }
        egui::Panel::bottom("session_status").show(ui, |ui| {
            session_status_ui(ui, &self.app, palette);
        });
        let most = ctx.content_rect().height() * FIELD_MAX_SHARE;
        let height = field_height(&ctx).unwrap_or(FIRST_PROMPT_HEIGHT).min(most);
        egui::Panel::bottom("session_prompt")
            .frame(egui::Frame::NONE)
            .show_separator_line(false)
            .resizable(false)
            .exact_size(height)
            .show(ui, |ui| {
                page_ui(ui, palette, PageStyle::Field, |ui| {
                    queue_ui(ui, &mut self.app);
                    prompt_ui(ui, &mut self.app);
                });
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                page_ui(ui, palette, PageStyle::Page, |ui| {
                    messages_body(ui, &mut self.app, &mut self.messages, palette);
                });
            });
        let mut front = None;
        if let Some(text) = waiting {
            if waiting_note(&ctx, area, palette, text) {
                self.raise_dialog_home(&ctx);
            }
        } else {
            front = Front::of(&ctx, &self.app);
            self.show_dialogs(&ctx, palette);
        }
        self.run_dialog_keys(&ctx);
        self.follow_palette_actions(&ctx);
        if ctx.input(|i| i.viewport().close_requested()) {
            self.prompt.stop_composing(&ctx, &mut self.app);
        }
        front
    }

    /// Route what was typed in the window of the current session, which is entered,
    /// in the order of the main window's frame.
    fn route_session_keys(&mut self, ctx: &egui::Context) {
        context_menu::apply_pending(ctx);
        dialogs::workflow_editor::drop_held_keys(ctx, &self.app);
        let focus = self.prepare_prompt(ctx);
        dialogs::prepare(ctx, &mut self.app);
        if !self.overlay_holds_keys(ctx) {
            let esc_stops_turn = self.esc_stops_turn(ctx, focus);
            let actions = self.send_keys(ctx, focus, KeysFrom::SessionWindow, esc_stops_turn);
            for action in actions {
                self.run_session_action(ctx, action);
            }
            self.follow_palette_actions(ctx);
        }
        dialogs::apply_deferred_caret_presses(ctx, &mut self.app);
    }

    /// Run the actions that the command palette has handed to the window of the
    /// current session, which is entered.
    fn follow_palette_actions(&mut self, ctx: &egui::Context) {
        while let Some(action) = self.app.take_frontend_action() {
            self.run_session_action(ctx, action);
        }
    }

    /// Run an action that was asked for in the window of the current session, which
    /// is entered.
    fn run_session_action(&mut self, ctx: &egui::Context, action: String) {
        if matches!(action.as_str(), "view.transcript" | "window.transcript") {
            // It is here, not in the main window.
            let prompt = prompt_id(ctx);
            ctx.memory_mut(|m| m.request_focus(prompt));
            return;
        }
        if action == "prompt.editor" {
            self.external_edit.start(ctx, &mut self.app);
            return;
        }
        let is_done = self.sources.as_ref().is_some_and(|sources| {
            let run = self.app.run_action(&action);
            sources.runtime.block_on(run)
        });
        // The main window does the rest, but with its own prompt.
        if !is_done && !self.app.action_edits_prompt(&action) {
            self.window_actions.push(action);
        }
    }

    /// Do what was chosen in the main window beside the note.
    pub(super) fn follow_note(&mut self, ctx: &egui::Context, choice: NoteChoice) {
        let Some(id) = self.app.session.session_id.clone() else {
            return;
        };
        match choice {
            // The App can list a window that the shell does not have yet. It is
            // opened then.
            NoteChoice::Show => self.tear_off_session(ctx, &id, None),
            NoteChoice::BringBack => self.bring_session_back(ctx, &id),
        }
    }
}

/// Draw the Messages pane of the main window: the transcript, or the note that the
/// selected session is in a window of its own.
///
/// # Returns
///
/// What was chosen beside the note.
pub(super) fn main_messages_ui(
    ui: &mut egui::Ui,
    app: &mut App,
    view: &mut MessagesView,
    palette: &Palette,
) -> Option<NoteChoice> {
    if !is_in_own_window(ui.ctx(), app) {
        messages_body(ui, app, view, palette);
        return None;
    }
    context_menu::clear_transcript_area(ui.ctx());
    // It would bring this pane to the front in every frame until it is taken.
    messages::drop_scroll_requests(ui.ctx());
    let mut choice = None;
    let top = (space::XL.mul_add(-2.0, ui.available_height() / 2.0)).max(0.0);
    ui.vertical_centered(|ui| {
        ui.add_space(top);
        let color = rgb(palette.m3.on_surface_variant);
        let note = egui::RichText::new(OWN_WINDOW_NOTE).size(text_size::BODY);
        ui.label(note.color(color));
        ui.add_space(space::MD);
        if button(ui, palette, ButtonKind::Filled, None, SHOW_WINDOW).clicked() {
            choice = Some(NoteChoice::Show);
        }
        ui.add_space(space::SM);
        if button(ui, palette, ButtonKind::Text, None, BRING_BACK).clicked() {
            choice = Some(NoteChoice::BringBack);
        }
    });
    choice
}

/// Draw the Prompt pane of the main window: the prompt of the selected session with
/// its queue, or nothing while that has a window of its own.
pub(super) fn main_prompt_ui(ui: &mut egui::Ui, app: &mut App, palette: &Palette) {
    crate::dialogs::job_notice::keep_clear_of(ui.ctx(), ui.max_rect());
    if is_in_own_window(ui.ctx(), app) {
        // They are drawn with the queue, and would take all keys unseen.
        app.queue_menu_open = false;
        app.queue_show_open = false;
        let surface = rgb(palette.m3.surface_container_low);
        ui.painter().rect_filled(ui.max_rect(), 0.0, surface);
        return;
    }
    page_ui(ui, palette, PageStyle::Field, |ui| {
        queue_ui(ui, app);
        prompt_ui(ui, app);
    });
}
