//! The check of a comparison's or tracker's list in the app: the clock, edits,
//! decisions, and every way a run can end while it waits.

use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use codemason_agent::event::Event;
use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::provider::{ModelInfo, Provider};
use codemason_agent::tool::{Tool, ToolContext, ToolOutput, ToolRegistry};
use codemason_app_core::app::App;
use codemason_app_core::app::research_review::{
    PendingReview, RESEARCH_REVIEW_NOTICE, REVIEW_TIME,
};
use codemason_app_core::app::research_schedule::{ScheduleDeps, run_scheduled_update};
use codemason_app_core::research_progress::{SessionPhase, StepStatus};
use codemason_config::{Capabilities, Cost};
use codemason_research::recipe::{Alternative, Better, Property, plan_problem};
use codemason_research::{MAX_ALTERNATIVES, RecipeGate, RecipePlan, ResearchKind, ReviewDecision};
use codemason_types::{ThinkingConfig, ThinkingLevel};
use tokio::task::JoinHandle;

#[path = "support/mod.rs"]
mod support;

fn property(name: &str) -> Property {
    Property {
        name: name.to_string(),
        look_for: name.to_string(),
        better: Better::Judgement,
        weight: 3,
    }
}

fn comparison(options: &[&str]) -> RecipePlan {
    let option = |name: &&str| Alternative {
        name: name.to_string(),
        sites: 1,
        yours: false,
        named_by: Vec::new(),
    };
    RecipePlan {
        kind: ResearchKind::Compare,
        ranked_by: "overall".to_string(),
        alternatives: options.iter().map(option).collect(),
        also_seen: Vec::new(),
        item_kind: String::new(),
        properties: vec![property("Price")],
    }
}

fn tracker(item_kind: &str) -> RecipePlan {
    RecipePlan {
        kind: ResearchKind::Track,
        ranked_by: String::new(),
        alternatives: Vec::new(),
        also_seen: Vec::new(),
        item_kind: item_kind.to_string(),
        properties: vec![property("Price")],
    }
}

fn app_with_session() -> App {
    let mut app = support::make_app();
    app.session.session_id = Some("s1".to_string());
    app
}

/// Let the app take in what its runs left for it.
async fn wake(app: &mut App) {
    // The waiting runs get their turn first.
    tokio::time::sleep(Duration::from_millis(1)).await;
    app.handle_event(Event::AgentNotice {
        session_id: String::new(),
        message: RESEARCH_REVIEW_NOTICE.to_string(),
    })
    .await;
}

/// Start a run of session `session` that waits for the check of `plan`.
async fn wait_for_check(
    app: &mut App,
    session: &str,
    name: &str,
    plan: &RecipePlan,
) -> JoinHandle<ReviewDecision> {
    let gate = app.research_recipe_gate(session);
    let (item, plan) = (name.to_string(), plan.clone());
    let run = tokio::spawn(async move { gate.review(&item, "a topic", plan).await });
    wake(app).await;
    run
}

fn waiting(app: &App) -> Vec<&str> {
    let reviews = app.research_reviews.iter();
    reviews.map(|review| review.name.as_str()).collect()
}

fn approved(decision: ReviewDecision) -> RecipePlan {
    match decision {
        ReviewDecision::Approve(plan) => plan,
        ReviewDecision::Cancel => panic!("the run was cancelled"),
    }
}

async fn answer(run: JoinHandle<ReviewDecision>) -> ReviewDecision {
    let answer = tokio::time::timeout(Duration::from_secs(1), run).await;
    answer.expect("the run goes on").expect("no panic")
}

// -- The clock --------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn test_unanswered_review_approves_after_the_timeout() {
    let mut app = app_with_session();
    let plan = comparison(&["Puma", "Juke"]);
    let begun = tokio::time::Instant::now();
    let run = wait_for_check(&mut app, "s1", "suvs", &plan).await;
    let review = app.research_reviews[0].clone();
    assert_eq!(
        (review.name.as_str(), review.topic.as_str()),
        ("suvs", "a topic")
    );
    assert_eq!(
        (&review.plan, review.session_id.as_deref()),
        (&plan, Some("s1"))
    );
    // What the screen counts down to is when the run goes on.
    assert_eq!(REVIEW_TIME, Duration::from_secs(300));
    assert_eq!(review.deadline, Some((begun + REVIEW_TIME).into_std()));

    tokio::time::sleep_until(begun + REVIEW_TIME - Duration::from_millis(5)).await;
    assert!(!run.is_finished());
    assert_eq!(approved(answer(run).await), plan);
    let waited = begun.elapsed();
    assert!(waited < REVIEW_TIME + Duration::from_secs(1), "{waited:?}");
    wake(&mut app).await;
    assert_eq!(waiting(&app), [""; 0]);
}

