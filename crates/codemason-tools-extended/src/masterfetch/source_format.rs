//! What a fetched body is: a page, text, a PDF or an Office file.
//!
//! The `Content-Type` decides when it says something, but a file that begins as a
//! PDF, ZIP or old Office file does is no text and no page, whatever its server
//! says. Servers send many files with a general type or none. Then the first bytes
//! decide, and after them the address. That a file is a Word document or a presentation, only
//! [`crate::office_text`] can tell: here it is a candidate.

use url::Url;

use super::extractor::is_html;
use crate::office_text::{OfficeKind, decode, may_be_office};

/// The content type given to a Word document, whatever type its server sent.
pub const WORD_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
/// The content type given to a PowerPoint presentation.
pub const SLIDES_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.presentationml.presentation";
/// The content type given to Markdown that came with a general one.
pub const MARKDOWN_TYPE: &str = "text/markdown";
/// The content type of plain text.
pub const PLAIN_TYPE: &str = "text/plain";

/// The types that say nothing about the file.
const GENERAL_TYPES: [&str; 9] = [
    "application/octet-stream",
    "binary/octet-stream",
    "application/zip",
    "application/x-zip-compressed",
    "application/x-zip",
    "application/x-download",
    "application/download",
    "application/force-download",
    // Of old Office files, and of new ones with a password.
    "application/x-ole-storage",
];

/// How a body is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceFormat {
    /// A web page.
    Html,
    /// Markdown, read as text.
    Markdown,
    /// Plain text.
    Plain,
    /// A PDF.
    Pdf,
    /// An Office file, or a ZIP file that may be one.
    Office,
    /// Anything else, such as JSON.
    Other,
}

/// Decide how to read a body.
///
/// # Arguments
/// * `content_type` - the type the server sent, if any.
/// * `addresses` - where the body came from, the best to go by first.
/// * `body` - the body, of which the start is looked at.
#[must_use]
pub fn detect(content_type: Option<&str>, addresses: &[&str], body: &[u8]) -> SourceFormat {
    let mut extensions = addresses.iter().filter_map(|address| extension(address));
    let extension = extensions.next().unwrap_or_default();
    let kind = content_type.map(essence).unwrap_or_default();
    let is_pdf = body.starts_with(b"%PDF-");
    if kind.contains("application/pdf")
        || kind.contains("application/x-pdf")
        || (is_pdf && extension == "pdf")
    {
        return SourceFormat::Pdf;
    }
    let is_general = kind.is_empty() || GENERAL_TYPES.contains(&kind.as_str());
    if is_general || is_html(&kind) || kind.starts_with("text/") {
        if is_pdf {
            return SourceFormat::Pdf;
        }
        if may_be_office(body) {
            return SourceFormat::Office;
        }
    }
    if is_html(&kind) {
        return SourceFormat::Html;
    }
    if is_office_type(&kind) {
        return SourceFormat::Office;
    }
    let is_markdown = matches!(extension.as_str(), "md" | "markdown");
    match kind.as_str() {
        "text/markdown" | "text/x-markdown" => return SourceFormat::Markdown,
        "text/plain" if is_markdown => return SourceFormat::Markdown,
        "text/plain" => return SourceFormat::Plain,
        _ if is_general => {}
        _ => return SourceFormat::Other,
    }
    if starts_as_html(body) {
        SourceFormat::Html
    } else {
        match extension.as_str() {
            "pdf" => SourceFormat::Pdf,
            "docx" | "docm" | "doc" | "pptx" | "pptm" | "ppt" => SourceFormat::Office,
            "md" | "markdown" => SourceFormat::Markdown,
            "txt" => SourceFormat::Plain,
            _ => SourceFormat::Other,
        }
    }
}

/// The type without its parameters, in lower case.
fn essence(content_type: &str) -> String {
    let kind = content_type.split(';').next().unwrap_or_default();
    kind.trim().to_ascii_lowercase()
}

fn is_office_type(kind: &str) -> bool {
    [
        "wordprocessingml",
        "presentationml",
        "application/msword",
        "application/vnd.ms-word",
        "application/vnd.ms-powerpoint",
        "application/mspowerpoint",
    ]
    .iter()
    .any(|part| kind.contains(part))
}

fn starts_as_html(body: &[u8]) -> bool {
    let start = body.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(body);
    let start = start.trim_ascii_start();
    ["<!doctype html", "<html"].iter().any(|tag| {
        start
            .get(..tag.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(tag.as_bytes()))
    })
}

/// The extension of the file that `address` names, in lower case.
fn extension(address: &str) -> Option<String> {
    let name = file_name(address)?;
    let (_, extension) = name.rsplit_once('.')?;
    Some(extension.to_ascii_lowercase())
}

