//! Export a research report to PDF, DOCX, HTML, BibTeX or RIS
//! (`/research export <name> --format <fmt>`).
//!
//! Every format is derived from the item's newest report
//! (`RESEARCH-<date>.md`, found by [`ResearchIo::find_research_md`]) and
//! written to `research/<name>/export/RESEARCH-<date>.<ext>`, so a later
//! export of a newer report never overwrites an earlier one.
//!
//! With `--update` it is a tracker's newsletter instead ([`ExportWhich`]),
//! written to `export/UPDATE-<edition>.<ext>`. A newsletter numbers its sources
//! by itself, so its references come from its own table only.
//!
//! The viewer exports the report that is open, which need not be the newest: it
//! names the file ([`ExportWhich::ReportFile`]).
//!
//! - **HTML** is rendered with `pulldown-cmark` into one self-contained page
//!   with inline CSS. Raw HTML in the report is escaped, never passed through:
//!   report text comes from fetched web pages, and an exported page must not
//!   carry their markup or scripts. Links lead to web pages, mail addresses and
//!   files beside the report only.
//! - **PDF** and **DOCX** share a small block model ([`Block`]) parsed from the
//!   same markdown: headings, paragraphs, list items, code and tables. PDF is
//!   drawn by the existing PDF writer in `codemason-tools-extended`. DOCX is a
//!   minimal WordprocessingML package written with the `zip` crate the
//!   workspace already uses for PPTX, so no new dependency is needed. Both show
//!   the address of a link as words and have no links themselves.
//! - **BibTeX** and **RIS** list the report's numbered sources, read from its
//!   `References Index` table (or the `Sources Reference` table of the
//!   `CORPA` companion, where newer runs write it). When the report cites
//!   sources by number (`[#N]`), only the cited ones are listed.
//!
//! The report body has already been neutralised and had URL credentials
//! masked when it was written (see `document.rs`), so the exporters do not
//! repeat that work.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::io::{ResearchIo, ResearchIoError, dated_corpa_file_name, file_in_its_folder};
use crate::item::ResearchItem;
use crate::manager::{ResearchError, ResearchManager};
use crate::recipe::ResearchKind;
use crate::recipe::track::{
    Edition, is_report_file, newest_update, saved_update, without_origin_link,
};
use crate::research_name::ResearchName;

/// The file formats a report can be exported to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExportFormat {
    /// Portable Document Format.
    Pdf,
    /// Word document (Office Open XML).
    Docx,
    /// One self-contained HTML page.
    Html,
    /// BibTeX entries for the sources.
    Bibtex,
    /// RIS entries for the sources.
    Ris,
}

impl ExportFormat {
    /// Every format, in the order menus list them.
    pub const ALL: [Self; 5] = [Self::Pdf, Self::Docx, Self::Html, Self::Bibtex, Self::Ris];

    /// Parse a `--format` value (`pdf`, `docx`, `html`, `bib`/`bibtex`, `ris`),
    /// case-insensitively.
    ///
    /// # Returns
    /// The format, or `None` for an unknown name.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pdf" => Some(Self::Pdf),
            "docx" | "word" => Some(Self::Docx),
            "html" | "htm" => Some(Self::Html),
            "bib" | "bibtex" => Some(Self::Bibtex),
            "ris" => Some(Self::Ris),
            _ => None,
        }
    }

    /// The file extension the format is written with.
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Docx => "docx",
            Self::Html => "html",
            Self::Bibtex => "bib",
            Self::Ris => "ris",
        }
    }

    /// A short human label for menus ("PDF", "Word (DOCX)", ...).
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Pdf => "PDF",
            Self::Docx => "Word (DOCX)",
            Self::Html => "HTML page",
            Self::Bibtex => "BibTeX",
            Self::Ris => "RIS",
        }
    }
}

impl std::fmt::Display for ExportFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.extension())
    }
}

/// Which document of an item to export.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ExportWhich {
    /// The newest report.
    #[default]
    Report,
    /// The report with this file name in the item's folder: `RESEARCH-<date>.md`, or
    /// the `REPORT-<date>.md` that a tracker began from.
    ReportFile(String),
    /// A newsletter of a tracker.
    Update {
        /// The edition; `None` for the newest.
        edition: Option<Edition>,
    },
}

