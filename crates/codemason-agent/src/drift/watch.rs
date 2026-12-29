//! Drift watcher: runs checks in the background during a turn.
//!
//! The agent loop calls [`after_tool_step`], which only counts, copies the last
//! few tool calls and spawns a task. The task does everything slow and the loop
//! never waits for it (FR-007). Its result is stored and nothing else: it
//! reaches neither the conversation nor any permission decision (NFR-003).
//!
//! The state is process-wide so that `/drift off` acts on turns that are
//! already running (FR-022).

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use anyhow::Result;
use codemason_config::drift_watch::{DriftWatchConfig, DriftWatchMode};
use codemason_storage::NewDriftCheck;
use codemason_types::message::{Message, MessagePart, Role};
use codemason_types::url_validation::loopback_base_url;
use parking_lot::Mutex;

use super::{
    CHECK_TIMEOUT, MAX_ACTIONS, ask, build_state, clean, describe_call, drift_score, questions,
};
use crate::bang_command::bang_command_in;
use crate::event::{Event, EventBus};
use crate::reference::resolve::without_referenced_files;
use crate::storage::Storage;

/// Failures in a row after which a session gets no more checks (FR-009).
const MAX_FAILURES: u32 = 3;
/// A latest user message shorter than this ("continue") says too little on its
/// own, so the message before it is sent too.
const SHORT_REQUEST_CHARS: usize = 40;

/// What the watcher remembers about one session.
#[derive(Default)]
struct SessionWatch {
    /// A check is running.
    in_flight: bool,
    /// Failed checks since the last good one.
    failures: u32,
    /// No more checks until [`resume_all`].
    stopped: bool,
}

/// The watcher's process-wide state.
struct Watch {
    /// Set by [`stop_all`], cleared by [`resume_all`].
    stopped: bool,
    /// How many times [`stop_all`] has run. A check that started under another
    /// value was cancelled, even if checks have been resumed since.
    stops: u64,
    /// Sessions with something worth remembering; others have no entry.
    sessions: HashMap<String, SessionWatch>,
    /// [`CHECK_TIMEOUT`], except in tests.
    timeout: Duration,
}

impl Watch {
    /// Whether a check may start for the session now. One check runs at a time
    /// in the whole process: Laya answers one request at a time, so the checks
    /// of several sub-agents would wait in its queue until they time out.
    fn may_start(&self, session_id: &str) -> bool {
        !self.stopped
            && !self.sessions.values().any(|s| s.in_flight)
            && self.sessions.get(session_id).is_none_or(|s| !s.stopped)
    }
}

static WATCH: LazyLock<Mutex<Watch>> = LazyLock::new(|| {
    Mutex::new(Watch {
        stopped: false,
        stops: 0,
        sessions: HashMap::new(),
        timeout: CHECK_TIMEOUT,
    })
});

/// Stops drift checks in every session of this process, at once.
///
/// A check that has not yet sent its request will not send it. An answer that
/// is already on its way may still be stored.
pub fn stop_all() {
    let mut watch = WATCH.lock();
    watch.stopped = true;
    watch.stops += 1;
}

/// Allows drift checks again after [`stop_all`], and in sessions that were
/// stopped by repeated failures or a bad address.
pub fn resume_all() {
    let mut watch = WATCH.lock();
    watch.stopped = false;
    // A running check keeps its entry, or a second could start beside it.
    watch.sessions.retain(|_, session| session.in_flight);
    for session in watch.sessions.values_mut() {
        session.failures = 0;
        session.stopped = false;
    }
}

/// Why no drift check starts although the configuration has the watcher on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriftStop {
    /// [`stop_all`] has run in this process.
    Process,
    /// This session was stopped by repeated failures or a bad address.
    Session,
}

/// The stop in effect for a session, or `None` when checks may run. Both kinds
/// last until [`resume_all`].
///
/// # Arguments
///
/// * `session_id` - the session to ask about; `None` asks only about the process.
pub fn stop_in_effect(session_id: Option<&str>) -> Option<DriftStop> {
    let watch = WATCH.lock();
    if watch.stopped {
        return Some(DriftStop::Process);
    }
    let session = watch.sessions.get(session_id?)?;
    session.stopped.then_some(DriftStop::Session)
}

/// Replaces [`CHECK_TIMEOUT`] for checks that start from now on.
///
/// Compiled only for unit tests or with the crate's `test-seams` feature.
#[doc(hidden)]
#[cfg(any(test, feature = "test-seams"))]
pub fn set_check_timeout_for_test(timeout: Duration) {
    WATCH.lock().timeout = timeout;
}

/// Whether no session has a check in flight.
///
/// Compiled only for unit tests or with the crate's `test-seams` feature.
#[doc(hidden)]
#[cfg(any(test, feature = "test-seams"))]
pub fn is_idle_for_test() -> bool {
    !WATCH.lock().sessions.values().any(|s| s.in_flight)
}

