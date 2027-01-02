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
    AgentStart, AppJobClaim, AutofixBinding, AutofixClaim, AutofixState, AutofixWakeup,
    BackgroundTaskRow, CancelOutcome, ClaimOutcome, ConversationStats, CycleError, DamagedAppJob,
    DecideOutcome, DedupScope, DiffStats, DriftCheckCounts, DriftCheckRow, Heartbeat, Hold,
    InitiativeMilestone, InitiativeRow, JobApproval, KgEntityRow, KgRelationshipRow, LoopCounts,
    LoopRunState, MemoryRow, MemoryScope, MessageSearchResult, NOTICE_KIND, NewDriftCheck,
    NewWorkflowRun, PR_REVIEW_ABANDONED_AFTER_MINS, PartState, PrReview, PrReviewClaimMode,
    PrReviewFinish, PrReviewState, ProjectSessions, RequestKey, RequestProblem, RunCostSummaryRow,
    RunEnd, RunKind, RunOwner, SCHEMA_VERSION, SESSION_NOTICES_MAX, SavedLoop, ScheduledTimer,
    SessionKind, SessionPresence, SessionRequest, SessionRow, SessionSearchParams, SettleRule,
    Settled, SidebarSection, Storage, StoredCostPart, TaskDerived, TaskRow, TaskUpdateParams,
    TaskView, TimerClaim, TreeCost, TriggerRuleRow, WaitingStep, WaitingWorkflowRun, WorkflowPart,
    WorkflowPartRow, WorkflowPartStatus, WorkflowRunHead, WorkflowRunRow, WorkflowRunStatus,
    WorkflowStepRow, WorkflowStepStatus, compute_task_dag, decrypt_key, detect_cycle, encrypt_key,
};

// The job and run record types of scheduled jobs, re-exported so callers of the
// storage methods need not depend on `codemason-types` directly.
pub use codemason_types::{
    AppJob, JobSource, RunOutcome, RunStanding, RunTrigger, ScheduledRun, WaitKind,
};

// Re-export sanitize module from codemason_types
pub use codemason_types::sanitize;
