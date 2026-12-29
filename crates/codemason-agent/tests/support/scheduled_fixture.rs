//! What the tests of the scheduled job engine share: a scripted provider, and
//! one process with an engine on a given storage.
//!
//! The provider can hold its reply behind a gate, so a test can act while the
//! agent is busy.

// Each test file includes this module and uses only part of it.
#![allow(dead_code)]
// `std::env::set_var` is unsafe in edition 2024.
#![allow(unsafe_code)]

#[path = "processor_fixture.rs"]
mod processor_fixture;

use std::collections::HashMap;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use codemason_agent::event::EventBus;
use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_agent::scheduled::{ConfigSource, EngineTiming, JobEngine};
use codemason_agent::session::SessionManager;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::task::AgentManager;
use codemason_agent::tool;
use codemason_agent::workflow::Timing;
use codemason_config::{Capabilities, Config, ConfigJob, Cost, JobTrigger, ScheduledConfig};
use futures::stream;
use tokio::sync::Semaphore;

// ---------------------------------------------------------------------------
// The scripted provider
// ---------------------------------------------------------------------------

/// What the provider does with a request.
#[derive(Clone)]
pub struct Script {
    /// The text of the reply.
    pub reply: String,
    /// The finish reason of the reply.
    pub finish: LlmFinishReason,
    /// Holds every reply until permits are added.
    pub gate: Option<Arc<Semaphore>>,
    /// Answer the first request with a tool call, so the agent takes a second
    /// step. It notices a cancel only between steps.
    pub two_steps: bool,
    /// Make that tool call a `Bash` call of this command, once for every agent.
    pub bash: Option<String>,
    /// Panic instead of replying.
    pub panics: bool,
    /// The messages of the requests received, as text.
    pub requests: Arc<Mutex<Vec<String>>>,
    /// The names of the tools each request offered.
    pub tools: Arc<Mutex<Vec<Vec<String>>>>,
    /// The model each request was for.
    pub models: Arc<Mutex<Vec<String>>>,
}

impl Script {
    pub fn replying() -> Self {
        Self {
            reply: "scheduled work done".to_string(),
            finish: LlmFinishReason::Stop,
            gate: None,
            two_steps: false,
            bash: None,
            panics: false,
            requests: Arc::default(),
            tools: Arc::default(),
            models: Arc::default(),
        }
    }

    pub fn gated() -> Self {
        Self {
            gate: Some(Arc::new(Semaphore::new(0))),
            ..Self::replying()
        }
    }

    pub fn gated_two_steps() -> Self {
        Self {
            two_steps: true,
            ..Self::gated()
        }
    }

    /// Calls `Bash` with `command` first, then replies.
    pub fn calling_bash(command: String) -> Self {
        Self {
            two_steps: true,
            bash: Some(command),
            ..Self::replying()
        }
    }

    /// Lets every reply through from now on.
    pub fn open_gate(&self) {
        let gate = self.gate.as_ref().expect("a gated script");
        gate.add_permits(1000);
    }

    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().expect("requests").clone()
    }

    /// Waits until the provider has received `count` requests.
    pub async fn wait_for_requests(&self, count: usize) {
        wait_until("the provider is asked", || self.requests().len() >= count).await;
    }
}

struct Scripted(Script);

#[async_trait::async_trait]
impl LlmClient for Scripted {
    async fn chat(
        &self,
        request: ChatRequest,
    ) -> Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        let text = format!("{:?}", request.messages);
        let tools = request.tools.iter().map(|tool| tool.name.clone());
        self.0.tools.lock().expect("tools").push(tools.collect());
        let model = request.model.clone();
        self.0.models.lock().expect("models").push(model);
        let first = {
            let mut requests = self.0.requests.lock().expect("requests");
            requests.push(text.clone());
            match self.0.bash {
                // The messages of an agent that has made the call name it.
                Some(_) => !text.contains("call-1"),
                None => requests.len() == 1,
            }
        };
        assert!(!self.0.panics, "scripted provider panic");
        if let Some(gate) = &self.0.gate {
            let _permit = gate.acquire().await.expect("gate");
        }
        let events = if first && self.0.two_steps {
            let id = "call-1".to_string();
            let (name, args) = match &self.0.bash {
                Some(command) => ("Bash", serde_json::json!({ "command": command })),
                None => ("think", serde_json::json!({ "thought": "next" })),
            };
            vec![
                StreamEvent::ToolCallStart {
                    id: id.clone(),
                    name: name.to_string(),
                },
                StreamEvent::ToolCallDelta {
                    id: id.clone(),
                    args_json: args.to_string(),
                },
                StreamEvent::ToolCallEnd { id },
                StreamEvent::Finish {
                    reason: LlmFinishReason::ToolUse,
                },
            ]
        } else {
            vec![
                StreamEvent::TextDelta {
                    text: self.0.reply.clone(),
                },
                StreamEvent::Finish {
                    reason: self.0.finish.clone(),
                },
            ]
        };
        Ok(Box::pin(stream::iter(events)))
    }
}

