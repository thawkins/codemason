//! Advancing one workflow run.
//!
//! A [`Runner`] owns a run through the token stored with it, and storage
//! refuses its writes once the token is gone. The rules engine ([`RunState`])
//! is fed only finished steps read back from storage in finish order, so a
//! live run and a resumed one follow the same path.
//!
//! Each turn of the loop starts with a heartbeat. It is what notices a lost
//! run, a cancel request and the time limit, so nothing is read, started or
//! ended on older knowledge than that. A step is recorded first, checked with
//! another heartbeat and only then run: a cancel stored before the step was
//! recorded always wins.
//!
//! A For each step runs nothing itself: its items are started, stored and stopped
//! as steps are, and each takes one of the places that `parallel` of the run gives.
//!
//! A Condition step is answered at once by the runner itself. It takes no place.
//!
//! A Team step is one place too, whatever its team does. The runner only watches
//! the team: it stores what the team is doing as the parts of the step, judges the
//! team when its leader ends and then removes it.
//!
//! Steps run in a [`JoinSet`], so waiting for an agent, a permission or a turn
//! among the agents of this process never holds up the loop.
//!
//! When storage keeps failing, the runner stops its steps and leaves the run
//! as it is. Its heartbeat then grows old and the run can be resumed.
//!
//! Dependencies: [`super::steps`] (running a step), [`super::progress`]
//! (rules and templates), `codemason-storage` (run records).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use codemason_storage::{
    AgentStart, PartState, SessionKind, Storage, WorkflowPart, WorkflowPartRow, WorkflowRunRow,
    WorkflowRunStatus, WorkflowStepStatus,
};
use codemason_workflow::items::parse_items;
use codemason_workflow::{Exit, Outcome, Role, Step};
use futures::future::BoxFuture;
use serde_json::Value;
use tokio::sync::{Mutex, OwnedMutexGuard, OwnedSemaphorePermit, Semaphore, oneshot, watch};
use tokio::task::{Id, JoinError, JoinSet};
use tokio::time::MissedTickBehavior;

use super::desktop_run::{self, DesktopWork};
use super::items::{self, ItemStep};
use super::live::LiveRun;
use super::progress::Progress;
use super::steps::{
    AGENT_TIMEOUT_SECS, AgentFailure, CommandEnd, CommandItem, NO_AGENTS, StepEnv, StepResult,
    run_agent, run_command, run_role_check, run_team,
};
use super::team_step::{self, TeamParts};
use crate::event::Event;
use crate::session::processor::SessionProcessor;
use crate::task::{AgentManager, TaskResult};
use crate::team::blueprint::Blueprint;
use crate::team::leader::WorkflowTeam;
use crate::team::manager::SpawnGate;

/// How long steps that were told to stop may take before they are aborted.
const STOP_WAIT: Duration = Duration::from_secs(10);

/// How often steps that are still running are told to stop again. An agent
/// that was just being registered misses the first time.
const STOP_AGAIN: Duration = Duration::from_millis(250);

/// How often a storage operation is tried, one tick apart.
const STORAGE_TRIES: u32 = 3;

const AGENT_LIMIT: &str = "agent limit reached";
const COST_LIMIT: &str = "cost limit reached";

/// How often a runner reports being alive, and when others count it as gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    /// Time between two heartbeats, which also notice decisions and cancels.
    pub tick: Duration,
    /// Age of the last heartbeat after which a run has no owner any more.
    pub stale_after: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(2),
            stale_after: Duration::from_secs(60),
        }
    }
}

/// Why a runner stopped advancing a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunEnd {
    /// Every path of the workflow ended successfully.
    Completed,
    /// The run failed.
    Failed {
        /// The step that failed it, or the limit that was reached.
        reason: String,
    },
    /// Someone cancelled the run.
    Cancelled,
    /// Only approvals remain; a decision continues the run.
    Waiting,
    /// This runner can no longer prove that it owns the run: another took
    /// over, or storage kept failing. It stopped its steps and did not end the
    /// run, which another runner is advancing or which can be resumed.
    LostOwnership,
    /// The runner panicked. Nothing was recorded or said, so the run stays
    /// stored as running with a heartbeat that grows old, and can be resumed
    /// once it counts as interrupted.
    Panicked,
}

/// Milliseconds since the epoch, the time format of the run records.
pub(super) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// A run and the proof that this runner owns it.
struct OwnedRun {
    processor: Arc<SessionProcessor>,
    /// The run as it was when this runner took it over.
    row: WorkflowRunRow,
    /// Proves to storage that this runner owns the run.
    token: String,
    tick: Duration,
}

