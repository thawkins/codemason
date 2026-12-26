//! Background cron scheduler for the agent cron system (spec `agentchron`).
//!
//! This module implements the background scheduler loop that periodically
//! (at most every 30 seconds) evaluates all enabled cron events and
//! fires those whose next-due time has passed (FR-010).
//!
//! The scheduler runs on a dedicated `tokio::spawn` background task so it
//! never blocks the interactive TUI event loop (FR-017).
//!
//! ## T-010: Agent spawning and next_due advancement
//!
//! When a due event is found, the scheduler spawns a background agent run in the
//! schedule's own session (`SessionKind::Cron`, titled with the event id) and
//! advances `next_due`/disables it (FR-004, FR-005). The session is the one an
//! earlier fire of the same event opened, restarted with its history reset, or a
//! new one when the event has never fired - so a schedule keeps one row the user
//! can open and read in the Sessions pane, and each run starts from an empty
//! history rather than carrying the previous run's transcript into its requests.
//! Which session that is is recorded on the event (`cron_events.session_id`), so
//! the session's title stays display only. A fire holds the session's reservation
//! from the free/busy decision to the launch ([`codemason_agent::task::SessionReservation`]),
//! so a scheduled fire and a **Run now** can never start two turns in it.
//! For repeating events, `next_due` is advanced by one duration interval. For
//! one-shot events, the event is disabled so it does not fire again. Each
//! execution is logged to `<working_dir>/log/cron-<timestamp>.jsonl` (FR-003,
//! FR-006).
//!
//! ## T-011: Disabled-skip + unknown-agent-guard
//!
//! Disabled due events are queried separately and logged as `"skipped"`
//! (FR-007, FR-011) - they are never fired. Their `next_due` is advanced to
//! prevent re-logging on every tick.
//!
//! Before spawning, the agent type is validated with
//! `resolve_agent_with_customs` (FR-016). Unknown agent types are logged as
//! `"error"` and not spawned; the event is still advanced/disabled so it does
//! not retry on every tick.
//!
//! The no-double-fire guard (T-012, FR-012) prevents a repeating event from
//! firing a second concurrent run while its previous execution is still active.
//! `RunningEvents` records the task each fire started, and the guard asks that
//! task's own status rather than trusting the record: a run that has finished,
//! been cancelled or disappeared frees the event at the next tick, so the guard
//! can only ever overlap-proof a schedule, never wedge one.
//!
//! See `specs/agentchron/SPEC.md` for the full specification.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::Utc;
use codemason_storage::Storage;
use codemason_tools_core::cron_log::{CronOutcome, log_cron_execution};

use super::App;
use super::state::LogLevel;

/// The run each repeating event's previous fire started, keyed by event id: the
/// task id is what makes the no-double-fire guard (FR-012) answerable, because
/// the task's own status says whether that run is still going.
///
/// It is a record, not a verdict. [`previous_run_active`] asks the task registry
/// before treating an entry as "still running", so an entry whose completion
/// went unobserved cannot block the schedule for ever.
type RunningEvents = Arc<Mutex<HashMap<String, String>>>;

/// Scheduler tick interval (FR-010: at most every 30 seconds).
const CRON_TICK_INTERVAL_SECS: u64 = 30;

/// Synthetic parent session ID the task of a cron-spawned run is registered
/// under.
///
/// The run has a session of its own (see [`spawn_agent_run`]), which is what the
/// user opens; this id belongs to no session, so the task is not reported as a
/// sub-agent of the session it runs in, exactly as it was not before the run got
/// a session.
const CRON_PARENT_SESSION_ID: &str = "cron-scheduler";

/// Whether a cron event repeats (FR-012): it has a repeat duration and is
/// not a one-shot schedule.
fn is_repeating_event(event: &codemason_storage::CronEventRow) -> bool {
    event.duration_secs.is_some() && event.schedule_form != "one_shot"
}

/// Handle to the background cron scheduler task.
///
/// Created by [`start_cron_scheduler`] and used to stop the scheduler
/// cleanly on TUI shutdown. The scheduler is also stopped automatically
/// when the handle is dropped.
pub struct CronSchedulerHandle {
    cancel: Arc<AtomicBool>,
}

