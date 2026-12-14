//! Plan review for `--review-plan` runs (gap G5).
//!
//! A run started from the app carries an [`AppPlanGate`]. When the run's
//! configuration asks for plan review, the gate keeps the run's decision
//! channel in the App's [`PlanGates`] registry and publishes the proposed
//! queries as an `AgentNotice` carrying [`RESEARCH_PLAN_PREFIX`] and a
//! [`PlanNotice`]. The App turns that into [`PendingPlan`]
//! (`App::research_plan`), which the GUI's plan dialog edits, and the run
//! waits until [`App::research_plan_decide`] - the dialog's buttons or
//! `/research plan approve|cancel <name>` - sends the decision. A run nobody
//! answers is approved as proposed after the review timeout.
//!
//! Dependencies: `codemason-research` (the plan gate), `tokio` (the decision
//! channel).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use codemason_research::{PlanDecision, PlanGate, PlanProposal};
use codemason_types::event::Event;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use super::App;

/// Sentinel prefix of an `AgentNotice` that carries a [`PlanNotice`].
pub const RESEARCH_PLAN_PREFIX: &str = "\u{1}research-plan:";

/// The decision channels of the runs waiting for plan review, by item name.
pub type PlanGates = Arc<Mutex<HashMap<String, oneshot::Sender<PlanDecision>>>>;

/// A run's plan, published to the App.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanNotice {
    /// The research item.
    pub name: String,
    /// The run's topic.
    pub topic: String,
    /// The proposed queries.
    pub queries: Vec<String>,
    /// The review ended without a decision from the App (it timed out or the
    /// run stopped): the dialog for `name` closes.
    #[serde(default)]
    pub ended: bool,
}

impl PlanNotice {
    /// Encode as an `AgentNotice` message.
    #[must_use]
    pub fn to_notice(&self) -> String {
        format!(
            "{RESEARCH_PLAN_PREFIX}{}",
            serde_json::to_string(self).unwrap_or_default()
        )
    }

    /// Decode a message written by [`Self::to_notice`].
    #[must_use]
    pub fn from_notice(message: &str) -> Option<Self> {
        serde_json::from_str(message.strip_prefix(RESEARCH_PLAN_PREFIX)?).ok()
    }
}

/// The plan waiting for review, as the plan dialog edits it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingPlan {
    /// The research item.
    pub name: String,
    /// The run's topic.
    pub topic: String,
    /// The queries, one per line, as edited.
    pub queries: String,
}

/// The plan gate of a run started from the app.
#[derive(Debug, Clone)]
pub struct AppPlanGate {
    /// Where the run's decision channel is kept.
    pub gates: PlanGates,
    /// Where the plan is published.
    pub event_bus: Arc<codemason_types::event::EventBus>,
}

#[async_trait]
impl PlanGate for AppPlanGate {
    async fn review(&self, proposal: PlanProposal) -> PlanDecision {
        let (tx, rx) = oneshot::channel();
        {
            let Ok(mut gates) = self.gates.lock() else {
                // A poisoned registry cannot take the decision: search the
                // plan as proposed rather than stall the run.
                return PlanDecision::Approve(Vec::new());
            };
            gates.insert(proposal.name.clone(), tx);
        }
        // Runs however the wait ends, including when `decide` drops this
        // future at the review timeout or the run is cancelled.
        let _end = ReviewEnd {
            gates: self.gates.clone(),
            event_bus: self.event_bus.clone(),
            name: proposal.name.clone(),
        };
        let notice = PlanNotice {
            name: proposal.name,
            topic: proposal.topic,
            queries: proposal.queries,
            ended: false,
        };
        self.event_bus.publish(Event::AgentNotice {
            session_id: String::new(),
            message: notice.to_notice(),
        });
        // A dropped sender (the App replaced the entry) approves the plan as
        // proposed, like the timeout.
        rx.await.unwrap_or(PlanDecision::Approve(Vec::new()))
    }
}

