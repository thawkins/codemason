//! The report body of a comparison.
//!
//! [`render_report`] writes the eight sections. Every text from a page, the
//! user or the model goes through `plain`, or through `cited` when it can
//! cite sources: these two are what keeps it text, whatever Markdown or HTML
//! is in it. The body can go through `document::linkify_urls` as it is.
//!
//! A source is cited as `[#n]`, the form that export and the viewer read. The
//! model writes `[n]`.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use super::score::{Comparison, Ranked, is_tie, leaders, standing};
use super::{Cell, CellState, name_key};
use crate::io::{cloak_addresses, cloak_url};
use crate::recipe::evidence::{Evidence, clean_text};
use crate::recipe::setup::Alternative;

/// The most options in one table, so that it fits a page when exported.
pub(super) const TABLE_OPTIONS: usize = 5;

/// Write the report body of `comparison`: from `## Topic` to
/// `## References Index`, without a title or frontmatter.
///
/// A sentence of the verdict that cites a source which is not in the index is
/// left out. Any comparison that can be loaded can be written: what is missing
/// is shown as missing.
#[must_use]
pub fn render_report(comparison: &Comparison) -> String {
    render(comparison, false)
}

/// [`render_report`] for a run with `--url-cloak`: the index shows the
/// addresses defanged, and none is a link.
#[must_use]
pub fn render_cloaked_report(comparison: &Comparison) -> String {
    render(comparison, true)
}

fn render(comparison: &Comparison, cloak: bool) -> String {
    let sources = comparison.sources();
    let numbers = sources
        .iter()
        .enumerate()
        .map(|(at, source)| (source.url.as_str(), at + 1))
        .collect();
    let report = Report {
        comparison,
        ranked: comparison.ranking(),
        sources,
        numbers,
        cloak,
    };
    let sections = [
        ("Topic", report.topic()),
        ("Executive Summary", report.summary()),
        ("Ranking", report.ranking()),
        ("Comparison Table", report.tables()),
        ("Alternatives", report.alternatives()),
        ("How the list was chosen", report.choice_of_list()),
        ("Conflicts and gaps", report.conflicts_and_gaps()),
        ("References Index", report.references()),
    ];
    let mut body = String::new();
    for (heading, text) in sections {
        put(
            &mut body,
            format_args!("## {heading}\n\n{}\n\n", text.trim()),
        );
    }
    body.truncate(body.trim_end().len());
    body.push('\n');
    body
}

/// Add formatted text to `out`.
fn put(out: &mut String, text: std::fmt::Arguments<'_>) {
    let _ = out.write_fmt(text); // INTENTIONAL: write to a String buffer is infallible
}

/// A comparison with what several sections need of it.
struct Report<'a> {
    comparison: &'a Comparison,
    ranked: Vec<Ranked>,
    /// Source `n` is at `n - 1`.
    sources: Vec<&'a Evidence>,
    /// The number of each source by its URL.
    numbers: HashMap<&'a str, usize>,
    /// Show addresses defanged.
    cloak: bool,
}

