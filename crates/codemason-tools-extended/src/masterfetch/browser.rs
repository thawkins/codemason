//! Opens web pages that are built by JavaScript in an installed browser, for
//! one research run.
//!
//! [`PageBrowser`] drives Chrome, Chromium or Edge over the browser's debugging
//! protocol. The rule of this module: **no request leaves the browser**. The
//! browser holds each request (the protocol's `Fetch` domain), and this process
//! makes the request in its place, after the address checks of
//! [`super::security`] and the site rules of [`super::site_rules`], and hands the
//! answer to the browser. The browser itself has no way out:
//!
//! - its proxy for everything, loopback included, is a `Sink`, which refuses all;
//! - it resolves no name and no address but that of the sink;
//! - UDP that goes past a proxy (QUIC, WebRTC) is turned off.
//!
//! So a kind of request that the protocol does not hold (a WebSocket, a
//! preconnect, a report, whatever a new version of the browser adds) reaches
//! nothing, also when it is for a host that the page already uses. A proxy that
//! passed encrypted connections on could not tell those from the page's own.
//!
//! The browser is started in its own process group with a new profile and its own
//! sandbox, and talks over a pipe, not a port. It ends with [`PageBrowser::end`],
//! when the [`PageBrowser`] is dropped, and by itself when the pipe closes because
//! this process is gone.
//!
//! Depends on `codemason_tools_core` to end the process group, and on
//! [`super::http`] for the requests.

#![cfg_attr(not(unix), allow(dead_code, unused_imports))] // reason: only `launch` on Unix uses them

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinSet;
use tokio::time::{Instant, timeout, timeout_at};

use super::extractor::is_html;
use super::http::{MAX_REDIRECTS, MAX_RESPONSE_BODY_BYTES, USER_AGENT};
use super::site_rules::{Refusal, SiteVisit};
use codemason_types::strutil::truncate_bytes_no_ellipsis;

/// How many pages one run opens in the browser.
pub const MAX_PAGES_PER_RUN: usize = 10;

/// How long one page may take, from the navigation to its text.
pub const PAGE_TIME_LIMIT: Duration = Duration::from_secs(20);

/// When a page that goes on loading is read as it is.
pub const SETTLE_LIMIT: Duration = Duration::from_secs(15);

/// A loaded page is ready when it asked for nothing during this time.
pub const QUIET_TIME: Duration = Duration::from_millis(500);

/// How long the browser may take to start.
pub const START_TIME_LIMIT: Duration = Duration::from_secs(10);

/// How many requests of one page are sent. Later ones are blocked.
pub const MAX_REQUESTS_PER_PAGE: usize = 200;

/// How many sites one page may ask for something. A site that is new costs up to
/// three rule files before the request itself, so a page that names hundreds would
/// have this program knock on every one. The text of a page comes from a few.
/// Requests to further sites are blocked.
pub const MAX_SITES_PER_PAGE: usize = 20;

/// How many bytes the answers to one page may have in all, unpacked.
pub const MAX_BYTES_PER_PAGE: usize = 32 * 1024 * 1024;

/// How many requests of a page are under way at once, with the reading of the rule
/// files that each may need first.
pub const MAX_CONNECTIONS: usize = 6;

/// The most characters of the finished HTML that are taken over.
pub const MAX_RENDERED_CHARS: usize = 8 * 1024 * 1024;

/// The longest body of a request that a page may send.
pub const MAX_SENT_BYTES: usize = 1024 * 1024;

/// How often a page may lead to another one, redirects included.
pub const MAX_NAVIGATIONS: usize = MAX_REDIRECTS;

/// The longest message of the browser: the HTML with every character escaped.
const MAX_MESSAGE_BYTES: usize = 6 * MAX_RENDERED_CHARS + 1024 * 1024;

/// How many messages of the browser wait to be handled.
const MESSAGE_QUEUE: usize = 64;

/// How much of the browser's error output is kept, to tell why it did not start.
const ERROR_OUTPUT_BYTES: usize = 8 * 1024;

/// How long to wait for the end of a killed browser and for its files.
const END_TIME_LIMIT: Duration = Duration::from_secs(2);

/// Gives the browser its pipe as the file descriptors 3 and 4. The browser and
/// its arguments are arguments of the script, never part of its text.
#[cfg(unix)]
const PIPE_SCRIPT: &str = r#"exec "$0" "$@" 3<&0 4>&1 </dev/null >/dev/null"#;

/// Programs that can open a page, in the order they are looked for.
const BROWSER_PROGRAMS: &[&str] = &[
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
    "microsoft-edge",
    "microsoft-edge-stable",
];

/// Where macOS has the browsers, which are not on `PATH`.
const BROWSER_APPS: &[&str] = &[
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
    "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
];

/// Features of the browser that ask for pages ahead of time or serve its maker.
const DISABLED_FEATURES: &str = "--disable-features=Translate,OptimizationHints,\
MediaRouter,DialMediaRouteProvider,Prerender2,PreconnectToSearch,\
AutofillServerCommunication,CertificateTransparencyComponentUpdater,\
InterestFeedContentSuggestions,AsyncDns,DnsOverHttps";

/// A page after its scripts ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedPage {
    /// The page's final address, which the rules of its site allow.
    pub url: String,
    /// The HTTP status of the page.
    pub status: u16,
    /// The page's HTML as the scripts left it.
    pub html: String,
}

