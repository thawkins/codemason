//! Site (domain) filters for web gathering (`--site`, `--exclude-site`,
//! `--prefer-sites`).
//!
//! A run may name the sites it wants material from and the sites it never
//! wants. The filter is applied to each search hit before it is fetched (see
//! [`crate::web_gatherer::WebGatherer::with_domain_filter`]):
//!
//! - **exclude** - a hit whose host is, or is a subdomain of, an excluded site
//!   is dropped. Exclusion always wins over inclusion.
//! - **include, restrict mode** (the default) - only hits from an included
//!   site are kept, and every decomposed query gets a `site:` hint so the
//!   search engines return material from those sites in the first place.
//!   Without the hint an engine is free to return an all-off-site result set
//!   that the post-search filter then discards wholesale.
//! - **include, prefer mode** - hits from other sites are still kept, but hits
//!   from an included site skip the lexical title/snippet pre-filter, the same
//!   trust the gatherer already gives engine-ranked scholarly hits. No query
//!   hint is added, so the result set is not narrowed.
//!
//! Matching is by host suffix on a label boundary: `example.com` matches
//! `example.com` and `docs.example.com`, never `badexample.com`. A leading
//! `www.` on either side is ignored. Entries may be written as bare hosts or
//! as URLs (`https://example.com/path`); only the host is kept.
//!
//! Depends only on `url` for host parsing.

use serde::{Deserialize, Serialize};

/// The outcome of checking one URL against a [`DomainFilter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DomainDecision {
    /// The URL is admitted and has no special standing.
    Allowed,
    /// The URL is from an included site in prefer mode: keep it and let it
    /// skip the lexical relevance pre-filter.
    Preferred,
    /// The URL is dropped: its site is excluded, or restrict mode is on and
    /// its site is not one of the included sites.
    Rejected,
}

/// Include / exclude site lists for one research run.
///
/// The default filter is empty and admits every URL, so a run that sets no
/// site flags behaves exactly as before the filter existed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomainFilter {
    /// Sites material should come from (`--site`). Empty means "any site".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<String>,
    /// Sites material must never come from (`--exclude-site`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
    /// `--prefer-sites`: favour the included sites instead of restricting the
    /// run to them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prefer: bool,
}

impl DomainFilter {
    /// Build a filter from raw include and exclude entries, normalising each
    /// entry to a bare lower-case host and dropping blanks and duplicates.
    ///
    /// # Arguments
    /// * `include` - included sites, as hosts or URLs.
    /// * `exclude` - excluded sites, as hosts or URLs.
    /// * `prefer` - `true` to favour rather than restrict to `include`.
    ///
    /// # Returns
    /// The normalised filter.
    #[must_use]
    pub fn new<I, E, S, T>(include: I, exclude: E, prefer: bool) -> Self
    where
        I: IntoIterator<Item = S>,
        E: IntoIterator<Item = T>,
        S: AsRef<str>,
        T: AsRef<str>,
    {
        Self {
            include: normalise_all(include),
            exclude: normalise_all(exclude),
            prefer,
        }
    }

    /// Whether the filter has no effect (no included and no excluded sites).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.include.is_empty() && self.exclude.is_empty()
    }

    /// Whether the run is restricted to the included sites.
    #[must_use]
    pub fn restricts(&self) -> bool {
        !self.include.is_empty() && !self.prefer
    }

    /// Decide whether a URL is admitted.
    ///
    /// A URL whose host cannot be parsed is rejected only in restrict mode
    /// (it cannot be shown to be on an included site); otherwise it is
    /// allowed, because exclusion needs a host to match.
    ///
    /// # Arguments
    /// * `url` - the candidate URL.
    ///
    /// # Returns
    /// The [`DomainDecision`] for the URL.
    #[must_use]
    pub fn decide(&self, url: &str) -> DomainDecision {
        if self.is_empty() {
            return DomainDecision::Allowed;
        }
        let Some(host) = host_of(url) else {
            return if self.restricts() {
                DomainDecision::Rejected
            } else {
                DomainDecision::Allowed
            };
        };
        if self.exclude.iter().any(|site| host_matches(&host, site)) {
            return DomainDecision::Rejected;
        }
        if self.include.is_empty() {
            return DomainDecision::Allowed;
        }
        let included = self.include.iter().any(|site| host_matches(&host, site));
        match (included, self.prefer) {
            (true, true) => DomainDecision::Preferred,
            (true, false) => DomainDecision::Allowed,
            (false, true) => DomainDecision::Allowed,
            (false, false) => DomainDecision::Rejected,
        }
    }

    /// Append the restrict-mode `site:` hint to a search query.
    ///
    /// One included site gives `site:a.com`; several give
    /// `(site:a.com OR site:b.org)`. Outside restrict mode the query is
    /// returned unchanged, as is a query that already ends with the hint.
    ///
    /// # Arguments
    /// * `query` - the decomposed search query.
    ///
    /// # Returns
    /// The query with the hint appended when restrict mode is on.
    #[must_use]
    pub fn query_hint(&self, query: &str) -> String {
        let trimmed = query.trim_end();
        if !self.restricts() {
            return trimmed.to_string();
        }
        let terms: Vec<String> = self.include.iter().map(|s| format!("site:{s}")).collect();
        let hint = if terms.len() == 1 {
            terms.join("")
        } else {
            format!("({})", terms.join(" OR "))
        };
        if trimmed.ends_with(hint.as_str()) {
            return trimmed.to_string();
        }
        format!("{trimmed} {hint}")
    }
}

/// Split a comma- or whitespace-separated site list into entries.
///
/// # Arguments
/// * `raw` - the flag or field value, e.g. `"a.com, b.org"`.
///
/// # Returns
/// The non-empty entries, unnormalised.
#[must_use]
pub fn split_site_list(raw: &str) -> Vec<String> {
    raw.split(|c: char| c == ',' || c.is_whitespace())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// Normalise a site entry to a bare lower-case host without `www.`.
///
/// # Arguments
/// * `entry` - a host (`Example.com`) or URL (`https://example.com/x`).
///
/// # Returns
/// The host, or `None` when the entry names no host.
#[must_use]
pub fn normalise_site(entry: &str) -> Option<String> {
    let entry = entry
        .trim()
        .trim_start_matches("*.")
        .trim_start_matches('.');
    if entry.is_empty() {
        return None;
    }
    let host = if entry.contains("://") {
        host_of(entry)?
    } else {
        let bare = entry.split(['/', '?', '#']).next().unwrap_or(entry);
        let bare = bare.split(':').next().unwrap_or(bare);
        strip_www(&bare.to_ascii_lowercase()).to_string()
    };
    (!host.is_empty()).then_some(host)
}

fn normalise_all<I, S>(entries: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut out: Vec<String> = Vec::new();
    for host in entries
        .into_iter()
        .filter_map(|e| normalise_site(e.as_ref()))
    {
        if !out.contains(&host) {
            out.push(host);
        }
    }
    out
}

fn host_of(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    Some(strip_www(&host).to_string())
}

fn strip_www(host: &str) -> &str {
    host.strip_prefix("www.").unwrap_or(host)
}

/// Whether `host` is `site` or a name under it, in whole labels.
pub(crate) fn host_matches(host: &str, site: &str) -> bool {
    host == site
        || host
            .strip_suffix(site)
            .is_some_and(|prefix| prefix.ends_with('.'))
}