impl Report<'_> {
    fn topic(&self) -> String {
        let mut out = plain(&self.comparison.topic);
        if let Some(window) = &self.comparison.window {
            put(&mut out, format_args!("\n\n{window}"));
        }
        out
    }

    fn summary(&self) -> String {
        let verdict = &self.comparison.verdict;
        let mut out = plain(&standing(self.comparison, &self.ranked));
        let leaders = leaders(&self.ranked);
        let reasons: Vec<String> = verdict
            .reasons
            .iter()
            // Nothing the model says can recommend another option.
            .filter(|reason| {
                let mut top = leaders.iter();
                top.any(|leader| leader.alternative == reason.alternative)
            })
            .filter_map(|reason| {
                // A reason stands or falls whole.
                let whole =
                    kept_sentences(&reason.text, self.sources.len()) == sentences(&reason.text);
                let text = cited(&reason.text);
                (whole && !text.is_empty()).then(|| match leaders.len() {
                    1 => format!("- {text}"),
                    _ => format!(
                        "- {}: {text}",
                        plain(self.comparison.name(reason.alternative))
                    ),
                })
            })
            .collect();
        if !reasons.is_empty() {
            put(&mut out, format_args!("\n\n{}", reasons.join("\n")));
        }
        let picks: Vec<String> = verdict
            .best_for
            .iter()
            .filter_map(|pick| {
                let option = self.comparison.plan.alternatives.get(pick.alternative)?;
                let need = self.cited(pick.need.trim().trim_end_matches('.'));
                (!need.is_empty()).then(|| format!("- {need}: {}", plain(&option.name)))
            })
            .collect();
        if !picks.is_empty() {
            put(
                &mut out,
                format_args!("\n\nBest if you care most about:\n\n{}", picks.join("\n")),
            );
        }
        out
    }

    fn ranking(&self) -> String {
        let mut out =
            String::from("| Rank | Alternative | Score | Coverage |\n|---|---|---|---|\n");
        for (at, option) in self.ranked.iter().enumerate() {
            let tied = |other: &&Ranked| is_tie(option, other);
            let ahead = self.ranked[..at].iter().filter(tied).count();
            let rank = if !option.eligible {
                "-".to_string()
            } else if self.ranked.iter().filter(tied).count() > 1 {
                format!("{}=", at - ahead + 1)
            } else {
                (at + 1).to_string()
            };
            let remark = if option.eligible {
                ""
            } else {
                ", too little found to recommend"
            };
            put(
                &mut out,
                format_args!(
                    "| {rank} | {} | {} | {}{remark} |\n",
                    plain(self.comparison.name(option.alternative)),
                    option.score_text(),
                    option.coverage_text(),
                ),
            );
        }
        out.push_str(
            "\nThe score is the average of the scores per property, from 0 to 10, counted by \
             importance. Coverage is how much of the total importance has a score. An option \
             below 50% is not recommended.",
        );
        out
    }

    fn tables(&self) -> String {
        let plan = &self.comparison.plan;
        let options: Vec<usize> = (0..plan.alternatives.len()).collect();
        let tables: Vec<String> = options
            .chunks(TABLE_OPTIONS)
            .map(|options| {
                let mut out = String::from("| Property |");
                for option in options {
                    put(
                        &mut out,
                        format_args!(" {} |", plain(self.comparison.name(*option))),
                    );
                }
                put(
                    &mut out,
                    format_args!("\n|---|{}\n", "---|".repeat(options.len())),
                );
                for (at, property) in plan.properties.iter().enumerate() {
                    put(&mut out, format_args!("| {} |", plain(&property.name)));
                    for option in options {
                        let cell = self.comparison.cell(*option, at);
                        put(&mut out, format_args!(" {} |", self.cell(cell)));
                    }
                    out.push('\n');
                }
                out
            })
            .collect();
        tables.join("\n")
    }

    /// A cell of the table: what is found, how well it is backed, and the
    /// number of every source that states it.
    fn cell(&self, cell: Option<&Cell>) -> String {
        let groups = cell.map(Cell::shown_groups).unwrap_or_default();
        let (Some(cell), Some((shown, others))) = (cell, groups.split_first()) else {
            return "Not found".to_string();
        };
        // The shown value is the chosen one, not its first spelling.
        let value = cell.shown().map(|found| plain(&found.value));
        let mut out = value.unwrap_or_default();
        match cell.state {
            CellState::Single => out.push_str(" (1 source)"),
            CellState::Agreed | CellState::Conflict | CellState::Missing => {}
        }
        put(&mut out, format_args!(" {}", self.numbers_of(shown)));
        let others: Vec<String> = others
            .iter()
            .map(|group| {
                let value = group.first().map(|found| plain(&found.value));
                format!("{} {}", value.unwrap_or_default(), self.numbers_of(group))
            })
            .collect();
        if !others.is_empty() {
            put(&mut out, format_args!(" (others: {})", others.join("; ")));
        }
        out
    }

    /// `[#1] [#3]`: the sources of `found`, each once.
    fn numbers_of(&self, found: &[&Evidence]) -> String {
        let mut seen = HashSet::new();
        let numbers: Vec<String> = found
            .iter()
            .filter(|found| seen.insert(&found.url))
            .filter_map(|found| self.number(found))
            .collect();
        numbers.join(" ")
    }

    /// The citation of a source.
    fn number(&self, found: &Evidence) -> Option<String> {
        let number = self.numbers.get(found.url.as_str())?;
        Some(format!("[#{number}]"))
    }

    fn alternatives(&self) -> String {
        let mut out = String::new();
        for option in &self.ranked {
            let at = option.alternative;
            put(
                &mut out,
                format_args!("### {}\n\n", plain(self.comparison.name(at))),
            );
            let written = self.comparison.verdict.pros_cons.get(at);
            let lists = written.map(|both| [("Pros", &both.pros), ("Cons", &both.cons)]);
            for (label, texts) in lists.into_iter().flatten() {
                let items: Vec<String> = texts
                    .iter()
                    .map(|text| self.cited(text))
                    .filter(|text| !text.is_empty())
                    .map(|text| format!("- {text}\n"))
                    .collect();
                if !items.is_empty() {
                    put(&mut out, format_args!("{label}:\n\n{}\n", items.concat()));
                }
            }
            let gaps = self.gaps(at);
            if gaps.is_empty() {
                out.push_str("Every property was found.\n\n");
            } else {
                put(&mut out, format_args!("Not found: {gaps}\n\n"));
            }
        }
        out
    }

    /// The names of the properties an option has no value for, in one line.
    fn gaps(&self, option: usize) -> String {
        let properties = self.comparison.plan.properties.iter().enumerate();
        let missing: Vec<String> = properties
            .filter(|(at, _)| {
                let cell = self.comparison.cell(option, *at);
                cell.is_none_or(|cell| cell.shown().is_none())
            })
            .map(|(_, property)| plain(&property.name))
            .collect();
        missing.join(", ")
    }

    fn choice_of_list(&self) -> String {
        let plan = &self.comparison.plan;
        let mut out = format!(
            "\"Top\" was taken to mean: {}\n\nCompared:\n\n",
            plain(&plan.ranked_by)
        );
        let mut listed = HashSet::new();
        for option in &plan.alternatives {
            listed.insert(name_key(&option.name));
            put(&mut out, format_args!("- {}\n", origin(option)));
        }
        let left_out: Vec<String> = plan
            .also_seen
            .iter()
            .chain(&self.comparison.excluded)
            .filter(|option| listed.insert(name_key(&option.name)))
            .map(|option| format!("- {}\n", origin(option)))
            .collect();
        if !left_out.is_empty() {
            put(
                &mut out,
                format_args!("\nConsidered and left out:\n\n{}", left_out.concat()),
            );
        }
        let notes: Vec<String> = self
            .comparison
            .notes
            .iter()
            .map(|note| plain(note))
            .filter(|note| !note.is_empty())
            .map(|note| format!("- {note}\n"))
            .collect();
        if !notes.is_empty() {
            put(&mut out, format_args!("\nNotes:\n\n{}", notes.concat()));
        }
        out
    }

    fn conflicts_and_gaps(&self) -> String {
        let plan = &self.comparison.plan;
        let (mut conflicts, mut gaps) = (String::new(), String::new());
        for (option, alternative) in plan.alternatives.iter().enumerate() {
            let name = plain(&alternative.name);
            for (at, property) in plan.properties.iter().enumerate() {
                let groups = self
                    .comparison
                    .cell(option, at)
                    .map(Cell::shown_groups)
                    .unwrap_or_default();
                if groups.len() > 1 {
                    let values: Vec<String> = groups
                        .iter()
                        .map(|group| self.value_with_sites(group))
                        .collect();
                    put(
                        &mut conflicts,
                        format_args!(
                            "- {name}, {}: {}\n",
                            plain(&property.name),
                            values.join("; ")
                        ),
                    );
                }
            }
            let missing = self.gaps(option);
            if !missing.is_empty() {
                put(&mut gaps, format_args!("- {name}: {missing}\n"));
            }
        }
        let mut out = if conflicts.is_empty() {
            "No sources disagree on a value.\n".to_string()
        } else {
            format!(
                "Sources disagree on these values. The table shows the first one:\n\n{conflicts}"
            )
        };
        if gaps.is_empty() {
            out.push_str("\nEvery cell has a value.");
        } else {
            put(&mut out, format_args!("\nNot found:\n\n{gaps}"));
        }
        out
    }

    /// `26,000 GBP (a.com [#1], c.com [#2])`
    fn value_with_sites(&self, group: &[&Evidence]) -> String {
        let value = group.first().map(|found| plain(&found.value));
        let mut seen = HashSet::new();
        let sites: Vec<String> = group
            .iter()
            .filter(|found| seen.insert(&found.url))
            .map(|found| {
                let number = self.number(found).unwrap_or_default();
                format!("{} {number}", plain(&found.site))
                    .trim()
                    .to_string()
            })
            .collect();
        format!("{} ({})", value.unwrap_or_default(), sites.join(", "))
    }

    fn references(&self) -> String {
        if self.sources.is_empty() {
            return "No page backs a value of this comparison.".to_string();
        }
        let mut out =
            String::from("| # | Type | Path/URL | Title | Published |\n|---|---|---|---|---|\n");
        for (at, source) in self.sources.iter().enumerate() {
            let (kind, address) = match web_address(&source.url) {
                Some(address) if self.cloak => ("web", cloak_url(&address)),
                Some(address) => {
                    // An address has no brackets left, so the link cannot end
                    // early, and inside a link it needs no guard of its own.
                    let shown = escaped(&address, false).replace("\\://", "://");
                    ("web", format!("[{shown}]({address})"))
                }
                None => ("other", or_dash(plain(&source.url))),
            };
            let published = source.published.as_deref().map(plain).unwrap_or_default();
            put(
                &mut out,
                format_args!(
                    "| {} | {kind} | {address} | {} | {} |\n",
                    at + 1,
                    or_dash(plain(&source.title)),
                    or_dash(published),
                ),
            );
        }
        out
    }

    /// Text of the model with its citations as `[#n]`, without the sentences
    /// that cite a source which is not there.
    fn cited(&self, text: &str) -> String {
        cited(&kept_sentences(text, self.sources.len()).join(" "))
    }
}

