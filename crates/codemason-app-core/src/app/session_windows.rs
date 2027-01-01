//! Sessions with a window of their own, and the one way to make another
//! session than the selected one the current one.
//!
//! The [`App`] has one current session, [`App::session`]. At rest that is the
//! selected one, which the main window shows. Everything that acts for another
//! session swaps it in first and puts the selected one back afterwards:
//!
//! * the window of a session, while it draws or takes input
//!   ([`App::enter_session`], [`App::leave_session`]),
//! * the events and polls of an open session (`sessions.rs`),
//! * the results that arrive late (`late_results.rs`).
//!
//! With the session, the swap exchanges the state that each window has for
//! itself ([`WindowState`]), the folder, and what the `/` and `@` menus of the
//! project offer ([`ProjectMenus`]). That is done for every frame, so it only
//! moves values: what has to be read from the disk is read when the window
//! opens. The services of a project (code index, specs) are exchanged only
//! while a command runs (`project_services.rs`).
//!
//! What is on screen has a place of its own, not one in the token of the swap,
//! because swaps nest: a parked session's event can report to the selected
//! session, whose status line is then the main window's.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use codemason_agent::agent::AgentInfo;
use codemason_agent::agent::custom::CustomAgentDef;
use codemason_agent::plugin::PluginCommand;
use codemason_agent::skill::SkillRegistry;
use codemason_agent::user_command::UserCommand;

use super::app_dialog::DialogSessions;
use super::dialog_opener::{DialogOpener, ResearchAskers};
use super::session_view::{Attention, SessionView};
use super::state::{
    App, ContextMenuState, FileListing, FileMenuState, QUEUE_CLEAR_CONFIRM_NO,
    RunningPluginCommand, SlashMenuState, TextSelection,
};

/// Most files the `@` menu of a project offers.
const MAX_MENU_FILES: usize = 10_000;

/// The state of the `App` that each window has for itself.
#[derive(Debug)]
struct WindowState {
    status: String,
    status_set_at: Option<Instant>,
    status_snapshot: String,
    slash_menu: Option<SlashMenuState>,
    file_menu: Option<FileMenuState>,
    file_listing: Option<FileListing>,
    context_menu: Option<ContextMenuState>,
    context_menu_message: Option<String>,
    text_selection: Option<TextSelection>,
    queue_menu_open: bool,
    queue_menu_selected: usize,
    queue_show_open: bool,
    queue_show_selected: usize,
    queue_clear_confirm_open: bool,
    queue_clear_confirm_selected: usize,
    esc_stops_turn: bool,
    show_memory: bool,
    show_teams: bool,
}

impl WindowState {
    /// The state of a window in which nothing is open, showing `status`.
    fn new(status: String) -> Self {
        Self {
            status,
            status_set_at: None,
            status_snapshot: String::new(),
            slash_menu: None,
            file_menu: None,
            file_listing: None,
            context_menu: None,
            context_menu_message: None,
            text_selection: None,
            queue_menu_open: false,
            queue_menu_selected: 0,
            queue_show_open: false,
            queue_show_selected: 0,
            queue_clear_confirm_open: false,
            queue_clear_confirm_selected: QUEUE_CLEAR_CONFIRM_NO,
            esc_stops_turn: true,
            show_memory: false,
            show_teams: false,
        }
    }
}

/// The folder a window works in, as the `App` has it.
#[derive(Debug, Clone, Default)]
struct Place {
    cwd_path: PathBuf,
    cwd: String,
    git_branch: Option<String>,
}

impl Place {
    /// Reads where `directory` is. Starts git, so not while drawing.
    fn of(directory: &Path) -> Self {
        Self {
            cwd_path: directory.to_path_buf(),
            cwd: App::collapse_home_path(directory),
            git_branch: App::detect_git_branch(directory),
        }
    }
}

/// What the `/` and `@` menus offer in one folder.
///
/// Kept per folder and not per project root: two folders of one repository can
/// have different commands and plugins, and the paths of the `@` menu are
/// relative to the folder.
#[derive(Debug, Clone)]
struct ProjectMenus {
    skills: Option<SkillRegistry>,
    user_commands: Vec<UserCommand>,
    plugin_commands: Vec<PluginCommand>,
    running_plugin_commands: Vec<RunningPluginCommand>,
    agents: Vec<AgentInfo>,
    custom_agents: Vec<CustomAgentDef>,
    agent_diagnostics: Vec<String>,
    files: Option<Vec<PathBuf>>,
    files_directory: Option<PathBuf>,
    file_count: usize,
}

/// One session that has a window.
#[derive(Debug)]
struct SessionWindow {
    id: String,
    /// The session's title when the sidebar was last read.
    title: String,
    state: WindowState,
    place: Place,
}