impl ExportWhich {
    /// The newest newsletter when `update` is set (`--update`), or else the
    /// report.
    #[must_use]
    pub fn newest(update: bool) -> Self {
        if update {
            Self::Update { edition: None }
        } else {
            Self::Report
        }
    }
}

/// Why an export failed.
#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    /// The item could not be found or read.
    #[error(transparent)]
    Research(#[from] ResearchError),
    /// Writing the export file failed.
    #[error("failed to write export: {0}")]
    Io(#[from] std::io::Error),
    /// The document could not be rendered in the chosen format.
    #[error("failed to render {format}: {message}")]
    Render {
        /// The format being rendered.
        format: ExportFormat,
        /// The renderer's message.
        message: String,
    },
    /// The item's folder has no such report.
    #[error("research item '{name}' has no report {file}")]
    NoReport {
        /// The item.
        name: String,
        /// The file asked for.
        file: String,
    },
    /// The document has no sources for a format that only lists them.
    #[error("{0} has no list of sources to export")]
    NoSources(String),
    /// The item has no newsletter to export.
    #[error(
        "research item '{0}' has no newsletter: only a tracker (--type track) writes one, from \
         its second run on"
    )]
    NoNewsletter(String),
    /// The item has no finished newsletter of the edition asked for.
    #[error("research item '{name}' has no finished newsletter of edition {edition}")]
    NoEdition {
        /// The item.
        name: String,
        /// The edition asked for.
        edition: Edition,
    },
}

impl From<ResearchIoError> for ExportError {
    fn from(e: ResearchIoError) -> Self {
        Self::Research(ResearchError::Io(e))
    }
}

/// Export a report of an item, or a newsletter of a tracker.
///
/// # Arguments
/// * `manager` - the research manager for the research root.
/// * `name` - the item name.
/// * `format` - the export format.
/// * `which` - the newest report, a report by its file, or a newsletter.
///
/// # Returns
/// The path of the written file.
///
/// # Errors
/// [`ExportError::Research`] when the item does not exist or cannot be read,
/// [`ExportError::NoReport`] when it has no report with that file name,
/// [`ExportError::NoNewsletter`] and [`ExportError::NoEdition`] when there is no
/// such newsletter,
/// [`ExportError::NoSources`] when BibTeX or RIS would list nothing,
/// [`ExportError::Render`] when the format cannot be produced, and
/// [`ExportError::Io`] when the file cannot be written.
pub async fn export_item(
    manager: &ResearchManager,
    name: &str,
    format: ExportFormat,
    which: ExportWhich,
) -> Result<PathBuf, ExportError> {
    let (item, name) = manager
        .show_validated(&ResearchName::try_new(name).map_err(ResearchError::from)?)
        .await?;
    let root = manager.root();
    let (path, fallback) = match &which {
        ExportWhich::Report => (ResearchIo::find_research_md(root, &name).await?, "RESEARCH"),
        ExportWhich::ReportFile(file) => (report_file(root, &name, file)?, "REPORT"),
        ExportWhich::Update { edition } => (update_file(root, &name, edition.as_ref())?, "UPDATE"),
    };
    let content = ResearchIo::read_file(&path).await?;
    let (frontmatter, mut body) = ResearchIo::split_frontmatter(&content);
    if item.kind == ResearchKind::Track {
        body = without_origin_link(&body);
    }
    let title = match &which {
        ExportWhich::Report => item.title,
        // An older report can have been about something else.
        ExportWhich::ReportFile(_) => ResearchItem::from_frontmatter(&frontmatter)
            .ok()
            .map(|report| report.title)
            .or_else(|| first_heading(&body))
            .unwrap_or(item.title),
        // Its heading names the period, which the item's title does not.
        ExportWhich::Update { .. } => first_heading(&body).unwrap_or(item.title),
    };
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(fallback)
        .to_string();
    let out = ResearchIo::item_dir(root, &name)
        .join("export")
        .join(format!("{stem}.{}", format.extension()));
    let references = if matches!(format, ExportFormat::Bibtex | ExportFormat::Ris) {
        let references = match which {
            ExportWhich::Report => {
                let companion = ResearchIo::find_corpa_md(root, &name).await.ok();
                load_references(companion, &body).await
            }
            ExportWhich::ReportFile(file) => {
                let mut companion = companion_of(root, &name, &file);
                // The newest one is exported as the item's report is.
                let newest = ResearchIo::find_research_md(root, &name).await?;
                if companion.is_none() && newest.file_name() == Some(file.as_ref()) {
                    companion = ResearchIo::find_corpa_md(root, &name).await.ok();
                }
                load_references(companion, &body).await
            }
            // The item's companion has the numbers of the report.
            ExportWhich::Update { .. } => parse_references(&body),
        };
        // The table of a run without sources has a row that says so.
        if references.iter().all(|source| source.location.is_empty()) {
            return Err(ExportError::NoSources(format!("{stem}.md")));
        }
        references
    } else {
        Vec::new()
    };
    let bytes = render(format, &title, &body, references, &out)?;
    if let Some(parent) = out.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    if let Some(bytes) = bytes {
        tokio::fs::write(&out, bytes).await?;
    }
    Ok(out)
}

