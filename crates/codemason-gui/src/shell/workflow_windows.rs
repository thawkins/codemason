//! The workflows in windows of their own: how the workflow of the main tab gets one,
//! how its window is drawn, and what becomes of it when that is closed.
//!
//! The Workflow tab never leaves the dock. What it shows moves to the window, and the
//! tab is empty then, so that the next workflow can be opened in it. While a window is
//! drawn, or something is done for it, its workflow is entered
//! ([`Shell::in_workflow`]): the App has it as the current one meanwhile, and the
//! panels keep what they remember under its ids ([`crate::workflow_slot`]). So the same
//! code draws both. Everything else is done with the main tab's workflow in its place.
//!
//! The App knows which workflows have a window. The list of the shell
//! ([`crate::panel_windows`]) holds their frames, and follows it: a workflow can be
//! gone after any pass and any answer.
//!
//! What a workflow asks is asked in its window, and stops only that one: the questions
//! of the editor, and whether to cancel a run. While a dialog elsewhere stops the window,
//! its question waits, and counts as unseen again.
//!
//! What all windows have in common is in `super::windows`.
//!
//! Dependencies: `egui`, `codemason-app-core` for the workflows, and
//! [`crate::panels::workflow_tab`], which draws one.

use codemason_app_core::app::{App, WorkflowClosing, WorkflowId};
use egui::{Pos2, ViewportCommand};

use super::Shell;
use super::input::drop_typed_and_clicked;
use crate::dialogs;
use crate::dock::PaneId;
use crate::keys::take_keyboard_input;
use crate::palette::Palette;
use crate::panel_windows::{WindowKey, forget_old_focus, forget_window, viewport_id};
use crate::panels::workflow_tab::{self, keyboard, workflow_tab_ui};
use crate::panels::{workflow, workflow_canvas, workflow_editor};
use crate::platform::clipboard;
use crate::workflow_slot;

/// What to do about the keyboard of a workflow's window when that is drawn next: a
/// function of [`keyboard`], which acts on the window that is being drawn.
pub(super) type WorkflowCall = fn(&egui::Context, &mut App);

impl Shell {
    /// Show what is open in the Workflow tab in a window of its own. The tab stays,
    /// with an empty workflow in it.
    ///
    /// The workflow belongs to the selected session from now on. One that is not stored
    /// yet is stored first: it would be gone once another one is selected, and the
    /// window could not start a run then. If that fails, the window opens all the same.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the context of the main window.
    /// * `pointer` - where the pointer let go of the tab, in the main window's points,
    ///   if it was dragged off.
    pub fn tear_off_workflow(&mut self, ctx: &egui::Context, pointer: Option<Pos2>) {
        if !self.app.ensure_session() {
            tracing::debug!("the workflow has a window without a stored session");
        }
        // Each window has a keyboard of its own.
        self.in_main_window(ctx, keyboard::give_up);
        workflow_editor::drop_waiting_input(ctx);
        let id = self.app.open_workflow_window();
        // A housekeeping pass would do it up to 200 ms later, and the start screen would
        // be there without its list, and go away once more while that is read.
        self.in_workflow(ctx, id, |shell| shell.app.note_workflow_tab_front(true));
        self.workflow_calls.insert(id, keyboard::take);
        self.windows.open(ctx, &WindowKey::Workflow(id), pointer);
        self.settle_workflows(ctx);
        ctx.request_repaint();
    }

    /// Do `act` for the window of the workflow `id`: the App has that workflow as the
    /// current one, and the panels use its ids. A closure, so that nothing can return
    /// before both are put back.
    ///
    /// # Returns
    ///
    /// What `act` returned, or `None`, with nothing done, when the workflow has no
    /// window any more.
    fn in_workflow<R>(
        &mut self,
        ctx: &egui::Context,
        id: WorkflowId,
        act: impl FnOnce(&mut Self) -> R,
    ) -> Option<R> {
        let entered = self.app.enter_workflow(id)?;
        workflow_slot::note(ctx, id);
        let result = act(self);
        self.app.exit_workflow(entered);
        workflow_slot::note(ctx, self.app.workflow_id());
        Some(result)
    }

    /// Forget what is kept for the workflows that are closed by now, and let the panels
    /// use the ids of the one in the main tab. Call it at the start of every frame of
    /// every window, and whenever a workflow has got a window or lost it.
    pub(super) fn settle_workflows(&mut self, ctx: &egui::Context) {
        let mut open = self.app.workflow_windows();
        open.push(self.app.workflow_id());
        for id in std::mem::take(&mut self.known_workflows) {
            if !open.contains(&id) {
                workflow_slot::note(ctx, id);
                let window = viewport_id(WindowKey::Workflow(id));
                workflow_tab::forget(ctx, window);
                forget_window(ctx, window);
                self.workflow_calls.remove(&id);
            }
        }
        self.known_workflows = open;
        workflow_slot::note(ctx, self.app.workflow_id());
    }

