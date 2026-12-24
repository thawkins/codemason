//! Starting the pod of a sandbox, and reading how far it is (spec `k8sspec`
//! section 7.4).
//!
//! Every wait ends: with a running pod, a reason the cluster gives, or a time
//! limit. Depends on `k8s-openapi` and `tokio`.

use std::time::Duration;

use k8s_openapi::api::core::v1::{Pod, Secret};
use tokio::time::Instant;

use super::api::{ClusterApi, ClusterError};
use super::errors::{event_text, message_text};
use super::manifest::{
    CONTAINER, ENDED_AT_ANNOTATION, HASH_ANNOTATION, SandboxSpec, pod, secret, volume,
};
use crate::backend::ResolvedSecret;

/// How long the old pod may take to go and the new one to run, together.
const START_LIMIT: Duration = Duration::from_secs(300);

/// How often a pod is looked at while waiting for it.
pub(super) const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// How long the image may fail to pull before that is final. A registry can
/// fail for a moment.
const PULL_LIMIT: Duration = Duration::from_secs(30);

/// How long reading the events of a pod that did not start may take. They only
/// add to the message.
const EVENTS_LIMIT: Duration = Duration::from_secs(5);

/// Why a sandbox did not start.
#[derive(Debug, thiserror::Error)]
pub(super) enum StartError {
    /// A call to the cluster failed.
    #[error("{0}")]
    Cluster(#[from] ClusterError),
    /// Anything else, such as a pod that does not run.
    #[error("{0}")]
    Other(String),
}

/// Brings up the objects called `name` (spec 7.4, steps 3 to 6) and returns the
/// UID of the running pod.
///
/// A pod it made does not outlive a failure: the idle timeout is the pod's own
/// main process, so a pod that never runs would keep its resources for good.
/// Dropping the future skips that, so run it in a task of its own.
pub(super) async fn start_pod(
    cluster: &dyn ClusterApi,
    name: &str,
    spec: &SandboxSpec,
    secrets: &[ResolvedSecret],
) -> Result<String, StartError> {
    let deadline = Instant::now() + START_LIMIT;
    // Its storage may not be made before a pod uses it, so nothing waits here.
    match repeated(name, deadline, || cluster.volume(name)).await? {
        None => cluster.create_volume(&volume(spec)).await?,
        Some(claim) if claim.metadata.deletion_timestamp.is_some() => {
            let reason = "its old workspace is still being deleted";
            return Err(StartError::Other(reason.to_string()));
        }
        Some(claim) => {
            let annotations = claim.metadata.annotations.unwrap_or_default();
            if annotations.contains_key(ENDED_AT_ANNOTATION) {
                cluster.set_ended_at(name, None).await?;
            }
        }
    }

    let wanted = pod(spec);
    if let Some(old) = repeated(name, deadline, || cluster.pod(name)).await? {
        let uid = uid_of(&old)?;
        if is_running(&old)
            && hash_of(&old) == hash_of(&wanted)
            && has_values(cluster, name, spec, secrets, deadline).await?
        {
            return Ok(uid);
        }
        cluster.delete_pod(name, &uid).await?;
    }
    wait_until_gone(cluster, name, !secrets.is_empty(), deadline).await?;

    let made = match cluster.create_pod(&wanted).await {
        Ok(made) => made,
        Err(error) => {
            if matches!(
                error,
                ClusterError::Timeout(_) | ClusterError::Unreachable(_) | ClusterError::Unclear(_)
            ) {
                delete_unconfirmed(cluster, name, &wanted).await;
            }
            return Err(error.into());
        }
    };
    let uid = uid_of(&made)?;
    let secret = secret(spec, &uid, secrets);
    let run = async {
        if !secrets.is_empty() {
            cluster.create_secret(&secret).await?;
        }
        wait_until_running(cluster, name, &uid, deadline).await
    };
    if let Err(error) = run.await {
        let error = match error {
            // The events tell of the pod, not of a call that failed.
            error @ StartError::Cluster(_) => error,
            StartError::Other(reason) => {
                let event = last_event(cluster, name, &uid, &secret).await;
                StartError::Other(match event {
                    // The pod's own status may already give the same text.
                    Some((kind, text)) if !reason.contains(&text) => {
                        format!("{reason} (the cluster reported {kind}: {text})")
                    }
                    Some(_) | None => reason,
                })
            }
        };
        delete_failed(cluster, name, &uid).await;
        return Err(error);
    }
    tracing::info!(pod = %name, credentials = secrets.len(), "sandbox pod started");
    Ok(uid)
}

/// The reason and message of the newest warning about the pod, else of its newest
/// event. A failure to read them is only logged.
async fn last_event(
    cluster: &dyn ClusterApi,
    name: &str,
    uid: &str,
    secret: &Secret,
) -> Option<(String, String)> {
    let events = tokio::time::timeout(EVENTS_LIMIT, cluster.pod_events(name, uid))
        .await
        .unwrap_or(Err(ClusterError::Timeout(EVENTS_LIMIT.as_secs())));
    match events {
        Ok(events) => {
            let newest = events
                .into_iter()
                .max_by_key(|event| (event.warning, event.last_seen))?;
            Some((
                event_text(&newest.reason, secret),
                event_text(&newest.message, secret),
            ))
        }
        Err(error) => {
            tracing::debug!(pod = %name, %error, "cannot read the events of the pod");
            None
        }
    }
}

/// Deletes the pod of a failed start. Its own failure is only logged, because
/// the caller reports why the start failed.
async fn delete_failed(cluster: &dyn ClusterApi, name: &str, uid: &str) {
    if let Err(error) = cluster.delete_pod(name, uid).await {
        tracing::warn!(pod = %name, %error, "the pod of a failed start was not deleted");
    }
}

/// Deletes the pod that `create_pod` may have made although it failed. There was
/// none by this name before, so one that was made like `wanted` is ours.
async fn delete_unconfirmed(cluster: &dyn ClusterApi, name: &str, wanted: &Pod) {
    match cluster.pod(name).await {
        Ok(Some(pod)) if hash_of(&pod) == hash_of(wanted) => {
            if let Some(uid) = &pod.metadata.uid {
                delete_failed(cluster, name, uid).await;
            }
        }
        Ok(_) => {}
        Err(error) => {
            tracing::warn!(pod = %name, %error, "cannot tell whether a pod was created");
        }
    }
}

fn uid_of(pod: &Pod) -> Result<String, StartError> {
    let uid = pod.metadata.uid.clone();
    uid.ok_or_else(|| StartError::Other("the cluster returned a pod without a UID".to_string()))
}

/// The digest `pod` was made with.
fn hash_of(pod: &Pod) -> Option<&String> {
    pod.metadata.annotations.as_ref()?.get(HASH_ANNOTATION)
}

/// Whether `pod` runs and is not being deleted.
pub(super) fn is_running(pod: &Pod) -> bool {
    pod.metadata.deletion_timestamp.is_none() && matches!(progress(pod), Progress::Running)
}

/// Whether the pod was started with the values in `secrets`.
async fn has_values(
    cluster: &dyn ClusterApi,
    name: &str,
    spec: &SandboxSpec,
    secrets: &[ResolvedSecret],
    deadline: Instant,
) -> Result<bool, StartError> {
    if secrets.is_empty() {
        return Ok(true);
    }
    let wanted = secret(spec, "", secrets).data;
    let found = repeated(name, deadline, || cluster.secret(name)).await?;
    Ok(found.is_some_and(|found| found.data == wanted))
}

/// Whether `error` says nothing about the object that was read, so that reading
/// it again may work.
fn is_brief(error: &ClusterError) -> bool {
    match error {
        ClusterError::Unreachable(_)
        | ClusterError::Timeout(_)
        | ClusterError::Unclear(_)
        | ClusterError::Busy(_) => true,
        ClusterError::Config(_)
        | ClusterError::Denied(_)
        | ClusterError::Rejected(_)
        | ClusterError::NotStarted(_)
        | ClusterError::TooLong
        | ClusterError::OutcomeUnknown(_) => false,
    }
}

/// The result of `read`, which is called again after a brief error until
/// `deadline`. Only for calls that change nothing.
async fn repeated<T, F>(
    name: &str,
    deadline: Instant,
    read: impl Fn() -> F,
) -> Result<T, ClusterError>
where
    F: Future<Output = Result<T, ClusterError>>,
{
    loop {
        match read().await {
            Err(error) if is_brief(&error) && Instant::now() < deadline => {
                tracing::debug!(object = %name, %error, "reading again after a brief error");
                tokio::time::sleep(POLL_INTERVAL).await;
            }
            result => return result,
        }
    }
}

/// Waits until no pod is called `name`, and no secret when one is needed: the
/// cluster removes it some time after the pod that owns it.
async fn wait_until_gone(
    cluster: &dyn ClusterApi,
    name: &str,
    with_secret: bool,
    deadline: Instant,
) -> Result<(), StartError> {
    loop {
        let pod = repeated(name, deadline, || cluster.pod(name)).await?;
        let left = if pod.is_some() {
            "pod"
        } else if with_secret
            && repeated(name, deadline, || cluster.secret(name))
                .await?
                .is_some()
        {
            "secret"
        } else {
            return Ok(());
        };
        if Instant::now() >= deadline {
            let limit = START_LIMIT.as_secs();
            let reason = format!("the old {left} was not removed within {limit} s");
            return Err(StartError::Other(reason));
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Waits until the pod with `uid` runs. Fails at once when it never will, or
/// when the cluster refuses to show it. Any other failure to look at it says
/// nothing about the pod, so the wait goes on.
async fn wait_until_running(
    cluster: &dyn ClusterApi,
    name: &str,
    uid: &str,
    deadline: Instant,
) -> Result<(), StartError> {
    let mut pull_failing = None;
    loop {
        let reason = match cluster.pod(name).await {
            Ok(pod) => {
                let Some(pod) = pod.filter(|pod| pod.metadata.uid.as_deref() == Some(uid)) else {
                    return Err(StartError::Other("its pod was deleted".to_string()));
                };
                match progress(&pod) {
                    Progress::Running => return Ok(()),
                    Progress::Failed(reason) => return Err(StartError::Other(reason)),
                    Progress::PullFailing(reason) => {
                        let since = *pull_failing.get_or_insert_with(Instant::now);
                        if since.elapsed() >= PULL_LIMIT {
                            return Err(StartError::Other(reason));
                        }
                        reason
                    }
                    Progress::Waiting(reason) => {
                        pull_failing = None;
                        reason
                    }
                }
            }
            Err(error) if is_brief(&error) => {
                tracing::debug!(pod = %name, %error, "cannot look at the starting pod");
                error.to_string()
            }
            Err(error) => return Err(error.into()),
        };
        if Instant::now() >= deadline {
            let limit = START_LIMIT.as_secs();
            let reason = format!("its pod did not run within {limit} s: {reason}");
            return Err(StartError::Other(reason));
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// How far a pod is, with the cluster's reason where it does not run.
pub(super) enum Progress {
    /// The sandbox container runs.
    Running,
    /// It will never run.
    Failed(String),
    /// Its image cannot be pulled at the moment.
    PullFailing(String),
    /// It may still run.
    Waiting(String),
}

/// Reads the status of `pod`. Only the sandbox container counts: a cluster may
/// add others, and the phase is `Running` as soon as one of them runs.
pub(super) fn progress(pod: &Pod) -> Progress {
    let status = pod.status.clone().unwrap_or_default();
    let states = status.container_statuses.unwrap_or_default();
    let sandbox = states.into_iter().find(|status| status.name == CONTAINER);
    let state = sandbox.and_then(|status| status.state).unwrap_or_default();
    let ended = matches!(status.phase.as_deref(), Some("Succeeded" | "Failed"));
    if ended || state.terminated.is_some() {
        let (reason, message) = match state.terminated {
            Some(end) => (end.reason, end.message),
            None => (status.reason, status.message),
        };
        return Progress::Failed(format!("its pod ended: {}", reason_text(reason, message)));
    }
    if state.running.is_some() {
        return Progress::Running;
    }
    if let Some(waiting) = state.waiting {
        let reason = waiting.reason.clone().unwrap_or_default();
        let text = reason_text(waiting.reason, waiting.message);
        return match reason.as_str() {
            "InvalidImageName" | "CreateContainerError" => Progress::Failed(text),
            "ErrImagePull" | "ImagePullBackOff" => Progress::PullFailing(text),
            // Also `CreateContainerConfigError`: the secret comes after the pod.
            _ => Progress::Waiting(text),
        };
    }
    let conditions = status.conditions.unwrap_or_default();
    let unmet = conditions
        .into_iter()
        .find(|condition| condition.type_ == "PodScheduled" && condition.status == "False");
    Progress::Waiting(match unmet {
        Some(condition) => reason_text(condition.reason, condition.message),
        None => "no reason given".to_string(),
    })
}

/// The cluster's own `reason` and `message`, short and without credentials.
fn reason_text(reason: Option<String>, message: Option<String>) -> String {
    let parts = [reason, message].into_iter().flatten();
    let parts: Vec<String> = parts.filter(|part| !part.is_empty()).collect();
    if parts.is_empty() {
        return "no reason given".to_string();
    }
    message_text(&parts.join(": "), "", 0)
}
