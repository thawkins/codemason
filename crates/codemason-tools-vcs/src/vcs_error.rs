//! Shared VCS HTTP error classification (T-308).
//!
//! The GitHub and GitLab clients both map a non-success HTTP response onto the
//! same four outcome shapes (rate limit, permission denial, authentication
//! failure, other error). The *shape* rule - including GitHub's "403 is a rate
//! limit only when `x-ratelimit-remaining: 0`" carve-out - lives here once; each
//! client supplies its own provider-specific message wording around the
//! classified shape.

/// The shared outcome shape of a non-success VCS API response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VcsStatus {
    /// Too many requests: HTTP 429, or a 403 whose rate-limit quota is exhausted.
    RateLimited,
    /// HTTP 403 without an exhausted rate-limit quota - an ordinary scope denial.
    PermissionDenied,
    /// HTTP 401 - the token is missing, expired, or invalid.
    Unauthorized,
    /// Any other status, including successful ones.
    Other,
}

/// Classify an HTTP status into a shared [`VcsStatus`] shape.
///
/// `rate_remaining` is the parsed `x-ratelimit-remaining` header value, if the
/// provider sends one (GitHub; GitLab sends none). A 403 is treated as a rate
/// limit only when that value is exactly `0`, otherwise it is an ordinary
/// permission denial (ANTIPAT.md I-5).
///
/// # Examples
///
/// ```
/// use codemason_tools_vcs::vcs_error::{VcsStatus, classify_status};
///
/// assert_eq!(classify_status(429, None), VcsStatus::RateLimited);
/// assert_eq!(classify_status(403, None), VcsStatus::PermissionDenied);
/// assert_eq!(classify_status(403, Some(0)), VcsStatus::RateLimited);
/// assert_eq!(classify_status(401, None), VcsStatus::Unauthorized);
/// assert_eq!(classify_status(500, None), VcsStatus::Other);
/// assert_eq!(classify_status(200, None), VcsStatus::Other);
/// ```
#[must_use]
pub const fn classify_status(status: u16, rate_remaining: Option<u32>) -> VcsStatus {
    match status {
        429 => VcsStatus::RateLimited,
        403 => match rate_remaining {
            Some(0) => VcsStatus::RateLimited,
            _ => VcsStatus::PermissionDenied,
        },
        401 => VcsStatus::Unauthorized,
        _ => VcsStatus::Other,
    }
}

/// A rate-limited response, carrying the forge's own back-off instruction as a
/// `Duration` rather than as words in a message.
///
/// The clients return this as the error, so a caller can wait exactly as long
/// as the forge asked instead of retrying into the same refusal. `Display`
/// reproduces the message the client used to build with `bail!`, so an error
/// path that only prints it reads the same as before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RateLimited {
    /// The client's own wording, e.g. `GitHub rate limit exceeded. Path: /user`.
    pub message: String,
    /// How long the forge asked the caller to wait, when it said.
    pub retry_after: Option<std::time::Duration>,
}

impl std::fmt::Display for RateLimited {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RateLimited {}

impl RateLimited {
    /// The hint this error carries, or `None` when the forge sent none.
    #[must_use]
    pub fn retry_after(&self) -> Option<std::time::Duration> {
        self.retry_after
    }
}

/// A request the forge understood but refused as unprocessable (HTTP 422).
///
/// A caller that can act on the refusal - a pull request review whose inline
/// comments were rejected is posted again with them in the body (spec
/// `prreview` FR-024) - needs to tell a 422 from any other failure. `VcsStatus`
/// folds it into `Other`, so the client returns this typed error instead, with
/// the same `Display` text the client used before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unprocessable {
    /// The client's own wording, e.g. `GitHub API error 422 Unprocessable ...`.
    pub message: String,
}

impl std::fmt::Display for Unprocessable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Unprocessable {}

/// Whether `err` is a forge's 422 unprocessable answer carried by
/// [`Unprocessable`].
#[must_use]
pub fn is_unprocessable(err: &anyhow::Error) -> bool {
    err.downcast_ref::<Unprocessable>().is_some()
}

/// The forge's own back-off instruction from a rate-limited response's headers.
///
/// Two fields say it, and GitHub sends both:
///
/// - `Retry-After`, the standard one: a number of seconds.
/// - `x-ratelimit-reset`, GitHub's own: a Unix epoch, so it is converted
///   against `now` and a reset already in the past yields no wait.
///
/// A hint of zero or one in the past is a reset that has happened, not an
/// instruction to retry immediately, so it becomes `None` and the caller falls
/// back to its own backoff.
#[must_use]
pub fn retry_after_hint(headers: &reqwest::header::HeaderMap) -> Option<std::time::Duration> {
    if let Some(secs) = headers
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
    {
        return (secs > 0).then(|| std::time::Duration::from_secs(secs));
    }
    let reset = headers
        .get("x-ratelimit-reset")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    let wait = reset.checked_sub(now)?;
    (wait > 0).then(|| std::time::Duration::from_secs(wait))
}