    /// Close the windows whose workflow is gone, or back in the main tab. Only a frame
    /// of the main window does that.
    pub(super) fn drop_gone_workflow_windows(&mut self, ctx: &egui::Context) {
        let open = self.app.workflow_windows();
        for key in self.windows.keys() {
            if let WindowKey::Workflow(id) = key
                && !open.contains(&id)
            {
                self.follow_closed_workflow(ctx, id);
            }
        }
    }

    /// The workflows that the App has given a window, which is not open yet: the drafts
    /// that a person opens from the transcript.
    pub(super) fn new_workflow_windows(&self) -> Vec<WorkflowId> {
        let mut all = self.app.workflow_windows();
        all.retain(|id| !self.windows.contains(&WindowKey::Workflow(*id)));
        all
    }

    /// Open the windows of [`Self::new_workflow_windows`], with the keyboard, as a person
    /// has asked for them. Only a frame of the main window does that. Call it when no
    /// workflow is entered.
    pub(super) fn open_new_workflow_windows(&mut self, ctx: &egui::Context) {
        for id in self.new_workflow_windows() {
            // As in `tear_off_workflow`.
            self.in_workflow(ctx, id, |shell| shell.app.note_workflow_tab_front(true));
            self.workflow_calls.insert(id, keyboard::take);
            self.windows.open(ctx, &WindowKey::Workflow(id), None);
        }
    }

    /// A person wants to close the window of the workflow `id`. It stays while the App
    /// asks something in it or saves, and until the main window is drawn. Call it when
    /// no workflow is entered.
    ///
    /// # Returns
    ///
    /// Whether it closes.
    pub(super) fn close_workflow(&mut self, ctx: &egui::Context, id: WorkflowId) -> bool {
        match self.app.close_workflow_window(id) {
            WorkflowClosing::Asks => {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                // For the question.
                ctx.request_repaint();
                false
            }
            WorkflowClosing::BackInMain => {
                self.settle_workflows(ctx);
                // It was typed in the window that is closed now.
                workflow_editor::drop_waiting_input(ctx);
                self.workflow_calls.remove(&id);
                // The person has closed the window that asked.
                dialogs::workflow_cancel::forget(ctx, viewport_id(WindowKey::Workflow(id)));
                true
            }
            WorkflowClosing::Closed => {
                self.settle_workflows(ctx);
                true
            }
        }
    }

    /// Take the window of the workflow `id` off the list, as it is closed. If the
    /// workflow is in the main tab now, that comes to the front, as after the window of
    /// a panel.
    pub(super) fn follow_closed_workflow(&mut self, ctx: &egui::Context, id: WorkflowId) {
        let key = WindowKey::Workflow(id);
        let has_window = self.app.workflow_windows().contains(&id);
        if has_window || !self.windows.contains(&key) {
            return;
        }
        self.windows.remove(&key);
        if self.app.workflow_id() == id {
            self.sync_panes(ctx);
            self.bring_to_front(ctx, PaneId::Workflow);
        }
        ctx.request_repaint();
    }

    /// Put the workflow that was torn off last back in the main tab, if nothing is open
    /// there. The others keep their windows, which the status line says: the tab has
    /// room for one, and none is closed for a command that only moves things.
    pub(super) fn bring_workflow_back(&mut self, ctx: &egui::Context) {
        // An empty window has nothing to bring back, and only closes.
        while self.app.main_workflow_is_empty()
            && let Some(id) = self.app.workflow_windows().pop()
            && self.close_workflow(ctx, id)
        {
            self.follow_closed_workflow(ctx, id);
        }
        match self.app.workflow_windows().len() {
            0 => {}
            left => self.app.status = codemason_app_core::status_text::workflows_stay(left),
        }
    }

    /// Bring the windows of the workflows to the front that a person has asked for. One
    /// that something else has asked for only calls for attention: the person can be
    /// typing elsewhere. While a dialog stops the windows, none is called for before that
    /// is closed ([`Self::call_for_waiting_questions`]). Call it when no workflow is
    /// entered.
    ///
    /// # Returns
    ///
    /// Whether a person has asked for one of them.
    pub(super) fn follow_workflow_window_requests(&mut self, ctx: &egui::Context) -> bool {
        let mut is_asked_for = false;
        while let Some((id, request)) = self.app.take_workflow_window_request() {
            let key = WindowKey::Workflow(id);
            let is_blocked = dialogs::blocks_panel_windows(ctx, &self.app);
            is_asked_for |= request.gets_keyboard;
            if is_blocked {
                self.uncalled_workflows.insert(id);
            }
            if request.gets_keyboard && !self.runs_queued {
                if is_blocked {
                    self.raise_dialog_home(ctx);
                } else {
                    self.windows.raise(ctx, &key);
                }
                self.workflow_calls.insert(id, keyboard::request);
            } else if !is_blocked {
                self.windows.call_for_unless_it_stays_focused(ctx, &key);
            }
            // It shows another side now, and has a call to follow.
            ctx.request_repaint_of(viewport_id(&key));
        }
        self.call_for_waiting_questions(ctx);
        is_asked_for
    }

