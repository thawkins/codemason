//! What the session map draws: every session with its agents, runs and
//! pull/merge requests, as plain data (`docs/superpowers/specs/
//! 2026-12-26-session-map-design.md`).
//!
//! [`snapshot`] builds a [`Snapshot`] from what the sidebar caches and from the
//! open sessions in memory. It reads storage only through the sidebar's own
//! refresh, so drawing a snapshot costs no read at all. [`SessionMapState`] is
//! what has to outlive a snapshot: since when each session works or waits, the
//! loops as last seen, the ended runs and the events. It also has the number of
//! things that wait for the user, which is kept up to date with the map closed.
//!
//! Dependencies: [`crate::sessions_sidebar_state`] for the cached sessions,
//! requests and agent rows, [`crate::agent_rows`] for what waits on the user,
//! and `codemason-agent` for loops and the watcher's view of a request.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use codemason_agent::session::loop_resume::LoopProgress;
use codemason_agent::session::loop_state::LoopSpec;
use codemason_agent::task::TaskStatus;
use codemason_agent::team::MemberStatus;
use codemason_storage::{ProjectSessions, RequestKey, RunKind, WaitKind};
use serde::{Deserialize, Serialize};

use crate::agent_rows::{AgentTarget, PendingKind, awaits_user, pending_kind, target_of, view_of};
use crate::app::{App, SessionView, SpecImplState, SpecOutcome};
use crate::message_blocks::SpecTaskRow;
use crate::sessions_sidebar_state::{
    LeaderState, SidebarRow, agent_depth, display_title, leader_label, ordered_projects,
    project_labels, refresh_if_dirty, session_agents,
};
use crate::text_utils::truncate_str;

mod approvals;
mod ends;
mod events;
mod jump;
mod paused_loops;
mod requests;
mod updates;

pub(crate) use approvals::has_waiting_run;
use approvals::{
    WaitingRun, all_waits, approvals_of, runs_command, sessions_with_runs, waits_since,
};
use ends::RunEnds;
pub(crate) use ends::read_coverage;
pub use events::{MapEvent, MapEvents, Outcome};
pub(crate) use events::{autofix_text, loop_text};
use paused_loops::PausedLoops;
use requests::{OpenRequests, key_of, open_requests};
pub use updates::UPDATE_RATES;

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
    /// The session does nothing itself while a workflow run of it waits for an
    /// approval.
    NeedsApproval,
    /// The session does nothing and its `/spec impl` run has ended.
    SpecEnded,
    /// The session does nothing and its `/loop` has ended.
    LoopEnded,
    /// The session does nothing and its `/loop` is paused.
    LoopPaused,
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
    /// Whether its last turn failed, also when `work` says that it waits for the
    /// person. Such a session is shown whatever the filters.
    pub turn_failed: bool,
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
    /// The approvals that its workflow runs wait for, one for each run, the longest
    /// wait first.
    pub approvals: Vec<MapApproval>,
}

/// That a workflow run waits for a person: for approvals, or for answers to forms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapApproval {
    /// The full id of the run.
    pub run_id: String,
    /// Since when the first of them waits.
    pub since: Instant,
    /// What for: an approval when at least one waits.
    pub kind: WaitKind,
}

/// The `/loop` of a session: its [`LoopSpec`] with the budgets that apply, and
/// its progress.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapLoop {
    /// The goal, the check, the limits and the budgets.
    pub spec: Arc<LoopSpec>,
    /// Steps taken.
    pub steps: u32,
    /// Tokens used; `None` for a loop that ended before they were read.
    pub tokens: Option<u64>,
    /// How it ended; `None` while it runs or is paused.
    pub end: Option<LoopEnd>,
    /// Why it is paused, if it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<String>,
    /// Why the last goal check found the goal not met.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_check: Option<String>,
}

