//! Tests of the goal check of a running loop: a loop without a check command
//! completes only when a separate model call finds its goal met.
//!
//! The provider is a script with one list of answers for the agent and one for
//! the check, which it knows by its system prompt.

#[path = "support/processor_fixture.rs"]
mod processor_fixture;

use std::collections::{HashMap, VecDeque};
use std::pin::Pin;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use codemason_agent::agent::{AgentInfo, ModelRef};
use codemason_agent::event::{Event, EventBus};
use codemason_agent::llm::{ChatContent, ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::permission::PermissionChecker;
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_agent::session::SessionManager;
use codemason_agent::session::loop_state::LoopSpec;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::storage::Storage;
use codemason_agent::tool;
use codemason_config::{Capabilities, Config, Cost};
use codemason_types::{ThinkingConfig, ThinkingLevel};
use futures::stream;
use serde_json::{Value, json};

const MET: &str = r#"{"met": true, "reason": "42 passed"}"#;
const NOT_MET: &str = r#"{"met": false, "reason": "3 tests still fail."}"#;

/// An answer of the agent.
#[derive(Clone)]
enum Reply {
    /// A text, which ends the turn.
    Text(&'static str),
    /// A text that was cut off.
    CutOff,
    /// A call of the `think` tool.
    Tool,
}

/// What the provider answers, and what it was asked.
#[derive(Default)]
struct Script {
    /// The agent's answers; `Text("done")` when there are no more.
    agent: Mutex<VecDeque<Reply>>,
    /// The checks' answers; `None` never comes. `MET` when there are no more.
    checks: Mutex<VecDeque<Option<&'static str>>>,
    /// The agent's requests.
    agent_requests: Mutex<Vec<ChatRequest>>,
    /// The checks' requests.
    check_requests: Mutex<Vec<ChatRequest>>,
}

struct ScriptedProvider(Arc<Script>);
struct ScriptedClient(Arc<Script>);

/// The text of the message of `request` at `index`.
fn text_at(request: &ChatRequest, index: usize) -> String {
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
                None => return Ok(Box::pin(stream::pending())),
            }
        } else {
            script.agent_requests.lock().expect("lock").push(request);
            let reply = script.agent.lock().expect("lock").pop_front();
            events.extend(match reply.unwrap_or(Reply::Text("done")) {
                Reply::Text(reply) => text(reply, LlmFinishReason::Stop),
                Reply::CutOff => text("I have", LlmFinishReason::Length),
                Reply::Tool => vec![
                    StreamEvent::ToolCallStart {
                        id: "call-1".to_string(),
                        name: "think".to_string(),
                    },
                    StreamEvent::ToolCallDelta {
                        id: "call-1".to_string(),
                        args_json: r#"{"thought":"a deep thought"}"#.to_string(),
                    },
                    StreamEvent::ToolCallEnd {
                        id: "call-1".to_string(),
                    },
                    StreamEvent::Finish {
                        reason: LlmFinishReason::ToolUse,
                    },
                ],
            });
        }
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
            id: "qwen3:latest".to_string(),
            provider_id: "ollama".to_string(),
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
        Ok(Box::new(ScriptedClient(Arc::clone(&self.0))))
    }
}

/// A session whose agent and checks follow a script.
struct Rig {
    script: Arc<Script>,
    processor: Arc<SessionProcessor>,
    session_id: String,
    events: tokio::sync::broadcast::Receiver<Event>,
    _dir: tempfile::TempDir,
}

/// How a loop ended.
#[derive(Debug, PartialEq, Eq)]
struct Ended {
    status: String,
    verification: Option<String>,
    reason: Option<String>,
}

