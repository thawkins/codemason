//! Tests for `masterfetch::site_rules`: which pages a site's robots.txt and
//! agents.txt close for a research run, when the files are read, and how
//! `Crawl-delay` is kept.
//!
//! Rules are given by a reader in memory, or by a stub server on localhost.
//! Everything about time runs on tokio's paused clock.

#![allow(unsafe_code)]
// The crate-wide env lock is held across the body on purpose: the tests with a
// server flip the process-global SSRF bypass. See `tests/all.rs`.
#![allow(clippy::await_holding_lock)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::http::Response;
use codemason_tools_extended::masterfetch::fetch_slots::{FetchSlot, FetchSlots, OutOfTime};
use codemason_tools_extended::masterfetch::http::send_page;
use codemason_tools_extended::masterfetch::site_rules::{
    RULE_FILE_TIMEOUT, RuleFile, RuleReader, RuleText, SiteRules, Verdict,
};
use codemason_tools_extended::masterfetch::tools::fetch::MfFetchTool;
use codemason_tools_extended::webfetch::WebFetchTool;
use codemason_tools_extended::{Tool, ToolContext, ToolOutput};
use serde_json::json;
use tokio::time::Instant;

const PAGE: &str = "https://example.com/page";
const ROBOTS: &str = "https://example.com/robots.txt";
const WELL_KNOWN: &str = "https://example.com/.well-known/agents.txt";
const AGENTS: &str = "https://example.com/agents.txt";

// ---------------------------------------------------------------------------
// Rules in memory
// ---------------------------------------------------------------------------

