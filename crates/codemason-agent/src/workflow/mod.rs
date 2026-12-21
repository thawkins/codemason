//! Running multi-agent workflows.
//!
//! [`discovery`] finds and checks workflow files, [`steps`] runs one step, the
//! runner advances one run and [`service`] is what frontends use. Dependencies:
//! `codemason-workflow` (format and rules), `codemason-config` (folders),
//! `codemason-storage` (run records).

pub mod discovery;
mod progress;
mod runner;
pub mod service;
#[doc(hidden)]
pub mod steps;

pub use discovery::{
    LoadedWorkflow, Scope, WorkflowError, WorkflowInfo, list_workflows, load_workflow,
};
pub use runner::{RunEnd, Timing};
pub use service::{
    Decided, DisplayStatus, RunHandle, RunReport, WaitingApproval, WorkflowService, split_note,
};
pub use steps::{PromptMode, StepResult, parse_verdict};
