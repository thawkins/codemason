//! The loop of a desktop step, with fake desktop, model and confirmation: each exit, and
//! the rule that an action done and then not checked is uncertain.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use codemason_agent::desk::DeskCapture;
use codemason_agent::workflow::desktop_step::{
    Decision, DesktopActor, DesktopConfirm, DesktopDecider, DesktopError, Parts, Verdict, run_goal,
};
use codemason_types::desk::Action;

/// A window that always has a picture, or never has one.
struct FakeDesk {
    has_picture: bool,
}

#[async_trait]
impl DeskCapture for FakeDesk {
    async fn add(&self) -> anyhow::Result<Option<u32>> {
        Ok(Some(1))
    }
    async fn look(&self, _window: u32) -> anyhow::Result<Option<Vec<u8>>> {
        Ok(self.has_picture.then(|| vec![1, 2, 3]))
    }
    async fn stop(&self, _window: u32) -> anyhow::Result<()> {
        Ok(())
    }
    fn is_open(&self, _window: u32) -> bool {
        true
    }
    async fn end(&self) {}
}

/// Records the actions it is asked to do; fails the one at `fail_at` when set.
struct FakeActor {
    done: Mutex<Vec<Action>>,
    fail_at: Option<usize>,
}

#[async_trait]
impl DesktopActor for FakeActor {
    async fn act(&self, _window: u32, action: &Action) -> anyhow::Result<()> {
        let mut done = self.done.lock().expect("actions");
        if Some(done.len()) == self.fail_at {
            anyhow::bail!("the pointer is gone");
        }
        done.push(action.clone());
        Ok(())
    }
}

/// Answers with the decisions in order; an error entry fails that call.
struct ScriptDecider {
    script: Mutex<VecDeque<Result<Decision, &'static str>>>,
    slow: bool,
}

#[async_trait]
impl DesktopDecider for ScriptDecider {
    async fn decide(
        &self,
        _goal: &str,
        _picture: &[u8],
        _done: &[Action],
    ) -> anyhow::Result<Decision> {
        if self.slow {
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        let next = self.script.lock().expect("script").pop_front();
        match next {
            Some(Ok(decision)) => Ok(decision),
            Some(Err(why)) => anyhow::bail!(why),
            None => anyhow::bail!("the script ran out"),
        }
    }
}

/// Answers each question with the next answer.
struct ScriptConfirm {
    answers: Mutex<VecDeque<bool>>,
}

#[async_trait]
impl DesktopConfirm for ScriptConfirm {
    async fn confirm(&self, _window: u32, _action: &Action) -> anyhow::Result<bool> {
        Ok(self
            .answers
            .lock()
            .expect("answers")
            .pop_front()
            .unwrap_or(false))
    }
}

fn click() -> Action {
    Action::Click { x: 10, y: 10 }
}

fn act(action: Action) -> Result<Decision, &'static str> {
    Ok(Decision::Act(action))
}

fn done(verdict: Verdict) -> Result<Decision, &'static str> {
    Ok(Decision::Done(verdict))
}

/// Run one goal with the given parts, and return the verdict and what was done.
async fn run(
    has_picture: bool,
    script: Vec<Result<Decision, &'static str>>,
    answers: Vec<bool>,
    fail_at: Option<usize>,
    slow: bool,
    limit: Duration,
) -> (Result<Verdict, DesktopError>, Vec<Action>) {
    let desk = FakeDesk { has_picture };
    let actor = FakeActor {
        done: Mutex::default(),
        fail_at,
    };
    let decider = ScriptDecider {
        script: Mutex::new(script.into()),
        slow,
    };
    let confirm = ScriptConfirm {
        answers: Mutex::new(answers.into()),
    };
    let parts = Parts {
        capture: &desk,
        actor: &actor,
        decider: &decider,
        confirm: &confirm,
    };
    let result = run_goal(&parts, 1, "the form is sent", limit).await;
    let done = actor.done.lock().expect("actions").clone();
    (result, done)
}

const LONG: Duration = Duration::from_secs(10);

