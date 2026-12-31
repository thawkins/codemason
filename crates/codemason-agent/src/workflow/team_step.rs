//! The Team step: a team of agents that is made from a blueprint.
//!
//! A blueprint is read when the workflow is loaded. A run keeps what was read, so
//! that it does what the person who started it was shown.
//!
//! While the team works, its teammates and tasks are the parts of the step. How the
//! step ends is read from the team itself, not from what its leader says.
//!
//! Dependencies: [`crate::team`], `codemason-workflow` and `codemason-storage`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use codemason_storage::{PartState, WorkflowPartStatus, WorkflowRunRow};
use codemason_workflow::{Exit, Issue, Severity, Step, Workflow};
use serde::{Deserialize, Serialize};

use super::steps::StepResult;
use crate::event::Event;
use crate::session::processor::SessionProcessor;
use crate::team::blueprint::{self, Blueprint};
use crate::team::leader::TEAM_LEADER_AGENT;
use crate::team::store::{find_project_teams_dir, slugify_team_name};
use crate::team::{
    MemberStatus, Task, TaskStatus, TaskStore, TeamConfig, TeamManager, TeamStatus, TeamStore,
};
use crate::tool::TeamManagerInterface as _;

/// Reads the blueprint of each Team step in `steps` of `workflow`.
///
/// # Arguments
///
/// * `workflow` - the workflow, whose own errors are found elsewhere.
/// * `skip` - whether a step is left out, because it has an error already.
/// * `working_dir` - the folder in which the workflow would run.
/// * `is_agent` - whether an agent of this name exists there.
///
/// # Returns
///
/// The blueprints that can be used, by name, and what is wrong or needs attention.
pub(super) fn load_blueprints(
    workflow: &Workflow,
    skip: impl Fn(&str) -> bool,
    working_dir: &Path,
    is_agent: impl Fn(&str) -> bool,
) -> (BTreeMap<String, Blueprint>, Vec<Issue>) {
    let mut found = BTreeMap::new();
    let mut issues = Vec::new();
    for (id, step) in &workflow.steps {
        let Step::Team {
            blueprint: name, ..
        } = step
        else {
            continue;
        };
        if skip(id) {
            continue;
        }
        let mut issue = |severity, message| {
            issues.push(Issue {
                step: Some(id.clone()),
                severity,
                message,
            });
        };
        let blueprint = match read(name, working_dir) {
            Ok(blueprint) => blueprint,
            Err(message) => {
                issue(Severity::Error, message);
                continue;
            }
        };
        let teammates = blueprint.teammates();
        for mate in teammates.iter().filter(|mate| !is_agent(&mate.agent)) {
            let message = format!(
                "blueprint `{name}`: teammate `{}` uses unknown agent `{}`",
                mate.name, mate.agent
            );
            issue(Severity::Error, message);
        }
        // The leader takes a start too.
        let (starts, limit) = (teammates.len() + 1, workflow.limits.agent_starts);
        if starts > limit as usize {
            let message = format!(
                "blueprint `{name}` starts {starts} agents with the leader, and the \
                 workflow may start {limit}"
            );
            issue(Severity::Error, message);
        }
        if teammates.is_empty() {
            let message = format!(
                "blueprint `{name}` lists no teammates; the step fails unless the \
                 leader starts one"
            );
            issue(Severity::Warning, message);
        }
        for tool in blueprint.other_tools() {
            let message = format!(
                "blueprint `{name}` also calls `{tool}`; without an allow rule for \
                 that call the step fails"
            );
            issue(Severity::Warning, message);
        }
        found.insert(name.clone(), blueprint);
    }
    (found, issues)
}

fn read(name: &str, working_dir: &Path) -> Result<Blueprint, String> {
    let Some(place) = blueprint::find(working_dir, name) else {
        let looked = blueprint::searched(working_dir).into_iter();
        let looked: Vec<String> = looked.map(|dir| dir.display().to_string()).collect();
        return Err(format!(
            "blueprint `{name}` was not found; looked in {} and in the folders above \
             the project",
            looked.join(", ")
        ));
    };
    blueprint::read(&place).map_err(|e| format!("blueprint `{name}`: {e}"))
}

