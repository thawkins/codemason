//! A reply that was cut off is not a finished one, and a turn does not go on
//! when the context window of the model has no room left.
//!
//! The turns run through a real processor against a scripted model.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use codemason_agent::agent::{AgentInfo, ModelRef};
use codemason_agent::event::{Event, EventBus, FinishReason};
use codemason_agent::llm::ChatRequest;
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::ProviderRegistry;
use codemason_agent::session::SessionManager;
use codemason_agent::session::loop_state::LoopSpec;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::skill::invoke::{SkillInvocation, invoke_forked_skill};
use codemason_agent::storage::Storage;
use codemason_agent::task::{AgentManager, ReportStatus};
use codemason_agent::team::{MemberStatus, TeamManager, TeamStore};
use codemason_agent::tool::{ToolContext, create_default_registry};
use codemason_types::message::Message;
use tokio::sync::broadcast::Receiver;

#[path = "support/processor_fixture.rs"]
mod processor_fixture;
#[path = "support/scripted_llm.rs"]
mod scripted_llm;
use scripted_llm::{ScriptedProvider, ScriptedReply};

const MODEL: &str = "ollama/qwen3:latest";
const FULL: FinishReason = FinishReason::ContextWindow;

/// A processor on a scripted model, and one session of it.
struct Rig {
    processor: Arc<SessionProcessor>,
    calls: Arc<AtomicU32>,
    requests: Arc<std::sync::Mutex<Vec<ChatRequest>>>,
    events: Receiver<Event>,
    session: String,
    dir: tempfile::TempDir,
}

impl Rig {
    fn new(replies: Vec<ScriptedReply>) -> Self {
        // High enough that only a full window compacts the history.
        Self::with_threshold(replies, 0.9)
    }

    fn with_threshold(replies: Vec<ScriptedReply>, threshold: f64) -> Self {
        let compaction = serde_json::json!({ "compaction": { "threshold": threshold } });
        Self::with_config(replies, compaction)
    }

