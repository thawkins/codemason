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
use crate::session_map::has_waiting_run;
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
        /// The leader session of the team this member belongs to: a team name
        /// is unique only per project, so the leader is the team's identity.
        leader_session_id: String,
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
            leader_session_id,
            team_name,
            agent_id,
            ..
        } => Some(AgentTarget::Teammate {
            leader_session_id: leader_session_id.clone(),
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
pub(crate) fn view_of<'a>(app: &'a App, id: &str) -> Option<&'a SessionView> {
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

/// The member `agent_id` of the team led by `leader_session_id`, read from
/// the focused session's live team sections.
fn focused_member(
    app: &App,
    leader_session_id: &str,
    team_name: &str,
    agent_id: &str,
) -> Option<codemason_agent::team::TeamMember> {
    app.team_sections()
        .into_iter()
        .find(|s| s.name == team_name && s.lead_session_id == leader_session_id)
        .and_then(|s| s.members.into_iter().find(|m| m.agent_id == agent_id))
}

/// The status of member `agent_id` of the team led by `leader_session_id`:
/// the sidebar's cached copy, else the live team list. Keyed on the leader
/// session so a same-named team in another project is never consulted.
fn member_status(
    app: &App,
    leader_session_id: &str,
    team_name: &str,
    agent_id: &str,
) -> Option<MemberStatus> {
    app.sidebar
        .leaders
        .iter()
        .filter(|l| l.session_id == leader_session_id && l.team_name == team_name)
        .flat_map(|l| l.teammates.iter())
        .find(|m| m.agent_id == agent_id)
        .map(|m| m.status)
        .or_else(|| focused_member(app, leader_session_id, team_name, agent_id).map(|m| m.status))
}

/// Whether member `agent_id` of the team led by `leader_session_id` has a
/// session.
fn member_started(app: &App, leader_session_id: &str, team_name: &str, agent_id: &str) -> bool {
    app.sidebar
        .leaders
        .iter()
        .filter(|l| l.session_id == leader_session_id && l.team_name == team_name)
        .flat_map(|l| l.teammates.iter())
        .find(|m| m.agent_id == agent_id)
        .map_or_else(
            || {
                focused_member(app, leader_session_id, team_name, agent_id)
                    .and_then(|m| m.session_id)
                    .is_some()
            },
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
            leader_session_id,
            team_name,
            agent_id,
        } => match member_status(app, leader_session_id, team_name, agent_id) {
            Some(status) => member_toggle(
                status,
                member_started(app, leader_session_id, team_name, agent_id),
            ),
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
            leader_session_id,
            team_name,
            agent_id,
        } => app
            .sidebar
            .leaders
            .iter()
            .filter(|l| &l.session_id == leader_session_id && &l.team_name == team_name)
            .flat_map(|l| l.teammates.iter())
            .find(|m| &m.agent_id == agent_id)
            .map(|m| m.name.clone())
            .or_else(|| focused_member(app, leader_session_id, team_name, agent_id).map(|m| m.name))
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
    app.status = crate::status_text::agent_action_failed(message);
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
                app.dispatch_suspend_teammate_in(team_name, session_id, &agent_id);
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
                app.dispatch_resume_teammate_in(team_name, session_id, &agent_id);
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
                leader_session_id,
                team_name,
                agent_id,
            },
        ) => app.dispatch_suspend_teammate_in(team_name, leader_session_id, agent_id),
        (
            AgentVerb::Run,
            AgentTarget::Teammate {
                leader_session_id,
                team_name,
                agent_id,
            },
        ) => app.dispatch_resume_teammate_in(team_name, leader_session_id, agent_id),
        (
            AgentVerb::Delete,
            AgentTarget::Teammate {
                leader_session_id,
                team_name,
                agent_id,
            },
        ) => {
            // Resolve this row's own team by its leader's session: a
            // same-named team in another project has its own manager and
            // directory and must be left alone. With this leader's manager
            // bound its directory is used; otherwise (after a restart) the
            // directory is found next to the leader's session and the roster
            // is edited on disk.
            let team_dir = app
                .session_processor
                .team_managers
                .get(team_name)
                .filter(|m| &m.lead_session_id == leader_session_id)
                .map(|m| m.team_dir.clone())
                .or_else(|| leader_team_dir(app, leader_session_id, team_name).ok());
            app.dispatch_remove_teammate(team_name, agent_id, team_dir);
            app.sidebar
                .dismissed_teammates
                .insert((leader_session_id.clone(), agent_id.clone()));
            for leader in &mut app.sidebar.leaders {
                if &leader.session_id == leader_session_id {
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
        app.status = crate::status_text::HALTING.to_string();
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
        // Only views of this leader's own team folder are reset, and the
        // manager is left to the check below: a same-named team in another
        // project keeps both. Without a folder nothing is deleted on disk,
        // so nothing is forgotten either.
        if let Some(dir) = team_dir.as_deref() {
            app.forget_team_in_views(team_name, Some(dir));
        }
    }
    // Only this leader's own manager is shut down and dropped: a manager of
    // a same-named team in another project is left alone.
    let manager = app
        .session_processor
        .team_managers
        .get(team_name)
        .filter(|m| m.lead_session_id == session_id);
    let stop_jobs = app.detach_swarm_autocomplete(team_name, team_dir.as_deref());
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

/// Approves or rejects the plan teammate `agent_id` of the team led by
/// `leader_session_id` is waiting on (the `/team approve` / `/team reject`
/// verdict). A rejection carries a fixed note asking the teammate to revise
/// and resubmit.
///
/// # Arguments
///
/// * `app` - the application.
/// * `leader_session_id` - the session of the team's leader (the team's
///   identity; a team name is unique only per project).
/// * `team_name` - the teammate's team.
/// * `agent_id` - the teammate.
/// * `approve` - approve (`true`) or reject.
pub fn answer_plan(
    app: &mut App,
    leader_session_id: &str,
    team_name: &str,
    agent_id: &str,
    approve: bool,
) {
    if member_status(app, leader_session_id, team_name, agent_id) != Some(MemberStatus::PlanPending)
    {
        error(app, "that teammate has no plan waiting for approval");
        return;
    }
    let feedback = if approve {
        "Plan approved."
    } else {
        "Plan rejected from the Sessions pane: revise it and resubmit with team_submit_plan."
    };
    match app.submit_plan_verdict_in(team_name, leader_session_id, agent_id, approve, feedback) {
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

/// The number of steps session `session_id` has made, or `None` for none.
fn steps(app: &App, session_id: &str) -> Option<u64> {
    let steps = app.event_bus.current_tool_calls(session_id);
    (steps > 0).then_some(steps)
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

/// A run's execution contract in words, for a `Contract` fact's value.
fn contract_words(detached: bool, background: bool) -> &'static str {
    if detached {
        "detached (fire and forget)"
    } else if background {
        "background (bg)"
    } else {
        "foreground (fg)"
    }
}

/// The state line of a row its session is waiting on the user for: a
/// permission request or a question is pending. It outranks every status the
/// row would otherwise report, because the run cannot go on without an
/// answer.
pub const WAITING_FOR_YOU: &str = "waiting for you";

/// How a row's state line reads, so the window can colour it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TipTone {
    /// Working right now: the cyan of the row's turning indicator.
    Active,
    /// Blocked on the user: the warning colour of the row's `!`.
    Waiting,
    /// Stopped or failed, and needing attention.
    Alert,
    /// Resting: idle, paused, finished or cancelled.
    Resting,
}

/// One labelled fact in a row's tooltip, e.g. `Backend: Docker container`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TipField {
    /// The fact's label, e.g. `Backend`.
    pub label: &'static str,
    /// Its value, e.g. `Docker container`.
    pub value: String,
}

impl TipField {
    /// A fact of `label` and `value`.
    ///
    /// # Arguments
    ///
    /// * `label` - the fact's label.
    /// * `value` - what it says.
    #[must_use]
    pub fn new(label: &'static str, value: impl Into<String>) -> Self {
        Self {
            label,
            value: value.into(),
        }
    }
}

/// A row's status tooltip: what the row is, what it is doing now, and the
/// facts that apply to it.
///
/// It is one line of state rather than three. A row used to say its status,
/// its activity and its attention separately, so a working session read
/// `Status: running`, `Activity: Active` and `Running`; the state line says
/// what those three were trying to say once, and a fact that only repeats
/// the heading (an agent type equal to the name in it) is left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowTip {
    /// What the row is, e.g. `Session Write the parser` or `Sub-agent
    /// explore`.
    pub heading: String,
    /// What it is doing now, in a word or two: `running`, `waiting for you`.
    pub state: String,
    /// How the state line is coloured.
    pub tone: TipTone,
    /// The facts that apply to it, in reading order.
    pub fields: Vec<TipField>,
    /// What can be done with it, when that is worth saying: `Open to watch it
    /// and message it`.
    pub hint: Option<String>,
}

impl RowTip {
    /// A tip of `heading`, doing `state`.
    #[must_use]
    fn new(heading: impl Into<String>, state: impl Into<String>, tone: TipTone) -> Self {
        Self {
            heading: heading.into(),
            state: state.into(),
            tone,
            fields: Vec::new(),
            hint: None,
        }
    }

    /// The tip as plain lines - the heading, `Status: <state>`, `label:
    /// value` for each fact, then the hint - as the request popup's head and
    /// the row's accessible description read it.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::with_capacity(self.fields.len() + 3);
        lines.push(self.heading.clone());
        lines.push(format!("Status: {}", self.state));
        lines.extend(
            self.fields
                .iter()
                .map(|field| format!("{}: {}", field.label, field.value)),
        );
        if let Some(hint) = self.hint.as_deref() {
            lines.push(hint.to_string());
        }
        lines
    }
}

