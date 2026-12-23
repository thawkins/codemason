//! Sources that are files: PDF, Word, PowerPoint and Markdown. What a run does
//! with them, over a stub web that hands over the text as the fetcher does.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{TimeZone, Utc};
use codemason_research::cli::COMPLETION_FLAGS;
use codemason_research::deck::{
    DeckElement, DeckRenderOptions, ParsedReport, diff_reports, parse_report, render_deck,
};
use codemason_research::deck_pptx::{DeckSlide, slides_from_diff};
use codemason_research::extract::quote_found;
use codemason_research::recipe::evidence::Evidence;
use codemason_research::source_vault::{NewVaultSource, SourceVault};
use codemason_research::{
    AskModel, NoopAnalysisEngine, ResearchCliCommand, ResearchManager, ResearchRunRequest,
    ResearchSession, SessionEvent, SessionObserver, Source, WebFetchTool, WebFetchedPage,
    WebGatherer, WebSearchHit, WebSearchTool, WebSourceKind, build_session_config,
    classify_web_source,
};
use codemason_tools_extended::office_text::{docx_text, pptx_text};
use serde_json::json;

#[path = "../../codemason-tools-extended/tests/office_files.rs"]
mod office_files;
use office_files::{docx, para, pptx, shape, slide_table};

const PDF: &str = "application/pdf";
const WORD: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
const SLIDES: &str = "application/vnd.openxmlformats-officedocument.presentationml.presentation";

// --- the stub web and model ------------------------------------------------

/// Every search finds every page.
#[derive(Default)]
struct Web {
    pages: Vec<WebFetchedPage>,
    searches: Mutex<usize>,
}

fn page(url: &str, kind: &str, title: &str, text: &str) -> WebFetchedPage {
    let filler = "More about small cars and their price. ".repeat(12);
    WebFetchedPage {
        published_at: Some(Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap()),
        url: url.into(),
        title: title.into(),
        body: Arc::from(format!("{text}\n\n{filler}")),
        content_type: Some(kind.into()),
        page_type: None,
        language: Some("English".into()),
        author: None,
    }
}

