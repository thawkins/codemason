//! The Kubernetes objects of a sandbox, built without contacting a cluster
//! (spec `k8sspec` sections 7.2 and 7.3).
//!
//! All three objects of a session share one name and the two labels that every
//! list and delete selects on. Ids go into annotations, never into the name or a
//! label, and credential values only into the secret. Depends on `k8s-openapi`.

use std::collections::BTreeMap;

use k8s_openapi::ByteString;
use k8s_openapi::api::core::v1::{
    Capabilities, Container, EnvVar, EnvVarSource, LocalObjectReference, PersistentVolumeClaim,
    PersistentVolumeClaimSpec, PersistentVolumeClaimVolumeSource, Pod, PodSecurityContext, PodSpec,
    ResourceRequirements, SeccompProfile, Secret, SecretKeySelector, SecurityContext, Volume,
    VolumeMount, VolumeResourceRequirements,
};
use k8s_openapi::apimachinery::pkg::api::resource::Quantity;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{ObjectMeta, OwnerReference};
use sha2::{Digest as _, Sha256};

use codemason_config::KubernetesBackendConfig;

use crate::backend::ResolvedSecret;
use crate::backend::hosted::lease::POD_LEASE;
use crate::backend::hosted::object_name;

const MANAGED_BY_LABEL: &str = "app.kubernetes.io/managed-by";
const MANAGED_BY: &str = "codemason";
/// Which installation made an object.
pub(super) const INSTALLATION_LABEL: &str = "codemason.dev/installation";
/// The root session an object belongs to.
pub(super) const SESSION_ANNOTATION: &str = "codemason.dev/session-id";
/// The configured backend that made an object.
pub(super) const BACKEND_ANNOTATION: &str = "codemason.dev/backend-id";
/// On the pod: the [`spec_hash`] it was made with.
pub(super) const HASH_ANNOTATION: &str = "codemason.dev/spec-hash";
/// On the volume: when the session ended.
pub(super) const ENDED_AT_ANNOTATION: &str = "codemason.dev/ended-at";
/// Name of the pod's one container.
pub(super) const CONTAINER: &str = "sandbox";
/// Name of the workspace volume inside the pod.
const WORKSPACE_VOLUME: &str = "workspace";
/// The non-root user and group the pod runs as.
const SANDBOX_UID: i64 = 1000;

/// Everything the objects of one session's sandbox are built from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxSpec {
    /// This codemason installation's id. Used as a label value.
    pub installation: String,
    /// Id of the configured backend.
    pub backend_id: String,
    /// The root session the sandbox belongs to.
    pub session_id: String,
    /// Container image.
    pub image: String,
    /// Mount point of the workspace.
    pub workspace: String,
    /// Names of the injected credentials, each also the environment variable.
    pub credential_names: Vec<String>,
    /// The backend's `kubernetes` block.
    pub cluster: KubernetesBackendConfig,
}

/// The label selector for every codemason object, or for those of one
/// installation.
#[must_use]
pub fn selector(installation: Option<&str>) -> String {
    match installation {
        Some(id) => format!("{MANAGED_BY_LABEL}={MANAGED_BY},{INSTALLATION_LABEL}={id}"),
        None => format!("{MANAGED_BY_LABEL}={MANAGED_BY}"),
    }
}

/// A digest of the pod `spec` asks for. A running pod carrying another digest
/// is out of date and gets replaced (spec 7.4).
#[must_use]
pub fn spec_hash(spec: &SandboxSpec) -> String {
    // Hashing the pod itself means no setting that reaches it can be left out.
    let template = serde_json::to_vec(&pod_template(spec)).unwrap_or_default(); // no-error-ok: a Pod always serialises to memory
    hex::encode(Sha256::digest(template))
}

/// The sandbox pod, meeting the "restricted" Pod Security Standard. Its
/// secret is created afterwards, because the pod's UID owns it.
#[must_use]
pub fn pod(spec: &SandboxSpec) -> Pod {
    let mut pod = pod_template(spec);
    pod.metadata
        .annotations
        .get_or_insert_default()
        .insert(HASH_ANNOTATION.to_string(), spec_hash(spec));
    pod
}

/// The workspace claim. It has no owner, so it outlives the pod.
#[must_use]
pub fn volume(spec: &SandboxSpec) -> PersistentVolumeClaim {
    let size = Quantity(spec.cluster.limits.workspace_size.clone());
    PersistentVolumeClaim {
        metadata: ObjectMeta {
            annotations: Some(identity(spec)),
            ..metadata(spec)
        },
        spec: Some(PersistentVolumeClaimSpec {
            access_modes: Some(vec!["ReadWriteOnce".to_string()]),
            resources: Some(VolumeResourceRequirements {
                requests: Some(BTreeMap::from([("storage".to_string(), size)])),
                ..VolumeResourceRequirements::default()
            }),
            storage_class_name: spec.cluster.storage_class.clone(),
            ..PersistentVolumeClaimSpec::default()
        }),
        ..PersistentVolumeClaim::default()
    }
}

