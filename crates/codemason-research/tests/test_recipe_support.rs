//! Source support in comparisons and trackers: the lines, and whole runs over a
//! stub web and a scripted model.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::{DateTime, TimeZone, Utc};
use codemason_research::SiteType::{Academic, Blog, Company, News, Official, Unknown};
use codemason_research::ask::ask;
use codemason_research::deck::{DeckElement, diff_reports, parse_report};
use codemason_research::export::parse_references;
use codemason_research::recipe::compare::{
    Cell, Comparison, Verdict, cell_support, comparison_changes, load_comparison, option_support,
    render_cloaked_report, render_report, resolve_conflicts, settle,
};
use codemason_research::recipe::track::{
    Ending, Snapshot, TrackItem, item_support, render_current,
};
use codemason_research::recipe::{Alternative, Better, Evidence, Property, RecipePlan};
use codemason_research::{
    AskModel, Copies, ExportFormat, ExportWhich, NoopAnalysisEngine, NoopObserver, RecipeEvent,
    RecipeModel, ResearchError, ResearchKind, ResearchManager, ResearchRunRequest, ResearchSession,
    RunCancel, RunOutcome, SessionEvent, SessionObserver, SiteType, StageState, TextPrint,
    WebFetchTool, WebFetchedPage, WebGatherer, WebSearchHit, WebSearchTool, build_session_config,
    export_item, support_line,
};
use serde_json::{Value, json};

// --- a comparison without a run --------------------------------------------

fn ev(value: &str, site: &str) -> Evidence {
    Evidence {
        value: value.into(),
        quote: format!("It has {value}."),
        url: format!("https://{site}/1"),
        title: format!("About {site}"),
        site: site.into(),
        published: None,
    }
}

fn property(name: &str, better: Better) -> Property {
    Property {
        name: name.into(),
        look_for: name.into(),
        better,
        weight: 3,
    }
}

fn types(of: &[(&str, SiteType)]) -> BTreeMap<String, SiteType> {
    of.iter()
        .map(|(site, kind)| ((*site).to_string(), *kind))
        .collect()
}

fn copies(of: &[(&str, &str)]) -> Copies {
    let pairs = of.iter();
    pairs
        .map(|(a, b)| ((*a).to_string(), (*b).to_string()))
        .collect()
}

/// A Puma with a price on two sites and a comfort on one, a Niro with one price
/// and a Juke with nothing.
fn sample() -> Comparison {
    let option = |name: &str| Alternative {
        name: name.into(),
        sites: 0,
        yours: true,
        named_by: Vec::new(),
    };
    Comparison {
        version: 1,
        topic: "small SUVs".into(),
        plan: RecipePlan {
            kind: ResearchKind::Compare,
            ranked_by: "best".into(),
            alternatives: vec![option("Puma"), option("Niro"), option("Juke")],
            also_seen: Vec::new(),
            item_kind: "car".into(),
            properties: vec![
                property("Price", Better::Lower),
                property("Comfort", Better::Judgement),
            ],
        },
        cells: vec![
            vec![
                settle(vec![ev("26,000", "gov.uk"), ev("26,000", "news.example")]),
                settle(vec![ev("Soft", "ford.example")]),
            ],
            vec![settle(vec![ev("29,000", "blog.example")]), settle(vec![])],
            vec![settle(vec![]), settle(vec![])],
        ],
        scores: vec![
            vec![Some(8), Some(9)],
            vec![Some(6), None],
            vec![None, None],
        ],
        verdict: Verdict::default(),
        excluded: Vec::new(),
        notes: Vec::new(),
        window: None,
        site_types: types(&[
            ("gov.uk", Official),
            ("news.example", News),
            ("ford.example", Company),
            ("blog.example", Blog),
        ]),
        copies: Copies::default(),
    }
}

/// The text of one `##` section.
fn section<'a>(report: &'a str, heading: &str) -> &'a str {
    let from = report.split_once(&format!("## {heading}\n")).expect(report);
    let end = from.1.find("\n## ").unwrap_or(from.1.len());
    &from.1[..end]
}

fn cell_score(comparison: &Comparison, option: usize, property: usize) -> Option<u8> {
    cell_support(comparison, option, property).map(|support| support.score)
}

#[test]
fn test_values_and_options_show_support() {
    let report = render_report(&sample());
    let options = section(&report, "Alternatives");
    for line in [
        "- Price: 26,000 [#1] [#2] - Source support: 6/10. 2 independent sites: 1 government, \
         1 news. No conflicting source found.\n",
        "- Comfort: Soft [#4] - Source support: 2/10. 1 independent site: 1 company.",
        "- Price: 29,000 [#3] - Source support: 1/10. 1 independent site: 1 blog.",
    ] {
        assert!(options.contains(line), "{line:?} is not in {options}");
    }
    // An empty cell has no line and does not lower the mean.
    assert_eq!(options.matches("Source support: ").count(), 3, "{options}");
    let ranking = section(&report, "Ranking");
    for line in [
        "| Rank | Alternative | Score | Coverage | Source support |\n",
        "| 1 | Puma | 8.5 | 100% | 4.0/10 |\n",
        "| 2 | Niro | 6.0 | 50% | 1.0/10 |\n",
        "| Juke | - | 0%, too little found to recommend | - |\n",
        "Source support is the average over the values found",
        "to the nearest tenth",
    ] {
        assert!(ranking.contains(line), "{line:?} is not in {ranking}");
    }
    let references = section(&report, "References Index");
    assert!(references.contains("| Published | Site type |\n"));
    assert!(references.contains("| - | government |\n"), "{references}");
    assert!(references.contains("| - | blog |\n"), "{references}");
}

