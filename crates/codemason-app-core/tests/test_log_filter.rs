//! The filter of the app's log: the address of a proxy must stay out of it
//! (spec `k8sspec` section 9).

use std::sync::{Arc, Mutex};

use codemason_agent::backend::kubernetes::connect;
use codemason_app_core::tracing_layer::log_filter;
use codemason_config::KubernetesBackendConfig;
use tracing::instrument::WithSubscriber as _;
use tracing_subscriber::layer::SubscriberExt as _;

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
