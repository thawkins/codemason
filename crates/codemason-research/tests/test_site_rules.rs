//! Pages that a site's robots.txt or agents.txt closes: what a run does with
//! them, over a stub web that refuses the addresses it is told to.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, TimeZone, Utc};
use codemason_research::open_access::{self, OpenAccessClient};
use codemason_research::web_gatherer::GatherObserver;
use codemason_research::{
    AskModel, FetchFailure, FetchFailureKind, GatherEvent, InputConfig, LocalConfig,
    NoopAnalysisEngine, PageMemo, PageRequest, RecipeEvent, RefusalKind, RefusedPage,
    ResearchError, ResearchManager, ResearchRunRequest, ResearchSession, ResearchStatus, RunCancel,
    RunOutcome, SessionConfig, SessionEvent, SessionObserver, WebConfig, WebFetchTool,
    WebFetchedPage, WebGatherer, WebSearchHit, WebSearchTool, build_session_config,
};
use codemason_tools_extended::masterfetch::site_rules::{RuleReader, RuleText, SiteRules};
use serde_json::json;
use tokio::sync::Notify;

const ROBOTS: &str = "not allowed by the site's robots.txt";
const UNREADABLE: &str = "the site's agents.txt could not be read";

// --- the stub web ----------------------------------------------------------

/// Finds every page of `pages` with every search, and refuses those in `closed`.
#[derive(Default)]
struct Web {
    /// The address and the first lines of each page that a search finds.
    pages: Vec<(String, &'static str)>,
    closed: Vec<&'static str>,
    /// The pages of sites whose rules cannot be read.
    unreadable: Vec<&'static str>,
    /// What a page whose address holds the text waits for its site.
    waits: Option<(&'static str, Duration)>,
    /// What every page takes.
    slow: Duration,
    /// The rules that every page waits for.
    rules: Option<Arc<SiteRules>>,
    /// Told of the second page asked for.
    second: Arc<Notify>,
    /// What the fetch tool notes about the run.
    note: Option<&'static str>,
    /// Each page asked for, and whether the user named it.
    fetched: Mutex<Vec<(String, bool)>>,
}

impl Web {
    fn new(pages: &[&str]) -> Self {
        Self {
            pages: pages.iter().map(|page| (page.to_string(), "")).collect(),
            ..Self::default()
        }
    }

    fn closing(mut self, closed: &[&'static str]) -> Self {
        self.closed = closed.to_vec();
        self
    }

    fn fetches(&self) -> Vec<(String, bool)> {
        self.fetched.lock().unwrap().clone()
    }

    fn gatherer(self: &Arc<Self>) -> WebGatherer {
        WebGatherer::new(self.clone(), self.clone()).with_keep_low_relevance(true)
    }
}

#[async_trait]
impl WebSearchTool for Web {
    async fn search(&self, query: &str, max: usize) -> anyhow::Result<Vec<WebSearchHit>> {
        let hits = self.pages.iter().take(max).map(|(url, _)| WebSearchHit {
            url: url.clone(),
            title: query.into(),
            snippet: query.into(),
            matched_query: query.into(),
            search_tool: String::new(),
            search_engine: String::new(),
            author: None,
        });
        Ok(hits.collect())
    }
}

#[async_trait]
impl WebFetchTool for Web {
    async fn fetch(&self, url: &str) -> anyhow::Result<WebFetchedPage> {
        panic!("{url} was read without its site's rules");
    }

    async fn fetch_with_limit(&self, url: &str, _max: usize) -> anyhow::Result<WebFetchedPage> {
        self.fetch(url).await
    }

    fn run_notes(&self) -> Vec<String> {
        self.note.iter().map(ToString::to_string).collect()
    }

    async fn fetch_page(&self, request: PageRequest<'_>) -> anyhow::Result<WebFetchedPage> {
        let url = request.url;
        let named = request.user_named;
        self.fetched.lock().unwrap().push((url.into(), named));
        if self.fetches().len() == 2 {
            self.second.notify_one();
        }
        if let Some(rules) = &self.rules {
            let visit = rules.visit(named, request.slot.clone());
            if let Err(refusal) = visit.admit(url, false).await {
                let kind = FetchFailureKind::SiteRules;
                return Err(FetchFailure::new(kind, refusal.to_string()).into());
            }
        }
        if self.closed.contains(&url) && !request.ignore_site_rules {
            return Err(FetchFailure::new(FetchFailureKind::SiteRules, ROBOTS).into());
        }
        if self.unreadable.contains(&url) {
            return Err(
                FetchFailure::new(FetchFailureKind::SiteRulesUnreadable, UNREADABLE).into(),
            );
        }
        if let Some((_, wait)) = self.waits.filter(|(text, _)| url.contains(text)) {
            request.slot.wait(wait).await;
        }
        tokio::time::sleep(self.slow).await;
        let page = self.pages.iter().find(|(address, _)| address == url);
        let lines = page.map_or("", |(_, lines)| lines);
        let filler = "More about AI models and the news of the day. ".repeat(12);
        Ok(WebFetchedPage {
            published_at: Some(day(1)),
            url: url.into(),
            title: "AI models".into(),
            body: Arc::from(format!("{lines}\n{filler}")),
            content_type: None,
            page_type: None,
            language: Some("English".into()),
            author: None,
        })
    }
}

fn day(day: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, day, 0, 0, 0).unwrap()
}

// --- one gather pass -------------------------------------------------------

#[derive(Default)]
struct Gathered(Mutex<Vec<GatherEvent>>);

impl GatherObserver for Gathered {
    fn on_event(&self, event: GatherEvent) {
        self.0.lock().unwrap().push(event);
    }
}

#[tokio::test]
async fn test_a_refused_page_is_no_failed_fetch() {
    let web = Web::new(&["https://a.example/", "https://b.example/"]);
    let web = Arc::new(web.closing(&["https://a.example/"]));
    let gatherer = web.gatherer();
    let seen = Gathered::default();
    let sources = gatherer.gather_with_observer("AI models", 5, Some(&seen));
    let sources = sources.await.unwrap().sources;
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].path_or_url(), "https://b.example/");

