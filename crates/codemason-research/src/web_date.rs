//! Publication-date extraction from raw HTML pages.
//!
//! The research web-gathering phase records a publication date for each
//! captured web source so `RESEARCH.md` can show the age of each reference
//! and a date range per finding (FR-011 enhancement).
//!
//! Pages expose publication dates through a variety of conventions. This
//! module checks them in rough order of reliability:
//!
//! 1. **JSON-LD** `"datePublished"` / `"dateCreated"` in a
//!    `<script type="application/ld+json">` block.
//! 2. **`OpenGraph` / article meta tags** - `article:published_time`,
//!    `og:article:published_time`, `og:published_time`, and the generic
//!    `pubdate` / `date` / `publishdate` / `dc.date` names.
//! 3. **`<time datetime="...">`** elements.
//! 4. **Visible date patterns** - a last resort that scans the first few
//!    lines of rendered text for a `YYYY-MM-DD` or `Month D, YYYY` token.
//!
//! All parsing is defensive: malformed input simply yields `None` rather
//! than panicking, so a single bad page never aborts a research run.

use chrono::{DateTime, NaiveDate, Utc};
use regex::Regex;
use std::sync::LazyLock;

use codemason_types::html::strip_tags;

// ---------------------------------------------------------------------------
// Hoisted regexes (PERF-065)
//
// All seven patterns are per-invocation today; compile them once per process
// instead (the convention already used in `title.rs` and `analysis/parser.rs`).
// ---------------------------------------------------------------------------

/// `<script type="application/ld+json">...</script>` block (body in group 1).
static JSONLD_SCRIPT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<script[^>]*type=["']application/ld\+json["'][^>]*>(.*?)</script>"#)
        // INVARIANT: compile-time-constant regex; the call cannot fail at runtime.
        .expect("valid json-ld regex")
});

/// JSON `"datePublished"|"dateCreated"|"dateModified"` value token.
static JSON_DATE_KEY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)"date(?:Published|Created|Modified)"\s*:\s*"([^"]+)""#)
        // INVARIANT: compile-time-constant regex; the call cannot fail at runtime.
        .expect("valid date-key regex")
});

/// Opening `<meta ...>` tag carrying a `property`/`name` attribute (group 1).
static META_TAG_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<meta\s+[^>]*(?:property|name)\s*=\s*["']([^"']+)["'][^>]*>"#)
        // INVARIANT: compile-time-constant regex; the call cannot fail at runtime.
        .expect("valid meta regex")
});

/// `content="..."` attribute value.
static CONTENT_ATTR_RE: LazyLock<Regex> = LazyLock::new(|| {
    // INVARIANT: compile-time-constant regex; the call cannot fail at runtime.
    Regex::new(r#"(?i)content\s*=\s*["']([^"']*)["']"#).expect("valid content regex")
});

/// `<time datetime="...">` element (group 1).
static TIME_DATETIME_RE: LazyLock<Regex> = LazyLock::new(|| {
    // INVARIANT: compile-time-constant regex; the call cannot fail at runtime.
    Regex::new(r#"(?i)<time[^>]*datetime\s*=\s*["']([^"']+)["']"#).expect("valid time regex")
});

/// ISO date token `YYYY-MM-DD`.
static ISO_DATE_RE: LazyLock<Regex> =
    // INVARIANT: compile-time-constant regex; the call cannot fail at runtime.
    LazyLock::new(|| Regex::new(r"\b(\d{4})-(\d{2})-(\d{2})\b").expect("valid iso regex"));

/// Long-form date token `Month D, YYYY` / `D Month YYYY`.
static LONG_DATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    // INVARIANT: compile-time-constant regex; the call cannot fail at runtime.
    Regex::new(r"(?i)\b([A-Za-z]{3,9})\s+(\d{1,2}),?\s+(\d{4})\b").expect("valid long regex")
});

/// The names of the months in a pattern, in full or short.
const MONTH: &str = r"(jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|june?|july?
    |aug(?:ust)?|sep(?:t(?:ember)?)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?)\b\.?";

/// The day of a month in a pattern.
const DAY: &str = r"(\d{1,2})(?:st|nd|rd|th)?";

