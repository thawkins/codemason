//! The rules that sites set for automated readers, for one run.
//!
//! [`SiteRules`] reads the rule files of a site once and answers whether a page
//! may be read:
//!
//! - `/robots.txt` (RFC 9309): `Allow`, `Disallow` and `Crawl-delay`.
//! - `Content-Usage` in it (IETF AIPREF drafts): `ai-use=n` closes a page,
//!   except one that the user named.
//! - `/.well-known/agents.txt`, else `/agents.txt`, in the form of either
//!   Internet-Draft. It can only close pages, and only when it is understood.
//!
//! No site has to have these files. One that is missing (404, 410, or a web page
//! in its place) restricts nothing. Any other failure to read one, such as 403,
//! 429, 5xx or a timeout, is an error, and no page of the site is read in the run.
//!
//! A site is a scheme, host and port. The rules looked for are those for
//! [`PRODUCT_TOKEN`], or else for `*`.
//!
//! A user can turn the rules off for a run: [`SiteRules::ignored`] then requests
//! no rule file. The address checks stay.
//!
//! A [`SiteVisit`] is the fetch of one page under these rules. While its
//! [`SiteVisit::scope`] runs, [`send_page`](super::http::send_page) asks it
//! before every request, redirects included, right after the address check. Code
//! that runs without a visit, such as the agent's own `mf_fetch`, is not
//! affected.
//!
//! What a rule file says is untrusted. Only the name of the file leaves this
//! module.
//!
//! Depends on [`super::robots`] for the rules, [`super::security`] for the
//! address checks and [`super::http`] for the requests.

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use reqwest::StatusCode;
use tokio::sync::OnceCell;
use tokio::time::Instant;
use url::Url;

use super::fetch_slots::FetchSlot;
use super::robots::{AgentsRules, RobotsRules, build_path, parse_agents_txt, parse_robots_txt};
use super::security::validate_url;

/// The name that a rule file calls this program by, in any letter case.
pub const PRODUCT_TOKEN: &str = "codemason";

/// How long reading one rule file may take, its redirects included.
pub const RULE_FILE_TIMEOUT: Duration = Duration::from_secs(5);

/// The longest `Crawl-delay` that is waited for. Of a site that asks for more,
/// one page is read.
pub const MAX_CRAWL_DELAY: Duration = Duration::from_secs(10);

/// How much of a page's HTML [`SiteVisit::html`] has at least: enough for its
/// `<head>`.
pub const PAGE_HEAD_BYTES: usize = 64 * 1024;

/// How many redirects of a rule file are followed (RFC 9309 S. 2.3.1.2).
const MAX_RULE_REDIRECTS: usize = 5;

/// The rule of a site that closed a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleFile {
    /// `Disallow` or `Crawl-delay` in robots.txt.
    Robots,
    /// `Content-Usage: ai-use=n` in robots.txt.
    ContentUsage,
    /// `Disallow` in agents.txt.
    Agents,
}

impl fmt::Display for RuleFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Robots => "robots.txt",
            Self::ContentUsage => "robots.txt (Content-Usage: ai-use=n)",
            Self::Agents => "agents.txt",
        })
    }
}

/// What a site's rules say about a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The page may be read.
    Allowed,
    /// The rule file closes the page.
    Refused(RuleFile),
    /// This file may exist and could not be read, so the site is not read.
    Unavailable(RuleFile),
}

/// Why a page was not requested. Its text names the rule file and nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refusal {
    cause: Cause,
    /// The page that was asked for leads to the one refused.
    redirected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cause {
    Rule(RuleFile),
    /// The site's one page for a long `Crawl-delay` was read.
    Delay,
    /// This file could not be read.
    Unavailable(RuleFile),
}

impl Refusal {
    /// Whether a rule file could not be read, so that nobody knows if the site
    /// allows the page.
    #[must_use]
    pub fn is_unavailable(&self) -> bool {
        matches!(self.cause, Cause::Unavailable(_))
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.redirected {
            f.write_str("it leads to another page: ")?;
        }
        match self.cause {
            Cause::Rule(file) => write!(f, "not allowed by the site's {file}"),
            Cause::Delay => write!(
                f,
                "not allowed by the site's robots.txt, which asks for more than {} seconds \
                 between pages, so one page was read",
                MAX_CRAWL_DELAY.as_secs()
            ),
            Cause::Unavailable(file) => write!(f, "the site's {file} could not be read"),
        }
    }
}

impl std::error::Error for Refusal {}

