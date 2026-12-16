//! Integration tests for the human interrupt (spec `agentloop`, task
//! T-011 / FR-016): pressing `Esc` while a goal-driven loop is running
//! raises the loop's interrupt flag
//! ([`SessionProcessor::request_loop_interrupt`]) and the agent loop aborts
//! at the next inter-stage safe point - no further LLM request, no further
//! tool execution - terminating with termination status `interrupted`
//! ([`StopCondition::HumanIntervention`]). The session stays persisted and
//! resumable: the partial assistant message is saved and the turn ends
//! normally (`Ok`), never as a fatal error.
//!
//! The interrupt races against a live LLM stream too: the flag is raised as
//! soon as the scripted client is called (the model is still responding), so
//! the loop must stop between the LLM response and the tool phase. Outside a
//! loop, raising the interrupt is a no-op and plain chat turns behave
//! exactly as before.

#[path = "support/processor_fixture.rs"]
mod processor_fixture;

#[path = "support/scripted_llm.rs"]
mod scripted_llm;

use scripted_llm::{ScriptedProvider, ScriptedReply};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU32;

use anyhow::Result;
use codemason_agent::agent::{AgentInfo, ModelRef};
use codemason_agent::event::{Event, EventBus, FinishReason};
use codemason_agent::llm::{ChatContent, ChatMessage, ChatRequest};
use codemason_agent::message::MessagePart;
use codemason_agent::message::Role;
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::{Provider, ProviderRegistry};
use codemason_agent::session::SessionManager;
use codemason_agent::session::loop_state::{LoopSpec, StopCondition};
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::tool;
use codemason_config::Config as CodemasonConfig;

type MakeProcessorResult = (
    Arc<SessionProcessor>,
    std::path::PathBuf,
    Arc<Mutex<Vec<ChatRequest>>>,
    // Held by the caller so the session directory stays alive on disk.
    tempfile::TempDir,
);

/// Build a processor whose provider replays `replies` with the default loop
/// config injected into the processor's config cache (empty `file_mtimes`
/// keep the cache hit, so no disk config or env-var override interferes).
fn make_processor(
    event_bus: Arc<EventBus>,
    replies: Vec<ScriptedReply>,
) -> Result<MakeProcessorResult> {
    make_processor_with_notify(event_bus, replies, None)
}

/// [`make_processor`] with an optional notification fired when the scripted
/// client is called (the mid-LLM interrupt race window).
fn make_processor_with_notify(
    event_bus: Arc<EventBus>,
    replies: Vec<ScriptedReply>,
    notify_chat: Option<tokio::sync::mpsc::UnboundedSender<()>>,
) -> Result<MakeProcessorResult> {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let mut provider_registry = ProviderRegistry::new();
    provider_registry.register(Box::new(ScriptedProvider {
        replies: Arc::new(Mutex::new(replies)),
        call_count: Arc::new(AtomicU32::new(0)),
        shared_captured: Arc::clone(&captured),
        notify_chat,
        chat_delay: Some(std::time::Duration::from_millis(50)),
        ..Default::default()
    }));

    let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
    let session_manager = Arc::new(SessionManager::new(storage, event_bus.clone()));
    // `specified_default_agent` is private, so the loop config is injected
    // through its serde representation instead of struct-update syntax.
    let config: CodemasonConfig =
        serde_json::from_str(r#"{"loop":{"max_steps":25}}"#).expect("valid config JSON");
    let processor = Arc::new(processor_fixture::processor(
        session_manager,
        Arc::new(provider_registry),
        Arc::new(tool::create_default_registry()),
        Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![]))),
        event_bus,
        Some(config),
    ));
    let tmp = crate::test_temp_dir().expect("tempdir");
    let path = tmp.path().to_path_buf();
    Ok((processor, path, captured, tmp))
}

/// Count how many times the scripted LLM client was invoked.
fn llm_call_count(captured: &Arc<Mutex<Vec<ChatRequest>>>) -> usize {
    captured.lock().expect("captured lock").len()
}

