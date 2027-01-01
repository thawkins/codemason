//! Running multi-agent workflows.
//!
//! [`desk`] is how an agent's tools reach an open editor, [`discovery`] finds
//! and checks workflow files, [`files`] opens and saves one, [`steps`] runs one
//! step, the runner advances one run `items` a For each step in it and `team_step`
//! a Team step, `live` tells which runs this process
//! advances, [`service`] is what frontends use and
//! [`render`] turns its answers into text.
//! Dependencies: `codemason-workflow` (format and rules), `codemason-config`
//! (folders), `codemason-storage` (run records).

pub mod desk;
// The desktop step's loop and its lock (phase 5, items 4 and 5) are the building
// blocks of a workflow step that does not exist yet: `codemason_workflow::Step`
// has no `Desktop` variant and no path of the runner calls `run_goal`, so nothing
// can reach them. Hidden until the builder integration lands, as `steps` is.
#[doc(hidden)]
pub mod desktop_lock;
#[doc(hidden)]
pub mod desktop_step;
pub mod discovery;
pub mod files;
mod items;
pub(crate) mod live;
mod progress;
pub mod render;
mod runner;
pub mod service;
#[doc(hidden)]
pub mod steps;
pub mod swarm_save;
pub mod team_step;

pub use discovery::{
    LoadedWorkflow, Scope, WorkflowError, WorkflowInfo, check, list_workflows, load_workflow,
};
pub use files::{Expected, Saved, WorkflowFile, read_file, save_file};
pub use runner::{RunEnd, Timing};
pub use service::{
    Decided, DisplayStatus, PartCount, RunHandle, RunHead, RunReport, WaitingApproval,
    WorkflowService, split_note,
};
pub use steps::{PromptMode, StepResult, parse_verdict};
pub(crate) use team_step::discard_teams_of;
// Frontends split typed inputs with it before `WorkflowService::start`.
pub use codemason_workflow::{InputError, split_inputs};
// What `WorkflowService::cancel` returns.
pub use codemason_storage::CancelOutcome;
