//! Extraction tables (gap G7): one row per captured web source, one column
//! per question, every cell backed by a quote from that source.
//!
//! 1. A table spec is a list of columns, each a name and an instruction
//!    ([`ExtractColumn`]). It is saved with the result in
//!    `research/<name>/TABLE.json`, so `--rerun` extracts again with the same
//!    columns after the sources change.
//! 2. For each `sources/web-NN.md`, one model call is given the source's text
//!    and every column, and answers with a JSON object mapping each column to
//!    `{"value": ..., "quote": ...}`. Up to [`EXTRACT_CONCURRENCY`] sources
//!    are extracted at once; the rows keep source order.
//! 3. Each quote is looked for in the source's text, with case and runs of
//!    whitespace ignored. A cell whose quote is not found is kept but marked
//!    unverified ([`TableCell::verified`]), so the UI can flag it.
//! 4. The table is written as `TABLE-<date>.csv` (the values) and
//!    `TABLE-<date>.md` (a markdown table whose first column links each row to
//!    its `[#N]` source), beside `TABLE.json`.
//!
//! The model call is the Ask model ([`AskModel`]), so the app wires the
//! selected model and tests use a stub.
//!
//! Dependencies: `ask` (the model trait, source passages), `cluster` (source
//! headers), `io` (atomic writes), `futures` (bounded concurrency).

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use futures::StreamExt;
use serde::{Deserialize, Serialize};

use crate::ask::AskModel;
use crate::io::ResearchIo;
use crate::research_name::ResearchName;

/// The file holding the spec and the latest result.
pub const TABLE_FILE: &str = "TABLE.json";

/// How many sources are extracted at once.
pub const EXTRACT_CONCURRENCY: usize = 4;

/// The most source characters sent in one extraction call.
pub const SOURCE_CHARS: usize = 24_000;

/// Report headings that never make a useful column.
const SKIPPED_HEADINGS: &[&str] = &[
    "executive summary",
    "summary",
    "introduction",
    "overview",
    "sources",
    "references",
    "bibliography",
    "conclusion",
    "conclusions",
    "methodology",
    "appendix",
    "open questions",
    "further reading",
];

/// The system prompt of an extraction call.
const EXTRACT_SYSTEM: &str = "You extract facts from one source document into table cells. \
Answer with one JSON object and nothing else. Its keys are the column names you are given; \
each value is an object {\"value\": \"...\", \"quote\": \"...\"}. The value is a short answer \
to the column's instruction taken only from the document. The quote is a short passage copied \
exactly from the document that supports the value. When the document does not answer a \
column, give {\"value\": \"\", \"quote\": \"\"}.";

/// One column of an extraction table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractColumn {
    /// The heading.
    pub name: String,
    /// What to extract for it.
    pub instruction: String,
}

impl ExtractColumn {
    /// Parse `"Name: instruction"`; with no colon the text is both.
    ///
    /// # Returns
    /// `None` for a blank name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (name, instruction) = match text.split_once(':') {
            Some((name, instruction)) => (name.trim(), instruction.trim()),
            None => (text.trim(), text.trim()),
        };
        if name.is_empty() {
            return None;
        }
        let instruction = if instruction.is_empty() {
            name
        } else {
            instruction
        };
        Some(Self {
            name: name.to_string(),
            instruction: instruction.to_string(),
        })
    }
}

/// One cell: the extracted value and the quote that supports it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableCell {
    /// The value; empty when the source does not answer the column.
    pub value: String,
    /// The supporting quote, as the model gave it.
    pub quote: String,
    /// Whether the quote was found in the source.
    pub verified: bool,
}

/// One row: a source and its cells, in column order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableRow {
    /// The source's `[#N]`.
    pub source: usize,
    /// The source's title.
    pub title: String,
    /// The source's URL.
    pub url: String,
    /// One cell per column.
    pub cells: Vec<TableCell>,
    /// Why the source could not be extracted, if it could not.
    #[serde(default)]
    pub error: Option<String>,
}

/// A table: its columns and, once extracted, its rows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractTable {
    /// The columns.
    pub columns: Vec<ExtractColumn>,
    /// The rows, in source order.
    #[serde(default)]
    pub rows: Vec<TableRow>,
    /// When the rows were extracted.
    #[serde(default)]
    pub extracted_at: Option<DateTime<Utc>>,
}

