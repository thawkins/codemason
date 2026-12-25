//! `/research ask` and the viewer's Ask tab: questions answered from a
//! research item's own sources ([`codemason_research::ask`]).
//!
//! The question goes to the session's selected model. Its answer comes back on
//! the event bus as an `AgentNotice` carrying [`RESEARCH_ASK_PREFIX`] and an
//! [`AskNotice`], so the App records it in [`ResearchAskState`] whichever
//! session is focused: the viewer's Ask tab draws that state. A typed
//! `/research ask` also reports the answer in the transcript.
//!
//! Dependencies: `codemason-research` (the Ask engine), `codemason-agent`
//! (`send_one_shot`, the provider registry).

use codemason_agent::agent::ModelRef;
pub use codemason_research::ask::AskTurn;
pub use codemason_research::cluster::WebSourceMeta;
use codemason_research::{ResearchIo, ResearchName};
use codemason_types::event::Event;
use serde::{Deserialize, Serialize};

/// Sentinel prefix of an `AgentNotice` that carries an [`AskNotice`].
pub const RESEARCH_ASK_PREFIX: &str = "\u{1}research-ask:";

/// The outcome of one question, published to the App.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskNotice {
    /// The research root of the project the item is in: an item name alone
    /// matches a same-named item of another project.
    #[serde(default)]
    pub root: std::path::PathBuf,
    /// The research item asked.
    pub name: String,
    /// The question.
    pub question: String,
    /// The recorded turn, or why there is none.
    pub result: Result<AskTurn, String>,
}

impl AskNotice {
    /// Encode as an `AgentNotice` message.
    #[must_use]
    pub fn to_notice(&self) -> String {
        format!(
            "{RESEARCH_ASK_PREFIX}{}",
            serde_json::to_string(self).unwrap_or_default()
        )
    }

    /// Decode a message written by [`Self::to_notice`].
    #[must_use]
    pub fn from_notice(message: &str) -> Option<Self> {
        serde_json::from_str(message.strip_prefix(RESEARCH_ASK_PREFIX)?).ok()
    }
}

/// The Ask thread of the item open in the viewer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResearchAskState {
    /// The research root the item was loaded from.
    pub root: std::path::PathBuf,
    /// The item the thread belongs to; empty until one is loaded.
    pub name: String,
    /// The recorded turns, oldest first.
    pub turns: Vec<AskTurn>,
    /// The question being answered now, if any.
    pub pending: Option<String>,
    /// Why the last question failed, if it did.
    pub error: Option<String>,
}

/// Render a turn for the transcript.
#[must_use]
pub fn format_turn(name: &str, turn: &AskTurn) -> String {
    let mut text = format!("**Q ({name}):** {}\n\n", turn.question);
    if !turn.covered {
        text.push_str("_The sources do not cover this question._ ");
    }
    text.push_str(&turn.answer);
    if !turn.unknown_citations.is_empty() {
        let list = turn
            .unknown_citations
            .iter()
            .map(|n| format!("[#{n}]"))
            .collect::<Vec<_>>()
            .join(", ");
        text.push_str(&format!(
            "\n\n**Warning:** the answer cites {list}, which were not among the passages it was given."
        ));
    }
    text
}

impl crate::app::App {
    /// Load item `name`'s Ask thread into [`Self::research_ask`], unless it is
    /// already the loaded one.
    ///
    /// # Arguments
    /// * `name` - the research item.
    pub fn research_ask_load(&mut self, name: &str) {
        self.research_ask_load_from(self.cwd_path.join("research"), name);
    }

    /// As [`Self::research_ask_load`], for an item of the project whose research
    /// folder is `root`.
    ///
    /// # Arguments
    /// * `root` - the `research` folder that has the item.
    /// * `name` - the research item.
    pub fn research_ask_load_from(&mut self, root: std::path::PathBuf, name: &str) {
        if self.research_ask.name == name && self.research_ask.root == root {
            return;
        }
        let (turns, error) = match codemason_research::ask::load_thread(&root, name) {
            Ok(turns) => (turns, None),
            Err(e) => (Vec::new(), Some(e.to_string())),
        };
        *self.research_ask = ResearchAskState {
            root,
            name: name.to_string(),
            turns,
            pending: None,
            error,
        };
    }

