//! The check of a comparison's or tracker's list in the app: the clock, edits,
//! decisions, and every way a run can end while it waits.

use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use codemason_agent::event::Event;
use codemason_agent::llm::{ChatRequest, LlmClient, LlmFinishReason, StreamEvent};
use codemason_agent::provider::{ModelInfo, Provider};
use codemason_agent::scheduled::handler::{JobHandler, RESEARCH_AGENT};
use codemason_agent::scheduled::{Job, JobKind, Work};
use codemason_agent::tool::{Tool, ToolContext, ToolOutput};
use codemason_app_core::app::App;
use codemason_app_core::app::research_job::ResearchUpdates;
use codemason_app_core::app::research_review::{
    PendingReview, RESEARCH_REVIEW_NOTICE, REVIEW_TIME,
};
use codemason_app_core::app::research_schedule::{
    ResearchAlert, ScheduleDeps, run_scheduled_update,
};
use codemason_app_core::research_progress::{SessionPhase, StepStatus};
use codemason_config::{Capabilities, Cost};
use codemason_research::recipe::{Alternative, Better, Property, plan_problem};
use codemason_research::run_claim::ItemRunClaim;
use codemason_research::{
    MAX_ALTERNATIVES, RecipeGate, RecipePlan, ResearchKind, ResearchManager, ResearchStatus,
    ReviewDecision,
};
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

/// Answers what it takes to agree the list of a comparison, and every other
/// request with what a tracker is to watch.
struct SetupModel;

#[async_trait::async_trait]
impl LlmClient for SetupModel {
    async fn chat(
        &self,
        request: ChatRequest,
    ) -> anyhow::Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        let asked = format!("{request:?}");
        let text = if asked.contains("You read a request to compare options") {
            r#"{"subject": "small cars", "count": null, "limits": [], "named": [],
                "properties": [], "ranked_by": null, "open_ended": false}"#
        } else if asked.contains("You choose what options are compared on") {
            r#"[{"name": "Price", "look_for": "the price", "better": "lower", "weight": 5}]"#
        } else {
            r#"{"item_kind": "model release", "details": [{"name": "Price", "look_for": "the price"}]}"#
        };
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
    // The app shares its processor from the start, so its registry stays.
    let registry = &app.session_processor.tool_registry;
    registry.remove_all(&registry.list());
    registry.register(Arc::new(Offline("websearch")));
    registry.register(Arc::new(Offline("webfetch")));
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
async fn waiting_run(dir: &Path) -> (Box<App>, tokio::sync::broadcast::Receiver<Event>) {
    let mut app = Box::new(offline_app(dir));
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

/// The job handler runs the same update. It tells the alert's line as the
/// outcome, and publishes the alert with the folder of the job.
#[tokio::test]
async fn test_a_job_update_publishes_an_alert_of_its_folder() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let app = offline_app(&dir.path().join("elsewhere"));
    let item = dir.path().join("research/models");
    std::fs::create_dir_all(&item).expect("item dir");
    let report = "---\nname: models\ntitle: \"AI models\"\ntopic: \"AI models\"\ntype: report\n\
         status: draft\ncreated: 2026-12-01T09:00:00Z\nmodified: 2026-12-01T09:00:00Z\n\
         invocation: \"/research create models models\"\n---\n\n# AI models\n";
    std::fs::write(item.join("RESEARCH-2026-12-01.md"), report).expect("report");
    let job = Job {
        id: "research-models".to_string(),
        work: Work::Agent {
            agent: Some(RESEARCH_AGENT.to_string()),
            prompt: "/research update models --notify-always".to_string(),
        },
        directory: dir.path().to_path_buf(),
        kind: JobKind::App {
            reset_session: true,
            stateful: false,
        },
    };
    let mut events = app.event_bus.subscribe();
    let work = ResearchUpdates::new(app.session_processor.clone())
        .prepare(&job)
        .expect("free");

    let ended = tokio::time::timeout(Duration::from_secs(60), work).await;
    let line = ended
        .expect("it ends")
        .expect("it succeeds")
        .expect("a line");

    assert!(line.starts_with("Scheduled update of models: "), "{line}");
    assert!(!line.contains(" (in "), "{line}");
    let alert = std::iter::from_fn(|| events.try_recv().ok()).find_map(|event| match event {
        Event::AgentNotice { message, .. } => ResearchAlert::from_notice(&message),
        _ => None,
    });
    let alert = alert.expect("an alert");
    assert_eq!(alert.directory.as_deref(), Some(dir.path()));
}