fn or_dash(text: String) -> String {
    if text.is_empty() {
        "-".to_string()
    } else {
        text
    }
}

/// An option and who named it.
fn origin(option: &Alternative) -> String {
    let count = option.sites.max(option.named_by.len());
    let mut by = Vec::new();
    if option.yours {
        by.push("named by you".to_string());
    }
    if count > 0 {
        let mut sites = format!("{count} site{}", if count == 1 { "" } else { "s" });
        if !option.named_by.is_empty() {
            let names: Vec<String> = option.named_by.iter().map(|site| plain(site)).collect();
            put(&mut sites, format_args!(" ({})", names.join(", ")));
        }
        by.push(sites);
    }
    let name = plain(&option.name);
    if by.is_empty() {
        name
    } else {
        format!("{name}: {}", by.join(", "))
    }
}

/// `text` as plain text of one line or table cell, whatever is in it: nothing
/// of it is Markdown, HTML or an address that becomes a link.
///
/// A text that was cleaned at capture is not escaped twice.
fn plain(text: &str) -> String {
    escaped(&clean_text(text), true)
}

/// [`plain`] for text of a page or the model in the companion, with the
/// addresses in it defanged when `cloak` is set.
pub(crate) fn page_text(text: &str, cloak: bool) -> String {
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
fn escaped(text: &str, opens_line: bool) -> String {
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

/// [`plain`] for text of the model, with its citations as `[#n]`.
fn cited(text: &str) -> String {
    let text = clean_text(text);
    let mut out = String::with_capacity(text.len());
    for piece in pieces(&text) {
        match piece {
            Piece::Text(words) => {
                // `[#1](...)` would be a link and `[#1]:` a definition of one.
                let joins =
                    words.starts_with('(') || (words.starts_with(':') && !words.starts_with("://"));
                if !out.is_empty() && joins {
                    out.push('\\');
                }
                let opens_line = out.is_empty();
                out.push_str(&escaped(words, opens_line));
            }
            Piece::Citation(numbers) => {
                let numbers: Vec<String> = numbers.iter().map(|n| format!("[#{n}]")).collect();
                if out.ends_with(']') {
                    out.push(' ');
                }
                out.push_str(&numbers.join(" "));
            }
        }
    }
    out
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

/// A part of a sentence of the model.
enum Piece<'a> {
    Text(&'a str),
    /// The sources of a `[n]`; 0 for a number that can be no source.
    Citation(Vec<usize>),
}

/// `text` in words and citations.
fn pieces(text: &str) -> Vec<Piece<'_>> {
    let mut pieces = Vec::new();
    // Where the words that are not yet in `pieces` start.
    let mut words = 0;
    for (open, _) in text.match_indices('[') {
        let rest = &text[open + 1..];
        let Some(close) = rest.find(']') else {
            break;
        };
        if let Some(numbers) = citation(&rest[..close]) {
            if words < open {
                pieces.push(Piece::Text(&text[words..open]));
            }
            pieces.push(Piece::Citation(numbers));
            words = open + 1 + close + 1;
        }
    }
    if words < text.len() {
        pieces.push(Piece::Text(&text[words..]));
    }
    pieces
}

/// The sources named between the brackets of `[1]`, `[#1]`, `[1, 3]` and
/// `[1-3]`; `None` when it is something else.
fn citation(inside: &str) -> Option<Vec<usize>> {
    /// The most sources one range can stand for.
    const LONGEST_RANGE: usize = 50;
    let marks = |c: char| matches!(c, '#' | ',' | ';' | '-' | '\u{2013}' | ' ');
    if !inside.contains(|c: char| c.is_ascii_digit())
        || !inside.chars().all(|c| c.is_ascii_digit() || marks(c))
    {
        return None;
    }
    // A number too long to read is no source.
    let number = |text: &str| text.trim_matches([' ', '#']).parse().unwrap_or(0);
    let mut numbers = Vec::new();
    for part in inside
        .split([',', ';'])
        .filter(|part| !part.trim().is_empty())
    {
        match part.split_once(['-', '\u{2013}']) {
            None => numbers.push(number(part)),
            Some((from, to)) => match (number(from), number(to)) {
                (from, to) if from <= to && to - from < LONGEST_RANGE => numbers.extend(from..=to),
                _ => numbers.push(0),
            },
        }
    }
    Some(numbers)
}

/// The sources `text` cites, and its words without the citations.
pub(super) fn citations(text: &str) -> (Vec<usize>, String) {
    let (mut cited, mut words) = (Vec::new(), String::new());
    for piece in pieces(text) {
        match piece {
            Piece::Text(text) => words.push_str(text),
            // Keeps the numbers on both sides of it apart.
            Piece::Citation(numbers) => {
                cited.extend(numbers);
                words.push('|');
            }
        }
    }
    (cited, words)
}

/// The sentences of `text` that cite only sources 1 to `known`, or none.
fn kept_sentences(text: &str, known: usize) -> Vec<&str> {
    let mut kept = sentences(text);
    kept.retain(|sentence| {
        let (cited, _) = citations(sentence);
        cited.iter().all(|number| (1..=known).contains(number))
    });
    kept
}

/// `text` in sentences. A citation after the full stop belongs to the sentence
/// before it. A point before a small letter or a digit ends no sentence, so
/// "approx. 500 l" stays whole.
pub(super) fn sentences(text: &str) -> Vec<&str> {
    const CLOSING: [char; 8] = ['.', '!', '?', '"', '\'', ')', '\u{201d}', '\u{2019}'];
    let mut sentences = Vec::new();
    let (mut start, mut from) = (0, 0);
    while let Some(found) = text[from..].find(['.', '!', '?', '\n']) {
        let mark = from + found;
        from = mark + 1;
        let mut rest = text[from..].trim_start_matches(CLOSING);
        while let Some(after) = after_citation(rest) {
            rest = after;
        }
        let apart = rest.is_empty() || rest.starts_with(char::is_whitespace);
        let goes_on = rest
            .trim_start()
            .starts_with(|c: char| c.is_lowercase() || c.is_ascii_digit());
        if text[mark..].starts_with('\n') || (apart && !goes_on) {
            from = text.len() - rest.len();
            sentences.push(text[start..from].trim());
            start = from;
        }
    }
    sentences.push(text[start..].trim());
    sentences.retain(|sentence| !sentence.is_empty());
    sentences
}

/// What follows the citation that `text` starts with, if it does.
fn after_citation(text: &str) -> Option<&str> {
    let (inside, after) = text.trim_start().strip_prefix('[')?.split_once(']')?;
    citation(inside).map(|_| after)
}
