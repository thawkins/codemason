//! robots.txt compliance for the masterfetch toolset.
//!
//! Implements **FR-028** and **NFR-003**.
//!
//! When the `mf_fetch` or `mf_crawl` tool receives `respect_robots = true`,
//! the system fetches and parses the target domain's `robots.txt`, caches the
//! result per-domain (TTL 3600 seconds), and refuses to fetch URLs disallowed
//! by the robots policy. When `respect_robots` is `false` (default), the check
//! is skipped entirely.
//!
//! This module is a native Rust port of Hound's `robots.py`, which itself wraps
//! Python's `urllib.robotparser`. The parsing logic follows [RFC 9309]
//! (Robots Exclusion Protocol) with the following simplifications appropriate
//! for an HTTP-only runtime:
//!
//! - **Allow-by-default**: if `robots.txt` is unreachable, returns `404`, or
//!   fails to parse, the URL is allowed. This matches Hound and the RFC's
//!   "no robots.txt -> allow all" stance.
//! - **Path matching**: simple prefix matching with wildcard `*` and `$`
//!   end-of-path anchor support (the two special characters defined by
//!   RFC 9309 S. 2.2.2). No regex engine is used.
//! - **Most-specific group wins**: rules are evaluated from the most specific
//!   matching user-agent group to the least specific (`*`).
//! - **Allow overrides Disallow**: when both an `Allow` and `Disallow` rule
//!   match a path, the longer (more specific) pattern wins, per RFC 9309
//!   S. 2.2.2.
//!
//! # Design - pure vs. network
//!
//! To satisfy NFR-003 (testability without network), the module separates pure
//! parsing from network I/O:
//!
//! - [`RobotsRules`] - the parsed, in-memory representation of a `robots.txt`
//!   file. Fully testable without any network call.
//! - [`parse_robots_txt`] - a pure function that parses raw `robots.txt` text
//!   into [`RobotsRules`]. Has no side effects and no I/O.
//! - [`RobotsCache`] - a per-domain cache with TTL, holding parsed rules and
//!   their fetch timestamp. Pure in-memory, testable with injected rules.
//! - [`RobotsChecker`] - the orchestrator that fetches `robots.txt` over HTTP,
//!   parses it, caches it, and answers `is_allowed` queries. The network fetch
//!   is the only I/O; tests that exercise it are gated with `#[ignore]`.
//!
//! [RFC 9309]: https://www.rfc-editor.org/rfc/rfc9309.html
//!
//! # Examples
//!
//! Pure parsing (no network):
//!
//! ```
//! use codemason_tools_extended::masterfetch::robots::{RobotsRules, parse_robots_txt};
//!
//! let raw = "User-agent: *\nDisallow: /private/\nAllow: /private/public/\n";
//! let rules = parse_robots_txt(raw);
//! assert!(!rules.is_allowed("*", "/private/secret.html"));
//! assert!(rules.is_allowed("*", "/private/public/page.html"));
//! assert!(rules.is_allowed("*", "/index.html"));
//! ```
//!
//! Allow-by-default when no rules exist:
//!
//! ```
//! use codemason_tools_extended::masterfetch::robots::RobotsRules;
//!
//! let rules = RobotsRules::default();
//! assert!(rules.is_allowed("MyBot", "/anything"));
//! ```

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use thiserror::Error;
use url::Url;

use super::content_usage::refuses_ai_use;

// ---------------------------------------------------------------------------
// Constants (FR-028)
// ---------------------------------------------------------------------------

/// Per-domain cache TTL in seconds (FR-028: 3600 = 1 hour).
pub const ROBOTS_CACHE_TTL: Duration = Duration::from_hours(1);

/// Timeout for fetching `robots.txt` (seconds).
pub const ROBOTS_FETCH_TIMEOUT: Duration = Duration::from_secs(10);

/// Default user-agent string used when fetching and checking `robots.txt`.
///
/// Matches the masterfetch HTTP client's `User-Agent` (FR-025) so that
/// `robots.txt` rules targeting the fetcher's UA are evaluated correctly.
pub const DEFAULT_USER_AGENT: &str = crate::masterfetch::http::USER_AGENT;

/// Maximum `robots.txt` pattern length accepted for matching, so a
/// hostile-origin rule cannot make matching unbounded work.
pub const MAX_ROBOTS_PATTERN_LEN: usize = 8 * 1024;

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Error returned when a URL cannot be processed by the robots checker.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RobotsError {
    /// The URL failed to parse.
    #[error("URL parse error: {0}")]
    Parse(String),
    /// The URL has no host (e.g. a relative URL or `file:///` path).
    #[error("URL has no host")]
    NoHost,
    /// The URL uses a scheme other than `http` or `https`.
    #[error("Unsupported scheme: '{0}' - only http and https are allowed")]
    UnsupportedScheme(String),
}

// ---------------------------------------------------------------------------
// RobotsRules - parsed robots.txt (pure, no I/O)
// ---------------------------------------------------------------------------

/// A single path rule from a `robots.txt` `Allow` or `Disallow` directive.
///
/// The `pattern` is matched against the URL path (and query string if present
/// in the rule) using RFC 9309 S. 2.2.2 wildcard matching: `*` matches any
/// sequence of characters and `$` anchors the end of the path.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PathRule {
    /// `true` for `Allow`, `false` for `Disallow`.
    allow: bool,
    /// The path pattern (e.g. `/private/`, `/admin/*`), as [`normalise_pattern`]
    /// gives it.
    pattern: String,
}

