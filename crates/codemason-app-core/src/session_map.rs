//! What the session map draws: every session with its agents, runs and
//! pull/merge requests, as plain data (`docs/superpowers/specs/
//! 2026-12-26-session-map-design.md`).
//!
//! [`snapshot`] builds a [`Snapshot`] from what the sidebar caches and from the
//! open sessions in memory. It reads storage only through the sidebar's own
//! refresh, so drawing a snapshot costs no read at all. [`SessionMapState`] is
//! what has to outlive a snapshot: since when each session works or waits, and
//! the loops as last seen.
//!
//! Dependencies: [`crate::sessions_sidebar_state`] for the cached sessions,
//! requests and agent rows, [`crate::agent_rows`] for what waits on the user,
//! and `codemason-agent` for loops and the watcher's view of a request.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use codemason_agent::session::loop_state::LoopSpec;
use codemason_agent::task::TaskStatus;
use codemason_agent::team::MemberStatus;
use codemason_storage::{ProjectSessions, RequestKey, SessionRequest};

use crate::agent_rows::{PendingKind, awaits_user, pending_kind, view_of};
use crate::app::{App, SessionView, SpecOutcome};
use crate::message_blocks::SpecTaskRow;
use crate::sessions_sidebar_state::{
    LeaderState, SidebarRow, agent_depth, display_title, leader_label, ordered_projects,
    project_labels, refresh_if_dirty, session_agents,
};

/// Name of the box for sessions whose project record is gone.
pub const NO_PROJECT: &str = "No project";

/// What a session or an agent is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Work {
    /// A turn is running.
    Working,
    /// A permission request waits for the user.
    NeedsPermission,
    /// A question waits for the user.
    NeedsAnswer,
    /// A plan waits for the user's approval.
    NeedsPlan,
    /// The session does nothing and its `/spec impl` run has ended.
    SpecEnded,
    /// The session does nothing and its `/loop` has ended.
    LoopEnded,
    /// The session does nothing itself while Auto-fix watches its request.
    WaitsForAutofix,
    /// It finished and the user has not looked since.
    Unread,
    /// Its last run failed.
    Failed,
    /// Nothing to do.
    Idle,
    /// An agent the user paused.
    Paused,
    /// A teammate that waits for other teammates or for its leader.
    Blocked,
    /// An agent that has finished.
    Done,
}

/// How a pull/merge request stands: the first that applies, in this order,
/// except that [`Self::Unavailable`] replaces them all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestStatus {
    /// Auto-fix gave up and waits for the user.
    AutofixPaused,
    /// It conflicts with its target branch.
    Conflict,
    /// A check failed.
    ChecksFailed,
    /// Checks are still running.
    ChecksRunning,
    /// The Auto-fix watcher found that it can be merged.
    Ready,
    /// None of the others is known to apply.
    Open,
    /// The stored state could not be read.
    Unavailable,
}

/// Everything the map draws at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The projects with a shown session, in sidebar order.
    pub projects: Vec<MapProject>,
    /// How many sessions and requests are in each group, shown or not.
    pub counts: Counts,
    /// What waits for the user, the longest wait first, shown or not.
    pub waiting: Vec<Waiting>,
}

/// One project's box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapProject {
    /// The project's id; empty for [`NO_PROJECT`].
    pub id: String,
    /// The name the sidebar shows, or [`NO_PROJECT`].
    pub name: String,
    /// `host/path` of its remote, when it has one.
    pub remote: Option<String>,
    /// Its shown sessions.
    pub sessions: Vec<MapSession>,
    /// The open requests drawn in this box: those whose first shown session is
    /// in it.
    pub requests: Vec<MapRequest>,
}