#[tokio::test(start_paused = true)]
async fn test_an_edit_stops_the_clock() {
    let mut app = app_with_session();
    let run = wait_for_check(&mut app, "s1", "suvs", &comparison(&["Puma"])).await;
    app.research_review_edited("suvs");
    app.research_review_edited("suvs");
    assert_eq!(app.research_reviews[0].deadline, None);
    app.research_reviews[0].plan = comparison(&["Puma", "Kona"]);

    tokio::time::sleep(REVIEW_TIME * 20).await;
    wake(&mut app).await;
    assert!(!run.is_finished());
    assert_eq!(waiting(&app), ["suvs"]);

    let plan = app.research_reviews[0].plan.clone();
    app.research_review_decide("suvs", ReviewDecision::Approve(plan.clone()))
        .expect("it is approved");
    assert_eq!(waiting(&app), [""; 0]);
    assert_eq!(approved(answer(run).await), plan);
}

/// The clock ran out, but the app has not heard of it when the edit comes.
#[tokio::test(start_paused = true)]
async fn test_an_edit_a_moment_too_late_finds_the_review_closed() {
    let mut app = app_with_session();
    let plan = comparison(&["Puma"]);
    let run = wait_for_check(&mut app, "s1", "suvs", &plan).await;
    assert_eq!(approved(run.await.expect("no panic")), plan);
    assert_eq!(waiting(&app), ["suvs"], "nobody has told the app");
    app.research_review_edited("suvs");
    assert_eq!(waiting(&app), [""; 0]);
}

/// One millisecond is left when the edit comes.
#[tokio::test(start_paused = true)]
async fn test_an_edit_at_the_last_moment_holds_the_run() {
    let mut app = app_with_session();
    let run = wait_for_check(&mut app, "s1", "suvs", &comparison(&["Puma"])).await;
    // One went by when the app was woken.
    tokio::time::sleep(Duration::from_millis(299_998)).await;
    assert!(!run.is_finished());
    app.research_review_edited("suvs");
    tokio::time::sleep(REVIEW_TIME).await;
    wake(&mut app).await;
    assert!(!run.is_finished());
    assert_eq!(waiting(&app), ["suvs"]);
}

// -- Decisions --------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn test_two_runs_waiting_keep_their_own_plans() {
    let mut app = app_with_session();
    let (cars, news) = (comparison(&["Puma"]), tracker("model release"));
    let first = wait_for_check(&mut app, "s1", "suvs", &cars).await;
    let second = wait_for_check(&mut app, "s1", "models", &news).await;
    assert_eq!(waiting(&app), ["suvs", "models"]);
    assert_eq!(app.research_reviews[0].plan, cars);
    assert_eq!(app.research_reviews[1].plan, news);

    // An edit of one does not stop the clock of the other.
    app.research_review_edited("models");
    assert!(app.research_reviews[0].deadline.is_some());
    let changed = tracker("price change");
    app.research_review_decide("models", ReviewDecision::Approve(changed.clone()))
        .expect("it is approved");
    assert_eq!(approved(answer(second).await), changed);
    assert!(!first.is_finished());
    assert_eq!(waiting(&app), ["suvs"]);
    assert_eq!(approved(first.await.expect("no panic")), cars);
}

