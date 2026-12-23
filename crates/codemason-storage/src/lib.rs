//! `SQLite` persistence layer for codemason
//!
//! This crate provides:
//! - Session storage (conversations, messages, history)
//! - Memory storage (memory blocks, structured memories)
//! - Snapshot storage (file snapshots, diffs)
//! - Team storage (team state, mailboxes, tasks)

#![deny(unsafe_code)]

pub mod activity_log;
pub mod pr_review_owner;
pub mod project;
pub mod snapshot;
pub mod storage;

// Re-export commonly used types
pub use activity_log::{ActivityLog, AppendError, ExpiryRecord};
pub use pr_review_owner::{current_process_owner, owner_is_alive, review_is_abandoned};
pub use project::{
    ProjectRemoteRow, ProjectRow, SessionCheckout, SessionWorktree, default_project_name,
    project_root,
};
pub use snapshot::{IncrementalSnapshot, Snapshot};
pub use storage::{
    AutofixBinding, AutofixClaim, AutofixState, AutofixWakeup, BackgroundTaskRow, CancelOutcome,
    ClaimOutcome, ConversationStats, CronEventRow, CycleError, DecideOutcome, DedupScope,
    DiffStats, DriftCheckCounts, DriftCheckRow, Heartbeat, InitiativeMilestone, InitiativeRow,
    KgEntityRow, KgRelationshipRow, MemoryRow, MemoryScope, MessageSearchResult, NOTICE_KIND,
    NewDriftCheck, NewWorkflowRun, PR_REVIEW_ABANDONED_AFTER_MINS, PrReview, PrReviewClaimMode,
    PrReviewFinish, PrReviewState, ProjectSessions, RequestKey, RequestProblem, RunCostSummaryRow,
    RunOwner, SCHEMA_VERSION, SESSION_NOTICES_MAX, ScheduledTimer, SessionKind, SessionRequest,
    SessionRow, SessionSearchParams, SidebarSection, Storage, TaskDerived, TaskRow,
    TaskUpdateParams, TaskView, TimerClaim, TriggerRuleRow, WorkflowRunHead, WorkflowRunRow,
    WorkflowRunStatus, WorkflowStepRow, WorkflowStepStatus, compute_task_dag, decrypt_key,
    detect_cycle, encrypt_key,
};

// Automation run-history types (spec `openhands` T-016; FR-018). Re-exported
// so callers of the run-history storage methods need not depend on
// `codemason-types` directly.
pub use codemason_types::{AutomationRun, AutomationTrigger, RunOutcome};

// The run record types of scheduled jobs, re-exported for the same reason.
pub use codemason_types::{JobSource, RunTrigger, ScheduledRun};

// Re-export sanitize module from codemason_types
pub use codemason_types::sanitize;
