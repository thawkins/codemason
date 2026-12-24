//! Writing text of pages, the user and the model into Markdown.
//!
//! [`plain`] is what keeps such a text plain, whatever Markdown or HTML is in
//! it. [`references_table`] is the numbered table of sources that export, Ask
//! and the viewer read.
//!
//! Depends on [`crate::recipe::evidence`] for the cleaning, [`crate::io`] for
//! defanging addresses and `pulldown-cmark` to find the code in a text.

// reason: the module is private to the crate, and CI refuses an unreachable `pub`.
#![allow(clippy::redundant_pub_crate)]

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::ops::Range;

use pulldown_cmark::{Event, Options, Parser, Tag};

use crate::io::{cloak_addresses, cloak_url};
use crate::recipe::evidence::{Evidence, clean_text};
use crate::support::{SiteType, type_of};

/// Add formatted text to `out`.
pub(super) fn put(out: &mut String, text: std::fmt::Arguments<'_>) {
    let _ = out.write_fmt(text); // INTENTIONAL: write to a String buffer is infallible
}

fn or_dash(text: String) -> String {
    if text.is_empty() {
        "-".to_string()
    } else {
        text
    }
}

/// `text` as plain text of one line or table cell, whatever is in it: nothing
/// of it is Markdown, HTML or an address that becomes a link.
///
/// A text that was cleaned at capture is not escaped twice.
pub(super) fn plain(text: &str) -> String {
    escaped(&clean_text(text), true)
}

/// `plain` for text of a page or the model in the companion, with the
/// addresses in it defanged when `cloak` is set.
pub fn page_text(text: &str, cloak: bool) -> String {
    if cloak {
        plain(&cloak_addresses(text))
    } else {
        plain(text)
    }
}

/// A cleaned text with every mark that Markdown would act on escaped.
///
/// `opens_line` says that it can be the first text of a line or list item,
/// where more marks have a meaning.
pub(super) fn escaped(text: &str, opens_line: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.char_indices().peekable();
    while let Some((at, ch)) = chars.next() {
        let before = &text[..at];
        let first = opens_line && before.is_empty();
        let after = &text[at + ch.len_utf8()..];
        let escape = match ch {
            // Cleaning wrote this one, for a pipe.
            '\\' if after.starts_with('|') => {
                out.push_str("\\|");
                chars.next();
                continue;
            }
            '\\' | '*' | '_' | '[' | ']' | '<' | '>' | '~' | '#' => true,
            // `&lt;` and `&#60;` would be read as the character they stand for.
            '&' => after
                .trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '#')
                .starts_with(';'),
            // A bare address becomes a link. This one also starts a definition.
            ':' => first || after.starts_with("//"),
            // A list, a rule or the underline of a heading.
            '-' | '+' | '=' => first && !after.starts_with(|c: char| c.is_ascii_digit()),
            // A numbered list.
            '.' | ')' => {
                opens_line
                    && !before.is_empty()
                    && before.chars().all(|c| c.is_ascii_digit())
                    && (after.is_empty() || after.starts_with(' '))
            }
            _ => false,
        };
        if escape {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// `text` as a reader sees it, without the backslashes that [`page_text`] and
/// other writers of Markdown put before a mark. What reads a line of a report back
/// uses it to show or compare the line as plain text. Code keeps its backslashes.
pub fn without_escapes(text: &str) -> String {
    let chars = marks(text).map(|mark| match mark {
        Mark::Plain(ch) | Mark::Escaped(ch) => ch,
    });
    chars.collect()
}

/// `text` with every backslash of its code blocks doubled, for a reader that takes
/// the lines one by one and so does not see that they are code.
pub(crate) fn code_blocks_as_prose(text: &str) -> Cow<'_, str> {
    let code = code_in(text);
    if !code.iter().any(|(_, is_block)| *is_block) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 64);
    let mut done = 0;
    for (range, _) in code.into_iter().filter(|(_, is_block)| *is_block) {
        out.push_str(&text[done..range.start]);
        out.push_str(&text[range.clone()].replace('\\', r"\\"));
        done = range.end;
    }
    out.push_str(&text[done..]);
    Cow::Owned(out)
}

