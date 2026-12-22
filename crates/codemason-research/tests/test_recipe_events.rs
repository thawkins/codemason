//! Progress events of a research run: which stage each session event moves a
//! Report run to, and the stages a whole run reports.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use codemason_research::analysis::{AnalysisResult, SourceBody};
use codemason_research::recipe::events::{RecipeEvent, StageState};
use codemason_research::recipe::report::{REPORT_STAGES, report_stage_events};
use codemason_research::session::{SessionPhase, SynthesisEvent, SynthesizeOutcome};
use codemason_research::{
    AnalysisEngine, InputConfig, LocalConfig, NoopAnalysisEngine, PlanDecision, PlanGate,
    PlanProposal, ResearchError, ResearchManager, ResearchMode, ResearchSession, RunCancel,
    SessionConfig, SessionEvent, SessionObserver, Tier, WebConfig, WebFetchTool, WebFetchedPage,
    WebGatherer, WebSearchHit, WebSearchTool, render_session_event_human, session_event_json,
};

const PLAN: usize = 0;
const SEARCH: usize = 1;
const ANALYSE: usize = 2;
const WRITE: usize = 3;
const CHECK: usize = 4;

struct Search;

#[async_trait]
impl WebSearchTool for Search {
    async fn search(&self, query: &str, _max: usize) -> anyhow::Result<Vec<WebSearchHit>> {
        Ok((0..3)
            .map(|i| WebSearchHit {
                url: format!("https://example.com/{}/{i}", query.len()),
                title: format!("{query} guide {i}"),
                snippet: format!("{query}: details."),
                matched_query: query.into(),
                search_tool: String::new(),
                search_engine: String::new(),
                author: None,
            })
            .collect())
    }
}

struct Fetch;

#[async_trait]
impl WebFetchTool for Fetch {
    async fn fetch(&self, url: &str) -> anyhow::Result<WebFetchedPage> {
        Ok(WebFetchedPage {
            published_at: None,
            url: url.into(),
            title: "Rust async runtime guide".into(),
            body: Arc::from("Rust async runtimes schedule tasks cooperatively. ".repeat(20)),
            content_type: None,
            page_type: None,
            language: None,
            author: None,
        })
    }

    async fn fetch_with_limit(&self, url: &str, _max: usize) -> anyhow::Result<WebFetchedPage> {
        self.fetch(url).await
    }
}

/// An engine that answers, so the run writes its report with a model.
struct Answering;

#[async_trait]
impl AnalysisEngine for Answering {
    async fn analyze(&self, _: &str, _: &[SourceBody]) -> anyhow::Result<AnalysisResult> {
        Ok(AnalysisResult {
            summary: "Runtimes schedule tasks. [#1]".into(),
            findings: vec!["Tasks are scheduled cooperatively. [#1]".into()],
            ..AnalysisResult::default()
        })
    }

    fn with_brief(&self, _brief: Option<String>) -> Arc<dyn AnalysisEngine> {
        Arc::new(Self)
    }
}

/// Records every event; cancels the run when `cancel_on` matches one.
#[derive(Default)]
struct Recorder {
    events: Mutex<Vec<SessionEvent>>,
    cancel_on: Option<(SessionPhase, RunCancel)>,
}

impl SessionObserver for Recorder {
    fn on_event(&self, event: SessionEvent) {
        if let (Some((wanted, cancel)), SessionEvent::Phase { phase }) = (&self.cancel_on, &event)
            && phase == wanted
        {
            cancel.cancel();
        }
        self.events.lock().unwrap().push(event);
    }
}

impl Recorder {
    /// Every stage change, in order, as `(stage, state)`.
    fn stages(&self) -> Vec<(usize, StageState)> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                SessionEvent::Recipe(RecipeEvent::Stage { index, state, .. }) => {
                    Some((*index, *state))
                }
                _ => None,
            })
            .collect()
    }

    /// The last state reported for each stage; `Waiting` when none was.
    fn last_states(&self) -> Vec<StageState> {
        let mut last = vec![StageState::Waiting; REPORT_STAGES.len()];
        for (index, state) in self.stages() {
            last[index] = state;
        }
        last
    }
}

fn config(tier: Tier) -> SessionConfig {
    let mut config = SessionConfig {
        input: InputConfig {
            topic: "Rust async runtimes".into(),
            ..InputConfig::default()
        },
        web: WebConfig {
            max_web_results: 3,
            ..WebConfig::default()
        },
        local: LocalConfig {
            disable_local: true,
            disable_specs: true,
            ..LocalConfig::default()
        },
        clarify: false,
        ..SessionConfig::default()
    };
    config.engine.tier = tier;
    config
}