/// The report `file` in the folder of item `name`.
fn report_file(root: &Path, name: &ResearchName, file: &str) -> Result<PathBuf, ExportError> {
    let path = is_report_file(file).then(|| ResearchIo::item_dir(root, name).join(file));
    path.and_then(|path| file_in_its_folder(&path).ok())
        .ok_or_else(|| ExportError::NoReport {
            name: name.to_string(),
            file: file.to_string(),
        })
}

/// The `CORPA` companion that was written with the report `file`, if it is there.
///
/// A `REPORT-<date>.md` has none: the tracker that replaced the report has
/// replaced its companion too, and numbers other sources.
fn companion_of(root: &Path, name: &ResearchName, file: &str) -> Option<PathBuf> {
    let stamp = file.strip_prefix("RESEARCH-")?.strip_suffix(".md")?;
    let path = ResearchIo::item_dir(root, name).join(dated_corpa_file_name(stamp));
    file_in_its_folder(&path).ok()
}

/// The newsletter of `edition`, or the newest one, when it is really in the
/// item's folder.
fn update_file(
    root: &Path,
    name: &ResearchName,
    edition: Option<&Edition>,
) -> Result<PathBuf, ExportError> {
    match edition {
        None => newest_update(root, name)
            .and_then(|path| file_in_its_folder(&path).ok())
            .ok_or_else(|| ExportError::NoNewsletter(name.to_string())),
        Some(edition) => saved_update(root, name, edition)
            .and_then(|path| file_in_its_folder(&path).ok())
            .ok_or_else(|| ExportError::NoEdition {
                name: name.to_string(),
                edition: edition.clone(),
            }),
    }
}

/// The text of the first top-level heading of `markdown`.
fn first_heading(markdown: &str) -> Option<String> {
    markdown_blocks(markdown)
        .into_iter()
        .find_map(|block| match block {
            Block::Heading(1, text) => Some(text),
            _ => None,
        })
}

/// The report's numbered source table: from the report itself, or else from
/// its `CORPA` `companion`, where newer runs write it.
async fn load_references(companion: Option<PathBuf>, body: &str) -> Vec<Reference> {
    let from_report = parse_references(body);
    if !from_report.is_empty() {
        return from_report;
    }
    let Some(path) = companion else {
        return Vec::new();
    };
    match ResearchIo::read_file(&path).await {
        Ok(companion) => parse_references(&companion),
        Err(e) => {
            tracing::warn!(error = %e, "research export: companion unreadable; no references");
            Vec::new()
        }
    }
}