/// Why a page was not read in the browser.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BrowserError {
    /// The browser does not start on this computer. It is not tried again.
    #[error("{0}")]
    CannotStart(&'static str),
    /// The run opened as many pages as it may.
    #[error("the run opened its {0} pages in the browser already")]
    PagesUsed(usize),
    /// The page took too long.
    #[error("the page was not ready in the browser after {0} seconds")]
    OutOfTime(u64),
    /// The rules of a site do not allow the page, or one that it leads to.
    #[error(transparent)]
    Refused(#[from] Refusal),
    /// The site answered with an error.
    #[error("the site answered the browser with HTTP status {0}")]
    Status(u16),
    /// There is no page to read.
    #[error("{0}")]
    NoPage(&'static str),
    /// The browser ended or did not do what it was asked for.
    #[error("the browser stopped working")]
    Broken,
}

/// Opens pages for one run. Tests put something in place of a browser.
#[async_trait::async_trait]
pub trait PageRenderer: Send + Sync {
    /// Open the page at `url` and return it when its scripts have run.
    ///
    /// Dropping the future closes the page.
    ///
    /// # Arguments
    /// * `url` - the address of the page.
    /// * `visit` - the fetch that the page belongs to; its rules hold for every
    ///   request of the page.
    ///
    /// # Errors
    /// The [`BrowserError`] that kept the page from being read.
    async fn render(&self, url: &str, visit: &SiteVisit) -> Result<RenderedPage, BrowserError>;

    /// End the browser, at the end of a run.
    fn end(&self);
}

/// The limits of a [`PageBrowser`].
#[doc(hidden)]
#[derive(Debug, Clone, Copy)]
pub struct PageLimits {
    /// See [`START_TIME_LIMIT`].
    pub start: Duration,
    /// See [`PAGE_TIME_LIMIT`].
    pub page: Duration,
    /// See [`SETTLE_LIMIT`].
    pub settle: Duration,
    /// See [`MAX_PAGES_PER_RUN`].
    pub pages: usize,
    /// See [`MAX_REQUESTS_PER_PAGE`].
    pub requests: usize,
    /// See [`MAX_SITES_PER_PAGE`].
    pub sites: usize,
    /// See [`MAX_BYTES_PER_PAGE`].
    pub bytes: usize,
}

impl Default for PageLimits {
    fn default() -> Self {
        Self {
            start: START_TIME_LIMIT,
            page: PAGE_TIME_LIMIT,
            settle: SETTLE_LIMIT,
            pages: MAX_PAGES_PER_RUN,
            requests: MAX_REQUESTS_PER_PAGE,
            sites: MAX_SITES_PER_PAGE,
            bytes: MAX_BYTES_PER_PAGE,
        }
    }
}

/// The browser of one run. It is started for the first page.
pub struct PageBrowser {
    program: PathBuf,
    limits: PageLimits,
    /// Held while a page is open: there is one at a time.
    link: tokio::sync::Mutex<Option<Link>>,
    run: Mutex<Run>,
}

/// What a [`PageBrowser`] did in the run.
#[derive(Default)]
struct Run {
    process: Option<Process>,
    pages: usize,
    /// Why the browser does not start.
    failed: Option<&'static str>,
    refused_connections: Arc<AtomicUsize>,
}

impl fmt::Debug for PageBrowser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PageBrowser")
            .field("program", &self.program)
            .finish_non_exhaustive()
    }
}

impl PageBrowser {
    /// The installed browser, or `None` when there is none that can be used. It
    /// is not started.
    ///
    /// On Windows this is always `None`: without unsafe code a pipe cannot be
    /// passed to the browser there.
    #[must_use]
    pub fn find() -> Option<Self> {
        Self::find_with(PageLimits::default())
    }

    /// [`Self::find`] with other limits, for tests.
    #[doc(hidden)]
    #[must_use]
    pub fn find_with(limits: PageLimits) -> Option<Self> {
        if !cfg!(unix) {
            return None;
        }
        let path = std::env::var_os("PATH").unwrap_or_default();
        let named = BROWSER_PROGRAMS
            .iter()
            .flat_map(|name| std::env::split_paths(&path).map(move |dir| dir.join(name)))
            // The others mean another file in every working directory.
            .filter(|program| program.is_absolute());
        let apps = BROWSER_APPS.iter().map(PathBuf::from);
        let apps = apps.filter(|_| cfg!(target_os = "macos"));
        let program = named.chain(apps).find(|program| is_program(program))?;
        Some(Self::with_program(program, limits))
    }

    /// A browser that is the file `program`, for tests.
    #[doc(hidden)]
    #[must_use]
    pub fn with_program(program: PathBuf, limits: PageLimits) -> Self {
        Self {
            program,
            limits,
            link: tokio::sync::Mutex::default(),
            run: Mutex::default(),
        }
    }

    /// The file that is started.
    #[doc(hidden)]
    #[must_use]
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// The process id of the browser while it runs, which is that of its group.
    #[doc(hidden)]
    #[must_use]
    pub fn process_id(&self) -> Option<u32> {
        let run = lock(&self.run);
        let running = run.process.as_ref()?.running.as_ref()?;
        Some(running.child.id())
    }

    /// How many connections the browser tried to open by itself in this run. All
    /// were refused.
    #[doc(hidden)]
    #[must_use]
    pub fn refused_connections(&self) -> usize {
        let run = lock(&self.run);
        run.refused_connections.load(Ordering::Relaxed)
    }

    /// Open the page at `url`, as [`PageRenderer::render`] does.
    ///
    /// Dropping the future is how a caller cancels: the page is closed, and what
    /// it still waits for is not requested. [`Self::end`] then ends the browser.
    ///
    /// # Errors
    /// The [`BrowserError`] that kept the page from being read.
    pub async fn read(&self, url: &str, visit: &SiteVisit) -> Result<RenderedPage, BrowserError> {
        // The page's turn at its site comes before its time starts. It is waited for
        // without the browser, which other sites' pages use meanwhile, and taken
        // with it, so that no page takes its turn and then waits for the browser.
        let mut link = loop {
            let link = self.link.lock().await;
            self.may_open()?;
            let Some(wait) = visit.try_admit_again(url, false).await? else {
                break link;
            };
            drop(link);
            tokio::time::sleep(wait).await;
        };
        let running = lock(&self.run).process.is_some();
        let mut started = match link.take().filter(|_| running) {
            Some(link) => link,
            None => self.start().await?,
        };
        lock(&self.run).pages += 1;
        let page = OpenPage::new(&mut started, visit, self.limits);
        let read = timeout(self.limits.page, page.read(url)).await;
        let read = read.unwrap_or(Err(BrowserError::OutOfTime(self.limits.page.as_secs())));
        if matches!(read, Err(BrowserError::OutOfTime(_) | BrowserError::Broken)) {
            // A page that hangs may have the browser hang too.
            self.stop();
        } else {
            *link = Some(started);
        }
        read
    }

