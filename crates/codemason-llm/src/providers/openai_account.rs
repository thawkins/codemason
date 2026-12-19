//! OpenAI Account (ChatGPT) provider implementation (spec `codexauth`).
//!
//! Signs in with an OpenAI account through the device-authorization flow and
//! talks to the ChatGPT Codex inference backend as a streaming Responses API
//! request. The existing `openai` provider, which authenticates with a platform
//! API key, is untouched; a user may hold both (FR-001).
//!
//! This module carries the provider's registration (the id and display name the
//! registry, the provider picker and the wire-profile table share) and the
//! credential document (FR-005, FR-006, FR-007): the JSON shape stored in
//! `provider_auth`, the `expires_at` computation, the `account_id` derived from
//! the `id_token` claim when the token response does not name it, and the
//! resolution precedence - stored document first, then an importable Codex CLI
//! sign-in - with the not-configured error that names `/provider` (FR-014).
//!
//! The device-authorization client (FR-002, FR-003, FR-004, FR-011, FR-020)
//! starts the sign-in, polls until the user approves, and exchanges the
//! authorization code for the credential. The refresh path, Codex Responses
//! client and live model discovery are built on top of these types.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::base_url::resolve_validated_base_url;
use super::openai_responses::{build_responses_request_body, parse_responses_sse_stream};
use super::streaming_caps;
use super::thinking::openai_thinking_levels_for_model;
use super::wire::trace;
use crate::llm::{ChatRequest, LlmClient, StreamEvent};
use crate::provider::http_client::MAX_ERROR_BODY_BYTES;
use crate::{ModelInfo, Provider};
use codemason_config::Cost;
use codemason_types::provider_auth::ProviderAuthSource;
use codemason_types::thinking::ThinkingLevel;

/// The provider id registered for the OpenAI Account (ChatGPT) provider.
pub const OPENAI_ACCOUNT_PROVIDER_ID: &str = "openai_account";

/// The display name shown in the provider picker and the setup dialog.
pub const OPENAI_ACCOUNT_DISPLAY_NAME: &str = "OpenAI Account (ChatGPT)";

/// The refresh margin (FR-009): an access token expiring within this many
/// seconds is refreshed before use.
pub const REFRESH_MARGIN_SECS: i64 = 60;

/// The Codex CLI auth file name, looked up in `$CODEX_HOME` (default
/// `~/.codex`).
pub const CODEX_AUTH_FILE_NAME: &str = "auth.json";

/// The `id_token` claim namespace carrying the ChatGPT account id (FR-006).
pub const OPENAI_AUTH_CLAIM: &str = "https://api.openai.com/auth";

/// The claim inside [`OPENAI_AUTH_CLAIM`] naming the ChatGPT account (FR-006).
pub const OPENAI_ACCOUNT_ID_CLAIM: &str = "chatgpt_account_id";

/// The public OpenAI Codex app client id (FR-002, FR-004).
pub const OPENAI_ACCOUNT_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";

/// OAuth scopes the Codex CLI requests when starting device authorization.
///
/// `offline_access` is what makes the token endpoint issue a refresh token
/// (FR-009/D-5), and `openid` yields the id token carrying the account id
/// claim (FR-006).
pub const OPENAI_ACCOUNT_SCOPE: &str = "openid profile email offline_access";

/// Device-authorization start endpoint (FR-002).
pub const OPENAI_ACCOUNT_DEVICE_USERCODE_URL: &str =
    "https://auth.openai.com/api/accounts/deviceauth/usercode";

/// Device-authorization poll endpoint (FR-003).
pub const OPENAI_ACCOUNT_DEVICE_POLL_URL: &str =
    "https://auth.openai.com/api/accounts/deviceauth/token";

/// OAuth token endpoint for the code exchange and refresh (FR-004, FR-009).
pub const OPENAI_ACCOUNT_OAUTH_TOKEN_URL: &str = "https://auth.openai.com/oauth/token";

/// The page the user opens to approve the device code (FR-002).
pub const OPENAI_ACCOUNT_DEVICE_APPROVAL_URL: &str = "https://auth.openai.com/codex/device";

/// The redirect URI sent with the authorization-code exchange (FR-004).
pub const OPENAI_ACCOUNT_DEVICE_REDIRECT_URI: &str = "https://auth.openai.com/deviceauth/callback";

/// The shortest polling interval the client will use, in seconds (FR-003).
pub const MIN_DEVICE_POLL_INTERVAL_SECS: u64 = 5;

/// How much `slow down` widens the poll interval, in seconds (FR-020).
pub const SLOW_DOWN_BACKOFF_SECS: u64 = 5;

/// Lifetime assumed for a device code when the start response names none.
pub const DEFAULT_DEVICE_CODE_LIFETIME_SECS: u64 = 900;

/// Per-request timeout for the auth endpoints, in seconds.
const AUTH_REQUEST_TIMEOUT_SECS: u64 = 15;

/// Process-wide override for the three auth endpoints, used by tests that
/// exercise the whole flow against a loopback mock server (spec `codexauth`
/// T-013). `None` means the production endpoints.
static AUTH_ENDPOINT_OVERRIDE: OnceLock<RwLock<Option<(String, String, String)>>> = OnceLock::new();

fn auth_endpoint_override_slot() -> &'static RwLock<Option<(String, String, String)>> {
    AUTH_ENDPOINT_OVERRIDE.get_or_init(|| RwLock::new(None))
}

/// Install or clear a process-wide override for the OpenAI auth endpoints.
///
/// Tests use this to point the device-authorization start/poll and OAuth token
/// endpoints at a loopback mock server, so no call reaches OpenAI. Passing
/// `None` restores the production endpoints. The override is process-global and
/// meant for tests only.
///
/// # Arguments
///
/// * `endpoints` - `Some((usercode, poll, token))` to override all three, or
///   `None` for the production endpoints.
#[doc(hidden)]
pub fn set_auth_endpoint_override(endpoints: Option<(String, String, String)>) {
    let mut guard = auth_endpoint_override_slot()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard = endpoints;
}

fn auth_endpoint_override() -> Option<(String, String, String)> {
    auth_endpoint_override_slot()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Default base URL of the ChatGPT Codex inference backend (FR-008).
pub const OPENAI_ACCOUNT_CODEX_BASE_URL: &str = "https://chatgpt.com/backend-api/codex";

/// The Codex Responses inference endpoint (FR-008, NFR-003).
pub const OPENAI_ACCOUNT_CODEX_RESPONSES_URL: &str =
    "https://chatgpt.com/backend-api/codex/responses";

/// The Codex model-list endpoint used by discovery and the provider health
/// check (FR-015, FR-021).
pub const OPENAI_ACCOUNT_CODEX_MODELS_URL: &str = "https://chatgpt.com/backend-api/codex/models";

/// The Codex CLI version sent as the `client_version` query parameter on the
/// model-list request.
///
/// The Codex backend prunes `/models` by the client version it is told: every
/// catalog entry carries a `minimal_client_version`, and the Codex CLI always
/// appends this parameter. A request without it receives only the legacy
/// subset of the catalog, so the picker shows far fewer models than the
/// account can use. This names the Codex CLI release whose catalog and request
/// shape this provider speaks.
pub const OPENAI_ACCOUNT_CODEX_CLIENT_VERSION: &str = "0.179.0";

/// The model-list URL for a resolved Codex base URL, carrying the client
/// version the Codex backend prunes the catalog by.
fn openai_account_models_url(resolved_base: &str) -> String {
    format!("{resolved_base}/models?client_version={OPENAI_ACCOUNT_CODEX_CLIENT_VERSION}")
}

/// The provider health-check budget (FR-021): the model-list request must
/// complete within this window or the provider is reported unavailable.
pub const OPENAI_ACCOUNT_HEALTH_TIMEOUT: Duration = Duration::from_secs(8);

/// The model-discovery request budget (FR-015).
pub const OPENAI_ACCOUNT_DISCOVERY_TIMEOUT: Duration = Duration::from_secs(8);

/// Context window assumed for a discovered model that does not declare one.
const DEFAULT_OPENAI_ACCOUNT_CONTEXT_WINDOW: usize = 200_000;

/// The `OpenAI-Beta` header value the Codex backend expects (FR-008).
pub const OPENAI_ACCOUNT_OPENAI_BETA: &str = "responses=experimental";

/// The `originator` header value the Codex backend expects (FR-008).
pub const OPENAI_ACCOUNT_ORIGINATOR: &str = "codex_cli_rs";

/// The reasoning include value required by the Codex backend (FR-008).
pub const OPENAI_ACCOUNT_REASONING_INCLUDE: &str = "reasoning.encrypted_content";

/// The OpenAI account credential document stored in `provider_auth` (FR-005).
///
/// One JSON document holding the access token, refresh token, id token, the
/// ChatGPT account id and the access token's expiry as a Unix timestamp. The
/// tokens are redacted in [`fmt::Debug`] (FR-019).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiAccountCredential {
    /// OAuth access token sent as `Authorization: Bearer`.
    pub access_token: String,
    /// OAuth refresh token used to rotate the access token.
    pub refresh_token: String,
    /// OIDC id token; its `https://api.openai.com/auth` claim names the account.
    pub id_token: String,
    /// The ChatGPT account id sent as `ChatGPT-Account-ID`.
    pub account_id: String,
    /// Unix timestamp (seconds) at which `access_token` expires.
    pub expires_at: i64,
}

impl fmt::Debug for OpenAiAccountCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAiAccountCredential")
            .field("access_token_present", &!self.access_token.is_empty())
            .field("refresh_token_present", &!self.refresh_token.is_empty())
            .field("id_token_present", &!self.id_token.is_empty())
            .field("account_id", &self.account_id)
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

