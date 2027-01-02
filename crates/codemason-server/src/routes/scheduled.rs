//! Scheduled jobs over HTTP, for the jobs of the config only (spec `openhands`
//! T-016; FR-013, FR-018).
//!
//! Two surfaces:
//!
//! - **Webhook** (FR-013): `POST /scheduled/{id}/webhook` accepts a JSON (or
//!   plain text) payload from an external system, starts a run of the named job
//!   with the payload supplied as prompt context, and returns `200 OK` with the
//!   new run id, or `409` while the last run of a workflow is unfinished. The
//!   route is **public** (like `/health`) because an external system such as a
//!   GitHub webhook has no bearer token. An agent runs through the same
//!   permission-checked loop as in any other turn, in the backend that the job
//!   names (FR-033); a workflow runs in the backend of the job's folder.
//! - **Jobs and runs** (FR-018): `GET /scheduled` lists the jobs, their
//!   next-due times and whether they run or wait for an approval;
//!   `GET /scheduled/runs/{id}` lists a job's runs and how each stands now;
//!   `POST /scheduled/{id}/run` starts a manual run. These are authenticated
//!   like the rest of the REST API.
//!
//! Every route asks the process's one job engine, [`AppState::job_engine`]. Its
//! config decides which jobs there are, not [`AppState::config`].

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};

use codemason_agent::scheduled::backend::{UnknownBackend, backend_descriptor};
use codemason_agent::scheduled::{JobDefinition, StartError};
use codemason_types::ScheduledRun;

use super::{
    AppState, bearer_token, check_rate_limit, constant_time_eq, error_response,
    internal_error_response, serialize_response,
};

/// The public webhook route (FR-013).
///
/// Registered on the outer router (like `/health`) so an external system can
/// reach it without a bearer token.
pub fn scheduled_webhook_routes() -> Router<AppState> {
    Router::new().route("/scheduled/{id}/webhook", post(webhook_ingest))
}

/// The authenticated routes for jobs and their runs (FR-018).
///
/// Registered on the auth-protected sub-router so listing jobs and runs
/// requires the native bearer token.
pub fn scheduled_routes() -> Router<AppState> {
    Router::new()
        .route("/scheduled", get(list_jobs))
        .route("/scheduled/runs/{id}", get(list_runs))
        .route("/scheduled/{id}/run", post(run_now))
}

/// The working directory for a run: the project root the server
/// state was built for, the parent of `AppState::research_root` (as SEC-002
/// already treats it).
///
/// RS-08: this used the process's current directory, but `/webapi` builds the
/// state from the session's directory, which changes when another project's
/// session is resumed while the process directory does not; a webhook then ran
/// in the launch directory instead of the project.
#[doc(hidden)]
#[must_use]
pub fn working_dir(state: &AppState) -> std::path::PathBuf {
    state
        .research_root
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| ".".into()))
}

/// A backend-config descriptor for a backend label (FR-033). Exposed for
/// diagnostics and tests.
///
/// # Errors
///
/// As [`backend_descriptor`]: the label selects no usable backend.
pub fn descriptor_for(
    config: &codemason_config::Config,
    label: &str,
) -> Result<codemason_config::BackendConfig, UnknownBackend> {
    backend_descriptor(config, label)
}

/// Render a webhook payload as prompt context: the raw JSON (or text) body,
/// which may be empty.
fn payload_text(body: &Bytes) -> String {
    let text = String::from_utf8_lossy(body);
    let trimmed = text.trim();
    // Re-serialise valid JSON compactly so the model sees a stable shape; a
    // non-JSON body is passed through verbatim.
    match serde_json::from_str::<Value>(trimmed) {
        Ok(value) => serde_json::to_string(&value).unwrap_or_else(|_| trimmed.to_string()),
        Err(_) => trimmed.to_string(),
    }
}

/// `POST /scheduled/{id}/webhook` - the webhook (FR-013).
///
/// SEC-061: the route is mounted on the unauthenticated outer router (an
/// external system such as a GitHub webhook has no server bearer token), so it
/// shares the process-wide rate limiter under a per-job `"webhook:{id}"` key
/// (RS-07) and requires the job's own secret
/// ([`webhook_secret_refusal`]). Without it, any web page could start an agent
/// run with a CORS "simple request".
async fn webhook_ingest(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    // RS-07: one bucket per job id, so flooding one id cannot lock every other
    // job's webhook out.
    if let Some(rate_limited) = check_rate_limit(&state, &format!("webhook:{id}")).await {
        return rate_limited.into_response();
    }
    let engine = &state.job_engine;
    // RS-07: the credential check runs before the existence check, and an
    // unknown id (or jobs switched off) is refused exactly like a wrong
    // credential, so the public route cannot enumerate job ids.
    let Some(definition) = engine
        .definition(&id)
        .filter(|_| engine.config().is_enabled())
    else {
        return invalid_webhook_credential();
    };
    let secret_env = definition.webhook_secret_env.clone();
    if let Some(refusal) = webhook_secret_refusal(&id, secret_env.as_deref(), &headers, &body) {
        return refusal;
    }
    let mut payload = payload_text(&body);
    // An agent is told; in the inputs of a workflow nothing is put.
    if payload.is_empty() && definition.workflow.is_none() {
        payload = "(empty payload)".to_string();
    }
    let folder = working_dir(&state);
    match engine.run_webhook(&id, &folder, &payload).await {
        Ok(run) => accepted_run(&run),
        Err(e) => refused_start(e),
    }
}