    /// End the browser and all its processes, delete its profile, and forget what
    /// the run did.
    pub fn end(&self) {
        let run = std::mem::take(&mut *lock(&self.run));
        drop(run);
    }

    /// Whether the run may open one more page.
    fn may_open(&self) -> Result<(), BrowserError> {
        let run = lock(&self.run);
        if let Some(reason) = run.failed {
            return Err(BrowserError::CannotStart(reason));
        }
        if run.pages >= self.limits.pages {
            return Err(BrowserError::PagesUsed(self.limits.pages));
        }
        Ok(())
    }

    fn stop(&self) {
        let process = lock(&self.run).process.take();
        drop(process);
    }

    /// Start the browser. When that fails it is not tried again in the run.
    async fn start(&self) -> Result<Link, BrowserError> {
        self.stop();
        let refused = lock(&self.run).refused_connections.clone();
        let started = match launch(&self.program, refused).await {
            Ok((process, mut link, mut errors)) => {
                // From here on `end` reaches the process.
                lock(&self.run).process = Some(process);
                let greeting = timeout(self.limits.start, link.greet()).await;
                match greeting {
                    Ok(Ok(())) => return Ok(link),
                    Ok(Err(_)) | Err(_) => {
                        self.stop();
                        start_failure(&mut errors).await
                    }
                }
            }
            Err(error) => {
                tracing::warn!(error = %error, "the browser for web pages did not start");
                "the browser could not be started"
            }
        };
        lock(&self.run).failed = Some(started);
        Err(BrowserError::CannotStart(started))
    }
}

#[async_trait::async_trait]
impl PageRenderer for PageBrowser {
    async fn render(&self, url: &str, visit: &SiteVisit) -> Result<RenderedPage, BrowserError> {
        self.read(url, visit).await
    }

    fn end(&self) {
        Self::end(self);
    }
}

/// Whether `path` is a file that can be started.
fn is_program(path: &Path) -> bool {
    let Ok(file) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    let is_executable = std::os::unix::fs::PermissionsExt::mode(&file.permissions()) & 0o111 != 0;
    #[cfg(not(unix))]
    let is_executable = true;
    file.is_file() && is_executable
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Why the browser did not start, from its error output, which is not shown.
async fn start_failure(errors: &mut mpsc::Receiver<Vec<u8>>) -> &'static str {
    // The browser is dead, so its output has ended or is about to.
    let output = timeout(END_TIME_LIMIT, errors.recv()).await;
    let output = output.unwrap_or_default().unwrap_or_default();
    let output = String::from_utf8_lossy(&output).to_ascii_lowercase();
    if output.contains("sandbox") {
        "the browser cannot start with its sandbox on this computer"
    } else {
        "the browser could not be started"
    }
}

/// The command line of the browser.
///
/// Neither `--no-sandbox` nor `--disable-setuid-sandbox` may ever be here.
///
/// # Arguments
/// * `profile` - the profile's directory.
/// * `sink` - the port of the [`Sink`].
fn arguments(profile: &Path, sink: u16) -> Vec<std::ffi::OsString> {
    let mut profile_argument = std::ffi::OsString::from("--user-data-dir=");
    profile_argument.push(profile);
    let mut all = vec![profile_argument];
    let texts = [
        "--headless=new".to_string(),
        "--remote-debugging-pipe".to_string(),
        // The page can see that a program reads it.
        "--enable-automation".to_string(), // old-name-ok: a switch of the browser
        format!("--user-agent={USER_AGENT}"),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
        "--no-startup-window".to_string(),
        // The browser has no way to the network.
        format!("--proxy-server=http://127.0.0.1:{sink}"),
        "--proxy-bypass-list=<-loopback>".to_string(),
        "--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1".to_string(),
        "--disable-quic".to_string(),
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp".to_string(),
        "--webrtc-ip-handling-policy=disable_non_proxied_udp".to_string(),
        // It does not try to use one either.
        "--dns-prefetch-disable".to_string(),
        "--no-pings".to_string(),
        "--disable-background-networking".to_string(),
        "--disable-component-update".to_string(),
        "--disable-domain-reliability".to_string(),
        "--disable-client-side-phishing-detection".to_string(),
        "--disable-sync".to_string(),
        "--disable-breakpad".to_string(),
        "--disable-crash-reporter".to_string(),
        DISABLED_FEATURES.to_string(),
        // Nothing else runs in it, and it asks the user for nothing.
        "--disable-extensions".to_string(),
        "--disable-component-extensions-with-background-pages".to_string(),
        "--disable-default-apps".to_string(),
        "--disable-notifications".to_string(),
        "--deny-permission-prompts".to_string(),
        "--password-store=basic".to_string(),
        "--use-mock-keychain".to_string(),
        "--mute-audio".to_string(),
        "--blink-settings=imagesEnabled=false".to_string(),
    ];
    all.extend(texts.map(Into::into));
    all
}

/// The proxy of the browser. It refuses every connection, so it is of no use to
/// another program that finds its port.
struct Sink {
    port: u16,
    listener: TcpListener,
}

