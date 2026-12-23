//! Gather checkpoint of a research run (R-21).
//!
//! Gathering is the slow, network-bound part of a run. Once it finishes, the
//! run writes `research/<name>/checkpoint.json` with the gathered sources and
//! the counts the report needs. A run that is stopped after that point (a
//! cancel, a crash, a closed window) can be continued without fetching again:
//! `continue` reads the checkpoint and starts at analysis. A finished run
//! removes its checkpoint.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::io::ResearchIo;
use crate::research_name::ResearchName;
use crate::source::Source;
use crate::web_gatherer::RefusedPage;

/// File name of the checkpoint inside the item directory.
pub const CHECKPOINT_FILE: &str = "checkpoint.json";

/// A checkpoint older than this is not resumed: its sources may be stale.
pub const CHECKPOINT_MAX_AGE_DAYS: i64 = 7;

/// Format version; a checkpoint of another version is ignored.
const CHECKPOINT_VERSION: u32 = 1;

/// What a run had gathered when it wrote its checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatherCheckpoint {
    /// Format version.
    pub version: u32,
    /// When the gather finished.
    pub created_at: DateTime<Utc>,
    /// The topic the sources were gathered for.
    pub topic: String,
    /// The gathered sources, bodies included.
    pub sources: Vec<Source>,
    /// Web queries the gather issued.
    pub web_queries: Vec<String>,
    /// Sources the gather filters excluded.
    pub excluded_count: usize,
    /// Pages left out by `--age`.
    #[serde(default)]
    pub outside_window: usize,
    /// The instant the run's `--age` span was counted back from, so that a
    /// resumed run states the span its sources were gathered under. `None`
    /// without `--age`, and in a checkpoint written before this was kept.
    #[serde(default)]
    pub window_now: Option<DateTime<Utc>>,
    /// The pages that their sites did not allow.
    #[serde(default)]
    pub refused_pages: Vec<RefusedPage>,
    /// Sentences on how the run's pages were read.
    #[serde(default)]
    pub web_notes: Vec<String>,
    /// PDF sources counted by the gather.
    pub pdf_count: usize,
    /// YouTube sources counted by the gather.
    pub youtube_count: usize,
    /// The researchers' summaries when a supervisor or competitive run wrote
    /// the checkpoint; `None` for a tiered run. A run resumes only from a
    /// checkpoint of its own kind, since the competitive comparison table is
    /// built from these summaries.
    #[serde(default)]
    pub supervisor: Option<Vec<ResearcherSummary>>,
}

/// One completed researcher of a supervisor run, as a checkpoint keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResearcherSummary {
    /// The sub-topic the researcher was given.
    pub sub_topic: String,
    /// What it found.
    pub summary: String,
}

impl GatherCheckpoint {
    /// A checkpoint of `sources` gathered for `topic`, stamped now.
    #[must_use]
    pub fn new(topic: impl Into<String>, sources: Vec<Source>) -> Self {
        Self {
            version: CHECKPOINT_VERSION,
            created_at: Utc::now(),
            topic: topic.into(),
            sources,
            web_queries: Vec::new(),
            excluded_count: 0,
            outside_window: 0,
            window_now: None,
            refused_pages: Vec::new(),
            web_notes: Vec::new(),
            pdf_count: 0,
            youtube_count: 0,
            supervisor: None,
        }
    }

    /// Whether this checkpoint can stand in for gathering `topic` at `now`:
    /// same format, same topic, and younger than
    /// [`CHECKPOINT_MAX_AGE_DAYS`].
    #[must_use]
    pub fn resumes(&self, topic: &str, now: DateTime<Utc>) -> bool {
        self.version == CHECKPOINT_VERSION
            && self.topic == topic
            && now - self.created_at < chrono::Duration::days(CHECKPOINT_MAX_AGE_DAYS)
    }
}

/// Path of `name`'s checkpoint under `research_root`.
#[must_use]
pub fn checkpoint_path(research_root: &Path, name: &ResearchName) -> PathBuf {
    ResearchIo::item_dir(research_root, name).join(CHECKPOINT_FILE)
}

/// Write `checkpoint` for `name`, replacing any earlier one.
///
/// # Errors
///
/// Returns an error when the checkpoint cannot be serialised or written.
pub async fn write_checkpoint(
    research_root: &Path,
    name: &ResearchName,
    checkpoint: &GatherCheckpoint,
) -> anyhow::Result<()> {
    let json = serde_json::to_string(checkpoint)?;
    ResearchIo::atomic_write(checkpoint_path(research_root, name), &json).await?;
    Ok(())
}

/// Read `name`'s checkpoint, or `None` when there is none or it cannot be
/// parsed (an unreadable checkpoint only costs a fresh gather).
pub async fn read_checkpoint(
    research_root: &Path,
    name: &ResearchName,
) -> Option<GatherCheckpoint> {
    let path = checkpoint_path(research_root, name);
    let json = match tokio::fs::read_to_string(&path).await {
        Ok(json) => json,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "research: checkpoint unreadable");
            return None;
        }
    };
    match serde_json::from_str(&json) {
        Ok(checkpoint) => Some(checkpoint),
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "research: checkpoint unparseable");
            None
        }
    }
}

/// Remove `name`'s checkpoint once its run has written the report.
pub async fn remove_checkpoint(research_root: &Path, name: &ResearchName) {
    let path = checkpoint_path(research_root, name);
    if let Err(e) = tokio::fs::remove_file(&path).await
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(path = %path.display(), error = %e, "research: checkpoint not removed");
    }
}
