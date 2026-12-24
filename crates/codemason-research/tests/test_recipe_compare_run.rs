//! A whole comparison run: from the prompt to the files on disk, over a stub
//! web and a scripted model.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, TimeZone, Utc};
use codemason_research::recipe::compare::{
    CellState, Comparison, load_comparison, render_report, summary_line,
};
use codemason_research::recipe::{Alternative, RecipePlan};
use codemason_research::{
    AskModel, FetchFailure, FetchFailureKind, NoopAnalysisEngine, RecipeEvent, RecipeGate,
    ResearchError, ResearchIo, ResearchItem, ResearchKind, ResearchManager, ResearchRunRequest,
    ResearchSession, ResearchStatus, ReviewDecision, RunCancel, RunOutcome, SessionConfig,
    SessionEvent, SessionObserver, StageState, WebFetchTool, WebFetchedPage, WebGatherer,
    WebSearchHit, WebSearchTool, build_session_config,
};
use serde_json::json;

const PROMPT: &str = "compare the top 5 small SUV vehicles on the market in the uk";

/// The options the round-up pages name, in the order of the list: the first
/// five are on both.
const CARS: [&str; 7] = [
    "Ford Puma",
    "Kia Niro",
    "Nissan Juke",
    "Skoda Kamiq",
    "Toyota Yaris Cross",
    "Dacia Duster",
    "Renault Captur",
];

// --- the stub web ----------------------------------------------------------

#[derive(Clone)]
struct Page {
    url: String,
    /// A search finds the page when its query holds this.
    found_by: String,
    body: String,
    published_at: Option<DateTime<Utc>>,
}

/// A page about `car` that states the value of each property given.
fn car_page(url: &str, car: &str, facts: &[(&str, &str)]) -> Page {
    let facts: Vec<String> = facts
        .iter()
        .map(|(property, value)| format!("The {car} {property} is {value}."))
        .collect();
    Page {
        url: url.into(),
        found_by: car.into(),
        body: format!("Our {car} review.\n{}", facts.join("\n")),
        published_at: Some(day(2026, 12, 1)),
    }
}

/// A page that recommends `cars`.
fn round_up(url: &str, cars: &[&str]) -> Page {
    let list: Vec<String> = cars
        .iter()
        .map(|car| format!("We rate the {car}."))
        .collect();
    Page {
        url: url.into(),
        found_by: "best small SUV".into(),
        body: list.join("\n"),
        published_at: Some(day(2026, 12, 1)),
    }
}

fn day(year: i32, month: u32, day: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, 0, 0, 0).unwrap()
}

#[derive(Default)]
struct Web {
    pages: Vec<Page>,
    /// A search whose query holds this fails.
    broken: Option<&'static str>,
    /// How long a page about one car takes.
    slow: Duration,
    /// The title of every page, instead of a plain one.
    title: Option<&'static str>,
    /// The site of this page does not allow it.
    closed: Option<&'static str>,
    searched: Mutex<Vec<String>>,
    fetched: Mutex<Vec<String>>,
}

impl Web {
    fn new(pages: Vec<Page>) -> Self {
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
        if self.broken.is_some_and(|text| query.contains(text)) {
            anyhow::bail!("the search is down");
        }
        Ok(self
            .pages
            .iter()
            .filter(|page| query.contains(&page.found_by))
            .take(max)
            .map(|page| WebSearchHit {
                url: page.url.clone(),
                title: query.into(),
                snippet: query.into(),
                matched_query: query.into(),
                search_tool: String::new(),
                search_engine: String::new(),
                author: None,
            })
            .collect())
    }
}