/// What a request for a rule file gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleText {
    /// The file's text.
    Text(String),
    /// There is no such file: a 404 or 410 answer, or a web page in its place.
    Missing,
    /// The file could not be read: any other answer, a timeout, a network error,
    /// too many redirects or an address that must not be read.
    Unreadable,
}

/// Fetches rule files. Tests give the texts without a server.
#[async_trait::async_trait]
pub trait RuleReader: Send + Sync {
    /// Fetch the rule file at `url`.
    async fn read(&self, url: &Url) -> RuleText;
}

/// Reads rule files from the web, with the address checks of pages.
struct WebRuleReader;

#[async_trait::async_trait]
impl RuleReader for WebRuleReader {
    async fn read(&self, url: &Url) -> RuleText {
        tokio::time::timeout(RULE_FILE_TIMEOUT, fetch_rule_file(url))
            .await
            .unwrap_or(RuleText::Unreadable)
    }
}

/// Says of every site that it has no rule file, without asking it.
struct NoRuleFiles;

#[async_trait::async_trait]
impl RuleReader for NoRuleFiles {
    async fn read(&self, _url: &Url) -> RuleText {
        RuleText::Missing
    }
}

async fn fetch_rule_file(url: &Url) -> RuleText {
    let Ok(client) = super::http::shared_unredirected_client() else {
        return RuleText::Unreadable;
    };
    let mut url = url.clone();
    for _ in 0..=MAX_RULE_REDIRECTS {
        if validate_url(url.as_str()).is_err() {
            return RuleText::Unreadable;
        }
        let Ok(response) = client.get(url.clone()).send().await else {
            return RuleText::Unreadable;
        };
        if let Some(next) = super::http::redirect_target(&response) {
            url = next;
            continue;
        }
        let status = response.status();
        let missing = [StatusCode::NOT_FOUND, StatusCode::GONE].contains(&status);
        if missing || (status.is_success() && is_web_page(&response)) {
            return RuleText::Missing;
        }
        if !status.is_success() {
            return RuleText::Unreadable;
        }
        return read_rule_text(response).await;
    }
    RuleText::Unreadable
}

/// Whether the answer is a web page. Many sites send one for any address.
fn is_web_page(response: &reqwest::Response) -> bool {
    let kind = response.headers().get(reqwest::header::CONTENT_TYPE);
    is_html(kind.and_then(|kind| kind.to_str().ok()).unwrap_or_default())
}

/// Whether a `Content-Type` is that of a web page.
///
/// Stricter than what the tools read as HTML (`extractor::is_html`), because a
/// web page in place of a rule file lifts every restriction.
fn is_html(content_type: &str) -> bool {
    // Some servers send the header twice, which gives a list.
    let mut kinds = content_type.split([';', ',']).map(str::trim);
    kinds.any(|kind| {
        ["text/html", "application/xhtml+xml"]
            .iter()
            .any(|page| kind.eq_ignore_ascii_case(page))
    })
}

/// The first [`MAX_SMALL_BODY_BYTES`](super::http::MAX_SMALL_BODY_BYTES) of the
/// file. A line that the limit cuts is left out: half a rule is another rule.
async fn read_rule_text(mut response: reqwest::Response) -> RuleText {
    let limit = super::http::MAX_SMALL_BODY_BYTES;
    let mut bytes: Vec<u8> = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => bytes.extend_from_slice(&chunk),
            Ok(None) => break,
            Err(_) => return RuleText::Unreadable,
        }
        if bytes.len() > limit {
            bytes.truncate(limit);
            let whole = bytes.iter().rposition(|b| matches!(b, b'\n' | b'\r'));
            bytes.truncate(whole.unwrap_or(0));
            break;
        }
    }
    RuleText::Text(String::from_utf8_lossy(&bytes).into_owned())
}

/// The rules of every site that one run reads. Share one between all fetches of
/// the run: each rule file is then read once.
pub struct SiteRules {
    reader: Arc<dyn RuleReader>,
    /// By scheme, host and port.
    sites: Mutex<HashMap<String, Arc<Site>>>,
    visits: AtomicU64,
}

/// One site.
#[derive(Default)]
struct Site {
    /// `None` when robots.txt could not be read.
    robots: OnceCell<Option<RobotsRules>>,
    /// `None` when agents.txt could not be read.
    agents: OnceCell<Option<AgentsRules>>,
    pace: Mutex<Pace>,
}

