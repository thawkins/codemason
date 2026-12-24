//! Session-message retention configuration.
//!
//! These types define the `storage` section of codemason's configuration file.
//! Retention is **opt-in**: with no `storage` section, no message is ever
//! expired, and the transcript grows without bound.

use serde::{Deserialize, Serialize};

/// Default number of days a message is kept once retention is enabled.
pub const DEFAULT_MESSAGE_DAYS: u32 = 14;
/// Default number of days an activity-log run is kept once retention is
/// enabled.
pub const DEFAULT_ACTIVITY_DAYS: u32 = 30;
/// Default number of days an Auto-fix event row is kept.
pub const DEFAULT_AUTOFIX_DAYS: u32 = 30;
/// Default number of days a turn's `/undo` workspace snapshot is kept.
pub const DEFAULT_SNAPSHOT_DAYS: u32 = 14;
/// Default number of commits per binding whose Auto-fix rows are kept
/// regardless of age.
pub const DEFAULT_AUTOFIX_COMMITS: u32 = 50;

/// Top-level storage configuration.
///
/// Corresponds to the `storage` key in `codemason.json`.
///
/// ```json
/// { "storage": { "retention": { "enabled": true, "message_days": 14 } } }
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageConfig {
    /// Message-age retention settings.
    #[serde(default)]
    pub retention: RetentionConfig,
}

impl StorageConfig {
    /// `true` when the section is at its default state (retention disabled).
    ///
    /// Used by `Config` serialisation to omit the `storage` key while the
    /// feature is disabled, so a never-toggled config file stays unchanged in
    /// intent.
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.retention.is_default()
    }
}

/// Message-age retention settings.
///
/// When enabled, every message whose `created_at` is older than
/// [`RetentionConfig::message_days`] is deleted from the session store. The
/// session rows themselves are kept, so an old conversation remains listed
/// and resumable with an empty transcript.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetentionConfig {
    /// Whether age-based message expiry runs at startup. Default: `false`.
    #[serde(default)]
    pub enabled: bool,
    /// Days a message is retained before expiry. Default: 14.
    ///
    /// Must be at least 1; a zero-day window would delete every message on
    /// every start, so the loader rejects it rather than silently emptying the
    /// store.
    #[serde(default = "default_message_days")]
    pub message_days: u32,
    /// Days an activity-log run is retained after its last event before
    /// expiry (FR-016). Default: 30.
    ///
    /// Applied at startup only while [`RetentionConfig::enabled`] is set: a
    /// run holds the model messages and tool results of a turn, the same
    /// transcript data message retention guards, so it follows the same
    /// opt-in. Must be at least 1, for the reason `message_days` must.
    #[serde(default = "default_activity_days")]
    pub activity_days: u32,
    /// Days an Auto-fix event row is retained before expiry. Default: 30.
    ///
    /// Auto-fix writes one row per item it acted on, per commit, so a
    /// long-running binding accumulates them without bound. The current
    /// binding's own commit is never pruned whatever its age: dropping it would
    /// make an item the session was already woken about look new again.
    #[serde(default = "default_autofix_days")]
    pub autofix_days: u32,
    /// Commits per binding whose Auto-fix rows are kept whatever their age.
    /// Default: 50.
    ///
    /// The age window alone is not enough: a busy branch can push hundreds of
    /// commits inside it, and a quiet one would lose its short history. Keeping
    /// the newest N commits per binding bounds the rows without emptying the
    /// history of a request that has not moved recently.
    #[serde(default = "default_autofix_commits")]
    pub autofix_commits: u32,
    /// Days the workspace snapshot `/undo` restores is retained. Default: 14.
    ///
    /// Applied at every startup, whether or not [`RetentionConfig::enabled`]
    /// is set: a snapshot is a recovery copy, never the transcript or the
    /// user's own files, and reclaiming its disk space must not require
    /// opting in to message deletion. `0` keeps snapshots forever.
    #[serde(default = "default_snapshot_days")]
    pub snapshot_days: u32,
}

impl Default for RetentionConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            message_days: DEFAULT_MESSAGE_DAYS,
            activity_days: DEFAULT_ACTIVITY_DAYS,
            autofix_days: DEFAULT_AUTOFIX_DAYS,
            autofix_commits: DEFAULT_AUTOFIX_COMMITS,
            snapshot_days: DEFAULT_SNAPSHOT_DAYS,
        }
    }
}

impl RetentionConfig {
    /// `true` when the section is at its default state (disabled, 14 days).
    #[must_use]
    pub fn is_default(&self) -> bool {
        !self.enabled
            && self.message_days == DEFAULT_MESSAGE_DAYS
            && self.activity_days == DEFAULT_ACTIVITY_DAYS
            && self.autofix_days == DEFAULT_AUTOFIX_DAYS
            && self.autofix_commits == DEFAULT_AUTOFIX_COMMITS
            && self.snapshot_days == DEFAULT_SNAPSHOT_DAYS
    }

    /// How old a message may be before startup deletes it, or `None` while
    /// retention is disabled.
    ///
    /// Also `None` for a zero-day window: nothing validates this block when
    /// the config loads, so the window refuses a value that would delete
    /// every message on every start ([`Self::validate`] reports it).
    #[must_use]
    pub fn message_window(&self) -> Option<chrono::Duration> {
        if self.enabled && self.message_days > 0 {
            Some(chrono::Duration::days(i64::from(self.message_days)))
        } else {
            None
        }
    }

    /// How old an activity-log run's last event may be before startup
    /// expires the run, or `None` while retention is disabled (FR-016).
    ///
    /// Also `None` for a zero-day window: nothing validates this block when
    /// the config loads, so the window refuses a value that would expire
    /// every run on every start ([`Self::validate`] reports it).
    #[must_use]
    pub fn activity_window(&self) -> Option<chrono::Duration> {
        if self.enabled && self.activity_days > 0 {
            Some(chrono::Duration::days(i64::from(self.activity_days)))
        } else {
            None
        }
    }

    /// How old a turn's `/undo` snapshot may be before startup removes it, or
    /// `None` when `snapshot_days` is `0` (keep forever).
    ///
    /// Independent of [`RetentionConfig::enabled`].
    #[must_use]
    pub fn snapshot_window(&self) -> Option<std::time::Duration> {
        const DAY_SECS: u64 = 24 * 60 * 60;
        (self.snapshot_days > 0)
            .then(|| std::time::Duration::from_secs(u64::from(self.snapshot_days) * DAY_SECS))
    }

    /// Validate the retention settings and return a list of any problems.
    ///
    /// A zero-day message or activity window would empty that store on every
    /// start, so it is rejected rather than silently emptying the store.
    #[must_use]
    pub fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.message_days == 0 {
            problems.push(
                "storage.retention.message_days must be >= 1 (a zero-day window would \
                 delete every message on every start)"
                    .to_string(),
            );
        }
        if self.activity_days == 0 {
            problems.push(
                "storage.retention.activity_days must be >= 1 (a zero-day window would \
                 expire every activity run on every start)"
                    .to_string(),
            );
        }
        problems
    }
}

fn default_message_days() -> u32 {
    DEFAULT_MESSAGE_DAYS
}

fn default_activity_days() -> u32 {
    DEFAULT_ACTIVITY_DAYS
}

fn default_autofix_days() -> u32 {
    DEFAULT_AUTOFIX_DAYS
}

fn default_snapshot_days() -> u32 {
    DEFAULT_SNAPSHOT_DAYS
}

fn default_autofix_commits() -> u32 {
    DEFAULT_AUTOFIX_COMMITS
}
