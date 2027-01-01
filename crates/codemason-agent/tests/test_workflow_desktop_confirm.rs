//! The approvals of desktop steps, keyed to the session that asked: a card shows only in
//! its own session's transcript, answers reach only that session's step, and a run that
//! ends refuses only its own cards.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use codemason_agent::desk::DeskCapture;
use codemason_agent::workflow::desktop_step::{
    Choice, Confirmations, Decision, DesktopActor, DesktopConfirm, DesktopDecider, DesktopError,
    Parts, Verdict, run_goal,
};
use codemason_types::desk::Action;

/// A window that always has a picture.
struct PictureDesk;

#[async_trait]
impl DeskCapture for PictureDesk {
    async fn add(&self) -> anyhow::Result<Option<u32>> {
        Ok(Some(1))
    }
    async fn look(&self, _window: u32) -> anyhow::Result<Option<Vec<u8>>> {
        Ok(Some(vec![1]))
    }
    async fn stop(&self, _window: u32) -> anyhow::Result<()> {
        Ok(())
    }
    fn is_open(&self, _window: u32) -> bool {
        true
    }
    async fn end(&self) {}
}

/// Does nothing; the actions are not the point of these tests.
struct NoActor;

#[async_trait]
impl DesktopActor for NoActor {
    async fn act(&self, _window: u32, _action: &Action) -> anyhow::Result<()> {
        Ok(())
    }
}

/// Clicks once, then says the goal is confirmed.
struct ClickThenDone;

#[async_trait]
impl DesktopDecider for ClickThenDone {
    async fn decide(
        &self,
        _goal: &str,
        _picture: &[u8],
        done: &[Action],
    ) -> anyhow::Result<Decision> {
        if done.is_empty() {
            Ok(Decision::Act(Action::Click { x: 1, y: 1 }))
        } else {
            Ok(Decision::Done(Verdict::Confirmed))
        }
    }
}

fn click() -> Action {
    Action::Click { x: 1, y: 1 }
}

/// Wait until `session` has a card, and return its number.
async fn first_card(confirms: &Confirmations, session: &str) -> u64 {
    loop {
        if let Some(card) = confirms.pending_for(session).first() {
            return card.id;
        }
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn test_desktop_confirm_a_card_is_shown_in_its_own_session_and_answered_yes() {
    let confirms = Arc::new(Confirmations::default());
    let asking = Arc::clone(&confirms);
    let question =
        tokio::spawn(async move { asking.asker("session-a").confirm(7, &click()).await });
    let id = first_card(&confirms, "session-a").await;
    let cards = confirms.pending_for("session-a");
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].session, "session-a");
    assert_eq!(cards[0].window, 7);
    assert_eq!(cards[0].action, click());
    assert!(confirms.answer("session-a", id, Choice::Allow));
    assert!(question.await.expect("joined").expect("answered"));
    assert_eq!(
        confirms.pending_for("session-a").len(),
        0,
        "answered card is gone"
    );
}

#[tokio::test]
async fn test_desktop_confirm_an_answer_of_no_refuses_the_action() {
    let confirms = Arc::new(Confirmations::default());
    let asking = Arc::clone(&confirms);
    let question =
        tokio::spawn(async move { asking.asker("session-a").confirm(7, &click()).await });
    let id = first_card(&confirms, "session-a").await;
    assert!(confirms.answer("session-a", id, Choice::Deny));
    assert!(!question.await.expect("joined").expect("answered"));
}

#[tokio::test]
async fn test_desktop_confirm_a_card_does_not_show_in_another_session() {
    let confirms = Arc::new(Confirmations::default());
    let asking = Arc::clone(&confirms);
    let question =
        tokio::spawn(async move { asking.asker("session-a").confirm(7, &click()).await });
    let id = first_card(&confirms, "session-a").await;
    assert_eq!(confirms.pending_for("session-b").len(), 0, "no card in b");
    assert!(
        !confirms.answer("session-b", id, Choice::Allow),
        "answered from another session"
    );
    assert_eq!(confirms.pending_for("session-a").len(), 1, "still waiting");
    assert!(confirms.answer("session-a", id, Choice::Deny));
    assert!(!question.await.expect("joined").expect("answered"));
}

#[tokio::test]
async fn test_desktop_confirm_an_unknown_answer_is_refused() {
    let confirms = Confirmations::default();
    assert!(!confirms.answer("session-a", 99, Choice::Allow));
}

#[tokio::test]
async fn test_desktop_confirm_ending_one_run_refuses_only_its_own_cards() {
    let confirms = Arc::new(Confirmations::default());
    let asking_a = Arc::clone(&confirms);
    let question_a =
        tokio::spawn(async move { asking_a.asker("session-a").confirm(7, &click()).await });
    let asking_b = Arc::clone(&confirms);
    let question_b =
        tokio::spawn(async move { asking_b.asker("session-b").confirm(8, &click()).await });
    first_card(&confirms, "session-a").await;
    let id_b = first_card(&confirms, "session-b").await;

    confirms.refuse_session("session-a");
    assert!(!question_a.await.expect("joined").expect("answered"));
    assert_eq!(
        confirms.pending_for("session-b").len(),
        1,
        "b still waiting"
    );
    assert!(confirms.answer("session-b", id_b, Choice::Allow));
    assert!(question_b.await.expect("joined").expect("answered"));
}

