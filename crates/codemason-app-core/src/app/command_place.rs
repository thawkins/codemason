//! In which window a command shows its result.
//!
//! A session window has no session list and no panels. What selects another
//! session or opens a panel there becomes a [`MainRequest`], which the main
//! window carries out once the window's session is left; everything else runs
//! at once in the window ([`CommandPlace`]). In the main window nothing is
//! asked and everything runs as it always did.
//!
//! [`PLACED_COMMANDS`] names every command. A test compares it with
//! `SLASH_COMMANDS` and with the arms of `/session` and `/workflow`, so that a
//! new one cannot be added without deciding its place. The places of the
//! keyboard and palette actions are in [`crate::shortcuts::action_place`].
//!
//! Dependencies: the session windows ([`super::session_windows`]), whose swap
//! says whether a window's session is current.

use std::time::Instant;

use super::App;
use super::session_view::SessionView;
use crate::input::InputAction;
use crate::sessions_sidebar_state::{self, SessionKey};
use crate::shortcuts::{action, action_place};

/// Where a command or an action shows its result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandPlace {
    /// In the window it was given in: it works on that session or its project.
    Session,
    /// In the main window, which shows another session afterwards.
    Selects,
    /// In the main window, which shows a panel or a workflow of the session.
    Panel,
    /// Everywhere: it changes the whole app, and reports where it was given.
    App,
}

/// A slash command and its place.
#[derive(Debug, Clone, Copy)]
pub struct PlacedCommand {
    /// The trigger, without the `/`.
    pub name: &'static str,
    /// The place of the command. With [`Self::subcommands`] only that of the
    /// command alone.
    pub place: CommandPlace,
    /// The places of its subcommands, when they differ. One that is not listed
    /// is [`CommandPlace::Session`].
    pub subcommands: Option<&'static [(&'static str, CommandPlace)]>,
}

/// A command with one place, whatever follows it.
const fn whole(name: &'static str, place: CommandPlace) -> PlacedCommand {
    PlacedCommand {
        name,
        place,
        subcommands: None,
    }
}

/// A command whose place depends on what follows it; `alone` when nothing does.
const fn split(
    name: &'static str,
    alone: CommandPlace,
    subcommands: &'static [(&'static str, CommandPlace)],
) -> PlacedCommand {
    PlacedCommand {
        name,
        place: alone,
        subcommands: Some(subcommands),
    }
}

/// The place of every built-in command, its two aliases (`compress` and
/// `security-analyzer`) included. For `session` and `workflow` it lists every
/// subcommand.
#[doc(hidden)]
pub const PLACED_COMMANDS: &[PlacedCommand] = {
    use CommandPlace::{App, Panel, Selects, Session};
    &[
        whole("about", App),
        whole("agent", Session),
        whole("agents", Session),
        whole("alog", App),
        whole("autofix", Session),
        whole("autopilot", Session),
        whole("backend", App),
        whole("bash", Session),
        whole("bench", Session),
        whole("blueprints", Session),
        whole("browse_refresh", Session),
        whole("bug-report", Session),
        whole("cancel", Session),
        whole("clear", Session),
        whole("clip", Session),
        whole("codeindex", Session),
        whole("compact", Session),
        whole("compress", Session),
        whole("config", App),
        whole("connectors", App),
        whole("context", Session),
        whole("cost", Session),
        whole("db", App),
        // Its dialog comes up in the window it was given in.
        whole("desk", Session),
        whole("dirs", Session),
        whole("doctor", App),
        split(
            "drift",
            Session,
            &[("on", App), ("off", App), ("export", App)],
        ),
        whole("editlog", App),
        whole("editor", Session),
        whole("exit", App),
        whole("gcf", App),
        whole("github", App),
        whole("gitlab", App),
        whole("help", App),
        whole("history", Session),
        whole("i18n", App),
        whole("inbox", Session),
        split("init", Session, &[("config", App)]),
        whole("llmstats", Session),
        // `/log clear` clears files of the project and shows no panel.
        split("log", Panel, &[]),
        whole("loop", Session),
        whole("mcp", App),
        split("memory", Panel, &[("show", Panel)]),
        whole("mode", Session),
        whole("model", Session),
        whole("mouse", App),
        whole("name", Session),
        whole("new", Session),
        whole("osinfo", Session),
        whole("plan", Session),
        whole("plugins", App),
        split(
            "project",
            Session,
            &[("list", App), ("add", App), ("prune", App), ("remove", App)],
        ),
        whole("prompt", Session),
        whole("provider", App),
        whole("provider_reset", App),
        whole("queue", Session),
        whole("quit", App),
        whole("redo", Session),
        whole("reload", App),
        whole("research", Session),
        whole("resume", Session),
        split(
            "review",
            Session,
            &[("on", App), ("off", App), ("model", App)],
        ),
        whole("router", App),
        whole("sandboxes", App),
        whole("scheduled", App),
        whole("security", App),
        whole("security-analyzer", App),
        split(
            "session",
            Session,
            &[
                ("list", Session),
                ("rename", Session),
                ("pin", Session),
                ("archive", Selects),
                ("unarchive", Session),
                ("new", Selects),
                ("switch", Selects),
                ("close", Selects),
                ("unread", Session),
                ("fork", Selects),
                ("reset", Session),
                ("section", Session),
                ("delete", Selects),
            ],
        ),
        whole("skill", Session),
        whole("skills", Session),
        whole("spawn", Session),
        whole("spec", Session),
        whole("startup", Session),
        whole("stats", App),
        whole("status", App),
        whole("swarm", Session),
        whole("system", Session),
        split("task", Panel, &[]),
        whole("team", Session),
        whole("teams", Session),
        whole("template", Session),
        whole("theme", App),
        whole("thinking", Session),
        whole("thinking-display", App),
        whole("toolchain", Session),
        whole("tools", Session),
        // Its rules are kept per session.
        whole("triggers", Session),
        whole("undo", Session),
        whole("update", App),
        whole("verbosity", App),
        whole("webapi", App),
        whole("websearch", App),
        split(
            "workflow",
            Session,
            &[
                ("list", Session),
                ("show", Session),
                ("validate", Session),
                ("run", Panel),
                ("edit", Panel),
                ("new", Panel),
                ("runs", Session),
                ("status", Session),
                ("view", Panel),
                ("answer", Panel),
                ("approve", Session),
                ("decline", Session),
                ("reject", Session),
                ("cancel", Session),
                ("resume", Session),
                ("help", Session),
                ("--help", Session),
                ("-h", Session),
            ],
        ),
        whole("yolo", App),
    ]
};

