//! Tests for `app::research_plan` (gap G5): the plan notice, the App's
//! pending plan, and the decision reaching the waiting run.

mod support;

use codemason_app_core::app::research_plan::{AppPlanGate, PlanKey, PlanNotice};
use codemason_app_core::status_text;
use codemason_research::{PlanDecision, PlanGate, PlanProposal};
use codemason_types::event::Event;

fn proposal() -> PlanProposal {
    PlanProposal {
        name: "runtimes".to_string(),
        topic: "rust async runtimes".to_string(),
        queries: vec!["tokio".to_string(), "smol".to_string()],
    }
}

#[test]
fn test_research_plan_notice_round_trips() {
    let notice = PlanNotice {
        project: "/project".to_string(),
        name: "runtimes".to_string(),
        topic: "t".to_string(),
        queries: vec!["q".to_string()],
        ended: false,
    };
    assert_eq!(PlanNotice::from_notice(&notice.to_notice()), Some(notice));
    assert_eq!(PlanNotice::from_notice("plain"), None);
}

/// Feed the gate's published plan to the App and return its decision task.
async fn waiting_run(
    app: &mut codemason_app_core::app::App,
) -> tokio::task::JoinHandle<PlanDecision> {
    let gate = AppPlanGate {
        gates: app.research_plan_gates.clone(),
        event_bus: app.event_bus.clone(),
        project: app.cwd_path.clone(),
    };
    let mut rx = app.event_bus.subscribe();
    let run = tokio::spawn(async move { gate.review(proposal()).await });
    let notice = loop {
        match rx.recv().await.expect("the gate publishes its plan") {
            event @ Event::AgentNotice { .. } => break event,
            _ => {}
        }
    };
    app.handle_event(notice).await;
    run
}

#[tokio::test]
async fn test_research_plan_dialog_sends_the_edited_queries() {
    let mut app = support::make_app();
    let run = waiting_run(&mut app).await;
    let plan = app.research_plan.as_mut().expect("the plan is shown");
    assert_eq!(plan.queries, "tokio\nsmol");
    plan.queries = "tokio benchmarks\n".to_string();
    app.research_plan_from_dialog(true);
    assert_eq!(app.research_plan, None);
    assert_eq!(
        run.await.expect("run"),
        PlanDecision::Approve(vec!["tokio benchmarks".to_string()])
    );
}

#[tokio::test]
async fn test_research_plan_command_cancels_the_run() {
    let mut app = support::make_app();
    let run = waiting_run(&mut app).await;
    let line = app
        .research_plan_decide("runtimes", PlanDecision::Cancel)
        .expect("a run is waiting");
    assert!(line.contains("cancelled"), "{line}");
    assert_eq!(run.await.expect("run"), PlanDecision::Cancel);
    let again = app.research_plan_decide("runtimes", PlanDecision::Cancel);
    assert!(again.is_err(), "the decision is taken once");
}

/// PR 263 review: a review that ends without a decision (the timeout drops
/// it, or the run stops) closes the dialog and frees the item's gate, so a
/// later Cancel run does not find a dead channel.
#[tokio::test]
async fn test_research_plan_dropped_review_closes_the_dialog() {
    let mut app = support::make_app();
    let mut rx = app.event_bus.subscribe();
    let run = waiting_run(&mut app).await;
    assert!(app.research_plan.is_some(), "the plan is shown");
    run.abort();
    assert!(run.await.is_err(), "the review was dropped");
    let ended = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            match rx.recv().await.expect("the bus stays open") {
                Event::AgentNotice { message, .. }
                    if PlanNotice::from_notice(&message).is_some_and(|n| n.ended) =>
                {
                    break Event::AgentNotice {
                        session_id: String::new(),
                        message,
                    };
                }
                _ => {}
            }
        }
    })
    .await
    .expect("the end of the review is published");
    app.handle_event(ended).await;
    assert_eq!(app.research_plan, None, "the dialog closes");
    assert!(
        app.research_plan_gates
            .lock()
            .expect("gates")
            .get(&PlanKey::new(&app.cwd_path, "runtimes"))
            .is_none(),
        "the gate is freed"
    );
    assert_eq!(app.status, status_text::research_plan_closed("runtimes"));
}
