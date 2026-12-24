//! The Kubernetes cluster client without a cluster: reading a kubeconfig, what
//! errors say, how a command's streams and result are handled, and the
//! in-memory cluster (spec `k8sspec` sections 7.1, 7.5, 9 and 10).
//!
//! `test_kubernetes_live.rs` holds the tests that need a real cluster.

#![allow(unsafe_code)] // `std::env::set_var` is unsafe in edition 2024.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use chrono::{TimeZone as _, Utc};
use codemason_agent::backend::kubernetes::fake::FakeCluster;
use codemason_agent::backend::kubernetes::{
    ClusterApi, ClusterError, SandboxSpec, check_config, client_config, connect, exchange,
    exit_code, pod, secret, selector, volume,
};
use codemason_agent::backend::{ResolvedSecret, SandboxCommand, SandboxOutput};
use codemason_config::KubernetesBackendConfig;
use codemason_types::panic_guard;
use k8s_openapi::api::core::v1::PodStatus;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::Status;
use serde_json::json;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TOKEN: &str = "s3cr3t-token";
/// Ends a test that would otherwise wait forever.
const HANG: Duration = Duration::from_secs(20);

/// Holds the environment lock with no proxy set, so that the machine's own
/// proxy does not decide a test, and puts every variable back when dropped.
pub struct Env {
    saved: Vec<(&'static str, Option<OsString>)>,
    _lock: MutexGuard<'static, ()>,
}

impl Env {
    /// Sets each variable to its value, or removes it.
    pub fn with(values: &[(&'static str, Option<&OsStr>)]) -> Self {
        let lock = crate::global_env_lock();
        let values = [&[("HTTPS_PROXY", None), ("https_proxy", None)], values].concat();
        let saved = values
            .iter()
            .map(|(name, _)| (*name, std::env::var_os(name)));
        let env = Self {
            saved: saved.collect(),
            _lock: lock,
        };
        for (name, value) in values {
            set_or_remove(name, value);
        }
        env
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        for (name, value) in &self.saved {
            set_or_remove(name, value.as_deref());
        }
    }
}

/// Only for [`Env`], which holds the binary-wide lock.
fn set_or_remove(name: &str, value: Option<&OsStr>) {
    // SAFETY: the binary-wide env lock is held.
    unsafe {
        match value {
            Some(value) => std::env::set_var(name, value),
            None => std::env::remove_var(name),
        }
    }
}

/// Writes a kubeconfig with the contexts `prod` (current) and `dev`. `user` is
/// the `dev` user's block, in YAML flow style.
pub fn kubeconfig(dir: &Path, server: &str, user: &str) -> PathBuf {
    let file = dir.join("kubeconfig");
    let text = format!(
        "apiVersion: v1\nkind: Config\ncurrent-context: prod\n\
         clusters:\n\
         - {{name: prod, cluster: {{server: 'https://prod.example:6443'}}}}\n\
         - {{name: dev, cluster: {{server: '{server}'}}}}\n\
         contexts:\n\
         - {{name: prod, context: {{cluster: prod, user: prod}}}}\n\
         - {{name: dev, context: {{cluster: dev, user: dev}}}}\n\
         users:\n\
         - {{name: prod, user: {{}}}}\n\
         - {{name: dev, user: {user}}}\n"
    );
    std::fs::write(&file, text).unwrap();
    file
}

fn settings(file: &Path, context: &str) -> KubernetesBackendConfig {
    KubernetesBackendConfig {
        context: context.to_string(),
        namespace: "sandboxes".to_string(),
        kubeconfig: Some(file.display().to_string()),
        ..KubernetesBackendConfig::default()
    }
}

/// A client of `server`, a plain HTTP stand-in for the cluster.
#[allow(clippy::future_not_send)] // Holds the env lock; a test has one thread.
async fn client(server: &str) -> Arc<dyn ClusterApi> {
    let dir = crate::test_temp_dir().unwrap();
    let file = kubeconfig(dir.path(), server, "{}");
    let _env = Env::with(&[]);
    connect(&settings(&file, "dev")).await.unwrap()
}

fn command(script: &str) -> SandboxCommand<'_> {
    SandboxCommand {
        script,
        stdin: None,
        timeout: Duration::from_secs(10),
    }
}

fn spec(session: &str) -> SandboxSpec {
    SandboxSpec {
        installation: "inst-1".to_string(),
        backend_id: "dev".to_string(),
        session_id: session.to_string(),
        image: "alpine".to_string(),
        workspace: "/projects".to_string(),
        credential_names: vec![],
        cluster: KubernetesBackendConfig::default(),
    }
}

fn status(value: serde_json::Value) -> Status {
    serde_json::from_value(value).unwrap()
}

/// An error answer as the cluster itself writes it.
fn cluster_status(code: u16, message: &str) -> serde_json::Value {
    json!({
        "kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure",
        "message": message, "reason": "InternalError", "code": code,
    })
}

#[test]
fn the_current_context_is_ignored() {
    let _env = Env::with(&[]);
    let dir = crate::test_temp_dir().unwrap();
    let file = kubeconfig(dir.path(), "https://dev.example:6443", "{}");
    let settings = settings(&file, "dev");
    let config = client_config(&settings).unwrap();
    assert_eq!(config.cluster_url.host(), Some("dev.example"));
    assert_eq!(check_config(&settings), Ok(()));
}

#[test]
fn an_unknown_context_is_named() {
    let dir = crate::test_temp_dir().unwrap();
    let file = kubeconfig(dir.path(), "https://dev.example:6443", "{}");
    let error = check_config(&settings(&file, "staging")).unwrap_err();
    assert!(error.contains("staging"), "{error}");
    assert!(error.contains(&file.display().to_string()), "{error}");
}

#[test]
fn a_missing_file_and_a_missing_field_are_named() {
    let dir = crate::test_temp_dir().unwrap();
    let missing = dir.path().join("nowhere");
    let error = check_config(&settings(&missing, "dev")).unwrap_err();
    assert!(error.contains(&missing.display().to_string()), "{error}");
    let error = check_config(&settings(&missing, "")).unwrap_err();
    assert!(error.contains("`context`"), "{error}");
}

#[test]
fn a_tilde_path_is_the_home_folder() {
    let dir = crate::test_temp_dir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    kubeconfig(&home, "https://dev.example:6443", "{}");
    let _env = Env::with(&[("HOME", Some(home.as_os_str()))]);
    let config = client_config(&settings(Path::new("~/kubeconfig"), "dev"));
    assert_eq!(config.unwrap().cluster_url.host(), Some("dev.example"));
}

/// Spec 7.1: `$KUBECONFIG`, else `~/.kube/config`.
#[test]
fn the_default_file_is_kubeconfig_then_the_home_folder() {
    let dir = crate::test_temp_dir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    std::fs::create_dir(home.join(".kube")).unwrap();
    let in_home = kubeconfig(&home.join(".kube"), "https://home.example:6443", "{}");
    std::fs::rename(in_home, home.join(".kube/config")).unwrap();
    let named = kubeconfig(&home, "https://named.example:6443", "{}");
    let settings = KubernetesBackendConfig {
        kubeconfig: None,
        ..settings(&named, "dev")
    };
    for (variable, host) in [
        (Some(named.as_os_str()), "named.example"),
        (None, "home.example"),
    ] {
        let _env = Env::with(&[("HOME", Some(home.as_os_str())), ("KUBECONFIG", variable)]);
        let config = client_config(&settings).unwrap();
        assert_eq!(config.cluster_url.host(), Some(host));
    }
}

/// The client cannot use a proxy, so the check says so instead of the first
/// tool call. The address may hold a password.
#[tokio::test]
async fn a_proxy_is_reported_as_unsupported() {
    let dir = crate::test_temp_dir().unwrap();
    let server = "https://dev.example:6443";
    let address = format!("http://me:{TOKEN}@proxy.example:3128");
    let invalid = format!("http://me:{TOKEN}@proxy example");
    for (variable, value) in [
        (None, address.as_str()),
        (Some("HTTPS_PROXY"), address.as_str()),
        (Some("https_proxy"), address.as_str()),
        (Some("HTTPS_PROXY"), invalid.as_str()),
    ] {
        let (server, env) = match variable {
            Some(name) => (server.to_string(), vec![(name, Some(OsStr::new(value)))]),
            None => (format!("{server}', proxy-url: '{value}"), vec![]),
        };
        let settings = settings(&kubeconfig(dir.path(), &server, "{}"), "dev");
        let _env = Env::with(&env);
        let error = check_config(&settings).expect_err("a proxy is refused");
        for part in ["proxy", "`proxy-url`", "HTTPS_PROXY", "remove"] {
            assert!(error.contains(part), "{variable:?}: {error}");
        }
        for part in [TOKEN, "proxy.example", "proxy example"] {
            assert!(!error.contains(part), "{variable:?}: {error}");
        }
        let connected = connect(&settings).await.err();
        assert_eq!(connected, Some(ClusterError::Config(error)));
    }
}

/// Every way a kubeconfig holding [`TOKEN`] can fail.
#[tokio::test]
async fn errors_carry_no_credentials() {
    let _env = Env::with(&[]);
    let print = |exit: u8| {
        format!(
            "{{exec: {{apiVersion: client.authentication.k8s.io/v1, command: sh, \
             args: ['-c', 'echo {TOKEN}; echo {TOKEN} >&2; exit {exit}']}}}}"
        )
    };
    let server = "https://127.0.0.1:1";
    let proxy = format!("{server}', proxy-url: 'http://me:{TOKEN}@proxy.example:3128");
    let cases = [
        ("unreachable", server, format!("{{token: {TOKEN}}}")),
        ("not yaml", server, format!("{{token: [{TOKEN}}}")),
        ("wrong type", server, format!("{{exec: {TOKEN}}}")),
        ("not a header", server, format!("{{token: \"{TOKEN}\\n\"}}")),
        (
            "key is not base64",
            server,
            format!("{{client-certificate-data: {TOKEN}, client-key-data: {TOKEN}}}"),
        ),
        (
            "key is not a key",
            server,
            // "-----BEGIN " + TOKEN, as certificate and as key
            "{client-certificate-data: LS0tLS1CRUdJTiBzM2NyM3QtdG9rZW4=, \
             client-key-data: LS0tLS1CRUdJTiBzM2NyM3QtdG9rZW4=}"
                .to_string(),
        ),
        ("login fails", server, print(1)),
        ("login prints no credential", server, print(0)),
        ("proxy", proxy.as_str(), "{}".to_string()),
    ];
    for (name, server, user) in cases {
        let dir = crate::test_temp_dir().unwrap();
        let file = kubeconfig(dir.path(), server, &user);
        let settings = settings(&file, "dev");
        let checked = check_config(&settings).err();
        let error = match connect(&settings).await {
            Ok(cluster) => cluster.pod("x").await.unwrap_err(),
            Err(error) => error,
        };
        let text = format!("{checked:?} {error} {error:?}");
        assert!(!text.contains(TOKEN), "{name}: {text}");
        // "-----BEGIN s3cr3t-token" as bytes, which is how a PEM error shows it.
        assert!(!text.contains("115, 51, 99, 114"), "{name}: {text}");
    }
}

/// `kube` panics on a token that is no valid header. The panic hooks print and
/// log every panic that is not marked as contained.
#[tokio::test]
async fn a_malformed_token_is_a_contained_panic() {
    let _env = Env::with(&[]);
    let dir = crate::test_temp_dir().unwrap();
    let user = format!("{{token: \"{TOKEN}\\n\"}}");
    let file = kubeconfig(dir.path(), "https://127.0.0.1:1", &user);
    let contained = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&contained);
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |_| {
        seen.lock().unwrap().push(panic_guard::is_active());
    }));
    let result = connect(&settings(&file, "dev")).await.err();
    std::panic::set_hook(hook);
    assert_eq!(*contained.lock().unwrap(), [true]);
    assert!(
        matches!(result, Some(ClusterError::Config(_))),
        "{result:?}"
    );
}

