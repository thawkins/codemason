//! Sources that are files: PDF, Word, PowerPoint and Markdown. What a run does
//! with them, over a stub web that hands over the text as the fetcher does.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{TimeZone, Utc};
use codemason_research::cli::COMPLETION_FLAGS;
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
        for text in [outside_blocks(&report), outside_blocks(&corpa)] {
            for live in ["<img", "](https://evil.example", "#### Source [#1] (web)"] {
                let at = text.lines().find(|line| {
                    line.match_indices(live)
                        .any(|(at, _)| !line[..at].ends_with('\\'))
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
