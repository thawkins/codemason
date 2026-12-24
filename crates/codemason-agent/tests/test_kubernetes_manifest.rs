//! The Kubernetes objects of a sandbox (spec `k8sspec` sections 7.2 and 7.3).

use std::collections::BTreeMap;

use codemason_agent::backend::ResolvedSecret;
use codemason_agent::backend::hosted::lease::POD_LEASE;
use codemason_agent::backend::hosted::object_name;
use codemason_agent::backend::kubernetes::{SandboxSpec, pod, secret, selector, spec_hash, volume};
use codemason_config::{KubernetesBackendConfig, SandboxLimits};

fn spec() -> SandboxSpec {
    SandboxSpec {
        installation: "inst-1".to_string(),
        backend_id: "dev-cluster".to_string(),
        session_id: "session-1".to_string(),
        image: "docker.io/library/debian:stable".to_string(),
        workspace: "/projects".to_string(),
        credential_names: vec!["GITHUB_TOKEN".to_string(), "NPM_TOKEN".to_string()],
        cluster: KubernetesBackendConfig {
            context: "dev".to_string(),
            namespace: "codemason".to_string(),
            storage_class: Some("standard".to_string()),
            service_account: Some("sandbox".to_string()),
            image_pull_secret: Some("regcred".to_string()),
            limits: SandboxLimits {
                cpu: "2".to_string(),
                memory: "3Gi".to_string(),
                workspace_size: "5Gi".to_string(),
                ..SandboxLimits::default()
            },
            ..KubernetesBackendConfig::default()
        },
    }
}

fn secrets() -> Vec<ResolvedSecret> {
    vec![
        ResolvedSecret {
            name: "GITHUB_TOKEN".to_string(),
            value: "ghp_fixture_value".to_string(),
        },
        ResolvedSecret {
            name: "NPM_TOKEN".to_string(),
            value: "npm_fixture_value".to_string(),
        },
    ]
}

fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}

fn labels() -> BTreeMap<String, String> {
    map(&[
        ("app.kubernetes.io/managed-by", "codemason"),
        ("codemason.dev/installation", "inst-1"),
    ])
}