/// One session's card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapSession {
    /// The session's id.
    pub id: String,
    /// The title the sidebar shows.
    pub title: String,
    /// The branch it works on, when it has one.
    pub branch: Option<String>,
    /// What it is doing.
    pub work: Work,
    /// Since when, for a session that is open in this process.
    pub since: Option<Instant>,
    /// The session it was forked from, when that one is shown too.
    pub forked_from: Option<String>,
    /// Its `/loop`, running or ended.
    pub loop_run: Option<MapLoop>,
    /// Its `/spec impl` run, live or ended.
    pub spec_run: Option<MapSpec>,
    /// Its agents, in sidebar order.
    pub agents: Vec<MapAgent>,
    /// Its open requests; each is in one [`MapProject::requests`].
    pub requests: Vec<RequestKey>,
}

/// The `/loop` of a session: its [`LoopSpec`] with the budgets that apply, and
/// its progress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapLoop {
    /// The goal, the check, the limits and the budgets.
    pub spec: Arc<LoopSpec>,
    /// Steps taken.
    pub steps: u32,
    /// Tokens used.
    pub tokens: u64,
    /// How it ended; `None` while it runs.
    pub end: Option<LoopEnd>,
}

/// How a loop ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopEnd {
    /// The status, as in `Event::LoopTerminated`.
    pub status: String,
    /// The result of its check command, if it ran one.
    pub verification: Option<String>,
    /// Why it ended, when there is more to say than the status.
    pub reason: Option<String>,
}

impl MapLoop {
    /// How far the loop has used up its budgets.
    ///
    /// # Returns
    ///
    /// The used share, 0 to 1, of the budget nearest to its limit; `None` for
    /// a loop without a limit.
    #[must_use]
    pub fn progress(&self) -> Option<f32> {
        let steps = self
            .spec
            .max_steps
            .map(|max| f64::from(self.steps) / f64::from(max.max(1)));
        let tokens = self
            .spec
            .cost_limit
            .map(|limit| self.tokens as f64 / limit.max(1) as f64);
        let nearest = steps.into_iter().chain(tokens).reduce(f64::max)?;
        Some(nearest.min(1.0) as f32)
    }
}

/// The `/spec impl` run of a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapSpec {
    /// The spec it implements.
    pub spec_id: String,
    /// The folder that holds the spec's folder.
    pub specs_root: PathBuf,
    /// Its tasks, as [`crate::app::SpecImplState::task_rows`] gives them.
    pub tasks: Vec<SpecTaskRow>,
    /// Where the run stands.
    pub state: SpecRunState,
}

/// Where a `/spec impl` run stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpecRunState {
    /// It works on a task.
    Running,
    /// It was halted, or its session failed, and it can go on.
    Paused,
    /// It ended before its last task, for this reason.
    Stopped(String),
    /// It ended after its last task.
    Finished(SpecOutcome),
}

/// One agent's card, below its session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapAgent {
    /// Tells it apart from every other agent.
    pub key: String,
    /// Its session; `None` for a teammate that has not started.
    pub session_id: Option<String>,
    /// The name the sidebar shows.
    pub name: String,
    /// What it is doing.
    pub work: Work,
    /// The teammates it waits for.
    pub waits_for: Vec<String>,
    /// 1 directly below the session, 2 below another agent, and so on.
    pub depth: usize,
}

/// One open pull/merge request's card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapRequest {
    /// Host, repository and number.
    pub key: RequestKey,
    /// Its title when last seen.
    pub title: String,
    /// Its address in the browser.
    pub url: String,
    /// How it stands.
    pub status: RequestStatus,
    /// One more fact, or empty: its target branch, open review threads or
    /// whether Auto-fix is on.
    pub detail: String,
    /// The first shown session it belongs to; the card is drawn below it.
    pub owner: String,
    /// The shown requests that come from the branch it targets.
    pub waits_for: Vec<RequestKey>,
}

/// How many sessions are in each group, and how many requests are open.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Sessions that work, or have an agent that does.
    pub working: usize,
    /// Entries of [`Snapshot::waiting`].
    pub needs_you: usize,
    /// Sessions in [`Work::WaitsForAutofix`].
    pub waits_for_autofix: usize,
    /// Open requests, each counted once.
    pub open_requests: usize,
    /// Sessions in no other group that have not failed.
    pub idle: usize,
}