/// What is on screen where the current session is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Screen {
    /// The main window: the current session is the selected one.
    Main,
    /// The window of the session with this id.
    Window(String),
    /// Nothing: the current session is parked and has no window.
    Hidden,
}

/// The main window's side while another session is current.
#[derive(Debug)]
struct MainSide {
    /// The session that is selected when the main window's side comes back.
    selected: Option<String>,
    /// The one that was selected when it was put aside.
    was_selected: Option<String>,
    /// The main window has to adapt to a change even if the selection is the
    /// same: the selected session got its window, or lost it.
    stale: bool,
    state: WindowState,
    place: Place,
    menus_of: PathBuf,
}

/// The windows of the sessions, and which one the `App` works for now.
#[derive(Debug)]
pub(super) struct SessionWindows {
    /// In the order in which they were opened.
    windows: Vec<SessionWindow>,
    /// The session whose window has the keyboard.
    focused: Option<String>,
    pub(super) screen: Screen,
    /// `Some` while another session than the selected one, or the window of
    /// the selected one, is current.
    main: Option<MainSide>,
    /// The folder whose menus are in the `App` fields.
    menus_of: PathBuf,
    /// The menus of the other folders that are needed.
    menus: HashMap<PathBuf, ProjectMenus>,
    /// The project whose services are loaded, while a command of another
    /// project than the main window's runs.
    pub(super) lent_project: Option<PathBuf>,
    /// Where a dialog was opened, until the frontend takes it.
    pub(super) dialog_opener: Option<DialogOpener>,
    /// For which session each open dialog is.
    pub(super) dialog_sessions: DialogSessions,
    /// Whether the frontend shows a dialog that the App does not know.
    pub(super) has_frontend_dialog: bool,
    /// Who has asked for the research files that are being read.
    pub(super) research_askers: ResearchAskers,
}

impl SessionWindows {
    /// No windows; the menus of `directory` are loaded.
    pub(super) fn new(directory: PathBuf) -> Self {
        Self {
            windows: Vec::new(),
            focused: None,
            screen: Screen::Main,
            main: None,
            menus_of: directory,
            menus: HashMap::new(),
            lent_project: None,
            dialog_opener: None,
            dialog_sessions: DialogSessions::default(),
            has_frontend_dialog: false,
            research_askers: ResearchAskers::default(),
        }
    }

    /// Whether no session has a window.
    pub(super) const fn is_empty(&self) -> bool {
        self.windows.is_empty()
    }

    fn window(&self, id: &str) -> Option<&SessionWindow> {
        self.windows.iter().find(|window| window.id == id)
    }

    fn window_mut(&mut self, id: &str) -> Option<&mut SessionWindow> {
        self.windows.iter_mut().find(|window| window.id == id)
    }

    /// Whether the menus of `directory` will be shown again.
    fn needs_menus_of(&self, directory: &Path) -> bool {
        self.windows
            .iter()
            .any(|window| window.place.cwd_path == directory)
            || self
                .main
                .as_ref()
                .is_some_and(|main| main.menus_of == directory)
    }

    /// Drops the menus that no window needs any more.
    fn drop_unused_menus(&mut self) {
        let mut menus = std::mem::take(&mut self.menus);
        menus.retain(|directory, _| self.needs_menus_of(directory));
        self.menus = menus;
    }
}

/// Whether what ran in a session may have changed which one is selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Selection {
    /// Put the selected session back, whatever was selected meanwhile.
    Keep,
    /// A session that was selected meanwhile stays selected.
    Follow,
}

/// What was current before a session was swapped in.
#[derive(Debug)]
enum Left {
    Main,
    Window(String),
    /// A parked session has nowhere else to keep its state.
    Hidden(Box<(WindowState, Place)>),
}

/// A session that is swapped in. Give it back to `App::swap_out`.
#[must_use]
#[derive(Debug)]
pub(super) struct SwappedIn {
    entered: String,
    previous: Option<String>,
    left: Left,
    /// Whether a dialog was open that exists once in the App.
    had_dialog: bool,
}

/// Proof that a window's session is current. Give it back to
/// [`App::leave_session`].
#[must_use]
#[derive(Debug)]
pub struct EnteredSession(SwappedIn);