impl Rig {
    fn new(settings: &Value, agent: &[Reply], checks: &[Option<&'static str>]) -> Self {
        let script = Arc::new(Script {
            agent: Mutex::new(agent.iter().cloned().collect()),
            checks: Mutex::new(checks.iter().copied().collect()),
            ..Script::default()
        });
        let mut providers = ProviderRegistry::new();
        providers.register(Box::new(ScriptedProvider(Arc::clone(&script))));
        let bus = Arc::new(EventBus::new(256));
        let events = bus.subscribe();
        let storage = Arc::new(Storage::open_in_memory().expect("in-memory storage"));
        let sessions = Arc::new(SessionManager::new(storage, Arc::clone(&bus)));
        let config: Config =
            serde_json::from_value(json!({ "loop": settings })).expect("a valid config");
        let processor = processor_fixture::processor(
            sessions,
            Arc::new(providers),
            Arc::new(tool::create_default_registry()),
            Arc::new(parking_lot::RwLock::new(PermissionChecker::new(vec![]))),
            bus,
            Some(config),
        );
        let dir = crate::test_temp_dir().expect("a directory");
        let session = processor
            .session_manager
            .create_session(dir.path().to_path_buf())
            .expect("a session");
        Self {
            script,
            processor: Arc::new(processor),
            session_id: session.id,
            events,
            _dir: dir,
        }
    }

    /// Runs the turn, as a loop when there is a `spec`.
    async fn run(&self, spec: Option<LoopSpec>) {
        if let Some(spec) = spec {
            self.processor.start_loop(&self.session_id, spec).await;
        }
        let mut agent = AgentInfo::new("general", "General");
        agent.model = Some(ModelRef {
            provider_id: "ollama".to_string(),
            model_id: "qwen3:latest".to_string(),
        });
        let flag = Arc::new(AtomicBool::new(false));
        self.processor
            .process_message(&self.session_id, "make the tests pass", &agent, flag)
            .await
            .expect("the turn ends without an error");
    }

    /// The events since the last call: how loops ended, and the notices.
    fn told(&mut self) -> (Vec<Ended>, Vec<String>) {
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

    fn agent_requests(&self) -> usize {
        self.script.agent_requests.lock().expect("lock").len()
    }

    fn check_requests(&self) -> usize {
        self.script.check_requests.lock().expect("lock").len()
    }
}

fn spec() -> LoopSpec {
    LoopSpec::new("general", "all tests pass")
}

#[tokio::test]
async fn test_goal_check_met_completes() {
    let mut rig = Rig::new(&json!({}), &[Reply::Tool, Reply::Text("All good.")], &[]);
    rig.run(Some(spec())).await;

    assert_eq!((rig.agent_requests(), rig.check_requests()), (2, 1));
    let (ended, _) = rig.told();
    let expected = Ended {
        status: "completed".to_string(),
        verification: Some("goal check: 42 passed".to_string()),
        reason: None,
    };
    assert_eq!(ended, [expected]);
    assert!(!rig.processor.loop_active(&rig.session_id).await);

    // The check saw the goal, the tool call and the last words.
    let requests = rig.script.check_requests.lock().expect("lock");
    let prompt = text_at(&requests[0], 0);
    for seen in ["all tests pass", "a deep thought", "All good."] {
        assert!(prompt.contains(seen), "{seen}: {prompt}");
    }
}

#[tokio::test]
async fn test_goal_check_not_met_continues() {
    let mut rig = Rig::new(&json!({}), &[Reply::Text("I am done.")], &[Some(NOT_MET)]);
    rig.run(Some(spec())).await;

    assert_eq!((rig.agent_requests(), rig.check_requests()), (2, 2));
    let (ended, notices) = rig.told();
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].status, "completed");
    let notice = "Goal not met (check 1 of 10): 3 tests still fail. Continuing.";
    assert!(notices.iter().any(|n| n == notice), "{notices:?}");

    // The agent gets its own answer back, then what is missing.
    let requests = rig.script.agent_requests.lock().expect("lock");
    let last = requests[1].messages.len() - 1;
    assert_eq!(requests[1].messages[last].role, "user");
    assert!(text_at(&requests[1], last).contains("3 tests still fail."));
    assert_eq!(requests[1].messages[last - 1].role, "assistant");
    assert_eq!(text_at(&requests[1], last - 1), "I am done.");
}

#[tokio::test]
async fn test_goal_check_stops_at_the_limit() {
    let settings = json!({"max_goal_checks": 2});
    let mut rig = Rig::new(&settings, &[], &[Some(NOT_MET), Some(NOT_MET)]);
    rig.run(Some(spec())).await;

    assert_eq!((rig.agent_requests(), rig.check_requests()), (2, 2));
    let (ended, _) = rig.told();
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].status, "interrupted");
    let reason = ended[0].reason.as_deref().unwrap_or_default();
    assert_eq!(
        reason,
        "the goal was not met in 2 checks; the last one said: 3 tests still fail."
    );
}

/// 0 is no way to run without a limit or without a check.
#[tokio::test]
async fn test_goal_check_limit_of_zero_is_one() {
    let mut rig = Rig::new(&json!({"max_goal_checks": 0}), &[], &[Some(NOT_MET)]);
    rig.run(Some(spec())).await;
    assert_eq!(rig.check_requests(), 1);
    assert_eq!(rig.told().0[0].status, "interrupted");
}

#[tokio::test]
async fn test_goal_check_unusable_twice() {
    let mut rig = Rig::new(&json!({}), &[], &[Some("it is met"), Some("really")]);
    rig.run(Some(spec())).await;
    assert_eq!((rig.agent_requests(), rig.check_requests()), (1, 2));
    let (ended, _) = rig.told();
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].status, "interrupted");
    let reason = ended[0].reason.as_deref().unwrap_or_default();
    assert_eq!(
        reason,
        "the goal could not be checked: the answer has no JSON"
    );
}