impl CronSchedulerHandle {
    /// Signal the scheduler loop to stop.
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Drop for CronSchedulerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Start the background cron scheduler (FR-010, FR-017).
///
/// Returns a [`CronSchedulerHandle`] that can be used to stop the
/// scheduler on shutdown. The scheduler runs on a background tokio task
/// and never blocks the TUI event loop.
///
/// # Arguments
///
/// - `storage` - shared SQLite storage handle for querying due cron events.
/// - `session_processor` - shared session processor for spawning agent runs
///   via the `new_agent` / `spawn_background` path (FR-004, FR-005).
/// - `working_dir` - project working directory used for execution logging
///   (`<working_dir>/log/cron-<timestamp>.jsonl`).
pub fn start_cron_scheduler(
    storage: Arc<Storage>,
    session_processor: Arc<codemason_agent::session::processor::SessionProcessor>,
    working_dir: PathBuf,
) -> CronSchedulerHandle {
    start_cron_scheduler_every(
        storage,
        session_processor,
        working_dir,
        Duration::from_secs(CRON_TICK_INTERVAL_SECS),
    )
}

/// [`start_cron_scheduler`] with an explicit tick interval.
///
/// The real scheduler ticks every [`CRON_TICK_INTERVAL_SECS`]; a test that has
/// to prove a repeating event fires *again* cannot wait 30 s per tick, so it
/// passes a short interval here. Nothing else differs, so the tick body and the
/// sleep between ticks are the ones a real run executes.
///
/// # Arguments
///
/// The arguments of [`start_cron_scheduler`], plus:
///
/// - `tick` - how long the loop sleeps between ticks.
#[doc(hidden)]
pub fn start_cron_scheduler_every(
    storage: Arc<Storage>,
    session_processor: Arc<codemason_agent::session::processor::SessionProcessor>,
    working_dir: PathBuf,
    tick: Duration,
) -> CronSchedulerHandle {
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_clone = Arc::clone(&cancel);
    let running_events: RunningEvents = Arc::new(Mutex::new(HashMap::new()));
    tokio::spawn(async move {
        cron_scheduler_loop(
            storage,
            session_processor,
            working_dir,
            cancel_clone,
            running_events,
            tick,
        )
        .await;
    });
    CronSchedulerHandle { cancel }
}

/// The main scheduler loop: tick every `tick`, evaluate due events.
///
/// Exits cleanly when the `cancel` flag is set.
async fn cron_scheduler_loop(
    storage: Arc<Storage>,
    session_processor: Arc<codemason_agent::session::processor::SessionProcessor>,
    working_dir: PathBuf,
    cancel: Arc<AtomicBool>,
    running_events: RunningEvents,
    tick: Duration,
) {
    tracing::info!("Cron scheduler started ({}s tick)", tick.as_secs_f64());

    loop {
        if cancel.load(Ordering::Relaxed) {
            tracing::info!("Cron scheduler stopping (cancel signal)");
            break;
        }

        // Execute one tick.
        cron_tick(&storage, &session_processor, &working_dir, &running_events).await;

        // Idle-CPU fix: wait for the next tick with a single long sleep
        // instead of a 1 s interruptible poll. The old loop woke once per
        // second purely to re-check the cancel flag (process-lifetime cost
        // for zero benefit - shutdown just waited out the current second).
        // A sleep longer than force-exit (3 s after loop teardown) needs no
        // responsiveness: cancellation now takes effect at most one full
        // tick late, which the 30 s tick interval already bounds.
        tokio::time::sleep(tick).await;
    }

    tracing::info!("Cron scheduler stopped");
}

/// Execute one scheduler tick: query due events and process them (FR-004,
/// FR-005, FR-007, FR-011, FR-016).
///
/// Queries [`Storage::list_due_cron_events`] for enabled events whose
/// `next_due` has passed. For each due event:
///
/// - **Repeating** (FR-004): spawns a background agent run via
///   `spawn_background` and advances `next_due` by one duration interval.
/// - **One-shot** (FR-005): spawns a background agent run and disables the
///   event so it does not fire again.
///
/// Before spawning, the agent type is validated (FR-016); unknown agents are
/// logged as `"error"` and not spawned.
///
/// Disabled due events are also queried and logged as `"skipped"` (FR-007,
/// FR-011). Their `next_due` is advanced so they are not re-logged every tick.
///
/// Each execution is logged to `<working_dir>/log/cron-<timestamp>.jsonl`
/// (FR-003, FR-006).
///
/// FR-012 (no-double-fire): before firing a repeating event, the scheduler asks
/// [`previous_run_active`] whether the run this event started last time is still
/// going. If it is, the current cycle is skipped and logged as `"skipped"`
/// instead of spawning a second concurrent run.
async fn cron_tick(
    storage: &Storage,
    session_processor: &codemason_agent::session::processor::SessionProcessor,
    working_dir: &std::path::Path,
    running_events: &RunningEvents,
) {
    let now = Utc::now();

    // Process enabled due events (fire or log error for unknown agent).
    match storage.list_due_cron_events(&now) {
        Ok(events) => {
            if events.is_empty() {
                tracing::debug!("Cron tick: no due events");
            } else {
                tracing::info!("Cron tick: {} due event(s)", events.len());
                // Idle-CPU fix: the agent-types filesystem scan is only
                // needed when an event is actually about to fire. Loading
                // it unconditionally scanned the agents directories every
                // 30 s even with zero cron events configured.
                let (all_agents, _) = codemason_agent::agent::load_all_agents(working_dir);
                for event in &events {
                    // A research schedule runs `/research update`, not an
                    // agent, and keeps its own no-double-fire record.
                    if event.agent_type == codemason_agent::scheduled::handler::RESEARCH_AGENT {
                        fire_research_event(
                            storage,
                            session_processor,
                            working_dir,
                            event,
                            now,
                            running_events,
                        );
                        continue;
                    }
                    // FR-012: no-double-fire guard for repeating events.
                    // If this repeating event's previous execution is still
                    // running, skip this cycle and log "skipped".
                    let is_repeating = is_repeating_event(event);
                    if is_repeating
                        && previous_run_active(session_processor, running_events, &event.id).await
                    {
                        tracing::info!(
                            event_id = %event.id,
                            "Skipping due repeating event - previous execution still running (FR-012)",
                        );
                        log_cron_execution(
                            working_dir,
                            &event.id,
                            &event.agent_type,
                            &event.prompt,
                            &event.schedule_raw,
                            CronOutcome::Skipped,
                            Some("Previous execution still running"),
                            None,
                        );
                        // Advance next_due so this cycle is not re-evaluated
                        // on every subsequent tick.
                        advance_repeating_event(storage, event, now);
                        continue;
                    }

                    fire_cron_event(
                        storage,
                        session_processor,
                        working_dir,
                        event,
                        now,
                        running_events,
                        &all_agents,
                    )
                    .await;
                }
            }
        }
        Err(e) => {
            tracing::warn!(error = %e, "Cron tick: failed to list due events");
        }
    }

    // Process disabled due events: log "skipped" and advance next_due
    // (FR-007, FR-011).
    match storage.list_disabled_due_cron_events(&now) {
        Ok(events) => {
            if !events.is_empty() {
                tracing::debug!("Cron tick: {} disabled due event(s) to skip", events.len());
                for event in &events {
                    skip_disabled_event(storage, working_dir, event, now);
                }
            }
        }
        Err(e) => {
            tracing::warn!(error = %e, "Cron tick: failed to list disabled due events");
        }
    }
}

/// Whether the run a repeating event started last time is still going
/// (FR-012), asked in a way that can answer "no".
///
/// The recorded task's own status is the verdict: a run that finished, failed,
/// was cancelled or has left the registry frees the event, and the entry is
/// dropped so the next fire records its own run. The record alone is not
/// enough, because nothing else is guaranteed to clear it - the completion
/// monitor polls every five seconds - and neither is "not finished", because a
/// parked run is not executing: see [`still_executing`]. A schedule that stops
/// starting runs and only runs when someone presses Run now is that wedge, so
/// the guard reads the live state instead of trusting the record.
///
/// The two unanswerable cases stay on the safe side and skip the cycle: a
/// poisoned lock (we cannot tell what ran) and a missing `AgentManager` (there
/// is nothing to ask).
///
/// # Arguments
///
/// * `session_processor` - the processor holding the task registry.
/// * `running_events` - the task ids the scheduler recorded, by event id.
/// * `event_id` - the repeating event that has come due.
///
/// # Returns
///
/// `true` while that run is still executing, `false` when the event may fire.
async fn previous_run_active(
    session_processor: &codemason_agent::session::processor::SessionProcessor,
    running_events: &RunningEvents,
    event_id: &str,
) -> bool {
    // The task id is copied out before the await: holding the lock across it
    // would block every other tick and every completion monitor.
    let recorded = match running_events.lock() {
        Ok(events) => events.get(event_id).cloned(),
        Err(_) => return true,
    };
    let Some(task_id) = recorded else {
        return false;
    };
    let Some(manager) = session_processor.agent_manager.get() else {
        return true;
    };
    let running = manager
        .get_task(&task_id)
        .await
        .is_some_and(|entry| still_executing(&entry.status));
    if !running {
        forget_run(running_events, event_id, &task_id);
    }
    running
}

/// Whether a run in this status is still executing its turn (FR-012).
///
/// The no-double-fire guard asks whether the previous run is *going*, which is
/// not [`codemason_agent::task::TaskStatus::is_terminal`]: a `Suspended` run is
/// parked - nothing resumes or ends it on its own - so a schedule that waited
/// for one to finish would never fire again while its `next_due` went on
/// advancing, which is a schedule that silently stops and the one thing this
/// guard exists to avoid the opposite of. A run being terminated is still
/// executing until it stops, so `Terminating` holds the cycle.
///
/// A run that is parked and later resumed can therefore overlap the run the
/// schedule started meanwhile. That is the deliberate trade: the schedule keeps
/// its clock, and the alternative is a schedule that never comes back.
///
/// # Arguments
///
/// * `status` - the status the task registry reports for the recorded run.
///
/// # Returns
///
/// `true` while the run will still be executing when the next cycle comes due.
#[must_use]
pub fn still_executing(status: &codemason_agent::task::TaskStatus) -> bool {
    use codemason_agent::task::TaskStatus;
    matches!(status, TaskStatus::Running | TaskStatus::Terminating)
}

/// Drop the record of `event_id`'s run, but only while it still names
/// `task_id`.
///
/// The comparison is what keeps a late observer honest: the guard drops a record
/// as soon as its run is no longer executing, and the next cycle records its own,
/// so a completion monitor that cleared the slot on its own clock could erase the
/// record of a run that had only just started - and a guard with no record fires
/// into a run that is still going.
///
/// # Arguments
///
/// * `running_events` - the task ids the scheduler recorded, by event id.
/// * `event_id` - the event whose record is being cleared.
/// * `task_id` - the run the caller observed finishing.
///
/// # Returns
///
/// `true` when the record named that run and has been cleared.
fn forget_run(running_events: &RunningEvents, event_id: &str, task_id: &str) -> bool {
    let Ok(mut events) = running_events.lock() else {
        return false;
    };
    if events
        .get(event_id)
        .is_some_and(|recorded| recorded == task_id)
    {
        events.remove(event_id);
        return true;
    }
    false
}

/// Fire a single due cron event: spawn an agent run and advance/disable.
///
/// FR-004 (repeating): spawn agent run + advance `next_due` by one interval.
/// FR-005 (one-shot): spawn agent run + disable event.
/// FR-016: unknown agent types are logged as `"error"` and not spawned.
/// FR-012: after a successful spawn of a repeating event, the event ID is
/// added to `running_events` so subsequent ticks skip it while the run is
/// active. A monitor task removes the ID when the background run completes.
async fn fire_cron_event(
    storage: &Storage,
    session_processor: &codemason_agent::session::processor::SessionProcessor,
    working_dir: &std::path::Path,
    event: &codemason_storage::CronEventRow,
    now: chrono::DateTime<Utc>,
    running_events: &RunningEvents,
    all_agents: &[Arc<codemason_agent::agent::AgentInfo>],
) {
    tracing::info!(
        event_id = %event.id,
        agent_type = %event.agent_type,
        schedule_form = %event.schedule_form,
        "Firing cron event",
    );

    // FR-016: validate the agent type before spawning. If the agent type is
    // unknown to the system (not a built-in and no custom OASF definition),
    // log "error" and skip the spawn.
    let agent_known = all_agents.iter().any(|a| a.name == event.agent_type);
    if !agent_known {
        tracing::warn!(
            event_id = %event.id,
            agent_type = %event.agent_type,
            "Unknown agent type for cron event; skipping spawn",
        );

        log_cron_execution(
            working_dir,
            &event.id,
            &event.agent_type,
            &event.prompt,
            &event.schedule_raw,
            CronOutcome::Error,
            Some(&format!("Unknown agent type: {}", event.agent_type)),
            None,
        );

        // Still advance/disable so the event doesn't retry on every tick.
        advance_or_disable_after_error(storage, event, now);
        return;
    }

    // Determine if this is a repeating or one-shot event.
    let is_repeating = is_repeating_event(event);

    // Attempt to spawn a background agent run via the new_agent path, with the
    // cross-run loop state injected for a stateful event (FR-004).
    let effective_prompt = effective_prompt(event, working_dir);
    let spawn_result =
        spawn_agent_run(session_processor, event, &effective_prompt, working_dir).await;

    // Always advance/disable after the spawn attempt, so the event does not
    // fire again on the next tick regardless of spawn success or failure.
    if is_repeating {
        // FR-004: advance next_due by one duration interval.
        advance_repeating_event(storage, event, now);
    } else {
        // FR-005: disable the one-shot event so it does not fire again.
        if let Err(e) = storage.set_cron_event_enabled(&event.id, false) {
            tracing::warn!(
                event_id = %event.id,
                error = %e,
                "Failed to disable one-shot cron event after firing",
            );
        }
    }

    // Log the execution outcome (FR-003, FR-006).
    match spawn_result {
        Ok(task_entry) => {
            // FR-012: for repeating events, record the run this fire started so
            // the next tick can ask whether it is still going (the entry alone
            // never decides that - see `previous_run_active`).
            if is_repeating {
                if let Ok(mut events) = running_events.lock() {
                    events.insert(event.id.clone(), task_entry.id.clone());
                }
                spawn_completion_monitor(
                    session_processor,
                    &task_entry.id,
                    event.id.clone(),
                    Arc::clone(running_events),
                    event.stateful,
                    working_dir.to_path_buf(),
                );
            }

            log_cron_execution(
                working_dir,
                &event.id,
                &event.agent_type,
                &event.prompt,
                &event.schedule_raw,
                CronOutcome::Success,
                None,
                Some(&task_entry.id),
            );
        }
        Err(e) => {
            tracing::warn!(
                event_id = %event.id,
                agent_type = %event.agent_type,
                error = %e,
                "Failed to spawn agent run for cron event",
            );

            log_cron_execution(
                working_dir,
                &event.id,
                &event.agent_type,
                &event.prompt,
                &event.schedule_raw,
                CronOutcome::Error,
                Some(&e.to_string()),
                None,
            );
        }
    }
}

/// The marker a research schedule's running update leaves in
/// [`RunningEvents`] in place of a task id: the update runs in its own tokio
/// task, not in the agent task registry, so the record is the verdict and the
/// task removes it when it ends.
const RESEARCH_RUN_MARKER: &str = "research-update";

/// Fire a due research schedule (`agent_type` [`RESEARCH_AGENT`]).
///
/// Skips the cycle while the previous update of the same event is still
/// running, otherwise starts [`start_research_schedule_run`] and advances (or,
/// for a one-shot, disables) the event exactly as an agent event is.
///
/// [`RESEARCH_AGENT`]: codemason_agent::scheduled::handler::RESEARCH_AGENT
fn fire_research_event(
    storage: &Storage,
    session_processor: &codemason_agent::session::processor::SessionProcessor,
    working_dir: &std::path::Path,
    event: &codemason_storage::CronEventRow,
    now: chrono::DateTime<Utc>,
    running_events: &RunningEvents,
) {
    let running = running_events
        .lock()
        .map_or(true, |events| events.contains_key(&event.id));
    let is_repeating = is_repeating_event(event);
    if running {
        log_cron_execution(
            working_dir,
            &event.id,
            &event.agent_type,
            &event.prompt,
            &event.schedule_raw,
            CronOutcome::Skipped,
            Some("Previous research update still running"),
            None,
        );
        if is_repeating {
            advance_repeating_event(storage, event, now);
        }
        return;
    }
    let started = start_research_schedule_run(
        session_processor,
        working_dir,
        event,
        Some(Arc::clone(running_events)),
    );
    if is_repeating {
        advance_repeating_event(storage, event, now);
    } else if let Err(e) = storage.set_cron_event_enabled(&event.id, false) {
        tracing::warn!(event_id = %event.id, error = %e, "Failed to disable one-shot research schedule");
    }
    if let Err(reason) = started {
        log_cron_execution(
            working_dir,
            &event.id,
            &event.agent_type,
            &event.prompt,
            &event.schedule_raw,
            CronOutcome::Error,
            Some(&reason),
            None,
        );
    }
}

/// Start the update a research schedule names, in its own task.
///
/// The task logs the outcome to the cron log, publishes a
/// [`ResearchAlert`](crate::app::research_schedule::ResearchAlert) when
/// findings changed, and clears the event's [`RunningEvents`] record (when one
/// was passed) as it ends.
///
/// The item is claimed process-wide
/// ([`ItemRunClaim`](codemason_research::run_claim::ItemRunClaim)) for the
/// whole update, so a Run now, a second scheduled fire or an interactive run
/// of the same item cannot write the report at the same time.
///
/// # Errors
/// Returns a message when the event's prompt is not a research schedule
/// prompt, or when the item is already being run or changed.
pub(crate) fn start_research_schedule_run(
    session_processor: &codemason_agent::session::processor::SessionProcessor,
    working_dir: &std::path::Path,
    event: &codemason_storage::CronEventRow,
    running_events: Option<RunningEvents>,
) -> Result<(), String> {
    use crate::app::research_schedule::{
        ScheduleDeps, parse_research_cron_prompt, run_scheduled_update,
    };
    let Some((name, notify_always)) = parse_research_cron_prompt(&event.prompt) else {
        return Err(format!(
            "`{}` is not a research schedule prompt (expected `/research update <name>`)",
            event.prompt
        ));
    };
    let Some(claim) = codemason_research::run_claim::ItemRunClaim::try_claim(
        &working_dir.join("research"),
        &name,
    ) else {
        return Err(format!(
            "research/{name} is already being run or changed; try again when it finishes"
        ));
    };
    if let Some(events) = &running_events
        && let Ok(mut events) = events.lock()
    {
        events.insert(event.id.clone(), RESEARCH_RUN_MARKER.to_string());
    }
    let deps = ScheduleDeps::from_processor(session_processor, working_dir);
    let working_dir = working_dir.to_path_buf();
    let event = event.clone();
    tokio::spawn(async move {
        let _claim = claim;
        let result = run_scheduled_update(&deps, &working_dir, &name, notify_always).await;
        if let Some(events) = &running_events
            && let Ok(mut events) = events.lock()
        {
            events.remove(&event.id);
        }
        let (outcome, detail) = match &result {
            Ok(Some(alert)) => (CronOutcome::Success, Some(alert.message(&working_dir))),
            Ok(None) => (
                CronOutcome::Success,
                Some("no findings changed".to_string()),
            ),
            Err(e) => (CronOutcome::Error, Some(e.clone())),
        };
        log_cron_execution(
            &working_dir,
            &event.id,
            &event.agent_type,
            &event.prompt,
            &event.schedule_raw,
            outcome,
            detail.as_deref(),
            None,
        );
        match result {
            Ok(Some(alert)) => deps.publish(&alert),
            Ok(None) => {}
            Err(e) => tracing::warn!(event_id = %event.id, error = %e, "research schedule failed"),
        }
    });
    Ok(())
}

/// Spawn a background agent run for a due cron event via the `new_agent` path.
///
/// The run gets the schedule's own session ([`codemason_storage::SessionKind::Cron`],
/// titled with the event id): the session an earlier fire of the same event
/// opened, restarted with its history reset, or a new one when the event has
/// never fired. The session exists before the task is launched, so a scheduled
/// run is a session the user can open and read in the Sessions pane rather than
/// an invisible child of a parent session that does not exist. The task itself
/// is registered under [`CRON_PARENT_SESSION_ID`], so it is not reported as a
/// sub-agent of the session it runs in.
///
/// Each fire *restarts* that session instead of opening another one: the job that
/// comes round every hour is the same job, so it keeps one row. Whether the
/// history it starts from is empty is the event's own choice
/// ([`codemason_storage::CronEventRow::reset_session`]): by default the previous
/// run's transcript is deleted before the run is spawned, because it would
/// otherwise be context every later request carries and pays for; an event
/// created to keep it continues the conversation its last run left. A session
/// created here is deleted again when the task cannot be launched, so a refused
/// run leaves no row behind; a restarted one is kept, because it is the
/// schedule's row and the next fire will use it again.
async fn spawn_agent_run(
    session_processor: &codemason_agent::session::processor::SessionProcessor,
    event: &codemason_storage::CronEventRow,
    prompt: &str,
    working_dir: &std::path::Path,
) -> anyhow::Result<codemason_agent::task::TaskEntry> {
    let agent_manager = session_processor
        .agent_manager
        .get()
        .ok_or_else(|| anyhow::anyhow!("AgentManager not initialized"))?
        .clone();

    let storage = session_processor.session_manager.storage();
    let reused = storage.cron_session_of_event(&event.id)?;
    let created = reused.is_none();
    let session_id = match reused {
        Some(id) => id,
        None => create_cron_session(session_processor, event, working_dir)?,
    };
    // The session is this fire's from here until the task is registered
    // (`spawn_in_session` hands the reservation over). The free/busy check, the
    // optional reset and the launch are therefore one step: a scheduled fire and
    // a **Run now** cannot both decide the session is free and then start a turn
    // in it, interleaving their transcript writes and overwriting its suspension
    // flag. A `--keep-session` event has no reset at all, which is exactly when
    // that gap used to be widest.
    let mut reserved = match agent_manager.reserve_session(&session_id) {
        Ok(reserved) => reserved,
        Err(e) => {
            if created {
                delete_refused_cron_session(session_processor, event, &session_id);
            }
            return Err(e);
        }
    };
    // Only a schedule that restarts its session loses the history: one created
    // with `reset_session` off is meant to carry it, so the run continues the
    // conversation its predecessor left.
    if !created && event.reset_session {
        reset_cron_session(session_processor, &agent_manager, &session_id).await?;
    }

    let run = agent_manager
        .spawn_in_session(
            &mut reserved,
            CRON_PARENT_SESSION_ID,
            &event.agent_type,
            prompt,
            None, // no model override - use the configured default
            working_dir,
        )
        .await;
    // Released here rather than at the end of the function: a launch that failed
    // leaves the reservation ours to drop, and the session about to be deleted
    // must not keep a flag that says a run is going in it.
    drop(reserved);
    if created
        && run.is_err()
        && let Err(e) = session_processor
            .session_manager
            .delete_session(&session_id)
    {
        tracing::warn!(
            event_id = %event.id,
            session = %session_id,
            error = %e,
            "Failed to delete the session of a cron run that did not launch",
        );
    }
    run
}

/// Delete the session a fire opened for itself when no run could be launched in
/// it, so a refused fire leaves no row behind.
///
/// # Arguments
///
/// * `session_processor` - the processor whose session manager owns the session.
/// * `event` - the event being fired, for the log line.
/// * `session_id` - the session the fire created and never used.
fn delete_refused_cron_session(
    session_processor: &codemason_agent::session::processor::SessionProcessor,
    event: &codemason_storage::CronEventRow,
    session_id: &str,
) {
    if let Err(e) = session_processor.session_manager.delete_session(session_id) {
        tracing::warn!(
            event_id = %event.id,
            session = %session_id,
            error = %e,
            "Failed to delete the session of a cron run that could not start",
        );
    }
}

/// Open the session a schedule's runs live in, titled with the event id, and
/// return its id.
///
/// The event id is what the schedule is called, so it is what its session is
/// called: the row's clock says where the session came from. The title is
/// display only, though - the fire finds the session by the association recorded
/// on the event ([`codemason_storage::Storage::set_cron_event_session`]), which
/// is written here so the binding exists from the first fire and a later rename
/// cannot hand the schedule another session.
///
/// # Arguments
///
/// * `session_processor` - the processor whose session manager owns the session.
/// * `event` - the event being fired.
/// * `working_dir` - the directory the run works in, which the session keeps.
///
/// # Returns
///
/// The new session's id.
///
/// # Errors
///
/// Returns an error when the session cannot be created or persisted.
fn create_cron_session(
    session_processor: &codemason_agent::session::processor::SessionProcessor,
    event: &codemason_storage::CronEventRow,
    working_dir: &std::path::Path,
) -> anyhow::Result<String> {
    let session = session_processor.session_manager.create_session_of_kind(
        working_dir.to_path_buf(),
        codemason_storage::SessionKind::Cron,
    )?;
    let storage = session_processor.session_manager.storage();
    if let Err(e) = storage.set_cron_event_session(&event.id, &session.id) {
        tracing::warn!(
            event_id = %event.id,
            session = %session.id,
            error = %e,
            "Cron session created without being bound to its event",
        );
    }
    if let Err(e) = storage.update_session(&session.id, &event.id) {
        tracing::warn!(
            event_id = %event.id,
            session = %session.id,
            error = %e,
            "Cron session created without its event id as its title",
        );
    }
    Ok(session.id)
}

/// Return a schedule's session to the state its first run started from: every
/// message gone, no unread mark, and every cached copy of the conversation
/// dropped, so the run about to start is not handed the transcript of the run
/// before it.
///
/// It is the storage half of [`super::App::reset_session_by_id`] - the two
/// things that method adds are the session's open view, which this path cannot
/// reach because the scheduler runs off the UI thread, and its step bookkeeping.
/// Deleting the rows is not enough on its own: the processor's session state (its
/// converted chat messages and the token count that sizes the next compaction
/// check) and the cached remote conversation both hold the history too, and
/// either would put it back in the next request.
///
/// A run still executing in the session is refused rather than overwritten: its
/// transcript is being written right now, and the schedule's own no-double-fire
/// guard (FR-012) is what keeps that from being the ordinary case.
///
/// # Arguments
///
/// * `session_processor` - the processor holding the session's state cache.
/// * `agent_manager` - the task registry the executing-run check reads.
/// * `session_id` - the session to reset.
///
/// # Errors
///
/// Returns an error when a run is still executing in the session, or when the
/// stored history cannot be deleted.
async fn reset_cron_session(
    session_processor: &codemason_agent::session::processor::SessionProcessor,
    agent_manager: &std::sync::Arc<codemason_agent::task::AgentManager>,
    session_id: &str,
) -> anyhow::Result<()> {
    let executing = agent_manager
        .tasks_snapshot()
        .await
        .into_iter()
        .any(|task| task.child_session_id == session_id && still_executing(&task.status));
    if executing {
        anyhow::bail!(
            "a run of this schedule is still executing; wait for it to finish, or stop it"
        );
    }

    let storage = session_processor.session_manager.storage();
    let removed = storage.delete_messages(session_id)?;
    storage.set_session_unread(session_id, false)?;
    super::session_ops::recover_poisoned(
        session_processor
            .session_manager
            .session_state_cache(session_id)
            .lock(),
        "session_state",
    )
    .clear();
    codemason_agent::backend::forget_remote_sessions_for_local(session_id);
    // The session's open view is the last copy of the history just deleted, and
    // this path runs on the scheduler's thread, off the UI, so it cannot reset
    // that view itself. Publishing the reset here - before the run is spawned, so
    // before any of the new turn's events - gives the app the ordered
    // notification it needs: the view is emptied, then the run's own events
    // draw into the empty transcript instead of onto the deleted one.
    session_processor
        .event_bus
        .publish(codemason_agent::event::Event::SessionHistoryReset {
            session_id: session_id.to_string(),
        });
    tracing::info!(
        session = %session_id,
        removed,
        "Reset the session of a scheduled run before restarting it",
    );
    Ok(())
}

/// Spawn a background monitor task that polls the AgentManager until the
/// spawned agent run reaches a terminal status, then drops the event's record
/// from `running_events` (FR-012).
///
/// It is an optimisation, not the verdict: [`previous_run_active`] reads the
/// task's status itself at each tick, so a schedule fires on its own clock even
/// when this poll is late or its observation is missed. What this monitor adds
/// is a timely cleanup, and the stateful pass below, which needs the run's
/// result once it is over.
///
/// This runs on its own tokio task so it does not block the scheduler loop.
/// The poll interval is 5 seconds - short enough for responsiveness but
/// not so frequent as to cause lock contention.
fn spawn_completion_monitor(
    session_processor: &codemason_agent::session::processor::SessionProcessor,
    task_id: &str,
    event_id: String,
    running_events: RunningEvents,
    stateful: bool,
    working_dir: PathBuf,
) {
    let agent_manager = match session_processor.agent_manager.get().cloned() {
        Some(tm) => tm,
        None => {
            // Should not happen (we just spawned via the AgentManager), but
            // if it does, drop the event's record immediately.
            forget_run(&running_events, &event_id, task_id);
            return;
        }
    };

    let task_id = task_id.to_string();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;

            let task = agent_manager.get_task(&task_id).await;
            // The workspace's one "finished" predicate, so a suspended run is
            // not mistaken for a finished one and the stateful pass below never
            // reads a result that is still being written.
            let done = match &task {
                Some(entry) => entry.status.is_terminal(),
                None => true, // task was removed - consider it done
            };
            if done {
                // Cleared only while the record still names this run: the guard
                // drops a record the moment its run stops executing, so by the
                // time this poll lands the slot may hold a newer run's id.
                let cleared = forget_run(&running_events, &event_id, &task_id);
                tracing::info!(
                    event_id = %event_id,
                    task_id = %task_id,
                    cleared,
                    "Cron background run completed",
                );

                // FR-004: For stateful events, parse the completed task's
                // output for `<loop-state>` and `<inbox>` tags.
                if stateful {
                    if let Some(entry) = &task {
                        if let Some(result) = &entry.result {
                            let parsed = codemason_agent::loop_state::parse_tags(result);
                            if !parsed.loop_state.is_empty() {
                                let state = codemason_agent::loop_state::LoopState {
                                    content: parsed.loop_state.clone(),
                                };
                                if let Err(e) = state.save(&working_dir, &event_id) {
                                    tracing::warn!(
                                        event_id = %event_id,
                                        error = %e,
                                        "Failed to save loop state for stateful cron event",
                                    );
                                }
                            }
                            if !parsed.inbox_entries.is_empty() {
                                let entries: Vec<_> = parsed
                                    .inbox_entries
                                    .iter()
                                    .map(|content| {
                                        codemason_agent::loop_state::InboxEntry::new(
                                            &event_id, content,
                                        )
                                    })
                                    .collect();
                                if let Err(e) = codemason_agent::loop_state::write_inbox_entries(
                                    &working_dir,
                                    &entries,
                                ) {
                                    tracing::warn!(
                                        event_id = %event_id,
                                        error = %e,
                                        "Failed to write inbox entries for stateful cron event",
                                    );
                                }
                            }
                        }
                    }
                }

                break;
            }
        }
    });
}