    fn with_config(replies: Vec<ScriptedReply>, config: serde_json::Value) -> Self {
        let bus = Arc::new(EventBus::new(4096));
        let calls = Arc::new(AtomicU32::new(0));
        let requests = Arc::default();
        let mut providers = ProviderRegistry::new();
        providers.register(Box::new(ScriptedProvider {
            replies: Arc::new(std::sync::Mutex::new(replies)),
            call_count: Arc::clone(&calls),
            shared_captured: Arc::clone(&requests),
            reports_size: true,
            ..Default::default()
        }));
        let storage = Arc::new(Storage::open_in_memory().expect("storage"));
        let mut processor = processor_fixture::processor(
            Arc::new(SessionManager::new(storage, Arc::clone(&bus))),
            Arc::new(providers),
            Arc::new(create_default_registry()),
            Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![]))),
            Arc::clone(&bus),
            Some(serde_json::from_value(config).expect("config")),
        );
        processor.stream_config.retry_backoff_secs = 0;
        let dir = crate::test_temp_dir().expect("tempdir");
        let sessions = &processor.session_manager;
        let session = sessions.create_session(dir.path().to_path_buf());
        Self {
            session: session.expect("session").id.clone(),
            processor: Arc::new(processor),
            calls,
            requests,
            events: bus.subscribe(),
            dir,
        }
    }

    /// Gives the session a history that a summary makes shorter.
    fn with_history(self) -> Self {
        self.converse();
        self
    }

    /// Adds about 21,000 tokens of conversation.
    fn converse(&self) {
        let storage = self.processor.session_manager.storage();
        for turn in 0..6 {
            let text = format!("turn {turn}: {}", "some earlier words ".repeat(400));
            for message in [
                Message::user_text(&self.session, &text),
                Message::assistant_text(&self.session, &text),
            ] {
                storage.create_message(&message).expect("seed");
            }
        }
    }

    /// Runs one turn of a primary agent and returns its reply.
    async fn turn(&self) -> String {
        let mut agent = AgentInfo::new("general", "General");
        agent.model = Some(model());
        let cancel = Arc::new(AtomicBool::new(false));
        let turn = self
            .processor
            .process_message(&self.session, "go", &agent, cancel);
        let turn = tokio::time::timeout(Duration::from_secs(60), turn).await;
        turn.expect("the turn ends")
            .expect("no error")
            .text_content()
    }

    fn calls(&self) -> u32 {
        self.calls.load(Ordering::SeqCst)
    }

    fn events(&mut self) -> Vec<Event> {
        std::iter::from_fn(|| self.events.try_recv().ok()).collect()
    }

    /// Runs one turn of a loop, and returns the status and the reason of its end.
    async fn looped(&mut self, verify: Option<&str>) -> (String, Option<String>) {
        let mut spec = LoopSpec::new("general", "make it work");
        spec.judge = Some(false);
        spec.verify_cmd = verify.map(String::from);
        self.processor.start_loop(&self.session, spec).await;
        self.turn().await;
        assert!(!self.processor.loop_active(&self.session).await);
        let mut ends = self.events().into_iter().filter_map(|event| match event {
            Event::LoopTerminated { status, reason, .. } => Some((status, reason)),
            _ => None,
        });
        let end = ends.next().expect("the loop ends");
        assert_eq!(ends.next(), None, "it ends once");
        end
    }

    fn manager(&self) -> Arc<AgentManager> {
        let bus = Arc::clone(&self.processor.event_bus);
        let manager = AgentManager::new(bus, Arc::clone(&self.processor), 4, 300);
        let manager = Arc::new(manager);
        let set = self.processor.agent_manager.set(Arc::clone(&manager));
        assert!(set.is_ok());
        manager
    }

    fn tool_context(&self) -> ToolContext {
        ToolContext {
            session_id: self.session.clone(),
            working_dir: self.dir.path().to_path_buf(),
            event_bus: Arc::clone(&self.processor.event_bus),
            storage: None,
            agent_manager: Some(self.manager()),
            active_model: None,
            provider_registry: None,
            team_context: None,
            team_manager: None,
            code_index: None,
            bg_service: None,
            spec_manager: None,
            active_spec_id: None,
            config: None,
            allowed_roots: Vec::new(),
            cached_team_dir: Arc::default(),
            agent_role: codemason_agent::agent::AgentRole::Standard,
            user_input_pending: None,
            permission_checker: None,
            tool_registry: ToolContext::default_tool_registry(),
            read_timestamps: Arc::default(),
            canonical_cache: Arc::new(codemason_tools_core::CanonicalPathCache::new()),
        }
    }
}

fn model() -> ModelRef {
    ModelRef {
        provider_id: "ollama".to_string(),
        model_id: "qwen3:latest".to_string(),
    }
}

fn think() -> ScriptedReply {
    ScriptedReply::ToolCallNamed {
        name: "think",
        args: r#"{"thought":"first"}"#.to_string(),
    }
}

fn notices(events: &[Event]) -> Vec<&str> {
    let notices = events.iter().filter_map(|event| match event {
        Event::AgentNotice { message, .. } => Some(message.as_str()),
        _ => None,
    });
    notices.collect()
}

/// Asserts that the turn ended as cut off, and that the user is told why.
fn assert_says_full(events: &[Event]) {
    let end = events.iter().find_map(|event| match event {
        Event::MessageEnd { reason, .. } => Some(reason.clone()),
        _ => None,
    });
    assert_eq!(end, Some(FULL));
    let notices = notices(events);
    let said = notices
        .iter()
        .filter(|n| n.contains("context window is full"));
    assert_eq!(said.count(), 1, "{notices:?}");
    let wrong = notices.iter().find(|n| n.contains("Type \"continue\""));
    assert_eq!(wrong, None, "there is no room to continue");
}

