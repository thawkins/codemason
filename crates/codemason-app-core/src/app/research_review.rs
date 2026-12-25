//! The check of a comparison's or tracker's list before its research starts.
//!
//! A run started in the app carries an [`AppRecipeGate`]. When the run has its
//! list, the gate leaves it on the App's [`ReviewDesk`] and publishes
//! [`RESEARCH_REVIEW_NOTICE`]. The App then shows it as a [`PendingReview`]
//! (`App::research_reviews`), and the run waits for
//! [`App::research_review_decide`].
//!
//! The gate owns the clock. With no answer after [`REVIEW_TIME`] the run goes
//! on with its own list. The first edit ([`App::research_review_edited`]) stops
//! that clock for good. Both sides look at the desk under one lock, so an edit
//! either stops the clock or finds the review closed.
//!
//! The desk belongs to the App and the gate holds it weakly. A run whose App is
//! gone is told to stop: nobody is left to answer or to read the result.
//!
//! Reviews belong to the session that started the run. One that waits while the
//! user is in another session keeps waiting, with its clock. When its session is
//! closed nobody can answer any more, so the run goes on with the list as it
//! stands.
//!
//! Runs of the CLI, the HTTP API and schedules have no gate and never wait.
//!
//! Dependencies: `codemason-research` (the gate and the plan), `tokio` (the
//! clock and the answer's channel).

use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use codemason_research::recipe::plan_problem;
use codemason_research::{RecipeGate, RecipePlan, ReviewDecision};
use codemason_types::event::{Event, EventBus};
use tokio::sync::oneshot;

use super::App;

/// How long a run waits for its list to be checked.
pub const REVIEW_TIME: Duration = Duration::from_mins(5);

/// The `AgentNotice` text that tells the App to look at its [`ReviewDesk`].
pub const RESEARCH_REVIEW_NOTICE: &str = "\u{1}research-review";

/// A list that waits for the user's check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingReview {
    /// The research item. No two waiting runs have the same one.
    pub name: String,
    /// The run's topic.
    pub topic: String,
    /// The list, which the review screen edits in place. Call
    /// [`App::research_review_edited`] with the first edit.
    pub plan: RecipePlan,
    /// When the run goes on by itself; `None` once edited.
    pub deadline: Option<Instant>,
    /// The session that started the run, whose screen shows the review.
    pub session_id: Option<String>,
}

/// A review on the desk, with the run's end of it.
#[derive(Debug)]
struct Waiting {
    review: PendingReview,
    answer: oneshot::Sender<ReviewDecision>,
    /// The App has taken it over into `App::research_reviews`.
    shown: bool,
}

#[derive(Debug, Default)]
struct Desk {
    /// Oldest first.
    waiting: Vec<Waiting>,
    /// The items whose review ended without the App, since it last looked.
    closed: Vec<String>,
}

impl Desk {
    /// Take the review of `name` off the desk.
    fn take(&mut self, name: &str) -> Option<Waiting> {
        let index = self.waiting.iter().position(|w| w.review.name == name)?;
        Some(self.waiting.remove(index))
    }

    /// End the review of `name` from the run's side.
    fn close(&mut self, name: &str) {
        if self.take(name).is_some() {
            self.closed.push(name.to_string());
        }
    }
}

/// Where the waiting runs of one App and the App meet.
#[derive(Debug, Default)]
pub struct ReviewDesk(Mutex<Desk>);

impl ReviewDesk {
    fn lock(&self) -> MutexGuard<'_, Desk> {
        crate::app::session_ops::recover_poisoned(self.0.lock(), "research_review_desk")
    }

    /// The clock of `name` has run out: end its review, unless it was edited or
    /// answered meanwhile.
    ///
    /// # Returns
    /// Whether the run may go on with its own list.
    fn time_is_up(&self, name: &str) -> bool {
        let mut desk = self.lock();
        let unedited = desk
            .waiting
            .iter()
            .any(|w| w.review.name == name && w.review.deadline.is_some());
        if unedited {
            desk.close(name);
        }
        unedited
    }
}

