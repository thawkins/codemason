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
        whole("automation", App),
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
        whole("cron", App),
        whole("db", App),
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
        whole("goal", Session),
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
                ("approve", Session),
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
    /// Show or hide the panel that this action of a key toggles.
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
    /// The main window shows something new for the person who asked: another
    /// session, a panel or a question.
    Shown,
    /// It was done, and there is nothing to look at: the session of the window
    /// was closed, or a panel was hidden.
    Done,
    /// Nothing was changed. What there is to say about it is in the window that
    /// asked.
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
#[derive(Debug, Clone)]
struct StatusLine {
    text: String,
    set_at: Option<Instant>,
    snapshot: String,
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
    /// no session is entered.
    ///
    /// A command is run for the session of the window: that one is selected
    /// first, so a new session gets its model, agent and folder. When the
    /// command then selects no other session, or opens no panel and changes
    /// nothing, the session that was selected before is selected again.
    ///
    /// # Arguments
    ///
    /// * `request` - one of [`Self::take_main_requests`].
    ///
    /// # Returns
    ///
    /// Whether the main window has something to show, or nothing was changed.
    pub async fn run_main_request(&mut self, request: MainRequest) -> MainOutcome {
        let is_about_session = request.is_about_session();
        let MainRequest {
            session,
            place,
            action,
        } = request;
        let previous = self.session.session_id.clone();
        let status = self.status_line();
        let transcript_request = self.transcript_request;
        // Being selected for a command is not being read.
        let marks = [Some(session.clone()), previous.clone()].map(|id| {
            let view = self.open_view(id.as_deref()?)?;
            Some((id?, view.unread, view.errored))
        });
        if is_about_session {
            // One that was closed since must not be opened again by it.
            if !self.is_open_session(&session) {
                tracing::debug!(%session, "the session of a request is closed");
                return MainOutcome::Unchanged;
            }
            if let Err(e) = self.focus_session(&session) {
                tracing::warn!(error = %e, %session, "could not select the session of a window");
                return MainOutcome::Unchanged;
            }
        }

        let panels = self.main_panels();
        let found = self.status.clone();
        self.run_main_action(action).await;
        let message = (self.status != found).then(|| self.status_line());

        let now = self.main_panels();
        let opened = self.is_workflow_tab_wanted()
            || self.frontend_action.is_some()
            || panels.iter().zip(now).any(|(before, now)| now && !before);
        let selects = place == CommandPlace::Selects;
        let shown = opened || (selects && self.session.session_id != previous);
        let stayed = is_about_session && self.is_current_session(&session);
        let outcome = match (stayed && selects, shown) {
            // The session of the window is no answer to what was asked.
            (true, _) if !opened => MainOutcome::Unchanged,
            (_, true) => MainOutcome::Shown,
            _ if panels != now || !self.is_open_session(&session) => MainOutcome::Done,
            _ => MainOutcome::Unchanged,
        };

        let unchanged = outcome == MainOutcome::Unchanged;
        let goes_back = stayed && (selects || unchanged) && previous.as_ref() != Some(&session);
        if goes_back
            && let Some(previous) = &previous
            && let Err(e) = self.focus_session(previous)
        {
            tracing::warn!(error = %e, session = %previous, "could not select it again");
        }
        if unchanged {
            // `/session switch` to the session of the window itself makes one.
            self.transcript_request = transcript_request;
        }
        if unchanged && self.has_session_window(&session) {
            if let Some(message) = message {
                self.with_open_session(&session, |app| app.set_status_line(message));
            }
            self.set_status_line(status);
        } else if goes_back {
            self.set_status_line(status);
        }
        for (id, unread, errored) in marks.into_iter().flatten() {
            self.keep_marks(&id, unread, errored);
        }
        outcome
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
                if !Box::pin(self.run_action(&id)).await {
                    self.frontend_action = Some(id);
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

    /// Ask the main window to toggle a panel; as [`Self::ask_for_command`].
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

    /// Whether the main window has yet to do something for the current session.
    pub(super) fn waits_for_main_window(&self) -> bool {
        self.main_requests
            .iter()
            .any(|request| self.is_current_session(&request.session))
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

    /// What of the main window a request can open or hide, besides what the
    /// frontend is asked for.
    fn main_panels(&self) -> [bool; 9] {
        [
            self.show_log,
            self.show_tasks_panel,
            self.show_memory,
            self.show_context_panel,
            self.show_autofix_panel,
            self.sidebar.visible,
            self.sidebar.focused,
            self.palette.is_some(),
            self.row_action_confirm_open(),
        ]
    }

    fn status_line(&self) -> StatusLine {
        StatusLine {
            text: self.status.clone(),
            set_at: self.status_set_at,
            snapshot: self.status_snapshot.clone(),
        }
    }

    fn set_status_line(&mut self, line: StatusLine) {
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