/// How a loop ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopEnd {
    /// The status, as in `Event::LoopTerminated`.
    pub status: String,
    /// The result of its check command, if it ran one.
    pub verification: Option<String>,
    /// Why it ended, when there is more to say than the status.
    pub reason: Option<String>,
}

impl MapLoop {
    /// How far a loop that has ended without reaching its goal had come, to go
    /// on from there. One that used up its budget gets the same budget again.
    ///
    /// # Returns
    ///
    /// `None` for a loop that has not ended, that reached its goal or whose goal
    /// is not known.
    #[must_use]
    pub fn resumes_from(&self) -> Option<LoopProgress> {
        let end = self.end.as_ref()?;
        if end.status == "completed" || self.spec.goal.is_empty() {
            return None;
        }
        let (steps, tokens) = if end.status == "budget_exhausted" {
            (0, 0)
        } else {
            (self.steps, self.tokens.unwrap_or_default())
        };
        Some(LoopProgress {
            spec: (*self.spec).clone(),
            steps,
            tokens,
            last_check: self.last_check.clone(),
        })
    }

    /// Whether its steps go on: it is neither paused nor over.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.end.is_none() && self.paused.is_none()
    }

    /// Whether the user can go on with it: it is paused, or it has ended without
    /// reaching its goal.
    #[must_use]
    pub fn can_resume(&self) -> bool {
        let is_paused = self.paused.is_some() && !self.spec.goal.is_empty();
        is_paused || self.resumes_from().is_some()
    }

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
            .tokens
            .zip(self.spec.cost_limit)
            .map(|(tokens, limit)| tokens as f64 / limit.max(1) as f64);
        let nearest = steps.into_iter().chain(tokens).reduce(f64::max)?;
        Some(nearest.min(1.0) as f32)
    }
}

/// The `/spec impl` run of a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

impl MapSpec {
    /// The card of `run`, which stands at `state`.
    fn of(run: &SpecImplState, state: SpecRunState) -> Self {
        Self {
            spec_id: run.spec_id.clone(),
            specs_root: run.specs_root.clone(),
            tasks: run.task_rows(),
            state,
        }
    }
}

/// Where a `/spec impl` run stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    /// What it was told to do, on one line and cut if long, while it does it.
    pub prompt: Option<String>,
    /// What its menu acts on.
    pub target: Option<AgentTarget>,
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
    /// A `/loop` that is paused.
    LoopPaused {
        /// The session it belongs to.
        session_id: String,
    },
    /// A request whose Auto-fix is paused.
    Request {
        /// The request.
        key: RequestKey,
        /// The session whose Auto-fix is to be resumed.
        session_id: String,
    },
    /// A workflow run with an approval to be decided.
    WorkflowRun {
        /// The full id of the run.
        run_id: String,
        /// The session it belongs to, which need not be on the map; for a run without
        /// one, the run's own.
        session_id: String,
    },
}

impl Waiting {
    /// The session to go to for it, which can be that of an agent.
    #[must_use]
    pub fn session_id(&self) -> &str {
        match self {
            Self::Session { id } => id,
            Self::SpecRun { session_id }
            | Self::LoopEnd { session_id }
            | Self::LoopPaused { session_id }
            | Self::Request { session_id, .. }
            | Self::WorkflowRun { session_id, .. } => session_id,
        }
    }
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
    /// The wait of a paused loop, by its session.
    LoopPaused(String),
    /// The wait of a request.
    Request(RequestKey),
    /// The wait of a workflow run, by its id.
    WorkflowRun(String),
}

impl From<&Waiting> for ClockKey {
    fn from(waiting: &Waiting) -> Self {
        match waiting {
            Waiting::Session { id } => Self::Session(id.clone()),
            Waiting::SpecRun { session_id } => Self::SpecRun(session_id.clone()),
            Waiting::LoopEnd { session_id } => Self::LoopEnd(session_id.clone()),
            Waiting::LoopPaused { session_id } => Self::LoopPaused(session_id.clone()),
            Waiting::Request { key, .. } => Self::Request(key.clone()),
            Waiting::WorkflowRun { run_id, .. } => Self::WorkflowRun(run_id.clone()),
        }
    }
}

