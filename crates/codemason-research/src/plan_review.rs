//! Plan review before a run's web search (gap G5).
//!
//! With `--review-plan` (`SessionConfig::review_plan`) a run builds its search
//! plan - the queries the query decomposer makes from the topic - and hands it
//! to the session's [`PlanGate`] before any web search runs. The gate answers
//! with a [`PlanDecision`]:
//!
//! - [`PlanDecision::Approve`] with the queries to search, possibly edited:
//!   they are searched as given, with no second decomposition;
//! - [`PlanDecision::Cancel`]: the run stops as a cancelled run.
//!
//! A gate that does not answer within the review timeout approves the plan as
//! proposed, so an unattended run never hangs. A session with no gate (the
//! CLI, the HTTP server, a scheduled update) does not pause at all.
//!
//! Dependencies: `async-trait`.

use std::time::Duration;

use async_trait::async_trait;

/// How long a run waits for a decision when the configuration gives no
/// timeout.
pub const DEFAULT_REVIEW_TIMEOUT: Duration = Duration::from_mins(5);

/// The plan a run proposes before it searches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanProposal {
    /// The research item's name.
    pub name: String,
    /// The run's topic.
    pub topic: String,
    /// The queries the run would search.
    pub queries: Vec<String>,
}

/// The answer to a [`PlanProposal`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanDecision {
    /// Search these queries. An empty list approves the proposal unchanged.
    Approve(Vec<String>),
    /// Stop the run.
    Cancel,
}

/// Something that reviews a run's plan: in the app, the person at the
/// review dialog.
#[async_trait]
pub trait PlanGate: Send + Sync {
    /// Wait for the decision on `proposal`.
    async fn review(&self, proposal: PlanProposal) -> PlanDecision;
}

/// The queries an approval searches: the approved ones trimmed, with blank
/// lines and repeats dropped, or the proposal's when none are left.
///
/// # Arguments
///
/// * `proposed` - the proposal's queries.
/// * `approved` - the queries the reviewer approved.
///
/// # Returns
///
/// The queries to search.
#[must_use]
pub fn approved_queries(proposed: &[String], approved: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for query in approved.iter().map(|q| q.trim()).filter(|q| !q.is_empty()) {
        if !out.iter().any(|seen| seen == query) {
            out.push(query.to_string());
        }
    }
    if out.is_empty() {
        proposed.to_vec()
    } else {
        out
    }
}

/// Wait for `gate`'s decision on `proposal`, approving it unchanged when the
/// gate does not answer within `timeout`.
///
/// # Arguments
///
/// * `gate` - the reviewer.
/// * `proposal` - the plan.
/// * `timeout` - how long to wait; `Duration::ZERO` means
///   [`DEFAULT_REVIEW_TIMEOUT`].
///
/// # Returns
///
/// `Some(queries)` to search, or `None` when the run is cancelled.
pub async fn decide(
    gate: &dyn PlanGate,
    proposal: PlanProposal,
    timeout: Duration,
) -> Option<Vec<String>> {
    let timeout = if timeout.is_zero() {
        DEFAULT_REVIEW_TIMEOUT
    } else {
        timeout
    };
    let proposed = proposal.queries.clone();
    match tokio::time::timeout(timeout, gate.review(proposal)).await {
        Ok(PlanDecision::Approve(approved)) => Some(approved_queries(&proposed, &approved)),
        Ok(PlanDecision::Cancel) => None,
        Err(_) => {
            tracing::info!("research: plan review timed out; approving the plan as proposed");
            Some(proposed)
        }
    }
}