#[test]
fn test_the_mean_is_rounded_to_the_nearest_tenth() {
    let mut comparison = sample();
    let score = |kinds: &[SiteType]| {
        let sites: Vec<String> = (0..kinds.len()).map(|n| format!("s{n}.example")).collect();
        sites
            .iter()
            .map(|site| ev("5", site))
            .collect::<Vec<Evidence>>()
    };
    comparison.plan.properties = vec![
        property("A", Better::Judgement),
        property("B", Better::Judgement),
        property("C", Better::Judgement),
    ];
    // Two news sites give 6, one gives 3.
    comparison.site_types = types(&[("s0.example", News), ("s1.example", News)]);
    let (two, one) = (score(&[News, News]), score(&[News]));
    comparison.cells = vec![vec![
        settle(two.clone()),
        settle(one.clone()),
        settle(one.clone()),
    ]];
    assert_eq!(cell_score(&comparison, 0, 0), Some(6));
    assert_eq!(cell_score(&comparison, 0, 1), Some(3));
    assert_eq!(option_support(&comparison, 0), Some(4.0));
    comparison.cells = vec![vec![settle(two.clone()), settle(two), settle(one)]];
    assert_eq!(option_support(&comparison, 0), Some(5.0));
    let of = |scores: &[u8]| {
        let mut comparison = comparison.clone();
        let cell = |score: &u8| match score {
            6 => comparison.cells[0][0].clone(),
            3 => comparison.cells[0][2].clone(),
            _ => settle(vec![ev("5", "gov.uk")]),
        };
        let cells: Vec<Cell> = scores.iter().map(cell).collect();
        let properties = scores.iter().map(|_| property("A", Better::Judgement));
        comparison.plan.properties = properties.collect();
        comparison.cells = vec![cells];
        option_support(&comparison, 0)
    };
    assert_eq!(of(&[6, 5]), Some(5.5));
    assert_eq!(of(&[6, 6, 5]), Some(5.7), "5.666");
    assert_eq!(of(&[5, 5, 6]), Some(5.3), "5.333");
    assert_eq!(of(&[6, 6, 6, 3]), Some(5.3), "a half goes up: 5.25");
    assert_eq!(option_support(&comparison, 9), None);
}

#[test]
fn test_support_never_changes_the_ranking() {
    let strong = sample();
    let mut weak = sample();
    // The leader has the worst sites, and one text on both.
    weak.site_types = types(&[
        ("gov.uk", Unknown),
        ("news.example", Blog),
        ("ford.example", Blog),
        ("blog.example", Academic),
    ]);
    weak.copies = copies(&[("https://gov.uk/1", "https://news.example/1")]);
    assert_ne!(option_support(&strong, 0), option_support(&weak, 0));
    assert!(option_support(&weak, 0) < option_support(&weak, 1));
    assert_eq!(strong.ranking(), weak.ranking());
    let (one, other) = (render_report(&strong), render_report(&weak));
    assert_eq!(
        section(&one, "Executive Summary"),
        section(&other, "Executive Summary")
    );
    let rows = |report: &str| -> Vec<String> {
        let rows = section(report, "Ranking").lines();
        rows.filter_map(|row| Some(row.trim_end_matches(" |").rsplit_once(" | ")?.0.to_string()))
            .collect()
    };
    assert_eq!(rows(&one), rows(&other));
    let changes = comparison_changes(Some(&strong), &weak);
    assert_eq!(changes, comparison_changes(Some(&strong), &strong));
    assert!(changes.cells.is_empty() && changes.ranking.is_none());
}

#[test]
fn test_a_makers_page_counts_more_for_a_number_than_for_a_judgement() {
    let mut comparison = sample();
    comparison.cells[0][0] = settle(vec![ev("26,000", "ford.example")]);
    for (better, score) in [
        (Better::Lower, 3),
        (Better::Higher, 3),
        (Better::Judgement, 2),
    ] {
        comparison.plan.properties[0].better = better;
        assert_eq!(cell_score(&comparison, 0, 0), Some(score), "{better:?}");
    }
}

#[test]
fn test_a_conflicted_cell_scores_lower() {
    let mut comparison = sample();
    let agreed = cell_score(&comparison, 0, 0).unwrap();
    let mut values = comparison.cells[0][0].values.clone();
    values.push(ev("31,000", "academy.example"));
    comparison
        .site_types
        .insert("academy.example".into(), Academic);
    comparison.cells[0][0] = settle(values);
    let support = cell_support(&comparison, 0, 0).unwrap();
    assert_eq!((support.score, support.conflict), (agreed - 2, Some(true)));
    // The site that says otherwise backs another value.
    assert_eq!(support.sites, BTreeMap::from([(Official, 1), (News, 1)]));
    assert!(render_report(&comparison).contains("A conflicting source was found.\n"));
}

/// The pages of a value in other words back the shown one, in the run and when
/// the file is read again.
#[tokio::test]
async fn test_a_value_in_other_words_backs_the_shown_one() {
    let mut comparison = sample();
    let alone = cell_score(&comparison, 0, 1).unwrap();
    comparison.cells[0][1] = settle(vec![
        ev("Soft", "ford.example"),
        ev("Hard", "blog.example"),
        ev("Comfortable", "gov.uk"),
    ]);
    let model = RecipeModel::new(
        Arc::new(Fixed(
            r#"[{"property": 1, "choice": 2, "same": [0]}]"#.into(),
        )),
        Arc::new(NoopObserver),
        RunCancel::new(),
    );
    let properties = comparison.plan.properties.clone();
    resolve_conflicts(&model, "Puma", &properties, &mut comparison.cells[0])
        .await
        .unwrap();
    let support = cell_support(&comparison, 0, 1).unwrap();
    assert_eq!(support.conflict, Some(true));
    assert_eq!(support.sites, BTreeMap::from([(Official, 1), (Company, 1)]));
    let report = render_report(&comparison);
    // `blog.example` is source 3, which also gives a price.
    assert!(
        report.contains("| Comfort | Comfortable [#4] [#1] (others: Hard [#3]) |"),
        "{report}"
    );
    let gaps = section(&report, "Conflicts and gaps");
    assert!(
        gaps.contains("- Puma, Comfort: Comfortable (ford.example"),
        "{gaps}"
    );
    assert!(gaps.contains("; Hard (blog.example"), "{gaps}");

    let stored = serde_json::to_string(&comparison).unwrap();
    let read: Comparison = serde_json::from_str(&stored).unwrap();
    assert_eq!(render_report(&read), report);
    assert_eq!(cell_support(&read, 0, 1), Some(support));

    // Without the one that differs there is no conflict left.
    comparison.cells[0][1] = settle(vec![ev("Soft", "ford.example"), ev("Kind", "gov.uk")]);
    let model = RecipeModel::new(
        Arc::new(Fixed(
            r#"[{"property": 1, "choice": 0, "same": [1]}]"#.into(),
        )),
        Arc::new(NoopObserver),
        RunCancel::new(),
    );
    resolve_conflicts(&model, "Puma", &properties, &mut comparison.cells[0])
        .await
        .unwrap();
    let support = cell_support(&comparison, 0, 1).unwrap();
    assert_eq!(support.conflict, Some(false));
    assert!(support.score > alone, "{} {alone}", support.score);
    let report = render_report(&comparison);
    assert!(
        report.contains("No sources disagree on a value."),
        "{report}"
    );
}

/// Gives the same reply to every ask.
struct Fixed(String);

#[async_trait]
impl AskModel for Fixed {
    async fn complete(&self, _system: &str, _prompt: &str) -> anyhow::Result<String> {
        Ok(self.0.clone())
    }
}

