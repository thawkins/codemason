//! Scheduled-job run records: where a job comes from, what started a run, how
//! it ended and the record kept of it.
//!
//! The durable store lives in `codemason-storage`
//! (`Storage::start_scheduled_run` et al.). Timestamps are stored as RFC 3339
//! (UTC) strings in SQLite and carried here as [`chrono::DateTime<Utc>`].
//! Depends on `chrono` and `serde`.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Where a job is defined.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobSource {
    /// Created in the app.
    App,
    /// Declared in the user config.
    Config,
}

impl JobSource {
    /// The stable lowercase label persisted and rendered.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Config => "config",
        }
    }

    /// Parse a stored label back into a source, defaulting to [`Self::Config`]
    /// for an unrecognised value so a corrupt row never fails a read.
    #[must_use]
    pub fn from_label(label: &str) -> Self {
        match label {
            "app" => Self::App,
            _ => Self::Config,
        }
    }
}

impl std::fmt::Display for JobSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What started a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunTrigger {
    /// An inbound webhook POST.
    Webhook,
    /// The job's due time was reached.
    Schedule,
    /// A person asked for the run.
    Manual,
}

impl RunTrigger {
    /// The stable lowercase label persisted and rendered.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Webhook => "webhook",
            Self::Schedule => "schedule",
            Self::Manual => "manual",
        }
    }

    /// Parse a stored label back into a trigger, defaulting to [`Self::Manual`]
    /// for an unrecognised value so a corrupt row never fails a read.
    #[must_use]
    pub fn from_label(label: &str) -> Self {
        match label {
            "webhook" => Self::Webhook,
            "schedule" => Self::Schedule,
            _ => Self::Manual,
        }
    }
}

impl std::fmt::Display for RunTrigger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOutcome {
    /// The run completed successfully.
    Success,
    /// The run failed (agent error, provisioning failure, or dispatch error).
    Error,
    /// The run was cancelled before completion.
    Cancelled,
    /// The run never started because an earlier one was still going.
    Skipped,
}

impl RunOutcome {
    /// The stable lowercase label persisted and rendered.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Error => "error",
            Self::Cancelled => "cancelled",
            Self::Skipped => "skipped",
        }
    }

    /// Parse a stored label back into an outcome, defaulting to [`Self::Error`]
    /// for an unrecognised value so a corrupt row never reads as a success.
    #[must_use]
    pub fn from_label(label: &str) -> Self {
        match label {
            "success" => Self::Success,
            "cancelled" => Self::Cancelled,
            "skipped" => Self::Skipped,
            _ => Self::Error,
        }
    }
}

impl std::fmt::Display for RunOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The durable record of one run of a scheduled job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledRun {
    /// Unique run identifier.
    pub id: String,
    /// Where the job is defined.
    pub source: JobSource,
    /// The job this run belongs to.
    pub job_id: String,
    /// Folder the run works in.
    pub directory: String,
    /// What started the run.
    pub trigger: RunTrigger,
    /// When the run started (UTC).
    pub started_at: DateTime<Utc>,
    /// When the run ended (UTC), or `None` while running.
    pub ended_at: Option<DateTime<Utc>>,
    /// How the run ended, or `None` while running.
    pub outcome: Option<RunOutcome>,
    /// The execution backend the run's agent worked in.
    pub backend: String,
    /// A reference to the run output: a child session id or an output-file path.
    pub output_ref: Option<String>,
    /// The session the run's agent works in.
    pub session_id: Option<String>,
    /// Why the run ended that way, if a reason was given.
    pub detail: Option<String>,
    /// The run is paused, so it does not hold back the next one.
    pub suspended: bool,
}

impl ScheduledRun {
    /// Create a run record started now with no terminal state yet.
    ///
    /// Takes the run `id`, the job's `source` and `job_id`, the run folder
    /// `directory`, what started it and the execution `backend`.
    #[must_use]
    pub fn start(
        id: String,
        source: JobSource,
        job_id: String,
        directory: String,
        trigger: RunTrigger,
        backend: String,
    ) -> Self {
        Self {
            id,
            source,
            job_id,
            directory,
            trigger,
            started_at: Utc::now(),
            ended_at: None,
            outcome: None,
            backend,
            output_ref: None,
            session_id: None,
            detail: None,
            suspended: false,
        }
    }

    /// Whether the run has reached a terminal state.
    #[must_use]
    pub const fn is_terminal(&self) -> bool {
        self.ended_at.is_some()
    }
}