/// Refuse a webhook request that does not carry the job's secret:
/// returns the refusal response, or `None` when the request may proceed.
///
/// The secret is read from the environment variable `secret_env` names. The
/// request must send either `Authorization: Bearer <secret>` or a GitHub-style
/// `X-Hub-Signature-256: sha256=<hex HMAC-SHA256 of the raw body>`; both are
/// compared in constant time. A job without a configured, non-empty
/// secret accepts no webhook at all (`403`); a missing or wrong credential is
/// `401`.
fn webhook_secret_refusal(
    id: &str,
    secret_env: Option<&str>,
    headers: &HeaderMap,
    body: &[u8],
) -> Option<Response> {
    let secret = secret_env
        .and_then(|name| std::env::var(name).ok())
        .filter(|value| !value.is_empty());
    let Some(secret) = secret else {
        return Some(
            error_response(
                StatusCode::FORBIDDEN,
                format!(
                    "job `{id}` has no webhook secret configured; set `webhook_secret_env` \
                 to the name of an environment variable holding one"
                ),
            )
            .into_response(),
        );
    };
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    let bearer_ok = header("authorization")
        .and_then(bearer_token)
        .is_some_and(|token| constant_time_eq(token, &secret));
    let signature_ok = header("x-hub-signature-256")
        .and_then(|v| v.strip_prefix("sha256="))
        .zip(hmac_sha256_hex(&secret, body))
        .is_some_and(|(sent, expected)| constant_time_eq(&sent.to_ascii_lowercase(), &expected));
    if bearer_ok || signature_ok {
        None
    } else {
        Some(invalid_webhook_credential())
    }
}

/// The uniform `401` webhook refusal: a missing or wrong credential, and
/// (RS-07) an unknown job id, all answer with this same response.
fn invalid_webhook_credential() -> Response {
    error_response(
        StatusCode::UNAUTHORIZED,
        "invalid or missing webhook credential",
    )
    .into_response()
}

/// Lower-case hex HMAC-SHA256 of `body` keyed with `secret`, or `None` if
/// the MAC cannot be built (HMAC takes any key length, so not in practice);
/// the caller then rejects the signature.
fn hmac_sha256_hex(secret: &str, body: &[u8]) -> Option<String> {
    use hmac::{KeyInit as _, Mac as _};
    use std::fmt::Write as _;
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()).ok()?;
    mac.update(body);
    Some(
        mac.finalize()
            .into_bytes()
            .iter()
            .fold(String::with_capacity(64), |mut out, byte| {
                // INTENTIONAL: writing to a String cannot fail.
                let _ = write!(out, "{byte:02x}");
                out
            }),
    )
}

/// The answer for a run that was not started (FR-013, FR-018).
fn refused_start(error: StartError) -> Response {
    let (status, message) = match error {
        StartError::Disabled => (
            StatusCode::SERVICE_UNAVAILABLE,
            "scheduled jobs are switched off".to_string(),
        ),
        StartError::UnknownJob(id) => (StatusCode::NOT_FOUND, format!("no enabled job `{id}`")),
        StartError::AlreadyRunning(id) => (
            StatusCode::CONFLICT,
            format!("job `{id}` is already running"),
        ),
        e @ (StartError::WaitsForApproval(_) | StartError::WaitsForAnswer(_)) => {
            (StatusCode::CONFLICT, e.to_string())
        }
        StartError::Refused(reason) => (StatusCode::CONFLICT, reason),
        StartError::Name(e) => (StatusCode::NOT_FOUND, e.to_string()),
        StartError::Storage(e) => {
            return internal_error_response("scheduled run", e).into_response();
        }
    };
    error_response(status, message).into_response()
}

/// The `200 OK` answer naming the started run (FR-013, FR-018).
fn accepted_run(run: &ScheduledRun) -> Response {
    (
        StatusCode::OK,
        Json(json!({
            "run_id": run.id,
            "job_id": run.job_id,
            "trigger": run.trigger.as_str(),
            "backend": run.backend,
        })),
    )
        .into_response()
}

/// `GET /scheduled` - list the jobs of the config (FR-014, FR-018), not the
/// jobs of the app.
async fn list_jobs(State(state): State<AppState>) -> Response {
    let jobs = match state.job_engine.config_jobs().await {
        Ok(jobs) => jobs,
        Err(e) => return internal_error_response("scheduled job list", e).into_response(),
    };
    let rows: Vec<Value> = jobs
        .iter()
        .filter_map(|job| match &job.definition {
            JobDefinition::Config(def) => Some((job, def)),
            JobDefinition::App(_) => None,
        })
        .map(|(job, def)| {
            json!({
                "id": def.id,
                "name": def.display_name(),
                "trigger": def.trigger.label(),
                "schedule": def.trigger.schedule(),
                "backend": job.backend,
                "enabled": def.enabled,
                "next_due": job.upcoming().map(|due| due.to_rfc3339()),
                "running": job.running,
                "waiting": job.waiting,
                "waits_for_answer": job.waits_for_answer,
            })
        })
        .collect();
    serialize_response(&rows, "scheduled job list").into_response()
}

/// `GET /scheduled/runs/{id}` - a job's runs, newest first (FR-018).
async fn list_runs(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    match state.job_engine.list_runs(&id, 100).await {
        Ok(runs) => serialize_response(&runs, "scheduled runs").into_response(),
        Err(e) => internal_error_response("scheduled runs", e).into_response(),
    }
}

/// `POST /scheduled/{id}/run` - start a manual run (FR-018).
async fn run_now(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let folder = working_dir(&state);
    match state.job_engine.run_manual(&id, &folder).await {
        Ok(run) => accepted_run(&run),
        Err(e) => refused_start(e),
    }
}