// ---------------------------------------------------------------------------
// The turn
// ---------------------------------------------------------------------------

/// The window is full however often the model is asked: the turn makes room
/// once, asks once more, and stops.
#[tokio::test]
async fn a_window_that_stays_full_ends_the_turn_after_one_compaction() {
    let mut rig = Rig::new(vec![
        think(),
        ScriptedReply::Ends("First part.", FULL),
        ScriptedReply::TextOnly("a summary"),
        ScriptedReply::Ends("Second part.", FULL),
    ])
    .with_history();

    let reply = rig.turn().await;

    assert_eq!(rig.calls(), 4, "the tool, the cut, the summary, the cut");
    assert!(reply.contains("First part."), "{reply}");
    assert!(reply.contains("Second part."), "{reply}");
    assert_says_full(&rig.events());
    let requests = rig.requests.lock().expect("requests");
    let sent = |at: usize| format!("{:?}", requests[at].messages);
    assert!(sent(1).contains("some earlier words"));
    assert!(sent(3).contains("a summary"), "{}", sent(3));
    assert!(sent(3).len() < sent(1).len(), "it asks with a shorter one");
}

#[tokio::test]
async fn a_turn_goes_on_after_room_was_made() {
    let mut rig = Rig::new(vec![
        think(),
        ScriptedReply::Ends("First part.", FULL),
        ScriptedReply::TextOnly("a summary"),
        ScriptedReply::TextOnly("Done."),
    ])
    .with_history();

    let reply = rig.turn().await;

    assert!(reply.ends_with("Done."), "{reply}");
    let events = rig.events();
    let end =
        |e: &Event| matches!(e, Event::MessageEnd { reason, .. } if *reason == FinishReason::Stop);
    assert!(events.iter().any(end));
    let notices = notices(&events);
    let full = notices.iter().find(|n| n.contains("may be incomplete"));
    assert_eq!(full, None, "{notices:?}");
}

/// A summary that is as long as what it replaces makes no room.
#[tokio::test]
async fn a_turn_stops_when_no_room_can_be_made() {
    let long: &'static str = Box::leak("a very long summary ".repeat(500).into_boxed_str());
    let mut rig = Rig::new(vec![
        think(),
        ScriptedReply::Ends("First part.", FULL),
        ScriptedReply::TextOnly(long),
        ScriptedReply::TextOnly("never asked"),
    ]);

    let reply = rig.turn().await;

    assert_eq!(rig.calls(), 3, "the tool, the cut, the summary");
    assert_eq!(reply, "First part.");
    assert_says_full(&rig.events());
}

/// The first reply of a turn is not asked for again, not even an empty one.
#[tokio::test]
async fn a_first_reply_in_a_full_window_ends_the_turn() {
    for text in ["Part.", ""] {
        let mut rig = Rig::new(vec![ScriptedReply::Ends(text, FULL)]).with_history();
        assert_eq!(rig.turn().await, text);
        assert_eq!(rig.calls(), 1, "{text:?}");
        assert_says_full(&rig.events());
    }
}

/// A model that calls a tool each time the window is full does not go on
/// until the limit of steps.
#[tokio::test]
async fn tool_calls_in_a_full_window_end_after_one_compaction() {
    let mut rig = Rig::new(vec![
        ScriptedReply::ToolCallEnds(FULL),
        ScriptedReply::TextOnly("a summary"),
        ScriptedReply::ToolCallEnds(FULL),
    ])
    .with_history();

    let (status, reason) = rig.looped(None).await;

    assert_eq!(rig.calls(), 3, "the call, the summary, the call");
    assert_eq!(status, "error");
    let reason = reason.expect("a reason");
    assert!(reason.contains("context window is full"), "{reason}");
}