/// Advance a repeating event's `next_due` by one duration interval (FR-004).
///
/// Parses the event's schedule fields from the storage row, reconstructs a
/// `CronSchedule`, calls `advance_next_due`, and persists the new timestamp.
fn advance_repeating_event(
    storage: &Storage,
    event: &codemason_storage::CronEventRow,
    now: chrono::DateTime<Utc>,
) {
    // Parse the current next_due from the stored ISO-8601 string.
    let current_next_due = match chrono::DateTime::parse_from_rfc3339(&event.next_due) {
        Ok(dt) => dt.with_timezone(&Utc),
        Err(e) => {
            tracing::warn!(
                event_id = %event.id,
                next_due = %event.next_due,
                error = %e,
                "Failed to parse next_due; skipping advancement",
            );
            return;
        }
    };

    // Parse the schedule form.
    let form = match serde_json::from_str::<codemason_types::CronForm>(&format!(
        "\"{}\"",
        event.schedule_form
    )) {
        Ok(f) => f,
        Err(e) => {
            tracing::warn!(
                event_id = %event.id,
                form = %event.schedule_form,
                error = %e,
                "Failed to parse schedule form; skipping advancement",
            );
            return;
        }
    };

    // Parse start_at (optional, only for OneShot and RepeatFrom).
    let start_at = event
        .start_at
        .as_deref()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc));

    // Reconstruct the CronSchedule.
    let schedule = codemason_types::CronSchedule {
        form,
        start_at,
        duration_secs: event.duration_secs,
    };

    // Compute the advanced next_due.
    match schedule.advance_next_due(current_next_due, now) {
        Some(new_next_due) => {
            if let Err(e) = storage.update_cron_event_next_due(&event.id, &new_next_due, Some(&now))
            {
                tracing::warn!(
                    event_id = %event.id,
                    error = %e,
                    "Failed to update next_due after firing",
                );
            }
            tracing::info!(
                event_id = %event.id,
                new_next_due = %new_next_due,
                "Advanced cron event next_due",
            );
        }
        None => {
            // This should not happen for repeating events, but handle gracefully.
            tracing::warn!(
                event_id = %event.id,
                "advance_next_due returned None for a repeating event; disabling",
            );
            // FUNC-027: surface a failed disable instead of swallowing it - a
            // silent failure means the event is re-evaluated on every tick.
            if let Err(e) = storage.set_cron_event_enabled(&event.id, false) {
                tracing::warn!(
                    event_id = %event.id,
                    error = %e,
                    "failed to disable cron event after advance_next_due returned None"
                );
            }
        }
    }
}

