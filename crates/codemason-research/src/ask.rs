//! "Ask": questions answered only from a research item's own sources.
//!
//! `continue` re-runs the whole pipeline, which is slow and costly for one
//! question. Ask answers from what the item already captured:
//!
//! 1. The item's `sources/web-NN.md` bodies are split into passages of about
//!    [`PASSAGE_CHARS`] characters. The `NN` is the `[#N]` the report cites
//!    the source by, so an answer's citations match the report's.
//! 2. The passages are ranked against the question and the last
//!    [`HISTORY_TURNS`] turns by term overlap weighted by rarity (no vector
//!    store, matching the project's no-embeddings stance), and the top
//!    [`DEFAULT_MAX_PASSAGES`] go into the prompt.
//! 3. The model is told to answer only from them, cite `[#N]`, and start its
//!    answer with [`NOT_COVERED_MARKER`] when they do not cover the question.
//! 4. The answer's citations are checked: one naming a source that was not
//!    among the passages is reported in [`AskTurn::unknown_citations`] so the
//!    UI can flag it, not hide it.
//! 5. The turn is appended to `research/<name>/ASK.jsonl`.
//!
//! The model call is behind [`AskModel`], so the app wires the selected
//! model and tests use a stub.
//!
//! Dependencies: `cluster` (source headers), `polarity` (citation parsing),
//! `io` (atomic writes).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::io::ResearchIo;
use crate::research_name::ResearchName;

/// Characters per passage (about 800 tokens).
pub const PASSAGE_CHARS: usize = 3_200;

/// Passages sent with a question.
pub const DEFAULT_MAX_PASSAGES: usize = 12;

/// Earlier turns whose questions also steer the ranking.
pub const HISTORY_TURNS: usize = 2;

/// The prefix of an answer the sources do not cover.
pub const NOT_COVERED_MARKER: &str = "NOT COVERED:";

/// The thread file's name inside the item folder.
pub const ASK_FILE: &str = "ASK.jsonl";

/// Words too common to rank by.
const STOPWORDS: &[&str] = &[
    "the", "and", "for", "are", "was", "were", "with", "that", "this", "what", "which", "who",
    "how", "why", "when", "where", "does", "did", "from", "into", "about", "their", "they", "them",
    "its", "has", "have", "had", "not", "but", "can", "could", "would", "should", "will", "there",
    "than", "then", "these", "those", "you", "your", "our", "any", "all", "been",
];

/// The model Ask calls.
#[async_trait::async_trait]
pub trait AskModel: Send + Sync {
    /// Complete `prompt` under `system` and return the answer text.
    ///
    /// # Errors
    /// Any provider failure, and an answer that was cut off.
    async fn complete(&self, system: &str, prompt: &str) -> anyhow::Result<String>;

    /// Complete `prompt` under `system`, also when the answer is cut off. A
    /// model that can tell must override this; by default an answer is whole.
    ///
    /// # Errors
    /// Any provider failure.
    async fn reply(&self, system: &str, prompt: &str) -> anyhow::Result<AskReply> {
        let text = self.complete(system, prompt).await?;
        Ok(AskReply {
            text,
            cut_off: false,
        })
    }
}

/// Ends an answer that was cut off.
const CUT_OFF_NOTE: &str = "\n\n[The answer was cut off, so it may be incomplete.]";

/// An answer of an [`AskModel`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskReply {
    /// The text that came.
    pub text: String,
    /// Whether the answer was cut off, so that `text` is not all of it.
    pub cut_off: bool,
}

/// One ranked piece of a source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Passage {
    /// The `[#N]` the report cites the source by.
    pub source: usize,
    /// The source's title.
    pub title: String,
    /// The source's URL.
    pub url: String,
    /// The passage text.
    pub text: String,
}

/// One question and its answer, as `ASK.jsonl` stores it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskTurn {
    /// The question asked.
    pub question: String,
    /// The answer, without the [`NOT_COVERED_MARKER`].
    pub answer: String,
    /// The sources the answer cites, in order, without repeats.
    pub cited: Vec<usize>,
    /// Cited sources that were not among the passages the model was given.
    pub unknown_citations: Vec<usize>,
    /// `false` when the model said the sources do not cover the question.
    pub covered: bool,
    /// When the question was answered.
    pub asked_at: DateTime<Utc>,
}

/// Why a question could not be answered.
#[derive(Debug, thiserror::Error)]
pub enum AskError {
    /// The name is not a valid research name.
    #[error("invalid research name `{0}`")]
    InvalidName(String),
    /// The item has no captured web sources.
    #[error("research/{0} has no captured sources to answer from")]
    NoSources(String),
    /// The question is empty.
    #[error("a question is required")]
    EmptyQuestion,
    /// Reading or writing the item failed.
    #[error("{0}")]
    Io(String),
    /// The model call failed.
    #[error("the model call failed: {0}")]
    Model(String),
}

