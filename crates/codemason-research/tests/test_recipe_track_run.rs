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
    title: String,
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
        title: "AI models".into(),
        published_at: Some(day(1)),
    }
}

impl Page {
    fn of(mut self, date: DateTime<Utc>) -> Self {
        self.published_at = Some(date);
        self
    }

    fn titled(mut self, title: &str) -> Self {
        self.title = title.into();
        self
    }

    fn found_by(mut self, text: &str) -> Self {
        self.found_by = text.into();
        self
    }
}

/// A page that no search finds: it can only be read at its own address.
const NEVER: &str = "(not found by any search)";

/// A page that takes longer than any run in these tests has.
const STUCK: &str = "https://stuck.example/";

#[derive(Default)]
struct Web {
    pages: Vec<Page>,
    /// Every search fails.
    down: bool,
    /// How long a page that no search finds takes.
    slow: Duration,
    /// How long a search takes, but for the first one the model suggests.
    slow_search: Duration,
    /// A search whose query holds this fails.
    broken: Option<&'static str>,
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
        if self.broken.is_some_and(|text| query.contains(text)) {
            anyhow::bail!("this search is down");
        }
        if !query.starts_with("AI models news") {
            tokio::time::sleep(self.slow_search).await;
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
        if url == STUCK {
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
        if page.found_by == NEVER {
            tokio::time::sleep(self.slow).await;
        }
        let filler = "More about AI models and the news of the day. ".repeat(12);
        Ok(WebFetchedPage {
            published_at: page.published_at,
            url: url.into(),
            title: page.title.clone(),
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
const PICKS: &str = "entries that matter most";
const SITES: &str = "Sort each website";
const MERGES: &str = "name the same thing";

/// Reads the pages as a careful model would. An item is a line "X is out.", its
/// details are lines "X price is V.", and "X was withdrawn." ends it.
#[derive(Default)]
struct Model {
    /// What it reports for a page that holds the text, in place of reading it.
    reports: Vec<(&'static str, Value)>,
    /// The titles it says name the same thing, by group.
    merges: Vec<Vec<&'static str>>,
    /// Claims that this item ended, with words that no page has.
    invents_end_of: Option<&'static str>,
    /// The reply to the meaning check.
    same: Option<Value>,
    /// The entries of the newsletter that matter most.
    picks: Option<Value>,
    /// An ask whose prompt holds this fails.
    fails_on: Option<&'static str>,
    /// Write this file when it is asked for the main news.
    writes: Option<PathBuf>,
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
        } else if prompt.contains(PICKS) {
            self.picks.clone().unwrap_or_else(|| json!([]))
        } else if prompt.contains(MERGES) {
            let number = |title: &&str| {
                let line = |line: &&str| line.split_once(": ").is_some_and(|(_, t)| t == *title);
                let line = prompt.lines().find(line).expect(title);
                line.split_once(": ").unwrap().0.parse::<usize>().unwrap()
            };
            let groups = self.merges.iter();
            groups
                .map(|group| group.iter().map(number).collect::<Vec<_>>())
                .collect()
        } else if prompt.contains(ITEMS) || prompt.contains(ONE_ITEM) {
            self.items(prompt)
        } else if prompt.contains(SITES) {
            json!([])
        } else {
            panic!("an unscripted ask: {prompt}")
        }
    }

    fn items(&self, prompt: &str) -> Value {
        let (tracker, page) = prompt.split_once("The page:").unwrap();
        if let Some((_, reply)) = self.reports.iter().find(|(text, _)| page.contains(text)) {
            return reply.clone();
        }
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
        if let Some(path) = self.writes.as_ref().filter(|_| prompt.contains(PICKS)) {
            std::fs::write(path, "{}")?;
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

    /// The sentences told since the stages were last named, which clears them.
    fn notes(&self) -> Vec<String> {
        let mut notes = Vec::new();
        for event in self.0.lock().unwrap().iter() {
            match event {
                RecipeEvent::Stages { .. } => notes.clear(),
                RecipeEvent::Note { text } => notes.push(text.clone()),
                _ => {}
            }
        }
        notes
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
    assert_eq!(
        tracker.events.notes(),
        ["A tracker records 5 details, so these were left out: f."]
    );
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
    assert_eq!(
        tracker.events.notes(),
        ["A tracker records 5 details, so these were left out: d."]
    );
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
    assert!(tracker.model.asks(PICKS).is_empty(), "nothing to write");
    assert_eq!(tracker.events.state("Re-check"), StageState::Skipped);
    assert_eq!(
        tracker.events.opens().as_deref(),
        Some("UPDATE-2026-12-08.md")
    );
}

/// A schedule alerts from this file, never from "the newest" one.
#[tokio::test]
async fn test_outcome_names_the_newsletter_of_its_own_run() {
    let mut tracker = Tracker::new(two_items());
    assert_eq!(tracker.run().await.unwrap().recipe_file, None);
    for (date, file) in [
        (8, "UPDATE-2026-12-08.md"),
        (8, "UPDATE-2026-12-08-2.md"),
        (9, "UPDATE-2026-12-09.md"),
    ] {
        let outcome = tracker.on(date, two_items()).run().await.unwrap();
        assert_eq!(outcome.recipe_file, Some(tracker.item_dir().join(file)));
    }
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
    for ask in [QUERIES, ITEMS, ONE_ITEM, MERGES, SAME, PICKS] {
        let mut tracker = Tracker::new(two_items());
        tracker.run().await.unwrap();
        let report = tracker.only("RESEARCH-");
        // X has another price, and Y must be looked up again.
        let dearer = page("x.example/", "Model X is out.\nModel X price is $30.").of(day(7));
        let own = page("y.example/", "Model Y is out.").found_by(NEVER);
        let new = page("z.example/", "Model Z is out.").of(day(7));
        tracker.on(8, vec![dearer, own, new]);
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

/// The changes left when X's price goes from `before` to `after` and the model
/// says that both hold.
async fn both_hold(before: &str, after: &str) -> (Tracker, String) {
    let x = |price| format!("Model X is out.\nModel X price is {price}.");
    let mut tracker = Tracker::new(vec![page("x.example/", &x(before))]);
    tracker.run().await.unwrap();
    tracker.on(8, vec![page("x.example/", &x(after)).of(day(7))]);
    tracker.with_model(Model {
        same: Some(json!([0])),
        ..Model::default()
    });
    let headline = tracker.run().await.unwrap().headline.unwrap();
    (tracker, headline)
}

#[tokio::test]
async fn test_values_without_a_number_in_common_stay_a_change() {
    for (before, after, changed) in [
        ("7,500", "9,000", 1),
        ("March 2027", "31 March 2027", 0),
        ("free for some, others get a loan", "available to all", 0),
        ("free", "20 USD", 0),
        ("7.5k", "7,500", 0),
        ("5 million", "5,000,000", 0),
        ("26 thousand", "26,000 GBP", 0),
        ("1 April", "01 April", 0),
        ("7.5k", "9,000", 1),
    ] {
        let (_, headline) = both_hold(before, after).await;
        let wanted = format!("0 added, {changed} changed, 0 removed, 0 not confirmed");
        assert_eq!(headline, wanted, "{before} to {after}");
    }
}

#[tokio::test]
async fn test_the_meaning_check_asks_whether_both_values_can_hold() {
    let (tracker, _) = both_hold("March 2027", "31 March 2027").await;
    let ask = &tracker.model.asks(SAME)[0];
    for part in [
        "can both be true",
        "more detail",
        "another part",
        "in doubt",
    ] {
        assert!(ask.contains(part), "{part} is missing: {ask}");
    }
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

/// X has another price, Y was withdrawn, Z is new, and W is new and has ended.
async fn four_entries(model: Model) -> String {
    let mut tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    tracker.on(
        8,
        vec![
            page("z.example/", "Model Z is out.").of(day(7)),
            page("x.example/", "Model X is out.\nModel X price is $30.").of(day(7)),
            page(
                "w.example/",
                "Model W was withdrawn.\nModel Y was withdrawn.",
            )
            .of(day(7)),
        ],
    );
    tracker.with_model(model).run().await.unwrap();
    tracker.update("2026-12-08")
}

/// The list between the opening and the first section.
fn highlights(update: &str) -> Vec<&str> {
    let top = update.split("\n## Added").next().unwrap();
    top.lines().filter_map(|l| l.strip_prefix("- ")).collect()
}

const ALL_FACTS: [&str; 4] = [
    "Model Y was withdrawn.",
    "Model X changed: price from $25 to $30.",
    "Model Z was added.",
    "Model W was added, and has already been withdrawn.",
];

#[tokio::test]
async fn test_model_only_picks_the_highlights() {
    let picks = json!([3, "1", 3, 99, {"why": "Forty models are gone for good."}, 0, 2]);
    let update = four_entries(Model {
        picks: Some(picks),
        ..Model::default()
    })
    .await;
    assert_eq!(
        highlights(&update),
        [ALL_FACTS[3], ALL_FACTS[1], ALL_FACTS[0]]
    );
    let opening = format!(
        "Since the edition of 2026-12-01: 2 added, 1 changed, 1 removed, 0 not confirmed. The \
         main news: {}",
        ALL_FACTS[3]
    );
    assert!(update.contains(&opening), "{update}");
    assert!(update.contains("# What's new in AI models: 1 to 8 December 2026"));
    assert!(!update.contains("Forty"), "{update}");
}

#[tokio::test]
async fn test_code_picks_removed_then_changed_then_added_when_the_model_does_not() {
    for model in [
        Model {
            fails_on: Some(PICKS),
            ..Model::default()
        },
        Model {
            picks: Some(json!([77])),
            ..Model::default()
        },
    ] {
        let update = four_entries(model).await;
        assert_eq!(highlights(&update), ALL_FACTS[..3]);
    }
}

// --- what a quote is about -------------------------------------------------

/// Run a later edition in which the news page `body`, with the title `title`,
/// is read as `reply`. Both items are still on their own pages.
async fn news(title: &str, body: &str, reply: Value) -> (Tracker, RunOutcome) {
    let mut tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    let news = page("news.example/", body).of(day(7)).titled(title);
    let mut pages = vec![news];
    pages.extend(two_items());
    // Only the news page is read as scripted.
    pages[0].body.push_str("\n(news)");
    tracker.on(8, pages).with_model(Model {
        reports: vec![("(news)", reply)],
        ..Model::default()
    });
    let outcome = tracker.run().await.unwrap();
    (tracker, outcome)
}

fn reported(title: &str, quote: &str, details: Value, ended: Value) -> Value {
    json!({"title": title, "same_as": null, "quote": quote, "details": details, "ended": ended})
}

fn withdrawn(quote: &str) -> Value {
    json!({"how": "withdrawn", "quote": quote})
}

#[tokio::test]
async fn test_quote_about_another_item_does_not_end_this_one() {
    let body = "Model X is out.\nModel Y was withdrawn.";
    let reply = json!([reported(
        "Model X",
        "Model X is out.",
        json!([]),
        withdrawn("Model Y was withdrawn.")
    )]);
    let (tracker, outcome) = news("AI news", body, reply).await;
    let headline = outcome.headline.unwrap();
    assert_eq!(headline, "0 added, 0 changed, 0 removed, 0 not confirmed");
    let corpa = tracker.only("CORPA-");
    let dropped = under(&corpa, "Dropped Values");
    assert!(dropped.contains("| Model X | the end |"), "{dropped}");
}

#[tokio::test]
async fn test_quote_about_another_item_does_not_change_or_confirm_this_one() {
    let body = "Model X and others.\nModel Y price is $30.\nModel Q price is $40.";
    let price = |quote| json!([{"detail": 0, "value": "$30", "quote": quote}]);
    // Q is not an earlier item, but the same reply reports it.
    let reply = json!([
        reported(
            "Model X",
            "Model X and others.",
            price("Model Y price is $30."),
            Value::Null
        ),
        reported("Model Q", "Model Q price is $40.", json!([]), Value::Null),
        reported("Model Y", "Model Q price is $40.", json!([]), Value::Null),
    ]);
    let (tracker, outcome) = news("AI news", body, reply).await;
    let headline = outcome.headline.unwrap();
    assert_eq!(headline, "1 added, 0 changed, 0 removed, 0 not confirmed");
    let corpa = tracker.only("CORPA-");
    let dropped = under(&corpa, "Dropped Values");
    assert!(dropped.contains("| Model X | price: $30 |"), "{dropped}");
    assert!(dropped.contains("| Model Y | the item |"), "{dropped}");
}

#[tokio::test]
async fn test_end_quote_without_a_name_needs_a_page_about_the_item() {
    let reply = || {
        json!([reported(
            "Model X",
            "",
            json!([]),
            withdrawn("It was withdrawn.")
        )])
    };
    let removed = [
        ("AI news", 0),
        ("Model X: the end", 1),
        ("Model X and Model Y", 0),
        ("Model Y", 0),
    ];
    for (title, removed) in removed {
        let (_, outcome) = news(title, "It was withdrawn.", reply()).await;
        let headline = outcome.headline.unwrap();
        let wanted = format!("0 added, 0 changed, {removed} removed, 0 not confirmed");
        assert_eq!(headline, wanted, "{title}");
    }
}

/// Look Y up again on its own page, which has `title` and `body`. The model
/// says it was withdrawn, with a quote that names no item.
async fn own_page_says(title: &str, body: &str) -> (Tracker, RunOutcome) {
    let quote = "It was withdrawn last week.";
    let reply = json!([reported("Model Y", "", json!([]), withdrawn(quote))]);
    let mut tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    let own = page("y.example/", body).of(day(5)).titled(title);
    tracker.on(8, vec![two_items().remove(0), own.found_by(NEVER)]);
    tracker.with_model(Model {
        reports: vec![(quote, reply)],
        ..Model::default()
    });
    let outcome = tracker.run().await.unwrap();
    (tracker, outcome)
}

#[tokio::test]
async fn test_end_quote_without_a_name_needs_a_fitting_title_on_the_own_page_too() {
    let end = "It was withdrawn last week.";
    let round_up = format!("Model Y and others.\nModel Q had a short life. {end}");
    for (title, body, removed) in [
        ("AI news", round_up.as_str(), 0),
        ("Model X is gone", end, 0),
        ("Model Y is gone", end, 1),
    ] {
        let (tracker, outcome) = own_page_says(title, body).await;
        let headline = outcome.headline.unwrap();
        let wanted = format!(
            "0 added, 0 changed, {removed} removed, {} not confirmed",
            1 - removed
        );
        assert_eq!(headline, wanted, "{title}");
        let corpa = tracker.only("CORPA-");
        let dropped = under(&corpa, "Dropped Values").contains("| Model Y | the end |");
        assert_eq!(dropped, removed == 0, "{title}");
    }
}

/// The words of a page about Y, and whether they say on 8 December 2026 that it
/// has ended. A day not reached yet is no end.
const ENDS: [(&str, bool); 14] = [
    ("Model Y closes on 9 December 2026.", false),
    ("Model Y closes on 31 Dec. 2026.", false),
    ("Model Y closes on December 31st, 2026.", false),
    ("Model Y closes on the 1st of January 2027.", false),
    ("Model Y closes on 2026-12-31.", false),
    ("Model Y closes on 31/12/2026.", false),
    ("Model Y closes in January 2027.", false),
    ("Model Y closed on 8 December 2026.", true),
    ("Model Y closed on 2 December 2026.", true),
    // This month has begun.
    ("Model Y closed in December 2026.", true),
    (
        "Model Y closed on 1 December 2026, with payments until 31 January 2027.",
        true,
    ),
    // No date, or none with a year.
    ("Model Y was closed.", true),
    ("Model Y closed on 31 December.", true),
    ("Model Y closed on 31 February 2027.", true),
];

/// The item Y as the model reads it from a page that holds `quote`, for an end.
fn closed(title: &str, quote: &str) -> Value {
    let ended = json!({"how": "ended", "quote": quote});
    json!([reported(title, "", json!([]), ended)])
}

/// Run on 8 December, when only `end` says something of Y.
async fn end_of_y(quote: &'static str, end: Page) -> (Tracker, String) {
    let mut tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    tracker.on(8, vec![two_items().remove(0), end]);
    tracker.with_model(Model {
        reports: vec![(quote, closed("Model Y", quote))],
        ..Model::default()
    });
    let headline = tracker.run().await.unwrap().headline.unwrap();
    (tracker, headline)
}

#[tokio::test]
async fn test_an_end_on_a_later_day_is_no_end() {
    let mut wrong = Vec::new();
    for (quote, ended) in ENDS {
        let searched = page("news.example/", quote).of(day(7));
        let own_page = page("y.example/", quote).of(day(7)).found_by(NEVER);
        for (way, end) in [("search", searched), ("re-check", own_page)] {
            let (tracker, headline) = end_of_y(quote, end).await;
            let removed = u32::from(ended);
            let wanted = format!("0 added, 0 changed, {removed} removed, 0 not confirmed");
            let item = &tracker.snapshot("2026-12-08").items[1];
            let confirmed = item.last_confirmed.to_string() == "2026-12-08";
            if headline != wanted || item.ended != ended || confirmed == ended {
                wrong.push(format!("{way}: {quote} {headline}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The page Q is newer than the one that announces the end, and reports the item
/// as live. That does not hold back the end once its day is reached, and nor does
/// it bring the item back later. A page that is newer than the end does.
#[tokio::test]
async fn test_an_announced_end_is_removed_once_its_day_is_reached() {
    let quote = "Following the closure of the Energy Company Obligation (ECO4) scheme on 31 \
                 December 2026";
    let december = |day: u32| Utc.with_ymd_and_hms(2026, 12, day, 9, 0, 0).unwrap();
    let january = |day: u32| Utc.with_ymd_and_hms(2027, 1, day, 9, 0, 0).unwrap();
    let stated = Some(json!("2026-12-31"));
    let mut tracker = Tracker::new(vec![page("eco.example/", "ECO4 is out.")]);
    tracker.run().await.unwrap();
    for (now, live_on, wanted) in [
        (december(24), None, "0 added, 0 changed, 0 removed"),
        (december(28), Some(day(28)), "0 added, 0 changed, 0 removed"),
        (december(31), None, "0 added, 0 changed, 1 removed"),
        (january(2), Some(day(28)), "0 added, 0 changed, 0 removed"),
        (
            january(5),
            Some(january(4)),
            "0 added, 1 changed, 0 removed",
        ),
    ] {
        // In January only Q and the newer page are found.
        let mut pages = Vec::new();
        if now < january(1) {
            pages.push(page("news.example/", quote).of(day(20)));
        }
        pages.extend(live_on.map(|day| page("q.example/", "ECO4 is out.").of(day)));
        tracker.on(1, pages);
        tracker.now = now;
        tracker.with_model(Model {
            reports: vec![(quote, closed_on("ECO4", quote, stated.clone()))],
            ..Model::default()
        });
        let headline = tracker.run().await.unwrap().headline.unwrap();
        assert_eq!(headline, format!("{wanted}, 0 not confirmed"), "{now}");
        let ask = &tracker.model.asks(ITEMS)[0];
        assert!(ask.contains(&now.format("%Y-%m-%d").to_string()), "{ask}");
        assert!(ask.contains("later day is no end"), "{ask}");
    }
}

/// An edition of `first` and one of `second`. Both find `end`, a page about Y
/// without a date, and the second also a page of `live_on` that Y is out. The
/// headline of the second, and whether it overruled the end.
async fn end_without_a_date(
    [first, second]: [DateTime<Utc>; 2],
    (end, day_of_end): (&'static str, &str),
    live_on: DateTime<Utc>,
) -> (String, bool) {
    let mut tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    let mut headline = String::new();
    for now in [first, second] {
        let mut undated = page("news.example/", end);
        undated.published_at = None;
        let mut pages = vec![two_items().remove(0), undated];
        if now == second {
            pages.push(page("q.example/", "Model Y is out.").of(live_on));
        }
        tracker.on(1, pages).now = now;
        tracker.with_model(Model {
            reports: vec![(end, closed_on("Model Y", end, Some(json!(day_of_end))))],
            ..Model::default()
        });
        headline = tracker.run().await.unwrap().headline.unwrap();
    }
    let last = tracker.snapshot(&second.format("%Y-%m-%d").to_string());
    (headline, !last.items[1].overruled_endings.is_empty())
}

#[tokio::test]
async fn test_a_live_page_from_before_the_end_day_does_not_overrule_an_end_without_a_date() {
    let january = |day: u32| Utc.with_ymd_and_hms(2027, 1, day, 0, 0, 0).unwrap();
    let end = ("Model Y closes on 31 December 2026.", "2026-12-31");
    let removed = "0 added, 0 changed, 1 removed, 0 not confirmed";
    let live = "0 added, 0 changed, 0 removed, 0 not confirmed";
    for (live_on, wanted, overruled) in [
        (day(28), removed, false),
        (day(31), removed, false),
        (january(1), live, true),
    ] {
        let found = end_without_a_date([day(24), january(2)], end, live_on).await;
        assert_eq!(found, (wanted.to_string(), overruled), "{live_on}");
    }
}

/// The end is found for the first time in the second edition: it has a day, but
/// a live page from after that day and before the last edition is no news.
#[tokio::test]
async fn test_a_live_page_from_before_the_last_edition_does_not_hide_an_end_without_a_date() {
    let quote = "Model Y closed on 1 December 2026.";
    let mut end = page("news.example/", quote);
    end.published_at = None;
    let mut tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    tracker.on(8, two_items()).run().await.unwrap();
    let live = page("y.example/", "Model Y is out.").of(day(5));
    tracker.on(15, vec![two_items().remove(0), live, end]);
    tracker.with_model(Model {
        reports: vec![(
            quote,
            closed_on("Model Y", quote, Some(json!("2026-12-01"))),
        )],
        ..Model::default()
    });
    let headline = tracker.run().await.unwrap().headline.unwrap();
    assert_eq!(headline, "0 added, 0 changed, 1 removed, 0 not confirmed");
}

#[tokio::test]
async fn test_a_new_item_with_an_announced_end_is_live() {
    let quote = "Model Z closes on 31 December 2026.";
    let (tracker, outcome) = news("AI news", quote, closed("Model Z", quote)).await;
    let headline = outcome.headline.unwrap();
    assert_eq!(headline, "1 added, 0 changed, 0 removed, 0 not confirmed");
    let items = tracker.snapshot("2026-12-08").items;
    assert!(!items[2].ended);
    assert_eq!(items[2].evidence[0].value, "Model Z");
    assert_eq!(items[2].evidence[0].quote, quote);
    let update = tracker.update("2026-12-08");
    assert!(!update.contains("already"), "{update}");
}

/// Also one that an earlier run took for ended too soon.
#[tokio::test]
async fn test_an_announced_end_does_not_bring_an_ended_item_back() {
    let (mut tracker, _) = end_of_y(
        "Model Y was closed.",
        page("news.example/", "Model Y was closed.").of(day(7)),
    )
    .await;
    let before = tracker.snapshot("2026-12-08").items[1].ending.clone();
    let quote = "Model Y closes on 31 December 2026.";
    let news = page("news.example/", quote).of(day(12));
    tracker.on(15, vec![two_items().remove(0), news]);
    tracker.with_model(Model {
        reports: vec![(quote, closed("Model Y", quote))],
        ..Model::default()
    });
    let headline = tracker.run().await.unwrap().headline.unwrap();
    assert_eq!(headline, "0 added, 0 changed, 0 removed, 0 not confirmed");
    let item = &tracker.snapshot("2026-12-15").items[1];
    assert!(item.ended);
    assert_eq!(item.ending, before);
}

/// What a page says on 24 December 2026 about the end of Y, the day of that end
/// in the model's reply, and whether Y has ended.
fn stated_ends() -> Vec<(&'static str, Option<Value>, bool)> {
    let support = "Model Y has been discontinued, with support until 31 December 2027.";
    let replaced = "Model Y has been replaced by Model Z, on sale from 15 January 2027.";
    let cancelled = "The Model Y conference on 14 March 2027 has been cancelled.";
    let span = "Model Y runs from 1 April 2022 to 31 December 2026.";
    let day = |day: &str| Some(json!(day));
    vec![
        // The other days in the quote do not matter.
        (support, day(""), true),
        (support, Some(Value::Null), true),
        (replaced, day(""), true),
        (cancelled, day(" "), true),
        (
            "Model Y closed on 1 December, with payments until 31 January 2027.",
            day("2026-12-01"),
            true,
        ),
        (span, day("2026-12-31"), false),
        // The page need not give the year.
        ("Model Y closes on 31 December.", day("2026-12-31"), false),
        ("Model Y closes on December 31st.", day("2026-12"), false),
        // Of a month without a day all must be later.
        ("Model Y closes in January.", day("2027-01"), false),
        ("Model Y closes in January.", day("2027-01-31"), false),
        ("Model Y closed in December.", day("2026-12"), true),
        ("Model Y closed in December.", day("2026-12-31"), false),
        (
            "Model Y closes at the end of December 2026.",
            day("2026-12-31"),
            false,
        ),
        ("Model Y closed early in December.", day("2026-12-05"), true),
        // Without a day to go by: only later dates in the quote are no end.
        (support, None, false),
        (support, day("soon"), false),
        (support, day("2027-13-45"), false),
        (support, Some(json!(20_271_231)), false),
        (span, None, true),
        // As without one: the quote does not name this day.
        (support, day("2026-12-20"), false),
        (
            "Model Y closed on 31 December 2025.",
            day("2026-12-31"),
            true,
        ),
        ("Model Y was closed.", day("2027-01-05"), true),
    ]
}

/// The item `title` as [`closed`] gives it, with the day of the end.
fn closed_on(title: &str, quote: &str, day: Option<Value>) -> Value {
    let mut reply = closed(title, quote);
    if let Some(day) = day {
        reply[0]["ended"]["day"] = day;
    }
    reply
}

#[tokio::test]
async fn test_the_day_of_the_end_decides_and_not_other_days_in_the_quote() {
    let mut wrong = Vec::new();
    for (quote, day_of_end, ended) in stated_ends() {
        let mut tracker = Tracker::new(two_items());
        tracker.run().await.unwrap();
        let news = page("news.example/", quote).of(day(20));
        tracker.on(24, vec![two_items().remove(0), news]);
        tracker.with_model(Model {
            reports: vec![(quote, closed_on("Model Y", quote, day_of_end.clone()))],
            ..Model::default()
        });
        let headline = tracker.run().await.unwrap().headline.unwrap();
        let removed = u32::from(ended);
        let wanted = format!("0 added, 0 changed, {removed} removed, 0 not confirmed");
        if headline != wanted {
            wrong.push(format!("{day_of_end:?}: {quote} {headline}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[tokio::test]
async fn test_a_refused_end_is_listed_and_not_counted_as_dropped() {
    let quote = "Model Y closes on 31 December 2026.";
    let searched = page("news.example/", quote).of(day(7));
    let own_page = page("y.example/", quote).of(day(7)).found_by(NEVER);
    for end in [searched, own_page] {
        let site = end.url.trim_start_matches("https://").to_string();
        let (tracker, _) = end_of_y(quote, end).await;
        let corpa = tracker.only("CORPA-");
        let dropped = under(&corpa, "Dropped Values");
        let line = format!("| Model Y | the end, not before 2026-12-31: \"{quote}\" | ");
        let (_, url) = dropped.split_once(&line).expect(dropped);
        assert!(url.lines().next().unwrap().contains(&site), "{dropped}");
        let update = tracker.update("2026-12-08");
        assert!(!update.contains("dropped"), "{update}");
    }
}

/// Another page says that Y has ended: an older one, or one without a date.
#[tokio::test]
async fn test_an_announced_end_does_not_overrule_an_end() {
    let (over, announced) = ("Model Y was closed.", "Model Y closes on 31 December 2026.");
    for published_at in [Some(day(10)), None] {
        let mut end = page("end.example/", over);
        end.published_at = published_at;
        let news = page("news.example/", announced).of(day(20));
        let mut tracker = Tracker::new(two_items());
        tracker.run().await.unwrap();
        tracker.on(24, vec![two_items().remove(0), news, end]);
        tracker.with_model(Model {
            reports: vec![
                (over, closed("Model Y", over)),
                (announced, closed("Model Y", announced)),
            ],
            ..Model::default()
        });
        let headline = tracker.run().await.unwrap().headline.unwrap();
        let wanted = "0 added, 0 changed, 1 removed, 0 not confirmed";
        assert_eq!(headline, wanted, "{published_at:?}");
    }
}

/// The page has another name for Y, which only the check for other names joins
/// to it.
#[tokio::test]
async fn test_an_announced_end_under_another_name_does_not_bring_an_ended_item_back() {
    let over = "Model Y was closed.";
    let (mut tracker, _) = end_of_y(over, page("news.example/", over).of(day(7))).await;
    let quote = "Yonder closes on 31 December 2026.";
    let news = page("late.example/", quote).of(day(12));
    tracker.on(15, vec![two_items().remove(0), news]);
    tracker.with_model(Model {
        reports: vec![(quote, closed("Yonder", quote))],
        merges: vec![vec!["Model Y", "Yonder"]],
        ..Model::default()
    });
    let headline = tracker.run().await.unwrap().headline.unwrap();
    assert_eq!(headline, "0 added, 0 changed, 0 removed, 0 not confirmed");
    assert!(tracker.snapshot("2026-12-15").items[1].ended);
}

#[tokio::test]
async fn test_model_is_told_how_to_quote_an_end_and_what_is_another_item() {
    let mut tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    let new = page("z.example/", "Model Z is out.");
    tracker.on(8, vec![two_items().remove(0), new]);
    let own = page("y.example/", "Model Y is out.").found_by(NEVER);
    Arc::get_mut(&mut tracker.web).unwrap().pages.push(own);
    tracker.run().await.unwrap();
    for ask in [ITEMS, ONE_ITEM] {
        let asks = tracker.model.asks(ask);
        assert!(asks[0].contains("must include the item's own name"));
        assert!(asks[0].contains("join neighbouring sentences"));
        assert!(asks[0].contains("other days are not the day of the end"));
    }
    for ask in [ITEMS, ONE_ITEM, MERGES] {
        let asks = tracker.model.asks(ask);
        assert!(asks[0].contains("\"GPT-5 mini\" is not \"GPT-5\""), "{ask}");
        assert!(asks[0].contains("not sure"), "{ask}");
    }
}

#[tokio::test]
async fn test_own_page_about_another_item_does_not_end_this_one() {
    // X is an earlier item that the question about Y does not list.
    let reply = json!([reported(
        "Model Y",
        "",
        json!([]),
        withdrawn("Model X was withdrawn.")
    )]);
    let mut tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    let own = page("y.example/", "Model X was withdrawn.")
        .of(day(5))
        .found_by(NEVER);
    tracker.on(8, vec![two_items().remove(0), own]);
    tracker.with_model(Model {
        reports: vec![("Model X was withdrawn.", reply)],
        ..Model::default()
    });
    let outcome = tracker.run().await.unwrap();
    let headline = outcome.headline.unwrap();
    assert_eq!(headline, "0 added, 0 changed, 0 removed, 1 not confirmed");
}

#[tokio::test]
async fn test_end_of_a_later_version_does_not_end_this_one() {
    let mut tracker = Tracker::new(vec![page("first.example/", "GPT-5 is out.")]);
    tracker.run().await.unwrap();
    let end = withdrawn("GPT-5.1 was withdrawn.");
    let reply = json!([reported("GPT-5", "", json!([]), end)]);
    let news = page("news.example/", "GPT-5.1 was withdrawn.");
    tracker.on(8, vec![news]).with_model(Model {
        reports: vec![("GPT-5.1", reply)],
        ..Model::default()
    });
    tracker.run().await.unwrap();
    assert!(!tracker.snapshot("2026-12-08").items[0].ended);
}

#[tokio::test]
async fn test_empty_end_is_no_claim() {
    for ended in [
        json!({"how": null, "quote": null}),
        json!({"how": "", "quote": ""}),
        json!({"how": "none", "quote": "Model X is out."}),
        json!({}),
        json!(false),
        json!("no"),
    ] {
        let reply = json!([reported(
            "Model Z",
            "Model Z is out.",
            json!([]),
            ended.clone()
        )]);
        let (tracker, _) = news("AI news", "Model Z is out.\nModel X is out.", reply).await;
        let items = tracker.snapshot("2026-12-08").items;
        assert_eq!(titles(&items), ["Model X", "Model Y", "Model Z"], "{ended}");
        assert!(!items[2].ended, "{ended}");
    }
}

// --- one item under two titles ---------------------------------------------

/// A later edition with `pages`, in which the model gives `merges`. The first
/// one has the item `first`.
async fn merged(first: &str, pages: Vec<Page>, merges: Vec<Vec<&'static str>>) -> Tracker {
    let mut tracker = Tracker::new(vec![page("first.example/", &format!("{first} is out."))]);
    tracker.run().await.unwrap();
    tracker.on(8, pages).with_model(Model {
        merges,
        ..Model::default()
    });
    tracker.run().await.unwrap();
    tracker
}

/// Pages on sites of their own, each with one item.
fn one_each(titles: &[&str]) -> Vec<Page> {
    let pages = titles.iter().enumerate();
    pages
        .map(|(n, title)| page(&format!("n{n}.example/"), &format!("{title} is out.")))
        .collect()
}

#[tokio::test]
async fn test_two_wordings_of_an_earlier_item_are_one_item() {
    let tracker = merged(
        "Acme Model X",
        one_each(&["Acme Model X", "Model X by Acme"]),
        vec![vec!["Acme Model X", "Model X by Acme"]],
    )
    .await;
    let items = tracker.snapshot("2026-12-08").items;
    assert_eq!(titles(&items), ["Acme Model X"]);
    assert_eq!(items[0].evidence.len(), 3);
    let corpa = tracker.only("CORPA-");
    let merges = under(&corpa, "Merged Titles");
    assert!(
        merges.contains("| Model X by Acme | Acme Model X |"),
        "{merges}"
    );
    assert_eq!(tracker.model.asks(MERGES).len(), 1);
}

#[tokio::test]
async fn test_two_wordings_of_a_new_item_are_one_item() {
    let tracker = merged(
        "Model Q",
        one_each(&["Model Q", "Opus", "Claude Opus 5.6"]),
        vec![vec!["Claude Opus 5.6", "Opus"]],
    )
    .await;
    let items = tracker.snapshot("2026-12-08").items;
    assert_eq!(titles(&items), ["Model Q", "Opus"]);
    let corpa = tracker.only("CORPA-");
    assert!(under(&corpa, "Merged Titles").contains("| Claude Opus 5.6 | Opus |"));
}

#[tokio::test]
async fn test_versions_are_never_merged() {
    let new = ["GPT-5.1", "GPT-4o", "GPT 6", "OpenAI GPT"];
    for group in [
        vec!["GPT-5", "GPT-5.1"],
        vec!["GPT-5", "GPT-4o"],
        vec!["GPT-5", "GPT 6"],
        vec!["GPT 6", "GPT-5.1"],
        // The one without a number could be either.
        vec!["GPT-5", "OpenAI GPT", "GPT 6"],
    ] {
        // A search gives three pages at most. No group has both titles of the first.
        let mut pages = one_each(&new[1..]);
        pages[0].body = format!("{} is out.\n{} is out.", new[0], new[1]);
        let tracker = merged("GPT-5", pages, vec![group.clone()]).await;
        let items = tracker.snapshot("2026-12-08").items;
        let wanted = ["GPT-5", "GPT-5.1", "GPT-4o", "GPT 6", "OpenAI GPT"];
        assert_eq!(titles(&items), wanted, "{group:?}");
    }
}

#[tokio::test]
async fn test_titles_without_a_clash_of_versions_can_be_merged() {
    for (earlier, new) in [
        ("GPT-5", "GPT-5 2026"),
        ("GPT-5", "OpenAI GPT5"),
        ("Tool 2", "The Tool v2"),
        ("Opus 5.6", "Claude Opus"),
    ] {
        let tracker = merged(earlier, one_each(&[new]), vec![vec![earlier, new]]).await;
        let items = tracker.snapshot("2026-12-08").items;
        assert_eq!(titles(&items), [earlier], "{new}");
    }
}

#[tokio::test]
async fn test_titles_with_different_dates_are_never_merged() {
    for (earlier, new) in [
        ("Update 2026-01-12", "Update 2026-12-01"),
        ("Tool-4o-2026-01-12", "Tool 4o 2026-12-01"),
    ] {
        let tracker = merged(earlier, one_each(&[new]), vec![vec![earlier, new]]).await;
        let items = tracker.snapshot("2026-12-08").items;
        assert_eq!(titles(&items), [earlier, new]);
    }
}

#[tokio::test]
async fn test_a_full_stop_next_to_a_date_is_not_part_of_it() {
    let mut wrong = Vec::new();
    for (earlier, new, same) in [
        ("Update 2026-01-12.", "Update 2026-12-01.", false),
        ("notes.2026-01-12.md", "notes.2026-12-01.md", false),
        ("Update 2026-01-12", "The update of 2026-01-12.", true),
        ("Update 2026-01-12", "update.2026-01-12.md", true),
    ] {
        let tracker = merged(earlier, one_each(&[new]), vec![vec![earlier, new]]).await;
        let items = tracker.snapshot("2026-12-08").items;
        if (titles(&items) == [earlier]) != same {
            wrong.push(new);
        }
    }
    assert_eq!(wrong, Vec::<&str>::new());
}

#[tokio::test]
async fn test_a_version_before_a_month_is_not_a_date() {
    let mut split = Vec::new();
    for (earlier, new) in [
        ("GPT-5", "GPT-5 May 2026"),
        ("Android 16", "Android 16 - March 2026 update"),
        ("Gemini 3", "Gemini 3 (December 2025)"),
    ] {
        let tracker = merged(earlier, one_each(&[new]), vec![vec![earlier, new]]).await;
        let items = tracker.snapshot("2026-12-08").items;
        if titles(&items) != [earlier] {
            split.push(new);
        }
    }
    assert_eq!(split, Vec::<&str>::new());
}

#[tokio::test]
async fn test_a_name_seen_with_one_version_does_not_take_another() {
    let mut tracker = merged(
        "Opus",
        one_each(&["Opus 5.6"]),
        vec![vec!["Opus", "Opus 5.6"]],
    )
    .await;
    assert_eq!(titles(&tracker.snapshot("2026-12-08").items), ["Opus"]);
    tracker.on(9, one_each(&["Opus 6"])).with_model(Model {
        merges: vec![vec!["Opus", "Opus 6"]],
        ..Model::default()
    });
    // Another address: the page of n0 said "Opus 5.6".
    Arc::get_mut(&mut tracker.web).unwrap().pages[0].url = "https://six.example/".into();
    tracker.run().await.unwrap();
    let items = tracker.snapshot("2026-12-09").items;
    assert_eq!(titles(&items), ["Opus", "Opus 6"]);
}

#[tokio::test]
async fn test_model_match_with_another_version_is_a_new_item() {
    let mut tracker = Tracker::new(vec![page("first.example/", "GPT-5 is out.")]);
    tracker.run().await.unwrap();
    let id = tracker.snapshot("2026-12-01").items[0].id.clone();
    let mut reply = reported("GPT-5.1", "GPT-5.1 is out.", json!([]), Value::Null);
    reply["same_as"] = json!(id);
    tracker.on(8, one_each(&["GPT-5.1"])).with_model(Model {
        reports: vec![("GPT-5.1", json!([reply]))],
        ..Model::default()
    });
    tracker.run().await.unwrap();
    let items = tracker.snapshot("2026-12-08").items;
    assert_eq!(titles(&items), ["GPT-5", "GPT-5.1"]);
}

#[tokio::test]
async fn test_two_titles_of_one_page_are_never_merged() {
    let both = |first: &str, second: &str| {
        let body = format!("{first} is out.\n{second} is out.");
        vec![page("both.example/", &body)]
    };
    for (pages, group) in [
        (both("Model Q", "Model R"), vec!["Model Q", "Model R"]),
        (both("Model R", "Model S"), vec!["Model R", "Model S"]),
    ] {
        let tracker = merged("Model Q", pages, vec![group.clone()]).await;
        let items = tracker.snapshot("2026-12-08").items;
        assert!(titles(&items).contains(&group[1]), "{group:?}");
        assert!(titles(&items).contains(&group[0]), "{group:?}");
    }
}

#[tokio::test]
async fn test_failed_merge_check_changes_nothing_and_says_so() {
    let mut tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    let mut pages = two_items();
    pages.push(page("z.example/", "Model Z is out."));
    tracker.on(8, pages).with_model(Model {
        fails_on: Some(MERGES),
        ..Model::default()
    });
    let outcome = tracker.run().await.unwrap();
    let headline = outcome.headline.unwrap();
    assert_eq!(headline, "1 added, 0 changed, 0 removed, 0 not confirmed");
    let update = tracker.update("2026-12-08");
    assert!(update.contains("could be listed twice"), "{update}");
}

/// A page with the items "Model <n>" for each of `numbers`.
fn numbered(url: &str, numbers: std::ops::Range<usize>) -> Page {
    let lines: Vec<String> = numbers.map(|n| format!("Model {n} is out.")).collect();
    page(url, &lines.join("\n"))
}

#[tokio::test]
async fn test_titles_left_out_of_the_merge_check_are_noted() {
    let note = "too many titles to check";
    let mut tracker = Tracker::new(vec![numbered("a.example/", 100..160)]);
    tracker.flags = "--depth deep";
    tracker.run().await.unwrap();
    assert!(!tracker.only("RESEARCH-").contains(note), "60 new ones fit");

    // 61 new titles.
    tracker.on(8, vec![numbered("b.example/", 200..261)]);
    tracker.run().await.unwrap();
    assert!(tracker.update("2026-12-08").contains(note));

    // One new title, and more than 60 earlier items.
    tracker.on(9, vec![numbered("c.example/", 300..301)]);
    tracker.run().await.unwrap();
    assert!(tracker.update("2026-12-09").contains(note));
}

#[tokio::test]
async fn test_merge_check_is_skipped_when_nothing_is_new() {
    let mut tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    assert_eq!(tracker.model.asks(MERGES).len(), 1, "two new titles");
    tracker.on(8, two_items()).run().await.unwrap();
    assert_eq!(tracker.model.asks(MERGES).len(), 0);
}

// --- the limits of a re-check ----------------------------------------------

/// Thirteen items on one page, none of which later pages report.
async fn thirteen(flags: &'static str) -> Tracker {
    let all: Vec<String> = (0..13).map(|n| format!("Model {n} is out.")).collect();
    let mut tracker = Tracker::new(vec![page("all.example/", &all.join("\n"))]);
    tracker.flags = flags;
    tracker.run().await.unwrap();
    tracker.on(8, vec![page("z.example/", "Model Z is out.")]);
    tracker
}

fn misses(items: &[TrackItem]) -> Vec<u32> {
    items.iter().map(|item| item.misses).collect()
}

#[tokio::test]
async fn test_recheck_limit_leaves_the_rest_for_next_time() {
    let mut tracker = thirteen("--depth shallow").await;
    tracker.run().await.unwrap();
    let items = tracker.snapshot("2026-12-08").items;
    assert_eq!(misses(&items[..10]), [1; 10]);
    assert_eq!(misses(&items[10..13]), [0; 3]);
    assert_eq!(tracker.events.tally("re-checked"), Some(10));
    let update = tracker.update("2026-12-08");
    assert!(
        update.contains("3 earlier items were not looked up"),
        "{update}"
    );

    tracker.on(9, vec![page("z.example/", "Model Z is out.")]);
    tracker.run().await.unwrap();
    let items = tracker.snapshot("2026-12-09").items;
    assert_eq!(misses(&items[10..13]), [1; 3], "they were first in line");
}

#[tokio::test]
async fn test_recheck_progress_counts_items() {
    let tracker = thirteen("").await;
    tracker.run().await.unwrap();
    let events = tracker.events.0.lock().unwrap();
    let counts: Vec<(usize, usize)> = events
        .iter()
        .filter_map(|event| match event {
            RecipeEvent::Stage {
                index: 3,
                done,
                total,
                state: StageState::Running,
                ..
            } if *total > 0 => Some((*done, *total)),
            _ => None,
        })
        .collect();
    assert_eq!(counts.first(), Some(&(0, 13)));
    assert_eq!(counts.last(), Some(&(13, 13)));
    assert!(counts.iter().all(|(_, total)| *total == 13), "{counts:?}");
}

#[tokio::test]
async fn test_slow_searches_leave_a_third_of_the_time_for_rechecks() {
    let mut tracker = Tracker::new(two_items());
    tracker.flags = "--depth shallow --web-time 3";
    tracker.run().await.unwrap();
    // The searches take half of the search's 2 seconds, and a page the rest.
    let mut pages = vec![
        page("z.example/", "Model Z is out."),
        page("stuck.example/", "Model S is out."),
    ];
    pages.extend(two_items().into_iter().map(|page| page.found_by(NEVER)));
    tracker.on(8, pages.clone());
    tracker.web = Arc::new(Web {
        slow_search: Duration::from_secs(1),
        ..Web::new(pages)
    });
    let outcome = tracker.run().await.unwrap();
    let headline = outcome.headline.unwrap();
    assert_eq!(headline, "1 added, 0 changed, 0 removed, 0 not confirmed");
}

#[tokio::test]
async fn test_refused_or_failed_extra_search_is_no_miss() {
    for limited in [true, false] {
        let mut tracker = Tracker::new(two_items());
        tracker.run().await.unwrap();
        let pages = vec![two_items().remove(0)];
        tracker.on(8, pages.clone());
        if limited {
            tracker.flags = "--max-search-calls 12";
        } else {
            let broken = Some("Model Y");
            tracker.web = Arc::new(Web {
                broken,
                ..Web::new(pages)
            });
        }
        tracker.run().await.unwrap();
        let y = &tracker.snapshot("2026-12-08").items[1];
        assert_eq!(y.misses, 0, "limited: {limited}");
        let checked = y.last_checked.as_ref().unwrap().to_string();
        assert_eq!(checked, "2026-12-01", "limited: {limited}");
        let update = tracker.update("2026-12-08");
        assert!(update.contains("not looked up this time"), "{update}");
    }
}

#[tokio::test]
async fn test_one_failed_extra_search_of_two_is_no_miss() {
    let mut tracker = Tracker::new(two_items());
    tracker.flags = "--depth deep";
    tracker.run().await.unwrap();
    // The search for the latest news of Y finds a page without it.
    let other = page("other.example/", "Nothing of note.").found_by("Model Y latest");
    let pages = vec![two_items().remove(0), other];
    for (date, broken, misses) in [(8, Some("Model Y withdrawn"), 0), (9, None, 1)] {
        tracker.on(date, pages.clone());
        tracker.web = Arc::new(Web {
            broken,
            ..Web::new(pages.clone())
        });
        tracker.run().await.unwrap();
        let fetches = tracker.web.fetches();
        assert!(fetches.iter().any(|url| url.contains("other")), "{date}");
        let y = &tracker.snapshot(&format!("2026-12-0{date}")).items[1];
        assert_eq!(y.misses, misses, "{date}");
        let checked = y.last_checked.as_ref().unwrap().to_string();
        assert_eq!(checked == "2026-12-01", misses == 0, "{checked}");
    }
}

#[tokio::test]
async fn test_page_read_again_says_why_it_is_there() {
    let mut tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    let own = page("y.example/", "Model Y is out.").found_by(NEVER);
    tracker.on(8, vec![two_items().remove(0), own]);
    tracker.run().await.unwrap();
    let saved = tracker.read("sources/web-02.md");
    assert!(saved.contains("https://y.example/"), "{saved}");
    assert!(!saved.contains("User-supplied"), "{saved}");
    assert!(saved.contains("read again"), "{saved}");
}

#[tokio::test]
async fn test_failed_snapshot_takes_the_newsletter_with_it() {
    let mut tracker = Tracker::new(two_items());
    tracker.run().await.unwrap();
    let mut pages = two_items();
    pages[0].body = "Model X was withdrawn.".into();
    pages.push(page("z.example/", "Model Z is out."));
    // The edition's file turns up only after the run chose its name.
    let taken = tracker.item_dir().join("SNAPSHOT-2026-12-08.json");
    tracker.on(8, pages).with_model(Model {
        writes: Some(taken),
        ..Model::default()
    });
    let error = tracker.run().await.unwrap_err();
    assert!(error.to_string().contains("exists already"), "{error}");
    assert!(tracker.has_no("UPDATE-"));
}

/// Stop the run as soon as `seen` says so of the item's file names.
fn stop_when(tracker: &Tracker, seen: fn(&[String]) -> bool) -> std::thread::JoinHandle<()> {
    let (dir, cancel) = (tracker.item_dir(), tracker.cancel.clone());
    let give_up = std::time::Instant::now() + Duration::from_secs(20);
    std::thread::spawn(move || {
        while std::time::Instant::now() < give_up {
            let entries = std::fs::read_dir(&dir).into_iter().flatten().flatten();
            let names: Vec<String> = entries
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect();
            if seen(&names) {
                cancel.cancel();
                return;
            }
        }
    })
}

#[tokio::test]
async fn test_stop_while_writing_leaves_no_half_edition() {
    // As the newsletter appears, and as the snapshot is about to.
    let moments: [fn(&[String]) -> bool; 2] = [
        |names| names.iter().any(|name| name == "UPDATE-2026-12-08.md"),
        |names| {
            names.iter().any(|name| name == "UPDATE-2026-12-08.md")
                && names.iter().any(|name| name.starts_with(".SNAPSHOT-"))
        },
    ];
    let many: Vec<String> = (0..14).map(|n| format!("Model {n}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let mut stopped = 0;
    for round in 0..12 {
        let mut tracker = Tracker::new(one_each(&many));
        tracker.run().await.unwrap();
        tracker.on(8, one_each(&many));
        let watcher = stop_when(&tracker, moments[round % 2]);
        let result = tracker.run().await;
        // Work already handed to a thread may still finish.
        tokio::time::sleep(Duration::from_millis(50)).await;
        let newsletter = tracker.files("UPDATE-2026-12-08").len();
        let snapshot = tracker.files("SNAPSHOT-2026-12-08").len();
        assert_eq!(newsletter, snapshot, "round {round}");
        if matches!(result, Err(ResearchError::Cancelled)) {
            stopped += 1;
        } else {
            assert_eq!(snapshot, 1, "round {round}");
            tracker.cancel.cancel();
        }
        watcher.join().unwrap();
    }
    assert!(stopped > 0, "no round was stopped in time");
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
