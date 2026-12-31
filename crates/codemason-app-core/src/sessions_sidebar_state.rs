//! Left-hand session sidebar state and behaviour (spec MULTISESSION,
//! milestone M5; spec `projects`). Frontend-neutral: painting lives in the
//! terminal frontend's `sessions_sidebar` module.
//!
//! Lists every stored session, a `Pinned` section first and then one section
//! per project (the launch project first, the rest by most recent activity),
//! under a `+ New session` row and a `/ Search` row. A project heading shows
//! the project's name, a chevron (`v` open, `>` collapsed) and its remote
//! host kind; a project with no sessions is listed too. Each session row
//! shows the title, a relative age, the branch marker with the count of
//! pull/merge requests for the session's branch, and an attention marker at
//! the right edge; the focused session is highlighted. Under a session come
//! the team leaders it spawned (`team-leader: <team>`, collapsible), each
//! followed by its team's teammates, then its other running sub-agents, its
//! finished sub-agents (greyed) and its background shell tasks. The agent
//! rows' run/pause and Delete actions, menu items and tooltips are
//! [`crate::agent_rows`]'s.
//!
//! Data from storage (groups, titles, pins, branches, request counts,
//! hidden projects) is cached in [`SidebarState`] and rebuilt
//! only when the state is marked dirty by a session or project event or a
//! command (NFR-03). Attention markers come from the open views in memory,
//! so they are read live each frame.
//!
//! Keys: `Alt+S` shows/focuses/hides the sidebar, `Ctrl+N` opens a session,
//! `Ctrl+Up`/`Ctrl+Down` move to the previous/next session, `Alt+R` returns
//! to the most recently focused one. While the sidebar has focus: arrows and
//! `PageUp`/`PageDown` move, `Enter` acts on the row, `Left`/`Right` collapse
//! and expand a section, `p` pins, `a` archives, `F2` opens the
//! `Rename session` dialog, `/` filters,
//! `u` marks unread/read, `f` forks, `D` deletes (after a confirmation),
//! `Space` pauses or runs an agent row and `Delete` deletes it (each after a
//! confirmation),
//! `Esc` clears the filter or returns focus to the input. On a project
//! heading `n` starts a session in that project and `b` opens the
//! `New session` dialog for one in its own worktree at a branch; `F2` opens
//! the `Rename session` dialog. `m`, `Shift+F10` or a
//! right-click on a session row opens its context menu, and on a project
//! heading the project's menu (`session_menu`). `v` or
//! `Ctrl`+click adds a session to the selection (or takes it out); `m` on a
//! selected session opens a menu acting on the whole selection, and `Esc`
//! clears it. Projects keep a manual order once one is moved up or down.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use crate::geometry::Area;
use crate::input::caret_edit_of;
use crate::input_event::{Key, KeyInput, Modifiers};
use codemason_agent::autofix::ForgeStatus;
use codemason_agent::team::{MemberStatus, Task, TaskStore, TeamConfig, TeamStatus, TeamStore};
use codemason_config::ExecutionBackendKind;
use codemason_storage::{
    DiffStats, ProjectSessions, RequestKey, RequestProblem, SessionCheckout, SessionRequest,
    SidebarSection, Storage,
};
use codemason_types::caret::TextCaret;
use serde::{Deserialize, Serialize};

use crate::app::{App, Attention};

/// Settings key holding the persisted sidebar layout.
const SIDEBAR_KEY: &str = "tui.sessions.sidebar";
/// Default sidebar width in columns, border included.
pub const DEFAULT_WIDTH: u16 = 32;
/// Narrowest the sidebar can be dragged to.
pub const MIN_WIDTH: u16 = 20;
/// Section key of the `Pinned` pseudo-project; NUL keeps it apart from ids.
#[doc(hidden)]
pub const PINNED_KEY: &str = "\0pinned";

/// Sidebar layout and cached session data.
#[derive(Debug)]
pub struct SidebarState {
    /// User preference: show the sidebar when the terminal is wide enough.
    pub visible: bool,
    /// Whether the sidebar has keyboard focus.
    pub focused: bool,
    /// Width in columns, border included.
    pub width: u16,
    /// Cursor row, an index into the rows from [`build_rows`].
    pub cursor: usize,
    /// First row shown.
    pub scroll: usize,
    /// Filter text; empty means no filter (FR-09).
    pub filter: String,
    /// Where the filter field's caret sits in [`Self::filter`], in characters
    /// from the start.
    ///
    /// The `/ Search` row is typed into by the key router, not by an
    /// `egui::TextEdit`, so it has no caret of its own: this is the caret
    /// `Left`/`Right`/`Home`/`End` move and `Delete` removes under, so the filter
    /// edits from anywhere in the text rather than only from its end.
    pub filter_caret: TextCaret,
    /// Whether keys are currently typed into the filter.
    pub filter_editing: bool,
    /// Section keys (project ids, or the pinned key) that are collapsed.
    pub collapsed: BTreeSet<String>,
    /// Whether the cached storage data must be reloaded before the next use.
    pub dirty: bool,
    /// Cached non-archived top-level sessions grouped by project.
    pub groups: Vec<ProjectSessions>,
    /// Cached ids of pinned sessions.
    pub pinned: HashSet<String>,
    /// Cached ids of sessions marked unread in storage (SESSIONMENU FR-08).
    pub unread: HashSet<String>,
    /// Cached ids of the sessions a job started. Their rows draw a
    /// clock left of the session's name, so the run is told apart from the
    /// sessions the user made.
    pub scheduled: HashSet<String>,
    /// Cached bound sessions, each with whether Auto-fix is **paused** waiting
    /// on the user (SESSIONMENU FR-22). The key is the bound session and the
    /// value is "paused", so read it through [`SidebarState::is_bound`] and
    /// [`SidebarState::is_autofix_paused`] rather than at the call site.
    pub bound_paused: HashMap<String, bool>,
    /// Cached number of pull/merge requests each session has had (created
    /// or bound); sessions with none are absent.
    pub request_totals: HashMap<String, usize>,
    /// Cached execution backend of each session that has its own; the rest
    /// use [`SidebarState::default_backend`].
    pub backends: HashMap<String, ExecutionBackendKind>,
    /// Cached execution backend of sessions without their own: the global
    /// one, from the config.
    pub default_backend: ExecutionBackendKind,
    /// Cached pull/merge requests each session has had, newest first (the
    /// GUI row's PR chip and its popup); sessions with none are absent.
    pub request_history: HashMap<String, Vec<SessionRequest>>,
    /// Cached diff size of each request whose size has been read, keyed by
    /// `(host, repo, number)`.
    pub request_stats: HashMap<RequestKey, DiffStats>,
    /// Cached reasons the session's requests cannot land (failed CI, a
    /// conflict), keyed by `(host, repo, number)`; a request with nothing
    /// wrong is absent. The GUI row's PR chip turns red on one.
    pub request_problems: HashMap<RequestKey, RequestProblem>,
    /// Whether the request state ([`Self::request_history`],
    /// [`Self::request_problems`]) could not be read from storage.
    ///
    /// A failed read is not a clean bill: without this the row would draw the
    /// cached (or empty) state as though the forge had said the request is
    /// healthy, and a red badge would silently disappear (E-15). The row says
    /// the data is unavailable instead, which is a different claim from
    /// "nothing is wrong".
    pub requests_unreadable: bool,
    /// Cached requests the Auto-fix watcher polls (on, not paused, open,
    /// session not archived), keyed by `(host, repo, number)`.
    pub watched_requests: HashSet<RequestKey>,
    /// Cached requests Auto-fix is engaged with but waiting on the user: on and
    /// paused, keyed by `(host, repo, number)`.
    ///
    /// A paused binding is not polled, so it is not in
    /// [`Self::watched_requests`], but it is very much something Auto-fix is
    /// doing with the request: the row card says so instead of going silent the
    /// moment the watcher stops.
    pub paused_requests: HashSet<RequestKey>,
    /// Cached sessions whose own binding Auto-fix polls. Another session may be
    /// paused on the same request.
    pub watching_sessions: HashSet<String>,
    /// Cached request of each session whose own Auto-fix is paused on it.
    pub paused_sessions: HashMap<String, RequestKey>,
    /// Cached forge status of each watched request, from the watcher's last
    /// poll; a request not polled yet is absent.
    pub forge_statuses: HashMap<RequestKey, ForgeStatus>,
    /// Whether the Auto-fix bindings ([`Self::watched_requests`],
    /// [`Self::paused_requests`], [`Self::watching_sessions`],
    /// [`Self::paused_sessions`], [`Self::forge_statuses`]) could not be read,
    /// so what they hold may be out of date.
    pub autofix_unreadable: bool,
    /// Cached target branch of each request whose branch is known.
    pub request_bases: HashMap<RequestKey, String>,
    /// Cached source session of each fork. The source may be gone.
    pub session_forks: HashMap<String, String>,
    /// Cached user-defined sections, in display order (SESSIONMENU FR-11).
    pub sections: Vec<SidebarSection>,
    /// Cached section id of each session placed in a section.
    pub session_section: HashMap<String, String>,
    /// Cached ids of projects not listed: projects with no sessions whose
    /// directory no longer exists, or is a parent folder (not a git
    /// repository, holding another project). The launch project is listed
    /// regardless.
    pub hidden: HashSet<String>,
    /// Cached branch, worktree and request count of each session that has a
    /// branch (spec `projects`).
    pub checkouts: HashMap<String, SessionCheckout>,
    /// Area painted last frame; zero-sized when hidden.
    pub area: Area,
    /// The open session context menu, if any (spec SESSIONMENU).
    pub menu: Option<crate::session_menu::SessionMenu>,
    /// The open project `Properties` dialog, if any.
    pub properties: Option<crate::project_properties::ProjectProperties>,
    /// The open `New session` dialog, if any (opened by a project heading's
    /// `n`/`b`, its menu, or the ribbon's `New session`).
    pub new_session: Option<crate::new_session_dialog::NewSessionDialog>,
    /// The open `Rename session` dialog, if any (opened by a session row's
    /// menu `Rename`, or `F2`).
    pub rename: Option<crate::rename_dialog::RenameDialog>,
    /// Ids of the sessions in the multi-selection (not persisted).
    pub selected: BTreeSet<String>,
    /// Manual project order (project ids, top first), set by the project
    /// menu's `Move up`/`Move down`; empty means the default order.
    pub project_order: Vec<String>,
    /// Test hook: when set, `Open in` records what it would start here
    /// instead of starting it.
    #[doc(hidden)]
    pub launch_log: Option<Vec<crate::open_in::LaunchSpec>>,
    /// The stored title of the focused session when the sidebar does not
    /// list it (archived, child or non-interactive), as `(id, title)`; read
    /// once per focused session and dropped on every refresh.
    pub focused_title: Option<(String, String)>,
    /// Whether the cached team rows ([`SidebarState::leaders`]) must be
    /// rebuilt before the next use: set by team and sub-agent events, which
    /// do not need the rest of the cache reloaded.
    pub teams_dirty: bool,
    /// Whether the session list ([`SidebarState::groups`]) has loaded at
    /// least once. Until it has, no recorded team leader is pruned for a
    /// parent that is missing from it.
    pub sessions_loaded: bool,
    /// Cached team-leader sessions, each with its team's teammates, in
    /// display order (team-leader-agent spec, section 5). A leader stays
    /// listed after its team is cleaned up, so the user can keep talking to
    /// it, until its parent session leaves the sidebar.
    pub leaders: Vec<SidebarLeader>,
    /// Cached answer to "does this agent name resolve to a team-leader
    /// role?", keyed by agent name.
    pub leader_agents: HashMap<String, bool>,
    /// Leader sessions whose teammate rows are hidden (not persisted).
    pub collapsed_leaders: HashSet<String>,
    /// Leader sessions deleted from the pane: never listed again, even
    /// while their cancelled task is still winding down.
    pub dismissed_leaders: HashSet<String>,
    /// Teammates deleted from the pane, as `(leader session id, agent id)`:
    /// never listed again, even while their status events and the roster edit
    /// on disk are still arriving. Keyed by the leader's session so a
    /// same-named team in another project is untouched.
    pub dismissed_teammates: HashSet<(String, String)>,
}

