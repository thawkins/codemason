//! Integration tests for the empty-truncated-reply retry.
//!
//! A provider can end a response without completing it and without sending any
//! content (the Codex backend answers `response.incomplete` with
//! `max_output_tokens` after a reasoning pass). Ending the turn there left the
//! user with an empty assistant message and a notice instead of a reply, so the
//! session loop sends the request again once: bounded by the retry budget, and
//! only for a reply that carried no text and no tool call.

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
use codemason_agent::event::{Event, EventBus};
use codemason_agent::llm::ChatRequest;
use codemason_agent::session::SessionManager;
use codemason_agent::tool;
use codemason_config::Config as CodemasonConfig;
use codemason_types::ThinkingConfig;
use codemason_types::ThinkingLevel;
use codemason_types::message::{Message, MessagePart, Role};

/// Build a processor whose provider replays `replies`, returning the processor,
/// the call counter and the requests it captured so a test can assert what was
/// sent on each attempt.
fn make_processor(
    event_bus: Arc<EventBus>,
    replies: Vec<ScriptedReply>,
) -> Result<(
    codemason_agent::session::processor::SessionProcessor,
    Arc<AtomicU32>,
    Arc<std::sync::Mutex<Vec<ChatRequest>>>,
    tempfile::TempDir,
)> {
    let call_count = Arc::new(AtomicU32::new(0));
    let captured = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut provider_registry = codemason_agent::provider::ProviderRegistry::new();
    provider_registry.register(Box::new(ScriptedProvider {
        replies: Arc::new(std::sync::Mutex::new(replies)),
        call_count: Arc::clone(&call_count),
        shared_captured: Arc::clone(&captured),
        ..Default::default()
    }));

    let storage = Arc::new(codemason_agent::storage::Storage::open_in_memory()?);
    let session_manager = Arc::new(SessionManager::new(storage, event_bus.clone()));
    let config: CodemasonConfig =
        serde_json::from_str(r#"{"loop":{"max_steps":25}}"#).expect("valid config JSON");

    let mut processor = processor_fixture::processor(
        session_manager,
        Arc::new(provider_registry),
        Arc::new(tool::create_default_registry()),
        Arc::new(parking_lot::RwLock::new(
            codemason_agent::permission::PermissionChecker::new(vec![]),
        )),
        event_bus,
        Some(config),
    );
    // The retry path honours the stream backoff; zero it so the test does not
    // sleep for the default two seconds.
    processor.stream_config.retry_backoff_secs = 0;
    Ok((processor, call_count, captured, crate::test_temp_dir()?))
}

fn make_agent() -> AgentInfo {
    let mut agent = AgentInfo::new("general", "General");
    agent.model = Some(ModelRef {
        provider_id: "ollama".to_string(),
        model_id: "qwen3:latest".to_string(),
    });
    agent
}

/// The agent as the user configured it - reasoning at medium depth.
fn make_reasoning_agent() -> AgentInfo {
    let mut agent = make_agent();
    agent.thinking = Some(ThinkingConfig::new(ThinkingLevel::Medium));
    agent
}

/// Run one turn, collecting the notices the processor publishes.
async fn run_turn(
    processor: Arc<codemason_agent::session::processor::SessionProcessor>,
    rx: &mut tokio::sync::broadcast::Receiver<Event>,
) -> Result<Vec<String>> {
    run_turn_with_agent(processor, rx, make_agent()).await
}

/// Run one turn with a specific agent, collecting the notices published.
async fn run_turn_with_agent(
    processor: Arc<codemason_agent::session::processor::SessionProcessor>,
    rx: &mut tokio::sync::broadcast::Receiver<Event>,
    agent: AgentInfo,
) -> Result<Vec<String>> {
    let session = processor
        .session_manager
        .create_session(crate::test_temp_dir()?.path().to_path_buf())
        .expect("session created");
    let session_id = session.id.clone();
    let agent = Arc::new(agent);
    let run = tokio::spawn({
        let processor = Arc::clone(&processor);
        let session_id = session_id.clone();
        let agent = Arc::clone(&agent);
        async move {
            processor
                .process_message(&session_id, "go", &agent, Arc::new(AtomicBool::new(false)))
                .await
        }
    });

    let mut notices = Vec::new();
    loop {
        let event = tokio::time::timeout(std::time::Duration::from_secs(30), rx.recv()).await;
        let Ok(Ok(event)) = event else {
            break;
        };
        match event {
            Event::AgentNotice { message, .. } => notices.push(message),
            Event::MessageEnd { .. } => break,
            _ => {}
        }
    }
    run.await.expect("run task")?;
    Ok(notices)
}

/// The assistant message a turn saved (the last assistant row in storage).
fn assistant_text(processor: &codemason_agent::session::processor::SessionProcessor) -> String {
    let storage = processor.session_manager.storage();
    let sessions = storage.list_sessions().expect("session list");
    let session = sessions.first().expect("a session exists");
    let messages = storage.get_messages(&session.id).expect("session messages");
    messages
        .iter()
        .filter(|m: &&Message| m.role == Role::Assistant)
        .flat_map(|m| m.parts.iter())
        .filter_map(|part| match part {
            MessagePart::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("")
}

#[tokio::test]
async fn test_empty_truncated_reply_is_retried_once_and_succeeds() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(64));
    let mut rx = event_bus.subscribe();
    let (processor, call_count, _captured, _dir_guard) = make_processor(
        event_bus.clone(),
        vec![
            ScriptedReply::EmptyTruncated,
            ScriptedReply::TextOnly("recovered after the cut"),
        ],
    )?;
    let processor = Arc::new(processor);

    let notices = run_turn(Arc::clone(&processor), &mut rx).await?;

    assert_eq!(
        call_count.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "an empty truncated reply must be retried exactly once"
    );
    assert!(
        notices
            .iter()
            .any(|n| n.contains("retrying the request once")),
        "the retry must be announced: {notices:?}"
    );
    assert!(
        assistant_text(&processor).contains("recovered after the cut"),
        "the retried reply must be the saved answer"
    );
    Ok(())
}

#[tokio::test]
async fn test_a_second_empty_truncated_reply_ends_the_turn() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(64));
    let mut rx = event_bus.subscribe();
    let (processor, call_count, _captured, _dir_guard) = make_processor(
        event_bus.clone(),
        vec![ScriptedReply::EmptyTruncated, ScriptedReply::EmptyTruncated],
    )?;
    let processor = Arc::new(processor);

    let notices = run_turn(Arc::clone(&processor), &mut rx).await?;

    assert_eq!(
        call_count.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "the retry is bounded to one extra request"
    );
    assert!(
        notices
            .iter()
            .any(|n| n.contains("ended the response without completing it")),
        "a cut that repeats must still be reported: {notices:?}"
    );
    Ok(())
}

