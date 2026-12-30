//! One turn of an agent with a scripted model, in a project folder of its own:
//! which of its tool calls were refused.

#![allow(dead_code)]

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use codemason_agent::Config;
use codemason_agent::agent::{AgentInfo, ModelRef, resolve_agent, resolve_agent_with_customs};
use codemason_agent::event::{Event, EventBus};
use codemason_agent::llm::ChatRequest;
use codemason_agent::message::{MessagePart, ToolCallStatus};
use codemason_agent::permission::{PermissionChecker, PermissionDecision};
use codemason_agent::provider::ProviderRegistry;
use codemason_agent::session::SessionManager;
use codemason_agent::storage::Storage;
use codemason_agent::tool::{Tool, create_default_registry};
use serde_json::{Value, json};

#[path = "processor_fixture.rs"]
mod processor_fixture;
#[path = "scripted_llm.rs"]
mod scripted_llm;
use scripted_llm::{ScriptedProvider, ScriptedReply};

/// A project folder, its config, and the tools that are there besides the
/// built-in ones.
pub struct Project {
    pub dir: tempfile::TempDir,
    pub config: Value,
    /// Answer every permission question with yes, as `--yes` does. Without it,
    /// every question is refused.
    pub auto_approve: bool,
    /// Look up agents without their files, as the server does.
    pub without_files: bool,
    pub tools: Vec<Arc<dyn Tool>>,
    /// The model of an agent, by its name: `sees`, `blind`, or one that the
    /// provider does not list. `qwen3:latest`, which is blind, for the others.
    pub models: Vec<(&'static str, &'static str)>,
}

/// What came of one tool call.
#[derive(Debug)]
pub struct Call {
    pub tool: String,
    pub done: bool,
    pub error: String,
    pub output: String,
}

impl Project {
    pub fn new() -> Self {
        let dir = crate::test_temp_dir().unwrap();
        // Ends git's search for a repository here.
        std::fs::write(dir.path().join(".git"), "gitdir: none\n").unwrap();
        Self {
            dir,
            config: json!({}),
            auto_approve: false,
            without_files: false,
            tools: Vec::new(),
            models: Vec::new(),
        }
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Writes the agent file `name` below `folder`, with `fields` besides its name.
    pub fn write_agent(folder: &Path, name: &str, fields: Value, prompt: &str) {
        let mut front = json!({ "name": name, "description": "of a test" });
        front
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(
            folder.join(format!("{name}.md")),
            format!("---\n{front}\n---\n{prompt}\n"),
        )
        .unwrap();
    }

    /// A project with the agent `careful`, whose file has `rules`.
    pub fn with_careful(rules: Value) -> Self {
        let project = Self::new();
        Self::write_agent(
            &project.path().join(".codemason/agents"),
            "careful",
            json!({ "permissions": rules }),
            "Be careful.",
        );
        project
    }

    pub fn config(&self) -> Config {
        serde_json::from_value(self.config.clone()).unwrap()
    }

    pub fn agent(&self, name: &str) -> AgentInfo {
        let agent = if self.without_files {
            resolve_agent(name, &self.config())
        } else {
            resolve_agent_with_customs(name, &self.config(), self.path())
        }
        .unwrap();
        let model = self.models.iter().find(|(agent, _)| *agent == name);
        AgentInfo {
            model: Some(ModelRef {
                provider_id: "ollama".into(),
                model_id: model.map_or("qwen3:latest", |(_, id)| *id).into(),
            }),
            ..Arc::unwrap_or_clone(agent)
        }
    }

    /// Has the agent `name` make `calls`, one after the other. Returns what came
    /// of them, and the requests that the model got.
    pub async fn turn(
        &self,
        name: &str,
        calls: &[(&'static str, Value)],
    ) -> (Vec<Call>, Vec<ChatRequest>) {
        self.turns(&[(name, calls)]).await.remove(0)
    }

    /// As [`Self::turn`], for several turns of one session.
    pub async fn turns(
        &self,
        turns: &[(&str, &[(&'static str, Value)])],
    ) -> Vec<(Vec<Call>, Vec<ChatRequest>)> {
        let replies = Arc::new(Mutex::new(Vec::new()));
        let provider = ScriptedProvider {
            replies: Arc::clone(&replies),
            more_models: vec![("sees", true), ("blind", false)],
            ..Default::default()
        };
        let requests = Arc::clone(&provider.shared_captured);
        let mut providers = ProviderRegistry::new();
        providers.register(Box::new(provider));
        let tools = create_default_registry();
        for tool in &self.tools {
            tools.register(Arc::clone(tool));
        }
        let bus = Arc::new(EventBus::new(4096));
        let refuser = refuse_prompts(&bus);
        let storage = Arc::new(Storage::open_in_memory().unwrap());
        let config = self.config();
        let mut processor = processor_fixture::processor(
            Arc::new(SessionManager::new(storage, Arc::clone(&bus))),
            Arc::new(providers),
            Arc::new(tools),
            Arc::new(parking_lot::RwLock::new(PermissionChecker::from_config(
                &config,
            ))),
            bus,
            Some(config),
        );
        processor.stream_config.retry_backoff_secs = 0;
        processor.auto_approve = self.auto_approve;
        let session = processor
            .session_manager
            .create_session(self.path().to_path_buf())
            .unwrap();
        let mut results = Vec::new();
        for (name, calls) in turns {
            // Set for each turn: the agent may be asked again after a refusal,
            // and then has nothing more to say.
            let mut script: Vec<_> = calls
                .iter()
                .map(|(name, args)| ScriptedReply::ToolCallNamed {
                    name,
                    args: args.to_string(),
                })
                .collect();
            script.push(ScriptedReply::TextOnly("done"));
            *replies.lock().unwrap() = script;
            let cancel = Arc::new(AtomicBool::new(false));
            let reply = processor
                .process_message(&session.id, "do it", &self.agent(name), cancel)
                .await
                .unwrap();
            let calls = reply.parts.iter().filter_map(Call::of).collect();
            results.push((calls, std::mem::take(&mut *requests.lock().unwrap())));
        }
        refuser.abort();
        results
    }
}

impl Call {
    fn of(part: &MessagePart) -> Option<Self> {
        match part {
            MessagePart::ToolCall { tool, state, .. } => Some(Self {
                tool: tool.clone(),
                done: state.status == ToolCallStatus::Completed,
                error: state.error.clone().unwrap_or_default(),
                output: state
                    .output
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_default(),
            }),
            _ => None,
        }
    }
}

/// Refuses every permission question on `bus`.
fn refuse_prompts(bus: &Arc<EventBus>) -> tokio::task::JoinHandle<()> {
    let bus = Arc::clone(bus);
    let mut events = bus.subscribe();
    tokio::spawn(async move {
        while let Ok(event) = events.recv().await {
            if let Event::PermissionRequested {
                session_id,
                request_id,
                ..
            } = event
            {
                bus.publish(Event::PermissionReplied {
                    session_id,
                    request_id,
                    allowed: false,
                    decision: PermissionDecision::Deny,
                });
            }
        }
    })
}
