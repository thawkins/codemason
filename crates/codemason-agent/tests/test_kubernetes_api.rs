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
use codemason_agent::backend::hosted::janitor::SandboxJanitor;
use codemason_agent::backend::kubernetes::fake::FakeCluster;
use codemason_agent::backend::kubernetes::{
    ClusterApi, ClusterError, PodEvent, SandboxSpec, check_config, client_config, connect,
    exchange, exit_code, pod, secret, selector, volume,
};
use codemason_agent::backend::{ResolvedSecret, SandboxCommand, SandboxOutput};
use codemason_agent::storage::Storage;
use codemason_config::{Config, KubernetesBackendConfig};
use codemason_types::panic_guard;
use k8s_openapi::api::core::v1::PodStatus;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::Status;
use serde_json::json;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TOKEN: &str = "s3cr3t-token";
/// Ends a test that would otherwise wait forever.
const HANG: Duration = Duration::from_secs(20);

/// What decides whether a proxy is used.
const PROXY_VARIABLES: [&str; 4] = ["HTTPS_PROXY", "https_proxy", "NO_PROXY", "no_proxy"];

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
        let values = [&PROXY_VARIABLES.map(|name| (name, None))[..], values].concat();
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

/// Reads what `stream` sends up to the empty line that ends an HTTP head.
async fn read_head(stream: &mut TcpStream) -> String {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        match stream.read_u8().await {
            Ok(byte) => head.push(byte),
            Err(_) => break,
        }
    }
    String::from_utf8(head).unwrap()
}

/// An HTTP proxy on this machine that records the head of every request.
pub struct Proxy {
    /// Its address, `host:port`.
    pub address: String,
    heads: Arc<Mutex<Vec<String>>>,
}

impl Proxy {
    /// Starts a proxy that connects each client to the host it asks for, or
    /// gives everyone the answer `refusal`. Only the proxy knows the host
    /// `cluster.invalid`, which is this machine.
    pub async fn start(refusal: Option<&'static str>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let heads = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&heads);
        tokio::spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                let seen = Arc::clone(&seen);
                tokio::spawn(async move {
                    let head = read_head(&mut client).await;
                    let target = head.split(' ').nth(1).unwrap_or_default().to_string();
                    seen.lock().unwrap().push(head);
                    if let Some(refusal) = refusal {
                        client.write_all(refusal.as_bytes()).await.unwrap();
                        return;
                    }
                    let target = target.replace("cluster.invalid", "127.0.0.1");
                    let mut server = TcpStream::connect(target).await.unwrap();
                    let ready = b"HTTP/1.1 200 Connection established\r\n\r\n";
                    client.write_all(ready).await.unwrap();
                    // It ends with an error when one side just closes.
                    drop(tokio::io::copy_bidirectional(&mut client, &mut server).await);
                });
            }
        });
        Self { address, heads }
    }

    /// The heads of the requests so far.
    pub fn heads(&self) -> Vec<String> {
        self.heads.lock().unwrap().clone()
    }
}

/// A plain HTTP stand-in for a cluster that has no pods.
async fn empty_cluster() -> MockServer {
    let server = MockServer::start().await;
    let mut status = cluster_status(404, "pods \"box\" not found");
    status["reason"] = json!("NotFound");
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(404).set_body_json(status))
        .mount(&server)
        .await;
    server
}

/// The settings of a cluster at `server` with the proxy `address`, and the
/// environment to use them in: `variable` names it, else the kubeconfig does.
pub fn proxied(
    dir: &Path,
    server: &str,
    variable: Option<&'static str>,
    address: &str,
    no_proxy: Option<&str>,
) -> (KubernetesBackendConfig, Env) {
    let no_proxy = ("NO_PROXY", no_proxy.map(OsStr::new));
    let (server, env) = match variable {
        Some(name) => (
            server.to_string(),
            vec![no_proxy, (name, Some(OsStr::new(address)))],
        ),
        None => (format!("{server}', proxy-url: '{address}"), vec![no_proxy]),
    };
    let file = kubeconfig(dir, &server, "{}");
    (settings(&file, "dev"), Env::with(&env))
}

