//! Startup asks for a default provider/model when none is configured.
//!
//! `App::run_startup` checks [`App::has_default_provider_model`] and, when no
//! default is configured yet, opens the provider/model setup dialog so the
//! user's answer becomes the persisted default. Each test runs in an isolated
//! project directory with the host's provider credentials cleared
//! (`slash_support::enter_project`).

// Rust 2024 makes `std::env::set_var`/`remove_var` unsafe; the isolation
// harness in `slash_support` uses them, the one sanctioned test use
// (AGENTS-LANGUAGE.md, Core Code Rules).
#![allow(unsafe_code)]
#![allow(clippy::await_holding_lock)] // the lock pins cwd/env for the whole test

mod slash_support;
mod support;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use codemason_agent::StartupTimings;
use codemason_agent::llm::LlmClient;
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_agent::storage::Storage;
use codemason_app_core::app::{App, ProviderSetupStep, StartupSession};
use codemason_config::{Capabilities, Cost};
use codemason_types::event::Event;

/// Project config that keeps the code index out of the scratch tree.
const CONFIG: &str = r#"{"code_index":{"enabled":false}}"#;

/// A provider that advertises one model and discovers it offline: the default
/// `discover_models` returns `default_models`, so no request leaves the test.
struct StubProvider;

#[async_trait::async_trait]
impl Provider for StubProvider {
    fn id(&self) -> &'static str {
        "ollama"
    }

    fn name(&self) -> &'static str {
        "Stub Ollama"
    }

    fn default_models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo {
            id: "stub-model".to_string(),
            provider_id: "ollama".to_string(),
            name: "Stub Model".to_string(),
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
            context_window: 8_192,
            max_output: Some(2_048),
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
        anyhow::bail!("the stub provider never creates a client")
    }
}

/// An app over `storage` with [`StubProvider`] as the only registered provider
/// and the startup store-index prefetch kept offline.
fn stub_app(storage: Arc<Storage>) -> App {
    let mut registry = ProviderRegistry::new();
    registry.register(Box::new(StubProvider));
    let mut app = support::make_app_with_registry(storage, Arc::new(registry));
    app.set_plugin_store_fetcher(Arc::new(codemason_plugins::FixtureStoreFetcher::new()));
    app
}

/// Storage with a stored credential for `ollama` and no selected model.
fn storage_with_provider_key() -> Arc<Storage> {
    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    storage
        .set_provider_auth("ollama", "test-key")
        .expect("seed provider key");
    storage
}

#[tokio::test(flavor = "multi_thread")]
async fn test_run_startup_prompts_for_provider_when_none_configured() {
    let (_guard, _env, _temp) = slash_support::enter_project(CONFIG);
    let mut app = support::make_app();
    app.set_plugin_store_fetcher(Arc::new(codemason_plugins::FixtureStoreFetcher::new()));
    assert!(
        app.configured_provider.is_none(),
        "no provider is configured"
    );
    assert!(app.session.selected_model.is_none(), "no model is selected");
    assert!(app.provider_setup.is_none());

    app.run_startup(&StartupSession::New, Vec::new(), StartupTimings::new())
        .await;

    assert!(
        matches!(
            app.provider_setup,
            Some(ProviderSetupStep::SelectProvider {
                selected: 0,
                force_key_entry: true,
            })
        ),
        "startup opens the provider picker: {:?}",
        app.provider_setup
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn test_run_startup_opens_model_picker_when_provider_configured() {
    let (_guard, _env, _temp) = slash_support::enter_project(CONFIG);
    let mut app = stub_app(storage_with_provider_key());
    assert_eq!(
        app.configured_provider.as_ref().map(|p| p.id.as_str()),
        Some("ollama"),
        "the stored key makes the provider configured"
    );
    assert!(app.session.selected_model.is_none());

    let mut events = app.event_bus.subscribe();
    app.run_startup(&StartupSession::New, Vec::new(), StartupTimings::new())
        .await;

    assert!(
        matches!(
            &app.provider_setup,
            Some(ProviderSetupStep::LoadingModels { provider_id, .. }) if provider_id == "ollama"
        ),
        "startup requests the configured provider's model list: {:?}",
        app.provider_setup
    );

    // The discovery task publishes its result; feed it back as the GUI does so
    // the dialog advances to the model picker.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let event = tokio::time::timeout_at(deadline, events.recv())
            .await
            .expect("discovery finishes before the deadline")
            .expect("event bus stays open");
        if matches!(
            &event,
            Event::ProviderLoadingFinished { provider_id, .. } if provider_id == "ollama"
        ) {
            app.handle_event(event).await;
            break;
        }
    }

    match &app.provider_setup {
        Some(ProviderSetupStep::SelectModel {
            provider_id,
            models,
            ..
        }) => {
            assert_eq!(provider_id, "ollama");
            assert!(
                models.iter().any(|m| m.id == "stub-model"),
                "the model picker lists the provider's models: {models:?}"
            );
        }
        other => panic!("the model picker opens: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn test_prompt_for_default_model_leaves_an_open_dialog_alone() {
    let (_guard, _env, _temp) = slash_support::enter_project(CONFIG);
    let mut app = stub_app(storage_with_provider_key());
    assert!(!app.has_default_provider_model());
    // A dialog is already open (as it was before startup reached the prompt).
    app.provider_setup = Some(ProviderSetupStep::SelectProvider {
        selected: 3,
        force_key_entry: false,
    });
    let mut events = app.event_bus.subscribe();

    app.prompt_for_default_model();

    assert!(
        matches!(
            app.provider_setup,
            Some(ProviderSetupStep::SelectProvider {
                selected: 3,
                force_key_entry: false,
            })
        ),
        "the open dialog is kept unchanged: {:?}",
        app.provider_setup
    );
    while let Ok(event) = events.try_recv() {
        assert!(
            !matches!(event, Event::ProviderLoadingStarted { .. }),
            "no model discovery is started while a dialog is open"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn test_run_startup_keeps_dialog_closed_when_default_configured() {
    let (_guard, _env, _temp) = slash_support::enter_project(CONFIG);
    let storage = storage_with_provider_key();
    storage
        .set_setting("selected_model", "ollama/stub-model")
        .expect("seed selected model");
    let mut app = stub_app(storage);
    assert!(app.has_default_provider_model());

    app.run_startup(&StartupSession::New, Vec::new(), StartupTimings::new())
        .await;

    assert!(
        app.provider_setup.is_none(),
        "a configured default model needs no prompt: {:?}",
        app.provider_setup
    );
}
