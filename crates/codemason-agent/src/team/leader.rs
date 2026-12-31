//! Launching a `team-leader` sub-agent for a team an entry point creates.
//!
//! `/team create`, `/swarm` and other non-tool entry points never make the
//! primary session a team lead. They call [`launch_leader_for_team_with_seed`]
//! (or [`launch_leader_for_team`]), which creates a `team-leader` child
//! session of the primary, creates the team with that session as lead, binds
//! the team's [`TeamManager`] in the processor's registry, runs the entry
//! point's seeding, and only then starts the leader as an ordinary background
//! (non-detached) task, so its summary reaches the primary like any
//! background `new_agent` result and `list_agents` / `wait_agents` see it.
//!
//! Depends on [`crate::task::AgentManager`] (the background spawn path),
//! [`super::store::TeamStore`], [`super::manager::TeamManager`] and
//! [`super::swarm::SYNTHESIS_SYSTEM_PROMPT`].

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context as _;

use crate::agent::{ModelRef, ToolLimit};
use crate::session::permissions::AgentRules;
use crate::session::processor::SessionProcessor;
use crate::task::{AgentManager, TaskResult};
use crate::tool::team_create::seed_from;
use crate::tool::{TeamManagerInterface, ToolContext};

use super::blueprint::Blueprint;
use super::manager::{SpawnGate, TeamManager};
use super::store::{TeamStore, find_project_teams_dir, is_home_folder};

/// Name of the built-in agent a leader launch runs.
pub(crate) const TEAM_LEADER_AGENT: &str = "team-leader";

/// The outcome of [`launch_leader_for_team`].
#[derive(Debug, Clone)]
pub struct LeaderLaunch {
    /// The leader's child session id; also the team's `lead_session_id`.
    pub leader_session_id: String,
    /// The background task id the parent session waits on.
    pub task_id: String,
    /// The created team's name.
    pub team_name: String,
}

/// What an entry point's seeding step receives: the team exists, led by the
/// leader session, and its manager is bound; the leader has not started.
#[derive(Clone)]
pub struct LeaderSeed {
    /// The leader's child session id (the team's lead).
    pub leader_session_id: String,
    /// The created team's directory.
    pub team_dir: PathBuf,
    /// The team's bound runtime, for spawning teammates.
    pub manager: Arc<TeamManager>,
}

impl std::fmt::Debug for LeaderSeed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LeaderSeed")
            .field("leader_session_id", &self.leader_session_id)
            .field("team_dir", &self.team_dir)
            .field("team_name", &self.manager.team_name)
            .finish()
    }
}

/// Create `team_name` with a new `team-leader` sub-agent as its lead and
/// start that leader in the background, with no seeding step.
///
/// See [`launch_leader_for_team_with_seed`].
///
/// # Errors
///
/// As [`launch_leader_for_team_with_seed`].
pub async fn launch_leader_for_team(
    agent_manager: &AgentManager,
    parent_session_id: &str,
    working_dir: &Path,
    team_name: &str,
    task: &str,
    model: Option<ModelRef>,
) -> anyhow::Result<LeaderLaunch> {
    launch_leader_for_team_with_seed(
        agent_manager,
        parent_session_id,
        working_dir,
        team_name,
        task,
        model,
        |_| std::future::ready(Ok(())),
    )
    .await
}

/// Create `team_name` with a new `team-leader` sub-agent as its lead, run
/// `seed`, then start that leader in the background.
///
/// The leader's child session (`SessionKind::Subagent`, parent
/// `parent_session_id`) is created first; the team is then created in
/// `working_dir` (project-local) with that session as lead, its manager is
/// bound, and `seed` runs (blueprint seeding, swarm members and tasks), all
/// before the leader's first step, so the leader's first `team_wait` already
/// sees its teammates. The leader then runs `task`.
///
/// # Arguments
///
/// * `agent_manager` - the background task registry the leader runs in.
/// * `parent_session_id` - the session that receives the leader's result.
/// * `working_dir` - the project directory the team and leader live in.
/// * `team_name` - the team to create; a taken name is refused.
/// * `task` - the leader's task prompt.
/// * `model` - optional model for the leader and its teammates.
/// * `seed` - the entry point's seeding step.
///
/// # Errors
///
/// The background concurrency-limit refusal, a session-creation failure, the
/// team-creation failure (for example a taken name), or the seeding error.
/// On a team-creation or seeding failure no task is registered and the leader
/// session is deleted; a team whose seeding failed is shut down, unbound and
/// removed.
pub async fn launch_leader_for_team_with_seed<S, Fut>(
    agent_manager: &AgentManager,
    parent_session_id: &str,
    working_dir: &Path,
    team_name: &str,
    task: &str,
    model: Option<ModelRef>,
    seed: S,
) -> anyhow::Result<LeaderLaunch>
where
    S: FnOnce(LeaderSeed) -> Fut,
    Fut: Future<Output = anyhow::Result<()>>,
{
    let model_override = model
        .as_ref()
        .map(|m| format!("{}/{}", m.provider_id, m.model_id));
    let processor = agent_manager.processor();
    let entry = agent_manager
        .spawn_background_with_setup(
            parent_session_id,
            TEAM_LEADER_AGENT,
            task,
            model_override.as_deref(),
            working_dir,
            None,
            |leader_session_id| async move {
                let team = NewTeam {
                    name: team_name,
                    leader_session_id,
                    working_dir,
                    model,
                    workflow: None,
                };
                create_led_team(processor, team, seed).await
            },
        )
        .await?;
    Ok(LeaderLaunch {
        leader_session_id: entry.child_session_id.clone(),
        task_id: entry.id.clone(),
        team_name: team_name.to_string(),
    })
}

