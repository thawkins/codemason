//! Process-wide research run counters (R-51).
//!
//! A run reports how much work it did: LLM requests, the tokens the provider
//! reported, page bytes fetched, and the time spent in each
//! [`SessionPhase`]. These are what `docs/researchplan.md` Phase 7 measures
//! a run by, before and after the Phase 1 engine changes.
//!
//! The counts are process-wide atomics, bumped at the few places a request
//! leaves the process: the four `client.chat` calls (synthesis and other
//! completions, subject summaries, the planner, the query decomposer) and the
//! web gatherer's page fetches. They are not threaded through each engine
//! because a run builds its engines in many places (the agent adapter, the
//! per-phase model factory, the page summarizer, the deck model); a counter
//! at the request site cannot miss one of them. The cost is that two runs in
//! one process share the counts: [`RunCounters::since`] is exact for the CLI,
//! which runs one research session per process, and an upper bound anywhere
//! else.
//!
//! [`PhaseClock`] times the phases from the [`SessionEvent::Phase`] events
//! an observer already receives, so the session needs no timing code.
//!
//! [`SessionEvent::Phase`]: crate::session::SessionEvent::Phase

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::session::SessionPhase;

static LLM_CALLS: AtomicU64 = AtomicU64::new(0);
static INPUT_TOKENS: AtomicU64 = AtomicU64::new(0);
static OUTPUT_TOKENS: AtomicU64 = AtomicU64::new(0);
static BYTES_FETCHED: AtomicU64 = AtomicU64::new(0);

/// Count one LLM request, made whether or not it succeeds: a failed request
/// still costs time and, often, money.
pub fn record_llm_call() {
    LLM_CALLS.fetch_add(1, Relaxed);
}

/// Add the token usage a provider reported for one request.
///
/// # Arguments
///
/// * `input_tokens` - prompt tokens.
/// * `output_tokens` - answer tokens.
pub fn record_llm_usage(input_tokens: u64, output_tokens: u64) {
    INPUT_TOKENS.fetch_add(input_tokens, Relaxed);
    OUTPUT_TOKENS.fetch_add(output_tokens, Relaxed);
}

/// Add the body size of one fetched page.
///
/// # Arguments
///
/// * `bytes` - the page body's length in bytes.
pub fn record_fetch(bytes: usize) {
    BYTES_FETCHED.fetch_add(u64::try_from(bytes).unwrap_or(u64::MAX), Relaxed);
}

/// A reading of the process-wide counters; subtract two with [`Self::since`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RunCounters {
    /// LLM requests made.
    pub llm_calls: u64,
    /// Prompt tokens the providers reported.
    pub input_tokens: u64,
    /// Answer tokens the providers reported.
    pub output_tokens: u64,
    /// Page body bytes fetched.
    pub bytes_fetched: u64,
}

impl RunCounters {
    /// The counters as they stand now.
    #[must_use]
    pub fn snapshot() -> Self {
        Self {
            llm_calls: LLM_CALLS.load(Relaxed),
            input_tokens: INPUT_TOKENS.load(Relaxed),
            output_tokens: OUTPUT_TOKENS.load(Relaxed),
            bytes_fetched: BYTES_FETCHED.load(Relaxed),
        }
    }

    /// The work done between `before` and this reading.
    ///
    /// # Arguments
    ///
    /// * `before` - the earlier reading.
    #[must_use]
    pub fn since(self, before: Self) -> Self {
        Self {
            llm_calls: self.llm_calls.saturating_sub(before.llm_calls),
            input_tokens: self.input_tokens.saturating_sub(before.input_tokens),
            output_tokens: self.output_tokens.saturating_sub(before.output_tokens),
            bytes_fetched: self.bytes_fetched.saturating_sub(before.bytes_fetched),
        }
    }
}

/// Times each [`SessionPhase`] of one run from its phase events.
#[derive(Debug)]
pub struct PhaseClock {
    started: Instant,
    current: Option<(SessionPhase, Instant)>,
    totals: Vec<(SessionPhase, Duration)>,
}

impl Default for PhaseClock {
    fn default() -> Self {
        Self::new()
    }
}

impl PhaseClock {
    /// A clock whose total starts now.
    #[must_use]
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
            current: None,
            totals: Vec::new(),
        }
    }

    /// Close the running phase and start `phase`. A phase entered twice (a
    /// supervisor run re-enters some) adds to its earlier time.
    ///
    /// # Arguments
    ///
    /// * `phase` - the phase the run has entered.
    pub fn enter(&mut self, phase: SessionPhase) {
        self.close(Instant::now());
        self.current = Some((phase, Instant::now()));
    }

    /// Close the running phase and return the total and per-phase times, in
    /// the order the phases were first entered.
    #[must_use]
    pub fn finish(mut self) -> (Duration, Vec<(SessionPhase, Duration)>) {
        let now = Instant::now();
        self.close(now);
        (now.duration_since(self.started), self.totals)
    }

    fn close(&mut self, now: Instant) {
        if let Some((phase, since)) = self.current.take() {
            let spent = now.duration_since(since);
            match self.totals.iter_mut().find(|(p, _)| *p == phase) {
                Some((_, total)) => *total += spent,
                None => self.totals.push((phase, spent)),
            }
        }
    }
}

/// One line summarising a run's work, for the end of a CLI run:
/// `run: 312.4s (web 120.1s, synthesize 150.0s); 42 LLM calls, 120000 in /
/// 30000 out tokens; 3.2 MB fetched`.
///
/// # Arguments
///
/// * `total` - the run's wall-clock time.
/// * `phases` - per-phase times, as [`PhaseClock::finish`] returns them.
/// * `counters` - the run's counts, as [`RunCounters::since`] returns them.
#[must_use]
pub fn summary_line(
    total: Duration,
    phases: &[(SessionPhase, Duration)],
    counters: RunCounters,
) -> String {
    let phases = phases
        .iter()
        .map(|(phase, spent)| format!("{} {:.1}s", phase.as_str(), spent.as_secs_f64()))
        .collect::<Vec<_>>()
        .join(", ");
    // Lossy for byte counts past 2^53, which no run reaches.
    #[allow(clippy::cast_precision_loss)]
    let megabytes = counters.bytes_fetched as f64 / 1_000_000.0;
    format!(
        "run: {:.1}s ({phases}); {} LLM calls, {} in / {} out tokens; {megabytes:.1} MB fetched",
        total.as_secs_f64(),
        counters.llm_calls,
        counters.input_tokens,
        counters.output_tokens,
    )
}