/// The name of the team of an attempt of `step`, which is step number `place` of
/// the workflow. No other attempt of any run has it.
pub(super) fn team_name(run_id: &str, place: usize, attempt: u32, step: &str) -> String {
    let run: String = (run_id.chars().filter(char::is_ascii_alphanumeric))
        .take(8)
        .collect();
    slugify_team_name(&format!("wf-{run}-{place}-{attempt}-{step}"))
}

/// The folder of the team `name` of a run in `working_dir`.
pub(super) fn team_dir(working_dir: &Path, name: &str) -> PathBuf {
    find_project_teams_dir(working_dir)
        .unwrap_or_else(|| working_dir.join(".codemason").join("teams"))
        .join(name)
}

/// What a part of a Team step is, as stored with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "part", rename_all = "snake_case")]
pub enum TeamPart {
    /// The agent that leads the team.
    Leader {
        /// The agent it runs as.
        agent: String,
    },
    /// A teammate, of the blueprint or added by the leader.
    Teammate {
        /// Its id in the team.
        id: String,
        /// Its name.
        name: String,
        /// The agent it runs as.
        agent: String,
        /// Its state in the team, as [`MemberStatus::as_str`] writes it.
        state: String,
    },
    /// A task of the team. Its result is the output of the part.
    Task {
        /// Its id in the team.
        id: String,
        /// What is to be done.
        title: String,
        /// The id of the teammate that has it.
        assigned_to: Option<String>,
    },
}

impl TeamPart {
    /// What stays the same while the team works.
    fn key(&self) -> (u8, &str) {
        match self {
            Self::Leader { .. } => (0, ""),
            Self::Teammate { id, .. } => (1, id),
            Self::Task { id, .. } => (2, id),
        }
    }
}

/// A team as its files have it at one moment.
pub(super) struct TeamNow {
    pub(super) config: TeamConfig,
    pub(super) tasks: Vec<Task>,
}

/// Read the team in `dir`.
///
/// # Errors
///
/// When a file of it is missing or cannot be read.
pub(super) fn read_team(dir: &Path) -> anyhow::Result<TeamNow> {
    Ok(TeamNow {
        config: TeamStore::load(dir)?.config,
        tasks: TaskStore::open(dir)?.read()?.tasks,
    })
}

/// Why a team did not do all of its work: the first thing that is missing.
///
/// What the leader says about the work is not asked. That it gave a complete reply
/// is for the caller to check first.
pub(super) fn judge(team: &TeamNow) -> Result<(), String> {
    let members = &team.config.members;
    if members.is_empty() {
        return Err("no teammate started".to_string());
    }
    if let Some(it) = members.iter().find(|it| it.status == MemberStatus::Failed) {
        let why = it.last_spawn_error.as_deref();
        let why = why.map(|why| format!(": {why}")).unwrap_or_default();
        return Err(format!("teammate \"{}\" failed{why}", it.name));
    }
    if let Some(it) = members.iter().find(|it| !is_at_rest(it.status)) {
        return Err(format!("teammate \"{}\" was still working", it.name));
    }
    let mut tasks = (1..).zip(&team.tasks);
    let Some((number, task)) = tasks.find(|(_, task)| task.status != TaskStatus::Completed) else {
        return Ok(());
    };
    let why = match (task.status, task.result.as_deref()) {
        (TaskStatus::Cancelled, Some(why)) => format!(": {why}"),
        (TaskStatus::Cancelled, None) => ": it was cancelled".to_string(),
        _ => String::new(),
    };
    let title = &task.title;
    Err(format!("task {number} \"{title}\" is not completed{why}"))
}

/// Whether a teammate with this status has nothing left to do.
fn is_at_rest(status: MemberStatus) -> bool {
    match status {
        MemberStatus::Idle | MemberStatus::Stopped => true,
        MemberStatus::Spawning
        | MemberStatus::Working
        | MemberStatus::PlanPending
        | MemberStatus::Blocked
        | MemberStatus::Suspended
        | MemberStatus::ShuttingDown
        | MemberStatus::Failed => false,
    }
}

/// The parts of a Team step while its team works.
pub(super) struct TeamParts {
    /// The parts as they were last returned, in the order of their numbers.
    known: Vec<(TeamPart, PartState)>,
    /// Whether [`Self::update`] has returned them all once.
    is_stored: bool,
}

