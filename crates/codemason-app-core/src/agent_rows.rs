//! What the agent rows of the Sessions pane do: their run/pause toggle,
//! their Delete action, plan approval and their status tooltip.
//!
//! Every agent row - a principal session, a running or finished sub-agent,
//! a team or swarm leader, a teammate - and every background shell task row
//! carries two controls at its right edge: a run/pause toggle and a trash
//! can. The toggle shows Pause while the agent runs and Run while it is
//! paused or stopped; where neither applies (a finished agent, a shell
//! task, a teammate that has not started) it is disabled. Both controls, the
//! row's context menu and the `Space` / `Delete` keys go through
//! [`request`], which opens the yes/no confirmation
//! ([`App::open_row_action`] with [`RowAction::Agent`]); only the `Yes`
//! answer runs [`perform`].
//!
//! On a leader the actions cascade: Pause and Run reach every member of
//! its team, and Delete cancels the leader, shuts down every member and
//! removes the team.
//!
//! Every action targets the row's own session or team, whichever session
//! is focused. Errors go to the status line as `[error] <reason>`.
//!
//! Dependencies: `codemason-agent` (task, team and plan state) and the
//! sidebar's rows ([`crate::sessions_sidebar_state`]).

use codemason_agent::task::TaskStatus;
use codemason_agent::team::MemberStatus;
use codemason_types::strutil::format_duration_compact;

use crate::app::{App, RowAction, SessionView};
use crate::sessions_sidebar_state::{
    LeaderState, SidebarLeader, SidebarRow, build_rows, leader_label, shell_label,
};

/// The row an agent action applies to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentTarget {
    /// A principal (top-level) session.
    Session {
        /// The session's id.
        session_id: String,
    },
    /// A running (or paused) sub-agent.
    SubAgent {
        /// Its task id.
        task_id: String,
        /// Its child session id.
        session_id: String,
    },
    /// A finished sub-agent of the completed history.
    FinishedSubAgent {
        /// Its task id.
        task_id: String,
        /// Its child session id.
        session_id: String,
    },
    /// A team or swarm leader.
    Leader {
        /// The leader's session id.
        session_id: String,
        /// Its team; empty before the team exists.
        team_name: String,
    },
    /// A member of a leader's team.
    Teammate {
        /// The team.
        team_name: String,
        /// The member's agent id.
        agent_id: String,
    },
    /// A background shell task.
    Shell {
        /// The background task's id.
        task_id: String,
        /// Whether it was still running when the row was read: Delete
        /// kills a running one and removes a finished one from the list.
        running: bool,
    },
}

/// What an agent action does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentVerb {
    /// Pause a running agent (a principal session: stop its turn).
    Pause,
    /// Run a paused or halted agent again.
    Run,
    /// Delete the agent (kill a running shell task).
    Delete,
}

/// Which of a row's two controls was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowRequest {
    /// The run/pause toggle: Pause or Run, whichever the row shows.
    Toggle,
    /// The trash can.
    Delete,
}

/// The state of a row's run/pause toggle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Toggle {
    /// What it shows and does: [`AgentVerb::Pause`] while the agent runs,
    /// [`AgentVerb::Run`] otherwise.
    pub verb: AgentVerb,
    /// Whether it can act now; a disabled toggle is drawn greyed.
    pub enabled: bool,
}

impl Toggle {
    /// A disabled toggle, drawn as Run.
    const DISABLED: Self = Self {
        verb: AgentVerb::Run,
        enabled: false,
    };

    /// A disabled toggle drawn as Pause: an agent that is alive but cannot
    /// be paused now (it is starting, waiting on plan approval or blocked
    /// on dependencies).
    const NO_PAUSE: Self = Self {
        verb: AgentVerb::Pause,
        enabled: false,
    };

    /// An enabled toggle doing `verb`.
    const fn on(verb: AgentVerb) -> Self {
        Self {
            verb,
            enabled: true,
        }
    }
}

/// The agent row `row` acts on, or `None` for a row that is not one
/// (headings, `New session`, `Search`, a spacer).
///
/// # Arguments
///
/// * `row` - a row from [`build_rows`].
///
/// # Returns
///
/// Its target.
#[must_use]
pub fn target_of(row: &SidebarRow) -> Option<AgentTarget> {
    match row {
        SidebarRow::Session { id, .. } => Some(AgentTarget::Session {
            session_id: id.clone(),
        }),
        SidebarRow::SubAgent { task_id, id, .. } => Some(AgentTarget::SubAgent {
            task_id: task_id.clone(),
            session_id: id.clone(),
        }),
        SidebarRow::FinishedSubAgent { task_id, id, .. } => Some(AgentTarget::FinishedSubAgent {
            task_id: task_id.clone(),
            session_id: id.clone(),
        }),
        SidebarRow::TeamLeader {
            session_id,
            team_name,
            ..
        } => Some(AgentTarget::Leader {
            session_id: session_id.clone(),
            team_name: team_name.clone(),
        }),
        SidebarRow::Teammate {
            team_name,
            agent_id,
            ..
        } => Some(AgentTarget::Teammate {
            team_name: team_name.clone(),
            agent_id: agent_id.clone(),
        }),
        SidebarRow::ShellTask {
            task_id, status, ..
        } => Some(AgentTarget::Shell {
            task_id: task_id.clone(),
            running: status == "running",
        }),
        SidebarRow::NewSession
        | SidebarRow::Spacer
        | SidebarRow::Search
        | SidebarRow::Header { .. } => None,
    }
}

/// The open view of session `id`: the focused one or a background one.
fn view_of<'a>(app: &'a App, id: &str) -> Option<&'a SessionView> {
    if app.session.session_id.as_deref() == Some(id) {
        return Some(&app.session);
    }
    app.background
        .iter()
        .find(|v| v.session_id.as_deref() == Some(id))
}