    let events = seen.0.lock().unwrap();
    let refused = events.iter().filter_map(|event| match event {
        GatherEvent::PageRefused { url, reason, .. } => Some((url.as_str(), reason.as_str())),
        GatherEvent::FetchFailed { url, .. } => panic!("{url} is reported as failed"),
        _ => None,
    });
    let refused: Vec<_> = refused.collect();
    assert_eq!(refused, [("https://a.example/", ROBOTS)]);
    // Asked for once: nothing tried it again.
    assert_eq!(web.fetches().len(), 2);
    let listed = gatherer.refused_pages().list();
    let expected = RefusedPage {
        url: "https://a.example/".into(),
        kind: RefusalKind::NotAllowed,
        reason: ROBOTS.into(),
        named: false,
    };
    assert_eq!(listed, [expected]);
}

/// Four pages of a slow site wait, with two places. The pages of the other site
/// do not wait for them, and the wait is not part of the time a fetch may take.
#[tokio::test(start_paused = true)]
async fn test_a_page_that_waits_for_its_site_holds_no_place() {
    let pages = [
        "https://slow.example/1",
        "https://slow.example/2",
        "https://slow.example/3",
        "https://slow.example/4",
        "https://b.example/1",
        "https://b.example/2",
    ];
    let web = Arc::new(Web {
        waits: Some(("slow.example", Duration::from_secs(60))),
        slow: Duration::from_secs(1),
        ..Web::new(&pages)
    });
    let gatherer = web.gatherer();
    let gatherer = gatherer.with_fetch_concurrency(2);
    let gatherer = gatherer.with_fetch_timeout(Duration::from_secs(5));
    let started = tokio::time::Instant::now();
    let sources = gatherer.gather("AI models", 6).await.unwrap();
    assert_eq!(sources.len(), 6);
    // The wait of 60 seconds, then two at a time.
    let took = started.elapsed().as_secs();
    assert!((62..64).contains(&took), "{took}");
}