/// What `rules` say about `path`: the longest rule that matches wins, and
/// `Allow` wins between two of the same length (RFC 9309 S. 2.2.2). `None` when
/// no rule matches.
///
/// `path` is in the form of [`normalise_path`].
fn decide<'a>(rules: impl Iterator<Item = &'a PathRule>, path: &str) -> Option<bool> {
    rules
        .filter(|rule| matches_normalised(&rule.pattern, path))
        .map(|rule| (rule.pattern.len(), rule.allow))
        .max()
        .map(|(_, allow)| allow)
}

/// A group of rules targeting a specific user-agent (or `*` for all).
///
/// Each group begins with one or more `User-agent:` lines and is followed by
/// `Allow:` / `Disallow:` lines. Multiple consecutive `User-agent:` lines
/// share the same rule block (RFC 9309 S. 2.2.1).
#[derive(Debug, Clone, Default)]
struct RuleGroup {
    /// User-agent strings this group applies to (lowercased).
    /// Empty means the global `*` group.
    user_agents: Vec<String>,
    /// Path rules in the order they appear in the file.
    rules: Vec<PathRule>,
    /// `Crawl-delay` in seconds: the longest, when there are several.
    crawl_delay: Option<f64>,
    /// `Content-Usage` lines: a rule that allows is one without `ai-use=n`.
    usage: Vec<PathRule>,
}

/// The parsed, in-memory representation of a `robots.txt` file.
///
/// Produced by [`parse_robots_txt`]. Holds zero or more `RuleGroup`s and a
/// flag indicating whether the file was empty / absent (which means
/// allow-all).
///
/// This struct is pure - it has no I/O and can be freely constructed and
/// tested in isolation (NFR-003).
#[derive(Debug, Clone, Default)]
pub struct RobotsRules {
    /// Rule groups in file order.
    groups: Vec<RuleGroup>,
    /// `true` when the source `robots.txt` was empty or whitespace-only.
    /// Empty files mean "allow all" per RFC 9309.
    is_empty: bool,
}

impl RobotsRules {
    /// Check whether `user_agent` is allowed to fetch `path` according to
    /// these rules.
    ///
    /// # Algorithm (RFC 9309 S. 2.2.2)
    ///
    /// 1. Join the groups that name `user_agent`, in any letter case. When none
    ///    does, join the `*` groups. If there are none either, allow.
    /// 2. Within them, evaluate all `Allow` and `Disallow` rules. The most
    ///    specific (longest) matching pattern wins. If an `Allow` and
    ///    `Disallow` pattern have the same length, `Allow` wins.
    /// 3. If no rule matches, the path is allowed. `/robots.txt` always is.
    ///
    /// # Arguments
    ///
    /// - `user_agent` - the bot's user-agent token (e.g. `"MyBot"`). Use `"*"`
    ///   to check against the wildcard group.
    /// - `path` - the URL path (and optionally query) to check, e.g.
    ///   `/private/page.html`.
    ///
    /// # Returns
    ///
    /// `true` if the path is allowed (or no rules apply), `false` if
    /// explicitly disallowed.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_tools_extended::masterfetch::robots::parse_robots_txt;
    ///
    /// let rules = parse_robots_txt("User-agent: *\nDisallow: /private/\n");
    /// assert!(!rules.is_allowed("*", "/private/secret.html"));
    /// assert!(rules.is_allowed("*", "/public/page.html"));
    /// ```
    #[must_use]
    pub fn is_allowed(&self, user_agent: &str, path: &str) -> bool {
        // Empty rules -> allow all (RFC 9309: no robots.txt = allow).
        if self.is_empty || path == "/robots.txt" {
            return true;
        }
        let groups = self.groups_for(user_agent);
        let rules = groups.iter().flat_map(|group| &group.rules);
        decide(rules, &normalise_path(path)).unwrap_or(true)
    }

    /// Whether `Content-Usage` says `ai-use=n` for `path` (IETF AIPREF drafts).
    ///
    /// The groups and the longest match count as in [`Self::is_allowed`]. Of two
    /// lines for the same path, the stricter one counts.
    pub(crate) fn refuses_ai_use(&self, user_agent: &str, path: &str) -> bool {
        let groups = self.groups_for(user_agent);
        let path = normalise_path(path);
        let lines = groups.iter().flat_map(|group| &group.usage);
        lines
            .filter(|line| matches_normalised(&line.pattern, &path))
            .map(|line| (line.pattern.len(), !line.allow))
            .max()
            .is_some_and(|(_, refused)| refused)
    }

    /// The `Crawl-delay` in seconds of the groups that hold for `user_agent`.
    /// Unlike [`Self::crawl_delay`], a group that names it and has none means
    /// that there is none.
    pub(crate) fn own_delay(&self, user_agent: &str) -> Option<f64> {
        longest_delay(&self.groups_for(user_agent))
    }

    /// The groups that hold for `user_agent`: those that name it, or else the
    /// `*` groups.
    fn groups_for(&self, user_agent: &str) -> Vec<&RuleGroup> {
        let named = self.groups_where(|agent| agent_matches(agent, user_agent));
        if named.is_empty() {
            self.groups_where(|agent| agent == "*")
        } else {
            named
        }
    }

