//! Tests-only coverage for the helper functions of scheduled jobs
//! (`codemason_agent::scheduled`): the per-session backend override ledger, the
//! backend-label resolution, and prompt rendering.
//!
//! These exercise the pure functions only; the run path is covered by
//! `test_scheduled_engine.rs`.

use std::sync::Arc;

use codemason_agent::scheduled::backend::{
    apply_session_backend_override, backend_descriptor, clear_session_backend,
    register_session_backend, session_backend_override,
};
use codemason_agent::scheduled::job::render_prompt;
use codemason_config::{BackendConfig, Config, ExecutionBackend};

fn descriptor(id: &str, kind: &str) -> BackendConfig {
    BackendConfig {
        id: id.to_string(),
        kind: kind.to_string(),
        ..BackendConfig::default()
    }
}

#[test]
fn session_backend_override_round_trips() {
    let session = "automation-override-session";
    clear_session_backend(session);
    assert!(session_backend_override(session).is_none());

    register_session_backend(session, descriptor("box", "podman"));
    let stored = session_backend_override(session).expect("override stored");
    assert_eq!(stored.id, "box");
    assert_eq!(stored.kind, "podman");

    clear_session_backend(session);
    assert!(session_backend_override(session).is_none());
}

#[test]
fn apply_session_backend_override_without_an_entry_returns_the_same_arc() {
    let session = "no-override-session";
    clear_session_backend(session);
    let config = Arc::new(Config::default());
    let applied = apply_session_backend_override(&config, session);
    assert!(
        Arc::ptr_eq(&config, &applied),
        "no override must return the original Arc unchanged"
    );
}

#[test]
fn apply_session_backend_override_installs_the_descriptor() {
    let session = "install-override-session";
    register_session_backend(session, descriptor("box", "podman"));
    let config = Arc::new(Config::default());
    let applied = apply_session_backend_override(&config, session);
    assert!(
        !Arc::ptr_eq(&config, &applied),
        "an override clones the config"
    );
    match &applied.execution_backend {
        Some(ExecutionBackend::Config(d)) => assert_eq!(d.id, "box"),
        other => panic!("expected a Config backend override, got {other:?}"),
    }
    clear_session_backend(session);
}

#[test]
fn session_backend_override_is_applied_then_cleared() {
    // FR-033: a run installs its configured backend for its own session only.
    let config = Config::default();
    assert_eq!(config.effective_execution_backend().as_str(), "local");

    let descriptor = backend_descriptor(&config, "podman").expect("resolves");
    register_session_backend("auto-child-1", descriptor);
    assert!(session_backend_override("auto-child-1").is_some());
    let overridden = apply_session_backend_override(&Arc::new(config.clone()), "auto-child-1");
    assert_eq!(overridden.effective_execution_backend().as_str(), "podman");

    clear_session_backend("auto-child-1");
    assert!(session_backend_override("auto-child-1").is_none());
    // Another session with no override is untouched.
    let untouched = apply_session_backend_override(&Arc::new(config), "other");
    assert_eq!(untouched.effective_execution_backend().as_str(), "local");
}

#[test]
fn backend_descriptor_reuses_a_registered_kind_entry() {
    let mut config = Config::default();
    config.backends = vec![BackendConfig {
        id: "remote-prod".to_string(),
        kind: "remote".to_string(),
        url: Some("http://localhost:9999".to_string()),
        ..BackendConfig::default()
    }];

    let resolved = backend_descriptor(&config, "remote").expect("resolves");
    assert_eq!(resolved.id, "remote-prod");
    assert_eq!(resolved.url.as_deref(), Some("http://localhost:9999"));
}

#[test]
fn backend_descriptor_accepts_the_id_of_an_entry() {
    let config: Config = serde_json::from_str(
        r#"{ "backends": [
            { "id": "box", "kind": "podman", "image": "img:1" },
            { "id": "sandbox", "kind": "podman", "image": "img:2" }
        ] }"#,
    )
    .expect("parse config");
    // As `execution_backend` does (`Config::effective_backend_config`).
    for label in ["sandbox", " Sandbox "] {
        let resolved = backend_descriptor(&config, label).expect("resolves");
        assert_eq!(resolved.image.as_deref(), Some("img:2"), "{label}");
        assert_eq!(resolved.kind, "podman", "{label}");
    }
}

#[test]
fn backend_descriptor_synthesises_an_unregistered_label() {
    let config = Config::default();
    let resolved = backend_descriptor(&config, "docker").expect("resolves");
    assert_eq!(resolved.id, "docker");
    assert_eq!(resolved.kind, "docker");
    assert!(resolved.url.is_none());
}

#[test]
fn backend_descriptor_resolves_an_entry_id_and_rejects_the_rest() {
    let mut config = Config::default();
    config.backends = vec![
        descriptor("first", "docker"),
        descriptor("Box", "docker"),
        descriptor("typo", "dokcer"),
        // A kind label keeps its meaning even when an entry uses it as its id.
        descriptor("local", "docker"),
        descriptor("", "docker"),
    ];

    for label in ["Box", " box "] {
        assert_eq!(backend_descriptor(&config, label).expect("id").id, "Box");
    }
    assert_eq!(
        backend_descriptor(&config, "local").expect("kind").kind,
        "local"
    );
    for label in ["dokcer", "typo", "", " "] {
        let error = backend_descriptor(&config, label).expect_err("unusable label");
        assert!(error.to_string().contains(&format!("`{label}`")), "{error}");
    }
}

#[test]
fn render_prompt_substitutes_payload() {
    assert_eq!(
        render_prompt("run with {{payload}} now", "abc"),
        "run with abc now"
    );
    // An empty payload removes the placeholder.
    assert_eq!(render_prompt("x{{payload}}y", ""), "xy");
    // A template without the placeholder passes through unchanged.
    assert_eq!(render_prompt("no placeholder", "abc"), "no placeholder");
}

/// A job reaches a cluster by its kind or by the id of the entry, with the
/// cluster settings (spec `k8sspec` section 7.9).
#[test]
fn backend_descriptor_carries_the_cluster_of_a_kubernetes_entry() {
    let config: Config = serde_json::from_str(
        r#"{ "backends": [ { "id": "dev", "kind": "kubernetes", "image": "alpine",
             "kubernetes": { "context": "dev", "namespace": "sandboxes" } } ] }"#,
    )
    .expect("parse config");
    for label in ["kubernetes", "dev"] {
        let resolved = backend_descriptor(&config, label).expect("resolves");
        let cluster = resolved.kubernetes.expect("cluster settings");
        assert_eq!(cluster.namespace, "sandboxes", "{label}");
    }
}
