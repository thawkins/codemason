//! Drift-watcher configuration (spec `driftwatch` FR-001, FR-002).
//!
//! The drift watcher asks a local Laya server whether the agent is still on
//! track and stores the answers. It is off unless the user turns it on with
//! `/drift on`. The section is user-global only: a project file could
//! otherwise redirect agent state to a server of its choosing, so it is
//! stripped from project files on load.

use std::num::NonZeroU32;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Default for [`DriftWatchConfig::every_steps`].
const DEFAULT_EVERY_STEPS: NonZeroU32 = match NonZeroU32::new(5) {
    Some(n) => n,
    None => NonZeroU32::MIN,
};

/// Whether the drift watcher runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriftWatchMode {
    /// The watcher does nothing.
    #[default]
    Off,
    /// The watcher asks Laya and logs the answers; it changes nothing else.
    Log,
}

/// The `drift_watch` section of `codemason.json`.
///
/// ```jsonc
/// {
///   "drift_watch": {
///     "mode": "log",
///     "base_url": "http://127.0.0.1:8000",
///     "model": "typed-decisions",
///     "every_steps": 5
///   }
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DriftWatchConfig {
    /// Whether the watcher runs. Default `off`.
    pub mode: DriftWatchMode,
    /// Base URL of the local Laya server. Must be a loopback address.
    pub base_url: String,
    /// Model name sent to the Laya server.
    pub model: String,
    /// Ask Laya once per this many tool steps. Zero is rejected on parse.
    pub every_steps: NonZeroU32,
}

impl Default for DriftWatchConfig {
    fn default() -> Self {
        Self {
            mode: DriftWatchMode::Off,
            base_url: "http://127.0.0.1:8000".to_string(),
            model: "typed-decisions".to_string(),
            every_steps: DEFAULT_EVERY_STEPS,
        }
    }
}

/// Persist `drift_watch.mode` to the user-global config file and return the
/// path written.
///
/// The section is created when absent and its other keys are kept. This uses
/// [`Config::edit_global_config`](crate::config::Config::edit_global_config)
/// rather than `set_source_value`: the latter writes to the project's file when
/// there is one, and this section is stripped from project files on load, so
/// the switch would have no effect.
///
/// # Errors
///
/// Returns an error if the global config cannot be located, read or written, or
/// if an existing `drift_watch` value is not a JSON object.
pub fn persist_mode(mode: DriftWatchMode) -> anyhow::Result<PathBuf> {
    let mode = serde_json::to_value(mode)?;
    crate::config::Config::edit_global_config(|root| {
        let section = root
            .entry("drift_watch")
            .or_insert_with(|| serde_json::json!({}))
            .as_object_mut()
            .ok_or_else(|| {
                anyhow::anyhow!("`drift_watch` in the global config is not an object")
            })?;
        if section.get("mode") == Some(&mode) {
            return Ok(false);
        }
        section.insert("mode".to_string(), mode);
        Ok(true)
    })
}