impl TeamParts {
    /// The parts of a team that has only a leader so far.
    pub(super) fn new() -> Self {
        let agent = TEAM_LEADER_AGENT.to_string();
        let mut parts = Self {
            known: Vec::new(),
            is_stored: false,
        };
        parts.set(TeamPart::Leader { agent }, WorkflowPartStatus::Running);
        parts
    }

    /// Note how the team stands and return the parts that changed.
    ///
    /// # Arguments
    ///
    /// * `session` - the session of the leader.
    /// * `team` - the team, once it is made.
    /// * `end` - how the step ends, once nothing of the team goes on.
    pub(super) fn update(
        &mut self,
        session: Option<&str>,
        team: Option<&TeamNow>,
        end: Option<&StepResult>,
    ) -> Vec<PartState> {
        let before = self.known.clone();
        let (_, leader) = &mut self.known[0];
        leader.session_id = session.map(str::to_string);
        if let Some(end) = end {
            leader.reason.clone_from(&end.reason);
            finish(leader, Some(end.exit));
        }
        if let Some(team) = team {
            self.team(team, end.is_some());
        }
        let changed = (self.known.iter().enumerate())
            .filter(|(i, part)| !self.is_stored || before.get(*i) != Some(part));
        let changed = changed.map(|(_, (_, state))| state.clone()).collect();
        self.is_stored = true;
        changed
    }

    /// A new part gets the next number and keeps it.
    fn team(&mut self, team: &TeamNow, is_over: bool) {
        for member in &team.config.members {
            let part = TeamPart::Teammate {
                id: member.agent_id.clone(),
                name: member.name.clone(),
                agent: member.agent_type.clone(),
                state: member.status.as_str().to_string(),
            };
            let exit = match member.status {
                MemberStatus::Failed => Some(Exit::Failed),
                MemberStatus::Stopped => Some(Exit::Done),
                status if is_over => Some(if is_at_rest(status) {
                    Exit::Done
                } else {
                    Exit::Failed
                }),
                _ => None,
            };
            let state = self.set(part, WorkflowPartStatus::Running);
            state.session_id.clone_from(&member.session_id);
            state.reason.clone_from(&member.last_spawn_error);
            finish(state, exit);
        }
        for task in &team.tasks {
            let part = TeamPart::Task {
                id: task.id.clone(),
                title: task.title.clone(),
                assigned_to: task.assigned_to.clone(),
            };
            let status = match task.status {
                TaskStatus::Pending => WorkflowPartStatus::Pending,
                TaskStatus::InProgress if is_over => WorkflowPartStatus::Interrupted,
                TaskStatus::InProgress => WorkflowPartStatus::Running,
                TaskStatus::Completed => WorkflowPartStatus::Finished,
                TaskStatus::Cancelled => WorkflowPartStatus::Cancelled,
            };
            let state = self.set(part, status);
            let is_cancelled = task.status == TaskStatus::Cancelled;
            let text = task.result.clone();
            (state.output, state.reason) = if is_cancelled {
                (None, text)
            } else {
                (text, None)
            };
            finish(
                state,
                (task.status == TaskStatus::Completed).then_some(Exit::Done),
            );
        }
    }

    /// The state of `part`, which is new or takes the place of what it was before.
    fn set(&mut self, part: TeamPart, status: WorkflowPartStatus) -> &mut PartState {
        // INTENTIONAL: text alone, which always becomes JSON.
        let item = serde_json::to_string(&part).unwrap_or_default();
        let known = self.known.iter().position(|(it, _)| it.key() == part.key());
        let place = known.unwrap_or(self.known.len());
        let state = PartState {
            // At most a few teammates and the tasks of one list.
            number: u32::try_from(place + 1).unwrap_or(u32::MAX),
            item,
            status,
            exit: None,
            output: None,
            reason: None,
            session_id: None,
        };
        if place == self.known.len() {
            self.known.push((part, state));
        } else {
            self.known[place] = (part, state);
        }
        &mut self.known[place].1
    }
}

fn finish(state: &mut PartState, exit: Option<Exit>) {
    if let Some(exit) = exit {
        state.status = WorkflowPartStatus::Finished;
        state.exit = Some(exit.as_str().to_string());
    }
}