/// Advance or disable an event after a non-spawn error (e.g. unknown agent
/// type). This prevents the event from being re-evaluated on every subsequent
/// tick.
///
/// - **Repeating**: advance `next_due` by one interval (same as a normal fire).
/// - **One-shot**: disable the event.
fn advance_or_disable_after_error(
    storage: &Storage,
    event: &codemason_storage::CronEventRow,
    now: chrono::DateTime<Utc>,
) {
    let is_repeating = is_repeating_event(event);
    if is_repeating {
        advance_repeating_event(storage, event, now);
    } else if let Err(e) = storage.set_cron_event_enabled(&event.id, false) {
        tracing::warn!(
            event_id = %event.id,
            error = %e,
            "Failed to disable one-shot cron event after error",
        );
    }
}

/// Skip a disabled due event (FR-007, FR-011).
///
/// Logs a `"skipped"` outcome and advances `next_due` so the event is not
/// re-logged on every tick:
///
/// - **Repeating**: advance `next_due` by one interval.
/// - **One-shot**: set `next_due` to a far-future timestamp so it never
///   becomes due again (the event is already disabled).
///
/// Does **not** spawn an agent run (FR-011: "shall not fire").
fn skip_disabled_event(
    storage: &Storage,
    working_dir: &std::path::Path,
    event: &codemason_storage::CronEventRow,
    now: chrono::DateTime<Utc>,
) {
    tracing::info!(
        event_id = %event.id,
        agent_type = %event.agent_type,
        "Skipping disabled cron event",
    );

    log_cron_execution(
        working_dir,
        &event.id,
        &event.agent_type,
        &event.prompt,
        &event.schedule_raw,
        CronOutcome::Skipped,
        Some("Event is disabled"),
        None,
    );

    // Advance next_due to prevent re-logging on every tick.
    let is_repeating = is_repeating_event(event);
    if is_repeating {
        advance_repeating_event(storage, event, now);
    } else {
        // Set next_due to far future so this disabled one-shot event is not
        // returned by list_disabled_due_cron_events on every tick.
        if let Ok(far_future) = chrono::DateTime::parse_from_rfc3339("9999-12-31T23:59:59Z") {
            // FUNC-027: surface a failed advance instead of swallowing it - a
            // silent failure means this disabled one-shot is re-listed every
            // tick.
            if let Err(e) =
                storage.update_cron_event_next_due(&event.id, &far_future.with_timezone(&Utc), None)
            {
                tracing::warn!(
                    event_id = %event.id,
                    error = %e,
                    "failed to advance next_due for disabled one-shot cron event"
                );
            }
        }
    }
}