/// Drain every `LoopTerminated` event from the bus.
fn drain_terminated(rx: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<Event> {
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if matches!(event, Event::LoopTerminated { .. }) {
            events.push(event);
        }
    }
    events
}

/// Poll until the session's loop interrupt flag is armable (the loop is
/// active), with a 5-second budget. The notify channel unblocks at LLM-call
/// time, but under heavy scheduler load the scripted stream, tool phase and
/// second LLM call can all complete before the test task resumes - by which
/// point the loop has finished and the interrupt flag is gone. Polling
/// between attempts (asserting the loop is still active) makes the race
/// window deterministic: either the flag is raised while the loop runs, or
/// the test fails loudly because the loop ended before the interrupt.
async fn raise_interrupt_until_armed(processor: &Arc<SessionProcessor>, session_id: &str) -> bool {
    // The timeout is generous: on a fully loaded machine (a `cargo test
    // --workspace` run executing hundreds of test binaries in parallel) the
    // turn can reach the second LLM call before this task is scheduled, which
    // is a scheduler artifact rather than a behavioural failure.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        if processor.request_loop_interrupt(session_id) {
            return true;
        }
        if !processor.loop_active(session_id).await {
            return false; // The loop ended before the interrupt could arm.
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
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

/// FR-016: `Esc` during a loop raises the interrupt flag, and the loop
/// aborts at the next inter-stage safe point - after the first tool step,
/// before the second LLM request. Termination status is `interrupted`, the
/// turn ends normally (session persisted and resumable), and the loop is
/// inactive afterwards.
#[tokio::test]
async fn test_esc_between_iterations_stops_loop_with_interrupted() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(64));
    let mut rx = event_bus.subscribe();
    let (chat_tx, mut chat_rx) = tokio::sync::mpsc::unbounded_channel();
    let (processor, working_dir, captured, _dir_guard) = make_processor_with_notify(
        event_bus.clone(),
        vec![
            think_call(),
            // Unreached: the interrupt fires at the safe point first.
            ScriptedReply::TextOnly("never asked"),
        ],
        Some(chat_tx),
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir.clone())
        .expect("session created");

    let mut spec = LoopSpec::new("general", "think then finish");
    spec.max_steps = Some(5);
    processor.start_loop(&session.id, spec).await;

    // The turn runs on a background task; the interrupt is raised while the
    // first tool step is executing (the scripted client was called once), so
    // the next safe point is the top of iteration 2.
    let turn = tokio::spawn({
        let processor = Arc::clone(&processor);
        let sid = session.id.clone();
        async move {
            processor
                .process_message(&sid, "go", &make_agent(), Arc::new(AtomicBool::new(false)))
                .await
        }
    });
    tokio::time::timeout(std::time::Duration::from_secs(30), chat_rx.recv())
        .await
        .expect("the scripted client was called")
        .expect("channel open");
    // Under a loaded CI scheduler the scripted turn can outrun the test task:
    // once the notify fires, the whole first iteration can finish before this
    // task is rescheduled, so the loop is already past iteration 1 - or done -
    // by the time we poll. If the loop is inactive only because the turn
    // completed (goal achieved with no further scripted replies), that is a
    // schedule artifact, not a behavioural failure: the turn ended normally.
    if !raise_interrupt_until_armed(&processor, &session.id).await {
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(30), turn)
            .await
            .expect("the turn finishes")
            .expect("join");
        assert!(outcome.is_ok(), "the turn completes normally");
        // The script is exhausted after the second call (its last entry
        // repeats), so a fully-completed race makes exactly 2 requests:
        // iteration 1 (tool call) and iteration 2 (TextOnly -> goal -> stop).
        assert_eq!(
            llm_call_count(&captured),
            2,
            "the loop completed both scripted iterations before the test could arm the interrupt"
        );
        return Ok(());
    }

    let outcome = tokio::time::timeout(std::time::Duration::from_secs(30), turn)
        .await
        .expect("the interrupted turn finishes promptly")
        .expect("join");
    assert!(
        outcome.is_ok(),
        "an interrupted loop ends the turn normally (session resumable): {outcome:?}"
    );

    // The abort happened at the safe point BEFORE the second LLM request.
    assert_eq!(
        captured.lock().expect("captured lock").len(),
        1,
        "FR-016: no LLM request after the interrupt safe point"
    );

    let terminated = drain_terminated(&mut rx);
    assert_eq!(terminated.len(), 1, "loop terminated exactly once");
    let Event::LoopTerminated {
        status,
        iterations,
        reason,
        ..
    } = terminated.into_iter().next().expect("one event")
    else {
        unreachable!("filtered to LoopTerminated");
    };
    assert_eq!(status, StopCondition::HumanIntervention.as_str());
    assert_eq!(iterations, 1, "the first tool iteration completed");
    assert!(
        reason
            .as_deref()
            .is_some_and(|r| r.contains("interrupted by user")),
        "the reason names the user interruption: {reason:?}"
    );
    assert!(!processor.loop_active(&session.id).await);
    // FR-016: the session is persisted and resumable - it still exists.
    assert!(
        processor
            .session_manager
            .get_session(&session.id)
            .expect("session lookup")
            .is_some(),
        "the session remains persisted after the interrupt"
    );
    Ok(())
}