impl OpenAiAccountCredential {
    /// Build a credential from a token-endpoint response.
    ///
    /// `expires_at` is `now_unix_secs + expires_in`. When the response does not
    /// name an account id, it is read from the `id_token`'s
    /// `https://api.openai.com/auth` -> `chatgpt_account_id` claim (FR-006).
    ///
    /// # Arguments
    ///
    /// * `response` - parsed reply of `https://auth.openai.com/oauth/token`.
    /// * `now_unix_secs` - current time, anchoring `expires_at`.
    ///
    /// # Errors
    ///
    /// Returns an error when the response has no access token or no account id
    /// can be found in the response or in the `id_token`.
    pub fn from_token_response(
        response: &OpenAiAccountTokenResponse,
        now_unix_secs: i64,
    ) -> Result<Self> {
        let access_token = response.access_token.trim();
        if access_token.is_empty() {
            bail!("the OpenAI account token response did not include an access_token");
        }
        let account_id = response
            .account_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .or_else(|| Self::account_id_from_id_token(&response.id_token))
            .ok_or_else(|| {
                anyhow!(
                    "the OpenAI account token response did not name an account id and its \
                     id_token carries no `{OPENAI_AUTH_CLAIM}`/`{OPENAI_ACCOUNT_ID_CLAIM}` claim"
                )
            })?;
        Ok(Self {
            access_token: access_token.to_string(),
            refresh_token: response.refresh_token.clone(),
            id_token: response.id_token.clone(),
            account_id,
            expires_at: now_unix_secs.saturating_add(response.expires_in),
        })
    }

    /// Extract `chatgpt_account_id` from an `id_token` JWT's
    /// `https://api.openai.com/auth` claim (FR-006).
    ///
    /// Returns `None` when the token is not a three-segment JWT, its payload is
    /// not base64url JSON, or the claim is absent or blank.
    #[must_use]
    pub fn account_id_from_id_token(id_token: &str) -> Option<String> {
        let payload = decode_jwt_payload(id_token)?;
        payload
            .get(OPENAI_AUTH_CLAIM)?
            .get(OPENAI_ACCOUNT_ID_CLAIM)?
            .as_str()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string)
    }

    /// Serialize the credential to the JSON document stored in `provider_auth`.
    ///
    /// # Errors
    ///
    /// Returns an error if the document cannot be serialized.
    pub fn to_json(&self) -> Result<String> {
        serde_json::to_string(self).context("serialize the openai_account credential")
    }

    /// Parse a stored JSON credential document.
    ///
    /// # Errors
    ///
    /// Returns an error when the document is not valid JSON of the expected
    /// shape or lacks an access token or account id.
    pub fn from_json(raw: &str) -> Result<Self> {
        let credential: Self = serde_json::from_str(raw)
            .context("the stored openai_account credential is not a valid credential document")?;
        credential.validate()?;
        Ok(credential)
    }

    /// Check that the credential carries the values a request needs.
    ///
    /// # Errors
    ///
    /// Returns an error when `access_token` or `account_id` is blank.
    pub fn validate(&self) -> Result<()> {
        if self.access_token.trim().is_empty() {
            bail!("the openai_account credential has no access token");
        }
        if self.account_id.trim().is_empty() {
            bail!("the openai_account credential has no account id");
        }
        Ok(())
    }

    /// Whether the access token expires within `margin_secs` of `now_unix_secs`
    /// (FR-009 uses [`REFRESH_MARGIN_SECS`]).
    #[must_use]
    pub fn expires_within(&self, now_unix_secs: i64, margin_secs: i64) -> bool {
        self.expires_at <= now_unix_secs.saturating_add(margin_secs)
    }
}

/// The token endpoint's reply, shared by the device-authorization exchange
/// (FR-004) and the refresh path (FR-009).
///
/// The token fields are redacted in [`fmt::Debug`] (FR-019).
#[derive(Clone, Deserialize)]
pub struct OpenAiAccountTokenResponse {
    /// OAuth access token.
    pub access_token: String,
    /// OAuth refresh token, empty when the endpoint did not rotate it.
    #[serde(default)]
    pub refresh_token: String,
    /// OIDC id token, empty when the endpoint did not return one.
    #[serde(default)]
    pub id_token: String,
    /// Account id named by the response, if any; otherwise derived from
    /// `id_token` (FR-006).
    #[serde(default, alias = "chatgpt_account_id")]
    pub account_id: Option<String>,
    /// Access-token lifetime in seconds.
    pub expires_in: i64,
}

impl fmt::Debug for OpenAiAccountTokenResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAiAccountTokenResponse")
            .field("access_token_present", &!self.access_token.is_empty())
            .field("refresh_token_present", &!self.refresh_token.is_empty())
            .field("id_token_present", &!self.id_token.is_empty())
            .field("account_id", &self.account_id)
            .field("expires_in", &self.expires_in)
            .finish()
    }
}

/// The error returned when no OpenAI account credential is configured (FR-014).
///
/// It names the provider and `/provider` as the way to sign in.
#[must_use]
pub fn not_configured_error() -> anyhow::Error {
    anyhow!(
        "{OPENAI_ACCOUNT_DISPLAY_NAME} ({OPENAI_ACCOUNT_PROVIDER_ID}) is not configured. Run \
         /provider and choose \"{OPENAI_ACCOUNT_DISPLAY_NAME}\" to sign in."
    )
}

/// The Codex CLI auth file path: `$CODEX_HOME/auth.json` when `CODEX_HOME` is
/// set and non-empty, otherwise `~/.codex/auth.json` (FR-012).
#[must_use]
pub fn codex_cli_auth_path() -> Option<PathBuf> {
    let codex_home = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty());
    match codex_home {
        Some(dir) => Some(dir.join(CODEX_AUTH_FILE_NAME)),
        None => dirs::home_dir().map(|dir| dir.join(".codex").join(CODEX_AUTH_FILE_NAME)),
    }
}

/// Read an importable Codex CLI credential from `path` (FR-012).
///
/// Returns `Ok(None)` when the file does not exist, its `auth_mode` is not
/// `"chatgpt"`, or its `tokens` cannot form a credential (no access token or no
/// account id). The file is only read, never modified.
///
/// `expires_at` comes from the access token JWT's `exp` claim; an opaque or
/// undated access token yields `0`, so the refresh path treats it as due for
/// refresh.
///
/// # Errors
///
/// Returns an error when the file exists but cannot be read or parsed.
pub fn read_codex_cli_credential(path: &Path) -> Result<Option<OpenAiAccountCredential>> {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(anyhow!(err)).with_context(|| {
                format!("cannot read the Codex CLI credential at {}", path.display())
            });
        }
    };
    let file: CodexAuthFile = serde_json::from_str(&raw).with_context(|| {
        format!(
            "the Codex CLI credential at {} is not valid JSON",
            path.display()
        )
    })?;
    if file.auth_mode.as_deref() != Some("chatgpt") {
        return Ok(None);
    }
    let Some(tokens) = file.tokens else {
        return Ok(None);
    };
    let Some(access_token) = tokens
        .access_token
        .map(|token| token.trim().to_string())
        .filter(|token| !token.is_empty())
    else {
        return Ok(None);
    };
    let id_token = tokens.id_token.unwrap_or_default();
    let account_id = tokens
        .account_id
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .or_else(|| OpenAiAccountCredential::account_id_from_id_token(&id_token));
    let Some(account_id) = account_id else {
        return Ok(None);
    };
    Ok(Some(OpenAiAccountCredential {
        expires_at: access_token_expiry(&access_token),
        access_token,
        refresh_token: tokens.refresh_token.unwrap_or_default(),
        id_token,
        account_id,
    }))
}

/// Resolve the OpenAI account credential (FR-007, FR-014).
///
/// Precedence: the stored `provider_auth` document, when non-blank, is returned
/// whole; otherwise an importable Codex CLI sign-in from
/// [`codex_cli_auth_path`] is used. When neither source exists the error names
/// `/provider`.
///
/// # Arguments
///
/// * `stored_document` - the document stored in `provider_auth` for
///   `openai_account`, if any.
///
/// # Errors
///
/// Returns an error when the stored document is corrupt, the Codex CLI file
/// cannot be read or parsed, or neither source has a credential.
pub fn resolve_credential(stored_document: Option<&str>) -> Result<OpenAiAccountCredential> {
    let codex_path = codex_cli_auth_path();
    resolve_credential_from_sources(stored_document, codex_path.as_deref())
}

/// Deterministic core of [`resolve_credential`] with the Codex CLI file path
/// supplied by the caller.
///
/// # Arguments
///
/// * `stored_document` - the document stored in `provider_auth`, if any.
/// * `codex_auth_path` - the Codex CLI auth file to fall back to, if any.
///
/// # Errors
///
/// Returns an error when the stored document is corrupt, the Codex CLI file
/// cannot be read or parsed, or neither source has a credential.
pub fn resolve_credential_from_sources(
    stored_document: Option<&str>,
    codex_auth_path: Option<&Path>,
) -> Result<OpenAiAccountCredential> {
    // FR-007: the stored document is returned before any other source and is
    // returned whole (access token and account id together); a corrupt one is
    // reported rather than silently replaced by another source.
    if let Some(raw) = stored_document.map(str::trim).filter(|raw| !raw.is_empty()) {
        return OpenAiAccountCredential::from_json(raw);
    }
    if let Some(path) = codex_auth_path
        && let Some(credential) = read_codex_cli_credential(path)?
    {
        return Ok(credential);
    }
    Err(not_configured_error())
}