#[test]
fn names_are_stable_and_valid() {
    let name = object_name("inst-1", "dev-cluster", "session-1");
    assert_eq!(name, "cdmn-45b6366af472c7048145");
    let hex = name.strip_prefix("cdmn-").expect("prefix");
    assert_eq!(hex.len(), 20);
    assert!(
        hex.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
    assert_ne!(name, object_name("inst-2", "dev-cluster", "session-1"));
    assert_ne!(name, object_name("inst-1", "other", "session-1"));
    assert_ne!(name, object_name("inst-1", "dev-cluster", "session-2"));
    // Text moving from one input to the next is a different sandbox.
    assert_ne!(object_name("a", "bc", "d"), object_name("ab", "c", "d"));
}

#[test]
fn the_selector_names_codemason_and_the_installation() {
    assert_eq!(selector(None), "app.kubernetes.io/managed-by=codemason");
    assert_eq!(
        selector(Some("inst-1")),
        "app.kubernetes.io/managed-by=codemason,codemason.dev/installation=inst-1"
    );
}

#[test]
fn all_objects_share_the_name_namespace_and_labels() {
    let spec = spec();
    let name = object_name("inst-1", "dev-cluster", "session-1");
    for meta in [
        pod(&spec).metadata,
        volume(&spec).metadata,
        secret(&spec, "uid-1", &secrets()).metadata,
    ] {
        assert_eq!(meta.name.as_deref(), Some(name.as_str()));
        assert_eq!(meta.namespace.as_deref(), Some("codemason"));
        assert_eq!(meta.labels, Some(labels()));
    }
}

#[test]
fn the_pod_meets_the_restricted_standard() {
    let body = pod(&spec()).spec.expect("pod spec");
    assert_eq!(body.automount_service_account_token, Some(false));
    let security = body.security_context.expect("pod security context");
    assert_eq!(security.run_as_non_root, Some(true));
    assert_eq!(security.run_as_user, Some(1000));
    assert_eq!(security.run_as_group, Some(1000));
    assert_eq!(security.fs_group, Some(1000));
    assert_eq!(
        security.seccomp_profile.expect("seccomp").type_,
        "RuntimeDefault"
    );
    assert_eq!(body.containers.len(), 1);
    assert!(body.init_containers.is_none());
    let security = body.containers[0]
        .security_context
        .clone()
        .expect("container security context");
    assert_eq!(security.allow_privilege_escalation, Some(false));
    let capabilities = security.capabilities.expect("capabilities");
    assert_eq!(capabilities.drop, Some(vec!["ALL".to_string()]));
    assert!(capabilities.add.is_none());
    assert!(security.privileged.is_none());
}

#[test]
fn the_pod_has_no_host_access() {
    let body = pod(&spec()).spec.expect("pod spec");
    assert!(body.host_network.is_none());
    assert!(body.host_pid.is_none());
    assert!(body.host_ipc.is_none());
    let volumes = body.volumes.expect("volumes");
    assert!(volumes.iter().all(|v| v.host_path.is_none()));
    for container in &body.containers {
        assert!(
            container
                .ports
                .iter()
                .flatten()
                .all(|p| p.host_port.is_none())
        );
    }
}

#[test]
fn the_pod_runs_the_image_on_the_workspace() {
    let spec = spec();
    let name = object_name("inst-1", "dev-cluster", "session-1");
    let body = pod(&spec).spec.expect("pod spec");
    assert_eq!(body.restart_policy.as_deref(), Some("Never"));
    assert_eq!(body.service_account_name.as_deref(), Some("sandbox"));
    let pull = body.image_pull_secrets.expect("pull secrets");
    assert_eq!(pull.len(), 1);
    assert_eq!(pull[0].name, "regcred");
    let volumes = body.volumes.expect("volumes");
    assert_eq!(volumes.len(), 1);
    assert_eq!(
        volumes[0]
            .persistent_volume_claim
            .as_ref()
            .expect("claim")
            .claim_name,
        name
    );
    let container = &body.containers[0];
    assert_eq!(container.image.as_deref(), Some(spec.image.as_str()));
    assert_eq!(container.working_dir.as_deref(), Some("/projects"));
    let mounts = container.volume_mounts.as_ref().expect("mounts");
    assert_eq!(mounts.len(), 1);
    assert_eq!(mounts[0].name, volumes[0].name);
    assert_eq!(mounts[0].mount_path, "/projects");
    assert_eq!(
        container.command,
        Some(vec![
            "sh".to_string(),
            "-c".to_string(),
            POD_LEASE.watch(spec.cluster.limits.idle_timeout()),
        ])
    );
    let resources = container.resources.as_ref().expect("resources");
    assert_eq!(resources.requests, resources.limits);
    let limits = resources.limits.as_ref().expect("limits");
    assert_eq!(limits["cpu"].0, "2");
    assert_eq!(limits["memory"].0, "3Gi");
}

#[test]
fn no_secret_value_is_in_the_pod() {
    let spec = spec();
    let name = object_name("inst-1", "dev-cluster", "session-1");
    let pod = pod(&spec);
    let env = pod.spec.as_ref().expect("spec").containers[0]
        .env
        .clone()
        .expect("env");
    assert_eq!(env.len(), 3);
    for (var, expected) in env[1..].iter().zip(&spec.credential_names) {
        assert_eq!(&var.name, expected);
        assert!(var.value.is_none());
        let key = var
            .value_from
            .as_ref()
            .and_then(|from| from.secret_key_ref.as_ref())
            .expect("secretKeyRef");
        assert_eq!(key.name, name);
        assert_eq!(&key.key, expected);
    }
    let json = serde_json::to_string(&pod).expect("serialise");
    let secret = secret(&spec, "uid-1", &secrets());
    let data = secret.data.expect("data");
    assert_eq!(data.len(), 2);
    for value in secrets() {
        assert!(!json.contains(&value.value));
        assert_eq!(data[&value.name].0, value.value.as_bytes());
    }
}

#[test]
fn a_pod_without_credentials_references_no_secret() {
    let mut spec = spec();
    spec.credential_names.clear();
    let body = pod(&spec).spec.expect("spec");
    assert!(body.containers[0].env_from.is_none());
    assert!(body.volumes.iter().flatten().all(|v| v.secret.is_none()));
    // Only the home folder: the user has none in the image's `/etc/passwd`.
    let env = body.containers[0].env.as_ref().expect("env");
    assert_eq!(env.len(), 1);
    assert_eq!(env[0].name, "HOME");
    assert_eq!(env[0].value.as_deref(), Some("/tmp"));
    assert!(env[0].value_from.is_none());
}

#[test]
fn the_secret_belongs_to_the_pod() {
    let spec = spec();
    let owners = secret(&spec, "uid-1", &secrets())
        .metadata
        .owner_references
        .expect("owner");
    assert_eq!(owners.len(), 1);
    assert_eq!(owners[0].api_version, "v1");
    assert_eq!(owners[0].kind, "Pod");
    assert_eq!(
        owners[0].name,
        object_name("inst-1", "dev-cluster", "session-1")
    );
    assert_eq!(owners[0].uid, "uid-1");
}

#[test]
fn the_volume_has_no_owner() {
    let claim = volume(&spec());
    assert!(claim.metadata.owner_references.is_none());
    let body = claim.spec.expect("claim spec");
    assert_eq!(body.access_modes, Some(vec!["ReadWriteOnce".to_string()]));
    assert_eq!(body.storage_class_name.as_deref(), Some("standard"));
    let requests = body.resources.and_then(|r| r.requests).expect("requests");
    assert_eq!(requests["storage"].0, "5Gi");
}

#[test]
fn titles_and_paths_stay_home() {
    let mut spec = spec();
    // Not a valid label value: it must reach annotations only.
    spec.session_id = "a b,c=d\n\"}".to_string();
    let pod = pod(&spec);
    assert_eq!(pod.metadata.labels, Some(labels()));
    assert_eq!(
        pod.metadata.annotations,
        Some(map(&[
            ("codemason.dev/session-id", spec.session_id.as_str()),
            ("codemason.dev/backend-id", "dev-cluster"),
            ("codemason.dev/spec-hash", spec_hash(&spec).as_str()),
        ]))
    );
    let claim = volume(&spec);
    assert_eq!(claim.metadata.labels, Some(labels()));
    assert_eq!(
        claim.metadata.annotations,
        Some(map(&[
            ("codemason.dev/session-id", spec.session_id.as_str()),
            ("codemason.dev/backend-id", "dev-cluster"),
        ]))
    );
    assert!(
        secret(&spec, "uid-1", &secrets())
            .metadata
            .annotations
            .is_none()
    );
}

#[test]
fn the_hash_follows_the_template() {
    let base = spec_hash(&spec());
    assert_eq!(base, spec_hash(&spec()));
    let changed = |edit: fn(&mut SandboxSpec)| {
        let mut spec = spec();
        edit(&mut spec);
        spec_hash(&spec)
    };
    assert_ne!(base, changed(|s| s.image = "alpine".to_string()));
    assert_ne!(base, changed(|s| s.cluster.limits.cpu = "4".to_string()));
    assert_ne!(
        base,
        changed(|s| s.cluster.limits.memory = "8Gi".to_string())
    );
    assert_ne!(base, changed(|s| s.credential_names.truncate(1)));
    assert_eq!(base, changed(|s| s.cluster.limits.keep_workspace_days = 30));
}
