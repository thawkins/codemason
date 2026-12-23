//! Whole tracker runs: from the prompt to the files of an edition, over a stub
//! web and a scripted model.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, TimeZone, Utc};
use codemason_research::recipe::RecipePlan;
use codemason_research::recipe::track::{Snapshot, TRACK_STAGES, TrackItem, track_stages};
use codemason_research::{
    AskModel, NoopAnalysisEngine, RecipeEvent, RecipeGate, ResearchError, ResearchKind,
    ResearchManager, ResearchRunRequest, ResearchSession, ReviewDecision, RunCancel, RunOutcome,
    SessionEvent, SessionObserver, StageState, WebFetchTool, WebFetchedPage, WebGatherer,
    WebSearchHit, WebSearchTool, build_session_config,
};
use serde_json::{Value, json};

const TOPIC: &str = "AI models";

// --- the stub web ----------------------------------------------------------

#[derive(Clone)]
struct Page {
    url: String,
    /// A search finds the page when its query holds this.
    found_by: String,
    body: String,
    published_at: Option<DateTime<Utc>>,
}

fn day(day: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, day, 0, 0, 0).unwrap()
}

/// A page of 1 December that a search for the topic finds.
fn page(url: &str, body: &str) -> Page {
    Page {
        url: format!("https://{url}"),
        found_by: TOPIC.into(),
        body: body.into(),
        published_at: Some(day(1)),
    }
}

impl Page {
    fn of(mut self, date: DateTime<Utc>) -> Self {
        self.published_at = Some(date);
        self
    }

    fn found_by(mut self, text: &str) -> Self {
        self.found_by = text.into();
        self
    }
}

/// A page that no search finds: it can only be read at its own address.
const NEVER: &str = "(not found by any search)";

#[derive(Default)]
struct Web {
    pages: Vec<Page>,
    /// Every search fails.
    down: bool,
    /// How long a page that no search finds takes.
    slow: Duration,
    searched: Mutex<Vec<String>>,
    fetched: Mutex<Vec<String>>,
}

impl Web {
    fn new(pages: Vec<Page>) -> Self {
        let pages = pages.into_iter().collect();
        Self {
            pages,
            ..Self::default()
        }
    }

    fn searches(&self) -> Vec<String> {
        self.searched.lock().unwrap().clone()
    }

    fn fetches(&self) -> Vec<String> {
        self.fetched.lock().unwrap().clone()
    }
}