/// A web search that never answers.
struct Silent;

#[async_trait::async_trait]
impl Tool for Silent {
    fn name(&self) -> &'static str {
        "websearch"
    }

    fn description(&self) -> &'static str {
        "never answers"
    }

    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object"})
    }

    fn permission_category(&self) -> &'static str {
        "web"
    }

    async fn execute(&self, _: serde_json::Value, _: &ToolContext) -> anyhow::Result<ToolOutput> {
        std::future::pending().await
    }
}

/// The engine drops the update of a run it has lost. The item gets its status
/// back before another run can claim it, and nothing is told about the run.
#[tokio::test]
async fn test_a_dropped_job_update_leaves_its_item_as_it_was() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let app = offline_app(&dir.path().join("elsewhere"));
    let registry = &app.session_processor.tool_registry;
    registry.register(Arc::new(Silent));
    let root = dir.path().join("research");
    std::fs::create_dir_all(root.join("models")).expect("item dir");
    let report = "---\nname: models\ntitle: \"AI models\"\ntopic: \"AI models\"\ntype: report\n\
         status: complete\ncreated: 2026-12-01T09:00:00Z\nmodified: 2026-12-01T09:00:00Z\n\
         invocation: \"/research create models models\"\n---\n\n# AI models\n";
    std::fs::write(root.join("models/RESEARCH-2026-12-01.md"), report).expect("report");
    let job = Job {
        id: "research-models".to_string(),
        work: Work::Agent {
            agent: Some(RESEARCH_AGENT.to_string()),
            prompt: "/research update models --notify-always".to_string(),
        },
        directory: dir.path().to_path_buf(),
        kind: JobKind::App {
            reset_session: true,
            stateful: false,
        },
    };
    let manager = ResearchManager::new(&root);
    let status = async || manager.show("models").await.map(|item| item.status).ok();
    let mut events = app.event_bus.subscribe();
    let mut work = ResearchUpdates::new(app.session_processor.clone())
        .prepare(&job)
        .expect("free");

    let in_progress = async {
        while status().await != Some(ResearchStatus::InProgress) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::select! {
        ended = &mut work => panic!("the update ended: {ended:?}"),
        waited = tokio::time::timeout(Duration::from_secs(30), in_progress) => {
            waited.expect("the item is in progress");
        }
    }
    drop(work);

    let claimed = async {
        loop {
            if let Some(claim) = ItemRunClaim::try_claim(&root, "models") {
                break claim;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let _claim = tokio::time::timeout(Duration::from_secs(30), claimed)
        .await
        .expect("the claim is released");
    assert_eq!(status().await, Some(ResearchStatus::Complete));
    let alert = std::iter::from_fn(|| events.try_recv().ok()).find_map(|event| match event {
        Event::AgentNotice { message, .. } => ResearchAlert::from_notice(&message),
        _ => None,
    });
    assert_eq!(alert, None);
}

/// A tracker keeps its list. The card says so where it is always visible, and not
/// only in its log.
#[tokio::test]
async fn test_a_property_for_a_tracker_is_named_on_its_card() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = offline_app(dir.path());
    let item = dir.path().join("research/models");
    std::fs::create_dir_all(&item).expect("item dir");
    let report = "---\nname: models\ntitle: \"AI models\"\ntopic: \"AI models\"\ntype: track\n\
         status: complete\ncreated: 2026-12-01T09:00:00Z\nmodified: 2026-12-01T09:00:00Z\n\
         invocation: \"/research create models models --type track\"\n---\n\n# AI models\n";
    std::fs::write(item.join("RESEARCH-2026-12-01.md"), report).expect("report");
    // It cannot be read, which ends the run.
    std::fs::write(item.join("SNAPSHOT-2026-12-01.json"), "{").expect("snapshot");
    let mut events = app.event_bus.subscribe();
    app.execute_slash_command("/research update models --type track --property size")
        .await;
    pump(&mut app, &mut events, has_ended).await;
    let recipe = app.research_progress[0].recipe.as_ref().expect("a card");
    assert_eq!(
        recipe.notes,
        ["--property is not used: the tracker keeps the list it has"]
    );
}

// -- Retry -------------------------------------------------------------------

/// The research items of `dir`, with every file of `name`.
fn files_of(dir: &Path, name: &str) -> Vec<(String, String)> {
    let files = std::fs::read_dir(dir.join("research").join(name)).expect("the item");
    let mut files: Vec<(String, String)> = files
        .flatten()
        .filter(|file| file.path().is_file())
        .map(|file| {
            let text = std::fs::read_to_string(file.path()).unwrap_or_default();
            (file.file_name().to_string_lossy().into_owned(), text)
        })
        .collect();
    files.sort();
    files
}

fn has_ended(app: &App) -> bool {
    !app.research_progress[0].is_running()
}

/// The error that the run of the only card ended with.
fn error_of(app: &App) -> String {
    let steps = &app.research_progress[0].steps;
    let last = steps.last().expect("a step");
    assert_eq!(last.status, StepStatus::Error, "{steps:?}");
    last.detail.clone()
}

/// Press Retry on the only card.
fn retry(app: &mut App) {
    let card = app.research_progress[0].clone();
    let line = card.invocation.expect("a command");
    app.research_run_from_card(&card.name, &card.topic, &line);
}

/// Take the places of the report's companion file, or free them again. A file
/// cannot be written over a folder, whoever runs the test. Midnight can pass
/// before the file is written, so the one of tomorrow is taken too.
fn block_companion(dir: &Path, blocked: bool) {
    for days in 0..2 {
        let day = chrono::Utc::now() + chrono::Duration::days(days);
        let file = format!("research/item/CORPA-{}.md", day.format("%Y-%m-%d"));
        let file = dir.join(file);
        if blocked {
            if file.is_file() {
                std::fs::remove_file(&file).expect("the first one");
            }
            std::fs::create_dir(&file).expect("the place of the file");
        } else {
            std::fs::remove_dir(&file).expect("the place of the file");
        }
    }
}

/// Handle the app's events until the report of the only card is past its first
/// stage, then let it fail to write its files.
async fn fail_the_report(
    app: &mut App,
    events: &mut tokio::sync::broadcast::Receiver<Event>,
    dir: &Path,
) {
    pump(app, events, |app| {
        let recipe = app.research_progress[0].recipe.as_ref();
        recipe.is_some_and(|recipe| recipe.step().is_some_and(|(step, ..)| step > 1))
    })
    .await;
    block_companion(dir, true);
}

/// As for the other types, but for a report that can be written the second time.
#[tokio::test]
async fn test_retry_finishes_a_report_that_could_not_be_written() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = offline_app(dir.path());
    let mut events = app.event_bus.subscribe();
    app.execute_slash_command("/research create item cars --max-queries 1")
        .await;
    fail_the_report(&mut app, &mut events, dir.path()).await;
    pump(&mut app, &mut events, has_ended).await;
    block_companion(dir.path(), false);
    let error = error_of(&app);
    assert!(!error.contains("already exists"), "{error}");
    let mine = dir.path().join("research/item/mine.txt");
    std::fs::write(&mine, "kept").expect("a file");
    retry(&mut app);
    assert!(!has_ended(&app), "{:?}", app.research_progress[0].steps);
    pump(&mut app, &mut events, has_ended).await;
    let last = app.research_progress[0].steps.last().expect("a step");
    assert_eq!(last.status, StepStatus::Done, "{last:?}");
    assert_eq!(std::fs::read_to_string(&mine).expect("it is there"), "kept");
}

/// A run that failed after it had made its item runs that item again, with the
/// options it was given, as often as it is asked to.
#[tokio::test]
async fn test_retry_runs_the_item_that_the_failed_run_made() {
    for flags in [
        "--type compare --alternative Puma --alternative Juke --property Price --no-review",
        "--type track --property Price --no-review",
    ] {
        let dir = crate::test_temp_dir().expect("temp dir");
        let mut app = offline_app(dir.path());
        let mut events = app.event_bus.subscribe();
        let line = format!("/research create item \"small cars\" {flags}");
        app.execute_slash_command(&line).await;
        pump(&mut app, &mut events, has_ended).await;
        let error = error_of(&app);
        assert!(!error.contains("already exists"), "{flags}: {error}");
        let folder = dir.path().join("research/item");
        std::fs::write(folder.join("mine.txt"), "kept").expect("a file");
        let before = files_of(dir.path(), "item");
        for _ in 0..2 {
            retry(&mut app);
            assert_eq!(app.research_progress.len(), 1);
            let card = &app.research_progress[0];
            assert!(card.is_running(), "{flags}: {:?}", card.steps);
            assert_eq!(card.invocation.as_deref(), Some(line.as_str()));
            pump(&mut app, &mut events, has_ended).await;
            assert_eq!(error_of(&app), error, "{flags}: it fails as before");
        }
        let after = files_of(dir.path(), "item");
        for (name, _) in &before {
            assert!(after.iter().any(|(kept, _)| kept == name), "{name}");
        }
        assert!(after.contains(&("mine.txt".to_string(), "kept".to_string())));
        if flags.contains("compare") {
            // The list of the first run, agreed already.
            let recipe = app.research_progress[0].recipe.as_ref().expect("stages");
            assert_eq!(recipe.stages[0].note, "the saved list is used");
        }
    }
}

/// Retry that is refused, because a turn is running, can be pressed again.
#[tokio::test]
async fn test_retry_still_works_after_it_was_refused() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = offline_app(dir.path());
    let mut events = app.event_bus.subscribe();
    app.execute_slash_command("/research create item cars --type track --no-review")
        .await;
    pump(&mut app, &mut events, has_ended).await;
    app.session.is_processing = true;
    retry(&mut app);
    assert!(has_ended(&app));
    assert!(error_of(&app).contains("nothing was started"));
    app.session.is_processing = false;
    retry(&mut app);
    assert!(!has_ended(&app), "{:?}", app.research_progress[0].steps);
}

