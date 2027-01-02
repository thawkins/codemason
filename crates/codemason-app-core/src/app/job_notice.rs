//! The approvals that wait in workflow runs of scheduled jobs, and which of them the
//! person was told about.
//!
//! Nobody watches the run of a job, so the frontend shows a notice for each approval.
//! What waits is always read from storage, in the background. An event of the job
//! engine only says that it is time to read: the frontend can lose it and the engine
//! does not repeat it, and it can arrive after the answer. The app also reads after it
//! has lost events, whenever it reads its waiting runs, and now and then while a notice
//! is shown, as nothing tells it of an answer in another process.
//!
//! Nothing here answers an approval; that is done in the workflow.
//!
//! Dependencies: `codemason-storage` for the approvals and `codemason-agent` for how
//! text from files is shown.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use codemason_agent::workflow::render;
use codemason_storage::{JobApproval, WaitKind};
use tokio::task::JoinHandle;

use super::App;

/// The time until the app looks again while a notice is shown, or after a read failed.
const LOOK_AGAIN: Duration = Duration::from_secs(10);

/// An approval or a form that waits in the run of a job.
///
/// It does not hold the text of it, which can quote the output of steps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobNotice {
    /// The job's id.
    pub job: String,
    /// Name of the workflow.
    pub workflow: String,
    /// Id of the workflow run.
    pub run_id: String,
    /// The approval's step.
    pub step: String,
    /// The attempt of `step` that asks, from 1.
    pub attempt: u32,
    /// The folder that the run works in.
    pub folder: String,
    /// Whether the step asks for an approval or for the answers to a form.
    pub kind: WaitKind,
}

impl From<JobApproval> for JobNotice {
    fn from(approval: JobApproval) -> Self {
        Self {
            job: approval.job_id,
            workflow: approval.workflow,
            run_id: approval.workflow_run,
            step: approval.step.step,
            attempt: approval.step.attempt,
            folder: approval.folder,
            kind: approval.step.kind,
        }
    }
}

impl JobNotice {
    /// What tells one approval from all others, also from an earlier one of its step.
    fn key(&self) -> ApprovalKey {
        (self.run_id.clone(), self.step.clone(), self.attempt)
    }

    /// The line that the person reads. The names come from files: what would not be
    /// seen in them, or would break the line, is written out.
    #[must_use]
    pub fn message(&self) -> String {
        let what = match self.kind {
            WaitKind::Approval => "approval",
            WaitKind::Answer => "an answer",
        };
        let line = format!(
            "Job `{}` waits for {what}: step `{}` in {}",
            self.job, self.step, self.folder
        );
        let line = render::visible(&line);
        line.replace('\n', "\\u{a}").replace('\t', "\\u{9}")
    }
}

/// The run, the step and its attempt.
type ApprovalKey = (String, String, u32);

/// What the app knows of the approvals in jobs.
#[derive(Debug, Default)]
pub(super) struct JobNotices {
    /// Those to show, the longest wait first.
    waiting: Vec<JobNotice>,
    /// Those that the person has put away. They do not come back in this app.
    dismissed: HashSet<ApprovalKey>,
    /// When to read next.
    due: Option<Instant>,
    /// The read on its way. There is one at a time.
    read: Option<JoinHandle<anyhow::Result<Vec<JobApproval>>>>,
    /// The number of lost events when it was last looked at.
    seen_lag: u64,
}

impl JobNotices {
    /// Whether a read has not landed yet.
    pub(super) const fn is_reading(&self) -> bool {
        self.read.is_some()
    }

    /// When the next read is due, unless one is on its way.
    pub(super) fn next_read(&self) -> Option<Instant> {
        self.due.filter(|_| !self.is_reading())
    }
}

impl App {
    /// The approval in a job to tell the person about: the one that waits longest of
    /// those not put away.
    #[must_use]
    pub fn job_notice(&self) -> Option<&JobNotice> {
        self.job_notices.waiting.first()
    }

    /// Put [`Self::job_notice`] away, for as long as this app runs. The approval goes
    /// on waiting.
    pub fn dismiss_job_notice(&mut self) {
        let notices = &mut self.job_notices;
        if !notices.waiting.is_empty() {
            let notice = notices.waiting.remove(0);
            notices.dismissed.insert(notice.key());
        }
    }

    /// Have the next housekeeping pass read which approvals in jobs wait.
    pub(crate) fn read_job_approvals(&mut self) {
        self.job_notices.due = Some(Instant::now());
    }

    /// Whether nothing is to be read now, so that a test can look at the result.
    #[doc(hidden)]
    #[must_use]
    pub fn has_read_job_approvals(&self) -> bool {
        let notices = &self.job_notices;
        !notices.is_reading() && notices.due.is_none_or(|due| due > Instant::now())
    }

    /// Adopt a finished read of the approvals in jobs, and start the next one when it
    /// is due. Called from the housekeeping pass. Outside a tokio runtime nothing is
    /// started.
    pub(super) async fn poll_job_notices(&mut self) {
        let lag = self.tui_event_lag.load(Ordering::Relaxed);
        let notices = &mut *self.job_notices;
        if lag != notices.seen_lag {
            notices.seen_lag = lag;
            notices.due = Some(Instant::now());
        }
        if let Some(read) = notices.read.take_if(|read| read.is_finished()) {
            let read = read.await.map_err(anyhow::Error::from).flatten();
            let has_failed = read.is_err();
            match read {
                Ok(approvals) => {
                    let all = approvals.into_iter().map(JobNotice::from);
                    let new = all.filter(|it| !notices.dismissed.contains(&it.key()));
                    notices.waiting = new.collect();
                }
                Err(e) => tracing::warn!(error = %e, "the approvals in jobs were not read"),
            }
            if has_failed || !notices.waiting.is_empty() {
                // Something may have asked for a read since this one started.
                notices.due.get_or_insert(Instant::now() + LOOK_AGAIN);
            }
        }
        if notices.next_read().is_none_or(|due| due > Instant::now()) {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        notices.due = None;
        let storage = Arc::clone(&self.storage);
        notices.read = Some(runtime.spawn_blocking(move || storage.waiting_job_approvals()));
    }
}