/// Resolve the credential and refresh it when the access token expires within
/// [`REFRESH_MARGIN_SECS`] (FR-009).
///
/// `client` supplies the token endpoint; production uses
/// [`OpenAiAccountDeviceClient::new`] through [`resolve_credential_for_request`],
/// while tests point it at a mock server.
///
/// # Arguments
///
/// * `client` - the auth client whose token endpoint performs the refresh.
/// * `stored_document` - the document stored in `provider_auth`, if any.
/// * `codex_auth_path` - the Codex CLI auth file to fall back to, if any.
/// * `now_unix_secs` - current time, deciding whether the margin is reached.
///
/// # Errors
///
/// Returns an error when resolution fails or the refresh (including persisting
/// the rotated credential) fails. A refresh failure names `/provider` and the
/// provider id (FR-010).
pub async fn resolve_fresh_credential_from_sources(
    client: &OpenAiAccountDeviceClient,
    stored_document: Option<&str>,
    codex_auth_path: Option<&Path>,
    now_unix_secs: i64,
) -> Result<OpenAiAccountCredential> {
    let credential = resolve_credential_from_sources(stored_document, codex_auth_path)?;
    if credential.expires_within(now_unix_secs, REFRESH_MARGIN_SECS) {
        return client.refresh_credential(&credential, now_unix_secs).await;
    }
    Ok(credential)
}

/// Resolve the credential from the process sources and refresh it when the
/// access token expires within [`REFRESH_MARGIN_SECS`] (FR-009).
///
/// # Errors
///
/// Returns an error when resolution fails or the refresh (including persisting
/// the rotated credential) fails.
pub async fn resolve_fresh_credential(
    client: &OpenAiAccountDeviceClient,
    stored_document: Option<&str>,
    now_unix_secs: i64,
) -> Result<OpenAiAccountCredential> {
    let codex_path = codex_cli_auth_path();
    resolve_fresh_credential_from_sources(
        client,
        stored_document,
        codex_path.as_deref(),
        now_unix_secs,
    )
    .await
}

/// Resolve the credential for a model request against the production auth
/// endpoints, refreshing it within [`REFRESH_MARGIN_SECS`] of expiry (FR-009).
///
/// This is the entry the agent's credential resolution calls; a provider
/// client that rotates its token mid-turn calls
/// [`OpenAiAccountDeviceClient::refresh_credential`] on its own client.
///
/// # Errors
///
/// Returns an error when resolution fails or the refresh (including persisting
/// the rotated credential) fails.
pub async fn resolve_credential_for_request(
    stored_document: Option<&str>,
    now_unix_secs: i64,
) -> Result<OpenAiAccountCredential> {
    let client = OpenAiAccountDeviceClient::new();
    resolve_fresh_credential(&client, stored_document, now_unix_secs).await
}

/// Check whether the OpenAI account provider is reachable by requesting its
/// model list with the stored credential within [`OPENAI_ACCOUNT_HEALTH_TIMEOUT`]
/// (FR-021).
///
/// `stored_document` is the credential document held in `provider_auth`; when
/// absent the importable Codex CLI sign-in is used (FR-007). An expiring access
/// token is refreshed first (FR-009). `base_url` is the configured inference
/// base URL override (NFR-003) when present.
///
/// Returns `true` only when the model-list request answers a success status
/// before the eight-second budget expires; any resolution, refresh, network,
/// timeout or status failure returns `false` so the caller reports the
/// provider unavailable.
pub async fn check_openai_account_health(
    stored_document: Option<&str>,
    base_url: Option<&str>,
) -> bool {
    let check = async {
        let codex_path = codex_cli_auth_path();
        let credential =
            resolve_credential_from_sources(stored_document, codex_path.as_deref()).ok()?;
        let now = now_unix_secs();
        let credential = if credential.expires_within(now, REFRESH_MARGIN_SECS) {
            OpenAiAccountDeviceClient::new()
                .refresh_credential(&credential, now)
                .await
                .ok()?
        } else {
            credential
        };
        let resolved_base = resolve_validated_base_url(
            OPENAI_ACCOUNT_PROVIDER_ID,
            base_url,
            OPENAI_ACCOUNT_CODEX_BASE_URL,
        );
        let url = openai_account_models_url(&resolved_base);
        let response = crate::provider::http_client::create_http_client()
            .get(&url)
            .bearer_auth(&credential.access_token)
            .header("ChatGPT-Account-ID", &credential.account_id)
            .header("OpenAI-Beta", OPENAI_ACCOUNT_OPENAI_BETA)
            .header("originator", OPENAI_ACCOUNT_ORIGINATOR)
            .timeout(OPENAI_ACCOUNT_HEALTH_TIMEOUT)
            .send()
            .await
            .ok()?;
        Some(response.status().is_success())
    };
    tokio::time::timeout(OPENAI_ACCOUNT_HEALTH_TIMEOUT, check)
        .await
        .ok()
        .flatten()
        .unwrap_or(false)
}

/// Build a [`ModelInfo`] for the OpenAI account provider.
///
/// `context_window` is the runtime budget the Codex catalog declares in
/// `context_window`; `max_context_window` is the model's advertised maximum
/// (`max_context_window` in the same payload), which display surfaces show.
fn account_model_info(
    id: &str,
    name: &str,
    context_window: usize,
    max_context_window: Option<usize>,
    max_output: Option<usize>,
    vision: bool,
    thinking_levels: Vec<ThinkingLevel>,
) -> ModelInfo {
    ModelInfo {
        id: id.to_string(),
        provider_id: OPENAI_ACCOUNT_PROVIDER_ID.to_string(),
        name: name.to_string(),
        // A ChatGPT subscription is not billed per token through this
        // provider; the picker shows no API price.
        cost: Cost {
            input: 0.0,
            output: 0.0,
        },
        // The Responses wire encoder carries an attached image as an
        // `input_image` content part, so the catalog entry's `input_modalities`
        // decides whether the model declares vision.
        capabilities: streaming_caps(true, vision, true, thinking_levels),
        context_window,
        max_context_window,
        max_output,
        request_multiplier: None,
        thinking_config: None,
    }
}

/// Build the thinking levels of a fallback catalog entry from the Codex
/// catalog's declared reasoning efforts (FR-016).
fn fallback_reasoning_levels(efforts: &[&str]) -> Vec<ThinkingLevel> {
    let mut levels: Vec<ThinkingLevel> = efforts
        .iter()
        .filter_map(|effort| map_reasoning_level(effort))
        .collect();
    levels.sort_by_key(|level| thinking_level_sort_key(*level));
    levels.dedup();
    levels
}

/// Built-in catalog used when live model discovery fails so the picker is
/// never empty (FR-015).
///
/// Mirrors the visible (`visibility: list`) entries of the Codex CLI's own
/// bundled catalog, in its priority order, with the runtime context window
/// (`context_window`) and advertised maximum (`max_context_window`) each entry
/// declares there, plus its reasoning efforts. The two windows differ: the
/// Codex catalog's `context_window` is the conservative default budget the CLI
/// runs with (272,000 tokens for most of this family), while its
/// `max_context_window` is the model's real maximum (872,000 for the gpt-6.x
/// family). The picker shows the maximum; compaction keeps the budget.
///
/// The `gpt-5.1-codex` family these replace is no longer served to ChatGPT
/// accounts: the Codex backend answers those ids with HTTP 400, so offering
/// them sent the user straight to a failed turn.
#[must_use]
pub fn openai_account_fallback_models() -> Vec<ModelInfo> {
    const CODE_LEVELS: &[&str] = &["low", "medium", "high", "xhigh", "max", "ultra"];
    const MAX_LEVELS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
    const ENTRIES: &[(&str, &str, usize, Option<usize>, &[&str])] = &[
        (
            "gpt-6.3-astra",
            "GPT-6.3-Astra",
            272_000,
            Some(872_000),
            &[
                "low",
                "medium",
                "high",
                "xhigh",
                "max",
                "ultra",
                "persistent",
            ],
        ),
        (
            "gpt-6.2-sol",
            "GPT-6.2-Sol",
            500_000,
            Some(872_000),
            CODE_LEVELS,
        ),
        (
            "gpt-6.2-astra",
            "GPT-6.2-Astra",
            272_000,
            Some(872_000),
            CODE_LEVELS,
        ),
        (
            "gpt-6.1-terra",
            "GPT-6.1 Terra",
            500_000,
            Some(872_000),
            CODE_LEVELS,
        ),
        (
            "gpt-6.1-sol",
            "GPT-6.1-Sol",
            500_000,
            Some(872_000),
            CODE_LEVELS,
        ),
        (
            "gpt-6-astra",
            "GPT-6-Astra",
            272_000,
            Some(872_000),
            CODE_LEVELS,
        ),
        (
            "gpt-6-sol",
            "GPT-6-Sol",
            272_000,
            Some(872_000),
            CODE_LEVELS,
        ),
        (
            "gpt-6-luna",
            "GPT-6-Luna",
            272_000,
            Some(872_000),
            MAX_LEVELS,
        ),
        // The gpt-5.6 family's advertised maximum is not recorded here: only
        // the gpt-6.x family's 872,000 figure is known, so these entries carry
        // the runtime budget until live discovery reports the real maximum.
        ("gpt-5.6-sol", "GPT-5.6-Sol", 272_000, None, CODE_LEVELS),
        ("gpt-5.6-terra", "GPT-5.6-Terra", 272_000, None, CODE_LEVELS),
        ("gpt-5.6-luna", "GPT-5.6-Luna", 272_000, None, MAX_LEVELS),
        (
            "gpt-5.5",
            "GPT-5.5",
            272_000,
            None,
            &["low", "medium", "high", "xhigh"],
        ),
    ];
    ENTRIES
        .iter()
        .map(|(id, name, context_window, max_context_window, efforts)| {
            account_model_info(
                id,
                name,
                *context_window,
                *max_context_window,
                None,
                // Every model in the built-in Codex catalog accepts images.
                true,
                fallback_reasoning_levels(efforts),
            )
        })
        .collect()
}