/// Rule files by address. Any other address has none.
#[derive(Default)]
struct Files {
    files: HashMap<String, RuleText>,
    read: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl RuleReader for Files {
    async fn read(&self, url: &url::Url) -> RuleText {
        self.read.lock().unwrap().push(url.to_string());
        // Another check of the same site gets its turn meanwhile.
        tokio::time::sleep(Duration::from_millis(1)).await;
        let file = self.files.get(url.as_str());
        file.cloned().unwrap_or(RuleText::Missing)
    }
}

fn files(files: &[(&str, &str)]) -> Arc<Files> {
    let files = files.iter();
    Arc::new(Files {
        files: files
            .map(|(url, text)| ((*url).to_string(), RuleText::Text((*text).to_string())))
            .collect(),
        read: Mutex::default(),
    })
}

fn rules(texts: &[(&str, &str)]) -> Arc<SiteRules> {
    Arc::new(SiteRules::with_reader(files(texts)))
}

/// What the rules say about a page at `path` that a search found.
async fn verdict(rules: &SiteRules, path: &str) -> Verdict {
    let url = format!("https://example.com{path}");
    rules.check(&url, false).await
}

const ROBOTS_NO: Verdict = Verdict::Refused(RuleFile::Robots);
const USAGE_NO: Verdict = Verdict::Refused(RuleFile::ContentUsage);
const AGENTS_NO: Verdict = Verdict::Refused(RuleFile::Agents);
const ROBOTS_ERROR: Verdict = Verdict::Unavailable(RuleFile::Robots);
const AGENTS_ERROR: Verdict = Verdict::Unavailable(RuleFile::Agents);

#[tokio::test]
async fn test_a_codemason_group_wins_over_the_star_group() {
    let rules = rules(&[(
        ROBOTS,
        "User-agent: *\nDisallow: /\n\nUser-agent: CodeMason\nDisallow: /private\n",
    )]);
    assert_eq!(verdict(&rules, "/page").await, Verdict::Allowed);
    assert_eq!(verdict(&rules, "/private/a").await, ROBOTS_NO);

    // The name of another program that starts the same is not ours.
    let rules = self::rules(&[(ROBOTS, "User-agent: codemasonry\nDisallow: /\n")]);
    assert_eq!(verdict(&rules, "/page").await, Verdict::Allowed);
}

#[tokio::test]
async fn test_ai_use_n_refuses_and_train_ai_n_does_not() {
    let says = async |line: &str, path: &str| {
        let rules = rules(&[(ROBOTS, &format!("User-agent: *\nAllow: /\n{line}\n"))]);
        verdict(&rules, path).await
    };
    for line in [
        "Content-Usage: ai-use=n",
        "content-usage: train-ai=y,  ai-use=n;why=\"a, b\"",
        "Content-Usage: ai-use=y, ai-use=n",
        "Content-Usage: /page ai-use=n",
        // The same path twice: the stricter one counts.
        "Content-Usage: /page ai-use=n\nContent-Usage: /page ai-use=y",
    ] {
        assert_eq!(says(line, "/page").await, USAGE_NO, "{line}");
    }
    for line in [
        "Content-Usage: train-ai=n",
        "Content-Usage: search=n, train-ai=n",
        "Content-Usage: ai-use=y",
        "Content-Usage: ai-use=n, ai-use=y",
        "Content-Usage: /other ai-use=n",
        // The longest path counts.
        "Content-Usage: ai-use=n\nContent-Usage: /page ai-use=y",
        // Not what the drafts define, so not understood.
        "Content-Usage: ai-use=N",
        "Content-Usage: AI-USE=n",
        "Content-Usage: ai-use=no",
        "Content-Usage: ai-use=\"n\"",
        "Content-Usage: ai-use",
        "Content-Usage: ai-use = n",
        "Content-Usage: ai-use=n,",
        "Content-Usage: ai-use=n train-ai=n",
        "Content-Usage: ai-use=n, \u{e9}=y",
        "Content-Usage: /page",
        "Content-Usage:",
    ] {
        assert_eq!(says(line, "/page").await, Verdict::Allowed, "{line}");
    }
}

#[tokio::test]
async fn test_ai_use_n_follows_the_groups() {
    let rules = rules(&[(
        ROBOTS,
        "User-agent: *\nContent-Usage: ai-use=n\n\nUser-agent: codemason\nDisallow: /x\n",
    )]);
    assert_eq!(verdict(&rules, "/page").await, Verdict::Allowed);
}

#[tokio::test]
async fn test_ai_use_n_does_not_apply_to_a_named_page() {
    let rules = rules(&[
        (
            ROBOTS,
            "User-agent: *\nDisallow: /private\nContent-Usage: ai-use=n\n",
        ),
        (AGENTS, "Disallow: /closed\n"),
    ]);
    let named = async |path: &str| {
        rules
            .check(&format!("https://example.com{path}"), true)
            .await
    };
    assert_eq!(named("/page").await, Verdict::Allowed);
    // Every other rule holds for it.
    assert_eq!(named("/private").await, ROBOTS_NO);
    assert_eq!(named("/closed").await, AGENTS_NO);
    assert_eq!(verdict(&rules, "/page").await, USAGE_NO);
}

#[tokio::test]
async fn test_agents_txt_in_both_forms() {
    // `path ACTION`, with a hash and parameters.
    let rules = rules(&[(
        AGENTS,
        "# version: 1.0\n*0000\n/status ALLOW\n/admin DISALLOW\n/admin/help allow limit=5\n\
         /x MAYBE\n",
    )]);
    assert_eq!(verdict(&rules, "/admin/users").await, AGENTS_NO);
    assert_eq!(verdict(&rules, "/admin/help/1").await, Verdict::Allowed);
    assert_eq!(verdict(&rules, "/x").await, Verdict::Allowed);

    // `Key: value`, for the whole site. Indented lines belong to a block.
    let text = "Spec-Version: 1.0\nSite-Name: Shop\n\nCapability: search\n  \
                Endpoint: https://example.com/api\n  Disallow: /in-a-capability\n\n\
                Allow: /admin/help\nDisallow: /admin/*\n\n\
                Agent: other\n  Rate-Limit: 5/minute\n\nDisallow: /late\n";
    let rules = self::rules(&[(AGENTS, text)]);
    assert_eq!(verdict(&rules, "/admin/users").await, AGENTS_NO);
    assert_eq!(verdict(&rules, "/admin/help").await, Verdict::Allowed);
    assert_eq!(verdict(&rules, "/late").await, AGENTS_NO);
    assert_eq!(verdict(&rules, "/in-a-capability").await, Verdict::Allowed);

    // For one agent.
    let text = "User-agent: other\nDisallow: /\n\nAgent: other\nAgent: Codemason\nDisallow: /b\n\n\
                User-agent: *\nDisallow: /c\n";
    let rules = self::rules(&[(AGENTS, text)]);
    assert_eq!(verdict(&rules, "/a").await, Verdict::Allowed);
    assert_eq!(verdict(&rules, "/b").await, AGENTS_NO);
    assert_eq!(verdict(&rules, "/c").await, Verdict::Allowed);

    // A block without rules of its own does not lift those of the site.
    let text = "Disallow: /a\nAgent: codemason\n  Rate-Limit: 5/minute\n";
    let rules = self::rules(&[(AGENTS, text)]);
    assert_eq!(verdict(&rules, "/a").await, AGENTS_NO);
}

/// A group of our own with an empty `Disallow` opens what `*` closes.
#[tokio::test]
async fn test_an_empty_disallow_in_our_agents_txt_group_opens_the_site() {
    for own in [
        "User-agent: codemason\nDisallow:\n",
        "Agent: codemason\n  Disallow:\n",
    ] {
        let text = format!("User-agent: *\nDisallow: /\n\n{own}");
        let rules = rules(&[(WELL_KNOWN, &text)]);
        assert_eq!(verdict(&rules, "/page").await, Verdict::Allowed, "{own}");
    }
    // For everyone, or for another agent, it opens nothing.
    for other in ["*", "other"] {
        let text = format!("User-agent: *\nDisallow: /\n\nUser-agent: {other}\nDisallow:\n");
        let rules = rules(&[(WELL_KNOWN, &text)]);
        assert_eq!(verdict(&rules, "/page").await, AGENTS_NO, "{other}");
    }
    // It is a rule, so an agent line after it starts a group.
    let text = "User-agent: codemason\nDisallow:\nUser-agent: other\nDisallow: /\n";
    let rules = rules(&[(WELL_KNOWN, text)]);
    assert_eq!(verdict(&rules, "/page").await, Verdict::Allowed);
}

#[tokio::test]
async fn test_well_known_wins_over_the_root_file() {
    let files = files(&[(WELL_KNOWN, "Disallow: /a\n"), (AGENTS, "Disallow: /b\n")]);
    let rules = SiteRules::with_reader(files.clone());
    assert_eq!(verdict(&rules, "/a").await, AGENTS_NO);
    assert_eq!(verdict(&rules, "/b").await, Verdict::Allowed);
    assert_eq!(*files.read.lock().unwrap(), [ROBOTS, WELL_KNOWN]);
}

#[tokio::test]
async fn test_agents_txt_never_lifts_a_robots_rule() {
    let rules = rules(&[
        (
            ROBOTS,
            "User-agent: *\nDisallow: /private\nContent-Usage: /usage ai-use=n\n",
        ),
        (WELL_KNOWN, "Allow: /private/page\nAllow: /usage\n"),
    ]);
    assert_eq!(verdict(&rules, "/private/page").await, ROBOTS_NO);
    assert_eq!(verdict(&rules, "/usage").await, USAGE_NO);
}

#[tokio::test]
async fn test_a_rule_file_that_robots_txt_closes_is_not_read() {
    let files = files(&[
        (ROBOTS, "User-agent: *\nDisallow: /.well-known/\n"),
        (WELL_KNOWN, "Disallow: /\n"),
    ]);
    let rules = SiteRules::with_reader(files.clone());
    assert_eq!(verdict(&rules, "/page").await, Verdict::Allowed);
    assert_eq!(*files.read.lock().unwrap(), [ROBOTS, AGENTS]);
}

#[tokio::test]
async fn test_rules_are_read_once_a_site() {
    let files = files(&[]);
    let rules = SiteRules::with_reader(files.clone());
    tokio::join!(
        verdict(&rules, "/a"),
        verdict(&rules, "/b"),
        rules.check("https://EXAMPLE.com:443/c", false),
        rules.delay(PAGE),
    );
    assert_eq!(*files.read.lock().unwrap(), [ROBOTS, WELL_KNOWN, AGENTS]);
}

#[tokio::test]
async fn test_ports_and_schemes_have_their_own_rules() {
    let rules = rules(&[
        (ROBOTS, "User-agent: *\nDisallow: /\n"),
        (
            "http://example.com/robots.txt",
            "User-agent: *\nDisallow: /a\n",
        ),
    ]);
    let says = async |url: &str| rules.check(url, false).await;
    assert_eq!(says("https://example.com/b").await, ROBOTS_NO);
    assert_eq!(says("http://example.com/b").await, Verdict::Allowed);
    assert_eq!(says("http://example.com/a").await, ROBOTS_NO);
    assert_eq!(says("https://example.com:8443/b").await, Verdict::Allowed);
}

#[tokio::test]
async fn test_no_rule_file_is_requested_from_a_blocked_address() {
    let files = files(&[]);
    let rules = SiteRules::with_reader(files.clone());
    // The IP range check of pages, which no test bypass is set for here.
    let _env_lock = crate::global_env_lock();
    unsafe { std::env::remove_var("CODEMASON_TOOLS_EXTENDED_TEST_NO_SSRF") };
    for url in [
        "http://127.0.0.1/a",
        "http://169.254.169.254/a",
        "ftp://example.com/a",
    ] {
        assert_eq!(rules.check(url, true).await, ROBOTS_ERROR, "{url}");
    }
    assert!(files.read.lock().unwrap().is_empty());
}

// ---------------------------------------------------------------------------
// Crawl-delay and slots
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_the_delay_is_that_of_our_own_group() {
    let delay = async |text: &str| rules(&[(ROBOTS, text)]).delay(PAGE).await;
    assert_eq!(delay("").await, None);
    assert_eq!(
        delay("User-agent: *\nCrawl-delay: 2.5\n").await,
        Some(Duration::from_millis(2500))
    );
    assert_eq!(
        delay("User-agent: *\nCrawl-delay: 9\n\nUser-agent: codemason\nAllow: /\n").await,
        None
    );
    for value in ["-1", "nan", "inf", "1e999", "x", "0"] {
        let text = format!("User-agent: *\nCrawl-delay: {value}\n");
        assert_eq!(delay(&text).await, None, "{value}");
    }
    assert_eq!(
        delay("User-agent: *\nCrawl-delay: 1e300\n").await,
        Some(Duration::MAX)
    );
}

#[tokio::test(start_paused = true)]
async fn test_crawl_delay_is_kept_and_a_long_one_limits_the_site_to_one_page() {
    let rules = rules(&[
        (ROBOTS, "User-agent: *\nCrawl-delay: 10\n"),
        (
            "https://slow.example/robots.txt",
            "User-agent: *\nCrawl-delay: 10.5\n",
        ),
    ]);
    let begin = Instant::now();
    let slots = FetchSlots::new(8);
    let starts = futures::future::join_all((0..3).map(|page| {
        let visit = rules.visit(false, slots.slot());
        async move {
            let url = format!("https://example.com/{page}");
            visit.admit(&url, false).await.unwrap();
            begin.elapsed().as_secs()
        }
    }));
    let mut starts = starts.await;
    starts.sort_unstable();
    assert_eq!(starts, [0, 10, 20]);

    let first = rules.visit(false, FetchSlot::alone());
    first.admit("https://slow.example/a", false).await.unwrap();
    // A redirect or a caption file is still that page.
    first.admit("https://slow.example/b", true).await.unwrap();
    assert_eq!(first.refusal(), None);
    let second = rules.visit(true, FetchSlot::alone());
    let refusal = second
        .admit("https://slow.example/c", false)
        .await
        .unwrap_err();
    assert_eq!(second.refusal(), Some(refusal));
    assert_eq!(
        refusal.to_string(),
        "not allowed by the site's robots.txt, which asks for more than 10 seconds between \
         pages, so one page was read"
    );
}

#[tokio::test(start_paused = true)]
async fn test_a_page_that_waits_for_its_turn_holds_no_slot_and_uses_no_time() {
    let rules = rules(&[(ROBOTS, "User-agent: *\nCrawl-delay: 10\n")]);
    let slots = FetchSlots::new(1);
    let begin = Instant::now();
    let page = |url: &'static str| {
        let slot = slots.slot();
        let visit = rules.visit(false, slot.clone());
        async move {
            slot.enter().await;
            let read = slot.bounded(Duration::from_secs(3), async {
                visit.admit(url, false).await.unwrap();
                tokio::time::sleep(Duration::from_secs(1)).await;
                begin.elapsed().as_secs()
            });
            let read = read.await;
            slot.leave();
            read
        }
    };
    let (first, second, other) = tokio::join!(
        page("https://example.com/a"),
        page("https://example.com/b"),
        page("https://other.example/a"),
    );
    assert_eq!(first, Ok(1));
    // The other site did not wait for the second page.
    assert!(other.unwrap() <= 3, "{other:?}");
    // It waited longer than its time limit, and it was read.
    assert_eq!(second, Ok(11));
}