/// The gate of the runs one session of the app starts.
#[derive(Debug, Clone)]
pub struct AppRecipeGate {
    desk: Weak<ReviewDesk>,
    event_bus: Arc<EventBus>,
    session_id: String,
}

#[async_trait]
impl RecipeGate for AppRecipeGate {
    async fn review(&self, name: &str, topic: &str, plan: RecipePlan) -> ReviewDecision {
        let deadline = tokio::time::Instant::now() + REVIEW_TIME;
        let (answer, mut decision) = oneshot::channel();
        // Before the review is on the desk, and dropped however the wait ends,
        // also when the run is stopped and this future with it.
        let _end = ReviewEnd {
            desk: self.desk.clone(),
            event_bus: self.event_bus.clone(),
            name: name.to_string(),
        };
        match self.desk.upgrade() {
            Some(desk) => desk.lock().waiting.push(Waiting {
                review: PendingReview {
                    name: name.to_string(),
                    topic: topic.to_string(),
                    plan: plan.clone(),
                    deadline: Some(deadline.into_std()),
                    session_id: Some(self.session_id.clone()),
                },
                answer,
                shown: false,
            }),
            None => return ReviewDecision::Cancel,
        }
        wake_app(&self.event_bus);
        let answered = match tokio::time::timeout_at(deadline, &mut decision).await {
            Ok(answered) => answered,
            Err(_) => {
                let up = self
                    .desk
                    .upgrade()
                    .is_some_and(|desk| desk.time_is_up(name));
                if up {
                    return ReviewDecision::Approve(plan);
                }
                decision.await
            }
        };
        // The sender is dropped unused when the App is gone.
        answered.unwrap_or(ReviewDecision::Cancel)
    }
}

/// Tell the App that something changed on its desk. The notice belongs to no
/// session, so that it arrives whichever one is in front.
fn wake_app(event_bus: &EventBus) {
    event_bus.publish(Event::AgentNotice {
        session_id: String::new(),
        message: RESEARCH_REVIEW_NOTICE.to_string(),
    });
}

/// Takes the review of an ended wait off the desk.
struct ReviewEnd {
    desk: Weak<ReviewDesk>,
    event_bus: Arc<EventBus>,
    name: String,
}

impl Drop for ReviewEnd {
    fn drop(&mut self) {
        if let Some(desk) = self.desk.upgrade() {
            desk.lock().close(&self.name);
        }
        wake_app(&self.event_bus);
    }
}

impl App {
    /// The gate for the runs session `session_id` starts.
    #[must_use]
    pub fn research_recipe_gate(&self, session_id: &str) -> AppRecipeGate {
        AppRecipeGate {
            desk: Arc::downgrade(&self.research_review_desk),
            event_bus: self.event_bus.clone(),
            session_id: session_id.to_string(),
        }
    }

    /// Bring [`App::research_reviews`] in line with the desk: show new reviews,
    /// drop the ended ones, and let the runs go on whose session is closed.
    pub(crate) fn sync_research_reviews(&mut self) {
        let (closed, new) = {
            let mut desk = self.research_review_desk.lock();
            let mut new = Vec::new();
            for waiting in desk.waiting.iter_mut().filter(|w| !w.shown) {
                waiting.shown = true;
                new.push(waiting.review.clone());
            }
            (std::mem::take(&mut desk.closed), new)
        };
        for name in closed {
            if self.drop_shown_review(&name) {
                self.status = format!("research: '{name}' no longer waits for your check");
            }
        }
        for review in new {
            self.status = format!(
                "research: '{}' waits for you to check its list",
                review.name
            );
            self.research_reviews.push(review);
        }
        let unseen: Vec<PendingReview> = self
            .research_reviews
            .iter()
            .filter(|review| {
                let owner = review.session_id.as_deref();
                owner.is_some_and(|id| !self.is_open_session(id))
            })
            .cloned()
            .collect();
        for review in unseen {
            // Only a half-edited list has a problem, and there is no telling
            // what was wanted. Asked here and not left to the answer, whose
            // refusal keeps the review open.
            let decision = match plan_problem(&review.plan) {
                None => ReviewDecision::Approve(review.plan),
                Some(_) => ReviewDecision::Cancel,
            };
            if let Err(reason) = self.research_review_decide(&review.name, decision) {
                tracing::debug!(%reason, "research: the review of a closed session had ended");
                self.close_research_review(&review.name);
            }
        }
    }