/// Map one Codex `supported_reasoning_levels` value onto a codemason
/// [`ThinkingLevel`] (FR-016).
fn map_reasoning_level(raw: &str) -> Option<ThinkingLevel> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" | "default" => Some(ThinkingLevel::Auto),
        "none" | "off" | "minimal" => Some(ThinkingLevel::Off),
        "low" => Some(ThinkingLevel::Low),
        "medium" | "med" => Some(ThinkingLevel::Medium),
        "high" | "xhigh" | "max" => Some(ThinkingLevel::High),
        _ => None,
    }
}

fn thinking_level_sort_key(level: ThinkingLevel) -> usize {
    match level {
        ThinkingLevel::Auto => 0,
        ThinkingLevel::Off => 1,
        ThinkingLevel::Low => 2,
        ThinkingLevel::Medium => 3,
        ThinkingLevel::High => 4,
    }
}

/// Extract and map a model's declared `supported_reasoning_levels` (FR-016).
///
/// Entries may be strings (`"low"`) or objects carrying the level under
/// `effort`, `level`, `name`, `id` or `value`. When the response declares no
/// usable level, the standard OpenAI reasoning-level set for the model id is
/// used.
fn reasoning_levels_for_entry(entry: &Value, model_id: &str) -> Vec<ThinkingLevel> {
    let mut levels: Vec<ThinkingLevel> = Vec::new();
    if let Some(declared) = entry
        .get("supported_reasoning_levels")
        .and_then(Value::as_array)
    {
        for level in declared {
            let raw = level.as_str().or_else(|| {
                ["effort", "level", "name", "id", "value"]
                    .iter()
                    .find_map(|key| level.get(*key).and_then(Value::as_str))
            });
            if let Some(mapped) = raw.and_then(map_reasoning_level) {
                levels.push(mapped);
            }
        }
    }
    if levels.is_empty() {
        return openai_thinking_levels_for_model(model_id);
    }
    levels.sort_by_key(|level| thinking_level_sort_key(*level));
    levels.dedup();
    levels
}

fn entry_usize(entry: &Value, keys: &[&str]) -> Option<usize> {
    keys.iter().find_map(|key| {
        entry
            .get(*key)
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
    })
}

fn parse_account_model_entry(entry: &Value) -> Option<(ModelInfo, f64)> {
    let id = entry
        .get("slug")
        .and_then(Value::as_str)
        .or_else(|| entry.get("id").and_then(Value::as_str))?
        .trim();
    if id.is_empty() {
        return None;
    }
    // FR-015: only API-offered, visible models are listed.
    if !entry
        .get("supported_in_api")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return None;
    }
    let visibility = entry
        .get("visibility")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    if !visibility.eq_ignore_ascii_case("list") {
        return None;
    }
    let priority = entry
        .get("priority")
        .and_then(Value::as_f64)
        .unwrap_or(f64::MAX);
    let name = entry
        .get("display_name")
        .and_then(Value::as_str)
        .or_else(|| entry.get("name").and_then(Value::as_str))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(id);
    // Codex's `context_window` is the runtime budget the CLI compacts against;
    // `max_context_window` is the model's real maximum (FR-015). Keep the two
    // apart: compaction uses `context_window`, the picker shows the maximum.
    let max_context_window = entry_usize(entry, &["max_context_window"]);
    let context_window = entry_usize(
        entry,
        &[
            "context_window",
            "context_length",
            "max_context_window_tokens",
        ],
    )
    .or(max_context_window)
    .unwrap_or(DEFAULT_OPENAI_ACCOUNT_CONTEXT_WINDOW);
    let max_output = entry_usize(entry, &["max_output_tokens", "max_output"]);
    // A catalog entry that carries no `input_modalities` is treated as
    // vision-capable, matching the built-in fallback catalog; an explicit list
    // without `image` is what marks a model text-only.
    let vision = entry
        .get("input_modalities")
        .and_then(Value::as_array)
        .is_none_or(|modalities| {
            modalities
                .iter()
                .filter_map(Value::as_str)
                .any(|modality| modality.eq_ignore_ascii_case("image"))
        });
    let levels = reasoning_levels_for_entry(entry, id);
    Some((
        account_model_info(
            id,
            name,
            context_window,
            max_context_window,
            max_output,
            vision,
            levels,
        ),
        priority,
    ))
}

/// Parse a Codex `/models` response payload into filtered, priority-ordered
/// [`ModelInfo`] entries (FR-015, FR-016).
///
/// The payload may carry the list under `models` or `data`, or be a bare
/// array. Entries are kept only when `supported_in_api` is `true` and
/// `visibility` is `list`; they are ordered by ascending `priority`, with
/// missing priorities last.
///
/// # Errors
///
/// Returns an error when the payload has no model list.
pub fn parse_openai_account_models(payload: &Value) -> Result<Vec<ModelInfo>> {
    let entries = payload
        .get("models")
        .and_then(Value::as_array)
        .or_else(|| payload.get("data").and_then(Value::as_array))
        .or_else(|| payload.as_array())
        .context("the Codex models response has no models array")?;
    let mut parsed: Vec<(f64, usize, ModelInfo)> = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            parse_account_model_entry(entry).map(|(model, priority)| (priority, index, model))
        })
        .collect();
    parsed.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut models: Vec<ModelInfo> = parsed.into_iter().map(|(_, _, model)| model).collect();
    models.dedup_by(|a, b| a.id == b.id);
    Ok(models)
}

/// Fetch the live Codex model list with the account headers (FR-015).
///
/// # Errors
///
/// Returns an error on transport, status, JSON or payload-shape failure.
pub async fn fetch_openai_account_models(
    credential: &OpenAiAccountCredential,
    base_url: Option<&str>,
) -> Result<Vec<ModelInfo>> {
    codemason_types::sanitize::register_secret(&credential.access_token);
    codemason_types::sanitize::register_secret(&credential.refresh_token);
    codemason_types::sanitize::register_secret(&credential.id_token);
    let resolved_base = resolve_validated_base_url(
        OPENAI_ACCOUNT_PROVIDER_ID,
        base_url,
        OPENAI_ACCOUNT_CODEX_BASE_URL,
    );
    let url = openai_account_models_url(&resolved_base);
    let response = crate::provider::http_client::create_http_client()
        .get(&url)
        .bearer_auth(&credential.access_token)
        .header("ChatGPT-Account-ID", &credential.account_id)
        .header("OpenAI-Beta", OPENAI_ACCOUNT_OPENAI_BETA)
        .header("originator", OPENAI_ACCOUNT_ORIGINATOR)
        .timeout(OPENAI_ACCOUNT_DISCOVERY_TIMEOUT)
        .send()
        .await
        .with_context(|| format!("OpenAI account model discovery request to {url} failed"))?;
    let status = response.status();
    if !status.is_success() {
        let body =
            crate::provider::http_client::read_body_capped(response, MAX_ERROR_BODY_BYTES).await;
        bail!(
            "OpenAI account model discovery returned HTTP {status}: {}",
            crate::provider::http_client::redact_frame(&body)
        );
    }
    let payload: Value = response
        .json()
        .await
        .context("failed to parse the OpenAI account models response")?;
    parse_openai_account_models(&payload)
}

/// Discover the account's models, falling back to the built-in catalog on any
/// failure so the picker is never empty (FR-015).
pub async fn discover_openai_account_models(
    credential: &OpenAiAccountCredential,
    base_url: Option<&str>,
) -> Vec<ModelInfo> {
    match fetch_openai_account_models(credential, base_url).await {
        Ok(models) if !models.is_empty() => models,
        Ok(_) => {
            tracing::warn!(
                provider = OPENAI_ACCOUNT_PROVIDER_ID,
                outcome = "fallback",
                "OpenAI account model discovery returned no visible models; using the built-in catalog"
            );
            openai_account_fallback_models()
        }
        Err(error) => {
            tracing::warn!(
                provider = OPENAI_ACCOUNT_PROVIDER_ID,
                outcome = "fallback",
                error = %error,
                "OpenAI account model discovery failed; using the built-in catalog"
            );
            openai_account_fallback_models()
        }
    }
}

/// The Codex CLI `auth.json` shape, read only for the importable fields.
#[derive(Debug, Deserialize)]
struct CodexAuthFile {
    #[serde(default)]
    auth_mode: Option<String>,
    #[serde(default)]
    tokens: Option<CodexAuthTokens>,
}

/// The `tokens` object of the Codex CLI `auth.json` file.
#[derive(Deserialize)]
struct CodexAuthTokens {
    #[serde(default)]
    access_token: Option<String>,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    id_token: Option<String>,
    #[serde(default)]
    account_id: Option<String>,
}

impl fmt::Debug for CodexAuthTokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CodexAuthTokens")
            .field("access_token_present", &self.access_token.is_some())
            .field("refresh_token_present", &self.refresh_token.is_some())
            .field("id_token_present", &self.id_token.is_some())
            .field("account_id", &self.account_id)
            .finish()
    }
}