/// Where the address of a proxy can come from.
const PROXY_SOURCES: [Option<&str>; 3] = [None, Some("HTTPS_PROXY"), Some("https_proxy")];

/// `base64("me:s3cr3t-token")`, as a proxy is sent the login of its address.
const PROXY_LOGIN: &str = "bWU6czNjcjN0LXRva2Vu";

#[tokio::test]
#[allow(clippy::await_holding_lock)] // The environment must stay as it is.
async fn a_proxy_is_used() {
    let server = empty_cluster().await;
    let dir = crate::test_temp_dir().unwrap();
    for source in PROXY_SOURCES {
        let proxy = Proxy::start(None).await;
        let address = format!("http://me:{TOKEN}@{}", proxy.address);
        let (settings, _env) = proxied(dir.path(), &server.uri(), source, &address, None);
        assert_eq!(check_config(&settings), Ok(()));
        let cluster = connect(&settings).await.unwrap();
        assert_eq!(cluster.pod("box").await, Ok(None), "{source:?}");
        let heads = proxy.heads();
        assert_eq!(heads.len(), 1, "{source:?}: {heads:?}");
        let request = format!("CONNECT {} HTTP/1.1\r\n", server.address());
        assert!(heads[0].starts_with(&request), "{source:?}: {heads:?}");
        assert!(heads[0].contains(PROXY_LOGIN), "{source:?}: {heads:?}");
    }
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // The environment must stay as it is.
async fn no_proxy_connects_directly() {
    let server = empty_cluster().await;
    let dir = crate::test_temp_dir().unwrap();
    let proxy = Proxy::start(None).await;
    let address = format!("http://{}", proxy.address);
    for source in PROXY_SOURCES {
        for no_proxy in ["127.0.0.1", "example.com, 127.0.0.0/8", "*"] {
            let (settings, _env) =
                proxied(dir.path(), &server.uri(), source, &address, Some(no_proxy));
            let cluster = connect(&settings).await.unwrap();
            assert_eq!(cluster.pod("box").await, Ok(None), "{source:?}");
        }
    }
    assert_eq!(proxy.heads(), [""; 0]);
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // The environment must stay as it is.
async fn another_kind_of_proxy_is_unsupported() {
    let dir = crate::test_temp_dir().unwrap();
    for address in [
        format!("socks5://me:{TOKEN}@proxy.example:1080"),
        format!("https://me:{TOKEN}@proxy.example:3128"),
        "proxy.example:3128".to_string(),
        // Not an address at all.
        format!("http://me:{TOKEN}@proxy example"),
    ] {
        for source in PROXY_SOURCES {
            let server = "https://dev.example:6443";
            let (settings, _env) = proxied(dir.path(), server, source, &address, None);
            let error = check_config(&settings).expect_err("it is refused");
            for part in ["only HTTP proxies work", "`proxy-url`", "HTTPS_PROXY"] {
                assert!(error.contains(part), "{address}: {error}");
            }
            for part in [TOKEN, "proxy.example", "proxy example", "socks5"] {
                assert!(!error.contains(part), "{address}: {error}");
            }
            let connected = connect(&settings).await.err();
            assert_eq!(connected, Some(ClusterError::Config(error)));
        }
    }
}

#[test]
fn an_invalid_no_proxy_is_named() {
    let dir = crate::test_temp_dir().unwrap();
    let (settings, _env) = proxied(
        dir.path(),
        "https://dev.example:6443",
        Some("HTTPS_PROXY"),
        &format!("http://me:{TOKEN}@proxy.example:3128"),
        Some("one.example,,two.example"),
    );
    let error = check_config(&settings).unwrap_err();
    assert!(error.contains("NO_PROXY"), "{error}");
    for part in [TOKEN, "proxy.example", "one.example"] {
        assert!(!error.contains(part), "{error}");
    }
}

/// What a proxy answers to a wrong login, here with [`TOKEN`] in it.
pub const LOGIN_REFUSED: &str = "HTTP/1.1 407 Proxy Authentication Required\r\n\
     Proxy-Authenticate: Basic realm=\"s3cr3t-token\"\r\n\r\n";

/// Sending a wrong password many times can lock the account.
#[tokio::test]
#[allow(clippy::await_holding_lock)] // The environment must stay as it is.
async fn a_login_that_the_proxy_refused_is_sent_once() {
    let dir = crate::test_temp_dir().unwrap();
    let proxy = Proxy::start(Some(LOGIN_REFUSED)).await;
    let address = format!("http://me:{TOKEN}@{}", proxy.address);
    let server = "https://dev.example:6443";
    let (settings, _env) = proxied(dir.path(), server, None, &address, None);
    let cluster = connect(&settings).await.unwrap();
    let denied = |error| assert!(matches!(error, ClusterError::Denied(_)), "{error:?}");
    denied(cluster.pod("box").await.unwrap_err());
    assert_eq!(proxy.heads().len(), 1);
    denied(cluster.exec("box", command("id")).await.unwrap_err());
    assert_eq!(proxy.heads().len(), 2);
    denied(cluster.missing_permissions().await.unwrap_err());
    assert_eq!(proxy.heads().len(), 3);
}

/// A command certainly never began when there was no way to the cluster. Neither
/// the errors nor the log tell the proxy's address, except for the one part of the
/// HTTP client that the app does not log.
#[tokio::test]
#[allow(clippy::await_holding_lock)] // The environment must stay as it is.
async fn a_failing_proxy_is_not_shown() {
    let dir = crate::test_temp_dir().unwrap();
    let refusing = Proxy::start(Some(LOGIN_REFUSED)).await;
    let failing = Proxy::start(Some("HTTP/1.1 502 s3cr3t-token\r\n\r\n")).await;
    for (address, reason, denied) in [
        (
            refusing.address.as_str(),
            "the proxy in front of it refused the login",
            true,
        ),
        (failing.address.as_str(), "tunnel error", false),
        ("127.0.0.1:1", "refused", false),
        ("proxy.invalid:3128", "tunnel error", false),
    ] {
        for server in ["https://dev.example:6443", "http://dev.example:8080"] {
            let log = Log::default();
            let writer = log.clone();
            let subscriber = tracing_subscriber::fmt()
                .with_max_level(tracing::Level::TRACE)
                .with_writer(move || writer.clone())
                .finish();
            let guard = tracing::subscriber::set_default(subscriber);
            let url = format!("http://me:{TOKEN}@{address}");
            let (settings, _env) = proxied(dir.path(), server, None, &url, None);
            let cluster = connect(&settings).await.unwrap();
            let read = cluster.pod("box").await.unwrap_err();
            let run = cluster.exec("box", command("id")).await.unwrap_err();
            drop(guard);
            if denied {
                assert!(matches!(read, ClusterError::Denied(_)), "{read:?}");
                assert_eq!(run, read);
            } else {
                assert!(matches!(read, ClusterError::Unreachable(_)), "{read:?}");
                assert!(matches!(run, ClusterError::NotStarted(_)), "{run:?}");
            }
            assert!(read.to_string().contains(reason), "{read}");
            let log = log.text();
            assert!(log.contains("kube_client"), "kube's log is captured: {log}");
            // The app's log filter leaves this out; `test_log_filter.rs` in
            // `codemason-app-core` tests that.
            let connector = "hyper_util::client::legacy::connect";
            let log = log.lines().filter(|line| !line.contains(connector));
            let log: String = log.collect();
            let text = format!("{read} {read:?} {run} {run:?} {log}");
            let (host, _port) = address.split_once(':').unwrap();
            for part in [TOKEN, PROXY_LOGIN, host] {
                assert!(!text.contains(part), "{part}: {text}");
            }
        }
    }
    let heads = refusing.heads();
    assert!(
        heads[0].starts_with("CONNECT dev.example:6443 "),
        "{heads:?}"
    );
}

/// The time of an event is in another field for each part of the cluster.
#[tokio::test]
async fn the_events_of_one_pod_are_read() {
    let event = |kind: &str, reason: &str, times: serde_json::Value| {
        let mut event = json!({
            "metadata": {"name": reason, "namespace": "sandboxes"},
            "involvedObject": {"kind": "Pod", "name": "box", "uid": "uid-1"},
            "type": kind, "reason": reason, "message": "text",
        });
        let fields = event.as_object_mut().unwrap();
        fields.extend(times.as_object().unwrap().clone());
        event
    };
    let server = MockServer::start().await;
    let selector = "involvedObject.name=box,involvedObject.uid=uid-1";
    Mock::given(method("GET"))
        .and(path("/api/v1/namespaces/sandboxes/events"))
        .and(query_param("fieldSelector", selector))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "kind": "EventList", "apiVersion": "v1", "metadata": {},
            "items": [
                event("Normal", "Pulling", json!({"lastTimestamp": "2026-12-24T10:00:01Z"})),
                event("Warning", "FailedScheduling", json!({
                    "eventTime": "2026-12-24T10:00:00.000000Z", "lastTimestamp": null,
                    "series": {"count": 2, "lastObservedTime": "2026-12-24T10:00:02.000000Z"},
                })),
                event("Warning", "Unknown", json!({})),
            ],
        })))
        .expect(1)
        .mount(&server)
        .await;
    let events = client(&server.uri()).await.pod_events("box", "uid-1").await;
    let expected = |warning, reason: &str, second| PodEvent {
        warning,
        reason: reason.to_string(),
        message: "text".to_string(),
        last_seen: Utc.with_ymd_and_hms(2026, 12, 24, 10, 0, second).single(),
    };
    let unknown = PodEvent {
        last_seen: None,
        ..expected(true, "Unknown", 0)
    };
    assert_eq!(
        events,
        Ok(vec![
            expected(false, "Pulling", 1),
            expected(true, "FailedScheduling", 2),
            unknown,
        ])
    );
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
pub struct Log(Arc<Mutex<Vec<u8>>>);

