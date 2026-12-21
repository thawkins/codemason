//! Running multi-agent workflows: finding and checking workflow files.
//!
//! Later tasks add the step executor, the runner and the service beside
//! [`discovery`]; they share [`WorkflowError`]. Dependencies:
//! `codemason-workflow` (format and rules), `codemason-config` (folders).

pub mod discovery;

pub use discovery::{
    LoadedWorkflow, Scope, WorkflowError, WorkflowInfo, list_workflows, load_workflow,
};