/// The status tooltip of `row`: what it is, what it is doing now and the
/// facts that apply to it. Fields that do not apply are left out, and a fact
/// that only repeats the heading is not stated twice. Rows that are not
/// agent rows have none.
///
/// # Arguments
///
/// * `app` - for the live task, team and view state.
/// * `row` - a row from [`build_rows`].
///
/// # Returns
///
/// The tip, or `None` for a row with no tooltip.
#[must_use]
pub fn tip(app: &App, row: &SidebarRow) -> Option<RowTip> {
    let mut tip = match row {
        SidebarRow::Session { id, title, .. } => session_tip(app, id, title),
        SidebarRow::SubAgent { task_id, id, .. } => subagent_tip(app, task_id, id),
        SidebarRow::FinishedSubAgent { task_id, .. } => finished_tip(app, task_id),
        SidebarRow::TeamLeader {
            session_id,
            team_name,
            state,
            suspended,
            ..
        } => leader_tip(app, session_id, team_name, *state, *suspended),
        SidebarRow::Teammate {
            leader_session_id,
            team_name,
            agent_id,
            name,
            status,
            waiting_for,
            session_id,
            ..
        } => teammate_tip(
            app,
            leader_session_id,
            team_name,
            agent_id,
            name,
            *status,
            waiting_for,
            session_id.is_none(),
        ),
        SidebarRow::ShellTask { task_id, .. } => shell_tip(app, task_id),
        SidebarRow::NewSession
        | SidebarRow::Spacer
        | SidebarRow::Search
        | SidebarRow::Header { .. } => return None,
    };
    // A row whose session waits on the user says so, whatever its own status
    // would otherwise report. A leader or a teammate parks its loop on the
    // permission request or the question exactly as a session does, so it is
    // no longer `running` / `working` - the pane marks all of them with `!`
    // ([`awaits_user`]), and the state line has to agree with that mark
    // rather than being decided again, kind by kind.
    if awaits_user(app, row) {
        tip.state = WAITING_FOR_YOU.to_string();
        tip.tone = TipTone::Waiting;
    }
    Some(tip)
}