/// The secret holding the credential `values`, owned by the pod with
/// `pod_uid` so the cluster deletes it with that pod.
#[must_use]
pub fn secret(spec: &SandboxSpec, pod_uid: &str, values: &[ResolvedSecret]) -> Secret {
    let metadata = metadata(spec);
    let owner = OwnerReference {
        api_version: "v1".to_string(),
        kind: "Pod".to_string(),
        name: name(spec),
        uid: pod_uid.to_string(),
        ..OwnerReference::default()
    };
    let data = values
        .iter()
        .map(|secret| {
            let value = ByteString(secret.value.clone().into_bytes());
            (secret.name.clone(), value)
        })
        .collect();
    Secret {
        metadata: ObjectMeta {
            owner_references: Some(vec![owner]),
            ..metadata
        },
        data: Some(data),
        type_: Some("Opaque".to_string()),
        ..Secret::default()
    }
}

/// The name all three objects share.
fn name(spec: &SandboxSpec) -> String {
    object_name(&spec.installation, &spec.backend_id, &spec.session_id)
}

/// Name, namespace and labels, common to all three objects.
fn metadata(spec: &SandboxSpec) -> ObjectMeta {
    ObjectMeta {
        name: Some(name(spec)),
        namespace: Some(spec.cluster.namespace.clone()),
        labels: Some(BTreeMap::from([
            (MANAGED_BY_LABEL.to_string(), MANAGED_BY.to_string()),
            (INSTALLATION_LABEL.to_string(), spec.installation.clone()),
        ])),
        ..ObjectMeta::default()
    }
}

/// The annotations saying whose sandbox an object is.
fn identity(spec: &SandboxSpec) -> BTreeMap<String, String> {
    BTreeMap::from([
        (SESSION_ANNOTATION.to_string(), spec.session_id.clone()),
        (BACKEND_ANNOTATION.to_string(), spec.backend_id.clone()),
    ])
}

/// The pod without its own hash.
fn pod_template(spec: &SandboxSpec) -> Pod {
    Pod {
        metadata: ObjectMeta {
            annotations: Some(identity(spec)),
            ..metadata(spec)
        },
        spec: Some(PodSpec {
            automount_service_account_token: Some(false),
            containers: vec![container(spec)],
            image_pull_secrets: spec
                .cluster
                .image_pull_secret
                .as_ref()
                .map(|name| vec![LocalObjectReference { name: name.clone() }]),
            restart_policy: Some("Never".to_string()),
            security_context: Some(PodSecurityContext {
                fs_group: Some(SANDBOX_UID),
                run_as_group: Some(SANDBOX_UID),
                run_as_non_root: Some(true),
                run_as_user: Some(SANDBOX_UID),
                seccomp_profile: Some(SeccompProfile {
                    type_: "RuntimeDefault".to_string(),
                    ..SeccompProfile::default()
                }),
                ..PodSecurityContext::default()
            }),
            service_account_name: spec.cluster.service_account.clone(),
            volumes: Some(vec![Volume {
                name: WORKSPACE_VOLUME.to_string(),
                persistent_volume_claim: Some(PersistentVolumeClaimVolumeSource {
                    claim_name: name(spec),
                    ..PersistentVolumeClaimVolumeSource::default()
                }),
                ..Volume::default()
            }]),
            ..PodSpec::default()
        }),
        ..Pod::default()
    }
}

/// The one container: the lease watch script, on the workspace.
fn container(spec: &SandboxSpec) -> Container {
    let secret_name = name(spec);
    // The image need not know the user, whose home would then be `/`.
    let home = EnvVar {
        name: "HOME".to_string(),
        value: Some("/tmp".to_string()),
        ..EnvVar::default()
    };
    let env = std::iter::once(home)
        .chain(spec.credential_names.iter().map(|name| EnvVar {
            name: name.clone(),
            value_from: Some(EnvVarSource {
                secret_key_ref: Some(SecretKeySelector {
                    name: secret_name.clone(),
                    key: name.clone(),
                    ..SecretKeySelector::default()
                }),
                ..EnvVarSource::default()
            }),
            ..EnvVar::default()
        }))
        .collect();
    let limits = &spec.cluster.limits;
    let resources = BTreeMap::from([
        ("cpu".to_string(), Quantity(limits.cpu.clone())),
        ("memory".to_string(), Quantity(limits.memory.clone())),
    ]);
    Container {
        name: CONTAINER.to_string(),
        image: Some(spec.image.clone()),
        command: Some(vec![
            "sh".to_string(),
            "-c".to_string(),
            POD_LEASE.watch(limits.idle_timeout()),
        ]),
        working_dir: Some(spec.workspace.clone()),
        env: Some(env),
        resources: Some(ResourceRequirements {
            requests: Some(resources.clone()),
            limits: Some(resources),
            ..ResourceRequirements::default()
        }),
        security_context: Some(SecurityContext {
            allow_privilege_escalation: Some(false),
            capabilities: Some(Capabilities {
                drop: Some(vec!["ALL".to_string()]),
                ..Capabilities::default()
            }),
            ..SecurityContext::default()
        }),
        volume_mounts: Some(vec![VolumeMount {
            name: WORKSPACE_VOLUME.to_string(),
            mount_path: spec.workspace.clone(),
            ..VolumeMount::default()
        }]),
        ..Container::default()
    }
}
