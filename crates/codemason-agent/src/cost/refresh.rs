//! The daily download of the list prices from <https://models.dev>.
//!
//! [`start`] runs in the background for as long as the app or the server does.
//! Nothing waits for it: when the source is missing, slow or broken, the prices
//! in use stay, one line goes to the log and the next attempt comes an hour
//! later, or a day later after three failures in a row. The user's switch is
//! `codemason_config::price_refresh`.
//!
//! The request says nothing about the user, the project or the models in use.
//!
//! Dependencies: `reqwest`, `chrono`, `codemason_surface` (the redirect policy),
//! `codemason_types::guard` (the atomic write).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::{DateTime, Utc};
use codemason_config::price_refresh;
use reqwest::header::{ETAG, HeaderValue, IF_NONE_MATCH};
use reqwest::{StatusCode, redirect};
use tokio::task::{JoinError, JoinHandle, spawn_blocking};

use super::catalog::{Catalog, CatalogError, current_catalog, install_catalog};

const HOUR: Duration = Duration::from_hours(1);
const DAY: Duration = Duration::from_hours(24);

/// The most redirects that are followed.
const MAX_REDIRECTS: usize = 5;

/// Whether the last attempt of this process failed.
static LAST_FAILED: AtomicBool = AtomicBool::new(false);

/// Where the prices are downloaded from, and the limits of a download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefreshSource {
    /// The address of the models.dev document.
    pub url: String,
    /// The longest time to connect.
    pub connect: Duration,
    /// The longest time for the whole download.
    pub total: Duration,
    /// The largest document that is read, in bytes.
    pub max_bytes: usize,
}

impl Default for RefreshSource {
    fn default() -> Self {
        Self {
            url: "https://models.dev/api.json".to_string(),
            connect: Duration::from_secs(5),
            total: Duration::from_secs(60),
            max_bytes: 32 * 1024 * 1024,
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

/// Why a refresh changed nothing. No message quotes the document.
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
    /// The document has no usable price, or the catalog could not be written.
    #[error(transparent)]
    Catalog(CatalogError),
    /// The catalog file could not be written.
    #[error("the price catalog could not be saved")]
    Save(#[from] std::io::Error),
    /// The thread that reads or writes the catalog ended early.
    #[error("the price catalog could not be processed")]
    Worker(#[from] JoinError),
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
/// any reason. The file and the catalog in use are then as before.
pub async fn refresh_once(
    source: &RefreshSource,
    file: &Path,
) -> Result<RefreshOutcome, RefreshError> {
    if !price_refresh::is_enabled() {
        return Err(RefreshError::SwitchedOff);
    }
    let used = spawn_blocking(current_catalog).await?;
    let answer = download(source, used.etag()).await?;
    let file = file.to_path_buf();
    spawn_blocking(move || {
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
        codemason_types::guard::write_atomic(&file, &json)?;
        install_catalog(catalog);
        Ok(outcome)
    })
    .await?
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

/// Whether the last attempt of this process to refresh the prices failed.
#[must_use]
pub fn last_refresh_failed() -> bool {
    LAST_FAILED.load(Ordering::Relaxed)
}

/// Starts the daily refresh of the catalog in `file`, and returns at once. Abort
/// the task to end it.
///
/// Must be called inside a tokio runtime.
pub fn start(source: RefreshSource, file: PathBuf) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut attempts = Attempts::default();
        loop {
            let wait = if price_refresh::is_enabled() {
                attempts.refresh_if_due(&source, &file).await
            } else {
                HOUR
            };
            // Not the whole wait at once: the switch can change, and the timer
            // stands still while a laptop sleeps.
            tokio::time::sleep(wait.min(HOUR)).await;
        }
    })
}

/// The failures since the last success.
#[derive(Debug, Default)]
struct Attempts {
    failures: u32,
    /// When the last of them was.
    failed_at: DateTime<Utc>,
}

impl Attempts {
    /// Refreshes the catalog in `file` if it is time to, and returns how long to
    /// wait for the next attempt.
    async fn refresh_if_due(&mut self, source: &RefreshSource, file: &Path) -> Duration {
        let path = file.to_path_buf();
        let since_success = match spawn_blocking(move || use_saved(&path)).await {
            Ok(Some(saved)) => {
                if saved.is_new {
                    self.succeeded();
                }
                since(saved.fetched_at)
            }
            // No file: the prices in the binary are no success of this machine.
            Ok(None) | Err(_) => None,
        };
        let wait = self.wait(since_success);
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
                self.failed_at = Utc::now();
                LAST_FAILED.store(true, Ordering::Relaxed);
                tracing::warn!(
                    error = format!("{:#}", anyhow::Error::from(error)),
                    failures = self.failures,
                    "The list prices could not be refreshed; the last ones stay in use"
                );
                next_delay(None, self.failures)
            }
        }
    }

    fn succeeded(&mut self) {
        self.failures = 0;
        LAST_FAILED.store(false, Ordering::Relaxed);
    }

    /// What is left of [`next_delay`].
    fn wait(&self, since_success: Option<Duration>) -> Duration {
        let delay = next_delay(since_success, self.failures);
        if self.failures == 0 {
            return delay;
        }
        since(self.failed_at).map_or(Duration::ZERO, |passed| delay.saturating_sub(passed))
    }
}

/// The time since `at`, or `None` if that is in the future.
fn since(at: DateTime<Utc>) -> Option<Duration> {
    (Utc::now() - at).to_std().ok() // no-error-ok: the documented `None`
}

/// The catalog on disk.
struct Saved {
    fetched_at: DateTime<Utc>,
    /// Another process wrote it since this one last looked.
    is_new: bool,
}

/// Reads the catalog in `file`, and puts it to use if another process of
/// codemason has written it meanwhile. `None`: there is no usable file.
fn use_saved(file: &Path) -> Option<Saved> {
    // First, because it logs a warning when the file is broken.
    let used = current_catalog();
    let json = std::fs::read(file).ok()?; // no-error-ok: then a download is due
    let saved = Catalog::from_file(&json).ok()?; // no-error-ok: then a download is due
    let fetched_at = saved.fetched_at();
    let is_new = fetched_at != used.fetched_at();
    if is_new {
        install_catalog(saved);
    }
    Some(Saved { fetched_at, is_new })
}