/// A stream can stop right after a tool call, with no word on why. The end of the
/// reply before it says nothing about this one.
#[tokio::test]
async fn a_full_window_does_not_end_the_turn_at_a_later_reply() {
    let rig = Rig::new(vec![
        ScriptedReply::ToolCallEnds(FULL),
        ScriptedReply::TextOnly("a summary"),
        ScriptedReply::ToolCallSilent,
        ScriptedReply::TextOnly("Done."),
    ])
    .with_history();

    assert_eq!(rig.turn().await, "Done.");
    assert_eq!(
        rig.calls(),
        4,
        "the call, the summary, the call, the answer"
    );
}

/// A Stop hook that returns findings sends them to the model only while there is
/// room for them.
#[tokio::test]
async fn a_stop_hook_does_not_go_on_in_a_full_window() {
    let config = serde_json::json!({
        "compaction": { "threshold": 0.9 },
        "hooks": [{
            "trigger": "on_session_end",
            "command": r#"printf '{"hookSpecificOutput":{"additionalContext":"please fix it"}}'"#
        }]
    });
    let replies = vec![
        ScriptedReply::Ends("Part.", FULL),
        ScriptedReply::TextOnly("a summary"),
        ScriptedReply::Ends("Part.", FULL),
    ];
    let mut rig = Rig::with_config(replies, config).with_history();
    rig.turn().await;
    assert_eq!(rig.calls(), 3, "the cut, the summary, the cut");
    assert_says_full(&rig.events());
}

// ---------------------------------------------------------------------------
// The summary
// ---------------------------------------------------------------------------

const CUTS: [FinishReason; 4] = [
    FinishReason::Length,
    FinishReason::ContextWindow,
    FinishReason::Truncation,
    FinishReason::ContentFilter,
];

/// The replies of a compaction whose summary ends with `cut` each time. One that
/// reached its own length is asked for twice.
fn cut_summary(cut: &FinishReason) -> Vec<ScriptedReply> {
    (0..summary_calls(cut))
        .map(|_| ScriptedReply::Ends("half a summ", cut.clone()))
        .collect()
}

fn summary_calls(cut: &FinishReason) -> u32 {
    if *cut == FinishReason::Length { 2 } else { 1 }
}

fn failed_compressions(events: &[Event]) -> Vec<&str> {
    let mut said = notices(events);
    said.retain(|n| n.contains("Context compression failed"));
    said
}

/// A part of a summary would replace the history for good. The turn goes on
/// with the whole history, says so once, and does not try again at each step or turn until the
/// conversation has grown.
#[tokio::test]
async fn a_summary_that_was_cut_off_does_not_replace_the_history() {
    for cut in CUTS {
        let asked = summary_calls(&cut);
        let mut replies = cut_summary(&cut);
        replies.extend([
            think(),
            think(),
            ScriptedReply::TextOnly("Done."),
            ScriptedReply::TextOnly("Done again."),
            ScriptedReply::TextOnly("a whole summary"),
            ScriptedReply::TextOnly("Done at last."),
        ]);
        let mut rig = Rig::with_threshold(
            replies,
            // Over the system prompt and the tools, and under them with the history.
            0.5,
        )
        .with_history();

        assert_eq!(rig.turn().await, "Done.", "{cut}");
        assert_eq!(
            rig.calls(),
            asked + 3,
            "{cut}: the summary, two tools, the answer"
        );
        {
            let requests = rig.requests.lock().expect("requests");
            for request in &requests[asked as usize..] {
                let sent = format!("{:?}", request.messages);
                assert!(sent.contains("turn 0: some earlier words"), "{cut}");
                assert!(!sent.contains("half a summ"), "{cut}");
            }
        }
        let events = rig.events();
        let failed = failed_compressions(&events);
        assert_eq!(failed.len(), 1, "{cut}: {failed:?}");
        assert!(failed[0].contains("cut off"), "{failed:?}");
        assert_eq!(
            failed[0].contains("compaction.summary_tokens"),
            cut == FinishReason::Length,
            "only a longer summary may be a remedy: {failed:?}"
        );
        let compressed = |e: &Event| {
            matches!(
                e,
                Event::CompressionFinished {
                    did_compress: true,
                    ..
                }
            )
        };
        assert!(!events.iter().any(compressed), "{cut}");

        // Another try would end the same way, so the next one waits for growth.
        assert_eq!(rig.turn().await, "Done again.", "{cut}");
        assert_eq!(rig.calls(), asked + 4, "{cut}: only the answer");
        assert_eq!(failed_compressions(&rig.events()), Vec::<&str>::new());

        rig.converse();
        rig.converse();
        assert_eq!(rig.turn().await, "Done at last.", "{cut}");
        assert_eq!(rig.calls(), asked + 6, "{cut}: the summary and the answer");
        let events = rig.events();
        assert!(events.iter().any(compressed), "{cut}");
        assert_eq!(failed_compressions(&events), Vec::<&str>::new(), "{cut}");
    }
}

