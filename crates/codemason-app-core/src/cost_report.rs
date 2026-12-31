//! What a session cost, as `/cost` shows it, and the cost field of the line that
//! ends a turn.
//!
//! The numbers come from the stored parts of the session's turns and from the
//! requests of a turn that is not stored yet; [`CostReport`] only writes them
//! down. Dependencies: `chrono`, `codemason_agent::cost` (the date of the
//! built-in prices), `codemason_types::cost` (states and amounts).

use std::collections::BTreeMap;
use std::sync::LazyLock;

use chrono::{DateTime, Local, Utc};
use codemason_agent::cost::Catalog;
use codemason_types::cost::{CostPart, CostState, combine_states, format_cost};

/// Decimals of the amounts in the report.
const DECIMALS: usize = 2;

/// The date of the built-in prices. Reading it parses all of them.
static BUILT_IN_FROM: LazyLock<DateTime<Utc>> = LazyLock::new(|| Catalog::snapshot().fetched_at());

/// Everything that `/cost` shows.
#[derive(Debug, Clone, PartialEq)]
pub struct CostReport {
    /// What the session itself used.
    pub parts: Vec<CostPart>,
    /// What the sessions below it used.
    pub subagents: Vec<CostPart>,
    /// The age of the session; `None` when it is not known.
    pub duration: Option<String>,
    /// When the prices in use were downloaded, or last found to be unchanged.
    pub prices_from: DateTime<Utc>,
    /// Whether the daily refresh of the prices is on.
    pub refresh_on: bool,
    /// Whether the last refresh failed.
    pub refresh_failed: bool,
}

impl CostReport {
    /// Writes the report, one fact per line and with a line break at the end, so
    /// that more lines can follow.
    #[must_use]
    pub fn render(&self) -> String {
        let own = Usage::of(&self.parts);
        let cached = match own.cached {
            0 => String::new(),
            cached => format!(" ({cached} cached)"),
        };
        let mut lines = vec![
            "From: /cost".to_string(),
            format!("Samples: {}", own.samples),
            format!(
                "Session duration: {}",
                self.duration.as_deref().unwrap_or("unknown")
            ),
            format!(
                "Total tokens: {} input{cached} / {} output",
                own.input, own.output
            ),
        ];
        if let Some(cost) = own.cost(DECIMALS) {
            lines.push(format!("Estimated cost: {cost}"));
        }

        let mut by_provider: BTreeMap<&str, Vec<&CostPart>> = BTreeMap::new();
        for part in &self.parts {
            let provider = match part.provider_id.as_str() {
                // A turn from before the providers were stored.
                "" => "provider not recorded",
                provider => provider,
            };
            by_provider.entry(provider).or_default().push(part);
        }
        if !by_provider.is_empty() {
            lines.push("By provider:".to_string());
        }
        for (provider, parts) in by_provider {
            lines.push(format!("  - {provider}: {}", Usage::of(parts).line()));
        }

        if !self.subagents.is_empty() {
            lines.push(format!("Sub-agents: {}", Usage::of(&self.subagents).line()));
            let all = Usage::of(self.parts.iter().chain(&self.subagents));
            if let Some(cost) = all.cost(DECIMALS) {
                lines.push(format!("Total with sub-agents: {cost}"));
            }
        }
        lines.push(prices_line(
            self.prices_from,
            self.refresh_on,
            self.refresh_failed,
        ));
        lines.join("\n") + "\n"
    }
}

/// Says which prices are in use: those `from` a download, or the ones in the
/// binary, and whether they are refreshed.
pub(crate) fn prices_line(from: DateTime<Utc>, refresh_on: bool, refresh_failed: bool) -> String {
    let source = if from == *BUILT_IN_FROM {
        // A date only, which another time zone must not change.
        format!("built in, {}", from.format("%Y-%m-%d"))
    } else {
        let local = from.with_timezone(&Local);
        format!("models.dev, {}", local.format("%Y-%m-%d"))
    };
    let switch = if refresh_on { "on" } else { "off" };
    let failed = if refresh_failed {
        ", last refresh failed"
    } else {
        ""
    };
    format!("Prices: {source}. Daily refresh: {switch}{failed}")
}

/// Writes the cost field of the line that ends a turn: what the turn cost, and
/// what the `subagents` cost that ended during it, where `None` stands for costs
/// that could not be read. Returns `None` when nothing of it is billed.
pub(crate) fn turn_cost(
    state: CostState,
    usd: f64,
    subagents: Option<&[CostPart]>,
    decimals: usize,
) -> Option<String> {
    let own = format_cost(state, usd, decimals);
    let theirs = match subagents {
        Some(parts) => Usage::of(parts).cost(decimals),
        None => format_cost(CostState::Unknown, 0.0, decimals),
    };
    let theirs = theirs.map(|cost| format!("sub-agents {cost}"));
    let fields: Vec<String> = own.into_iter().chain(theirs).collect();
    (!fields.is_empty()).then(|| fields.join(" + "))
}

/// The sum of some parts.
struct Usage {
    samples: u64,
    input: u64,
    output: u64,
    cached: u64,
    usd: f64,
    state: CostState,
}

impl Usage {
    fn of<'a>(parts: impl IntoIterator<Item = &'a CostPart>) -> Self {
        let mut sum = Self {
            samples: 0,
            input: 0,
            output: 0,
            cached: 0,
            usd: 0.0,
            // Without any part nothing was billed.
            state: CostState::NotBilled,
        };
        for part in parts {
            // The requests of an old turn were not counted: it had at least one.
            sum.samples += part.requests.max(1);
            sum.input += part.input_tokens;
            sum.output += part.output_tokens;
            sum.cached += part.cache_read_tokens;
            sum.usd += part.cost_usd;
            sum.state = combine_states([sum.state, part.state]);
        }
        sum
    }

    /// The cost, or `None` when it is not billed.
    fn cost(&self, decimals: usize) -> Option<String> {
        format_cost(self.state, self.usd, decimals)
    }

    /// The cost, if there is one, with the tokens and the samples.
    fn line(&self) -> String {
        let used = format!(
            "{} in / {} out, {} samples",
            self.input, self.output, self.samples
        );
        match self.cost(DECIMALS) {
            Some(cost) => format!("{cost} ({used})"),
            None => used,
        }
    }
}