impl ExtractTable {
    /// How many cells have a value whose quote was not found.
    #[must_use]
    pub fn unverified(&self) -> usize {
        self.rows
            .iter()
            .flat_map(|row| row.cells.iter())
            .filter(|cell| !cell.value.is_empty() && !cell.verified)
            .count()
    }
}

/// Why an extraction failed.
#[derive(Debug, thiserror::Error)]
pub enum ExtractError {
    /// The research name is not valid.
    #[error("invalid research name `{0}`")]
    InvalidName(String),
    /// The item has no captured web sources.
    #[error("research/{0} has no captured sources to extract from")]
    NoSources(String),
    /// No columns were given and none are saved.
    #[error("no columns: give --column \"Name: instruction\" (or --rerun after a first extract)")]
    NoColumns,
    /// The item has no extracted table yet.
    #[error("research/{0} has no extracted table yet")]
    NoTable(String),
    /// A file could not be read or written.
    #[error("{0}")]
    Io(String),
}

/// The path of `research/<name>/TABLE.json`.
#[must_use]
pub fn table_path(root: &Path, name: &ResearchName) -> PathBuf {
    root.join(name.as_str()).join(TABLE_FILE)
}

/// The item's saved table, if it has one.
///
/// # Errors
/// [`ExtractError::Io`] when the file exists but cannot be read or parsed.
pub fn load_table(root: &Path, name: &str) -> Result<Option<ExtractTable>, ExtractError> {
    let valid =
        ResearchName::try_new(name).map_err(|_| ExtractError::InvalidName(name.to_string()))?;
    match std::fs::read_to_string(table_path(root, &valid)) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| ExtractError::Io(format!("{TABLE_FILE}: {e}"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ExtractError::Io(e.to_string())),
    }
}

/// `text` lowercased with every run of whitespace made one space.
fn normalise(text: &str) -> String {
    // A pipe in a cell of a table is stored as `\|`. A quote may have it bare.
    text.replace(r"\|", "|")
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether `quote` appears in `body`, ignoring case and whitespace runs.
#[must_use]
pub fn quote_found(quote: &str, body: &str) -> bool {
    let quote = normalise(quote.trim_matches(|c: char| c == '"' || c.is_whitespace()));
    !quote.is_empty() && normalise(body).contains(&quote)
}

/// The prompt of one source's extraction call.
#[must_use]
pub fn build_extract_prompt(columns: &[ExtractColumn], title: &str, body: &str) -> String {
    let mut prompt = String::from("Columns:\n");
    for column in columns {
        prompt.push_str(&format!("- \"{}\": {}\n", column.name, column.instruction));
    }
    let body: String = body.chars().take(SOURCE_CHARS).collect();
    prompt.push_str(&format!("\nDocument: {title}\n\n{body}\n"));
    prompt
}

/// The JSON object in `reply`: from its first `{` to its last `}`.
fn json_object(reply: &str) -> Option<serde_json::Value> {
    let start = reply.find('{')?;
    let end = reply.rfind('}')?;
    serde_json::from_str(reply.get(start..=end)?).ok()
}

/// The cells `reply` gives for `columns`, each quote checked against `body`.
///
/// # Errors
/// A message when the reply holds no JSON object.
pub fn parse_reply(
    reply: &str,
    columns: &[ExtractColumn],
    body: &str,
) -> Result<Vec<TableCell>, String> {
    let object = json_object(reply).ok_or_else(|| "the reply held no JSON object".to_string())?;
    let field = |cell: &serde_json::Value, key: &str| {
        cell.get(key)
            .map(|v| match v {
                serde_json::Value::String(s) => s.trim().to_string(),
                serde_json::Value::Null => String::new(),
                other => other.to_string(),
            })
            .unwrap_or_default()
    };
    Ok(columns
        .iter()
        .map(|column| {
            let Some(cell) = object.get(&column.name) else {
                return TableCell::default();
            };
            let value = field(cell, "value");
            let quote = field(cell, "quote");
            let verified = !value.is_empty() && quote_found(&quote, body);
            TableCell {
                value,
                quote,
                verified,
            }
        })
        .collect())
}

/// Quote a CSV field when it needs it.
///
/// Titles, column names and extracted values come from web pages and the
/// model, so a field a spreadsheet would read as a formula (`=`, `+`, `-`,
/// `@`, or a leading tab or carriage return) gets a leading `'` and is shown
/// as text. Quoting alone does not stop a spreadsheet evaluating it. A plain
/// number such as `-5` is left alone: it is data, not a formula.
fn csv_field(text: &str) -> String {
    let neutral = if text.starts_with(['=', '+', '-', '@', '\t', '\r'])
        && text.trim().parse::<f64>().is_err()
    {
        format!("'{text}")
    } else {
        text.to_string()
    };
    if neutral.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", neutral.replace('"', "\"\""))
    } else {
        neutral
    }
}

