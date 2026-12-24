//! Integration tests for the durable backend registry (spec `openhands` T-004;
//! FR-004, FR-019, FR-026, FR-030, FR-035).
//!
//! The registry is the resolved read model of the durable config: every entry
//! carries a stable id, display name, kind, secret-free connection descriptor, and
//! a health state. These tests cover the hermetic cases (entry construction,
//! active-backend resolution, remote registration, secret-free descriptors) plus
//! the live `/health` probe against an in-process mock server.

use axum::{Router, routing::get};
use codemason_agent::backend::detection::command_on_path;
use codemason_agent::backend::kubernetes::connect;
use codemason_agent::backend::{
    BackendRegistry, ConnectionDescriptor, HealthState, LOCAL_BACKEND_ID, probe_remote,
};
use codemason_config::{Config, ExecutionBackendKind, KubernetesBackendConfig};
use serde_json::json;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::test_kubernetes_api::{Env, kubeconfig};

/// Parse a `Config` from a JSON object.
fn config(value: serde_json::Value) -> Config {
    serde_json::from_value(value).expect("parse config")
}

fn dir() -> std::path::PathBuf {
    std::env::current_dir().expect("cwd")
}

// ---------------------------------------------------------------------------
// Registry construction and the built-in local entry (FR-004, FR-019).
// ---------------------------------------------------------------------------

#[test]
fn registry_always_includes_a_healthy_local_entry() {
    // FR-019, FR-004: with nothing configured, the registry still exposes `local`
    // as an entry, it is the active backend, and its health is `ok`.
    let registry = BackendRegistry::from_config(&Config::default(), &dir());
    let local = registry.get(LOCAL_BACKEND_ID).expect("local entry present");
    assert_eq!(local.kind(), ExecutionBackendKind::Local);
    assert_eq!(local.health(), HealthState::Ok);
    assert_eq!(local.connection().credential_names(), Vec::<String>::new());
}

#[test]
fn registry_exposes_every_configured_backend_with_kind_and_descriptor() {
    // FR-004: each configured backend appears once with the right kind and a
    // connection descriptor.
    let cfg = config(json!({
        "execution_backend": "local",
        "backends": [
            { "id": "box", "name": "Docker box", "kind": "docker",
              "image": "alpine:latest", "workspace": "/work" },
            { "id": "studio", "name": "Remote studio", "kind": "remote",
              "url": "http://127.0.0.1:9100", "api_key": "test-key" }
        ]
    }));
    let registry = BackendRegistry::from_config(&cfg, &dir());

    // local + box + studio.
    assert_eq!(registry.len(), 3);

    let box_entry = registry.get("box").expect("container entry");
    assert_eq!(box_entry.kind(), ExecutionBackendKind::Docker);
    assert_eq!(box_entry.name(), "Docker box");
    match box_entry.connection() {
        ConnectionDescriptor::Container {
            runtime,
            image,
            workspace,
            ..
        } => {
            assert_eq!(runtime.as_str(), "docker");
            assert_eq!(image.as_deref(), Some("alpine:latest"));
            assert_eq!(workspace, "/work");
        }
        other => panic!("expected a container descriptor, got {other:?}"),
    }

    let studio = registry.get("studio").expect("remote entry");
    assert_eq!(studio.kind(), ExecutionBackendKind::Remote);
    match studio.connection() {
        ConnectionDescriptor::Remote {
            url, has_api_key, ..
        } => {
            assert_eq!(url.as_deref(), Some("http://127.0.0.1:9100"));
            assert!(has_api_key);
        }
        other => panic!("expected a remote descriptor, got {other:?}"),
    }
}

#[test]
fn registry_entry_id_is_stable_from_the_descriptor_id() {
    // FR-004: the id is stable and addressable.
    let cfg = config(json!({
        "backends": [ { "id": "steady", "kind": "docker", "image": "alpine" } ]
    }));
    let registry = BackendRegistry::from_config(&cfg, &dir());
    assert!(registry.get("steady").is_some());
}

#[test]
fn registry_deduplicates_entries_by_id() {
    // FR-004: a backend both declared in `backends` and named as the active label
    // appears exactly once.
    let cfg = config(json!({
        "execution_backend": "podman",
        "backends": [ { "id": "box", "kind": "podman", "image": "alpine" } ]
    }));
    let registry = BackendRegistry::from_config(&cfg, &dir());
    assert_eq!(registry.len(), 2, "local + box only: {registry:?}");
    assert!(registry.get("box").is_some(), "{registry:?}");
}

