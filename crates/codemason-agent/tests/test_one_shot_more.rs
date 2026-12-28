//! Additional tests-only coverage for the one-shot LLM dispatch entry point
//! (`codemason_agent::one_shot::send_one_shot`).
//!
//! The sibling `test_one_shot.rs` covers only the unknown-provider rejection.
//! Here a scripted in-process provider (no network, no real LLM) drives the
//! remaining branches: the `router` and `ollama` short-circuits of
//! `resolve_api_key`, a text-stream happy path, an unexpected-event warn, the
//! stream-error bail, and a provider whose client cannot be built.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use codemason_agent::agent::ModelRef;
use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_agent::research_adapter::OneShotAskModel;
use codemason_agent::{send_one_shot, send_one_shot_reply};
use codemason_config::{Capabilities, Cost};
use futures::stream;
use serde_json::Value;
use tracing_subscriber::layer::SubscriberExt as _;

/// A scripted reply list replayed in order by the fake client.
#[derive(Clone)]
enum Reply {
    /// Text deltas then an unexpected `Usage` then a terminal `Finish`.
    Text(String),
    /// The stream emits an error mid-way.
    StreamError(String),
    /// A thinking model: reasoning, one tool call, then the answer.
    Thinking,
    /// A text that the provider ends with the reason.
    Ends(String, LlmFinishReason),
}

struct ScriptedClient {
    replies: Arc<Mutex<Vec<Reply>>>,
}

#[async_trait::async_trait]
impl LlmClient for ScriptedClient {
    async fn chat(
        &self,
        _request: ChatRequest,
    ) -> Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        let reply = self
            .replies
            .lock()
            .expect("replies lock")
            .pop()
            .unwrap_or(Reply::Text(String::new()));
        match reply {
            Reply::Text(text) => {
                let events: [StreamEvent; 4] = [
                    StreamEvent::TextDelta { text: text.clone() },
                    StreamEvent::Usage {
                        input_tokens: 1,
                        output_tokens: 2,
                    },
                    StreamEvent::TextDelta {
                        text: "-tail".to_string(),
                    },
                    StreamEvent::Finish {
                        reason: LlmFinishReason::Stop,
                    },
                ];
                Ok(Box::pin(stream::iter(events)))
            }
            Reply::Ends(text, reason) => Ok(Box::pin(stream::iter([
                StreamEvent::TextDelta { text },
                StreamEvent::Finish { reason },
            ]))),
            Reply::StreamError(message) => {
                let events: [StreamEvent; 2] = [
                    StreamEvent::TextDelta {
                        text: "partial".to_string(),
                    },
                    StreamEvent::Error { message },
                ];
                Ok(Box::pin(stream::iter(events)))
            }
            Reply::Thinking => {
                let events = [
                    StreamEvent::ReasoningStart,
                    StreamEvent::ReasoningDelta {
                        text: "hmm".to_string(),
                    },
                    StreamEvent::ReasoningSignature {
                        signature: "sig".to_string(),
                    },
                    StreamEvent::ReasoningEnd,
                    StreamEvent::ToolCallEnd {
                        id: "call".to_string(),
                    },
                    StreamEvent::TextDelta {
                        text: "answer".to_string(),
                    },
                    StreamEvent::Finish {
                        reason: LlmFinishReason::Stop,
                    },
                ];
                Ok(Box::pin(stream::iter(events)))
            }
        }
    }
}

struct ScriptedProvider {
    id: &'static str,
    replies: Arc<Mutex<Vec<Reply>>>,
    fail_client: bool,
}

#[async_trait::async_trait]
impl Provider for ScriptedProvider {
    fn id(&self) -> &str {
        self.id
    }