/// The table as CSV: a header row, then one row per source.
#[must_use]
pub fn render_csv(table: &ExtractTable) -> String {
    let mut out = String::from("source,title,url");
    for column in &table.columns {
        out.push(',');
        out.push_str(&csv_field(&column.name));
    }
    out.push('\n');
    for row in &table.rows {
        out.push_str(&format!(
            "{},{},{}",
            row.source,
            csv_field(&row.title),
            csv_field(&row.url)
        ));
        for cell in &row.cells {
            out.push(',');
            out.push_str(&csv_field(&cell.value));
        }
        out.push('\n');
    }
    out
}

/// A markdown table cell: pipes escaped, line breaks flattened.
fn md_cell(text: &str) -> String {
    text.replace('|', "\\|").replace(['\n', '\r'], " ")
}

/// The table as markdown; an unverified value is marked `(unverified)`.
#[must_use]
pub fn render_markdown(name: &str, table: &ExtractTable) -> String {
    let mut out = format!("# Extraction table: {name}\n\n| Source |");
    for column in &table.columns {
        out.push_str(&format!(" {} |", md_cell(&column.name)));
    }
    out.push_str("\n|---|");
    out.push_str(&"---|".repeat(table.columns.len()));
    out.push('\n');
    for row in &table.rows {
        out.push_str(&format!("| [#{}] {} |", row.source, md_cell(&row.title)));
        for cell in &row.cells {
            let mark = if !cell.value.is_empty() && !cell.verified {
                " (unverified)"
            } else {
                ""
            };
            out.push_str(&format!(" {}{mark} |", md_cell(&cell.value)));
        }
        out.push('\n');
    }
    out
}