/// Something that waits for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Waiting {
    /// A session or an agent with a permission request, question or plan.
    Session {
        /// Its own session; the parent's for an agent that has none.
        id: String,
    },
    /// A `/spec impl` run that is paused or has ended.
    SpecRun {
        /// The session that runs it.
        session_id: String,
    },
    /// A `/loop` that has ended.
    LoopEnd {
        /// The session it ran in.
        session_id: String,
    },
    /// A request whose Auto-fix is paused.
    Request {
        /// The request.
        key: RequestKey,
        /// The session whose Auto-fix is to be resumed.
        session_id: String,
    },
}

/// Which groups of sessions are shown; a session is shown while one of its
/// groups is. A failed session is always shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Filters {
    /// Sessions that work, or have an agent that does.
    pub working: bool,
    /// Sessions where something waits for the user.
    pub needs_you: bool,
    /// Sessions that wait for Auto-fix.
    pub waits_for_autofix: bool,
    /// Sessions with an open request.
    pub open_requests: bool,
    /// Sessions in no other group.
    pub idle: bool,
}

impl Default for Filters {
    /// Every group but the idle sessions.
    fn default() -> Self {
        Self {
            working: true,
            needs_you: true,
            waits_for_autofix: true,
            open_requests: true,
            idle: false,
        }
    }
}

/// What the clock of [`SessionMapState`] measures.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum ClockKey {
    /// The state of a session or an agent.
    Session(String),
    /// The wait of a spec run, by its session.
    SpecRun(String),
    /// The wait of an ended loop, by its session.
    LoopEnd(String),
    /// The wait of a request.
    Request(RequestKey),
}

impl From<&Waiting> for ClockKey {
    fn from(waiting: &Waiting) -> Self {
        match waiting {
            Waiting::Session { id } => Self::Session(id.clone()),
            Waiting::SpecRun { session_id } => Self::SpecRun(session_id.clone()),
            Waiting::LoopEnd { session_id } => Self::LoopEnd(session_id.clone()),
            Waiting::Request { key, .. } => Self::Request(key.clone()),
        }
    }
}

/// What the session map keeps between two snapshots.
#[derive(Debug, Default)]
pub struct SessionMapState {
    /// The present state of everything that works or waits, and since when.
    clock: HashMap<ClockKey, (Work, Instant)>,
    /// The running loops by session, as last seen.
    loops: HashMap<String, MapLoop>,
}

impl App {
    /// Since when session `id` has been in its present [`Work`].
    ///
    /// # Arguments
    ///
    /// * `id` - a session, or the session of an agent.
    ///
    /// # Returns
    ///
    /// When the change was noticed; `None` for a session that is not open in
    /// this process and waits for nothing.
    #[must_use]
    pub fn work_since(&self, id: &str) -> Option<Instant> {
        let key = ClockKey::Session(id.to_string());
        self.session_map.clock.get(&key).map(|(_, since)| *since)
    }

    /// Notes when a session, run or request entered its present state. Reads
    /// only what is in memory, so it runs with the map closed too: the longest
    /// wait has to be known when the map opens.
    pub(crate) fn update_work_clock(&mut self) {
        let mut present: Vec<(ClockKey, Work)> = Vec::new();
        for view in std::iter::once(&self.session).chain(self.background.iter()) {
            let asking = view
                .permission_queue
                .iter()
                .map(|request| &request.session_id)
                .chain(view.questions.iter().map(|q| &q.request.session_id));
            for id in view.session_id.iter().chain(asking) {
                present.push((ClockKey::Session(id.clone()), session_work(self, id)));
            }
            if let Some(id) = &view.session_id
                && view.spec_impl_state.is_some()
                && spec_is_paused(self, view, id)
            {
                present.push((ClockKey::SpecRun(id.clone()), Work::Paused));
            }
        }
        for key in &self.sidebar.paused_requests {
            present.push((ClockKey::Request(key.clone()), Work::Paused));
        }

        let now = Instant::now();
        let before = std::mem::take(&mut self.session_map.clock);
        self.session_map.clock = present
            .into_iter()
            .map(|(key, work)| {
                let since = match before.get(&key) {
                    Some((was, since)) if *was == work => *since,
                    Some(_) | None => now,
                };
                (key, (work, since))
            })
            .collect();
    }
}

