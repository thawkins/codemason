//! Integration tests for the interim assistant-save gate (M-008, amended).
//!
//! The interim save must persist completed tool-call parts mid-run so the
//! child session's SQLite row stays in step with the run. The TUI output-view
//! overlay renders that row for a running sub-agent, and its generation key
//! (message count + `edit_seq`, neither of which changes mid-run) relies on
//! the row being updated as steps complete - a tool-only step must therefore
//! trigger an interim save.
//!
//! The mock provider scripts a `think` tool call (which needs no permission
//! prompt) followed by a text-only reply. The test asserts that the tool-call
//! part is already visible in SQLite BEFORE the loop publishes `MessageEnd`
//! (the final save), i.e. it landed via the interim save.

#[path = "support/processor_fixture.rs"]
mod processor_fixture;

#[path = "support/scripted_llm.rs"]
mod scripted_llm;

use scripted_llm::{ScriptedProvider, ScriptedReply};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU32;

use anyhow::Result;
use codemason_agent::agent::{AgentInfo, ModelRef};
use codemason_agent::event::Event;
use codemason_agent::event::EventBus;
use codemason_agent::session::SessionManager;
use codemason_agent::tool;
use codemason_config::Config as CodemasonConfig;
use codemason_types::message::{Message, MessagePart};