/// The page requests made to a site.
#[derive(Default)]
struct Pace {
    /// When the last one started.
    last: Option<Instant>,
    /// The visit that read the only page, for a long `Crawl-delay`.
    only: Option<u64>,
}

impl Default for SiteRules {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for SiteRules {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SiteRules")
            .field("sites", &lock(&self.sites).len())
            .finish_non_exhaustive()
    }
}

impl SiteRules {
    /// Rules that are read from the web when a site is first met.
    #[must_use]
    pub fn new() -> Self {
        Self::with_reader(Arc::new(WebRuleReader))
    }

    /// Rules for a run whose user turned them off: no rule file is requested, and
    /// every page that has a public address may be read, without a wait.
    #[must_use]
    pub fn ignored() -> Self {
        Self::with_reader(Arc::new(NoRuleFiles))
    }

    /// [`Self::new`] with `reader` in place of the web, for tests.
    #[doc(hidden)]
    #[must_use]
    pub fn with_reader(reader: Arc<dyn RuleReader>) -> Self {
        Self {
            reader,
            sites: Mutex::default(),
            visits: AtomicU64::new(0),
        }
    }

    /// Whether the page at `url` may be read. The site's rules are fetched when
    /// they are not known yet.
    ///
    /// An address that must not be read gives [`Verdict::Unavailable`], and
    /// nothing is requested from it. A browser that loads a page asks this for
    /// each of its requests.
    ///
    /// # Arguments
    /// * `url` - the address of the page.
    /// * `user_named` - the user gave this address, so `ai-use=n` does not
    ///   apply. Every other rule does.
    pub async fn check(&self, url: &str, user_named: bool) -> Verdict {
        let Some((site, page)) = self.site(url) else {
            return Verdict::Unavailable(RuleFile::Robots);
        };
        let Some(robots) = self.robots(&site, &page).await else {
            return Verdict::Unavailable(RuleFile::Robots);
        };
        let path = build_path(&page);
        if !robots.is_allowed(PRODUCT_TOKEN, &path) {
            return Verdict::Refused(RuleFile::Robots);
        }
        if !user_named && robots.refuses_ai_use(PRODUCT_TOKEN, &path) {
            return Verdict::Refused(RuleFile::ContentUsage);
        }
        match self.agents(&site, &page, robots).await {
            None => Verdict::Unavailable(RuleFile::Agents),
            Some(agents) if !agents.is_allowed(&path) => Verdict::Refused(RuleFile::Agents),
            Some(_) => Verdict::Allowed,
        }
    }

    /// The `Crawl-delay` that the site of `url` asks for, however long, or `None`
    /// when it asks for none. The site's rules are fetched when they are not
    /// known yet.
    pub async fn delay(&self, url: &str) -> Option<Duration> {
        let (site, page) = self.site(url)?;
        let delay = self.robots(&site, &page).await?.own_delay(PRODUCT_TOKEN)?;
        // Too long for a `Duration` is too long to wait for.
        let delay = Duration::try_from_secs_f64(delay).unwrap_or(Duration::MAX);
        Some(delay).filter(|delay| !delay.is_zero())
    }

    /// Start the fetch of one page.
    ///
    /// # Arguments
    /// * `user_named` - see [`Self::check`].
    /// * `slot` - given back while the page waits for its turn.
    #[must_use]
    pub fn visit(self: &Arc<Self>, user_named: bool, slot: FetchSlot) -> SiteVisit {
        SiteVisit(Arc::new(Visit {
            rules: self.clone(),
            id: self.visits.fetch_add(1, Ordering::Relaxed),
            user_named,
            slot,
            refusal: Mutex::default(),
            html: Mutex::default(),
        }))
    }

    /// The site of `url` and the address, when it may be read at all.
    fn site(&self, url: &str) -> Option<(Arc<Site>, Url)> {
        validate_url(url).ok()?;
        let url = Url::parse(url).ok()?;
        // Leaves out the port when it is the scheme's own.
        let key = url.origin().ascii_serialization();
        let site = lock(&self.sites).entry(key).or_default().clone();
        Some((site, url))
    }

