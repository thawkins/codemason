//! The daily download of the list prices from <https://models.dev>.
//!
//! [`start`] runs in the background for as long as the app or the server does.
//! Nothing waits for it: when the source is missing, slow or broken, the prices
//! in use stay, one line goes to the log and the next attempt comes an hour
//! later, or a day later after three failures in a row. The user's switch is
//! `codemason_config::price_refresh`; switching it on starts an attempt at once.
//!
//! The end of the process does not wait either. The end of a tokio runtime waits
//! for its blocking threads, so what can block (looking up a name, reading,
//! parsing and writing the catalog) runs on threads of its own ([`on_thread`]).
//!
//! The request says nothing about the user, the project or the models in use.
//!
//! Dependencies: `reqwest`, `chrono`, `codemason_surface` (the redirect policy),
//! `codemason_types::guard` (the atomic write).

use std::io;
use std::net::{SocketAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use chrono::{DateTime, Utc};
use codemason_config::price_refresh;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{ETAG, HeaderValue, IF_NONE_MATCH};
use reqwest::{StatusCode, redirect};
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;

use super::catalog::{Catalog, CatalogError, current_catalog, install_catalog};

const HOUR: Duration = Duration::from_hours(1);
const DAY: Duration = Duration::from_hours(24);

/// The most redirects that are followed.
const MAX_REDIRECTS: usize = 5;

/// Whether the last attempt of this process failed.
static LAST_FAILED: AtomicBool = AtomicBool::new(false);

/// Changes each time the refresh is switched on.
static SWITCHED_ON: LazyLock<watch::Sender<()>> = LazyLock::new(|| watch::channel(()).0);

/// Where the prices are downloaded from, and the limits of a download.
#[derive(Debug, Clone)]
pub struct RefreshSource {
    /// The address of the models.dev document.
    pub url: String,
    /// The longest time to connect, looking up the name included.
    pub connect: Duration,
    /// The longest time for the whole download.
    pub total: Duration,
    /// The largest document that is read, in bytes.
    pub max_bytes: usize,
    /// Looks up the name of a host, and may block. A test gives one that hangs.
    #[doc(hidden)]
    pub lookup: fn(&str) -> io::Result<Vec<SocketAddr>>,
}

impl Default for RefreshSource {
    fn default() -> Self {
        Self {
            url: "https://models.dev/api.json".to_string(),
            connect: Duration::from_secs(5),
            total: Duration::from_secs(60),
            max_bytes: 32 * 1024 * 1024,
            // The port is replaced by that of the address.
            lookup: |host| Ok((host, 0).to_socket_addrs()?.collect()),
        }
    }
}

/// What a refresh did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshOutcome {
    /// New prices are in use.
    Updated,
    /// The prices in use are still those of the source.
    Unchanged,
}