/// The plain lines of [`tip`], for a surface that draws text rather than the
/// window's tooltip card.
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
    tip(app, row).map(|tip| tip.lines()).unwrap_or_default()
}

/// What session `id` is doing now, and how its state line reads. Waiting on
/// the user outranks working, which outranks a halted or failed run, which
/// outranks an unread background finish; a session that is none of those is
/// idle.
///
/// An unread finish is read from the live view as well as from the cached
/// sidebar set: `handle_background_event` sets `SessionView::unread` when a
/// background turn finishes, and `attention_of` - which decides the row's
/// attention dot - reads that flag independently of the set. Reading only the
/// set could therefore call a row idle in the same frame its dot says unread.
fn session_state(app: &App, id: &str, view: Option<&SessionView>) -> (&'static str, TipTone) {
    if pending_for(app, id) {
        return (WAITING_FOR_YOU, TipTone::Waiting);
    }
    if view.is_some_and(|view| view.is_processing) {
        return ("running", TipTone::Active);
    }
    if view.is_some_and(|view| view.agent_halted) {
        return ("paused (halted; Run resumes it)", TipTone::Resting);
    }
    if view.is_some_and(|view| view.errored) {
        return ("failed", TipTone::Alert);
    }
    if app.sidebar.unread.contains(id) || view.is_some_and(|view| view.unread) {
        return ("unread", TipTone::Resting);
    }
    ("idle", TipTone::Resting)
}