#[tokio::test(start_paused = true)]
async fn test_a_plan_with_no_alternatives_cannot_be_approved() {
    let mut app = app_with_session();
    let run = wait_for_check(&mut app, "s1", "suvs", &comparison(&["Puma"])).await;
    let many: Vec<String> = (0..=MAX_ALTERNATIVES).map(|i| format!("Car {i}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let mut no_property = comparison(&["Puma"]);
    no_property.properties.clear();
    // The type is the run's, whatever the list says it is.
    let other_type = tracker("model release");
    for (plan, why) in [
        (comparison(&[]), "no alternative"),
        (comparison(&[" "]), "no alternative"),
        (comparison(&many), "more than 12 alternatives"),
        (no_property, "no property"),
        (other_type, "no alternative"),
    ] {
        let refused = app.research_review_decide("suvs", ReviewDecision::Approve(plan));
        let reason = refused.expect_err(why);
        assert!(reason.contains(why), "{reason}");
        assert!(app.status.contains(why), "{}", app.status);
        assert_eq!(waiting(&app), ["suvs"]);
    }
    // Somebody is there: the run no longer goes on by itself.
    assert_eq!(app.research_reviews[0].deadline, None);
    tokio::time::sleep(REVIEW_TIME * 2).await;
    assert!(!run.is_finished());
    let good = comparison(&many[1..]);
    app.research_review_decide("suvs", ReviewDecision::Approve(good.clone()))
        .expect("twelve are fine");
    assert_eq!(approved(answer(run).await), good);
}

#[test]
fn test_a_tracker_needs_to_say_what_it_tracks() {
    assert_eq!(plan_problem(&tracker("model release")), None);
    let mut plan = tracker("model release");
    plan.properties.clear();
    assert_eq!(plan_problem(&plan), None, "details are optional");
    assert!(plan_problem(&tracker(" ")).is_some());
    plan.properties = (0..6).map(|i| property(&format!("D{i}"))).collect();
    let problem = plan_problem(&plan).expect("too many");
    assert!(problem.contains("more than 5 details"), "{problem}");
}

#[tokio::test(start_paused = true)]
async fn test_a_decision_for_a_closed_review_is_refused() {
    let mut app = app_with_session();
    let plan = comparison(&["Puma"]);
    let run = wait_for_check(&mut app, "s1", "suvs", &plan).await;
    assert_eq!(approved(run.await.expect("no panic")), plan);
    // The app still shows it, and then no longer does.
    for _ in 0..2 {
        let late = ReviewDecision::Approve(comparison(&["Kona"]));
        let reason = app.research_review_decide("suvs", late).expect_err("late");
        assert!(reason.contains("no longer waits"), "{reason}");
        assert_eq!(waiting(&app), [""; 0]);
    }
    assert!(
        app.research_review_decide("suvs", ReviewDecision::Cancel)
            .is_err()
    );
}

// -- The run ends while it waits ----------------------------------------------

/// A stopped run drops the wait, and the app hears of it.
#[tokio::test(start_paused = true)]
async fn test_a_dropped_wait_closes_its_review() {
    let mut app = app_with_session();
    let run = wait_for_check(&mut app, "s1", "suvs", &comparison(&["Puma"])).await;
    let mut events = app.event_bus.subscribe();
    run.abort();
    let event = events.recv().await.expect("the app is woken");
    app.handle_event(event).await;
    assert_eq!(waiting(&app), [""; 0]);
}

#[tokio::test(start_paused = true)]
async fn test_a_run_whose_app_is_gone_stops() {
    let mut app = app_with_session();
    let gate = app.research_recipe_gate("s1");
    let run = wait_for_check(&mut app, "s1", "suvs", &comparison(&["Puma"])).await;
    drop(app);
    assert_eq!(answer(run).await, ReviewDecision::Cancel);
    let late = gate.review("suvs", "a topic", comparison(&["Puma"])).await;
    assert_eq!(late, ReviewDecision::Cancel);
}

#[tokio::test(start_paused = true)]
async fn test_a_review_waits_while_the_user_is_in_another_session() {
    let mut app = app_with_session();
    app.open_new_session().expect("a second session");
    let run = wait_for_check(&mut app, "s1", "suvs", &comparison(&["Puma"])).await;
    let review = app.research_reviews[0].clone();
    assert_eq!(review.session_id.as_deref(), Some("s1"));
    assert_ne!(review.session_id, app.session.session_id);
    assert!(app.status.contains("suvs"), "{}", app.status);
    assert!(!run.is_finished());
}

/// Nobody can answer for a closed session: the run goes on at once.
#[tokio::test(start_paused = true)]
async fn test_closing_the_session_ends_its_reviews() {
    let mut app = app_with_session();
    let begun = tokio::time::Instant::now();
    let run = wait_for_check(&mut app, "s1", "suvs", &comparison(&["Puma"])).await;
    let half_done = wait_for_check(&mut app, "s1", "vans", &comparison(&["Transit"])).await;
    let edited = comparison(&["Puma", "Kona"]);
    app.research_review_edited("suvs");
    app.research_reviews[0].plan = edited.clone();
    app.research_review_edited("vans");
    app.research_reviews[1].plan.alternatives.clear();

    app.session.session_id = Some("s2".to_string());
    wake(&mut app).await;
    assert_eq!(waiting(&app), [""; 0]);
    assert_eq!(approved(answer(run).await), edited);
    assert_eq!(answer(half_done).await, ReviewDecision::Cancel);
    assert!(begun.elapsed() < REVIEW_TIME);
}

#[tokio::test(start_paused = true)]
async fn test_quitting_stops_the_runs_that_wait() {
    let mut app = app_with_session();
    let run = wait_for_check(&mut app, "s1", "suvs", &comparison(&["Puma"])).await;
    app.save_on_quit();
    assert_eq!(waiting(&app), [""; 0]);
    assert_eq!(answer(run).await, ReviewDecision::Cancel);
}

/// A screenshot or GUI test puts a review in by hand.
#[tokio::test]
async fn test_a_review_made_by_hand_stays() {
    let mut app = app_with_session();
    app.research_reviews.push(PendingReview {
        name: "suvs".to_string(),
        topic: "small cars".to_string(),
        plan: comparison(&["Puma"]),
        deadline: Some(Instant::now() + REVIEW_TIME),
        session_id: app.session.session_id.clone(),
    });
    wake(&mut app).await;
    app.research_review_edited("suvs");
    assert_eq!(waiting(&app), ["suvs"]);
    assert_eq!(app.research_reviews[0].deadline, None);
}

// -- Real runs --------------------------------------------------------------

/// Answers every request with what a tracker is to watch.
struct SetupModel;

#[async_trait::async_trait]
impl LlmClient for SetupModel {
    async fn chat(
        &self,
        _request: ChatRequest,
    ) -> anyhow::Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        let text = r#"{"item_kind": "model release", "details": [{"name": "Price", "look_for": "the price"}]}"#;
        let events = vec![
            StreamEvent::TextDelta {
                text: text.to_string(),
            },
            StreamEvent::Finish {
                reason: LlmFinishReason::Stop,
            },
        ];
        Ok(Box::pin(futures::stream::iter(events)))
    }
}

#[async_trait::async_trait]
impl Provider for SetupModel {
    fn id(&self) -> &'static str {
        "ollama"
    }

    fn name(&self) -> &'static str {
        "Scripted"
    }

    fn default_models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo {
            id: "qwen3:latest".to_string(),
            provider_id: "ollama".to_string(),
            name: "Qwen3".to_string(),
            cost: Cost {
                input: 0.0,
                output: 0.0,
            },
            capabilities: Capabilities {
                reasoning: false,
                streaming: true,
                vision: false,
                tool_use: true,
                thinking_levels: vec![ThinkingLevel::Off],
            },
            context_window: 128_000,
            max_output: Some(8_192),
            request_multiplier: None,
            thinking_config: Some(ThinkingConfig::new(ThinkingLevel::Off)),
            max_context_window: None,
        }]
    }

    fn as_any_static(&self) -> &(dyn std::any::Any + 'static) {
        self
    }

    async fn create_client(
        &self,
        _api_key: &str,
        _base_url: Option<&str>,
        _options: &std::collections::HashMap<String, serde_json::Value>,
    ) -> anyhow::Result<Box<dyn LlmClient>> {
        Ok(Box::new(Self))
    }
}