/// Marks a session's check as in flight; dropping it clears the mark, so a task
/// that panics or is cancelled does not block all later checks.
struct InFlight {
    session_id: String,
    /// [`Watch::stops`] when the check started.
    stops: u64,
}

impl InFlight {
    /// Whether [`stop_all`] has run since the check started.
    fn cancelled(&self) -> bool {
        WATCH.lock().stops != self.stops
    }

    /// Counts the check's result. Returns `true` when this failure is the one
    /// that stops the session. The result of a cancelled check counts for
    /// nothing: the user has already turned the watcher off.
    fn count_result(&self, failed: bool) -> bool {
        let mut watch = WATCH.lock();
        if watch.stops != self.stops {
            return false;
        }
        let Some(session) = watch.sessions.get_mut(&self.session_id) else {
            return false;
        };
        session.failures = if failed { session.failures + 1 } else { 0 };
        session.stopped = session.failures >= MAX_FAILURES;
        session.stopped
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        let mut watch = WATCH.lock();
        if let Some(session) = watch.sessions.get_mut(&self.session_id) {
            session.in_flight = false;
            if session.failures == 0 && !session.stopped {
                watch.sessions.remove(&self.session_id);
            }
        }
    }
}

/// Everything a check needs from the tool step that started it.
struct ToolStep {
    /// The turn's `drift_watch` section.
    config: DriftWatchConfig,
    /// The session the step belongs to.
    session_id: String,
    /// The agent loop's step number.
    step: usize,
    /// The last tool calls, each through [`describe_call`].
    actions_newest_first: Vec<String>,
    /// Where the request is read from and the check is stored.
    storage: Arc<Storage>,
    /// Where a notice is published when checks stop.
    event_bus: Arc<EventBus>,
}

/// Counts a finished tool step and starts a check when one is due (FR-004).
///
/// Does nothing at all when the section is missing or the mode is `off`.
///
/// # Arguments
///
/// * `config` - the turn's `drift_watch` section.
/// * `steps_since_check` - the turn's counter; reset when a check starts.
/// * `parts` - the parts of the assistant message this turn builds.
/// * `session_id` - the session the turn belongs to.
/// * `step` - the agent loop's step number.
/// * `working_dir` - the turn's working directory, left out of paths.
/// * `storage` - where the check is stored.
/// * `event_bus` - where a notice is published when checks stop.
// `pub(crate)` and not `pub`: the module is private, so `pub` trips the
// `unreachable_pub` lint CI denies.
#[allow(clippy::too_many_arguments, clippy::redundant_pub_crate)]
pub(crate) fn after_tool_step(
    config: Option<&DriftWatchConfig>,
    steps_since_check: &mut u32,
    parts: &[MessagePart],
    session_id: &str,
    step: usize,
    working_dir: &Path,
    storage: &Arc<Storage>,
    event_bus: &Arc<EventBus>,
) {
    let Some(config) = config.filter(|c| c.mode != DriftWatchMode::Off) else {
        return;
    };
    *steps_since_check = steps_since_check.saturating_add(1);
    if *steps_since_check < config.every_steps.get() {
        return;
    }
    // Describing the calls costs far more than this lookup, and a check that
    // cannot start is due again at every step. `start_check` decides.
    if !WATCH.lock().may_start(session_id) {
        return;
    }
    let actions_newest_first = parts
        .iter()
        .rev()
        .filter_map(|part| match part {
            MessagePart::ToolCall { tool, state, .. } => {
                Some(describe_call(tool, state, working_dir))
            }
            _ => None,
        })
        .take(MAX_ACTIONS)
        .collect();
    if start_check(ToolStep {
        config: config.clone(),
        session_id: session_id.to_string(),
        step,
        actions_newest_first,
        storage: Arc::clone(storage),
        event_bus: Arc::clone(event_bus),
    }) {
        *steps_since_check = 0;
    }
}

/// Starts one check in the background. Must be called from a Tokio runtime.
///
/// Returns `false` when no check was started: checks are stopped, for the
/// process or for this session, one is already in flight, for any session, or
/// `base_url` is not a loopback address. Such an address also stops the session and
/// publishes a notice saying why (FR-003).
fn start_check(step: ToolStep) -> bool {
    let base_url = loopback_base_url(&step.config.base_url);
    let (in_flight, timeout) = {
        let mut watch = WATCH.lock();
        if !watch.may_start(&step.session_id) {
            return false;
        }
        let session = watch.sessions.entry(step.session_id.clone()).or_default();
        if base_url.is_some() {
            session.in_flight = true;
        } else {
            session.stopped = true;
        }
        let in_flight = InFlight {
            session_id: step.session_id.clone(),
            stops: watch.stops,
        };
        (in_flight, watch.timeout)
    };
    let Some(base_url) = base_url else {
        // The address is not repeated: it may hold a password.
        publish_stopped(
            &step.event_bus,
            step.session_id,
            "`drift_watch.base_url` must be a loopback address without a user name or password, \
             such as http://127.0.0.1:8000.",
        );
        return false;
    };
    tokio::spawn(run_check(step, base_url, timeout, in_flight));
    true
}