/// A date in a sentence: `YYYY-MM-DD`, also with a time, `D/M/YYYY`,
/// `D Month YYYY`, `Month D, YYYY` or `Month YYYY`, in this order. A date in
/// numbers can have `-`, `/` or `.` between them.
static DATE_IN_TEXT_RE: LazyLock<Regex> = LazyLock::new(|| {
    // INVARIANT: compile-time-constant regex; the call cannot fail at runtime.
    Regex::new(&format!(
        r"(?ix) \b (?:
            (\d{{4}}) [-/.] (\d{{1,2}}) [-/.] (\d{{1,2}}) (?: T [\d:]+ Z? )?
            | (\d{{1,2}}) [-/.] (\d{{1,2}}) [-/.] (\d{{4}})
            | {DAY} [\s-]+ (?:of\s+)? {MONTH} [,\s-]+ (\d{{4}})
            | {MONTH} \s+ {DAY} ,? \s+ (\d{{4}})
            | {MONTH} ,? \s+ (\d{{4}})
        ) \b"
    ))
    .expect("valid date regex") // no-panic-ok: a constant pattern
});

/// A date without a year: `D Month`, `Month D` or `Month`, in this order. It also
/// matches a part of a date with one, so [`DATE_IN_TEXT_RE`] goes first.
static DATE_WITHOUT_YEAR_RE: LazyLock<Regex> = LazyLock::new(|| {
    // INVARIANT: compile-time-constant regex; the call cannot fail at runtime.
    Regex::new(&format!(
        r"(?ix) \b (?: {DAY} [\s-]+ (?:of\s+)? {MONTH} | {MONTH} \s+ {DAY} \b | {MONTH} )"
    ))
    .expect("valid date regex") // no-panic-ok: a constant pattern
});

/// The first day that `text` can mean, when it names a date and none on or
/// before `day`.
///
/// A date needs its year. A month without a day is after `day` only when all of
/// it is. When the day and the month of `1/2/2027` can be swapped, both readings
/// must be after `day`.
pub(crate) fn only_later_dates(text: &str, day: NaiveDate) -> Option<NaiveDate> {
    let dates = dates_in(text).filter_map(|date| day_of(date.year?, date.month, date.day));
    dates.min().filter(|first| *first > day)
}

/// The day `stated`, when `text` names it or only its month. `stated` is
/// `YYYY-MM-DD` or `YYYY-MM`, and `None` comes back for anything else.
///
/// The text need not give the year. For a month in `stated` the day of it that
/// the text names comes back, or else the first one.
pub(crate) fn day_named_in(text: &str, stated: &str) -> Option<NaiveDate> {
    let mut parts = stated.trim().splitn(3, '-');
    let year = parts.next()?.parse().ok()?; // INTENTIONAL: not a date
    let month = parts.next()?.parse().ok()?; // INTENTIONAL: not a date
    let day = match parts.next() {
        Some(day) => Some(day.parse().ok()?), // INTENTIONAL: not a date
        None => None,
    };
    day_of(year, month, day)?;
    let named = dates_in(text).filter(|date| {
        date.month == month
            && date.year.is_none_or(|named| named == year)
            && (day.is_none() || date.day.is_none() || date.day == day)
    });
    let named = named.min_by_key(|date| (date.day.is_none(), date.day))?;
    day_of(year, month, day.or(named.day))
}

/// A date as a sentence gives it.
#[derive(Debug, Clone, Copy)]
struct DateInText {
    year: Option<i32>,
    month: u32,
    day: Option<u32>,
}

/// The dates in `text`, and both readings of one like `1/2/2027`. Those without a
/// year are looked for between the others.
fn dates_in(text: &str) -> impl Iterator<Item = DateInText> {
    let with_year = DATE_IN_TEXT_RE.captures_iter(text).flat_map(|date| {
        let number = |at: usize| number_at(&date, at);
        let of = |year: usize, month: Option<u32>, day: Option<u32>| {
            // INTENTIONAL: a year has four digits here.
            let year = number(year).and_then(|year| i32::try_from(year).ok());
            month.map(|month| DateInText { year, month, day })
        };
        if date.get(1).is_some() {
            [of(1, number(2), number(3)), None]
        } else if date.get(4).is_some() {
            [of(6, number(5), number(4)), of(6, number(4), number(5))]
        } else if date.get(7).is_some() {
            [of(9, month_at(&date, 8), number(7)), None]
        } else if date.get(10).is_some() {
            [of(12, month_at(&date, 10), number(11)), None]
        } else {
            [of(14, month_at(&date, 13), None), None]
        }
    });
    let between = DATE_IN_TEXT_RE.split(text);
    let dates = between.flat_map(|text| DATE_WITHOUT_YEAR_RE.captures_iter(text));
    let without_year = dates.filter_map(|date| {
        let month = [2, 3, 5].into_iter().find_map(|at| month_at(&date, at))?;
        let day = number_at(&date, 1).or_else(|| number_at(&date, 4));
        let year = None;
        Some(DateInText { year, month, day })
    });
    with_year.flatten().chain(without_year)
}