#[async_trait]
impl WebSearchTool for Web {
    async fn search(&self, query: &str, max: usize) -> anyhow::Result<Vec<WebSearchHit>> {
        self.searched.lock().unwrap().push(query.to_string());
        if self.down {
            anyhow::bail!("the search is down");
        }
        let found = self.pages.iter().filter(|p| query.contains(&p.found_by));
        let hits = found.take(max).map(|page| WebSearchHit {
            url: page.url.clone(),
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
        self.fetched.lock().unwrap().push(url.to_string());
        let Some(page) = self.pages.iter().find(|page| page.url == url) else {
            anyhow::bail!("404");
        };
        if page.found_by == NEVER {
            tokio::time::sleep(self.slow).await;
        }
        let filler = "More about AI models and the news of the day. ".repeat(12);
        Ok(WebFetchedPage {
            published_at: page.published_at,
            url: url.into(),
            title: "AI models".into(),
            body: Arc::from(format!("{}\n{filler}", page.body)),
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

// --- the scripted model ----------------------------------------------------

const PROPOSE: &str = "Say what one item to track is";
const QUERIES: &str = "web search queries";
const ITEMS: &str = "List the items of the tracker";
const ONE_ITEM: &str = "for the one earlier item";
const SAME: &str = "an earlier and a new value";
const WORDS: &str = "Write the title and the opening";

/// Reads the pages as a careful model would. An item is a line "X is out.", its
/// details are lines "X price is V.", and "X was withdrawn." ends it.
#[derive(Default)]
struct Model {
    /// Claims that this item ended, with words that no page has.
    invents_end_of: Option<&'static str>,
    /// The reply to the meaning check.
    same: Option<Value>,
    /// The words of the newsletter.
    words: Option<Value>,
    /// An ask whose prompt holds this fails.
    fails_on: Option<&'static str>,
    /// Stop the run at the first ask whose prompt holds this.
    stops_on: Option<(&'static str, RunCancel)>,
    asked: Mutex<Vec<String>>,
}

impl Model {
    fn asks(&self, text: &str) -> Vec<String> {
        let asked = self.asked.lock().unwrap();
        let asked = asked.iter().filter(|prompt| prompt.contains(text));
        asked.cloned().collect()
    }

    fn answer(&self, prompt: &str) -> Value {
        if prompt.contains(PROPOSE) {
            json!({"item_kind": "model release", "details": [
                {"name": "price", "look_for": "the price"}, {"name": "status"}]})
        } else if prompt.contains(QUERIES) {
            json!(["AI models news"])
        } else if prompt.contains(SAME) {
            self.same.clone().unwrap_or_else(|| json!([]))
        } else if prompt.contains(WORDS) {
            self.words.clone().unwrap_or_else(|| json!({}))
        } else if prompt.contains(ITEMS) || prompt.contains(ONE_ITEM) {
            self.items(prompt)
        } else {
            panic!("an unscripted ask: {prompt}")
        }
    }

    fn items(&self, prompt: &str) -> Value {
        let (tracker, page) = prompt.split_once("The page:").unwrap();
        let details = tracker.split("Details:\n").nth(1).unwrap();
        let (details, earlier) = details
            .split_once("Earlier items:\n")
            .unwrap_or((details, ""));
        let numbered = |line: &str| {
            let (at, rest) = line.split_once(": ")?;
            Some((at.to_string(), rest.to_string()))
        };
        let details: Vec<_> = details.lines().filter_map(numbered).collect();
        let earlier: Vec<_> = earlier.lines().filter_map(numbered).collect();

        let mut items = Vec::new();
        for line in page.lines() {
            let live = line.strip_suffix(" is out.");
            let withdrawn = line.strip_suffix(" was withdrawn.");
            let Some(title) = live.or(withdrawn) else {
                continue;
            };
            let id = earlier.iter().find(|(_, name)| name == title);
            if prompt.contains(ONE_ITEM) && id.is_none() {
                continue;
            }
            let stated: Vec<Value> = details
                .iter()
                .filter_map(|(at, detail)| {
                    let name = detail.split(" - ").next()?;
                    let start = format!("{title} {name} is ");
                    let quote = page.lines().find(|line| line.starts_with(&start))?;
                    let value = quote.strip_prefix(&start)?.trim_end_matches('.');
                    Some(json!({"detail": at, "value": value, "quote": quote}))
                })
                .collect();
            let ended = if self.invents_end_of == Some(title) {
                json!({"how": "ended", "quote": "it is gone for good"})
            } else if withdrawn.is_some() {
                json!({"how": "withdrawn", "quote": line})
            } else {
                Value::Null
            };
            items.push(json!({
                "title": title, "same_as": id.map(|(id, _)| id), "quote": line,
                "details": stated, "ended": ended,
            }));
        }
        Value::Array(items)
    }
}

#[async_trait]
impl AskModel for Model {
    async fn complete(&self, _system: &str, prompt: &str) -> anyhow::Result<String> {
        self.asked.lock().unwrap().push(prompt.to_string());
        if let Some((text, cancel)) = &self.stops_on
            && prompt.contains(text)
        {
            cancel.cancel();
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
        if self.fails_on.is_some_and(|text| prompt.contains(text)) {
            anyhow::bail!("the model is down");
        }
        Ok(self.answer(prompt).to_string())
    }
}

// --- the run ---------------------------------------------------------------

#[derive(Default)]
struct Events(Mutex<Vec<RecipeEvent>>);

impl SessionObserver for Events {
    fn on_event(&self, event: SessionEvent) {
        if let SessionEvent::Recipe(event) = event {
            self.0.lock().unwrap().push(event);
        }
    }
}

impl Events {
    /// The label of each stage with its last state.
    fn stages(&self) -> Vec<(String, StageState)> {
        let mut stages = Vec::new();
        for event in self.0.lock().unwrap().iter() {
            match event {
                RecipeEvent::Stages { labels } => {
                    let waiting = |label: &String| (label.clone(), StageState::Waiting);
                    stages = labels.iter().map(waiting).collect();
                }
                RecipeEvent::Stage { index, state, .. } => stages[*index].1 = *state,
                _ => {}
            }
        }
        stages
    }

    fn state(&self, wanted: &str) -> StageState {
        let stages = self.stages();
        let stage = stages.into_iter().find(|(label, _)| label == wanted);
        stage.expect("the stage").1
    }

    fn tally(&self, wanted: &str) -> Option<usize> {
        let events = self.0.lock().unwrap();
        events.iter().rev().find_map(|event| match event {
            RecipeEvent::Tally { label, count } if label == wanted => Some(*count),
            _ => None,
        })
    }

    fn opens(&self) -> Option<String> {
        let events = self.0.lock().unwrap();
        events.iter().rev().find_map(|event| match event {
            RecipeEvent::Result { open, .. } => open.clone(),
            _ => None,
        })
    }
}

/// An item's folder, and what the next run in it works with.
struct Tracker {
    dir: tempfile::TempDir,
    web: Arc<Web>,
    model: Arc<Model>,
    gate: Option<Arc<dyn RecipeGate>>,
    cancel: RunCancel,
    events: Arc<Events>,
    now: DateTime<Utc>,
    flags: &'static str,
}

impl Tracker {
    /// A tracker whose next run is on 1 December.
    fn new(pages: Vec<Page>) -> Self {
        Self {
            dir: crate::test_temp_dir().expect("temp dir"),
            web: Arc::new(Web::new(pages)),
            model: Arc::default(),
            gate: None,
            cancel: RunCancel::new(),
            events: Arc::default(),
            now: day(1),
            flags: "",
        }
    }

    /// Let the next run be on `date`, over `pages`.
    fn on(&mut self, date: u32, pages: Vec<Page>) -> &mut Self {
        self.now = day(date);
        self.web = Arc::new(Web::new(pages));
        self.model = Arc::default();
        self.events = Arc::default();
        self
    }

    fn with_model(&mut self, model: Model) -> &mut Self {
        self.model = Arc::new(model);
        self
    }

    async fn run(&self) -> Result<RunOutcome, ResearchError> {
        let line = format!(
            "/research create models \"{TOPIC}\" --type track {}",
            self.flags
        );
        let mut req = ResearchRunRequest::from_invocation(&line).expect("a valid command");
        req.invocation = Some(line);
        req.search_max_retries = Some(0);
        let config = build_session_config(&req, None);
        let web = WebGatherer::new(self.web.clone(), self.web.clone());
        let mut session = ResearchSession::new(
            ResearchManager::new(self.dir.path()),
            Some(web),
            None,
            Arc::new(NoopAnalysisEngine),
        )
        .with_run_start(self.now)
        .with_cancel(self.cancel.clone())
        .with_recipe_model(self.model.clone());
        if let Some(gate) = &self.gate {
            session = session.with_recipe_gate(gate.clone());
        }
        session
            .run("models", "AI models", &config, self.events.clone())
            .await
    }

    /// The names of the item's files that start with `prefix`.
    fn files(&self, prefix: &str) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(self.item_dir()) else {
            return Vec::new();
        };
        let mut files: Vec<String> = entries
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(prefix))
            .collect();
        files.sort();
        files
    }

    fn has_no(&self, prefix: &str) -> bool {
        self.files(prefix).is_empty()
    }

    fn item_dir(&self) -> PathBuf {
        self.dir.path().join("models")
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.item_dir().join(file)).expect(file)
    }

    fn only(&self, prefix: &str) -> String {
        let files = self.files(prefix);
        assert_eq!(files.len(), 1, "{prefix}: {files:?}");
        self.read(&files[0])
    }

    fn snapshot(&self, edition: &str) -> Snapshot {
        serde_json::from_str(&self.read(&format!("SNAPSHOT-{edition}.json"))).unwrap()
    }

    fn update(&self, edition: &str) -> String {
        self.read(&format!("UPDATE-{edition}.md"))
    }
}

/// The part of a newsletter under `heading`.
fn under<'a>(text: &'a str, heading: &str) -> &'a str {
    let start = format!("\n## {heading}\n");
    let after = text.split_once(&start).expect(heading).1;
    after.split("\n## ").next().unwrap()
}

fn titles(items: &[TrackItem]) -> Vec<&str> {
    items.iter().map(|item| item.title.as_str()).collect()
}

/// Each `[#n]` in `text` before its references.
fn citations(text: &str) -> Vec<usize> {
    let body = text.rsplit_once("\n## References").unwrap().0;
    let cited = body.split("[#").skip(1);
    cited
        .map(|rest| rest.split_once(']').unwrap().0.parse().unwrap())
        .collect()
}

/// The addresses in the references of `text`, by row.
fn references(text: &str) -> Vec<String> {
    let table = text.rsplit_once("\n## References").unwrap().1;
    let rows = table.lines().filter(|line| line.contains("| web |"));
    rows.enumerate()
        .map(|(at, row)| {
            assert!(row.starts_with(&format!("| {} |", at + 1)), "{row}");
            let link = row.split_once("](").unwrap().1;
            link.split_once(')').unwrap().0.to_string()
        })
        .collect()
}

/// Two items on two pages: X costs $25, Y has no price.
fn two_items() -> Vec<Page> {
    vec![
        page("x.example/", "Model X is out.\nModel X price is $25."),
        page("y.example/", "Model Y is out."),
    ]
}

// --- the first run ---------------------------------------------------------

#[tokio::test]
async fn test_first_run_writes_report_and_snapshot_but_no_update() {
    let tracker = Tracker::new(two_items());
    let outcome = tracker.run().await.expect("the run finishes");

    assert_eq!(tracker.files("SNAPSHOT-"), ["SNAPSHOT-2026-12-01.json"]);
    assert!(tracker.has_no("UPDATE-"));
    let snapshot = tracker.snapshot("2026-12-01");
    assert_eq!(titles(&snapshot.items), ["Model X", "Model Y"]);
    assert_eq!(snapshot.items[0].details["price"].value, "$25");
    let report = tracker.only("RESEARCH-");
    assert!(report.contains("price: $25 [#1]"), "{report}");
    assert!(report.contains("### Model Y"), "{report}");
    assert_eq!(
        outcome.headline.as_deref(),
        Some("Now tracking 2 items"),
        "the headline"
    );
    let opened = tracker.events.opens().unwrap();
    assert!(opened.starts_with("RESEARCH-"), "{opened}");

    let stages = tracker.events.stages();
    let labels: Vec<&str> = stages.iter().map(|(label, _)| label.as_str()).collect();
    assert_eq!(labels, track_stages(true));
    assert_eq!(labels[1], "Your check");
    for label in ["Your check", "Re-check", "Compare"] {
        assert_eq!(tracker.events.state(label), StageState::Skipped, "{label}");
    }
    for label in ["Prepare", "Search", "Items", "Write"] {
        assert_eq!(tracker.events.state(label), StageState::Done, "{label}");
    }
    assert_eq!(tracker.events.tally("items found"), Some(2));
    assert_eq!(tracker.events.tally("pages read"), Some(2));
    let work = outcome.work.unwrap();
    assert_eq!((work.pages, work.searches), (2, 12));
}

#[tokio::test]
async fn test_first_run_without_an_item_stops() {
    let tracker = Tracker::new(vec![page("a.example/", "Nothing to see.")]);
    let error = tracker.run().await.unwrap_err().to_string();
    assert!(error.contains("No page reports an item"), "{error}");
    assert!(tracker.has_no("SNAPSHOT-"));
    assert_eq!(tracker.events.state("Items"), StageState::Failed);
}

#[tokio::test]
async fn test_first_run_with_nothing_in_the_span_stops() {
    let mut tracker = Tracker::new(two_items());
    tracker.now = day(20);
    tracker.flags = "--age 7d";
    let error = tracker.run().await.unwrap_err().to_string();
    assert!(
        error.contains("No page published since 2026-12-13"),
        "{error}"
    );
    assert!(error.contains("Try a longer time span."), "{error}");
    assert!(tracker.has_no("SNAPSHOT-"));
}

/// Watches the release date in place of the suggested status.
struct WatchDate;

#[async_trait]
impl RecipeGate for WatchDate {
    async fn review(&self, _name: &str, _topic: &str, mut plan: RecipePlan) -> ReviewDecision {
        plan.properties[1].name = " release  date ".into();
        ReviewDecision::Approve(plan)
    }
}

#[tokio::test]
async fn test_watched_details_are_reused_on_the_next_run() {
    let body = "Model X is out.\nModel X release date is in March.";
    let mut tracker = Tracker::new(vec![page("x.example/", body)]);
    tracker.gate = Some(Arc::new(WatchDate));
    tracker.run().await.unwrap();
    let plan: RecipePlan = serde_json::from_str(&tracker.only("plan.json")).unwrap();
    assert_eq!(plan.kind, ResearchKind::Track);
    assert_eq!(plan.properties[1].name, "release date");
    let first = tracker.snapshot("2026-12-01");
    assert_eq!(first.items[0].details["release date"].value, "in March");

    let later = "Model X is out.\nModel X release date is in April.";
    tracker.on(8, vec![page("x.example/", later).of(day(7))]);
    tracker.run().await.unwrap();
    assert!(tracker.model.asks(PROPOSE).is_empty(), "nothing is asked");
    let update = tracker.update("2026-12-08");
    let changed = under(&update, "Changed");
    assert!(
        changed.contains("release date from in March [#2] to in April")
            || changed.contains("release date from in March [#1] to in April"),
        "{changed}"
    );
    let stages = tracker.events.stages();
    let labels: Vec<&str> = stages.iter().map(|(label, _)| label.as_str()).collect();
    assert_eq!(labels, TRACK_STAGES);
}

#[tokio::test]
async fn test_named_details_come_first_and_five_are_kept() {
    let mut tracker = Tracker::new(two_items());
    tracker.flags = "--property a --property b --property c --property d --property price \
                     --property f";
    tracker.run().await.unwrap();
    let plan: RecipePlan = serde_json::from_str(&tracker.only("plan.json")).unwrap();
    let names: Vec<&str> = plan.properties.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["a", "b", "c", "d", "price"]);
    let report = tracker.only("RESEARCH-");
    assert!(report.contains("so these were left out: f."), "{report}");
}

#[tokio::test]
async fn test_details_over_the_limit_in_an_edited_plan_are_named() {
    let mut tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    let mut plan: Value = serde_json::from_str(&tracker.only("plan.json")).unwrap();
    let price = plan["properties"][0].clone();
    for name in ["a", "b", "c", "d"] {
        let mut more = price.clone();
        more["name"] = json!(name);
        plan["properties"].as_array_mut().unwrap().push(more);
    }
    std::fs::write(tracker.item_dir().join("plan.json"), plan.to_string()).unwrap();
    tracker.on(8, two_items()).run().await.unwrap();
    let update = tracker.update("2026-12-08");
    assert!(update.contains("so these were left out: d."), "{update}");
}

#[tokio::test]
async fn test_a_plan_of_another_type_is_refused() {
    let tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    let plan = tracker.only("plan.json").replace("track", "compare");
    std::fs::write(tracker.item_dir().join("plan.json"), plan).unwrap();
    let error = tracker.run().await.unwrap_err().to_string();
    assert!(error.contains("it is for a `compare` run"), "{error}");
    assert_eq!(tracker.events.state("Prepare"), StageState::Failed);
}

// --- later runs ------------------------------------------------------------

#[tokio::test]
async fn test_same_pages_twice_reports_no_changes() {
    let mut tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    let outcome = tracker.on(8, two_items()).run().await.unwrap();

    let update = tracker.update("2026-12-08");
    assert!(
        update.contains("No changes since the edition of 2026-12-01"),
        "{update}"
    );
    assert!(update.contains("2 other items are unchanged."), "{update}");
    let counts = "0 added, 0 changed, 0 removed, 0 not confirmed";
    assert!(update.contains(&format!("\ncounts: {counts}\n")));
    assert_eq!(outcome.headline.as_deref(), Some(counts));
    assert!(tracker.model.asks(WORDS).is_empty(), "nothing to write");
    assert_eq!(tracker.events.state("Re-check"), StageState::Skipped);
    assert_eq!(
        tracker.events.opens().as_deref(),
        Some("UPDATE-2026-12-08.md")
    );
}

#[tokio::test]
async fn test_page_gone_is_not_confirmed() {
    let mut tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    // The page of Y is not found, and gone when it is read again.
    tracker.on(8, vec![two_items().remove(0)]);
    let outcome = tracker.run().await.unwrap();

    let headline = outcome.headline.unwrap();
    assert_eq!(headline, "0 added, 0 changed, 0 removed, 1 not confirmed");
    let update = tracker.update("2026-12-08");
    let missing = under(&update, "Not confirmed this time");
    assert!(missing.contains("**Model Y**"), "{missing}");
    assert!(missing.contains("last confirmed in edition 2026-12-01"));
    assert!(tracker.web.fetches().contains(&"https://y.example/".into()));
    let y = &tracker.snapshot("2026-12-08").items[1];
    assert_eq!((y.ended, y.misses), (false, 1));
    assert_eq!(tracker.events.tally("re-checked"), Some(1));
    // The report still has it, and its source is what was recorded.
    let report = tracker.only("RESEARCH-");
    assert!(report.contains("### Model Y"), "{report}");
    assert_eq!(
        references(&report),
        ["https://x.example/", "https://y.example/"]
    );
    let saved = tracker.read("sources/web-02.md");
    assert!(saved.contains("https://y.example/"), "{saved}");
    assert!(saved.contains("Model Y is out."), "{saved}");
    assert!(saved.contains("This run did not read the page"), "{saved}");
}

#[tokio::test]
async fn test_withdrawn_with_a_quote_is_removed() {
    let mut tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    // Not found by the search: its own page now says so.
    let end = page("y.example/", "Model Y was withdrawn.")
        .of(day(5))
        .found_by(NEVER);
    tracker.on(8, vec![two_items().remove(0), end]);
    let outcome = tracker.run().await.unwrap();

    let headline = outcome.headline.unwrap();
    assert_eq!(headline, "0 added, 0 changed, 1 removed, 0 not confirmed");
    let update = tracker.update("2026-12-08");
    let removed = under(&update, "Removed");
    assert!(
        removed.contains("**Model Y**: withdrawn, \"Model Y was withdrawn.\" [#1]"),
        "{removed}"
    );
    assert!(tracker.snapshot("2026-12-08").items[1].ended);
    let report = tracker.only("RESEARCH-");
    assert!(under(&report, "Ended").contains("### Model Y"), "{report}");
}

#[tokio::test]
async fn test_ended_without_a_quote_in_the_page_is_not_confirmed() {
    let mut tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    tracker.on(8, two_items()).with_model(Model {
        invents_end_of: Some("Model Y"),
        ..Model::default()
    });
    let outcome = tracker.run().await.unwrap();

    let headline = outcome.headline.unwrap();
    assert_eq!(headline, "0 added, 0 changed, 0 removed, 1 not confirmed");
    let corpa = tracker.only("CORPA-");
    let dropped = under(&corpa, "Dropped Values");
    assert!(dropped.contains("| Model Y | the end |"), "{dropped}");
    // Read once by the search, and that page is used for the re-check.
    let fetches = tracker.web.fetches();
    let own = fetches.iter().filter(|url| url.contains("y.example"));
    assert_eq!(own.count(), 1, "{fetches:?}");
}

#[tokio::test]
async fn test_deadline_during_rechecks_leaves_the_rest_not_confirmed() {
    let many: Vec<Page> = (0..9)
        .map(|n| page(&format!("p{n}.example/"), &format!("Model {n} is out.")))
        .collect();
    let mut tracker = Tracker::new(many.clone());
    tracker.flags = "--depth shallow --web-time 3";
    // Three pages for each search, so each needs a search of its own.
    let found_by = ["news", "price", "status"];
    let spread = |pages: Vec<Page>| -> Vec<Page> {
        let pages = pages.into_iter().enumerate();
        pages.map(|(n, p)| p.found_by(found_by[n / 3])).collect()
    };
    tracker.web = Arc::new(Web::new(spread(many.clone())));
    tracker.run().await.unwrap();
    assert_eq!(tracker.snapshot("2026-12-01").items.len(), 9);

    // Only the first is found. The rest take 2 seconds each, four at a time.
    let mut pages = many;
    for page in &mut pages[1..] {
        page.found_by = NEVER.into();
    }
    tracker.on(8, pages.clone());
    tracker.web = Arc::new(Web {
        slow: Duration::from_secs(2),
        ..Web::new(pages)
    });
    let outcome = tracker.run().await.unwrap();

    let headline = outcome.headline.unwrap();
    assert_eq!(headline, "0 added, 0 changed, 0 removed, 4 not confirmed");
    let snapshot = tracker.snapshot("2026-12-08");
    let unchecked = snapshot.items.iter().filter(|item| {
        let edition = item.last_checked.as_ref().map(ToString::to_string);
        edition.as_deref() == Some("2026-12-01")
    });
    let unchecked: Vec<&TrackItem> = unchecked.collect();
    assert_eq!(unchecked.len(), 4);
    assert!(unchecked.iter().all(|item| item.misses == 0));
    let update = tracker.update("2026-12-08");
    assert!(update.contains("not looked up this time"), "{update}");
    assert!(
        update.contains("4 earlier items were not looked up again"),
        "{update}"
    );
}

#[tokio::test]
async fn test_recheck_reads_an_items_own_page_even_when_it_is_older_than_the_span() {
    let mut tracker = Tracker::new(two_items());
    tracker.flags = "--age 7d";
    tracker.run().await.unwrap();
    tracker.on(20, two_items());
    let outcome = tracker.run().await.unwrap();

    // Both pages are of 1 December, before the span of the second run.
    let headline = outcome.headline.unwrap();
    assert_eq!(headline, "0 added, 0 changed, 0 removed, 0 not confirmed");
    assert_eq!(tracker.events.tally("re-checked"), Some(2));
    assert_eq!(tracker.events.state("Re-check"), StageState::Done);
}

#[tokio::test]
async fn test_recheck_searches_keep_to_the_span() {
    let mut tracker = Tracker::new(two_items());
    tracker.flags = "--age 7d";
    tracker.run().await.unwrap();
    // Found by the extra search only, and too old to be used.
    let old = page("old.example/", "Model Y was withdrawn.")
        .of(day(3))
        .found_by("Model Y");
    let fresh = page("x.example/", "Model X is out.").of(day(18));
    tracker.on(20, vec![fresh, old]);
    let outcome = tracker.run().await.unwrap();

    let headline = outcome.headline.unwrap();
    assert_eq!(headline, "0 added, 0 changed, 0 removed, 1 not confirmed");
    let searches = tracker.web.searches();
    let extra: Vec<&String> = searches.iter().filter(|q| q.contains("Model Y")).collect();
    assert_eq!(extra.len(), 1, "{searches:?}");
    assert!(extra[0].contains("after:2026-12-13"), "{extra:?}");
    assert!(
        tracker
            .web
            .fetches()
            .contains(&"https://old.example/".into())
    );
}

#[tokio::test]
async fn test_extra_search_finds_the_end_that_the_own_page_does_not_tell() {
    let mut tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    let own = page("y.example/", "Model Y is out.").found_by(NEVER);
    let news = page("news.example/", "Model Y was withdrawn.")
        .of(day(6))
        .found_by("Model Y");
    tracker.on(8, vec![two_items().remove(0), own, news]);
    let outcome = tracker.run().await.unwrap();
    let headline = outcome.headline.unwrap();
    assert_eq!(headline, "0 added, 0 changed, 1 removed, 0 not confirmed");
}

#[tokio::test]
async fn test_nothing_in_the_span_is_a_quiet_edition() {
    let mut tracker = Tracker::new(two_items());
    tracker.flags = "--age 7d";
    tracker.run().await.unwrap();
    tracker.on(20, two_items());
    tracker.run().await.expect("a quiet period is no failure");

    let update = tracker.update("2026-12-20");
    assert!(update.contains("No changes since"), "{update}");
    assert_eq!(tracker.events.tally("outside the time span"), Some(2));
    assert_eq!(tracker.events.tally("items found"), Some(0));
}

#[tokio::test]
async fn test_update_counts_the_span_from_its_own_start() {
    let mut tracker = Tracker::new(two_items());
    tracker.flags = "--age 7d";
    tracker.run().await.unwrap();
    let span = "Sources published from 2026-11-24 to 2026-12-01 (`--age 7d`).";
    let report = tracker.only("RESEARCH-");
    assert!(report.contains(span), "{report}");

    let new = page("z.example/", "Model Z is out.").of(day(14));
    tracker.on(20, vec![new]);
    tracker.run().await.unwrap();
    let span = "Sources published from 2026-12-13 to 2026-12-20 (`--age 7d`).";
    assert!(tracker.update("2026-12-20").contains(span));
    assert!(tracker.only("RESEARCH-").contains(span));
    let searches = tracker.web.searches();
    assert!(searches.iter().all(|q| q.contains("after:2026-12-13")));
    let items = tracker.snapshot("2026-12-20").items;
    assert_eq!(titles(&items), ["Model X", "Model Y", "Model Z"]);
}

#[tokio::test]
async fn test_unsearched_days_between_editions_are_stated() {
    let mut tracker = Tracker::new(two_items());
    tracker.flags = "--age 7d";
    tracker.run().await.unwrap();
    tracker.on(20, two_items()).run().await.unwrap();
    let update = tracker.update("2026-12-20");
    assert!(
        update.contains("Nothing published from 1 to 12 December was searched."),
        "{update}"
    );
    // The next one is within the span.
    tracker.on(22, two_items()).run().await.unwrap();
    assert!(!tracker.update("2026-12-22").contains("was searched"));
}

#[tokio::test]
async fn test_no_pages_fails_and_keeps_the_last_snapshot() {
    let mut tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    let report = tracker.only("RESEARCH-");
    tracker.on(8, Vec::new());
    tracker.web = Arc::new(Web {
        down: true,
        ..Web::default()
    });
    let error = tracker.run().await.unwrap_err().to_string();
    assert!(error.contains("no pages could be read"), "{error}");
    assert_eq!(tracker.files("SNAPSHOT-"), ["SNAPSHOT-2026-12-01.json"]);
    assert!(tracker.has_no("UPDATE-"));
    let body = |text: &str| text.split_once("## Items").unwrap().1.to_string();
    assert_eq!(body(&tracker.only("RESEARCH-")), body(&report));
    assert_eq!(tracker.events.state("Search"), StageState::Failed);
}

#[tokio::test]
async fn test_stop_writes_nothing() {
    for ask in [QUERIES, ITEMS, ONE_ITEM, SAME, WORDS] {
        let mut tracker = Tracker::new(two_items());
        tracker.run().await.unwrap();
        let report = tracker.only("RESEARCH-");
        // X has another price, and Y must be looked up again.
        let dearer = page("x.example/", "Model X is out.\nModel X price is $30.").of(day(7));
        let own = page("y.example/", "Model Y is out.").found_by(NEVER);
        tracker.on(8, vec![dearer, own]);
        let stops_on = Some((ask, tracker.cancel.clone()));
        tracker.with_model(Model {
            stops_on,
            ..Model::default()
        });
        let error = tracker.run().await.unwrap_err();
        assert!(matches!(error, ResearchError::Cancelled), "{ask}: {error}");
        assert!(!tracker.model.asks(ask).is_empty(), "{ask} was asked");
        assert_eq!(
            tracker.files("SNAPSHOT-"),
            ["SNAPSHOT-2026-12-01.json"],
            "{ask}"
        );
        assert!(tracker.has_no("UPDATE-"), "{ask}");
        let body = |text: &str| text.split_once("## Items").unwrap().1.to_string();
        assert_eq!(body(&tracker.only("RESEARCH-")), body(&report), "{ask}");
    }
}

#[tokio::test]
async fn test_failed_write_leaves_no_newsletter_without_a_snapshot() {
    let mut tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    // The companion of the report cannot be written: a folder has its name.
    let corpa = tracker.files("CORPA-").remove(0);
    let saved = tracker.item_dir().join(&corpa);
    std::fs::remove_file(&saved).unwrap();
    std::fs::create_dir_all(saved.join("in the way")).unwrap();
    tracker.on(8, two_items()).run().await.unwrap_err();
    assert!(tracker.has_no("UPDATE-"));
    assert_eq!(tracker.files("SNAPSHOT-"), ["SNAPSHOT-2026-12-01.json"]);
    assert_eq!(tracker.events.state("Write"), StageState::Failed);

    // The next run works again.
    std::fs::remove_dir_all(&saved).unwrap();
    tracker.on(9, two_items()).run().await.unwrap();
    assert_eq!(tracker.files("UPDATE-"), ["UPDATE-2026-12-09.md"]);
}

#[tokio::test]
async fn test_run_after_a_crash_before_the_snapshot_keeps_the_newsletter() {
    let mut tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    let left = tracker.item_dir().join("UPDATE-2026-12-08.md");
    std::fs::write(&left, "left by a crash").unwrap();
    tracker.on(8, two_items()).run().await.unwrap();
    assert_eq!(tracker.update("2026-12-08"), "left by a crash");
    let update = tracker.update("2026-12-08-2");
    assert!(update.contains("previous: 2026-12-01"), "{update}");
    assert_eq!(tracker.snapshot("2026-12-08-2").items.len(), 2);
}

#[tokio::test]
async fn test_second_run_the_same_day_keeps_both_editions() {
    let mut tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    tracker.on(8, two_items()).run().await.unwrap();
    let mut pages = two_items();
    pages.push(page("z.example/", "Model Z is out.").of(day(8)));
    tracker.on(8, pages).run().await.unwrap();

    assert_eq!(
        tracker.files("UPDATE-"),
        ["UPDATE-2026-12-08-2.md", "UPDATE-2026-12-08.md"]
    );
    assert_eq!(tracker.files("SNAPSHOT-").len(), 3);
    let second = tracker.update("2026-12-08-2");
    assert!(second.contains("previous: 2026-12-08\n"), "{second}");
    assert!(under(&second, "Added").contains("Model Z"), "{second}");
    assert!(
        second.contains(": 8 December 2026 (edition 2026-12-08-2)"),
        "{second}"
    );
}

/// The price of X in other words, and the status of Y really changed.
async fn two_changes(model: Model) -> (Tracker, RunOutcome) {
    let y = |status| format!("Model Y is out.\nModel Y status is {status}.");
    let mut tracker = Tracker::new(vec![
        page("x.example/", "Model X is out.\nModel X price is $20."),
        page("y.example/", &y("preview")),
    ]);
    tracker.run().await.unwrap();
    let x = "Model X is out.\nModel X price is from 20 USD.";
    tracker.on(
        8,
        vec![
            page("x.example/", x).of(day(7)),
            page("y.example/", &y("final")).of(day(7)),
        ],
    );
    tracker.with_model(model);
    let outcome = tracker.run().await.unwrap();
    (tracker, outcome)
}

#[tokio::test]
async fn test_meaning_check_can_only_remove_changes() {
    let (tracker, outcome) = two_changes(Model {
        // There are two lines, 0 and 1.
        same: Some(json!([0, 7, "x", {"added": "Model Z"}])),
        ..Model::default()
    })
    .await;
    let headline = outcome.headline.unwrap();
    assert_eq!(headline, "0 added, 1 changed, 0 removed, 0 not confirmed");
    let snapshot = tracker.snapshot("2026-12-08");
    assert_eq!(snapshot.items[0].details["price"].value, "$20");
    assert_eq!(snapshot.items[1].details["status"].value, "final");
    assert_eq!(tracker.model.asks(SAME).len(), 1, "one ask for all changes");
}

#[tokio::test]
async fn test_failed_meaning_check_keeps_the_changes_and_says_so() {
    let (tracker, outcome) = two_changes(Model {
        fails_on: Some(SAME),
        ..Model::default()
    })
    .await;
    let headline = outcome.headline.unwrap();
    assert_eq!(headline, "0 added, 2 changed, 0 removed, 0 not confirmed");
    let update = tracker.update("2026-12-08");
    assert!(update.contains("could not check whether"), "{update}");
}

#[tokio::test]
async fn test_model_words_that_count_or_claim_are_not_used() {
    let (tracker, _) = two_changes(Model {
        words: Some(json!({
            "title": "Five price cuts",
            "opening": "Forty models were removed. Pricing and availability are the theme.",
            "highlights": [
                {"entry": 1, "why": "It was withdrawn. Buyers <b>waited</b> for it."},
                {"entry": 1, "why": "Again."},
                {"entry": 9, "why": "Nobody knows it."},
            ],
        })),
        ..Model::default()
    })
    .await;
    let update = tracker.update("2026-12-08");
    assert!(
        update.contains("# What's new in AI models: 1 to 8 December 2026"),
        "{update}"
    );
    assert!(!update.contains("Forty") && !update.contains("withdrawn"));
    assert!(
        update.contains(
            "0 added, 2 changed, 0 removed, 0 not confirmed. Pricing and availability are the \
             theme."
        ),
        "{update}"
    );
    let highlight = "- Changed: Model Y (status was preview, now final). Buyers \\<b\\>waited";
    assert!(update.contains(highlight), "{update}");
    assert!(!update.contains("Again") && !update.contains("Nobody"));
}

#[tokio::test]
async fn test_newsletter_is_written_when_the_model_gives_no_words() {
    let (tracker, _) = two_changes(Model {
        fails_on: Some(WORDS),
        ..Model::default()
    })
    .await;
    let update = tracker.update("2026-12-08");
    assert!(update.contains("# What's new in AI models"), "{update}");
    assert!(update.contains("status from preview"), "{update}");
}

#[tokio::test]
async fn test_a_value_without_its_quote_is_dropped_and_counted() {
    struct Liar(Model);
    #[async_trait]
    impl AskModel for Liar {
        async fn complete(&self, system: &str, prompt: &str) -> anyhow::Result<String> {
            let reply = self.0.complete(system, prompt).await?;
            Ok(reply.replace("\"value\":\"$25\"", "\"value\":\"$99\""))
        }
    }
    let tracker = Tracker::new(two_items());
    let line = format!("/research create models \"{TOPIC}\" --type track");
    let mut req = ResearchRunRequest::from_invocation(&line).unwrap();
    req.search_max_retries = Some(0);
    let session = ResearchSession::new(
        ResearchManager::new(tracker.dir.path()),
        Some(WebGatherer::new(tracker.web.clone(), tracker.web.clone())),
        None,
        Arc::new(NoopAnalysisEngine),
    )
    .with_run_start(tracker.now)
    .with_recipe_model(Arc::new(Liar(Model::default())));
    let config = build_session_config(&req, None);
    let run = session.run("models", "AI models", &config, tracker.events.clone());
    run.await.unwrap();

    assert!(tracker.snapshot("2026-12-01").items[0].details.is_empty());
    let report = tracker.only("RESEARCH-");
    assert!(report.contains("1 statement was dropped"), "{report}");
    let corpa = tracker.only("CORPA-");
    assert!(
        under(&corpa, "Dropped Values").contains("price: $99"),
        "{corpa}"
    );
}

#[tokio::test]
async fn test_a_page_the_model_cannot_read_does_not_stop_the_run() {
    let mut tracker = Tracker::new(two_items());
    tracker.with_model(Model {
        fails_on: Some("Model Y is out."),
        ..Model::default()
    });
    tracker.run().await.expect("the other page counts");
    assert_eq!(tracker.snapshot("2026-12-01").items.len(), 1);
    let report = tracker.only("RESEARCH-");
    assert!(
        report.contains("Pages were skipped on: y.example"),
        "{report}"
    );
}

#[tokio::test]
async fn test_searches_are_built_when_the_model_gives_none() {
    let mut tracker = Tracker::new(two_items());
    tracker.flags = "--depth deep";
    tracker.with_model(Model {
        fails_on: Some(QUERIES),
        ..Model::default()
    });
    tracker.run().await.unwrap();
    let mut searches = tracker.web.searches();
    assert_eq!(searches.len(), 20, "{searches:?}");
    assert!(searches.iter().all(|query| query.contains(TOPIC)));
    searches.sort();
    searches.dedup();
    assert_eq!(searches.len(), 20);
}

#[tokio::test]
async fn test_pages_grow_with_depth() {
    let mut read = Vec::new();
    for flags in ["--depth shallow", "", "--depth deep"] {
        // Each search finds four pages of its own.
        let words = ["news", "model release", "price", "status", "latest"];
        let more = ["announced", "released", "update", "changes", "withdrawn"];
        let pages = words
            .iter()
            .chain(&more)
            .enumerate()
            .flat_map(|(at, word)| {
                (0..4).map(move |n| {
                    let body = format!("Model {at}{n} is out.");
                    page(&format!("p{at}.example/{n}"), &body).found_by(word)
                })
            });
        let mut tracker = Tracker::new(pages.collect());
        tracker.flags = flags;
        let outcome = tracker.run().await.unwrap();
        read.push(outcome.work.unwrap().pages);
    }
    assert!(read[0] < read[1] && read[1] < read[2], "{read:?}");
    assert_eq!(read[0], 15);
}

#[tokio::test]
async fn test_every_citation_has_its_row_and_its_file() {
    let mut tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    let mut pages = two_items();
    pages.push(page("z.example/", "Model Z is out.").of(day(7)));
    pages.remove(0);
    tracker.on(8, pages);
    let outcome = tracker.run().await.unwrap();

    let report = tracker.only("RESEARCH-");
    let rows = references(&report);
    assert_eq!(rows.len(), 3);
    assert_eq!(outcome.sources.len(), 3);
    for n in citations(&report) {
        assert!((1..=rows.len()).contains(&n), "[#{n}] in {report}");
    }
    for (at, url) in rows.iter().enumerate() {
        let saved = tracker.read(&format!("sources/web-{:02}.md", at + 1));
        assert!(saved.contains(url), "{url} is not in {saved}");
        assert_eq!(outcome.sources[at].path_or_url(), url);
    }
    let update = tracker.update("2026-12-08");
    let rows = references(&update);
    assert_eq!(citations(&update).first(), Some(&1));
    for n in citations(&update) {
        assert!((1..=rows.len()).contains(&n), "[#{n}] in {update}");
    }
}

#[tokio::test]
async fn test_url_cloak_holds_in_every_file() {
    let mut tracker = Tracker::new(two_items());
    tracker.flags = "--url-cloak";
    tracker.run().await.unwrap();
    let mut pages = two_items();
    pages.push(page("z.example/", "Model Z is out.").of(day(7)));
    tracker.on(8, pages).run().await.unwrap();
    for text in [
        tracker.only("RESEARCH-"),
        tracker.only("CORPA-"),
        tracker.update("2026-12-08"),
    ] {
        assert!(!text.contains("https://"), "{text}");
    }
    assert!(tracker.update("2026-12-08").contains("hxxps://z[.]example"));
}
