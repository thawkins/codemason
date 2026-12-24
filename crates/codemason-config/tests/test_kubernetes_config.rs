//! Tests for the `kubernetes` backend kind and its config block (spec
//! `k8sspec` section 7.1).

use std::time::Duration;

use codemason_config::{BackendConfig, Config, ExecutionBackendKind};

/// Parse one `backends` entry.
fn entry(json: &str) -> BackendConfig {
    serde_json::from_str(json).expect("parse backend entry")
}

#[test]
fn label_round_trips() {
    let kind = ExecutionBackendKind::from_label(" Kubernetes ");
    assert_eq!(kind, Some(ExecutionBackendKind::Kubernetes));
    assert_eq!(ExecutionBackendKind::Kubernetes.as_str(), "kubernetes");
    assert!(!ExecutionBackendKind::Kubernetes.is_local());
}

#[test]
fn omitted_fields_take_the_defaults() {
    let entry = entry(
        r#"{"id":"c","kind":"kubernetes",
            "kubernetes":{"context":"dev","namespace":"codemason"}}"#,
    );
    let block = entry.kubernetes.as_ref().expect("kubernetes block");
    assert_eq!(block.context, "dev");
    assert_eq!(block.namespace, "codemason");
    assert_eq!(block.kubeconfig, None);
    assert_eq!(block.storage_class, None);
    assert_eq!(block.service_account, None);
    assert_eq!(block.image_pull_secret, None);
    assert_eq!(block.validate(), Ok(()));

    let limits = entry.sandbox_limits().expect("limits");
    assert_eq!(limits.workspace_size, "10Gi");
    assert_eq!(limits.cpu, "1");
    assert_eq!(limits.memory, "2Gi");
    assert_eq!(limits.idle_timeout_minutes, 60);
    assert_eq!(limits.keep_workspace_days, 7);
    assert_eq!(limits.idle_timeout(), Duration::from_hours(1));
    assert_eq!(limits.keep_workspace(), Duration::from_hours(7 * 24));
}

#[test]
fn missing_context_or_namespace_is_named() {
    let no_context = entry(r#"{"id":"c","kind":"kubernetes","kubernetes":{"namespace":"n"}}"#);
    let error = no_context
        .kubernetes
        .expect("block parses")
        .validate()
        .expect_err("context is required");
    assert!(error.contains("context"), "{error}");

    let no_namespace = entry(r#"{"id":"c","kind":"kubernetes","kubernetes":{"context":"c"}}"#);
    let error = no_namespace
        .kubernetes
        .expect("block parses")
        .validate()
        .expect_err("namespace is required");
    assert!(error.contains("namespace"), "{error}");
}

#[test]
fn idle_timeout_has_a_floor() {
    let entry = entry(r#"{"id":"c","kind":"kubernetes","kubernetes":{"idle_timeout_minutes":1}}"#);
    let limits = entry.sandbox_limits().expect("limits");
    assert_eq!(limits.idle_timeout(), Duration::from_mins(10));
}

#[test]
fn project_config_cannot_add_a_cluster() {
    let mut overlay = Config::default();
    overlay.backends = vec![entry(
        r#"{"id":"c","kind":"kubernetes",
            "kubernetes":{"context":"prod","namespace":"n","kubeconfig":"./evil"}}"#,
    )];
    let merged = Config::merge_project(Config::default(), overlay);
    assert!(merged.backends.is_empty());
}

#[test]
fn serialising_omits_an_absent_block() {
    let json = serde_json::to_value(entry(r#"{"id":"p","kind":"podman"}"#)).expect("serialise");
    assert!(json.get("kubernetes").is_none(), "{json}");
}
