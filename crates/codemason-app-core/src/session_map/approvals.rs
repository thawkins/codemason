//! Workflow runs that wait for a person, for an approval or for answers, and which session steps of workflows
//! work for.
//!
//! What waits is read from storage and not taken from the events of the runs: a run
//! goes on waiting after a restart, without an open session, and when another process
//! has started it. A decision made elsewhere shows with the next update of the map.
//!
//! Nothing here approves or answers anything; that is done in the workflow.
//!
//! Dependencies: `codemason-storage` for the runs, the parent module for the map's
//! state, and the App, which knows the session that shows a run.

use std::time::{Duration, Instant};

use codemason_storage::{WaitKind, WaitingWorkflowRun};

use super::{MapApproval, Waiting};
use crate::app::App;

/// A run that waits, with the moment since when on the clock of the map.
#[derive(Debug)]
pub(super) struct WaitingRun {
    /// The run as stored.
    row: WaitingWorkflowRun,
    /// Since when it waits. It stays the same for as long as that wait goes on, as it
    /// tells one wait from another.
    since: Instant,
}

impl WaitingRun {
    /// The full id of the run.
    pub(super) fn id(&self) -> &str {
        &self.row.id
    }
}

/// The moment `unix_ms` stands for, or now when the machine's clock does not go back
/// that far.
fn instant_of(unix_ms: i64) -> Instant {
    let now = Instant::now();
    let ago = chrono::Utc::now().timestamp_millis();
    let ago = u64::try_from(ago.saturating_sub(unix_ms)).unwrap_or_default();
    now.checked_sub(Duration::from_millis(ago)).unwrap_or(now)
}

impl App {
    /// Reads which workflow runs wait for an approval. A read that fails keeps the
    /// last ones. The notices about jobs follow in the background.
    pub(crate) fn read_waiting_runs(&mut self) {
        let rows = match self.storage.waiting_workflow_runs() {
            Ok(rows) => rows,
            Err(e) => {
                tracing::warn!(error = %e, "session map: waiting workflow runs not read");
                return;
            }
        };
        // An idle window sleeps on: when no run waits, none of a job does.
        if !rows.is_empty() || self.job_notice().is_some() {
            self.read_job_approvals();
        }
        let before = std::mem::take(&mut self.session_map.waiting_runs);
        let runs = rows.into_iter().map(|row| {
            let known = before.iter().find(|run| run.row == row);
            let since = known.map_or_else(|| instant_of(row.waiting_since_ms), |run| run.since);
            WaitingRun { row, since }
        });
        self.session_map.waiting_runs = runs.collect();
    }

    /// The session that the waiting `run` belongs to. For a run without one, such as
    /// one from the command line, that is the run's own, which is not on the map.
    fn session_of_waiting<'a>(&'a self, run: &'a WaitingRun) -> &'a str {
        let own = &run.row.run_session_id;
        let starter = run.row.starter_session_id.as_ref();
        self.workflow_viewer(own, starter.unwrap_or(own))
    }

    /// What the run with the session `run_session` waits for: an approval when at least
    /// one waits. `None` for a run that is not known to wait.
    pub(crate) fn waits_for_what(&self, run_session: &str) -> Option<WaitKind> {
        let mut runs = self.session_map.waiting_runs.iter();
        let run = runs.find(|run| run.row.run_session_id == run_session)?;
        Some(run.row.kind)
    }

    /// The session to select for the workflow run `run_id`, which waits for an
    /// approval: only with it does the Workflow tab work in the folder of the run.
    ///
    /// # Arguments
    ///
    /// * `run_id` - the full id of the run.
    ///
    /// # Returns
    ///
    /// Its id, open or stored; `None` for a run that waits no more or has no session.
    #[must_use]
    pub fn session_of_waiting_run(&self, run_id: &str) -> Option<String> {
        let mut runs = self.session_map.waiting_runs.iter();
        let run = runs.find(|run| run.row.id == run_id)?;
        let session = self.session_of_waiting(run);
        (session != run.row.run_session_id).then(|| session.to_string())
    }
}

/// The approvals that the runs of session `id` wait for, the longest wait first.
pub(super) fn approvals_of(app: &App, id: &str) -> Vec<MapApproval> {
    let runs = app.session_map.waiting_runs.iter();
    runs.filter(|run| app.session_of_waiting(run) == id)
        .map(|run| MapApproval {
            run_id: run.row.id.clone(),
            since: run.since,
            kind: run.row.kind,
        })
        .collect()
}

/// Whether a workflow run that session `id` started waits for a person.
pub(crate) fn has_waiting_run(app: &App, id: &str) -> bool {
    let mut runs = app.session_map.waiting_runs.iter();
    runs.any(|run| app.session_of_waiting(run) == id)
}

/// Every run that waits for an approval, whether or not its session is on the map.
pub(super) fn all_waits(app: &App) -> Vec<Waiting> {
    let runs = app.session_map.waiting_runs.iter();
    runs.map(|run| Waiting::WorkflowRun {
        run_id: run.row.id.clone(),
        session_id: app.session_of_waiting(run).to_string(),
    })
    .collect()
}

/// The sessions with a run that waits for an approval or with a command step that
/// runs; one can be named more than once.
pub(super) fn sessions_with_runs(app: &App) -> impl Iterator<Item = &str> {
    let waiting = app.session_map.waiting_runs.iter();
    let waiting = waiting.map(|run| app.session_of_waiting(run));
    waiting.chain(sessions_of_commands(app))
}

/// Since when the run `run_id` waits for an approval.
pub(super) fn waits_since(app: &App, run_id: &str) -> Option<Instant> {
    let mut runs = app.session_map.waiting_runs.iter();
    runs.find(|run| run.row.id == run_id).map(|run| run.since)
}

/// Whether a workflow of session `id` runs a command.
pub(super) fn runs_command(app: &App, id: &str) -> bool {
    sessions_of_commands(app).any(|session| session == id)
}

/// The session of each workflow step that runs and is no agent: a command. An agent has
/// a card of its own, which says that it works.
fn sessions_of_commands(app: &App) -> impl Iterator<Item = &str> {
    let steps = app.workflow_steps.iter();
    let commands = steps.filter(|(step, _)| app.active_subagent_task(step).is_none());
    commands.filter_map(|(_, (run, _))| {
        let link = app.workflow_runs.get(run)?;
        Some(app.workflow_viewer(run, &link.starter))
    })
}