/// A team to make for a leader that has not started.
struct NewTeam<'a> {
    name: &'a str,
    leader_session_id: String,
    working_dir: &'a Path,
    /// The model of teammates that have none of their own.
    model: Option<ModelRef>,
    /// The run of the workflow that the team is for, and what limits its size.
    workflow: Option<(&'a str, Arc<dyn SpawnGate>)>,
}

/// Create the project-local `team`, bind its manager and run `seed`.
///
/// # Errors
///
/// The team-creation failure or the seeding error. Nothing is left of the team.
async fn create_led_team<S, Fut>(
    processor: &Arc<SessionProcessor>,
    team: NewTeam<'_>,
    seed: S,
) -> anyhow::Result<()>
where
    S: FnOnce(LeaderSeed) -> Fut,
    Fut: Future<Output = anyhow::Result<()>>,
{
    let name = team.name;
    let store = TeamStore::create(name, &team.leader_session_id, team.working_dir, true)?;
    let mut manager = TeamManager::new(
        store.config.name.clone(),
        team.leader_session_id.clone(),
        store.dir.clone(),
        Arc::clone(processor),
        processor.event_bus.clone(),
    );
    manager.active_model = team.model;
    let run_id = team.workflow.map(|(run_id, gate)| {
        manager.spawn_gate = Some(gate);
        run_id.to_string()
    });
    let manager = manager.into_arc();
    let made = async {
        if run_id.is_some() {
            TeamStore::update(&store.dir, |config| {
                config.workflow_run = run_id;
                Ok(())
            })?;
        }
        // The team was just created exclusively, so no live manager can be bound for
        // it yet, unless it is of a team in another folder.
        let bound = processor.team_managers.bind(Arc::clone(&manager));
        bound.map_err(|_| anyhow::anyhow!("team '{name}' already has a live runtime bound"))?;
        manager.clone().start_watchdog();
        seed(LeaderSeed {
            leader_session_id: team.leader_session_id,
            team_dir: store.dir.clone(),
            manager: Arc::clone(&manager),
        })
        .await
        .with_context(|| format!("seeding team '{name}' failed"))
    };
    let made = made.await;
    if made.is_err() {
        discard_unseeded_team(processor, &manager, &store.dir).await;
    }
    made
}

/// What [`run_workflow_team`] runs.
pub struct WorkflowTeam<'a> {
    /// The run that the team belongs to.
    pub run_id: &'a str,
    /// The name of the new team.
    pub name: &'a str,
    /// Its teammates and tasks, which the person who started the run was shown.
    pub blueprint: &'a Blueprint,
    /// The work, given to the leader and to every teammate.
    pub context: &'a str,
    /// The model of the leader, and of teammates that have none of their own.
    pub model: Option<&'a str>,
    /// The time limit of the leader, with the start of the team.
    pub timeout_secs: u64,
    /// Asked before each start of a teammate.
    pub gate: Arc<dyn SpawnGate>,
}

impl std::fmt::Debug for WorkflowTeam<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkflowTeam")
            .field("run_id", &self.run_id)
            .field("name", &self.name)
            .field("blueprint", &self.blueprint.name)
            .finish_non_exhaustive()
    }
}