/// A model that writes more than `compaction.summary_tokens` gets four times
/// the room before the compaction fails.
#[tokio::test]
async fn a_summary_that_was_too_long_is_asked_for_once_more() {
    let mut rig = Rig::with_threshold(
        vec![
            ScriptedReply::Ends("half a summ", FinishReason::Length),
            ScriptedReply::TextOnly("a long summary"),
            ScriptedReply::TextOnly("Done."),
        ],
        0.5,
    )
    .with_history();

    assert_eq!(rig.turn().await, "Done.");

    assert_eq!(rig.calls(), 3, "two summaries and the answer");
    assert_eq!(failed_compressions(&rig.events()), Vec::<&str>::new());
    let requests = rig.requests.lock().expect("requests");
    let limits: Vec<_> = requests[..2].iter().map(|r| r.max_tokens).collect();
    assert_eq!(limits, [Some(1_500), Some(6_000)]);
    let sent = format!("{:?}", requests[2].messages);
    assert!(sent.contains("a long summary"), "{sent}");
    assert!(!sent.contains("half a summ"), "{sent}");
}

#[tokio::test]
async fn a_compaction_by_hand_with_a_cut_off_summary_fails() {
    for cut in CUTS {
        let rig = Rig::new(cut_summary(&cut)).with_history();
        let storage = rig.processor.session_manager.storage();
        let before = storage.get_messages(&rig.session).expect("messages");
        let error = rig
            .processor
            .compact_session(&rig.session, &model(), "manual", &AtomicBool::new(false))
            .await
            .expect_err("a part of a summary is not one");
        assert!(error.to_string().contains("cut off"), "{error}");
        assert_eq!(rig.calls(), summary_calls(&cut), "{cut}");
        let after = storage.get_messages(&rig.session).expect("messages");
        let ids = |list: &[Message]| list.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&after), ids(&before), "{cut}");
    }
}

/// The room that a full window needs is not made with a part of a summary.
#[tokio::test]
async fn a_full_window_with_a_cut_off_summary_ends_the_turn() {
    let mut rig = Rig::new(vec![
        think(),
        ScriptedReply::Ends("First part.", FULL),
        ScriptedReply::Ends("half a summ", FinishReason::Length),
        ScriptedReply::Ends("half a summ", FinishReason::Length),
        ScriptedReply::TextOnly("never asked"),
    ])
    .with_history();

    assert_eq!(rig.turn().await, "First part.");

    assert_eq!(rig.calls(), 4, "the tool, the cut, two summaries");
    let events = rig.events();
    assert_eq!(failed_compressions(&events).len(), 1);
    assert_says_full(&events);
}

// ---------------------------------------------------------------------------
// The loop
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_loop_whose_reply_was_cut_off_is_not_completed() {
    for (ends, expected) in [
        (FinishReason::Length, "error"),
        (FinishReason::ContentFilter, "error"),
        (FinishReason::Truncation, "error"),
        (FULL, "error"),
        (FinishReason::Stop, "completed"),
    ] {
        let mut rig = Rig::new(vec![ScriptedReply::Ends("Part.", ends.clone())]);
        let (status, reason) = rig.looped(None).await;
        assert_eq!(status, expected, "{ends}");
        assert_eq!(reason.is_some(), expected == "error", "{ends}: {reason:?}");
    }
}

