//! Delivery of results that arrive after the person may have selected another
//! session, or closed the one that asked.
//!
//! A job records the id of the session that started it and hands its outcome
//! to [`App::report_to_origin`], which never falls back to the selected
//! session: an open session gets the text in its transcript; a closed one
//! gets it in the log and as a stored notice, shown when it is opened again.
//! Work that needs the session's own state uses [`App::with_open_session`],
//! the swap that parked sessions' events use (`session_windows.rs`).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;

use codemason_storage::SessionKind;

use crate::app::helpers::summarise_error;
use crate::app::session_ops::recover_poisoned;
use crate::app::session_windows::Selection;
use crate::app::state::{App, DeviceFlowKind, LogLevel, ProviderSetupStep};

/// The log level of a report without one of its own: the marker it starts
/// with, after an optional `From: <command>` line, says how it ended.
fn report_level(text: &str) -> LogLevel {
    let text = text.trim_start();
    let body = match text.split_once('\n') {
        Some((first, rest)) if first.starts_with("From: ") => rest.trim_start(),
        _ => text,
    };
    if body.starts_with("[err]") || body.starts_with("[warn]") {
        LogLevel::Warn
    } else {
        LogLevel::Info
    }
}

/// Run `job` and put its result in `slot`, or `lost()` when it panics.
///
/// A worker that ended without a result would leave its command marked as
/// running, and every later one would be refused.
///
/// # Arguments
///
/// * `slot` - where the poll of the job looks for the result.
/// * `lost` - the result of a job that panicked.
/// * `job` - the work.
pub(super) fn deposit_result<T>(
    slot: &Mutex<Option<T>>,
    lost: impl FnOnce() -> T,
    job: impl FnOnce() -> T,
) {
    let result = catch_unwind(AssertUnwindSafe(job)).unwrap_or_else(|_| {
        tracing::warn!("a background job panicked");
        lost()
    });
    *recover_poisoned(slot.lock(), "job result") = Some(result);
}

impl App {
    /// Run `f` with the open session `id` as the current one.
    ///
    /// A session with a window shows the status line, the menus and the other
    /// window state that `f` leaves behind there. For a parked one they are
    /// dropped, so a caller that wants a status line sets it afterwards.
    ///
    /// `f` may select another session, but a result that arrives late for one
    /// that is parked or has a window does not change what a person has
    /// selected: the selected session, the menus and the services of its
    /// project are put back. `f` may also close or delete sessions, even the
    /// one it runs in. If it deletes the selected session, the one it left
    /// current is selected.
    ///
    /// When `id` is current already - the selected session without a window -
    /// there is nothing to put back: `f` just runs, and what it selects stays
    /// selected.
    ///
    /// # Arguments
    ///
    /// * `id` - full session id.
    /// * `f` - what to do in that session.
    ///
    /// # Returns
    ///
    /// What `f` returned, or `None`, without running it, when the session is
    /// closed.
    pub(crate) fn with_open_session<R>(
        &mut self,
        id: &str,
        f: impl FnOnce(&mut Self) -> R,
    ) -> Option<R> {
        if self.is_swapped_to(id) {
            return Some(f(self));
        }
        let swapped = self.swap_in(id)?;
        let result = f(self);
        self.swap_out(swapped, Selection::Keep);
        Some(result)
    }

    /// Put `text` in the transcript of the session `id`, as a message of its
    /// own; for a closed session, in the log and in its stored notices, which
    /// it shows when it is opened. A parked session is marked unread.
    ///
    /// # Arguments
    ///
    /// * `id` - full session id.
    /// * `text` - the report.
    ///
    /// # Returns
    ///
    /// Whether the session shows the text, now or when it is opened again;
    /// `false` when only the log has it.
    pub(crate) fn report_to_session(&mut self, id: &str, text: &str) -> bool {
        self.report_in_open_session(id, text)
            || self.report_to_closed_session(id, report_level(text), text, text.trim().to_string())
    }

    /// [`Self::report_to_session`] for the session that started a job, or the
    /// log when the job started while no session had an id.
    ///
    /// # Arguments
    ///
    /// * `origin` - the id recorded when the job started.
    /// * `text` - the report.
    ///
    /// # Returns
    ///
    /// As [`Self::report_to_session`].
    pub(crate) fn report_to_origin(&mut self, origin: Option<&str>, text: &str) -> bool {
        if let Some(id) = origin {
            return self.report_to_session(id, text);
        }
        self.push_log_no_agent(report_level(text), text.trim().to_string());
        false
    }