#[test]
fn test_copies_of_one_text_count_once_in_a_cell() {
    let mut comparison = sample();
    // In either order, and however the address is spelled.
    for pair in [
        ("https://gov.uk/1", "https://news.example/1"),
        ("https://NEWS.example/1#top", "https://gov.uk/1"),
    ] {
        comparison.copies = copies(&[pair]);
        let support = cell_support(&comparison, 0, 0).unwrap();
        assert_eq!(support.sites, BTreeMap::from([(Official, 1)]), "{pair:?}");
    }
    // Both are copies of a page that gives this cell no value.
    comparison.copies = copies(&[
        ("https://gov.uk/1", "https://x.example/"),
        ("https://news.example/1", "https://x.example/"),
    ]);
    assert_eq!(cell_score(&comparison, 0, 0), Some(6));
}

// --- the stub web ----------------------------------------------------------

#[derive(Clone)]
struct Page {
    host: &'static str,
    /// A search finds the page when its query holds this.
    found_by: &'static str,
    facts: String,
    /// Pages with the same wording carry nearly the same text, and `a+b` holds
    /// the texts of both `a` and `b`.
    wording: &'static str,
    day: u32,
}

fn page(host: &'static str, found_by: &'static str, facts: &str) -> Page {
    Page {
        host,
        found_by,
        facts: facts.into(),
        wording: host,
        day: 1,
    }
}

impl Page {
    fn worded(mut self, wording: &'static str) -> Self {
        self.wording = wording;
        self
    }
}

#[derive(Default)]
struct Web(Vec<Page>);

