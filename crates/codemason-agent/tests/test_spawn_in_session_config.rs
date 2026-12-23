//! `AgentManager::spawn_in_session` resolves the agent and model from the
//! config of the folder the job runs in, while other sub-agents keep the
//! process config.

#[path = "support/processor_fixture.rs"]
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
use codemason_agent::session::SessionManager;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::task::{AgentManager, TaskEntry, TaskStatus};
use codemason_agent::tool;
use codemason_config::{Capabilities, Config, Cost};
use futures::stream;

/// The models of the requests the runs sent, in order.
type SentModels = Arc<Mutex<Vec<String>>>;

struct ScriptedProvider(SentModels);

struct ScriptedClient(SentModels);

#[async_trait::async_trait]
impl LlmClient for ScriptedClient {
    async fn chat(
        &self,
        request: ChatRequest,
    ) -> Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        self.0.lock().expect("sent models").push(request.model);
        let events: [StreamEvent; 2] = [
            StreamEvent::TextDelta {
                text: "job done".to_string(),
            },
            StreamEvent::Finish {
                reason: LlmFinishReason::Stop,
            },
        ];
        Ok(Box::pin(stream::iter(events)))
    }
}

#[async_trait::async_trait]
impl Provider for ScriptedProvider {
    fn id(&self) -> &'static str {
        "ollama"
    }

    fn name(&self) -> &'static str {
        "Scripted Mock Ollama"
    }

    fn default_models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo {
            id: "process-model".to_string(),
            provider_id: "ollama".to_string(),
            name: "Process model".to_string(),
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
        Ok(Box::new(ScriptedClient(Arc::clone(&self.0))))
    }
}

/// A manager over a processor whose pinned config does not know `folder-agent`.
fn manager() -> (Arc<AgentManager>, Arc<SessionProcessor>, SentModels) {
    let mut registry = ProviderRegistry::new();
    let sent = SentModels::default();
    registry.register(Box::new(ScriptedProvider(Arc::clone(&sent))));
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let event_bus = Arc::new(EventBus::new(64));
    let session_manager = Arc::new(SessionManager::new(storage, event_bus.clone()));
    let config: Config = serde_json::from_str("{}").expect("default config JSON");
    let processor = Arc::new(processor_fixture::processor(
        session_manager,
        Arc::new(registry),
        Arc::new(tool::create_default_registry()),
        Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![]))),
        event_bus.clone(),
        Some(config),
    ));
    let manager = Arc::new(AgentManager::new(event_bus, Arc::clone(&processor), 4, 300));
    (manager, processor, sent)
}

/// A folder whose own config defines `folder-agent`.
fn job_folder() -> tempfile::TempDir {
    let folder = crate::test_temp_dir().expect("tempdir");
    let config_dir = folder.path().join(".codemason");
    std::fs::create_dir_all(&config_dir).expect("create .codemason");
    std::fs::write(
        config_dir.join("codemason.json"),
        r#"{"agent":{"folder-agent":{"model":"ollama/folder-model"}}}"#,
    )
    .expect("write folder config");
    folder
}

/// Poll the task until it is no longer running.
async fn wait_ended(manager: &AgentManager, task_id: &str) -> TaskEntry {
    for _ in 0..400 {
        if let Some(entry) = manager.get_task(task_id).await
            && entry.status != TaskStatus::Running
        {
            return entry;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("task {task_id} never ended");
}

fn session_in(processor: &SessionProcessor, folder: &Path) -> String {
    processor
        .session_manager
        .create_session(folder.to_path_buf())
        .expect("session")
        .id
}

#[tokio::test]
// The lock keeps the cwd and global config stable for the whole run.
#[allow(clippy::await_holding_lock)]
async fn a_job_uses_the_agent_and_model_of_its_folder() {
    let _env = crate::global_env_lock();
    let (manager, processor, sent) = manager();
    let folder = job_folder();
    let session_id = session_in(&processor, folder.path());
    let mut reservation = manager.reserve_session(&session_id).expect("reserve");

    let entry = manager
        .spawn_in_session(
            &mut reservation,
            "scheduler",
            "folder-agent",
            "do the job",
            None,
            folder.path(),
        )
        .await
        .expect("spawn");

    assert_eq!(entry.model.as_deref(), Some("ollama/folder-model"));
    assert_eq!(
        wait_ended(&manager, &entry.id).await.status,
        TaskStatus::Completed
    );
    // The run resolves the agent again, apart from `entry.model`.
    assert_eq!(*sent.lock().expect("sent models"), ["folder-model"]);
}

#[tokio::test]
// The lock keeps the cwd and global config stable for the whole run.
#[allow(clippy::await_holding_lock)]
async fn other_sub_agents_keep_the_process_config() {
    let _env = crate::global_env_lock();
    let (manager, processor, sent) = manager();
    let folder = job_folder();
    let parent = session_in(&processor, folder.path());

    let entry = manager
        .spawn_background(
            &parent,
            "folder-agent",
            "do the job",
            None,
            folder.path(),
            None,
        )
        .await
        .expect("spawn");

    assert_eq!(entry.model.as_deref(), Some("ollama/process-model"));
    wait_ended(&manager, &entry.id).await;
    assert_eq!(*sent.lock().expect("sent models"), ["process-model"]);
}