/// The cluster's own message may quote the object it was sent.
#[tokio::test]
async fn a_refused_secret_does_not_show_its_values() {
    let server = MockServer::start().await;
    let encoded = "czNjcjN0LXRva2Vu"; // TOKEN in base64
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "kind": "Status", "status": "Failure", "reason": "Forbidden", "code": 403,
            "message": format!("exceeded quota: {TOKEN} {encoded}"),
        })))
        .mount(&server)
        .await;
    // A secret the client cannot parse: a parse error quotes what it found.
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(format!("{{\"data\": \"{TOKEN}\"}}")),
        )
        .mount(&server)
        .await;
    let cluster = client(&server.uri()).await;
    let values = [ResolvedSecret {
        name: "GITHUB_TOKEN".to_string(),
        value: TOKEN.to_string(),
    }];
    let created = cluster
        .create_secret(&secret(&spec("s"), "uid", &values))
        .await;
    let error = created.unwrap_err();
    assert!(matches!(error, ClusterError::Denied(_)), "{error:?}");
    let text = format!("{error:?}");
    assert!(text.contains("exceeded quota"), "{text}");
    assert!(!text.contains(TOKEN) && !text.contains(encoded), "{text}");
    let text = format!("{:?}", cluster.secret("x").await.unwrap_err());
    assert!(!text.contains(TOKEN), "{text}");
}

