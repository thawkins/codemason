//! What the errors of the cluster client say (spec `k8sspec` sections 9 and 10).
//!
//! Turns the errors of `kube` and the answers of the cluster into
//! [`ClusterError`], without a credential in any text. Depends on `kube` and
//! `k8s-openapi`.

use base64::Engine as _;
use k8s_openapi::api::core::v1::Secret;
use kube::client::{AuthError, UpgradeConnectionError};
use kube::config::{KubeconfigError, LoadDataError};
use kube::core::response::StatusSummary;

use codemason_types::sanitize::redact_secrets;

use super::api::ClusterError;

/// Characters of a message from the cluster that are passed on. A proxy may
/// answer with a whole page.
const MAX_MESSAGE_CHARS: usize = 1000;

/// Characters of an event's message that are passed on.
const MAX_EVENT_CHARS: usize = 300;

/// Never names the proxy: its address may hold a password.
pub(super) const PROXY_UNSUPPORTED: &str = "the proxy for the cluster cannot be used: only HTTP \
     proxies work, with an address that starts with `http://`. It is set by `proxy-url` in the \
     kubeconfig, or else by HTTPS_PROXY or https_proxy";

/// Says no more, because the cause quotes the credential.
pub(super) const LOGIN_UNUSABLE: &str = "the login in the kubeconfig cannot be used";

/// How `hyper-util` words a proxy's answer 407. Its type is not public.
const PROXY_REFUSED_LOGIN: &str = "tunnel error: proxy authorization required";

/// Says that a proxy refused the login in its address, when it did. The request
/// never reached the cluster. Sending the login again and again could lock the
/// account, so this must not count as a brief loss of the connection.
fn proxy_refusal(error: &kube::Error) -> Option<ClusterError> {
    let refused = causes(error).any(|cause| cause.to_string() == PROXY_REFUSED_LOGIN);
    refused.then(|| ClusterError::Denied("the proxy in front of it refused the login".to_string()))
}

/// The failure of a request other than starting a command.
pub(super) fn request_error(error: &kube::Error) -> ClusterError {
    if let Some(refusal) = proxy_refusal(error) {
        return refusal;
    }
    if let Some(login) = find::<AuthError>(error) {
        return ClusterError::Denied(login_text(login));
    }
    match error {
        kube::Error::Api(status) => api_error(status),
        kube::Error::Service(_) | kube::Error::HyperError(_) => {
            ClusterError::Unreachable(connection_text(error))
        }
        kube::Error::BuildRequest(_) => {
            ClusterError::Rejected("the request is not valid".to_string())
        }
        // Parse errors quote the answer.
        _ => unreadable_answer(),
    }
}

/// The cluster answered, but not with anything that tells what it did.
pub(super) fn unreadable_answer() -> ClusterError {
    ClusterError::Unclear("its answer could not be read".to_string())
}

/// The error in `body`, answered with HTTP `code`.
pub(super) fn error_answer(code: u16, body: &[u8]) -> kube::core::Status {
    let mut status = serde_json::from_slice(body).unwrap_or_else(|_| {
        // Not from the cluster itself, but from something in between.
        kube::core::Status::failure(&String::from_utf8_lossy(body), "")
    });
    status.code = code;
    status
}

/// Whether the cluster itself says that the object is not there. A 404 without that
/// reason is from something in between, such as a gateway without a route, and says
/// nothing about the object.
pub(super) fn is_gone(status: &kube::core::Status) -> bool {
    status.code == 404 && status.reason == "NotFound"
}

/// An error answer from the cluster.
pub(super) fn api_error(status: &kube::core::Status) -> ClusterError {
    let text = message_text(&status.message, &status.reason, status.code);
    match status.code {
        401 | 403 => ClusterError::Denied(text),
        429 => ClusterError::Busy(text),
        404 if !is_gone(status) => ClusterError::Unclear(text),
        // From a gateway, which may have lost the cluster's own answer.
        502 | 504 => ClusterError::Unreachable(text),
        // Also from the cluster itself, whose storage may have timed out after
        // it kept the object.
        500.. => ClusterError::Unclear(text),
        _ => ClusterError::Rejected(text),
    }
}

/// The failure to start a command. It is [`ClusterError::NotStarted`] or
/// [`ClusterError::TooLong`] only when the request was never sent or the cluster
/// itself refused it, and [`ClusterError::Denied`] when a proxy refused the login.
pub(super) fn start_error(error: &kube::Error) -> ClusterError {
    if let Some(refusal) = proxy_refusal(error) {
        return refusal;
    }
    if let Some(login) = find::<AuthError>(error) {
        return ClusterError::NotStarted(login_text(login));
    }
    match error {
        kube::Error::Api(status) => {
            let text = message_text(&status.message, &status.reason, status.code);
            // `kube` also makes a status from the answer of a gateway, which
            // may have lost the cluster's own after the command began.
            // Other JSON parses as a status too, but lacks "Failure" or a code.
            let is_status = status.status == Some(StatusSummary::Failure) && status.code >= 400;
            let from_cluster = is_status && status.reason != "Failed to parse error data";
            match status.code {
                502 | 504 => ClusterError::OutcomeUnknown(text),
                400..=499 if is_status => ClusterError::NotStarted(text),
                _ if from_cluster => ClusterError::NotStarted(text),
                _ => ClusterError::OutcomeUnknown(text),
            }
        }
        kube::Error::UpgradeConnection(UpgradeConnectionError::ProtocolSwitch(code)) => {
            ClusterError::NotStarted(format!("the server does not run commands (HTTP {code})"))
        }
        // The script is part of the address, whose length is limited.
        kube::Error::BuildRequest(_) => ClusterError::TooLong,
        kube::Error::Service(_) => {
            let text = connection_text(error);
            // How `hyper` words a failure to connect; its type is not public
            // through `kube`. Other wording only makes the answer cautious.
            if text.starts_with("client error (Connect)") {
                ClusterError::NotStarted(text)
            } else {
                ClusterError::OutcomeUnknown(text)
            }
        }
        _ => ClusterError::OutcomeUnknown("the connection was lost as it started".to_string()),
    }
}

