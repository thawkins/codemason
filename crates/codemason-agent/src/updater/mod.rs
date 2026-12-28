//! Auto-update support for codemason.
//!
//! Checks GitHub releases API for a newer version and optionally downloads
//! and replaces the running binary.

use std::path::{Path, PathBuf};
use std::sync::RwLock;

use anyhow::{Context, Result, bail};
use serde_json::Value;
use sha2::Digest;

/// The GitHub repo to check for releases.
const GITHUB_REPO: &str = "thawkins/codemason";

/// Current version from Cargo.toml (e.g. "0.1.0-alpha.21").
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Information about a GitHub release.
#[derive(Debug, Clone)]
pub struct ReleaseInfo {
    /// Tag name (e.g. "v0.1.0-alpha.22").
    pub tag_name: String,
    /// Human-readable version without the leading `v`.
    pub version: String,
    /// Release notes body.
    pub body: String,
    /// Download URL for the platform-appropriate binary (if found).
    pub download_url: Option<String>,
    /// SHA-256 of the selected asset, when the release metadata published one
    /// (GitHub release assets expose a `digest` field of the form
    /// `sha256:<hex>`). `None` when the release carries no digest.
    pub sha256: Option<String>,
}

/// Where a test takes the latest release from, and the file it replaces.
static UPDATE_SOURCE: RwLock<Option<(String, PathBuf)>> = RwLock::new(None);

/// Take the latest release from `url` and install it over `binary`, for tests:
/// the running binary of a test must never be replaced by a real release.
#[doc(hidden)]
pub fn set_update_source(url: &str, binary: impl Into<PathBuf>) {
    let mut source = UPDATE_SOURCE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *source = Some((url.to_string(), binary.into()));
}

fn update_source() -> Option<(String, PathBuf)> {
    UPDATE_SOURCE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Check GitHub releases for a version newer than the running binary.
///
/// # Returns
///
/// The newer release, or `None` when the running version is the latest.
///
/// # Errors
///
/// When the latest release cannot be read: nothing is known about it then.
pub async fn check_for_update() -> Result<Option<ReleaseInfo>> {
    let info = fetch_latest_release().await?;
    Ok(is_newer(&info.version, CURRENT_VERSION).then_some(info))
}

async fn fetch_latest_release() -> Result<ReleaseInfo> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .user_agent("codemason-updater/1.0")
        .build()?;

    let url = update_source().map_or_else(
        || format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest"),
        |(url, _)| url,
    );
    let resp = client
        .get(&url)
        .header("Accept", "application/vnd.github.v3+json")
        .send()
        .await
        .context("Failed to reach GitHub API")?;

    if !resp.status().is_success() {
        bail!("GitHub API returned {}", resp.status());
    }

    let json: Value = resp.json().await?;
    release_from_json(&json, std::env::consts::OS, std::env::consts::ARCH)
}

/// Read the release `json` of the GitHub API, with the binary for `os` and
/// `arch` (as [`std::env::consts`] names them).
///
/// # Errors
///
/// When `json` names no version.
pub fn release_from_json(json: &Value, os: &str, arch: &str) -> Result<ReleaseInfo> {
    let tag_name = json["tag_name"].as_str().unwrap_or("").to_string();
    if tag_name.is_empty() {
        bail!("the answer of GitHub names no version");
    }
    let version = tag_name.trim_start_matches('v').to_string();
    let body = json["body"].as_str().unwrap_or("").to_string();

    // Find the appropriate binary asset for the current platform
    let binary = release_asset_name(&tag_name, os, arch);
    let asset = json["assets"].as_array().and_then(|assets| {
        assets
            .iter()
            .find(|a| binary.is_some() && a["name"].as_str() == binary.as_deref())
    });
    let download_url = asset
        .and_then(|a| a["browser_download_url"].as_str())
        .map(std::string::ToString::to_string);
    // GitHub exposes the asset digest as `sha256:<hex>` (SEC-043). Normalise to
    // the bare hex digest; `None` when the release published none.
    let sha256 = asset
        .and_then(|a| a["digest"].as_str())
        .and_then(|d| d.strip_prefix("sha256:"))
        .map(|hex| hex.to_ascii_lowercase());

    Ok(ReleaseInfo {
        tag_name,
        version,
        body,
        download_url,
        sha256,
    })
}

/// Simple semver-ish comparison: is `latest` newer than `current`?
/// Handles alpha/beta suffixes conservatively.
#[must_use]
pub fn is_newer(latest: &str, current: &str) -> bool {
    // Strip leading 'v'
    let latest = latest.trim_start_matches('v');
    let current = current.trim_start_matches('v');
    latest != current && parse_version(latest) > parse_version(current)
}

fn parse_version(v: &str) -> (u64, u64, u64, String) {
    // Split "0.1.0-alpha.21" -> ("0.1.0", "alpha.21")
    let (base, pre) = v.split_once('-').unwrap_or((v, ""));
    let mut parts = base.splitn(3, '.');
    let major = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    (major, minor, patch, pre.to_string())
}