/// A principal session's tip: its title, what it is doing, then its agent,
/// model and step count.
fn session_tip(app: &App, id: &str, title: &str) -> RowTip {
    let view = view_of(app, id);
    let (state, tone) = session_state(app, id, view);
    let mut tip = RowTip::new(format!("Session {title}"), state, tone);
    if let Some(view) = view {
        tip.fields.push(TipField::new("Agent", &view.agent_name));
        if app.session.session_id.as_deref() == Some(id)
            && let Some(model) = app.active_model_ref_string()
        {
            tip.fields.push(TipField::new("Model", model));
        }
    }
    if let Some(steps) = steps(app, id) {
        tip.fields.push(TipField::new("Steps", steps.to_string()));
    }
    tip
}

/// A running sub-agent's tip: its agent's name, what it is doing, then the
/// facts the Agents pane's columns showed.
///
/// A sub-agent waiting on the user is reported by [`tip`], which overrules the
/// task status for every row kind at once, so this reads no pending queue of
/// its own.
fn subagent_tip(app: &App, task_id: &str, session_id: &str) -> RowTip {
    let Some(task) = app.active_tasks.iter().find(|t| t.id == task_id) else {
        return RowTip::new("Sub-agent", "running", TipTone::Active);
    };
    let (state, tone) = match task.status {
        TaskStatus::Running => ("running", TipTone::Active),
        TaskStatus::Suspended => ("paused", TipTone::Resting),
        TaskStatus::Terminating => ("stopping", TipTone::Resting),
        TaskStatus::Failed => ("failed", TipTone::Alert),
        TaskStatus::TimedOut => ("timed out", TipTone::Alert),
        TaskStatus::Cancelled => ("cancelled", TipTone::Resting),
        TaskStatus::Completed => ("done", TipTone::Resting),
    };
    let mut tip = RowTip::new(format!("Sub-agent {}", task.agent_name), state, tone);
    // `Sub-agent explore` already names the agent type, so it is not
    // repeated as a fact.
    if app
        .custom_agent_defs
        .iter()
        .any(|def| def.agent_info.name == task.agent_name)
    {
        tip.fields
            .push(TipField::new("Defined in", "your agents folder"));
    }
    if app
        .session
        .team_members
        .iter()
        .any(|m| m.session_id.as_deref() == Some(session_id))
    {
        tip.fields
            .push(TipField::new("Runs", "a teammate's session"));
    }
    if task.waiter_count > 0 {
        tip.fields
            .push(TipField::new("Waiters", task.waiter_count.to_string()));
    }
    if let Some(model) = task.model.as_deref() {
        tip.fields.push(TipField::new("Model", model));
    }
    tip.fields.push(TipField::new(
        "Contract",
        contract_words(task.detached, task.background),
    ));
    tip.fields
        .push(TipField::new("Elapsed", elapsed(task.created_at)));
    if let Some(steps) = steps(app, session_id) {
        tip.fields.push(TipField::new("Steps", steps.to_string()));
    }
    tip.fields.push(TipField::new(
        "Task",
        task.task_prompt.lines().next().unwrap_or_default(),
    ));
    tip
}