#[tokio::test(start_paused = true)]
async fn test_the_time_limit_ends_a_page_that_takes_too_long() {
    let slot = FetchSlot::alone();
    slot.enter().await;
    let begin = Instant::now();
    let limit = Duration::from_secs(3);
    let done = slot.bounded(limit, async {
        slot.untimed(tokio::time::sleep(Duration::from_secs(5)))
            .await;
        tokio::time::sleep(Duration::from_secs(60)).await;
    });
    assert_eq!(done.await, Err(OutOfTime));
    assert_eq!(begin.elapsed().as_secs(), 8);
    // The time already used does not count for the next part of the page.
    let done = slot.bounded(limit, tokio::time::sleep(Duration::from_secs(2)));
    assert_eq!(done.await, Ok(()));
}

// ---------------------------------------------------------------------------
// A stub server
// ---------------------------------------------------------------------------

/// The answer to one path.
#[derive(Clone)]
struct Answer {
    status: u16,
    kind: &'static str,
    location: String,
    body: String,
}

fn answer(status: u16, kind: &'static str, body: impl Into<String>) -> Answer {
    Answer {
        status,
        kind,
        location: String::new(),
        body: body.into(),
    }
}

fn text(body: impl Into<String>) -> Answer {
    answer(200, "text/plain", body)
}

