//! Scripted LLM provider for research tests.
//!
//! [`MockLlm`] registers as provider `mock` and answers every chat request
//! from a script after an optional delay, so a test can drive
//! `LlmAnalysisEngine` without a network. It records how many calls were made
//! and the peak number of calls in flight at once, which is how the
//! concurrency tests prove two LLM calls overlapped.
//!
//! Each scripted reply is either text (streamed as one delta, then a finish
//! with the given reason) or a transient error returned by `chat`.

#![allow(dead_code)] // each including test file uses a different subset

use std::collections::{HashMap, VecDeque};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use codemason_llm::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_llm::provider::{ModelInfo, Provider, ProviderRegistry};

/// One scripted answer.
#[derive(Debug, Clone)]
pub enum Reply {
    /// Stream `text`, then finish with `reason`.
    Text(String, LlmFinishReason),
    /// Fail the `chat` call with this message.
    Fail(String),
    /// Stream exactly these events, in order.
    Events(Vec<StreamEvent>),
}

impl Reply {
    /// A complete text answer.
    pub fn text(text: &str) -> Self {
        Self::Text(text.to_string(), LlmFinishReason::Stop)
    }
}

/// Shared state of the mock: script, delay and counters.
#[derive(Debug, Default)]
pub struct MockState {
    script: Mutex<VecDeque<Reply>>,
    fallback: Mutex<Option<Reply>>,
    delay: Mutex<Duration>,
    calls: AtomicUsize,
    in_flight: AtomicUsize,
    peak_in_flight: AtomicUsize,
    prompts: Mutex<Vec<String>>,
    clients_created: AtomicUsize,
    usage: Mutex<Option<(u64, u64)>>,
    usage_after_finish: std::sync::atomic::AtomicBool,
    responder: Mutex<Option<Responder>>,
}

/// Builds an answer from the prompt, for a test whose fake model must read
/// what it was sent (R-54).
#[derive(Clone)]
pub struct Responder(pub Arc<dyn Fn(&str) -> String + Send + Sync>);

impl std::fmt::Debug for Responder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Responder")
    }
}

impl MockState {
    /// Number of `chat` calls made so far.
    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    /// Highest number of calls that were in flight at the same time.
    pub fn peak_in_flight(&self) -> usize {
        self.peak_in_flight.load(Ordering::SeqCst)
    }

    /// Number of clients the provider built.
    pub fn clients_created(&self) -> usize {
        self.clients_created.load(Ordering::SeqCst)
    }

    /// The user prompt of every call, in call order.
    pub fn prompts(&self) -> Vec<String> {
        self.prompts.lock().unwrap().clone()
    }

    fn next_reply(&self, prompt: &str) -> Reply {
        let scripted = self.script.lock().unwrap().pop_front();
        if let Some(reply) = scripted {
            return reply;
        }
        let responder = self.responder.lock().unwrap().clone();
        if let Some(Responder(respond)) = responder {
            return Reply::text(&respond(prompt));
        }
        self.fallback
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| Reply::text(""))
    }
}

/// Handle a test keeps to script the mock and read its counters.
#[derive(Debug, Clone, Default)]
pub struct MockLlm {
    state: Arc<MockState>,
}

impl MockLlm {
    /// A mock with an empty script (every call answers "").
    pub fn new() -> Self {
        Self::default()
    }

    /// Delay every call by `delay` before it answers.
    pub fn with_delay(self, delay: Duration) -> Self {
        *self.state.delay.lock().unwrap() = delay;
        self
    }

    /// Queue `reply` for the next unanswered call.
    pub fn push(&self, reply: Reply) {
        self.state.script.lock().unwrap().push_back(reply);
    }

    /// Report `input`/`output` token usage with every text answer.
    pub fn with_usage(self, input: u64, output: u64) -> Self {
        *self.state.usage.lock().unwrap() = Some((input, output));
        self
    }

    /// Report usage after the finish event rather than before it, as some
    /// OpenAI-compatible providers do.
    pub fn with_usage_after_finish(self, input: u64, output: u64) -> Self {
        self.state
            .usage_after_finish
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.with_usage(input, output)
    }

    /// Answer every unscripted call with `respond(prompt)`; the prompt is the
    /// text of the request's messages.
    pub fn with_responder(self, respond: impl Fn(&str) -> String + Send + Sync + 'static) -> Self {
        *self.state.responder.lock().unwrap() = Some(Responder(Arc::new(respond)));
        self
    }

    /// Answer with `reply` once the script is exhausted.
    pub fn with_fallback(self, reply: Reply) -> Self {
        *self.state.fallback.lock().unwrap() = Some(reply);
        self
    }

    /// The mock's counters.
    pub fn state(&self) -> &MockState {
        &self.state
    }

    /// A registry holding only this mock, as provider `mock`.
    pub fn registry(&self) -> Arc<ProviderRegistry> {
        let mut registry = ProviderRegistry::new();
        registry.register(Box::new(MockProvider {
            state: self.state.clone(),
        }));
        Arc::new(registry)
    }
}

struct MockProvider {
    state: Arc<MockState>,
}

#[async_trait::async_trait]
impl Provider for MockProvider {
    fn id(&self) -> &'static str {
        "mock"
    }
    fn name(&self) -> &'static str {
        "Mock"
    }
    fn default_models(&self) -> Vec<ModelInfo> {
        Vec::new()
    }
    async fn create_client(
        &self,
        _api_key: &str,
        _base_url: Option<&str>,
        _options: &HashMap<String, serde_json::Value>,
    ) -> anyhow::Result<Box<dyn LlmClient>> {
        self.state.clients_created.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(MockClient {
            state: self.state.clone(),
        }))
    }
    fn as_any_static(&self) -> &dyn std::any::Any {
        self
    }
}

struct MockClient {
    state: Arc<MockState>,
}

#[async_trait::async_trait]
impl LlmClient for MockClient {
    async fn chat(
        &self,
        request: ChatRequest,
    ) -> anyhow::Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        let state = &self.state;
        state.calls.fetch_add(1, Ordering::SeqCst);
        let prompt = request
            .messages
            .iter()
            .map(|m| format!("{:?}", m.content))
            .collect::<Vec<_>>()
            .join("\n");
        let text = request
            .messages
            .iter()
            .filter_map(|m| match &m.content {
                codemason_llm::llm::ChatContent::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        state.prompts.lock().unwrap().push(prompt);
        let now = state.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        state.peak_in_flight.fetch_max(now, Ordering::SeqCst);
        let delay = *state.delay.lock().unwrap();
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        let reply = state.next_reply(&text);
        state.in_flight.fetch_sub(1, Ordering::SeqCst);
        match reply {
            Reply::Fail(message) => Err(anyhow::anyhow!(message)),
            Reply::Events(events) => Ok(Box::pin(futures::stream::iter(events))),
            Reply::Text(text, reason) => {
                let mut events = vec![StreamEvent::TextDelta { text }];
                let usage = (*state.usage.lock().unwrap()).map(|(input_tokens, output_tokens)| {
                    StreamEvent::Usage {
                        input_tokens,
                        output_tokens,
                    }
                });
                if state.usage_after_finish.load(Ordering::SeqCst) {
                    events.push(StreamEvent::Finish { reason });
                    events.extend(usage);
                } else {
                    events.extend(usage);
                    events.push(StreamEvent::Finish { reason });
                }
                Ok(Box::pin(futures::stream::iter(events)))
            }
        }
    }
}
