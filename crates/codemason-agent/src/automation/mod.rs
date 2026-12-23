//! Automation service (spec `openhands` T-016; FR-013, FR-014, FR-018, FR-033).
//!
//! A durable, schedulable, or webhook-triggered agent run, built on the
//! existing agent loop and (per assumption A6) the cron schedule grammar rather
//! than replacing the cron tools.
//!
//! - **Webhook ingress** (FR-013): an inbound POST to `/auto/<id>` enqueues a run
//!   with the request payload supplied as prompt context.
//! - **Scheduler** (FR-014): the [`AutomationService::spawn_scheduler`] loop
//!   evaluates every schedule-triggered automation once per tick and enqueues a
//!   run when its due time passes, using `codemason_types::parse_schedule`.
//! - **Run history** (FR-018): every run is recorded in SQLite
//!   (`automation_runs`) with the automation id, trigger kind, start/end times,
//!   outcome, selected backend, and an output reference; a terminal run is
//!   pruned to the configured cap and dispatched to its third-party targets.
//! - **Backend confinement** (FR-033): a run executes only in its configured
//!   execution backend. The selected backend is installed as a per-session
//!   override ([`apply_session_backend_override`]) consulted by the session
//!   processor, so a container/remote run is routed there and a relay failure
//!   never silently re-runs it on the host (FR-031).
//!
//! ## Secret safety
//!
//! Dispatch credentials are named, never stored; [`resolve_token`]
//! reads them from the environment at dispatch time (FR-035).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::{DateTime, Utc};
use parking_lot::Mutex;

use codemason_config::{AutomationConfig, AutomationDefinition, AutomationTriggerKind, Config};
use codemason_types::cron::{CronSchedule, parse_schedule};
use codemason_types::{
    AutomationRun, AutomationTrigger, JobSource, RunOutcome, RunTrigger, ScheduledRun,
};

use crate::agent::{AgentMode, resolve_agent_with_customs_and_model};
use crate::session::processor::SessionProcessor;

use crate::scheduled::backend::SessionBackendGuard;
use crate::scheduled::notify;

pub use crate::scheduled::backend::{
    apply_session_backend_override, backend_descriptor, clear_session_backend,
    register_session_backend, session_backend_override,
};
pub use crate::scheduled::job::{compute_next_due, render_prompt};
pub use crate::scheduled::notify::{payload_for, resolve_token};

/// How an [`AutomationService`] reports a run it could not enqueue.
#[derive(Debug, thiserror::Error)]
pub enum AutomationError {
    /// No automation (or no enabled automation) matches the id.
    #[error("no enabled automation matches `{0}`")]
    UnknownAutomation(String),
}

/// The automation service: owns the configured automations and enqueues runs
/// (FR-013, FR-014).
pub struct AutomationService {
    processor: Arc<SessionProcessor>,
    config: AutomationConfig,
    working_dir: PathBuf,
    /// In-flight runs, keyed by automation id (no-double-fire for the scheduler;
    /// FR-014).
    running: Arc<Mutex<HashMap<String, String>>>,
}

