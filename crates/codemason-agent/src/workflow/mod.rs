//! Running multi-agent workflows.
//!
//! [`discovery`] finds and checks workflow files; [`steps`] runs one step.
//! Later tasks add the runner and the service beside them. Dependencies:
//! `codemason-workflow` (format and rules), `codemason-config` (folders).

pub mod discovery;
#[doc(hidden)]
pub mod steps;

pub use discovery::{
    LoadedWorkflow, Scope, WorkflowError, WorkflowInfo, list_workflows, load_workflow,
};
pub use steps::{PromptMode, StepResult, parse_verdict};