/// Builds what the map draws.
///
/// Reads storage only when the sidebar's cached data is out of date.
///
/// # Arguments
///
/// * `app` - the application.
/// * `filters` - the groups of sessions to show.
///
/// # Returns
///
/// The shown sessions by project. The counts and what waits are of all
/// sessions, whatever the filters.
pub fn snapshot(app: &mut App, filters: Filters) -> Snapshot {
    refresh_if_dirty(app);
    app.update_work_clock();
    update_loops(app);
    let app = &*app;

    let requests = OpenRequests::read(app);
    let mut counts = Counts {
        open_requests: requests.all.len(),
        ..Counts::default()
    };
    let mut waiting: Vec<Waiting> = Vec::new();
    let mut projects: Vec<MapProject> = Vec::new();
    let labels = project_labels(&app.sidebar.groups);
    for group in ordered_projects(app) {
        let mut sessions = Vec::new();
        for row in &group.sessions {
            let session = map_session(app, &row.id, &row.title);
            let waits = waits_of(app, &session);
            let groups = groups_of(&session, !waits.is_empty());
            counts.working += usize::from(groups.working);
            counts.waits_for_autofix += usize::from(groups.waits_for_autofix);
            counts.idle += usize::from(groups.idle);
            // A request that several sessions share waits once, for the
            // session whose Auto-fix is paused on it if that one is listed.
            for wait in waits {
                let key = ClockKey::from(&wait);
                match waiting.iter_mut().find(|w| ClockKey::from(&**w) == key) {
                    None => waiting.push(wait),
                    Some(first) => prefer_paused(app, first, wait),
                }
            }
            if session.work == Work::Failed || groups.any_of(filters) {
                sessions.push(session);
            }
        }
        if !sessions.is_empty() {
            add_project(&mut projects, group, &labels, sessions);
        }
    }

    counts.needs_you = waiting.len();
    let now = Instant::now();
    waiting.sort_by_key(|wait| {
        let entry = app.session_map.clock.get(&ClockKey::from(wait));
        entry.map_or(now, |(_, since)| *since)
    });
    drop_sources_not_shown(&mut projects);
    requests.place(app, &mut projects);
    Snapshot {
        projects,
        counts,
        waiting,
    }
}

/// Adds the box of `group` with its shown `sessions`. Sessions without a
/// project share one box, whatever directory each is in.
fn add_project(
    projects: &mut Vec<MapProject>,
    group: &ProjectSessions,
    labels: &HashMap<String, String>,
    mut sessions: Vec<MapSession>,
) {
    if group.orphan {
        if let Some(shared) = projects.iter_mut().find(|p| p.id.is_empty()) {
            shared.sessions.append(&mut sessions);
            return;
        }
        projects.push(MapProject {
            id: String::new(),
            name: NO_PROJECT.to_string(),
            remote: None,
            sessions,
            requests: Vec::new(),
        });
        return;
    }
    projects.push(MapProject {
        id: group.project_id.clone(),
        name: labels.get(&group.project_id).cloned().unwrap_or_default(),
        remote: group
            .project
            .remote
            .as_ref()
            .map(|remote| format!("{}/{}", remote.host, remote.path)),
        sessions,
        requests: Vec::new(),
    });
}

/// Forgets the source of a fork whose source is not on the map (deleted,
/// archived or not shown), so that no line leads to nothing.
fn drop_sources_not_shown(projects: &mut [MapProject]) {
    let shown: HashSet<String> = projects
        .iter()
        .flat_map(|project| project.sessions.iter().map(|s| s.id.clone()))
        .collect();
    for session in projects.iter_mut().flat_map(|p| &mut p.sessions) {
        session
            .forked_from
            .take_if(|source| !shown.contains(source));
    }
}