/// Decode the payload segment of a three-segment JWT.
///
/// The signature is not verified: the claim is only used to *identify* the
/// account carried by a token we already trust from the token endpoint.
fn decode_jwt_payload(token: &str) -> Option<Value> {
    let mut segments = token.split('.');
    let _header = segments.next()?;
    let payload = segments.next()?;
    let _signature = segments.next()?;
    if segments.next().is_some() || payload.is_empty() {
        return None;
    }
    let trimmed = payload.trim_end_matches('=');
    let bytes = URL_SAFE_NO_PAD
        .decode(trimmed)
        .or_else(|_| URL_SAFE.decode(payload))
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Read the `exp` claim of an access token, or `0` when it has none.
fn access_token_expiry(access_token: &str) -> i64 {
    decode_jwt_payload(access_token)
        .and_then(|payload| payload.get("exp").and_then(Value::as_i64))
        .unwrap_or(0)
}

/// Current Unix time in seconds, used to anchor `expires_at`.
#[must_use]
pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// A started device-authorization flow (FR-002).
///
/// `device_auth_id` is the poll credential and `user_code` is the short code
/// the user types at [`approval_url`](Self::approval_url). Both are redacted in
/// [`fmt::Debug`] (FR-018, FR-019).
#[derive(Clone)]
pub struct DeviceAuthorizationStart {
    /// Opaque id the poll endpoint needs, and never displays (FR-018).
    pub device_auth_id: String,
    /// Short code shown in the sign-in dialog for the user to enter.
    pub user_code: String,
    /// Polling interval; [`OpenAiAccountDeviceClient::start_device_authorization`]
    /// applies the five-second floor of FR-003.
    pub interval: Duration,
    /// How long the device code remains valid.
    pub expires_in: Duration,
}

impl DeviceAuthorizationStart {
    /// Creates a start description.
    #[must_use]
    pub fn new(
        device_auth_id: impl Into<String>,
        user_code: impl Into<String>,
        interval: Duration,
        expires_in: Duration,
    ) -> Self {
        Self {
            device_auth_id: device_auth_id.into(),
            user_code: user_code.into(),
            interval,
            expires_in,
        }
    }

    /// The approval page the user opens to enter `user_code` (FR-002).
    #[must_use]
    pub const fn approval_url(&self) -> &'static str {
        OPENAI_ACCOUNT_DEVICE_APPROVAL_URL
    }
}

impl fmt::Debug for DeviceAuthorizationStart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceAuthorizationStart")
            .field("device_auth_id_present", &!self.device_auth_id.is_empty())
            .field("user_code_present", &!self.user_code.is_empty())
            .field("interval", &self.interval)
            .field("expires_in", &self.expires_in)
            .finish()
    }
}

/// The outcome of one poll of the device-authorization token endpoint.
#[derive(Clone)]
pub enum DevicePoll {
    /// The user has not approved yet; wait the interval and poll again.
    Pending,
    /// The server answered `slow down`: widen the interval by five seconds
    /// (FR-020) and poll again.
    SlowDown,
    /// The user approved; exchange these for the credential (FR-004).
    Approved {
        /// Authorization code returned by the poll (secret).
        authorization_code: String,
        /// Code verifier returned with the code (secret).
        code_verifier: String,
    },
}

impl fmt::Debug for DevicePoll {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pending => f.write_str("Pending"),
            Self::SlowDown => f.write_str("SlowDown"),
            Self::Approved {
                authorization_code,
                code_verifier,
            } => f
                .debug_struct("Approved")
                .field(
                    "authorization_code_present",
                    &!authorization_code.is_empty(),
                )
                .field("code_verifier_present", &!code_verifier.is_empty())
                .finish(),
        }
    }
}

/// A cancellation handle for a running device-authorization loop (FR-003).
#[derive(Clone)]
pub struct DeviceFlowCancel {
    tx: Arc<tokio::sync::watch::Sender<bool>>,
}

impl DeviceFlowCancel {
    /// Creates a fresh, un-cancelled handle.
    #[must_use]
    pub fn new() -> Self {
        let (tx, _rx) = tokio::sync::watch::channel(false);
        Self { tx: Arc::new(tx) }
    }

    /// Requests that the running flow stop polling.
    pub fn cancel(&self) {
        self.tx.send_replace(true);
    }

    /// Whether cancellation has been requested.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        *self.tx.borrow()
    }

    /// Resolves when [`cancel`](Self::cancel) is called.
    async fn cancelled(&self) {
        let mut rx = self.tx.subscribe();
        // The sender is owned by `self`, so it cannot close while this future is
        // awaited; the result only reports that impossible case.
        let _ = rx.wait_for(|cancelled| *cancelled).await; // INTENTIONAL: sender is owned by self and cannot close
    }
}

impl Default for DeviceFlowCancel {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for DeviceFlowCancel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceFlowCancel")
            .field("cancelled", &self.is_cancelled())
            .finish()
    }
}

/// Poll interval for the next device-flow attempt (FR-020).
///
/// `slow down` widens the interval by five seconds; any other outcome keeps it.
#[must_use]
pub fn next_device_poll_interval(interval: Duration, slow_down: bool) -> Duration {
    if slow_down {
        interval + Duration::from_secs(SLOW_DOWN_BACKOFF_SECS)
    } else {
        interval
    }
}

/// Response shape of the device-authorization start endpoint.
#[derive(Deserialize)]
struct RawDeviceAuthorizationStart {
    #[serde(default)]
    device_auth_id: String,
    #[serde(default)]
    user_code: String,
    #[serde(default)]
    interval: Option<u64>,
    #[serde(default)]
    expires_in: Option<u64>,
}

/// The last successful refresh in this process, keyed by the credential it
/// replaced. A concurrent caller holding that same stale credential reuses the
/// rotated credential instead of presenting the spent token again.
#[derive(Clone)]
struct LastRefresh {
    /// The stale credential presented to the grant that produced `credential`.
    source: OpenAiAccountCredential,
    /// The rotated credential produced by that grant.
    credential: OpenAiAccountCredential,
}

/// Serializes token refreshes process-wide (FR-009, D-5).
static REFRESH_GATE: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

/// The most recent successful refresh, for single-flight coalescing.
static LAST_REFRESH: OnceLock<std::sync::Mutex<Option<LastRefresh>>> = OnceLock::new();

fn refresh_gate() -> &'static tokio::sync::Mutex<()> {
    REFRESH_GATE.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn last_refresh_slot() -> &'static std::sync::Mutex<Option<LastRefresh>> {
    LAST_REFRESH.get_or_init(|| std::sync::Mutex::new(None))
}

/// Return the credential a concurrent refresh already produced for `current`'s
/// refresh token, when it is still valid at `now_unix_secs`.
fn cached_refresh(
    current: &OpenAiAccountCredential,
    now_unix_secs: i64,
) -> Option<OpenAiAccountCredential> {
    if current.refresh_token.trim().is_empty() {
        return None;
    }
    let guard = last_refresh_slot()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let entry = guard.as_ref()?;
    (entry.source == *current && entry.credential.expires_at > now_unix_secs)
        .then(|| entry.credential.clone())
}

fn remember_refresh(current: &OpenAiAccountCredential, credential: &OpenAiAccountCredential) {
    let mut guard = last_refresh_slot()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard = Some(LastRefresh {
        source: current.clone(),
        credential: credential.clone(),
    });
}

/// HTTP client for the OpenAI account device-authorization flow.
///
/// The endpoints default to the named constants (FR-002, FR-003, FR-004);
/// [`with_endpoints`](Self::with_endpoints) points them at a mock server so the
/// flow is testable offline (NFR-003).
#[derive(Clone)]
pub struct OpenAiAccountDeviceClient {
    usercode_endpoint: String,
    poll_endpoint: String,
    token_endpoint: String,
    http: reqwest::Client,
    request_timeout: Duration,
}

impl OpenAiAccountDeviceClient {
    /// Creates a client for the production OpenAI auth endpoints (or the
    /// process-wide test override installed by [`set_auth_endpoint_override`]).
    #[must_use]
    pub fn new() -> Self {
        let (usercode_endpoint, poll_endpoint, token_endpoint) = auth_endpoint_override()
            .unwrap_or_else(|| {
                (
                    OPENAI_ACCOUNT_DEVICE_USERCODE_URL.to_string(),
                    OPENAI_ACCOUNT_DEVICE_POLL_URL.to_string(),
                    OPENAI_ACCOUNT_OAUTH_TOKEN_URL.to_string(),
                )
            });
        Self {
            usercode_endpoint,
            poll_endpoint,
            token_endpoint,
            http: crate::provider::http_client::create_http_client(),
            request_timeout: Duration::from_secs(AUTH_REQUEST_TIMEOUT_SECS),
        }
    }

    /// Creates a client pointed at custom auth endpoints (tests and mock
    /// servers).
    #[must_use]
    pub fn with_endpoints(
        usercode_endpoint: impl Into<String>,
        poll_endpoint: impl Into<String>,
        token_endpoint: impl Into<String>,
    ) -> Self {
        Self {
            usercode_endpoint: usercode_endpoint.into(),
            poll_endpoint: poll_endpoint.into(),
            token_endpoint: token_endpoint.into(),
            ..Self::new()
        }
    }