/// A web tool that never reaches the web.
struct Offline(&'static str);

#[async_trait::async_trait]
impl Tool for Offline {
    fn name(&self) -> &str {
        self.0
    }

    fn description(&self) -> &'static str {
        "offline"
    }

    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object"})
    }

    fn permission_category(&self) -> &'static str {
        "web"
    }

    async fn execute(&self, _: serde_json::Value, _: &ToolContext) -> anyhow::Result<ToolOutput> {
        anyhow::bail!("offline")
    }
}

/// An app in `dir` whose runs have a scripted model and no web.
fn offline_app(dir: &Path) -> App {
    let mut app = support::make_app_with_provider(Box::new(SetupModel));
    app.session.session_id = Some("s1".to_string());
    app.cwd_path = dir.to_path_buf();
    app.cwd = dir.display().to_string();
    app.session.agent_info.model = Some(codemason_agent::agent::ModelRef {
        provider_id: "ollama".to_string(),
        model_id: "qwen3:latest".to_string(),
    });
    let registry = ToolRegistry::new();
    registry.register(Arc::new(Offline("websearch")));
    registry.register(Arc::new(Offline("webfetch")));
    let processor = Arc::get_mut(&mut app.session_processor).expect("the only owner");
    processor.tool_registry = Arc::new(registry);
    app
}

/// Handle the app's events until `done` holds.
async fn pump(
    app: &mut App,
    events: &mut tokio::sync::broadcast::Receiver<Event>,
    done: impl Fn(&App) -> bool,
) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while !done(app) {
        let event = tokio::time::timeout_at(deadline, events.recv()).await;
        app.handle_event(event.expect("in time").expect("an event"))
            .await;
    }
}

