//! What the test files about agents' workflows share: calls of the tools as an agent
//! makes them. Include it as `drafting`, beside `windows` and `workflow_support`.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use codemason_agent::event::Event;
use codemason_agent::tool::ToolContext;
use codemason_app_core::app::{App, CardState, WorkflowCard};
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use super::windows::describe;
use super::workflow_support::{Fixture, SESSION};

/// What a tool returned: its answer, or why it refused.
pub type Answer = Result<String, String>;

/// The cards of the session `id`, which is open.
pub fn cards<'a>(app: &'a App, id: &str) -> &'a [WorkflowCard] {
    let mut views = std::iter::once(&app.session).chain(app.background.iter());
    let view = views.find(|view| view.session_id.as_deref() == Some(id));
    &view.expect("an open session").workflow_cards
}

/// The states of the cards of the session `id`, in their order.
pub fn states(app: &App, id: &str) -> Vec<CardState> {
    cards(app, id).iter().map(|card| card.state).collect()
}

/// The number of the last card of the session `id`.
pub fn last_number(app: &App, id: &str) -> u64 {
    cards(app, id).last().expect("a card").number
}

pub fn is_refused(answer: &Answer, why: &str) -> bool {
    answer.as_ref().is_err_and(|e| e.contains(why))
}

impl Fixture {
    /// A fixture whose app offers the tools.
    pub fn drafting() -> Self {
        let mut fixture = Self::new();
        fixture.app.offer_workflow_drafting();
        fixture
    }

    pub fn folder(&self) -> PathBuf {
        self.app.cwd_path.clone()
    }

    pub fn path(&self, name: &str) -> PathBuf {
        let folder = self.temp.path().join(".codemason/workflows");
        folder.join(format!("{name}.json"))
    }

    /// Calls `tool` as the agent of `session`, which works in `folder`.
    pub fn call(
        &self,
        tool: &str,
        session: &str,
        folder: &Path,
        input: Value,
    ) -> JoinHandle<Answer> {
        let registry = &self.app.session_processor.tool_registry;
        let tool = registry.get(tool).expect("the tool is registered");
        let ctx = ToolContext {
            session_id: session.to_string(),
            working_dir: folder.to_path_buf(),
            event_bus: Arc::clone(&self.app.event_bus),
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
            agent_role: codemason_agent::agent::AgentRole::Standard,
            user_input_pending: None,
            permission_checker: None,
            allowed_roots: Vec::new(),
            canonical_cache: Arc::new(codemason_tools_core::CanonicalPathCache::new()),
            tool_registry: Arc::clone(registry),
        };
        tokio::spawn(async move {
            let output = tool.execute(input, &ctx).await;
            output.map(|it| it.content).map_err(|e| format!("{e:#}"))
        })
    }

    pub fn call_draft(&self, session: &str, folder: &Path, workflow: &Value) -> JoinHandle<Answer> {
        let input = json!({ "name": workflow["name"], "workflow": workflow });
        self.call("workflow_draft", session, folder, input)
    }

    /// The event that a call has sent, which the app has not handled yet.
    pub async fn desk_event(&mut self) -> Event {
        loop {
            let event = tokio::time::timeout(Duration::from_secs(60), self.events.recv());
            let event = event.await.expect("an event in time").expect("an event");
            if matches!(event, Event::WorkflowDeskCalled { .. }) {
                return event;
            }
        }
    }

    /// Gives the app the published events until `call` has returned.
    pub async fn answered(&mut self, mut call: JoinHandle<Answer>) -> Answer {
        loop {
            tokio::select! {
                answer = &mut call => return answer.expect("the call ends"),
                event = self.events.recv() => {
                    self.app.handle_event(event.expect("an event")).await;
                }
            }
        }
    }

    pub async fn draft_from(&mut self, session: &str, folder: &Path, workflow: &Value) -> Answer {
        let call = self.call_draft(session, folder, workflow);
        self.answered(call).await
    }

    /// Hands over `workflow` as the agent of the first session.
    pub async fn draft(&mut self, workflow: &Value) -> Answer {
        let folder = self.folder();
        self.draft_from(SESSION, &folder, workflow).await
    }

    pub async fn read(&mut self, session: &str, folder: &Path, input: Value) -> Answer {
        let call = self.call("workflow_read", session, folder, input);
        self.answered(call).await
    }

    /// Opens a workflow in the main tab, and changes it to say "mine".
    pub async fn fill_tab(&mut self) {
        self.open("busy").await;
        describe(&mut self.app, "mine");
    }
}