/// The prompt a fire sends: the stored prompt, with the cross-run loop state
/// injected for a stateful event (FR-004).
///
/// Shared by the scheduler's fire and the dialog's **Run now**, so a manual run
/// of a stateful event carries the same accumulated state its scheduled runs
/// do instead of starting from nothing.
///
/// # Arguments
///
/// * `event` - the stored event.
/// * `working_dir` - the project directory the loop state file lives in.
///
/// # Returns
///
/// The prompt to send to the agent.
fn effective_prompt(
    event: &codemason_storage::CronEventRow,
    working_dir: &std::path::Path,
) -> String {
    if !event.stateful {
        return event.prompt.clone();
    }
    // A corrupt or unreadable state file falls back to a fresh state, but the
    // loss of accumulated cross-run context is surfaced so it can be diagnosed.
    let state = match codemason_agent::loop_state::LoopState::load(working_dir, &event.id) {
        Ok(state) => state,
        Err(e) => {
            tracing::warn!(
                event_id = %event.id,
                error = %e,
                "failed to load loop state; starting fresh",
            );
            codemason_agent::loop_state::LoopState::default()
        }
    };
    codemason_agent::loop_state::inject_state_into_prompt(&event.prompt, &state)
}

// -- The Cron dialog's backend (Agent tab > Cron) ----------------------------
//
// The Agent tab's **Cron** dialog (`codemason_gui::dialogs::cron`) manages the
// same `cron_events` rows `/cron add`, `/cron remove`, `/cron enable`,
// `/cron disable` and `/cron list` do, and the scheduler fires from. The dialog
// passes values (a name, a schedule, a prompt) rather than command text, so a
// prompt carrying quotes or a leading `--` is exactly the prompt it names.
//
// Every write goes to `SQLite` through `Storage`, so the entries and their state
// - the enabled flag, the next due instant and the last fired instant - survive
// a restart with nothing extra to persist: they are the columns the scheduler
// already keeps current.

