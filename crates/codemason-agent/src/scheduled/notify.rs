//! Notifications about scheduled runs (spec `openhands` T-016; FR-013).
//!
//! When a run reaches a terminal state, or its workflow waits for an approval,
//! each configured dispatch target is notified with a provider-shaped JSON
//! payload. The supported kinds are `slack`, `github`, `linear`, `notion`, and
//! `webhook` (a generic JSON POST). Payload construction is pure
//! ([`payload_for`], [`waiting_payload_for`]) so it can be tested without a
//! network; [`dispatch_all`] performs the HTTP POSTs, and [`notify`] and
//! [`notify_waiting`] also log the ones that failed.
//!
//! A message about an approval holds the command that a person types to answer
//! it, and nothing that would let its receiver answer. It does not hold the text
//! of the approval, which can quote the output of steps.
//!
//! # Secret safety
//!
//! A target names the environment variable holding its bearer token
//! (`token_env`); [`resolve_token`] reads the value at dispatch time. A token
//! is never written to the run record, the payload, or a log line (FR-035). A
//! target with no resolvable URL (or, for a token-auth provider, no
//! `token_env`) is reported as inert rather than failing the batch.

use codemason_config::DispatchTarget;
use codemason_storage::{WaitKind, WaitingStep};
use codemason_types::strutil::short_prefix;
use codemason_types::{RunOutcome, ScheduledRun};
use serde_json::{Value, json};

/// How a run whose workflow waits for an approval is shown.
pub(super) const WAITING: &str = "waiting for approval";

/// The same of a run whose workflow waits for the answers to a form.
pub(super) const WAITING_FOR_ANSWER: &str = "waiting for an answer";

/// The outcome of one dispatch attempt (FR-013).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DispatchOutcome {
    /// The POST succeeded (2xx).
    Delivered {
        /// The target kind.
        kind: String,
    },
    /// The target declared no usable endpoint (or no token source), so nothing
    /// was sent.
    Inert {
        /// The target kind.
        kind: String,
        /// Why the target was skipped.
        reason: String,
    },
    /// The POST failed (transport error or non-2xx status).
    Failed {
        /// The target kind.
        kind: String,
        /// The failure description (never contains a token value).
        error: String,
    },
}

impl DispatchOutcome {
    /// Whether the dispatch was delivered.
    #[must_use]
    pub const fn is_delivered(&self) -> bool {
        matches!(self, Self::Delivered { .. })
    }
}

