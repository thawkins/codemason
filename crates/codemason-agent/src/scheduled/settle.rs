//! Following the runs of jobs whose workflow waits or goes on: announcing an
//! approval, closing the run when its workflow is over, and telling the targets.
//!
//! Any process may do each of these, whichever started the run. The write in
//! storage decides which one does (see `codemason-storage`,
//! `storage/job_workflows.rs`): only the process whose write marked an approval,
//! or closed a run, sends the message. It sends after the write, so if it dies in
//! between the message is lost. The other order could send it twice, or for ever
//! when each process dies there. The approval itself is not lost: the lists show
//! it, and every engine publishes an event for it.
//!
//! Depends on [`JobEngine`] for the config and storage, and on
//! [`notify`](super::notify) to send.

use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use codemason_config::ScheduledConfig;
use codemason_storage::{JobApproval, SettleRule, Settled};
use codemason_types::{JobSource, RunOutcome, ScheduledRun};
use futures::future::join_all;

use super::notify::{notify, notify_waiting};
use super::{JobEngine, run, run_owner};
use crate::event::Event;

/// How long a process whose config lacks a job leaves the end of its run to
/// those that have it and so can tell its targets.
const LEFT_TO_OTHERS: TimeDelta = TimeDelta::minutes(5);

/// How long a tick waits for what there is to settle. When the database is busy
/// for longer, that is left to the next tick.
const READ_WAIT: Duration = Duration::from_millis(500);

impl JobEngine {
    /// Announces the approvals that wait in the runs of jobs, and closes and tells
    /// the runs whose workflow is over at `now`. What fails is logged and tried
    /// again at the next tick, but for a message, which is sent once.
    ///
    /// One short read when no workflow of a job is unfinished.
    pub async fn settle(&self, now: DateTime<Utc>) {
        let read = self.processor.storage_op(|s| {
            let waiting = s.waiting_job_approvals()?;
            Ok((waiting, s.open_job_workflow_runs()?))
        });
        let read = tokio::time::timeout(READ_WAIT, read).await;
        let (waiting, open) = match read {
            Ok(Ok(read)) => read,
            Ok(Err(e)) => {
                tracing::warn!(error = %e, "scheduled jobs: could not read the unfinished runs");
                return;
            }
            Err(_) => {
                tracing::warn!("scheduled jobs: the database is busy; settling at the next tick");
                return;
            }
        };
        self.publish(waiting);
        if open.is_empty() {
            return;
        }
        let config = self.config();
        // Together, so that a slow target holds up the tick only once.
        join_all(open.iter().map(|run| async {
            if let Err(e) = self.settle_run(run, &config, now).await {
                tracing::warn!(run = %run.id, error = %e, "scheduled run: could not settle it");
            }
        }))
        .await;
    }

    /// Settles the run `run` of a job, which is linked to its workflow run, and
    /// sends the messages that this call is to send. Only the targets that the job
    /// has in `config` are told.
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails. Nothing has changed or was sent then.
    pub(super) async fn settle_run(
        &self,
        run: &ScheduledRun,
        config: &ScheduledConfig,
        now: DateTime<Utc>,
    ) -> anyhow::Result<Settled> {
        let job = match run.source {
            JobSource::App => None,
            JobSource::Config => config.get(&run.job_id),
        };
        let targets = job.map_or(&[][..], |job| &job.dispatch);
        // A job of the app is the same for every process.
        let is_known = run.source == JobSource::App || job.is_some();
        // Without a target nobody is told, so that is left to a process whose
        // config names one.
        let announce = !targets.is_empty();
        let ended_before_ms = (!is_known).then(|| (now - LEFT_TO_OTHERS).timestamp_millis());

        let (id, workflow_run) = (run.id.clone(), run.workflow_run_id.clone());
        let (token, stale) = (self.token.clone(), self.timing.stale);
        let (settled, name_step) = self
            .processor
            .storage_op(move |s| {
                let rule = SettleRule {
                    // Not `now`: runners write their signs of life with the clock.
                    at: run_owner(&token, stale),
                    announce,
                    ended_before_ms,
                };
                let settled = s.settle_job_run(&id, &rule)?;
                let name_step = match &settled {
                    Settled::Open { announce } if !announce.is_empty() => {
                        // The approvals are marked by now, so this must not fail.
                        s.waiting_job_approvals().map_or(true, |all| {
                            let of_run = all
                                .iter()
                                .filter(|it| Some(&it.workflow_run) == workflow_run.as_ref());
                            of_run.count().max(announce.len()) > 1
                        })
                    }
                    Settled::Open { .. } | Settled::Closed(_) | Settled::Unchanged => false,
                };
                Ok((settled, name_step))
            })
            .await?;

        match &settled {
            Settled::Open { announce } => {
                let told = announce
                    .iter()
                    .map(|waiting| notify_waiting(targets, run, waiting, name_step));
                join_all(told).await;
            }
            Settled::Closed(closed) => {
                if closed.outcome == Some(RunOutcome::Error) {
                    let reason = closed.detail.as_deref().unwrap_or_default();
                    tracing::warn!(job = %run.job_id, run = %run.id, %reason, "scheduled run failed");
                }
                notify(targets, closed).await;
                if is_known {
                    run::prune_runs(self, run.source, &run.job_id, config.run_history_cap).await;
                }
            }
            Settled::Unchanged => {}
        }
        Ok(settled)
    }

    /// Publishes the approvals that wait now, as [`Self::settle`] does.
    pub(super) async fn publish_waiting(&self) {
        let waiting = self.processor.storage_op(|s| s.waiting_job_approvals());
        match waiting.await {
            Ok(waiting) => self.publish(waiting),
            Err(e) => {
                tracing::warn!(error = %e, "scheduled jobs: could not read the approvals");
            }
        }
    }

    /// Publishes [`Event::JobApprovalWaiting`] for each of `waiting` that this
    /// engine has not published yet, whichever process started the run and whether
    /// or not its targets were told.
    fn publish(&self, waiting: Vec<JobApproval>) {
        for approval in waiting {
            let (run_id, step) = (approval.workflow_run, approval.step);
            let key = (run_id.clone(), step.step.clone(), step.attempt);
            // Never forgotten: another settling may work with an older list.
            if self.published.lock().insert(key) {
                self.processor.event_bus.publish(Event::JobApprovalWaiting {
                    job: format!("{}:{}", approval.source, approval.job_id),
                    workflow: approval.workflow,
                    run_id,
                    step: step.step,
                    attempt: step.attempt,
                    folder: approval.folder,
                });
            }
        }
    }
}