impl App {
    /// Give the open session `id` a window of its own.
    ///
    /// Reads what its prompt will offer (skills, commands, agents, files) and
    /// its git branch, so that drawing and typing in the window read nothing.
    /// Does nothing when it has a window. The window of the GUI is opened by
    /// `Shell::tear_off_session`, which calls this.
    ///
    /// # Arguments
    ///
    /// * `id` - full session id.
    ///
    /// # Errors
    ///
    /// Returns a message when the session is not open.
    pub fn open_session_window(&mut self, id: &str) -> Result<(), String> {
        let Some(view) = self.open_view(id) else {
            return Err(format!("session is not open: {id}"));
        };
        if self.has_session_window(id) {
            return Ok(());
        }
        let status = Self::progress_status(view);
        let directory = if view.directory.as_os_str().is_empty() {
            self.main_directory().to_path_buf()
        } else {
            view.directory.clone()
        };
        let place = Place::of(&directory);
        self.session_windows.windows.push(SessionWindow {
            id: id.to_string(),
            title: self.session_title(id),
            state: WindowState::new(status),
            place,
        });
        self.fill_window_menus(&directory, false);
        self.restart_answer_delays(id);
        self.selected_window_changed(id);
        Ok(())
    }

    /// Take the window of the session `id` away. The session stays open, with
    /// its draft, attachments and queue. The view of a sub-agent that has
    /// finished is closed, as when the person moves away from it.
    ///
    /// # Arguments
    ///
    /// * `id` - full session id; one without a window is ignored.
    pub fn close_session_window(&mut self, id: &str) {
        if !self.has_session_window(id) {
            return;
        }
        self.forget_session_window(id);
        self.restart_answer_delays(id);
        if self.is_finished_subagent_session(id) {
            self.finished_subagent_views.push(id.to_string());
            if self.session_windows.main.is_none() {
                self.close_finished_subagent_views();
            }
        }
        self.selected_window_changed(id);
    }

    /// Count the answer delays of the session `id` from when its questions are drawn
    /// next, which is in another window.
    fn restart_answer_delays(&mut self, id: &str) {
        if let Some(view) = self.open_view_mut(id) {
            view.permission_front = None;
            for question in &mut view.questions {
                question.shown_at = None;
            }
        }
    }

    /// Drop the window of `id` and what was kept for it only.
    pub(super) fn forget_session_window(&mut self, id: &str) {
        let windows = &mut self.session_windows;
        windows.windows.retain(|window| window.id != id);
        if windows.focused.as_deref() == Some(id) {
            windows.focused = None;
        }
        windows.drop_unused_menus();
    }

    /// Drop the windows whose session is not open any more. Nothing would
    /// clear their timers, and they would keep the menus of their folder.
    pub(super) fn drop_closed_windows(&mut self) {
        let closed: Vec<String> = self
            .session_windows
            .windows
            .iter()
            .filter(|window| !self.is_open_session(&window.id))
            .map(|window| window.id.clone())
            .collect();
        for id in closed {
            self.forget_session_window(&id);
        }
    }

    /// Set the status lines that begin with `wait` to "ready", in every window.
    pub(crate) fn end_wait_lines(&mut self, wait: &str) {
        self.clear_resolved_status(wait);
        let main = self.session_windows.main.as_mut();
        let windows = self.session_windows.windows.iter_mut();
        for state in windows
            .map(|window| &mut window.state)
            .chain(main.map(|main| &mut main.state))
        {
            if state.status.starts_with(wait) {
                state.status = crate::status_text::READY.to_string();
            }
        }
    }

    /// Whether the session `id` has a window of its own.
    ///
    /// # Arguments
    ///
    /// * `id` - full session id.
    #[must_use]
    pub fn has_session_window(&self, id: &str) -> bool {
        self.session_windows.window(id).is_some()
    }

    /// The sessions that have a window.
    ///
    /// # Returns
    ///
    /// Their ids in the order in which the windows were opened. Closed and
    /// deleted sessions are left out.
    #[must_use]
    pub fn session_windows(&self) -> Vec<String> {
        self.session_windows
            .windows
            .iter()
            .filter(|window| self.is_open_session(&window.id))
            .map(|window| window.id.clone())
            .collect()
    }

    /// Make the session of a window the current one, with the state of that
    /// window, until [`Self::leave_session`]. Cheap enough for every frame.
    ///
    /// # Arguments
    ///
    /// * `id` - full session id.
    ///
    /// # Returns
    ///
    /// `None`, with nothing done, when the session has no window, or another
    /// one is entered already.
    pub fn enter_session(&mut self, id: &str) -> Option<EnteredSession> {
        if self.session_windows.main.is_some() || !self.has_session_window(id) {
            return None;
        }
        self.swap_in(id).map(EnteredSession)
    }

    /// Put the main window's side back after [`Self::enter_session`].
    ///
    /// The selected session is found by its id, because sessions may have been
    /// opened and closed meanwhile. One that was selected meanwhile stays
    /// selected, and the project's services follow it.
    ///
    /// # Arguments
    ///
    /// * `entered` - what [`Self::enter_session`] returned.
    pub fn leave_session(&mut self, entered: EnteredSession) {
        self.swap_out(entered.0, Selection::Follow);
    }