    /// Ask `question` about item `name` from the viewer's Ask tab.
    ///
    /// # Arguments
    /// * `name` - the research item.
    /// * `question` - the question.
    pub fn research_ask_from_menu(&mut self, name: &str, question: &str) {
        self.research_ask_load(name);
        self.spawn_research_ask(name, question, None);
    }

    /// Start answering `question`; a typed command passes its session so
    /// the answer is also written to the transcript.
    pub(crate) fn spawn_research_ask(
        &mut self,
        name: &str,
        question: &str,
        transcript_session: Option<String>,
    ) {
        let question = question.trim().to_string();
        let model_ref = self
            .session
            .selected_model
            .as_deref()
            .and_then(ModelRef::split_slash);
        let event_bus = self.event_bus.clone();
        let Some(model_ref) = model_ref else {
            let notice = AskNotice {
                root: self.cwd_path.join("research"),
                name: name.to_string(),
                question,
                result: Err(
                    "no model selected. Choose a provider/model with /provider or \
                             /model first."
                        .to_string(),
                ),
            };
            self.apply_ask_notice(&notice);
            if let Some(session_id) = transcript_session {
                event_bus.publish(Event::ReportBlock {
                    session_id,
                    text: format!(
                        "From: /research ask\n\n**Error:** {}",
                        notice.result.err().unwrap_or_default()
                    ),
                });
            }
            return;
        };
        let root = self.cwd_path.join("research");
        if self.research_ask.name == name && self.research_ask.root == root {
            self.research_ask.pending = Some(question.clone());
            self.research_ask.error = None;
        }
        self.status = format!("research: asking '{name}'...");
        let model = codemason_agent::research_adapter::OneShotAskModel {
            provider_registry: self.provider_registry.clone(),
            storage: Some(self.storage.clone()),
            model_ref,
            max_tokens: codemason_agent::research_adapter::ASK_MAX_TOKENS,
        };
        let name = name.to_string();
        tokio::spawn(async move {
            let result = codemason_research::ask::ask(&root, &name, &question, &model)
                .await
                .map_err(|e| e.to_string());
            if let Some(session_id) = transcript_session {
                let body = match &result {
                    Ok(turn) => format_turn(&name, turn),
                    Err(e) => format!("**Error:** {e}"),
                };
                event_bus.publish(Event::ReportBlock {
                    session_id,
                    text: format!("From: /research ask\n\n{body}"),
                });
            }
            let notice = AskNotice {
                root,
                name,
                question,
                result,
            };
            event_bus.publish(Event::AgentNotice {
                session_id: String::new(),
                message: notice.to_notice(),
            });
        });
    }

    /// Record a published answer in [`Self::research_ask`].
    pub(crate) fn on_research_ask_notice(&mut self, message: &str) {
        let Some(notice) = AskNotice::from_notice(message) else {
            tracing::warn!("undecodable research ask notice");
            return;
        };
        self.apply_ask_notice(&notice);
    }

    /// Fold `notice` into the loaded thread when it is that item's.
    fn apply_ask_notice(&mut self, notice: &AskNotice) {
        self.status = match &notice.result {
            Ok(_) => format!("research: answered a question about '{}'", notice.name),
            Err(_) => format!("research: could not answer about '{}'", notice.name),
        };
        if self.research_ask.name != notice.name || self.research_ask.root != notice.root {
            return;
        }
        self.research_ask.pending = None;
        match &notice.result {
            Ok(turn) => {
                self.research_ask.turns.push(turn.clone());
                self.research_ask.error = None;
            }
            Err(e) => self.research_ask.error = Some(e.clone()),
        }
    }

    /// The web sources of item `name`, for the viewer's Sources tab.
    ///
    /// # Arguments
    /// * `root` - the `research` folder that has the item.
    /// * `name` - the research item.
    ///
    /// # Returns
    /// Each source's metadata and body text; empty when there are none.
    #[must_use]
    pub fn research_sources(root: &std::path::Path, name: &str) -> Vec<(WebSourceMeta, String)> {
        let Ok(valid) = ResearchName::try_new(name) else {
            return Vec::new();
        };
        let dir = ResearchIo::sources_dir(root, &valid);
        codemason_research::cluster::load_cited_web_sources(root, &valid)
            .unwrap_or_default()
            .into_iter()
            .map(|meta| {
                let body = std::fs::read_to_string(dir.join(&meta.file)).unwrap_or_default();
                (meta, body)
            })
            .collect()
    }
}