#[test]
fn registry_synthesizes_an_entry_for_a_bare_kind_label() {
    // FR-004: a bare `execution_backend` label with no matching descriptor still
    // yields a visible entry for the active backend.
    let cfg = config(json!({ "execution_backend": "podman" }));
    let registry = BackendRegistry::from_config(&cfg, &dir());
    let entry = registry.get("podman").expect("synthesized podman entry");
    assert_eq!(entry.kind(), ExecutionBackendKind::Podman);
}

// ---------------------------------------------------------------------------
// Health reporting (FR-004, FR-026).
// ---------------------------------------------------------------------------

#[test]
fn container_health_reflects_runtime_presence() {
    // FR-026: a container backend is healthy iff its runtime resolves on PATH.
    let cfg = config(json!({
        "backends": [ { "id": "box", "kind": "docker", "image": "alpine" } ]
    }));
    let registry = BackendRegistry::from_config(&cfg, &dir());
    let entry = registry.get("box").expect("container entry");
    if command_on_path("docker") {
        assert_eq!(entry.health(), HealthState::Ok);
        assert!(entry.detail().is_none());
    } else {
        assert_eq!(entry.health(), HealthState::Unavailable);
        assert!(entry.detail().unwrap_or("").contains("docker"));
    }
}

#[test]
fn remote_health_requires_a_url_and_a_key() {
    // FR-030: a remote backend with a URL and a key is reachable; a missing URL or
    // key is `unavailable` with an actionable detail.
    let with_key = config(json!({
        "backends": [ { "id": "r1", "kind": "remote",
                       "url": "http://example.invalid:1", "api_key": "k" } ]
    }));
    let registry = BackendRegistry::from_config(&with_key, &dir());
    assert_eq!(registry.get("r1").expect("r1").health(), HealthState::Ok);

    let without_key = config(json!({
        "backends": [ { "id": "r2", "kind": "remote", "url": "http://example.invalid:1" } ]
    }));
    let registry = BackendRegistry::from_config(&without_key, &dir());
    let entry = registry.get("r2").expect("r2");
    assert_eq!(entry.health(), HealthState::Unavailable);
    assert!(entry.detail().unwrap_or("").contains("key"));

    let without_url = config(json!({
        "backends": [ { "id": "r3", "kind": "remote", "api_key": "k" } ]
    }));
    let registry = BackendRegistry::from_config(&without_url, &dir());
    let entry = registry.get("r3").expect("r3");
    assert_eq!(entry.health(), HealthState::Unavailable);
    assert!(entry.detail().unwrap_or("").contains("url"));
}

// ---------------------------------------------------------------------------
// Remote registration by URL and key (FR-030).
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Secret safety (FR-035, FR-010).
// ---------------------------------------------------------------------------

#[test]
fn connection_descriptor_never_carries_a_secret_value() {
    // FR-035: the descriptor is secret-free - it records key *presence* and
    // credential *names*, never the value.
    let cfg = config(json!({
        "backends": [
            { "id": "studio", "kind": "remote", "url": "http://host:9100",
              "api_key": "super-secret-value",
              "credentials": ["REMOTE_BEARER"] },
            { "id": "box", "kind": "podman", "image": "alpine",
              "credentials": ["OPENAI_API_KEY", "ANTHROPIC_API_KEY"] }
        ]
    }));
    let registry = BackendRegistry::from_config(&cfg, &dir());

    let remote = registry.get("studio").expect("studio");
    let summary = remote.connection().summary();
    assert!(!summary.contains("super-secret-value"), "leaked: {summary}");
    assert!(summary.contains("key=set"));
    assert_eq!(remote.connection().credential_names(), ["REMOTE_BEARER"]);

    let container = registry.get("box").expect("box");
    let summary = container.connection().summary();
    assert!(!summary.contains("OPENAI_API_KEY="));
    assert!(summary.contains("credentials=2"));
}

// ---------------------------------------------------------------------------
// Live health probe (FR-004, FR-030).
// ---------------------------------------------------------------------------

async fn start_health_server(status_ok: bool) -> (String, tokio::task::JoinHandle<()>) {
    use axum::http::StatusCode;

    async fn ok() -> &'static str {
        "ok"
    }
    async fn down() -> StatusCode {
        StatusCode::SERVICE_UNAVAILABLE
    }

    let app = if status_ok {
        Router::new().route("/health", get(ok))
    } else {
        Router::new().route("/health", get(down))
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind health server");
    let addr = listener.local_addr().expect("local addr");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), handle)
}