/// Log output, collected in memory.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// `--log-level trace` covers every crate, `kube` included.
#[tokio::test]
async fn secret_values_are_not_logged() {
    let encoded = "czNjcjN0LXRva2Vu"; // TOKEN in base64
    let text = format!("{{\"data\": \"{TOKEN} {encoded}\"}}");
    let answers = [
        ResponseTemplate::new(403).set_body_json(cluster_status(403, &text)),
        ResponseTemplate::new(500).set_body_string(text.as_str()),
        ResponseTemplate::new(500).set_body_string(format!("<p>{text}</p>")),
        ResponseTemplate::new(200).set_body_string(text.as_str()),
    ];
    let values = [ResolvedSecret {
        name: "GITHUB_TOKEN".to_string(),
        value: TOKEN.to_string(),
    }];
    for answer in answers {
        let server = MockServer::start().await;
        Mock::given(wiremock::matchers::any())
            .respond_with(answer)
            .expect(2)
            .mount(&server)
            .await;
        let log = Log::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .finish();
        let guard = tracing::subscriber::set_default(subscriber);
        let cluster = client(&server.uri()).await;
        let created = cluster
            .create_secret(&secret(&spec("s"), "uid", &values))
            .await;
        let read = cluster.secret("x").await;
        drop(guard);
        assert!(read.is_err());
        let error = format!("{created:?}");
        assert!(
            !error.contains(TOKEN) && !error.contains(encoded),
            "{error}"
        );
        let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
        assert!(log.contains("requesting"), "kube's log is captured: {log}");
        assert!(!log.contains(TOKEN) && !log.contains(encoded), "{log}");
    }
}