    /// Remove `name` from [`App::research_reviews`]; `false` when it is not there.
    fn drop_shown_review(&mut self, name: &str) -> bool {
        let before = self.research_reviews.len();
        self.research_reviews.retain(|review| review.name != name);
        self.research_reviews.len() < before
    }

    /// End the review of a run that is being stopped.
    pub(crate) fn close_research_review(&mut self, name: &str) {
        // Dropping the answer's sender tells the gate to stop the run.
        drop(self.research_review_desk.lock().take(name));
        self.drop_shown_review(name);
    }

    /// Stop every run that waits for its check: the app is closing. The item
    /// goes back to what it was, and can be updated later.
    pub(crate) fn stop_research_reviews(&mut self) {
        self.sync_research_reviews();
        for review in std::mem::take(&mut self.research_reviews) {
            self.request_research_cancel(&review.name);
        }
    }

    /// The user has started to edit the list of `name`: its run waits until it
    /// is answered. Calling it again changes nothing.
    ///
    /// # Arguments
    /// * `name` - the research item.
    pub fn research_review_edited(&mut self, name: &str) {
        // The clock may have run out a moment ago; the review closes then.
        self.sync_research_reviews();
        {
            let mut desk = self.research_review_desk.lock();
            if let Some(waiting) = desk.waiting.iter_mut().find(|w| w.review.name == name) {
                waiting.review.deadline = None;
            }
        }
        if let Some(review) = self.research_reviews.iter_mut().find(|r| r.name == name) {
            review.deadline = None;
        }
    }

    /// Answer the review of `name`.
    ///
    /// # Arguments
    /// * `name` - the research item.
    /// * `decision` - the list to run with, or [`ReviewDecision::Cancel`], which
    ///   stops the run as the card's Stop does, also when the review itself has
    ///   just closed.
    ///
    /// # Errors
    /// Why nothing was done, which is on the status line too: no run of `name`
    /// waits any more, or a run cannot work from this list. In the second case
    /// the review stays open, without its clock.
    pub fn research_review_decide(
        &mut self,
        name: &str,
        decision: ReviewDecision,
    ) -> Result<(), String> {
        let done = match decision {
            ReviewDecision::Approve(plan) => self.approve_research_review(name, plan),
            ReviewDecision::Cancel if self.request_research_cancel(name) => return Ok(()),
            ReviewDecision::Cancel => Err(format!("'{name}' is not running")),
        };
        self.status = match &done {
            Ok(()) => format!("research: '{name}' goes on with your list"),
            Err(reason) => format!("research: {reason}"),
        };
        done
    }

    /// Hand `plan` to the run of `name`, if it still waits and can use it.
    fn approve_research_review(&mut self, name: &str, mut plan: RecipePlan) -> Result<(), String> {
        let closed = || format!("'{name}' no longer waits for your check");
        let shown = self.research_reviews.iter().find(|r| r.name == name);
        plan.kind = shown.ok_or_else(closed)?.plan.kind;
        if let Some(problem) = plan_problem(&plan) {
            // Somebody is there, so the run must not go on without them.
            self.research_review_edited(name);
            return Err(format!("this list cannot be used: {problem}"));
        }
        self.drop_shown_review(name);
        let waiting = self.research_review_desk.lock().take(name);
        waiting
            .and_then(|w| w.answer.send(ReviewDecision::Approve(plan)).ok())
            .ok_or_else(closed)
    }
}
