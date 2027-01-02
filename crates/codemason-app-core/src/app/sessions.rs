//! Multi-session core: switching, background routing and `/session`
//! (spec MULTISESSION, milestones M3, M4 and M6).
//!
//! The focused session is always `App::session`; every other open session is
//! parked in `App::background`. Event handlers and session-scoped polls were
//! written against `self.session`, so work for a background session reuses
//! them unchanged: the background view is swapped into `self.session`, the
//! handler runs, and the views are swapped back (`session_windows.rs`). The
//! swap moves the views, and the main window's app-level state (the status
//! line, the open menus, `cwd_path`) is put back after it, so background work
//! never changes what the user is reading.
//!
//! Global UI (dialogs, panels, the status bar) only ever reads `self.session`,
//! so a permission request from a background session queues on that session
//! and cannot open a dialog over the focused one (FR-06).
//!
//! Each session works in its own directory (M6): focusing a session makes its
//! directory the TUI's `cwd_path`, which every project-scoped command reads.

use std::path::{Path, PathBuf};

use codemason_agent::backend::hosted::janitor::wake_janitor;
use codemason_agent::event::Event;
use codemason_agent::message::{Message, Role};
use codemason_agent::project::worktree::{delete_branch, remove_worktree};

use super::command_place::MainOutcome;
use super::helpers::short_session_id;
use super::project_services::root_of;
use super::session_ops::recover_poisoned;
use super::session_view::{Attention, SessionView, TurnError};
use super::session_windows::Selection;
use super::state::App;
use super::workflow_tab::TranscriptRequest;

/// Agent a leader whose task was never seen (after a restart) resumes as.
const DEFAULT_LEADER_AGENT: &str = "team-leader";

/// The refusal a reset gives a session with work still in flight. It names the
/// work rather than saying only "running", because a reset can now be refused
/// while nothing looks like it is running (a compaction or a dispatched turn
/// that has not started yet), and the reader needs to know what to wait for.
fn reset_busy_message() -> String {
    crate::status_text::SESSION_RESET_BUSY.to_string()
}

/// Whether `status` is a turn's progress line - the text
/// [`App::refresh_progress_status`] may replace when the focus moves.
///
/// The forms are the ones the turn machinery writes: `ready`, the tool a
/// session is running (`running: <tool>`), a working marker
/// ([`crate::status::StatusCategory::Working`], which prefixes the running
/// icon), a compaction phase, and the halted prompt. Anything else - an empty
/// line, a `[warn]`, an `[error]`, a command's notice - was written by some
/// other action and is not the focus change's to clear.
fn is_progress_status(status: &str) -> bool {
    let status = status.trim();
    status.eq_ignore_ascii_case(crate::status_text::READY)
        || status.starts_with("running: ")
        || status.starts_with(crate::status::ICON_RUNNING.trim())
        || status.starts_with("compacting")
        || status == crate::status_text::HALTED
}

/// Work still in flight in a session tree, as a delete has to name it.
///
/// A refused delete is only actionable if it says *what* is still there and
/// *how to end it*, so the guard answers with this value rather than a bare
/// string: the delete renders [`TreeBusy::reason`] and [`TreeBusy::help`] in
/// its dialog, while archiving a session and removing a project ask the same
/// question of the same work and keep the wording they have always used
/// ([`TreeBusy::generic`]).
///
/// Naming the work matters most for a session whose only run was parked as
/// `suspended` days ago: "that session is running" is not true of it, and a
/// refusal nobody can act on reads exactly like nothing having happened.
#[derive(Debug, Clone)]
enum TreeBusy {
    /// A turn of the session is still running.
    Turn,
    /// The session is compacting its history: a manual compaction, an
    /// automatic one, or a `/compress` run.
    Compacting,
    /// A message the session queued is parked behind its compaction.
    SendQueued,
    /// The run `task` of the session is still in `status`.
    Run {
        /// The task, as the Agents pane and `/cancel` name it.
        task: String,
        /// The state it is still in.
        status: codemason_agent::task::TaskStatus,
    },
    /// A sub-agent or teammate session of the tree still works.
    Child {
        /// The sub-session that was seen running, when a view of it is the
        /// reason.
        session: Option<String>,
        /// The run inside the tree that is still live, when that is the
        /// reason.
        run: Option<(String, codemason_agent::task::TaskStatus)>,
    },
    /// A view of the session has a turn that was dispatched and has not started
    /// yet (`cancel_flag` is set, `is_processing` has not moved), so there is no
    /// other work to name.
    Dispatching,
}

impl TreeBusy {
    /// What is still working, in the words the delete dialog shows.
    #[must_use]
    fn reason(&self) -> String {
        match self {
            Self::Turn => crate::status_text::DELETE_TURN_BUSY.to_string(),
            Self::Compacting => crate::status_text::DELETE_COMPACTING.to_string(),
            Self::SendQueued => crate::status_text::DELETE_SEND_QUEUED.to_string(),
            Self::Run { task, status } => crate::status_text::delete_run_busy(
                &codemason_agent::task::display_task_id(task),
                status.as_str(),
            ),
            Self::Child { run, session } => match (run, session) {
                (Some((task, status)), _) => crate::status_text::delete_run_busy(
                    &codemason_agent::task::display_task_id(task),
                    status.as_str(),
                ),
                (None, Some(session)) => {
                    crate::status_text::delete_child_busy(&short_session_id(session))
                }
                (None, None) => crate::status_text::SESSION_AGENT_BUSY.to_string(),
            },
            Self::Dispatching => crate::status_text::DELETE_DISPATCHING.to_string(),
        }
    }

    /// What the reader can do to make the delete possible.
    #[must_use]
    fn help(&self) -> String {
        match self {
            Self::Turn => crate::status_text::DELETE_TURN_BUSY_HELP.to_string(),
            Self::Compacting => crate::status_text::DELETE_COMPACTING_HELP.to_string(),
            Self::SendQueued => crate::status_text::DELETE_SEND_QUEUED_HELP.to_string(),
            Self::Run { .. } => crate::status_text::DELETE_RUN_BUSY_HELP.to_string(),
            // The two halves of `Child` take different actions. A run is ended
            // by cancelling its task or by its own row's trash control; a turn
            // belongs to the sub-session's view, so it is stopped by opening
            // that session and pressing Esc. Telling the reader to cancel a
            // task that does not exist would send them somewhere that cannot
            // stop what is holding the delete.
            Self::Child { run: Some(_), .. } => {
                crate::status_text::DELETE_RUN_BUSY_HELP.to_string()
            }
            Self::Child {
                run: None,
                session: Some(_),
            } => crate::status_text::DELETE_CHILD_TURN_HELP.to_string(),
            Self::Child {
                run: None,
                session: None,
            } => crate::status_text::DELETE_CHILD_BUSY_HELP.to_string(),
            Self::Dispatching => crate::status_text::DELETE_TURN_BUSY_HELP.to_string(),
        }
    }

    /// The wording archiving a session and removing a project have always
    /// used, which says only that the tree is busy.
    #[must_use]
    fn generic(self) -> String {
        match self {
            Self::Child { .. } => crate::status_text::SESSION_AGENT_BUSY.to_string(),
            Self::Turn
            | Self::Dispatching
            | Self::Compacting
            | Self::SendQueued
            | Self::Run { .. } => crate::status_text::OTHER_SESSION_BUSY.to_string(),
        }
    }
}

/// A team agent a prompt can be typed to.
enum TeamAgent {
    /// A team leader, running as `agent_name`.
    Leader {
        /// The leader's agent.
        agent_name: String,
    },
    /// A teammate of `team_name`.
    Teammate {
        /// The session that leads the teammate's team.
        lead: String,
        /// The teammate's team.
        team_name: String,
        /// The teammate's agent id within the team.
        agent_id: String,
        /// The teammate's name.
        name: String,
    },
    /// A teammate session whose team is no longer listed (cleaned up).
    EndedTeammate,
}

/// How a detached resume of a finished team leader ended.
#[derive(Debug)]
pub(super) struct LeaderResumeOutcome {
    /// The leader's session.
    session_id: String,
    /// The agent it was resumed as.
    agent_name: String,
    /// The prompt the turn was started with.
    text: String,
    /// `Err` with the reason when the turn could not be started.
    result: Result<(), String>,
}

/// Pushes its outcome into the shared list when dropped, so a resume task
/// that panics or is cancelled still releases its session.
struct ResumeGuard {
    /// Where outcomes are drained from by `App::poll_leader_resumes`.
    outcomes: std::sync::Arc<std::sync::Mutex<Vec<LeaderResumeOutcome>>>,
    /// The outcome so far; an `Err` until the launch returns.
    outcome: Option<LeaderResumeOutcome>,
}

impl Drop for ResumeGuard {
    fn drop(&mut self) {
        if let Some(outcome) = self.outcome.take() {
            self.outcomes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(outcome);
        }
    }
}

/// Whether `error` is the registry's "no running task in that session".
fn is_task_not_found(error: &anyhow::Error) -> bool {
    codemason_agent::tool::param_schema::reason_in(&error.to_string())
        == Some(codemason_agent::tool::new_agent::REASON_TASK_NOT_FOUND)
}

/// Settings key holding the open session ids, focused first, then the
/// background sessions most recently focused first (FR-13).
const OPEN_SESSIONS_KEY: &str = "tui.sessions.open";

/// Most sessions reopened at startup; each one holds its transcript in
/// memory (NFR-02).
const MAX_RESTORED_SESSIONS: usize = 8;

/// Body of `/session help`.
pub(super) const SESSION_HELP: &str = "## /session - Multiple sessions\n\n\
| Subcommand | Description |\n|---|---|\n\
| `/session` or `/session list` | List open sessions and what each needs |\n\
| `/session new [path]` | Start a new session in `path` (default: this project); \
the current one keeps running |\n\
| `/session new --project <name>` | Start a new session in a named project |\n\
| `/session new --branch <branch>` | Start a new session in its own git worktree at \
`branch` (combine with `--project` or a path) |\n\
| `/session switch <id-or-title>` | Focus a session by id, id prefix/suffix or title prefix |\n\
| `/session close` | Close the focused session (it stays in storage) |\n\
| `/session list --all` | List stored sessions grouped by project |\n\
| `/session list --archived` | List archived sessions |\n\
| `/session rename <title>` | Rename the focused session |\n\
| `/session pin` | Pin or unpin the focused session |\n\
| `/session archive` | Archive and close the focused session |\n\
| `/session unarchive <id-or-title>` | Restore an archived session to the list |\n\
| `/session unread [id-or-title]` | Mark a session unread, or read again |\n\
| `/session fork [id-or-title]` | Copy a session's transcript into a new session |\n\
| `/session reset [id-or-title]` | Remove a session's whole transcript (asks first); the session stays, unused |\n\
| `/session delete <id-or-title>` | Permanently delete a session (asks first) |\n\
| `/session section` | List sidebar sections |\n\
| `/session section <name>` / `--none` | Move the focused session to a section, or back to its project |\n\
| `/session section new <name>` | Create a section and move the focused session to it |\n\
| `/session section rename <name>` | Rename the focused session's section |\n\
| `/session section delete [name]` | Delete a section (default: the focused session's); its sessions go back to their projects |\n\
| `/session help` | Show this help |\n\n\
A `path` must be inside the launch directory or a `dirs.allowed_roots` entry.";

impl App {
    /// Index of the background session that owns events for `session_id`.
    ///
    /// A background session owns its own events, the events of sub-agents it
    /// spawned (`TaskEntry::parent_session_id`) and those of teammates in the
    /// team it leads.
    ///
    /// # Arguments
    ///
    /// * `session_id` - session id carried by an event.
    ///
    /// # Returns
    ///
    /// The owning background index, or `None` when the event belongs to the
    /// focused session or to no open session.
    pub(crate) fn background_owner(&self, session_id: &str) -> Option<usize> {
        // A focused sub-agent session shows its own events, even though its
        // parent is parked in the background.
        if self.session.session_id.as_deref() == Some(session_id) {
            return None;
        }
        if let Some(index) = self.background.position(session_id) {
            return Some(index);
        }
        if let Some(index) = self
            .subagent_open_ancestor(session_id)
            .and_then(|ancestor| self.background.position(&ancestor))
        {
            return Some(index);
        }
        self.background.iter().position(|view| {
            view.team_members
                .iter()
                .any(|member| member.session_id.as_deref() == Some(session_id))
        })
    }

    /// The open session a running sub-agent session `session_id` descends
    /// from: the focused session or a background one, found by walking from
    /// child to parent, so a nested sub-agent reaches it through its
    /// intermediate parents, even ones that have finished. The session of a
    /// workflow run or of one of its steps leads to the session showing the run.
    ///
    /// # Returns
    ///
    /// The ancestor's session id, or `None` when `session_id` is neither a
    /// running sub-agent session nor one of a workflow run, or its chain
    /// reaches no open session.
    pub(crate) fn subagent_open_ancestor(&self, session_id: &str) -> Option<String> {
        // Only a running sub-agent asks; its ancestors may have finished, so
        // the walk continues through `subagent_parents`, which keeps their
        // links after their tasks leave `active_tasks`.
        if !self.workflow_runs.contains_key(session_id)
            && !self.workflow_steps.contains_key(session_id)
        {
            self.active_subagent_task(session_id)?;
        }
        self.session_ancestry(session_id)
            .skip(1)
            .find(|id| self.is_open_session(id))
            .map(str::to_string)
    }