/// The name of the binary of release `tag` for `os` and `arch`, or `None` when
/// no binary is published for them.
///
/// `.github/workflows/release.yml` gives the files these names. The whole name
/// counts, because the names of the packages (`.deb`, `.rpm`) start with it.
#[must_use]
pub fn release_asset_name(tag: &str, os: &str, arch: &str) -> Option<String> {
    let platform = match (os, arch) {
        ("linux", "x86_64") => "linux-x86_64",
        ("macos", "aarch64") => "macos-arm64",
        ("windows", "x86_64") => "windows-x86_64.exe",
        _ => return None,
    };
    Some(format!("codemason-{tag}-{platform}"))
}

/// Download the binary of a release and replace the running one with it.
///
/// # Integrity (SEC-043)
///
/// The downloaded bytes must match a SHA-256 digest before anything is written
/// or replaced: replacing the running binary with an unverified artifact fetched
/// over the network is not permitted. `expected_sha256` is the digest that the
/// release metadata publishes ([`ReleaseInfo::sha256`]) and takes precedence over
/// `CODEMASON_UPDATE_SHA256`; when neither is available the download is refused.
/// The digest may be a bare hex string or carry a `sha256:` prefix, and the
/// comparison is case-insensitive.
///
/// # Errors
///
/// When there is no digest, the download fails or does not match it, or the
/// binary cannot be replaced. The running binary is unchanged then.
pub async fn download_and_replace_verified(
    download_url: &str,
    expected_sha256: Option<&str>,
) -> Result<()> {
    let expected = resolve_expected_sha256(expected_sha256)?;

    let binary = match update_source() {
        Some((_, binary)) => binary,
        None => std::env::current_exe().context("Cannot determine current binary path")?,
    };
    if !binary.is_file() {
        bail!(
            "{} is no longer there; restart codemason and try again",
            binary.display()
        );
    }

    // The binary is several hundred MB, so a slow connection needs long: only a
    // download that has stopped is given up.
    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(30))
        .read_timeout(std::time::Duration::from_mins(1))
        .user_agent("codemason-updater/1.0")
        .build()?;

    let resp = client.get(download_url).send().await?;
    if !resp.status().is_success() {
        bail!("Download failed: HTTP {}", resp.status());
    }

    let bytes = resp.bytes().await?;

    // Verify the artifact before touching the filesystem (SEC-043).
    let actual = hex::encode(sha2::Sha256::digest(&bytes));
    if actual != expected {
        bail!(
            "Downloaded update failed SHA-256 verification (expected {expected}, got {actual}); \
             refusing to replace the binary"
        );
    }
    tracing::info!(
        download_url = %crate::sanitize::redact_secrets(download_url),
        sha256 = %actual,
        "Update artifact verified; replacing binary"
    );

    // Written next to the binary, so that the rename stays on one file system.
    let download = binary.with_extension("tmp_update");
    let replaced = write_executable(&download, &bytes).and_then(|()| replace(&binary, &download));
    if replaced.is_err() {
        let _ = std::fs::remove_file(&download); // INTENTIONAL: it may not have been written
    }
    replaced.context("Failed to replace binary - may need elevated permissions")
}

fn write_executable(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// Put `download` in the place of `binary`.
#[cfg(not(windows))]
fn replace(binary: &Path, download: &Path) -> std::io::Result<()> {
    std::fs::rename(download, binary)
}

/// Put `download` in the place of `binary`. Windows lets nobody overwrite a
/// program that runs, but it can be renamed. The old one stays as `*.old` until
/// the next update, because it cannot be deleted while it runs.
#[cfg(windows)]
fn replace(binary: &Path, download: &Path) -> std::io::Result<()> {
    let old = binary.with_extension("old");
    let _ = std::fs::remove_file(&old); // INTENTIONAL: there may be none
    std::fs::rename(binary, &old)?;
    std::fs::rename(download, binary).inspect_err(|_| {
        let _ = std::fs::rename(&old, binary); // INTENTIONAL: the first error is reported
    })
}

/// Resolve the SHA-256 digest an update download must match.
///
/// Prefers the caller-supplied `expected_sha256` (e.g. the release asset's
/// published `digest`), falling back to the `CODEMASON_UPDATE_SHA256` environment
/// variable. Returns an error - refusing the update - when neither is present
/// or the supplied value is not valid hex (SEC-043). A `sha256:` prefix is
/// stripped and the result lowercased for a case-insensitive comparison.
fn resolve_expected_sha256(expected: Option<&str>) -> Result<String> {
    let raw = expected
        .map(str::to_string)
        .or_else(|| std::env::var("CODEMASON_UPDATE_SHA256").ok())
        .filter(|s| !s.trim().is_empty())
        .context(
            "no expected SHA-256 digest available for the update; refusing to replace the binary \
             (pass one from the release metadata or set CODEMASON_UPDATE_SHA256)",
        )?;

    let digest = raw
        .trim()
        .strip_prefix("sha256:")
        .unwrap_or(raw.trim())
        .to_ascii_lowercase();

    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("expected SHA-256 digest '{digest}' is not a valid 64-character hex digest");
    }
    Ok(digest)
}