/// Why a refresh failed. No message quotes the document.
#[derive(Debug, thiserror::Error)]
pub enum RefreshError {
    /// The user switched the refresh off, before or during the download.
    #[error("the price refresh is switched off")]
    SwitchedOff,
    /// No answer, or none in time.
    #[error("the download failed")]
    Http(#[from] reqwest::Error),
    /// The server did not send the document.
    #[error("the server answered with status {0}")]
    Status(StatusCode),
    /// The document is larger than [`RefreshSource::max_bytes`].
    #[error("the document is larger than {0} bytes")]
    TooLarge(usize),
    /// The document is not the JSON that was expected.
    #[error("the document is not valid (line {line}, column {column})")]
    Invalid {
        /// The line of the first error.
        line: usize,
        /// The column of the first error.
        column: usize,
    },
    /// The document has no usable price.
    #[error(transparent)]
    Catalog(CatalogError),
    /// The new prices are in use, but not saved for the next start.
    #[error("the price catalog could not be saved")]
    Save(#[source] io::Error),
    /// A thread could not be started, or ended early.
    #[error("a thread of the price refresh failed")]
    Thread,
}

impl From<CatalogError> for RefreshError {
    fn from(error: CatalogError) -> Self {
        match error {
            // Its own message can quote the document.
            CatalogError::Json(json) => Self::Invalid {
                line: json.line(),
                column: json.column(),
            },
            other => Self::Catalog(other),
        }
    }
}

/// What the source answered.
enum Answer {
    /// The document with the `ETag` that was sent is still the current one.
    Same,
    New {
        body: Vec<u8>,
        etag: Option<String>,
    },
}

/// Downloads the prices once, saves them in `file` and puts them to use.
///
/// # Errors
///
/// Returns an error when the switch is off, or when there are no new prices for
/// any reason. The file and the catalog in use are then as before. Only after
/// [`RefreshError::Save`] the new prices are in use all the same.
pub async fn refresh_once(
    source: &RefreshSource,
    file: &Path,
) -> Result<RefreshOutcome, RefreshError> {
    if !price_refresh::is_enabled() {
        return Err(RefreshError::SwitchedOff);
    }
    let used = on_thread(current_catalog).await?;
    let answer = download(source, used.etag()).await?;
    let file = file.to_path_buf();
    on_thread(move || {
        let (catalog, outcome) = match answer {
            Answer::Same => (used.confirmed(Utc::now()), RefreshOutcome::Unchanged),
            Answer::New { body, etag } => (
                Catalog::from_models_dev(&body, Utc::now(), etag)?,
                RefreshOutcome::Updated,
            ),
        };
        let json = catalog.to_file()?;
        if !price_refresh::is_enabled() {
            return Err(RefreshError::SwitchedOff);
        }
        // The process may end in the middle: the file is replaced in one step.
        let saved = codemason_types::guard::write_atomic(&file, &json);
        install_catalog(catalog);
        saved.map_err(RefreshError::Save)?;
        Ok(outcome)
    })
    .await?
}

/// Runs `work` on a thread of its own, which the end of the process or of the
/// runtime does not wait for, unlike one of `spawn_blocking`.
async fn on_thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, RefreshError> {
    let (sender, result) = oneshot::channel();
    std::thread::Builder::new()
        .name("price-refresh".to_string())
        .spawn(move || {
            let _ = sender.send(work()); // INTENTIONAL: the refresh may be aborted
        })
        .map_err(|_| RefreshError::Thread)?;
    result.await.map_err(|_| RefreshError::Thread)
}

/// Looks up names with [`RefreshSource::lookup`], off the runtime's threads.
pub(super) struct Lookup(pub(super) fn(&str) -> io::Result<Vec<SocketAddr>>);

impl Resolve for Lookup {
    fn resolve(&self, name: Name) -> Resolving {
        let lookup = self.0;
        Box::pin(async move {
            let addresses = on_thread(move || lookup(name.as_str())).await??;
            Ok(Box::new(addresses.into_iter()) as Addrs)
        })
    }
}

/// Asks `source` for its document, unless it is still the one with `etag`.
async fn download(source: &RefreshSource, etag: Option<&str>) -> Result<Answer, RefreshError> {
    let redirects = if source.url.starts_with("https:") {
        codemason_surface::net::https_only_redirects()
    } else {
        redirect::Policy::limited(MAX_REDIRECTS)
    };
    let client = reqwest::Client::builder()
        .connect_timeout(source.connect)
        .timeout(source.total)
        .redirect(redirects)
        .dns_resolver(Arc::new(Lookup(source.lookup)))
        .user_agent("codemason")
        .build()?;
    let mut request = client.get(&source.url);
    // One that is damaged in the file is not sent, and the download replaces it.
    let etag = etag.and_then(|etag| HeaderValue::from_str(etag).ok()); // no-error-ok: see above
    let conditional = etag.is_some();
    if let Some(etag) = etag {
        request = request.header(IF_NONE_MATCH, etag);
    }
    let mut response = request.send().await?;
    match response.status() {
        StatusCode::OK => {}
        StatusCode::NOT_MODIFIED if conditional => return Ok(Answer::Same),
        status => return Err(RefreshError::Status(status)),
    }
    let too_large = || RefreshError::TooLarge(source.max_bytes);
    let announced = response.content_length().unwrap_or(0);
    if usize::try_from(announced).map_or(true, |length| length > source.max_bytes) {
        return Err(too_large());
    }
    let etag = response.headers().get(ETAG);
    let etag = etag.and_then(|etag| Some(etag.to_str().ok()?.to_string())); // no-error-ok: optional
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > source.max_bytes {
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Answer::New { body, etag })
}

/// How long to wait for the next attempt: a day from the last success, or, after
/// `failures` in a row, an hour or a day from the last of them.
///
/// `since_success` is `None` when no success is on record, and also when it lies
/// in the future, because the clock went back.
#[must_use]
pub fn next_delay(since_success: Option<Duration>, failures: u32) -> Duration {
    match failures {
        0 => since_success.map_or(Duration::ZERO, |since| DAY.saturating_sub(since)),
        1 | 2 => HOUR,
        _ => DAY,
    }
}

/// Whether the last attempt of this process to refresh the prices failed. Prices
/// that are in use but could not be saved are no failure here.
#[must_use]
pub fn last_refresh_failed() -> bool {
    LAST_FAILED.load(Ordering::Relaxed)
}

/// Starts the daily refresh of the catalog in `file`, and returns at once. Abort
/// the task to end it.
///
/// Must be called inside a tokio runtime.
pub fn start(source: RefreshSource, file: PathBuf) -> JoinHandle<()> {
    tokio::spawn(Attempts::default().run(source, file))
}

/// The failures since the last success. Public for the tests only, which pass a
/// time of their own as `now`.
#[doc(hidden)]
#[derive(Debug, Default)]
pub struct Attempts {
    failures: u32,
    /// When the last of them was.
    failed_at: DateTime<Utc>,
}

impl Attempts {
    /// Refreshes the catalog in `file` whenever it is due, and never ends.
    pub async fn run(mut self, source: RefreshSource, file: PathBuf) {
        // Before the switch is read for the first time, so no change is missed.
        let mut switched_on = SWITCHED_ON.subscribe();
        price_refresh::on_switched_on(|| {
            SWITCHED_ON.send_replace(());
        });
        loop {
            let wait = if price_refresh::is_enabled() {
                self.refresh_if_due(&source, &file, Utc::now()).await
            } else {
                HOUR
            };
            tokio::select! {
                // Not the whole wait at once: the timer stands still while a
                // laptop sleeps.
                () = tokio::time::sleep(wait.min(HOUR)) => {}
                // Who switches it on wants prices now, whatever failed before.
                _ = switched_on.changed() => self.failures = 0,
            }
        }
    }

    /// Refreshes the catalog in `file` if that is due at `now`, and returns how
    /// long to wait for the next attempt.
    pub async fn refresh_if_due(
        &mut self,
        source: &RefreshSource,
        file: &Path,
        now: DateTime<Utc>,
    ) -> Duration {
        let path = file.to_path_buf();
        let last_success = match on_thread(move || use_saved(&path)).await {
            Ok(Some(saved)) => {
                if saved.is_new {
                    self.succeeded();
                }
                Some(saved.fetched_at)
            }
            // No file: the prices in the binary are no success of this machine.
            Ok(None) | Err(_) => None,
        };
        let wait = self.wait(last_success, now);
        if !wait.is_zero() {
            return wait;
        }
        match refresh_once(source, file).await {
            Ok(outcome) => {
                tracing::debug!(?outcome, "Refreshed the list prices");
                self.succeeded();
                DAY
            }
            Err(RefreshError::SwitchedOff) => HOUR,
            Err(error) => {
                self.failures = self.failures.saturating_add(1);
                self.failed_at = now;
                let not_saved = matches!(error, RefreshError::Save(_));
                LAST_FAILED.store(!not_saved, Ordering::Relaxed);
                let message = if not_saved {
                    "The new list prices are in use, but could not be saved"
                } else {
                    "The list prices could not be refreshed; the last ones stay in use"
                };
                tracing::warn!(
                    error = format!("{:#}", anyhow::Error::from(error)),
                    failures = self.failures,
                    "{message}"
                );
                next_delay(None, self.failures)
            }
        }
    }

    fn succeeded(&mut self) {
        self.failures = 0;
        LAST_FAILED.store(false, Ordering::Relaxed);
    }

    /// What is left of [`next_delay`] at `now`. It is due when the last event lies
    /// in the future, because the clock went back.
    fn wait(&self, last_success: Option<DateTime<Utc>>, now: DateTime<Utc>) -> Duration {
        let since = |at: DateTime<Utc>| (now - at).to_std().ok(); // no-error-ok: see above
        if self.failures == 0 {
            return next_delay(last_success.and_then(since), 0);
        }
        let delay = next_delay(None, self.failures);
        since(self.failed_at).map_or(Duration::ZERO, |passed| delay.saturating_sub(passed))
    }
}

/// The catalog on disk.
struct Saved {
    fetched_at: DateTime<Utc>,
    /// It is newer than the one that was in use: another process wrote it.
    is_new: bool,
}

/// Reads the catalog in `file`, and puts it to use if it is newer than the one in
/// use. `None`: there is no usable file.
fn use_saved(file: &Path) -> Option<Saved> {
    // First, because it logs a warning when the file is broken.
    let used = current_catalog();
    let json = std::fs::read(file).ok()?; // no-error-ok: then a download is due
    let saved = Catalog::from_file(&json).ok()?; // no-error-ok: then a download is due
    let fetched_at = saved.fetched_at();
    let is_new = fetched_at > used.fetched_at();
    if is_new {
        install_catalog(saved);
    }
    Some(Saved { fetched_at, is_new })
}