/// Create `team` below `parent_session_id`, start the teammates of its blueprint
/// and run its leader to the end.
///
/// The team is still there afterwards, with its tasks: the caller removes it. That
/// also holds when this future is dropped.
///
/// # Arguments
///
/// * `agent_manager` - runs the leader.
/// * `parent_session_id` - the session of the run.
/// * `working_dir` - the folder of the run.
/// * `team` - what to run.
/// * `on_start` - receives the leader's session before the team is made.
///
/// # Errors
///
/// When the leader fails or runs out of time, or when the team does not get all of
/// its blueprint. No leader has run and no team is left in the last case.
pub async fn run_workflow_team(
    agent_manager: &AgentManager,
    parent_session_id: &str,
    working_dir: &Path,
    team: &WorkflowTeam<'_>,
    on_start: impl FnOnce(&str) + Send,
) -> anyhow::Result<TaskResult> {
    // A home folder is never a project: a `.codemason/` made in it would not be
    // found. Refused before the leader session is made, so nothing is started.
    if find_project_teams_dir(working_dir).is_none() && is_home_folder(working_dir) {
        anyhow::bail!(
            "a Team step needs a project folder: run the workflow in a project, not in your home folder"
        );
    }
    let processor = agent_manager.processor();
    let task = workflow_leader_task(team.name, team.context);
    // `team_cleanup` would delete the task list that decides how the step ends.
    let tools: Vec<&str> = (ToolLimit::TeamLeader.tools().into_iter().flatten())
        .filter(|tool| !matches!(*tool, "team_create" | "team_cleanup"))
        .collect();
    let setup = |leader_session_id: String| async move {
        let ctx = leader_context(agent_manager, &leader_session_id, working_dir, team.model);
        let ctx = ctx.await?;
        if find_project_teams_dir(working_dir).is_none() {
            // The blueprint can be one of the user, for any folder.
            std::fs::create_dir_all(working_dir.join(".codemason"))?;
        }
        let new = NewTeam {
            name: team.name,
            leader_session_id,
            working_dir,
            model: ctx.active_model.clone(),
            workflow: Some((team.run_id, Arc::clone(&team.gate))),
        };
        create_led_team(processor, new, |leader| async move {
            let ctx = ToolContext {
                team_manager: Some(Arc::clone(&leader.manager) as Arc<dyn TeamManagerInterface>),
                ..ctx
            };
            seed_from(team.blueprint, &leader, team.context, &ctx).await
        })
        .await
    };
    agent_manager
        .spawn_sync_with_setup(
            parent_session_id,
            TEAM_LEADER_AGENT,
            &task,
            team.model,
            working_dir,
            Some(team.timeout_secs),
            Some(&tools),
            on_start,
            setup,
        )
        .await
}

/// The context in which a workflow applies the blueprint of a team, as the session
/// of its leader and with the rules that the leader's turns will have.
///
/// The leader's tool limit is not noted here, its first turn does that: the person's
/// workflow applies the blueprint, not the leader, so a rule that allows a shell
/// command counts as it does for a command step.
async fn leader_context(
    agent_manager: &AgentManager,
    session_id: &str,
    working_dir: &Path,
    model: Option<&str>,
) -> anyhow::Result<ToolContext> {
    let processor = agent_manager.processor();
    let rules = processor.job_rules(session_id).await?;
    let config = processor.config_under(rules.as_ref());
    let agent = crate::agent::resolve_agent_with_customs(TEAM_LEADER_AGENT, &config, working_dir)?;
    let tool_registry = processor.tool_registry_under(working_dir, rules.as_ref());
    let own = AgentRules::for_agent(&config, &agent, working_dir);
    let sets = tool_registry.adopted_sets();
    sets.set_agent_rules(session_id, own.map(Arc::new));
    let model = agent_manager.resolve_subagent_model(
        TEAM_LEADER_AGENT,
        model,
        working_dir,
        &config,
        "team leader",
    );
    Ok(ToolContext {
        session_id: session_id.to_string(),
        working_dir: working_dir.to_path_buf(),
        event_bus: processor.event_bus.clone(),
        storage: Some(processor.session_manager.storage().clone()),
        agent_manager: processor.agent_manager.get().cloned(),
        active_model: model.as_deref().and_then(ModelRef::split_slash_or_colon),
        provider_registry: Some(processor.provider_registry.clone()),
        team_context: None,
        team_manager: None,
        code_index: processor.code_index_for(working_dir),
        bg_service: processor.bg_service.get().cloned(),
        spec_manager: processor.spec_manager.get().cloned(),
        active_spec_id: None,
        allowed_roots: (config.dirs.allowed_roots.iter().map(PathBuf::from)).collect(),
        config: Some(config),
        cached_team_dir: Arc::default(),
        agent_role: crate::agent::AgentRole::TeamLeader,
        user_input_pending: None,
        permission_checker: Some(processor.checker_under(rules.as_ref())),
        read_timestamps: processor.read_timestamps.clone(),
        canonical_cache: Arc::new(codemason_tools_core::CanonicalPathCache::new()),
        tool_registry,
    })
}

/// Tear down a team whose seeding failed: stop its teammates, unbind its
/// manager and remove its directory. Failures are logged; the seeding error
/// is what the caller reports.
async fn discard_unseeded_team(
    processor: &SessionProcessor,
    manager: &Arc<TeamManager>,
    team_dir: &Path,
) {
    if let Err(e) = manager.shutdown_all().await {
        tracing::warn!(team = %manager.team_name, error = %e,
            "failed to stop the teammates of an unseeded team");
    }
    processor.team_managers.remove_if(manager);
    if let Err(e) = std::fs::remove_dir_all(team_dir) {
        tracing::warn!(team = %manager.team_name, error = %e,
            "failed to remove the directory of an unseeded team");
    }
}