/// Render one format. PDF is written by its own writer straight to `out`
/// (returning `None`); every other format returns its bytes.
fn render(
    format: ExportFormat,
    title: &str,
    body: &str,
    references: Vec<Reference>,
    out: &Path,
) -> Result<Option<Vec<u8>>, ExportError> {
    let render_err = |message: String| ExportError::Render { format, message };
    match format {
        ExportFormat::Html => Ok(Some(render_html(title, body).into_bytes())),
        ExportFormat::Docx => render_docx(title, &markdown_blocks(body))
            .map(Some)
            .map_err(|e| render_err(e.to_string())),
        ExportFormat::Pdf => {
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let content = pdf_content(title, &markdown_blocks(body));
            let dir = out.parent().unwrap_or(Path::new("."));
            codemason_tools_extended::pdf_write::write_pdf_file(out, &content, dir)
                .map_err(|e| render_err(format!("{e:#}")))?;
            Ok(None)
        }
        ExportFormat::Bibtex => Ok(Some(
            render_bibtex(&cited_references(body, references)).into_bytes(),
        )),
        ExportFormat::Ris => Ok(Some(
            render_ris(&cited_references(body, references)).into_bytes(),
        )),
    }
}

// -- Block model ------------------------------------------------------------

/// One block of a report, as the PDF and DOCX writers draw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// A heading, level 1-6.
    Heading(u8, String),
    /// A paragraph of plain text.
    Paragraph(String),
    /// One list item, with its nesting depth (0 = top level).
    ListItem(usize, String),
    /// A fenced or indented code block.
    Code(String),
    /// A table: header cells, then rows of cells.
    Table(Vec<String>, Vec<Vec<String>>),
}

/// Parse report markdown into [`Block`]s. Inline formatting is flattened to
/// plain text; a link keeps its text, followed by its URL in parentheses when
/// the two differ, so the reader of a printed copy still sees where it points.
#[must_use]
pub fn markdown_blocks(markdown: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut text = String::new();
    let mut heading: Option<u8> = None;
    let mut list_depth = 0usize;
    let mut in_item = false;
    let mut in_code = false;
    let mut link_url: Vec<String> = Vec::new();
    let mut table: Option<(Vec<String>, Vec<Vec<String>>)> = None;
    let mut row: Vec<String> = Vec::new();
    let mut in_head = false;

    let flush = |blocks: &mut Vec<Block>, text: &mut String, depth: usize, in_item: bool| {
        let t = text.trim().to_string();
        text.clear();
        if t.is_empty() {
            return;
        }
        blocks.push(if in_item {
            Block::ListItem(depth.saturating_sub(1), t)
        } else {
            Block::Paragraph(t)
        });
    };

    for event in Parser::new_ext(markdown, Options::ENABLE_TABLES) {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                flush(&mut blocks, &mut text, list_depth, in_item);
                heading = Some(heading_level(level));
            }
            Event::End(TagEnd::Heading(_)) => {
                let t = text.trim().to_string();
                text.clear();
                if let Some(level) = heading.take()
                    && !t.is_empty()
                {
                    blocks.push(Block::Heading(level, t));
                }
            }
            Event::Start(Tag::List(_)) => {
                flush(&mut blocks, &mut text, list_depth, in_item);
                list_depth += 1;
            }
            Event::End(TagEnd::List(_)) => {
                flush(&mut blocks, &mut text, list_depth, in_item);
                list_depth = list_depth.saturating_sub(1);
                in_item = list_depth > 0;
            }
            Event::Start(Tag::Item) => {
                flush(&mut blocks, &mut text, list_depth, in_item);
                in_item = true;
            }
            Event::End(TagEnd::Item) => flush(&mut blocks, &mut text, list_depth, in_item),
            Event::End(TagEnd::Paragraph) => {
                if table.is_none() {
                    flush(&mut blocks, &mut text, list_depth, in_item);
                }
            }
            Event::Start(Tag::CodeBlock(_)) => {
                flush(&mut blocks, &mut text, list_depth, in_item);
                in_code = true;
            }
            Event::End(TagEnd::CodeBlock) => {
                in_code = false;
                let code = text.trim_end().to_string();
                text.clear();
                if !code.is_empty() {
                    blocks.push(Block::Code(code));
                }
            }
            Event::Start(Tag::Table(_)) => {
                flush(&mut blocks, &mut text, list_depth, in_item);
                table = Some((Vec::new(), Vec::new()));
            }
            Event::End(TagEnd::Table) => {
                if let Some((head, rows)) = table.take() {
                    blocks.push(Block::Table(head, rows));
                }
            }
            Event::Start(Tag::TableHead) => in_head = true,
            Event::End(TagEnd::TableHead) => {
                in_head = false;
                if let Some((head, _)) = table.as_mut() {
                    *head = std::mem::take(&mut row);
                }
            }
            Event::End(TagEnd::TableRow) => {
                if let Some((_, rows)) = table.as_mut()
                    && !in_head
                {
                    rows.push(std::mem::take(&mut row));
                }
            }
            Event::End(TagEnd::TableCell) => {
                row.push(text.trim().to_string());
                text.clear();
            }
            Event::Start(Tag::Link { dest_url, .. }) => link_url.push(dest_url.to_string()),
            Event::End(TagEnd::Link) => {
                if let Some(url) = link_url.pop()
                    && !url.is_empty()
                    && !text.ends_with(url.as_str())
                    && !url.starts_with('#')
                {
                    text.push_str(&format!(" ({url})"));
                }
            }
            Event::Text(t) | Event::Code(t) => text.push_str(&t),
            // Raw HTML is kept as visible text, never interpreted.
            Event::Html(t) | Event::InlineHtml(t) => {
                if !in_code {
                    text.push_str(&t);
                }
            }
            Event::SoftBreak => text.push(' '),
            Event::HardBreak => text.push('\n'),
            Event::Rule => flush(&mut blocks, &mut text, list_depth, in_item),
            _ => {}
        }
    }
    flush(&mut blocks, &mut text, list_depth, in_item);
    blocks
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