/// An app with a tracker run that waits for its check.
async fn waiting_run(dir: &Path) -> (App, tokio::sync::broadcast::Receiver<Event>) {
    let mut app = offline_app(dir);
    let mut events = app.event_bus.subscribe();
    app.execute_slash_command("/research create models \"AI models\" --type track")
        .await;
    pump(&mut app, &mut events, |app| {
        !app.research_reviews.is_empty() || !app.research_progress[0].is_running()
    })
    .await;
    assert_eq!(waiting(&app), ["models"], "{:?}", app.research_progress[0]);
    (app, events)
}

/// The run's card ended as stopped, and says nothing of a failure.
fn assert_stopped(app: &App) {
    let run = &app.research_progress[0];
    assert!(!run.is_running());
    let last = run.steps.last().expect("a step");
    assert_eq!(
        (last.phase, last.status),
        (SessionPhase::Finalize.as_str(), StepStatus::Skipped),
        "{:?}",
        run.steps
    );
    assert!(run.steps.iter().all(|s| s.status != StepStatus::Error));
    assert_eq!(waiting(app), [""; 0]);
}

#[tokio::test]
async fn test_cancelling_the_review_ends_the_run_as_stopped() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let (mut app, mut events) = waiting_run(dir.path()).await;
    let recipe = app.research_progress[0].recipe.as_ref().expect("stages");
    assert_eq!(recipe.step().map(|(step, ..)| step), Some(2), "{recipe:?}");
    app.research_review_decide("models", ReviewDecision::Cancel)
        .expect("the run is stopped");
    assert_eq!(waiting(&app), [""; 0]);
    pump(&mut app, &mut events, |app| {
        !app.research_progress[0].is_running()
    })
    .await;
    assert_stopped(&app);
}

#[tokio::test]
async fn test_stopping_the_run_closes_its_review() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let (mut app, mut events) = waiting_run(dir.path()).await;
    // The card's Stop.
    assert!(app.request_research_cancel("models"));
    assert_eq!(waiting(&app), [""; 0], "at once");
    pump(&mut app, &mut events, |app| {
        !app.research_progress[0].is_running()
    })
    .await;
    assert_stopped(&app);
}

/// Stopped by a path that does not know of reviews.
#[tokio::test]
async fn test_a_run_cancelled_elsewhere_closes_its_review() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let (mut app, mut events) = waiting_run(dir.path()).await;
    assert!(app.cancel_research_run("models"));
    pump(&mut app, &mut events, |app| {
        !app.research_progress[0].is_running() && app.research_reviews.is_empty()
    })
    .await;
    assert_stopped(&app);
}

#[tokio::test]
async fn test_no_review_runs_do_not_wait() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = offline_app(dir.path());
    let mut events = app.event_bus.subscribe();
    app.execute_slash_command("/research create models \"AI models\" --type track --no-review")
        .await;
    pump(&mut app, &mut events, |app| {
        assert_eq!(waiting(app), [""; 0]);
        !app.research_progress[0].is_running()
    })
    .await;
    assert!(dir.path().join("research/models/plan.json").is_file());
}

/// Nobody watches a scheduled run: it agrees its plan by itself.
#[tokio::test]
async fn test_scheduled_runs_never_wait_for_a_review() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = offline_app(dir.path());
    let item = dir.path().join("research/models");
    std::fs::create_dir_all(&item).expect("item dir");
    let report = "---\nname: models\ntitle: \"AI models\"\ntopic: \"AI models\"\ntype: track\n\
         status: draft\ncreated: 2026-12-01T09:00:00Z\nmodified: 2026-12-01T09:00:00Z\n\
         invocation: \"/research create models models --type track\"\n---\n\n# AI models\n";
    std::fs::write(item.join("RESEARCH-2026-12-01.md"), report).expect("report");
    let deps = ScheduleDeps::from_processor(&app.session_processor, dir.path());
    let mut events = app.event_bus.subscribe();
    let run = run_scheduled_update(&deps, dir.path(), "models", false);
    let ended = tokio::time::timeout(Duration::from_secs(60), run).await;
    let result = ended.expect("it does not wait");
    // It came past the point where a run of the app waits.
    assert!(item.join("plan.json").is_file(), "{result:?}");
    while let Ok(event) = events.try_recv() {
        if let Event::AgentNotice { message, .. } = &event {
            assert_ne!(message, RESEARCH_REVIEW_NOTICE);
        }
        app.handle_event(event).await;
    }
    assert_eq!(waiting(&app), [""; 0]);
}