#[tokio::test]
async fn refresh_health_probes_the_remote_health_endpoint() {
    // FR-004, FR-030: a live `/health` probe refines the remote health state.
    let (base, handle) = start_health_server(true).await;
    let cfg = config(json!({
        "backends": [ { "id": "studio", "kind": "remote", "url": base, "api_key": "k" } ]
    }));
    let mut registry = BackendRegistry::from_config(&cfg, &dir());
    registry.refresh_health().await;
    let entry = registry.get("studio").expect("studio");
    assert_eq!(entry.health(), HealthState::Ok);
    assert!(entry.detail().is_none());
    handle.abort();

    // A server that answers non-2xx is `unavailable`.
    let (base, handle) = start_health_server(false).await;
    let cfg = config(json!({
        "backends": [ { "id": "studio", "kind": "remote", "url": base, "api_key": "k" } ]
    }));
    let mut registry = BackendRegistry::from_config(&cfg, &dir());
    registry.refresh_health().await;
    let entry = registry.get("studio").expect("studio");
    assert_eq!(entry.health(), HealthState::Unavailable);
    assert!(entry.detail().unwrap_or("").contains("503"));
    handle.abort();
}

#[tokio::test]
async fn probe_remote_reports_unreachable_without_a_url() {
    // FR-030: no URL is an explicit, actionable `unavailable`.
    let (state, detail) = probe_remote(None).await;
    assert_eq!(state, HealthState::Unavailable);
    assert!(detail.unwrap_or_default().contains("url"));
}

#[tokio::test]
async fn probe_remote_reports_a_dead_endpoint_as_unreachable() {
    // FR-004: a refused connection is `unavailable` rather than a panic.
    let (state, detail) = probe_remote(Some("http://127.0.0.1:9")).await;
    assert_eq!(state, HealthState::Unavailable);
    assert!(detail.is_some());
}

// ---------------------------------------------------------------------------
// Active-backend resolution (FR-019, FR-004).
// ---------------------------------------------------------------------------

#[test]
fn registry_entries_are_ordered_local_first() {
    // FR-004: `local` is always the first row so the TUI can render it
    // consistently.
    let cfg = config(json!({
        "backends": [ { "id": "box", "kind": "docker", "image": "alpine" } ]
    }));
    let registry = BackendRegistry::from_config(&cfg, &dir());
    assert_eq!(
        registry.entries().first().map(|e| e.id()),
        Some(LOCAL_BACKEND_ID)
    );
}

// ---------------------------------------------------------------------------
// Kubernetes (spec `k8sspec` sections 7.1 and 7.9).
// ---------------------------------------------------------------------------

/// The registry with one complete cluster entry whose kubeconfig is `file`,
/// after `change` edited the entry.
fn cluster_registry(
    file: &std::path::Path,
    change: impl FnOnce(&mut serde_json::Value),
) -> BackendRegistry {
    let mut entry = json!({
        "id": "c", "kind": "kubernetes", "image": "alpine", "credentials": ["GITHUB_TOKEN"],
        "kubernetes": {"context": "dev", "namespace": "sandboxes", "kubeconfig": file},
    });
    change(&mut entry);
    BackendRegistry::from_config(&config(json!({ "backends": [entry] })), &dir())
}

/// Port 9 has no listener, so `ok` also shows that nothing was connected to.
#[test]
fn a_configured_cluster_is_ok() {
    let _env = Env::with(&[]);
    let scratch = crate::test_temp_dir().expect("scratch");
    let file = kubeconfig(scratch.path(), "http://127.0.0.1:9", "{}");
    let registry = cluster_registry(&file, |_| {});
    let entry = registry.get("c").expect("cluster");
    assert_eq!(entry.detail(), None);
    assert_eq!(entry.health(), HealthState::Ok);
}

#[test]
fn an_incomplete_cluster_says_what_is_missing() {
    let _env = Env::with(&[]);
    let scratch = crate::test_temp_dir().expect("scratch");
    let file = kubeconfig(scratch.path(), "http://127.0.0.1:9", "{}");
    for (field, value, named) in [
        ("/kubernetes/context", "", "`context`"),
        ("/kubernetes/context", "staging", "`staging`"),
        ("/kubernetes/namespace", " ", "`namespace`"),
        ("/image", "", "`image`"),
        ("/kubernetes/kubeconfig", "/no/such/file", "/no/such/file"),
    ] {
        let registry = cluster_registry(&file, |entry| {
            *entry.pointer_mut(field).expect(field) = json!(value);
        });
        let entry = registry.get("c").expect("cluster");
        assert_eq!(entry.health(), HealthState::Unavailable, "{field}");
        let detail = entry.detail().expect(field);
        assert!(detail.contains(named), "{field}: {detail}");
    }
    // The kind alone, as `/backend kubernetes` without an entry.
    let bare = config(json!({ "execution_backend": "kubernetes" }));
    let registry = BackendRegistry::from_config(&bare, &dir());
    let entry = registry.get("kubernetes").expect("synthesized");
    assert_eq!(entry.health(), HealthState::Unavailable);
    assert!(entry.detail().expect("detail").contains("`context`"));
}

