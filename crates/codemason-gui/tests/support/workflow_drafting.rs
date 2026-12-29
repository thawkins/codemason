//! Calls of the tools that hand workflows to the editor, as an agent of the App makes
//! them.
//!
//! A test file declares it by path. The App answers in [`answered`], or in one of
//! its next passes.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use codemason_agent::agent::AgentRole;
use codemason_agent::event::Event;
use codemason_agent::tool::ToolContext;
use codemason_agent::workflow::desk::revision;
use codemason_app_core::app::App;
use serde_json::{Value, json};

/// What a tool returned: its answer, or why it refused.
pub type Answer = Result<String, String>;

/// Calls `tool` as the agent of the selected session. The runtime must be entered.
///
/// * `app` - the App, which gets the tools with the first call.
/// * `input` - what the agent sends.
pub fn call(app: &mut App, tool: &str, input: Value) -> Receiver<Answer> {
    assert!(app.ensure_session());
    let registry = Arc::clone(&app.session_processor.tool_registry);
    let tool = registry.get(tool).unwrap_or_else(|| {
        app.offer_workflow_drafting();
        registry.get(tool).expect("the tool is registered")
    });
    let ctx = ToolContext {
        session_id: app.session.session_id.clone().expect("a session"),
        working_dir: app.cwd_path.clone(),
        event_bus: Arc::clone(&app.event_bus),
        storage: None,
        agent_manager: None,
        active_model: None,
        provider_registry: None,
        team_context: None,
        team_manager: None,
        code_index: None,
        bg_service: None,
        spec_manager: None,
        active_spec_id: None,
        config: None,
        read_timestamps: Arc::default(),
        cached_team_dir: Arc::default(),
        agent_role: AgentRole::Standard,
        user_input_pending: None,
        permission_checker: None,
        allowed_roots: Vec::new(),
        canonical_cache: Arc::default(),
        tool_registry: registry,
    };
    let (sender, answer) = channel();
    tokio::spawn(async move {
        let output = tool.execute(input, &ctx).await;
        let output = output.map(|it| it.content).map_err(|e| format!("{e:#}"));
        // A test that has failed no longer waits.
        let _ = sender.send(output);
    });
    answer
}

/// Proposes `changes` to the open workflow `name`, whose `text` the agent has just read.
pub fn propose(app: &mut App, name: &str, text: &str, changes: &Value) -> Receiver<Answer> {
    let input = json!({ "name": name, "revision": revision(text), "changes": changes });
    call(app, "workflow_propose", input)
}

/// Hands over `workflow` as a draft.
pub fn draft(app: &mut App, workflow: &Value) -> Receiver<Answer> {
    let input = json!({ "name": workflow["name"], "workflow": workflow });
    call(app, "workflow_draft", input)
}

/// Has the App answer the call, as it does for the event of the tools, without a frame.
pub fn answered(app: &mut App, answer: &Receiver<Answer>) -> Answer {
    let deadline = Instant::now() + Duration::from_secs(30);
    let session_id = app.session.session_id.clone().expect("a session");
    tokio::runtime::Handle::current().block_on(async {
        loop {
            if let Ok(answer) = answer.try_recv() {
                return answer;
            }
            assert!(Instant::now() < deadline, "the tool never returns");
            let session_id = session_id.clone();
            Box::pin(app.handle_event(Event::WorkflowDeskCalled { session_id })).await;
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
}