    /// Do `act` while the session of a window is entered, and leave it again: it
    /// cannot stay the current one by mistake.
    ///
    /// # Arguments
    ///
    /// * `id` - full session id.
    /// * `act` - what to do.
    ///
    /// # Returns
    ///
    /// What `act` returned, or `None`, with nothing done, as for
    /// [`Self::enter_session`].
    pub fn with_entered_session<R>(
        &mut self,
        id: &str,
        act: impl FnOnce(&mut Self) -> R,
    ) -> Option<R> {
        let entered = self.enter_session(id)?;
        let result = act(self);
        self.leave_session(entered);
        Some(result)
    }

    /// Do `act` while the session whose next permission request comes from a workflow run
    /// is the current one, whether it is selected, has a window or is parked.
    ///
    /// # Arguments
    ///
    /// * `run_session` - the session of the run.
    /// * `act` - what to do.
    ///
    /// # Returns
    ///
    /// What `act` returned, or `None`, with nothing done, when no open session has such
    /// a request in front.
    pub fn with_session_asked_by_run<R>(
        &mut self,
        run_session: &str,
        act: impl FnOnce(&mut Self) -> R,
    ) -> Option<R> {
        let is_asked = |view: &&SessionView| {
            let front = view.permission_queue.front();
            front.is_some_and(|it| it.metadata["workflow_run_session"] == run_session)
        };
        if is_asked(&&self.session) {
            return Some(act(self));
        }
        let id = self.background.iter().find(is_asked)?.session_id.clone()?;
        let swapped = self.swap_in(&id)?;
        let result = act(self);
        self.swap_out(swapped, Selection::Keep);
        Some(result)
    }

    /// Note which session's window has the keyboard. A session counts as read
    /// when its window gets it, and while it has it.
    ///
    /// # Arguments
    ///
    /// * `id` - full session id; `None` for the main window.
    pub fn note_focused_window(&mut self, id: Option<&str>) {
        let id = id.filter(|id| self.has_session_window(id));
        if self.session_windows.focused.as_deref() == id {
            return;
        }
        self.session_windows.focused = id.map(str::to_string);
        let Some(id) = id else {
            return;
        };
        let Some(view) = self.open_view_mut(id) else {
            return;
        };
        let was_errored = std::mem::take(&mut view.errored);
        if (view.unread || was_errored)
            && let Err(e) = self.set_session_unread_mark(id, false)
        {
            tracing::warn!(error = %e, session_id = %id, "could not mark session read");
        }
    }

    /// The title of a session's window.
    ///
    /// # Arguments
    ///
    /// * `id` - full session id.
    ///
    /// # Returns
    ///
    /// `codemason - <name>`, with `(answer needed)` while the session waits
    /// for a person. The name is the one in the session list.
    #[must_use]
    pub fn session_window_title(&self, id: &str) -> String {
        // Not from the storage: this is asked for in every frame.
        let title = self
            .session_windows
            .window(id)
            .map_or("", |window| &window.title);
        let name = crate::sessions_sidebar_state::display_title(id, title);
        if self.waits_for_person(id) {
            format!("codemason - {name} (answer needed)")
        } else {
            format!("codemason - {name}")
        }
    }

    /// Whether something is asked in the window of the session `id`. More than
    /// [`Attention::Waiting`], which is about what stops its turn.
    fn waits_for_person(&self, id: &str) -> bool {
        let is_asked = self.open_view(id).is_some_and(|view| {
            view.attention() == Attention::Waiting
                || view.pending_rollback.is_some()
                || view.pending_forcecleanup.is_some()
        });
        let mut reviews = self.research_reviews.iter();
        is_asked || reviews.any(|review| review.session_id.as_deref() == Some(id))
    }

    /// Read the titles of the windows' sessions again: after one was changed
    /// here, and when the session list is read, for a change from elsewhere.
    pub(crate) fn refresh_window_titles(&mut self) {
        let mut windows = std::mem::take(&mut self.session_windows.windows);
        for window in &mut windows {
            window.title = self.session_title(&window.id);
        }
        self.session_windows.windows = windows;
    }

    /// The view of the open session `id`.
    pub(super) fn open_view(&self, id: &str) -> Option<&SessionView> {
        std::iter::once(&self.session)
            .chain(self.background.iter())
            .find(|view| view.session_id.as_deref() == Some(id))
    }

    /// The selected session's id, also while another session is current.
    pub(super) fn selected_session(&self) -> Option<&str> {
        self.session_windows
            .main
            .as_ref()
            .map_or(&self.session.session_id, |main| &main.selected)
            .as_deref()
    }