#[test]
fn exit_codes_are_read() {
    let failed = |details: serde_json::Value| {
        status(json!({
            "metadata": {}, "status": "Failure", "reason": "NonZeroExitCode", "details": details,
        }))
    };
    assert_eq!(
        exit_code(&status(json!({"metadata": {}, "status": "Success"}))),
        Some(0)
    );
    let causes = json!({"causes": [{"reason": "ExitCode", "message": "3"}]});
    assert_eq!(exit_code(&failed(causes)), Some(3));
    assert_eq!(exit_code(&failed(json!({}))), None);
}

/// What an answer to the request itself proves about the command.
#[tokio::test]
async fn a_refused_exec_was_not_started() {
    for (code, started) in [
        (400, false),
        (403, false),
        (404, false),
        (500, false),
        (502, true),
    ] {
        let server = MockServer::start().await;
        let answer = ResponseTemplate::new(code);
        let answer = match code {
            500 => answer.set_body_json(cluster_status(code, "no such container")),
            _ => answer.set_body_string("no such container"),
        };
        Mock::given(path("/api/v1/namespaces/sandboxes/pods/box/exec"))
            .respond_with(answer)
            .expect(1)
            .mount(&server)
            .await;
        let result = client(&server.uri()).await.exec("box", command("id")).await;
        match result.unwrap_err() {
            ClusterError::NotStarted(text) => {
                assert!(!started, "{code}: {text}");
                assert!(text.contains("no such container"), "{code}: {text}");
            }
            // A gateway lost the answer; the cluster may have run the command.
            ClusterError::OutcomeUnknown(_) => assert!(started, "{code}"),
            other => panic!("{code}: {other:?}"),
        }
    }
}

