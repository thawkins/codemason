//! Keeping the workflow pane current: opening it, choosing a run, and reading
//! that run in the background.
//!
//! A read is a task on the tokio runtime, because
//! [`WorkflowService`](codemason_agent::workflow::WorkflowService) is async. It
//! leaves its result in a slot; the housekeeping pass moves the result into
//! [`WorkflowPane`](crate::workflow_pane::WorkflowPane) and starts the next
//! read. Nothing here reads storage on the calling thread.

use std::path::PathBuf;
use std::sync::{Arc, PoisonError};
use std::time::Instant;

use codemason_agent::workflow::{RunHead, WorkflowError, WorkflowService};

use super::App;
use crate::workflow_pane::{PaneRead, RunView};

/// How many runs the pane offers.
const LISTED_RUNS: usize = 20;

impl App {
    /// Show the workflow pane.
    ///
    /// # Arguments
    ///
    /// * `run` - the run to show, by its id or enough of its start to be
    ///   unique; `None` for the newest run of the focused session's folder.
    pub fn open_workflow_pane(&mut self, run: Option<String>) {
        self.workflow_pane.shown = true;
        self.workflow_pane.select(run);
        self.refresh_workflow_pane();
    }

    /// Show another run in the workflow pane. Clears the view, the selected
    /// step and the note, which belong to the run shown before.
    ///
    /// # Arguments
    ///
    /// * `id` - the run's id.
    pub fn select_workflow_run(&mut self, id: String) {
        self.workflow_pane.select(Some(id));
        self.refresh_workflow_pane();
    }

    /// Adopt a finished read of the workflow pane, and start the next one when
    /// it is due: after a run reported a change, and every 3 seconds. A hidden
    /// pane starts none.
    ///
    /// Called from the housekeeping pass. There is one read at a time; what
    /// changes during a read is read again after it. Outside a tokio runtime
    /// nothing is started, and the next pass does it.
    pub fn refresh_workflow_pane(&mut self) {
        let landed = self
            .workflow_pane
            .slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(read) = landed {
            let folder = self.branch_directory();
            self.workflow_pane.adopt(read, &folder);
        }
        let due = self
            .workflow_pane
            .next_read()
            .is_some_and(|at| at <= Instant::now());
        if !due || self.workflow_pane.is_reading() {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        self.workflow_pane.read_at = Some(Instant::now());
        self.workflow_pane.read_again = false;
        let service = self.workflow_service();
        let folder = self.branch_directory();
        let asked = self.workflow_pane.selected_run.clone();
        let slot = Arc::clone(&self.workflow_pane.slot);
        runtime.spawn(async move {
            let read = read_pane(service, asked, folder).await;
            *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(read);
        });
    }
}

/// Read the list of runs and the run `asked` for, and build its view.
async fn read_pane(service: WorkflowService, asked: Option<String>, folder: PathBuf) -> PaneRead {
    let service = Arc::new(service);
    let (runs, run) = match service.run_heads(LISTED_RUNS).await {
        Ok(runs) => {
            let run = read_run(&service, asked.as_deref(), &runs).await;
            (Some(runs), run)
        }
        Err(e) => (None, Err(e)),
    };
    PaneRead {
        asked,
        folder,
        runs,
        run: run.map_err(|e| e.to_string()),
    }
}

/// Read the run `asked` for, or without one the newest run of the service's
/// folder. `Ok(None)` when that folder has no run.
async fn read_run(
    service: &Arc<WorkflowService>,
    asked: Option<&str>,
    runs: &[RunHead],
) -> Result<Option<RunView>, WorkflowError> {
    let report = match asked {
        Some(run) => service.status(Some(run)).await?,
        None => {
            // `status(None)` compares the folder as stored, so a run stored
            // with another spelling of it is found only among the newest.
            let folders: Vec<String> = runs.iter().map(|run| run.working_dir.clone()).collect();
            let newest = blocking(service, move |service| {
                folders
                    .iter()
                    .position(|folder| service.owns_folder(folder))
            })
            .await?;
            let newest = newest.and_then(|at| runs.get(at));
            match service.status(newest.map(|run| run.id.as_str())).await {
                Ok(report) => report,
                // Without a run named, this only says that there is none.
                Err(WorkflowError::Refused(_)) if newest.is_none() => return Ok(None),
                Err(e) => return Err(e),
            }
        }
    };
    let view = blocking(service, move |service| {
        let own_folder = service.owns_folder(&report.run.working_dir);
        RunView::new(report, own_folder)
    });
    Ok(Some(view.await?))
}

/// Run `work`, which resolves paths or arranges a graph, where it may block.
async fn blocking<T: Send + 'static>(
    service: &Arc<WorkflowService>,
    work: impl FnOnce(&WorkflowService) -> T + Send + 'static,
) -> Result<T, WorkflowError> {
    let service = Arc::clone(service);
    tokio::task::spawn_blocking(move || work(&service))
        .await
        .map_err(|e| WorkflowError::Internal(e.into()))
}