    /// Whether the current session is the selected one.
    pub(super) fn selected_is_current(&self) -> bool {
        self.session_windows
            .main
            .as_ref()
            .is_none_or(|main| main.selected == self.session.session_id)
    }

    /// Whether a person can see the session `id`: it is selected, or has a
    /// window.
    pub(super) fn is_on_screen(&self, id: &str) -> bool {
        self.selected_session() == Some(id) || self.has_session_window(id)
    }

    /// Whether what happens in the session `id` counts as seen: its window has
    /// the keyboard, or it is selected and has no window.
    pub(super) fn is_being_read(&self, id: &str) -> bool {
        if self.has_session_window(id) {
            self.session_windows.focused.as_deref() == Some(id)
        } else {
            self.selected_session() == Some(id)
        }
    }

    /// Whether a session is current for its window.
    pub(crate) fn in_session_window(&self) -> bool {
        matches!(self.session_windows.screen, Screen::Window(_))
    }

    /// Whether the main window's side is put aside.
    pub(super) fn is_swapped_in(&self) -> bool {
        self.session_windows.main.is_some()
    }

    /// The working directory of the main window, also while another session is
    /// current.
    pub(super) fn main_directory(&self) -> &Path {
        self.session_windows
            .main
            .as_ref()
            .map_or(&self.cwd_path, |main| &main.place.cwd_path)
    }

    /// Whether the session `id` is current, with its own screen.
    pub(super) fn is_swapped_to(&self, id: &str) -> bool {
        self.is_current_session(id) && self.screen_of(id) == self.session_windows.screen
    }

    /// Where the session `id` is shown.
    fn screen_of(&self, id: &str) -> Screen {
        if self.has_session_window(id) {
            Screen::Window(id.to_string())
        } else if self.selected_session() == Some(id) {
            Screen::Main
        } else {
            Screen::Hidden
        }
    }

    /// Make the open session `id` the current one, with the state of the
    /// window that shows it. A session that none shows keeps the status line
    /// it finds, for handlers that look at it; what it leaves there is
    /// dropped.
    ///
    /// The services stay the main window's: only `cwd_path` moves, so that
    /// lookups act on the session's own project (audit AC3-01..AC3-06).
    ///
    /// # Returns
    ///
    /// `None`, with nothing done, when the session is closed.
    pub(super) fn swap_in(&mut self, id: &str) -> Option<SwappedIn> {
        let index = if self.is_current_session(id) {
            None
        } else {
            Some(self.background.position(id)?)
        };
        let screen = self.screen_of(id);
        let hidden = (screen == Screen::Hidden).then(|| {
            let mut state = WindowState::new(self.status.clone());
            state.status_set_at = self.status_set_at;
            state.status_snapshot = self.status_snapshot.clone();
            state.show_memory = self.show_memory;
            state.show_teams = self.show_teams;
            let mut place = Place {
                cwd_path: self.cwd_path.clone(),
                cwd: self.cwd.clone(),
                git_branch: self.git_branch.clone(),
            };
            let view = index.and_then(|index| self.background.iter().nth(index));
            if let Some(view) = view
                && !view.directory.as_os_str().is_empty()
            {
                place.cwd_path = view.directory.clone();
            }
            Box::new((state, place))
        });
        let previous = self.session.session_id.clone();
        self.note_dialog_sessions(previous.as_deref());
        let left = self.put_screen_aside();
        if let Some(index) = index {
            self.swap_with_background(index);
        }
        self.show_screen(screen, hidden);
        Some(SwappedIn {
            entered: id.to_string(),
            previous,
            left,
            had_dialog: self.has_app_dialog(),
        })
    }

    /// Undo [`Self::swap_in`].
    ///
    /// # Arguments
    ///
    /// * `swapped` - what it returned.
    /// * `selection` - what a selection that was made meanwhile is worth. When
    ///   the current session was closed there was none: closing selects any
    ///   other one.
    pub(super) fn swap_out(&mut self, swapped: SwappedIn, selection: Selection) {
        let SwappedIn {
            entered,
            previous,
            left,
            had_dialog,
        } = swapped;
        self.note_dialog_opener(had_dialog);
        let current = self.session.session_id.clone();
        self.note_dialog_sessions(current.as_deref());
        if selection == Selection::Follow
            && !self.is_current_session(&entered)
            && self.is_open_session(&entered)
            && let Some(main) = self.session_windows.main.as_mut()
        {
            main.selected = self.session.session_id.clone();
        }
        // A parked session's state is dropped here.
        drop(self.put_screen_aside());
        let back = match (&left, &self.session_windows.main) {
            (Left::Main, Some(main)) => main.selected.clone(),
            _ => previous,
        };
        if self.session.session_id != back {
            let index = self
                .background
                .iter()
                .position(|view| view.session_id == back);
            // Closed meanwhile: the session that is current takes its place.
            if let Some(index) = index {
                self.swap_with_background(index);
            }
        }
        match left {
            Left::Main => self.show_screen(Screen::Main, None),
            Left::Window(id) => self.show_screen(Screen::Window(id), None),
            Left::Hidden(state) => self.show_screen(Screen::Hidden, Some(state)),
        }
        self.drop_closed_windows();
    }

