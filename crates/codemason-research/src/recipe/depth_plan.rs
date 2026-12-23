//! The one table of limits each depth sets for each research type.
//!
//! The screen, the commands and the engine all read these numbers, so a hint
//! cannot disagree with a run. Depends on [`crate::run_config`] for `Depth` and
//! `Tier`, and takes today's report defaults from [`crate::web_gatherer`],
//! [`crate::limits`] and [`crate::session`].

use super::compare::understand::items;
use super::compare::{distinct_names, name_key};
use super::kind::ResearchKind;
use crate::limits::DEFAULT_MAX_FINDINGS;
use crate::run_config::{Depth, Tier};
use crate::session::{DEFAULT_WEB_PHASE_TIMEOUT_SECS, SessionConfig};
use crate::web_gatherer::DEFAULT_MAX_QUERIES;

/// The most alternatives one comparison holds.
pub const MAX_ALTERNATIVES: usize = 12;

/// Pages read per alternative in one round that goes back for empty cells.
pub(crate) const GAP_PAGES_PER_ALTERNATIVE: usize = 2;

/// Limits for a report run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReportPlan {
    /// Pipeline tier.
    pub tier: Tier,
    /// Most search queries in the main sweep. Deep also asks follow-up rounds,
    /// whose number [`Depth::engine_config`] sets.
    pub max_queries: usize,
    /// Most pages read per query; `None` reads every relevant hit.
    pub pages_per_query: Option<usize>,
    /// Most findings kept.
    pub max_findings: usize,
    /// Web search time limit in seconds.
    pub web_secs: u64,
}

/// Limits for a comparison run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComparePlan {
    /// Alternatives compared when the user gives no number.
    pub alternatives: usize,
    /// Most properties compared.
    pub properties: usize,
    /// Searches to find alternatives.
    pub discovery_queries: usize,
    /// Pages read per finding search.
    pub discovery_pages: usize,
    /// Searches per alternative.
    pub queries_per_alternative: usize,
    /// Pages read per alternative search.
    pub pages_per_query: usize,
    /// Rounds that go back for empty cells.
    pub gap_rounds: usize,
    /// Web search time limit in seconds.
    pub web_secs: u64,
}

/// Limits for a tracker run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackPlan {
    /// Search queries for new and changed items.
    pub queries: usize,
    /// Pages read per search.
    pub pages_per_query: usize,
    /// Most NEW items added in one run. Earlier items are never dropped.
    pub max_items: usize,
    /// Most earlier items re-checked.
    pub max_rechecks: usize,
    /// Extra searches per re-checked item, beyond reading its page again.
    pub recheck_searches: usize,
    /// Web search time limit in seconds.
    pub web_secs: u64,
}

/// The most web work a run can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    /// Most searches.
    pub searches: usize,
    /// Most pages read.
    pub pages: usize,
}

impl Bounds {
    /// These bounds under a cap of `most` searches, each of which reads up to
    /// `per_search` pages, beside `unsearched` pages read without a search.
    fn capped(self, most: Option<usize>, per_search: usize, unsearched: usize) -> Self {
        let searches = most.map_or(self.searches, |most| most.min(self.searches));
        Self {
            searches,
            pages: self.pages.min(searches * per_search + unsearched),
        }
    }
}

/// Report limits for `depth`. Standard is the default run without a depth.
#[must_use]
pub const fn report_plan(depth: Depth) -> ReportPlan {
    let standard = ReportPlan {
        tier: Tier::Full,
        max_queries: DEFAULT_MAX_QUERIES,
        pages_per_query: None,
        max_findings: DEFAULT_MAX_FINDINGS,
        web_secs: DEFAULT_WEB_PHASE_TIMEOUT_SECS,
    };
    match depth {
        Depth::Shallow => ReportPlan {
            tier: Tier::Light,
            max_queries: 5,
            pages_per_query: Some(3),
            max_findings: 8,
            web_secs: 60,
        },
        Depth::Standard => standard,
        Depth::Deep => ReportPlan {
            web_secs: 600,
            ..standard
        },
    }
}

