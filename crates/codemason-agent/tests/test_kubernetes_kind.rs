//! The `kubernetes` kind before its adapter exists: recognised, listed as
//! unavailable, and never run on the host.

use std::path::Path;

use codemason_agent::backend::{BackendRegistry, resolve_backend_for_config};
use codemason_config::{Config, ExecutionBackendKind};

fn config() -> Config {
    serde_json::from_str(
        r#"{"execution_backend":"kubernetes",
            "backends":[{"id":"dev-cluster","kind":"kubernetes","image":"debian:stable",
                "kubernetes":{"context":"dev","namespace":"codemason"}}]}"#,
    )
    .expect("parse config")
}

#[test]
fn registry_entry_is_not_available_yet() {
    let registry = BackendRegistry::from_config(&config(), Path::new("/projects/x"));
    let entry = registry.get("dev-cluster").expect("registered");
    assert_eq!(entry.kind(), ExecutionBackendKind::Kubernetes);
    assert_eq!(entry.health().as_str(), "unavailable");
    assert_eq!(entry.detail(), Some("not available yet"));
}

#[test]
fn resolves_to_an_adapter_of_its_own_kind() {
    let backend = resolve_backend_for_config(&config(), Path::new("/projects/x"));
    assert_eq!(backend.kind(), ExecutionBackendKind::Kubernetes);
}