fn to(location: impl Into<String>) -> Answer {
    Answer {
        location: location.into(),
        ..answer(302, "text/plain", "")
    }
}

fn article() -> Answer {
    let words = "This is the text of the page, and it has a number of words. ".repeat(20);
    answer(
        200,
        "text/html",
        format!(
            "<html><head><title>A page</title></head><body><article><p>{words}</p></article></body></html>"
        ),
    )
}

/// A server that answers from a list, 404 for the rest, and logs each request.
#[derive(Clone)]
struct Site {
    base: String,
    log: Arc<Mutex<Vec<String>>>,
}

impl Site {
    async fn start(answers: Vec<(&'static str, Answer)>) -> Self {
        // env-isolation: the callers hold the crate-wide env lock.
        // SAFETY: so no other test reads or writes the environment meanwhile.
        unsafe { std::env::set_var("CODEMASON_TOOLS_EXTENDED_TEST_NO_SSRF", "1") };
        let log = Arc::new(Mutex::new(Vec::new()));
        let requests = log.clone();
        let answers: HashMap<_, _> = answers.into_iter().collect();
        let router = Router::new().fallback(move |request: Request| {
            let path = request.uri().to_string();
            requests.lock().unwrap().push(path.clone());
            let found = answers.get(path.as_str()).cloned();
            async move {
                let found = found.unwrap_or_else(|| answer(404, "text/plain", "none"));
                let mut response = Response::builder()
                    .status(found.status)
                    .header("content-type", found.kind);
                if !found.location.is_empty() {
                    response = response.header("location", found.location);
                }
                response.body(Body::from(found.body)).unwrap()
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { base, log }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    fn requests(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    fn asked_for(&self, path: &str) -> bool {
        self.requests().iter().any(|request| request == path)
    }
}

/// A context in a directory that is removed when the guard is dropped.
fn ctx() -> (tempfile::TempDir, ToolContext) {
    let dir = crate::test_temp_dir().unwrap();
    let ctx = ToolContext {
        session_id: "test".to_string(),
        working_dir: dir.path().to_path_buf(),
        event_bus: Arc::new(codemason_types::event::EventBus::new(64)),
        storage: None,
        code_index: None,
        config: None,
        read_timestamps: Arc::default(),
        canonical_cache: None,
        allowed_roots: Vec::new(),
    };
    (dir, ctx)
}

async fn mf_fetch(url: &str, ctx: &ToolContext) -> ToolOutput {
    MfFetchTool
        .execute(json!({ "url": url }), ctx)
        .await
        .unwrap()
}

fn error_of(output: &ToolOutput) -> Option<&str> {
    output.metadata.as_ref()?.get("error")?.as_str()
}

fn closed(path: &str) -> Answer {
    text(format!("User-agent: *\nDisallow: {path}\n"))
}

#[tokio::test]
async fn test_a_disallowed_page_is_never_requested() {
    let _env_lock = crate::global_env_lock();
    let site = Site::start(vec![
        ("/robots.txt", closed("/private")),
        ("/private/a", article()),
        ("/open", article()),
    ])
    .await;
    let rules = Arc::new(SiteRules::new());
    let (_dir, ctx) = ctx();
    let visit = rules.visit(false, FetchSlot::alone());
    let output = visit.scope(mf_fetch(&site.url("/private/a"), &ctx)).await;
    assert!(error_of(&output).is_some(), "{output:?}");
    let refusal = visit.refusal().unwrap().to_string();
    assert_eq!(refusal, "not allowed by the site's robots.txt");

    let visit = rules.visit(false, FetchSlot::alone());
    let legacy = WebFetchTool;
    let legacy = legacy.execute(json!({ "url": site.url("/private/a") }), &ctx);
    assert!(visit.scope(legacy).await.is_err());
    assert!(visit.refusal().is_some());
    assert!(!site.asked_for("/private/a"), "{:?}", site.requests());

    let visit = rules.visit(false, FetchSlot::alone());
    let output = visit.scope(mf_fetch(&site.url("/open"), &ctx)).await;
    assert_eq!(error_of(&output), None, "{output:?}");
    assert_eq!(visit.refusal(), None);
    assert!(site.asked_for("/open"));
}

#[tokio::test]
async fn test_a_redirect_to_a_disallowed_page_is_not_followed() {
    let _env_lock = crate::global_env_lock();
    let other = Site::start(vec![
        ("/robots.txt", closed("/private")),
        ("/private", article()),
    ])
    .await;
    let site = Site::start(vec![
        ("/a", to("/b")),
        ("/b", to(other.url("/private"))),
        ("/loop", to("/loop")),
    ])
    .await;
    let rules = Arc::new(SiteRules::new());
    let (_dir, ctx) = ctx();
    let visit = rules.visit(false, FetchSlot::alone());
    let output = visit.scope(mf_fetch(&site.url("/a"), &ctx)).await;
    assert!(error_of(&output).is_some(), "{output:?}");
    assert_eq!(
        visit.refusal().unwrap().to_string(),
        "it leads to another page: not allowed by the site's robots.txt"
    );
    assert!(site.asked_for("/b"));
    assert!(!other.asked_for("/private"), "{:?}", other.requests());

    let visit = rules.visit(false, FetchSlot::alone());
    let url = site.url("/loop");
    let looped = visit.scope(send_page(&url, |request| request)).await;
    let error = looped.unwrap_err().to_string();
    assert_eq!(error, "too many redirects");
    let sent = site.requests().iter().filter(|r| *r == "/loop").count();
    assert_eq!(sent, 6);
}

#[tokio::test]
async fn test_a_redirect_to_a_blocked_address_is_not_followed() {
    let _env_lock = crate::global_env_lock();
    // The test bypass lets loopback through, but no other scheme.
    let site = Site::start(vec![
        ("/a", to("ftp://example.com/x")),
        ("/robots.txt", to("/moved.txt")),
        ("/moved.txt", closed("/private")),
    ])
    .await;
    let rules = Arc::new(SiteRules::new());
    let visit = rules.visit(false, FetchSlot::alone());
    let url = site.url("/a");
    let sent = visit.scope(send_page(&url, |request| request)).await;
    assert!(sent.unwrap_err().to_string().contains("SSRF"));
    // A redirect of robots.txt is followed.
    assert_eq!(rules.check(&site.url("/private"), false).await, ROBOTS_NO);

    // Too long an address is refused with the bypass too, and never requested.
    let long = format!("/{}", "a".repeat(20_000));
    let site = Site::start(vec![("/robots.txt", to(long))]).await;
    assert_eq!(rules.check(&site.url("/a"), false).await, ROBOTS_ERROR);
    assert_eq!(site.requests(), ["/robots.txt"]);

    let site = Site::start(vec![("/robots.txt", to("ftp://example.com/robots.txt"))]).await;
    let verdict = rules.check(&site.url("/a"), false).await;
    assert_eq!(verdict, ROBOTS_ERROR);

    let site = Site::start(vec![("/robots.txt", to("/robots.txt"))]).await;
    let verdict = rules.check(&site.url("/a"), false).await;
    assert_eq!(verdict, ROBOTS_ERROR);
    let sent = site.requests();
    let sent = sent.iter().filter(|request| *request == "/robots.txt");
    assert_eq!(sent.count(), 6);
}

/// The rule files of a site, in the order they are looked for.
const RULE_FILES: [&str; 3] = ["/robots.txt", "/.well-known/agents.txt", "/agents.txt"];

/// Fetch `/page` and `/other` of `site` in one run, and give the first refusal.
async fn two_pages(site: &Site) -> Option<String> {
    let rules = Arc::new(SiteRules::new());
    let (_dir, ctx) = ctx();
    let mut refusal = None;
    for path in ["/page", "/other"] {
        let visit = rules.visit(true, FetchSlot::alone());
        visit.scope(mf_fetch(&site.url(path), &ctx)).await;
        refusal = refusal.or(visit.refusal());
    }
    refusal.map(|refusal| refusal.to_string())
}

#[tokio::test]
async fn test_a_missing_rule_file_restricts_nothing() {
    let _env_lock = crate::global_env_lock();
    for status in [404, 410] {
        for file in RULE_FILES {
            let missing = answer(status, "text/plain", "User-agent: *\nDisallow: /\n");
            let site = Site::start(vec![(file, missing), ("/page", article())]).await;
            assert_eq!(two_pages(&site).await, None, "{status} {file}");
            assert_eq!(
                site.requests(),
                [&RULE_FILES[..], &["/page", "/other"]].concat(),
                "{status} {file}"
            );
        }
    }
}

#[tokio::test]
async fn test_a_rule_file_error_skips_the_site() {
    let _env_lock = crate::global_env_lock();
    for (at, file) in RULE_FILES.iter().enumerate() {
        for status in [401, 403, 429, 500, 503] {
            let failed = answer(status, "text/html", "no");
            let site = Site::start(vec![(file, failed), ("/page", article())]).await;
            let refusal = two_pages(&site).await.unwrap();
            let name = file.rsplit('/').next().unwrap();
            assert_eq!(refusal, format!("the site's {name} could not be read"));
            // Each file once, none after the one that failed, and no page.
            assert_eq!(site.requests(), RULE_FILES[..=at], "{status}");
        }
    }
}

/// A site that takes the connection and says nothing, and one that is not there.
#[tokio::test]
async fn test_no_answer_for_a_rule_file_skips_the_site() {
    let _env_lock = crate::global_env_lock();
    // Sets the bypass of the address check.
    Site::start(Vec::new()).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/a", listener.local_addr().unwrap());
    let taken = Arc::new(Mutex::new(Vec::new()));
    let connections = taken.clone();
    let silent = tokio::spawn(async move {
        while let Ok((connection, _)) = listener.accept().await {
            connections.lock().unwrap().push(connection);
        }
    });
    let rules = SiteRules::new();
    let started = std::time::Instant::now();
    assert_eq!(rules.check(&url, true).await, ROBOTS_ERROR);
    // Its own limit, not that of the client, which is six times as long.
    let took = started.elapsed();
    assert!(
        (RULE_FILE_TIMEOUT..RULE_FILE_TIMEOUT * 5).contains(&took),
        "{took:?}"
    );
    assert_eq!(rules.check(&url, true).await, ROBOTS_ERROR);
    assert_eq!(taken.lock().unwrap().len(), 1, "asked for once");
    silent.abort();
    assert!(silent.await.unwrap_err().is_cancelled());

    // Nothing listens there any more.
    assert_eq!(SiteRules::new().check(&url, true).await, ROBOTS_ERROR);
}

/// The rules of a file that was read hold, and the other file failed.
#[tokio::test]
async fn test_an_agents_txt_error_is_met_after_the_rules_of_robots_txt() {
    let unreadable = |url: &str| (url.to_string(), RuleText::Unreadable);
    let robots = RuleText::Text("User-agent: *\nDisallow: /private\n".into());
    let reader = Arc::new(Files {
        files: [(ROBOTS.to_string(), robots), unreadable(WELL_KNOWN)].into(),
        read: Mutex::default(),
    });
    let rules = SiteRules::with_reader(reader.clone());
    assert_eq!(verdict(&rules, "/private").await, ROBOTS_NO);
    assert_eq!(verdict(&rules, "/page").await, AGENTS_ERROR);
    assert_eq!(verdict(&rules, "/other").await, AGENTS_ERROR);
    assert_eq!(*reader.read.lock().unwrap(), [ROBOTS, WELL_KNOWN]);
}

/// A file that is there and holds nothing that is understood is no error.
#[tokio::test]
async fn test_a_rule_file_that_says_nothing_restricts_nothing() {
    let _env_lock = crate::global_env_lock();
    let json = "{\"agents\": [\"/a DISALLOW\"]}\n";
    for body in ["", json] {
        let site = Site::start(vec![
            ("/robots.txt", text(body)),
            ("/.well-known/agents.txt", text(body)),
        ])
        .await;
        let verdict = SiteRules::new().check(&site.url("/a"), false).await;
        assert_eq!(verdict, Verdict::Allowed, "{body}");
        assert!(!site.asked_for("/agents.txt"), "the first file is there");
    }
}

/// A run that stops during a read drops it, and nothing is remembered of it.
#[tokio::test(start_paused = true)]
async fn test_a_stopped_read_of_the_rules_is_no_answer() {
    let reader = files(&[(ROBOTS, "User-agent: *\nDisallow: /\n")]);
    let rules = SiteRules::with_reader(reader.clone());
    tokio::select! {
        biased;
        verdict = rules.check(PAGE, false) => panic!("{verdict:?} before the stop"),
        () = std::future::ready(()) => {}
    }
    assert_eq!(rules.check(PAGE, false).await, ROBOTS_NO);
    assert_eq!(*reader.read.lock().unwrap(), [ROBOTS, ROBOTS]);
}

#[tokio::test]
async fn test_an_html_page_is_not_a_rule_file() {
    let _env_lock = crate::global_env_lock();
    let rules = Arc::new(SiteRules::new());
    let page = |kind| answer(200, kind, "User-agent: *\nDisallow: /\n");
    for kind in [
        "text/html",
        "Text/HTML; charset=utf-8",
        "text/html, text/html; charset=utf-8",
        "application/xhtml+xml",
    ] {
        let site = Site::start(vec![
            ("/robots.txt", page(kind)),
            ("/.well-known/agents.txt", page(kind)),
            ("/agents.txt", text("Disallow: /b\n")),
        ])
        .await;
        let says = async |path: &str| rules.check(&site.url(path), false).await;
        assert_eq!(says("/a").await, Verdict::Allowed, "{kind}");
        assert_eq!(says("/b").await, AGENTS_NO, "{kind}");
    }
}

/// What the fetch tools read as HTML has its HTML kept for the page's date, also
/// when the type is not written as it should be.
#[tokio::test]
async fn test_the_html_of_a_page_with_an_unusual_type_is_kept() {
    let _env_lock = crate::global_env_lock();
    for kind in [
        "text/html charset=utf-8",
        "application/xhtml",
        "Text/HTML; charset=utf-8",
    ] {
        let page = Answer { kind, ..article() };
        let site = Site::start(vec![("/page", page)]).await;
        let (_dir, ctx) = ctx();
        let url = site.url("/page");
        let tools: [&dyn Tool; 2] = [&MfFetchTool, &WebFetchTool];
        for tool in tools {
            let visit = rules(&[]).visit(false, FetchSlot::alone());
            let read = visit.scope(tool.execute(json!({ "url": url }), &ctx));
            read.await.unwrap();
            let html = visit.html().unwrap_or_default();
            assert!(
                html.contains("<title>A page</title>"),
                "{} {kind}",
                tool.name()
            );
        }
    }
}

#[tokio::test]
async fn test_what_is_past_the_size_limit_is_ignored() {
    let _env_lock = crate::global_env_lock();
    let rules = Arc::new(SiteRules::new());
    let limit = 512 * 1024;
    let start = "User-agent: *\nDisallow: /early\n";
    // The limit cuts the last line after `Disallow: /`, which would close all.
    let filler = "#".repeat(limit - start.len() - "\nDisallow: /".len());
    let site = Site::start(vec![(
        "/robots.txt",
        text(format!("{start}{filler}\nDisallow: /late\n")),
    )])
    .await;
    let says = async |path: &str| rules.check(&site.url(path), false).await;
    assert_eq!(says("/early").await, ROBOTS_NO);
    assert_eq!(says("/late").await, Verdict::Allowed);
    assert_eq!(says("/page").await, Verdict::Allowed);
}

#[tokio::test]
async fn test_a_cached_page_is_held_to_the_rules() {
    let _env_lock = crate::global_env_lock();
    let site = Site::start(vec![
        ("/robots.txt", closed("/private")),
        ("/private", article()),
        ("/a", to("/private")),
    ])
    .await;
    let (_dir, ctx) = ctx();
    // The agent read both pages before, without the rules.
    for path in ["/private", "/a"] {
        let output = mf_fetch(&site.url(path), &ctx).await;
        assert_eq!(error_of(&output), None, "{output:?}");
    }
    let rules = Arc::new(SiteRules::new());
    for path in ["/private", "/a"] {
        let visit = rules.visit(false, FetchSlot::alone());
        let output = visit.scope(mf_fetch(&site.url(path), &ctx)).await;
        assert!(error_of(&output).is_some(), "{path}: {output:?}");
        assert!(visit.refusal().is_some(), "{path}");
    }
}

#[tokio::test]
async fn test_a_page_cached_by_an_earlier_run_is_held_to_new_rules() {
    let _env_lock = crate::global_env_lock();
    let site = Site::start(vec![("/page", article())]).await;
    let (_dir, ctx) = ctx();
    let url = site.url("/page");
    let read = async |rules: &Arc<SiteRules>| {
        let visit = rules.visit(false, FetchSlot::alone());
        visit.scope(mf_fetch(&url, &ctx)).await;
        visit.refusal().is_some()
    };
    let open = rules(&[]);
    assert!(!read(&open).await);
    // The second read is from the cache.
    assert!(!read(&open).await);
    assert_eq!(site.requests(), ["/page"]);
    let closed = rules(&[(&site.url("/robots.txt"), "User-agent: *\nDisallow: /\n")]);
    assert!(read(&closed).await);
    assert_eq!(site.requests(), ["/page"]);
}

/// The rules of every address on the way to a cached page hold in a later run.
#[tokio::test]
async fn test_a_cached_redirect_is_held_to_the_rules_of_the_whole_way() {
    let _env_lock = crate::global_env_lock();
    let site = Site::start(vec![("/a", to("/b")), ("/b", to("/c")), ("/c", article())]).await;
    let (_dir, ctx) = ctx();
    let url = site.url("/a");
    let robots = site.url("/robots.txt");
    let read = async |text: &str| {
        let visit = rules(&[(&robots, text)]).visit(false, FetchSlot::alone());
        let output = visit.scope(mf_fetch(&url, &ctx)).await;
        let refusal = visit.refusal().map(|refusal| refusal.to_string());
        assert_eq!(error_of(&output).is_some(), refusal.is_some());
        refusal
    };
    assert_eq!(read("").await, None);
    let way = ["/a", "/b", "/c"];
    assert_eq!(site.requests(), way);
    // From the cache.
    assert_eq!(read("").await, None);
    assert_eq!(site.requests(), way);
    let led = "it leads to another page: not allowed by the site's robots.txt";
    for (closed, refusal) in [
        ("/a", "not allowed by the site's robots.txt"),
        ("/b", led),
        ("/c", led),
    ] {
        let text = format!("User-agent: *\nDisallow: {closed}\n");
        assert_eq!(read(&text).await.as_deref(), Some(refusal), "{closed}");
    }
    assert_eq!(site.requests(), way);
}

#[tokio::test]
async fn test_mf_fetch_keeps_its_default() {
    let _env_lock = crate::global_env_lock();
    let site = Site::start(vec![
        ("/robots.txt", closed("/")),
        ("/page", article()),
        ("/a", to("/page")),
    ])
    .await;
    let (_dir, ctx) = ctx();
    let output = mf_fetch(&site.url("/a"), &ctx).await;
    assert_eq!(error_of(&output), None, "{output:?}");
    assert_eq!(site.requests(), ["/a", "/page"]);

    // With `respect_robots`, a server error still allows, and agents.txt is
    // not looked at.
    let site = Site::start(vec![
        ("/robots.txt", answer(500, "text/plain", "")),
        ("/agents.txt", text("Disallow: /\n")),
        ("/page", article()),
    ])
    .await;
    let input = json!({ "url": site.url("/page"), "respect_robots": true });
    let output = MfFetchTool.execute(input, &ctx).await.unwrap();
    assert_eq!(error_of(&output), None, "{output:?}");
    assert_eq!(site.requests(), ["/robots.txt", "/page"]);
}