    /// Starts the device authorization (FR-002).
    ///
    /// Posts [`OPENAI_ACCOUNT_CLIENT_ID`] and [`OPENAI_ACCOUNT_SCOPE`] to the
    /// usercode endpoint and returns the user code, the device id to poll with,
    /// and the polling interval with the five-second floor of FR-003 applied.
    ///
    /// # Errors
    ///
    /// Returns an error when the request fails, the endpoint answers non-success,
    /// or the response lacks a device id or user code. No credential material is
    /// included in the error.
    pub async fn start_device_authorization(&self) -> Result<DeviceAuthorizationStart> {
        let response = self
            .http
            .post(&self.usercode_endpoint)
            .header("Accept", "application/json")
            .json(&json!({
                "client_id": OPENAI_ACCOUNT_CLIENT_ID,
                "scope": OPENAI_ACCOUNT_SCOPE,
            }))
            .timeout(self.request_timeout)
            .send()
            .await
            .context("OpenAI account device authorization start failed")?;
        let status = response.status();
        let body =
            crate::provider::http_client::read_body_capped(response, MAX_ERROR_BODY_BYTES).await;
        if !status.is_success() {
            let preview = crate::provider::http_client::redact_frame(&body);
            bail!("OpenAI account device authorization start failed with HTTP {status}: {preview}");
        }
        let raw: RawDeviceAuthorizationStart = serde_json::from_str(&body)
            .context("the OpenAI device authorization start returned an unexpected response")?;
        let device_auth_id = raw.device_auth_id.trim().to_string();
        let user_code = raw.user_code.trim().to_string();
        if device_auth_id.is_empty() || user_code.is_empty() {
            bail!(
                "the OpenAI device authorization start did not return both a device id and a user code"
            );
        }
        let interval_secs = raw
            .interval
            .unwrap_or(MIN_DEVICE_POLL_INTERVAL_SECS)
            .max(MIN_DEVICE_POLL_INTERVAL_SECS);
        let expires_secs = raw
            .expires_in
            .filter(|secs| *secs > 0)
            .unwrap_or(DEFAULT_DEVICE_CODE_LIFETIME_SECS);
        Ok(DeviceAuthorizationStart {
            device_auth_id,
            user_code,
            interval: Duration::from_secs(interval_secs),
            expires_in: Duration::from_secs(expires_secs),
        })
    }

    /// Polls the device-authorization token endpoint once (FR-003).
    ///
    /// # Errors
    ///
    /// Returns an error when the code expired or was denied, when the request
    /// fails, or when the endpoint answers with an unrecognised response. The
    /// error never carries the device id, user code, or authorization codes.
    pub async fn poll_device_authorization(
        &self,
        device_auth_id: &str,
        user_code: &str,
    ) -> Result<DevicePoll> {
        let response = self
            .http
            .post(&self.poll_endpoint)
            .header("Accept", "application/json")
            .json(&json!({
                "device_auth_id": device_auth_id,
                "user_code": user_code,
            }))
            .timeout(self.request_timeout)
            .send()
            .await
            .context("OpenAI account device authorization poll failed")?;
        let status = response.status();
        let body =
            crate::provider::http_client::read_body_capped(response, MAX_ERROR_BODY_BYTES).await;
        if let Ok(value) = serde_json::from_str::<Value>(&body) {
            if let (Some(code), Some(verifier)) = (
                value.get("authorization_code").and_then(Value::as_str),
                value.get("code_verifier").and_then(Value::as_str),
            ) && !code.is_empty()
                && !verifier.is_empty()
            {
                return Ok(DevicePoll::Approved {
                    authorization_code: code.to_string(),
                    code_verifier: verifier.to_string(),
                });
            }
            let error_code = value
                .get("error")
                .and_then(Value::as_str)
                .or_else(|| value.get("code").and_then(Value::as_str))
                .unwrap_or_default();
            match error_code {
                "authorization_pending" => return Ok(DevicePoll::Pending),
                "slow_down" => return Ok(DevicePoll::SlowDown),
                "expired_token" | "expired" => {
                    bail!("The OpenAI account sign-in code expired. Please try again.");
                }
                "access_denied" | "denied" => {
                    bail!("The OpenAI account sign-in was denied.");
                }
                "" => {}
                other => {
                    let other = codemason_types::sanitize::redact_secrets(other);
                    bail!("OpenAI device authorization failed: {other}");
                }
            }
        }
        if status.is_success() {
            bail!("the OpenAI device authorization poll returned an unexpected response");
        }
        let preview = crate::provider::http_client::redact_frame(&body);
        bail!("OpenAI device authorization poll failed with HTTP {status}: {preview}")
    }

    /// Exchanges the approved authorization code for the credential (FR-004).
    ///
    /// # Arguments
    ///
    /// * `authorization_code` - code returned by [`poll_device_authorization`](Self::poll_device_authorization).
    /// * `code_verifier` - verifier returned alongside the code.
    /// * `now_unix_secs` - current time, anchoring `expires_at`.
    ///
    /// # Errors
    ///
    /// Returns an error when either code is blank, the request fails, the
    /// endpoint answers non-success, or the token response cannot form a
    /// credential.
    pub async fn exchange_device_authorization(
        &self,
        authorization_code: &str,
        code_verifier: &str,
        now_unix_secs: i64,
    ) -> Result<OpenAiAccountCredential> {
        if authorization_code.trim().is_empty() || code_verifier.trim().is_empty() {
            bail!("OpenAI account token exchange requires an authorization code and code verifier");
        }
        // ANTIPAT 3.6: register the exchange secrets so redaction masks them.
        codemason_types::sanitize::register_secret(authorization_code);
        codemason_types::sanitize::register_secret(code_verifier);
        let response = self
            .http
            .post(&self.token_endpoint)
            .header("Accept", "application/json")
            .form(&[
                ("grant_type", "authorization_code"),
                ("code", authorization_code),
                ("redirect_uri", OPENAI_ACCOUNT_DEVICE_REDIRECT_URI),
                ("client_id", OPENAI_ACCOUNT_CLIENT_ID),
                ("code_verifier", code_verifier),
            ])
            .timeout(self.request_timeout)
            .send()
            .await
            .context("OpenAI account token exchange failed")?;
        let status = response.status();
        let body =
            crate::provider::http_client::read_body_capped(response, MAX_ERROR_BODY_BYTES).await;
        if !status.is_success() {
            let preview = crate::provider::http_client::redact_frame(&body);
            bail!("OpenAI account token exchange failed with HTTP {status}: {preview}");
        }
        let token: OpenAiAccountTokenResponse = serde_json::from_str(&body)
            .context("the OpenAI token endpoint returned an unexpected response")?;
        let credential = OpenAiAccountCredential::from_token_response(&token, now_unix_secs)?;
        codemason_types::sanitize::register_secret(&credential.access_token);
        codemason_types::sanitize::register_secret(&credential.refresh_token);
        codemason_types::sanitize::register_secret(&credential.id_token);
        Ok(credential)
    }