#[test]
fn the_summary_has_no_secret() {
    let _env = Env::with(&[]);
    let scratch = crate::test_temp_dir().expect("scratch");
    let user = "{token: s3cr3t-token}";
    let file = kubeconfig(scratch.path(), "http://127.0.0.1:9", user);
    let registry = cluster_registry(&file, |_| {});
    let entry = registry.get("c").expect("cluster");
    assert_eq!(
        entry.connection().summary(),
        "context=dev namespace=sandboxes image=alpine credentials=1"
    );
    assert!(!format!("{entry:?}").contains("s3cr3t-token"));
}

/// Events only explain a start that failed.
#[tokio::test]
#[allow(clippy::await_holding_lock)] // The environment must stay as it is.
async fn a_missing_right_to_events_leaves_the_cluster_ok() {
    let _env = Env::with(&[]);
    let server = MockServer::start().await;
    let refuse = |resource: &'static str| {
        Mock::given(method("POST")).respond_with(move |request: &wiremock::Request| {
            let review: serde_json::Value = request.body_json().expect("review");
            let asked = &review["spec"]["resourceAttributes"]["resource"];
            ResponseTemplate::new(201).set_body_json(json!({
                "apiVersion": "authorization.k8s.io/v1", "kind": "SelfSubjectAccessReview",
                "metadata": {}, "spec": {},
                "status": {"allowed": asked != "events" && asked != resource},
            }))
        })
    };
    let scratch = crate::test_temp_dir().expect("scratch");
    let file = kubeconfig(scratch.path(), &server.uri(), "{}");
    let settings = KubernetesBackendConfig {
        context: "dev".to_string(),
        namespace: "sandboxes".to_string(),
        kubeconfig: Some(file.display().to_string()),
        ..KubernetesBackendConfig::default()
    };
    server.register(refuse("events")).await;
    let missing = connect(&settings).await.expect("client");
    let missing = missing.missing_permissions().await;
    assert_eq!(missing, Ok(vec!["list events".to_string()]));

    let mut registry = cluster_registry(&file, |_| {});
    registry.refresh_health().await;
    let entry = registry.get("c").expect("cluster");
    assert_eq!((entry.health(), entry.detail()), (HealthState::Ok, None));

    server.reset().await;
    server.register(refuse("secrets")).await;
    registry.refresh_health().await;
    let entry = registry.get("c").expect("cluster");
    assert_eq!(entry.health(), HealthState::Unavailable);
    let detail = entry.detail().expect("detail");
    assert!(
        detail.ends_with(": get secrets, create secrets"),
        "{detail}"
    );
}

/// A live check says which rights are missing, or why there is no connection.
#[tokio::test]
#[allow(clippy::await_holding_lock)] // The environment must stay as it is.
async fn refresh_health_asks_the_cluster_for_the_permissions() {
    let _env = Env::with(&[]);
    let server = MockServer::start().await;
    let review = |allowed: bool| {
        let body = json!({
            "apiVersion": "authorization.k8s.io/v1", "kind": "SelfSubjectAccessReview",
            "metadata": {}, "spec": {}, "status": {"allowed": allowed},
        });
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(201).set_body_json(body))
            .mount(&server)
    };
    let scratch = crate::test_temp_dir().expect("scratch");
    let file = kubeconfig(scratch.path(), &server.uri(), "{}");
    let mut registry = cluster_registry(&file, |_| {});

    review(true).await;
    registry.refresh_health().await;
    let entry = registry.get("c").expect("cluster");
    assert_eq!((entry.health(), entry.detail()), (HealthState::Ok, None));

    server.reset().await;
    review(false).await;
    registry.refresh_health().await;
    let entry = registry.get("c").expect("cluster");
    assert_eq!(entry.health(), HealthState::Unavailable);
    let detail = entry.detail().expect("detail");
    assert!(detail.contains("create pods/exec"), "{detail}");
    assert!(detail.contains("sandboxes"), "{detail}");

    let file = kubeconfig(scratch.path(), "http://127.0.0.1:9", "{}");
    let mut registry = cluster_registry(&file, |_| {});
    registry.refresh_health().await;
    let entry = registry.get("c").expect("cluster");
    assert_eq!(entry.health(), HealthState::Unavailable);
    let detail = entry.detail().expect("detail");
    assert!(detail.contains("cannot reach the cluster"), "{detail}");
}