/// Resolve a target's bearer token from its named environment variable.
///
/// Returns `None` when the target names no variable, or the named variable is
/// absent or blank. The returned value is used only to build an `Authorization`
/// header and is never logged (FR-035).
#[must_use]
pub fn resolve_token(target: &DispatchTarget) -> Option<String> {
    let name = target.token_env.as_deref()?.trim();
    if name.is_empty() {
        return None;
    }
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

/// Build the provider-shaped JSON payload for a target kind (FR-013).
///
/// Provider-specific fields are populated from the target's `target` identifier
/// and the run's summary; an unknown kind falls back to the generic run JSON so
/// the notification still carries the run detail.
#[must_use]
pub fn payload_for(target: &DispatchTarget, run: &ScheduledRun) -> Value {
    let job_id = &run.job_id;
    let outcome = run.outcome.map(RunOutcome::as_str).unwrap_or("running");
    let summary = format!(
        "Scheduled job `{job_id}` run {run_id} ({trigger}) finished with outcome `{outcome}` \
         on backend `{backend}`",
        run_id = run.id,
        trigger = run.trigger,
        backend = run.backend,
    );
    // Shared by the `github` and `linear` providers, which use the same title.
    let title = format!("Scheduled job `{job_id}` run {outcome}");
    match target.kind_lower().as_str() {
        "slack" => json!({
            "channel": target.target,
            "text": summary,
        }),
        "github" => json!({
            "title": title,
            "body": format!(
                "{summary}\n\nRun id: {}\nTrigger: {}\nBackend: {}\nOutput: {}",
                run.id,
                run.trigger,
                run.backend,
                run.output_ref.as_deref().unwrap_or("(none)"),
            ),
        }),
        "linear" => json!({
            "title": title,
            "description": summary,
            "teamId": target.target,
        }),
        "notion" => json!({
            "parent": { "database_id": target.target },
            "properties": {
                "Name": { "title": [{ "text": { "content": format!("Scheduled job `{job_id}`") } }] },
                "Outcome": { "rich_text": [{ "text": { "content": outcome } }] },
                "Run": { "rich_text": [{ "text": { "content": run.id.clone() } }] },
            },
        }),
        // `webhook` and any unknown kind: send the generic run envelope.
        _ => json!({
            "job_id": job_id,
            "run_id": run.id,
            "trigger": run.trigger.as_str(),
            "outcome": outcome,
            "backend": run.backend,
            "output_ref": run.output_ref,
            "started_at": run.started_at.to_rfc3339(),
            "ended_at": run.ended_at.map(|t| t.to_rfc3339()),
        }),
    }
}

/// Build the provider-shaped JSON payload that tells a target of an approval.
///
/// # Arguments
///
/// * `target` - who is told; its kind gives the shape, as in [`payload_for`].
/// * `run` - the run of the job, linked to its workflow run.
/// * `waiting` - the approval or the form that waits in it.
/// * `name_step` - whether the command names the step, which it must when several
///   steps wait.
#[must_use]
pub fn waiting_payload_for(
    target: &DispatchTarget,
    run: &ScheduledRun,
    waiting: &WaitingStep,
    name_step: bool,
) -> Value {
    let (job_id, step) = (&run.job_id, &waiting.step);
    let workflow = run.workflow.as_deref().unwrap_or_default();
    let short = short_prefix(run.workflow_run_id.as_deref().unwrap_or_default(), 8);
    let (outcome, waits_for, verb) = match waiting.kind {
        WaitKind::Approval => (WAITING, "approval", "approve"),
        WaitKind::Answer => (WAITING_FOR_ANSWER, "an answer", "answer"),
    };
    let mut command = format!("cdmn workflow {verb} {short}");
    if name_step {
        command.push(' ');
        command.push_str(step);
    }
    let title = format!("Scheduled job `{job_id}` waits for {waits_for}");
    let summary = format!(
        "{title}: workflow `{workflow}`, step `{step}`, run {short}. To {verb}: `{command}`"
    );
    match target.kind_lower().as_str() {
        "slack" => json!({
            "channel": target.target,
            "text": summary,
        }),
        "github" => json!({
            "title": title,
            "body": summary,
        }),
        "linear" => json!({
            "title": title,
            "description": summary,
            "teamId": target.target,
        }),
        // Only the properties of `payload_for`: the database refuses a page with
        // one that it does not have.
        "notion" => json!({
            "parent": { "database_id": target.target },
            "properties": {
                "Name": { "title": [{ "text": { "content": format!("Scheduled job `{job_id}`") } }] },
                "Outcome": { "rich_text": [{ "text": { "content": outcome } }] },
                "Run": { "rich_text": [{ "text": { "content": run.id.clone() } }] },
            },
            "children": [{
                "object": "block",
                "type": "paragraph",
                "paragraph": { "rich_text": [{ "text": { "content": summary } }] },
            }],
        }),
        // `webhook` and any unknown kind.
        _ => json!({
            "job_id": job_id,
            "run_id": run.id,
            "trigger": run.trigger.as_str(),
            "outcome": outcome,
            "backend": run.backend,
            "started_at": run.started_at.to_rfc3339(),
            "workflow": workflow,
            "workflow_run": short,
            "step": step,
            "command": command,
        }),
    }
}

/// The endpoint a target posts to, or `None` when it is inert.
#[must_use]
pub fn endpoint_for(target: &DispatchTarget) -> Option<String> {
    target
        .url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(str::to_string)
}

/// Dispatch the run to every configured target (FR-013).
///
/// Each target is POSTed its provider-shaped payload independently; one target's
/// failure does not abort the batch. Returns one outcome per target, in order. The
/// POSTs run concurrently over one shared client, so a slow target does not delay
/// the others and connection pooling is reused across the batch.
pub async fn dispatch_all(targets: &[DispatchTarget], run: &ScheduledRun) -> Vec<DispatchOutcome> {
    dispatch_each(targets, |target| payload_for(target, run)).await
}

/// [`dispatch_all`] with the payload that `payload` builds for each target.
async fn dispatch_each(
    targets: &[DispatchTarget],
    payload: impl Fn(&DispatchTarget) -> Value + Send + Sync,
) -> Vec<DispatchOutcome> {
    if targets.is_empty() {
        return Vec::new();
    }
    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
    {
        Ok(client) => Some(client),
        Err(e) => {
            let reason = format!("could not build HTTP client: {e}");
            return targets
                .iter()
                .map(|target| DispatchOutcome::Failed {
                    kind: target.kind_lower(),
                    error: reason.clone(),
                })
                .collect();
        }
    };
    futures::future::join_all(
        targets
            .iter()
            .map(|target| dispatch_one(client.as_ref(), target, &payload)),
    )
    .await
}

/// Notifies every target about `run` and logs the ones that got nothing.
pub async fn notify(targets: &[DispatchTarget], run: &ScheduledRun) {
    log_failures(run, dispatch_all(targets, run).await);
}

/// Tells every target that the step `waiting` waits in `run`, and logs the
/// ones that got nothing. See [`waiting_payload_for`].
pub async fn notify_waiting(
    targets: &[DispatchTarget],
    run: &ScheduledRun,
    waiting: &WaitingStep,
    name_step: bool,
) {
    let payload = |target: &DispatchTarget| waiting_payload_for(target, run, waiting, name_step);
    log_failures(run, dispatch_each(targets, payload).await);
}

/// Logs the targets that got no notification about `run`.
fn log_failures(run: &ScheduledRun, outcomes: Vec<DispatchOutcome>) {
    for outcome in outcomes {
        match outcome {
            DispatchOutcome::Delivered { .. } => {}
            DispatchOutcome::Inert { kind, reason } => {
                tracing::debug!(job = %run.job_id, %kind, %reason, "notification target is inert");
            }
            DispatchOutcome::Failed { kind, error } => {
                tracing::warn!(job = %run.job_id, %kind, %error, "notification failed");
            }
        }
    }
}

/// Send one target what `payload` builds for it, over the shared `client`.
async fn dispatch_one(
    client: Option<&reqwest::Client>,
    target: &DispatchTarget,
    payload: impl Fn(&DispatchTarget) -> Value + Send + Sync,
) -> DispatchOutcome {
    let kind = target.kind_lower();
    let Some(url) = endpoint_for(target) else {
        return DispatchOutcome::Inert {
            kind,
            reason: "no `url` configured".to_string(),
        };
    };
    let Some(client) = client else {
        return DispatchOutcome::Failed {
            kind,
            error: "could not build HTTP client".to_string(),
        };
    };
    let mut request = client.post(&url).json(&payload(target));
    if let Some(token) = resolve_token(target) {
        request = request.bearer_auth(token);
    }
    match request.send().await {
        Ok(response) if response.status().is_success() => DispatchOutcome::Delivered { kind },
        Ok(response) => DispatchOutcome::Failed {
            kind,
            error: format!("endpoint returned HTTP {}", response.status().as_u16()),
        },
        Err(e) => DispatchOutcome::Failed {
            kind,
            // The URL is left out: a chat webhook carries its secret in the path.
            error: format!("request failed: {}", e.without_url()),
        },
    }
}