/// The listed leader whose session is `session_id`.
fn leader_of<'a>(app: &'a App, session_id: &str) -> Option<&'a SidebarLeader> {
    app.sidebar
        .leaders
        .iter()
        .find(|l| l.session_id == session_id)
}

/// The running task whose child session is `session_id`.
fn task_of<'a>(app: &'a App, session_id: &str) -> Option<&'a codemason_agent::task::TaskEntry> {
    app.active_tasks
        .iter()
        .find(|t| t.child_session_id == session_id)
}

/// The status of member `agent_id` of team `team_name`: the sidebar's
/// cached copy, else the live team list.
fn member_status(app: &App, team_name: &str, agent_id: &str) -> Option<MemberStatus> {
    app.sidebar
        .leaders
        .iter()
        .filter(|l| l.team_name == team_name)
        .flat_map(|l| l.teammates.iter())
        .find(|m| m.agent_id == agent_id)
        .map(|m| m.status)
        .or_else(|| app.team_member(team_name, agent_id).map(|m| m.status))
}

/// Whether member `agent_id` of `team_name` has a session.
fn member_started(app: &App, team_name: &str, agent_id: &str) -> bool {
    app.sidebar
        .leaders
        .iter()
        .filter(|l| l.team_name == team_name)
        .flat_map(|l| l.teammates.iter())
        .find(|m| m.agent_id == agent_id)
        .map_or_else(
            || app.team_member_session_id(team_name, agent_id).is_some(),
            |m| m.session_id.is_some(),
        )
}

/// The toggle of a member in `status`.
///
/// Pause is offered only where `TeamManager::suspend_teammate` accepts it
/// (`Working`, `Idle`) and Run only where `resume_teammate` restores a
/// paused member (`Suspended`). A `Blocked` member is accepted by both, but
/// pausing it would lose its block and resuming it would clear the block
/// before its dependencies finish, so neither is offered: the toggle is a
/// disabled Pause, as for a member that is starting or waiting on plan
/// approval.
fn member_toggle(status: MemberStatus, started: bool) -> Toggle {
    if !started {
        return Toggle::DISABLED;
    }
    match status {
        MemberStatus::Working | MemberStatus::Idle => Toggle::on(AgentVerb::Pause),
        MemberStatus::Suspended => Toggle::on(AgentVerb::Run),
        MemberStatus::Spawning | MemberStatus::PlanPending | MemberStatus::Blocked => {
            Toggle::NO_PAUSE
        }
        MemberStatus::ShuttingDown | MemberStatus::Stopped | MemberStatus::Failed => {
            Toggle::DISABLED
        }
    }
}

/// The state of the run/pause toggle of `target`.
///
/// # Arguments
///
/// * `app` - for the live task, team and view state.
/// * `target` - the row.
///
/// # Returns
///
/// Pause while the agent runs, Run while it is paused or halted, and a
/// disabled toggle where neither applies.
#[must_use]
pub fn toggle_of(app: &App, target: &AgentTarget) -> Toggle {
    match target {
        AgentTarget::Session { session_id } => match view_of(app, session_id) {
            Some(view) if view.is_processing => Toggle::on(AgentVerb::Pause),
            Some(view) if view.agent_halted => Toggle::on(AgentVerb::Run),
            Some(_) | None => Toggle::DISABLED,
        },
        AgentTarget::SubAgent { task_id, .. } => {
            match app.active_tasks.iter().find(|t| &t.id == task_id) {
                Some(task) => match task.status {
                    TaskStatus::Running => Toggle::on(AgentVerb::Pause),
                    TaskStatus::Suspended => Toggle::on(AgentVerb::Run),
                    TaskStatus::Terminating
                    | TaskStatus::Completed
                    | TaskStatus::Failed
                    | TaskStatus::Cancelled
                    | TaskStatus::TimedOut => Toggle::DISABLED,
                },
                None => Toggle::DISABLED,
            }
        }
        AgentTarget::Leader { session_id, .. } => match task_of(app, session_id) {
            Some(task) if task.status == TaskStatus::Suspended => Toggle::on(AgentVerb::Run),
            Some(task) if task.status == TaskStatus::Running => Toggle::on(AgentVerb::Pause),
            Some(_) | None => Toggle::DISABLED,
        },
        AgentTarget::Teammate {
            team_name,
            agent_id,
        } => match member_status(app, team_name, agent_id) {
            Some(status) => member_toggle(status, member_started(app, team_name, agent_id)),
            None => Toggle::DISABLED,
        },
        AgentTarget::FinishedSubAgent { .. } | AgentTarget::Shell { .. } => Toggle::DISABLED,
    }
}

/// Whether shell task `task_id` is still running.
fn shell_running(app: &App, task_id: &str) -> bool {
    app.bg_tasks
        .iter()
        .any(|t| t.id == task_id && t.status == "running")
}

/// The name a confirmation and a tooltip give `target`.
fn name_of(app: &App, target: &AgentTarget) -> String {
    match target {
        AgentTarget::Session { session_id } => {
            let title = app.session_title(session_id);
            if title.is_empty() {
                format!(
                    "untitled {}",
                    codemason_types::strutil::short_suffix(session_id, 8)
                )
            } else {
                title
            }
        }
        AgentTarget::SubAgent { task_id, .. } => app
            .active_tasks
            .iter()
            .find(|t| &t.id == task_id)
            .map_or_else(|| "sub-agent".to_string(), |t| t.agent_name.clone()),
        AgentTarget::FinishedSubAgent { task_id, .. } => app
            .agents_history
            .iter()
            .find(|t| &t.id == task_id)
            .map_or_else(|| "sub-agent".to_string(), |t| t.agent_name.clone()),
        AgentTarget::Leader { team_name, .. } => leader_label(team_name),
        AgentTarget::Teammate {
            team_name,
            agent_id,
        } => app
            .sidebar
            .leaders
            .iter()
            .filter(|l| &l.team_name == team_name)
            .flat_map(|l| l.teammates.iter())
            .find(|m| &m.agent_id == agent_id)
            .map(|m| m.name.clone())
            .or_else(|| app.team_member(team_name, agent_id).map(|m| m.name))
            .unwrap_or_else(|| agent_id.clone()),
        AgentTarget::Shell { task_id, .. } => app
            .bg_tasks
            .iter()
            .find(|t| &t.id == task_id)
            .map_or_else(|| "shell task".to_string(), |t| shell_label(&t.command)),
    }
}