impl OwnedRun {
    /// Run a storage operation, trying again when it fails.
    ///
    /// # Errors
    ///
    /// The last error, after [`STORAGE_TRIES`] tries.
    async fn store<T: Send + 'static>(
        self: &Arc<Self>,
        op: impl Fn(&Storage, &Self) -> anyhow::Result<T> + Send + Sync + 'static,
    ) -> anyhow::Result<T> {
        let op = Arc::new(op);
        let mut tries = 1;
        loop {
            let (this, once) = (Arc::clone(self), Arc::clone(&op));
            match self.processor.storage_op(move |s| once(s, &this)).await {
                Ok(value) => return Ok(value),
                Err(e) if tries < STORAGE_TRIES => {
                    tracing::warn!(run = %self.row.id, error = %e, "workflow storage failed; retrying");
                    tries += 1;
                    tokio::time::sleep(self.tick).await;
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// Record the session an attempt, or its item, runs in and tell the frontends.
    ///
    /// Returns `false` when the run was lost.
    async fn record_session(
        self: &Arc<Self>,
        step: &str,
        attempt: u32,
        item: Option<u32>,
        session_id: &str,
    ) -> anyhow::Result<bool> {
        let (id, session) = (step.to_string(), session_id.to_string());
        let owned = self
            .store(move |s, run| match item {
                Some(number) => {
                    let part = run.part(&id, attempt, number);
                    s.set_workflow_part_session(&part, &run.token, &session)
                }
                None => {
                    s.set_workflow_step_session(&run.row.id, &run.token, &id, attempt, &session)
                }
            })
            .await?;
        if owned {
            let status = WorkflowStepStatus::Running.as_str();
            match item {
                Some(number) => self.publish_item(step, number, Some(session_id), status),
                None => self.publish(Some(step), Some(session_id), status, None),
            }
        }
        Ok(owned)
    }

    fn publish(
        &self,
        step: Option<&str>,
        session: Option<&str>,
        status: &str,
        message: Option<&str>,
    ) {
        publish_update(&self.processor, &self.row, step, session, status, message);
    }

    /// Tell the frontends that an item of `step` changed.
    fn publish_item(&self, step: &str, number: u32, session: Option<&str>, status: &str) {
        let (item, step) = (Some(number), Some(step));
        publish(
            &self.processor,
            &self.row,
            step,
            item,
            session,
            status,
            None,
        );
    }

    fn part<'a>(&'a self, step: &'a str, attempt: u32, number: u32) -> WorkflowPart<'a> {
        WorkflowPart {
            run_id: &self.row.id,
            step,
            attempt,
            number,
        }
    }
}

/// Tell the frontends of this process that a run, or one of its steps, changed.
///
/// # Arguments
///
/// * `step` - the step that changed; `None` for the run itself.
/// * `session` - the session of the step, once it has one.
/// * `status` - a run status, or the status or exit of the step.
/// * `message` - the text of an approval, or a reason.
pub(super) fn publish_update(
    processor: &SessionProcessor,
    run: &WorkflowRunRow,
    step: Option<&str>,
    session: Option<&str>,
    status: &str,
    message: Option<&str>,
) {
    publish(processor, run, step, None, session, status, message);
}

/// [`publish_update`], or the change of one `item` of the step.
fn publish(
    processor: &SessionProcessor,
    run: &WorkflowRunRow,
    step: Option<&str>,
    item: Option<u32>,
    session: Option<&str>,
    status: &str,
    message: Option<&str>,
) {
    let starter = run.starter_session_id.as_ref();
    processor.event_bus.publish(Event::WorkflowRunUpdated {
        session_id: starter.unwrap_or(&run.run_session_id).clone(),
        run_id: run.id.clone(),
        run_session_id: run.run_session_id.clone(),
        workflow: run.name.clone(),
        step_id: step.map(str::to_string),
        step_session_id: session.map(str::to_string),
        item,
        status: status.to_string(),
        message: message.map(str::to_string),
    });
}

/// What a run may still use of its limits, for its runner and its teams.
struct Budget {
    run: Arc<OwnedRun>,
    most_starts: u32,
    most_usd: Option<f64>,
    /// The agents started so far. Held from the question whether one more may start
    /// until it is recorded.
    starts: Arc<Mutex<u32>>,
    /// The highest cost of the run seen so far: deleting a session frees nothing.
    cost_usd: parking_lot::Mutex<f64>,
    /// The limit at which a team was refused a teammate. The run then fails, since
    /// its team is not the one that the work needs.
    refused: OnceLock<&'static str>,
}

impl Budget {
    /// Whether the run has used up `limits.cost_usd`.
    async fn is_cost_reached(&self) -> anyhow::Result<bool> {
        let Some(limit) = self.most_usd else {
            return Ok(false);
        };
        // What just ended counts before anything else starts.
        self.run.processor.session_manager.flush_cost_writes().await;
        let cost = self
            .run
            .store(|s, run| s.session_tree_cost(&run.row.run_session_id))
            .await?;
        let mut highest = self.cost_usd.lock();
        *highest = highest.max(cost.usd);
        Ok(*highest >= limit)
    }

    fn refuse(&self, limit: &'static str) -> anyhow::Error {
        self.refused.get_or_init(|| limit);
        anyhow::anyhow!("{limit}: the workflow starts no more agents")
    }
}

/// Counts the teammates of a step as agents of the run.
struct TeamGate {
    budget: Arc<Budget>,
    stop: watch::Receiver<bool>,
}

impl SpawnGate for TeamGate {
    fn admit(&self) -> BoxFuture<'_, anyhow::Result<()>> {
        Box::pin(async {
            let budget = &self.budget;
            if budget.is_cost_reached().await? {
                return Err(budget.refuse(COST_LIMIT));
            }
            let mut starts = budget.starts.lock().await;
            if *self.stop.borrow() {
                bail!("the workflow is being stopped");
            }
            let most = budget.most_starts;
            let start = budget
                .run
                .store(move |s, run| s.take_agent_start(&run.row.id, &run.token, most));
            match start.await? {
                AgentStart::Taken => {
                    *starts += 1;
                    Ok(())
                }
                AgentStart::LimitReached => Err(budget.refuse(AGENT_LIMIT)),
                AgentStart::NotOwner => bail!("the workflow goes on in another process"),
            }
        })
    }
}

/// A final result of a run, still to be stored.
enum Final {
    Completed,
    Failed(String),
    Cancelled,
}

/// Why the loop stopped.
enum Halt {
    /// The run is over and no step is running.
    End(Final),
    /// The run is over; its running steps must stop.
    Stop(Final),
    /// The run is parked and has no owner.
    Parked,
    /// Someone else owns the run.
    Lost,
}

/// Which agents to stop.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    /// Everything below the run session.
    Run,
    /// Only what this runner started: a new owner in the same process runs its
    /// agents below the same run session.
    Own,
}

/// A step, or an item of one, that is running in this process.
struct RunningStep {
    step: String,
    attempt: u32,
    item: Option<u32>,
    session: Arc<OnceLock<String>>,
    is_check: bool,
}

/// What a step does, with its templates filled in.
enum Work {
    Agent {
        role: Role,
        prompt: String,
        timeout_secs: Option<u64>,
        is_check: bool,
    },
    Command {
        run: String,
        timeout_secs: Option<u64>,
        is_check: bool,
    },
    Team(TeamWork),
    Desktop(DesktopWork),
    /// Nothing runs: a person approves, or fills in the form of an Ask step.
    Approval {
        message: String,
    },
}

/// What a Team step does.
struct TeamWork {
    /// The number of the step in the workflow.
    place: usize,
    name: String,
    blueprints: Arc<BTreeMap<String, Blueprint>>,
    context: String,
    model: Option<String>,
    timeout_secs: Option<u64>,
    budget: Arc<Budget>,
}

impl TeamWork {
    fn blueprint(&self) -> anyhow::Result<&Blueprint> {
        let found = self.blueprints.get(&self.name);
        found.with_context(|| format!("the run has no blueprint `{}`", self.name))
    }
}

/// How a step's task ended: a result to store, or `None` when it was stopped.
/// An error means that storage failed, so the step has no result either.
type StepEnd = anyhow::Result<Option<StepResult>>;

/// Advances one run that it owns.
pub(super) struct Runner {
    env: StepEnv,
    run: Arc<OwnedRun>,
    /// The workflow and every result read so far.
    progress: Progress,
    /// Steps that finished after this place are news to the frontends.
    claimed_order: i64,
    timing: Timing,
    /// Approvals and forms that are recorded and wait for a person.
    waiting: BTreeSet<String>,
    tasks: JoinSet<StepEnd>,
    running: HashMap<Id, RunningStep>,
    /// The For each steps that have items left, by id.
    item_steps: HashMap<String, ItemStep>,
    /// The folder of the team of each running Team step.
    teams: HashMap<Id, PathBuf>,
    /// The session of every step this runner started, once it has one. Kept
    /// after the step ended, which can have left agents in the background.
    sessions: Vec<Arc<OnceLock<String>>>,
    budget: Arc<Budget>,
    /// The limit after which nothing new starts, once one is reached.
    limit_reached: Option<&'static str>,
    /// Whether a condition was answered whose links were not followed yet.
    has_decided: bool,
    time_limit_reached: bool,
    stop: watch::Sender<bool>,
    last_beat: Instant,
    /// Held until the runner is gone.
    _live: Option<LiveRun>,
}

/// A run that this process just became the owner of.
pub(super) struct Claim {
    pub(super) row: WorkflowRunRow,
    /// The stored owner.
    pub(super) token: String,
    /// The highest finish order at that moment. The frontends already know of
    /// the steps up to it from whoever recorded them.
    pub(super) last_order: i64,
    /// Tells this process that the run has an owner here. `None` without an agent
    /// manager.
    pub(super) live: Option<LiveRun>,
}

impl Runner {
    /// A runner for the run of `claim`. `progress` has its workflow and
    /// nothing finished.
    pub(super) fn new(env: StepEnv, claim: Claim, progress: Progress, timing: Timing) -> Self {
        let run = Arc::new(OwnedRun {
            processor: Arc::clone(&env.processor),
            row: claim.row,
            token: claim.token,
            tick: timing.tick,
        });
        let limits = &progress.workflow.limits;
        Self {
            budget: Arc::new(Budget {
                run: Arc::clone(&run),
                most_starts: limits.agent_starts,
                most_usd: limits.cost_usd,
                starts: Arc::new(Mutex::new(run.row.agent_starts)),
                cost_usd: parking_lot::Mutex::new(0.0),
                refused: OnceLock::new(),
            }),
            claimed_order: claim.last_order,
            run,
            env,
            progress,
            timing,
            waiting: BTreeSet::new(),
            tasks: JoinSet::new(),
            running: HashMap::new(),
            item_steps: HashMap::new(),
            teams: HashMap::new(),
            sessions: Vec::new(),
            limit_reached: None,
            has_decided: false,
            time_limit_reached: false,
            stop: watch::Sender::new(false),
            last_beat: Instant::now(),
            _live: claim.live,
        }
    }

    /// Advance the run until it ends, only waits for approvals or is lost.
    pub(super) async fn run(mut self) -> RunEnd {
        // Its steps share one sandbox, which must last from one to the next.
        let _working = crate::session::working::Working::begin(&self.env.run_session_id);
        // An earlier runner that was killed can have left some.
        team_step::remove_teams_of(&self.env.processor, &self.run.row).await;
        let running = WorkflowRunStatus::Running.as_str();
        self.run.publish(None, None, running, None);
        let halt = match self.advance().await {
            Ok(halt) => halt,
            Err(e) => return self.give_up(&e).await,
        };
        match halt {
            Halt::End(end) => self.end(end).await,
            Halt::Stop(end) => {
                self.stop_steps(Scope::Run).await;
                self.end(end).await
            }
            Halt::Parked => {
                let waiting = WorkflowRunStatus::Waiting.as_str();
                self.run.publish(None, None, waiting, None);
                RunEnd::Waiting
            }
            Halt::Lost => {
                self.stop_steps(Scope::Own).await;
                RunEnd::LostOwnership
            }
        }
    }

    /// The loop.
    ///
    /// # Errors
    ///
    /// When storage keeps failing. The run is then still stored as running.
    async fn advance(&mut self) -> anyhow::Result<Halt> {
        // Read before the finished steps: an approval decided in between is
        // then seen twice, not missed twice and asked again.
        self.waiting = self
            .run
            .store(|s, run| s.workflow_steps(&run.row.id))
            .await?
            .into_iter()
            .filter(|row| row.status == WorkflowStepStatus::Waiting)
            .map(|row| row.step)
            .collect();
        let mut tick = tokio::time::interval(self.timing.tick);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            if let Some(halt) = self.beat().await? {
                return Ok(halt);
            }
            if let Some(halt) = self.read_finished().await? {
                return Ok(halt);
            }
            let refused = self.budget.refused.get().copied();
            self.limit_reached = self.limit_reached.or(refused);
            match self.progress.state.outcome() {
                Some(outcome) => {
                    if self.running.is_empty() {
                        if let Some(limit) = refused {
                            return Ok(Halt::End(Final::Failed(limit.to_string())));
                        }
                        return Ok(Halt::End(self.final_result(outcome)));
                    }
                    // The run keeps its outcome, but its steps get no more time.
                    if self.time_limit_reached {
                        return Ok(Halt::Stop(self.final_result(outcome)));
                    }
                }
                None => {
                    if self.time_limit_reached {
                        return Ok(time_limit());
                    }
                    if let Some(halt) = self.start_steps().await? {
                        return Ok(halt);
                    }
                    // Nothing else would tell that there is a result to read.
                    if std::mem::take(&mut self.has_decided) {
                        continue;
                    }
                    if self.running.is_empty() {
                        if let Some(limit) = self.limit_reached {
                            return Ok(Halt::End(Final::Failed(limit.to_string())));
                        }
                        if self.park().await? {
                            return Ok(Halt::Parked);
                        }
                        // Something changed: a decision, a cancel or the owner.
                        continue;
                    }
                }
            }
            let ended = tokio::select! {
                ended = self.tasks.join_next_with_id() => ended,
                _ = tick.tick() => None,
            };
            if let Some(ended) = ended
                && !self.store_result(ended).await?
            {
                return Ok(Halt::Lost);
            }
        }
    }

    /// Report being alive, add the active time since the last report, and
    /// learn whether the run was lost or cancelled, or used up its time.
    async fn beat(&mut self) -> anyhow::Result<Option<Halt>> {
        let now = Instant::now();
        // A longer gap means that this process did not run, for example while
        // the computer slept. Interrupted time is free.
        let active = now
            .duration_since(self.last_beat)
            .min(self.timing.stale_after);
        let active = i64::try_from(active.as_millis()).unwrap_or(i64::MAX);
        let beat = self
            .run
            .store(move |s, run| {
                s.heartbeat_workflow_run(&run.row.id, &run.token, now_ms(), active)
            })
            .await?;
        self.last_beat = now;
        let Some(beat) = beat else {
            return Ok(Some(Halt::Lost));
        };
        if beat.cancel_requested {
            return Ok(Some(Halt::Stop(Final::Cancelled)));
        }
        let limit_ms = i64::from(self.progress.workflow.limits.minutes) * 60_000;
        self.time_limit_reached = beat.active_ms >= limit_ms;
        Ok(None)
    }

    /// Feed the steps that finished since the last call to the rules engine.
    async fn read_finished(&mut self) -> anyhow::Result<Option<Halt>> {
        let after = self.progress.last_order;
        let rows = self
            .run
            .store(move |s, run| s.finished_workflow_steps(&run.row.id, after))
            .await?;
        for row in rows {
            if let Err(e) = self.progress.apply(row.clone()) {
                // Resuming would read the same records, so the run is over.
                return Ok(Some(Halt::Stop(Final::Failed(format!("{e:#}")))));
            }
            self.waiting.remove(&row.step);
            if self.progress.last_order > self.claimed_order {
                self.run.publish(
                    Some(&row.step),
                    row.session_id.as_deref(),
                    row.exit.as_deref().unwrap_or_default(),
                    row.reason.as_deref(),
                );
            }
        }
        Ok(None)
    }

    /// Start every step that should run now and may.
    async fn start_steps(&mut self) -> anyhow::Result<Option<Halt>> {
        for step in self.progress.state.active() {
            if self.limit_reached.is_some() {
                break;
            }
            if let Some(Step::Foreach { .. }) = self.progress.workflow.steps.get(&step) {
                if let Some(halt) = self.start_items(&step).await? {
                    return Ok(Some(halt));
                }
                continue;
            }
            if self.waiting.contains(&step) || self.running.values().any(|r| r.step == step) {
                continue;
            }
            if self.is_cost_reached().await? {
                break;
            }
            // It is answered here, so it needs no place.
            if let Some(Step::Condition { .. }) = self.progress.workflow.steps.get(&step) {
                if let Some(halt) = self.decide_condition(&step).await? {
                    return Ok(Some(halt));
                }
                continue;
            }
            let work = match self.work(&step) {
                Ok(work) => work,
                Err(e) => return Ok(Some(cannot_run(&step, &e))),
            };
            // How many agents it starts at once, and whether it is a check.
            let (agents, is_check) = match &work {
                Work::Approval { message } => {
                    let waiting = WorkflowStepStatus::Waiting;
                    if self.record_start(&step, waiting, false).await?.is_none() {
                        return Ok(Some(Halt::Lost));
                    }
                    self.run
                        .publish(Some(&step), None, waiting.as_str(), Some(message));
                    self.waiting.insert(step);
                    continue;
                }
                Work::Agent { is_check, .. } => (1, *is_check),
                Work::Command { is_check, .. } => (0, *is_check),
                // The model that chooses the actions counts as one.
                Work::Desktop(_) => (1, true),
                Work::Team(team) => match team.blueprint() {
                    Ok(blueprint) => (1 + blueprint.teammates().len(), false),
                    Err(e) => return Ok(Some(cannot_run(&step, &e))),
                },
            };
            let Some(starts) = self.agent_starts(agents).await else {
                break;
            };
            // Later approvals can still be asked.
            if !self.has_place() {
                continue;
            }
            let running = WorkflowStepStatus::Running;
            let is_agent = starts.is_some();
            let Some(attempt) = self.record_start(&step, running, is_agent).await? else {
                return Ok(Some(Halt::Lost));
            };
            // Each teammate is counted when it starts.
            if let Some(mut starts) = starts {
                *starts += 1;
            }
            if let Some(halt) = self.beat_after_start().await? {
                return Ok(Some(halt));
            }
            self.run.publish(Some(&step), None, running.as_str(), None);
            self.spawn(step, attempt, None, work, is_check);
        }
        Ok(None)
    }

    /// The count of started agents, held for a start that needs `agents` more, or
    /// `Some(None)` when it needs none. `None` when so many are not left: then
    /// nothing new starts.
    async fn agent_starts(&mut self, agents: usize) -> Option<Option<OwnedMutexGuard<u32>>> {
        if agents == 0 {
            return Some(None);
        }
        let starts = Arc::clone(&self.budget.starts).lock_owned().await;
        let left = self.budget.most_starts.saturating_sub(*starts);
        if agents > usize::try_from(left).unwrap_or(usize::MAX) {
            self.limit_reached = Some(AGENT_LIMIT);
            return None;
        }
        Some(Some(starts))
    }

    /// Whether the run has used up `limits.cost_usd`. Then nothing new starts.
    async fn is_cost_reached(&mut self) -> anyhow::Result<bool> {
        let is_reached = self.budget.is_cost_reached().await?;
        if is_reached {
            self.limit_reached = Some(COST_LIMIT);
        }
        Ok(is_reached)
    }

    /// Whether the run may do one more thing at the same time.
    fn has_place(&self) -> bool {
        let parallel = self.progress.workflow.limits.parallel.max(1);
        self.running.len() < usize::try_from(parallel).unwrap_or(usize::MAX)
    }

    /// A cancel stored before the last start was recorded is seen here.
    async fn beat_after_start(&mut self) -> anyhow::Result<Option<Halt>> {
        let halt = self.beat().await?;
        Ok(halt.or_else(|| self.time_limit_reached.then(time_limit)))
    }

    /// Run `work` of a recorded step or item in a task of its own.
    fn spawn(
        &mut self,
        step: String,
        attempt: u32,
        item: Option<CommandItem>,
        work: Work,
        is_check: bool,
    ) {
        let session = Arc::new(OnceLock::new());
        self.sessions.push(Arc::clone(&session));
        let known = Arc::clone(&session);
        let number = item.as_ref().map(|item| item.number);
        let context = StepContext {
            env: self.env.clone(),
            run: Arc::clone(&self.run),
            step: step.clone(),
            attempt,
            item,
            session,
            stop: self.stop.subscribe(),
        };
        let team = match &work {
            Work::Team(team) => {
                let name = team_step::team_name(&self.run.row.id, team.place, attempt, &step);
                Some(team_step::team_dir(&self.env.working_dir, &name))
            }
            Work::Agent { .. }
            | Work::Command { .. }
            | Work::Desktop(_)
            | Work::Approval { .. } => None,
        };
        let task = self.tasks.spawn(context.execute(work));
        self.teams.extend(team.map(|team| (task.id(), team)));
        self.running.insert(
            task.id(),
            RunningStep {
                step,
                attempt,
                item: number,
                session: known,
                is_check,
            },
        );
    }

    /// Begin the For each step `step` if it has not begun, and start as many of
    /// its items as may run now.
    async fn start_items(&mut self, step: &str) -> anyhow::Result<Option<Halt>> {
        if !self.item_steps.contains_key(step) {
            if self.is_cost_reached().await? {
                return Ok(None);
            }
            if let Some(halt) = self.begin_items(step).await? {
                return Ok(Some(halt));
            }
        }
        while self.has_place() && self.item_steps.get(step).is_some_and(ItemStep::has_next) {
            if self.is_cost_reached().await? {
                break;
            }
            let is_agent = matches!(
                self.progress.workflow.steps.get(step),
                Some(Step::Foreach { run: None, .. })
            );
            let Some(starts) = self.agent_starts(usize::from(is_agent)).await else {
                break;
            };
            let next = self.item_steps.get_mut(step);
            let Some((attempt, item)) = next.and_then(|i| Some((i.attempt, i.next()?))) else {
                break;
            };
            let work = match self.item_work(step, &item) {
                Ok(work) => work,
                Err(e) => return Ok(Some(cannot_run(step, &e))),
            };
            let (id, number) = (step.to_string(), item.number);
            let started = self
                .run
                .store(move |s, run| {
                    let part = run.part(&id, attempt, number);
                    s.start_workflow_part(&part, &run.token, is_agent, now_ms())
                })
                .await?;
            if !started {
                return Ok(Some(Halt::Lost));
            }
            if let Some(mut starts) = starts {
                *starts += 1;
            }
            if let Some(halt) = self.beat_after_start().await? {
                return Ok(Some(halt));
            }
            let running = WorkflowStepStatus::Running.as_str();
            self.run.publish_item(step, number, None, running);
            self.spawn(step.to_string(), attempt, Some(item), work, false);
        }
        Ok(None)
    }

    /// Record a new attempt of the For each step `step` with its list: the items of
    /// an interrupted attempt before it, or a list that is read now. A bad or empty
    /// list ends the step.
    async fn begin_items(&mut self, step: &str) -> anyhow::Result<Option<Halt>> {
        let running = WorkflowStepStatus::Running;
        let Some(attempt) = self.record_start(step, running, false).await? else {
            return Ok(Some(Halt::Lost));
        };
        if let Some(halt) = self.beat_after_start().await? {
            return Ok(Some(halt));
        }
        self.run.publish(Some(step), None, running.as_str(), None);

        let Some(Step::Foreach { parallel, .. }) = self.progress.workflow.steps.get(step) else {
            bail!("step `{step}` has no items");
        };
        let parallel = *parallel;
        let id = step.to_string();
        let left = self
            .run
            .store(move |s, run| s.adopt_workflow_parts(&run.row.id, &run.token, &id, attempt))
            .await?;
        let items = if let Some(parts) = left {
            ItemStep::resumed(attempt, parallel, &parts)?
        } else {
            let list = match self.read_list(step) {
                Ok(list) => list,
                Err(e) => {
                    let result = not_run(false, format!("{e:#}"));
                    let owned = self.finish_step(step, attempt, result).await?;
                    return Ok((!owned).then_some(Halt::Lost));
                }
            };
            let texts: Vec<String> = list.iter().map(Value::to_string).collect();
            let id = step.to_string();
            let owned = self
                .run
                .store(move |s, run| {
                    s.add_workflow_parts(&run.row.id, &run.token, &id, attempt, &texts)
                })
                .await?;
            if !owned {
                return Ok(Some(Halt::Lost));
            }
            ItemStep::new(attempt, parallel, &list)
        };
        self.item_steps.insert(step.to_string(), items);
        let owned = self.finish_items(step).await?;
        Ok((!owned).then_some(Halt::Lost))
    }

    /// The list of the For each step `step`.
    fn read_list(&self, step: &str) -> anyhow::Result<Vec<Value>> {
        let Some(Step::Foreach {
            items, max_items, ..
        }) = self.progress.workflow.steps.get(step)
        else {
            bail!("step `{step}` has no items");
        };
        let (text, source) = self.progress.list(items)?;
        Ok(parse_items(&text, source, *max_items)?)
    }

    /// Store the result of the For each step `step` if all its items have ended.
    /// Returns `false` when the run was lost.
    async fn finish_items(&mut self, step: &str) -> anyhow::Result<bool> {
        let over = self.item_steps.get(step).filter(|items| items.is_over());
        let Some(attempt) = over.map(|items| items.attempt) else {
            return Ok(true);
        };
        self.item_steps.remove(step);
        let id = step.to_string();
        let parts: Vec<WorkflowPartRow> = self
            .run
            .store(move |s, run| s.workflow_part_results(&run.row.id, &id, attempt))
            .await?;
        self.finish_step(step, attempt, items::result(parts)?).await
    }

    /// Record a new attempt of the condition `step` and store its answer, which is
    /// its output too.
    async fn decide_condition(&mut self, step: &str) -> anyhow::Result<Option<Halt>> {
        let decision = match self.progress.decide(step) {
            Ok(decision) => decision,
            Err(e) => return Ok(Some(cannot_run(step, &e))),
        };
        let running = WorkflowStepStatus::Running;
        let Some(attempt) = self.record_start(step, running, false).await? else {
            return Ok(Some(Halt::Lost));
        };
        if let Some(halt) = self.beat_after_start().await? {
            return Ok(Some(halt));
        }
        self.run.publish(Some(step), None, running.as_str(), None);
        let result = StepResult {
            exit: decision.exit,
            output: decision.reason.clone(),
            reason: Some(decision.reason),
        };
        self.has_decided = true;
        let owned = self.finish_step(step, attempt, result).await?;
        Ok((!owned).then_some(Halt::Lost))
    }

    /// Store the result of an attempt. Returns `false` when the run was lost.
    async fn finish_step(
        &self,
        step: &str,
        attempt: u32,
        result: StepResult,
    ) -> anyhow::Result<bool> {
        let step = step.to_string();
        self.run
            .store(move |s, run| {
                s.finish_workflow_step(
                    &run.row.id,
                    &run.token,
                    &step,
                    attempt,
                    result.exit.as_str(),
                    &result.output,
                    result.reason.as_deref(),
                    now_ms(),
                )
            })
            .await
    }

    /// Record a new attempt of `step` and return its number, or `None` when
    /// the run was lost.
    async fn record_start(
        &self,
        step: &str,
        status: WorkflowStepStatus,
        is_agent: bool,
    ) -> anyhow::Result<Option<u32>> {
        let step = step.to_string();
        self.run
            .store(move |s, run| {
                s.start_workflow_step(&run.row.id, &run.token, &step, status, is_agent, now_ms())
            })
            .await
    }

    /// What `step` does now, with its templates filled in.
    ///
    /// # Errors
    ///
    /// For a workflow that validation does not accept.
    fn work(&self, step: &str) -> anyhow::Result<Work> {
        let role = |name: &str| self.role(name);
        Ok(
            match self
                .progress
                .workflow
                .steps
                .get(step)
                .context("unknown step")?
            {
                Step::Agent {
                    role: name,
                    prompt,
                    timeout_secs,
                } => Work::Agent {
                    role: role(name)?,
                    prompt: self.progress.fill(prompt)?,
                    timeout_secs: *timeout_secs,
                    is_check: false,
                },
                Step::Command { run, timeout_secs } => Work::Command {
                    run: run.clone(),
                    timeout_secs: *timeout_secs,
                    is_check: false,
                },
                Step::Check {
                    role: name,
                    prompt,
                    run,
                    repeat: _,
                    timeout_secs,
                } => match (run, name, prompt) {
                    (Some(run), _, _) => Work::Command {
                        run: run.clone(),
                        timeout_secs: *timeout_secs,
                        is_check: true,
                    },
                    (None, Some(name), Some(prompt)) => Work::Agent {
                        role: role(name)?,
                        prompt: self.progress.fill(prompt)?,
                        timeout_secs: *timeout_secs,
                        is_check: true,
                    },
                    (None, _, _) => bail!("the check has neither a command nor a role"),
                },
                Step::Foreach { .. } => bail!("only its items run"),
                Step::Team {
                    blueprint,
                    context,
                    model,
                    timeout_secs,
                } => Work::Team(TeamWork {
                    place: 1 + self
                        .progress
                        .workflow
                        .steps
                        .range(..step.to_string())
                        .count(),
                    name: blueprint.clone(),
                    blueprints: Arc::clone(&self.progress.blueprints),
                    context: self.progress.fill(context)?,
                    model: model.clone(),
                    timeout_secs: *timeout_secs,
                    budget: Arc::clone(&self.budget),
                }),
                Step::Desktop {
                    goal,
                    app,
                    timeout_secs,
                } => {
                    desktop_run::ensure_allowed(self.env.prompts)?;
                    Work::Desktop(DesktopWork {
                        goal: self.progress.fill(goal)?,
                        // DESK keeps no spaces around a name.
                        app: app.trim().to_string(),
                        timeout_secs: *timeout_secs,
                    })
                }
                Step::Condition { .. } => bail!("a condition is answered, not run"),
                Step::Ask { message, .. } | Step::Approval { message } => Work::Approval {
                    message: self.progress.fill(message)?,
                },
            },
        )
    }

    fn role(&self, name: &str) -> anyhow::Result<Role> {
        let role = self.progress.workflow.roles.get(name);
        role.cloned()
            .with_context(|| format!("unknown role `{name}`"))
    }

    /// What the For each step `step` does for `item`.
    ///
    /// # Errors
    ///
    /// For a workflow that validation does not accept.
    fn item_work(&self, step: &str, item: &CommandItem) -> anyhow::Result<Work> {
        let Some(Step::Foreach {
            role,
            prompt,
            run,
            timeout_secs,
            ..
        }) = self.progress.workflow.steps.get(step)
        else {
            bail!("it has no items");
        };
        let (timeout_secs, is_check) = (*timeout_secs, false);
        match (run, role, prompt) {
            (Some(run), _, _) => Ok(Work::Command {
                run: run.clone(),
                timeout_secs,
                is_check,
            }),
            (None, Some(name), Some(prompt)) => Ok(Work::Agent {
                role: self.role(name)?,
                prompt: self.progress.fill_item(prompt, item)?,
                timeout_secs,
                is_check,
            }),
            (None, _, _) => bail!("it has neither a command nor a role"),
        }
    }

    /// Store how a step or an item ended. Returns `false` when the run was lost.
    ///
    /// # Errors
    ///
    /// When storage keeps failing, here or in the step.
    async fn store_result(
        &mut self,
        ended: Result<(Id, StepEnd), JoinError>,
    ) -> anyhow::Result<bool> {
        let id = ended.as_ref().map_or_else(JoinError::id, |(id, _)| *id);
        let team = self.teams.remove(&id);
        let (id, result) = match ended {
            // The step has removed its team itself.
            Ok((id, result)) => (id, result?),
            Err(e) => {
                if let Some(team) = team {
                    team_step::remove_team(&self.env.processor, &team).await;
                }
                tracing::error!(run = %self.run.row.id, error = %e, "a workflow step panicked");
                let is_check = self.running.get(&e.id()).is_some_and(|r| r.is_check);
                let reason = "the step stopped because of an internal error".to_string();
                (e.id(), Some(not_run(is_check, reason)))
            }
        };
        // Without a result the step found the run lost; the next heartbeat
        // says the same.
        let (Some(running), Some(result)) = (self.running.remove(&id), result) else {
            return Ok(true);
        };
        let RunningStep { step, attempt, .. } = running;
        let Some(number) = running.item else {
            return self.finish_step(&step, attempt, result).await;
        };
        let (id, exit) = (step.clone(), result.exit.as_str());
        let owned = self
            .run
            .store(move |s, run| {
                let part = run.part(&id, attempt, number);
                let reason = result.reason.as_deref();
                s.finish_workflow_part(&part, &run.token, exit, &result.output, reason, now_ms())
            })
            .await?;
        if !owned {
            return Ok(false);
        }
        let session = running.session.get().map(String::as_str);
        self.run.publish_item(&step, number, session, exit);
        if let Some(items) = self.item_steps.get_mut(&step) {
            items.ended();
        }
        self.finish_items(&step).await
    }

    /// Leave the run to whoever decides its approvals. Returns `false` when
    /// something happened that this runner has not seen yet.
    async fn park(&self) -> anyhow::Result<bool> {
        let seen = self.progress.last_order;
        self.run
            .store(move |s, run| s.park_workflow_run(&run.row.id, &run.token, seen))
            .await
    }

    /// The final result for the `outcome` of the rules engine.
    fn final_result(&self, outcome: Outcome) -> Final {
        match outcome {
            Outcome::Completed => Final::Completed,
            Outcome::Failed { step, exit } => {
                let reason = self
                    .progress
                    .latest
                    .get(&step)
                    .and_then(|row| row.reason.as_deref());
                let ended = format!("step `{step}` ended as {}", exit.as_str());
                Final::Failed(match reason {
                    Some(reason) => format!("{ended}: {reason}"),
                    None => ended,
                })
            }
        }
    }

    /// Store the final result of the run.
    async fn end(&mut self, end: Final) -> RunEnd {
        let (status, reason) = match &end {
            Final::Completed => (WorkflowRunStatus::Completed, None),
            Final::Failed(reason) => (WorkflowRunStatus::Failed, Some(reason.clone())),
            Final::Cancelled => (WorkflowRunStatus::Cancelled, None),
        };
        let stored = {
            let reason = reason.clone();
            self.run
                .store(move |s, run| {
                    s.end_workflow_run(&run.row.id, &run.token, status, reason.as_deref(), now_ms())
                })
                .await
        };
        match stored {
            Ok(true) => {
                let reason = reason.as_deref();
                self.run.publish(None, None, status.as_str(), reason);
                match end {
                    Final::Completed => RunEnd::Completed,
                    Final::Failed(reason) => RunEnd::Failed { reason },
                    Final::Cancelled => RunEnd::Cancelled,
                }
            }
            Ok(false) => RunEnd::LostOwnership,
            Err(e) => self.give_up(&e).await,
        }
    }

    /// Stop after storage kept failing. The run stays stored as running with a
    /// heartbeat that grows old, which makes it an interrupted run.
    async fn give_up(&mut self, error: &anyhow::Error) -> RunEnd {
        tracing::error!(run = %self.run.row.id, error = %error, "workflow run interrupted");
        self.stop_steps(Scope::Own).await;
        let message = format!(
            "the run could not be recorded and was interrupted: {error:#}. \
             It can be resumed in {} seconds.",
            self.timing.stale_after.as_secs()
        );
        self.run.publish(None, None, "interrupted", Some(&message));
        RunEnd::LostOwnership
    }

    /// Stop every running step and wait for it, at most [`STOP_WAIT`].
    ///
    /// Results are dropped: a stopped agent reports a failure, or even success
    /// when it was in its last request, and neither may lead to another step.
    async fn stop_steps(&mut self, scope: Scope) {
        self.stop_tasks(scope).await;
        // Those of steps that were aborted: `cancel_agents` does not reach teammates.
        for (_, team) in self.teams.drain() {
            team_step::remove_team(&self.env.processor, &team).await;
        }
    }

    async fn stop_tasks(&mut self, scope: Scope) {
        self.stop.send_replace(true);
        let deadline = Instant::now() + STOP_WAIT;
        loop {
            self.cancel_agents(scope).await;
            if self.tasks.is_empty() {
                return;
            }
            if Instant::now() >= deadline {
                tracing::warn!(run = %self.run.row.id, "aborting workflow steps that did not stop");
                self.tasks.shutdown().await;
                self.cancel_agents(scope).await;
                return;
            }
            self.beat_while_stopping(scope).await;
            let again = tokio::time::sleep(STOP_AGAIN.min(self.timing.tick));
            tokio::pin!(again);
            loop {
                tokio::select! {
                    ended = self.tasks.join_next() => if ended.is_none() { break },
                    () = &mut again => break,
                }
            }
        }
    }

    /// Keep the run from looking abandoned while its steps stop. A failure
    /// does not matter here: the write that ends the run finds out.
    async fn beat_while_stopping(&self, scope: Scope) {
        if scope == Scope::Own {
            return;
        }
        let run = Arc::clone(&self.run);
        let beat = self
            .env
            .processor
            .storage_op(move |s| s.heartbeat_workflow_run(&run.row.id, &run.token, now_ms(), 0))
            .await;
        if let Err(e) = beat {
            tracing::warn!(run = %self.run.row.id, error = %e, "workflow heartbeat failed");
        }
    }

    /// Tell the agents in `scope` to stop.
    async fn cancel_agents(&self, scope: Scope) {
        let Some(manager) = self.env.processor.agent_manager.get() else {
            return;
        };
        if scope == Scope::Run {
            manager.cancel_tree(&self.env.run_session_id).await;
            return;
        }
        let sessions: BTreeSet<&str> = self
            .sessions
            .iter()
            .filter_map(|session| session.get().map(String::as_str))
            .collect();
        for task in manager.tasks_snapshot().await {
            if sessions.contains(task.child_session_id.as_str())
                && let Err(e) = manager.cancel_agent(&task.id).await
            {
                tracing::debug!(task = %task.id, error = %e, "the agent has already ended");
            }
        }
        for session in sessions {
            manager.cancel_tree(session).await;
        }
    }
}

