//! Cancellation-safe write jobs for the `team_*` tools (issue #70).
//!
//! A team tool decides what to do from reads, then performs a *write
//! sequence*: a roster update, a mailbox notification, correlation-id
//! bookkeeping. The tool watchdog cancels a tool by dropping its future at an
//! `.await`, so an await placed *between* two writes lets a cancel split the
//! sequence (a teammate marked `Working` with no verdict sent, a plan request
//! delivered with no recorded id). Running the writes synchronously avoids the
//! split but blocks an async worker on file locks.
//!
//! The helpers here take the third route: the whole write sequence is handed
//! to the runtime as **one** job, spawned in the same poll that reaches the
//! helper, so before the tool's future can be dropped. A spawned job runs to
//! completion even when its handle is dropped, so a cancel can only lose the
//! tool's *output*, never half of its writes.
//!
//! Depends on `tokio`'s blocking pool and task spawner.

use anyhow::{Context, Result};

/// Run a synchronous write sequence on the blocking pool as one unit.
///
/// `job` is spawned before the first `.await`, so dropping the returned future
/// cannot stop it part-way: the sequence either never starts (the caller was
/// cancelled before reaching this call) or runs to its end.
///
/// # Arguments
/// * `job` - the complete write sequence; it must not depend on anything the
///   caller does after this call.
///
/// # Returns
/// The job's own result.
///
/// # Errors
/// Returns the job's error, or an error if the job panicked.
pub async fn run_blocking<T, F>(job: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(job)
        .await
        .context("team write job did not complete")?
}

/// Run an async write sequence as one detached task.
///
/// For a sequence that itself awaits (a task-store claim that fires hooks,
/// followed by a roster update). The task is spawned before the first
/// `.await`, so dropping the returned future leaves it running to its end
/// rather than stopping between its steps.
///
/// # Arguments
/// * `job` - the complete write sequence.
///
/// # Returns
/// The job's own result.
///
/// # Errors
/// Returns the job's error, or an error if the task panicked.
pub async fn run_detached<T, F>(job: F) -> Result<T>
where
    T: Send + 'static,
    F: std::future::Future<Output = Result<T>> + Send + 'static,
{
    tokio::spawn(job)
        .await
        .context("team write job did not complete")?
}