/// Columns to offer: the latest report's `##` headings, without the ones
/// every report has (summary, sources, and the like).
///
/// # Returns
/// The suggestions, each with its heading as name and instruction; empty when
/// the item has no report.
#[must_use]
pub fn suggest_columns(root: &Path, name: &str) -> Vec<ExtractColumn> {
    let Ok(valid) = ResearchName::try_new(name) else {
        return Vec::new();
    };
    let dir = root.join(valid.as_str());
    let names: Vec<String> = std::fs::read_dir(&dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    let Some(report) = crate::io::pick_research_file_name(&names) else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(dir.join(report)) else {
        return Vec::new();
    };
    let mut seen = Vec::<String>::new();
    text.lines()
        .filter_map(|line| line.strip_prefix("## "))
        .map(|heading| {
            heading
                .trim()
                .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.')
        })
        .map(str::trim)
        .filter(|heading| {
            !heading.is_empty() && !SKIPPED_HEADINGS.contains(&heading.to_lowercase().as_str())
        })
        .filter_map(|heading| {
            let key = heading.to_lowercase();
            if seen.contains(&key) {
                return None;
            }
            seen.push(key);
            Some(ExtractColumn {
                name: heading.to_string(),
                instruction: format!("What does the source say about {heading}?"),
            })
        })
        .collect()
}

/// Extract one source's row.
async fn extract_row(
    columns: &[ExtractColumn],
    meta: &crate::cluster::WebSourceMeta,
    body: &str,
    model: &dyn AskModel,
) -> TableRow {
    let prompt = build_extract_prompt(columns, &meta.title, body);
    let (cells, error) = match model.reply(EXTRACT_SYSTEM, &prompt).await {
        Ok(reply) if reply.cut_off => (
            vec![TableCell::default(); columns.len()],
            Some("the model's reply was cut off".to_string()),
        ),
        Ok(reply) => match parse_reply(&reply.text, columns, body) {
            Ok(cells) => (cells, None),
            Err(e) => (vec![TableCell::default(); columns.len()], Some(e)),
        },
        Err(e) => (
            vec![TableCell::default(); columns.len()],
            Some(format!("the model call failed: {e}")),
        ),
    };
    TableRow {
        source: meta.index,
        title: meta.title.clone(),
        url: meta.url.clone(),
        cells,
        error,
    }
}

/// Extract the item's table and write `TABLE.json`, `TABLE-<date>.csv` and
/// `TABLE-<date>.md`.
///
/// # Arguments
/// * `root` - the `research/` folder.
/// * `name` - the item.
/// * `columns` - the columns; empty re-uses the saved table's.
/// * `model` - the model to extract with.
/// * `progress` - called with `(done, total)` after each source.
///
/// # Returns
/// The table and the CSV's path.
///
/// # Errors
/// See [`ExtractError`]. A source whose call fails is a row with
/// [`TableRow::error`] set, not an error.
pub async fn extract(
    root: &Path,
    name: &str,
    columns: Vec<ExtractColumn>,
    model: &dyn AskModel,
    progress: &(dyn Fn(usize, usize) + Send + Sync),
) -> Result<(ExtractTable, PathBuf), ExtractError> {
    let valid =
        ResearchName::try_new(name).map_err(|_| ExtractError::InvalidName(name.to_string()))?;
    let columns = if columns.is_empty() {
        load_table(root, name)?
            .map(|table| table.columns)
            .unwrap_or_default()
    } else {
        columns
    };
    if columns.is_empty() {
        return Err(ExtractError::NoColumns);
    }
    let metas = crate::cluster::load_cited_web_sources(root, &valid)
        .map_err(|e| ExtractError::Io(e.to_string()))?;
    if metas.is_empty() {
        return Err(ExtractError::NoSources(name.to_string()));
    }
    let dir = ResearchIo::sources_dir(root, &valid);
    let mut sources = Vec::with_capacity(metas.len());
    for meta in metas {
        let text = std::fs::read_to_string(dir.join(&meta.file))
            .map_err(|e| ExtractError::Io(format!("{}: {e}", meta.file)))?;
        let body = crate::ask::source_text(&text);
        sources.push((meta, body));
    }
    let total = sources.len();
    progress(0, total);
    let done = std::sync::atomic::AtomicUsize::new(0);
    // The futures are built by a plain iterator rather than a stream `map`
    // closure: a closure returning a borrowing future is higher-ranked over
    // its argument, which makes the whole future not `Send` for `spawn`.
    let done = &done;
    let columns_ref = columns.as_slice();
    let jobs = sources.into_iter().map(|(meta, body)| async move {
        let row = extract_row(columns_ref, &meta, &body, model).await;
        let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        progress(n, total);
        row
    });
    let rows: Vec<TableRow> = futures::stream::iter(jobs)
        .buffered(EXTRACT_CONCURRENCY)
        .collect()
        .await;
    let table = ExtractTable {
        columns,
        rows,
        extracted_at: Some(Utc::now()),
    };
    let item = root.join(valid.as_str());
    let stamp = Utc::now().format("%Y-%m-%d");
    let csv = item.join(format!("TABLE-{stamp}.csv"));
    let json = serde_json::to_string_pretty(&table).map_err(|e| ExtractError::Io(e.to_string()))?;
    let write = |path: PathBuf, text: String| async move {
        ResearchIo::atomic_write(&path, &text)
            .await
            .map_err(|e| ExtractError::Io(e.to_string()))
    };
    write(table_path(root, &valid), json).await?;
    write(csv.clone(), render_csv(&table)).await?;
    write(
        item.join(format!("TABLE-{stamp}.md")),
        render_markdown(name, &table),
    )
    .await?;
    Ok((table, csv))
}

/// Write `name`'s saved table as `research/<name>/export/TABLE-<date>.csv`,
/// beside the report exports, for a table loaded from `TABLE.json` rather
/// than just extracted.
///
/// # Arguments
/// * `root` - the `research/` folder.
/// * `name` - the item.
///
/// # Returns
/// The CSV's path.
///
/// # Errors
/// [`ExtractError::NoTable`] when the item has no table with rows, and
/// [`ExtractError::Io`] when the file cannot be read or written.
pub fn export_csv(root: &Path, name: &str) -> Result<PathBuf, ExtractError> {
    let table = load_table(root, name)?
        .filter(|table| !table.rows.is_empty())
        .ok_or_else(|| ExtractError::NoTable(name.to_string()))?;
    // `load_table` has checked the name.
    let dir = root.join(name).join("export");
    let io = |e: std::io::Error| ExtractError::Io(e.to_string());
    std::fs::create_dir_all(&dir).map_err(io)?;
    let path = dir.join(format!("TABLE-{}.csv", Utc::now().format("%Y-%m-%d")));
    std::fs::write(&path, render_csv(&table)).map_err(io)?;
    Ok(path)
}