/// What the main window is to do.
#[derive(Debug)]
enum MainAction {
    /// Run this slash command for the session of the window.
    Command(String),
    /// Run the catalog action with this id.
    Action(String),
    /// Show the panel that this action of a key toggles.
    Panel(InputAction),
    /// Do what this key of the session list does.
    SessionKey(SessionKey),
    /// Select the session with this id.
    Select(String),
}

/// What a session window has asked the main window to do. Taken with
/// [`App::take_main_requests`] and carried out with [`App::run_main_request`].
#[derive(Debug)]
pub struct MainRequest {
    /// The session whose window asked.
    session: String,
    place: CommandPlace,
    action: MainAction,
}

impl MainRequest {
    /// Whether the main window has to select the session of the window first. A
    /// command that selects is about that session too (`/session close`); a key
    /// or a choice that selects is about the main window.
    fn is_about_session(&self) -> bool {
        self.place == CommandPlace::Panel || matches!(self.action, MainAction::Command(_))
    }
}

/// What came of a [`MainRequest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainOutcome {
    /// The main window shows what was asked for: another session, a panel or a
    /// question. It may have shown it before, unseen by the person who asked.
    Shown,
    /// It was done, and there is nothing to look at: the session of the window
    /// was closed.
    Done,
    /// The main window is as it was. What there is to say, such as why nothing
    /// was done, is in the window that asked, or in the transcript of its
    /// session when that window is closed.
    Unchanged,
}

/// The prompt of a session, put aside while a command runs that would clear it.
#[derive(Debug)]
pub(super) struct Draft {
    session: Option<String>,
    input: String,
    cursor: usize,
    anchor: Option<usize>,
}

/// The status line, and when it goes back to "ready".
#[derive(Debug, Clone, Default)]
pub(super) struct StatusLine {
    text: String,
    set_at: Option<Instant>,
    snapshot: String,
}

impl StatusLine {
    /// `text`, until something else takes its place.
    pub(super) fn lasting(text: String) -> Self {
        Self {
            text,
            ..Self::default()
        }
    }
}