/// Comparison limits for `depth`.
#[must_use]
pub const fn compare_plan(depth: Depth) -> ComparePlan {
    match depth {
        Depth::Shallow => ComparePlan {
            alternatives: 3,
            properties: 5,
            discovery_queries: 2,
            discovery_pages: 3,
            queries_per_alternative: 2,
            pages_per_query: 2,
            gap_rounds: 0,
            web_secs: 120,
        },
        Depth::Standard => ComparePlan {
            alternatives: 5,
            properties: 8,
            discovery_queries: 3,
            discovery_pages: 4,
            queries_per_alternative: 3,
            pages_per_query: 2,
            gap_rounds: 1,
            web_secs: 300,
        },
        Depth::Deep => ComparePlan {
            alternatives: 8,
            properties: 12,
            discovery_queries: 5,
            discovery_pages: 4,
            queries_per_alternative: 4,
            pages_per_query: 3,
            gap_rounds: 2,
            web_secs: 900,
        },
    }
}

/// Tracker limits for `depth`.
#[must_use]
pub const fn track_plan(depth: Depth) -> TrackPlan {
    match depth {
        Depth::Shallow => TrackPlan {
            queries: 5,
            pages_per_query: 3,
            max_items: 15,
            max_rechecks: 10,
            recheck_searches: 0,
            web_secs: 90,
        },
        Depth::Standard => TrackPlan {
            queries: 12,
            pages_per_query: 3,
            max_items: 30,
            max_rechecks: 20,
            recheck_searches: 1,
            web_secs: 240,
        },
        Depth::Deep => TrackPlan {
            queries: 20,
            pages_per_query: 4,
            max_items: 60,
            max_rechecks: 40,
            recheck_searches: 2,
            web_secs: 720,
        },
    }
}

impl ComparePlan {
    /// The most web work a comparison of `alternatives` options can do.
    #[must_use]
    pub const fn bounds(&self, alternatives: usize) -> Bounds {
        let gap_searches = alternatives * self.gap_rounds;
        let option_searches = alternatives * self.queries_per_alternative;
        Bounds {
            searches: self.discovery_queries + option_searches + gap_searches,
            pages: self.discovery_queries * self.discovery_pages
                + option_searches * self.pages_per_query
                + gap_searches * GAP_PAGES_PER_ALTERNATIVE,
        }
    }
}

impl TrackPlan {
    /// The most web work a run can do. A re-check reads its item's page, plus
    /// one page per extra search.
    #[must_use]
    pub const fn bounds(&self) -> Bounds {
        let recheck_searches = self.max_rechecks * self.recheck_searches;
        Bounds {
            searches: self.queries + recheck_searches,
            pages: self.queries * self.pages_per_query + self.max_rechecks + recheck_searches,
        }
    }
}

/// The one-line statement of what a run can cost.
///
/// `config` is the run's own, fully resolved configuration (see
/// [`build_session_config`](crate::build_session_config)), so the line states
/// the limits the run will use, wherever they were set. The engine learns the
/// number of alternatives of a comparison only while it runs; the line counts
/// everything that can be one, so that it does not promise too little.
///
/// # Arguments
///
/// * `config` - what the run would start with.
#[must_use]
pub fn cost_line(config: &SessionConfig) -> String {
    let depth = config.analysis.depth.unwrap_or(Depth::Standard);
    let most = config.web.max_search_calls;
    let work = match config.recipe.kind {
        ResearchKind::Report => report_sentence(config, depth, most),
        ResearchKind::Compare => {
            let plan = compare_plan(depth);
            let named = &config.recipe.alternatives;
            let count = most_alternatives(&plan, &config.input.topic, named);
            let per_search = plan
                .discovery_pages
                .max(plan.pages_per_query)
                .max(GAP_PAGES_PER_ALTERNATIVE);
            bounds_sentence(plan.bounds(count).capped(most, per_search, 0))
        }
        ResearchKind::Track => {
            let plan = track_plan(depth);
            let bounds = plan.bounds();
            // Reading an item's own page again takes no search.
            bounds_sentence(bounds.capped(most, plan.pages_per_query, plan.max_rechecks))
        }
    };
    format!(
        "{work} {}",
        time_sentence(config.web.web_phase_timeout_secs)
    )
}

/// What a report run can search and read.
fn report_sentence(config: &SessionConfig, depth: Depth, most: Option<usize>) -> String {
    let queries = Some(config.web.max_queries).filter(|queries| *queries > 0);
    let searches = match (queries, most) {
        (Some(queries), Some(most)) => Some(queries.min(most)),
        (queries, most) => queries.or(most),
    };
    match (config.web.pages_per_query, depth, searches) {
        (Some(pages), _, Some(searches)) => bounds_sentence(Bounds {
            searches,
            pages: searches.saturating_mul(pages),
        }),
        (Some(pages), _, None) => {
            format!("No limit on searches; reads up to {pages} pages for each.")
        }
        (None, Depth::Deep, _) => match most {
            Some(most) => format!(
                "Rounds of follow-up searches, up to {most} in all; reads every relevant page."
            ),
            None => "Rounds of follow-up searches; reads every relevant page.".to_string(),
        },
        (None, Depth::Shallow | Depth::Standard, Some(searches)) => format!(
            "Up to {}; reads every relevant page.",
            counted(searches, "search", "searches")
        ),
        (None, Depth::Shallow | Depth::Standard, None) => {
            "No limit on searches; reads every relevant page.".to_string()
        }
    }
}