    /// Move what the `App` shows now to where it is kept.
    fn put_screen_aside(&mut self) -> Left {
        let mut state = WindowState::new(String::new());
        self.exchange_window_state(&mut state);
        let place = Place {
            cwd_path: std::mem::take(&mut self.cwd_path),
            cwd: std::mem::take(&mut self.cwd),
            git_branch: self.git_branch.take(),
        };
        let windows = &mut self.session_windows;
        match std::mem::replace(&mut windows.screen, Screen::Hidden) {
            Screen::Main => {
                windows.main = Some(MainSide {
                    selected: self.session.session_id.clone(),
                    was_selected: self.session.session_id.clone(),
                    stale: false,
                    state,
                    place,
                    menus_of: windows.menus_of.clone(),
                });
                Left::Main
            }
            Screen::Window(id) => {
                // The prompt gives Up, Down, Enter and Delete to the memory
                // panel while this is set, and that is in the main window.
                state.show_memory = false;
                // A window that was closed meanwhile keeps nothing.
                if let Some(window) = windows.window_mut(&id) {
                    window.state = state;
                }
                Left::Window(id)
            }
            Screen::Hidden => Left::Hidden(Box::new((state, place))),
        }
    }

    /// Show `screen` for the current session; the counterpart of
    /// [`Self::put_screen_aside`].
    ///
    /// # Arguments
    ///
    /// * `screen` - what to show.
    /// * `hidden` - the state and folder, when that is [`Screen::Hidden`].
    fn show_screen(&mut self, screen: Screen, hidden: Option<Box<(WindowState, Place)>>) {
        self.in_background_swap = screen == Screen::Hidden;
        let mut main = None;
        let (mut state, place) = match &screen {
            Screen::Main => match self.session_windows.main.take() {
                Some(MainSide {
                    selected,
                    was_selected,
                    stale,
                    state,
                    place,
                    menus_of,
                }) => {
                    self.show_menus_of(&menus_of);
                    main = Some((selected, was_selected, stale));
                    (state, place)
                }
                None => return,
            },
            Screen::Window(id) => match self.session_windows.window_mut(id) {
                Some(window) => {
                    let state =
                        std::mem::replace(&mut window.state, WindowState::new(String::new()));
                    let place = window.place.clone();
                    self.show_menus_of(&place.cwd_path);
                    (state, place)
                }
                // Closed meanwhile, by something that ran inside it.
                None => (
                    WindowState::new(crate::status_text::READY.to_string()),
                    Place {
                        cwd_path: self.session.directory.clone(),
                        ..Place::default()
                    },
                ),
            },
            Screen::Hidden => match hidden {
                Some(hidden) => *hidden,
                None => return,
            },
        };
        self.exchange_window_state(&mut state);
        self.cwd_path = place.cwd_path;
        self.cwd = place.cwd;
        self.git_branch = place.git_branch;
        self.session_windows.screen = screen;
        if let Some((selected, was_selected, stale)) = main {
            self.settle_selection(selected, was_selected, stale);
        }
    }

    /// Let the main window follow a selection that was made while another
    /// session was current.
    ///
    /// # Arguments
    ///
    /// * `selected` - the session that is to be selected.
    /// * `was_selected` - the one that was, when the window was put aside.
    /// * `stale` - whether it has to adapt in any case.
    fn settle_selection(
        &mut self,
        selected: Option<String>,
        was_selected: Option<String>,
        stale: bool,
    ) {
        if selected == was_selected && self.session.session_id == selected && !stale {
            return;
        }
        // Parked by the swap; now as by a selection, which also drops a view
        // that is not worth keeping.
        let left_behind = self
            .background
            .iter()
            .position(|view| view.session_id == was_selected)
            .filter(|_| self.session.session_id != was_selected);
        if let Some(view) = left_behind.and_then(|index| self.background.remove(index)) {
            self.park_session(view);
        }
        self.after_focus_change();
    }

