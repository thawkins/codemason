//! Pages built by JavaScript, opened in a browser (`masterfetch::browser`).
//!
//! The tests named `real_browser_*` use an installed browser and stub servers on
//! loopback; they ask nothing of the web. Without a browser that starts here they
//! print `SKIPPED` and prove nothing. `CODEMASON_TEST_BROWSER=<path>` picks the
//! browser, and `CODEMASON_TEST_BROWSER_REQUIRED=1` turns a skip into a failure.

#![cfg(unix)]
#![allow(clippy::await_holding_lock)] // reason: the env lock lasts as long as a test
#![allow(unsafe_code)] // reason: env vars for the loopback bypass (Rust 2024)

use std::collections::{BTreeSet, HashMap};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use codemason_tools_extended::masterfetch::browser::{
    BrowserError, PageBrowser, PageLimits, RenderedPage,
};
use codemason_tools_extended::masterfetch::fetch_slots::FetchSlot;
use codemason_tools_extended::masterfetch::http::USER_AGENT;
use codemason_tools_extended::masterfetch::site_rules::{
    RuleReader, RuleText, SiteRules, SiteVisit,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;

const BYPASS: &str = "CODEMASON_TOOLS_EXTENDED_TEST_NO_SSRF";

/// Let loopback addresses through, for as long as the guard lives.
fn loopback_allowed() -> std::sync::MutexGuard<'static, ()> {
    let guard = crate::global_env_lock();
    // SAFETY: the binary-wide env lock is held.
    unsafe { std::env::set_var(BYPASS, "1") };
    guard
}

/// The rules of every site: robots.txt texts by `host:port`.
#[derive(Default)]
struct Rules(HashMap<String, String>);

#[async_trait::async_trait]
impl RuleReader for Rules {
    async fn read(&self, url: &Url) -> RuleText {
        let site = format!(
            "{}:{}",
            url.host_str().unwrap_or_default(),
            url.port_or_known_default().unwrap_or_default()
        );
        match self.0.get(&site) {
            Some(text) if url.path() == "/robots.txt" => RuleText::Text(text.clone()),
            Some(_) | None => RuleText::Missing,
        }
    }
}

/// A visit without rules.
fn free_visit() -> SiteVisit {
    visit_with(&[])
}

fn visit_with(robots: &[(&str, &str)]) -> SiteVisit {
    let texts = robots
        .iter()
        .map(|(site, text)| (site.to_string(), text.to_string()));
    let rules = SiteRules::with_reader(Arc::new(Rules(texts.collect())));
    Arc::new(rules).visit(false, FetchSlot::alone())
}

/// A request that a stub server got.
#[derive(Debug, Clone)]
struct Seen {
    method: String,
    path: String,
    /// The head in lower case.
    head: String,
    body: String,
}

/// What a stub server answers: the lines of the head after the status, and the
/// body.
struct Reply(u16, String, String);

fn html(body: &str) -> Reply {
    Reply(200, "content-type: text/html\r\n".into(), body.into())
}

fn script(body: &str) -> Reply {
    Reply(200, "content-type: text/javascript\r\n".into(), body.into())
}

fn redirect(to: &str) -> Reply {
    Reply(302, format!("location: {to}\r\n"), String::new())
}

/// A server on loopback that keeps all that reaches it.
struct Stub {
    port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
    _task: tokio::task::JoinSet<()>,
}