/// The failure to build a client.
pub(super) fn client_error(error: &kube::Error) -> ClusterError {
    if let Some(login) = find::<AuthError>(error) {
        return ClusterError::Denied(login_text(login));
    }
    ClusterError::Config(match error {
        kube::Error::InferKubeconfig(error) => config_text(error),
        // These errors quote the file's contents.
        kube::Error::RustlsTls(_) => {
            "a certificate or key in the kubeconfig cannot be used".to_string()
        }
        _ => "the kubeconfig cannot be used".to_string(),
    })
}

/// What `error` says about the kubeconfig, without quoting its contents.
pub(super) fn config_text(error: &KubeconfigError) -> String {
    match error {
        KubeconfigError::ReadConfig(error, _) => error.to_string(),
        KubeconfigError::LoadContext(_) => "there is no such context".to_string(),
        KubeconfigError::LoadClusterOfContext(name) => format!("there is no cluster `{name}`"),
        KubeconfigError::MissingClusterUrl => "its cluster has no `server`".to_string(),
        KubeconfigError::ParseClusterUrl(_) => "its `server` is not a valid URL".to_string(),
        KubeconfigError::ParseProxyUrl(_) => PROXY_UNSUPPORTED.to_string(),
        // Its cause quotes the variable.
        KubeconfigError::ParseNoProxy(_) => {
            "NO_PROXY or no_proxy is not a list of hosts and IP addresses, separated by single \
             commas"
                .to_string()
        }
        KubeconfigError::KindMismatch | KubeconfigError::ApiVersionMismatch => error.to_string(),
        KubeconfigError::LoadCertificateAuthority(error)
        | KubeconfigError::LoadClientCertificate(error)
        | KubeconfigError::LoadClientKey(error) => match error {
            LoadDataError::ReadFile(error, file) => format!("{}: {error}", file.display()),
            LoadDataError::DecodeBase64(_) | LoadDataError::NoBase64DataOrFile => {
                "a certificate or key is missing or not valid base64".to_string()
            }
        },
        KubeconfigError::ParseCertificates(_) => {
            "the certificate authority is not valid PEM".to_string()
        }
        // Parse errors quote the line.
        _ => "it is not a valid kubeconfig".to_string(),
    }
}

/// What `error` says about the login, without what a login program printed.
fn login_text(error: &AuthError) -> String {
    match error {
        AuthError::AuthExecRun { cmd, out } => format!(
            "the login program `{cmd}` failed ({}); run it in a terminal to see why",
            out.status
        ),
        AuthError::AuthExecStart(error) => format!("the login program did not start: {error}"),
        AuthError::ReadTokenFile(error, file) => format!("{}: {error}", file.display()),
        AuthError::AuthExecParse(_) | AuthError::ExecPluginFailed => {
            "the login program printed no valid credential".to_string()
        }
        _ => LOGIN_UNUSABLE.to_string(),
    }
}

/// A failed connection with its causes, such as "connection refused".
fn connection_text(error: &kube::Error) -> String {
    let causes: Vec<String> = causes(error).map(ToString::to_string).collect();
    causes.join(": ")
}

/// The errors that led to `error`, the nearest first.
fn causes(error: &kube::Error) -> impl Iterator<Item = &(dyn std::error::Error + 'static)> {
    std::iter::successors(std::error::Error::source(error), |cause| cause.source())
}

/// The first cause of `error` that is an `E`.
fn find<E: std::error::Error + 'static>(error: &kube::Error) -> Option<&E> {
    causes(error).find_map(|cause| cause.downcast_ref::<E>())
}

/// The most telling part of an error answer, short and without credentials.
pub(super) fn message_text(message: &str, reason: &str, code: u16) -> String {
    let text = match (message.trim(), reason) {
        ("", "") => format!("HTTP {code}"),
        ("", reason) => reason.to_string(),
        (message, _) => message.to_string(),
    };
    redact_secrets(&text)
        .chars()
        .take(MAX_MESSAGE_CHARS)
        .collect()
}

/// Text of an event, which anything in the cluster may have written: one line,
/// short, and without the values of `secret` or other credentials.
pub(super) fn event_text(text: &str, secret: &Secret) -> String {
    let text = redact_secrets(&without_values(text, secret)).replace(char::is_control, " ");
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").chars().take(MAX_EVENT_CHARS).collect()
}

/// `message` without the values of `secret`, plain or as they were sent.
pub(super) fn without_values(message: &str, secret: &Secret) -> String {
    let mut message = message.to_string();
    for value in secret.data.iter().flat_map(|data| data.values()) {
        if value.0.is_empty() {
            continue;
        }
        let sent = base64::engine::general_purpose::STANDARD.encode(&value.0);
        message = message.replace(&sent, "[REDACTED]");
        if let Ok(plain) = std::str::from_utf8(&value.0) {
            message = message.replace(plain, "[REDACTED]");
        }
    }
    message
}
