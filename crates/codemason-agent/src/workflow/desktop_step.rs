//! The loop of a desktop step (phase 5, item 4): look at a window, let the model choose
//! one action, have the person confirm it, do it, and look again, until the model gives
//! a verdict, the person declines, or the time limit passes.
//!
//! The loop takes its desktop, model and confirmation as traits, so that it is tested
//! with fakes. The desktop is [`crate::desk::DeskCapture`] for pictures and
//! [`DesktopActor`] for actions. A desktop step that runs in a trigger never reaches
//! this loop: the caller refuses it first, because nobody is there to confirm.
//!
//! Exits: [`Verdict::Confirmed`], [`Verdict::Contradicted`] and [`Verdict::Uncertain`].
//! An action was done but the result could not be checked (an error, or the time limit)
//! is `Uncertain`. Nothing here repeats a run.
//!
//! Dependencies: `codemason-types` for [`Action`], `async-trait`, `tokio` for the time
//! limit.

use std::time::Duration;

use async_trait::async_trait;
use codemason_types::desk::Action;
use thiserror::Error;

use crate::desk::DeskCapture;

/// How a desktop step ends when it has an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The goal is seen.
    Confirmed,
    /// The goal is seen not to hold.
    Contradicted,
    /// Acted, but the result could not be checked.
    Uncertain,
}

/// What the model chooses after looking at the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Do this action, then look again.
    Act(Action),
    /// Stop with this verdict.
    Done(Verdict),
}

/// Why a desktop step did not end with a verdict.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DesktopError {
    /// The person did not confirm an action.
    #[error("the person did not confirm the action")]
    Declined,
    /// The model chose an action that may not be done.
    #[error("the action may not be done: {0}")]
    Invalid(String),
    /// The window has nothing to look at, as when it is minimised.
    #[error("the window has nothing to look at")]
    NothingToSee,
    /// The time limit passed.
    #[error("the time limit passed")]
    TimeLimit,
    /// The model, the desktop or the confirmation failed.
    #[error("the desktop step failed: {0}")]
    Failed(String),
}

/// Does the actions of the desktop: the part of the desktop that acts, not looks.
#[async_trait]
pub trait DesktopActor: Send + Sync {
    /// Do `action` in `window`.
    ///
    /// # Errors
    /// When the action could not be done.
    async fn act(&self, window: u32, action: &Action) -> anyhow::Result<()>;
}

/// The model that chooses the next action from a picture of the window.
#[async_trait]
pub trait DesktopDecider: Send + Sync {
    /// Choose the next step.
    ///
    /// # Arguments
    /// * `goal` - what the step must show.
    /// * `picture` - a PNG of the window as it is now.
    /// * `done` - the actions done so far, in order.
    ///
    /// # Errors
    /// When the model cannot answer.
    async fn decide(&self, goal: &str, picture: &[u8], done: &[Action])
    -> anyhow::Result<Decision>;
}

/// Asks the person to confirm one action before it is done.
#[async_trait]
pub trait DesktopConfirm: Send + Sync {
    /// Whether the person confirms `action` in `window`.
    ///
    /// # Errors
    /// When the question cannot be asked.
    async fn confirm(&self, window: u32, action: &Action) -> anyhow::Result<bool>;
}

/// The parts a desktop step runs with.
pub struct Parts<'a> {
    /// Looks at windows.
    pub capture: &'a dyn DeskCapture,
    /// Does the actions.
    pub actor: &'a dyn DesktopActor,
    /// Chooses the actions.
    pub decider: &'a dyn DesktopDecider,
    /// Asks before each action.
    pub confirm: &'a dyn DesktopConfirm,
}