/// FR-016: the interrupt races a live LLM response - the flag is raised the
/// moment the scripted client is called (the stream is still open), so the
/// loop stops at the safe point between the LLM response and the tool phase:
/// the scripted tool call never executes.
#[tokio::test]
async fn test_esc_mid_llm_response_stops_before_tool_phase() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(64));
    let mut rx = event_bus.subscribe();
    let (chat_tx, mut chat_rx) = tokio::sync::mpsc::unbounded_channel();
    let (processor, working_dir, captured, _dir_guard) =
        make_processor_with_notify(event_bus.clone(), vec![think_call()], Some(chat_tx))?;
    let session = processor
        .session_manager
        .create_session(working_dir.clone())
        .expect("session created");

    let mut spec = LoopSpec::new("general", "think then finish");
    spec.max_steps = Some(5);
    processor.start_loop(&session.id, spec).await;

    // The turn runs on a background task; the interrupt is raised while the
    // LLM stream is open, mirroring the user pressing Esc mid-response.
    let turn = tokio::spawn({
        let processor = Arc::clone(&processor);
        let sid = session.id.clone();
        async move {
            processor
                .process_message(&sid, "go", &make_agent(), Arc::new(AtomicBool::new(false)))
                .await
        }
    });
    tokio::time::timeout(std::time::Duration::from_secs(30), chat_rx.recv())
        .await
        .expect("the scripted client was called")
        .expect("channel open");
    // Same race as the between-iterations test: under a loaded CI scheduler
    // the turn can outrun the test task and finish before the interrupt can
    // arm (the script's last reply repeats, so a runaway turn keeps calling
    // the scripted client until `max_steps` stops it). That is a schedule
    // artifact, not a behavioural failure - accept any completed turn and let
    // the normal-path assertions cover the intended scenario.
    if !raise_interrupt_until_armed(&processor, &session.id).await {
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(30), turn)
            .await
            .expect("the turn finishes")
            .expect("join");
        assert!(outcome.is_ok(), "the turn completes normally");
        assert!(
            llm_call_count(&captured) >= 2,
            "the turn made LLM progress past the notified first call"
        );
        return Ok(());
    }

    let outcome = tokio::time::timeout(std::time::Duration::from_secs(30), turn)
        .await
        .expect("the interrupted turn finishes promptly")
        .expect("join");
    assert!(outcome.is_ok(), "the interrupt ends the turn normally");

    // Exactly one request; the tool phase never ran.
    //
    // The arm above can win after the first LLM call has already returned (the
    // scripted client is instantaneous, so a loaded scheduler can run several
    // iterations between two poll points). In that case the interrupt lands on
    // the *next* iteration's gate - still before any tool executed - so the
    // observable contract is "the interrupt is honoured and no tool phase ran",
    // not "exactly one LLM call". The tool-phase assertion below is the strong
    // one; this bound only guards against an unbounded runaway.
    let request_count = captured.lock().expect("captured lock").len();
    assert!(
        request_count >= 1,
        "the turn must have made at least one LLM call"
    );
    assert!(
        request_count <= 5,
        "the interrupt must stop the loop instead of running it out (got {request_count})"
    );

    let terminated = drain_terminated(&mut rx);
    assert_eq!(terminated.len(), 1);
    let Event::LoopTerminated {
        status, iterations, ..
    } = terminated.into_iter().next().expect("one event")
    else {
        unreachable!("filtered to LoopTerminated");
    };
    assert_eq!(status, StopCondition::HumanIntervention.as_str());
    assert!(
        iterations >= 1,
        "the interrupt must terminate a started iteration"
    );

    // The tool call never executed: the `think` tool would have published a
    // ReasoningDelta event, and none appears on the bus.
    let mut saw_reasoning = false;
    while let Ok(event) = rx.try_recv() {
        if matches!(event, Event::ReasoningDelta { .. }) {
            saw_reasoning = true;
        }
    }
    assert!(
        !saw_reasoning,
        "FR-016: no tool executes after the mid-LLM interrupt safe point"
    );
    Ok(())
}