/// The name of the file at `address`: the last part of its path.
#[must_use]
pub fn file_name(address: &str) -> Option<String> {
    // INTENTIONAL: what is no address names no file.
    let address = Url::parse(address).ok()?;
    let name = address.path_segments()?.next_back()?;
    let name = percent_decode(name);
    (!name.trim().is_empty()).then_some(name)
}

/// Replace `%20` and the like.
fn percent_decode(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, tail @ ..] = rest {
        let digit = |at: usize| tail.get(at).and_then(|b| char::from(*b).to_digit(16));
        if *first == b'%'
            && let (Some(high), Some(low)) = (digit(0), digit(1))
        {
            bytes.push((high * 16 + low) as u8);
            rest = &tail[2..];
        } else {
            bytes.push(*first);
            rest = tail;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The text in the `body` of a text file, or `None` when it is no text: a NUL is in
/// none, and in most other files.
#[must_use]
pub fn file_text(body: &[u8]) -> Option<String> {
    let text = decode(body);
    (!text.contains('\0')).then_some(text)
}

/// The title of `markdown`: the one in its front matter, else its first heading
/// that is not in a code block.
#[must_use]
pub fn markdown_title(markdown: &str) -> Option<String> {
    let markdown = markdown.trim_start_matches('\u{feff}');
    match front_matter(markdown) {
        Some((matter, rest)) => matter_title(matter).or_else(|| first_heading(rest)),
        None => first_heading(markdown),
    }
}

/// The lines between a `---` at the start and the next one, and what comes after.
fn front_matter(markdown: &str) -> Option<(&str, &str)> {
    let first = markdown.split_inclusive('\n').next()?;
    if first.trim_end() != "---" {
        return None;
    }
    let mut end = first.len();
    for line in markdown[first.len()..].split_inclusive('\n') {
        let start = end;
        end += line.len();
        if matches!(line.trim_end(), "---" | "...") {
            return Some((&markdown[first.len()..start], &markdown[end..]));
        }
    }
    None
}

/// The `title:` of a front matter, when it is on one line.
fn matter_title(matter: &str) -> Option<String> {
    let value = matter
        .lines()
        .find_map(|line| line.strip_prefix("title:"))?;
    let value = value.trim();
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''));
    let title = match quote {
        Some(quote) => value[1..].split(quote).next().unwrap_or_default(),
        // These say that the text is on the next lines.
        None if value.starts_with(['|', '>', '#']) => "",
        None => value.split(" #").next().unwrap_or_default(),
    };
    let title = title.trim();
    (!title.is_empty()).then(|| title.to_string())
}

fn first_heading(markdown: &str) -> Option<String> {
    let mut fence: Option<(char, usize)> = None;
    for line in markdown.lines() {
        let line = line.trim();
        let mark = line.chars().next().filter(|c| matches!(c, '`' | '~'));
        let mark = mark.map(|mark| {
            let rest = line.trim_start_matches(mark);
            (mark, line.len() - rest.len(), rest)
        });
        if let Some((open, length)) = fence {
            // Only one that is as long and has nothing after it closes a fence.
            if mark.is_some_and(|(mark, count, rest)| {
                mark == open && count >= length && rest.is_empty()
            }) {
                fence = None;
            }
            continue;
        }
        if let Some((mark, count, rest)) = mark {
            // Code in a line can begin with three marks, too.
            if count >= 3 && !(mark == '`' && rest.contains('`')) {
                fence = Some((mark, count));
            }
            continue;
        }
        let text = line.trim_start_matches('#');
        let level = line.len() - text.len();
        let is_heading = (1..=6).contains(&level) && text.starts_with([' ', '\t']);
        let text = text.trim_end_matches('#').trim();
        if is_heading && !text.is_empty() {
            return Some(text.to_string());
        }
    }
    None
}

/// The content type for a document of this kind.
#[must_use]
pub const fn office_type(kind: OfficeKind) -> &'static str {
    match kind {
        OfficeKind::Word => WORD_TYPE,
        OfficeKind::Slides => SLIDES_TYPE,
    }
}

/// What `mf_fetch` calls a document of this content type: `text`, `word` or
/// `slides`. `None` for a page and all else.
#[must_use]
pub fn document_page_type(content_type: &str) -> Option<&'static str> {
    match essence(content_type).as_str() {
        WORD_TYPE => Some("word"),
        SLIDES_TYPE => Some("slides"),
        "text/x-markdown" | MARKDOWN_TYPE | PLAIN_TYPE => Some("text"),
        _ => None,
    }
}