/// A team-leader session listed in the sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidebarLeader {
    /// The leader's child session id.
    pub session_id: String,
    /// The session that spawned the leader; its rows nest under this one.
    pub parent_id: String,
    /// The agent the leader runs as, when its task has been seen; a turn
    /// sent to a finished leader resumes it under this agent.
    pub agent_name: Option<String>,
    /// The leader's team; empty until the team has been created.
    pub team_name: String,
    /// First line of the leader's task, once its task has been seen.
    pub task: String,
    /// Whether the leader's team is still `Active` on disk.
    pub team_active: bool,
    /// The team's members that have a session, in roster order; empty once
    /// the team is no longer `Active`.
    pub teammates: Vec<SidebarTeammate>,
}

/// A teammate of a listed leader's team.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidebarTeammate {
    /// The teammate's session id; `None` until it has started (a swarm subtask
    /// waiting on its dependencies is `Blocked` and has no session yet).
    pub session_id: Option<String>,
    /// The teammate's agent id within its team (`tm-001`).
    pub agent_id: String,
    /// The teammate's name.
    pub name: String,
    /// The teammate's lifecycle state.
    pub status: MemberStatus,
    /// The teammates (or unassigned tasks) whose unfinished work this
    /// teammate's task depends on; empty when it waits on nothing.
    pub waiting_for: Vec<String>,
    /// The agent type the teammate runs as.
    pub agent_type: String,
    /// First line of the teammate's work: its current task's title, else
    /// its spawn prompt.
    pub task: String,
    /// The teammate's model override as `provider/model`; `None` when it
    /// inherits the session's model.
    pub model: Option<String>,
    /// When the teammate was added to the team.
    pub created_at: chrono::DateTime<chrono::Utc>,
    /// Tasks assigned to it, and how many of those are completed.
    pub claimed: usize,
    /// See [`SidebarTeammate::claimed`].
    pub done: usize,
}

/// What a team-leader row shows about its leader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaderState {
    /// The leader's task is running.
    Running,
    /// The leader's task is gone while its team is still `Active` (it
    /// crashed, or the app restarted): drawn greyed with its teammates.
    Crashed,
    /// The leader finished and its team is gone: drawn greyed, still open
    /// to a direct user turn.
    Done,
}

impl Default for SidebarState {
    fn default() -> Self {
        Self {
            visible: true,
            focused: false,
            width: DEFAULT_WIDTH,
            cursor: 0,
            scroll: 0,
            filter: String::new(),
            filter_caret: TextCaret::default(),
            filter_editing: false,
            collapsed: BTreeSet::new(),
            dirty: true,
            groups: Vec::new(),
            pinned: HashSet::new(),
            unread: HashSet::new(),
            scheduled: HashSet::new(),
            bound_paused: HashMap::new(),
            request_totals: HashMap::new(),
            backends: HashMap::new(),
            default_backend: ExecutionBackendKind::Local,
            request_history: HashMap::new(),
            request_stats: HashMap::new(),
            request_problems: HashMap::new(),
            requests_unreadable: false,
            watched_requests: HashSet::new(),
            paused_requests: HashSet::new(),
            watching_sessions: HashSet::new(),
            paused_sessions: HashMap::new(),
            forge_statuses: HashMap::new(),
            autofix_unreadable: false,
            request_bases: HashMap::new(),
            session_forks: HashMap::new(),
            sections: Vec::new(),
            session_section: HashMap::new(),
            hidden: HashSet::new(),
            checkouts: HashMap::new(),
            area: Area::default(),
            menu: None,
            properties: None,
            new_session: None,
            rename: None,
            selected: BTreeSet::new(),
            project_order: Vec::new(),
            launch_log: None,
            focused_title: None,
            teams_dirty: true,
            sessions_loaded: false,
            leaders: Vec::new(),
            leader_agents: HashMap::new(),
            collapsed_leaders: HashSet::new(),
            dismissed_leaders: HashSet::new(),
            dismissed_teammates: HashSet::new(),
        }
    }
}

/// The persisted part of [`SidebarState`].
#[derive(Debug, Serialize, Deserialize)]
struct Persisted {
    visible: bool,
    width: u16,
    collapsed: Vec<String>,
    /// Manual project order; absent in layouts saved before it existed.
    #[serde(default)]
    project_order: Vec<String>,
}

impl SidebarState {
    /// Whether session `id` is bound to a pull or merge request.
    ///
    /// # Arguments
    ///
    /// * `id` - the session id.
    ///
    /// # Returns
    ///
    /// `true` when the session currently watches a request, whatever Auto-fix
    /// is doing with it.
    #[must_use]
    pub fn is_bound(&self, id: &str) -> bool {
        self.bound_paused.contains_key(id)
    }

    /// Whether session `id`'s Auto-fix is paused waiting on the user.
    ///
    /// # Arguments
    ///
    /// * `id` - the session id.
    ///
    /// # Returns
    ///
    /// `true` for a bound session whose [`Self::bound_paused`] value is `true`;
    /// `false` for an unbound session and one whose Auto-fix is still running.
    #[must_use]
    pub fn is_autofix_paused(&self, id: &str) -> bool {
        self.bound_paused.get(id) == Some(&true)
    }

    /// Loads the persisted layout, falling back to defaults.
    ///
    /// # Arguments
    ///
    /// * `storage` - the settings store.
    ///
    /// # Returns
    ///
    /// The sidebar state with the saved visibility, width and collapsed
    /// sections applied; defaults when nothing was saved or it is unreadable.
    pub fn load(storage: &Storage) -> Self {
        let mut state = Self::default();
        let saved = match storage.get_setting(SIDEBAR_KEY) {
            Ok(Some(json)) => json,
            Ok(None) => return state,
            Err(e) => {
                tracing::warn!(error = %e, "failed to read sidebar settings");
                return state;
            }
        };
        match serde_json::from_str::<Persisted>(&saved) {
            Ok(p) => {
                state.visible = p.visible;
                state.width = p.width.max(MIN_WIDTH);
                state.collapsed = p.collapsed.into_iter().collect();
                state.project_order = p.project_order;
            }
            Err(e) => tracing::warn!(error = %e, "ignoring malformed sidebar settings"),
        }
        state
    }

    /// Saves visibility, width, collapsed sections and the project order.
    ///
    /// # Arguments
    ///
    /// * `storage` - the settings store. A failure is logged only.
    pub fn save(&self, storage: &Storage) {
        let persisted = Persisted {
            visible: self.visible,
            width: self.width,
            collapsed: self.collapsed.iter().cloned().collect(),
            project_order: self.project_order.clone(),
        };
        match serde_json::to_string(&persisted) {
            Ok(json) => {
                if let Err(e) = storage.set_setting(SIDEBAR_KEY, &json) {
                    tracing::warn!(error = %e, "failed to save sidebar settings");
                }
            }
            Err(e) => tracing::warn!(error = %e, "failed to encode sidebar settings"),
        }
    }
}

/// One painted row of the sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarRow {
    /// The `+ New session` action.
    NewSession,
    /// A blank line above the `Pinned` heading and each project heading.
    /// It cannot be selected: the cursor skips it and a click does nothing.
    Spacer,
    /// The `/ Search` action: starts the filter.
    Search,
    /// A section heading.
    Header {
        /// Project id, or the pinned key.
        key: String,
        /// Text shown for the section.
        label: String,
        /// Sessions in the section (after filtering).
        count: usize,
        /// Whether the section's sessions are hidden.
        collapsed: bool,
        /// The project's remote host kind (`github`, `gitlab`), if any.
        remote: Option<String>,
        /// The project's description (its `Properties`), shown dim in
        /// parentheses after the name.
        description: Option<String>,
    },
    /// A session.
    Session {
        /// Full session id.
        id: String,
        /// Text shown for the session.
        title: String,
        /// RFC 3339 last-activity time.
        updated_at: String,
        /// The session's branch, if it has one.
        branch: Option<String>,
        /// Whether the session owns its git worktree.
        owns_worktree: bool,
        /// Pull/merge requests whose source is `branch`; `None` when unknown.
        requests: Option<i64>,
        /// Whether a job started the session, which its row draws
        /// with a clock left of the name.
        scheduled: bool,
    },
    /// A running sub-agent, nested under the session that spawned it. Listed
    /// only while its task is in [`App::active_tasks`]; activating it focuses
    /// its child session, whose prompt then messages the running agent.
    SubAgent {
        /// The sub-agent's task id.
        task_id: String,
        /// The sub-agent's child session id.
        id: String,
        /// Name of the agent running the task.
        agent: String,
        /// First line of the task prompt.
        task: String,
        /// Nesting level: 1 under a top-level session, 2 under a sub-agent.
        depth: usize,
        /// Whether the task is suspended.
        suspended: bool,
    },
    /// A finished sub-agent from the completed history
    /// ([`App::agents_history`]), greyed under the session that spawned
    /// it. Activating it opens its session, which shows its output.
    FinishedSubAgent {
        /// The finished task's id.
        task_id: String,
        /// The sub-agent's child session id.
        id: String,
        /// Name of the agent that ran the task.
        agent: String,
        /// First line of the task prompt.
        task: String,
        /// The status it finished with.
        status: codemason_agent::task::TaskStatus,
        /// Nesting level, as for [`SidebarRow::SubAgent`].
        depth: usize,
    },
    /// A background shell task ([`App::bg_tasks`]), listed under the
    /// session that started it. It is not an agent: it has a terminal icon
    /// and a `shell:` label, cannot be paused, and has no session to open.
    ShellTask {
        /// The background task's id.
        task_id: String,
        /// The session that started it.
        session_id: String,
        /// The command it runs.
        command: String,
        /// `running`, `completed`, `failed` or `cancelled`.
        status: String,
        /// Nesting level, as for [`SidebarRow::SubAgent`].
        depth: usize,
    },
    /// A team leader, nested under the session that spawned it and labelled
    /// `team-leader: <team_name>`. Activating it focuses its session, whose
    /// prompt then talks to the leader (a finished one too).
    TeamLeader {
        /// The leader's child session id.
        session_id: String,
        /// The leader's team; empty until the team exists.
        team_name: String,
        /// First line of the leader's task; empty until it has been seen.
        task: String,
        /// Running, crashed (team still active) or done (team gone).
        state: LeaderState,
        /// Whether the leader's running task is paused.
        suspended: bool,
        /// Whether the leader's teammate rows are hidden.
        collapsed: bool,
    },
    /// A teammate, nested under its team's leader. Activating it focuses its
    /// session, whose prompt then sends the teammate a direct user turn.
    Teammate {
        /// The teammate's session id; `None` until it has started.
        session_id: Option<String>,
        /// The session id of the team leader this teammate belongs to: the
        /// team's identity (a team name is unique only per project).
        leader_session_id: String,
        /// The teammate's team.
        team_name: String,
        /// The teammate's agent id within the team.
        agent_id: String,
        /// The teammate's name.
        name: String,
        /// The teammate's lifecycle state.
        status: MemberStatus,
        /// The teammates its task is waiting on (see [`waiting_for_names`]).
        waiting_for: Vec<String>,
        /// First line of its work (see [`SidebarTeammate::task`]).
        task: String,
    },
}