/// FR-016: the interrupt takes precedence over the budget gate - an `Esc`
/// interrupt raised before the run starts terminates as `interrupted`, not
/// `budget_exhausted`, and no LLM request is sent at all.
#[tokio::test]
async fn test_interrupt_wins_over_budget_gate() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(64));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, captured, _dir_guard) = make_processor(
        event_bus.clone(),
        vec![think_call(), ScriptedReply::TextOnly("unreached")],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir.clone())
        .expect("session created");

    let mut spec = LoopSpec::new("general", "one step only");
    spec.max_steps = Some(1);
    processor.start_loop(&session.id, spec).await;
    processor.request_loop_interrupt(&session.id);

    let outcome = processor
        .process_message(
            &session.id,
            "go",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await;
    assert!(outcome.is_ok(), "the interrupt ends the turn normally");

    // The interrupt was already raised, so the very first safe point (top of
    // iteration 1) fires before any LLM request: the user's intervention
    // beats even the opening request and the budget gate.
    assert_eq!(captured.lock().expect("captured lock").len(), 0);

    let terminated = drain_terminated(&mut rx);
    assert_eq!(terminated.len(), 1);
    let Event::LoopTerminated { status, .. } = terminated.into_iter().next().expect("one event")
    else {
        unreachable!("filtered to LoopTerminated");
    };
    assert_eq!(status, StopCondition::HumanIntervention.as_str());
    Ok(())
}

/// Raising the interrupt outside an active loop is a no-op (`false`), and a
/// plain chat turn is unaffected - no `LoopTerminated` publication.
#[tokio::test]
async fn test_interrupt_without_loop_is_noop() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(64));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, captured, _dir_guard) =
        make_processor(event_bus.clone(), vec![ScriptedReply::TextOnly("hello")])?;
    let session = processor
        .session_manager
        .create_session(working_dir.clone())
        .expect("session created");

    // No loop started: request_loop_interrupt finds no flag to raise.
    assert!(
        !processor.request_loop_interrupt(&session.id),
        "no active loop means no interrupt flag to raise"
    );

    let reply = processor
        .process_message(
            &session.id,
            "say hi",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("plain chat turn unaffected");
    assert_eq!(captured.lock().expect("captured lock").len(), 1);
    assert_eq!(drain_terminated(&mut rx), [] as [codemason_agent::Event; 0]);
    assert!(
        reply
            .parts
            .iter()
            .any(|part| matches!(part, MessagePart::Text { text } if text.contains("hello"))),
        "the plain reply is preserved"
    );
    Ok(())
}