    fn groups_where(&self, is_agent: impl Fn(&str) -> bool) -> Vec<&RuleGroup> {
        let groups = self.groups.iter();
        groups
            .filter(|group| group.user_agents.iter().any(|agent| is_agent(agent)))
            .collect()
    }

    /// Return the crawl-delay (in seconds) for `user_agent`, if specified.
    ///
    /// Falls back to the `*` group's delay if the exact UA has no delay.
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_tools_extended::masterfetch::robots::parse_robots_txt;
    ///
    /// let rules = parse_robots_txt("User-agent: *\nCrawl-delay: 5\n");
    /// assert_eq!(rules.crawl_delay("MyBot"), Some(5.0));
    /// assert_eq!(rules.crawl_delay("*"), Some(5.0));
    /// ```
    #[must_use]
    pub fn crawl_delay(&self, user_agent: &str) -> Option<f64> {
        longest_delay(&self.groups_for(user_agent))
            .or_else(|| longest_delay(&self.groups_where(|agent| agent == "*")))
    }

    /// Returns `true` if the parsed `robots.txt` was empty or whitespace-only.
    ///
    /// Empty rules mean "allow all" per RFC 9309.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.is_empty
    }

    /// Returns the number of rule groups parsed from the file.
    #[must_use]
    pub const fn group_count(&self) -> usize {
        self.groups.len()
    }
}

/// The rules of an agents.txt file for one agent. Without any, it closes no page.
#[derive(Debug, Clone, Default)]
pub(crate) struct AgentsRules {
    rules: Vec<PathRule>,
}

impl AgentsRules {
    /// Whether the file leaves `path` open, as [`RobotsRules::is_allowed`].
    pub(crate) fn is_allowed(&self, path: &str) -> bool {
        decide(self.rules.iter(), &normalise_path(path)).unwrap_or(true)
    }
}

/// Parse an agents.txt file in the form of either Internet-Draft.
///
/// - `draft-car-agents-txt-wellknown`: `Disallow: /admin/*`, for the whole site
///   or in an `Agent:` block. Indented lines belong to the block before them.
/// - `draft-srijal-agents-policy`: `/admin DISALLOW`, for the whole site.
///
/// Every other line is ignored, so a file that is something else has no rules.
///
/// # Arguments
/// * `raw` - the file's text.
/// * `agent` - the product token whose rules are wanted. The rules of the whole
///   site and of `*` hold when no block names it with rules of its own.
pub(crate) fn parse_agents_txt(raw: &str, agent: &str) -> AgentsRules {
    /// What the next rule is part of.
    #[derive(PartialEq)]
    enum Block {
        Site,
        /// Its agents, and whether a line of the block followed them.
        Agents {
            named: bool,
            any: bool,
            started: bool,
            indented: bool,
        },
        /// A block that is not about pages, such as `Capability:`.
        Other,
    }
    let mut block = Block::Site;
    // A group of our own can hold no more than an empty `Disallow`, which closes
    // nothing. The rules for everyone do not hold then either.
    let mut has_own = false;
    let mut own: Vec<PathRule> = Vec::new();
    let mut site: Vec<PathRule> = Vec::new();

    let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    for line in raw.split(['\r', '\n']) {
        let line = line.split('#').next().unwrap_or_default();
        let indented = line.starts_with([' ', '\t']);
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if !indented && matches!(block, Block::Agents { indented: true, .. } | Block::Other) {
            block = Block::Site;
        }
        let (allow, pattern) = if line.starts_with('/') {
            let mut words = line.split_whitespace();
            let (Some(path), Some(action)) = (words.next(), words.next()) else {
                continue;
            };
            let allow = action.eq_ignore_ascii_case("allow");
            if !allow && !action.eq_ignore_ascii_case("disallow") {
                continue;
            }
            block = Block::Site;
            (allow, path)
        } else {
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim();
            match key.trim().to_ascii_lowercase().as_str() {
                "agent" | "user-agent" => {
                    let is_named = agent_matches(value, agent);
                    let (named, any) = match block {
                        Block::Agents {
                            named,
                            any,
                            started: false,
                            ..
                        } => (named, any),
                        Block::Agents { .. } | Block::Site | Block::Other => (false, false),
                    };
                    block = Block::Agents {
                        named: named || is_named,
                        any: any || value == "*",
                        started: false,
                        indented: false,
                    };
                    continue;
                }
                "allow" => (true, value),
                "disallow" => (false, value),
                _ => {
                    match &mut block {
                        Block::Agents {
                            started,
                            indented: inner,
                            ..
                        } => {
                            *started = true;
                            *inner |= indented;
                        }
                        Block::Site if !indented => block = Block::Other,
                        Block::Site | Block::Other => {}
                    }
                    continue;
                }
            }
        };
        if pattern.len() > MAX_ROBOTS_PATTERN_LEN || (allow && pattern.is_empty()) {
            continue;
        }
        let rule = (!pattern.is_empty()).then(|| PathRule {
            allow,
            pattern: normalise_pattern(pattern),
        });
        match &mut block {
            Block::Site => site.extend(rule),
            Block::Agents {
                named,
                any,
                started,
                indented: inner,
            } => {
                *started = true;
                *inner |= indented;
                if *named {
                    has_own = true;
                    own.extend(rule);
                } else if *any {
                    site.extend(rule);
                }
            }
            Block::Other => {}
        }
    }
    AgentsRules {
        rules: if has_own { own } else { site },
    }
}