/// Finds the open copy of every paper at one address.
struct OpenCopy(&'static str);

#[async_trait]
impl OpenAccessClient for OpenCopy {
    async fn fetch_text(&self, _url: &str) -> open_access::Result<String> {
        Ok(String::new())
    }

    async fn fetch_json(&self, _url: &str) -> open_access::Result<serde_json::Value> {
        let copy = json!({"url_for_pdf": self.0, "url": self.0, "license": "cc-by"});
        Ok(json!({"is_oa": true, "oa_status": "gold", "best_oa_location": copy}))
    }
}

const PAPER: &str = "https://doi.org/10.1234/example";
const COPY: &str = "https://copy.example/paper";

fn papers(web: Web) -> (Arc<Web>, WebGatherer) {
    let web = Arc::new(web);
    let gatherer = web.gatherer();
    let gatherer = gatherer.with_open_access_recovery(true, Some("oa@example.com".into()));
    let gatherer = gatherer.with_oa_min_full_text_chars(5_000);
    (web, gatherer.with_oa_client(Arc::new(OpenCopy(COPY))))
}

/// The paper was read, so it stays when the site of its copy says no.
#[tokio::test]
async fn test_metadata_and_open_access_requests_are_checked_too() {
    let (web, gatherer) = papers(Web::new(&[PAPER]).closing(&[COPY]));
    let sources = gatherer.gather("AI models", 5).await.unwrap();
    assert_eq!(sources.len(), 1);
    assert!(sources[0].oa_recovery().is_none());
    let asked = [(PAPER.to_string(), false), (COPY.to_string(), false)];
    assert_eq!(web.fetches(), asked);
    let refused = gatherer.refused_pages().list();
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].url, COPY);
}

/// A refused paper is not looked for elsewhere.
#[tokio::test]
async fn test_a_refused_paper_starts_no_search_for_a_copy() {
    let (web, gatherer) = papers(Web::new(&[PAPER]).closing(&[PAPER]));
    let sources = gatherer.gather("AI models", 5).await.unwrap();
    assert_eq!(sources.len(), 0);
    assert_eq!(web.fetches(), [(PAPER.to_string(), false)]);
}

/// With one place: the paper's copy is a search hit too, and waits for its site.
/// The paper, which wants the same copy, must not keep the place meanwhile.
#[tokio::test(start_paused = true)]
async fn test_two_readers_of_one_page_do_not_block_each_other() {
    let (_, gatherer) = papers(Web {
        waits: Some(("copy.example", Duration::from_secs(1))),
        ..Web::new(&[COPY, PAPER])
    });
    let gatherer = gatherer.with_fetch_concurrency(1);
    let gatherer = gatherer.with_fetch_timeout(Duration::from_secs(600));
    let gatherer = gatherer.with_page_memo(Arc::new(PageMemo::default()));
    let gather = gatherer.gather("AI models", 5);
    let sources = tokio::time::timeout(Duration::from_secs(60), gather).await;
    let sources = sources.expect("no deadlock").unwrap();
    assert_eq!(sources.len(), 2);
}

// --- a report --------------------------------------------------------------

#[derive(Default)]
struct Events(Mutex<Vec<SessionEvent>>);

impl SessionObserver for Events {
    fn on_event(&self, event: SessionEvent) {
        self.0.lock().unwrap().push(event);
    }
}

impl Events {
    fn tally(&self, wanted: &str) -> Option<usize> {
        let events = self.0.lock().unwrap();
        events.iter().rev().find_map(|event| match event {
            SessionEvent::Recipe(RecipeEvent::Tally { label, count }) if label == wanted => {
                Some(*count)
            }
            _ => None,
        })
    }

    fn refused(&self) -> Vec<String> {
        let events = self.0.lock().unwrap();
        let refused = events.iter().filter_map(|event| match event {
            SessionEvent::WebPageRefused { url, .. } => Some(url.clone()),
            _ => None,
        });
        refused.collect()
    }
}

/// An item's folder, and what the next run in it works with.
struct Item {
    dir: tempfile::TempDir,
    web: Arc<Web>,
    events: Arc<Events>,
    cancel: RunCancel,
}

impl Item {
    fn new(web: Web) -> Self {
        Self {
            dir: crate::test_temp_dir().expect("temp dir"),
            web: Arc::new(web),
            events: Arc::default(),
            cancel: RunCancel::new(),
        }
    }

    fn session(&self) -> ResearchSession {
        ResearchSession::new(
            ResearchManager::new(self.dir.path()),
            Some(self.web.gatherer()),
            None,
            Arc::new(NoopAnalysisEngine),
        )
        .with_cancel(self.cancel.clone())
    }

    async fn report(&self, config: &SessionConfig) -> Result<RunOutcome, ResearchError> {
        let events = self.events.clone();
        self.session()
            .run("models", "AI models", config, events)
            .await
    }