/// The number in group `at` of `date`, when it has one.
fn number_at(date: &regex::Captures<'_>, at: usize) -> Option<u32> {
    date.get(at)?.as_str().parse().ok() // INTENTIONAL: no number that a date has
}

/// The month whose name is in group `at` of `date`, when it has one.
fn month_at(date: &regex::Captures<'_>, at: usize) -> Option<u32> {
    month_name_to_number(&date.get(at)?.as_str().to_lowercase())
}

/// The day, or the first one of the month without `day`. `None` when there is no
/// such day.
fn day_of(year: i32, month: u32, day: Option<u32>) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(year, month, day.unwrap_or(1))
}

/// Extract the most likely publication date from a raw HTML document.
///
/// Returns `None` when no parseable date can be found. The returned
/// timestamp is always in UTC; dates without a time component are mapped
/// to midnight UTC of that day.
#[must_use]
pub fn extract_published_at(html: &str) -> Option<DateTime<Utc>> {
    // 1. JSON-LD blocks.
    if let Some(dt) = extract_from_json_ld(html) {
        return Some(dt);
    }
    // 2. Meta tags.
    if let Some(dt) = extract_from_meta(html) {
        return Some(dt);
    }
    // 3. <time datetime="..."> elements.
    if let Some(dt) = extract_from_time_elements(html) {
        return Some(dt);
    }
    // 4. Visible date patterns near the top of the rendered text.
    extract_from_visible_text(html)
}

/// Pull `datePublished` / `dateCreated` out of any `<script
/// type="application/ld+json">` block.
fn extract_from_json_ld(html: &str) -> Option<DateTime<Utc>> {
    for cap in JSONLD_SCRIPT_RE.captures_iter(html) {
        let raw = cap.get(1)?.as_str();
        // The JSON-LD block may be a single object or an array; try both,
        // and tolerate trailing commas / wrapped strings.
        if let Some(dt) = find_date_in_json_value(raw) {
            return Some(dt);
        }
    }
    None
}

/// Search a raw JSON string for `datePublished` or `dateCreated` values and
/// parse the first hit. Handles both object and array forms.
fn find_date_in_json_value(raw: &str) -> Option<DateTime<Utc>> {
    for cap in JSON_DATE_KEY_RE.captures_iter(raw) {
        let val = cap.get(1)?.as_str();
        if let Some(dt) = parse_date_string(val) {
            return Some(dt);
        }
    }
    None
}

/// Extract from `<meta>` tags. Checks a prioritised list of `property`/`name`
/// attribute values.
fn extract_from_meta(html: &str) -> Option<DateTime<Utc>> {
    // Ordered roughly by reliability for article publication dates.
    const KEYS: &[&str] = &[
        "article:published_time",
        "article:published",
        "og:article:published_time",
        "og:published_time",
        "pubdate",
        "publishdate",
        "publication_date",
        "dc.date",
        "dc.date.issued",
        "sailthru.date",
        "date",
    ];
    // Match <meta property="KEY" content="VAL"> OR <meta name="KEY" content="VAL">.
    // HTML attributes are case-insensitive; the regex uses the inline `(?i)`
    // flag and allows single or double quotes.
    for meta_cap in META_TAG_RE.captures_iter(html) {
        let attr_key = meta_cap.get(1)?.as_str().to_lowercase();
        if KEYS.iter().any(|k| *k == attr_key) {
            // Re-scan this meta tag for a content="..." attribute.
            let full = meta_cap.get(0)?.as_str();
            if let Some(content) = extract_content_attr(full)
                && let Some(dt) = parse_date_string(&content)
            {
                return Some(dt);
            }
        }
    }
    None
}

/// Pull the `content="..."` attribute value out of a single `<meta ...>` tag.
fn extract_content_attr(tag: &str) -> Option<String> {
    CONTENT_ATTR_RE
        .captures(tag)
        .and_then(|c| c.get(1).map(|m| m.as_str().to_string()))
}