#[async_trait]
impl WebSearchTool for Web {
    async fn search(&self, query: &str, max: usize) -> anyhow::Result<Vec<WebSearchHit>> {
        *self.searches.lock().unwrap() += 1;
        let hits = self.pages.iter().take(max).map(|page| WebSearchHit {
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
        let page = self.pages.iter().find(|page| page.url == url);
        page.cloned().ok_or_else(|| anyhow::anyhow!("no {url}"))
    }

    async fn fetch_with_limit(&self, url: &str, _max: usize) -> anyhow::Result<WebFetchedPage> {
        self.fetch(url).await
    }
}

/// Takes from a page the lines "The <car> price is <value>." and, for a tracker,
/// each line that ends in " is out.".
struct Model;

#[async_trait]
impl AskModel for Model {
    async fn complete(&self, _system: &str, prompt: &str) -> anyhow::Result<String> {
        let page = prompt.split_once("The page:").map_or("", |(_, page)| page);
        let answer = if prompt.contains("Read the request at the end") {
            json!({"subject": "small cars", "count": null, "limits": [],
                "named": ["Ford Puma", "Kia Niro"], "properties": ["price"],
                "ranked_by": null, "open_ended": false})
        } else if prompt.contains("Say what one item to track is") {
            json!({"item_kind": "car release", "details": [{"name": "price"}]})
        } else if prompt.contains("web search queries") {
            json!(["small cars price"])
        } else if prompt.contains("Read the page at the end for the option") {
            let car = prompt.split("Option: ").nth(1).unwrap();
            let start = format!("The {} price is ", car.lines().next().unwrap());
            let line = page.lines().find(|line| line.contains(&start));
            let value = line.and_then(|line| line.split(&start).nth(1));
            match value {
                Some(value) => json!([{"property": 0, "value": value.trim_end_matches('.'),
                    "quote": line.unwrap()}]),
                None => json!([]),
            }
        } else if prompt.contains("Score each numbered option") {
            json!([{"option": 0, "score": 8}, {"option": 1, "score": 7}])
        } else if prompt.contains("Write the conclusion") {
            json!({"reasons": [], "best_for": [], "options": []})
        } else {
            let items = page.lines().filter_map(|line| {
                let title = line.strip_suffix(" is out.")?;
                Some(json!({"title": title, "same_as": null, "quote": line,
                    "details": [], "ended": null}))
            });
            items.collect()
        };
        Ok(answer.to_string())
    }
}

#[derive(Default)]
struct Events(Mutex<Vec<SessionEvent>>);

impl SessionObserver for Events {
    fn on_event(&self, event: SessionEvent) {
        self.0.lock().unwrap().push(event);
    }
}

/// Run `/research create cars` of this type over `pages`, and give the report,
/// the companion.
async fn run(kind: &str, pages: &[WebFetchedPage]) -> (String, String) {
    let dir = crate::test_temp_dir().unwrap();
    let topic = "compare the price of the Ford Puma and the Kia Niro";
    let review = if kind == "report" { "" } else { "--no-review" };
    let line = format!("/research create cars \"{topic}\" --type {kind} {review}");
    let mut req = ResearchRunRequest::from_invocation(&line).expect("a valid command");
    req.invocation = Some(line);
    let mut config = build_session_config(&req, None);
    config.local.disable_local = true;
    config.local.disable_specs = true;
    config.clarify = false;
    let web = Arc::new(Web {
        pages: pages.to_vec(),
        ..Web::default()
    });
    let gatherer = WebGatherer::new(web.clone(), web).with_keep_low_relevance(true);
    let manager = ResearchManager::new(dir.path());
    let session = ResearchSession::new(manager, Some(gatherer), None, Arc::new(NoopAnalysisEngine))
        .with_recipe_model(Arc::new(Model));
    let events = Arc::new(Events::default());
    let outcome = session.run("cars", "Small cars", &config, events).await;
    outcome.unwrap_or_else(|error| panic!("{kind}: {error}"));
    let files = std::fs::read_dir(dir.path().join("cars")).unwrap();
    let files: Vec<_> = files.map(|file| file.unwrap().path()).collect();
    let read = |is_corpa: bool| {
        let file = files.iter().find(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            let is_report = ["RESEARCH-", "COMPARISON-", "NEWSLETTER-"]
                .iter()
                .any(|start| name.starts_with(start));
            name.ends_with(".md")
                && if is_corpa {
                    name.starts_with("CORPA-")
                } else {
                    is_report
                }
        });
        let file = file.unwrap_or_else(|| panic!("{kind}: {files:?}"));
        std::fs::read_to_string(file).unwrap()
    };
    (read(false), read(true))
}

fn media(sources: &[Source], url: &str) -> Option<String> {
    let source = sources.iter().find(|source| source.path_or_url() == url)?;
    Some(source.media_type().to_string())
}

const TYPES: [&str; 3] = ["report", "compare", "track"];

// --- the kinds -------------------------------------------------------------

#[test]
fn test_the_content_type_says_the_kind_before_the_address_does() {
    let html = Some("text/html; charset=utf-8");
    for (url, kind, expected) in [
        ("https://a.example/x.pdf", html, WebSourceKind::Page),
        ("https://a.example/x.pdf", None, WebSourceKind::Pdf),
        ("https://a.example/x", Some(PDF), WebSourceKind::Pdf),
        ("https://a.example/x", Some(WORD), WebSourceKind::Word),
        ("https://a.example/x", Some(SLIDES), WebSourceKind::Slides),
        (
            "https://a.example/x",
            Some("text/markdown"),
            WebSourceKind::Text,
        ),
        (
            "https://a.example/x.md",
            Some("text/plain"),
            WebSourceKind::Text,
        ),
        ("https://a.example/x.md", html, WebSourceKind::Page),
        ("https://a.example/x.docx", None, WebSourceKind::Page),
    ] {
        assert_eq!(classify_web_source(url, kind), expected, "{url} {kind:?}");
    }
}

#[tokio::test]
async fn test_pdf_is_read_without_the_flag_in_all_three_types() {
    let text = "The Ford Puma price is 20 USD.\nThe Kia Niro price is 30 USD.\nPuma 2 is out.";
    let pages = [
        page("https://a.example/prices.pdf", PDF, "Prices", text),
        page("https://b.example/letter", WORD, "Letter", text),
        page("https://c.example/show", SLIDES, "Show", text),
        page("https://d.example/notes.md", "text/markdown", "Notes", text),
    ];
    let kinds = ["pdf", "word", "slides", "text"];
    // Two at a time: a comparison reads few pages.
    let runs = TYPES.iter().flat_map(|kind| [(kind, 0..2), (kind, 2..4)]);
    for (kind, some) in runs {
        let (_, corpa) = run(kind, &pages[some.clone()]).await;
        for (page, media_type) in pages[some.clone()].iter().zip(&kinds[some]) {
            let cell = format!("| web | {media_type} |");
            let mut rows = corpa.lines().filter(|line| line.contains(&cell));
            let listed = rows.any(|row| row.contains(&page.url));
            assert!(listed, "{kind}: {media_type}: {corpa}");
        }
    }
}

#[test]
fn test_use_pdf_is_accepted_and_not_in_help() {
    let command = ResearchCliCommand::parse("create cars topic --use-pdf");
    assert!(
        matches!(command, ResearchCliCommand::Create { .. }),
        "{command:?}"
    );
    let line = "/research create cars topic --type track --use-pdf";
    assert!(ResearchRunRequest::from_invocation(line).is_ok());
    assert!(!ResearchCliCommand::build_help_message().contains("--use-pdf"));
    assert!(!COMPLETION_FLAGS.contains(&"--use-pdf"));
}

// --- the text of a file ----------------------------------------------------

/// The text of `markdown` outside its code blocks.
fn outside_blocks(markdown: &str) -> String {
    let mut inside = false;
    let lines = markdown.lines().filter(|line| {
        let is_fence = line.starts_with("```");
        inside ^= is_fence;
        !inside && !is_fence
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// Whether the mark after `before` is escaped: an escaped backslash escapes nothing.
fn is_escaped(before: &str) -> bool {
    let bare = before.trim_end_matches('\\');
    (before.len() - bare.len()) % 2 == 1
}

/// Titles, headings, links, images, HTML and code fences of a file, in the places
/// of the three types where its text is shown.
#[tokio::test]
async fn test_document_text_cannot_add_live_markdown_to_a_report() {
    let hostile = "&lt;img src=x&gt; ![i](https://evil.example/i) [l](https://evil.example/l)";
    let line = |text: &str| para("", text);
    let word = [
        para("Title", hostile),
        para("Heading1", "Injected heading"),
        line("```"),
        line("# Injected heading"),
        line(&format!("The Ford Puma price is 20 {hostile}.")),
        line(&format!("Puma {hostile} is out.")),
        line("**Sources:**"),
        line("#### Source [#1] (web)"),
    ];
    let word = docx_text(&docx(&word.concat())).unwrap();
    let slides = "The Kia Niro price is 30 USD.\n```\n## Slide 7\n# Injected heading";
    let slides = pptx_text(&pptx(&[
        (&shape("title", hostile), hostile),
        (&shape("", slides), ""),
    ]));
    let slides = slides.unwrap();
    let title = |title: &Option<String>| title.clone().unwrap();
    let pages = [
        page(
            "https://a.example/word",
            WORD,
            &title(&word.title),
            &word.markdown,
        ),
        page(
            "https://b.example/show",
            SLIDES,
            &title(&slides.title),
            &slides.markdown,
        ),
    ];
    for kind in TYPES {
        let (report, corpa) = run(kind, &pages).await;
        assert!(corpa.contains("| web | word |"), "{kind}");
        let mut texts = vec![outside_blocks(&report), outside_blocks(&corpa)];
        if kind == "report" {
            let headings = report
                .lines()
                .filter(|line| line.starts_with("### **Finding"));
            let headings: Vec<&str> = headings.collect();
            assert_eq!(headings.len(), 2, "{report}");
            assert!(
                headings[0].contains(r"\<img src=x\> !\[i"),
                "{}",
                headings[0]
            );
            texts.push(deck(&report).0);
        }
        for text in texts {
            for live in ["<img", "](https://evil.example", "#### Source [#1] (web)"] {
                let at = text.lines().find(|line| {
                    line.match_indices(live)
                        .any(|(at, _)| !is_escaped(&line[..at]))
                });
                assert_eq!(at, None, "{kind}: {live}");
            }
            let injected = text.lines().find(|line| {
                let heading = line.trim_start_matches('#').trim_start();
                line.starts_with('#')
                    && (heading.starts_with("Injected") || heading.starts_with("Slide"))
            });
            assert_eq!(injected, None, "{kind}");
        }
    }
}

/// The deck of a first report, as Markdown and as PowerPoint slides.
fn deck(report: &str) -> (String, Vec<DeckSlide>) {
    let newer = parse_report(report).unwrap();
    let diff = diff_reports(&ParsedReport::default(), &newer);
    let options = DeckRenderOptions {
        name: "cars".into(),
        generated_on: chrono::NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
        from: "2026-11-01".into(),
        to: "2026-12-01".into(),
        title: Some("Small cars".into()),
        include_old: true,
        findings: Vec::new(),
        enrichment: Default::default(),
        diffed_findings: Vec::new(),
    };
    let document = render_deck(&diff, &options);
    let slides = slides_from_diff(&document, &diff, true);
    (document.markdown, slides)
}

/// What a reader sees of `markdown`, and whether any of it is emphasis, a picture
/// or HTML.
fn seen(markdown: &str) -> (String, bool) {
    use pulldown_cmark::{Event, Tag};
    let mut text = String::new();
    let mut is_live = false;
    for event in pulldown_cmark::Parser::new(markdown) {
        match event {
            Event::Text(part) | Event::Code(part) => text.push_str(&part),
            Event::Html(_)
            | Event::InlineHtml(_)
            | Event::Start(Tag::Emphasis | Tag::Image { .. }) => is_live = true,
            _ => {}
        }
    }
    (text, is_live)
}

const TITLES: [&str; 2] = [
    "[PDF] C# foo_bar_baz <T> guide: https://x.example/a_b *new*",
    "<img src=x> A | B",
];

/// A report on pages with these titles.
async fn report_on_titles() -> String {
    let facts = "The Ford Puma price is 20 USD.";
    let pages = [
        page("https://a.example/word", WORD, TITLES[0], facts),
        page("https://b.example/show", SLIDES, TITLES[1], facts),
    ];
    run("report", &pages).await.0
}

#[tokio::test]
async fn test_finding_headlines_show_titles_as_they_are() {
    let report = report_on_titles().await;
    let headings = report
        .lines()
        .filter(|line| line.starts_with("### **Finding"));
    let headings: Vec<_> = headings.map(seen).collect();
    assert_eq!(headings.len(), 2);
    for (heading, title) in headings.iter().zip(TITLES) {
        assert!(heading.0.contains(title), "{heading:?}");
        assert!(!heading.1 && !heading.0.contains('\\'), "{heading:?}");
    }
}

/// A label of the diagram has no square brackets, no HTML and no `#`.
#[tokio::test]
async fn test_the_findings_diagram_shows_titles_as_they_are() {
    let report = report_on_titles().await;
    let (_, diagram) = report.split_once("```mermaid").unwrap();
    let (diagram, _) = diagram.split_once("```").unwrap();
    let label = "(PDF) C foo_bar_baz (T) guide: https://x.example/a_b *new*";
    assert!(diagram.contains(label), "{diagram}");
    assert!(diagram.contains("(img src=x)"), "{diagram}");
}

#[tokio::test]
async fn test_a_deck_shows_titles_as_they_are() {
    let report = report_on_titles().await;
    let findings = parse_report(&report).unwrap();
    assert_eq!(findings.items(DeckElement::References).len(), 2);
    let (markdown, _) = deck(&report);
    for title in TITLES {
        let lines = markdown.lines().filter(|line| line.starts_with("- "));
        let lines: Vec<_> = lines
            .map(seen)
            .filter(|line| line.0.contains(title))
            .collect();
        assert!(lines.len() >= 2, "{title}: {markdown}");
        for line in lines {
            assert!(!line.1 && !line.0.contains('\\'), "{line:?}");
        }
    }
}

#[tokio::test]
async fn test_powerpoint_slides_show_titles_as_they_are() {
    let (_, slides) = deck(&report_on_titles().await);
    let slides: Vec<String> = slides.iter().map(|slide| format!("{slide:?}")).collect();
    for title in TITLES {
        let on_slides = slides.iter().filter(|slide| slide.contains(title)).count();
        assert!(on_slides >= 2, "{title}: {slides:#?}");
    }
    for slide in &slides {
        // `{:?}` writes a quote as `\"`.
        assert!(!slide.replace("\\\"", "").contains('\\'), "{slide}");
    }
}

#[test]
fn test_a_concept_slide_shows_its_definition_as_it_is() {
    let report = "## Concepts\n\n### 1. Search\n\n**Definition:** Finds foo\\_bar \\<T\\>.\n";
    let (_, slides) = deck(report);
    let leads: Vec<&str> = slides.iter().map(|slide| slide.lead.as_str()).collect();
    assert!(leads.contains(&"Finds foo_bar <T>."), "{leads:?}");
}

/// An item is the same in a report from before titles were escaped.
#[test]
fn test_an_escaped_headline_matches_the_one_of_an_older_report() {
    let parsed = |headline: &str| {
        let text = format!("## Findings\n\n### **Finding 1** - {headline}\n\nText. [#1]\n");
        parse_report(&text).unwrap()
    };
    let key = |report: &ParsedReport| report.items(DeckElement::Findings)[0].key.clone();
    let title = "The page foo_bar <T> says so";
    let escaped = codemason_research::document::page_text(title, false);
    assert_ne!(escaped, title);
    assert_eq!(key(&parsed(title)), key(&parsed(&escaped)));
}

/// Search finds and shows the words of a page as a reader sees them.
#[tokio::test]
async fn test_search_reads_escaped_text() {
    let dir = crate::test_temp_dir().unwrap();
    let manager = ResearchManager::new(dir.path());
    manager.create("cars", "Cars", "cars").await.unwrap();
    let title = codemason_research::document::page_text("The foo_bar [PDF]", false);
    let name = codemason_research::ResearchName::try_new("cars").unwrap();
    let report = codemason_research::ResearchIo::find_research_md(dir.path(), &name);
    let report = report.await.unwrap();
    let mut text = std::fs::read_to_string(&report).unwrap();
    text.push_str(&format!("\n## More\n\n{title}\n"));
    std::fs::write(&report, text).unwrap();
    for from_index in [false, true] {
        if from_index {
            manager.refresh_index().await.unwrap();
        }
        let hits = manager.search("foo_bar [pdf]", 5).await.unwrap();
        assert_eq!(hits.len(), 1, "from the index: {from_index}");
        assert!(hits[0].snippet.contains("The foo_bar [PDF]"), "{hits:?}");
    }
}

fn source(page: &WebFetchedPage) -> Source {
    Source::Web {
        url: page.url.clone(),
        title: page.title.clone(),
        captured_at: Utc::now(),
        published_at: None,
        body_path: "web-01.md".into(),
        // As the gatherer stores it.
        body: codemason_research::document::fence_source_body(&page.body),
        relevance: String::new(),
        search_tool: String::new(),
        search_engine: String::new(),
        content_type: page.content_type.clone(),
        page_type: None,
        media_type: "slides".into(),
        language: None,
        author: None,
        oa_recovery: None,
    }
}

#[tokio::test]
async fn test_a_quote_from_a_slide_is_found_in_its_source() {
    let table = slide_table(&[&["Plan", "Price"], &["Pro | Team `x`", "20 USD"]]);
    let facts = "The Ford Puma price is 20 USD.\nThe Kia Niro price is 30 USD.\n# Not a title";
    let first = shape("title", "Prices") + &shape("body", facts) + &table;
    let text = pptx_text(&pptx(&[(&first, "Say it &lt;slowly&gt;.")])).unwrap();
    let page = page("https://a.example/show", SLIDES, "Show", &text.markdown);
    let stored = source(&page);
    for quote in [
        "Prices",
        "The Ford Puma price is 20 USD.",
        "# Not a title",
        "Pro | Team",
        r"Pro \| Team `x`",
        "20 USD",
        "Say it <slowly>.",
    ] {
        assert!(
            Evidence::from_page(&stored, "value", quote).is_some(),
            "{quote}"
        );
        assert!(
            quote.contains('`') || quote_found(quote, stored.body().unwrap()),
            "{quote}"
        );
    }
    assert!(Evidence::from_page(&stored, "value", "25 USD").is_none());

    let (report, _) = run("compare", &[page]).await;
    assert!(
        report.contains("20 USD") && report.contains("30 USD"),
        "{report}"
    );
}

/// A document of an earlier run is still a document when the cache gives it.
#[tokio::test]
async fn test_cached_document_keeps_its_kind() {
    let dir = crate::test_temp_dir().unwrap();
    let vault = SourceVault::open_with_root(&dir.path().join("vault"), "earlier").unwrap();
    // The addresses do not tell what the files are, and one misleads.
    let kinds = [
        ("https://a.example/1", "word"),
        ("https://a.example/2", "slides"),
        ("https://a.example/3", "text"),
        ("https://a.example/4", "pdf"),
        ("https://a.example/5.pdf", "page"),
    ];
    for (url, media_type) in kinds {
        let stored = NewVaultSource {
            url: url.into(),
            title: "Small cars price".into(),
            fetch_timestamp: Some(Utc::now()),
            search_tool: "mf_search".into(),
            search_engine: "langsearch".into(),
            media_type: media_type.into(),
            content_type: None,
            body_text: format!("{url} {}", "Small cars and their price. ".repeat(20)),
            summary_text: None,
        };
        vault.store(&stored).unwrap();
    }
    let web = Arc::new(Web::default());
    let gatherer = WebGatherer::new(web.clone(), web.clone()).with_vault(Arc::new(vault));
    let gathered = gatherer.gather_with_observer("small cars price", 5, None);
    let gathered = gathered.await.unwrap();
    assert_eq!(*web.searches.lock().unwrap(), 0);
    for (url, media_type) in kinds {
        assert_eq!(
            media(&gathered.sources, url).as_deref(),
            Some(media_type),
            "{url}"
        );
    }
    assert_eq!(gathered.pdf_count, 1);
}