// -- HTML ---------------------------------------------------------------------

const HTML_STYLE: &str = "body{font-family:system-ui,-apple-system,Segoe UI,Roboto,sans-serif;\
max-width:52rem;margin:2rem auto;padding:0 1rem;line-height:1.55;color:#1c1b1f}\
h1,h2,h3{line-height:1.25}table{border-collapse:collapse;margin:1rem 0}\
th,td{border:1px solid #c4c4c4;padding:.35rem .6rem;text-align:left;vertical-align:top}\
th{background:#f3f0f4}code,pre{font-family:ui-monospace,Menlo,Consolas,monospace}\
pre{background:#f6f6f6;padding:.75rem;overflow-x:auto}a{color:#4a3a8c}";

/// Whether the exported page may link to `address`, whose entities the Markdown
/// parser has decoded.
fn may_link_to(address: &str) -> bool {
    // What a browser does first: it drops line breaks and tabs, and control
    // characters and spaces around the address.
    let address = address.replace(['\t', '\n', '\r'], "");
    let address = address.trim_matches(|c: char| c <= ' ');
    let scheme = address
        .split(['/', '\\', '?', '#'])
        .next()
        .and_then(|start| start.split_once(':'));
    match scheme {
        Some((scheme, _)) => ["http", "https", "mailto"]
            .iter()
            .any(|known| scheme.eq_ignore_ascii_case(known)),
        // From the root it is a file of the reader's machine, or with two
        // slashes another host.
        None => !address.starts_with(['/', '\\']),
    }
}

/// Render report markdown as one self-contained HTML page.
///
/// Raw HTML in the markdown is escaped and shown as text, so markup copied
/// from a fetched page can never run in the exported file. For the same reason
/// a link or picture to anything but a web page, a mail address or a file beside
/// the report is written as its words alone.
///
/// # Arguments
/// * `title` - the page title.
/// * `markdown` - the report body (no frontmatter).
///
/// # Returns
/// The HTML document.
#[must_use]
pub fn render_html(title: &str, markdown: &str) -> String {
    // For each open link or picture, whether it stays one.
    let mut kept = Vec::new();
    let events = Parser::new_ext(
        markdown,
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH,
    )
    .filter_map(move |event| match event {
        Event::Html(t) | Event::InlineHtml(t) => Some(Event::Text(t)),
        Event::Start(Tag::Link { ref dest_url, .. } | Tag::Image { ref dest_url, .. }) => {
            let keep = may_link_to(dest_url);
            kept.push(keep);
            keep.then_some(event)
        }
        Event::End(TagEnd::Link | TagEnd::Image) => kept.pop().unwrap_or(false).then_some(event),
        other => Some(other),
    });
    let mut body = String::new();
    pulldown_cmark::html::push_html(&mut body, events);
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>{}</title>\n<style>{HTML_STYLE}</style>\n</head>\n<body>\n{body}</body>\n</html>\n",
        xml_escape(title)
    )
}

