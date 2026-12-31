//! A shared scripted LLM provider for the agent loop tests.
//!
//! Several loop tests each carried their own copy of this mock: a provider
//! (id `ollama`, model `qwen3:latest`) whose client replays a script of
//! replies and records every request. The copies differed only in the
//! optional hooks this module exposes as fields (a chat notification, a
//! stream delay, a gate, a thinking config), so they share this one.
//!
//! Reply order: each `chat` call takes the first scripted reply; once one
//! reply is left it repeats for every further call. An empty script answers
//! `TextOnly("done")`.

// Each test file includes this module and uses only part of it.
#![allow(dead_code)]

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::provider::{ModelInfo, Provider};
use codemason_config::{Capabilities, Cost};
use codemason_types::ThinkingConfig;
use futures::stream;

/// One scripted answer from the mock model.
#[derive(Clone, Debug)]
pub enum ScriptedReply {
    /// A named tool call followed by `Finish { ToolUse }`.
    ToolCallNamed { name: &'static str, args: String },
    /// Text and then a named tool call in one reply, ending with
    /// `Finish { ToolUse }`.
    TextThenToolCall {
        text: &'static str,
        name: &'static str,
        args: String,
    },
    /// Text-only response ending with `Finish { Stop }`.
    TextOnly(&'static str),
    /// A reply the provider cut with `Finish { Length }` before sending any
    /// content (the shape of a Codex `response.incomplete` with
    /// `max_output_tokens`).
    EmptyTruncated,
    /// Text that the provider ends with the given reason.
    Ends(&'static str, LlmFinishReason),
    /// A `think` call that the provider ends with the given reason.
    ToolCallEnds(LlmFinishReason),
    /// A `think` call whose stream stops with no word on why.
    ToolCallSilent,
    /// A stream that ends with no events at all (a connection that closed with
    /// no finish signal and no content).
    SilentEof,
    /// The client panics instead of answering.
    Panic,
    /// The provider refuses the request for good.
    Refused,
}

/// The id of the provider that is billed, which `ollama` is not.
#[allow(dead_code)]
pub const BILLED: &str = "testprov";

/// Chooses the reply to a request.
pub type Answer = Arc<dyn Fn(&ChatRequest) -> ScriptedReply + Send + Sync>;

/// The mock provider. Build it with a struct literal and
/// `..Default::default()` for the hooks a test does not use.
#[derive(Clone, Default)]
pub struct ScriptedProvider {
    /// The script, consumed in order (see the module docs).
    pub replies: Arc<Mutex<Vec<ScriptedReply>>>,
    /// When set, it answers each request and the script is not used. For several
    /// agents at once, whose requests come in any order.
    pub answer: Option<Answer>,
    /// Number of `chat` calls made so far.
    pub call_count: Arc<AtomicU32>,
    /// Every request the client received, in order.
    pub shared_captured: Arc<Mutex<Vec<ChatRequest>>>,
    /// Sent one `()` per `chat` call, after the reply is chosen.
    pub notify_chat: Option<tokio::sync::mpsc::UnboundedSender<()>>,
    /// How long `chat` waits (yielding to the runtime) before returning its
    /// stream, so a test can act while the turn is still inside the LLM stage.
    pub chat_delay: Option<Duration>,
    /// When set, every `chat` call waits for one permit and uses it up, so a
    /// test decides when the model answers.
    pub gate: Option<Arc<tokio::sync::Semaphore>>,
    /// Whether a reply reports the size of its request, as a provider does, and
    /// not a fixed number of tokens.
    pub reports_size: bool,
    /// Models besides `qwen3:latest`, and whether each sees pictures.
    pub more_models: Vec<(&'static str, bool)>,
    /// The thinking config advertised on the one model.
    pub thinking_config: Option<ThinkingConfig>,
    /// Whether this is the provider [`BILLED`] and not `ollama`. It needs a key.
    pub billed: bool,
}

/// The client `ScriptedProvider::create_client` hands out; shares the
/// provider's script, counter and capture list.
struct ScriptedClient {
    answer: Option<Answer>,
    replies: Arc<Mutex<Vec<ScriptedReply>>>,
    call_count: Arc<AtomicU32>,
    captured: Arc<Mutex<Vec<ChatRequest>>>,
    notify_chat: Option<tokio::sync::mpsc::UnboundedSender<()>>,
    chat_delay: Option<Duration>,
    gate: Option<Arc<tokio::sync::Semaphore>>,
    reports_size: bool,
}

/// The stream of one named tool call, up to its `Finish { ToolUse }`.
fn tool_call_events(name: &str, args: String) -> Vec<StreamEvent> {
    vec![
        StreamEvent::ToolCallStart {
            id: "call_1".to_string(),
            name: name.to_string(),
        },
        StreamEvent::ToolCallDelta {
            id: "call_1".to_string(),
            args_json: args,
        },
        StreamEvent::ToolCallEnd {
            id: "call_1".to_string(),
        },
        StreamEvent::Usage {
            input_tokens: 10,
            output_tokens: 5,
        },
        StreamEvent::Finish {
            reason: LlmFinishReason::ToolUse,
        },
    ]
}

#[async_trait::async_trait]
impl LlmClient for ScriptedClient {
    async fn chat(
        &self,
        request: ChatRequest,
    ) -> Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        let size = codemason_agent::compaction::estimate_chat_request_tokens(&request);
        // The model `refuses` answers as a provider whose model takes no pictures.
        let refused =
            request.model == "refuses" && format!("{:?}", request.messages).contains("ImageUrl");
        let answer = self.answer.as_ref().map(|answer| answer(&request));
        self.captured.lock().expect("captured lock").push(request);
        if refused {
            anyhow::bail!("API error (400): image input is not supported");
        }
        self.call_count.fetch_add(1, Ordering::SeqCst);
        let reply = if let Some(answer) = answer {
            answer
        } else {
            let mut replies = self.replies.lock().expect("replies lock");
            if replies.len() > 1 {
                replies.remove(0)
            } else {
                replies
                    .last()
                    .cloned()
                    .unwrap_or(ScriptedReply::TextOnly("done"))
            }
        };
        if let Some(tx) = &self.notify_chat {
            let _ = tx.send(()); // INTENTIONAL: a test that stopped listening is fine
        }
        if let Some(delay) = self.chat_delay {
            // Yield to the runtime: a blocking sleep would stall the
            // current-thread runtime the loop tests use, so the window this
            // delay exists to open would never occur.
            tokio::time::sleep(delay).await;
        }
        if let Some(gate) = &self.gate {
            gate.acquire().await.expect("gate is open").forget();
        }
        let mut events: Vec<StreamEvent> = match reply {
            ScriptedReply::Panic => panic!("scripted panic"),
            ScriptedReply::Refused => anyhow::bail!("API error (400): bad request"),
            ScriptedReply::TextOnly(text) => vec![
                StreamEvent::TextDelta {
                    text: text.to_string(),
                },
                StreamEvent::Usage {
                    input_tokens: 10,
                    output_tokens: 5,
                },
                StreamEvent::Finish {
                    reason: LlmFinishReason::Stop,
                },
            ],
            ScriptedReply::ToolCallNamed { name, args } => tool_call_events(name, args),
            ScriptedReply::TextThenToolCall { text, name, args } => {
                let mut events = vec![StreamEvent::TextDelta {
                    text: text.to_string(),
                }];
                events.extend(tool_call_events(name, args));
                events
            }
            ScriptedReply::EmptyTruncated => vec![StreamEvent::Finish {
                reason: LlmFinishReason::Length,
            }],
            ScriptedReply::Ends(text, reason) => vec![
                StreamEvent::TextDelta {
                    text: text.to_string(),
                },
                StreamEvent::Finish { reason },
            ],
            ScriptedReply::ToolCallEnds(reason) => {
                let args = r#"{"thought":"go on"}"#.to_string();
                let mut events = tool_call_events("think", args);
                events.pop();
                events.push(StreamEvent::Finish { reason });
                events
            }
            ScriptedReply::ToolCallSilent => {
                let mut events = tool_call_events("think", r#"{"thought":"go on"}"#.to_string());
                events.pop();
                events
            }
            ScriptedReply::SilentEof => Vec::new(),
        };
        if self.reports_size {
            for event in &mut events {
                if let StreamEvent::Usage { input_tokens, .. } = event {
                    *input_tokens = size as u64;
                }
            }
        }
        Ok(Box::pin(stream::iter(events)))
    }
}

#[async_trait::async_trait]
impl Provider for ScriptedProvider {
    fn id(&self) -> &'static str {
        if self.billed { BILLED } else { "ollama" }
    }
    fn name(&self) -> &'static str {
        "Scripted Mock Ollama"
    }
    fn default_models(&self) -> Vec<ModelInfo> {
        let qwen = ModelInfo {
            id: "qwen3:latest".to_string(),
            provider_id: self.id().to_string(),
            name: "Qwen3".to_string(),
            cost: Cost {
                input: 0.0,
                output: 0.0,
            },
            capabilities: Capabilities {
                vision: false,
                tool_use: true,
                thinking_levels: vec![],
                reasoning: false,
                streaming: true,
            },
            context_window: 128_000,
            max_output: Some(8_192),
            request_multiplier: None,
            thinking_config: self.thinking_config.clone(),
            max_context_window: None,
        };
        let more = self.more_models.iter().map(|(id, vision)| {
            let mut model = qwen.clone();
            model.id = (*id).to_string();
            model.capabilities.vision = *vision;
            model
        });
        more.chain([qwen.clone()]).collect()
    }
    fn as_any_static(&self) -> &(dyn std::any::Any + 'static) {
        self
    }
    async fn create_client(
        &self,
        _api_key: &str,
        _base_url: Option<&str>,
        _options: &HashMap<String, serde_json::Value>,
    ) -> Result<Box<dyn LlmClient>> {
        Ok(Box::new(ScriptedClient {
            answer: self.answer.clone(),
            replies: Arc::clone(&self.replies),
            call_count: Arc::clone(&self.call_count),
            captured: Arc::clone(&self.shared_captured),
            notify_chat: self.notify_chat.clone(),
            chat_delay: self.chat_delay,
            gate: self.gate.clone(),
            reports_size: self.reports_size,
        }))
    }
}
