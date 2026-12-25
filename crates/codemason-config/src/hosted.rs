//! Configuration of the hosted sandbox backends, whose containers live on
//! another system (spec `k8sspec` section 7.1).
//!
//! [`SandboxLimits`] holds what every hosted backend has; each backend adds its
//! own block around it. Depends on `serde` only.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// The shortest idle timeout a sandbox may have, in minutes.
const MIN_IDLE_TIMEOUT_MINUTES: u32 = 10;

/// The five fields every hosted backend has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SandboxLimits {
    /// Size of the workspace, as a quantity such as `10Gi`.
    pub workspace_size: String,
    /// CPU request and limit.
    pub cpu: String,
    /// Memory request and limit, as a quantity such as `2Gi`.
    pub memory: String,
    /// Minutes without a tool call after which the sandbox stops. Read it
    /// through [`SandboxLimits::idle_timeout`], which applies the minimum.
    pub idle_timeout_minutes: u32,
    /// Days a workspace is kept after its session ends; 0 deletes it with the
    /// session.
    pub keep_workspace_days: u32,
}

impl Default for SandboxLimits {
    fn default() -> Self {
        Self {
            workspace_size: "10Gi".to_string(),
            cpu: "1".to_string(),
            memory: "2Gi".to_string(),
            idle_timeout_minutes: 60,
            keep_workspace_days: 7,
        }
    }
}

impl SandboxLimits {
    /// `idle_timeout_minutes`, at least 10.
    #[must_use]
    pub fn idle_timeout(&self) -> Duration {
        let minutes = self.idle_timeout_minutes.max(MIN_IDLE_TIMEOUT_MINUTES);
        Duration::from_secs(u64::from(minutes) * 60)
    }

    /// `keep_workspace_days` as a duration.
    #[must_use]
    pub fn keep_workspace(&self) -> Duration {
        Duration::from_secs(u64::from(self.keep_workspace_days) * 86_400)
    }
}

/// The `kubernetes` block of a `backends` entry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KubernetesBackendConfig {
    /// The kubeconfig context. Required, never guessed.
    #[serde(default)]
    pub context: String,
    /// The namespace, which must exist. Required, never guessed.
    #[serde(default)]
    pub namespace: String,
    /// Kubeconfig file; `$KUBECONFIG`, else `~/.kube/config`, when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig: Option<String>,
    /// Storage class of the workspace; the cluster's default when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_class: Option<String>,
    /// Service account of the sandbox; the namespace's default when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_account: Option<String>,
    /// Secret used to pull the image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_pull_secret: Option<String>,
    /// Size, resource and lifetime limits.
    #[serde(flatten)]
    pub limits: SandboxLimits,
}

impl KubernetesBackendConfig {
    /// The first problem, naming the field, or `Ok`.
    ///
    /// # Errors
    ///
    /// Returns a message when `context` or `namespace` is missing or blank.
    pub fn validate(&self) -> Result<(), String> {
        if self.context.trim().is_empty() {
            return Err("no `context` set in the `kubernetes` block".to_string());
        }
        if self.namespace.trim().is_empty() {
            return Err("no `namespace` set in the `kubernetes` block".to_string());
        }
        Ok(())
    }
}
