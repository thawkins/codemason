//! The work that goes on whether or not the window is drawn: draining events
//! and logs, housekeeping, timers and quitting. The answers of the file dialogs are
//! in `super::file_answers`.
//!
//! Dependencies: `egui`, `codemason-app-core` for the App, `tokio` for the
//! runtime and [`crate::platform`] for the clipboard and the window.

use std::sync::atomic::Ordering;
use std::time::Duration;

use codemason_app_core::app::{App, LogLevel, OriginPlace};
use tokio::runtime::Handle;

use super::Shell;
use super::dock_sync::SavedLayout;
use crate::panels::question_widget;
use crate::platform::clipboard;
use crate::platform::window::WindowGeometry;

/// Most log records moved into the app per frame, so a burst cannot stall
/// a frame (the terminal frontend uses the same limit).
const LOG_DRAIN_LIMIT: usize = 50;

/// The shortest wait [`wake_after`] asks for.
const SHORTEST_WAIT: Duration = Duration::from_millis(1);

/// Ask for a frame of the window `id` in `wait`, when timed work is due there.
///
/// Work can fall due between the check that found it was not and this call, so
/// `wait` can be zero. egui takes zero as "something changed on screen" and
/// draws two frames at once; the work needs one, so it waits a moment instead.
///
/// # Arguments
///
/// * `ctx` - the context of any window of the app.
/// * `id` - the window to wake.
/// * `wait` - how long until the work is due.
pub fn wake_after(ctx: &egui::Context, id: egui::ViewportId, wait: Duration) {
    ctx.request_repaint_after_for(wait.max(SHORTEST_WAIT), id);
}

/// What is done once when the app quits, see [`Shell::finish_quit`].
// `display_loss` uses it from outside `shell`, which `pub(super)` would not allow, and CI's
// dead-code lint refuses the `pub` that `redundant_pub_crate` suggests.
#[allow(clippy::redundant_pub_crate)]
pub(crate) struct ExitSteps<'a> {
    app: &'a mut App,
    /// The layout, if it has changed.
    layout: Option<SavedLayout>,
    geometry: Option<&'a mut WindowGeometry>,
    force_exit: bool,
    runtime: Option<Handle>,
    mcp_timeout: std::time::Duration,
}

impl ExitSteps<'_> {
    /// Save everything, then stop the services.
    pub(crate) fn run(self) {
        let _context = self.runtime.as_ref().map(Handle::enter);
        self.app.save_on_quit();
        if let Some(layout) = self.layout {
            layout.write();
        }
        if let Some(geometry) = self.geometry {
            geometry.save();
        }
        if self.force_exit {
            codemason_app_core::app::quit::arm_force_exit(
                codemason_app_core::app::quit::FORCE_EXIT_AFTER,
            );
        }
        if let Some(runtime) = self.runtime.as_ref() {
            let processor = std::sync::Arc::clone(&self.app.session_processor);
            runtime.block_on(
                self.app
                    .stop_services_on_quit_within(&processor, self.mcp_timeout),
            );
        }
    }
}

