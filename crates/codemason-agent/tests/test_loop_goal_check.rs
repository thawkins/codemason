//! Tests of the goal check of a running loop: a loop without a check command
//! completes only when a separate model call finds its goal met.

#[path = "support/loop_rig.rs"]
mod loop_rig;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use codemason_agent::event::Event;
use codemason_agent::llm::ChatRequest;
use codemason_agent::session::loop_state::LoopSpec;
use loop_rig::{BILLED, Ended, MET, NOT_MET, Reply, Rig, text_at};
use serde_json::json;

fn spec() -> LoopSpec {
    LoopSpec::new("general", "all tests pass")
}

/// Why the loop is paused; it has not ended.
fn pause_reason(rig: &mut Rig) -> String {
    let mut reasons = Vec::new();
    for event in rig.seen() {
        match event {
            Event::LoopPaused { reason, .. } => reasons.push(reason),
            Event::LoopTerminated { status, .. } => panic!("it ended as {status}"),
            _ => {}
        }
    }
    assert_eq!(reasons.len(), 1);
    reasons.remove(0)
}

#[tokio::test]
async fn test_goal_check_met_completes() {
    let mut rig = Rig::new(&json!({}), &[Reply::Tool, Reply::Text("All good.")], &[]);
    rig.run(Some(spec())).await;

    assert_eq!((rig.agent_requests(), rig.check_requests()), (2, 1));
    let (ended, _) = rig.told();
    let expected = Ended {
        status: "completed".to_string(),
        verification: Some("goal check: 42 passed".to_string()),
        reason: None,
    };
    assert_eq!(ended, [expected]);
    assert!(!rig.processor.loop_active(&rig.session_id).await);

    // The check saw the goal, the tool call and the last words.
    let requests = rig.script.check_requests.lock().expect("lock");
    let prompt = text_at(&requests[0], 0);
    for seen in ["all tests pass", "a deep thought", "All good."] {
        assert!(prompt.contains(seen), "{seen}: {prompt}");
    }
}

#[tokio::test]
async fn test_goal_check_not_met_continues() {
    let mut rig = Rig::new(&json!({}), &[Reply::Text("I am done.")], &[Some(NOT_MET)]);
    rig.run(Some(spec())).await;

    assert_eq!((rig.agent_requests(), rig.check_requests()), (2, 2));
    let (ended, notices) = rig.told();
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].status, "completed");
    let notice = "Goal not met (check 1 of 10): 3 tests still fail. Continuing.";
    assert!(notices.iter().any(|n| n == notice), "{notices:?}");

    // The agent gets its own answer back, then what is missing.
    let requests = rig.script.agent_requests.lock().expect("lock");
    let last = requests[1].messages.len() - 1;
    assert_eq!(requests[1].messages[last].role, "user");
    assert!(text_at(&requests[1], last).contains("3 tests still fail."));
    assert_eq!(requests[1].messages[last - 1].role, "assistant");
    assert_eq!(text_at(&requests[1], last - 1), "I am done.");
}

#[tokio::test]
async fn test_goal_check_stops_at_the_limit() {
    let settings = json!({"max_goal_checks": 2});
    let mut rig = Rig::new(&settings, &[], &[Some(NOT_MET), Some(NOT_MET)]);
    rig.run(Some(spec())).await;

    assert_eq!((rig.agent_requests(), rig.check_requests()), (2, 2));
    let reason = pause_reason(&mut rig);
    assert_eq!(
        reason,
        "the goal was not met in 2 checks; the last one said: 3 tests still fail."
    );
}

/// 0 is no way to run without a limit or without a check.
#[tokio::test]
async fn test_goal_check_limit_of_zero_is_one() {
    let mut rig = Rig::new(&json!({"max_goal_checks": 0}), &[], &[Some(NOT_MET)]);
    rig.run(Some(spec())).await;
    assert_eq!(rig.check_requests(), 1);
    pause_reason(&mut rig);
}

#[tokio::test]
async fn test_goal_check_unusable_twice() {
    let mut rig = Rig::new(&json!({}), &[], &[Some("it is met"), Some("really")]);
    rig.run(Some(spec())).await;
    assert_eq!((rig.agent_requests(), rig.check_requests()), (1, 2));
    let reason = pause_reason(&mut rig);
    assert_eq!(
        reason,
        "the goal could not be checked: the answer has no JSON"
    );
}

#[tokio::test]
async fn test_goal_check_one_bad_answer_is_asked_again() {
    let mut rig = Rig::new(&json!({}), &[], &[Some("it is met"), Some(MET)]);
    rig.run(Some(spec())).await;
    assert_eq!((rig.agent_requests(), rig.check_requests()), (1, 2));
    assert_eq!(rig.told().0[0].status, "completed");
}

/// The agent's request takes 110 tokens and the check 110 more.
#[tokio::test]
async fn test_goal_check_tokens_use_up_the_budget() {
    let mut rig = Rig::new(&json!({"cost_limit": 200}), &[], &[Some(NOT_MET)]);
    rig.run(Some(spec())).await;
    assert_eq!((rig.agent_requests(), rig.check_requests()), (1, 1));
    let (ended, notices) = rig.told();
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].status, "budget_exhausted");
    let notice = "Goal not met (check 1 of 10): 3 tests still fail.";
    assert!(notices.iter().any(|n| n == notice), "{notices:?}");
}