    fn name(&self) -> &'static str {
        "Scripted one-shot provider"
    }

    fn default_models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo {
            id: "scripted-1".to_string(),
            provider_id: self.id.to_string(),
            name: "Scripted".to_string(),
            cost: Cost {
                input: 0.0,
                output: 0.0,
            },
            capabilities: Capabilities {
                vision: false,
                tool_use: false,
                thinking_levels: vec![],
                reasoning: false,
                streaming: true,
            },
            context_window: 8192,
            max_output: Some(1024),
            request_multiplier: None,
            thinking_config: None,
            max_context_window: None,
        }]
    }

    fn as_any_static(&self) -> &(dyn std::any::Any + 'static) {
        self
    }

    async fn create_client(
        &self,
        _api_key: &str,
        _base_url: Option<&str>,
        _options: &HashMap<String, Value>,
    ) -> Result<Box<dyn LlmClient>> {
        if self.fail_client {
            anyhow::bail!("scripted client construction failure");
        }
        Ok(Box::new(ScriptedClient {
            replies: Arc::clone(&self.replies),
        }))
    }
}

fn registry(id: &'static str, replies: Vec<Reply>, fail_client: bool) -> Arc<ProviderRegistry> {
    let mut reg = ProviderRegistry::new();
    reg.register(Box::new(ScriptedProvider {
        id,
        replies: Arc::new(Mutex::new(replies)),
        fail_client,
    }));
    Arc::new(reg)
}

fn model(provider: &str) -> ModelRef {
    ModelRef {
        provider_id: provider.to_string(),
        model_id: "scripted-1".to_string(),
    }
}

#[tokio::test]
async fn send_one_shot_router_provider_collects_text_deltas() {
    // The `router` provider id short-circuits `resolve_api_key` to an empty key;
    // the client streams text deltas (with an interleaved unexpected event) and
    // the function returns their concatenation.
    let registry = registry("router", vec![Reply::Text("hello".to_string())], false);
    let out = send_one_shot(
        registry,
        None,
        model("router"),
        Some("you are a helper".to_string()),
        "hi".to_string(),
        Some(64),
    )
    .await
    .expect("the scripted stream must succeed");
    assert_eq!(out, "hello-tail");
}

#[tokio::test]
async fn send_one_shot_ollama_provider_reads_the_env_key_branch() {
    // The `ollama` id resolves its key from `OLLAMA_API_KEY` (absent -> empty),
    // exercising that branch of `resolve_api_key`.
    let registry = registry("ollama", vec![Reply::Text("ok".to_string())], false);
    let out = send_one_shot(
        registry,
        None,
        model("ollama"),
        None,
        "prompt".to_string(),
        None,
    )
    .await
    .expect("the ollama branch must reach the client");
    assert_eq!(out, "ok-tail");
}

#[tokio::test]
async fn send_one_shot_surfaces_a_stream_error() {
    let registry = registry(
        "router",
        vec![Reply::StreamError("provider hiccup".to_string())],
        false,
    );
    let err = send_one_shot(registry, None, model("router"), None, "x".to_string(), None)
        .await
        .expect_err("a stream error must abort the call");
    assert!(err.to_string().contains("LLM stream error"), "err: {err}");
}

#[tokio::test]
async fn send_one_shot_surfaces_a_client_construction_failure() {
    let registry = registry("router", Vec::new(), true);
    let err = send_one_shot(registry, None, model("router"), None, "x".to_string(), None)
        .await
        .expect_err("a client build failure must surface");
    assert!(
        err.to_string().contains("failed to create LLM client"),
        "err: {err}"
    );
}

#[tokio::test]
async fn send_one_shot_registered_provider_without_env_key_errors() {
    // A real provider id with no env mapping and no storage -> key resolution
    // fails before any client is built. `huggingface` reads HUGGINGFACE_API_KEY,
    // which is not set in the test environment.
    if std::env::var("HUGGINGFACE_API_KEY").is_ok() {
        return;
    }
    let mut reg = ProviderRegistry::new();
    reg.register(Box::new(codemason_llm::HuggingFaceProvider));
    let registry = Arc::new(reg);
    let err = send_one_shot(
        registry,
        None,
        ModelRef {
            provider_id: "huggingface".to_string(),
            model_id: "meta-llama/Llama-3-8B".to_string(),
        },
        None,
        "hello".to_string(),
        None,
    )
    .await
    .expect_err("a missing key must be reported");
    assert!(err.to_string().contains("No API key found"), "err: {err}");
}