/// What the task of one step needs.
struct StepContext {
    env: StepEnv,
    run: Arc<OwnedRun>,
    step: String,
    attempt: u32,
    item: Option<CommandItem>,
    session: Arc<OnceLock<String>>,
    stop: watch::Receiver<bool>,
}

impl StepContext {
    /// Run the step to its end, or until the runner stops it.
    async fn execute(self, work: Work) -> StepEnd {
        match work {
            Work::Agent {
                role,
                prompt,
                timeout_secs,
                is_check,
            } => self.agent(&role, &prompt, timeout_secs, is_check).await,
            Work::Command {
                run,
                timeout_secs,
                is_check,
            } => {
                let mut stop = self.stop.clone();
                // Dropping the command stops it.
                tokio::select! {
                    biased;
                    () = stopped(&mut stop) => Ok(None),
                    end = self.command(&run, timeout_secs, is_check) => end,
                }
            }
            Work::Team(team) => self.team(&team).await,
            Work::Desktop(desktop) => {
                let mut stop = self.stop.clone();
                // Dropping it stops it; an action that has begun still ends, and holds
                // the lock until then.
                tokio::select! {
                    biased;
                    () = stopped(&mut stop) => Ok(None),
                    end = self.desktop(&desktop) => end,
                }
            }
            // The runner records approvals itself.
            Work::Approval { .. } => Ok(None),
        }
    }