    /// Polls until the user approves, cancels, the code expires or a poll fails,
    /// then exchanges the approved code for the credential (FR-002, FR-003,
    /// FR-004, FR-011, FR-020).
    ///
    /// # Errors
    ///
    /// Returns an error when the flow is cancelled, the code's lifetime elapses,
    /// the poll reports an expiry or denial, the network fails, or the exchange
    /// fails. The client never writes storage, so a previously stored credential
    /// is left unchanged on any of these paths (FR-011).
    pub async fn run_device_authorization(
        &self,
        start: &DeviceAuthorizationStart,
        cancel: &DeviceFlowCancel,
    ) -> Result<OpenAiAccountCredential> {
        if cancel.is_cancelled() {
            bail!("OpenAI account sign-in was cancelled.");
        }
        let deadline = tokio::time::Instant::now() + start.expires_in;
        let mut interval = start.interval;
        loop {
            if cancel.is_cancelled() {
                bail!("OpenAI account sign-in was cancelled.");
            }
            tokio::select! {
                () = tokio::time::sleep(interval) => {}
                () = cancel.cancelled() => {
                    bail!("OpenAI account sign-in was cancelled.");
                }
            }
            if tokio::time::Instant::now() >= deadline {
                bail!(
                    "The OpenAI account sign-in code expired before it was approved. Please try again."
                );
            }
            match self
                .poll_device_authorization(&start.device_auth_id, &start.user_code)
                .await
            {
                Ok(DevicePoll::Pending) => {}
                Ok(DevicePoll::SlowDown) => {
                    interval = next_device_poll_interval(interval, true);
                }
                Ok(DevicePoll::Approved {
                    authorization_code,
                    code_verifier,
                }) => {
                    return self
                        .exchange_device_authorization(
                            &authorization_code,
                            &code_verifier,
                            now_unix_secs(),
                        )
                        .await;
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Refresh the access token with the stored refresh token (FR-009, FR-010).
    ///
    /// Sends `grant_type=refresh_token` with the Codex client id to the token
    /// endpoint, merges the rotated tokens over `current` (keeping the old
    /// refresh token, id token and account id when the response omits them),
    /// and persists the complete credential document through the process-wide
    /// [`ProviderAuthSink`](codemason_types::provider_auth::ProviderAuthSink) so a
    /// mid-turn rotation survives the turn (D-5). Refreshes are serialized
    /// process-wide: a waiter holding the same stale refresh token reuses the
    /// credential the winner persisted instead of sending a second grant with
    /// the spent token. Emits one structured log line naming the provider and
    /// outcome, with no credential material (NFR-004).
    ///
    /// # Arguments
    ///
    /// * `current` - the credential being refreshed.
    /// * `now_unix_secs` - current time, anchoring the new `expires_at`.
    ///
    /// # Errors
    ///
    /// Returns an error when the credential has no refresh token, the request
    /// fails, the endpoint answers non-success, the response cannot form a
    /// credential, or the installed sink refuses the write. Every error names
    /// `/provider` and the provider id (FR-010).
    pub async fn refresh_credential(
        &self,
        current: &OpenAiAccountCredential,
        now_unix_secs: i64,
    ) -> Result<OpenAiAccountCredential> {
        // Single-flight: concurrent callers that all observed the same expiring
        // credential serialize here; the first performs the rotating grant and
        // the rest reuse its result instead of replaying the spent refresh token.
        let _gate = refresh_gate().lock().await;
        if let Some(credential) = cached_refresh(current, now_unix_secs) {
            tracing::info!(
                provider = OPENAI_ACCOUNT_PROVIDER_ID,
                outcome = "coalesced",
                expires_at = credential.expires_at,
                "OpenAI account token refresh reused an already-rotated credential"
            );
            return Ok(credential);
        }
        match self.refresh_credential_inner(current, now_unix_secs).await {
            Ok((credential, persisted)) => {
                remember_refresh(current, &credential);
                let outcome = if persisted {
                    "refreshed"
                } else {
                    "refreshed_unpersisted"
                };
                tracing::info!(
                    provider = OPENAI_ACCOUNT_PROVIDER_ID,
                    outcome,
                    expires_at = credential.expires_at,
                    "OpenAI account token refresh finished"
                );
                Ok(credential)
            }
            Err(error) => {
                tracing::warn!(
                    provider = OPENAI_ACCOUNT_PROVIDER_ID,
                    outcome = "refresh_failed",
                    "OpenAI account token refresh failed"
                );
                Err(error)
            }
        }
    }

    async fn refresh_credential_inner(
        &self,
        current: &OpenAiAccountCredential,
        now_unix_secs: i64,
    ) -> Result<(OpenAiAccountCredential, bool)> {
        let refresh_token = current.refresh_token.trim();
        if refresh_token.is_empty() {
            bail!(
                "{OPENAI_ACCOUNT_DISPLAY_NAME} ({OPENAI_ACCOUNT_PROVIDER_ID}) credential has no \
                 refresh token; run /provider to sign in again."
            );
        }
        // ANTIPAT 3.6: register the refresh token so redaction masks it if a
        // response echoes it back.
        codemason_types::sanitize::register_secret(refresh_token);
        let response = self
            .http
            .post(&self.token_endpoint)
            .header("Accept", "application/json")
            .form(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh_token),
                ("client_id", OPENAI_ACCOUNT_CLIENT_ID),
            ])
            .timeout(self.request_timeout)
            .send()
            .await
            .with_context(|| {
                format!(
                    "{OPENAI_ACCOUNT_DISPLAY_NAME} ({OPENAI_ACCOUNT_PROVIDER_ID}) token refresh \
                     request failed; run /provider to sign in again"
                )
            })?;
        let status = response.status();
        let body =
            crate::provider::http_client::read_body_capped(response, MAX_ERROR_BODY_BYTES).await;
        if !status.is_success() {
            let preview = crate::provider::http_client::redact_frame(&body);
            bail!(
                "{OPENAI_ACCOUNT_DISPLAY_NAME} ({OPENAI_ACCOUNT_PROVIDER_ID}) token refresh \
                 failed with HTTP {status}: {preview}. Run /provider to sign in again."
            );
        }
        let token: OpenAiAccountTokenResponse = serde_json::from_str(&body).with_context(|| {
            format!(
                "{OPENAI_ACCOUNT_DISPLAY_NAME} ({OPENAI_ACCOUNT_PROVIDER_ID}) token refresh \
                 returned an unexpected response; run /provider to sign in again"
            )
        })?;
        let account_id = token
            .account_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .or_else(|| {
                if token.id_token.trim().is_empty() {
                    None
                } else {
                    OpenAiAccountCredential::account_id_from_id_token(&token.id_token)
                }
            })
            .or_else(|| OpenAiAccountCredential::account_id_from_id_token(&current.id_token))
            .unwrap_or_else(|| current.account_id.clone());
        let merged = OpenAiAccountTokenResponse {
            access_token: token.access_token,
            refresh_token: if token.refresh_token.trim().is_empty() {
                current.refresh_token.clone()
            } else {
                token.refresh_token
            },
            id_token: if token.id_token.trim().is_empty() {
                current.id_token.clone()
            } else {
                token.id_token
            },
            account_id: Some(account_id),
            expires_in: token.expires_in,
        };
        let refreshed = OpenAiAccountCredential::from_token_response(&merged, now_unix_secs)
            .with_context(|| {
                format!(
                    "{OPENAI_ACCOUNT_DISPLAY_NAME} ({OPENAI_ACCOUNT_PROVIDER_ID}) token \
                         refresh returned an incomplete credential; run /provider to sign in again"
                )
            })?;
        codemason_types::sanitize::register_secret(&refreshed.access_token);
        codemason_types::sanitize::register_secret(&refreshed.refresh_token);
        codemason_types::sanitize::register_secret(&refreshed.id_token);
        let document = refreshed.to_json()?;
        let persisted = match codemason_types::provider_auth::provider_auth_sink() {
            Some(sink) => {
                sink.set_provider_auth(OPENAI_ACCOUNT_PROVIDER_ID, &document)
                    .with_context(|| {
                        format!(
                            "persist the refreshed {OPENAI_ACCOUNT_PROVIDER_ID} credential; \
                             run /provider to sign in again"
                        )
                    })?;
                true
            }
            None => false,
        };
        Ok((refreshed, persisted))
    }
}

impl Default for OpenAiAccountDeviceClient {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for OpenAiAccountDeviceClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAiAccountDeviceClient")
            .field("usercode_endpoint", &self.usercode_endpoint)
            .field("poll_endpoint", &self.poll_endpoint)
            .field("token_endpoint", &self.token_endpoint)
            .field("request_timeout", &self.request_timeout)
            .finish_non_exhaustive()
    }
}

/// Streaming client for the ChatGPT Codex inference endpoint (FR-008, FR-010).
///
/// Sends the credential document's access token and account id to
/// [`OPENAI_ACCOUNT_CODEX_RESPONSES_URL`] as a Responses API request. On an
/// HTTP 401 it refreshes the credential once through the auth client (which
/// persists the rotated refresh token through the process-wide sink) and
/// retries the request once; a refresh or retry failure ends with an error
/// naming `/provider` and `openai_account`.
pub struct CodexResponsesClient {
    credential: tokio::sync::Mutex<OpenAiAccountCredential>,
    auth_client: OpenAiAccountDeviceClient,
    base_url: String,
    http_client: reqwest::Client,
}

impl CodexResponsesClient {
    /// Creates a Codex client using the production OAuth token endpoint.
    #[must_use]
    pub fn new(credential: OpenAiAccountCredential, base_url: &str) -> Self {
        Self::with_auth_client(credential, base_url, OpenAiAccountDeviceClient::new())
    }

    /// Creates a Codex client with a custom auth client, so a test or mock
    /// server can supply the token endpoint the 401 refresh uses.
    #[must_use]
    pub fn with_auth_client(
        credential: OpenAiAccountCredential,
        base_url: &str,
        auth_client: OpenAiAccountDeviceClient,
    ) -> Self {
        Self {
            credential: tokio::sync::Mutex::new(credential),
            auth_client,
            base_url: base_url.trim_end_matches('/').to_string(),
            http_client: crate::provider::http_client::create_streaming_http_client(),
        }
    }

    /// The full Codex Responses URL (`<base>/responses`).
    #[must_use]
    pub fn responses_url(&self) -> String {
        format!("{}/responses", self.base_url)
    }

    /// Builds the Codex request body: the shared Responses encoder's body
    /// plus `store: false`, `stream: true` and the reasoning include (FR-008).
    ///
    /// # Errors
    ///
    /// Returns `WireLoss` when the history contains a construct the Responses
    /// input list cannot carry.
    pub fn build_request_body(
        &self,
        request: &ChatRequest,
    ) -> std::result::Result<Value, codemason_types::CodemasonError> {
        let mut body = build_responses_request_body(request)?;
        body["store"] = Value::Bool(false);
        body["stream"] = Value::Bool(true);
        body["include"] = json!([OPENAI_ACCOUNT_REASONING_INCLUDE]);
        Ok(body)
    }

    async fn send_request(
        &self,
        url: &str,
        body: &Value,
        credential: &OpenAiAccountCredential,
    ) -> Result<reqwest::Response> {
        self.http_client
            .post(url)
            .bearer_auth(&credential.access_token)
            .header("ChatGPT-Account-ID", &credential.account_id)
            .header("OpenAI-Beta", OPENAI_ACCOUNT_OPENAI_BETA)
            .header("originator", OPENAI_ACCOUNT_ORIGINATOR)
            .header("Content-Type", "application/json")
            .json(body)
            .send()
            .await
            .with_context(|| {
                format!(
                    "{OPENAI_ACCOUNT_DISPLAY_NAME} ({OPENAI_ACCOUNT_PROVIDER_ID}) request failed"
                )
            })
    }