/// The command decides, and it does not go by the reply.
#[tokio::test]
async fn a_loop_whose_check_passes_is_completed_after_a_cut_off_reply() {
    let mut rig = Rig::new(vec![ScriptedReply::Ends("Part.", FULL)]);
    let (status, _) = rig.looped(Some("true")).await;
    assert_eq!(status, "completed");
}

#[tokio::test]
async fn a_loop_whose_check_fails_stops_when_the_window_is_full() {
    let mut rig = Rig::new(vec![
        ScriptedReply::Ends("Part.", FULL),
        ScriptedReply::TextOnly("a summary"),
        ScriptedReply::Ends("Part.", FULL),
    ])
    .with_history();
    let (status, reason) = rig.looped(Some("false")).await;
    assert_eq!(rig.calls(), 3, "the cut, the summary, the cut");
    assert_eq!(status, "error");
    let reason = reason.expect("a reason");
    assert!(reason.contains("context window is full"), "{reason}");
}

// ---------------------------------------------------------------------------
// Sub-agents, forked skills and teammates
// ---------------------------------------------------------------------------

/// A turn that ends at its limit of steps has not finished its work. The reason of
/// its end stays that of the last step; what is recorded for those who run such a
/// turn says it, as for the turn of an ACP agent.
#[tokio::test]
async fn a_turn_at_its_step_limit_is_recorded_as_cut_off() {
    for (limit, expected) in [(1, FinishReason::Truncation), (2, FinishReason::Stop)] {
        let mut rig = Rig::new(vec![think(), ScriptedReply::TextOnly("Done.")]);
        let mut agent = AgentInfo::new("general", "General");
        agent.model = Some(model());
        agent.max_steps = Some(limit);
        let cancel = Arc::new(AtomicBool::new(false));
        let turn = rig
            .processor
            .process_message(&rig.session, "go", &agent, cancel);
        turn.await.expect("no error");
        let recorded = rig.processor.last_message_end_reason(&rig.session);
        assert_eq!(recorded, Some(expected), "{limit}");
        let ends = rig.events().into_iter().find_map(|event| match event {
            Event::MessageEnd { reason, .. } => Some(reason),
            _ => None,
        });
        let last = if limit == 1 {
            FinishReason::ToolUse
        } else {
            FinishReason::Stop
        };
        assert_eq!(ends, Some(last), "{limit}");
    }
}

/// The one that waits for a sub-agent is told that its report is cut off.
#[tokio::test]
async fn a_foreground_sub_agent_that_was_cut_off_says_so() {
    for (ends, status) in [
        (FULL, "truncated"),
        (FinishReason::Length, "truncated"),
        (FinishReason::ContentFilter, "truncated"),
        (FinishReason::Stop, "complete"),
    ] {
        let rig = Rig::new(vec![ScriptedReply::Ends("Findings.", ends.clone())]);
        let ctx = rig.tool_context();
        let tool = create_default_registry().get("new_agent").expect("tool");
        let input = serde_json::json!({"agent": "general", "task": "look", "model": MODEL});
        let output = tool.execute(input, &ctx).await.expect("it ends");
        assert_eq!(rig.calls(), 1, "{ends}");
        assert!(output.content.contains("Findings."), "{}", output.content);
        let noted = output.content.contains("TRUNCATED");
        assert_eq!(noted, status == "truncated", "{ends}: {}", output.content);
        assert_eq!(output.metadata.expect("it")["report_status"], status);
    }
}