/// A character of a Markdown text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    /// As it is written. It can be Markdown. A backslash is only itself.
    Plain(char),
    /// Written with a backslash before it, which makes it text.
    Escaped(char),
}

/// The characters of `text`. A backslash in a code span or a code block escapes
/// nothing, so it comes as a plain one.
pub(crate) fn marks(text: &str) -> impl Iterator<Item = Mark> + '_ {
    let mut code = code_in(text).into_iter().peekable();
    let mut chars = text.char_indices().peekable();
    std::iter::from_fn(move || {
        let (at, ch) = chars.next()?;
        while code.next_if(|(range, _)| range.end <= at).is_some() {}
        let in_code = code.peek().is_some_and(|(range, _)| range.start <= at);
        if !in_code && let Some((_, next)) = chars.next_if(|(_, next)| is_escape(ch, *next)) {
            return Some(Mark::Escaped(next));
        }
        Some(Mark::Plain(ch))
    })
}

/// Where the code of `text` is, in order, and whether it is a block. Only for a
/// text with a backslash: without one it makes no difference.
fn code_in(text: &str) -> Vec<(Range<usize>, bool)> {
    if !text.contains('\\') {
        return Vec::new();
    }
    // Without tables a backtick in one cell could end a span in another.
    let events = Parser::new_ext(text, Options::ENABLE_TABLES).into_offset_iter();
    let code = events.filter_map(|(event, range)| match event {
        Event::Code(_) => Some((range, false)),
        Event::Start(Tag::CodeBlock(_)) => Some((range, true)),
        _ => None,
    });
    code.collect()
}

/// Whether `ch` is a backslash that makes the mark `next` after it plain text,
/// where the text is not code. [`marks`] knows where it is.
pub(crate) fn is_escape(ch: char, next: char) -> bool {
    ch == '\\' && next.is_ascii_punctuation()
}

/// The address of a web page, safe inside a Markdown link in a table cell, or
/// `None` for anything that is not http or https.
///
/// Characters that would end the link or the cell are percent-encoded. The
/// address leads to the same page.
pub(crate) fn web_address(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?; // INTENTIONAL: not an address
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let url = url.as_str();
    // `&copy;` in an address would be read as a character.
    let entities = url.contains('&');
    let mut out = String::with_capacity(url.len());
    for ch in url.chars() {
        match ch {
            '(' | ')' | '[' | ']' | '<' | '>' | '{' | '}' | '|' | '\\' | '`' | '"' | '^' | ' ' => {
                put(&mut out, format_args!("%{:02X}", u32::from(ch)));
            }
            ';' if entities => out.push_str("%3B"),
            _ => out.push(ch),
        }
    }
    Some(out)
}

/// The rows of the sources a report cites as `[#n]`: source `n` is at `n - 1`.
///
/// # Arguments
/// * `sources` - the pages, one for each URL.
/// * `cloak` - show the addresses defanged, and none as a link.
/// * `site_types` - the types of the sites, for the last column.
pub(super) fn references_table(
    sources: &[&Evidence],
    cloak: bool,
    site_types: &BTreeMap<String, SiteType>,
) -> String {
    let mut out = String::from(
        "| # | Type | Path/URL | Title | Published | Site type |\n|---|---|---|---|---|---|\n",
    );
    for (at, source) in sources.iter().enumerate() {
        let (kind, address) = match web_address(&source.url) {
            Some(address) if cloak => ("web", cloak_url(&address)),
            Some(address) => {
                // An address has no brackets left, so the link cannot end
                // early, and inside a link it needs no guard of its own.
                let shown = escaped(&address, false).replace("\\://", "://");
                ("web", format!("[{shown}]({address})"))
            }
            None => ("other", or_dash(plain(&source.url))),
        };
        let published = source.published.as_deref().map(plain).unwrap_or_default();
        let site_type = if kind == "web" {
            type_of(site_types, &source.site).label()
        } else {
            "-"
        };
        put(
            &mut out,
            format_args!(
                "| {} | {kind} | {address} | {} | {} | {site_type} |\n",
                at + 1,
                or_dash(plain(&source.title)),
                or_dash(published),
            ),
        );
    }
    out
}
