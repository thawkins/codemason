//! The `scheduled` block: jobs that run an agent on a schedule or on a webhook
//! (spec `openhands` T-016; FR-013, FR-014, FR-033).
//!
//! Loaded from the optional `"scheduled"` block in `codemason.json`. The block
//! declares each job (a named, schedulable or webhook-triggered agent run), its
//! execution backend, and optional third-party dispatch targets. It switches
//! these config jobs only: with `enabled: false` none of them ticks or accepts
//! a webhook, and one started by hand is refused.
//!
//! ```jsonc
//! {
//!   "scheduled": {
//!     "enabled": true,             // switch for the config jobs; default true
//!     "run_history_cap": 500,      // per-job run records retained
//!     "scheduler_tick_secs": 30,   // scheduler tick interval
//!     "jobs": [
//!       {
//!         "id": "on-issue",        // unique id (also the webhook URL segment)
//!         "agent": "general",      // agent to run
//!         "prompt": "Triage issue {{payload}}",
//!         // or, in place of "agent", "prompt" and "backend":
//!         // "workflow": { "name": "triage-issue", "inputs": { "issue": "x" } },
//!         "trigger": { "kind": "webhook" },        // or { "kind": "schedule", "schedule": "every 2m" }
//!         "webhook_secret_env": "ON_ISSUE_WEBHOOK_SECRET", // required to accept webhooks
//!         "backend": "local",      // where the agent's commands run; default local
//!         "directory": "~/Projects/site", // folder the run works in; optional
//!         "dispatch": [
//!           {
//!             "kind": "slack",
//!             "url": "https://hooks.slack.com/...", // without it nobody is told
//!             "target": "alerts",                   // channel, repository or project
//!             "token_env": "SLACK_BOT_TOKEN"        // optional
//!           }
//!         ]
//!       }
//!     ]
//!   }
//! }
//! ```
//!
//! # Secret safety
//!
//! A dispatch target names the environment variable its credential is read from
//! (`token_env`), and a job names the one holding its webhook secret
//! (`webhook_secret_env`); neither value is ever stored in the config file
//! (FR-035). A target of any kind without a `url` is inert, not an error.

use std::path::PathBuf;

use codemason_types::JobWorkflow;
use serde::{Deserialize, Serialize};

/// The `scheduled` block (FR-013, FR-014, FR-018, FR-033).
///
/// Every field uses `serde(default)` so a partial `scheduled` block overlays
/// the compiled defaults; the whole section is omitted from serialisation when
/// the value is `None` on the parent [`Config`](crate::Config).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScheduledConfig {
    /// Switch for the jobs of this block. When `false`, none of them is run by
    /// the scheduler or accepts a webhook, and one started by hand is refused.
    /// Default: `true`.
    #[serde(default = "crate::config::default_true")]
    pub enabled: bool,
    /// Maximum number of run-history records retained per job. Older
    /// records are pruned when the cap is exceeded. Default: 500.
    #[serde(default = "default_run_history_cap")]
    pub run_history_cap: usize,
    /// Scheduler tick interval in seconds. Due jobs are evaluated once
    /// per tick. Default: 30.
    #[serde(default = "default_scheduler_tick_secs")]
    pub scheduler_tick_secs: u64,
    /// The declared jobs, in declaration order. Of several with
    /// one id, ignoring case, the first is used.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jobs: Vec<ConfigJob>,
    /// Optional override of the directory holding per-job run output.
    /// When `None`, output is written under `log/scheduled/` in the folder the
    /// job runs in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_dir: Option<PathBuf>,
    /// The absolute path of the file this block was read from, so that file can
    /// be named to the user as the one to edit. `None` for a block that comes
    /// from no file, such as `CODEMASON_CONFIG_CONTENT`.
    #[serde(skip)]
    pub file: Option<PathBuf>,
}

impl Default for ScheduledConfig {
    fn default() -> Self {
        Self {
            enabled: crate::config::default_true(),
            run_history_cap: default_run_history_cap(),
            scheduler_tick_secs: default_scheduler_tick_secs(),
            jobs: Vec::new(),
            output_dir: None,
            file: None,
        }
    }
}

impl ScheduledConfig {
    /// Returns `true` when the jobs of the block are enabled (FR-013, FR-014).
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Look up a job by id (case-insensitive).
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&ConfigJob> {
        self.jobs.iter().find(|a| a.id.eq_ignore_ascii_case(id))
    }
}

