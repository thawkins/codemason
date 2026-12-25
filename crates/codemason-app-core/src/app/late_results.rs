//! Delivery of results that arrive after the person may have selected another
//! session, or closed the one that asked.
//!
//! A job records the id of the session that started it and hands its outcome
//! to [`App::report_to_origin`], which never falls back to the selected
//! session: an open session gets the text in its transcript; a closed one
//! gets it in the log and as a stored notice, shown when it is opened again.
//! Work that needs the session's own state uses [`App::with_open_session`],
//! the swap that parked sessions' events use (`sessions.rs`).

use codemason_storage::SessionKind;

use crate::app::helpers::summarise_error;
use crate::app::state::{App, LogLevel};

/// The log level of a report: the marker it carries says how it ended.
fn report_level(text: &str) -> LogLevel {
    if text.contains("[err]") || text.contains("[warn]") {
        LogLevel::Warn
    } else {
        LogLevel::Info
    }
}

impl App {
    /// Run `f` with the open session `id` as the current one.
    ///
    /// For a parked session, the status line, the `/` and `@` menus and
    /// `cwd_path` that `f` leaves behind are the parked session's and are
    /// dropped, so a caller that wants a status line sets it afterwards. The
    /// selected session is put back by its id, because `f` may select or
    /// close sessions and so move it. The project's services are not
    /// switched. If `f` deletes the selected session, the one `f` left
    /// current stays selected.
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
        if self.is_current_session(id) {
            return Some(f(self));
        }
        let index = self.background.position(id)?;
        let selected = self.session.session_id.clone();
        let nested = self.in_background_swap;
        let saved = self.enter_background(index);
        let result = f(self);
        self.in_background_swap = nested;
        if self.session.session_id != selected {
            let Some(index) = self
                .background
                .iter()
                .position(|view| view.session_id == selected)
            else {
                self.cwd_path = saved.cwd_path;
                self.after_focus_change();
                return Some(result);
            };
            self.swap_with_background(index);
        }
        self.restore_focused_ui(saved);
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
    pub(crate) fn report_to_session(&mut self, id: &str, text: &str) {
        let parked = !self.is_current_session(id);
        let shown = self.with_open_session(id, |app| {
            app.on_report_block(text);
            app.session.unread |= parked;
        });
        if shown.is_none() {
            self.report_to_closed_session(id, text, text.trim().to_string());
        } else if parked {
            self.sidebar.dirty = true;
            if let Err(e) = self.storage.set_session_unread(id, true) {
                tracing::warn!(error = %e, session_id = %id, "could not mark session unread");
            }
        }
    }

    /// [`Self::report_to_session`] for the session that started a job, or the
    /// log when the job started while no session had an id.
    ///
    /// # Arguments
    ///
    /// * `origin` - the id recorded when the job started.
    /// * `text` - the report.
    pub(crate) fn report_to_origin(&mut self, origin: Option<&str>, text: &str) {
        match origin {
            Some(id) => self.report_to_session(id, text),
            None => self.push_log_no_agent(report_level(text), text.trim().to_string()),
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
        if self
            .with_open_session(&id, |app| app.append_assistant_text(text))
            .is_none()
        {
            self.report_to_session(&id, text);
        }
    }

    /// Report the error that ended a turn of a session that is not open.
    ///
    /// Only for a session a person works in: the sessions of sub-agents,
    /// teammates, workflows and scheduled runs are normally not open, and
    /// their failure is reported by what started them.
    pub(super) fn report_closed_session_error(&mut self, id: &str, error: &str) {
        match self.storage.session_kind(id) {
            Ok(Some(SessionKind::Interactive) | None) | Err(_) => {}
            Ok(Some(
                SessionKind::Subagent
                | SessionKind::Teammate
                | SessionKind::Skill
                | SessionKind::ScheduledRun
                | SessionKind::Cron
                | SessionKind::Workflow,
            )) => return,
        }
        // As for an open session: a summary to read, the full text in the log.
        let summary = format!("[warn] {}", summarise_error(error));
        self.report_to_closed_session(id, &summary, format!("agent error: {error}"));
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
    /// for it that nobody can ever read.
    fn report_to_closed_session(&mut self, id: &str, shown: &str, logged: String) {
        self.push_log_for(report_level(shown), logged, None, Some(id.to_string()));
        let stored = match self.storage.get_session(id) {
            Ok(Some(_)) => self.storage.add_session_notice(id, shown.trim()),
            Ok(None) => return,
            Err(e) => Err(e),
        };
        if let Err(e) = stored {
            self.push_log_for(
                LogLevel::Warn,
                format!("could not keep a report for its closed session: {e}"),
                None,
                Some(id.to_string()),
            );
        }
    }

    /// Why a `/github login` is refused now, or `None` when it may start: one
    /// that is running keeps its code, and a second would leave two tasks
    /// waiting for different codes.
    pub(super) fn github_login_refusal(&self) -> Option<String> {
        let login = self
            .github_login
            .as_ref()
            .filter(|login| std::time::Instant::now() < login.expires_at)?;
        Some(format!(
            "From: /github login\n[warn] A GitHub login is already running. Enter the code {} at \
             {}, or try again when that login has ended.",
            login.user_code, login.verification_uri
        ))
    }
}