/// How many teammates an action on `target` cascades to: a leader's
/// members, none for any other row.
fn members_of(app: &App, target: &AgentTarget) -> usize {
    match target {
        AgentTarget::Leader { session_id, .. } => {
            leader_of(app, session_id).map_or(0, |l| l.teammates.len())
        }
        AgentTarget::Session { .. }
        | AgentTarget::SubAgent { .. }
        | AgentTarget::FinishedSubAgent { .. }
        | AgentTarget::Teammate { .. }
        | AgentTarget::Shell { .. } => 0,
    }
}

/// The confirmation's question, e.g. `Delete team-leader: alpha and its 3
/// teammates?`.
///
/// # Arguments
///
/// * `verb` - the action.
/// * `target` - the row.
/// * `name` - the row's name.
/// * `members` - how many teammates the action cascades to.
///
/// # Returns
///
/// The question, used as the dialog title.
#[must_use]
pub fn question(verb: AgentVerb, target: &AgentTarget, name: &str, members: usize) -> String {
    let with = match members {
        0 => String::new(),
        1 => " and its 1 teammate".to_string(),
        n => format!(" and its {n} teammates"),
    };
    let word = match verb {
        AgentVerb::Pause => "Pause",
        AgentVerb::Run => "Run",
        AgentVerb::Delete => confirm_label(verb, target),
    };
    match (verb, target) {
        (AgentVerb::Delete, AgentTarget::Shell { running: false, .. }) => {
            format!("Remove {name} from the list?")
        }
        _ => format!("{word} {name}{with}?"),
    }
}

/// The verb the confirming button carries: `Pause`, `Run`, `Delete`, or
/// `Kill` / `Remove` for a running / finished shell task.
///
/// # Arguments
///
/// * `verb` - the action.
/// * `target` - the row.
#[must_use]
pub fn confirm_label(verb: AgentVerb, target: &AgentTarget) -> &'static str {
    match (verb, target) {
        (AgentVerb::Pause, _) => "Pause",
        (AgentVerb::Run, _) => "Run",
        (AgentVerb::Delete, AgentTarget::Shell { running: true, .. }) => "Kill",
        (AgentVerb::Delete, AgentTarget::Shell { running: false, .. }) => "Remove",
        (AgentVerb::Delete, _) => "Delete",
    }
}

/// The line under the question: what the answer does.
///
/// # Arguments
///
/// * `verb` - the action.
/// * `target` - the row.
#[must_use]
pub fn consequence(verb: AgentVerb, target: &AgentTarget) -> String {
    match (verb, target) {
        (AgentVerb::Pause, AgentTarget::Session { .. }) => {
            "Stops the running turn; Run continues it.".to_string()
        }
        (AgentVerb::Pause, _) => "It stops at its next step; Run continues it.".to_string(),
        (AgentVerb::Run, _) => "It continues from where it stopped.".to_string(),
        (AgentVerb::Delete, AgentTarget::Shell { running: true, .. }) => {
            "The shell task is killed and leaves the list.".to_string()
        }
        (AgentVerb::Delete, AgentTarget::Shell { running: false, .. }) => {
            "The finished shell task leaves the list.".to_string()
        }
        (AgentVerb::Delete, AgentTarget::Leader { .. }) => {
            "Cancels the leader, shuts its teammates down and deletes the team; cannot be undone."
                .to_string()
        }
        (AgentVerb::Delete, AgentTarget::Teammate { .. }) => {
            "Shuts it down and removes it from its team; cannot be undone.".to_string()
        }
        (AgentVerb::Delete, _) => "Deletes it and its session; cannot be undone.".to_string(),
    }
}

/// Reports `message` on the status line as an error.
fn error(app: &mut App, message: &str) {
    app.status = format!("[error] {message}");
}

/// Asks to pause, run or delete `target`: opens the yes/no confirmation,
/// or reports why nothing can be done. A principal session's Delete is the
/// session delete confirmation ([`App::open_row_action`] with
/// [`RowAction::DeleteSession`]).
///
/// # Arguments
///
/// * `app` - the application.
/// * `target` - the row.
/// * `request` - which control was asked for.
pub fn request(app: &mut App, target: AgentTarget, request: RowRequest) {
    let verb = match request {
        RowRequest::Toggle => {
            let toggle = toggle_of(app, &target);
            if !toggle.enabled {
                error(app, "nothing to pause or run there");
                return;
            }
            toggle.verb
        }
        RowRequest::Delete => AgentVerb::Delete,
    };
    if let (AgentVerb::Delete, AgentTarget::Session { session_id }) = (verb, &target) {
        let session_id = session_id.clone();
        if let Err(e) = app.request_delete_session(&session_id) {
            error(app, &e);
        }
        return;
    }
    let name = name_of(app, &target);
    let members = members_of(app, &target);
    app.open_row_action(RowAction::Agent {
        verb,
        target,
        name,
        members,
    });
}

/// [`request`] for the row at `index` of [`build_rows`].
///
/// # Returns
///
/// Whether the row is an agent row (the request was handled).
pub fn request_row(app: &mut App, index: usize, req: RowRequest) -> bool {
    let Some(target) = build_rows(app).get(index).and_then(target_of) else {
        return false;
    };
    request(app, target, req);
    true
}