    fn only(&self, prefix: &str) -> String {
        let files = std::fs::read_dir(self.dir.path().join("models")).unwrap();
        let mut files = files.map(|file| file.unwrap().path()).filter(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            name.starts_with(prefix) && name.ends_with(".md")
        });
        std::fs::read_to_string(files.next().expect(prefix)).unwrap()
    }
}

fn config(topic: &str, from_urls: &[&str]) -> SessionConfig {
    SessionConfig {
        input: InputConfig {
            topic: topic.into(),
            from_urls: from_urls.iter().map(ToString::to_string).collect(),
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
    }
}

/// The rows of the companion's list of refused pages.
fn listed(corpa: &str) -> Vec<&str> {
    let list = corpa.split("\n## Pages Not Allowed by Their Site\n").nth(1);
    let list = list.unwrap_or_default().split("\n## ").next().unwrap();
    let rows = list.lines().filter(|line| line.contains("example"));
    rows.collect()
}

#[tokio::test]
async fn test_refused_pages_are_counted_and_listed() {
    let closed = ["https://a.example/", "https://named.example/a|b"];
    let web = Web::new(&["https://a.example/", "https://b.example/"]).closing(&closed);
    let item = Item::new(web);
    let config = config("AI models", &[closed[1], "https://open.example/"]);
    item.report(&config).await.unwrap();

    // Once each, however many passes met them.
    assert_eq!(item.events.tally("not allowed by the site"), Some(2));
    let corpa = item.only("CORPA-");
    let rows = listed(&corpa);
    assert_eq!(rows.len(), 2, "{corpa}");
    assert!(rows.iter().all(|row| row.contains(ROBOTS)), "{rows:?}");
    assert!(rows.iter().any(|row| row.contains("a.example")), "{rows:?}");
    // The bar in the address does not end its cell.
    assert!(rows.iter().any(|row| row.contains("a\\|b")), "{rows:?}");

    // Only the page the user named is in the notes.
    let report = item.only("RESEARCH-");
    let note = report.lines().find(|line| line.contains("`--from-url`"));
    let note = note.expect("a note");
    assert!(note.contains("named.example"), "{note}");
    assert!(note.contains(ROBOTS), "{note}");
    let read = report.split("--from-url").count();
    assert_eq!(read, 2, "one note: {report}");
    assert!(!report.contains("https://a.example/"), "{report}");
}

/// `--ignore-site-rules` reaches the fetch of every page: those that a search
/// finds and those that the user named.
#[tokio::test]
async fn test_a_run_can_ignore_the_rules_of_sites() {
    let closed = ["https://a.example/", "https://named.example/"];
    let item = Item::new(Web::new(&closed[..1]).closing(&closed));
    let mut config = config("AI models", &closed[1..]);
    config.web.ignore_site_rules = true;
    item.report(&config).await.unwrap();
    let read: Vec<String> = item.web.fetches().into_iter().map(|(url, _)| url).collect();
    assert!(closed.iter().all(|url| read.contains(&(*url).to_string())));
    assert_eq!(item.events.refused(), Vec::<String>::new());
}

/// A site whose rules cannot be read is left out as well, and is told apart from
/// one that says no.
#[tokio::test]
async fn test_pages_of_sites_with_unreadable_rules_are_told_apart() {
    let pages = [
        "https://a.example/",
        "https://b.example/",
        "https://c.example/",
    ];
    let named = "https://named.example/";
    let item = Item::new(Web {
        unreadable: vec!["https://c.example/", named],
        ..Web::new(&pages).closing(&["https://a.example/"])
    });
    let config = config("AI models", &[named]);
    item.report(&config).await.unwrap();
    assert_eq!(item.events.tally("not allowed by the site"), Some(1));
    assert_eq!(item.events.tally("site rules not readable"), Some(2));

    let corpa = item.only("CORPA-");
    let rows = listed(&corpa);
    assert_eq!(rows.len(), 1, "{corpa}");
    assert!(rows[0].contains("a.example"), "{rows:?}");
    let other = "\n## Pages of Sites Whose Rules Could Not Be Read\n";
    let other = corpa.split_once(other).expect("a list").1;
    let other = other.split("\n## ").next().unwrap();
    assert_eq!(other.matches(UNREADABLE).count(), 2, "{other}");
    assert!(other.contains("c.example") && other.contains("named.example"));

    let report = item.only("RESEARCH-");
    let note = report.lines().find(|line| line.contains("`--from-url`"));
    let note = note.expect("a note");
    assert!(note.contains("named.example"), "{note}");
    assert!(note.contains(UNREADABLE), "{note}");
    // Nothing asked a second time for a page of that site in one pass.
    let asked = item.web.fetches();
    assert_eq!(asked.iter().filter(|(url, _)| url == named).count(), 1);
}

/// The named pages are marked as such, and the found ones are not.
#[tokio::test]
async fn test_only_pages_of_from_url_are_named() {
    let item = Item::new(Web::new(&["https://b.example/", "https://named.example/"]));
    let config = config("AI models", &["https://named.example/#top"]);
    item.report(&config).await.unwrap();
    let fetches = item.web.fetches();
    assert!(fetches.len() > 1, "{fetches:?}");
    for (url, named) in fetches {
        assert_eq!(named, url.contains("named.example"), "{url}");
    }
}

/// Without a topic, the first page that could be read gives it.
#[tokio::test]
async fn test_a_refused_seed_ends_the_run_only_when_nothing_gives_a_topic() {
    let closed = "https://named.example/";
    let item = Item::new(Web::new(&[]).closing(&[closed]));
    let error = item.report(&config("", &[closed])).await.unwrap_err();
    assert!(error.to_string().contains(ROBOTS), "{error}");
    assert_eq!(item.events.refused(), [closed]);

    let item = Item::new(Web::new(&[]).closing(&[closed]));
    let config = config("", &[closed, "https://open.example/"]);
    item.report(&config).await.unwrap();
    assert!(item.only("RESEARCH-").contains("named.example"));
}

/// Cancels the run once analysis starts, after the gather finished.
struct CancelAtAnalysis(RunCancel);

impl SessionObserver for CancelAtAnalysis {
    fn on_event(&self, event: SessionEvent) {
        if matches!(event, SessionEvent::Analysis(_)) {
            self.0.cancel();
        }
    }
}

#[tokio::test]
async fn test_a_resumed_run_still_lists_the_refused_pages_and_notes() {
    let mut web = Web::new(&["https://a.example/", "https://b.example/"]);
    web.note = Some("There was no browser.");
    let mut item = Item::new(web.closing(&["https://a.example/"]));
    let mut config = config("AI models", &[]);
    let observer = Arc::new(CancelAtAnalysis(item.cancel.clone()));
    let session = item.session();
    let stopped = session.run("models", "AI models", &config, observer).await;
    assert!(
        matches!(stopped, Err(ResearchError::Cancelled)),
        "{stopped:?}"
    );

    // The page is not met again, so only the checkpoint knows of it.
    item.web = Arc::default();
    item.cancel = RunCancel::new();
    let manager = ResearchManager::new(item.dir.path());
    manager.continue_item("models", None).await.unwrap();
    config.resume = true;
    item.report(&config).await.unwrap();
    let corpa = item.only("CORPA-");
    assert_eq!(listed(&corpa).len(), 1, "{corpa}");
    let report = item.only("RESEARCH-");
    assert_eq!(report.matches("There was no browser.").count(), 1);
}

/// Every site asks for time between its pages, or never sends its rules.
struct RuleFiles {
    /// The seconds asked for.
    delay: u32,
    /// Told of the first file asked for, which is then never sent.
    silent: Option<Arc<Notify>>,
}

#[async_trait]
impl RuleReader for RuleFiles {
    async fn read(&self, _url: &url::Url) -> RuleText {
        if let Some(asked) = &self.silent {
            asked.notify_one();
            return std::future::pending().await;
        }
        RuleText::Text(format!("User-agent: *\nCrawl-delay: {}\n", self.delay))
    }
}

/// Of a site with a long delay one page is read. The run meets that page again
/// when it searches, and it is not one that was refused.
#[tokio::test]
async fn test_the_only_page_of_a_site_is_not_refused_when_met_again() {
    let pages = ["https://a.example/read", "https://a.example/other"];
    let reader = RuleFiles {
        delay: 60,
        silent: None,
    };
    let item = Item::new(Web {
        rules: Some(Arc::new(SiteRules::with_reader(Arc::new(reader)))),
        ..Web::new(&pages)
    });
    item.report(&config("AI models", &pages[..1]))
        .await
        .unwrap();
    assert!(item.only("RESEARCH-").contains(pages[0]));
    let corpa = item.only("CORPA-");
    let rows = listed(&corpa);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].contains("a.example/other"), "{rows:?}");
    assert_eq!(item.events.tally("not allowed by the site"), Some(1));
    assert!(!item.events.refused().contains(&pages[0].to_string()));
}

