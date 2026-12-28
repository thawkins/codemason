//! A one-shot call of the app whose reply was cut off: `/swarm`,
//! `/research cluster` and `/spec govcreate` do not take the part that came
//! for the whole answer.
//!
//! The model is an in-process provider registered as `router`; nothing touches
//! the network.

use std::collections::HashMap;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use codemason_agent::event::Event;
use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::message::MessagePart;
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_app_core::app::App;
use codemason_config::{Capabilities, Cost};

#[path = "support/mod.rs"]
mod support;

const CONCEPT: &str = "## 1. Fresh concept\n\nfrom the model";

/// Streams one concept, and ends with the reason.
struct Client(LlmFinishReason);

#[async_trait::async_trait]
impl LlmClient for Client {
    async fn chat(
        &self,
        _request: ChatRequest,
    ) -> anyhow::Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        Ok(Box::pin(futures::stream::iter([
            StreamEvent::TextDelta {
                text: CONCEPT.to_string(),
            },
            StreamEvent::Finish {
                reason: self.0.clone(),
            },
        ])))
    }
}

/// A provider registered as `router`, which needs no API key.
struct ScriptedProvider(LlmFinishReason);

#[async_trait::async_trait]
impl Provider for ScriptedProvider {
    fn id(&self) -> &'static str {
        "router"
    }

    fn name(&self) -> &'static str {
        "Scripted cut-off provider"
    }

    fn default_models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo {
            id: "scripted-1".to_string(),
            provider_id: "router".to_string(),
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
        _options: &HashMap<String, serde_json::Value>,
    ) -> anyhow::Result<Box<dyn LlmClient>> {
        Ok(Box::new(Client(self.0.clone())))
    }
}

/// Whether any chat message holds text containing `needle`.
fn chat_contains(app: &App, needle: &str) -> bool {
    app.session.messages.iter().any(|m| {
        m.parts
            .iter()
            .any(|p| matches!(p, MessagePart::Text { text } if text.contains(needle)))
    })
}

/// An app in `cwd` whose model ends each reply with `reason`.
fn app_with(cwd: &Path, reason: LlmFinishReason) -> App {
    let mut app = support::make_app();
    let mut registry = ProviderRegistry::new();
    registry.register(Box::new(ScriptedProvider(reason)));
    app.provider_registry = Arc::new(registry);
    app.session.selected_model = Some("router/scripted-1".to_string());
    app.session.session_id = Some("s1".to_string());
    app.cwd = cwd.display().to_string();
    app.cwd_path = cwd.to_path_buf();
    app
}

async fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn test_swarm_does_not_start_from_a_cut_off_plan() {
    let dir = crate::test_temp_dir().expect("tempdir");
    let mut app = app_with(dir.path(), LlmFinishReason::Length);
    app.execute_slash_command("/swarm Harden auth").await;
    let slot = Arc::clone(&app.session.swarm_result);
    wait_until("the call returns", || slot.lock().expect("slot").is_some()).await;
    app.poll_pending_swarm().await;
    assert!(chat_contains(&app, "Swarm Error"));
    assert!(chat_contains(&app, "cut off"));
}

/// The test process works in a folder of its own until this is dropped: the
/// commands resolve their paths against its working directory.
struct InScratch {
    before: std::path::PathBuf,
    dir: tempfile::TempDir,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl InScratch {
    fn enter() -> Self {
        let lock = crate::global_env_lock();
        let dir = crate::test_temp_dir().expect("tempdir");
        let before = std::env::current_dir().expect("cwd");
        std::env::set_current_dir(dir.path()).expect("cwd");
        Self {
            before,
            dir,
            _lock: lock,
        }
    }
}

impl Drop for InScratch {
    fn drop(&mut self) {
        std::env::set_current_dir(&self.before).expect("the folder is there");
    }
}

/// `--force` replaces the concepts only with a whole list.
#[tokio::test]
#[allow(clippy::await_holding_lock)] // the working directory must stay
async fn test_cluster_does_not_replace_the_concepts_with_a_part() {
    let scratch = InScratch::enter();
    let dir = &scratch.dir;
    for (reason, cut) in [
        (LlmFinishReason::Length, true),
        (LlmFinishReason::ContextWindow, true),
        (LlmFinishReason::Stop, false),
    ] {
        let item = dir
            .path()
            .join("research")
            .join(reason.as_str().replace('_', "-"));
        std::fs::create_dir_all(item.join("sources")).expect("item");
        std::fs::write(item.join("sources/web-01.md"), "body").expect("source");
        std::fs::write(item.join("CONCEPTS.md"), "the old concepts").expect("concepts");
        let mut app = app_with(dir.path(), reason.clone());
        let mut events = app.event_bus.subscribe();
        let name = item
            .file_name()
            .expect("name")
            .to_string_lossy()
            .to_string();
        app.execute_slash_command(&format!("/research cluster {name} --force"))
            .await;
        let mut said = String::new();
        wait_until("the run ends", || {
            while let Ok(event) = events.try_recv() {
                if let Event::AgentNotice { message, .. } = event {
                    said.push_str(&message);
                }
            }
            said.contains("cut off") || said.contains("concept extraction finished")
        })
        .await;
        assert_eq!(said.contains("cut off"), cut, "{said}");
        assert_eq!(said.contains("CONCEPTS.partial.md"), cut, "{said}");
        let concepts = std::fs::read_to_string(item.join("CONCEPTS.md")).expect("concepts");
        assert_eq!(concepts == "the old concepts", cut, "{concepts}");
        let partial = std::fs::read_to_string(item.join("CONCEPTS.partial.md"));
        assert_eq!(partial.is_ok(), cut);
        if let Ok(partial) = partial {
            assert!(partial.contains("Fresh concept"), "{partial}");
            assert!(partial.contains("incomplete"), "{partial}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // the working directory must stay
async fn test_govcreate_writes_no_spec_from_a_cut_off_reply() {
    for (reason, cut) in [
        (LlmFinishReason::Length, true),
        (LlmFinishReason::Stop, false),
    ] {
        let scratch = InScratch::enter();
        let dir = &scratch.dir;
        std::fs::write(dir.path().join("arch.md"), "# Gateway\n\nRoutes.").expect("document");
        let mut app = app_with(dir.path(), reason);
        app.execute_slash_command(
            "/spec govcreate demo-arch ./arch.md ./out --language rust --type cmdline",
        )
        .await;
        let slot = Arc::clone(&app.govcreate_result);
        wait_until("the run ends", || slot.lock().expect("slot").is_some()).await;
        let report = slot.lock().expect("slot").clone().expect("report");
        assert_eq!(report.succeeded(), !cut, "{}", report.render());
        assert_eq!(
            report.render().contains("cut off"),
            cut,
            "{}",
            report.render()
        );
        let spec = dir.path().join("out/specs/demo-arch/SPEC.md");
        assert_eq!(spec.exists(), !cut);
    }
}
