//! The [`JobHandler`] of scheduled research updates, which the job engine runs
//! instead of an agent.
//!
//! An update works on the items of the job's own folder, whatever project is
//! open, and holds the claim of its item from [`JobHandler::prepare`] to its
//! end.
//!
//! The update runs in a task of its own, so that dropping its work stops the
//! research run instead of cutting it off: the run puts its item back first,
//! and only then is the claim released.
//!
//! Dependencies: `codemason-agent` (the job engine, session processor),
//! `codemason-research` (the item claim, the run's cancel handle),
//! [`super::research_schedule`] and `tokio`.

use std::sync::Arc;

use codemason_agent::scheduled::handler::{HandlerRun, JobHandler, RESEARCH_AGENT};
use codemason_agent::scheduled::{Job, Work};
use codemason_agent::session::processor::SessionProcessor;
use codemason_research::RunCancel;
use codemason_research::run_claim::ItemRunClaim;

use super::research_schedule::{ScheduleDeps, parse_research_job_prompt, run_scheduled_update};

/// Runs the research updates of one process.
pub struct ResearchUpdates {
    processor: Arc<SessionProcessor>,
}

impl ResearchUpdates {
    /// The handler of the process that works with `processor`.
    #[must_use]
    pub fn new(processor: Arc<SessionProcessor>) -> Self {
        Self { processor }
    }
}

impl std::fmt::Debug for ResearchUpdates {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResearchUpdates").finish_non_exhaustive()
    }
}

/// Stops the research run of its handle when it is dropped.
struct CancelOnDrop(RunCancel);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

impl JobHandler for ResearchUpdates {
    fn agent(&self) -> &str {
        RESEARCH_AGENT
    }

    fn prepare(&self, job: &Job) -> Result<HandlerRun, String> {
        let prompt = match &job.work {
            Work::Agent { prompt, .. } => prompt,
            Work::Workflow(_) => return Err("a workflow is not a research update".to_string()),
        };
        let Some((name, notify_always)) = parse_research_job_prompt(prompt) else {
            return Err(format!(
                "`{}` is not a research schedule prompt (expected `/research update <name>`)",
                prompt
            ));
        };
        let folder = job.directory.clone();
        let Some(claim) = ItemRunClaim::try_claim(&folder.join("research"), &name) else {
            return Err(format!(
                "research/{name} is already being run or changed; try again when it finishes"
            ));
        };
        let processor = Arc::clone(&self.processor);
        Ok(Box::pin(async move {
            let cancel = RunCancel::new();
            let _stop = CancelOnDrop(cancel.clone());
            let root = folder.clone();
            let update = tokio::spawn(async move {
                // Released as the task ends, after the run has tidied up.
                let _claim = claim;
                let deps =
                    ScheduleDeps::from_processor(&processor, &root).with_cancel(cancel.clone());
                let alert = run_scheduled_update(&deps, &root, &name, notify_always).await;
                alert.map(|alert| (deps, alert))
            });
            let (deps, alert) = update.await.map_err(|error| {
                tracing::warn!(%error, "research: a scheduled update did not finish");
                "the run stopped unexpectedly".to_string()
            })??;
            let Some(mut alert) = alert else {
                return Ok(Some("no findings changed".to_string()));
            };
            alert.directory = Some(folder.clone());
            // Recorded for the job, whose folder it need not name.
            let line = alert.message(&folder);
            deps.publish(&alert);
            Ok(Some(line))
        }))
    }
}
