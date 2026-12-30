//! ACP agent turn dispatch (spec `openhands` FR-015, FR-022, FR-036).
//!
//! When the active agent maps onto a registered external ACP agent, the turn is
//! relayed to that agent's subprocess over JSON-RPC on stdio instead of being
//! sent to a local codemason LLM provider (FR-022). This module owns the detection
//! and the bridge from [`crate::acp::AcpUpdate`]s onto the local event bus; the
//! transport itself lives in [`crate::acp`].

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde_json::Value;

use codemason_config::{AcpAgentConfig, Config, job_sandbox};

use crate::acp::{self, AcpError, AcpUpdate};
use crate::agent::AgentInfo;
use crate::event::{CutOff, Event, EventBus, FinishReason};
use crate::message::{Message, MessagePart, Role};
use crate::session::processor::SessionProcessor;

/// Resolve the registered ACP agent an [`AgentInfo`] maps onto, if any.
///
/// An agent is bound to an ACP agent when its `options.acp` names one, or when
/// its own name is a registered ACP agent id. Only **enabled** entries are
/// considered. This deliberately does **not** fall back to a configured
/// `default_agent`: a normal agent must never be silently rerouted to an
/// external process, so the binding has to be explicit.
///
/// For an agent with a [`ToolLimit`](crate::agent::ToolLimit) only the name
/// counts. The limit does not hold in another program, and `options.acp` can come
/// from a project, while only the user can register an ACP agent.
#[must_use]
pub fn acp_agent_for<'a>(config: &'a Config, agent: &AgentInfo) -> Option<&'a AcpAgentConfig> {
    let acp = config.acp.as_ref()?;
    let by_option = (agent.tool_limit == crate::agent::ToolLimit::None)
        .then(|| agent.options.get("acp").and_then(Value::as_str))
        .flatten();
    let id = by_option.unwrap_or(agent.name.as_str());
    acp.agents.get(id).filter(|entry| entry.enabled)
}

/// Whether an ACP tool-call status means the call has finished.
fn is_terminal_status(status: &str) -> bool {
    status == "completed" || status == "failed"
}

/// Translate one streamed ACP update into a local event-bus publication.
///
/// `titles` remembers the title each `tool_call` announced, keyed by call id,
/// so a later status-only `tool_call_update` closes the call with the title
/// its start carried instead of an empty tool name.
fn publish_update(
    bus: &EventBus,
    session_id: &str,
    titles: &mut std::collections::HashMap<String, String>,
    update: AcpUpdate,
) {
    match update {
        AcpUpdate::AgentMessageChunk { text } => {
            bus.publish(Event::TextDelta {
                session_id: session_id.to_string(),
                text,
            });
        }
        AcpUpdate::AgentThoughtChunk { text } => {
            bus.publish(Event::ReasoningDelta {
                session_id: session_id.to_string(),
                text,
            });
        }
        AcpUpdate::ToolCall {
            tool_call_id,
            title,
            status,
        } => {
            titles.insert(tool_call_id.clone(), title.clone());
            bus.publish(Event::ToolCallStart {
                session_id: session_id.to_string(),
                call_id: tool_call_id.clone(),
                tool: title.clone(),
            });
            if is_terminal_status(&status) {
                // A UI pairs start and end by call id, so the end must carry
                // the same id and title as the start it closes.
                titles.remove(&tool_call_id);
                bus.publish(Event::ToolCallEnd {
                    session_id: session_id.to_string(),
                    call_id: tool_call_id,
                    tool: title,
                    error: (status == "failed").then(|| "tool call failed".to_string()),
                    duration_ms: 0,
                });
            }
        }
        AcpUpdate::ToolCallUpdate {
            tool_call_id,
            title,
            status,
        } => {
            // Only a terminal status ends the call: `pending`/`in_progress`
            // updates arrive while the tool is still running.
            if let Some(status) = status.filter(|s| is_terminal_status(s)) {
                let remembered = titles.remove(&tool_call_id);
                // A terminal update for a call whose start we never saw is named
                // by its id rather than published with an empty tool name.
                let tool = title.or(remembered).unwrap_or_else(|| tool_call_id.clone());
                bus.publish(Event::ToolCallEnd {
                    session_id: session_id.to_string(),
                    call_id: tool_call_id,
                    tool,
                    error: (status == "failed").then(|| "tool call failed".to_string()),
                    duration_ms: 0,
                });
            }
        }
        AcpUpdate::Plan { entries } => {
            bus.publish(Event::AgentNotice {
                session_id: session_id.to_string(),
                message: format!("ACP agent proposed a plan with {entries} step(s)"),
            });
        }
        AcpUpdate::Other { kind } => {
            bus.publish(Event::AgentNotice {
                session_id: session_id.to_string(),
                message: format!("ACP agent update: {kind}"),
            });
        }
    }
}

impl SessionProcessor {
    /// Whether the active agent should be driven as an external ACP agent.
    #[must_use]
    pub(crate) fn acp_agent_for_active(&self, agent: &AgentInfo) -> Option<AcpAgentConfig> {
        acp_agent_for(&self.load_config_cached(), agent).cloned()
    }

    /// Refuses an ACP turn of `agent` in a session of a sandboxed job (FR-033).
    ///
    /// An ACP agent is a program on this computer and works there, whatever the
    /// backend of the session. The job itself is checked before it starts; this
    /// is for its sub-agents, and for a config that changed since. Any other
    /// session may use an ACP agent, also in a project with its own backend.
    ///
    /// # Errors
    ///
    /// Returns an error when the turn must not start, or when that cannot be
    /// read from storage.
    pub(crate) async fn refuse_acp_in_confined_job(
        &self,
        session_id: &str,
        agent: &AgentInfo,
    ) -> anyhow::Result<()> {
        let id = session_id.to_string();
        let stored = self.storage_op(move |s| s.session_backend(&id)).await?;
        if let Some(backend) = stored.as_deref().and_then(job_sandbox) {
            anyhow::bail!(
                "agent `{}` is an external ACP agent, which works on this computer and not in \
                 backend `{backend}` of the job",
                agent.name
            );
        }
        Ok(())
    }

