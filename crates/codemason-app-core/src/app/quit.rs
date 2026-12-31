//! Quitting the app: the one quit path both frontends use.
//!
//! `/quit`, `/exit` and Ctrl+C then Ctrl+D call [`App::quit`], which stops the
//! app (`is_running = false`). The frontend then leaves its loop or closes its
//! window and runs the exit steps in order:
//!
//! 1. [`App::save_on_quit`]: drop the never-persisted input queue, save the
//!    input history if it changed, and cancel a running agent turn;
//! 2. [`App::stop_services_on_quit`]: abort the swarm hook jobs (decided in
//!    task 4.1: aborted, not awaited), stop every MCP stdio server child and
//!    every code index.
//!
//! The terminal frontend restores the terminal between the two steps; the
//! GUI runs them back to back. [`App::turn_running`] tells the GUI whether
//! closing the window must ask first.
//!
//! Neither step may hang the exit: the MCP shutdown is bounded by
//! [`MCP_SHUTDOWN_TIMEOUT`], and both frontends arm the same safety net,
//! [`arm_force_exit`], which ends the process [`FORCE_EXIT_AFTER`] after it
//! is armed if teardown is still running. Before ending the process it runs
//! the hook registered with [`set_force_exit_hook`].
//!
//! Depends on `codemason_agent`'s `SessionProcessor` for the MCP shutdown.

use std::sync::OnceLock;
use std::time::Duration;

use codemason_agent::session::processor::SessionProcessor;

use super::App;

/// How long after [`arm_force_exit`] the process is ended if teardown still
/// runs (a wedged tty, a blocked write, an MCP server that will not stop).
pub const FORCE_EXIT_AFTER: Duration = Duration::from_secs(3);

/// The longest the exit safety net waits for the hook registered with
/// [`set_force_exit_hook`] before it ends the process anyway.
pub const FORCE_EXIT_HOOK_WAIT: Duration = Duration::from_millis(500);

/// The longest [`App::stop_services_on_quit`] waits for the MCP servers to
/// stop. A running turn inside an MCP tool call holds the client's read lock
/// until the call ends (up to the tool-call timeout, 120 s); the shutdown
/// needs the write lock, so it gives up after this and leaves the children to
/// `McpClient::drop` and the process exit. Shorter than [`FORCE_EXIT_AFTER`]
/// so a normal quit never depends on the forced exit.
pub const MCP_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

/// Arm the exit safety net both frontends use: a native thread that ends the
/// process (exit code 0) once `after` has passed. Arm it after the session is
/// saved ([`App::save_on_quit`]) and before the steps that can hang.
///
/// A native thread, not a tokio task: a task is cancelled as soon as the
/// runtime starts dropping, which is exactly the hang it exists to escape.
///
/// # Arguments
///
/// * `after` - how long teardown may run, normally [`FORCE_EXIT_AFTER`].
pub fn arm_force_exit(after: Duration) {
    std::thread::spawn(move || {
        std::thread::sleep(after);
        // The hook writes a file; on a stalled filesystem it must not keep
        // the process alive, so it runs on its own thread with a bounded
        // wait and the exit happens either way.
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            run_force_exit_hook();
            // INTENTIONAL: the receiver is gone once the wait timed out.
            let _ = done.send(());
        });
        // INTENTIONAL: a timeout means the hook is abandoned; exit anyway.
        let _ = finished.recv_timeout(FORCE_EXIT_HOOK_WAIT);
        std::process::exit(0);
    });
}

/// The hook [`arm_force_exit`] runs just before it ends the process.
static FORCE_EXIT_HOOK: OnceLock<fn()> = OnceLock::new();

/// Register the hook the exit safety net runs just before it ends the
/// process. `std::process::exit` skips everything after the program body,
/// so the binary uses this to stamp its crash marker; without it a forced
/// exit leaves the marker at `running` and the next start reports a crash
/// that never happened. Only the first registration takes effect.
///
/// # Arguments
///
/// * `hook` - called once on the safety-net thread; must not block.
pub fn set_force_exit_hook(hook: fn()) {
    // INTENTIONAL: a second registration is ignored; the first hook stays.
    let _ = FORCE_EXIT_HOOK.set(hook);
}

/// Run the hook registered with [`set_force_exit_hook`], if any. Exposed so
/// tests can check the hook without ending the process.
#[doc(hidden)]
pub fn run_force_exit_hook() {
    if let Some(hook) = FORCE_EXIT_HOOK.get() {
        hook();
    }
}

