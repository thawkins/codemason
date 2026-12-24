//! A stub web and a scripted model for research runs that a route starts.
//!
//! Depends on `codemason-agent` for the traits both implement. Nothing here uses
//! the network: the pages have `file:` addresses, which only the stub reads.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use codemason_agent::llm::{ChatContent, ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::provider::{ModelInfo, Provider, ProviderRegistry};
use codemason_agent::tool::{Tool, ToolContext, ToolOutput, ToolRegistry};
use codemason_agent::{Capabilities, Cost};
use codemason_server::routes::AppState;
use serde_json::{Value, json};

/// What the runs of a test asked the web for: the input of each search.
pub type Searches = Arc<Mutex<Vec<Value>>>;

/// Answers every search with the one page of [`page_text`].
struct StubSearch(Searches);

/// Gives that page.
struct StubFetch;

/// A search tool with a fault.
struct PanickingSearch;

#[async_trait::async_trait]
impl Tool for PanickingSearch {
    fn name(&self) -> &'static str {
        "mf_search"
    }

    fn description(&self) -> &'static str {
        "stub"
    }

    fn parameters_schema(&self) -> Value {
        json!({})
    }

    fn permission_category(&self) -> &'static str {
        "read"
    }

    async fn execute(&self, _input: Value, _ctx: &ToolContext) -> Result<ToolOutput> {
        panic!("a fault in the search tool")
    }
}

/// Make every search of `state`, which nothing shares yet, panic.
pub fn break_search(state: &mut AppState) {
    let tools = ToolRegistry::new();
    tools.register(Arc::new(PanickingSearch));
    tools.register(Arc::new(StubFetch));
    let processor =
        Arc::get_mut(&mut state.session_processor).expect("the state is not shared yet");
    processor.tool_registry = Arc::new(tools);
}

/// The page every search finds.
fn page_text() -> String {
    let filler = "More about small cars and AI models in the news of the day. ".repeat(12);
    format!(
        "The Ford Puma price is 25000 pounds.\nThe MG ZS price is 20000 pounds.\n\
         Model X is out.\nModel X price is $30.\n{filler}"
    )
}

#[async_trait::async_trait]
impl Tool for StubSearch {
    fn name(&self) -> &'static str {
        "mf_search"
    }

    fn description(&self) -> &'static str {
        "stub"
    }

    fn parameters_schema(&self) -> Value {
        json!({})
    }

    fn permission_category(&self) -> &'static str {
        "read"
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput> {
        let query = input["query"].clone();
        self.0.lock().expect("searches").push(input);
        Ok(ToolOutput {
            content: String::new(),
            metadata: Some(json!({ "results": [{
                "title": query,
                "url": "file:///cars-and-models",
                "snippet": query,
                "search_engine": "tavily",
            }] })),
        })
    }
}

#[async_trait::async_trait]
impl Tool for StubFetch {
    fn name(&self) -> &'static str {
        "mf_fetch"
    }

    fn description(&self) -> &'static str {
        "stub"
    }

    fn parameters_schema(&self) -> Value {
        json!({})
    }

    fn permission_category(&self) -> &'static str {
        "web"
    }

    async fn execute(&self, _input: Value, _ctx: &ToolContext) -> Result<ToolOutput> {
        let envelope = json!({
            "content": page_text(),
            "content_type": "text/html",
            "page_type": "article",
            "metadata": { "title": "Cars and models" },
        });
        Ok(ToolOutput {
            content: envelope.to_string(),
            metadata: Some(json!({ "extraction_method": "readability" })),
        })
    }
}

/// Reads "The <option> <property> is <value>." and "<item> is out." from the page.
struct ScriptedModel;

/// The number at the start of a line "3: name".
fn numbered(line: &str) -> Option<usize> {
    line.split_once(": ")?.0.parse().ok()
}