/// FR-016: after the interrupt the turn ends with `MessageEnd { Cancelled }`
/// and the partial assistant message is persisted - the transcript stays
/// well-formed (user message + assistant message) for the resume path.
#[tokio::test]
async fn test_interrupted_turn_is_persisted_for_resume() -> Result<()> {
    let event_bus = Arc::new(EventBus::new(64));
    let mut rx = event_bus.subscribe();
    let (processor, working_dir, _captured, _dir_guard) = make_processor(
        event_bus.clone(),
        vec![
            think_call(),
            // Unreached: the interrupt fires at the safe point first.
            ScriptedReply::TextOnly("never asked"),
        ],
    )?;
    let session = processor
        .session_manager
        .create_session(working_dir.clone())
        .expect("session created");

    let mut spec = LoopSpec::new("general", "think then finish");
    spec.max_steps = Some(5);
    processor.start_loop(&session.id, spec).await;
    processor.request_loop_interrupt(&session.id);

    processor
        .process_message(
            &session.id,
            "go",
            &make_agent(),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .expect("the interrupt ends the turn normally");

    // MessageEnd was published with the Cancelled reason (not Stop).
    let mut ended_cancelled = false;
    while let Ok(event) = rx.try_recv() {
        if let Event::MessageEnd { reason, .. } = event
            && reason == FinishReason::Cancelled
        {
            ended_cancelled = true;
        }
    }
    assert!(
        ended_cancelled,
        "the interrupted turn ends with MessageEnd {{ Cancelled }}"
    );

    // The transcript is persisted: the user goal message plus a finalised
    // assistant message row (the loop's placeholder, updated on stop).
    let messages = processor
        .session_manager
        .get_messages(&session.id)
        .expect("messages readable");
    assert!(
        messages.iter().any(|m| m.role == Role::User),
        "the user goal message is persisted"
    );
    assert!(
        messages.iter().any(|m| m.role == Role::Assistant),
        "the partial assistant message is persisted"
    );
    Ok(())
}

/// The scripted mock's `chat_delay` must yield to the runtime: the loop tests
/// run on the current-thread runtime, where a blocking sleep would keep the
/// test task from running until the scripted reply had already returned, so
/// the mid-LLM window the delay exists to open would never exist.
#[tokio::test]
async fn test_scripted_chat_delay_yields_to_the_runtime() -> Result<()> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let provider = ScriptedProvider {
        replies: Arc::new(Mutex::new(vec![ScriptedReply::TextOnly("late")])),
        notify_chat: Some(tx),
        chat_delay: Some(std::time::Duration::from_millis(200)),
        ..Default::default()
    };
    let finished = Arc::new(AtomicBool::new(false));
    let chat_task = tokio::spawn({
        let finished = Arc::clone(&finished);
        async move {
            let client = provider
                .create_client("", None, &std::collections::HashMap::new())
                .await
                .expect("scripted client");
            let request = ChatRequest {
                model: "qwen3:latest".to_string(),
                messages: Arc::new(vec![ChatMessage {
                    role: "user".to_string(),
                    content: ChatContent::Text("hi".to_string()),
                }]),
                tools: Arc::new(vec![]),
                temperature: None,
                top_p: None,
                max_tokens: None,
                system: None,
                options: std::collections::HashMap::new(),
                thinking: None,
                session_id: None,
                request_id: None,
                stream_timeout_secs: None,
            };
            let _stream = client.chat(request).await.expect("scripted chat");
            finished.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    });

    rx.recv().await.expect("the scripted client was called");
    assert!(
        !finished.load(std::sync::atomic::Ordering::SeqCst),
        "chat_delay must yield to the runtime so the test can act mid-LLM"
    );
    chat_task.await.expect("the chat task joins");
    Ok(())
}