/// What the frontend is asked to show.
#[derive(Debug)]
enum Reveal {
    /// The session with this id, until [`App::take_reveal_request`].
    Session(String),
    /// The session with this id, whose loop then goes on, until
    /// [`App::take_loop_resume_request`].
    Loop(String),
    /// The workflow run with this id, until [`App::take_run_reveal_request`].
    WorkflowRun(String),
}

/// What the session map keeps between two snapshots. It is here and not in the
/// pane, so that the tab and the window show one map.
#[derive(Debug, Default)]
pub struct SessionMapState {
    /// The map as last read; `None` until it is first shown.
    pub snapshot: Option<Arc<Snapshot>>,
    /// When it was read.
    pub read_at: Option<Instant>,
    /// Whether reading and motion have stopped.
    pub is_paused: bool,
    /// The groups of sessions that are shown.
    pub filters: Filters,
    /// When Auto-fix last asked the forges, if it ever did.
    pub requests_checked: Option<chrono::DateTime<chrono::Utc>>,
    /// Seconds between two updates.
    update_secs: u64,
    /// What happened since the app was started.
    pub events: MapEvents,
    /// The present state of everything that works or waits, and since when.
    clock: HashMap<ClockKey, (Work, Instant)>,
    /// The running loops by session, as last seen.
    loops: HashMap<String, MapLoop>,
    /// Loops that were not seen running yet, and loops that no longer run and
    /// whose end was not reported yet.
    past_loops: HashMap<String, MapLoop>,
    /// The paused loops, as last read.
    paused_loops: PausedLoops,
    /// The ended runs that wait to be acknowledged.
    run_ends: RunEnds,
    /// The workflow runs that wait for an approval, the longest wait first.
    waiting_runs: Vec<WaitingRun>,
    /// See [`SessionMapState::needs_you`].
    needs_you: usize,
    /// What [`wait_sources`] was when `needs_you` was counted.
    wait_sources: Option<u64>,
    /// What to show, until it is taken.
    reveal: Option<Reveal>,
    /// Since when what is in the snapshot waits. The clock goes on while the map is
    /// paused, so it can be ahead of the snapshot.
    wait_starts: HashMap<ClockKey, Instant>,
    /// What waited when [`App::reveal_next_waiting`] was last asked, up to and with
    /// what it went to, and since when.
    gone_to: Vec<(ClockKey, Option<Instant>)>,
}

impl SessionMapState {
    /// How much waits for the user now, whether or not the map is shown or
    /// paused: what [`Counts::needs_you`] is in a map that is read now.
    #[must_use]
    pub const fn needs_you(&self) -> usize {
        self.needs_you
    }

    /// Takes out the loop of session `id` as last seen.
    fn take_loop(&mut self, id: &str) -> Option<MapLoop> {
        let past = self.past_loops.remove(id);
        self.loops.remove(id).or(past)
    }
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
    /// this process, runs no task and waits for nothing.
    #[must_use]
    pub fn work_since(&self, id: &str) -> Option<Instant> {
        let key = ClockKey::Session(id.to_string());
        self.session_map.clock.get(&key).map(|(_, since)| *since)
    }

    /// Counts what waits for the user, for [`SessionMapState::needs_you`].
    /// Reads only what is in memory.
    pub fn count_waits(&mut self) {
        let sources = wait_sources(self);
        // Most of the time nothing waits, and no session has to be looked at.
        self.session_map.needs_you = sources.map_or(0, |_| count_waiting(self));
        self.session_map.wait_sources = sources;
    }

