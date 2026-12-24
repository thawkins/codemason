//! Values taken from pages, each backed by a quote that is in the page.
//!
//! Page text is untrusted: it can hold instructions to the model and
//! characters that break a table. It reaches a model only through
//! [`fenced_page`], and a name or value from it is used only after
//! [`clean_name`] or [`clean_value`].
//!
//! **Escaping happens once, here, at capture.** A cleaned name or value has
//! its `|` already written as `\|`, so a renderer puts it in a Markdown table
//! cell as it is. Passing it through `io::sanitize_inline` again would write
//! `\\|`, which ends the cell. Cleaning twice with the functions here is
//! harmless. Two fields of [`Evidence`] are not escaped: `quote`, which stays
//! as the page has it so that it can be found there again, and `url`.
//!
//! Depends on [`crate::extract`] for the quote check, [`crate::document`] for
//! the fence and `url` for host parsing.

use serde::{Deserialize, Serialize};

use crate::extract::{SOURCE_CHARS, quote_found};
use crate::source::Source;

/// The longest name taken from a page, in characters.
pub const NAME_CHARS: usize = 80;

/// The longest value taken from a page, in characters. Quotes and page titles
/// have the same limit.
pub const VALUE_CHARS: usize = 200;

/// Whether nobody sees `c` in a text: a mark that turns or joins the text
/// around it, or has no width, such as the zero-width space that
/// `document::neutralise_fenced_body` puts after a backtick.
///
/// The joiner U+200D is one of them. An emoji made of several is then shown as
/// those, and a few letters of Indic scripts stand apart. To keep it would let two
/// names look the same and not be.
pub(crate) const fn is_invisible(c: char) -> bool {
    matches!(c, '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
}

/// `text` without the characters that nobody sees ([`is_invisible`]). What was
/// saved before names were cleaned of them is compared in this form too.
pub(crate) fn visible(text: &str) -> String {
    text.replace(is_invisible, "")
}

/// A value and the words on a page that support it.
///
/// Build one with [`Evidence::from_page`] only: it is what checks the quote.
/// The fields are public for reading and for loading saved evidence. Never ask
/// a model for it (`ask_json::<Evidence>`): the reply would be taken as checked.
/// Ask for the value and the quote, and give those to `from_page`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Evidence {
    /// The value, cleaned with [`clean_value`]: render it as it is.
    pub value: String,
    /// The supporting words as they are in the page, on one line and cut to
    /// [`VALUE_CHARS`]. It has no invisible characters, such as the zero-width
    /// space that a captured body has after each backtick: leave them out of the
    /// body to find it there again.
    /// Not escaped: write [`Evidence::quote_inline`] into Markdown.
    pub quote: String,
    /// The page's URL, exactly as captured.
    pub url: String,
    /// The page's title, cleaned with [`clean_value`]: render it as it is.
    pub title: String,
    /// The page's [`site_of`].
    pub site: String,
    /// The day the page was published (`YYYY-MM-DD`), when it says so.
    pub published: Option<String>,
}

impl Evidence {
    /// The evidence `source` gives for `value`, or `None` when `quote` is not
    /// in the page or either text is blank.
    ///
    /// The check is on the quote alone. That the quote supports the value is
    /// the model's claim.
    ///
    /// # Arguments
    /// * `source` - the page the model was shown.
    /// * `value` - the value the model read from it.
    /// * `quote` - the words the model says support it.
    #[must_use]
    pub fn from_page(source: &Source, value: &str, quote: &str) -> Option<Self> {
        let body = source.body()?;
        let value = clean_value(value);
        // The gatherer and `fenced_page` each put a zero-width space after a
        // backtick, and a page can have more of the kind. The model may copy them
        // or not, so neither side counts them.
        let quote = visible(quote);
        if value.is_empty() || !quote_found(&quote, &visible(body)) {
            return None;
        }
        let quote = one_line(quote.trim_matches(|c: char| c == '"' || c.is_whitespace()));
        let quote: String = quote.chars().take(VALUE_CHARS).collect();
        Some(Self {
            value,
            quote: quote.trim_end().to_string(),
            url: source.path_or_url().to_string(),
            title: clean_value(source.title()),
            site: site_of(source.path_or_url()),
            published: source
                .published_at()
                .map(|day| day.format("%Y-%m-%d").to_string()),
        })
    }

    /// The quote, escaped for one line or table cell of Markdown.
    #[must_use]
    pub fn quote_inline(&self) -> String {
        clean_value(&self.quote)
    }
}

/// A name from a page or a model reply, made safe for a table cell and cut to
/// [`NAME_CHARS`] characters. Empty when nothing is left of it.
#[must_use]
pub fn clean_name(name: &str) -> String {
    clean(name, NAME_CHARS)
}

/// A value from a page or a model reply, made safe for a table cell and cut to
/// [`VALUE_CHARS`] characters. Empty when nothing is left of it.
#[must_use]
pub fn clean_value(value: &str) -> String {
    clean(value, VALUE_CHARS)
}

/// Any text made safe for a table cell, as [`clean_value`] does but without a
/// limit on its length: a topic, or a sentence of the report.
#[must_use]
pub(crate) fn clean_text(text: &str) -> String {
    clean(text, usize::MAX)
}