    async fn record_session(&self, id: &str) -> anyhow::Result<bool> {
        let item = self.item.as_ref().map(|item| item.number);
        let recorded = self.run.record_session(&self.step, self.attempt, item, id);
        recorded.await
    }

    /// Wait for a turn among the agents of this process, then run the agent.
    /// Its time limit starts after the wait.
    async fn agent(
        mut self,
        role: &Role,
        prompt: &str,
        timeout_secs: Option<u64>,
        is_check: bool,
    ) -> StepEnd {
        let Some(manager) = self.env.processor.agent_manager.get() else {
            return Ok(Some(not_run(is_check, NO_AGENTS.to_string())));
        };
        let _permit = tokio::select! {
            biased;
            () = stopped(&mut self.stop) => return Ok(None),
            permit = agent_permit(manager) => permit?,
        };
        let config = match self
            .env
            .processor
            .agent_config(&self.env.run_session_id)
            .await
        {
            Ok(config) => config,
            Err(e) => return Ok(Some(not_run(is_check, format!("{e:#}")))),
        };
        // An unknown name would run as a blank agent without its restrictions.
        if !crate::agent::agent_exists(&role.agent, &config, &self.env.working_dir) {
            let reason = format!("the agent `{}` does not exist any more", role.agent);
            return Ok(Some(not_run(is_check, reason)));
        }
        // Agents are not dropped to stop them: their task would stay
        // registered. The runner cancels them and this waits for the end.
        let (on_session, session) = self.session_link();
        let run = async {
            if is_check {
                run_role_check(&self.env, role, prompt, timeout_secs, on_session).await
            } else {
                run_agent(&self.env, role, prompt, timeout_secs, on_session).await
            }
        };
        let (result, has_session) = tokio::join!(run, self.record_link(session));
        if !has_session {
            // Creating the session is the agent's first use of storage.
            bail!(
                "could not start the agent of step `{}`: {}",
                self.step,
                result.reason.unwrap_or_default()
            );
        }
        Ok(Some(result))
    }