impl App {
    /// In which window a slash command shows its result.
    ///
    /// User and plugin commands go before the built-in ones, and are
    /// [`CommandPlace::Session`], as skills and everything that is no slash
    /// command are.
    ///
    /// # Arguments
    ///
    /// * `line` - the command as typed, with its arguments.
    ///
    /// # Returns
    ///
    /// Its place in the project of the current session.
    #[must_use]
    pub fn command_place(&self, line: &str) -> CommandPlace {
        // Taken apart as `execute_slash_command_inner` does.
        let line = line.strip_prefix('/').unwrap_or(line).trim();
        let mut words = line.split_whitespace();
        let name = words.next().unwrap_or_default();
        if self.user_commands.iter().any(|c| c.name == name)
            || self.plugin_commands.iter().any(|c| c.trigger == name)
        {
            return CommandPlace::Session;
        }
        let Some(command) = PLACED_COMMANDS.iter().find(|c| c.name == name) else {
            return CommandPlace::Session;
        };
        match (command.subcommands, words.next()) {
            (None, _) | (Some(_), None) => command.place,
            (Some(subcommands), Some(word)) => subcommands
                .iter()
                .find(|(sub, _)| sub.eq_ignore_ascii_case(word))
                .map_or(CommandPlace::Session, |(_, place)| *place),
        }
    }

    /// What the windows have asked the main one to do, once and in order.
    ///
    /// # Returns
    ///
    /// The requests, each for [`Self::run_main_request`].
    #[must_use]
    pub fn take_main_requests(&mut self) -> Vec<MainRequest> {
        std::mem::take(&mut self.main_requests)
    }

    /// Do in the main window what a session window has asked for. Call it when
    /// no session is entered: otherwise nothing is done or changed, because the
    /// current session is not the selected one, and the request is lost.
    ///
    /// A command is run for the session of the window: that one is selected
    /// first, so a new session gets its model, agent and folder. Unless the
    /// command then selects another session or opens a panel, the main window
    /// goes back to what it showed, with its menus and the order of the parked
    /// sessions.
    ///
    /// # Arguments
    ///
    /// * `request` - one of [`Self::take_main_requests`].
    ///
    /// # Returns
    ///
    /// Whether the main window has something to show, or nothing was changed.
    pub async fn run_main_request(&mut self, request: MainRequest) -> MainOutcome {
        if self.is_swapped_in() {
            tracing::warn!(
                session = %request.session,
                "a request for the main window is dropped: a session is entered"
            );
            return MainOutcome::Unchanged;
        }
        let is_about_session = request.is_about_session();
        let MainRequest {
            session,
            place,
            action,
        } = request;
        // One that was closed since must not be opened again by it.
        if is_about_session && !self.is_open_session(&session) {
            tracing::debug!(%session, "the session of a request is closed");
            return MainOutcome::Unchanged;
        }
        // No id until it is stored.
        let previous = self.session.session_id.clone();
        let order: Vec<Option<String>> = std::iter::once(&self.session)
            .chain(self.background.iter())
            .map(|view| view.session_id.clone())
            .collect();
        let transcript_request = self.transcript_request;
        let code_index_busy = self.code_index_busy;
        let menus = (
            self.slash_menu.clone(),
            self.file_menu.clone(),
            self.context_menu.clone(),
            self.text_selection.clone(),
            self.scrollbar_drag,
        );
        // Being selected for a command is not being read.
        let marks = [Some(session.clone()), previous.clone()].map(|id| {
            let view = self.open_view(id.as_deref()?)?;
            Some((id?, view.unread, view.errored))
        });
        // Empty, so that whatever is there afterwards is what the action says.
        let status = self.status_line();
        self.set_status_line(StatusLine::default());

        self.main_outcome = Some(MainOutcome::Unchanged);
        if is_about_session {
            self.select_open_view(Some(&session));
        }
        self.run_main_action(action).await;
        let outcome = self.main_outcome.take().unwrap_or(MainOutcome::Unchanged);

        // The session of the window is no answer to a command that selects.
        let stayed = is_about_session && self.is_current_session(&session);
        if outcome == MainOutcome::Unchanged || (stayed && place == CommandPlace::Selects) {
            self.select_open_view(previous.as_deref());
        }
        let is_left = self.session.session_id != previous;
        if !is_left {
            // Selecting the session of the window and going back has cleared it.
            self.code_index_busy = code_index_busy;
        }
        if is_left {
            self.leave_previous_view(previous.as_deref());
        } else if is_about_session
            && (outcome != MainOutcome::Shown || place == CommandPlace::Selects)
        {
            // Not after a panel was opened: that can have ended a selection in
            // the panel whose place it took.
            (
                self.slash_menu,
                self.file_menu,
                self.context_menu,
                self.text_selection,
                self.scrollbar_drag,
            ) = menus;
        }
        self.background.sort_as(&order);
        self.persist_open_sessions();

        let message = Some(self.status_line()).filter(|line| !line.text.is_empty());
        self.set_status_line(status);
        match (outcome, message) {
            (MainOutcome::Unchanged, message) => {
                self.transcript_request = transcript_request;
                if let Some(message) = message {
                    self.tell_session(&session, message);
                }
            }
            (MainOutcome::Shown | MainOutcome::Done, Some(message)) => {
                self.set_status_line(message);
            }
            (MainOutcome::Shown | MainOutcome::Done, None) => {
                if is_left {
                    self.refresh_progress_status();
                }
            }
        }
        for (id, unread, errored) in marks.into_iter().flatten() {
            self.keep_marks(&id, unread, errored);
        }
        outcome
    }