/// The card of session `id`.
fn map_session(app: &App, id: &str, title: &str) -> MapSession {
    let checkout = app.sidebar.checkouts.get(id);
    MapSession {
        id: id.to_string(),
        title: display_title(id, title),
        branch: checkout.and_then(|c| c.branch.clone()),
        work: session_work(app, id),
        since: app.work_since(id),
        forked_from: app.sidebar.session_forks.get(id).cloned(),
        loop_run: app.session_map.loops.get(id).cloned(),
        spec_run: spec_run(app, id),
        agents: session_agents(app, id)
            .iter()
            .filter_map(|row| map_agent(app, row))
            .collect(),
        requests: open_requests(app, id).map(key_of).collect(),
    }
}

/// What session `id` itself is doing; its agents are not looked at.
fn session_work(app: &App, id: &str) -> Work {
    if let Some(kind) = pending_kind(app, id) {
        return needs(kind);
    }
    let view = view_of(app, id);
    if view.is_some_and(|v| v.is_processing) {
        Work::Working
    } else if view.is_some_and(|v| v.errored) {
        Work::Failed
    } else if app.sidebar.watching_sessions.contains(id) {
        Work::WaitsForAutofix
    } else if view.is_some_and(|v| v.unread) || app.sidebar.unread.contains(id) {
        Work::Unread
    } else {
        Work::Idle
    }
}

/// The state of something that waits on the user for `kind`.
const fn needs(kind: PendingKind) -> Work {
    match kind {
        PendingKind::Permission => Work::NeedsPermission,
        PendingKind::Question => Work::NeedsAnswer,
        PendingKind::Plan => Work::NeedsPlan,
    }
}

/// The live `/spec impl` run of session `id`.
fn spec_run(app: &App, id: &str) -> Option<MapSpec> {
    let view = view_of(app, id)?;
    let run = view.spec_impl_state.as_ref()?;
    Some(MapSpec {
        spec_id: run.spec_id.clone(),
        specs_root: run.specs_root.clone(),
        tasks: run.task_rows(),
        state: if spec_is_paused(app, view, id) {
            SpecRunState::Paused
        } else {
            SpecRunState::Running
        },
    })
}

/// Whether the live spec run of session `id`, open in `view`, has to be taken
/// up again by the user.
fn spec_is_paused(app: &App, view: &SessionView, id: &str) -> bool {
    view.agent_halted || session_work(app, id) == Work::Failed
}

/// Reads the running loops. A run that changes them holds a lock for a moment;
/// then the loops stay as last seen, so that no card flickers.
fn update_loops(app: &mut App) {
    let processor = &app.session_processor;
    let (Ok(trackers), Ok(specs)) = (
        processor.active_loops.try_read(),
        processor.active_loop_specs.try_read(),
    ) else {
        return;
    };
    let loops = trackers
        .iter()
        .filter_map(|(id, tracker)| {
            let run = MapLoop {
                spec: Arc::clone(specs.get(id)?),
                steps: tracker.steps(),
                tokens: tracker.tokens(),
                end: None,
            };
            Some((id.clone(), run))
        })
        .collect();
    app.session_map.loops = loops;
}