impl Sink {
    async fn open() -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        Ok(Self { port, listener })
    }

    /// Refuse what comes, one connection after the other, and count it.
    async fn refuse_all(self, count: Arc<AtomicUsize>) {
        loop {
            match self.listener.accept().await {
                Ok((mut connection, _)) => {
                    count.fetch_add(1, Ordering::Relaxed);
                    let answer =
                        b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    // INTENTIONAL: whether the browser hears the answer does not matter.
                    let _ = connection.try_write(answer);
                    let _ = connection.shutdown().await; // INTENTIONAL: as above
                }
                // Too many open files, say. Not at once again.
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
    }
}

/// The running browser. Dropping it kills the browser with its process group at
/// once. Then the profile is deleted, in a runtime on a thread for blocking work.
struct Process {
    /// `None` only while this is dropped.
    running: Option<Running>,
    /// The tasks that read, write and refuse. They end with this.
    tasks: JoinSet<()>,
}

struct Running {
    child: std::process::Child,
    _profile: Profile,
}

impl Drop for Process {
    fn drop(&mut self) {
        let Some(mut running) = self.running.take() else {
            return;
        };
        // The browser is not waited for before this, so its process id, which is
        // the id of the group, is still its own.
        codemason_tools_core::bash::kill_std_child_tree(&mut running.child);
        // A runtime that ends drops what it has not begun, which deletes the
        // profile too, and waits for what it has.
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => drop(runtime.spawn_blocking(move || running.clear_up())),
            Err(_) => running.clear_up(),
        }
    }
}

impl Running {
    /// Wait for the killed browser, then delete its profile.
    fn clear_up(mut self) {
        let end = std::time::Instant::now() + END_TIME_LIMIT;
        while matches!(self.child.try_wait(), Ok(None)) && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        // The profile is deleted after this, as a field.
    }
}

/// A new directory of its own for one browser, readable by the owner only.
struct Profile(PathBuf);

impl Profile {
    fn create() -> std::io::Result<Self> {
        // Short, because the browser puts a socket into it, and the path of a
        // socket has at most 104 bytes on macOS, half of which are its temp
        // directory.
        let id = uuid::Uuid::new_v4().simple().to_string();
        let name = format!("cm-{}", &id[..8]);
        let path = std::env::temp_dir().join(name);
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        // Fails when there is anything at the path already.
        builder.create(&path)?;
        Ok(Self(path))
    }

    /// Delete the directory. A process that was just killed can still write a
    /// file into it for a moment.
    fn delete(&self) {
        let end = std::time::Instant::now() + END_TIME_LIMIT;
        while let Err(error) = std::fs::remove_dir_all(&self.0) {
            if error.kind() == std::io::ErrorKind::NotFound {
                return;
            }
            if std::time::Instant::now() >= end {
                tracing::warn!(error = %error, path = %self.0.display(), "the browser's profile was not deleted");
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        self.delete();
    }
}

/// Start `program`.
///
/// # Returns
/// The process, the link to it, and a channel that gives the end of its error
/// output when that is over.
#[cfg(unix)]
async fn launch(
    program: &Path,
    refused: Arc<AtomicUsize>,
) -> std::io::Result<(Process, Link, mpsc::Receiver<Vec<u8>>)> {
    use std::os::unix::process::CommandExt;

    let sink = Sink::open().await?;
    let profile = Profile::create()?;
    let mut command = std::process::Command::new("/bin/sh");
    command
        .args(["-c", PIPE_SCRIPT])
        .arg(program)
        .args(arguments(&profile.0, sink.port))
        // Keys and tokens in the environment are not for a browser, and with a
        // home of its own it does not meet the user's certificates and settings.
        .env_clear()
        .env("HOME", &profile.0)
        .env("TMPDIR", &profile.0)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for name in ["PATH", "LANG"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    let mut child = command.spawn()?;
    let pipes = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let mut process = Process {
        running: Some(Running {
            child,
            _profile: profile,
        }),
        tasks: JoinSet::new(),
    };
    let (Some(input), Some(output), Some(errors)) = pipes else {
        return Err(std::io::Error::other("the browser has no pipe"));
    };
    let mut input = tokio::process::ChildStdin::from_std(input)?;
    let output = tokio::process::ChildStdout::from_std(output)?;
    let errors = tokio::process::ChildStderr::from_std(errors)?;

    let tasks = &mut process.tasks;
    tasks.spawn(sink.refuse_all(refused));
    let (sender, mut to_send) = mpsc::unbounded_channel::<String>();
    tasks.spawn(async move {
        while let Some(message) = to_send.recv().await {
            let mut message = message.into_bytes();
            message.push(0);
            if input.write_all(&message).await.is_err() {
                return;
            }
        }
    });
    let (received, receiver) = mpsc::channel(MESSAGE_QUEUE);
    tasks.spawn(read_messages(output, received));
    let (error_end, error_output) = mpsc::channel(1);
    tokio::spawn(async move {
        let end = last_bytes(errors).await;
        // INTENTIONAL: nobody asks once the browser has started.
        let _ = error_end.send(end).await;
    });
    let link = Link {
        sender,
        receiver,
        last_id: 0,
    };
    Ok((process, link, error_output))
}

#[cfg(not(unix))]
async fn launch(
    _program: &Path,
    _refused: Arc<AtomicUsize>,
) -> std::io::Result<(Process, Link, mpsc::Receiver<Vec<u8>>)> {
    Err(std::io::Error::other("not supported on this system"))
}

/// Read the messages of the browser, each of which ends in a zero byte, until the
/// browser ends or sends one that is too long.
async fn read_messages(output: impl AsyncRead + Unpin, messages: mpsc::Sender<Value>) {
    let mut output = BufReader::new(output);
    loop {
        let mut message = Vec::new();
        let limit = MAX_MESSAGE_BYTES as u64;
        let read = (&mut output).take(limit).read_until(0, &mut message).await;
        if read.is_err() || message.pop() != Some(0) {
            return;
        }
        // A message that cannot be read is lost: a request in it stays held.
        let Ok(message) = serde_json::from_slice(&message) else {
            continue;
        };
        if messages.send(message).await.is_err() {
            return;
        }
    }
}

/// Read `output` to its end and return its last [`ERROR_OUTPUT_BYTES`].
async fn last_bytes(mut output: impl AsyncRead + Unpin) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut chunk = [0; 1024];
    while let Ok(read @ 1..) = output.read(&mut chunk).await {
        kept.extend_from_slice(&chunk[..read]);
        kept.drain(..kept.len().saturating_sub(ERROR_OUTPUT_BYTES));
    }
    kept
}

/// The two ends of the debugging pipe.
struct Link {
    sender: mpsc::UnboundedSender<String>,
    receiver: mpsc::Receiver<Value>,
    last_id: u64,
}

impl Link {
    /// Send a command without waiting for its answer.
    ///
    /// # Returns
    /// The id that the answer will have.
    fn send(&mut self, session: Option<&str>, method: &str, params: Value) -> u64 {
        self.last_id += 1;
        let mut message = json!({ "id": self.last_id, "method": method, "params": params });
        if let Some(session) = session {
            message["sessionId"] = json!(session);
        }
        // INTENTIONAL: a browser that is gone shows when it is listened to.
        let _ = self.sender.send(message.to_string());
        self.last_id
    }

    /// Wait until the browser answers, and have it report every new page, frame
    /// and worker, stopped before it runs.
    async fn greet(&mut self) -> Result<(), BrowserError> {
        self.send(None, "Browser.getVersion", json!({}));
        let id = self.send(None, "Target.setAutoAttach", attach_params());
        loop {
            let message = self.receiver.recv().await.ok_or(BrowserError::Broken)?;
            if message["id"] == json!(id) {
                return match message.get("error") {
                    None => Ok(()),
                    Some(_) => Err(BrowserError::Broken),
                };
            }
        }
    }
}

fn attach_params() -> Value {
    json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true })
}