    /// Exchange `state` with the `App` fields it stands for.
    fn exchange_window_state(&mut self, state: &mut WindowState) {
        use std::mem::swap;
        // Named one by one, so that a new field cannot be forgotten here.
        let WindowState {
            status,
            status_set_at,
            status_snapshot,
            slash_menu,
            file_menu,
            file_listing,
            context_menu,
            context_menu_message,
            text_selection,
            queue_menu_open,
            queue_menu_selected,
            queue_show_open,
            queue_show_selected,
            queue_clear_confirm_open,
            queue_clear_confirm_selected,
            esc_stops_turn,
            show_memory,
            show_teams,
        } = state;
        swap(&mut self.status, status);
        swap(&mut self.status_set_at, status_set_at);
        swap(&mut self.status_snapshot, status_snapshot);
        swap(&mut self.slash_menu, slash_menu);
        swap(&mut self.file_menu, file_menu);
        swap(&mut self.file_listing, file_listing);
        swap(&mut self.context_menu, context_menu);
        swap(&mut self.context_menu_message, context_menu_message);
        swap(&mut self.text_selection, text_selection);
        swap(&mut self.queue_menu_open, queue_menu_open);
        swap(&mut self.queue_menu_selected, queue_menu_selected);
        swap(&mut self.queue_show_open, queue_show_open);
        swap(&mut self.queue_show_selected, queue_show_selected);
        swap(&mut self.queue_clear_confirm_open, queue_clear_confirm_open);
        swap(
            &mut self.queue_clear_confirm_selected,
            queue_clear_confirm_selected,
        );
        swap(&mut self.esc_stops_turn, esc_stops_turn);
        swap(&mut self.show_memory, show_memory);
        swap(&mut self.show_teams, show_teams);
    }

    /// Adapt the main window after the session `id` got its window or lost it.
    /// While it has one, the main window has no prompt for it.
    fn selected_window_changed(&mut self, id: &str) {
        if self.selected_session() != Some(id) {
            return;
        }
        if let Some(main) = self.session_windows.main.as_mut() {
            main.stale = true;
            return;
        }
        self.slash_menu = None;
        self.file_menu = None;
        self.context_menu = None;
        self.context_menu_message = None;
        self.text_selection = None;
        self.close_queue_menu();
        self.queue_show_open = false;
        self.queue_clear_confirm_open = false;
        self.refresh_progress_status();
    }

    /// When the status line of a window was set by a command, for each window
    /// that is not the current one.
    pub(super) fn other_status_timers(&self) -> impl Iterator<Item = Instant> {
        let main = self.session_windows.main.as_ref().map(|main| &main.state);
        self.session_windows
            .windows
            .iter()
            .map(|window| &window.state)
            .chain(main)
            .filter_map(|state| state.status_set_at)
    }

    /// Whether a question is on screen, in the main window or another one.
    pub(super) fn shows_a_question(&self) -> bool {
        std::iter::once(&self.session)
            .chain(self.background.iter())
            .filter(|view| !view.questions.is_empty())
            .any(|view| {
                view.session_id == self.session.session_id
                    || view
                        .session_id
                        .as_deref()
                        .is_some_and(|id| self.is_on_screen(id))
            })
    }

    /// Put the menus of `directory` in the `App` fields, and keep the ones
    /// that were there if they are needed again.
    fn show_menus_of(&mut self, directory: &Path) {
        if self.session_windows.menus_of == directory {
            return;
        }
        // Loaded when the window opened; only one whose window closed inside
        // a swap can be missing.
        let menus = self
            .session_windows
            .menus
            .remove(directory)
            .unwrap_or_else(|| self.load_project_menus(directory));
        let before = self.replace_menus(menus);
        let windows = &mut self.session_windows;
        let menus_of = std::mem::replace(&mut windows.menus_of, directory.to_path_buf());
        if windows.needs_menus_of(&menus_of) {
            windows.menus.insert(menus_of, before);
        }
    }

    /// Show the menus of `cwd_path` after the selection moved there, when a
    /// window has them already, and keep the old ones for the windows that
    /// need them.
    ///
    /// # Returns
    ///
    /// Whether they are shown; if not, the caller has to load them.
    pub(super) fn follow_window_menus(&mut self) -> bool {
        if self.session_windows.menus_of == self.cwd_path {
            return false;
        }
        if self
            .session_windows
            .needs_menus_of(&self.session_windows.menus_of)
        {
            let menus = self.current_menus();
            let menus_of = self.session_windows.menus_of.clone();
            self.session_windows.menus.insert(menus_of, menus);
        }
        self.session_windows.menus_of = self.cwd_path.clone();
        let Some(menus) = self.session_windows.menus.remove(&self.cwd_path) else {
            return false;
        };
        self.replace_menus(menus);
        self.session.current_agent_index =
            agent_index(&self.cycleable_agents, &self.session.agent_name);
        true
    }