impl AutomationService {
    /// Build a service for `config` rooted at `working_dir`.
    #[must_use]
    pub fn new(
        processor: Arc<SessionProcessor>,
        config: AutomationConfig,
        working_dir: PathBuf,
    ) -> Self {
        Self {
            processor,
            config,
            working_dir,
            running: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// The resolved automation configuration.
    #[must_use]
    pub fn config(&self) -> &AutomationConfig {
        &self.config
    }

    /// Whether the service is enabled (FR-013, FR-014).
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.config.is_enabled()
    }

    /// The configured automation definitions, in declaration order.
    #[must_use]
    pub fn definitions(&self) -> &[AutomationDefinition] {
        &self.config.automations
    }

    /// Whether an automation has an in-flight run.
    #[must_use]
    pub fn is_running(&self, automation_id: &str) -> bool {
        self.running.lock().contains_key(automation_id)
    }

    /// Look up an enabled automation definition by id.
    #[must_use]
    pub fn definition(&self, id: &str) -> Option<&AutomationDefinition> {
        self.config.get(id).filter(|a| a.enabled)
    }

    /// Enqueue a run for `automation_id` triggered by `trigger`, with `payload`
    /// supplied as prompt context (FR-013, FR-014).
    ///
    /// The run-history record is inserted in the running state before the agent
    /// turn is spawned; the turn's completion finalises the record, dispatches
    /// to the configured targets, and prunes the history (FR-018).
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::UnknownAutomation`] when no enabled automation
    /// matches the id, or a storage error when the run record cannot be written.
    pub async fn enqueue(
        self: &Arc<Self>,
        automation_id: &str,
        trigger: AutomationTrigger,
        payload: &str,
    ) -> anyhow::Result<AutomationRun> {
        let def = self
            .definition(automation_id)
            .cloned()
            .ok_or_else(|| AutomationError::UnknownAutomation(automation_id.to_string()))?;

        let backend = def.backend_label().to_string();
        let run = AutomationRun::start(
            uuid::Uuid::new_v4().to_string(),
            def.id.clone(),
            trigger,
            backend,
        );
        let record = run.clone();
        self.processor
            .storage_op(move |s| s.insert_automation_run(&record))
            .await?;

        self.running.lock().insert(def.id.clone(), run.id.clone());

        let svc = Arc::clone(self);
        let def_for_task = def.clone();
        let payload = payload.to_string();
        let prompt = render_prompt(&def.prompt, &payload);
        let run_for_task = run.clone();
        tokio::spawn(async move {
            svc.execute_run(run_for_task, def_for_task, prompt).await;
        });

        Ok(run)
    }

    /// Enqueue a manual run (the `/automation run` and CLI surfaces).
    ///
    /// # Errors
    ///
    /// As [`Self::enqueue`].
    pub async fn run_now(self: &Arc<Self>, automation_id: &str) -> anyhow::Result<AutomationRun> {
        self.enqueue(automation_id, AutomationTrigger::Manual, "")
            .await
    }

    /// Execute one enqueued run to completion: install the backend override,
    /// run the agent turn, finalise the record, dispatch, and prune (FR-018,
    /// FR-033).
    async fn execute_run(
        self: Arc<Self>,
        run: AutomationRun,
        def: AutomationDefinition,
        prompt: String,
    ) {
        let config = self.processor.load_config_cached();
        let descriptor = backend_descriptor(&config, &run.backend);

        // Create the run's child session and confine its turn to the selected
        // backend before the first tool call is dispatched (FR-033).
        let child = match self.processor.session_manager.create_session_of_kind(
            self.working_dir.clone(),
            codemason_storage::SessionKind::Automation,
        ) {
            Ok(child) => child,
            Err(e) => {
                self.running.lock().remove(&run.automation_id);
                self.finalise(&run, RunOutcome::Error, None).await;
                tracing::warn!(automation = %run.automation_id, error = %e, "automation run: session create failed");
                return;
            }
        };
        // Held only for the duration of the turn, so it is removed on every exit
        // path, including a panic in `run_turn` (FR-033).
        let backend = SessionBackendGuard::install(&child.id, descriptor);
        let result = self.run_turn(&config, &def, &child.id, &prompt).await;
        drop(backend);

        // Clear the in-flight marker BEFORE the terminal record is written, so
        // a reader that observes a terminal outcome can never see the run still
        // reported as running: `is_running` and the persisted outcome would
        // otherwise disagree for the whole of `finalise`'s storage write,
        // dispatch and prune (FR-018).
        self.running.lock().remove(&run.automation_id);

        let (outcome, output_ref) = match result {
            Ok(text) => {
                let path = self.write_output(&run.id, &text);
                (RunOutcome::Success, path)
            }
            Err(e) => {
                tracing::warn!(automation = %run.automation_id, run = %run.id, error = %e, "automation run failed");
                (RunOutcome::Error, Some(child.id.clone()))
            }
        };

        self.finalise(&run, outcome, output_ref).await;
    }

    /// Resolve the agent and run one turn in the child session (FR-033).
    async fn run_turn(
        &self,
        config: &Arc<Config>,
        def: &AutomationDefinition,
        session_id: &str,
        prompt: &str,
    ) -> anyhow::Result<String> {
        let agent_name = def
            .agent
            .clone()
            .unwrap_or_else(|| config.default_agent.clone());
        let mut agent = Arc::unwrap_or_clone(resolve_agent_with_customs_and_model(
            &agent_name,
            config,
            &self.working_dir,
            &self.processor.provider_registry,
        )?);
        agent.mode = AgentMode::Subagent;
        let cancel = Arc::new(AtomicBool::new(false));
        let message = self
            .processor
            .process_message(session_id, prompt, &agent, cancel)
            .await?;
        Ok(message.text_content())
    }

    /// Write the run's full output under `log/automation/<run-id>.md` (FR-018).
    fn write_output(&self, run_id: &str, text: &str) -> Option<String> {
        let dir = self
            .config
            .output_dir
            .clone()
            .unwrap_or_else(|| self.working_dir.join("log").join("automation"));
        if let Err(e) = std::fs::create_dir_all(&dir) {
            tracing::warn!(run = %run_id, dir = %dir.display(), error = %e, "automation run: could not create the output directory");
            return None;
        }
        let path = dir.join(format!("{run_id}.md"));
        if let Err(e) = std::fs::write(&path, text) {
            tracing::warn!(run = %run_id, path = %path.display(), error = %e, "automation run: could not write the run output");
            return None;
        }
        Some(path.display().to_string())
    }

    /// Finalise a run: persist its terminal state, dispatch to third-party
    /// targets, and prune the history to the cap (FR-018).
    async fn finalise(&self, run: &AutomationRun, outcome: RunOutcome, output_ref: Option<String>) {
        let id = run.id.clone();
        let out_ref = output_ref.clone();
        if let Err(e) = self
            .processor
            .storage_op(move |s| s.finish_automation_run(&id, outcome, out_ref.as_deref()))
            .await
        {
            tracing::warn!(
                run = %run.id,
                error = %e,
                "automation run: could not persist the terminal state"
            );
        }

        // Build the terminal view for dispatch/pruning.
        let mut terminal = run.clone();
        terminal.outcome = Some(outcome);
        terminal.ended_at = Some(Utc::now());
        terminal.output_ref = output_ref;

        if let Some(def) = self.config.get(&terminal.automation_id) {
            let run = as_scheduled_run(&terminal, &self.working_dir);
            notify::notify(&def.dispatch, &run).await;
        }
        let automation_id = terminal.automation_id.clone();
        let cap = self.config.run_history_cap;
        if let Err(e) = self
            .processor
            .storage_op(move |s| s.prune_automation_runs(&automation_id, cap))
            .await
        {
            tracing::warn!(
                automation = %terminal.automation_id,
                error = %e,
                "automation run: could not prune run history"
            );
        }
    }

    /// List an automation's run history, newest first (FR-018).
    pub async fn list_runs(
        &self,
        automation_id: &str,
        limit: usize,
    ) -> anyhow::Result<Vec<AutomationRun>> {
        let id = automation_id.to_string();
        self.processor
            .storage_op(move |s| s.list_automation_runs(&id, limit))
            .await
    }

    /// Fetch a single run-history record by id (FR-018).
    pub async fn get_run(&self, run_id: &str) -> anyhow::Result<Option<AutomationRun>> {
        let id = run_id.to_string();
        self.processor
            .storage_op(move |s| s.get_automation_run(&id))
            .await
    }

    /// Spawn the background scheduler loop (FR-014).
    ///
    /// The loop ticks every `scheduler_tick_secs`, enqueues a run for each due
    /// schedule-triggered automation (skipping one whose previous run is still
    /// in flight), and advances its next-due time. A one-shot (`at`) schedule
    /// fires once, also across restarts: the run history tells whether it has.
    #[must_use]
    pub fn spawn_scheduler(self: &Arc<Self>) -> AutomationSchedulerHandle {
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_clone = Arc::clone(&cancel);
        let svc = Arc::clone(self);
        tokio::spawn(async move {
            svc.scheduler_loop(cancel_clone).await;
        });
        AutomationSchedulerHandle { cancel }
    }

    /// Whether the scheduler has started a run of `automation_id` at or after
    /// `due`, according to the stored run history.
    async fn fired_since(&self, automation_id: &str, due: DateTime<Utc>) -> anyhow::Result<bool> {
        let runs = self
            .list_runs(automation_id, self.config.run_history_cap)
            .await?;
        Ok(runs
            .iter()
            .any(|run| run.trigger == AutomationTrigger::Schedule && run.started_at >= due))
    }

    /// The scheduler loop body (FR-014).
    async fn scheduler_loop(self: Arc<Self>, cancel: Arc<AtomicBool>) {
        if !self.is_enabled() {
            return;
        }
        // Seed the next-due time for every schedule automation.
        let now = Utc::now();
        let mut schedule: HashMap<String, (CronSchedule, DateTime<Utc>)> = HashMap::new();
        for def in self.config.enabled_definitions() {
            if let AutomationTriggerKind::Schedule { schedule: expr } = &def.trigger {
                if let Ok(parsed) = parse_schedule(expr, now) {
                    schedule.insert(def.id.clone(), (parsed.schedule, parsed.next_due));
                }
            }
        }
        let tick = self.config.scheduler_tick_secs.max(1);
        loop {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let now = Utc::now();
            for def in self.config.enabled_definitions() {
                // Read only the due time; the not-yet-due case is the common one and
                // must not pay for a `CronSchedule` clone. No entry means a webhook
                // trigger, an invalid schedule or a finished one-shot. It must not be
                // parsed again here: a past `at` time would be due on every tick.
                let Some((due, one_shot)) = schedule
                    .get(&def.id)
                    .map(|(sched, due)| (*due, sched.is_one_shot()))
                else {
                    continue;
                };
                if now >= due && !self.is_running(&def.id) {
                    // The due times live in memory, so after a restart only the run
                    // history tells that a one-shot has already fired.
                    if one_shot {
                        match self.fired_since(&def.id, due).await {
                            Ok(false) => {}
                            Ok(true) => {
                                schedule.remove(&def.id);
                                continue;
                            }
                            Err(e) => {
                                tracing::warn!(automation = %def.id, error = %e, "automation scheduler: could not read the run history; retrying next tick");
                                continue;
                            }
                        }
                    }
                    if let Err(e) = self.enqueue(&def.id, AutomationTrigger::Schedule, "").await {
                        tracing::warn!(automation = %def.id, error = %e, "automation scheduler: enqueue failed");
                        // A one-shot has no later due time, so it is tried again.
                        if one_shot {
                            continue;
                        }
                    }
                    // Clone the schedule only on the due path, then advance or drop it.
                    let sched = schedule.get(&def.id).map(|(s, _)| s.clone());
                    if let Some(sched) = sched {
                        match sched.advance_next_due(due, now) {
                            Some(next) => {
                                schedule.insert(def.id.clone(), (sched, next));
                            }
                            None => {
                                schedule.remove(&def.id);
                            }
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(tick)).await;
        }
    }
}

/// Handle to the background automation scheduler task (FR-014).
pub struct AutomationSchedulerHandle {
    cancel: Arc<AtomicBool>,
}

impl AutomationSchedulerHandle {
    /// Signal the scheduler loop to stop.
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Drop for AutomationSchedulerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// `run` as the record the notifications are built from.
fn as_scheduled_run(run: &AutomationRun, directory: &std::path::Path) -> ScheduledRun {
    ScheduledRun {
        id: run.id.clone(),
        source: JobSource::Config,
        job_id: run.automation_id.clone(),
        directory: directory.display().to_string(),
        trigger: match run.trigger {
            AutomationTrigger::Webhook => RunTrigger::Webhook,
            AutomationTrigger::Schedule => RunTrigger::Schedule,
            AutomationTrigger::Manual => RunTrigger::Manual,
        },
        started_at: run.started_at,
        ended_at: run.ended_at,
        outcome: run.outcome,
        backend: run.backend.clone(),
        output_ref: run.output_ref.clone(),
        session_id: None,
        detail: None,
        suspended: false,
    }
}