/// A gateway that lost the cluster's answer says nothing about the request.
#[tokio::test]
async fn a_gateway_error_is_no_refusal() {
    for (code, lost) in [(502, true), (504, true), (409, false), (500, false)] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(code).set_body_string("closed"))
            .mount(&server)
            .await;
        let cluster = client(&server.uri()).await;
        let error = cluster.create_pod(&pod(&spec("s"))).await.unwrap_err();
        let unreachable = matches!(error, ClusterError::Unreachable(_));
        assert_eq!(unreachable, lost, "{code}: {error:?}");
    }
}

/// Only a refusal proves that no pod was made: a server error can come after the
/// cluster stored it, and an answer that cannot be read says nothing.
#[tokio::test]
async fn an_unclear_answer_to_a_create_is_no_refusal() {
    let json = |code| cluster_status(code, "busy").to_string();
    for (code, body, unclear) in [
        (500, "closed".to_string(), true),
        (503, String::new(), true),
        (520, "<html>".to_string(), true),
        (500, json(500), true),
        (201, "<html>".to_string(), true),
        // Reads as a pod, but not as one that was stored.
        (201, "{}".to_string(), true),
        (400, json(400), false),
        (409, json(409), false),
        (422, json(422), false),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(code).set_body_string(body.as_str()))
            .mount(&server)
            .await;
        let cluster = client(&server.uri()).await;
        let error = cluster.create_pod(&pod(&spec("s"))).await.unwrap_err();
        let expected = if unclear {
            matches!(error, ClusterError::Unclear(_))
        } else {
            matches!(error, ClusterError::Rejected(_))
        };
        assert!(expected, "{code} {body:?}: {error:?}");
    }
}

/// Neither says anything about the pod, so a wait for it goes on.
#[tokio::test]
async fn a_look_without_a_pod_in_it_is_no_missing_pod() {
    let busy = cluster_status(429, "slow down").to_string();
    for (code, body, expected) in [
        (200, "{}", "the cluster gave no clear answer"),
        (429, busy.as_str(), "the cluster is busy: slow down"),
        (429, "", "the cluster is busy"),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(code).set_body_string(body))
            .mount(&server)
            .await;
        let error = client(&server.uri()).await.pod("box").await.unwrap_err();
        assert!(error.to_string().starts_with(expected), "{code}: {error}");
    }
}