#[tokio::test]
async fn test_goal_check_one_bad_answer_is_asked_again() {
    let mut rig = Rig::new(&json!({}), &[], &[Some("it is met"), Some(MET)]);
    rig.run(Some(spec())).await;
    assert_eq!((rig.agent_requests(), rig.check_requests()), (1, 2));
    assert_eq!(rig.told().0[0].status, "completed");
}

/// The agent's request takes 110 tokens and the check 110 more.
#[tokio::test]
async fn test_goal_check_tokens_use_up_the_budget() {
    let mut rig = Rig::new(&json!({"cost_limit": 200}), &[], &[Some(NOT_MET)]);
    rig.run(Some(spec())).await;
    assert_eq!((rig.agent_requests(), rig.check_requests()), (1, 1));
    let (ended, _) = rig.told();
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].status, "budget_exhausted");
}

#[tokio::test]
async fn test_goal_check_not_run() {
    // With a check command, its exit status decides.
    let mut rig = Rig::new(&json!({}), &[], &[]);
    let mut with_command = spec();
    with_command.verify_cmd = Some("true".to_string());
    rig.run(Some(with_command)).await;
    assert_eq!(rig.check_requests(), 0);
    assert_eq!(rig.told().0[0].status, "completed");

    // Turned off, the agent's word is enough.
    let mut rig = Rig::new(&json!({"judge": false}), &[], &[]);
    rig.run(Some(spec())).await;
    assert_eq!((rig.agent_requests(), rig.check_requests()), (1, 0));
    let expected = Ended {
        status: "completed".to_string(),
        verification: None,
        reason: None,
    };
    assert_eq!(rig.told().0, [expected]);

    // A plain chat turn has no goal.
    let mut rig = Rig::new(&json!({}), &[], &[]);
    rig.run(None).await;
    assert_eq!((rig.agent_requests(), rig.check_requests()), (1, 0));
    assert_eq!(rig.told().0, []);
}

/// A part of an answer still fails the loop, whatever a check would say.
#[tokio::test]
async fn test_goal_check_not_run_after_a_cut_off_answer() {
    let cut_off = vec![Reply::CutOff; 20];
    let mut rig = Rig::new(&json!({}), &cut_off, &[]);
    rig.run(Some(spec())).await;
    assert_eq!(rig.check_requests(), 0);
    let (ended, _) = rig.told();
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].status, "error");
}

#[tokio::test]
async fn test_goal_check_uses_judge_model() {
    let settings = json!({"judge_model": {"provider_id": "ollama", "model_id": "small"}});
    let rig = Rig::new(&settings, &[], &[]);
    rig.run(Some(spec())).await;
    let model_of = |requests: &Mutex<Vec<ChatRequest>>| {
        let requests = requests.lock().expect("lock");
        requests[0].model.clone()
    };
    assert_eq!(model_of(&rig.script.check_requests), "small");
    assert_eq!(model_of(&rig.script.agent_requests), "qwen3:latest");
}

/// A model that is not there is a check that gives no answer.
#[tokio::test]
async fn test_goal_check_with_an_unknown_provider() {
    let settings = json!({"judge_model": {"provider_id": "nowhere", "model_id": "small"}});
    let mut rig = Rig::new(&settings, &[], &[]);
    rig.run(Some(spec())).await;
    let (ended, _) = rig.told();
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].status, "interrupted");
    let reason = ended[0].reason.as_deref().unwrap_or_default();
    assert!(reason.contains("'nowhere' is not registered"), "{reason}");
}

/// `Esc` does not wait for a check that never answers.
#[tokio::test]
async fn test_goal_check_interrupted() {
    let mut rig = Rig::new(&json!({}), &[], &[None]);
    let processor = Arc::clone(&rig.processor);
    let (id, script) = (rig.session_id.clone(), Arc::clone(&rig.script));
    let press = async {
        while script.check_requests.lock().expect("lock").is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(processor.request_loop_interrupt(&id));
        tokio::time::Instant::now()
    };
    let run = async {
        rig.run(Some(spec())).await;
        tokio::time::Instant::now()
    };
    let both = Box::pin(async { tokio::join!(press, run) });
    let (pressed, ended) = tokio::time::timeout(Duration::from_secs(30), both)
        .await
        .expect("the loop ends");
    let took = ended.saturating_duration_since(pressed);
    assert!(took < Duration::from_secs(2), "{took:?}");
    let (ended, _) = rig.told();
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].status, "interrupted");
    assert_eq!(rig.agent_requests(), 1);
}
