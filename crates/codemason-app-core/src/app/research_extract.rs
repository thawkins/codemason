//! The app's side of extraction tables (gap G7): `/research extract` and the
//! research viewer's Table tab.
//!
//! An extraction runs on a task with the selected model (the same one-shot
//! model Ask uses). It reports back through sentinel
//! [`Event::AgentNotice`]s ([`RESEARCH_EXTRACT_PREFIX`]): one per finished
//! source while it runs, so the Table tab's progress bar moves, and one with
//! the table or the error at the end. A typed command also gets a transcript
//! block naming the written files.
//!
//! Dependencies: `codemason-research` (the engine), `codemason-agent` (the
//! one-shot model), `codemason-types` (events).

use codemason_agent::agent::ModelRef;
pub use codemason_research::extract::{ExtractColumn, ExtractTable, TableCell, TableRow};
use codemason_types::event::Event;
use serde::{Deserialize, Serialize};

/// The prefix of an extraction's sentinel notice.
pub const RESEARCH_EXTRACT_PREFIX: &str = "\u{1}research-extract:";

/// What an extraction reported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExtractEvent {
    /// `done` of `total` sources are extracted.
    Progress {
        /// Sources finished.
        done: usize,
        /// Sources in all.
        total: usize,
    },
    /// The extraction ended: the table and its CSV's path, or why it failed.
    Done(Result<(ExtractTable, String), String>),
}

/// An extraction's notice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractNotice {
    /// The research root of the item's project: a name alone matches a
    /// same-named item of another project.
    #[serde(default)]
    pub root: std::path::PathBuf,
    /// The item.
    pub name: String,
    /// What happened.
    pub event: ExtractEvent,
}

impl ExtractNotice {
    /// The notice as an `AgentNotice` message.
    #[must_use]
    pub fn to_notice(&self) -> String {
        format!(
            "{RESEARCH_EXTRACT_PREFIX}{}",
            serde_json::to_string(self).unwrap_or_default() // no-error-ok: plain data always serialises
        )
    }

    /// The notice in `message`, if it is one.
    #[must_use]
    pub fn from_notice(message: &str) -> Option<Self> {
        serde_json::from_str(message.strip_prefix(RESEARCH_EXTRACT_PREFIX)?).ok()
    }
}

/// The Table tab's state for the open item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResearchExtractState {
    /// The research root the item was loaded from.
    pub root: std::path::PathBuf,
    /// The item.
    pub name: String,
    /// The saved or last extracted table; `None` before the first extract.
    pub table: Option<ExtractTable>,
    /// `(done, total)` while an extraction runs.
    pub running: Option<(usize, usize)>,
    /// Why the last extraction or load failed.
    pub error: Option<String>,
    /// The last written CSV's path.
    pub csv: Option<String>,
}

/// A transcript summary of an extracted table.
#[must_use]
pub fn format_extract(name: &str, table: &ExtractTable, csv: &str) -> String {
    let failed = table.rows.iter().filter(|row| row.error.is_some()).count();
    let mut text = format!(
        "Extracted {} column(s) from {} source(s) of '{name}'.\n\nWrote `{csv}` and its \
         markdown table beside it.",
        table.columns.len(),
        table.rows.len()
    );
    let unverified = table.unverified();
    if unverified > 0 {
        text.push_str(&format!(
            "\n\n**Warning:** {unverified} cell(s) cite a quote not found in their source."
        ));
    }
    if failed > 0 {
        text.push_str(&format!(
            "\n\n**Warning:** {failed} source(s) could not be extracted."
        ));
    }
    text
}

impl crate::app::App {
    /// Load `name`'s saved table into the Table tab, once per item.
    ///
    /// # Arguments
    /// * `name` - the item the viewer shows.
    pub fn research_extract_load(&mut self, name: &str) {
        self.research_extract_load_from(self.cwd_path.join("research"), name);
    }

    /// As [`Self::research_extract_load`], for an item of the project whose
    /// research folder is `root`.
    ///
    /// # Arguments
    /// * `root` - the `research` folder that has the item.
    /// * `name` - the item the viewer shows.
    pub fn research_extract_load_from(&mut self, root: std::path::PathBuf, name: &str) {
        if self.research_extract.name == name && self.research_extract.root == root {
            return;
        }
        let (table, error) = match codemason_research::extract::load_table(&root, name) {
            Ok(table) => (table, None),
            Err(e) => (None, Some(e.to_string())),
        };
        *self.research_extract = ResearchExtractState {
            root,
            name: name.to_string(),
            table,
            running: None,
            error,
            csv: None,
        };
    }

    /// Write `name`'s table as a CSV under its `export/` folder, from the
    /// Table tab's **Export CSV**, and show the path there.
    ///
    /// # Arguments
    /// * `name` - the item the viewer shows.
    pub fn research_extract_export_csv(&mut self, name: &str) {
        let root = self.cwd_path.join("research");
        match codemason_research::extract::export_csv(&root, name) {
            Ok(path) => {
                let path = path.display().to_string();
                self.status = format!("research: exported the table of '{name}' to {path}");
                if self.research_extract.name == name {
                    self.research_extract.csv = Some(path);
                    self.research_extract.error = None;
                }
            }
            Err(e) => {
                self.status = format!("research: could not export the table of '{name}'");
                if self.research_extract.name == name {
                    self.research_extract.error = Some(e.to_string());
                }
            }
        }
    }