/// The card of the agent in `row`; `None` for a row that is not an agent's.
fn map_agent(app: &App, row: &SidebarRow) -> Option<MapAgent> {
    let (key, session_id, name, work, waits_for) = match row {
        SidebarRow::SubAgent {
            task_id,
            id,
            agent,
            suspended,
            ..
        } => {
            let work = if *suspended {
                Work::Paused
            } else {
                Work::Working
            };
            (task_id.clone(), Some(id), agent.clone(), work, Vec::new())
        }
        SidebarRow::FinishedSubAgent {
            task_id,
            id,
            agent,
            status,
            ..
        } => {
            let work = match status {
                TaskStatus::Failed | TaskStatus::TimedOut => Work::Failed,
                TaskStatus::Running
                | TaskStatus::Suspended
                | TaskStatus::Terminating
                | TaskStatus::Completed
                | TaskStatus::Cancelled => Work::Done,
            };
            (task_id.clone(), Some(id), agent.clone(), work, Vec::new())
        }
        SidebarRow::TeamLeader {
            session_id,
            team_name,
            state,
            suspended,
            ..
        } => {
            let work = match state {
                LeaderState::Running if *suspended => Work::Paused,
                LeaderState::Running => Work::Working,
                LeaderState::Crashed => Work::Failed,
                LeaderState::Done => Work::Done,
            };
            let name = leader_label(team_name);
            (session_id.clone(), Some(session_id), name, work, Vec::new())
        }
        SidebarRow::Teammate {
            session_id,
            leader_session_id,
            agent_id,
            name,
            status,
            waiting_for,
            ..
        } => {
            let work = match status {
                MemberStatus::Working => Work::Working,
                MemberStatus::Spawning | MemberStatus::Idle => Work::Idle,
                MemberStatus::PlanPending | MemberStatus::Blocked => Work::Blocked,
                MemberStatus::Suspended => Work::Paused,
                MemberStatus::ShuttingDown | MemberStatus::Stopped => Work::Done,
                MemberStatus::Failed => Work::Failed,
            };
            (
                format!("{leader_session_id}/{agent_id}"),
                session_id.as_ref(),
                name.clone(),
                work,
                waiting_for.clone(),
            )
        }
        SidebarRow::Session { .. }
        | SidebarRow::ShellTask { .. }
        | SidebarRow::NewSession
        | SidebarRow::Spacer
        | SidebarRow::Search
        | SidebarRow::Header { .. } => return None,
    };
    let pending = session_id
        .filter(|_| awaits_user(app, row))
        .and_then(|id| pending_kind(app, id));
    Some(MapAgent {
        key,
        session_id: session_id.cloned(),
        name,
        work: pending.map_or(work, needs),
        waits_for,
        depth: agent_depth(row),
    })
}

/// Whether `work` is a wait for the user's answer.
const fn needs_answer(work: Work) -> bool {
    match work {
        Work::NeedsPermission | Work::NeedsAnswer | Work::NeedsPlan => true,
        Work::Working
        | Work::SpecEnded
        | Work::LoopEnded
        | Work::WaitsForAutofix
        | Work::Unread
        | Work::Failed
        | Work::Idle
        | Work::Paused
        | Work::Blocked
        | Work::Done => false,
    }
}

/// What waits for the user in `session`, in display order.
fn waits_of(app: &App, session: &MapSession) -> Vec<Waiting> {
    let session_id = || session.id.clone();
    let asks = needs_answer(session.work);
    let mut waits = Vec::new();
    if asks {
        waits.push(Waiting::Session { id: session_id() });
    }
    for agent in session.agents.iter().filter(|a| needs_answer(a.work)) {
        waits.push(Waiting::Session {
            id: agent.session_id.clone().unwrap_or_else(session_id),
        });
    }
    // A run whose session asks something goes on with the answer, so the
    // person is sent there once, for the question.
    let run_waits = session
        .spec_run
        .as_ref()
        .is_some_and(|run| match run.state {
            SpecRunState::Running => false,
            SpecRunState::Paused | SpecRunState::Stopped(_) | SpecRunState::Finished(_) => true,
        });
    if run_waits && !asks {
        waits.push(Waiting::SpecRun {
            session_id: session_id(),
        });
    }
    if session.loop_run.as_ref().is_some_and(|l| l.end.is_some()) {
        waits.push(Waiting::LoopEnd {
            session_id: session_id(),
        });
    }
    for key in &session.requests {
        if app.sidebar.paused_requests.contains(key) {
            waits.push(Waiting::Request {
                key: key.clone(),
                session_id: session_id(),
            });
        }
    }
    waits
}