// -- PDF ----------------------------------------------------------------------

/// Build the JSON content the PDF writer draws (title plus elements).
#[must_use]
pub fn pdf_content(title: &str, blocks: &[Block]) -> serde_json::Value {
    let elements: Vec<serde_json::Value> = blocks
        .iter()
        .filter_map(|block| match block {
            // The document title is drawn by the writer; skip a matching H1.
            Block::Heading(1, t) if t == title => None,
            Block::Heading(level, t) => Some(serde_json::json!({
                "type": "heading", "text": t, "level": (*level).min(3)
            })),
            Block::Paragraph(t) | Block::Code(t) => {
                Some(serde_json::json!({"type": "paragraph", "text": t}))
            }
            Block::ListItem(depth, t) => Some(serde_json::json!({
                "type": "paragraph",
                "text": format!("{}- {t}", "    ".repeat(*depth)),
            })),
            Block::Table(headers, rows) => Some(serde_json::json!({
                "type": "table", "headers": headers, "rows": rows
            })),
        })
        .collect();
    serde_json::json!({ "title": title, "elements": elements })
}

// -- DOCX ---------------------------------------------------------------------

const DOCX_CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/></Types>"#;

const DOCX_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;

const DOCX_DOC_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#;

const DOCX_STYLES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:pPr><w:spacing w:after="120"/></w:pPr><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/><w:basedOn w:val="Normal"/><w:rPr><w:b/><w:sz w:val="40"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:keepNext/><w:spacing w:before="240"/><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Normal"/><w:pPr><w:keepNext/><w:spacing w:before="200"/><w:outlineLvl w:val="1"/></w:pPr><w:rPr><w:b/><w:sz w:val="28"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Heading3"><w:name w:val="heading 3"/><w:basedOn w:val="Normal"/><w:pPr><w:keepNext/><w:outlineLvl w:val="2"/></w:pPr><w:rPr><w:b/><w:sz w:val="24"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Code"><w:name w:val="Code"/><w:basedOn w:val="Normal"/><w:rPr><w:rFonts w:ascii="Consolas" w:hAnsi="Consolas"/><w:sz w:val="18"/></w:rPr></w:style></w:styles>"#;

/// Write blocks as a minimal DOCX package.
///
/// # Errors
/// Returns the zip writer's error when the package cannot be assembled.
pub fn render_docx(title: &str, blocks: &[Block]) -> Result<Vec<u8>, zip::result::ZipError> {
    let mut doc = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
    );
    docx_paragraph(&mut doc, Some("Title"), 0, title);
    for block in blocks {
        match block {
            Block::Heading(1, t) if t == title => {}
            Block::Heading(level, t) => {
                let style = format!("Heading{}", (*level).min(3));
                docx_paragraph(&mut doc, Some(&style), 0, t);
            }
            Block::Paragraph(t) => docx_paragraph(&mut doc, None, 0, t),
            Block::ListItem(depth, t) => {
                docx_paragraph(&mut doc, None, 360 * (depth + 1), &format!("\u{2022} {t}"));
            }
            Block::Code(t) => {
                for line in t.lines() {
                    docx_paragraph(&mut doc, Some("Code"), 0, line);
                }
            }
            Block::Table(headers, rows) => docx_table(&mut doc, headers, rows),
        }
    }
    doc.push_str(r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1134" w:right="1134" w:bottom="1134" w:left="1134" w:header="0" w:footer="0" w:gutter="0"/></w:sectPr></w:body></w:document>"#);

    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, body) in [
            ("[Content_Types].xml", DOCX_CONTENT_TYPES),
            ("_rels/.rels", DOCX_RELS),
            ("word/_rels/document.xml.rels", DOCX_DOC_RELS),
            ("word/styles.xml", DOCX_STYLES),
            ("word/document.xml", doc.as_str()),
        ] {
            zip.start_file(name, opts)?;
            zip.write_all(body.as_bytes())?;
        }
        zip.finish()?;
    }
    Ok(buf.into_inner())
}