    /// Columns to offer for `name`, an item in the `research` folder `root`: its
    /// report's own section headings.
    #[must_use]
    pub fn research_extract_suggestions(root: &std::path::Path, name: &str) -> Vec<ExtractColumn> {
        codemason_research::extract::suggest_columns(root, name)
    }

    /// Extract `name`'s table with `columns`, from the Table tab.
    ///
    /// # Arguments
    /// * `name` - the item.
    /// * `columns` - the columns; empty re-uses the saved ones.
    pub fn research_extract_from_menu(&mut self, name: &str, columns: Vec<ExtractColumn>) {
        self.research_extract_load(name);
        self.spawn_research_extract(name, columns, None);
    }

    /// Start an extraction on a task.
    ///
    /// # Arguments
    /// * `name` - the item.
    /// * `columns` - the columns; empty re-uses the saved ones.
    /// * `transcript_session` - the session a typed command reports to.
    pub(crate) fn spawn_research_extract(
        &mut self,
        name: &str,
        columns: Vec<ExtractColumn>,
        transcript_session: Option<String>,
    ) {
        let event_bus = self.event_bus.clone();
        let model_ref = self
            .session
            .selected_model
            .as_deref()
            .and_then(ModelRef::split_slash);
        let Some(model_ref) = model_ref else {
            let error = "no model selected. Choose a provider/model with /provider or /model \
                         first."
                .to_string();
            self.apply_extract_notice(&ExtractNotice {
                root: self.cwd_path.join("research"),
                name: name.to_string(),
                event: ExtractEvent::Done(Err(error.clone())),
            });
            if let Some(session_id) = transcript_session {
                event_bus.publish(Event::ReportBlock {
                    session_id,
                    text: format!("From: /research extract\n\n**Error:** {error}"),
                });
            }
            return;
        };
        let root = self.cwd_path.join("research");
        if self.research_extract.name == name && self.research_extract.root == root {
            self.research_extract.running = Some((0, 0));
            self.research_extract.error = None;
        }
        self.status = format!("research: extracting a table from '{name}'...");
        let model = codemason_agent::research_adapter::OneShotAskModel {
            provider_registry: self.provider_registry.clone(),
            storage: Some(self.storage.clone()),
            model_ref,
            max_tokens: codemason_agent::research_adapter::ASK_MAX_TOKENS,
        };
        let name = name.to_string();
        tokio::spawn(async move {
            let progress_bus = event_bus.clone();
            let progress_name = name.clone();
            let progress_root = root.clone();
            let notice_root = root.clone();
            let progress = move |done: usize, total: usize| {
                progress_bus.publish(Event::AgentNotice {
                    session_id: String::new(),
                    message: ExtractNotice {
                        root: progress_root.clone(),
                        name: progress_name.clone(),
                        event: ExtractEvent::Progress { done, total },
                    }
                    .to_notice(),
                });
            };
            let result =
                codemason_research::extract::extract(&root, &name, columns, &model, &progress)
                    .await
                    .map(|(table, csv)| (table, csv.display().to_string()))
                    .map_err(|e| e.to_string());
            if let Some(session_id) = transcript_session {
                let body = match &result {
                    Ok((table, csv)) => format_extract(&name, table, csv),
                    Err(e) => format!("**Error:** {e}"),
                };
                event_bus.publish(Event::ReportBlock {
                    session_id,
                    text: format!("From: /research extract\n\n{body}"),
                });
            }
            event_bus.publish(Event::AgentNotice {
                session_id: String::new(),
                message: ExtractNotice {
                    root: notice_root,
                    name,
                    event: ExtractEvent::Done(result),
                }
                .to_notice(),
            });
        });
    }

    /// Apply an extraction's sentinel notice.
    pub(crate) fn on_research_extract_notice(&mut self, message: &str) {
        let Some(notice) = ExtractNotice::from_notice(message) else {
            tracing::warn!("undecodable research extract notice");
            return;
        };
        self.apply_extract_notice(&notice);
    }

    /// Record what an extraction reported.
    fn apply_extract_notice(&mut self, notice: &ExtractNotice) {
        if let ExtractEvent::Done(result) = &notice.event {
            self.status = match result {
                Ok(_) => format!("research: extracted a table from '{}'", notice.name),
                Err(_) => format!("research: could not extract a table from '{}'", notice.name),
            };
        }
        if self.research_extract.name != notice.name || self.research_extract.root != notice.root {
            return;
        }
        match &notice.event {
            ExtractEvent::Progress { done, total } => {
                self.research_extract.running = Some((*done, *total));
            }
            ExtractEvent::Done(Ok((table, csv))) => {
                self.research_extract.running = None;
                self.research_extract.table = Some(table.clone());
                self.research_extract.csv = Some(csv.clone());
                self.research_extract.error = None;
            }
            ExtractEvent::Done(Err(e)) => {
                self.research_extract.running = None;
                self.research_extract.error = Some(e.clone());
            }
        }
    }
}