impl App {
    /// Stop the app, as a confirmed quit does: the frontend leaves its loop
    /// (the TUI) or closes its window (the GUI) and then runs the exit steps
    /// ([`App::save_on_quit`], [`App::stop_services_on_quit`]).
    ///
    /// Every user-facing quit goes through [`App::request_quit`] first, which
    /// asks for confirmation; this is the "yes" that request ends with.
    pub fn quit(&mut self) {
        self.is_running = false;
    }

    /// Ask to quit: open the quit confirmation instead of stopping the app.
    /// `/quit`, `/exit`, the File tab's `Quit` and the GUI's close path all
    /// call this, so none of them can end the process without an answer.
    ///
    /// Nothing stops while the dialog is open. [`App::quit_confirm_accept`]
    /// quits, [`App::quit_confirm_cancel`] dismisses the dialog and leaves the
    /// app running, and [`App::quit_confirmation_counts`] supplies the number
    /// of sessions the dialog names.
    ///
    /// Unsaved changes of workflows are asked about first, and a save or a start
    /// that is running is waited for. The confirmation then opens later, or not
    /// at all when the person cancels or the save fails. With changes in other
    /// workflows than that of the main tab, the question is
    /// [`App::quit_workflows`].
    pub fn request_quit(&mut self) {
        if self.quit_confirm_open {
            self.open_quit_confirmation();
        } else {
            self.ask_to_quit();
        }
    }

    /// Open the quit confirmation with `Cancel` selected.
    pub(super) fn open_quit_confirmation(&mut self) {
        if !self.quit_confirm_open {
            self.quit_confirm_openings += 1;
        }
        self.quit_confirm_open = true;
        self.quit_confirm_selected = crate::app::QUIT_CONFIRM_CANCEL;
    }

    /// Which quit confirmation this is. It differs each time one opens, so that
    /// a frontend can tell a new one from the one that it has drawn, also when
    /// that was closed and this one opened within one frame.
    ///
    /// # Returns
    ///
    /// The number of the confirmation that is open, or was open last.
    #[must_use]
    pub const fn quit_confirm_number(&self) -> u64 {
        self.quit_confirm_openings
    }

    /// Stop the app from the quit confirmation (`Quit`), whatever the
    /// selection is: the button says what it does, so pressing it never needs
    /// the cursor moved first.
    ///
    /// Also the arm for a `Quit` confirmed with `Enter` on the cursor.
    pub fn quit_confirm_accept(&mut self) {
        let must_ask = self.must_ask_to_quit();
        let must_wait = self.has_committed_workflow_work();
        if !must_ask && !must_wait {
            self.quit_confirm_open = false;
            self.quit_confirm_selected = crate::app::QUIT_CONFIRM_CANCEL;
            self.quit();
            return;
        }
        self.stop_quit();
        if must_ask {
            // A save, a start or an edit has come since the last question.
            self.request_quit();
        } else {
            // Only the workflow of a closed window still saves or starts something.
            // Nothing is to be asked about that, so nothing waited for it until now.
            self.wait_to_quit();
        }
    }

    /// Dismiss the quit confirmation without quitting (`Cancel`, or `Esc`). A
    /// question of a workflow that it took the place of is asked again.
    pub fn quit_confirm_cancel(&mut self) {
        self.stop_quit();
    }

    /// Flip the quit confirmation's selection between `Quit` and `Cancel`.
    ///
    /// The dialog has exactly two options, so any horizontal move (`Left` /
    /// `Right` / `Tab` / `BackTab`) simply toggles the current selection.
    pub fn quit_confirm_toggle(&mut self) {
        self.quit_confirm_selected = if self.quit_confirm_is_quit() {
            crate::app::QUIT_CONFIRM_CANCEL
        } else {
            crate::app::QUIT_CONFIRM_QUIT
        };
    }

    /// Whether the quit confirmation currently has `Quit` selected.
    #[must_use]
    pub fn quit_confirm_is_quit(&self) -> bool {
        self.quit_confirm_selected == crate::app::QUIT_CONFIRM_QUIT
    }

    /// The two counts the quit confirmation names: how many sessions are open
    /// (the focused view plus every parked background session), and how many of
    /// them are running a turn right now and would be cancelled.
    ///
    /// A view with no session id yet (a freshly launched app that has not
    /// started one) is not counted, so the dialog says `0 open sessions`
    /// rather than claiming work that does not exist.
    ///
    /// # Returns
    ///
    /// `(open, running)`.
    #[must_use]
    pub fn quit_confirmation_counts(&self) -> (usize, usize) {
        let views = std::iter::once(&self.session)
            .chain(self.background.iter())
            .filter(|view| view.session_id.is_some());
        let mut open = 0;
        let mut running = 0;
        for view in views {
            open += 1;
            if view.is_processing {
                running += 1;
            }
        }
        (open, running)
    }