/// The longest `Crawl-delay` of `groups`, in seconds.
fn longest_delay(groups: &[&RuleGroup]) -> Option<f64> {
    let delays = groups.iter().filter_map(|group| group.crawl_delay);
    delays.reduce(f64::max)
}

/// The seconds of a `Crawl-delay` line. A value that is no length of time is
/// ignored.
fn parse_delay(value: &str) -> Option<f64> {
    let delay = value.parse::<f64>().ok()?;
    (delay.is_finite() && delay >= 0.0).then_some(delay)
}

/// Whether an agent line of a rule file (`agent`) names the user agent `ua`.
///
/// Of both only the product token counts, so `codemason crawler` and
/// `codemason/2.0` name `codemason`, and `codemasonry` does not.
fn agent_matches(agent: &str, ua: &str) -> bool {
    let token = product_token(agent);
    !token.is_empty() && token.eq_ignore_ascii_case(product_token(ua))
}

/// The product token that `text` starts with: letters, `_` and `-` (RFC 9309
/// S. 2.2.1).
fn product_token(text: &str) -> &str {
    let end = text.find(|c: char| !(c.is_ascii_alphabetic() || matches!(c, '_' | '-')));
    &text[..end.unwrap_or(text.len())]
}

// ---------------------------------------------------------------------------
// parse_robots_txt - pure parser (no I/O, NFR-003)
// ---------------------------------------------------------------------------

/// Parse raw `robots.txt` text into [`RobotsRules`].
///
/// This is a pure function with no side effects and no I/O (NFR-003). It
/// handles:
///
/// - `User-agent:` lines (grouping consecutive UA lines, RFC 9309 S. 2.2.1)
/// - `Disallow:` and `Allow:` path rules
/// - `Crawl-delay:` directives
/// - Comments (`#` to end of line)
/// - Case-insensitive directive names
/// - Empty / whitespace-only files (-> allow-all rules)
/// - Leading/trailing whitespace on values
///
/// Unrecognised directives are silently ignored (per RFC 9309 S. 2.2.5).
///
/// # Examples
///
/// ```
/// use codemason_tools_extended::masterfetch::robots::parse_robots_txt;
///
/// let raw = "\
/// User-agent: BadBot
/// Disallow: /
///
/// User-agent: *
/// Disallow: /private/
/// Allow: /private/public/
/// Crawl-delay: 5
/// ";
/// let rules = parse_robots_txt(raw);
/// assert!(!rules.is_allowed("BadBot", "/index.html"));
/// assert!(!rules.is_allowed("*", "/private/secret.html"));
/// assert!(rules.is_allowed("*", "/private/public/page.html"));
/// assert_eq!(rules.crawl_delay("*"), Some(5.0));
/// ```
#[must_use]
pub fn parse_robots_txt(raw: &str) -> RobotsRules {
    let mut groups: Vec<RuleGroup> = Vec::new();
    let mut current_agents: Vec<String> = Vec::new();
    let mut current_rules: Vec<PathRule> = Vec::new();
    let mut current_delay: Option<f64> = None;
    let mut current_usage: Vec<PathRule> = Vec::new();
    // Whether we've seen any directive (Allow/Disallow/Crawl-delay) for the
    // current group. Used to detect when a new User-agent line starts a new
    // group vs. shares rules with the previous consecutive User-agent lines.
    let mut current_group_started = false;
    let mut have_directives = false;

    // Flush the current group into `groups`.
    // Rules with no User-agent line before them are for `*`.
    let flush = |agents: &mut Vec<String>,
                 rules: &mut Vec<PathRule>,
                 delay: &mut Option<f64>,
                 usage: &mut Vec<PathRule>,
                 groups: &mut Vec<RuleGroup>| {
        if agents.is_empty() {
            if rules.is_empty() && delay.is_none() && usage.is_empty() {
                return;
            }
            agents.push("*".to_string());
        }
        groups.push(RuleGroup {
            user_agents: std::mem::take(agents),
            rules: std::mem::take(rules),
            crawl_delay: delay.take(),
            usage: std::mem::take(usage),
        });
    };

    // A line ends with CR, LF or both (RFC 9309 S. 2.2).
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    for line in raw.split(['\r', '\n']) {
        // Strip comments.
        let line = match line.find('#') {
            Some(idx) => &line[..idx],
            None => line,
        };
        let line = line.trim();

        if line.is_empty() {
            continue;
        }

        // Split into directive and value on the first `:`.
        let Some((directive, value)) = line.split_once(':') else {
            // No colon -> ignore the line.
            continue;
        };

        let directive = directive.trim().to_ascii_lowercase();
        let value = value.trim();

        match directive.as_str() {
            "user-agent" => {
                // If the previous group already has directives (rules or
                // crawl-delay), a new User-agent line starts a new group.
                // Consecutive User-agent lines (before any directives) share
                // the same group (RFC 9309 S. 2.2.1).
                if current_group_started {
                    flush(
                        &mut current_agents,
                        &mut current_rules,
                        &mut current_delay,
                        &mut current_usage,
                        &mut groups,
                    );
                    current_group_started = false;
                }
                current_agents.push(value.to_ascii_lowercase());
                have_directives = true;
            }
            "disallow" => {
                // An empty Disallow value means "allow all" - we record it
                // as an empty pattern that matches nothing (per RFC 9309).
                if value.is_empty() {
                    // Empty Disallow = no restriction. Record as an Allow
                    // rule with empty pattern so it doesn't block anything.
                    current_rules.push(PathRule {
                        allow: true,
                        pattern: String::new(),
                    });
                } else if value.len() <= MAX_ROBOTS_PATTERN_LEN {
                    current_rules.push(PathRule {
                        allow: false,
                        pattern: normalise_pattern(value),
                    });
                }
                current_group_started = true;
                have_directives = true;
            }
            "allow" => {
                if value.len() <= MAX_ROBOTS_PATTERN_LEN {
                    current_rules.push(PathRule {
                        allow: true,
                        pattern: normalise_pattern(value),
                    });
                }
                current_group_started = true;
                have_directives = true;
            }
            "crawl-delay" => {
                // It holds for the user-agent(s) declared last. If none, for `*`.
                if let Some(delay) = parse_delay(value) {
                    current_delay = Some(current_delay.map_or(delay, |known| known.max(delay)));
                    current_group_started = true;
                }
                have_directives = true;
            }
            "content-usage" => {
                // A path, when there is one, ends at the first space.
                let (path, preferences) = if value.starts_with('/') {
                    value.split_once([' ', '\t']).unwrap_or((value, ""))
                } else {
                    ("/", value)
                };
                if path.len() <= MAX_ROBOTS_PATTERN_LEN
                    && let Some(refused) = refuses_ai_use(preferences.trim())
                {
                    current_usage.push(PathRule {
                        allow: !refused,
                        pattern: normalise_pattern(path),
                    });
                    current_group_started = true;
                    have_directives = true;
                }
            }
            // Unrecognised directives (Sitemap, Host, etc.) are ignored.
            _ => {}
        }
    }

    // Flush the final group.
    flush(
        &mut current_agents,
        &mut current_rules,
        &mut current_delay,
        &mut current_usage,
        &mut groups,
    );

    let is_empty = !have_directives && groups.is_empty();

    RobotsRules { groups, is_empty }
}