impl App {
    /// Every scheduled run, in the order the scheduler reads them.
    ///
    /// # Returns
    ///
    /// The stored rows ordered by next-due, or the read error as its message.
    ///
    /// # Errors
    ///
    /// Returns the database's message when the rows cannot be read, so a dialog
    /// can report an unreadable table rather than an empty one.
    pub fn cron_events(&self) -> Result<Vec<codemason_storage::CronEventRow>, String> {
        self.storage
            .list_cron_events()
            .map_err(|e| format!("failed to read the scheduled runs: {e}"))
    }

    /// Create a scheduled run, as `/cron add` does.
    ///
    /// # Arguments
    ///
    /// * `id` - the run's name (`cronname`), validated by
    ///   [`crate::cron_panel::valid_cron_id`] and stored trimmed.
    /// * `agent_type` - the agent to run.
    /// * `schedule_raw` - the schedule expression, parsed by
    ///   [`codemason_types::parse_schedule`].
    /// * `prompt` - the initial prompt.
    /// * `reset_session` - whether every run restarts the run's own session from
    ///   an empty history (`true`) or continues the one its last run left
    ///   (`false`).
    ///
    /// # Returns
    ///
    /// A line naming what was created and when it first runs.
    ///
    /// # Errors
    ///
    /// Returns a message naming the first rule the request breaks - the name,
    /// an existing run of that name, the schedule, or the agent - or the
    /// database's message when the insert fails.
    pub fn cron_add(
        &mut self,
        id: &str,
        agent_type: &str,
        schedule_raw: &str,
        prompt: &str,
        reset_session: bool,
    ) -> Result<String, String> {
        let id = id.trim();
        if !crate::cron_panel::valid_cron_id(id) {
            return Err(format!(
                "`{id}` is not a usable name: use letters, digits, - _ or . (at most {} characters)",
                crate::cron_panel::MAX_ID_LEN
            ));
        }
        let prompt = prompt.trim();
        if prompt.is_empty() {
            return Err("A prompt is required: it is what the agent is asked to do.".to_string());
        }
        let agent_type = agent_type.trim();
        if agent_type.is_empty() {
            return Err("An agent is required: it is what runs the prompt.".to_string());
        }
        // A duplicate id fails the insert with a constraint error; asking first
        // says which run already holds the name.
        match self.storage.get_cron_event(id) {
            Ok(Some(_)) => return Err(format!("A scheduled run named `{id}` already exists.")),
            Ok(None) => {}
            Err(e) => return Err(format!("failed to read the scheduled runs: {e}")),
        }
        let now = Utc::now();
        let parsed = codemason_types::parse_schedule(schedule_raw.trim(), now)
            .map_err(|e| format!("`{}` is not a schedule: {e}", schedule_raw.trim()))?;
        let mut event = codemason_types::CronEvent::new(
            id.to_string(),
            agent_type.to_string(),
            prompt.to_string(),
            parsed.schedule,
            schedule_raw.trim().to_string(),
            parsed.next_due,
        );
        event.reset_session = reset_session;
        // The row keeps `next_due` in UTC; the line a person reads names it on
        // their own clock, as every other time the dialog shows does.
        let first_due = event
            .next_due
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M %:z")
            .to_string();
        self.storage
            .insert_cron_event(&event)
            .map_err(|e| format!("failed to store the scheduled run: {e}"))?;
        self.push_log_no_agent(
            LogLevel::Info,
            format!(
                "cron add: event {id} agent={agent_type} schedule={} session={}",
                schedule_raw.trim(),
                if reset_session { "restart" } else { "continue" }
            ),
        );
        self.status = "cron: added".to_string();
        Ok(format!(
            "Scheduled run `{id}` created; first due {first_due}; it {}.",
            crate::cron_panel::session_behaviour(reset_session),
        ))
    }