#[async_trait]
impl WebFetchTool for Web {
    async fn fetch(&self, url: &str) -> anyhow::Result<WebFetchedPage> {
        self.fetched.lock().unwrap().push(url.to_string());
        if self.closed == Some(url) {
            let why = "not allowed by the site's robots.txt";
            return Err(FetchFailure::new(FetchFailureKind::SiteRules, why).into());
        }
        let page = self.pages.iter().find(|page| page.url == url).unwrap();
        if page.found_by != "best small SUV" {
            tokio::time::sleep(self.slow).await;
        }
        let filler = "More about small SUV vehicles in the uk. ".repeat(12);
        Ok(WebFetchedPage {
            published_at: page.published_at,
            url: url.into(),
            title: self.title.unwrap_or("Small SUV vehicles").into(),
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

/// The properties the model proposes, as the pages write them.
const PROPERTIES: [&str; 3] = ["price", "boot space", "range"];

/// Reads what it is shown and answers as a careful model would.
#[derive(Default)]
struct Model {
    /// Options named in the prompt.
    named: Vec<&'static str>,
    /// An ask whose prompt holds this fails.
    fails_on: Option<&'static str>,
    /// An ask whose prompt holds this takes this long.
    slow_on: Option<(&'static str, Duration)>,
    /// Stop the run at the first ask whose prompt holds this.
    stops_on: Option<(&'static str, RunCancel)>,
    asked: Mutex<Vec<String>>,
}

const UNDERSTAND: &str = "Read the request at the end";
const QUERIES: &str = "web search queries";
const OPTIONS: &str = "List the options that the page";
const PICK: &str = "numbered candidates";
const PROPOSE: &str = "properties that matter most";
const READ: &str = "Read the page at the end for the option";
const SETTLE: &str = "values disagree";
const SCORE: &str = "Score each numbered option";
const SITES: &str = "Sort each website";
const CONCLUDE: &str = "Write the conclusion";

impl Model {
    fn asks(&self, text: &str) -> usize {
        let asked = self.asked.lock().unwrap();
        asked.iter().filter(|prompt| prompt.contains(text)).count()
    }

    fn all_asks(&self) -> usize {
        self.asked.lock().unwrap().len()
    }

    fn answer(&self, prompt: &str) -> serde_json::Value {
        let numbered = |line: &str| -> Option<usize> { line.split_once(": ")?.0.parse().ok() };
        if prompt.contains(UNDERSTAND) {
            json!({
                "subject": "small SUV vehicles", "count": null, "limits": ["in the uk"],
                "named": self.named, "properties": [], "ranked_by": null, "open_ended": false,
            })
        } else if prompt.contains(QUERIES) {
            json!(["best small SUV vehicles in the uk"])
        } else if prompt.contains(PICK) {
            let picks: Vec<usize> = prompt.lines().filter_map(numbered).collect();
            picks
                .iter()
                .map(|at| json!({"name": "x", "merged": [at]}))
                .collect()
        } else if prompt.contains(PROPOSE) {
            PROPERTIES
                .iter()
                .map(
                    |name| json!({"name": name, "look_for": name, "better": "higher", "weight": 3}),
                )
                .collect()
        } else if prompt.contains(OPTIONS) {
            let page = prompt.split("The page:").nth(1).unwrap();
            page.lines()
                .filter_map(|line| line.strip_prefix("We rate the ")?.strip_suffix('.'))
                .map(|car| json!({"name": car, "quote": format!("We rate the {car}.")}))
                .collect()
        } else if prompt.contains(READ) {
            let car = prompt.split("Option: ").nth(1).unwrap();
            let car = car.lines().next().unwrap();
            let page = prompt.split("The page:").nth(1).unwrap();
            let wanted = prompt.split("Properties:\n").nth(1).unwrap();
            wanted
                .lines()
                .map_while(|line| Some((numbered(line)?, line)))
                .filter_map(|(at, line)| {
                    let property = line.split_once(": ")?.1.split(" - ").next()?;
                    let start = format!("The {car} {property} is ");
                    let quote = page.lines().find(|line| line.starts_with(&start))?;
                    let value = quote.strip_prefix(&start)?.trim_end_matches('.');
                    Some(json!({"property": at, "value": value, "quote": quote}))
                })
                .collect()
        } else if prompt.contains(SCORE) {
            // The first option is the best one.
            let options: Vec<usize> = prompt.lines().filter_map(numbered).collect();
            options
                .iter()
                .map(|at| json!({"option": at, "score": 9_usize.saturating_sub(*at)}))
                .collect()
        } else if prompt.contains(CONCLUDE) {
            json!({"reasons": [], "best_for": [], "options": []})
        } else if prompt.contains(SETTLE) || prompt.contains(SITES) {
            json!([])
        } else {
            panic!("an unscripted ask: {prompt}")
        }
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
        if let Some((text, wait)) = self.slow_on
            && prompt.contains(text)
        {
            tokio::time::sleep(wait).await;
        }
        if self.fails_on.is_some_and(|text| prompt.contains(text)) {
            anyhow::bail!("the model is down");
        }
        Ok(self.answer(prompt).to_string())
    }
}

// --- the run ---------------------------------------------------------------

#[derive(Default)]
struct Events(Mutex<Vec<SessionEvent>>);

impl SessionObserver for Events {
    fn on_event(&self, event: SessionEvent) {
        self.0.lock().unwrap().push(event);
    }
}

impl Events {
    fn recipe(&self) -> Vec<RecipeEvent> {
        let events = self.0.lock().unwrap();
        let recipe = events.iter().filter_map(|event| match event {
            SessionEvent::Recipe(event) => Some(event.clone()),
            _ => None,
        });
        recipe.collect()
    }

    /// The last state of each stage, with its note.
    fn stages(&self) -> Vec<(StageState, String)> {
        let mut stages = Vec::new();
        for event in self.recipe() {
            match event {
                RecipeEvent::Stages { labels } => {
                    stages = vec![(StageState::Waiting, String::new()); labels.len()];
                }
                RecipeEvent::Stage {
                    index, state, note, ..
                } => stages[index] = (state, note),
                _ => {}
            }
        }
        stages
    }

    /// The last state of the row called `label`, with its note.
    fn row(&self, wanted: &str) -> Option<(StageState, String)> {
        let events = self.recipe();
        events.into_iter().rev().find_map(|event| match event {
            RecipeEvent::Row {
                label, state, note, ..
            } if label == wanted => Some((state, note)),
            _ => None,
        })
    }

    fn tally(&self, wanted: &str) -> Vec<usize> {
        let counts = self.recipe().into_iter().filter_map(|event| match event {
            RecipeEvent::Tally { label, count } if label == wanted => Some(count),
            _ => None,
        });
        counts.collect()
    }
}

struct Run {
    dir: tempfile::TempDir,
    web: Arc<Web>,
    model: Option<Arc<Model>>,
    gate: Option<Arc<dyn RecipeGate>>,
    cancel: RunCancel,
    events: Arc<Events>,
    now: DateTime<Utc>,
}

impl Run {
    fn new(web: Web, model: Model) -> Self {
        Self {
            dir: crate::test_temp_dir().expect("temp dir"),
            web: Arc::new(web),
            model: Some(Arc::new(model)),
            gate: None,
            cancel: RunCancel::new(),
            events: Arc::default(),
            now: day(2026, 12, 20),
        }
    }

    fn model(&self) -> &Model {
        self.model.as_ref().unwrap()
    }

    /// Run `/research create suvs "<topic>" --type compare <flags>`.
    async fn go(&self, topic: &str, flags: &str) -> Result<RunOutcome, ResearchError> {
        self.go_with(topic, flags, |_| {}).await
    }

    async fn go_with(
        &self,
        topic: &str,
        flags: &str,
        change: impl FnOnce(&mut SessionConfig),
    ) -> Result<RunOutcome, ResearchError> {
        let line = format!("/research create suvs \"{topic}\" --type compare {flags}");
        let mut req = ResearchRunRequest::from_invocation(&line).expect("a valid command");
        req.invocation = Some(line);
        req.search_max_retries = Some(0);
        let mut config = build_session_config(&req, None);
        change(&mut config);
        let web = WebGatherer::new(self.web.clone(), self.web.clone());
        let mut session = ResearchSession::new(
            ResearchManager::new(self.root()),
            Some(web),
            None,
            Arc::new(NoopAnalysisEngine),
        )
        .with_run_start(self.now)
        .with_cancel(self.cancel.clone());
        if let Some(model) = &self.model {
            session = session.with_recipe_model(model.clone());
        }
        if let Some(gate) = &self.gate {
            session = session.with_recipe_gate(gate.clone());
        }
        session
            .run("suvs", "Small SUVs", &config, self.events.clone())
            .await
    }

    fn root(&self) -> PathBuf {
        self.dir.path().to_path_buf()
    }

    fn item_dir(&self) -> PathBuf {
        self.dir.path().join("suvs")
    }

    /// The item's files whose name starts with `prefix`.
    fn files(&self, prefix: &str) -> Vec<PathBuf> {
        files_in(&self.item_dir(), prefix)
    }

    fn only(&self, prefix: &str) -> String {
        let files = self.files(prefix);
        assert_eq!(files.len(), 1, "{prefix}: {files:?}");
        std::fs::read_to_string(&files[0]).unwrap()
    }

    fn comparison(&self) -> Comparison {
        serde_json::from_str(&self.only("COMPARISON-")).unwrap()
    }

    fn plan(&self) -> RecipePlan {
        serde_json::from_str(&self.only("plan.json")).unwrap()
    }

    async fn item(&self) -> ResearchItem {
        ResearchManager::new(self.root())
            .show("suvs")
            .await
            .unwrap()
    }

    /// Make the files of the last run those of `date`, as if it had run then.
    async fn date_back(&self, date: &str) {
        let today = Utc::now().format("%Y-%m-%d").to_string();
        for prefix in ["RESEARCH-", "CORPA-", "COMPARISON-"] {
            for path in self.files(prefix) {
                let text = std::fs::read_to_string(&path).unwrap();
                let dated = text.replace(&format!("created: {today}"), &format!("created: {date}"));
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                std::fs::remove_file(&path).unwrap();
                std::fs::write(path.with_file_name(name.replace(&today, date)), dated).unwrap();
            }
        }
        let manager = ResearchManager::new(self.root());
        manager.refresh_index().await.unwrap();
    }

    /// The name and content of every report file.
    fn dated_files(&self) -> Vec<(PathBuf, String)> {
        let prefixes = ["RESEARCH-", "CORPA-", "COMPARISON-"];
        let files = prefixes.iter().flat_map(|prefix| self.files(prefix));
        files
            .map(|path| (path.clone(), std::fs::read_to_string(path).unwrap()))
            .collect()
    }

    /// The report that Open shows.
    async fn opened(&self) -> PathBuf {
        let item = self.item().await;
        ResearchIo::resolve_research_md(&self.root(), &item.name, item.created_at)
            .await
            .unwrap()
    }

    /// The reports in which a search finds `text`.
    async fn found(&self, text: &str) -> Vec<PathBuf> {
        let manager = ResearchManager::new(self.root());
        let hits = manager.search(text, 10).await.unwrap();
        hits.into_iter().map(|hit| hit.path).collect()
    }

    /// The bodies of the pages kept in `sources/`.
    fn saved_pages(&self) -> Vec<String> {
        files_in(&self.item_dir().join("sources"), "web-")
            .iter()
            .map(|path| std::fs::read_to_string(path).unwrap())
            .collect()
    }
}

fn files_in(dir: &Path, prefix: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            name.starts_with(prefix)
        })
        .collect();
    files.sort();
    files
}

fn names(plan: &RecipePlan) -> Vec<&str> {
    plan.alternatives.iter().map(|a| a.name.as_str()).collect()
}

/// Two round-ups, and for each car a page on a.com with its price and boot
/// space and one on b.com with its range.
fn car_web() -> Web {
    let mut pages = vec![
        round_up("https://one.com/best", &CARS),
        round_up("https://two.com/best", &CARS[..5]),
    ];
    for (at, car) in CARS.iter().chain(&["MG ZS"]).enumerate() {
        let slug = car.replace(' ', "-");
        let price = format!("2{at},000 GBP");
        let boot = format!("4{at}0 litres");
        pages.push(car_page(
            &format!("https://a.com/{slug}"),
            car,
            &[("price", &price), ("boot space", &boot)],
        ));
        let range = format!("5{at}0 miles");
        pages.push(car_page(
            &format!("https://b.com/{slug}"),
            car,
            &[("range", &range)],
        ));
    }
    Web::new(pages)
}

/// What a review does with the plan it is given.
struct Review<F>(F, Mutex<Vec<RecipePlan>>);

impl<F: Fn(RecipePlan) -> ReviewDecision + Send + Sync + 'static> Review<F> {
    fn new(decide: F) -> Arc<Self> {
        Arc::new(Self(decide, Mutex::default()))
    }

    fn seen(&self) -> usize {
        self.1.lock().unwrap().len()
    }
}

#[async_trait]
impl<F: Fn(RecipePlan) -> ReviewDecision + Send + Sync> RecipeGate for Review<F> {
    async fn review(&self, _name: &str, _topic: &str, plan: RecipePlan) -> ReviewDecision {
        self.1.lock().unwrap().push(plan.clone());
        (self.0)(plan)
    }
}

// --- the whole run ---------------------------------------------------------

#[tokio::test]
async fn test_top_five_prompt_yields_five_named_options() {
    let run = Run::new(car_web(), Model::default());
    run.go(PROMPT, "").await.expect("the run finishes");

    let comparison = run.comparison();
    assert_eq!(names(&comparison.plan), CARS[..5]);
    let report = run.only("RESEARCH-");
    let header = report
        .lines()
        .find(|line| line.starts_with("| Property |"))
        .expect("a comparison table");
    let columns: Vec<&str> = header.trim_matches('|').split('|').skip(1).collect();
    assert_eq!(columns.len(), 5, "{header}");
    assert!(columns.iter().all(|column| !column.contains("Option")));
    assert!(report.contains("# Title: Small SUVs"), "{report}");
    assert!(report.contains("20,000 GBP"), "{report}");
    assert!(report.contains("## References Index"));
    // The search log.
    let corpa = run.only("CORPA-");
    assert!(
        corpa.contains("best small SUV vehicles in the uk"),
        "{corpa}"
    );
}

#[tokio::test]
async fn test_every_filled_cell_has_a_quote_in_a_captured_page() {
    let run = Run::new(car_web(), Model::default());
    let outcome = run.go(PROMPT, "").await.expect("the run finishes");

    let comparison = run.comparison();
    let pages = run.saved_pages();
    let mut filled = 0;
    for cell in comparison.cells.iter().flatten() {
        assert_ne!(cell.state, CellState::Missing);
        for found in &cell.values {
            filled += 1;
            assert!(
                pages
                    .iter()
                    .any(|page| page.contains(&found.quote) && page.contains(&found.url)),
                "{found:?}"
            );
        }
    }
    assert_eq!(filled, 15);
    // Source n of the report is sources/web-0n.md, for Ask and export.
    let sources = comparison.sources();
    assert_eq!(sources.len(), pages.len());
    assert_eq!(outcome.sources.len(), pages.len());
    for (source, page) in sources.iter().zip(&pages) {
        assert!(
            page.contains(&source.url),
            "{} is not in {page}",
            source.url
        );
    }
}

/// A page that its site does not allow gives no values, and is no failed page.
#[tokio::test]
async fn test_a_refused_page_leaves_its_cells_empty() {
    let closed = "https://b.com/Kia-Niro";
    let web = Web {
        closed: Some(closed),
        ..car_web()
    };
    let run = Run::new(web, Model::default());
    run.go(PROMPT, "").await.expect("the run finishes");

    let states = |car: usize| -> Vec<CellState> {
        let cells = &run.comparison().cells;
        (0..3).map(|property| cells[car][property].state).collect()
    };
    let range = PROPERTIES.iter().position(|name| *name == "range").unwrap();
    assert_eq!(states(1)[range], CellState::Missing);
    assert_ne!(states(0)[range], CellState::Missing);
    assert_eq!(run.events.tally("not allowed by the site"), [1]);
    assert_eq!(run.events.tally("failed"), [0_usize; 0]);
    let corpa = run.only("CORPA-");
    let row = corpa.lines().find(|line| line.contains("not allowed by"));
    assert!(row.expect("a row").contains("b.com/Kia-Niro"), "{corpa}");
}

#[tokio::test]
async fn test_review_edits_are_what_is_researched() {
    let mut run = Run::new(car_web(), Model::default());
    let gate = Review::new(|mut plan: RecipePlan| {
        plan.alternatives.retain(|a| a.name != "Kia Niro");
        plan.alternatives.push(Alternative {
            name: " MG  ZS ".into(),
            sites: 0,
            yours: true,
            named_by: Vec::new(),
        });
        ReviewDecision::Approve(plan)
    });
    run.gate = Some(gate.clone());
    run.go(PROMPT, "").await.expect("the run finishes");

    assert_eq!(gate.seen(), 1);
    let searches = run.web.searches();
    assert!(searches.iter().any(|query| query.contains("MG ZS")));
    assert!(!searches.iter().any(|query| query.contains("Kia Niro")));
    let comparison = run.comparison();
    let wanted = [CARS[0], CARS[2], CARS[3], CARS[4], "MG ZS"];
    assert_eq!(names(&comparison.plan), wanted);
    assert_eq!(names(&run.plan()), wanted, "plan.json has the edited list");
    let excluded: Vec<&str> = comparison
        .excluded
        .iter()
        .map(|a| a.name.as_str())
        .collect();
    assert_eq!(excluded, ["Kia Niro"]);
}

#[tokio::test]
async fn test_no_gate_does_not_pause() {
    let mut run = Run::new(car_web(), Model::default());
    run.go(PROMPT, "").await.expect("no gate, no pause");
    assert_eq!(run.events.stages()[2].0, StageState::Skipped);

    // `--no-review` wins over a gate.
    run = Run::new(car_web(), Model::default());
    let gate = Review::new(|_| ReviewDecision::Cancel);
    run.gate = Some(gate.clone());
    run.go(PROMPT, "--no-review").await.expect("not asked");
    assert_eq!(gate.seen(), 0);
}

#[tokio::test]
async fn test_age_limits_discovery_cells_and_gap_searches() {
    let mut web = car_web();
    let mut old = round_up("https://old.com/best", &["Old Banger"]);
    old.published_at = Some(day(2020, 1, 1));
    let mut undated = round_up("https://undated.com/best", &["Dateless Car"]);
    undated.published_at = None;
    web.pages.insert(0, old);
    web.pages.insert(0, undated);
    // The range of every car is on an old page only, so gaps are searched for.
    for page in &mut web.pages {
        if page.url.starts_with("https://b.com") {
            page.published_at = Some(day(2020, 1, 1));
        }
    }
    let run = Run::new(web, Model::default());
    run.go(PROMPT, "--age 30d").await.expect("the run finishes");

    let comparison = run.comparison();
    let names = names(&comparison.plan);
    assert!(!names.contains(&"Old Banger") && !names.contains(&"Dateless Car"));
    for row in &comparison.cells {
        assert_eq!(row[2].state, CellState::Missing);
        for found in row.iter().flat_map(|cell| &cell.values) {
            assert_eq!(found.published.as_deref(), Some("2026-12-01"));
        }
    }
    let searches = run.web.searches();
    assert!(
        searches
            .iter()
            .all(|query| query.contains("after:2026-11-20"))
    );
    // 1 finding search, then 3 and a gap search for each option.
    assert_eq!(searches.len(), 1 + 5 * 4, "{searches:#?}");
    // 2 round-ups and the range pages of 5 cars, each counted once.
    let left_out = run.events.tally("outside the time span");
    assert_eq!(left_out.last(), Some(&7));
    let report = run.only("RESEARCH-");
    assert!(report.contains("7 pages were left out"), "{report}");
    assert!(report.contains("2026-11-20"), "{report}");
    assert!(run.only("CORPA-").contains("old.com/best"));
}

/// The prompt names both options, so nothing is searched to find them.
fn two_named() -> Model {
    Model {
        named: vec!["Ford Puma", "MG ZS"],
        ..Model::default()
    }
}

const TWO: &str = "Ford Puma or MG ZS";

#[tokio::test]
async fn test_named_option_outside_the_window_is_kept_with_empty_cells() {
    let mut web = car_web();
    for page in &mut web.pages {
        if page.found_by == "MG ZS" {
            page.published_at = Some(day(2020, 1, 1));
        }
    }
    let run = Run::new(web, two_named());
    run.go(TWO, "--age 30d").await.expect("the run finishes");

    let comparison = run.comparison();
    assert_eq!(names(&comparison.plan), ["Ford Puma", "MG ZS"]);
    let missing = |row: usize| {
        let cells = &comparison.cells[row];
        cells.iter().all(|cell| cell.state == CellState::Missing)
    };
    assert!(!missing(0) && missing(1));
}

#[tokio::test]
async fn test_no_option_in_the_window_stops_and_names_the_date() {
    let mut web = car_web();
    for page in &mut web.pages {
        page.published_at = Some(day(2020, 1, 1));
    }
    let run = Run::new(web, Model::default());
    let error = run.go(PROMPT, "--age 30d").await.unwrap_err().to_string();
    assert!(error.contains("2026-11-20"), "{error}");
    assert_eq!(run.files("COMPARISON-"), Vec::<PathBuf>::new());
    assert_eq!(run.files("plan.json"), Vec::<PathBuf>::new());
}

#[tokio::test]
async fn test_plan_json_is_written_without_a_review() {
    let run = Run::new(car_web(), Model::default());
    run.go(PROMPT, "").await.expect("the run finishes");
    let plan = run.plan();
    assert_eq!(plan.kind, ResearchKind::Compare);
    assert_eq!(names(&plan), CARS[..5]);
    assert_eq!(plan.properties.len(), 3);
    assert_eq!(plan.also_seen.len(), 2);
}

#[tokio::test]
async fn test_update_reuses_plan_json_and_skips_discovery() {
    let mut run = Run::new(car_web(), Model::default());
    run.go(PROMPT, "").await.expect("the first run");
    let saved = run.only("plan.json");

    run.web = Arc::new(car_web());
    run.model = Some(Arc::new(Model::default()));
    run.events = Arc::default();
    let gate = Review::new(ReviewDecision::Approve);
    run.gate = Some(gate.clone());
    run.go(PROMPT, "").await.expect("the update");

    assert_eq!(run.only("plan.json"), saved);
    assert_eq!(gate.seen(), 0, "the list was settled in the first run");
    let model = run.model();
    for ask in [UNDERSTAND, QUERIES, OPTIONS, PICK, PROPOSE] {
        assert_eq!(model.asks(ask), 0, "{ask}");
    }
    let searches = run.web.searches();
    assert_eq!(searches.len(), 15);
    assert!(
        !searches
            .iter()
            .any(|query| query.contains("best small SUV"))
    );
    // The limit of the prompt is still in the searches.
    assert!(searches.iter().all(|query| query.contains("in the uk")));
    let states: Vec<StageState> = run.events.stages().iter().map(|(s, _)| *s).collect();
    assert_eq!(states[..3], [StageState::Skipped; 3]);
    assert_eq!(names(&run.comparison().plan), CARS[..5]);
}

#[tokio::test]
async fn test_one_alternative_failing_does_not_stop_the_run() {
    let mut web = car_web();
    web.broken = Some("Kia Niro");
    let run = Run::new(web, Model::default());
    run.go(PROMPT, "").await.expect("the run finishes");

    let comparison = run.comparison();
    assert_eq!(comparison.cells.len(), 5);
    let missing = |at: usize| {
        let row = &comparison.cells[at];
        row.iter().all(|cell| cell.state == CellState::Missing)
    };
    assert_eq!(
        [0, 1, 2, 3, 4].map(missing),
        [false, true, false, false, false]
    );
    // The card puts "failed" before it.
    let why = "the web could not be searched".to_string();
    assert_eq!(run.events.row("Kia Niro"), Some((StageState::Failed, why)));
    assert_eq!(run.events.row("Ford Puma").unwrap().0, StageState::Done);
    let report = run.only("RESEARCH-");
    assert!(report.contains("searches for Kia Niro failed"), "{report}");
}

#[tokio::test]
async fn test_pages_grow_with_depth() {
    let mut read = Vec::new();
    for depth in ["shallow", "standard", "deep"] {
        // Ten pages for every search of a car, so the depth is the limit.
        let mut web = car_web();
        for car in CARS {
            for at in 0..10 {
                for about in ["small", "price", "boot", "range"] {
                    let slug = car.replace(' ', "-");
                    let url = format!("https://site{at}.com/{slug}/{about}");
                    let mut page = car_page(&url, car, &[("price", "1 GBP")]);
                    page.found_by = format!("{car} {about}");
                    web.pages.insert(0, page);
                }
            }
        }
        let run = Run::new(web, Model::default());
        run.go(PROMPT, &format!("--depth {depth}")).await.unwrap();
        read.push((run.web.fetches().len(), run.web.searches().len()));
    }
    assert!(read[0].0 < read[1].0 && read[1].0 < read[2].0, "{read:?}");
    assert!(read[0].1 < read[1].1 && read[1].1 < read[2].1, "{read:?}");
}

#[tokio::test]
async fn test_stop_leaves_no_comparison_file() {
    for stop_at in [UNDERSTAND, OPTIONS, READ, SCORE, CONCLUDE] {
        let mut run = Run::new(car_web(), Model::default());
        run.model = Some(Arc::new(Model {
            stops_on: Some((stop_at, run.cancel.clone())),
            ..Model::default()
        }));
        let outcome = run.go(PROMPT, "").await;
        assert!(
            matches!(outcome, Err(ResearchError::Cancelled)),
            "{stop_at}"
        );
        assert_eq!(run.files("COMPARISON-"), Vec::<PathBuf>::new());
        assert!(!run.only("RESEARCH-").contains("## Ranking"), "{stop_at}");
        let states = run.events.stages();
        let count = |wanted| states.iter().filter(|(state, _)| *state == wanted).count();
        assert_eq!(count(StageState::Running), 0, "{stop_at}: {states:?}");
        assert_eq!(count(StageState::Failed), 1, "{stop_at}: {states:?}");
        for car in CARS {
            let row = run.events.row(car).map(|(state, _)| state);
            assert_ne!(row, Some(StageState::Running), "{stop_at}: {car}");
        }
        let item = run.item().await;
        assert_eq!(item.kind, ResearchKind::Compare, "{stop_at}");
        assert_eq!(item.status, ResearchStatus::Draft, "{stop_at}");
        assert!(item.invocation.is_some(), "a stopped item can be updated");
    }
}

#[tokio::test]
async fn test_no_model_is_refused_before_any_search() {
    let mut run = Run::new(car_web(), Model::default());
    run.model = None;
    let error = run.go(PROMPT, "").await.unwrap_err().to_string();
    assert!(error.contains("needs a model"), "{error}");
    assert_eq!(run.web.searches(), Vec::<String>::new());
    assert!(!run.item_dir().exists());
}

#[tokio::test]
async fn test_stages_and_rows_are_reported() {
    let run = Run::new(car_web(), Model::default());
    run.go(PROMPT, "").await.expect("the run finishes");

    let events = run.events.recipe();
    let Some(RecipeEvent::Stages { labels }) = events.first() else {
        panic!("the stages come first: {:?}", events.first());
    };
    let expected = [
        "Understand",
        "Find alternatives",
        "Your check",
        "Research",
        "Fill gaps",
        "Score",
        "Write",
    ];
    assert_eq!(*labels, expected);
    for (state, _) in run.events.stages() {
        assert!(state.is_finished(), "{:?}", run.events.stages());
    }
    // One row for each alternative, all at the end with every cell filled.
    let mut rows: Vec<(String, String, usize, usize, StageState)> = Vec::new();
    for event in &events {
        if let RecipeEvent::Row {
            id,
            label,
            state,
            done,
            total,
            ..
        } = event
        {
            rows.retain(|(known, ..)| known != id);
            rows.push((id.clone(), label.clone(), *done, *total, *state));
        }
    }
    let mut labels: Vec<&str> = rows.iter().map(|row| row.1.as_str()).collect();
    labels.sort_unstable();
    let mut cars = CARS[..5].to_vec();
    cars.sort_unstable();
    assert_eq!(labels, cars);
    assert!(
        rows.iter()
            .all(|row| (row.2, row.3, row.4) == (3, 3, StageState::Done))
    );
    let filled = run.events.tally("cells filled");
    assert!(filled.is_sorted(), "{filled:?}");
    assert_eq!(filled.last(), Some(&15));
    let read = run.events.tally("pages read");
    assert!(read.is_sorted(), "{read:?}");
    assert_eq!(read.last(), Some(&12), "2 round-ups and 2 pages a car");
    assert!(
        matches!(events.last(), Some(RecipeEvent::Result { .. })),
        "{:?}",
        events.last()
    );
}

// --- the type and the files on disk ----------------------------------------

#[tokio::test]
async fn test_the_type_is_on_disk_after_a_finished_run() {
    let run = Run::new(car_web(), Model::default());
    run.go(PROMPT, "--tag cars")
        .await
        .expect("the run finishes");
    assert!(run.only("RESEARCH-").contains("\ntype: compare\n"));
    let item = run.item().await;
    assert_eq!(item.kind, ResearchKind::Compare);
    assert_eq!(item.status, ResearchStatus::Complete);
    assert_eq!(item.topic, PROMPT);
    assert_eq!(item.tags, ["cars"]);
    assert!(item.invocation.unwrap().contains("--type compare"));
}

#[tokio::test]
async fn test_a_failed_update_keeps_the_earlier_files() {
    let mut run = Run::new(car_web(), Model::default());
    run.go(PROMPT, "").await.expect("the first run");
    let before = run.dated_files();
    run.model = Some(Arc::new(Model {
        fails_on: Some(READ),
        ..Model::default()
    }));
    let error = run.go(PROMPT, "").await.unwrap_err().to_string();
    assert!(error.contains("the model is down"), "{error}");
    assert_eq!(run.dated_files(), before);
    assert!(run.only("RESEARCH-").contains("## Ranking"));
    assert!(!run.only("RESEARCH-").contains("sources: 0"));
    let states = run.events.stages();
    assert_eq!(states[3].0, StageState::Failed, "{states:?}");
    assert!(states[3].1.contains("the model is down"), "{states:?}");
}

#[tokio::test]
async fn test_a_broken_plan_stops_the_run_and_stays() {
    let run = Run::new(car_web(), Model::default());
    run.go(PROMPT, "").await.expect("the first run");
    let before = run.web.searches().len();
    let path = run.item_dir().join("plan.json");
    std::fs::write(&path, "{ not json").unwrap();
    let error = run.go(PROMPT, "").await.unwrap_err().to_string();
    assert!(error.contains("plan.json"), "{error}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");
    assert_eq!(run.web.searches().len(), before);
}

#[tokio::test]
async fn test_a_missing_plan_is_found_again() {
    let run = Run::new(car_web(), Model::default());
    run.go(PROMPT, "").await.expect("the first run");
    std::fs::remove_file(run.item_dir().join("plan.json")).unwrap();
    run.go(PROMPT, "").await.expect("the update");
    assert_eq!(names(&run.plan()), CARS[..5]);
    assert_eq!(run.model().asks(UNDERSTAND), 2);
}

// --- the review ------------------------------------------------------------

#[tokio::test]
async fn test_an_unusable_review_is_an_error_and_a_cancel_stops() {
    type Edit = fn(RecipePlan) -> ReviewDecision;
    let empty: [(Edit, &str); 2] = [
        (
            |mut plan| {
                plan.properties.clear();
                ReviewDecision::Approve(plan)
            },
            "property",
        ),
        (
            |mut plan| {
                for option in &mut plan.alternatives {
                    option.name = "  ".into();
                }
                ReviewDecision::Approve(plan)
            },
            "alternative",
        ),
    ];
    for (edit, missing) in empty {
        let mut run = Run::new(car_web(), Model::default());
        run.gate = Some(Review::new(edit));
        let error = run.go(PROMPT, "").await.unwrap_err().to_string();
        assert!(error.contains(missing), "{error}");
        assert_eq!(run.files("plan.json"), Vec::<PathBuf>::new());
    }
    let mut run = Run::new(car_web(), Model::default());
    run.gate = Some(Review::new(|_| ReviewDecision::Cancel));
    let outcome = run.go(PROMPT, "").await;
    assert!(matches!(outcome, Err(ResearchError::Cancelled)));
    assert_eq!(run.item().await.status, ResearchStatus::Draft);
    assert_eq!(run.events.stages()[2].0, StageState::Failed);
}

/// A gate that takes `0` to answer.
struct SlowReview(Duration);

#[async_trait]
impl RecipeGate for SlowReview {
    async fn review(&self, _name: &str, _topic: &str, plan: RecipePlan) -> ReviewDecision {
        tokio::time::sleep(self.0).await;
        ReviewDecision::Approve(plan)
    }
}

#[tokio::test]
async fn test_waiting_for_the_review_does_not_use_up_the_web_time() {
    let mut run = Run::new(car_web(), Model::default());
    run.gate = Some(Arc::new(SlowReview(Duration::from_millis(3_200))));
    run.go(PROMPT, "--web-time 3")
        .await
        .expect("the run finishes");
    let comparison = run.comparison();
    let filled = |cell: &&_| {
        let cell: &codemason_research::recipe::compare::Cell = cell;
        cell.state != CellState::Missing
    };
    assert_eq!(comparison.cells.iter().flatten().filter(filled).count(), 15);
}

// --- limits and failures ---------------------------------------------------

#[tokio::test]
async fn test_a_page_is_fetched_once_in_a_run() {
    let mut web = car_web();
    // A round-up that also states a value, and that every search finds.
    let mut page = round_up("https://three.com/best?utm_source=x", &CARS[..5]);
    page.body
        .push_str("\nThe Ford Puma price is 20,000 GBP.\nThe Kia Niro price is 22,000 GBP.");
    page.found_by = String::new();
    web.pages.insert(0, page);
    let run = Run::new(web, Model::default());
    run.go(PROMPT, "").await.expect("the run finishes");

    let mut fetches = run.web.fetches();
    let all = fetches.len();
    fetches.sort_unstable();
    fetches.dedup();
    assert_eq!(fetches.len(), all, "a page was fetched twice");
    // Read for finding options, and used for the cells of both cars.
    let comparison = run.comparison();
    for car in [0, 1] {
        let sites: Vec<&str> = comparison.cells[car][0]
            .values
            .iter()
            .map(|found| found.site.as_str())
            .collect();
        assert!(sites.contains(&"three.com"), "{sites:?}");
    }
    assert_eq!(run.events.tally("pages read").last(), Some(&all));
}

#[tokio::test]
async fn test_the_web_time_limit_ends_the_search_and_not_the_run() {
    let mut web = car_web();
    web.slow = Duration::from_secs(60);
    let run = Run::new(web, Model::default());
    run.go(PROMPT, "--web-time 2")
        .await
        .expect("goes on to score");
    let comparison = run.comparison();
    let missing = comparison.cells.iter().flatten();
    assert!(
        missing
            .into_iter()
            .any(|cell| cell.state == CellState::Missing)
    );
    let report = run.only("RESEARCH-");
    assert!(report.contains("time limit"), "{report}");
}

#[tokio::test]
async fn test_all_options_share_one_search_limit() {
    let run = Run::new(car_web(), Model::default());
    run.go(PROMPT, "--max-search-calls 6")
        .await
        .expect("goes on with what it has");
    assert_eq!(run.web.searches().len(), 6);
    let report = run.only("RESEARCH-");
    assert!(report.contains("limit of 6 searches"), "{report}");
}

#[tokio::test]
async fn test_failing_searches_for_every_option_are_an_error() {
    let mut web = car_web();
    web.broken = Some(" ");
    let run = Run::new(web, two_named());
    let error = run.go(TWO, "").await.unwrap_err().to_string();
    assert!(error.contains("no pages could be read"), "{error}");
    assert_eq!(run.files("COMPARISON-"), Vec::<PathBuf>::new());
}

#[tokio::test]
async fn test_a_failed_page_is_skipped_and_conflicts_keep_a_choice() {
    let mut web = car_web();
    // Two sites disagree on the price of the Puma, and settling it fails.
    web.pages.push(car_page(
        "https://c.com/Ford-Puma",
        "Ford Puma",
        &[("price", "99,000 GBP")],
    ));
    let run = Run::new(
        web,
        Model {
            fails_on: Some(SETTLE),
            ..two_named()
        },
    );
    // Three pages a search at deep, so the third one is read.
    run.go(TWO, "--depth deep").await.expect("the run finishes");
    let comparison = run.comparison();
    assert_eq!(comparison.cells[0][0].state, CellState::Conflict);
    assert_eq!(comparison.cells[0][0].shown().unwrap().value, "20,000 GBP");
    let report = run.only("RESEARCH-");
    assert!(
        report.contains("conflicting values for Ford Puma"),
        "{report}"
    );

    // The model fails on the pages of b.com only.
    let run = Run::new(
        car_web(),
        Model {
            fails_on: Some("range is"),
            ..two_named()
        },
    );
    run.go(TWO, "").await.expect("the other pages are used");
    let comparison = run.comparison();
    assert_eq!(comparison.cells[0][0].state, CellState::Single);
    assert_eq!(comparison.cells[0][2].state, CellState::Missing);
    let report = run.only("RESEARCH-");
    assert!(
        report.contains("b.com"),
        "the note names the page: {report}"
    );
}

#[tokio::test]
async fn test_url_cloak_defangs_every_address() {
    let run = Run::new(car_web(), Model::default());
    run.go(PROMPT, "--url-cloak")
        .await
        .expect("the run finishes");
    let report = run.only("RESEARCH-");
    assert!(report.contains("`hxxps://a[.]com/Ford-Puma`"), "{report}");
    for text in [report, run.only("CORPA-")] {
        assert!(!text.contains("https://"), "{text}");
    }
}

// --- the outcome and the comparison file -----------------------------------

#[tokio::test]
async fn test_the_outcome_says_what_was_found_and_done() {
    let run = Run::new(car_web(), Model::default());
    let outcome = run.go(PROMPT, "").await.expect("the run finishes");
    let headline = "Ford Puma scores highest, with 9.0 out of 10.";
    assert_eq!(outcome.headline.as_deref(), Some(headline));
    let work = outcome.work.expect("the work of a comparison");
    assert_eq!(work.asks, run.model().all_asks());
    assert_eq!(work.searches, run.web.searches().len());
    assert_eq!(work.pages, run.web.fetches().len());
    let expected = format!(
        "; {} model requests, {} searches, {} pages read. {headline}",
        work.asks, work.searches, work.pages
    );
    assert_eq!(outcome.recipe_suffix(), expected);
    let events = run.events.recipe();
    let Some(RecipeEvent::Result {
        headline: shown,
        open,
    }) = events.last()
    else {
        panic!("{:?}", events.last());
    };
    assert_eq!(*shown, summary_line(&run.comparison()));
    assert!(shown.starts_with("Best: "), "{shown}");
    let report = run.files("RESEARCH-").remove(0);
    let report = report.file_name().unwrap().to_string_lossy();
    assert_eq!(open.as_deref(), Some(&*report));
}

#[tokio::test]
async fn test_outcome_names_the_comparison_file() {
    let run = Run::new(car_web(), Model::default());
    let outcome = run.go(PROMPT, "").await.expect("the run finishes");
    assert_eq!(outcome.recipe_file, run.files("COMPARISON-").pop());
}

#[tokio::test]
async fn test_load_comparison_reads_edited_files_and_refuses_newer_ones() {
    let run = Run::new(car_web(), Model::default());
    run.go(PROMPT, "").await.expect("the run finishes");
    let path = run.files("COMPARISON-").remove(0);
    let loaded = load_comparison(&path).expect("as written");
    assert_eq!(loaded, run.comparison());

    let mut edited = serde_json::to_value(&loaded).unwrap();
    edited["scores"] = json!([[99, -3, 7.6], ["high", null]]);
    edited["cells"] = json!([[]]);
    for part in ["verdict", "excluded", "notes", "window"] {
        edited.as_object_mut().unwrap().remove(part);
    }
    std::fs::write(&path, edited.to_string()).unwrap();
    let loaded = load_comparison(&path).expect("an edited file");
    assert_eq!(
        loaded.scores,
        [vec![Some(10), Some(0), Some(8)], vec![None, None]]
    );
    assert_eq!(loaded.ranking().len(), 5);
    assert!(render_report(&loaded).contains("Ford Puma"));

    let file = path.file_name().unwrap().to_string_lossy().into_owned();
    // The rest of a newer file may be unknown to this build.
    for text in [r#"{"version": 2, "cells": "new"}"#, "not json"] {
        std::fs::write(&path, text).unwrap();
        let error = load_comparison(&path).unwrap_err().to_string();
        assert!(error.contains(&file), "{error}");
    }
    let gone = path.with_file_name("COMPARISON-2000-01-01.json");
    let error = load_comparison(&gone).unwrap_err().to_string();
    assert!(error.contains("COMPARISON-2000-01-01.json"), "{error}");
}

// --- a run on a later day --------------------------------------------------

const FIRST_DAY: &str = "2026-01-02";

/// The files of `before` are as they were.
fn assert_unchanged(before: &[(PathBuf, String)]) {
    for (path, text) in before {
        assert_eq!(
            &std::fs::read_to_string(path).unwrap(),
            text,
            "{}",
            path.display()
        );
    }
}

#[tokio::test]
async fn test_a_later_update_is_what_opens_and_is_searched() {
    let mut run = Run::new(car_web(), Model::default());
    run.go(PROMPT, "").await.expect("the first run");
    run.date_back(FIRST_DAY).await;
    let before = run.dated_files();
    assert_eq!(before.len(), 3);

    let mut web = car_web();
    for page in &mut web.pages {
        page.body = page.body.replace("20,000 GBP", "77,777 GBP");
    }
    run.web = Arc::new(web);
    run.go(PROMPT, "").await.expect("the update");

    assert_unchanged(&before);
    let newest = run.files("RESEARCH-").pop().unwrap();
    assert_ne!(newest, before[0].0);
    assert_eq!(run.opened().await, newest);
    assert_eq!(run.found("77,777").await, std::slice::from_ref(&newest));
    let manager = ResearchManager::new(run.root());
    let listed = manager.list(false).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].status, ResearchStatus::Complete);
    assert_eq!(listed[0].created_at.date_naive(), Utc::now().date_naive());

    // A third run on the same day leaves the first report alone too.
    run.go(PROMPT, "").await.expect("another update");
    assert_unchanged(&before);
    assert_eq!(run.opened().await, newest);
}

#[tokio::test]
async fn test_a_later_update_that_fails_or_stops_keeps_the_good_report() {
    for stops in [false, true] {
        let mut run = Run::new(car_web(), Model::default());
        run.go(PROMPT, "").await.expect("the first run");
        run.date_back(FIRST_DAY).await;
        let before = run.dated_files();
        run.model = Some(Arc::new(Model {
            fails_on: (!stops).then_some(READ),
            stops_on: stops.then(|| (READ, run.cancel.clone())),
            ..Model::default()
        }));
        run.go(PROMPT, "").await.expect_err("no update");

        assert_eq!(run.dated_files(), before, "stops: {stops}");
        assert_eq!(run.opened().await, before[0].0);
        assert_eq!(run.found("20,000 GBP").await, [before[0].0.clone()]);
        assert_eq!(run.item().await.status, ResearchStatus::Complete);
    }
}

#[tokio::test]
async fn test_an_item_stopped_on_one_day_is_completed_on_another() {
    let mut run = Run::new(car_web(), Model::default());
    run.model = Some(Arc::new(Model {
        stops_on: Some((READ, run.cancel.clone())),
        ..Model::default()
    }));
    run.go(PROMPT, "").await.expect_err("stopped");
    run.date_back(FIRST_DAY).await;
    let before = run.dated_files();

    run.cancel = RunCancel::new();
    run.model = Some(Arc::new(Model::default()));
    run.go(PROMPT, "").await.expect("the update");

    assert_unchanged(&before);
    let newest = run.files("RESEARCH-").pop().unwrap();
    assert_ne!(newest, before[0].0);
    assert_eq!(run.opened().await, newest);
    assert_eq!(run.found("20,000 GBP").await, [newest]);
    assert_eq!(run.item().await.status, ResearchStatus::Complete);
}

#[tokio::test]
async fn test_a_file_that_cannot_be_written_leaves_no_run_in_progress() {
    // A new item, whose pages cannot be saved.
    let mut run = Run::new(car_web(), Model::default());
    run.model = Some(Arc::new(Model {
        stops_on: Some((READ, run.cancel.clone())),
        ..Model::default()
    }));
    run.go(PROMPT, "").await.expect_err("stopped");
    let sources = run.item_dir().join("sources");
    std::fs::remove_dir_all(&sources).unwrap();
    std::fs::write(&sources, "in the way").unwrap();
    run.cancel = RunCancel::new();
    run.model = Some(Arc::new(Model::default()));
    let error = run.go(PROMPT, "").await.unwrap_err();
    assert!(matches!(error, ResearchError::Io(_)), "{error}");
    assert_eq!(run.item().await.status, ResearchStatus::Draft);

    // A finished item, whose comparison cannot be saved.
    let run = Run::new(car_web(), Model::default());
    run.go(PROMPT, "").await.expect("the first run");
    let comparison = run.files("COMPARISON-").remove(0);
    std::fs::remove_file(&comparison).unwrap();
    std::fs::create_dir(&comparison).unwrap();
    let error = run.go(PROMPT, "").await.unwrap_err();
    assert!(matches!(error, ResearchError::Io(_)), "{error}");
    assert_eq!(run.item().await.status, ResearchStatus::Complete);
    assert!(!run.only("RESEARCH-").contains("sources: 0"));
}

// --- the time for the second look ------------------------------------------

#[tokio::test]
async fn test_gaps_left_for_lack_of_time_are_owned_up_to() {
    let slow = Duration::from_secs(5);
    let boot = "The Ford Puma boot space is";
    let without_range = || {
        let mut web = car_web();
        web.pages
            .retain(|page| page.url != "https://b.com/Ford-Puma");
        web
    };
    // The first page found in the gap round leaves a gap for the second one.
    let mut two_rounds = without_range();
    for page in &mut two_rounds.pages {
        if page.url == "https://a.com/Ford-Puma" {
            page.body = "Our Ford Puma review.\nThe Ford Puma price is 1 GBP.".into();
        }
    }
    let mut late = car_page(
        "https://c.com/Ford-Puma",
        "Ford Puma",
        &[("boot space", "456 litres")],
    );
    late.found_by = "Ford Puma boot space range".into();
    two_rounds.pages.push(late);
    let cases = [
        ("before the first round", without_range(), "", true),
        ("between the rounds", two_rounds, "--depth deep", true),
        ("no gaps", car_web(), "", false),
    ];
    for (case, web, flags, noted) in cases {
        let run = Run::new(
            web,
            Model {
                slow_on: Some((boot, slow)),
                ..Model::default()
            },
        );
        run.go(PROMPT, &format!("--web-time 4 {flags}"))
            .await
            .expect("the run finishes");
        let report = run.only("RESEARCH-");
        assert_eq!(report.contains("time limit"), noted, "{case}: {report}");
    }
}

// --- hostile pages ---------------------------------------------------------

#[tokio::test]
async fn test_nothing_a_page_says_is_live_in_the_companion() {
    const HOSTILE: &str = "![x](https://evil.test/p.png)";
    for cloak in [false, true] {
        let cars = [HOSTILE, "Ford Puma"];
        let mut undated = round_up("https://old.com/![y](https://evil.test/d.png)", &cars);
        undated.published_at = None;
        let mut web = Web::new(vec![
            round_up("https://one.com/best", &cars),
            round_up("https://two.com/best", &cars),
            undated,
            car_page("https://a.com/x", HOSTILE, &[("price", "1 GBP")]),
            car_page("https://a.com/puma", "Ford Puma", &[("price", "2 GBP")]),
        ]);
        web.title = Some("![z](https://evil.test/t.png) | [w](https://evil.test/w)");
        let run = Run::new(web, Model::default());
        let flags = if cloak { "--url-cloak" } else { "" };
        run.go(PROMPT, &format!("--age 30d {flags}"))
            .await
            .expect("the run finishes");
        let corpa = run.only("CORPA-");
        let search = corpa.lines().find(|line| line.starts_with("- !"));
        assert!(search.is_some(), "the option is searched for: {corpa}");
        let dropped = corpa.split("## Dropped Pages").nth(1).unwrap();
        assert!(dropped.contains("old"), "the page is dropped: {corpa}");
        for mark in ["![", "[w](", "[x](", "[y](", "[z]("] {
            assert!(!corpa.contains(mark), "{mark} in {corpa}");
        }
        assert!(!corpa.contains("](https://evil.test"), "{corpa}");
        if cloak {
            for address in ["https", "http:", "evil.test", "old.com"] {
                assert!(!corpa.contains(address), "{address} in {corpa}");
            }
        }
    }
}

// --- what the card is told --------------------------------------------------

/// The sentences sent to the card, each once.
fn card_notes(run: &Run) -> Vec<String> {
    let events = run.events.recipe().into_iter();
    let notes = events.filter_map(|event| match event {
        RecipeEvent::Note { text } => Some(text),
        _ => None,
    });
    notes.collect()
}

#[tokio::test]
async fn test_the_card_is_told_which_named_alternatives_were_left_out() {
    let run = Run::new(car_web(), Model::default());
    let flags: String = (1..=14).map(|n| format!("--alternative Car{n} ")).collect();
    run.go(PROMPT, &flags).await.expect("the run finishes");
    let cut = "You named 14 alternatives; the first 12 were used.";
    let notes = card_notes(&run);
    assert_eq!(notes.iter().filter(|n| *n == cut).count(), 1, "{notes:?}");
    let events = run.events.recipe();
    let told = events
        .iter()
        .position(|event| matches!(event, RecipeEvent::Note { .. }));
    let row = events
        .iter()
        .position(|event| matches!(event, RecipeEvent::Row { .. }));
    assert!(told < row, "it is told before the research");
}

/// Also when the list of an earlier run, edited by hand, is too long.
#[tokio::test]
async fn test_the_card_is_told_what_a_saved_list_leaves_out() {
    let mut run = Run::new(car_web(), Model::default());
    run.go(PROMPT, "").await.expect("the first run");
    let mut plan = run.plan();
    let car = plan.alternatives[0].clone();
    plan.alternatives.extend((1..=12).map(|n| Alternative {
        name: format!("Car{n}"),
        ..car.clone()
    }));
    let left_out = plan.alternatives.len() - 12;
    let last = format!("Car{}.", 12);
    let text = serde_json::to_string(&plan).unwrap();
    std::fs::write(run.item_dir().join("plan.json"), text).unwrap();
    run.events = Arc::default();
    run.go(PROMPT, "").await.expect("the update");
    let notes = card_notes(&run);
    assert_eq!(notes.len(), 1, "{notes:?}");
    let start = "A comparison holds 12 alternatives, so these were left out: ";
    let names = notes[0].strip_prefix(start).expect("the sentence");
    assert_eq!(names.split(", ").count(), left_out, "{names}");
    assert!(names.ends_with(&last), "{names}");
}

/// A comparison never asks a question while it runs, however it ends.
#[tokio::test]
async fn test_a_comparison_that_ends_early_has_no_question() {
    let mut run = Run::new(car_web(), Model::default());
    run.gate = Some(Review::new(|_| ReviewDecision::Cancel));
    run.go(PROMPT, "").await.expect_err("it is cancelled");
    run.model = Some(Arc::new(Model {
        fails_on: Some(READ),
        ..Model::default()
    }));
    run.gate = None;
    run.go(PROMPT, "").await.expect_err("the model is down");
    let events = run.events.recipe();
    assert!(!events.contains(&RecipeEvent::Question), "{events:?}");
}