    /// Whether an agent turn is running in the focused session or in any
    /// background session, so quitting now would cancel it.
    ///
    /// # Returns
    ///
    /// `true` while any open session is processing a message.
    #[must_use]
    pub fn turn_running(&self) -> bool {
        std::iter::once(&self.session)
            .chain(self.background.iter())
            .any(|view| view.is_processing)
    }

    /// The first exit step: empty the input queue (never persisted, spec
    /// `inputqueue` NFR-005), save the input history if it changed since the
    /// last flush (a debounced flush may still be pending), and set the
    /// focused turn's cancel flag so its LLM stream stops. A research run
    /// that waits for its list to be checked is stopped too. Running loops are
    /// paused first: the cancel flag alone would end that of the focused session.
    pub fn save_on_quit(&mut self) {
        self.session_processor.pause_loops_on_quit();
        self.clear_input_queue();
        self.stop_research_reviews();
        if self.history_dirty
            && let Err(e) = self.save_history()
        {
            tracing::warn!("Failed to save input history: {}", e);
        }
        if let Some(ref flag) = self.session.cancel_flag {
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// The second exit step: abort every session's swarm auto-complete job
    /// (its running hook is killed; the tasks it had not reached stay open),
    /// kill every MCP stdio server child codemason spawned, cancel any
    /// in-flight code-index reindex, then stop the code index watcher and
    /// the parked projects' indexes.
    ///
    /// # Arguments
    ///
    /// * `session_processor` - the processor whose MCP servers are stopped
    ///   (the TUI passes the one it was started with).
    pub async fn stop_services_on_quit(&mut self, session_processor: &SessionProcessor) {
        self.stop_services_on_quit_within(session_processor, MCP_SHUTDOWN_TIMEOUT)
            .await;
    }

    /// [`App::stop_services_on_quit`], waiting at most `mcp_timeout` for the
    /// MCP servers to stop (tests pass a short bound).
    ///
    /// # Arguments
    ///
    /// * `session_processor` - the processor whose MCP servers are stopped.
    /// * `mcp_timeout` - the longest wait for the MCP shutdown.
    #[doc(hidden)]
    pub async fn stop_services_on_quit_within(
        &mut self,
        session_processor: &SessionProcessor,
        mcp_timeout: Duration,
    ) {
        // Stop what starts runs since the launch (FR-017) so no trigger or
        // scheduled run starts during teardown.
        if let Some(triggers) = self.trigger_poller.take() {
            triggers.stop();
        }
        // A run still going is not waited for: the next engine closes it as
        // interrupted.
        if let Some(engine) = self.job_engine_handle.take() {
            engine.stop();
        }
        drop(self.sandbox_janitor.take());
        // A download that is going on is not waited for.
        if let Some(refresh) = self.price_refresh.take() {
            refresh.abort();
        }
        // No window stays shared once the app is gone.
        codemason_agent::desk::desk().stop_all().await;
        // Dropping a job aborts it (`Drop for SwarmAutoComplete`); doing it
        // here rather than when the App drops also covers a platform whose
        // process ends without dropping the App (macOS `terminate:`).
        drop(self.session.swarm_autocomplete.take());
        for index in 0..self.background.len() {
            if let Some(view) = self.background.view_mut(index) {
                drop(view.swarm_autocomplete.take());
            }
        }
        // Without this the MCP child outlives codemason as an orphan, keeps
        // the stdio pipe open and prints its own teardown errors after
        // codemason exits; `McpClient::drop` repeats the kill if this is cut
        // short.
        if tokio::time::timeout(mcp_timeout, session_processor.shutdown_mcp())
            .await
            .is_err()
        {
            tracing::warn!(
                ?mcp_timeout,
                "MCP servers did not stop in time (a tool call holds the client); exiting anyway"
            );
        }
        // Cancel an in-flight reindex BEFORE stopping the watcher, so a
        // detached CPU-bound reindex thread stops between chunks instead of
        // running for the whole teardown (exit 200%-CPU fix).
        if let Some(ref index) = self.code_index {
            index.request_stop();
        }
        // The watch session's Drop stops the watcher.
        drop(self.code_index_watch_session.take());
        if let Some(ref index) = self.code_index {
            super::project_services::empty_index_log(index);
        }
        // ...and the parked indexes of other open projects (MULTISESSION M8).
        self.stop_project_services();
        // Detach the fallback reindex thread rather than join it: it observes
        // the stop request above, and a join could hang the exit.
        drop(self.code_index_fallback_thread.take());
    }
}