    /// Pause or resume a scheduled run, as `/cron disable` and `/cron enable`
    /// do.
    ///
    /// A paused run keeps its row, its next-due instant and its prompt: the
    /// scheduler skips it (and logs the skip), so resuming it runs on the same
    /// schedule it had.
    ///
    /// # Arguments
    ///
    /// * `id` - the run's name.
    /// * `enabled` - `true` to resume, `false` to pause.
    ///
    /// # Returns
    ///
    /// A line saying what the run is now.
    ///
    /// # Errors
    ///
    /// Returns a message when no run has that name or the write fails.
    pub fn cron_set_enabled(&mut self, id: &str, enabled: bool) -> Result<String, String> {
        let id = id.trim();
        let verb = if enabled { "resumed" } else { "paused" };
        match self.storage.set_cron_event_enabled(id, enabled) {
            Ok(true) => {
                self.push_log_no_agent(
                    LogLevel::Info,
                    format!(
                        "cron {}: event {id}",
                        if enabled { "enable" } else { "disable" }
                    ),
                );
                self.status = format!("cron: {verb}");
                Ok(format!("Scheduled run `{id}` {verb}."))
            }
            Ok(false) => Err(format!("No scheduled run is named `{id}`.")),
            Err(e) => Err(format!("failed to update `{id}`: {e}")),
        }
    }

