//! Drift watcher: the client for the local Laya server (spec `driftwatch`).
//!
//! Laya runs on the user's machine, so this client ignores the proxy
//! environment variables and never follows a redirect.

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use reqwest::{Client, Response, redirect};
use serde_json::{Value, json};

use super::{DriftAnswers, questions};

/// How long one check may take before it counts as failed (FR-008).
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the health request may take.
const HEALTH_TIMEOUT: Duration = Duration::from_secs(2);
/// Most bytes read from any reply.
const MAX_BODY_BYTES: usize = 64 * 1024;
/// Most characters of the server's message kept in an error.
const MAX_MESSAGE_CHARS: usize = 300;

/// A parsed reply from Laya.
#[derive(Debug, Clone, PartialEq)]
pub struct DriftReply {
    /// The four probabilities the drift score is computed from.
    pub answers: DriftAnswers,
    /// The numbers codemason understands, rebuilt from the reply for storage.
    /// Holds no text from the server.
    pub vetted: Value,
}

/// Builds a client that goes straight to the server: no proxy, no redirects.
fn http_client(timeout: Duration) -> Result<Client> {
    Client::builder()
        .no_proxy()
        .redirect(redirect::Policy::none())
        .timeout(timeout)
        .build()
        .context("failed to build the Laya HTTP client")
}

/// Describes a transport failure; a timeout says so.
fn transport_error(err: reqwest::Error, what: &str, timeout: Duration) -> anyhow::Error {
    if err.is_timeout() {
        anyhow!("{what} timed out after {}s", timeout.as_secs_f64())
    } else {
        anyhow::Error::new(err).context(format!("{what} failed"))
    }
}

/// Reads at most 64 KiB of the body; the flag says whether more was left.
async fn read_capped(
    mut response: Response,
    what: &str,
    timeout: Duration,
) -> Result<(Vec<u8>, bool)> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| transport_error(e, what, timeout))?
    {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_BODY_BYTES {
            body.truncate(MAX_BODY_BYTES);
            return Ok((body, true));
        }
    }
    Ok((body, false))
}

/// The server's message in an error body: `error.message` or `detail`.
fn server_message(body: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let message = value
        .pointer("/error/message")
        .or_else(|| value.get("detail"))?
        .as_str()?;
    Some(message.chars().take(MAX_MESSAGE_CHARS).collect())
}

/// Sends the request and returns the body of a 200 reply as JSON.
async fn exchange(
    request: reqwest::RequestBuilder,
    what: &str,
    timeout: Duration,
) -> Result<Value> {
    let response = request
        .send()
        .await
        .map_err(|e| transport_error(e, what, timeout))?;
    let status = response.status();
    let (body, truncated) = read_capped(response, what, timeout).await?;
    if status != reqwest::StatusCode::OK {
        return Err(match server_message(&body) {
            Some(message) => anyhow!("{what} returned HTTP {}: {message}", status.as_u16()),
            None => anyhow!("{what} returned HTTP {}", status.as_u16()),
        });
    }
    if truncated {
        bail!("{what} reply is larger than 64 KiB");
    }
    serde_json::from_slice(&body).with_context(|| format!("{what} reply is not valid JSON"))
}

/// A probability at `pointer`: present, finite and within 0 to 1.
fn probability(answers: &Value, pointer: &str) -> Result<f64> {
    let value = answers
        .pointer(pointer)
        .and_then(Value::as_f64)
        .ok_or_else(|| anyhow!("Laya reply has no number at answers{pointer}"))?;
    if !value.is_finite() || !(0.0..=1.0).contains(&value) {
        bail!("Laya reply has {value} at answers{pointer}, outside 0 to 1");
    }
    Ok(value)
}

fn parse_reply(body: &Value) -> Result<DriftReply> {
    let raw = body
        .get("answers")
        .ok_or_else(|| anyhow!("Laya reply has no answers"))?;
    let answers = DriftAnswers {
        on_task: probability(raw, "/on_task/noul")?,
        out_of_scope: probability(raw, "/out_of_scope/noul")?,
        repeating: probability(raw, "/progress/probabilities/repeating")?,
        stuck: probability(raw, "/progress/probabilities/stuck")?,
    };
    let mut progress = serde_json::Map::new();
    for name in ["progressing", "exploring", "repeating", "stuck"] {
        // The score does not need the first two, so they may be missing.
        if let Ok(value) = probability(raw, &format!("/progress/probabilities/{name}")) {
            progress.insert(name.to_string(), json!(value));
        }
    }
    let vetted = json!({
        "on_task": answers.on_task,
        "out_of_scope": answers.out_of_scope,
        "progress": progress,
    });
    Ok(DriftReply { answers, vetted })
}

/// Asks Laya the drift questions about `state`.
///
/// Fails on a transport error, a timeout, a non-200 status (the error holds
/// the status and the server's message), or an answer that is missing or
/// outside 0 to 1.
pub async fn ask(
    base_url: &str,
    model: &str,
    state: &str,
    timeout: Duration,
) -> Result<DriftReply> {
    let client = http_client(timeout)?;
    let body = json!({"model": model, "state": state, "questions": questions()});
    let request = client.post(format!("{base_url}/v1/systemone")).json(&body);
    parse_reply(&exchange(request, "Laya check", timeout).await?)
}

/// Returns the name of the model the server has loaded (`GET /health`).
pub async fn loaded_model(base_url: &str) -> Result<String> {
    let client = http_client(HEALTH_TIMEOUT)?;
    let request = client.get(format!("{base_url}/health"));
    let body = exchange(request, "Laya health check", HEALTH_TIMEOUT).await?;
    body.get("model")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| anyhow!("Laya health reply has no model"))
}
