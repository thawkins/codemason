//! Process-wide shared `reqwest::Client` for VCS API calls (PERF-058).
//!
//! Every GitHub/GitLab tool used to construct a fresh `reqwest::Client` per
//! call, which builds a new TLS configuration and connection pool each time.
//! One cached client is cloned (an `Arc` bump) into each client struct so the
//! TLS pool and keep-alive connections are reused across calls.

use std::sync::OnceLock;
use std::time::Duration;

use anyhow::Context as _;
use reqwest::Client;

/// Connect timeout in seconds.
const CONNECT_TIMEOUT_SECS: u64 = 30;

/// Request timeout in seconds.
const REQUEST_TIMEOUT_SECS: u64 = 120;

/// Maximum idle connections retained per host.
const MAX_IDLE_PER_HOST: usize = 8;

/// Maximum redirect hops the shared client follows before failing the request.
const MAX_REDIRECTS: usize = 5;

/// Maximum hops a caller-driven download follows.
pub const MAX_DOWNLOAD_REDIRECTS: usize = 5;

/// Return a clone of the process-wide shared HTTP client.
///
/// The client is built once on first use (connection-pool limits, connect and
/// request timeouts, TCP keep-alive) and reused for every subsequent call.
#[must_use]
pub fn shared_client() -> Client {
    static CACHED: OnceLock<Client> = OnceLock::new();
    CACHED
        .get_or_init(|| {
            Client::builder()
                .pool_max_idle_per_host(MAX_IDLE_PER_HOST)
                .pool_idle_timeout(Duration::from_secs(90))
                .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
                .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
                .tcp_keepalive(Duration::from_mins(1))
                // A forge token travels in `Authorization` or in the custom
                // `PRIVATE-TOKEN` header. reqwest drops `Authorization` on a
                // cross-host redirect but knows nothing about a custom header, so
                // following a redirect to another host would hand a GitLab PAT to
                // that host. Only same-origin hops are followed, measured against
                // the URL the chain started from.
                .redirect(reqwest::redirect::Policy::custom(|attempt| {
                    if attempt.previous().len() >= MAX_REDIRECTS {
                        return attempt.error("too many redirects");
                    }
                    let same = attempt
                        .previous()
                        .first()
                        .is_some_and(|first| same_origin_url(first, attempt.url()));
                    if same {
                        attempt.follow()
                    } else {
                        attempt
                            .error("refusing a cross-origin redirect that would carry credentials")
                    }
                }))
                .build()
                .unwrap_or_else(|e| {
                    tracing::warn!(
                        error = %e,
                        "Failed to build shared VCS HTTP client, using defaults"
                    );
                    Client::new()
                })
        })
        .clone()
}

/// Whether `url` has the same origin (scheme, host, port) as `base`.
///
/// The one origin rule for the forge clients and the redirect policy above: a
/// token may be attached to a URL only when it stays on the configured
/// instance, and a redirect may be followed only when it does too. Host
/// comparison is case-insensitive because DNS hostnames are; an unparseable URL
/// on either side compares as not-same-origin, so the token is withheld rather
/// than leaked (SEC-codemason-tools-vcs-005, SECTASKS T-034).
#[must_use]
pub fn same_origin(url: &str, base: &str) -> bool {
    match (reqwest::Url::parse(url), reqwest::Url::parse(base)) {
        (Ok(candidate), Ok(base)) => same_origin_url(&candidate, &base),
        _ => false,
    }
}

/// [`same_origin`] on two parsed URLs.
fn same_origin_url(candidate: &reqwest::Url, base: &reqwest::Url) -> bool {
    candidate.scheme() == base.scheme()
        && candidate.port_or_known_default() == base.port_or_known_default()
        && match (candidate.host_str(), base.host_str()) {
            (Some(candidate_host), Some(base_host)) => {
                candidate_host.eq_ignore_ascii_case(base_host)
            }
            _ => false,
        }
}

/// A client that follows no redirect, so the caller decides each hop.
///
/// A log download needs that decision: GitHub answers an Actions log download
/// with a 302 to a signed URL on object storage, which is another origin by
/// definition and needs no credential, because the signature is in the URL.
/// [`shared_client`] refuses that hop outright - a custom credential header
/// cannot be dropped the way reqwest drops `Authorization` - so a caller that
/// must follow one walks the hops itself, attaching the token only while it
/// stays on the configured origin.
#[must_use]
pub fn manual_redirect_client() -> Client {
    static CACHED: OnceLock<Client> = OnceLock::new();
    CACHED
        .get_or_init(|| {
            Client::builder()
                .pool_max_idle_per_host(MAX_IDLE_PER_HOST)
                .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
                .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_else(|e| {
                    tracing::warn!(
                        error = %e,
                        "Failed to build the manual-redirect VCS HTTP client, using defaults"
                    );
                    Client::new()
                })
        })
        .clone()
}