/// Two passes ask for the same page at once. One reads it, the other is refused.
#[tokio::test]
async fn test_a_page_read_by_one_of_two_passes_is_not_refused() {
    let page = "https://a.example/read";
    let reader = RuleFiles {
        delay: 60,
        silent: None,
    };
    let web = Arc::new(Web {
        rules: Some(Arc::new(SiteRules::with_reader(Arc::new(reader)))),
        slow: Duration::from_millis(20),
        ..Web::default()
    });
    let gatherer = web.gatherer();
    let (first, second) = tokio::join!(
        gatherer.fetch_url_as_source(page),
        gatherer.fetch_url_as_source(page)
    );
    assert!(
        first.is_ok() != second.is_ok(),
        "one page of the site is read"
    );
    assert_eq!(gatherer.refused_pages().list().len(), 0);
}

/// What one run read is not handed to the next one.
#[tokio::test]
async fn test_a_page_read_by_the_last_run_can_be_refused() {
    let page = "https://a.example/read";
    let reader = RuleFiles {
        delay: 60,
        silent: None,
    };
    // The stub keeps its rules, and so the site's one page, over both runs.
    let item = Item::new(Web {
        rules: Some(Arc::new(SiteRules::with_reader(Arc::new(reader)))),
        ..Web::new(&[page])
    });
    let session = item.session();
    let config = config("AI models", &[]);
    let run = async || {
        let events = item.events.clone();
        session.run("models", "AI models", &config, events).await
    };
    run().await.unwrap();
    assert_eq!(item.events.refused().len(), 0);
    // INTENTIONAL: whether a run without a page fails is not the point here.
    let _ = run().await;
    assert!(item.events.refused().contains(&page.to_string()));
}