// ---------------------------------------------------------------------------
// Path matching (RFC 9309 S. 2.2.2)
// ---------------------------------------------------------------------------

/// Check whether `path` matches a robots.txt `pattern`.
///
/// Supports the two special characters defined by RFC 9309:
///
/// - `*` - matches any sequence of zero or more characters.
/// - `$` - when it appears at the end of the pattern, anchors the match to
///   the end of the path. Without `$`, the pattern is a prefix match.
///
/// An empty pattern matches nothing (used for "empty Disallow = allow all").
///
/// # Examples
///
/// ```
/// use codemason_tools_extended::masterfetch::robots::path_matches;
///
/// assert!(path_matches("/private/", "/private/secret.html"));
/// assert!(path_matches("/admin/*", "/admin/users/list"));
/// assert!(path_matches("/page$", "/page"));
/// assert!(!path_matches("/page$", "/page/sub"));
/// ```
#[must_use]
pub fn path_matches(pattern: &str, path: &str) -> bool {
    if pattern.len() > MAX_ROBOTS_PATTERN_LEN {
        return false;
    }
    matches_normalised(&normalise_pattern(pattern), &normalise_path(path))
}

/// `path` in the one form that rules are compared in (RFC 9309 S. 2.2.2): what
/// must be percent-encoded is, with upper-case digits, and unreserved
/// characters are not.
fn normalise_path(path: &str) -> String {
    normalise(path, false)
}

/// [`normalise_path`] for the pattern of a rule, in which `*` and a `$` at the
/// end keep their meaning.
fn normalise_pattern(pattern: &str) -> String {
    normalise(pattern, true)
}