fn session(root: &std::path::Path, engine: Arc<dyn AnalysisEngine>) -> ResearchSession {
    ResearchSession::new(
        ResearchManager::new(root.join("research")),
        Some(WebGatherer::new(Arc::new(Search), Arc::new(Fetch))),
        None,
        engine,
    )
}

async fn recorded(config: &SessionConfig, engine: Arc<dyn AnalysisEngine>) -> Arc<Recorder> {
    let tmp = crate::test_temp_dir().unwrap();
    let recorder = Arc::new(Recorder::default());
    session(tmp.path(), engine)
        .run("stages", "Stages", config, recorder.clone())
        .await
        .expect("run");
    recorder
}

/// Each stage once: running, then done.
fn every_stage_done() -> Vec<(usize, StageState)> {
    (0..REPORT_STAGES.len())
        .flat_map(|i| [(i, StageState::Running), (i, StageState::Done)])
        .collect()
}

#[tokio::test]
async fn test_report_run_visits_every_stage_in_order() {
    for tier in [Tier::Light, Tier::Full, Tier::Dissertation] {
        let recorder = recorded(&config(tier), Arc::new(Answering)).await;
        assert_eq!(recorder.stages(), every_stage_done(), "{tier:?}");
        let labels = recorder
            .events
            .lock()
            .unwrap()
            .iter()
            .find_map(|e| match e {
                SessionEvent::Recipe(RecipeEvent::Stages { labels }) => Some(labels.clone()),
                _ => None,
            });
        assert_eq!(labels.expect("labels"), REPORT_STAGES);
    }
}

/// The iterative engine reports critic and verifier results inside its search
/// loop; none of them may move the run past Search.
#[tokio::test]
async fn test_iterative_report_run_visits_every_stage_in_order() {
    let mut config = config(Tier::Full);
    config.analysis.iterations = Some(2);
    let recorder = recorded(&config, Arc::new(Answering)).await;
    assert_eq!(recorder.stages(), every_stage_done());
    let events = recorder.events.lock().unwrap();
    let analyse = events
        .iter()
        .position(|e| {
            matches!(
                e,
                SessionEvent::Recipe(RecipeEvent::Stage { index: ANALYSE, .. })
            )
        })
        .unwrap();
    let last_round = events
        .iter()
        .rposition(|e| matches!(e, SessionEvent::IterationCompleted { .. }))
        .expect("the run iterated");
    assert!(
        last_round < analyse,
        "searching ends before analysis starts"
    );
}

#[tokio::test]
async fn test_supervisor_report_run_visits_every_stage_in_order() {
    let mut config = config(Tier::Full);
    config.engine.mode = ResearchMode::Supervisor;
    let recorder = recorded(&config, Arc::new(Answering)).await;
    assert_eq!(recorder.stages(), every_stage_done());
}

#[tokio::test]
async fn test_report_run_without_a_model_skips_writing() {
    let recorder = recorded(&config(Tier::Light), Arc::new(NoopAnalysisEngine)).await;
    let mut expected = every_stage_done();
    expected[WRITE * 2 + 1] = (WRITE, StageState::Skipped);
    assert_eq!(recorder.stages(), expected);
}

#[tokio::test]
async fn test_cancelled_report_run_marks_the_current_stage_failed() {
    let tmp = crate::test_temp_dir().unwrap();
    let cancel = RunCancel::new();
    let recorder = Arc::new(Recorder {
        cancel_on: Some((SessionPhase::Synthesize, cancel.clone())),
        ..Recorder::default()
    });
    let outcome = session(tmp.path(), Arc::new(Hanging))
        .with_cancel(cancel)
        .run("stopped", "Stopped", &config(Tier::Light), recorder.clone())
        .await;
    assert!(matches!(outcome, Err(ResearchError::Cancelled)));
    assert_eq!(
        recorder.last_states(),
        [
            StageState::Done,
            StageState::Done,
            StageState::Done,
            StageState::Failed,
            StageState::Waiting,
        ]
    );
}

/// Never answers.
struct Hanging;

#[async_trait]
impl AnalysisEngine for Hanging {
    async fn analyze(&self, _: &str, _: &[SourceBody]) -> anyhow::Result<AnalysisResult> {
        std::future::pending().await
    }

    fn with_brief(&self, _brief: Option<String>) -> Arc<dyn AnalysisEngine> {
        Arc::new(Self)
    }
}

/// Cancels the run at its plan review.
struct Refusing;

#[async_trait]
impl PlanGate for Refusing {
    async fn review(&self, _proposal: PlanProposal) -> PlanDecision {
        PlanDecision::Cancel
    }
}