/// Ends a plan review that the App did not decide.
///
/// Without it a review that timed out (or whose run stopped) would leave its
/// sender in [`PlanGates`] and the plan dialog open: the run searches while
/// the dialog still asks for approval, and Cancel run then fails because the
/// receiver is gone. On drop, a sender whose receiver is gone is removed and
/// a [`PlanNotice`] with `ended` set closes the dialog. A sender that is still
/// open belongs to a newer review of the same item and is left alone; one the
/// App already took (a decision) is not there.
struct ReviewEnd {
    gates: PlanGates,
    event_bus: Arc<codemason_types::event::EventBus>,
    name: String,
}

impl Drop for ReviewEnd {
    fn drop(&mut self) {
        let removed = {
            let Ok(mut gates) = self.gates.lock() else {
                return;
            };
            let stale = gates
                .get(&self.name)
                .is_some_and(oneshot::Sender::is_closed);
            stale && gates.remove(&self.name).is_some()
        };
        if removed {
            let notice = PlanNotice {
                name: self.name.clone(),
                topic: String::new(),
                queries: Vec::new(),
                ended: true,
            };
            self.event_bus.publish(Event::AgentNotice {
                session_id: String::new(),
                message: notice.to_notice(),
            });
        }
    }
}

impl App {
    /// Show a published plan for review.
    ///
    /// # Arguments
    ///
    /// * `message` - the `AgentNotice` text, starting with
    ///   [`RESEARCH_PLAN_PREFIX`].
    pub(crate) fn on_research_plan_notice(&mut self, message: &str) {
        let Some(notice) = PlanNotice::from_notice(message) else {
            tracing::warn!("undecodable research plan notice");
            return;
        };
        if notice.ended {
            if self
                .research_plan
                .as_ref()
                .is_some_and(|plan| plan.name == notice.name)
            {
                self.research_plan = None;
                self.status = format!(
                    "research: '{}' no longer waits for plan approval",
                    notice.name
                );
            }
            return;
        }
        self.status = format!(
            "research: '{}' is waiting for plan approval (/research plan approve {})",
            notice.name, notice.name
        );
        self.research_plan = Some(Box::new(PendingPlan {
            name: notice.name,
            topic: notice.topic,
            queries: notice.queries.join("\n"),
        }));
    }

    /// Answer run `name`'s plan review.
    ///
    /// # Arguments
    ///
    /// * `name` - the research item whose run is waiting.
    /// * `decision` - approve (with the queries to search, empty for the
    ///   proposal) or cancel.
    ///
    /// # Returns
    ///
    /// A line for the transcript, or why no run took the decision.
    ///
    /// # Errors
    ///
    /// Returns a message when no run of `name` is waiting for review.
    pub fn research_plan_decide(
        &mut self,
        name: &str,
        decision: PlanDecision,
    ) -> Result<String, String> {
        if self.research_plan.as_ref().is_some_and(|p| p.name == name) {
            self.research_plan = None;
        }
        let sender = self
            .research_plan_gates
            .lock()
            .map_err(|_| "the plan registry is unavailable".to_string())?
            .remove(name);
        let Some(sender) = sender else {
            return Err(format!("no run of '{name}' is waiting for plan approval"));
        };
        let line = match &decision {
            PlanDecision::Approve(_) => format!("Plan approved; '{name}' is searching."),
            PlanDecision::Cancel => format!("Plan cancelled; '{name}' stopped."),
        };
        sender
            .send(decision)
            .map_err(|_| format!("the run of '{name}' is no longer waiting"))?;
        Ok(line)
    }

    /// Answer the plan the dialog shows with its edited queries.
    ///
    /// # Arguments
    ///
    /// * `approve` - `true` to start the search, `false` to cancel the run.
    pub fn research_plan_from_dialog(&mut self, approve: bool) {
        let Some(plan) = self.research_plan.clone() else {
            return;
        };
        let decision = if approve {
            PlanDecision::Approve(plan.queries.lines().map(str::to_string).collect())
        } else {
            PlanDecision::Cancel
        };
        match self.research_plan_decide(&plan.name, decision) {
            Ok(line) | Err(line) => self.status = format!("research: {line}"),
        }
    }
}
