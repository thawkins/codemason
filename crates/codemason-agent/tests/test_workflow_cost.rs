//! Tests for what a workflow run costs, and for `limits.cost_usd`.
//!
//! The scripted model reads 10 tokens and writes 5. With the prices of [`priced`]
//! an answer costs 15 dollars.

use std::sync::Arc;
use std::time::Duration;

use codemason_agent::Config;
use codemason_agent::event::EventBus;
use codemason_agent::session::SessionManager;
use codemason_agent::storage::Storage;
use codemason_agent::workflow::RunEnd;
use codemason_storage::{RunCostSummaryRow, SessionKind, TreeCost, WorkflowPartStatus};
use codemason_types::cost::{CostDetail, CostPart, CostState};
use serde_json::{Value, json};

#[path = "support/workflow_world.rs"]
mod workflow_world;
use workflow_world::*;

/// The model of the runs, at the provider [`BILLED`] unless a test says otherwise.
const MODEL: &str = "qwen3:latest";

fn config(prices: Value) -> Config {
    serde_json::from_value(json!({ "prices": prices })).unwrap()
}

fn priced() -> Config {
    let million = 1_000_000.0;
    config(json!([{ "model": MODEL, "input_per_1m": million, "output_per_1m": million }]))
}

fn cost_world(config: Config, replies: &[&'static str]) -> World {
    let replies = replies.iter().map(|text| ScriptedReply::TextOnly(text));
    crate::pin_catalog();
    let storage = Arc::new(Storage::open_in_memory().unwrap());
    let mut provider = scripted(replies.collect());
    provider.billed = true;
    let w = open_with_config(folder(), provider, storage, config);
    with_agents(w, 4)
}

/// Three items for an agent, with this limit.
fn three_items(cost_usd: Option<f64>) -> Value {
    let steps = json!({
        "list": command("echo '[1, 2, 3]'"),
        "each": {
            "type": "foreach",
            "items": "{{steps.list.output}}",
            "max_items": 5,
            "role": "builder",
            "prompt": "Look at {{item}}",
        },
    });
    let mut workflow = flow(steps, json!([link("list", "done", "each")]));
    workflow["version"] = json!(2);
    workflow["roles"]["builder"]["model"] = json!(format!("{BILLED}/{MODEL}"));
    if let Some(cost_usd) = cost_usd {
        workflow["limits"] = json!({ "cost_usd": cost_usd });
    }
    workflow
}

fn summary(id: &str, session: &str, usd: f64) -> RunCostSummaryRow {
    RunCostSummaryRow {
        id: id.into(),
        session_id: session.into(),
        model_id: MODEL.into(),
        input_tokens: 1,
        output_tokens: 1,
        total_cost_usd: usd,
        duration_ms: 1,
        created_at: "2027-01-15T08:00:00+00:00".into(),
        detail: CostDetail::default(),
    }
}

/// The part of a turn that `model` answered.
fn part(model: &str, usd: f64, state: CostState) -> CostPart {
    CostPart {
        model_id: model.into(),
        cost_usd: usd,
        state,
        ..CostPart::default()
    }
}

fn cost_limit() -> RunEnd {
    let reason = "cost limit reached".to_string();
    RunEnd::Failed { reason }
}

#[tokio::test]
async fn the_cost_of_a_run_is_that_of_all_sessions_below_it() {
    let w = cost_world(Config::default(), &[]);
    let sessions = &w.processor.session_manager;
    let child = |parent: &str| {
        let dir = w.dir.path().to_path_buf();
        let session = sessions.create_child_session(dir, parent, SessionKind::Subagent);
        session.unwrap().id
    };
    let run = sessions
        .create_session(w.dir.path().to_path_buf())
        .unwrap()
        .id;
    let other = sessions
        .create_session(w.dir.path().to_path_buf())
        .unwrap()
        .id;
    let item = child(&run);
    let below = child(&item);
    let priced = || part(MODEL, 0.5, CostState::Estimated);
    let unknown = |model| part(model, 0.0, CostState::Unknown);
    let partial = |model| part(model, 0.5, CostState::Partial);
    for (id, session, parts) in [
        ("1", &run, vec![priced()]),
        ("2", &item, vec![priced(), unknown("b")]),
        ("3", &below, vec![partial("a")]),
        ("4", &below, vec![unknown("b"), priced()]),
        ("5", &other, vec![priced(), unknown("c")]),
    ] {
        let row = summary(id, session, 0.5);
        w.storage.create_run_cost(&row, &parts).unwrap();
    }
    let expected = TreeCost {
        usd: 2.0,
        unpriced: vec!["a".into(), "b".into()],
    };
    assert_eq!(w.storage.session_tree_cost(&run).unwrap(), expected);
    assert_eq!(
        w.storage.session_tree_cost("none").unwrap(),
        TreeCost::default()
    );
}

/// The first item costs 15 dollars and the second reaches 30.
#[tokio::test]
async fn at_the_limit_nothing_new_starts() {
    let w = cost_world(priced(), &["one", "two", "three"]);
    let handle = w.start(&three_items(Some(20.0))).await;
    let run = handle.run_id.clone();
    assert_eq!(handle.wait().await, cost_limit());
    let parts = w.storage.workflow_parts(&run).unwrap();
    let states: Vec<_> = parts.iter().map(|part| part.status).collect();
    use WorkflowPartStatus::{Cancelled, Finished};
    assert_eq!(states, [Finished, Finished, Cancelled]);
    assert_eq!(w.request_count(), 2);
    let report = w.service.status(Some(&run)).await.unwrap();
    assert_eq!(report.cost.usd, 30.0);
    assert_eq!(report.cost.unpriced, Vec::<String>::new());
}

/// An agent that asks the model once and then does not end well: `provider` says how.
/// `unpriced` are the models with a request whose cost is not known.
async fn cost_after(mut provider: ScriptedProvider, last: ScriptedReply, unpriced: &[&str]) {
    crate::pin_catalog();
    provider.billed = true;
    let think = ScriptedReply::ToolCallNamed {
        name: "think",
        args: r#"{"thought":"go on"}"#.to_string(),
    };
    provider.replies = Arc::new(std::sync::Mutex::new(vec![think, last]));
    let storage = Arc::new(Storage::open_in_memory().unwrap());
    let w = with_agents(open_with_config(folder(), provider, storage, priced()), 4);
    let mut workflow = three_items(Some(10.0));
    workflow["steps"]["each"]["timeout_secs"] = json!(2);
    let handle = w.start(&workflow).await;
    let run = handle.run_id.clone();
    assert_eq!(handle.wait().await, cost_limit());
    let parts = w.storage.workflow_parts(&run).unwrap();
    let states: Vec<_> = parts.iter().map(|part| part.status).collect();
    use WorkflowPartStatus::{Cancelled, Finished};
    assert_eq!(states, [Finished, Cancelled, Cancelled]);
    assert_eq!(parts[0].exit.as_deref(), Some("failed"));
    let report = w.service.status(Some(&run)).await.unwrap();
    assert_eq!(report.cost.usd, 15.0, "the first answer, once");
    assert_eq!(report.cost.unpriced, unpriced);
}

/// The provider may charge for the request that was given up, and nobody knows what.
#[tokio::test]
async fn an_agent_that_runs_out_of_time_still_costs() {
    let one_answer = ScriptedProvider {
        gate: Some(Arc::new(tokio::sync::Semaphore::new(1))),
        ..Default::default()
    };
    cost_after(one_answer, ScriptedReply::TextOnly("never"), &[MODEL]).await;
}

#[tokio::test]
async fn an_agent_that_ends_with_an_error_still_costs() {
    cost_after(ScriptedProvider::default(), ScriptedReply::Refused, &[]).await;
}

/// What reaches the limit last has done the work, so the run did not fail.
#[tokio::test]
async fn a_run_that_ends_at_the_limit_is_completed() {
    let w = cost_world(priced(), &["one", "two", "three"]);
    let handle = w.start(&three_items(Some(45.0))).await;
    assert_eq!(handle.wait().await, RunEnd::Completed);
}

#[tokio::test]
async fn without_a_limit_cost_ends_nothing() {
    let w = cost_world(priced(), &["one", "two", "three"]);
    let handle = w.start(&three_items(None)).await;
    let run = handle.run_id.clone();
    assert_eq!(handle.wait().await, RunEnd::Completed);
    let report = w.service.status(Some(&run)).await.unwrap();
    assert_eq!(report.cost.usd, 45.0);
}

/// A reader waits for a cost that is still being written.
#[tokio::test(flavor = "multi_thread")]
async fn a_slow_write_counts_before_the_next_start() {
    let dir = crate::test_temp_dir().unwrap();
    let path = dir.path().join("cost.db");
    let storage = Arc::new(Storage::open(&path).unwrap());
    let sessions = SessionManager::new(Arc::clone(&storage), Arc::new(EventBus::new(16)));
    let id = sessions
        .create_session(dir.path().to_path_buf())
        .unwrap()
        .id;
    sessions.flush_cost_writes().await;

    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    sessions.write_cost(
        summary("1", &id, 2.5),
        vec![part(MODEL, 2.5, CostState::Estimated)],
    );
    let early = tokio::time::timeout(Duration::from_millis(100), sessions.flush_cost_writes());
    assert!(early.await.is_err(), "it is not written yet");
    db.execute_batch("COMMIT").unwrap();
    sessions.flush_cost_writes().await;
    assert_eq!(storage.session_tree_cost(&id).unwrap().usd, 2.5);
}

#[tokio::test]
async fn a_resumed_run_keeps_its_cost() {
    let w = cost_world(priced(), &["one", "two", "three"]);
    let mut workflow = three_items(Some(20.0));
    workflow["steps"]["ask"] = approval();
    workflow["steps"]["first"] = agent();
    workflow["steps"]["second"] = agent();
    workflow["links"] = json!([
        link("first", "done", "second"),
        link("second", "done", "ask"),
        link("ask", "approved", "list"),
        link("list", "done", "each"),
    ]);
    workflow["limits"] = json!({ "cost_usd": 30.5 });
    let handle = w.start(&workflow).await;
    let run = handle.run_id.clone();
    assert_eq!(handle.wait().await, RunEnd::Waiting);
    w.approve(&run, None).await.unwrap();
    let ended = || w.run(&run).status.is_final();
    eventually("the run ends", ended).await;
    assert_eq!(w.run(&run).reason.as_deref(), Some("cost limit reached"));
    assert_eq!(w.request_count(), 3, "one item, and then it is over 30.5");
}

/// The model of a request that is not billed, or has a price, is not named.
#[test]
fn a_model_without_a_price_is_named_and_not_free() {
    use codemason_agent::cost::{PriceBook, RequestUsage, RunCostSummary};
    use codemason_types::cost::{RequestCost, group_parts};
    crate::pin_catalog();
    let prices = PriceBook::new(&Config::default());
    let used = |provider: &str, model: &str, tokens| {
        let usage = RequestUsage {
            provider_id: provider.into(),
            model_id: model.into(),
            input_tokens: tokens,
            reported: true,
            ..RequestUsage::default()
        };
        let (cost_usd, state) = prices.price(&usage, chrono::Utc::now());
        RequestCost {
            provider_id: usage.provider_id,
            model_id: usage.model_id,
            input_tokens: tokens,
            cost_usd,
            state,
            ..RequestCost::default()
        }
    };
    let storage = Storage::open_in_memory().unwrap();
    let cost_of = |session: &str, requests: &[RequestCost]| {
        storage.create_session(session, "/tmp/p").unwrap();
        let sum = RunCostSummary::new(session, requests);
        let mut row = summary(session, session, sum.total_cost_usd);
        row.detail = sum.detail;
        storage
            .create_run_cost(&row, &group_parts(requests))
            .unwrap();
        storage.session_tree_cost(session).unwrap()
    };
    let local = || used("ollama", "local", 5);
    let priced = || used("openai", "gpt-4o", 9);
    let gpt_usd = priced().cost_usd.expect("gpt-4o has a price");
    assert!(gpt_usd > 0.0);

    let cost = cost_of("with", &[local(), used("openai", "new", 1), priced()]);
    assert_eq!(cost.unpriced, ["new"]);
    assert_eq!(cost.usd, gpt_usd);
    let cost = cost_of("without", &[local(), priced()]);
    assert_eq!(cost.unpriced, Vec::<String>::new());
    assert_eq!(cost.usd, gpt_usd);
}

/// The run goes on, as its limit cannot count that model, and says which it is.
#[tokio::test]
async fn a_run_names_the_model_it_used_without_a_price() {
    let w = cost_world(Config::default(), &["one", "two", "three"]);
    let handle = w.start(&three_items(Some(20.0))).await;
    let run = handle.run_id.clone();
    assert_eq!(handle.wait().await, RunEnd::Completed);
    let expected = TreeCost {
        usd: 0.0,
        unpriced: vec![MODEL.into()],
    };
    let report = w.service.status(Some(&run)).await.unwrap();
    assert_eq!(report.cost, expected);
}

/// A model on this computer costs nothing, so it is not one without a price.
#[tokio::test]
async fn the_models_without_a_price_are_known_before_the_start() {
    crate::pin_catalog();
    let replies = ["one", "two", "three"].map(ScriptedReply::TextOnly);
    let w = world(replies.into());
    let mut workflow = three_items(None);
    workflow["roles"]["builder"]["model"] = json!(format!("ollama/{MODEL}"));
    let handle = w.start(&workflow).await;
    let run = handle.run_id.clone();
    assert_eq!(handle.wait().await, RunEnd::Completed);
    let report = w.service.status(Some(&run)).await.unwrap();
    assert_eq!(report.cost, TreeCost::default());

    for (model, expected) in [
        ("ollama/qwen3:latest", vec![]),
        ("openai/gpt-4o", vec![]),
        ("openai/unheard-of", vec!["unheard-of".to_string()]),
    ] {
        workflow["roles"]["builder"]["model"] = json!(model);
        w.save(&workflow);
        let loaded = w.service.load("flow").unwrap();
        assert_eq!(
            w.service.unpriced_models(&loaded.workflow),
            expected,
            "{model}"
        );
    }
    // Only roles that a step uses count.
    workflow["steps"]["each"] = command("true");
    w.save(&workflow);
    let loaded = w.service.load("flow").unwrap();
    assert_eq!(
        w.service.unpriced_models(&loaded.workflow),
        Vec::<String>::new()
    );
}