    /// Counts what waits for the user if that can have changed since the last
    /// count. The frontend can sleep after an event, so this must not wait for a
    /// housekeeping pass that is not due yet.
    pub fn count_changed_waits(&mut self) {
        if wait_sources(self) != self.session_map.wait_sources {
            self.count_waits();
        }
    }

    /// Notes when a session, run or request entered its present state, and
    /// what the running loops are. A new run takes the end of the last one
    /// away. Reads only what is in memory, so it runs with the map closed too:
    /// the longest wait has to be known when the map opens, and a loop when it
    /// ends.
    pub(crate) fn update_work_clock(&mut self) {
        update_loops(self);
        self.drop_replaced_ends();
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
                && spec_is_paused(view)
            {
                present.push((ClockKey::SpecRun(id.clone()), Work::Paused));
            }
        }
        for task in &self.active_tasks {
            let id = &task.child_session_id;
            present.push((ClockKey::Session(id.clone()), session_work(self, id)));
        }
        for key in &self.sidebar.paused_requests {
            present.push((ClockKey::Request(key.clone()), Work::Paused));
        }

        for (id, kind) in self.session_map.run_ends.keys() {
            present.push(match kind {
                RunKind::Loop => (ClockKey::LoopEnd(id.clone()), Work::LoopEnded),
                RunKind::Spec => (ClockKey::SpecRun(id.clone()), Work::SpecEnded),
            });
            present.push((ClockKey::Session(id.clone()), session_work(self, id)));
        }
        for id in self.session_map.paused_loops.sessions() {
            present.push((ClockKey::LoopPaused(id.clone()), Work::LoopPaused));
            present.push((ClockKey::Session(id.clone()), session_work(self, id)));
        }
        for id in sessions_with_runs(self) {
            present.push((ClockKey::Session(id.to_string()), session_work(self, id)));
        }
        for run in &self.session_map.waiting_runs {
            present.push((
                ClockKey::WorkflowRun(run.id().to_string()),
                Work::NeedsApproval,
            ));
        }

        let now = Instant::now();
        let before = std::mem::take(&mut self.session_map.clock);
        let ends = &self.session_map.run_ends;
        let paused = &self.session_map.paused_loops;
        self.session_map.clock = present
            .into_iter()
            .map(|(key, work)| {
                // What is stored says since when, also after a restart.
                let stored = match &key {
                    ClockKey::Session(id) if work == Work::NeedsApproval => {
                        approvals_of(self, id).first().map(|it| it.since)
                    }
                    ClockKey::WorkflowRun(id) => waits_since(self, id),
                    ClockKey::Session(id) if work == Work::LoopPaused => paused.since(id),
                    ClockKey::LoopPaused(id) => paused.since(id),
                    ClockKey::Session(id) | ClockKey::SpecRun(id) | ClockKey::LoopEnd(id) => {
                        ends.since(id, work)
                    }
                    ClockKey::Request(_) => None,
                };
                let since = stored.unwrap_or_else(|| match before.get(&key) {
                    Some((was, since)) if *was == work => *since,
                    Some(_) | None => now,
                });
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
    let map = build(app, filters);
    app.session_map.needs_you = map.counts.needs_you;
    app.session_map.wait_sources = wait_sources(app);
    map
}

/// What [`snapshot`] returns, from what is in memory.
fn build(app: &App, filters: Filters) -> Snapshot {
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
            let waits = waits_of(app, &session.id, &session.agents);
            let groups = groups_of(&session, !waits.is_empty());
            counts.working += usize::from(groups.working);
            counts.waits_for_autofix += usize::from(groups.waits_for_autofix);
            counts.idle += usize::from(groups.idle);
            add_waits(app, &mut waiting, waits);
            let can_resume = session.loop_run.as_ref().is_some_and(MapLoop::can_resume);
            if session.turn_failed || can_resume || groups.any_of(filters) {
                sessions.push(session);
            }
        }
        if !sessions.is_empty() {
            add_project(&mut projects, group, &labels, sessions);
        }
    }