/// A run that is stopped while its pages wait, for the rules of their site or for
/// their turn, ends then and there.
#[tokio::test(start_paused = true)]
async fn test_a_run_cancelled_while_its_pages_wait_ends_as_cancelled() {
    let pages = ["https://a.example/1", "https://a.example/2"];
    for silent in [true, false] {
        for named in [true, false] {
            let waiting = Arc::new(Notify::new());
            let reader = RuleFiles {
                delay: 10,
                silent: silent.then(|| waiting.clone()),
            };
            let item = Item::new(Web {
                rules: Some(Arc::new(SiteRules::with_reader(Arc::new(reader)))),
                second: if silent {
                    Arc::default()
                } else {
                    waiting.clone()
                },
                ..Web::new(if named { &[] } else { &pages })
            });
            let config = config("AI models", if named { &pages } else { &[] });
            let stop = async {
                waiting.notified().await;
                item.cancel.cancel();
                tokio::time::Instant::now()
            };
            let run = async {
                let outcome = item.report(&config).await;
                (outcome, tokio::time::Instant::now())
            };
            let both = async { tokio::join!(run, stop) };
            let both = tokio::time::timeout(Duration::from_secs(3600), Box::pin(both)).await;
            let ((outcome, ended), stopped) = both.expect("the run ends");
            let case = format!("silent {silent}, named {named}");
            assert!(
                matches!(outcome, Err(ResearchError::Cancelled)),
                "{case}: {outcome:?}"
            );
            // On the paused clock: it did not wait for the site.
            let took = ended - stopped;
            assert!(took < Duration::from_secs(5), "{case}: {took:?}");
            let manager = ResearchManager::new(item.dir.path());
            let left = manager.show("models").await;
            if named {
                // The pages the user named are read before there is an item.
                assert!(left.is_err(), "{case}: {left:?}");
            } else {
                assert_eq!(left.unwrap().status, ResearchStatus::Draft, "{case}");
            }
        }
    }
}

// --- a tracker -------------------------------------------------------------

/// Finds an item in each line "X is out." of a page.
struct Reader;