    async fn robots<'s>(&self, site: &'s Site, page: &Url) -> Option<&'s RobotsRules> {
        let read = || async {
            match self.reader.read(&rule_file(page, "/robots.txt")).await {
                RuleText::Text(text) => Some(parse_robots_txt(&text)),
                RuleText::Missing => Some(RobotsRules::default()),
                RuleText::Unreadable => None,
            }
        };
        site.robots.get_or_init(read).await.as_ref()
    }

    /// The rules of agents.txt, or `None` when it could not be read. The second
    /// place is tried only when the file is missing in the first, and a place that
    /// robots.txt closes is not looked in.
    async fn agents<'s>(
        &self,
        site: &'s Site,
        page: &Url,
        robots: &RobotsRules,
    ) -> Option<&'s AgentsRules> {
        let read = || async {
            for path in ["/.well-known/agents.txt", "/agents.txt"] {
                if !robots.is_allowed(PRODUCT_TOKEN, path) {
                    continue;
                }
                match self.reader.read(&rule_file(page, path)).await {
                    RuleText::Text(text) => return Some(parse_agents_txt(&text, PRODUCT_TOKEN)),
                    RuleText::Missing => {}
                    RuleText::Unreadable => return None,
                }
            }
            Some(AgentsRules::default())
        };
        site.agents.get_or_init(read).await.as_ref()
    }
}

/// The address of the rule file at `path` on the site of `page`.
fn rule_file(page: &Url, path: &str) -> Url {
    let mut url = page.clone();
    url.set_path(path);
    url.set_query(None);
    url.set_fragment(None);
    // A page's sign-in is not for its site's public files. Only an address
    // without a host refuses this.
    let _ = url.set_username(""); // INTENTIONAL: an http address has a host
    let _ = url.set_password(None); // INTENTIONAL: an http address has a host
    url
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

tokio::task_local! {
    /// The visit that the requests of this task belong to.
    static VISIT: SiteVisit;
}

/// The fetch of one page under its site's rules: the page itself, its redirects
/// and what else is requested for it. Clones are the same visit.
#[derive(Clone)]
pub struct SiteVisit(Arc<Visit>);

struct Visit {
    rules: Arc<SiteRules>,
    id: u64,
    user_named: bool,
    slot: FetchSlot,
    /// The first refusal.
    refusal: Mutex<Option<Refusal>>,
    /// See [`SiteVisit::html`].
    html: Mutex<Option<Arc<str>>>,
}

impl fmt::Debug for SiteVisit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SiteVisit")
            .field("id", &self.0.id)
            .field("user_named", &self.0.user_named)
            .finish_non_exhaustive()
    }
}

impl SiteVisit {
    /// Run `work` with every page request in it held to the rules. Work that it
    /// spawns as a task of its own is not.
    pub async fn scope<T>(&self, work: impl Future<Output = T>) -> T {
        VISIT.scope(self.clone(), work).await
    }

    /// The visit that the current task is in, if any.
    pub(crate) fn current() -> Option<Self> {
        VISIT.try_with(Clone::clone).ok()
    }

    /// Why this visit was refused, if it was.
    #[must_use]
    pub fn refusal(&self) -> Option<Refusal> {
        *lock(&self.0.refusal)
    }

    /// The HTML that the page was read from, or its first [`PAGE_HEAD_BYTES`].
    ///
    /// It is there when a tool of this crate read an HTML page in this visit.
    /// What else is wanted of the page, such as its date, then takes no second
    /// request, which would need a turn of its own at a site with a
    /// `Crawl-delay`.
    #[must_use]
    pub fn html(&self) -> Option<Arc<str>> {
        lock(&self.0.html).clone()
    }

    /// Keep `html` for [`Self::html`], when the fetch tools read the answer as an
    /// HTML page.
    pub(crate) fn keep_html(&self, status: u16, content_type: &str, html: &str) {
        if (200..300).contains(&status) && super::extractor::is_html(content_type) {
            *lock(&self.0.html) = Some(Arc::from(html));
        }
    }

    /// Whether the rules allow a page that was read earlier: the address asked
    /// for and those of the redirects from there.
    ///
    /// # Errors
    /// The [`Refusal`] when they do not allow one of them.
    pub(crate) async fn check_way(&self, way: &[String]) -> Result<(), Refusal> {
        for (hop, url) in way.iter().enumerate() {
            self.check_hop(url, hop > 0).await?;
        }
        Ok(())
    }

    /// Whether the rules allow the page at `url`, without a request for it.
    ///
    /// # Errors
    /// The [`Refusal`] when they do not.
    pub async fn check(&self, url: &str) -> Result<(), Refusal> {
        self.check_hop(url, false).await
    }