    // Also those of a session that is not listed, such as an archived one.
    add_waits(app, &mut waiting, all_waits(app));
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

/// How much waits for the user, which is what a map read now has in
/// [`Snapshot::waiting`]: both use [`waits_of`] and [`add_waits`]. It runs all the
/// time, so it lists the agents only of the sessions where one asks: listing them
/// for a hundred sessions takes milliseconds.
fn count_waiting(app: &App) -> usize {
    let above = sessions_above_askers(app);
    let mut waiting = Vec::new();
    for row in ordered_projects(app).iter().flat_map(|g| &g.sessions) {
        let agents = if above.contains(row.id.as_str()) {
            map_agents(app, &row.id)
        } else {
            Vec::new()
        };
        add_waits(app, &mut waiting, waits_of(app, &row.id, &agents));
    }
    add_waits(app, &mut waiting, all_waits(app));
    waiting.len()
}

/// Every session that can have an agent which asks the user something below it, at
/// any depth. It follows each way in which [`session_agents`] finds an agent, so
/// it can name too many sessions but leaves none out.
fn sessions_above_askers(app: &App) -> HashSet<&str> {
    let views = || std::iter::once(&app.session).chain(app.background.iter());
    let mut next: Vec<&str> = views()
        .flat_map(|view| {
            let plan = view.plan_approval_pending.as_ref();
            asking_sessions(view).chain(plan.and(view.session_id.as_deref()))
        })
        .collect();
    let mut above: HashSet<&str> = HashSet::new();
    while let Some(id) = next.pop() {
        let tasks = app.active_tasks.iter();
        let tasks = tasks.map(|t| (&t.child_session_id, &t.parent_session_id));
        let done = app.agents_history.iter();
        let done = done.map(|t| (&t.child_session_id, &t.parent_session_id));
        let leaders = app.sidebar.leaders.iter();
        let leaders = leaders.map(|l| (&l.session_id, &l.parent_id));
        let mates = app.sidebar.leaders.iter().flat_map(|leader| {
            let ids = leader
                .teammates
                .iter()
                .filter_map(|m| m.session_id.as_ref());
            ids.map(|mate| (mate, &leader.session_id))
        });
        let links = tasks.chain(done).chain(leaders).chain(mates);
        let parents = links.filter(|(child, _)| *child == id).map(|(_, up)| up);
        for parent in parents.chain(app.subagent_parents.get(id)) {
            if above.insert(parent) {
                next.push(parent);
            }
        }
    }
    above
}

/// The sessions whose permission requests and questions `view` holds.
fn asking_sessions(view: &SessionView) -> impl Iterator<Item = &str> {
    let permissions = view.permission_queue.iter().map(|r| &r.session_id);
    let questions = view.questions.iter().map(|q| &q.request.session_id);
    permissions.chain(questions).map(String::as_str)
}

/// Adds `waits` to `waiting`, each only once. A request that several
/// sessions share waits once, for the session whose Auto-fix is paused on it if
/// that one is listed.
fn add_waits(app: &App, waiting: &mut Vec<Waiting>, waits: Vec<Waiting>) {
    for wait in waits {
        let key = ClockKey::from(&wait);
        match waiting.iter_mut().find(|w| ClockKey::from(&**w) == key) {
            None => waiting.push(wait),
            Some(first) => prefer_paused(app, first, wait),
        }
    }
}

/// Tells whether the number of things that wait for the user can have changed,
/// without listing projects or agents: from everything in memory that decides it,
/// but for what the sidebar has read from storage, after which it is counted anew.
///
/// # Returns
///
/// `None` when nothing at all can wait, else a hash of what decides it.
fn wait_sources(app: &App) -> Option<u64> {
    let mut hasher = DefaultHasher::new();
    let mut has_any = !app.sidebar.paused_requests.is_empty();
    for view in std::iter::once(&app.session).chain(app.background.iter()) {
        for id in asking_sessions(view) {
            id.hash(&mut hasher);
            has_any = true;
        }
        let run = (view.plan_approval_pending.is_some(), spec_is_paused(view));
        if run != (false, false) {
            (&view.session_id, run).hash(&mut hasher);
            has_any = true;
        }
    }
    for (id, kind) in app.session_map.run_ends.keys() {
        (id, kind).hash(&mut hasher);
        has_any = true;
    }
    for id in app.session_map.paused_loops.sessions() {
        // A running one hides it.
        let is_hidden = app.session_map.loops.contains_key(id);
        ("paused loop", id, is_hidden).hash(&mut hasher);
        has_any = true;
    }
    for run in &app.session_map.waiting_runs {
        run.id().hash(&mut hasher);
        has_any = true;
    }
    if !has_any {
        return None;
    }
    // An agent counts below a listed session only, and can ask before it is there.
    // How many run comes first: the newest one goes from the end of this list to the
    // start of the next when it ends, and the two together stay the same.
    app.active_tasks.len().hash(&mut hasher);
    for task in &app.active_tasks {
        (&task.child_session_id, &task.parent_session_id).hash(&mut hasher);
    }
    for task in &app.agents_history {
        (&task.child_session_id, &task.parent_session_id).hash(&mut hasher);
    }
    // Whether a request is that of a command, for which its session waits.
    for (step, (run, _)) in &app.workflow_steps {
        (step, run).hash(&mut hasher);
    }
    app.subagent_parents.len().hash(&mut hasher);
    app.sidebar.dismissed_leaders.len().hash(&mut hasher);
    for project in &app.sidebar.hidden {
        project.hash(&mut hasher);
    }
    app.launch_root.hash(&mut hasher);
    Some(hasher.finish())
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
        turn_failed: view_of(app, id).is_some_and(SessionView::last_turn_failed),
        since: app.work_since(id),
        forked_from: app.sidebar.session_forks.get(id).cloned(),
        loop_run: loop_run(app, id).cloned(),
        spec_run: spec_run(app, id),
        agents: map_agents(app, id),
        requests: open_requests(app, id).map(key_of).collect(),
        approvals: approvals_of(app, id),
    }
}

