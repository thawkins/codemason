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
//! A message is sent in a task of its own, so that a slow target holds up neither a
//! tick nor an event. Only who may end the process next waits for it.
//!
//! Depends on [`JobEngine`] for the config and storage, and on
//! [`notify`](super::notify) to send.

use chrono::{DateTime, TimeDelta, Utc};
use codemason_config::ScheduledConfig;
use codemason_storage::{JobApproval, SettleRule, Settled};
use codemason_types::{JobSource, RunOutcome, ScheduledRun};
use futures::future::join_all;
use tokio::task::JoinHandle;

use super::notify::{notify, notify_waiting};
use super::{JobEngine, run, run_owner};
use crate::event::Event;

/// How long a process whose config has no targets for a job leaves the end of its
/// run to those that can tell its targets.
const LEFT_TO_OTHERS: TimeDelta = TimeDelta::minutes(5);

/// Who settles a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Settler {
    /// Any engine, at a tick.
    Tick,
    /// The engine that started the run, whose runner has just stopped.
    Starter,
}

/// A message that is being sent, to nobody if the job has no targets.
#[derive(Debug, Default)]
#[must_use = "a process that ends before it was sent loses it"]
pub(super) struct Message(Option<JoinHandle<()>>);

impl Message {
    /// Sends with `send` in a task of its own.
    fn send(send: impl Future<Output = ()> + Send + 'static) -> Self {
        Self(Some(tokio::spawn(send)))
    }

    /// Waits until every target has answered or was given up.
    pub(super) async fn sent(self) {
        if let Some(task) = self.0
            && let Err(e) = task.await
        {
            tracing::warn!(error = %e, "scheduled run: a notification was not sent");
        }
    }

    /// Lets it go on by itself.
    pub(super) fn detach(self) {}
}

impl JobEngine {
    /// Announces the approvals that wait in the runs of jobs, and closes and tells
    /// the runs whose workflow is over at `now`. What fails is logged and tried
    /// again at the next tick, but for a message, which is sent once. Returns the
    /// messages, without waiting for them.
    ///
    /// One short read when no workflow of a job is unfinished.
    pub(super) async fn settle(&self, now: DateTime<Utc>) -> Vec<Message> {
        let read = self.processor.storage_op(|s| {
            let waiting = s.waiting_job_approvals()?;
            Ok((waiting, s.open_job_workflow_runs()?))
        });
        let read = tokio::time::timeout(self.timing.read_wait, read).await;
        let (waiting, open) = match read {
            Ok(Ok(read)) => read,
            Ok(Err(e)) => {
                tracing::warn!(error = %e, "scheduled jobs: could not read the unfinished runs");
                return Vec::new();
            }
            Err(_) => {
                tracing::warn!("scheduled jobs: the database is busy; settling at the next tick");
                return Vec::new();
            }
        };
        self.publish(waiting);
        if open.is_empty() {
            return Vec::new();
        }
        let config = self.config();
        let settled = open.iter().map(|run| async {
            match self.settle_run(run, &config, now, Settler::Tick).await {
                Ok((_, message)) => Some(message),
                Err(e) => {
                    tracing::warn!(run = %run.id, error = %e, "scheduled run: could not settle it");
                    None
                }
            }
        });
        join_all(settled).await.into_iter().flatten().collect()
    }

    /// Settles the run `run` of a job, which is linked to its workflow run, and
    /// begins to send the messages that this call is to send, which it returns. Only
    /// the targets that the job has in `config` are told.
    ///
    /// # Errors
    ///
    /// Returns an error if the write fails. Nothing has changed or was sent then.
    pub(super) async fn settle_run(
        &self,
        run: &ScheduledRun,
        config: &ScheduledConfig,
        now: DateTime<Utc>,
        by: Settler,
    ) -> anyhow::Result<(Settled, Message)> {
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
        let can_tell = run.source == JobSource::App || announce;
        // The starter goes by its own config, as for a job that runs an agent.
        let is_left = match by {
            Settler::Tick => !can_tell,
            Settler::Starter => !is_known,
        };
        let ended_before_ms = is_left.then(|| (now - LEFT_TO_OTHERS).timestamp_millis());

        let (id, workflow_run) = (run.id.clone(), run.workflow_run_id.clone());
        let (token, stale) = (self.token.clone(), self.timing.stale);
        let live = self.live_runs();
        let (settled, name_step) = self
            .processor
            .storage_op(move |s| {
                // Not `now`: runners write their signs of life with the clock.
                let at = run_owner(&token, stale);
                // After `at` was taken, so that no run of this process is silent for
                // it, however long the database takes.
                live.keep_alive(s, at.now_ms)?;
                let rule = SettleRule {
                    at,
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

        let mut message = Message::default();
        match &settled {
            Settled::Open { announce } if !announce.is_empty() => {
                let (targets, run) = (targets.to_vec(), run.clone());
                let announce = announce.clone();
                message = Message::send(async move {
                    let told = announce
                        .iter()
                        .map(|waiting| notify_waiting(&targets, &run, waiting, name_step));
                    join_all(told).await;
                });
            }
            Settled::Open { .. } | Settled::Unchanged => {}
            Settled::Closed(closed) => {
                if closed.outcome == Some(RunOutcome::Error) {
                    let reason = closed.detail.as_deref().unwrap_or_default();
                    tracing::warn!(job = %run.job_id, run = %run.id, %reason, "scheduled run failed");
                }
                if announce {
                    let (targets, closed) = (targets.to_vec(), closed.clone());
                    message = Message::send(async move { notify(&targets, &closed).await });
                }
                if is_known {
                    run::prune_runs(self, run.source, &run.job_id, config.run_history_cap).await;
                }
            }
        }
        Ok((settled, message))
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
                    kind: step.kind,
                });
            }
        }
    }
}