/// Resolve a redirect `Location` against the URL that answered it.
///
/// Only an `http`/`https` target is returned, so a `file:` or custom-scheme
/// `Location` is refused rather than fetched.
///
/// # Errors
///
/// Returns an error when `location` cannot be resolved or is not `http`/`https`.
pub fn redirect_target(base: &reqwest::Url, location: &str) -> anyhow::Result<reqwest::Url> {
    let target = base
        .join(location)
        .context("a redirect Location cannot be resolved")?;
    if !matches!(target.scheme(), "http" | "https") {
        anyhow::bail!("refusing a redirect to a non-HTTP URL: {target}");
    }
    Ok(target)
}

/// Reads `resp`'s body, keeping only its last `limit` bytes. The body is
/// streamed and the buffer never holds much more than `limit` bytes, so a
/// huge response (a CI log) costs bandwidth but not memory.
///
/// # Errors
///
/// Returns an error when a body chunk cannot be read.
pub async fn read_tail(resp: reqwest::Response, limit: usize) -> reqwest::Result<Vec<u8>> {
    read_tail_counting_lines(resp, limit)
        .await
        .map(|counted| counted.tail)
}

/// The bounded tail of a streamed body, from [`read_tail_counting_lines`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CountedTail {
    /// The last `limit` bytes of the body.
    pub tail: Vec<u8>,
    /// Lines in the *whole* body, with the same rule as [`str::lines`]: every
    /// `\n` ends a line, plus one more for trailing bytes after the last `\n`.
    /// An empty body has zero lines.
    pub total_lines: u64,
    /// `true` when bytes before `tail` were dropped and the cut fell inside a
    /// line, so the first line of `tail` is only that line's suffix.
    pub starts_mid_line: bool,
}

/// Like [`read_tail`], but also counts the lines of the whole body and says
/// whether the byte cut split a line; see [`CountedTail`].
///
/// # Errors
///
/// Returns an error when a body chunk cannot be read.
pub async fn read_tail_counting_lines(
    resp: reqwest::Response,
    limit: usize,
) -> reqwest::Result<CountedTail> {
    use futures::StreamExt as _;
    let mut stream = resp.bytes_stream();
    let mut tail: Vec<u8> = Vec::new();
    let mut newlines: u64 = 0;
    let mut last_byte: Option<u8> = None;
    // The byte just before the retained tail, once anything was dropped.
    let mut byte_before_tail: Option<u8> = None;
    let mut drop_front = |tail: &mut Vec<u8>, keep: usize| {
        let cut = tail.len() - keep;
        byte_before_tail = Some(tail[cut - 1]);
        tail.drain(..cut);
    };
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        // Chunks are bounded by the HTTP body reader; a plain scan is enough.
        #[allow(clippy::naive_bytecount)]
        let chunk_newlines = chunk.iter().filter(|&&b| b == b'\n').count();
        newlines += chunk_newlines as u64;
        if let Some(&b) = chunk.last() {
            last_byte = Some(b);
        }
        tail.extend_from_slice(&chunk);
        // Trim only once the buffer is twice the limit, so each byte is
        // moved at most a few times.
        if tail.len() > limit.saturating_mul(2) {
            drop_front(&mut tail, limit);
        }
    }
    if tail.len() > limit {
        drop_front(&mut tail, limit);
    }
    let total_lines = match last_byte {
        None => 0,
        Some(b'\n') => newlines,
        Some(_) => newlines + 1,
    };
    Ok(CountedTail {
        tail,
        total_lines,
        starts_mid_line: byte_before_tail.is_some_and(|b| b != b'\n'),
    })
}

/// Maximum bytes of an error response body kept for an error message (TL-11).
pub const ERROR_BODY_MAX_BYTES: usize = 4 * 1024;

/// Reads at most [`ERROR_BODY_MAX_BYTES`] of an error response's body for an
/// error message, stopping the read at the cap so a hostile or broken server
/// cannot force an unbounded buffer (TL-11).
///
/// A read failure yields whatever arrived before it (possibly empty), since
/// the body is only decoration on an error that is already being reported.
/// A truncated body ends with `... [truncated]`.
pub async fn read_error_body(resp: reqwest::Response) -> String {
    use futures::StreamExt as _;
    let mut stream = resp.bytes_stream();
    let mut out: Vec<u8> = Vec::new();
    let mut truncated = false;
    while let Some(Ok(chunk)) = stream.next().await {
        let room = ERROR_BODY_MAX_BYTES - out.len();
        if chunk.len() > room {
            out.extend_from_slice(&chunk[..room]);
            truncated = true;
            break;
        }
        out.extend_from_slice(&chunk);
    }
    let mut text = String::from_utf8_lossy(&out).into_owned();
    if truncated {
        text.push_str("... [truncated]");
    }
    text
}
