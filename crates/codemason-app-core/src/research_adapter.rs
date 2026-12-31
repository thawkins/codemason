//! Re-export the shared research adapter from [`codemason_agent`].
//!
//! The adapter lives in the agent crate so the TUI, HTTP server, and CLI can all
//! build research sessions with the same web/local gathering wiring.

pub(crate) use codemason_agent::research_adapter::*;

use std::sync::Arc;

use codemason_agent::OneShotReply;
use codemason_agent::event::{Event, EventBus, FinishReason};

/// TUI observer that mirrors research session events to the log panel and
/// status bar using [`Event::AgentNotice`].
///
/// Each event is encoded with [`crate::research_progress::encode_progress_event`]
/// (sentinel-prefixed JSON) so the TUI can route it to the structured
/// [`ResearchProgress`](crate::research_progress::ResearchProgress) log list
/// rendered in the message window.
pub(crate) struct TuiResearchObserver {
    pub(crate) app_event_bus: Arc<EventBus>,
    pub(crate) session_id: String,
    /// Research item name, captured at spawn time so progress events carry it.
    pub(crate) name: String,
    /// Research topic, captured at spawn time so progress events carry it.
    pub(crate) topic: String,
}

impl codemason_research::SessionObserver for TuiResearchObserver {
    fn on_event(&self, event: codemason_research::SessionEvent) {
        let message =
            crate::research_progress::encode_progress_event(&self.name, &self.topic, &event);
        self.app_event_bus.publish(Event::AgentNotice {
            session_id: self.session_id.clone(),
            message,
        });
    }
}

/// One-shot LLM helper for the `/swarm` decomposition call: builds a client
/// from the session's active provider, sends the system+user message pair, and
/// collects the streaming `TextDelta` events into one [`OneShotReply`], which
/// says whether it was cut off. A `StreamEvent::Error` fails the call;
/// `StreamEvent::Finish` ends it.
pub(crate) struct CodemasonCompleter {
    pub(crate) registry: Arc<codemason_agent::provider::ProviderRegistry>,
    pub(crate) storage: Arc<codemason_agent::storage::Storage>,
    pub(crate) provider_id: String,
    pub(crate) model_id: String,
}

impl CodemasonCompleter {
    pub(crate) async fn complete(&self, system: &str, user: &str) -> anyhow::Result<OneShotReply> {
        use anyhow::Context as _;
        use codemason_agent::llm::{ChatContent, ChatMessage, ChatRequest, StreamEvent};
        use futures::StreamExt as _;

        let api_key = self
            .storage
            .get_provider_auth(&self.provider_id)
            .context("reading API key")?
            .unwrap_or_default();

        let provider = self
            .registry
            .get(&self.provider_id)
            .with_context(|| format!("provider '{}' not found", self.provider_id))?;

        let client = provider
            .create_client(&api_key, None, &Default::default())
            .await
            .context("creating LLM client")?;

        let request = ChatRequest {
            model: self.model_id.clone(),
            messages: Arc::new(vec![ChatMessage {
                role: "user".to_string(),
                content: ChatContent::Text(user.to_string()),
            }]),
            tools: Arc::new(vec![]),
            temperature: None,
            top_p: None,
            max_tokens: None,
            system: Some(std::sync::Arc::from(system)),
            options: Default::default(),
            session_id: None,
            request_id: None,
            stream_timeout_secs: None,
            thinking: None,
        };

        let mut stream = client.chat(request).await.context("starting LLM stream")?;
        let mut text = String::new();
        let mut finish = FinishReason::Stop;
        while let Some(event) = stream.next().await {
            match event {
                StreamEvent::TextDelta { text: delta } => text.push_str(&delta),
                StreamEvent::Error { message } => {
                    anyhow::bail!("LLM stream error: {message}")
                }
                StreamEvent::Finish { reason } => {
                    finish = reason;
                    break;
                }
                // Reasoning, tool-call, usage and rate-limit events carry no
                // answer text for a one-shot completion.
                StreamEvent::ReasoningStart
                | StreamEvent::ReasoningDelta { .. }
                | StreamEvent::ReasoningEnd
                | StreamEvent::ReasoningSignature { .. }
                | StreamEvent::ToolCallStart { .. }
                | StreamEvent::ToolCallDelta { .. }
                | StreamEvent::ToolCallEnd { .. }
                | StreamEvent::Usage { .. }
                | StreamEvent::UsageDetails { .. }
                | StreamEvent::ServedBy { .. }
                | StreamEvent::RateLimit { .. } => {}
            }
        }
        Ok(OneShotReply { text, finish })
    }
}

#[cfg(test)]
#[path = "../tests/inline/research_adapter_tests.rs"]
mod tests;