#[tokio::test]
async fn test_desktop_step_confirmed_after_one_confirmed_action() {
    let (result, done) = run(
        true,
        vec![act(click()), done(Verdict::Confirmed)],
        vec![true],
        None,
        false,
        LONG,
    )
    .await;
    assert_eq!(result, Ok(Verdict::Confirmed));
    assert_eq!(done, vec![click()]);
}

#[tokio::test]
async fn test_desktop_step_contradicted_without_any_action() {
    let (result, done) = run(
        true,
        vec![done(Verdict::Contradicted)],
        vec![],
        None,
        false,
        LONG,
    )
    .await;
    assert_eq!(result, Ok(Verdict::Contradicted));
    assert_eq!(done.len(), 0, "no action was done");
}

#[tokio::test]
async fn test_desktop_step_a_declined_first_action_is_refused_and_not_done() {
    let (result, done) = run(true, vec![act(click())], vec![false], None, false, LONG).await;
    assert_eq!(result, Err(DesktopError::Declined));
    assert_eq!(done.len(), 0, "no action was done");
}

#[tokio::test]
async fn test_desktop_step_an_action_that_may_not_be_done_is_refused() {
    let bad = Action::Type {
        text: String::new(),
    };
    let (result, done) = run(true, vec![act(bad)], vec![true], None, false, LONG).await;
    assert!(
        matches!(result, Err(DesktopError::Invalid(_))),
        "{result:?}"
    );
    assert_eq!(done.len(), 0, "no action was done");
}

#[tokio::test]
async fn test_desktop_step_a_minimised_window_has_nothing_to_see() {
    let (result, _) = run(
        false,
        vec![done(Verdict::Confirmed)],
        vec![],
        None,
        false,
        LONG,
    )
    .await;
    assert_eq!(result, Err(DesktopError::NothingToSee));
}

#[tokio::test]
async fn test_desktop_step_a_failed_action_is_uncertain_when_an_earlier_one_was_done() {
    let (result, done) = run(
        true,
        vec![act(click()), act(click())],
        vec![true, true],
        Some(1),
        false,
        LONG,
    )
    .await;
    assert_eq!(result, Ok(Verdict::Uncertain));
    // One action reached the actor; the second failed before it recorded anything.
    assert_eq!(done.len(), 1);
}

#[tokio::test]
async fn test_desktop_step_a_failed_first_action_is_uncertain_because_it_may_have_acted() {
    // An actor can type a prefix or press a button and then fail, so a step whose
    // first action failed cannot claim the desktop is untouched: the attempt is
    // recorded before the call, which is what makes the verdict `Uncertain` rather
    // than an error. The actor's own record holds only what it completed.
    let (result, done) = run(true, vec![act(click())], vec![true], Some(0), false, LONG).await;
    assert_eq!(result, Ok(Verdict::Uncertain), "{result:?}");
    assert!(
        done.is_empty(),
        "the actor failed before it recorded anything"
    );
}

#[tokio::test]
async fn test_desktop_step_the_model_failing_after_an_action_is_uncertain() {
    let (result, done) = run(
        true,
        vec![act(click()), Err("the model is down")],
        vec![true],
        None,
        false,
        LONG,
    )
    .await;
    assert_eq!(result, Ok(Verdict::Uncertain));
    assert_eq!(done, vec![click()]);
}

#[tokio::test]
async fn test_desktop_step_the_model_failing_before_an_action_is_an_error() {
    let (result, _) = run(
        true,
        vec![Err("the model is down")],
        vec![],
        None,
        false,
        LONG,
    )
    .await;
    assert!(matches!(result, Err(DesktopError::Failed(_))), "{result:?}");
}

#[tokio::test]
async fn test_desktop_step_the_time_limit_with_no_action_is_an_error() {
    let (result, done) = run(
        true,
        vec![done(Verdict::Confirmed)],
        vec![],
        None,
        true,
        Duration::from_millis(50),
    )
    .await;
    assert_eq!(result, Err(DesktopError::TimeLimit));
    assert_eq!(done.len(), 0, "no action was done");
}
