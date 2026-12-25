//! Progress events of a research run: which stage each session event moves a
//! Report run to, and the stages a whole run reports.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use codemason_research::analysis::{AnalysisResult, SourceBody};
use codemason_research::recipe::events::{RecipeEvent, StageState};
use codemason_research::recipe::report::{REPORT_STAGES, report_stage_events, summary_line};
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
    assert_eq!(
        line(RecipeEvent::Note {
            text: "the first 12 were used".into(),
        }),
        Some("research: the first 12 were used".to_string())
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

// --- the line of a finished report ------------------------------------------

#[test]
fn test_the_finished_line_of_a_report() {
    // (findings, sources, line)
    let rows = [
        (20, 145, "20 findings from 145 sources"),
        (1, 1, "1 finding from 1 source"),
        (3, 0, "3 findings from 0 sources"),
        (0, 145, "Report from 145 sources"),
        (0, 1, "Report from 1 source"),
    ];
    for (findings, sources, line) in rows {
        assert_eq!(summary_line(findings, sources), line);
    }
}

/// The number is that of the findings in the report file, and the event comes
/// after the end of the run, in both ways a report is made.
#[tokio::test]
async fn test_a_finished_report_says_how_many_findings_it_has() {
    for mode in [ResearchMode::default(), ResearchMode::Supervisor] {
        let tmp = crate::test_temp_dir().unwrap();
        let mut config = config(Tier::Light);
        config.engine.mode = mode;
        let recorder = Arc::new(Recorder::default());
        let outcome = session(tmp.path(), Arc::new(Answering))
            .run("counted", "Counted", &config, recorder.clone())
            .await
            .expect("run");
        let files = std::fs::read_dir(tmp.path().join("research/counted")).unwrap();
        let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
        let file = names.into_iter().find(|name| name.starts_with("RESEARCH-"));
        let text = &outcome.document.content;
        let findings = text.matches("Source support").count();
        assert!(findings > 0, "{text}");
        let events = recorder.events.lock().unwrap();
        let end = |event: &SessionEvent| matches!(event, SessionEvent::Done { .. });
        let end = events.iter().position(end).expect("the end");
        let Some(SessionEvent::Recipe(RecipeEvent::Result { headline, open })) = events
            .iter()
            .skip(end)
            .rfind(|event| matches!(event, SessionEvent::Recipe(_)))
        else {
            panic!("{mode:?}: {:?}", events.last());
        };
        assert_eq!(*headline, summary_line(findings, outcome.sources.len()));
        assert!(file.is_some());
        assert_eq!(*open, file);
        assert_eq!(outcome.headline, None, "the console has its own line");
    }
}

// --- what a quiet report waits for -------------------------------------------

/// Whether the run waits for the model at the end of each `Now` event.
fn waits(recorder: &Recorder) -> Vec<bool> {
    let events = recorder.events.lock().unwrap();
    let now = events.iter().filter_map(|event| match event {
        SessionEvent::Recipe(RecipeEvent::Now { waiting, .. }) => Some(*waiting),
        _ => None,
    });
    now.collect()
}

#[tokio::test]
async fn test_a_report_says_that_it_waits_for_the_model() {
    let recorder = recorded(&config(Tier::Light), Arc::new(Answering)).await;
    assert_eq!(waits(&recorder), [true, false]);
    let events = recorder.events.lock().unwrap().clone();
    let at = |wanted: &dyn Fn(&SessionEvent) -> bool| events.iter().position(wanted).unwrap();
    let asked = at(&|event| {
        matches!(event, SessionEvent::Recipe(RecipeEvent::Now { text, waiting: true })
            if text == "writing the report")
    });
    let answered = at(&|event| {
        matches!(
            event,
            SessionEvent::Synthesis(SynthesisEvent::SynthesizeResult { .. })
        )
    });
    assert!(asked < answered);
    let recorder = recorded(&config(Tier::Light), Arc::new(NoopAnalysisEngine)).await;
    assert_eq!(waits(&recorder), [false; 0], "no model is asked");
}

// --- a question --------------------------------------------------------------

/// Only a run that asks says so, once and after its last stage.
#[tokio::test]
async fn test_only_a_run_that_asks_has_a_question() {
    let is_question =
        |event: &SessionEvent| matches!(event, SessionEvent::Recipe(RecipeEvent::Question));
    let tmp = crate::test_temp_dir().unwrap();
    let mut asking = config(Tier::Light);
    asking.input.topic = "rust".into();
    asking.clarify = true;
    let recorder = Arc::new(Recorder::default());
    let outcome = session(tmp.path(), Arc::new(Answering))
        .run("asks", "Asks", &asking, recorder.clone())
        .await;
    assert!(matches!(
        outcome,
        Err(ResearchError::NeedsClarification { .. })
    ));
    let events = recorder.events.lock().unwrap().clone();
    assert_eq!(events.iter().filter(|event| is_question(event)).count(), 1);
    assert!(
        events.last().is_some_and(is_question),
        "{:?}",
        events.last()
    );

    // A cancelled run, and one that fails.
    let cancel = RunCancel::new();
    let cancelled = Arc::new(Recorder {
        cancel_on: Some((SessionPhase::Synthesize, cancel.clone())),
        ..Recorder::default()
    });
    session(tmp.path(), Arc::new(Hanging))
        .with_cancel(cancel)
        .run(
            "stopped",
            "Stopped",
            &config(Tier::Light),
            cancelled.clone(),
        )
        .await
        .expect_err("it is cancelled");
    let mut missing = config(Tier::Light);
    missing.input.from_files = vec!["no-such-file.txt".into()];
    let failed = Arc::new(Recorder::default());
    session(tmp.path(), Arc::new(Answering))
        .run("fails", "Fails", &missing, failed.clone())
        .await
        .expect_err("the file is missing");
    for recorder in [cancelled, failed] {
        assert!(recorder.last_states().contains(&StageState::Failed));
        assert!(!recorder.events.lock().unwrap().iter().any(is_question));
    }
}
