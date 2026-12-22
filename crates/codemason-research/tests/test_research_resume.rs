//! R-21: a run stopped after gathering continues from its checkpoint.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use codemason_research::{
    InputConfig, LocalConfig, NoopAnalysisEngine, NoopObserver, ResearchError, ResearchManager,
    ResearchSession, RunCancel, SessionConfig, SessionEvent, SessionObserver, WebConfig,
    WebFetchTool, WebFetchedPage, WebGatherer, WebSearchHit, WebSearchTool,
};

struct OneHitSearch;

#[async_trait]
impl WebSearchTool for OneHitSearch {
    async fn search(&self, _query: &str, _max: usize) -> anyhow::Result<Vec<WebSearchHit>> {
        Ok(vec![WebSearchHit {
            url: "https://example.com/async".into(),
            title: "Rust Async Guide".into(),
            snippet: "async/await idioms".into(),
            matched_query: "Rust async".into(),
            search_tool: String::new(),
            search_engine: String::new(),
            author: None,
        }])
    }
}

/// Counts every fetch.
#[derive(Default)]
struct CountingFetch {
    fetches: AtomicUsize,
}

#[async_trait]
impl WebFetchTool for CountingFetch {
    async fn fetch(&self, url: &str) -> anyhow::Result<WebFetchedPage> {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        Ok(WebFetchedPage {
            published_at: None,
            url: url.into(),
            title: "Rust Async Guide".into(),
            body: Arc::from("Use async/await for concurrent Rust. ".repeat(10)),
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

/// Cancels the run once analysis starts, i.e. after the gather finished.
struct CancelAtAnalysis(RunCancel);

impl SessionObserver for CancelAtAnalysis {
    fn on_event(&self, event: SessionEvent) {
        if matches!(event, SessionEvent::Analysis(_)) {
            self.0.cancel();
        }
    }
}

fn config(resume: bool) -> SessionConfig {
    SessionConfig {
        input: InputConfig {
            topic: "Rust async".into(),
            ..InputConfig::default()
        },
        web: WebConfig {
            max_web_results: 1,
            ..WebConfig::default()
        },
        local: LocalConfig {
            disable_local: true,
            disable_specs: true,
            ..LocalConfig::default()
        },
        clarify: false,
        resume,
        ..SessionConfig::default()
    }
}

#[tokio::test]
async fn test_research_resume_continues_after_gather_without_fetching() {
    let tmp = crate::test_temp_dir().unwrap();
    let root = tmp.path().join("research");
    tokio::fs::create_dir_all(&root).await.unwrap();
    let fetch = Arc::new(CountingFetch::default());
    let session = |cancel: RunCancel| {
        ResearchSession::new(
            ResearchManager::new(&root),
            Some(WebGatherer::new(Arc::new(OneHitSearch), fetch.clone())),
            None,
            Arc::new(NoopAnalysisEngine),
        )
        .with_cancel(cancel)
    };

    // The first run gathers, then is stopped once analysis begins.
    let cancel = RunCancel::new();
    let stopped = session(cancel.clone())
        .run(
            "resumed",
            "Resumed",
            &config(false),
            Arc::new(CancelAtAnalysis(cancel)),
        )
        .await;
    assert!(
        matches!(stopped, Err(ResearchError::Cancelled)),
        "{stopped:?}"
    );
    let gathered = fetch.fetches.load(Ordering::SeqCst);
    assert!(gathered > 0, "the first run fetched");
    let checkpoint = root.join("resumed").join("checkpoint.json");
    assert!(checkpoint.exists(), "the gather left a checkpoint");

    // `continue` on an item a run created (no state.json) picks up there.
    let manager = ResearchManager::new(&root);
    let state = manager.continue_item("resumed", None).await.unwrap();
    let mut resumed = config(true);
    resumed.input.topic = state.plan.topic;
    let outcome = session(RunCancel::new())
        .run("resumed", "Resumed", &resumed, Arc::new(NoopObserver))
        .await
        .unwrap();

    assert_eq!(
        fetch.fetches.load(Ordering::SeqCst),
        gathered,
        "the continued run fetched nothing new"
    );
    assert!(
        !outcome.sources.is_empty(),
        "the checkpoint's sources were used"
    );
    let report = std::fs::read_dir(root.join("resumed"))
        .unwrap()
        .filter_map(Result::ok)
        .any(|e| e.file_name().to_string_lossy().starts_with("RESEARCH"));
    assert!(report, "a report was written");
    assert!(
        !checkpoint.exists(),
        "a finished run removes its checkpoint"
    );
}

/// R-21: only a same-topic checkpoint younger than the age limit resumes.
#[test]
fn test_research_resume_checkpoint_needs_same_topic_and_age() {
    use codemason_research::checkpoint::{CHECKPOINT_MAX_AGE_DAYS, GatherCheckpoint};
    let checkpoint = GatherCheckpoint::new("Rust async", Vec::new());
    let now = checkpoint.created_at;
    assert!(checkpoint.resumes("Rust async", now));
    assert!(
        !checkpoint.resumes("Rust async\n\nFollow-up: tokio?", now),
        "a follow-up changes the topic, so the run gathers again"
    );
    let later = now + chrono::Duration::days(CHECKPOINT_MAX_AGE_DAYS);
    assert!(
        !checkpoint.resumes("Rust async", later),
        "a stale checkpoint is ignored"
    );
}

/// Counts every search.
#[derive(Default)]
struct CountingSearch {
    searches: AtomicUsize,
}

#[async_trait]
impl WebSearchTool for CountingSearch {
    async fn search(&self, query: &str, max: usize) -> anyhow::Result<Vec<WebSearchHit>> {
        self.searches.fetch_add(1, Ordering::SeqCst);
        OneHitSearch.search(query, max).await
    }
}

/// Cancels the run once the supervisor's final synthesis starts, i.e. after
/// its researchers have finished.
struct CancelAtSupervisorSynthesis(RunCancel);

impl SessionObserver for CancelAtSupervisorSynthesis {
    fn on_event(&self, event: SessionEvent) {
        if matches!(
            event,
            SessionEvent::Phase {
                phase: codemason_research::SessionPhase::SupervisorSynthesize
            }
        ) {
            self.0.cancel();
        }
    }
}

/// A session over `root` whose searches and fetches are counted.
fn counted_session(
    root: &std::path::Path,
    search: &Arc<CountingSearch>,
    cancel: RunCancel,
) -> ResearchSession {
    ResearchSession::new(
        ResearchManager::new(root),
        Some(WebGatherer::new(
            search.clone(),
            Arc::new(CountingFetch::default()),
        )),
        None,
        Arc::new(NoopAnalysisEngine),
    )
    .with_cancel(cancel)
}

/// R-21 review: a supervisor run stopped during its final synthesis resumes
/// from its checkpoint without researching again.
#[tokio::test]
async fn test_research_resume_supervisor_run_skips_research() {
    let tmp = crate::test_temp_dir().unwrap();
    let root = tmp.path().join("research");
    tokio::fs::create_dir_all(&root).await.unwrap();
    let search = Arc::new(CountingSearch::default());
    let supervisor = |resume: bool| {
        let mut c = config(resume);
        c.engine.mode = codemason_research::ResearchMode::Supervisor;
        c
    };

    let cancel = RunCancel::new();
    let stopped = counted_session(&root, &search, cancel.clone())
        .run(
            "graph",
            "Graph",
            &supervisor(false),
            Arc::new(CancelAtSupervisorSynthesis(cancel)),
        )
        .await;
    assert!(
        matches!(stopped, Err(ResearchError::Cancelled)),
        "{stopped:?}"
    );
    let researched = search.searches.load(Ordering::SeqCst);
    assert!(researched > 0, "the first run's researchers searched");
    let checkpoint = root.join("graph").join("checkpoint.json");
    assert!(checkpoint.exists(), "the collect phase left a checkpoint");

    let resumed = Arc::new(SawResume::default());
    counted_session(&root, &search, RunCancel::new())
        .run("graph", "Graph", &supervisor(true), resumed.clone())
        .await
        .unwrap();
    assert_eq!(
        search.searches.load(Ordering::SeqCst),
        researched,
        "the continued run researched nothing new"
    );
    assert!(
        resumed.0.load(Ordering::SeqCst),
        "the run reported resuming from the checkpoint"
    );
    assert!(
        !checkpoint.exists(),
        "a finished run removes its checkpoint"
    );
}

/// Records whether the run reported a resumed gather.
#[derive(Default)]
struct SawResume(std::sync::atomic::AtomicBool);

impl SessionObserver for SawResume {
    fn on_event(&self, event: SessionEvent) {
        if let SessionEvent::RunStep { step, status, .. } = event
            && step == "gather"
            && status == "resumed"
        {
            self.0.store(true, Ordering::SeqCst);
        }
    }
}

/// R-21 review: a tiered run does not resume from a supervisor checkpoint,
/// whose sources it did not gather.
#[tokio::test]
async fn test_research_resume_ignores_a_checkpoint_of_another_kind() {
    use codemason_research::checkpoint::{GatherCheckpoint, write_checkpoint};
    let tmp = crate::test_temp_dir().unwrap();
    let root = tmp.path().join("research");
    tokio::fs::create_dir_all(&root).await.unwrap();
    let search = Arc::new(CountingSearch::default());
    // A first, complete run creates the item.
    counted_session(&root, &search, RunCancel::new())
        .run("kind", "Kind", &config(false), Arc::new(NoopObserver))
        .await
        .unwrap();
    let name = codemason_research::ResearchName::try_new("kind").unwrap();
    let checkpoint = GatherCheckpoint {
        outside_window: 0,
        supervisor: Some(Vec::new()),
        ..GatherCheckpoint::new("Rust async", Vec::new())
    };
    write_checkpoint(&root, &name, &checkpoint).await.unwrap();
    let before = search.searches.load(Ordering::SeqCst);

    counted_session(&root, &search, RunCancel::new())
        .run("kind", "Kind", &config(true), Arc::new(NoopObserver))
        .await
        .unwrap();
    assert!(
        search.searches.load(Ordering::SeqCst) > before,
        "the tiered run gathered its own sources"
    );
}

/// An `--age 7d` configuration.
fn aged_config(resume: bool, mode: codemason_research::ResearchMode) -> SessionConfig {
    let mut c = config(resume);
    c.web.max_age = Some(codemason_research::AgeSpan::parse("7d").unwrap());
    c.engine.mode = mode;
    c
}

/// Stop a run started on 1 December once it has gathered, drop the fields
/// `forget` names from its checkpoint, continue it on 6 December and return
/// the report.
async fn continue_five_days_later(
    mode: codemason_research::ResearchMode,
    forget: &[&str],
) -> String {
    let tmp = crate::test_temp_dir().unwrap();
    let root = tmp.path().join("research");
    tokio::fs::create_dir_all(&root).await.unwrap();
    let search = Arc::new(CountingSearch::default());
    let day = |d: u32| {
        chrono::DateTime::parse_from_rfc3339(&format!("2026-12-{d:02}T12:00:00Z"))
            .unwrap()
            .to_utc()
    };

    let cancel = RunCancel::new();
    let stop: Arc<dyn SessionObserver> = match mode {
        codemason_research::ResearchMode::Tiered => Arc::new(CancelAtAnalysis(cancel.clone())),
        codemason_research::ResearchMode::Supervisor
        | codemason_research::ResearchMode::Competitive => {
            Arc::new(CancelAtSupervisorSynthesis(cancel.clone()))
        }
    };
    let stopped = counted_session(&root, &search, cancel)
        .with_run_start(day(1))
        .run("aged", "Aged", &aged_config(false, mode), stop)
        .await;
    assert!(
        matches!(stopped, Err(ResearchError::Cancelled)),
        "{stopped:?}"
    );

    let path = root.join("aged").join("checkpoint.json");
    let mut checkpoint: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for field in forget {
        checkpoint.as_object_mut().unwrap().remove(*field);
    }
    std::fs::write(&path, checkpoint.to_string()).unwrap();

    let resumed = Arc::new(SawResume::default());
    let outcome = counted_session(&root, &search, RunCancel::new())
        .with_run_start(day(6))
        .run("aged", "Aged", &aged_config(true, mode), resumed.clone())
        .await
        .unwrap();
    assert!(resumed.0.load(Ordering::SeqCst), "the run resumed");
    outcome.document.content
}

#[tokio::test]
async fn test_research_resume_states_the_span_its_sources_were_gathered_under() {
    use codemason_research::ResearchMode::{Supervisor, Tiered};
    for mode in [Tiered, Supervisor] {
        let report = continue_five_days_later(mode, &[]).await;
        assert!(
            report.contains("Sources published from 2026-11-24 to 2026-12-01 (`--age 7d`)."),
            "{mode:?}:\n{report}"
        );
    }
}

#[tokio::test]
async fn test_research_resume_of_an_old_checkpoint_states_no_span() {
    use codemason_research::ResearchMode::{Supervisor, Tiered};
    for mode in [Tiered, Supervisor] {
        let report = continue_five_days_later(mode, &["window_now", "outside_window"]).await;
        assert!(
            !report.contains("Sources published from"),
            "{mode:?}:\n{report}"
        );
    }
}
