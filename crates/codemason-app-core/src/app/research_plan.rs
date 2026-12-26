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
//! One plan is on screen; the others wait behind it, oldest first, and the
//! next one is shown when it is decided or its run stops waiting. A plan
//! belongs to its project folder and item name ([`PlanKey`]).
//!
//! Dependencies: `codemason-research` (the plan gate), `tokio` (the decision
//! channel).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use codemason_research::{PlanDecision, PlanGate, PlanProposal};
use codemason_types::event::Event;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use super::App;
use super::session_ops::recover_poisoned;

/// Sentinel prefix of an `AgentNotice` that carries a [`PlanNotice`].
pub const RESEARCH_PLAN_PREFIX: &str = "\u{1}research-plan:";

/// Which run a plan belongs to. Items of two projects can have the same name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlanKey {
    /// The project folder of the run.
    pub project: String,
    /// The research item.
    pub name: String,
}

impl PlanKey {
    /// The key of item `name` in the project folder `project`.
    #[must_use]
    pub fn new(project: &Path, name: &str) -> Self {
        Self {
            project: project.to_string_lossy().into_owned(),
            name: name.to_string(),
        }
    }
}

/// The decision channels of the runs waiting for plan review.
pub type PlanGates = Arc<Mutex<HashMap<PlanKey, oneshot::Sender<PlanDecision>>>>;

/// A run's plan, published to the App.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanNotice {
    /// The project folder of the run.
    pub project: String,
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
    /// The project folder of the run.
    pub project: String,
    /// The research item.
    pub name: String,
    /// The run's topic.
    pub topic: String,
    /// The queries, one per line, as edited.
    pub queries: String,
}

impl PendingPlan {
    /// Whether this is the plan of `key`.
    fn is_for(&self, key: &PlanKey) -> bool {
        self.project == key.project && self.name == key.name
    }
}

/// The plan gate of a run started from the app.
#[derive(Debug, Clone)]
pub struct AppPlanGate {
    /// Where the run's decision channel is kept.
    pub gates: PlanGates,
    /// Where the plan is published.
    pub event_bus: Arc<codemason_types::event::EventBus>,
    /// The project folder of the run.
    pub project: PathBuf,
}

#[async_trait]
impl PlanGate for AppPlanGate {
    async fn review(&self, proposal: PlanProposal) -> PlanDecision {
        let (tx, rx) = oneshot::channel();
        let key = PlanKey::new(&self.project, &proposal.name);
        {
            let Ok(mut gates) = self.gates.lock() else {
                // A poisoned registry cannot take the decision: search the
                // plan as proposed rather than stall the run.
                return PlanDecision::Approve(Vec::new());
            };
            gates.insert(key.clone(), tx);
        }
        // Runs however the wait ends, including when `decide` drops this
        // future at the review timeout or the run is cancelled.
        let _end = ReviewEnd {
            gates: self.gates.clone(),
            event_bus: self.event_bus.clone(),
            key: key.clone(),
        };
        let notice = PlanNotice {
            project: key.project,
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
    key: PlanKey,
}

impl Drop for ReviewEnd {
    fn drop(&mut self) {
        let removed = {
            let Ok(mut gates) = self.gates.lock() else {
                return;
            };
            let stale = gates.get(&self.key).is_some_and(oneshot::Sender::is_closed);
            stale && gates.remove(&self.key).is_some()
        };
        if removed {
            let notice = PlanNotice {
                project: self.key.project.clone(),
                name: self.key.name.clone(),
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
    /// Show a published plan for review, or keep it until the plans before it
    /// are done.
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
        let key = PlanKey {
            project: notice.project,
            name: notice.name,
        };
        // A run has one plan at a time, so an older one of the same item is
        // the plan of a run that stopped waiting.
        let known = self.drop_research_plan(&key);
        if notice.ended {
            if known {
                self.status = format!("research: '{}' no longer waits for plan approval", key.name);
            }
            self.show_next_research_plan();
            return;
        }
        // The command answers a run of the current project only.
        self.status = if key == PlanKey::new(&self.cwd_path, &key.name) {
            format!(
                "research: '{}' is waiting for plan approval (/research plan approve {})",
                key.name, key.name
            )
        } else {
            format!(
                "research: '{}' of project '{}' is waiting for plan approval",
                key.name, key.project
            )
        };
        self.research_plans_waiting.push_back(PendingPlan {
            project: key.project,
            name: key.name,
            topic: notice.topic,
            queries: notice.queries.join("\n"),
        });
        self.show_next_research_plan();
    }

    /// Take the plan of `key` off the screen or out of the queue. Returns
    /// whether there was one.
    fn drop_research_plan(&mut self, key: &PlanKey) -> bool {
        let waiting = self.research_plans_waiting.len();
        self.research_plans_waiting.retain(|plan| !plan.is_for(key));
        let shown = self
            .research_plan
            .take_if(|plan| plan.is_for(key))
            .is_some();
        shown || self.research_plans_waiting.len() < waiting
    }

    /// Show the oldest waiting plan when none is on screen. One whose run
    /// stopped waiting is skipped: nobody would take the answer.
    fn show_next_research_plan(&mut self) {
        while self.research_plan.is_none()
            && let Some(plan) = self.research_plans_waiting.pop_front()
        {
            let key = PlanKey {
                project: plan.project.clone(),
                name: plan.name.clone(),
            };
            let waits = recover_poisoned(self.research_plan_gates.lock(), "research_plan_gates")
                .get(&key)
                .is_some_and(|sender| !sender.is_closed());
            if waits {
                self.research_plan = Some(Box::new(plan));
            }
        }
    }

    /// Answer the plan review of run `name` of the current session's project.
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
        self.decide_research_plan(&PlanKey::new(&self.cwd_path, name), decision)
    }

    /// Answer the plan review of the run `key`, and show the next plan.
    fn decide_research_plan(
        &mut self,
        key: &PlanKey,
        decision: PlanDecision,
    ) -> Result<String, String> {
        self.drop_research_plan(key);
        self.show_next_research_plan();
        let name = &key.name;
        let sender = self
            .research_plan_gates
            .lock()
            .map_err(|_| "the plan registry is unavailable".to_string())?
            .remove(key);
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
        let key = PlanKey {
            project: plan.project,
            name: plan.name,
        };
        match self.decide_research_plan(&key, decision) {
            Ok(line) | Err(line) => self.status = format!("research: {line}"),
        }
    }
}