/// Puts `other` in place of `first`, two waits for one request, when only the
/// session of `other` has its Auto-fix paused on that request.
fn prefer_paused(app: &App, first: &mut Waiting, other: Waiting) {
    let paused = |wait: &Waiting| match wait {
        Waiting::Request { key, session_id } => {
            app.sidebar.paused_sessions.get(session_id) == Some(key)
        }
        Waiting::Session { .. } | Waiting::SpecRun { .. } | Waiting::LoopEnd { .. } => false,
    };
    if !paused(first) && paused(&other) {
        *first = other;
    }
}

/// The groups `session` is in, as the filters that show it.
fn groups_of(session: &MapSession, waits: bool) -> Filters {
    let working =
        session.work == Work::Working || session.agents.iter().any(|a| a.work == Work::Working);
    let waits_for_autofix = session.work == Work::WaitsForAutofix;
    let open_requests = !session.requests.is_empty();
    Filters {
        working,
        needs_you: waits,
        waits_for_autofix,
        open_requests,
        idle: !(working || waits || waits_for_autofix || open_requests)
            && session.work != Work::Failed,
    }
}

impl Filters {
    /// Whether a group is on in both `self` and `other`.
    const fn any_of(self, other: Self) -> bool {
        (self.working && other.working)
            || (self.needs_you && other.needs_you)
            || (self.waits_for_autofix && other.waits_for_autofix)
            || (self.open_requests && other.open_requests)
            || (self.idle && other.idle)
    }
}

/// The open requests of session `id`, newest first.
fn open_requests<'a>(app: &'a App, id: &str) -> impl Iterator<Item = &'a SessionRequest> {
    let history = app.sidebar.request_history.get(id);
    history
        .into_iter()
        .flatten()
        .filter(|request| request.state == "open")
}

/// The identity of `request`.
fn key_of(request: &SessionRequest) -> RequestKey {
    (request.host.clone(), request.repo.clone(), request.number)
}

/// Whether Auto-fix polls request `key` and has not paused on it in another
/// session.
fn is_watched(app: &App, key: &RequestKey) -> bool {
    app.sidebar.watched_requests.contains(key) && !app.sidebar.paused_requests.contains(key)
}

/// Every open request of a listed session, and where each one leads.
struct OpenRequests<'a> {
    /// The requests by identity.
    all: HashMap<RequestKey, &'a SessionRequest>,
    /// The requests that come from each branch, as `(host, repo, branch)`.
    from_branch: HashMap<(&'a str, &'a str, &'a str), Vec<RequestKey>>,
    /// The default branch of each repository whose project knows it, as
    /// `(host, repo)`.
    defaults: HashMap<(&'a str, &'a str), &'a str>,
}

impl<'a> OpenRequests<'a> {
    /// Collects them from what the sidebar caches.
    fn read(app: &'a App) -> Self {
        let mut all = HashMap::new();
        let mut from_branch: HashMap<_, Vec<RequestKey>> = HashMap::new();
        let mut defaults = HashMap::new();
        for group in ordered_projects(app) {
            if let Some(remote) = &group.project.remote
                && let Some(branch) = &remote.default_branch
            {
                defaults.insert(
                    (remote.host.as_str(), remote.path.as_str()),
                    branch.as_str(),
                );
            }
            for request in group
                .sessions
                .iter()
                .flat_map(|row| open_requests(app, &row.id))
            {
                let key = key_of(request);
                if all.insert(key.clone(), request).is_none() {
                    let branch = (
                        request.host.as_str(),
                        request.repo.as_str(),
                        request.head_branch.as_str(),
                    );
                    from_branch.entry(branch).or_default().push(key);
                }
            }
        }
        Self {
            all,
            from_branch,
            defaults,
        }
    }