/// A card that was refused because the name was taken made no item, so Retry is
/// refused too and the item that has the name stays as it is.
#[tokio::test]
async fn test_retry_never_runs_an_item_the_card_did_not_make() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let item = dir.path().join("research/item");
    std::fs::create_dir_all(&item).expect("item dir");
    let report = "---\nname: item\ntitle: \"Mine\"\ntopic: \"mine\"\nstatus: complete\n\
         created: 2026-12-01T09:00:00Z\nmodified: 2026-12-01T09:00:00Z\n---\n\n# Mine\n";
    std::fs::write(item.join("RESEARCH-2026-12-01.md"), report).expect("report");
    let before = files_of(dir.path(), "item");
    let mut app = offline_app(dir.path());
    app.execute_slash_command("/research create item cars --type track --no-review")
        .await;
    for _ in 0..3 {
        assert!(has_ended(&app));
        assert!(
            error_of(&app).contains("already exists"),
            "{}",
            error_of(&app)
        );
        retry(&mut app);
    }
    assert_eq!(files_of(dir.path(), "item"), before);
}

/// The item that the card made was deleted and its name taken since.
#[tokio::test]
async fn test_retry_leaves_a_new_item_of_the_same_name_alone() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = offline_app(dir.path());
    let mut events = app.event_bus.subscribe();
    app.execute_slash_command("/research create item cars --type track --no-review")
        .await;
    pump(&mut app, &mut events, has_ended).await;
    let item = dir.path().join("research/item");
    std::fs::remove_dir_all(&item).expect("deleted");
    std::fs::create_dir_all(&item).expect("item dir");
    let report = "---\nname: item\ntitle: \"Mine\"\ntopic: \"mine\"\nstatus: complete\n\
         created: 2026-12-01T09:00:00Z\nmodified: 2026-12-01T09:00:00Z\n---\n\n# Mine\n";
    std::fs::write(item.join("RESEARCH-2026-12-01.md"), report).expect("report");
    let before = files_of(dir.path(), "item");
    for _ in 0..2 {
        retry(&mut app);
        pump(&mut app, &mut events, has_ended).await;
        assert!(
            error_of(&app).contains("already exists"),
            "{}",
            error_of(&app)
        );
    }
    assert_eq!(files_of(dir.path(), "item"), before);
}

