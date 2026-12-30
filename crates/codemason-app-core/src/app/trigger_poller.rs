//! Background poller for dynamic trigger rules (FR-002).
//!
//! Rules live in storage (`trigger_rules`), created by the `trigger_add`
//! tool or `/triggers add`. Every [`TriggerConfig::poll_interval`] the poller
//! runs one [`trigger_tick`]:
//!
//! 1. A rule whose owning session no longer exists is deleted.
//! 2. Rules run only when the owning session's config opts in
//!    (`piegap.triggers`, with `trigger.enabled` as a kill switch).
//! 3. The rule's checkable condition is evaluated (no model call; see
//!    `codemason_agent::trigger::condition`).
//! 4. On a false-to-true edge the poller claims the fire in storage (a
//!    compare-and-set, so the TUI and the GUI sharing one database never
//!    both fire it), passes the edge's envelope through the
//!    [`TriggerRuntime`] (dedup and cycle suppression), and launches the
//!    rule's prompt as a detached background run under the owning session.
//!    Detached: the run's result never enters the session's model history,
//!    so a trigger can never start a turn on its own. The session gets a
//!    display-only `AgentNotice`; with `promote_to_chat` a second notice
//!    carries the run's final reply.
//! 5. On a true-to-false change the stored state is cleared so the next
//!    edge can fire a repeating rule.
//!
//! The dedup cache is purged at the end of every tick so it stays bounded.
//!
//! [`TriggerConfig::poll_interval`]: codemason_config::TriggerConfig::poll_interval

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::Utc;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::tool::trigger::triggers_enabled;
use codemason_agent::trigger::TriggerRuntime;
use codemason_agent::trigger::condition::{
    ConditionState, command_allowed_by, evaluate_condition, parse_condition,
};
use codemason_agent::trigger::dynamic::edge_envelope;
use codemason_storage::TriggerRuleRow;
use codemason_types::event::Event;

/// The agent that runs a fired rule's prompt.
const TRIGGER_AGENT: &str = "general";

/// How often a `promote_to_chat` watcher checks whether its run finished.
const PROMOTE_POLL: Duration = Duration::from_secs(1);

/// What the poller keeps between ticks. A `changes` condition's baseline is
/// not here: it is stored with the rule, so pollers sharing one database
/// agree on it.
#[derive(Debug, Default)]
pub struct PollerState {
    /// Dedup and cycle suppression for fired edges.
    pub runtime: TriggerRuntime,
}

/// Stops the background poller when stopped or dropped.
#[derive(Debug)]
pub struct TriggerPollerHandle {
    cancel: Arc<AtomicBool>,
}

impl TriggerPollerHandle {
    /// Ask the poller to stop after its current tick.
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Drop for TriggerPollerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Start the background poller.
///
/// It always runs: whether a rule may fire is decided per rule from its
/// session's config, and a tick with no rules is one storage query.
///
/// # Arguments
///
/// * `storage` - the shared database holding the rules.
/// * `session_processor` - resolves sessions, config, permissions and the
///   agent manager the runs launch through.
///
/// # Returns
///
/// A handle that stops the poller when stopped or dropped.
pub fn start_trigger_poller(
    storage: Arc<Storage>,
    session_processor: Arc<SessionProcessor>,
) -> TriggerPollerHandle {
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&cancel);
    tokio::spawn(async move {
        let mut state = PollerState::default();
        while !stop.load(Ordering::Relaxed) {
            trigger_tick(&storage, &session_processor, &mut state).await;
            let interval = session_processor
                .load_config_cached()
                .trigger
                .poll_interval();
            tokio::time::sleep(interval).await;
        }
        tracing::info!("trigger poller stopped");
    });
    TriggerPollerHandle { cancel }
}