fn docx_paragraph(doc: &mut String, style: Option<&str>, indent: usize, text: &str) {
    doc.push_str("<w:p>");
    if style.is_some() || indent > 0 {
        doc.push_str("<w:pPr>");
        if let Some(style) = style {
            doc.push_str(&format!(r#"<w:pStyle w:val="{style}"/>"#));
        }
        if indent > 0 {
            doc.push_str(&format!(r#"<w:ind w:left="{indent}"/>"#));
        }
        doc.push_str("</w:pPr>");
    }
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            doc.push_str("<w:r><w:br/></w:r>");
        }
        doc.push_str(&format!(
            r#"<w:r><w:t xml:space="preserve">{}</w:t></w:r>"#,
            xml_escape(line)
        ));
    }
    doc.push_str("</w:p>");
}

fn docx_table(doc: &mut String, headers: &[String], rows: &[Vec<String>]) {
    doc.push_str(r#"<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:w="0" w:type="auto"/><w:tblBorders><w:top w:val="single" w:sz="4"/><w:left w:val="single" w:sz="4"/><w:bottom w:val="single" w:sz="4"/><w:right w:val="single" w:sz="4"/><w:insideH w:val="single" w:sz="4"/><w:insideV w:val="single" w:sz="4"/></w:tblBorders></w:tblPr>"#);
    let mut row_xml = |cells: &[String], bold: bool| {
        doc.push_str("<w:tr>");
        for cell in cells {
            doc.push_str(&format!(
                r#"<w:tc><w:p><w:r>{}<w:t xml:space="preserve">{}</w:t></w:r></w:p></w:tc>"#,
                if bold { "<w:rPr><w:b/></w:rPr>" } else { "" },
                xml_escape(cell)
            ));
        }
        doc.push_str("</w:tr>");
    };
    if !headers.is_empty() {
        row_xml(headers, true);
    }
    for row in rows {
        row_xml(row, false);
    }
    doc.push_str("</w:tbl><w:p/>");
}

fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // Control characters are not allowed in XML 1.0.
            c if c.is_control() && c != '\n' && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

// -- BibTeX / RIS ---------------------------------------------------------------

/// One row of a report's numbered source table (the `References Index` in
/// `RESEARCH-<date>.md`, or the `Sources Reference` in its `CORPA` companion).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reference {
    /// The 1-based number the report cites it by (`[#N]`).
    pub number: usize,
    /// Source type (`web`, `local`, `spec`, `other`).
    pub kind: String,
    /// URL or local path.
    pub location: String,
    /// Title.
    pub title: String,
    /// Author, when known.
    pub author: Option<String>,
    /// Publication date (`YYYY-MM-DD`), when known.
    pub published: Option<String>,
    /// Capture timestamp, when known.
    pub captured: Option<String>,
}

/// Read the numbered source table out of report or companion markdown.
///
/// The table is the one whose header row starts with `#` and names a
/// `Path/URL` and a `Title` column; columns are found by header name, so an
/// older table with fewer columns still reads. A `-` cell reads as absent.
#[must_use]
pub fn parse_references(markdown: &str) -> Vec<Reference> {
    for block in markdown_blocks(markdown) {
        let Block::Table(head, rows) = block else {
            continue;
        };
        let col = |name: &str| head.iter().position(|h| h.eq_ignore_ascii_case(name));
        let (Some(num), Some(loc), Some(title)) = (col("#"), col("Path/URL"), col("Title")) else {
            continue;
        };
        let (kind, author, published, captured) = (
            col("Type"),
            col("Author"),
            col("Published"),
            col("Captured"),
        );
        let cell = |row: &[String], i: Option<usize>| -> Option<String> {
            let v = row.get(i?)?.trim().trim_matches(['[', ']']).trim();
            (!v.is_empty() && v != "-").then(|| v.to_string())
        };
        return rows
            .iter()
            .filter_map(|row| {
                Some(Reference {
                    number: row.get(num)?.trim().parse().ok()?,
                    kind: cell(row, kind).unwrap_or_else(|| "other".to_string()),
                    location: cell(row, Some(loc)).unwrap_or_default(),
                    title: cell(row, Some(title)).unwrap_or_default(),
                    author: cell(row, author),
                    published: cell(row, published),
                    captured: cell(row, captured),
                })
            })
            .collect();
    }
    Vec::new()
}

/// The references the report cites (`[#N]`), or all of them when it cites
/// none by number.
#[must_use]
pub fn cited_references(body: &str, references: Vec<Reference>) -> Vec<Reference> {
    let cited = crate::limits::cited_source_indices(body);
    if cited.is_empty() {
        return references;
    }
    let picked: Vec<Reference> = references
        .iter()
        .filter(|r| cited.contains(&r.number))
        .cloned()
        .collect();
    if picked.is_empty() {
        references
    } else {
        picked
    }
}

/// Render references as BibTeX entries (`@online` for web pages, `@misc`
/// otherwise), keyed `ref<N>` by their report number.
#[must_use]
pub fn render_bibtex(references: &[Reference]) -> String {
    let mut out = String::new();
    for r in references {
        let web = r.kind == "web";
        out.push_str(&format!(
            "@{}{{ref{},\n",
            if web { "online" } else { "misc" },
            r.number
        ));
        out.push_str(&format!("  title = {{{}}},\n", bibtex_escape(&r.title)));
        if let Some(author) = &r.author {
            out.push_str(&format!("  author = {{{}}},\n", bibtex_escape(author)));
        }
        if let Some(year) = r.published.as_deref().and_then(|d| d.get(..4)) {
            out.push_str(&format!("  year = {{{year}}},\n"));
        }
        if web {
            // A URL is kept verbatim (only braces dropped): escaping `_` or
            // `%` would change the address.
            out.push_str(&format!(
                "  url = {{{}}},\n",
                r.location.replace(['{', '}'], "")
            ));
            if let Some(date) = r.captured.as_deref().and_then(|d| d.get(..10)) {
                out.push_str(&format!("  urldate = {{{date}}},\n"));
            }
        } else if !r.location.is_empty() {
            out.push_str(&format!("  note = {{{}}},\n", bibtex_escape(&r.location)));
        }
        out.push_str("}\n\n");
    }
    out
}

/// Render references as RIS records (`ELEC` for web pages, `GEN` otherwise).
#[must_use]
pub fn render_ris(references: &[Reference]) -> String {
    let line = |out: &mut String, tag: &str, value: &str| {
        out.push_str(&format!("{tag}  - {}\n", value.replace(['\r', '\n'], " ")));
    };
    let mut out = String::new();
    for r in references {
        let web = r.kind == "web";
        line(&mut out, "TY", if web { "ELEC" } else { "GEN" });
        line(&mut out, "TI", &r.title);
        if let Some(author) = &r.author {
            line(&mut out, "AU", author);
        }
        if let Some(year) = r.published.as_deref().and_then(|d| d.get(..4)) {
            line(&mut out, "PY", year);
        }
        if web {
            line(&mut out, "UR", &r.location);
            if let Some(date) = r.captured.as_deref().and_then(|d| d.get(..10)) {
                line(&mut out, "Y2", date);
            }
        } else if !r.location.is_empty() {
            line(&mut out, "N1", &r.location);
        }
        line(&mut out, "ID", &format!("ref{}", r.number));
        out.push_str("ER  - \n\n");
    }
    out
}

fn bibtex_escape(value: &str) -> String {
    value
        .replace(['\r', '\n'], " ")
        .replace('\\', "\\textbackslash ")
        .replace(['{', '}'], "")
        .replace('&', "\\&")
        .replace('%', "\\%")
        .replace('#', "\\#")
        .replace('_', "\\_")
}