#[async_trait]
impl AskModel for Reader {
    async fn complete(&self, _system: &str, prompt: &str) -> anyhow::Result<String> {
        let answer = if prompt.contains("Say what one item to track is") {
            json!({"item_kind": "model release", "details": [{"name": "price"}]})
        } else if prompt.contains("web search queries") {
            json!(["AI models news"])
        } else if let Some((_, page)) = prompt.split_once("The page:") {
            let items = page.lines().filter_map(|line| {
                let title = line.strip_suffix(" is out.")?;
                Some(json!({"title": title, "same_as": null, "quote": line,
                    "details": [], "ended": null}))
            });
            items.collect()
        } else {
            json!([])
        };
        Ok(answer.to_string())
    }
}

/// Run the tracker `models` on a day of December.
async fn track(item: &Item, date: u32) -> Result<RunOutcome, ResearchError> {
    let line = "/research create models \"AI models\" --type track";
    let mut req = ResearchRunRequest::from_invocation(line).unwrap();
    req.invocation = Some(line.into());
    let config = build_session_config(&req, None);
    let session = item.session().with_run_start(day(date));
    let session = session.with_recipe_model(Arc::new(Reader));
    let events = item.events.clone();
    session.run("models", "AI models", &config, events).await
}

/// The dated files of the item: its editions and their snapshots.
fn editions(item: &Item) -> Vec<(String, String)> {
    let files = std::fs::read_dir(item.dir.path().join("models")).unwrap();
    let files = files
        .map(|file| file.unwrap().path())
        .filter(|path| path.is_file());
    let files = files.map(|path| {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        (name, std::fs::read_to_string(path).unwrap())
    });
    let mut files: Vec<_> = files.filter(|(name, _)| name.contains("2026-12")).collect();
    files.sort();
    files
}

/// Every site closed its pages after the first edition. That says nothing of the
/// items, so there is no edition of it.
#[tokio::test]
async fn test_a_tracker_whose_pages_are_all_refused_writes_no_edition() {
    let x = ("https://x.example/".to_string(), "Model X is out.");
    let open = || Web {
        pages: vec![x.clone()],
        ..Web::default()
    };
    let mut item = Item::new(open());
    track(&item, 1).await.unwrap();
    let first = editions(&item);
    let is_snapshot = |(name, _): &&(String, String)| name.starts_with("SNAPSHOT-");
    assert_eq!(first.iter().filter(is_snapshot).count(), 1, "{first:?}");

    item.web = Arc::new(open().closing(&["https://x.example/"]));
    let stopped = track(&item, 8).await;
    let Err(ResearchError::Recipe(why)) = stopped else {
        panic!("{stopped:?}");
    };
    assert_eq!(why, "no pages could be read");
    assert_eq!(editions(&item), first);

    // The next edition starts from the first one, with nothing removed.
    item.web = Arc::new(open());
    let outcome = track(&item, 15).await.unwrap();
    let headline = outcome.headline.unwrap();
    assert!(
        headline.starts_with("0 added, 0 changed, 0 removed"),
        "{headline}"
    );
}

#[tokio::test]
async fn test_a_refused_tracker_page_is_not_confirmed_never_removed() {
    let x = ("https://x.example/".to_string(), "Model X is out.");
    let y = ("https://y.example/".to_string(), "Model Y is out.");
    // The site of Y closed its page meanwhile, or its rules cannot be read, and no
    // search finds the page.
    for (why, tally) in [
        (ROBOTS, "not allowed by the site"),
        (UNREADABLE, "site rules not readable"),
    ] {
        let mut item = Item::new(Web {
            pages: vec![x.clone(), y.clone()],
            ..Web::default()
        });
        track(&item, 1).await.unwrap();

        let mut web = Web {
            pages: vec![x.clone()],
            ..Web::default()
        };
        if why == ROBOTS {
            web.closed.push("https://y.example/");
        } else {
            web.unreadable.push("https://y.example/");
        }
        item.web = Arc::new(web);
        item.events = Arc::default();
        let outcome = track(&item, 8).await.unwrap();
        let headline = outcome.headline.unwrap();
        assert_eq!(headline, "0 added, 0 changed, 0 removed, 1 not confirmed");
        let update = item.only("UPDATE-");
        assert!(update.contains("\n## Removed\n\nNone.\n"), "{update}");
        assert_eq!(item.events.tally(tally), Some(1));
        assert_eq!(item.events.tally("failed"), None);
        let corpa = item.only("CORPA-");
        let row = corpa.lines().find(|line| line.contains(why));
        assert!(row.expect("a row").contains("y.example"), "{corpa}");
    }
}