/// Run one poll over every stored rule.
///
/// # Arguments
///
/// * `storage` - the database holding the rules.
/// * `session_processor` - resolves sessions, config, permissions and runs.
/// * `state` - this poller's memory between ticks.
///
/// # Returns
///
/// How many rules fired.
#[doc(hidden)]
pub async fn trigger_tick(
    storage: &Storage,
    session_processor: &SessionProcessor,
    state: &mut PollerState,
) -> usize {
    let rows = match storage.list_trigger_rules() {
        Ok(rows) => rows,
        Err(e) => {
            tracing::warn!(error = %e, "trigger poller could not read the rules");
            return 0;
        }
    };
    let mut fired = 0;
    for row in rows.into_iter().filter(|row| row.rule.enabled) {
        if poll_rule(storage, session_processor, state, &row).await {
            fired += 1;
        }
    }
    state.runtime.purge_expired();
    fired
}

/// Poll one enabled rule; `true` when it fired.
async fn poll_rule(
    storage: &Storage,
    session_processor: &SessionProcessor,
    state: &mut PollerState,
    row: &TriggerRuleRow,
) -> bool {
    let rule_id = row.rule.id.as_str();
    let session = match session_processor
        .session_manager
        .get_session(&row.session_id)
    {
        Ok(Some(session)) => session,
        Ok(None) => {
            if let Err(e) = storage.delete_trigger_rule(rule_id) {
                tracing::warn!(rule_id, error = %e, "could not delete an orphaned trigger rule");
            }
            return false;
        }
        Err(e) => {
            tracing::warn!(rule_id, error = %e, "could not read a trigger rule's session");
            return false;
        }
    };
    let dir = session.directory;
    // A rule can come from an agent that works for a scheduled job.
    let rules = match session_processor.job_rules(&row.session_id).await {
        Ok(rules) => rules,
        Err(e) => {
            tracing::warn!(rule_id, error = %format!("{e:#}"), "a trigger rule was not checked");
            return false;
        }
    };
    let config = match &rules {
        Some(rules) => Arc::clone(&rules.config),
        None => session_processor.load_config_for(&dir),
    };
    if !triggers_enabled(&config) {
        return false;
    }
    let condition = match parse_condition(&row.rule.condition) {
        Ok(condition) => condition,
        Err(e) => {
            tracing::warn!(rule_id, error = %e, "disabling a trigger rule whose condition does not parse");
            if let Err(e) = storage.set_trigger_rule_enabled(rule_id, false) {
                tracing::warn!(rule_id, error = %e, "could not disable a trigger rule");
            }
            return false;
        }
    };
    let checker = Arc::clone(
        rules
            .as_ref()
            .map_or(&session_processor.permission_checker, |it| &it.checker),
    );
    let bash_lists = checker
        .read()
        .own_lists()
        .map(|lists| Arc::clone(&lists.commands));
    let command_allowed = move |command: &str| command_allowed_by(&checker.read(), command);
    let mut condition_state = ConditionState::from_stored(row.fingerprint.as_deref());
    let matched = codemason_tools_core::bash::with_bash_lists(
        bash_lists,
        evaluate_condition(&condition, &dir, &mut condition_state, &command_allowed),
    )
    .await;
    let fingerprint = condition_state.to_stored();
    if fingerprint != row.fingerprint {
        // Compare-and-set against the baseline this poller read. Losing means
        // another poller recorded a newer observation meanwhile; this one is
        // stale, so it is dropped rather than acted on.
        match storage.set_trigger_rule_fingerprint(
            rule_id,
            row.fingerprint.as_deref(),
            fingerprint.as_deref(),
        ) {
            Ok(true) => {}
            Ok(false) => return false,
            Err(e) => {
                tracing::warn!(rule_id, error = %e, "could not store a trigger rule's baseline");
                return false;
            }
        }
    }

    match (matched, row.last_state) {
        (true, false) => fire_edge(storage, session_processor, state, row, &dir).await,
        (false, true) => {
            // Tied to the edge this poller read, so a stale snapshot cannot
            // reset an edge another poller has claimed since.
            if let Err(e) = storage.clear_trigger_rule_state(rule_id, row.edge_seq) {
                tracing::warn!(rule_id, error = %e, "could not record a trigger rule's state");
            }
            false
        }
        (true, true) | (false, false) => false,
    }
}