/// The plan review belongs to Plan, also when a `--from-url` page was read
/// before it to find the topic.
#[tokio::test]
async fn test_a_run_stopped_at_its_plan_review_fails_in_plan() {
    let tmp = crate::test_temp_dir().unwrap();
    let mut config = config(Tier::Light);
    config.review_plan = true;
    config.input.from_urls = vec!["https://example.com/seed".into()];
    let recorder = Arc::new(Recorder::default());
    let outcome = session(tmp.path(), Arc::new(Answering))
        .with_plan_gate(Arc::new(Refusing))
        .run("refused", "Refused", &config, recorder.clone())
        .await;
    assert!(matches!(outcome, Err(ResearchError::Cancelled)));
    assert_eq!(
        recorder.stages(),
        [(PLAN, StageState::Running), (PLAN, StageState::Failed)]
    );
}

#[test]
fn test_resumed_gathering_skips_plan_and_search() {
    let events = report_stage_events(&SessionEvent::RunStep {
        step: "gather".into(),
        status: "resumed".into(),
        detail: None,
    });
    let states: Vec<_> = events
        .iter()
        .map(|e| match e {
            RecipeEvent::Stage { index, state, .. } => (*index, *state),
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert_eq!(
        states,
        [(PLAN, StageState::Skipped), (SEARCH, StageState::Skipped)]
    );
}

#[test]
fn test_report_stage_of_single_events() {
    let stage = |event: SessionEvent| {
        report_stage_events(&event)
            .into_iter()
            .find_map(|e| match e {
                RecipeEvent::Stage { index, state, .. } => Some((index, state)),
                _ => None,
            })
    };
    let step = |step: &str, status: &str| SessionEvent::RunStep {
        step: step.into(),
        status: status.into(),
        detail: None,
    };
    let running = |index| Some((index, StageState::Running));
    assert_eq!(stage(step("decompose", "in_progress")), running(PLAN));
    assert_eq!(stage(step("gap_fetch", "in_progress")), running(SEARCH));
    assert_eq!(
        stage(step("loci_analysis", "in_progress")),
        running(ANALYSE)
    );
    assert_eq!(stage(step("critics", "in_progress")), running(WRITE));
    assert_eq!(stage(step("cite_check", "in_progress")), running(CHECK));
    // A skipped step is not a skipped stage, and a step the pipeline does not
    // list says nothing.
    assert_eq!(stage(step("gap_fetch", "skipped")), None);
    assert_eq!(stage(step("web_deadline", "in_progress")), None);
    // The iterative engine sends this from inside its search loop.
    assert_eq!(
        stage(SessionEvent::Synthesis(SynthesisEvent::SynthesizeResult {
            outcome: SynthesizeOutcome::FallbackError,
            detail: None,
        })),
        None
    );
    assert_eq!(
        stage(SessionEvent::Done {
            total_sources: 1,
            pdf_count: 0,
            youtube_count: 0,
            excluded_count: 0,
        }),
        Some((CHECK, StageState::Done))
    );
}

#[test]
fn test_recipe_event_json_line() {
    let event = RecipeEvent::Row {
        id: "ford-puma".into(),
        label: "Ford Puma".into(),
        state: StageState::Running,
        note: "reading".into(),
        pages: 6,
        done: 5,
        total: 8,
    };
    let line = session_event_json(&SessionEvent::Recipe(event.clone()));
    let json: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(json["kind"], "recipe");
    assert_eq!(
        json["payload"],
        serde_json::json!({
            "event": "row", "id": "ford-puma", "label": "Ford Puma", "state": "running",
            "note": "reading", "pages": 6, "done": 5, "total": 8,
        })
    );
    let back: RecipeEvent = serde_json::from_value(json["payload"].clone()).unwrap();
    assert_eq!(back, event);
}

#[test]
fn test_recipe_event_human_lines() {
    let line = |event| render_session_event_human(&SessionEvent::Recipe(event));
    assert_eq!(
        line(RecipeEvent::Result {
            headline: "Best: Ford Puma, 8.1 of 10".into(),
            open: None,
        }),
        Some("research: Best: Ford Puma, 8.1 of 10".to_string())
    );
    assert_eq!(
        line(RecipeEvent::Now {
            text: "scoring Boot space".into(),
            waiting: true,
        }),
        Some("research: scoring Boot space".to_string())
    );
    assert_eq!(
        line(RecipeEvent::Now {
            text: String::new(),
            waiting: false,
        }),
        None
    );
    // A Report run's phases already print a line each.
    assert_eq!(
        line(RecipeEvent::Stage {
            index: 0,
            state: StageState::Running,
            done: 0,
            total: 0,
            note: String::new(),
        }),
        None
    );
}