/// A finished sub-agent's tip.
fn finished_tip(app: &App, task_id: &str) -> RowTip {
    let Some(done) = app.agents_history.iter().find(|t| t.id == task_id) else {
        return RowTip::new("Finished sub-agent", "finished", TipTone::Resting);
    };
    let tone = if matches!(done.status, TaskStatus::Failed | TaskStatus::TimedOut) {
        TipTone::Alert
    } else {
        TipTone::Resting
    };
    let mut tip = RowTip::new(
        format!("Sub-agent {}", done.agent_name),
        task_status_words(&done.status),
        tone,
    );
    if let Some(model) = done.model.as_deref() {
        tip.fields.push(TipField::new("Model", model));
    }
    tip.fields.push(TipField::new(
        "Contract",
        contract_words(done.detached, done.background),
    ));
    tip.fields.push(TipField::new(
        "Ran for",
        format_duration_compact(i64::try_from(done.duration_secs()).unwrap_or(i64::MAX)),
    ));
    if let Some(note) = done.durable_copy_absence() {
        tip.fields.push(TipField::new("Report", note));
    }
    tip.hint = Some("Open to read its output".to_string());
    tip
}

/// A leader's tip.
fn leader_tip(
    app: &App,
    session_id: &str,
    team_name: &str,
    state: LeaderState,
    suspended: bool,
) -> RowTip {
    let leader = leader_of(app, session_id);
    let (word, tone) = match (state, suspended) {
        (LeaderState::Running, true) => ("paused", TipTone::Resting),
        (LeaderState::Running, false) => ("running", TipTone::Active),
        (LeaderState::Crashed, _) => ("stopped, team still active", TipTone::Alert),
        (LeaderState::Done, _) => ("done", TipTone::Resting),
    };
    let mut tip = RowTip::new(leader_label(team_name), word, tone);
    if let Some(agent) = leader.and_then(|l| l.agent_name.as_deref()) {
        tip.fields.push(TipField::new("Agent", agent));
    }
    if let Some(leader) = leader.filter(|l| l.team_active) {
        tip.fields.push(TipField::new(
            "Teammates",
            leader.teammates.len().to_string(),
        ));
    }
    if let Some(task) = task_of(app, session_id) {
        tip.fields
            .push(TipField::new("Elapsed", elapsed(task.created_at)));
    }
    if let Some(steps) = steps(app, session_id) {
        tip.fields.push(TipField::new("Steps", steps.to_string()));
    }
    tip.hint = Some("Open to watch it and message it".to_string());
    tip
}

/// A teammate's tip.
fn teammate_tip(
    app: &App,
    leader_session_id: &str,
    team_name: &str,
    agent_id: &str,
    name: &str,
    status: MemberStatus,
    waiting_for: &[String],
    unstarted: bool,
) -> RowTip {
    let mate = app
        .sidebar
        .leaders
        .iter()
        .filter(|l| l.session_id == leader_session_id && l.team_name == team_name)
        .flat_map(|l| l.teammates.iter())
        .find(|m| m.agent_id == agent_id);
    let mut tip = RowTip::new(
        format!("Teammate {name}"),
        status.display_label(),
        teammate_tone(status),
    );
    if let Some(mate) = mate {
        tip.fields.push(TipField::new("Agent", &mate.agent_type));
    }
    if status == MemberStatus::Blocked {
        tip.fields.push(TipField::new(
            "Blocked",
            "waiting for the subtasks it depends on to finish",
        ));
    }
    if !waiting_for.is_empty() {
        tip.fields
            .push(TipField::new("Waiting for", waiting_for.join(", ")));
    }
    if status == MemberStatus::PlanPending {
        tip.fields.push(TipField::new(
            "Plan",
            "awaiting approval (right-click to approve or reject)",
        ));
    }
    if let Some(mate) = mate {
        tip.fields.push(TipField::new(
            "Model",
            mate.model.as_deref().unwrap_or("(inherited)"),
        ));
        tip.fields
            .push(TipField::new("Elapsed", elapsed(mate.created_at)));
        if let Some(sid) = mate.session_id.as_deref()
            && let Some(steps) = steps(app, sid)
        {
            tip.fields.push(TipField::new("Steps", steps.to_string()));
        }
        tip.fields.push(TipField::new(
            "Tasks",
            format!("{} claimed, {} done", mate.claimed, mate.done),
        ));
    }
    if let Some((sent, received)) = app
        .session
        .team_message_counts
        .get(&(team_name.to_string(), agent_id.to_string()))
    {
        tip.fields.push(TipField::new(
            "Messages",
            format!("{sent} sent, {received} received"),
        ));
    }
    tip.hint = Some(if unstarted {
        "Not started yet, so it cannot be opened; it starts when it is unblocked".to_string()
    } else {
        "Open to watch it and message it".to_string()
    });
    tip
}