    /// Say what the action of a [`MainRequest`] did; without one, nothing. An
    /// action that says nothing has changed nothing.
    ///
    /// # Arguments
    ///
    /// * `outcome` - what came of it.
    pub(crate) const fn note_main_outcome(&mut self, outcome: MainOutcome) {
        if self.runs_for_a_window() {
            self.main_outcome = Some(outcome);
        }
    }

    /// Whether what runs now was asked for in the window of a session.
    pub(super) const fn runs_for_a_window(&self) -> bool {
        self.main_outcome.is_some()
    }

    /// Whether a key or command that toggles a panel is to show it. One from
    /// the window of a session always does: who gives it there does not look at
    /// the panel.
    ///
    /// # Arguments
    ///
    /// * `is_shown` - whether the panel is shown now.
    pub(crate) const fn toggle_shows(&mut self, is_shown: bool) -> bool {
        self.note_main_outcome(MainOutcome::Shown);
        self.runs_for_a_window() || !is_shown
    }

    /// Make the open session `id` the selected one, and keep the view of the one
    /// that was, whatever it is worth, because it may be selected again. `None`
    /// is one that is not stored yet.
    fn select_open_view(&mut self, id: Option<&str>) {
        if self.session.session_id.as_deref() == id {
            return;
        }
        let index = self
            .background
            .iter()
            .position(|view| view.session_id.as_deref() == id);
        let Some(view) = index.and_then(|index| self.background.remove(index)) else {
            return;
        };
        let left = std::mem::replace(&mut self.session, view);
        self.note_dialog_sessions(Some(left.session_id.as_deref().unwrap_or_default()));
        self.background.insert_front(left);
        self.after_focus_change();
    }

    /// Park the session `id`, which the main window has left for another one, as
    /// every selection does. That drops a view that is not worth keeping.
    fn leave_previous_view(&mut self, id: Option<&str>) {
        let index = self
            .background
            .iter()
            .position(|view| view.session_id.as_deref() == id);
        if let Some(view) = index.and_then(|index| self.background.remove(index)) {
            self.park_session(view);
            self.release_unused_projects();
        }
    }

    /// Show `line` where the person who asked in the session `id` sees it: in
    /// its window, on the main window's status line when it is selected, else in
    /// its transcript.
    pub(super) fn tell_session(&mut self, id: &str, line: StatusLine) {
        if self.has_session_window(id) {
            self.with_open_session(id, |app| app.set_status_line(line));
        } else if self.is_current_session(id) {
            self.set_status_line(line);
        } else {
            self.report_to_session(id, &line.text);
        }
    }

    /// Carry out `action` with the right session selected.
    async fn run_main_action(&mut self, action: MainAction) {
        match action {
            MainAction::Command(line) => {
                // The person can have typed on since the command was given.
                let draft = self.take_draft();
                // It went into the history when it was given.
                self.suppress_next_history_entry = true;
                Box::pin(self.execute_slash_command(&line)).await;
                self.suppress_next_history_entry = false;
                self.return_draft(draft);
            }
            MainAction::Action(id) => {
                // Each of them opens something.
                self.note_main_outcome(MainOutcome::Shown);
                if !Box::pin(self.run_action(&id)).await {
                    self.ask_frontend(id);
                }
            }
            MainAction::Panel(toggle) => Box::pin(self.run_panel_toggle(toggle)).await,
            MainAction::SessionKey(key) => sessions_sidebar_state::run_session_key(self, key),
            MainAction::Select(id) => {
                if let Err(message) = self.switch_to_session(&id) {
                    self.status = message;
                }
            }
        }
    }

    /// Ask the main window to run the slash command `line`, when it was given in
    /// a session window and its result is shown in the main one.
    ///
    /// # Returns
    ///
    /// Whether it was asked; if not, the caller has to run the command.
    pub(super) fn ask_for_command(&mut self, line: &str) -> bool {
        if !self.ask_main(self.command_place(line), || {
            MainAction::Command(line.to_string())
        }) {
            return false;
        }
        // What running it does to the prompt it was typed in.
        self.add_to_history(line.to_string());
        self.session.input.clear();
        self.session.input_cursor = 0;
        self.slash_menu = None;
        true
    }