/// The label of a background shell task's row: `shell: ` and the first
/// line of its command, so it reads as a shell task, not an agent.
#[must_use]
pub fn shell_label(command: &str) -> String {
    format!("shell: {}", command.lines().next().unwrap_or_default())
}

/// The first line of `text`, for a row's dimmed task text.
fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().to_string()
}

/// The text a team-leader row shows: `team-leader: <team>`, or plain
/// `team-leader` before the leader has created its team.
#[must_use]
pub fn leader_label(team_name: &str) -> String {
    if team_name.is_empty() {
        "team-leader".to_string()
    } else {
        format!("team-leader: {team_name}")
    }
}

/// Reloads the cached storage data when it is marked dirty.
pub fn refresh_if_dirty(app: &mut App) {
    let teams_dirty = app.sidebar.teams_dirty || app.sidebar.dirty;
    refresh_storage_if_dirty(app);
    if teams_dirty {
        refresh_teams(app);
        // What waits for the user is counted for the listed sessions.
        app.count_waits();
    }
}

/// Reloads the cached storage data (everything but the team rows) when the
/// sidebar is marked dirty.
fn refresh_storage_if_dirty(app: &mut App) {
    if !app.sidebar.dirty {
        return;
    }
    match app.storage.bound_sessions() {
        Ok(bound) => app.sidebar.bound_paused = bound,
        Err(e) => tracing::warn!(error = %e, "session sidebar: bound sessions not read"),
    }
    // A read that fails leaves the row no business claiming the request is
    // healthy, so the two reads that decide its badge record that they were not
    // made. A later refresh that succeeds clears the flag again (E-15).
    let mut requests_unreadable = false;
    match app.storage.session_request_histories() {
        Ok(history) => {
            app.sidebar.request_totals = history
                .iter()
                .map(|(id, requests)| (id.clone(), requests.len()))
                .collect();
            app.sidebar.request_history = history;
        }
        Err(e) => {
            requests_unreadable = true;
            tracing::warn!(error = %e, "session sidebar: request history not read");
        }
    }
    match app.storage.request_diff_stats() {
        Ok(stats) => app.sidebar.request_stats = stats,
        Err(e) => tracing::warn!(error = %e, "session sidebar: request diff sizes not read"),
    }
    match app.storage.request_problems() {
        Ok(problems) => app.sidebar.request_problems = problems,
        Err(e) => {
            requests_unreadable = true;
            tracing::warn!(error = %e, "session sidebar: request problems not read");
        }
    }
    app.sidebar.requests_unreadable = requests_unreadable;
    // One read answers both questions the row card asks about Auto-fix: which
    // requests the watcher is polling, and which are paused waiting on the
    // user. Two reads could disagree at the moment a binding paused between
    // them, and the card would then say nothing about a request Auto-fix had
    // just stopped on.
    match app.storage.autofix_bindings() {
        Ok(bindings) => {
            let mut watched_requests = HashSet::new();
            let mut paused_requests = HashSet::new();
            let mut watching_sessions = HashSet::new();
            let mut paused_sessions = HashMap::new();
            let mut forge_statuses = HashMap::new();
            for binding in bindings {
                if !binding.state.enabled {
                    continue;
                }
                // A binding that is on but neither polled nor paused is one
                // whose request has merged, closed or been archived: Auto-fix
                // is not doing anything with it, so the card says nothing.
                // A pause counts only while it is live: `paused` is never
                // cleared when the request lands or the session is archived,
                // and the card must not send the user to resume a watch that
                // no longer exists.
                let (watched, paused) = if binding.is_watched() {
                    (true, false)
                } else if binding.is_paused() {
                    (false, true)
                } else {
                    continue;
                };
                let key = (
                    binding.request.host,
                    binding.request.repo,
                    binding.request.number,
                );
                if watched {
                    let status = binding.state.forge_status.as_deref();
                    if let Some(status) = status.and_then(ForgeStatus::parse) {
                        forge_statuses.insert(key.clone(), status);
                    }
                    watched_requests.insert(key);
                    watching_sessions.insert(binding.request.session_id);
                } else if paused {
                    paused_sessions.insert(binding.request.session_id, key.clone());
                    paused_requests.insert(key);
                }
            }
            app.sidebar.watched_requests = watched_requests;
            app.sidebar.paused_requests = paused_requests;
            app.sidebar.watching_sessions = watching_sessions;
            app.sidebar.paused_sessions = paused_sessions;
            app.sidebar.forge_statuses = forge_statuses;
            app.sidebar.autofix_unreadable = false;
        }
        Err(e) => {
            app.sidebar.autofix_unreadable = true;
            tracing::warn!(error = %e, "session sidebar: Auto-fix bindings not read");
        }
    }
    match app.storage.request_bases() {
        Ok(bases) => app.sidebar.request_bases = bases,
        Err(e) => tracing::warn!(error = %e, "session sidebar: target branches not read"),
    }
    match app.storage.session_forks() {
        Ok(forks) => app.sidebar.session_forks = forks,
        Err(e) => tracing::warn!(error = %e, "session sidebar: fork sources not read"),
    }
    app.read_run_ends();
    app.read_paused_loops();
    app.read_waiting_runs();
    let config = match codemason_agent::Config::load_for(&app.cwd_path) {
        Ok(config) => {
            app.sidebar.default_backend = config.effective_execution_backend();
            config
        }
        Err(e) => {
            tracing::warn!(error = %e, "session sidebar: config not read for the backend");
            codemason_agent::Config::default()
        }
    };
    match app.storage.session_backends() {
        Ok(backends) => {
            // `backends` is a user-global setting, so one config names the
            // entries of every session.
            app.sidebar.backends = backends
                .into_iter()
                .filter_map(|(id, stored)| Some((id, config.stored_backend_kind(&stored)?)))
                .collect();
        }
        Err(e) => tracing::warn!(error = %e, "session sidebar: session backends not read"),
    }
    match (
        app.storage.list_sessions_grouped(),
        app.storage.pinned_session_ids(),
        app.storage.session_checkouts(),
        app.storage.unread_session_ids(),
        app.storage.list_sections(),
        app.storage.session_sections(),
        app.storage.scheduled_session_ids(),
    ) {
        (
            Ok(groups),
            Ok(pinned),
            Ok(checkouts),
            Ok(unread),
            Ok(sections),
            Ok(session_section),
            Ok(scheduled),
        ) => {
            app.sidebar.hidden = groups
                .iter()
                .filter(|g| {
                    let dir = Path::new(&g.project.worktree);
                    // A parent folder: holds another project, is no repo itself.
                    let container = || {
                        groups.iter().any(|other| {
                            let inner = Path::new(&other.project.worktree);
                            inner != dir && inner.starts_with(dir)
                        }) && !dir.join(".git").exists()
                    };
                    // A project with sessions stays listed, so they can
                    // still be reached, archived and deleted.
                    g.sessions.is_empty() && (container() || !dir.exists())
                })
                .map(|g| g.project_id.clone())
                .collect();
            // A session that is gone (archived, deleted) leaves the selection.
            if !app.sidebar.selected.is_empty() {
                let live: HashSet<&str> = groups
                    .iter()
                    .flat_map(|g| g.sessions.iter().map(|s| s.id.as_str()))
                    .collect();
                app.sidebar.selected.retain(|id| live.contains(id.as_str()));
            }
            app.sidebar.groups = groups;
            app.sidebar.sessions_loaded = true;
            app.sidebar.pinned = pinned;
            app.sidebar.checkouts = checkouts;
            app.sidebar.unread = unread;
            app.sidebar.scheduled = scheduled;
            app.sidebar.sections = sections;
            app.sidebar.session_section = session_section;
            // A rename or other change re-reads the unlisted focused title.
            app.sidebar.focused_title = None;
            app.refresh_window_titles();
            app.sidebar.dirty = false;
        }
        (Err(e), ..)
        | (_, Err(e), ..)
        | (_, _, Err(e), ..)
        | (_, _, _, Err(e), ..)
        | (_, _, _, _, Err(e), ..)
        | (_, _, _, _, _, Err(e), _)
        | (_, _, _, _, _, _, Err(e)) => {
            // Keep the stale rows and retry on the next frame.
            tracing::warn!(error = %e, "session sidebar refresh failed");
        }
    }
}

/// Section labels: each project's name, or `parent/name` (the parent being
/// the directory that holds the project's worktree) when two projects share
/// a name.
pub(crate) fn project_labels(groups: &[ProjectSessions]) -> HashMap<String, String> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for g in groups {
        *counts.entry(g.project.name.as_str()).or_default() += 1;
    }
    groups
        .iter()
        .map(|g| {
            let name = g.project.name.as_str();
            let label = if counts.get(name).copied().unwrap_or(0) > 1 {
                let parent = Path::new(&g.project.worktree)
                    .parent()
                    .and_then(Path::file_name)
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();
                format!("{parent}/{name}")
            } else {
                name.to_string()
            };
            (g.project_id.clone(), label)
        })
        .collect()
}

/// Display title for a session: its stored title, or `untitled <id tail>`.
pub(crate) fn display_title(id: &str, title: &str) -> String {
    if title.is_empty() {
        let tail: String = id
            .chars()
            .rev()
            .take(8)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        format!("untitled {tail}")
    } else {
        title.to_string()
    }
}

/// The display title of the focused session (its stored title, or
/// `untitled <id tail>`).
///
/// Read from the sidebar's cached rows; a session the sidebar does not list
/// (archived, child or non-interactive, e.g. one resumed at startup) is read
/// from storage once and kept in [`SidebarState::focused_title`] until the
/// focus moves or the sidebar refreshes. So a frontend may call this every
/// frame; call [`refresh_if_dirty`] first for a title renamed since the last
/// refresh.
///
/// # Returns
///
/// `None` when no session is focused.
pub fn current_title(app: &mut App) -> Option<String> {
    let id = app.session.session_id.clone()?;
    let listed = app
        .sidebar
        .groups
        .iter()
        .flat_map(|group| group.sessions.iter())
        .find(|session| session.id == id)
        .map(|session| display_title(&session.id, &session.title));
    if listed.is_some() {
        return listed;
    }
    if app
        .sidebar
        .focused_title
        .as_ref()
        .is_none_or(|(cached, _)| *cached != id)
    {
        let title = match app.storage.get_session(&id) {
            Ok(row) => row.map(|row| row.title).unwrap_or_default(),
            Err(err) => {
                tracing::warn!(error = %err, "focused session title not read");
                String::new()
            }
        };
        app.sidebar.focused_title = Some((id.clone(), title));
    }
    app.sidebar
        .focused_title
        .as_ref()
        .map(|(id, title)| display_title(id, title))
}

/// Builds the rows the sidebar shows, honouring pins, collapse and filter.
///
/// # Arguments
///
/// * `app` - for the cached data, sidebar state and launch directory.
///
/// # Returns
///
/// The rows in display order, starting with [`SidebarRow::NewSession`].
pub fn build_rows(app: &App) -> Vec<SidebarRow> {
    let filter = app.sidebar.filter.to_lowercase();
    let mut rows = vec![SidebarRow::NewSession, SidebarRow::Search];
    for section in sections(app) {
        push_section(&mut rows, app, &section, &filter);
    }
    rows
}

/// Collapse key of a user-defined section; NUL keeps it apart from paths.
pub fn user_section_key(section_id: &str) -> String {
    format!("\0section:{section_id}")
}