/// Run the loop for `goal` in `window` until it ends, or until `limit` passes.
///
/// # Arguments
/// * `parts` - the desktop, the model and the confirmation.
/// * `window` - the window the goal is about.
/// * `goal` - what the step must show.
/// * `limit` - the time limit of the whole step.
///
/// # Errors
/// [`DesktopError`] when the step ends without a verdict and before any action was done.
/// After an action, the end is [`Verdict::Uncertain`] instead.
pub async fn run_goal(
    parts: &Parts<'_>,
    window: u32,
    goal: &str,
    limit: Duration,
) -> Result<Verdict, DesktopError> {
    let (verdict, _why) = run_goal_with_reason(parts, window, goal, limit).await?;
    Ok(verdict)
}

/// [`run_goal`], which also says what stopped the loop after an action.
///
/// # Arguments
/// As [`run_goal`].
///
/// # Returns
/// The verdict. When it is [`Verdict::Uncertain`] because something stopped the loop
/// after an action was done, also what that was.
///
/// # Errors
/// As [`run_goal`].
pub async fn run_goal_with_reason(
    parts: &Parts<'_>,
    window: u32,
    goal: &str,
    limit: Duration,
) -> Result<(Verdict, Option<DesktopError>), DesktopError> {
    let mut done: Vec<Action> = Vec::new();
    let outcome = tokio::time::timeout(limit, rounds(parts, window, goal, &mut done)).await;
    match outcome.unwrap_or(Err(DesktopError::TimeLimit)) {
        Ok(verdict) => Ok((verdict, None)),
        Err(error) if done.is_empty() => Err(error),
        // An action that was done is not checked, so it is uncertain.
        Err(error) => Ok((Verdict::Uncertain, Some(error))),
    }
}

/// Look, decide and act, round after round, until a verdict or an error.
async fn rounds(
    parts: &Parts<'_>,
    window: u32,
    goal: &str,
    done: &mut Vec<Action>,
) -> Result<Verdict, DesktopError> {
    loop {
        let picture = parts
            .capture
            .look(window)
            .await
            .map_err(|e| DesktopError::Failed(format!("{e:#}")))?
            .ok_or(DesktopError::NothingToSee)?;
        let decision = parts
            .decider
            .decide(goal, &picture, done)
            .await
            .map_err(|e| DesktopError::Failed(format!("{e:#}")))?;
        let action = match decision {
            Decision::Done(verdict) => return Ok(verdict),
            Decision::Act(action) => action,
        };
        action.check().map_err(DesktopError::Invalid)?;
        let confirmed = parts
            .confirm
            .confirm(window, &action)
            .await
            .map_err(|e| DesktopError::Failed(format!("{e:#}")))?;
        if !confirmed {
            return Err(DesktopError::Declined);
        }
        // Recorded before it is done, not after: an actor that fails or runs out of
        // time may already have typed a prefix or pressed a button, so the step cannot
        // claim the desktop is untouched. `done` is what decides `Uncertain` over
        // `Failed`, so the intent has to be on it before the side effect is possible.
        done.push(action.clone());
        parts
            .actor
            .act(window, &action)
            .await
            .map_err(|e| DesktopError::Failed(format!("{e:#}")))?;
    }
}

/// An action that waits for the person to confirm it, in the session that asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingAction {
    /// Its number, to answer it with [`Confirmations::answer`].
    pub id: u64,
    /// The session whose desktop step asked; its transcript shows the card.
    pub session: String,
    /// The window the action is done in.
    pub window: u32,
    /// What would be done.
    pub action: Action,
}

/// The actions that wait for the person, for every session. Each step asks through an
/// [`Asker`] made by [`Confirmations::asker`]; the app shows a session's cards in that
/// session's transcript with [`Confirmations::pending_for`] and answers them by session.
#[derive(Default)]
pub struct Confirmations {
    inner: std::sync::Mutex<ConfirmState>,
}

/// The person's answer to a card: Allow, Deny, or Allow always.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Do this action.
    Allow,
    /// Do not do this action.
    Deny,
    /// Do this action, and later actions of the same session in the same window, until
    /// the window is stopped or the session ends.
    AllowAlways,
}

/// The state behind [`Confirmations`].
#[derive(Default)]
struct ConfirmState {
    next: u64,
    waiting: Vec<(PendingAction, tokio::sync::oneshot::Sender<bool>)>,
    /// The session and window pairs the person allowed always.
    grants: Vec<(String, u32)>,
}

