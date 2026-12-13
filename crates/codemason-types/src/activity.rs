//! Activity-log event schema and event types.
//!
//! This module defines the **durable execution facts** recorded by the
//! activity logging subsystem (see the `maka` spec, SPEC.md). An
//! [`ActivityEvent`] is an immutable, self-describing record of a single
//! execution fact - a model message, a tool call, a tool result, a permission
//! decision, a checkpoint, or a termination - appended to a run's append-only
//! event log before it is projected into any user-facing or derived state
//! (FR-001).
//!
//! Each event carries:
//!
//! - an immutable [`EventId`] (FR-002),
//! - a monotonically increasing per-run sequence number [`ActivityEvent::seq`]
//!   (FR-002),
//! - the [`RunId`] it belongs to,
//! - a `schema_version` field so logs remain
//!   replayable across version upgrades (NFR-003),
//! - a UTC timestamp,
//! - a typed [`EventKind`] payload describing what happened.
//!
//! The event is self-describing: the [`EventKind`] discriminator, the schema
//! version, and the run identifier travel with every record (NFR-003), so a
//! log written by one version of the system can still be replayed by a later
//! version that understands the older schema.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::id::{EventId, RunId};

/// Schema version stamped on every activity event.
///
/// Bump this when the wire format of any [`EventKind`] payload changes in a
/// way that is not backwards-compatible. The version travels with each event
/// (NFR-003) so older logs remain replayable.
pub const ACTIVITY_EVENT_SCHEMA_VERSION: u32 = 2;

/// The lifecycle state of a run, derived from the event log.
///
/// States transition as events are appended; the run begins [`RunStatus::Active`]
/// and ends in [`RunStatus::Completed`] (turn-termination event), or
/// [`RunStatus::Interrupted`] (termination-on-interruption event, FR-003).
/// Resume moves an interrupted run back to [`RunStatus::Active`] (FR-013).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    /// The run is accepting new events.
    Active,
    /// The run was interrupted (FR-003) and is resumable but not appendable
    /// until a resume operation is initiated (FR-006).
    Interrupted,
    /// The run finished normally and no longer accepts events.
    Completed,
    /// A resume operation found the log inconsistent and the run cannot be
    /// recovered (FR-011).
    Unrecoverable,
    /// The run's derived state is being rebuilt from the event log (FR-014);
    /// rollback, resume, and append are blocked while in this state.
    Rebuilding,
    /// The run was rolled back to a checkpoint; events after the checkpoint
    /// are retained for audit (FR-007) but ignored for the projection.
    RolledBack,
}

/// Why a run terminated.
///
/// Carried by [`EventKind::Termination`] events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminationReason {
    /// The turn completed normally.
    Completed,
    /// The run was interrupted by a crash, process exit, or explicit abort
    /// (FR-003).
    Interrupted,
    /// The operator explicitly aborted the run.
    Aborted,
}

impl TerminationReason {
    /// The [`RunStatus`] a run takes after terminating with this reason.
    ///
    /// Single source of truth for the reason-to-status mapping used by the
    /// storage layer's status queries.
    #[must_use]
    pub fn derived_status(self) -> RunStatus {
        match self {
            Self::Completed => RunStatus::Completed,
            Self::Interrupted | Self::Aborted => RunStatus::Interrupted,
        }
    }
}

/// A sandbox boundary crossed by a tool, recorded with a permission decision
/// (FR-005).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoundaryTarget {
    /// The local file system.
    FileSystem,
    /// A shell command execution.
    Shell,
    /// A network endpoint.
    Network,
    /// An external Model Context Protocol server.
    Mcp,
    /// Another named boundary not covered above.
    Other(String),
}

/// A principal that made a permission decision (FR-005).
///
/// Typically the human operator, but may be an automated policy engine in
/// autonomous modes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Principal {
    /// The human operator approved or denied the action.
    Operator,
    /// An automated policy engine decided the action.
    Policy,
}

/// The typed payload of an activity-log event.
///
/// Each variant corresponds to one category of execution fact captured by
/// the append-only log. Variants are intentionally exhaustive: future event
/// kinds add new variants and bump [`ACTIVITY_EVENT_SCHEMA_VERSION`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EventKind {
    /// A model message was produced or received (FR-001).
    ModelMessage {
        /// The role of the message author (`user`, `assistant`, etc.).
        role: String,
        /// The message content, as a serialised blob (text or structured).
        content: String,
        /// The provider-assigned message identifier, if any.
        message_id: Option<String>,
    },
    /// One model response finished: how it ended and how large it was.
    ///
    /// Recorded after every model call so a step that ended a turn can be
    /// compared with normal tool-calling steps when a loop stalls. Added in
    /// schema version 2.
    ModelStep(ModelStep),
    /// A tool was invoked (FR-004). Paired with a later
    /// [`EventKind::ToolResult`] event sharing the same `tool_call_id`.
    ToolCall {
        /// Identifier shared with the matching result event (FR-004).
        tool_call_id: String,
        /// Name of the tool invoked.
        tool: String,
        /// Raw JSON arguments for the call.
        args: String,
    },
    /// A tool call completed (FR-004). Paired with the preceding
    /// [`EventKind::ToolCall`] event sharing the same `tool_call_id`.
    ToolResult {
        /// Identifier shared with the matching invocation event (FR-004).
        tool_call_id: String,
        /// The tool that produced this result.
        tool: String,
        /// Whether the call succeeded.
        success: bool,
        /// The result content, or an error message on failure.
        content: String,
    },
    /// A permission decision was made for a boundary-crossing tool (FR-005).
    PermissionDecision {
        /// The tool the decision applies to.
        tool: String,
        /// Who made the decision.
        principal: Principal,
        /// The boundary the tool crosses.
        boundary: BoundaryTarget,
        /// Whether permission was granted.
        granted: bool,
    },
    /// A named checkpoint was recorded (FR-008).
    Checkpoint {
        /// Operator-assigned or auto-generated checkpoint name.
        name: String,
        /// Sequence number the checkpoint was taken at.
        seq: u64,
    },
    /// A run terminated (FR-003), either by completing or by being
    /// interrupted.
    Termination {
        /// Why the run terminated.
        reason: TerminationReason,
        /// The sequence number at which the run stopped.
        seq: u64,
    },
    /// A new run was branched from a checkpoint of an existing run (FR-018).
    BranchOrigin {
        /// The run the branch was taken from.
        source_run_id: RunId,
        /// The sequence number in the source run the branch was taken at.
        source_seq: u64,
    },
    /// An attempted mutation of a committed event was rejected (FR-010).
    MutationRejected {
        /// The sequence number of the event that was the target of the
        /// rejected mutation.
        target_seq: u64,
        /// Description of the attempted mutation.
        attempted: String,
    },
    /// A lifecycle event such as retention expiry (FR-016) or run completion
    /// retention (FR-015).
    Lifecycle {
        /// What lifecycle event occurred.
        event: String,
    },
}

