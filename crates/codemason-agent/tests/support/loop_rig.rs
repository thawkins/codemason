//! A session whose agent and whose goal checks follow a script, for the tests of
//! `/loop`.
//!
//! The provider has one list of answers for the agent and one for the check,
//! which it knows by its system prompt.

// Each test file includes this module and uses only part of it.
#![allow(dead_code)]

#[path = "processor_fixture.rs"]
mod processor_fixture;

use std::collections::{HashMap, VecDeque};
use std::pin::Pin;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use codemason_agent::agent::{AgentInfo, ModelRef};
use codemason_agent::event::{Event, EventBus};
use codemason_agent::llm::{ChatContent, ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_agent::session::SessionManager;
use codemason_agent::session::loop_state::LoopSpec;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::{SavedLoop, Storage};
use codemason_agent::tool;
use codemason_config::{Capabilities, Config, Cost};
use codemason_types::{ThinkingConfig, ThinkingLevel};
use futures::stream;
use serde_json::{Value, json};

/// An answer of the check.
pub const MET: &str = r#"{"met": true, "reason": "42 passed"}"#;
/// An answer of the check.
pub const NOT_MET: &str = r#"{"met": false, "reason": "3 tests still fail."}"#;

/// A provider that follows the same script and is billed, which `ollama` is not.
/// Its model `gpt-4o` has a price.
pub const BILLED: &str = "testprov";

/// An answer of the agent.
#[derive(Clone)]
pub enum Reply {
    /// A text, which ends the turn.
    Text(&'static str),
    /// A text that was cut off.
    CutOff,
    /// A call of the `think` tool.
    Tool,
    /// A call of the named tool with this input.
    Call(&'static str, Value),
    /// A text, once the test calls [`Rig::release`].
    Held(&'static str),
    /// Calls of these tools with these inputs, in one step.
    Calls(Vec<(&'static str, Value)>),
}

/// What the provider answers, and what it was asked.
#[derive(Default)]
pub struct Script {
    /// The agent's answers; `Text("done")` when there are no more.
    pub agent: Mutex<VecDeque<Reply>>,
    /// The checks' answers; `None` never comes. `MET` when there are no more.
    pub checks: Mutex<VecDeque<Option<&'static str>>>,
    /// The agent's requests.
    pub agent_requests: Mutex<Vec<ChatRequest>>,
    /// The checks' requests.
    pub check_requests: Mutex<Vec<ChatRequest>>,
    /// Lets a [`Reply::Held`] go.
    release: tokio::sync::Notify,
}

/// A provider with this id.
struct ScriptedProvider(&'static str, Arc<Script>);
struct ScriptedClient(Arc<Script>);

/// The text of the message of `request` at `index`.
pub fn text_at(request: &ChatRequest, index: usize) -> String {
    match &request.messages[index].content {
        ChatContent::Text(text) => text.clone(),
        ChatContent::Parts(_) => String::new(),
    }
}

#[async_trait::async_trait]
impl LlmClient for ScriptedClient {
    async fn chat(
        &self,
        request: ChatRequest,
    ) -> Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        let script = &self.0;
        let text = |text: &str, reason| {
            vec![
                StreamEvent::TextDelta {
                    text: text.to_string(),
                },
                StreamEvent::Finish { reason },
            ]
        };
        let system = request.system.as_deref().unwrap_or_default();
        let is_check = system.starts_with("You check whether an agent");
        let mut events = vec![StreamEvent::Usage {
            input_tokens: 100,
            output_tokens: 10,
        }];
        if is_check {
            script.check_requests.lock().expect("lock").push(request);
            let answer = script.checks.lock().expect("lock").pop_front();
            match answer.unwrap_or(Some(MET)) {
                Some(answer) => events.extend(text(answer, LlmFinishReason::Stop)),
                // It has read the request, and that is known, but it never answers.
                None => {
                    use futures::StreamExt;
                    return Ok(Box::pin(stream::iter(events).chain(stream::pending())));
                }
            }
        } else {
            script.agent_requests.lock().expect("lock").push(request);
            let reply = script.agent.lock().expect("lock").pop_front();
            let reply = reply.unwrap_or(Reply::Text("done"));
            if matches!(reply, Reply::Held(_)) {
                script.release.notified().await;
            }
            let call = |name: &str, input: String| {
                vec![
                    StreamEvent::ToolCallStart {
                        id: "call-1".to_string(),
                        name: name.to_string(),
                    },
                    StreamEvent::ToolCallDelta {
                        id: "call-1".to_string(),
                        args_json: input,
                    },
                    StreamEvent::ToolCallEnd {
                        id: "call-1".to_string(),
                    },
                    StreamEvent::Finish {
                        reason: LlmFinishReason::ToolUse,
                    },
                ]
            };
            let calls = |calls: Vec<(&'static str, Value)>| {
                let mut events = Vec::new();
                for (index, (name, input)) in calls.into_iter().enumerate() {
                    let id = format!("call-{index}");
                    events.extend([
                        StreamEvent::ToolCallStart {
                            id: id.clone(),
                            name: name.to_string(),
                        },
                        StreamEvent::ToolCallDelta {
                            id: id.clone(),
                            args_json: input.to_string(),
                        },
                        StreamEvent::ToolCallEnd { id },
                    ]);
                }
                events.push(StreamEvent::Finish {
                    reason: LlmFinishReason::ToolUse,
                });
                events
            };
            events.extend(match reply {
                Reply::Text(reply) => text(reply, LlmFinishReason::Stop),
                Reply::CutOff => text("I have", LlmFinishReason::Length),
                Reply::Held(reply) => text(reply, LlmFinishReason::Stop),
                Reply::Calls(each) => calls(each),
                Reply::Tool => call("think", r#"{"thought":"a deep thought"}"#.to_string()),
                Reply::Call(name, input) => call(name, input.to_string()),
            });
        }
        Ok(Box::pin(stream::iter(events)))
    }
}

#[async_trait::async_trait]
impl Provider for ScriptedProvider {
    fn id(&self) -> &'static str {
        self.0
    }

    fn name(&self) -> &'static str {
        "Scripted Mock Ollama"
    }

    fn default_models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo {
            id: "qwen3:latest".to_string(),
            provider_id: self.0.to_string(),
            name: "Qwen3".to_string(),
            cost: Cost {
                input: 0.0,
                output: 0.0,
            },
            capabilities: Capabilities {
                reasoning: false,
                streaming: true,
                vision: false,
                tool_use: true,
                thinking_levels: vec![ThinkingLevel::Auto, ThinkingLevel::Off],
            },
            context_window: 128_000,
            max_output: Some(8_192),
            request_multiplier: None,
            thinking_config: Some(ThinkingConfig::new(ThinkingLevel::Auto)),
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
        Ok(Box::new(ScriptedClient(Arc::clone(&self.1))))
    }
}

/// A session whose agent and checks follow a script.
pub struct Rig {
    pub script: Arc<Script>,
    pub processor: Arc<SessionProcessor>,
    pub session_id: String,
    pub events: tokio::sync::broadcast::Receiver<Event>,
    /// The folder that the session works in.
    pub dir: tempfile::TempDir,
    /// Raised to cancel the turn.
    pub cancel: Arc<AtomicBool>,
}

/// How a loop ended.
#[derive(Debug, PartialEq, Eq)]
pub struct Ended {
    pub status: String,
    pub verification: Option<String>,
    pub reason: Option<String>,
}

impl Rig {
    /// A session in a database of its own.
    pub fn new(settings: &Value, agent: &[Reply], checks: &[Option<&'static str>]) -> Self {
        let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
        let dir = crate::test_temp_dir().expect("a directory");
        Self::on(storage, dir, None, settings, agent, checks)
    }

    /// The session `session_id` of `storage`, or a new one, working in `dir`.
    pub fn on(
        storage: Arc<Storage>,
        dir: tempfile::TempDir,
        session_id: Option<&str>,
        settings: &Value,
        agent: &[Reply],
        checks: &[Option<&'static str>],
    ) -> Self {
        let script = Arc::new(Script {
            agent: Mutex::new(agent.iter().cloned().collect()),
            checks: Mutex::new(checks.iter().copied().collect()),
            ..Script::default()
        });
        let mut providers = ProviderRegistry::new();
        providers.register(Box::new(ScriptedProvider("ollama", Arc::clone(&script))));
        providers.register(Box::new(ScriptedProvider(BILLED, Arc::clone(&script))));
        storage
            .set_provider_auth(BILLED, "no-key")
            .expect("a stored key");
        let bus = Arc::new(EventBus::new(256));
        let events = bus.subscribe();
        let sessions = Arc::new(SessionManager::new(storage, Arc::clone(&bus)));
        let config: Config = serde_json::from_value(json!({ "loop": settings, "prices": [
            {"model": "gpt-4o", "input_per_1m": 2.5, "output_per_1m": 10.0},
        ]}))
        .expect("a valid config");
        let mut processor = processor_fixture::processor(
            sessions,
            Arc::new(providers),
            Arc::new(tool::create_default_registry()),
            Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![]))),
            bus,
            Some(config),
        );
        processor.auto_approve = true;
        let session_id = session_id.map_or_else(
            || {
                let sessions = &processor.session_manager;
                let session = sessions.create_session(dir.path().to_path_buf());
                session.expect("a session").id
            },
            str::to_string,
        );
        Self {
            script,
            processor: Arc::new(processor),
            session_id,
            events,
            dir,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Runs the turn, as a loop when there is a `spec`.
    pub async fn run(&self, spec: Option<LoopSpec>) {
        if let Some(spec) = spec {
            self.processor.start_loop(&self.session_id, spec).await;
        }
        self.send("make the tests pass").await;
    }

    /// Sends `text` and runs its turn.
    pub async fn send(&self, text: &str) {
        let mut agent = AgentInfo::new("general", "General");
        agent.model = Some(ModelRef {
            provider_id: "ollama".to_string(),
            model_id: "qwen3:latest".to_string(),
        });
        let flag = Arc::clone(&self.cancel);
        self.processor
            .process_message(&self.session_id, text, &agent, flag)
            .await
            .expect("the turn ends without an error");
    }

    /// The events since the last call of this or of [`Rig::told`].
    pub fn seen(&mut self) -> Vec<Event> {
        std::iter::from_fn(|| self.events.try_recv().ok()).collect()
    }

    /// The events since the last call: how loops ended, and the notices.
    pub fn told(&mut self) -> (Vec<Ended>, Vec<String>) {
        let (mut ended, mut notices) = (Vec::new(), Vec::new());
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::LoopTerminated {
                    status,
                    verification,
                    reason,
                    ..
                } => ended.push(Ended {
                    status,
                    verification,
                    reason,
                }),
                Event::AgentNotice { message, .. } => notices.push(message),
                _ => {}
            }
        }
        (ended, notices)
    }

    pub fn agent_requests(&self) -> usize {
        self.script.agent_requests.lock().expect("lock").len()
    }

    pub fn check_requests(&self) -> usize {
        self.script.check_requests.lock().expect("lock").len()
    }

    /// Lets the next [`Reply::Held`] go.
    pub fn release(&self) {
        self.script.release.notify_one();
    }

    /// The stored loop of the session.
    pub fn saved(&self) -> Option<SavedLoop> {
        let storage = self.processor.session_manager.storage();
        let loops = storage.saved_loops().expect("loops");
        loops
            .into_iter()
            .find(|run| run.session_id == self.session_id)
    }
}