#[async_trait::async_trait]
impl Provider for Scripted {
    fn id(&self) -> &'static str {
        "ollama"
    }

    fn name(&self) -> &'static str {
        "Scripted Mock Ollama"
    }

    fn default_models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo {
            id: "qwen3:latest".to_string(),
            provider_id: "ollama".to_string(),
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
        _options: &HashMap<String, serde_json::Value>,
    ) -> Result<Box<dyn LlmClient>> {
        Ok(Box::new(Self(self.0.clone())))
    }
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// The folder of the user config, empty and of one test: the engine reads the
/// config of a job's folder together with that of the user.
pub struct UserConfig {
    pub dir: tempfile::TempDir,
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl UserConfig {
    pub fn new() -> Self {
        let lock = crate::global_env_lock();
        let dir = crate::test_temp_dir().expect("tempdir");
        let names = [
            "XDG_CONFIG_HOME",
            "CODEMASON_CONFIG",
            "CODEMASON_CONFIG_CONTENT",
        ];
        let saved = names.map(|name| (name, std::env::var_os(name))).into();
        // SAFETY: changes the process environment under the crate-wide lock,
        // which this value holds until it has restored it.
        unsafe {
            std::env::set_var("XDG_CONFIG_HOME", dir.path());
            std::env::remove_var("CODEMASON_CONFIG");
            std::env::remove_var("CODEMASON_CONFIG_CONTENT");
        }
        Self {
            dir,
            saved,
            _lock: lock,
        }
    }
}

impl Drop for UserConfig {
    fn drop(&mut self) {
        // SAFETY: as in `new`; the lock is released after this.
        unsafe {
            for (name, value) in &self.saved {
                match value {
                    Some(value) => std::env::set_var(name, value),
                    None => std::env::remove_var(name),
                }
            }
        }
    }
}

/// One process that runs scheduled jobs.
pub struct Process {
    pub engine: Arc<JobEngine>,
    pub manager: Arc<AgentManager>,
    pub processor: Arc<SessionProcessor>,
}

/// A process launched in `folder` that works on `storage` and has `config` as
/// its own config. Without a `script` there is no provider, so every agent
/// fails.
pub fn process(
    storage: Arc<Storage>,
    source: ConfigSource,
    folder: &Path,
    script: Option<&Script>,
    config: Config,
) -> Process {
    let mut registry = ProviderRegistry::new();
    if let Some(script) = script {
        registry.register(Box::new(Scripted(script.clone())));
    }
    let event_bus = Arc::new(EventBus::new(64));
    let session_manager = Arc::new(SessionManager::new(storage, Arc::clone(&event_bus)));
    let processor: Arc<SessionProcessor> = Arc::new(processor_fixture::processor(
        session_manager,
        Arc::new(registry),
        Arc::new(tool::create_default_registry()),
        Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![]))),
        Arc::clone(&event_bus),
        Some(config),
    ));
    let manager = Arc::new(AgentManager::new(event_bus, Arc::clone(&processor), 4, 300));
    assert!(processor.agent_manager.set(Arc::clone(&manager)).is_ok());
    let engine = JobEngine::with_timing(
        Arc::clone(&processor),
        source,
        folder.to_path_buf(),
        timing(),
    );
    Process {
        engine,
        manager,
        processor,
    }
}

/// Short intervals. The stale time of workflows stays long: a slow machine must
/// not make a live runner look gone.
pub fn timing() -> EngineTiming {
    EngineTiming {
        heartbeat: Duration::from_millis(50),
        stale: Duration::from_millis(400),
        poll: Duration::from_millis(10),
        mcp_wait: Duration::from_secs(20),
        folder_backend: Duration::from_secs(3),
        read_wait: Duration::from_millis(500),
        workflow: Timing {
            tick: Duration::from_millis(20),
            stale_after: Duration::from_secs(60),
        },
    }
}

pub async fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..1000 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting until {what}");
}

pub fn definition(id: &str) -> ConfigJob {
    ConfigJob {
        id: id.to_string(),
        name: None,
        agent: None,
        prompt: "run {{payload}}".to_string(),
        trigger: JobTrigger::Webhook,
        backend: None,
        dispatch: Vec::new(),
        enabled: true,
        webhook_secret_env: None,
        directory: None,
        workflow: None,
    }
}

pub fn config_with(definitions: Vec<ConfigJob>) -> ScheduledConfig {
    ScheduledConfig {
        jobs: definitions,
        ..ScheduledConfig::default()
    }
}