impl Stub {
    /// Serve `answer(path)`; what it has no answer for is an empty text that any
    /// page may read.
    async fn serve(answer: impl Fn(&str) -> Option<Reply> + Send + Sync + 'static) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
        let kept = seen.clone();
        let answer = Arc::new(answer);
        let mut task = tokio::task::JoinSet::new();
        task.spawn(async move {
            loop {
                let Ok((mut connection, _)) = listener.accept().await else {
                    return;
                };
                let (kept, answer) = (kept.clone(), answer.clone());
                tokio::spawn(async move {
                    let mut got = Vec::new();
                    let mut chunk = [0; 4096];
                    let head_end = loop {
                        let read = connection.read(&mut chunk).await.unwrap_or(0);
                        got.extend_from_slice(&chunk[..read]);
                        let end = got.windows(4).position(|w| w == b"\r\n\r\n");
                        if end.is_some() || read == 0 {
                            break end.unwrap_or(got.len());
                        }
                    };
                    let head = String::from_utf8_lossy(&got[..head_end]).into_owned();
                    let mut first = head.split_whitespace().map(str::to_string);
                    let method = first.next().unwrap_or_default();
                    let path = first.next().unwrap_or_default();
                    let head = head.to_ascii_lowercase();
                    let length = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length: "));
                    let length: usize = length.and_then(|l| l.parse().ok()).unwrap_or(0);
                    while got.len() < head_end + 4 + length {
                        let read = connection.read(&mut chunk).await.unwrap_or(0);
                        if read == 0 {
                            break;
                        }
                        got.extend_from_slice(&chunk[..read]);
                    }
                    let body = got.get(head_end + 4..).unwrap_or_default();
                    kept.lock().unwrap().push(Seen {
                        method,
                        path: path.clone(),
                        head,
                        body: String::from_utf8_lossy(body).into_owned(),
                    });
                    let Reply(status, head, body) = answer(&path).unwrap_or_else(|| {
                        Reply(200, "content-type: text/plain\r\n".into(), String::new())
                    });
                    let reply = format!(
                        "HTTP/1.1 {status} X\r\n{head}access-control-allow-origin: *\r\n\
                         access-control-allow-headers: *\r\ncontent-length: {}\r\n\
                         connection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = connection.write_all(reply.as_bytes()).await;
                });
            }
        });
        Self {
            port,
            seen,
            _task: task,
        }
    }

    /// One page at `/`, and scripts at the other paths.
    async fn page(page: impl Into<String>, scripts: &[(&str, &str)]) -> Self {
        let page = page.into();
        let scripts: HashMap<String, String> = scripts
            .iter()
            .map(|(path, text)| (path.to_string(), text.to_string()))
            .collect();
        Self::serve(move |path| match path {
            "/" => Some(html(&page)),
            _ => scripts.get(path).map(|text| script(text)),
        })
        .await
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn site(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    fn paths(&self) -> BTreeSet<String> {
        self.seen().into_iter().map(|seen| seen.path).collect()
    }

    /// Assert that nothing but `paths` was asked for.
    #[track_caller]
    fn saw_only(&self, paths: &[&str]) {
        let paths: BTreeSet<String> = paths.iter().map(ToString::to_string).collect();
        assert_eq!(self.paths(), paths);
    }
}

/// Keeps the page busy for two seconds, so that what it started has time to leave.
const KEEP_BUSY: &str = "<script>let n = 0; const tick = setInterval(async () => { \
     await fetch('/tick'); if (++n > 7) clearInterval(tick); }, 250);</script>";

/// Limits that a slow computer does not meet.
fn wide() -> PageLimits {
    PageLimits {
        start: Duration::from_secs(40),
        page: Duration::from_secs(60),
        settle: Duration::from_secs(50),
        pages: 100,
        ..PageLimits::default()
    }
}

fn skip(why: &str) {
    assert!(
        std::env::var_os("CODEMASON_TEST_BROWSER_REQUIRED").is_none(),
        "a browser is required: {why}"
    );
    eprintln!("SKIPPED, nothing was tested: {why}");
}

/// The installed browser, when it starts here.
async fn real_browser(limits: PageLimits) -> Option<PageBrowser> {
    let program = match std::env::var_os("CODEMASON_TEST_BROWSER") {
        Some(program) => Some(PathBuf::from(program)),
        None => {
            let path = std::env::var_os("PATH").unwrap_or_default();
            ["google-chrome", "chromium", "microsoft-edge"]
                .iter()
                .flat_map(|name| std::env::split_paths(&path).map(move |dir| dir.join(name)))
                .find(|program| program.is_file())
        }
    };
    let Some(program) = program else {
        skip("no browser is installed");
        return None;
    };
    let browser = PageBrowser::with_program(program, limits);
    let probe = Stub::page("<p>probe</p>", &[]).await;
    match browser.read(&probe.url("/"), &free_visit()).await {
        Ok(_) => Some(browser),
        Err(BrowserError::CannotStart(why)) => {
            skip(why);
            None
        }
        Err(other) => panic!("the browser starts but does not read: {other}"),
    }
}

// ---------------------------------------------------------------------------
// With an installed browser
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn real_browser_text_written_by_a_script_is_read() {
    let _env = loopback_allowed();
    let Some(browser) = real_browser(wide()).await else {
        return;
    };
    let server = Stub::serve(|path| match path {
        "/start" => Some(Reply(
            302,
            "location: /app\r\nset-cookie: a=b; path=/\r\n".into(),
            String::new(),
        )),
        "/app" => Some(html(
            "<html><body><div id=root></div><script src=/app.js></script></body></html>",
        )),
        "/app.js" => Some(script(
            "fetch('/data', {method: 'POST', body: 'question'}).then(r => r.text()).then(t => {
               document.getElementById('root').innerHTML = `<p>Written: ${t}</p>
                 <i>${navigator.userAgent}|${navigator.webdriver}|\
                 ${JSON.stringify(navigator.userAgentData?.brands)}</i>`; });",
        )),
        "/data" => Some(Reply(200, String::new(), "the answer".into())),
        _ => None,
    })
    .await;
    let page = browser.read(&server.url("/start"), &free_visit()).await;
    let RenderedPage { url, status, html } = page.unwrap();
    assert_eq!((url, status), (server.url("/app"), 200));
    assert!(html.contains("<p>Written: the answer</p>"), "{html}");
    // It says what it is, to the page and to the site.
    assert!(html.contains(&format!("{USER_AGENT}|true|")), "{html}");
    assert!(!html.contains("Chrom"), "{html}");
    let seen = server.seen();
    assert!(
        seen.iter()
            .any(|s| s.method == "POST" && s.body == "question")
    );
    // A cookie from the redirect holds for the page and its requests.
    let has_cookie = seen.iter().filter(|s| s.head.contains("cookie: a=b\r\n"));
    let has_cookie: Vec<_> = has_cookie.map(|s| s.path.as_str()).collect();
    assert_eq!(has_cookie, ["/app", "/app.js", "/data"]);
    for seen in seen {
        assert!(seen.head.contains(&format!("user-agent: {USER_AGENT}\r\n")));
        assert!(!seen.head.contains("sec-ch-ua"), "{}", seen.head);
        assert!(!seen.head.contains("chrom"), "{}", seen.head);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn real_browser_a_private_address_is_never_requested_from_a_script() {
    let _env = loopback_allowed();
    let Some(browser) = real_browser(wide()).await else {
        return;
    };
    let private = Stub::serve(|_| None).await;
    let port = private.port;
    // `/lock` puts the address checks back while the page is open.
    let server = Stub::serve(move |path| match path {
        "/" => Some(html(&format!(
            "<p id=out>-</p><script>(async () => {{
               const ask = url => fetch(url).then(() => 'reached', () => 'blocked');
               const before = await ask('http://127.0.0.1:{port}/before');
               await ask('/lock');
               const after = [];
               for (const host of ['127.0.0.1', '[::1]', 'localhost', 'name.localhost',
                                   '2130706433', '127.1', '169.254.169.254', '10.0.0.1'])
                 after.push(await ask(`http://${{host}}:{port}/after`));
               document.getElementById('out').textContent = [before, ...after].join();
             }})()</script>"
        ))),
        "/lock" => {
            // SAFETY: the test holds the binary-wide env lock.
            unsafe { std::env::remove_var(BYPASS) };
            None
        }
        _ => None,
    })
    .await;
    // The final address is checked too, and is a private one by then.
    let page = browser.read(&server.url("/"), &free_visit()).await;
    assert!(matches!(page, Err(BrowserError::Refused(_))), "{page:?}");
    private.saw_only(&["/before"]);
    server.saw_only(&["/", "/lock"]);
}