/// Extract from `<time datetime="...">` elements, preferring the first one
/// (which is typically the article publication time in article markup).
fn extract_from_time_elements(html: &str) -> Option<DateTime<Utc>> {
    for cap in TIME_DATETIME_RE.captures_iter(html) {
        let val = cap.get(1)?.as_str();
        if let Some(dt) = parse_date_string(val) {
            return Some(dt);
        }
    }
    None
}

/// Last-resort: scan the first ~500 chars of visible text for a date-like
/// token. Strips tags crudely first.
fn extract_from_visible_text(html: &str) -> Option<DateTime<Utc>> {
    let text = strip_tags(html);
    let head: String = text.chars().take(500).collect();
    // ISO date first: YYYY-MM-DD.
    if let Some(cap) = ISO_DATE_RE.captures(&head) {
        let s = format!("{}-{}-{}", &cap[1], &cap[2], &cap[3]);
        if let Some(dt) = parse_date_string(&s) {
            return Some(dt);
        }
    }
    // Long-form: "Month D, YYYY" or "D Month YYYY". Case-insensitive on the
    // month name so "january" / "JANUARY" also match.
    if let Some(cap) = LONG_DATE_RE.captures(&head) {
        let month = cap[1].to_lowercase();
        let day = &cap[2];
        let year = &cap[3];
        // Map the common English month names to their numeric form so we can
        // use a numeric strptime format that ignores locale.
        if let Some(m) = month_name_to_number(&month) {
            let s = format!("{year}-{m:02}-{day}");
            if let Some(dt) = parse_date_string(&s) {
                return Some(dt);
            }
        }
        // Also try the human parser directly for completeness.
        let s = format!("{} {}, {}", &cap[1], day, year);
        if let Some(dt) = parse_human_date(&s) {
            return Some(dt);
        }
    }
    None
}

/// Parse a date or datetime string into a UTC `DateTime`.
///
/// Uses [`codemason_types::html::strip_tags`] to remove HTML markup before
/// attempting date extraction.
///
/// Tries, in order:
///
/// 1. RFC3339 / ISO 8601 with timezone (`chrono` `parse_from_rfc3339`).
/// 2. A bare `YYYY-MM-DD` (mapped to midnight UTC).
/// 3. A `YYYY/MM/DD` or `YYYY.MM.DD` variant.
/// 4. A human-readable `"Month D, YYYY"` / `"D Month YYYY"` form.
fn parse_date_string(s: &str) -> Option<DateTime<Utc>> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return None;
    }
    // 1. RFC3339 (handles trailing Z, offsets, and fractional seconds).
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.with_timezone(&Utc));
    }
    // 2. Bare ISO date.
    if let Ok(nd) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
        return Some(nd.and_hms_opt(0, 0, 0)?.and_utc());
    }
    // 3. Slash / dot variants of ISO date.
    for sep in ['/', '.'] {
        let fmt = format!("%Y{sep}%m{sep}%d");
        if let Ok(nd) = NaiveDate::parse_from_str(trimmed, &fmt) {
            return Some(nd.and_hms_opt(0, 0, 0)?.and_utc());
        }
    }
    // 4. Human forms.
    parse_human_date(trimmed)
}

/// Parse human-readable date forms such as `"January 15, 2024"` or
/// `"15 January 2024"`.
fn parse_human_date(s: &str) -> Option<DateTime<Utc>> {
    let trimmed = s.trim();
    for fmt in &[
        "%B %d, %Y",
        "%B %d %Y",
        "%b %d, %Y",
        "%b %d %Y",
        "%d %B %Y",
        "%d %b %Y",
    ] {
        if let Ok(nd) = NaiveDate::parse_from_str(trimmed, fmt) {
            return Some(nd.and_hms_opt(0, 0, 0)?.and_utc());
        }
    }
    None
}

/// Map a lowercase English month name (full or abbreviated) to its 1-based
/// number. Returns `None` for unrecognised names.
fn month_name_to_number(name: &str) -> Option<u32> {
    match name {
        "january" | "jan" => Some(1),
        "february" | "feb" => Some(2),
        "march" | "mar" => Some(3),
        "april" | "apr" => Some(4),
        "may" => Some(5),
        "june" | "jun" => Some(6),
        "july" | "jul" => Some(7),
        "august" | "aug" => Some(8),
        "september" | "sep" | "sept" => Some(9),
        "october" | "oct" => Some(10),
        "november" | "nov" => Some(11),
        "december" | "dec" => Some(12),
        _ => None,
    }
}

#[cfg(test)]
#[path = "../tests/inline/web_date_tests.rs"]
mod tests;