/// What session `id` itself is doing; its agents are not looked at. Only an open
/// session has a view, but a job also runs in one that is not open: its run is a
/// task whose own session is this one.
fn session_work(app: &App, id: &str) -> Work {
    if let Some(kind) = pending_kind(app, id) {
        return needs(kind);
    }
    let view = view_of(app, id);
    if view.is_some_and(|v| holds_question_of_step(app, v)) {
        Work::NeedsPermission
    } else if view.is_some_and(|v| v.is_processing) {
        Work::Working
    } else if let Some(work) = task_work(app, id) {
        work
    } else if runs_command(app, id) {
        Work::Working
    } else if !approvals_of(app, id).is_empty() {
        Work::NeedsApproval
    } else if loop_run(app, id).is_some_and(|run| run.paused.is_some()) {
        Work::LoopPaused
    } else if app.session_map.run_ends.spec_run(id).is_some() {
        Work::SpecEnded
    } else if app.session_map.run_ends.loop_run(id).is_some() {
        Work::LoopEnded
    } else if view.is_some_and(SessionView::last_turn_failed) {
        Work::Failed
    } else if app.sidebar.watching_sessions.contains(id) {
        Work::WaitsForAutofix
    } else if view.is_some_and(|v| v.unread) || app.sidebar.unread.contains(id) {
        Work::Unread
    } else {
        Work::Idle
    }
}

/// Whether `view` holds the permission request of a workflow step that is no agent.
/// Such a step, a command, has no card, so the session that answers for it waits.
fn holds_question_of_step(app: &App, view: &SessionView) -> bool {
    view.permission_queue.iter().any(|request| {
        let id = &request.session_id;
        app.workflow_steps.contains_key(id) && app.active_subagent_task(id).is_none()
    })
}