/// When the web search of a run stops.
fn time_sentence(secs: Option<u64>) -> String {
    match secs.filter(|secs| *secs > 0) {
        None => "Web search has no time limit.".to_string(),
        // Whole or half minutes, which `f64` prints exactly.
        Some(secs) if secs % 30 == 0 && secs >= 60 => {
            format!("Web search stops at {} min.", secs as f64 / 60.0)
        }
        Some(secs) => format!("Web search stops at {secs} s."),
    }
}

/// The most alternatives a comparison of `topic` can hold, with `named` given
/// by hand.
///
/// The model reads the names in a topic; without it, the parts of a list ("A, B
/// and C") and a plain number ("compare 8 phones") are taken for them. Both are
/// guesses, so they only ever raise the number.
fn most_alternatives(plan: &ComparePlan, topic: &str, named: &[String]) -> usize {
    let named: Vec<String> = distinct_names(named).iter().map(|n| name_key(n)).collect();
    let parts = items(topic);
    let listed = if parts.len() < 2 {
        0
    } else {
        let keys = parts.iter().map(|part| {
            let words: Vec<&str> = part.iter().map(|(_, word)| *word).collect();
            name_key(&words.join(" "))
        });
        keys.filter(|key| !named.iter().any(|name| key.contains(name.as_str())))
            .count()
    };
    stated_count(topic)
        .unwrap_or(plan.alternatives)
        .max(named.len() + listed)
        .max(plain_count(topic))
        .min(MAX_ALTERNATIVES)
}

/// The largest number in `topic` that can ask for that many options, as in
/// "compare 8 phones" or "the five best phones"; 0 when there is none.
fn plain_count(topic: &str) -> usize {
    const NUMBERS: [&str; 11] = [
        "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve",
    ];
    let words = plain_words(topic);
    let count = |word: &str| {
        let spelled = NUMBERS.iter().position(|number| *number == word);
        spelled.map(|at| at + 2).or_else(|| count_word(word))
    };
    let leads = |at: usize| {
        at.checked_sub(1).is_none_or(|before| {
            matches!(
                words[before].as_str(),
                "top" | "best" | "the" | "compare" | "find" | "list" | "me" | "are" | "of"
            )
        })
    };
    (0..words.len())
        .filter(|at| leads(*at))
        .filter_map(|at| count(&words[at]))
        .max()
        .unwrap_or(0)
}

/// `count` with the word for it.
fn counted(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

fn bounds_sentence(bounds: Bounds) -> String {
    format!(
        "Up to {} and {}.",
        counted(bounds.searches, "search", "searches"),
        counted(bounds.pages, "page", "pages")
    )
}

/// The words of `topic` in lower case, without the punctuation around them.
fn plain_words(topic: &str) -> Vec<String> {
    topic
        .split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| ",.:;!?()\"'".contains(c))
                .to_lowercase()
        })
        .collect()
}

/// The number of alternatives `topic` asks for, as in "top 5", "best 3" or
/// "5 best", capped at [`MAX_ALTERNATIVES`]. `None` when it states none.
#[must_use]
pub fn stated_count(topic: &str) -> Option<usize> {
    let words = plain_words(topic);
    (0..words.len()).find_map(|i| {
        let count = count_word(&words[i])?;
        let before = i.checked_sub(1).map(|p| words[p].as_str());
        let after = words.get(i + 1).map(String::as_str);
        // "5 best" needs a lead-in word, so that the model number in
        // "iPhone 15 best features" is not taken for a count.
        let leads = matches!(
            before,
            None | Some("the" | "compare" | "find" | "list" | "me" | "are" | "of")
        );
        let wanted = matches!(before, Some("top" | "best")) || (after == Some("best") && leads);
        wanted.then_some(count.min(MAX_ALTERNATIVES))
    })
}

/// A bare whole number that can be a count: not zero, and at most three digits
/// so that a year is not read as one.
fn count_word(word: &str) -> Option<usize> {
    if word.len() > 3 || !word.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    word.parse().ok().filter(|n| *n > 0)
}