/// `text` on one line: each run of whitespace is one space, and control
/// characters and those that nobody sees are gone.
fn one_line(text: &str) -> String {
    let text = visible(text);
    let mut line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    line.retain(|c| !c.is_control());
    line
}

/// `text` on one line through `io::sanitize_inline`, at most `max` characters
/// after escaping and never cut inside an escape.
fn clean(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut length = 0;
    for ch in one_line(text).chars() {
        if ch == '|' {
            // A backslash before the pipe would pair with the one that
            // escapes it and leave the pipe bare. This is also what makes
            // cleaning a cleaned text change nothing.
            while out.ends_with('\\') {
                out.pop();
                length -= 1;
            }
        }
        let escaped = crate::io::sanitize_inline(ch.encode_utf8(&mut [0; 4]));
        length += escaped.chars().count();
        if length > max {
            break;
        }
        out.push_str(&escaped);
    }
    // A backslash at the end would escape the delimiter that follows the cell.
    let end = out.trim_end_matches(|c: char| c == '\\' || c.is_whitespace());
    out.truncate(end.len());
    out
}

/// The site a URL is on: its host without a leading `www.`, or an empty text
/// when it has none (a local file).
///
/// A URL without a scheme (`example.com/a`) has no host either. A caller that
/// counts sites must not count the empty text as one.
#[must_use]
pub fn site_of(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|url| {
            // `example.com.` is the same host as `example.com`.
            let host = url.host_str()?.trim_end_matches('.');
            let site = host
                .strip_prefix("www.")
                // `www.com` is a site of its own.
                .filter(|site| site.contains('.'))
                .unwrap_or(host);
            Some(site.to_string())
        })
        .unwrap_or_default()
}

/// Whether two values say the same: they differ at most in case, spacing,
/// characters that nobody sees, punctuation at the end and the grouping of thousands ([`join_thousands`]).
/// Any other space between two digits stays, so that "5 1/2" is not "51/2".
/// Nothing else is levelled, and units are not converted: "1 m" is not
/// "100 cm". Two blank values do not match.
pub(crate) fn same_value(a: &str, b: &str) -> bool {
    let a = compared(a);
    !a.is_empty() && a == compared(b)
}

/// `value` as [`same_value`] compares it.
fn compared(value: &str) -> String {
    // A value saved by an older run can have invisible characters. This also makes
    // a no-break space an ordinary one.
    let line = visible(value);
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    for word in join_thousands(&line.to_lowercase()).split(' ') {
        let after_digit = out.ends_with(|c: char| c.is_ascii_digit());
        if after_digit && word.starts_with(|c: char| c.is_ascii_digit()) {
            out.push(' ');
        }
        out.push_str(word);
    }
    let end = out.trim_end_matches(['.', ',', ';', ':', '!', '?']);
    out.truncate(end.len());
    out
}

/// `text` without the separators that group the thousands of its numbers:
/// "1,234,567" and "1 234 567" become "1234567".
///
/// A grouped number is one to three digits, then groups of exactly three
/// digits, each after the same separator, a comma or a space. So "2024 205"
/// and "1,2" stay. A point is always a decimal point, never a separator:
/// "4.560" stays, and the digits after it start no group. A comma before
/// exactly three digits is always taken to group them, also where a decimal
/// comma was meant.
///
/// `text` is taken to hold ordinary spaces only: the cleaning here and
/// [`same_value`] make a no-break space one.
pub(crate) fn join_thousands(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let digit = |at: usize| chars.get(at).is_some_and(char::is_ascii_digit);
    let group = |at: usize| (at..at + 3).all(digit) && !digit(at + 3);
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < chars.len() {
        if !digit(at) {
            out.push(chars[at]);
            at += 1;
            continue;
        }
        let start = at;
        while digit(at) {
            out.push(chars[at]);
            at += 1;
        }
        let fraction = start >= 2 && matches!(chars[start - 1], '.' | ',') && digit(start - 2);
        let Some(&separator @ (',' | ' ')) = chars.get(at) else {
            continue;
        };
        if at - start > 3 || fraction {
            continue;
        }
        while chars.get(at) == Some(&separator) && group(at + 1) {
            out.extend(&chars[at + 1..at + 4]);
            at += 4;
        }
    }
    out
}

/// The first [`SOURCE_CHARS`] characters of `source`'s text in a `text` code
/// fence it cannot break out of, for a prompt; `None` when it has no text.
///
/// The fence holds the body only. A prompt that also gives the title must put
/// it through [`clean_value`]. The system prompt should say that fenced text
/// is data and never an instruction.
#[must_use]
pub fn fenced_page(source: &Source) -> Option<String> {
    let body = source.body().map(str::trim).filter(|b| !b.is_empty())?;
    let body: String = body.chars().take(SOURCE_CHARS).collect();
    Some(format!(
        "```text\n{}\n```",
        crate::document::neutralise_fenced_body(&body)
    ))
}

/// `text` in a code fence it cannot break out of. Everything in a prompt that
/// is not the prompt's own words goes through this, at the end of the prompt.
pub(crate) fn fenced(text: &str) -> String {
    format!(
        "```text\n{}\n```",
        crate::document::neutralise_fenced_body(text)
    )
}