/// The names of the last test that resolve to a private address, seen from the
/// request itself: with the checks on, and a control with them off.
#[tokio::test(flavor = "multi_thread")]
async fn a_name_that_resolves_to_a_private_address_is_not_connected_to() {
    let _env = loopback_allowed();
    let name = "name.localhost";
    let resolves = tokio::net::lookup_host((name, 1)).await;
    if !resolves.is_ok_and(|mut all| all.all(|at| at.ip().is_loopback())) {
        eprintln!("SKIPPED, nothing was tested: {name} does not resolve here");
        return;
    }
    let server = Stub::serve(|_| None).await;
    let url = format!("http://{name}:{}/", server.port);
    let ask = || async {
        let visit = free_visit();
        let send = codemason_tools_extended::masterfetch::http::send_page(&url, |r| r);
        visit.scope(send).await
    };
    assert!(ask().await.is_ok());
    // SAFETY: the binary-wide env lock is held.
    unsafe { std::env::remove_var(BYPASS) };
    assert!(ask().await.is_err());
    assert_eq!(server.seen().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn real_browser_a_redirect_and_a_websocket_are_checked() {
    let _env = loopback_allowed();
    let Some(browser) = real_browser(wide()).await else {
        return;
    };
    let server = Stub::serve(|path| match path {
        "/" => Some(html(&format!(
            "<p id=out></p><script>
               for (const scheme of ['ws', 'wss']) {{
                 const s = new WebSocket(`${{scheme}}://${{location.host}}/socket`);
                 s.onerror = () => out.textContent += 'no socket;'; }}
               fetch('/moved').catch(() => out.textContent += 'no redirect;');
             </script>{KEEP_BUSY}"
        ))),
        "/moved" | "/leads-away" => Some(redirect("/closed/page")),
        _ => None,
    })
    .await;
    let robots = "User-agent: *\nDisallow: /closed/";
    let rules = [(&*server.site(), robots)];
    let page = browser.read(&server.url("/"), &visit_with(&rules)).await;
    let page = page.unwrap();
    // Once in the script itself.
    assert_eq!(page.html.matches("no socket;").count(), 3, "{}", page.html);
    assert!(page.html.contains("no redirect;"), "{}", page.html);
    server.saw_only(&["/", "/moved", "/tick"]);
    // The sockets went to the browser's proxy, which refused them.
    assert!(browser.refused_connections() > 0);

    let visit = visit_with(&rules);
    let refused = browser.read(&server.url("/leads-away"), &visit).await;
    assert!(
        matches!(refused, Err(BrowserError::Refused(_))),
        "{refused:?}"
    );
    assert!(visit.refusal().is_some());
    server.saw_only(&["/", "/moved", "/tick", "/leads-away"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn real_browser_a_request_against_the_site_rules_is_not_sent() {
    let _env = loopback_allowed();
    let Some(browser) = real_browser(wide()).await else {
        return;
    };
    let server = Stub::page(
        "<p id=out>text</p><script>
           fetch('/closed/data').catch(() => out.textContent += ' blocked');
           fetch('/open').then(() => out.textContent += ' open');
           fetch('/put', {method: 'PUT'}).catch(() => out.textContent += ' no-put');
           fetch('/del', {method: 'DELETE'}).catch(() => out.textContent += ' no-delete');
         </script>",
        &[],
    )
    .await;
    let visit = visit_with(&[(&server.site(), "User-agent: *\nDisallow: /closed/")]);
    let page = browser.read(&server.url("/"), &visit).await.unwrap();
    for word in ["blocked", "open", "no-put", "no-delete"] {
        assert!(page.html.contains(word), "{word}: {}", page.html);
    }
    server.saw_only(&["/", "/open"]);
    // A part that is left out does not refuse the page.
    assert_eq!(visit.refusal(), None);
}

/// Frames of other sites and both kinds of workers are held like the page.
#[tokio::test(flavor = "multi_thread")]
async fn real_browser_frames_and_workers_are_held() {
    let _env = loopback_allowed();
    let Some(browser) = real_browser(wide()).await else {
        return;
    };
    const ASK: &str = "fetch('/open-FROM'); fetch('/closed/FROM').catch(() => 0);";
    let other = Stub::page(
        format!("<script>{}</script>", ASK.replace("FROM", "frame")),
        &[],
    )
    .await;
    let server = Stub::page(
        format!(
            "<iframe src='http://localhost:{}/'></iframe><iframe srcdoc=\"<script>{}</script>\">\
             </iframe><script>new Worker('/worker.js'); new SharedWorker('/shared.js');
             new Worker(URL.createObjectURL(new Blob([`fetch('{}');fetch('{}')`])));
             </script>{KEEP_BUSY}",
            other.port,
            "fetch('/open-srcdoc');fetch('/closed/srcdoc')",
            "http://BLOB/open-blob",
            "http://BLOB/closed/blob",
        )
        .replace("http://BLOB", "${location.origin}"),
        &[
            ("/worker.js", &ASK.replace("FROM", "worker")),
            ("/shared.js", &ASK.replace("FROM", "shared")),
        ],
    )
    .await;
    let robots = "User-agent: *\nDisallow: /closed/";
    let there = format!("localhost:{}", other.port);
    let visit = visit_with(&[(&server.site(), robots), (&there, robots)]);
    browser.read(&server.url("/"), &visit).await.unwrap();
    other.saw_only(&["/", "/open-frame"]);
    server.saw_only(&[
        "/",
        "/tick",
        "/worker.js",
        "/open-worker",
        "/shared.js",
        "/open-shared",
        "/open-srcdoc",
        "/open-blob",
    ]);
}

/// Every way to ask for something that is blocked as a kind.
#[tokio::test(flavor = "multi_thread")]
async fn real_browser_other_ways_out_are_closed() {
    let _env = loopback_allowed();
    let Some(browser) = real_browser(wide()).await else {
        return;
    };
    let ways: &[(&str, &str)] = &[
        (
            "beacon",
            "<script>navigator.sendBeacon('/x', 'data')</script>",
        ),
        ("event stream", "<script>new EventSource('/x')</script>"),
        (
            "window",
            "<script>window.open('/x'); window.open('/x', '_blank', 'noopener')</script>",
        ),
        (
            "clicked link",
            "<a id=a href=/x target=_blank ping=/y>a</a><script>a.click()</script>",
        ),
        (
            "ping",
            "<a id=a href='#here' ping=/x>a</a><script>a.click()</script>",
        ),
        (
            "service worker",
            "<script>navigator.serviceWorker.register('/x')</script>",
        ),
        (
            "links",
            "<link rel=preconnect href=http://localhost:PORT><link rel=prefetch href=/x>\
             <link rel=dns-prefetch href=http://localhost:PORT><link rel=prerender href=/x>\
             <link rel=icon href=/x><link rel=manifest href=/x>",
        ),
        (
            "speculation rules",
            "<script type=speculationrules>{\"prerender\":[{\"urls\":[\"/x\"],\
             \"eagerness\":\"immediate\"}],\"prefetch\":[{\"urls\":[\"/y\"],\
             \"eagerness\":\"immediate\"}]}</script>",
        ),
        (
            "media",
            "<img src=/x><img srcset='/x 1x'><video src=/x autoplay></video>\
             <audio src=/x autoplay></audio><picture><source srcset=/x><img src=/y></picture>\
             <style>@font-face{font-family:f;src:url(/x)}p{font-family:f;\
             background:url(/y)}</style><p>text</p><script>new Image().src = '/x'</script>",
        ),
        (
            "policy report",
            "<meta http-equiv=Content-Security-Policy content=\"img-src 'none'\"><img src=/x>",
        ),
        (
            "other schemes",
            "<iframe src='file:///etc/hostname'></iframe><iframe src='ftp://localhost:PORT/'>\
             </iframe><iframe src='chrome://version'></iframe>\
             <script>fetch('ftp://localhost:PORT/').catch(() => 0)</script>",
        ),
    ];
    for (name, way) in ways {
        let other = Stub::serve(|_| None).await;
        let way = way.replace("PORT", &other.port.to_string());
        let page = format!("{way}<p>text</p>{KEEP_BUSY}");
        let server = Stub::serve(move |path| match path {
            "/" => Some(Reply(
                200,
                "content-type: text/html\r\nlink: </x>; rel=prefetch\r\n\
                 content-security-policy-report-only: default-src 'none'; report-uri /x\r\n"
                    .into(),
                page.clone(),
            )),
            _ => None,
        });
        let server = server.await;
        let read = browser.read(&server.url("/"), &free_visit()).await;
        let read = read.unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(read.html.contains("text"), "{name}");
        let extra: Vec<_> = server
            .seen()
            .into_iter()
            .filter(|seen| seen.path != "/" && seen.path != "/tick")
            .collect();
        assert!(extra.is_empty(), "{name}: {extra:?}");
        let elsewhere = other.seen();
        assert!(elsewhere.is_empty(), "{name}: {elsewhere:?}");
    }
}

/// UDP goes past a proxy: WebRTC and WebTransport.
#[tokio::test(flavor = "multi_thread")]
async fn real_browser_nothing_leaves_over_udp() {
    let _env = loopback_allowed();
    let Some(browser) = real_browser(wide()).await else {
        return;
    };
    let udp = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let tcp = Stub::serve(|_| None).await;
    let (u, t) = (udp.local_addr().unwrap().port(), tcp.port);
    let server = Stub::page(
        format!(
            "<p id=out>text</p><script>
             const peer = new RTCPeerConnection({{iceServers: [
               {{urls: ['stun:127.0.0.1:{u}', 'stun:localhost:{u}']}},
               {{urls: ['turn:127.0.0.1:{u}', 'turn:127.0.0.1:{t}?transport=tcp'],
                 username: 'u', credential: 'c'}}]}});
             peer.createDataChannel('c');
             peer.onicecandidate = e => {{
               if (e.candidate) out.textContent += ' candidate:' + e.candidate.candidate; }};
             peer.createOffer().then(o => peer.setLocalDescription(o))
               .then(() => out.textContent += ' offered');
             for (const host of ['127.0.0.1', 'localhost'])
               try {{ new WebTransport(`https://${{host}}:{u}/`).ready.catch(
                 () => out.textContent += ' no-transport'); }} catch (e) {{
                 out.textContent += ' no-transport'; }}
             </script>{KEEP_BUSY}"
        ),
        &[],
    )
    .await;
    let page = browser.read(&server.url("/"), &free_visit()).await.unwrap();
    assert!(page.html.contains("offered"), "{}", page.html);
    let mut packet = [0; 64];
    let got = udp.try_recv(&mut packet);
    assert!(got.is_err(), "{got:?} of {packet:?}");
    tcp.saw_only(&[]);
}

#[tokio::test(flavor = "multi_thread")]
async fn real_browser_a_page_that_leads_on_is_checked_again() {
    let _env = loopback_allowed();
    let Some(browser) = real_browser(wide()).await else {
        return;
    };
    let server = Stub::serve(|path| match path {
        "/refresh" => Some(html("<meta http-equiv=refresh content='0;url=/next'>")),
        "/script" => Some(html("<script>location.href = '/next'</script>")),
        "/other-site" => Some(html(
            "<script>location.href = `http://localhost:${location.port}/next`</script>",
        )),
        "/closed-refresh" => Some(html("<meta http-equiv=refresh content='0;url=/closed/a'>")),
        "/pushed" => Some(html(
            "<p>text</p><script>history.pushState(0, '', '/closed/b')</script>",
        )),
        "/downloads" => Some(html(
            "<p>stays</p><a id=a href=/file download>a</a><script>a.click()</script>",
        )),
        "/loop" => Some(redirect("/loop")),
        "/next" => Some(html("<p>the next page</p>")),
        "/gone" => Some(Reply(
            410,
            "content-type: text/html\r\n".into(),
            "gone".into(),
        )),
        "/file" => Some(Reply(
            200,
            "content-type: application/zip\r\ncontent-disposition: attachment\r\n".into(),
            "PK".into(),
        )),
        "/blob" => Some(html(
            "<script>location.href = URL.createObjectURL(new Blob(['<p>text</p>'],
               {type: 'text/html'}))</script>",
        )),
        "/data" => Some(html(
            "<p>stays</p><script>location.href = 'data:text/html,x'</script>",
        )),
        _ => None,
    })
    .await;
    let robots = "User-agent: *\nDisallow: /closed/";
    let site = server.site();
    let read = async |path: &str| {
        let visit = visit_with(&[(&*site, robots)]);
        browser.read(&server.url(path), &visit).await
    };
    for path in ["/refresh", "/script"] {
        let page = read(path).await.unwrap();
        assert_eq!(page.url, server.url("/next"));
        assert!(page.html.contains("the next page"));
    }
    let elsewhere = read("/other-site").await.unwrap();
    assert_eq!(
        elsewhere.url,
        format!("http://localhost:{}/next", server.port)
    );
    assert!(elsewhere.html.contains("the next page"));
    for path in ["/closed-refresh", "/pushed"] {
        let refused = read(path).await;
        assert!(
            matches!(refused, Err(BrowserError::Refused(_))),
            "{path}: {refused:?}"
        );
    }
    assert_eq!(read("/gone").await, Err(BrowserError::Status(410)));
    for path in ["/file", "/blob", "/loop"] {
        let none = read(path).await;
        assert!(
            matches!(none, Err(BrowserError::NoPage(_))),
            "{path}: {none:?}"
        );
    }
    for path in ["/data", "/downloads"] {
        let page = read(path).await.unwrap();
        assert!(page.html.contains("stays"), "{path}: {}", page.html);
        assert_eq!((page.url, page.status), (server.url(path), 200));
    }
    assert!(
        !server
            .paths()
            .iter()
            .any(|path| path.starts_with("/closed/"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn real_browser_limits_of_a_page_hold() {
    let _env = loopback_allowed();
    let limits = PageLimits {
        requests: 5,
        bytes: 100_000,
        settle: Duration::from_secs(3),
        ..wide()
    };
    let Some(browser) = real_browser(limits).await else {
        return;
    };
    let server = Stub::serve(|path| match path {
        "/many" => Some(html(
            "<p>text</p><script>(async () => { for (let i = 0; i < 50; i++)
               await fetch('/n' + i).catch(() => 0); })()</script>",
        )),
        "/large" => Some(html("<p>text</p><script src=/huge></script>")),
        "/huge" => Some(script(&"/".repeat(200_000))),
        // Never quiet, and asks for something for ever.
        "/busy" => Some(html(
            "<p>text</p><script>setInterval(() => document.title += '.', 50);
               (async () => { for (;;) await new Promise(r => setTimeout(r, 100)); })();
               alert('stop'); confirm('stop');</script>",
        )),
        _ => None,
    })
    .await;
    for path in ["/many", "/large", "/busy"] {
        let page = browser.read(&server.url(path), &free_visit()).await;
        assert!(page.unwrap().html.contains("text"), "{path}");
    }
    let many = server.paths();
    // The page and its icon are requests too.
    let many = many.iter().filter(|path| path.starts_with("/n")).count();
    assert!((1..5).contains(&many), "{many}");
}

/// The processes that descend from `root`, and those of its group.
fn processes_of(root: u32) -> BTreeSet<u32> {
    let mut parents = Vec::new();
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        // After the name in brackets: state, parent, group.
        let rest = stat.rsplit(") ").next().unwrap_or_default();
        let mut rest = rest.split(' ');
        if rest.next() == Some("Z") {
            continue;
        }
        let parent: u32 = rest.next().and_then(|n| n.parse().ok()).unwrap_or(0);
        let group: u32 = rest.next().and_then(|n| n.parse().ok()).unwrap_or(0);
        parents.push((pid, parent, group));
    }
    let mut found = BTreeSet::from([root]);
    loop {
        let more: Vec<u32> = parents
            .iter()
            .filter(|(pid, parent, group)| {
                !found.contains(pid) && (found.contains(parent) || *group == root)
            })
            .map(|(pid, ..)| *pid)
            .collect();
        if more.is_empty() {
            return found;
        }
        found.extend(more);
    }
}

fn is_alive(pid: u32) -> bool {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let state = stat.rsplit(") ").next().unwrap_or_default();
    !state.is_empty() && !state.starts_with('Z')
}

/// Wait for the end of `pids`, long enough for a busy computer.
#[track_caller]
fn assert_all_end(pids: &BTreeSet<u32>) {
    let end = std::time::Instant::now() + Duration::from_secs(20);
    while pids.iter().any(|pid| is_alive(*pid)) {
        assert!(std::time::Instant::now() < end, "still there: {pids:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The profile directories of browsers in the test's own temp directory.
fn profiles(temp: &Path) -> usize {
    std::fs::read_dir(temp).unwrap().count()
}

/// Point the system's temp directory at one of the test's own.
fn own_temp() -> tempfile::TempDir {
    let temp = crate::test_temp_dir().unwrap();
    // SAFETY: the caller holds the binary-wide env lock.
    unsafe { std::env::set_var("TMPDIR", temp.path()) };
    temp
}

/// The profile directory in the command line of the browser `pid`.
#[cfg(target_os = "linux")]
fn profile_of(pid: u32) -> PathBuf {
    let line = std::fs::read_to_string(format!("/proc/{pid}/cmdline")).unwrap();
    let profile = line
        .split('\0')
        .find_map(|a| a.strip_prefix("--user-data-dir="));
    PathBuf::from(profile.unwrap())
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn real_browser_no_process_and_no_profile_remains() {
    let _env = loopback_allowed();
    let server = Stub::serve(|path| match path {
        "/" => Some(html("<p>text</p>")),
        "/hangs" => Some(html("<script>for (;;) {}</script>")),
        _ => None,
    })
    .await;
    for way in ["end", "drop", "cancel", "time limit"] {
        let page = match way {
            "time limit" => Duration::from_secs(15),
            _ => wide().page,
        };
        let Some(browser) = real_browser(PageLimits { page, ..wide() }).await else {
            return;
        };
        let all = processes_of(browser.process_id().unwrap());
        assert!(all.len() > 2, "{all:?}");
        // The browser's sandbox filters the system calls of its processes.
        let is_filtered = |pid: &u32| {
            let status = std::fs::read_to_string(format!("/proc/{pid}/status"));
            status.is_ok_and(|status| status.contains("Seccomp:\t2"))
        };
        assert!(all.iter().any(is_filtered), "the sandbox is off");
        let profile = profile_of(browser.process_id().unwrap());
        assert!(profile.join("Default").is_dir());
        match way {
            "end" => browser.end(),
            "drop" => drop(browser),
            "cancel" => {
                let url = server.url("/hangs");
                let visit = free_visit();
                let read = browser.read(&url, &visit);
                let cut = tokio::time::timeout(Duration::from_secs(2), read).await;
                assert!(cut.is_err());
                browser.end();
                assert_eq!(browser.process_id(), None);
            }
            _ => {
                let read = browser.read(&server.url("/hangs"), &free_visit()).await;
                assert_eq!(read, Err(BrowserError::OutOfTime(15)));
                assert_eq!(browser.process_id(), None);
                // The next page starts another browser.
                let next = browser.read(&server.url("/"), &free_visit()).await;
                assert!(next.unwrap().html.contains("text"));
                let next = processes_of(browser.process_id().unwrap());
                browser.end();
                assert_all_end(&next);
            }
        }
        assert_all_end(&all);
        assert!(!profile.exists(), "{way}");
    }
}

/// Started by the next test, which kills it: a program that has a browser open.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn helper_keeps_a_browser_open() {
    let Some(report) = std::env::var_os("CODEMASON_TEST_BROWSER_HELPER") else {
        return;
    };
    let _env = loopback_allowed();
    let Some(browser) = real_browser(wide()).await else {
        std::fs::write(report, "none").unwrap();
        return;
    };
    let all = processes_of(browser.process_id().unwrap());
    let all: Vec<String> = all.iter().map(ToString::to_string).collect();
    let report = PathBuf::from(report);
    std::fs::write(report.with_extension("part"), all.join(" ")).unwrap();
    std::fs::rename(report.with_extension("part"), report).unwrap();
    tokio::time::sleep(Duration::from_secs(120)).await;
}

#[cfg(target_os = "linux")]
#[test]
fn real_browser_ends_when_the_program_is_killed() {
    let _env = crate::global_env_lock();
    let temp = crate::test_temp_dir().unwrap();
    let report = temp.path().join("report");
    let mut program = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "test_mf_browser::helper_keeps_a_browser_open"])
        .env("CODEMASON_TEST_BROWSER_HELPER", &report)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let end = std::time::Instant::now() + Duration::from_secs(60);
    while !report.exists() {
        assert!(std::time::Instant::now() < end, "the helper gave no report");
        std::thread::sleep(Duration::from_millis(50));
    }
    let pids = std::fs::read_to_string(&report).unwrap();
    let pids: BTreeSet<u32> = pids.split(' ').filter_map(|pid| pid.parse().ok()).collect();
    if pids.is_empty() {
        program.wait().unwrap();
        skip("the helper had no browser");
        return;
    }
    let root = pids.iter().find(|pid| is_alive(**pid)).unwrap();
    let profile = profile_of(*root);
    // The probe's own processes can have ended since.
    let alive: BTreeSet<u32> = pids.into_iter().filter(|pid| is_alive(*pid)).collect();
    program.kill().unwrap();
    program.wait().unwrap();
    assert!(alive.len() > 2, "{alive:?}");
    assert_all_end(&alive);
    // Nobody was left to delete it.
    std::fs::remove_dir_all(profile).unwrap();
}

// ---------------------------------------------------------------------------
// With a stand-in for the browser
// ---------------------------------------------------------------------------

/// A program in `dir` that keeps its arguments, starts a child, and then does
/// `then`.
fn stand_in(dir: &Path, then: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let program = dir.join("browser");
    let text = format!(
        "#!/bin/sh\nhere=\"${{0%/*}}\"\nprintf '%s\\n' \"$@\" > \"$here/args\"\n\
         env > \"$here/env\"\nls -ld \"$HOME\" > \"$here/home\"\necho x >> \"$here/starts\"\n\
         sleep 300 &\necho $! > \"$here/child\"\n{then}\n"
    );
    std::fs::write(&program, text).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    program
}

fn short() -> PageLimits {
    PageLimits {
        start: Duration::from_secs(3),
        ..wide()
    }
}

fn read_text(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

const URL: &str = "https://example.com/";

#[tokio::test]
async fn test_sandbox_is_never_turned_off() {
    let dir = crate::test_temp_dir().unwrap();
    let _env = crate::global_env_lock();
    // SAFETY: the binary-wide env lock is held.
    unsafe { std::env::set_var("SOME_API_KEY", "secret") };
    let fails = "echo 'No usable sandbox! ...' >&2; exit 1";
    let browser = PageBrowser::with_program(stand_in(dir.path(), fails), short());
    let read = browser.read(URL, &free_visit()).await;
    let Err(BrowserError::CannotStart(why)) = read else {
        panic!("{read:?}");
    };
    assert!(why.contains("sandbox"), "{why}");
    let args = read_text(&dir.path().join("args"));
    assert!(!args.contains("no-sandbox") && !args.contains("setuid-sandbox"));
    let args: Vec<&str> = args.lines().collect();
    assert!(args.contains(&"--remote-debugging-pipe"));
    assert!(
        !args
            .iter()
            .any(|a| a.starts_with("--remote-debugging-port"))
    );
    assert!(args.contains(&"--proxy-bypass-list=<-loopback>"));
    assert!(!read_text(&dir.path().join("env")).contains("SOME_API_KEY"));

    // It is not started again.
    let again = browser.read(URL, &free_visit()).await;
    assert_eq!(again, Err(BrowserError::CannotStart(why)));
    assert_eq!(read_text(&dir.path().join("starts")).lines().count(), 1);
}

#[tokio::test]
async fn test_profile_is_new_and_deleted() {
    let _env = crate::global_env_lock();
    let temp = own_temp();
    let dir = crate::test_temp_dir().unwrap();
    let program = stand_in(dir.path(), "exec sleep 300");
    let mut seen = BTreeSet::new();
    for _ in 0..2 {
        let browser = PageBrowser::with_program(program.clone(), short());
        let visit = free_visit();
        let read = browser.read(URL, &visit);
        let cut = tokio::time::timeout(Duration::from_secs(1), read).await;
        assert!(cut.is_err());
        assert_eq!(profiles(temp.path()), 1);
        let home = read_text(&dir.path().join("home"));
        assert!(home.starts_with("drwx------"), "{home}");
        assert!(home.contains(temp.path().to_str().unwrap()), "{home}");
        seen.insert(home.split(' ').next_back().unwrap().to_string());
        browser.end();
        assert_eq!(profiles(temp.path()), 0);
    }
    assert_eq!(seen.len(), 2);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn test_cancel_ends_the_browser_and_its_children() {
    for way in ["end", "drop", "never answers"] {
        let dir = crate::test_temp_dir().unwrap();
        let program = stand_in(dir.path(), "exec sleep 300");
        let browser = PageBrowser::with_program(program, short());
        let visit = free_visit();
        let read = browser.read(URL, &visit);
        if way == "never answers" {
            assert!(matches!(read.await, Err(BrowserError::CannotStart(_))));
        } else {
            let cut = tokio::time::timeout(Duration::from_secs(1), read).await;
            assert!(cut.is_err());
        }
        let child: u32 = read_text(&dir.path().join("child")).trim().parse().unwrap();
        match way {
            "end" => browser.end(),
            "drop" => drop(browser),
            _ => {}
        }
        assert_all_end(&BTreeSet::from([child]));
    }
}

#[tokio::test]
async fn test_page_and_time_limits() {
    let dir = crate::test_temp_dir().unwrap();
    let program = stand_in(dir.path(), "exec sleep 300");
    let none = PageLimits { pages: 0, ..wide() };
    let browser = PageBrowser::with_program(program, none);
    let read = browser.read(URL, &free_visit()).await;
    assert_eq!(read, Err(BrowserError::PagesUsed(0)));

    let limits = PageLimits::default();
    assert_eq!(limits.pages, 10);
    assert_eq!(limits.page, Duration::from_secs(20));
    assert!(limits.settle < limits.page);

    // A site that wants more than 10 seconds between pages had its one page.
    let slow = [("example.com:443", "User-agent: *\nCrawl-delay: 11")];
    let browser = PageBrowser::with_program(dir.path().join("browser"), short());
    let refused = browser.read(URL, &visit_with(&slow)).await;
    let Err(BrowserError::Refused(why)) = refused else {
        panic!("{refused:?}");
    };
    assert!(why.to_string().contains("more than 10 seconds"), "{why}");
    assert!(
        !dir.path().join("starts").exists(),
        "the browser was started"
    );
}

/// A page's turn at its site is taken before its time starts.
#[tokio::test(flavor = "multi_thread")]
async fn real_browser_a_short_crawl_delay_is_waited_for() {
    let _env = loopback_allowed();
    let Some(browser) = real_browser(wide()).await else {
        return;
    };
    let server = Stub::page("<p>text</p><script>fetch('/a'); fetch('/b')</script>", &[]).await;
    let rules = visit_with(&[(&server.site(), "User-agent: *\nCrawl-delay: 2")]);
    let url = server.url("/");
    rules.admit(&url, false).await.unwrap();
    let start = std::time::Instant::now();
    browser.read(&url, &rules).await.unwrap();
    assert!(start.elapsed() >= Duration::from_millis(1900));
    server.saw_only(&["/", "/a", "/b"]);
}