/// One page while it is open. Dropping it closes the page and ends its requests.
struct OpenPage<'a> {
    link: &'a mut Link,
    visit: &'a SiteVisit,
    limits: PageLimits,
    /// The page's own cookies and storage.
    context: Option<String>,
    /// The page's target, which is its main frame too.
    target: Option<String>,
    session: Option<String>,
    /// Pages that were reported before the target was known, with their sessions.
    reported: Vec<(String, String)>,
    /// The requests under way.
    answers: JoinSet<Answered>,
    connections: Arc<Semaphore>,
    /// How many bytes the answers had so far.
    bytes_read: Arc<AtomicUsize>,
    requests: usize,
    /// The sites that the page asked for something.
    sites: HashSet<String>,
    /// The sessions of the page, its frames and its workers. Those of a page that
    /// was open before can still send something.
    sessions: HashSet<String>,
    /// The answers that the browser has not taken yet, by the id of the command.
    given: HashMap<u64, Held>,
    navigations: usize,
    loaded: bool,
    status: Option<u16>,
    /// The status of the page that is open while another one is asked for.
    status_before: Option<u16>,
    /// When the page last asked for something, got an answer or was loaded.
    active: Instant,
}

/// A request that the browser holds.
struct Held {
    session: String,
    id: String,
    /// The page itself, not a part of it.
    is_page: bool,
    /// How many pages had been asked for with this one, when it is one.
    navigation: usize,
}

/// What became of a [`Held`] request.
struct Answered {
    held: Held,
    answer: Result<Answer, BrowserError>,
}

/// The answer of a site to a request.
struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

/// A request to make in place of the browser.
struct Request {
    method: Method,
    url: String,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Drop for OpenPage<'_> {
    fn drop(&mut self) {
        if let Some(context) = self.context.take() {
            let params = json!({ "browserContextId": context });
            self.link.send(None, "Target.disposeBrowserContext", params);
        }
    }
}

impl<'a> OpenPage<'a> {
    fn new(link: &'a mut Link, visit: &'a SiteVisit, limits: PageLimits) -> Self {
        Self {
            link,
            visit,
            limits,
            context: None,
            target: None,
            session: None,
            reported: Vec::new(),
            answers: JoinSet::new(),
            connections: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
            bytes_read: Arc::default(),
            requests: 0,
            sites: HashSet::new(),
            sessions: HashSet::new(),
            given: HashMap::new(),
            navigations: 0,
            loaded: false,
            status: None,
            status_before: None,
            active: Instant::now(),
        }
    }

    async fn read(mut self, url: &str) -> Result<RenderedPage, BrowserError> {
        let settle_end = Instant::now() + self.limits.settle;
        let session = self.open().await?;
        let session = Some(session.as_str());
        let went = self
            .call(session, "Page.navigate", json!({ "url": url }))
            .await?;
        if went["errorText"].as_str().is_some_and(|e| !e.is_empty()) {
            return Err(BrowserError::NoPage("the browser could not load the page"));
        }
        self.settle(settle_end).await?;
        let status = self.status.ok_or(BrowserError::Broken)?;
        let (url, html) = self.html(session).await?;
        if !is_web(&url) {
            return Err(BrowserError::NoPage(LEFT_THE_WEB));
        }
        // A script can change the address without a request.
        self.visit.check(&url).await?;
        Ok(RenderedPage { url, status, html })
    }