    /// Once no dialog stops the windows, let those call for a person that could not do
    /// it before and still ask something, or show a run that waits for an approval. Call
    /// it when no workflow is entered.
    pub(super) fn call_for_waiting_questions(&mut self, ctx: &egui::Context) {
        if self.uncalled_workflows.is_empty() || dialogs::blocks_panel_windows(ctx, &self.app) {
            return;
        }
        for id in std::mem::take(&mut self.uncalled_workflows) {
            let asks = |shell: &mut Self| {
                shell.app.workflow_question().is_some() || shell.app.shown_workflow_run_waits()
            };
            if self.in_workflow(ctx, id, asks) == Some(true) {
                let key = WindowKey::Workflow(id);
                self.windows.call_for_unless_it_stays_focused(ctx, &key);
            }
        }
        // Now, as perhaps no window is drawn that would do it.
        self.windows.follow_raised(ctx);
    }

    /// Draw the window of the workflow `id`, and do what was typed there.
    pub(super) fn workflow_window_ui(
        &mut self,
        ui: &mut egui::Ui,
        id: WorkflowId,
        title: &str,
        palette: &Palette,
    ) {
        let ctx = ui.ctx().clone();
        forget_old_focus(&ctx);
        // Before anything reads the keys, as in the main window.
        workflow_canvas::take_escape(&ctx);
        workflow::follow_pointer(&ctx);
        self.close_menu_elsewhere(&ctx);
        self.leave_session_list(&ctx);
        let before = self.shown_in_main();
        self.route_workflow_keys(&ctx, id);
        // One of the keys may have opened a dialog. Asked while the main tab's workflow
        // is the current one: its question stops this window, but that of this workflow
        // must not say that it waits for another one.
        let is_blocked = dialogs::blocks_panel_windows(&ctx, &self.app);
        self.framed_window_ui(ui, title, palette, is_blocked, |shell, ui| {
            shell.in_workflow(&ctx, id, |shell| {
                workflow_tab_ui(ui, &mut shell.app, palette);
                show_question(&ctx, &mut shell.app, palette, is_blocked);
            });
        });
        self.raise_main_for_new_panels(&ctx, before);
    }

    /// Route the keys of the window of the workflow `id`: to its editor, or as shortcuts
    /// to the App. Those act on the main window, so its workflow is the current one
    /// then. While the workflow asks something, the keys are left to the widgets of the
    /// question.
    fn route_workflow_keys(&mut self, ctx: &egui::Context, id: WorkflowId) {
        let call = self.workflow_calls.remove(&id);
        let asks = self.in_workflow(ctx, id, |shell| {
            if let Some(call) = call {
                call(ctx, &mut shell.app);
            }
            // Also behind a dialog: it drops what it kept for a later frame.
            workflow_editor::take_pane_keys(ctx, &shell.app);
            prepare_question(ctx, &shell.app)
        });
        if asks == Some(true) && !dialogs::blocks_panel_windows(ctx, &self.app) {
            // For the fields of a question.
            clipboard::request_paste_for_shift_chord(ctx);
            return;
        }
        if asks.is_none() {
            ctx.input_mut(|input| drop(take_keyboard_input(input)));
        } else if !self.keys.pending_leader() && !dialogs::blocks_panel_windows(ctx, &self.app) {
            // A key after the leader belongs to its sequence.
            self.in_workflow(ctx, id, |shell| {
                workflow_tab::take_permission_keys(ctx, &mut shell.app);
            });
        }
        self.route_shortcuts(ctx);
    }
}

/// Let nothing answer the question of the current workflow that was not meant for it: a
/// key that is held down, or what was typed and clicked before the question was on the
/// screen. Call it before anything else reads the input.
///
/// Dropping the older input is a second layer. The first one is in the dialogs, which
/// take nothing as an answer in the frame in which they come up. For the questions of
/// the editor that is `answer_guard`. For the cancel question it is the `fresh` mark of
/// `Confirmation`, which stops the keys; egui itself lets no click reach a button that
/// was not there in the frame before.
///
/// # Returns
///
/// Whether the workflow asks something in its window.
fn prepare_question(ctx: &egui::Context, app: &App) -> bool {
    let is_unseen = match app.workflow_question() {
        Some(asked) => dialogs::workflow_editor::is_unseen(ctx, &asked),
        None if dialogs::workflow_cancel::is_open(ctx) => dialogs::workflow_cancel::is_unseen(ctx),
        None => return false,
    };
    dialogs::workflow_editor::drop_repeated(ctx);
    if is_unseen {
        workflow_editor::drop_waiting_input(ctx);
        drop_typed_and_clicked(ctx);
    }
    true
}

/// Draw the question of the current workflow in its window, if there is one, and carry
/// out the answer. While a dialog elsewhere stops the window (`is_blocked`) the question
/// waits.
fn show_question(ctx: &egui::Context, app: &mut App, palette: &Palette, is_blocked: bool) {
    let has_question = app.workflow_question().is_some();
    if is_blocked || !has_question {
        dialogs::workflow_editor::reset(ctx);
    }
    if is_blocked || has_question {
        dialogs::workflow_cancel::hide(ctx);
    }
    if is_blocked {
        return;
    }
    if has_question {
        dialogs::workflow_editor::show(ctx, app, palette);
    } else {
        dialogs::workflow_cancel::show(ctx, app, palette);
    }
}