    /// Wait until the page at `url` may be requested. Call it right before the
    /// request.
    ///
    /// # Arguments
    /// * `url` - the address of the request.
    /// * `redirected` - an earlier request led here, which the refusal says.
    ///
    /// # Errors
    /// The [`Refusal`] when the rules do not allow the request.
    pub async fn admit(&self, url: &str, redirected: bool) -> Result<(), Refusal> {
        self.check_hop(url, redirected).await?;
        let visit = &*self.0;
        let Some(delay) = visit.rules.delay(url).await else {
            return Ok(());
        };
        let Some((site, _)) = visit.rules.site(url) else {
            return Err(self.refused(Cause::Unavailable(RuleFile::Robots), redirected));
        };
        if delay > MAX_CRAWL_DELAY {
            if site.take_only_page(visit.id) {
                return Ok(());
            }
            return Err(self.refused(Cause::Delay, redirected));
        }
        // Several pages can wake for the same turn: one gets it.
        while let Some(wait) = site.take_turn(delay) {
            visit.slot.wait(wait).await;
        }
        Ok(())
    }

    /// Wait until a page of this visit may be requested once more, in a browser.
    ///
    /// Unlike [`Self::admit`], it refuses a site with a `Crawl-delay` above
    /// [`MAX_CRAWL_DELAY`], where the first request was the one page. It leaves
    /// the visit's [`FetchSlot`] alone, so call it from
    /// [`Self::without_place`].
    ///
    /// # Arguments
    /// As [`Self::admit`].
    ///
    /// # Errors
    /// The [`Refusal`] when the rules do not allow the request.
    pub(crate) async fn admit_again(&self, url: &str, redirected: bool) -> Result<(), Refusal> {
        while let Some(wait) = self.try_admit_again(url, redirected).await? {
            tokio::time::sleep(wait).await;
        }
        Ok(())
    }

    /// [`Self::admit_again`] for a caller that waits by itself.
    ///
    /// # Returns
    /// `None` when the page may be requested now, else how long to wait before
    /// asking again.
    pub(crate) async fn try_admit_again(
        &self,
        url: &str,
        redirected: bool,
    ) -> Result<Option<Duration>, Refusal> {
        self.check_hop(url, redirected).await?;
        let rules = &self.0.rules;
        let Some(delay) = rules.delay(url).await else {
            return Ok(None);
        };
        if delay > MAX_CRAWL_DELAY {
            return Err(self.refused(Cause::Delay, redirected));
        }
        let Some((site, _)) = rules.site(url) else {
            return Err(self.refused(Cause::Unavailable(RuleFile::Robots), redirected));
        };
        Ok(site.take_turn(delay))
    }

    /// Whether the rules allow a request that a page makes by itself. A `false`
    /// does not refuse the visit.
    pub(crate) async fn allows(&self, url: &str) -> bool {
        let visit = &*self.0;
        visit.rules.check(url, visit.user_named).await == Verdict::Allowed
    }

    /// Run `work`, which has a time limit of its own, while other pages have the
    /// place of this one.
    pub async fn without_place<T>(&self, work: impl Future<Output = T>) -> T {
        self.0.slot.leave();
        let done = work.await;
        self.0.slot.enter().await;
        done
    }

    async fn check_hop(&self, url: &str, redirected: bool) -> Result<(), Refusal> {
        let visit = &*self.0;
        let verdict = visit.rules.check(url, visit.user_named);
        // Reading the rules has its own time limit.
        match visit.slot.untimed(verdict).await {
            Verdict::Allowed => Ok(()),
            Verdict::Refused(file) => Err(self.refused(Cause::Rule(file), redirected)),
            Verdict::Unavailable(file) => Err(self.refused(Cause::Unavailable(file), redirected)),
        }
    }

    fn refused(&self, cause: Cause, redirected: bool) -> Refusal {
        let refusal = Refusal { cause, redirected };
        lock(&self.0.refusal).get_or_insert(refusal);
        refusal
    }
}

impl Site {
    /// Take the one page that is read of the site. What else the visit that has
    /// it requests, such as a redirect, is the same page.
    fn take_only_page(&self, visit: u64) -> bool {
        *lock(&self.pace).only.get_or_insert(visit) == visit
    }

    /// Take the turn to request a page, or say how long to wait for one.
    fn take_turn(&self, delay: Duration) -> Option<Duration> {
        let mut pace = lock(&self.pace);
        let left = pace.last.map(|last| delay.saturating_sub(last.elapsed()));
        let left = left.filter(|left| !left.is_zero());
        if left.is_none() {
            pace.last = Some(Instant::now());
        }
        left
    }
}