    /// `session_id` and the sessions above it, from child to parent, through
    /// sub-agents, workflow steps and workflow runs.
    pub(crate) fn session_ancestry<'a>(
        &'a self,
        session_id: &'a str,
    ) -> impl Iterator<Item = &'a str> {
        // Bounds the walk, so a parent cycle in a corrupt task list cannot spin.
        const MAX_DEPTH: usize = 16;
        std::iter::successors(Some(session_id), |current| {
            // The viewer of a run comes before the stored parent of its
            // session, which is always the session that started it.
            if let Some(run) = self.workflow_runs.get(*current) {
                return Some(self.workflow_viewer(current, &run.starter));
            }
            self.workflow_steps
                .get(*current)
                .map(|(run, _)| run)
                .or_else(|| self.subagent_parents.get(*current))
                .map(String::as_str)
                .or_else(|| {
                    self.active_subagent_task(current)
                        .map(|task| task.parent_session_id.as_str())
                })
        })
        .take(MAX_DEPTH + 1)
    }

    /// Whether `session_id` is the focused session or a background one.
    pub(crate) fn is_open_session(&self, session_id: &str) -> bool {
        self.is_current_session(session_id) || self.background.position(session_id).is_some()
    }

    /// The running sub-agent task whose child session is `session_id`.
    pub(crate) fn active_subagent_task(
        &self,
        session_id: &str,
    ) -> Option<&codemason_agent::task::TaskEntry> {
        self.active_tasks
            .iter()
            .find(|task| task.child_session_id == session_id)
    }

    /// Whether `session_id` is a sub-agent session whose task is no longer
    /// running (absent from [`App::active_tasks`]).
    pub(super) fn is_finished_subagent_session(&self, session_id: &str) -> bool {
        self.active_subagent_task(session_id).is_none()
            && matches!(
                self.storage.session_kind(session_id),
                Ok(Some(codemason_storage::SessionKind::Subagent))
            )
    }

    /// Queues `text` for the running sub-agent focused in `self.session`; the
    /// agent loop reads it at its next step. The message is shown in the
    /// transcript at once.
    ///
    /// # Returns
    ///
    /// `false` when the focused session is not a running sub-agent, so the
    /// caller starts a normal turn instead.
    pub(crate) fn send_to_focused_subagent(&mut self, text: &str) -> bool {
        let Some(sid) = self.session.session_id.clone() else {
            return false;
        };
        let Some(agent_name) = self
            .active_subagent_task(&sid)
            .map(|t| t.agent_name.clone())
        else {
            return false;
        };
        let Some(manager) = self.session_processor.agent_manager.get() else {
            return false;
        };
        if let Err(e) = manager.send_to_session(&sid, text) {
            // The task finished between the check above and the send: say
            // so instead of showing the registry's reason-coded error.
            self.status = if is_task_not_found(&e) {
                crate::status_text::agent_finished(&agent_name)
            } else {
                format!("[warn] {e}")
            };
            return true;
        }
        self.accept_agent_prompt(&sid, text, &agent_name);
        true
    }

    /// Shows `text` as sent to agent `name` in the focused session `sid`:
    /// the transcript gets it, the input is cleared and the status says the
    /// agent reads it at its next step.
    fn accept_agent_prompt(&mut self, sid: &str, text: &str, name: &str) {
        self.session.messages.push(Message::user_text(sid, text));
        self.add_to_history(text.to_string());
        self.session.input.clear();
        self.session.input_cursor = 0;
        self.status = format!("sent to {name}; it reads it at its next step");
    }

    /// The team agent whose session is `session_id`, from the Sessions
    /// pane's team rows; a teammate session no listed team has (its team
    /// has ended) is [`TeamAgent::EndedTeammate`].
    fn team_agent_of(&self, session_id: &str) -> Option<TeamAgent> {
        let listed = self.listed_team_agent(session_id);
        if listed.is_some() {
            return listed;
        }
        matches!(
            self.storage.session_kind(session_id),
            Ok(Some(codemason_storage::SessionKind::Teammate))
        )
        .then_some(TeamAgent::EndedTeammate)
    }

    /// The leader or teammate of a listed team whose session is
    /// `session_id`.
    fn listed_team_agent(&self, session_id: &str) -> Option<TeamAgent> {
        self.sidebar.leaders.iter().find_map(|leader| {
            if leader.session_id == session_id {
                return Some(TeamAgent::Leader {
                    agent_name: leader
                        .agent_name
                        .clone()
                        .unwrap_or_else(|| DEFAULT_LEADER_AGENT.to_string()),
                });
            }
            leader
                .teammates
                .iter()
                .find(|mate| mate.session_id.as_deref() == Some(session_id))
                .map(|mate| TeamAgent::Teammate {
                    lead: leader.session_id.clone(),
                    team_name: leader.team_name.clone(),
                    agent_id: mate.agent_id.clone(),
                    name: mate.name.clone(),
                })
        })
    }

    /// Whether `session_id` is a team leader's or teammate's session, so a
    /// prompt typed there goes to that agent and not to a new turn.
    pub(crate) fn is_team_agent_session(&self, session_id: &str) -> bool {
        self.team_agent_of(session_id).is_some()
    }

    /// Whether a resume turn for the leader session `session_id` is still
    /// starting (a further prompt to it is held until it has).
    #[must_use]
    pub fn leader_resume_in_flight(&self, session_id: &str) -> bool {
        self.leader_resumes.contains(session_id)
    }

    /// Sends `text` as a direct user turn to the team agent focused in
    /// `self.session` (team-leader-agent spec, section 6): a teammate gets
    /// it through its team's manager, a leader through its running task or,
    /// once finished, one more detached turn in its own session. A refusal
    /// is shown as an error and the prompt stays in the input.
    ///
    /// # Returns
    ///
    /// `false` when the focused session is not a team agent's, so the
    /// caller tries the other routes.
    pub(crate) fn send_to_focused_team_agent(&mut self, text: &str) -> bool {
        let Some(sid) = self.session.session_id.clone() else {
            return false;
        };
        let Some(agent) = self.team_agent_of(&sid) else {
            return false;
        };
        match agent {
            TeamAgent::Teammate {
                lead,
                team_name,
                agent_id,
                name,
            } => {
                // The manager bound for the name can be of another team, which
                // has a member with this agent id too.
                let managers = &self.session_processor.team_managers;
                let manager = managers
                    .get(&team_name)
                    .filter(|manager| manager.lead_session_id == lead);
                let sent = match manager {
                    Some(manager) => manager.send_user_turn(&agent_id, text),
                    None => Err(anyhow::anyhow!(
                        "team {team_name} is not running here; teammate {name} cannot be reached"
                    )),
                };
                match sent {
                    Ok(()) => self.accept_agent_prompt(&sid, text, &name),
                    Err(e) => self.status = crate::status_text::agent_prompt_failed(e),
                }
            }
            TeamAgent::Leader { agent_name } => self.send_to_leader(&sid, &agent_name, text),
            TeamAgent::EndedTeammate => {
                self.status = crate::status_text::TEAMMATE_TEAM_ENDED.to_string();
            }
        }
        true
    }

    /// Sends `text` to the leader in session `sid`: queued on its running
    /// task, or, when none runs, as one detached resume turn. Only one
    /// resume per session starts at a time.
    fn send_to_leader(&mut self, sid: &str, agent_name: &str, text: &str) {
        if self.leader_resumes.contains(sid) {
            self.status = crate::status_text::leader_still_starting(agent_name);
            return;
        }
        let Some(manager) = self.session_processor.agent_manager.get().cloned() else {
            self.status = "[error] sub-agents are not available in this session".to_string();
            return;
        };
        match manager.send_to_session(sid, text) {
            Ok(()) => self.accept_agent_prompt(sid, text, agent_name),
            Err(e) if is_task_not_found(&e) => {
                self.leader_resumes.insert(sid.to_string());
                self.status = format!("starting {agent_name} with your message");
                let outcomes = std::sync::Arc::clone(&self.leader_resume_outcomes);
                let (session_id, agent_name, text) =
                    (sid.to_string(), agent_name.to_string(), text.to_string());
                tokio::spawn(async move {
                    // Reports an outcome on every exit, a panic included,
                    // so the session is never left held.
                    let mut guard = ResumeGuard {
                        outcomes,
                        outcome: Some(LeaderResumeOutcome {
                            session_id,
                            agent_name,
                            text,
                            result: Err("the turn stopped before it started".to_string()),
                        }),
                    };
                    let Some(pending) = guard.outcome.as_mut() else {
                        return;
                    };
                    pending.result = manager
                        .resume_detached(&pending.session_id, &pending.agent_name, &pending.text)
                        .await
                        .map(|_| ())
                        .map_err(|e| e.to_string());
                });
            }
            Err(e) => self.status = crate::status_text::agent_prompt_failed(e),
        }
    }

    /// Applies the outcomes of finished leader resume launches: a started
    /// turn shows the prompt in the leader's transcript and clears it from
    /// the input; a refusal is shown as an error and leaves the input as is.
    pub(crate) fn poll_leader_resumes(&mut self) {
        let outcomes = std::mem::take(
            &mut *self
                .leader_resume_outcomes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        for outcome in outcomes {
            self.leader_resumes.remove(&outcome.session_id);
            let entered = self.enter_session(&outcome.session_id);
            match outcome.result {
                Ok(()) => {
                    let sid = outcome.session_id.as_str();
                    self.add_to_history(outcome.text.clone());
                    let message = Message::user_text(sid, &outcome.text);
                    if self.session.session_id.as_deref() == Some(sid) {
                        self.session.messages.push(message);
                        if self.session.input == outcome.text {
                            self.session.input.clear();
                            self.session.input_cursor = 0;
                        }
                    } else if let Some(view) = self
                        .background
                        .position(sid)
                        .and_then(|index| self.background.view_mut(index))
                    {
                        view.messages.push(message);
                    }
                    self.status = crate::status_text::sent_to(&outcome.agent_name);
                }
                Err(e) => self.status = crate::status_text::agent_prompt_failed(e),
            }
            if let Some(entered) = entered {
                self.leave_session(entered);
            }
        }
    }

    /// Swaps the focused view with the background view at `index`.
    ///
    /// Calling it twice with the same index restores the original layout.
    pub(super) fn swap_with_background(&mut self, index: usize) {
        if let Some(view) = self.background.view_mut(index) {
            std::mem::swap(&mut self.session, view);
        }
    }

    /// Routes one bus event to the session that owns it.
    ///
    /// Events for a background session are applied to that session's view;
    /// everything else goes to the focused-session handler as before.
    ///
    /// # Arguments
    ///
    /// * `event` - the event received from the bus.
    pub async fn handle_event(&mut self, event: Event) {
        // About no session in particular: every request that waits is answered.
        if matches!(event, Event::WorkflowDeskCalled { .. }) {
            self.answer_workflow_desk();
            return;
        }
        // Auto-fix wake-ups go to the bound session, opening it if needed.
        if let Event::AutofixTrigger {
            session_id,
            kind,
            summary,
            prompt,
            request,
        } = &event
        {
            self.handle_autofix_trigger(session_id, kind, summary, prompt, request);
            return;
        }
        // The end of a loop stays on the session map, whether or not its
        // session is open; the handler below tells the session itself.
        if let Event::LoopTerminated {
            session_id,
            status,
            iterations,
            verification,
            reason,
        } = &event
        {
            let end = crate::session_map::LoopEnd {
                status: status.clone(),
                verification: verification.clone(),
                reason: reason.clone(),
            };
            self.end_loop(session_id, *iterations, end);
        }
        if let Event::LoopPaused {
            session_id, reason, ..
        } = &event
        {
            self.note_loop_change(session_id, format!("Loop paused: {reason}"));
        }
        if let Event::LoopResumed { session_id, .. } = &event {
            self.note_loop_change(session_id, "Loop resumed".to_string());
        }
        // `/cost` needs the requests of a turn also when its session is opened
        // after they ended.
        if let Event::RequestCosted {
            session_id,
            run_id,
            cost,
        } = &event
        {
            let storage = &self.storage;
            let is_stored = |run_id: &str| {
                storage.has_run_cost(run_id).unwrap_or_else(|error| {
                    tracing::warn!(%error, "could not see whether a turn is stored");
                    false
                })
            };
            self.unstored_costs
                .record(session_id, run_id, cost, is_stored);
            return;
        }
        // Team and sub-agent lifecycle changes the Sessions pane's team rows.
        if matches!(
            event,
            Event::SubagentStart { .. }
                | Event::SubagentComplete { .. }
                | Event::SubagentKilled { .. }
                | Event::SubagentCancelled { .. }
                | Event::TeammateSpawned { .. }
                | Event::TeammateStopped { .. }
                | Event::TeammateIdle { .. }
                | Event::TeammateFailed { .. }
                | Event::TeammateSuspended { .. }
                | Event::TeammateResumed { .. }
                | Event::TeammateStatusChanged { .. }
                | Event::TeammateMessage { .. }
                | Event::TeammateP2PMessage { .. }
                | Event::TeamTaskClaimed { .. }
                | Event::TeamTaskCompleted { .. }
                | Event::TeamAdopted { .. }
                | Event::TeamCleanedUp { .. }
        ) {
            self.sidebar.teams_dirty = true;
        }
        // Session activity changes the sidebar's titles and ordering (NFR-03).
        if matches!(
            event,
            Event::SessionCreated { .. }
                | Event::SessionUpdated { .. }
                | Event::MessageEnd { .. }
                | Event::ProjectUpdated { .. }
        ) {
            self.sidebar.dirty = true;
        }
        // A finished turn may have opened a pull/merge request.
        if let Event::MessageEnd { session_id, .. } = &event {
            if self.session.session_id.as_deref() == Some(session_id.as_str()) {
                self.nudge_request_counts();
            }
        }
        // The end of a real reply (not the AGENTS.md `init` exchange) is when
        // an untitled session gets its title (FR-07).
        let finished_reply = match &event {
            Event::MessageEnd {
                session_id,
                message_id,
                ..
            } if message_id != "init" => Some(session_id.clone()),
            _ => None,
        };
        let owner = match &event {
            // Someone can have continued the run from another session.
            Event::WorkflowRunUpdated {
                session_id,
                run_session_id,
                ..
            } => Some(self.workflow_viewer(run_session_id, session_id)),
            _ => event.session_id(),
        }
        .and_then(|sid| self.background_owner(sid));
        // A team event reaches every view that tracks the team: the full
        // handler runs in one of them, the others mirror its state change
        // (see `app/team_event_routing.rs`).
        let route =
            Self::team_event_ids(&event).map(|(sid, team)| self.team_event_route(owner, sid, team));
        let (owner, mirror) = match route {
            Some(route) if !route.mirrors.is_empty() => {
                (route.owner, Some((route.mirrors, event.clone())))
            }
            Some(route) => (route.owner, None),
            None => (owner, None),
        };
        let workflow_changed = matches!(event, Event::WorkflowRunUpdated { .. });
        // What happens in the selected session is shown in its window, when it
        // has one.
        let session = match owner {
            Some(index) => self
                .background
                .iter()
                .nth(index)
                .and_then(|view| view.session_id.clone()),
            None => self.selected_window_of(&event),
        };
        match session {
            Some(id) => self.handle_session_event(&id, event).await,
            None => self.handle_focused_event(event).await,
        }
        if workflow_changed {
            self.withdraw_ended_workflow_prompts();
        }
        if let Some((mirrors, event)) = mirror {
            self.mirror_team_event(&mirrors, &event);
        }
        if let Some(session_id) = finished_reply {
            self.auto_title(&session_id);
        }
        self.close_finished_subagent_views();
    }

    /// Closes the parked views of sub-agents that finished since the last
    /// call. A focused one stays open until the user moves away from it, and
    /// one with a window until that is closed.
    pub(crate) fn close_finished_subagent_views(&mut self) {
        for id in std::mem::take(&mut self.finished_subagent_views) {
            let has_window = self.has_session_window(&id);
            // One that stays and never saw its run end is idle now.
            if (has_window || self.is_current_session(&id))
                && let Some(view) = self.open_view_mut(&id)
            {
                view.is_processing = false;
                view.cancel_flag = None;
            }
            if !has_window && let Some(index) = self.background.position(&id) {
                self.background.remove(index);
                self.sidebar.dirty = true;
            }
        }
    }

    /// Marks the focused view busy when it is a running sub-agent and gives
    /// it the task's cancel flag, so a view opened mid-run shows the agent
    /// working and Esc/Ctrl+X stop it.
    fn bind_focused_subagent(&mut self) {
        let Some(task_id) = self
            .session
            .session_id
            .as_deref()
            .and_then(|id| self.active_subagent_task(id))
            .map(|task| task.id.clone())
        else {
            return;
        };
        let flag = self
            .session_processor
            .agent_manager
            .get()
            .and_then(|m| m.cancel_flag_for_task(&task_id));
        if let Some(flag) = flag {
            self.session.is_processing = true;
            self.session.cancel_flag = Some(flag);
        }
    }

    /// Titles an untitled open session from its first prompt (FR-07).
    ///
    /// A title the user set (`/session rename`, F2) is never replaced: only
    /// a session whose stored title is empty is titled.
    fn auto_title(&mut self, session_id: &str) {
        let view = if self.session.session_id.as_deref() == Some(session_id) {
            Some(&self.session)
        } else {
            self.background
                .iter()
                .find(|v| v.session_id.as_deref() == Some(session_id))
        };
        let Some(title) = view.and_then(|v| {
            v.messages
                .iter()
                .find(|m| m.role == Role::User)
                .and_then(|m| title_from_prompt(&m.text_content()))
        }) else {
            return;
        };
        match self.storage.get_session(session_id) {
            Ok(Some(row)) if row.title.is_empty() => {
                match self.storage.update_session(session_id, &title) {
                    Ok(()) => {
                        self.sidebar.dirty = true;
                        self.refresh_window_titles();
                    }
                    Err(e) => tracing::warn!(error = %e, "failed to save session title"),
                }
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "failed to read session for titling"),
        }
    }

    /// The selected session's id, when it has a window and `event` is its own,
    /// one of a sub-agent it started, or one of its team.
    fn selected_window_of(&self, event: &Event) -> Option<String> {
        let selected = self
            .session
            .session_id
            .as_deref()
            .filter(|id| self.has_session_window(id))?;
        let of_team = Self::team_event_ids(event)
            .is_some_and(|(session_id, team)| self.tracks_team_event(session_id, team));
        let session_id = match event {
            Event::WorkflowRunUpdated {
                session_id,
                run_session_id,
                ..
            } => Some(self.workflow_viewer(run_session_id, session_id)),
            _ => event.session_id(),
        };
        let is_own = of_team
            || session_id.is_some_and(|id| {
                id == selected
                    || self.subagent_open_ancestor(id).as_deref() == Some(selected)
                    || self
                        .session
                        .team_members
                        .iter()
                        .any(|member| member.session_id.as_deref() == Some(id))
            });
        is_own.then(|| selected.to_string())
    }

    /// The view of the open session `id`.
    pub(super) fn open_view_mut(&mut self, id: &str) -> Option<&mut SessionView> {
        std::iter::once(&mut self.session)
            .chain(self.background.iter_mut())
            .find(|view| view.session_id.as_deref() == Some(id))
    }

    /// Applies `event` to the open session `id`: a parked one, or one with a
    /// window, which then shows the status line the handler sets.
    async fn handle_session_event(&mut self, id: &str, event: Event) {
        let failed = matches!(event, Event::AgentError { .. });
        let is_read = self.is_being_read(id);
        let Some(swapped) = self.swap_in(id) else {
            return;
        };
        let was_processing = self.session.is_processing;
        // The user was told of the error of this turn when it came.
        let told = self.session.turn_error == TurnError::Running;
        let was_waiting = self.session.attention() == Attention::Waiting;
        self.handle_focused_event(event).await;
        // By id: the end of a turn can run a queued command that closes the
        // session or, in a window, selects another one.
        if let Some(view) = self.open_view_mut(id) {
            let finished = was_processing && !view.is_processing;
            let waits = !was_waiting && view.attention() == Attention::Waiting;
            if !is_read {
                view.unread |= finished;
                view.errored |= failed;
            }
            // Persisted so the mark survives a restart (SESSIONMENU FR-08).
            if finished
                && !is_read
                && let Err(e) = self.storage.set_session_unread(id, true)
            {
                tracing::warn!(error = %e, session_id = %id, "could not mark session unread");
            }
            // FR-06: tell the user's notification hook when a session nobody
            // looks at starts waiting on them or finishes, and when one fails.
            let kind = if waits && !is_read {
                Some("waiting")
            } else if failed {
                Some("failed")
            } else if finished && !is_read && !told {
                Some("finished")
            } else {
                None
            };
            if let Some(kind) = kind {
                self.notify_attention(id, kind);
            }
        }
        self.swap_out(swapped, Selection::Follow);
    }

    /// Goes on with the loop of the open session `session_id`, also when that has a
    /// window of its own; see [`Self::resume_loop`]. What is said about it is said
    /// where the session is shown.
    ///
    /// # Arguments
    ///
    /// * `session_id` - full session id.
    pub fn resume_shown_loop(&mut self, session_id: &str) {
        let Some(swapped) = self.swap_in(session_id) else {
            return;
        };
        self.resume_loop(session_id);
        self.swap_out(swapped, Selection::Follow);
    }

    /// Fires `on_notification` hooks for the open session `session_id`
    /// (FR-06).
    ///
    /// # Arguments
    ///
    /// * `session_id` - full session id.
    /// * `kind` - `waiting`, `finished` or `failed`.
    fn notify_attention(&self, session_id: &str, kind: &str) {
        let Some(view) = self.open_view(session_id) else {
            return;
        };
        let title = self.session_title(session_id);
        let name = if title.is_empty() {
            format!("session {}", short_session_id(session_id))
        } else {
            title
        };
        let message = match kind {
            "waiting" => format!("{name} needs you"),
            "failed" => format!("{name} failed"),
            _ => format!("{name} finished"),
        };
        let directory = &view.directory;
        let config = self.session_processor.load_config_for(directory);
        codemason_agent::hooks::fire_notification_hooks(
            &config, directory, session_id, kind, &message,
        );
    }

    /// Runs the session-scoped housekeeping polls for every background
    /// session, so their compaction, rollback, swarm, question-timeout,
    /// autopilot and Context panel results land while they are not focused,
    /// the queue goes on after a compaction, and the run-cost banner ends.
    ///
    /// Also for the selected session when it has a window, whose status line
    /// they then write; [`App::housekeeping`] leaves them out for it. In a
    /// window a queued command runs, as in the selected session.
    pub async fn poll_background_sessions(&mut self) {
        // By id, because a queued command can close and select sessions.
        let ids: Vec<String> = std::iter::once(&self.session)
            .filter(|_| self.selected_has_window())
            .chain(self.background.iter())
            .filter_map(|view| view.session_id.clone())
            .collect();
        for id in ids {
            let Some(swapped) = self.swap_in(&id) else {
                continue;
            };
            self.poll_rollback_result();
            self.poll_compaction_result();
            self.poll_pending_swarm().await;
            self.poll_question_expiry();
            self.poll_swarm_unblock();
            self.poll_swarm_completion().await;
            self.poll_autopilot_continue();
            if self.in_session_window() {
                self.adopt_running_plugin_commands();
            }
            // A prompt goes on without a window too: it waited for a command
            // that the main window has run since.
            if self.in_session_window() || !self.session.next_queued_is_command() {
                self.resume_queue_after_focus().await;
            }
            self.resume_queue_after_compaction().await;
            self.poll_context_snapshot_refresh();
            self.poll_run_cost_banner_expiry();
            self.swap_out(swapped, Selection::Follow);
        }
    }

    /// Whether the current session is the selected one and has a window.
    pub(super) fn selected_has_window(&self) -> bool {
        self.selected_is_current()
            && self
                .session
                .session_id
                .as_deref()
                .is_some_and(|id| self.has_session_window(id))
    }

    /// A fresh view that inherits the focused session's agent, model and
    /// directory.
    pub(super) fn fresh_session_view(&self) -> SessionView {
        let current = &self.session;
        let mut view = SessionView::new(
            current.agent_name.clone(),
            current.agent_info.clone(),
            current.current_agent_index,
        );
        view.selected_model = current.selected_model.clone();
        view.selected_model_ctx_window = current.selected_model_ctx_window;
        view.selected_thinking_level = current.selected_thinking_level;
        view.provider_health = std::sync::Arc::clone(&current.provider_health);
        view.active_backend = current.active_backend.clone();
        view.directory = current.directory.clone();
        view
    }

    /// Parks `previous` in the background when it is a real session.
    ///
    /// A view without a session id has never been created in storage and
    /// holds nothing worth keeping, so it is dropped.
    pub(super) fn park_session(&mut self, previous: SessionView) {
        self.note_dialog_sessions(Some(previous.session_id.as_deref().unwrap_or_default()));
        // A sub-agent session is only listed while its task runs; once the
        // task has ended its view is dropped rather than kept open, unless a
        // window shows it.
        if previous
            .session_id
            .as_deref()
            .is_some_and(|id| !self.has_session_window(id) && self.is_finished_subagent_session(id))
        {
            return;
        }
        if previous.session_id.is_some() {
            self.background.insert_front(previous);
        }
    }

    /// Resets global UI that describes the previously focused session and
    /// moves the TUI into the focused session's directory.
    /// Shows the focused session's execution backend on the status bar:
    /// the one it was created with (its project's `Properties`), else the
    /// global one.
    pub(crate) fn refresh_active_backend(&mut self) {
        let stored = match self.session.session_id.as_deref() {
            Some(id) => self.storage.session_backend(id).unwrap_or_else(|e| {
                tracing::warn!(error = %e, "session backend not read");
                None
            }),
            None => None,
        };
        let config = self.session_processor.load_config_for(&self.cwd_path);
        self.session.active_backend = match stored {
            // The backend of a job is shown as its kind.
            Some(stored) if codemason_config::job_backend(&stored).is_some() => config
                .stored_backend_kind(&stored)
                .map_or(stored, |kind| kind.as_str().to_string()),
            // A kind or the id of an entry, which `/backend` marks as active.
            Some(stored) => stored,
            None => config.effective_execution_backend().as_str().to_string(),
        };
    }

    /// Shows the focused session's own progress on the status line.
    ///
    /// A focus change is silent - it announces nothing about the session it
    /// opens - but the progress line describes *one* session's turn, so
    /// carrying the previous session's `running: shell` over to an idle one
    /// would claim that session is running a turn it is not. The line is
    /// recomputed from the session now in focus (its turn, its compaction,
    /// its halt), and only while it is still showing a progress line: a
    /// command's notice or a refusal that replaced it belongs to some other
    /// action and is left as it is.
    ///
    /// The tool a parked session was running is not kept per session, so a
    /// turn resumed by focus reads `processing`; the spinner beside it is
    /// driven by `is_processing` either way.
    pub(super) fn refresh_progress_status(&mut self) {
        if !is_progress_status(&self.status) {
            return;
        }
        // The turn of a session with a window is reported there, so its line
        // would stay here for good.
        let next = if !self.in_session_window() && self.selected_has_window() {
            crate::status_text::READY.to_string()
        } else {
            Self::progress_status(&self.session)
        };
        if self.status != next {
            self.status = next;
            self.status_set_at = None;
            self.status_snapshot.clear();
        }
    }

    /// The progress line of a session: its compaction, its turn or its halt.
    pub(super) fn progress_status(view: &SessionView) -> String {
        if view.compact_in_progress {
            if view.auto_compact_in_progress {
                crate::status_text::COMPACTING_BEFORE_SEND
            } else {
                crate::status_text::COMPACTING
            }
            .to_string()
        } else if view.is_processing {
            crate::status::StatusCategory::Working.format(crate::status_text::PROCESSING)
        } else if view.agent_halted {
            crate::status_text::HALTED.to_string()
        } else {
            crate::status_text::READY.to_string()
        }
    }

    /// Adapts the app to the session that has become the current one.
    ///
    /// While another session is swapped in, that is not the main window's
    /// matter yet: what is loaded and shown there belongs to the selected
    /// session, whose folder `cwd_path` does not name. Only the folder follows
    /// then, and the swap back does the rest (`App::swap_out`).
    pub(super) fn after_focus_change(&mut self) {
        self.drop_closed_windows();
        if self.is_swapped_in() {
            self.sidebar.dirty = true;
            if self.session.directory.as_os_str().is_empty() {
                self.session.directory = self.cwd_path.clone();
            } else {
                self.cwd_path = self.session.directory.clone();
                self.cwd = Self::collapse_home_path(&self.cwd_path);
            }
            self.refresh_active_backend();
            self.persist_open_sessions();
            self.release_unused_projects();
            return;
        }
        self.session.unread = false;
        self.session.errored = false;
        if let Some(id) = self.session.session_id.as_deref() {
            if let Err(e) = self.storage.set_session_unread(id, false) {
                tracing::warn!(error = %e, session_id = %id, "could not mark session read");
            }
        }
        self.sidebar.dirty = true;
        self.apply_session_directory();
        self.refresh_active_backend();
        self.refresh_progress_status();
        self.text_selection = None;
        self.scrollbar_drag = None;
        self.context_menu = None;
        self.slash_menu = None;
        self.file_menu = None;
        self.persist_open_sessions();
        self.release_unused_projects();
        self.nudge_request_counts();
        // Not kept up to date while the session was parked.
        self.schedule_context_snapshot_refresh();
    }

    /// Makes the focused session's directory the TUI's working directory
    /// (M6). Project-scoped commands read `cwd_path`, so they follow the
    /// session; the caches that describe the previous project are dropped.
    fn apply_session_directory(&mut self) {
        if self.session.directory.as_os_str().is_empty() {
            self.session.directory = self.cwd_path.clone();
            return;
        }
        if self.session.directory == self.cwd_path {
            return;
        }
        let old_directory = std::mem::replace(&mut self.cwd_path, self.session.directory.clone());
        self.cwd = Self::collapse_home_path(&self.cwd_path);
        self.git_branch = Self::detect_git_branch(&self.cwd_path);
        self.memory_cache_dirty = true;
        self.switch_project_services(&old_directory);
    }

    /// Records the open sessions so the next launch can reopen them (FR-13).
    ///
    /// The list is written focused session first, then background sessions
    /// most recently focused first. A storage failure is logged and otherwise
    /// ignored: losing the list only means the next launch starts fresh.
    pub fn persist_open_sessions(&self) {
        let mut ids: Vec<&str> = std::iter::once(&self.session)
            .chain(self.background.iter())
            .filter_map(|v| v.session_id.as_deref())
            .collect();
        // Another session than the selected one can be current.
        let selected = self.selected_session();
        ids.sort_by_key(|id| Some(*id) != selected);
        let json = match serde_json::to_string(&ids) {
            Ok(json) => json,
            Err(e) => {
                tracing::warn!(error = %e, "failed to encode open session list");
                return;
            }
        };
        if let Err(e) = self.storage.set_setting(OPEN_SESSIONS_KEY, &json) {
            tracing::warn!(error = %e, "failed to save open session list");
        }
    }

    /// Reopens the sessions recorded by [`App::persist_open_sessions`]
    /// (FR-13).
    ///
    /// Sessions that were deleted or archived are skipped, and at most
    /// `MAX_RESTORED_SESSIONS` are reopened. The previously focused session
    /// ends up focused and the rest keep their most-recently-focused order in
    /// the background.
    ///
    /// # Returns
    ///
    /// The number of sessions reopened; `0` means the caller should start a
    /// fresh session.
    pub fn restore_open_sessions(&mut self) -> usize {
        let json = match self.storage.get_setting(OPEN_SESSIONS_KEY) {
            Ok(Some(json)) => json,
            Ok(None) => return 0,
            Err(e) => {
                tracing::warn!(error = %e, "failed to read open session list");
                return 0;
            }
        };
        let ids: Vec<String> = match serde_json::from_str(&json) {
            Ok(ids) => ids,
            Err(e) => {
                tracing::warn!(error = %e, "ignoring malformed open session list");
                return 0;
            }
        };
        let reopenable: Vec<String> = ids
            .into_iter()
            .filter(|id| match self.storage.get_session(id) {
                Ok(Some(row)) => row.archived_at.is_none() && row.parent_id.is_none(),
                Ok(None) => false,
                Err(e) => {
                    tracing::warn!(error = %e, session_id = %id, "skipping unreadable session");
                    false
                }
            })
            .take(MAX_RESTORED_SESSIONS)
            .collect();
        // Focusing in reverse leaves the first id focused and parks the rest
        // in their saved order (each switch parks the previous one in front).
        let mut reopened = 0;
        for id in reopenable.iter().rev() {
            match self.focus_session(id) {
                Ok(()) => reopened += 1,
                Err(e) => tracing::warn!(error = %e, session_id = %id, "failed to reopen session"),
            }
        }
        reopened
    }

    /// Drops the shared step bookkeeping of one session (MULTISESSION D2).
    ///
    /// # Arguments
    ///
    /// * `session_id` - full id of the session whose entries are removed.
    pub(crate) fn forget_session_step_state(&mut self, session_id: &str) {
        let short = short_session_id(session_id);
        self.tool_step_map.retain(|_, (sid, _, _)| *sid != short);
        self.last_step_per_session.remove(session_id);
        self.substep_counter_per_session.remove(session_id);
        self.sid_to_display_name.remove(&short);
    }

    /// Writes the session startup notices to the log: the session id and the
    /// config files the session's directory resolves to. Then reports the
    /// project instruction files (AGENTS.md and the like) for the session;
    /// that discovery walks the project tree, so it runs on a blocking thread
    /// and its notice is written by [`App::poll_startup_notices`]. Nothing is
    /// added to the transcript, so a new session starts empty and the
    /// frontend shows its empty state. No model call is made - the files
    /// already reach the model through the system prompt (#38).
    ///
    /// Called for every newly created session: at startup, `/session new`,
    /// `Ctrl+N`, the sidebar's `+ New session`, and the replacement created
    /// when the last session is closed.
    pub fn announce_session_startup(&mut self) {
        let Some(session_id) = self.session.session_id.clone() else {
            return;
        };
        self.push_log_no_agent(
            crate::app::LogLevel::Info,
            format!("Session created: {}", super::helpers::short_id(&session_id)),
        );
        // The config this session runs under (MULTISESSION M6): its own
        // project file, or the launch configuration it inherits.
        let config_paths = match codemason_agent::Config::load_for(&self.cwd_path) {
            Ok(config) => config.config_paths,
            Err(e) => {
                tracing::warn!(error = %e, "could not load session config for the startup block");
                self.config_paths.clone()
            }
        };
        if config_paths.is_empty() {
            self.push_log_no_agent(
                crate::app::LogLevel::Info,
                "No config file found; using defaults".to_string(),
            );
        } else {
            let home = std::env::var_os("HOME").map(|h| h.to_string_lossy().into_owned());
            let paths_text = config_paths
                .iter()
                .map(|p| {
                    let s = p.display().to_string();
                    match home.as_deref().and_then(|h| s.strip_prefix(h)) {
                        Some(rest) => format!("~{rest}"),
                        None => s,
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            self.push_log_no_agent(
                crate::app::LogLevel::Info,
                format!("Loaded config file: {paths_text}"),
            );
        }
        let working_dir = self.cwd_path.clone();
        let notices = std::sync::Arc::clone(&self.startup_notices);
        drop(tokio::task::spawn_blocking(move || {
            let (_, discovery) =
                codemason_agent::agent::collect_agents_md_content_with_discovery(&working_dir);
            notices
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((session_id, discovery.format_summary()));
        }));
    }

    /// Write the startup notices deposited by background work to the log.
    ///
    /// Called from the housekeeping pass; see [`App::startup_notices`].
    pub fn poll_startup_notices(&mut self) {
        let notices = std::mem::take(
            &mut *self
                .startup_notices
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        // Each notice is logged against the session it describes, which need
        // not be the one focused by the time the discovery finished.
        for (session_id, notice) in notices {
            self.push_log_for(crate::app::LogLevel::Info, notice, None, Some(session_id));
        }
    }

    /// Checks a `/session new <path>` directory (FR-01, M6).
    ///
    /// The path (with `~` expanded) must be an existing directory inside the
    /// directory codemason was launched in or inside a `dirs.allowed_roots`
    /// entry of the launch configuration, the same containment rule the HTTP
    /// server applies to session directories (SEC-062).
    ///
    /// # Arguments
    ///
    /// * `path` - the directory the user typed.
    ///
    /// # Errors
    ///
    /// Returns a message when the path does not exist, is not a directory, or
    /// is outside every permitted root.
    pub(crate) fn allowed_session_directory(&self, path: &str) -> Result<PathBuf, String> {
        self.allowed_session_path(Path::new(path))
    }

    /// Whether the launch directory or a configured `dirs.allowed_roots` entry
    /// already permits `path` (the containment rule a folder picker's choice is
    /// checked against before it is opened).
    ///
    /// # Arguments
    ///
    /// * `path` - the folder to check.
    #[must_use]
    pub fn session_path_permitted(&self, path: &Path) -> bool {
        self.allowed_session_path(path).is_ok()
    }

    /// [`App::allowed_session_directory`] for a path that is already a
    /// [`Path`] (a frontend's folder picker), so no quoting or option
    /// parsing touches it.
    fn allowed_session_path(&self, path: &Path) -> Result<PathBuf, String> {
        let shown = path.display();
        let expanded = Self::expand_home_path(path);
        let canonical = expanded
            .canonicalize()
            .map_err(|e| format!("`{shown}`: {e}"))?;
        if !canonical.is_dir() {
            return Err(format!("`{shown}` is not a directory"));
        }
        let canonical_root = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        let mut roots: Vec<PathBuf> = std::env::current_dir()
            .map(|cwd| vec![canonical_root(&cwd)])
            .unwrap_or_default();
        let config = self.session_processor.load_config_cached();
        roots.extend(
            config
                .dirs
                .allowed_roots
                .iter()
                .map(|r| canonical_root(&Self::expand_home_path(Path::new(r)))),
        );
        if roots.iter().any(|root| canonical.starts_with(root)) {
            Ok(canonical)
        } else {
            Err(format!("`{shown}` {}", crate::status_text::OUTSIDE_FOLDERS))
        }
    }

    /// Starts a new session in the focused session's directory and focuses
    /// it; the previous session keeps running in the background (FR-01).
    ///
    /// # Errors
    ///
    /// Returns a message when the session cannot be created in storage; the
    /// previous session stays focused.
    pub fn open_new_session(&mut self) -> Result<(), String> {
        let directory = self.session.directory.clone();
        self.open_new_session_in(directory)
    }

    /// Start a new session in the folder `dir` and focus it, as
    /// `/session new <dir>` does for a typed path (the same directory check,
    /// then [`App::open_new_session_in`]), for a path a frontend's folder
    /// picker chose: the path is never parsed as command text, so quotes,
    /// spaces and words starting with `--` are part of the folder name.
    /// A refusal is shown in the status line, as `/session` shows it, and
    /// expires like a typed command's status.
    ///
    /// # Arguments
    ///
    /// * `dir` - the chosen folder.
    pub fn new_session_in_dir(&mut self, dir: &Path) {
        let result = self
            .allowed_session_path(dir)
            .and_then(|dir| self.open_new_session_in(dir));
        if let Err(message) = result {
            self.status = crate::status_text::session_refused(message);
        }
        self.sidebar.dirty = true;
        // As after a typed command: the status returns to "ready" after the
        // grace period.
        self.arm_status_expiry();
    }

    /// Starts a new session working in `directory` and focuses it; the
    /// previous session keeps running in the background (FR-01, M6).
    ///
    /// # Arguments
    ///
    /// * `directory` - the new session's working directory (already checked
    ///   by `App::allowed_session_directory` when it came from the user).
    ///
    /// # Errors
    ///
    /// Returns a message when the session cannot be created in storage; the
    /// previous session stays focused.
    pub fn open_new_session_in(&mut self, directory: PathBuf) -> Result<(), String> {
        let mut fresh = self.fresh_session_view();
        fresh.directory = directory;
        let previous = std::mem::replace(&mut self.session, fresh);
        if !self.ensure_session() {
            self.session = previous;
            return Err("could not create a new session".to_string());
        }
        self.park_session(previous);
        self.after_focus_change();
        self.announce_session_startup();
        self.show_selected_transcript();
        Ok(())
    }

    /// Bring the transcript of the session that a person has just selected to
    /// the front ([`App::take_transcript_request`]).
    pub(super) const fn show_selected_transcript(&mut self) {
        self.transcript_request = Some(TranscriptRequest {
            gets_keyboard: true,
        });
        self.note_main_outcome(MainOutcome::Shown);
    }

    /// Focuses the session with id `session_id` (FR-12) for a person, who then
    /// also gets to see its transcript ([`App::take_transcript_request`]).
    ///
    /// An open background session is swapped in as is; a stored session is
    /// loaded from storage into a new view. The previously focused session
    /// keeps running in the background.
    ///
    /// # Arguments
    ///
    /// * `session_id` - full session id.
    ///
    /// # Errors
    ///
    /// Returns a message when the session does not exist or cannot be loaded.
    pub fn switch_to_session(&mut self, session_id: &str) -> Result<(), String> {
        self.focus_session(session_id)?;
        self.show_selected_transcript();
        Ok(())
    }

    /// [`Self::switch_to_session`] when the app does it by itself: what is in
    /// front stays there.
    pub(crate) fn focus_session(&mut self, session_id: &str) -> Result<(), String> {
        if self.session.session_id.as_deref() == Some(session_id) {
            return Ok(());
        }
        if let Some(index) = self.background.position(session_id) {
            let Some(view) = self.background.remove(index) else {
                return Err(crate::status_text::session_not_found(session_id));
            };
            let previous = std::mem::replace(&mut self.session, view);
            self.park_session(previous);
            self.after_focus_change();
            return Ok(());
        }
        self.storage
            .get_session(session_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| crate::status_text::session_not_found(session_id))?;
        let fresh = self.fresh_session_view();
        let previous = std::mem::replace(&mut self.session, fresh);
        let previous_cwd = (self.cwd_path.clone(), self.cwd.clone());
        let loaded = self.load_session_view(session_id);
        // `load_session_view` moves `cwd_path` itself; put it back so the focus
        // change below moves it and the project's services together.
        (self.cwd_path, self.cwd) = previous_cwd;
        if let Err(e) = loaded {
            self.session = previous;
            return Err(e.to_string());
        }
        self.show_waiting_workflows_again();
        self.park_session(previous);
        self.bind_focused_subagent();
        self.after_focus_change();
        Ok(())
    }

    /// Closes the focused session and focuses the most recently used
    /// background session, or a new session when none is open. The closed
    /// session stays in storage.
    ///
    /// # Errors
    ///
    /// Returns a message while the focused session is running a turn, or
    /// when a replacement session cannot be created.
    pub fn close_focused_session(&mut self) -> Result<(), String> {
        self.close_focused_session_allowing(false)
    }

    /// [`Self::close_focused_session`], also closing a view that is processing a
    /// turn while `allow_processing` is set.
    ///
    /// The delete path sets it for a session whose turn was started on someone
    /// else's behalf - a job's run, which the view reports exactly as it reports a
    /// turn the person typed. That run is being cancelled as part of the delete,
    /// so it is not a reason to keep the view: refusing here made a session
    /// undeletable for as long as it was open and its scheduled run was going,
    /// and the row has no other way to reach that run.
    ///
    /// # Arguments
    ///
    /// * `allow_processing` - close the view even while it is running a turn.
    ///
    /// # Errors
    ///
    /// Returns a message while the focused session is running a turn (and
    /// `allow_processing` is not set), or when a replacement session cannot be
    /// created.
    fn close_focused_session_allowing(&mut self, allow_processing: bool) -> Result<(), String> {
        if self.session.is_processing && !allow_processing {
            return Err(crate::status_text::SESSION_BUSY.to_string());
        }
        let closing = self.session.session_id.clone();
        self.note_dialog_sessions(Some(closing.as_deref().unwrap_or_default()));
        let mut created_replacement = false;
        match self.background.remove(0) {
            Some(next) => self.session = next,
            None => {
                let fresh = self.fresh_session_view();
                let previous = std::mem::replace(&mut self.session, fresh);
                if !self.ensure_session() {
                    self.session = previous;
                    return Err("could not create a replacement session".to_string());
                }
                created_replacement = true;
            }
        }
        if let Some(id) = closing {
            self.forget_session_step_state(&id);
        }
        self.after_focus_change();
        if created_replacement {
            self.announce_session_startup();
        }
        Ok(())
    }

    /// Resolves `/session switch` input to one session id.
    ///
    /// Matches, in order: an exact id; then open and stored top-level
    /// sessions whose id starts or ends with `query` or whose title starts
    /// with it (case-insensitive).
    fn resolve_session_query(&self, query: &str) -> Result<String, String> {
        let open_ids = std::iter::once(&self.session)
            .chain(self.background.iter())
            .filter_map(|v| v.session_id.clone());
        let mut candidates: Vec<(String, String)> = open_ids
            .map(|id| {
                let title = self.session_title(&id);
                (id, title)
            })
            .collect();
        if let Ok(stored) = self.storage.list_sessions() {
            for row in stored {
                if row.parent_id.is_none() && !candidates.iter().any(|(id, _)| *id == row.id) {
                    candidates.push((row.id, row.title));
                }
            }
        }
        match_session_query(query, &candidates)
    }

    /// Resolves `/session unarchive` input against the archived sessions.
    fn resolve_archived_query(&self, query: &str) -> Result<String, String> {
        let candidates: Vec<(String, String)> = self
            .storage
            .list_archived_sessions()
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|row| row.parent_id.is_none())
            .map(|row| (row.id, row.title))
            .collect();
        match_session_query(query, &candidates)
    }

    /// Stored title of a session, or an empty string.
    pub(crate) fn session_title(&self, session_id: &str) -> String {
        self.storage
            .get_session(session_id)
            .ok()
            .flatten()
            .map(|row| row.title)
            .unwrap_or_default()
    }

    /// Markdown table of the open sessions for `/session list`.
    fn session_list_text(&self) -> String {
        let mut text = String::from("| | Session | Title | State |\n|---|---|---|---|\n");
        let rows = std::iter::once((true, &self.session))
            .chain(self.background.iter().map(|v| (false, v)));
        for (focused, view) in rows {
            let id = view.session_id.as_deref().unwrap_or("");
            let state = match view.attention() {
                Attention::Waiting => "needs you",
                Attention::Running => "running",
                Attention::Error => "failed (unread)",
                Attention::Unread => "finished (unread)",
                Attention::Idle => "idle",
            };
            text.push_str(&format!(
                "| {} | `{}` | {} | {} |\n",
                if focused { ">" } else { "" },
                short_session_id(id),
                self.session_title(id),
                state
            ));
        }
        text
    }

    /// The focused session's id, or an error when it has none yet.
    fn focused_session_id(&self) -> Result<String, String> {
        self.session
            .session_id
            .clone()
            .ok_or_else(|| "no session is focused".to_string())
    }

    /// `/session rename <title>`: sets the focused session's title (FR-07).
    fn rename_focused_session(&mut self, title: &str) -> Result<(), String> {
        let id = self.focused_session_id()?;
        self.rename_session_by_id(&id, title)
    }

    /// Renames session `id`, the sidebar's `Rename` dialog and `F2`.
    ///
    /// # Errors
    ///
    /// Returns a message when `title` is blank or storage fails.
    pub(crate) fn rename_session_by_id(&mut self, id: &str, title: &str) -> Result<(), String> {
        let title = title.trim();
        if title.is_empty() {
            return Err("the title cannot be blank".to_string());
        }
        self.storage
            .update_session(id, title)
            .map_err(|e| e.to_string())?;
        self.sidebar.dirty = true;
        self.refresh_window_titles();
        Ok(())
    }

    /// `/session pin`: pins the focused session, or unpins it (FR-08).
    fn toggle_focused_pin(&mut self) -> Result<(), String> {
        let id = self.focused_session_id()?;
        self.toggle_session_pin(&id)
    }

    /// Pins session `id`, or unpins it when it is pinned (FR-08).
    ///
    /// # Errors
    ///
    /// Returns a message when storage cannot be read or updated.
    pub(crate) fn toggle_session_pin(&mut self, id: &str) -> Result<(), String> {
        let id = id.to_string();
        let pinned = self
            .storage
            .pinned_session_ids()
            .map_err(|e| e.to_string())?
            .contains(&id);
        self.storage
            .set_session_pinned(&id, !pinned)
            .map_err(|e| e.to_string())?;
        self.sidebar.dirty = true;
        Ok(())
    }

    /// Archives session `id` from the sidebar (FR-08). The focused session
    /// is closed as `/session archive` does; an open background session is
    /// dropped from the background. A running session is refused. The
    /// archived session's running team leaders are cancelled, as
    /// `/team close` cancels a team's leader.
    ///
    /// # Errors
    ///
    /// Returns a message when the session is running or storage fails.
    pub(crate) fn archive_session_by_id(&mut self, id: &str) -> Result<(), String> {
        let cancelled = self.guard_archive_tree(id)?;
        if self.session.session_id.as_deref() == Some(id) {
            return self.archive_focused_checked(cancelled);
        }
        if let Some(index) = self.background.position(id) {
            self.background.remove(index);
        }
        self.storage
            .archive_session(id)
            .map_err(|e| e.to_string())?;
        wake_janitor();
        self.cancel_running_leaders_of(id);
        self.forget_session_step_state(id);
        self.session_processor.adopted_sets().remove(id);
        self.drop_closed_windows();
        self.persist_open_sessions();
        self.release_unused_projects();
        self.sidebar.dirty = true;
        Ok(())
    }

    /// Refuses archiving `id` while a sub-agent or teammate of its tree is
    /// still running, and cancels any run started in the tree on someone
    /// else's behalf, as a delete does. Returns whether such a run was
    /// cancelled.
    fn guard_archive_tree(&mut self, id: &str) -> Result<bool, String> {
        let tree = self
            .storage
            .session_tree_ids(id)
            .map_err(|e| e.to_string())?;
        let started_elsewhere = self.runs_started_elsewhere(&tree);
        self.check_tree_idle_with(id, &tree, &started_elsewhere)
            .map_err(TreeBusy::generic)?;
        for (task_id, session) in &started_elsewhere {
            self.dispatch_task_cancel(task_id, session);
        }
        Ok(!started_elsewhere.is_empty())
    }

    /// Cancels every running team-leader task that session `parent_id`
    /// spawned, so archiving a primary never leaves its leaders (and their
    /// teams) running. A task is a leader when its agent resolves to the
    /// team-leader role or its session leads a bound team. The cancels run
    /// in the background; each is the `/team close` leader cancel.
    fn cancel_running_leaders_of(&self, parent_id: &str) {
        let Some(agent_manager) = self.session_processor.agent_manager.get().cloned() else {
            return;
        };
        let processor = std::sync::Arc::clone(&self.session_processor);
        let working_dir = self.cwd_path.clone();
        let parent_id = parent_id.to_string();
        tokio::spawn(async move {
            let config = processor.load_config_cached();
            let leaders: Vec<String> = agent_manager
                .tasks_snapshot()
                .await
                .into_iter()
                .filter(|task| task.parent_session_id == parent_id && !task.status.is_terminal())
                .filter(|task| {
                    codemason_agent::agent::resolve_agent_with_customs(
                        &task.agent_name,
                        &config,
                        &working_dir,
                    )
                    .is_ok_and(|agent| agent.role == codemason_agent::agent::AgentRole::TeamLeader)
                        || processor
                            .team_managers
                            .all()
                            .iter()
                            .any(|team| team.lead_session_id == task.child_session_id)
                })
                .map(|task| task.child_session_id)
                .collect();
            for leader in leaders {
                if codemason_agent::team::leader::cancel_leader_for_session(&agent_manager, &leader)
                    .await
                {
                    tracing::info!(parent = %parent_id, leader = %leader,
                        "archived session: its team leader was cancelled");
                }
            }
        });
    }

    /// Archives every session in `ids` (the project and selection menus).
    /// Every session is tried; a running one, or one with a running
    /// sub-agent or teammate, is skipped.
    ///
    /// # Errors
    ///
    /// Returns a message naming how many could not be archived, and the
    /// first reason.
    pub(crate) fn archive_sessions_by_id(&mut self, ids: &[String]) -> Result<(), String> {
        self.for_each_session(ids, "archived", Self::archive_session_by_id)
    }

    /// Runs `action` on every session in `ids` (the project and selection
    /// menus), trying each one, and puts `<verb> N session(s)` on the status
    /// line.
    ///
    /// # Errors
    ///
    /// Returns a message naming how many failed, and the first reason.
    pub(crate) fn for_each_session(
        &mut self,
        ids: &[String],
        verb: &str,
        mut action: impl FnMut(&mut Self, &str) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut failed: Vec<String> = Vec::new();
        for id in ids {
            if let Err(e) = action(self, id) {
                failed.push(e);
            }
        }
        let done = ids.len() - failed.len();
        match failed.first() {
            None => Ok(()),
            Some(first) => Err(format!("{verb} {done}, {} failed: {first}", failed.len())),
        }
    }

    /// Directory of session `id`: its open view's, else the stored one.
    pub(crate) fn session_directory(&self, id: &str) -> Option<PathBuf> {
        std::iter::once(&self.session)
            .chain(self.background.iter())
            .find(|v| v.session_id.as_deref() == Some(id))
            .map(|v| v.directory.clone())
            .or_else(|| {
                self.storage
                    .get_session(id)
                    .ok()
                    .flatten()
                    .map(|row| PathBuf::from(row.directory))
            })
    }

    /// Opens session `id`'s directory in an editor, the file manager or a
    /// terminal (SESSIONMENU FR-06). The program is started detached.
    ///
    /// # Errors
    ///
    /// Returns a message when the session is unknown, this machine has no
    /// such program, or it cannot be started.
    pub(crate) fn open_session_in(
        &mut self,
        id: &str,
        target: crate::open_in::OpenTarget,
    ) -> Result<(), String> {
        let dir = self
            .session_directory(id)
            .ok_or_else(|| crate::status_text::session_not_found(id))?;
        self.open_directory_in(&dir, target)
    }

    /// Opens a system terminal at the directory of session `id` (the session
    /// context menu's `Terminal` entry).
    ///
    /// A session that owns a git worktree has the sidebar row's worktree as its
    /// directory, so this opens the terminal at that worktree's branch checkout.
    /// When the directory no longer exists - a worktree the user deleted, or a
    /// checkout that was never created - the failure is reported in an `OK`
    /// dialog naming the path, not on the status line, because a detached
    /// terminal's failure to appear is otherwise indistinguishable from a slow
    /// window manager.
    ///
    /// # Errors
    ///
    /// Returns a message when the session is unknown, this machine has no
    /// terminal, or it cannot be started.
    pub(crate) fn open_session_terminal(&mut self, id: &str) -> Result<(), String> {
        let dir = self
            .session_directory(id)
            .ok_or_else(|| crate::status_text::session_not_found(id))?;
        if !dir.is_dir() {
            let branch = self
                .sidebar
                .checkouts
                .get(id)
                .and_then(|c| c.branch.clone());
            self.open_notice(
                " Worktree missing ",
                format!("{} is not a directory.", dir.display()),
                branch.as_deref().map(|b| format!("branch: {b}")),
            );
            return Ok(());
        }
        // Push a bash comment naming the branch (and, for an isolated session
        // worktree, its project root) into the terminal that opens.
        let checkout = self
            .storage
            .session_checkout(id)
            .ok()
            .flatten()
            .or_else(|| self.sidebar.checkouts.get(id).cloned());
        let branch = checkout
            .as_ref()
            .and_then(|c| c.branch.clone())
            .or_else(|| {
                codemason_tools_vcs::git::current_branch(&dir)
                    .ok()
                    .flatten()
            });
        let is_worktree = checkout
            .as_ref()
            .and_then(|c| c.worktree.as_deref())
            .is_some_and(|w| {
                // Only a session with a worktree on record is an isolated
                // worktree; a submodule or a linked worktree added as a project
                // is not. A session may work in a subdirectory of its worktree.
                let canonical = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
                let w = canonical(Path::new(w));
                canonical(&dir).starts_with(&w)
            });
        let project_root = if is_worktree {
            self.storage
                .session_project_id(id)
                .ok()
                .flatten()
                // INTENTIONAL: an unreadable project row only drops the banner's root name
                .and_then(|pid| self.storage.get_project(&pid).ok().flatten())
                .map(|p| p.worktree)
        } else {
            None
        };
        let banner = branch.map(|branch| {
            crate::open_in::terminal_banner_text(is_worktree, project_root.as_deref(), &branch)
        });
        self.open_directory_in_with_banner(
            &dir,
            crate::open_in::OpenTarget::Terminal,
            banner.as_deref(),
        )
    }

    /// Test hook for the consolidated test target; not part of the crate's
    /// public API surface.
    ///
    /// # Errors
    ///
    /// As [`App::open_session_terminal`].
    #[doc(hidden)]
    pub fn open_session_terminal_for_test(&mut self, id: &str) -> Result<(), String> {
        self.open_session_terminal(id)
    }

    /// Shows the single-button notice dialog: `message`, an optional `detail`
    /// line, and an `OK` button that closes it.
    ///
    /// The dialog is state only; it paints on the next frame and swallows keys
    /// until dismissed (see [`App::notice_open`]).
    ///
    /// # Arguments
    ///
    /// * `title` - the dialog's title, including its surrounding spaces.
    /// * `message` - the line stating what happened.
    /// * `detail` - a secondary line, usually the value involved.
    pub(crate) fn open_notice(&mut self, title: &str, message: String, detail: Option<String>) {
        self.notice_title = title.to_string();
        self.notice_message = message;
        self.notice_detail = detail;
        self.notice_open = true;
    }

    /// Closes the notice dialog without acting.
    pub(crate) fn dismiss_notice(&mut self) {
        self.notice_open = false;
        self.notice_title.clear();
        self.notice_message.clear();
        self.notice_detail = None;
    }

    /// Opens directory `dir` in `target` (editor, file manager, terminal).
    ///
    /// # Errors
    ///
    /// Returns a message when no such program is found or it cannot start.
    pub(crate) fn open_directory_in(
        &mut self,
        dir: &std::path::Path,
        target: crate::open_in::OpenTarget,
    ) -> Result<(), String> {
        self.open_directory_in_with_banner(dir, target, None)
    }

    /// [`App::open_directory_in`] with an optional terminal startup `banner`
    /// (a bash comment printed before the interactive shell, when `target` is
    /// a terminal).
    fn open_directory_in_with_banner(
        &mut self,
        dir: &std::path::Path,
        target: crate::open_in::OpenTarget,
        banner: Option<&str>,
    ) -> Result<(), String> {
        let env = crate::open_in::LaunchEnv::current();
        let spec = crate::open_in::launch_spec_with_banner(target, &dir, banner, &env)
            .ok_or_else(|| format!("no {} found", target.label().to_lowercase()))?;
        match self.sidebar.launch_log.as_mut() {
            Some(log) => log.push(spec),
            None => crate::open_in::spawn(&spec)?,
        }
        Ok(())
    }

    /// Opens the folder `dir` in the system's file manager. A failure is shown
    /// on the status line.
    ///
    /// egui's own `open_url` does not do for a folder: on Linux it starts the
    /// default web browser, whatever the address is.
    ///
    /// # Arguments
    ///
    /// * `dir` - the folder to open.
    pub fn open_folder(&mut self, dir: &std::path::Path) {
        let opened = if dir.is_dir() {
            self.open_directory_in(dir, crate::open_in::OpenTarget::FileManager)
        } else {
            Err(crate::status_text::FOLDER_MISSING.to_string())
        };
        if let Err(e) = opened {
            self.status = crate::status_text::cannot_open_folder(dir, &e);
        }
    }

    /// Opens the pull/merge request session `id` is bound to in the browser
    /// (SESSIONMENU T4.4).
    ///
    /// # Errors
    ///
    /// Returns a message when the session is not bound or its stored URL is
    /// not a web URL.
    pub(crate) fn open_session_request(&mut self, id: &str) -> Result<(), String> {
        let request = self
            .session_request_of(id)?
            .ok_or(crate::app::autofix::NOT_BOUND)?;
        self.open_url(&request.web_url)
    }

    /// Opens web URL `url` in the default browser (the `PR/MRs` list, the
    /// GUI sidebar's PR popup).
    ///
    /// # Arguments
    ///
    /// * `url` - the `http(s)` URL to open.
    ///
    /// # Errors
    ///
    /// Returns a message when `url` is not an `http(s)` URL or the browser
    /// cannot start.
    pub fn open_url(&mut self, url: &str) -> Result<(), String> {
        let env = crate::open_in::LaunchEnv::current();
        let spec = crate::open_in::url_spec(url, &env)
            .ok_or_else(|| format!("`{url}` is not a web URL"))?;
        match self.sidebar.launch_log.as_mut() {
            Some(log) => log.push(spec),
            None => crate::open_in::spawn(&spec)?,
        }
        Ok(())
    }

    /// Moves session `id` into the section `section_id`, or back to its
    /// project with `None` (SESSIONMENU FR-11).
    ///
    /// # Errors
    ///
    /// Returns a message when the section does not exist or storage fails.
    pub(crate) fn move_session_to_section(
        &mut self,
        id: &str,
        section_id: Option<&str>,
    ) -> Result<(), String> {
        self.storage
            .set_session_section(id, section_id)
            .map_err(|e| e.to_string())?;
        self.sidebar.dirty = true;
        Ok(())
    }

    /// The section named `name` (ignoring case).
    fn section_named(&self, name: &str) -> Result<codemason_storage::SidebarSection, String> {
        self.storage
            .list_sections()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|s| s.name.eq_ignore_ascii_case(name.trim()))
            .ok_or_else(|| crate::status_text::section_unknown(name.trim()))
    }

    /// The focused session's section id, or an error when it has none.
    fn focused_section_id(&self) -> Result<String, String> {
        let id = self.focused_session_id()?;
        self.storage
            .session_sections()
            .map_err(|e| e.to_string())?
            .remove(&id)
            .ok_or_else(|| "this session is not in a section".to_string())
    }

    /// `/session section ...` (SESSIONMENU FR-11).
    fn handle_section_command(&mut self, args: &str) -> Result<(), String> {
        let (sub, rest) = args
            .split_once(char::is_whitespace)
            .map_or((args, ""), |(s, r)| (s, r.trim()));
        match sub {
            "" => {
                let sections = self.storage.list_sections().map_err(|e| e.to_string())?;
                let mut text = String::from("| Section |\n|---|\n");
                for s in &sections {
                    text.push_str(&format!(
                        "| {} |\n",
                        codemason_types::mdtable::cell(&s.name)
                    ));
                }
                if sections.is_empty() {
                    text = "No sections. `/session section new <name>` creates one.".into();
                }
                self.append_assistant_text(&super::helpers::from_cmd("session section", &text));
                Ok(())
            }
            "--none" => {
                let id = self.focused_session_id()?;
                self.move_session_to_section(&id, None)
            }
            "new" if rest.is_empty() => Err("usage: /session section new <name>".to_string()),
            "new" => {
                let id = self.focused_session_id()?;
                let section = self
                    .storage
                    .create_section(rest)
                    .map_err(|e| e.to_string())?;
                self.move_session_to_section(&id, Some(&section.id))?;
                Ok(())
            }
            "rename" if rest.is_empty() => Err("usage: /session section rename <name>".to_string()),
            "rename" => {
                let section = self.focused_section_id()?;
                self.storage
                    .rename_section(&section, rest)
                    .map_err(|e| e.to_string())?;
                self.sidebar.dirty = true;
                Ok(())
            }
            "delete" => {
                let section = if rest.is_empty() {
                    self.focused_section_id()?
                } else {
                    self.section_named(rest)?.id
                };
                self.storage
                    .delete_section(&section)
                    .map_err(|e| e.to_string())?;
                self.sidebar.dirty = true;
                Ok(())
            }
            _ => {
                let section = self.section_named(args)?;
                let id = self.focused_session_id()?;
                self.move_session_to_section(&id, Some(&section.id))
            }
        }
    }

    /// `query` resolved to a session id, or the focused session when empty.
    fn session_or_focused(&self, query: &str) -> Result<String, String> {
        if query.is_empty() {
            self.focused_session_id()
        } else {
            self.resolve_session_query(query)
        }
    }

    /// Whether session `id` is open and running a turn.
    fn session_is_running(&self, id: &str) -> bool {
        std::iter::once(&self.session)
            .chain(self.background.iter())
            .any(|v| v.session_id.as_deref() == Some(id) && v.is_processing)
    }

    /// Whether session `id` has work in flight that will write to its history
    /// when it finishes: a turn being processed, a compaction (manual or auto)
    /// or a `/compress` run, a turn that was dispatched but has not started
    /// (`cancel_flag` is set before `is_processing` moves on `MessageStart`),
    /// or a send parked behind a compaction.
    ///
    /// A reset reads this, not [`Self::session_is_running`]: every one of those
    /// paths persists messages into the transcript when it completes, and a
    /// compaction in particular writes its summarised history back through
    /// `persist_compacted_history`, which would put the conversation the reset
    /// had just deleted straight back into the session.
    fn session_is_busy(&self, id: &str) -> bool {
        let busy_view = std::iter::once(&self.session)
            .chain(self.background.iter())
            .filter(|v| v.session_id.as_deref() == Some(id))
            .any(|v| {
                v.is_processing
                    || v.compact_in_progress
                    || v.auto_compact_in_progress
                    || v.compress_in_progress
                    || v.cancel_flag.is_some()
                    || v.pending_send_after_compact.is_some()
            });
        if busy_view {
            return true;
        }
        // A run executing in a session with no open view (a job's
        // run in a closed session, say) persists its turn when it finishes, so
        // a reset would have that turn written back into the emptied history.
        if self
            .active_tasks
            .iter()
            .any(|task| !task.status.is_terminal() && task.child_session_id == id)
        {
            return true;
        }
        self.session_processor
            .agent_manager
            .get()
            .is_some_and(|registry| {
                registry
                    .tasks_now()
                    .iter()
                    .any(|task| !task.status.is_terminal() && task.child_session_id == id)
            })
    }

    /// Ids of the sessions that carry the unread mark: stored, or set on
    /// their open view. Unlike the sidebar's attention marker this is not
    /// masked by a waiting, running or failed state.
    ///
    /// # Errors
    ///
    /// Returns a message when storage cannot be read.
    pub(crate) fn unread_marks(&self) -> Result<std::collections::HashSet<String>, String> {
        let mut marks = self
            .storage
            .unread_session_ids()
            .map_err(|e| e.to_string())?;
        marks.extend(
            std::iter::once(&self.session)
                .chain(self.background.iter())
                .filter(|v| v.unread)
                .filter_map(|v| v.session_id.clone()),
        );
        Ok(marks)
    }

    /// Whether session `id` carries the unread mark (see
    /// [`App::unread_marks`]).
    ///
    /// # Errors
    ///
    /// Returns a message when storage cannot be read.
    pub(crate) fn session_unread(&self, id: &str) -> Result<bool, String> {
        Ok(self.unread_marks()?.contains(id))
    }

    /// Marks session `id` unread, or read when it is unread (SESSIONMENU
    /// FR-08). The mark is stored, and copied to the session's open view.
    ///
    /// # Errors
    ///
    /// Returns a message when storage cannot be read or updated.
    pub(crate) fn toggle_session_unread(&mut self, id: &str) -> Result<(), String> {
        let unread = !self.session_unread(id)?;
        self.set_session_unread_mark(id, unread)
    }

    /// Sets session `id`'s unread mark to `unread`: stored, and copied to
    /// the session's open view.
    ///
    /// # Errors
    ///
    /// Returns a message when storage cannot be updated.
    pub(crate) fn set_session_unread_mark(&mut self, id: &str, unread: bool) -> Result<(), String> {
        self.storage
            .set_session_unread(id, unread)
            .map_err(|e| e.to_string())?;
        if self.session.session_id.as_deref() == Some(id) {
            self.session.unread = unread;
        } else if let Some(index) = self.background.position(id)
            && let Some(view) = self.background.view_mut(index)
        {
            view.unread = unread;
        }
        self.sidebar.dirty = true;
        Ok(())
    }

    /// Opens the `Reset session?` confirmation for session `id`: answering
    /// `Reset` removes the session's whole transcript and leaves the session
    /// itself in place, unused. A busy session is refused before asking,
    /// because the work it has in flight writes its result back into the
    /// history the reset just emptied (see [`Self::session_is_busy`]).
    ///
    /// # Errors
    ///
    /// Returns a message when the session is busy, does not exist, or its
    /// stored history cannot be counted.
    pub(crate) fn request_reset_session(&mut self, id: &str) -> Result<(), String> {
        if self.session_is_busy(id) {
            return Err(reset_busy_message());
        }
        if self
            .storage
            .get_session(id)
            .map_err(|e| e.to_string())?
            .is_none()
        {
            return Err(crate::status_text::session_not_found(id));
        }
        let messages = self
            .storage
            .get_messages(id)
            .map_err(|e| e.to_string())?
            .len();
        let title = match self.session_title(id) {
            t if t.is_empty() => format!("untitled {}", short_session_id(id)),
            t => t,
        };
        self.open_row_action(crate::app::RowAction::ResetSession {
            session_id: id.to_string(),
            title,
            messages,
        });
        Ok(())
    }

    /// Resets session `id` to the state a session has before its first
    /// prompt: every message is deleted from storage, and its open view, if
    /// any, loses its transcript, queued input and undo/redo stack, and its
    /// unread/failed marks. The session row itself keeps its id, project,
    /// directory, title and place in the sidebar, so it stays open and is
    /// listed exactly as before. Callers ask the user before calling this.
    ///
    /// Deleting the rows is not enough on its own: every other copy of the
    /// conversation has to go with them, or the next turn sends the history
    /// this reset was meant to empty. There are three: the processor's session
    /// state (its converted chat messages, its history version and the
    /// provider-reported input-token count with the estimate anchor that sizes
    /// the next pre-send compaction check), the cached remote conversation
    /// (`RemoteBackend::create_session` reuses the remote session registered
    /// for this local id), and a plan still awaiting review in the view (which
    /// carries the plan text and would restore it on approval).
    ///
    /// # Errors
    ///
    /// Returns a message when the session is busy or deleting its messages
    /// fails; the stored history is then left as it was. Clearing the unread
    /// mark is best-effort once the transcript is gone, so a failure there is
    /// logged and the rest of the reset still runs.
    pub(crate) fn reset_session_by_id(&mut self, id: &str) -> Result<(), String> {
        if self.session_is_busy(id) {
            return Err(reset_busy_message());
        }
        let removed = self
            .storage
            .delete_messages(id)
            .map_err(|e| e.to_string())?;
        if let Err(e) = self.storage.set_session_unread(id, false) {
            tracing::warn!(session_id = id, error = %e, "could not clear the reset session's unread mark");
        }
        // The processor's cached chat messages and token figures describe the
        // history just deleted; a stale count would have the next turn compact
        // from a conversation the session no longer holds. `clear` drops them
        // and keeps the session's thinking configuration.
        recover_poisoned(
            self.session_processor
                .session_manager
                .session_state_cache(id)
                .lock(),
            "session_state",
        )
        .clear();
        // The remote conversation is the other copy: the local session keeps
        // its id, so a surviving mapping would keep continuing it remotely.
        codemason_agent::backend::forget_remote_sessions_for_local(id);
        self.reset_open_view_history(id);
        self.status = crate::status_text::session_reset(removed);
        Ok(())
    }

    /// Gives session `id`'s open view, if it has one, the state a cleared
    /// history leaves: no messages, nothing queued behind the removed turn, no
    /// undo history, no settled question, plan or spec card, and no attention
    /// mark.
    ///
    /// This is the view half of [`App::reset_session_by_id`], for a history its
    /// owner has already deleted from storage - a scheduled run restarts the
    /// session it runs in, and that happens on the scheduler's own thread, so
    /// the view would otherwise keep drawing the transcript the run no longer
    /// has. A session with no open view only loses what the person decided about
    /// its workflows: opening it reads the history as it now stands.
    ///
    /// # Arguments
    ///
    /// * `id` - the session whose history was cleared.
    pub(crate) fn reset_open_view_history(&mut self, id: &str) {
        let focused = self.session.session_id.as_deref() == Some(id);
        if focused {
            self.reset_view_transcript();
            self.clear_input_queue();
            self.schedule_context_snapshot_refresh();
        } else if let Some(index) = self.background.position(id) {
            // The view is reset in focus, because the resets below are `App`
            // state (the render cache, the step bookkeeping) shared with the
            // focused view.
            self.swap_with_background(index);
            self.reset_view_transcript();
            self.swap_with_background(index);
        }
        self.forget_session_step_state(id);
        self.forget_workflow_decisions(id);
        self.sidebar.dirty = true;
    }

    /// Returns the focused session's view to its pre-first-prompt transcript:
    /// no messages, nothing queued behind the removed turn, no undo history,
    /// no settled question, plan or spec card, no plan still awaiting review,
    /// no `/spec impl` run and no attention mark. The agent, model, directory,
    /// backend and cumulative token totals are left as they are - they describe
    /// how and where the session works, not what it has said. `last_input_tokens`
    /// is cleared because it is not a total: it is the size of the last request,
    /// which described the transcript that has just been deleted.
    fn reset_view_transcript(&mut self) {
        self.session.messages.clear();
        self.session.tool_list_views.clear();
        self.session.scroll_offset = 0;
        self.session.force_new_message = false;
        self.session.last_prompt.clear();
        self.session.undo_stack.clear();
        self.session.settled_questions.clear();
        self.session.settled_plans.clear();
        self.session.spec_settled = None;
        self.session.spec_anchor = None;
        self.session.drop_settled_workflow_cards();
        // A halted run keeps its driver so `/resume` can continue it, which is
        // why a reset is allowed to reach here at all - the turn is not
        // executing. Left in place it would draw its card into the transcript
        // this reset has just emptied, and the next ordinary turn's end would
        // advance an abandoned run.
        self.session.spec_impl_state = None;
        // A plan whose review finished during an idle turn sits in this slot,
        // not in `settled_plans`: left here it would still be drawn and would
        // restore its text into the empty transcript on approval.
        self.session.plan_approval_pending = None;
        self.session.input_queue.clear();
        self.session.queue_next_pending = false;
        self.session.queue_awaits_focus = false;
        self.session.queue_awaits_drain = false;
        self.session.queue_awaits_prompt = false;
        self.session.wrap_it_default_branch = None;
        self.session.pending_send_after_compact = None;
        self.session.last_input_tokens = 0;
        self.session.unread = false;
        self.session.errored = false;
        self.session.turn_failed = false;
        self.reset_message_cache();
    }

    /// Copies session `id`'s transcript into a new session in the same
    /// directory and focuses it (SESSIONMENU FR-10). A running session is
    /// refused: its last turn is not finished.
    ///
    /// # Errors
    ///
    /// Returns a message when the session is running or storage fails.
    pub(crate) fn fork_session_by_id(&mut self, id: &str) -> Result<(), String> {
        if self.session_is_busy(id) {
            return Err(crate::status_text::OTHER_SESSION_BUSY.to_string());
        }
        let title = match self.session_title(id) {
            t if t.is_empty() => format!("{} (fork)", short_session_id(id)),
            t => format!("{t} (fork)"),
        };
        let fork = self
            .session_processor
            .session_manager
            .fork_session(id, &title)
            .map_err(|e| e.to_string())?;
        self.switch_to_session(&fork)?;
        self.persist_open_sessions();
        Ok(())
    }

    /// Opens the delete confirmation for session `id` (SESSIONMENU FR-13).
    /// A running session is refused before asking.
    ///
    /// A session that works in its own checkout gets the worktree choice too: the
    /// dialog names the checkout and offers to remove it, and the branch it has
    /// checked out, along with the session (`row_action_confirm_worktree`).
    ///
    /// # Errors
    ///
    /// Returns a message when the session is running or does not exist.
    pub fn request_delete_session(&mut self, id: &str) -> Result<(), String> {
        let tree = match self.storage.session_tree_ids(id) {
            Ok(tree) => tree,
            Err(e) => return Err(self.refuse_delete(e.to_string(), None)),
        };
        if let Err(busy) = self.check_tree_idle_with(id, &tree, &self.runs_started_elsewhere(&tree))
        {
            return Err(self.refuse_tree_busy(busy, id));
        }
        if tree.is_empty() {
            return Err(self.refuse_delete(crate::status_text::session_not_found(id), None));
        }
        let title = self.delete_subject(id);
        // The checkout is read now, not when the answer arrives: the delete
        // removes the row the path would be read from. A session that works in
        // the project's own checkout has no worktree, and the dialog then offers
        // no worktree choice.
        let checkout = match self.storage.session_checkout(id) {
            Ok(checkout) => checkout,
            Err(e) => return Err(self.refuse_delete(e.to_string(), None)),
        };
        let worktree = checkout.and_then(|checkout| {
            let path = checkout.worktree?;
            Some(crate::app::DeleteWorktree {
                path: PathBuf::from(path),
                branch: checkout.branch,
            })
        });
        self.open_row_action(crate::app::RowAction::DeleteSession {
            session_id: id.to_string(),
            title,
            children: tree.len() - 1,
            worktree,
        });
        Ok(())
    }

    /// Opens one delete confirmation for every session in `ids` (the
    /// selection menu); `label` names where they come from.
    /// A running session, or one with a running sub-agent, is refused
    /// before asking.
    ///
    /// # Errors
    ///
    /// Returns a message when `ids` is empty or a session is running.
    pub(crate) fn request_delete_sessions(
        &mut self,
        ids: Vec<String>,
        label: &str,
    ) -> Result<(), String> {
        if ids.is_empty() {
            return Err("no sessions to delete".to_string());
        }
        for id in &ids {
            let tree = match self.storage.session_tree_ids(id) {
                Ok(tree) => tree,
                Err(e) => return Err(self.refuse_delete(e.to_string(), None)),
            };
            if let Err(busy) =
                self.check_tree_idle_with(id, &tree, &self.runs_started_elsewhere(&tree))
            {
                return Err(self.refuse_tree_busy(busy, id));
            }
            if tree.is_empty() {
                return Err(self.refuse_delete(crate::status_text::session_not_found(id), None));
            }
        }
        self.open_row_action(crate::app::RowAction::DeleteSessions {
            session_ids: ids,
            label: label.to_string(),
        });
        Ok(())
    }

    /// Deletes every session in `ids` and their sub-agent sessions, after
    /// the confirmation. Every session is tried.
    ///
    /// # Errors
    ///
    /// Returns a message naming how many could not be deleted, and the
    /// first reason.
    pub(crate) fn delete_sessions_by_id(&mut self, ids: &[String]) -> Result<(), String> {
        self.for_each_session(ids, "deleted", Self::delete_session_by_id)
    }

    /// Refuses deleting session `id` while it, or any session in its `tree`
    /// (sub-agent, teammate, skill sessions), is running work the tree started:
    /// deleting removes the whole tree, and a running child would keep writing
    /// into it.
    ///
    /// A run that was started *in* a session rather than *by* one is not a child
    /// of it. A job starts its run in a session of its own and names the
    /// scheduler, not the session, as the run's parent, so that run is the tree's
    /// only work in it and [`App::delete_session_by_id_with`] stops it and
    /// deletes rather than refusing - see [`Self::runs_started_elsewhere`].
    /// Refusing instead would strand the row: a scheduled run has no Stop control
    /// of its own, and its session is not the focused view whose Stop button
    /// cancels it.
    ///
    /// Opening such a session changes how its run looks without changing what it
    /// is: the view binds the scheduled run's turn and reports `is_processing`,
    /// which is exactly what a turn the person typed reports. The running check
    /// therefore exempts a session whose only run was started elsewhere - the
    /// delete cancels it just the same - and [`App::close_focused_session`] is
    /// told to close that view by the delete path.
    ///
    /// # Arguments
    ///
    /// * `id` - the session being deleted.
    /// * `tree` - its id and the ids of the sessions a delete removes with it.
    ///
    /// # Errors
    ///
    /// Returns the reason the tree is busy.
    pub(super) fn check_tree_idle(&self, id: &str, tree: &[String]) -> Result<(), String> {
        self.check_tree_idle_with(id, tree, &self.runs_started_elsewhere(tree))
            .map_err(TreeBusy::generic)
    }

    /// [`Self::check_tree_idle`] against a run list the caller already read, so a
    /// delete judges and cancels the same set of runs.
    ///
    /// # Arguments
    ///
    /// * `id` - the session being deleted.
    /// * `tree` - its id and the ids of the sessions a delete removes with it.
    /// * `started_elsewhere` - the runs in the tree that no session in it
    ///   started, as [`Self::runs_started_elsewhere`] reports them.
    ///
    /// # Errors
    ///
    /// Returns the reason the tree is busy.
    fn check_tree_idle_with(
        &self,
        id: &str,
        tree: &[String],
        started_elsewhere: &[(String, String)],
    ) -> Result<(), TreeBusy> {
        // A run not in `started_elsewhere` belongs to the tree itself and must
        // be refused, even when another run in the same session was started
        // elsewhere and is exempt from the refusal.
        let other_run = self.run_of_the_tree(id, started_elsewhere);
        // A turn this window dispatched carries a cancel flag; a run started
        // elsewhere and merely bound to the view does not. So a processing
        // view with a cancel flag is the user's own turn, not the exempt run.
        let own_view_turn = std::iter::once(&self.session)
            .chain(self.background.iter())
            .filter(|v| v.session_id.as_deref() == Some(id))
            .any(|v| v.is_processing && v.cancel_flag.is_some());
        // Both refusals are the same answer, so they are taken together and
        // explained once: what differs is which work is named, and naming it
        // is what turns a refusal into something the reader can act on.
        if (self.session_is_busy(id) && started_elsewhere.is_empty())
            || own_view_turn
            || other_run.is_some()
        {
            return Err(self.tree_busy(id, own_view_turn, other_run));
        }
        let busy = tree
            .iter()
            .skip(1)
            .find(|child| self.session_is_running(child))
            .cloned();
        let child_run = self.child_run_of_the_tree(tree);
        if busy.is_some() || child_run.is_some() {
            return Err(TreeBusy::Child {
                session: busy,
                run: child_run,
            });
        }
        Ok(())
    }

    /// The first run of a sub-session in `tree` that is still live, as the task
    /// and the status it is in.
    ///
    /// # Arguments
    ///
    /// * `tree` - the sessions a delete removes together.
    fn child_run_of_the_tree(
        &self,
        tree: &[String],
    ) -> Option<(String, codemason_agent::task::TaskStatus)> {
        self.active_tasks
            .iter()
            .find(|task| {
                !task.status.is_terminal() && tree.iter().any(|sid| &task.parent_session_id == sid)
            })
            .map(|task| (task.id.clone(), task.status.clone()))
    }

    /// The first run of the session `id` that no session in the tree started
    /// and that is still live, as the task and the status it is in.
    ///
    /// [`App::active_tasks`] is this window's event-driven mirror and the
    /// registry is the live record; the union is what names the run that keeps
    /// the delete from happening whichever of the two knows about it.
    ///
    /// # Arguments
    ///
    /// * `id` - the session being deleted.
    /// * `started_elsewhere` - the runs in the tree that no session in it
    ///   started, which a delete stops instead of refusing.
    fn run_of_the_tree(
        &self,
        id: &str,
        started_elsewhere: &[(String, String)],
    ) -> Option<(String, codemason_agent::task::TaskStatus)> {
        let live = |task: &codemason_agent::task::TaskEntry| {
            !task.status.is_terminal()
                && task.child_session_id == id
                && !started_elsewhere.iter().any(|(tid, _)| *tid == task.id)
        };
        if let Some(task) = self.active_tasks.iter().find(|task| live(task)) {
            return Some((task.id.clone(), task.status.clone()));
        }
        self.session_processor
            .agent_manager
            .get()
            .and_then(|registry| registry.tasks_now().into_iter().find(|task| live(task)))
            .map(|task| (task.id, task.status))
    }

    /// Which work keeps session `id` from being deleted.
    ///
    /// The order is the order the refusal reads best in: what the session is
    /// doing to itself (a compaction, a queued message) before what is running
    /// in it, and the turn last so that a view merely flagged as processing
    /// still has something to say for itself.
    ///
    /// # Arguments
    ///
    /// * `id` - the session whose delete was refused.
    /// * `own_view_turn` - whether a view of it is processing a turn this
    ///   window dispatched.
    /// * `run` - the run of the tree that is still live, when there is one.
    ///
    /// # Returns
    ///
    /// The work that is still there.
    #[must_use]
    fn tree_busy(
        &self,
        id: &str,
        own_view_turn: bool,
        run: Option<(String, codemason_agent::task::TaskStatus)>,
    ) -> TreeBusy {
        let views = || {
            std::iter::once(&self.session)
                .chain(self.background.iter())
                .filter(|v| v.session_id.as_deref() == Some(id))
        };
        // The queued send is checked before the compaction flags, because the
        // ordinary auto-compaction path sets both: the message is waiting *and*
        // the compaction is running, and reporting only the compaction would
        // drop the turn that `poll_compaction_result` dispatches the moment the
        // compaction ends. That turn has to be stopped too, so the advice that
        // names it is the one to show.
        if views().any(|v| v.pending_send_after_compact.is_some()) {
            return TreeBusy::SendQueued;
        }
        if views()
            .any(|v| v.compact_in_progress || v.auto_compact_in_progress || v.compress_in_progress)
        {
            return TreeBusy::Compacting;
        }
        if let Some((task, status)) = run {
            return TreeBusy::Run { task, status };
        }
        if own_view_turn || views().any(|v| v.is_processing) {
            return TreeBusy::Turn;
        }
        // A turn was dispatched and has not started yet: `cancel_flag` is set
        // before `is_processing` moves on `MessageStart`. That is work with a
        // name of its own, and a session in this window looks idle.
        TreeBusy::Dispatching
    }

    /// Refuses a delete for `reason`: on the status line and in the notice
    /// dialog, and returns the reason so the caller reports it unchanged.
    ///
    /// The dialog is the point. A refused delete leaves the session exactly as
    /// it was - the confirmation closes, the row stays, nothing else on the
    /// screen moves - so the reason has to be put where the answer was given.
    /// The status line alone is easy to miss, and a refusal that is not read is
    /// a delete that "did nothing".
    ///
    /// # Arguments
    ///
    /// * `reason` - why the delete did not happen.
    /// * `help` - what the reader can do about it, in the dialog's detail.
    ///
    /// # Returns
    ///
    /// `reason`, unchanged.
    fn refuse_delete(&mut self, reason: String, help: Option<String>) -> String {
        self.status = crate::status_text::session_refused(&reason);
        self.open_notice(
            crate::status_text::DELETE_REFUSED_TITLE,
            reason.clone(),
            help,
        );
        reason
    }

    /// [`Self::refuse_delete`] for a tree that is still working: the reason
    /// names the work, and the session it is about, and the detail says how to
    /// end it.
    ///
    /// The session is named because a selection delete asks about several at
    /// once, and every turn, compaction and queued-send reason says "this
    /// session". Without the subject the reader is told that *something* they
    /// selected is working and left to work out which row to open.
    ///
    /// # Arguments
    ///
    /// * `busy` - the work keeping the session.
    /// * `id` - the session it keeps.
    ///
    /// # Returns
    ///
    /// The reason, for the caller to report.
    fn refuse_tree_busy(&mut self, busy: TreeBusy, id: &str) -> String {
        let reason = format!(
            "cannot delete {}: {}",
            self.delete_subject(id),
            busy.reason()
        );
        self.refuse_delete(reason, Some(busy.help()))
    }

    /// How a delete refusal names session `id`: its title, or `untitled <id>`
    /// when it has none - the same label the confirmation's body uses.
    ///
    /// # Arguments
    ///
    /// * `id` - the session a refusal is about.
    ///
    /// # Returns
    ///
    /// The label to put in front of the reason.
    fn delete_subject(&self, id: &str) -> String {
        match self.session_title(id) {
            title if title.is_empty() => format!("untitled {}", short_session_id(id)),
            title => title,
        }
    }

    /// The tasks still executing in a session of `tree` that no session in that
    /// tree started, as `(task, the session it runs in)`.
    ///
    /// These are the runs a delete stops rather than refuses: a job's
    /// run executes in the session it was given and names the scheduler as its
    /// parent, so nothing in the tree owns it and the tree's own row is the
    /// only place it can be ended from.
    ///
    /// Two populations are read, because neither is complete on its own.
    /// `active_tasks` is this window's event-driven mirror, and a job run's start
    /// event is addressed to the scheduler, not to the session it runs in, so this
    /// window's session-lineage filter drops it - the mirror can be missing the
    /// task until the periodic reconciliation, which is after the delete. The
    /// registry is the live record and knows the task from the moment it is
    /// registered, which is before the run's first event, so the union is what
    /// makes "delete while it runs" reach a run this window never heard about.
    ///
    /// # Arguments
    ///
    /// * `tree` - the sessions a delete removes.
    ///
    /// # Returns
    ///
    /// The tasks to cancel, mirror order first and registry-only runs after.
    fn runs_started_elsewhere(&self, tree: &[String]) -> Vec<(String, String)> {
        let started_elsewhere = |task: &codemason_agent::task::TaskEntry| {
            !task.status.is_terminal()
                && tree.iter().any(|sid| &task.child_session_id == sid)
                && !tree.iter().any(|sid| &task.parent_session_id == sid)
        };
        let mut runs: Vec<(String, String)> = self
            .active_tasks
            .iter()
            .filter(|task| started_elsewhere(task))
            .map(|task| (task.id.clone(), task.child_session_id.clone()))
            .collect();
        if let Some(registry) = self.session_processor.agent_manager.get() {
            for task in registry.tasks_now() {
                if started_elsewhere(&task) && !runs.iter().any(|(id, _)| *id == task.id) {
                    runs.push((task.id.clone(), task.child_session_id.clone()));
                }
            }
        }
        runs
    }

    /// Ask the task registry to cancel `task_id` on the async runtime, logging
    /// a failure against `session` (NFR-008).
    ///
    /// The request is cooperative: the agent loop observes the flag at its next
    /// step boundary, so nothing here waits for the run to stop. A missing
    /// registry or runtime is not an error - the task is not running in this
    /// process, or there is no runtime to dispatch on.
    ///
    /// # Arguments
    ///
    /// * `task_id` - the task to cancel.
    /// * `session` - the session it runs in, for the failure's log line.
    fn dispatch_task_cancel(&self, task_id: &str, session: &str) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let registry = self.session_processor.agent_manager.get().cloned();
        let id = task_id.to_string();
        let session = session.to_string();
        handle.spawn(async move {
            match registry {
                Some(registry) => {
                    if let Err(e) = registry.cancel_agent(&id).await {
                        tracing::warn!(
                            "failed to cancel the run in session {session} (task {id}): {e}"
                        );
                    }
                }
                None => tracing::warn!(
                    "cancel requested for the run in session {session} (task {id}) but no task \
                     registry is live"
                ),
            }
        });
    }

    /// Permanently deletes session `id` and its sub-agent sessions
    /// (SESSIONMENU FR-13). An open session is closed first; a running one, or
    /// one holding a running sub-agent, is refused. Callers ask the user before
    /// calling this.
    ///
    /// A run another component started *in* the session, which is how a
    /// job's run is started, is stopped as part of the delete (see
    /// [`Self::check_tree_idle`]), because deleting the session is the end of
    /// the work it was doing. Cancelling is cooperative, so the delete does not
    /// wait for it.
    ///
    /// # Errors
    ///
    /// Returns a message when the session is running, cannot be closed, or
    /// storage fails.
    pub(crate) fn delete_session_by_id(&mut self, id: &str) -> Result<(), String> {
        self.delete_session_by_id_with(id, false)
    }

    /// [`Self::delete_session_by_id`], also removing the session's worktree and
    /// the branch it had checked out when `delete_worktree` is set.
    ///
    /// The row goes first and the checkout second: a session that could not be
    /// deleted keeps its worktree, because nothing was deleted. A worktree git
    /// refuses - uncommitted changes, a directory deleted by hand, a project
    /// whose checkout is no longer a repository - leaves the session already
    /// gone and says what was kept in the status line, so the delete the person
    /// answered Yes to still happens and the checkout is still listed in the
    /// Cleanup dialog with its reason. The branch is deleted only after its
    /// worktree is gone, since git refuses to delete a branch that is checked
    /// out anywhere.
    ///
    /// # Arguments
    ///
    /// * `id` - the session to delete.
    /// * `delete_worktree` - remove its checkout and branch as well.
    ///
    /// # Errors
    ///
    /// Returns a message when the session is running, cannot be closed, or
    /// storage fails.
    pub(crate) fn delete_session_by_id_with(
        &mut self,
        id: &str,
        delete_worktree: bool,
    ) -> Result<(), String> {
        let checkout = if delete_worktree {
            let worktree = self
                .storage
                .session_checkout(id)
                .map_err(|e| e.to_string())?
                .and_then(|checkout| {
                    let path = checkout.worktree?;
                    Some((PathBuf::from(path), checkout.branch))
                });
            (
                worktree,
                self.storage
                    .session_project_id(id)
                    .map_err(|e| e.to_string())?,
            )
        } else {
            (None, None)
        };
        let tree = match self.storage.session_tree_ids(id) {
            Ok(tree) => tree,
            Err(e) => return Err(self.refuse_delete(e.to_string(), None)),
        };
        // Read once: the runs this delete judges it may proceed despite and the
        // runs it cancels are the same set, not two samples of a moving registry.
        let started_elsewhere = self.runs_started_elsewhere(&tree);
        // The session may have started working between the question and the
        // answer - that is exactly what "confirmed the delete and nothing
        // happened" looked like - so the refusal is explained here too.
        if let Err(busy) = self.check_tree_idle_with(id, &tree, &started_elsewhere) {
            return Err(self.refuse_tree_busy(busy, id));
        }
        // A run started in the tree on someone else's behalf is stopped first:
        // its session is about to go, and its own row is the only place from
        // which it can be ended. Requested before the row is deleted, so the run
        // is told to stop while there is still something for it to stop against.
        let cancelled = !started_elsewhere.is_empty();
        for (task_id, session) in &started_elsewhere {
            self.dispatch_task_cancel(task_id, session);
        }
        if self.session.session_id.as_deref() == Some(id) {
            // The view may be processing because of the run just cancelled; that
            // run is ending, so the view is closeable.
            if let Err(reason) = self.close_focused_session_allowing(cancelled) {
                return Err(self.refuse_delete(reason, None));
            }
        } else if let Some(index) = self.background.position(id) {
            self.background.remove(index);
        }
        let deleted = match self.session_processor.session_manager.delete_session(id) {
            Ok(deleted) => deleted,
            Err(e) => return Err(self.refuse_delete(e.to_string(), None)),
        };
        for gone in &deleted {
            // The tree's other deleted sessions lose their views too: a child
            // that was focused (or parked) must not keep drawing a transcript
            // whose rows are gone.
            if gone != id {
                if self.session.session_id.as_deref() == Some(gone.as_str()) {
                    if let Err(reason) = self.close_focused_session_allowing(cancelled) {
                        return Err(self.refuse_delete(reason, None));
                    }
                } else if let Some(index) = self.background.position(gone) {
                    self.background.remove(index);
                }
            }
            self.forget_session_step_state(gone);
            self.session_processor.loop_store.forget_session(gone);
            self.drop_workflow_drafting_of(gone);
            self.session_processor.adopted_sets().remove(gone);
        }
        self.drop_closed_windows();
        self.persist_open_sessions();
        self.release_unused_projects();
        self.sidebar.dirty = true;
        self.remove_session_checkout(&checkout.0, checkout.1.as_ref());
        Ok(())
    }

    /// Removes the worktree and branch `delete_session_by_id_with` read before
    /// the session row went, reporting anything kept.
    ///
    /// # Arguments
    ///
    /// * `worktree` - the checkout's directory and branch, when the session had
    ///   one.
    /// * `project_id` - the project the checkout belongs to.
    fn remove_session_checkout(
        &mut self,
        worktree: &Option<(PathBuf, Option<String>)>,
        project_id: Option<&String>,
    ) {
        let Some((path, branch)) = worktree else {
            return;
        };
        let Some(project_id) = project_id else {
            self.status = format!(
                "session deleted; its worktree `{}` is kept (no project on record)",
                path.display()
            );
            return;
        };
        let project = match self.project_manager().get(project_id) {
            Ok(Some(project)) => project,
            Ok(None) => {
                self.status = format!(
                    "session deleted; its worktree `{}` is kept (project `{project_id}` is no longer listed)",
                    path.display()
                );
                return;
            }
            Err(e) => {
                self.status = format!(
                    "session deleted; its worktree `{}` is kept: {e}",
                    path.display()
                );
                return;
            }
        };
        // Unforced on purpose: the answer ticked "delete the worktree", not
        // "discard whatever is in it". Work in the checkout keeps it, and the
        // Cleanup dialog offers it again with the reason and its Force box.
        //
        // The checkout's code index is released first: on Windows its open
        // database file inside the worktree would make git's removal fail, and
        // the worktree the person asked to delete would be kept.
        self.release_project_index(&root_of(path));
        match remove_worktree(&self.storage, &project, path, false) {
            Ok(_) => {
                if let Some(branch) = branch
                    && let Err(e) = delete_branch(&project, branch)
                {
                    self.status = format!("session deleted; its branch `{branch}` was kept: {e}");
                }
            }
            Err(reason) => {
                self.status = crate::status_text::session_worktree_kept(&path, &reason);
            }
        }
    }

    /// `/session archive`: archives the focused session and closes it
    /// (FR-08). A running session must be stopped first.
    fn archive_focused_session(&mut self) -> Result<(), String> {
        let id = self.focused_session_id()?;
        let cancelled = self.guard_archive_tree(&id)?;
        self.archive_focused_checked(cancelled)
    }

    /// Archives and closes the focused session once its tree has been checked
    /// by [`Self::guard_archive_tree`]; `cancelled` says a run started in it
    /// elsewhere was cancelled, which makes its processing state closable.
    fn archive_focused_checked(&mut self, cancelled: bool) -> Result<(), String> {
        if self.session.is_processing && !cancelled {
            return Err(crate::status_text::SESSION_BUSY.to_string());
        }
        let id = self.focused_session_id()?;
        self.storage
            .archive_session(&id)
            .map_err(|e| e.to_string())?;
        wake_janitor();
        self.cancel_running_leaders_of(&id);
        if cancelled {
            self.close_focused_session_allowing(true)?;
        } else {
            self.close_focused_session()?;
        }
        self.session_processor.adopted_sets().remove(&id);
        Ok(())
    }

    /// `/session unarchive <query>`: lists an archived session again.
    fn unarchive_session_query(&mut self, query: &str) -> Result<(), String> {
        let id = self.resolve_archived_query(query)?;
        self.storage
            .unarchive_session(&id)
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// `/session list --all`: stored sessions grouped by project, pinned
    /// sessions marked (FR-02).
    fn show_grouped_sessions(&mut self) -> Result<(), String> {
        let groups = self
            .storage
            .list_sessions_grouped()
            .map_err(|e| e.to_string())?;
        let pinned = self
            .storage
            .pinned_session_ids()
            .map_err(|e| e.to_string())?;
        let mut text = String::new();
        for group in &groups {
            text.push_str(&format!(
                "### {} - `{}`\n\n| | Session | Title | Updated |\n|---|---|---|---|\n",
                group.project.name, group.project.worktree
            ));
            for row in &group.sessions {
                text.push_str(&format!(
                    "| {} | `{}` | {} | {} |\n",
                    if pinned.contains(&row.id) { "pin" } else { "" },
                    short_session_id(&row.id),
                    row.title,
                    row.updated_at
                ));
            }
            text.push('\n');
        }
        if groups.is_empty() {
            text.push_str("No stored sessions.");
        }
        self.append_assistant_text(&super::helpers::from_cmd("session list --all", &text));
        Ok(())
    }

    /// `/session list --archived`: archived top-level sessions.
    fn show_archived_sessions(&mut self) -> Result<(), String> {
        let rows: Vec<_> = self
            .storage
            .list_archived_sessions()
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|row| row.parent_id.is_none())
            .collect();
        let mut text = String::from("| Session | Title | Archived |\n|---|---|---|\n");
        for row in &rows {
            text.push_str(&format!(
                "| `{}` | {} | {} |\n",
                short_session_id(&row.id),
                row.title,
                row.archived_at.as_deref().unwrap_or("")
            ));
        }
        self.append_assistant_text(&super::helpers::from_cmd("session list --archived", &text));
        Ok(())
    }

    /// Handles `/session <args>` (help is handled by the slash dispatcher).
    ///
    /// # Arguments
    ///
    /// * `args` - text after `/session`.
    pub(crate) fn handle_session_command(&mut self, args: &str) {
        let (sub, rest) = args
            .split_once(char::is_whitespace)
            .map_or((args, ""), |(s, r)| (s, r.trim()));
        let result = match sub {
            "" | "list" if rest.is_empty() => {
                let list = self.session_list_text();
                self.append_assistant_text(&super::helpers::from_cmd("session list", &list));
                return;
            }
            "list" if rest == "--all" => self.show_grouped_sessions(),
            "list" if rest == "--archived" => self.show_archived_sessions(),
            "list" => Err(format!(
                "unknown list option `{rest}`; use --all or --archived"
            )),
            "rename" if rest.is_empty() => Err("usage: /session rename <title>".to_string()),
            "rename" => self.rename_focused_session(rest),
            "pin" => self.toggle_focused_pin(),
            "archive" => self.archive_focused_session(),
            "unarchive" if rest.is_empty() => {
                Err("usage: /session unarchive <id-or-title>".to_string())
            }
            "unarchive" => self.unarchive_session_query(rest),
            "new" => self.session_new_command(rest),
            "switch" if rest.is_empty() => Err("usage: /session switch <id-or-title>".to_string()),
            "switch" => self.resolve_session_query(rest).and_then(|id| {
                if self.runs_for_a_window() && self.is_current_session(&id) {
                    self.status = "session: this window shows it already".to_string();
                    return Ok(());
                }
                self.switch_to_session(&id)
            }),
            "close" => self.close_focused_session(),
            "unread" => self
                .session_or_focused(rest)
                .and_then(|id| self.toggle_session_unread(&id)),
            "fork" => self
                .session_or_focused(rest)
                .and_then(|id| self.fork_session_by_id(&id)),
            "reset" => self
                .session_or_focused(rest)
                .and_then(|id| self.request_reset_session(&id)),
            "section" => self.handle_section_command(rest),
            "delete" if rest.is_empty() => Err("usage: /session delete <id-or-title>".to_string()),
            "delete" => self
                .resolve_session_query(rest)
                .or_else(|_| self.resolve_archived_query(rest))
                .and_then(|id| self.request_delete_session(&id)),
            other => Err(crate::status_text::subcommand_unknown("session", other)),
        };
        match result {
            Ok(()) if matches!(sub, "close" | "archive") => {
                self.note_main_outcome(MainOutcome::Done);
            }
            Ok(()) => {}
            Err(message) => self.status = crate::status_text::session_refused(message),
        }
        self.sidebar.dirty = true;
    }
}

/// Picks the one session that `query` names among `candidates`.
///
/// An exact id wins; otherwise a candidate matches when its id starts or ends
/// with `query` or its title starts with it (case-insensitive).
///
/// # Arguments
///
/// * `query` - user input: an id, id prefix or suffix, or title prefix.
/// * `candidates` - `(id, title)` pairs to search.
///
/// # Errors
///
/// Returns a message when nothing or more than one session matches.
fn match_session_query(query: &str, candidates: &[(String, String)]) -> Result<String, String> {
    if let Some((id, _)) = candidates.iter().find(|(id, _)| id == query) {
        return Ok(id.clone());
    }
    let lower = query.to_lowercase();
    let matches: Vec<&(String, String)> = candidates
        .iter()
        .filter(|(id, title)| {
            id.starts_with(query)
                || id.ends_with(query)
                || (!title.is_empty() && title.to_lowercase().starts_with(&lower))
        })
        .collect();
    match matches.as_slice() {
        [] => Err(crate::status_text::session_unmatched(query)),
        [(id, _)] => Ok(id.clone()),
        many => Err(format!(
            "`{query}` matches {} sessions: {}",
            many.len(),
            many.iter()
                .map(|(id, _)| short_session_id(id))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// Derives a session title from its first prompt (FR-07).
///
/// Takes the first non-empty line, collapses runs of whitespace, and cuts it
/// at a word boundary so the title is at most 60 characters (a cut is marked
/// with `...`).
///
/// # Arguments
///
/// * `prompt` - the session's first user message.
///
/// # Returns
///
/// The title, or `None` when the prompt has no text.
pub fn title_from_prompt(prompt: &str) -> Option<String> {
    const MAX: usize = 60;
    let line = prompt.lines().map(str::trim).find(|l| !l.is_empty())?;
    let words: Vec<&str> = line.split_whitespace().collect();
    let full = words.join(" ");
    if full.chars().count() <= MAX {
        return Some(full);
    }
    let mut title = String::new();
    for word in words {
        let extra = usize::from(!title.is_empty()) + word.chars().count();
        if title.chars().count() + extra > MAX - 3 {
            break;
        }
        if !title.is_empty() {
            title.push(' ');
        }
        title.push_str(word);
    }
    if title.is_empty() {
        // One word longer than the limit: cut inside it.
        title = line.chars().take(MAX - 3).collect();
    }
    title.push_str("...");
    Some(title)
}