// -- A question --------------------------------------------------------------

/// Handle the app's events until the run of the only card has ended, and say
/// whether the card asked for an answer at any time.
async fn asked_before_the_end(
    app: &mut App,
    events: &mut tokio::sync::broadcast::Receiver<Event>,
) -> bool {
    let asked = AtomicBool::new(false);
    pump(app, events, |app| {
        asked.fetch_or(
            app.research_progress[0].waits_for_answer(),
            Ordering::Relaxed,
        );
        has_ended(app)
    })
    .await;
    asked.into_inner()
}

/// A run that is stopped or fails ends its stages a while before it ends.
#[tokio::test]
async fn test_a_run_that_ends_early_never_asks_for_an_answer() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let (mut app, mut events) = waiting_run(dir.path()).await;
    app.research_review_decide("models", ReviewDecision::Cancel)
        .expect("it waits");
    assert!(!asked_before_the_end(&mut app, &mut events).await);

    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = offline_app(dir.path());
    let mut events = app.event_bus.subscribe();
    let line = "/research create item cars --type compare --alternative Puma --alternative Juke \
                --property Price --no-review";
    app.execute_slash_command(line).await;
    assert!(!asked_before_the_end(&mut app, &mut events).await);
    error_of(&app);

    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = offline_app(dir.path());
    let mut events = app.event_bus.subscribe();
    app.execute_slash_command("/research create item cars --max-queries 1")
        .await;
    fail_the_report(&mut app, &mut events, dir.path()).await;
    assert!(!asked_before_the_end(&mut app, &mut events).await);
    error_of(&app);
}

#[tokio::test]
async fn test_a_question_shows_until_it_is_answered() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let mut app = offline_app(dir.path());
    let mut events = app.event_bus.subscribe();
    app.execute_slash_command("/research create vague rust --clarify")
        .await;
    pump(&mut app, &mut events, |app| {
        !app.session.questions.is_empty()
    })
    .await;
    assert!(app.research_progress[0].waits_for_answer());
    let request = app.session.questions[0].request.id.clone();
    app.note_question_shown(&request);
    app.advance_permission_clock_for_tests(codemason_app_core::app::QUESTION_ANSWER_DELAY);
    assert!(app.answer_question(&request, "async runtimes".to_string()));
    pump(&mut app, &mut events, |app| {
        !app.research_progress[0].waits_for_answer()
    })
    .await;
    let run = &app.research_progress[0];
    assert!(run.is_running(), "{:?}", run.steps);
}