#[tokio::test]
async fn test_desktop_confirm_a_loop_waiting_for_an_answer_ends_at_its_time_limit() {
    let confirms = Confirmations::default();
    let asker = confirms.asker("session-a");
    let parts = Parts {
        capture: &PictureDesk,
        actor: &NoActor,
        decider: &ClickThenDone,
        confirm: &asker,
    };
    let result = run_goal(&parts, 1, "the form is sent", Duration::from_millis(100)).await;
    assert_eq!(result, Err(DesktopError::TimeLimit));
    // The step ended with its card up. The card goes with it: the app draws the
    // cards `pending_for` reports, and one whose answer is dropped must not stay
    // on screen asking for that answer.
    assert_eq!(
        confirms.pending_for("session-a").len(),
        0,
        "a card whose step ended is withdrawn"
    );
}

#[tokio::test]
async fn test_desktop_confirm_the_loop_goes_on_when_its_own_session_answers_yes() {
    let confirms = Arc::new(Confirmations::default());
    let answering = Arc::clone(&confirms);
    tokio::spawn(async move {
        let id = first_card(&answering, "session-a").await;
        answering.answer("session-a", id, Choice::Allow);
    });
    let asker = confirms.asker("session-a");
    let parts = Parts {
        capture: &PictureDesk,
        actor: &NoActor,
        decider: &ClickThenDone,
        confirm: &asker,
    };
    let result = run_goal(&parts, 1, "the form is sent", Duration::from_secs(10)).await;
    assert_eq!(result, Ok(Verdict::Confirmed));
}

#[tokio::test]
async fn test_desktop_confirm_allow_always_skips_later_cards_in_that_window_only() {
    let confirms = Arc::new(Confirmations::default());
    let asking = Arc::clone(&confirms);
    let first = tokio::spawn(async move { asking.asker("session-a").confirm(7, &click()).await });
    let id = first_card(&confirms, "session-a").await;
    assert!(confirms.answer("session-a", id, Choice::AllowAlways));
    assert!(first.await.expect("joined").expect("answered"));

    // The same window: no card, the action is allowed at once. Bounded, so a card that
    // waits for an answer fails here rather than hanging the test.
    let same = tokio::time::timeout(
        Duration::from_secs(1),
        confirms.asker("session-a").confirm(7, &click()),
    )
    .await
    .expect("no card: the action is allowed at once");
    assert!(same.expect("answered"));
    assert_eq!(
        confirms.pending_for("session-a").len(),
        0,
        "no card for the window"
    );

    // Another window of the same session still asks.
    let asking = Arc::clone(&confirms);
    let other = tokio::spawn(async move { asking.asker("session-a").confirm(8, &click()).await });
    let id_other = first_card(&confirms, "session-a").await;
    assert!(confirms.answer("session-a", id_other, Choice::Deny));
    assert!(!other.await.expect("joined").expect("answered"));
}

#[tokio::test]
async fn test_desktop_confirm_forgetting_a_window_asks_again() {
    let confirms = Arc::new(Confirmations::default());
    let asking = Arc::clone(&confirms);
    let first = tokio::spawn(async move { asking.asker("session-a").confirm(7, &click()).await });
    let id = first_card(&confirms, "session-a").await;
    assert!(confirms.answer("session-a", id, Choice::AllowAlways));
    assert!(first.await.expect("joined").expect("answered"));

    confirms.forget_window("session-a", 7);
    let asking = Arc::clone(&confirms);
    let again = tokio::spawn(async move { asking.asker("session-a").confirm(7, &click()).await });
    let id_again = first_card(&confirms, "session-a").await;
    assert!(confirms.answer("session-a", id_again, Choice::Deny));
    assert!(!again.await.expect("joined").expect("answered"));
}

#[tokio::test]
async fn test_desktop_confirm_allow_always_on_a_card_whose_step_ended_grants_nothing() {
    // The step times out and ends while its card is still up. The click then
    // lands on a card nobody waits for: it must not record an `Allow always`
    // grant for the session's window, or the next step there would act without
    // showing the person anything.
    let confirms = Arc::new(Confirmations::default());
    let asking = Arc::clone(&confirms);
    let ended = tokio::spawn(async move { asking.asker("session-a").confirm(7, &click()).await });
    let id = first_card(&confirms, "session-a").await;
    ended.abort();
    assert!(ended.await.is_err(), "the step ended without an answer");

    // The card went with the step: its number is not a card any more, so it
    // neither answers nor grants.
    assert_eq!(
        confirms.pending_for("session-a").len(),
        0,
        "the ended step's card is withdrawn"
    );
    assert!(!confirms.answer("session-a", id, Choice::AllowAlways));

    // A later step in the same window asks again: no grant was kept. Bounded, so
    // a grant that was kept fails here with a message rather than hanging until
    // the test runner kills the test.
    let asking = Arc::clone(&confirms);
    let later = tokio::spawn(async move { asking.asker("session-a").confirm(7, &click()).await });
    let id_later = tokio::time::timeout(Duration::from_secs(1), first_card(&confirms, "session-a"))
        .await
        .expect("a card: the ended step's grant was not kept");
    assert!(confirms.answer("session-a", id_later, Choice::Deny));
    assert!(!later.await.expect("joined").expect("answered"));
}