/// `kube` repeats a request answered with 503 or 504 unless told not to. A
/// gateway also sends such codes when it lost the cluster's answer, so only
/// the cluster's own refusal proves that nothing ran.
#[tokio::test]
async fn an_exec_is_never_repeated() {
    let json = |code| cluster_status(code, "busy").to_string();
    // What a gateway might send: JSON, but not the cluster's.
    let other_json = r#"{"message": "upstream closed"}"#.to_string();
    // The cluster's own answer always has its code.
    let no_code = r#"{"status": "Failure", "message": "upstream closed"}"#.to_string();
    for (code, body, started) in [
        (500, "upstream closed".to_string(), true),
        (503, "upstream closed".to_string(), true),
        (503, String::new(), true),
        (503, other_json, true),
        (503, no_code, true),
        (503, json(503), false),
        (504, String::new(), true),
        (504, json(504), true),
        (520, "upstream closed".to_string(), true),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(code).set_body_string(body.as_str()))
            .expect(1)
            .mount(&server)
            .await;
        let cluster = client(&server.uri()).await;
        let error = cluster.exec("box", command("id")).await.unwrap_err();
        let expected = if started {
            matches!(error, ClusterError::OutcomeUnknown(_))
        } else {
            matches!(error, ClusterError::NotStarted(_))
        };
        assert!(expected, "{code} {body:?}: {error:?}");
    }
}

/// The script is part of the request's address. No other pod would take it.
#[tokio::test]
async fn a_script_over_the_limit_is_not_sent() {
    let cluster = client("http://127.0.0.1:1").await;
    let script = "x".repeat(70 * 1024);
    let result = cluster.exec("box", command(&script)).await;
    assert_eq!(result, Err(ClusterError::TooLong));
}

/// No connection at all proves that nothing ran; one that ends after the
/// request was sent does not.
#[tokio::test]
async fn a_lost_exec_request_may_have_started() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let cluster = client(&address).await;
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0; 64];
        stream.read_exact(&mut request).await.unwrap();
        // Both the connection and the listener end here.
    });
    let error = cluster.exec("box", command("id")).await.unwrap_err();
    assert!(
        matches!(error, ClusterError::OutcomeUnknown(_)),
        "{error:?}"
    );
    server.await.unwrap();
    let error = cluster.exec("box", command("id")).await.unwrap_err();
    assert!(matches!(error, ClusterError::NotStarted(_)), "{error:?}");
    let error = cluster.pod("box").await.unwrap_err();
    assert!(matches!(error, ClusterError::Unreachable(_)), "{error:?}");
}

#[tokio::test]
async fn a_silent_cluster_does_not_hang_an_exec() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let command = SandboxCommand {
        timeout: Duration::from_secs(1),
        ..command("id")
    };
    let cluster = client(&address).await;
    let result = tokio::time::timeout(HANG, cluster.exec("box", command)).await;
    assert_eq!(result.unwrap(), Err(ClusterError::Timeout(1)));
}

/// A command that ends without reading its input: the writer never learns of
/// it, so the end of the output has to stop the write.
#[tokio::test]
async fn unread_input_does_not_hang_a_finished_command() {
    let (_unread, stdin) = tokio::io::duplex(16);
    let input = "x".repeat(1024);
    let ended = async { Some(status(json!({"metadata": {}, "status": "Success"}))) };
    let result = exchange(
        Some((stdin, input.as_str())),
        &b"out"[..],
        &b"err"[..],
        ended,
    );
    let output = tokio::time::timeout(HANG, result).await.unwrap().unwrap();
    assert_eq!(output.exit_code, Some(0));
    assert_eq!(
        (&output.stdout[..], &output.stderr[..]),
        (&b"out"[..], &b"err"[..])
    );
}

/// Input is written, and closed, while output is still arriving.
#[tokio::test]
async fn input_is_sent_to_its_end() {
    // The pipe `kube` uses, which dropping the writer does not close.
    let (mut remote, stdin) = tokio::io::simplex(16);
    let (mut remote_out, stdout) = tokio::io::duplex(16);
    let echo = tokio::spawn(async move {
        let mut seen = Vec::new();
        remote.read_to_end(&mut seen).await.unwrap();
        remote_out.write_all(&seen).await.unwrap();
    });
    let input = "0123456789".repeat(100);
    let ended = async { Some(status(json!({"metadata": {}, "status": "Success"}))) };
    let result = exchange(Some((stdin, input.as_str())), stdout, &b""[..], ended);
    let output = tokio::time::timeout(HANG, result).await.unwrap().unwrap();
    assert_eq!(output.stdout, input.as_bytes());
    echo.await.unwrap();
}