    /// Choose whether a scheduled run restarts its session each time, as the
    /// Cron dialog's option does.
    ///
    /// The choice is the run's own
    /// ([`codemason_storage::CronEventRow::reset_session`]) and takes effect at
    /// its next run: a run that restarts deletes the session's history before it
    /// starts, and one that continues carries the history its last run left.
    /// Nothing is deleted now, so switching to "restart" does not throw away the
    /// transcript the reader may still be reading - the next run clears it.
    ///
    /// # Arguments
    ///
    /// * `id` - the run's name.
    /// * `reset_session` - `true` to restart the session each run, `false` to
    ///   continue it.
    ///
    /// # Returns
    ///
    /// A line saying what the next run will start from.
    ///
    /// # Errors
    ///
    /// Returns a message when no run has that name or the write fails.
    pub fn cron_set_reset_session(
        &mut self,
        id: &str,
        reset_session: bool,
    ) -> Result<String, String> {
        let id = id.trim();
        match self.storage.set_cron_event_reset_session(id, reset_session) {
            Ok(true) => {
                self.push_log_no_agent(
                    LogLevel::Info,
                    format!(
                        "cron session: event {id} {}",
                        if reset_session { "restart" } else { "continue" }
                    ),
                );
                self.status = "cron: session".to_string();
                Ok(format!(
                    "Scheduled run `{id}` {} each run.",
                    if reset_session {
                        "restarts its session"
                    } else {
                        "continues its session"
                    }
                ))
            }
            Ok(false) => Err(format!("No scheduled run is named `{id}`.")),
            Err(e) => Err(format!("failed to update `{id}`: {e}")),
        }
    }

    /// Delete a scheduled run, as `/cron remove` does.
    ///
    /// # Arguments
    ///
    /// * `id` - the run's name.
    ///
    /// # Returns
    ///
    /// A line saying the run is gone.
    ///
    /// # Errors
    ///
    /// Returns a message when no run has that name or the write fails.
    pub fn cron_delete(&mut self, id: &str) -> Result<String, String> {
        let id = id.trim();
        match self.storage.delete_cron_event(id) {
            Ok(true) => {
                self.push_log_no_agent(LogLevel::Info, format!("cron remove: deleted event {id}"));
                self.status = "cron: removed".to_string();
                Ok(format!("Scheduled run `{id}` deleted."))
            }
            Ok(false) => Err(format!("No scheduled run is named `{id}`.")),
            Err(e) => Err(format!("failed to delete `{id}`: {e}")),
        }
    }

    /// Run a scheduled run now, once, leaving its schedule alone.
    ///
    /// The run is spawned through the same path the scheduler fires with, so a
    /// manual run is an ordinary scheduled run: it opens a session of its own
    /// (listed in the Sessions pane with a clock, titled with the run's name)
    /// and its result is reported like any other. What a manual run does
    /// **not** do is move the schedule: `next_due` stays where it is, a one-shot
    /// run is not disabled, and the scheduler's no-double-fire set is untouched,
    /// because those decide when the *scheduler* fires and a person asking for a
    /// run now has not changed when it is next due.
    ///
    /// The outcome is written to the cron execution log
    /// (`<working_dir>/log/cron-*.jsonl`) as a scheduled fire's is, with the
    /// spawned task's id as its run id.
    ///
    /// # Arguments
    ///
    /// * `id` - the run's name.
    ///
    /// # Returns
    ///
    /// A line naming the started run.
    ///
    /// # Errors
    ///
    /// Returns a message when no run has that name, its agent type is unknown to
    /// this project, the agent manager is not initialized, or the spawn fails.
    pub async fn cron_run_now(&mut self, id: &str) -> Result<String, String> {
        let id = id.trim();
        let event = match self.storage.get_cron_event(id) {
            Ok(Some(event)) => event,
            Ok(None) => return Err(format!("No scheduled run is named `{id}`.")),
            Err(e) => return Err(format!("failed to read `{id}`: {e}")),
        };
        // A research schedule runs its update directly, not as an agent.
        if event.agent_type == codemason_agent::scheduled::handler::RESEARCH_AGENT {
            start_research_schedule_run(&self.session_processor, &self.cwd_path, &event, None)?;
            self.push_log_no_agent(
                LogLevel::Info,
                format!("cron run: research schedule {} started", event.id),
            );
            return Ok(format!(
                "Scheduled research update `{}` started now; you are told when it finishes.",
                event.id
            ));
        }
        // The scheduler refuses an unknown agent type rather than spawning a run
        // that cannot resolve; asking here says so before anything starts.
        let (agents, _) = codemason_agent::agent::load_all_agents(&self.cwd_path);
        if !agents.iter().any(|agent| agent.name == event.agent_type) {
            let reason = format!("Unknown agent type: {}", event.agent_type);
            log_cron_execution(
                &self.cwd_path,
                &event.id,
                &event.agent_type,
                &event.prompt,
                &event.schedule_raw,
                CronOutcome::Error,
                Some(&reason),
                None,
            );
            return Err(format!(
                "No agent named `{}` is available in this project.",
                event.agent_type
            ));
        }
        let prompt = effective_prompt(&event, &self.cwd_path);
        match spawn_agent_run(&self.session_processor, &event, &prompt, &self.cwd_path).await {
            Ok(task) => {
                // A run that restarts the event's session has to lose the open
                // view of it too: the history is already gone from storage (the
                // spawn resets it first), and the view is the only copy left. A
                // schedule set to continue its session keeps both.
                if event.reset_session && !task.child_session_id.is_empty() {
                    self.reset_open_view_history(&task.child_session_id);
                }
                log_cron_execution(
                    &self.cwd_path,
                    &event.id,
                    &event.agent_type,
                    &event.prompt,
                    &event.schedule_raw,
                    CronOutcome::Success,
                    None,
                    Some(&task.id),
                );
                self.push_log_no_agent(
                    LogLevel::Info,
                    format!("cron run: event {} started as task {}", event.id, task.id),
                );
                Ok(format!(
                    "Scheduled run `{}` started now (task `{}`).",
                    event.id, task.id
                ))
            }
            Err(e) => {
                let reason = e.to_string();
                log_cron_execution(
                    &self.cwd_path,
                    &event.id,
                    &event.agent_type,
                    &event.prompt,
                    &event.schedule_raw,
                    CronOutcome::Error,
                    Some(&reason),
                    None,
                );
                Err(format!("failed to start `{}`: {reason}", event.id))
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/inline/cron_tests.rs"]
mod tests;