    /// Read the menus of every folder with a window again, after `/reload` or
    /// a plugin change; the main window's too, when that is put aside.
    pub(super) fn reload_window_menus(&mut self) {
        let mut directories: Vec<PathBuf> = self
            .session_windows
            .windows
            .iter()
            .map(|window| window.place.cwd_path.clone())
            .chain(
                self.session_windows
                    .main
                    .as_ref()
                    .map(|main| main.menus_of.clone()),
            )
            .collect();
        directories.sort();
        directories.dedup();
        for directory in directories {
            self.fill_window_menus(&directory, true);
        }
    }

    /// Read the menus of `directory`, unless they are complete.
    ///
    /// # Arguments
    ///
    /// * `directory` - the folder of a window.
    /// * `again` - read them also when they are.
    fn fill_window_menus(&mut self, directory: &Path, again: bool) {
        let shown = self.session_windows.menus_of == directory;
        let complete = if shown {
            // The main window reads these two only when they are asked for.
            self.cached_skill_registry.is_some()
                && self.project_files_cache.is_some()
                && self.project_files_cache_cwd.as_deref() == Some(directory)
        } else {
            self.session_windows.menus.contains_key(directory)
        };
        if complete && !again {
            return;
        }
        let menus = self.load_project_menus(directory);
        // Unchanged ones are in the log since they were read before.
        let before = if shown {
            Some(&self.custom_agent_diagnostics)
        } else {
            let kept = self.session_windows.menus.get(directory);
            kept.map(|menus| &menus.agent_diagnostics)
        };
        if before != Some(&menus.agent_diagnostics) {
            self.log_agent_diagnostics(&menus.agent_diagnostics);
        }
        // The agent of a session is a place in this list.
        for view in std::iter::once(&mut self.session).chain(self.background.iter_mut()) {
            if view.directory == directory {
                view.current_agent_index = agent_index(&menus.agents, &view.agent_name);
            }
        }
        if shown {
            self.replace_menus(menus);
        } else {
            self.session_windows
                .menus
                .insert(directory.to_path_buf(), menus);
        }
    }

    /// Read what the menus offer in `directory`.
    fn load_project_menus(&self, directory: &Path) -> ProjectMenus {
        let running = self.session_processor.running_plugin_commands(directory);
        let (custom_agents, agents, agent_diagnostics) =
            super::project_services::load_agents(directory);
        let files =
            codemason_agent::reference::fuzzy::collect_project_files(directory, MAX_MENU_FILES);
        ProjectMenus {
            skills: Some(super::slash::load_menu_skills(directory)),
            user_commands: super::state::user_commands_for_surface(directory),
            plugin_commands: super::state::plugin_commands_with_running(directory, &running),
            running_plugin_commands: running,
            agents,
            custom_agents,
            agent_diagnostics,
            file_count: files.len(),
            files: Some(files),
            files_directory: Some(directory.to_path_buf()),
        }
    }

    /// A copy of the menus in the `App` fields.
    fn current_menus(&self) -> ProjectMenus {
        ProjectMenus {
            skills: self.cached_skill_registry.clone(),
            user_commands: self.user_commands.clone(),
            plugin_commands: self.plugin_commands.clone(),
            running_plugin_commands: self.running_plugin_commands.clone(),
            agents: self.cycleable_agents.clone(),
            custom_agents: self.custom_agent_defs.clone(),
            agent_diagnostics: self.custom_agent_diagnostics.clone(),
            files: self.project_files_cache.clone(),
            files_directory: self.project_files_cache_cwd.clone(),
            file_count: self.project_files_cache_count,
        }
    }

    /// Put `menus` in the `App` fields and return what was there.
    fn replace_menus(&mut self, menus: ProjectMenus) -> ProjectMenus {
        use std::mem::replace;
        ProjectMenus {
            skills: replace(&mut self.cached_skill_registry, menus.skills),
            user_commands: replace(&mut self.user_commands, menus.user_commands),
            plugin_commands: replace(&mut self.plugin_commands, menus.plugin_commands),
            running_plugin_commands: replace(
                &mut self.running_plugin_commands,
                menus.running_plugin_commands,
            ),
            agents: replace(&mut self.cycleable_agents, menus.agents),
            custom_agents: replace(&mut self.custom_agent_defs, menus.custom_agents),
            agent_diagnostics: replace(&mut self.custom_agent_diagnostics, menus.agent_diagnostics),
            files: replace(&mut self.project_files_cache, menus.files),
            files_directory: replace(&mut self.project_files_cache_cwd, menus.files_directory),
            file_count: replace(&mut self.project_files_cache_count, menus.file_count),
        }
    }
}

/// The place of the agent `name` in `agents`; the first one when it is not
/// there.
pub(super) fn agent_index(agents: &[AgentInfo], name: &str) -> usize {
    agents
        .iter()
        .position(|agent| agent.name == name)
        .unwrap_or(0)
}
