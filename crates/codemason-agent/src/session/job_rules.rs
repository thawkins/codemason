//! The rules of a run that a scheduled job started.
//!
//! A job can work in another folder than the one this process was started in, and
//! nobody watches it. What it may do must not depend on which process runs it, so
//! every session below its workflow run goes by the user's config plus that of the
//! job's folder, and by a permission checker built from it. An "Always" answer
//! given elsewhere in the app is not in that checker.
//!
//! The rules are looked up from the session in the database for each turn, command
//! and sub-agent. So they also hold after an approval or a restart, and for an
//! agent that outlives the run. A lookup that fails, or finds no such session,
//! refuses the work; it never falls back to the rules of the process.
//!
//! Depends on `codemason-storage` (which run a session belongs to) and
//! `codemason-config` (the config of a folder).

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use codemason_config::Config;
use parking_lot::RwLock;

use crate::permission::PermissionChecker;
use crate::session::processor::SessionProcessor;
use crate::storage::Storage;

/// What the sessions of a job's workflow run go by, in place of the config and
/// the checker of the process.
#[derive(Clone)]
pub struct JobRules {
    /// The user's config plus that of the job's folder.
    pub config: Arc<Config>,
    /// Decides by the rules and lists of `config` alone.
    pub checker: Arc<RwLock<PermissionChecker>>,
}

impl std::fmt::Debug for JobRules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobRules").finish_non_exhaustive()
    }
}

/// [`SessionProcessor::job_rules`] on the calling thread.
pub(crate) fn load(storage: &Storage, session: &str) -> Result<Option<JobRules>> {
    let folder = storage
        .job_folder_of_session(session)
        .context("could not look up which rules apply to this session")?;
    let Some(folder) = folder else {
        // Looked up after the folder: a session that is there now was there then, so
        // it was not deleted in between with the run that it belongs to.
        let stored = storage
            .get_session(session)
            .context("could not look up which rules apply to this session")?;
        anyhow::ensure!(
            stored.is_some(),
            "session {session} does not exist, so it is not known which rules apply to it"
        );
        return Ok(None);
    };
    let config = Config::load_own(Path::new(&folder))
        .with_context(|| format!("could not load the rules of the job's folder {folder}"))?;
    let checker = PermissionChecker::for_config(&config);
    Ok(Some(JobRules {
        config: Arc::new(config),
        checker: Arc::new(RwLock::new(checker)),
    }))
}

impl SessionProcessor {
    /// The rules for `session` if it is below a workflow run that a job started,
    /// as they are now; `None` for every other session.
    ///
    /// # Errors
    ///
    /// Returns an error when `session` is not stored, the run cannot be looked up or
    /// the config of its folder cannot be loaded. The caller must not go on then.
    pub async fn job_rules(&self, session: &str) -> Result<Option<JobRules>> {
        let session = session.to_string();
        self.storage_op(move |storage| load(storage, &session))
            .await
    }

    /// The config in which a session looks up its agents and models: that of its
    /// job as in [`Self::job_rules`], or else the one of the process.
    ///
    /// # Errors
    ///
    /// As [`Self::job_rules`].
    pub(crate) async fn agent_config(&self, session: &str) -> Result<Arc<Config>> {
        let rules = self.job_rules(session).await?;
        Ok(self.config_under(rules.as_ref()))
    }

    /// The config of `rules`, or without any the one of the process.
    pub(crate) fn config_under(&self, rules: Option<&JobRules>) -> Arc<Config> {
        rules.map_or_else(
            || self.load_config_cached(),
            |rules| Arc::clone(&rules.config),
        )
    }

    /// The checker of `rules`, or without any the one of the process.
    pub(crate) fn checker_under(&self, rules: Option<&JobRules>) -> Arc<RwLock<PermissionChecker>> {
        Arc::clone(rules.map_or(&self.permission_checker, |rules| &rules.checker))
    }
}