    /// [`Self::report_to_origin`] for a job that also writes a log line. The
    /// log gets one line: `line` when the transcript has the report, else the
    /// report itself.
    ///
    /// # Arguments
    ///
    /// * `origin` - the id recorded when the job started.
    /// * `level` - the level of the log line.
    /// * `line` - the short log line.
    /// * `text` - the report.
    pub(crate) fn report_outcome(
        &mut self,
        origin: Option<&str>,
        level: LogLevel,
        line: String,
        text: &str,
    ) {
        match origin {
            Some(id) if self.report_in_open_session(id, text) => {
                self.push_log_no_agent(level, line);
            }
            Some(id) => {
                self.report_to_closed_session(id, level, text, text.trim().to_string());
            }
            None => self.push_log_no_agent(level, text.trim().to_string()),
        }
    }

    /// Show how far a background job is, or how it ended, on the status line of
    /// the window that started it; on the main window's when that session has
    /// none. In a window a final status expires, as that of a command.
    ///
    /// A `[wait]` line of the job in any other window goes, because nothing
    /// else would end it: the job may have been started in the main window
    /// before its session got one, or cancelled from another session.
    ///
    /// # Arguments
    ///
    /// * `origin` - the session recorded when the job started.
    /// * `job` - the word after `[wait]` in the job's status lines.
    /// * `show` - sets the status line, and its timer in the main window.
    pub(crate) fn show_job_status(
        &mut self,
        origin: Option<&str>,
        job: &str,
        show: impl FnOnce(&mut Self),
    ) {
        self.end_wait_lines(&format!("[wait] {job}:"));
        match origin.filter(|id| self.has_session_window(id) && self.is_open_session(id)) {
            Some(id) => {
                self.with_open_session(id, |app| {
                    show(app);
                    app.arm_status_expiry();
                });
            }
            None => show(self),
        }
    }

    /// Put `text` in the transcript of the session `id` and mark a parked one
    /// unread; `false`, with nothing done, when the session is closed.
    fn report_in_open_session(&mut self, id: &str, text: &str) -> bool {
        self.with_open_session(id, |app| {
            app.on_report_block(text);
            app.mark_parked_unread();
        })
        .is_some()
    }

    /// Whether nobody sees the current session: it is neither selected nor in
    /// a window. (`in_background_swap` says the same only for the innermost
    /// swap.)
    fn is_out_of_sight(&self) -> bool {
        self.session
            .session_id
            .as_deref()
            .is_some_and(|id| !self.is_on_screen(id))
    }

    /// Mark the current session unread when it is not on screen.
    fn mark_parked_unread(&mut self) {
        if !self.is_out_of_sight() {
            return;
        }
        self.session.unread = true;
        self.sidebar.dirty = true;
        if let Some(id) = self.session.session_id.as_deref()
            && let Err(e) = self.storage.set_session_unread(id, true)
        {
            tracing::warn!(error = %e, session_id = %id, "could not mark session unread");
        }
    }

    /// Say in the current session why something was not done: on the status
    /// line, and for a session that is not on screen, whose status line is
    /// dropped, in its transcript.
    ///
    /// # Arguments
    ///
    /// * `text` - the refusal.
    pub(super) fn refuse_in_session(&mut self, text: String) {
        if self.is_out_of_sight() {
            self.on_report_block(&text);
            self.mark_parked_unread();
        }
        self.status = text;
    }

    /// Take the line of a check that has ended off the status lines where it
    /// can be: the main window's, and that of the session's window. For a
    /// check whose session is not selected, or has a window: that one gets the
    /// outcome, and nothing else would replace the line.
    ///
    /// # Arguments
    ///
    /// * `id` - the session the check was for.
    /// * `checking` - the line that was shown when the check started.
    pub(super) fn end_check_status(&mut self, id: &str, checking: &str) {
        let end = |app: &mut Self| {
            if app.status == checking {
                app.status = crate::status_text::READY.to_string();
            }
        };
        end(self);
        if self.has_session_window(id) {
            self.with_open_session(id, end);
        }
    }