#[tokio::test]
async fn a_command_without_a_result_has_an_unknown_outcome() {
    let none = None::<(tokio::io::DuplexStream, &str)>;
    let result = exchange(none, &b"partial"[..], &b""[..], async { None }).await;
    assert!(
        matches!(result, Err(ClusterError::OutcomeUnknown(_))),
        "{result:?}"
    );
}

/// The answers of Kubernetes 1.31 with containerd, and which of them prove
/// that nothing ran.
#[tokio::test]
async fn a_result_without_an_exit_code_is_judged_by_its_text() {
    let no_sh = "Internal error occurred: error executing command in container: failed to exec in \
                 container: failed to start exec \"4b62\": OCI runtime exec failed: exec failed: \
                 unable to start container process: exec: \"sh\": executable file not found in \
                 $PATH: unknown";
    let cases = [
        (
            "unable to upgrade connection: container not found (\"sandbox\")",
            true,
        ),
        (no_sh, true),
        ("error reading from error stream: next reader: EOF", false),
        (
            "exec failed: unable to start container process: said the script",
            false,
        ),
    ];
    for (text, not_started) in cases {
        let result = status(json!({
            "metadata": {}, "status": "Failure", "reason": "InternalError", "code": 500,
            "message": format!("Internal error occurred: {text}"),
            "details": {"causes": [{"message": text}]},
        }));
        let none = None::<(tokio::io::DuplexStream, &str)>;
        let error = exchange(none, &b""[..], &b""[..], async { Some(result) })
            .await
            .unwrap_err();
        let expected = if not_started {
            ClusterError::NotStarted(text.to_string())
        } else {
            ClusterError::OutcomeUnknown(text.to_string())
        };
        assert_eq!(error, expected);
    }
}

/// Endless output is read to its end but not kept.
#[tokio::test]
async fn kept_output_is_limited() {
    let written = 5 * 1024 * 1024;
    let none = None::<(tokio::io::DuplexStream, &str)>;
    let ended = async { Some(status(json!({"metadata": {}, "status": "Success"}))) };
    let long = tokio::io::repeat(b'x').take(written);
    let output = exchange(none, long, &b"kept"[..], ended).await.unwrap();
    assert!(output.stdout.len() < 2 * 1024 * 1024 + 100);
    let end = String::from_utf8_lossy(&output.stdout[2 * 1024 * 1024..]).into_owned();
    assert!(end.contains("3145728 bytes omitted"), "{end}");
    assert_eq!(output.stderr, b"kept");
}

#[tokio::test]
async fn the_fake_deletes_only_the_named_uid() {
    let cluster = FakeCluster::default();
    let first = cluster.create_pod(&pod(&spec("a"))).await.unwrap();
    let name = first.metadata.name.unwrap();
    let old_uid = first.metadata.uid.unwrap();
    let values = [ResolvedSecret {
        name: "T".to_string(),
        value: "v".to_string(),
    }];
    let owned = secret(&spec("a"), &old_uid, &values);
    cluster.create_secret(&owned).await.unwrap();
    assert!(cluster.create_pod(&pod(&spec("a"))).await.is_err());

    cluster.delete_pod(&name, &old_uid).await.unwrap();
    assert_eq!(cluster.pod(&name).await, Ok(None));
    // The cluster removes a secret with the pod that owns it.
    assert_eq!(cluster.secret(&name).await, Ok(None));
    cluster.delete_pod(&name, &old_uid).await.unwrap();

    cluster.create_pod(&pod(&spec("a"))).await.unwrap();
    cluster.delete_pod(&name, &old_uid).await.unwrap();
    assert!(cluster.pod(&name).await.unwrap().is_some());
}