/// Payload of [`EventKind::ModelStep`]: the outcome of one model response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelStep {
    /// The agent-loop step number within the turn (1-based).
    pub step: u64,
    /// The model that answered, as `provider/model`.
    pub model: String,
    /// The finish reason label (`stop`, `tool_use`, `length`,
    /// `content_filter`, `cancelled`, `truncation`, or `none` when the
    /// provider sent no finish signal).
    pub finish_reason: String,
    /// Provider-reported input tokens for this call (0 when not reported).
    pub input_tokens: u64,
    /// Provider-reported output tokens for this call (0 when not reported).
    pub output_tokens: u64,
    /// Bytes of visible text delivered to the loop.
    pub text_bytes: u64,
    /// Bytes of reasoning text delivered to the loop.
    pub reasoning_bytes: u64,
    /// Number of tool calls the response carried.
    pub tool_calls: u64,
    /// Wall-clock time of the model call, in milliseconds.
    pub elapsed_ms: u64,
}

/// Lifecycle marker appended when a run is resumed (FR-013).
///
/// The string is the shared vocabulary between the storage layer (which
/// writes it) and the projection (which transitions a run back to
/// [`RunStatus::Active`] on seeing it); keep them in sync through this
/// constant rather than repeating the literal.
pub const LIFECYCLE_RESUMED: &str = "resumed";

/// An immutable, self-describing record of a single execution fact.
///
/// Persisted to the append-only event log before being projected into any
/// derived state (FR-001). Every event carries its type, schema version, and
/// run identifier so the log remains replayable across version upgrades
/// (NFR-003).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActivityEvent {
    /// Immutable identifier for this event (FR-002).
    pub id: EventId,
    /// The run this event belongs to.
    pub run_id: RunId,
    /// Monotonically increasing per-run sequence number (FR-002).
    pub seq: u64,
    /// Schema version of this event's payload (NFR-003).
    pub schema_version: u32,
    /// UTC timestamp when the event was recorded.
    pub timestamp: DateTime<Utc>,
    /// The typed payload describing what happened.
    pub kind: EventKind,
}

impl ActivityEvent {
    /// Creates a new activity event with the current schema version and a
    /// fresh [`EventId`].
    ///
    /// The caller is responsible for assigning the per-run `seq` (T-003) and
    /// ensuring it is monotonic.
    #[must_use]
    pub fn new(run_id: RunId, seq: u64, kind: EventKind) -> Self {
        Self {
            id: EventId::new(),
            run_id,
            seq,
            schema_version: ACTIVITY_EVENT_SCHEMA_VERSION,
            timestamp: Utc::now(),
            kind,
        }
    }
}

impl EventKind {
    /// JSON discriminator for [`EventKind::ToolCall`] (the `kind` tag value in
    /// the serialised form, `"tool_call"`), used by the activity store's
    /// targeted lookup (M-003).
    #[must_use]
    pub fn tool_call_discriminator() -> &'static str {
        "tool_call"
    }

    /// JSON discriminator for [`EventKind::ToolResult`] (the `kind` tag value
    /// in the serialised form, `"tool_result"`), used by the activity store's
    /// targeted lookup (M-003).
    #[must_use]
    pub fn tool_result_discriminator() -> &'static str {
        "tool_result"
    }

    /// JSON discriminator for [`EventKind::Checkpoint`] (the `kind` tag value
    /// in the serialised form, `"checkpoint"`), used by the activity store's
    /// targeted lookup (M-003).
    #[must_use]
    pub fn checkpoint_discriminator() -> &'static str {
        "checkpoint"
    }

    /// JSON discriminator for [`EventKind::Termination`] (the `kind` tag value
    /// in the serialised form, `"termination"`), used by the activity store's
    /// targeted lookup (M-003).
    #[must_use]
    pub fn termination_discriminator() -> &'static str {
        "termination"
    }

    /// JSON discriminator for the `"resumed"` lifecycle event (the `kind` tag
    /// value in the serialised form, `"lifecycle"`), used by the activity
    /// store's targeted status lookup (M-003 / FR-013).
    #[must_use]
    pub fn lifecycle_resumed_discriminator() -> &'static str {
        "lifecycle"
    }
}