    async fn refresh_after_unauthorized(
        &self,
        used: &OpenAiAccountCredential,
    ) -> Result<OpenAiAccountCredential> {
        let mut current = self.credential.lock().await;
        if current.access_token != used.access_token {
            // Another request rotated the credential while this one was in
            // flight; retry with the newer credential without refreshing again.
            return Ok(current.clone());
        }
        let refreshed = self
            .auth_client
            .refresh_credential(&current, now_unix_secs())
            .await?;
        *current = refreshed.clone();
        Ok(refreshed)
    }
}

#[async_trait::async_trait]
impl LlmClient for CodexResponsesClient {
    async fn chat(
        &self,
        request: ChatRequest,
    ) -> Result<Pin<Box<dyn futures::Stream<Item = StreamEvent> + Send>>> {
        let url = self.responses_url();
        let body = self.build_request_body(&request).map_err(|error| {
            anyhow!(
                "{OPENAI_ACCOUNT_DISPLAY_NAME} ({OPENAI_ACCOUNT_PROVIDER_ID}) could not encode \
                 the request: {error}"
            )
        })?;
        trace::record_body(&request, &body);
        tracing::debug!(
            provider = OPENAI_ACCOUNT_PROVIDER_ID,
            url = %url,
            model = %request.model,
            "sending OpenAI account Codex request"
        );

        let credential = self.credential.lock().await.clone();
        let response = self.send_request(&url, &body, &credential).await?;
        if response.status() != reqwest::StatusCode::UNAUTHORIZED {
            return Ok(parse_responses_sse_stream(
                response,
                OPENAI_ACCOUNT_PROVIDER_ID,
            ));
        }

        // FR-010: one refresh and one retry on 401.
        drop(crate::provider::http_client::read_body_capped(response, MAX_ERROR_BODY_BYTES).await);
        let refreshed = self.refresh_after_unauthorized(&credential).await?;
        let retry = match self.send_request(&url, &body, &refreshed).await {
            Ok(response) => response,
            Err(error) => {
                tracing::warn!(
                    provider = OPENAI_ACCOUNT_PROVIDER_ID,
                    outcome = "retry_failed",
                    "OpenAI account retry request failed"
                );
                bail!(
                    "{OPENAI_ACCOUNT_DISPLAY_NAME} ({OPENAI_ACCOUNT_PROVIDER_ID}) retry failed \
                     after refreshing the access token: {error:#}. Run /provider to sign in again."
                );
            }
        };
        let status = retry.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            drop(crate::provider::http_client::read_body_capped(retry, MAX_ERROR_BODY_BYTES).await);
            tracing::warn!(
                provider = OPENAI_ACCOUNT_PROVIDER_ID,
                outcome = "retry_failed",
                "OpenAI account retry was still unauthorized"
            );
            bail!(
                "{OPENAI_ACCOUNT_DISPLAY_NAME} ({OPENAI_ACCOUNT_PROVIDER_ID}) request was still \
                 unauthorized after refreshing the access token; run /provider to sign in again."
            );
        }
        if !status.is_success() {
            let error_body =
                crate::provider::http_client::read_body_capped(retry, MAX_ERROR_BODY_BYTES).await;
            let preview = crate::provider::http_client::redact_frame(&error_body);
            tracing::warn!(
                provider = OPENAI_ACCOUNT_PROVIDER_ID,
                outcome = "retry_failed",
                "OpenAI account retry failed with an error status"
            );
            bail!(
                "{OPENAI_ACCOUNT_DISPLAY_NAME} ({OPENAI_ACCOUNT_PROVIDER_ID}) retry failed with \
                 HTTP {status} after refreshing the access token: {preview}. Run /provider to \
                 sign in again."
            );
        }
        tracing::info!(
            provider = OPENAI_ACCOUNT_PROVIDER_ID,
            outcome = "retry_succeeded",
            "OpenAI account request succeeded after token refresh"
        );
        Ok(parse_responses_sse_stream(
            retry,
            OPENAI_ACCOUNT_PROVIDER_ID,
        ))
    }
}

/// Provider implementation for the OpenAI Account (ChatGPT) provider.
pub struct OpenAiAccountProvider {
    /// Storage handle used by model discovery to resolve the stored credential
    /// and the configured model-list base URL (FR-015).
    storage: RwLock<Option<Arc<dyn ProviderAuthSource>>>,
    /// Configured Codex API base URL override (NFR-003), when attached.
    base_url: RwLock<Option<String>>,
}

impl OpenAiAccountProvider {
    /// Creates a new OpenAI account provider.
    #[must_use]
    pub fn new() -> Self {
        Self {
            storage: RwLock::new(None),
            base_url: RwLock::new(None),
        }
    }

    /// Attach the storage handle model discovery reads the credential from.
    pub fn set_storage<S: ProviderAuthSource + 'static>(&self, storage: Arc<S>) {
        match self.storage.write() {
            Ok(mut guard) => *guard = Some(storage as Arc<dyn ProviderAuthSource>),
            Err(error) => tracing::warn!(
                error = %error,
                "openai_account storage lock poisoned; model discovery keeps the previous handle"
            ),
        }
    }

    /// Attach the configured Codex API base URL override (NFR-003).
    pub fn set_base_url(&self, base_url: Option<&str>) {
        match self.base_url.write() {
            Ok(mut guard) => {
                *guard = base_url
                    .map(str::trim)
                    .filter(|url| !url.is_empty())
                    .map(|url| url.trim_end_matches('/').to_string());
            }
            Err(error) => tracing::warn!(
                error = %error,
                "openai_account base URL lock poisoned; model discovery keeps the previous base URL"
            ),
        }
    }

    fn storage_handle(&self) -> Option<Arc<dyn ProviderAuthSource>> {
        match self.storage.read() {
            Ok(guard) => guard.clone(),
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    "openai_account storage lock poisoned; model discovery uses the fallback catalog"
                );
                None
            }
        }
    }

    async fn resolve_stored_document(&self) -> Option<String> {
        let storage = self.storage_handle()?;
        match tokio::task::spawn_blocking(move || {
            storage.get_provider_auth(OPENAI_ACCOUNT_PROVIDER_ID)
        })
        .await
        {
            Ok(Ok(value)) => value.filter(|document| !document.trim().is_empty()),
            Ok(Err(error)) => {
                tracing::debug!(
                    provider = OPENAI_ACCOUNT_PROVIDER_ID,
                    error = %error,
                    "could not read the stored openai_account credential for model discovery"
                );
                None
            }
            Err(error) => {
                tracing::debug!(
                    provider = OPENAI_ACCOUNT_PROVIDER_ID,
                    error = %error,
                    "openai_account credential read task failed during model discovery"
                );
                None
            }
        }
    }

    async fn resolve_discovery_base_url(&self) -> Option<String> {
        match self.base_url.read() {
            Ok(guard) => {
                if let Some(base_url) = guard.as_ref() {
                    return Some(base_url.clone());
                }
            }
            Err(error) => tracing::debug!(
                error = %error,
                "openai_account base URL lock poisoned; falling back to the stored setting"
            ),
        }
        let storage = self.storage_handle()?;
        match tokio::task::spawn_blocking(move || storage.get_setting("openai_account_api_base"))
            .await
        {
            Ok(Ok(value)) => value.filter(|url| !url.trim().is_empty()),
            Ok(Err(error)) => {
                tracing::debug!(
                    provider = OPENAI_ACCOUNT_PROVIDER_ID,
                    error = %error,
                    "could not read the openai_account_api_base setting for model discovery"
                );
                None
            }
            Err(error) => {
                tracing::debug!(
                    provider = OPENAI_ACCOUNT_PROVIDER_ID,
                    error = %error,
                    "openai_account setting read task failed during model discovery"
                );
                None
            }
        }
    }
}

impl Default for OpenAiAccountProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Provider for OpenAiAccountProvider {
    /// Returns `"openai_account"`.
    fn id(&self) -> &'static str {
        OPENAI_ACCOUNT_PROVIDER_ID
    }

    /// Returns `"OpenAI Account (ChatGPT)"`.
    fn name(&self) -> &'static str {
        OPENAI_ACCOUNT_DISPLAY_NAME
    }

    /// Exposes the concrete provider instance for state inspection.
    fn as_any_static(&self) -> &dyn std::any::Any {
        self
    }

    /// Returns the built-in fallback catalog so the picker is never empty
    /// before or after a failed live discovery (FR-015).
    fn default_models(&self) -> Vec<ModelInfo> {
        openai_account_fallback_models()
    }

    /// Discover the account's models from the Codex model list, falling back to
    /// the built-in catalog on any failure (FR-015, FR-016).
    async fn discover_models(&self) -> Result<Vec<ModelInfo>> {
        let stored_document = self.resolve_stored_document().await;
        let credential = match resolve_credential_for_request(
            stored_document.as_deref(),
            now_unix_secs(),
        )
        .await
        {
            Ok(credential) => credential,
            Err(error) => {
                tracing::warn!(
                    provider = OPENAI_ACCOUNT_PROVIDER_ID,
                    outcome = "fallback",
                    error = %error,
                    "OpenAI account credential resolution failed; using the built-in model catalog"
                );
                return Ok(openai_account_fallback_models());
            }
        };
        let base_url = self.resolve_discovery_base_url().await;
        Ok(discover_openai_account_models(&credential, base_url.as_deref()).await)
    }

    /// Creates a client for the ChatGPT Codex inference endpoint (FR-008).
    ///
    /// The credential arrives as the complete JSON document resolved by the
    /// agent (FR-007); the base URL is the configured `api.base_url` override
    /// when present (NFR-003), validated like every other provider endpoint.
    ///
    /// # Errors
    ///
    /// Returns an error when the credential document is malformed or cannot be
    /// used, naming `/provider` and the provider.
    async fn create_client(
        &self,
        api_key: &str,
        base_url: Option<&str>,
        _options: &HashMap<String, Value>,
    ) -> Result<Box<dyn LlmClient>> {
        let credential = OpenAiAccountCredential::from_json(api_key).with_context(|| {
            format!(
                "{OPENAI_ACCOUNT_DISPLAY_NAME} ({OPENAI_ACCOUNT_PROVIDER_ID}) credential is not \
                 usable; run /provider to sign in again"
            )
        })?;
        // ANTIPAT 3.6: register the credential material with the shared
        // redaction registry.
        codemason_types::sanitize::register_secret(api_key);
        codemason_types::sanitize::register_secret(&credential.access_token);
        codemason_types::sanitize::register_secret(&credential.refresh_token);
        codemason_types::sanitize::register_secret(&credential.id_token);
        let resolved_base = resolve_validated_base_url(
            OPENAI_ACCOUNT_PROVIDER_ID,
            base_url,
            OPENAI_ACCOUNT_CODEX_BASE_URL,
        );
        let client = CodexResponsesClient::new(credential, &resolved_base);
        tracing::info!(
            provider = OPENAI_ACCOUNT_PROVIDER_ID,
            responses_endpoint = %client.responses_url(),
            "provider initialized"
        );
        Ok(Box::new(client))
    }
}