fn normalise(text: &str, is_pattern: bool) -> String {
    let bytes = text.as_bytes();
    let hex = |at: usize| bytes.get(at).and_then(|b| char::from(*b).to_digit(16));
    let mut out = String::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        let encoded = (byte == b'%')
            .then(|| hex(at + 1).zip(hex(at + 2)))
            .flatten()
            .map(|(high, low)| (high * 16 + low) as u8);
        let last = at + 1 == bytes.len();
        at += if encoded.is_some() { 3 } else { 1 };
        let plain = match (encoded, byte) {
            (Some(byte), _) => is_unreserved(byte),
            (None, b'*') => is_pattern,
            (None, b'$') => is_pattern && last,
            (None, byte) => is_unreserved(byte) || b"/?:@!&'()+,;=[]%".contains(&byte),
        };
        let byte = encoded.unwrap_or(byte);
        if plain {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Whether `byte` means the same with and without percent-encoding (RFC 3986
/// S. 2.3).
const fn is_unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~')
}

/// [`path_matches`] for a pattern and a path in the form they are compared in.
fn matches_normalised(pattern: &str, path: &str) -> bool {
    if pattern.is_empty() {
        return false;
    }

    // Optimisation: no wildcards -> simple prefix match (common case).
    if !pattern.contains('*') && !pattern.contains('$') {
        return path.starts_with(pattern);
    }

    // Full wildcard matching with `*` and `$`.
    wildcard_match(pattern, path)
}

/// Wildcard match implementing `*` (any sequence) and `$` (end anchor).
///
/// Splits the pattern on `*` and searches the path segment by segment (linear
/// work, no O(pattern x path) table). Without a trailing `$` the pattern is a
/// prefix match per RFC 9309 S. 2.2.2.
fn wildcard_match(pattern: &str, path: &str) -> bool {
    let (body, anchored) = match pattern.strip_suffix('$') {
        Some(body) => (body, true),
        None => (pattern, false),
    };
    let mut segments = body.split('*');
    let first = segments.next().unwrap_or("");
    let mut pos = 0;
    if !first.is_empty() {
        if !path.starts_with(first) {
            return false;
        }
        pos = first.len();
    }
    let rest: Vec<&str> = segments.collect();
    let Some((last, middle)) = rest.split_last() else {
        // No `*` in the pattern (only a trailing `$` reached here).
        return anchored && path.len() == pos;
    };
    for segment in middle {
        if segment.is_empty() {
            continue;
        }
        let Some(found) = path[pos..].find(segment) else {
            return false;
        };
        pos += found + segment.len();
    }
    if last.is_empty() {
        // Trailing `*` (or `*$` with nothing after it) consumes the rest.
        return true;
    }
    if anchored {
        path[pos..].ends_with(last)
    } else {
        path[pos..].contains(last)
    }
}

// ---------------------------------------------------------------------------
// RobotsCache - per-domain cache with TTL (FR-028)
// ---------------------------------------------------------------------------

/// A cached entry holding parsed rules and the time they were fetched.
#[derive(Debug, Clone)]
struct CacheEntry {
    rules: RobotsRules,
    fetched_at: Instant,
}

/// Per-domain cache of parsed `robots.txt` rules with TTL (FR-028).
///
/// The cache is keyed by domain (lowercased host). Each entry holds the parsed
/// [`RobotsRules`] and the [`Instant`] it was fetched. Entries older than
/// [`ROBOTS_CACHE_TTL`] are considered stale and must be re-fetched.
///
/// This struct is pure in-memory (no I/O) and can be tested by injecting
/// pre-parsed rules (NFR-003).
///
/// # Examples
///
/// ```
/// use std::time::{Duration, Instant};
/// use codemason_tools_extended::masterfetch::robots::{
///     RobotsCache, RobotsRules, ROBOTS_CACHE_TTL,
/// };
///
/// let mut cache = RobotsCache::new();
/// let rules = RobotsRules::default();
/// cache.insert("example.com", rules.clone());
///
/// // Fresh entry -> returns the rules.
/// assert!(cache.get("example.com").is_some());
///
/// // Simulate expiry.
/// cache.insert_with_timestamp("example.com", rules, Instant::now() - ROBOTS_CACHE_TTL);
/// assert!(cache.get("example.com").is_none()); // expired
/// ```
#[derive(Debug, Clone, Default)]
pub struct RobotsCache {
    entries: HashMap<String, CacheEntry>,
}

impl RobotsCache {
    /// Create a new empty cache.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Get cached rules for `domain` if the entry is still fresh.
    ///
    /// Returns `None` if the domain is not cached or the entry has exceeded
    /// [`ROBOTS_CACHE_TTL`]. The lookup is case-insensitive (the domain is
    /// lowercased before lookup).
    ///
    /// # Arguments
    ///
    /// - `domain` - the domain (host) to look up. Case is normalised
    ///   internally.
    #[must_use]
    pub fn get(&self, domain: &str) -> Option<&RobotsRules> {
        let key = domain.to_ascii_lowercase();
        let entry = self.entries.get(&key)?;
        if entry.fetched_at.elapsed() >= ROBOTS_CACHE_TTL {
            return None;
        }
        Some(&entry.rules)
    }

    /// Insert parsed rules for `domain` with the current timestamp.
    pub fn insert(&mut self, domain: &str, rules: RobotsRules) {
        self.entries.insert(
            domain.to_ascii_lowercase(),
            CacheEntry {
                rules,
                fetched_at: Instant::now(),
            },
        );
    }

    /// Insert parsed rules for `domain` with a specific fetch timestamp.
    ///
    /// This is primarily for testing TTL expiry without waiting (NFR-003).
    pub fn insert_with_timestamp(&mut self, domain: &str, rules: RobotsRules, fetched_at: Instant) {
        self.entries.insert(
            domain.to_ascii_lowercase(),
            CacheEntry { rules, fetched_at },
        );
    }

    /// Remove a single domain's entry from the cache.
    ///
    /// The domain is lowercased before lookup, so the call is case-insensitive.
    pub fn evict(&mut self, domain: &str) {
        self.entries.remove(&domain.to_ascii_lowercase());
    }

    /// Remove all expired entries from the cache.
    ///
    /// Returns the number of entries removed.
    pub fn clear_expired(&mut self) -> usize {
        let before = self.entries.len();
        self.entries
            .retain(|_, entry| entry.fetched_at.elapsed() < ROBOTS_CACHE_TTL);
        before - self.entries.len()
    }

    /// Clear all entries from the cache.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Return the number of entries in the cache (including expired ones).
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Return `true` if the cache is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

// ---------------------------------------------------------------------------
// URL helpers
// ---------------------------------------------------------------------------

/// Extract the URL scheme ("http" or "https") from a URL string.
///
/// Returns `None` if the URL is invalid or uses another scheme.
///
/// # Examples
///
/// ```
/// use codemason_tools_extended::masterfetch::robots::extract_scheme;
///
/// assert_eq!(extract_scheme("https://example.com/path"), Some("https".to_string()));
/// assert_eq!(extract_scheme("http://example.com"), Some("http".to_string()));
/// assert!(extract_scheme("not a url").is_none());
/// ```
#[must_use]
pub fn extract_scheme(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let scheme = parsed.scheme();
    if scheme == "http" || scheme == "https" {
        Some(scheme.to_string())
    } else {
        None
    }
}

/// Build the path (and optional query) string used for robots matching.
pub(crate) fn build_path(url: &Url) -> String {
    let path = url.path();
    let query = url.query();
    match query {
        Some(q) => format!("{path}?{q}"),
        None if path.is_empty() => "/".to_string(),
        None => path.to_string(),
    }
}

/// The single shared domain extractor (T-302).
///
/// Re-exported from [`crate::masterfetch::urlnorm::extract_domain`] so the
/// canonical implementation exists exactly once. Unlike the former local
/// helper it returns `Option`: an invalid URL, a hostless URL, or a
/// non-`http`/`https` scheme all yield `None`. Callers that need the failure
/// kind ([`extract_path`], scheme validation) parse the URL directly.
///
/// # Examples
///
/// ```
/// use codemason_tools_extended::masterfetch::robots::extract_domain;
///
/// assert_eq!(extract_domain("https://Example.com/path"), Some("example.com".to_string()));
/// assert_eq!(extract_domain("http://example.com:8080/page"), Some("example.com".to_string()));
/// assert_eq!(extract_domain("file:///etc/passwd"), None);
/// assert_eq!(extract_domain("not a url"), None);
/// ```
pub use crate::masterfetch::urlnorm::extract_domain;

/// Extract the URL path (and query string if present) for robots matching.
///
/// Returns the path component; if a query string is present it is appended
/// (some `robots.txt` rules include query parameters). For a root URL the
/// path is `/`.
///
/// # Errors
///
/// Returns [`RobotsError`] if the URL is invalid.
///
/// # Examples
///
/// ```
/// use codemason_tools_extended::masterfetch::robots::extract_path;
///
/// assert_eq!(extract_path("https://example.com/private/page.html").unwrap(), "/private/page.html");
/// assert_eq!(extract_path("https://example.com").unwrap(), "/");
/// assert_eq!(extract_path("https://example.com/search?q=1").unwrap(), "/search?q=1");
/// ```
pub fn extract_path(url: &str) -> Result<String, RobotsError> {
    let parsed = Url::parse(url).map_err(|e| RobotsError::Parse(e.to_string()))?;

    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(RobotsError::UnsupportedScheme(scheme.to_string()));
    }

    if parsed.host_str().is_none() {
        return Err(RobotsError::NoHost);
    }

    Ok(build_path(&parsed))
}

// ---------------------------------------------------------------------------
// RobotsChecker - fetch + parse + cache orchestrator
// ---------------------------------------------------------------------------

/// Orchestrates `robots.txt` fetching, parsing, caching, and `is_allowed`
/// checks (FR-028).
///
/// Holds a [`RobotsCache`] and an optional [`reqwest::Client`]. When
/// [`is_allowed`](Self::is_allowed) is called for a domain not in the cache (or whose entry has
/// expired), the checker fetches `https://{domain}/robots.txt`, parses it,
/// and caches the result.
///
/// **Allow-by-default**: if the fetch fails (network error, non-200 status,
/// parse error), the URL is allowed. This matches Hound's behaviour and
/// RFC 9309's "no robots.txt -> allow all" stance.
///
/// # Examples
///
/// ```no_run
/// # async fn demo() -> anyhow::Result<()> {
/// use codemason_tools_extended::masterfetch::robots::RobotsChecker;
///
/// let checker = RobotsChecker::new();
/// // This would fetch example.com/robots.txt over the network:
/// // let allowed = checker.is_allowed("https://example.com/private/page", "*").await?;
/// # Ok(()) }
/// ```
///
/// # Testability (NFR-003)
///
/// For unit testing without network, use [`RobotsChecker::with_cache`] to
/// inject pre-populated rules, or test [`RobotsRules`] / [`parse_robots_txt`]
/// / [`RobotsCache`] directly. Network-dependent tests use `#[ignore]`.
pub struct RobotsChecker {
    cache: Arc<Mutex<RobotsCache>>,
    client: Option<reqwest::Client>,
}

impl RobotsChecker {
    /// Create a new checker with an empty cache and a default HTTP client.
    ///
    /// The HTTP client is lazily built from [`crate::masterfetch::http::build_default_client`].
    /// If the client cannot be built, the checker operates in allow-by-default
    /// mode (all fetches fail -> all URLs allowed).
    #[must_use]
    pub fn new() -> Self {
        let client = crate::masterfetch::http::build_default_client().ok();
        Self {
            cache: Arc::new(Mutex::new(RobotsCache::new())),
            client,
        }
    }

    /// Create a new checker with a pre-populated cache and no HTTP client.
    ///
    /// This is the primary constructor for testing (NFR-003): inject
    /// pre-parsed rules and never touch the network. All `is_allowed` calls
    /// will be answered from the cache; uncached domains return `true`
    /// (allow-by-default, since the fetch "fails" with no client).
    ///
    /// # Examples
    ///
    /// ```
    /// use codemason_tools_extended::masterfetch::robots::{
    ///     RobotsCache, RobotsChecker, parse_robots_txt,
    /// };
    ///
    /// let mut cache = RobotsCache::new();
    /// cache.insert("example.com", parse_robots_txt("User-agent: *\nDisallow: /private/\n"));
    /// let checker = RobotsChecker::with_cache(cache);
    /// // No network call - answered from cache.
    /// ```
    #[must_use]
    pub fn with_cache(cache: RobotsCache) -> Self {
        Self {
            cache: Arc::new(Mutex::new(cache)),
            client: None,
        }
    }

    /// Create a new checker with a pre-populated cache and an explicit HTTP
    /// client (used by tests that drive `robots.txt` fetches against a local
    /// stub server).
    #[doc(hidden)]
    #[must_use]
    pub fn with_client(cache: RobotsCache, client: reqwest::Client) -> Self {
        Self {
            cache: Arc::new(Mutex::new(cache)),
            client: Some(client),
        }
    }

    /// Check whether `url` is allowed for `user_agent` per `robots.txt`.
    ///
    /// This is the primary entry point (FR-028). It:
    ///
    /// 1. Extracts the domain and path from `url`.
    /// 2. Checks the cache for fresh rules for that domain.
    /// 3. If no fresh rules are cached, fetches and parses `robots.txt`.
    /// 4. Evaluates the parsed rules against the path.
    ///
    /// **Allow-by-default**: returns `true` if:
    /// - The URL is invalid (malformed, no host, non-HTTP scheme).
    /// - The `robots.txt` fetch fails (network error, non-200, timeout).
    /// - The `robots.txt` fails to parse.
    /// - No matching rule group or path rule applies.
    ///
    /// Returns `false` only if `robots.txt` explicitly disallows the URL.
    ///
    /// # Errors
    ///
    /// Returns [`RobotsError`] only for invalid URLs (parse failure, no host,
    /// unsupported scheme). Network and parse failures of `robots.txt` itself
    /// do **not** produce errors - they result in `true` (allow).
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # async fn demo() -> anyhow::Result<()> {
    /// use codemason_tools_extended::masterfetch::robots::RobotsChecker;
    ///
    /// let checker = RobotsChecker::new();
    /// let allowed = checker.is_allowed("https://example.com/page", "*").await?;
    /// # Ok(()) }
    /// ```
    pub async fn is_allowed(&self, url: &str, user_agent: &str) -> Result<bool, RobotsError> {
        let parsed = Url::parse(url).map_err(|e| RobotsError::Parse(e.to_string()))?;
        let scheme = parsed.scheme();
        if scheme != "http" && scheme != "https" {
            return Err(RobotsError::UnsupportedScheme(scheme.to_string()));
        }
        let domain = parsed
            .host_str()
            .ok_or(RobotsError::NoHost)?
            .to_ascii_lowercase();
        let path = build_path(&parsed);

        // Check cache first.
        {
            let cache = self
                .cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(rules) = cache.get(&domain) {
                return Ok(rules.is_allowed(user_agent, &path));
            }
        }

        // Cache miss - fetch robots.txt, preserving scheme, host and port.
        let mut robots_url = parsed;
        robots_url.set_path("/robots.txt");
        robots_url.set_query(None);
        let rules = self.fetch_robots_txt(&domain, robots_url.as_str()).await;

        // Cache the result (even if fetch failed -> cache empty rules to
        // avoid refetching within TTL).
        {
            let mut cache = self
                .cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            cache.insert(&domain, rules.clone());
        }

        Ok(rules.is_allowed(user_agent, &path))
    }

    /// Fetch and parse `robots.txt` from the given URL.
    ///
    /// Returns empty (allow-all) rules on any failure (allow-by-default).
    async fn fetch_robots_txt(&self, domain: &str, robots_url: &str) -> RobotsRules {
        let Some(client) = &self.client else {
            // No HTTP client -> allow by default.
            tracing::debug!(
                domain,
                "no HTTP client available for robots.txt fetch - allowing by default"
            );
            return RobotsRules::default();
        };

        tracing::debug!(domain, url = %robots_url, "fetching robots.txt");

        let response = client
            .get(robots_url)
            .timeout(ROBOTS_FETCH_TIMEOUT)
            .send()
            .await;

        let response = match response {
            Ok(r) => r,
            Err(e) => {
                tracing::debug!(
                    domain,
                    error = %e,
                    "robots.txt fetch failed - allowing by default"
                );
                return RobotsRules::default();
            }
        };

        let status = response.status();
        if !status.is_success() {
            tracing::debug!(
                domain,
                status = status.as_u16(),
                "robots.txt returned non-200 - allowing by default"
            );
            // 404 or other error -> no robots.txt -> allow all.
            return RobotsRules::default();
        }

        // ANTIPAT 4.1: a robots.txt is small; a 512 KiB cap is ample and
        // prevents an unbounded read from a hostile origin.
        let body = match crate::masterfetch::http::read_body_capped(
            response,
            crate::masterfetch::http::MAX_SMALL_BODY_BYTES,
        )
        .await
        {
            Ok(t) => t,
            Err(e) => {
                tracing::debug!(
                    domain,
                    error = %e,
                    "failed to read robots.txt body - allowing by default"
                );
                return RobotsRules::default();
            }
        };

        let rules = parse_robots_txt(&body);
        tracing::debug!(domain, groups = rules.group_count(), "parsed robots.txt");
        rules
    }

    /// Clear all cached `robots.txt` rules.
    pub fn clear_cache(&self) {
        let mut cache = self
            .cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        cache.clear();
    }

    /// Return the number of cached domains (including expired entries).
    #[must_use]
    pub fn cache_len(&self) -> usize {
        self.cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }
}

impl Default for RobotsChecker {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for RobotsChecker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RobotsChecker")
            .field("cache", &self.cache)
            .field("client", &self.client.as_ref().map(|_| "reqwest::Client"))
            .finish()
    }
}