#[tokio::test]
async fn test_the_empty_truncated_retry_is_sent_at_the_lowest_reasoning_effort() -> Result<()> {
    // The cut reply carried nothing because the reasoning pass spent the
    // output budget (`response.incomplete` / `max_output_tokens`), so resending
    // the identical request reproduces the cut. No Codex or GPT-6 model accepts
    // `reasoning.effort: "none"` (HTTP 400), so the retry asks for `low`: the
    // lowest level every supported reasoning model declares.
    let event_bus = Arc::new(EventBus::new(64));
    let mut rx = event_bus.subscribe();
    let (processor, _call_count, captured, _dir_guard) = make_processor(
        event_bus.clone(),
        vec![
            ScriptedReply::EmptyTruncated,
            ScriptedReply::TextOnly("answered without thinking"),
        ],
    )?;
    let processor = Arc::new(processor);

    run_turn_with_agent(Arc::clone(&processor), &mut rx, make_reasoning_agent()).await?;

    let sent = captured.lock().expect("captured lock").clone();
    assert_eq!(sent.len(), 2, "the turn must send the request twice");
    assert_eq!(
        sent[0].thinking.as_ref().map(|t| t.level),
        Some(ThinkingLevel::Medium),
        "the first request keeps the agent's thinking level"
    );
    assert_eq!(
        sent[1].thinking.as_ref().map(|t| t.level),
        Some(ThinkingLevel::Low),
        "the retry after an empty cut asks for the lowest reasoning effort"
    );
    Ok(())
}

#[tokio::test]
async fn test_an_empty_cut_with_no_retry_budget_is_not_announced_as_a_retry() -> Result<()> {
    // No retry budget: the "retrying the request once" notice must not be
    // published when no further request can be sent. The cut is still reported
    // as an incomplete reply.
    let event_bus = Arc::new(EventBus::new(64));
    let mut rx = event_bus.subscribe();
    let (mut processor, call_count, _captured, _dir_guard) =
        make_processor(event_bus.clone(), vec![ScriptedReply::EmptyTruncated])?;
    processor.stream_config.max_retries = 0;
    let processor = Arc::new(processor);

    let notices = run_turn(Arc::clone(&processor), &mut rx).await?;

    assert_eq!(
        call_count.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "no retry may be sent once the retry budget is spent"
    );
    assert!(
        !notices
            .iter()
            .any(|n| n.contains("retrying the request once")),
        "no retry notice when no retry is sent: {notices:?}"
    );
    assert!(
        notices
            .iter()
            .any(|n| n.contains("ended the response without completing it")),
        "the cut must still be reported: {notices:?}"
    );
    Ok(())
}

#[tokio::test]
async fn test_a_silent_eof_is_not_retried_with_reasoning_off() -> Result<()> {
    // The stream ended with no finish frame at all: the provider did not report
    // a cut, so codemason's own truncation reading must not arm the
    // reasoning-off retry (which is for a provider-reported `Length` cut).
    let event_bus = Arc::new(EventBus::new(64));
    let mut rx = event_bus.subscribe();
    let (processor, call_count, _captured, _dir_guard) =
        make_processor(event_bus.clone(), vec![ScriptedReply::SilentEof])?;
    let processor = Arc::new(processor);

    let notices = run_turn(Arc::clone(&processor), &mut rx).await?;

    assert_eq!(
        call_count.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "a silent end of stream must not be retried at the lowest reasoning effort"
    );
    assert!(
        !notices
            .iter()
            .any(|n| n.contains("retrying the request once")),
        "no reasoning-off retry is announced: {notices:?}"
    );
    Ok(())
}