/// Stop the team in `dir` and remove it, as `team_cleanup` does for a leader.
///
/// Failures are logged. What is left is removed when the run is resumed or
/// cancelled, or when its session is deleted.
pub(super) async fn remove_team(processor: &Arc<SessionProcessor>, dir: &Path) {
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    let manager = processor.team_managers.get(&name);
    let manager = manager.filter(|manager| manager.manages(dir));
    let read = {
        let dir = dir.to_path_buf();
        tokio::task::spawn_blocking(move || TeamStore::load(&dir).map(|store| store.config))
    };
    let loaded = match read.await {
        Ok(result) => result,
        Err(e) => Err(e.into()),
    };
    let config = match loaded {
        Ok(config) => Some(config),
        // Someone else has removed it: telling its teammates would make it again.
        _ if !dir.exists() => None,
        Err(e) => return unreadable(processor, manager, dir, &name, &e).await,
    };
    if let Some(manager) = manager {
        if config.is_some()
            && let Err(e) = manager.shutdown_all().await
        {
            tracing::warn!(team = %name, error = %e, "teammates were not told to stop");
        }
        processor.team_managers.remove_if(&manager);
    }
    let Some(config) = config else {
        return;
    };
    if let Some(agents) = processor.agent_manager.get() {
        // What teammates started in the background.
        for session in config
            .members
            .iter()
            .filter_map(|it| it.session_id.as_ref())
        {
            agents.cancel_tree(session).await;
        }
    }
    let removed = {
        let dir = dir.to_path_buf();
        tokio::task::spawn_blocking(move || discard(&dir))
    };
    match removed.await {
        Ok(Ok(())) => processor.event_bus.publish(Event::TeamCleanedUp {
            session_id: config.lead_session_id,
            team_name: config.name,
        }),
        Ok(Err(e)) => left(dir, &e),
        Err(e) => left(dir, &e.into()),
    }
}

/// Stop the teammates of a team whose config cannot be read, and unbind its manager.
///
/// The folder stays: without its config nothing can say which run it belongs to.
/// What runs must still stop, or a cancel leaves it working.
async fn unreadable(
    processor: &Arc<SessionProcessor>,
    manager: Option<Arc<TeamManager>>,
    dir: &Path,
    name: &str,
    error: &anyhow::Error,
) {
    if let Some(manager) = manager {
        if let Err(e) = manager.shutdown_all().await {
            tracing::warn!(team = %name, error = %e, "teammates were not told to stop");
        }
        processor.team_managers.remove_if(&manager);
    }
    left(dir, error);
}

fn left(dir: &Path, error: &anyhow::Error) {
    tracing::warn!(dir = %dir.display(), error = %error, "a team of a workflow was not removed");
}

/// Delete the files of a team, to which nothing may be added from here on.
fn discard(dir: &Path) -> anyhow::Result<()> {
    TeamStore::update(dir, |config| {
        config.status = TeamStatus::Disbanded;
        Ok(())
    })?;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// The folders of the teams that `run` has made and that are still there.
fn teams_of(run: &WorkflowRunRow) -> Vec<PathBuf> {
    if run.blueprints_json.is_none() {
        return Vec::new();
    }
    let teams = find_project_teams_dir(Path::new(&run.working_dir));
    let entries = teams.and_then(|teams| std::fs::read_dir(teams).ok());
    let dirs = entries.into_iter().flatten().flatten().map(|it| it.path());
    dirs.filter(|dir| {
        TeamStore::load(dir)
            .is_ok_and(|store| store.config.workflow_run.as_deref() == Some(run.id.as_str()))
    })
    .collect()
}

/// Stop and remove every team that `run` has left, and no other team.
///
/// For a run that has no runner, or one whose runner has started nothing yet.
pub(super) async fn remove_teams_of(processor: &Arc<SessionProcessor>, run: &WorkflowRunRow) {
    let teams = {
        let run = run.clone();
        tokio::task::spawn_blocking(move || teams_of(&run))
    };
    match teams.await {
        Ok(teams) => {
            for dir in teams {
                remove_team(processor, &dir).await;
            }
        }
        Err(e) => tracing::warn!(run = %run.id, error = %e, "teams were not looked for"),
    }
}

/// Delete the files of every team that `run` has left. For a run whose session is
/// deleted: whoever still worked in it was stopped before.
pub(crate) fn discard_teams_of(run: &WorkflowRunRow) {
    for dir in teams_of(run) {
        if let Err(e) = discard(&dir) {
            left(&dir, &e);
        }
    }
}