    /// Open an empty page that holds its requests.
    ///
    /// # Returns
    /// The session of the page.
    async fn open(&mut self) -> Result<String, BrowserError> {
        let made = self
            .call(None, "Target.createBrowserContext", json!({}))
            .await?;
        let context = text_of(&made["browserContextId"])?;
        self.context = Some(context.clone());
        let deny = json!({ "behavior": "deny", "browserContextId": context });
        self.call(None, "Browser.setDownloadBehavior", deny).await?;
        // Grants nothing, which refuses all that can be asked for.
        let refuse = json!({ "permissions": [], "browserContextId": context });
        self.call(None, "Browser.grantPermissions", refuse).await?;
        let blank = json!({ "url": "about:blank", "browserContextId": context });
        let made = self.call(None, "Target.createTarget", blank).await?;
        let target = text_of(&made["targetId"])?;
        let session = loop {
            if let Some(at) = self.reported.iter().position(|(id, _)| *id == target) {
                break self.reported.swap_remove(at).1;
            }
            self.next().await?;
        };
        self.target = Some(target);
        self.session = Some(session.clone());
        self.sessions.insert(session.clone());
        for (other, _) in std::mem::take(&mut self.reported) {
            self.close(&other);
        }
        let id = Some(session.as_str());
        self.call(id, "Fetch.enable", hold_params()).await?;
        self.call(id, "Target.setAutoAttach", attach_params())
            .await?;
        self.call(id, "Emulation.setUserAgentOverride", identity())
            .await?;
        self.call(id, "Page.enable", json!({})).await?;
        self.call(id, "Runtime.runIfWaitingForDebugger", json!({}))
            .await?;
        Ok(session)
    }

    /// Wait until the page has loaded and is quiet, or until `end`.
    async fn settle(&mut self, end: Instant) -> Result<(), BrowserError> {
        loop {
            let is_idle = self.loaded && self.answers.is_empty() && self.given.is_empty();
            let quiet = self.active + QUIET_TIME;
            let until = if is_idle { quiet.min(end) } else { end };
            if Instant::now() >= until {
                break;
            }
            if let Ok(next) = timeout_at(until, self.next()).await {
                next?;
            }
        }
        if self.status.is_none() {
            return Err(BrowserError::OutOfTime(self.limits.settle.as_secs()));
        }
        Ok(())
    }

    /// The page's address and HTML, read where its scripts cannot change how.
    async fn html(&mut self, session: Option<&str>) -> Result<(String, String), BrowserError> {
        let frame = json!({ "frameId": self.target });
        let world = self
            .call(session, "Page.createIsolatedWorld", frame)
            .await?;
        let script = format!(
            "(() => {{ const page = document.documentElement; \
             const html = page ? page.outerHTML : ''; \
             return [location.href, html.slice(0, {MAX_RENDERED_CHARS}).toWellFormed()]; }})()"
        );
        let params = json!({
            "expression": script,
            "contextId": world["executionContextId"],
            "returnByValue": true,
        });
        let read = self.call(session, "Runtime.evaluate", params).await?;
        let read = &read["result"]["value"];
        let html = text_of(&read[1])?;
        let html = truncate_bytes_no_ellipsis(&html, MAX_RESPONSE_BODY_BYTES);
        Ok((text_of(&read[0])?, html))
    }

    /// Send a command and handle what happens until its answer is there.
    async fn call(
        &mut self,
        session: Option<&str>,
        method: &str,
        params: Value,
    ) -> Result<Value, BrowserError> {
        let id = self.link.send(session, method, params);
        loop {
            let Some(mut message) = self.next().await? else {
                continue;
            };
            if message["id"] == json!(id) {
                if let Some(error) = message.get("error") {
                    tracing::debug!(method, error = %error, "the browser refused a command");
                    return Err(BrowserError::Broken);
                }
                return Ok(message["result"].take());
            }
        }
    }

    /// Handle the next thing that happens.
    ///
    /// # Returns
    /// The message when it is the answer to a command.
    async fn next(&mut self) -> Result<Option<Value>, BrowserError> {
        tokio::select! {
            Some(answered) = self.answers.join_next(), if !self.answers.is_empty() => {
                // A task that panicked leaves its request held.
                if let Ok(answered) = answered {
                    self.answer(answered)?;
                }
                Ok(None)
            }
            message = self.link.receiver.recv() => {
                let message = message.ok_or(BrowserError::Broken)?;
                if let Some(id) = message.get("id") {
                    let given = id.as_u64().and_then(|id| self.given.remove(&id));
                    let Some(held) = given else {
                        return Ok(Some(message));
                    };
                    self.on_given(&held, &message)?;
                    return Ok(None);
                }
                self.on_event(&message)?;
                Ok(None)
            }
        }
    }

    fn on_event(&mut self, message: &Value) -> Result<(), BrowserError> {
        let params = &message["params"];
        let session = message["sessionId"].as_str();
        let is_ours = session.is_some() && session == self.session.as_deref();
        match message["method"].as_str().unwrap_or_default() {
            "Target.attachedToTarget" => self.on_attached(session, params),
            "Fetch.requestPaused" => {
                if let Some(session) = session {
                    return self.on_request(session, params);
                }
            }
            "Page.loadEventFired" if is_ours => {
                self.loaded = true;
                self.active = Instant::now();
            }
            "Page.frameNavigated" if is_ours && params["frame"]["parentId"].is_null() => {
                let url = params["frame"]["url"].as_str().unwrap_or_default();
                // The empty page that every page starts from is none of its own.
                if !is_web(url) && url != "about:blank" {
                    return Err(BrowserError::NoPage(LEFT_THE_WEB));
                }
            }
            "Page.javascriptDialogOpening" => {
                let no = json!({ "accept": false });
                self.link.send(session, "Page.handleJavaScriptDialog", no);
            }
            "Inspector.targetCrashed" if is_ours => return Err(BrowserError::Broken),
            _ => {}
        }
        Ok(())
    }