    /// Relay one turn to an external ACP agent and render its streamed updates.
    ///
    /// The user message has already been persisted and announced by the caller.
    /// This stores an assistant placeholder, relays the prompt, then persists the
    /// final assistant text and publishes `MessageEnd`. A relay failure (non-zero
    /// exit, malformed frame, JSON-RPC error, or timeout) is surfaced as an
    /// `AgentError` and returned as an `Err`, failing the turn with no local
    /// re-execution (FR-036). A turn that the user stopped ends as cancelled and
    /// returns its message with no text.
    ///
    /// # Errors
    ///
    /// Returns the underlying [`AcpError`] wrapped in an [`anyhow::Error`] when
    /// the relay fails, or a storage error when the turn cannot be persisted.
    pub(crate) async fn process_acp_turn(
        &self,
        session_id: &str,
        acp_agent: AcpAgentConfig,
        user_msg: &Message,
        cancel_flag: Arc<AtomicBool>,
        run_id: &codemason_types::id::RunId,
    ) -> anyhow::Result<Message> {
        // 1. Persist an assistant placeholder so the turn is visible/resumable
        //    while the external agent streams.
        let placeholder = Message::new(session_id, Role::Assistant, Vec::new());
        let assistant_msg_id = placeholder.id.clone();
        {
            let stored = placeholder.clone();
            self.storage_op(move |s| s.create_message(&stored)).await?;
        }

        let agent_id = acp_agent.id.clone();
        let display_name = acp_agent.display_name().to_string();
        self.event_bus.publish(Event::AgentNotice {
            session_id: session_id.to_string(),
            message: format!("relaying turn to ACP agent '{display_name}'"),
        });

        // 2. Resolve the session working directory for the subprocess.
        let working_dir = self
            .session_manager
            .get_session(session_id)?
            .map_or_else(|| PathBuf::from("."), |session| session.directory);

        // 3. Relay the turn, rendering each streamed update through the bus.
        let prompt = user_msg.text_content();
        let bus = self.event_bus.clone();
        let sid = session_id.to_string();
        let mut titles = std::collections::HashMap::new();
        let mut on_update =
            move |update: AcpUpdate| publish_update(&bus, &sid, &mut titles, update);

        let outcome = acp::relay_turn(
            &acp_agent,
            &working_dir,
            &prompt,
            &cancel_flag,
            &mut on_update,
        )
        .await;

        // 4. Persist the final assistant message (the accumulated agent text).
        let mut cut_off = None;
        let (text, failure): (String, Option<AcpError>) = match outcome {
            Ok(outcome) => {
                cut_off = cut_off_for(&outcome.stop_reason);
                (outcome.text, None)
            }
            Err(error) => (String::new(), Some(error)),
        };
        let mut assistant_msg = Message::new(
            session_id,
            Role::Assistant,
            vec![MessagePart::Text { text }],
        );
        assistant_msg.id = assistant_msg_id.clone();
        let stored = assistant_msg.clone();
        self.storage_op(move |s| s.update_message(&stored)).await?;

        // 5. Publish the terminal event and, on failure, the error.
        match failure {
            None => {
                self.publish_dispatch_turn_end(
                    session_id,
                    assistant_msg_id,
                    FinishReason::Stop,
                    cut_off,
                    run_id,
                    codemason_types::activity::TerminationReason::Completed,
                )
                .await;
                // Return the persisted reply, as the local loop does: a
                // sub-agent task or forked skill reads its result from this
                // message's text, so an empty message would lose the relayed
                // answer.
                Ok(assistant_msg)
            }
            // The user asked to stop: a cancellation, as on the local and the
            // remote path, and not a failure.
            Some(error) if error.is_cancelled() => {
                self.publish_dispatch_turn_end(
                    session_id,
                    assistant_msg_id,
                    FinishReason::Cancelled,
                    None,
                    run_id,
                    codemason_types::activity::TerminationReason::Interrupted,
                )
                .await;
                Ok(assistant_msg)
            }
            Some(error) => {
                let detail = describe(&error, &agent_id);
                self.publish_turn_failed(session_id, &assistant_msg_id);
                self.event_bus.publish(Event::AgentError {
                    session_id: session_id.to_string(),
                    error: detail,
                });
                self.publish_dispatch_turn_end(
                    session_id,
                    assistant_msg_id,
                    FinishReason::Stop,
                    None,
                    run_id,
                    codemason_types::activity::TerminationReason::Interrupted,
                )
                .await;
                Err(error.into())
            }
        }
    }
}

/// What cut a turn off that an ACP agent ended with `stop_reason`, if anything.
fn cut_off_for(stop_reason: &str) -> Option<CutOff> {
    match stop_reason {
        "max_turn_requests" => Some(CutOff::StepLimit),
        "max_tokens" => Some(CutOff::ReplyLength),
        "refusal" => Some(CutOff::Blocked),
        _ => None,
    }
}

/// Render an [`AcpError`] with the ACP agent id, for user-facing surfaces.
fn describe(error: &AcpError, agent_id: &str) -> String {
    if error.agent() == agent_id {
        error.to_string()
    } else {
        format!("ACP agent '{agent_id}': {error}")
    }
}
