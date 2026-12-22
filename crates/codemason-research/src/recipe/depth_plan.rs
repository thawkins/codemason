//! The one table of limits each depth sets for each research type.
//!
//! The screen, the commands and the engine all read these numbers, so a hint
//! cannot disagree with a run. Depends on [`crate::run_config`] for `Depth` and
//! `Tier`, and takes today's report defaults from [`crate::web_gatherer`],
//! [`crate::limits`] and [`crate::session`].

use super::kind::ResearchKind;
use crate::limits::DEFAULT_MAX_FINDINGS;
use crate::run_config::{Depth, Tier};
use crate::session::DEFAULT_WEB_PHASE_TIMEOUT_SECS;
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
/// `depth` picks the limits and `topic` supplies the number of alternatives of
/// a comparison, when it states one.
#[must_use]
pub fn cost_line(kind: ResearchKind, depth: Depth, topic: &str) -> String {
    let (work, web_secs) = match kind {
        ResearchKind::Report => {
            let plan = report_plan(depth);
            let queries = plan.max_queries;
            let work = match (plan.pages_per_query, depth) {
                (Some(pages), _) => {
                    format!("Up to {queries} searches and {} pages.", queries * pages)
                }
                (None, Depth::Deep) => {
                    "Rounds of follow-up searches; reads every relevant page.".to_string()
                }
                (None, Depth::Shallow | Depth::Standard) => {
                    format!("Up to {queries} searches; reads every relevant page.")
                }
            };
            (work, plan.web_secs)
        }
        ResearchKind::Compare => {
            let plan = compare_plan(depth);
            let bounds = plan.bounds(stated_count(topic).unwrap_or(plan.alternatives));
            (bounds_sentence(bounds), plan.web_secs)
        }
        ResearchKind::Track => {
            let plan = track_plan(depth);
            (bounds_sentence(plan.bounds()), plan.web_secs)
        }
    };
    // Web limits are whole or half minutes, which `f64` prints exactly.
    let minutes = web_secs as f64 / 60.0;
    format!("{work} Web search stops at {minutes} min.")
}

fn bounds_sentence(bounds: Bounds) -> String {
    format!(
        "Up to {} searches and {} pages.",
        bounds.searches, bounds.pages
    )
}

/// The number of alternatives `topic` asks for, as in "top 5", "best 3" or
/// "5 best", capped at [`MAX_ALTERNATIVES`]. `None` when it states none.
#[must_use]
pub fn stated_count(topic: &str) -> Option<usize> {
    let words: Vec<String> = topic
        .split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| ",.:;!?()\"'".contains(c))
                .to_lowercase()
        })
        .collect();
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