impl Confirmations {
    /// The actions of `session` that wait, oldest first.
    #[must_use]
    pub fn pending_for(&self, session: &str) -> Vec<PendingAction> {
        let state = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state
            .waiting
            .iter()
            .filter(|(action, _)| action.session == session)
            .map(|(action, _)| action.clone())
            .collect()
    }

    /// Answer the action `id` of `session` with `choice`.
    ///
    /// # Returns
    /// `false` when `session` has no action of that number waiting, so a card is never
    /// answered from another session's transcript.
    pub fn answer(&self, session: &str, id: u64, choice: Choice) -> bool {
        let mut state = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(at) = state
            .waiting
            .iter()
            .position(|(action, _)| action.id == id && action.session == session)
        else {
            return false;
        };
        let (card, reply) = state.waiting.remove(at);
        // The loop may have ended meanwhile; then nobody waits for the answer.
        let answered = reply.send(choice != Choice::Deny).is_ok();
        // A grant is recorded only when the step is still waiting for this answer. A
        // card whose step has ended - a time limit, a stopped run - would otherwise
        // let every later action of that window through unconfirmed.
        if answered && choice == Choice::AllowAlways {
            state.grants.push((card.session.clone(), card.window));
        }
        true
    }

    /// End the allow-always grant of `session` for `window`, as when the window is
    /// stopped. The next action in that window asks again.
    pub fn forget_window(&self, session: &str, window: u32) {
        let mut state = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state
            .grants
            .retain(|(granted, granted_window)| !(granted == session && *granted_window == window));
    }

    /// Refuse every waiting action of `session`, as when its run is stopped. Its grants
    /// end with it.
    pub fn refuse_session(&self, session: &str) {
        let mut state = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.grants.retain(|(granted, _)| granted != session);
        let mut kept = Vec::new();
        for (action, reply) in state.waiting.drain(..) {
            if action.session == session {
                let _ = reply.send(false); // INTENTIONAL: as in `answer`
            } else {
                kept.push((action, reply));
            }
        }
        state.waiting = kept;
    }

    /// A confirmation for the steps of `session`.
    #[must_use]
    pub fn asker<'a>(&'a self, session: &str) -> Asker<'a> {
        Asker {
            board: self,
            session: session.to_string(),
        }
    }
}

/// Asks through [`Confirmations`] on behalf of one session.
pub struct Asker<'a> {
    board: &'a Confirmations,
    session: String,
}

#[async_trait]
impl DesktopConfirm for Asker<'_> {
    async fn confirm(&self, window: u32, action: &Action) -> anyhow::Result<bool> {
        let (reply, answer) = tokio::sync::oneshot::channel();
        let id = {
            let mut state = self
                .board
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // Allowed always for this window: no card is raised.
            let granted = state.grants.iter().any(|(granted, granted_window)| {
                *granted == self.session && *granted_window == window
            });
            if granted {
                return Ok(true);
            }
            state.next += 1;
            let id = state.next;
            let pending = PendingAction {
                id,
                session: self.session.clone(),
                window,
                action: action.clone(),
            };
            state.waiting.push((pending, reply));
            id
        };
        // The card goes with this call: a step that ends while it waits - a time limit,
        // a stopped run - must not leave a card behind that nobody is waiting for and
        // that a person could still "answer".
        let _card = PendingCard {
            board: self.board,
            id,
        };
        // A question that was dropped without an answer counts as no.
        Ok(answer.await.unwrap_or(false))
    }
}

/// Removes the card of one confirmation when the step that raised it is dropped.
struct PendingCard<'a> {
    /// The board the card was raised on.
    board: &'a Confirmations,
    /// The card's number.
    id: u64,
}

impl Drop for PendingCard<'_> {
    fn drop(&mut self) {
        let mut state = self
            .board
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.waiting.retain(|(action, _)| action.id != self.id);
    }
}
