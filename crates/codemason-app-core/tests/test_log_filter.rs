//! The filter of the app's log: the address of a proxy, and what runs in a sandbox,
//! must stay out of it (spec `k8sspec` section 9).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use codemason_agent::backend::SandboxCommand;
use codemason_agent::backend::kubernetes::connect;
use codemason_agent::backend::registry::BackendRegistry;
use codemason_app_core::tracing_layer::log_filter;
use codemason_config::{Config, KubernetesBackendConfig};
use tracing::instrument::WithSubscriber as _;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;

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

impl Log {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

/// A log like the app's, for `--log-level` with the value `level`.
fn logging(level: &str) -> (Log, tracing::Dispatch) {
    let log = Log::default();
    let writer = log.clone();
    let layer = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_writer(move || writer.clone());
    let filter = log_filter(level).expect("a valid level");
    let subscriber = tracing_subscriber::registry().with(filter).with(layer);
    (log, tracing::Dispatch::new(subscriber))
}

/// What the HTTP client's connector logs, and what is beside it.
fn emit() {
    let _span = tracing::error_span!("HTTP").entered();
    tracing::trace!(target: "hyper_util::client::legacy::connect::http", "connect error for ADDRESS");
    tracing::debug!(target: "hyper_util::client::legacy::connect::http", "connected to ADDRESS");
    tracing::warn!(target: "hyper_util::client::legacy::connect::http", "a connector warning");
    tracing::trace!(target: "hyper_util::client::legacy::pool", "a pool trace");
}

#[test]
fn no_level_logs_the_addresses_of_connections() {
    for level in [
        "trace",
        "all",
        " ALL ",
        "hyper_util=trace",
        "trace,hyper_util::client::legacy::connect::http=trace",
        "[HTTP]=trace",
    ] {
        let (log, dispatch) = logging(level);
        tracing::dispatcher::with_default(&dispatch, emit);
        let log = log.text();
        assert!(!log.contains("ADDRESS"), "{level}: {log}");
        for kept in ["a connector warning", "a pool trace"] {
            assert!(log.contains(kept), "{level}: {log}");
        }
    }
}

/// What the clients of a cluster and of the providers log in the same way.
fn emit_requests() {
    let span = tracing::debug_span!(
        target: "kube_client::client::builder", "HTTP", http.url = "/exec?command=COMMAND"
    );
    let _span = span.entered();
    tracing::debug!(target: "kube_client::client::builder", "requesting COMMAND");
    tracing::error!(target: "kube_client::client::builder", "a cluster error");
    tracing::trace!(target: "tungstenite::protocol", "Received message COMMAND");
    tracing::trace!(target: "tungstenite::protocol::frame", "writing frame COMMAND");
    tracing::warn!(target: "tungstenite::protocol", "a socket warning");
    tracing::debug!(target: "reqwest::connect", "proxy(ADDRESS) intercepts");
    tracing::warn!(target: "reqwest::connect", "a client warning");
    tracing::trace!(target: "reqwest::retry", "a retry trace");
}

#[test]
fn no_level_logs_commands_or_proxies() {
    for level in [
        "trace",
        "all",
        "trace,kube_client=trace,tungstenite=trace,reqwest=trace",
        "trace,kube_client::client::builder=trace,tungstenite::protocol=trace,\
         reqwest::connect=trace",
        "trace,[HTTP]=trace",
    ] {
        let (log, dispatch) = logging(level);
        tracing::dispatcher::with_default(&dispatch, emit_requests);
        let log = log.text();
        for part in ["COMMAND", "ADDRESS"] {
            assert!(!log.contains(part), "{level}: {log}");
        }
        for kept in [
            "a cluster error",
            "a socket warning",
            "a client warning",
            "a retry trace",
        ] {
            assert!(log.contains(kept), "{level}: {log}");
        }
    }
}

#[test]
fn a_level_still_limits_the_log() {
    let (log, dispatch) = logging("info");
    tracing::dispatcher::with_default(&dispatch, || {
        emit();
        tracing::debug!("a debug line");
        tracing::info!("an info line");
    });
    let log = log.text();
    assert!(log.contains("a connector warning") && log.contains("an info line"));
    assert!(!log.contains("a pool trace") && !log.contains("a debug line"));
    let invalid = log_filter::<tracing_subscriber::Registry>("a=b=c");
    assert!(invalid.is_err());
}

/// Settings for a cluster at `server`, with the kubeconfig in `dir`.
fn cluster_at(server: &str, dir: &std::path::Path) -> KubernetesBackendConfig {
    let file = dir.join("kubeconfig");
    let text = format!(
        "apiVersion: v1\nkind: Config\n\
         clusters:\n- {{name: c, cluster: {{server: '{server}'}}}}\n\
         contexts:\n- {{name: dev, context: {{cluster: c, user: u}}}}\n\
         users:\n- {{name: u, user: {{}}}}\n"
    );
    std::fs::write(&file, text).unwrap();
    KubernetesBackendConfig {
        context: "dev".to_string(),
        namespace: "sandboxes".to_string(),
        kubeconfig: Some(file.display().to_string()),
        ..KubernetesBackendConfig::default()
    }
}

/// With the cluster's client itself: the address of the request holds the script.
#[tokio::test]
async fn a_command_for_a_sandbox_is_not_logged() {
    let dir = crate::target_temp::test_temp_dir().unwrap();
    let settings = cluster_at("http://127.0.0.1:1", dir.path());
    for level in ["trace", "all", "debug,kube_client=trace"] {
        let (log, dispatch) = logging(level);
        // For the whole thread, since the client sends from a task of its own.
        let guard = dispatch.set_default();
        let cluster = connect(&settings).await.unwrap();
        let command = SandboxCommand {
            script: "echo s3cr3t",
            stdin: None,
            timeout: Duration::from_secs(5),
        };
        cluster.exec("pod", command).await.unwrap_err();
        drop(guard);
        let log = log.text();
        assert!(!log.contains("s3cr3t"), "{level}: {log}");
        assert!(log.contains("failed with error"), "its errors stay: {log}");
    }
}

/// With `reqwest` itself, whose lines come through the `log` crate.
#[tokio::test]
async fn the_http_client_does_not_log_where_it_connects() {
    let config = serde_json::json!({"backends": [
        {"id": "far", "kind": "remote", "url": "http://127.0.0.1:1", "api_key": "k"},
    ]});
    let config: Config = serde_json::from_value(config).unwrap();
    let mut registry = BackendRegistry::from_config(&config, std::path::Path::new("/work"));
    let (log, dispatch) = logging("trace,reqwest=trace");
    let guard = dispatch.set_default();
    registry.refresh_health().await;
    drop(guard);
    let log = log.text();
    assert!(log.contains("hyper_util"), "the client is captured: {log}");
    assert!(!log.contains("starting new connection"), "{log}");
}

/// With the HTTP client itself: a proxy that nobody listens at.
#[tokio::test]
async fn a_cluster_behind_a_proxy_logs_no_address() {
    let dir = crate::target_temp::test_temp_dir().unwrap();
    let file = dir.path().join("kubeconfig");
    let text = "apiVersion: v1\nkind: Config\n\
        clusters:\n- {name: c, cluster: {server: 'https://dev.example:6443', \
        proxy-url: 'http://me:s3cr3t@127.0.0.1:1'}}\n\
        contexts:\n- {name: dev, context: {cluster: c, user: u}}\n\
        users:\n- {name: u, user: {}}\n";
    std::fs::write(&file, text).unwrap();
    let settings = KubernetesBackendConfig {
        context: "dev".to_string(),
        namespace: "sandboxes".to_string(),
        kubeconfig: Some(file.display().to_string()),
        ..KubernetesBackendConfig::default()
    };
    for level in ["trace", "all"] {
        let (log, dispatch) = logging(level);
        let calls = async {
            let cluster = connect(&settings).await.unwrap();
            cluster.missing_permissions().await.unwrap_err()
        };
        let error = calls.with_subscriber(dispatch).await.to_string();
        let log = log.text();
        assert!(log.contains("kube_client"), "kube's log is captured: {log}");
        for part in ["127.0.0.1", "s3cr3t"] {
            assert!(!error.contains(part), "{error}");
            assert!(!log.contains(part), "{level}: {log}");
        }
    }
}