#[tokio::test]
#[serial_test::serial]
async fn send_one_shot_counts_the_tokens_for_a_research_summary() {
    use codemason_research::run_counters::RunCounters;

    let registry = registry("router", vec![Reply::Text("hello".to_string())], false);
    let before = RunCounters::snapshot();
    send_one_shot(
        registry,
        None,
        model("router"),
        None,
        "hi".to_string(),
        None,
    )
    .await
    .expect("the scripted stream must succeed");
    let used = RunCounters::snapshot().since(before);
    assert!(used.input_tokens >= 1, "{used:?}");
    assert!(used.output_tokens >= 2, "{used:?}");
}

/// Keeps the `event` field of every warning.
struct Warnings(Arc<Mutex<Vec<String>>>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Warnings {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        struct Named(Option<String>);
        impl tracing::field::Visit for Named {
            fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
                if field.name() == "event" {
                    self.0 = Some(value.to_string());
                }
            }
            fn record_debug(&mut self, _: &tracing::field::Field, _: &dyn std::fmt::Debug) {}
        }
        let mut named = Named(None);
        event.record(&mut named);
        if *event.metadata().level() == tracing::Level::WARN {
            self.0.lock().expect("warnings lock").extend(named.0);
        }
    }
}

/// Reasoning is normal from a thinking model and can be thousands of events a
/// call, so it logs nothing. An event that has no place here still does.
#[tokio::test]
async fn send_one_shot_warns_of_a_tool_call_but_not_of_reasoning() {
    let registry = registry("router", vec![Reply::Thinking], false);
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::registry().with(Warnings(Arc::clone(&warnings)));
    let guard = tracing::subscriber::set_default(subscriber);
    let out = send_one_shot(
        registry,
        None,
        model("router"),
        None,
        "prompt".to_string(),
        None,
    )
    .await
    .expect("the answer after the reasoning");
    drop(guard);
    assert_eq!(out, "answer");
    assert_eq!(
        *warnings.lock().expect("warnings lock"),
        ["ToolCallEnd".to_string()]
    );
}

/// A caller gets a part of a reply only if it asks how the reply ended.
#[tokio::test]
async fn a_cut_off_reply_is_never_returned_as_a_complete_one() {
    use codemason_research::AskModel as _;
    for (reason, cut) in [
        (LlmFinishReason::Length, true),
        (LlmFinishReason::ContextWindow, true),
        (LlmFinishReason::Truncation, true),
        (LlmFinishReason::ContentFilter, true),
        (LlmFinishReason::Stop, false),
    ] {
        let registry = || {
            let reply = Reply::Ends("part".to_string(), reason.clone());
            registry("router", vec![reply], false)
        };
        let to = model("router");
        let text = send_one_shot(registry(), None, to.clone(), None, "q".into(), None).await;
        match text {
            Ok(text) => assert_eq!((cut, text.as_str()), (false, "part"), "{reason}"),
            Err(e) => assert!(cut && e.to_string().contains("cut off"), "{reason}: {e}"),
        }
        let reply = send_one_shot_reply(registry(), None, to.clone(), None, "q".into(), None);
        let reply = reply.await.expect("a reply");
        assert_eq!((reply.text.as_str(), reply.is_cut_off()), ("part", cut));

        let ask = OneShotAskModel {
            provider_registry: registry(),
            storage: None,
            model_ref: to.clone(),
            max_tokens: 10,
        };
        let reply = ask.reply("s", "p").await.expect("a reply");
        assert_eq!((reply.text.as_str(), reply.cut_off), ("part", cut));
        let ask = OneShotAskModel {
            provider_registry: registry(),
            ..ask
        };
        assert_eq!(ask.complete("s", "p").await.is_err(), cut, "{reason}");
    }
}