    /// What to call with the session of the agent of this step, and what
    /// [`Self::record_link`] waits for.
    fn session_link(
        &self,
    ) -> (
        impl FnOnce(String) + Send + use<>,
        oneshot::Receiver<String>,
    ) {
        let (created, session) = oneshot::channel();
        let known = Arc::clone(&self.session);
        let on_session = move |id: String| {
            known.get_or_init(|| id.clone());
            // INTENTIONAL: the receiver lives as long as the agent runs.
            let _ = created.send(id);
        };
        (on_session, session)
    }

    /// Record the session of the agent once there is one. Returns `false` when the
    /// agent ended without.
    async fn record_link(&self, session: oneshot::Receiver<String>) -> bool {
        let Ok(id) = session.await else {
            return false;
        };
        // Only the link to the session is missing then. Storing the result
        // finds out whether storage or the run is really gone.
        if let Err(e) = self.record_session(&id).await {
            tracing::warn!(
                run = %self.run.row.id,
                step = %self.step,
                error = %e,
                "the session of a workflow step was not recorded"
            );
        }
        true
    }

    /// Make the team of the step, wait for its leader, judge the team and remove it.
    ///
    /// The leader waits for a turn as the agent of a step does. Its teammates take
    /// none: it would hold its own while it waits for theirs.
    async fn team(mut self, work: &TeamWork) -> StepEnd {
        let Some(manager) = self.env.processor.agent_manager.get() else {
            return Ok(Some(not_run(false, NO_AGENTS.to_string())));
        };
        let _permit = tokio::select! {
            biased;
            () = stopped(&mut self.stop) => return Ok(None),
            permit = agent_permit(manager) => permit?,
        };
        let blueprint = work.blueprint()?;
        let config = self.env.processor.agent_config(&self.env.run_session_id);
        let config = match config.await {
            Ok(config) => config,
            Err(e) => return Ok(Some(not_run(false, format!("{e:#}")))),
        };
        // An unknown name would run as another agent, without its restrictions.
        let dir = &self.env.working_dir;
        let mut agents = blueprint.teammates().into_iter().map(|mate| mate.agent);
        if let Some(gone) = agents.find(|it| !crate::agent::agent_exists(it, &config, dir)) {
            let reason = format!("the agent `{gone}` does not exist any more");
            return Ok(Some(not_run(false, reason)));
        }
        let name = team_step::team_name(&self.run.row.id, work.place, self.attempt, &self.step);
        let team = WorkflowTeam {
            run_id: &self.run.row.id,
            name: &name,
            blueprint,
            context: &work.context,
            model: work.model.as_deref(),
            timeout_secs: work.timeout_secs.unwrap_or(AGENT_TIMEOUT_SECS),
            gate: Arc::new(TeamGate {
                budget: Arc::clone(&work.budget),
                stop: self.stop.clone(),
            }),
        };
        let (on_session, session) = self.session_link();
        let (working, mut is_over) = oneshot::channel::<()>();
        let run = async {
            let ended = run_team(&self.env, &team, on_session).await;
            drop(working);
            ended
        };
        let mut parts = TeamParts::new();
        let team_dir = team_step::team_dir(&self.env.working_dir, &name);
        let mut stop = self.stop.clone();
        let watch = async {
            let mut tick = tokio::time::interval(self.run.tick);
            tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    biased;
                    _ = &mut is_over => return anyhow::Ok(()),
                    () = stopped(&mut stop) => break,
                    _ = tick.tick() => self.follow(&mut parts, &name, None).await?,
                }
            }
            let last = self.follow(&mut parts, &name, None).await;
            // The leader is told to stop too, but it only looks up from waiting for
            // its teammates once they are gone.
            team_step::remove_team(&self.env.processor, &team_dir).await;
            last
        };
        let (ended, has_session, watched) = tokio::join!(run, self.record_link(session), watch);
        let result = self.judge_team(&mut parts, &name, ended).await;
        team_step::remove_team(&self.env.processor, &team_dir).await;
        watched?;
        let result = result?;
        if !has_session {
            bail!(
                "could not start the leader of step `{}`: {}",
                self.step,
                result.reason.unwrap_or_default()
            );
        }
        // A stopped step has no result, whatever its team had done.
        Ok((!*self.stop.borrow()).then_some(result))
    }

    /// How the step ends whose leader `ended`, with the last state of the team stored.
    async fn judge_team(
        &self,
        parts: &mut TeamParts,
        name: &str,
        ended: Result<TaskResult, AgentFailure>,
    ) -> anyhow::Result<StepResult> {
        let (output, reason) = match ended {
            Err(failure) => (failure.output, Some(failure.reason)),
            Ok(reply) => match self.read_team(name).await {
                Err(e) => (
                    reply.response,
                    Some(format!("the team cannot be read: {e:#}")),
                ),
                Ok(team) => (reply.response, team_step::judge(&team).err()),
            },
        };
        let result = StepResult {
            exit: if reason.is_none() {
                Exit::Done
            } else {
                Exit::Failed
            },
            output,
            reason,
        };
        // The end of a run that is stopped decides what its open parts become.
        let end = (!*self.stop.borrow()).then_some(&result);
        self.follow(parts, name, end).await?;
        Ok(result)
    }

    /// Store what changed in the team since the last call. `end` is how the step
    /// ends, once nothing of the team goes on.
    async fn follow(
        &self,
        parts: &mut TeamParts,
        name: &str,
        end: Option<&StepResult>,
    ) -> anyhow::Result<()> {
        // Before the team is made and after it was discarded there is only a leader.
        let team = self.read_team(name).await.ok();
        let session = self.session.get().map(String::as_str);
        let changed = parts.update(session, team.as_ref(), end);
        if changed.is_empty() {
            return Ok(());
        }
        let (step, attempt, stored) = (self.step.clone(), self.attempt, changed.clone());
        // The next heartbeat finds out when the run is lost.
        self.run
            .store(move |s, run| {
                let (id, token) = (&run.row.id, &run.token);
                s.set_workflow_parts(id, token, &step, attempt, &stored, now_ms())
            })
            .await?;
        for PartState {
            number,
            status,
            exit,
            session_id,
            ..
        } in changed
        {
            let status = exit.unwrap_or_else(|| status.as_str().to_string());
            self.run
                .publish_item(&self.step, number, session_id.as_deref(), &status);
        }
        Ok(())
    }

    async fn read_team(&self, name: &str) -> anyhow::Result<team_step::TeamNow> {
        let dir = team_step::team_dir(&self.env.working_dir, name);
        tokio::task::spawn_blocking(move || team_step::read_team(&dir)).await?
    }

    /// Work towards the goal of a desktop step, in a session of its own.
    async fn desktop(&self, work: &DesktopWork) -> StepEnd {
        let Some(session) = self.own_session().await? else {
            return Ok(None);
        };
        Ok(Some(desktop_run::run(&self.env, &session, work).await))
    }

    /// Make a session for a step without an agent, and record it. `None` when the run
    /// was lost.
    async fn own_session(&self) -> anyhow::Result<Option<String>> {
        let sessions = Arc::clone(&self.env.processor.session_manager);
        let working_dir = self.env.working_dir.clone();
        let parent = self.env.run_session_id.clone();
        let session = self
            .run
            .store(move |_, _| {
                sessions.create_child_session(working_dir.clone(), &parent, SessionKind::Workflow)
            })
            .await?
            .id;
        // Recorded first: a permission prompt must already lead to the run.
        self.session.get_or_init(|| session.clone());
        let is_recorded = self.record_session(&session).await?;
        Ok(is_recorded.then_some(session))
    }

    /// Run a command in a session of its own.
    async fn command(&self, command: &str, timeout_secs: Option<u64>, is_check: bool) -> StepEnd {
        let Some(session) = self.own_session().await? else {
            return Ok(None);
        };
        let end = run_command(
            &self.env,
            &session,
            command,
            timeout_secs,
            self.item.as_ref(),
        )
        .await;
        Ok(Some(match end {
            CommandEnd::Exited { code, output } => {
                let exit = match (code == 0, is_check) {
                    (true, false) => Exit::Done,
                    (false, false) => Exit::Failed,
                    (true, true) => Exit::Confirmed,
                    (false, true) => Exit::Contradicted,
                };
                StepResult {
                    exit,
                    output,
                    reason: (code != 0).then(|| format!("exit code {code}")),
                }
            }
            CommandEnd::NotRun { reason } => not_run(is_check, reason),
        }))
    }
}