/// What the live task that runs in session `id` is doing, if there is one.
fn task_work(app: &App, id: &str) -> Option<Work> {
    match app.active_subagent_task(id)?.status {
        TaskStatus::Running | TaskStatus::Terminating => Some(Work::Working),
        TaskStatus::Suspended => Some(Work::Paused),
        TaskStatus::Completed
        | TaskStatus::Failed
        | TaskStatus::Cancelled
        | TaskStatus::TimedOut => None,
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

/// The loop of session `id`: the running one, else the paused one, else the ended
/// one.
pub(crate) fn loop_run<'a>(app: &'a App, id: &str) -> Option<&'a MapLoop> {
    let running = app.session_map.loops.get(id);
    let paused = || app.session_map.paused_loops.get(id);
    let ended = || app.session_map.run_ends.loop_run(id);
    running.or_else(paused).or_else(ended)
}

/// The `/spec impl` run of session `id`: the live one, else the ended one.
fn spec_run(app: &App, id: &str) -> Option<MapSpec> {
    let Some((view, run)) = live_spec(app, id) else {
        return app.session_map.run_ends.spec_run(id).cloned();
    };
    let state = if spec_is_paused(view) {
        SpecRunState::Paused
    } else {
        SpecRunState::Running
    };
    Some(MapSpec::of(run, state))
}

/// The live `/spec impl` run of session `id` and the view that has it.
fn live_spec<'a>(app: &'a App, id: &str) -> Option<(&'a SessionView, &'a SpecImplState)> {
    let view = view_of(app, id)?;
    Some((view, view.spec_impl_state.as_ref()?))
}

/// Whether the session in `view` has a live spec run that has to be taken up
/// again by the user.
pub(crate) fn spec_is_paused(view: &SessionView) -> bool {
    view.spec_impl_state.is_some()
        && (view.agent_halted
            || view.last_turn_failed()
            || (view.cut_off && !view.turn_in_flight()))
}

/// Reads the running loops, and remembers one that has stopped until its end is
/// reported. A run that changes them holds a lock for a moment;
/// then the loops stay as last seen, so that no card flickers.
fn update_loops(app: &mut App) {
    let processor = &app.session_processor;
    let (Ok(trackers), Ok(specs)) = (
        processor.active_loops.try_read(),
        processor.active_loop_specs.try_read(),
    ) else {
        return;
    };
    let loops: HashMap<String, MapLoop> = trackers
        .iter()
        .filter_map(|(id, tracker)| {
            let run = MapLoop {
                spec: Arc::clone(specs.get(id)?),
                steps: tracker.steps(),
                tokens: Some(tracker.tokens()),
                end: None,
                paused: None,
                last_check: processor.loop_last_check(id),
            };
            Some((id.clone(), run))
        })
        .collect();
    drop((trackers, specs));
    let state = &mut app.session_map;
    let before = std::mem::replace(&mut state.loops, loops);
    state.past_loops.extend(before);
    let running = &state.loops;
    state.past_loops.retain(|id, _| !running.contains_key(id));
}

/// The cards of the agents of session `id`.
fn map_agents(app: &App, id: &str) -> Vec<MapAgent> {
    let rows = session_agents(app, id);
    rows.iter().filter_map(|row| map_agent(app, row)).collect()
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
    let work = pending.map_or(work, needs);
    let is_active = work == Work::Working || needs_answer(work);
    Some(MapAgent {
        key,
        session_id: session_id.cloned(),
        name,
        work,
        prompt: is_active.then(|| prompt_of(app, row)).flatten(),
        target: target_of(row),
        waits_for,
        depth: agent_depth(row),
    })
}

/// How much of an agent's prompt is kept, in characters.
const PROMPT_LENGTH: usize = 400;