/// Split `body` into passages of at most [`PASSAGE_CHARS`] characters, at
/// paragraph or line breaks where it can.
#[must_use]
pub fn chunk_text(body: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    for line in body.lines() {
        let line = line.trim_end();
        if current.len() + line.len() + 1 > PASSAGE_CHARS && !current.trim().is_empty() {
            chunks.push(std::mem::take(&mut current));
        }
        // A single line longer than a passage is cut on character boundaries.
        let mut rest = line;
        while rest.len() > PASSAGE_CHARS {
            let cut = (0..=PASSAGE_CHARS)
                .rev()
                .find(|i| rest.is_char_boundary(*i))
                .unwrap_or(0);
            if cut == 0 {
                break;
            }
            chunks.push(rest[..cut].to_string());
            rest = &rest[cut..];
        }
        current.push_str(rest);
        current.push('\n');
    }
    if !current.trim().is_empty() {
        chunks.push(current);
    }
    chunks
}

/// The source body after its header block, without the code fence the
/// capture wraps it in.
fn source_body(file: &str) -> String {
    file.lines()
        .skip_while(|line| !line.trim_start().starts_with("```"))
        .skip(1)
        .filter(|line| !line.trim_start().starts_with("```"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A captured source file's text without its header block and code fence;
/// the whole file when it has no fenced body.
#[must_use]
pub fn source_text(file: &str) -> String {
    let body = source_body(file);
    if body.trim().is_empty() {
        file.to_string()
    } else {
        body
    }
}

/// Every passage of the item's web sources, in source order.
///
/// # Errors
/// [`AskError::Io`] when the sources cannot be read.
pub fn load_passages(root: &Path, name: &ResearchName) -> Result<Vec<Passage>, AskError> {
    let metas = crate::cluster::load_cited_web_sources(root, name)
        .map_err(|e| AskError::Io(e.to_string()))?;
    let dir = ResearchIo::sources_dir(root, name);
    let mut passages = Vec::new();
    for meta in metas {
        let text = std::fs::read_to_string(dir.join(&meta.file))
            .map_err(|e| AskError::Io(format!("{}: {e}", meta.file)))?;
        let body = source_text(&text);
        passages.extend(chunk_text(&body).into_iter().map(|chunk| Passage {
            source: meta.index,
            title: meta.title.clone(),
            url: meta.url.clone(),
            text: chunk,
        }));
    }
    Ok(passages)
}

/// Append one JSON line to the thread file at `path`.
///
/// One `O_APPEND` write per turn, not a read-modify-replace: two questions
/// answered at once (two HTTP requests) would each read the same thread and
/// the second rename would drop the first answer. A line written with one
/// append lands whole after whatever is already there. A leading newline is
/// added when the file does not end in one, so a torn last line from an older
/// writer cannot merge with the new turn.
async fn append_turn_line(path: &Path, line: &str) -> std::io::Result<()> {
    use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _, AsyncWriteExt as _};
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .read(true)
        .open(path)
        .await?;
    let len = file.metadata().await?.len();
    let mut record = String::with_capacity(line.len() + 2);
    if len > 0 {
        let mut last = [0u8; 1];
        file.seek(std::io::SeekFrom::Start(len - 1)).await?;
        file.read_exact(&mut last).await?;
        if last[0] != b'\n' {
            record.push('\n');
        }
    }
    record.push_str(line);
    record.push('\n');
    file.write_all(record.as_bytes()).await?;
    file.flush().await
}

/// The lowercase words of `text` worth ranking by.
fn terms(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3)
        .map(str::to_lowercase)
        .filter(|w| !STOPWORDS.contains(&w.as_str()))
        .collect()
}

/// Rank `passages` against `query` and keep the best `limit`.
///
/// Each query term scores `(1 + ln tf) * idf` in a passage, with idf taken
/// over the passages; a passage with no query term is never kept. Ties keep
/// source order, so the result is deterministic.
#[must_use]
pub fn rank_passages(query: &str, passages: &[Passage], limit: usize) -> Vec<Passage> {
    let query_terms: HashSet<String> = terms(query).into_iter().collect();
    if query_terms.is_empty() || passages.is_empty() {
        return Vec::new();
    }
    let counts: Vec<HashMap<String, usize>> = passages
        .iter()
        .map(|p| {
            let mut tf = HashMap::new();
            for term in terms(&p.text).into_iter().chain(terms(&p.title)) {
                if query_terms.contains(&term) {
                    *tf.entry(term).or_insert(0) += 1;
                }
            }
            tf
        })
        .collect();
    let total = passages.len() as f64;
    let idf: HashMap<&String, f64> = query_terms
        .iter()
        .map(|term| {
            let df = counts.iter().filter(|tf| tf.contains_key(term)).count() as f64;
            (term, (total / (1.0 + df)).ln_1p())
        })
        .collect();
    let mut scored: Vec<(f64, usize)> = counts
        .iter()
        .enumerate()
        .filter(|(_, tf)| !tf.is_empty())
        .map(|(i, tf)| {
            let score = tf
                .iter()
                .map(|(term, n)| (1.0 + (*n as f64).ln()) * idf.get(term).copied().unwrap_or(0.0))
                .sum();
            (score, i)
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(limit)
        .filter_map(|(_, i)| passages.get(i).cloned())
        .collect()
}

/// The system prompt Ask sends.
pub const ASK_SYSTEM: &str = "You answer questions about a research report using ONLY the \
numbered source passages provided. Cite every claim with the source number in the form [#N]. \
Do not use outside knowledge. If the passages do not contain the answer, begin your reply \
with \"NOT COVERED:\" and say briefly what is missing.";

/// Build the user prompt: the earlier turns, the passages, the question.
#[must_use]
pub fn build_ask_prompt(question: &str, history: &[AskTurn], passages: &[Passage]) -> String {
    let mut prompt = String::new();
    if !history.is_empty() {
        prompt.push_str("Earlier in this conversation:\n\n");
        for turn in history {
            prompt.push_str(&format!("Q: {}\nA: {}\n\n", turn.question, turn.answer));
        }
    }
    prompt.push_str("Source passages:\n\n");
    for passage in passages {
        prompt.push_str(&format!(
            "[#{}] {} ({})\n{}\n---\n",
            passage.source,
            passage.title,
            passage.url,
            passage.text.trim()
        ));
    }
    prompt.push_str(&format!("\nQuestion: {question}\n"));
    prompt
}

/// Turn the model's reply into a turn: strip the not-covered marker and
/// check the citations against the passages given.
#[must_use]
pub fn check_answer(question: &str, reply: &str, passages: &[Passage]) -> AskTurn {
    let trimmed = reply.trim();
    let (covered, answer) = match trimmed.strip_prefix(NOT_COVERED_MARKER) {
        Some(rest) => (false, rest.trim().to_string()),
        None => (true, trimmed.to_string()),
    };
    let mut cited = Vec::new();
    for n in crate::polarity::cited_indices(&answer) {
        if !cited.contains(&n) {
            cited.push(n);
        }
    }
    let given: HashSet<usize> = passages.iter().map(|p| p.source).collect();
    let unknown_citations = cited
        .iter()
        .copied()
        .filter(|n| !given.contains(n))
        .collect();
    AskTurn {
        question: question.to_string(),
        answer,
        cited,
        unknown_citations,
        covered,
        asked_at: Utc::now(),
    }
}

/// The path of an item's thread file.
#[must_use]
pub fn ask_path(root: &Path, name: &ResearchName) -> PathBuf {
    ResearchIo::item_dir(root, name).join(ASK_FILE)
}

/// Read an item's thread, oldest first; a missing file is an empty thread and
/// an unreadable line is skipped.
///
/// # Errors
/// [`AskError::InvalidName`] for a bad name, [`AskError::Io`] when the file
/// exists but cannot be read.
pub fn load_thread(root: &Path, name: &str) -> Result<Vec<AskTurn>, AskError> {
    let name = ResearchName::try_new(name).map_err(|_| AskError::InvalidName(name.to_string()))?;
    let path = ask_path(root, &name);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(AskError::Io(e.to_string())),
    };
    Ok(text
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect())
}

/// Answer `question` from item `name`'s sources and append the turn to its
/// thread.
///
/// # Arguments
/// * `root` - the research root.
/// * `name` - the item.
/// * `question` - the question.
/// * `model` - the model to ask.
///
/// # Returns
/// The recorded turn.
///
/// # Errors
/// See [`AskError`].
pub async fn ask(
    root: &Path,
    name: &str,
    question: &str,
    model: &dyn AskModel,
) -> Result<AskTurn, AskError> {
    let question = question.trim();
    if question.is_empty() {
        return Err(AskError::EmptyQuestion);
    }
    let valid = ResearchName::try_new(name).map_err(|_| AskError::InvalidName(name.to_string()))?;
    let passages = load_passages(root, &valid)?;
    if passages.is_empty() {
        return Err(AskError::NoSources(name.to_string()));
    }
    let thread = load_thread(root, name)?;
    let history = &thread[thread.len().saturating_sub(HISTORY_TURNS)..];
    let query = history
        .iter()
        .map(|turn| turn.question.as_str())
        .chain(std::iter::once(question))
        .collect::<Vec<_>>()
        .join(" ");
    let mut chosen = rank_passages(&query, &passages, DEFAULT_MAX_PASSAGES);
    if chosen.is_empty() {
        // Nothing shares a word with the question: send the opening passages
        // so the model can say what the sources do cover.
        chosen = passages.into_iter().take(DEFAULT_MAX_PASSAGES).collect();
    }
    let prompt = build_ask_prompt(question, history, &chosen);
    let reply = model
        .reply(ASK_SYSTEM, &prompt)
        .await
        .map_err(|e| AskError::Model(e.to_string()))?;
    let mut turn = check_answer(question, &reply.text, &chosen);
    if reply.cut_off {
        turn.answer.push_str(CUT_OFF_NOTE);
    }
    let line = serde_json::to_string(&turn).map_err(|e| AskError::Io(e.to_string()))?;
    append_turn_line(&ask_path(root, &valid), &line)
        .await
        .map_err(|e| AskError::Io(e.to_string()))?;
    Ok(turn)
}