    /// Ask the main window to run the catalog action `id`; as
    /// [`Self::ask_for_command`]. One with a key press is asked for when that
    /// key is handled.
    pub(super) fn ask_for_action(&mut self, id: &str) -> bool {
        action(id).is_some_and(|action| action.key.is_none())
            && self.ask_main(action_place(id), || MainAction::Action(id.to_string()))
    }

    /// Ask the main window to show a panel; as [`Self::ask_for_command`].
    ///
    /// # Returns
    ///
    /// `Err` with `toggle` when it was not asked, or is no toggle of a panel.
    pub(super) fn ask_for_panel(&mut self, toggle: InputAction) -> Result<(), InputAction> {
        let is_panel = matches!(
            toggle,
            InputAction::ToggleLog
                | InputAction::ToggleTasksPanel
                | InputAction::ToggleMemory
                | InputAction::ToggleContextPanel
                | InputAction::ToggleAutofixPanel
        );
        if !is_panel || !self.in_session_window() {
            return Err(toggle);
        }
        self.ask_main(CommandPlace::Panel, || MainAction::Panel(toggle));
        Ok(())
    }

    /// Ask the main window to do what a key of the session list does; as
    /// [`Self::ask_for_command`].
    pub(crate) fn ask_for_session_key(&mut self, key: SessionKey) -> bool {
        self.ask_main(CommandPlace::Selects, || MainAction::SessionKey(key))
    }

    /// Ask the main window to select the session `id`; as
    /// [`Self::ask_for_command`].
    pub(crate) fn ask_for_selection(&mut self, id: &str) -> bool {
        self.ask_main(CommandPlace::Selects, || MainAction::Select(id.to_string()))
    }

    /// Note a request of the current session's window, if there is one and
    /// `place` is in the main window.
    fn ask_main(&mut self, place: CommandPlace, action: impl FnOnce() -> MainAction) -> bool {
        let is_in_main = match place {
            CommandPlace::Selects | CommandPlace::Panel => true,
            CommandPlace::Session | CommandPlace::App => false,
        };
        if !is_in_main || !self.in_session_window() {
            return false;
        }
        let Some(session) = self.session.session_id.clone() else {
            return false;
        };
        self.main_requests.push(MainRequest {
            session,
            place,
            action: action(),
        });
        true
    }

    /// Whether the main window has yet to do something for the session of `view`.
    pub(super) fn waits_for_main_window(&self, view: &SessionView) -> bool {
        self.main_requests
            .iter()
            .any(|request| view.session_id.as_ref() == Some(&request.session))
    }

    /// Put the prompt of the current session aside.
    pub(super) fn take_draft(&mut self) -> Draft {
        Draft {
            session: self.session.session_id.clone(),
            input: std::mem::take(&mut self.session.input),
            cursor: self.session.input_cursor,
            anchor: self.session.kb_select_anchor,
        }
    }

    /// Give a prompt back to its session, which need not be the current one any
    /// more. One of a closed session is dropped.
    pub(super) fn return_draft(&mut self, draft: Draft) {
        let view = match &draft.session {
            Some(id) => self.open_view_mut(id),
            None => Some(&mut self.session),
        };
        if let Some(view) = view {
            view.input = draft.input;
            view.input_cursor = draft.cursor;
            view.kb_select_anchor = draft.anchor;
        }
    }

    fn status_line(&self) -> StatusLine {
        StatusLine {
            text: self.status.clone(),
            set_at: self.status_set_at,
            snapshot: self.status_snapshot.clone(),
        }
    }

    pub(super) fn set_status_line(&mut self, line: StatusLine) {
        self.status = line.text;
        self.status_set_at = line.set_at;
        self.status_snapshot = line.snapshot;
    }

    /// Mark the session `id` unread or failed again, after it was selected only
    /// to run a command, unless a person sees it now.
    fn keep_marks(&mut self, id: &str, unread: bool, errored: bool) {
        if !(unread || errored) || self.is_being_read(id) || !self.is_open_session(id) {
            return;
        }
        if let Err(e) = self.set_session_unread_mark(id, true) {
            tracing::warn!(error = %e, session_id = %id, "could not mark session unread");
        }
        if let Some(view) = self.open_view_mut(id) {
            view.unread = unread;
            view.errored = errored;
        }
    }
}