    /// A page, frame or worker exists and is stopped. Frames and workers of the
    /// page go on, held like the page; whatever else there is goes away.
    ///
    /// # Arguments
    /// * `parent` - the session of the page, frame or worker that it is in.
    fn on_attached(&mut self, parent: Option<&str>, params: &Value) {
        let info = &params["targetInfo"];
        let (Some(session), Some(target)) =
            (params["sessionId"].as_str(), info["targetId"].as_str())
        else {
            return;
        };
        let is_ours = match parent {
            Some(parent) => self.sessions.contains(parent),
            // The browser itself reports a shared worker.
            None => {
                self.context.is_some()
                    && info["browserContextId"].as_str() == self.context.as_deref()
            }
        };
        match info["type"].as_str().unwrap_or_default() {
            "page" if self.target.is_none() => {
                self.reported
                    .push((target.to_string(), session.to_string()));
            }
            "iframe" | "worker" | "shared_worker" if is_ours => {
                self.sessions.insert(session.to_string());
                let session = Some(session);
                // Not every worker knows these commands: the requests of some are
                // held by their page. One that nobody holds ends in the sink.
                self.link.send(session, "Fetch.enable", hold_params());
                let nested = attach_params();
                self.link.send(session, "Target.setAutoAttach", nested);
                let identity = identity();
                self.link
                    .send(session, "Emulation.setUserAgentOverride", identity);
                let go = "Runtime.runIfWaitingForDebugger";
                self.link.send(session, go, json!({}));
            }
            // A window that the page opened, a service worker, a page loaded ahead,
            // or something of the page before.
            _ => self.close(target),
        }
    }

    fn close(&mut self, target: &str) {
        let params = json!({ "targetId": target });
        self.link.send(None, "Target.closeTarget", params);
    }

    /// The browser holds a request: block it, or start to make it in its place.
    fn on_request(&mut self, session: &str, params: &Value) -> Result<(), BrowserError> {
        let Some(id) = params["requestId"].as_str() else {
            return Ok(());
        };
        let kind = params["resourceType"].as_str().unwrap_or_default();
        let is_page = kind == "Document"
            && self.session.as_deref() == Some(session)
            && params["frameId"].as_str() == self.target.as_deref();
        let held = Held {
            session: session.to_string(),
            id: id.to_string(),
            is_page,
            navigation: self.navigations + 1,
        };
        if !self.sessions.contains(session) {
            self.block(&held);
            return Ok(());
        }
        self.active = Instant::now();
        self.requests += 1;
        let request = Request::read(kind, &params["request"]);
        let request = request.filter(|request| {
            self.requests <= self.limits.requests && self.may_ask(&request.url, is_page)
        });
        let Some(request) = request else {
            self.block(&held);
            return if is_page {
                Err(BrowserError::NoPage("the page cannot be requested"))
            } else {
                Ok(())
            };
        };
        let hop = self.navigations;
        if is_page {
            if hop > MAX_NAVIGATIONS {
                self.block(&held);
                return Err(BrowserError::NoPage("the page leads on to too many others"));
            }
            self.navigations += 1;
            self.loaded = false;
            self.status_before = self.status.take().or(self.status_before);
        }
        let visit = self.visit.clone();
        let connections = self.connections.clone();
        let bytes_read = self.bytes_read.clone();
        let bytes_limit = self.limits.bytes;
        self.answers.spawn(async move {
            let answer = async {
                // Before the rules, which can take requests too. A page that waits
                // for its site's turn keeps its place, and nothing that ends such a
                // wait needs one. The semaphore is never closed.
                let _place = connections.acquire().await;
                match (is_page, hop) {
                    // The page has had its turn.
                    (true, 0) => visit.check(&request.url).await?,
                    (true, _) => visit.admit_again(&request.url, true).await?,
                    (false, _) if visit.allows(&request.url).await => {}
                    (false, _) => return Err(BrowserError::NoPage("not allowed")),
                }
                request.send(&bytes_read, bytes_limit).await
            };
            let answer = answer.await;
            Answered { held, answer }
        });
        Ok(())
    }

    /// Whether the page may ask the site of `url`: one that it asked before, or one
    /// more. A page itself always may, as [`MAX_NAVIGATIONS`] limits those.
    fn may_ask(&mut self, url: &str, is_page: bool) -> bool {
        let Ok(url) = url::Url::parse(url) else {
            return false;
        };
        let site = url.origin().ascii_serialization();
        if !is_page && self.sites.len() >= self.limits.sites && !self.sites.contains(&site) {
            return false;
        }
        self.sites.insert(site);
        true
    }

    /// Give the browser the answer to a request.
    fn answer(&mut self, answered: Answered) -> Result<(), BrowserError> {
        let Answered { held, answer } = answered;
        self.active = Instant::now();
        let answer = match answer {
            Ok(answer) => answer,
            Err(error) => {
                self.block(&held);
                return if held.is_page { Err(error) } else { Ok(()) };
            }
        };
        if held.is_page && !(300..400).contains(&answer.status) {
            if answer.status >= 400 {
                self.block(&held);
                return Err(BrowserError::Status(answer.status));
            }
            let kind = answer.headers.iter().find(|(n, _)| n == "content-type");
            if !kind.is_some_and(|(_, kind)| is_html(kind)) {
                self.block(&held);
                return self.stay("the page leads to a file");
            }
            self.status = Some(answer.status);
        }
        let phrase = StatusCode::from_u16(answer.status).ok();
        let phrase = phrase.and_then(|status| status.canonical_reason());
        let headers = answer.headers.iter();
        let headers = headers.map(|(name, value)| json!({ "name": name, "value": value }));
        let params = json!({
            "requestId": held.id,
            "responseCode": answer.status,
            // The browser takes a status without a name of its own only with one.
            "responsePhrase": phrase.unwrap_or("Unknown"),
            "responseHeaders": headers.collect::<Vec<_>>(),
            "body": BASE64.encode(&answer.body),
        });
        let session = Some(held.session.as_str());
        let id = self.link.send(session, "Fetch.fulfillRequest", params);
        self.given.insert(id, held);
        Ok(())
    }

    /// The browser took an answer, or refused it. A refused one would leave its
    /// request held for ever, and the page would look finished.
    fn on_given(&mut self, held: &Held, reply: &Value) -> Result<(), BrowserError> {
        let Some(error) = reply.get("error") else {
            return Ok(());
        };
        tracing::debug!(error = %error, "the browser refused an answer");
        self.active = Instant::now();
        self.block(held);
        // A page that another one has replaced since has no request any more.
        if held.is_page && held.navigation == self.navigations {
            return self.stay("the browser did not take the page");
        }
        Ok(())
    }

