//! The Kubernetes sandbox backend (spec `k8sspec`): one pod, one workspace
//! volume and one secret per session.

mod api;
mod errors;
#[doc(hidden)]
pub mod fake;
mod manifest;

pub use api::{ClusterApi, ClusterError, check_config, connect, exit_code};
#[doc(hidden)]
pub use api::{client_config, exchange};
pub use manifest::{SandboxSpec, pod, secret, selector, spec_hash, volume};
