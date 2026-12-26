//! The [`JobHandler`] of scheduled research updates, which the job engine runs
//! instead of an agent.
//!
//! An update works on the items of the job's own folder, whatever project is
//! open, and holds the claim of its item from [`JobHandler::prepare`] to its
//! end.
//!
//! Dependencies: `codemason-agent` (the job engine, session processor),
//! `codemason-research` (the item claim) and [`super::research_schedule`].

use std::sync::Arc;

use codemason_agent::scheduled::Job;
use codemason_agent::scheduled::handler::{HandlerRun, JobHandler, RESEARCH_AGENT};
use codemason_agent::session::processor::SessionProcessor;
use codemason_research::run_claim::ItemRunClaim;

use super::research_schedule::{ScheduleDeps, parse_research_cron_prompt, run_scheduled_update};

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

impl JobHandler for ResearchUpdates {
    fn agent(&self) -> &str {
        RESEARCH_AGENT
    }

    fn prepare(&self, job: &Job) -> Result<HandlerRun, String> {
        let Some((name, notify_always)) = parse_research_cron_prompt(&job.prompt) else {
            return Err(format!(
                "`{}` is not a research schedule prompt (expected `/research update <name>`)",
                job.prompt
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
            let _claim = claim;
            let deps = ScheduleDeps::from_processor(&processor, &folder);
            let alert = run_scheduled_update(&deps, &folder, &name, notify_always).await?;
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