    /// The page that was asked for does not come. The open one stays, if there is
    /// one, as when its script starts a download.
    fn stay(&mut self, why: &'static str) -> Result<(), BrowserError> {
        self.status = self.status_before;
        self.loaded = self.status.is_some();
        match self.status {
            Some(_) => Ok(()),
            None => Err(BrowserError::NoPage(why)),
        }
    }

    fn block(&mut self, held: &Held) {
        let params = json!({ "requestId": held.id, "errorReason": "BlockedByClient" });
        let session = Some(held.session.as_str());
        self.link.send(session, "Fetch.failRequest", params);
    }
}

const LEFT_THE_WEB: &str = "the page left the web";

fn is_web(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

fn text_of(value: &Value) -> Result<String, BrowserError> {
    let text = value.as_str().ok_or(BrowserError::Broken)?;
    Ok(text.to_string())
}

/// Hold every request before it is sent.
fn hold_params() -> Value {
    json!({ "patterns": [{ "urlPattern": "*", "requestStage": "Request" }] })
}

/// What scripts are told about the browser: the same as the sites.
fn identity() -> Value {
    let brands = json!([{ "brand": "codemason", "version": env!("CARGO_PKG_VERSION") }]);
    json!({
        "userAgent": USER_AGENT,
        "userAgentMetadata": {
            "brands": brands,
            "fullVersionList": brands,
            "platform": "",
            "platformVersion": "",
            "architecture": "",
            "model": "",
            "mobile": false,
        },
    })
}

/// The kinds of requests that are made: those that a page's text can come from.
/// Images, media, fonts, pings, reports, event streams, and kinds that are not
/// known here are not. A worker's script is an `Other`.
const KINDS_SENT: &[&str] = &[
    "Document",
    "Stylesheet",
    "Script",
    "XHR",
    "Fetch",
    "Preflight",
    "Other",
];

/// Headers of a request that this program's own client sets or leaves out.
const HEADERS_NOT_SENT: &[&str] = &[
    "accept-encoding",
    "connection",
    "content-length",
    "host",
    "keep-alive",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "user-agent",
];

/// Headers of an answer that are not true for the unpacked body, or that ask the
/// browser for requests of its own.
const HEADERS_NOT_PASSED: &[&str] = &[
    "alt-svc",
    "connection",
    "content-encoding",
    "content-length",
    "keep-alive",
    "nel",
    "report-to",
    "reporting-endpoints",
    "transfer-encoding",
];

impl Request {
    /// The request that the browser holds, or `None` for one that is not made.
    ///
    /// # Arguments
    /// * `kind` - the protocol's `resourceType`.
    /// * `held` - the protocol's `request`.
    fn read(kind: &str, held: &Value) -> Option<Self> {
        if !KINDS_SENT.contains(&kind) {
            return None;
        }
        let url = held["url"].as_str()?;
        if !is_web(url) {
            return None;
        }
        let method = match held["method"].as_str()? {
            "GET" => Method::GET,
            "HEAD" => Method::HEAD,
            "OPTIONS" => Method::OPTIONS,
            "POST" => Method::POST,
            _ => return None,
        };
        let mut headers = HeaderMap::new();
        for (name, value) in held["headers"].as_object()? {
            let name = name.to_ascii_lowercase();
            let value = value.as_str()?;
            // The icon of a site is an `Other`.
            if name == "accept" && kind == "Other" && value.starts_with("image/") {
                return None;
            }
            // Never ends. The protocol does not always give it a kind of its own.
            if name == "accept" && value.starts_with("text/event-stream") {
                return None;
            }
            // A page that the browser would like to have ahead of time.
            if name == "sec-purpose" || name == "purpose" {
                return None;
            }
            // Client hints name the browser, which is not what reads the page.
            if HEADERS_NOT_SENT.contains(&name.as_str()) || name.starts_with("sec-ch-") {
                continue;
            }
            let name = HeaderName::from_bytes(name.as_bytes()).ok()?;
            headers.insert(name, HeaderValue::from_str(value).ok()?);
        }
        let mut body = Vec::new();
        for part in held["postDataEntries"].as_array().into_iter().flatten() {
            let part = part["bytes"].as_str()?;
            if body.len() + part.len() / 4 * 3 > MAX_SENT_BYTES {
                return None;
            }
            body.extend(BASE64.decode(part).ok()?);
        }
        // A body that the browser does not show cannot be sent for it.
        if body.is_empty() && held["hasPostData"].as_bool() == Some(true) {
            return None;
        }
        Some(Self {
            method,
            url: url.to_string(),
            headers,
            body,
        })
    }

    /// Make the request. Redirects are left to the browser, which asks again for
    /// each. The caller has checked the address as it is written; the client
    /// connects only to a resolved address that passes the same checks.
    async fn send(self, bytes_read: &AtomicUsize, limit: usize) -> Result<Answer, BrowserError> {
        const FAILED: BrowserError = BrowserError::NoPage("the page could not be requested");
        let client = super::http::shared_unredirected_client().map_err(|_| FAILED)?;
        let mut request = client.request(self.method, &self.url).headers(self.headers);
        if !self.body.is_empty() {
            request = request.body(self.body);
        }
        let mut response = request.send().await.map_err(|_| FAILED)?;
        let status = response.status().as_u16();
        let headers = response.headers().iter();
        let headers = headers.filter(|(name, _)| !HEADERS_NOT_PASSED.contains(&name.as_str()));
        let headers = headers.map(|(name, value)| {
            let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
            (name.as_str().to_string(), value)
        });
        let headers = headers.collect();
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| FAILED)? {
            let before = bytes_read.fetch_add(chunk.len(), Ordering::Relaxed);
            if before + chunk.len() > limit {
                return Err(BrowserError::NoPage("the page is too large"));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Answer {
            status,
            headers,
            body,
        })
    }
}