/// One sidebar section before filtering and collapse.
struct SectionData<'a> {
    /// Collapse key: a project root, the pinned key or a user section key.
    key: String,
    /// Heading text.
    label: String,
    /// Sessions, each with its project label (matched by the filter).
    sessions: Vec<(&'a codemason_storage::SessionRow, String)>,
    /// Forge kind of the project's remote (`github`, `gitlab`), if any.
    remote: Option<String>,
    /// The project's description, if any.
    description: Option<String>,
    /// Whether the heading is shown when the section has no sessions.
    show_empty: bool,
    /// Whether a blank line goes above the heading (`Pinned` and projects).
    spaced: bool,
}

/// Every section in display order: `Pinned`, the user sections by name,
/// then the projects (the launch project first, the rest by recency).
/// A pinned session is listed only under `Pinned`, and a session in a user
/// section only there.
fn sections(app: &App) -> Vec<SectionData<'_>> {
    let state = &app.sidebar;
    let labels = project_labels(&state.groups);
    let all = || {
        state.groups.iter().flat_map(|g| {
            let label = labels.get(&g.project_id).cloned().unwrap_or_default();
            g.sessions.iter().map(move |s| (s, label.clone()))
        })
    };
    let newest_first = |list: &mut Vec<(&codemason_storage::SessionRow, String)>| {
        list.sort_by(|a, b| b.0.updated_at.cmp(&a.0.updated_at));
    };
    let mut out = Vec::new();

    let mut pinned: Vec<_> = all()
        .filter(|(s, _)| state.pinned.contains(&s.id))
        .collect();
    newest_first(&mut pinned);
    out.push(SectionData {
        key: PINNED_KEY.to_string(),
        label: "Pinned".to_string(),
        sessions: pinned,
        remote: None,
        description: None,
        // Always listed, so a session can be dragged onto it to pin it.
        show_empty: true,
        spaced: true,
    });

    let placed = |id: &str| state.session_section.get(id);
    for section in &state.sections {
        let mut sessions: Vec<_> = all()
            .filter(|(s, _)| !state.pinned.contains(&s.id) && placed(&s.id) == Some(&section.id))
            .collect();
        newest_first(&mut sessions);
        out.push(SectionData {
            key: user_section_key(&section.id),
            label: section.name.clone(),
            sessions,
            remote: None,
            description: None,
            show_empty: false,
            spaced: false,
        });
    }

    for group in ordered_projects(app) {
        let label = labels.get(&group.project_id).cloned().unwrap_or_default();
        let sessions = group
            .sessions
            .iter()
            .filter(|s| !state.pinned.contains(&s.id) && placed(&s.id).is_none())
            .map(|s| (s, label.clone()))
            .collect();
        out.push(SectionData {
            key: group.project_id.clone(),
            label,
            sessions,
            remote: group.project.remote.as_ref().map(|r| r.kind.clone()),
            description: group.project.description.clone(),
            // A project with no sessions is still listed, so a session
            // can be started in it (spec `projects`).
            show_empty: true,
            spaced: true,
        });
    }
    out
}

/// The listed projects in display order: the manual order when there is one,
/// else the launch project first and the rest by most recent activity.
pub(crate) fn ordered_projects(app: &App) -> Vec<&ProjectSessions> {
    let state = &app.sidebar;
    let launch = app.launch_root.clone();
    // A hidden project is not listed, unless codemason was launched in it.
    let mut ordered: Vec<&ProjectSessions> = state
        .groups
        .iter()
        .filter(|g| !state.hidden.contains(&g.project_id) || g.project.worktree == launch)
        .collect();
    // Stable sort: the launch project first, the rest keep recency order.
    ordered.sort_by_key(|g| g.project.worktree != launch);
    // A manual order wins. A launch project not in it still leads; other
    // projects not in it follow in the order above.
    if !state.project_order.is_empty() {
        let place: HashMap<&str, usize> = state
            .project_order
            .iter()
            .enumerate()
            .map(|(at, id)| (id.as_str(), at))
            .collect();
        ordered.sort_by_key(|g| match place.get(g.project_id.as_str()) {
            Some(&at) => (1, at),
            None if g.project.worktree == launch => (0, 0),
            None => (2, 0),
        });
    }
    ordered
}

/// Whether session `s` of the project labelled `project` passes the
/// lower-cased `filter`; an empty filter passes everything.
fn matches_filter(s: &codemason_storage::SessionRow, project: &str, filter: &str) -> bool {
    filter.is_empty()
        || s.title.to_lowercase().contains(filter)
        || project.to_lowercase().contains(filter)
}

/// Appends one section (heading plus visible sessions) to `rows`.
fn push_section(rows: &mut Vec<SidebarRow>, app: &App, section: &SectionData<'_>, filter: &str) {
    let matching: Vec<&codemason_storage::SessionRow> = section
        .sessions
        .iter()
        .filter(|(s, project)| matches_filter(s, project, filter))
        .map(|(s, _)| *s)
        .collect();
    // While filtering only sections with a match are shown.
    // `Pinned` stays even then: it is the drop target for drag-to-pin.
    let always = section.key == PINNED_KEY;
    if matching.is_empty() && !always && !(section.show_empty && filter.is_empty()) {
        return;
    }
    // A filter shows every match, collapsed or not.
    let collapsed = filter.is_empty() && app.sidebar.collapsed.contains(&section.key);
    if section.spaced {
        rows.push(SidebarRow::Spacer);
    }
    rows.push(SidebarRow::Header {
        key: section.key.clone(),
        label: section.label.clone(),
        count: matching.len(),
        collapsed,
        remote: section.remote.clone(),
        description: section.description.clone(),
    });
    if !collapsed {
        for s in matching {
            let checkout = app.sidebar.checkouts.get(&s.id);
            rows.push(SidebarRow::Session {
                id: s.id.clone(),
                title: display_title(&s.id, &s.title),
                updated_at: s.updated_at.clone(),
                branch: checkout.and_then(|c| c.branch.clone()),
                owns_worktree: checkout.is_some_and(|c| c.worktree.is_some()),
                requests: checkout.and_then(|c| c.pr_count),
                scheduled: app.sidebar.scheduled.contains(&s.id),
            });
            push_team_rows(rows, app, &s.id, AgentRows::Sidebar);
            push_subagents(rows, app, &s.id, 1, AgentRows::Sidebar);
        }
    }
}

/// Which rows below a session are wanted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AgentRows {
    /// What the sidebar lists: shell tasks too, without the teammates of a
    /// collapsed leader.
    Sidebar,
    /// Every agent and nothing else, the sub-agents of leaders and teammates
    /// included ([`session_agents`]).
    All,
}

/// How many finished agents [`session_agents`] keeps below one session.
const MAX_FINISHED_AGENTS: usize = 3;

/// Agent rows below session `id`, whatever is collapsed or filtered in the
/// sidebar. Shell tasks are left out, and of the finished agents only the 3
/// newest are kept, besides any that waits for the user.
///
/// # Arguments
///
/// * `app` - for the cached teams and the live tasks.
/// * `id` - a top-level session.
///
/// # Returns
///
/// The rows in sidebar order: team leaders, each with its teammates, then
/// sub-agents; a sub-agent of a leader or teammate follows it. A row whose
/// finished parent was left out moves up to the parent's depth.
#[must_use]
pub fn session_agents(app: &App, id: &str) -> Vec<SidebarRow> {
    let mut rows = Vec::new();
    push_team_rows(&mut rows, app, id, AgentRows::All);
    push_subagents(&mut rows, app, id, 1, AgentRows::All);

    // The history is newest first; a leader finished before a restart is not
    // in it and counts as the oldest.
    let age = |row: &SidebarRow| {
        let at = app
            .agents_history
            .iter()
            .position(|done| Some(done.child_session_id.as_str()) == finished_session(row));
        (!crate::agent_rows::awaits_user(app, row)).then(|| at.unwrap_or(usize::MAX))
    };
    let mut finished: Vec<(usize, usize)> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| finished_session(row).is_some())
        .filter_map(|(index, row)| Some((age(row)?, index)))
        .collect();
    finished.sort_unstable();
    let dropped: HashSet<usize> = finished
        .into_iter()
        .skip(MAX_FINISHED_AGENTS)
        .map(|(_, index)| index)
        .collect();

    // Depths of the dropped rows that the current row is nested in.
    let mut gone: Vec<usize> = Vec::new();
    let mut kept = Vec::with_capacity(rows.len() - dropped.len());
    for (index, mut row) in rows.into_iter().enumerate() {
        let depth = agent_depth(&row);
        gone.retain(|above| *above < depth);
        let nested = gone.len();
        if dropped.contains(&index) {
            gone.push(depth);
        }
        if let SidebarRow::SubAgent { depth, .. } | SidebarRow::FinishedSubAgent { depth, .. } =
            &mut row
        {
            *depth -= nested;
        }
        if !dropped.contains(&index) {
            kept.push(row);
        }
    }
    kept
}

/// The session of a finished agent's row; `None` for any other row.
fn finished_session(row: &SidebarRow) -> Option<&str> {
    match row {
        SidebarRow::FinishedSubAgent { id, .. } => Some(id),
        SidebarRow::TeamLeader {
            session_id, state, ..
        } => (*state == LeaderState::Done).then_some(session_id),
        SidebarRow::SubAgent { .. }
        | SidebarRow::Teammate { .. }
        | SidebarRow::ShellTask { .. }
        | SidebarRow::Session { .. }
        | SidebarRow::NewSession
        | SidebarRow::Spacer
        | SidebarRow::Search
        | SidebarRow::Header { .. } => None,
    }
}

/// How deep an agent's row is nested below its top-level session: 1 for a
/// leader, 2 for a teammate, a sub-agent's own depth, 0 for any other row.
pub(crate) fn agent_depth(row: &SidebarRow) -> usize {
    match row {
        SidebarRow::TeamLeader { .. } => 1,
        SidebarRow::Teammate { .. } => 2,
        SidebarRow::SubAgent { depth, .. }
        | SidebarRow::FinishedSubAgent { depth, .. }
        | SidebarRow::ShellTask { depth, .. } => *depth,
        SidebarRow::Session { .. }
        | SidebarRow::NewSession
        | SidebarRow::Spacer
        | SidebarRow::Search
        | SidebarRow::Header { .. } => 0,
    }
}

/// The row a sub-agent of session `parent` is listed under: that session, or,
/// when that parent is a sub-agent that has finished, the nearest ancestor
/// that is still listed (a running sub-agent or a top-level session). With
/// [`AgentRows::All`] a leader or teammate has its sub-agents below it, so it
/// is such an ancestor too, whether or not it has a running task.
fn listed_parent<'a>(app: &'a App, mut parent: &'a str, which: AgentRows) -> &'a str {
    let in_team = |id: &str| {
        app.sidebar.leaders.iter().any(|leader| {
            leader.session_id == id
                || leader
                    .teammates
                    .iter()
                    .any(|mate| mate.session_id.as_deref() == Some(id))
        })
    };
    for _ in 0..MAX_SUBAGENT_DEPTH {
        if app
            .active_tasks
            .iter()
            .any(|t| t.child_session_id == parent)
            || (which == AgentRows::All && in_team(parent))
        {
            break;
        }
        match app.subagent_parents.get(parent) {
            Some(up) => parent = up,
            None => break,
        }
    }
    parent
}

/// Deepest sub-agent nesting listed; guards against a parent cycle.
const MAX_SUBAGENT_DEPTH: usize = 8;