/// So is the one whose sub-agent ran in the background.
#[tokio::test]
async fn a_background_report_that_was_cut_off_says_so() {
    for (ends, noted) in [(FULL, true), (FinishReason::Stop, false)] {
        let rig = Rig::new(vec![
            ScriptedReply::Ends("Findings.", ends),
            think(),
            ScriptedReply::TextOnly("Done."),
        ]);
        let manager = rig.manager();
        let dir = rig.dir.path();
        let task = manager
            .spawn_background(&rig.session, "general", "look", Some(MODEL), dir, None)
            .await
            .expect("spawn");
        let ended = async {
            while !manager
                .get_task(&task.id)
                .await
                .is_some_and(|t| t.status.is_terminal())
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(60), ended)
            .await
            .expect("it ends");
        let entry = manager.get_task(&task.id).await.expect("task");
        assert_eq!(entry.report_status == ReportStatus::Truncated, noted);

        rig.turn().await;

        let requests = rig.requests.lock().expect("requests");
        let last = format!("{:?}", requests.last().expect("one").messages);
        assert!(last.contains("Findings."), "{last}");
        assert_eq!(last.contains("TRUNCATED"), noted, "{last}");
    }
}

#[tokio::test]
async fn a_forked_skill_that_was_cut_off_says_so_in_its_parent() {
    for (ends, noted) in [(FULL, true), (FinishReason::Stop, false)] {
        let mut rig = Rig::new(vec![ScriptedReply::Ends("Findings.", ends)]);
        let invocation = SkillInvocation {
            skill_name: "look".to_string(),
            content: "Look around.".to_string(),
            forked: true,
            fork_agent: None,
            model_override: None,
            allowed_tools: vec![],
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let result = invoke_forked_skill(
            &invocation,
            &rig.processor,
            &rig.session,
            rig.dir.path(),
            cancel,
            Some(model()),
        )
        .await
        .expect("it ends");
        assert_eq!(result.response, "Findings.");
        let parent = rig.session.clone();
        let told = rig.events().into_iter().any(|event| {
            matches!(event, Event::AgentNotice { session_id, message }
                if session_id == parent && message.contains("/look") && message.contains("cut off"))
        });
        assert_eq!(told, noted);
    }
}

/// A teammate that was cut off has not finished its turn, so its lead is not
/// told that it is idle. It is not run again: that would end the same way.
#[tokio::test]
async fn a_teammate_that_was_cut_off_has_failed() {
    for (ends, expected) in [
        (FULL, MemberStatus::Failed),
        (FinishReason::Length, MemberStatus::Failed),
        (FinishReason::Stop, MemberStatus::Idle),
    ] {
        let mut rig = Rig::new(vec![ScriptedReply::Ends("Part.", ends.clone())]);
        let workspace = rig.dir.path().join("ws");
        std::fs::create_dir_all(workspace.join(".codemason")).expect("workspace");
        let store = TeamStore::create("cut", &rig.session, &workspace, true).expect("team");
        let manager = Arc::new(TeamManager::new(
            "cut",
            &rig.session,
            store.dir.clone(),
            Arc::clone(&rig.processor),
            Arc::clone(&rig.processor.event_bus),
        ));
        let id = manager
            .spawn_teammate_internal("al", "general", "work", Some(&model()), None, &workspace)
            .await
            .expect("spawn");
        let ended = async {
            loop {
                match rig.events.recv().await.expect("an event") {
                    Event::TeammateFailed { error, .. } => return Some(error),
                    Event::TeammateIdle { .. } => return None,
                    _ => {}
                }
            }
        };
        let error = tokio::time::timeout(Duration::from_secs(60), ended).await;
        let error = error.expect("the turn ends");
        assert_eq!(error.is_some(), expected == MemberStatus::Failed, "{ends}");
        assert!(error.is_none_or(|e| e.contains("cut off")), "{ends}");
        let store = TeamStore::load(&manager.team_dir).expect("load");
        let status = store.config.member_by_id(&id).expect("member").status;
        assert_eq!(status, expected, "{ends}");
        assert_eq!(rig.calls(), 1, "{ends}: it is not run again");
    }
}
