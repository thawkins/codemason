//! The Kubernetes sandbox backend (spec `k8sspec`): one pod, one workspace
//! volume and one secret per session.

mod manifest;

pub use manifest::{SandboxSpec, pod, secret, selector, spec_hash, volume};