/// Claim and fire one false-to-true edge; `true` when this poller fired it.
async fn fire_edge(
    storage: &Storage,
    session_processor: &SessionProcessor,
    state: &PollerState,
    row: &TriggerRuleRow,
    dir: &Path,
) -> bool {
    let rule = &row.rule;
    let rule_id = rule.id.as_str();
    match storage.claim_trigger_fire(rule_id, row.edge_seq, Utc::now(), rule.fire_once) {
        Ok(true) => {}
        Ok(false) => return false,
        Err(e) => {
            tracing::warn!(rule_id, error = %e, "could not claim a trigger fire");
            return false;
        }
    }
    if state
        .runtime
        .process(edge_envelope(rule, row.edge_seq))
        .is_none()
    {
        return false;
    }
    let notify = |message: String| {
        session_processor.event_bus.publish(Event::AgentNotice {
            session_id: row.session_id.clone(),
            message,
        });
    };
    let Some(agent_manager) = session_processor.agent_manager.get().cloned() else {
        notify(format!(
            "{TRIGGER_NOTICE_PREFIX}{rule_id} fired ({}) but no agent runtime is available to run it.",
            rule.condition
        ));
        return true;
    };
    let session_id = row.session_id.as_str();
    let run = if rule.promote_to_chat {
        // It has a waiter from the start: the owning session's turn reaps finished
        // detached tasks that nobody waits on, and the reply with them.
        agent_manager
            .spawn_detached_watched(session_id, TRIGGER_AGENT, &rule.action, dir)
            .await
    } else {
        agent_manager
            .spawn_detached(session_id, TRIGGER_AGENT, &rule.action, None, dir, None)
            .await
    };
    match run {
        Ok(task) => {
            notify(format!(
                "{TRIGGER_NOTICE_PREFIX}{rule_id} fired ({}): started a background run.",
                rule.condition
            ));
            if rule.promote_to_chat {
                let bus = Arc::clone(&session_processor.event_bus);
                let session_id = row.session_id.clone();
                let rule_id = rule_id.to_string();
                tokio::spawn(async move {
                    promote_result(&agent_manager, &task.id, &bus, &session_id, &rule_id).await;
                    agent_manager.decrement_waiter(&task.id).await;
                });
            }
        }
        Err(e) => notify(format!(
            "{TRIGGER_NOTICE_PREFIX}{rule_id} fired ({}) but its run could not start: {e}",
            rule.condition
        )),
    }
    true
}

/// How every notice this poller posts begins. The app keeps a notice with
/// this prefix for a session that is not open, and shows it when the session
/// is opened (other notices are about a turn in progress and would be stale).
pub const TRIGGER_NOTICE_PREFIX: &str = "Trigger ";

/// Wait for a fired run to finish and show its final reply in the owning
/// session as a display-only notice (`promote_to_chat`).
///
/// "Finish" is a terminal status: a suspended run is resumable, so the
/// watcher keeps waiting for its real reply.
async fn promote_result(
    agent_manager: &codemason_agent::task::AgentManager,
    task_id: &str,
    bus: &codemason_agent::event::EventBus,
    session_id: &str,
    rule_id: &str,
) {
    loop {
        let Some(task) = agent_manager.get_task(task_id).await else {
            // Nothing removes a task that has a waiter; say so rather than go quiet.
            bus.publish(Event::AgentNotice {
                session_id: session_id.to_string(),
                message: format!("{TRIGGER_NOTICE_PREFIX}{rule_id} result is no longer available."),
            });
            return;
        };
        if !task.status.is_terminal() {
            tokio::time::sleep(PROMOTE_POLL).await;
            continue;
        }
        let reply = task
            .result
            .as_deref()
            .or(task.error.as_deref())
            .unwrap_or("(no reply)");
        bus.publish(Event::AgentNotice {
            session_id: session_id.to_string(),
            message: format!("{TRIGGER_NOTICE_PREFIX}{rule_id} result:\n{reply}"),
        });
        return;
    }
}