    /// Report what the background services found, in the session that was
    /// selected when they started. When no session had an id then, the
    /// selected one gets it: nobody can have asked for anything before.
    pub(super) fn report_startup(&mut self, text: &str) {
        let Some(id) = self.startup_session.clone() else {
            self.append_assistant_text(text);
            return;
        };
        let is_open = self.with_open_session(&id, |app| {
            app.append_assistant_text(text);
            app.mark_parked_unread();
        });
        if is_open.is_none() {
            self.report_to_session(&id, text);
        }
    }

    /// Report the error that ended a turn of a session that is not open.
    ///
    /// A session a person can open (that of an app job too) shows it
    /// later. Nobody opens the session of a scheduled run or a skill, so its
    /// error is only logged. The failure of a sub-agent, teammate or workflow is reported by
    /// what started it.
    pub(super) fn report_closed_session_error(&mut self, id: &str, error: &str) {
        let line = format!("agent error: {error}");
        match self.storage.session_kind(id) {
            Ok(Some(SessionKind::Interactive | SessionKind::Scheduled) | None) | Err(_) => {
                // As for an open session: a summary to read, the full text in
                // the log.
                let summary = format!("[warn] {}", summarise_error(error));
                self.report_to_closed_session(id, LogLevel::Warn, &summary, line);
            }
            Ok(Some(SessionKind::ScheduledRun | SessionKind::Skill)) => {
                self.push_log_for(LogLevel::Warn, line, None, Some(id.to_string()));
            }
            Ok(Some(SessionKind::Subagent | SessionKind::Teammate | SessionKind::Workflow)) => {}
        }
    }

    /// Log a notice for a session that is not open. It is not stored: most
    /// notices are progress, which is old when the session is opened.
    pub(super) fn log_closed_session_notice(&mut self, id: &str, message: &str) {
        let line = match crate::deck_progress::decode_deck_progress_event(message) {
            Some(deck) => format!("deck {}: {} {}", deck.name, deck.stage.label(), deck.detail),
            None => format!("agent notice: {message}"),
        };
        self.push_log_for(LogLevel::Info, line, None, Some(id.to_string()));
    }

    /// Log `logged`, and keep `shown` until the closed session `id` is opened.
    /// A deleted session gets the log line only: storage would keep a notice
    /// for it that nobody can ever read. Returns whether the notice is stored.
    fn report_to_closed_session(
        &mut self,
        id: &str,
        level: LogLevel,
        shown: &str,
        logged: String,
    ) -> bool {
        self.push_log_for(level, logged, None, Some(id.to_string()));
        let stored = match self.storage.get_session(id) {
            Ok(Some(_)) => self.storage.add_session_notice(id, shown.trim()),
            Ok(None) => return false,
            Err(e) => Err(e),
        };
        if let Err(e) = stored {
            self.push_log_for(
                LogLevel::Warn,
                format!("could not keep a report for its closed session: {e}"),
                None,
                Some(id.to_string()),
            );
            return false;
        }
        true
    }

    /// Answer a `/github login` while another one runs: show the dialog of
    /// the running login again, which Esc closes without ending the login. A
    /// second login would leave two tasks waiting for different codes.
    ///
    /// When another setup dialog is open, the code is given as text instead.
    ///
    /// # Returns
    ///
    /// `false`, with nothing done, when no login runs and one may start.
    pub(super) fn resume_github_login(&mut self) -> bool {
        let Some(login) = self
            .github_login
            .as_ref()
            .filter(|login| std::time::Instant::now() < login.expires_at)
        else {
            return false;
        };
        let (user_code, verification_uri) =
            (login.user_code.clone(), login.verification_uri.clone());
        if self.provider_setup.is_some() {
            self.append_assistant_text(&format!(
                "From: /github login\n[warn] A GitHub login is already running. Enter the code \
                 {user_code} at {verification_uri}, or try again when that login has ended."
            ));
        } else {
            self.provider_setup = Some(ProviderSetupStep::DeviceFlowPending {
                flow: DeviceFlowKind::GitHub,
                user_code,
                verification_uri,
                error: None,
            });
        }
        self.status = "GitHub login is already running".to_string();
        true
    }
}