/// Appends the running sub-agents spawned by session `parent`, each followed
/// by its own sub-agents, in spawn order.
fn push_subagents(
    rows: &mut Vec<SidebarRow>,
    app: &App,
    parent: &str,
    depth: usize,
    which: AgentRows,
) {
    if depth > MAX_SUBAGENT_DEPTH {
        return;
    }
    // Team leaders have rows of their own ([`push_team_rows`]).
    for task in app
        .active_tasks
        .iter()
        .filter(|task| listed_parent(app, &task.parent_session_id, which) == parent)
        .filter(|task| !is_leader_session(app, &task.child_session_id))
    {
        rows.push(SidebarRow::SubAgent {
            task_id: task.id.clone(),
            id: task.child_session_id.clone(),
            agent: task.agent_name.clone(),
            task: first_line(&task.task_prompt),
            depth,
            suspended: task.status == codemason_agent::task::TaskStatus::Suspended,
        });
        push_subagents(rows, app, &task.child_session_id, depth + 1, which);
    }
    // Finished sub-agents, newest first, greyed; a finished leader keeps
    // its own row instead.
    for done in app
        .agents_history
        .iter()
        .filter(|done| {
            let above = done.parent_session_id.as_str();
            // The agent of a workflow step: its run has no row of its own. On the map it
            // stays below the session of the run, where it was while it ran.
            let has_no_row = || {
                let mut ended = app.agents_history.iter();
                which == AgentRows::All && !ended.any(|it| it.child_session_id == above)
            };
            above == parent || (has_no_row() && listed_parent(app, above, which) == parent)
        })
        .filter(|done| !is_leader_session(app, &done.child_session_id))
        .filter(|done| {
            !app.active_tasks
                .iter()
                .any(|task| task.child_session_id == done.child_session_id)
        })
    {
        rows.push(SidebarRow::FinishedSubAgent {
            task_id: done.id.clone(),
            id: done.child_session_id.clone(),
            agent: done.agent_name.clone(),
            task: first_line(&done.task_prompt),
            status: done.status.clone(),
            depth,
        });
        push_subagents(rows, app, &done.child_session_id, depth + 1, which);
    }
    if which == AgentRows::Sidebar {
        push_shell_tasks(rows, app, parent, depth);
    }
}

/// Appends the background shell tasks session `session` started.
fn push_shell_tasks(rows: &mut Vec<SidebarRow>, app: &App, session: &str, depth: usize) {
    rows.extend(
        app.bg_tasks
            .iter()
            .filter(|bg| bg.session_id == session)
            .map(|bg| SidebarRow::ShellTask {
                task_id: bg.id.clone(),
                session_id: bg.session_id.clone(),
                command: bg.command.clone(),
                status: bg.status.clone(),
                depth,
            }),
    );
}

/// Whether `session_id` is a team leader's session: a listed one, or one
/// deleted from the pane (whose task may still be winding down, or sit in
/// the finished history).
fn is_leader_session(app: &App, session_id: &str) -> bool {
    app.sidebar.dismissed_leaders.contains(session_id)
        || app
            .sidebar
            .leaders
            .iter()
            .any(|leader| leader.session_id == session_id)
}

/// Appends the team leaders spawned by session `parent`, each followed by
/// its team's teammates unless it is collapsed.
fn push_team_rows(rows: &mut Vec<SidebarRow>, app: &App, parent: &str, which: AgentRows) {
    for leader in app.sidebar.leaders.iter().filter(|l| l.parent_id == parent) {
        let task = app
            .active_tasks
            .iter()
            .find(|task| task.child_session_id == leader.session_id);
        let running = task.is_some();
        let suspended =
            task.is_some_and(|task| task.status == codemason_agent::task::TaskStatus::Suspended);
        let state = match (running, leader.team_active) {
            (true, _) => LeaderState::Running,
            (false, true) => LeaderState::Crashed,
            (false, false) => LeaderState::Done,
        };
        let collapsed = which == AgentRows::Sidebar
            && app.sidebar.collapsed_leaders.contains(&leader.session_id);
        rows.push(SidebarRow::TeamLeader {
            session_id: leader.session_id.clone(),
            team_name: leader.team_name.clone(),
            task: leader.task.clone(),
            state,
            suspended,
            collapsed,
        });
        if collapsed {
            continue;
        }
        // Shell tasks the leader and its teammates started are listed under
        // them, at the teammates' indent and one deeper.
        match which {
            AgentRows::Sidebar => push_shell_tasks(rows, app, &leader.session_id, 2),
            AgentRows::All => push_subagents(rows, app, &leader.session_id, 2, which),
        }
        for mate in &leader.teammates {
            rows.push(SidebarRow::Teammate {
                session_id: mate.session_id.clone(),
                leader_session_id: leader.session_id.clone(),
                team_name: leader.team_name.clone(),
                agent_id: mate.agent_id.clone(),
                name: mate.name.clone(),
                status: mate.status,
                waiting_for: mate.waiting_for.clone(),
                task: mate.task.clone(),
            });
            if let Some(session) = &mate.session_id {
                match which {
                    AgentRows::Sidebar => push_shell_tasks(rows, app, session, 3),
                    AgentRows::All => push_subagents(rows, app, session, 3, which),
                }
            }
        }
    }
}

/// Shows or hides the teammate rows of the leader whose session is
/// `session_id` (the disclosure triangle on its row, `Left`/`Right`).
///
/// # Arguments
///
/// * `app` - the application.
/// * `session_id` - the leader's session.
pub fn toggle_leader(app: &mut App, session_id: &str) {
    let collapsed = &mut app.sidebar.collapsed_leaders;
    if !collapsed.remove(session_id) {
        collapsed.insert(session_id.to_string());
    }
}

/// The `Active` teams visible from the launch project, plus those bound to
/// a live manager wherever they live.
fn active_teams(app: &App) -> Vec<(TeamConfig, Vec<Task>)> {
    let mut dirs: Vec<std::path::PathBuf> = TeamStore::list_teams(&app.cwd_path)
        .into_iter()
        .map(|(_, dir, _)| dir)
        .collect();
    for manager in app.session_processor.team_managers.all() {
        if !dirs.contains(&manager.team_dir) {
            dirs.push(manager.team_dir.clone());
        }
    }
    dirs.iter()
        .filter_map(|dir| match TeamStore::load(dir) {
            Ok(store) => Some((dir, store.config)),
            Err(e) => {
                tracing::debug!(dir = %dir.display(), error = %e, "session sidebar: team not read");
                None
            }
        })
        .filter(|(_, team)| team.status == TeamStatus::Active)
        .map(|(dir, team)| {
            // The task list names what each teammate waits on; a team without
            // one (or an unreadable one) simply shows no waits.
            let tasks = TaskStore::open(dir)
                .and_then(|store| store.read())
                .map(|list| list.tasks)
                .unwrap_or_else(|e| {
                    tracing::debug!(dir = %dir.display(), error = %e, "session sidebar: tasks not read");
                    Vec::new()
                });
            (team, tasks)
        })
        .collect()
}