/// How a teammate in `status` reads on its state line: the tone, with the
/// word taken from [`MemberStatus::display_label`], which FR-033 makes the
/// single mapping from a status to the words for it.
fn teammate_tone(status: MemberStatus) -> TipTone {
    match status {
        MemberStatus::Working => TipTone::Active,
        MemberStatus::PlanPending | MemberStatus::Blocked => TipTone::Waiting,
        MemberStatus::Failed => TipTone::Alert,
        MemberStatus::Spawning
        | MemberStatus::Idle
        | MemberStatus::Suspended
        | MemberStatus::ShuttingDown
        | MemberStatus::Stopped => TipTone::Resting,
    }
}

/// A background shell task's tip: its command heads it, so it is never
/// mistaken for an agent.
fn shell_tip(app: &App, task_id: &str) -> RowTip {
    let Some(task) = app.bg_tasks.iter().find(|t| t.id == task_id) else {
        return RowTip::new("Background shell task", "running", TipTone::Active);
    };
    let (state, tone) = match task.status.as_str() {
        "running" => ("running", TipTone::Active),
        "failed" => ("failed", TipTone::Alert),
        "cancelled" => ("cancelled", TipTone::Resting),
        _ => ("done", TipTone::Resting),
    };
    let mut tip = RowTip::new(
        format!(
            "Background shell task: {}",
            task.command.lines().next().unwrap_or_default()
        ),
        state,
        tone,
    );
    let end = task.completed_at.unwrap_or_else(chrono::Utc::now);
    tip.fields.push(TipField::new(
        "Elapsed",
        format_duration_compact((end - task.created_at).num_seconds()),
    ));
    if let Some(code) = task.exit_code {
        tip.fields
            .push(TipField::new("Exit code", code.to_string()));
    }
    tip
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
    pending_kind(app, id).is_some()
}

/// What a session waits on the user for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PendingKind {
    /// A permission request.
    Permission,
    /// A question.
    Question,
    /// A plan awaiting review.
    Plan,
}

/// What session `id` waits on the user for, read as [`pending_for`] describes;
/// the first of [`PendingKind`]'s order when it waits for several.
pub(crate) fn pending_kind(app: &App, id: &str) -> Option<PendingKind> {
    let any =
        |test: &dyn Fn(&SessionView) -> bool| test(&app.session) || app.background.iter().any(test);
    if any(&|view| view.permission_queue.iter().any(|r| r.session_id == id)) {
        Some(PendingKind::Permission)
    } else if any(&|view| view.questions.iter().any(|q| q.request.session_id == id)) {
        Some(PendingKind::Question)
    } else if any(&|view| {
        // A plan awaiting review is answered in the transcript of the
        // session that produced it, so that session is the one blocked on
        // the user - focused or parked in the background.
        view.plan_approval_pending.is_some() && view.session_id.as_deref() == Some(id)
    }) {
        Some(PendingKind::Plan)
    } else {
        None
    }
}

/// Whether the agent of `row` is waiting on the user right now: its session
/// has a permission request, a question or a plan awaiting review, or a workflow run
/// that it started waits for an approval or for answers. The
/// Sessions pane marks such a row with an exclamation mark beside its activity
/// indicator, so a session blocked on the user is told apart from one that is
/// simply idle.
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
        SidebarRow::Session { id, .. } => pending_for(app, id) || has_waiting_run(app, id),
        SidebarRow::SubAgent { id, .. } => pending_for(app, id),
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

/// The accessible name of a row's activity indicator.
#[must_use]
pub const fn activity_label(active: bool) -> &'static str {
    if active { "Active" } else { "Idle" }
}