/// A named, schedulable or webhook-triggered agent run (FR-013, FR-014).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConfigJob {
    /// Unique identifier; also the `<id>` of the webhook route
    /// `/scheduled/<id>/webhook`.
    pub id: String,
    /// Display name (defaults to the id when omitted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The agent to run. Defaults to the configured `default_agent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The prompt template. `{{payload}}` is substituted with the trigger
    /// payload (the webhook JSON body, rendered as text). Defaults to an empty
    /// prompt.
    #[serde(default)]
    pub prompt: String,
    /// The workflow the job runs, in place of `agent` and `prompt`. A job that
    /// sets it together with `agent`, `prompt` or `backend` never runs (see
    /// [`ConfigJob::conflict`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<JobWorkflow>,
    /// How the run is triggered.
    pub trigger: JobTrigger,
    /// The execution backend of the run's agent (FR-033): a kind or the id of
    /// a `backends` entry. Any other value fails the run. `None` means `local`,
    /// the host, also when `execution_backend` names a sandbox. Sub-agents of a
    /// sandboxed job work in the same backend; those of a `local` one follow
    /// `execution_backend`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    /// Third-party dispatch targets notified when the run reaches a terminal
    /// state. Empty means no dispatch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dispatch: Vec<DispatchTarget>,
    /// Whether the job is active. Default: `true`.
    #[serde(default = "crate::config::default_true")]
    pub enabled: bool,
    /// The environment variable holding this job's webhook secret.
    ///
    /// `POST /scheduled/<id>/webhook` is public, so it is accepted only with
    /// `Authorization: Bearer <secret>` or a GitHub-style
    /// `X-Hub-Signature-256: sha256=<hex HMAC-SHA256 of the body>`. Without a
    /// configured, non-empty secret every webhook request is refused. Like a
    /// dispatch `token_env`, the value itself never appears in the config file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_secret_env: Option<String>,
    /// The folder the job runs in: an absolute path, or one below the home
    /// folder written `~/...`. Defaults to the folder of whoever starts the run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<PathBuf>,
}

impl ConfigJob {
    /// The display name (`name`, falling back to the id).
    #[must_use]
    pub fn display_name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }

    /// Why the job never runs, when it sets `workflow` together with a field
    /// that only a job of an agent has; `None` for any other job.
    #[must_use]
    pub fn conflict(&self) -> Option<String> {
        self.workflow.as_ref()?;
        let other = [
            ("agent", self.agent.is_some()),
            ("prompt", !self.prompt.is_empty()),
            ("backend", self.backend.is_some()),
        ];
        let (field, _) = other.into_iter().find(|(_, set)| *set)?;
        Some(format!("sets `workflow` together with `{field}`"))
    }

    /// The execution backend of the run's agent (`backend`, or `"local"` when
    /// unset) (FR-033).
    #[must_use]
    pub fn backend_label(&self) -> &str {
        self.backend.as_deref().unwrap_or("local")
    }
}

/// How a [`ConfigJob`] is triggered (FR-013, FR-014).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum JobTrigger {
    /// Fired by an inbound webhook POST to `/scheduled/<id>/webhook` (FR-013).
    Webhook,
    /// Fired when the scheduler reaches the due time (FR-014). Uses the same
    /// schedule grammar as `scheduled_add` (`every 2m`, `at <ts>`, ...).
    Schedule {
        /// The schedule expression, parsed with `codemason_types::parse_schedule`.
        schedule: String,
    },
}

impl JobTrigger {
    /// The stable trigger label used in run-history records (`webhook` /
    /// `schedule`) (FR-018).
    #[must_use]
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Webhook => "webhook",
            Self::Schedule { .. } => "schedule",
        }
    }

    /// The schedule expression, when this is a schedule trigger.
    #[must_use]
    pub fn schedule(&self) -> Option<&str> {
        match self {
            Self::Schedule { schedule } => Some(schedule.as_str()),
            Self::Webhook => None,
        }
    }
}

/// A third-party dispatch target notified on run completion (FR-013).
///
/// The service renders a provider-shaped JSON payload for the kind and POSTs it
/// to the resolved URL. Credentials are named, never stored (FR-035).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DispatchTarget {
    /// The dispatch kind (`slack`, `github`, `linear`, `notion`, or `webhook`
    /// for a generic JSON POST).
    pub kind: String,
    /// The endpoint the payload is posted to. A target without one is inert,
    /// whatever its kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The name of the environment variable holding the bearer token. The value
    /// is read from the environment at dispatch time and never persisted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_env: Option<String>,
    /// A channel / repository / project identifier the provider payload names
    /// (e.g. a Slack channel, a GitHub `owner/repo`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

impl DispatchTarget {
    /// The dispatch kind, lowercased for comparison.
    #[must_use]
    pub fn kind_lower(&self) -> String {
        self.kind.trim().to_ascii_lowercase()
    }
}

/// Default per-job run-history cap.
const fn default_run_history_cap() -> usize {
    500
}

/// Default scheduler tick interval in seconds.
const fn default_scheduler_tick_secs() -> u64 {
    30
}