/// Tells the user that the session's checks have stopped and how to go on.
fn publish_stopped(event_bus: &EventBus, session_id: String, reason: &str) {
    event_bus.publish(Event::AgentNotice {
        session_id,
        message: format!(
            "Drift checks have stopped for this session. {reason} \
             Run `/drift on` to start them again."
        ),
    });
}

/// Runs blocking storage work off the async runtime.
async fn storage_op<T: Send + 'static>(
    storage: &Arc<Storage>,
    f: impl FnOnce(&Storage) -> Result<T> + Send + 'static,
) -> Result<T> {
    let storage = Arc::clone(storage);
    tokio::task::spawn_blocking(move || f(&storage))
        .await
        .map_err(|e| anyhow::anyhow!("storage task panicked: {e}"))?
}

/// What the user typed. A stored message can hold more than that: the contents
/// of `@file` references, the output of a `!command`, or notes of the workflow
/// editor. All are left out.
fn typed_text(message: &Message) -> String {
    let mut message = message.clone();
    crate::workflow::desk::drop_notes(&mut message);
    let text = message.text_content();
    bang_command_in(&text).map_or_else(
        || without_referenced_files(&text).to_string(),
        |command| format!("!{command}"),
    )
}

/// The session's latest user message, and the one before it when the latest is
/// short, as the user typed them. `None` when there is no user message.
fn latest_request(messages: &[Message]) -> Option<(String, Option<String>)> {
    let mut requests = messages
        .iter()
        .rev()
        .filter(|m| m.role == Role::User)
        .map(typed_text);
    let latest = requests.next()?;
    let previous = if latest.trim().chars().count() < SHORT_REQUEST_CHARS {
        requests.next()
    } else {
        None
    };
    Some((latest, previous))
}

/// One check: build the state, ask Laya, store the result, and stop the session
/// after too many failures. `in_flight` is held until all of that is done.
async fn run_check(step: ToolStep, base_url: String, timeout: Duration, in_flight: InFlight) {
    let ToolStep {
        config,
        session_id,
        step,
        actions_newest_first,
        storage,
        event_bus,
    } = step;

    let id = session_id.clone();
    let state = storage_op(&storage, move |s| {
        let messages = s.get_messages(&id)?;
        Ok(latest_request(&messages).map(|(request, previous)| {
            build_state(&request, previous.as_deref(), &actions_newest_first)
        }))
    })
    .await;
    let state = match state {
        Ok(Some(state)) => state,
        Ok(None) => {
            tracing::debug!(session_id, "drift check skipped: no user message");
            return;
        }
        Err(e) => {
            tracing::warn!(session_id, error = %format!("{e:#}"), "drift check skipped");
            return;
        }
    };

    if in_flight.cancelled() {
        return;
    }
    let started = Instant::now();
    let reply = ask(&base_url, &config.model, &state, timeout).await;
    let latency_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
    let (answers, score, error) = match reply {
        Ok(reply) => (
            Some(reply.vetted.to_string()),
            Some(drift_score(&reply.answers)),
            None,
        ),
        // The server's own words may be in the error, so clean it like the rest.
        Err(e) => (None, None, Some(clean(&format!("{e:#}")))),
    };

    let check = NewDriftCheck {
        session_id: session_id.clone(),
        step: i64::try_from(step).unwrap_or(i64::MAX),
        model: clean(&config.model),
        state,
        questions: questions().to_string(),
        answers,
        drift_score: score,
        latency_ms,
        error: error.clone(),
    };
    match storage_op(&storage, move |s| s.add_drift_check(&check)).await {
        Ok(Some(_)) => {}
        Ok(None) => {
            tracing::debug!(session_id, "drift check dropped: the session is gone");
            // Forget earlier failures, or the deleted session keeps its entry.
            in_flight.count_result(false);
            return;
        }
        Err(e) => {
            tracing::warn!(session_id, error = %format!("{e:#}"), "drift check not stored");
        }
    }

    if in_flight.count_result(error.is_some()) {
        let last = error.unwrap_or_default();
        publish_stopped(
            &event_bus,
            session_id,
            &format!("{MAX_FAILURES} in a row failed, the last with: {last}."),
        );
    }
}

#[cfg(test)]
#[path = "../../tests/inline/drift_watch_tests.rs"]
mod tests;