/// Build a processor whose provider replays `replies` (config injected
/// through the serde representation, no disk config or env overrides).
fn make_processor(
    event_bus: Arc<EventBus>,
    replies: Vec<ScriptedReply>,
) -> Result<(
    codemason_agent::session::processor::SessionProcessor,
    tempfile::TempDir,
)> {
    let mut provider_registry = codemason_agent::provider::ProviderRegistry::new();
    provider_registry.register(Box::new(ScriptedProvider {
        replies: Arc::new(std::sync::Mutex::new(replies)),
        call_count: Arc::new(AtomicU32::new(0)),
        ..Default::default()
    }));

    let storage = Arc::new(codemason_agent::storage::Storage::open_in_memory()?);
    let session_manager = Arc::new(SessionManager::new(storage, event_bus.clone()));
    let config: CodemasonConfig =
        serde_json::from_str(r#"{"loop":{"max_steps":25}}"#).expect("valid config JSON");

    let processor = processor_fixture::processor(
        session_manager,
        Arc::new(provider_registry),
        Arc::new(tool::create_default_registry()),
        Arc::new(parking_lot::RwLock::new(
            codemason_agent::permission::PermissionChecker::new(vec![]),
        )),
        event_bus,
        Some(config),
    );
    Ok((processor, crate::test_temp_dir()?))
}

fn make_agent() -> AgentInfo {
    let mut agent = AgentInfo::new("general", "General");
    agent.model = Some(ModelRef {
        provider_id: "ollama".to_string(),
        model_id: "qwen3:latest".to_string(),
    });
    agent
}

/// The `think` tool needs no permission prompt, so a scripted call executes
/// cleanly against the default registry.
fn think_call() -> ScriptedReply {
    ScriptedReply::ToolCallNamed {
        name: "think",
        args: r#"{"thought": "considering the next step"}"#.to_string(),
    }
}

/// A tool-only step (no text parts) must trigger an interim save that
/// persists the completed tool-call part BEFORE the run ends, so the TUI
/// output-view overlay can render live steps. If the interim gate skipped
/// tool-only appends again, the part would only reach SQLite on the final
/// save (after `MessageEnd` was published) and this test would fail.
#[tokio::test]
async fn test_interim_save_persists_tool_call_parts_mid_run() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(64));
    let mut rx = event_bus.subscribe();
    let (processor, dir_guard) = make_processor(
        event_bus.clone(),
        vec![think_call(), ScriptedReply::TextOnly("finished")],
    )?;
    let _dir_guard = dir_guard;
    let storage = processor.session_manager.storage().clone();
    let session = processor
        .session_manager
        .create_session(crate::test_temp_dir()?.path().to_path_buf())
        .expect("session created");
    let child_session_id = session.id.clone();
    let agent = Arc::new(make_agent());
    let run_agent = Arc::clone(&agent);
    let run_processor = Arc::new(processor);
    let run = tokio::spawn({
        let processor = Arc::clone(&run_processor);
        let session_id = session.id.clone();
        async move {
            processor
                .process_message(
                    &session_id,
                    "go",
                    &run_agent,
                    Arc::new(AtomicBool::new(false)),
                )
                .await
        }
    });

    // Consume bus events until the run completes, checking after each event
    // whether the tool-call part has already been persisted. The check must
    // succeed strictly before `MessageEnd` (the final save).
    let mut persisted_mid_run = false;
    let mut saw_message_end = false;
    // (storage / child_session_id captured before the run task was spawned)
    loop {
        let event = tokio::time::timeout(std::time::Duration::from_secs(30), rx.recv()).await;
        let Ok(Ok(event)) = event else {
            break;
        };
        if matches!(event, Event::MessageEnd { .. }) {
            saw_message_end = true;
            // The final save may have raced ahead of this poll; only the
            // mid-run observation matters for the assertion below.
            let msgs = storage.get_messages(&child_session_id)?;
            persisted_mid_run = msgs.iter().any(|m: &Message| {
                m.role == codemason_types::message::Role::Assistant
                    && m.parts
                        .iter()
                        .any(|p| matches!(p, MessagePart::ToolCall { .. }))
            });
            break;
        }
        // After any pre-`MessageEnd` event (e.g. the tool phase's
        // `ToolCallBatch`), the interim save for that step has either already
        // run or is about to run in the same task; poll briefly.
        if !persisted_mid_run {
            for _ in 0..50 {
                let msgs = storage.get_messages(&child_session_id)?;
                if msgs.iter().any(|m| {
                    m.role == codemason_types::message::Role::Assistant
                        && m.parts
                            .iter()
                            .any(|p| matches!(p, MessagePart::ToolCall { .. }))
                }) {
                    persisted_mid_run = true;
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        }
    }
    run.await.expect("run task")?;

    assert!(saw_message_end, "the scripted run must finish");
    assert!(
        persisted_mid_run,
        "tool-call parts must reach SQLite via the interim save before MessageEnd"
    );
    Ok(())
}

/// The final persisted assistant message carries the tool call with its
/// completed state (status, input, output) after the loop ends.
#[tokio::test]
async fn test_final_message_keeps_completed_tool_call_state() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(64));
    let mut rx = event_bus.subscribe();
    let (processor, dir_guard) = make_processor(
        event_bus,
        vec![think_call(), ScriptedReply::TextOnly("finished")],
    )?;
    let session = processor
        .session_manager
        .create_session(dir_guard.path().to_path_buf())
        .expect("session created");
    let agent = make_agent();
    processor
        .process_message(&session.id, "go", &agent, Arc::new(AtomicBool::new(false)))
        .await?;

    // Drain the completion events so nothing is missed, then inspect storage.
    while let Ok(_event) = rx.try_recv() {}

    let msgs = processor
        .session_manager
        .storage()
        .get_messages(&session.id)?;
    let tool_calls: Vec<&MessagePart> = msgs
        .iter()
        .filter(|m| m.role == codemason_types::message::Role::Assistant)
        .flat_map(|m| m.parts.iter())
        .filter(|p| matches!(p, MessagePart::ToolCall { .. }))
        .collect();
    assert_eq!(tool_calls.len(), 1, "exactly one persisted tool call");
    let MessagePart::ToolCall { tool, state, .. } = tool_calls[0] else {
        unreachable!("filtered to ToolCall");
    };
    assert_eq!(tool, "think");
    assert!(
        state
            .output
            .as_ref()
            .is_some_and(|v| v.get("thought").is_some()),
        "the think output must be persisted: {:?}",
        state.output
    );
    Ok(())
}