#[tokio::test]
async fn test_goal_check_not_run() {
    // With a check command, its exit status decides.
    let mut rig = Rig::new(&json!({}), &[], &[]);
    let mut with_command = spec();
    with_command.verify_cmd = Some("true".to_string());
    rig.run(Some(with_command)).await;
    assert_eq!(rig.check_requests(), 0);
    assert_eq!(rig.told().0[0].status, "completed");

    // Turned off, the agent's word is enough.
    let mut rig = Rig::new(&json!({"judge": false}), &[], &[]);
    rig.run(Some(spec())).await;
    assert_eq!((rig.agent_requests(), rig.check_requests()), (1, 0));
    let expected = Ended {
        status: "completed".to_string(),
        verification: None,
        reason: None,
    };
    assert_eq!(rig.told().0, [expected]);

    // A plain chat turn has no goal.
    let mut rig = Rig::new(&json!({}), &[], &[]);
    rig.run(None).await;
    assert_eq!((rig.agent_requests(), rig.check_requests()), (1, 0));
    assert_eq!(rig.told().0, []);
}

/// A part of an answer still fails the loop, whatever a check would say.
#[tokio::test]
async fn test_goal_check_not_run_after_a_cut_off_answer() {
    let cut_off = vec![Reply::CutOff; 20];
    let mut rig = Rig::new(&json!({}), &cut_off, &[]);
    rig.run(Some(spec())).await;
    assert_eq!(rig.check_requests(), 0);
    let (ended, _) = rig.told();
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].status, "error");
}

#[tokio::test]
async fn test_goal_check_uses_judge_model() {
    let settings = json!({"judge_model": {"provider_id": "ollama", "model_id": "small"}});
    let rig = Rig::new(&settings, &[], &[]);
    rig.run(Some(spec())).await;
    let model_of = |requests: &Mutex<Vec<ChatRequest>>| {
        let requests = requests.lock().expect("lock");
        requests[0].model.clone()
    };
    assert_eq!(model_of(&rig.script.check_requests), "small");
    assert_eq!(model_of(&rig.script.agent_requests), "qwen3:latest");
}

/// A model that is not there is a check that gives no answer.
#[tokio::test]
async fn test_goal_check_with_an_unknown_provider() {
    let settings = json!({"judge_model": {"provider_id": "nowhere", "model_id": "small"}});
    let mut rig = Rig::new(&settings, &[], &[]);
    rig.run(Some(spec())).await;
    let reason = pause_reason(&mut rig);
    assert!(reason.contains("'nowhere' is not registered"), "{reason}");
}

/// The input and output tokens in the cost summary of a turn.
fn summary_tokens(rig: &mut Rig) -> Vec<(u64, u64)> {
    let of_summary = |event: Event| match event {
        Event::RunCostSummary {
            input_tokens,
            output_tokens,
            ..
        } => Some((input_tokens, output_tokens)),
        _ => None,
    };
    rig.seen().into_iter().filter_map(of_summary).collect()
}

/// Two requests of the agent and two checks, 100 and 10 tokens each.
#[tokio::test]
async fn test_goal_check_is_in_the_cost_summary() {
    let mut rig = Rig::new(&json!({}), &[], &[Some(NOT_MET)]);
    rig.run(Some(spec())).await;
    assert_eq!((rig.agent_requests(), rig.check_requests()), (2, 2));
    assert_eq!(summary_tokens(&mut rig), [(400, 40)]);
}

/// The price of a check is that of its own model.
#[tokio::test]
async fn test_goal_check_costs_what_its_model_costs() {
    let settings = json!({"judge_model": {"provider_id": BILLED, "model_id": "gpt-4o"}});
    let mut rig = Rig::new(&settings, &[], &[]);
    rig.run(Some(spec())).await;
    let cost = rig.seen().into_iter().find_map(|event| match event {
        Event::RunCostSummary { total_cost_usd, .. } => Some(total_cost_usd),
        _ => None,
    });
    // 100 in at $2.50 and 10 out at $10 for a million; the agent's model is free.
    let cost = cost.expect("a summary");
    assert!((cost - 0.000_35).abs() < 1e-9, "{cost}");
}

/// What a check used is known before its answer, so it counts without one too.
#[tokio::test]
async fn test_goal_check_that_is_dropped_counts() {
    let mut rig = Rig::new(&json!({}), &[], &[None]);
    let processor = Arc::clone(&rig.processor);
    let (id, script) = (rig.session_id.clone(), Arc::clone(&rig.script));
    let press = async {
        while script.check_requests.lock().expect("lock").is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        processor.request_loop_interrupt(&id);
    };
    Box::pin(async { tokio::join!(press, rig.run(Some(spec()))) }).await;
    assert_eq!(summary_tokens(&mut rig), [(200, 20)]);
}

/// `Esc` does not wait for a check that never answers.
#[tokio::test]
async fn test_goal_check_interrupted() {
    let mut rig = Rig::new(&json!({}), &[], &[None]);
    let processor = Arc::clone(&rig.processor);
    let (id, script) = (rig.session_id.clone(), Arc::clone(&rig.script));
    let press = async {
        while script.check_requests.lock().expect("lock").is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(processor.request_loop_interrupt(&id));
        tokio::time::Instant::now()
    };
    let run = async {
        rig.run(Some(spec())).await;
        tokio::time::Instant::now()
    };
    let both = Box::pin(async { tokio::join!(press, run) });
    let (pressed, ended) = tokio::time::timeout(Duration::from_secs(30), both)
        .await
        .expect("the loop ends");
    let took = ended.saturating_duration_since(pressed);
    assert!(took < Duration::from_secs(2), "{took:?}");
    let (ended, _) = rig.told();
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].status, "interrupted");
    assert_eq!(rig.agent_requests(), 1);
}