/// Runs a confirmed agent action. A toggle is re-checked first: one whose
/// row moved on since the question was asked (its agent finished, or was
/// paused another way) does nothing.
///
/// # Arguments
///
/// * `app` - the application.
/// * `verb` - the confirmed action.
/// * `target` - the row.
pub fn perform(app: &mut App, verb: AgentVerb, target: &AgentTarget) {
    if verb != AgentVerb::Delete {
        let toggle = toggle_of(app, target);
        if !toggle.enabled || toggle.verb != verb {
            return;
        }
    }
    match (verb, target) {
        (AgentVerb::Pause, AgentTarget::Session { session_id }) => pause_session(app, session_id),
        (AgentVerb::Run, AgentTarget::Session { session_id }) => run_session(app, session_id),
        (AgentVerb::Delete, AgentTarget::Session { session_id }) => {
            let result = app.delete_session_by_id(session_id);
            if let Err(e) = result {
                error(app, &e);
            }
        }
        (AgentVerb::Pause, AgentTarget::SubAgent { task_id, .. }) => {
            app.suspend_agent_task(task_id);
        }
        (AgentVerb::Run, AgentTarget::SubAgent { task_id, .. }) => app.resume_agent_task(task_id),
        (
            AgentVerb::Delete,
            AgentTarget::SubAgent {
                task_id,
                session_id,
            },
        ) => {
            app.kill_agent_task(task_id);
            if !app.pending_agent_deletes.contains(session_id) {
                app.pending_agent_deletes.push(session_id.clone());
            }
            app.status = format!("deleting {}", name_of(app, target));
        }
        (
            AgentVerb::Delete,
            AgentTarget::FinishedSubAgent {
                task_id,
                session_id,
            },
        ) => {
            app.agents_history.retain(|row| &row.id != task_id);
            if let Err(e) = app.delete_session_by_id(session_id) {
                error(app, &e);
            }
        }
        (
            AgentVerb::Pause,
            AgentTarget::Leader {
                session_id,
                team_name,
            },
        ) => {
            if let Some(task) = task_of(app, session_id).map(|t| t.id.clone()) {
                app.suspend_agent_task(&task);
            }
            for agent_id in members_with(app, session_id, AgentVerb::Pause) {
                app.dispatch_suspend_teammate(team_name, &agent_id);
            }
        }
        (
            AgentVerb::Run,
            AgentTarget::Leader {
                session_id,
                team_name,
            },
        ) => {
            if let Some(task) = task_of(app, session_id).map(|t| t.id.clone()) {
                app.resume_agent_task(&task);
            }
            for agent_id in members_with(app, session_id, AgentVerb::Run) {
                app.dispatch_resume_teammate(team_name, &agent_id);
            }
        }
        (
            AgentVerb::Delete,
            AgentTarget::Leader {
                session_id,
                team_name,
            },
        ) => delete_leader(app, session_id, team_name),
        (
            AgentVerb::Pause,
            AgentTarget::Teammate {
                team_name,
                agent_id,
            },
        ) => app.dispatch_suspend_teammate(team_name, agent_id),
        (
            AgentVerb::Run,
            AgentTarget::Teammate {
                team_name,
                agent_id,
            },
        ) => app.dispatch_resume_teammate(team_name, agent_id),
        (
            AgentVerb::Delete,
            AgentTarget::Teammate {
                team_name,
                agent_id,
            },
        ) => {
            // With no manager bound (after a restart) the roster is edited on
            // disk, in the directory of the team's own leader.
            let team_dir = if app.session_processor.team_managers.get(team_name).is_some() {
                None
            } else {
                app.sidebar
                    .leaders
                    .iter()
                    .find(|l| &l.team_name == team_name)
                    .map(|l| l.session_id.clone())
                    .and_then(|lead| leader_team_dir(app, &lead, team_name).ok())
            };
            app.dispatch_remove_teammate(team_name, agent_id, team_dir);
            app.sidebar
                .dismissed_teammates
                .insert((team_name.clone(), agent_id.clone()));
            for leader in &mut app.sidebar.leaders {
                if &leader.team_name == team_name {
                    leader.teammates.retain(|m| &m.agent_id != agent_id);
                }
            }
        }
        (AgentVerb::Delete, AgentTarget::Shell { task_id, .. }) => {
            if shell_running(app, task_id) {
                app.cancel_bg_task(task_id);
            }
            app.bg_tasks.retain(|t| &t.id != task_id);
        }
        (
            AgentVerb::Pause | AgentVerb::Run,
            AgentTarget::FinishedSubAgent { .. } | AgentTarget::Shell { .. },
        ) => {}
    }
    app.sidebar.teams_dirty = true;
}