/// The result of a step that did not run to its end. A check could not tell.
fn not_run(is_check: bool, reason: String) -> StepResult {
    StepResult {
        exit: if is_check {
            Exit::Uncertain
        } else {
            Exit::Failed
        },
        output: if is_check {
            reason.clone()
        } else {
            String::new()
        },
        reason: Some(reason),
    }
}

/// The end of a run with a step that validation should have refused.
fn cannot_run(step: &str, error: &anyhow::Error) -> Halt {
    let reason = format!("step `{step}` cannot run: {error:#}");
    Halt::Stop(Final::Failed(reason))
}

/// The end of a run that used up its time.
fn time_limit() -> Halt {
    Halt::Stop(Final::Failed("time limit reached".to_string()))
}

/// Return once the runner tells its steps to stop, or is gone.
async fn stopped(stop: &mut watch::Receiver<bool>) {
    // INTENTIONAL: an error means that the runner is gone, a reason to stop.
    let _ = stop.wait_for(|stop| *stop).await;
}

/// Wait for one of the places that the agents of all runs of this process
/// share. There are as many as background agents are allowed, fixed when the
/// first is asked for. An agent cannot start a workflow in this process, so
/// no holder ever waits for another place.
async fn agent_permit(manager: &AgentManager) -> anyhow::Result<OwnedSemaphorePermit> {
    static PLACES: OnceLock<Arc<Semaphore>> = OnceLock::new();
    let places = PLACES.get_or_init(|| Arc::new(Semaphore::new(manager.max_background().max(1))));
    Ok(Arc::clone(places).acquire_owned().await?)
}
