//! Jobs of the app whose work is not an agent turn.
//!
//! The code of such work can live in a crate that this one cannot depend on,
//! so a process registers a [`JobHandler`] with its engine before it starts
//! it. An engine without the handler leaves the job to one that has it.
//!
//! Depends on [`Job`] and `futures`.

use futures::future::BoxFuture;

use super::Job;

/// The agent name of a research update, which only a handler can run.
pub const RESEARCH_AGENT: &str = "research";

/// The work of one run. It ends with the detail to record, or the reason it failed.
pub type HandlerRun = BoxFuture<'static, Result<Option<String>, String>>;

/// Runs the jobs of the app that have one agent name, instead of an agent.
pub trait JobHandler: Send + Sync {
    /// The agent name of the jobs it runs.
    fn agent(&self) -> &str;

    /// Reserves what `job` needs. Nothing is done until the future is polled,
    /// and dropping it releases everything.
    ///
    /// # Errors
    ///
    /// Why `job` cannot run now.
    fn prepare(&self, job: &Job) -> Result<HandlerRun, String>;
}