/// Cancel the running leader task that leads a team, found by the team's
/// `lead_session_id`.
///
/// # Returns
///
/// `true` when a non-terminal task owning `lead_session_id` was found and
/// cancelled.
pub async fn cancel_leader_for_session(
    agent_manager: &AgentManager,
    lead_session_id: &str,
) -> bool {
    let task_id = agent_manager
        .tasks_snapshot()
        .await
        .into_iter()
        .find(|t| t.child_session_id == lead_session_id && !t.status.is_terminal())
        .map(|t| t.id);
    let Some(task_id) = task_id else {
        return false;
    };
    match agent_manager.cancel_agent(&task_id).await {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!(task = %task_id, error = %e, "failed to cancel a team leader");
            false
        }
    }
}

/// The leader task for a team an entry point has already created and seeded.
///
/// The leader must not call `team_create`; it goes straight to `team_wait`,
/// follows up on stuck or incomplete work, calls `team_cleanup` and returns
/// a summary.
#[must_use]
pub fn leader_task_for_existing_team(team_name: &str, context: &str) -> String {
    format!(
        "You lead team '{team_name}'. It already exists and its teammates are seeded, \
         so do NOT call `team_create`.\n\n\
         1. Call `team_wait` to block until every teammate is idle.\n\
         2. Read `team_status` and the teammates' outputs.\n\
         3. Re-assign work or shut down teammates that are stuck or incomplete, then \
         wait again.\n\
         4. When you have what your summary needs, call `team_cleanup`.\n\n\
         Your final message is a concise summary: the results, the files written, and \
         any unresolved items.\n\nContext: {context}"
    )
}

/// The leader task for a team that a step of a workflow has made.
///
/// The workflow reads the task list when the leader ends and then removes the team,
/// so nothing here is about cleaning up.
#[must_use]
pub fn workflow_leader_task(team_name: &str, context: &str) -> String {
    format!(
        "You lead team '{team_name}' for one step of a workflow. It already exists and its \
         teammates have started, so do NOT create a team.\n\n\
         1. Call `team_wait` to block until every teammate is idle.\n\
         2. Read `team_status`, `team_task_list` and the teammates' outputs.\n\
         3. If a teammate is stuck or a task is not completed, re-assign the work or message \
         the teammate, then wait again.\n\
         4. Stop when every task is completed and every teammate is idle. The step fails if a \
         task is left open or cancelled, or if a teammate failed or still works.\n\n\
         Your final message is what the next step of the workflow reads: a concise summary of \
         the results, the files written, and any unresolved items.\n\nContext: {context}"
    )
}

/// The leader task for a `/swarm` team: a passive supervisor that waits
/// until no subtask can make further progress (failed or cancelled tasks,
/// tasks whose teammate stopped before completing them, and tasks blocked
/// only on any of these, count as finished), synthesises one answer
/// to the goal naming what failed or never ran, and cleans up.
///
/// The swarm's frontend keeps unblocking dependent members, so the leader
/// must not re-assign work or shut teammates down; it carries the synthesis
/// guidance of [`super::swarm::SYNTHESIS_SYSTEM_PROMPT`].
#[must_use]
pub fn leader_task_for_swarm(team_name: &str, goal: &str) -> String {
    format!(
        "You lead swarm team '{team_name}'. It already exists: each teammate owns one \
         pre-assigned subtask, so do NOT call `team_create`, do NOT re-assign tasks and \
         do NOT call `team_shutdown_teammate`. A `Blocked` or parked teammate is waiting \
         on its dependencies; it is started automatically when they complete.\n\n\
         1. Call `team_wait`, then check `team_task_list` and `team_status`. Keep calling \
         `team_wait` while any task can still make progress. A task counts as finished \
         when it is completed, failed or cancelled. So does a task that depends, \
         directly or through other tasks, on a failed or cancelled one: it will never run. \
         A task whose teammate \
         is `Stopped` before completing it counts as failed. When no task can \
         make further progress, stop waiting.\n\
         2. Synthesise the final answer from the subtasks that completed, following this \
         guidance:\n{synthesis}\n\
         State clearly which subtasks failed and which never ran. A cancelled subtask whose \
         `team_task_list` entry says `Gave up:` could not be done by its teammate: report the \
         reason.\n\
         3. Call `team_cleanup`.\n\n\
         Your final message is that answer.\n\nGoal: {goal}",
        synthesis = super::swarm::SYNTHESIS_SYSTEM_PROMPT
    )
}