#[tokio::test]
async fn the_fake_lists_marks_fails_and_records() {
    let cluster = FakeCluster::default();
    let claim = volume(&spec("a"));
    let name = claim.metadata.name.clone().unwrap();
    cluster.create_volume(&claim).await.unwrap();
    assert_eq!(
        cluster
            .volumes(&selector(Some("inst-1")))
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(cluster.volumes(&selector(None)).await.unwrap().len(), 1);
    assert_eq!(
        cluster
            .volumes(&selector(Some("other")))
            .await
            .unwrap()
            .len(),
        0
    );

    let at = Utc.with_ymd_and_hms(2026, 12, 24, 10, 0, 0).unwrap();
    cluster.set_ended_at(&name, Some(at)).await.unwrap();
    let marks = |claim: Option<k8s_openapi::api::core::v1::PersistentVolumeClaim>| {
        let annotations = claim.unwrap().metadata.annotations.unwrap();
        annotations.get("codemason.dev/ended-at").cloned()
    };
    let marked = marks(cluster.volume(&name).await.unwrap());
    assert_eq!(marked.as_deref(), Some("2026-12-24T10:00:00Z"));
    cluster.set_ended_at(&name, None).await.unwrap();
    assert_eq!(marks(cluster.volume(&name).await.unwrap()), None);

    let refused = ClusterError::Denied("no".to_string());
    cluster.fail("volume", refused.clone());
    assert_eq!(cluster.volume(&name).await, Err(refused));
    cluster.recover("volume");
    assert!(cluster.volume(&name).await.is_ok());
    assert!(cluster.calls().contains(&format!("create_volume {name}")));
}

#[tokio::test]
async fn the_fake_runs_scripted_commands() {
    let cluster = FakeCluster::default();
    let missing = cluster.exec("none", command("id")).await;
    assert!(matches!(missing, Err(ClusterError::NotStarted(_))));
    let made = cluster.create_pod(&pod(&spec("a"))).await.unwrap();
    let name = made.metadata.name.unwrap();
    let lost = ClusterError::OutcomeUnknown("gone".to_string());
    cluster.next_exec(Err(lost.clone()));
    assert_eq!(cluster.exec(&name, command("one")).await, Err(lost));
    let empty = SandboxOutput {
        exit_code: Some(0),
        stdout: vec![],
        stderr: vec![],
    };
    assert_eq!(cluster.exec(&name, command("two")).await, Ok(empty));
    let scripts: Vec<String> = cluster
        .execs()
        .into_iter()
        .map(|exec| exec.script)
        .collect();
    assert_eq!(scripts, ["id", "one", "two"]);

    let ended: PodStatus = serde_json::from_value(json!({"phase": "Succeeded"})).unwrap();
    cluster.set_pod_status(&name, ended);
    let refused = cluster.exec(&name, command("three")).await;
    assert!(matches!(refused, Err(ClusterError::NotStarted(_))));
}

/// A cluster removes a pod some time after the request, and its secret later.
#[tokio::test]
async fn the_fake_keeps_deleted_objects_for_a_while() {
    let cluster = FakeCluster::default();
    let made = cluster.create_pod(&pod(&spec("a"))).await.unwrap();
    let (name, uid) = (made.metadata.name.unwrap(), made.metadata.uid.unwrap());
    let owned = secret(&spec("a"), &uid, &[]);
    cluster.create_secret(&owned).await.unwrap();
    cluster.keep_deleted(1);
    cluster.delete_pod(&name, &uid).await.unwrap();
    let leaving = cluster.pod(&name).await.unwrap().unwrap();
    assert!(leaving.metadata.deletion_timestamp.is_some());
    assert_eq!(cluster.pod(&name).await, Ok(None));
    assert!(cluster.secret(&name).await.unwrap().is_some());
    assert!(cluster.secret(&name).await.unwrap().is_none());
}