    /// The branch request `key` targets, unless that is the default branch or
    /// not known. `main` and `master` stand for a default branch that is not
    /// known: a fork's branch of that name must not hold up every request.
    fn target<'b>(&self, app: &'b App, key: &RequestKey) -> Option<&'b str> {
        let base = app.sidebar.request_bases.get(key)?.as_str();
        let is_default = match self.defaults.get(&(key.0.as_str(), key.1.as_str())) {
            Some(default) => base == *default,
            None => matches!(base, "main" | "master"),
        };
        (!is_default).then_some(base)
    }

    /// Puts each request in the box of the first shown session that has it.
    fn place(&self, app: &App, projects: &mut [MapProject]) {
        let shown: HashSet<RequestKey> = projects
            .iter()
            .flat_map(|p| p.sessions.iter().flat_map(|s| s.requests.iter().cloned()))
            .collect();
        let mut placed: HashSet<RequestKey> = HashSet::new();
        for project in projects {
            for session in &project.sessions {
                for key in &session.requests {
                    if let Some(request) = self.all.get(key)
                        && placed.insert(key.clone())
                    {
                        let card = self.map_request(app, key, request, &session.id, &shown);
                        project.requests.push(card);
                    }
                }
            }
        }
    }

    /// The card of `request`, drawn below session `owner`.
    fn map_request(
        &self,
        app: &App,
        key: &RequestKey,
        request: &SessionRequest,
        owner: &str,
        shown: &HashSet<RequestKey>,
    ) -> MapRequest {
        let target = self.target(app, key);
        let sources = target
            .and_then(|branch| {
                self.from_branch
                    .get(&(key.0.as_str(), key.1.as_str(), branch))
            })
            .map_or(&[][..], Vec::as_slice);
        let status = request_status(app, key);
        let detail = match target {
            Some(branch) if sources.is_empty() => format!("into {branch}"),
            Some(_) | None if status == RequestStatus::Unavailable => String::new(),
            Some(_) | None => autofix_detail(app, key),
        };
        MapRequest {
            key: key.clone(),
            title: request.title.clone(),
            url: request.web_url.clone(),
            status,
            detail,
            owner: owner.to_string(),
            waits_for: sources
                .iter()
                .filter(|source| *source != key && shown.contains(*source))
                .cloned()
                .collect(),
        }
    }
}

/// What Auto-fix knows about request `key`, in a few words; empty when it does
/// not watch it.
fn autofix_detail(app: &App, key: &RequestKey) -> String {
    if !is_watched(app, key) {
        return String::new();
    }
    let status = app.sidebar.forge_statuses.get(key);
    match status.and_then(|status| status.unresolved_threads) {
        Some(0) => "no threads open".to_string(),
        Some(1) => "1 thread open".to_string(),
        Some(threads) => format!("{threads} threads open"),
        None => "Auto-fix on".to_string(),
    }
}

/// How request `key` stands.
///
/// The recorded problems are of every request; the rest is only known for one
/// that Auto-fix polls, which may also have seen a problem earlier.
fn request_status(app: &App, key: &RequestKey) -> RequestStatus {
    let sidebar = &app.sidebar;
    if sidebar.requests_unreadable || sidebar.autofix_unreadable {
        return RequestStatus::Unavailable;
    }
    if sidebar.paused_requests.contains(key) {
        return RequestStatus::AutofixPaused;
    }
    let problem = sidebar
        .request_problems
        .get(key)
        .copied()
        .unwrap_or_default();
    let forge = sidebar.forge_statuses.get(key).cloned().unwrap_or_default();
    let checks = forge.checks.unwrap_or_default();
    let pipeline = forge.pipeline.as_deref();
    if problem.conflict || matches!(forge.merge_state.as_deref(), Some("DIRTY" | "CONFLICT")) {
        RequestStatus::Conflict
    } else if problem.ci_failed || checks.failed > 0 || pipeline == Some("failed") {
        RequestStatus::ChecksFailed
    } else if checks.running > 0
        || matches!(
            pipeline,
            Some("created" | "waiting_for_resource" | "preparing" | "pending" | "running")
        )
    {
        RequestStatus::ChecksRunning
    } else if forge.ready {
        RequestStatus::Ready
    } else {
        RequestStatus::Open
    }
}