impl Log {
    pub fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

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
        let log = log.text();
        assert!(log.contains("kube_client"), "kube's log is captured: {log}");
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

/// What is missing from a list would be taken for gone.
#[tokio::test]
async fn a_list_that_is_not_complete_is_an_error() {
    for (metadata, complete) in [
        (json!({"continue": "more", "remainingItemCount": 3}), false),
        (json!({"continue": ""}), true),
        (json!({}), true),
    ] {
        let server = MockServer::start().await;
        let list = json!({"kind": "List", "apiVersion": "v1", "metadata": metadata, "items": []});
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(list))
            .mount(&server)
            .await;
        let cluster = client(&server.uri()).await;
        let (pods, volumes) = (cluster.pods("").await, cluster.volumes("").await);
        assert_eq!(pods.is_ok(), complete, "{metadata}: {pods:?}");
        assert_eq!(volumes.is_ok(), complete, "{metadata}: {volumes:?}");
    }
}

/// Only the cluster itself knows that an object is gone. A gateway that has lost its
/// route answers 404 as well, and taking that for gone would remove a pod in use or
/// report files as deleted.
#[tokio::test]
async fn only_the_clusters_own_404_means_gone() {
    let with_reason = |reason: &str| {
        let mut status = cluster_status(404, "\"box\" not found");
        status["reason"] = json!(reason);
        status.to_string()
    };
    for (body, gone) in [
        (with_reason("NotFound"), true),
        (with_reason(""), false),
        (with_reason("Unknown"), false),
        ("404 page not found".to_string(), false),
        (String::new(), false),
        ("{}".to_string(), false),
    ] {
        let server = MockServer::start().await;
        Mock::given(wiremock::matchers::any())
            .respond_with(ResponseTemplate::new(404).set_body_string(body.as_str()))
            .mount(&server)
            .await;
        let cluster = client(&server.uri()).await;
        let volume = cluster.volume("box").await;
        assert_eq!(matches!(volume, Ok(None)), gone, "{body}: {volume:?}");
        let pod = cluster.pod("box").await;
        assert_eq!(matches!(pod, Ok(None)), gone, "{body}: {pod:?}");
        let secret = cluster.secret("box").await;
        assert_eq!(matches!(secret, Ok(None)), gone, "{body}: {secret:?}");
        let deleted = cluster.delete_volume("box", "uid", Some("1")).await;
        assert_eq!(deleted.is_ok(), gone, "{body}: {deleted:?}");
        let deleted = cluster.delete_pod("box", "uid").await;
        assert_eq!(deleted.is_ok(), gone, "{body}: {deleted:?}");
        let marked = cluster.set_ended_at("box", "uid", None, None).await;
        let changed = matches!(marked, Err(ClusterError::Changed));
        assert_eq!(changed, gone, "{body}: {marked:?}");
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
    let made = cluster.volume(&name).await.unwrap().unwrap().metadata;
    let (uid, version) = (made.uid.unwrap(), made.resource_version.unwrap());
    let mark = async |uid: &str, version: Option<&str>, at| {
        cluster.set_ended_at(&name, uid, version, at).await
    };
    mark(&uid, Some(&version), Some(at)).await.unwrap();
    let marks = |claim: Option<k8s_openapi::api::core::v1::PersistentVolumeClaim>| {
        let annotations = claim.unwrap().metadata.annotations.unwrap();
        annotations.get("codemason.dev/ended-at").cloned()
    };
    let marked = marks(cluster.volume(&name).await.unwrap());
    assert_eq!(marked.as_deref(), Some("2026-12-24T10:00:00Z"));
    // Another object, or one that changed since it was read, is not marked.
    mark("another-uid", None, None).await.unwrap_err();
    mark(&uid, Some(&version), None).await.unwrap_err();
    let kept = cluster.delete_volume(&name, &uid, Some(&version)).await;
    kept.unwrap_err();
    assert_eq!(marks(cluster.volume(&name).await.unwrap()), marked);
    mark(&uid, None, None).await.unwrap();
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

/// The cleanup as the app starts it. Two contexts of one cluster are one place,
/// or the entry with the shorter limit would delete the other's workspaces.
#[tokio::test]
#[allow(clippy::await_holding_lock)] // The environment must stay as it is.
async fn the_cleanup_visits_a_cluster_once() {
    let server = MockServer::start().await;
    let empty = json!({"kind": "List", "apiVersion": "v1", "metadata": {}, "items": []});
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(empty))
        .mount(&server)
        .await;
    let dir = crate::test_temp_dir().unwrap();
    let file = kubeconfig(dir.path(), &server.uri(), "{}");
    let text = std::fs::read_to_string(&file).unwrap();
    let second = "contexts:\n- {name: again, context: {cluster: dev, user: dev}}\n";
    std::fs::write(&file, text.replace("contexts:\n", second)).unwrap();
    let entry = |id: &str, context: &str, namespace: &str| {
        json!({"id": id, "kind": "kubernetes", "kubernetes": {
            "context": context, "namespace": namespace, "kubeconfig": file,
        }})
    };
    let config: Config = serde_json::from_value(json!({"backends": [
        entry("a", "dev", "one"),
        entry("b", "again", "one"),
        entry("c", "dev", "two"),
        entry("d", "missing", "one"),
        {"id": "e", "kind": "docker"},
    ]}))
    .unwrap();
    let config = Arc::new(config);
    let _env = Env::with(&[]);
    let storage = Arc::new(Storage::open_in_memory().unwrap());
    let _janitor = SandboxJanitor::start(move || Ok(Arc::clone(&config)), storage);

    let requests = async || {
        let all = server.received_requests().await.unwrap();
        let mut paths: Vec<_> = all.iter().map(|r| r.url.path().to_string()).collect();
        paths.sort();
        paths
    };
    let started = std::time::Instant::now();
    while requests().await.len() < 4 {
        assert!(started.elapsed() < HANG, "{:?}", requests().await);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let expected = [
        "/api/v1/namespaces/one/persistentvolumeclaims",
        "/api/v1/namespaces/one/pods",
        "/api/v1/namespaces/two/persistentvolumeclaims",
        "/api/v1/namespaces/two/pods",
    ];
    assert_eq!(requests().await, expected);
}