#[async_trait]
impl WebSearchTool for Web {
    async fn search(&self, query: &str, max: usize) -> anyhow::Result<Vec<WebSearchHit>> {
        let found = self.0.iter().filter(|page| query.contains(page.found_by));
        let hits = found.take(max).map(|page| WebSearchHit {
            url: format!("https://{}/", page.host),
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
        let wanted = |page: &&Page| url == format!("https://{}/", page.host);
        let Some(page) = self.0.iter().find(wanted) else {
            anyhow::bail!("404");
        };
        let words = page.wording.split('+');
        let words = words.flat_map(|word| (0..150).map(move |n| format!("{word}{n}")));
        let words: Vec<String> = words.collect();
        Ok(WebFetchedPage {
            published_at: Some(day(page.day)),
            url: url.into(),
            title: format!("{} by {}", page.found_by, page.host),
            body: Arc::from(format!(
                "{}\nAll about {}.\n{}",
                page.facts,
                page.found_by,
                words.join(" ")
            )),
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

fn day(day: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, day, 0, 0, 0).unwrap()
}

// --- the scripted model ----------------------------------------------------

const SITES: &str = "Sort each website";

/// Reads each line "The X P is V." as the value V of the property P of option X,
/// and each line "X is out." as an item with the price in "X price is V.".
#[derive(Default)]
struct Model {
    /// The type it gives a site. It says nothing about any other one.
    knows: Vec<(&'static str, &'static str)>,
    /// The ask to sort the sites fails.
    fails: bool,
    /// Stop the run at the ask to sort the sites.
    stops: Option<RunCancel>,
    asked: Mutex<Vec<String>>,
    /// When it was asked to sort the sites.
    sorting: Mutex<Option<Instant>>,
}

impl Model {
    /// The sites of each ask to sort them.
    fn sorted(&self) -> Vec<Vec<String>> {
        let asked = self.asked.lock().unwrap();
        let asked = asked.iter().filter(|prompt| prompt.contains(SITES));
        asked.map(|prompt| sites_in(prompt)).collect()
    }

    fn answer(&self, prompt: &str) -> Value {
        let numbered = |line: &str| -> Option<(usize, String)> {
            let (at, rest) = line.split_once(": ")?;
            Some((at.parse().ok()?, rest.to_string()))
        };
        if prompt.contains(SITES) {
            let sites = sites_in(prompt);
            let known = sites.iter().enumerate().flat_map(|(at, site)| {
                let known = self.knows.iter().filter(move |(known, _)| known == site);
                known.map(move |(_, kind)| json!({"site": at, "type": kind}))
            });
            known.collect()
        } else if prompt.contains("Read the request at the end") {
            json!({
                "subject": "small SUVs", "count": null, "limits": [], "properties": [],
                "named": ["Ford Puma", "Kia Niro"], "ranked_by": null, "open_ended": false,
            })
        } else if prompt.contains("properties that matter most") {
            json!([
                {"name": "price", "look_for": "price", "better": "lower", "weight": 3},
                {"name": "comfort", "look_for": "comfort", "better": "judgement", "weight": 3},
            ])
        } else if prompt.contains("Read the page at the end for the option") {
            let (about, page) = prompt.split_once("The page:").unwrap();
            let car = about.split("Option: ").nth(1).unwrap();
            let car = car.lines().next().unwrap();
            let wanted = about.split("Properties:\n").nth(1).unwrap();
            let wanted = wanted.lines().map_while(numbered);
            wanted
                .filter_map(|(at, property)| {
                    let property = property.split(" - ").next()?;
                    let start = format!("The {car} {property} is ");
                    let quote = page.lines().find(|line| line.starts_with(&start))?;
                    let value = quote.strip_prefix(&start)?.trim_end_matches('.');
                    Some(json!({"property": at, "value": value, "quote": quote}))
                })
                .collect()
        } else if prompt.contains("Score each numbered option") {
            let options = prompt.lines().filter_map(numbered);
            options
                .map(|(at, _)| json!({"option": at, "score": 9 - at}))
                .collect()
        } else if prompt.contains("Write the conclusion") {
            json!({"reasons": [], "best_for": [], "options": []})
        } else if prompt.contains("Say what one item to track is") {
            json!({"item_kind": "model release", "details": [{"name": "price"}]})
        } else if prompt.contains("web search queries") {
            json!(["AI models news"])
        } else if prompt.contains("List the items of the tracker")
            || prompt.contains("for the one earlier item")
        {
            items_in(prompt)
        } else {
            json!([])
        }
    }
}

fn sites_in(prompt: &str) -> Vec<String> {
    let list = prompt.split("The websites:\n").nth(1).unwrap();
    let sites = list.lines().filter_map(|line| line.split_once(" | "));
    sites
        .filter_map(|(site, _)| Some(site.split_once(": ")?.1.to_string()))
        .collect()
}

fn items_in(prompt: &str) -> Value {
    let (tracker, page) = prompt.split_once("The page:").unwrap();
    let earlier = tracker.split("Earlier items:\n").nth(1).unwrap_or_default();
    let items = page.lines().filter_map(|line| {
        let withdrawn = line.strip_suffix(" was withdrawn.");
        let title = line.strip_suffix(" is out.").or(withdrawn)?;
        let id = earlier.lines().find_map(|line| {
            let (id, name) = line.split_once(": ")?;
            (name == title).then_some(id)
        });
        let start = format!("{title} price is ");
        let quote = page.lines().find(|line| line.starts_with(&start));
        let details = quote.map(|quote| {
            let value = quote.strip_prefix(&start).unwrap().trim_end_matches('.');
            json!({"detail": 0, "value": value, "quote": quote})
        });
        let details: Vec<Value> = details.into_iter().collect();
        let ended = withdrawn.map(|_| json!({"how": "withdrawn", "quote": line}));
        Some(json!({
            "title": title, "same_as": id, "quote": line, "details": details, "ended": ended,
        }))
    });
    items.collect()
}

#[async_trait]
impl AskModel for Model {
    async fn complete(&self, _system: &str, prompt: &str) -> anyhow::Result<String> {
        self.asked.lock().unwrap().push(prompt.to_string());
        if prompt.contains(SITES) {
            *self.sorting.lock().unwrap() = Some(Instant::now());
            if let Some(cancel) = &self.stops {
                cancel.cancel();
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
            if self.fails {
                anyhow::bail!("the model is down");
            }
        }
        Ok(self.answer(prompt).to_string())
    }
}

// --- the runs --------------------------------------------------------------

/// The state of each stage on the card.
#[derive(Default)]
struct Stages(Mutex<Vec<(String, StageState)>>, Mutex<Vec<Instant>>);

impl Stages {
    /// When `stage` was done, if it is.
    fn done(&self, stage: &str) -> Option<Instant> {
        let stages = self.0.lock().unwrap();
        let at = stages.iter().position(|(label, _)| label == stage)?;
        (stages[at].1 == StageState::Done).then(|| self.1.lock().unwrap()[at])
    }
}

impl SessionObserver for Stages {
    fn on_event(&self, event: SessionEvent) {
        let mut stages = self.0.lock().unwrap();
        match event {
            SessionEvent::Recipe(RecipeEvent::Stages { labels }) => {
                let waiting = labels.into_iter().map(|label| (label, StageState::Waiting));
                *stages = waiting.collect();
                *self.1.lock().unwrap() = vec![Instant::now(); stages.len()];
            }
            SessionEvent::Recipe(RecipeEvent::Stage { index, state, .. }) => {
                stages[index].1 = state;
                self.1.lock().unwrap()[index] = Instant::now();
            }
            _ => {}
        }
    }
}

/// The folder of the item `thing`.
struct Item(tempfile::TempDir);

const COMPARE: &str = "\"Ford Puma or Kia Niro\" --type compare --depth shallow";
const TRACK: &str = "\"AI models\" --type track --depth shallow";

impl Item {
    fn new() -> Self {
        Self(crate::test_temp_dir().expect("temp dir"))
    }

    /// Run `/research create thing <what>` on `date`.
    async fn run(
        &self,
        what: &str,
        date: u32,
        pages: &[Page],
        model: &Arc<Model>,
    ) -> Result<RunOutcome, ResearchError> {
        let stages = Arc::new(Stages::default());
        self.run_on(&stages, what, date, pages, model).await
    }

    /// [`Self::run`], which shows its progress on `stages`.
    async fn run_on(
        &self,
        stages: &Arc<Stages>,
        what: &str,
        date: u32,
        pages: &[Page],
        model: &Arc<Model>,
    ) -> Result<RunOutcome, ResearchError> {
        let line = format!("/research create thing {what}");
        let mut req = ResearchRunRequest::from_invocation(&line).expect("a valid command");
        req.invocation = Some(line);
        req.search_max_retries = Some(0);
        let config = build_session_config(&req, None);
        let web = Arc::new(Web(pages.to_vec()));
        let web = WebGatherer::new(web.clone(), web);
        let engine = Arc::new(NoopAnalysisEngine);
        ResearchSession::new(self.manager(), Some(web), None, engine)
            .with_run_start(day(date))
            .with_cancel(model.stops.clone().unwrap_or_default())
            .with_recipe_model(model.clone())
            .run("thing", "Thing", &config, stages.clone())
            .await
    }

    /// One run whose model gives `knows`.
    async fn go(
        &self,
        what: &str,
        date: u32,
        pages: &[Page],
        knows: &[(&'static str, &'static str)],
    ) -> Arc<Model> {
        let model = Arc::new(Model {
            knows: knows.to_vec(),
            ..Model::default()
        });
        self.run(what, date, pages, &model)
            .await
            .expect("the run finishes");
        model
    }

    fn manager(&self) -> ResearchManager {
        ResearchManager::new(self.0.path())
    }

    fn files(&self, prefix: &str) -> Vec<PathBuf> {
        let entries = std::fs::read_dir(self.0.path().join("thing")).unwrap();
        let files = entries.map(|entry| entry.unwrap().path());
        let mut files: Vec<PathBuf> = files
            .filter(|path| {
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                name.starts_with(prefix)
            })
            .collect();
        files.sort();
        files
    }

    fn only(&self, prefix: &str) -> String {
        let files = self.files(prefix);
        assert_eq!(files.len(), 1, "{prefix}: {files:?}");
        std::fs::read_to_string(&files[0]).unwrap()
    }

    fn comparison(&self) -> Comparison {
        load_comparison(&self.files("COMPARISON-")[0]).unwrap()
    }

    fn snapshot_path(&self, day: u32) -> PathBuf {
        let file = format!("thing/SNAPSHOT-2026-12-{day:02}.json");
        self.0.path().join(file)
    }

    fn snapshot(&self, day: u32) -> Snapshot {
        let text = std::fs::read_to_string(self.snapshot_path(day)).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    /// Change the snapshot of `day` as a person with an editor could.
    fn edit(&self, day: u32, change: impl FnOnce(&mut Value)) {
        let path = self.snapshot_path(day);
        let mut snapshot = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        change(&mut snapshot);
        std::fs::write(path, snapshot.to_string()).unwrap();
    }

    fn update(&self, day: u32) -> String {
        self.only(&format!("UPDATE-2026-12-{day:02}.md"))
    }
}

fn cars() -> Vec<Page> {
    vec![
        page(
            "tests.example",
            "Ford Puma",
            "The Ford Puma price is 26,000.\nThe Ford Puma comfort is soft.",
        ),
        page(
            "ford.example",
            "Ford Puma",
            "The Ford Puma price is 26,000.",
        ),
        page("a.example", "Kia Niro", "The Kia Niro price is 29,000."),
        page("cars.gov", "Kia Niro", "The Kia Niro price is 29,000."),
    ]
}

/// X costs $25 on two sites, Y is on one.
fn models() -> Vec<Page> {
    vec![
        page(
            "x.example",
            "AI models",
            "Model X is out.\nModel X price is $25.",
        ),
        page("wire.example", "AI models", "Model X is out."),
        page("y.example", "AI models", "Model Y is out."),
    ]
}

const KINDS: &[(&str, &str)] = &[
    ("x.example", "company"),
    ("wire.example", "news"),
    ("y.example", "blog"),
    ("tests.example", "specialist"),
    ("ford.example", "company"),
    ("a.example", "blog"),
];

/// The first run, on the 1st, and one on the 8th over `later`.
async fn two_editions(later: &[Page]) -> Item {
    let item = Item::new();
    item.go(TRACK, 1, &models(), KINDS).await;
    item.go(TRACK, 8, later, KINDS).await;
    item
}

#[tokio::test]
async fn test_a_comparison_run_shows_support() {
    let item = Item::new();
    item.go(COMPARE, 1, &cars(), KINDS).await;
    let report = item.only("RESEARCH-");
    // A specialist and the maker, for a number.
    assert!(
        report.contains(
            "Source support: 6/10. 2 independent sites: 1 specialist, 1 company. No conflicting \
             source found."
        ),
        "{report}"
    );
    let comparison = item.comparison();
    assert_eq!(comparison.site_types["cars.gov"], Official);
    assert_eq!(comparison.site_types["ford.example"], Company);
    assert_eq!(render_report(&comparison).trim(), {
        let body = report.split_once("## Topic").unwrap().1;
        format!("## Topic{body}").trim().to_string()
    });
    let corpa = item.only("CORPA-");
    assert!(corpa.contains("| Site type |"), "{corpa}");
    assert!(corpa.contains("| specialist |\n"), "{corpa}");
}

#[tokio::test]
async fn test_newsletter_and_current_view_show_support() {
    let mut later = models();
    // X is dearer, Y is gone and Z is new.
    later[0].facts = "Model X is out.\nModel X price is $30.".into();
    later[2].facts = "Model Y was withdrawn.\nModel Z is out.".into();
    for page in &mut later {
        page.day = 7;
    }
    let item = two_editions(&later).await;
    let update = item.update(8);
    // The maker counts more for what is tracked.
    let line = "\n  - **Source support: 6/10.** 2 independent sites: 1 news, 1 company.\n";
    let changed = section(&update, "Changed");
    assert!(changed.contains("**Model X**"), "{update}");
    assert!(changed.contains(line), "{changed}");
    let line = "\n  - **Source support: 1/10.** 1 independent site: 1 blog.\n";
    let added = section(&update, "Added");
    assert!(added.contains("**Model Z**"), "{update}");
    assert!(added.contains(line), "{added}");
    let removed = section(&update, "Removed");
    assert!(removed.contains("**Model Y**"), "{update}");
    assert!(removed.contains(line), "{removed}");
    assert!(update.contains("| blog |\n"), "{update}");
    assert!(!update.contains("conflicting"), "it is not looked for");

    let current = item.files("RESEARCH-").pop().unwrap();
    let current = std::fs::read_to_string(current).unwrap();
    for line in [
        "### Model X\n\n**Source support: 6/10.** 2 independent sites: 1 news, 1 company.\n\n- ",
        "### Model Y\n\n**Source support: 1/10.** 1 independent site: 1 blog.\n\n- Ended: ",
        "### Model Z\n\n**Source support: 1/10.** 1 independent site: 1 blog.\n\n- ",
    ] {
        assert!(current.contains(line), "{line:?} is not in {current}");
    }
    assert!(item.only("CORPA-").contains("| Site type |"));
}

#[tokio::test]
async fn test_new_support_alone_is_no_change_and_no_alert() {
    let mut later = models();
    later.push(page("more.gov", "AI models", "Model Y is out."));
    later.remove(1);
    let item = Item::new();
    item.go(TRACK, 1, &models(), KINDS).await;
    let first = item.only("RESEARCH-");
    // Another type of site, put there by hand.
    item.edit(1, |snapshot| {
        snapshot["site_types"]["x.example"] = json!("news");
    });
    let model = Arc::new(Model::default());
    let outcome = item.run(TRACK, 8, &later, &model).await.unwrap();
    let quiet = "0 added, 0 changed, 0 removed, 0 not confirmed";
    assert_eq!(outcome.headline.as_deref(), Some(quiet));
    let update = item.update(8);
    assert!(update.contains(&format!("\ncounts: {quiet}\n")), "{update}");
    assert!(update.contains("No changes since"), "{update}");
    assert!(!update.contains("Source support"), "{update}");
    let current = item.only("RESEARCH-");
    assert!(first.contains("**Source support: 1/10.** 1 independent site: 1 blog."));
    assert!(current.contains("2 independent sites: 1 government, 1 blog."));
}

#[tokio::test]
async fn test_a_site_keeps_its_type_between_editions() {
    let item = Item::new();
    // It cannot tell what y.example is, and forgets wire.example.
    let first: &[_] = &[("x.example", "company"), ("y.example", "unknown")];
    let model = item.go(TRACK, 1, &models(), first).await;
    assert_eq!(
        model.sorted(),
        [["wire.example", "x.example", "y.example"]
            .map(String::from)
            .to_vec()]
    );
    let stored = item.snapshot(1).site_types;
    assert_eq!(
        stored,
        types(&[("x.example", Company), ("y.example", Unknown)])
    );

    // Now it would say something else about each.
    let other: &[_] = &[
        ("x.example", "blog"),
        ("wire.example", "news"),
        ("y.example", "academic"),
        ("z.example", "forum"),
    ];
    let mut later = models();
    later.push(page("z.example", "AI models", "Model Y is out."));
    later.remove(0);
    let model = item.go(TRACK, 8, &later, other).await;
    // Only the one it forgot and the new one.
    assert_eq!(
        model.sorted(),
        [["wire.example", "z.example"].map(String::from).to_vec()]
    );
    let stored = item.snapshot(8).site_types;
    assert_eq!(stored["x.example"], Company);
    assert_eq!(stored["y.example"], Unknown);
    assert_eq!(stored["wire.example"], News);

    let model = item.go(TRACK, 9, &later, &[]).await;
    assert!(model.sorted().is_empty(), "nothing is left to sort");
    assert_eq!(item.snapshot(9).site_types, stored);
}

#[tokio::test]
async fn test_files_without_site_types_still_load() {
    let item = Item::new();
    item.go(COMPARE, 1, &cars(), KINDS).await;
    let path = &item.files("COMPARISON-")[0];
    let text = std::fs::read_to_string(path).unwrap();
    let mut old: Value = serde_json::from_str(&text).unwrap();
    old.as_object_mut().unwrap().remove("site_types").unwrap();
    old.as_object_mut().unwrap().remove("copies").unwrap();
    std::fs::write(path, old.to_string()).unwrap();
    let loaded = item.comparison();
    assert!(loaded.site_types.is_empty());
    // The rules need no file.
    let niro = cell_support(&loaded, 1, 0).unwrap();
    assert_eq!(niro.sites, BTreeMap::from([(Official, 1), (Unknown, 1)]));
    // Only known types come out of an edited file.
    old["site_types"] = json!({"a": "news", "b": "**boss**", "c": 5, "d": null, "e": "NEWS "});
    std::fs::write(path, old.to_string()).unwrap();
    let read = item.comparison().site_types;
    assert_eq!(
        read,
        types(&[
            ("a", News),
            ("b", Unknown),
            ("c", Unknown),
            ("d", Unknown),
            ("e", News)
        ])
    );
    item.go(COMPARE, 2, &cars(), KINDS).await;
    assert_eq!(item.comparison().site_types["ford.example"], Company);

    let item = Item::new();
    item.go(TRACK, 1, &models(), KINDS).await;
    item.edit(1, |snapshot| {
        let fields = snapshot.as_object_mut().unwrap();
        fields.remove("site_types").unwrap();
    });
    assert!(item.snapshot(1).site_types.is_empty());
    let model = item.go(TRACK, 8, &models(), KINDS).await;
    assert_eq!(model.sorted().len(), 1);
    assert_eq!(item.snapshot(8).site_types["x.example"], Company);
    item.edit(8, |snapshot| {
        snapshot["site_types"] = json!({"x.example": "<b>"})
    });
    assert_eq!(item.snapshot(8).site_types["x.example"], Unknown);
}

#[tokio::test]
async fn test_one_extra_ask_a_run() {
    let item = Item::new();
    let model = item.go(COMPARE, 1, &cars(), KINDS).await;
    // The site of two cells comes first, and the rule's is not there.
    assert_eq!(
        model.sorted(),
        [["tests.example", "a.example", "ford.example"]
            .map(String::from)
            .to_vec()]
    );
    let item = Item::new();
    let model = item.go(TRACK, 1, &models(), KINDS).await;
    assert_eq!(model.sorted().len(), 1);
}

#[tokio::test]
async fn test_the_same_text_on_two_sites_counts_once() {
    let mut pages = cars();
    pages[0] = pages[0].clone().worded("release");
    pages[1] = pages[1].clone().worded("release");
    let item = Item::new();
    item.go(COMPARE, 1, &pages, KINDS).await;
    let comparison = item.comparison();
    let puma = cell_support(&comparison, 0, 0).unwrap();
    assert_eq!(puma.sites.values().sum::<usize>(), 1, "{puma:?}");
    let niro = cell_support(&comparison, 1, 0).unwrap();
    assert_eq!(niro.sites.values().sum::<usize>(), 2, "{niro:?}");

    let mut pages = models();
    pages[0] = pages[0].clone().worded("release");
    pages[1] = pages[1].clone().worded("release");
    let item = Item::new();
    item.go(TRACK, 1, &pages, KINDS).await;
    let report = item.only("RESEARCH-");
    assert!(
        report.contains("### Model X\n\n**Source support: 3/10.** 1 independent site: 1 news.\n"),
        "{report}"
    );
}

/// X on two sites with one press release.
fn released() -> Vec<Page> {
    let mut pages = models();
    pages[0] = pages[0].clone().worded("release");
    pages[1] = pages[1].clone().worded("release");
    pages
}

/// The heading and the support line of X in the current view.
const ONE_RELEASE: &str = "### Model X\n\n**Source support: 3/10.** 1 independent site: 1 news.\n";

#[tokio::test]
async fn test_a_press_release_counts_once_in_every_edition() {
    let item = Item::new();
    item.go(TRACK, 1, &released(), KINDS).await;
    // The second edition reads neither page of X.
    for (day, pages) in [(8, &released()[2..]), (9, &released()[..])] {
        item.go(TRACK, day, pages, KINDS).await;
        let report = item.only("RESEARCH-");
        assert!(report.contains(ONE_RELEASE), "{day}: {report}");
        // The file alone gives what the document says of each item.
        let snapshot = item.snapshot(day);
        for item in &snapshot.items {
            let support = item_support(item, &snapshot.site_types, &snapshot.copies);
            let line = support_line(&support.unwrap());
            let shown = format!("### {}\n\n{line}\n", item.title);
            assert!(report.contains(&shown), "{day}: {shown} {report}");
        }
        let text = std::fs::read_to_string(item.snapshot_path(day)).unwrap();
        assert!(!text.contains("release0"), "only addresses are kept");
    }
}

#[tokio::test]
async fn test_a_snapshot_without_copies_learns_them_from_the_pages() {
    let item = Item::new();
    item.go(TRACK, 1, &released(), KINDS).await;
    item.edit(1, |snapshot| {
        snapshot.as_object_mut().unwrap().remove("copies").unwrap();
    });
    assert_eq!(item.snapshot(1).copies, Copies::default());
    // Nothing says that the pages are copies until they are read again.
    item.go(TRACK, 8, &released()[2..], KINDS).await;
    let report = item.only("RESEARCH-");
    assert!(report.contains("6/10.** 2 independent sites"), "{report}");
    item.go(TRACK, 9, &released(), KINDS).await;
    let report = item.only("RESEARCH-");
    assert!(report.contains(ONE_RELEASE), "{report}");
}

#[tokio::test]
async fn test_copies_that_no_item_uses_are_dropped() {
    let item = Item::new();
    item.go(TRACK, 1, &released(), KINDS).await;
    let (x, wire) = ("https://x.example/", "https://wire.example/");
    assert_eq!(item.snapshot(1).copies, copies(&[(x, wire)]));
    item.edit(1, |snapshot| {
        let pages = snapshot["items"][0]["evidence"].as_array_mut().unwrap();
        pages.retain(|page| page["url"] != wire);
    });
    item.go(TRACK, 8, &released()[2..], KINDS).await;
    assert_eq!(item.snapshot(8).copies, Copies::default());
}

/// A copies B and B copies C, but A and C share nothing. Where B gives no value,
/// nothing makes A and C one source.
#[tokio::test]
async fn test_a_copy_that_is_not_there_joins_no_pages() {
    let both = "The Ford Puma price is 26,000.\nThe Ford Puma comfort is soft.";
    let pages = [
        page("tests.example", "Ford Puma small", both).worded("one"),
        page("ford.example", "Ford Puma small", &both[..30]).worded("one+two"),
        page("a.example", "Ford Puma price", both).worded("two"),
        page("cars.gov", "Kia Niro", "The Kia Niro price is 29,000."),
    ];
    let item = Item::new();
    item.go(COMPARE, 1, &pages, KINDS).await;
    let comparison = item.comparison();
    let sites = |property| -> usize {
        let support = cell_support(&comparison, 0, property).unwrap();
        support.sites.values().sum()
    };
    assert_eq!(comparison.cells[0][0].values.len(), 3);
    assert_eq!(comparison.cells[0][1].values.len(), 2);
    assert_eq!((sites(0), sites(1)), (1, 2));
}

#[tokio::test]
async fn test_unusable_copies_in_a_file_are_none() {
    let item = Item::new();
    item.go(COMPARE, 1, &cars(), KINDS).await;
    let path = &item.files("COMPARISON-")[0];
    let mut file: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let tracker = Item::new();
    tracker.go(TRACK, 1, &models(), KINDS).await;
    for wrong in [
        json!(null),
        json!("x"),
        json!({"a": 1}),
        json!([1, ["a"], [2, "b"]]),
    ] {
        file["copies"] = wrong.clone();
        file["site_types"] = json!([1]);
        std::fs::write(path, file.to_string()).unwrap();
        let read = item.comparison();
        assert_eq!(cell_score(&read, 1, 0), Some(5), "{wrong}");
        tracker.edit(1, |snapshot| {
            snapshot["copies"] = wrong;
            snapshot["site_types"] = json!(null);
        });
        let read = tracker.snapshot(1);
        assert_eq!((read.site_types.len(), read.copies), (0, Copies::default()));
    }
}

/// A word that is no type, and two answers for one site, settle nothing.
#[tokio::test]
async fn test_an_unusable_answer_is_asked_for_again() {
    let item = Item::new();
    let first: &[_] = &[
        ("x.example", "very official"),
        ("wire.example", "news"),
        ("wire.example", "blog"),
        ("y.example", "Unknown"),
    ];
    item.go(TRACK, 1, &models(), first).await;
    let stored = item.snapshot(1).site_types;
    assert_eq!(stored, types(&[("y.example", Unknown)]));
    let model = item.go(TRACK, 8, &models(), KINDS).await;
    assert_eq!(
        model.sorted(),
        [["wire.example", "x.example"].map(String::from).to_vec()]
    );
    assert_eq!(item.snapshot(8).site_types["x.example"], Company);
}

/// The long texts of a run are compared where that holds up no other task, so a
/// stop is seen meanwhile.
#[tokio::test]
async fn test_comparing_long_texts_holds_up_no_task() {
    let wording: Vec<String> = (0..500).map(|n| format!("w{n}x")).collect();
    let wording: &'static str = Box::leak(wording.join("+").into_boxed_str());
    let facts = "The Ford Puma price is 26,000.\nThe Ford Puma comfort is soft.";
    let page = |host, found_by| page(host, found_by, facts).worded(wording);
    let mut pages = vec![
        page("tests.example", "Ford Puma small"),
        page("ford.example", "Ford Puma small"),
        page("wire.example", "Ford Puma price"),
        page("a.example", "Ford Puma price"),
    ];
    pages.extend(cars().split_off(2));
    let model = Arc::new(Model::default());
    let stages = Arc::new(Stages::default());

    // The longest that another task waits between the ask to sort the sites and
    // the end of that stage.
    let (watched, on) = (model.clone(), stages.clone());
    let waits = tokio::spawn(async move {
        let (mut last, mut longest) = (Instant::now(), Duration::ZERO);
        loop {
            let done = on.done("Score");
            let asked = *watched.sorting.lock().unwrap();
            if let Some(asked) = asked {
                let until = done.unwrap_or_else(Instant::now);
                longest = longest.max(until.saturating_duration_since(last.max(asked)));
            }
            if done.is_some() {
                return longest;
            }
            last = Instant::now();
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    });
    let item = Item::new();
    item.run_on(&stages, COMPARE, 1, &pages, &model)
        .await
        .unwrap();
    let longest = waits.await.unwrap();
    let puma = cell_support(&item.comparison(), 0, 0).unwrap();
    assert_eq!(puma.sites.values().sum::<usize>(), 1, "all are copies");

    // Four pages are six pairs.
    let words = wording.split('+');
    let words = words.flat_map(|word| (0..150).map(move |n| format!("{word}{n} ")));
    let print = TextPrint::of(&words.collect::<String>());
    let start = Instant::now();
    for _ in 0..6 {
        assert!(print.is_copy_of(&print));
    }
    let once = start.elapsed();
    assert!(longest < once * 2, "{longest:?}, and {once:?} to compare");
}

/// An item that is carried forward: the run has none of its texts.
#[tokio::test]
async fn test_pages_without_a_text_are_no_copies_of_each_other() {
    let item = Item::new();
    item.go(TRACK, 1, &models(), KINDS).await;
    let snapshot = item.snapshot(1);
    let x: &TrackItem = &snapshot.items[0];
    let score = |copies: &Copies| {
        let support = item_support(x, &snapshot.site_types, copies).unwrap();
        support.sites.values().sum::<usize>()
    };
    assert_eq!(score(&Copies::default()), 2);
    let (x_page, wire) = ("https://x.example/", "https://wire.example/");
    assert_eq!(score(&copies(&[(x_page, wire)])), 1);
    assert_eq!(score(&copies(&[(x_page, "https://y.example/")])), 2);

    // No search finds a page of X, and neither can be read again.
    let model = item.go(TRACK, 8, &models()[2..], KINDS).await;
    assert!(model.sorted().is_empty(), "every type is stored");
    let current = item.only("RESEARCH-");
    assert!(
        current.contains("### Model X\n\n**Source support: 6/10.** 2 independent sites"),
        "{current}"
    );
}

#[tokio::test]
async fn test_a_failed_ask_leaves_the_run_finished_with_a_note() {
    let note = "Source support: the model could not sort the sites by type.";
    let down = || {
        Arc::new(Model {
            fails: true,
            ..Model::default()
        })
    };
    let item = Item::new();
    item.run(COMPARE, 1, &cars(), &down()).await.unwrap();
    let report = item.only("RESEARCH-");
    assert!(
        section(&report, "How the list was chosen").contains(note),
        "{report}"
    );
    assert!(report.contains("Source support: 2/10. 2 independent sites: 2 unknown."));

    let item = Item::new();
    item.run(TRACK, 1, &models(), &down()).await.unwrap();
    let report = item.only("RESEARCH-");
    assert!(section(&report, "Notes").contains(note), "{report}");
    assert!(item.snapshot(1).site_types.is_empty(), "nothing is settled");
    item.run(TRACK, 8, &models(), &down()).await.unwrap();
    let update = item.update(8);
    let about = update.split_once("About this edition:").unwrap().1;
    assert!(about.contains(note), "{update}");
    // It is asked again, and now it can tell.
    let model = item.go(TRACK, 9, &models(), KINDS).await;
    assert_eq!(model.sorted().len(), 1);
    assert_eq!(item.snapshot(9).site_types["y.example"], Blog);
}

#[tokio::test]
async fn test_a_run_stopped_at_the_ask_writes_nothing() {
    for (what, pages) in [(COMPARE, cars()), (TRACK, models())] {
        let item = Item::new();
        let model = Arc::new(Model {
            stops: Some(RunCancel::new()),
            ..Model::default()
        });
        let run = item.run(what, 1, &pages, &model);
        let run = tokio::time::timeout(Duration::from_secs(20), run).await;
        let error = run.expect("at once").unwrap_err();
        assert!(matches!(error, ResearchError::Cancelled), "{error}");
        assert_eq!(model.sorted().len(), 1, "{what}");
        for prefix in ["COMPARISON-", "SNAPSHOT-", "UPDATE-"] {
            assert!(item.files(prefix).is_empty(), "{what}: {prefix}");
        }
        // The empty document that the item was made with.
        assert!(!item.only("CORPA-").contains("## Search Log"), "{what}");
    }
}

/// What an ended item was is not what its line is about.
#[tokio::test]
async fn test_an_ended_item_rests_on_the_page_that_says_so() {
    let item = Item::new();
    item.go(TRACK, 1, &models(), KINDS).await;
    let snapshot = item.snapshot(1);
    let mut x = snapshot.items[0].clone();
    x.ended = true;
    x.ending = Some(Ending {
        evidence: ev("withdrawn", "end.gov"),
        day: None,
        edition: snapshot.edition.clone(),
        undated: Vec::new(),
    });
    let support = item_support(&x, &snapshot.site_types, &Copies::default()).unwrap();
    assert_eq!(support.sites, BTreeMap::from([(Official, 1)]));
    x.ending = None;
    assert_eq!(
        item_support(&x, &snapshot.site_types, &Copies::default()),
        None
    );
}

/// A page without a web address, as in an edited file, backs nothing.
#[tokio::test]
async fn test_a_page_without_a_web_address_backs_nothing() {
    let item = Item::new();
    item.go(TRACK, 1, &models(), KINDS).await;
    let mut snapshot = item.snapshot(1);
    snapshot.items[2 - 1].evidence[0].url = "javascript:alert(1)".into();
    let y = &snapshot.items[1];
    assert_eq!(
        item_support(y, &snapshot.site_types, &Copies::default()),
        None
    );
    let text = render_current(&snapshot, None, &Default::default());
    assert_eq!(text.matches("Source support").count(), 1, "{text}");
    let mut comparison = sample();
    comparison.cells[1][0].values[0].url = "notes.md".into();
    assert_eq!(cell_support(&comparison, 1, 0), None);
    assert_eq!(option_support(&comparison, 1), None);
}

// --- the readers -----------------------------------------------------------

#[tokio::test]
async fn test_the_readers_still_read_the_documents() {
    let comparison = Item::new();
    comparison.go(COMPARE, 1, &cars(), KINDS).await;
    let mut later = models();
    later[2] = page("z.example", "AI models", "Model Z is out.");
    later[2].day = 7;
    let tracker = two_editions(&later).await;
    for (item, titles) in [(&comparison, 4), (&tracker, 4)] {
        let report = item.only("RESEARCH-");
        // Export, and the sources that Ask, Extract and the viewer number.
        let references = parse_references(&report);
        assert_eq!(references.len(), titles, "{references:?}");
        let html = item.export(ExportFormat::Html, ExportWhich::Report).await;
        assert!(html.contains("Source support: 6/10."), "{html}");
        let bibtex = item.export(ExportFormat::Bibtex, ExportWhich::Report).await;
        assert_eq!(bibtex.matches("url = ").count(), titles, "{bibtex}");
        let name = codemason_research::ResearchName::try_new("thing").unwrap();
        let cited = codemason_research::cluster::load_cited_web_sources(item.0.path(), &name);
        for (cited, listed) in cited.unwrap().iter().zip(&references) {
            assert_eq!((cited.index, &cited.url), (listed.number, &listed.location));
        }
        // Ask reads the pages, not the line.
        let model = Model::default();
        let _ = ask(item.0.path(), "thing", "How much?", &model).await;
        let prompt = model.asked.lock().unwrap()[0].clone();
        assert!(prompt.contains("https://"), "{prompt}");
        assert!(!prompt.contains("Source support"), "{prompt}");
        // The deck, where another score is no change.
        let deck = parse_report(&report).unwrap();
        let listed = deck.items(DeckElement::References);
        assert_eq!(listed.len(), titles);
        for (item, reference) in listed.iter().zip(&references) {
            assert!(item.text.starts_with(&reference.title), "{item:?}");
            let url = item.source_url.as_deref().unwrap();
            assert!(url.contains(&reference.location), "{url}");
        }
        let other = report
            .replace("6/10", "7/10")
            .replace("| company |", "| news |");
        assert_ne!(other, report);
        let other = parse_report(&other).unwrap();
        let diff = diff_reports(&deck, &other);
        assert!(!diff.has_changes(), "{diff:#?}");
    }
    let newest = || ExportWhich::Update { edition: None };
    let html = tracker.export(ExportFormat::Html, newest()).await;
    assert!(
        html.contains("<strong>Source support: 1/10.</strong> 1 independent site"),
        "{html}"
    );
    let bibtex = tracker.export(ExportFormat::Bibtex, newest()).await;
    assert_eq!(bibtex.matches("url = ").count(), 1, "{bibtex}");
    let cloaked = render_cloaked_report(&comparison.comparison());
    assert!(cloaked.contains("| Site type |") && !cloaked.contains("](https://"));
}

impl Item {
    async fn export(&self, format: ExportFormat, which: ExportWhich) -> String {
        let path = export_item(&self.manager(), "thing", format, which).await;
        std::fs::read_to_string(path.expect("an export")).unwrap()
    }
}