/// The members of leader `session_id`'s team a cascading `verb` reaches:
/// for Pause the started members the manager can suspend (`Working`,
/// `Idle`), for Run the `Suspended` ones. Members it cannot act on (starting,
/// waiting on plan approval, dependency-blocked, finished) are skipped and
/// keep their state.
fn members_with(app: &App, session_id: &str, verb: AgentVerb) -> Vec<String> {
    leader_of(app, session_id)
        .map(|leader| {
            leader
                .teammates
                .iter()
                .filter(|m| {
                    let toggle = member_toggle(m.status, m.session_id.is_some());
                    toggle.enabled && toggle.verb == verb
                })
                .map(|m| m.agent_id.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// Stops the running turn of principal session `session_id` (the Esc /
/// halt path for the focused session; the same flag for a background one).
fn pause_session(app: &mut App, session_id: &str) {
    if app.session.session_id.as_deref() == Some(session_id) {
        app.halt_running_agent();
        return;
    }
    let flag = view_of(app, session_id).and_then(|v| v.cancel_flag.clone());
    if let Some(flag) = flag {
        flag.store(true, std::sync::atomic::Ordering::Relaxed);
        app.status = "halting agent...".to_string();
    }
}

/// Resumes the halted principal session `session_id` (the `/resume`
/// path), swapping a background view in for the call so the session keeps
/// running in the background.
fn run_session(app: &mut App, session_id: &str) {
    if app.session.session_id.as_deref() == Some(session_id) {
        if !app.dispatch_resume_continuation() {
            error(app, "no active session");
        }
        return;
    }
    let Some(index) = app.background.position(session_id) else {
        return;
    };
    // The resume reports "processing" on the status line, which belongs to
    // the focused session: keep the focused line as it was.
    let status = app.status.clone();
    swap_in(app, index);
    let resumed = app.dispatch_resume_continuation();
    swap_in(app, index);
    app.status = status;
    if !resumed {
        error(app, "no active session");
    }
}

/// Swaps background view `index` with the focused one (twice restores).
fn swap_in(app: &mut App, index: usize) {
    if let Some(view) = app.background.view_mut(index) {
        std::mem::swap(&mut app.session, view);
    }
}

/// The directory of team `team_name` led by `session_id`, resolved from the
/// leader's own session, never from the focused one.
///
/// The candidates are the bound manager's directory (when that manager is
/// this leader's), the team under the leader session's project
/// `.codemason/teams/` and the user-global one. A candidate counts only when
/// it exists, sits directly inside one of those teams roots under its own
/// name, and its `config.json` names `session_id` as the lead.
///
/// # Errors
///
/// A message when no candidate, or more than one, qualifies.
fn leader_team_dir(
    app: &App,
    session_id: &str,
    team_name: &str,
) -> Result<std::path::PathBuf, String> {
    use codemason_agent::team::{
        TeamStore, find_project_teams_dir, global_teams_dir, validate_team_name,
    };
    validate_team_name(team_name).map_err(|e| e.to_string())?;
    let directory = app
        .session_directory(session_id)
        .or_else(|| leader_of(app, session_id).and_then(|l| app.session_directory(&l.parent_id)));
    let roots: Vec<std::path::PathBuf> = directory
        .as_deref()
        .and_then(find_project_teams_dir)
        .into_iter()
        .chain(global_teams_dir())
        .filter_map(|root| root.canonicalize().ok())
        .collect();
    let mut candidates: Vec<std::path::PathBuf> =
        roots.iter().map(|root| root.join(team_name)).collect();
    if let Some(manager) = app.session_processor.team_managers.get(team_name)
        && manager.lead_session_id == session_id
    {
        candidates.push(manager.team_dir.clone());
    }
    let mut found: Vec<std::path::PathBuf> = Vec::new();
    for candidate in candidates {
        let Ok(dir) = candidate.canonicalize() else {
            continue;
        };
        let in_root = dir.file_name().is_some_and(|n| n == team_name)
            && dir.parent().is_some_and(|p| roots.iter().any(|r| r == p));
        let led_here = TeamStore::load(&dir).is_ok_and(|s| s.config.lead_session_id == session_id);
        if in_root && led_here && !found.contains(&dir) {
            found.push(dir);
        }
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err(format!(
            "team {team_name}: its directory was not found next to its leader's session; \
             nothing deleted on disk"
        )),
        _ => Err(format!(
            "team {team_name}: more than one directory matches its leader; nothing deleted on disk"
        )),
    }
}

/// Deletes leader `session_id` and its team `team_name`: the row and its
/// record go at once; on the runtime the swarm job stops, the leader is
/// cancelled (the `/team close` path), every member is shut down and the
/// team directory removed (the `/team delete` path).
///
/// The directory comes from [`leader_team_dir`]; when it cannot be
/// resolved unambiguously nothing is deleted on disk and the status line
/// says so.
fn delete_leader(app: &mut App, session_id: &str, team_name: &str) {
    app.sidebar.dismissed_leaders.insert(session_id.to_string());
    app.sidebar.leaders.retain(|l| l.session_id != session_id);
    app.agents_history
        .retain(|row| row.child_session_id != session_id);
    crate::sessions_sidebar_state::forget_leader(app, session_id);
    let mut team_dir = None;
    let mut dir_error = None;
    if !team_name.is_empty() {
        match leader_team_dir(app, session_id, team_name) {
            Ok(dir) => team_dir = Some(dir),
            Err(e) => dir_error = Some(e),
        }
        for view in std::iter::once(&mut app.session).chain(app.background.iter_mut()) {
            if view
                .active_team
                .as_ref()
                .is_some_and(|t| t.name == team_name)
            {
                view.active_team = None;
                view.team_members.clear();
                view.focused_teammate = None;
            }
            view.team_message_counts
                .retain(|(team, _), _| team != team_name);
        }
    }
    // Only this leader's own manager is shut down and dropped: a manager of
    // a same-named team in another project is left alone.
    let manager = app
        .session_processor
        .team_managers
        .get(team_name)
        .filter(|m| m.lead_session_id == session_id);
    let stop_jobs = app.detach_swarm_autocomplete(team_name);
    if manager.is_some() {
        app.drop_team_from_pane(team_name);
    }
    let agents = app.session_processor.agent_manager.get().cloned();
    let lead = session_id.to_string();
    let name = team_name.to_string();
    let errors = std::sync::Arc::clone(&app.row_action_errors);
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(async move {
            stop_jobs.await;
            if let Some(agents) = agents {
                codemason_agent::team::leader::cancel_leader_for_session(&agents, &lead).await;
            }
            if let Some(manager) = manager
                && let Err(e) = manager.shutdown_all().await
            {
                tracing::warn!("team {name}: teammates not all shut down: {e}");
            }
            if let Some(dir) = team_dir
                && let Err(e) = std::fs::remove_dir_all(&dir)
            {
                report_error(
                    &errors,
                    format!("team {name}: directory {} not removed: {e}", dir.display()),
                );
            }
        });
    }
    match dir_error {
        Some(e) => error(app, &e),
        None => app.status = format!("deleted {}", leader_label(team_name)),
    }
}

/// Approves or rejects the plan teammate `agent_id` of `team_name` is
/// waiting on (the `/team approve` / `/team reject` verdict). A rejection
/// carries a fixed note asking the teammate to revise and resubmit.
///
/// # Arguments
///
/// * `app` - the application.
/// * `team_name` - the teammate's team.
/// * `agent_id` - the teammate.
/// * `approve` - approve (`true`) or reject.
pub fn answer_plan(app: &mut App, team_name: &str, agent_id: &str, approve: bool) {
    if member_status(app, team_name, agent_id) != Some(MemberStatus::PlanPending) {
        error(app, "that teammate has no plan waiting for approval");
        return;
    }
    let feedback = if approve {
        "Plan approved."
    } else {
        "Plan rejected from the Sessions pane: revise it and resubmit with team_submit_plan."
    };
    match app.submit_plan_verdict_in(team_name, agent_id, approve, feedback) {
        Ok(()) => {
            let verdict = if approve { "approved" } else { "rejected" };
            app.status = format!("team: plan {verdict} for {agent_id}");
        }
        Err(e) => error(app, &e.to_string()),
    }
    app.sidebar.teams_dirty = true;
}

/// Records `message` as a failure of an agent action that ran on the
/// runtime, for [`poll_row_action_errors`] to show on the status line.
pub(crate) fn report_error(errors: &RowActionErrors, message: String) {
    tracing::warn!("{message}");
    match errors.lock() {
        Ok(mut list) => list.push(message),
        Err(poisoned) => poisoned.into_inner().push(message),
    }
}

/// Failures of agent actions that ran on the runtime, waiting to be shown
/// on the status line.
pub type RowActionErrors = std::sync::Arc<std::sync::Mutex<Vec<String>>>;

/// Shows the newest failure an agent action reported from the runtime
/// ([`App::row_action_errors`]) on the status line as `[error] <reason>`.
/// Called from the timer pass.
pub fn poll_row_action_errors(app: &mut App) {
    let newest = match app.row_action_errors.lock() {
        Ok(mut errors) => errors.drain(..).next_back(),
        Err(poisoned) => poisoned.into_inner().drain(..).next_back(),
    };
    if let Some(message) = newest {
        error(app, &message);
    }
}

/// Deletes the child sessions of sub-agents deleted while their task was
/// still stopping, once the task has left [`App::active_tasks`]. Called
/// from the timer pass.
pub fn poll_pending_deletes(app: &mut App) {
    if app.pending_agent_deletes.is_empty() {
        return;
    }
    let ready: Vec<String> = app
        .pending_agent_deletes
        .iter()
        .filter(|id| {
            !app.active_tasks
                .iter()
                .any(|task| &task.child_session_id == *id)
        })
        .cloned()
        .collect();
    app.pending_agent_deletes.retain(|id| !ready.contains(id));
    for id in ready {
        app.agents_history.retain(|row| row.child_session_id != id);
        if let Err(e) = app.delete_session_by_id(&id) {
            error(app, &e);
        }
    }
}

/// Elapsed time since `since`, compact (`3m`).
fn elapsed(since: chrono::DateTime<chrono::Utc>) -> String {
    format_duration_compact((chrono::Utc::now() - since).num_seconds())
}

/// The `Steps:` line of session `session_id`, when it has made any.
fn steps_line(app: &App, session_id: &str) -> Option<String> {
    let steps = app.event_bus.current_tool_calls(session_id);
    (steps > 0).then(|| format!("Steps: {steps}"))
}

/// A task status in words.
fn task_status_words(status: &TaskStatus) -> &'static str {
    match status {
        TaskStatus::Running => "running",
        TaskStatus::Suspended => "paused",
        TaskStatus::Terminating => "stopping",
        TaskStatus::Completed => "done",
        TaskStatus::Failed => "failed",
        TaskStatus::Cancelled => "cancelled",
        TaskStatus::TimedOut => "timed out",
    }
}

/// The hint a finished sub-agent row shows after its name: `(done)`,
/// `(failed)`, `(cancelled)` or `(timed out)`.
#[must_use]
pub fn finished_hint(status: &TaskStatus) -> String {
    format!("({})", task_status_words(status))
}

/// A run's execution contract in words.
fn contract_words(detached: bool, background: bool) -> &'static str {
    if detached {
        "Contract: detached (fire and forget)"
    } else if background {
        "Contract: background (bg)"
    } else {
        "Contract: foreground (fg)"
    }
}

/// The status tooltip of `row`, one line per item: its name, agent type,
/// status, model, elapsed time, steps, task counts, messages and a pending
/// plan, as far as each applies to the row. Fields that do not apply are
/// left out. Rows that are not agent rows have none.
///
/// # Arguments
///
/// * `app` - for the live task, team and view state.
/// * `row` - a row from [`build_rows`].
///
/// # Returns
///
/// The lines; empty for a row with no tooltip.
#[must_use]
pub fn tooltip(app: &App, row: &SidebarRow) -> Vec<String> {
    let mut lines = kind_tooltip(app, row);
    if !lines.is_empty() {
        // The activity line follows the status line (or the name), in the
        // words of the row's activity indicator.
        let at = lines
            .iter()
            .position(|l| l.starts_with("Status: "))
            .map_or(1, |i| i + 1)
            .min(lines.len());
        let active = is_active(app, row);
        lines.insert(at, format!("Activity: {}", activity_label(active)));
    }
    lines
}

/// The lines of [`tooltip`] before the `Activity:` line goes in.
fn kind_tooltip(app: &App, row: &SidebarRow) -> Vec<String> {
    match row {
        SidebarRow::Session { id, title, .. } => session_tooltip(app, id, title),
        SidebarRow::SubAgent { task_id, id, .. } => subagent_tooltip(app, task_id, id),
        SidebarRow::FinishedSubAgent { task_id, .. } => finished_tooltip(app, task_id),
        SidebarRow::TeamLeader {
            session_id,
            team_name,
            state,
            suspended,
            ..
        } => leader_tooltip(app, session_id, team_name, *state, *suspended),
        SidebarRow::Teammate {
            team_name,
            agent_id,
            name,
            status,
            waiting_for,
            session_id,
            ..
        } => teammate_tooltip(
            app,
            team_name,
            agent_id,
            name,
            *status,
            waiting_for,
            session_id.is_none(),
        ),
        SidebarRow::ShellTask { task_id, .. } => shell_tooltip(app, task_id),
        SidebarRow::NewSession
        | SidebarRow::Spacer
        | SidebarRow::Search
        | SidebarRow::Header { .. } => Vec::new(),
    }
}

/// A principal session's lines.
fn session_tooltip(app: &App, id: &str, title: &str) -> Vec<String> {
    let mut lines = vec![format!("Session {title}")];
    if let Some(view) = view_of(app, id) {
        lines.push(format!("Agent type: {}", view.agent_name));
        let status = if view.is_processing {
            "running"
        } else if view.agent_halted {
            "paused (halted; Run resumes it)"
        } else {
            "idle"
        };
        lines.push(format!("Status: {status}"));
        if app.session.session_id.as_deref() == Some(id)
            && let Some(model) = app.active_model_ref_string()
        {
            lines.push(format!("Model: {model}"));
        }
    }
    lines.extend(steps_line(app, id));
    lines
}

/// A running sub-agent's lines: what the Agents pane's columns showed.
fn subagent_tooltip(app: &App, task_id: &str, session_id: &str) -> Vec<String> {
    let Some(task) = app.active_tasks.iter().find(|t| t.id == task_id) else {
        return vec!["Sub-agent".to_string()];
    };
    let mut lines = vec![
        format!("Sub-agent {}", task.agent_name),
        format!("Agent type: {}", task.agent_name),
        format!("Status: {}", task_status_words(&task.status)),
    ];
    if app
        .custom_agent_defs
        .iter()
        .any(|def| def.agent_info.name == task.agent_name)
    {
        lines.push("Custom agent (defined in your agents folder)".to_string());
    }
    if app
        .session
        .team_members
        .iter()
        .any(|m| m.session_id.as_deref() == Some(session_id))
    {
        lines.push("Runs a teammate's session".to_string());
    }
    if task.waiter_count > 0 {
        lines.push(format!("Waiters: {}", task.waiter_count));
    }
    lines.push(contract_words(task.detached, task.background).to_string());
    lines.push(format!("Elapsed: {}", elapsed(task.created_at)));
    lines.extend(steps_line(app, session_id));
    lines.push(format!(
        "Task: {}",
        task.task_prompt.lines().next().unwrap_or_default()
    ));
    lines
}

/// A finished sub-agent's lines.
fn finished_tooltip(app: &App, task_id: &str) -> Vec<String> {
    let Some(done) = app.agents_history.iter().find(|t| t.id == task_id) else {
        return vec!["Finished sub-agent".to_string()];
    };
    let mut lines = vec![
        format!("Sub-agent {}", done.agent_name),
        format!("Agent type: {}", done.agent_name),
        format!("Status: {}", task_status_words(&done.status)),
        contract_words(done.detached, done.background).to_string(),
        format!(
            "Ran for: {}",
            format_duration_compact(i64::try_from(done.duration_secs()).unwrap_or(i64::MAX))
        ),
    ];
    if let Some(note) = done.durable_copy_absence() {
        lines.push(note.to_string());
    }
    lines.push("Open to read its output".to_string());
    lines
}

/// A leader's lines.
fn leader_tooltip(
    app: &App,
    session_id: &str,
    team_name: &str,
    state: LeaderState,
    suspended: bool,
) -> Vec<String> {
    let leader = leader_of(app, session_id);
    let mut lines = vec![leader_label(team_name)];
    if let Some(agent) = leader.and_then(|l| l.agent_name.as_deref()) {
        lines.push(format!("Agent type: {agent}"));
    }
    let status = match (state, suspended) {
        (LeaderState::Running, true) => "paused",
        (LeaderState::Running, false) => "running",
        (LeaderState::Crashed, _) => "stopped (its team is still active)",
        (LeaderState::Done, _) => "done",
    };
    lines.push(format!("Status: {status}"));
    if let Some(leader) = leader.filter(|l| l.team_active) {
        lines.push(format!("Teammates: {}", leader.teammates.len()));
    }
    if let Some(task) = task_of(app, session_id) {
        lines.push(format!("Elapsed: {}", elapsed(task.created_at)));
    }
    lines.extend(steps_line(app, session_id));
    lines.push("Open to watch it and message it".to_string());
    lines
}

/// A teammate's lines.
fn teammate_tooltip(
    app: &App,
    team_name: &str,
    agent_id: &str,
    name: &str,
    status: MemberStatus,
    waiting_for: &[String],
    unstarted: bool,
) -> Vec<String> {
    let mate = app
        .sidebar
        .leaders
        .iter()
        .filter(|l| l.team_name == team_name)
        .flat_map(|l| l.teammates.iter())
        .find(|m| m.agent_id == agent_id);
    let mut lines = vec![format!("Teammate {name}")];
    if let Some(mate) = mate {
        lines.push(format!("Agent type: {}", mate.agent_type));
    }
    lines.push(if status == MemberStatus::Blocked {
        "Blocked: waiting for the subtasks it depends on to finish".to_string()
    } else {
        format!("Status: {}", status.display_label())
    });
    if !waiting_for.is_empty() {
        lines.push(format!("Waiting for: {}", waiting_for.join(", ")));
    }
    if status == MemberStatus::PlanPending {
        lines.push("Plan awaiting approval (right-click to approve or reject)".to_string());
    }
    if let Some(mate) = mate {
        lines.push(format!(
            "Model: {}",
            mate.model.as_deref().unwrap_or("(inherited)")
        ));
        lines.push(format!("Elapsed: {}", elapsed(mate.created_at)));
        if let Some(sid) = mate.session_id.as_deref() {
            lines.extend(steps_line(app, sid));
        }
        lines.push(format!(
            "Tasks: {} claimed, {} done",
            mate.claimed, mate.done
        ));
    }
    if let Some((sent, received)) = app
        .session
        .team_message_counts
        .get(&(team_name.to_string(), agent_id.to_string()))
    {
        lines.push(format!("Messages: {sent} sent, {received} received"));
    }
    lines.push(if unstarted {
        "Not started yet, so it cannot be opened; it starts when it is unblocked".to_string()
    } else {
        "Open to watch it and message it".to_string()
    });
    lines
}

/// A background shell task's lines: they open with `Background shell
/// task`, so it is never mistaken for an agent.
fn shell_tooltip(app: &App, task_id: &str) -> Vec<String> {
    let mut lines = vec!["Background shell task".to_string()];
    let Some(task) = app.bg_tasks.iter().find(|t| t.id == task_id) else {
        return lines;
    };
    lines.push(format!("Command: {}", task.command));
    lines.push(format!("Status: {}", task.status));
    let end = task.completed_at.unwrap_or_else(chrono::Utc::now);
    lines.push(format!(
        "Elapsed: {}",
        format_duration_compact((end - task.created_at).num_seconds())
    ));
    if let Some(code) = task.exit_code {
        lines.push(format!("Exit code: {code}"));
    }
    lines
}

/// Whether a permission request or a question is pending for session `id`.
///
/// The pending requests of the whole window are read, not just those of
/// `id`'s own open view: a question or permission prompt asked by a
/// sub-agent's session arrives in the window's queue while the *focused* view
/// is the one that owns the queue, so a view-keyed test would mark the wrong
/// row (the focused session) and leave the blocked sub-agent's row spinning.
/// Each request carries the session it belongs to, so the mark follows the
/// session that is actually blocked, whether it is focused, parked in the
/// background, or a sub-agent with no view of its own.
///
/// # Arguments
///
/// * `app` - for the window's pending questions and permission requests.
/// * `id` - the session id read from a row.
///
/// # Returns
///
/// `true` while a request of session `id` waits on the user.
fn pending_for(app: &App, id: &str) -> bool {
    let in_view = |view: &SessionView| {
        view.permission_queue.iter().any(|r| r.session_id == id)
            || view.questions.iter().any(|q| q.request.session_id == id)
    };
    in_view(&app.session) || app.background.iter().any(in_view)
}

/// Whether the agent of `row` is waiting on the user right now: its session
/// has a permission request or a question pending. The Sessions pane marks
/// such a row with an exclamation mark beside its activity indicator, so a
/// session blocked on the user is told apart from one that is simply idle.
///
/// # Arguments
///
/// * `app` - for the live views.
/// * `row` - a row from [`build_rows`].
///
/// # Returns
///
/// `true` while the row's session waits on the user.
#[must_use]
pub fn awaits_user(app: &App, row: &SidebarRow) -> bool {
    match row {
        SidebarRow::Session { id, .. } | SidebarRow::SubAgent { id, .. } => pending_for(app, id),
        SidebarRow::TeamLeader { session_id, .. } => pending_for(app, session_id),
        SidebarRow::Teammate {
            session_id: Some(id),
            ..
        } => pending_for(app, id),
        SidebarRow::FinishedSubAgent { .. }
        | SidebarRow::ShellTask { .. }
        | SidebarRow::Teammate {
            session_id: None, ..
        }
        | SidebarRow::NewSession
        | SidebarRow::Spacer
        | SidebarRow::Search
        | SidebarRow::Header { .. } => false,
    }
}

/// Whether the agent of `row` is active: its loop is working right now (a
/// turn in flight, the model streaming or tools running), or, for a shell
/// task, its process is running. Waiting on the user (a permission prompt
/// or a question, a plan awaiting approval), blocked on dependencies,
/// paused, idle, finished or crashed are all not active. The row's activity
/// indicator spins only while this holds, and its tooltip's `Activity:` line
/// says the same.
///
/// # Arguments
///
/// * `app` - for the live view, task, team and shell state.
/// * `row` - a row from [`build_rows`].
///
/// # Returns
///
/// `true` while the row's agent is working.
#[must_use]
pub fn is_active(app: &App, row: &SidebarRow) -> bool {
    match row {
        SidebarRow::Session { id, .. } => {
            view_of(app, id).is_some_and(|v| v.is_processing) && !pending_for(app, id)
        }
        SidebarRow::SubAgent { task_id, id, .. } => {
            app.active_tasks
                .iter()
                .any(|t| &t.id == task_id && t.status == TaskStatus::Running)
                && !pending_for(app, id)
        }
        SidebarRow::TeamLeader { session_id, .. } => {
            task_of(app, session_id).is_some_and(|t| t.status == TaskStatus::Running)
                && !pending_for(app, session_id)
        }
        SidebarRow::Teammate {
            session_id, status, ..
        } => {
            *status == MemberStatus::Working
                && session_id
                    .as_deref()
                    .is_some_and(|id| !pending_for(app, id))
        }
        SidebarRow::ShellTask { task_id, .. } => shell_running(app, task_id),
        SidebarRow::FinishedSubAgent { .. }
        | SidebarRow::NewSession
        | SidebarRow::Spacer
        | SidebarRow::Search
        | SidebarRow::Header { .. } => false,
    }
}

/// The accessible name of a row's activity indicator, and the word its
/// tooltip's `Activity:` line uses.
#[must_use]
pub const fn activity_label(active: bool) -> &'static str {
    if active { "Active" } else { "Idle" }
}