/// What the model answers to `prompt`.
fn reply(prompt: &str) -> Value {
    let page = prompt.split("The page:").nth(1).unwrap_or_default();
    if prompt.contains("Read the request at the end") {
        json!({
            "subject": "small cars", "count": null, "limits": [],
            "named": ["Ford Puma", "MG ZS"], "properties": [], "ranked_by": null,
            "open_ended": false,
        })
    } else if prompt.contains("properties that matter most") {
        json!([{"name": "price", "look_for": "the price", "better": "lower", "weight": 3}])
    } else if prompt.contains("Read the page at the end for the option") {
        let car = prompt.split("Option: ").nth(1).unwrap_or_default();
        let start = format!("The {} price is ", car.lines().next().unwrap_or_default());
        let quote = page.lines().find(|line| line.starts_with(&start));
        let read = quote.map(|quote| {
            let value = quote.trim_start_matches(&start).trim_end_matches('.');
            json!({"property": 1, "value": value, "quote": quote})
        });
        read.into_iter().collect()
    } else if prompt.contains("Score each numbered option") {
        let options = prompt.lines().filter_map(numbered);
        options
            .map(|at| json!({"option": at, "score": 5}))
            .collect()
    } else if prompt.contains("Write the conclusion") {
        json!({"reasons": [], "best_for": [], "options": []})
    } else if prompt.contains("Say what one item to track is") {
        json!({"item_kind": "model release", "details": [{"name": "price"}]})
    } else if prompt.contains("web search queries") {
        json!(["AI models news"])
    } else if prompt.contains("List the items of the tracker") {
        let quote = "Model X price is $30.";
        let details = if page.contains(quote) {
            json!([{"detail": 0, "value": "$30", "quote": quote}])
        } else {
            json!([])
        };
        json!([{
            "title": "Model X", "same_as": null, "quote": "Model X is out.", "details": details,
        }])
    } else {
        json!([])
    }
}

#[async_trait::async_trait]
impl LlmClient for ScriptedModel {
    async fn chat(
        &self,
        request: ChatRequest,
    ) -> Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        let prompt = match request.messages.last().map(|message| &message.content) {
            Some(ChatContent::Text(text)) => text.clone(),
            _ => String::new(),
        };
        let text = reply(&prompt).to_string();
        let reason = LlmFinishReason::Stop;
        Ok(Box::pin(futures::stream::iter([
            StreamEvent::TextDelta { text },
            StreamEvent::Finish { reason },
        ])))
    }
}

#[async_trait::async_trait]
impl Provider for ScriptedModel {
    fn id(&self) -> &'static str {
        "ollama"
    }

    fn name(&self) -> &'static str {
        "Scripted provider"
    }

    fn default_models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo {
            id: "scripted".to_string(),
            provider_id: "ollama".to_string(),
            name: "Scripted".to_string(),
            cost: Cost {
                input: 0.0,
                output: 0.0,
            },
            capabilities: Capabilities {
                reasoning: false,
                streaming: true,
                vision: false,
                tool_use: true,
                thinking_levels: vec![],
            },
            context_window: 128_000,
            max_output: Some(4_096),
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
        _options: &HashMap<String, Value>,
    ) -> Result<Box<dyn LlmClient>> {
        Ok(Box::new(Self))
    }
}

/// Give `state`, which nothing shares yet, the stub web, and the scripted model
/// when `model` is set.
///
/// # Returns
/// The searches of the runs that follow.
pub fn stub_research(state: &mut AppState, model: bool) -> Searches {
    let searches = Searches::default();
    let tools = ToolRegistry::new();
    tools.register(Arc::new(StubSearch(searches.clone())));
    tools.register(Arc::new(StubFetch));
    let mut providers = ProviderRegistry::new();
    if model {
        providers.register(Box::new(ScriptedModel));
    }
    let processor =
        Arc::get_mut(&mut state.session_processor).expect("the state is not shared yet");
    processor.tool_registry = Arc::new(tools);
    processor.provider_registry = Arc::new(providers);
    searches
}
