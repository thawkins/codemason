//! What a run of a job created in the app needs besides its agent: the backend
//! of its project, the job's own session, and its loop state.
//!
//! The job keeps one session, which the user can open. The run restarts it
//! only while it holds the reservation of the session, so no agent of this
//! process is writing to it, and only while it still owns the run, so it does
//! not delete the messages of an engine that has taken over.
//!
//! Depends on [`SessionProcessor`] for sessions, config and storage, and on
//! [`loop_state`](crate::loop_state) for the files in the job's folder.

use std::path::Path;
use std::sync::{Arc, PoisonError};

use chrono::Utc;
use codemason_config::Config;
use codemason_storage::{SessionKind, Storage};
use codemason_types::AppJob;

use super::run::OpenedSession;
use super::{Job, JobEngine};
use crate::event::Event;
use crate::loop_state::{
    InboxEntry, LoopState, inject_state_into_prompt, parse_tags, write_inbox_entries,
};
use crate::session::processor::SessionProcessor;

/// The label that a run of `job` is recorded with: the backend its project has
/// now, or else the general one.
///
/// Changes nothing: the run may still be refused or left to another engine. A
/// project that it created or took out of the archive would stay in the list.
pub(super) async fn backend_label(
    processor: &Arc<SessionProcessor>,
    job: &AppJob,
) -> anyhow::Result<String> {
    let (configs, job) = (Arc::clone(processor), job.clone());
    processor
        .storage_op(move |s| {
            let setting = project_setting(s, &job)?;
            Ok(setting.unwrap_or_else(|| {
                general_backend(&configs.load_config_for(Path::new(&job.directory)))
            }))
        })
        .await
}

/// The label of the backend that `config`, the one of the folder, sets. It counts
/// for a project without a setting of its own.
pub(super) fn general_backend(config: &Config) -> String {
    config.effective_execution_backend().as_str().to_string()
}

/// The stored backend setting of the project that the session of `job` belongs
/// to, or will belong to. A checkout that a session made has no project record
/// of its own, and belongs to the project of that session.
pub(super) fn project_setting(s: &Storage, job: &AppJob) -> anyhow::Result<Option<String>> {
    let Some(session) = s.open_app_job_session(&job.id)? else {
        return s.new_session_backend(&job.directory);
    };
    let project = match s.session_project_id(&session)? {
        Some(id) => s.get_project(&id)?,
        None => None,
    };
    Ok(project.and_then(|project| project.execution_backend))
}

/// Opens the session of `job` for run `run_id`, or a new one when there is none
/// or it was deleted or archived. It gets the backend that its project has now;
/// it would otherwise keep the one it was created with. The setting is read here
/// and not with the label, because it may have changed since the claim. `None`
/// when the run is lost, which leaves the job and its session as they are.
pub(super) async fn open_session(
    engine: &JobEngine,
    job: &Job,
    run_id: &str,
) -> anyhow::Result<Option<OpenedSession>> {
    let sessions = Arc::clone(&engine.processor.session_manager);
    let (job_id, folder) = (job.id.clone(), job.directory.clone());
    let (run_id, token) = (run_id.to_string(), engine.token.clone());
    engine
        .processor
        .storage_op(move |s| {
            let (id, created) = match s.open_app_job_session(&job_id)? {
                Some(id) => (id, false),
                None => {
                    let kind = SessionKind::Scheduled;
                    (sessions.create_session_of_kind(folder, kind)?.id, true)
                }
            };
            let prepare = || {
                if !s.set_scheduled_run_session(&run_id, &token, &id)? {
                    return Ok(false);
                }
                if created {
                    s.update_session(&id, &job_id)?;
                    // Changes nothing if the job was deleted meanwhile; its
                    // run goes on all the same.
                    s.set_app_job_session(&job_id, &id)?;
                }
                s.follow_project_backend(&id)?;
                anyhow::Ok(true)
            };
            let prepared = prepare();
            // No run will use it, and the user would see it in the list.
            if created
                && !matches!(prepared, Ok(true))
                && let Err(e) = sessions.delete_session(&id)
            {
                tracing::warn!(session = %id, error = %e, "could not delete an unused session");
            }
            let reused = !created;
            Ok(prepared?.then_some(OpenedSession { id, reused }))
        })
        .await
}

/// Empties `session`, which the caller has reserved, for run `run_id`. Returns
/// `false`, changing nothing, when the run is lost.
///
/// Besides the stored messages, the converted ones of this process and the
/// conversation on a remote server are dropped: either would put the history
/// back into the next request.
pub(super) async fn reset_session(
    engine: &JobEngine,
    run_id: &str,
    session: &str,
) -> anyhow::Result<bool> {
    let processor = &engine.processor;
    let (id, run_id, token) = (
        session.to_string(),
        run_id.to_string(),
        engine.token.clone(),
    );
    let owned = processor
        .storage_op(move |s| {
            let now_ms = Utc::now().timestamp_millis();
            s.restart_scheduled_run_session(&run_id, &token, now_ms, &id)
        })
        .await?;
    if !owned {
        return Ok(false);
    }
    processor
        .session_manager
        .session_state_cache(session)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    crate::backend::forget_remote_sessions_for_local(session);
    // Before the agent starts, so that an open view is emptied first and then
    // shows the events of the new run.
    processor.event_bus.publish(Event::SessionHistoryReset {
        session_id: session.to_string(),
    });
    Ok(true)
}

/// The `prompt` of `job` with the notes of its last run. Notes that cannot be
/// read are logged and left out.
pub(super) async fn prompt_with_notes(job: &Job, prompt: &str) -> String {
    let (folder, id) = (job.directory.clone(), job.id.clone());
    let loaded = blocking(move || LoopState::load(&folder, &id)).await;
    let state = loaded.unwrap_or_else(|e| {
        tracing::warn!(job = %job.id, error = %e, "scheduled run: starting without its loop state");
        LoopState::default()
    });
    inject_state_into_prompt(prompt, &state)
}

/// Saves the loop state and the inbox entries that `reply` contains in the
/// folder of `job`. What cannot be saved is logged.
pub(super) async fn save_notes(job: &Job, reply: &str) {
    let tags = parse_tags(reply);
    let (folder, id) = (job.directory.clone(), job.id.clone());
    let entries: Vec<_> = tags
        .inbox_entries
        .iter()
        .map(|content| InboxEntry::new(&id, content))
        .collect();
    let state = LoopState {
        content: tags.loop_state,
    };
    let saved = blocking(move || {
        // A reply without notes keeps the earlier ones.
        let state = if state.content.is_empty() {
            Ok(())
        } else {
            state.save(&folder, &id)
        };
        // Tried in any case: one failure must not lose the other half.
        write_inbox_entries(&folder, &entries).and(state)
    })
    .await;
    if let Err(e) = saved {
        tracing::warn!(job = %job.id, error = %e, "scheduled run: could not save all its notes");
    }
}

/// Runs the file work `work` off the runtime's threads.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> std::io::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(std::io::Error::other)?
}