impl Shell {
    /// The work that must go on whether or not the window is shown: drain
    /// the agent events and log records into the App, run app-core's
    /// housekeeping pass and the App's timers, and keep a wake scheduled for
    /// the next pass.
    ///
    /// eframe calls `eframe::App::logic` before every frame and, while the
    /// window is minimised or hidden (when it runs no frame at all), on
    /// every requested repaint, at most every 100 ms for an invisible
    /// window. While background work is outstanding the pass requests the
    /// next wake (at most `HOUSEKEEPING_INTERVAL` away), and the timers
    /// request theirs, so swarm unblocking and completion, autopilot,
    /// timed-question defaults and the history flush keep going while the
    /// window is hidden, as in the TUI. It reads no input and
    /// draws nothing.
    ///
    /// # Arguments
    ///
    /// * `ctx` - the window's context.
    pub fn logic(&mut self, ctx: &egui::Context) {
        // Every App call below runs inside the runtime context (see
        // `Self::runtime`).
        let runtime = self.runtime();
        let _context = runtime.as_ref().map(Handle::enter);
        // App actions run on this thread; their clipboard writes go to the
        // window's clipboard (`forward_copies`).
        clipboard::route_copies_to_window();
        let selected = self.app.session.session_id.clone();
        self.settle_dialog_home(ctx);
        let front = self.front_of_main(ctx);
        self.note_overlays(ctx);
        self.drain_sources(ctx);
        self.apply_file_answers(ctx);
        self.housekeeping(ctx);
        self.poll_timers(ctx);
        self.start_requested_editor(ctx);
        self.external_edit.poll(ctx, &mut self.app);
        self.forget_settled_answers(ctx);
        self.awaits_frame = true;
        self.settle_dialog_home(ctx);
        self.call_for_waiting_questions(ctx);
        // Those of the queues, which go on without a key in any window.
        self.run_queued_main_requests(ctx);
        // Some select themselves, such as one whose worktree is ready. The input of
        // this frame was meant for the session that was on the screen.
        self.drops_input |= self.app.session.session_id != selected;
        // Nor was it for a question that has come up now.
        let new_front = self.front_of_main(ctx);
        self.drops_input |= new_front.is_some() && new_front != front;
        self.retitle_windows(ctx);
        self.wake_panel_windows(ctx);
        clipboard::forward_copies(ctx);
        if let Some(geometry) = self.geometry.as_mut() {
            geometry.track(ctx);
        }
        // Menu clicks (Quit asks the window to close, as the close button).
        self.run_native_menu(ctx);
        // A close request quits, or asks first while a turn runs.
        crate::platform::window::on_close_request(ctx, &mut self.app);
        if self.dialog_home.is_some() && ctx.input(|i| i.viewport().close_requested()) {
            // The question is asked where the dialogs are.
            self.raise_dialog_home(ctx);
        }
        // Ctrl+C / SIGTERM quits as `/quit` does.
        if self.app.is_running
            && self
                .shutdown_signal
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Relaxed))
        {
            self.app.quit();
        }
        // `/quit` (or any other path that stops the app) runs the exit steps
        // and closes the window.
        if !self.app.is_running {
            self.finish_quit();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        // Last, so it sees the guard's `CancelClose`: on macOS an accepted
        // close becomes `-[NSApplication terminate:]`.
        craft_quit::on_close_request(ctx);
    }

    /// Forget what was typed as the answer of a question that is over, or whose
    /// session was closed or deleted. It can be a password.
    fn forget_settled_answers(&self, ctx: &egui::Context) {
        question_widget::reconcile_all(ctx, |session| {
            std::iter::once(&self.app.session)
                .chain(self.app.background.iter())
                .find(|view| view.session_id.as_deref().unwrap_or_default() == session)
                .map_or(&[], |view| &view.questions)
        });
    }

    /// Run app-core's exit steps once, whichever path quit: the same steps,
    /// in the same order, the terminal frontend runs after its loop
    /// (`App::save_on_quit`, then `App::stop_services_on_quit`), and save a
    /// changed layout and the window geometry (on macOS the process ends
    /// before another frame). Everything is saved first; then the exit
    /// safety net is armed (with [`Self::with_force_exit`]) and the services
    /// are stopped, the MCP shutdown bounded. Without attached sources there
    /// is no runtime, so the services step does not run.
    pub(super) fn finish_quit(&mut self) {
        if let Some(steps) = self.exit_steps() {
            steps.run();
        }
    }

    /// The exit steps of [`Self::finish_quit`], to run them on any thread.
    ///
    /// # Returns
    ///
    /// The steps, or `None` when they were handed out before.
    pub(crate) fn exit_steps(&mut self) -> Option<ExitSteps<'_>> {
        if self.quit_finished {
            return None;
        }
        self.quit_finished = true;
        crate::display_loss::note_saved();
        let layout = self.layout_dirty.then(|| self.layout_to_save()).flatten();
        Some(ExitSteps {
            app: &mut self.app,
            layout,
            geometry: self.geometry.as_mut(),
            force_exit: self.force_exit,
            runtime: self.sources.as_ref().map(|sources| sources.runtime.clone()),
            mcp_timeout: self.quit_mcp_timeout,
        })
    }

    /// Run app-core's background housekeeping pass (`App::housekeeping`):
    /// the polls that apply what background jobs deposited (compaction,
    /// rollback, `/swarm`, `/bench`, sub-agent launches, background
    /// sessions, store fetches, ...), gated by `HOUSEKEEPING_INTERVAL`, then
    /// the history flush. It runs on every [`Self::logic`] call, as the
    /// terminal frontend runs it every loop wake. Background jobs fill
    /// shared slots without waking anything, so while one is outstanding
    /// (`App::has_pending_work`) it asks for a wake when the next pass is
    /// due, which lands the result while the user is idle or the window is
    /// hidden; with nothing outstanding the window sleeps.
    ///
    /// It runs on the UI thread through `Handle::block_on`, like
    /// `App::handle_event`, the same pass the TUI runs on its render loop.
    /// Its awaits are short (lock `try_read`s that skip when held, small
    /// task-store writes): the one step that can run team hooks, a
    /// finalising swarm's task completions with their `TaskCompleted` hooks
    /// (30 s timeout each), runs in a job app-core spawns on the runtime,
    /// and a later pass applies its result. Without attached sources there
    /// is no runtime, so nothing runs.
    fn housekeeping(&mut self, ctx: &egui::Context) {
        let Some(sources) = self.sources.as_ref() else {
            return;
        };
        let processor = std::sync::Arc::clone(&self.app.session_processor);
        sources.runtime.block_on(self.app.housekeeping(&processor));
        // Keep the wake for the next pass only while something is
        // outstanding (`App::has_pending_work`); otherwise sleep until
        // input, an agent event (the bridge wakes the window), the next
        // timer (`Self::poll_timers`) or a periodic step.
        let due = if self.app.has_pending_work() {
            Some(self.app.housekeeping_due_at())
        } else {
            self.app.next_periodic_due()
        };
        if let Some(due) = due {
            let wait = due.saturating_duration_since(std::time::Instant::now());
            wake_after(ctx, ctx.viewport_id(), wait);
        }
    }

    /// Run the App's wall-clock timers (`App::poll_timers`: status expiry,
    /// run-cost banner, timed question) every frame, whatever is drawn, and
    /// ask for a frame when the next one is due, so they fire while the
    /// window is idle too. A timed question behind another modal still
    /// answers its default, as in the TUI.
    fn poll_timers(&mut self, ctx: &egui::Context) {
        self.app.poll_timers();
        if let Some(due) = self.app.next_timer_due() {
            wake_after(ctx, ctx.viewport_id(), due);
        }
    }

    /// Open the external editor for the sessions whose queue has asked for it with
    /// `/editor`, whatever is selected. Nothing needs a frame of a window for that.
    fn start_requested_editor(&mut self, ctx: &egui::Context) {
        while let Some(asker) = self.app.take_editor_request() {
            let editor = &mut self.external_edit;
            let status = self.app.with_origin(&asker, |app| {
                editor.start(ctx, app);
                app.status.clone()
            });
            // No window shows the status line of a parked session.
            if let Some(status) = status
                && self.app.place_of_origin(&asker) == OriginPlace::Parked
            {
                self.app.status = status;
            }
        }
    }

    /// Move pending agent events and log records into the [`App`].
    fn drain_sources(&mut self, ctx: &egui::Context) {
        let Some(sources) = self.sources.as_mut() else {
            return;
        };
        let mut drained = 0usize;
        while drained < LOG_DRAIN_LIMIT {
            let Ok(event) = sources.events.try_recv() else {
                break;
            };
            sources.runtime.block_on(self.app.handle_event(event));
            drained += 1;
        }
        if drained == LOG_DRAIN_LIMIT {
            // More may be queued; keep painting so the rest are handled on the
            // next frames instead of stalling this one.
            ctx.request_repaint();
        }
        for record in sources.logs.try_iter().take(LOG_DRAIN_LIMIT) {
            if record.message.is_empty() {
                continue;
            }
            let level = match record.level {
                tracing::Level::ERROR => LogLevel::Error,
                tracing::Level::WARN => LogLevel::Warn,
                _ => LogLevel::Info,
            };
            // Redact before display, as the terminal frontend does.
            let message = codemason_types::sanitize::redact_secrets(&record.message);
            self.app.push_log(level, message, None);
        }
    }
}