/// What the agent in `row` was told to do, on one line and cut if long. Of a teammate
/// that is the task it is on.
fn prompt_of(app: &App, row: &SidebarRow) -> Option<String> {
    let running = |session: &String| {
        let mut tasks = app.active_tasks.iter();
        let task = tasks.find(|task| task.child_session_id == *session)?;
        Some(task.task_prompt.as_str())
    };
    let prompt = match row {
        SidebarRow::SubAgent { id, .. } => running(id)?,
        SidebarRow::TeamLeader { session_id, .. } => running(session_id)?,
        SidebarRow::Teammate { task, .. } => task,
        SidebarRow::Session { .. }
        | SidebarRow::FinishedSubAgent { .. }
        | SidebarRow::ShellTask { .. }
        | SidebarRow::NewSession
        | SidebarRow::Spacer
        | SidebarRow::Search
        | SidebarRow::Header { .. } => return None,
    };
    let words: Vec<&str> = prompt.split_whitespace().collect();
    (!words.is_empty()).then(|| truncate_str(&words.join(" "), PROMPT_LENGTH))
}

/// Whether `work` is a wait for the user's answer in the session itself. An approval
/// is given in the workflow.
///
/// # Arguments
///
/// * `work` - what a session or an agent is doing.
#[must_use]
pub const fn needs_answer(work: Work) -> bool {
    match work {
        Work::NeedsPermission | Work::NeedsAnswer | Work::NeedsPlan => true,
        Work::Working
        | Work::NeedsApproval
        | Work::SpecEnded
        | Work::LoopEnded
        | Work::LoopPaused
        | Work::WaitsForAutofix
        | Work::Unread
        | Work::Failed
        | Work::Idle
        | Work::Paused
        | Work::Blocked
        | Work::Done => false,
    }
}

/// What waits for the user in session `id`, which has these `agents`, in display
/// order.
fn waits_of(app: &App, id: &str, agents: &[MapAgent]) -> Vec<Waiting> {
    let session_id = || id.to_string();
    let asks = needs_answer(session_work(app, id));
    let mut waits = Vec::new();
    if asks {
        waits.push(Waiting::Session { id: session_id() });
    }
    for agent in agents.iter().filter(|a| needs_answer(a.work)) {
        waits.push(Waiting::Session {
            id: agent.session_id.clone().unwrap_or_else(session_id),
        });
    }
    // A paused run whose session asks something goes on with the answer, so the
    // person is sent there once, for the question. The request of a workflow's command
    // is another matter: the run waits after it too. An ended one still waits.
    let run_waits = spec_run(app, id).is_some_and(|run| match run.state {
        SpecRunState::Running => false,
        SpecRunState::Paused => pending_kind(app, id).is_none(),
        SpecRunState::Stopped(_) | SpecRunState::Finished(_) => true,
    });
    if run_waits {
        waits.push(Waiting::SpecRun {
            session_id: session_id(),
        });
    }
    let run = loop_run(app, id);
    // As for a spec run: a question of the session comes first.
    if run.is_some_and(|run| run.paused.is_some()) && pending_kind(app, id).is_none() {
        waits.push(Waiting::LoopPaused {
            session_id: session_id(),
        });
    }
    if run.is_some_and(|run| run.end.is_some()) {
        waits.push(Waiting::LoopEnd {
            session_id: session_id(),
        });
    }
    for key in open_requests(app, id).map(key_of) {
        if app.sidebar.paused_requests.contains(&key) {
            waits.push(Waiting::Request {
                key,
                session_id: session_id(),
            });
        }
    }
    for approval in approvals_of(app, id) {
        waits.push(Waiting::WorkflowRun {
            run_id: approval.run_id,
            session_id: session_id(),
        });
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
        Waiting::Session { .. }
        | Waiting::SpecRun { .. }
        | Waiting::LoopEnd { .. }
        | Waiting::LoopPaused { .. }
        | Waiting::WorkflowRun { .. } => false,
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