/// The teammates whose unfinished tasks the task of `agent_id` depends on,
/// as the "Waiting for:" line of a blocked teammate's tooltip shows them.
///
/// Each predecessor that is neither completed nor cancelled is named by its
/// assignee's teammate name, or `task <id>` when no teammate holds it.
/// Names are listed once each, in dependency order.
///
/// # Arguments
/// * `team` - the team, for mapping agent ids to teammate names.
/// * `tasks` - the team's task list.
/// * `agent_id` - the teammate whose waits are wanted.
///
/// # Returns
/// The names it is waiting on; empty when it waits on nothing.
#[must_use]
pub fn waiting_for_names(team: &TeamConfig, tasks: &[Task], agent_id: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let own = tasks
        .iter()
        .filter(|task| task.assigned_to.as_deref() == Some(agent_id) && !task.status.is_terminal());
    for task in own {
        for dep in &task.depends_on {
            let Some(pred) = tasks.iter().find(|t| &t.id == dep) else {
                continue;
            };
            if pred.status.is_terminal() {
                continue;
            }
            let name = pred
                .assigned_to
                .as_deref()
                .and_then(|id| team.members.iter().find(|m| m.agent_id == id))
                .map_or_else(|| format!("task {}", pred.id), |m| m.name.clone());
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

/// The sidebar's copy of team member `member`: what its row and tooltip
/// show.
fn sidebar_teammate(
    team: &TeamConfig,
    tasks: &[Task],
    member: &codemason_agent::team::TeamMember,
) -> SidebarTeammate {
    let own: Vec<&Task> = tasks
        .iter()
        .filter(|task| task.assigned_to.as_deref() == Some(member.agent_id.as_str()))
        .collect();
    let done = own
        .iter()
        .filter(|task| task.status == codemason_agent::team::TaskStatus::Completed)
        .count();
    let current = member
        .current_task_id
        .as_deref()
        .and_then(|id| tasks.iter().find(|task| task.id == id))
        .map(|task| task.title.clone());
    let task = current
        .or_else(|| member.spawn_prompt.as_deref().map(first_line))
        .unwrap_or_default();
    SidebarTeammate {
        session_id: member.session_id.clone(),
        agent_id: member.agent_id.clone(),
        name: member.name.clone(),
        status: member.status,
        waiting_for: waiting_for_names(team, tasks, &member.agent_id),
        agent_type: member.agent_type.clone(),
        task: first_line(&task),
        model: member
            .model_override
            .as_ref()
            .map(|m| format!("{}/{}", m.provider_id, m.model_id)),
        created_at: member.created_at,
        claimed: own.len(),
        done,
    }
}

/// Records in [`SidebarState::leader_agents`] whether each running task's
/// agent resolves to a team-leader role, for names not yet known.
fn resolve_leader_agents(app: &mut App) {
    let unknown: BTreeSet<String> = app
        .active_tasks
        .iter()
        .filter(|task| !app.sidebar.leader_agents.contains_key(&task.agent_name))
        .map(|task| task.agent_name.clone())
        .collect();
    if unknown.is_empty() {
        return;
    }
    let config = app.session_processor.load_config_cached();
    for name in unknown {
        let leader =
            codemason_agent::agent::resolve_agent_with_customs(&name, &config, &app.cwd_path)
                .is_ok_and(|agent| agent.role == codemason_agent::agent::AgentRole::TeamLeader);
        app.sidebar.leader_agents.insert(name, leader);
    }
}

/// Rebuilds [`SidebarState::leaders`]: leaders whose task runs now (found by
/// the agent's team-leader role), leads of `Active` teams (whose task may be
/// gone after a crash or a restart), and leaders listed before whose team
/// has since been cleaned up.
fn refresh_teams(app: &mut App) {
    app.sidebar.teams_dirty = false;
    // The teammates' message counts and live statuses, from their stores.
    app.refresh_team_member_session_ids();
    restore_subagent_parents(app);
    let active = active_teams(app);
    resolve_leader_agents(app);
    let mut leaders = std::mem::take(&mut app.sidebar.leaders);
    let mut read_failed = false;
    let known = match load_known_leaders(&app.storage) {
        Some(known) => known,
        None => {
            read_failed = true;
            BTreeMap::new()
        }
    };
    // Leaders recorded before a restart, finished or not.
    for (session_id, record) in &known {
        if leaders.iter().any(|l| &l.session_id == session_id) {
            continue;
        }
        match parent_of(app, session_id) {
            Ok(Some(parent_id)) => leaders.push(SidebarLeader {
                session_id: session_id.clone(),
                parent_id: top_level_of(app, &parent_id),
                agent_name: Some(record.agent_name.clone()),
                team_name: record.team_name.clone(),
                task: String::new(),
                team_active: false,
                teammates: Vec::new(),
            }),
            Ok(None) => {}
            Err(_) => read_failed = true,
        }
    }
    if !push_stored_leaders(app, &mut leaders) {
        read_failed = true;
    }
    for task in &app.active_tasks {
        let is_leader = app
            .sidebar
            .leader_agents
            .get(&task.agent_name)
            .copied()
            .unwrap_or(false)
            || active
                .iter()
                .any(|(team, _)| team.lead_session_id == task.child_session_id);
        if !is_leader {
            continue;
        }
        match leaders
            .iter_mut()
            .find(|l| l.session_id == task.child_session_id)
        {
            Some(leader) => {
                leader.agent_name = Some(task.agent_name.clone());
                leader.task = first_line(&task.task_prompt);
            }
            None => leaders.push(SidebarLeader {
                session_id: task.child_session_id.clone(),
                parent_id: top_level_of(app, &task.parent_session_id),
                agent_name: Some(task.agent_name.clone()),
                team_name: String::new(),
                task: first_line(&task.task_prompt),
                team_active: false,
                teammates: Vec::new(),
            }),
        }
    }
    for (team, _) in &active {
        if leaders.iter().any(|l| l.session_id == team.lead_session_id) {
            continue;
        }
        match parent_of(app, &team.lead_session_id) {
            Ok(Some(parent_id)) => leaders.push(SidebarLeader {
                session_id: team.lead_session_id.clone(),
                parent_id: top_level_of(app, &parent_id),
                agent_name: None,
                team_name: team.name.clone(),
                task: String::new(),
                team_active: false,
                teammates: Vec::new(),
            }),
            Ok(None) => {}
            Err(_) => read_failed = true,
        }
    }
    for leader in &mut leaders {
        match active
            .iter()
            .find(|(team, _)| team.lead_session_id == leader.session_id)
        {
            Some((team, tasks)) => {
                leader.team_name = team.name.clone();
                leader.team_active = true;
                let dismissed = &app.sidebar.dismissed_teammates;
                leader.teammates = team
                    .members
                    .iter()
                    .filter(|m| {
                        !dismissed.contains(&(leader.session_id.clone(), m.agent_id.clone()))
                    })
                    .map(|member| sidebar_teammate(team, tasks, member))
                    .collect();
            }
            None => {
                leader.team_active = false;
                leader.teammates.clear();
            }
        }
    }
    // A leader whose parent has left the sidebar (archived, deleted) goes;
    // before the session list has loaded nothing is known to have left, so
    // nothing is pruned and the records are left as they are.
    if !app.sidebar.sessions_loaded {
        app.sidebar.leaders = leaders;
        return;
    }
    let listed: HashSet<&str> = app
        .sidebar
        .groups
        .iter()
        .flat_map(|g| g.sessions.iter().map(|s| s.id.as_str()))
        .collect();
    let dismissed = &app.sidebar.dismissed_leaders;
    // Every leader whose session still exists stays recorded, listed or not:
    // a parent hidden for now (archived, filtered out) must not erase it.
    let recorded: BTreeMap<String, KnownLeader> = leaders
        .iter()
        .filter(|l| !dismissed.contains(&l.session_id))
        .filter_map(|l| {
            Some((
                l.session_id.clone(),
                KnownLeader {
                    agent_name: l.agent_name.clone()?,
                    team_name: l.team_name.clone(),
                },
            ))
        })
        .collect();
    if !read_failed && recorded != known {
        save_known_leaders(&app.storage, &recorded);
    }
    leaders.retain(|l| listed.contains(l.parent_id.as_str()) && !dismissed.contains(&l.session_id));
    leaders.sort_by(|a, b| {
        (a.team_name.as_str(), a.session_id.as_str())
            .cmp(&(b.team_name.as_str(), b.session_id.as_str()))
    });
    app.sidebar.leaders = leaders;
}

/// Adds the finished leaders found in storage (sub-agent sessions with
/// teammate children) that `leaders` lacks, so a leader whose team was
/// cleaned up and whose record was lost is still listed. Its agent is taken
/// to be the built-in `team-leader`.
///
/// Returns `false` when storage could not be read, so the caller knows the
/// list is incomplete and must not rewrite the recorded leaders from it.
fn push_stored_leaders(app: &App, leaders: &mut Vec<SidebarLeader>) -> bool {
    let stored = match app.storage.list_leader_sessions() {
        Ok(stored) => stored,
        Err(e) => {
            tracing::warn!(error = %e, "session sidebar: leader sessions not read");
            return false;
        }
    };
    for row in stored {
        if leaders.iter().any(|l| l.session_id == row.id) {
            continue;
        }
        let Some(parent_id) = row.parent_id else {
            continue;
        };
        leaders.push(SidebarLeader {
            parent_id: top_level_of(app, &parent_id),
            agent_name: Some("team-leader".to_string()),
            team_name: String::new(),
            task: first_line(&row.title),
            team_active: false,
            teammates: Vec::new(),
            session_id: row.id,
        });
    }
    true
}

/// Settings key holding the team leaders the sidebar has seen, so a
/// finished leader stays listed (and resumes as its own agent) after a
/// restart.
const KNOWN_LEADERS_KEY: &str = "team.leaders";

/// A team leader recorded under [`KNOWN_LEADERS_KEY`], keyed by its session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct KnownLeader {
    /// The agent the leader runs as.
    agent_name: String,
    /// The leader's team; empty when it never created one.
    #[serde(default)]
    team_name: String,
}

/// The recorded leaders; `Some(empty)` when nothing is stored, `None` when the
/// record could not be read or parsed (so callers must not rewrite it from an
/// incomplete view).
fn load_known_leaders(storage: &Storage) -> Option<BTreeMap<String, KnownLeader>> {
    match storage.get_setting(KNOWN_LEADERS_KEY) {
        Ok(Some(json)) => match serde_json::from_str(&json) {
            Ok(known) => Some(known),
            Err(e) => {
                tracing::warn!(error = %e, "ignoring malformed recorded team leaders");
                None
            }
        },
        Ok(None) => Some(BTreeMap::new()),
        Err(e) => {
            tracing::warn!(error = %e, "recorded team leaders not read");
            None
        }
    }
}

/// Records `leaders`; a failure is logged only.
fn save_known_leaders(storage: &Storage, leaders: &BTreeMap<String, KnownLeader>) {
    match serde_json::to_string(leaders) {
        Ok(json) => {
            if let Err(e) = storage.set_setting(KNOWN_LEADERS_KEY, &json) {
                tracing::warn!(error = %e, "recorded team leaders not saved");
            }
        }
        Err(e) => tracing::warn!(error = %e, "recorded team leaders not encoded"),
    }
}

/// Drops the record of leader `session_id` (its Delete in the pane), so it
/// is not listed again after a restart.
pub(crate) fn forget_leader(app: &App, session_id: &str) {
    let Some(mut known) = load_known_leaders(&app.storage) else {
        return;
    };
    if known.remove(session_id).is_some() {
        save_known_leaders(&app.storage, &known);
    }
}

/// Fills [`App::subagent_parents`] from the stored sessions for every running
/// task's ancestors it lacks. The map is kept in memory only, so after a
/// restart a sub-agent spawned by a session that is no longer running (a
/// finished sub-agent the user prompted again) would otherwise have no
/// listed ancestor and no row.
fn restore_subagent_parents(app: &mut App) {
    let starts: Vec<String> = app
        .active_tasks
        .iter()
        .map(|task| task.parent_session_id.clone())
        .collect();
    for start in starts {
        let mut session = start;
        for _ in 0..MAX_SUBAGENT_DEPTH {
            if let Some(up) = app.subagent_parents.get(&session) {
                session = up.clone();
                continue;
            }
            let Ok(Some(up)) = parent_of(app, &session) else {
                break;
            };
            app.subagent_parents.insert(session, up.clone());
            session = up;
        }
    }
}

/// The top-level session `session_id` descends from (itself when it has no
/// parent), by [`App::subagent_parents`] and then the stored sessions. A team
/// leader is listed under this session, whichever sub-agent spawned it.
fn top_level_of(app: &App, session_id: &str) -> String {
    let mut session = session_id.to_string();
    for _ in 0..MAX_SUBAGENT_DEPTH {
        let up = app.subagent_parents.get(&session).cloned().or_else(|| {
            match parent_of(app, &session) {
                Ok(parent) => parent,
                Err(_) => None,
            }
        });
        match up {
            Some(up) => session = up,
            None => break,
        }
    }
    session
}

/// The parent of session `session_id`, from storage.
///
/// # Errors
///
/// Returns a message when storage cannot be read, so a caller can tell a
/// storage failure from a session that has no parent.
fn parent_of(app: &App, session_id: &str) -> Result<Option<String>, String> {
    match app.storage.get_session(session_id) {
        Ok(row) => Ok(row.and_then(|row| row.parent_id)),
        Err(e) => {
            tracing::warn!(error = %e, "session sidebar: team leader session not read");
            Err(e.to_string())
        }
    }
}

/// Compact age of an RFC 3339 timestamp: `now`, `5m`, `3h`, `4d` or `2w`.
///
/// # Arguments
///
/// * `timestamp` - RFC 3339 time.
/// * `now` - the reference time.
///
/// # Returns
///
/// The age, or an empty string when `timestamp` does not parse.
pub fn relative_age(timestamp: &str, now: chrono::DateTime<chrono::Utc>) -> String {
    let Ok(then) = chrono::DateTime::parse_from_rfc3339(timestamp) else {
        return String::new();
    };
    let secs = (now - then.with_timezone(&chrono::Utc))
        .num_seconds()
        .max(0);
    match secs {
        0..60 => "now".to_string(),
        60..3_600 => format!("{}m", secs / 60),
        3_600..86_400 => format!("{}h", secs / 3_600),
        86_400..604_800 => format!("{}d", secs / 86_400),
        _ => format!("{}w", secs / 604_800),
    }
}

/// The execution backend session `id` runs on: its own, else the global one.
///
/// # Arguments
///
/// * `app` - the App whose cached sidebar data is read.
/// * `id` - the session id.
///
/// # Returns
///
/// The backend kind.
pub fn backend_of(app: &App, id: &str) -> ExecutionBackendKind {
    app.sidebar
        .backends
        .get(id)
        .copied()
        .unwrap_or(app.sidebar.default_backend)
}

/// Attention of the session `id`: its open view's state, or `Unread` when
/// an otherwise idle session is marked unread in storage.
#[doc(hidden)]
pub fn attention_of(app: &App, id: &str) -> Attention {
    let live = if app.session.session_id.as_deref() == Some(id) {
        app.session.attention()
    } else {
        app.background
            .iter()
            .find(|v| v.session_id.as_deref() == Some(id))
            .map_or(Attention::Idle, |v| v.attention())
    };
    if live == Attention::Idle && app.sidebar.unread.contains(id) {
        Attention::Unread
    } else {
        live
    }
}

/// Truncates `text` to `max` characters, marking a cut with `..`.
pub fn fit(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let keep = max.saturating_sub(2);
    let mut out: String = text.chars().take(keep).collect();
    out.push_str(&"..".chars().take(max - keep).collect::<String>());
    out
}

/// Session ids in sidebar order (pins first), ignoring collapse and filter.
fn ordered_session_ids(app: &App) -> Vec<String> {
    sections(app)
        .into_iter()
        .flat_map(|section| section.sessions)
        .map(|(s, _)| s.id.clone())
        .collect()
}

/// Reports a failed session action on the status line.
pub(crate) fn report(app: &mut App, result: Result<(), String>) {
    if let Err(message) = result {
        app.status = crate::status_text::session_refused(message);
    }
    app.sidebar.dirty = true;
}

/// Focuses the session `step` places away in sidebar order (FR-12),
/// skipping sessions that cannot be opened from this directory.
fn cycle_session(app: &mut App, forward: bool) {
    refresh_if_dirty(app);
    let ids = ordered_session_ids(app);
    if ids.is_empty() {
        return;
    }
    let current = app
        .session
        .session_id
        .as_deref()
        .and_then(|id| ids.iter().position(|s| s == id));
    let len = ids.len();
    let start = current.unwrap_or(if forward { len - 1 } else { 0 });
    let mut last_error = None;
    for step in 1..=len {
        let index = if forward {
            (start + step) % len
        } else {
            (start + len - step % len) % len
        };
        match app.switch_to_session(&ids[index]) {
            Ok(()) => {
                app.sidebar.dirty = true;
                return;
            }
            Err(e) => last_error = Some(e),
        }
    }
    if let Some(e) = last_error {
        app.status = crate::status_text::session_refused(e);
    }
}

/// Shows and focuses, focuses, or hides the sidebar (`Alt+S`, FR-10). A key
/// from the window of a session never hides it.
pub fn toggle(app: &mut App) {
    let is_in_front = app.sidebar.visible && app.sidebar.focused;
    if !app.toggle_shows(is_in_front) {
        hide(app);
        return;
    }
    app.sidebar.visible = true;
    app.sidebar.focused = true;
    app.sidebar.save(&app.storage);
}

/// Hides the sidebar and takes the keyboard from it, saving the preference,
/// as the third `Alt+S` press does. Frontends with their own close control
/// (the GUI's dock tab) call this.
pub fn hide(app: &mut App) {
    app.sidebar.visible = false;
    app.sidebar.focused = false;
    app.sidebar.save(&app.storage);
}

/// Takes the keyboard from the sidebar, leaving it shown, as a mouse press
/// outside it does. Frontends that move the keyboard elsewhere (the GUI,
/// when a pane toggled on covers the sidebar's tab) call this.
pub fn unfocus(app: &mut App) {
    app.sidebar.focused = false;
}

/// Acts on the row at `index`: open a session, toggle a section, or switch.
fn activate_row(app: &mut App, index: usize) {
    let rows = build_rows(app);
    match rows.get(index) {
        Some(SidebarRow::NewSession) => {
            let result = app.open_new_session();
            report(app, result);
            app.sidebar.focused = false;
        }
        Some(SidebarRow::Search) => start_filter(app),
        Some(SidebarRow::Spacer) => {}
        Some(SidebarRow::Header { key, .. }) => toggle_section(app, key, None),
        Some(
            SidebarRow::Session { id, .. }
            | SidebarRow::SubAgent { id, .. }
            | SidebarRow::FinishedSubAgent { id, .. }
            | SidebarRow::TeamLeader { session_id: id, .. }
            | SidebarRow::Teammate {
                session_id: Some(id),
                ..
            },
        ) => {
            let result = app.switch_to_session(id);
            report(app, result);
            app.sidebar.focused = false;
        }
        // A shell task has no session to open; its row icons and menu act
        // on it.
        Some(SidebarRow::ShellTask { .. }) => {}
        // A teammate that has not started (a swarm subtask waiting on its
        // dependencies) is a dimmed placeholder with no session: it does
        // nothing until its session exists and it becomes a full row.
        Some(SidebarRow::Teammate {
            session_id: None, ..
        }) => {}
        None => {}
    }
}

/// The nearest selectable row to `index`, moving `forward` (down) or back
/// past [`SidebarRow::Spacer`] rows, and the other way when that runs off
/// the end.
#[doc(hidden)]
pub fn selectable(rows: &[SidebarRow], index: usize, forward: bool) -> usize {
    let is_spacer = |i: usize| matches!(rows.get(i), Some(SidebarRow::Spacer));
    if !is_spacer(index) {
        return index;
    }
    let ahead = if forward {
        (index + 1..rows.len()).find(|&i| !is_spacer(i))
    } else {
        (0..index).rev().find(|&i| !is_spacer(i))
    };
    let behind = || {
        if forward {
            (0..index).rev().find(|&i| !is_spacer(i))
        } else {
            (index + 1..rows.len()).find(|&i| !is_spacer(i))
        }
    };
    ahead.or_else(behind).unwrap_or(index)
}

/// Starts typing a new filter (the `/` key and the `/ Search` row).
fn start_filter(app: &mut App) {
    app.sidebar.filter_editing = true;
    app.sidebar.filter.clear();
    app.sidebar.filter_caret = TextCaret::default();
}

/// The project whose heading is under the cursor, if the cursor is on a
/// project heading (not the pinned one).
fn cursor_project(app: &App) -> Option<codemason_storage::ProjectRow> {
    match build_rows(app).get(app.sidebar.cursor) {
        Some(SidebarRow::Header { key, .. }) => app
            .sidebar
            .groups
            .iter()
            .find(|g| g.project_id == *key)
            .map(|g| g.project.clone()),
        _ => None,
    }
}

/// Collapses, expands (`Some`) or toggles (`None`) a section and saves it.
fn toggle_section(app: &mut App, key: &str, collapse: Option<bool>) {
    let collapsed = &mut app.sidebar.collapsed;
    let want = collapse.unwrap_or(!collapsed.contains(key));
    if want {
        collapsed.insert(key.to_string());
    } else {
        collapsed.remove(key);
    }
    app.sidebar.save(&app.storage);
}

/// Opens the `Rename session` dialog for session `id` (`F2` and the menu's
/// `Rename`).
pub(crate) fn begin_rename(app: &mut App, id: &str) {
    let result = crate::rename_dialog::open(app, id);
    report(app, result);
}

/// Focuses session `id`, puts `text` in the input with the cursor at its
/// end, and returns focus to the input. Nothing is prefilled when the
/// session cannot be focused.
pub(crate) fn begin_prefill(app: &mut App, id: &str, text: &str) {
    let result = app.switch_to_session(id);
    let ok = result.is_ok();
    report(app, result);
    if ok {
        prefill_input(app, text);
    }
}

/// Puts `text` in the input with the cursor at its end and returns focus
/// to the input.
pub(crate) fn prefill_input(app: &mut App, text: &str) {
    app.session.input_cursor = text.chars().count();
    app.session.input = text.to_string();
    app.sidebar.focused = false;
}

/// Opens the context menu for the row under the cursor: a session's, the
/// selection's (on a selected session) or a project heading's.
fn open_menu_at_cursor(app: &mut App) {
    let state = &app.sidebar;
    let line = state.cursor.saturating_sub(state.scroll);
    let row_y = state.area.y + 1 + u16::try_from(line).unwrap_or(u16::MAX);
    open_menu_for_row(app, app.sidebar.cursor, row_y);
}

/// Opens the context menu for row `index`, painted at screen row `row_y`:
/// a session's (or the selection's), a project heading's, or an agent
/// row's ([`crate::session_menu::open_agent`]). Other rows have no menu.
///
/// # Returns
///
/// Whether a menu was opened.
fn open_menu_for_row(app: &mut App, index: usize, row_y: u16) -> bool {
    match build_rows(app).get(index) {
        Some(SidebarRow::Session { id, .. }) => {
            let id = id.clone();
            if app.sidebar.selected.len() > 1 && app.sidebar.selected.contains(&id) {
                crate::session_menu::open_selection(app, row_y);
            } else {
                crate::session_menu::open(app, &id, row_y);
            }
            true
        }
        Some(SidebarRow::Header { key, .. }) if is_project_key(app, key) => {
            let key = key.clone();
            crate::session_menu::open_project(app, &key, row_y);
            true
        }
        Some(
            row @ (SidebarRow::SubAgent { .. }
            | SidebarRow::FinishedSubAgent { .. }
            | SidebarRow::ShellTask { .. }
            | SidebarRow::TeamLeader { .. }
            | SidebarRow::Teammate { .. }),
        ) => match crate::agent_rows::target_of(row) {
            Some(target) => {
                crate::session_menu::open_agent(app, target, row_y);
                true
            }
            None => false,
        },
        Some(
            SidebarRow::Header { .. }
            | SidebarRow::NewSession
            | SidebarRow::Spacer
            | SidebarRow::Search,
        )
        | None => false,
    }
}

/// Whether section `key` is a listed project (not `Pinned`, not a user
/// section).
fn is_project_key(app: &App, key: &str) -> bool {
    app.sidebar.groups.iter().any(|g| g.project_id == key)
}

/// Adds session `id` to the selection, or takes it out.
fn toggle_selected(app: &mut App, id: &str) {
    let selected = &mut app.sidebar.selected;
    if !selected.remove(id) {
        selected.insert(id.to_string());
    }
}

/// The sessions listed under project `project_id`'s heading (not pinned,
/// not in a user section, matching the filter when one is set), newest
/// first. Collapsed sessions are included.
pub(crate) fn project_session_ids(app: &App, project_id: &str) -> Vec<String> {
    let filter = app.sidebar.filter.to_lowercase();
    sections(app)
        .into_iter()
        .find(|section| section.key == project_id)
        .map(|section| {
            section
                .sessions
                .into_iter()
                .filter(|(s, project)| matches_filter(s, project, &filter))
                .map(|(s, _)| s.id.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// The selected sessions the sidebar lists: a session hidden by the filter
/// is left out, so a selection action never reaches a session out of sight.
pub(crate) fn selected_ids(app: &App) -> Vec<String> {
    let filter = app.sidebar.filter.to_lowercase();
    sections(app)
        .into_iter()
        .flat_map(|section| section.sessions)
        .filter(|(s, project)| {
            app.sidebar.selected.contains(&s.id) && matches_filter(s, project, &filter)
        })
        .map(|(s, _)| s.id.clone())
        .collect()
}

/// Project ids in display order, and which of them have a heading drawn
/// now (the filter hides projects with no match).
fn project_ids_in_order(app: &App) -> (Vec<String>, HashSet<String>) {
    let shown: HashSet<String> = build_rows(app)
        .into_iter()
        .filter_map(|row| match row {
            SidebarRow::Header { key, .. } => Some(key),
            _ => None,
        })
        .collect();
    let order = sections(app)
        .into_iter()
        .filter(|section| is_project_key(app, &section.key))
        .map(|section| section.key)
        .collect();
    (order, shown)
}

/// The place project `project_id` moves to: the next drawn project above
/// (`up`) or below it, as `(from, to)` indexes into `order`.
fn project_move(
    order: &[String],
    shown: &HashSet<String>,
    project_id: &str,
    up: bool,
) -> Option<(usize, usize)> {
    let at = order.iter().position(|id| id == project_id)?;
    let to = if up {
        order[..at].iter().rposition(|id| shown.contains(id))?
    } else {
        at + 1 + order[at + 1..].iter().position(|id| shown.contains(id))?
    };
    Some((at, to))
}

/// Where project `project_id` can move: `(can move up, can move down)`.
pub(crate) fn project_moves(app: &App, project_id: &str) -> (bool, bool) {
    let (order, shown) = project_ids_in_order(app);
    (
        project_move(&order, &shown, project_id, true).is_some(),
        project_move(&order, &shown, project_id, false).is_some(),
    )
}

/// Moves project `project_id` past the next drawn project up or down and
/// saves the order. The cursor follows the heading.
pub(crate) fn move_project(app: &mut App, project_id: &str, up: bool) {
    let (mut order, shown) = project_ids_in_order(app);
    let Some((at, to)) = project_move(&order, &shown, project_id, up) else {
        return;
    };
    let moved = order.remove(at);
    order.insert(to, moved);
    app.sidebar.project_order = order;
    app.sidebar.save(&app.storage);
    if let Some(index) = build_rows(app)
        .iter()
        .position(|row| matches!(row, SidebarRow::Header { key, .. } if key == project_id))
    {
        app.sidebar.cursor = index;
    }
}

/// Every section key shown in the sidebar.
pub(crate) fn section_keys(app: &App) -> Vec<String> {
    sections(app)
        .into_iter()
        .map(|section| section.key)
        .collect()
}

/// Collapses every section (`true`) or expands every section (`false`).
pub(crate) fn set_all_collapsed(app: &mut App, collapse: bool) {
    if collapse {
        let keys = section_keys(app);
        app.sidebar.collapsed.extend(keys);
    } else {
        app.sidebar.collapsed.clear();
    }
    app.sidebar.save(&app.storage);
}

/// The session id under the cursor, if the cursor is on a session row.
fn cursor_session(app: &App) -> Option<String> {
    match build_rows(app).get(app.sidebar.cursor) {
        Some(SidebarRow::Session { id, .. }) => Some(id.clone()),
        _ => None,
    }
}

/// A key of the session list that works wherever the keyboard is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionKey {
    /// `Alt+S`: show, focus or hide the list.
    List,
    /// `Ctrl+N`: start a session.
    New,
    /// `Ctrl+Up`: the session above in the list.
    Previous,
    /// `Ctrl+Down`: the session below in the list.
    Next,
    /// `Alt+R`: the session that was selected before.
    Recent,
}

impl SessionKey {
    /// What `key` is, if it is one of them.
    fn of(key: KeyInput) -> Option<Self> {
        let ctrl = key.mods.contains(Modifiers::CTRL);
        let alt = key.mods.contains(Modifiers::ALT);
        match key.key {
            Key::Char('s') if alt => Some(Self::List),
            Key::Char('n') if ctrl => Some(Self::New),
            Key::Up if ctrl => Some(Self::Previous),
            Key::Down if ctrl => Some(Self::Next),
            Key::Char('r') if alt => Some(Self::Recent),
            _ => None,
        }
    }
}

/// Does in the main window what `key` stands for.
pub(crate) fn run_session_key(app: &mut App, key: SessionKey) {
    match key {
        SessionKey::List => toggle(app),
        SessionKey::New => {
            let result = app.open_new_session();
            report(app, result);
        }
        SessionKey::Previous => cycle_session(app, false),
        SessionKey::Next => cycle_session(app, true),
        SessionKey::Recent => {
            let recent = app
                .background
                .iter()
                .next()
                .and_then(|v| v.session_id.clone());
            match recent {
                Some(id) => {
                    let result = app.switch_to_session(&id);
                    report(app, result);
                }
                None => app.status = "[warn] session: no other open session".to_string(),
            }
        }
    }
}

/// Handles a key in chat mode.
///
/// # Arguments
///
/// * `app` - the application.
/// * `key` - the key event (after every modal dialog had its chance).
///
/// # Returns
///
/// `true` when the sidebar consumed the key.
pub fn handle_key(app: &mut App, key: KeyInput) -> bool {
    if crate::new_session_dialog::handle_key(app, key) {
        return true;
    }
    if crate::rename_dialog::handle_key(app, key) {
        return true;
    }
    if crate::project_properties::handle_key(app, key) {
        return true;
    }
    if crate::session_menu::handle_key(app, key) {
        return true;
    }
    let ctrl = key.mods.contains(Modifiers::CTRL);
    let alt = key.mods.contains(Modifiers::ALT);
    if let Some(session_key) = SessionKey::of(key) {
        if !app.ask_for_session_key(session_key) {
            run_session_key(app, session_key);
        }
        return true;
    }
    // The list is in the main window, and so is the keyboard it has.
    if !app.sidebar.focused || !app.sidebar.visible || app.in_session_window() {
        return false;
    }
    // An Alt+letter chord the arms above do not bind (Alt+L, Alt+M, ...) is
    // a global shortcut, not a sidebar letter: it falls through to the input
    // handler, so Alt+M toggles the memory panel instead of opening the
    // session menu. Ctrl+Alt is left alone (AltGr).
    if alt && !ctrl && matches!(key.key, Key::Char(_)) {
        return false;
    }
    if app.sidebar.filter_editing {
        match key.key {
            Key::Enter | Key::Esc => app.sidebar.filter_editing = false,
            // Everything else edits the filter at its caret, so `Left`/`Right`/
            // `Home`/`End` move the caret and a `Delete` removes the character
            // under it instead of only the last one.
            other => {
                if let Some(edit) = caret_edit_of(other, key.mods) {
                    app.sidebar
                        .filter_caret
                        .apply(&mut app.sidebar.filter, edit);
                }
            }
        }
        app.sidebar.cursor = 0;
        return true;
    }
    let page = usize::from(app.sidebar.area.height.saturating_sub(2)).max(1);
    let rows = build_rows(app);
    let last = rows.len().saturating_sub(1);
    let state = &mut app.sidebar;
    match key.key {
        Key::Up => state.cursor = selectable(&rows, state.cursor.saturating_sub(1), false),
        Key::Down => state.cursor = selectable(&rows, (state.cursor + 1).min(last), true),
        Key::PageUp => {
            state.cursor = selectable(&rows, state.cursor.saturating_sub(page), false);
        }
        Key::PageDown => {
            state.cursor = selectable(&rows, (state.cursor + page).min(last), true);
        }
        Key::Home => state.cursor = 0,
        Key::End => state.cursor = selectable(&rows, last, false),
        Key::Enter => activate_row(app, app.sidebar.cursor),
        // On an agent row (a session too) `Space` asks to pause or run it
        // and `Delete` to delete it; elsewhere, and on a session with
        // nothing to pause or run, `Space` acts like `Enter`.
        Key::Char(' ') => {
            let index = app.sidebar.cursor;
            let idle_session = match build_rows(app).get(index) {
                Some(row @ SidebarRow::Session { .. }) => crate::agent_rows::target_of(row)
                    .is_some_and(|t| !crate::agent_rows::toggle_of(app, &t).enabled),
                Some(_) | None => false,
            };
            if idle_session
                || !crate::agent_rows::request_row(
                    app,
                    index,
                    crate::agent_rows::RowRequest::Toggle,
                )
            {
                activate_row(app, index);
            }
        }
        Key::Delete => {
            let index = app.sidebar.cursor;
            crate::agent_rows::request_row(app, index, crate::agent_rows::RowRequest::Delete);
        }
        Key::Left | Key::Right => match build_rows(app).get(app.sidebar.cursor) {
            Some(SidebarRow::Header { key: section, .. }) => {
                let section = section.clone();
                toggle_section(app, &section, Some(key.key == Key::Left));
            }
            // `Left` hides a leader's teammates, `Right` shows them.
            Some(SidebarRow::TeamLeader {
                session_id,
                collapsed,
                ..
            }) => {
                if *collapsed != (key.key == Key::Left) {
                    let session_id = session_id.clone();
                    toggle_leader(app, &session_id);
                }
            }
            Some(
                SidebarRow::NewSession
                | SidebarRow::Spacer
                | SidebarRow::Search
                | SidebarRow::Session { .. }
                | SidebarRow::SubAgent { .. }
                | SidebarRow::FinishedSubAgent { .. }
                | SidebarRow::ShellTask { .. }
                | SidebarRow::Teammate { .. },
            )
            | None => {}
        },
        Key::Char('/') => start_filter(app),
        // On a project heading: `n` starts a session in that project, `b`
        // starts one on its own branch (both ask for the name first).
        Key::Char('n') => {
            if let Some(project) = cursor_project(app) {
                let result = crate::new_session_dialog::open(app, &project.id, false);
                report(app, result);
            }
        }
        Key::Char('b') => {
            if let Some(project) = cursor_project(app) {
                let result = crate::new_session_dialog::open(app, &project.id, true);
                report(app, result);
            }
        }
        Key::Char('p') => {
            if let Some(id) = cursor_session(app) {
                let result = app.toggle_session_pin(&id);
                report(app, result);
            }
        }
        Key::Char('a') => {
            if let Some(id) = cursor_session(app) {
                let result = app.archive_session_by_id(&id);
                report(app, result);
            }
        }
        Key::F(2) => {
            if let Some(id) = cursor_session(app) {
                begin_rename(app, &id);
            }
        }
        Key::Char('m') => open_menu_at_cursor(app),
        Key::Char('v') => {
            if let Some(id) = cursor_session(app) {
                toggle_selected(app, &id);
            }
        }
        Key::Char('u') => {
            if let Some(id) = cursor_session(app) {
                let result = app.toggle_session_unread(&id);
                report(app, result);
            }
        }
        Key::Char('f') => {
            if let Some(id) = cursor_session(app) {
                let result = app.fork_session_by_id(&id);
                report(app, result);
                app.sidebar.focused = false;
            }
        }
        Key::Char('D') => {
            if let Some(id) = cursor_session(app) {
                let result = app.request_delete_session(&id);
                report(app, result);
            }
        }
        Key::F(10) if key.mods.contains(Modifiers::SHIFT) => {
            open_menu_at_cursor(app);
        }
        Key::Esc if !state.selected.is_empty() => state.selected.clear(),
        Key::Esc if !state.filter.is_empty() => {
            state.filter.clear();
            state.cursor = 0;
        }
        Key::Esc | Key::Tab => state.focused = false,
        _ => {}
    }
    true
}

/// Acts on a click on row `index` (an index into [`build_rows`]), as a
/// left press on that row does: the sidebar takes the focus, a plain click
/// clears the multi-selection and acts on the row (opens a session, starts
/// the filter, toggles a section), and with `add_to_selection` (`Ctrl`+click)
/// a session row joins or leaves the selection instead. A spacer row, or an
/// index past the last row, only takes the focus.
///
/// Frontends that hit-test rows themselves (the GUI) call this.
///
/// # Arguments
///
/// * `app` - the application.
/// * `index` - the clicked row.
/// * `add_to_selection` - whether the click toggles a session's selection.
pub fn click_row(app: &mut App, index: usize, add_to_selection: bool) {
    app.sidebar.focused = true;
    let rows = build_rows(app);
    // `Ctrl`+click adds the session to the selection or takes it out; a
    // plain click clears the selection.
    if add_to_selection && let Some(SidebarRow::Session { id, .. }) = rows.get(index) {
        let id = id.clone();
        app.sidebar.cursor = index;
        toggle_selected(app, &id);
        return;
    }
    app.sidebar.selected.clear();
    if index < rows.len() && !matches!(rows.get(index), Some(SidebarRow::Spacer)) {
        app.sidebar.cursor = index;
        activate_row(app, index);
    }
}

/// Opens the context menu of row `index` (an index into [`build_rows`]), as
/// a right press on that row does: the session menu on a session row (the
/// selection's menu on a session of a multi-selection), the project menu on
/// a project heading. The sidebar takes the focus, and the cursor moves to
/// the row when a menu opens.
///
/// # Arguments
///
/// * `app` - the application.
/// * `index` - the row whose menu to open.
///
/// # Returns
///
/// Whether a menu was opened; other rows have none.
pub fn open_row_menu(app: &mut App, index: usize) -> bool {
    app.sidebar.focused = true;
    let line = index.saturating_sub(app.sidebar.scroll);
    let row_y = app
        .sidebar
        .area
        .y
        .saturating_add(1)
        .saturating_add(u16::try_from(line).unwrap_or(u16::MAX));
    let opened = open_menu_for_row(app, index, row_y);
    if opened {
        app.sidebar.cursor = index;
    }
    opened
}
