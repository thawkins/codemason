//! Running a slash command's prompt as an agent turn.
//!
//! A command that injects a prompt (a plugin prompt command, a user-defined
//! command) marks its session busy before the turn starts, so the turn must
//! always end with a terminal event that clears the busy state. The processor
//! publishes `AgentError` itself for most failures (an unknown provider, a
//! missing API key, a failed model call) but returns a bare error for others
//! (a storage failure before the turn starts). [`run_command_turn`] gives the
//! report one owner: it publishes `AgentError` only when the processor did not.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use codemason_agent::agent::AgentInfo;
use codemason_agent::event::{Event, EventBus};
use codemason_agent::session::processor::SessionProcessor;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};

/// Runs `prompt` as a turn of `session_id` and guarantees one terminal error
/// event when the turn fails.
///
/// The bus is watched while the turn runs. If the turn returns an error and no
/// `AgentError` for this session was seen, one is published with `label` as
/// its prefix; if the processor already reported the failure, nothing more is
/// published, because a second terminal error would end whatever turn the
/// first one allowed the input queue to start.
///
/// Returns whether the turn ended without an error.
pub(super) async fn run_command_turn(
    processor: Arc<SessionProcessor>,
    event_bus: Arc<EventBus>,
    session_id: String,
    prompt: String,
    agent: AgentInfo,
    cancel_flag: Arc<AtomicBool>,
    label: &'static str,
) -> bool {
    let failure = format!("{label} failed");
    run_turn(
        processor,
        event_bus,
        session_id,
        prompt,
        agent,
        cancel_flag,
        &failure,
    )
    .await
}

/// [`run_command_turn`] with the whole prefix of the error, `failure`.
pub(super) async fn run_turn(
    processor: Arc<SessionProcessor>,
    event_bus: Arc<EventBus>,
    session_id: String,
    prompt: String,
    agent: AgentInfo,
    cancel_flag: Arc<AtomicBool>,
    failure: &str,
) -> bool {
    let is_own_error = |event: &Event| matches!(event, Event::AgentError { session_id: sid, .. } if *sid == session_id);
    let mut events = event_bus.subscribe();
    let mut reported = false;
    let result = {
        let turn = processor.process_message(&session_id, &prompt, &agent, cancel_flag);
        let turn = codemason_agent::desk::in_app(turn);
        tokio::pin!(turn);
        let mut bus_open = true;
        loop {
            tokio::select! {
                result = &mut turn => break result,
                event = events.recv(), if bus_open => match event {
                    Ok(event) => reported |= is_own_error(&event),
                    // Skipped events cannot be inspected; keep watching.
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => bus_open = false,
                },
            }
        }
    };
    let Err(error) = result else {
        return true;
    };
    // Events published just before the turn returned are still buffered.
    loop {
        match events.try_recv() {
            Ok(event) => reported |= is_own_error(&event),
            Err(TryRecvError::Lagged(_)) => {}
            Err(TryRecvError::Empty | TryRecvError::Closed) => break,
        }
    }
    tracing::warn!(%error, failure, "command turn failed");
    if !reported {
        fail_unstarted_turn(&event_bus, session_id, format!("{failure}: {error}"));
    }
    false
}

/// Publishes `error` as the end of a turn that failed before the processor
/// started it.
///
/// Every turn starts with a `MessageStart`: the session takes an error that
/// comes before it for a late one of the turn before.
///
/// # Arguments
///
/// * `event_bus` - the bus that the session listens to.
/// * `session_id` - the session whose turn this is.
/// * `error` - what is shown to the user.
pub(super) fn fail_unstarted_turn(event_bus: &EventBus, session_id: String, error: String) {
    event_bus.publish(Event::MessageStart {
        session_id: session_id.clone(),
        message_id: codemason_types::id::MessageId::new().to_string(),
    });
    event_bus.publish(Event::AgentError { session_id, error });
}
